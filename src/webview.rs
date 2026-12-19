//! Window and web view management (wry).
//!
//! Layout: one top-bar web view at `y = 0` (height depends on Standard or
//! Compact mode) and one web view per *awake* tab, stacked at
//! `y = chrome_height` and filling the rest of the window. Only the active tab
//! is visible. Every web view shares a single [`WebContext`] (one profile
//! directory) so the engine reuses its network process, cache and cookie jar
//! instead of multiplying memory per tab.
//!
//! Security: only the top bar and our internal pages can drive privileged
//! commands (see `ipc.rs`). Website tabs get native wry handlers plus a sealed
//! keyboard-shortcut channel that requires a per-tab secret.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::rc::Rc;

use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Theme, Window, WindowBuilder};
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{NewWindowResponse, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};

use crate::adblock::{AdBlocker, RequestKind};
use crate::app::UserEvent;
use crate::branding::{self, PROTOCOL_SCHEME};
use crate::config::Paths;
use crate::ipc::Source;
use crate::platform::{self, DARK_BACKGROUND, EngineOptions, WebViewHost};
use crate::protocol::{self, InternalPage};
use crate::tabs::TabId;

const SHORTCUTS_JS: &str = include_str!("../ui/shared/shortcuts.js");

/// Inputs that decide where views go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub chrome_height: u32,
    pub fullscreen: bool,
}

impl Layout {
    fn top(&self) -> f64 {
        if self.fullscreen { 0.0 } else { f64::from(self.chrome_height) }
    }
}

struct TabView {
    view: WebView,
    token: String,
}

pub struct Views {
    // Field order matters for drop order: web views first, then the context,
    // host and finally the window.
    tabs: HashMap<TabId, TabView>,
    chrome: WebView,
    context: WebContext,
    host: WebViewHost,
    pub window: Window,
    proxy: EventLoopProxy<UserEvent>,
    adblock: Rc<AdBlocker>,
    hardware_acceleration: bool,
    language: String,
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

/// Initialization script for tabs: installs the shortcut listener with the
/// tab's token sealed in a closure. It captures the native message function at
/// document start, so later page scripts cannot intercept the token, and it
/// ignores synthetic (untrusted) key events.
fn shortcut_script(token: &str) -> String {
    format!(
        r#"(function () {{
  "use strict";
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
    e.preventDefault();
    e.stopImmediatePropagation();
    send('{{"cmd":"shortcut","action":"' + action + '","token":"' + TOKEN + '"}}');
  }}, true);
}})();"#
    )
}

