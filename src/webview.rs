//! Window and web view management (wry).
//!
//! Layout:
//! * the **top bar** web view (`scheme://chrome`) at `y = 0`. While the active
//!   tab shows the New Tab page it is *expanded* to fill the window and draws
//!   the New Tab page itself, so a New Tab costs no extra web view at all;
//! * one web view per *awake* tab, at `y = chrome_height`, filling the rest of
//!   the window. Only the active tab is visible;
//! * an **overlay** web view (`scheme://overlay`) for the address bar
//!   suggestions, the find bar and the small popovers. It is created on first
//!   use, shares the top bar's web process where the engine allows it, and is
//!   dropped again after a minute of not being shown.
//!
//! Every web view inside one window shares a single [`WebContext`] (one profile
//! directory), so the engine reuses its network process, cache and cookie jar.
//! Private windows each use their own isolated ephemeral [`WebContext`].
//!
//! Security: only the top bar, the overlay and our internal pages can drive
//! privileged commands (see `ipc.rs`). Website tabs get native hooks plus a
//! sealed keyboard-shortcut channel that requires a per-tab secret.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::{CursorIcon, Icon, Theme, Window, WindowBuilder, WindowId};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{
    NewWindowFeatures, NewWindowResponse, PageLoadEvent, PermissionKind, PermissionResponse, Rect, WebContext, WebView,
    WebViewBuilder,
};

use crate::dark_sites::DarkSites;
use crate::adblock::AdBlocker;
use crate::codecs::VIDEO_FAILED_SCRIPT;
use crate::loads::LoadSeq;
use crate::app::{ScriptKind, UserEvent};
use crate::branding::PROTOCOL_SCHEME;
use crate::config::{Paths, WindowPlace};
use crate::drawer;
use crate::extensions::id_of_address;
use crate::favicons::SharedFavicons;
use crate::i18n;
use crate::ipc::Source;
use crate::navigation;
use crate::platform::{
    self, ClearKinds, DownloadHooks, Engine, EngineOptions, EngineSwitches, Gesture, NativeFilterFn, PrivacyRequestPolicy, TabHooks, TabSignal,
    WebViewHost, WindowEventSignal, WindowThemeColors,
};
use crate::privacy::PrivacySettings;
use crate::protocol::{self, InternalPage, SavedPage};
use crate::ship_icon::ShipIcon;
use crate::storage::{Job, StorageHandle, unix_now};
use crate::tabs::{SplitOrientation, SplitView, TabId};
use crate::timemachine::library::Handle;
use crate::timemachine::store::from_hex;

mod extensions;
pub use extensions::PanelNews;


/// How long to wait for the engine of a copy that just closed, and between two tries.
const PROFILE_BUSY_LIMIT: Duration = Duration::from_secs(10);
const PROFILE_BUSY_WAIT: Duration = Duration::from_millis(200);
/// The window is up and the first page is drawn by then.
const TIDY_AFTER_START: Duration = Duration::from_secs(4);
/// Views closed one after the other are cleaned up after together.
const TIDY_AFTER_CLOSE: Duration = Duration::from_secs(2);
/// The overlay is dropped after being hidden for this long. Making the next one takes a quarter of a
/// second, so it isn't dropped sooner: at rest it holds little.
const OVERLAY_IDLE: Duration = Duration::from_secs(60);
/// Until then it rests from here on: its page stands still and its memory goes back to the system.
const OVERLAY_RESTS: Duration = Duration::from_secs(1);
/// The same for one that was only prepared: the pointer passed and no panel was opened.
const OVERLAY_UNUSED: Duration = Duration::from_secs(8);

/// The picture of a window with at least this many pixels on a side.
fn window_icon(style: ShipIcon, side: u32) -> Option<Icon> {
    let picture = style.picture(side)?;
    Icon::from_rgba(picture.rgba, picture.side, picture.side).ok()
}

/// Optional vertical tab sidebar side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarSide {
    #[default]
    None,
    Left,
    Right,
}

/// Inputs that decide where views go (logical pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub chrome_height: u32,
    pub sidebar_side: SidebarSide,
    pub sidebar_width: u32,
    /// How much the narrow sidebar is open over the page (see `drawer`), in physical pixels.
    pub drawer: u32,
    pub fullscreen: bool,
    /// One page has the whole window, also when two share it (a video in full screen).
    pub alone: bool,
    /// The top bar fills the window (New Tab page).
    pub expanded: bool,
    /// It still does, over the page that replaces the New Tab page.
    pub covered: bool,
    /// Width of the side panel of an extension, at the right of the pages. Zero: none.
    pub docked: u32,
}

impl Layout {
    /// Top of the content area in logical pixels.
    pub fn content_top(&self) -> u32 {
        if self.fullscreen { 0 } else { self.chrome_height }
    }

    pub fn sidebar_px(&self) -> u32 {
        if self.fullscreen || self.sidebar_side == SidebarSide::None {
            0
        } else {
            self.sidebar_width
        }
    }

    /// What the side panel takes: none where one page has the whole window.
    pub fn docked_width(&self) -> u32 {
        if self.fullscreen || self.alone { 0 } else { self.docked }
    }

    /// What is at the right of the pages, in logical pixels.
    pub fn right_px(&self) -> u32 {
        let sidebar = if self.sidebar_side == SidebarSide::Right { self.sidebar_px() } else { 0 };
        sidebar + self.docked_width()
    }

    /// Where the page starts, in physical pixels: `side` is the sidebar.
    fn content_x(&self, side: u32) -> i32 {
        if self.sidebar_side == SidebarSide::Left { side as i32 } else { 0 }
    }

    /// The part of the window that the open sidebar takes from the pages, from left to right.
    fn drawer_span(&self, window: u32, side: u32) -> (i32, i32) {
        let (window, side, drawer) = (window as i32, side as i32, self.drawer as i32);
        match self.sidebar_side {
            _ if side == 0 || drawer == 0 => (0, 0),
            SidebarSide::Left => (side, (side + drawer).min(window)),
            SidebarSide::Right => ((window - side - drawer).max(0), window - side),
            SidebarSide::None => (0, 0),
        }
    }
}

/// What a tab's web view may load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewKind {
    /// Settings, History, Bookmarks, Downloads, About, HttpsWarning.
    Internal,
    /// Any website.
    Web,
    /// A page of an extension of the person, and only of that one.
    Extension,
}

impl ViewKind {
    pub fn for_url(display_url: &str) -> ViewKind {
        match display_url {
            url if protocol::loads_in_internal_view(url) => ViewKind::Internal,
            url if id_of_address(url).is_some() => ViewKind::Extension,
            _ => ViewKind::Web,
        }
    }
}

/// Rectangle in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Engine-level privacy toggles applied when creating a tab web view.
#[derive(Debug, Clone, Copy, Default)]
pub struct TabPrivacyOptions {
    pub block_third_party_cookies: bool,
    pub block_webgl: bool,
    pub webrtc_ip_protection: bool,
    pub site_databases: bool,
    /// The page says when a video fails for want of a codec ([`VIDEO_FAILED_SCRIPT`]).
    pub tells_lack: bool,
}

/// One view among all that this program made: a tab gets another one when it wakes or changes kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewId(u64);

impl ViewId {
    fn next() -> Self {
        static LAST: AtomicU64 = AtomicU64::new(0);
        Self(LAST.fetch_add(1, Ordering::Relaxed))
    }
}

/// What a page needs from the window that it is in.
pub struct House {
    pub window: WindowId,
    pub blocker: Rc<AdBlocker>,
    pub privacy: Rc<RefCell<PrivacySettings>>,
    pub downloads: DownloadHooks,
}

/// The tab of a page, and its window. A page looks here for everything that it tells or asks, so it can
/// lose its tab while it is still on the screen (`Views::hand_over`), and go to another window without
/// being loaded again (`Views::take_in`).
pub struct Home {
    tab: Cell<TabId>,
    house: RefCell<Rc<House>>,
}

pub type Owner = Rc<Home>;

impl Home {
    pub fn new(tab: TabId, house: Rc<House>) -> Owner {
        Rc::new(Self { tab: Cell::new(tab), house: RefCell::new(house) })
    }

    pub fn tab(&self) -> TabId {
        self.tab.get()
    }

    pub fn house(&self) -> Rc<House> {
        Rc::clone(&self.house.borrow())
    }

    pub fn window(&self) -> WindowId {
        self.house.borrow().window
    }
}

/// The owner of a page that outlives its tab.
const NO_TAB: TabId = TabId::MAX;

struct TabView {
    id: ViewId,
    /// The tab that the page belongs to, for everything that it tells.
    owner: Owner,
    /// Before the view: it ends first.
    _address: platform::AddressWatch,
    view: WebView,
    token: String,
    kind: ViewKind,
    loads: ViewLoads,
    /// Whether the engine draws it, and where: asking again costs a call to another process.
    shown: Cell<bool>,
    bounds: Cell<Rect>,
    /// What is left out of it under the open sidebar.
    cut: Cell<platform::Cut>,
    /// Whether it has the canvas of websites: [`Views::website_arrived`].
    white: Cell<bool>,
    /// Whether it has [`crate::video_ads::script`].
    has_video_script: bool,
    /// What was last asked of the engine, see [`Views::darken`].
    dark: Cell<bool>,
    /// Whether it has [`DarkSites::script`].
    has_dark_script: bool,
    gestures: Rc<Gestures>,
}

/// The page of a tab between two windows.
pub struct Moving(TabView);

/// What a minimized window does, where the engine doesn't see it by itself
/// (`platform::DRAWS_WHEN_MINIMIZED`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resting {
    No,
    /// Nothing is drawn since then.
    Since(Instant),
    /// It gave its memory back too.
    Deeply,
}

/// A window that is minimized for a shorter time comes back with everything at hand.
const REST_DEEPLY_AFTER: Duration = Duration::from_secs(30);

fn physical(rect: LogicalRect, scale: f64) -> Rect {
    Rect {
        position: PhysicalPosition::new((rect.x * scale).round() as i32, (rect.y * scale).round() as i32).into(),
        size: PhysicalSize::new((rect.width * scale).round() as u32, (rect.height * scale).round() as u32).into(),
    }
}

/// Move a view that is not already there.
fn place(view: &WebView, last: &Cell<Rect>, bounds: Rect) {
    if last.get() == bounds {
        return;
    }
    match view.set_bounds(bounds) {
        Ok(()) => last.set(bounds),
        Err(e) => tracing::warn!("set_bounds failed: {e}"),
    }
}

/// The loads of a view. They are over when it goes: reports of it can still be on their way.
struct ViewLoads(LoadSeq);

impl Drop for ViewLoads {
    fn drop(&mut self) {
        self.0.begin();
    }
}

struct Overlay {
    view: WebView,
    bounds: Cell<Rect>,
    visible: bool,
    hidden_since: Instant,
    /// A panel was asked for, not only prepared.
    used: bool,
    /// A newer view was created on top of it (engines that cannot re-order).
    covered: bool,
    /// Its page stands still. It has to be woken before it is shown or told something.
    resting: Cell<bool>,
}

impl Overlay {
    fn wake(&self) {
        if self.resting.replace(false) {
            platform::set_background(&self.view, false, false);
        }
    }
}

/// What the engine does with a page that nobody sees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rest {
    /// It plays something: a page whose memory was taken away would stutter.
    Not,
    /// It works on with little memory.
    Light,
    /// It stops until it is seen again.
    Stopped,
}

/// The file with the picture of the New Tab page.
type WallpaperSlot = Arc<RwLock<Option<PathBuf>>>;

pub struct Views {
    // Field order matters for drop order: web views first, then the engine
    // state, context, host and finally the window.
    tabs: HashMap<TabId, TabView>,
    /// Pages whose tab is gone, while the engine still writes a file that came from them: it says
    /// nothing more about it once the view ends.
    parked: Vec<WebView>,
    split: Option<SplitView>,
    overlay: Option<Overlay>,
    panel: Option<extensions::Panel>,
    docked: Option<extensions::Docked>,
    helper: Option<extensions::Helper>,
    chrome: WebView,
    engine: Engine,
    /// Of every normal window.
    context: Rc<RefCell<WebContext>>,
    host: WebViewHost,
    pub window: Window,
    window_id: WindowId,
    proxy: EventLoopProxy<UserEvent>,
    switches: EngineSwitches,
    is_private: bool,
    dark_sites: DarkSites,
    /// What pages are told about light and dark.
    dark_pages: bool,
    /// See [`EngineOptions::remember_forms`].
    remember_forms: bool,
    /// The icon that the window has.
    ship: ShipIcon,
    bg_rgba: (u8, u8, u8, u8),
    language: Arc<RwLock<String>>,
    wallpaper: WallpaperSlot,
    favicons: SharedFavicons,
    storage: StorageHandle,
    /// Has the saved pages. `None` in a private window.
    time_machine: Option<Handle>,
    /// Whether this window refuses permission requests; the open pages read it too.
    refuse_permissions: Arc<AtomicBool>,
    /// Until when new pages say that they are used (Unix milliseconds).
    used_until: u64,
    /// When to give back the memory that a view (or the start of the window) left behind.
    tidy_at: Option<Instant>,
    chrome_bounds: Cell<Rect>,
    /// The part of the window that the open sidebar covers, from left to right.
    drawer: Cell<(i32, i32)>,
    /// The line and the shadow where it ends, while it is open.
    drawer_edge: RefCell<Option<platform::DrawerEdge>>,
    text_color: (u8, u8, u8),
    chrome_shown: bool,
    /// Whether the top bar covers the window with the New Tab page.
    shows_new_tab: bool,
    /// The engine was told to draw nothing, because the window is minimized.
    resting: Resting,
    /// Size and scale of the window when the views were placed.
    placed_in: Option<(PhysicalSize<u32>, f64)>,
}

#[derive(Debug)]
pub enum ViewError {
    Window(tao::error::OsError),
    WebView(wry::Error),
}

impl std::fmt::Display for ViewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ViewError::Window(e) => write!(f, "could not create the window: {e}"),
            ViewError::WebView(e) => write!(f, "could not create a web view: {e}"),
        }
    }
}

