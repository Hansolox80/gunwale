//! Keeps Mesa out of the web processes that don't draw with it.
//!
//! WebKit asks for an OpenGL display in every web process that starts. Without a graphics card that
//! loads Mesa and LLVM, some 13 MB of each process and most of what a waking tab reads from the
//! disk, for the few pages that use WebGL. `linux_egl.c` stands for Mesa until one of them does.
//! libEGL takes it from an environment variable, and falls back to nothing when it cannot load
//! what that names: a web process without any driver ends at once. So every doubt means no.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};

use super::linux::keep_file;

/// Where libEGL (of libglvnd) reads which drivers to load instead of the system's.
pub const DRIVERS: &str = "__EGL_VENDOR_LIBRARY_FILENAMES";
/// With any of these the person chose the drivers, or web processes that don't see the profile.
const CHOSEN_BY_THE_PERSON: [&str; 3] = [DRIVERS, "__EGL_VENDOR_LIBRARY_DIRS", "WEBKIT_FORCE_SANDBOX"];

/// Compiled from `linux_egl.c` by `build.rs`. Empty for the processors it was not made for.
const LIBRARY: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/egl.so"));

unsafe extern "C" {
    fn dlopen(file: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlclose(library: *mut c_void) -> c_int;
    fn dladdr(address: *const c_void, info: *mut DlInfo) -> c_int;
}

#[repr(C)]
struct DlInfo {
    file: *const c_char,
    base: *mut c_void,
    symbol: *const c_char,
    symbol_address: *mut c_void,
}

const RTLD_LAZY: c_int = 1;
const RTLD_NOLOAD: c_int = 4;

/// The value for [`DRIVERS`] in the web processes, or `None` for the drivers of the system.
/// `egl_function` is any function of the libEGL in use.
pub fn install(data_dir: &Path, graphics_card: bool, egl_function: *const c_void) -> Option<PathBuf> {
    let is_set = |name: &str| std::env::var_os(name).is_some();
    if !is_useful(graphics_card, is_set, glvnd_folder(egl_function).as_deref()) {
        return None;
    }
    let dir = data_dir.join("egl");
    let library = dir.join("mesa_when_used.so");
    let (list, text) = driver_list(&dir, &library)?;
    let written = keep_file(&library, LIBRARY).and_then(|()| keep_file(&list, text.as_bytes()));
    (written.is_ok() && loads(&library)).then_some(list)
}

fn is_useful(graphics_card: bool, is_set: impl Fn(&str) -> bool, glvnd_folder: Option<&Path>) -> bool {
    !graphics_card
        && !LIBRARY.is_empty()
        && !CHOSEN_BY_THE_PERSON.into_iter().any(is_set)
        // Mesa installs its driver next to libEGL. Looking for it with `dlopen` would load all of it.
        && glvnd_folder.is_some_and(|dir| dir.join("libEGL_mesa.so.0").exists())
}

/// The file that names `library` to libEGL, and its text.
fn driver_list(dir: &Path, library: &Path) -> Option<(PathBuf, String)> {
    let list = dir.join("mesa_when_used.json");
    // libEGL takes several files, with a colon between them.
    if !list.is_absolute() || list.as_os_str().as_encoded_bytes().contains(&b':') {
        return None;
    }
    let text = serde_json::json!({ "file_format_version": "1.0.0", "ICD": { "library_path": library.to_str()? } });
    Some((list, text.to_string()))
}

/// The folder of the libEGL that `function` is part of, if that one is of libglvnd: only it knows
/// about [`DRIVERS`].
fn glvnd_folder(function: *const c_void) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut info = DlInfo {
        file: std::ptr::null(),
        base: std::ptr::null_mut(),
        symbol: std::ptr::null(),
        symbol_address: std::ptr::null_mut(),
    };
    // SAFETY: `info` is written only by the call; the name lives as long as the library, which
    // stays loaded. `dlsym` also looks in the libraries that this one needs.
    unsafe {
        if function.is_null() || dladdr(function, &mut info) == 0 || info.file.is_null() {
            return None;
        }
        let library = dlopen(info.file, RTLD_LAZY | RTLD_NOLOAD);
        if library.is_null() {
            return None;
        }
        let glvnd = !dlsym(library, c"__glDispatchGetABIVersion".as_ptr()).is_null();
        dlclose(library);
        let file = Path::new(std::ffi::OsStr::from_bytes(CStr::from_ptr(info.file).to_bytes()));
        glvnd.then(|| file.parent().map(Path::to_path_buf))?
    }
}

