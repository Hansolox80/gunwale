//! Windows: WebView2 (the system's Evergreen runtime; no Chromium is bundled).
//!
//! Engine features used natively:
//! * **Content blocker & privacy headers**: `WebResourceRequested` with a `*`
//!   filter on every resource context injects `Sec-GPC`, `DNT` and strict
//!   `Referer` trimming on HTTP(S) requests, blocks beacon/ping requests when
//!   enabled, and lets the Rust matcher block ads/trackers with an empty 403
//!   response before the network is touched.
//! * **Permissions & HTTPS-Only**: `PermissionRequested` silently denies
//!   invasive prompts when the guard is active; `NavigationCompleted` reports
//!   TLS/connection failures so HTTPS-Only upgrades can offer a warning page.
//! * **Audio** (`IsDocumentPlayingAudioChanged`), **mute** (`IsMuted`),
//!   Ctrl+Scroll zoom (`ZoomFactorChanged`), `window.close()`.
//! * **Memory & CPU**: hidden tabs trim memory (`MemoryUsageTargetLevel::Low`)
//!   and call `ICoreWebView2_3::TrySuspend` when safe, resuming immediately on
//!   activation.
//! * Selective "Clear browsing data" (with optional time range) via the profile.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use tao::platform::windows::WindowExtWindows;
use tao::window::{Icon, Window, WindowBuilder};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler,
    AcceleratorKeyPressedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    CapturePreviewCompletedHandler, ContainsFullScreenElementChangedEventHandler,
    ClearBrowsingDataCompletedHandler, ContentLoadingEventHandler, ContextMenuRequestedEventHandler,
    DownloadStartingEventHandler, ExecuteScriptCompletedHandler, FocusChangedEventHandler, GetCookiesCompletedHandler,
    GetNonDefaultPermissionSettingsCompletedHandler, GetProcessExtendedInfosCompletedHandler, HistoryChangedEventHandler,
    IsDocumentPlayingAudioChangedEventHandler, NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, RasterizationScaleChangedEventHandler,
    SetPermissionStateCompletedHandler, SourceChangedEventHandler,
    TrySuspendCompletedHandler,
    WebResourceRequestedEventHandler, WebResourceResponseReceivedEventHandler, WindowCloseRequestedEventHandler,
    ZoomFactorChangedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_SUCCESS, GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DwmExtendFrameIntoClientArea, DwmFlush};
use windows::Win32::Graphics::Gdi::{
    CreateRectRgn, GetMonitorInfoW, SetWindowRgn, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect, MonitorFromWindow, ScreenToClient,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, SetDefaultDllDirectories};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Power::{
    GetSystemPowerStatus, HPOWERNOTIFY, RegisterPowerSettingNotification, SYSTEM_POWER_STATUS,
    UnregisterPowerSettingNotification,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::SystemServices::{
    GUID_ACDC_POWER_SOURCE, GUID_BATTERY_PERCENTAGE_REMAINING, PROCESS_MITIGATION_EXTENSION_POINT_DISABLE_POLICY,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA,
    ProcessExtensionPointDisablePolicy, SetProcessMitigationPolicy, SetProcessWorkingSetSize,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetActiveWindow, GetAsyncKeyState, GetKeyState, MAPVK_VK_TO_CHAR, MapVirtualKeyW, ReleaseCapture, VIRTUAL_KEY,
    VK_ADD, VK_BROWSER_BACK, VK_BROWSER_FORWARD, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_HOME, VK_INSERT,
    VK_LBUTTON, VK_LCONTROL, VK_LEFT, VK_MENU, VK_NEXT, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD, VK_OEM_PLUS,
    VK_PRIOR, VK_RIGHT, VK_RMENU, VK_SHIFT, VK_SUBTRACT, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETAUTOHIDEBAR, APPBARDATA, FILEOPENDIALOGOPTIONS, FOS_FILEMUSTEXIST,
    FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileOpenDialog,
    IFileSaveDialog, IShellItem,
    IVirtualDesktopManager, SHAppBarMessage, SHCreateItemFromParsingName, SHCreateMemStream, SIGDN_FILESYSPATH,
    VirtualDesktopManager,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, CallWindowProcW, DefWindowProcW, EnumWindows, GA_ROOT, GWL_STYLE, GWLP_WNDPROC,
    GetAncestor, GetClientRect, GetCursorPos, GetForegroundWindow, GetWindowRect, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW, GetWindowLongW, GetWindowPlacement, GetWindowThreadProcessId, HTBOTTOM, HTBOTTOMLEFT,
    HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_TOP, IsIconic, IsWindowVisible, IsZoomed, MINMAXINFO,
    NCCALCSIZE_PARAMS, PostMessageW, SIZE_MAXIMIZED, SIZE_RESTORED, SM_CXPADDEDBORDER, SM_CXSIZEFRAME, SM_CYSIZEFRAME,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SendMessageW, SetWindowLongPtrW, SetWindowLongW, SetWindowPos, WA_ACTIVE, WA_CLICKACTIVE, DEVICE_NOTIFY_WINDOW_HANDLE, PBT_APMPOWERSTATUSCHANGE, PBT_APMRESUMEAUTOMATIC,
    PBT_POWERSETTINGCHANGE, SC_KEYMENU, WM_ACTIVATE, WM_POWERBROADCAST, WM_SETTINGCHANGE,
    WM_APPCOMMAND, WM_CLOSE, WM_GETMINMAXINFO, WM_KEYDOWN, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDOWN,
    WM_SIZE, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_XBUTTONDOWN, WNDPROC, WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU,
    WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED, WS_THICKFRAME, WindowFromPoint, XBUTTON1, XBUTTON2,
};
use serde_json::json;
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, w};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use wry::{MemoryUsageLevel, ScrollBarStyle, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

use super::{
    AddressWatch, ClearKinds, Cut, DownloadHooks, EngineOptions, EngineSwitches, Enough, FilesDone, Gesture, LinkClick, MemoryDone, NativeFilterFn,
    OWN_WORLD, PageText, PendingDownload, PictureDone, PrivacyRequestPolicy, TabHooks, TabSignal, TitlebarMetrics, WebContextMenuInfo, WindowEventSignal, WindowThemeColors,
    windows_downloads::Arrival,
};
use crate::adblock::ResourceType;
use crate::config::{Paths, WindowPlace};
use crate::energy::PowerStatus;
use crate::keys::{self, Combo, Key};
use crate::loads::{LoadEnd, LoadTracker};
use crate::memory::{PageMemory, Pressure};
use crate::ship_icon::ShipIcon;
use crate::timemachine::files::PageFiles;
use crate::webview::Owner;

/// Popups use wry's handler (WebView2 opens real popups with `window.opener`).
pub const NATIVE_POPUPS: bool = false;
/// WebView2 leaves passkeys and security keys to Windows, which asks for them.
pub const HIDE_PASSKEYS: &str = "";
/// `DownloadStarting` tells about each download, see `windows_downloads`.
pub const NATIVE_DOWNLOADS: bool = true;

/// Whether the downloads of the engine go on when their window closed, and still tell their end.
pub const DOWNLOADS_GO_ON: bool = false;
/// Permission requests are answered natively (see [`Engine::attach_tab`]).
pub const NATIVE_PERMISSIONS: bool = true;
/// The navigation handler of `wry` answers for every page.
pub const NATIVE_NAVIGATION: bool = false;
/// The engine asks for a new window without saying how the link was clicked: the page tells first.
pub const TELLS_LINK_CLICKS: bool = false;
/// The key of the shortcuts, in texts.
pub const COMMAND_KEY: &str = "Ctrl";
/// The engine goes on drawing the pages of a minimized window until it is told not to.
pub const DRAWS_WHEN_MINIMIZED: bool = true;
/// Child views can be re-ordered (the overlay is raised when shown).
pub const CAN_RAISE: bool = true;
/// Whether [`set_background`] can stop a page.
pub const STOPS_PAGES: bool = true;
/// Whether [`trim_page`] makes a page give memory back. [`set_background`] does it here.
pub const TRIMS_PAGES: bool = false;
/// Whether a view shows an empty area until its page, hidden and maybe suspended, draws again.
pub const SHOWS_BEFORE_DRAWING: bool = true;
/// Whether [`page_files`] gives everything the page has, whatever it is asked for.
pub const FILES_AT_ONCE: bool = false;
/// Letters that a program types all at once can arrive swapped while a web view is created.
pub const NEW_VIEW_MIXES_KEYS: bool = true;
pub const VIEW_SOURCE: bool = true;
/// Ads and trackers are blocked in `WebResourceRequested`.
pub const CONTENT_BLOCKING: bool = true;
/// Blocked requests are counted where they are blocked.
pub const BLOCK_COUNT_PROBE: bool = false;
/// Render custom window controls in the browser chrome (minimize/maximize/close).
pub const CUSTOM_WINDOW_CONTROLS: bool = true;
/// Extra left titlebar padding reserved for macOS traffic lights (0 on Windows).
pub const MACOS_TRAFFIC_LIGHTS_PAD: u32 = 0;

// DWM attributes (not all are in older SDK headers).
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
const DWMWA_BORDER_COLOR: u32 = 34;
const DWMWA_CAPTION_COLOR: u32 = 35;
const DWMWA_TEXT_COLOR: u32 = 36;
const DWMWCP_ROUND: u32 = 2;

// `WM_APPCOMMAND` browser navigation codes.
const APPCOMMAND_BROWSER_BACKWARD: u16 = 1;
const APPCOMMAND_BROWSER_FORWARD: u16 = 2;

/// Deduplication window for back/forward mouse buttons fired across multiple
/// Win32/WebView2 paths (`WM_XBUTTONDOWN`, `WM_APPCOMMAND`, `VK_BROWSER_*`).
const NAV_DEDUP_WINDOW: Duration = Duration::from_millis(80);

/// `COLORREF` is `0x00BBGGRR`.
const fn colorref(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// wry's default WebView2 switches plus memory-lean and telemetry-free ones.
/// Every web view in the same profile must pass identical arguments or
/// WebView2 refuses to create subsequent views.
/// * no translate/shopping/sidebar/collections/discover/media-router helpers
///   and no spare renderer kept warm,
/// * no background networking, crash reporting, domain reliability, sync,
///   default apps/extensions, or `<a ping>`,
/// * no component updates: the first check would come after a year of running. Never
///   `--disable-component-update`: with it the engine doesn't register the Widevine that Windows
///   already has in the engine's folder, and Netflix answers with the error D7701-1003,
/// * no reload of an error page 1 s later: ours takes its place.
///
/// [`browser_args`] adds what depends on the settings.
const DEFAULT_BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,\
msEdgeTranslate,Translate,SpareRendererForSitePerProcess,msShoppingTrigger,\
msEdgeCollections,msEdgeSidebarV2,msEdgeDiscover,OptimizationHints,MediaRouter,DialMediaRouteProvider,\
InterestFeedContentSuggestions,AutofillServerCommunication,HeavyAdIntervention{smart_screen} \
--disable-background-networking --component-updater=initial-delay=31536000,disable-pings --disable-sync --no-pings \
--disable-breakpad --disable-crash-reporter --disable-domain-reliability \
--no-first-run --disable-default-apps{extensions} \
--disable-speech-api --disable-auto-reload";

/// The switches for a profile. The first of them, `--process-per-site`, puts the tabs of a site in one
/// process: different sites never share one, with it or without it.
///
/// SmartScreen is off unless the person turned it on: it tells Microsoft about the pages that are
/// opened. Without video overlays the videos are drawn with the page. The screen adds an overlay by
/// itself, so recordings and shared screens show a black box in its place. The graphics card decodes
/// the video in both cases.
fn browser_args(switches: EngineSwitches) -> String {
    let smart_screen = if switches.smart_screen { "" } else { ",msSmartScreenProtection" };
    let extensions = if switches.extensions { "" } else { " --disable-extensions" };
    let mut args = DEFAULT_BROWSER_ARGS.replace("{smart_screen}", smart_screen).replace("{extensions}", extensions);
    if !switches.smart_screen {
        args.push_str(" --disable-client-side-phishing-detection");
    }
    if switches.share_sites {
        args.push_str(" --process-per-site");
    }
    if !switches.hardware_acceleration {
        args.push_str(" --disable-gpu");
    } else if switches.capture_videos {
        args.push_str(" --disable-direct-composition-video-overlays");
    }
    // For the checks that drive a page of ours through the debugging port. GitHub's Windows runs them
    // as administrator, where the engine takes no switches from the environment.
    #[cfg(debug_assertions)]
    if let Some(port) = std::env::var("MB_DEBUG_PORT").ok().and_then(|port| port.parse::<u16>().ok()) {
        args.push_str(&format!(" --remote-debugging-port={port}"));
    }
    args
}

pub struct WebViewHost;

impl WebViewHost {
    pub fn new(_window: &Window) -> Self {
        Self
    }

    pub fn build<'a>(&'a self, window: &'a Window, builder: WebViewBuilder<'a>) -> wry::Result<WebView> {
        builder.build_as_child(window)
    }

    /// The view of another window comes to this one, with the page in it.
    pub fn take_in(&self, window: &Window, view: &WebView) -> wry::Result<()> {
        view.reparent(window.hwnd())?;
        // The engine asks for it, or the lists of a page open where the window was.
        // SAFETY: live COM controller on the UI thread.
        if let Err(e) = unsafe { view.controller().NotifyParentWindowPositionChanged() } {
            tracing::debug!("a page doesn't know its place yet: {e}");
        }
        Ok(())
    }
}

/// A view goes to another window: this one must not give it the keyboard any more.
pub fn left_window(view: &WebView, window: &Window) {
    let of = window.hwnd();
    LAST_FOCUS.with_borrow_mut(|last| {
        if last.get(&of).is_some_and(|last| *last == view.controller()) {
            last.remove(&of);
        }
    });
}

pub fn prepare_environment(_hardware_acceleration: bool, _data_dir: &Path) {}

/// The portable program runs from the downloads folder, where any site can leave a `uxtheme.dll`: Windows
/// looks there first. The libraries that Windows loads before `main` have a flag of the linker for the same
/// (`build.rs`).
pub fn search_only_the_system() {
    // SAFETY: no pointers. Nothing is loaded yet that would need another folder.
    if let Err(e) = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } {
        // The log doesn't write yet.
        eprintln!("libraries are looked for in the folder of the program too: {e}");
    }
}

/// Programs that hook every window of the computer (on-screen displays of sound and graphics
/// drivers, for one) have a file of theirs loaded into each process that opens a window. One of
/// those files ended the browser now and then while it started. Chrome and Edge refuse them the same
/// way. Has to come before the first window. The programs that we start don't inherit it, and
/// neither does the engine, where pages, typing and what screen readers read are.
pub fn keep_hooks_out() {
    let mut policy = PROCESS_MITIGATION_EXTENSION_POINT_DISABLE_POLICY::default();
    policy.Anonymous.Flags = 1; // DisableExtensionPoints
    // SAFETY: a live structure of the type that this policy takes, with its own size.
    let set = unsafe {
        SetProcessMitigationPolicy(
            ProcessExtensionPointDisablePolicy,
            (&raw const policy).cast(),
            std::mem::size_of_val(&policy),
        )
    };
    if let Err(e) = set {
        tracing::debug!("hooks of other programs stay possible: {e}");
    }
}

thread_local! {
    /// The handler of the event loop is at work, and whether a timer of the loop came meanwhile.
    static AT_WORK: Cell<(bool, bool)> = const { Cell::new((false, false)) };
    /// The window of the event loop of this thread, and the procedure that it had.
    static EVENT_WINDOW: Cell<(isize, isize)> = const { Cell::new((0, 0)) };
}

/// The message by which the timer of the event loop says that its moment came.
fn timer_message() -> u32 {
    static MESSAGE: std::sync::LazyLock<u32> = std::sync::LazyLock::new(|| {
        // SAFETY: a plain call with a name that ends in zero.
        unsafe { windows::Win32::UI::WindowsAndMessaging::RegisterWindowMessageW(w!("Tao::ProcessNewEvents")) }
    });
    *MESSAGE
}

/// Lives as long as the handler of the event loop works on one event. See [`keep_event_window`].
pub struct Handling(());

impl Handling {
    pub fn start() -> Self {
        AT_WORK.set((true, false));
        Self(())
    }
}

impl Drop for Handling {
    fn drop(&mut self) {
        let (_, missed) = AT_WORK.replace((false, false));
        if missed {
            let window = HWND(EVENT_WINDOW.get().0 as _);
            // SAFETY: a plain call. The message is read when the handler has returned.
            let _ = unsafe { PostMessageW(Some(window), timer_message(), WPARAM(0), LPARAM(0)) };
        }
    }
}

/// The windowing library gets its events through a window of its own that nobody sees. Two messages
/// must not reach it. Comes after the event loop is made.
///
/// * A program that asks every window to close finds this one too. Without it the last events never
///   arrived: the browser stayed in memory with no window and kept the profile.
/// * The timer of the loop, while our handler is at work: calls to the engine let messages through,
///   and the library then enters the handler a second time, which ends the program. It comes again
///   when the handler is done ([`Handling`]).
pub fn keep_event_window() {
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, GetClassNameW, GetWindowLongPtrW};

    unsafe extern "system" fn guarded(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if msg == WM_CLOSE {
            return LRESULT(0);
        }
        if msg == timer_message() && AT_WORK.get().0 {
            AT_WORK.set((true, true));
            return LRESULT(0);
        }
        // SAFETY: zero, or the procedure that this window had; both have this size.
        let next: WNDPROC = unsafe { std::mem::transmute(EVENT_WINDOW.get().1) };
        unsafe { CallWindowProcW(next, hwnd, msg, wparam, lparam) }
    }

    unsafe extern "system" fn each(hwnd: HWND, _: LPARAM) -> BOOL {
        let mut name = [0u16; 64];
        // SAFETY: a live window of this thread and a buffer with its length.
        let length = unsafe { GetClassNameW(hwnd, &mut name) } as usize;
        if String::from_utf16_lossy(&name[..length.min(name.len())]) != "Tao Thread Event Target" {
            return true.into();
        }
        // SAFETY: a live window of this thread.
        EVENT_WINDOW.set((hwnd.0 as isize, unsafe { GetWindowLongPtrW(hwnd, GWLP_WNDPROC) }));
        unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, guarded as *const () as isize) };
        false.into()
    }

    // SAFETY: a plain call for the windows of this thread; the function lives as long as the program.
    let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(0)) };
    if EVENT_WINDOW.get().0 == 0 {
        tracing::debug!("the window of the event loop was not found");
    }
}

/// WebView2 keeps a profile to itself until its processes have ended, a moment after the window.
pub fn is_profile_busy(error: &wry::Error) -> bool {
    // ERROR_BUSY, and ERROR_INVALID_STATE when that engine was started with other options.
    const BUSY: [u32; 2] = [0x8007_00AA, 0x8007_139F];
    matches!(error, wry::Error::WebView2Error(webview2_com::Error::WindowsError(e)) if BUSY.contains(&(e.code().0 as u32)))
}

