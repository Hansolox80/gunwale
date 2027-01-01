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
//! * [`search_only_the_system`] — a library that is asked for by its name comes from Windows, never from the
//!   folder of the program.
//! * [`keep_hooks_out`] — no file of another program is loaded into this one (Windows).
//! * [`keep_event_window`] and [`Handling`] — nobody closes the window that brings the events, and no
//!   timer enters the handler of the event loop a second time (Windows).
//! * [`apply_window_theme`] — dark native window frame.
//! * [`set_page_theme`] — the colour scheme that pages see (`prefers-color-scheme`).
//! * [`run_at_start`] — one more script for the next pages of a view that is open.
//! * [`configure_window_builder`] — native frameless / titlebar window setup.
//! * [`install_window_hooks`] / [`set_titlebar_metrics`] — window frame hooks,
//!   mouse back/forward buttons, native shortcuts, maximize/activate signals.
//! * [`minimize_window`], [`toggle_maximize_window`], [`close_window`],
//!   [`start_drag_window`], [`is_window_maximized`] — custom window controls.
//! * [`default_browser`], [`make_default_browser`] — what the system says about it, and the way to change it.
//! * [`release_freed_memory`] — what this process freed goes back to the system.
//! * [`give_memory_back`] — the same for what the engine has for the whole browser, when nobody uses it.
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
//! * [`before_website`], [`website_canvas`] — what a tab shows before its first website, and then.
//! * [`configure_builder`] — per-engine builder options.
//! * [`relate_to_chrome`] — internal pages share the top bar's web process.
//! * [`share_engine`] — a new view uses the engine object of the top bar instead of its own.
//! * [`set_menu_bar`] and [`on_menu`] — the menu bar (macOS).
//! * [`allow_tooltip`] — no tooltip over an open popover.
//! * [`stop_loading`] — end the load of a view, whatever it got so far.
//! * [`take_picture`] — what a view shows, as an image file.
//! * [`since_input`] — how long nobody has touched the keyboard or the mouse;
//! * [`last_input`] — when the person last clicked, typed or scrolled in one of our windows.
//! * [`edit`] — native undo, cut, copy, paste and select all in a page.
//! * [`refocus`] — the window is active again: the keyboard goes back to the view that had it.
//! * [`take_offer`], [`drop_offer`], [`offered_bytes`], [`check_downloads`], [`keep_download`],
//!   [`pause_download`], [`has_downloads`] and [`end_downloads`] — the files that the engine writes
//!   itself (Windows).
//! * [`copy_text`], [`copy_secret`], [`copy_image`] — the system clipboard. Scripts may only write to it while
//!   their page has the keyboard, which the top bar never has when a menu closes.
//! * [`clear_copied_text`] — empties it again, unless something else was copied since. At the end of the
//!   program it waits for that.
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
use crate::prompts::Question;
use crate::adblock::{NativeFilter, ResourceType};

mod consumption;
pub use consumption::processes;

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
mod linux_default;
#[cfg(target_os = "linux")]
pub use linux_default::{default_browser, make_default_browser};
#[cfg(target_os = "linux")]
mod linux_egl;
#[cfg(target_os = "linux")]
mod linux_engine_end;
#[cfg(target_os = "linux")]
mod linux_lists;
#[cfg(target_os = "linux")]
mod linux_nvidia;
#[cfg(target_os = "linux")]
mod linux_questions;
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
mod windows_downloads;
#[cfg(target_os = "windows")]
mod windows_edge;
#[cfg(target_os = "windows")]
pub use windows::*;
#[cfg(target_os = "windows")]
pub use windows_downloads::{
    check_downloads, drop_offer, end_downloads, has_downloads, keep_download, offered_bytes, pause_download, take_offer,
};
#[cfg(target_os = "windows")]
pub use windows_edge::DrawerEdge;
#[cfg(target_os = "windows")]
mod windows_default;
#[cfg(target_os = "windows")]
pub use windows_default::{default_browser, make_default_browser};
#[cfg(target_os = "windows")]
mod windows_plate;
#[cfg(target_os = "windows")]
pub use windows_plate::Plate;
#[cfg(target_os = "windows")]
mod windows_questions;
#[cfg(target_os = "windows")]
pub use windows_questions::{OWN_QUESTIONS, engine_answers, forget_answer, open_in_program};
#[cfg(target_os = "windows")]
mod windows_extensions;
#[cfg(target_os = "windows")]
pub use windows_extensions::*;
#[cfg(target_os = "windows")]
mod windows_shortcuts;
#[cfg(target_os = "windows")]
pub use windows_shortcuts::{
    ICON_SHORTCUTS, SITE_SHORTCUTS, SiteLook, create_site_shortcuts, dress_site_window, name_site_shortcuts,
    set_shortcut_icons, undress_site_window,
};
#[cfg(target_os = "linux")]
mod linux_icons;
#[cfg(target_os = "linux")]
pub use linux_icons::{ICON_SHORTCUTS, set_shortcut_icons};

