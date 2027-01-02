//! macOS: WKWebView.
//!
//! Engine features used natively:
//! * **Window appearance**: `NSWindow` appearance switches dynamically between
//!   `NSAppearanceNameDarkAqua` and `NSAppearanceNameAqua` when the theme
//!   changes.
//! * **Content blocker**: the active rules are converted to WebKit's JSON
//!   format (`adblock::NativeFilter`), compiled and cached lazily via
//!   `WKContentRuleListStore::defaultStore()`, and attached/detached on each
//!   tab's `WKUserContentController` (respecting per-site pauses).
//! * **Private windows**: `with_incognito(true)` uses a non-persistent
//!   `WKWebsiteDataStore`, which all views of the window share ([`share_engine`]).
//! * **Page menu**: WebKit's own, plus "Copy image address", which only its GTK port has.
//! * **Windows of sites**: one with a size is a window of the system (`macos_popups.rs`), the others open as tabs.
//! * Downloads use wry's portable handlers; mute and audio state need private WebKit API and are not available.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::ffi::class_addMethod;
use objc2::rc::{Retained, Weak};
use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
use objc2::{AnyThread, ClassType, MainThreadMarker, MainThreadOnly, Message, msg_send, sel};
use objc2_app_kit::{
    NSAlert, NSApplication, NSApplicationActivationPolicy,
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSBitmapImageFileType,
    NSBitmapImageRep, NSColor, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType, NSImage, NSMenu,
    NSLineBreakMode, NSMenuItem, NSModalResponseOK, NSOpenPanel, NSPasteboard, NSPasteboardContentsOptions, NSPasteboardTypeString,
    NSSavePanel, NSTextField, NSUserInterfaceItemIdentification, NSView, NSWindow,
};
use objc2_core_foundation::{CFRetained, CFRunLoop, CFRunLoopSource, kCFRunLoopCommonModes};
use objc2_foundation::{
    NSArray, NSData, NSDate, NSDictionary, NSError, NSLocale, NSNumber, NSPoint, NSProcessInfo,
    NSPropertyListMutabilityOptions,
    NSPropertyListSerialization, NSRect, NSSet, NSSize, NSString, NSURL, NSUserDefaults,
};
use objc2_quartz_core::{CAGradientLayer, CATransaction};
use objc2_web_kit::{
    WKContentRuleList, WKContentRuleListStore, WKContentWorld, WKSnapshotConfiguration, WKUserContentController,
    WKUserScript, WKUserScriptInjectionTime, WKWebView, WKWebViewConfiguration, WKWebsiteDataStore,
};
use tao::dpi::{LogicalSize, PhysicalPosition};
use tao::event_loop::EventLoopWindowTarget;
use tao::platform::macos::{WindowBuilderExtMacOS, WindowExtMacOS};
use tao::window::{CursorIcon, Icon, Window, WindowBuilder};
use wry::{WebView, WebViewBuilder, WebViewBuilderExtDarwin, WebViewBuilderExtMacos, WebViewExtDarwin, WebViewExtMacOS, WryWebView};

use super::{
    ClearKinds, Cut, DownloadHooks, EngineOptions, Enough, FilesDone, MemoryDone, NativeFilterFn, PLATE, PageText, PictureDone, PrivacyRequestPolicy, TabHooks, TabSignal,
    TitlebarMetrics, WindowEventSignal, WindowThemeColors,
};
use crate::adblock::NativeFilter;
use crate::config::Paths;
use crate::drawer;
use crate::energy::PowerStatus;
use crate::keys::{self, Combo, Key};
use crate::memory::{PageMemory, Pressure};
use crate::ship_icon::{ShipIcon, Shortcuts};
use crate::timemachine::files::PageFiles;
use crate::webview::Owner;

pub const NATIVE_POPUPS: bool = false;
/// Goes with the entitlement `com.apple.developer.web-browser.public-key-credential`, which Apple gives to
/// the account of an organization on request. Without it no passkey and no security key works here.
pub const HIDE_PASSKEYS: &str = crate::page_scripts::HIDE_PASSKEYS;
pub const NATIVE_DOWNLOADS: bool = false;

/// Whether the downloads of the engine go on when their window closed, and still tell their end.
pub const DOWNLOADS_GO_ON: bool = false;
/// Without a handler, wry gives the camera and the microphone to any site.
pub const NATIVE_PERMISSIONS: bool = false;
/// The navigation handler of `wry` answers for every page.
pub const NATIVE_NAVIGATION: bool = false;
/// The engine says how a link was clicked: see [`decide_navigation`].
pub const TELLS_LINK_CLICKS: bool = true;
/// The key of the shortcuts, in texts.
pub const COMMAND_KEY: &str = "Cmd";
/// Whether the engine has to be told that the window is minimized.
pub const DRAWS_WHEN_MINIMIZED: bool = false;
/// Child NSViews cannot be re-ordered through wry; the overlay is recreated
/// instead when a newer tab view covers it.
pub const CAN_RAISE: bool = false;
/// Whether [`set_background`] can stop a page.
pub const STOPS_PAGES: bool = false;
/// Whether [`trim_page`] makes a page give memory back. WebKit does it here by itself.
pub const TRIMS_PAGES: bool = false;
/// Whether a view shows an empty area until its page, hidden and maybe suspended, draws again.
pub const SHOWS_BEFORE_DRAWING: bool = false;
/// Whether [`page_files`] gives everything the page has, whatever it is asked for.
pub const FILES_AT_ONCE: bool = true;
pub const NEW_VIEW_MIXES_KEYS: bool = false;
/// WKWebView cannot open `view-source:` addresses.
pub const VIEW_SOURCE: bool = false;
/// Ads and trackers are blocked natively through `WKContentRuleListStore`.
pub const CONTENT_BLOCKING: bool = true;
/// WebKit does not report individual blocked subresources; count via probe.
pub const BLOCK_COUNT_PROBE: bool = true;
/// macOS uses native traffic lights rather than custom window control buttons.
pub const CUSTOM_WINDOW_CONTROLS: bool = false;
/// Left titlebar padding reserved for the native macOS traffic lights (px).
pub const MACOS_TRAFFIC_LIGHTS_PAD: u32 = 72;

pub struct WebViewHost;

impl WebViewHost {
    pub fn new(_window: &Window) -> Self {
        Self
    }

    /// The pointer over the bar between two pages.
    pub fn set_split_cursor(&self, window: &Window, icon: CursorIcon) {
        window.set_cursor_icon(icon);
    }

    pub fn build<'a>(&'a self, window: &'a Window, builder: WebViewBuilder<'a>) -> wry::Result<WebView> {
        builder.build_as_child(window)
    }

    /// The view of another window comes to this one, with the page in it.
    pub fn take_in(&self, window: &Window, view: &WebView) -> wry::Result<()> {
        view.reparent(window.ns_window().cast())
    }
}

pub fn left_window(_view: &WebView, _window: &Window) {}

thread_local! {
    /// What the open sidebar takes from a view, at its left and right side, in points.
    static CUTS: RefCell<HashMap<*const WryWebView, (f64, f64)>> = RefCell::default();
}

/// Leave out a part of a view: a mask hides it, and `hit_test` leaves its clicks to the sidebar under it.
/// Beside the sidebar the mask lets a little of the dark strip through that the top bar has there.
pub fn cut(view: &WebView, cut: Cut) {
    listen_around_cuts();
    let webview = view.webview();
    let key = std::ptr::from_ref::<WryWebView>(&webview);
    let Some(layer) = webview.layer() else { return };
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    if cut == Cut::default() {
        CUTS.with_borrow_mut(|cuts| cuts.remove(&key));
        // SAFETY: taking the mask away needs nothing.
        unsafe { layer.setMask(None) };
    } else {
        let bounds = webview.bounds();
        let width = bounds.size.width.max(1.0);
        let part = |pixels: u32| f64::from(pixels) / f64::from(cut.width.max(1));
        let (left, right) = (part(cut.left), part(cut.right));
        CUTS.with_borrow_mut(|cuts| cuts.insert(key, (left * width, right * width)));
        let mut stops: Vec<(f64, f64)> = vec![(0.0, 0.0), (left.max(right), 0.0)];
        stops.extend((0..=6).map(|step| {
            let part = f64::from(step) / 6.0 * drawer::SHADE;
            (left.max(right) + part / width, 1.0 - drawer::shade(part) * 1.6)
        }));
        stops.push((1.0, 1.0));
        let mask = CAGradientLayer::new();
        mask.setFrame(bounds);
        let (start, end) = if left > 0.0 { (0.0, 1.0) } else { (1.0, 0.0) };
        mask.setStartPoint(NSPoint::new(start, 0.5));
        mask.setEndPoint(NSPoint::new(end, 0.5));
        let colors: Vec<Retained<AnyObject>> = stops
            .iter()
            .map(|(_, alpha)| {
                let color: CFRetained<_> = NSColor::colorWithWhite_alpha(0.0, *alpha).CGColor().into();
                // SAFETY: every Core Foundation object is an Objective-C object too.
                unsafe { Retained::retain(CFRetained::as_ptr(&color).as_ptr().cast::<AnyObject>()) }
            })
            .collect::<Option<_>>()
            .unwrap_or_default();
        let places: Vec<_> = stops.iter().map(|(place, _)| NSNumber::new_f64(place.min(1.0))).collect();
        // SAFETY: the colours are `CGColor` objects, as the layer wants them.
        unsafe { mask.setColors(Some(&NSArray::from_retained_slice(&colors))) };
        mask.setLocations(Some(&NSArray::from_retained_slice(&places)));
        // SAFETY: the mask belongs to no other layer.
        unsafe { layer.setMask(Some(&mask)) };
    }
    CATransaction::commit();
}

