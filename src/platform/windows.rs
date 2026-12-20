//! Windows: WebView2 (the system's Evergreen runtime; no Chromium is bundled).
//!
//! Engine features used natively:
//! * **Content blocker**: `WebResourceRequested` with a `*` filter on every
//!   resource context; the Rust matcher decides and blocked requests get an
//!   empty 403 response before the network is touched.
//! * **Audio** (`IsDocumentPlayingAudioChanged`), **mute** (`IsMuted`),
//!   Ctrl+Scroll zoom (`ZoomFactorChanged`), `window.close()`.
//! * **Memory**: hidden tabs are asked to trim memory
//!   (`MemoryUsageTargetLevel::Low`).
//! * Selective "Clear browsing data" through the profile.

use std::path::Path;
use std::rc::Rc;

use tao::dpi::LogicalPosition;
use tao::platform::windows::WindowExtWindows;
use tao::window::Window;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    ClearBrowsingDataCompletedHandler, IsDocumentPlayingAudioChangedEventHandler, WebResourceRequestedEventHandler,
    WindowCloseRequestedEventHandler, ZoomFactorChangedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos};
use windows::core::{BOOL, HSTRING, Interface, PWSTR};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use wry::{MemoryUsageLevel, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

use super::{ClearKinds, DownloadHooks, EngineOptions, TabHooks, TabSignal};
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

/// wry's default WebView2 switches plus memory-lean ones. Every web view in
/// the profile must use the same arguments or WebView2 refuses to create it.
/// * no translate/shopping helpers and no spare renderer kept warm,
/// * no background networking, sync or component updates, no `<a ping>`.
const DEFAULT_BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,\
msEdgeTranslate,Translate,SpareRendererForSitePerProcess,msShoppingTrigger \
--disable-background-networking --disable-component-update --disable-sync --no-pings";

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
    let args = if options.hardware_acceleration {
        DEFAULT_BROWSER_ARGS.to_string()
    } else {
        format!("{DEFAULT_BROWSER_ARGS} --disable-gpu")
    };
    builder
        .with_https_scheme(true)
        .with_additional_browser_args(args)
        .with_theme(wry::Theme::Dark)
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

/// Ask WebView2 to trim memory for hidden tabs.
pub fn set_background(view: &WebView, background: bool) {
    let level = if background { MemoryUsageLevel::Low } else { MemoryUsageLevel::Normal };
    if let Err(e) = view.set_memory_usage_level(level) {
        tracing::debug!("could not change memory usage level: {e}");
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
        let done = std::cell::Cell::new(Some(done));
        let handler = ClearBrowsingDataCompletedHandler::create(Box::new(move |result| {
            if let Some(done) = done.take() {
                done(result.is_ok());
            }
            Ok(())
        }));
        // SAFETY: valid COM objects owned by the live chrome web view.
        if let Err(e) = unsafe { profile.ClearBrowsingData(mask, &handler) } {
            tracing::warn!("clearing browsing data failed: {e}");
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
        webview.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
                let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
                let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                args.ResourceContext(&mut context)?;
                let kind = resource_type(context);
                if kind == ResourceType::Document {
                    return Ok(());
                }
                let mut uri = PWSTR::null();
                args.Request()?.Uri(&mut uri)?;
                let uri = take_pwstr(uri);
                if !(uri.starts_with("http://") || uri.starts_with("https://") || uri.starts_with("ws"))
                    || crate::protocol::is_internal(&uri)
                {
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
