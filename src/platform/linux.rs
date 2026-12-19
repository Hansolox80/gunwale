//! Linux: WebKitGTK (`webkit2gtk-4.1`).
//!
//! tao gives us a GTK window with a vertical box. Child web views are placed
//! in a `gtk::Fixed`, which lets us position several of them freely. The Fixed
//! sits inside a `ScrolledWindow` with `External` policy so the children's size
//! requests never stop the window from being resized smaller.

use gtk::prelude::*;
use tao::dpi::LogicalPosition;
use tao::platform::unix::WindowExtUnix;
use tao::window::Window;
use wry::{WebView, WebViewBuilder, WebViewBuilderExtUnix};

use super::EngineOptions;

pub struct WebViewHost {
    fixed: gtk::Fixed,
}

impl WebViewHost {
    pub fn new(window: &Window) -> Self {
        let fixed = gtk::Fixed::new();
        let scrolled = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        scrolled.set_policy(gtk::PolicyType::External, gtk::PolicyType::External);
        scrolled.set_shadow_type(gtk::ShadowType::None);
        scrolled.add(&fixed);
        match window.default_vbox() {
            Some(vbox) => vbox.pack_start(&scrolled, true, true, 0),
            None => tracing::error!("window has no default GTK box; web views cannot be shown"),
        }
        scrolled.show_all();
        Self { fixed }
    }

    pub fn build<'a>(&'a self, _window: &'a Window, builder: WebViewBuilder<'a>) -> wry::Result<WebView> {
        builder.build_gtk(&self.fixed)
    }
}

/// Must run at the very start of `main`, before any other thread exists.
pub fn prepare_environment(hardware_acceleration: bool) {
    if !hardware_acceleration {
        // SAFETY: called first thing in `main`, while the process is still
        // single-threaded, so no other thread can be reading the environment.
        unsafe { std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1") };
    }
}

pub fn apply_window_theme(_window: &Window) {
    // Dark GTK variant: affects the title bar (CSD) and native menus.
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(true);
    }
}

pub fn configure_builder(builder: WebViewBuilder<'_>, _options: EngineOptions) -> WebViewBuilder<'_> {
    builder
}

pub fn show_context_menu(menu: &muda::Menu, window: &Window, position: LogicalPosition<f64>) {
    use muda::ContextMenu;
    let gtk_window: &gtk::Window = window.gtk_window().upcast_ref();
    menu.show_context_menu_for_gtk_window(gtk_window, Some(position.into()));
}

pub fn set_background(_view: &WebView, _background: bool) {
    // WebKitGTK throttles hidden views on its own.
}
