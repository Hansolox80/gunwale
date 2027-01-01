//! macOS: the windows that a site opens with a size, to sign in for example.
//!
//! WebKit leaves the window to the program. `wry` has a simple one, but it stays when its page closes it,
//! doesn't say which site it shows, and its page would speak with the voice of the tab. In this one the
//! view is still one of `wry`, so that files, downloads and permissions are as in a tab.

use std::cell::RefCell;
use std::ptr::{NonNull, from_ref};
use std::rc::Rc;
use std::sync::Once;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::ffi::class_addMethod;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, msg_send, sel};
use objc2_app_kit::{
    NSAppearanceCustomization, NSBackingStoreType, NSView, NSWindow, NSWindowStyleMask, NSWindowWillCloseNotification,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSPoint, NSRect, NSSize, NSString};
use objc2_web_kit::{WKUserContentController, WKWebView};
use wry::raw_window_handle::{AppKitWindowHandle, HandleError, HasWindowHandle, RawWindowHandle, WindowHandle};
use wry::{
    NewWindowFeatures, NewWindowResponse, PageLoadEvent, WebView, WebViewBuilder, WebViewBuilderExtMacos,
    WebViewExtMacOS,
};

use crate::navigation::window_title;

struct Popup {
    view: WebView,
    window: Retained<NSWindow>,
    /// The window of the browser that it ends with.
    owner: Weak<NSWindow>,
    /// Tells when it closes.
    watch: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl Drop for Popup {
    fn drop(&mut self) {
        let watch: &AnyObject = (*self.watch).as_ref();
        // SAFETY: what the center gave us for this window.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(watch) };
    }
}

thread_local! {
    static POPUPS: RefCell<Vec<Popup>> = const { RefCell::new(Vec::new()) };
}

/// The place of a window that its page goes to.
struct Inside(Retained<NSView>);

impl HasWindowHandle for Inside {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let view = NonNull::from(&*self.0).cast();
        // SAFETY: the view lives as long as this does.
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::AppKit(AppKitWindowHandle::new(view))) })
    }
}

/// The window for a page that asked for one of its own. `rules` gives the view what a tab has.
pub fn open_popup(
    url: &str,
    features: &NewWindowFeatures,
    rules: impl FnOnce(WebViewBuilder<'static>) -> WebViewBuilder<'static>,
) -> NewWindowResponse {
    let opener: &WKWebView = &features.opener.webview;
    let (Some(main), Some(above)) = (MainThreadMarker::new(), opener.window()) else { return NewWindowResponse::Deny };
    // One that a window of a site opens ends with the browser's window too.
    let owner = POPUPS.with_borrow(|all| all.iter().find(|p| p.window == above).map(|p| p.owner.clone()));
    let size = features.size.map_or((520.0, 640.0), |size| (size.width, size.height));
    let size = NSSize::new(size.0.clamp(100.0, 1600.0), size.1.clamp(100.0, 1200.0));
    let middle = above.frame();
    let corner = NSPoint::new(
        middle.origin.x + (middle.size.width - size.width) / 2.0,
        middle.origin.y + (middle.size.height - size.height) / 2.0,
    );
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;
    // SAFETY: a new window on the main thread, which only its owner here releases.
    let window = unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(main),
            NSRect::new(corner, size),
            style,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window
    };
    window.setAppearance(above.appearance().as_deref());

    let configuration = features.opener.target_configuration.clone();
    // SAFETY: plain properties of live objects, on the main thread.
    unsafe {
        // It comes with the scripts of the tab and with its ear. Those that go into every frame protect the
        // person; the others speak for the tab, and this is the page of somebody else.
        let own = WKUserContentController::new(main);
        for script in configuration.userContentController().userScripts() {
            if !script.isForMainFrameOnly() {
                own.addUserScript(&script);
            }
        }
        configuration.setUserContentController(&own);
    }

    // There is no address bar, so the title says which site it is. The address of a load that has shown
    // nothing yet would name a site next to the page of another.
    let named = Weak::from_retained(&window);
    let name = Rc::new(move |url: &str, title: &str| {
        if let Some(window) = named.load() {
            window.setTitle(&NSString::from_str(&window_title(url, title)));
        }
    });
    name(url, "");
    let address = Rc::new(RefCell::new(url.to_string()));
    let (shown, rename) = (Rc::clone(&address), Rc::clone(&name));
    let builder = WebViewBuilder::new()
        .with_webview_configuration(configuration)
        .with_on_page_load_handler(move |event, url| {
            if matches!(event, PageLoadEvent::Started) {
                rename(&url, "");
                shown.replace(url);
            }
        })
        .with_document_title_changed_handler(move |title| name(&address.borrow(), &title));
    let Some(inside) = window.contentView().map(Inside) else { return NewWindowResponse::Deny };
    let view = match rules(builder).build(&inside) {
        Ok(view) => view,
        Err(e) => {
            tracing::warn!("a site could not open its window: {e}");
            return NewWindowResponse::Deny;
        }
    };
    let webview = view.webview();
    webview.setAppearance(opener.appearance().as_deref());
    super::macos::block_as_in(opener, &view, url);

    let number = from_ref::<NSWindow>(&window) as usize;
    let closes = RcBlock::new(move |_: NonNull<NSNotification>| {
        // Not while the window and the page still tell about their end.
        DispatchQueue::main().exec_async(move || {
            let gone = POPUPS.with_borrow_mut(|all| {
                let at = all.iter().position(|p| from_ref::<NSWindow>(&p.window) as usize == number)?;
                Some(all.swap_remove(at))
            });
            drop(gone);
        });
    });
    // SAFETY: the block is only called on this thread, where the window closes.
    let watch = unsafe {
        let name = Some(NSWindowWillCloseNotification);
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(name, Some(&window), None, &closes)
    };
    window.makeKeyAndOrderFront(None);
    let owner = owner.unwrap_or_else(|| Weak::from_retained(&above));
    POPUPS.with_borrow_mut(|all| all.push(Popup { view, window, owner, watch }));
    NewWindowResponse::Create { webview: webview.into_super() }
}