impl std::error::Error for ViewError {}

impl From<wry::Error> for ViewError {
    fn from(e: wry::Error) -> Self {
        ViewError::WebView(e)
    }
}

/// 128-bit unguessable token from the OS-seeded std hasher keys.
pub(crate) fn new_token() -> String {
    let mut out = String::with_capacity(32);
    for salt in 0..2u64 {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(salt);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// Part of [`shortcut_script`] where the previous tab stays over the next one until that one is
/// drawn. The first frame after a page becomes visible is on its way when the second one starts.
const DRAWN_SCRIPT: &str = r#"
  var frame = window.requestAnimationFrame.bind(window);
  function drawn() {
    if (document.visibilityState !== "visible") return;
    frame(function () {
      frame(function () { send('{"cmd":"pageDrawn","token":"' + TOKEN + '"}'); });
    });
  }
  document.addEventListener("visibilitychange", drawn, true);
  drawn();"#;

/// Part of [`shortcut_script`] where the engine asks for the tab of a link without saying how it was
/// clicked (`platform::TELLS_LINK_CLICKS`). A click with the keyboard comes here too.
const LINK_CLICK_SCRIPT: &str = r#"
  function clicked(e) {
    if (!e.isTrusted || !(e.button === 1 || (e.button === 0 && e.ctrlKey))) return;
    send('{"cmd":"linkClicked","token":"' + TOKEN + '","shift":' + !!e.shiftKey + '}');
  }
  window.addEventListener("click", clicked, true);
  window.addEventListener("auxclick", clicked, true);"#;

/// Part of [`shortcut_script`]. Engines put a text into a page of its own: here it gets lines that end at
/// the window, until the person wants them whole (`data-lines`), and the colours of the theme. WebKit draws our
/// white canvas ([`platform::website_canvas`]) under a page that is dark by its own word and names no
/// background, and so white letters on white: that gets the colour that the page asks for. In a layer,
/// which every rule of the site goes over.
pub const FILE_SCRIPT: &str = r#"
  (function () {
    var d = document, type = d.contentType || "";
    function sheet(css) {
      try { var s = new CSSStyleSheet(); s.replaceSync(css); d.adoptedStyleSheets = [s].concat([].slice.call(d.adoptedStyleSheets)); } catch (_) {}
    }
    if (type && !/^(image|audio|video|multipart)\/|(html|xml|pdf)$/.test(type)) {
      sheet(':root{color-scheme:light dark;background:Canvas;color:CanvasText}body{margin:0}' +
        'pre{margin:0;padding:12px 16px;font:13px/1.5 ui-monospace,Consolas,Menlo,monospace;tab-size:4;white-space:pre-wrap;overflow-wrap:anywhere}' +
        ':root[data-lines="long"] pre{white-space:pre;overflow-wrap:normal}');
      // WebKit reads a text that doesn't say how it is written as Windows-1252. Chromium looks first.
      if (!window.chrome && /^(windows-1252|iso-8859-1)$/i.test(d.characterSet)) d.addEventListener("DOMContentLoaded", function () {
        var pre = d.querySelector("pre"), text = pre ? pre.textContent : "", high = "€\x81‚ƒ„…†‡ˆ‰Š‹Œ\x8dŽ\x8f\x90‘’“”•–—˜™š›œ\x9džŸ";
        if (text.length > 4e6 || !/[^\x00-\x7f]/.test(text)) return;
        var bytes = new Uint8Array(text.length);
        for (var i = 0; i < text.length; i++) {
          var at = text.charCodeAt(i) > 0xff ? high.indexOf(text[i]) : -1;
          bytes[i] = at < 0 ? text.charCodeAt(i) : 128 + at;
        }
        try { pre.textContent = new TextDecoder("utf-8", { fatal: true }).decode(bytes); } catch (_) {}
      });
    } else if (!window.chrome && /html/.test(type)) {
      d.addEventListener("DOMContentLoaded", function () {
        var root = d.documentElement, look = function (e) { return e && getComputedStyle(e); };
        var clear = function (s) { return !s || s.backgroundImage === "none" && /^(transparent|rgba\(.*, 0\))$/.test(s.backgroundColor); };
        var meta = d.querySelector('meta[name="color-scheme" i]');
        if (/dark/.test(look(root).colorScheme + (meta && meta.content)) && clear(look(root)) && clear(look(d.body))) sheet("@layer mb{:root{background-color:Canvas}}");
      });
    }
  })();"#;

/// Part of [`shortcut_script`] where the engine would ask by itself whether a site may open the links of a
/// kind ([`platform::OWN_QUESTIONS`]). It asks after a click only, and so do we. What it was allowed to keep
/// before goes, or nobody could take it back.
const HANDLER_SCRIPT: &str = r#"
  var nav = window.Navigator && window.Navigator.prototype;
  if (nav && nav.registerProtocolHandler) {
    var text = String, quote = JSON.stringify, Address = window.URL, forget = nav.unregisterProtocolHandler;
    nav.registerProtocolHandler = function registerProtocolHandler(scheme, url) {
      scheme = text(scheme).toLowerCase();
      url = new Address(url, document.baseURI).href;
      try { forget.call(navigator, scheme, url); } catch (_) {}
      if (navigator.userActivation && !navigator.userActivation.isActive) return;
      send('{"cmd":"askHandler","scheme":' + quote(scheme) + ',"url":' + quote(text(url)) + ',"token":"' + TOKEN + '"}');
    };
  }"#;

/// Part of [`shortcut_script`] where the program doesn't see the clicks and keys of a page
/// (`platform::SEES_INPUT`): the page tells, at most once in [`TOLD_EVERY`]. Scrolling counts only
/// `until` that time (Unix milliseconds): after it no update restarts the browser by itself any more.
///
/// A page isn't told of a click in one of its frames, nor of the pointer over a frame of another site,
/// only that the frame gets the focus. That counts too: a click on Google's button, which is a frame,
/// lets the page around it open the window to sign in. When a script gives a frame the focus it doesn't
/// count: no microtask runs then between two listeners, as one does when no script is at work. (A frame
/// of another site that takes the focus itself looks like a click.) The next click in a frame moves no
/// focus, so the pointer that comes back to it counts, where the page sees it.
fn used_script(until: u64) -> String {
    format!(
        r#"
  var now = Date.now, on = window.addEventListener.bind(window), off = window.removeEventListener.bind(window);
  var told = 0, how = {{ capture: true, passive: true }};
  function used(e) {{
    var at = now();
    if (e.isTrusted && at - told >= {every}) {{
      told = at;
      send('{{"cmd":"pageUsed","token":"' + TOKEN + '"}}');
    }}
  }}
  function scrolled(e) {{
    if (now() < {until}) used(e); else off("wheel", scrolled, how);
  }}
  var soon = window.queueMicrotask.bind(window), byScript = false, inside = null;
  function focusedFrame() {{
    var into = document.activeElement;
    while (into && into.shadowRoot && into.shadowRoot.activeElement) into = into.shadowRoot.activeElement;
    return into && into.tagName === "IFRAME" ? into : null;
  }}
  function left(e) {{
    inside = byScript ? null : focusedFrame();
    if (inside) used(e);
  }}
  function over(e) {{
    if (inside && e.composedPath()[0] === inside && focusedFrame() === inside) used(e);
  }}
  on("pointerdown", used, how);
  on("pointerdown", function (e) {{
    if (e.isTrusted && e.button === 0) send('{{"cmd":"pagePressed","token":"' + TOKEN + '"}}');
  }}, how);
  on("keydown", used, how);
  on("click", used, how);
  on("blur", function () {{ byScript = true; soon(function () {{ byScript = false; }}); }}, how);
  on("blur", left, how);
  on("pointerover", over, how);
  if (now() < {until}) on("wheel", scrolled, how);"#,
        every = TOLD_EVERY.as_millis()
    )
}

const TOLD_EVERY: Duration = Duration::from_secs(4);
/// How long Chromium lets a page open a window after a click or a key.
const GESTURE_LASTS: Duration = Duration::from_secs(5);

/// The engine takes the scripts that we run in a page for a gesture of the person, so a page that had
/// just loaded could open windows by itself.
#[derive(Default)]
struct Gestures {
    script: Cell<Option<Instant>>,
    input: Cell<Option<Instant>>,
    /// A link was clicked so that it opens in a tab ([`LINK_CLICK_SCRIPT`]).
    link: Cell<Option<Instant>>,
}

impl Gestures {
    /// Whether the only gesture that a page can have now is a script of ours.
    fn are_ours(&self) -> bool {
        let since = |at: &Cell<Option<Instant>>| at.get().map_or(Duration::MAX, |at| at.elapsed());
        since(&self.script) < GESTURE_LASTS && since(&self.input) > GESTURE_LASTS + TOLD_EVERY
    }

    fn want_a_tab(&self) -> bool {
        self.link.get().is_some_and(|at| at.elapsed() < Duration::from_secs(1)) || platform::link_click_now().is_some()
    }
}

fn unix_millis() -> u64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_millis() as u64)
}

/// What a view does when its page asks for a new tab.
fn new_tab_handler(
    proxy: EventLoopProxy<UserEvent>,
    opener: Owner,
) -> impl Fn(String, NewWindowFeatures) -> NewWindowResponse + 'static {
    move |url, _| {
        let click = platform::link_click_now();
        let (window, opener) = (opener.window(), opener.tab());
        let _ = proxy.send_event(UserEvent::NewWindowRequested { window, opener, url, click });
        NewWindowResponse::Deny
    }
}

/// Answers a site that asks for a window, in a tab or in a window that it got before.
#[derive(Clone)]
struct Opener {
    signal: Rc<dyn Fn(TabSignal)>,
    gestures: Rc<Gestures>,
    new_tab: Rc<dyn Fn(String, NewWindowFeatures) -> NewWindowResponse>,
    refuse_permissions: Arc<AtomicBool>,
    owner: Owner,
}

impl Opener {
    fn answer(&self, url: String, features: NewWindowFeatures) -> NewWindowResponse {
        // One of an extension comes from its part behind the page, which nobody clicks on. The window
        // finds out whether it is one.
        let refused = id_of_address(&url).is_none()
            && match platform::gesture_for(&url) {
                Gesture::Seen => false,
                Gesture::InPage => self.gestures.are_ours(),
                Gesture::None => true,
            };
        if refused {
            (self.signal)(TabSignal::WindowRefused(url));
            return NewWindowResponse::Deny;
        }
        // A sized window.open() keeps a real popup with window.opener, and so does a sign-in without a
        // size, unless the person wanted a tab; everything else is a tab. The popup says which site it
        // shows, and no page can change that.
        let answers = navigation::answers_its_opener(&url) && !self.gestures.want_a_tab();
        if (features.size.is_some() || answers) && navigation::may_open_window(&url) {
            (self.signal)(TabSignal::PopupOpened);
            return platform::open_popup(&url, &features, |builder| self.rules(builder));
        }
        (self.new_tab)(url, features)
    }

    /// What a window of a site has from the tab that it came from, where the engine doesn't make it.
    fn rules<'a>(&self, builder: WebViewBuilder<'a>) -> WebViewBuilder<'a> {
        let opener = self.clone();
        let builder = builder
            .with_new_window_req_handler(move |url, features| opener.answer(url, features))
            .with_navigation_handler(|url| !protocol::is_internal(&url))
            .with_permission_handler(permission_answer(Arc::clone(&self.refuse_permissions)));
        with_portable_downloads(builder, &self.owner, Rc::new(|_| {}))
    }
}

/// Initialization script for the pages of tabs, with the tab's token sealed in a closure. It captures
/// the native message function at document start, so later page scripts cannot intercept the
/// token, and it ignores synthetic (untrusted) key events. It tells when Escape is pressed, which
/// pages use too; the other shortcuts never reach a page (`crate::keys`). Popup windows (which have an
/// opener) get nothing. `used_until`: see [`used_script`].
/// The first key that writes in a field is told too, once for each page and without the key: the Memory
/// Saver has to know that there may be something to lose.
/// Where the engine doesn't say how a link was clicked, the page does ([`LINK_CLICK_SCRIPT`]).
/// `stores`: the buttons of the two stores of extensions work. `tells_lack`: see [`VIDEO_FAILED_SCRIPT`].
fn shortcut_script(token: &str, used_until: u64, stores: bool, tells_lack: bool) -> String {
    let mut handlers = String::new();
    if !platform::OWN_QUESTIONS.is_empty() {
        handlers.push_str(HANDLER_SCRIPT);
    }
    if stores {
        handlers.push_str(&crate::extensions::store_script(&crate::ipc::store_name(token)));
    }
    handlers.push_str(FILE_SCRIPT);
    if tells_lack {
        handlers.push_str(VIDEO_FAILED_SCRIPT);
    }
    page_script(
        token,
        if platform::TELLS_LINK_CLICKS { "" } else { LINK_CLICK_SCRIPT },
        if platform::SHOWS_BEFORE_DRAWING { DRAWN_SCRIPT } else { "" },
        &handlers,
        &if platform::SEES_INPUT { String::new() } else { used_script(used_until) },
    )
}

fn tell_window(proxy: &EventLoopProxy<UserEvent>, window: WindowId) -> Rc<dyn Fn(WindowEventSignal)> {
    let proxy = proxy.clone();
    Rc::new(move |signal| {
        let _ = proxy.send_event(UserEvent::WindowSignal { window, signal });
    })
}

