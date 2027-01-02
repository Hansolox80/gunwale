//! A graphics card that GTK takes for one without OpenGL.
//!
//! On Wayland, GTK 3 asks the driver for pixel formats and doesn't say with which OpenGL it will draw.
//! EGL has an answer for a question without that: formats for OpenGL ES 1. Mesa 26 has none for some
//! cards (a Raspberry Pi 4 has 20 for OpenGL and ES 2, and 0 for ES 1), so GTK says "No available
//! configurations for the given pixel format", and WebKit, which asks GTK first, draws every page
//! with the processor. So where the answer is "none", the question is asked again with what GTK left out.

use std::cell::Cell;
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use gtk::glib::gobject_ffi::{GObject, GObjectClass, g_type_class_ref};
use gtk::glib::translate::{Borrowed, IntoGlib, from_glib_borrow};
use gtk::prelude::*;
use webkit2gtk::{HardwareAccelerationPolicy, Settings, SettingsExt, WebView, WebViewExt};

type Display = *mut c_void;
type Config = *mut c_void;
type Choose = unsafe extern "C" fn(Display, *const c_int, *mut Config, c_int, *mut c_int) -> c_uint;
type Attribute = unsafe extern "C" fn(Display, Config, c_int, *mut c_int) -> c_uint;

const EGL_FALSE: c_uint = 0;
const EGL_ALPHA_SIZE: c_int = 0x3021;
const EGL_RED_SIZE: c_int = 0x3024;
const EGL_NONE: c_int = 0x3038;
const EGL_RENDERABLE_TYPE: c_int = 0x3040;
const EGL_OPENGL_ES2_BIT: c_int = 0x0004;
const EGL_OPENGL_BIT: c_int = 0x0008;
/// GTK draws with desktop OpenGL, and with ES only when the person asks for it (`GDK_GL=gles`).
const DRAWS_WITH: [c_int; 3] = [EGL_OPENGL_BIT | EGL_OPENGL_ES2_BIT, EGL_OPENGL_BIT, EGL_OPENGL_ES2_BIT];
/// More than any question of GTK or WebKit has. A longer one is left as it is.
const LONGEST: usize = 64;

const RTLD_LAZY: c_int = 1;

/// A question had to be asked again, and then had an answer: GTK alone would draw without the card here.
static HELPED: AtomicBool = AtomicBool::new(false);
/// The formats that are asked for now are those of a window without a transparent part.
static OPAQUE: AtomicBool = AtomicBool::new(false);
/// [`choose`] is asked.
static ASKED: AtomicBool = AtomicBool::new(false);
/// What the engine does at the end of making a view.
static ENDS_VIEW: OnceLock<Option<unsafe extern "C" fn(*mut GObject)>> = OnceLock::new();
thread_local!(static OURS: Cell<bool> = const { Cell::new(false) });

