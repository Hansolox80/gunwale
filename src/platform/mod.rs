//! Cross-platform seam. Everything OS-specific (how child web views are
//! hosted, native dark title bars, the menu bar, engine tuning, content
//! filtering, audio state, popups, downloads) lives in the per-OS files below
//! and is exposed through the same small API:
//!
//! * [`WebViewHost`] — creates child web views inside the window.
//! * [`prepare_environment`] — process-level setup before the event loop.
//! * [`attach_console`], [`activation_token`], [`raise_window`] and
//!   [`InstanceListener`] — command line output and handing a launch over to
//!   the copy that is already running.
//! * [`keep_hooks_out`] — no file of another program is loaded into this one (Windows).
//! * [`keep_event_window`] — nobody closes the window that brings the events (Windows).
//! * [`apply_window_theme`] — dark native window frame.
//! * [`set_page_theme`] — the colour scheme that pages see (`prefers-color-scheme`).
//! * [`configure_window_builder`] — native frameless / titlebar window setup.
//! * [`install_window_hooks`] / [`set_titlebar_metrics`] — window frame hooks,
//!   mouse back/forward buttons, native shortcuts, maximize/activate signals.
//! * [`minimize_window`], [`toggle_maximize_window`], [`close_window`],
//!   [`start_drag_window`], [`is_window_maximized`] — custom window controls.
//! * [`open_default_apps_settings`] — open OS default browser settings.
//! * [`release_freed_memory`] — what this process freed goes back to the system.
//! * [`is_profile_busy`] — the engine of a copy that just closed still has the profile.
//! * [`on_quit_signal`] — the system asks the program to end.
//! * [`engine_ended`] — the last window closed: whether the engine is gone too, so that a removed
//!   private folder stays gone.
//! * [`system_power`] and [`PowerWatch`] — battery and charger, and when they change.
//! * [`system_prefers_dark`] — OS dark/light theme preference.
//! * [`pick_folder`] / [`pick_save_file`] — native folder and save-file dialogs.
//! * [`attach_file_inputs`] — the dialog of `<input type="file">`, where the engine's needs help.
//! * [`keyring`] — the system keyring that holds the vault key (Linux only:
//!   Windows seals the key file with DPAPI, macOS keeps a private file).
//! * [`tab_memory_mb`] — optional on-demand per-tab renderer memory hook.
//! * [`set_default_background`] — override an engine view's canvas colour.
//! * [`configure_builder`] — per-engine builder options.
//! * [`relate_to_chrome`] — internal pages share the top bar's web process.
//! * [`share_engine`] — a new view uses the engine object of the top bar instead of its own.
//! * [`set_menu_bar`] and [`on_menu`] — the menu bar (macOS).
//! * [`allow_tooltip`] — no tooltip over an open popover.
//! * [`stop_loading`] — end the load of a view, whatever it got so far.
//! * [`take_picture`] — what a view shows, as an image file.
//! * [`last_input`] — when the person last clicked, typed or scrolled in one of our windows.
//! * [`edit`] — native undo, cut, copy, paste and select all in a page.
//! * [`refocus`] — the window is active again: the keyboard goes back to the view that had it.
//! * [`copy_text`], [`copy_secret`], [`copy_image`] — the system clipboard. Scripts may only write to it while
//!   their page has the keyboard, which the top bar never has when a menu closes.
//! * [`clear_copied_text`] — empties it again, unless something else was copied since.
//! * [`paste_from_menu`] — the engine's own paste, which asks the site for no permission.
//! * [`close_page_menu`] — the menu opened for [`TabSignal::ContextMenu`] is gone.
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

use crate::keys::Pressed;
use crate::loads::{LoadId, LoadSeq};
use crate::adblock::{NativeFilter, ResourceType};

mod instance;
pub use instance::*;

pub mod elevation;
#[cfg(all(target_os = "windows", feature = "store"))]
pub mod package;
pub mod update;

#[cfg(target_os = "linux")]
mod keyring;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod linux_chooser;
#[cfg(target_os = "linux")]
mod linux_copy;
#[cfg(target_os = "linux")]
mod linux_egl;
#[cfg(target_os = "linux")]
mod linux_engine_end;
#[cfg(target_os = "linux")]
pub use keyring::keyring;
#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "linux")]
pub use linux_chooser::attach_file_inputs;
#[cfg(target_os = "linux")]
pub use linux_copy::{clear_copied_text, close_page_menu, copy_image, copy_secret, copy_text};
#[cfg(target_os = "linux")]
pub use linux_engine_end::engine_ended;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_loads;
#[cfg(target_os = "macos")]
mod macos_menu;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(target_os = "macos")]
pub use macos_loads::{AddressWatch, ending_download, name_download, watch_address};
#[cfg(target_os = "macos")]
pub use macos_menu::{on_menu, set_menu_bar};

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
compile_error!("This browser currently supports Windows, Linux and macOS only.");