/// Whether a point of the window lies in the part of a view that the open sidebar covers.
fn is_cut(view: &WryWebView, in_window: NSPoint) -> bool {
    let Some((left, right)) = CUTS.with_borrow(|cuts| cuts.get(&std::ptr::from_ref(view)).copied()) else { return false };
    let x = view.convertPoint_fromView(in_window, None).x;
    x < left || x >= view.bounds().size.width - right
}

/// `wry`'s view answers for its whole rectangle. These are added to its class once.
fn listen_around_cuts() {
    static ADDED: std::sync::Once = std::sync::Once::new();
    ADDED.call_once(|| {
        let class = std::ptr::from_ref::<AnyClass>(WryWebView::class()).cast_mut();
        let hit: unsafe extern "C-unwind" fn(&WryWebView, Sel, NSPoint) -> *mut NSView = hit_test;
        let moved: unsafe extern "C-unwind" fn(&WryWebView, Sel, &NSEvent) = mouse_moved;
        // SAFETY: the functions have the signatures that their type strings describe, and AppKit
        // calls them on the main thread with live objects.
        unsafe {
            let hit =
                std::mem::transmute::<unsafe extern "C-unwind" fn(&WryWebView, Sel, NSPoint) -> *mut NSView, Imp>(hit);
            let moved = std::mem::transmute::<unsafe extern "C-unwind" fn(&WryWebView, Sel, &NSEvent), Imp>(moved);
            let _ = class_addMethod(class, sel!(hitTest:), hit, c"@@:{CGPoint=dd}".as_ptr());
            let _ = class_addMethod(class, sel!(mouseMoved:), moved, c"v@:@".as_ptr());
        }
    });
}

unsafe extern "C-unwind" fn hit_test(view: &WryWebView, _: Sel, point: NSPoint) -> *mut NSView {
    // SAFETY: the view above it lives as long as the view does; its coordinates are the ones of `point`.
    let in_window = unsafe { view.superview() }.map_or(point, |above| above.convertPoint_toView(point, None));
    if is_cut(view, in_window) {
        return std::ptr::null_mut();
    }
    // SAFETY: every `NSView` has this method.
    unsafe { msg_send![super(view, WKWebView::class()), hitTest: point] }
}

unsafe extern "C-unwind" fn mouse_moved(view: &WryWebView, _: Sel, event: &NSEvent) {
    if !is_cut(view, event.locationInWindow()) {
        // SAFETY: every `NSView` has this method.
        let _: () = unsafe { msg_send![super(view, WKWebView::class()), mouseMoved: event] };
    }
}

/// Call `tell` about once for each picture of the screen, for `lasts`, or until it returns false.
pub fn each_frame(_window: &Window, lasts: Duration, tell: impl Fn() -> bool + Send + 'static) {
    std::thread::spawn(move || {
        let end = Instant::now() + lasts;
        while Instant::now() < end && tell() {
            std::thread::sleep(Duration::from_millis(8));
        }
    });
}

pub fn prepare_environment(_hardware_acceleration: bool, _data_dir: &Path) {}

/// Two copies of the engine can share a profile here.
pub fn is_profile_busy(_error: &wry::Error) -> bool {
    false
}

/// Quit in the Dock and the end of the session arrive as `Event::LoopDestroyed`.
pub fn on_quit_signal(_quit: impl Fn() + 'static) {}

/// Not known, and not needed: a private window keeps its data in memory.
pub fn engine_ended(_waited: Duration) -> Option<bool> {
    None
}

/// Parts of a file that were never written cost nothing here.
pub fn allow_holes(_file: &std::fs::File) {}

/// The event loop already comes back on time.
pub fn wake_at(_when: Option<Instant>) {}

/// The languages of the person, the first one first.
pub fn system_languages() -> Vec<String> {
    NSLocale::preferredLanguages().iter().map(|name| name.to_string()).collect()
}

/// Text printed by the command line already reaches the terminal.
pub fn attach_console() {}

/// macOS needs no proof to bring the window to the front.
pub fn activation_token() -> Option<String> {
    None
}

/// The system brings the window to the desktop of the person, or takes them to it, as it is set to.
pub fn is_on_this_desktop(_window: &Window) -> bool {
    true
}

pub fn set_size(window: &Window, size: tao::dpi::PhysicalSize<u32>) {
    window.set_inner_size(size);
}

/// The first of our windows that is under the pointer, if nothing of another program lies over it.
pub fn under_pointer<'a>(mut ours: impl Iterator<Item = &'a Window>) -> Option<&'a Window> {
    let mtm = MainThreadMarker::new()?;
    let top = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(NSEvent::mouseLocation(), 0, mtm);
    ours.find(|window| {
        // SAFETY: the window lives as long as `tao`'s.
        let ns_window = unsafe { &*window.ns_window().cast::<NSWindow>() };
        ns_window.windowNumber() == top
    })
}

/// What goes with the pointer that holds a tab outside of its window.
pub struct Plate(Window);

impl Plate {
    pub fn new<T>(target: &EventLoopWindowTarget<T>, _: &Window, title: &str, colors: WindowThemeColors) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let (r, g, b) = colors.raised();
        let window = WindowBuilder::new()
            .with_decorations(false)
            .with_resizable(false)
            .with_always_on_top(true)
            .with_focused(false)
            .with_focusable(false)
            .with_visible(false)
            .with_background_color((r, g, b, 255))
            .with_inner_size(LogicalSize::new(PLATE.0, PLATE.1))
            .build(target)
            .inspect_err(|e| tracing::warn!("no plate for a dragged tab: {e}"))
            .ok()?;
        // SAFETY: the window lives as long as `tao`'s.
        let ns_window = unsafe { &*window.ns_window().cast::<NSWindow>() };
        // The question what is under the pointer goes through it.
        ns_window.setIgnoresMouseEvents(true);
        let part = |value: u8| f64::from(value) / 255.0;
        let label = NSTextField::labelWithString(&NSString::from_str(title), mtm);
        let (r, g, b) = colors.text;
        label.setTextColor(Some(&NSColor::colorWithSRGBRed_green_blue_alpha(part(r), part(g), part(b), 1.0)));
        label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        label.setFrame(NSRect::new(NSPoint::new(10.0, 8.0), NSSize::new(PLATE.0 - 20.0, 16.0)));
        ns_window.contentView()?.addSubview(&label);
        Some(Self(window))
    }

    pub fn show_at(&self, at: PhysicalPosition<f64>) {
        self.0.set_outer_position(at);
        // SAFETY: as above.
        let ns_window = unsafe { &*self.0.ns_window().cast::<NSWindow>() };
        if !ns_window.isVisible() {
            // Not `set_visible`: that one gives it the keyboard.
            ns_window.orderFrontRegardless();
        }
    }
}

pub fn raise_window(window: &Window, _activation: Option<&str>) {
    window.set_minimized(false);
    window.set_focus();
}

/// Configure an integrated transparent titlebar with native traffic lights.
pub fn configure_window_builder(wb: WindowBuilder) -> WindowBuilder {
    wb.with_titlebar_transparent(true).with_fullsize_content_view(true).with_title_hidden(true)
}

/// F1 to F20, by number.
const FUNCTION_KEYS: [u16; 20] =
    [122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111, 105, 107, 113, 106, 64, 79, 80, 90];

/// What the keys write on an American keyboard, by number. The spaces are other keys.
const AMERICAN_KEYBOARD: &str = "asdfhgzxcv bqweryt123465=97-80]ou[ip lj'k;\\,/nm.  `";

fn key_of(event: &NSEvent) -> Option<Key> {
    let code = event.keyCode();
    Some(match code {
        48 => Key::Tab,
        116 => Key::PageUp,
        121 => Key::PageDown,
        115 => Key::Home,
        119 => Key::End,
        114 => Key::Insert,
        117 => Key::Delete,
        123 => Key::Left,
        124 => Key::Right,
        125 => Key::Down,
        126 => Key::Up,
        69 => Key::Char('+'),
        78 => Key::Char('-'),
        // The digits on the right.
        82..=89 => Key::Char(char::from_digit(u32::from(code) - 82, 10)?),
        91 => Key::Char('8'),
        92 => Key::Char('9'),
        _ => {
            if let Some(at) = FUNCTION_KEYS.iter().position(|c| *c == code) {
                return Some(Key::F(at as u8 + 1));
            }
            let plain = event.charactersByApplyingModifiers(NSEventModifierFlags::empty());
            let plain = plain.and_then(|text| text.to_string().chars().next());
            return Key::on_layout(plain, AMERICAN_KEYBOARD.chars().nth(code.into()));
        }
    })
}

/// What the browser does with the keys of this event.
fn keys_pressed(event: &NSEvent) -> Option<keys::Pressed> {
    let held = event.modifierFlags();
    let has = |flag| held.contains(flag);
    keys::pressed(Combo::new(
        has(NSEventModifierFlags::Command),
        has(NSEventModifierFlags::Control),
        has(NSEventModifierFlags::Option),
        has(NSEventModifierFlags::Shift),
        key_of(event)?,
    ))
}

