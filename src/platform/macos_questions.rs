//! What a page asks the person through WKWebView, answered in our own panel. `wry` answers nothing but the
//! camera and the microphone, with a question of WebKit: a message of a page never showed, a "confirm" was
//! always "no", and a server that wants a password got none.
//!
//! WebKit gives pages here no notifications and no location, and asks with a small "Paste" of its own before
//! one reads what was copied. A window that a site opened has no panel: there it is as `wry` leaves it.

use std::cell::RefCell;
use std::ptr::{from_ref, null_mut};
use std::rc::Rc;
use std::sync::{Once, OnceLock};

use block2::Block;
use objc2::ffi::class_addMethod;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::{msg_send, sel};
use objc2_foundation::{
    NSString, NSURLAuthenticationChallenge, NSURLAuthenticationMethodDefault, NSURLAuthenticationMethodHTTPBasic,
    NSURLAuthenticationMethodHTTPDigest, NSURLAuthenticationMethodNTLM, NSURLCredential, NSURLCredentialPersistence,
    NSURLSessionAuthChallengeDisposition as Disposition,
};
use objc2_web_kit::{WKFrameInfo, WKMediaCaptureType, WKPermissionDecision, WKSecurityOrigin, WKWebView};
use wry::{WebView, WebViewExtMacOS};

use super::macos_loads::put_in_front;
use super::{PrivacyRequestPolicy, TabHooks, TabSignal};
use crate::dialogs::MESSAGE_LIMIT;
use crate::prompts::{self, Ask, Question, Reply, Right};
use crate::tabs::cut;

struct Tab {
    view: Weak<WKWebView>,
    signal: Rc<dyn Fn(TabSignal)>,
    policy: Rc<dyn Fn() -> PrivacyRequestPolicy>,
}

thread_local! {
    static TABS: RefCell<Vec<Tab>> = const { RefCell::new(Vec::new()) };
}

type Alert = unsafe extern "C-unwind" fn(&AnyObject, Sel, &WKWebView, &NSString, &WKFrameInfo, &Block<dyn Fn()>);
type Confirm = unsafe extern "C-unwind" fn(&AnyObject, Sel, &WKWebView, &NSString, &WKFrameInfo, &Block<dyn Fn(Bool)>);
type Prompt = unsafe extern "C-unwind" fn(
    &AnyObject,
    Sel,
    &WKWebView,
    &NSString,
    Option<&NSString>,
    &WKFrameInfo,
    &Block<dyn Fn(*mut NSString)>,
);
type Capture = unsafe extern "C-unwind" fn(
    &AnyObject,
    Sel,
    &WKWebView,
    &WKSecurityOrigin,
    &WKFrameInfo,
    WKMediaCaptureType,
    &Block<dyn Fn(WKPermissionDecision)>,
);
type SignIn = unsafe extern "C-unwind" fn(
    &AnyObject,
    Sel,
    &WKWebView,
    &NSURLAuthenticationChallenge,
    &Block<dyn Fn(Disposition, *mut NSURLCredential)>,
);

/// wry's own method, behind ours.
static WRY_CAPTURES: OnceLock<Capture> = OnceLock::new();

