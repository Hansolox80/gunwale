//! Linux: WebKitGTK (`webkit2gtk-4.1`).
//!
//! tao gives us a GTK window with a vertical box. Child web views are placed
//! in a `gtk::Fixed`, which lets us position several of them freely. The Fixed
//! sits inside a `ScrolledWindow` with `External` policy so the children's size
//! requests never stop the window from being resized smaller.
//!
//! Engine features used natively (no per-request work in Rust where WebKit
//! can do it itself):
//! * **Content blocker**: the active rules are compiled into a WebKit
//!   `UserContentFilter`, cached on disk by a `UserContentFilterStore`, and
//!   attached to each tab's user content manager (removed on paused sites).
//!   New settings or lists compile a new filter; the old one works meanwhile.
//! * **Downloads**: one `download-started` handler on the shared context.
//! * **Popups**: `window.open()` with a size gets a small related window that
//!   keeps `window.opener` (OAuth sign-in flows); plain links open as tabs.
//! * **Audio**, **mute**, **Ctrl+Scroll** zoom and selective data clearing.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use tao::dpi::PhysicalPosition;
use tao::event_loop::EventLoopWindowTarget;
use tao::platform::unix::WindowExtUnix;
use tao::window::{CursorIcon, Icon, Window, WindowBuilder};
use webkit2gtk::ffi as wk;
use webkit2gtk::{
    CacheModel, ContextMenuExt, CookieAcceptPolicy, CookieManagerExt, DownloadExt, HardwareAccelerationPolicy,
    HitTestResultExt, LoadEvent,
    NavigationPolicyDecision, NavigationPolicyDecisionExt, NavigationType, NetworkError, PluginError, PolicyDecisionExt, PolicyDecisionType,
    PolicyError, ResponsePolicyDecision, ResponsePolicyDecisionExt, SettingsExt, URIRequestExt, URIResponseExt,
    UserContentInjectedFrames, UserContentManagerExt, UserMessage, UserMessageExt,
    UserScript, UserScriptInjectionTime, WebContextExt,
    WebProcessTerminationReason,
    WebViewExt, WebsiteDataManagerExtManual, WebsiteDataTypes, WindowPropertiesExt,
};
use wry::{WebView, WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix};

use super::{linux_edges, linux_gtk_gl, linux_lists};
use super::update::as_launched;
use super::{
    AddressWatch, ClearKinds, Cut, DownloadHooks, EngineOptions, Enough, FilesDone, LinkClick, MemoryDone, NativeFilterFn, PageText,
    PLATE, PictureDone, PrivacyRequestPolicy, TabHooks, TabSignal,
    TitlebarMetrics, WebContextMenuInfo, WindowEventSignal, WindowThemeColors, linux_chooser, linux_copy, linux_egl, linux_nvidia,
    linux_questions::{self, PermissionAnswers},
};
use crate::adblock::NativeFilter;
use crate::codecs::Missing;
use crate::config::Paths;
use crate::drawer;
use crate::energy::PowerStatus;
use crate::keys::{self, Combo, Key};
use crate::loads::{LoadEnd, LoadTracker};
use crate::memory::{PageMemory, Pressure};
use crate::prompts::{self, Ask, Question};
use crate::ship_icon::ShipIcon;
use crate::timemachine::files::PageFiles;
use crate::webview::Owner;

/// WebKitGTK popups are created natively (see [`Engine::attach_tab`]).
pub const NATIVE_POPUPS: bool = true;
/// WebKitGTK shows no passkeys to a page.
pub const HIDE_PASSKEYS: &str = "";
/// Downloads are handled natively on the shared context.
pub const NATIVE_DOWNLOADS: bool = true;

/// Whether the downloads of the engine go on when their window closed and others are open. Their end is
/// told all the same, so the file is not lost.
pub const DOWNLOADS_GO_ON: bool = true;
/// Permission requests are answered natively (see [`Engine::attach_tab`]).
pub const NATIVE_PERMISSIONS: bool = true;
/// See [`decide_navigation`].
pub const NATIVE_NAVIGATION: bool = true;
/// The engine says how a link was clicked.
pub const TELLS_LINK_CLICKS: bool = true;
/// The key of the shortcuts, in texts.
pub const COMMAND_KEY: &str = "Ctrl";
/// Whether the engine has to be told that the window is minimized.
pub const DRAWS_WHEN_MINIMIZED: bool = false;
/// Web views have no window of their own inside the `gtk::Fixed`: they are
/// drawn in the order they were added, so a view can't be raised. The
/// overlay is recreated instead when a tab view was added after it.
pub const CAN_RAISE: bool = false;
/// Whether [`set_background`] can stop a page.
pub const STOPS_PAGES: bool = false;
/// Whether [`trim_page`] makes a page give memory back.
pub const TRIMS_PAGES: bool = true;
/// Whether a view shows an empty area until its page, hidden and maybe suspended, draws again.
pub const SHOWS_BEFORE_DRAWING: bool = false;
/// Whether [`page_files`] gives everything the page has, whatever it is asked for.
pub const FILES_AT_ONCE: bool = true;
pub const NEW_VIEW_MIXES_KEYS: bool = false;
/// Ads and trackers are blocked natively (WebKit content filters).
pub const CONTENT_BLOCKING: bool = true;
/// WebKit does not report requests its content filter blocked, so the
/// per-page counter comes from a scan of the page's resources.
pub const BLOCK_COUNT_PROBE: bool = true;
/// WebKitGTK cannot open `view-source:` addresses.
pub const VIEW_SOURCE: bool = false;
/// Render custom window controls in the browser chrome (minimize/maximize/close).
pub const CUSTOM_WINDOW_CONTROLS: bool = true;
/// Extra left titlebar padding reserved for macOS traffic lights (0 on Linux).
pub const MACOS_TRAFFIC_LIGHTS_PAD: u32 = 0;

pub struct WebViewHost {
    fixed: gtk::Fixed,
}

impl WebViewHost {
    pub fn new(window: &Window) -> Self {
        let fixed = gtk::Fixed::new();
        let scrolled = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        scrolled.set_policy(gtk::PolicyType::External, gtk::PolicyType::External);
        scrolled.set_shadow_type(gtk::ShadowType::None);
        // It is here so that the window can shrink, and never scrolls. What no page wants of the wheel or
        // of a finger ends here, or GTK draws its glow at the edges of the window (#38).
        scrolled.set_kinetic_scrolling(false);
        scrolled.connect_scroll_event(|_, _| glib::Propagation::Stop);
        scrolled.add(&fixed);
        match window.default_vbox() {
            Some(vbox) => vbox.pack_start(&scrolled, true, true, 0),
            None => tracing::error!("window has no default GTK box; web views cannot be shown"),
        }
        scrolled.show_all();
        linux_edges::take_the_mouse(window.gtk_window());
        Self { fixed }
    }

    /// The pointer over the bar between two pages. `tao` gives the window another one with each movement, so it
    /// is that of the part of the window that holds the pages.
    pub fn set_split_cursor(&self, _window: &Window, icon: CursorIcon) {
        let Some(pages) = self.fixed.window() else { return };
        let name = match icon {
            CursorIcon::ColResize => "col-resize",
            CursorIcon::RowResize => "row-resize",
            _ => return pages.set_cursor(None),
        };
        pages.set_cursor(gdk::Cursor::from_name(&pages.display(), name).as_ref());
    }

    pub fn build<'a>(&'a self, _window: &'a Window, builder: WebViewBuilder<'a>) -> wry::Result<WebView> {
        builder.build_gtk(&self.fixed)
    }

    /// The view of another window comes to this one, with the page in it.
    pub fn take_in(&self, window: &Window, view: &WebView) -> wry::Result<()> {
        linux_gtk_gl::draw_with_the_card(window.gtk_window(), true);
        view.reparent(&self.fixed)
    }
}

pub fn left_window(_view: &WebView, _window: &Window) {}

/// Where the page of a view keeps what is left out of it.
const CUT: &str = "gw-cut";

/// Let the open sidebar, which the top bar draws under the page, show through it: the page leaves that
/// part out, and draws the edge and the shadow of the sidebar beside it.
fn leave_room(wv: &webkit2gtk::WebView) {
    let room = Rc::new(Cell::new((0.0, 0.0)));
    // SAFETY: only this file uses the key, always with this type.
    unsafe { wv.set_data(CUT, Rc::clone(&room)) };
    let (clip, page) = (Rc::clone(&room), wv.downgrade());
    // Not `connect_draw`: GTK takes back what such a handler changes in `cr`, before the page is drawn.
    wv.connect_local("draw", false, move |args| {
        let (left, right) = clip.get();
        if left + right > 0.0
            && let Some(wv) = page.upgrade()
            && let Some(cr) = args.get(1).and_then(|cr| cr.get::<gtk::cairo::Context>().ok())
        {
            let (width, height) = (f64::from(wv.allocated_width()), f64::from(wv.allocated_height()));
            cr.rectangle(left, 0.0, (width - left - right).max(0.0), height);
            cr.clip();
        }
        Some(false.to_value())
    });
    let weak = wv.downgrade();
    wv.connect_local("draw", true, move |args| {
        let (left, right) = room.get();
        if left + right > 0.0
            && let Some(wv) = weak.upgrade()
            && let Some(cr) = args.get(1).and_then(|cr| cr.get::<gtk::cairo::Context>().ok())
        {
            let (edge, way) = if left > 0.0 { (left, 1.0) } else { (f64::from(wv.allocated_width()) - right, -1.0) };
            let shadow = gtk::cairo::LinearGradient::new(edge, 0.0, edge + way * drawer::SHADE, 0.0);
            for step in 0..=6 {
                let part = f64::from(step) / 6.0;
                shadow.add_color_stop_rgba(part, 0.0, 0.0, 0.0, drawer::shade(part * drawer::SHADE));
            }
            let _ = cr.set_source(&shadow).and_then(|()| cr.paint());
            cr.set_source_rgba(0.5, 0.5, 0.5, 0.45);
            cr.rectangle(if way > 0.0 { edge } else { edge - 1.0 }, 0.0, 1.0, f64::from(wv.allocated_height()));
            let _ = cr.fill();
        }
        Some(false.to_value())
    });
}

/// Leave out a part of a view: the sidebar under it shows there and gets the pointer.
pub fn cut(view: &WebView, cut: Cut) {
    let wv = view.webview();
    let scale = f64::from(wv.scale_factor().max(1));
    let (left, right) = (f64::from(cut.left) / scale, f64::from(cut.right) / scale);
    // SAFETY: see `leave_room`, which put it there with this type.
    if let Some(room) = unsafe { wv.data::<Rc<Cell<(f64, f64)>>>(CUT) } {
        // SAFETY: the view holds it, and is alive here.
        unsafe { room.as_ref() }.set((left, right));
    }
    if let Some(window) = wv.window() {
        if cut == Cut::default() {
            // SAFETY: a live window; without a region all of it gets the pointer again.
            unsafe {
                gtk::gdk::ffi::gdk_window_input_shape_combine_region(window.as_ptr(), std::ptr::null_mut(), 0, 0);
            }
        } else {
            let (width, height) = (f64::from(cut.width) / scale, f64::from(cut.height) / scale);
            let part = gtk::cairo::Region::create_rectangle(&gtk::cairo::RectangleInt::new(
                left.round() as i32,
                0,
                (width - left - right).round() as i32,
                height.round() as i32,
            ));
            window.input_shape_combine_region(&part, 0, 0);
        }
    }
    wv.queue_draw();
}

/// Call `tell` once for each picture of the screen, for `lasts`, or until it returns false.
pub fn each_frame(window: &Window, lasts: Duration, tell: impl Fn() -> bool + Send + 'static) {
    let end = Instant::now() + lasts;
    window.gtk_window().add_tick_callback(move |_, _| {
        if tell() && Instant::now() < end { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
    });
}

/// How long a page may take to answer when its tab closes.
const CLOSE_LIMIT: Duration = Duration::from_millis(1500);

/// The tab closed or went to sleep. WebKit lets the process of the page end by itself, and a script
/// in an endless loop never does: it kept a processor busy until the browser closed. So ask the
/// page for a sign of life, out of sight, and end the process of one that gives none.
pub fn let_go(view: WebView) {
    let wv = view.webview();
    let _ = view.set_visible(false);
    wv.set_is_muted(true);
    let waiting = Rc::new(Cell::new(Some(view)));
    let answered = Rc::clone(&waiting);
    wv.evaluate_javascript("0", None, None, gio::Cancellable::NONE, move |_| {
        // Not from inside the engine's own call.
        glib::idle_add_local_once(move || drop(answered.take()));
    });
    glib::timeout_add_local_once(CLOSE_LIMIT, move || {
        if let Some(view) = waiting.take() {
            tracing::info!("a closed page does not answer: ending its process");
            view.webview().terminate_web_process();
        }
    });
}

/// Whether something in `/dev` (`dev`) can draw for the engine. Virtual
/// machines and remote desktops often have nothing.
fn has_graphics_card(dev: &Path) -> bool {
    let render_node = |e: std::fs::DirEntry| e.file_name().as_encoded_bytes().starts_with(b"renderD");
    // NVIDIA's own driver can work without a render node.
    std::fs::read_dir(dev.join("dri")).is_ok_and(|nodes| nodes.flatten().any(render_node))
        || dev.join("nvidiactl").exists()
}

/// The limit of open files that this process was started with, once it has a higher one.
static FILES_AT_START: OnceLock<libc::rlimit> = OnceLock::new();

/// The process of a page has the limit of this one, usually 1024. Each worker of a page takes a file, and
/// with some graphics drivers so does each part that they draw: YouTube can need more than that, and the
/// engine ends a page that gets no more files. A limit that nobody reaches costs nothing.
pub(super) fn allow_more_files() {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: both calls get a valid struct.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 {
            let more = libc::rlimit { rlim_cur: limit.rlim_max.min(65_536), ..limit };
            if more.rlim_cur > limit.rlim_cur && libc::setrlimit(libc::RLIMIT_NOFILE, &more) == 0 {
                let _ = FILES_AT_START.set(limit);
            }
        }
    }
}

/// Other programs get the old limit back: one that uses `select` breaks with a file over 1023.
pub(super) fn with_files_at_start(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    if let Some(&limit) = FILES_AT_START.get() {
        // SAFETY: `setrlimit` may be called between `fork` and `exec`, and `limit` is a copy.
        unsafe {
            command.pre_exec(move || {
                libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
                Ok(())
            })
        };
    }
}