/// Whether the clicks, keys and scrolling that a page takes are seen here. On Windows its window
/// belongs to the engine's process: there a script in each page tells (`webview::used_script`).
pub const SEES_INPUT: bool = cfg!(not(target_os = "windows"));

static LAST_INPUT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// The last click, key or scrolling in a window of this program, where [`SEES_INPUT`].
pub fn last_input() -> Option<std::time::Instant> {
    LAST_INPUT.lock().ok().and_then(|at| *at)
}

#[cfg(not(target_os = "windows"))]
fn note_input() {
    if let Ok(mut at) = LAST_INPUT.lock() {
        *at = Some(std::time::Instant::now());
    }
}

/// The engine (WebView2) or `wry` (macOS) does all of it.
#[cfg(not(target_os = "linux"))]
pub fn attach_file_inputs(_view: &wry::WebView, _text: Rc<dyn Fn(&str) -> String>) {}

/// What the person chose in the menu bar that is not for the system itself (macOS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuChoice {
    About,
    Settings,
    Quit,
}

/// The windows have their own menus.
#[cfg(not(target_os = "macos"))]
pub fn set_menu_bar(_text: &dyn Fn(&str) -> String) {}

#[cfg(not(target_os = "macos"))]
pub fn on_menu(_chosen: impl Fn(MenuChoice) + Send + Sync + 'static) {}

/// Whether [`Engine::set_muted`] works. WKWebView has no public way to do it.
pub const CAN_MUTE: bool = cfg!(not(target_os = "macos"));

/// Whoever tells about a view's address, for as long as the view is there (macOS).
#[cfg(not(target_os = "macos"))]
pub struct AddressWatch;

/// The portable handlers don't give the engine's download: only macOS uses them.
#[cfg(not(target_os = "macos"))]
pub fn name_download(_url: &str, _id: u64, _path: std::path::PathBuf) {}

#[cfg(not(target_os = "macos"))]
pub fn ending_download() -> Option<u64> {
    None
}

/// Only Windows loads files of other programs into this one.
#[cfg(not(target_os = "windows"))]
pub fn keep_hooks_out() {}

/// Only on Windows the event loop has a window that others could close.
#[cfg(not(target_os = "windows"))]
pub fn keep_event_window() {}

/// GTK closes the windows of sites with the window they came from; on macOS sites get tabs instead.
#[cfg(not(target_os = "windows"))]
pub fn close_popups(_view: &wry::WebView) -> usize {
    0
}

/// Gets the image file (PNG or JPEG), or nothing when the engine could not draw it. Another thread
/// may call it.
pub type PictureDone = Box<dyn FnOnce(Option<Vec<u8>>) + Send>;

/// What the engine reads only when it starts: a change waits for the next start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineSwitches {
    pub hardware_acceleration: bool,
    /// Windows: Microsoft's SmartScreen checks the pages that are opened.
    pub smart_screen: bool,
    /// Windows: videos are drawn with the page, so recordings and shared screens show them.
    pub capture_videos: bool,
    /// Windows: the tabs of a site share one process.
    pub share_sites: bool,
}

/// Options that affect how a web view is created.
#[derive(Debug, Clone, Copy)]
pub struct EngineOptions {
    pub switches: EngineSwitches,
    /// True for the top bar and overlay web views (our own UI).
    pub is_chrome: bool,
    /// True for isolated Private Browsing windows.
    pub is_private: bool,
    /// What pages are told about light and dark.
    pub dark_pages: bool,
    /// The engine keeps what is typed in the forms of websites and suggests it, where it can.
    pub remember_forms: bool,
    /// Restrict third-party cookies natively where supported.
    pub block_third_party_cookies: bool,
    /// Disable WebGL natively where supported.
    pub block_webgl: bool,
    /// Restrict WebRTC IP leaks natively where supported.
    pub webrtc_ip_protection: bool,
}

/// Native window chrome colors for title bar / DWM / GTK / NSAppearance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowThemeColors {
    pub bg: (u8, u8, u8),
    pub text: (u8, u8, u8),
    pub dark: bool,
    /// What pages are told, which the person can choose apart.
    pub dark_pages: bool,
}

impl Default for WindowThemeColors {
    fn default() -> Self {
        Self { bg: (13, 15, 18), text: (0xee, 0xf1, 0xf6), dark: true, dark_pages: true }
    }
}

/// Background colour painted before any page content (matches `--bg-chrome`).
pub const DARK_BACKGROUND: (u8, u8, u8, u8) = (13, 15, 18, 255);