/// The parts of [`shortcut_script`] share one closure, and so their names.
fn page_script(token: &str, clicks: &str, drawn: &str, handlers: &str, used: &str) -> String {
    format!(
        r#"(function () {{
  "use strict";
  if (window.opener) return;
  var TOKEN = "{token}";
  var send = null;
  try {{
    var h = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.ipc;
    if (h && typeof h.postMessage === "function") {{
      send = h.postMessage.bind(h);
    }} else if (window.chrome && window.chrome.webview && typeof window.chrome.webview.postMessage === "function") {{
      send = window.chrome.webview.postMessage.bind(window.chrome.webview);
    }}
  }} catch (_) {{}}
  if (!send) return;
  var typed = false;
  function writes(e) {{
    var t = e.composedPath()[0], key = e.key || "";
    if (key.length === 1 ? (e.ctrlKey || e.metaKey) && !e.altKey && !/v/i.test(key) : key !== "Process") return false;
    return t.isContentEditable || t.tagName === "TEXTAREA" || t.tagName === "INPUT";
  }}
  window.addEventListener("keydown", function (e) {{
    if (!e.isTrusted) return;
    if (e.key === "Escape" && !e.ctrlKey && !e.metaKey && !e.altKey) {{
      send('{{"cmd":"shortcut","action":"escape","token":"' + TOKEN + '"}}');
    }} else if (!typed && writes(e)) {{
      typed = true;
      send('{{"cmd":"pageTyped","token":"' + TOKEN + '"}}');
    }}
  }}, true);{clicks}{drawn}{handlers}{used}
}})();"#
    )
}

/// Nothing for an engine that reads AVIF. Its version doesn't change while we run.
/// What goes into the pages of a website, and whether only into the page itself. Empty ones stay out.
///
/// The protections of the person and the script against the ads of videos go into every frame, those
/// of other sites too. WebView2 does that by itself, WebKit only when it is asked to.
fn website_scripts<'a>(privacy: &'a str, video: &'a str, others: [&'a str; 3]) -> impl Iterator<Item = (&'a str, bool)> {
    let frames = [privacy, video].map(|script| (script, false));
    let page = others.map(|script| (script, true));
    frames.into_iter().chain(page).filter(|(script, _)| !script.is_empty())
}

fn pictures_script() -> &'static str {
    static SCRIPT: OnceLock<&str> = OnceLock::new();
    SCRIPT.get_or_init(|| {
        let version = wry::webview_version().unwrap_or_default();
        let needed = crate::page_scripts::may_lack_avif(std::env::consts::OS, &version);
        if needed { crate::page_scripts::PICTURES_WITHOUT_AVIF } else { "" }
    })
}