/// Nothing makes these files on the other systems yet, so no site can be installed there.
#[cfg(not(target_os = "windows"))]
mod no_shortcuts {
    use std::io;
    use std::path::{Path, PathBuf};

    use tao::window::Window;

    pub const SITE_SHORTCUTS: bool = false;

    #[derive(Debug, Clone, Copy)]
    pub struct SiteLook<'a> {
        pub id: &'a str,
        pub name: &'a str,
        pub argument: &'a str,
        pub icon: Option<&'a Path>,
    }

    pub fn create_site_shortcuts(_site: SiteLook) -> io::Result<Vec<PathBuf>> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn name_site_shortcuts(_files: &[PathBuf], _site: SiteLook) {}
    pub fn dress_site_window(_window: &Window, _site: SiteLook) {}
    pub fn undress_site_window(_window: &Window) {}
}
#[cfg(not(target_os = "windows"))]
pub use no_shortcuts::{
    SITE_SHORTCUTS, SiteLook, create_site_shortcuts, dress_site_window, name_site_shortcuts, undress_site_window,
};

/// No extension of Chrome runs in WebKit.
#[cfg(not(target_os = "windows"))]
mod no_extensions {
    use std::collections::HashMap;
    use std::path::Path;
    use std::rc::Rc;

    use tao::window::Window;
    use wry::WebView;

    use crate::extensions::Step;

    pub const EXTENSIONS: bool = false;

    pub fn pick_package(_window: &Window) -> Option<std::path::PathBuf> {
        None
    }

    pub fn is_signed_by(_key: &[u8], _sha256: &[u8; 32], _signature: &[u8]) -> bool {
        false
    }
    pub fn extensions_there(_view: &WebView, done: impl FnOnce(Option<HashMap<String, bool>>) + 'static) {
        done(None);
    }
    pub fn change_extensions(_view: &WebView, _step: &Step, _dir: &Path, done: impl FnOnce(Option<bool>) + 'static) {
        done(None);
    }
    pub fn watch_panel(_view: &WebView, _over: Rc<dyn Fn(bool)>) {}
    pub fn tell_extension(_view: &WebView, _id: &str, _script: &str, _needed: std::sync::Arc<()>) {}

    pub fn extensions_memory(_view: &WebView, done: impl FnOnce(HashMap<String, f32>, Option<f32>) + 'static) {
        done(HashMap::new(), None);
    }
}
#[cfg(not(target_os = "windows"))]
pub use no_extensions::*;

/// Elsewhere the engine asks where a file goes before it writes, and tells the end of each download.
/// Only WebView2 keeps answers about sites by itself.
#[cfg(not(target_os = "windows"))]
mod no_engine_answers {
    /// Scripts for the pages that take the place of questions of the engine.
    pub const OWN_QUESTIONS: &str = "";

    pub fn engine_answers(_: &wry::WebView, _: impl FnOnce(Vec<crate::storage::SiteAnswer>) + 'static) {}

    pub fn forget_answer(_: &wry::WebView, _origin: &str, _name: &str) {}
}
#[cfg(not(target_os = "windows"))]
pub use no_engine_answers::*;

#[cfg(not(target_os = "windows"))]
mod no_offers {
    use std::path::Path;