/// A window, who gets to know about its keys, and where it is dragged from.
struct Listener {
    window: Weak<NSWindow>,
    tell: Rc<dyn Fn(WindowEventSignal)>,
    titlebar: TitlebarMetrics,
}

impl Listener {
    fn is_of(&self, window: &NSWindow) -> bool {
        self.window.load().is_some_and(|ours| std::ptr::eq(&*ours, window))
    }
}

thread_local! {
    static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
    /// The last press of the left button: see [`start_drag_window`].
    static PRESSED: RefCell<Option<Retained<NSEvent>>> = const { RefCell::new(None) };
}

/// Watches the keys of the window for the shortcuts, before the page sees them, and when it is used.
/// Window activation and zoom come through tao events.
pub fn install_window_hooks(window: &Window, proxy_cb: Rc<dyn Fn(WindowEventSignal)>) {
    static WATCHING: std::sync::Once = std::sync::Once::new();
    let Some(mtm) = MainThreadMarker::new() else { return };
    let ptr = window.ns_window() as *const NSWindow;
    if ptr.is_null() {
        return;
    }
    // SAFETY: `ns_window()` is the live `NSWindow` owned by tao on the main thread.
    let ours = Weak::new(unsafe { &*ptr });
    LISTENERS.with_borrow_mut(|all| {
        all.retain(|one| one.window.load().is_some());
        all.push(Listener { window: ours, tell: proxy_cb, titlebar: TitlebarMetrics::default() });
    });
    WATCHING.call_once(|| watch_input(mtm));
}

/// AppKit asks once for the whole program, and until it ends.
fn watch_input(mtm: MainThreadMarker) {
    let on_key = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        // SAFETY: AppKit passes a live event for the duration of the block.
        let key = unsafe { event.as_ref() };
        let Some(window) = key.window(mtm) else { return event.as_ptr() };
        let tell = LISTENERS.with_borrow(|all| all.iter().find(|one| one.is_of(&window)).map(|one| Rc::clone(&one.tell)));
        let Some(tell) = tell else { return event.as_ptr() };
        super::note_input();
        match keys_pressed(key) {
            Some(pressed) => {
                tell(WindowEventSignal::Keys(pressed));
                std::ptr::null_mut() // nobody else gets the key
            }
            None => event.as_ptr(),
        }
    });
    let on_mouse = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        super::note_input();
        // SAFETY: AppKit passes a live event for the duration of the block.
        let click = unsafe { event.as_ref() };
        if click.r#type() == NSEventType::LeftMouseDown {
            // The second press of a double click makes the window large: the page answers it.
            let from = click.window(mtm).filter(|window| click.clickCount() == 1 && drags_from(window, click));
            // The page asks for this one too, some moves later.
            PRESSED.set(from.is_none().then(|| click.retain()));
            if let Some(window) = from {
                window.performWindowDragWithEvent(click);
            }
        }
        event.as_ptr()
    });
    let clicks = NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
    let mouse = clicks | NSEventMask::ScrollWheel;
    // SAFETY: the blocks return the event they got, or null.
    unsafe {
        let _ = NSEvent::addLocalMonitorForEventsMatchingMask_handler(mouse, &on_mouse);
        let _ = NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &on_key);
    }
}

/// The page says beforehand where the empty part of the row of tabs is: a drag from there begins with the
/// press itself and doesn't wait for the page.
pub fn set_titlebar_metrics(window: &Window, metrics: TitlebarMetrics) {
    let ptr = window.ns_window() as *const NSWindow;
    if ptr.is_null() {
        return;
    }
    // SAFETY: `ns_window()` is the live `NSWindow` owned by tao on the main thread.
    let ours = unsafe { &*ptr };
    LISTENERS.with_borrow_mut(|all| {
        if let Some(one) = all.iter_mut().find(|one| one.is_of(ours)) {
            one.titlebar = metrics;
        }
    });
}

fn drags_from(window: &NSWindow, press: &NSEvent) -> bool {
    let (at, size) = (press.locationInWindow(), window.frame().size);
    LISTENERS.with_borrow(|all| {
        all.iter().any(|one| one.is_of(window) && one.titlebar.drags_at(at.x, size.height - at.y, size.width))
    })
}

pub fn minimize_window(window: &Window) {
    window.set_minimized(true);
}

pub fn toggle_maximize_window(window: &Window) -> bool {
    let next = !window.is_maximized();
    window.set_maximized(next);
    next
}

pub fn close_window(window: &Window) {
    let ptr = window.ns_window() as *const NSWindow;
    if !ptr.is_null() {
        // SAFETY: `ns_window()` is the live `NSWindow` owned by tao on the main thread.
        let ns_window = unsafe { &*ptr };
        ns_window.performClose(None);
    }
}

/// From the empty places that [`set_titlebar_metrics`] doesn't know, beside the address bar. AppKit wants
/// the press that the drag began with: `tao` hands over the event of this moment.
pub fn start_drag_window(window: &Window) {
    let ptr = window.ns_window() as *const NSWindow;
    if let Some(press) = PRESSED.take()
        && !ptr.is_null()
    {
        // SAFETY: `ns_window()` is the live `NSWindow` owned by tao on the main thread.
        unsafe { &*ptr }.performWindowDragWithEvent(&press);
    }
}

pub fn is_window_maximized(window: &Window) -> bool {
    window.is_maximized()
}

/// From now on `script` runs at the start of every document and frame of the view, after those that
/// it has.
pub fn run_at_start(view: &WebView, script: &str) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    // SAFETY: calls on live objects, on the main thread.
    unsafe {
        let script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
            WKUserScript::alloc(mtm),
            &NSString::from_str(script),
            WKUserScriptInjectionTime::AtDocumentStart,
            false,
        );
        view.manager().addUserScript(&script);
    }
}

/// WebKit has the style that [`crate::dark_sites`] uses, and lets no page use it unless it is asked to.
pub const DARKENS_BY_ITSELF: bool = false;

pub fn darken(view: &WebView, on: bool) {
    let set = objc2::sel!(_setColorFilterEnabled:);
    // SAFETY: a live view, on the main thread. The method takes a `BOOL`, and is asked for first
    // because Apple doesn't promise it.
    unsafe {
        let preferences = view.webview().configuration().preferences();
        let known: bool = objc2::msg_send![&*preferences, respondsToSelector: set];
        if known {
            let _: () = objc2::msg_send![&*preferences, _setColorFilterEnabled: on];
        }
    }
}

/// Each view tells its own page, see [`set_page_theme`].
pub const PAGE_THEME_PER_VIEW: bool = true;

/// Tell the page of a view which colour scheme the browser uses. Without this it follows the window.
pub fn set_page_theme(view: &WebView, dark: bool) {
    view.webview().setAppearance(appearance(dark).as_deref());
}

fn appearance(dark: bool) -> Option<Retained<NSAppearance>> {
    // SAFETY: names of AppKit, constants.
    NSAppearance::appearanceNamed(unsafe { if dark { NSAppearanceNameDarkAqua } else { NSAppearanceNameAqua } })
}

/// Switch the native `NSWindow` appearance between Dark Aqua and Aqua so the
/// title bar and system surfaces match the active browser theme.
/// The Finder reads the icon out of the signed app, and a change there breaks the signature.
pub const ICON_SHORTCUTS: bool = false;

pub fn set_shortcut_icons(_data: &Path, _ship: ShipIcon) -> std::io::Result<Shortcuts> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// The icon in the Dock, for as long as the program runs. The Finder shows the one of the signed app.
pub fn set_window_icon(_window: &Window, ship: ShipIcon, _picture: impl Fn(u32) -> Option<Icon>) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let png = Some(ship).filter(|&ship| ship != ShipIcon::Classic).and_then(|ship| ship.png(256));
    let image = png.and_then(|png| NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(png)));
    // SAFETY: none gives back the icon of the app.
    unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(image.as_deref()) };
}

pub fn apply_window_theme(window: &Window, colors: WindowThemeColors) {
    let ptr = window.ns_window() as *const NSWindow;
    if ptr.is_null() {
        return;
    }
    // SAFETY: `ns_window()` is the live `NSWindow` owned by tao on the main thread.
    let ns_window = unsafe { &*ptr };
    ns_window.setAppearance(appearance(colors.dark).as_deref());
}

pub fn configure_builder(builder: WebViewBuilder<'_>, options: EngineOptions) -> WebViewBuilder<'_> {
    let builder = builder.with_incognito(options.is_private);
    match crate::profiles::here().filter(|_| !options.is_private).and_then(store_of) {
        Some(store) => builder.with_data_store_identifier(store),
        None => builder,
    }
}

/// WebKit keeps what sites store under the name of the program and not in a folder of ours, so another
/// profile needs a store with a name. macOS has those since version 14.
pub fn has_profiles() -> bool {
    objc2::available!(macos = 14.0)
}

fn store_of(profile: &str) -> Option<[u8; 16]> {
    profile.as_bytes().try_into().ok()
}

/// What sites stored in a profile that was deleted. No view of it is open.
pub fn forget_engine_store(profile: &str) {
    let Some(store) = store_of(profile).filter(|_| has_profiles()) else { return };
    WebView::remove_data_store(&store, |done| {
        if let Err(e) = done {
            tracing::warn!("the engine keeps the data of a deleted profile: {e}");
        }
    });
}

pub fn relate_to_chrome<'a>(builder: WebViewBuilder<'a>, _chrome: &WebView) -> WebViewBuilder<'a> {
    builder
}

