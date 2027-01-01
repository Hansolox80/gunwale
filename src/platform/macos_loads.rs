//! macOS: the loads of a tab that fail, the links that the person wants in a tab of their own, the
//! downloads that the person cancels and the addresses that a page changes by itself.
//!
//! wry's delegate tells when a page starts and ends, never that it failed. The methods it lacks
//! are added to its class, as "Copy image address" is to the class of the views. The one that
//! decides what loads only passes the address on: ours looks at the click first.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::rc::Rc;
use std::sync::{Once, OnceLock};
use std::time::{Duration, Instant};

use block2::{Block, RcBlock};
use objc2::ffi::class_addMethod;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObject, NSObjectProtocol, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send, sel};
use objc2_app_kit::NSEventModifierFlags;
use objc2_foundation::{
    NSData, NSError, NSKeyValueObservingOptions, NSObjectNSKeyValueObserverRegistration, NSString, NSURL,
};
use objc2_web_kit::{WKDownload, WKNavigationAction, WKNavigationActionPolicy, WKNavigationType, WKWebView};
use wry::{WebView, WebViewExtMacOS};

use super::{DownloadProgressFn, LinkClick, TabHooks, TabSignal};
use crate::loads::{LoadEnd, LoadTracker, wkwebview_error_code};
use crate::prompts::{self, Ask, Question};

struct TabLoads {
    view: Weak<WKWebView>,
    signal: Rc<dyn Fn(TabSignal)>,
    /// WebKit has no ids for loads: count the ones that start.
    count: u64,
    tracker: LoadTracker,
}

struct TabLinks {
    view: Weak<WKWebView>,
    signal: Rc<dyn Fn(TabSignal)>,
}

struct Running {
    download: Weak<WKDownload>,
    /// Once it has a place on disk.
    named: Option<(u64, PathBuf)>,
    progress: Option<DownloadProgressFn>,
}

/// How often to look how far the downloads are, while there is one: WebKit doesn't tell.
const LOOK_EVERY: Duration = Duration::from_millis(500);

thread_local! {
    static TABS: RefCell<Vec<TabLoads>> = const { RefCell::new(Vec::new()) };
    /// The windows share the downloads, and each of them asks.
    static NEXT_LOOK: Cell<Option<Instant>> = const { Cell::new(None) };
    static LINKS: RefCell<Vec<TabLinks>> = const { RefCell::new(Vec::new()) };
    static DOWNLOADS: RefCell<Vec<Running>> = const { RefCell::new(Vec::new()) };
    static ENDING: Cell<Option<u64>> = const { Cell::new(None) };
}

/// A click is a moment ago at most when its page asks for the address.
const CLICK_LOADS_WITHIN: Duration = Duration::from_secs(1);
/// `WKNavigationAction.buttonNumber` has a bit for each button.
const MIDDLE_BUTTON: isize = 1 << 2;

type Started = unsafe extern "C-unwind" fn(&AnyObject, Sel, &WKWebView, *mut AnyObject);
type Failed = unsafe extern "C-unwind" fn(&AnyObject, Sel, &WKWebView, *mut AnyObject, &NSError);
type Decide = unsafe extern "C-unwind" fn(
    &AnyObject,
    Sel,
    &WKWebView,
    &WKNavigationAction,
    &Block<dyn Fn(WKNavigationActionPolicy)>,
);

/// `subject`: the action or the answer that turned into a download.
type Became = unsafe extern "C-unwind" fn(&AnyObject, Sel, &WKWebView, &AnyObject, &WKDownload);

type DownloadDone = unsafe extern "C-unwind" fn(&AnyObject, Sel, &WKDownload);
type DownloadFailed = unsafe extern "C-unwind" fn(&AnyObject, Sel, &WKDownload, *mut AnyObject, *mut AnyObject);

/// wry's own methods, behind ours.
static WRY_DECIDES: OnceLock<Decide> = OnceLock::new();
static WRY_TAKES_ACTION: OnceLock<Became> = OnceLock::new();
static WRY_TAKES_ANSWER: OnceLock<Became> = OnceLock::new();
static WRY_DOWNLOAD_DONE: OnceLock<DownloadDone> = OnceLock::new();
static WRY_DOWNLOAD_FAILED: OnceLock<DownloadFailed> = OnceLock::new();