/// Per-request privacy flags evaluated by native request/permission hooks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PrivacyRequestPolicy {
    pub gpc: bool,
    pub dnt: bool,
    pub strict_referrer: bool,
    pub clipboard_permissions_guard: bool,
    pub block_beacon_ping: bool,
}

/// Context captured when the user right-clicks inside a website web view.
#[derive(Debug, Clone, PartialEq)]
pub struct WebContextMenuInfo {
    /// Logical X relative to the web view client area.
    pub x: f64,
    /// Logical Y relative to the web view client area.
    pub y: f64,
    pub link_url: Option<String>,
    pub image_url: Option<String>,
    /// [`copy_image`] works for it.
    pub can_copy_image: bool,
    pub selection_text: Option<String>,
    pub is_editable: bool,
}

/// How the person clicked on a link to get it in a tab of its own: with the middle button, or with
/// Ctrl (Cmd on macOS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
pub struct LinkClick {
    /// With Shift the tab goes where the settings don't send it.
    #[serde(default)]
    pub shift: bool,
}

impl LinkClick {
    /// `middle`: the middle button; `command`: Ctrl, or Cmd on macOS.
    #[cfg(not(target_os = "windows"))]
    fn of(middle: bool, command: bool, shift: bool) -> Option<Self> {
        (middle || command).then_some(Self { shift })
    }
}

/// Whether a link can have a tab of its own. The others (`mailto:`, `blob:`, `javascript:`) belong
/// to the page that has them.
#[cfg(not(target_os = "windows"))]
fn opens_in_tab(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://") || crate::protocol::is_internal(url)
}

/// The engine tells about these clicks before it asks for a window.
#[cfg(not(target_os = "windows"))]
pub fn link_click_now() -> Option<LinkClick> {
    None
}

/// Something the engine reported about a tab.
#[derive(Debug, Clone, PartialEq)]
pub enum TabSignal {
    /// The page started or stopped playing sound.
    PlayingAudio(bool),
    /// The address of the page, or its place in the history, may have changed without a load.
    AddressChanged,
    /// The content blocker stopped a request on this page.
    Blocked {
        domain: Option<String>,
        is_tracker: bool,
    },
    /// User right-clicked inside a website tab (rendered in the Gunwale overlay).
    ContextMenu(WebContextMenuInfo),
    /// Ctrl+Scroll: +1 zoom in, -1 zoom out.
    ZoomStep(i8),
    /// A link asked for a new window but should open as a tab.
    OpenTab(String),
    /// The person wants this link in a tab of its own. Only where [`TELLS_LINK_CLICKS`].
    OpenLink {
        url: String,
        click: LinkClick,
    },
    /// The page opened a small window of its own (a sign-in).
    PopupOpened,
    /// The page called `window.close()`.
    CloseRequested,
    /// The engine changed the zoom by itself (WebView2's Ctrl+Scroll / keys).
    ZoomChanged(f64),
    /// The engine asks for a page, or still waits for it after the end of the one before. The page
    /// on screen stays until the answer comes. (WKWebView does not tell.)
    LoadStarted(LoadId),
    /// A page was still loading when another navigation replaced it. The next
    /// "finished" event is about that page, although it carries the new address.
    LoadReplaced,
    /// The engine shows its own error page (WebView2). The "finished" event of that load comes
    /// next, like that of a good page, and `NavigationFailed` only after it.
    EngineErrorPage,
    /// A top-level HTTP(S) navigation failed (non-canceled); show `gunwale://error`.
    NavigationFailed {
        url: String,
        code: String,
        load: LoadId,
    },
    /// The address opened in the tab was a file, now handled by the engine's own downloads.
    BecameDownload,
    /// An HTTP(S) download was intercepted natively and handed off to the Rust downloader.
    DownloadRequested {
        url: String,
        suggested_name: String,
        referer: Option<String>,
        user_agent: Option<String>,
        cookies: Option<String>,
        total_bytes: Option<u64>,
    },
    /// A non-HTTP(S) download (`blob:`, `data:`) needs an off-thread Save As path.
    BlobDownloadAskPath {
        token: u64,
        suggested_name: String,
    },
}

/// `(url, page_url, type) -> block?` (also counts blocked requests). `None`: the rules are still
/// being read, ask again with [`WaitFn`].
pub type BlockFn = Rc<dyn Fn(&str, &str, ResourceType) -> Option<bool>>;
/// Runs the callback on the UI thread once the blocker's rules are in memory.
pub type WaitFn = Rc<dyn Fn(Box<dyn FnOnce()>)>;
/// `(url, suggested file name)` -> session id and destination, or `None` to cancel.
pub type DownloadStartFn = Rc<dyn Fn(&str, &str) -> Option<(u64, PathBuf)>>;
/// `(url, explicit destination path)` -> session id.
pub type DownloadStartAtFn = Rc<dyn Fn(&str, PathBuf) -> u64>;
/// URL -> session id of the running download.
pub type DownloadLookupFn = Rc<dyn Fn(&str) -> Option<u64>>;