/// The end of a Windows session arrives as `Event::LoopDestroyed`.
pub fn on_quit_signal(_quit: impl Fn() + 'static) {}

/// Not known, and not needed: WebView2 keeps the files of its folder locked until it has ended.
/// With a window that a site opened, that takes the event loop of this process.
pub fn engine_ended(_waited: Duration) -> Option<bool> {
    None
}

/// Let `file` have parts that were never written. Without this NTFS fills everything before a write
/// with zeros first, so the parts of a big download would wait for the disk before their first byte.
pub fn allow_holes(file: &std::fs::File) {
    use std::os::windows::io::AsRawHandle;
    const FSCTL_SET_SPARSE: u32 = 0x0009_00C4;
    let handle = HANDLE(file.as_raw_handle());
    // SAFETY: a live file handle; the control code takes and returns no data. Other file systems
    // refuse it, and the download only starts slower.
    if let Err(e) = unsafe { DeviceIoControl(handle, FSCTL_SET_SPARSE, None, 0, None, 0, None, None) } {
        tracing::debug!("the file can't have holes: {e}");
    }
}

/// The event loop already comes back on time.
pub fn wake_at(_when: Option<Instant>) {}

/// Show text in the terminal that started us (a windowed program has no console).
pub fn attach_console() {
    // SAFETY: no preconditions; it fails when there is no terminal.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Windows has no token: the process the user started lets the running one take the focus.
pub fn activation_token() -> Option<String> {
    // SAFETY: no preconditions; without the permission the taskbar button flashes instead.
    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    None
}

/// Whether the window is on the virtual desktop that the person sees. When Windows can't say, it is.
pub fn is_on_this_desktop(window: &Window) -> bool {
    // SAFETY: COM runs on this thread (tao starts it), and the window is a live one of ours.
    unsafe {
        CoCreateInstance::<_, IVirtualDesktopManager>(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER)
            .and_then(|desktops| desktops.IsWindowOnCurrentVirtualDesktop(HWND(window.hwnd() as _)))
            .map_or(true, |here| here.as_bool())
    }
}

/// The first of our windows that is under the pointer, if nothing of another program lies over it.
pub fn under_pointer<'a>(mut ours: impl Iterator<Item = &'a Window>) -> Option<&'a Window> {
    let mut at = POINT::default();
    // SAFETY: a place for the answer, and handles that are only compared.
    let top = unsafe {
        GetCursorPos(&mut at).ok()?;
        GetAncestor(WindowFromPoint(at), GA_ROOT)
    };
    ours.find(|window| window.hwnd() == top.0 as isize)
}

/// `set_inner_size` of `tao` adds the title bar that Windows would draw: the window got 30 px too tall.
pub fn set_size(window: &Window, size: tao::dpi::PhysicalSize<u32>) {
    let (inner, outer) = (window.inner_size(), window.outer_size());
    let whole = |wanted: u32, inner: u32, outer: u32| i32::try_from(wanted + outer.saturating_sub(inner)).unwrap_or(i32::MAX);
    let (width, height) = (whole(size.width, inner.width, outer.width), whole(size.height, inner.height, outer.height));
    // SAFETY: only the size of our own window.
    if let Err(e) = unsafe { SetWindowPos(HWND(window.hwnd() as *mut _), None, 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) } {
        tracing::warn!("the window kept its size: {e}");
    }
}

/// Where `window` is, or comes back to when it is minimized or fills the screen. Nothing in full screen.
pub fn window_place(window: &Window) -> Option<WindowPlace> {
    if window.fullscreen().is_some() {
        return None;
    }
    let hwnd = HWND(window.hwnd() as _);
    let mut placement = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    // SAFETY: our live window, and structures with their sizes set.
    unsafe {
        GetWindowPlacement(hwnd, &mut placement).ok()?;
        let (minimized, zoomed) = (IsIconic(hwnd).as_bool(), IsZoomed(hwnd).as_bool());
        let mut rect = placement.rcNormalPosition;
        if minimized || zoomed {
            // Counted from the room beside the taskbar, not from the screen.
            if let Some(info) = monitor_info_at(&rect) {
                let (x, y) = (info.rcWork.left - info.rcMonitor.left, info.rcWork.top - info.rcMonitor.top);
                rect = RECT { left: rect.left + x, top: rect.top + y, right: rect.right + x, bottom: rect.bottom + y };
            }
        } else {
            // A window at the side of the screen (Snap) has another size than its "normal" one.
            GetWindowRect(hwnd, &mut rect).ok()?;
        }
        Some(WindowPlace {
            left: rect.left,
            top: rect.top,
            width: rect.right - rect.left,
            height: rect.bottom - rect.top,
            maximized: zoomed || (minimized && placement.flags.contains(WPF_RESTORETOMAXIMIZED)),
        })
    }
}

/// `place` on a screen that is there now, and a little beside a window of ours that has it already.
pub fn free_place(place: WindowPlace) -> WindowPlace {
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::EnumThreadWindows;
    const BESIDE: i32 = 32;

    unsafe extern "system" fn each(hwnd: HWND, corners: LPARAM) -> BOOL {
        let mut rect = RECT::default();
        // SAFETY: a live window of this thread, and the list of the call below, which waits for this one.
        unsafe {
            if IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() && !IsZoomed(hwnd).as_bool() && GetWindowRect(hwnd, &mut rect).is_ok() {
                (*(corners.0 as *mut Vec<(i32, i32)>)).push((rect.left, rect.top));
            }
        }
        true.into()
    }

    let rect = RECT { left: place.left, top: place.top, right: place.left + place.width, bottom: place.top + place.height };
    let Some(info) = monitor_info_at(&rect) else { return place };
    let room = [info.rcWork.left, info.rcWork.top, info.rcWork.right, info.rcWork.bottom];
    let mut place = place.within(room);
    let mut corners: Vec<(i32, i32)> = Vec::new();
    // SAFETY: `corners` lives until the call is over.
    let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(&raw mut corners as isize)) };
    for _ in 0..corners.len() {
        if !corners.contains(&(place.left, place.top)) {
            break;
        }
        place = WindowPlace { left: place.left + BESIDE, top: place.top + BESIDE, ..place }.within(room);
    }
    place
}

pub fn put_window(window: &Window, place: WindowPlace) {
    let hwnd = HWND(window.hwnd() as _);
    // Twice when it comes to a screen of another scale: Windows changes the size on the way there.
    for _ in 0..2 {
        let mut now = RECT::default();
        // SAFETY: only the place of our own window.
        unsafe {
            if let Err(e) = SetWindowPos(hwnd, None, place.left, place.top, place.width, place.height, SWP_NOZORDER | SWP_NOACTIVATE) {
                tracing::warn!("the window did not go where it was: {e}");
                return;
            }
            if GetWindowRect(hwnd, &mut now).is_err() || (now.right - now.left, now.bottom - now.top) == (place.width, place.height) {
                return;
            }
        }
    }
}

pub fn raise_window(window: &Window, _activation: Option<&str>) {
    window.set_minimized(false);
    window.set_focus();
}

/// Prepare the window builder for a native frameless frame while keeping
/// `WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU`
/// so Aero Snap, Snap Layouts, Win+Left/Right, shadows, and animations work.
pub fn configure_window_builder(wb: WindowBuilder) -> WindowBuilder {
    wb.with_decorations(true)
}

type WindowSignalCb = Rc<dyn Fn(WindowEventSignal)>;

#[derive(Default)]
struct WindowHookState {
    orig_proc: WNDPROC,
    on_signal: Option<WindowSignalCb>,
    metrics: TitlebarMetrics,
    last_maximized: bool,
    /// See [`read_scale`]. None: the engine hasn't said.
    text_size: Option<f64>,
}

thread_local! {
    /// Per-HWND state for the frameless window subclass, cleaned up on `WM_NCDESTROY`.
    static WINDOW_STATES: RefCell<HashMap<isize, WindowHookState>> = RefCell::default();
    /// Deduplicates mouse back/forward signals fired across WM_XBUTTONDOWN,
    /// WM_APPCOMMAND, and WebView2 `VK_BROWSER_BACK`/`VK_BROWSER_FORWARD`.
    static LAST_NAV: Cell<Option<(bool, Instant)>> = const { Cell::new(None) };
}

fn should_emit_nav(forward: bool) -> bool {
    let now = Instant::now();
    LAST_NAV.with(|cell| {
        if let Some((prev_forward, at)) = cell.get()
            && prev_forward == forward
            && now.duration_since(at) < NAV_DEDUP_WINDOW
        {
            return false;
        }
        cell.set(Some((forward, now)));
        true
    })
}

fn emit_nav(cb: &WindowSignalCb, forward: bool) {
    if should_emit_nav(forward) {
        cb(if forward { WindowEventSignal::NavigateForward } else { WindowEventSignal::NavigateBack });
    }
}

#[inline]
fn get_x_lparam(lparam: LPARAM) -> i32 {
    (lparam.0 & 0xffff) as u16 as i16 as i32
}

#[inline]
fn get_y_lparam(lparam: LPARAM) -> i32 {
    ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32
}

#[inline]
fn loword_wparam(wparam: WPARAM) -> u16 {
    (wparam.0 & 0xffff) as u16
}

#[inline]
fn hiword_wparam(wparam: WPARAM) -> u16 {
    ((wparam.0 >> 16) & 0xffff) as u16
}

#[inline]
fn appcommand_lparam(lparam: LPARAM) -> u16 {
    ((lparam.0 as usize >> 16) & 0x0fff) as u16
}

fn key_down(vk: VIRTUAL_KEY) -> bool {
    // SAFETY: `GetKeyState` reads the calling thread's message-queue key state.
    unsafe { GetKeyState(i32::from(vk.0)) < 0 }
}

fn has_autohide_bar(edge: u32) -> bool {
    let mut app_data = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        uEdge: edge,
        ..Default::default()
    };
    // SAFETY: `app_data` is fully initialized with `cbSize` set.
    unsafe { SHAppBarMessage(ABM_GETAUTOHIDEBAR, &mut app_data) != 0 }
}

/// The monitor that a window is on, or comes back to when it is minimized: such a window waits at
/// -32000, so the monitor nearest to it is the one furthest to the left.
fn monitor_info(hwnd: HWND) -> Option<MONITORINFO> {
    // SAFETY: valid top-level HWND; `length` is initialized before calling.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let mut placement = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            if GetWindowPlacement(hwnd, &mut placement).is_ok() {
                return monitor_info_at(&placement.rcNormalPosition);
            }
        }
        read_monitor(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST))
    }
}

/// The monitor that shows most of `rect`, or the nearest one.
fn monitor_info_at(rect: &RECT) -> Option<MONITORINFO> {
    // SAFETY: `rect` is a valid reference.
    read_monitor(unsafe { MonitorFromRect(rect, MONITOR_DEFAULTTONEAREST) })
}

/// What a maximized window fills: the work area, without 1px on the edges where a taskbar hides.
fn maximized_area(info: &MONITORINFO, hides_at: impl Fn(u32) -> bool) -> RECT {
    let (mut work, mon) = (info.rcWork, info.rcMonitor);
    if work.bottom == mon.bottom && hides_at(ABE_BOTTOM) {
        work.bottom -= 1;
    }
    if work.left == mon.left && hides_at(ABE_LEFT) {
        work.left += 1;
    }
    if work.top == mon.top && hides_at(ABE_TOP) {
        work.top += 1;
    }
    if work.right == mon.right && hides_at(ABE_RIGHT) {
        work.right -= 1;
    }
    work
}

fn read_monitor(monitor: HMONITOR) -> Option<MONITORINFO> {
    // SAFETY: `cbSize` is initialized before calling.
    unsafe {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        GetMonitorInfoW(monitor, &mut info).as_bool().then_some(info)
    }
}

fn dpi_for(hwnd: HWND) -> u32 {
    // SAFETY: valid live HWND.
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 { 96 } else { dpi }
}

/// How many pixels of the screen a pixel of our pages takes in `window`.
pub fn scale_of(window: &Window) -> f64 {
    scale_at(HWND(window.hwnd() as _))
}

/// The same for a window of ours or a view in it.
fn scale_at(hwnd: HWND) -> f64 {
    // SAFETY: live HWND.
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) }.0 as isize;
    let text_size = WINDOW_STATES.with_borrow(|all| all.get(&root).and_then(|s| s.text_size));
    f64::from(dpi_for(hwnd)) / 96.0 * text_size.unwrap_or(1.0)
}

/// Windows has a size for text (Settings > Accessibility) besides the scale of each monitor. WebView2
/// makes everything in a page larger with it, and no message to the window says so: with the monitor's
/// scale alone the top bar was drawn larger than its place, and the page lay over the address bar.
pub fn read_scale(window: &Window, chrome: &WebView) {
    let Ok(controller) = chrome.controller().cast::<ICoreWebView2Controller3>() else { return };
    let mut drawn = 0.0;
    // SAFETY: live COM controller on the UI thread.
    if unsafe { controller.RasterizationScale(&mut drawn) }.is_err() {
        return;
    }
    let of_monitor = window.scale_factor();
    let text_size = (drawn / of_monitor).clamp(0.25, 8.0);
    WINDOW_STATES.with_borrow_mut(|all| {
        let state = all.entry(window.hwnd()).or_default();
        if state.text_size.unwrap_or(1.0) != text_size {
            tracing::info!("the engine draws at {drawn}, the monitor has {of_monitor}");
        }
        state.text_size = Some(text_size);
    });
}

/// The key with this code, on the keyboard in use.
fn key_of(vk: u32, ctrl: bool) -> Option<Key> {
    let digit = |first: u32| char::from_digit(vk - first, 10).map(Key::Char);
    match VIRTUAL_KEY(vk as u16) {
        VK_TAB => Some(Key::Tab),
        VK_PRIOR => Some(Key::PageUp),
        VK_NEXT => Some(Key::PageDown),
        VK_HOME => Some(Key::Home),
        VK_END => Some(Key::End),
        VK_INSERT => Some(Key::Insert),
        VK_DELETE => Some(Key::Delete),
        VK_LEFT => Some(Key::Left),
        VK_RIGHT => Some(Key::Right),
        VK_UP => Some(Key::Up),
        VK_DOWN => Some(Key::Down),
        VK_ADD | VK_OEM_PLUS => Some(Key::Char('+')),
        VK_SUBTRACT | VK_OEM_MINUS => Some(Key::Char('-')),
        VK_OEM_COMMA => Some(Key::Char(',')),
        VK_OEM_PERIOD => Some(Key::Char('.')),
        _ => match vk {
            0x30..=0x39 => digit(0x30),
            0x41..=0x5A => char::from_u32(vk).map(Key::Char),
            // Alt and the number of a letter, on the keys at the right, write it.
            0x60..=0x69 if ctrl => digit(0x60),
            0x70..=0x87 => Some(Key::F((vk - 0x6F) as u8)),
            // The other signs are on other keys in each country. An accent has the highest bit.
            0xBA..=0xE2 => {
                // SAFETY: a plain lookup in the keyboard layout of this thread.
                let sign = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR) };
                char::from_u32(sign).and_then(Key::of_char)
            }
            _ => None,
        },
    }
}

/// What the browser does with this key and the ones that are held. The right Alt key comes with a Ctrl
/// that nobody pressed on keyboards where it writes letters (AltGr).
fn keys_pressed(vk: u32) -> Option<keys::Pressed> {
    if key_down(VK_RMENU) && key_down(VK_LCONTROL) {
        return None;
    }
    let ctrl = key_down(VK_CONTROL);
    keys::pressed(Combo::new(ctrl, false, key_down(VK_MENU), key_down(VK_SHIFT), key_of(vk, ctrl)?))
}

