//! macOS: the loads of a tab that fail.
//!
//! wry's delegate tells when a page starts and ends, never that it failed. The methods it lacks
//! are added to its class, as "Copy image address" is to the class of the views.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Once;

use objc2::ffi::class_addMethod;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{msg_send, sel};
use objc2_foundation::{NSError, NSString, NSURL};
use objc2_web_kit::WKWebView;
use wry::{WebView, WebViewExtMacOS};

use super::{TabHooks, TabSignal};
use crate::loads::{LoadEnd, LoadTracker, wkwebview_error_code};

struct TabLoads {
    view: Weak<WKWebView>,
    signal: Rc<dyn Fn(TabSignal)>,
    /// WebKit has no ids for loads: count the ones that start.
    count: u64,
    tracker: LoadTracker,
}

thread_local! {
    static TABS: RefCell<Vec<TabLoads>> = const { RefCell::new(Vec::new()) };
}

type Started = unsafe extern "C-unwind" fn(&AnyObject, Sel, &WKWebView, *mut AnyObject);
type Failed = unsafe extern "C-unwind" fn(&AnyObject, Sel, &WKWebView, *mut AnyObject, &NSError);

/// Add the methods. WebKit asks a delegate which ones it has only when a view gets it, so this
/// comes before the views of the tabs. The delegate of the top bar is of the same class.
pub fn report_failures(chrome: &WebView) {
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
    });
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
    if url.starts_with("https://") {
        signal(TabSignal::HttpsUpgradeFailed { url: url.clone(), load: load.clone() });
    }
    if url.starts_with("https://") || url.starts_with("http://") {
        signal(TabSignal::NavigationFailed { url, code: code.to_string(), load });
    }
}
