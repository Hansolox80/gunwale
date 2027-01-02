//! A graphics card that GTK takes for one without OpenGL.
//!
//! On Wayland, GTK 3 asks the driver for pixel formats and doesn't say with which OpenGL it will draw.
//! EGL has an answer for a question without that: formats for OpenGL ES 1. Mesa 26 has none for some
//! cards (a Raspberry Pi 4 has 20 for OpenGL and ES 2, and 0 for ES 1), so GTK says "No available
//! configurations for the given pixel format", and WebKit, which asks GTK first, draws every page
//! with the processor. So where the answer is "none", the question is asked again with what GTK left out.

use std::ffi::{c_char, c_int, c_uint, c_void};

type Choose = unsafe extern "C" fn(*mut c_void, *const c_int, *mut *mut c_void, c_int, *mut c_int) -> c_uint;

const EGL_NONE: c_int = 0x3038;
const EGL_RENDERABLE_TYPE: c_int = 0x3040;
const EGL_OPENGL_ES2_BIT: c_int = 0x0004;
const EGL_OPENGL_BIT: c_int = 0x0008;
/// GTK draws with desktop OpenGL, and with ES only when the person asks for it (`GDK_GL=gles`).
const DRAWS_WITH: [c_int; 3] = [EGL_OPENGL_BIT | EGL_OPENGL_ES2_BIT, EGL_OPENGL_BIT, EGL_OPENGL_ES2_BIT];
/// More than any question of GTK or WebKit has. A longer one is left as it is.
const LONGEST: usize = 64;

const RTLD_LAZY: c_int = 1;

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
        }
    }
}

/// The function of the driver itself. Not what libepoxy's pointer held before: that is a piece of code
/// that looks for the function once and then calls what the pointer holds, which is [`choose`].
fn of_the_driver() -> Option<Choose> {
    // SAFETY: libepoxy opens the same library by the same name, and never closes it.
    unsafe {
        let library = dlopen(c"libEGL.so.1".as_ptr(), RTLD_LAZY);
        if library.is_null() {
            return None;
        }
        let found = dlsym(library, c"eglChooseConfig".as_ptr());
        (!found.is_null()).then(|| std::mem::transmute::<*mut c_void, Choose>(found))
    }
}

unsafe extern "C" fn choose(
    display: *mut c_void,
    asked: *const c_int,
    configs: *mut *mut c_void,
    size: c_int,
    count: *mut c_int,
) -> c_uint {
    const EGL_FALSE: c_uint = 0;
    let Some(driver) = of_the_driver() else { return EGL_FALSE };
    // SAFETY: what the caller gave goes on as it came, and the longer lists live until the call ends.
    unsafe {
        let answer = driver(display, asked, configs, size, count);
        if answer == EGL_FALSE || count.is_null() || *count > 0 {
            return answer;
        }
        for api in DRAWS_WITH {
            let Some(whole) = with_renderable(asked, api) else { break };
            let again = driver(display, whole.as_ptr(), configs, size, count);
            if again != EGL_FALSE && *count > 0 {
                return again;
            }
        }
        *count = 0;
        answer
    }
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

    const EGL_ALPHA_SIZE: c_int = 0x3021;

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