/// Whether programs may be loaded from there at all: the profile can be on a disk that forbids it.
fn loads(library: &Path) -> bool {
    let Ok(path) = CString::new(library.as_os_str().as_encoded_bytes()) else { return false };
    // SAFETY: our own library, which does nothing when it is loaded.
    unsafe {
        let library = dlopen(path.as_ptr(), RTLD_LAZY);
        let found = !library.is_null() && !dlsym(library, c"__egl_Main".as_ptr()).is_null();
        if !library.is_null() {
            dlclose(library);
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_machine_without_a_card_that_uses_mesa_gets_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let none = |_: &str| false;
        assert!(!is_useful(false, none, Some(dir.path())), "without Mesa");
        std::fs::write(dir.path().join("libEGL_mesa.so.0"), "").unwrap();
        assert_eq!(is_useful(false, none, Some(dir.path())), !LIBRARY.is_empty());
        assert!(!is_useful(true, none, Some(dir.path())), "with a graphics card");
        assert!(!is_useful(false, none, None), "with another libEGL");
        for name in ["__EGL_VENDOR_LIBRARY_FILENAMES", "__EGL_VENDOR_LIBRARY_DIRS", "WEBKIT_FORCE_SANDBOX"] {
            assert!(!is_useful(false, |set| set == name, Some(dir.path())), "with {name}");
        }
    }

    #[test]
    fn the_list_names_the_library_whatever_its_path() {
        let dir = Path::new("/home/a \"b\" ç/egl");
        let (file, text) = driver_list(dir, &dir.join("x.so")).unwrap();
        assert_eq!(file.parent(), Some(dir));
        let json: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(json["ICD"]["library_path"], "/home/a \"b\" ç/egl/x.so");
        assert_eq!(json["file_format_version"], "1.0.0");
        for dir in ["profile/egl", "", "/home/a:b/egl"] {
            assert!(driver_list(Path::new(dir), &Path::new(dir).join("x.so")).is_none(), "{dir:?}");
        }
    }

    #[test]
    fn the_library_loads_and_refuses_an_unknown_libegl() {
        if LIBRARY.is_empty() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.so");
        assert!(!loads(&file));
        keep_file(&file, LIBRARY).unwrap();
        assert!(loads(&file));
        type Main = unsafe extern "C" fn(u32, *const c_void, *mut c_void, *mut [*const c_void; 11]) -> u32;
        let path = CString::new(file.to_str().unwrap()).unwrap();
        let mut table = [std::ptr::null(); 11];
        // SAFETY: the function has this signature and only fills the table, which is as long as
        // that of version 0.2.
        unsafe {
            let main: Main = std::mem::transmute(dlsym(dlopen(path.as_ptr(), RTLD_LAZY), c"__egl_Main".as_ptr()));
            for version in [0, 1, 1 << 16, 1 << 16 | 2] {
                assert_eq!(main(version, std::ptr::null(), std::ptr::null_mut(), &mut table), 0, "{version:#x}");
            }
            assert_eq!(main(2, std::ptr::null(), std::ptr::null_mut(), &mut table), 1);
        }
        assert!(table[..6].iter().all(|entry| !entry.is_null()) && table[6..].iter().all(|entry| entry.is_null()));
    }

    #[test]
    fn libegl_is_found_by_its_function() {
        // SAFETY: loads libEGL, as WebKitGTK does, and finds a function in it.
        let function = unsafe { dlsym(dlopen(c"libEGL.so.1".as_ptr(), RTLD_LAZY), c"eglQueryString".as_ptr()) };
        assert!(!function.is_null(), "WebKitGTK needs libEGL");
        assert!(glvnd_folder(function).is_none_or(|dir| dir.join("libEGL.so.1").exists()));
        assert_eq!(glvnd_folder(std::ptr::null()), None);
        assert_eq!(glvnd_folder(dlclose as *const c_void), None, "part of another library");
    }
}
