//! macOS: the loads of a tab that fail, and the links that the person wants in a tab of their own.
//!
//! wry's delegate tells when a page starts and ends, never that it failed. The methods it lacks
//! are added to its class, as "Copy image address" is to the class of the views. The one that
//! decides what loads only passes the address on: ours looks at the click first.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Once, OnceLock};
use std::time::Duration;

use block2::Block;
use objc2::ffi::class_addMethod;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{msg_send, sel};
use objc2_app_kit::NSEventModifierFlags;
use objc2_foundation::{NSError, NSString, NSURL};
use objc2_web_kit::{WKNavigationAction, WKNavigationActionPolicy, WKNavigationType, WKWebView};
use wry::{WebView, WebViewExtMacOS};

use super::{LinkClick, TabHooks, TabSignal};
use crate::loads::{LoadEnd, LoadTracker, wkwebview_error_code};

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

thread_local! {
    static TABS: RefCell<Vec<TabLoads>> = const { RefCell::new(Vec::new()) };
    static LINKS: RefCell<Vec<TabLinks>> = const { RefCell::new(Vec::new()) };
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

/// wry's own answer to what may load.
static WRY_DECIDES: OnceLock<Decide> = OnceLock::new();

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
        let decides = sel!(webView:decidePolicyForNavigationAction:decisionHandler:);
        let Some(method) = delegate.class().instance_method(decides) else {
            tracing::warn!("links cannot open in tabs of their own: the navigation delegate does not decide");
            return;
        };
        // SAFETY: both functions have the signature that WebKit's protocol gives the method. It is
        // only called on the main thread, where this runs too, so nobody calls it in between.
        unsafe {
            let wrys = std::mem::transmute::<Imp, Decide>(method.implementation());
            if WRY_DECIDES.set(wrys).is_ok() {
                method.set_implementation(std::mem::transmute::<Decide, Imp>(decide));
            }
        }
    });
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
    if let Some(own_tab) = own_tab(action) {
        let signal = LINKS.with_borrow(|links| {
            let tab = links.iter().find(|t| t.view.load().is_some_and(|v| std::ptr::eq(&*v, view)))?;
            Some(Rc::clone(&tab.signal))
        });
        if let Some(signal) = signal {
            answer.call((WKNavigationActionPolicy::Cancel,));
            signal(own_tab);
            return;
        }
    }
    match WRY_DECIDES.get() {
        // SAFETY: the arguments that WebKit gave us, on the same thread.
        Some(wrys) => unsafe { wrys(delegate, method, view, action, answer) },
        None => answer.call((WKNavigationActionPolicy::Cancel,)),
    }
}

/// What a click on a link asks for, unless it is to follow it in the same tab.
fn own_tab(action: &WKNavigationAction) -> Option<TabSignal> {
    // SAFETY: plain properties of a live object, on the main thread.
    let (kind, button, keys, request) =
        unsafe { (action.navigationType(), action.buttonNumber(), action.modifierFlags(), action.request()) };
    // A page can make up a click with any key, but not the person who clicks.
    let clicked = super::last_input().is_some_and(|at| at.elapsed() < CLICK_LOADS_WITHIN);
    if kind != WKNavigationType::LinkActivated || !clicked {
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
