//! Cross-platform seam. Everything OS-specific (how child web views are
//! hosted, native dark title bars, native menus, engine flags) lives in the
//! per-OS files below and is exposed through the same small API:
//!
//! * [`WebViewHost`] — creates child web views inside the window.
//! * [`prepare_environment`] — process-level setup before the event loop.
//! * [`apply_window_theme`] — dark native window frame.
//! * [`configure_builder`] — per-engine builder options.
//! * [`show_context_menu`] — pops up a native menu at a window position.
//! * [`set_background`] — hint the engine that a tab is hidden.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
compile_error!("This browser currently supports Windows, Linux and macOS only.");

/// Options that affect how a web view is created.
#[derive(Debug, Clone, Copy)]
pub struct EngineOptions {
    /// Read once at startup; changing it requires a restart.
    pub hardware_acceleration: bool,
    /// True for the top bar web view.
    pub is_chrome: bool,
}

/// Background colour painted before any page content (matches `--bg-chrome`).
pub const DARK_BACKGROUND: (u8, u8, u8, u8) = (13, 15, 18, 255);