unsafe extern "C" {
    fn dlopen(file: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// Puts [`choose`] where GTK and WebKit call the driver: libepoxy keeps a pointer for each function.
/// Without libepoxy nothing changes. To be called before the first window, while there is one thread.
pub fn ask_with_what_gtk_leaves_out() {
    // SAFETY: the name is that of a pointer to a function with this signature, in a library that stays
    // loaded, and nobody reads it yet.
    unsafe {
        let place = dlsym(std::ptr::null_mut(), c"epoxy_eglChooseConfig".as_ptr()).cast::<Choose>();
        if !place.is_null() {
            place.write(choose);
            ASKED.store(true, Ordering::Relaxed);
        }
    }
}

/// Where the card can only be used with our help, it is for websites: the top bar is always there and our
/// pages are flat, so they stay as they were, which costs nothing at rest (the card takes some 25 MB there
/// with an empty window). To be called before each view, with whether it is one of ours.
///
/// The engine decides while it makes a view how its page will be drawn, and a page that hears of it
/// later stays empty. `wry` has no place to say it, so it is said where the engine itself would
/// take its usual settings: at the end of making a view that was given none.
pub fn next_view(ours: bool) {
    OURS.set(ours && ASKED.load(Ordering::Relaxed));
    if !OURS.get() {
        return;
    }
    ENDS_VIEW.get_or_init(|| {
        // SAFETY: GTK is there by now, and the class stays, because its reference is never given back. It is
        // the class of views alone, and views are made on this thread.
        unsafe {
            let class = g_type_class_ref(WebView::static_type().into_glib()).cast::<GObjectClass>();
            (*class).constructed.replace(end_view)
        }
    });
}

unsafe extern "C" fn end_view(view: *mut GObject) {
    if OURS.take() {
        // With the first settings of all the engine looks whether it can use the card.
        let settings = Settings::new();
        if helped() {
            // It leaves the context that it tried current, and so in memory (2.5 MB on a Raspberry Pi 4).
            gtk::gdk::GLContext::clear_current();
            settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never);
            // SAFETY: only views have this function. Borrowed: nobody holds this one yet, and it would end with us.
            let view: Borrowed<WebView> = unsafe { from_glib_borrow(view.cast::<webkit2gtk::ffi::WebKitWebView>()) };
            view.set_settings(&settings);
        }
    }
    if let Some(Some(end)) = ENDS_VIEW.get() {
        // SAFETY: the function that was in this place, with what it was called with.
        unsafe { end(view) };
    }
}

/// Whether the card is in use only because of [`choose`]. Known once the first view is there.
pub fn helped() -> bool {
    HELPED.load(Ordering::Relaxed)
}

/// Has GTK draw `window` with the card from its next picture on. WebKit does it with the first picture of
/// a page, and that is too late on Raspberry Pi OS: its desktop takes what comes from the card for
/// ordinary memory and writes it over the picture that it has of the window, so all of it becomes thin
/// stripes until the window gets another size. It looks at the format first: a window whose pictures
/// from the card are of another one, without the transparency that ours don't use, gets a new picture
/// there. `opaque` is false for a window with a frame of GTK, which has a shadow: that one has to come
/// here before anything of it was shown. Nothing happens where GTK does well without us.
pub fn draw_with_the_card(window: &impl IsA<gtk::Widget>, opaque: bool) {
    const DONE: &str = "gw-card";
    let window = window.as_ref();
    // SAFETY: only this function uses the key, always with this type.
    if !helped() || unsafe { window.data::<()>(DONE) }.is_some() {
        return;
    }
    let Some(surface) = window.window() else { return };
    OPAQUE.store(opaque, Ordering::Relaxed);
    // What counts is the context of the window itself, which GTK makes first and keeps.
    let made = surface.create_gl_context();
    OPAQUE.store(false, Ordering::Relaxed);
    if let Err(e) = made {
        tracing::warn!("a window stays without the graphics card: {e}");
        return;
    }
    // SAFETY: as above.
    unsafe { window.set_data(DONE, ()) };
    window.queue_draw();
}

/// A function of the driver itself. Not what libepoxy's pointer held before: that is a piece of code that
/// looks for the function once and then calls what the pointer holds, which is [`choose`].
///
/// # Safety
/// `F` is the type of a pointer to the function `name` of EGL.
unsafe fn of_the_driver<F>(name: &std::ffi::CStr) -> Option<F> {
    const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
    // SAFETY: libepoxy opens the same library by the same name, and never closes it.
    unsafe {
        let library = dlopen(c"libEGL.so.1".as_ptr(), RTLD_LAZY);
        if library.is_null() {
            return None;
        }
        let found = dlsym(library, name.as_ptr());
        (!found.is_null()).then(|| std::mem::transmute_copy::<*mut c_void, F>(&found))
    }
}

unsafe extern "C" fn choose(display: Display, asked: *const c_int, configs: *mut Config, size: c_int, count: *mut c_int) -> c_uint {
    // SAFETY: the type is that of the function.
    let Some(driver) = (unsafe { of_the_driver::<Choose>(c"eglChooseConfig") }) else { return EGL_FALSE };
    // SAFETY: what the caller gave goes on as it came, and the longer lists live until the call ends.
    unsafe {
        let answer = driver(display, asked, configs, size, count);
        if answer == EGL_FALSE || count.is_null() || *count > 0 {
            return answer;
        }
        for api in DRAWS_WITH {
            let Some(whole) = with_renderable(asked, api) else { break };
            if OPAQUE.load(Ordering::Relaxed) && opaque_ones(driver, display, &whole, configs, size, count) {
                return answer;
            }
            let again = driver(display, whole.as_ptr(), configs, size, count);
            if again != EGL_FALSE && *count > 0 {
                HELPED.store(true, Ordering::Relaxed);
                return again;
            }
        }
        *count = 0;
        answer
    }
}

/// Answers with the formats of `whole` that have 8 bits for a colour and none for transparency. `false`
/// when there is none.
///
/// # Safety
/// The same as for the function of EGL: `configs` is null or has room for `size`.
unsafe fn opaque_ones(driver: Choose, display: Display, whole: &[c_int], configs: *mut Config, size: c_int, count: *mut c_int) -> bool {
    let mut question = whole.to_vec();
    for pair in question.as_chunks_mut::<2>().0.iter_mut().filter(|pair| pair[0] == EGL_ALPHA_SIZE) {
        pair[1] = 0;
    }
    let mut all = [std::ptr::null_mut(); 256];
    let mut found = 0;
    // SAFETY: `all` has as much room as is said, and the type is that of the function.
    unsafe {
        let Some(attribute) = of_the_driver::<Attribute>(c"eglGetConfigAttrib") else { return false };
        if driver(display, question.as_ptr(), all.as_mut_ptr(), all.len() as c_int, &mut found) == EGL_FALSE {
            return false;
        }
        let is = |config: Config, name: c_int, bits: c_int| {
            let mut value = -1;
            attribute(display, config, name, &mut value) != EGL_FALSE && value == bits
        };
        let fitting = all.into_iter().take(usize::try_from(found).unwrap_or(0));
        let fitting: Vec<Config> = fitting.filter(|&c| is(c, EGL_RED_SIZE, 8) && is(c, EGL_ALPHA_SIZE, 0)).collect();
        let given = if configs.is_null() { fitting.len() } else { fitting.len().min(usize::try_from(size).unwrap_or(0)) };
        if given == 0 {
            return false;
        }
        if !configs.is_null() {
            std::ptr::copy_nonoverlapping(fitting.as_ptr(), configs, given);
        }
        *count = given as c_int;
    }
    true
}

/// The same question, with the kind of OpenGL. `None` when it says one already.
///
/// # Safety
/// `asked` is null or a list of pairs that ends with `EGL_NONE`.
unsafe fn with_renderable(asked: *const c_int, api: c_int) -> Option<Vec<c_int>> {
    let mut whole = vec![EGL_RENDERABLE_TYPE, api];
    for pair in 0..LONGEST {
        // SAFETY: nothing is read after the end of the list.
        let name = if asked.is_null() { EGL_NONE } else { unsafe { *asked.add(pair * 2) } };
        whole.push(name);
        match name {
            EGL_NONE => return Some(whole),
            EGL_RENDERABLE_TYPE => return None,
            _ => whole.push(unsafe { *asked.add(pair * 2 + 1) }),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_question_that_leaves_it_out_gets_the_kind_of_opengl() {
        let of_gtk = [EGL_ALPHA_SIZE, 8, EGL_NONE];
        let of_webkit = [EGL_ALPHA_SIZE, 8, EGL_RENDERABLE_TYPE, EGL_OPENGL_ES2_BIT, EGL_NONE];
        let without_end = [EGL_ALPHA_SIZE; LONGEST * 2];
        // SAFETY: two lists with an end, no list, and one that is as long as what is read of it.
        unsafe {
            let whole = with_renderable(of_gtk.as_ptr(), EGL_OPENGL_BIT);
            assert_eq!(whole.as_deref(), Some(&[EGL_RENDERABLE_TYPE, EGL_OPENGL_BIT, EGL_ALPHA_SIZE, 8, EGL_NONE][..]));
            let empty = with_renderable(std::ptr::null(), EGL_OPENGL_BIT);
            assert_eq!(empty.as_deref(), Some(&[EGL_RENDERABLE_TYPE, EGL_OPENGL_BIT, EGL_NONE][..]));
            assert_eq!(with_renderable(of_webkit.as_ptr(), EGL_OPENGL_BIT), None);
            assert_eq!(with_renderable(without_end.as_ptr(), EGL_OPENGL_BIT), None);
        }
    }
}