/// Add the methods. WebKit asks a delegate which ones it has only when a view gets it, so this
/// comes before the views of the tabs. The delegate of the top bar is of the same class.
pub fn extend_delegate(chrome: &WebView) {
    static ADDED: Once = Once::new();
    ADDED.call_once(|| {
        let view = chrome.webview();
        // SAFETY: a property of `WKWebView`, read on the main thread.
        let delegate: Option<Retained<AnyObject>> = unsafe { msg_send![&*view, navigationDelegate] };
        let Some(delegate) = delegate else {
            tracing::warn!("pages that fail to load cannot be told: no navigation delegate");
            return;
        };
        let class = std::ptr::from_ref::<AnyClass>(delegate.class()).cast_mut();
        // SAFETY: the functions have the signatures that their type strings describe, and WebKit
        // calls them on the main thread with live objects. The navigation, which can be null, is
        // not used.
        let added = unsafe {
            let started = std::mem::transmute::<Started, Imp>(load_started);
            let failed = std::mem::transmute::<Failed, Imp>(load_failed);
            [
                class_addMethod(class, sel!(webView:didStartProvisionalNavigation:), started, c"v@:@@".as_ptr()),
                class_addMethod(
                    class,
                    sel!(webView:didFailProvisionalNavigation:withError:),
                    failed,
                    c"v@:@@@".as_ptr(),
                ),
                class_addMethod(class, sel!(webView:didFailNavigation:withError:), failed, c"v@:@@@".as_ptr()),
            ]
        };
        if !added.iter().all(|added| added.as_bool()) {
            tracing::warn!("the navigation delegate has methods of its own for failed loads: {added:?}");
        }
        // SAFETY: each function has the signature that WebKit's protocol gives its method. They are
        // only called on the main thread, where this runs too, so nobody calls them in between.
        unsafe {
            put_in_front(
                delegate.class(),
                sel!(webView:decidePolicyForNavigationAction:decisionHandler:),
                std::mem::transmute::<Decide, Imp>(decide),
                |wrys| WRY_DECIDES.set(std::mem::transmute::<Imp, Decide>(wrys)).is_ok(),
            );
            put_in_front(
                delegate.class(),
                sel!(webView:navigationAction:didBecomeDownload:),
                std::mem::transmute::<Became, Imp>(action_became_download),
                |wrys| WRY_TAKES_ACTION.set(std::mem::transmute::<Imp, Became>(wrys)).is_ok(),
            );
            put_in_front(
                delegate.class(),
                sel!(webView:navigationResponse:didBecomeDownload:),
                std::mem::transmute::<Became, Imp>(answer_became_download),
                |wrys| WRY_TAKES_ANSWER.set(std::mem::transmute::<Imp, Became>(wrys)).is_ok(),
            );
        }
    });
}

/// The properties of a view that change with its address or its history.
const WATCHED: [&str; 3] = ["URL", "canGoBack", "canGoForward"];

struct Watched {
    /// Keeps the view until it is no longer observed: AppKit ends a program that forgets that.
    view: Retained<WKWebView>,
    signal: Rc<dyn Fn(TabSignal)>,
}

define_class!(
    // SAFETY: `NSObject` asks nothing of its subclasses.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Watched]
    struct Observer;

    impl Observer {
        // SAFETY: the signature that `NSKeyValueObserving` gives the method.
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn changed(&self, _: Option<&NSString>, _: Option<&AnyObject>, _: Option<&AnyObject>, _: *mut c_void) {
            (self.ivars().signal)(TabSignal::AddressChanged);
        }
    }

    // SAFETY: `NSObjectProtocol` asks nothing more than being an object.
    unsafe impl NSObjectProtocol for Observer {}
);

/// Tells about the address of a view until it is dropped.
pub struct AddressWatch(Option<Retained<Observer>>);

impl Drop for AddressWatch {
    fn drop(&mut self) {
        let Some(observer) = self.0.take() else { return };
        for key in WATCHED {
            // SAFETY: it was added for the same keys, on this thread.
            unsafe { observer.ivars().view.removeObserver_forKeyPath(&observer, &NSString::from_str(key)) };
        }
    }
}

/// Tell when a page gets another address, or another place in its history, without a load.
pub fn watch_address(view: &WebView, signal: Rc<dyn Fn(TabSignal)>) -> AddressWatch {
    let Some(main) = MainThreadMarker::new() else { return AddressWatch(None) };
    let view = view.webview();
    let view: &WKWebView = &view;
    let observer = Observer::alloc(main).set_ivars(Watched { view: view.retain(), signal });
    // SAFETY: the designated initializer of `NSObject`.
    let observer: Retained<Observer> = unsafe { msg_send![super(observer), init] };
    for key in WATCHED {
        // SAFETY: the observer implements the method, and is removed before either object goes.
        unsafe {
            view.addObserver_forKeyPath_options_context(
                &observer,
                &NSString::from_str(key),
                NSKeyValueObservingOptions::empty(),
                null_mut(),
            );
        }
    }
    AddressWatch(Some(observer))
}

