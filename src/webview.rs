//! Window and web view management (wry).
//!
//! Layout:
//! * the **top bar** web view (`scheme://chrome`) at `y = 0`. While the active
//!   tab shows the New Tab page it is *expanded* to fill the window and draws
//!   the New Tab page itself, so a New Tab costs no extra web view at all;
//! * one web view per *awake* tab, at `y = chrome_height`, filling the rest of
//!   the window. Only the active tab is visible;
//! * an **overlay** web view (`scheme://overlay`) for the address bar
//!   suggestions, the find bar and the small popovers. It is created on first
//!   use, shares the top bar's web process where the engine allows it, and is
//!   dropped again after a minute of not being shown.
//!
//! Every web view inside one window shares a single [`WebContext`] (one profile
//! directory), so the engine reuses its network process, cache and cookie jar.
//! Private windows each use their own isolated ephemeral [`WebContext`].
//!
//! Security: only the top bar, the overlay and our internal pages can drive
//! privileged commands (see `ipc.rs`). Website tabs get native hooks plus a
//! sealed keyboard-shortcut channel that requires a per-tab secret.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Icon, Theme, Window, WindowBuilder, WindowId};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

use crate::app::{ScriptKind, UserEvent};
use crate::branding::PROTOCOL_SCHEME;
use crate::config::Paths;
use crate::favicons::SharedFavicons;
use crate::ipc::Source;
use crate::platform::{
    self, ClearKinds, DownloadHooks, Engine, EngineOptions, TabHooks, WebViewHost, WindowThemeColors,
};
use crate::protocol::{self, InternalPage};
use crate::storage::{Job, StorageHandle};
use crate::tabs::TabId;

const SHORTCUTS_JS: &str = include_str!("../ui/shared/shortcuts.js");
const WINDOW_ICON_PNG: &[u8] = include_bytes!("../assets/icons/mbrowser-32.png");

/// The overlay is dropped after being hidden for this long.
const OVERLAY_IDLE: Duration = Duration::from_secs(60);

/// Decode the embedded 32x32 PNG window icon once (490 bytes compressed).
fn window_icon() -> Option<Icon> {
    static DECODED: OnceLock<Option<(Vec<u8>, u32, u32)>> = OnceLock::new();
    let cached = DECODED.get_or_init(|| {
        let img = image::load_from_memory(WINDOW_ICON_PNG).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        Some((img.into_raw(), w, h))
    });
    cached.as_ref().and_then(|(rgba, w, h)| Icon::from_rgba(rgba.clone(), *w, *h).ok())
}

/// Inputs that decide where views go (logical pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub chrome_height: u32,
    pub fullscreen: bool,
    /// The top bar fills the window (New Tab page).
    pub expanded: bool,
}

impl Layout {
    /// Top of the content area in logical pixels.
    pub fn content_top(&self) -> u32 {
        if self.fullscreen { 0 } else { self.chrome_height }
    }
}

/// What a tab's web view may load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewKind {
    /// Settings, History, Bookmarks, Downloads, About, HttpsWarning.
    Internal,
    /// Any website.
    Web,
}

impl ViewKind {
    pub fn for_url(display_url: &str) -> ViewKind {
        if protocol::loads_in_internal_view(display_url) { ViewKind::Internal } else { ViewKind::Web }
    }
}

/// Rectangle in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Engine-level privacy toggles applied when creating a tab web view.
#[derive(Debug, Clone, Copy, Default)]
pub struct TabPrivacyOptions {
    pub block_third_party_cookies: bool,
    pub block_webgl: bool,
    pub webrtc_ip_protection: bool,
}

struct TabView {
    view: WebView,
    token: String,
    kind: ViewKind,
}

struct Overlay {
    view: WebView,
    visible: bool,
    hidden_since: Instant,
    /// A newer view was created on top of it (engines that cannot re-order).
    covered: bool,
}