impl Views {
    pub fn new(
        target: &EventLoopWindowTarget<UserEvent>,
        proxy: EventLoopProxy<UserEvent>,
        paths: &Paths,
        layout: Layout,
        hardware_acceleration: bool,
        ad_blocker_enabled: bool,
        language: &str,
    ) -> Result<Self, ViewError> {
        let window = WindowBuilder::new()
            .with_title(branding::APP_NAME)
            .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 820.0))
            .with_min_inner_size(tao::dpi::LogicalSize::new(560.0, 360.0))
            .with_theme(Some(Theme::Dark))
            .with_background_color(DARK_BACKGROUND)
            .build(target)
            .map_err(ViewError::Window)?;
        platform::apply_window_theme(&window);
        let host = WebViewHost::new(&window);
        let mut context = WebContext::new(Some(paths.web_data_dir.clone()));
        let language = language.to_string();

        let chrome = {
            let options = EngineOptions { hardware_acceleration, is_chrome: true };
            let ipc_proxy = proxy.clone();
            let register = !context.is_custom_protocol_registered(PROTOCOL_SCHEME);
            let builder = WebViewBuilder::new_with_web_context(&mut context);
            let builder = with_protocol(builder, &language, register)
                .with_url(InternalPage::Chrome.load_url())
                .with_bounds(chrome_rect(&window, layout))
                .with_background_color(DARK_BACKGROUND)
                .with_devtools(cfg!(debug_assertions))
                .with_hotkeys_zoom(false)
                .with_clipboard(true)
                .with_ipc_handler(move |req| {
                    let _ = ipc_proxy.send_event(UserEvent::Ipc {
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

        Ok(Self {
            tabs: HashMap::new(),
            chrome,
            context,
            host,
            window,
            proxy,
            adblock: Rc::new(AdBlocker::new(ad_blocker_enabled)),
            hardware_acceleration,
            language,
        })
    }

    pub fn adblock(&self) -> &AdBlocker {
        &self.adblock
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

    pub fn token(&self, id: TabId) -> Option<&str> {
        self.tabs.get(&id).map(|t| t.token.as_str())
    }

    pub fn awake_count(&self) -> usize {
        self.tabs.len()
    }

    /// Create the web view for a tab (new tab, or waking a sleeping one).
    pub fn create_tab_view(
        &mut self,
        id: TabId,
        display_url: &str,
        visible: bool,
        layout: Layout,
    ) -> Result<(), ViewError> {
        let token = new_token();
        let options = EngineOptions { hardware_acceleration: self.hardware_acceleration, is_chrome: false };
        let bounds = content_rect(&self.window, layout);
        let load_url = protocol::to_load_url(display_url);

        let ipc_proxy = self.proxy.clone();
        let title_proxy = self.proxy.clone();
        let load_proxy = self.proxy.clone();
        let window_proxy = self.proxy.clone();
        let adblock = Rc::clone(&self.adblock);

        let register = !self.context.is_custom_protocol_registered(PROTOCOL_SCHEME);
        let builder = WebViewBuilder::new_with_web_context(&mut self.context);
        let builder = with_protocol(builder, &self.language, register)
            .with_url(load_url)
            .with_bounds(bounds)
            .with_visible(visible)
            .with_focused(visible)
            .with_background_color(DARK_BACKGROUND)
            .with_devtools(true)
            .with_clipboard(true)
            .with_initialization_script_for_main_only(shortcut_script(&token), true)
            .with_ipc_handler(move |req| {
                let _ = ipc_proxy.send_event(UserEvent::Ipc {
                    source: Source::Tab(id),
                    url: req.uri().to_string(),
                    body: req.into_body(),
                });
            })
            .with_document_title_changed_handler(move |title| {
                let _ = title_proxy.send_event(UserEvent::TitleChanged { tab: id, title });
            })
            .with_on_page_load_handler(move |event, url| {
                let finished = matches!(event, PageLoadEvent::Finished);
                let _ = load_proxy.send_event(UserEvent::PageLoad { tab: id, finished, url });
            })
            .with_navigation_handler(move |url| {
                // Tabs may open internal pages, but never the top bar itself.
                if protocol::page_of(&url) == Some(InternalPage::Chrome) {
                    return false;
                }
                !adblock.check(&url, RequestKind::Navigation)
            })
            .with_new_window_req_handler(move |url, _features| {
                // target="_blank" and window.open() become tabs, never loose windows.
                let _ = window_proxy.send_event(UserEvent::NewWindowRequested { opener: id, url });
                NewWindowResponse::Deny
            });
        let builder = platform::configure_builder(builder, options);
        let view = self.host.build(&self.window, builder)?;
        self.tabs.insert(id, TabView { view, token });
        Ok(())
    }

    /// Drop a tab's web view, releasing the engine resources behind it.
    pub fn destroy_tab_view(&mut self, id: TabId) -> bool {
        self.tabs.remove(&id).is_some()
    }

    pub fn set_tab_visible(&self, id: TabId, visible: bool) {
        if let Some(t) = self.tabs.get(&id) {
            if let Err(e) = t.view.set_visible(visible) {
                tracing::warn!("set_visible failed for tab {id}: {e}");
            }
            platform::set_background(&t.view, !visible);
            if visible {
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
    pub fn relayout(&self, layout: Layout) {
        if let Err(e) = self.chrome.set_bounds(chrome_rect(&self.window, layout)) {
            tracing::warn!("chrome set_bounds failed: {e}");
        }
        let _ = self.chrome.set_visible(!layout.fullscreen);
        let rect = content_rect(&self.window, layout);
        for (id, t) in &self.tabs {
            if let Err(e) = t.view.set_bounds(rect) {
                tracing::warn!("set_bounds failed for tab {id}: {e}");
            }
        }
    }

    pub fn eval_chrome(&self, js: &str) {
        if let Err(e) = self.chrome.evaluate_script(js) {
            tracing::warn!("chrome script failed: {e}");
        }
    }

    pub fn eval_tab(&self, id: TabId, js: &str) {
        if let Some(t) = self.tabs.get(&id) {
            if let Err(e) = t.view.evaluate_script(js) {
                tracing::warn!("tab {id} script failed: {e}");
            }
        }
    }

    /// Clears cookies, cache and site storage for the shared profile.
    pub fn clear_browsing_data(&self) -> bool {
        match self.chrome.clear_all_browsing_data() {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("clearing browsing data failed: {e}");
                false
            }
        }
    }
}

/// Register the internal scheme unless the shared context already has it
/// (WebKitGTK registers schemes per context; other engines per view).
fn with_protocol<'a>(builder: WebViewBuilder<'a>, language: &str, register: bool) -> WebViewBuilder<'a> {
    if !register {
        return builder;
    }
    let lang = language.to_string();
    builder.with_custom_protocol(PROTOCOL_SCHEME.to_string(), move |_id, request| protocol::handle(&request, &lang))
}

fn window_logical_size(window: &Window) -> (f64, f64) {
    let size = window.inner_size().to_logical::<f64>(window.scale_factor());
    (size.width.max(1.0), size.height.max(1.0))
}

fn chrome_rect(window: &Window, layout: Layout) -> Rect {
    let (w, h) = window_logical_size(window);
    Rect {
        position: LogicalPosition::new(0.0, 0.0).into(),
        size: LogicalSize::new(w, layout.top().min(h).max(1.0)).into(),
    }
}

fn content_rect(window: &Window, layout: Layout) -> Rect {
    let (w, h) = window_logical_size(window);
    let top = layout.top().min(h - 1.0);
    Rect { position: LogicalPosition::new(0.0, top).into(), size: LogicalSize::new(w, h - top).into() }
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
    }

    #[test]
    fn fullscreen_layout_hides_chrome() {
        assert_eq!(Layout { chrome_height: 82, fullscreen: true }.top(), 0.0);
        assert_eq!(Layout { chrome_height: 82, fullscreen: false }.top(), 82.0);
    }
}