/// Must run at the very start of `main`, before any other thread exists.
///
/// Without a graphics card, "acceleration" is OpenGL done by the processor in
/// every web process: slower, and about 100 MB more for each tab.
///
/// Programs that this one starts must not get what is set here: see `update::as_launched`.
pub fn prepare_environment(hardware_acceleration: bool, data_dir: &Path) {
    allow_more_files();
    keep_no_freed_memory();
    let graphics_card = has_graphics_card(Path::new("/dev"));
    let instead = if hardware_acceleration && graphics_card { linux_nvidia::instead_of_the_card() } else { None };
    if !hardware_acceleration || !graphics_card || instead == Some(linux_nvidia::Instead::NoCard) {
        // SAFETY: called first thing in `main`, while the process is still
        // single-threaded, so no other thread can be reading the environment.
        unsafe { std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1") };
        keep_opengl_out(data_dir, graphics_card);
        return;
    }
    if instead.is_some() {
        // SAFETY: as above. NVIDIA's driver, which has just been asked, leaves no thread behind.
        unsafe { std::env::set_var(linux_nvidia::IN_MEMORY, "1") };
    }
    linux_gtk_gl::ask_with_what_gtk_leaves_out();
}

/// Without compositing this process only copies finished pictures to the window, yet GTK and
/// WebKit load the OpenGL driver into it anyway: Mesa and LLVM, about 50 MB. The web processes
/// still find the driver, or what stands for it, so WebGL keeps working.
fn keep_opengl_out(data_dir: &Path, graphics_card: bool) {
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    type EglQueryString = unsafe extern "C" fn(*mut c_void, i32) -> *const c_char;
    const EGL_EXTENSIONS: i32 = 0x3055;
    if std::env::var_os(linux_egl::DRIVERS).is_some() {
        return;
    }
    // SAFETY: single-threaded (see `prepare_environment`). `eglQueryString` has this signature,
    // and accepts "no display" when asked for the extensions. EGL looks for the drivers during
    // its first call and never again: they are hidden from this process, not from its children.
    unsafe {
        std::env::set_var("GDK_GL", "disable");
        let query = dlsym(std::ptr::null_mut(), c"eglQueryString".as_ptr());
        if !query.is_null() {
            std::env::set_var(linux_egl::DRIVERS, "/dev/null");
            std::mem::transmute::<*mut c_void, EglQueryString>(query)(std::ptr::null_mut(), EGL_EXTENSIONS);
            std::env::remove_var(linux_egl::DRIVERS);
            if let Some(drivers) = linux_egl::install(data_dir, graphics_card, query) {
                std::env::set_var(linux_egl::DRIVERS, drivers);
            }
        }
    }
}

/// Databases the engine creates in the profile, readable by the group unless they exist already.
pub const ENGINE_DATABASES: &[&str] = &["cookies", "hsts-storage.sqlite"];

/// What was freed goes back at once. The C library lets its limit grow with the largest piece that it
/// ever gave back, and `malloc_trim` leaves the end of each thread's memory alone: a thread that had read
/// the blocker's lists left 20 MB behind until the program ended.
fn keep_no_freed_memory() {
    #[cfg(target_env = "gnu")]
    {
        unsafe extern "C" {
            fn mallopt(what: i32, value: i32) -> i32;
        }
        const M_TRIM_THRESHOLD: i32 = -1;
        // SAFETY: takes no pointers and may be called at any time.
        unsafe { mallopt(M_TRIM_THRESHOLD, 128 * 1024) };
    }
}

/// Give the memory this process freed back to the system. The C library keeps it otherwise:
/// about 10 MB once the window is up.
pub fn release_freed_memory() {
    #[cfg(target_env = "gnu")]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> i32;
        }
        // SAFETY: takes no pointers and may be called at any time.
        unsafe { malloc_trim(0) };
    }
}

/// Parts of a file that were never written cost nothing here.
pub fn allow_holes(_file: &std::fs::File) {}

/// Make the GTK loop come back at `when`. `ControlFlow::WaitUntil` alone sleeps
/// until the next event here, however late that is.
pub fn wake_at(when: Option<Instant>) {
    thread_local!(static ALARM: RefCell<Option<(Instant, glib::SourceId)>> = const { RefCell::new(None) });
    ALARM.with_borrow_mut(|alarm| {
        if alarm.as_ref().map(|(at, _)| *at) == when {
            return;
        }
        if let Some((_, source)) = alarm.take() {
            source.remove();
        }
        *alarm = when.map(|at| {
            // The clock counts whole milliseconds: one more, so that `at` has passed.
            let wait = at.saturating_duration_since(Instant::now()) + Duration::from_millis(1);
            let source = glib::timeout_add_local_once(wait, || {
                ALARM.with_borrow_mut(Option::take);
            });
            (at, source)
        });
    });
}

/// Two copies of the engine can share a profile here.
pub fn is_profile_busy(_error: &wry::Error) -> bool {
    false
}

/// Call `quit` when the session ends or somebody asks the program to stop. Without it the process
/// just dies, and a private window leaves its folder behind.
pub fn on_quit_signal(quit: impl Fn() + 'static) {
    unsafe extern "C" {
        // In GLib since 2.30; the bindings leave it out.
        fn g_unix_signal_add(signal: i32, handler: glib::ffi::GSourceFunc, data: glib::ffi::gpointer) -> u32;
    }
    thread_local!(static QUIT: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) });
    unsafe extern "C" fn asked(_: glib::ffi::gpointer) -> glib::ffi::gboolean {
        QUIT.with_borrow(|quit| {
            if let Some(quit) = quit {
                quit();
            }
        });
        // Once: the second signal ends the program right away.
        glib::ffi::G_SOURCE_REMOVE
    }

    const SIGHUP: i32 = 1;
    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    // What whoever started us chose to ignore (`nohup`) stays ignored.
    let ignored = std::fs::read_to_string("/proc/self/status").map_or(0, |s| ignored_signals(&s));
    QUIT.set(Some(Box::new(quit)));
    for signal in [SIGHUP, SIGINT, SIGTERM] {
        if ignored & (1 << (signal - 1)) == 0 {
            // SAFETY: GLib calls `asked` from the main loop of this thread, never inside a signal
            // handler, and hands it the null pointer it does not use.
            unsafe { g_unix_signal_add(signal, Some(asked), std::ptr::null_mut()) };
        }
    }
}

/// `SigIgn` of `/proc/<pid>/status`: one bit per signal.
fn ignored_signals(status: &str) -> u64 {
    let mask = status.lines().find_map(|l| l.strip_prefix("SigIgn:"));
    mask.and_then(|m| u64::from_str_radix(m.trim(), 16).ok()).unwrap_or(0)
}

/// The languages of the person, the first one first: of `LANGUAGE`, `LC_ALL`, `LC_MESSAGES` and `LANG`.
pub fn system_languages() -> Vec<String> {
    glib::language_names().iter().map(ToString::to_string).collect()
}

/// Text printed by the command line already reaches the terminal.
pub fn attach_console() {}

/// What the desktop gave this launch to prove that the user asked for it.
pub fn activation_token() -> Option<String> {
    ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"].iter().find_map(|name| std::env::var(name).ok())
}

/// The system brings the window to the desktop of the person, or takes them to it, as it is set to.
pub fn is_on_this_desktop(_window: &Window) -> bool {
    true
}

/// Bring the window to the front. Desktops that prevent focus stealing need the launch's token.
pub fn raise_window(window: &Window, activation: Option<&str>) {
    let gtk_window = window.gtk_window();
    if let Some(token) = activation {
        gtk_window.set_startup_id(token);
    }
    gtk_window.present();
}

/// Configure the window builder for a frameless window with custom controls.
pub fn configure_window_builder(wb: WindowBuilder) -> WindowBuilder {
    wb.with_decorations(false)
}

/// What the key with this number writes on an American keyboard.
fn on_american_keyboard(code: u16) -> Option<char> {
    const ROWS: [(u16, &str); 4] = [(10, "1234567890-="), (24, "qwertyuiop[]"), (38, "asdfghjkl;'`"), (51, "\\zxcvbnm,./")];
    ROWS.iter().find_map(|(first, keys)| keys.chars().nth(code.checked_sub(*first)?.into()))
}

fn key_of(event: &gdk::EventKey) -> Option<Key> {
    use gdk::keys::constants as key;
    let value = event.keyval();
    let digits = *key::KP_0..=*key::KP_9;
    let functions = *key::F1..=*key::F24;
    Some(match value {
        key::Tab | key::ISO_Left_Tab | key::KP_Tab => Key::Tab,
        key::Page_Up | key::KP_Page_Up => Key::PageUp,
        key::Page_Down | key::KP_Page_Down => Key::PageDown,
        key::Home | key::KP_Home => Key::Home,
        key::End | key::KP_End => Key::End,
        key::Insert | key::KP_Insert => Key::Insert,
        key::Delete | key::KP_Delete => Key::Delete,
        key::Left | key::KP_Left => Key::Left,
        key::Right | key::KP_Right => Key::Right,
        key::Up | key::KP_Up => Key::Up,
        key::Down | key::KP_Down => Key::Down,
        key::KP_Add => Key::Char('+'),
        key::KP_Subtract => Key::Char('-'),
        _ if digits.contains(&*value) => Key::Char(char::from_digit(*value - *key::KP_0, 10)?),
        _ if functions.contains(&*value) => Key::F((*value - *key::F1) as u8 + 1),
        _ => {
            let code = event.hardware_keycode();
            let keymap = gdk::Keymap::for_display(&gdk::Display::default()?)?;
            let nothing = gdk::ModifierType::empty();
            let alone = keymap.translate_keyboard_state(code.into(), nothing, event.group().into());
            let plain = alone.and_then(|(value, ..)| gdk::keys::Key::from(value).to_unicode());
            return Key::on_layout(plain, on_american_keyboard(code));
        }
    })
}

/// What the browser does with the keys of this event.
pub(super) fn keys_pressed(event: &gdk::EventKey) -> Option<keys::Pressed> {
    use gdk::ModifierType as Held;
    let held = event.state();
    // The right Alt key writes letters on many keyboards, and the desktop has the key with the logo.
    if held.intersects(Held::MOD5_MASK | Held::SUPER_MASK | Held::HYPER_MASK) {
        return None;
    }
    let has = |key| held.contains(key);
    let (main, alt, shift) = (has(Held::CONTROL_MASK), has(Held::MOD1_MASK), has(Held::SHIFT_MASK));
    keys::pressed(Combo::new(main, false, alt, shift, key_of(event)?))
}

/// Connect GTK window signals for the shortcuts, before the page sees the key, mouse back/forward buttons
/// (8/9), maximize/restore state changes, and window focus activation.
pub fn install_window_hooks(window: &Window, proxy_cb: Rc<dyn Fn(WindowEventSignal)>) {
    let gtk_window: &gtk::Window = window.gtk_window().upcast_ref();
    gtk_window.add_events(gdk::EventMask::BUTTON_PRESS_MASK);

    let cb = Rc::clone(&proxy_cb);
    gtk_window.connect_key_press_event(move |_, event| {
        super::note_input();
        match keys_pressed(event) {
            Some(pressed) => {
                cb(WindowEventSignal::Keys(pressed));
                glib::Propagation::Stop
            }
            None => glib::Propagation::Proceed,
        }
    });

    let cb = Rc::clone(&proxy_cb);
    gtk_window.connect_button_press_event(move |_, event| match event.button() {
        8 => {
            cb(WindowEventSignal::NavigateBack);
            glib::Propagation::Stop
        }
        9 => {
            cb(WindowEventSignal::NavigateForward);
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    });

    let cb = Rc::clone(&proxy_cb);
    gtk_window.connect_window_state_event(move |_, event| {
        if event.changed_mask().contains(gdk::WindowState::MAXIMIZED) {
            cb(WindowEventSignal::MaximizedChanged(
                event.new_window_state().contains(gdk::WindowState::MAXIMIZED),
            ));
        }
        glib::Propagation::Proceed
    });

    let cb = Rc::clone(&proxy_cb);
    gtk_window.connect_focus_in_event(move |_, _| {
        cb(WindowEventSignal::Activated);
        glib::Propagation::Proceed
    });

    // The settings outlive the window.
    if let Some(settings) = gtk::Settings::default() {
        let heard = settings.connect_notify_local(Some("gtk-xft-dpi"), move |_, _| proxy_cb(WindowEventSignal::ScaleChanged));
        let heard = Cell::new(Some(heard));
        gtk_window.connect_destroy(move |_| {
            if let Some(heard) = heard.take() {
                settings.disconnect(heard);
            }
        });
    }
}

/// WebKit doesn't know `caret-animation`, and drew the cursor of the bar twice a second for as long as the
/// New Tab page was open. It follows this setting of GTK at once.
pub fn rest_caret(on: bool) {
    let Some(settings) = gtk::Settings::default() else { return };
    // What the person chose for the whole desktop.
    settings.reset_property("gtk-cursor-blink");
    settings.reset_property("gtk-cursor-blink-time");
    if on || !settings.is_gtk_cursor_blink() {
        // One blink in 23 days. Without any, WebKit looks 60 times a second whether it is time for the next.
        settings.set_gtk_cursor_blink(true);
        settings.set_gtk_cursor_blink_time(2_000_000_000);
    }
}

/// No-op on Linux (titlebar drag is initiated via [`start_drag_window`]).
pub fn set_titlebar_metrics(_window: &Window, _metrics: TitlebarMetrics) {}

pub fn minimize_window(window: &Window) {
    window.set_minimized(true);
}

pub fn toggle_maximize_window(window: &Window) -> bool {
    let next = !window.is_maximized();
    window.set_maximized(next);
    next
}

pub fn close_window(window: &Window) {
    window.gtk_window().close();
}

pub fn start_drag_window(window: &Window) {
    let _ = window.drag_window();
}

pub fn is_window_maximized(window: &Window) -> bool {
    window.is_maximized()
}

/// From now on `script` runs at the start of every document and frame of the view, after those that
/// it has.
pub fn run_at_start(view: &WebView, script: &str) {
    if let Some(manager) = view.webview().user_content_manager() {
        add_at_start(&manager, script);
    }
}

fn add_at_start(manager: &webkit2gtk::UserContentManager, script: &str) {
    manager.add_script(&UserScript::new(script, UserContentInjectedFrames::AllFrames, UserScriptInjectionTime::Start, &[], &[]));
}

/// Pages follow GTK, see [`apply_window_theme`].
pub const PAGE_THEME_PER_VIEW: bool = false;
pub fn set_page_theme(_view: &WebView, _dark: bool) {}

/// WebKit keeps nothing of what is typed in forms.
pub const TYPED_TEXT_FILE: Option<&str> = None;

pub fn remember_forms(_view: &WebView, _on: bool) {}

/// X11 shows it. Wayland takes the icon from the entry of the desktop.
pub fn set_window_icon(window: &Window, _ship: ShipIcon, picture: impl Fn(u32) -> Option<Icon>) {
    window.set_window_icon(picture(48));
}

pub fn apply_window_theme(_window: &Window, colors: WindowThemeColors) {
    // Dark/light GTK variant: affects what pages are told, the lists of their drop-down fields and
    // the system's dialogs. The title bar is ours.
    if let Some(settings) = gtk::Settings::default() {
        settings.reset_property("gtk-theme-name");
        settings.set_gtk_application_prefer_dark_theme(colors.dark_pages);
        // Many themes come in one variant only: use GTK's own instead, which has both.
        if gtk_theme_is_dark().is_some_and(|dark| dark != colors.dark_pages) {
            settings.set_gtk_theme_name(Some("Adwaita"));
        }
    }
}

fn gtk_theme_is_dark() -> Option<bool> {
    let background = gtk::Menu::new().style_context().lookup_color("theme_bg_color")?;
    Some((background.red() + background.green() + background.blue()) / 3.0 < 0.5)
}

pub fn configure_builder(builder: WebViewBuilder<'_>, options: EngineOptions) -> WebViewBuilder<'_> {
    // Capture options on the GTK UI thread so `attach_tab` can apply native
    // WebKitGTK settings right after `host.build(...)` returns the WebView.
    LAST_OPTIONS.with(|o| o.set(Some(options)));
    builder
}

/// The top bar gets its address from [`Engine::new`], once its settings are there.
pub fn with_first_page<'a>(builder: WebViewBuilder<'a>, _url: &str) -> WebViewBuilder<'a> {
    builder
}

/// Internal pages and the overlay share the top bar's web process instead of
/// starting one of their own (each WebKit web process costs ~60 MB).
pub fn relate_to_chrome<'a>(builder: WebViewBuilder<'a>, chrome: &WebView) -> WebViewBuilder<'a> {
    builder.with_related_view(chrome.webview())
}

/// Room that a private window may need. A smaller place would make websites fail.
const PRIVATE_ROOM: u64 = 256 * 1024 * 1024;

/// The folder of the session of the person: only in memory, closed to others, and gone when they sign
/// out. `wry` can only share a profile between the tabs of a window when it has a folder, so the one of a
/// private window goes there.
pub fn folder_in_memory() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let folder = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    let about = std::fs::symlink_metadata(&folder).ok().filter(std::fs::Metadata::is_dir)?;
    // SAFETY: it only reads a number of this process.
    let ours = about.uid() == unsafe { libc::geteuid() } && about.mode() & 0o077 == 0;
    let name = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    // SAFETY: a structure of numbers, for which zeros are valid.
    let mut disk: libc::statfs = unsafe { std::mem::zeroed() };
    // SAFETY: a C string and a structure that both outlive the call.
    let known = unsafe { libc::statfs(name.as_ptr(), &mut disk) } == 0;
    let in_memory = known && disk.f_type == libc::TMPFS_MAGIC;
    let room = disk.f_bavail.saturating_mul(disk.f_bsize as u64);
    (folder.is_absolute() && ours && in_memory && room >= PRIVATE_ROOM).then_some(folder)
}