    pub fn offered_bytes(_token: u64) -> u64 {
        0
    }
    pub fn drop_offer(_token: u64) {}
    pub fn take_offer(_token: u64, _id: u64, _dest: &Path, _replaces: bool) -> bool {
        false
    }
    pub fn pause_download(_id: u64, _paused: bool) -> bool {
        false
    }
    pub fn keep_download(_id: u64) {}
    pub fn has_downloads(_view: &wry::WebView) -> bool {
        false
    }
    pub fn end_downloads(_view: &wry::WebView) {}
}
#[cfg(not(target_os = "windows"))]
pub use no_offers::*;

/// WebKitGTK tells by itself how far a download is.
#[cfg(target_os = "linux")]
pub fn check_downloads(_now: std::time::Instant) -> Option<std::time::Instant> {
    None
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_default;
#[cfg(target_os = "macos")]
pub use macos_default::{default_browser, make_default_browser};
#[cfg(target_os = "macos")]
mod macos_loads;
#[cfg(target_os = "macos")]
mod macos_menu;
#[cfg(target_os = "macos")]
mod macos_popups;
#[cfg(target_os = "macos")]
mod macos_questions;
#[cfg(target_os = "macos")]
pub use macos::*;
#[cfg(target_os = "macos")]
pub use macos_loads::{AddressWatch, check_downloads, ending_download, name_download, watch_address};
#[cfg(target_os = "macos")]
pub use macos_menu::{on_menu, set_menu_bar};
#[cfg(target_os = "macos")]
pub use macos_popups::{close_popups, open_popup};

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

/// The code with which this process ends when another one of ours started it for a single task.
pub fn helper(args: impl Iterator<Item = std::ffi::OsString>) -> Option<i32> {
    #[cfg(target_os = "linux")]
    return linux_lists::run(args);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = args;
        None
    }
}

/// This thread gives way to the others: pages and the window come first.
pub fn give_way() {
    // SAFETY: only the priority of the calling thread changes.
    #[cfg(target_os = "windows")]
    unsafe {
        use ::windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    // SAFETY: as above. On Linux 0 is the calling thread, and not its process.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 5);
    }
    // SAFETY: as above.
    #[cfg(target_os = "macos")]
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}

/// How long ago the person last used the keyboard or the mouse. Windows says it for the whole
/// computer, the others for our own windows.
pub fn since_input() -> std::time::Duration {
    #[cfg(target_os = "windows")]
    let since = windows::since_input();
    #[cfg(not(target_os = "windows"))]
    let since = last_input().map(|at| at.elapsed());
    since.unwrap_or(std::time::Duration::MAX)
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
pub fn name_download(_url: &str, _id: u64, _path: std::path::PathBuf, _progress: DownloadProgressFn) {}

#[cfg(not(target_os = "macos"))]
pub fn ending_download() -> Option<u64> {
    None
}

/// macOS looks at what a marked file is before it opens it the first time. Windows has a mark of its own
/// (`downloader::mark_from_internet`), and Linux none.
#[cfg(not(target_os = "macos"))]
pub fn quarantine(_file: &std::path::Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn is_quarantined(_file: &std::path::Path) -> bool {
    false
}

/// What a private window needs from WebKitGTK: the engines of the other systems keep it in memory by
/// themselves.
#[cfg(not(target_os = "linux"))]
pub fn folder_in_memory() -> Option<std::path::PathBuf> {
    None
}

#[cfg(not(target_os = "linux"))]
pub fn without_disk_cache(_web_data: &std::path::Path) {}

/// Only Windows loads files of other programs into this one.
#[cfg(not(target_os = "windows"))]
pub fn search_only_the_system() {}

#[cfg(not(target_os = "windows"))]
pub fn keep_hooks_out() {}

/// Whether a click or a key of the person was behind a window that a website opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    /// The website opens it by itself.
    None,
    /// The engine saw one in the page of the tab, and takes our own scripts for one too.
    InPage,
    Seen,
}

/// WebKit answers for the windows that nobody asked for by itself.
#[cfg(not(target_os = "windows"))]
pub fn gesture_for(_: &str) -> Gesture {
    Gesture::Seen
}

/// Only on Windows the event loop has a window that others could close.
#[cfg(not(target_os = "windows"))]
pub fn keep_event_window() {}

/// Only on Windows a timer of the event loop could enter its handler twice.
#[cfg(not(target_os = "windows"))]
pub struct Handling(());

#[cfg(not(target_os = "windows"))]
impl Handling {
    pub fn start() -> Self {
        Self(())
    }
}

/// WebView2 makes the window itself, with the address of its page on top. On Linux `linux.rs` does it.
#[cfg(not(target_os = "macos"))]
pub fn open_popup(
    _url: &str,
    _features: &wry::NewWindowFeatures,
    _rules: impl FnOnce(wry::WebViewBuilder<'static>) -> wry::WebViewBuilder<'static>,
) -> wry::NewWindowResponse {
    wry::NewWindowResponse::Allow
}

/// Only Windows needs it, to find the processes of the engine.
#[cfg(not(windows))]
pub fn engine_process(_view: &wry::WebView) -> Option<u32> {
    None
}

/// GTK closes the windows of sites with the window they came from.
#[cfg(target_os = "linux")]
pub fn close_popups(_view: &wry::WebView) -> usize {
    0
}

/// What is left out of a view, at its left and right side, and the size it has (physical pixels). The
/// top bar under it shows there and gets the pointer. Nothing in the view is laid out again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cut {
    pub left: u32,
    pub right: u32,
    pub width: u32,
    pub height: u32,
}

/// Here [`cut`] draws the edge of the open sidebar on the page itself.
#[cfg(not(target_os = "windows"))]
pub struct DrawerEdge;

#[cfg(not(target_os = "windows"))]
impl DrawerEdge {
    pub fn new(_window: &tao::window::Window, _look: &crate::drawer::EdgeLook) -> Option<Self> {
        None
    }

    pub fn place(&self, _x: i32, _y: i32) {}
}

/// Gets the image file (PNG or JPEG), or nothing when the engine could not draw it. Another thread
/// may call it.
pub type PictureDone = Box<dyn FnOnce(Option<Vec<u8>>) + Send>;

/// Gets the answer of a script that read a page, or nothing. Never called when the page is gone.
pub type PageText = Box<dyn FnOnce(Option<String>)>;

/// Gets the files of a page that the engine still has. Never called when the page is gone.
pub type FilesDone = Box<dyn FnOnce(crate::timemachine::files::PageFiles)>;
/// Stops waiting for more files: what came is the answer.
pub type Enough = Box<dyn Fn()>;

/// The script world of the Time Machine: a page can neither see nor change what runs in it.
const OWN_WORLD: &str = "time-machine";

/// Gets what the process of a page takes, or nothing when the system can't tell. Another thread may
/// call it.
pub type MemoryDone = Box<dyn FnOnce(Option<crate::memory::PageMemory>) + Send>;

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
    /// Windows: the engine runs the extensions of the person.
    pub extensions: bool,
}

/// Options that affect how a web view is created.
#[derive(Debug, Clone, Copy)]
pub struct EngineOptions {
    pub switches: EngineSwitches,
    /// True for the top bar and overlay web views (our own UI).
    pub is_chrome: bool,
    /// Shows pages of ours, in a tab too.
    pub is_ours: bool,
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
    /// Linux: let pages use IndexedDB.
    pub site_databases: bool,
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

impl WindowThemeColors {
    /// The ground of something that lies over the windows.
    pub fn raised(&self) -> (u8, u8, u8) {
        let mix = |ground: u8, text: u8| ((u16::from(ground) * 5 + u16::from(text)) / 6) as u8;
        (mix(self.bg.0, self.text.0), mix(self.bg.1, self.text.1), mix(self.bg.2, self.text.2))
    }
}

/// How large the plate is that goes with a dragged tab, in logical pixels.
pub const PLATE: (f64, f64) = (190.0, 32.0);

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
    /// An element of the page fills it now (a video in full screen), or no longer does. WebView2 leaves
    /// the window to us, WebKitGTK the bars around the page. (WKWebView does all of it.)
    FullScreen(bool),
    /// The page wants the person to answer something. The engine waits for [`crate::prompts::settle`].
    Asks(Question),
    /// The address of the page, or its place in the history, may have changed without a load.
    AddressChanged,
    /// The content blocker stopped a request on this page.
    Blocked {
        domain: Option<String>,
        is_tracker: bool,
        /// The address, when it was of a picture or a frame: its box stays on the page.
        shown: Option<String>,
    },
    /// A website tried to open this address in a window, without a click or a key of the person.
    WindowRefused(String),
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
    /// The engine doesn't show what this address holds. A file of this computer stays where it is; the
    /// others become a download. `declared`: the type that it was given.
    NotShown {
        url: String,
        declared: String,
    },
    /// The engine has a file for the person, and holds it until it is known who writes it (Windows).
    DownloadRequested(PendingDownload),
}

/// A file that a page gave, or that is asked for again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PendingDownload {
    pub url: String,
    pub suggested_name: String,
    pub referer: Option<String>,
    pub user_agent: Option<String>,
    pub cookies: Option<String>,
    pub total_bytes: Option<u64>,
    /// It is no web page. A site that answers with one asks for something else first.
    pub not_a_page: bool,
    /// SmartScreen is on in the view that it comes from.
    pub checked: bool,
    /// The engine holds the answer of the server: [`take_offer`] or [`drop_offer`] ends that.
    pub offer: Option<u64>,
}