fn call_orig(orig: WNDPROC, hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: `orig` is the saved window procedure (or falls back to `DefWindowProcW`).
    unsafe {
        match orig {
            Some(proc_fn) => CallWindowProcW(Some(proc_fn), hwnd, msg, wparam, lparam),
            None => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

unsafe extern "system" fn frameless_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let key = hwnd.0 as isize;
    let snapshot = WINDOW_STATES.with(|m| {
        m.borrow().get(&key).map(|s| (s.orig_proc, s.on_signal.clone(), s.metrics, s.last_maximized))
    });
    let Some((orig_proc, on_signal, metrics, last_maximized)) = snapshot else {
        // SAFETY: no state registered for this HWND; delegate to the default proc.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };

    match msg {
        // Alt or F10 alone: Windows would wait for a letter of the menu bar, which this window does
        // not have, and the next letter that the person types would be lost. With Alt+Space the
        // letter is there already.
        WM_SYSCOMMAND if wparam.0 as u32 & 0xFFF0 == SC_KEYMENU && lparam.0 == 0 => LRESULT(0),
        WM_NCCALCSIZE => {
            if wparam.0 != 0 && lparam.0 != 0 {
                // SAFETY: when `wparam != 0`, Windows passes a valid `NCCALCSIZE_PARAMS*`.
                let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
                let rect = &mut params.rgrc[0];
                if metrics.fullscreen {
                    return LRESULT(0);
                }
                // SAFETY: `hwnd` is our live top-level window.
                let zoomed = unsafe { IsZoomed(hwnd).as_bool() };
                if zoomed {
                    // The place that the window gets says which monitor it is for. The window itself
                    // can still be elsewhere: at -32000 when it comes back from the taskbar.
                    if let Some(info) = monitor_info_at(rect) {
                        *rect = maximized_area(&info, has_autohide_bar);
                    }
                    return LRESULT(0);
                }
                let dpi = dpi_for(hwnd);
                // SAFETY: `GetSystemMetricsForDpi` takes valid metric constants and DPI.
                let (frame_x, frame_y) = unsafe {
                    let padded = GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let fx = GetSystemMetricsForDpi(SM_CXSIZEFRAME, dpi) + padded;
                    let fy = GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + padded;
                    (fx, fy)
                };
                rect.left += frame_x;
                rect.right -= frame_x;
                rect.bottom -= frame_y;
                // Keep `rect.top` unchanged so Windows 10 never paints a native
                // title bar ghost strip while `DwmExtendFrameIntoClientArea`
                // provides the 1px DWM border and shadow on Windows 10 & 11.
                return LRESULT(0);
            }
            call_orig(orig_proc, hwnd, msg, wparam, lparam)
        }
        WM_GETMINMAXINFO => {
            // Let tao populate `ptMinTrackSize` / `ptMaxTrackSize` first.
            let _ = call_orig(orig_proc, hwnd, msg, wparam, lparam);
            if lparam.0 != 0 && !metrics.fullscreen
                && let Some(info) = monitor_info(hwnd)
            {
                // SAFETY: Windows passes a valid `MINMAXINFO*` for `WM_GETMINMAXINFO`.
                let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                let work = info.rcWork;
                let mon = info.rcMonitor;
                mmi.ptMaxPosition.x = work.left - mon.left;
                mmi.ptMaxPosition.y = work.top - mon.top;
                mmi.ptMaxSize.x = work.right - work.left;
                mmi.ptMaxSize.y = work.bottom - work.top;
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            // SAFETY: `DefWindowProcW` handles invisible thickframe outer edges.
            let hit = unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            let hit_code = hit.0 as u32;
            if metrics.fullscreen {
                return LRESULT(HTCLIENT as isize);
            }
            // SAFETY: `hwnd` is our live top-level window.
            let zoomed = unsafe { IsZoomed(hwnd).as_bool() };
            if !zoomed && (HTLEFT..=HTBOTTOMRIGHT).contains(&hit_code) {
                return hit;
            }

            let mut pt = POINT { x: get_x_lparam(lparam), y: get_y_lparam(lparam) };
            let mut client = RECT::default();
            // SAFETY: valid pointers for live `hwnd`.
            let ok = unsafe { ScreenToClient(hwnd, &mut pt).as_bool() && GetClientRect(hwnd, &mut client).is_ok() };
            if !ok {
                return LRESULT(HTCLIENT as isize);
            }
            let scale = scale_at(hwnd);
            if !zoomed {
                let border = (6.0 * scale).round().max(6.0) as i32;
                let on_left = pt.x >= 0 && pt.x < border;
                let on_right = pt.x >= client.right - border && pt.x < client.right;
                let on_top = pt.y >= 0 && pt.y < border;
                let on_bottom = pt.y >= client.bottom - border && pt.y < client.bottom;
                let resize = match (on_left, on_right, on_top, on_bottom) {
                    (true, _, true, _) => Some(HTTOPLEFT),
                    (_, true, true, _) => Some(HTTOPRIGHT),
                    (true, _, _, true) => Some(HTBOTTOMLEFT),
                    (_, true, _, true) => Some(HTBOTTOMRIGHT),
                    (true, _, _, _) => Some(HTLEFT),
                    (_, true, _, _) => Some(HTRIGHT),
                    (_, _, true, _) => Some(HTTOP),
                    (_, _, _, true) => Some(HTBOTTOM),
                    _ => None,
                };
                if let Some(code) = resize {
                    return LRESULT(code as isize);
                }
            }
            if metrics.drag_height > 0 {
                let drag_h = (f64::from(metrics.drag_height) * scale).round() as i32;
                let left_res = (f64::from(metrics.left_reserved) * scale).round() as i32;
                let right_res = (f64::from(metrics.right_reserved) * scale).round() as i32;
                if pt.y >= 0 && pt.y < drag_h && pt.x >= left_res && pt.x < client.right - right_res {
                    return LRESULT(HTCAPTION as isize);
                }
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_SIZE => {
            let kind = wparam.0 as u32;
            if kind == SIZE_MAXIMIZED || kind == SIZE_RESTORED {
                let zoomed = kind == SIZE_MAXIMIZED;
                if zoomed != last_maximized {
                    WINDOW_STATES.with(|m| {
                        if let Some(s) = m.borrow_mut().get_mut(&key) {
                            s.last_maximized = zoomed;
                            s.metrics.maximized = zoomed;
                        }
                    });
                    if let Some(cb) = &on_signal {
                        cb(WindowEventSignal::MaximizedChanged(zoomed));
                    }
                }
            }
            call_orig(orig_proc, hwnd, msg, wparam, lparam)
        }
        WM_ACTIVATE => {
            let active = loword_wparam(wparam) as u32;
            if (active == WA_ACTIVE || active == WA_CLICKACTIVE)
                && let Some(cb) = &on_signal
            {
                cb(WindowEventSignal::Activated);
            }
            call_orig(orig_proc, hwnd, msg, wparam, lparam)
        }
        WM_SETTINGCHANGE => {
            // Its parameter should name what changed. Programs that post this message instead of
            // sending it pass an address of their own memory, so nobody may read it here.
            if let Some(cb) = &on_signal {
                cb(WindowEventSignal::SystemThemeChanged);
            }
            call_orig(orig_proc, hwnd, msg, wparam, lparam)
        }
        WM_POWERBROADCAST => {
            if matches!(wparam.0 as u32, PBT_APMPOWERSTATUSCHANGE | PBT_POWERSETTINGCHANGE | PBT_APMRESUMEAUTOMATIC)
                && let Some(cb) = &on_signal
            {
                cb(WindowEventSignal::PowerChanged);
            }
            call_orig(orig_proc, hwnd, msg, wparam, lparam)
        }
        WM_XBUTTONDOWN => {
            if let Some(cb) = &on_signal {
                match hiword_wparam(wparam) {
                    XBUTTON1 => {
                        emit_nav(cb, false);
                        return LRESULT(1);
                    }
                    XBUTTON2 => {
                        emit_nav(cb, true);
                        return LRESULT(1);
                    }
                    _ => {}
                }
            }
            call_orig(orig_proc, hwnd, msg, wparam, lparam)
        }
        WM_APPCOMMAND => {
            if let Some(cb) = &on_signal {
                match appcommand_lparam(lparam) {
                    APPCOMMAND_BROWSER_BACKWARD => {
                        emit_nav(cb, false);
                        return LRESULT(1);
                    }
                    APPCOMMAND_BROWSER_FORWARD => {
                        emit_nav(cb, true);
                        return LRESULT(1);
                    }
                    _ => {}
                }
            }
            call_orig(orig_proc, hwnd, msg, wparam, lparam)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            if let Some(cb) = &on_signal {
                let vk = wparam.0 as u32;
                if vk == u32::from(VK_BROWSER_BACK.0) {
                    emit_nav(cb, false);
                    return LRESULT(0);
                }
                if vk == u32::from(VK_BROWSER_FORWARD.0) {
                    emit_nav(cb, true);
                    return LRESULT(0);
                }
                if let Some(pressed) = keys_pressed(vk) {
                    cb(WindowEventSignal::Keys(pressed));
                    return LRESULT(0);
                }
            }
            call_orig(orig_proc, hwnd, msg, wparam, lparam)
        }
        WM_NCDESTROY => {
            let removed = WINDOW_STATES.with(|m| m.borrow_mut().remove(&key));
            let orig = removed.and_then(|s| s.orig_proc);
            if let Some(proc_fn) = orig {
                // SAFETY: restore original wndproc before the HWND finishes tearing down.
                unsafe { SetWindowLongPtrW(hwnd, GWLP_WNDPROC, proc_fn as usize as isize) };
            }
            call_orig(orig, hwnd, msg, wparam, lparam)
        }
        _ => call_orig(orig_proc, hwnd, msg, wparam, lparam),
    }
}

/// Subclass the top-level HWND for true native frameless rendering (Aero Snap,
/// Snap Layouts, taskbar-aware maximize, subtle DWM shadow & Win11 rounded
/// corners), mouse back/forward buttons, keyboard shortcuts, and activation.
pub fn install_window_hooks(window: &Window, proxy_cb: Rc<dyn Fn(WindowEventSignal)>) {
    let hwnd = HWND(window.hwnd() as _);
    let key = hwnd.0 as isize;
    // SAFETY: `hwnd` is the live top-level window owned by tao on the UI thread.
    let zoomed = unsafe { IsZoomed(hwnd).as_bool() };

    let already_hooked = WINDOW_STATES.with(|m| {
        let mut map = m.borrow_mut();
        let entry = map.entry(key).or_default();
        entry.on_signal = Some(proxy_cb);
        entry.last_maximized = zoomed;
        entry.metrics.maximized = zoomed;
        entry.orig_proc.is_some()
    });

    if already_hooked {
        return;
    }

    // SAFETY: `hwnd` is owned by tao and accessed strictly on its UI thread.
    unsafe {
        // Ensure thickframe/caption/min/max/sysmenu stay intact for Aero Snap & Snap Layouts.
        let required = WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU;
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if (style & required.0) != required.0 {
            SetWindowLongW(hwnd, GWL_STYLE, (style | required.0) as i32);
        }

        let prev_raw = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, frameless_wndproc as *const () as isize);
        let orig_proc: WNDPROC = if prev_raw != 0 {
            Some(std::mem::transmute::<isize, unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT>(
                prev_raw,
            ))
        } else {
            None
        };
        WINDOW_STATES.with(|m| {
            if let Some(entry) = m.borrow_mut().get_mut(&key) {
                entry.orig_proc = orig_proc;
            }
        });

        let margins = MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 };
        if let Err(e) = DwmExtendFrameIntoClientArea(hwnd, &margins) {
            tracing::debug!("DwmExtendFrameIntoClientArea failed: {e}");
        }
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd.0,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&round as *const u32).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        // Trigger an immediate `WM_NCCALCSIZE` pass so the OS title bar vanishes before first paint.
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED,
        );
    }
}

/// Update draggable titlebar metrics consumed by `WM_NCHITTEST` and `WM_NCCALCSIZE`.
pub fn set_titlebar_metrics(window: &Window, metrics: TitlebarMetrics) {
    let key = window.hwnd();
    WINDOW_STATES.with(|m| {
        m.borrow_mut().entry(key).or_default().metrics = metrics;
    });
}

pub fn minimize_window(window: &Window) {
    window.set_minimized(true);
}

pub fn toggle_maximize_window(window: &Window) -> bool {
    let next = !is_window_maximized(window);
    window.set_maximized(next);
    next
}

pub fn close_window(window: &Window) {
    let hwnd = HWND(window.hwnd() as _);
    // SAFETY: `hwnd` is our live top-level window; `WM_CLOSE` routes cleanly through tao.
    let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

/// Close the windows that sites opened (`window.open` with a size), and say how many there were.
/// They belong to the engine: left alone they stay on the screen after the browser, with the
/// engine running and the profile in use. Each window of ours has an engine process of its own.
pub fn close_popups(view: &WebView) -> usize {
    unsafe extern "system" fn close(window: HWND, engine: LPARAM) -> BOOL {
        // SAFETY: `close_popups` passes a live pair and waits for the last window.
        let (process, closed) = unsafe { &mut *(engine.0 as *mut (u32, usize)) };
        let mut owner = 0;
        // SAFETY: plain calls; a window that is gone by now belongs to nobody.
        unsafe {
            GetWindowThreadProcessId(window, Some(&mut owner));
            if owner == *process && IsWindowVisible(window).as_bool() {
                let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
                *closed += 1;
            }
        }
        true.into()
    }
    let mut engine = (0, 0);
    // SAFETY: `webview()` returns the live `ICoreWebView2` COM object on the UI thread, and
    // `EnumWindows` returns after its last call to `close`.
    unsafe {
        if view.webview().BrowserProcessId(&mut engine.0).is_ok() && engine.0 != 0 {
            let _ = EnumWindows(Some(close), LPARAM(&raw mut engine as isize));
        }
    }
    engine.1
}

/// Initiate native OS caption dragging synchronously while the mouse button is down,
/// preserving Aero Snap and Snap Layouts.
pub fn start_drag_window(window: &Window) {
    let hwnd = HWND(window.hwnd() as _);
    // SAFETY: `hwnd` is our live top-level window on the UI thread.
    unsafe {
        let _ = ReleaseCapture();
        let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
    }
}

pub fn is_window_maximized(window: &Window) -> bool {
    let hwnd = HWND(window.hwnd() as _);
    // SAFETY: `hwnd` is our live top-level window.
    unsafe { IsZoomed(hwnd).as_bool() }
}

/// Theme the native title bar via DWM. On Windows 11 the caption, border and
/// text colours match the active theme (dark, light, OLED, Private Mode); on
/// Windows 10 the immersive dark mode flag toggles the dark/light frame.
/// The small icon is the one of the title and of Alt+Tab, the big one that of the taskbar.
pub fn set_window_icon(window: &Window, _ship: ShipIcon, picture: impl Fn(u32) -> Option<Icon>) {
    let side = |at_100: f64| (at_100 * window.scale_factor()).ceil() as u32;
    window.set_window_icon(picture(side(16.0)));
    window.set_taskbar_icon(picture(side(32.0)));
}

pub fn apply_window_theme(window: &Window, colors: WindowThemeColors) {
    let hwnd = window.hwnd() as _;
    let set = |attr: u32, value: u32| {
        // SAFETY: `hwnd` is the live top-level window owned by tao; the value
        // pointer is valid for the duration of the call and sized correctly.
        unsafe {
            DwmSetWindowAttribute(hwnd, attr as _, (&value as *const u32).cast(), std::mem::size_of::<u32>() as u32)
        }
    };
    let (br, bg, bb) = colors.bg;
    let (tr, tg, tb) = colors.text;
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(colors.dark));
    // These fail harmlessly on Windows 10.
    set(DWMWA_CAPTION_COLOR, colorref(br, bg, bb));
    set(DWMWA_BORDER_COLOR, colorref(br, bg, bb));
    set(DWMWA_TEXT_COLOR, colorref(tr, tg, tb));
}

fn page_theme(dark: bool) -> wry::Theme {
    if dark { wry::Theme::Dark } else { wry::Theme::Light }
}

/// From now on `script` runs at the start of every document and frame of the view, after those that
/// it has. The engine takes it before a load that is asked for later.
pub fn run_at_start(view: &WebView, script: &str) {
    let done = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|result, _| {
        if let Err(e) = result {
            tracing::warn!("a script for the next pages was not taken: {e}");
        }
        Ok(())
    }));
    // SAFETY: a live COM object, on the thread that made it.
    if let Err(e) = unsafe { view.webview().AddScriptToExecuteOnDocumentCreated(&HSTRING::from(script), &done) } {
        tracing::warn!("a script for the next pages was not taken: {e}");
    }
}

/// The engine finds the light parts of a page, in its frames too, and leaves pictures alone.
pub const DARKENS_BY_ITSELF: bool = true;

/// See [`crate::dark_sites`]. It counts for every page of the view until it is told again.
pub fn darken(view: &WebView, on: bool) {
    let choice = if on { json!({ "enabled": true }) } else { json!({}) };
    devtools(&view.webview(), "Emulation.setAutoDarkModeOverride", &choice, |answer| {
        if answer.is_none() {
            tracing::warn!("the engine doesn't darken pages");
        }
    });
}

/// One call tells the whole profile, see [`set_page_theme`].
pub const PAGE_THEME_PER_VIEW: bool = false;

/// Tell every page of the profile, open or not, which colour scheme the browser uses.
pub fn set_page_theme(view: &WebView, dark: bool) {
    if let Err(e) = view.set_theme(page_theme(dark)) {
        tracing::debug!("could not change the colour scheme of the pages: {e}");
    }
}

thread_local! {
    /// Captures the third-party cookie / tracking prevention toggle from
    /// [`configure_builder`] for the immediately following `attach_tab` call.
    static LAST_BLOCK_3P_COOKIES: Cell<Option<bool>> = const { Cell::new(None) };
}

pub fn configure_builder(builder: WebViewBuilder<'_>, options: EngineOptions) -> WebViewBuilder<'_> {
    if !options.is_chrome {
        LAST_BLOCK_3P_COOKIES.with(|c| c.set(Some(options.block_third_party_cookies)));
    }
    // An extension reaches every page of its profile, so ours have another one while there are any.
    // Without any there is one profile, and nothing more to keep in memory.
    let runs_extensions = options.switches.extensions && !options.is_private;
    let builder = match (runs_extensions, options.is_ours) {
        (true, true) => builder.with_browser_extensions_enabled(true).with_profile_name("interface"),
        (runs, _) => builder.with_browser_extensions_enabled(runs),
    };
    // WebView2 requires every view in the same profile to pass identical
    // additional browser arguments, so only vary by what is read once at
    // startup (never by runtime-toggleable prefs or `is_chrome`).
    builder
        .with_https_scheme(true)
        .with_additional_browser_args(browser_args(options.switches))
        .with_incognito(options.is_private)
        .with_theme(page_theme(options.dark_pages))
        // The slim bar over the page, as in Edge on Windows 11, instead of a white 17 px column.
        // An option of WebView2, not a switch; it has to be the same in the whole profile.
        // Pages that style their own bars keep them.
        .with_scroll_bar_style(ScrollBarStyle::FluentOverlay)
        // Our shortcut table handles every key (Ctrl+R, Ctrl+F, zoom...).
        // Leaving WebView2's own accelerators on made Ctrl+R/F5 reload twice.
        .with_browser_accelerator_keys(false)
        // The last view that is made decides for the whole profile.
        .with_general_autofill_enabled(options.remember_forms)
        // Ctrl+Scroll zoom stays native in tabs; changes are reported back.
        .with_hotkeys_zoom(!options.is_chrome)
        .with_default_context_menus(!options.is_chrome)
}

/// WebView2 shares one browser process per profile already.
pub fn relate_to_chrome<'a>(builder: WebViewBuilder<'a>, _chrome: &WebView) -> WebViewBuilder<'a> {
    builder
}

/// Without this `wry` makes a `CoreWebView2Environment` for each view, which looks for the
/// runtime and connects to the browser process again.
pub fn share_engine<'a>(builder: WebViewBuilder<'a>, chrome: &WebView) -> WebViewBuilder<'a> {
    builder.with_environment(chrome.environment())
}

/// WebView2 has no editing commands: the page's script runs them.
pub fn edit(_view: &WebView, _command: &str) -> bool {
    false
}

/// Whoever gets `true` has to close the clipboard.
fn open_clipboard(window: &Window) -> bool {
    let owner = Some(HWND(window.hwnd() as _));
    // Another program can be using it for an instant.
    (0..5).any(|i| {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        // SAFETY: the HWND belongs to our live window.
        unsafe { OpenClipboard(owner) }.is_ok()
    })
}

pub fn copy_text(window: &Window, text: &str) -> bool {
    fill_clipboard(window, text, &[])
}

/// As [`copy_text`], but Windows leaves the text out of the clipboard history (Win+V) and of the
/// person's other devices. Both would keep it after [`clear_copied_text`].
pub fn copy_secret(window: &Window, text: &str) -> bool {
    let asked_by = [
        w!("ExcludeClipboardContentFromMonitorProcessing"),
        w!("CanIncludeInClipboardHistory"),
        w!("CanUploadToCloudClipboard"),
    ];
    // SAFETY: names that end in zero.
    fill_clipboard(window, text, &asked_by.map(|name| unsafe { RegisterClipboardFormatW(name) }))
}

/// Put a text in the clipboard, and the number 0 in each of the formats `marks`.
fn fill_clipboard(window: &Window, text: &str, marks: &[u32]) -> bool {
    /// The clipboard is open.
    fn put(format: u32, data: &[u16]) -> bool {
        // SAFETY: the memory is filled while it is locked and belongs to the system once
        // `SetClipboardData` takes it.
        unsafe {
            GlobalAlloc(GMEM_MOVEABLE, data.len() * 2).is_ok_and(|memory| {
                let target = GlobalLock(memory).cast::<u16>();
                if !target.is_null() {
                    std::ptr::copy_nonoverlapping(data.as_ptr(), target, data.len());
                    let _ = GlobalUnlock(memory);
                    if SetClipboardData(format, Some(HANDLE(memory.0))).is_ok() {
                        return true;
                    }
                }
                let _ = GlobalFree(Some(memory));
                false
            })
        }
    }
    let text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    if !open_clipboard(window) {
        return false;
    }
    // SAFETY: the clipboard is open, and closed in every case.
    unsafe {
        // The marks first: without them a secret is not copied at all.
        let copied = EmptyClipboard().is_ok()
            && marks.iter().all(|mark| put(*mark, &[0, 0]))
            && put(CF_UNICODETEXT.0.into(), &text);
        let _ = CloseClipboard();
        copied
    }
}

/// Empty the clipboard if it still holds `text`.
pub fn clear_copied_text(window: &Window, text: &str, _ending: bool) {
    if !open_clipboard(window) {
        return;
    }
    let text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: the clipboard is open, so its memory stays valid; no more than its size is read.
    unsafe {
        if let Ok(data) = GetClipboardData(CF_UNICODETEXT.0.into()) {
            let memory = HGLOBAL(data.0);
            let current = GlobalLock(memory).cast::<u16>();
            let same = !current.is_null()
                && GlobalSize(memory) >= text.len() * 2
                && std::slice::from_raw_parts(current, text.len()) == text;
            let _ = GlobalUnlock(memory);
            if same {
                let _ = EmptyClipboard();
            }
        }
        let _ = CloseClipboard();
    }
}

/// The page menu that is open. WebView2 waits for `deferral`, and runs then the command
/// chosen in `args`: it copies the image it shows, whatever its format or address, and pastes
/// without the permission a script needs.
struct PageMenu {
    args: ICoreWebView2ContextMenuRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    copy_image: Option<i32>,
    paste: Option<i32>,
}