/// WebKit keeps no cache of files where it can't make the folder for it. In a private window that cache
/// would be on the disk, or take the memory of the computer.
pub fn without_disk_cache(web_data: &Path) {
    if let Err(e) = crate::owner_only::create_new_file(&web_data.join("WebKitCache")) {
        tracing::warn!("a private window keeps a cache: {e}");
    }
}

/// The views share a `WebContext`, which is the engine object here.
pub fn share_engine<'a>(builder: WebViewBuilder<'a>, _chrome: &WebView) -> WebViewBuilder<'a> {
    builder
}

/// GTK shows the last tooltip WebKit gave it even when the page has none by then.
pub fn allow_tooltip(view: &WebView, allow: bool) {
    let wv = view.webview();
    wv.set_has_tooltip(allow);
    wv.trigger_tooltip_query();
}

pub fn open_devtools(view: &WebView) {
    if let Some(insp) = view.webview().inspector() {
        webkit2gtk::WebInspectorExt::show(&insp);
    }
}

/// Stop loading. A script cannot: it waits for the first page of the view.
pub fn stop_loading(view: &WebView) {
    view.webview().stop_loading();
}

/// The engine draws it here; another thread makes the file (PNG).
pub fn take_picture(view: &WebView, sharp: bool, done: PictureDone) {
    let options = webkit2gtk::SnapshotOptions::NONE;
    let region = webkit2gtk::SnapshotRegion::Visible;
    view.webview().snapshot(region, options, gio::Cancellable::NONE, move |drawn| {
        let pixels = drawn.map_err(|e| tracing::warn!("no picture of the page: {e}")).ok().and_then(pixels_of);
        std::thread::spawn(move || {
            let pixels = pixels.map(|page| if sharp { page } else { crate::pictures::small(page) });
            done(pixels.as_ref().and_then(png_of));
        });
    });
}

/// Run a script that only reads, in a world of its own.
pub fn read_page(view: &WebView, script: &'static str, done: PageText) {
    use javascriptcore::ValueExt;
    view.webview().evaluate_javascript(script, Some(super::OWN_WORLD), None, gio::Cancellable::NONE, move |answer| {
        let answer = answer.map_err(|e| tracing::warn!("the page can't be read: {e}")).ok();
        done(answer.filter(|value| value.is_string()).map(|value| ValueExt::to_str(&value).to_string()));
    });
}

/// The files of the page as WebKit has them in its memory. It only gives all of them at once.
pub fn page_files(view: &WebView, _urls: Vec<String>, done: FilesDone) -> Enough {
    let done = Rc::new(Cell::new(Some(done)));
    let enough = Rc::clone(&done);
    view.webview().save(webkit2gtk::SaveMode::Mhtml, gio::Cancellable::NONE, move |archive| {
        let Some(done) = done.take() else { return };
        let mut bytes = Vec::new();
        match archive {
            // It is in memory already, so this doesn't wait.
            Ok(stream) => {
                while bytes.len() < crate::timemachine::files::MOST_OF_A_PAGE
                    && let Ok(part) = stream.read_bytes(1 << 20, gio::Cancellable::NONE)
                    && !part.is_empty()
                {
                    bytes.extend_from_slice(&part);
                }
            }
            Err(e) => tracing::warn!("no files of the page: {e}"),
        }
        done(PageFiles::Mhtml(bytes));
    });
    Box::new(move || {
        if let Some(done) = enough.take() {
            done(PageFiles::none());
        }
    })
}

fn pixels_of(surface: gtk::cairo::Surface) -> Option<image::RgbImage> {
    let mut surface = gtk::cairo::ImageSurface::try_from(surface).ok()?;
    let (width, height) = (u32::try_from(surface.width()).ok()?, u32::try_from(surface.height()).ok()?);
    let stride = usize::try_from(surface.stride()).ok()?;
    let data = surface.data().ok()?;
    // Four bytes per pixel, blue first on every computer we support. A page is never see-through.
    let row = |y: usize| data.get(y * stride..)?.get(..width as usize * 4);
    let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
    for y in 0..height as usize {
        rgb.extend(row(y)?.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]));
    }
    image::RgbImage::from_raw(width, height, rgb)
}

fn png_of(pixels: &image::RgbImage) -> Option<Vec<u8>> {
    let mut file = std::io::Cursor::new(Vec::new());
    pixels.write_to(&mut file, image::ImageFormat::Png).ok()?;
    Some(file.into_inner())
}

/// What a view shows until its first website is there. A white one flashed between two dark pages.
pub fn before_website(theme: wry::RGBA) -> wry::RGBA {
    theme
}

/// WebKit asks a page that comes to fill the screen for a new picture, and waits for it. Before 2.52 a
/// page without compositing that has nothing new to draw never answers.
fn draws_when_asked() -> bool {
    // SAFETY: they only read numbers.
    unsafe { (wk::webkit_get_major_version(), wk::webkit_get_minor_version()) >= (2, 52) }
}

/// So give the page something to draw for its first second there. A tab that closed while the engine
/// still waited took the whole browser with it: the answer looks for a view that is gone.
fn draw_for_full_screen(wv: &webkit2gtk::WebView) {
    const EACH: Duration = Duration::from_millis(100);
    let page = wv.downgrade();
    let mut left = 10_u8;
    glib::timeout_add_local(EACH, move || {
        let Some(page) = page.upgrade() else { return glib::ControlFlow::Break };
        left -= 1;
        // Nobody can see the difference, and the last one is `website_canvas`.
        let red = if left.is_multiple_of(2) { 1.0 } else { 254.0 / 255.0 };
        page.set_background_color(&gdk::RGBA::new(red, 1.0, 1.0, 1.0));
        if left == 0 { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
    });
}

/// Websites expect a white canvas: many name no colour of their own.
pub fn website_canvas(view: &WebView) -> wry::Result<()> {
    view.set_background_color((255, 255, 255, 255))
}

/// Ask for the first page of a view again.
pub fn load_again(view: &WebView, url: &str) -> wry::Result<()> {
    view.load_url(url)
}

/// Run an editing command where the page has the keyboard. Scripts may not use the clipboard here.
pub fn edit(view: &WebView, command: &str) -> bool {
    view.webview().execute_editing_command(command);
    true
}

/// [`edit`] pastes, once the page has the keyboard again.
pub fn paste_from_menu(_view: &WebView) -> bool {
    false
}

pub fn set_background(_view: &WebView, _background: bool, _can_suspend: bool) {
    // WebKitGTK throttles hidden views on its own.
}

/// Everything of a profile is in its folder.
pub fn has_profiles() -> bool {
    true
}

/// Not needed: see [`has_profiles`].
pub fn forget_engine_store(_profile: &str) {}

/// The page of a hidden tab gives back what it only needed to be shown: see `linux_extension.c`.
pub fn trim_page(view: &WebView) {
    view.webview().send_message_to_page(&UserMessage::new("give-back", None), gio::Cancellable::NONE, |_| {});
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

/// Bring a child web view above its siblings (the overlay).
pub fn raise(_view: &WebView) {
    // See CAN_RAISE.
}

pub fn place_under(_view: &WebView, _above: &WebView) {
    // See CAN_RAISE.
}

/// The top bar was hidden and is back. It is drawn first, under the pages, but GTK puts the window that
/// takes its clicks above theirs each time it shows one: with the tabs in a sidebar the top bar reaches
/// under the page, and took all of its clicks after a full screen.
pub fn top_bar_is_back(chrome: &WebView) {
    if let Some(window) = chrome.webview().window() {
        window.lower();
    }
}

/// How many pixels of the screen a pixel of our pages takes in `window`.
pub fn scale_of(window: &Window) -> f64 {
    window.scale_factor() * text_size()
}

pub fn read_scale(_window: &Window, _chrome: &WebView) {}

/// The size of the text that the person chose for the system, as WebKit reads it: since 2.46 it
/// draws the whole page larger with it, and not only the letters.
fn text_size() -> f64 {
    // SAFETY: they only read numbers.
    if unsafe { (wk::webkit_get_major_version(), wk::webkit_get_minor_version()) } < (2, 46) {
        return 1.0;
    }
    let dpi = gdk::Screen::default().map_or(-1.0, |screen| screen.resolution());
    let size = dpi / 96.0;
    // WebKit leaves out a difference this small, and `-1` means that the system says nothing.
    if dpi <= 0.0 || (size - 1.0).abs() <= 0.02 { 1.0 } else { size.clamp(0.25, 8.0) }
}

/// GTK counts in pixels of the monitor's scale, and knows nothing of the size of the text.
fn in_our_pixels((x, y): (f64, f64), text_size: f64) -> (f64, f64) {
    (x / text_size, y / text_size)
}

pub fn set_size(window: &Window, size: tao::dpi::PhysicalSize<u32>) {
    window.set_inner_size(size);
}

/// The first of our windows that is under the pointer, if nothing of another program lies over it.
/// Wayland only knows the window that the button went down in.
pub fn under_pointer<'a>(mut ours: impl Iterator<Item = &'a Window>) -> Option<&'a Window> {
    let pointer = gdk::Display::default()?.default_seat()?.pointer()?;
    let top = pointer.window_at_position().0?.toplevel();
    ours.find(|window| window.gtk_window().window().is_some_and(|w| w == top))
}

/// What goes with the pointer that holds a tab outside of its window.
pub struct Plate(gtk::Window);

impl Plate {
    /// None under Wayland, where a program can't put a window at a place.
    pub fn new<T>(_: &EventLoopWindowTarget<T>, _: &Window, title: &str, colors: WindowThemeColors) -> Option<Self> {
        if gdk::Display::default()?.backend().is_wayland() {
            return None;
        }
        // No window manager has a say in this kind of window: it takes no keyboard and no place.
        let window = gtk::Window::new(gtk::WindowType::Popup);
        window.set_type_hint(gdk::WindowTypeHint::Dnd);
        window.set_default_size(PLATE.0 as i32, PLATE.1 as i32);
        let label = gtk::Label::new(Some(title));
        label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        label.set_xalign(0.0);
        let ((r, g, b), text) = (colors.raised(), colors.text);
        let style = gtk::CssProvider::new();
        let css = format!(
            "window {{ background: rgb({r},{g},{b}); border: 1px solid rgba({t},0.25); }} \
             label {{ color: rgb({t}); padding: 0 10px; font-size: 12px; }}",
            t = format_args!("{},{},{}", text.0, text.1, text.2)
        );
        if style.load_from_data(css.as_bytes()).is_ok() {
            for widget in [window.upcast_ref::<gtk::Widget>(), label.upcast_ref()] {
                widget.style_context().add_provider(&style, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
            }
        }
        window.add(&label);
        Some(Self(window))
    }

    pub fn show_at(&self, at: PhysicalPosition<f64>) {
        let at = at.to_logical::<i32>(f64::from(self.0.scale_factor()));
        self.0.move_(at.x, at.y);
        if !self.0.is_visible() {
            self.0.show_all();
            // The clicks and the question what is under the pointer go through it.
            self.0.input_shape_combine_region(Some(&gtk::cairo::Region::create()));
        }
    }
}

impl Drop for Plate {
    fn drop(&mut self) {
        // SAFETY: nobody else has this window.
        unsafe { self.0.destroy() };
    }
}

/// Pointer position inside the window, in physical pixels. Asked to the window and not to the
/// screen: Wayland does not tell where a window is.
pub fn pointer_in_window(window: &Window) -> Option<(f64, f64)> {
    let gdk_window = window.gtk_window().window()?;
    let pointer = gdk_window.display().default_seat()?.pointer()?;
    let (_, x, y, _) = gdk_window.device_position_double(&pointer);
    let scale = window.scale_factor();
    Some((x * scale, y * scale))
}

/// Give a view the keyboard focus. A view that was just made visible is not
/// mapped yet, so GTK would ignore the request: retry once GTK is idle.
pub fn focus_view(view: &WebView) {
    let wv = view.webview();
    wv.grab_focus();
    glib::idle_add_local_once(move || wv.grab_focus());
}

/// Whether what is typed goes to `view`, or does once its window is active again.
pub fn has_keyboard(_window: &Window, view: &WebView) -> bool {
    view.webview().is_focus()
}

/// An address that is for another program, from [`prompts::outside_address`].
pub fn open_in_program(address: &str) -> bool {
    spawn_detached("xdg-open", &[address.as_ref()])
}

/// GTK doesn't activate a window because a view in it asks for the keyboard.
pub fn is_active(_window: &Window) -> bool {
    true
}

/// GTK remembers which view had the keyboard and gives it back by itself, before the click that
/// may have activated the window. Any other request would take the keyboard from that click.
/// Returns false when no view had it.
pub fn refocus(window: &Window) -> bool {
    window.gtk_window().focused_widget().is_some_and(|w| w.is::<webkit2gtk::WebView>() && w.is_mapped())
}

/// Open a downloaded file with its default application.
pub fn open_path(path: &Path) -> bool {
    spawn_detached("xdg-open", &[path.as_os_str()])
}

/// Show a downloaded file in the file manager: selected there, where the file manager can do it.
pub fn reveal_path(path: &Path) -> bool {
    const FILES: &str = "org.freedesktop.FileManager1";
    let (question, folder) = (files_to_show(path), path.parent().map(Path::to_path_buf));
    let open_folder = move || {
        if let Some(folder) = &folder {
            open_path(folder);
        }
    };
    gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |bus| {
        let Ok(bus) = bus else { return open_folder() };
        let (place, wait) = ("/org/freedesktop/FileManager1", 5_000);
        let none = gio::Cancellable::NONE;
        let flags = gio::DBusCallFlags::NONE;
        bus.call(Some(FILES), place, FILES, "ShowItems", Some(&question), None, flags, wait, none, move |answer| {
            if let Err(e) = answer {
                tracing::debug!("no file manager can select a file: {e}");
                open_folder();
            }
        });
    });
    true
}

/// The addresses of the files and the token of the launch, which the browser doesn't have.
fn files_to_show(path: &Path) -> glib::Variant {
    (vec![gio::File::for_path(path).uri().to_string()], "").to_variant()
}

fn spawn_detached(program: &str, args: &[&std::ffi::OsStr]) -> bool {
    match as_launched(&mut std::process::Command::new(program)).args(args).spawn() {
        Ok(child) => {
            // Once it ends, somebody has to ask how. Until then the system keeps it in its list.
            glib::child_watch_add_local(glib::Pid(child.id().cast_signed()), |_, _| {});
            true
        }
        Err(e) => {
            tracing::warn!("could not run {program}: {e}");
            false
        }
    }
}

/// Battery and charger, read when asked.
pub fn system_power() -> PowerStatus {
    PowerStatus::from_sysfs(Path::new("/sys/class/power_supply"))
}

/// The desktop's power service is not everywhere: also look now and then.
pub const POWER_EVENTS: bool = false;

/// Tells when the charger or the charge changes, while it lives (UPower's signals, no timer).
pub struct PowerWatch {
    subscriptions: Rc<RefCell<Vec<gio::SignalSubscription>>>,
    cancel: gio::Cancellable,
}

impl PowerWatch {
    pub fn start(_window: &Window, on_change: Rc<dyn Fn()>) -> Self {
        let watch = Self { subscriptions: Rc::default(), cancel: gio::Cancellable::new() };
        let slot = Rc::clone(&watch.subscriptions);
        gio::bus_get(gio::BusType::System, Some(&watch.cancel), move |bus| {
            let bus = match bus {
                Ok(bus) => bus,
                Err(e) => return tracing::debug!("no power events: {e}"),
            };
            // The service itself knows about the charger, its "display device" the total charge.
            *slot.borrow_mut() = ["/org/freedesktop/UPower", "/org/freedesktop/UPower/devices/DisplayDevice"]
                .into_iter()
                .map(|object| {
                    let on_change = Rc::clone(&on_change);
                    bus.subscribe_to_signal(
                        Some("org.freedesktop.UPower"),
                        Some("org.freedesktop.DBus.Properties"),
                        Some("PropertiesChanged"),
                        Some(object),
                        None,
                        gio::DBusSignalFlags::NONE,
                        move |_| on_change(),
                    )
                })
                .collect();
        });
        watch
    }
}

