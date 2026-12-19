//! macOS: WKWebView. Supported through the same abstractions; the dark window
//! appearance comes from tao's `with_theme(Dark)`.

use tao::dpi::LogicalPosition;
use tao::platform::macos::WindowExtMacOS;
use tao::window::Window;
use wry::{WebView, WebViewBuilder};

use super::EngineOptions;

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

pub fn show_context_menu(menu: &muda::Menu, window: &Window, position: LogicalPosition<f64>) {
    use muda::ContextMenu;
    // SAFETY: `ns_view` is the live content view of our tao window.
    unsafe {
        menu.show_context_menu_for_nsview(window.ns_view() as _, Some(position.into()));
    }
}

pub fn set_background(_view: &WebView, _background: bool) {}