/// Every view of a window has the store of its top bar. That makes a private window one session, in memory:
/// `wry` would give each view a store of its own, and a site would not know the person in the next tab.
/// Sites also hear which Safari has this engine ([`crate::page_scripts::safari_of_macos`]), and so does the
/// window that one opens, because it gets this configuration too.
pub fn share_engine<'a>(builder: WebViewBuilder<'a>, chrome: &WebView) -> WebViewBuilder<'a> {
    let Some(main_thread) = MainThreadMarker::new() else { return builder };
    let system = NSProcessInfo::processInfo().operatingSystemVersion();
    let safari = crate::page_scripts::safari_of_macos(system.majorVersion, system.minorVersion);
    // SAFETY: plain properties of a live view and of a new object, on the main thread.
    unsafe {
        let configuration = WKWebViewConfiguration::new(main_thread);
        configuration.setWebsiteDataStore(&chrome.webview().configuration().websiteDataStore());
        configuration.setApplicationNameForUserAgent(Some(&NSString::from_str(&safari)));
        builder.with_webview_configuration(configuration)
    }
}

/// The engine drops the tooltip together with the `title` it came from.
pub fn allow_tooltip(_view: &WebView, _allow: bool) {}

/// Stop loading, also before the first page of the view.
pub fn stop_loading(view: &WebView) {
    // SAFETY: a live view, on the main thread.
    unsafe { view.webview().stopLoading() };
}

/// What a view shows, as a PNG file. One that is not `sharp` is as small as the card of a tab.
pub fn take_picture(view: &WebView, sharp: bool, done: PictureDone) {
    let done = Cell::new(Some(done));
    let block = RcBlock::new(move |picture: *mut NSImage, _error: *mut NSError| {
        let Some(done) = done.take() else { return };
        // SAFETY: the engine passes a live picture, or null and an error.
        let pixels = unsafe { picture.as_ref() }.and_then(NSImage::TIFFRepresentation);
        let drawn = pixels.and_then(|tiff| NSBitmapImageRep::imageRepWithData(&tiff));
        // SAFETY: no properties, so none has a wrong type.
        let png = drawn.and_then(|rep| unsafe {
            rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
        });
        done(png.map(|file| file.to_vec()));
    });
    let small = (!sharp).then(|| {
        // SAFETY: a new object, on the main thread.
        let config = unsafe { WKSnapshotConfiguration::new(objc2::MainThreadMarker::new_unchecked()) };
        // SAFETY: as above; the engine reads the number.
        unsafe { config.setSnapshotWidth(Some(&NSNumber::new_u32(crate::pictures::CARD.0))) };
        config
    });
    // SAFETY: a live view, on the main thread; the engine copies the block.
    unsafe { view.webview().takeSnapshotWithConfiguration_completionHandler(small.as_deref(), &block) };
}

/// Run a script that only reads, in a world of its own.
pub fn read_page(view: &WebView, script: &'static str, done: PageText) {
    let done = Cell::new(Some(done));
    let block = RcBlock::new(move |answer: *mut AnyObject, _error: *mut NSError| {
        let Some(done) = done.take() else { return };
        // SAFETY: the engine passes a live object, or null and an error.
        let answer = unsafe { answer.as_ref() }.and_then(|a| a.downcast_ref::<NSString>());
        done(answer.map(NSString::to_string));
    });
    // SAFETY: a live view, on the main thread; the engine copies the block.
    unsafe {
        let world = WKContentWorld::worldWithName(&NSString::from_str(super::OWN_WORLD), MainThreadMarker::new_unchecked());
        view.webview().evaluateJavaScript_inFrame_inContentWorld_completionHandler(
            &NSString::from_str(script),
            None,
            &world,
            Some(&block),
        );
    }
}

/// The files of the page as WebKit has them in its memory. It only gives all of them at once.
pub fn page_files(view: &WebView, _urls: Vec<String>, done: FilesDone) -> Enough {
    let done = Rc::new(Cell::new(Some(done)));
    let enough = Rc::clone(&done);
    let block = RcBlock::new(move |archive: *mut NSData, _error: *mut NSError| {
        let Some(done) = done.take() else { return };
        // SAFETY: the engine passes a live object, or null and an error.
        let archive = unsafe { archive.as_ref() };
        done(PageFiles::Files(archive.map(files_of_archive).unwrap_or_default()));
    });
    // SAFETY: a live view, on the main thread; the engine copies the block.
    unsafe { view.webview().createWebArchiveDataWithCompletionHandler(&block) };
    Box::new(move || {
        if let Some(done) = enough.take() {
            done(PageFiles::none());
        }
    })
}

/// The files in a web archive, which is a property list.
fn files_of_archive(archive: &NSData) -> Vec<(String, Vec<u8>)> {
    // SAFETY: no format is asked for.
    let list = unsafe {
        NSPropertyListSerialization::propertyListWithData_options_format_error(archive, NSPropertyListMutabilityOptions::Immutable, std::ptr::null_mut())
    };
    let Ok(list) = list else { return Vec::new() };
    let value = |list: &AnyObject, key: &str| {
        list.downcast_ref::<NSDictionary>().and_then(|d| d.objectForKey(&NSString::from_str(key)))
    };
    let Some(files) = value(&list, "WebSubresources") else { return Vec::new() };
    let Some(files) = files.downcast_ref::<NSArray>() else { return Vec::new() };
    let mut room = crate::timemachine::files::MOST_OF_A_PAGE;
    files
        .iter()
        .filter_map(|file| {
            let url = value(&file, "WebResourceURL")?.downcast_ref::<NSString>()?.to_string();
            let data = value(&file, "WebResourceData")?;
            let data = data.downcast_ref::<NSData>()?;
            room = room.checked_sub(data.length())?;
            Some((url, data.to_vec()))
        })
        .collect()
}

/// The tab closed or went to sleep.
pub fn let_go(view: WebView) {
    drop(view);
}

/// What a view shows until its first website is there. `wry` lets the window through, which has the same colour.
pub fn before_website(theme: wry::RGBA) -> wry::RGBA {
    theme
}

/// Websites expect a white canvas: many name no colour of their own. `wry` only gives the colour beyond the end
/// of a page and leaves the page itself see-through.
pub fn website_canvas(view: &WebView) -> wry::Result<()> {
    view.set_background_color((255, 255, 255, 255))?;
    let page = view.webview();
    // SAFETY: a live view on the main thread, and the name that `wry` itself uses.
    unsafe {
        let _: () = objc2::msg_send![&*page, setValue: &*NSNumber::new_bool(true), forKey: &*NSString::from_str("drawsBackground")];
    }
    Ok(())
}

/// Ask for the first page of a view again.
pub fn load_again(view: &WebView, url: &str) -> wry::Result<()> {
    view.load_url(url)
}

pub fn open_devtools(_view: &WebView) {}

/// The page's script runs the command.
pub fn edit(_view: &WebView, _command: &str) -> bool {
    false
}

pub fn copy_text(_window: &Window, text: &str) -> bool {
    write_text(text)
}

/// As [`copy_text`], with the marks that password managers use (nspasteboard.org): the clipboard
/// history of the system and of other programs leaves it out. It stays on this computer: the system
/// gives the rest of the clipboard to the other devices of the person.
pub fn copy_secret(_window: &Window, text: &str) -> bool {
    write_secret(&NSPasteboard::generalPasteboard(), text)
}

const MARKS_OF_A_SECRET: [&str; 2] = ["org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType"];

fn write_secret(pasteboard: &NSPasteboard, text: &str) -> bool {
    pasteboard.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly);
    // SAFETY: a constant of AppKit.
    let written = pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
    written && MARKS_OF_A_SECRET.iter().all(|mark| pasteboard.setString_forType(&NSString::new(), &NSString::from_str(mark)))
}

/// Empty the clipboard if it still holds `text`.
pub fn clear_copied_text(_window: &Window, text: &str, _ending: bool) {
    let pasteboard = NSPasteboard::generalPasteboard();
    // SAFETY: a constant of AppKit.
    let current = pasteboard.stringForType(unsafe { NSPasteboardTypeString });
    if current.is_some_and(|current| current.to_string() == text) {
        pasteboard.clearContents();
    }
}

fn write_text(text: &str) -> bool {
    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    // SAFETY: a constant of AppKit.
    pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString })
}

/// The engine's own menu, which pages show here, copies images by itself.
pub fn copy_image(_view: &WebView, _url: &str, _page: &str) {}

/// The engine's own menu pastes by itself.
pub fn paste_from_menu(_view: &WebView) -> bool {
    false
}

pub fn close_page_menu() {}

pub type MenuText = Rc<dyn Fn(&str) -> String>;

thread_local! {
    static MENU_TEXT: RefCell<Option<MenuText>> = const { RefCell::new(None) };
    /// Where the menu was opened, as shares of the width and height of the page.
    static MENU_POINT: Cell<(f64, f64)> = const { Cell::new((0.0, 0.0)) };
}