/// Replace a method of `class` by `ours`, which calls the one that `keep` got.
///
/// # Safety
/// `ours` must have the signature of the method.
pub(super) unsafe fn put_in_front(class: &AnyClass, name: Sel, ours: Imp, keep: impl FnOnce(Imp) -> bool) {
    let Some(method) = class.instance_method(name) else {
        tracing::warn!("the navigation delegate has no {name:?}");
        return;
    };
    if keep(method.implementation()) {
        // SAFETY: the caller's promise.
        unsafe { method.set_implementation(ours) };
    }
}

unsafe extern "C-unwind" fn action_became_download(
    delegate: &AnyObject,
    method: Sel,
    view: &WKWebView,
    action: &AnyObject,
    download: &WKDownload,
) {
    remember_download(download);
    if let Some(wrys) = WRY_TAKES_ACTION.get() {
        // SAFETY: the arguments that WebKit gave us, on the same thread.
        unsafe { wrys(delegate, method, view, action, download) };
    }
    watch_end(download);
}

unsafe extern "C-unwind" fn answer_became_download(
    delegate: &AnyObject,
    method: Sel,
    view: &WKWebView,
    answer: &AnyObject,
    download: &WKDownload,
) {
    remember_download(download);
    if let Some(wrys) = WRY_TAKES_ANSWER.get() {
        // SAFETY: the arguments that WebKit gave us, on the same thread.
        unsafe { wrys(delegate, method, view, answer, download) };
    }
    watch_end(download);
}

/// wry gives only the address of a download that ends, and two of them can have the same one. All
/// its downloads have a delegate of one class.
fn watch_end(download: &WKDownload) {
    static WATCHING: Once = Once::new();
    // SAFETY: a property of a live object, on the main thread.
    let delegate: Option<Retained<AnyObject>> = unsafe { msg_send![download, delegate] };
    let Some(delegate) = delegate else { return };
    // SAFETY: the functions have the signatures that WebKit's protocol gives the methods, which are
    // only called on this thread. The error and the data can be null: they are only passed on.
    WATCHING.call_once(|| unsafe {
        put_in_front(
            delegate.class(),
            sel!(downloadDidFinish:),
            std::mem::transmute::<DownloadDone, Imp>(download_done),
            |wrys| WRY_DOWNLOAD_DONE.set(std::mem::transmute::<Imp, DownloadDone>(wrys)).is_ok(),
        );
        put_in_front(
            delegate.class(),
            sel!(download:didFailWithError:resumeData:),
            std::mem::transmute::<DownloadFailed, Imp>(download_failed),
            |wrys| WRY_DOWNLOAD_FAILED.set(std::mem::transmute::<Imp, DownloadFailed>(wrys)).is_ok(),
        );
    });
}

unsafe extern "C-unwind" fn download_done(delegate: &AnyObject, method: Sel, download: &WKDownload) {
    let named = named(download);
    if let Some(Err(e)) = named.as_ref().map(|(_, file)| super::quarantine(file)) {
        tracing::warn!("a download could not be marked as coming from the Internet: {e}");
    }
    ENDING.set(named.map(|(id, _)| id));
    forget_download(download, true);
    if let Some(wrys) = WRY_DOWNLOAD_DONE.get() {
        // SAFETY: the arguments that WebKit gave us, on the same thread.
        unsafe { wrys(delegate, method, download) };
    }
    ENDING.set(None);
}

unsafe extern "C-unwind" fn download_failed(
    delegate: &AnyObject,
    method: Sel,
    download: &WKDownload,
    error: *mut AnyObject,
    data: *mut AnyObject,
) {
    ENDING.set(named(download).map(|(id, _)| id));
    forget_download(download, false);
    if let Some(wrys) = WRY_DOWNLOAD_FAILED.get() {
        // SAFETY: the arguments that WebKit gave us, on the same thread.
        unsafe { wrys(delegate, method, download, error, data) };
    }
    ENDING.set(None);
}

/// The id and the place of a download.
fn named(download: &WKDownload) -> Option<(u64, PathBuf)> {
    let is_it = |of: &Weak<WKDownload>| of.load().is_some_and(|of| std::ptr::eq(&*of, download));
    DOWNLOADS.with_borrow(|list| list.iter().find(|d| is_it(&d.download))?.named.clone())
}