impl Views {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        target: &EventLoopWindowTarget<UserEvent>,
        proxy: EventLoopProxy<UserEvent>,
        paths: &Paths,
        web_data_dir: PathBuf,
        layout: Layout,
        switches: EngineSwitches,
        is_private: bool,
        maximized: bool,
        opens_at: Option<WindowPlace>,
        theme_colors: WindowThemeColors,
        ship: ShipIcon,
        title: &str,
        language: &str,
        favicons: SharedFavicons,
        storage: StorageHandle,
        time_machine: Option<Handle>,
        downloads: DownloadHooks,
        filter_rules: NativeFilterFn,
        beside: Option<&Self>,
    ) -> Result<Self, ViewError> {
        let bg_rgba = (theme_colors.bg.0, theme_colors.bg.1, theme_colors.bg.2, 255);
        let mut wb = WindowBuilder::new()
            .with_title(title)
            .with_inner_size(tao::dpi::LogicalSize::new(1280.0, 820.0))
            .with_min_inner_size(tao::dpi::LogicalSize::new(560.0, 360.0))
            .with_theme(Some(if theme_colors.dark { Theme::Dark } else { Theme::Light }))
            .with_background_color(bg_rgba);
        let opens_at = opens_at.map(platform::free_place);
        if let Some(at) = opens_at {
            // Nearly there from the first moment; `put_window` does the rest.
            wb = wb
                .with_position(tao::dpi::PhysicalPosition::new(at.left, at.top))
                .with_inner_size(tao::dpi::PhysicalSize::new(at.width, at.height));
        }
        wb = platform::configure_window_builder(wb);
        let window = wb.build(target).map_err(ViewError::Window)?;
        let window_id = window.id();
        platform::apply_window_theme(&window, theme_colors);
        platform::set_window_icon(&window, ship, |side| window_icon(ship, side));
        platform::install_window_hooks(&window, tell_window(&proxy, window_id));
        // After the hooks, which follow the state of the window, and before anything is drawn.
        if let Some(at) = opens_at {
            platform::put_window(&window, at);
        }
        if maximized {
            window.set_maximized(true);
        }
        let host = WebViewHost::new(&window);
        // A window of the same profile uses the engine that runs already.
        let (context, language, wallpaper, refuse_permissions) = match beside {
            Some(other) => (
                Rc::clone(&other.context),
                Arc::clone(&other.language),
                Arc::clone(&other.wallpaper),
                Arc::clone(&other.refuse_permissions),
            ),
            None => (
                Rc::new(RefCell::new(WebContext::new(Some(web_data_dir)))),
                Arc::new(RwLock::new(language.to_string())),
                WallpaperSlot::default(),
                Arc::new(AtomicBool::new(true)),
            ),
        };

        let chrome = {
            let options = EngineOptions {
                switches,
                is_chrome: true,
                is_ours: true,
                is_private,
                dark_pages: theme_colors.dark_pages,
                remember_forms: true,
                block_third_party_cookies: false,
                block_webgl: false,
                webrtc_ip_protection: false,
                site_databases: false,
            };
            // Opened again right after it closed, or after an update: the engine of the old copy can
            // still be putting the profile away.
            let give_up = Instant::now() + PROFILE_BUSY_LIMIT;
            loop {
                let (ipc_proxy, drop_proxy) = (proxy.clone(), proxy.clone());
                let mut context = context.borrow_mut();
                let register = !context.is_custom_protocol_registered(PROTOCOL_SCHEME);
                let builder = WebViewBuilder::new_with_web_context(&mut context);
                let builder = with_protocol(
                    builder,
                    Arc::clone(&language),
                    Arc::clone(&wallpaper),
                    register,
                    &favicons,
                    &storage,
                    &time_machine,
                )
                    .with_url(InternalPage::Chrome.load_url())
                    .with_bounds(chrome_rect(&window, layout))
                    .with_background_color(bg_rgba)
                    .with_devtools(cfg!(debug_assertions))
                    .with_hotkeys_zoom(false)
                    .with_clipboard(true)
                    .with_ipc_handler(move |req| {
                        let _ = ipc_proxy.send_event(UserEvent::Ipc {
                            window: window_id,
                            source: Source::Chrome,
                            url: req.uri().to_string(),
                            body: req.into_body(),
                        });
                    })
                    // The top bar never navigates anywhere else. The engine tries it with a file that is
                    // dropped there.
                    .with_navigation_handler(move |url| {
                        if crate::files::local_path(&url).is_some() {
                            let _ = drop_proxy.send_event(UserEvent::FileDropped { window: window_id, url });
                            return false;
                        }
                        protocol::page_of(&url) == Some(InternalPage::Chrome)
                    })
                    .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);
                let mut builder = platform::configure_builder(builder, options);
                if let Some(other) = beside {
                    builder = platform::share_engine(builder, &other.chrome);
                }
                match host.build(&window, builder) {
                    Err(e) if platform::is_profile_busy(&e) && Instant::now() < give_up => {
                        tracing::info!("the profile is still in use; trying again");
                        std::thread::sleep(PROFILE_BUSY_WAIT);
                    }
                    built => break built?,
                }
            }
        };
        let engine = Engine::new(&chrome, paths, downloads, filter_rules, beside.map(|other| &other.engine));
        platform::watch_keys(&chrome, tell_window(&proxy, window_id));
        platform::watch_scale(&chrome, tell_window(&proxy, window_id));

        let views = Self {
            tabs: HashMap::new(),
            parked: Vec::new(),
            split: None,
            overlay: None,
            panel: None,
            docked: None,
            helper: None,
            chrome,
            engine,
            context,
            host,
            window,
            window_id,
            proxy,
            switches,
            is_private,
            dark_sites: DarkSites::default(),
            dark_pages: theme_colors.dark_pages,
            remember_forms: true,
            bg_rgba,
            ship,
            language,
            wallpaper,
            favicons,
            storage,
            time_machine,
            refuse_permissions,
            used_until: 0,
            tidy_at: Some(Instant::now() + TIDY_AFTER_START),
            chrome_bounds: Cell::default(),
            drawer: Cell::default(),
            drawer_edge: RefCell::default(),
            text_color: WindowThemeColors::default().text,
            chrome_shown: true,
            shows_new_tab: layout.expanded,
            resting: Resting::No,
            placed_in: None,
        };
        views.read_scale();
        place(&views.chrome, &views.chrome_bounds, chrome_rect(&views.window, layout));
        // The New Tab page asks for a wallpaper.
        platform::attach_file_inputs(&views.chrome, views.text());
        Ok(views)
    }

    /// How large the engine draws our pages now ([`platform::scale_of`]).
    pub fn read_scale(&self) {
        platform::read_scale(&self.window, &self.chrome);
    }

    pub fn window_id(&self) -> WindowId {
        self.window_id
    }

    /// The pages made from now on tell for this long that the person uses them.
    pub fn ask_for_use(&mut self, time: Duration) {
        self.used_until = unix_millis() + time.as_millis() as u64;
    }

    /// Nothing happens when the window has this icon already.
    pub fn set_icon(&mut self, ship: ShipIcon) {
        if std::mem::replace(&mut self.ship, ship) != ship {
            platform::set_window_icon(&self.window, ship, |side| window_icon(ship, side));
        }
    }

    pub fn set_window_theme(&mut self, colors: WindowThemeColors) {
        self.dark_pages = colors.dark_pages;
        self.text_color = colors.text;
        self.bg_rgba = (colors.bg.0, colors.bg.1, colors.bg.2, 255);
        self.window.set_theme(Some(if colors.dark { Theme::Dark } else { Theme::Light }));
        platform::apply_window_theme(&self.window, colors);
        self.one_of_each_profile().for_each(|view| platform::set_page_theme(view, colors.dark_pages));
        if platform::PAGE_THEME_PER_VIEW {
            for t in self.tabs.values().filter(|t| t.kind == ViewKind::Web) {
                platform::set_page_theme(&t.view, colors.dark_pages);
            }
        }
    }

    /// Interface text in the language in use at the time of the call.
    pub fn text(&self) -> Rc<dyn Fn(&str) -> String> {
        let language = Arc::clone(&self.language);
        Rc::new(move |key| i18n::t(language.read().as_deref().map_or("en", String::as_str), key))
    }

    pub fn set_language(&self, lang: &str) {
        if let Ok(mut guard) = self.language.write() {
            *guard = lang.to_string();
        }
    }

    pub fn set_wallpaper(&self, file: Option<PathBuf>) {
        if let Ok(mut guard) = self.wallpaper.write() {
            *guard = file;
        }
    }

    /// The picture of a site, if it is in memory.
    pub fn favicon(&self, key: &str) -> Option<(String, std::sync::Arc<[u8]>)> {
        self.favicons.lock().ok()?.get(key)
    }

    pub fn set_titlebar_metrics(&self, metrics: platform::TitlebarMetrics) {
        platform::set_titlebar_metrics(&self.window, metrics);
    }

    /// Fill the monitor that the window is on, or go back to where it was.
    pub fn set_full_screen(&self, metrics: platform::TitlebarMetrics) {
        platform::set_full_screen(&self.window, metrics);
    }

    pub fn minimize(&self) {
        platform::minimize_window(&self.window);
    }

    pub fn toggle_maximize(&self) -> bool {
        platform::toggle_maximize_window(&self.window)
    }

    pub fn close_window(&self) {
        platform::close_window(&self.window);
    }

    pub fn start_drag(&self) {
        platform::start_drag_window(&self.window);
    }

    pub fn is_maximized(&self) -> bool {
        platform::is_window_maximized(&self.window)
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// Follow the privacy settings from now on, also in the pages that are open.
    pub fn set_privacy_policy(&self, policy: PrivacyRequestPolicy) {
        self.refuse_permissions.store(policy.clipboard_permissions_guard, Ordering::Relaxed);
        self.engine.set_privacy_policy(policy);
    }

    /// The person changed the ad blocker: the next pages of the open views follow it.
    pub fn change_video_ads(&mut self, script: &str, change: &str) {
        for tab in self.tabs.values_mut().filter(|tab| tab.kind == ViewKind::Web) {
            if !tab.has_video_script && !script.is_empty() {
                platform::run_at_start(&tab.view, script);
                tab.has_video_script = true;
            }
            if tab.has_video_script {
                platform::run_at_start(&tab.view, change);
            }
        }
    }

    /// The person changed which websites are dark: the open ones follow at once.
    pub fn change_dark_sites(&mut self, sites: &DarkSites) {
        self.dark_sites = sites.clone();
        let script = sites.script();
        let websites: Vec<TabId> = self.tabs.iter().filter(|(_, tab)| tab.kind == ViewKind::Web).map(|(id, _)| *id).collect();
        for id in websites {
            if platform::DARKENS_BY_ITSELF {
                let url = self.tabs.get(&id).and_then(|tab| tab.view.url().ok()).unwrap_or_default();
                self.darken(id, &url);
                continue;
            }
            if sites.on {
                self.darken(id, "");
            }
            if let Some(tab) = self.tabs.get_mut(&id).filter(|tab| sites.on || tab.has_dark_script) {
                let now = sites.change(!tab.has_dark_script);
                if sites.on {
                    platform::run_at_start(&tab.view, &script);
                    tab.has_dark_script = true;
                }
                self.eval_tab(id, &now);
            }
            // After the script, which reads whether the style is there. Its older copies end at that.
            self.darken(id, "");
        }
    }

    /// Tell the engine whether to darken the page at `url`, if that isn't what it does already. WebKit
    /// is told once for all pages, and the script knows for which.
    pub fn darken(&self, id: TabId, url: &str) {
        let Some(tab) = self.tabs.get(&id).filter(|tab| tab.kind == ViewKind::Web) else { return };
        let on = if platform::DARKENS_BY_ITSELF { self.dark_sites.covers(url) } else { self.dark_sites.on };
        if tab.dark.replace(on) != on {
            platform::darken(&tab.view, on);
        }
    }

    pub fn chrome(&self) -> &WebView {
        &self.chrome
    }

    pub fn has_view(&self, id: TabId) -> bool {
        self.tabs.contains_key(&id)
    }

    /// Whether the tab still shows this view.
    pub fn is_current(&self, id: TabId, view: ViewId) -> bool {
        self.tabs.get(&id).is_some_and(|t| t.id == view)
    }

    pub fn view(&self, id: TabId) -> Option<&WebView> {
        self.tabs.get(&id).map(|t| &t.view)
    }

    /// The tabs that are awake, with what their views show.
    pub fn awake(&self) -> impl Iterator<Item = (TabId, ViewKind)> + '_ {
        self.tabs.iter().map(|(id, tab)| (*id, tab.kind))
    }

    pub fn kind(&self, id: TabId) -> Option<ViewKind> {
        self.tabs.get(&id).map(|t| t.kind)
    }

    pub fn token(&self, id: TabId) -> Option<&str> {
        self.tabs.get(&id).map(|t| t.token.as_str())
    }

    pub fn verify_tab_token(&self, id: TabId, token: &str) -> bool {
        let Some(expected) = self.tabs.get(&id).map(|t| t.token.as_bytes()) else {
            return false;
        };
        let given = token.as_bytes();
        expected.len() == given.len() && expected.iter().zip(given).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
    }

    pub fn open_devtools(&self, id: TabId) {
        if let Some(t) = self.tabs.get(&id) {
            platform::open_devtools(&t.view);
        }
    }

    /// Logical `(x, y)` origin of a tab's web view inside the window.
    pub fn tab_origin(&self, id: TabId, layout: Layout) -> (f64, f64) {
        let rect = if !layout.expanded
            && let Some(sv) =
                self.split.filter(|sv| self.tabs.contains_key(&sv.primary) && self.tabs.contains_key(&sv.secondary))
        {
            let (rect_a, rect_b) = split_rects(&self.window, layout, sv);
            if id == sv.primary {
                rect_a
            } else if id == sv.secondary {
                rect_b
            } else {
                content_rect(&self.window, layout)
            }
        } else {
            content_rect(&self.window, layout)
        };
        let scale = platform::scale_of(&self.window).max(0.5);
        let pos = rect.position.to_logical::<f64>(scale);
        (pos.x, pos.y)
    }

    pub fn awake_count(&self) -> usize {
        self.tabs.len()
    }

    /// Create the web view for a tab (new tab, waking a sleeping one, or a
    /// move between internal pages and websites).
    #[allow(clippy::too_many_arguments)]
    pub fn create_tab_view(
        &mut self,
        owner: Owner,
        display_url: &str,
        visible: bool,
        layout: Layout,
        hooks: TabHooks,
        privacy_opts: TabPrivacyOptions,
        privacy_script: &str,
        video_script: &str,
        inject_login_detector: bool,
    ) -> Result<(), ViewError> {
        let kind = ViewKind::for_url(display_url);
        let extension = id_of_address(display_url).map(str::to_string);
        let view_id = ViewId::next();
        let token = new_token();
        let stores = platform::EXTENSIONS && kind == ViewKind::Web && !self.is_private;
        let shortcuts = shortcut_script(&token, self.used_until, stores, privacy_opts.tells_lack);
        let dark_script = if platform::DARKENS_BY_ITSELF { String::new() } else { self.dark_sites.script() };
        let options = EngineOptions {
            switches: self.switches,
            is_chrome: false,
            is_ours: kind == ViewKind::Internal,
            is_private: self.is_private,
            dark_pages: self.dark_pages,
            remember_forms: self.remember_forms,
            block_third_party_cookies: privacy_opts.block_third_party_cookies,
            block_webgl: privacy_opts.block_webgl,
            webrtc_ip_protection: privacy_opts.webrtc_ip_protection,
            site_databases: privacy_opts.site_databases && kind == ViewKind::Web,
        };
        let bounds = content_rect(&self.window, layout);
        let load_url = protocol::to_load_url(display_url);

        let gestures = Rc::<Gestures>::default();
        let (seen, page_used) = (Rc::clone(&gestures), format!(r#"{{"cmd":"pageUsed","token":"{token}"}}"#));
        let link_clicked = format!(r#"{{"cmd":"linkClicked","token":"{token}""#);
        let (ipc_proxy, ipc_owner) = (self.proxy.clone(), Rc::clone(&owner));
        let (title_proxy, title_owner) = (self.proxy.clone(), Rc::clone(&owner));
        let (load_proxy, load_owner, fresh) = (self.proxy.clone(), Rc::clone(&owner), Rc::clone(&gestures));
        let (nav_proxy, nav_owner) = (self.proxy.clone(), Rc::clone(&owner));

        // Websites get nothing from it, and WebView2 would answer every address that starts with
        // `https://<scheme>.` with it, real websites too.
        let register =
            kind == ViewKind::Internal && !self.context.borrow().is_custom_protocol_registered(PROTOCOL_SCHEME);
        let context = Rc::clone(&self.context);
        let mut context = context.borrow_mut();
        let builder = WebViewBuilder::new_with_web_context(&mut context);
        let mut builder = with_protocol(
            builder,
            Arc::clone(&self.language),
            Arc::clone(&self.wallpaper),
            register,
            &self.favicons,
            &self.storage,
            &self.time_machine,
        )
            .with_url(load_url)
            .with_bounds(bounds)
            .with_visible(visible)
            .with_focused(visible)
            .with_background_color(match kind {
                ViewKind::Web => platform::before_website(self.bg_rgba),
                ViewKind::Internal => self.bg_rgba,
                ViewKind::Extension => (255, 255, 255, 255),
            })
            // A site asks before it reads what was copied. (It can always write there after a click.)
            .with_clipboard(kind != ViewKind::Web)
            .with_ipc_handler(move |req| {
                if *req.body() == page_used {
                    seen.input.set(Some(Instant::now()));
                } else if req.body().starts_with(&link_clicked) {
                    seen.link.set(Some(Instant::now()));
                }
                let _ = ipc_proxy.send_event(UserEvent::Ipc {
                    window: ipc_owner.window(),
                    source: Source::Tab(ipc_owner.tab()),
                    url: req.uri().to_string(),
                    body: req.into_body(),
                });
            })
            .with_document_title_changed_handler(move |title| {
                let (window, tab) = (title_owner.window(), title_owner.tab());
                let changed = UserEvent::TitleChanged { window, tab, view: view_id, title };
                let _ = title_proxy.send_event(changed);
            })
            .with_on_page_load_handler(move |event, url| {
                let finished = matches!(event, PageLoadEvent::Finished);
                if !finished {
                    // The click that led here was for the page before.
                    fresh.input.set(None);
                }
                let (window, tab) = (load_owner.window(), load_owner.tab());
                let load = UserEvent::PageLoad { window, tab, view: view_id, finished, url };
                let _ = load_proxy.send_event(load);
            });

        builder = match kind {
            ViewKind::Internal => {
                let builder = builder
                    .with_devtools(cfg!(debug_assertions))
                    .with_initialization_script_for_main_only(shortcuts, true)
                    .with_new_window_req_handler(new_tab_handler(self.proxy.clone(), Rc::clone(&owner)));
                platform::relate_to_chrome(builder, &self.chrome)
            }
            ViewKind::Extension => builder
                .with_devtools(true)
                .with_initialization_script_for_main_only(shortcuts, true)
                .with_initialization_script(privacy_script)
                .with_new_window_req_handler(new_tab_handler(self.proxy.clone(), Rc::clone(&owner))),
            ViewKind::Web => {
                let mut builder =
                    builder.with_devtools(true).with_initialization_script_for_main_only(shortcuts, true);
                let others = [platform::HIDE_PASSKEYS, platform::OWN_QUESTIONS, pictures_script()];
                for (script, main_only) in website_scripts(privacy_script, video_script, others) {
                    builder = builder.with_initialization_script_for_main_only(script, main_only);
                }
                if !dark_script.is_empty() {
                    // Each frame is dark by itself.
                    builder = builder.with_initialization_script_for_main_only(&dark_script, false);
                }
                if !self.is_private && inject_login_detector {
                    let login_js = crate::autofill::build_login_detector_script(&crate::ipc::login_token(&token));
                    if !login_js.is_empty() {
                        builder = builder.with_initialization_script_for_main_only(login_js, true);
                    }
                }
                if !platform::NATIVE_POPUPS {
                    let opener = Opener {
                        signal: Rc::clone(&hooks.signal),
                        gestures: Rc::clone(&gestures),
                        new_tab: Rc::new(new_tab_handler(self.proxy.clone(), Rc::clone(&owner))),
                        refuse_permissions: Arc::clone(&self.refuse_permissions),
                        owner: Rc::clone(&owner),
                    };
                    builder = builder.with_new_window_req_handler(move |url, features| opener.answer(url, features));
                }
                if !platform::NATIVE_PERMISSIONS {
                    builder = builder.with_permission_handler(permission_answer(self.refuse_permissions.clone()));
                }
                if !platform::NATIVE_DOWNLOADS {
                    builder = with_portable_downloads(builder, &owner, hooks.signal.clone());
                }
                builder
            }
        };
        let may_load: Rc<dyn Fn(&str) -> bool> = match kind {
            // Internal views only ever show internal pages, and those of an extension its own; anything
            // else (a link to a website, the New Tab page) moves the tab to a fresh view of the right kind.
            ViewKind::Internal | ViewKind::Extension => Rc::new(move |url| {
                let stays = match &extension {
                    Some(id) => id_of_address(url) == Some(id),
                    None => protocol::loads_in_internal_view(url),
                };
                if stays || url == "about:blank" {
                    return true;
                }
                let (window, tab, url) = (nav_owner.window(), nav_owner.tab(), url.to_string());
                let _ = nav_proxy.send_event(UserEvent::CrossNavigate { window, tab, url });
                false
            }),
            // Websites can never navigate to our internal pages.
            ViewKind::Web => Rc::new(|url| !protocol::is_internal(url)),
        };
        if !platform::NATIVE_NAVIGATION {
            let may_load = Rc::clone(&may_load);
            builder = builder.with_navigation_handler(move |url| may_load(&url));
        }
        let builder = platform::share_engine(builder, &self.chrome);
        let builder = platform::configure_builder(builder, options);
        let view = self.host.build(&self.window, builder)?;
        platform::decide_navigation(&view, may_load, Rc::clone(&hooks.signal));
        platform::attach_file_inputs(&view, Rc::clone(&hooks.text));
        let loads = ViewLoads(hooks.loads.clone());
        let address = platform::watch_address(&view, Rc::clone(&hooks.signal));
        let (key_proxy, key_owner) = (self.proxy.clone(), Rc::clone(&owner));
        platform::watch_keys(
            &view,
            Rc::new(move |signal| {
                let _ = key_proxy.send_event(UserEvent::WindowSignal { window: key_owner.window(), signal });
            }),
        );
        match kind {
            ViewKind::Web | ViewKind::Extension => self.engine.attach_tab(&view, hooks, Rc::clone(&owner)),
            ViewKind::Internal => self.engine.attach_menu(&view, hooks.signal),
        }
        let id = owner.tab();
        self.tabs.insert(
            id,
            TabView {
                id: view_id,
                owner,
                _address: address,
                view,
                token,
                kind,
                loads,
                shown: Cell::new(visible),
                cut: Cell::default(),
                white: Cell::new(false),
                bounds: Cell::new(bounds),
                has_video_script: !video_script.is_empty(),
                dark: Cell::new(false),
                has_dark_script: !dark_script.is_empty(),
                gestures,
            },
        );
        self.darken(id, display_url);
        if let Some(o) = &mut self.overlay {
            o.covered = true;
        }
        Ok(())
    }

    /// Drop a tab's web view, releasing the engine resources behind it.
    pub fn destroy_tab_view(&mut self, id: TabId) -> bool {
        self.remove_tab_view(id, drop)
    }

    /// The tab closed or sleeps: its page must end too, also one that does not answer.
    pub fn close_tab_view(&mut self, id: TabId) -> bool {
        self.remove_tab_view(id, platform::let_go)
    }

    fn remove_tab_view(&mut self, id: TabId, end: fn(WebView)) -> bool {
        let view = self.tabs.remove(&id);
        let removed = view.is_some();
        if let Some(TabView { owner, view, .. }) = view {
            if platform::has_downloads(&view) {
                owner.tab.set(NO_TAB);
                platform::set_background(&view, true, false);
                if let Err(e) = view.set_visible(false).and_then(|()| view.load_url("about:blank")) {
                    tracing::warn!("a page could not be put away for its download: {e}");
                }
                self.parked.push(view);
            } else {
                end(view);
            }
            self.tidy_at = Some(Instant::now() + TIDY_AFTER_CLOSE);
        }
        if removed && self.tabs.capacity() > self.tabs.len().saturating_mul(4) + 16 {
            self.tabs.shrink_to_fit();
        }
        removed
    }

    /// Let the parked pages go whose files are whole.
    pub fn release_parked(&mut self) {
        let before = self.parked.len();
        self.parked.retain(platform::has_downloads);
        if self.parked.len() != before {
            self.tidy_at = Some(Instant::now() + TIDY_AFTER_CLOSE);
        }
    }

    /// The window closes: what the engine still writes for its pages ends.
    pub fn end_downloads(&mut self) {
        self.tabs.values().map(|t| &t.view).chain(&self.parked).for_each(platform::end_downloads);
        self.parked.clear();
    }

    /// The page of a tab goes to another id, with all that it still tells: the tab gets another view.
    pub fn hand_over(&mut self, id: TabId, to: TabId) -> bool {
        let Some(view) = self.tabs.remove(&id) else { return false };
        view.owner.tab.set(to);
        self.tabs.insert(to, view);
        true
    }

    /// The page of a tab leaves for another window, as it is.
    pub fn give_away(&mut self, id: TabId) -> Option<Moving> {
        let moving = self.tabs.remove(&id)?;
        if moving.shown.replace(false)
            && let Err(e) = moving.view.set_visible(false)
        {
            tracing::warn!("a page that leaves the window stays on it: {e}");
        }
        platform::left_window(&moving.view, &self.window);
        self.tidy_at = Some(Instant::now() + TIDY_AFTER_CLOSE);
        Some(Moving(moving))
    }

    /// The page of a tab comes from another window of the profile, out of sight. The engine doesn't load
    /// it again, so all that is in it stays: what was typed, a film, its history. When it can't come, the
    /// tab gets a new view with the next look at it.
    pub fn take_in(&mut self, id: TabId, Moving(moving): Moving, house: Rc<House>) {
        if let Err(e) = self.host.take_in(&self.window, &moving.view) {
            tracing::error!("a page could not change its window: {e}");
            return;
        }
        moving.owner.house.replace(house);
        moving.bounds.set(Rect::default());
        self.tabs.insert(id, moving);
        if let Some(o) = &mut self.overlay {
            o.covered = true;
        }
    }

    /// The browser is about to load something else: failures reported until then are old news.
    pub fn new_load(&self, id: TabId) {
        if let Some(t) = self.tabs.get(&id) {
            t.loads.0.begin();
        }
    }

    pub fn set_tab_visible(&self, id: TabId, visible: bool) {
        let Some(t) = self.tabs.get(&id) else { return };
        if visible {
            self.wake(id, t);
            platform::raise(&t.view);
            platform::focus_view(&t.view);
        } else if t.shown.replace(false)
            && let Err(e) = t.view.set_visible(false)
        {
            tracing::warn!("set_visible failed for tab {id}: {e}");
        }
    }

    /// How a page rests that nobody sees.
    pub fn rest_tab(&self, id: TabId, rest: Rest) {
        if let Some(t) = self.tabs.get(&id) {
            platform::set_background(&t.view, rest != Rest::Not, rest == Rest::Stopped);
        }
    }

    /// A page that nobody sees gives memory back, unless it is one of ours: they share the process of the
    /// top bar.
    pub fn trim_tab(&self, id: TabId) {
        if let Some(t) = self.tabs.get(&id).filter(|t| !t.shown.get() && t.kind == ViewKind::Web) {
            platform::trim_page(&t.view);
        }
    }

    /// Whether the view of a tab is out of sight already.
    pub fn is_put_away(&self, id: TabId) -> bool {
        self.tabs.get(&id).is_some_and(|t| !t.shown.get())
    }

    /// Stop drawing while the window is minimized, and go on when it is back. The views keep their
    /// size: ones that shrink to nothing with the window are drawn from the start again, and the
    /// window stays empty meanwhile. Returns whether the window is minimized.
    pub fn rest_while_minimized(&mut self) -> bool {
        let minimized = platform::DRAWS_WHEN_MINIMIZED && self.window.is_minimized();
        if minimized != (self.resting != Resting::No) {
            if self.resting == Resting::Deeply {
                self.shown_views(|_| true).for_each(|view| platform::set_background(view, false, false));
            }
            self.resting = if minimized { Resting::Since(Instant::now()) } else { Resting::No };
            let overlay = self.overlay.iter().filter(|o| o.visible).map(|o| &o.view);
            let chrome = self.chrome_shown.then_some(&self.chrome);
            let tabs = self.tabs.values().filter(|t| t.shown.get()).map(|t| &t.view);
            for view in tabs.chain(chrome).chain(overlay).chain(self.docked_shown()) {
                platform::set_drawn(view, !minimized);
            }
        }
        minimized
    }

    /// The tabs on screen that `which` accepts, and the top bar.
    fn shown_views(&self, which: impl Fn(TabId) -> bool) -> impl Iterator<Item = &WebView> {
        let tabs = self.tabs.iter().filter(move |(id, t)| t.shown.get() && which(**id)).map(|(_, t)| &t.view);
        tabs.chain([&self.chrome])
    }

    /// Give memory back once the window has been minimized for a while. Pages go on working, and one
    /// that is `busy` (it plays or loads) isn't touched. Returns when to ask again.
    pub fn rest_deeply(&mut self, now: Instant, busy: impl Fn(TabId) -> bool) -> Option<Instant> {
        let Resting::Since(since) = self.resting else { return None };
        if now < since + REST_DEEPLY_AFTER {
            return Some(since + REST_DEEPLY_AFTER);
        }
        self.shown_views(|id| !busy(id)).for_each(|view| platform::set_background(view, true, false));
        self.resting = Resting::Deeply;
        platform::trim_working_set();
        None
    }

    /// Make the engine draw a tab that was hidden, and maybe suspended.
    fn wake(&self, id: TabId, t: &TabView) {
        self.cut(t);
        if t.shown.get() {
            return;
        }
        platform::set_background(&t.view, false, false);
        match t.view.set_visible(true) {
            Ok(()) => t.shown.set(true),
            Err(e) => tracing::warn!("set_visible failed for tab {id}: {e}"),
        }
    }

    /// Leave out what the open sidebar covers of a page.
    fn cut(&self, t: &TabView) {
        self.cut_view(&t.view, t.bounds.get(), &t.cut);
    }

    /// Leave out of a view what is under the open sidebar.
    fn cut_view(&self, view: &WebView, bounds: Rect, last: &Cell<platform::Cut>) {
        let (position, size) = (bounds.position.to_physical::<i32>(1.0), bounds.size.to_physical::<u32>(1.0));
        let (left, right) = drawer::covered(position.x, size.width, self.drawer.get());
        let cut = if left + right == 0 {
            platform::Cut::default()
        } else {
            platform::Cut { left, right, width: size.width, height: size.height }
        };
        if last.replace(cut) != cut {
            platform::cut(view, cut);
        }
    }

    /// The sidebar opens or closes over the pages, a little with each picture.
    pub fn slide_drawer(&self, layout: Layout) {
        let (w, _, _, side) = physical_layout(&self.window, layout);
        let span = layout.drawer_span(w, side);
        if self.drawer.replace(span) == span {
            return;
        }
        self.tabs.values().filter(|t| t.shown.get()).for_each(|t| self.cut(t));
        if let Some(docked) = self.docked.as_ref().filter(|docked| docked.shown.get()) {
            self.cut_view(&docked.view, docked.bounds.get(), &docked.cut);
        }
        self.draw_edge(layout);
    }

    /// Put the edge of the open sidebar where it is now. The New Tab page draws it itself.
    fn draw_edge(&self, layout: Layout) {
        let (from, to) = self.drawer.get();
        let mut edge = self.drawer_edge.borrow_mut();
        if from == to || layout.expanded {
            *edge = None;
            return;
        }
        let (_, h, top, _) = physical_layout(&self.window, layout);
        let left = layout.sidebar_side == SidebarSide::Left;
        if edge.is_none() {
            let look = drawer::EdgeLook {
                left,
                height: h.saturating_sub(top).max(1),
                scale: platform::scale_of(&self.window),
                line: self.text_color,
            };
            *edge = platform::DrawerEdge::new(&self.window, &look);
        }
        if let Some(edge) = &*edge {
            edge.place(if left { to } else { from }, top as i32);
            if let Some(o) = self.overlay.as_ref().filter(|o| o.visible) {
                platform::raise(&o.view);
            }
        }
    }

    /// Whether the New Tab page is on the screen.
    pub fn shows_new_tab(&self) -> bool {
        self.shows_new_tab && self.chrome_shown
    }

    /// Show a tab under the `leaving` ones, or under the New Tab page. Its place has to be right before
    /// it shows: raising the others afterwards lets it flash.
    pub fn show_tab_under(&self, id: TabId, leaving: &[TabId], under_new_tab: bool) {
        let Some(t) = self.tabs.get(&id) else { return };
        if under_new_tab {
            platform::place_under(&t.view, &self.chrome);
        } else {
            self.stack(leaving, Some(&t.view));
        }
        self.wake(id, t);
        platform::focus_view(&t.view);
    }

    /// The New Tab page, which the top bar draws, comes next: the `leaving` tabs stay on screen. The
    /// top bar waits under them, because raising it here showed it for a frame.
    pub fn show_new_tab_under(&self, leaving: &[TabId]) {
        self.stack(leaving, None);
    }

    /// Put a tab that is drawn over all the others. One without a view shows the New Tab page.
    pub fn bring_to_front(&self, id: TabId) {
        platform::raise(self.tabs.get(&id).map_or(&self.chrome, |t| &t.view));
        self.raise_docked();
    }

    /// Keep the `leaving` tabs over the others, the first one on top, and `next` right under them.
    /// From the top down, so that nothing covers the one on screen in between.
    fn stack(&self, leaving: &[TabId], next: Option<&WebView>) {
        let mut above = None;
        for view in leaving.iter().filter_map(|id| self.tabs.get(id)).map(|t| &t.view).chain(next) {
            match above {
                Some(above) => platform::place_under(view, above),
                None => platform::raise(view),
            }
            above = Some(view);
        }
        self.raise_docked();
    }

    /// The first website of a view is there, and gets the white canvas that it expects. Where a view shows it
    /// before the page has drawn, this has to wait for that: a dark site was white for 66 ms, once in a while.
    pub fn website_arrived(&self, id: TabId) {
        if let Some(t) = self.tabs.get(&id).filter(|t| t.kind == ViewKind::Web && !t.white.replace(true))
            && let Err(e) = platform::website_canvas(&t.view)
        {
            tracing::debug!("tab {id} has no white canvas: {e}");
        }
    }

    pub fn focus_tab(&self, id: TabId) {
        if let Some(t) = self.tabs.get(&id) {
            platform::focus_view(&t.view);
        }
    }

    pub fn focus_chrome(&self) {
        platform::focus_view(&self.chrome);
    }

    /// Whether what is typed goes to the top bar.
    pub fn chrome_has_keyboard(&self) -> bool {
        platform::has_keyboard(&self.window, &self.chrome)
    }

    pub fn overlay_has_keyboard(&self) -> bool {
        self.overlay.as_ref().is_some_and(|o| platform::has_keyboard(&self.window, &o.view))
    }

    /// Where the page of `tab` is, or goes, in the window.
    pub fn page_area(&self, layout: Layout, tab: TabId) -> LogicalRect {
        let half = self.split.filter(|sv| sv.has(tab) && !layout.alone).map(|sv| {
            let (first, second) = split_rects(&self.window, layout, sv);
            if sv.primary == tab { first } else { second }
        });
        let area = half.unwrap_or_else(|| content_rect(&self.window, layout));
        let scale = platform::scale_of(&self.window);
        let (at, size) = (area.position.to_logical::<f64>(scale), area.size.to_logical::<f64>(scale));
        LogicalRect { x: at.x, y: at.y, width: size.width, height: size.height }
    }

    /// The answers about sites that the engine keeps by itself: `tab` gets them as an event.
    pub fn engine_answers(&mut self, tab: TabId) {
        let (proxy, window) = (self.proxy.clone(), self.window_id);
        if let Ok((needed, view)) = self.lasting_site_view() {
            platform::engine_answers(view, move |answers| {
                let _ = proxy.send_event(UserEvent::EngineAnswers { window, tab, answers });
                drop(needed);
            });
        }
    }

    pub fn forget_answer(&mut self, origin: &str, name: &str) {
        if let Ok((_, view)) = self.lasting_site_view() {
            platform::forget_answer(view, origin, name);
        }
    }

    /// The two tabs that share the window from now on. Returns the ones that did until now.
    pub fn set_split(&mut self, split: Option<SplitView>) -> Option<SplitView> {
        std::mem::replace(&mut self.split, split)
    }

    /// Whether the pointer is on the bar between the two split tabs.
    pub fn pointer_on_split_bar(&self, layout: Layout) -> bool {
        if layout.expanded || layout.alone {
            return false;
        }
        let (Some(sv), Some((x, y))) = (self.split, platform::pointer_in_window(&self.window)) else { return false };
        let (first, _) = split_rects(&self.window, layout, sv);
        let pos: PhysicalPosition<f64> = first.position.to_physical(1.0);
        let size: PhysicalSize<f64> = first.size.to_physical(1.0);
        let gap = f64::from(split_gap(&self.window));
        match sv.orientation {
            SplitOrientation::Horizontal => {
                let edge = pos.x + size.width;
                y >= pos.y && x >= edge && x < edge + gap
            }
            SplitOrientation::Vertical => {
                let edge = pos.y + size.height;
                x >= pos.x && y >= edge && y < edge + gap
            }
        }
    }

    /// Split ratio that puts the bar under the pointer.
    pub fn split_ratio_at_pointer(&self, layout: Layout) -> Option<f32> {
        let sv = self.split?;
        let (x, y) = platform::pointer_in_window(&self.window)?;
        let (w, h, top, side) = physical_layout(&self.window, layout);
        let gap = split_gap(&self.window);
        Some(match sv.orientation {
            SplitOrientation::Horizontal => {
                let start = if layout.sidebar_side == SidebarSide::Left { side } else { 0 };
                split_ratio_at(x, start, w - side, gap)
            }
            SplitOrientation::Vertical => split_ratio_at(y, top, h.saturating_sub(top), gap),
        })
    }

    pub fn set_split_cursor(&self, on_bar: bool) {
        self.window.set_cursor_icon(match self.split {
            Some(sv) if on_bar && sv.orientation == SplitOrientation::Horizontal => CursorIcon::ColResize,
            Some(_) if on_bar => CursorIcon::RowResize,
            _ => CursorIcon::Default,
        });
    }

    /// Asks what the process of a tab takes. False when the tab has no page of its own.
    pub fn tab_memory(&self, id: TabId, done: platform::MemoryDone) -> bool {
        let Some(tab) = self.tabs.get(&id) else { return false };
        platform::tab_memory(&tab.view, tab.kind != ViewKind::Web, done);
        true
    }

    pub fn pick_folder(&self, initial: Option<&std::path::Path>) -> Option<PathBuf> {
        platform::pick_folder(&self.window, initial)
    }

    /// A file with an extension.
    pub fn pick_package(&self) -> Option<PathBuf> {
        platform::pick_package(&self.window)
    }

    pub fn pick_save_file(&self, default_dir: Option<&std::path::Path>, suggested_name: &str) -> Option<PathBuf> {
        platform::pick_save_file(&self.window, default_dir, suggested_name)
    }

    pub fn hwnd_raw(&self) -> isize {
        platform::window_hwnd_raw(&self.window)
    }

    /// Recompute every bound after a resize, DPI change or layout switch.
    /// `leaving` tabs keep their place: they are on screen only until the active one is drawn.
    pub fn relayout(&mut self, layout: Layout, leaving: &[TabId]) {
        if self.rest_while_minimized() {
            return;
        }
        // Some systems count from the bottom of the window: the same place is another one then.
        let window = (self.window.inner_size(), platform::scale_of(&self.window));
        if self.placed_in != Some(window) {
            self.placed_in = Some(window);
            for last in self.tabs.values().map(|t| &t.bounds).chain([&self.chrome_bounds]) {
                last.set(Rect::default());
            }
        }
        place(&self.chrome, &self.chrome_bounds, chrome_rect(&self.window, layout));
        self.shows_new_tab = layout.expanded || layout.covered;
        let show_chrome = layout.expanded || !layout.fullscreen;
        if self.chrome_shown != show_chrome && self.chrome.set_visible(show_chrome).is_ok() {
            self.chrome_shown = show_chrome;
        }
        let rect = content_rect(&self.window, layout);
        let active_split = if !layout.expanded && !layout.alone {
            self.split.filter(|sv| self.tabs.contains_key(&sv.primary) && self.tabs.contains_key(&sv.secondary))
        } else {
            None
        };
        if let Some(sv) = active_split {
            let (rect_a, rect_b) = split_rects(&self.window, layout, sv);
            for (id, t) in &self.tabs {
                let target = if *id == sv.primary {
                    rect_a
                } else if *id == sv.secondary {
                    rect_b
                } else {
                    rect
                };
                place(&t.view, &t.bounds, target);
            }
        } else {
            for (_, t) in self.tabs.iter().filter(|(id, _)| !leaving.contains(id)) {
                place(&t.view, &t.bounds, rect);
            }
        }
        let (w, _, _, side) = physical_layout(&self.window, layout);
        self.drawer.set(layout.drawer_span(w, side));
        self.tabs.values().filter(|t| t.shown.get()).for_each(|t| self.cut(t));
        self.place_docked(layout);
        // Its height is another one after a change of the window.
        self.drawer_edge.take();
        self.draw_edge(layout);
        if platform::CAN_RAISE
            && let Some(o) = &self.overlay
            && o.visible
        {
            platform::raise(&o.view);
        }
    }

    /// The windows that sites opened end with this one.
    pub fn close_popups(&self) {
        let closed = platform::close_popups(&self.chrome);
        if closed > 0 {
            tracing::info!("closed {closed} window(s) of sites");
        }
    }

    /// Window size in logical pixels.
    pub fn window_size(&self) -> (f64, f64) {
        window_logical_size(&self.window)
    }

    /// Tooltips the system already has for what is under the pointer, in the top bar and `tab`.
    pub fn allow_tooltips(&self, tab: Option<TabId>, allow: bool) {
        platform::allow_tooltip(&self.chrome, allow);
        if let Some(t) = tab.and_then(|id| self.tabs.get(&id)) {
            platform::allow_tooltip(&t.view, allow);
        }
    }

    pub fn eval_chrome(&self, js: &str) {
        if let Err(e) = self.chrome.evaluate_script(js) {
            tracing::warn!("chrome script failed: {e}");
        }
    }

    /// Call the function of `extensions/store.js` in a tab.
    pub fn tell_store(&self, id: TabId, values: &serde_json::Value) {
        let Some(name) = self.tabs.get(&id).map(|t| crate::ipc::store_name(&t.token)) else { return };
        self.eval_tab(id, &format!("window[\"{name}\"]&&window[\"{name}\"].apply(null,{values})"));
    }

    pub fn eval_tab(&self, id: TabId, js: &str) {
        let Some(t) = self.tabs.get(&id) else { return };
        t.gestures.script.set(Some(Instant::now()));
        if let Err(e) = t.view.evaluate_script(js) {
            tracing::warn!("tab {id} script failed: {e}");
        }
    }

    /// Run a script in a tab and deliver its (JSON) result as
    /// `UserEvent::Script`. Returns false if the tab has no view.
    pub fn eval_tab_with_result(&self, id: TabId, js: &str, kind: ScriptKind) -> bool {
        let Some(t) = self.tabs.get(&id) else { return false };
        t.gestures.script.set(Some(Instant::now()));
        let proxy = self.proxy.clone();
        let window_id = self.window_id;
        let result = t.view.evaluate_script_with_callback(js, move |result| {
            let _ = proxy.send_event(UserEvent::Script { window: window_id, tab: id, kind, result });
        });
        if let Err(e) = result {
            tracing::debug!("tab {id} script failed: {e}");
            return false;
        }
        true
    }

    pub fn set_zoom(&self, id: TabId, level: f64) {
        if let Some(t) = self.tabs.get(&id)
            && let Err(e) = t.view.zoom(level)
        {
            tracing::debug!("zoom failed for tab {id}: {e}");
        }
    }

    /// Run an editing command where the page has the keyboard, natively or with `script`.
    pub fn edit(&self, id: TabId, command: &str, script: &str) {
        if let Some(t) = self.tabs.get(&id)
            && !platform::edit(&t.view, command)
        {
            self.eval_tab(id, script);
        }
    }

    pub fn print(&self, id: TabId) {
        if let Some(t) = self.tabs.get(&id)
            && let Err(e) = t.view.print()
        {
            tracing::warn!("print failed: {e}");
        }
    }

    pub fn set_muted(&self, id: TabId, muted: bool) {
        if let Some(t) = self.tabs.get(&id) {
            self.engine.set_muted(&t.view, muted);
        }
    }

    /// Whether the engine keeps what is typed in the forms of websites.
    pub fn set_remember_forms(&mut self, on: bool) {
        if std::mem::replace(&mut self.remember_forms, on) != on {
            self.one_of_each_profile().for_each(|view| platform::remember_forms(view, on));
        }
    }

    /// Clear what the engine keeps. `done` may run on any thread.
    pub fn clear_data(&mut self, kinds: ClearKinds, done: Box<dyn FnOnce(bool) + Send>) {
        let needed = match self.lasting_site_view() {
            Ok((needed, _)) => needed,
            Err(e) => {
                tracing::error!("the data of the websites was not cleared: {e}");
                return done(false);
            }
        };
        let view = self.helper.as_ref().map_or(&self.chrome, |(_, view)| view);
        let done = move |ok| {
            done(ok);
            drop(needed);
        };
        self.engine.clear_data(view, kinds, Box::new(done));
    }

    // ------------------------------------------------------------------
    // Overlay
    // ------------------------------------------------------------------

    pub fn overlay_exists(&self) -> bool {
        self.overlay.is_some()
    }

    pub fn overlay_visible(&self) -> bool {
        self.overlay.as_ref().is_some_and(|o| o.visible)
    }

    /// Create the overlay view if needed, for a panel that opens now or (`open` false) may open
    /// soon. Returns true if it was just created (its page is not ready yet).
    pub fn ensure_overlay(&mut self, open: bool) -> Result<bool, ViewError> {
        if self.overlay.as_ref().is_some_and(|o| o.covered && !platform::CAN_RAISE) {
            self.overlay = None;
        }
        if let Some(o) = &mut self.overlay {
            // It must not rest or be dropped while its panel is on the way.
            o.wake();
            o.hidden_since = Instant::now();
            o.used |= open;
            return Ok(false);
        }
        let options = EngineOptions {
            switches: self.switches,
            is_chrome: true,
            is_ours: true,
            is_private: self.is_private,
            dark_pages: self.dark_pages,
            remember_forms: self.remember_forms,
            block_third_party_cookies: false,
            block_webgl: false,
            webrtc_ip_protection: false,
            site_databases: false,
        };
        let ipc_proxy = self.proxy.clone();
        let window_id = self.window_id;
        let context = Rc::clone(&self.context);
        let mut context = context.borrow_mut();
        let register = !context.is_custom_protocol_registered(PROTOCOL_SCHEME);
        let builder = WebViewBuilder::new_with_web_context(&mut context);
        let builder = with_protocol(
            builder,
            Arc::clone(&self.language),
            Arc::clone(&self.wallpaper),
            register,
            &self.favicons,
            &self.storage,
            &self.time_machine,
        )
            .with_url(InternalPage::Overlay.load_url())
            .with_bounds(Rect {
                position: PhysicalPosition::new(0, 0).into(),
                size: PhysicalSize::new(1u32, 1u32).into(),
            })
            .with_visible(false)
            .with_focused(false)
            .with_background_color(self.bg_rgba)
            .with_devtools(cfg!(debug_assertions))
            .with_hotkeys_zoom(false)
            .with_clipboard(true)
            .with_ipc_handler(move |req| {
                let _ = ipc_proxy.send_event(UserEvent::Ipc {
                    window: window_id,
                    source: Source::Overlay,
                    url: req.uri().to_string(),
                    body: req.into_body(),
                });
            })
            .with_navigation_handler(|url| protocol::page_of(&url) == Some(InternalPage::Overlay))
            .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);
        let builder = platform::relate_to_chrome(builder, &self.chrome);
        let builder = platform::share_engine(builder, &self.chrome);
        let builder = platform::configure_builder(builder, options);
        let view = self.host.build(&self.window, builder)?;
        platform::watch_keys(&view, tell_window(&self.proxy, self.window_id));
        self.overlay = Some(Overlay {
            view,
            bounds: Cell::default(),
            visible: false,
            hidden_since: Instant::now(),
            used: open,
            covered: false,
            resting: Cell::new(false),
        });
        Ok(true)
    }

    /// Place the overlay (logical pixels) and show it above everything else.
    pub fn show_overlay(&mut self, rect: LogicalRect, focus: bool) {
        let scale = platform::scale_of(&self.window);
        let (w, h) = window_logical_size(&self.window);
        let Some(o) = &mut self.overlay else { return };
        let x = rect.x.clamp(0.0, (w - 1.0).max(0.0));
        let y = rect.y.clamp(0.0, (h - 1.0).max(0.0));
        let width = rect.width.min(w - x).max(1.0);
        let height = rect.height.min(h - y).max(1.0);
        let bounds = physical(LogicalRect { x, y, width, height }, scale);
        o.wake();
        place(&o.view, &o.bounds, bounds);
        if !o.visible {
            let _ = o.view.set_visible(true);
            o.visible = true;
        }
        platform::raise(&o.view);
        if focus {
            platform::focus_view(&o.view);
        }
    }

    pub fn hide_overlay(&mut self) {
        if let Some(o) = &mut self.overlay
            && o.visible
        {
            let _ = o.view.set_visible(false);
            o.visible = false;
            o.hidden_since = Instant::now();
        }
    }

    pub fn focus_overlay(&self) {
        if let Some(o) = &self.overlay {
            platform::focus_view(&o.view);
        }
    }

    pub fn eval_overlay(&self, js: &str) {
        let Some(o) = &self.overlay else { return };
        o.wake();
        if let Err(e) = o.view.evaluate_script(js) {
            tracing::warn!("overlay script failed: {e}");
        }
    }

    /// Whether [`tidy_memory`](Self::tidy_memory) has something to do now, with no site open.
    pub fn idle_without_sites(&self, now: Instant) -> bool {
        self.tidy_at.is_some_and(|at| now >= at) && !self.tabs.values().any(|t| t.kind == ViewKind::Web)
    }

    /// Give freed memory back to the system when it is time. Returns when to check again.
    pub fn tidy_memory(&mut self, now: Instant) -> Option<Instant> {
        if self.tidy_at.is_some_and(|at| now >= at) {
            self.tidy_at = None;
            platform::release_freed_memory();
        }
        self.tidy_at
    }

    /// Let the overlay rest while it is hidden, and drop it if that lasts. `may_rest`: its page is there
    /// and has nothing to do (it could not say that it is ready while it stands still). Returns true if
    /// it was dropped, and when to check again.
    pub fn drop_idle_overlay(&mut self, now: Instant, may_rest: bool) -> (bool, Option<Instant>) {
        let Some(o) = self.overlay.as_ref().filter(|o| !o.visible) else { return (false, None) };
        let end = o.hidden_since + if o.used { OVERLAY_IDLE } else { OVERLAY_UNUSED };
        if now >= end {
            self.overlay = None;
            self.tidy_at = Some(now + TIDY_AFTER_CLOSE);
            return (true, None);
        }
        let rests = o.hidden_since + OVERLAY_RESTS;
        if !may_rest || o.resting.get() {
            return (false, Some(end));
        }
        if now < rests {
            return (false, Some(rests));
        }
        o.resting.set(true);
        platform::set_background(&o.view, true, true);
        (false, Some(end))
    }

    /// Nobody uses the browser now: what it and its engine have in memory and don't need goes back to
    /// the system. The processes of the websites aren't touched.
    pub fn give_memory_back(&self) {
        platform::give_memory_back(&self.chrome);
    }
}

/// Register the internal scheme unless the shared context already has it
/// (WebKitGTK registers schemes per context; other engines per view).
/// Favicons are served from memory or read from the database, and the New Tab
/// picture from its file, on the storage thread: the UI thread never waits for disk.
fn with_protocol<'a>(
    builder: WebViewBuilder<'a>,
    language: Arc<RwLock<String>>,
    wallpaper: WallpaperSlot,
    register: bool,
    favicons: &SharedFavicons,
    storage: &StorageHandle,
    time_machine: &Option<Handle>,
) -> WebViewBuilder<'a> {
    if !register {
        return builder;
    }
    let favicons = favicons.clone();
    let storage = storage.clone();
    let time_machine = time_machine.clone();
    builder.with_asynchronous_custom_protocol(PROTOCOL_SCHEME.to_string(), move |_id, request, responder| {
        let uri = request.uri().to_string();
        if let Some(key) = protocol::favicon_key_of(&uri) {
            let hit = favicons.lock().ok().and_then(|mut c| c.get(&key));
            match hit {
                Some((mime, data)) => responder.respond(protocol::favicon_response(Some((mime, data.to_vec())))),
                None => storage.send(Job::LoadFavicon {
                    key,
                    respond: Box::new(move |icon| responder.respond(protocol::favicon_response(icon))),
                }),
            }
            return;
        }
        if protocol::is_wallpaper_url(&uri) {
            match wallpaper.read().ok().and_then(|g| g.clone()) {
                Some(path) => storage.send(Job::ReadFile {
                    path,
                    respond: Box::new(move |file| responder.respond(protocol::wallpaper_response(file))),
                }),
                None => responder.respond(protocol::wallpaper_response(None)),
            }
            return;
        }
        if let Some(wanted) = protocol::saved_page_of(&uri) {
            let Some(library) = &time_machine else { return responder.respond(protocol::saved_page_response(None)) };
            library.run(move |library| {
                let found = library.ask(|store| match &wanted {
                    SavedPage::View(id) => {
                        store.used(*id, unix_now())?;
                        store.html(*id).map(|page| Some((protocol::SAVED_PAGE.to_string(), page.into_bytes())))
                    }
                    SavedPage::File(name) => from_hex(name).map_or(Ok(None), |hash| store.file(&hash)),
                });
                responder.respond(protocol::saved_page_response(found));
            });
            return;
        }
        let lang = language.read().map(|g| g.clone()).unwrap_or_else(|_| "en".to_string());
        responder.respond(protocol::handle(&request, &lang));
    })
}