impl Drop for PowerWatch {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_SETTINGS: &str = "org.freedesktop.portal.Settings";
const APPEARANCE: &str = "org.freedesktop.appearance";

/// The mode of the desktop, from the portal that all of the current ones have. `None` also when it has
/// no preference.
fn desktop_prefers_dark() -> Option<bool> {
    let question = (APPEARANCE, "color-scheme").to_variant();
    let answer = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .and_then(|bus| {
            bus.call_sync(
                Some(PORTAL),
                PORTAL_PATH,
                PORTAL_SETTINGS,
                "Read",
                Some(&question),
                None,
                gio::DBusCallFlags::NONE,
                500,
                gio::Cancellable::NONE,
            )
        })
        .inspect_err(|e| tracing::debug!("the desktop doesn't tell its colours: {e}"))
        .ok()?;
    scheme_in(&answer)
}

/// The number is wrapped in one or more variants, which differs between versions of the portal.
fn scheme_in(answer: &glib::Variant) -> Option<bool> {
    let mut value = answer.clone();
    while matches!(value.type_().as_str(), "v" | "(v)") {
        value = if value.is_container() && value.type_().as_str() == "(v)" { value.child_value(0) } else { value.as_variant()? };
    }
    match value.get::<u32>()? {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }
}

/// Tells when the desktop goes from light to dark, or back, while it lives.
pub struct ThemeWatch {
    subscription: Rc<RefCell<Option<gio::SignalSubscription>>>,
    cancel: gio::Cancellable,
}

impl ThemeWatch {
    pub fn start(on_change: Rc<dyn Fn()>) -> Self {
        let watch = Self { subscription: Rc::default(), cancel: gio::Cancellable::new() };
        let slot = Rc::clone(&watch.subscription);
        gio::bus_get(gio::BusType::Session, Some(&watch.cancel), move |bus| {
            let bus = match bus {
                Ok(bus) => bus,
                Err(e) => return tracing::debug!("no changes of the desktop's colours: {e}"),
            };
            *slot.borrow_mut() = Some(bus.subscribe_to_signal(
                Some(PORTAL),
                Some(PORTAL_SETTINGS),
                Some("SettingChanged"),
                Some(PORTAL_PATH),
                Some(APPEARANCE),
                gio::DBusSignalFlags::NONE,
                move |_| on_change(),
            ));
        });
        watch
    }
}

impl Drop for ThemeWatch {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.subscription.borrow_mut().take();
    }
}

/// Whether the desktop is dark: what its portal says, else the GTK theme. Defaults to `true`.
pub fn system_prefers_dark() -> bool {
    if let Some(dark) = desktop_prefers_dark() {
        return dark;
    }
    let Some(settings) = gtk::Settings::default() else {
        return true;
    };
    // `apply_window_theme` changes both for the theme of the browser: ask for the system's own.
    let (ours, our_name) = (settings.is_gtk_application_prefer_dark_theme(), settings.gtk_theme_name());
    settings.reset_property("gtk-application-prefer-dark-theme");
    settings.reset_property("gtk-theme-name");
    let name = settings.gtk_theme_name();
    let dark = settings.is_gtk_application_prefer_dark_theme()
        || name.as_ref().is_none_or(|name| name.to_ascii_lowercase().contains("dark"));
    settings.set_gtk_application_prefer_dark_theme(ours);
    if name != our_name {
        settings.set_gtk_theme_name(our_name.as_deref());
    }
    dark
}