/// The download whose end wry is telling about right now.
pub fn ending_download() -> Option<u64> {
    ENDING.get()
}

fn remember_download(download: &WKDownload) {
    DOWNLOADS.with_borrow_mut(|list| {
        list.retain(|d| d.download.load().is_some());
        list.push(Running { download: Weak::new(download), named: None, progress: None });
    });
}

/// The download of `url` got its place on disk and an id.
pub fn name_download(url: &str, id: u64, path: PathBuf, progress: DownloadProgressFn) {
    DOWNLOADS.with_borrow_mut(|list| {
        let asked = |d: &Running| {
            let download = d.download.load()?;
            // SAFETY: plain properties of a live object, on the main thread.
            address(&*unsafe { download.originalRequest() }?.URL()?)
        };
        if let Some(download) = list.iter_mut().find(|d| d.named.is_none() && asked(d).as_deref() == Some(url)) {
            (download.named, download.progress) = (Some((id, path)), Some(progress));
        }
    });
}

/// The bytes that a download has, and all of its bytes when the server said how many.
fn how_far(download: &WKDownload) -> (u64, Option<u64>) {
    // SAFETY: a download has an `NSProgress`, and these are plain properties of it, on the main thread.
    let (done, all): (i64, i64) = unsafe {
        let progress: Option<Retained<AnyObject>> = msg_send![download, progress];
        let Some(progress) = progress else { return (0, None) };
        (msg_send![&progress, completedUnitCount], msg_send![&progress, totalUnitCount])
    };
    (u64::try_from(done).unwrap_or_default(), u64::try_from(all).ok().filter(|&all| all > 0))
}

/// Tell how far the running downloads are. Returns when to look again.
pub fn check_downloads(now: Instant) -> Option<Instant> {
    let running: Vec<(u64, Retained<WKDownload>, DownloadProgressFn)> = DOWNLOADS.with_borrow(|list| {
        let one = |d: &Running| Some((d.named.as_ref()?.0, d.download.load()?, Rc::clone(d.progress.as_ref()?)));
        list.iter().filter_map(one).collect()
    });
    if running.is_empty() {
        NEXT_LOOK.set(None);
        return None;
    }
    if let Some(next) = NEXT_LOOK.get().filter(|&next| now < next) {
        return Some(next);
    }
    NEXT_LOOK.set(Some(now + LOOK_EVERY));
    for (id, download, progress) in running {
        let (done, all) = how_far(&download);
        progress(id, done, all);
    }
    NEXT_LOOK.get()
}

/// Nobody looks at this one any more. `whole`: all of its bytes came, also those after the last look.
fn forget_download(download: &WKDownload, whole: bool) {
    let is_it = |d: &Running| d.download.load().is_some_and(|of| std::ptr::eq(&*of, download));
    let found = DOWNLOADS.with_borrow_mut(|list| Some(list.swap_remove(list.iter().position(is_it)?)));
    if let (true, Some(Running { named: Some((id, _)), progress: Some(progress), .. })) = (whole, found)
        && let (_, Some(all)) = how_far(download)
    {
        progress(id, all, Some(all));
    }
}

/// Stop a download, and remove what it wrote so far.
pub fn cancel_download(id: u64) {
    let found = DOWNLOADS.with_borrow_mut(|list| {
        let at = list.iter().position(|d| d.named.as_ref().is_some_and(|(of, _)| *of == id))?;
        let running = list.swap_remove(at);
        Some((running.download.load()?, running.named?.1))
    });
    if let Some((download, path)) = found {
        let stopped = RcBlock::new(move |_: *mut NSData| drop(std::fs::remove_file(&path)));
        // SAFETY: a live object, on the main thread. WebKit keeps the block.
        unsafe { download.cancel(Some(&stopped)) };
    }
}

/// Tell about the links of this view that the person wants in a tab of their own.
pub fn watch_links(view: &WKWebView, signal: Rc<dyn Fn(TabSignal)>) {
    LINKS.with_borrow_mut(|links| {
        links.retain(|t| t.view.load().is_some());
        links.push(TabLinks { view: Weak::new(view), signal });
    });
}

unsafe extern "C-unwind" fn decide(
    delegate: &AnyObject,
    method: Sel,
    view: &WKWebView,
    action: &WKNavigationAction,
    answer: &Block<dyn Fn(WKNavigationActionPolicy)>,
) {
    if let Some(told) = own_tab(action).or_else(|| other_program(view, action)) {
        let signal = LINKS.with_borrow(|links| {
            let tab = links.iter().find(|t| t.view.load().is_some_and(|v| std::ptr::eq(&*v, view)))?;
            Some(Rc::clone(&tab.signal))
        });
        if let Some(signal) = signal {
            answer.call((WKNavigationActionPolicy::Cancel,));
            signal(told);
            return;
        }
    }
    match WRY_DECIDES.get() {
        // SAFETY: the arguments that WebKit gave us, on the same thread.
        Some(wrys) => unsafe { wrys(delegate, method, view, action, answer) },
        None => answer.call((WKNavigationActionPolicy::Cancel,)),
    }
}