pub struct Views {
    // Field order matters for drop order: web views first, then the engine
    // state, context, host and finally the window.
    tabs: HashMap<TabId, TabView>,
    overlay: Option<Overlay>,
    chrome: WebView,
    engine: Engine,
    context: WebContext,
    host: WebViewHost,
    pub window: Window,
    window_id: WindowId,
    proxy: EventLoopProxy<UserEvent>,
    hardware_acceleration: bool,
    is_private: bool,
    dark_theme: bool,
    bg_rgba: (u8, u8, u8, u8),
    language: Arc<RwLock<String>>,
    favicons: SharedFavicons,
    storage: StorageHandle,
    downloads: DownloadHooks,
}

#[derive(Debug)]
pub enum ViewError {
    Window(tao::error::OsError),
    WebView(wry::Error),
}

impl std::fmt::Display for ViewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ViewError::Window(e) => write!(f, "could not create the window: {e}"),
            ViewError::WebView(e) => write!(f, "could not create a web view: {e}"),
        }
    }
}

impl std::error::Error for ViewError {}

impl From<wry::Error> for ViewError {
    fn from(e: wry::Error) -> Self {
        ViewError::WebView(e)
    }
}

/// 128-bit unguessable token from the OS-seeded std hasher keys.
fn new_token() -> String {
    let mut out = String::with_capacity(32);
    for salt in 0..2u64 {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(salt);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// Initialization script for website tabs: installs the shortcut listener
/// with the tab's token sealed in a closure. It captures the native message
/// function at document start, so later page scripts cannot intercept the
/// token, and it ignores synthetic (untrusted) key events. Escape is reported
/// without being swallowed (pages use it too). Popup windows (which have an
/// opener) get no shortcuts.
fn shortcut_script(token: &str) -> String {
    format!(
        r#"(function () {{
  "use strict";
  if (window.opener) return;
  var TOKEN = "{token}";
  var send = null;
  try {{
    var h = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.ipc;
    if (h && typeof h.postMessage === "function") {{
      send = h.postMessage.bind(h);
    }} else if (window.chrome && window.chrome.webview && typeof window.chrome.webview.postMessage === "function") {{
      send = window.chrome.webview.postMessage.bind(window.chrome.webview);
    }}
  }} catch (_) {{}}
  if (!send) return;
  var isMac = /Mac/.test(navigator.platform || "");
{SHORTCUTS_JS}
  window.addEventListener("keydown", function (e) {{
    if (!e.isTrusted) return;
    var action = mbResolveShortcut(e, isMac);
    if (!action) return;
    if (action !== "escape") {{
      e.preventDefault();
      e.stopImmediatePropagation();
    }}
    send('{{"cmd":"shortcut","action":"' + action + '","token":"' + TOKEN + '"}}');
  }}, true);
}})();"#
    )
}