/// Open the system folder chooser parented to `window`.
pub fn pick_folder(window: &Window, initial: Option<&Path>) -> Option<PathBuf> {
    let parent: &gtk::Window = window.gtk_window().upcast_ref();
    linux_chooser::pick(Some(parent), gtk::FileChooserAction::SelectFolder, initial, "")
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

/// A box with one text, for a start that ends without a window.
pub fn say(text: &str) {
    if let Err(e) = gtk::init() {
        eprintln!("{}: {text} ({e})", crate::branding::APP_NAME);
        return;
    }
    let dialog = gtk::MessageDialog::new(
        None::<&gtk::Window>,
        gtk::DialogFlags::empty(),
        gtk::MessageType::Info,
        gtk::ButtonsType::Ok,
        text,
    );
    dialog.set_title(crate::branding::APP_NAME);
    dialog.run();
}

/// Open the system save dialog parented to `window`.
pub fn pick_save_file(window: &Window, default_dir: Option<&Path>, suggested_name: &str) -> Option<PathBuf> {
    let parent: &gtk::Window = window.gtk_window().upcast_ref();
    linux_chooser::pick(Some(parent), gtk::FileChooserAction::Save, default_dir, suggested_name)
}

/// What the web process of the page takes. Only that process knows its number, and
/// `linux_extension.c` answers for it. Our own pages (`ours`) share the one of the top bar.
pub fn tab_memory(view: &WebView, ours: bool, done: MemoryDone) {
    let question = UserMessage::new("process", None);
    view.webview().send_message_to_page(&question, gio::Cancellable::NONE, move |answer| {
        let process = answer.ok().and_then(|m| m.parameters()).and_then(|p| p.get::<i32>());
        // Adding up the pages of a large process takes some milliseconds.
        std::thread::spawn(move || {
            let mb = process.and_then(|id| proportional_mb(&format!("/proc/{id}")));
            done(mb.map(|mb| PageMemory { mb, shared: ours }));
        });
    });
}

/// The memory of a process, with its part of what it shares with others.
fn proportional_mb(process: &str) -> Option<f32> {
    let all = std::fs::read_to_string(format!("{process}/smaps_rollup")).ok()?;
    let kb: f32 = all.lines().find_map(|line| line.strip_prefix("Pss:"))?.split_whitespace().next()?.parse().ok()?;
    Some(kb / 1024.0)
}

// ---------------------------------------------------------------------------
// Content filter (WebKit UserContentFilterStore, via FFI: not in the bindings)
// ---------------------------------------------------------------------------

/// Owned reference to a compiled `WebKitUserContentFilter`.
struct Filter(*mut wk::WebKitUserContentFilter);

impl Drop for Filter {
    fn drop(&mut self) {
        // SAFETY: we own one reference, taken when the filter was loaded/saved.
        unsafe { wk::webkit_user_content_filter_unref(self.0) };
    }
}

struct FilterStore(*mut wk::WebKitUserContentFilterStore);

impl Drop for FilterStore {
    fn drop(&mut self) {
        // SAFETY: the store is a GObject we created and own.
        unsafe { glib::gobject_ffi::g_object_unref(self.0.cast()) };
    }
}

/// A tab registered with the engine (for filter updates and downloads).
struct TabEntry {
    view: glib::WeakRef<webkit2gtk::WebView>,
    signal: Rc<dyn Fn(TabSignal)>,
    filter_active: Rc<dyn Fn(&str) -> bool>,
    /// Whether our filters are currently attached to its content manager.
    attached: Cell<bool>,
}

#[derive(Default)]
struct FilterState {
    /// One set of rules, in as many filters as WebKit's limit asks for.
    filters: Vec<Filter>,
    /// Identifier of the rules in use or being prepared.
    wanted: Option<String>,
    tabs: Vec<TabEntry>,
}

impl FilterState {
    fn prune(&mut self) {
        self.tabs.retain(|t| t.view.upgrade().is_some());
    }

    /// Attach or detach the filters on one tab to match its current page.
    fn apply(&self, entry: &TabEntry, page_url: &str) {
        if self.filters.is_empty() {
            return;
        }
        let Some(view) = entry.view.upgrade() else { return };
        let Some(manager) = view.user_content_manager() else { return };
        let want = (entry.filter_active)(page_url);
        if want == entry.attached.get() {
            return;
        }
        if want {
            use glib::translate::ToGlibPtr;
            let ptr: *mut wk::WebKitUserContentManager = manager.to_glib_none().0;
            for filter in &self.filters {
                // SAFETY: both pointers are live; the manager takes its own reference.
                unsafe { wk::webkit_user_content_manager_add_filter(ptr, filter.0) };
            }
        } else {
            manager.remove_all_filters();
        }
        entry.attached.set(want);
    }

    fn apply_all(&self) {
        for entry in &self.tabs {
            self.apply(entry, &entry.url());
        }
    }

    /// Swap the filters on every tab.
    fn replace(&mut self, filters: Vec<Filter>) {
        self.prune();
        for entry in &self.tabs {
            if entry.attached.replace(false)
                && let Some(manager) = entry.view.upgrade().and_then(|v| v.user_content_manager())
            {
                manager.remove_all_filters();
            }
        }
        self.filters = filters;
        self.apply_all();
    }
}

impl TabEntry {
    fn url(&self) -> String {
        self.view.upgrade().and_then(|v| v.uri()).map(|u| u.to_string()).unwrap_or_default()
    }

    /// Whether the blocker is on, at least outside the page the tab shows.
    fn wants_filter(&self) -> bool {
        (self.filter_active)("") || (self.filter_active)(&self.url())
    }
}

type SharedFilter = Rc<RefCell<FilterState>>;

/// Context passed through the C async callbacks.
struct LoadCtx {
    store: Rc<FilterStore>,
    folder: Rc<Path>,
    state: SharedFilter,
    rules: NativeFilter,
    /// What was asked for: differs from the identifier of `rules` after a fallback.
    wanted: String,
    /// The list being loaded or saved now.
    name: CString,
    /// Lists that are ready.
    filters: Vec<Filter>,
    /// Lists still to compile, the last one next.
    left: Vec<String>,
    /// Another process has prepared the lists already.
    prepared: bool,
}

impl LoadCtx {
    /// False once other settings or lists replaced these.
    fn is_current(&self) -> bool {
        self.state.borrow().wanted.as_ref() == Some(&self.wanted)
    }
}

unsafe extern "C" fn on_filter_loaded(
    _source: *mut glib::gobject_ffi::GObject,
    result: *mut gio::ffi::GAsyncResult,
    data: glib::ffi::gpointer,
) {
    // SAFETY: `data` is the Box<LoadCtx> leaked in `load_next`.
    let ctx = unsafe { Box::from_raw(data.cast::<LoadCtx>()) };
    let mut error = std::ptr::null_mut();
    // SAFETY: valid store and result from GIO.
    let filter = unsafe { wk::webkit_user_content_filter_store_load_finish(ctx.store.0, result, &mut error) };
    if !error.is_null() {
        // SAFETY: we own the error.
        unsafe { glib::ffi::g_error_free(error) };
    }
    if !ctx.is_current() {
        return;
    }
    let mut ctx = ctx;
    if !filter.is_null() {
        ctx.filters.push(Filter(filter));
        load_next(ctx);
    } else if ctx.filters.is_empty() {
        // Not cached yet (first run or a new list): compile and save it.
        compile_filter(*ctx);
    } else {
        tracing::debug!("{} content filter(s) loaded from cache", ctx.filters.len());
        install_filters(*ctx);
    }
}

thread_local! {
    /// Options recorded by [`configure_builder`] for the immediately following
    /// `attach_tab` call on the GTK main thread.
    static LAST_OPTIONS: Cell<Option<EngineOptions>> = const { Cell::new(None) };
    /// Keeps non-`Send` `LoadCtx` objects anchored on the GTK main thread while
    /// rule JSON conversion runs on a disposable background thread.
    static PENDING_LOADS: RefCell<HashMap<u64, LoadCtx>> = RefCell::default();
    static NEXT_LOAD_ID: Cell<u64> = const { Cell::new(1) };
}

/// Text of lists that this process prepares itself: our own rules alone take it 20 ms.
const SMALL_LISTS: usize = 1024 * 1024;

fn compile_filter(ctx: LoadCtx) {
    let rules = ctx.rules.clone();
    // What the other process prepared and this one can't read has to be made here.
    let folder = (!ctx.prepared).then(|| ctx.folder.to_path_buf());
    let id = NEXT_LOAD_ID.with(|n| {
        let cur = n.get();
        n.set(cur.wrapping_add(1).max(1));
        cur
    });
    PENDING_LOADS.with(|m| {
        m.borrow_mut().insert(id, ctx);
    });
    let spawned = std::thread::Builder::new().name("filter-compile".into()).spawn(move || {
        super::give_way();
        let started = std::time::Instant::now();
        let mut lists = Vec::new();
        let prepared = folder.is_some_and(|folder| {
            linux_lists::once(&rules.list_name(0), || {
                lists = rules.to_lists();
                tracing::debug!("content blocker rules converted in {:?}", started.elapsed());
                if lists.iter().map(String::len).sum::<usize>() <= SMALL_LISTS {
                    return false;
                }
                // The first one comes last, see `save_next`.
                let named = std::mem::take(&mut lists).into_iter().enumerate().rev();
                match linux_lists::prepare(&folder, named.map(|(index, list)| (rules.list_name(index), list))) {
                    Ok(true) => return true,
                    other => tracing::warn!("the content blocker is prepared in this process: {other:?}"),
                }
                false
            })
        });
        if !prepared && lists.is_empty() {
            lists = rules.to_lists();
        }
        if prepared {
            tracing::info!("content blocker prepared in {:?}", started.elapsed());
        }
        glib::MainContext::default().invoke(move || {
            let Some(mut ctx) = PENDING_LOADS.with(|m| m.borrow_mut().remove(&id)) else { return };
            if !ctx.is_current() {
                return;
            }
            if prepared {
                ctx.prepared = true;
                return load_next(Box::new(ctx));
            }
            ctx.left = lists;
            save_next(Box::new(ctx));
        });
    });
    if let Err(e) = spawned {
        tracing::error!("the content blocker could not be prepared: {e}");
        PENDING_LOADS.with(|m| m.borrow_mut().remove(&id));
    }
}

/// Compile and store the lists one after the other: each needs a lot of memory for a moment. The
/// first one comes last, so finding it later means that all of them are there.
fn save_next(mut ctx: Box<LoadCtx>) {
    use glib::translate::IntoGlibPtr;
    // Without any list there is nothing to block.
    let Some(json) = ctx.left.pop() else { return install_filters(*ctx) };
    let Ok(name) = CString::new(ctx.rules.list_name(ctx.left.len())) else { return };
    ctx.name = name;
    let bytes: *mut glib::ffi::GBytes = glib::Bytes::from_owned(json).into_glib_ptr();
    let store = ctx.store.0;
    let name = ctx.name.as_ptr();
    let data = Box::into_raw(ctx);
    // SAFETY: store and name stay alive inside the leaked context until the callback runs; WebKit
    // takes its own reference to `bytes`.
    unsafe {
        wk::webkit_user_content_filter_store_save(
            store,
            name,
            bytes,
            std::ptr::null_mut(),
            Some(on_filter_saved),
            data.cast(),
        );
        glib::ffi::g_bytes_unref(bytes);
    }
}

unsafe extern "C" fn on_filter_saved(
    _source: *mut glib::gobject_ffi::GObject,
    result: *mut gio::ffi::GAsyncResult,
    data: glib::ffi::gpointer,
) {
    // SAFETY: `data` is the Box<LoadCtx> leaked in `save_next`.
    let mut ctx = unsafe { Box::from_raw(data.cast::<LoadCtx>()) };
    let mut error = std::ptr::null_mut();
    // SAFETY: valid store and result from GIO.
    let filter = unsafe { wk::webkit_user_content_filter_store_save_finish(ctx.store.0, result, &mut error) };
    if !error.is_null() {
        // SAFETY: the error is a valid GError we own.
        let message = unsafe { CStr::from_ptr((*error).message) }.to_string_lossy().into_owned();
        tracing::error!("the content blocker could not be compiled: {message}");
        // SAFETY: we own the error.
        unsafe { glib::ffi::g_error_free(error) };
    }
    if !ctx.is_current() {
        return;
    }
    if filter.is_null() {
        // One bad downloaded list must not leave the blocker without the built-in rules.
        if let Some(rules) = ctx.rules.without_lists() {
            load_filter(Rc::clone(&ctx.store), Rc::clone(&ctx.folder), Rc::clone(&ctx.state), rules, ctx.wanted.clone());
        }
        return;
    }
    ctx.filters.push(Filter(filter));
    if ctx.left.is_empty() {
        tracing::info!("content blocker compiled and cached, {} list(s)", ctx.filters.len());
    }
    save_next(ctx);
}

fn install_filters(ctx: LoadCtx) {
    let LoadCtx { store, state, rules, filters, .. } = ctx;
    if !filters.is_empty() {
        remove_stale_filters(&store, rules);
    }
    state.borrow_mut().replace(filters);
}

struct StaleCtx {
    store: Rc<FilterStore>,
    keep: NativeFilter,
}

/// Delete compiled filters left over from older rule lists.
fn remove_stale_filters(store: &Rc<FilterStore>, keep: NativeFilter) {
    let ctx = Box::new(StaleCtx { store: Rc::clone(store), keep });
    // SAFETY: the context is reclaimed in the callback.
    unsafe {
        wk::webkit_user_content_filter_store_fetch_identifiers(
            store.0,
            std::ptr::null_mut(),
            Some(on_identifiers),
            Box::into_raw(ctx).cast(),
        );
    }
}

unsafe extern "C" fn on_identifiers(
    _source: *mut glib::gobject_ffi::GObject,
    result: *mut gio::ffi::GAsyncResult,
    data: glib::ffi::gpointer,
) {
    // SAFETY: leaked in `remove_stale_filters`.
    let ctx = unsafe { Box::from_raw(data.cast::<StaleCtx>()) };
    // SAFETY: valid store/result; returns a NULL-terminated strv we own.
    let ids = unsafe { wk::webkit_user_content_filter_store_fetch_identifiers_finish(ctx.store.0, result) };
    if ids.is_null() {
        return;
    }
    let mut i = 0;
    loop {
        // SAFETY: walking a NULL-terminated array of C strings.
        let id = unsafe { *ids.add(i) };
        if id.is_null() {
            break;
        }
        // SAFETY: `id` is a valid C string inside the strv.
        let name = unsafe { CStr::from_ptr(id) };
        if !name.to_str().is_ok_and(|name| ctx.keep.owns_list(name)) {
            tracing::debug!("removing old content filter {name:?}");
            // SAFETY: the store is alive and copies the name; the callback takes no data.
            unsafe {
                wk::webkit_user_content_filter_store_remove(
                    ctx.store.0,
                    id,
                    std::ptr::null_mut(),
                    Some(on_removed),
                    std::ptr::null_mut(),
                )
            };
        }
        i += 1;
    }
    // SAFETY: frees the strv returned above.
    unsafe { glib::ffi::g_strfreev(ids) };
}

/// The removal needs somebody to tell its end to: WebKit does nothing without it.
unsafe extern "C" fn on_removed(
    store: *mut glib::gobject_ffi::GObject,
    result: *mut gio::ffi::GAsyncResult,
    _data: glib::ffi::gpointer,
) {
    let mut error = std::ptr::null_mut();
    // SAFETY: called by the store, with a result of its own.
    unsafe { wk::webkit_user_content_filter_store_remove_finish(store.cast(), result, &mut error) };
    if !error.is_null() {
        // SAFETY: the error is a valid GError we own.
        let error: glib::Error = unsafe { glib::translate::from_glib_full(error) };
        tracing::debug!("an old content filter stays: {error}");
    }
}

fn start_filter_load(filters_dir: &Path, state: SharedFilter, rules: NativeFilter) {
    let filters_dir = rules.store_dir.as_deref().unwrap_or(filters_dir);
    if let Err(e) = crate::owner_only::create_dir(filters_dir) {
        tracing::warn!("could not create {}: {e}", filters_dir.display());
    }
    let Ok(path) = CString::new(filters_dir.to_string_lossy().as_bytes()) else { return };
    // SAFETY: returns a new GObject reference we own.
    let store = unsafe { wk::webkit_user_content_filter_store_new(path.as_ptr()) };
    if store.is_null() {
        tracing::error!("could not create the content filter store");
        return;
    }
    let (wanted, folder) = (rules.identifier.clone(), Rc::from(filters_dir));
    load_filter(Rc::new(FilterStore(store)), folder, state, rules, wanted);
}

fn load_filter(store: Rc<FilterStore>, folder: Rc<Path>, state: SharedFilter, rules: NativeFilter, wanted: String) {
    let (name, filters, left, prepared) = Default::default();
    load_next(Box::new(LoadCtx { store, folder, state, rules, wanted, name, filters, left, prepared }));
}

/// Look for the list after the ones that were found.
fn load_next(mut ctx: Box<LoadCtx>) {
    let Ok(name) = CString::new(ctx.rules.list_name(ctx.filters.len())) else { return };
    ctx.name = name;
    let store_ptr = ctx.store.0;
    let id_ptr = ctx.name.as_ptr();
    // SAFETY: the context (owning store and name) lives until the callback.
    unsafe {
        wk::webkit_user_content_filter_store_load(
            store_ptr,
            id_ptr as *const c_char,
            std::ptr::null_mut(),
            Some(on_filter_loaded),
            Box::into_raw(ctx).cast(),
        );
    }
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

/// Cache model, chosen from the benchmarks (see `benchmarks/README.md`).
/// `MB_CACHE_MODEL=viewer|browser|document` overrides it for measurements.
fn cache_model() -> CacheModel {
    match std::env::var("MB_CACHE_MODEL").as_deref() {
        Ok("viewer") => CacheModel::DocumentViewer,
        Ok("browser") => CacheModel::WebBrowser,
        Ok("document") => CacheModel::DocumentBrowser,
        _ => CacheModel::DocumentBrowser,
    }
}

pub struct Engine {
    context: Option<webkit2gtk::WebContext>,
    filter: SharedFilter,
    filters_dir: PathBuf,
    rules: NativeFilterFn,
    /// See [`header_flags`]. Web processes get it when they start.
    header_flags: Rc<Cell<u32>>,
    permissions: PermissionAnswers,
    downloads: Rc<RunningDownloads>,
    /// The engine goes on when this window closes before another one of the same profile.
    on_download: Option<glib::SignalHandlerId>,
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let (Some(context), Some(handler)) = (&self.context, self.on_download.take()) {
            context.disconnect(handler);
        }
    }
}

/// The id that a download of the engine gets once it has a place on disk.
type DownloadId = Rc<Cell<Option<u64>>>;

/// The engine's downloads of every window. Some may have ended already.
#[derive(Default)]
struct RunningDownloads(RefCell<Vec<(DownloadId, glib::WeakRef<webkit2gtk::Download>)>>);

impl RunningDownloads {
    /// One list for all windows, for as long as one is open.
    fn shared() -> Rc<Self> {
        thread_local!(static SHARED: RefCell<Weak<RunningDownloads>> = RefCell::default());
        SHARED.with_borrow_mut(|shared| {
            shared.upgrade().unwrap_or_else(|| {
                let new = Rc::default();
                *shared = Rc::downgrade(&new);
                new
            })
        })
    }

    fn add(&self, id: DownloadId, download: &webkit2gtk::Download) {
        let mut list = self.0.borrow_mut();
        list.retain(|(_, d)| d.upgrade().is_some());
        list.push((id, download.downgrade()));
    }

    fn cancel(&self, id: u64) {
        let found = self.0.borrow().iter().find(|(of, _)| of.get() == Some(id)).and_then(|(_, d)| d.upgrade());
        // Outside of the borrow: the engine reports the end right here.
        if let Some(download) = found {
            download.cancel();
        }
    }
}

impl Drop for RunningDownloads {
    /// The last window closed. Told to stop, the engine removes the unfinished file; ended in the
    /// middle of it, it may not.
    fn drop(&mut self) {
        for (_, download) in self.0.take() {
            if let Some(download) = download.upgrade() {
                download.cancel();
            }
        }
    }
}

/// The window gets the keys before its views: see [`install_window_hooks`].
pub fn watch_keys(_view: &WebView, _tell: Rc<dyn Fn(WindowEventSignal)>) {}
pub fn watch_scale(_chrome: &WebView, _tell: Rc<dyn Fn(WindowEventSignal)>) {}

impl Engine {
    /// Per-window engine setup. `chrome` is the top bar (its context is the
    /// shared profile context).
    /// The windows of a profile share the filters, so that a page can go from one to the other.
    pub fn new(
        chrome: &WebView,
        paths: &Paths,
        downloads: DownloadHooks,
        rules: NativeFilterFn,
        beside: Option<&Self>,
    ) -> Self {
        let chrome_wv = chrome.webview();
        draw_with_the_processor(&chrome_wv);
        chrome_wv.load_uri(&crate::protocol::InternalPage::Chrome.load_url());
        draw_when_ready(&chrome_wv);
        draw_whole_columns(&chrome_wv);
        let context = chrome_wv.context();
        let filter: SharedFilter = beside.map(|b| Rc::clone(&b.filter)).unwrap_or_default();
        let header_flags: Rc<Cell<u32>> = Rc::default();
        let running = RunningDownloads::shared();
        let on_download = context.as_ref().map(|ctx| {
            connect_web_extension(ctx, paths.data_dir.join("web-extension"), Rc::clone(&header_flags));
            ctx.set_cache_model(cache_model());
            connect_downloads(ctx, &chrome_wv, downloads, Rc::clone(&filter), Rc::downgrade(&running))
        });
        // Lazy content filter loading: avoid filter I/O and compilation at
        // 0-tab startup or when the blocker is turned off.
        Self {
            context,
            filter,
            filters_dir: paths.filters_dir(),
            rules,
            header_flags,
            permissions: Rc::default(),
            downloads: running,
            on_download,
        }
    }

    /// Stop a download of the engine at once, also when nothing arrives any more.
    pub fn cancel_download(&self, id: u64) {
        self.downloads.cancel(id);
    }

    /// Use these request headers from now on, also in the pages that are open.
    pub fn set_privacy_policy(&self, policy: PrivacyRequestPolicy) {
        let flags = header_flags(policy);
        if self.header_flags.replace(flags) != flags
            && let Some(context) = &self.context
        {
            context.send_message_to_all_extensions(&UserMessage::new("policy", Some(&flags.to_variant())));
        }
    }

    /// Load the filter for the current settings and lists, unless it is the one in use.
    fn ensure_filter_loaded(&self) {
        let Some(rules) = (self.rules)() else { return };
        let mut state = self.filter.borrow_mut();
        if state.wanted.as_ref() == Some(&rules.identifier) {
            return;
        }
        state.wanted = Some(rules.identifier.clone());
        drop(state);
        start_filter_load(&self.filters_dir, Rc::clone(&self.filter), rules);
    }

    /// Show the browser's own menu in a page instead of WebKit's, which ignores
    /// the theme and the language of the browser.
    pub fn attach_menu(&self, view: &WebView, signal: Rc<dyn Fn(TabSignal)>) {
        leave_room(&view.webview());
        view.webview().connect_context_menu(move |_, menu, event, hit| {
            // Opened with the keyboard there is no pointer to follow.
            let (x, y) = in_our_pixels(event.coords().unwrap_or((8.0, 8.0)), text_size());
            signal(TabSignal::ContextMenu(WebContextMenuInfo {
                x,
                y,
                link_url: hit.link_uri().map(String::from),
                image_url: hit.image_uri().map(String::from),
                can_copy_image: true,
                // From `linux_extension.c`.
                selection_text: menu
                    .user_data()
                    .and_then(|text| text.get::<String>())
                    .filter(|text| !text.trim().is_empty()),
                is_editable: hit.context_is_editable(),
            }));
            true
        });
    }

    /// Install native hooks on a website tab.
    pub fn attach_tab(&self, view: &WebView, hooks: TabHooks, _owner: Owner) {
        let options = LAST_OPTIONS.with(Cell::take);
        let wv = view.webview();
        if let Some(window) = wv.toplevel() {
            linux_gtk_gl::draw_with_the_card(&window, true);
        }
        tune_settings(&wv, options);
        leave_room(&wv);
        draw_when_ready(&wv);
        swipe_when_used(&wv);
        linux_copy::give_pictures(&wv);
        if WebViewExt::settings(&wv).is_some_and(|settings| draws_without_compositing(&settings)) {
            run_at_start(view, crate::page_scripts::FULL_SCREEN_PICTURE);
        }
        if let Some(opts) = options
            && let Some(cm) = self.context.as_ref().and_then(|c| c.cookie_manager())
        {
            cm.set_accept_policy(if opts.block_third_party_cookies {
                CookieAcceptPolicy::NoThirdParty
            } else {
                CookieAcceptPolicy::Always
            });
        }
        route_downloads(&wv, Rc::clone(&hooks.signal));

        // Content filter: attach/detach per page (paused sites), loading lazily
        // only when the blocker is actually enabled.
        let initial_url = wv.uri().map(|u| u.to_string()).unwrap_or_default();
        let entry = TabEntry {
            view: wv.downgrade(),
            signal: Rc::clone(&hooks.signal),
            filter_active: Rc::clone(&hooks.filter_active),
            attached: Cell::new(false),
        };
        {
            let mut state = self.filter.borrow_mut();
            state.prune();
            state.tabs.push(entry);
            if let Some(entry) = state.tabs.last() {
                state.apply(entry, &initial_url);
            }
        }
        if (hooks.filter_active)("") || (hooks.filter_active)(&initial_url) {
            self.ensure_filter_loaded();
        }
        let filter = Rc::clone(&self.filter);
        wv.connect_load_changed(move |wv, event| {
            if matches!(event, LoadEvent::Started | LoadEvent::Redirected | LoadEvent::Committed) {
                let url = wv.uri().map(|u| u.to_string()).unwrap_or_default();
                let state = filter.borrow();
                if let Some(entry) = state.tabs.iter().find(|t| t.view.upgrade().as_ref() == Some(wv)) {
                    state.apply(entry, &url);
                }
            }
        });

        self.attach_menu(view, Rc::clone(&hooks.signal));
        linux_questions::attach(&wv, &hooks);

        // Our own error page on TLS or load errors.
        // WebKit has no ids for loads: count the ones that start. It reports the main frame only.
        let loads = Rc::new(RefCell::new((0u64, LoadTracker::new(hooks.loads.clone()))));
        let tracked = Rc::clone(&loads);
        let signal = Rc::clone(&hooks.signal);
        let waiting = Rc::new(Cell::new(false));
        let answered = Rc::clone(&waiting);
        wv.connect_load_changed(move |wv, event| {
            answered.set(matches!(event, LoadEvent::Started | LoadEvent::Redirected));
            let (count, tracker) = &mut *tracked.borrow_mut();
            match event {
                LoadEvent::Started => {
                    *count += 1;
                    if let Some(load) = tracker.started(*count, &wv.uri().unwrap_or_default()) {
                        signal(TabSignal::LoadStarted(load));
                    }
                }
                LoadEvent::Finished => {
                    tracker.finished(*count, LoadEnd::Done);
                }
                _ => {}
            }
        });
        let failed = move |end| {
            let (count, tracker) = &mut *loads.borrow_mut();
            tracker.finished(*count, end)
        };
        let tls_failed = failed.clone();
        let signal = Rc::clone(&hooks.signal);
        wv.connect_load_failed_with_tls_errors(move |_, failing_uri, _, problems| {
            if failing_uri.starts_with("https://") {
                if let Some((_, load)) = tls_failed(LoadEnd::Failed) {
                    signal(TabSignal::NavigationFailed {
                        url: failing_uri.to_string(),
                        code: certificate_error_code(problems).to_string(),
                        load,
                    });
                }
                return true;
            }
            false
        });
        let signal = Rc::clone(&hooks.signal);
        wv.connect_load_failed(move |wv, _, failing_uri, err| {
            if err.matches(NetworkError::Cancelled) && wv.is_loading() {
                signal(TabSignal::LoadReplaced);
            }
            // The page did not fail: the load was stopped, its response became a download, or the media
            // player takes over (an address that is a video or a sound, also of a file here).
            if err.matches(NetworkError::Cancelled)
                || err.matches(PolicyError::FrameLoadInterruptedByPolicyChange)
                || err.matches(PluginError::WillHandleLoad)
            {
                return false;
            }
            if failing_uri.starts_with("http://") || failing_uri.starts_with("https://") {
                let Some((_, load)) = failed(LoadEnd::Failed) else { return true };
                let code = load_error_code(err);
                signal(TabSignal::NavigationFailed {
                    url: failing_uri.to_string(),
                    code: code.to_string(),
                    load,
                });
                return true;
            }
            // A site can't send people to a file, a script or another program. WebKit writes its
            // own text about that into the page, or nothing at all.
            if !crate::protocol::is_internal(failing_uri) {
                let Some((url, load)) = failed(LoadEnd::Failed) else { return true };
                signal(TabSignal::NavigationFailed {
                    url,
                    code: "ERR_UNSAFE_REDIRECT".to_string(),
                    load,
                });
                return true;
            }
            false
        });

        // The window doesn't get the clicks and the scrolling that a page takes.
        wv.connect_button_press_event(|_, _| {
            super::note_input();
            glib::Propagation::Proceed
        });
        wv.connect_scroll_event(|_, _| {
            super::note_input();
            glib::Propagation::Proceed
        });
        wv.connect_touch_event(|_, _| {
            super::note_input();
            glib::Propagation::Proceed
        });

        // The process of the page is gone. Without this the tab would load, or stay blank, for good.
        let signal = Rc::clone(&hooks.signal);
        let loads = hooks.loads.clone();
        wv.connect_web_process_terminated(move |wv, reason| {
            let url = wv.uri().unwrap_or_default().to_string();
            if reason != WebProcessTerminationReason::TerminatedByApi && url.starts_with("http") {
                tracing::warn!("the process of a page ended: {reason:?}");
                let over_limit = reason == WebProcessTerminationReason::ExceededMemoryLimit;
                let code = crate::loads::webkitgtk_end_code(over_limit, !waiting.get(), plays_sound());
                signal(TabSignal::NavigationFailed { url, code: code.to_string(), load: loads.begin() });
            }
        });

        // Audio.
        let signal = Rc::clone(&hooks.signal);
        wv.connect_is_playing_audio_notify(move |wv| signal(TabSignal::PlayingAudio(wv.is_playing_audio())));

        // Ctrl+Scroll zoom (smooth and discrete wheels).
        let signal = Rc::clone(&hooks.signal);
        wv.add_events(gdk::EventMask::SCROLL_MASK | gdk::EventMask::SMOOTH_SCROLL_MASK);
        wv.connect_scroll_event(move |_, event| {
            if !event.state().contains(gdk::ModifierType::CONTROL_MASK) {
                return glib::Propagation::Proceed;
            }
            let step = match event.direction() {
                gdk::ScrollDirection::Up => 1,
                gdk::ScrollDirection::Down => -1,
                gdk::ScrollDirection::Smooth => {
                    let (_, dy) = event.delta();
                    if dy < 0.0 {
                        1
                    } else if dy > 0.0 {
                        -1
                    } else {
                        0
                    }
                }
                _ => 0,
            };
            if step != 0 {
                signal(TabSignal::ZoomStep(step));
            }
            glib::Propagation::Stop
        });

        // A video in full screen: WebKit takes the window there and back, but not our bars.
        let signal = Rc::clone(&hooks.signal);
        let draws_late = !draws_when_asked();
        wv.connect_enter_fullscreen(move |wv| {
            signal(TabSignal::FullScreen(true));
            if draws_late {
                draw_for_full_screen(wv);
            }
            false
        });
        let signal = Rc::clone(&hooks.signal);
        wv.connect_leave_fullscreen(move |_| {
            signal(TabSignal::FullScreen(false));
            false
        });

        // window.close() from the page (wry destroys the widget itself).
        let signal = Rc::clone(&hooks.signal);
        wv.connect_close(move |_| signal(TabSignal::CloseRequested));

        // New windows: links open as tabs; scripted popups get a real window.
        let answers = Rc::clone(&self.permissions);
        wv.connect_create(move |wv, action| on_create(wv, action, &hooks, &answers));
    }

    /// Re-evaluate the content filter on every tab (blocker switched on/off, a
    /// site paused/resumed, or other rules).
    pub fn refresh_filters(&self) {
        let wanted = {
            let mut state = self.filter.borrow_mut();
            state.prune();
            state.apply_all();
            state.tabs.iter().any(TabEntry::wants_filter)
        };
        if wanted {
            self.ensure_filter_loaded();
        }
    }

    pub fn set_muted(&self, view: &WebView, muted: bool) {
        view.webview().set_is_muted(muted);
    }

    /// Remove engine data. `done(success)` may run on another thread.
    pub fn clear_data(&self, _chrome: &WebView, kinds: ClearKinds, done: Box<dyn FnOnce(bool) + Send>) {
        if kinds.permissions || kinds.everything {
            self.permissions.borrow_mut().clear();
        }
        let Some(manager) = self.context.as_ref().and_then(|c| c.website_data_manager()) else {
            done(false);
            return;
        };
        let mut types = WebsiteDataTypes::empty();
        if kinds.cache || kinds.everything {
            types |= WebsiteDataTypes::MEMORY_CACHE
                | WebsiteDataTypes::DISK_CACHE
                | WebsiteDataTypes::OFFLINE_APPLICATION_CACHE
                | WebsiteDataTypes::DOM_CACHE
                | WebsiteDataTypes::SERVICE_WORKER_REGISTRATIONS;
        }
        if kinds.cookies || kinds.everything {
            types |= WebsiteDataTypes::COOKIES
                | WebsiteDataTypes::LOCAL_STORAGE
                | WebsiteDataTypes::SESSION_STORAGE
                | WebsiteDataTypes::INDEXEDDB_DATABASES
                | WebsiteDataTypes::WEBSQL_DATABASES
                | WebsiteDataTypes::HSTS_CACHE
                | WebsiteDataTypes::PLUGIN_DATA
                | WebsiteDataTypes::DEVICE_ID_HASH_SALT
                | WebsiteDataTypes::ITP;
        }
        if types.is_empty() {
            done(true);
            return;
        }
        let timespan = match kinds.since_epoch_secs {
            Some(s) => glib::TimeSpan::from_seconds((crate::storage::unix_now() - s).max(1)),
            None => glib::TimeSpan::from_seconds(0),
        };
        manager.clear(types, timespan, None::<&gio::Cancellable>, move |result| {
            if let Err(e) = &result {
                tracing::warn!("clearing browsing data failed: {e}");
            }
            done(result.is_ok());
        });
    }
}

/// Use on-demand GPU compositing when hardware acceleration is enabled so flat
/// chrome/NTP views do not spin up GL/EGL contexts unnecessarily on startup.
fn apply_hw_accel_policy(wv: &webkit2gtk::WebView) {
    if std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_none()
        && let Some(settings) = WebViewExt::settings(wv)
    {
        settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::OnDemand);
    }
}