/// Add "Copy image address" to the menu of the pages. AppKit asks the view before the menu
/// opens; wry's class does not answer, so the answer is added to it, once.
pub fn extend_page_menu(text: MenuText) {
    static ADDED: std::sync::Once = std::sync::Once::new();
    MENU_TEXT.with(|t| *t.borrow_mut() = Some(text));
    ADDED.call_once(|| {
        let class = std::ptr::from_ref::<AnyClass>(WryWebView::class()).cast_mut();
        let open: unsafe extern "C-unwind" fn(&WryWebView, Sel, &NSMenu, &NSEvent) = will_open_menu;
        let copy: unsafe extern "C-unwind" fn(&WryWebView, Sel, *mut AnyObject) = copy_image_address;
        // SAFETY: the functions have the signatures that their type strings describe, and AppKit
        // calls them on the main thread with live objects.
        unsafe {
            let open =
                std::mem::transmute::<unsafe extern "C-unwind" fn(&WryWebView, Sel, &NSMenu, &NSEvent), Imp>(open);
            let copy = std::mem::transmute::<unsafe extern "C-unwind" fn(&WryWebView, Sel, *mut AnyObject), Imp>(copy);
            let _ = class_addMethod(class, sel!(willOpenMenu:withEvent:), open, c"v@:@@".as_ptr());
            let _ = class_addMethod(class, sel!(copyImageAddress:), copy, c"v@:@".as_ptr());
        }
    });
}

unsafe extern "C-unwind" fn will_open_menu(view: &WryWebView, _: Sel, menu: &NSMenu, event: &NSEvent) {
    // SAFETY: every `NSView` has this method.
    let _: () = unsafe { msg_send![super(view, WKWebView::class()), willOpenMenu: menu, withEvent: event] };
    // The name WebKit gives to its "Copy Image".
    let copy_image = NSString::from_str("WKMenuItemIdentifierCopyImage");
    let Some(index) = menu.itemArray().iter().position(|item| item.identifier().is_some_and(|id| id == copy_image))
    else {
        return;
    };
    let (point, size) = (view.convertPoint_fromView(event.locationInWindow(), None), view.bounds().size);
    let y = if view.isFlipped() { point.y } else { size.height - point.y };
    MENU_POINT.set((point.x / size.width.max(1.0), y / size.height.max(1.0)));
    let title = MENU_TEXT.with_borrow(|t| t.as_ref().map(|text| text("contextMenu.copyImageUrl"))).unwrap_or_default();
    let item = NSMenuItem::new(view.mtm());
    item.setTitle(&NSString::from_str(&title));
    // SAFETY: the view answers to the action (see `extend_page_menu`) and outlives its menu.
    unsafe {
        item.setAction(Some(sel!(copyImageAddress:)));
        item.setTarget(Some(view));
    }
    menu.insertItem_atIndex(&item, index as isize + 1);
}

unsafe extern "C-unwind" fn copy_image_address(view: &WryWebView, _: Sel, _sender: *mut AnyObject) {
    let (x, y) = MENU_POINT.get();
    let done: RcBlock<dyn Fn(*mut AnyObject, *mut NSError)> = RcBlock::new(|address: *mut AnyObject, _| {
        // SAFETY: WebKit passes the result of the script, or null, for the duration of the block.
        let address = unsafe { address.as_ref() }.and_then(|a| a.downcast_ref::<NSString>()).map(ToString::to_string);
        if !address.is_some_and(|a| !a.is_empty() && write_text(&a)) {
            tracing::warn!("could not copy the address of the image");
        }
    });
    let script = NSString::from_str(&crate::page_scripts::image_address_at(x, y));
    // SAFETY: a live view and a heap block, on the main thread.
    unsafe { view.evaluateJavaScript_completionHandler(&script, Some(&done)) };
}

/// Not needed: see [`TRIMS_PAGES`].
pub fn trim_page(_view: &WebView) {}

pub fn set_background(_view: &WebView, _background: bool, _can_suspend: bool) {
    // WKWebView throttles hidden views automatically.
}

/// Not needed: see [`DRAWS_WHEN_MINIMIZED`].
pub fn set_drawn(_view: &WebView, _drawn: bool) {}

/// Not needed: see [`DRAWS_WHEN_MINIMIZED`].
pub fn trim_working_set() {}

/// How long nobody has touched the keyboard or the mouse in our windows.
pub fn since_use(_view: &WebView) -> std::time::Duration {
    super::since_input()
}

/// WebKit looks after the memory of its own processes.
pub fn give_memory_back(_chrome: &WebView) {
    release_freed_memory();
}

pub fn raise(_view: &WebView) {}

pub fn place_under(_view: &WebView, _above: &WebView) {}

/// A view that is shown again keeps its place among the others here.
pub fn top_bar_is_back(_chrome: &WebView) {}

/// How many pixels of the screen a pixel of our pages takes in `window`.
pub fn scale_of(window: &Window) -> f64 {
    window.scale_factor()
}

pub fn read_scale(_window: &Window, _chrome: &WebView) {}

pub fn open_path(path: &Path) -> bool {
    std::process::Command::new("/usr/bin/open").arg(path).spawn().is_ok()
}

/// Pointer position inside the window, in physical pixels.
pub fn pointer_in_window(window: &Window) -> Option<(f64, f64)> {
    let pointer = window.cursor_position().ok()?;
    let origin = window.inner_position().ok()?;
    Some((pointer.x - f64::from(origin.x), pointer.y - f64::from(origin.y)))
}

/// Give a view the keyboard focus.
pub fn focus_view(view: &WebView) {
    let _ = view.focus();
}

/// Whether what is typed goes to `view`, or does once its window is active again.
pub fn has_keyboard(window: &Window, view: &WebView) -> bool {
    // SAFETY: `ns_window` is the live NSWindow of our tao window, on the main thread.
    let ns_window = unsafe { &*window.ns_window().cast::<NSWindow>() };
    let first = ns_window.firstResponder().and_then(|first| first.downcast::<NSView>().ok());
    first.is_some_and(|first| first.isDescendantOf(&view.webview()))
}

/// An address that is for another program, from [`crate::prompts::outside_address`].
pub fn open_in_program(address: &str) -> bool {
    std::process::Command::new("/usr/bin/open").arg(address).spawn().is_ok()
}

/// AppKit doesn't activate a window because a view in it asks for the keyboard.
pub fn is_active(_window: &Window) -> bool {
    true
}

/// AppKit remembers which view had the keyboard and gives it back by itself.
/// Returns false when no view had it.
pub fn refocus(window: &Window) -> bool {
    // SAFETY: `ns_window` is the live NSWindow of our tao window, on the main thread.
    let ns_window = unsafe { &*window.ns_window().cast::<NSWindow>() };
    ns_window.firstResponder().is_some_and(|first| !std::ptr::addr_eq(&*first, ns_window))
}

pub fn reveal_path(path: &Path) -> bool {
    std::process::Command::new("/usr/bin/open").arg("-R").arg(path).spawn().is_ok()
}

/// The Keychain is not wired yet: the vault key stays in its private file.
pub fn keyring() -> Option<&'static dyn crate::vault::Keyring> {
    None
}

pub const ENGINE_DATABASES: &[&str] = &[];

/// Give the memory this process freed back to the system. The system only asks for it when the
/// whole Mac is short of memory.
pub fn release_freed_memory() {
    unsafe extern "C" {
        fn malloc_zone_pressure_relief(zone: *mut c_void, goal: usize) -> usize;
    }
    // SAFETY: a null zone means all of them, and a goal of zero as much as possible.
    unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
}

/// Battery and charger, read when asked.
pub fn system_power() -> PowerStatus {
    match std::process::Command::new("/usr/bin/pmset").args(["-g", "batt"]).output() {
        Ok(out) => PowerStatus::from_pmset(&String::from_utf8_lossy(&out.stdout)),
        Err(e) => {
            tracing::debug!("could not read the battery: {e}");
            PowerStatus::default()
        }
    }
}

/// IOKit reports every change: no timer.
pub const POWER_EVENTS: bool = true;

type PowerCallback = Rc<dyn Fn()>;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSNotificationCreateRunLoopSource(
        callback: extern "C" fn(*mut c_void),
        context: *mut c_void,
    ) -> Option<NonNull<CFRunLoopSource>>;
}

/// Tells when the charger or the charge changes, while it lives.
pub struct PowerWatch {
    source: Option<CFRetained<CFRunLoopSource>>,
    /// Where the callback finds what to call; the box must not move.
    _on_change: Box<PowerCallback>,
}

impl PowerWatch {
    pub fn start(_window: &Window, on_change: Rc<dyn Fn()>) -> Self {
        extern "C" fn changed(context: *mut c_void) {
            // SAFETY: the box of the watch, which removes the source before it goes away. Both
            // happen on the main thread, whose run loop makes this call.
            let on_change = unsafe { &*context.cast::<PowerCallback>() };
            on_change();
        }
        let on_change = Box::new(on_change);
        let context = std::ptr::from_ref(&*on_change).cast_mut().cast();
        // SAFETY: a "Create" function: the caller owns the source it returns.
        let source = unsafe { IOPSNotificationCreateRunLoopSource(changed, context) }
            // SAFETY: as above.
            .map(|source| unsafe { CFRetained::from_raw(source) });
        if let (Some(run_loop), Some(source)) = (CFRunLoop::main(), &source) {
            // SAFETY: the name of a mode, a constant of the system.
            run_loop.add_source(Some(source), unsafe { kCFRunLoopCommonModes });
        }
        Self { source, _on_change: on_change }
    }
}