impl Views {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        target: &EventLoopWindowTarget<UserEvent>,
        proxy: EventLoopProxy<UserEvent>,
        paths: &Paths,
        web_data_dir: PathBuf,
        layout: Layout,
        hardware_acceleration: bool,
        is_private: bool,
        theme_colors: WindowThemeColors,
        title: &str,
        language: &str,
        favicons: SharedFavicons,
        storage: StorageHandle,
        downloads: DownloadHooks,
    ) -> Result<Self, ViewError> {
        let bg_rgba = (theme_colors.bg.0, theme_colors.bg.1, theme_colors.bg.2, 255);
        let mut wb = WindowBuilder::new()
            .with_title(title)
            .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 820.0))
            .with_min_inner_size(tao::dpi::LogicalSize::new(560.0, 360.0))
            .with_theme(Some(if theme_colors.dark { Theme::Dark } else { Theme::Light }))
            .with_background_color(bg_rgba);
        if let Some(icon) = window_icon() {
            wb = wb.with_window_icon(Some(icon));
        }
        let window = wb.build(target).map_err(ViewError::Window)?;
        let window_id = window.id();
        platform::apply_window_theme(&window, theme_colors);
        let host = WebViewHost::new(&window);
        let mut context = WebContext::new(Some(web_data_dir));
        let language = Arc::new(RwLock::new(language.to_string()));

        let chrome = {
            let options = EngineOptions {
                hardware_acceleration,
                is_chrome: true,
                is_private,
                dark_theme: theme_colors.dark,
                block_third_party_cookies: false,
                block_webgl: false,
                webrtc_ip_protection: false,
            };
            let ipc_proxy = proxy.clone();
            let register = !context.is_custom_protocol_registered(PROTOCOL_SCHEME);
            let builder = WebViewBuilder::new_with_web_context(&mut context);
            let builder = with_protocol(builder, Arc::clone(&language), register, &favicons, &storage)
                .with_url(InternalPage::Chrome.load_url())
                .with_bounds(chrome_rect(&window, layout))
                .with_background_color(bg_rgba)
                .with_devtools(cfg!(debug_assertions))
                .with_hotkeys_zoom(false)
                .with_clipboard(true)
                .with_ipc_handler(move |req| {
                    let _ = ipc_proxy.send_event(UserEvent::Ipc {
                        window: window_id,
                        source: Source::Chrome,
                        url: req.uri().to_string(),
                        body: req.into_body(),
                    });
                })
                // The top bar never navigates anywhere else.
                .with_navigation_handler(|url| protocol::page_of(&url) == Some(InternalPage::Chrome))
                .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);
            let builder = platform::configure_builder(builder, options);
            host.build(&window, builder)?
        };
        let engine = Engine::new(&chrome, paths, downloads.clone());

        Ok(Self {
            tabs: HashMap::new(),
            overlay: None,
            chrome,
            engine,
            context,
            host,
            window,
            window_id,
            proxy,
            hardware_acceleration,
            is_private,
            dark_theme: theme_colors.dark,
            bg_rgba,
            language,
            favicons,
            storage,
            downloads,
        })
    }

    pub fn window_id(&self) -> WindowId {
        self.window_id
    }

    pub fn set_window_theme(&mut self, colors: WindowThemeColors) {
        self.dark_theme = colors.dark;
        self.bg_rgba = (colors.bg.0, colors.bg.1, colors.bg.2, 255);
        self.window.set_theme(Some(if colors.dark { Theme::Dark } else { Theme::Light }));
        platform::apply_window_theme(&self.window, colors);
    }

    pub fn set_language(&self, lang: &str) {
        if let Ok(mut guard) = self.language.write() {
            *guard = lang.to_string();
        }
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    pub fn chrome(&self) -> &WebView {
        &self.chrome
    }

    pub fn has_view(&self, id: TabId) -> bool {
        self.tabs.contains_key(&id)
    }

    pub fn view(&self, id: TabId) -> Option<&WebView> {
        self.tabs.get(&id).map(|t| &t.view)
    }

    pub fn kind(&self, id: TabId) -> Option<ViewKind> {
        self.tabs.get(&id).map(|t| t.kind)
    }

    pub fn token(&self, id: TabId) -> Option<&str> {
        self.tabs.get(&id).map(|t| t.token.as_str())
    }

    pub fn awake_count(&self) -> usize {
        self.tabs.len()
    }

    /// Create the web view for a tab (new tab, waking a sleeping one, or a
    /// move between internal pages and websites).
    #[allow(clippy::too_many_arguments)]
    pub fn create_tab_view(
        &mut self,
        id: TabId,
        display_url: &str,
        visible: bool,
        layout: Layout,
        hooks: TabHooks,
        privacy_opts: TabPrivacyOptions,
        privacy_script: &str,
    ) -> Result<(), ViewError> {
        let kind = ViewKind::for_url(display_url);
        let token = new_token();
        let options = EngineOptions {
            hardware_acceleration: self.hardware_acceleration,
            is_chrome: false,
            is_private: self.is_private,
            dark_theme: self.dark_theme,
            block_third_party_cookies: privacy_opts.block_third_party_cookies,
            block_webgl: privacy_opts.block_webgl,
            webrtc_ip_protection: privacy_opts.webrtc_ip_protection,
        };
        let bounds = content_rect(&self.window, layout);
        let load_url = protocol::to_load_url(display_url);
        let window_id = self.window_id;

        let ipc_proxy = self.proxy.clone();
        let title_proxy = self.proxy.clone();
        let load_proxy = self.proxy.clone();
        let nav_proxy = self.proxy.clone();

        let register = !self.context.is_custom_protocol_registered(PROTOCOL_SCHEME);
        let builder = WebViewBuilder::new_with_web_context(&mut self.context);
        let mut builder = with_protocol(builder, Arc::clone(&self.language), register, &self.favicons, &self.storage)
            .with_url(load_url)
            .with_bounds(bounds)
            .with_visible(visible)
            .with_focused(visible)
            .with_background_color(self.bg_rgba)
            .with_clipboard(true)
            .with_ipc_handler(move |req| {
                let _ = ipc_proxy.send_event(UserEvent::Ipc {
                    window: window_id,
                    source: Source::Tab(id),
                    url: req.uri().to_string(),
                    body: req.into_body(),
                });
            })
            .with_document_title_changed_handler(move |title| {
                let _ = title_proxy.send_event(UserEvent::TitleChanged { window: window_id, tab: id, title });
            })
            .with_on_page_load_handler(move |event, url| {
                let finished = matches!(event, PageLoadEvent::Finished);
                let _ = load_proxy.send_event(UserEvent::PageLoad { window: window_id, tab: id, finished, url });
            });

        builder = match kind {
            ViewKind::Internal => {
                let builder = builder
                    .with_devtools(cfg!(debug_assertions))
                    .with_initialization_script_for_main_only(shortcut_script(&token), true)
                    .with_navigation_handler(move |url| {
                        // Internal views only ever show internal pages; anything
                        // else (a link to a website, the New Tab page) moves the
                        // tab to a fresh view of the right kind.
                        if protocol::loads_in_internal_view(&url) || url == "about:blank" {
                            return true;
                        }
                        let _ = nav_proxy.send_event(UserEvent::CrossNavigate { window: window_id, tab: id, url });
                        false
                    })
                    .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);
                platform::relate_to_chrome(builder, &self.chrome)
            }
            ViewKind::Web => {
                let window_proxy = self.proxy.clone();
                let mut builder = builder
                    .with_devtools(true)
                    .with_initialization_script_for_main_only(shortcut_script(&token), true)
                    // Websites can never navigate to our internal pages.
                    .with_navigation_handler(|url| !protocol::is_internal(&url));
                // Performance rule: inject zero bytes when privacy script is empty.
                if !privacy_script.is_empty() {
                    builder = builder.with_initialization_script(privacy_script);
                }
                if !platform::NATIVE_POPUPS {
                    builder = builder.with_new_window_req_handler(move |url, features| {
                        // A sized window.open() (sign-in popups) keeps a real
                        // popup with window.opener; everything else is a tab.
                        if features.size.is_some() && cfg!(target_os = "windows") {
                            return NewWindowResponse::Allow;
                        }
                        let _ = window_proxy.send_event(UserEvent::NewWindowRequested {
                            window: window_id,
                            opener: id,
                            url,
                        });
                        NewWindowResponse::Deny
                    });
                }
                if !platform::NATIVE_DOWNLOADS {
                    builder = with_portable_downloads(builder, &self.downloads);
                }
                builder
            }
        };
        let builder = platform::configure_builder(builder, options);
        let view = self.host.build(&self.window, builder)?;
        if kind == ViewKind::Web {
            self.engine.attach_tab(&view, hooks);
        }
        self.tabs.insert(id, TabView { view, token, kind });
        if let Some(o) = &mut self.overlay {
            o.covered = true;
        }
        Ok(())
    }

    /// Drop a tab's web view, releasing the engine resources behind it.
    pub fn destroy_tab_view(&mut self, id: TabId) -> bool {
        self.tabs.remove(&id).is_some()
    }

    pub fn set_tab_visible(&self, id: TabId, visible: bool, can_suspend: bool) {
        if let Some(t) = self.tabs.get(&id) {
            if visible {
                platform::set_background(&t.view, false, false);
            }
            if let Err(e) = t.view.set_visible(visible) {
                tracing::warn!("set_visible failed for tab {id}: {e}");
            }
            if !visible {
                platform::set_background(&t.view, true, can_suspend);
            } else {
                let _ = t.view.focus();
            }
        }
    }

    pub fn focus_tab(&self, id: TabId) {
        if let Some(t) = self.tabs.get(&id) {
            let _ = t.view.focus();
        }
    }

    pub fn focus_chrome(&self) {
        let _ = self.chrome.focus();
    }

    /// Recompute every bound after a resize, DPI change or layout switch.
    pub fn relayout(&mut self, layout: Layout) {
        if let Err(e) = self.chrome.set_bounds(chrome_rect(&self.window, layout)) {
            tracing::warn!("chrome set_bounds failed: {e}");
        }
        let _ = self.chrome.set_visible(layout.expanded || !layout.fullscreen);
        let rect = content_rect(&self.window, layout);
        for (id, t) in &self.tabs {
            if let Err(e) = t.view.set_bounds(rect) {
                tracing::warn!("set_bounds failed for tab {id}: {e}");
            }
        }
    }

    /// Window size in logical pixels.
    pub fn window_size(&self) -> (f64, f64) {
        window_logical_size(&self.window)
    }

    pub fn eval_chrome(&self, js: &str) {
        if let Err(e) = self.chrome.evaluate_script(js) {
            tracing::warn!("chrome script failed: {e}");
        }
    }

    pub fn eval_tab(&self, id: TabId, js: &str) {
        if let Some(t) = self.tabs.get(&id)
            && let Err(e) = t.view.evaluate_script(js)
        {
            tracing::warn!("tab {id} script failed: {e}");
        }
    }

    /// Run a script in a tab and deliver its (JSON) result as
    /// `UserEvent::Script`. Returns false if the tab has no view.
    pub fn eval_tab_with_result(&self, id: TabId, js: &str, kind: ScriptKind) -> bool {
        let Some(t) = self.tabs.get(&id) else { return false };
        let proxy = self.proxy.clone();
        let window_id = self.window_id;
        let result = t.view.evaluate_script_with_callback(js, move |result| {
            let _ = proxy.send_event(UserEvent::Script { window: window_id, tab: id, kind, result });
        });
        if let Err(e) = result {
            tracing::debug!("tab {id} script failed: {e}");
            return false;
        }
        true
    }

    pub fn set_zoom(&self, id: TabId, level: f64) {
        if let Some(t) = self.tabs.get(&id)
            && let Err(e) = t.view.zoom(level)
        {
            tracing::debug!("zoom failed for tab {id}: {e}");
        }
    }

    pub fn print(&self, id: TabId) {
        if let Some(t) = self.tabs.get(&id)
            && let Err(e) = t.view.print()
        {
            tracing::warn!("print failed: {e}");
        }
    }

    pub fn set_muted(&self, id: TabId, muted: bool) {
        if let Some(t) = self.tabs.get(&id) {
            self.engine.set_muted(&t.view, muted);
        }
    }

    /// Clear engine data (cache and/or cookies). `done` may run on any thread.
    pub fn clear_data(&self, kinds: ClearKinds, done: Box<dyn FnOnce(bool) + Send>) {
        self.engine.clear_data(&self.chrome, kinds, done);
    }

    // ------------------------------------------------------------------
    // Overlay
    // ------------------------------------------------------------------

    pub fn overlay_exists(&self) -> bool {
        self.overlay.is_some()
    }

    pub fn overlay_visible(&self) -> bool {
        self.overlay.as_ref().is_some_and(|o| o.visible)
    }

    /// Create the overlay view if needed. Returns true if it was just created
    /// (its page is not ready yet).
    pub fn ensure_overlay(&mut self) -> Result<bool, ViewError> {
        if self.overlay.as_ref().is_some_and(|o| o.covered && !platform::CAN_RAISE) {
            self.overlay = None;
        }
        if self.overlay.is_some() {
            return Ok(false);
        }
        let options = EngineOptions {
            hardware_acceleration: self.hardware_acceleration,
            is_chrome: true,
            is_private: self.is_private,
            dark_theme: self.dark_theme,
            block_third_party_cookies: false,
            block_webgl: false,
            webrtc_ip_protection: false,
        };
        let ipc_proxy = self.proxy.clone();
        let window_id = self.window_id;
        let register = !self.context.is_custom_protocol_registered(PROTOCOL_SCHEME);
        let builder = WebViewBuilder::new_with_web_context(&mut self.context);
        let builder = with_protocol(builder, Arc::clone(&self.language), register, &self.favicons, &self.storage)
            .with_url(InternalPage::Overlay.load_url())
            .with_bounds(Rect {
                position: PhysicalPosition::new(0, 0).into(),
                size: PhysicalSize::new(1u32, 1u32).into(),
            })
            .with_visible(false)
            .with_focused(false)
            .with_background_color(self.bg_rgba)
            .with_devtools(cfg!(debug_assertions))
            .with_hotkeys_zoom(false)
            .with_clipboard(true)
            .with_ipc_handler(move |req| {
                let _ = ipc_proxy.send_event(UserEvent::Ipc {
                    window: window_id,
                    source: Source::Overlay,
                    url: req.uri().to_string(),
                    body: req.into_body(),
                });
            })
            .with_navigation_handler(|url| protocol::page_of(&url) == Some(InternalPage::Overlay))
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);
        let builder = platform::relate_to_chrome(builder, &self.chrome);
        let builder = platform::configure_builder(builder, options);
        let view = self.host.build(&self.window, builder)?;
        self.overlay = Some(Overlay { view, visible: false, hidden_since: Instant::now(), covered: false });
        Ok(true)
    }

    /// Place the overlay (logical pixels) and show it above everything else.
    pub fn show_overlay(&mut self, rect: LogicalRect, focus: bool) {
        let scale = self.window.scale_factor();
        let (w, h) = window_logical_size(&self.window);
        let Some(o) = &mut self.overlay else { return };
        let x = rect.x.clamp(0.0, (w - 1.0).max(0.0));
        let y = rect.y.clamp(0.0, (h - 1.0).max(0.0));
        let width = rect.width.min(w - x).max(1.0);
        let height = rect.height.min(h - y).max(1.0);
        let bounds = Rect {
            position: PhysicalPosition::new((x * scale).round() as i32, (y * scale).round() as i32).into(),
            size: PhysicalSize::new((width * scale).round() as u32, (height * scale).round() as u32).into(),
        };
        if let Err(e) = o.view.set_bounds(bounds) {
            tracing::warn!("overlay set_bounds failed: {e}");
        }
        if !o.visible {
            let _ = o.view.set_visible(true);
            o.visible = true;
        }
        platform::raise(&o.view);
        if focus {
            platform::focus_view(&o.view);
        }
    }

    pub fn hide_overlay(&mut self) {
        if let Some(o) = &mut self.overlay
            && o.visible
        {
            let _ = o.view.set_visible(false);
            o.visible = false;
            o.hidden_since = Instant::now();
        }
    }

    pub fn focus_overlay(&self) {
        if let Some(o) = &self.overlay {
            platform::focus_view(&o.view);
        }
    }

    pub fn eval_overlay(&self, js: &str) {
        if let Some(o) = &self.overlay
            && let Err(e) = o.view.evaluate_script(js)
        {
            tracing::warn!("overlay script failed: {e}");
        }
    }

    /// Drop the overlay if it has been hidden long enough. Returns true if
    /// it was dropped. `due` is when to check again.
    pub fn drop_idle_overlay(&mut self, now: Instant) -> (bool, Option<Instant>) {
        match &self.overlay {
            Some(o) if !o.visible => {
                let at = o.hidden_since + OVERLAY_IDLE;
                if now >= at {
                    self.overlay = None;
                    (true, None)
                } else {
                    (false, Some(at))
                }
            }
            _ => (false, None),
        }
    }
}