/// Answer to a page that asks for a permission, for the engines that leave it
/// to wry (macOS). `Default` lets the system ask the person, site by site.
fn permission_answer(refuse: Arc<AtomicBool>) -> impl Fn(PermissionKind) -> PermissionResponse + Send + Sync {
    move |_| {
        if refuse.load(Ordering::Relaxed) { PermissionResponse::Deny } else { PermissionResponse::Default }
    }
}

/// wry's portable download handlers (macOS).
fn with_portable_downloads<'a>(
    builder: WebViewBuilder<'a>,
    owner: &Owner,
    signal: Rc<dyn Fn(TabSignal)>,
) -> WebViewBuilder<'a> {
    // A download stays with the window that it started in, wherever its page goes.
    let running: Rc<RefCell<HashMap<u64, Rc<House>>>> = Rc::default();
    let (owner, started) = (Rc::clone(owner), Rc::clone(&running));
    builder
        .with_download_started_handler(move |url, path| {
            let suggested = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if crate::files::local_path(&url).is_some() {
                // It is here already: no copy of it.
                signal(TabSignal::NotShown { url, declared: String::new() });
                return false;
            }
            let house = owner.house();
            match (house.downloads.start)(&url, &suggested) {
                Some((id, dest)) => {
                    platform::name_download(&url, id, dest.clone(), Rc::clone(&house.downloads.progress));
                    started.borrow_mut().insert(id, house);
                    *path = dest;
                    signal(TabSignal::BecameDownload);
                    true
                }
                None => false,
            }
        })
        .with_download_completed_handler(move |url, path, success| {
            let of_url = || running.borrow().values().find_map(|house| (house.downloads.by_url)(&url));
            let Some(id) = platform::ending_download().or_else(of_url) else { return };
            let house = running.borrow_mut().remove(&id);
            if let Some(house) = house {
                (house.downloads.finish)(id, success, path);
            }
        })
}