/// `(url, page_url, type) -> block?` (also counts blocked requests). `None`: the rules are still
/// being read, ask again with [`WaitFn`].
pub type BlockFn = Rc<dyn Fn(&str, &str, ResourceType) -> Option<bool>>;
/// Runs the callback on the UI thread once the blocker's rules are in memory.
pub type WaitFn = Rc<dyn Fn(Box<dyn FnOnce()>)>;
/// `(url, suggested file name)` -> session id and destination, or `None` to cancel.
pub type DownloadStartFn = Rc<dyn Fn(&str, &str) -> Option<(u64, PathBuf)>>;
/// `(url, explicit destination path)` -> session id.
pub type DownloadStartAtFn = Rc<dyn Fn(&str, PathBuf) -> (u64, PathBuf)>;
/// `(session id, bytes, size)`: how far a download is. `false`: nobody wants it any more.
pub type DownloadProgressFn = Rc<dyn Fn(u64, u64, Option<u64>) -> bool>;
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
    /// Windows: may this page open windows without a click or a key of the person?
    pub opens_windows: Rc<dyn Fn(&str) -> bool>,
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
    /// `(url, path chosen in the save dialog)` -> session id and destination.
    pub start_at: DownloadStartAtFn,
    /// `(id, received bytes, total bytes)` -> `false` when the user cancelled and the engine must stop.
    pub progress: DownloadProgressFn,
    /// `(id, success, final path)`.
    pub finish: Rc<dyn Fn(u64, bool, Option<PathBuf>)>,
    /// Why a download failed, before `finish` says so: a text for `downloader::reason_text`.
    pub failed: Rc<dyn Fn(u64, String)>,
    /// The file is whole, but SmartScreen doesn't know it or gives no answer: the person decides.
    pub unsure: Rc<dyn Fn(u64)>,
    /// Session id of the running download for a URL (portable handlers only
    /// report the URL when a download completes).
    pub by_url: DownloadLookupFn,
    /// Live preference: whether to ask where to save each file.
    pub ask_before_download: Rc<dyn Fn() -> bool>,
    /// The folder downloads go to right now.
    pub folder: Rc<dyn Fn() -> PathBuf>,
}

