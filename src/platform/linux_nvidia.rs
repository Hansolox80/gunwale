//! Windows that stay empty with NVIDIA's own driver.
//!
//! WebKit's pages ask the graphics card of the screen for a picture that they share with the window
//! (GBM). NVIDIA's drivers before 495 don't have that, and neither do newer ones without the package
//! that brings it: the card says no ("Failed to create GBM buffer"), nothing is ever drawn, and WebKit
//! doesn't look for another way. So this is found out before the engine starts.

use std::ffi::{CStr, c_char, c_int, c_uint, c_ulong, c_void};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

/// Pictures go from the page to the window in ordinary memory.
pub const IN_MEMORY: &str = "WEBKIT_DMABUF_RENDERER_FORCE_SHM";
/// With any of these the person has already said how pages are drawn.
const CHOSEN_BY_THE_PERSON: [&str; 5] = [
    IN_MEMORY,
    "WEBKIT_DISABLE_DMABUF_RENDERER",
    "WEBKIT_DISABLE_COMPOSITING_MODE",
    "WEBKIT_DMABUF_RENDERER_DISABLE_GBM",
    "WEBKIT_WEB_RENDER_DEVICE_FILE",
];

unsafe extern "C" {
    fn dlopen(file: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}
const RTLD_NOW: c_int = 2;

/// What to do when the card that draws the screen has no pictures for WebKit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instead {
    /// A second card draws the pages, and they hand their pictures over in ordinary memory.
    OtherCard,
    /// There is no other card: the same as a computer without one.
    NoCard,
}

/// `None` where the engine finds its way by itself. Without NVIDIA's driver this only looks for one
/// folder, and with a driver that is whole it looks for one more file. Every doubt means `None`.
pub fn instead_of_the_card() -> Option<Instead> {
    if CHOSEN_BY_THE_PERSON.iter().any(|name| std::env::var_os(name).is_some()) {
        return None;
    }
    let card = Card::find(Path::new("/sys"))?;
    let refuses = card.is_too_old || (!has_pictures_of_nvidia() && makes_a_picture(&card.node) == Some(false));
    if !refuses {
        None
    } else if !card.has_company {
        Some(Instead::NoCard)
    } else {
        // Where the other card draws the screen, WebKit asks that one.
        screen_is_nvidias().then_some(Instead::OtherCard)
    }
}

/// A card with NVIDIA's own driver.
#[derive(Debug, PartialEq, Eq)]
struct Card {
    /// The file through which programs draw with it.
    node: PathBuf,
    /// The driver is of before 495, the first one that has pictures for others.
    is_too_old: bool,
    /// The computer has another card, too.
    has_company: bool,
}

impl Card {
    fn find(sys: &Path) -> Option<Self> {
        if !sys.join("module/nvidia_drm").is_dir() {
            return None;
        }
        let cards = std::fs::read_dir(sys.join("class/drm")).ok()?.flatten().filter_map(|entry| {
            let name = entry.file_name();
            let driver = std::fs::read_link(entry.path().join("device/driver")).ok()?;
            let is_nvidias = driver.file_name()? == "nvidia";
            name.as_encoded_bytes().starts_with(b"renderD").then(|| (is_nvidias, Path::new("/dev/dri").join(name)))
        });
        let (nvidias, others): (Vec<_>, Vec<_>) = cards.partition(|(is_nvidias, _)| *is_nvidias);
        let version = std::fs::read_to_string(sys.join("module/nvidia/version")).unwrap_or_default();
        let major = version.split('.').next().and_then(|major| major.trim().parse::<u32>().ok());
        Some(Self {
            node: nvidias.into_iter().next()?.1,
            is_too_old: major.is_some_and(|major| major < 495),
            has_company: !others.is_empty(),
        })
    }
}

/// Whether the part of the driver that makes pictures for others is where the library looks for it.
fn has_pictures_of_nvidia() -> bool {
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
    let library = maps.lines().find_map(|line| line.find('/').map(|at| &line[at..]).filter(|path| path.contains("/libgbm.so")));
    library.and_then(|path| Path::new(path).parent()).is_some_and(|dir| dir.join("gbm/nvidia-drm_gbm.so").exists())
}