fn window_logical_size(window: &Window) -> (f64, f64) {
    let size = window.inner_size().to_logical::<f64>(platform::scale_of(window));
    (size.width.max(1.0), size.height.max(1.0))
}

/// Physical window size and the physical top of the content area. Working
/// in physical pixels avoids 1px gaps from rounding at fractional scales.
fn physical_layout(window: &Window, layout: Layout) -> (u32, u32, u32, u32) {
    layout_in(window.inner_size(), platform::scale_of(window), layout)
}

fn layout_in(size: PhysicalSize<u32>, scale: f64, layout: Layout) -> (u32, u32, u32, u32) {
    let (w, h) = (size.width.max(1), size.height.max(1));
    let top = (f64::from(layout.content_top()) * scale).round() as u32;
    let side = (f64::from(layout.sidebar_px()) * scale).round() as u32;
    (w, h, top.min(h.saturating_sub(1)), side.min(w.saturating_sub(200)))
}

fn chrome_rect(window: &Window, layout: Layout) -> Rect {
    let (w, h, top, side) = physical_layout(window, layout);
    // It draws the head of the side panel too.
    let height = if layout.expanded || layout.covered || side > 0 || layout.docked_width() > 0 { h } else { top.max(1) };
    Rect { position: PhysicalPosition::new(0, 0).into(), size: PhysicalSize::new(w, height).into() }
}