/// The rules a native content filter must use now, or `None` when the blocker is off.
pub type NativeFilterFn = Rc<dyn Fn() -> Option<NativeFilter>>;

/// Callbacks a tab's native hooks report to.
#[derive(Clone)]
pub struct TabHooks {
    pub signal: Rc<dyn Fn(TabSignal)>,
    /// The loads of the view.
    pub loads: LoadSeq,
    /// Should this request be blocked? `(url, page_url, type)`. Counts it.
    pub block: BlockFn,
    pub when_rules_ready: WaitFn,
    /// Should the content filter be active on this page URL?
    pub filter_active: Rc<dyn Fn(&str) -> bool>,
    /// Current live privacy request/permission policy.
    pub privacy_policy: Rc<dyn Fn() -> PrivacyRequestPolicy>,
    /// Interface text by locale key, for native dialogs.
    pub text: Rc<dyn Fn(&str) -> String>,
    /// Windows: a SmartScreen warning can take the place of a page, and has to stay there.
    pub security_warnings: bool,
}

/// Download callbacks (engines with native download hooks).
#[derive(Clone)]
pub struct DownloadHooks {
    /// `(url, suggested file name)` -> session id and destination, or `None` to cancel.
    pub start: DownloadStartFn,
    /// `(url, explicit destination path)` -> session id (used after Save As dialog).
    pub start_at: DownloadStartAtFn,
    /// `(id, received bytes, total bytes)` -> `false` when the user cancelled and the engine must stop.
    pub progress: Rc<dyn Fn(u64, u64, Option<u64>) -> bool>,
    /// `(id, success, final path)`.
    pub finish: Rc<dyn Fn(u64, bool, Option<PathBuf>)>,
    /// Session id of the running download for a URL (portable handlers only
    /// report the URL when a download completes).
    pub by_url: DownloadLookupFn,
    /// Live preference: whether to ask where to save each file.
    pub ask_before_download: Rc<dyn Fn() -> bool>,
    /// The folder downloads go to right now.
    pub folder: Rc<dyn Fn() -> PathBuf>,
}

/// Cmd does what Ctrl does elsewhere, and both exist.
pub const MAC_KEYS: bool = cfg!(target_os = "macos");

/// Signals emitted by the native window frame, mouse back/forward buttons,
/// or native keyboard accelerator hooks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowEventSignal {
    /// Mouse back/forward button (`XButton1`/`XButton2`, Linux 8/9, APPCOMMAND).
    NavigateBack,
    NavigateForward,
    /// Keys that the browser answers instead of the page.
    Keys(Pressed),
    /// Window maximize/restore state changed.
    MaximizedChanged(bool),
    /// Window re-activated (`WM_ACTIVATE` WA_ACTIVE/WA_CLICKACTIVE, focus-in).
    Activated,
    /// The charger was connected or disconnected, or the battery charge changed.
    PowerChanged,
    /// The system went from light to dark, or back.
    SystemThemeChanged,
}

/// Draggable titlebar geometry in logical pixels, used by native frameless
/// hit-testing (`WM_NCHITTEST` on Windows).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TitlebarMetrics {
    /// Height of the draggable titlebar strip in logical pixels.
    pub drag_height: u32,
    /// Logical pixel width reserved on the left (e.g. tabs/controls or sidebar).
    pub left_reserved: u32,
    /// Logical pixel width reserved on the right (window controls + pills).
    pub right_reserved: u32,
    /// True when fullscreen (disables resize borders & caption drag).
    pub fullscreen: bool,
    /// True when maximized (removes extra resize border padding).
    pub maximized: bool,
}

/// Which engine-side data "Clear browsing data" removes. An engine that keeps nothing of a kind has
/// nothing to do for it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClearKinds {
    pub cache: bool,
    pub cookies: bool,
    /// WebView2 has a history of its own, for the colour of visited links.
    pub history: bool,
    pub downloads: bool,
    /// What was typed in the forms of websites.
    pub forms: bool,
    /// What the person answered to sites that asked for the camera, the location and so on.
    pub permissions: bool,
    /// All that the engine has, also what has no name here.
    pub everything: bool,
    /// Optional Unix timestamp cutoff (when set, clear only data at or after this time).
    pub since_epoch_secs: Option<i64>,
}
