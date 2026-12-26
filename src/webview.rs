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

use std::cell::Cell;
use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::{CursorIcon, Icon, Theme, Window, WindowBuilder, WindowId};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{
    NewWindowResponse, PageLoadEvent, PermissionKind, PermissionResponse, Rect, WebContext, WebView, WebViewBuilder,
};

use crate::loads::LoadSeq;
use crate::app::{ScriptKind, UserEvent};
use crate::branding::PROTOCOL_SCHEME;
use crate::config::Paths;
use crate::favicons::SharedFavicons;
use crate::i18n;
use crate::ipc::Source;
use crate::platform::{
    self, ClearKinds, DownloadHooks, Engine, EngineOptions, EngineSwitches, NativeFilterFn, PrivacyRequestPolicy, TabHooks, TabSignal,
    WebViewHost, WindowThemeColors,
};
use crate::protocol::{self, InternalPage};
use crate::storage::{Job, StorageHandle};
use crate::tabs::{SplitOrientation, SplitView, TabId};

const WINDOW_ICON_PNG: &[u8] = include_bytes!("../assets/icons/gunwale-48.png");

/// How long to wait for the engine of a copy that just closed, and between two tries.
const PROFILE_BUSY_LIMIT: Duration = Duration::from_secs(10);
const PROFILE_BUSY_WAIT: Duration = Duration::from_millis(200);
/// The window is up and the first page is drawn by then.
const TIDY_AFTER_START: Duration = Duration::from_secs(4);
/// Views closed one after the other are cleaned up after together.
const TIDY_AFTER_CLOSE: Duration = Duration::from_secs(2);
/// The overlay is dropped after being hidden for this long.
const OVERLAY_IDLE: Duration = Duration::from_secs(60);
/// The same for one that was only prepared: the pointer passed and no panel was opened.
const OVERLAY_UNUSED: Duration = Duration::from_secs(8);

/// Decode the embedded 48x48 rounded-square PNG window icon once (< 1 KB compressed).
fn window_icon() -> Option<Icon> {
    static DECODED: OnceLock<Option<(Vec<u8>, u32, u32)>> = OnceLock::new();
    let cached = DECODED.get_or_init(|| {
        let img = image::load_from_memory(WINDOW_ICON_PNG).ok()?.to_rgba8();
        let (w, h) = img.dimensions();
        Some((img.into_raw(), w, h))
    });
    cached.as_ref().and_then(|(rgba, w, h)| Icon::from_rgba(rgba.clone(), *w, *h).ok())
}

/// Optional vertical tab sidebar side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarSide {
    #[default]
    None,
    Left,
    Right,
}

/// Inputs that decide where views go (logical pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub chrome_height: u32,
    pub sidebar_side: SidebarSide,
    pub sidebar_width: u32,
    /// How far the narrow sidebar opens over the page while the pointer is on it. The page moves
    /// aside by this much and keeps its size, so nothing in it is laid out again.
    pub sidebar_peek: u32,
    pub fullscreen: bool,
    /// The top bar fills the window (New Tab page).
    pub expanded: bool,
    /// It still does, over the page that replaces the New Tab page.
    pub covered: bool,
}

impl Layout {
    /// Top of the content area in logical pixels.
    pub fn content_top(&self) -> u32 {
        if self.fullscreen { 0 } else { self.chrome_height }
    }

    pub fn sidebar_px(&self) -> u32 {
        if self.fullscreen || self.sidebar_side == SidebarSide::None {
            0
        } else {
            self.sidebar_width
        }
    }

    /// Where the page starts, in physical pixels: `side` is the sidebar, `peek` what it shows more.
    fn content_x(&self, side: u32, peek: u32) -> i32 {
        match self.sidebar_side {
            SidebarSide::Left => (side + peek) as i32,
            SidebarSide::Right if side > 0 => -(peek as i32),
            SidebarSide::Right | SidebarSide::None => 0,
        }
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

/// The tab of a page. It can lose its page while that is still on the screen (`Views::hand_over`).
pub type Owner = Rc<Cell<TabId>>;

struct TabView {
    /// The tab that the page belongs to, for everything that it tells.
    owner: Owner,
    /// Before the view: it ends first.
    _address: platform::AddressWatch,
    view: WebView,
    token: String,
    kind: ViewKind,
    loads: ViewLoads,
    /// Whether the engine draws it, and where: asking again costs a call to another process.
    shown: Cell<bool>,
    bounds: Cell<Rect>,
}

/// What a minimized window does, where the engine doesn't see it by itself
/// (`platform::DRAWS_WHEN_MINIMIZED`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resting {
    No,
    /// Nothing is drawn since then.
    Since(Instant),
    /// It gave its memory back too.
    Deeply,
}

/// A window that is minimized for a shorter time comes back with everything at hand.
const REST_DEEPLY_AFTER: Duration = Duration::from_secs(30);

/// Move a view that is not already there.
fn place(view: &WebView, last: &Cell<Rect>, bounds: Rect) {
    if last.get() == bounds {
        return;
    }
    match view.set_bounds(bounds) {
        Ok(()) => last.set(bounds),
        Err(e) => tracing::warn!("set_bounds failed: {e}"),
    }
}

/// The loads of a view. They are over when it goes: reports of it can still be on their way.
struct ViewLoads(LoadSeq);

impl Drop for ViewLoads {
    fn drop(&mut self) {
        self.0.begin();
    }
}

struct Overlay {
    view: WebView,
    bounds: Cell<Rect>,
    visible: bool,
    hidden_since: Instant,
    /// A panel was asked for, not only prepared.
    used: bool,
    /// A newer view was created on top of it (engines that cannot re-order).
    covered: bool,
}

/// The file with the picture of the New Tab page.
type WallpaperSlot = Arc<RwLock<Option<PathBuf>>>;

pub struct Views {
    // Field order matters for drop order: web views first, then the engine
    // state, context, host and finally the window.
    tabs: HashMap<TabId, TabView>,
    split: Option<SplitView>,
    overlay: Option<Overlay>,
    chrome: WebView,
    engine: Engine,
    context: WebContext,
    host: WebViewHost,
    pub window: Window,
    window_id: WindowId,
    proxy: EventLoopProxy<UserEvent>,
    switches: EngineSwitches,
    is_private: bool,
    /// What pages are told about light and dark.
    dark_pages: bool,
    /// See [`EngineOptions::remember_forms`].
    remember_forms: bool,
    bg_rgba: (u8, u8, u8, u8),
    language: Arc<RwLock<String>>,
    wallpaper: WallpaperSlot,
    favicons: SharedFavicons,
    storage: StorageHandle,
    downloads: DownloadHooks,
    /// Whether this window refuses permission requests; the open pages read it too.
    refuse_permissions: Arc<AtomicBool>,
    /// Until when new pages say that they are used (Unix milliseconds).
    used_until: u64,
    /// When to give back the memory that a view (or the start of the window) left behind.
    tidy_at: Option<Instant>,
    chrome_bounds: Cell<Rect>,
    chrome_shown: bool,
    /// Whether the top bar covers the window with the New Tab page.
    shows_new_tab: bool,
    /// The engine was told to draw nothing, because the window is minimized.
    resting: Resting,
    /// Size and scale of the window when the views were placed.
    placed_in: Option<(PhysicalSize<u32>, f64)>,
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

/// Part of [`shortcut_script`] where the previous tab stays over the next one until that one is
/// drawn. The first frame after a page becomes visible is on its way when the second one starts.
const DRAWN_SCRIPT: &str = r#"
  var frame = window.requestAnimationFrame.bind(window);
  function drawn() {
    if (document.visibilityState !== "visible") return;
    frame(function () {
      frame(function () { send('{"cmd":"pageDrawn","token":"' + TOKEN + '"}'); });
    });
  }
  document.addEventListener("visibilitychange", drawn, true);
  drawn();"#;

/// Part of [`shortcut_script`] where the engine asks for the tab of a link without saying how it was
/// clicked (`platform::TELLS_LINK_CLICKS`). A click with the keyboard comes here too.
const LINK_CLICK_SCRIPT: &str = r#"
  function clicked(e) {
    if (!e.isTrusted || !(e.button === 1 || (e.button === 0 && e.ctrlKey))) return;
    send('{"cmd":"linkClicked","token":"' + TOKEN + '","shift":' + !!e.shiftKey + '}');
  }
  window.addEventListener("click", clicked, true);
  window.addEventListener("auxclick", clicked, true);"#;

/// Part of [`shortcut_script`] where the program doesn't see the clicks, keys and scrolling of a page
/// (`platform::SEES_INPUT`): the page tells, at most once a second and only `until` that time (Unix
/// milliseconds). After it no update restarts the browser by itself any more.
fn used_script(until: u64) -> String {
    format!(
        r#"
  var now = Date.now, off = window.removeEventListener.bind(window), told = 0;
  var types = ["pointerdown", "keydown", "wheel"], how = {{ capture: true, passive: true }};
  function used(e) {{
    var at = now();
    if (at > {until}) {{
      for (var i = 0; i < 3; i++) off(types[i], used, how);
    }} else if (e.isTrusted && at - told >= 1000) {{
      told = at;
      send('{{"cmd":"pageUsed","token":"' + TOKEN + '"}}');
    }}
  }}
  for (var i = 0; i < 3; i++) window.addEventListener(types[i], used, how);"#
    )
}

fn unix_millis() -> u64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis() as u64)
}

