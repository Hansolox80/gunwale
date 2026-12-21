//! macOS: WKWebView.
//!
//! Engine features used natively:
//! * **Window appearance**: `NSWindow` appearance switches dynamically between
//!   `NSAppearanceNameDarkAqua` and `NSAppearanceNameAqua` when the theme
//!   changes.
//! * **Content blocker**: the built-in rule list is converted to WebKit's JSON
//!   format (`adblock::content_blocker_json`), compiled and cached lazily via
//!   `WKContentRuleListStore::defaultStore()`, and attached/detached on each
//!   tab's `WKUserContentController` (respecting per-site pauses).
//! * **Private windows**: `with_incognito(true)` uses a non-persistent
//!   `WKWebsiteDataStore`.
//! * Popups open as tabs and downloads use wry's portable handlers; mute and
//!   audio state need private WebKit API and are not available.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2::rc::{Retained, Weak};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSWindow,
};
use objc2_foundation::{NSError, NSString};
use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore, WKUserContentController, WKWebView};
use tao::dpi::LogicalPosition;
use tao::platform::macos::WindowExtMacOS;
use tao::window::Window;
use wry::{WebView, WebViewBuilder, WebViewExtMacOS};

use super::{ClearKinds, DownloadHooks, EngineOptions, TabHooks, WindowThemeColors};
use crate::adblock;
use crate::config::Paths;

pub const NATIVE_POPUPS: bool = false;
pub const NATIVE_DOWNLOADS: bool = false;
/// Child NSViews cannot be re-ordered through wry; the overlay is recreated
/// instead when a newer tab view covers it.
pub const CAN_RAISE: bool = false;
/// Ads and trackers are blocked natively through `WKContentRuleListStore`.
pub const CONTENT_BLOCKING: bool = true;
/// WebKit does not report individual blocked subresources; count via probe.
pub const BLOCK_COUNT_PROBE: bool = true;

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

/// Switch the native `NSWindow` appearance between Dark Aqua and Aqua so the
/// title bar and system surfaces match the active browser theme.
pub fn apply_window_theme(window: &Window, colors: WindowThemeColors) {
    let ptr = window.ns_window() as *const NSWindow;
    if ptr.is_null() {
        return;
    }
    // SAFETY: static AppKit appearance name constants.
    let name = unsafe { if colors.dark { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua } };
    let appearance = NSAppearance::appearanceNamed(name);
    // SAFETY: `ns_window()` is the live `NSWindow` owned by tao on the main thread.
    let ns_window = unsafe { &*ptr };
    ns_window.setAppearance(appearance.as_deref());
}

pub fn configure_builder(builder: WebViewBuilder<'_>, options: EngineOptions) -> WebViewBuilder<'_> {
    builder.with_incognito(options.is_private)
}

pub fn relate_to_chrome<'a>(builder: WebViewBuilder<'a>, _chrome: &WebView) -> WebViewBuilder<'a> {
    builder
}

pub fn show_context_menu(menu: &muda::Menu, window: &Window, position: LogicalPosition<f64>) {
    use muda::ContextMenu;
    // SAFETY: `ns_view` is the live content view of our tao window.
    unsafe {
        menu.show_context_menu_for_nsview(window.ns_view() as _, Some(position.into()));
    }
}

pub fn set_background(_view: &WebView, _background: bool, _can_suspend: bool) {
    // WKWebView throttles hidden views automatically.
}

pub fn raise(_view: &WebView) {}

pub fn open_path(path: &Path) -> bool {
    std::process::Command::new("open").arg(path).spawn().is_ok()
}

/// Give a view the keyboard focus.
pub fn focus_view(view: &WebView) {
    let _ = view.focus();
}

pub fn reveal_path(path: &Path) -> bool {
    std::process::Command::new("open").arg("-R").arg(path).spawn().is_ok()
}

// ---------------------------------------------------------------------------
// Content blocker (WKContentRuleListStore)
// ---------------------------------------------------------------------------

struct MacTabEntry {
    view: Weak<WKWebView>,
    manager: Weak<WKUserContentController>,
    filter_active: Rc<dyn Fn(&str) -> bool>,
    attached: Cell<bool>,
}

#[derive(Default)]
struct MacFilterState {
    rule_list: Option<Retained<WKContentRuleList>>,
    loading: bool,
    tabs: Vec<MacTabEntry>,
}

impl MacFilterState {
    fn prune(&mut self) {
        self.tabs.retain(|t| t.view.load().is_some() && t.manager.load().is_some());
    }

    fn current_url(view: &WKWebView) -> String {
        // SAFETY: called on the main thread on a live WKWebView.
        unsafe { view.URL() }.and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default()
    }

    fn apply(&self, entry: &MacTabEntry, page_url: &str) {
        let Some(list) = &self.rule_list else { return };
        let Some(manager) = entry.manager.load() else { return };
        let want = (entry.filter_active)(page_url);
        if want == entry.attached.get() {
            return;
        }
        // SAFETY: `manager` and `list` are live main-thread Objective-C objects.
        unsafe {
            if want {
                manager.addContentRuleList(list);
            } else {
                manager.removeContentRuleList(list);
            }
        }
        entry.attached.set(want);
    }

    fn apply_all(&self) {
        for entry in &self.tabs {
            let url = entry.view.load().map(|v| Self::current_url(&v)).unwrap_or_default();
            self.apply(entry, &url);
        }
    }
}