/// Where the card can only be used with our help, it is for websites: the top bar is always there and our
/// pages are flat, so they stay as they were, which costs nothing at rest (the card takes some 25 MB there
/// with an empty window). Panels and pages of ours share these settings with the top bar; websites don't.
///
/// To be called before the first address of the view. The engine decides once, when it makes the page, how
/// it will be drawn: a page that hears of it later stays empty.
fn draw_with_the_processor(wv: &webkit2gtk::WebView) {
    if !linux_gtk_gl::helped() {
        apply_hw_accel_policy(wv);
    } else if let Some(settings) = WebViewExt::settings(wv) {
        settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Never);
    }
}

/// Whether the engine has nothing to composite a page with: no graphics card or acceleration off (see
/// [`prepare_environment`]), or a card that GTK couldn't use for OpenGL, as on a Raspberry Pi 4. Only the
/// engine knows the last one: it says that its policy is "never".
fn draws_without_compositing(settings: &webkit2gtk::Settings) -> bool {
    let set = ["WEBKIT_DISABLE_COMPOSITING_MODE", "WEBKIT_DISABLE_DMABUF_RENDERER"];
    set.iter().any(|name| std::env::var_os(name).is_some()) || settings.hardware_acceleration_policy() == HardwareAccelerationPolicy::Never
}

/// Without compositing, the first animation between two states of a page (`startViewTransition`)
/// or between two pages (`@view-transition`) ends the process that draws it, and before 2.54 the whole
/// browser, because WebKit has nothing to draw it with: <https://bugs.webkit.org/show_bug.cgi?id=324730>.
/// Without them pages just change.
fn keep_view_transitions_out(wv: &webkit2gtk::WebView, settings: &webkit2gtk::Settings) {
    if !draws_without_compositing(settings) {
        return;
    }
    // WebKitGTK 2.54 no longer lets them be turned off: a script in every page does it there.
    if !set_features(settings, &[c"ViewTransitions", c"CrossDocumentViewTransitions"], false)
        && let Some(manager) = wv.user_content_manager()
    {
        add_at_start(&manager, crate::page_scripts::NO_VIEW_TRANSITIONS);
    }
}

/// WebKit has the style that [`crate::dark_sites`] uses, and lets no page use it unless it is asked to.
pub const DARKENS_BY_ITSELF: bool = false;

pub fn darken(view: &WebView, on: bool) {
    if let Some(settings) = webkit2gtk::WebViewExt::settings(&view.webview()) {
        set_features(&settings, &[c"ColorFilter"], on);
    }
}

/// Turn features of WebKit on or off that have no setting of their own. An engine without them goes on
/// as it is. Whether it had them all.
fn set_features(settings: &webkit2gtk::Settings, names: &[&CStr], on: bool) -> bool {
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    type New = unsafe extern "C" fn() -> *mut c_void;
    type Length = unsafe extern "C" fn(*mut c_void) -> usize;
    type Get = unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void;
    type Name = unsafe extern "C" fn(*mut c_void) -> *const c_char;
    type Set = unsafe extern "C" fn(*mut webkit2gtk::ffi::WebKitSettings, *mut c_void, glib::ffi::gboolean);
    type Free = unsafe extern "C" fn(*mut c_void);
    // SAFETY: WebKitGTK has these functions, with these signatures, since 2.42. They are looked up
    // so that the program still starts with an older one. The list is freed once, at the end, and
    // nothing of it is kept.
    unsafe {
        let functions = [
            c"webkit_settings_get_all_features",
            c"webkit_feature_list_get_length",
            c"webkit_feature_list_get",
            c"webkit_feature_get_identifier",
            c"webkit_settings_set_feature_enabled",
            c"webkit_feature_list_unref",
        ]
        .map(|name| dlsym(std::ptr::null_mut(), name.as_ptr()));
        if functions.iter().any(|function| function.is_null()) {
            return false;
        }
        let [new, length, get, name, set, free] = functions;
        let new: New = std::mem::transmute(new);
        let length: Length = std::mem::transmute(length);
        let get: Get = std::mem::transmute(get);
        let name: Name = std::mem::transmute(name);
        let set: Set = std::mem::transmute(set);
        let free: Free = std::mem::transmute(free);
        let features = new();
        if features.is_null() {
            return false;
        }
        let mut found = 0;
        for feature in (0..length(features)).map(|index| get(features, index)) {
            let name = name(feature);
            if !name.is_null() && names.contains(&CStr::from_ptr(name)) {
                set(settings.as_ptr(), feature, glib::ffi::gboolean::from(on));
                found += 1;
            }
        }
        free(features);
        found == names.len()
    }
}

/// The plugins of the GStreamer that the engine uses. None where they aren't next to its library (Nix) or
/// the person names another folder: nothing is known then.
fn media_plugins() -> Option<PathBuf> {
    if ["GST_PLUGIN_SYSTEM_PATH_1_0", "GST_PLUGIN_SYSTEM_PATH", "GST_PLUGIN_PATH_1_0", "GST_PLUGIN_PATH"].iter().any(|name| std::env::var_os(name).is_some()) {
        return None;
    }
    let maps = std::fs::read_to_string("/proc/self/maps").ok()?;
    let library = maps.lines().find_map(|line| line.find('/').map(|at| &line[at..]).filter(|path| path.contains("/libgstreamer-1.0.so")))?;
    Some(Path::new(library).parent()?.join("gstreamer-1.0")).filter(|plugins| plugins.is_dir())
}

/// Whether GStreamer has the plugin that finds the sound card. WebKitGTK ends the process of a page
/// with sound or video without it, and on Arch and openSUSE it is a package of its own.
fn plays_sound() -> bool {
    media_plugins().is_none_or(|plugins| plugins.join("libgstautodetect.so").exists())
}

/// The package that the system lacks to play videos, by the files on the disk. None: nothing is missing,
/// or nothing is known. It only looks: a few files, when a page with videos or a page of ours asks.
pub fn missing_codecs() -> Option<Missing> {
    let plugins = media_plugins()?;
    let os_release = std::fs::read_to_string("/etc/os-release").or_else(|_| std::fs::read_to_string("/usr/lib/os-release")).unwrap_or_default();
    // SAFETY: `statvfs` fills the structure when it returns 0, and only then it is read.
    let sealed = unsafe {
        let mut of_usr = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
        libc::statvfs(c"/usr".as_ptr(), of_usr.as_mut_ptr()) == 0 && of_usr.assume_init().f_flag & libc::ST_RDONLY != 0
    };
    let read_only = sealed || Path::new("/run/ostree-booted").exists();
    crate::codecs::missing(&os_release, read_only, |plugin| plugins.join(plugin).exists())
}

/// Lean per-tab settings: no legacy storage APIs, no hyperlink auditing pings,
/// on-demand hardware compositing, and native WebGL/WebRTC privacy toggles.
fn tune_settings(wv: &webkit2gtk::WebView, options: Option<EngineOptions>) {
    // Ours has the settings of the top bar.
    if !options.is_some_and(|opts| opts.is_ours) {
        apply_hw_accel_policy(wv);
    }
    if let Some(settings) = WebViewExt::settings(wv) {
        settings.set_enable_hyperlink_auditing(false);
        // IndexedDB: the old Web SQL that this was for is gone from WebKit.
        settings.set_enable_html5_database(options.is_some_and(|opts| opts.site_databases));
        settings.set_enable_offline_web_application_cache(false);
        settings.set_enable_smooth_scrolling(true);
        keep_view_transitions_out(wv, &settings);
        if let Some(opts) = options {
            settings.set_enable_webgl(!opts.block_webgl);
            settings.set_enable_webrtc(!opts.webrtc_ip_protection);
        }
    }
}

/// For a view with a web process of its own (the others share one that already runs). WebKit
/// answers the first drawing of a view by waiting up to half a second for its picture. A web
/// process that is starting cannot send one: it needs an answer of this very thread first, so
/// nothing moves until the time runs out. Draw only the background until it starts to load.
/// WebKitGTK 2.54 no longer waits, and there the first picture is never sent again: one that came
/// before the load and wasn't drawn left the page, or our whole window, empty for good.
fn draw_when_ready(wv: &webkit2gtk::WebView) {
    // SAFETY: they only read numbers.
    if unsafe { (wk::webkit_get_major_version(), wk::webkit_get_minor_version()) } >= (2, 54) {
        return;
    }
    let compositing = std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_none();
    let handlers = Rc::new(RefCell::new(Vec::new()));
    let drawing = wv.connect_draw(|wv, cr| {
        let color = wv.background_color();
        cr.set_source_rgba(color.red(), color.green(), color.blue(), color.alpha());
        let _ = cr.paint();
        glib::Propagation::Stop
    });
    let ready = Rc::clone(&handlers);
    let loading = wv.connect_load_changed(move |wv, event| {
        if event == LoadEvent::Started {
            for handler in ready.take() {
                wv.disconnect(handler);
            }
            // A composited picture that was not drawn holds the next ones back. The others ask for
            // a drawing themselves, and doing it before there is one means waiting for it.
            if compositing {
                wv.queue_draw();
            }
        }
    });
    handlers.borrow_mut().extend([drawing, loading]);
}