/// Asks for a very small picture. `None` when the question can't be asked.
fn makes_a_picture(node: &Path) -> Option<bool> {
    type CreateDevice = unsafe extern "C" fn(c_int) -> *mut c_void;
    type CreatePicture = unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32) -> *mut c_void;
    type Destroy = unsafe extern "C" fn(*mut c_void);
    const ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
    const FOR_DRAWING: u32 = 1 << 2;
    let file = std::fs::File::options().read(true).write(true).open(node).ok()?;
    // SAFETY: these functions have had these signatures since the first version of the library, which
    // WebKitGTK needs too and which stays loaded. The file is open until everything made with it is gone.
    unsafe {
        let [device, picture, no_picture, no_device] = functions(c"libgbm.so.1", [
            c"gbm_create_device",
            c"gbm_bo_create",
            c"gbm_bo_destroy",
            c"gbm_device_destroy",
        ])?;
        let device = std::mem::transmute::<*mut c_void, CreateDevice>(device)(file.as_raw_fd());
        if device.is_null() {
            return None;
        }
        let made = std::mem::transmute::<*mut c_void, CreatePicture>(picture)(device, 64, 64, ARGB8888, FOR_DRAWING);
        if !made.is_null() {
            std::mem::transmute::<*mut c_void, Destroy>(no_picture)(made);
        }
        std::mem::transmute::<*mut c_void, Destroy>(no_device)(device);
        Some(!made.is_null())
    }
}

/// Whether NVIDIA's driver draws the screen, asked on a connection of its own that ends with the answer.
fn screen_is_nvidias() -> bool {
    let backend = std::env::var("GDK_BACKEND").unwrap_or_default();
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some() && !backend.starts_with("x11");
    let x11 = if wayland { None } else { first_of_the_screen() };
    x11.unwrap_or_else(|| screen_answers_as_nvidia(wayland))
}

/// X11 lists the cards of a screen, and the one that draws it comes first. Asking OpenGL instead loads the
/// drivers of every card, which took 200 ms of each start on the computer that this was made for.
fn first_of_the_screen() -> Option<bool> {
    type Open = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type Root = unsafe extern "C" fn(*mut c_void) -> c_ulong;
    type Close = unsafe extern "C" fn(*mut c_void) -> c_int;
    type Version = unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_int;
    type Cards = unsafe extern "C" fn(*mut c_void, c_ulong) -> *mut CardList;
    type Card = unsafe extern "C" fn(*mut c_void, *mut CardList, c_ulong) -> *mut CardInfo;
    type FreeCards = unsafe extern "C" fn(*mut CardList);
    type FreeCard = unsafe extern "C" fn(*mut CardInfo);
    /// `XRRProviderResources`
    #[repr(C)]
    struct CardList {
        _time: c_ulong,
        count: c_int,
        cards: *const c_ulong,
    }
    /// The beginning of `XRRProviderInfo`
    #[repr(C)]
    struct CardInfo {
        _can: c_uint,
        _controllers: c_int,
        _controller: *const c_ulong,
        _outputs: c_int,
        _output: *const c_ulong,
        name: *const c_char,
    }
    // SAFETY: functions and structures of libX11 and of libXrandr 1.4, which GTK loads too. An older server
    // is asked for its version and for nothing else. What comes from the library goes back to it, once.
    unsafe {
        let [open, root, close] = functions(c"libX11.so.6", [c"XOpenDisplay", c"XDefaultRootWindow", c"XCloseDisplay"])?;
        let [version, cards, card, no_cards, no_card] = functions(c"libXrandr.so.2", [
            c"XRRQueryVersion",
            c"XRRGetProviderResources",
            c"XRRGetProviderInfo",
            c"XRRFreeProviderResources",
            c"XRRFreeProviderInfo",
        ])?;
        let display = std::mem::transmute::<*mut c_void, Open>(open)(std::ptr::null());
        if display.is_null() {
            return None;
        }
        let (mut major, mut minor) = (1, 4);
        let answers = std::mem::transmute::<*mut c_void, Version>(version)(display, &mut major, &mut minor) != 0;
        let mut nvidia = None;
        if answers && (major, minor) >= (1, 4) {
            let screen = std::mem::transmute::<*mut c_void, Root>(root)(display);
            let list = std::mem::transmute::<*mut c_void, Cards>(cards)(display, screen);
            if !list.is_null() {
                if (*list).count > 0 {
                    let first = std::mem::transmute::<*mut c_void, Card>(card)(display, list, *(*list).cards);
                    if !first.is_null() {
                        let name = (*first).name;
                        nvidia = (!name.is_null()).then(|| CStr::from_ptr(name).to_bytes().starts_with(b"NVIDIA"));
                        std::mem::transmute::<*mut c_void, FreeCard>(no_card)(first);
                    }
                }
                std::mem::transmute::<*mut c_void, FreeCards>(no_cards)(list);
            }
        }
        std::mem::transmute::<*mut c_void, Close>(close)(display);
        nvidia
    }
}

