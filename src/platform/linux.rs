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
use tao::dpi::LogicalPosition;
use tao::platform::unix::WindowExtUnix;
use tao::window::{Window, WindowBuilder};
use webkit2gtk::ffi as wk;
use webkit2gtk::{
    CacheModel, ContextMenuExt, CookieAcceptPolicy, CookieManagerExt, DownloadExt, HardwareAccelerationPolicy,
    HitTestResultExt, LoadEvent,
    NavigationType, NetworkError, PermissionRequestExt, PluginError, PolicyDecisionExt, PolicyDecisionType,
    PolicyError, ResponsePolicyDecision, ResponsePolicyDecisionExt, ScriptDialogType, SettingsExt, URIRequestExt, URIResponseExt,
    UserContentManagerExt, UserMediaPermissionRequestExt, UserMessage, WebContextExt,
    WebProcessTerminationReason,
    WebViewExt, WebsiteDataManagerExtManual, WebsiteDataTypes, WindowPropertiesExt,
};
use wry::{WebView, WebViewBuilder, WebViewBuilderExtUnix, WebViewExtUnix};

use super::update::as_launched;
use super::{
    ClearKinds, DownloadHooks, EngineOptions, NativeFilterFn, PrivacyRequestPolicy, TabHooks, TabSignal,
    TitlebarMetrics, WebContextMenuInfo, WindowEventSignal, WindowThemeColors, linux_chooser, linux_egl,
};
use crate::adblock::NativeFilter;
use crate::config::Paths;
use crate::dialogs::{self, Dialog, DialogGuard};
use crate::energy::PowerStatus;
use crate::loads::{LoadEnd, LoadTracker};

/// WebKitGTK popups are created natively (see [`Engine::attach_tab`]).
pub const NATIVE_POPUPS: bool = true;
/// Downloads are handled natively on the shared context.
pub const NATIVE_DOWNLOADS: bool = true;
/// Permission requests are answered natively (see [`Engine::attach_tab`]).
pub const NATIVE_PERMISSIONS: bool = true;
/// Whether the engine has to be told that the window is minimized.
pub const DRAWS_WHEN_MINIMIZED: bool = false;
/// Web views have no window of their own inside the `gtk::Fixed`: they are
/// drawn in the order they were added, so a view can't be raised. The
/// overlay is recreated instead when a tab view was added after it.
pub const CAN_RAISE: bool = false;
/// Whether a view shows an empty area until its page, hidden and maybe suspended, draws again.
pub const SHOWS_BEFORE_DRAWING: bool = false;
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
        scrolled.add(&fixed);
        match window.default_vbox() {
            Some(vbox) => vbox.pack_start(&scrolled, true, true, 0),
            None => tracing::error!("window has no default GTK box; web views cannot be shown"),
        }
        scrolled.show_all();
        Self { fixed }
    }

    pub fn build<'a>(&'a self, _window: &'a Window, builder: WebViewBuilder<'a>) -> wry::Result<WebView> {
        builder.build_gtk(&self.fixed)
    }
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

/// The limit of open files that this process was started with, once `raise_open_files` changed it.
static LAUNCH_FILES: OnceLock<libc::rlimit> = OnceLock::new();

/// A web process keeps one open file for each part of a page that the graphics card draws. YouTube
/// in a large window can need more than the usual limit of 1024: the page then freezes or
/// crashes with "Too many open files". Web processes inherit the limit from this process.
pub(super) fn raise_open_files() {
    const ENOUGH: libc::rlim_t = 65_536;
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: both calls only use the valid struct they get.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) != 0 {
            return;
        }
        let raised = libc::rlimit { rlim_cur: limit.rlim_max.min(ENOUGH), ..limit };
        if raised.rlim_cur > limit.rlim_cur && libc::setrlimit(libc::RLIMIT_NOFILE, &raised) == 0 {
            let _ = LAUNCH_FILES.set(limit);
        }
    }
}

/// Programs that are not part of the engine get the limit back: some of them use `select`, which
/// cannot handle a file number above 1023.
pub fn restore_open_files(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    if let Some(&limit) = LAUNCH_FILES.get() {
        // SAFETY: `setrlimit` is safe to call between `fork` and `exec`, and `limit` is a copy.
        unsafe {
            command.pre_exec(move || {
                libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
                Ok(())
            });
        }
    }
}