impl Drop for PowerWatch {
    fn drop(&mut self) {
        if let Some(source) = &self.source {
            source.invalidate();
        }
    }
}

/// The mode of the system. It has a name only while it is dark.
pub fn system_prefers_dark() -> bool {
    NSUserDefaults::standardUserDefaults()
        .stringForKey(&NSString::from_str("AppleInterfaceStyle"))
        .is_some_and(|style| style.to_string().eq_ignore_ascii_case("dark"))
}

type ThemeCallback = Rc<dyn Fn()>;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFNotificationCenterGetDistributedCenter() -> *mut c_void;
    fn CFNotificationCenterAddObserver(
        center: *mut c_void,
        observer: *const c_void,
        callback: extern "C" fn(*mut c_void, *mut c_void, *const c_void, *const c_void, *const c_void),
        name: *const c_void,
        object: *const c_void,
        suspension: isize,
    );
    fn CFNotificationCenterRemoveEveryObserver(center: *mut c_void, observer: *const c_void);
}

/// Tells when the system goes from light to dark, or back, while it lives.
pub struct ThemeWatch {
    /// Its address is the name of the observer; the box must not move.
    on_change: Box<ThemeCallback>,
}

impl ThemeWatch {
    pub fn start(on_change: Rc<dyn Fn()>) -> Self {
        extern "C" fn changed(
            _center: *mut c_void,
            observer: *mut c_void,
            _name: *const c_void,
            _object: *const c_void,
            _info: *const c_void,
        ) {
            // SAFETY: the box of the watch, which takes the observer back before it goes away. Both
            // happen on the main thread, whose run loop makes this call.
            let on_change = unsafe { &*observer.cast::<ThemeCallback>() };
            on_change();
        }
        const DELIVER_IMMEDIATELY: isize = 4;
        let watch = Self { on_change: Box::new(on_change) };
        let name = NSString::from_str("AppleInterfaceThemeChangedNotification");
        // SAFETY: an NSString is a CFString, and the center copies it.
        unsafe {
            CFNotificationCenterAddObserver(
                CFNotificationCenterGetDistributedCenter(),
                watch.observer(),
                changed,
                Retained::as_ptr(&name).cast(),
                std::ptr::null(),
                DELIVER_IMMEDIATELY,
            );
        }
        watch
    }

    fn observer(&self) -> *const c_void {
        std::ptr::from_ref(&*self.on_change).cast()
    }
}

impl Drop for ThemeWatch {
    fn drop(&mut self) {
        // SAFETY: the observer that `start` added.
        unsafe { CFNotificationCenterRemoveEveryObserver(CFNotificationCenterGetDistributedCenter(), self.observer()) };
    }
}

/// Open the system folder panel. It stays above every window, so it needs none of ours.
pub fn pick_folder(_window: &Window, initial: Option<&Path>) -> Option<PathBuf> {
    MainThreadMarker::new()?;
    // SAFETY: on the main thread. The panel is missing when the system can't start it, for example
    // after an update replaced the program.
    let panel: Option<Retained<NSOpenPanel>> = unsafe { msg_send![NSOpenPanel::class(), openPanel] };
    let panel = panel?;
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setCanCreateDirectories(true);
    run_panel(&panel, initial)
}

/// Open the system save panel, which asks before it replaces a file.
pub fn pick_save_file(_window: &Window, default_dir: Option<&Path>, suggested_name: &str) -> Option<PathBuf> {
    MainThreadMarker::new()?;
    // SAFETY: as in `pick_folder`.
    let panel: Option<Retained<NSSavePanel>> = unsafe { msg_send![NSSavePanel::class(), savePanel] };
    let panel = panel?;
    panel.setCanCreateDirectories(true);
    if !suggested_name.is_empty() {
        panel.setNameFieldStringValue(&NSString::from_str(suggested_name));
    }
    run_panel(&panel, default_dir)
}

/// Show a panel and wait. `None` when the user gives up.
fn run_panel(panel: &NSSavePanel, dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(dir) = dir.filter(|p| p.exists()).and_then(Path::to_str) {
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(dir))));
    }
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    Some(PathBuf::from(panel.URL()?.path()?.to_string()))
}

pub fn window_hwnd_raw(_window: &Window) -> isize {
    0
}

pub fn pick_save_file_off_thread(
    _hwnd_raw: isize,
    _default_dir: Option<PathBuf>,
    _suggested_name: String,
) -> Option<PathBuf> {
    None
}

/// What the web process of the page takes, as the Activity Monitor counts it. WebKit has the number of
/// that process under a name that is not in its public headers, so it is asked for it first.
pub fn tab_memory(view: &WebView, _ours: bool, done: MemoryDone) {
    let web = view.webview();
    let number = objc2::sel!(_webProcessIdentifier);
    // SAFETY: a live view, on the main thread, which says that it has this method. It returns a `pid_t`.
    let process: libc::pid_t = unsafe {
        let known: bool = objc2::msg_send![&*web, respondsToSelector: number];
        if known { objc2::msg_send![&*web, _webProcessIdentifier] } else { 0 }
    };
    done(footprint_mb(process).map(|mb| PageMemory { mb, shared: false }));
}

pub(super) fn footprint_mb(process: libc::pid_t) -> Option<f32> {
    if process <= 0 {
        return None;
    }
    // SAFETY: plain numbers, for which zero is a value. The call fills the structure of this version.
    let used = unsafe {
        let mut used: libc::rusage_info_v0 = std::mem::zeroed();
        if libc::proc_pid_rusage(process, libc::RUSAGE_INFO_V0, (&raw mut used).cast()) != 0 {
            return None;
        }
        used.ri_phys_footprint
    };
    (used > 0).then_some((used as f64 / 1_048_576.0) as f32)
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
    /// One set of rules, in as many lists as WebKit's limit asks for.
    rule_lists: Vec<Retained<WKContentRuleList>>,
    /// Identifier of the rules in use or being prepared.
    wanted: Option<String>,
    tabs: Vec<MacTabEntry>,
}

impl MacFilterState {
    fn prune(&mut self) {
        self.tabs.retain(|t| t.view.load().is_some() && t.manager.load().is_some());
    }

    /// From now on the lists follow `filter_active` in this view, which is about to show `url`.
    fn watch(&mut self, view: &WebView, filter_active: Rc<dyn Fn(&str) -> bool>, url: &str) {
        self.prune();
        let entry = MacTabEntry {
            view: Weak::new(&view.webview()),
            manager: Weak::from_retained(&view.manager()),
            filter_active,
            attached: Cell::new(false),
        };
        self.apply(&entry, url);
        self.tabs.push(entry);
    }

    fn current_url(view: &WKWebView) -> String {
        // SAFETY: called on the main thread on a live WKWebView.
        unsafe { view.URL() }.and_then(|u| u.absoluteString()).map(|s| s.to_string()).unwrap_or_default()
    }

    fn apply(&self, entry: &MacTabEntry, page_url: &str) {
        if self.rule_lists.is_empty() {
            return;
        }
        let Some(manager) = entry.manager.load() else { return };
        let want = (entry.filter_active)(page_url);
        if want == entry.attached.get() {
            return;
        }
        for list in &self.rule_lists {
            // SAFETY: `manager` and `list` are live main-thread Objective-C objects.
            unsafe {
                if want {
                    manager.addContentRuleList(list);
                } else {
                    manager.removeContentRuleList(list);
                }
            }
        }
        entry.attached.set(want);
    }

    /// Swap the lists on every tab.
    fn replace(&mut self, lists: Vec<Retained<WKContentRuleList>>) {
        self.prune();
        for entry in &self.tabs {
            if entry.attached.replace(false)
                && let Some(manager) = entry.manager.load()
            {
                for old in &self.rule_lists {
                    // SAFETY: `manager` and `old` are live main-thread Objective-C objects.
                    unsafe { manager.removeContentRuleList(old) };
                }
            }
        }
        self.rule_lists = lists;
        self.apply_all();
    }

    fn apply_all(&self) {
        for entry in &self.tabs {
            let url = entry.view.load().map(|v| Self::current_url(&v)).unwrap_or_default();
            self.apply(entry, &url);
        }
    }
}

type SharedState = Rc<RefCell<MacFilterState>>;

thread_local! {
    /// The blocker of each window, for the windows that its sites open.
    static FILTERS: RefCell<Vec<std::rc::Weak<RefCell<MacFilterState>>>> = const { RefCell::new(Vec::new()) };
}

/// A window that a site opened has the blocker of the tab that it came from.
pub(super) fn block_as_in(opener: &WKWebView, view: &WebView, url: &str) {
    let filters: Vec<_> = FILTERS.with_borrow(|all| all.iter().filter_map(std::rc::Weak::upgrade).collect());
    let is_opener = |entry: &&MacTabEntry| entry.view.load().is_some_and(|view| std::ptr::eq(&*view, opener));
    for filter in filters {
        let mut state = filter.borrow_mut();
        let its = state.tabs.iter().find(is_opener).map(|entry| Rc::clone(&entry.filter_active));
        if let Some(filter_active) = its {
            return state.watch(view, filter_active, url);
        }
    }
}