thread_local! {
    static PAGE_MENU: RefCell<Option<PageMenu>> = const { RefCell::new(None) };
}

/// Run a command of the open page menu. Returns false if it has none.
fn choose_in_page_menu(command: fn(&PageMenu) -> Option<i32>) -> bool {
    let chosen = PAGE_MENU.with_borrow(|menu| {
        menu.as_ref().and_then(|menu| {
            // SAFETY: live COM object, on the UI thread.
            let chosen = unsafe { menu.args.SetSelectedCommandId(command(menu)?) };
            chosen.inspect_err(|e| tracing::warn!("the page menu refused a command: {e}")).ok()
        })
    });
    close_page_menu();
    chosen.is_some()
}

/// Copy the image the open page menu was asked for.
pub fn copy_image(_view: &WebView, _url: &str, _page: &str) {
    choose_in_page_menu(|menu| menu.copy_image);
}

/// Paste where the open page menu was asked for. Returns false if the engine offers no such thing.
pub fn paste_from_menu(view: &WebView) -> bool {
    focus_view(view);
    choose_in_page_menu(|menu| menu.paste)
}

pub fn close_page_menu() {
    if let Some(menu) = PAGE_MENU.take() {
        // SAFETY: live COM object, on the UI thread, completed once.
        let _ = unsafe { menu.deferral.Complete() };
    }
}

/// Suppress the engine's menu in a page and report what was under the pointer, for the
/// browser's own menu.
pub fn attach_page_menu(view: &WebView, signal: Rc<dyn Fn(TabSignal)>) {
    let Ok(w11) = view.webview().cast::<ICoreWebView2_11>() else { return };
    let view_hwnd: HWND = view.hwnd();
    let mut token = 0;
    // SAFETY: live COM objects on the UI thread; the strings are freed by `take_pwstr`.
    unsafe {
        let _ = w11.add_ContextMenuRequested(
            &ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let _ = args.SetHandled(true);
                close_page_menu();
                let mut loc = POINT::default();
                let _ = args.Location(&mut loc);
                let scale = scale_at(view_hwnd).max(0.5);
                let x = f64::from(loc.x) / scale;
                let y = f64::from(loc.y) / scale;

                let mut link_url = None;
                let mut image_url = None;
                let mut selection_text = None;
                let mut is_editable = false;

                if let Ok(target) = args.ContextMenuTarget() {
                    let mut has_link = BOOL::default();
                    let mut raw = PWSTR::null();
                    if target.HasLinkUri(&mut has_link).is_ok()
                        && has_link.as_bool()
                        && target.LinkUri(&mut raw).is_ok()
                    {
                        link_url = Some(take_pwstr(raw)).filter(|s| !s.is_empty());
                    }
                    // `HasSourceUri` says no for images that have an address (WebView2 159): ask
                    // for the address itself.
                    let mut kind = COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND::default();
                    let mut raw = PWSTR::null();
                    if target.Kind(&mut kind).is_ok()
                        && kind == COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_IMAGE
                        && target.SourceUri(&mut raw).is_ok()
                    {
                        image_url = Some(take_pwstr(raw)).filter(|s| !s.is_empty());
                    }
                    let mut has_sel = BOOL::default();
                    if target.HasSelection(&mut has_sel).is_ok() && has_sel.as_bool() {
                        let mut raw = PWSTR::null();
                        if target.SelectionText(&mut raw).is_ok() {
                            let s = take_pwstr(raw);
                            if !s.trim().is_empty() {
                                selection_text = Some(s);
                            }
                        }
                    }
                    let mut editable = BOOL::default();
                    if target.IsEditable(&mut editable).is_ok() {
                        is_editable = editable.as_bool();
                    }
                }

                let can_copy_image = wait_for_choice(&args) && image_url.is_some();
                signal(TabSignal::ContextMenu(WebContextMenuInfo {
                    x,
                    y,
                    link_url,
                    image_url,
                    can_copy_image,
                    selection_text,
                    is_editable,
                }));
                Ok(())
            })),
            &mut token,
        );
    }
}

/// Keep WebView2 waiting for the choice in our menu, if that can be a command of the engine.
/// Returns whether it can copy an image.
///
/// # Safety
/// `args` belongs to the event being handled, on the UI thread.
unsafe fn wait_for_choice(args: &ICoreWebView2ContextMenuRequestedEventArgs) -> bool {
    let (mut copy_image, mut paste) = (None, None);
    // SAFETY: see above.
    let menu = unsafe {
        (|| {
            let items = args.MenuItems()?;
            let mut count = 0;
            items.Count(&mut count)?;
            for i in 0..count {
                let item = items.GetValueAtIndex(i)?;
                let mut name = PWSTR::null();
                item.Name(&mut name)?;
                let command = match take_pwstr(name).as_str() {
                    "copyImage" => &mut copy_image,
                    "paste" => &mut paste,
                    _ => continue,
                };
                let mut id = -1;
                item.CommandId(&mut id)?;
                *command = Some(id);
            }
            if copy_image.is_none() && paste.is_none() {
                return Ok(None);
            }
            windows::core::Result::Ok(Some(PageMenu {
                args: args.clone(),
                deferral: args.GetDeferral()?,
                copy_image,
                paste,
            }))
        })()
    };
    let menu = menu.unwrap_or_default();
    let can_copy_image = menu.as_ref().is_some_and(|menu| menu.copy_image.is_some());
    PAGE_MENU.set(menu);
    can_copy_image
}

/// The engine drops the tooltip together with the `title` it came from.
pub fn allow_tooltip(_view: &WebView, _allow: bool) {}

/// Stop loading, also before the first page of the view.
pub fn stop_loading(view: &WebView) {
    // SAFETY: `webview()` returns the live `ICoreWebView2` COM object on the UI thread.
    if let Err(e) = unsafe { view.webview().Stop() } {
        tracing::debug!("could not stop loading: {e}");
    }
}

/// `sharp`: every pixel (PNG), else JPEG, which the engine writes sooner.
pub fn take_picture(view: &WebView, sharp: bool, done: PictureDone) {
    let format =
        if sharp { COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG } else { COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_JPEG };
    // SAFETY: a new memory stream that this function and the handler own together.
    let Some(stream) = (unsafe { SHCreateMemStream(None) }) else { return done(None) };
    let file = stream.clone();
    let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
        done(result.ok().and_then(|()| read_stream(&file)));
        Ok(())
    }));
    // SAFETY: the live COM object of the view, on the UI thread. The engine drops the handler, and
    // `done` with it, when the call fails.
    if let Err(e) = unsafe { view.webview().CapturePreview(format, &stream, &handler) } {
        tracing::warn!("no picture of the page: {e}");
    }
}

/// Ask the engine through the protocol of the developer tools. No tools open for that, and the page
/// can't tell. `done` gets the answer as JSON.
pub(super) fn devtools(engine: &ICoreWebView2, method: &str, parameters: &serde_json::Value, done: impl FnOnce(Option<String>) + 'static) {
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, answer| {
        done(result.is_ok().then_some(answer));
        Ok(())
    }));
    // SAFETY: the live COM object of the view, on the UI thread. The engine drops the handler, and
    // `done` with it, when the call fails.
    if let Err(e) = unsafe { engine.CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from(parameters.to_string()), &handler) } {
        tracing::warn!("{method}: {e}");
    }
}

pub(super) fn json_of(answer: Option<String>) -> serde_json::Value {
    answer.and_then(|a| serde_json::from_str(&a).ok()).unwrap_or_default()
}

/// A value in the answer of [`devtools`].
fn value_in<'a>(answer: &'a serde_json::Value, path: &str) -> &'a serde_json::Value {
    answer.pointer(path).unwrap_or(&serde_json::Value::Null)
}

/// The frame that is the page itself.
fn main_frame(engine: &ICoreWebView2, done: impl FnOnce(Option<String>) + 'static) {
    devtools(engine, "Page.getFrameTree", &json!({}), move |answer| {
        let answer = json_of(answer);
        done(value_in(&answer, "/frameTree/frame/id").as_str().map(str::to_string));
    });
}

pub(super) fn since_input() -> Option<Duration> {
    use ::windows::Win32::System::SystemInformation::GetTickCount;
    use ::windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut last = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: the structure is ours and says how large it is.
    unsafe {
        GetLastInputInfo(&mut last).as_bool().then(|| Duration::from_millis(GetTickCount().wrapping_sub(last.dwTime).into()))
    }
}

/// The main process of the engine.
pub fn engine_process(view: &WebView) -> Option<u32> {
    let mut engine = 0;
    // SAFETY: a live view on the UI thread.
    unsafe { view.webview().BrowserProcessId(&mut engine).ok()? };
    (engine != 0).then_some(engine)
}

/// How long nobody has touched the keyboard or the mouse in a window of the browser: ours, or one that
/// a site opened, which belongs to the engine of `view`. Without an answer it counts as in use.
pub fn since_use(view: &WebView) -> Duration {
    let mut front = 0;
    // SAFETY: a plain query; no window in front gives 0.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut front));
    }
    let ours = front != 0 && (front == std::process::id() || Some(front) == engine_process(view));
    if ours { since_input().unwrap_or_default() } else { Duration::MAX }
}

/// Run a script that only reads, in a world of its own.
pub fn read_page(view: &WebView, script: &'static str, done: PageText) {
    let engine: ICoreWebView2 = view.webview();
    let asked = engine.clone();
    main_frame(&engine, move |frame| {
        let Some(frame) = frame else { return done(None) };
        let world = json!({ "frameId": frame, "worldName": OWN_WORLD });
        let run = asked.clone();
        devtools(&asked, "Page.createIsolatedWorld", &world, move |answer| {
            let answer = json_of(answer);
            let Some(context) = value_in(&answer, "/executionContextId").as_i64() else { return done(None) };
            let ask = json!({ "expression": script, "contextId": context, "returnByValue": true });
            devtools(&run, "Runtime.evaluate", &ask, done);
        });
    });
}

/// The files of one page while they come, one after the other so that no answer is large.
struct Files {
    engine: ICoreWebView2,
    frame: String,
    left: std::vec::IntoIter<String>,
    found: Vec<(String, String)>,
    bytes: usize,
    done: FilesDone,
}

/// Empty once `done` was told.
type Coming = Rc<RefCell<Option<Files>>>;

fn next_file(coming: Coming) {
    let mut now = coming.borrow_mut();
    let Some(files) = now.as_mut() else { return };
    let Some(url) = files.left.next().filter(|_| files.bytes < crate::timemachine::files::MOST_OF_A_PAGE) else {
        drop(now);
        return no_more_files(&coming);
    };
    let engine = files.engine.clone();
    let ask = json!({ "frameId": files.frame, "url": url });
    drop(now);
    devtools(&engine, "Page.getResourceContent", &ask, move |answer| {
        let mut now = coming.borrow_mut();
        let Some(files) = now.as_mut() else { return };
        if let Some(answer) = answer {
            files.bytes += answer.len();
            files.found.push((url, answer));
        }
        drop(now);
        next_file(coming);
    });
}

fn no_more_files(coming: &Coming) {
    let Some(files) = coming.borrow_mut().take() else { return };
    devtools(&files.engine, "Page.disable", &json!({}), |_| {});
    (files.done)(PageFiles::Answers(files.found));
}

/// Files that the engine has in its memory or cache. What it no longer has stays out: a page names any
/// address it likes, also one of this computer or of the network at home, and asking for it here would
/// go past the rules of the engine for pages.
pub fn page_files(view: &WebView, urls: Vec<String>, done: FilesDone) -> Enough {
    let engine: ICoreWebView2 = view.webview();
    let files = Files { engine: engine.clone(), frame: String::new(), left: urls.into_iter(), found: Vec::new(), bytes: 0, done };
    let coming: Coming = Rc::new(RefCell::new(Some(files)));
    let enough = Rc::clone(&coming);
    let asked = engine.clone();
    main_frame(&engine, move |frame| {
        let Some(frame) = frame else { return no_more_files(&coming) };
        if let Some(files) = coming.borrow_mut().as_mut() {
            files.frame = frame;
        }
        // The engine holds back the files of a page that isn't on the screen, without an end.
        devtools(&asked, "Page.setWebLifecycleState", &json!({ "state": "active" }), |_| {});
        devtools(&asked, "Page.enable", &json!({}), move |_| next_file(coming));
    });
    Box::new(move || no_more_files(&enough))
}

fn read_stream(stream: &IStream) -> Option<Vec<u8>> {
    let mut stat = STATSTG::default();
    // SAFETY: a live stream; `Read` gets a buffer of the length it is told.
    unsafe {
        stream.Stat(&mut stat, STATFLAG_NONAME).ok()?;
        stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
        let mut bytes = vec![0u8; usize::try_from(stat.cbSize).ok()?];
        let mut read = 0u32;
        stream.Read(bytes.as_mut_ptr().cast(), u32::try_from(bytes.len()).ok()?, Some(&mut read)).ok().ok()?;
        bytes.truncate(read as usize);
        (!bytes.is_empty()).then_some(bytes)
    }
}

/// The tab closed or went to sleep: the engine ends the page, also one stuck in a script.
pub fn let_go(view: WebView) {
    drop(view);
}

/// What a view shows until its first website is there. The engine fills one for dark pages with a grey of its
/// own, whatever colour it is given, and that flashed between two black pages. So it lets through what is behind.
pub fn before_website(_theme: wry::RGBA) -> wry::RGBA {
    (0, 0, 0, 0)
}

/// Websites expect a white canvas: many name no colour of their own.
pub fn website_canvas(view: &WebView) -> wry::Result<()> {
    view.set_background_color((255, 255, 255, 255))
}

/// Ask for the first page of a view again. The engine ignores that while it asks for the same address.
pub fn load_again(view: &WebView, url: &str) -> wry::Result<()> {
    stop_loading(view);
    view.load_url(url)
}

pub fn open_devtools(view: &WebView) {
    // SAFETY: `webview()` returns the live `ICoreWebView2` COM object on the UI thread.
    let _ = unsafe { view.webview().OpenDevToolsWindow() };
}

/// Everything of a profile is in its folder.
pub fn has_profiles() -> bool {
    true
}

/// Not needed: see [`has_profiles`].
pub fn forget_engine_store(_profile: &str) {}

/// Not needed: see [`TRIMS_PAGES`].
pub fn trim_page(_view: &WebView) {}

/// Ask WebView2 to trim memory and optionally suspend hidden tabs; resume
/// immediately when a tab returns to the foreground.
pub fn set_background(view: &WebView, background: bool, can_suspend: bool) {
    if !background && let Ok(w3) = view.webview().cast::<ICoreWebView2_3>() {
        // SAFETY: valid COM object owned by the live web view; Resume on a
        // non-suspended view is a harmless no-op.
        let _ = unsafe { w3.Resume() };
    }
    let level = if background { MemoryUsageLevel::Low } else { MemoryUsageLevel::Normal };
    if let Err(e) = view.set_memory_usage_level(level) {
        tracing::debug!("could not change memory usage level: {e}");
    }
    if background
        && can_suspend
        && let Ok(w3) = view.webview().cast::<ICoreWebView2_3>()
    {
        let handler = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
        // SAFETY: valid COM object owned by the live web view; errors (e.g.
        // already suspended or unsupported) are safely ignored.
        let _ = unsafe { w3.TrySuspend(&handler) };
    }
}

/// Start or stop the drawing of a view that keeps its place.
pub fn set_drawn(view: &WebView, drawn: bool) {
    // SAFETY: live COM object, on the UI thread.
    if let Err(e) = unsafe { view.controller().SetIsVisible(drawn) } {
        tracing::debug!("could not change whether a view is drawn: {e}");
    }
}

/// Let the system take back what a process has in memory and doesn't use. What is needed again comes
/// back by itself, mostly without the disk. What the process asked the system for (its private bytes)
/// stays the same.
fn trim(process: HANDLE) {
    // SAFETY: a live handle or the one of this process; both sizes at their largest value mean "all of it".
    if let Err(e) = unsafe { SetProcessWorkingSetSize(process, usize::MAX, usize::MAX) } {
        tracing::debug!("could not give memory back: {e}");
    }
}

/// [`trim`] for this process.
pub fn trim_working_set() {
    // SAFETY: the pseudo handle of this process needs no end.
    trim(unsafe { GetCurrentProcess() });
}

/// [`trim`] for this process, for the ones that the engine has for the whole browser, and for the one
/// of the top bar (`chrome`). A page that took long to come back would be noticed, so those of the
/// websites are left alone.
pub fn give_memory_back(chrome: &WebView) {
    trim_working_set();
    // SAFETY: live COM objects of the view, on the UI thread. The engine calls the handler there too.
    let asked = unsafe {
        (|| {
            let mut bar = 0;
            chrome.webview().cast::<ICoreWebView2_20>()?.FrameId(&mut bar)?;
            let engine = chrome.environment().cast::<ICoreWebView2Environment13>()?;
            engine.GetProcessExtendedInfos(&GetProcessExtendedInfosCompletedHandler::create(Box::new(
                move |result, processes| {
                    if let Some(all) = result.ok().and(processes) {
                        shared_processes(&all, bar).into_iter().for_each(trim_other);
                    }
                    Ok(())
                },
            )))
        })()
    };
    if let Err(e) = asked {
        tracing::debug!("the engine did not name its processes: {e}");
    }
}

/// The processes of the engine that belong to no website.
fn shared_processes(processes: &ICoreWebView2ProcessExtendedInfoCollection, bar: u32) -> Vec<u32> {
    let mut found = Vec::new();
    // SAFETY: live COM objects that the engine handed over, on the UI thread.
    unsafe {
        let mut count = 0;
        let _ = processes.Count(&mut count);
        for i in 0..count {
            let Ok(process) = processes.GetValueAtIndex(i) else { continue };
            let Ok(info) = process.ProcessInfo() else { continue };
            let (mut kind, mut id) = (COREWEBVIEW2_PROCESS_KIND::default(), 0);
            if info.Kind(&mut kind).is_err() || info.ProcessId(&mut id).is_err() {
                continue;
            }
            let shared = match kind {
                COREWEBVIEW2_PROCESS_KIND_BROWSER | COREWEBVIEW2_PROCESS_KIND_GPU | COREWEBVIEW2_PROCESS_KIND_UTILITY => true,
                COREWEBVIEW2_PROCESS_KIND_RENDERER => {
                    let pages = pages_of(&process);
                    !pages.is_empty() && pages.iter().all(|&(page, _)| page == bar)
                }
                _ => false,
            };
            found.extend(u32::try_from(id).ok().filter(|_| shared));
        }
    }
    found
}

fn trim_other(process: u32) {
    // SAFETY: the handle lives until `CloseHandle`.
    unsafe {
        match OpenProcess(PROCESS_SET_QUOTA, false, process) {
            Ok(handle) => {
                trim(handle);
                let _ = CloseHandle(handle);
            }
            Err(e) => tracing::debug!("a process of the engine can't be asked for its memory: {e}"),
        }
    }
}

/// Bring a child web view above its siblings (the overlay).
pub fn raise(view: &WebView) {
    restack(view, HWND_TOP);
}

/// Put a child web view right under another one, in one step.
pub fn place_under(view: &WebView, above: &WebView) {
    restack(view, above.hwnd());
}

fn restack(view: &WebView, after: HWND) {
    // SAFETY: wry's container windows for live web views, or a constant.
    if let Err(e) =
        unsafe { SetWindowPos(view.hwnd(), Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) }
    {
        tracing::debug!("could not change the order of the views: {e}");
    }
}