/// A person was at work a moment ago.
fn is_click() -> bool {
    super::last_input().is_some_and(|at| at.elapsed() < CLICK_LOADS_WITHIN)
}

/// An address for another program. WebKit would only say that it can't show it.
fn other_program(view: &WKWebView, action: &WKNavigationAction) -> Option<TabSignal> {
    // SAFETY: plain properties of live objects, on the main thread.
    let (request, page) = unsafe { (action.request(), view.URL()) };
    let url = address(&*request.URL()?).filter(|url| prompts::outside_address(url).is_some())?;
    let address = page.and_then(|page| address(&page)).unwrap_or_default();
    let ask = Ask::Outside { url, clicked: is_click() };
    Some(TabSignal::Asks(Question { id: prompts::hold(|_| {}), address, ask }))
}

/// What a click on a link asks for, unless it is to follow it in the same tab.
fn own_tab(action: &WKNavigationAction) -> Option<TabSignal> {
    // SAFETY: plain properties of a live object, on the main thread.
    let (kind, button, keys, request) =
        unsafe { (action.navigationType(), action.buttonNumber(), action.modifierFlags(), action.request()) };
    // A page can make up a click with any key, but not the person who clicks.
    if kind != WKNavigationType::LinkActivated || !is_click() {
        return None;
    }
    let url = address(&*request.URL()?).filter(|url| super::opens_in_tab(url))?;
    let shift = keys.contains(NSEventModifierFlags::Shift);
    match LinkClick::of(button == MIDDLE_BUTTON, keys.contains(NSEventModifierFlags::Command), shift) {
        Some(click) => Some(TabSignal::OpenLink { url, click }),
        // As in the other engines: a tab on screen.
        None => shift.then_some(TabSignal::OpenTab(url)),
    }
}

/// Report the failures of this view, and forget the views that are gone.
pub fn watch(view: &WKWebView, hooks: &TabHooks) {
    TABS.with_borrow_mut(|tabs| {
        tabs.retain(|t| t.view.load().is_some());
        tabs.push(TabLoads {
            view: Weak::new(view),
            signal: Rc::clone(&hooks.signal),
            count: 0,
            tracker: LoadTracker::new(hooks.loads.clone()),
        });
    });
}

fn with_tab<T>(view: &WKWebView, f: impl FnOnce(&mut TabLoads) -> Option<T>) -> Option<T> {
    TABS.with_borrow_mut(|tabs| f(tabs.iter_mut().find(|t| t.view.load().is_some_and(|v| std::ptr::eq(&*v, view)))?))
}

fn address(url: &NSURL) -> Option<String> {
    url.absoluteString().map(|s| s.to_string())
}

unsafe extern "C-unwind" fn load_started(_: &AnyObject, _: Sel, view: &WKWebView, _navigation: *mut AnyObject) {
    // SAFETY: a live view, on the main thread.
    let url = unsafe { view.URL() }.and_then(|url| address(&url)).unwrap_or_default();
    with_tab(view, |tab| {
        tab.count += 1;
        tab.tracker.started(tab.count, &url);
        Some(())
    });
}

unsafe extern "C-unwind" fn load_failed(
    _: &AnyObject,
    _: Sel,
    view: &WKWebView,
    _navigation: *mut AnyObject,
    error: &NSError,
) {
    let Some(code) = wkwebview_error_code(&error.domain().to_string(), error.code()) else { return };
    let ended = with_tab(view, |tab| {
        let (asked, load) = tab.tracker.finished(tab.count, LoadEnd::Failed)?;
        Some((Rc::clone(&tab.signal), asked, load))
    });
    let Some((signal, asked, load)) = ended else { return };
    // After a redirect, not the address that was asked for.
    let failing = error.userInfo().objectForKey(&*NSString::from_str("NSErrorFailingURLKey"));
    let url = failing.and_then(|url| address(url.downcast_ref::<NSURL>()?)).unwrap_or(asked);
    if url.starts_with("https://") || url.starts_with("http://") {
        signal(TabSignal::NavigationFailed { url, code: code.to_string(), load });
    }
}