/// Add the methods that `wry` leaves out. WebKit asks a delegate what it knows only when a view gets it, so
/// this comes before the views of the tabs.
pub fn extend_delegates(chrome: &WebView) {
    static ADDED: Once = Once::new();
    ADDED.call_once(|| {
        let view = chrome.webview();
        // SAFETY: two properties of `WKWebView`, read on the main thread.
        let delegates: [Option<Retained<AnyObject>>; 2] =
            unsafe { [msg_send![&*view, UIDelegate], msg_send![&*view, navigationDelegate]] };
        let [Some(ui), Some(navigation)] = delegates else {
            return tracing::warn!("pages can't ask for anything: a delegate is missing");
        };
        // SAFETY: each function has the signature that WebKit's protocol gives its method and that its type
        // string describes. WebKit calls them on the main thread with live objects.
        let added = unsafe {
            let ui_class = from_ref::<AnyClass>(ui.class()).cast_mut();
            let confirm = std::mem::transmute::<Confirm, Imp>(confirm);
            put_in_front(
                ui.class(),
                sel!(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:),
                std::mem::transmute::<Capture, Imp>(capture),
                |wrys| WRY_CAPTURES.set(std::mem::transmute::<Imp, Capture>(wrys)).is_ok(),
            );
            [
                class_addMethod(
                    ui_class,
                    sel!(webView:runJavaScriptAlertPanelWithMessage:initiatedByFrame:completionHandler:),
                    std::mem::transmute::<Alert, Imp>(alert),
                    c"v@:@@@@?".as_ptr(),
                ),
                class_addMethod(
                    ui_class,
                    sel!(webView:runJavaScriptConfirmPanelWithMessage:initiatedByFrame:completionHandler:),
                    confirm,
                    c"v@:@@@@?".as_ptr(),
                ),
                class_addMethod(
                    ui_class,
                    sel!(webView:runJavaScriptTextInputPanelWithPrompt:defaultText:initiatedByFrame:completionHandler:),
                    std::mem::transmute::<Prompt, Imp>(prompt),
                    c"v@:@@@@@?".as_ptr(),
                ),
                // "Leave this page?" is in no public header. An engine without it never calls the method.
                class_addMethod(
                    ui_class,
                    sel!(_webView:runBeforeUnloadConfirmPanelWithMessage:initiatedByFrame:completionHandler:),
                    std::mem::transmute::<Confirm, Imp>(leave),
                    c"v@:@@@@?".as_ptr(),
                ),
                class_addMethod(
                    from_ref::<AnyClass>(navigation.class()).cast_mut(),
                    sel!(webView:didReceiveAuthenticationChallenge:completionHandler:),
                    std::mem::transmute::<SignIn, Imp>(sign_in),
                    c"v@:@@@?".as_ptr(),
                ),
            ]
        };
        if !added.iter().all(|added| added.as_bool()) {
            tracing::warn!("the delegates have methods of their own for questions: {added:?}");
        }
    });
}

/// For the page in a tab.
pub fn attach(view: &WKWebView, hooks: &TabHooks) {
    TABS.with_borrow_mut(|tabs| {
        tabs.retain(|t| t.view.load().is_some());
        let (signal, policy) = (Rc::clone(&hooks.signal), Rc::clone(&hooks.privacy_policy));
        tabs.push(Tab { view: Weak::new(view), signal, policy });
    });
}

fn tab_of<T>(view: &WKWebView, get: impl FnOnce(&Tab) -> T) -> Option<T> {
    TABS.with_borrow(|tabs| tabs.iter().find(|t| t.view.load().is_some_and(|v| std::ptr::eq(&*v, view))).map(get))
}

/// Ask in the panel. In a window without one the answer is "no".
fn ask(view: &WKWebView, address: String, ask: Ask, answer: impl FnOnce(Reply) + 'static) {
    match tab_of(view, |tab| Rc::clone(&tab.signal)) {
        Some(signal) => signal(TabSignal::Asks(Question { id: prompts::hold(answer), address, ask })),
        None => answer(Reply::default()),
    }
}

fn address_of(protocol: &NSString, host: &NSString, port: isize) -> String {
    let host = host.to_string();
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host };
    match port {
        1.. => format!("{protocol}://{host}:{port}"),
        _ => format!("{protocol}://{host}"),
    }
}

/// Of the frame that asks.
fn origin(of: &WKSecurityOrigin) -> String {
    // SAFETY: plain properties of a live object, on the main thread.
    unsafe { address_of(&of.protocol(), &of.host(), of.port()) }
}

fn origin_of(frame: &WKFrameInfo) -> String {
    // SAFETY: a plain property of a live object, on the main thread.
    origin(&*unsafe { frame.securityOrigin() })
}

fn short(text: &NSString) -> String {
    cut(&text.to_string(), MESSAGE_LIMIT).to_string()
}

unsafe extern "C-unwind" fn alert(
    _: &AnyObject,
    _: Sel,
    view: &WKWebView,
    message: &NSString,
    frame: &WKFrameInfo,
    done: &Block<dyn Fn()>,
) {
    let done = done.copy();
    ask(view, origin_of(frame), Ask::Message(short(message)), move |_| done.call(()));
}

unsafe extern "C-unwind" fn confirm(
    _: &AnyObject,
    _: Sel,
    view: &WKWebView,
    message: &NSString,
    frame: &WKFrameInfo,
    done: &Block<dyn Fn(Bool)>,
) {
    let done = done.copy();
    ask(view, origin_of(frame), Ask::Confirm(short(message)), move |reply| done.call((Bool::new(reply.yes),)));
}