/// The windows that sites opened from a window of the browser close with it.
pub fn close_popups(chrome: &WebView) -> usize {
    let Some(ending) = chrome.webview().window() else { return 0 };
    let theirs: Vec<_> = POPUPS.with_borrow(|all| {
        let is_its = |popup: &&Popup| popup.owner.load().is_some_and(|owner| owner == ending);
        all.iter().filter(is_its).map(|popup| popup.window.clone()).collect()
    });
    theirs.iter().for_each(|window| window.close());
    theirs.len()
}

/// `wry` doesn't listen when a page closes its window. WebKit asks a delegate what it knows only when a
/// view gets it, so this comes before the views of the tabs.
pub fn extend_delegate(chrome: &WebView) {
    static ADDED: Once = Once::new();
    ADDED.call_once(|| {
        let view = chrome.webview();
        // SAFETY: a property of `WKWebView`, read on the main thread.
        let delegate: Option<Retained<AnyObject>> = unsafe { msg_send![&*view, UIDelegate] };
        let Some(delegate) = delegate else { return tracing::warn!("windows of sites can't close themselves") };
        let class = from_ref::<AnyClass>(delegate.class()).cast_mut();
        let closed: unsafe extern "C-unwind" fn(&AnyObject, Sel, &WKWebView) = page_closed;
        // SAFETY: the function has the signature that its type string describes, and WebKit calls it on
        // the main thread with live objects.
        let added = unsafe {
            let closed = std::mem::transmute::<unsafe extern "C-unwind" fn(&AnyObject, Sel, &WKWebView), Imp>(closed);
            class_addMethod(class, sel!(webViewDidClose:), closed, c"v@:@".as_ptr())
        };
        if !added.as_bool() {
            tracing::warn!("the delegate of the views has a method of its own for pages that close");
        }
    });
}

unsafe extern "C-unwind" fn page_closed(_: &AnyObject, _: Sel, view: &WKWebView) {
    let window = POPUPS.with_borrow(|all| {
        let is_its = |popup: &&Popup| std::ptr::eq(from_ref(&*popup.view.webview()).cast(), from_ref(view));
        all.iter().find(is_its).map(|popup| popup.window.clone())
    });
    if let Some(window) = window {
        window.close();
    }
}