/// Must run at the very start of `main`, before any other thread exists.
///
/// Without a graphics card, "acceleration" is OpenGL done by the processor in
/// every web process: slower, and about 100 MB more for each tab.
///
/// Programs that this one starts must not get what is set here: see `update::as_launched`.
pub fn prepare_environment(hardware_acceleration: bool, data_dir: &Path) {
    raise_open_files();
    let graphics_card = has_graphics_card(Path::new("/dev"));
    if !hardware_acceleration || !graphics_card {
        // SAFETY: called first thing in `main`, while the process is still
        // single-threaded, so no other thread can be reading the environment.
        unsafe { std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1") };
        keep_opengl_out(data_dir, graphics_card);
    } else if composites_only_media() && std::env::var_os(CPU_TILES).is_none() {
        // SAFETY: as above.
        unsafe { std::env::set_var(CPU_TILES, "1") };
    }
}

/// WebKit: the processor draws the parts of a page, and the graphics card only puts them together.
/// With NVIDIA's driver each part that the card draws keeps a file open, and on a long visit to
/// YouTube they grow without end: 39,000 files and 2.6 GB of video memory after 20 minutes.
const CPU_TILES: &str = "WEBKIT_SKIA_ENABLE_CPU_RENDERING";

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

/// Text printed by the command line already reaches the terminal.
pub fn attach_console() {}

/// What the desktop gave this launch to prove that the user asked for it.
pub fn activation_token() -> Option<String> {
    ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"].iter().find_map(|name| std::env::var(name).ok())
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

/// Shortcuts to leave a page, answered before the page sees the key: one that is stuck in a script
/// or behind a message can't. The others go through the page (`ui/shared/shortcuts.js`).
fn shortcut_for(event: &gdk::EventKey) -> Option<&'static str> {
    use gdk::keys::constants as key;
    let mods = event.state() & gtk::accelerator_get_default_mod_mask();
    let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
    if mods - gdk::ModifierType::SHIFT_MASK != gdk::ModifierType::CONTROL_MASK {
        return None;
    }
    let pressed = event.keyval();
    match pressed {
        key::Tab | key::ISO_Left_Tab | key::KP_Tab => Some(if shift { "previous-tab" } else { "next-tab" }),
        key::Page_Down | key::KP_Page_Down if !shift => Some("next-tab"),
        key::Page_Up | key::KP_Page_Up if !shift => Some("previous-tab"),
        // With Caps Lock on it arrives as a capital.
        key::w | key::W if !shift => Some("close-tab"),
        _ => None,
    }
}

/// Connect GTK window signals for the shortcuts that must always work, mouse back/forward buttons
/// (8/9), maximize/restore state changes, and window focus activation.
pub fn install_window_hooks(window: &Window, proxy_cb: Rc<dyn Fn(WindowEventSignal)>) {
    let gtk_window: &gtk::Window = window.gtk_window().upcast_ref();
    gtk_window.add_events(gdk::EventMask::BUTTON_PRESS_MASK);

    let cb = Rc::clone(&proxy_cb);
    gtk_window.connect_key_press_event(move |_, event| {
        super::note_input();
        match shortcut_for(event) {
            Some(action) => {
                cb(WindowEventSignal::Shortcut(action.to_string()));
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

    let cb = proxy_cb;
    gtk_window.connect_focus_in_event(move |_, _| {
        cb(WindowEventSignal::Activated);
        glib::Propagation::Proceed
    });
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

/// Linux desktops do not share a single default-apps settings URI.
pub fn open_default_apps_settings() -> bool {
    false
}

/// Set the default background colour painted by WebKitGTK behind page content.
pub fn set_default_background(view: &WebView, rgba: (u8, u8, u8, u8)) {
    let (r, g, b, a) = rgba;
    let color = gdk::RGBA::new(r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0, a as f64 / 255.0);
    view.webview().set_background_color(&color);
}

/// Pages follow the GTK setting of [`apply_window_theme`].
pub fn set_page_theme(_view: &WebView, _dark: bool) {}

pub fn apply_window_theme(_window: &Window, colors: WindowThemeColors) {
    // Dark/light GTK variant: affects the title bar (CSD), the lists of drop-down
    // fields and the system's dialogs.
    if let Some(settings) = gtk::Settings::default() {
        settings.reset_property("gtk-theme-name");
        settings.set_gtk_application_prefer_dark_theme(colors.dark);
        // Many themes come in one variant only: use GTK's own instead, which has both.
        if gtk_theme_is_dark().is_some_and(|dark| dark != colors.dark) {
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

/// Internal pages and the overlay share the top bar's web process instead of
/// starting one of their own (each WebKit web process costs ~60 MB).
pub fn relate_to_chrome<'a>(builder: WebViewBuilder<'a>, chrome: &WebView) -> WebViewBuilder<'a> {
    builder.with_related_view(chrome.webview())
}

/// The menus are drawn like the top bar. Only while they are hidden: the web process they share
/// crashes when a view on screen stops being composited, so the internal pages are left alone.
pub fn attach_overlay(view: &WebView) {
    apply_hw_accel_policy(&view.webview());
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

pub fn show_context_menu(menu: &muda::Menu, window: &Window, position: LogicalPosition<f64>) {
    use muda::ContextMenu;
    let gtk_window: &gtk::Window = window.gtk_window().upcast_ref();
    menu.show_context_menu_for_gtk_window(gtk_window, Some(position.into()));
}

pub fn set_background(_view: &WebView, _background: bool, _can_suspend: bool) {
    // WebKitGTK throttles hidden views on its own.
}

/// Not needed: see [`DRAWS_WHEN_MINIMIZED`].
pub fn set_drawn(_view: &WebView, _drawn: bool) {}

/// Bring a child web view above its siblings (the overlay).
pub fn raise(_view: &WebView) {
    // See CAN_RAISE.
}

pub fn place_under(_view: &WebView, _above: &WebView) {
    // See CAN_RAISE.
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

/// Show a downloaded file in the file manager (its folder, at least).
pub fn reveal_path(path: &Path) -> bool {
    // org.freedesktop.FileManager1 selects the file where supported.
    let uri = format!("file://{}", path.display());
    let ok = as_launched(&mut std::process::Command::new("dbus-send"))
        .args([
            "--session",
            "--dest=org.freedesktop.FileManager1",
            "--type=method_call",
            "/org/freedesktop/FileManager1",
            "org.freedesktop.FileManager1.ShowItems",
            &format!("array:string:{uri}"),
            "string:",
        ])
        .status()
        .is_ok_and(|s| s.success());
    ok || path.parent().is_some_and(|dir| spawn_detached("xdg-open", &[dir.as_os_str()]))
}

fn spawn_detached(program: &str, args: &[&std::ffi::OsStr]) -> bool {
    match as_launched(&mut std::process::Command::new(program)).args(args).spawn() {
        Ok(_) => true,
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

/// Detect whether the active GTK theme prefers dark mode; defaults to `true`.
pub fn system_prefers_dark() -> bool {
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

pub fn complete_blob_download(_token: u64, _chosen_path: Option<PathBuf>) {}

/// Open the system save dialog parented to `window`.
pub fn pick_save_file(window: &Window, default_dir: Option<&Path>, suggested_name: &str) -> Option<PathBuf> {
    let parent: &gtk::Window = window.gtk_window().upcast_ref();
    linux_chooser::pick(Some(parent), gtk::FileChooserAction::Save, default_dir, suggested_name)
}

/// On-demand per-tab renderer memory estimate in MiB.
/// WebKitGTK does not expose a per-tab web process PID on `WebView`, so this
/// returns `None`.
pub fn tab_memory_mb(_view: &WebView) -> Option<f32> {
    None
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

fn compile_filter(ctx: LoadCtx) {
    let rules = ctx.rules.clone();
    let id = NEXT_LOAD_ID.with(|n| {
        let cur = n.get();
        n.set(cur.wrapping_add(1).max(1));
        cur
    });
    PENDING_LOADS.with(|m| {
        m.borrow_mut().insert(id, ctx);
    });
    let spawned = std::thread::Builder::new().name("filter-compile".into()).spawn(move || {
        let started = std::time::Instant::now();
        let lists = rules.to_lists();
        tracing::debug!("content blocker rules converted in {:?}", started.elapsed());
        glib::MainContext::default().invoke(move || {
            let Some(mut ctx) = PENDING_LOADS.with(|m| m.borrow_mut().remove(&id)) else { return };
            if !ctx.is_current() {
                return;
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
            load_filter(Rc::clone(&ctx.store), Rc::clone(&ctx.state), rules, ctx.wanted.clone());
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
            // SAFETY: fire-and-forget removal; no callback data.
            unsafe {
                wk::webkit_user_content_filter_store_remove(
                    ctx.store.0,
                    id,
                    std::ptr::null_mut(),
                    None,
                    std::ptr::null_mut(),
                )
            };
        }
        i += 1;
    }
    // SAFETY: frees the strv returned above.
    unsafe { glib::ffi::g_strfreev(ids) };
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
    let wanted = rules.identifier.clone();
    load_filter(Rc::new(FilterStore(store)), state, rules, wanted);
}

fn load_filter(store: Rc<FilterStore>, state: SharedFilter, rules: NativeFilter, wanted: String) {
    let (name, filters, left) = Default::default();
    load_next(Box::new(LoadCtx { store, state, rules, wanted, name, filters, left }));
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
    _downloads: Rc<RunningDownloads>,
}

/// The engine's downloads of every window. Some may have ended already.
#[derive(Default)]
struct RunningDownloads(RefCell<Vec<glib::WeakRef<webkit2gtk::Download>>>);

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

    fn add(&self, download: &webkit2gtk::Download) {
        let mut list = self.0.borrow_mut();
        list.retain(|d| d.upgrade().is_some());
        list.push(download.downgrade());
    }
}

impl Drop for RunningDownloads {
    /// The last window closed. Told to stop, the engine removes the unfinished file; ended in the
    /// middle of it, it may not.
    fn drop(&mut self) {
        for download in self.0.take() {
            if let Some(download) = download.upgrade() {
                download.cancel();
            }
        }
    }
}

impl Engine {
    /// Per-window engine setup. `chrome` is the top bar (its context is the
    /// shared profile context).
    pub fn new(chrome: &WebView, paths: &Paths, downloads: DownloadHooks, rules: NativeFilterFn) -> Self {
        let chrome_wv = chrome.webview();
        apply_hw_accel_policy(&chrome_wv);
        draw_when_ready(&chrome_wv);
        let context = chrome_wv.context();
        let filter: Rc<RefCell<FilterState>> = Rc::default();
        let header_flags: Rc<Cell<u32>> = Rc::default();
        let running = RunningDownloads::shared();
        if let Some(ctx) = &context {
            connect_web_extension(ctx, paths.data_dir.join("web-extension"), Rc::clone(&header_flags));
            ctx.set_cache_model(cache_model());
            connect_downloads(ctx, downloads, Rc::clone(&filter), Rc::downgrade(&running));
        }
        // Lazy content filter loading: avoid filter I/O and compilation at
        // 0-tab startup or when the blocker is turned off.
        Self { context, filter, filters_dir: paths.filters_dir(), rules, header_flags, permissions: Rc::default(), _downloads: running }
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

    /// No-op on Linux (window signals come from [`install_window_hooks`]).
    pub fn set_window_signal_handler(&self, _handler: Rc<dyn Fn(WindowEventSignal)>) {}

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
        view.webview().connect_context_menu(move |_, menu, event, hit| {
            // Opened with the keyboard there is no pointer to follow.
            let (x, y) = event.coords().unwrap_or((8.0, 8.0));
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
    pub fn attach_tab(&self, view: &WebView, hooks: TabHooks) {
        let options = LAST_OPTIONS.with(Cell::take);
        let wv = view.webview();
        tune_settings(&wv, options);
        draw_when_ready(&wv);
        swipe_when_used(&wv);
        if let Some(opts) = options
            && let Some(cm) = self.context.as_ref().and_then(|c| c.cookie_manager())
        {
            cm.set_accept_policy(if opts.block_third_party_cookies {
                CookieAcceptPolicy::NoThirdParty
            } else {
                CookieAcceptPolicy::Always
            });
        }
        route_downloads(&wv);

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
        limit_dialogs(&wv, &hooks);

        // Permission guard: silently deny invasive permission requests when enabled, else ask.
        // (WebKitGTK has no prompt of its own: what nobody answers is refused.)
        let privacy_policy = Rc::clone(&hooks.privacy_policy);
        let text = Rc::clone(&hooks.text);
        let answers = Rc::clone(&self.permissions);
        wv.connect_permission_request(move |wv, request| {
            // The engine decides the rest: the pointer lock of games works, the others are refused.
            let Some(question) = permission_question(request) else { return false };
            if (privacy_policy)().clipboard_permissions_guard {
                request.deny();
            } else {
                ask_permission(wv, request, question, &text, &answers);
            }
            true
        });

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
        wv.connect_load_failed_with_tls_errors(move |_, failing_uri, _, _| {
            if failing_uri.starts_with("https://") {
                if let Some((_, load)) = tls_failed(LoadEnd::Failed) {
                    signal(TabSignal::NavigationFailed {
                        url: failing_uri.to_string(),
                        code: "ERR_CERT_AUTHORITY_INVALID".to_string(),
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
            if failing_uri.starts_with("http://") || failing_uri.starts_with("https://") {
                // The page did not fail: the load was stopped, its response became a download,
                // or the media player takes over (an address that is a video or a sound).
                if err.matches(NetworkError::Cancelled)
                    || err.matches(PolicyError::FrameLoadInterruptedByPolicyChange)
                    || err.matches(PluginError::WillHandleLoad)
                {
                    return false;
                }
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
            if !crate::protocol::is_internal(failing_uri) && !err.matches(NetworkError::Cancelled) {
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
        // WebKit also ends it when a site redirects to a file, and says no more than this: before
        // the first answer was shown that is by far the likely reason.
        let signal = Rc::clone(&hooks.signal);
        let loads = hooks.loads.clone();
        wv.connect_web_process_terminated(move |wv, reason| {
            let url = wv.uri().unwrap_or_default().to_string();
            if reason != WebProcessTerminationReason::TerminatedByApi && url.starts_with("http") {
                tracing::warn!("the process of a page ended: {reason:?}");
                let code = if waiting.get() { "ERR_BLOCKED_BY_RESPONSE" } else { "ERR_PAGE_CRASHED" };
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

        // window.close() from the page (wry destroys the widget itself).
        let signal = Rc::clone(&hooks.signal);
        wv.connect_close(move |_| signal(TabSignal::CloseRequested));

        // New windows: links open as tabs; scripted popups get a real window.
        let (signal, text) = (Rc::clone(&hooks.signal), Rc::clone(&hooks.text));
        wv.connect_create(move |wv, action| on_create(wv, action, &signal, &text));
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
        let Some(manager) = self.context.as_ref().and_then(|c| c.website_data_manager()) else {
            done(false);
            return;
        };
        let mut types = WebsiteDataTypes::empty();
        if kinds.cache {
            types |= WebsiteDataTypes::MEMORY_CACHE
                | WebsiteDataTypes::DISK_CACHE
                | WebsiteDataTypes::OFFLINE_APPLICATION_CACHE
                | WebsiteDataTypes::DOM_CACHE
                | WebsiteDataTypes::SERVICE_WORKER_REGISTRATIONS;
        }
        if kinds.cookies {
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
        settings.set_hardware_acceleration_policy(if composites_only_media() {
            HardwareAccelerationPolicy::Never
        } else {
            HardwareAccelerationPolicy::OnDemand
        });
    }
}

/// With NVIDIA's own driver, a composited view is empty until its first picture arrives: tabs and
/// menus flicker. Without compositing they do not, but one processor core then draws every frame
/// of a video, at about half the frame rate. So only pages that play sound are composited.
fn composites_only_media() -> bool {
    Path::new("/dev/nvidiactl").exists()
}

/// See `composites_only_media`. WebKit's web process crashes when a page that loads out of sight
/// stops being composited and is then shown, so a hidden tab changes when it is first shown. A tab
/// that played sound stays composited: the way back can crash too.
fn composite_only_media(wv: &webkit2gtk::WebView) {
    if std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_some() {
        return;
    }
    let settled = Rc::new(Cell::new(wv.is_mapped()));
    if settled.get() {
        apply_hw_accel_policy(wv);
    }
    let shown = Rc::clone(&settled);
    wv.connect_map(move |wv| {
        if !shown.replace(true) {
            apply_hw_accel_policy(wv);
        }
    });
    wv.connect_is_playing_audio_notify(move |wv| {
        if wv.is_playing_audio()
            && let Some(settings) = WebViewExt::settings(wv)
        {
            settled.set(true);
            settings.set_hardware_acceleration_policy(HardwareAccelerationPolicy::Always);
        }
    });
}

/// Without a compositing backend, the first `document.startViewTransition()` of any page (YouTube
/// calls it when a video opens) ends the whole browser: <https://bugs.webkit.org/show_bug.cgi?id=324730>.
/// Pages check for the function and change without the animation when it is missing.
fn disable_view_transitions(settings: &webkit2gtk::Settings) {
    type All = unsafe extern "C" fn() -> *mut c_void;
    type Length = unsafe extern "C" fn(*mut c_void) -> usize;
    type Get = unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void;
    type Identifier = unsafe extern "C" fn(*mut c_void) -> *const c_char;
    type SetEnabled = unsafe extern "C" fn(*mut c_void, *mut c_void, glib::ffi::gboolean);
    type Unref = unsafe extern "C" fn(*mut c_void);
    unsafe extern "C" {
        fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    }
    // SAFETY: the functions have these signatures since WebKitGTK 2.42; an older one lacks them and
    // is left alone. The list is ours until `unref`, and its features live as long as it does.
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
            return;
        }
        let [all, length, get, identifier, set_enabled, unref] = functions;
        let all = std::mem::transmute::<*mut c_void, All>(all);
        let length = std::mem::transmute::<*mut c_void, Length>(length);
        let get = std::mem::transmute::<*mut c_void, Get>(get);
        let identifier = std::mem::transmute::<*mut c_void, Identifier>(identifier);
        let set_enabled = std::mem::transmute::<*mut c_void, SetEnabled>(set_enabled);
        let unref = std::mem::transmute::<*mut c_void, Unref>(unref);
        let list = all();
        if list.is_null() {
            return;
        }
        for index in 0..length(list) {
            let feature = get(list, index);
            let name = identifier(feature);
            if !name.is_null() && CStr::from_ptr(name) == c"ViewTransitions" {
                set_enabled(settings.as_ptr().cast(), feature, glib::ffi::GFALSE);
            }
        }
        unref(list);
    }
}

/// Lean per-tab settings: no legacy storage APIs, no hyperlink auditing pings,
/// on-demand hardware compositing, and native WebGL/WebRTC privacy toggles.
fn tune_settings(wv: &webkit2gtk::WebView, options: Option<EngineOptions>) {
    if composites_only_media() {
        composite_only_media(wv);
    } else {
        apply_hw_accel_policy(wv);
    }
    if let Some(settings) = WebViewExt::settings(wv) {
        settings.set_enable_hyperlink_auditing(false);
        settings.set_enable_html5_database(false);
        settings.set_enable_offline_web_application_cache(false);
        settings.set_enable_smooth_scrolling(true);
        if ["WEBKIT_DISABLE_DMABUF_RENDERER", "WEBKIT_DISABLE_COMPOSITING_MODE"]
            .into_iter()
            .any(|name| std::env::var_os(name).is_some())
            || composites_only_media()
        {
            disable_view_transitions(&settings);
        }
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
fn draw_when_ready(wv: &webkit2gtk::WebView) {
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
    signal: &Rc<dyn Fn(TabSignal)>,
    text: &Rc<dyn Fn(&str) -> String>,
) -> Option<gtk::Widget> {
    let action = action.clone();
    let url = action.request().and_then(|r| r.uri()).map(|u| u.to_string()).unwrap_or_default();
    if action.navigation_type() == NavigationType::LinkClicked {
        if !url.is_empty() {
            signal(TabSignal::OpenTab(url));
        }
        return None;
    }
    Some(create_popup(opener, Rc::clone(signal), Rc::clone(text), url).upcast())
}

/// A scripted popup. It shares the opener's web process (and content filter),
/// so `window.opener` keeps working. Shown once WebKit knows the requested
/// window features; a plain `window.open(url)` turns into a tab instead.
fn create_popup(
    opener: &webkit2gtk::WebView,
    signal: Rc<dyn Fn(TabSignal)>,
    text: Rc<dyn Fn(&str) -> String>,
    requested: String,
) -> webkit2gtk::WebView {
    let popup = webkit2gtk::WebView::with_related_view(opener);
    linux_chooser::attach(&popup, Rc::clone(&text));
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
        if !sized && (url.starts_with("http://") || url.starts_with("https://")) {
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
        let w = window.clone();
        popup.connect_title_notify(move |p| w.set_title(p.title().as_deref().unwrap_or("")));
        window.show_all();
        tab_signal(TabSignal::PopupOpened);
    });
    // Nested popups from the popup itself.
    popup.connect_create(move |p, action| on_create(p, action, &signal, &text));
    popup
}

// File names announced by responses we sent to the download manager, by URL.
// WebKitGTK picks the destination itself for these (it never asks
// `decide-destination`), so the name is passed along to `download-started`.
thread_local! {
    static SUGGESTED_NAMES: RefCell<std::collections::HashMap<String, String>> = RefCell::default();
}

/// WebKitGTK ignores responses it can't display (the page stays blank) and
/// shows attachments inline when it can: send both to the download manager.
fn route_downloads(wv: &webkit2gtk::WebView) {
    wv.connect_decide_policy(|_, decision, kind| {
        if kind != PolicyDecisionType::Response {
            return false;
        }
        let Some(response) = decision.downcast_ref::<ResponsePolicyDecision>() else { return false };
        let Some(info) = response.response() else { return false };
        let disposition = info.http_headers().and_then(|h| h.one("Content-Disposition"));
        let attachment =
            disposition.as_deref().is_some_and(|v| v.trim_start().to_ascii_lowercase().starts_with("attachment"));
        if attachment || !response.is_mime_type_supported() {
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

/// Map a failed load to the error codes shared with the other engines. The error type comes
/// first: messages are translated to the language of the system.
fn load_error_code(err: &glib::Error) -> &'static str {
    if err.matches(PolicyError::CannotUseRestrictedPort) {
        return "ERR_ADDRESS_INVALID";
    }
    if err.kind::<gio::ResolverError>().is_some() {
        return "ERR_NAME_NOT_RESOLVED";
    }
    if err.kind::<gio::TlsError>().is_some() {
        return "ERR_CERT_AUTHORITY_INVALID";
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
    } else if msg.contains("tls") || msg.contains("ssl") || msg.contains("cert") {
        "ERR_CERT_AUTHORITY_INVALID"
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

/// What the user answered to `(site, question)` since the window opened.
type PermissionAnswers = Rc<RefCell<HashMap<(String, &'static str), bool>>>;

/// The engine shows the messages of a page, one after the other for as long as the page wants.
/// From the third in a row on they are ours, with the choice of refusing the rest.
fn limit_dialogs(wv: &webkit2gtk::WebView, hooks: &TabHooks) {
    let guard = Rc::new(RefCell::new(DialogGuard::default()));
    let page = Rc::clone(&guard);
    wv.connect_load_changed(move |_, event| {
        if event == LoadEvent::Committed {
            page.borrow_mut().new_page();
        }
    });
    let text = Rc::clone(&hooks.text);
    wv.connect_script_dialog(move |wv, dialog| {
        if !matches!(dialog.dialog_type(), ScriptDialogType::Alert | ScriptDialogType::Confirm | ScriptDialogType::Prompt) {
            return false;
        }
        let answer = guard.borrow_mut().opens(Instant::now());
        match answer {
            Dialog::Plain => return false,
            Dialog::WithChoice => show_dialog(wv, dialog, &guard, &text),
            // Closed without an answer: the same as "Cancel".
            Dialog::Refused => {}
        }
        true
    });
}

/// A message of the page with "stop showing more". The rest of the window keeps working meanwhile,
/// so the tab can be closed or left.
fn show_dialog(
    view: &webkit2gtk::WebView,
    page_dialog: &webkit2gtk::ScriptDialog,
    guard: &Rc<RefCell<DialogGuard>>,
    text: &Rc<dyn Fn(&str) -> String>,
) {
    let kind = page_dialog.dialog_type();
    let site = view.uri().and_then(|uri| crate::navigation::host_of(&uri)).unwrap_or_default();
    let window = view.toplevel().and_then(|w| w.downcast::<gtk::Window>().ok());
    let dialog = gtk::MessageDialog::new(
        window.as_ref(),
        gtk::DialogFlags::DESTROY_WITH_PARENT,
        gtk::MessageType::Other,
        gtk::ButtonsType::None,
        &text("dialogs.from").replace("{site}", &site),
    );
    let message = page_dialog.message().unwrap_or_default();
    dialog.set_secondary_text(Some(crate::tabs::cut(&message, dialogs::MESSAGE_LIMIT)));
    if kind != ScriptDialogType::Alert {
        dialog.add_button(&text("dialogs.cancel"), gtk::ResponseType::Cancel);
    }
    dialog.add_button(&text("dialogs.ok"), gtk::ResponseType::Ok);
    dialog.set_default_response(gtk::ResponseType::Ok);
    let area = dialog.content_area();
    let answer = (kind == ScriptDialogType::Prompt).then(|| {
        let entry = gtk::Entry::new();
        entry.set_text(&page_dialog.prompt_get_default_text().unwrap_or_default());
        entry.set_activates_default(true);
        area.add(&entry);
        entry
    });
    let stop = gtk::CheckButton::with_label(&text("dialogs.stop"));
    area.add(&stop);
    area.show_all();

    // Only on screen with its tab, and gone with it. The page waits until the message is closed.
    let (hidden, shown, gone) = (dialog.downgrade(), dialog.downgrade(), dialog.downgrade());
    let handlers = Cell::new(Some([
        view.connect_unmap(move |_| hidden.upgrade().iter().for_each(|d| d.hide())),
        view.connect_map(move |_| shown.upgrade().iter().for_each(|d| d.show())),
        view.connect_destroy(move |_| gone.upgrade().iter().for_each(|d| d.response(gtk::ResponseType::DeleteEvent))),
    ]));
    // The shortcuts to leave the tab work from here too.
    dialog.connect_key_press_event(move |_, event| match (&window, shortcut_for(event)) {
        (Some(window), Some(_)) => {
            window.event(event);
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    });
    let (guard, view, page_dialog) = (Rc::clone(guard), view.downgrade(), page_dialog.clone());
    dialog.connect_response(move |dialog, response| {
        let Some(handlers) = handlers.take() else { return };
        if let Some(view) = view.upgrade() {
            for handler in handlers {
                view.disconnect(handler);
            }
        }
        guard.borrow_mut().closed(Instant::now(), stop.is_active());
        if response == gtk::ResponseType::Ok {
            match (&answer, kind) {
                (Some(entry), _) => page_dialog.prompt_set_text(&entry.text()),
                (None, ScriptDialogType::Confirm) => page_dialog.confirm_set_confirmed(true),
                _ => {}
            }
        }
        page_dialog.close();
        // SAFETY: the dialog is not used after this, its last event.
        unsafe { dialog.destroy() };
    });
    dialog.show();
}

/// The locale key of the question for a request that people have to decide, as on Windows.
fn permission_question(request: &webkit2gtk::PermissionRequest) -> Option<&'static str> {
    if request.is::<webkit2gtk::GeolocationPermissionRequest>() {
        return Some("permissions.location");
    }
    if request.is::<webkit2gtk::NotificationPermissionRequest>() {
        return Some("permissions.notifications");
    }
    let media = request.downcast_ref::<webkit2gtk::UserMediaPermissionRequest>()?;
    match (media.is_for_video_device(), media.is_for_audio_device()) {
        (true, true) => Some("permissions.cameraAndMicrophone"),
        (true, false) => Some("permissions.camera"),
        (false, true) => Some("permissions.microphone"),
        (false, false) => None,
    }
}

fn answer_permission(request: &webkit2gtk::PermissionRequest, allow: bool) {
    if allow {
        request.allow();
    } else {
        request.deny();
    }
}

fn ask_permission(
    view: &webkit2gtk::WebView,
    request: &webkit2gtk::PermissionRequest,
    question: &'static str,
    text: &Rc<dyn Fn(&str) -> String>,
    answers: &PermissionAnswers,
) {
    let site = view.uri().and_then(|uri| crate::navigation::host_of(&uri)).unwrap_or_default();
    if let Some(&allow) = answers.borrow().get(&(site.clone(), question)) {
        answer_permission(request, allow);
        return;
    }
    let window = view.toplevel().and_then(|w| w.downcast::<gtk::Window>().ok());
    let dialog = gtk::MessageDialog::new(
        window.as_ref(),
        gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
        gtk::MessageType::Question,
        gtk::ButtonsType::None,
        &text(question).replace("{site}", &site),
    );
    dialog.add_button(&text("permissions.block"), gtk::ResponseType::Reject);
    dialog.add_button(&text("permissions.allow"), gtk::ResponseType::Accept);
    dialog.set_default_response(gtk::ResponseType::Reject);
    let (request, answers) = (request.clone(), Rc::clone(answers));
    dialog.connect_response(move |dialog, response| {
        let allow = response == gtk::ResponseType::Accept;
        // Closing the question answers it only this time.
        if allow || response == gtk::ResponseType::Reject {
            answers.borrow_mut().insert((site.clone(), question), allow);
        }
        answer_permission(&request, allow);
        // SAFETY: the dialog is not used after this, its last event.
        unsafe { dialog.destroy() };
    });
    dialog.show();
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

fn connect_downloads(
    context: &webkit2gtk::WebContext,
    hooks: DownloadHooks,
    tabs: Rc<RefCell<FilterState>>,
    running: Weak<RunningDownloads>,
) {
    context.connect_download_started(move |_, download| {
        if let Some(running) = running.upgrade() {
            running.add(download);
        }
        let id: Rc<Cell<Option<u64>>> = Rc::new(Cell::new(None));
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
                    ask_where_to_save(&(hooks.folder)(), name)
                        .map(|path| ((hooks.start_at)(&url, path.clone()), path))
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
        let last_report = Rc::new(Cell::new(std::time::Instant::now()));
        download.connect_received_data(move |download, _| {
            let Some(local) = id_progress.get() else { return };
            // Progress updates are throttled: the UI does not need more than ~5/s.
            if last_report.get().elapsed() < std::time::Duration::from_millis(200) {
                return;
            }
            last_report.set(std::time::Instant::now());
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
    });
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn load_errors_are_named_by_type_not_by_translated_text() {
        let code = |e: glib::Error| load_error_code(&e);
        assert_eq!(code(glib::Error::new(gio::ResolverError::NotFound, "Erro ao resolver")), "ERR_NAME_NOT_RESOLVED");
        assert_eq!(code(glib::Error::new(gio::IOErrorEnum::ConnectionRefused, "recusada")), "ERR_CONNECTION_REFUSED");
        assert_eq!(code(glib::Error::new(gio::IOErrorEnum::TimedOut, "tempo")), "ERR_CONNECTION_TIMED_OUT");
        assert_eq!(code(glib::Error::new(gio::TlsError::BadCertificate, "x")), "ERR_CERT_AUTHORITY_INVALID");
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