/// Has every part of the window that is drawn again reach from its top to its bottom.
///
/// WebKitGTK before 2.54.2 turns a composited picture upside down before it cuts out the part that was
/// asked for (`AcceleratedBackingStore::Buffer::paint`), wherever the picture comes through ordinary memory:
/// on X11 with any graphics card. So it drew the mirrored place, and the asked one stayed empty: dark flashes
/// where a panel closed, and a row of the open sidebar cut off. A whole column is its own mirror image.
fn draw_whole_columns(wv: &webkit2gtk::WebView) {
    // SAFETY: they only read numbers.
    let version = unsafe { (wk::webkit_get_major_version(), wk::webkit_get_minor_version(), wk::webkit_get_micro_version()) };
    if version >= (2, 54, 2) || std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_some() {
        return;
    }
    let watch = |wv: &webkit2gtk::WebView| {
        if let Some(window) = wv.toplevel().and_then(|window| window.window()) {
            in_whole_columns(&window);
        }
    };
    if wv.is_realized() {
        watch(wv);
    } else {
        wv.connect_realize(watch);
    }
}

/// Also for the engine test, which has no graphics card to show the mistake with.
pub fn in_whole_columns(window: &gdk::Window) {
    // SAFETY: a live window. The function keeps nothing, and goes with the window.
    unsafe { gdk::ffi::gdk_window_set_invalidate_handler(window.as_ptr(), Some(whole_columns)) };
}

/// GDK asks this before it notes which part of a window has to be drawn again.
unsafe extern "C" fn whole_columns(window: *mut gdk::ffi::GdkWindow, region: *mut gtk::cairo::ffi::cairo_region_t) {
    // SAFETY: GDK gives a live window and the region that it is going to use, for this call only.
    let (height, region) = unsafe { (gdk::ffi::gdk_window_get_height(window), gtk::cairo::Region::from_raw_none(region)) };
    let columns: Vec<_> = (0..region.num_rectangles()).map(|index| region.rectangle(index)).collect();
    for part in columns {
        let _ = region.union_rectangle(&gtk::cairo::RectangleInt::new(part.x(), 0, part.width(), height));
    }
}

/// Pages after a sideways swipe that still get a picture for the next one.
const SWIPE_PICTURES: u8 = 8;

/// Two fingers sideways go back and forward. While that is on, WebKit keeps a picture of every
/// page left behind (about 4 MB each, up to 400 MB) in the browser process, so it is on only for
/// people who use it: the first sideways scroll of a touchpad, or a touch, turns it on in time
/// for that same swipe. Only the picture of the pages visited before is missing.
fn swipe_when_used(wv: &webkit2gtk::WebView) {
    let left = Rc::new(Cell::new(0));
    let used = {
        let left = Rc::clone(&left);
        move |wv: &webkit2gtk::WebView| {
            if left.replace(SWIPE_PICTURES) == 0
                && let Some(settings) = WebViewExt::settings(wv)
            {
                settings.set_enable_back_forward_navigation_gestures(true);
            }
        }
    };
    let swiped = used.clone();
    wv.connect_scroll_event(move |wv, event| {
        let (dx, dy) = event.delta();
        let touchpad = event.source_device().is_some_and(|d| d.source() == gdk::InputSource::Touchpad);
        if touchpad && dx.abs() > dy.abs() {
            swiped(wv);
        }
        glib::Propagation::Proceed
    });
    wv.connect_touch_event(move |wv, event| {
        if event.event_type() == gdk::EventType::TouchBegin {
            used(wv);
        }
        glib::Propagation::Proceed
    });
    wv.connect_load_changed(move |wv, event| {
        if event != LoadEvent::Committed || left.get() == 0 {
            return;
        }
        left.set(left.get() - 1);
        if left.get() == 0
            && let Some(settings) = WebViewExt::settings(wv)
        {
            settings.set_enable_back_forward_navigation_gestures(false);
        }
    });
}

/// `create` signal: `target="_blank"` links become tabs; `window.open()`
/// becomes a small window if the page asked for a sized popup (sign-in
/// flows), otherwise a tab.
fn on_create(
    opener: &webkit2gtk::WebView,
    action: &webkit2gtk::NavigationAction,
    hooks: &TabHooks,
    answers: &PermissionAnswers,
) -> Option<gtk::Widget> {
    let action = action.clone();
    let url = action.request().and_then(|r| r.uri()).map(|u| u.to_string()).unwrap_or_default();
    if action.navigation_type() == NavigationType::LinkClicked {
        if !url.is_empty() {
            (hooks.signal)(TabSignal::OpenTab(url));
        }
        return None;
    }
    if !crate::navigation::may_open_window(&url) {
        return None;
    }
    Some(create_popup(opener, hooks.clone(), Rc::clone(answers), url).upcast())
}

/// A scripted popup. It shares the opener's web process (and content filter),
/// so `window.opener` keeps working. Shown once WebKit knows the requested
/// window features; a plain `window.open(url)` turns into a tab instead, unless its page waits for an
/// answer (`navigation::answers_its_opener`).
///
/// It has no address bar, so its title starts with the site, and permissions, messages and
/// certificates are treated as in a tab.
fn create_popup(
    opener: &webkit2gtk::WebView,
    hooks: TabHooks,
    answers: PermissionAnswers,
    requested: String,
) -> webkit2gtk::WebView {
    let popup = webkit2gtk::WebView::with_related_view(opener);
    linux_chooser::attach(&popup, Rc::clone(&hooks.text));
    linux_copy::give_pictures(&popup);
    linux_questions::attach_window(&popup, &hooks, &answers);
    let text = Rc::clone(&hooks.text);
    popup.connect_load_failed_with_tls_errors(move |popup, url, _, _| {
        let host = crate::navigation::host_of(url).unwrap_or_default();
        let part = |key: &str| glib::markup_escape_text(&text(key).replace("{host}", &host)).to_string();
        let (title, body) = (part("errorPage.certTitle"), part("errorPage.certBody"));
        let page = format!(
            "<!doctype html><meta charset=\"utf-8\"><meta name=\"color-scheme\" content=\"light dark\">\
             <title>{title}</title><body style=\"font:15px sans-serif;margin:32px;line-height:1.5\">\
             <h1 style=\"font-size:20px\">{title}</h1><p>{body}</p>"
        );
        popup.load_alternate_html(&page, url, None);
        true
    });
    // The address of a load that has shown nothing yet would name a site next to the page of another.
    let shown = Rc::new(RefCell::new(String::new()));
    let name = move |popup: &webkit2gtk::WebView, shown: &str| {
        if let Some(window) = popup.toplevel().and_then(|w| w.downcast::<gtk::Window>().ok()) {
            window.set_title(&crate::navigation::window_title(shown, popup.title().as_deref().unwrap_or("")));
        }
    };
    let address = Rc::clone(&shown);
    popup.connect_load_changed(move |popup, event| {
        if event == LoadEvent::Committed {
            address.replace(popup.uri().unwrap_or_default().to_string());
            name(popup, &address.borrow());
        }
    });
    let address = Rc::clone(&shown);
    popup.connect_title_notify(move |popup| name(popup, &address.borrow()));
    let signal = Rc::clone(&hooks.signal);
    let toplevel = opener.toplevel().and_then(|w| w.downcast::<gtk::Window>().ok());
    let opener_size = (opener.allocated_width(), opener.allocated_height());
    let tab_signal = Rc::clone(&signal);
    popup.connect_ready_to_show(move |popup| {
        let (mut width, mut height) = (520, 640);
        let mut sized = false;
        if let Some(props) = popup.window_properties() {
            let geometry = props.geometry();
            if geometry.width() > 100 && geometry.height() > 100 {
                width = geometry.width().min(1600);
                height = geometry.height().min(1200);
                // A plain `window.open(url)` reports the opener's own size
                // and every bar visible; a popup asks for less.
                let smaller = geometry.width() + 8 < opener_size.0 || geometry.height() + 8 < opener_size.1;
                sized = smaller;
            }
            sized |= !(props.is_toolbar_visible() && props.is_menubar_visible() && props.is_locationbar_visible());
        }
        // The popup has not committed a page yet: the requested address is
        // the one to open.
        let url = popup.uri().map(|u| u.to_string()).filter(|u| !u.is_empty()).unwrap_or_else(|| requested.clone());
        if !sized && !crate::navigation::answers_its_opener(&url) {
            popup.stop_loading();
            tab_signal(TabSignal::OpenTab(url));
            // SAFETY: the popup was never shown; destroying it frees it.
            unsafe { popup.destroy() };
            return;
        }
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_default_size(width, height);
        if let Some(parent) = &toplevel {
            window.set_transient_for(Some(parent));
            // The end of a private window ends its session, also here.
            window.set_destroy_with_parent(true);
            window.set_position(gtk::WindowPosition::CenterOnParent);
        }
        window.add(popup);
        let w = window.clone();
        popup.connect_close(move |_| w.close());
        name(popup, &shown.borrow());
        window.connect_realize(|window| linux_gtk_gl::draw_with_the_card(window, false));
        window.show_all();
        tab_signal(TabSignal::PopupOpened);
    });
    // Nested popups from the popup itself.
    decide_navigation_of(&popup, Rc::new(|url| !crate::protocol::is_internal(url)), signal);
    popup.connect_create(move |p, action| on_create(p, action, &hooks, &answers));
    popup
}

// File names announced by responses we sent to the download manager, by URL.
// WebKitGTK picks the destination itself for these (it never asks
// `decide-destination`), so the name is passed along to `download-started`.
thread_local! {
    static SUGGESTED_NAMES: RefCell<std::collections::HashMap<String, String>> = RefCell::default();
}

/// Tell when a page gets another address, or another place in its history, without a load.
pub fn watch_address(view: &WebView, signal: Rc<dyn Fn(TabSignal)>) -> AddressWatch {
    let view = view.webview();
    let moved = Rc::clone(&signal);
    view.connect_uri_notify(move |_| moved(TabSignal::AddressChanged));
    if let Some(list) = view.back_forward_list() {
        list.connect_local("changed", false, move |_| {
            signal(TabSignal::AddressChanged);
            None
        });
    }
    AddressWatch
}

/// Answers what a view may load. `wry` would do it, but only tells the address: WebKit follows a link
/// in the same tab whatever the button and the keys were.
pub fn decide_navigation(view: &WebView, may_load: Rc<dyn Fn(&str) -> bool>, signal: Rc<dyn Fn(TabSignal)>) {
    decide_navigation_of(&view.webview(), may_load, signal);
}

fn decide_navigation_of(
    view: &webkit2gtk::WebView,
    may_load: Rc<dyn Fn(&str) -> bool>,
    signal: Rc<dyn Fn(TabSignal)>,
) {
    view.connect_decide_policy(move |view, decision, kind| {
        if !matches!(kind, PolicyDecisionType::NavigationAction | PolicyDecisionType::NewWindowAction) {
            return false;
        }
        let action = decision.downcast_ref::<NavigationPolicyDecision>().and_then(|d| d.navigation_action());
        let Some((action, url)) = action.and_then(|a| Some((a.request()?.uri()?, a))).map(|(url, a)| (a, url)) else {
            return false;
        };
        // A page can make up a click with any key, but not the person who clicks.
        if action.navigation_type() == NavigationType::LinkClicked && action.is_user_gesture() && super::opens_in_tab(&url)
        {
            let keys = gdk::ModifierType::from_bits_truncate(action.modifiers());
            let shift = keys.contains(gdk::ModifierType::SHIFT_MASK);
            let command = keys.contains(gdk::ModifierType::CONTROL_MASK);
            let own_tab = match LinkClick::of(action.mouse_button() == 2, command, shift) {
                Some(click) => Some(TabSignal::OpenLink { url: url.to_string(), click }),
                // As in the other engines: a tab on screen.
                None => shift.then(|| TabSignal::OpenTab(url.to_string())),
            };
            if let Some(own_tab) = own_tab {
                decision.ignore();
                signal(own_tab);
                return true;
            }
        }
        let is_outside = prompts::outside_address(&url).is_some();
        if kind == PolicyDecisionType::NewWindowAction && !is_outside {
            return false; // `on_create` answers
        }
        if !may_load(&url) {
            decision.ignore();
        } else if is_outside {
            decision.ignore();
            let clicked = action.is_user_gesture();
            let address = view.uri().unwrap_or_default().to_string();
            let ask = Ask::Outside { url: url.to_string(), clicked };
            signal(TabSignal::Asks(Question { id: prompts::hold(|_| {}), address, ask }));
        } else {
            decision.use_();
        }
        true
    });
}

/// WebKitGTK ignores responses it can't display (the page stays blank) and
/// shows attachments inline when it can: send both to the download manager.
fn route_downloads(wv: &webkit2gtk::WebView, signal: Rc<dyn Fn(TabSignal)>) {
    wv.connect_decide_policy(move |wv, decision, kind| {
        if kind != PolicyDecisionType::Response {
            return false;
        }
        let Some(response) = decision.downcast_ref::<ResponsePolicyDecision>() else { return false };
        let Some(info) = response.response() else { return false };
        let disposition = info.http_headers().and_then(|h| h.one("Content-Disposition"));
        let attachment =
            disposition.as_deref().is_some_and(|v| v.trim_start().to_ascii_lowercase().starts_with("attachment"));
        if attachment || !response.is_mime_type_supported() {
            let url = info.uri().unwrap_or_default().to_string();
            // Not for a frame.
            if !attachment && wv.uri().is_some_and(|page| page == url) {
                let declared = info.mime_type().unwrap_or_default().to_string();
                let is_here = url.starts_with("file:");
                signal(TabSignal::NotShown { url, declared });
                if is_here {
                    decision.ignore();
                    return true;
                }
            }
            if let (Some(uri), Some(header)) = (info.uri(), disposition.as_deref()) {
                let name = crate::downloads::file_name_for_response(header, &uri);
                if !name.is_empty() {
                    SUGGESTED_NAMES.with(|m| {
                        let mut m = m.borrow_mut();
                        if m.len() > 32 {
                            m.clear();
                        }
                        m.insert(uri.to_string(), name);
                    });
                }
            }
            decision.download();
            return true;
        }
        false
    });
}

/// What is wrong with a certificate, in the words of the other engines. Of several problems the
/// gravest one, in the order of Chromium.
fn certificate_error_code(problems: gio::TlsCertificateFlags) -> &'static str {
    use gio::TlsCertificateFlags as Problem;
    [
        (Problem::REVOKED, "ERR_CERT_REVOKED"),
        (Problem::UNKNOWN_CA, "ERR_CERT_AUTHORITY_INVALID"),
        (Problem::BAD_IDENTITY, "ERR_CERT_COMMON_NAME_INVALID"),
        (Problem::INSECURE, "ERR_CERT_WEAK_SIGNATURE_ALGORITHM"),
        (Problem::EXPIRED, "ERR_CERT_DATE_INVALID"),
        (Problem::NOT_ACTIVATED, "ERR_CERT_DATE_INVALID"),
    ]
    .into_iter()
    .find(|(problem, _)| problems.contains(*problem))
    .map_or("ERR_CERT_INVALID", |(_, code)| code)
}

/// Map a failed load to the error codes shared with the other engines. The error type comes
/// first: messages are translated to the language of the system.
fn load_error_code(err: &glib::Error) -> &'static str {
    if err.matches(PolicyError::CannotUseRestrictedPort) {
        return "ERR_ADDRESS_INVALID";
    }
    if err.kind::<gio::ResolverError>().is_some() {
        return "ERR_NAME_NOT_RESOLVED";
    }
    match err.kind::<gio::TlsError>() {
        Some(gio::TlsError::BadCertificate) => return "ERR_CERT_AUTHORITY_INVALID",
        Some(gio::TlsError::CertificateRequired) => return "ERR_BAD_SSL_CLIENT_AUTH_CERT",
        Some(gio::TlsError::Eof) => return "ERR_CONNECTION_CLOSED",
        // Also what a server without TLS answers.
        Some(_) => return "ERR_SSL_PROTOCOL_ERROR",
        None => {}
    }
    match err.kind::<gio::IOErrorEnum>() {
        // A load that was stopped has WebKit's own error: this one got no answer.
        Some(gio::IOErrorEnum::TimedOut | gio::IOErrorEnum::Cancelled) => return "ERR_CONNECTION_TIMED_OUT",
        Some(gio::IOErrorEnum::ConnectionRefused) => return "ERR_CONNECTION_REFUSED",
        Some(gio::IOErrorEnum::BrokenPipe) => return "ERR_CONNECTION_RESET",
        Some(gio::IOErrorEnum::PartialInput) => return "ERR_CONNECTION_CLOSED",
        Some(gio::IOErrorEnum::HostNotFound) => return "ERR_NAME_NOT_RESOLVED",
        Some(gio::IOErrorEnum::NetworkUnreachable) => return "ERR_INTERNET_DISCONNECTED",
        _ => {}
    }
    let msg = err.message().to_ascii_lowercase();
    if msg.contains("resolv") || msg.contains("dns") {
        "ERR_NAME_NOT_RESOLVED"
    } else if msg.contains("timed out") || msg.contains("timeout") {
        "ERR_CONNECTION_TIMED_OUT"
    } else if msg.contains("refused") || msg.contains("connect") {
        "ERR_CONNECTION_REFUSED"
    } else if msg.contains("network") || msg.contains("unreachable") {
        "ERR_INTERNET_DISCONNECTED"
    } else if msg.contains("cert") {
        "ERR_CERT_AUTHORITY_INVALID"
    } else if msg.contains("tls") || msg.contains("ssl") {
        "ERR_SSL_PROTOCOL_ERROR"
    } else {
        "ERR_FAILED"
    }
}