/// Leave out a part of a view. Its window gets a region: the engine draws the page as before, and the
/// system neither shows that part nor sends the pointer to it.
pub fn cut(view: &WebView, cut: Cut) {
    // SAFETY: wry's container window for a live web view. It owns the region from the call on.
    unsafe {
        let region = (cut != Cut::default())
            .then(|| CreateRectRgn(cut.left as i32, 0, (cut.width - cut.right) as i32, cut.height as i32));
        if SetWindowRgn(view.hwnd(), region, true) == 0 {
            tracing::debug!("could not leave out a part of a view");
        }
    }
}

/// Call `tell` once for each picture of the screen, for `lasts`, or until it returns false.
pub fn each_frame(_window: &Window, lasts: Duration, tell: impl Fn() -> bool + Send + 'static) {
    std::thread::spawn(move || {
        let end = Instant::now() + lasts;
        while Instant::now() < end {
            let before = Instant::now();
            // SAFETY: plain call. It returns after the next picture, or at once when there is none.
            let waited = unsafe { DwmFlush() }.is_ok() && before.elapsed() > Duration::from_millis(1);
            if !waited {
                std::thread::sleep(Duration::from_millis(5));
            }
            if !tell() {
                break;
            }
        }
    });
}

/// Pointer position inside the window, in physical pixels.
pub fn pointer_in_window(window: &Window) -> Option<(f64, f64)> {
    let pointer = window.cursor_position().ok()?;
    let origin = window.inner_position().ok()?;
    Some((pointer.x - f64::from(origin.x), pointer.y - f64::from(origin.y)))
}

/// Give a view the keyboard focus and move WebView2's inner focus immediately
/// (fixes typing & shortcuts right after `Alt+Tab` without clicking).
pub fn focus_view(view: &WebView) {
    // `MoveFocus`, a call that waits for the browser process: once is enough.
    if let Err(e) = view.focus() {
        tracing::debug!("MoveFocus failed: {e}");
    }
}

thread_local! {
    /// The view of each window that had the keyboard last. Windows gives it to the window itself
    /// when it is active again.
    static LAST_FOCUS: RefCell<HashMap<isize, ICoreWebView2Controller>> = RefCell::default();
}

/// Remember when `view` gets the keyboard, from us or from a click.
fn track_focus(view: &WebView) {
    let mut token = 0i64;
    // SAFETY: live COM controller and window, on the UI thread.
    let tracked = unsafe {
        let hwnd = view.hwnd();
        view.controller().add_GotFocus(
            &FocusChangedEventHandler::create(Box::new(move |controller, _| {
                if let Some(controller) = controller {
                    // Its page can have come from another window.
                    let window = GetAncestor(hwnd, GA_ROOT).0 as isize;
                    LAST_FOCUS.with_borrow_mut(|last| last.insert(window, controller));
                }
                Ok(())
            })),
            &mut token,
        )
    };
    if let Err(e) = tracked {
        tracing::warn!("could not follow the keyboard focus: {e}");
    }
}

/// Whether what is typed goes to `view`, or does once its window is active again.
pub fn has_keyboard(window: &Window, view: &WebView) -> bool {
    LAST_FOCUS.with_borrow(|last| last.get(&window.hwnd()).is_some_and(|last| *last == view.controller()))
}

/// Whether `window` is the active one of this program now. `MoveFocus` in another one activates it.
pub fn is_active(window: &Window) -> bool {
    // SAFETY: a plain query about the windows of this thread.
    unsafe { GetActiveWindow() == HWND(window.hwnd() as _) }
}

/// Give the keyboard back to the view that had it when the window was last active.
/// Returns false when no view had it, or it is gone.
pub fn refocus(window: &Window) -> bool {
    let hwnd = HWND(window.hwnd() as _);
    // SAFETY: plain queries about the pointer and our live window.
    let clicked_a_view = unsafe {
        let mut at = POINT::default();
        GetAsyncKeyState(i32::from(VK_LBUTTON.0)) < 0 && GetCursorPos(&mut at).is_ok() && {
            let under = WindowFromPoint(at);
            under != hwnd && GetAncestor(under, GA_ROOT) == hwnd
        }
    };
    // The click that activated the window decides, and arrives on its own.
    if clicked_a_view {
        return true;
    }
    let last = LAST_FOCUS.with_borrow(|last| last.get(&(hwnd.0 as isize)).cloned());
    last.is_some_and(|controller| {
        let mut visible = BOOL::default();
        // SAFETY: a closed controller answers with an error.
        unsafe {
            controller.IsVisible(&mut visible).is_ok()
                && visible.as_bool()
                && controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC).is_ok()
        }
    })
}

/// With its whole path: a program that is asked for by its name is looked for next to ours first.
fn explorer() -> std::process::Command {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    std::process::Command::new(Path::new(&windows).join("explorer.exe"))
}

/// Also for the addresses of the settings of Windows (`ms-settings:`).
pub fn open_path(path: &Path) -> bool {
    explorer().arg(path).spawn().is_ok()
}

pub fn reveal_path(path: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    explorer().raw_arg(format!("/select,\"{}\"", path.display())).spawn().is_ok()
}

/// DPAPI already seals the key file for this user (see `vault.rs`).
pub fn keyring() -> Option<&'static dyn crate::vault::Keyring> {
    None
}

pub const ENGINE_DATABASES: &[&str] = &[];

/// The allocator of the system gives freed memory back by itself.
pub fn release_freed_memory() {}

/// Battery and charger, read when asked.
pub fn system_power() -> PowerStatus {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is a valid writable `SYSTEM_POWER_STATUS` struct.
    if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
        return PowerStatus::default();
    }
    PowerStatus::from_windows(status.ACLineStatus, status.BatteryFlag, status.BatteryLifePercent)
}

/// `WM_POWERBROADCAST` reports every change: no timer.
pub const POWER_EVENTS: bool = true;

/// Every window hears about the charger. While this lives, the window also hears about each
/// percent of the battery (as [`WindowEventSignal::PowerChanged`]).
pub struct PowerWatch(Vec<HPOWERNOTIFY>);

impl PowerWatch {
    pub fn start(window: &Window, _on_change: Rc<dyn Fn()>) -> Self {
        let hwnd = HANDLE(window.hwnd() as _);
        let register = |setting: &windows::core::GUID| {
            // SAFETY: `hwnd` is our live top-level window; the handle is given back in `drop`.
            unsafe { RegisterPowerSettingNotification(hwnd, setting, DEVICE_NOTIFY_WINDOW_HANDLE) }
                .inspect_err(|e| tracing::debug!("no power events: {e}"))
                .ok()
        };
        Self([&GUID_ACDC_POWER_SOURCE, &GUID_BATTERY_PERCENTAGE_REMAINING].into_iter().filter_map(register).collect())
    }
}

impl Drop for PowerWatch {
    fn drop(&mut self) {
        for handle in self.0.drain(..) {
            // SAFETY: a handle from `RegisterPowerSettingNotification`, released once.
            let _ = unsafe { UnregisterPowerSettingNotification(handle) };
        }
    }
}

/// Every window hears about it, as [`WindowEventSignal::SystemThemeChanged`].
pub struct ThemeWatch;

impl ThemeWatch {
    pub fn start(_on_change: Rc<dyn Fn()>) -> Self {
        Self
    }
}

/// Read the Windows dark/light app theme preference from the user registry.
/// Defaults to `true` (dark) if the key is absent or unreadable.
pub fn system_prefers_dark() -> bool {
    let subkey = HSTRING::from("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let value_name = HSTRING::from("AppsUseLightTheme");
    let mut data: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: `subkey` and `value_name` are valid null-terminated UTF-16 strings;
    // `data` and `size` point to properly aligned writable stack storage.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &subkey,
            &value_name,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status == ERROR_SUCCESS { data == 0 } else { true }
}

/// Open a native Windows folder picker dialog parented to `window`.
pub fn pick_folder(window: &Window, initial: Option<&Path>) -> Option<PathBuf> {
    pick(window, initial, FOS_PICKFOLDERS, None)
}

/// The same for a file with an extension.
pub fn pick_package(window: &Window) -> Option<PathBuf> {
    let kinds = w!("*.crx; *.zip");
    pick(window, None, FOS_FILEMUSTEXIST, Some(COMDLG_FILTERSPEC { pszName: kinds, pszSpec: w!("*.crx;*.zip") }))
}

fn pick(window: &Window, initial: Option<&Path>, what: FILEOPENDIALOGOPTIONS, kinds: Option<COMDLG_FILTERSPEC>) -> Option<PathBuf> {
    let hwnd = HWND(window.hwnd() as _);
    // SAFETY: COM is initialized on the main UI thread by tao/wry; every COM
    // interface pointer is RAII-managed and `CoTaskMemFree` frees `GetDisplayName`.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | what | FOS_FORCEFILESYSTEM);
        if let Some(kinds) = kinds {
            let _ = dialog.SetFileTypes(&[kinds]);
        }
        if let Some(dir) = initial.filter(|p| p.exists()) {
            let wide = HSTRING::from(dir.as_os_str());
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&wide, None) {
                let _ = dialog.SetFolder(&item);
            }
        }
        dialog.Show(Some(hwnd)).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = raw.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw.0.cast()));
        path
    }
}

/// Open a native Windows save-file dialog parented to `window`.
pub fn pick_save_file(window: &Window, default_dir: Option<&Path>, suggested_name: &str) -> Option<PathBuf> {
    let hwnd = HWND(window.hwnd() as _);
    // SAFETY: COM is initialized on the main UI thread by tao/wry; every COM
    // interface pointer is RAII-managed and `CoTaskMemFree` frees `GetDisplayName`.
    unsafe {
        let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM);
        if let Some(dir) = default_dir.filter(|p| p.exists()) {
            let wide = HSTRING::from(dir.as_os_str());
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&wide, None) {
                let _ = dialog.SetFolder(&item);
            }
        }
        if !suggested_name.is_empty() {
            let name = HSTRING::from(suggested_name);
            let _ = dialog.SetFileName(&name);
        }
        dialog.Show(Some(hwnd)).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = raw.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw.0.cast()));
        path
    }
}

/// Return the raw HWND for passing to off-thread native dialogs.
pub fn window_hwnd_raw(window: &Window) -> isize {
    window.hwnd()
}

/// Thread-safe native Windows save-file dialog designed to run on a background
/// worker thread (never inside a WebView2 COM callback). Initializes COM STA
/// for the worker thread and tears it down automatically via RAII.
pub fn pick_save_file_off_thread(
    hwnd_raw: isize,
    default_dir: Option<PathBuf>,
    suggested_name: String,
) -> Option<PathBuf> {
    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: matches a successful `CoInitializeEx` on this worker thread.
                unsafe { CoUninitialize() };
            }
        }
    }
    // SAFETY: called on a dedicated worker thread; `ComGuard` balances `CoUninitialize`.
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let _guard = ComGuard(hr.is_ok());
    let owner = (hwnd_raw != 0).then_some(HWND(hwnd_raw as _));
    // SAFETY: COM is initialized on this thread; every COM interface is RAII-managed.
    unsafe {
        let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM);
        if let Some(dir) = default_dir.as_deref().filter(|p| p.exists()) {
            let wide = HSTRING::from(dir.as_os_str());
            if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&wide, None) {
                let _ = dialog.SetFolder(&item);
            }
        }
        if !suggested_name.is_empty() {
            let name = HSTRING::from(suggested_name.as_str());
            let _ = dialog.SetFileName(&name);
        }
        dialog.Show(owner).ok()?;
        let item = dialog.GetResult().ok()?;
        let raw = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = raw.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw.0.cast()));
        path
    }
}

/// The private bytes of the processes that draw the page: the one of the page itself, and those that
/// have only frames of this tab. Asks the engine once, and keeps nothing.
pub fn tab_memory(view: &WebView, _ours: bool, done: MemoryDone) {
    let done = Rc::new(Cell::new(Some(done)));
    let answer = Rc::clone(&done);
    // SAFETY: live COM objects of the view, on the UI thread. The engine calls the handler there too.
    let asked = unsafe {
        (|| {
            let mut page = 0;
            view.webview().cast::<ICoreWebView2_20>()?.FrameId(&mut page)?;
            let engine = view.environment().cast::<ICoreWebView2Environment13>()?;
            engine.GetProcessExtendedInfos(&GetProcessExtendedInfosCompletedHandler::create(Box::new(
                move |result, processes| {
                    let memory = result.ok().and(processes).and_then(|all| memory_of_page(&all, page));
                    if let Some(done) = answer.take() {
                        done(memory);
                    }
                    Ok(())
                },
            )))
        })()
    };
    if let Err(e) = asked {
        tracing::debug!("no memory of the page: {e}");
        if let Some(done) = done.take() {
            done(None);
        }
    }
}

fn memory_of_page(processes: &ICoreWebView2ProcessExtendedInfoCollection, page: u32) -> Option<PageMemory> {
    let mut found: Option<PageMemory> = None;
    let mut frames_elsewhere = 0.0;
    // SAFETY: live COM objects that the engine handed over, on the UI thread.
    unsafe {
        let mut count = 0;
        processes.Count(&mut count).ok()?;
        for i in 0..count {
            let Ok(process) = processes.GetValueAtIndex(i) else { continue };
            let Ok(info) = process.ProcessInfo() else { continue };
            let (mut kind, mut id) = (COREWEBVIEW2_PROCESS_KIND::default(), 0);
            if info.Kind(&mut kind).is_err() || kind != COREWEBVIEW2_PROCESS_KIND_RENDERER || info.ProcessId(&mut id).is_err() {
                continue;
            }
            let (mut main, mut ours, mut others) = (false, false, false);
            for (top, is_main) in pages_of(&process) {
                main |= top == page && is_main;
                ours |= top == page;
                others |= top != page;
            }
            let mb = || private_mb(u32::try_from(id).ok()?);
            if main {
                found = mb().map(|mb| PageMemory { mb, shared: others });
            } else if ours && !others {
                frames_elsewhere += mb().unwrap_or(0.0);
            }
        }
    }
    found.map(|page| PageMemory { mb: page.mb + frames_elsewhere, ..page })
}

/// What a process draws: for each frame the id of its page, and whether it is the page itself.
fn pages_of(process: &ICoreWebView2ProcessExtendedInfo) -> Vec<(u32, bool)> {
    let mut found = Vec::new();
    // SAFETY: live COM objects of the engine, on the UI thread. The iterator doesn't hold the list:
    // without `list` it reads memory that is gone, and the browser ends (seen with WebView2 158).
    unsafe {
        let Ok(list) = process.AssociatedFrameInfos() else { return found };
        let Ok(frames) = list.GetIterator() else { return found };
        let mut more = BOOL(0);
        while frames.HasCurrent(&mut more).is_ok() && more.as_bool() {
            found.extend(frames.GetCurrent().ok().and_then(|frame| page_of_frame(&frame)));
            if frames.MoveNext(&mut more).is_err() {
                break;
            }
        }
        drop((frames, list));
    }
    found
}

/// The id of the page that a frame belongs to, and whether the frame is the page itself.
fn page_of_frame(frame: &ICoreWebView2FrameInfo) -> Option<(u32, bool)> {
    let mut frame: ICoreWebView2FrameInfo2 = frame.cast().ok()?;
    let mut is_main = true;
    // SAFETY: a live COM object of the engine. No page has frames this deep.
    unsafe {
        for _ in 0..64 {
            let Some(parent) = frame.ParentFrameInfo().ok().and_then(|parent| parent.cast().ok()) else { break };
            (frame, is_main) = (parent, false);
        }
        let mut id = 0;
        frame.FrameId(&mut id).ok()?;
        Some((id, is_main))
    }
}

pub(super) fn private_mb(process: u32) -> Option<f32> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    // SAFETY: the handle lives until `CloseHandle`, and the call gets the size of the structure it fills.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let read = GetProcessMemoryInfo(handle, (&raw mut counters).cast(), size);
        let _ = CloseHandle(handle);
        read.ok()?;
    }
    (counters.PrivateUsage > 0).then_some((counters.PrivateUsage as f64 / 1_048_576.0) as f32)
}

pub struct Engine;

fn resource_type(context: COREWEBVIEW2_WEB_RESOURCE_CONTEXT) -> ResourceType {
    match context {
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT => ResourceType::Document,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_STYLESHEET => ResourceType::Stylesheet,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE => ResourceType::Image,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA => ResourceType::Media,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FONT => ResourceType::Font,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT => ResourceType::Script,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST | COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH => {
            ResourceType::Xhr
        }
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING => ResourceType::Ping,
        COREWEBVIEW2_WEB_RESOURCE_CONTEXT_WEBSOCKET => ResourceType::WebSocket,
        _ => ResourceType::Other,
    }
}

impl Engine {
    /// Stop a download of the engine at once.
    pub fn cancel_download(&self, id: u64) {
        super::windows_downloads::cancel(id);
    }
}