fn content_rect(window: &Window, layout: Layout) -> Rect {
    let (w, h, top, side) = physical_layout(window, layout);
    Rect {
        position: PhysicalPosition::new(layout.content_x(side), top as i32).into(),
        size: PhysicalSize::new((w - side - taken(window, layout, w - side)).max(1), (h - top).max(1)).into(),
    }
}

/// The height of the head of the side panel, which the top bar draws.
pub const DOCKED_HEAD: u32 = 32;

/// What the side panel and the line before it take from `room`, in physical pixels: half of it at most.
fn taken(window: &Window, layout: Layout, room: u32) -> u32 {
    let scale = platform::scale_of(window);
    ((f64::from(layout.docked_width()) * scale).round() as u32).min(room / 2)
}

/// Where the page of the side panel goes: under its head, after a line.
fn docked_rect(window: &Window, layout: Layout) -> Rect {
    let (w, h, top, side) = physical_layout(window, layout);
    let scale = platform::scale_of(window);
    let (width, head, line) = (taken(window, layout, w - side), (f64::from(DOCKED_HEAD) * scale).round() as u32, scale.round().max(1.0) as u32);
    let x = layout.content_x(side) + (w - side - width + line) as i32;
    Rect {
        position: PhysicalPosition::new(x, (top + head) as i32).into(),
        size: PhysicalSize::new(width.saturating_sub(line).max(1), (h - top).saturating_sub(head).max(1)).into(),
    }
}

/// The bar between two split tabs, in physical pixels. It is window background, not a view, so
/// the window itself gets the mouse there and can resize the split.
fn split_gap(window: &Window) -> u32 {
    (6.0 * platform::scale_of(window)).round().max(3.0) as u32
}

/// Share of the first tab when the bar is centred on `pos`, along an axis that starts at `start`
/// and is `length` long.
fn split_ratio_at(pos: f64, start: u32, length: u32, gap: u32) -> f32 {
    let free = f64::from(length.saturating_sub(gap).max(1));
    ((pos - f64::from(start) - f64::from(gap) / 2.0) / free) as f32
}

