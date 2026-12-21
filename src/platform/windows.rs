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
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use tao::dpi::LogicalPosition;
use tao::platform::windows::WindowExtWindows;
use tao::window::{Window, WindowBuilder};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, ClearBrowsingDataCompletedHandler, IsDocumentPlayingAudioChangedEventHandler,
    NavigationCompletedEventHandler, NavigationStartingEventHandler, PermissionRequestedEventHandler,
    TrySuspendCompletedHandler, WebResourceRequestedEventHandler, WindowCloseRequestedEventHandler,
    ZoomFactorChangedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmExtendFrameIntoClientArea;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ScreenToClient,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, VIRTUAL_KEY, VK_ADD, VK_BROWSER_BACK, VK_BROWSER_FORWARD, VK_CONTROL, VK_F3, VK_F5,
    VK_F11, VK_LEFT, VK_MENU, VK_NEXT, VK_NUMPAD0, VK_NUMPAD1, VK_NUMPAD9, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PLUS,
    VK_PRIOR, VK_RIGHT, VK_SHIFT, VK_SUBTRACT, VK_TAB,
};
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETAUTOHIDEBAR, APPBARDATA, FOS_FORCEFILESYSTEM,
    FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS, FileOpenDialog, FileSaveDialog, IFileOpenDialog, IFileSaveDialog, IShellItem,
    SHAppBarMessage, SHCreateItemFromParsingName, SIGDN_FILESYSPATH, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, GWL_STYLE, GWLP_WNDPROC, GetClientRect, GetWindowLongW, HTBOTTOM, HTBOTTOMLEFT,
    HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND_TOP, IsZoomed, MINMAXINFO,
    NCCALCSIZE_PARAMS, PostMessageW, SIZE_MAXIMIZED, SIZE_RESTORED, SM_CXPADDEDBORDER, SM_CXSIZEFRAME, SM_CYSIZEFRAME,
    SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SendMessageW, SetWindowLongPtrW, SetWindowLongW, SetWindowPos, WA_ACTIVE, WA_CLICKACTIVE, WM_ACTIVATE,
    WM_APPCOMMAND, WM_CLOSE, WM_GETMINMAXINFO, WM_KEYDOWN, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCHITTEST, WM_NCLBUTTONDOWN,
    WM_SIZE, WM_SYSKEYDOWN, WM_XBUTTONDOWN, WNDPROC, WS_CAPTION, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU,
    WS_THICKFRAME, XBUTTON1, XBUTTON2,
};
use windows::core::{BOOL, HSTRING, Interface, PWSTR};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use wry::{MemoryUsageLevel, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

use super::{
    ClearKinds, DownloadHooks, EngineOptions, SystemPower, TabHooks, TabSignal, TitlebarMetrics, WindowEventSignal,
    WindowThemeColors,
};
use crate::adblock::ResourceType;
use crate::config::Paths;

/// Popups use wry's handler (WebView2 opens real popups with `window.opener`).
pub const NATIVE_POPUPS: bool = false;
/// Downloads use wry's handlers (which also hide WebView2's own download UI).
pub const NATIVE_DOWNLOADS: bool = false;
/// Child views can be re-ordered (the overlay is raised when shown).
pub const CAN_RAISE: bool = true;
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
///   component updates, default apps/extensions, or `<a ping>`.
const DEFAULT_BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,\
msEdgeTranslate,Translate,SpareRendererForSitePerProcess,msShoppingTrigger,\
msEdgeCollections,msEdgeSidebarV2,msEdgeDiscover,OptimizationHints,MediaRouter,DialMediaRouteProvider \
--disable-background-networking --disable-component-update --disable-sync --no-pings \
--disable-breakpad --disable-crash-reporter --disable-domain-reliability \
--disable-client-side-phishing-detection --no-first-run --disable-default-apps --disable-extensions";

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

fn emit_nav_slot(slot: &RefCell<Option<WindowSignalCb>>, forward: bool) {
    let cb = slot.borrow().clone();
    if let Some(cb) = cb {
        emit_nav(&cb, forward);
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

fn monitor_info(hwnd: HWND) -> Option<MONITORINFO> {
    // SAFETY: valid top-level HWND; `cbSize` is initialized before calling.
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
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

/// Map a Win32 virtual key + modifiers to our shared browser shortcut action
/// name (matching `ui/shared/shortcuts.js`). Leaves editing keys (`Ctrl+C/V/X/A/Z/Y`),
/// `Enter`, `Backspace`, `Space`, arrows, `Escape`, `AltGr` (`ctrl && alt`), and
/// normal typing untouched.
fn resolve_win32_shortcut(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<&'static str> {
    if vk == u32::from(VK_F11.0) && !ctrl && !alt {
        return Some("toggle-fullscreen");
    }
    if vk == u32::from(VK_F5.0) && !alt {
        return Some("reload");
    }
    if vk == u32::from(VK_F3.0) && !alt {
        return Some("find");
    }
    if ctrl && !alt && vk == u32::from(VK_TAB.0) {
        return Some(if shift { "previous-tab" } else { "next-tab" });
    }
    if ctrl && !alt && !shift {
        if vk == u32::from(VK_NEXT.0) {
            return Some("next-tab");
        }
        if vk == u32::from(VK_PRIOR.0) {
            return Some("previous-tab");
        }
    }
    if alt && !ctrl && !shift {
        if vk == u32::from(VK_LEFT.0) {
            return Some("back");
        }
        if vk == u32::from(VK_RIGHT.0) {
            return Some("forward");
        }
    }
    if alt && shift && !ctrl && vk == u32::from(b'S') {
        return Some("toggle-split");
    }
    // Reject AltGr (`ctrl && alt`) and plain keys.
    if !ctrl || alt {
        return None;
    }

    if vk == u32::from(VK_OEM_PLUS.0) || vk == u32::from(VK_ADD.0) {
        return Some("zoom-in");
    }
    if vk == u32::from(VK_OEM_MINUS.0) || vk == u32::from(VK_SUBTRACT.0) {
        return Some("zoom-out");
    }
    if !shift && (vk == u32::from(b'0') || vk == u32::from(VK_NUMPAD0.0)) {
        return Some("zoom-reset");
    }

    if shift {
        return match vk {
            v if v == u32::from(b'T') => Some("reopen-closed-tab"),
            v if v == u32::from(b'N') => Some("new-private-window"),
            v if v == u32::from(b'O') => Some("open-bookmarks"),
            v if v == u32::from(b'A') => Some("tab-search"),
            v if v == u32::from(b'E') => Some("toggle-side-panel"),
            _ => None,
        };
    }

    match vk {
        v if v == u32::from(b'R') => Some("reload"),
        v if v == u32::from(b'T') => Some("new-tab"),
        v if v == u32::from(b'W') => Some("close-tab"),
        v if v == u32::from(b'L') => Some("focus-address-bar"),
        v if v == u32::from(b'F') => Some("find"),
        v if v == u32::from(VK_OEM_COMMA.0) => Some("open-settings"),
        v if v == u32::from(b'B') => Some("toggle-sidebar"),
        v if v == u32::from(b'D') => Some("bookmark-page"),
        v if v == u32::from(b'H') => Some("open-history"),
        v if v == u32::from(b'J') => Some("open-downloads"),
        v if v == u32::from(b'P') => Some("print"),
        v if v == u32::from(b'1') || v == u32::from(VK_NUMPAD1.0) => Some("tab-1"),
        v if v == u32::from(b'2') || v == u32::from(VK_NUMPAD1.0) + 1 => Some("tab-2"),
        v if v == u32::from(b'3') || v == u32::from(VK_NUMPAD1.0) + 2 => Some("tab-3"),
        v if v == u32::from(b'4') || v == u32::from(VK_NUMPAD1.0) + 3 => Some("tab-4"),
        v if v == u32::from(b'5') || v == u32::from(VK_NUMPAD1.0) + 4 => Some("tab-5"),
        v if v == u32::from(b'6') || v == u32::from(VK_NUMPAD1.0) + 5 => Some("tab-6"),
        v if v == u32::from(b'7') || v == u32::from(VK_NUMPAD1.0) + 6 => Some("tab-7"),
        v if v == u32::from(b'8') || v == u32::from(VK_NUMPAD1.0) + 7 => Some("tab-8"),
        v if v == u32::from(b'9') || v == u32::from(VK_NUMPAD9.0) => Some("last-tab"),
        _ => None,
    }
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
                    if let Some(info) = monitor_info(hwnd) {
                        let mut work = info.rcWork;
                        let mon = info.rcMonitor;
                        // Leave 1px on edges with an auto-hide taskbar when work == monitor.
                        if has_autohide_bar(ABE_BOTTOM) && work.bottom == mon.bottom {
                            work.bottom -= 1;
                        }
                        if has_autohide_bar(ABE_LEFT) && work.left == mon.left {
                            work.left += 1;
                        }
                        if has_autohide_bar(ABE_TOP) && work.top == mon.top {
                            work.top += 1;
                        }
                        if has_autohide_bar(ABE_RIGHT) && work.right == mon.right {
                            work.right -= 1;
                        }
                        *rect = work;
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
            let scale = f64::from(dpi_for(hwnd)) / 96.0;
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
                let ctrl = key_down(VK_CONTROL);
                let shift = key_down(VK_SHIFT);
                let alt = key_down(VK_MENU);
                if let Some(action) = resolve_win32_shortcut(vk, ctrl, shift, alt) {
                    cb(WindowEventSignal::Shortcut(action.to_string()));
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

/// Attach WebView2 `AcceleratorKeyPressed` shortcut & browser mouse-button hooks
/// to the chrome top-bar web view.
pub fn attach_chrome_hooks(chrome: &WebView, on_signal: Rc<dyn Fn(WindowEventSignal)>) {
    let slot = Rc::new(RefCell::new(Some(on_signal)));
    if let Err(e) = install_accelerator_hook(&chrome.controller(), slot) {
        tracing::warn!("could not install chrome accelerator hook: {e}");
    }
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

/// Open Windows Settings to the Default Apps page (`ms-settings:defaultapps`).
pub fn open_default_apps_settings() -> bool {
    let op = HSTRING::from("open");
    let target = HSTRING::from("ms-settings:defaultapps");
    // SAFETY: static valid UTF-16 strings passed to `ShellExecuteW`.
    let res = unsafe { ShellExecuteW(None, &op, &target, None, None, SW_SHOWNORMAL) };
    (res.0 as isize) > 32
}

/// Set the default background colour painted by WebView2 behind page content.
pub fn set_default_background(view: &WebView, rgba: (u8, u8, u8, u8)) {
    if let Ok(c2) = view.controller().cast::<ICoreWebView2Controller2>() {
        let (r, g, b, a) = rgba;
        // SAFETY: valid COM object owned by the live web view.
        let _ = unsafe { c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: a, R: r, G: g, B: b }) };
    }
}

/// Theme the native title bar via DWM. On Windows 11 the caption, border and
/// text colours match the active theme (dark, light, OLED, Private Mode); on
/// Windows 10 the immersive dark mode flag toggles the dark/light frame.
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

thread_local! {
    /// Captures the third-party cookie / tracking prevention toggle from
    /// [`configure_builder`] for the immediately following `attach_tab` call.
    static LAST_BLOCK_3P_COOKIES: Cell<Option<bool>> = const { Cell::new(None) };
}

pub fn configure_builder(builder: WebViewBuilder<'_>, options: EngineOptions) -> WebViewBuilder<'_> {
    if !options.is_chrome {
        LAST_BLOCK_3P_COOKIES.with(|c| c.set(Some(options.block_third_party_cookies)));
    }
    // WebView2 requires every view in the same profile to pass identical
    // additional browser arguments, so only vary by startup-wide
    // `hardware_acceleration` (never by runtime-toggleable prefs or `is_chrome`).
    let args = if options.hardware_acceleration {
        DEFAULT_BROWSER_ARGS.to_string()
    } else {
        format!("{DEFAULT_BROWSER_ARGS} --disable-gpu")
    };
    builder
        .with_https_scheme(true)
        .with_additional_browser_args(args)
        .with_incognito(options.is_private)
        .with_theme(if options.dark_theme { wry::Theme::Dark } else { wry::Theme::Light })
        // Our shortcut table handles every key (Ctrl+R, Ctrl+F, zoom...).
        // Leaving WebView2's own accelerators on made Ctrl+R/F5 reload twice.
        .with_browser_accelerator_keys(false)
        // Ctrl+Scroll zoom stays native in tabs; changes are reported back.
        .with_hotkeys_zoom(!options.is_chrome)
        .with_default_context_menus(!options.is_chrome)
}

/// WebView2 shares one browser process per profile already.
pub fn relate_to_chrome<'a>(builder: WebViewBuilder<'a>, _chrome: &WebView) -> WebViewBuilder<'a> {
    builder
}

pub fn show_context_menu(menu: &muda::Menu, window: &Window, position: LogicalPosition<f64>) {
    use muda::ContextMenu;
    // SAFETY: the HWND belongs to our live tao window.
    unsafe {
        menu.show_context_menu_for_hwnd(window.hwnd(), Some(position.into()));
    }
}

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

/// Bring a child web view above its siblings (the overlay).
pub fn raise(view: &WebView) {
    let hwnd: HWND = view.hwnd();
    // SAFETY: wry's container window for this live web view.
    if let Err(e) = unsafe { SetWindowPos(hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) }
    {
        tracing::debug!("could not raise the overlay: {e}");
    }
}

/// Give a view the keyboard focus and move WebView2's inner focus immediately
/// (fixes typing & shortcuts right after `Alt+Tab` without clicking).
pub fn focus_view(view: &WebView) {
    let _ = view.focus();
    // SAFETY: valid COM controller owned by the live web view.
    if let Err(e) = unsafe { view.controller().MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) } {
        tracing::debug!("MoveFocus failed: {e}");
    }
}

pub fn open_path(path: &Path) -> bool {
    std::process::Command::new("explorer").arg(path).spawn().is_ok()
}

pub fn reveal_path(path: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn().is_ok()
}

/// Query current battery and AC status on demand via `GetSystemPowerStatus`.
pub fn system_power() -> SystemPower {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is a valid writable `SYSTEM_POWER_STATUS` struct.
    if unsafe { GetSystemPowerStatus(&mut status) }.is_err() {
        return SystemPower::default();
    }
    let has_battery = (status.BatteryFlag & 128) == 0 && status.BatteryFlag != 255;
    let on_battery = has_battery && status.ACLineStatus == 0;
    let battery_percent =
        if has_battery && status.BatteryLifePercent <= 100 { Some(status.BatteryLifePercent) } else { None };
    SystemPower { has_battery, on_battery, battery_percent }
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
    let hwnd = HWND(window.hwnd() as _);
    // SAFETY: COM is initialized on the main UI thread by tao/wry; every COM
    // interface pointer is RAII-managed and `CoTaskMemFree` frees `GetDisplayName`.
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().unwrap_or_default();
        let _ = dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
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

/// On-demand per-tab renderer memory estimate in MiB.
/// WebView2 does not expose a per-tab renderer PID (`BrowserProcessId` is the
/// shared browser manager process), so this returns `None` to avoid reporting
/// misleading numbers.
pub fn tab_memory_mb(_view: &WebView) -> Option<f32> {
    None
}

pub struct Engine {
    chrome: ICoreWebView2,
    chrome_controller: ICoreWebView2Controller,
    window_signal: Rc<RefCell<Option<WindowSignalCb>>>,
    chrome_accel_installed: Cell<bool>,
}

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
    pub fn new(chrome: &WebView, _paths: &Paths, _downloads: DownloadHooks) -> Self {
        Self {
            chrome: chrome.webview(),
            chrome_controller: chrome.controller(),
            window_signal: Rc::default(),
            chrome_accel_installed: Cell::new(false),
        }
    }

    /// Register the window-level signal handler for `AcceleratorKeyPressed`
    /// shortcuts and browser back/forward keys on both the chrome bar and tabs.
    pub fn set_window_signal_handler(&self, handler: Rc<dyn Fn(WindowEventSignal)>) {
        *self.window_signal.borrow_mut() = Some(handler);
        if !self.chrome_accel_installed.replace(true) {
            let slot = Rc::clone(&self.window_signal);
            if let Err(e) = install_accelerator_hook(&self.chrome_controller, slot) {
                self.chrome_accel_installed.set(false);
                tracing::warn!("could not install chrome accelerator hook: {e}");
            }
        }
    }

    pub fn attach_tab(&self, view: &WebView, hooks: TabHooks) {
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
        // External websites expect a white default canvas when omitting `body { background-color }`.
        set_default_background(view, (255, 255, 255, 255));
        if let Err(e) = attach(view, hooks, Rc::clone(&self.window_signal)) {
            tracing::warn!("could not install tab hooks: {e}");
        }
    }

    /// The blocker decides per request; nothing to refresh.
    pub fn refresh_filters(&self) {}

    pub fn set_muted(&self, view: &WebView, muted: bool) {
        let result = view.webview().cast::<ICoreWebView2_8>().and_then(|w| unsafe { w.SetIsMuted(muted) });
        if let Err(e) = result {
            tracing::debug!("could not change mute: {e}");
        }
    }

    pub fn clear_data(&self, _chrome: &WebView, kinds: ClearKinds, done: Box<dyn FnOnce(bool) + Send>) {
        let mut mask = COREWEBVIEW2_BROWSING_DATA_KINDS(0);
        if kinds.cache {
            mask.0 |= COREWEBVIEW2_BROWSING_DATA_KINDS_DISK_CACHE.0
                | COREWEBVIEW2_BROWSING_DATA_KINDS_CACHE_STORAGE.0
                | COREWEBVIEW2_BROWSING_DATA_KINDS_SERVICE_WORKERS.0;
        }
        if kinds.cookies {
            mask.0 |= COREWEBVIEW2_BROWSING_DATA_KINDS_COOKIES.0
                | COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_DOM_STORAGE.0
                | COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_SITE.0;
        }
        if mask.0 == 0 {
            done(true);
            return;
        }
        let profile = self
            .chrome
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
                let now = crate::storage::unix_now().max(since);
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
}

fn install_accelerator_hook(
    controller: &ICoreWebView2Controller,
    window_signal: Rc<RefCell<Option<WindowSignalCb>>>,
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
                if window_signal.borrow().is_none() {
                    return Ok(());
                }
                let mut vk = 0u32;
                args.VirtualKey(&mut vk)?;
                if vk == u32::from(VK_BROWSER_BACK.0) {
                    emit_nav_slot(&window_signal, false);
                    let _ = args.SetHandled(true);
                    return Ok(());
                }
                if vk == u32::from(VK_BROWSER_FORWARD.0) {
                    emit_nav_slot(&window_signal, true);
                    let _ = args.SetHandled(true);
                    return Ok(());
                }
                let ctrl = key_down(VK_CONTROL);
                let shift = key_down(VK_SHIFT);
                let alt = key_down(VK_MENU);
                if let Some(action) = resolve_win32_shortcut(vk, ctrl, shift, alt) {
                    let cb = window_signal.borrow().clone();
                    if let Some(cb) = cb {
                        cb(WindowEventSignal::Shortcut(action.to_string()));
                        let _ = args.SetHandled(true);
                    }
                }
                Ok(())
            })),
            &mut token,
        )
    }
}