/// What a view does when its page asks for a new tab.
fn new_tab_handler(
    proxy: EventLoopProxy<UserEvent>,
    window: tao::window::WindowId,
    opener: Owner,
) -> impl Fn(String, wry::NewWindowFeatures) -> NewWindowResponse + 'static {
    move |url, _| {
        let click = platform::link_click_now();
        let _ = proxy.send_event(UserEvent::NewWindowRequested { window, opener: opener.get(), url, click });
        NewWindowResponse::Deny
    }
}

/// Initialization script for the pages of tabs, with the tab's token sealed in a closure. It captures
/// the native message function at document start, so later page scripts cannot intercept the
/// token, and it ignores synthetic (untrusted) key events. It tells when Escape is pressed, which
/// pages use too; the other shortcuts never reach a page (`crate::keys`). Popup windows (which have an
/// opener) get nothing. `used_until`: see [`used_script`]; nothing is added once it is over.
/// The first key that writes in a field is told too, once for each page and without the key: the Memory
/// Saver has to know that there may be something to lose.
/// Where the engine doesn't say how a link was clicked, the page does ([`LINK_CLICK_SCRIPT`]).
fn shortcut_script(token: &str, used_until: u64) -> String {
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
  var typed = false;
  function writes(e) {{
    var t = e.composedPath()[0], key = e.key || "";
    if (key.length === 1 ? (e.ctrlKey || e.metaKey) && !e.altKey && !/v/i.test(key) : key !== "Process") return false;
    return t.isContentEditable || t.tagName === "TEXTAREA" || t.tagName === "INPUT";
  }}
  window.addEventListener("keydown", function (e) {{
    if (!e.isTrusted) return;
    if (e.key === "Escape" && !e.ctrlKey && !e.metaKey && !e.altKey) {{
      send('{{"cmd":"shortcut","action":"escape","token":"' + TOKEN + '"}}');
    }} else if (!typed && writes(e)) {{
      typed = true;
      send('{{"cmd":"pageTyped","token":"' + TOKEN + '"}}');
    }}
  }}, true);{clicks}{drawn}{used}
}})();"#,
        clicks = if platform::TELLS_LINK_CLICKS { "" } else { LINK_CLICK_SCRIPT },
        drawn = if platform::SHOWS_BEFORE_DRAWING { DRAWN_SCRIPT } else { "" },
        used = if used_until > unix_millis() { used_script(used_until) } else { String::new() }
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
        switches: EngineSwitches,
        is_private: bool,
        maximized: bool,
        theme_colors: WindowThemeColors,
        title: &str,
        language: &str,
        favicons: SharedFavicons,
        storage: StorageHandle,
        downloads: DownloadHooks,
        filter_rules: NativeFilterFn,
    ) -> Result<Self, ViewError> {
        let bg_rgba = (theme_colors.bg.0, theme_colors.bg.1, theme_colors.bg.2, 255);
        let mut wb = WindowBuilder::new()
            .with_title(title)
            .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 820.0))
            .with_min_inner_size(tao::dpi::LogicalSize::new(560.0, 360.0))
            .with_theme(Some(if theme_colors.dark { Theme::Dark } else { Theme::Light }))
            .with_background_color(bg_rgba);
        wb = platform::configure_window_builder(wb);
        if let Some(icon) = window_icon() {
            wb = wb.with_window_icon(Some(icon));
        }
        let window = wb.build(target).map_err(ViewError::Window)?;
        let window_id = window.id();
        platform::apply_window_theme(&window, theme_colors);
        {
            let win_proxy = proxy.clone();
            platform::install_window_hooks(
                &window,
                std::rc::Rc::new(move |signal| {
                    let _ = win_proxy.send_event(UserEvent::WindowSignal { window: window_id, signal });
                }),
            );
        }
        // After the hooks, which follow the state of the window, and before anything is drawn.
        if maximized {
            window.set_maximized(true);
        }
        let host = WebViewHost::new(&window);
        let mut context = WebContext::new(Some(web_data_dir));
        let language = Arc::new(RwLock::new(language.to_string()));
        let wallpaper: WallpaperSlot = Arc::new(RwLock::new(None));

        let chrome = {
            let options = EngineOptions {
                switches,
                is_chrome: true,
                is_private,
                dark_pages: theme_colors.dark_pages,
                remember_forms: true,
                block_third_party_cookies: false,
                block_webgl: false,
                webrtc_ip_protection: false,
            };
            // Opened again right after it closed, or after an update: the engine of the old copy can
            // still be putting the profile away.
            let give_up = Instant::now() + PROFILE_BUSY_LIMIT;
            loop {
                let ipc_proxy = proxy.clone();
                let register = !context.is_custom_protocol_registered(PROTOCOL_SCHEME);
                let builder = WebViewBuilder::new_with_web_context(&mut context);
                let builder = with_protocol(
                    builder,
                    Arc::clone(&language),
                    Arc::clone(&wallpaper),
                    register,
                    &favicons,
                    &storage,
                )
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
                match host.build(&window, builder) {
                    Err(e) if platform::is_profile_busy(&e) && Instant::now() < give_up => {
                        tracing::info!("the profile is still in use; trying again");
                        std::thread::sleep(PROFILE_BUSY_WAIT);
                    }
                    built => break built?,
                }
            }
        };
        let engine = Engine::new(&chrome, paths, downloads.clone(), filter_rules);
        {
            let sig_proxy = proxy.clone();
            engine.set_window_signal_handler(std::rc::Rc::new(move |signal| {
                let _ = sig_proxy.send_event(UserEvent::WindowSignal { window: window_id, signal });
            }));
        }
        engine.watch_keys(&chrome);

        let views = Self {
            tabs: HashMap::new(),
            split: None,
            overlay: None,
            chrome,
            engine,
            context,
            host,
            window,
            window_id,
            proxy,
            switches,
            is_private,
            dark_pages: theme_colors.dark_pages,
            remember_forms: true,
            bg_rgba,
            language,
            wallpaper,
            favicons,
            storage,
            downloads,
            refuse_permissions: Arc::new(AtomicBool::new(true)),
            used_until: 0,
            tidy_at: Some(Instant::now() + TIDY_AFTER_START),
            chrome_bounds: Cell::default(),
            chrome_shown: true,
            shows_new_tab: layout.expanded,
            resting: Resting::No,
            placed_in: None,
        };
        // The New Tab page asks for a wallpaper.
        platform::attach_file_inputs(&views.chrome, views.text());
        Ok(views)
    }

    pub fn window_id(&self) -> WindowId {
        self.window_id
    }

    /// The pages made from now on tell for this long that the person uses them.
    pub fn ask_for_use(&mut self, time: Duration) {
        self.used_until = unix_millis() + time.as_millis() as u64;
    }

    pub fn set_window_theme(&mut self, colors: WindowThemeColors) {
        self.dark_pages = colors.dark_pages;
        self.bg_rgba = (colors.bg.0, colors.bg.1, colors.bg.2, 255);
        self.window.set_theme(Some(if colors.dark { Theme::Dark } else { Theme::Light }));
        platform::apply_window_theme(&self.window, colors);
        platform::set_page_theme(&self.chrome, colors.dark_pages);
        if platform::PAGE_THEME_PER_VIEW {
            for t in self.tabs.values().filter(|t| t.kind == ViewKind::Web) {
                platform::set_page_theme(&t.view, colors.dark_pages);
            }
        }
    }

    /// Interface text in the language in use at the time of the call.
    pub fn text(&self) -> Rc<dyn Fn(&str) -> String> {
        let language = Arc::clone(&self.language);
        Rc::new(move |key| i18n::t(language.read().as_deref().map_or("en", String::as_str), key))
    }

    pub fn set_language(&self, lang: &str) {
        if let Ok(mut guard) = self.language.write() {
            *guard = lang.to_string();
        }
    }

    pub fn set_wallpaper(&self, file: Option<PathBuf>) {
        if let Ok(mut guard) = self.wallpaper.write() {
            *guard = file;
        }
    }

    pub fn set_titlebar_metrics(&self, metrics: platform::TitlebarMetrics) {
        platform::set_titlebar_metrics(&self.window, metrics);
    }

    pub fn minimize(&self) {
        platform::minimize_window(&self.window);
    }

    pub fn toggle_maximize(&self) -> bool {
        platform::toggle_maximize_window(&self.window)
    }

    pub fn close_window(&self) {
        platform::close_window(&self.window);
    }

    pub fn start_drag(&self) {
        platform::start_drag_window(&self.window);
    }

    pub fn is_maximized(&self) -> bool {
        platform::is_window_maximized(&self.window)
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Follow the privacy settings from now on, also in the pages that are open.
    pub fn set_privacy_policy(&self, policy: PrivacyRequestPolicy) {
        self.refuse_permissions.store(policy.clipboard_permissions_guard, Ordering::Relaxed);
        self.engine.set_privacy_policy(policy);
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

    /// The tabs that are awake, with what their views show.
    pub fn awake(&self) -> impl Iterator<Item = (TabId, ViewKind)> + '_ {
        self.tabs.iter().map(|(id, tab)| (*id, tab.kind))
    }

    pub fn kind(&self, id: TabId) -> Option<ViewKind> {
        self.tabs.get(&id).map(|t| t.kind)
    }

    pub fn token(&self, id: TabId) -> Option<&str> {
        self.tabs.get(&id).map(|t| t.token.as_str())
    }

    pub fn verify_tab_token(&self, id: TabId, token: &str) -> bool {
        let Some(expected) = self.tabs.get(&id).map(|t| t.token.as_bytes()) else {
            return false;
        };
        let given = token.as_bytes();
        expected.len() == given.len() && expected.iter().zip(given).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
    }

    pub fn open_devtools(&self, id: TabId) {
        if let Some(t) = self.tabs.get(&id) {
            platform::open_devtools(&t.view);
        }
    }

    /// Logical `(x, y)` origin of a tab's web view inside the window.
    pub fn tab_origin(&self, id: TabId, layout: Layout) -> (f64, f64) {
        let rect = if !layout.expanded
            && let Some(sv) =
                self.split.filter(|sv| self.tabs.contains_key(&sv.primary) && self.tabs.contains_key(&sv.secondary))
        {
            let (rect_a, rect_b) = split_rects(&self.window, layout, sv);
            if id == sv.primary {
                rect_a
            } else if id == sv.secondary {
                rect_b
            } else {
                content_rect(&self.window, layout)
            }
        } else {
            content_rect(&self.window, layout)
        };
        let scale = self.window.scale_factor().max(0.5);
        let pos = rect.position.to_logical::<f64>(scale);
        (pos.x, pos.y)
    }

    pub fn awake_count(&self) -> usize {
        self.tabs.len()
    }

    /// Create the web view for a tab (new tab, waking a sleeping one, or a
    /// move between internal pages and websites).
    #[allow(clippy::too_many_arguments)]
    pub fn create_tab_view(
        &mut self,
        owner: Owner,
        display_url: &str,
        visible: bool,
        layout: Layout,
        hooks: TabHooks,
        privacy_opts: TabPrivacyOptions,
        privacy_script: &str,
        inject_login_detector: bool,
    ) -> Result<(), ViewError> {
        let kind = ViewKind::for_url(display_url);
        let token = new_token();
        let shortcuts = shortcut_script(&token, self.used_until);
        let options = EngineOptions {
            switches: self.switches,
            is_chrome: false,
            is_private: self.is_private,
            dark_pages: self.dark_pages,
            remember_forms: self.remember_forms,
            block_third_party_cookies: privacy_opts.block_third_party_cookies,
            block_webgl: privacy_opts.block_webgl,
            webrtc_ip_protection: privacy_opts.webrtc_ip_protection,
        };
        let bounds = content_rect(&self.window, layout);
        let load_url = protocol::to_load_url(display_url);
        let window_id = self.window_id;

        let (ipc_proxy, ipc_owner) = (self.proxy.clone(), Rc::clone(&owner));
        let (title_proxy, title_owner) = (self.proxy.clone(), Rc::clone(&owner));
        let (load_proxy, load_owner) = (self.proxy.clone(), Rc::clone(&owner));
        let (nav_proxy, nav_owner) = (self.proxy.clone(), Rc::clone(&owner));

        // Websites get nothing from it, and WebView2 would answer every address that starts with
        // `https://<scheme>.` with it, real websites too.
        let register =
            kind == ViewKind::Internal && !self.context.is_custom_protocol_registered(PROTOCOL_SCHEME);
        let builder = WebViewBuilder::new_with_web_context(&mut self.context);
        // External websites use the standard white canvas (#FFFFFF) so pages
        // without an explicit body background-color never become unreadable on dark chrome.
        let view_bg = if kind == ViewKind::Web { (255, 255, 255, 255) } else { self.bg_rgba };
        let mut builder = with_protocol(
            builder,
            Arc::clone(&self.language),
            Arc::clone(&self.wallpaper),
            register,
            &self.favicons,
            &self.storage,
        )
            .with_url(load_url)
            .with_bounds(bounds)
            .with_visible(visible)
            .with_focused(visible)
            .with_background_color(view_bg)
            .with_clipboard(true)
            .with_ipc_handler(move |req| {
                let _ = ipc_proxy.send_event(UserEvent::Ipc {
                    window: window_id,
                    source: Source::Tab(ipc_owner.get()),
                    url: req.uri().to_string(),
                    body: req.into_body(),
                });
            })
            .with_document_title_changed_handler(move |title| {
                let tab = title_owner.get();
                let _ = title_proxy.send_event(UserEvent::TitleChanged { window: window_id, tab, title });
            })
            .with_on_page_load_handler(move |event, url| {
                let finished = matches!(event, PageLoadEvent::Finished);
                let tab = load_owner.get();
                let _ = load_proxy.send_event(UserEvent::PageLoad { window: window_id, tab, finished, url });
            });

        builder = match kind {
            ViewKind::Internal => {
                let builder = builder
                    .with_devtools(cfg!(debug_assertions))
                    .with_initialization_script_for_main_only(shortcuts, true)
                    .with_new_window_req_handler(new_tab_handler(self.proxy.clone(), window_id, Rc::clone(&owner)));
                platform::relate_to_chrome(builder, &self.chrome)
            }
            ViewKind::Web => {
                let mut builder =
                    builder.with_devtools(true).with_initialization_script_for_main_only(shortcuts, true);
                // Performance rule: inject zero bytes when privacy script is empty.
                if !privacy_script.is_empty() {
                    builder = builder.with_initialization_script(privacy_script);
                }
                if !self.is_private && inject_login_detector {
                    let login_js = crate::autofill::build_login_detector_script(&token);
                    if !login_js.is_empty() {
                        builder = builder.with_initialization_script_for_main_only(login_js, true);
                    }
                }
                if !platform::NATIVE_POPUPS {
                    let signal = Rc::clone(&hooks.signal);
                    let new_tab = new_tab_handler(self.proxy.clone(), window_id, Rc::clone(&owner));
                    builder = builder.with_new_window_req_handler(move |url, features| {
                        // A sized window.open() (sign-in popups) keeps a real
                        // popup with window.opener; everything else is a tab.
                        if features.size.is_some() && cfg!(target_os = "windows") {
                            signal(TabSignal::PopupOpened);
                            return NewWindowResponse::Allow;
                        }
                        new_tab(url, features)
                    });
                }
                if !platform::NATIVE_PERMISSIONS {
                    builder = builder.with_permission_handler(permission_answer(self.refuse_permissions.clone()));
                }
                if !platform::NATIVE_DOWNLOADS {
                    builder = with_portable_downloads(builder, &self.downloads, hooks.signal.clone());
                }
                builder
            }
        };
        let may_load: Rc<dyn Fn(&str) -> bool> = match kind {
            // Internal views only ever show internal pages; anything else (a link to a website, the
            // New Tab page) moves the tab to a fresh view of the right kind.
            ViewKind::Internal => Rc::new(move |url| {
                if protocol::loads_in_internal_view(url) || url == "about:blank" {
                    return true;
                }
                let url = url.to_string();
                let _ = nav_proxy.send_event(UserEvent::CrossNavigate { window: window_id, tab: nav_owner.get(), url });
                false
            }),
            // Websites can never navigate to our internal pages.
            ViewKind::Web => Rc::new(|url| !protocol::is_internal(url)),
        };
        if !platform::NATIVE_NAVIGATION {
            let may_load = Rc::clone(&may_load);
            builder = builder.with_navigation_handler(move |url| may_load(&url));
        }
        let builder = platform::share_engine(builder, &self.chrome);
        let builder = platform::configure_builder(builder, options);
        let view = self.host.build(&self.window, builder)?;
        platform::decide_navigation(&view, may_load, Rc::clone(&hooks.signal));
        platform::attach_file_inputs(&view, Rc::clone(&hooks.text));
        let loads = ViewLoads(hooks.loads.clone());
        let address = platform::watch_address(&view, Rc::clone(&hooks.signal));
        self.engine.watch_keys(&view);
        match kind {
            ViewKind::Web => self.engine.attach_tab(&view, hooks),
            ViewKind::Internal => self.engine.attach_menu(&view, hooks.signal),
        }
        self.tabs.insert(
            owner.get(),
            TabView {
                owner,
                _address: address,
                view,
                token,
                kind,
                loads,
                shown: Cell::new(visible),
                bounds: Cell::new(bounds),
            },
        );
        if let Some(o) = &mut self.overlay {
            o.covered = true;
        }
        Ok(())
    }

    /// Drop a tab's web view, releasing the engine resources behind it.
    pub fn destroy_tab_view(&mut self, id: TabId) -> bool {
        self.remove_tab_view(id, drop)
    }

    /// The tab closed or sleeps: its page must end too, also one that does not answer.
    pub fn close_tab_view(&mut self, id: TabId) -> bool {
        self.remove_tab_view(id, platform::let_go)
    }

    fn remove_tab_view(&mut self, id: TabId, end: fn(WebView)) -> bool {
        let view = self.tabs.remove(&id).map(|t| t.view);
        let removed = view.is_some();
        if let Some(view) = view {
            end(view);
            self.tidy_at = Some(Instant::now() + TIDY_AFTER_CLOSE);
        }
        if removed && self.tabs.capacity() > self.tabs.len().saturating_mul(4) + 16 {
            self.tabs.shrink_to_fit();
        }
        removed
    }

    /// The page of a tab goes to another id, with all that it still tells: the tab gets another view.
    pub fn hand_over(&mut self, id: TabId, to: TabId) -> bool {
        let Some(view) = self.tabs.remove(&id) else { return false };
        view.owner.set(to);
        self.tabs.insert(to, view);
        true
    }

    /// The browser is about to load something else: failures reported until then are old news.
    pub fn new_load(&self, id: TabId) {
        if let Some(t) = self.tabs.get(&id) {
            t.loads.0.begin();
        }
    }

    pub fn set_tab_visible(&self, id: TabId, visible: bool, can_suspend: bool) {
        let Some(t) = self.tabs.get(&id) else { return };
        if visible {
            self.wake(id, t);
            platform::raise(&t.view);
            platform::focus_view(&t.view);
        } else {
            if t.shown.replace(false)
                && let Err(e) = t.view.set_visible(false)
            {
                tracing::warn!("set_visible failed for tab {id}: {e}");
            }
            platform::set_background(&t.view, true, can_suspend);
        }
    }

    /// Whether the view of a tab is out of sight already.
    pub fn is_put_away(&self, id: TabId) -> bool {
        self.tabs.get(&id).is_some_and(|t| !t.shown.get())
    }

    /// Stop drawing while the window is minimized, and go on when it is back. The views keep their
    /// size: ones that shrink to nothing with the window are drawn from the start again, and the
    /// window stays empty meanwhile. Returns whether the window is minimized.
    pub fn rest_while_minimized(&mut self) -> bool {
        let minimized = platform::DRAWS_WHEN_MINIMIZED && self.window.is_minimized();
        if minimized != (self.resting != Resting::No) {
            if self.resting == Resting::Deeply {
                self.shown_views(|_| true).for_each(|view| platform::set_background(view, false, false));
            }
            self.resting = if minimized { Resting::Since(Instant::now()) } else { Resting::No };
            let overlay = self.overlay.iter().filter(|o| o.visible).map(|o| &o.view);
            let chrome = self.chrome_shown.then_some(&self.chrome);
            let tabs = self.tabs.values().filter(|t| t.shown.get()).map(|t| &t.view);
            for view in tabs.chain(chrome).chain(overlay) {
                platform::set_drawn(view, !minimized);
            }
        }
        minimized
    }

    /// The tabs on screen that `which` accepts, and the top bar.
    fn shown_views(&self, which: impl Fn(TabId) -> bool) -> impl Iterator<Item = &WebView> {
        let tabs = self.tabs.iter().filter(move |(id, t)| t.shown.get() && which(**id)).map(|(_, t)| &t.view);
        tabs.chain([&self.chrome])
    }

    /// Give memory back once the window has been minimized for a while. Pages go on working, and one
    /// that is `busy` (it plays or loads) isn't touched. Returns when to ask again.
    pub fn rest_deeply(&mut self, now: Instant, busy: impl Fn(TabId) -> bool) -> Option<Instant> {
        let Resting::Since(since) = self.resting else { return None };
        if now < since + REST_DEEPLY_AFTER {
            return Some(since + REST_DEEPLY_AFTER);
        }
        self.shown_views(|id| !busy(id)).for_each(|view| platform::set_background(view, true, false));
        self.resting = Resting::Deeply;
        platform::trim_working_set();
        None
    }

    /// Make the engine draw a tab that was hidden, and maybe suspended.
    fn wake(&self, id: TabId, t: &TabView) {
        if t.shown.get() {
            return;
        }
        platform::set_background(&t.view, false, false);
        match t.view.set_visible(true) {
            Ok(()) => t.shown.set(true),
            Err(e) => tracing::warn!("set_visible failed for tab {id}: {e}"),
        }
    }

    /// Whether the New Tab page is on the screen.
    pub fn shows_new_tab(&self) -> bool {
        self.shows_new_tab && self.chrome_shown
    }

    /// Show a tab under the `leaving` ones, or under the New Tab page. Its place has to be right before
    /// it shows: raising the others afterwards lets it flash.
    pub fn show_tab_under(&self, id: TabId, leaving: &[TabId], under_new_tab: bool) {
        let Some(t) = self.tabs.get(&id) else { return };
        if under_new_tab {
            platform::place_under(&t.view, &self.chrome);
        } else {
            self.stack(leaving, Some(&t.view));
        }
        self.wake(id, t);
        platform::focus_view(&t.view);
    }

    /// The New Tab page, which the top bar draws, comes next: the `leaving` tabs stay on screen. The
    /// top bar waits under them, because raising it here showed it for a frame.
    pub fn show_new_tab_under(&self, leaving: &[TabId]) {
        self.stack(leaving, None);
    }

    /// Put a tab that is drawn over all the others. One without a view shows the New Tab page.
    pub fn bring_to_front(&self, id: TabId) {
        platform::raise(self.tabs.get(&id).map_or(&self.chrome, |t| &t.view));
    }

    /// Keep the `leaving` tabs over the others, the first one on top, and `next` right under them.
    /// From the top down, so that nothing covers the one on screen in between.
    fn stack(&self, leaving: &[TabId], next: Option<&WebView>) {
        let mut above = None;
        for view in leaving.iter().filter_map(|id| self.tabs.get(id)).map(|t| &t.view).chain(next) {
            match above {
                Some(above) => platform::place_under(view, above),
                None => platform::raise(view),
            }
            above = Some(view);
        }
    }

    pub fn focus_tab(&self, id: TabId) {
        if let Some(t) = self.tabs.get(&id) {
            platform::focus_view(&t.view);
        }
    }

    pub fn focus_chrome(&self) {
        platform::focus_view(&self.chrome);
    }

    pub fn set_split(&mut self, split: Option<SplitView>) {
        self.split = split;
    }

    /// Whether the pointer is on the bar between the two split tabs.
    pub fn pointer_on_split_bar(&self, layout: Layout) -> bool {
        if layout.expanded {
            return false;
        }
        let (Some(sv), Some((x, y))) = (self.split, platform::pointer_in_window(&self.window)) else { return false };
        let (first, _) = split_rects(&self.window, layout, sv);
        let pos: PhysicalPosition<f64> = first.position.to_physical(1.0);
        let size: PhysicalSize<f64> = first.size.to_physical(1.0);
        let gap = f64::from(split_gap(&self.window));
        match sv.orientation {
            SplitOrientation::Horizontal => {
                let edge = pos.x + size.width;
                y >= pos.y && x >= edge && x < edge + gap
            }
            SplitOrientation::Vertical => {
                let edge = pos.y + size.height;
                x >= pos.x && y >= edge && y < edge + gap
            }
        }
    }

    /// Split ratio that puts the bar under the pointer.
    pub fn split_ratio_at_pointer(&self, layout: Layout) -> Option<f32> {
        let sv = self.split?;
        let (x, y) = platform::pointer_in_window(&self.window)?;
        let (w, h, top, side) = physical_layout(&self.window, layout);
        let gap = split_gap(&self.window);
        Some(match sv.orientation {
            SplitOrientation::Horizontal => {
                let start = if layout.sidebar_side == SidebarSide::Left { side } else { 0 };
                split_ratio_at(x, start, w - side, gap)
            }
            SplitOrientation::Vertical => split_ratio_at(y, top, h.saturating_sub(top), gap),
        })
    }

    pub fn set_split_cursor(&self, on_bar: bool) {
        self.window.set_cursor_icon(match self.split {
            Some(sv) if on_bar && sv.orientation == SplitOrientation::Horizontal => CursorIcon::ColResize,
            Some(_) if on_bar => CursorIcon::RowResize,
            _ => CursorIcon::Default,
        });
    }

    pub fn tab_memory_mb(&self, id: TabId) -> Option<f32> {
        self.tabs.get(&id).and_then(|t| platform::tab_memory_mb(&t.view))
    }

    pub fn pick_folder(&self, initial: Option<&std::path::Path>) -> Option<PathBuf> {
        platform::pick_folder(&self.window, initial)
    }

    pub fn pick_save_file(&self, default_dir: Option<&std::path::Path>, suggested_name: &str) -> Option<PathBuf> {
        platform::pick_save_file(&self.window, default_dir, suggested_name)
    }

    pub fn hwnd_raw(&self) -> isize {
        platform::window_hwnd_raw(&self.window)
    }

    /// Recompute every bound after a resize, DPI change or layout switch.
    /// `leaving` tabs keep their place: they are on screen only until the active one is drawn.
    pub fn relayout(&mut self, layout: Layout, leaving: &[TabId]) {
        if self.rest_while_minimized() {
            return;
        }
        // Some systems count from the bottom of the window: the same place is another one then.
        let window = (self.window.inner_size(), self.window.scale_factor());
        if self.placed_in != Some(window) {
            self.placed_in = Some(window);
            for last in self.tabs.values().map(|t| &t.bounds).chain([&self.chrome_bounds]) {
                last.set(Rect::default());
            }
        }
        place(&self.chrome, &self.chrome_bounds, chrome_rect(&self.window, layout));
        self.shows_new_tab = layout.expanded || layout.covered;
        let show_chrome = layout.expanded || !layout.fullscreen;
        if self.chrome_shown != show_chrome && self.chrome.set_visible(show_chrome).is_ok() {
            self.chrome_shown = show_chrome;
        }
        let rect = content_rect(&self.window, layout);
        let active_split = if !layout.expanded {
            self.split.filter(|sv| self.tabs.contains_key(&sv.primary) && self.tabs.contains_key(&sv.secondary))
        } else {
            None
        };
        if let Some(sv) = active_split {
            let (rect_a, rect_b) = split_rects(&self.window, layout, sv);
            for (id, t) in &self.tabs {
                let target = if *id == sv.primary {
                    rect_a
                } else if *id == sv.secondary {
                    rect_b
                } else {
                    rect
                };
                place(&t.view, &t.bounds, target);
            }
        } else {
            for (_, t) in self.tabs.iter().filter(|(id, _)| !leaving.contains(id)) {
                place(&t.view, &t.bounds, rect);
            }
        }
        if platform::CAN_RAISE
            && let Some(o) = &self.overlay
            && o.visible
        {
            platform::raise(&o.view);
        }
    }

    /// The windows that sites opened end with this one.
    pub fn close_popups(&self) {
        let closed = platform::close_popups(&self.chrome);
        if closed > 0 {
            tracing::info!("closed {closed} window(s) of sites");
        }
    }

    /// Window size in logical pixels.
    pub fn window_size(&self) -> (f64, f64) {
        window_logical_size(&self.window)
    }

    /// Tooltips the system already has for what is under the pointer, in the top bar and `tab`.
    pub fn allow_tooltips(&self, tab: Option<TabId>, allow: bool) {
        platform::allow_tooltip(&self.chrome, allow);
        if let Some(t) = tab.and_then(|id| self.tabs.get(&id)) {
            platform::allow_tooltip(&t.view, allow);
        }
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

    /// Run an editing command where the page has the keyboard, natively or with `script`.
    pub fn edit(&self, id: TabId, command: &str, script: &str) {
        if let Some(t) = self.tabs.get(&id)
            && !platform::edit(&t.view, command)
        {
            self.eval_tab(id, script);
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

    /// Whether the engine keeps what is typed in the forms of websites.
    pub fn set_remember_forms(&mut self, on: bool) {
        if std::mem::replace(&mut self.remember_forms, on) != on {
            platform::remember_forms(&self.chrome, on);
        }
    }

    /// Clear what the engine keeps. `done` may run on any thread.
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

    /// Create the overlay view if needed, for a panel that opens now or (`open` false) may open
    /// soon. Returns true if it was just created (its page is not ready yet).
    pub fn ensure_overlay(&mut self, open: bool) -> Result<bool, ViewError> {
        if self.overlay.as_ref().is_some_and(|o| o.covered && !platform::CAN_RAISE) {
            self.overlay = None;
        }
        if let Some(o) = &mut self.overlay {
            // It must not be dropped while its panel is on the way.
            o.hidden_since = Instant::now();
            o.used |= open;
            return Ok(false);
        }
        let options = EngineOptions {
            switches: self.switches,
            is_chrome: true,
            is_private: self.is_private,
            dark_pages: self.dark_pages,
            remember_forms: self.remember_forms,
            block_third_party_cookies: false,
            block_webgl: false,
            webrtc_ip_protection: false,
        };
        let ipc_proxy = self.proxy.clone();
        let window_id = self.window_id;
        let register = !self.context.is_custom_protocol_registered(PROTOCOL_SCHEME);
        let builder = WebViewBuilder::new_with_web_context(&mut self.context);
        let builder = with_protocol(
            builder,
            Arc::clone(&self.language),
            Arc::clone(&self.wallpaper),
            register,
            &self.favicons,
            &self.storage,
        )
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
        let builder = platform::share_engine(builder, &self.chrome);
        let builder = platform::configure_builder(builder, options);
        let view = self.host.build(&self.window, builder)?;
        self.engine.watch_keys(&view);
        self.overlay = Some(Overlay { view, bounds: Cell::default(), visible: false, hidden_since: Instant::now(), used: open, covered: false });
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
        place(&o.view, &o.bounds, bounds);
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

    /// Whether [`tidy_memory`](Self::tidy_memory) has something to do now, with no site open.
    pub fn idle_without_sites(&self, now: Instant) -> bool {
        self.tidy_at.is_some_and(|at| now >= at) && !self.tabs.values().any(|t| t.kind == ViewKind::Web)
    }

    /// Give freed memory back to the system when it is time. Returns when to check again.
    pub fn tidy_memory(&mut self, now: Instant) -> Option<Instant> {
        if self.tidy_at.is_some_and(|at| now >= at) {
            self.tidy_at = None;
            platform::release_freed_memory();
        }
        self.tidy_at
    }

    /// Drop the overlay if it has been hidden long enough. Returns true if
    /// it was dropped. `due` is when to check again.
    pub fn drop_idle_overlay(&mut self, now: Instant) -> (bool, Option<Instant>) {
        match &self.overlay {
            Some(o) if !o.visible => {
                let at = o.hidden_since + if o.used { OVERLAY_IDLE } else { OVERLAY_UNUSED };
                if now >= at {
                    self.overlay = None;
                    self.tidy_at = Some(now + TIDY_AFTER_CLOSE);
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
/// Favicons are served from memory or read from the database, and the New Tab
/// picture from its file, on the storage thread: the UI thread never waits for disk.
fn with_protocol<'a>(
    builder: WebViewBuilder<'a>,
    language: Arc<RwLock<String>>,
    wallpaper: WallpaperSlot,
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
        if protocol::is_wallpaper_url(&uri) {
            match wallpaper.read().ok().and_then(|g| g.clone()) {
                Some(path) => storage.send(Job::ReadFile {
                    path,
                    respond: Box::new(move |file| responder.respond(protocol::wallpaper_response(file))),
                }),
                None => responder.respond(protocol::wallpaper_response(None)),
            }
            return;
        }
        let lang = language.read().map(|g| g.clone()).unwrap_or_else(|_| "en".to_string());
        responder.respond(protocol::handle(&request, &lang));
    })
}

/// Answer to a page that asks for a permission, for the engines that leave it
/// to wry (macOS). `Default` lets the system ask the person, site by site.
fn permission_answer(refuse: Arc<AtomicBool>) -> impl Fn(PermissionKind) -> PermissionResponse + Send + Sync {
    move |_| {
        if refuse.load(Ordering::Relaxed) { PermissionResponse::Deny } else { PermissionResponse::Default }
    }
}

/// wry's portable download handlers (macOS).
fn with_portable_downloads<'a>(
    builder: WebViewBuilder<'a>,
    hooks: &DownloadHooks,
    signal: Rc<dyn Fn(TabSignal)>,
) -> WebViewBuilder<'a> {
    let start = hooks.clone();
    let done = hooks.clone();
    builder
        .with_download_started_handler(move |url, path| {
            let suggested = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            match (start.start)(&url, &suggested) {
                Some((id, dest)) => {
                    platform::name_download(&url, id, dest.clone());
                    *path = dest;
                    signal(TabSignal::BecameDownload);
                    true
                }
                None => false,
            }
        })
        .with_download_completed_handler(move |url, path, success| {
            if let Some(id) = platform::ending_download().or_else(|| (done.by_url)(&url)) {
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
fn physical_layout(window: &Window, layout: Layout) -> (u32, u32, u32, u32) {
    let size = window.inner_size();
    let (w, h) = (size.width.max(1), size.height.max(1));
    let scale = window.scale_factor();
    let top = (f64::from(layout.content_top()) * scale).round() as u32;
    let side = (f64::from(layout.sidebar_px()) * scale).round() as u32;
    (w, h, top.min(h.saturating_sub(1)), side.min(w.saturating_sub(200)))
}

fn chrome_rect(window: &Window, layout: Layout) -> Rect {
    let (w, h, top, side) = physical_layout(window, layout);
    let height = if layout.expanded || layout.covered || side > 0 { h } else { top.max(1) };
    Rect { position: PhysicalPosition::new(0, 0).into(), size: PhysicalSize::new(w, height).into() }
}

/// The left edge of the content area in physical pixels.
fn content_left(window: &Window, layout: Layout, side: u32) -> i32 {
    let peek = if layout.sidebar_px() > 0 { layout.sidebar_peek } else { 0 };
    layout.content_x(side, (f64::from(peek) * window.scale_factor()).round() as u32)
}

fn content_rect(window: &Window, layout: Layout) -> Rect {
    let (w, h, top, side) = physical_layout(window, layout);
    Rect {
        position: PhysicalPosition::new(content_left(window, layout, side), top as i32).into(),
        size: PhysicalSize::new((w - side).max(1), (h - top).max(1)).into(),
    }
}

/// The bar between two split tabs, in physical pixels. It is window background, not a view, so
/// the window itself gets the mouse there and can resize the split.
fn split_gap(window: &Window) -> u32 {
    (6.0 * window.scale_factor()).round().max(3.0) as u32
}

/// Share of the first tab when the bar is centred on `pos`, along an axis that starts at `start`
/// and is `length` long.
fn split_ratio_at(pos: f64, start: u32, length: u32, gap: u32) -> f32 {
    let free = f64::from(length.saturating_sub(gap).max(1));
    ((pos - f64::from(start) - f64::from(gap) / 2.0) / free) as f32
}

fn split_rects(window: &Window, layout: Layout, sv: SplitView) -> (Rect, Rect) {
    let (w, h, top, side) = physical_layout(window, layout);
    let gap = split_gap(window);
    let x0 = content_left(window, layout, side);
    let cw = (w - side).max(2);
    let ch = (h - top).max(2);
    let ratio = f64::from(sv.ratio.clamp(0.25, 0.75));
    match sv.orientation {
        SplitOrientation::Horizontal => {
            let avail = cw.saturating_sub(gap);
            let w1 = ((f64::from(avail) * ratio).round() as u32).clamp(1, avail.saturating_sub(1).max(1));
            let w2 = avail.saturating_sub(w1).max(1);
            (
                Rect { position: PhysicalPosition::new(x0, top as i32).into(), size: PhysicalSize::new(w1, ch).into() },
                Rect {
                    position: PhysicalPosition::new(x0 + (w1 + gap) as i32, top as i32).into(),
                    size: PhysicalSize::new(w2, ch).into(),
                },
            )
        }
        SplitOrientation::Vertical => {
            let avail = ch.saturating_sub(gap);
            let h1 = ((f64::from(avail) * ratio).round() as u32).clamp(1, avail.saturating_sub(1).max(1));
            let h2 = avail.saturating_sub(h1).max(1);
            (
                Rect { position: PhysicalPosition::new(x0, top as i32).into(), size: PhysicalSize::new(cw, h1).into() },
                Rect {
                    position: PhysicalPosition::new(x0, (top + h1 + gap) as i32).into(),
                    size: PhysicalSize::new(cw, h2).into(),
                },
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_requests_follow_the_setting() {
        let refuse = Arc::new(AtomicBool::new(true));
        let answer = permission_answer(refuse.clone());
        assert_eq!(answer(PermissionKind::Camera), PermissionResponse::Deny);
        assert_eq!(answer(PermissionKind::Microphone), PermissionResponse::Deny);
        // The handler of an open page sees the change, and never grants by itself.
        refuse.store(false, Ordering::Relaxed);
        assert_eq!(answer(PermissionKind::Camera), PermissionResponse::Default);
        assert_eq!(answer(PermissionKind::Microphone), PermissionResponse::Default);
    }

    #[test]
    fn split_bar_follows_the_pointer() {
        // 1000 px wide after a 200 px sidebar, 6 px bar: the middle is half and half.
        assert!((split_ratio_at(700.0, 200, 1000, 6) - 0.5).abs() < 0.001);
        assert!((split_ratio_at(203.0, 200, 1000, 6)).abs() < 0.001);
        assert!((split_ratio_at(1197.0, 200, 1000, 6) - 1.0).abs() < 0.001);
        assert!(split_ratio_at(0.0, 0, 0, 6).is_finite());
    }

    #[test]
    fn the_page_moves_aside_for_the_open_sidebar() {
        let layout = |sidebar_side| Layout {
            chrome_height: 44,
            sidebar_side,
            sidebar_width: 48,
            sidebar_peek: 176,
            fullscreen: false,
            expanded: false,
            covered: false,
        };
        assert_eq!(layout(SidebarSide::Left).content_x(48, 176), 224);
        assert_eq!(layout(SidebarSide::Left).content_x(48, 0), 48);
        assert_eq!(layout(SidebarSide::Right).content_x(48, 176), -176);
        assert_eq!(layout(SidebarSide::Right).content_x(0, 176), 0, "full screen has no sidebar");
        assert_eq!(layout(SidebarSide::None).content_x(0, 176), 0);
    }

    #[test]
    fn tokens_are_unique_hex() {
        let a = new_token();
        let b = new_token();
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn shortcut_script_embeds_the_token() {
        let s = shortcut_script("abc123", 0);
        assert!(s.contains("\"abc123\""));
        assert!(s.contains("isTrusted"));
        assert!(s.contains("window.opener"), "popups get no shortcuts");
        // Nothing listens for clicks once no update may restart the browser by itself.
        for (until, tells) in [(0, false), (unix_millis() - 1, false), (unix_millis() + 60_000, true)] {
            assert_eq!(shortcut_script("abc123", until).contains("pageUsed"), tells, "{until}");
        }
    }

    /// An editor can add thousands of elements for one paste. What we put in a page must not look at
    /// each of them, or the page waits for us.
    #[test]
    fn page_scripts_do_not_follow_what_is_written() {
        use crate::preload::{PreloadMode, build_hover_preload_script};
        use crate::privacy::{PrivacyProfile, PrivacySettings, build_protection_script};
        let mut strict = PrivacySettings::default();
        strict.apply_profile(PrivacyProfile::Strict);
        let look = crate::link_preview::Look::of(WindowThemeColors::default());
        let scripts = [
            shortcut_script("abc123", unix_millis() + 60_000),
            crate::link_preview::script(look, false),
            crate::autofill::build_login_detector_script("abc123"),
            build_protection_script(&strict, None, 1),
            build_hover_preload_script(PreloadMode::Extended, false, false),
            crate::page_scripts::hide(Some(".ad { display: none !important; }"), crate::page_scripts::Hiding::Page, true),
        ];
        for script in &scripts {
            assert!(!script.is_empty());
            let script = script.replace('\'', "\"");
            for name in ["MutationObserver", "selectionchange", "setInterval", "Listener(\"input\"", "Listener(\"beforeinput\""] {
                assert!(!script.contains(name), "{name} in {}", &script[..script.floor_char_boundary(80)]);
            }
        }
    }

    #[test]
    fn fullscreen_layout_hides_chrome() {
        assert_eq!(
            Layout { chrome_height: 82, sidebar_side: SidebarSide::None, sidebar_width: 0, sidebar_peek: 0, fullscreen: true, expanded: false, covered: false }
                .content_top(),
            0
        );
        assert_eq!(
            Layout { chrome_height: 82, sidebar_side: SidebarSide::None, sidebar_width: 0, sidebar_peek: 0, fullscreen: false, expanded: false, covered: false }
                .content_top(),
            82
        );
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
        assert_eq!(ViewKind::for_url(&format!("https://{PROTOCOL_SCHEME}.netlify.app/")), ViewKind::Web);
        // Unknown internal pages show the "not found" page in an internal view.
        assert_eq!(ViewKind::for_url(&format!("{PROTOCOL_SCHEME}://nope")), ViewKind::Internal);
    }

    #[test]
    fn window_icon_decodes_cleanly() {
        assert!(window_icon().is_some());
    }
}