/// Register the internal scheme unless the shared context already has it
/// (WebKitGTK registers schemes per context; other engines per view).
/// Favicons are served from memory or read from the database on the storage
/// thread, so the UI thread never waits for disk.
fn with_protocol<'a>(
    builder: WebViewBuilder<'a>,
    language: Arc<RwLock<String>>,
    register: bool,
    favicons: &SharedFavicons,
    storage: &StorageHandle,
) -> WebViewBuilder<'a> {
    if !register {
        return builder;
    }
    let favicons = favicons.clone();
    let storage = storage.clone();
    builder.with_asynchronous_custom_protocol(PROTOCOL_SCHEME.to_string(), move |_id, request, responder| {
        let uri = request.uri().to_string();
        if let Some(key) = protocol::favicon_key_of(&uri) {
            let hit = favicons.lock().ok().and_then(|mut c| c.get(&key));
            match hit {
                Some((mime, data)) => responder.respond(protocol::favicon_response(Some((mime, data.to_vec())))),
                None => storage.send(Job::LoadFavicon {
                    key,
                    respond: Box::new(move |icon| responder.respond(protocol::favicon_response(icon))),
                }),
            }
            return;
        }
        let lang = language.read().map(|g| g.clone()).unwrap_or_else(|_| "en".to_string());
        responder.respond(protocol::handle(&request, &lang));
    })
}