/// For a screen that has no such list: its own OpenGL says who made it.
fn screen_answers_as_nvidia(wayland: bool) -> bool {
    type GetDisplay = unsafe extern "C" fn(u32, *mut c_void, *const isize) -> *mut c_void;
    type Initialize = unsafe extern "C" fn(*mut c_void, *mut i32, *mut i32) -> u32;
    type QueryString = unsafe extern "C" fn(*mut c_void, i32) -> *const c_char;
    type Terminate = unsafe extern "C" fn(*mut c_void) -> u32;
    const X11: u32 = 0x31D5;
    const WAYLAND: u32 = 0x31D8;
    const VENDOR: i32 = 0x3053;
    // SAFETY: functions of EGL 1.5 with their signatures. No native display means the usual one.
    unsafe {
        let Some([display, initialize, text, terminate]) = functions(c"libEGL.so.1", [
            c"eglGetPlatformDisplay",
            c"eglInitialize",
            c"eglQueryString",
            c"eglTerminate",
        ]) else {
            return false;
        };
        let platform = if wayland { WAYLAND } else { X11 };
        let get: GetDisplay = std::mem::transmute(display);
        let display = get(platform, std::ptr::null_mut(), std::ptr::null());
        let initialize: Initialize = std::mem::transmute(initialize);
        if display.is_null() || initialize(display, std::ptr::null_mut(), std::ptr::null_mut()) == 0 {
            return false;
        }
        let vendor = std::mem::transmute::<*mut c_void, QueryString>(text)(display, VENDOR);
        let nvidia = !vendor.is_null() && CStr::from_ptr(vendor).to_bytes().starts_with(b"NVIDIA");
        std::mem::transmute::<*mut c_void, Terminate>(terminate)(display);
        nvidia
    }
}

/// The functions of a library of the system, or nothing when one of them is missing.
fn functions<const N: usize>(library: &CStr, names: [&CStr; N]) -> Option<[*mut c_void; N]> {
    // SAFETY: both names end in zero. The library is not closed again.
    let library = unsafe { dlopen(library.as_ptr(), RTLD_NOW) };
    if library.is_null() {
        return None;
    }
    let found = names.map(|name| unsafe { dlsym(library, name.as_ptr()) });
    (!found.iter().any(|function| function.is_null())).then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn only_the_card_of_nvidias_own_driver_counts() {
        let sys = tempfile::tempdir().unwrap();
        let card = |name: &str, driver: &str| {
            let device = sys.path().join("class/drm").join(name).join("device");
            std::fs::create_dir_all(&device).unwrap();
            symlink(Path::new("../../bus/pci/drivers").join(driver), device.join("driver")).unwrap();
        };
        let version = |text: &str| std::fs::write(sys.path().join("module/nvidia/version"), text).unwrap();
        card("card0", "nvidia");
        card("renderD128", "nvidia");
        assert_eq!(Card::find(sys.path()), None, "the driver isn't loaded");
        std::fs::create_dir_all(sys.path().join("module/nvidia_drm")).unwrap();
        std::fs::create_dir_all(sys.path().join("module/nvidia")).unwrap();
        let found = |is_too_old, has_company| Some(Card { node: "/dev/dri/renderD128".into(), is_too_old, has_company });
        assert_eq!(Card::find(sys.path()), found(false, false), "no version is no reason");
        version("470.256.02\n");
        assert_eq!(Card::find(sys.path()), found(true, false));
        card("renderD129", "i915");
        assert_eq!(Card::find(sys.path()), found(true, true));
        version("495.44\n");
        assert_eq!(Card::find(sys.path()), found(false, true));
        std::fs::remove_dir_all(sys.path().join("class/drm/renderD128")).unwrap();
        assert_eq!(Card::find(sys.path()), None, "only the screen, and the card of somebody else");
    }

    #[test]
    fn a_card_that_cannot_be_asked_changes_nothing() {
        assert_eq!(makes_a_picture(Path::new("/dev/dri/none")), None);
        // No card at all, and still some versions of the library say that there is one.
        assert_ne!(makes_a_picture(Path::new("/dev/null")), Some(true));
        assert!(functions(c"libnone.so.1", [c"nothing"]).is_none());
        // With a screen or without one, it only has to come back.
        let _ = first_of_the_screen();
        assert!(functions(c"libX11.so.6", [c"XOpenDisplay"]).is_some());
        assert!(functions(c"libgbm.so.1", [c"gbm_no_such_function"]).is_none());
    }
}
