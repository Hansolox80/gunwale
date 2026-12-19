//! Windows: WebView2 (the system's Evergreen runtime; no Chromium is bundled).

use tao::dpi::LogicalPosition;
use tao::platform::windows::WindowExtWindows;
use tao::window::Window;
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use wry::{MemoryUsageLevel, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

use super::EngineOptions;

// DWM attributes (not all are in older SDK headers).
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_BORDER_COLOR: u32 = 34;
const DWMWA_CAPTION_COLOR: u32 = 35;
const DWMWA_TEXT_COLOR: u32 = 36;

/// `COLORREF` is `0x00BBGGRR`.
const fn colorref(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// wry's default WebView2 switches; kept when we add our own.
const DEFAULT_BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";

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

/// Dark title bar via DWM. On Windows 11 the caption is painted with the exact
/// top-bar colour so the frame blends into the UI; on Windows 10 the immersive
/// dark mode flag alone avoids the white frame.
pub fn apply_window_theme(window: &Window) {
    let hwnd = window.hwnd() as _;
    let set = |attr: u32, value: u32| {
        // SAFETY: `hwnd` is the live top-level window owned by tao; the value
        // pointer is valid for the duration of the call and sized correctly.
        unsafe {
            DwmSetWindowAttribute(hwnd, attr as _, (&value as *const u32).cast(), std::mem::size_of::<u32>() as u32)
        }
    };
    let (r, g, b, _) = super::DARK_BACKGROUND;
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
    // These fail harmlessly on Windows 10.
    set(DWMWA_CAPTION_COLOR, colorref(r, g, b));
    set(DWMWA_BORDER_COLOR, colorref(r, g, b));
    set(DWMWA_TEXT_COLOR, colorref(0xee, 0xf1, 0xf6));
}

pub fn configure_builder(builder: WebViewBuilder<'_>, options: EngineOptions) -> WebViewBuilder<'_> {
    // Every web view sharing the profile must use identical environment
    // options, otherwise WebView2 refuses to create it.
    let args = if options.hardware_acceleration {
        DEFAULT_BROWSER_ARGS.to_string()
    } else {
        format!("{DEFAULT_BROWSER_ARGS} --disable-gpu")
    };
    builder
        .with_https_scheme(true)
        .with_additional_browser_args(args)
        .with_theme(wry::Theme::Dark)
        // The top bar handles every shortcut itself; tabs keep built-in keys
        // such as Ctrl+F (find) and Ctrl+P (print).
        .with_browser_accelerator_keys(!options.is_chrome)
        .with_default_context_menus(!options.is_chrome)
}

pub fn show_context_menu(menu: &muda::Menu, window: &Window, position: LogicalPosition<f64>) {
    use muda::ContextMenu;
    // SAFETY: the HWND belongs to our live tao window.
    unsafe {
        menu.show_context_menu_for_hwnd(window.hwnd(), Some(position.into()));
    }
}

/// Ask WebView2 to trim memory for hidden tabs.
pub fn set_background(view: &WebView, background: bool) {
    let level = if background { MemoryUsageLevel::Low } else { MemoryUsageLevel::Normal };
    if let Err(e) = view.set_memory_usage_level(level) {
        tracing::debug!("could not change memory usage level: {e}");
    }
}