/// Tell when a page gets another address, or another place in its history, without a load.
pub fn watch_address(view: &WebView, signal: Rc<dyn Fn(TabSignal)>) -> AddressWatch {
    let webview = view.webview();
    let moved = Rc::clone(&signal);
    let source = SourceChangedEventHandler::create(Box::new(move |_, args| {
        let mut is_load = BOOL::default();
        if let Some(args) = args {
            // SAFETY: the engine's own object, inside its event.
            unsafe { args.IsNewDocument(&mut is_load)? };
        }
        if !is_load.as_bool() {
            moved(TabSignal::AddressChanged);
        }
        Ok(())
    }));
    let history = HistoryChangedEventHandler::create(Box::new(move |_, _| {
        signal(TabSignal::AddressChanged);
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: a live view, on the thread that made it.
    let watched = unsafe {
        webview.add_SourceChanged(&source, &mut token).and_then(|()| webview.add_HistoryChanged(&history, &mut token))
    };
    if let Err(e) = watched {
        tracing::warn!("addresses that apps change by themselves will not show: {e}");
    }
    AddressWatch
}

/// Tell when the engine draws our pages in another size.
pub fn watch_scale(chrome: &WebView, tell: WindowSignalCb) {
    let Ok(controller) = chrome.controller().cast::<ICoreWebView2Controller3>() else { return };
    let mut token = 0;
    // SAFETY: live COM controller on the UI thread.
    let watched = unsafe {
        controller.add_RasterizationScaleChanged(
            &RasterizationScaleChangedEventHandler::create(Box::new(move |_, _| {
                tell(WindowEventSignal::ScaleChanged);
                Ok(())
            })),
            &mut token,
        )
    };
    if let Err(e) = watched {
        tracing::warn!("could not follow the size of the pages: {e}");
    }
}

/// The window doesn't get the keys that are pressed in a view: `tell` does.
pub fn watch_keys(view: &WebView, tell: WindowSignalCb) {
    // To try the size of text of Windows (100 to 225) without changing it for every program.
    #[cfg(debug_assertions)]
    if let Some(size) = std::env::var("MB_TEXT_SIZE").ok().and_then(|size| size.parse::<f64>().ok())
        && let Ok(controller) = view.controller().cast::<ICoreWebView2Controller3>()
    {
        // SAFETY: live COM controller and window on the UI thread.
        unsafe {
            let _ = controller.SetShouldDetectMonitorScaleChanges(false);
            let _ = controller.SetRasterizationScale(f64::from(dpi_for(view.hwnd())) / 96.0 * size / 100.0);
        }
    }
    if let Err(e) = install_accelerator_hook(&view.controller(), tell) {
        tracing::warn!("could not watch the keys of a view: {e}");
    }
}

/// See [`TELLS_LINK_CLICKS`].
pub fn decide_navigation(_view: &WebView, _may_load: Rc<dyn Fn(&str) -> bool>, _signal: Rc<dyn Fn(TabSignal)>) {}

/// The click that asks for a new window right now, where the page couldn't tell: in a frame of
/// another site. The middle button is up again by then, so only Ctrl can be seen.
pub fn link_click_now() -> Option<LinkClick> {
    // SAFETY: only reads the state of the keyboard.
    let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(i32::from(key.0)) } < 0;
    down(VK_CONTROL).then(|| LinkClick { shift: down(VK_SHIFT) })
}

impl Engine {
    pub fn new(
        chrome: &WebView,
        _paths: &Paths,
        _downloads: DownloadHooks,
        _rules: NativeFilterFn,
        _beside: Option<&Self>,
    ) -> Self {
        track_focus(chrome);
        Self
    }

    /// Internal pages keep the engine's menu, which follows the language of the system.
    pub fn attach_menu(&self, view: &WebView, _signal: Rc<dyn Fn(TabSignal)>) {
        track_focus(view);
    }

    pub fn attach_tab(&self, view: &WebView, hooks: TabHooks, owner: Owner) {
        if let Some(block_3p) = LAST_BLOCK_3P_COOKIES.with(Cell::take) {
            let level = if block_3p {
                COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BALANCED
            } else {
                COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_NONE
            };
            // SAFETY: valid COM object owned by the live tab web view; older
            // runtimes without `ICoreWebView2Profile3` simply ignore this.
            let _ = view
                .webview()
                .cast::<ICoreWebView2_13>()
                .and_then(|w| unsafe { w.Profile() })
                .and_then(|p| p.cast::<ICoreWebView2Profile3>())
                .and_then(|p3| unsafe { p3.SetPreferredTrackingPreventionLevel(level) });
        }
        track_focus(view);
        super::windows_downloads::begin_near(view, &(owner.house().downloads.folder)());
        if let Err(e) = attach(view, hooks, owner) {
            tracing::warn!("could not install tab hooks: {e}");
        }
    }

    /// Every request asks for the policy in effect; nothing to send.
    pub fn set_privacy_policy(&self, _policy: PrivacyRequestPolicy) {}

    /// The blocker decides per request; nothing to refresh.
    pub fn refresh_filters(&self) {}

    pub fn set_muted(&self, view: &WebView, muted: bool) {
        let result = view.webview().cast::<ICoreWebView2_8>().and_then(|w| unsafe { w.SetIsMuted(muted) });
        if let Err(e) = result {
            tracing::debug!("could not change mute: {e}");
        }
    }

    pub fn clear_data(&self, view: &WebView, kinds: ClearKinds, done: Box<dyn FnOnce(bool) + Send>) {
        let view = view.webview();
        if kinds.permissions || kinds.everything {
            forget_answers(&view.clone(), move |ok| {
                clear_kinds(&view, kinds, Box::new(move |cleared| done(ok && cleared)));
            });
        } else {
            clear_kinds(&view, kinds, done);
        }
    }
}

/// Take back what the person answered to sites that asked for the camera, the location and so on.
/// WebView2 doesn't count it as browsing data: it stays when all of the profile is cleared.
fn forget_answers(view: &ICoreWebView2, then: impl FnOnce(bool) + 'static) {
    let then = Rc::new(Cell::new(Some(then)));
    // Told once for each answer and once more at the end of the list.
    let (left, all) = (Rc::new(Cell::new(1)), Rc::new(Cell::new(true)));
    let one_less = {
        let left = Rc::clone(&left);
        move |ok: bool| {
            all.set(all.get() && ok);
            left.set(left.get() - 1);
            if left.get() == 0
                && let Some(then) = then.take()
            {
                then(all.get());
            }
        }
    };
    // SAFETY: valid COM objects owned by the live chrome web view, on its thread.
    let profile = view
        .cast::<ICoreWebView2_13>()
        .and_then(|w| unsafe { w.Profile() })
        .and_then(|p| p.cast::<ICoreWebView2Profile4>());
    let told = one_less.clone();
    let asked = profile.and_then(|profile| {
        let answers_of = profile.clone();
        let handler = GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(move |result, answers| {
            let mut many = 0;
            if let Some(answers) = &answers {
                // SAFETY: the list lives as long as this call.
                unsafe { answers.Count(&mut many)? };
            }
            left.set(left.get() + many);
            for answer in answers.iter().flat_map(|answers| (0..many).map(|i| unsafe { answers.GetValueAtIndex(i) })) {
                let one_more = told.clone();
                let gone = SetPermissionStateCompletedHandler::create(Box::new(move |result| {
                    one_more(result.is_ok());
                    Ok(())
                }));
                let (mut kind, mut site) = (COREWEBVIEW2_PERMISSION_KIND::default(), PWSTR::null());
                // SAFETY: valid pointers for the two results; `take_pwstr` frees the text.
                let asked = answer.and_then(|answer| unsafe {
                    answer.PermissionKind(&mut kind)?;
                    answer.PermissionOrigin(&mut site)?;
                    let site = HSTRING::from(take_pwstr(site));
                    answers_of.SetPermissionState(kind, &site, COREWEBVIEW2_PERMISSION_STATE_DEFAULT, &gone)
                });
                if asked.is_err() {
                    told(false);
                }
            }
            told(result.is_ok());
            Ok(())
        }));
        unsafe { profile.GetNonDefaultPermissionSettings(&handler) }
    });
    if let Err(e) = asked {
        tracing::warn!("the answers given to sites could not be read: {e}");
        one_less(false);
    }
}

fn clear_kinds(view: &ICoreWebView2, kinds: ClearKinds, done: Box<dyn FnOnce(bool) + Send>) {
    let mask = browsing_data(kinds);
    if mask.0 == 0 {
        done(true);
        return;
    }
    let profile = view
        .cast::<ICoreWebView2_13>()
        .and_then(|w| unsafe { w.Profile() })
        .and_then(|p| p.cast::<ICoreWebView2Profile2>());
    let profile = match profile {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("clearing browsing data is not supported by this WebView2 runtime: {e}");
            done(false);
            return;
        }
    };
    let done = Rc::new(Cell::new(Some(done)));
    let done_cb = Rc::clone(&done);
    let handler = ClearBrowsingDataCompletedHandler::create(Box::new(move |result| {
        if let Some(done) = done_cb.take() {
            done(result.is_ok());
        }
        Ok(())
    }));
    let res = match kinds.since_epoch_secs {
        Some(since) => {
            // Up to the end of this second.
            let now = crate::storage::unix_now().max(since) + 1;
            // SAFETY: valid COM objects owned by the live chrome web view.
            unsafe { profile.ClearBrowsingDataInTimeRange(mask, since as f64, now as f64, &handler) }
        }
        None => {
            // SAFETY: valid COM objects owned by the live chrome web view.
            unsafe { profile.ClearBrowsingData(mask, &handler) }
        }
    };
    if let Err(e) = res {
        tracing::warn!("clearing browsing data failed: {e}");
        if let Some(done) = done.take() {
            done(false);
        }
    }
}

/// The names that WebView2 has for the kinds of data to clear.
fn browsing_data(kinds: ClearKinds) -> COREWEBVIEW2_BROWSING_DATA_KINDS {
    let names: [(bool, &[COREWEBVIEW2_BROWSING_DATA_KINDS]); 6] = [
        (
            kinds.cache,
            &[
                COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE,
                COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE,
                COREWEBVIEW2_BROWSING_DATA_KINDS_SERVICE_WORKERS,
            ],
        ),
        (
            kinds.cookies,
            &[
                COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES,
                COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_DOM_STORAGE,
                COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_SITE,
            ],
        ),
        (kinds.history, &[COREWEBVIEW2_BROWSING_DATA_KINDS_BROWSING_HISTORY]),
        (kinds.downloads, &[COREWEBVIEW2_BROWSING_DATA_KINDS_DOWNLOAD_HISTORY]),
        (kinds.forms, &[COREWEBVIEW2_BROWSING_DATA_KINDS_GENERAL_AUTOFILL]),
        (kinds.everything, &[COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE]),
    ];
    let wanted = names.iter().filter(|(wanted, _)| *wanted).flat_map(|(_, names)| *names);
    COREWEBVIEW2_BROWSING_DATA_KINDS(wanted.fold(0, |mask, name| mask | name.0))
}

/// Where WebView2 keeps the text of forms, in its folder.
pub const TYPED_TEXT_FILE: Option<&str> = Some("EBWebView/Default/Web Data");

/// Whether the engine keeps what is typed in the forms of websites, for the pages that are open too.
pub fn remember_forms(view: &WebView, on: bool) {
    // SAFETY: valid COM objects owned by the live web view.
    let result = view
        .webview()
        .cast::<ICoreWebView2_13>()
        .and_then(|w| unsafe { w.Profile() })
        .and_then(|p| p.cast::<ICoreWebView2Profile6>())
        .and_then(|p| unsafe { p.SetIsGeneralAutofillEnabled(on) });
    if let Err(e) = result {
        tracing::debug!("could not tell the engine about the text of forms: {e}");
    }
}

fn install_accelerator_hook(
    controller: &ICoreWebView2Controller,
    window_signal: WindowSignalCb,
) -> windows::core::Result<()> {
    let mut token = 0i64;
    // SAFETY: `controller` is a live COM object owned by the web view on the UI thread.
    unsafe {
        controller.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                args.KeyEventKind(&mut kind)?;
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN {
                    return Ok(());
                }
                let mut vk = 0u32;
                args.VirtualKey(&mut vk)?;
                if vk == u32::from(VK_BROWSER_BACK.0) {
                    emit_nav(&window_signal, false);
                    let _ = args.SetHandled(true);
                    return Ok(());
                }
                if vk == u32::from(VK_BROWSER_FORWARD.0) {
                    emit_nav(&window_signal, true);
                    let _ = args.SetHandled(true);
                    return Ok(());
                }
                if let Some(pressed) = keys_pressed(vk) {
                    window_signal(WindowEventSignal::Keys(pressed));
                    let _ = args.SetHandled(true);
                }
                Ok(())
            })),
            &mut token,
        )
    }
}