/// wry's portable download handlers (Windows, macOS).
fn with_portable_downloads<'a>(builder: WebViewBuilder<'a>, hooks: &DownloadHooks) -> WebViewBuilder<'a> {
    let start = hooks.clone();
    let done = hooks.clone();
    builder
        .with_download_started_handler(move |url, path| {
            let suggested = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match (start.start)(&url, &suggested) {
                Some((_, dest)) => {
                    *path = dest;
                    true
                }
                None => false,
            }
        })
        .with_download_completed_handler(move |url, path, success| {
            if let Some(id) = (done.by_url)(&url) {
                (done.finish)(id, success, path);
            }
        })
}

fn window_logical_size(window: &Window) -> (f64, f64) {
    let size = window.inner_size().to_logical::<f64>(window.scale_factor());
    (size.width.max(1.0), size.height.max(1.0))
}

/// Physical window size and the physical top of the content area. Working
/// in physical pixels avoids 1px gaps from rounding at fractional scales.
fn physical_layout(window: &Window, layout: Layout) -> (u32, u32, u32) {
    let size = window.inner_size();
    let (w, h) = (size.width.max(1), size.height.max(1));
    let top = (f64::from(layout.content_top()) * window.scale_factor()).round() as u32;
    (w, h, top.min(h.saturating_sub(1)))
}