unsafe extern "C-unwind" fn leave(
    _: &AnyObject,
    _: Sel,
    view: &WKWebView,
    _: &NSString,
    frame: &WKFrameInfo,
    done: &Block<dyn Fn(Bool)>,
) {
    if tab_of(view, |_| ()).is_none() {
        // Without this method WebKit leaves the page.
        return done.call((Bool::YES,));
    }
    let done = done.copy();
    ask(view, origin_of(frame), Ask::Leave, move |reply| done.call((Bool::new(reply.yes),)));
}

unsafe extern "C-unwind" fn prompt(
    _: &AnyObject,
    _: Sel,
    view: &WKWebView,
    message: &NSString,
    text: Option<&NSString>,
    frame: &WKFrameInfo,
    done: &Block<dyn Fn(*mut NSString)>,
) {
    let done = done.copy();
    let what = Ask::Input { message: short(message), text: text.map(ToString::to_string).unwrap_or_default() };
    ask(view, origin_of(frame), what, move |reply| {
        let written = reply.yes.then(|| NSString::from_str(&reply.text));
        done.call((written.as_ref().map_or(null_mut(), |text| Retained::as_ptr(text).cast_mut()),));
    });
}

unsafe extern "C-unwind" fn capture(
    delegate: &AnyObject,
    method: Sel,
    view: &WKWebView,
    from: &WKSecurityOrigin,
    frame: &WKFrameInfo,
    kind: WKMediaCaptureType,
    done: &Block<dyn Fn(WKPermissionDecision)>,
) {
    let rights = match kind {
        WKMediaCaptureType::Camera => vec![Right::Camera],
        WKMediaCaptureType::Microphone => vec![Right::Microphone],
        _ => vec![Right::Camera, Right::Microphone],
    };
    match tab_of(view, |tab| (tab.policy)().clipboard_permissions_guard) {
        Some(true) => done.call((WKPermissionDecision::Deny,)),
        Some(false) => {
            let done = done.copy();
            ask(view, origin(from), Ask::Rights(rights), move |reply| {
                done.call((if reply.yes { WKPermissionDecision::Grant } else { WKPermissionDecision::Deny },));
            });
        }
        // WebKit asks in a window of a site.
        None => match WRY_CAPTURES.get() {
            // SAFETY: the arguments that WebKit gave us, on the same thread.
            Some(wrys) => unsafe { wrys(delegate, method, view, from, frame, kind, done) },
            None => done.call((WKPermissionDecision::Deny,)),
        },
    }
}

unsafe extern "C-unwind" fn sign_in(
    _: &AnyObject,
    _: Sel,
    view: &WKWebView,
    challenge: &NSURLAuthenticationChallenge,
    done: &Block<dyn Fn(Disposition, *mut NSURLCredential)>,
) {
    let place = challenge.protectionSpace();
    let method = place.authenticationMethod();
    // SAFETY: constants of Foundation.
    let ours = unsafe {
        [
            NSURLAuthenticationMethodDefault,
            NSURLAuthenticationMethodHTTPBasic,
            NSURLAuthenticationMethodHTTPDigest,
            NSURLAuthenticationMethodNTLM,
        ]
    };
    // The certificate of a server comes here too: the system goes on deciding about that.
    if !ours.iter().any(|name| *method == **name) || tab_of(view, |_| ()).is_none() {
        return done.call((Disposition::PerformDefaultHandling, null_mut()));
    }
    let protocol = place.protocol().unwrap_or_else(|| NSString::from_str("http"));
    let address = address_of(&protocol, &place.host(), place.port());
    let realm = place.realm().map(|realm| realm.to_string()).unwrap_or_default();
    let done = done.copy();
    ask(view, address, Ask::SignIn { realm }, move |reply| {
        if !reply.yes {
            // The page of the server shows, as in the other engines.
            return done.call((Disposition::RejectProtectionSpace, null_mut()));
        }
        let (name, password) = (NSString::from_str(&reply.text), NSString::from_str(&reply.password));
        let how = NSURLCredentialPersistence::ForSession;
        let credential = NSURLCredential::credentialWithUser_password_persistence(&name, &password, how);
        done.call((Disposition::UseCredential, Retained::as_ptr(&credential).cast_mut()));
    });
}