fn attach(
    view: &WebView,
    hooks: TabHooks,
    window_signal: Rc<RefCell<Option<WindowSignalCb>>>,
) -> windows::core::Result<()> {
    let webview = view.webview();
    let env = view.environment();
    let mut token = Default::default();
    let initial_url = view.url().ok().filter(|u| u.starts_with("http://") || u.starts_with("https://")).unwrap_or_default();
    let current_doc_url: Rc<RefCell<String>> = Rc::new(RefCell::new(initial_url));

    // SAFETY: all calls below are on live COM objects owned by this web view,
    // made on the UI thread that created it.
    unsafe {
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
        let signal = Rc::clone(&hooks.signal);
        let privacy_policy = Rc::clone(&hooks.privacy_policy);
        let doc_url_req = Rc::clone(&current_doc_url);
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
                let kind = resource_type(context);
                if kind == ResourceType::Document {
                    return Ok(());
                }

                if policy.block_beacon_ping && kind == ResourceType::Ping {
                    let response =
                        env.CreateWebResourceResponse(None, 204, &HSTRING::from("No Content"), &HSTRING::new())?;
                    args.SetResponse(&response)?;
                    signal(TabSignal::Blocked);
                    return Ok(());
                }

                let tracked = doc_url_req.borrow().clone();
                let page = if tracked.starts_with("http://") || tracked.starts_with("https://") {
                    tracked
                } else {
                    let mut raw = PWSTR::null();
                    let src = if sender.Source(&mut raw).is_ok() { take_pwstr(raw) } else { String::new() };
                    if src.starts_with("http://") || src.starts_with("https://") { src } else { String::new() }
                };
                if block(&uri, &page, kind) {
                    let response =
                        env.CreateWebResourceResponse(None, 403, &HSTRING::from("Blocked"), &HSTRING::new())?;
                    args.SetResponse(&response)?;
                    signal(TabSignal::Blocked);
                }
                Ok(())
            })),
            &mut token,
        )?;

        // Permissions guard: silently deny invasive prompts and background
        // clipboard reads when enabled (overrides wry's earlier clipboard allow).
        {
            let privacy_policy = Rc::clone(&hooks.privacy_policy);
            webview.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    if !(privacy_policy)().clipboard_permissions_guard {
                        return Ok(());
                    }
                    let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                    args.PermissionKind(&mut kind)?;
                    if matches!(
                        kind,
                        COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION
                            | COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS
                            | COREWEBVIEW2_PERMISSION_KIND_CAMERA
                            | COREWEBVIEW2_PERMISSION_KIND_MICROPHONE
                            | COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ
                    ) {
                        args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                        if let Ok(args2) = args.cast::<ICoreWebView2PermissionRequestedEventArgs2>() {
                            let _ = args2.SetHandled(true);
                        }
                        if let Ok(args3) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
                            let _ = args3.SetSavesInProfile(false);
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }

        // HTTPS-Only fallback detection: track the starting navigation URI by
        // id so TLS/connection failures report the exact failing `https://` URL
        // even before `Source()` updates.
        let pending_nav: Rc<RefCell<Option<(u64, String)>>> = Rc::default();
        {
            let pending_nav = Rc::clone(&pending_nav);
            let doc_url_nav = Rc::clone(&current_doc_url);
            webview.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut nav_id = 0u64;
                    let mut uri = PWSTR::null();
                    if args.NavigationId(&mut nav_id).is_ok() && args.Uri(&mut uri).is_ok() {
                        let uri = take_pwstr(uri);
                        if uri.starts_with("http://") || uri.starts_with("https://") {
                            *doc_url_nav.borrow_mut() = uri.clone();
                        }
                        *pending_nav.borrow_mut() = Some((nav_id, uri));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        {
            let signal = Rc::clone(&hooks.signal);
            let pending_nav = Rc::clone(&pending_nav);
            let doc_url_done = Rc::clone(&current_doc_url);
            webview.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
                    let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
                    let mut is_success = BOOL::default();
                    args.IsSuccess(&mut is_success)?;
                    let mut nav_id = 0u64;
                    let _ = args.NavigationId(&mut nav_id);
                    let tracked_uri = {
                        let mut pending = pending_nav.borrow_mut();
                        if pending.as_ref().is_some_and(|(id, _)| *id == nav_id) {
                            pending.take().map(|(_, u)| u)
                        } else {
                            None
                        }
                    };
                    if is_success.as_bool() {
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
                    let tls_or_conn = matches!(
                        status,
                        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_COMMON_NAME_IS_INCORRECT
                            | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED
                            | COREWEBVIEW2_WEB_ERROR_STATUS_CLIENT_CERTIFICATE_CONTAINS_ERRORS
                            | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_REVOKED
                            | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID
                            | COREWEBVIEW2_WEB_ERROR_STATUS_CANNOT_CONNECT
                            | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED
                            | COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_RESET
                            | COREWEBVIEW2_WEB_ERROR_STATUS_TIMEOUT
                            | COREWEBVIEW2_WEB_ERROR_STATUS_SERVER_UNREACHABLE
                            | COREWEBVIEW2_WEB_ERROR_STATUS_ERROR_HTTP_INVALID_SERVER_RESPONSE
                    );
                    if tls_or_conn {
                        let uri = tracked_uri.or_else(|| {
                            let mut raw = PWSTR::null();
                            sender.Source(&mut raw).ok().map(|()| take_pwstr(raw))
                        });
                        if let Some(uri) = uri
                            && uri.starts_with("https://")
                        {
                            signal(TabSignal::HttpsUpgradeFailed(uri));
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }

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

    install_accelerator_hook(&view.controller(), window_signal)?;
    Ok(())
}
