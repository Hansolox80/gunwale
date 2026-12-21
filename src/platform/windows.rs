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
use std::path::Path;
use std::rc::Rc;

use tao::dpi::LogicalPosition;
use tao::platform::windows::WindowExtWindows;
use tao::window::Window;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    ClearBrowsingDataCompletedHandler, IsDocumentPlayingAudioChangedEventHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, PermissionRequestedEventHandler, TrySuspendCompletedHandler,
    WebResourceRequestedEventHandler, WindowCloseRequestedEventHandler, ZoomFactorChangedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos};
use windows::core::{BOOL, HSTRING, Interface, PWSTR};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use wry::{MemoryUsageLevel, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

use super::{ClearKinds, DownloadHooks, EngineOptions, TabHooks, TabSignal, WindowThemeColors};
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

// DWM attributes (not all are in older SDK headers).
const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
const DWMWA_BORDER_COLOR: u32 = 34;
const DWMWA_CAPTION_COLOR: u32 = 35;
const DWMWA_TEXT_COLOR: u32 = 36;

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

/// Give a view the keyboard focus.
pub fn focus_view(view: &WebView) {
    let _ = view.focus();
}

pub fn open_path(path: &Path) -> bool {
    std::process::Command::new("explorer").arg(path).spawn().is_ok()
}

pub fn reveal_path(path: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn().is_ok()
}

pub struct Engine {
    chrome: ICoreWebView2,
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
        Self { chrome: chrome.webview() }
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
        if let Err(e) = attach(view, hooks) {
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

fn attach(view: &WebView, hooks: TabHooks) -> windows::core::Result<()> {
    let webview = view.webview();
    let env = view.environment();
    let mut token = Default::default();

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

                let mut page = PWSTR::null();
                sender.Source(&mut page)?;
                let page = take_pwstr(page);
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
            webview.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let mut nav_id = 0u64;
                    let mut uri = PWSTR::null();
                    if args.NavigationId(&mut nav_id).is_ok() && args.Uri(&mut uri).is_ok() {
                        *pending_nav.borrow_mut() = Some((nav_id, take_pwstr(uri)));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        {
            let signal = Rc::clone(&hooks.signal);
            let pending_nav = Rc::clone(&pending_nav);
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
    Ok(())
}