fn split_rects(window: &Window, layout: Layout, sv: SplitView) -> (Rect, Rect) {
    let (w, h, top, side) = physical_layout(window, layout);
    let gap = split_gap(window);
    let x0 = layout.content_x(side);
    let cw = (w - side - taken(window, layout, w - side)).max(2);
    let ch = (h - top).max(2);
    let ratio = f64::from(sv.ratio.clamp(0.25, 0.75));
    match sv.orientation {
        SplitOrientation::Horizontal => {
            let avail = cw.saturating_sub(gap);
            let w1 = ((f64::from(avail) * ratio).round() as u32).clamp(1, avail.saturating_sub(1).max(1));
            let w2 = avail.saturating_sub(w1).max(1);
            (
                Rect { position: PhysicalPosition::new(x0, top as i32).into(), size: PhysicalSize::new(w1, ch).into() },
                Rect {
                    position: PhysicalPosition::new(x0 + (w1 + gap) as i32, top as i32).into(),
                    size: PhysicalSize::new(w2, ch).into(),
                },
            )
        }
        SplitOrientation::Vertical => {
            let avail = ch.saturating_sub(gap);
            let h1 = ((f64::from(avail) * ratio).round() as u32).clamp(1, avail.saturating_sub(1).max(1));
            let h2 = avail.saturating_sub(h1).max(1);
            (
                Rect { position: PhysicalPosition::new(x0, top as i32).into(), size: PhysicalSize::new(cw, h1).into() },
                Rect {
                    position: PhysicalPosition::new(x0, (top + h1 + gap) as i32).into(),
                    size: PhysicalSize::new(cw, h2).into(),
                },
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_requests_follow_the_setting() {
        let refuse = Arc::new(AtomicBool::new(true));
        let answer = permission_answer(refuse.clone());
        assert_eq!(answer(PermissionKind::Camera), PermissionResponse::Deny);
        assert_eq!(answer(PermissionKind::Microphone), PermissionResponse::Deny);
        // The handler of an open page sees the change, and never grants by itself.
        refuse.store(false, Ordering::Relaxed);
        assert_eq!(answer(PermissionKind::Camera), PermissionResponse::Default);
        assert_eq!(answer(PermissionKind::Microphone), PermissionResponse::Default);
    }

    #[test]
    fn split_bar_follows_the_pointer() {
        // 1000 px wide after a 200 px sidebar, 6 px bar: the middle is half and half.
        assert!((split_ratio_at(700.0, 200, 1000, 6) - 0.5).abs() < 0.001);
        assert!((split_ratio_at(203.0, 200, 1000, 6)).abs() < 0.001);
        assert!((split_ratio_at(1197.0, 200, 1000, 6) - 1.0).abs() < 0.001);
        assert!(split_ratio_at(0.0, 0, 0, 6).is_finite());
    }

    /// #68, #17 and #56: the page began where our bar still was, and left a gap beside the sidebar.
    #[test]
    fn the_page_touches_the_bar_and_the_sidebar_and_never_covers_them() {
        // Maximized on a full HD monitor, on the one of #68, restored, and each step of a drag.
        let mut sizes = vec![(1920, 1032), (1536, 976), (1280, 820)];
        sizes.extend((0..200).map(|step| (560 + step * 7, 360 + step * 3)));
        for (bar, sidebar_side, sidebar) in [(82, SidebarSide::None, 0), (72, SidebarSide::None, 0), (44, SidebarSide::Left, 224), (44, SidebarSide::Right, 224), (44, SidebarSide::Left, 48)] {
            let layout = Layout {
                chrome_height: bar,
                sidebar_side,
                sidebar_width: sidebar,
                drawer: 0,
                fullscreen: false,
                alone: false,
                expanded: false,
                covered: false,
                docked: 0,
            };
            for (monitor, text) in [(1.0, 1.0), (1.25, 1.0), (1.5, 1.0), (1.0, 1.5), (1.25, 1.25), (1.5, 2.25)] {
                let scale = monitor * text;
                for (width, height) in &sizes {
                    let (w, h, top, side) = layout_in(PhysicalSize::new(*width, *height), scale, layout);
                    let shown = format!("{width}x{height} at {scale}, bar {bar}, {sidebar_side:?}");
                    // What the engine draws at this scale, to the nearest pixel.
                    assert!((f64::from(top) - f64::from(bar) * scale).abs() <= 0.5, "{shown}: the page begins at {top}");
                    let room = f64::from(sidebar) * scale;
                    if f64::from(*width) - room >= 200.0 {
                        assert!((f64::from(side) - room).abs() <= 0.5, "{shown}: {side} for the sidebar");
                    }
                    let x = layout.content_x(side) as u32;
                    assert_eq!(x, if matches!(sidebar_side, SidebarSide::Left) { side } else { 0 }, "{shown}");
                    assert!(side < w && top < h, "{shown}: no page left");
                }
            }
        }
    }

    #[test]
    fn the_page_keeps_its_place_under_the_open_sidebar() {
        let layout = |sidebar_side, drawer| Layout {
            chrome_height: 44,
            sidebar_side,
            sidebar_width: 48,
            drawer,
            fullscreen: false,
            alone: false,
            expanded: false,
            covered: false,
            docked: 0,
        };
        for drawer in [0, 60, 176] {
            assert_eq!(layout(SidebarSide::Left, drawer).content_x(48), 48);
            assert_eq!(layout(SidebarSide::Right, drawer).content_x(48), 0);
        }
        assert_eq!(layout(SidebarSide::Left, 176).drawer_span(1000, 48), (48, 224));
        assert_eq!(layout(SidebarSide::Right, 176).drawer_span(1000, 48), (776, 952));
        assert_eq!(layout(SidebarSide::Left, 0).drawer_span(1000, 48), (0, 0));
        assert_eq!(layout(SidebarSide::Left, 176).drawer_span(1000, 0), (0, 0), "full screen has no sidebar");
        assert_eq!(layout(SidebarSide::Right, 176).drawer_span(150, 48), (0, 102), "a very narrow window");
    }

    #[test]
    fn a_side_panel_counts_at_the_right_of_the_pages() {
        let layout = |sidebar_side, alone| Layout {
            chrome_height: 44,
            sidebar_side,
            sidebar_width: 224,
            drawer: 0,
            fullscreen: false,
            alone,
            expanded: false,
            covered: false,
            docked: 360,
        };
        assert_eq!(layout(SidebarSide::None, false).right_px(), 360);
        assert_eq!(layout(SidebarSide::Left, false).right_px(), 360);
        assert_eq!(layout(SidebarSide::Right, false).right_px(), 584);
        assert_eq!(layout(SidebarSide::None, true).right_px(), 0, "one page has the whole window");
    }

    #[test]
    fn tokens_are_unique_hex() {
        let a = new_token();
        let b = new_token();
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn shortcut_script_embeds_the_token() {
        let s = shortcut_script("abc123", 0, false, false);
        assert!(s.contains("\"abc123\""));
        assert!(s.contains("isTrusted"));
        assert!(s.contains("window.opener"), "popups get no shortcuts");
        assert_eq!(s.contains("pageUsed"), !platform::SEES_INPUT);
        assert_eq!(s.contains(r#""IFRAME""#), !platform::SEES_INPUT, "a click in a frame can open a window of the page");
    }

    /// With all of its parts, whatever this system needs: a name that two of them used made every click
    /// in a frame go unnoticed.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_click_in_a_frame_is_told_and_a_focus_by_script_is_not() {
        use javascriptcore::{Context, ContextExt, ExceptionExt};
        const PAGE: &str = r#"
            var listeners = {}, waiting = [], sent = [], frame = { tagName: "IFRAME" }, body = { tagName: "BODY" };
            var document = { activeElement: body, visibilityState: "visible", addEventListener: function () {} };
            var window = {
              addEventListener: function (kind, run) { (listeners[kind] = listeners[kind] || []).push(run); },
              removeEventListener: function () {},
              requestAnimationFrame: function () { if (!arguments.length) throw new TypeError("no callback"); },
              queueMicrotask: function (run) { waiting.push(run); },
              webkit: { messageHandlers: { ipc: { postMessage: function (text) { sent.push(JSON.parse(text).cmd); } } } }
            };
            function rest() { waiting.splice(0).forEach(function (run) { run(); }); }
            // Between two listeners the engine runs what waits, unless a script of the page is at work.
            function fire(kind, target, byScript, button) {
              var e = { type: kind, isTrusted: true, button: button, composedPath: function () { return [target]; } };
              (listeners[kind] || []).forEach(function (run) { run(e); if (!byScript) rest(); });
              rest();
              return sent.splice(0).join(" ");
            }"#;
        const TEST: &str = r#"
            var said = [];
            document.activeElement = frame;
            said.push(fire("blur", window, true), fire("pointerover", frame, false));
            document.activeElement = body;
            said.push(fire("blur", window, false));
            document.activeElement = { tagName: "MY-LOGIN", shadowRoot: { activeElement: frame } };
            said.push(fire("blur", window, false));
            clock += 5000;
            said.push(fire("pointerover", body, false), fire("pointerover", frame, false));
            clock += 5000;
            said.push(fire("pointerdown", body, false, 0), fire("pointerdown", body, false, 0), fire("pointerdown", body, false, 2));
            JSON.stringify(said);"#;
        let script = page_script("t", LINK_CLICK_SCRIPT, DRAWN_SCRIPT, HANDLER_SCRIPT, &used_script(0));
        let context = Context::new();
        let mut answer = String::new();
        for code in [PAGE, "var clock = 1e6; Date.now = function () { return clock; };", &script, TEST] {
            answer = context.evaluate(code).map(|a| a.to_string()).unwrap_or_default();
            if let Some(e) = context.exception() {
                panic!("{}", e.report().unwrap_or_default());
            }
        }
        // Every press of the main button is told, also between two tellings of use; the other one isn't.
        assert_eq!(answer, r#"["","","","pageUsed","","pageUsed","pageUsed pagePressed","pagePressed",""]"#);
    }

    /// The engine never hears of it, or it would ask in a window of its own.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_site_that_wants_the_links_of_a_kind_asks_us() {
        use javascriptcore::{Context, ContextExt, ExceptionExt};
        const PAGE: &str = r#"
            var sent = [], engine = [];
            function Navigator() { this.userActivation = { isActive: false }; }
            Navigator.prototype.registerProtocolHandler = function () { engine.push("asked"); };
            Navigator.prototype.unregisterProtocolHandler = function (scheme, url) { engine.push(scheme + " " + url); };
            var navigator = new Navigator(), document = { baseURI: "https://mail.example/inbox/" };
            function URL(url, base) { this.href = base + url; }
            var window = {
              Navigator: Navigator, URL: URL,
              addEventListener: function () {},
              webkit: { messageHandlers: { ipc: { postMessage: function (text) { sent.push(text); } } } }
            };"#;
        const TEST: &str = r#"
            navigator.registerProtocolHandler("mailto", "?to=%s");
            var quiet = sent.length;
            navigator.userActivation.isActive = true;
            navigator.registerProtocolHandler("MAILTO", "?\"to=%s");
            JSON.stringify([quiet, sent.map(JSON.parse), engine]);"#;
        let script = page_script("t", "", "", HANDLER_SCRIPT, "");
        let context = Context::new();
        let mut answer = String::new();
        for code in [PAGE, &script, TEST] {
            answer = context.evaluate(code).map(|a| a.to_string()).unwrap_or_default();
            if let Some(e) = context.exception() {
                panic!("{}", e.report().unwrap_or_default());
            }
        }
        let answer: serde_json::Value = serde_json::from_str(&answer).expect("an answer");
        assert_eq!(answer[0], 0, "without a click nobody is asked");
        assert_eq!(answer[1], serde_json::json!([{
            "cmd": "askHandler", "scheme": "mailto", "url": "https://mail.example/inbox/?\"to=%s", "token": "t",
        }]));
        let of_the_engine = answer[2].as_array().expect("a list");
        assert!(of_the_engine.iter().all(|call| call != "asked"), "{of_the_engine:?}");
        assert_eq!(of_the_engine.len(), 2, "what it kept from before goes: {of_the_engine:?}");
    }

    /// The panel about the missing package comes only when that is the cause. Each line is a page, what its
    /// engine can decode, and whether it tells.
    #[cfg(target_os = "linux")]
    #[test]
    fn only_a_video_that_lacks_its_codec_is_told() {
        use javascriptcore::{Context, ContextExt, ExceptionExt};
        const PAGE: &str = r#"
            var sent, listeners, later, tell, EMBED;
            function open(host, path, can, embeds) {
              sent = []; listeners = {}; later = []; tell = null; EMBED = embeds;
              var on = function (kind, run) { (listeners[kind] = listeners[kind] || []).push(run); };
              document = { addEventListener: on, querySelector: function () { return EMBED ? {} : null; } };
              location = { hostname: host, pathname: path };
              window = {
                addEventListener: on,
                MediaSource: can && { isTypeSupported: function (type) { return can.some(function (c) { return type.indexOf(c) > 0; }); } },
                webkit: { messageHandlers: { ipc: { postMessage: function (text) { sent.push(JSON.parse(text).cmd); } } } }
              };
              run();
            }
            var document, location, window;
            function setTimeout(go) { later.push(go); }
            function URL(address) { this.pathname = address.replace(/^\w+:\/\/[^\/]+|[?#].*$/g, ""); }
            function PerformanceObserver(seen) { this.observe = function () { tell = function (e) { seen({ getEntries: function () { return [e]; } }); }; }; }
            function fire(kind, target, trusted) {
              (listeners[kind] || []).forEach(function (go) { go({ isTrusted: trusted !== false, target: target }); });
            }
            // A file that the page gives to a player. `o.entry`: what the network says about it.
            function play(src, o) {
              var player = Object.assign({ tagName: "VIDEO", networkState: 3, currentSrc: src }, o.player);
              fire("loadstart", player);
              if (o.entry !== null) tell(Object.assign({ name: src }, o.entry));
              fire("error", o.source ? { tagName: "SOURCE", src: src, parentNode: player } : player, o.trusted);
              later.splice(0).forEach(function (go) { go(); });
              return sent.length;
            }
            var NONE = ["vp9"], BOTH = ["mp4a", "avc1", "opus"], MP4 = "https://a.com/film.MP4?x=1";"#;
        const TEST: &str = r#"
            var said = [];
            function check(what, is, want) { if (is !== want) said.push(what + ": " + is); }
            function file(can, src, o) { open("a.com", "/", can); return play(src, o || {}); }
            check("no codec", file(NONE, MP4), 1);
            check("no picture", file(["mp4a", "opus"], MP4), 1);
            check("a source", file(NONE, MP4, { source: true }), 1);
            check("only sound", file(["avc1", "opus"], "https://a.com/song.m4a", { player: { tagName: "AUDIO" } }), 1);
            check("sound that plays", file(["mp4a"], "https://a.com/song.m4a", { player: { tagName: "AUDIO" } }), 0);
            check("both there", file(BOTH, MP4), 0);
            check("not arrived", file(NONE, MP4, { entry: null }), 0);
            check("refused", file(NONE, MP4, { entry: { responseStatus: 403 } }), 0);
            check("protected", file(NONE, MP4, { player: { mediaKeys: {} } }), 0);
            check("another source plays", file(NONE, MP4, { source: true, player: { networkState: 1 } }), 0);
            check("another kind of file", file(NONE, "https://a.com/film.webm"), 0);
            check("made by a script", file(NONE, MP4, { trusted: false }), 0);
            check("an engine that can't be asked", (open("a.com", "/", null), fire("loadstart", {}), fire("load"), sent.length), 0);
            check("twice", (file(NONE, MP4), play(MP4, {})), 1);
            function visit(host, path, can, embeds) { open(host, path, can, embeds); fire("load"); return sent.length; }
            check("watch", visit("www.youtube.com", "/watch", NONE), 1);
            check("short", visit("m.youtube.com", "/shorts/abc", NONE), 1);
            check("with opus", visit("www.youtube.com", "/watch", ["opus"]), 0);
            check("start page", visit("www.youtube.com", "/", NONE), 0);
            check("then a video", (location.pathname = "/watch", fire("yt-navigate-finish"), sent.length), 1);
            check("player in a page", visit("blog.example", "/", NONE, true), 1);
            check("no player", visit("blog.example", "/", NONE), 0);
            check("looks alike", visit("notyoutube.com", "/watch", NONE), 0);
            said.join("\n");"#;
        let script = format!("function run() {{ {} }}", page_script("t", "", "", VIDEO_FAILED_SCRIPT, ""));
        let context = Context::new();
        let mut answer = String::new();
        for code in [PAGE, &script, TEST] {
            answer = context.evaluate(code).map(|a| a.to_string()).unwrap_or_default();
            if let Some(e) = context.exception() {
                panic!("{}", e.report().unwrap_or_default());
            }
        }
        assert_eq!(answer, "");
        assert!(!shortcut_script("t", 0, false, false).contains("videoFailed"), "nothing in a page while nothing is missing");
    }

    #[test]
    fn a_script_of_ours_is_no_gesture_of_the_person() {
        let (now, ago) = (Instant::now(), |secs| Instant::now().checked_sub(Duration::from_secs(secs)));
        let ours = |script, input| {
            Gestures { script: Cell::new(script), input: Cell::new(input), ..Gestures::default() }.are_ours()
        };
        assert!(ours(Some(now), None));
        assert!(ours(Some(now), ago(60)), "a click long ago");
        assert!(!ours(Some(now), ago(8)), "it may have been told up to 4 s before the last one");
        assert!(!ours(ago(6), None), "the engine saw another gesture");
        assert!(!ours(None, None));
    }

    /// An editor can add thousands of elements for one paste. What we put in a page must not look at
    /// each of them, or the page waits for us.
    #[test]
    fn protections_go_into_frames_of_other_sites() {
        let scripts: Vec<_> = website_scripts("privacy", "video", ["passkeys", "", "pictures"]).collect();
        assert_eq!(scripts, [("privacy", false), ("video", false), ("passkeys", true), ("pictures", true)]);
        assert_eq!(website_scripts("", "", ["", "", ""]).count(), 0);
    }

    #[test]
    fn page_scripts_do_not_follow_what_is_written() {
        use crate::preload::{PreloadMode, build_hover_preload_script};
        use crate::privacy::{PrivacyProfile, PrivacySettings, build_protection_script};
        let mut strict = PrivacySettings::default();
        strict.apply_profile(PrivacyProfile::Strict);
        let look = crate::link_preview::Look::of(WindowThemeColors::default());
        let scripts = [
            shortcut_script("abc123", unix_millis() + 60_000, true, true),
            crate::link_preview::script(look, false),
            crate::autofill::build_login_detector_script("abc123"),
            build_protection_script(&strict, None, 1),
            build_hover_preload_script(PreloadMode::Extended, false, false),
            crate::page_scripts::hide(Some(".ad { display: none !important; }"), crate::page_scripts::Hiding::Page, true),
        ];
        for script in &scripts {
            assert!(!script.is_empty());
            let script = script.replace('\'', "\"");
            for name in ["MutationObserver", "selectionchange", "setInterval", "Listener(\"input\"", "Listener(\"beforeinput\""] {
                assert!(!script.contains(name), "{name} in {}", &script[..script.floor_char_boundary(80)]);
            }
        }
    }

    #[test]
    fn fullscreen_layout_hides_chrome() {
        assert_eq!(
            Layout { chrome_height: 82, sidebar_side: SidebarSide::None, sidebar_width: 0, drawer: 0, fullscreen: true, alone: false, expanded: false, covered: false, docked: 0 }
                .content_top(),
            0
        );
        assert_eq!(
            Layout { chrome_height: 82, sidebar_side: SidebarSide::None, sidebar_width: 0, drawer: 0, fullscreen: false, alone: false, expanded: false, covered: false, docked: 0 }
                .content_top(),
            82
        );
    }

    #[test]
    fn view_kinds_follow_the_url() {
        let page = |p: InternalPage| p.display_url();
        assert_eq!(ViewKind::for_url(&page(InternalPage::Settings)), ViewKind::Internal);
        assert_eq!(ViewKind::for_url(&page(InternalPage::History)), ViewKind::Internal);
        assert_eq!(ViewKind::for_url(&page(InternalPage::HttpsWarning)), ViewKind::Internal);
        assert_eq!(ViewKind::for_url(&page(InternalPage::Chrome)), ViewKind::Web);
        assert_eq!(ViewKind::for_url(&page(InternalPage::NewTab)), ViewKind::Web);
        assert_eq!(ViewKind::for_url("https://example.com/"), ViewKind::Web);
        // Neither one of our pages, with their rights, nor a website, with what goes into those.
        let extension = "chrome-extension://lideodimondhipgomnpaiiffgmhkhnaf/options.html";
        assert_eq!(ViewKind::for_url(extension), ViewKind::Extension);
        assert_eq!(ViewKind::for_url("chrome-extension://settings/"), ViewKind::Web);
        assert_eq!(ViewKind::for_url(&format!("https://{PROTOCOL_SCHEME}.netlify.app/")), ViewKind::Web);
        // Unknown internal pages show the "not found" page in an internal view.
        assert_eq!(ViewKind::for_url(&format!("{PROTOCOL_SCHEME}://nope")), ViewKind::Internal);
    }

    #[test]
    fn every_window_icon_can_be_read() {
        assert!(ShipIcon::ALL.iter().all(|&style| window_icon(style, 48).is_some()));
    }
}