unsafe fn extract_cookie_header(list: &ICoreWebView2CookieList, from_same_site: bool) -> Option<String> {
    let mut count = 0u32;
    // SAFETY: `list` is a live WebView2 cookie list provided in the completion callback.
    unsafe { list.Count(&mut count) }.ok()?;
    if count == 0 {
        return None;
    }
    let mut parts = Vec::with_capacity(count as usize);
    for i in 0..count {
        // SAFETY: `i < count` within the live cookie list.
        let Ok(cookie) = (unsafe { list.GetValueAtIndex(i) }) else { continue };
        let mut kind = COREWEBVIEW2_COOKIE_SAME_SITE_KIND::default();
        // SAFETY: valid COM cookie object on UI thread.
        let known = unsafe { cookie.SameSite(&mut kind) }.is_ok();
        if !from_same_site && (!known || kind == COREWEBVIEW2_COOKIE_SAME_SITE_KIND_STRICT) {
            continue;
        }
        let mut raw_name = PWSTR::null();
        let mut raw_val = PWSTR::null();
        // SAFETY: valid COM cookie object on UI thread.
        if unsafe { cookie.Name(&mut raw_name).is_ok() && cookie.Value(&mut raw_val).is_ok() } {
            let name = take_pwstr(raw_name);
            let val = take_pwstr(raw_val);
            if !name.is_empty() {
                parts.push(format!("{name}={val}"));
            }
        }
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// Reloading or going back while a page loads ends the old load as "canceled", "aborted" or, now
/// and then, "unknown", depending on how far it got.
fn load_end(status: COREWEBVIEW2_WEB_ERROR_STATUS) -> LoadEnd {
    match status {
        COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED => LoadEnd::Cancelled,
        COREWEBVIEW2_WEB_ERROR_STATUS_VALID_AUTHENTICATION_CREDENTIALS_REQUIRED
        | COREWEBVIEW2_WEB_ERROR_STATUS_VALID_PROXY_AUTHENTICATION_REQUIRED => LoadEnd::SignIn,
        COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED
        | COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN
        | COREWEBVIEW2_WEB_ERROR_STATUS_UNEXPECTED_ERROR => LoadEnd::Aborted,
        _ => LoadEnd::Failed,
    }
}

/// WebView2 gives a page that SmartScreen blocked the same status as a refused connection. The engine
/// shows a page for both, and that page tells them apart ([`IS_NETWORK_ERROR`]). Blocked ports and
/// answers of a server are no warnings.
fn may_be_a_warning(status: COREWEBVIEW2_WEB_ERROR_STATUS, http: i32, uri: &str) -> bool {
    status == COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN && http == 0 && !crate::navigation::is_blocked_port(uri)
}

/// Whether the engine's page is about a connection that failed: Chromium draws all of those from one
/// template, and its warnings from others.
const IS_NETWORK_ERROR: PCWSTR = w!("!!document.getElementById('main-frame-error')");

/// `redirects`: how often the load was redirected before it failed. `http`: the status that the
/// server answered with, or 0. WebView2 159 says "unknown" when a server refuses the connection,
/// has no TLS, or answers with an error and an empty page: only `http` tells the last one apart.
fn web_error_code(status: COREWEBVIEW2_WEB_ERROR_STATUS, redirects: u32, http: i32) -> String {
    let code = match status {
        COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED => "ERR_NAME_NOT_RESOLVED",
        COREWEBVIEW2_WEB_ERROR_STATUS_DISCONNECTED => "ERR_INTERNET_DISCONNECTED",
        COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT => "ERR_CONNECTION_TIMED_OUT",
        COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT => "ERR_CONNECTION_REFUSED",
        COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED => "ERR_CONNECTION_ABORTED",
        COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET => "ERR_CONNECTION_RESET",
        COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE => "ERR_ADDRESS_UNREACHABLE",
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_COMMON_NAME_IS_INCORRECT => "ERR_CERT_COMMON_NAME_INVALID",
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED => "ERR_CERT_DATE_INVALID",
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_REVOKED => "ERR_CERT_REVOKED",
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID
        | COREWEBVIEW2_WEB_ERROR_STATUS_CLIENT_CERTIFICATE_CONTAINS_ERRORS => "ERR_CERT_AUTHORITY_INVALID",
        // Chromium gives up after 20. With fewer, the last one led to an address that sites may not
        // open (`file:`, `data:`): the engine has one word for both.
        COREWEBVIEW2_WEB_ERROR_STATUS_REDIRECT_FAILED if redirects < 10 => "ERR_UNSAFE_REDIRECT",
        COREWEBVIEW2_WEB_ERROR_STATUS_REDIRECT_FAILED => "ERR_TOO_MANY_REDIRECTS",
        COREWEBVIEW2_WEB_ERROR_STATUS_ERROR_HTTP_INVALID_SERVER_RESPONSE => "ERR_INVALID_RESPONSE",
        _ if http >= 400 => return format!("HTTP ERROR {http}"),
        _ => "ERR_FAILED",
    };
    code.to_string()
}

fn is_download_response(content_disposition: Option<&str>, content_type: Option<&str>) -> bool {
    if content_disposition.is_some_and(|d| d.to_ascii_lowercase().contains("attachment")) {
        return true;
    }
    let Some(raw) = content_type else { return false };
    let mime = raw.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    if mime.is_empty() {
        return false;
    }
    if mime.starts_with("image/")
        || mime.starts_with("audio/")
        || mime.starts_with("video/")
        || mime.starts_with("multipart/")
    {
        return false;
    }
    !matches!(
        mime.as_str(),
        "text/html"
            | "text/plain"
            | "text/xml"
            | "text/css"
            | "text/javascript"
            | "application/xhtml+xml"
            | "application/xml"
            | "application/json"
            | "application/pdf"
            | "application/javascript"
            | "application/ecmascript"
            | "application/rss+xml"
            | "application/atom+xml"
            | "application/svg+xml"
    )
}

unsafe fn get_response_header(headers: &ICoreWebView2HttpResponseHeaders, name: &str) -> Option<String> {
    let key = HSTRING::from(name);
    let mut exists = BOOL::default();
    // SAFETY: valid live COM headers object on UI thread.
    if unsafe { headers.Contains(&key, &mut exists) }.is_err() || !exists.as_bool() {
        return None;
    }
    let mut raw = PWSTR::null();
    // SAFETY: key exists on live headers object.
    unsafe { headers.GetHeader(&key, &mut raw) }.ok()?;
    let val = take_pwstr(raw);
    (!val.is_empty()).then_some(val)
}

/// Answer a request that the blocker stops without asking the network, and count it.
fn refuse_request(
    env: &ICoreWebView2Environment,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    signal: &Rc<dyn Fn(TabSignal)>,
    url: &str,
    kind: ResourceType,
) -> windows::core::Result<()> {
    refuse(env, args)?;
    signal(blocked(url, kind));
    Ok(())
}

fn refuse(
    env: &ICoreWebView2Environment,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
) -> windows::core::Result<()> {
    // SAFETY: live COM objects on the UI thread.
    unsafe {
        let response = env.CreateWebResourceResponse(None, 403, &HSTRING::from("Blocked"), &HSTRING::new())?;
        args.SetResponse(&response)
    }
}

fn blocked(url: &str, kind: ResourceType) -> TabSignal {
    TabSignal::Blocked {
        domain: crate::navigation::host_of(url),
        is_tracker: classify_blocked_as_tracker(url, kind),
        shown: matches!(kind, ResourceType::Image | ResourceType::Subdocument).then(|| url.to_string()),
    }
}

thread_local! {
    /// The windows that websites ask for, until [`gesture_for`] is asked about them.
    static WINDOWS_ASKED: RefCell<Vec<(String, Gesture)>> = RefCell::default();
}

/// Whether the person asked for the window with this address. The blocker of pop-ups of Chromium is
/// off in WebView2, which leaves it to the program: a page could open tabs without end. `wry` doesn't
/// tell, but it answers the engine in a later turn of the event loop, when this is known.
pub fn gesture_for(url: &str) -> Gesture {
    let told = WINDOWS_ASKED.with_borrow_mut(|all| Some(all.remove(all.iter().position(|(one, _)| one == url)?)));
    told.map_or(Gesture::Seen, |(_, gesture)| gesture)
}

/// Whether the page of the tab asks for a window, and not one of its frames.
fn is_from_main_frame(args: &ICoreWebView2NewWindowRequestedEventArgs) -> windows::core::Result<bool> {
    let mut kind = COREWEBVIEW2_FRAME_KIND::default();
    // SAFETY: live COM objects of the event, on the UI thread.
    unsafe {
        let args: ICoreWebView2NewWindowRequestedEventArgs3 = args.cast()?;
        args.OriginalSourceFrameInfo()?.cast::<ICoreWebView2FrameInfo2>()?.FrameKind(&mut kind)?;
    }
    Ok(kind == COREWEBVIEW2_FRAME_KIND_MAIN_FRAME)
}

/// The page that a request belongs to: the address that the tab loads or shows.
pub(super) fn page_of(view: &ICoreWebView2, loading: &RefCell<String>) -> String {
    let is_web = |url: &String| url.starts_with("http://") || url.starts_with("https://");
    let tracked = Some(loading.borrow().clone()).filter(is_web);
    tracked.or_else(|| source_of(view).filter(is_web)).unwrap_or_default()
}

fn source_of(view: &ICoreWebView2) -> Option<String> {
    let mut raw = PWSTR::null();
    // SAFETY: live COM object on the UI thread; the engine gives the string away.
    unsafe { view.Source(&mut raw) }.ok()?;
    Some(take_pwstr(raw))
}

fn attach(
    view: &WebView,
    hooks: TabHooks,
    owner: Owner,
) -> windows::core::Result<()> {
    let webview = view.webview();
    let env = view.environment();
    let mut token = Default::default();
    let initial_url = view.url().ok().filter(|u| u.starts_with("http://") || u.starts_with("https://")).unwrap_or_default();
    let current_doc_url: Rc<RefCell<String>> = Rc::new(RefCell::new(initial_url));

    // SAFETY: all calls below are on live COM objects owned by this web view,
    // made on the UI thread that created it.
    unsafe {
        // Our own error page takes the place of the engine's. The warning of SmartScreen is one of
        // the engine's too, and an empty page without them.
        if let Ok(settings) = webview.Settings() {
            let _ = settings.SetIsBuiltInErrorPageEnabled(hooks.security_warnings);
        }
        // Content blocker: every subresource, including frames and workers.
        let filter = HSTRING::from("*");
        match webview.cast::<ICoreWebView2_22>() {
            Ok(w22) => w22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                &filter,
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
            )?,
            Err(_) => webview.AddWebResourceRequestedFilter(&filter, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?,
        }
        let block = Rc::clone(&hooks.block);
        let when_rules_ready = Rc::clone(&hooks.when_rules_ready);
        let signal = Rc::clone(&hooks.signal);
        let privacy_policy = Rc::clone(&hooks.privacy_policy);
        let doc_url_req = Rc::clone(&current_doc_url);
        // Recent document request URLs (including redirect hops) so WebResourceResponseReceived
        // can recognize download responses before NavigationCompleted(CONNECTION_ABORTED).
        let recent_doc_urls: Rc<RefCell<Vec<(String, Instant)>>> = Rc::default();
        // Recent HTTP(S) downloads started/detected on this tab so NavigationCompleted
        // suppresses spurious abort errors triggered by download handoff.
        let recent_downloads: Rc<RefCell<Vec<(String, Instant)>>> = Rc::default();
        let recent_doc_urls_req = Rc::clone(&recent_doc_urls);
        // The page of a frame is a "document" for the handler below, as the page of the tab is. Only
        // this event tells them apart, and it comes first. A frame that is cancelled here asks its
        // server all the same, and gets its answer below; so does one that comes while the rules are
        // being read (`false`), because only there it can wait for them. Not for long: the person may
        // open the same address as a page later.
        let frames: Rc<RefCell<VecDeque<(String, bool, Instant)>>> = Rc::default();
        {
            let (block, signal) = (Rc::clone(&block), Rc::clone(&signal));
            let (doc_url, frames) = (Rc::clone(&current_doc_url), Rc::clone(&frames));
            webview.add_FrameNavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |sender, args| {
                    let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
                    let mut uri = PWSTR::null();
                    args.Uri(&mut uri)?;
                    let uri = take_pwstr(uri);
                    if !(uri.starts_with("http://") || uri.starts_with("https://")) || crate::protocol::is_internal(&uri) {
                        return Ok(());
                    }
                    let stop = block(&uri, &page_of(&sender, &doc_url), ResourceType::Subdocument);
                    if stop == Some(true) {
                        args.SetCancel(true)?;
                        signal(blocked(&uri, ResourceType::Subdocument));
                    }
                    if stop != Some(false) {
                        let mut frames = frames.borrow_mut();
                        frames.truncate(31);
                        frames.push_front((uri, stop.is_some(), Instant::now()));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        webview.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
                let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
                let req = args.Request()?;
                let mut uri = PWSTR::null();
                req.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                if !(uri.starts_with("http://") || uri.starts_with("https://") || uri.starts_with("ws"))
                    || crate::protocol::is_internal(&uri)
                {
                    return Ok(());
                }

                let policy = (privacy_policy)();

                // Apply privacy headers to all HTTP(S) requests, including
                // top-level Document navigations.
                if (uri.starts_with("http://") || uri.starts_with("https://"))
                    && let Ok(headers) = req.Headers()
                {
                    if policy.gpc {
                        let _ = headers.SetHeader(&HSTRING::from("Sec-GPC"), &HSTRING::from("1"));
                    }
                    if policy.dnt {
                        let _ = headers.SetHeader(&HSTRING::from("DNT"), &HSTRING::from("1"));
                    }
                    if policy.strict_referrer {
                        let ref_name = HSTRING::from("Referer");
                        let mut has_ref = BOOL::default();
                        if headers.Contains(&ref_name, &mut has_ref).is_ok() && has_ref.as_bool() {
                            let mut raw_ref = PWSTR::null();
                            if headers.GetHeader(&ref_name, &mut raw_ref).is_ok() {
                                let referer = take_pwstr(raw_ref);
                                match crate::privacy::referrer_for_navigation(&referer, &uri, true) {
                                    Some(trimmed) if trimmed != referer => {
                                        let _ = headers.SetHeader(&ref_name, &HSTRING::from(trimmed));
                                    }
                                    Some(_) => {}
                                    None => {
                                        let _ = headers.RemoveHeader(&ref_name);
                                    }
                                }
                            }
                        }
                    }
                }

                let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                args.ResourceContext(&mut context)?;
                let mut kind = resource_type(context);
                if kind == ResourceType::Document {
                    let mut frames = frames.borrow_mut();
                    frames.retain(|(_, _, since)| since.elapsed() < Duration::from_secs(10));
                    let at = frames.iter().position(|(frame, _, _)| crate::navigation::is_same_page(frame, &uri));
                    match at.and_then(|at| frames.remove(at)) {
                        Some((_, true, _)) => return refuse(&env, &args),
                        Some((_, false, _)) => kind = ResourceType::Subdocument,
                        None => {}
                    }
                }
                if kind == ResourceType::Document {
                    let now = Instant::now();
                    let mut docs = recent_doc_urls_req.borrow_mut();
                    docs.retain(|(_, at)| now.saturating_duration_since(*at) <= Duration::from_secs(10));
                    docs.push((uri, now));
                    if docs.len() > 16 {
                        let extra = docs.len() - 16;
                        docs.drain(0..extra);
                    }
                    return Ok(());
                }

                if policy.block_beacon_ping && kind == ResourceType::Ping {
                    let response =
                        env.CreateWebResourceResponse(None, 204, &HSTRING::from("No Content"), &HSTRING::new())?;
                    args.SetResponse(&response)?;
                    signal(TabSignal::Blocked {
                        domain: crate::navigation::host_of(&uri),
                        is_tracker: true,
                        shown: None,
                    });
                    return Ok(());
                }

                let page = page_of(&sender, &doc_url_req);
                match block(&uri, &page, kind) {
                    Some(true) => refuse_request(&env, &args, &signal, &uri, kind)?,
                    Some(false) => {}
                    None => {
                        // The rules are being read: the request waits for them, the interface doesn't.
                        let deferral = args.GetDeferral()?;
                        let (env, signal, block) = (env.clone(), Rc::clone(&signal), Rc::clone(&block));
                        (when_rules_ready)(Box::new(move || {
                            if block(&uri, &page, kind) == Some(true)
                                && let Err(e) = refuse_request(&env, &args, &signal, &uri, kind)
                            {
                                tracing::debug!("a request could not be blocked: {e}");
                            }
                            let _ = deferral.Complete();
                        }));
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;

        {
            let (opens_windows, doc_url) = (Rc::clone(&hooks.opens_windows), Rc::clone(&current_doc_url));
            webview.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |sender, args| {
                    let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
                    let (mut by_person, mut uri) = (BOOL::default(), PWSTR::null());
                    args.IsUserInitiated(&mut by_person)?;
                    args.Uri(&mut uri)?;
                    let uri = take_pwstr(uri);
                    if !opens_windows(&page_of(&sender, &doc_url)) {
                        let gesture = match by_person.as_bool() {
                            false => Gesture::None,
                            // Also when nobody can say: a script of ours may be behind it.
                            true if is_from_main_frame(&args).unwrap_or(true) => Gesture::InPage,
                            true => Gesture::Seen,
                        };
                        WINDOWS_ASKED.with_borrow_mut(|all| all.push((uri, gesture)));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }

        super::windows_questions::attach(&webview, &hooks, &current_doc_url)?;

        // Detect binary / attachment document responses BEFORE NavigationCompleted
        // fires CONNECTION_ABORTED during WebView2's navigation-to-download conversion.
        if let Ok(w2) = webview.cast::<ICoreWebView2_2>() {
            let recent_doc_urls_resp = Rc::clone(&recent_doc_urls);
            let recent_downloads_resp = Rc::clone(&recent_downloads);
            if let Err(e) = w2.add_WebResourceResponseReceived(
                &WebResourceResponseReceivedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let Ok(req) = args.Request() else { return Ok(()) };
                    let Ok(resp) = args.Response() else { return Ok(()) };
                    let mut status_code = 0i32;
                    if resp.StatusCode(&mut status_code).is_err() || !(200..=299).contains(&status_code) {
                        return Ok(());
                    }
                    let mut raw_uri = PWSTR::null();
                    if req.Uri(&mut raw_uri).is_err() {
                        return Ok(());
                    }
                    let req_uri = take_pwstr(raw_uri);
                    let now = Instant::now();
                    let is_doc = {
                        let mut docs = recent_doc_urls_resp.borrow_mut();
                        docs.retain(|(_, at)| now.saturating_duration_since(*at) <= Duration::from_secs(10));
                        docs.iter().any(|(u, _)| u == &req_uri || same_host_and_path(u, &req_uri))
                    };
                    if !is_doc {
                        return Ok(());
                    }
                    let Ok(headers) = resp.Headers() else { return Ok(()) };
                    let disp = get_response_header(&headers, "Content-Disposition");
                    let ctype = get_response_header(&headers, "Content-Type");
                    if is_download_response(disp.as_deref(), ctype.as_deref()) {
                        tracing::debug!(
                            "download response detected pre-abort: uri={} disp={disp:?} ctype={ctype:?}",
                            crate::navigation::redact_url_for_log(&req_uri)
                        );
                        let mut recent = recent_downloads_resp.borrow_mut();
                        recent.retain(|(_, at)| now.saturating_duration_since(*at) <= Duration::from_secs(5));
                        recent.push((req_uri, now));
                        if recent.len() > 16 {
                            let extra = recent.len() - 16;
                            recent.drain(0..extra);
                        }
                    }
                    Ok(())
                })),
                &mut token,
            ) {
                tracing::warn!("add_WebResourceResponseReceived failed: {e}");
            }
        }

        // Track the starting navigation URI by id so failures report the exact
        // failing address even before `Source()` updates.
        let loads = Rc::new(RefCell::new(LoadTracker::new(hooks.loads.clone())));
        {
            let loads = Rc::clone(&loads);
            let doc_url_nav = Rc::clone(&current_doc_url);
            let signal = Rc::clone(&hooks.signal);
            webview.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut nav_id = 0u64;
                    let mut uri = PWSTR::null();
                    if args.NavigationId(&mut nav_id).is_ok() && args.Uri(&mut uri).is_ok() {
                        let uri = take_pwstr(uri);
                        if loads.borrow().is_own_retry(nav_id, &uri) {
                            tracing::debug!("load {nav_id} refused: the engine tries again by itself");
                            return args.SetCancel(true);
                        }
                        let is_web = uri.starts_with("http://") || uri.starts_with("https://");
                        if is_web {
                            *doc_url_nav.borrow_mut() = uri.clone();
                        }
                        let started = loads.borrow_mut().started(nav_id, &uri);
                        let mut refused = BOOL::default();
                        let _ = args.Cancel(&mut refused);
                        tracing::debug!("load {nav_id} started, new: {}", started.is_some());
                        if let Some(load) = started.filter(|_| is_web && !refused.as_bool()) {
                            signal(TabSignal::LoadStarted(load));
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        {
            let loads = Rc::clone(&loads);
            let signal = Rc::clone(&hooks.signal);
            webview.add_ContentLoading(
                &ContentLoadingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let (mut nav_id, mut is_error) = (0u64, BOOL::default());
                    args.NavigationId(&mut nav_id)?;
                    args.IsErrorPage(&mut is_error)?;
                    if is_error.as_bool() {
                        loads.borrow_mut().error_page(nav_id);
                        signal(TabSignal::EngineErrorPage);
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        {
            let signal = Rc::clone(&hooks.signal);
            let recent_downloads_nav = Rc::clone(&recent_downloads);
            let doc_url_done = Rc::clone(&current_doc_url);
            let security_warnings = hooks.security_warnings;
            webview.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
                    let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
                    let mut is_success = BOOL::default();
                    args.IsSuccess(&mut is_success)?;
                    let mut nav_id = 0u64;
                    let _ = args.NavigationId(&mut nav_id);
                    let next = loads.borrow().next_after(nav_id);
                    if let Some(load) = next {
                        signal(TabSignal::LoadStarted(load));
                    }
                    if is_success.as_bool() {
                        loads.borrow_mut().finished(nav_id, LoadEnd::Done);
                        let mut raw = PWSTR::null();
                        if sender.Source(&mut raw).is_ok() {
                            let src = take_pwstr(raw);
                            if src.starts_with("http://") || src.starts_with("https://") {
                                *doc_url_done.borrow_mut() = src;
                            }
                        }
                        return Ok(());
                    }
                    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                    args.WebErrorStatus(&mut status)?;
                    let mut http = 0;
                    if let Ok(args) = args.cast::<ICoreWebView2NavigationCompletedEventArgs2>() {
                        let _ = args.HttpStatusCode(&mut http);
                    }
                    tracing::debug!("load {nav_id} ended: WebErrorStatus {}, http {http}", status.0);
                    let redirects = loads.borrow().redirects(nav_id);
                    let Some((uri, load)) = loads.borrow_mut().finished(nav_id, load_end(status)) else {
                        return Ok(());
                    };
                    if !(uri.starts_with("http://") || uri.starts_with("https://")) {
                        if redirects == 0 && crate::files::local_path(&uri).is_some() {
                            signal(TabSignal::NotShown { url: uri, declared: String::new() });
                        }
                        return Ok(());
                    }
                    {
                        let now = Instant::now();
                        let mut recent = recent_downloads_nav.borrow_mut();
                        recent.retain(|(_, at)| now.saturating_duration_since(*at) <= Duration::from_secs(5));
                        if should_suppress_webview_download_abort(&recent, &uri, status, now) {
                            return Ok(());
                        }
                    }
                    let ask = security_warnings && may_be_a_warning(status, http, &uri);
                    let failed =
                        TabSignal::NavigationFailed { url: uri, code: web_error_code(status, redirects, http), load };
                    if !ask {
                        signal(failed);
                        return Ok(());
                    }
                    let (signal, loads) = (Rc::clone(&signal), Rc::clone(&loads));
                    sender.ExecuteScript(
                        IS_NETWORK_ERROR,
                        &ExecuteScriptCompletedHandler::create(Box::new(move |_, answer| {
                            if answer == "true" {
                                signal(failed);
                            } else {
                                // Also without an answer: a warning must never be covered.
                                tracing::debug!("load {nav_id} keeps the warning of the engine");
                                loads.borrow_mut().warning_stays();
                            }
                            Ok(())
                        })),
                    )
                })),
                &mut token,
            )?;
        }

        // Downloads: the engine's answer is held until it is known who writes the file. None of them
        // shows the engine's own window.
        if let Ok(w4) = webview.cast::<ICoreWebView2_4>() {
            let signal = Rc::clone(&hooks.signal);
            let doc_url_dl = Rc::clone(&current_doc_url);
            let recent_downloads_dl = Rc::clone(&recent_downloads);
            let checked = hooks.security_warnings;
            let wv_dl = webview.clone();
            if let Err(e) = w4.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(move |_sender, args| {
                    let Some(args) = args else { return Ok(()) };
                    let Ok(op) = args.DownloadOperation() else { return Ok(()) };
                    let _ = args.SetHandled(true);
                    let arrival = super::windows_downloads::arrival(&args, &op, &wv_dl);
                    if arrival == Arrival::Known {
                        return Ok(());
                    }
                    if let Ok(w9) = wv_dl.cast::<ICoreWebView2_9>() {
                        let _ = w9.CloseDefaultDownloadDialog();
                    }

                    let mut raw_uri = PWSTR::null();
                    let uri = if op.Uri(&mut raw_uri).is_ok() { take_pwstr(raw_uri) } else { String::new() };
                    let from_site = uri.starts_with("http://") || uri.starts_with("https://");
                    if crate::files::local_path(&uri).is_some() {
                        // It is here already: no copy of it.
                        args.SetCancel(true)?;
                        // Without this its own copy stays in the folder of the downloads.
                        let _ = op.Cancel();
                        signal(TabSignal::NotShown { url: uri, declared: String::new() });
                        return Ok(());
                    }

                    let (mut lost, mut attached) = (false, false);
                    let mut suggested_name = {
                        let mut raw_disp = PWSTR::null();
                        if op.ContentDisposition(&mut raw_disp).is_ok() {
                            let disp = take_pwstr(raw_disp);
                            attached = is_download_response(Some(&disp), None);
                            // The engine read the bytes itself: its own name, below, has every letter.
                            lost = crate::downloads::lost_letters(&disp);
                            if lost {
                                String::new()
                            } else {
                                crate::downloads::file_name_from_disposition(&disp)
                            }
                        } else {
                            String::new()
                        }
                    };
                    if suggested_name.is_empty() && !lost && from_site {
                        let from_url = crate::downloads::file_name_from_url(&uri);
                        if !from_url.is_empty() && from_url != "download" {
                            suggested_name = from_url;
                        }
                    }
                    if suggested_name.is_empty() {
                        let mut raw_path = PWSTR::null();
                        let suggested_path = if args.ResultFilePath(&mut raw_path).is_ok() {
                            take_pwstr(raw_path)
                        } else {
                            String::new()
                        };
                        suggested_name = Path::new(&suggested_path)
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .filter(|s| !s.trim().is_empty())
                            .map(|raw| decode_and_sanitize_download_name(&raw))
                            .unwrap_or_default();
                    }
                    if suggested_name.is_empty() {
                        suggested_name = crate::downloads::file_name_from_url(&uri);
                    }
                    tracing::debug!(
                        "DownloadStarting: uri={} suggested={suggested_name}",
                        crate::navigation::redact_url_for_log(&uri)
                    );

                    let mut total_raw = 0i64;
                    let total_bytes = (op.TotalBytesToReceive(&mut total_raw).is_ok() && total_raw > 0)
                        .then_some(total_raw as u64);
                    let mut raw_type = PWSTR::null();
                    let content_type = op.MimeType(&mut raw_type).map(|()| take_pwstr(raw_type)).unwrap_or_default();
                    // The tab was on its way there: no frame, and no link that only saves.
                    if !attached && *doc_url_dl.borrow() == uri {
                        signal(TabSignal::NotShown { url: uri.clone(), declared: content_type.clone() });
                    }

                    // It stays with the window that it starts in.
                    let house = owner.house();
                    let held = (arrival == Arrival::New)
                        .then(|| super::windows_downloads::hold(&args, &op, &wv_dl, &house.downloads, checked));
                    let offer = held
                        .and_then(|held| held.inspect_err(|e| tracing::warn!("a download could not wait: {e}")).ok());
                    if offer.is_none() {
                        // Ours asks for the file again, and says why when there is none.
                        args.SetCancel(true)?;
                    }
                    let mut request = PendingDownload {
                        suggested_name,
                        total_bytes,
                        not_a_page: !crate::downloader::is_page_type(&content_type),
                        checked,
                        offer,
                        ..Default::default()
                    };
                    if !from_site {
                        // Only the engine has them. A `data:` address is the whole file.
                        request.url = match uri.split_once(',') {
                            Some((head, _)) if uri.starts_with("data:") => head.chars().take(100).collect(),
                            _ => uri,
                        };
                        signal(TabSignal::DownloadRequested(request));
                        return Ok(());
                    }
                    request.referer = Some(doc_url_dl.borrow().clone()).filter(|page| !page.is_empty());
                    request.user_agent = wv_dl
                        .Settings()
                        .ok()
                        .and_then(|s| s.cast::<ICoreWebView2Settings2>().ok())
                        .and_then(|s2| {
                            let mut raw = PWSTR::null();
                            s2.UserAgent(&mut raw).ok().map(|()| take_pwstr(raw))
                        })
                        .filter(|s| !s.is_empty());

                    // The page that was asked for became a file: its load ends with an error, which
                    // is none.
                    {
                        let now = Instant::now();
                        let mut recent = recent_downloads_dl.borrow_mut();
                        recent.retain(|(_, at)| now.saturating_duration_since(*at) <= Duration::from_secs(5));
                        recent.push((uri.clone(), now));
                        if recent.len() > 16 {
                            let extra = recent.len() - 16;
                            recent.drain(0..extra);
                        }
                    }

                    let address = HSTRING::from(&uri);
                    // What a site asked to keep from the links of others (`SameSite=Strict`).
                    let from_same_site = {
                        let page = doc_url_dl.borrow();
                        page.is_empty() || crate::adblock::same_site(&page, &uri)
                    };
                    request.url = uri;
                    let request = Rc::new(Cell::new(Some(request)));
                    if let Ok(w2) = wv_dl.cast::<ICoreWebView2_2>()
                        && let Ok(cookies) = w2.CookieManager()
                    {
                        let (signal, request) = (Rc::clone(&signal), Rc::clone(&request));
                        let handler = GetCookiesCompletedHandler::create(Box::new(move |_, list| {
                            if let Some(mut request) = request.take() {
                                request.cookies = list.and_then(|list| extract_cookie_header(&list, from_same_site));
                                signal(TabSignal::DownloadRequested(request));
                            }
                            Ok(())
                        }));
                        if cookies.GetCookies(&address, &handler).is_ok() {
                            return Ok(());
                        }
                    }
                    if let Some(request) = request.take() {
                        signal(TabSignal::DownloadRequested(request));
                    }
                    Ok(())
                })),
                &mut token,
            ) {
                tracing::warn!("add_DownloadStarting failed: {e}");
            }
        }

        // A video in full screen: the engine only says so.
        let signal = Rc::clone(&hooks.signal);
        webview.add_ContainsFullScreenElementChanged(
            &ContainsFullScreenElementChangedEventHandler::create(Box::new(move |sender, _| {
                let Some(sender) = sender else { return Ok(()) };
                let mut on = BOOL::default();
                sender.ContainsFullScreenElement(&mut on)?;
                signal(TabSignal::FullScreen(on.as_bool()));
                Ok(())
            })),
            &mut token,
        )?;

        // Audio.
        if let Ok(w8) = webview.cast::<ICoreWebView2_8>() {
            let signal = Rc::clone(&hooks.signal);
            w8.add_IsDocumentPlayingAudioChanged(
                &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |sender, _| {
                    let Some(sender) = sender.and_then(|s| s.cast::<ICoreWebView2_8>().ok()) else { return Ok(()) };
                    let mut playing = BOOL::default();
                    sender.IsDocumentPlayingAudio(&mut playing)?;
                    signal(TabSignal::PlayingAudio(playing.as_bool()));
                    Ok(())
                })),
                &mut token,
            )?;
        }

        // Ctrl+Scroll zoom is native; report the new factor.
        let signal = Rc::clone(&hooks.signal);
        view.controller().add_ZoomFactorChanged(
            &ZoomFactorChangedEventHandler::create(Box::new(move |sender, _| {
                let Some(sender) = sender else { return Ok(()) };
                let mut factor = 1.0;
                sender.ZoomFactor(&mut factor)?;
                signal(TabSignal::ZoomChanged(factor));
                Ok(())
            })),
            &mut token,
        )?;

        attach_page_menu(view, Rc::clone(&hooks.signal));

        // window.close() from the page.
        let signal = Rc::clone(&hooks.signal);
        webview.add_WindowCloseRequested(
            &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                signal(TabSignal::CloseRequested);
                Ok(())
            })),
            &mut token,
        )?;
    }

    Ok(())
}

fn decode_and_sanitize_download_name(raw: &str) -> String {
    let decoded = percent_encoding::percent_decode_str(raw).decode_utf8();
    crate::downloads::sanitize_file_name(decoded.as_deref().unwrap_or(raw))
}

fn same_host_and_path(a: &str, b: &str) -> bool {
    let (Ok(ua), Ok(ub)) = (url::Url::parse(a), url::Url::parse(b)) else {
        return false;
    };
    ua.host_str().is_some()
        && ua.host_str().zip(ub.host_str()).is_some_and(|(ha, hb)| ha.eq_ignore_ascii_case(hb))
        && ua.path() == ub.path()
}

fn should_suppress_webview_download_abort(
    recent: &[(String, Instant)],
    uri: &str,
    status: COREWEBVIEW2_WEB_ERROR_STATUS,
    now: Instant,
) -> bool {
    if !matches!(
        status,
        COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED
            | COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED
            | COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN
    ) {
        return false;
    }
    recent.iter().any(|(dl_uri, started_at)| {
        let age = now.saturating_duration_since(*started_at);
        if age > Duration::from_secs(4) {
            return false;
        }
        dl_uri == uri || same_host_and_path(dl_uri, uri) || age <= Duration::from_millis(2500)
    })
}

fn classify_blocked_as_tracker(uri: &str, kind: ResourceType) -> bool {
    if matches!(kind, ResourceType::Ping) {
        return true;
    }
    let lower = uri.to_ascii_lowercase();
    [
        "analytics",
        "track",
        "telemetry",
        "beacon",
        "pixel",
        "metric",
        "collect",
        "tagmanager",
        "hotjar",
        "segment",
        "mixpanel",
        "amplitude",
        "clarity.ms",
        "fullstory",
        "sentry",
        "scorecardresearch",
        "quantserve",
        "fbevents",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

/// How much memory the computer still has. The commit limit counts too: Windows refuses memory to
/// programs when it is reached, whatever is free.
pub fn memory_pressure() -> Pressure {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: a plain structure with its size set, filled by the system.
    if unsafe { GlobalMemoryStatusEx(&mut status) }.is_err() {
        return Pressure::default();
    }
    Pressure::of(status.ullAvailPhys.min(status.ullAvailPageFile), status.ullTotalPhys)
}

/// A box with one text, for a start that ends without a window.
pub fn say(text: &str) {
    let (text, title) = (HSTRING::from(text), HSTRING::from(crate::branding::APP_NAME));
    // The window of the other copy comes to the front at the same moment.
    let style = MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND | MB_TOPMOST;
    // SAFETY: both texts live until the person has closed the box.
    unsafe { MessageBoxW(None, &text, &title, style) };
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC};

    use super::*;

    const USUAL: EngineSwitches = EngineSwitches {
        hardware_acceleration: true,
        smart_screen: false,
        capture_videos: true,
        share_sites: false,
        extensions: false,
    };

    #[test]
    fn smartscreen_is_off_unless_it_was_turned_on() {
        let off = browser_args(USUAL);
        assert!(off.contains(",msSmartScreenProtection ") && off.contains("--disable-client-side-phishing-detection"));
        let on = browser_args(EngineSwitches { smart_screen: true, ..USUAL });
        assert!(!on.contains("SmartScreen") && !on.contains("phishing"), "{on}");
        for args in [off, on] {
            assert!(!args.contains(['{', '}']) && args.matches("--disable-features").count() == 1, "{args}");
        }
    }

    #[test]
    fn the_engine_keeps_its_widevine_and_still_downloads_no_components() {
        for share_sites in [false, true] {
            let args = browser_args(EngineSwitches { share_sites, ..USUAL });
            assert!(!args.contains("--disable-component-update"), "Netflix needs what it switches off: {args}");
            assert!(args.contains(" --component-updater=initial-delay=31536000,disable-pings "), "{args}");
        }
    }

    #[test]
    fn videos_in_recordings_leave_the_decoding_to_the_graphics_card() {
        const FLAG: &str = "--disable-direct-composition-video-overlays";
        let args = browser_args(USUAL);
        assert!(args.contains(FLAG) && !args.contains("--disable-accelerated") && !args.contains("--disable-gpu"));
        assert!(!browser_args(EngineSwitches { capture_videos: false, ..USUAL }).contains(FLAG));
        let without_card = browser_args(EngineSwitches { hardware_acceleration: false, ..USUAL });
        assert!(without_card.ends_with(" --disable-gpu"), "{without_card}");
    }

    /// With this switch the engine takes an extension, says that all went well, and doesn't have it.
    #[test]
    fn the_engine_may_run_extensions_only_while_there_are_any() {
        const FLAG: &str = " --disable-extensions ";
        assert!(browser_args(USUAL).contains(FLAG));
        assert!(!browser_args(EngineSwitches { extensions: true, ..USUAL }).contains(FLAG));
    }

    #[test]
    fn nobody_closes_the_window_that_brings_the_events() {
        use tao::platform::windows::EventLoopBuilderExtWindows;
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::{EnumThreadWindows, IsWindow, IsWindowVisible};

        unsafe extern "system" fn each(hwnd: HWND, list: LPARAM) -> BOOL {
            if unsafe { IsWindowVisible(hwnd) }.as_bool() {
                unsafe { &mut *(list.0 as *mut Vec<HWND>) }.push(hwnd);
            }
            true.into()
        }
        let _events = tao::event_loop::EventLoopBuilder::<()>::with_user_event().with_any_thread(true).build();
        keep_event_window();
        let mut found: Vec<HWND> = Vec::new();
        let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(&raw mut found as isize)) };
        assert_eq!(found.len(), 1, "the event loop has a window that others find");
        unsafe { SendMessageW(found[0], WM_CLOSE, None, None) };
        assert!(unsafe { IsWindow(Some(found[0])) }.as_bool(), "it is still there");
    }

    /// As calls to the engine do: they let messages through while they wait.
    fn let_messages_through() {
        use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW};
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() && msg.message == timer_message() {
            unsafe { DispatchMessageW(&msg) };
        }
    }

    #[test]
    fn a_timer_never_enters_the_handler_a_second_time() {
        use tao::event::Event;
        use tao::platform::{run_return::EventLoopExtRunReturn, windows::EventLoopBuilderExtWindows};

        let mut events = tao::event_loop::EventLoopBuilder::<()>::with_user_event().with_any_thread(true).build();
        keep_event_window();
        let window = HWND(EVENT_WINDOW.get().0 as _);
        let (mut posted, mut turns) = (false, 0);
        events.run_return(|event, _, flow| {
            let _handling = Handling::start();
            *flow = tao::event_loop::ControlFlow::Wait;
            match event {
                Event::NewEvents(_) => turns += 1,
                Event::MainEventsCleared if !posted => {
                    posted = true;
                    let _ = unsafe { PostMessageW(Some(window), timer_message(), WPARAM(0), LPARAM(0)) };
                    let_messages_through();
                    assert!(AT_WORK.get().1, "it came while the handler was at work");
                }
                Event::MainEventsCleared if turns > 1 => *flow = tao::event_loop::ControlFlow::Exit,
                _ => {}
            }
        });
        assert_eq!(turns, 2, "and once more when it was done");
    }

    #[test]
    fn tabs_of_a_site_share_a_process_only_when_asked() {
        const FLAG: &str = " --process-per-site";
        assert!(!browser_args(USUAL).contains(FLAG));
        assert!(browser_args(EngineSwitches { share_sites: true, ..USUAL }).contains(FLAG));
    }

    #[test]
    fn the_system_tells_how_much_memory_there_is() {
        // Any answer is right here, as long as the call works: a refused one would count as plenty.
        let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        // SAFETY: as in `memory_pressure`.
        assert!(unsafe { GlobalMemoryStatusEx(&mut status) }.is_ok());
        assert!(status.ullTotalPhys > 1 << 29 && status.ullAvailPhys < status.ullTotalPhys);
        memory_pressure();
        trim_other(std::process::id());
        trim_working_set();
    }

    #[test]
    fn only_a_failure_without_a_name_can_be_a_warning() {
        let page = "https://demo.smartscreen.msft.net/phishingdemo.html";
        assert!(may_be_a_warning(COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN, 0, page));
        for status in [
            COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED,
            COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT,
            COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED,
            COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT,
        ] {
            assert!(!may_be_a_warning(status, 0, page));
        }
        assert!(!may_be_a_warning(COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN, 404, page), "an empty 404");
        assert!(!may_be_a_warning(COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN, 0, "http://example.com:25/"));
    }

    const fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn a_maximized_window_fills_the_work_area_of_its_monitor() {
        // A monitor to the left of the main one, and higher, with a taskbar.
        let left = MONITORINFO {
            rcMonitor: rect(-1920, -200, 0, 880),
            rcWork: rect(-1920, -200, 0, 832),
            ..Default::default()
        };
        assert_eq!(maximized_area(&left, |_| false), left.rcWork);
        assert_eq!(maximized_area(&left, |edge| edge == ABE_BOTTOM), left.rcWork, "that taskbar is on another monitor");
        let bare = MONITORINFO { rcWork: left.rcMonitor, ..left };
        assert_eq!(maximized_area(&bare, |edge| edge == ABE_BOTTOM), rect(-1920, -200, 0, 879));
        assert_eq!(maximized_area(&bare, |edge| edge == ABE_LEFT), rect(-1919, -200, 0, 880));
    }

    #[test]
    fn each_place_belongs_to_the_monitor_that_shows_it() {
        unsafe extern "system" fn add(_: HMONITOR, _: HDC, at: *mut RECT, list: LPARAM) -> BOOL {
            // SAFETY: Windows passes a valid rectangle, and `list` is the vector below.
            unsafe { (*(list.0 as *mut Vec<RECT>)).push(*at) };
            true.into()
        }
        let mut monitors: Vec<RECT> = Vec::new();
        // SAFETY: the callback runs before the call returns.
        let _ = unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut monitors as isize)) };
        for at in monitors {
            let info = monitor_info_at(&at).expect("a monitor");
            assert_eq!(info.rcMonitor, at);
            // A maximized window is a little larger than its monitor.
            let window = rect(at.left - 8, at.top - 8, at.right + 8, at.bottom + 8);
            assert_eq!(monitor_info_at(&window).expect("a monitor").rcMonitor, at);
        }
        let away = rect(-32000, -32000, -31840, -31972);
        assert!(monitor_info_at(&away).is_some(), "the nearest one");
    }

    #[test]
    fn keys_have_their_names() {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        for (code, key) in [
            (u32::from(b'T'), Key::Char('T')),
            (u32::from(b'7'), Key::Char('7')),
            (u32::from(VK_NUMPAD0.0) + 7, Key::Char('7')),
            (u32::from(VK_OEM_PLUS.0), Key::Char('+')),
            (u32::from(VK_SUBTRACT.0), Key::Char('-')),
            (u32::from(VK_F1.0), Key::F(1)),
            (u32::from(VK_F24.0), Key::F(24)),
            (u32::from(VK_NEXT.0), Key::PageDown),
        ] {
            assert_eq!(key_of(code, true), Some(key));
        }
        assert_eq!(key_of(u32::from(VK_NUMPAD0.0), false), None, "Alt+0151 is a dash");
        for code in [VK_RETURN, VK_SPACE, VK_BACK, VK_ESCAPE, VK_SHIFT, VK_MENU, VK_LWIN, VK_PACKET] {
            assert_eq!(key_of(u32::from(code.0), true), None);
        }
    }

    #[test]
    fn download_response_classifier_detects_binary_and_attachment() {
        assert!(is_download_response(None, Some("application/x-msdos-program")));
        assert!(is_download_response(None, Some("application/octet-stream")));
        assert!(is_download_response(Some("attachment; filename=\"a.html\""), Some("text/html; charset=utf-8")));
        assert!(!is_download_response(None, Some("text/html; charset=utf-8")));
        assert!(!is_download_response(None, Some("application/pdf")));
        assert!(!is_download_response(None, Some("image/png")));
        assert!(!is_download_response(None, None));
    }

    #[test]
    fn download_filename_percent_decodes_before_sanitizing() {
        assert_eq!(decode_and_sanitize_download_name("Firefox%20Installer.exe"), "Firefox Installer.exe");
        assert_eq!(decode_and_sanitize_download_name("dir%2F..%2Fevil%3F.exe"), "evil_.exe");
    }

    #[test]
    fn a_refused_redirect_is_not_an_endless_one() {
        let code = |redirects| web_error_code(COREWEBVIEW2_WEB_ERROR_STATUS_REDIRECT_FAILED, redirects, 302);
        assert_eq!([code(0), code(1), code(20)], ["ERR_UNSAFE_REDIRECT", "ERR_UNSAFE_REDIRECT", "ERR_TOO_MANY_REDIRECTS"]);
    }

    #[test]
    fn an_error_of_the_site_is_not_one_of_the_connection() {
        let code = |http| web_error_code(COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN, 0, http);
        assert_eq!([code(0), code(404), code(500)], ["ERR_FAILED", "HTTP ERROR 404", "HTTP ERROR 500"]);
    }

    #[test]
    fn webview_download_abort_suppression_window() {
        let t0 = Instant::now();
        let recent = vec![("https://cdn.mozilla.net/pub/firefox/Firefox%20Installer.exe".to_string(), t0)];

        // Different redirect URL within 2.5s is suppressed.
        assert!(should_suppress_webview_download_abort(
            &recent,
            "https://download.mozilla.org/?product=firefox",
            COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED,
            t0 + Duration::from_millis(500),
        ));
        // Matching host+path within 4s is suppressed.
        assert!(should_suppress_webview_download_abort(
            &recent,
            "https://cdn.mozilla.net/pub/firefox/Firefox%20Installer.exe?token=1",
            COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN,
            t0 + Duration::from_millis(3500),
        ));
        // Different URL after 2.5s is not suppressed.
        assert!(!should_suppress_webview_download_abort(
            &recent,
            "https://other.example/page",
            COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED,
            t0 + Duration::from_millis(3000),
        ));
        // Expired (>4s) or unrelated status is never suppressed.
        assert!(!should_suppress_webview_download_abort(
            &recent,
            "https://cdn.mozilla.net/pub/firefox/Firefox%20Installer.exe",
            COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED,
            t0 + Duration::from_secs(5),
        ));
        assert!(!should_suppress_webview_download_abort(
            &recent,
            "https://cdn.mozilla.net/pub/firefox/Firefox%20Installer.exe",
            COREWEBVIEW2_WEB_ERROR_STATUS_HOST_NAME_NOT_RESOLVED,
            t0 + Duration::from_millis(200),
        ));
    }
}