/// Every new window opens in the middle of the screen, the second one right over the first.
pub const OPENS_IN_ONE_PLACE: bool = cfg!(target_os = "macos");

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
    /// The engine draws the pages in another size now ([`scale_of`]).
    ScaleChanged,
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

impl TitlebarMetrics {
    /// Whether the window is dragged from here: the empty part of the row of tabs. All in logical pixels,
    /// from the top left corner of a window that is `width` wide.
    pub fn drags_at(&self, x: f64, y: f64, width: f64) -> bool {
        !self.fullscreen
            && (0.0..f64::from(self.drag_height)).contains(&y)
            && (f64::from(self.left_reserved)..width - f64::from(self.right_reserved)).contains(&x)
    }
}

/// Only the engine of Linux needs help to let a text cursor rest.
#[cfg(not(target_os = "linux"))]
pub fn rest_caret(_on: bool) {}

/// Fill the monitor that the window is on (`metrics.fullscreen`), or go back to the place and size from
/// before. The hooks of the window learn it first: Windows asks them for the inside of the window while
/// it changes, and with the old answer the page ended where the taskbar begins.
pub fn set_full_screen(window: &tao::window::Window, metrics: TitlebarMetrics) {
    set_titlebar_metrics(window, metrics);
    window.set_fullscreen(metrics.fullscreen.then_some(tao::window::Fullscreen::Borderless(None)));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_dragged_by_the_empty_part_of_the_row_of_tabs() {
        let row = TitlebarMetrics { drag_height: 40, left_reserved: 300, right_reserved: 44, ..Default::default() };
        let drags = |x, y| row.drags_at(x, y, 1000.0);
        assert!(drags(300.0, 0.0) && drags(955.0, 39.0));
        assert!(!drags(299.0, 10.0), "a tab");
        assert!(!drags(956.0, 10.0), "a button");
        assert!(!drags(500.0, 40.0) && !drags(500.0, -1.0), "the row under it, and outside");
        assert!(!TitlebarMetrics { fullscreen: true, ..row }.drags_at(500.0, 10.0, 1000.0));
        assert!(!TitlebarMetrics::default().drags_at(500.0, 0.0, 1000.0), "nobody has said yet where it is");
        assert!(!TitlebarMetrics { left_reserved: 1000, ..row }.drags_at(990.0, 10.0, 1000.0), "no room is left");
    }
}