/// One load, from the lookup in WebKit's store to the compiled lists.
struct RuleLoad {
    state: SharedState,
    store: Retained<WKContentRuleListStore>,
    rules: NativeFilter,
    /// What was asked for: differs from `rules.identifier` after a fallback.
    wanted: String,
    /// Lists that are ready.
    lists: Vec<Retained<WKContentRuleList>>,
    /// Lists still to compile, the last one next.
    left: Vec<String>,
}

thread_local! {
    /// Loads whose rules are being converted on another thread.
    static PENDING_LOADS: RefCell<HashMap<u64, RuleLoad>> = RefCell::default();
    static NEXT_LOAD_ID: Cell<u64> = const { Cell::new(1) };
}

impl RuleLoad {
    /// False once other settings or lists replaced these.
    fn is_current(&self) -> bool {
        self.state.borrow().wanted.as_ref() == Some(&self.wanted)
    }

    fn install(self) {
        if self.is_current() {
            if !self.lists.is_empty() {
                remove_stale_lists(&self.store, self.rules);
            }
            self.state.borrow_mut().replace(self.lists);
        }
    }

    /// Look for the list after the ones that were found.
    fn look_up(self) {
        let name = NSString::from_str(&self.rules.list_name(self.lists.len()));
        let store = self.store.clone();
        let load = Cell::new(Some(self));
        let handler: RcBlock<dyn Fn(*mut WKContentRuleList, *mut NSError)> =
            RcBlock::new(move |list: *mut WKContentRuleList, _err: *mut NSError| {
                let Some(mut load) = load.take().filter(RuleLoad::is_current) else { return };
                // SAFETY: WebKit invokes this completion block on the main thread
                // with an autoreleased (non-owning) `WKContentRuleList*` or null.
                if let Some(list) = unsafe { Retained::retain(list) } {
                    load.lists.push(list);
                    load.look_up();
                } else if load.lists.is_empty() {
                    // Cache miss (first run or updated rule list): convert and compile.
                    load.convert();
                } else {
                    tracing::debug!("{} content rule list(s) loaded from cache", load.lists.len());
                    load.install();
                }
            });
        // SAFETY: valid store, identifier and heap block on the main thread.
        unsafe { store.lookUpContentRuleListForIdentifier_completionHandler(Some(&name), Some(&*handler)) };
    }

    /// Convert the rules on a disposable thread (the full lists take a while), then compile.
    fn convert(self) {
        let rules = self.rules.clone();
        let id = NEXT_LOAD_ID.with(|n| n.replace(n.get().wrapping_add(1)));
        PENDING_LOADS.with(|m| m.borrow_mut().insert(id, self));
        let spawned = std::thread::Builder::new().name("filter-compile".into()).spawn(move || {
            let started = std::time::Instant::now();
            let lists = rules.to_lists();
            tracing::debug!("content blocker rules converted in {:?}", started.elapsed());
            DispatchQueue::main().exec_async(move || {
                let Some(mut load) = PENDING_LOADS.with(|m| m.borrow_mut().remove(&id)) else { return };
                if load.is_current() {
                    load.left = lists;
                    load.compile();
                }
            });
        });
        if let Err(e) = spawned {
            tracing::error!("the content blocker could not be prepared: {e}");
            PENDING_LOADS.with(|m| m.borrow_mut().remove(&id));
        }
    }

    /// Compile and store the lists one after the other: each needs a lot of memory for a moment.
    /// The first one comes last, so finding it later means that all of them are there.
    fn compile(mut self) {
        // Without any list there is nothing to block.
        let Some(json) = self.left.pop() else { return self.install() };
        let name = NSString::from_str(&self.rules.list_name(self.left.len()));
        let encoded = NSString::from_str(&json);
        drop(json);
        let store = self.store.clone();
        let load = Cell::new(Some(self));
        let handler: RcBlock<dyn Fn(*mut WKContentRuleList, *mut NSError)> =
            RcBlock::new(move |compiled: *mut WKContentRuleList, err: *mut NSError| {
                let Some(mut load) = load.take() else { return };
                // SAFETY: WebKit invokes this completion block on the main thread.
                if let Some(list) = unsafe { Retained::retain(compiled) } {
                    load.lists.push(list);
                    if load.left.is_empty() {
                        tracing::info!("content blocker compiled and cached, {} list(s)", load.lists.len());
                    }
                    if load.is_current() {
                        load.compile();
                    }
                    return;
                }
                // SAFETY: `err` is either null or a valid `NSError*` for the
                // duration of the completion handler.
                if let Some(err_ref) = unsafe { err.as_ref() } {
                    tracing::error!("the content blocker could not be compiled: {}", err_ref.localizedDescription());
                } else {
                    tracing::error!("the content blocker could not be compiled");
                }
                // One bad downloaded list must not leave the blocker without the built-in rules.
                if load.is_current()
                    && let Some(rules) = load.rules.without_lists()
                {
                    start_filter_load(load.state, rules, load.wanted);
                }
            });
        // SAFETY: valid store, identifier, JSON string and heap block on the main thread.
        unsafe {
            store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                Some(&name),
                Some(&encoded),
                Some(&*handler),
            );
        }
    }
}

/// Delete the lists compiled from older rules.
fn remove_stale_lists(store: &Retained<WKContentRuleListStore>, keep: NativeFilter) {
    let owner = store.clone();
    let handler: RcBlock<dyn Fn(*mut NSArray<NSString>)> = RcBlock::new(move |ids: *mut NSArray<NSString>| {
        // SAFETY: WebKit passes a valid array (or null) for the duration of the block.
        let Some(ids) = (unsafe { ids.as_ref() }) else { return };
        for id in ids {
            if !keep.owns_list(&id.to_string()) {
                let done: RcBlock<dyn Fn(*mut NSError)> = RcBlock::new(|_err: *mut NSError| {});
                // SAFETY: valid store, identifier and heap block on the main thread.
                unsafe { owner.removeContentRuleListForIdentifier_completionHandler(Some(&id), Some(&*done)) };
            }
        }
    });
    // SAFETY: valid store and heap block on the main thread.
    unsafe { store.getAvailableContentRuleListIdentifiers(Some(&*handler)) };
}

fn start_filter_load(state: SharedState, rules: NativeFilter, wanted: String) {
    let Some(mtm) = MainThreadMarker::new() else {
        tracing::warn!("content rule list load skipped: not on main thread");
        return;
    };
    // SAFETY: called on the main thread (witnessed by `mtm`).
    let store = match &rules.store_dir {
        Some(dir) => {
            let _ = crate::owner_only::create_dir(dir);
            let url = NSURL::fileURLWithPath(&NSString::from_str(&dir.to_string_lossy()));
            unsafe { WKContentRuleListStore::storeWithURL(Some(&url), mtm) }
        }
        None => unsafe { WKContentRuleListStore::defaultStore(mtm) },
    };
    let Some(store) = store else {
        tracing::warn!("WebKit gave no store for the content rules");
        return;
    };
    RuleLoad { state, store, rules, wanted, lists: Vec::new(), left: Vec::new() }.look_up();
}

/// `wry` goes on answering, except for a link that the person wants in a tab of its own.
pub fn decide_navigation(view: &WebView, _may_load: Rc<dyn Fn(&str) -> bool>, signal: Rc<dyn Fn(TabSignal)>) {
    super::macos_loads::watch_links(&view.webview(), signal);
}

pub struct Engine {
    filter: SharedState,
    rules: NativeFilterFn,
}

/// The keys come from the window: see [`install_window_hooks`].
pub fn watch_keys(_view: &WebView, _tell: Rc<dyn Fn(WindowEventSignal)>) {}
pub fn watch_scale(_chrome: &WebView, _tell: Rc<dyn Fn(WindowEventSignal)>) {}

impl Engine {
    /// The windows of a profile share the lists, so that a page can go from one to the other.
    pub fn new(
        chrome: &WebView,
        _paths: &Paths,
        _downloads: DownloadHooks,
        rules: NativeFilterFn,
        beside: Option<&Self>,
    ) -> Self {
        super::macos_loads::extend_delegate(chrome);
        super::macos_popups::extend_delegate(chrome);
        super::macos_questions::extend_delegates(chrome);
        if let Some(other) = beside {
            return Self { filter: Rc::clone(&other.filter), rules };
        }
        let filter = SharedState::default();
        FILTERS.with_borrow_mut(|all| {
            all.retain(|filter| filter.strong_count() > 0);
            all.push(Rc::downgrade(&filter));
        });
        Self { filter, rules }
    }

    /// Load the list for the current settings, unless it is the one in use.
    fn ensure_filter_loaded(&self) {
        let Some(rules) = (self.rules)() else { return };
        let mut state = self.filter.borrow_mut();
        if state.wanted.as_ref() == Some(&rules.identifier) {
            return;
        }
        let wanted = rules.identifier.clone();
        state.wanted = Some(wanted.clone());
        drop(state);
        start_filter_load(Rc::clone(&self.filter), rules, wanted);
    }

    /// Stop a download of the engine. `wry` has no way to do it.
    pub fn cancel_download(&self, id: u64) {
        super::macos_loads::cancel_download(id);
    }