fn chrome_rect(window: &Window, layout: Layout) -> Rect {
    let (w, h, top) = physical_layout(window, layout);
    let height = if layout.expanded { h } else { top.max(1) };
    Rect { position: PhysicalPosition::new(0, 0).into(), size: PhysicalSize::new(w, height).into() }
}

fn content_rect(window: &Window, layout: Layout) -> Rect {
    let (w, h, top) = physical_layout(window, layout);
    Rect { position: PhysicalPosition::new(0, top as i32).into(), size: PhysicalSize::new(w, (h - top).max(1)).into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_unique_hex() {
        let a = new_token();
        let b = new_token();
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn shortcut_script_embeds_token_and_table() {
        let s = shortcut_script("abc123");
        assert!(s.contains("\"abc123\""));
        assert!(s.contains("function mbResolveShortcut"));
        assert!(s.contains("isTrusted"));
        assert!(s.contains("window.opener"), "popups get no shortcuts");
    }

    #[test]
    fn fullscreen_layout_hides_chrome() {
        assert_eq!(Layout { chrome_height: 82, fullscreen: true, expanded: false }.content_top(), 0);
        assert_eq!(Layout { chrome_height: 82, fullscreen: false, expanded: false }.content_top(), 82);
    }

    #[test]
    fn view_kinds_follow_the_url() {
        let page = |p: InternalPage| p.display_url();
        assert_eq!(ViewKind::for_url(&page(InternalPage::Settings)), ViewKind::Internal);
        assert_eq!(ViewKind::for_url(&page(InternalPage::History)), ViewKind::Internal);
        assert_eq!(ViewKind::for_url(&page(InternalPage::HttpsWarning)), ViewKind::Internal);
        assert_eq!(ViewKind::for_url(&page(InternalPage::Chrome)), ViewKind::Web);
        assert_eq!(ViewKind::for_url(&page(InternalPage::NewTab)), ViewKind::Web);
        assert_eq!(ViewKind::for_url("https://example.com/"), ViewKind::Web);
        // Unknown internal pages show the "not found" page in an internal view.
        assert_eq!(ViewKind::for_url(&format!("{PROTOCOL_SCHEME}://nope")), ViewKind::Internal);
    }

    #[test]
    fn window_icon_decodes_cleanly() {
        assert!(window_icon().is_some());
    }
}
