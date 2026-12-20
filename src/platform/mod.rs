//! Cross-platform seam. Everything OS-specific (how child web views are
//! hosted, native dark title bars, native menus, engine tuning, content
//! filtering, audio state, popups, downloads) lives in the per-OS files below
//! and is exposed through the same small API:
//!
//! * [`WebViewHost`] — creates child web views inside the window.
//! * [`prepare_environment`] — process-level setup before the event loop.
//! * [`apply_window_theme`] — dark native window frame.
//! * [`configure_builder`] — per-engine builder options.
//! * [`relate_to_chrome`] — internal pages share the top bar's web process.
//! * [`show_context_menu`] — pops up a native menu at a window position.
//! * [`set_background`] — hint the engine that a tab is hidden.
//! * [`Engine`] — per-window engine state: content blocker, per-tab hooks
//!   (audio, blocked requests, Ctrl+Scroll, popups), downloads, mute,
//!   selective data clearing and z-order.
//!
//! Capabilities that only some engines provide natively are declared with
//! the `NATIVE_*` constants so the shared code can fall back to wry's
//! portable handlers.

use std::path::PathBuf;
use std::rc::Rc;

use crate::adblock::ResourceType;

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
    /// True for the top bar and overlay web views (our own UI).
    pub is_chrome: bool,
}

/// Background colour painted before any page content (matches `--bg-chrome`).
pub const DARK_BACKGROUND: (u8, u8, u8, u8) = (13, 15, 18, 255);

/// Something the engine reported about a tab.
#[derive(Debug, Clone, PartialEq)]
pub enum TabSignal {
    /// The page started or stopped playing sound.
    PlayingAudio(bool),
    /// The content blocker stopped a request on this page.
    Blocked,
    /// Ctrl+Scroll: +1 zoom in, -1 zoom out.
    ZoomStep(i8),
    /// A link asked for a new window but should open as a tab.
    OpenTab(String),
    /// The page called `window.close()`.
    CloseRequested,
    /// The engine changed the zoom by itself (WebView2's Ctrl+Scroll / keys).
    ZoomChanged(f64),
}

/// `(url, page_url, type) -> block?` (also counts blocked requests).
pub type BlockFn = Rc<dyn Fn(&str, &str, ResourceType) -> bool>;
/// `(url, suggested file name)` -> session id and destination, or `None` to cancel.
pub type DownloadStartFn = Rc<dyn Fn(&str, &str) -> Option<(u64, PathBuf)>>;
/// URL -> session id of the running download.
pub type DownloadLookupFn = Rc<dyn Fn(&str) -> Option<u64>>;

/// Callbacks a tab's native hooks report to.
#[derive(Clone)]
pub struct TabHooks {
    pub signal: Rc<dyn Fn(TabSignal)>,
    /// Should this request be blocked? `(url, page_url, type)`. Counts it.
    pub block: BlockFn,
    /// Should the content filter be active on this page URL?
    pub filter_active: Rc<dyn Fn(&str) -> bool>,
}

/// Download callbacks (engines with native download hooks).
#[derive(Clone)]
pub struct DownloadHooks {
    /// `(url, suggested file name)` -> session id and destination, or `None` to cancel.
    pub start: DownloadStartFn,
    /// `(id, received bytes, total bytes)`.
    pub progress: Rc<dyn Fn(u64, u64, Option<u64>)>,
    /// `(id, success, final path)`.
    pub finish: Rc<dyn Fn(u64, bool, Option<PathBuf>)>,
    /// Session id of the running download for a URL (portable handlers only
    /// report the URL when a download completes).
    pub by_url: DownloadLookupFn,
}

/// Which engine-side data "Clear browsing data" removes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClearKinds {
    pub cache: bool,
    pub cookies: bool,
}