    /// WebKit's menu is the system's own on macOS.
    pub fn attach_menu(&self, _view: &WebView, _signal: Rc<dyn Fn(TabSignal)>) {}

    pub fn attach_tab(&self, view: &WebView, hooks: TabHooks, _owner: Owner) {
        extend_page_menu(Rc::clone(&hooks.text));
        let wv = view.webview();
        let wk_ref: &WKWebView = &wv;
        // A page opens windows only after a click or a key. On macOS WebKit asks the program for that.
        // SAFETY: called on the main thread on a live WKWebView, whose preferences these are.
        unsafe { wk_ref.configuration().preferences().setJavaScriptCanOpenWindowsAutomatically(false) };
        super::macos_loads::watch(wk_ref, &hooks);
        super::macos_questions::attach(wk_ref, &hooks);
        let initial_url = MacFilterState::current_url(wk_ref);
        self.filter.borrow_mut().watch(view, Rc::clone(&hooks.filter_active), &initial_url);
        if (hooks.filter_active)("") || (hooks.filter_active)(&initial_url) {
            self.ensure_filter_loaded();
        }
    }

    /// WKWebView has no API to change the headers of the requests a page makes.
    pub fn set_privacy_policy(&self, _policy: PrivacyRequestPolicy) {}

    pub fn refresh_filters(&self) {
        let wanted = {
            let mut state = self.filter.borrow_mut();
            state.prune();
            state.apply_all();
            state.tabs.iter().any(|entry| {
                let url = entry.view.load().map(|v| MacFilterState::current_url(&v)).unwrap_or_default();
                (entry.filter_active)("") || (entry.filter_active)(&url)
            })
        };
        if wanted {
            self.ensure_filter_loaded();
        }
    }

    pub fn set_muted(&self, _view: &WebView, _muted: bool) {}

    /// Not through `wry`, which clears everything since the first day and doesn't wait for the end.
    pub fn clear_data(&self, chrome: &WebView, kinds: ClearKinds, done: Box<dyn FnOnce(bool) + Send>) {
        let Some(main_thread) = MainThreadMarker::new() else { return done(false) };
        // SAFETY: the store of a live web view, on the main thread.
        let (store, all) = unsafe {
            (chrome.webview().configuration().websiteDataStore(), WKWebsiteDataStore::allWebsiteDataTypes(main_thread))
        };
        let wanted: Vec<_> = all.to_vec().into_iter().filter(|kind| clears(&kind.to_string(), kinds)).collect();
        if wanted.is_empty() {
            return done(true);
        }
        let since = NSDate::dateWithTimeIntervalSince1970(kinds.since_epoch_secs.unwrap_or(0) as f64);
        let done = Cell::new(Some(done));
        let gone = RcBlock::new(move || {
            if let Some(done) = done.take() {
                done(true);
            }
        });
        // SAFETY: WebKit keeps the block until it has called it.
        unsafe {
            let wanted = NSSet::from_retained_slice(&wanted);
            store.removeDataOfTypes_modifiedSince_completionHandler(&wanted, &since, &gone);
        }
    }
}

/// Whether a kind of data, by the name that WebKit gives it, is among what the person wants to clear.
/// All that is no cache goes with the cookies: a site can know the person again by it.
fn clears(kind: &str, kinds: ClearKinds) -> bool {
    let is_cache = kind.ends_with("Cache") || kind.ends_with("ServiceWorkerRegistrations");
    kinds.everything || if is_cache { kinds.cache } else { kinds.cookies }
}

/// WebKit keeps nothing of what is typed in forms.
pub const TYPED_TEXT_FILE: Option<&str> = None;

pub fn remember_forms(_view: &WebView, _on: bool) {}

/// Whether Gatekeeper asks about a file.
pub fn is_quarantined(file: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(file) = std::ffi::CString::new(file.as_os_str().as_bytes()) else { return false };
    // SAFETY: both names are C strings; without a buffer only the size is asked for.
    let size = unsafe {
        libc::getxattr(file.as_ptr(), QUARANTINE.as_ptr(), std::ptr::null_mut(), 0, 0, libc::XATTR_NOFOLLOW)
    };
    size > 0
}

/// Mark a file as coming from the Internet, as other browsers do: Gatekeeper and XProtect then look at a
/// program before it is opened the first time. The address stays out of it. A mark that the file has
/// already, from the engine, stays as it is.
pub fn quarantine(file: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let file = std::ffi::CString::new(file.as_os_str().as_bytes())?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_secs());
    // Kind (downloaded, not looked at yet), time, program, and an id that only a list of the system needs.
    let mark = format!("0081;{now:08x};{};", crate::branding::APP_NAME);
    // SAFETY: both names are C strings, and the size is the one of the text.
    let done = unsafe {
        libc::setxattr(
            file.as_ptr(),
            QUARANTINE.as_ptr(),
            mark.as_ptr().cast(),
            mark.len(),
            0,
            libc::XATTR_CREATE | libc::XATTR_NOFOLLOW,
        )
    };
    match std::io::Error::last_os_error() {
        _ if done == 0 => Ok(()),
        e if e.raw_os_error() == Some(libc::EEXIST) => Ok(()),
        e => Err(e),
    }
}

const QUARANTINE: &std::ffi::CStr = c"com.apple.quarantine";

/// How much memory the computer still has. The system compresses memory long before it runs out and
/// says itself when it gets tight: 1 is normal, 2 a warning and 4 critical.
pub fn memory_pressure() -> Pressure {
    let (mut level, mut size) = (0i32, size_of::<i32>());
    // SAFETY: the name is a C string, and the size says how much fits in `level`.
    let answer = unsafe {
        libc::sysctlbyname(
            c"kern.memorystatus_vm_pressure_level".as_ptr(),
            (&raw mut level).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    match level {
        2 if answer == 0 => Pressure::Low,
        4 if answer == 0 => Pressure::VeryLow,
        _ => Pressure::Fine,
    }
}

/// A box with one text, for a start that ends without a window.
pub fn say(text: &str) {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
    #[allow(deprecated)] // the new one asks the other copy to give way, and it doesn't know
    app.activateIgnoringOtherApps(true);
    let alert = NSAlert::new(mtm);
    let (title, rest) = text.split_once('\n').unwrap_or((text, ""));
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(rest.trim_start()));
    alert.runModal();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copied_password_is_marked() {
        let pasteboard = NSPasteboard::pasteboardWithUniqueName();
        assert!(write_secret(&pasteboard, "secret"));
        // SAFETY: a constant of AppKit.
        let text = pasteboard.stringForType(unsafe { NSPasteboardTypeString });
        assert_eq!(text.map(|text| text.to_string()).as_deref(), Some("secret"));
        for mark in MARKS_OF_A_SECRET {
            assert!(pasteboard.stringForType(&NSString::from_str(mark)).is_some(), "{mark}");
        }
    }

    #[test]
    fn only_the_chosen_kinds_are_cleared() {
        let kinds = ["DiskCache", "FetchCache", "ServiceWorkerRegistrations", "Cookies", "LocalStorage", "SomethingNew"]
            .map(|kind| format!("WKWebsiteDataType{kind}"));
        let cleared = |chosen| kinds.each_ref().map(|kind| clears(kind, chosen));
        let cache = ClearKinds { cache: true, ..Default::default() };
        let cookies = ClearKinds { cookies: true, ..Default::default() };
        assert_eq!(cleared(cache), [true, true, true, false, false, false], "the person stays signed in");
        assert_eq!(cleared(cookies), [false, false, false, true, true, true]);
        assert_eq!(cleared(ClearKinds { history: true, forms: true, ..Default::default() }), [false; 6]);
        assert_eq!(cleared(ClearKinds { everything: true, ..Default::default() }), [true; 6]);
    }

    #[test]
    fn a_download_is_marked_once() {
        use std::os::unix::ffi::OsStrExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("instalação.dmg");
        assert!(quarantine(&file).is_err(), "it is not there");
        std::fs::write(&file, "x").unwrap();
        assert!(!is_quarantined(&file));
        let mark = || {
            let name = std::ffi::CString::new(file.as_os_str().as_bytes()).unwrap();
            let mut text = [0u8; 200];
            // SAFETY: C strings, and the size of the buffer.
            let len = unsafe {
                libc::getxattr(name.as_ptr(), QUARANTINE.as_ptr(), text.as_mut_ptr().cast(), text.len(), 0, 0)
            };
            String::from_utf8(text[..usize::try_from(len).unwrap()].to_vec()).unwrap()
        };
        quarantine(&file).unwrap();
        let first = mark();
        assert!(first.starts_with("0081;") && first.contains(crate::branding::APP_NAME), "{first}");
        quarantine(&file).unwrap();
        assert_eq!(mark(), first);
        assert!(is_quarantined(&file));
    }

    #[test]
    fn american_keys_by_number() {
        let key = |code: u16| AMERICAN_KEYBOARD.chars().nth(code.into());
        let found: String = [0, 11, 17, 18, 22, 29, 24, 27, 33, 43, 46, 47, 50].into_iter().filter_map(key).collect();
        assert_eq!(found, "abt160=-[,m.`");
        assert_eq!([10, 36, 48, 49].map(key), [Some(' '); 4]);
        assert_eq!(key(51), None);
    }
}
