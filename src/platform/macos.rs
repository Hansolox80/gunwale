//! macOS: WKWebView. Supported through the same abstractions; the dark window
//! appearance comes from tao's `with_theme(Dark)`.
//!
//! Phase 2 status (cross-compiled, not run on a Mac yet):
//! * popups open as tabs and downloads use wry's portable handlers;
//! * the content blocker rules are already produced in WebKit's format
//!   (`adblock::content_blocker_json`), ready for `WKContentRuleListStore`,
//!   which needs Objective-C bindings that are not wired up yet;
//! * mute and audio state need private WebKit API and are not available.

use std::path::Path;

use tao::dpi::LogicalPosition;
use tao::platform::macos::WindowExtMacOS;
use tao::window::Window;
use wry::{WebView, WebViewBuilder};

use super::{ClearKinds, DownloadHooks, EngineOptions, TabHooks};
use crate::config::Paths;

pub const NATIVE_POPUPS: bool = false;
pub const NATIVE_DOWNLOADS: bool = false;
/// Child NSViews cannot be re-ordered through wry; the overlay is recreated
/// instead when a newer tab view covers it.
pub const CAN_RAISE: bool = false;
/// Not yet: WKContentRuleListStore needs a wry hook (Phase 3).
pub const CONTENT_BLOCKING: bool = false;
pub const BLOCK_COUNT_PROBE: bool = false;

pub struct WebViewHost;

impl WebViewHost {
    pub fn new(_window: &Window) -> Self {
        Self
    }

    pub fn build<'a>(&'a self, window: &'a Window, builder: WebViewBuilder<'a>) -> wry::Result<WebView> {
        builder.build_as_child(window)
    }
}

pub fn prepare_environment(_hardware_acceleration: bool) {}

pub fn apply_window_theme(_window: &Window) {}

pub fn configure_builder(builder: WebViewBuilder<'_>, _options: EngineOptions) -> WebViewBuilder<'_> {
    builder
}

pub fn relate_to_chrome<'a>(builder: WebViewBuilder<'a>, _chrome: &WebView) -> WebViewBuilder<'a> {
    builder
}

pub fn show_context_menu(menu: &muda::Menu, window: &Window, position: LogicalPosition<f64>) {
    use muda::ContextMenu;
    // SAFETY: `ns_view` is the live content view of our tao window.
    unsafe {
        menu.show_context_menu_for_nsview(window.ns_view() as _, Some(position.into()));
    }
}

pub fn set_background(_view: &WebView, _background: bool) {}

pub fn raise(_view: &WebView) {}

pub fn open_path(path: &Path) -> bool {
    std::process::Command::new("open").arg(path).spawn().is_ok()
}

/// Give a view the keyboard focus.
pub fn focus_view(view: &WebView) {
    let _ = view.focus();
}

pub fn reveal_path(path: &Path) -> bool {
    std::process::Command::new("open").arg("-R").arg(path).spawn().is_ok()
}

pub struct Engine;

impl Engine {
    pub fn new(_chrome: &WebView, _paths: &Paths, _downloads: DownloadHooks) -> Self {
        Self
    }

    pub fn attach_tab(&self, _view: &WebView, _hooks: TabHooks) {}

    pub fn refresh_filters(&self) {}

    pub fn set_muted(&self, _view: &WebView, _muted: bool) {}

    /// WKWebView only offers "clear everything" through wry.
    pub fn clear_data(&self, chrome: &WebView, kinds: ClearKinds, done: Box<dyn FnOnce(bool) + Send>) {
        if !kinds.cache && !kinds.cookies {
            done(true);
            return;
        }
        done(chrome.clear_all_browsing_data().is_ok());
    }
}