/// Save dialog on top of the window in use. `None` when the user gives up.
fn ask_where_to_save(folder: &Path, name: &str) -> Option<PathBuf> {
    let parent = gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|w| w.downcast::<gtk::Window>().ok())
        .find(|w| w.is_active());
    let name = crate::downloads::sanitize_file_name(name);
    linux_chooser::pick(parent.as_ref(), gtk::FileChooserAction::Save, Some(folder), &name)
}

/// Remove every `decide-destination` handler connected to this download so far.
fn disconnect_destination_handlers(download: &webkit2gtk::Download) {
    use glib::gobject_ffi as gobject;
    use glib::translate::IntoGlib;
    // SAFETY: `download` is a live GObject on the GTK thread, and the signal name is a C string.
    // Matching by signal id alone needs no closure, function or data pointer.
    unsafe {
        let object = download.as_ptr().cast::<gobject::GObject>();
        let signal = gobject::g_signal_lookup(c"decide-destination".as_ptr(), download.type_().into_glib());
        if signal != 0 {
            gobject::g_signal_handlers_disconnect_matched(
                object,
                gobject::G_SIGNAL_MATCH_ID,
                signal,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
        }
    }
}

/// Compiled from `linux_extension.c` by `build.rs`.
const WEB_EXTENSION: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/web_extension.so"));

/// The headers to send, as the extension reads them.
fn header_flags(policy: PrivacyRequestPolicy) -> u32 {
    u32::from(policy.gpc) | u32::from(policy.dnt) << 1 | u32::from(policy.strict_referrer) << 2
}

/// Write a file that comes with the program, unless it is there already.
pub(super) fn keep_file(file: &Path, content: &[u8]) -> std::io::Result<()> {
    if std::fs::read(file).is_ok_and(|current| current == content) {
        return Ok(());
    }
    crate::config::write_atomic(file, content)
}

/// Privacy headers on every request: only code in the web processes can change them. WebKit loads
/// extensions from a folder, so ours has one of its own.
fn connect_web_extension(context: &webkit2gtk::WebContext, dir: PathBuf, flags: Rc<Cell<u32>>) {
    context.connect_initialize_web_extensions(move |context| {
        if let Err(e) = keep_file(&dir.join("privacy.so"), WEB_EXTENSION) {
            tracing::warn!("no privacy headers: {e}");
            return;
        }
        context.set_web_extensions_directory(&dir.to_string_lossy());
        context.set_web_extensions_initialization_user_data(&flags.get().to_variant());
    });
}

/// The windows of a profile have one engine: `chrome` tells which of their downloads are for this one.
fn connect_downloads(
    context: &webkit2gtk::WebContext,
    chrome: &webkit2gtk::WebView,
    hooks: DownloadHooks,
    tabs: Rc<RefCell<FilterState>>,
    running: Weak<RunningDownloads>,
) -> glib::SignalHandlerId {
    let chrome = chrome.downgrade();
    context.connect_download_started(move |_, download| {
        let window = |view: webkit2gtk::WebView| view.toplevel();
        let asking = download.web_view().and_then(window);
        if asking.is_some() && asking != chrome.upgrade().and_then(window) {
            return;
        }
        let id = DownloadId::default();
        if let Some(running) = running.upgrade() {
            running.add(Rc::clone(&id), download);
        }
        let failed = Rc::new(Cell::new(false));

        // wry answers `decide-destination` for every download with the folder the program was
        // started from. Its handler goes first, so it has to leave before the question is asked.
        disconnect_destination_handlers(download);
        let url = download.request().and_then(|r| r.uri()).map(|u| u.to_string()).unwrap_or_default();
        let announced = SUGGESTED_NAMES.with(|m| m.borrow_mut().remove(&url));
        let place = {
            let id = Rc::clone(&id);
            let hooks = hooks.clone();
            let tabs = Rc::clone(&tabs);
            let asking = Cell::new(false);
            move |download: &webkit2gtk::Download, suggested: &str| -> bool {
                // The save dialog runs its own loop: the engine may ask again meanwhile.
                if id.get().is_some() || asking.replace(true) {
                    return true;
                }
                let name = announced.as_deref().unwrap_or(suggested);
                let target = if (hooks.ask_before_download)() {
                    ask_where_to_save(&(hooks.folder)(), name).map(|path| (hooks.start_at)(&url, path))
                } else {
                    (hooks.start)(&url, name)
                };
                match target {
                    Some((local, path)) => {
                        id.set(Some(local));
                        // The save dialog already asked before replacing a file.
                        download.set_allow_overwrite(true);
                        download.set_destination(&path.to_string_lossy());
                    }
                    None => download.cancel(),
                }
                // Not sooner: closing the web view before the download has a place on disk cancels it.
                if let Some(view) = download.web_view()
                    && let Some(tab) = tabs.borrow().tabs.iter().find(|t| t.view.upgrade().as_ref() == Some(&view))
                {
                    (tab.signal)(TabSignal::BecameDownload);
                }
                true
            }
        };
        download.connect_decide_destination(place);

        let (progress, last_progress) = (Rc::clone(&hooks.progress), Rc::clone(&hooks.progress));
        let id_progress = Rc::clone(&id);
        let last_report = Cell::new(None::<std::time::Instant>);
        download.connect_received_data(move |download, _| {
            let Some(local) = id_progress.get() else { return };
            // Progress updates are throttled: the UI does not need more than ~5/s. The first one brings the
            // size, and a server can fall silent right after it.
            if last_report.get().is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(200)) {
                return;
            }
            last_report.set(Some(std::time::Instant::now()));
            if !progress(local, download.received_data_length(), download_size(download)) {
                download.cancel();
            }
        });

        let finish = Rc::clone(&hooks.finish);
        let id_failed = Rc::clone(&id);
        let failed_flag = Rc::clone(&failed);
        let finish_failed = Rc::clone(&finish);
        download.connect_failed(move |_, error| {
            tracing::info!("download failed: {error}");
            failed_flag.set(true);
            if let Some(local) = id_failed.get() {
                finish_failed(local, false, None);
            }
        });

        download.connect_finished(move |download| {
            if failed.get() {
                return;
            }
            if let Some(local) = id.get() {
                let path = download.destination().map(|d| PathBuf::from(d.as_str()));
                // WebKit also ends here when the server closed the connection too soon: with the
                // exact numbers the model tells half a file from a whole one.
                last_progress(local, download.received_data_length(), download_size(download));
                finish(local, true, path);
            }
        });
    })
}

/// The size that the server gave for the file as it is saved. A compressed answer is counted
/// before it is unpacked, so its length says nothing.
fn download_size(download: &webkit2gtk::Download) -> Option<u64> {
    let response = download.response()?;
    let packed = response.http_headers().and_then(|h| h.one("Content-Encoding")).is_some_and(|encoding| {
        !encoding.is_empty() && !encoding.eq_ignore_ascii_case("identity")
    });
    Some(response.content_length()).filter(|&length| length > 0 && !packed)
}

/// How much memory the computer still has. The kernel's own estimate counts what it can take back
/// from its caches.
pub fn memory_pressure() -> Pressure {
    std::fs::read_to_string("/proc/meminfo").map(|text| pressure_in(&text)).unwrap_or_default()
}

fn pressure_in(meminfo: &str) -> Pressure {
    let value = |name: &str| {
        let line = meminfo.lines().find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))?;
        line.split_whitespace().next()?.parse::<u64>().ok()?.checked_mul(1024)
    };
    match (value("MemAvailable"), value("MemTotal")) {
        (Some(available), Some(total)) => Pressure::of(available, total),
        _ => Pressure::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menu_opens_at_the_pointer_with_larger_text_too() {
        assert_eq!(in_our_pixels((300.0, 150.0), 1.5), (200.0, 100.0));
        assert_eq!(in_our_pixels((300.0, 150.0), 1.0), (300.0, 150.0));
    }

    /// In a process of its own: the memory of the other tests would be counted too.
    #[cfg(target_env = "gnu")]
    #[test]
    fn what_a_thread_freed_goes_back_to_the_system() {
        const ALONE: &str = "MB_TEST_FREED_MEMORY";
        if std::env::var_os(ALONE).is_none() {
            let name = "what_a_thread_freed_goes_back_to_the_system";
            let run = std::process::Command::new(std::env::current_exe().unwrap()).arg(name).env(ALONE, "1").output();
            let run = run.unwrap();
            let said = String::from_utf8_lossy(&run.stdout);
            return assert!(run.status.success() && said.contains("1 passed"), "{said}");
        }
        let private_mb = || {
            let all = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap();
            let line = all.lines().find(|l| l.starts_with("Private_Dirty:")).unwrap();
            line.split_whitespace().nth(1).unwrap().parse::<usize>().unwrap() / 1024
        };
        keep_no_freed_memory();
        let before = private_mb();
        std::thread::spawn(|| {
            // The large piece is what let the limit of the C library grow.
            drop(vec![1u8; 30 << 20]);
            let texts: Vec<String> = (0..150_000).map(|n| format!("a rule of the blocker with the number {n:040}")).collect();
            assert_eq!(texts.len(), 150_000);
        })
        .join()
        .unwrap();
        let after = private_mb();
        assert!(after < before + 15, "{before} MB before and {after} after");
    }

    #[test]
    fn american_keys_by_number() {
        let keys: String = [10, 19, 24, 28, 33, 38, 47, 51, 52, 58, 59, 61].into_iter().filter_map(on_american_keyboard).collect();
        assert_eq!(keys, "10qtpa;\\zm,/");
        assert_eq!([9, 22, 23, 36, 37, 50, 62, 65].map(on_american_keyboard), [None; 8]);
    }

    #[test]
    fn the_desktop_tells_its_colours_in_one_box_or_two() {
        for (scheme, dark) in [(0u32, None), (1, Some(true)), (2, Some(false)), (7, None)] {
            let one = (scheme.to_variant(),).to_variant();
            let two = (scheme.to_variant().to_variant(),).to_variant();
            assert_eq!([scheme_in(&one), scheme_in(&two)], [dark, dark], "{one} {two}");
        }
        assert_eq!(scheme_in(&("dark".to_variant(),).to_variant()), None);
    }

    #[test]
    fn the_kernel_tells_how_much_memory_there_is() {
        const MEMINFO: &str = "MemTotal:       16384000 kB\nMemFree:          100000 kB\nMemAvailable:    1000000 kB\n";
        assert_eq!(pressure_in(MEMINFO), Pressure::Low);
        assert_eq!(pressure_in(&MEMINFO.replace("1000000", "9000000")), Pressure::Fine);
        assert_eq!(pressure_in(&MEMINFO.replace("1000000", "500000")), Pressure::VeryLow);
        // Older kernels have no estimate, and a container may have no such file.
        assert_eq!(pressure_in("MemTotal: 16384000 kB\nMemFree: 1 kB\n"), Pressure::Fine);
        assert_eq!(pressure_in(""), Pressure::Fine);
    }

    #[test]
    fn signals_the_parent_ignores_are_read_from_the_process_status() {
        let ignored = ignored_signals("Name:\tgunwale\nSigBlk:\t0000000000000000\nSigIgn:\t0000000000001003\n");
        assert_eq!([1, 2, 13, 15].map(|s| ignored & (1 << (s - 1)) != 0), [true, true, true, false]);
        assert_eq!(ignored_signals("Name:\tx\n"), 0);
    }

    #[test]
    fn a_graphics_card_is_a_render_node_or_the_nvidia_driver() {
        let dev = tempfile::tempdir().unwrap();
        assert!(!has_graphics_card(dev.path()));
        std::fs::create_dir(dev.path().join("dri")).unwrap();
        std::fs::write(dev.path().join("dri/card0"), "").unwrap();
        assert!(!has_graphics_card(dev.path()), "a screen without a card behind it");
        std::fs::write(dev.path().join("dri/renderD128"), "").unwrap();
        assert!(has_graphics_card(dev.path()));

        let nvidia = tempfile::tempdir().unwrap();
        std::fs::write(nvidia.path().join("nvidiactl"), "").unwrap();
        assert!(has_graphics_card(nvidia.path()));
    }

    #[test]
    fn a_certificate_error_says_what_is_wrong() {
        use gio::TlsCertificateFlags as Problem;
        assert_eq!(certificate_error_code(Problem::EXPIRED), "ERR_CERT_DATE_INVALID");
        assert_eq!(certificate_error_code(Problem::BAD_IDENTITY | Problem::EXPIRED), "ERR_CERT_COMMON_NAME_INVALID");
        assert_eq!(certificate_error_code(Problem::VALIDATE_ALL), "ERR_CERT_REVOKED");
        assert_eq!(certificate_error_code(Problem::GENERIC_ERROR), "ERR_CERT_INVALID");
    }

    #[test]
    fn a_file_is_shown_whatever_its_name_has() {
        let question = files_to_show(Path::new("/home/a/100% #1, é.pdf"));
        assert_eq!(question.type_().as_str(), "(ass)", "what the file managers expect");
        let address = question.child_value(0).child_value(0);
        assert_eq!(address.str(), Some("file:///home/a/100%25%20%231,%20%C3%A9.pdf"));
    }

    #[test]
    fn load_errors_are_named_by_type_not_by_translated_text() {
        let code = |e: glib::Error| load_error_code(&e);
        assert_eq!(code(glib::Error::new(gio::ResolverError::NotFound, "Erro ao resolver")), "ERR_NAME_NOT_RESOLVED");
        assert_eq!(code(glib::Error::new(gio::IOErrorEnum::ConnectionRefused, "recusada")), "ERR_CONNECTION_REFUSED");
        assert_eq!(code(glib::Error::new(gio::IOErrorEnum::TimedOut, "tempo")), "ERR_CONNECTION_TIMED_OUT");
        assert_eq!(code(glib::Error::new(gio::TlsError::BadCertificate, "x")), "ERR_CERT_AUTHORITY_INVALID");
        assert_eq!(code(glib::Error::new(gio::TlsError::NotTls, "certificado")), "ERR_SSL_PROTOCOL_ERROR");
        let reset = "Error receiving data: Connection reset by peer";
        assert_eq!(code(glib::Error::new(gio::IOErrorEnum::BrokenPipe, reset)), "ERR_CONNECTION_RESET");
        let closed = "Connection terminated unexpectedly";
        assert_eq!(code(glib::Error::new(gio::IOErrorEnum::PartialInput, closed)), "ERR_CONNECTION_CLOSED");
        // What a connection without an answer ends with.
        let gave_up = "Operation was cancelled";
        assert_eq!(code(glib::Error::new(gio::IOErrorEnum::Cancelled, gave_up)), "ERR_CONNECTION_TIMED_OUT");
        let port = "Not allowed to use restricted network port";
        assert_eq!(code(glib::Error::new(PolicyError::CannotUseRestrictedPort, port)), "ERR_ADDRESS_INVALID");
        assert_eq!(code(glib::Error::new(gio::IOErrorEnum::Failed, "Error resolving “a.test”")), "ERR_NAME_NOT_RESOLVED");
        assert_eq!(code(glib::Error::new(gio::IOErrorEnum::Failed, "?")), "ERR_FAILED");
    }
}