fn install_rule_list(state: &Rc<RefCell<MacFilterState>>, list: Retained<WKContentRuleList>) {
    let mut s = state.borrow_mut();
    s.rule_list = Some(list);
    s.loading = false;
    s.prune();
    s.apply_all();
}

fn start_filter_load(state: Rc<RefCell<MacFilterState>>) {
    let Some(mtm) = MainThreadMarker::new() else {
        tracing::warn!("content rule list load skipped: not on main thread");
        return;
    };
    // SAFETY: called on the main thread (witnessed by `mtm`).
    let Some(store) = (unsafe { WKContentRuleListStore::defaultStore(mtm) }) else {
        tracing::warn!("WKContentRuleListStore::defaultStore returned nil");
        return;
    };
    state.borrow_mut().loading = true;

    let id_str = adblock::fingerprint(adblock::BUILTIN_RULES);
    let identifier = NSString::from_str(&id_str);
    let state_lookup = Rc::clone(&state);
    let store_compile = store.clone();
    let id_compile = identifier.clone();

    let lookup_handler: RcBlock<dyn Fn(*mut WKContentRuleList, *mut NSError)> =
        RcBlock::new(move |list: *mut WKContentRuleList, _err: *mut NSError| {
            // SAFETY: WebKit invokes this completion block on the main thread
            // with an autoreleased (non-owning) `WKContentRuleList*` or null.
            if !list.is_null()
                && let Some(retained) = unsafe { Retained::retain(list) }
            {
                tracing::debug!("content rule list loaded from cache");
                install_rule_list(&state_lookup, retained);
                return;
            }
            // Cache miss (first run or updated rule list): convert and compile.
            let started = std::time::Instant::now();
            let json = adblock::content_blocker_json(adblock::BUILTIN_RULES);
            tracing::debug!("content blocker rules converted in {:?}", started.elapsed());
            let encoded = NSString::from_str(&json);
            let state_compile = Rc::clone(&state_lookup);
            let compile_handler: RcBlock<dyn Fn(*mut WKContentRuleList, *mut NSError)> =
                RcBlock::new(move |compiled: *mut WKContentRuleList, err: *mut NSError| {
                    // SAFETY: WebKit invokes this completion block on the main thread.
                    if !compiled.is_null()
                        && let Some(retained) = unsafe { Retained::retain(compiled) }
                    {
                        tracing::info!("content rule list compiled and cached");
                        install_rule_list(&state_compile, retained);
                    } else {
                        // SAFETY: `err` is either null or a valid `NSError*` for the
                        // duration of the completion handler.
                        if let Some(err_ref) = unsafe { err.as_ref() } {
                            tracing::error!(
                                "the content blocker could not be compiled: {}",
                                err_ref.localizedDescription()
                            );
                        } else {
                            tracing::error!("the content blocker could not be compiled");
                        }
                        state_compile.borrow_mut().loading = false;
                    }
                });
            // SAFETY: valid store, identifier, JSON string and heap block on the main thread.
            unsafe {
                store_compile.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                    Some(&id_compile),
                    Some(&encoded),
                    Some(&*compile_handler),
                );
            }
        });

    // SAFETY: valid store, identifier and heap block on the main thread.
    unsafe {
        store.lookUpContentRuleListForIdentifier_completionHandler(Some(&identifier), Some(&*lookup_handler));
    }
}

pub struct Engine {
    filter: Rc<RefCell<MacFilterState>>,
}

impl Engine {
    pub fn new(_chrome: &WebView, _paths: &Paths, _downloads: DownloadHooks) -> Self {
        Self { filter: Rc::default() }
    }

    pub fn attach_tab(&self, view: &WebView, hooks: TabHooks) {
        let wv = view.webview();
        let wk_ref: &WKWebView = &wv;
        let manager = view.manager();
        let initial_url = MacFilterState::current_url(wk_ref);
        let entry = MacTabEntry {
            view: Weak::new(wk_ref),
            manager: Weak::from_retained(&manager),
            filter_active: Rc::clone(&hooks.filter_active),
            attached: Cell::new(false),
        };
        let need_load = {
            let mut state = self.filter.borrow_mut();
            state.prune();
            state.tabs.push(entry);
            if let Some(entry) = state.tabs.last() {
                state.apply(entry, &initial_url);
            }
            state.rule_list.is_none()
                && !state.loading
                && ((hooks.filter_active)("") || (hooks.filter_active)(&initial_url))
        };
        if need_load {
            start_filter_load(Rc::clone(&self.filter));
        }
    }

    pub fn refresh_filters(&self) {
        let need_load = {
            let mut state = self.filter.borrow_mut();
            state.prune();
            if state.rule_list.is_some() {
                state.apply_all();
                false
            } else {
                !state.loading
                    && state.tabs.iter().any(|entry| {
                        let url = entry.view.load().map(|v| MacFilterState::current_url(&v)).unwrap_or_default();
                        (entry.filter_active)("") || (entry.filter_active)(&url)
                    })
            }
        };
        if need_load {
            start_filter_load(Rc::clone(&self.filter));
        }
    }

    pub fn set_muted(&self, _view: &WebView, _muted: bool) {}

    /// WKWebView only offers "clear everything" through wry.
    pub fn clear_data(&self, chrome: &WebView, kinds: ClearKinds, done: Box<dyn FnOnce(bool) + Send>) {
        if !kinds.cache && !kinds.cookies {
            done(true);
            return;
        }
        done(chrome.clear_all_browsing_data().is_ok());
    }
}
