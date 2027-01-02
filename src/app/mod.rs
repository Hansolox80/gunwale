//! Central application state and command dispatch.
//!
//! [`Browser`] owns the tab model, the preferences and the window/web views,
//! and turns IPC messages, engine callbacks, storage answers, menu clicks and
//! timer ticks into state changes. The top bar is re-rendered from a single
//! JSON snapshot that is pushed at most once per event-loop iteration.
//!
//! Nothing here blocks on disk: history, bookmarks, zoom, favicons, downloads
//! and even config/session writes go to the storage thread, whose answers come
//! back as [`UserEvent::Storage`].
//!
//! Split by topic:
//! * `mod.rs` — events, tab lifecycle, navigation, sleeping, zoom, timers;
//! * `overlay.rs` — address bar suggestions, find bar and popovers;
//! * `pages.rs` — internal pages, storage answers, downloads, migration,
//!   userscripts, updater, and double-confirmed data clearing;
//! * `render.rs` — the top bar state snapshot;
//! * `timemachine.rs` — snapshots of pages and sessions;
//! * `windows.rs` — what several normal windows have in common.

mod extensions;
mod lists;
mod main_menu;
mod overlay;
mod pages;
mod profiles;
mod prompts;
mod render;
mod timemachine;
mod titles;
mod updates;
mod windows;
mod webapps;
pub mod tab_drag;
mod tab_moves;
mod workspaces;

pub use tab_moves::waiting_session;

use std::cell::{Cell, RefCell};
use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::WindowId;

use crate::adblock::{self, AdBlockTier, AdBlocker, ResourceType};
use crate::autofill;
use crate::codecs::Missing;
use crate::consumption::{self, Consumption};
use crate::config::{
    Config, LayoutMode, NewTabPage, NewTabPlacement, NewTabPrefs, Paths, Session, SessionGroup, SessionSplit, SessionTab, Search, StartupBehavior, Theme,
    ToolbarButtons, WebFontSize, WebFonts, WindowPlace,
};
use crate::downloader::DownloadControl;
use crate::downloads::{self, Downloads};
use crate::drawer::Drawer;
use crate::energy::{self, PowerStatus};
use crate::extensions::{Extensions, id_of_address};
use crate::favicons::{self, SharedFavicons};
use crate::fullscreen::FullScreen;
use crate::i18n;
use crate::import_preview;
use crate::ipc::{self, Capability, DragStep, HttpsWarningAction, IpcMessage, Shortcut, Source, TabAction};
use crate::keys::{self, Combo, Pressed};
use crate::default_browser::Standing;
use crate::launch::LaunchRequest;
use crate::link_preview;
use crate::loads::{LoadId, LoadSeq};
use crate::memory;
use crate::migration::{BrowserPreview, DetectedBrowser, DuplicatePolicy, Found, ImportOptions};
use crate::navigation::{self, HistoryMove, OmniboxTarget, SearchEngine};
use crate::owner_only;
use crate::page_scripts::{self, Hiding, PageFile, SleepProbe};
use crate::pictures;
use crate::platform::{
    self, MenuChoice, DownloadHooks, EngineSwitches, LinkClick, PendingDownload, PrivacyRequestPolicy, TabHooks, TabSignal, TitlebarMetrics,
    WebContextMenuInfo, WindowEventSignal, WindowThemeColors,
};
use crate::preload;
use crate::privacy::{self, PrivacySettings};
use crate::private_mode::{PrivateProfile, StoragePolicy};
use crate::prompts::{Ask, Prompts, Question, Reply, hold, outside_address};
use crate::protocol::{self, InternalPage};
use crate::stats::{StatsRange, StatsRecorder};
use crate::storage::{
    Bookmark, BookmarkFolder, DownloadRecord, ImportBatchSummary, Job,
    Query, SiteAnswer, StorageEvent, StorageHandle, Tag, unix_now,
};
use crate::ship_icon::ShipIcon;
use crate::tabs::{
    self, Activation, DraftField, Placement, SOUND_MAY_COME_BACK, SplitOrientation, TabGroupColor, TabGroupId, TabId,
    TabManager, TabState,
};
use crate::uninstaller::UninstallError;
use crate::update_install;
use crate::updater::UpdateOutcome;
use crate::timemachine::library::Handle;
use crate::userscripts::UserScriptStore;
use crate::vault::{PasswordEntry, Vault};
use crate::video_ads;
use crate::webapps::WebApp;
use crate::webview::{Home, House, Layout, Owner, PanelNews, Rest, SidebarSide, TabPrivacyOptions, ViewError, ViewId, ViewKind, Views};
use crate::zoom;

use extensions::ExtensionPanels;
pub use extensions::ExtensionNews;
use overlay::{FindState, OverlayState};
use timemachine::Machine;
pub use timemachine::MachineEvent;
pub use webapps::window_of;
pub use windows::News;
use windows::SharedWindows;
use updates::Updates;

/// How often to look at the battery where the system may not report changes.
const POWER_CHECK_INTERVAL: Duration = Duration::from_secs(60);
/// Writing shortcuts and drawing a pinned one again take the system's time, not the window's.
static SHORTCUT_ICONS: crate::latest::Latest = crate::latest::Latest::new();

/// Before the program ends: a pinned shortcut is taken away and written back.
pub fn finish_shortcut_icons() {
    SHORTCUT_ICONS.finish();
}

/// The window is up and the first page is drawn by then.
const SHORTCUTS_AFTER_START: Duration = Duration::from_secs(4);
/// Minimum time between two session writes.
const SESSION_SAVE_DELAY: Duration = Duration::from_secs(3);
/// Minimum interval between batched local statistics flushes to SQLite.
const STATS_FLUSH_INTERVAL: Duration = Duration::from_secs(60);
/// How long a tab may take to report its scroll position before sleeping.
const SLEEP_PROBE_TIMEOUT: Duration = Duration::from_millis(400);
/// Where the engine has the blocker's rules itself, ours leave memory when they were not used for this
/// long (8 MB with the Standard lists, 11 MB with the Full ones).
const RULES_KEPT_FOR: Duration = Duration::from_secs(60);
/// A page that plays something, or holds text that would be lost, stays awake for this long.
const ASK_AGAIN_AFTER: Duration = Duration::from_secs(5 * 60);
/// Pictures and frames that the blocker stops come in groups: their boxes are hidden together.
const HIDE_BOXES_IN: Duration = Duration::from_millis(300);
/// See [`Browser::settle_soon`].
const SETTLES_IN: Duration = Duration::from_millis(1500);
/// From a click that asks for a tab until the engine, or the page itself, opens it.
const CLICK_OPENS_WITHIN: Duration = Duration::from_secs(1);
/// A file that was meant for a tab opens there when it is whole this soon after the click. Later the
/// person does something else.
const SHOWS_WITHIN: Duration = Duration::from_secs(30);

/// Pages of another program that load at the same time.
const LINKS_AT_ONCE: usize = 8;

/// The vault closes after this long without a use, so that its key isn't in memory all day.
const VAULT_REST: Duration = Duration::from_secs(5 * 60);

/// Longest time the previous tab stays on screen while the next one is drawn.
const LEAVING_LIMIT: Duration = Duration::from_millis(250);
/// From a page's word that it drew a frame until the frame is on the screen.
const FRAME_ON_SCREEN: Duration = Duration::from_millis(16);
/// How long a tab that was just left is still drawn under the next one: going back to it shows it
/// at once. After that it is hidden and suspended, so nothing is drawn while the browser is idle.
const WARM_FOR: Duration = Duration::from_secs(10);
const WARM_TABS: usize = 2;
/// How long a page is out of sight before it gives memory back, where the engine doesn't see to that: who
/// looks something up in another tab and comes back finds it as it was.
const TRIM_AFTER: Duration = Duration::from_secs(20);

/// Which script result is coming back from a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptKind {
    Favicon,
    SleepProbe,
    /// Whether a page out of sight plays something.
    Plays,
    /// Whether the page is a file that the engine shows by itself.
    PageFile,
    /// How far down the page is, for a click on its tab.
    ScrollTop,
    Find,
    /// Resources referenced by the page (blocked counter, see
    /// `platform::BLOCK_COUNT_PROBE`).
    BlockProbe,
    /// How many elements the ad-hiding style sheet matched.
    Hidden,
    /// Whether a restart would lose something the person wrote (automatic updates).
    Unsaved,
    /// The title of the page that stayed.
    Title,
}

/// Tabs already replaced by another one, where views can be put over each other.
#[derive(Debug, Default)]
struct Leaving {
    /// Still on screen, oldest (the one the person sees) first, until the active one is drawn.
    /// Without this the empty window would flash in between.
    tabs: Vec<TabId>,
    /// Or the New Tab page is, which the top bar draws: it goes on covering the window.
    new_tab: bool,
    until: Option<Instant>,
    /// Under the active one and still drawn, newest last, with the time to hide them.
    warm: Vec<(TabId, Instant)>,
    /// Out of sight, and silent only for a short while.
    silent: Vec<(TabId, Instant)>,
}

impl Leaving {
    /// `to` replaces `from`; `wait` when it still has to be drawn. Returns the tabs that leave the
    /// screen now.
    fn switch(&mut self, from: impl IntoIterator<Item = TabId>, to: TabId, wait: bool, now: Instant) -> Vec<TabId> {
        let drawn = self.tabs.contains(&to) || self.is_warm(to);
        self.warm.retain(|&(t, _)| t != to);
        self.tabs.extend(from);
        self.tabs.retain(|&t| t != to);
        if drawn || !wait || self.new_tab || self.tabs.is_empty() {
            return self.take();
        }
        self.until.get_or_insert(now + LEAVING_LIMIT);
        Vec::new()
    }

    /// The New Tab page is replaced, and stays until the next one is drawn. Nobody saw the tabs that it
    /// covers.
    fn switch_from_new_tab(&mut self, from: impl IntoIterator<Item = TabId>, now: Instant) -> Vec<TabId> {
        self.new_tab = true;
        self.until.get_or_insert(now + LEAVING_LIMIT);
        self.tabs.extend(from);
        std::mem::take(&mut self.tabs)
    }

    fn hurry(&mut self, until: Instant) {
        self.until = self.until.map(|t| t.min(until));
    }

    fn take(&mut self) -> Vec<TabId> {
        (self.until, self.new_tab) = (None, false);
        std::mem::take(&mut self.tabs)
    }

    fn is_warm(&self, id: TabId) -> bool {
        self.warm.iter().any(|&(t, _)| t == id)
    }

    /// Keep `id` drawn for a while. Returns the tab that has to make room for it.
    fn keep_warm(&mut self, id: TabId, now: Instant) -> Option<TabId> {
        self.warm.retain(|&(t, _)| t != id);
        self.warm.push((id, now + WARM_FOR));
        (self.warm.len() > WARM_TABS).then(|| self.warm.remove(0).0)
    }

    fn take_warm(&mut self) -> impl Iterator<Item = TabId> + use<> {
        std::mem::take(&mut self.warm).into_iter().map(|(t, _)| t)
    }

    /// They went to another window.
    fn forget(&mut self, ids: &[TabId]) {
        self.tabs.retain(|t| !ids.contains(t));
        for list in [&mut self.warm, &mut self.silent] {
            list.retain(|(t, _)| !ids.contains(t));
        }
    }

    /// `id` is put away once more then, or gives memory back ([`platform::TRIMS_PAGES`]).
    fn look_again(&mut self, id: TabId, until: Instant) {
        self.silent.retain(|&(t, _)| t != id);
        self.silent.push((id, until));
    }

    /// Tabs whose time under the active one, or to make sound again, is over, and when to look again.
    fn cooled(&mut self, now: Instant) -> (Vec<TabId>, Option<Instant>) {
        let all = || self.warm.iter().chain(&self.silent);
        let cold = all().filter(|&&(_, at)| now >= at).map(|&(t, _)| t).collect();
        let next = all().map(|&(_, at)| at).filter(|&at| now < at).min();
        self.warm.retain(|&(_, at)| now < at);
        self.silent.retain(|&(_, at)| now < at);
        (cold, next)
    }
}

/// Download progress and lifecycle events delivered into the event loop.
#[derive(Debug, Clone)]
pub enum DownloadNotice {
    /// A picture of a page was written, with its size, or why not.
    Picture {
        url: String,
        saved: Result<(PathBuf, u64), String>,
    },
    Started(u64),
    Progress(u64),
    /// The person has to say whether to keep the file.
    Unsure(u64),
    Finished(u64),
    /// The downloads folder takes no files.
    NoFolder {
        request: PendingDownload,
    },
    SaveChosen {
        request: PendingDownload,
        chosen_path: Option<PathBuf>,
    },
    /// Our own downloader has the file that the web engine holds.
    AccelAccepted {
        id: u64,
    },
    /// It got another answer, or none: the web engine writes the file.
    AccelRefused {
        id: u64,
    },
    AccelProgress {
        id: u64,
        received: u64,
        total: Option<u64>,
        speed_bps: u64,
        eta_secs: Option<u64>,
        segments: u8,
    },
    AccelFinished {
        id: u64,
        success: bool,
        cancelled: bool,
        final_path: Option<PathBuf>,
        total: Option<u64>,
        error: Option<String>,
    },
}

/// Last navigation failure stored for a tab displaying `gunwale://error`.
#[derive(Debug, Clone)]
pub(super) struct TabErrorInfo {
    pub url: String,
    pub host: String,
    pub code: String,
    pub category: String,
    pub clean_target_url: Option<String>,
    pub clean_target_host: Option<String>,
    pub is_ad_redirect: bool,
}

/// Extracted data returned from the off-UI migration thread.
#[derive(Debug, Clone)]
pub struct MigrationPayload {
    pub source_name: String,
    pub found: Found,
    pub duplicate_policy: DuplicatePolicy,
}

/// Events delivered to the event loop from web view callbacks, the storage
/// thread, updater, migration worker, and menus.
#[derive(Debug, Clone)]
pub enum UserEvent {
    /// The shortcuts have the chosen icon, or couldn't get it (`None`).
    ShortcutIcons {
        window: WindowId,
        done: Option<crate::ship_icon::Shortcuts>,
    },
    Ipc {
        window: WindowId,
        source: Source,
        url: String,
        body: String,
    },
    TitleChanged {
        window: WindowId,
        tab: TabId,
        view: ViewId,
        title: String,
    },
    PageLoad {
        window: WindowId,
        tab: TabId,
        view: ViewId,
        finished: bool,
        url: String,
    },
    NewWindowRequested {
        window: WindowId,
        opener: TabId,
        url: String,
        click: Option<LinkClick>,
    },
    /// A file was dropped on the top bar, or on the New Tab page that it draws.
    FileDropped {
        window: WindowId,
        url: String,
    },
    /// A tab goes to a window of its own.
    TabLeaves {
        window: WindowId,
        tab: TabId,
    },
    /// The pointer holds a tab (`IpcMessage::TabDrag`).
    TabDrag {
        window: WindowId,
        tab: TabId,
        step: DragStep,
        outside: bool,
        grab: (f64, f64),
    },
    /// Where in the strip of `window` the tab goes that was let go over it.
    TabDropHere {
        window: WindowId,
        index: usize,
        group: Option<TabGroupId>,
    },
    /// An internal page's view wants to show a website or the New Tab page
    /// (or the other way round): the tab needs a view of the other kind.
    CrossNavigate {
        window: WindowId,
        tab: TabId,
        url: String,
    },
    Tab {
        window: WindowId,
        tab: TabId,
        signal: TabSignal,
    },
    Script {
        window: WindowId,
        tab: TabId,
        kind: ScriptKind,
        result: String,
    },
    Storage(StorageEvent),
    Download {
        window: WindowId,
        notice: DownloadNotice,
    },
    /// The small picture of a page that left the screen, for the card of its tab.
    CardPicture {
        window: WindowId,
        tab: TabId,
        url: String,
        picture: Vec<u8>,
    },
    /// What the engine keeps for each site, for the list in Settings.
    EngineAnswers {
        window: WindowId,
        tab: TabId,
        answers: Vec<SiteAnswer>,
    },
    /// What the process of a page takes, for the card of its tab.
    TabMemory {
        window: WindowId,
        tab: TabId,
        memory: Option<memory::PageMemory>,
    },
    /// The next picture of the screen, while the sidebar opens or closes.
    DrawerMoves {
        window: WindowId,
    },
    /// The softened copy of the New Tab picture, for the `task` that asked for it.
    WallpaperSoftened {
        window: WindowId,
        task: u64,
        blur: u8,
        picture: Vec<u8>,
    },
    DataCleared {
        window: WindowId,
        ok: bool,
    },
    /// The person answered the system's request to unlock its keyring.
    KeyringAnswered {
        window: WindowId,
        unlocked: bool,
    },
    Menu(MenuChoice),
    /// The system asked the program to end: close every window as if the person had.
    Quit,
    /// Open a new isolated Private Browsing window inside the event loop, showing `urls`.
    OpenPrivateWindow {
        urls: Vec<String>,
    },
    /// Open this as if a program had asked for it: links in a normal window, a site in its own.
    Open(LaunchRequest),
    /// Another copy of the browser was started and hands over what it was asked to open.
    Launch {
        request: LaunchRequest,
        /// Tells the other copy that it can exit.
        handled: Sender<()>,
    },
    /// Lightweight update check finished.
    UpdateChecked {
        window: WindowId,
        manual: bool,
        outcome: UpdateOutcome,
    },
    /// Progress of the update that is being downloaded and checked.
    UpdateStep {
        window: WindowId,
        step: update_install::Step,
    },
    /// Multi-browser migration extraction finished off the UI thread.
    MigrationLoaded {
        window: WindowId,
        tab: TabId,
        cap: Capability,
        payload: Box<MigrationPayload>,
    },
    MigrationProgress {
        window: WindowId,
        tab: TabId,
        cap: Capability,
        stage: String,
        percent: u8,
    },
    /// The system was asked to make this the default browser, and is ready.
    DefaultBrowserAsked {
        window: WindowId,
        tab: TabId,
        cap: Capability,
        done: bool,
    },
    DefaultBrowser {
        window: WindowId,
        tab: TabId,
        cap: Capability,
        standing: Standing,
        /// The system kept another one, although it was asked.
        unchanged: bool,
    },
    /// What all processes of the browser take, for the page of the statistics.
    MemoryNow {
        window: WindowId,
        tab: TabId,
        now: Consumption,
    },
    MigrationPreview {
        window: WindowId,
        tab: TabId,
        cap: Capability,
        preview: BrowserPreview,
    },
    /// The blocker has its rules in memory.
    AdblockLoaded {
        window: WindowId,
    },
    /// The filter lists of `tier` were asked for.
    ListsChecked {
        window: WindowId,
        tier: AdBlockTier,
        checked: crate::filter_lists::Checked,
    },
    /// On-demand network diagnostics finished for the native error page.
    DiagnosticsReady {
        window: WindowId,
        tab: TabId,
        /// The address that failed.
        url: String,
        payload: serde_json::Value,
    },
    /// Deferred `ERR_CONNECTION_ABORTED` grace timer expired; show error unless a download took over.
    DeferredNavigationAbort {
        window: WindowId,
        tab: TabId,
        url: String,
        code: String,
        load: LoadId,
    },
    /// What removes the browser waits for every window to close, or it could not be started.
    UninstallStarted {
        window: WindowId,
        reply: Option<(TabId, Capability)>,
        result: Result<(), UninstallError>,
    },
    TimeMachine {
        window: WindowId,
        event: MachineEvent,
    },
    /// Of the panel under the button of an extension.
    ExtensionPanel {
        window: WindowId,
        news: PanelNews,
    },
    Extensions {
        window: WindowId,
        news: ExtensionNews,
    },
    /// Open these tabs in a window of their own.
    OpenWindow {
        session: Box<Session>,
    },
    /// Open a normal window with an empty tab.
    NewWindow,
    /// For the other normal windows.
    News {
        from: WindowId,
        news: News,
    },
    /// Native OS window events (frameless controls, focus, mouse back/forward, shortcuts).
    WindowSignal {
        window: WindowId,
        signal: WindowEventSignal,
    },
}

/// Where a storage answer should go.
#[derive(Debug, Clone, PartialEq)]
enum QueryTarget {
    /// Reply to an internal page in a tab.
    Page(TabId, Capability),
    Suggest,
    /// What was decided before about this question of a page.
    Question(u64),
    /// Full bookmark list (bookmarks bar, star state).
    BookmarkCache,
    /// Recent stored downloads for the Downloads popover.
    DownloadsPopover,
    Startup,
    Clear,
    DeleteBookmarks(TabId, Capability),
    ImportReply {
        tab: TabId,
        cap: Capability,
        source_name: String,
        /// Bookmarks that were left out before the database saw them.
        left_out: usize,
        quick_links_added: usize,
        search_engines_found: usize,
        /// Tabs of the other browser, for a workspace of their own.
        tabs: Option<Box<Session>>,
        /// What the person must know about an import that brought only a part.
        warning: Option<String>,
    },
}

struct PendingSleep {
    deadline: Instant,
    /// The user asked for this tab specifically (sleep even if media plays).
    force: bool,
}

/// Where the system's request to unlock its keyring stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum KeyringRequest {
    #[default]
    Idle,
    Asking,
    Refused,
}

/// "Clear browsing data" waits for the database and the engine.
struct ClearJob {
    reply: Option<(TabId, Capability)>,
    pending: u8,
    ok: bool,
    is_factory_reset: bool,
}

/// A page that has just come.
struct Settling {
    at: Instant,
    /// It came without a load, so nothing has counted it yet.
    visit: bool,
}

pub struct Browser {
    views: Views,
    tabs: TabManager,
    config: Config,
    paths: Paths,
    proxy: EventLoopProxy<UserEvent>,
    storage: StorageHandle,
    storage_policy: StoragePolicy,
    /// This window closed: what the engine still tells of its downloads goes to the stored list.
    gone: Rc<std::cell::Cell<bool>>,
    private_profile: Option<PrivateProfile>,
    adblock: Rc<AdBlocker>,
    shared_privacy: Rc<RefCell<PrivacySettings>>,
    /// The same ones, as the pages of this window find them.
    house: Rc<House>,
    session_seed: u64,
    /// See [`video_ads::script`].
    video_mark: u64,
    /// Hosts allowed to load HTTP for this session ("Continue to HTTP once").
    temp_http_allowed: HashSet<String>,
    /// Tabs whose navigation was auto-upgraded from HTTP to HTTPS: `tab -> (orig_http, upgraded_https)`.
    https_upgraded: HashMap<TabId, (String, String)>,
    /// The address of the warning that a tab got here. Its page says which one is meant, and anybody can write an
    /// address for that page.
    https_warnings: HashMap<TabId, String>,
    /// Per-tab native error page state (`gunwale://error`); cleaned on close or navigation.
    tab_errors: HashMap<TabId, TabErrorInfo>,
    /// What the engine made a download of because of its type, not because someone asked for that:
    /// the address, the type and when.
    not_shown: Vec<(String, String, Instant)>,
    /// Addresses with a user name or a password in them, which only the engine gets.
    login_addresses: HashMap<TabId, String>,
    /// Tabs whose next "finished" event belongs to a page that another navigation cut short.
    replaced_loads: HashSet<TabId>,
    /// Tabs where the engine shows its own error page. Ours follows; it is not a visit.
    engine_errors: HashSet<TabId>,
    /// Tabs whose web view has not shown any page yet.
    blank_views: HashSet<TabId>,
    /// Tabs whose web view was made before the protections were changed. A view keeps those it was
    /// made with, so these get another one when they are loaded again.
    old_protections: HashSet<TabId>,
    /// Tabs that went back or forward: the page they load is not a new visit.
    history_moves: HashMap<TabId, HistoryMove>,
    downloads: Rc<RefCell<Downloads>>,
    download_folder: Rc<RefCell<String>>,
    ask_before_download: Rc<std::cell::Cell<bool>>,
    /// Active pause/resume/cancel handles for Rust-managed accelerated downloads.
    active_downloads: HashMap<u64, DownloadControl>,
    /// The ones of `active_downloads` whose file the web engine still holds.
    offered: HashMap<u64, pages::Offered>,
    taken_over: Vec<pages::TakenOver>,
    /// Bounded in-memory retry metadata for session downloads (never persisted in Private Mode).
    download_requests: HashMap<u64, PendingDownload>,
    /// Tabs that recently triggered an HTTP(S) download handoff (suppresses spurious abort errors).
    recent_download_tabs: HashMap<TabId, (String, Instant)>,
    pending_aborts: HashMap<TabId, (String, Instant)>,
    /// Last list read from the database (for the Downloads page actions).
    stored_downloads: Vec<DownloadRecord>,
    /// Per-site zoom (host -> level), loaded once at startup.
    zoom_levels: HashMap<String, f64>,
    /// Origin -> favicon key.
    favicon_keys: HashMap<String, String>,
    /// Blocked resources already counted per tab since its page started
    /// loading (only where the engine doesn't report blocked requests).
    blocked_urls: HashMap<TabId, HashSet<String>>,
    /// Per-tab breakdown of network vs. cosmetic blocks for the Shield popover.
    blocked_network_by_tab: HashMap<TabId, u32>,
    blocked_cosmetic_by_tab: HashMap<TabId, u32>,
    bookmarks: Vec<Bookmark>,
    bookmark_folders: Vec<BookmarkFolder>,
    bookmark_urls: HashSet<String>,
    latest_import_batch: Option<ImportBatchSummary>,
    /// Lazy per-site userscripts & custom CSS (empty = zero overhead).
    userscripts: UserScriptStore,
    /// Number of the last note that this window saved.
    notes_edit: u32,
    /// Changes with the picture that the views get: part of its address.
    wallpaper_version: u64,
    /// The last time a picture was asked for. An older softened copy comes too late.
    wallpaper_task: u64,
    /// Cached detected browsers (empty until the user opens Migration).
    detected_browsers: Vec<DetectedBrowser>,
    /// Hardware acceleration as applied at startup (changes need a restart).
    /// What the engine was started with.
    engine_switches: EngineSwitches,
    /// Snapshot of host battery / AC state (queried on demand, never idle-polled).
    power_status: PowerStatus,
    /// Present only while the Energy Saver follows the battery.
    power_watch: Option<platform::PowerWatch>,
    theme_watch: Option<platform::ThemeWatch>,
    /// The narrow sidebar, which opens while the pointer is on it.
    drawer: Drawer,
    /// What the pages of tabs in the background look like, while the cards show it.
    pub(super) cards: pictures::Cards,
    /// What their processes take, while a person looks at a card.
    pub(super) measured: memory::Measured,
    next_power_check: Instant,
    /// OS dark mode preference (queried once at startup and when switching to System mode).
    system_dark: bool,
    /// Local encrypted vault — opened lazily on first Vault command ONLY (0 RAM when unused).
    vault: Option<Vault>,
    /// It closes some time after this, and its key leaves memory.
    vault_used: Instant,
    keyring_request: KeyringRequest,
    /// A login to save as soon as the keyring that protects the vault is unlocked.
    login_to_save: Option<PasswordEntry>,
    /// Tabs whose current page origin has at least one saved login in the local vault.
    pub(super) tab_has_saved_passwords: HashSet<TabId>,
    /// Local-only browsing/privacy/performance statistics accumulator (strict no-op in Private Mode).
    stats: StatsRecorder,
    last_stats_flush: Instant,
    last_stats_range: StatsRange,
    last_energy_tick: Instant,
    /// Peak observed speed (bytes/sec) per active session download id.
    download_peak_speed: HashMap<u64, u64>,
    /// Bar between two split tabs: under the pointer, and being dragged.
    split_bar_hover: bool,
    split_bar_drag: bool,
    /// Scheduled clipboard auto-clear for copied vault secrets (None when idle).
    pending_clipboard_clear: Option<(Instant, String)>,
    /// The workspace that this window was opened from or saved as.
    workspace: Option<String>,
    /// The name of the profile, when there is more than one.
    profile: Option<String>,
    /// The site that this window is for.
    app: Option<WebApp>,
    full_screen: FullScreen,
    maximized: bool,
    /// What this window last wrote about its place.
    kept_place: Cell<Option<WindowPlace>>,
    chrome_ready: bool,
    chrome_dirty: bool,
    downloads_dirty: bool,
    session_dirty: bool,
    titles: titles::TitleSaver,
    /// A file with settings, until the person answers.
    import: import_preview::Waiting,
    machine: Machine,
    extensions: ExtensionPanels,
    /// This and the other normal windows.
    windows: SharedWindows,
    number: u32,
    /// Looks for updates and new lists, for all of them.
    leads: bool,
    /// A style that was chosen before this start: the shortcuts are looked at once. An earlier version
    /// changed them only on a click of their own, and the installer writes them with its icon again.
    shortcuts_due: Option<Instant>,
    last_session_save: Instant,
    next_memory_check: Instant,
    updates: Updates,
    /// The next start restores the tabs, whatever the startup preference says.
    restarting: bool,
    restart_helper: Option<update_install::Helper>,
    lists: lists::Lists,
    /// Pages that finished loading before the blocker had its rules.
    unhidden: HashSet<TabId>,
    settling: HashMap<TabId, Settling>,
    /// The last window that a page tried to open by itself.
    refused_windows: HashMap<TabId, String>,
    /// What the pages ask the person.
    prompts: Prompts,
    /// Pictures and frames that the blocker stopped, and when their boxes are hidden.
    boxes: HashMap<TabId, (Instant, Vec<String>)>,
    overlay: OverlayState,
    find: FindState,
    leaving: Leaving,
    /// The last tab opened behind another one, with the tab whose link it was.
    opened_behind: Option<(TabId, TabId)>,
    /// How the person just clicked in a page, until the tab for it is asked for.
    link_click: Option<(TabId, LinkClick, Instant)>,
    pending_sleep: HashMap<TabId, PendingSleep>,
    queries: HashMap<Tag, QueryTarget>,
    next_tag: Tag,
    clearing: Option<ClearJob>,
    exit_requested: bool,
    shut_down: bool,
}

pub(crate) fn is_new_tab(url: &str) -> bool {
    protocol::page_of(url) == Some(InternalPage::NewTab)
}

fn is_web(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

fn random_seed() -> u64 {
    let mut h = RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.finish()
}

fn theme_colors_for(config: &Config, private: bool, system_dark: bool) -> WindowThemeColors {
    let look = &config.appearance;
    let tint = private.then_some(look.private_tint);
    let (bg, text, dark) = look.resolved_theme(system_dark).window_colors_with_custom(tint, &look.custom_theme);
    WindowThemeColors { bg, text, dark, dark_pages: look.site_colors.dark(dark, system_dark) }
}

fn next_group_color(index: usize) -> TabGroupColor {
    const PALETTE: [TabGroupColor; 9] = [
        TabGroupColor::Blue,
        TabGroupColor::Purple,
        TabGroupColor::Teal,
        TabGroupColor::Green,
        TabGroupColor::Orange,
        TabGroupColor::Pink,
        TabGroupColor::Yellow,
        TabGroupColor::Red,
        TabGroupColor::Gray,
    ];
    PALETTE[index % PALETTE.len()]
}

fn sanitize_css_font(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | ',' | '\'' | '"'))
        .take(120)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Scripts that give a website the fonts of the person. None of them while nothing was chosen, but with
/// `changed` a page that is open goes back to its own fonts.
fn web_font_scripts(size: WebFontSize, fonts: &WebFonts, changed: bool) -> Vec<String> {
    let css = web_font_families(fonts);
    let mut scripts = Vec::new();
    if !css.is_empty() || changed {
        scripts.push(page_scripts::style("web-fonts", &css, changed));
    }
    if size != WebFontSize::Medium || fonts.min_size > 0 || changed {
        scripts.push(page_scripts::font_sizes(size.px(), fonts.min_size));
    }
    scripts
}

fn web_font_families(fonts: &WebFonts) -> String {
    let mut css = String::new();
    let standard = sanitize_css_font(&fonts.standard);
    let sans = sanitize_css_font(&fonts.sans);
    let serif = sanitize_css_font(&fonts.serif);
    let mono = sanitize_css_font(&fonts.mono);
    if !standard.is_empty() {
        css.push_str(&format!("body{{font-family:{standard},sans-serif;}}"));
    } else if !sans.is_empty() {
        css.push_str(&format!("body{{font-family:{sans},sans-serif;}}"));
    }
    if !serif.is_empty() {
        css.push_str(&format!("blockquote{{font-family:{serif},serif;}}"));
    }
    if !mono.is_empty() {
        css.push_str(&format!("pre,code,kbd,samp,tt{{font-family:{mono},monospace;}}"));
    }
    css
}

fn sidebar_side_for(mode: LayoutMode) -> SidebarSide {
    match mode {
        LayoutMode::SidebarLeft => SidebarSide::Left,
        LayoutMode::SidebarRight => SidebarSide::Right,
        LayoutMode::Standard | LayoutMode::Compact => SidebarSide::None,
    }
}

/// Longest address in the session file (bytes).
const SESSION_URL_LIMIT: usize = 32 * 1024;

/// A file of this computer that the engine doesn't show. Our page about it isn't about an error.
const FILE_NOT_SHOWN: &str = "ERR_FILE_NOT_SHOWN";

fn categorize_error_code(code: &str) -> &'static str {
    match code {
        "ERR_NAME_NOT_RESOLVED" => "dns",
        "ERR_INTERNET_DISCONNECTED" => "offline",
        "ERR_CONNECTION_TIMED_OUT" => "timeout",
        "ERR_UNSAFE_PORT" | "ERR_ADDRESS_INVALID" => "blocked",
        "ERR_UNKNOWN_URL_SCHEME" => "scheme",
        "ERR_UNSAFE_REDIRECT" => "redirect",
        "ERR_BLOCKED_BY_RESPONSE" => "refused",
        "ERR_PAGE_CRASHED" => "crashed",
        "ERR_OUT_OF_MEMORY" => "memory",
        "ERR_NO_SOUND_PLUGINS" => "no_sound",
        "ERR_HTTP_BLOCKED_BY_SYSTEM" => "http_blocked",
        FILE_NOT_SHOWN => "file",
        "ERR_IMAGE_DAMAGED" => "damaged",
        c if c.starts_with("ERR_CERT_") => "cert",
        c if c.starts_with("HTTP ERROR ") => "http",
        _ => "conn",
    }
}

/// Whether an address that failed over https may open without it: HTTPS-Only Mode asks then. Never
/// after a bad certificate: there the server does speak https, and who sits in between wants just this.
fn may_open_over_http(code: &str) -> bool {
    // The server that asks for a certificate of the person speaks https too.
    matches!(categorize_error_code(code), "conn" | "timeout") && code != "ERR_BAD_SSL_CLIENT_AUTH_CERT"
}

fn request_policy(p: &PrivacySettings) -> PrivacyRequestPolicy {
    PrivacyRequestPolicy {
        gpc: p.global_privacy_control,
        dnt: p.do_not_track,
        strict_referrer: p.strict_referrer,
        clipboard_permissions_guard: p.clipboard_permissions_guard,
        block_beacon_ping: p.block_beacon_ping,
    }
}

impl Browser {
    /// `beside`: a window of the same profile that is open already. `app`: the site it is for, when it
    /// is not one with tabs.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        target: &EventLoopWindowTarget<UserEvent>,
        proxy: EventLoopProxy<UserEvent>,
        paths: Paths,
        config: Config,
        session: Session,
        launch_urls: &[String],
        storage: StorageHandle,
        favicons: SharedFavicons,
        time_machine: Handle,
        beside: Option<&Self>,
        app: Option<WebApp>,
    ) -> Result<Self, ViewError> {
        let (machine, policy) = (Some(time_machine), StoragePolicy::Persistent);
        Self::build(
            target, proxy, paths, config, session, launch_urls, storage, favicons, machine, policy, None, beside, app,
        )
    }

    /// Launch an isolated Private Browsing window with its own ephemeral profile,
    /// zero persistent writes, and hardened privacy protections enabled by default.
    pub fn new_private(
        target: &EventLoopWindowTarget<UserEvent>,
        proxy: EventLoopProxy<UserEvent>,
        paths: Paths,
        base_config: &Config,
        launch_urls: &[String],
    ) -> Result<Self, ViewError> {
        let profile = PrivateProfile::create().map_err(|e| {
            tracing::error!("could not create private profile directory: {e}");
            ViewError::WebView(wry::Error::InitScriptError)
        })?;
        let mut config = base_config.clone();
        config.privacy = PrivacySettings::private_window_defaults();
        config.performance.restore_tabs = false;
        config.home_page = InternalPage::NewTab.display_url();
        config.new_tab.page = NewTabPage::Own;
        config.new_tab.has_wallpaper = false;
        // Nothing goes into the pages of this window that wasn't asked for in it.
        config.dark_sites.on = false;
        Self::build(
            target,
            proxy,
            paths,
            config,
            Session::default(),
            launch_urls,
            StorageHandle::disconnected(),
            favicons::shared_cache(),
            None,
            StoragePolicy::Ephemeral,
            Some(profile),
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        target: &EventLoopWindowTarget<UserEvent>,
        proxy: EventLoopProxy<UserEvent>,
        paths: Paths,
        config: Config,
        session: Session,
        launch_urls: &[String],
        storage: StorageHandle,
        favicons: SharedFavicons,
        time_machine: Option<Handle>,
        storage_policy: StoragePolicy,
        private_profile: Option<PrivateProfile>,
        beside: Option<&Self>,
        app: Option<WebApp>,
    ) -> Result<Self, ViewError> {
        let is_private = storage_policy.is_ephemeral();
        // One of the windows with tabs does it.
        let leads = app.is_none() && beside.is_none_or(|b| !b.is_normal());
        let restyled = leads && !is_private && config.appearance.icon != ShipIcon::Classic;
        let shortcuts_due = restyled.then(|| Instant::now() + SHORTCUTS_AFTER_START);
        let look = config.appearance.of_window(app.is_some(), is_private).into_owned();
        let adblock = Rc::new(AdBlocker::new(config.adblock.enabled, &config.privacy.paused_sites));
        let tier = config.adblock.tier;
        adblock.set_cache_path(paths.filters_dir().join(adblock::tier_snapshot_filename(tier)));
        adblock.set_override_rules_path(paths.filters_dir().join(adblock::tier_rules_filename(tier)));
        adblock.configure(&config.adblock, &config.privacy.paused_sites);
        if let Some(private) = &private_profile {
            adblock.leave_no_trace(private.dir().join("content-filters"));
        }
        let shared_privacy = Rc::new(RefCell::new(config.privacy.clone()));
        let downloads = Rc::new(RefCell::new(Downloads::new()));
        let download_folder = Rc::new(RefCell::new(config.downloads.folder.clone()));
        let ask_before_download = Rc::new(std::cell::Cell::new(config.downloads.ask_before_download));

        // Start expanded when the first visible tab will be the New Tab page.
        let show_welcome = !is_private && !config.onboarding_completed && app.is_none();
        let restoring = !is_private
            && !show_welcome
            && restores_tabs(&config, &session)
            && !session.tabs.is_empty();
        let first_url = if let Some(app) = &app {
            app.url.clone()
        } else if show_welcome {
            InternalPage::Welcome.display_url()
        } else if restoring {
            session.tabs.get(session.active_index).or(session.tabs.last()).map(|t| t.url.clone()).unwrap_or_default()
        } else if config.startup_behavior == StartupBehavior::Pages && !config.startup_pages.is_empty() {
            config.startup_pages[0].clone()
        } else {
            config.new_tab_url()
        };
        let layout = Layout {
            chrome_height: look.chrome_height_for(is_new_tab(&first_url)),
            sidebar_side: sidebar_side_for(look.layout),
            sidebar_width: look.sidebar_width_px(),
            drawer: 0,
            docked: 0,
            fullscreen: false,
            alone: false,
            expanded: is_new_tab(&first_url),
            covered: false,
        };
        let web_data_dir = private_profile
            .as_ref()
            .map_or_else(|| paths.web_data_dir.clone(), |p| p.web_data_dir());
        // Read only if it matters now. Settings asks again when it opens.
        let power_status = if config.performance.energy_saver.mode.follows_battery() || !config.onboarding_completed {
            platform::system_power()
        } else {
            PowerStatus::default()
        };
        let system_dark = config.appearance.follows_system() && platform::system_prefers_dark();
        let theme_colors = theme_colors_for(&config, is_private, system_dark);
        let title = profiles::window_title(&config.language, app.as_ref().map(|a| a.name.as_str()), is_private, None);
        // Placeholder WindowId updated immediately once Views::new creates the window;
        // download hooks read the final window id via an Rc<Cell<Option<WindowId>>>.
        let win_cell: Rc<std::cell::Cell<Option<WindowId>>> = Rc::new(std::cell::Cell::new(None));
        let gone: Rc<std::cell::Cell<bool>> = Rc::default();
        let hooks = {
            let (m_start, f_start, p_start, w_start) =
                (Rc::clone(&downloads), Rc::clone(&download_folder), proxy.clone(), Rc::clone(&win_cell));
            let (m_start_at, p_start_at, w_start_at) =
                (Rc::clone(&downloads), proxy.clone(), Rc::clone(&win_cell));
            let (m_progress, p_progress, w_progress) = (Rc::clone(&downloads), proxy.clone(), Rc::clone(&win_cell));
            let (m_finish, p_finish, w_finish) = (Rc::clone(&downloads), proxy.clone(), Rc::clone(&win_cell));
            let (s_finish, gone) = (storage.clone(), Rc::clone(&gone));
            let (m_failed, m_url) = (Rc::clone(&downloads), Rc::clone(&downloads));
            let (m_unsure, p_unsure, w_unsure) = (Rc::clone(&downloads), proxy.clone(), Rc::clone(&win_cell));
            let ask_flag = Rc::clone(&ask_before_download);
            let f_folder = Rc::clone(&download_folder);
            DownloadHooks {
                start: Rc::new(move |url, suggested| {
                    let dir = downloads::download_dir(&f_start.borrow());
                    if let Err(e) = downloads::prepare_folder(&dir) {
                        tracing::warn!("no files can be saved in the downloads folder: {e}");
                        if let Some(window) = w_start.get() {
                            let request = PendingDownload {
                                url: url.to_string(),
                                suggested_name: suggested.to_string(),
                                ..Default::default()
                            };
                            let _ = p_start
                                .send_event(UserEvent::Download { window, notice: DownloadNotice::NoFolder { request } });
                        }
                        return None;
                    }
                    let (id, path) = m_start.borrow_mut().start(url, &dir, suggested, downloads::is_spoken_for);
                    if let Some(window) = w_start.get() {
                        let _ = p_start.send_event(UserEvent::Download { window, notice: DownloadNotice::Started(id) });
                    }
                    Some((id, path))
                }),
                start_at: Rc::new(move |url, dest| {
                    let (id, path) = m_start_at.borrow_mut().start_at(url, dest, None, false);
                    if let Some(window) = w_start_at.get() {
                        let _ =
                            p_start_at.send_event(UserEvent::Download { window, notice: DownloadNotice::Started(id) });
                    }
                    (id, path)
                }),
                progress: Rc::new(move |id, received, total| {
                    let wanted = m_progress.borrow_mut().progress(id, received, total);
                    if let Some(window) = w_progress.get() {
                        let _ = p_progress
                            .send_event(UserEvent::Download { window, notice: DownloadNotice::Progress(id) });
                    }
                    wanted
                }),
                finish: Rc::new(move |id, success, path| {
                    m_finish.borrow_mut().finish(id, success, path);
                    let Some(window) = w_finish.get() else { return };
                    if !gone.get() {
                        let _ =
                            p_finish.send_event(UserEvent::Download { window, notice: DownloadNotice::Finished(id) });
                    } else if let Some(job) = pages::end_of_download(&m_finish.borrow(), id) {
                        // Its window closed: the stored list hears of it here, and so do the other windows.
                        s_finish.send(job);
                        let news = News::Downloads { cleared: false };
                        let _ = p_finish.send_event(UserEvent::News { from: window, news });
                    }
                }),
                failed: Rc::new(move |id, error| m_failed.borrow_mut().set_error(id, Some(error))),
                unsure: Rc::new(move |id| {
                    m_unsure.borrow_mut().ask(id);
                    if let Some(window) = w_unsure.get() {
                        let _ = p_unsure.send_event(UserEvent::Download { window, notice: DownloadNotice::Unsure(id) });
                    }
                }),
                by_url: Rc::new(move |url| m_url.borrow().running_for_url(url)),
                ask_before_download: Rc::new(move || ask_flag.get()),
                folder: Rc::new(move || downloads::download_dir(&f_folder.borrow())),
            }
        };

        // The engine runs already, with what it was started with.
        let (switches, windows) = match beside {
            Some(b) => (b.engine_switches, Rc::clone(&b.windows)),
            None => {
                let runs = platform::EXTENSIONS && !is_private;
                let all = if runs { Extensions::load(&paths) } else { Extensions::default() };
                let switches = EngineSwitches { extensions: all.need_engine(), ..config.engine_switches() };
                if runs {
                    keys::use_extensions(all.commands());
                }
                (switches, windows::Open::with(extensions::Shared::new(all)))
            }
        };
        // A restart for an update shows the window as it was.
        // A window that comes back goes to its own place, a new one to that of the window it comes from, or of
        // the last one that closed. The window of an installed site has nothing to do with it.
        let place = if app.is_some() {
            None
        } else {
            session
                .place
                .and_then(WindowPlace::usable)
                .or_else(|| beside.filter(|b| b.is_normal()).and_then(|b| platform::window_place(&b.views.window)))
                .or_else(|| WindowPlace::read(&paths.window_file()))
        };
        let maximized = if session.restart { session.maximized } else { place.is_some_and(|p| p.maximized) };
        let mut views = Views::new(
            target,
            proxy.clone(),
            &paths,
            web_data_dir,
            layout,
            switches,
            is_private,
            maximized,
            place,
            theme_colors,
            config.appearance.icon,
            &title,
            &config.language,
            favicons,
            storage.clone(),
            time_machine.clone(),
            hooks.clone(),
            {
                let blocker = Rc::clone(&adblock);
                Rc::new(move || blocker.native_filter())
            },
            beside.map(|b| &b.views),
        )?;
        views.change_dark_sites(&config.dark_sites);
        let number = windows.borrow_mut().add();
        win_cell.set(Some(views.window_id()));
        {
            let (proxy, window) = (proxy.clone(), views.window_id());
            adblock.on_loaded(move || {
                let _ = proxy.send_event(UserEvent::AdblockLoaded { window });
            });
        }
        views.set_privacy_policy(request_policy(&config.privacy));
        views.set_remember_forms(config.autofill.remember_forms);

        let now = Instant::now();
        // Lazy userscripts: 0 allocation if userscripts.json doesn't exist; disabled in private windows.
        let userscripts = if is_private {
            UserScriptStore::default()
        } else {
            UserScriptStore::load_lazy(&paths.userscripts_file())
        };
        if !is_private && config.new_tab.show_notes {
            windows.borrow_mut().read_notes(&paths.notes_file());
        }
        let maximized = maximized || views.is_maximized();

        let house = Rc::new(House {
            window: views.window_id(),
            blocker: Rc::clone(&adblock),
            privacy: Rc::clone(&shared_privacy),
            downloads: hooks.clone(),
        });
        let mut browser = Self {
            views,
            house,
            tabs: TabManager::of_window(),
            engine_switches: switches,
            config,
            paths,
            proxy,
            storage,
            storage_policy,
            gone,
            private_profile,
            adblock,
            shared_privacy,
            session_seed: random_seed(),
            video_mark: random_seed(),
            temp_http_allowed: HashSet::new(),
            https_upgraded: HashMap::new(),
            https_warnings: HashMap::new(),
            tab_errors: HashMap::new(),
            not_shown: Vec::new(),
            login_addresses: HashMap::new(),
            replaced_loads: HashSet::new(),
            engine_errors: HashSet::new(),
            blank_views: HashSet::new(),
            old_protections: HashSet::new(),
            history_moves: HashMap::new(),
            downloads,
            download_folder,
            ask_before_download,
            active_downloads: HashMap::new(),
            offered: HashMap::new(),
            taken_over: Vec::new(),
            download_requests: HashMap::new(),
            recent_download_tabs: HashMap::new(),
            pending_aborts: HashMap::new(),
            stored_downloads: Vec::new(),
            zoom_levels: HashMap::new(),
            favicon_keys: HashMap::new(),
            blocked_urls: HashMap::new(),
            blocked_network_by_tab: HashMap::new(),
            blocked_cosmetic_by_tab: HashMap::new(),
            bookmarks: Vec::new(),
            bookmark_folders: Vec::new(),
            bookmark_urls: HashSet::new(),
            latest_import_batch: None,
            userscripts,
            notes_edit: 0,
            wallpaper_version: 1,
            wallpaper_task: 0,
            detected_browsers: Vec::new(),
            power_status,
            power_watch: None,
            theme_watch: None,
            drawer: Drawer::default(),
            cards: pictures::Cards::default(),
            measured: memory::Measured::default(),
            next_power_check: now + POWER_CHECK_INTERVAL,
            system_dark,
            vault: None,
            vault_used: Instant::now(),
            keyring_request: KeyringRequest::default(),
            login_to_save: None,
            tab_has_saved_passwords: HashSet::new(),
            stats: StatsRecorder::new(is_private),
            last_stats_flush: now,
            last_stats_range: StatsRange::Days7,
            last_energy_tick: now,
            download_peak_speed: HashMap::new(),
            split_bar_hover: false,
            split_bar_drag: false,
            pending_clipboard_clear: None,
            workspace: None,
            profile: None,
            app,
            full_screen: FullScreen::default(),
            maximized,
            kept_place: Cell::new(None),
            chrome_ready: false,
            chrome_dirty: true,
            downloads_dirty: false,
            session_dirty: false,
            titles: titles::TitleSaver::default(),
            import: import_preview::Waiting::default(),
            machine: Machine::new(time_machine),
            extensions: ExtensionPanels::default(),
            windows,
            number,
            leads,
            shortcuts_due,
            last_session_save: now,
            next_memory_check: now + memory::CHECK_INTERVAL,
            updates: Updates::default(),
            restarting: false,
            restart_helper: None,
            lists: lists::Lists::default(),
            unhidden: HashSet::new(),
            settling: HashMap::new(),
            boxes: HashMap::new(),
            refused_windows: HashMap::new(),
            prompts: Prompts::default(),
            overlay: OverlayState::default(),
            find: FindState::default(),
            leaving: Leaving::default(),
            opened_behind: None,
            link_click: None,
            pending_sleep: HashMap::new(),
            queries: HashMap::new(),
            // Every window gets all the answers, and knows its own.
            next_tag: (Tag::from(number) << 32) + 1,
            clearing: None,
            exit_requested: false,
            shut_down: false,
        };
        browser.refresh_profile();
        browser.sync_titlebar_metrics();
        browser.sync_power_watch();
        browser.sync_theme_watch();
        browser.watch_first_use();
        browser.show_wallpaper();
        browser.open_first_tabs(session, launch_urls);
        browser.start_updates();
        browser.start_lists();
        browser.plan_extension_check();
        if !is_private {
            browser.query(QueryTarget::Startup, Query::ZoomLevels);
            browser.query(QueryTarget::BookmarkCache, Query::Bookmarks { text: String::new() });
            browser.query(QueryTarget::BookmarkCache, Query::BookmarkFolders);
            browser.query(QueryTarget::BookmarkCache, Query::LatestImportBatch);
            let origins: Vec<String> = {
                let mut set: HashSet<String> =
                    browser.tabs.tabs().iter().filter_map(|t| favicons::origin_of(&t.url)).collect();
                for link in &browser.config.quick_links {
                    if favicons::default_quicklink_icon(&link.url).is_none() {
                        favicons::collect_lookup_origins(&link.url, &mut set);
                    }
                }
                set.into_iter().collect()
            };
            if !origins.is_empty() {
                browser.query(QueryTarget::Startup, Query::FaviconKeys { origins });
            }
        }
        Ok(browser)
    }

    pub fn window_id(&self) -> WindowId {
        self.views.window_id()
    }

    pub fn is_private(&self) -> bool {
        self.storage_policy.is_ephemeral()
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub(super) fn resolved_theme(&self) -> Theme {
        self.config.appearance.resolved_theme(self.system_dark)
    }

    pub(super) fn energy_saver_active(&self) -> bool {
        energy::is_active(self.config.performance.energy_saver.mode, self.power_status)
    }

    pub(super) fn appearance_payload(&self) -> serde_json::Value {
        let mut val = serde_json::to_value(&*self.look()).unwrap_or_else(|_| serde_json::json!({}));
        if let Some(obj) = val.as_object_mut() {
            obj.insert("resolvedTheme".to_string(), serde_json::json!(self.resolved_theme()));
            obj.insert("systemDark".to_string(), serde_json::json!(self.system_dark));
            obj.insert("energySaverActive".to_string(), serde_json::json!(self.energy_saver_active()));
        }
        val
    }

    /// Read the battery and the charger again, and turn the Energy Saver on or off if they say so.
    pub(super) fn refresh_power_status(&mut self) {
        self.record_energy_elapsed(Instant::now());
        self.next_power_check = Instant::now() + POWER_CHECK_INTERVAL;
        let was_active = self.energy_saver_active();
        let next = platform::system_power();
        if next == self.power_status {
            return;
        }
        self.power_status = next;
        self.chrome_dirty = true;
        if self.energy_saver_active() != was_active {
            tracing::info!("energy saver {}: {next:?}", if was_active { "off" } else { "on" });
            self.broadcast_appearance_to_internal_pages();
            if self.overlay.panel.is_some() {
                self.overlay.refresh_pending = true;
            }
        }
        for tab in self.tabs_showing(InternalPage::Settings) {
            self.push_power_status(tab, Capability::Settings);
        }
    }

    /// Listen to the battery and the charger only while the Energy Saver depends on them.
    /// Listen to the system only while the colours follow it.
    fn sync_theme_watch(&mut self) {
        if !self.config.appearance.follows_system() {
            self.theme_watch = None;
        } else if self.theme_watch.is_none() {
            let (window, proxy) = (self.window_id(), self.proxy.clone());
            self.theme_watch = Some(platform::ThemeWatch::start(Rc::new(move || {
                let _ = proxy.send_event(UserEvent::WindowSignal { window, signal: WindowEventSignal::SystemThemeChanged });
            })));
        }
    }

    fn on_system_theme(&mut self) {
        let dark = platform::system_prefers_dark();
        if dark == self.system_dark || !self.config.appearance.follows_system() {
            return;
        }
        self.system_dark = dark;
        self.retheme();
    }

    pub(super) fn theme_colors(&self) -> WindowThemeColors {
        theme_colors_for(&self.config, self.is_private(), self.system_dark)
    }

    /// Everything takes the colours of the settings: the window, our pages and what sites are told.
    fn retheme(&mut self) {
        self.views.set_window_theme(self.theme_colors());
        self.views.set_icon(self.config.appearance.icon);
        self.broadcast_appearance_to_internal_pages();
        if self.overlay.panel.is_some() {
            self.overlay.refresh_pending = true;
        }
        self.sync_link_previews(false);
        self.chrome_dirty = true;
    }

    fn sync_power_watch(&mut self) {
        if !self.config.performance.energy_saver.mode.follows_battery() {
            self.power_watch = None;
        } else if self.power_watch.is_none() {
            let (proxy, window) = (self.proxy.clone(), self.views.window_id());
            self.power_watch = Some(platform::PowerWatch::start(
                &self.views.window,
                Rc::new(move || {
                    let _ = proxy.send_event(UserEvent::WindowSignal { window, signal: WindowEventSignal::PowerChanged });
                }),
            ));
        }
    }

    /// The colours of the address of a link in a corner of the page.
    fn link_look(&self) -> link_preview::Look {
        link_preview::Look::of(self.theme_colors())
    }

    /// It follows the settings in the pages that are open too.
    fn sync_link_previews(&self, switched: bool) {
        let look = self.link_look();
        for (id, kind) in self.views.awake() {
            let script = match (switched, self.config.tabs.link_preview) {
                (true, true) => link_preview::script(look, kind == ViewKind::Internal),
                (true, false) => link_preview::END.to_string(),
                (false, true) => link_preview::repaint(look),
                (false, false) => return,
            };
            self.views.eval_tab(id, &script);
        }
    }

    fn broadcast_appearance_to_internal_pages(&self) {
        for page in [
            InternalPage::Settings,
            InternalPage::History,
            InternalPage::Bookmarks,
            InternalPage::Downloads,
            InternalPage::About,
            InternalPage::HttpsWarning,
            InternalPage::Welcome,
            InternalPage::Passwords,
            InternalPage::Error,
            InternalPage::Stats,
            InternalPage::TimeMachine,
        ] {
            for tab_id in self.tabs_showing(page) {
                if let Some(cap) = page_cap(page) {
                    self.send_page_state(tab_id, cap);
                }
            }
        }
    }

    fn effective_sleep_policy(&self) -> memory::SleepPolicy {
        let prefs = &self.config.performance;
        let on = prefs.memory_saver;
        let chosen = prefs.sleep_after.duration().filter(|_| on).map(|d| d.as_secs() / 60);
        let minutes = energy::effective_sleep_minutes(chosen, self.energy_saver_active());
        memory::SleepPolicy {
            after: minutes.map(|m| Duration::from_secs(m * 60)),
            keep_pinned_awake: prefs.keep_pinned_awake,
            sooner_when_low: on && prefs.sleep_when_low,
            awake_limit: if on { prefs.awake_limit } else { 0 },
        }
    }

    /// Take ownership of the ephemeral private profile directory so the caller
    /// can drop `Browser` (releasing WebView/WebContext handles) before wiping disk.
    pub fn take_private_profile(&mut self) -> Option<PrivateProfile> {
        self.private_profile.take()
    }

    /// Open what the window starts with: the pages it was launched for, else the
    /// tab that was active in the restored session, else the home page.
    fn open_first_tabs(&mut self, session: Session, launch_urls: &[String]) {
        if let Some(app) = &self.app {
            let start = app.url.clone();
            self.open_tab(&start, Placement::End);
            return;
        }
        let restored = self.restore_session(session);
        if !launch_urls.is_empty() {
            self.open_links(launch_urls);
        } else if let Some(id) = restored {
            self.activate_tab(id);
        } else {
            self.open_tab(&self.config.new_tab_url(), Placement::End);
        }
    }

    fn ask_default_browser(&self, tab: TabId, cap: Capability, unchanged: bool) {
        let (proxy, window) = (self.proxy.clone(), self.views.window_id());
        platform::default_browser(move |standing| {
            let _ = proxy.send_event(UserEvent::DefaultBrowser { window, tab, cap, standing, unchanged });
        });
    }

    /// Reads what all processes of the browser take, on a thread that ends with the answer.
    fn measure_memory(&self, tab: TabId) {
        let (proxy, window) = (self.proxy.clone(), self.views.window_id());
        let engine = platform::engine_process(self.views.chrome());
        std::thread::spawn(move || {
            let now = consumption::sum(&platform::processes(engine));
            let _ = proxy.send_event(UserEvent::MemoryNow { window, tab, now });
        });
    }

    /// Open pages requested by another program, each in its own tab. Of a long list only the last ones
    /// load, and the others wait for a click. A window with nothing but an empty New Tab page takes the first
    /// one there: macOS tells the link that it was started for only after that window is open.
    pub fn open_links(&mut self, urls: &[String]) {
        let mut urls = urls;
        if let Some((first, rest)) = urls.split_first()
            && let Some(empty) = only_empty_tab(&self.tabs)
        {
            self.load_in_tab(Some(empty), first);
            urls = rest;
        }
        let (asleep, awake) = urls.split_at(urls.len().saturating_sub(LINKS_AT_ONCE));
        for url in asleep {
            self.tabs.open(url, "", Placement::End, false, true, Instant::now());
        }
        for url in awake {
            self.open_tab(url, Placement::End);
        }
    }

    /// Bring the window to the front (`activation` comes from the program that asked for it).
    pub fn raise(&self, activation: Option<&str>) {
        platform::raise_window(&self.views.window, activation);
    }

    /// The window has just opened, and must not hide the one it came from.
    pub fn show_beside(&self, other: &Self) {
        let place = |of: &Self| of.views.window.outer_position().ok();
        if platform::OPENS_IN_ONE_PLACE
            && let Some(at) = place(self).filter(|at| Some(*at) == place(other))
        {
            let step = (28.0 * self.views.window.scale_factor()).round() as i32;
            self.views.window.set_outer_position(tao::dpi::PhysicalPosition::new(at.x + step, at.y + step));
        }
    }

    pub fn is_on_this_desktop(&self) -> bool {
        platform::is_on_this_desktop(&self.views.window)
    }

    /// Restore saved tabs as *sleeping* (no web view, almost no memory) and return
    /// the one to load. It is `gunwale://welcome` on first launch.
    fn restore_session(&mut self, mut session: Session) -> Option<TabId> {
        let now = Instant::now();
        if !self.is_private() && !self.config.onboarding_completed {
            let welcome = InternalPage::Welcome.display_url();
            return Some(self.tabs.open(&welcome, "", Placement::End, false, true, now));
        }
        if !self.is_private() {
            if restores_tabs(&self.config, &session) && !session.tabs.is_empty() {
                // An update asked for these tabs once: write the file again without that request.
                self.session_dirty |= session.restart;
                self.open_windows(std::mem::take(&mut session.windows));
                self.workspace = session.workspace.take();
                let active = reopen_tabs(&mut self.tabs, &session, now);
                translate_titles(&mut self.tabs, &self.config.language);
                return active;
            }
            match self.config.startup_behavior {
                StartupBehavior::Pages if !self.config.startup_pages.is_empty() => {
                    let pages = self.config.startup_pages.clone();
                    let mut first = None;
                    for p in pages {
                        let id = self.tabs.open(&p, "", Placement::End, false, true, now);
                        if first.is_none() {
                            first = Some(id);
                        }
                    }
                    return first;
                }
                _ => {}
            }
        }
        None
    }

    fn layout(&self) -> Layout {
        let expanded = self.tabs.active().is_some_and(|t| is_new_tab(&t.url));
        let look = self.look();
        Layout {
            chrome_height: look.chrome_height_for(expanded),
            sidebar_side: sidebar_side_for(look.layout),
            sidebar_width: look.sidebar_width_px(),
            drawer: self.drawer_px(Instant::now()),
            fullscreen: self.full_screen.is_on(),
            alone: self.full_screen.page().is_some(),
            expanded,
            covered: self.leaving.new_tab,
            docked: if self.views.docked().is_some() { extensions::SIDE_WIDTH } else { 0 },
        }
    }

    /// How much the narrow sidebar is open now, in physical pixels.
    fn drawer_px(&self, now: Instant) -> u32 {
        let whole = f64::from(self.look().sidebar_peek_px()) * platform::scale_of(&self.views.window);
        (whole * self.drawer.at(now)).round() as u32
    }

    /// The pointer rests on the narrow sidebar, or left it.
    fn open_drawer(&mut self, open: bool) {
        let now = Instant::now();
        let saves_energy = self.energy_saver_active();
        let Some(lasts) = self.drawer.set(open, self.config.appearance.motion, saves_energy, now) else { return };
        if !lasts.is_zero() && self.look().sidebar_peek_px() > 0 {
            let (proxy, window) = (self.proxy.clone(), self.views.window_id());
            // A little longer, so that the last picture shows the end of the way.
            platform::each_frame(&self.views.window, lasts + Duration::from_millis(30), move || {
                proxy.send_event(UserEvent::DrawerMoves { window }).is_ok()
            });
        }
        self.views.slide_drawer(self.layout());
    }

    pub fn sync_titlebar_metrics(&self) {
        self.views.set_titlebar_metrics(self.titlebar_metrics());
    }

    fn titlebar_metrics(&self) -> TitlebarMetrics {
        let drag_height = self.look().drag_height();
        let right_reserved = if platform::CUSTOM_WINDOW_CONTROLS { 138 } else { 44 };
        let left_reserved = platform::MACOS_TRAFFIC_LIGHTS_PAD + 200;
        TitlebarMetrics {
            drag_height,
            left_reserved,
            right_reserved,
            fullscreen: self.full_screen.is_on(),
            maximized: self.maximized,
        }
    }

    pub fn on_window_focused(&mut self) {
        keys::extensions_here(self.may_extend());
        // A view that is not drawn takes no focus.
        self.views.rest_while_minimized();
        self.refresh_profile();
        // This arrives late. Another window that is active by now would lose the keyboard here and
        // ask for it back in the same way, and the two would never stop.
        if !platform::is_active(&self.views.window) {
            return;
        }
        if self.views.overlay_visible()
            && self
                .overlay
                .panel
                .is_some_and(|p| !matches!(p, overlay::PanelKind::Suggestions | overlay::PanelKind::HoverCard))
        {
            self.views.focus_overlay();
        } else if self.views.panel().is_some() {
            self.views.focus_panel();
        } else if !platform::refocus(&self.views.window) {
            self.focus_active();
        }
    }

    /// The person closes the window. With several tabs it may ask first, and then it stays open.
    pub fn asks_before_closing(&mut self) -> bool {
        let asked_for = self.overlay.open_for(overlay::PanelKind::CloseQuestion);
        if !self.config.tabs.asks_before_closing(self.tabs.len(), asked_for) {
            return false;
        }
        if asked_for.is_none() {
            self.raise(None);
            self.show_close_question();
        }
        // Without its panel nobody could answer.
        self.overlay.panel == Some(overlay::PanelKind::CloseQuestion)
    }

    pub fn exit_requested(&self) -> bool {
        self.exit_requested
    }

    /// The person changes the size of the window: what is open under a button goes along.
    pub fn resized(&mut self) {
        let extension = self.views.panel().is_some() && !self.layout().fullscreen;
        if !extension {
            self.close_extension();
        }
        let moves = self.overlay_goes_along();
        self.views.relayout(self.layout(), &self.leaving.tabs);
        self.sync_titlebar_metrics();
        if !moves {
            self.reposition_overlay();
        }
        if extension {
            self.place_extension();
        }
    }

    pub fn relayout(&mut self) {
        self.close_extension();
        let layout = self.layout();
        self.views.relayout(layout, &self.leaving.tabs);
        self.sync_titlebar_metrics();
        self.reposition_overlay();
    }

    /// The monitor's scale and the engine's change one after the other, in no fixed order.
    pub fn scale_changed(&mut self) {
        self.views.read_scale();
        self.relayout();
    }

    fn query(&mut self, target: QueryTarget, query: Query) {
        let tag = self.next_tag;
        self.next_tag += 1;
        self.queries.insert(tag, target);
        self.storage.send(Job::Query { tag, query });
    }

    fn new_tag(&mut self, target: QueryTarget) -> Tag {
        let tag = self.next_tag;
        self.next_tag += 1;
        self.queries.insert(tag, target);
        tag
    }

    // ------------------------------------------------------------------
    // Tab lifecycle
    // ------------------------------------------------------------------

    /// Apply privacy URL transforms (tracking-parameter stripping + HTTPS-Only upgrade).
    /// Returns `(final_url, upgraded_from_http_original, stripped_param_count)`.
    fn preprocess_navigation_url(&self, raw_url: &str) -> (String, Option<String>, u64) {
        if !is_web(raw_url) {
            return (raw_url.to_string(), None, 0);
        }
        let (stripped, stripped_count) = if self.config.privacy.strip_tracking_params {
            let before = count_query_params(raw_url);
            let out = privacy::strip_tracking_params(raw_url);
            let after = count_query_params(&out);
            (out, before.saturating_sub(after))
        } else {
            (raw_url.to_string(), 0)
        };
        if let Some(upgraded) = privacy::https_upgrade_target(
            &stripped,
            self.config.privacy.https_only,
            &self.temp_http_allowed,
            &self.config.privacy.site_exceptions,
        ) {
            return (upgraded, Some(stripped), stripped_count);
        }
        (stripped, None, stripped_count)
    }

    fn open_tab(&mut self, display_url: &str, placement: Placement) -> TabId {
        if let Some(page) = self.open_outside(display_url) {
            return page;
        }
        let id = self.add_tab(display_url, placement);
        self.activate_tab(id);
        id
    }

    /// An empty tab, with the page that the person chose for it.
    fn open_new_tab(&mut self, placement: Placement) -> TabId {
        let url = self.extension_new_tab().unwrap_or_else(|| self.config.new_tab_url());
        let id = self.open_tab(&url, placement);
        if !is_new_tab(&url) {
            // A site is there to begin with: the next letters are still for the address bar. It
            // learns of the new tab first, because that takes the keyboard away from it.
            self.flush();
            self.focus_address_bar();
        }
        id
    }

    /// Where a new tab goes when it doesn't come from a place of its own in the strip.
    fn new_tab_place(&self) -> Placement {
        match (self.config.tabs.placement, self.tabs.active_id()) {
            (NewTabPlacement::Next, Some(active)) => Placement::After(active),
            _ => Placement::End,
        }
    }

    /// Load a page in a tab behind the one on screen. The links that one page opens in a row keep
    /// their order.
    fn open_behind(&mut self, opener: Option<TabId>, display_url: &str, placement: Placement) {
        if self.open_outside(display_url).is_some() {
            return;
        }
        let last = self.opened_behind.filter(|&(from, id)| Some(from) == opener && self.tabs.get(id).is_some());
        let placement = match (placement, last) {
            (Placement::After(tab), Some((from, id))) if tab == from => Placement::After(id),
            _ => placement,
        };
        let id = self.add_tab(display_url, placement);
        self.opened_behind = opener.map(|from| (from, id));
        let Some(tab) = self.tabs.get_mut(id).filter(|t| !is_new_tab(&t.url)) else {
            self.mark_changed();
            return;
        };
        let url = tab.url.clone();
        tab.state = TabState::Background;
        self.tabs.set_loading(id, true);
        self.mark_changed();
        // Making a view takes a moment: the tab strip answers first.
        self.flush();
        if !self.create_view(id, &url, false)
            && let Some(tab) = self.tabs.get_mut(id)
        {
            tab.state = TabState::Sleeping;
            tab.loading = false;
            self.mark_changed();
        }
    }

    /// Open a link in a tab of its own. `click`: how the person asked for it, or `None` when the
    /// site chose the tab.
    fn open_link(&mut self, opener: Option<TabId>, url: &str, placement: Placement, click: Option<LinkClick>) {
        if self.config.tabs.opens_behind(click) {
            self.open_behind(opener, url, placement);
        } else {
            self.open_tab(url, placement);
        }
    }

    /// Put a tab in the strip, without its page.
    fn add_tab(&mut self, display_url: &str, placement: Placement) -> TabId {
        let (final_url, upgraded_from, stripped_params) = self.preprocess_navigation_url(display_url);
        if stripped_params > 0 {
            self.stats.record_params_stripped(stripped_params);
        }
        let shown = navigation::without_credentials(&final_url).into_owned();
        let id = self.tabs.open(&shown, "", placement, false, true, Instant::now());
        self.keep_login_address(id, &shown, &final_url);
        self.stats.record_tab_opened(self.tabs.len());
        if let Some(orig) = upgraded_from {
            self.stats.record_https_upgrade();
            self.https_upgraded.insert(id, (orig, final_url));
        }
        self.refresh_favicon(id);
        id
    }

    /// `full` is the address typed for the tab and `shown` the same one without its user name and
    /// password. Only the memory of this process keeps the full one, while the tab is on that site.
    fn keep_login_address(&mut self, id: TabId, shown: &str, full: &str) {
        if shown != full {
            self.login_addresses.insert(id, full.to_string());
        } else if self
            .login_addresses
            .get(&id)
            .is_some_and(|kept| favicons::origin_of(kept) != favicons::origin_of(shown))
        {
            self.login_addresses.remove(&id);
            maybe_shrink_map(&mut self.login_addresses);
        }
    }

    /// The address the engine loads for the one that the tab shows.
    fn address_to_load(&self, id: TabId, shown: &str) -> String {
        self.login_addresses
            .get(&id)
            .filter(|full| navigation::without_credentials(full) == shown)
            .map_or_else(|| shown.to_string(), String::clone)
    }

    fn activate_tab(&mut self, id: TabId) {
        if let Some(activation) = self.tabs.activate(id, Instant::now()) {
            self.apply_activation(activation);
        }
    }

    /// Native hooks for a website tab: engine signals become events.
    fn tab_hooks(&self, owner: &Owner) -> TabHooks {
        let proxy = self.proxy.clone();
        let home = || Rc::clone(owner);
        let (teller, blocker, filter, let_go, rules, privacy) = (home(), home(), home(), home(), home(), home());
        TabHooks {
            loads: LoadSeq::default(),
            signal: Rc::new(move |signal| {
                let _ = proxy.send_event(UserEvent::Tab { window: teller.window(), tab: teller.tab(), signal });
            }),
            block: Rc::new(move |url, page, kind| blocker.house().blocker.check_now(url, page, kind)),
            when_rules_ready: Rc::new(move |answer| rules.house().blocker.when_loaded(answer)),
            filter_active: Rc::new(move |page| !filter.house().blocker.is_inactive_on(page)),
            opens_windows: Rc::new(move |page| let_go.house().blocker.is_let_go(page)),
            privacy_policy: Rc::new(move || request_policy(&privacy.house().privacy.borrow())),
            text: self.views.text(),
            security_warnings: self.engine_switches.smart_screen,
        }
    }

    /// Create the engine view for a tab (never for the New Tab page).
    pub(super) fn create_view(&mut self, id: TabId, url: &str, visible: bool) -> bool {
        if is_new_tab(url) {
            return false;
        }
        let kind = ViewKind::for_url(url);
        let extension_page = self.extension_page(url);
        if !navigation::can_open(url) && extension_page.is_none() {
            self.show_navigation_error(id, url.to_string(), "ERR_UNKNOWN_URL_SCHEME".to_string());
            return true;
        }
        // An error belongs to the view that shows it.
        if protocol::page_of(url) != Some(InternalPage::Error) {
            self.tab_errors.remove(&id);
        }
        if kind == ViewKind::Web && !self.adblock.is_inactive_on(url) {
            // Ready by the time the page asks for its first files.
            self.adblock.load();
        }
        let owner = Home::new(id, Rc::clone(&self.house));
        let hooks = self.tab_hooks(&owner);
        let layout = self.layout();
        let host = navigation::host_of(url);
        let privacy_opts = TabPrivacyOptions {
            block_third_party_cookies: self.config.privacy.block_third_party_cookies,
            block_webgl: self.config.privacy.is_webgl_blocked(host.as_deref()),
            webrtc_ip_protection: self.config.privacy.webrtc_ip_protection,
            site_databases: self.config.site_databases,
            tells_lack: kind == ViewKind::Web && self.lack_of_codecs().is_some(),
        };
        let (page_script, video_script) = if kind == ViewKind::Web {
            (
                privacy::build_protection_script(&self.config.privacy, host.as_deref(), self.session_seed),
                video_ads::script(self.video_mark, &self.config.adblock, &self.config.privacy.paused_sites),
            )
        } else {
            (extension_page.unwrap_or_default(), String::new())
        };
        let inject_login_detector =
            !self.is_private() && (self.config.autofill.passwords_enabled || self.config.autofill.offer_save_passwords);
        if let Err(e) = self.views.create_tab_view(
            owner,
            &self.address_to_load(id, url),
            visible,
            layout,
            hooks,
            privacy_opts,
            &page_script,
            &video_script,
            inject_login_detector,
        ) {
            tracing::error!("could not load tab {id}: {e}");
            return false;
        }
        self.old_protections.remove(&id);
        // The view that held them is gone.
        self.page_questions_end(id, url);
        if kind == ViewKind::Web {
            self.blank_views.insert(id);
            self.website_opens();
        }
        self.tabs.set_loading(id, true);
        if let Some(t) = self.tabs.get_mut(id) {
            t.load_pending = true;
        }
        self.apply_site_zoom(id, url, true);
        if self.tabs.get(id).is_some_and(|t| t.muted) {
            self.views.set_muted(id, true);
        }
        true
    }

    /// Make the web views follow an activation decided by the tab model.
    fn apply_activation(&mut self, act: Activation) {
        if self.find.tab.is_some_and(|t| t != act.current) {
            self.close_find();
        }
        self.leave_page_full_screen(Some(act.current));
        self.hide_overlay();
        self.opened_behind = None;
        // A Split View that this tab is no half of leaves the screen, and waits for one of its tabs.
        let halves = self.views.set_split(self.tabs.split_view()).map(|sv| [sv.primary, sv.secondary]);
        let mut previous: Vec<TabId> = halves.into_iter().flatten().collect();
        previous.extend(act.previous.filter(|prev| !previous.contains(prev)));
        previous.retain(|&t| t != act.current && !self.tabs.is_in_split(t) && self.views.has_view(t));
        if self.shows_card_pictures() {
            // While it is still drawn.
            previous.iter().for_each(|&t| self.take_card_picture(t));
        }
        let url = self.tabs.get(act.current).map(|t| t.url.clone()).unwrap_or_default();
        let new_tab = is_new_tab(&url);
        if !new_tab && !self.views.has_view(act.current) {
            if !previous.is_empty() {
                // Making a view takes a moment: the tab strip answers first.
                self.flush();
            }
            // Not over what is on screen before there is something to see.
            self.create_view(act.current, &url, previous.is_empty() && !self.views.shows_new_tab());
        }
        self.show_over(previous, act.current, new_tab);
        self.sync_split_views();
        if new_tab {
            self.focus_address_bar();
        }
        self.notice_page(act.current);
        self.mark_changed();
    }

    /// Show the active tab. It shows before the `previous` pages go, or the window behind them would
    /// flash.
    fn show_over(&mut self, previous: impl IntoIterator<Item = TabId>, id: TabId, new_tab: bool) {
        let has_view = self.views.has_view(id);
        let wait = if has_view { platform::SHOWS_BEFORE_DRAWING && !self.tabs.is_in_split(id) } else { new_tab };
        let gone = if has_view && wait && self.leaving.tabs.is_empty() && self.views.shows_new_tab() {
            self.leaving.switch_from_new_tab(previous, Instant::now())
        } else {
            self.leaving.switch(previous, id, wait, Instant::now())
        };
        if has_view {
            self.views.show_tab_under(id, &self.leaving.tabs, self.leaving.new_tab);
        } else if new_tab {
            self.views.show_new_tab_under(&self.leaving.tabs);
        }
        self.retire(gone);
    }

    /// The active tab gets a page of another kind, or one with other rules: another view. The page it
    /// has stays on the screen until [`show_over`](Self::show_over) has the next one, as that of a
    /// closed tab does. Returns its new id.
    pub(super) fn leave_page(&mut self, id: TabId) -> Option<TabId> {
        if self.full_screen.page() == Some(id) {
            self.leave_page_full_screen(None);
        }
        let left = self.tabs.spare_id();
        self.views.hand_over(id, left).then_some(left)
    }

    pub(super) fn shows_card_pictures(&self) -> bool {
        let card = &self.config.appearance.hover_card;
        card.enabled && card.show_preview
    }

    /// A new picture of a page that is on the screen, unless there is a recent one.
    pub(super) fn take_card_picture(&mut self, id: TabId) {
        let Some(tab) = self.tabs.get(id).filter(|t| !t.loading) else { return };
        let Some(view) = self.views.view(id) else { return };
        if !self.cards.ask(id, &tab.url, Instant::now()) {
            return;
        }
        let (proxy, window, url) = (self.proxy.clone(), self.views.window_id(), tab.url.clone());
        platform::take_picture(
            view,
            false,
            Box::new(move |file| {
                let Some(file) = file else { return };
                std::thread::spawn(move || {
                    if let Some(picture) = pictures::for_card(&file) {
                        let _ = proxy.send_event(UserEvent::CardPicture { window, tab: id, url, picture });
                    }
                });
            }),
        );
    }

    /// Save what the page shows as a picture. It joins the downloads, which can open it.
    fn capture_page(&mut self) {
        let Some(tab) = self.tabs.active() else { return };
        let Some(view) = self.views.view(tab.id) else { return };
        let name = pictures::file_name(&tab.title, &tab.url, crate::stats::local_now_secs());
        let folder = downloads::download_dir(&self.config.downloads.folder);
        let (proxy, window, url) = (self.proxy.clone(), self.views.window_id(), tab.url.clone());
        platform::take_picture(
            view,
            true,
            Box::new(move |file| {
                std::thread::spawn(move || {
                    let saved = match file {
                        Some(file) => downloads::save_new(&folder, &name, &file, false)
                            .map(|path| (path, file.len() as u64))
                            .map_err(|e| {
                                tracing::warn!("the picture could not be saved: {e}");
                                format!("{}{}", crate::downloader::NO_FOLDER, folder.display())
                            }),
                        None => return,
                    };
                    let notice = DownloadNotice::Picture { url, saved };
                    let _ = proxy.send_event(UserEvent::Download { window, notice });
                });
            }),
        );
    }

    /// The active tab covers these: they stay drawn under it for a while where that is possible.
    /// Not under the New Tab page: the top bar draws it, and what is under it shows for a frame
    /// when it changes. Nor under two pages: it would show between them, and take the mouse there.
    fn retire(&mut self, mut tabs: Vec<TabId>) {
        let covered = !self.layout().expanded && self.tabs.split_view().is_none();
        let keep = platform::CAN_RAISE && !self.energy_saver_active() && covered;
        if !keep {
            tabs.extend(self.leaving.take_warm());
        }
        for id in tabs {
            if keep && self.tabs.get(id).is_some() && self.views.has_view(id) && !self.tabs.is_in_split(id) {
                if let Some(cold) = self.leaving.keep_warm(id, Instant::now()) {
                    self.put_away(cold);
                }
            } else {
                self.put_away(id);
            }
        }
    }

    /// The active tab says that it drew a frame.
    fn on_tab_drawn(&mut self, id: TabId) {
        self.views.website_arrived(id);
        if self.tabs.active_id() == Some(id) {
            self.leaving.hurry(Instant::now() + FRAME_ON_SCREEN);
        }
    }

    /// Take the view of a tab off the screen, for good when the tab was closed.
    fn put_away(&mut self, id: TabId) {
        if self.tabs.get(id).is_none() {
            self.views.close_tab_view(id);
            return;
        }
        if self.tabs.active_id() == Some(id) || self.tabs.is_in_split(id) {
            return;
        }
        self.views.set_tab_visible(id, false);
        self.rest(id);
    }

    /// Stop the page of a tab that nobody sees, unless it plays something or still loads.
    fn rest(&mut self, id: TabId) {
        let now = Instant::now();
        if platform::TRIMS_PAGES {
            self.leaving.look_again(id, now + TRIM_AFTER);
        }
        let Some(tab) = self.tabs.get(id).filter(|_| platform::STOPS_PAGES) else { return };
        if tab.loading || is_new_tab(&tab.url) {
            self.views.rest_tab(id, Rest::Light);
        } else if tab.playing_audio {
            self.views.rest_tab(id, Rest::Not);
        } else if tab.keep_awake {
            // It goes on working, as before it was hidden, with little memory.
            self.views.rest_tab(id, Rest::Light);
        } else if let Some(until) = tab.stays_awake_until.filter(|&until| now < until) {
            self.leaving.look_again(id, until.min(now + SOUND_MAY_COME_BACK));
        } else if self.views.kind(id) == Some(ViewKind::Internal)
            || !self.views.eval_tab_with_result(id, &page_scripts::plays_probe(), ScriptKind::Plays)
        {
            self.views.rest_tab(id, Rest::Stopped);
        }
    }

    /// The active tab is on screen: the ones it replaced can go.
    fn finish_leaving(&mut self) {
        let covered = self.leaving.new_tab;
        let gone = self.leaving.take();
        if let Some(id) = self.tabs.active_id().filter(|_| covered || !gone.is_empty()) {
            // Until now they covered it, and some of them stay drawn.
            self.views.bring_to_front(id);
        }
        self.retire(gone);
        // They kept their place until now.
        self.relayout();
    }

    /// Show the pages that the window has now: both halves of the Split View, or the active one alone.
    fn sync_split_views(&mut self) {
        let split = self.tabs.split_view();
        if let Some(old) = self.views.set_split(split) {
            self.put_away(old.primary);
            self.put_away(old.secondary);
        }
        if let Some(sv) = split {
            let active = self.tabs.active_id();
            for tid in [sv.primary, sv.secondary] {
                if self.full_screen.page().is_some_and(|page| page != tid) {
                    // The other one has the whole window for now.
                    self.views.set_tab_visible(tid, false);
                    continue;
                }
                let Some(url) = self.tabs.get(tid).map(|t| t.url.clone()) else { continue };
                if let Some(tab) = self.tabs.get_mut(tid)
                    && tab.state == TabState::Sleeping
                {
                    tab.state = if active == Some(tid) { TabState::Active } else { TabState::Background };
                }
                if self.views.has_view(tid) {
                    self.views.set_tab_visible(tid, true);
                } else {
                    self.create_view(tid, &url, true);
                }
            }
            if let Some(act) = active.filter(|&a| self.views.has_view(a)) {
                self.views.focus_tab(act);
            }
        }
        self.relayout();
    }

    /// The New Tab page can't be half of the window: the top bar draws it, in the whole of it.
    fn fits_in_split(&self, id: TabId) -> bool {
        self.tabs.get(id).is_some_and(|t| !is_new_tab(&t.url))
    }

    /// The tab beside which `id` would open: the active one, or the next one in the strip.
    fn split_partner(&self, id: TabId) -> Option<TabId> {
        let active = self.tabs.active_id().filter(|&a| a != id && self.fits_in_split(a));
        active.or_else(|| self.tabs.split_partner(id, |t| !is_new_tab(&t.url)))
    }

    fn enter_split_view(&mut self, primary: TabId, secondary: TabId, orientation: SplitOrientation) {
        if !self.fits_in_split(primary) || !self.fits_in_split(secondary) {
            return;
        }
        if !self.tabs.enter_split(primary, secondary, orientation) {
            return;
        }
        if self.tabs.split_view().is_none() {
            self.activate_tab(primary);
        } else {
            self.sync_split_views();
            self.mark_changed();
        }
    }

    fn exit_split_view(&mut self) {
        if !self.tabs.exit_split() {
            return;
        }
        self.sync_split_views();
        // The keyboard may have been in the page that was just hidden.
        self.focus_active();
        self.mark_changed();
    }

    fn swap_split_view(&mut self) {
        if self.tabs.swap_split() {
            self.views.set_split(self.tabs.split_view());
            self.relayout();
            self.mark_changed();
        }
    }

    /// The window gets the mouse only where no web view covers it: on the split bar.
    pub fn on_pointer_moved(&mut self) {
        if self.tabs.split_view().is_none() && !self.split_bar_hover {
            return;
        }
        if self.split_bar_drag {
            if let Some(ratio) = self.views.split_ratio_at_pointer(self.layout()) {
                self.set_split_ratio(ratio);
            }
            return;
        }
        let on_bar = self.views.pointer_on_split_bar(self.layout());
        if on_bar != self.split_bar_hover {
            self.split_bar_hover = on_bar;
            self.views.set_split_cursor(on_bar);
        }
    }

    pub fn on_primary_button(&mut self, pressed: bool) {
        if pressed {
            self.split_bar_drag = self.views.pointer_on_split_bar(self.layout());
        } else if std::mem::take(&mut self.split_bar_drag) {
            self.mark_changed();
            // A click on the window itself takes the keyboard away from the page.
            self.focus_active();
        }
    }

    fn set_split_ratio(&mut self, ratio: f32) {
        if self.tabs.set_split_ratio(ratio) {
            self.views.set_split(self.tabs.split_view());
            self.relayout();
            self.chrome_dirty = true;
        }
    }

    fn toggle_split_view(&mut self) {
        if self.tabs.split_view().is_some() {
            self.exit_split_view();
            return;
        }
        if let Some(active) = self.tabs.active_id()
            && let Some(other) = self.split_partner(active)
        {
            self.enter_split_view(active, other, SplitOrientation::Horizontal);
        }
    }

    fn close_tab(&mut self, id: TabId) {
        if self.tabs.get(id).is_none() {
            return;
        }
        let ends_window = self.config.tabs.close_window_with_last_tab || !self.is_normal();
        if self.tabs.len() == 1 && ends_window && self.downloads.borrow().active_count() > 0 {
            // The window would take the downloads with it: it stays and shows them.
            self.open_tab(&InternalPage::Downloads.display_url(), Placement::End);
        }
        if self.tabs.len() == 1 {
            if ends_window {
                self.exit_requested = true;
                return;
            }
            // Keep the window open with a fresh New Tab.
            self.open_new_tab(Placement::End);
        }
        if self.find.tab == Some(id) {
            self.close_find();
        }
        let was_half = self.tabs.is_in_split(id);
        self.pending_sleep.remove(&id);
        self.clear_block_counts(id);
        self.https_upgraded.remove(&id);
        self.https_warnings.remove(&id);
        self.login_addresses.remove(&id);
        self.tab_errors.remove(&id);
        self.replaced_loads.remove(&id);
        self.engine_errors.remove(&id);
        self.blank_views.remove(&id);
        self.old_protections.remove(&id);
        self.history_moves.remove(&id);
        self.tab_has_saved_passwords.remove(&id);
        self.recent_download_tabs.remove(&id);
        self.pending_aborts.remove(&id);
        self.cards.forget(id);
        self.import.forget(id);
        self.machine.forget(id);
        if let Some((url, title)) = self.titles.forget(id) {
            self.storage.send(Job::SetTitle { url, title });
        }
        maybe_shrink_map(&mut self.pending_sleep);
        maybe_shrink_map(&mut self.blocked_urls);
        maybe_shrink_map(&mut self.blocked_network_by_tab);
        maybe_shrink_map(&mut self.blocked_cosmetic_by_tab);
        maybe_shrink_map(&mut self.https_upgraded);
        maybe_shrink_map(&mut self.tab_errors);
        maybe_shrink_map(&mut self.recent_download_tabs);
        maybe_shrink_map(&mut self.pending_aborts);
        if let Some(outcome) = self.tabs.close(id, Instant::now()) {
            if let Some(act) = outcome.activation {
                // The closed page goes once the next tab is in its place.
                self.apply_activation(Activation { previous: Some(id), ..act });
            } else {
                self.views.close_tab_view(id);
            }
            if was_half && outcome.activation.is_none() {
                self.sync_split_views();
            }
        }
        self.mark_changed();
    }

    /// Close several tabs. The one that stays comes to the front first: no tab in between is loaded
    /// only to be closed.
    fn close_tabs(&mut self, mut ids: Vec<TabId>) {
        self.commit_before_closing(ids.len());
        let active = self.tabs.active_id();
        if active.is_some_and(|id| ids.contains(&id)) {
            match self.tabs.next_after_closing(&ids) {
                Some(next) => self.activate_tab(next),
                None => ids.sort_by_key(|&id| active == Some(id)),
            }
        }
        for id in ids {
            self.close_tab(id);
        }
    }

    fn close_group(&mut self, group: TabGroupId) {
        self.close_tabs(self.tabs.tabs().iter().filter(|t| t.group_id == Some(group)).map(|t| t.id).collect());
        self.tabs.ungroup(group);
        self.mark_changed();
    }

    /// The person puts this tab to sleep. When it is on screen, another one takes its place first.
    fn sleep_on_request(&mut self, id: TabId) {
        if self.tabs.get(id).is_none_or(|t| is_new_tab(&t.url)) {
            return;
        }
        if self.tabs.is_in_split(id) {
            self.exit_split_view();
        }
        if self.tabs.active_id() == Some(id) {
            match self.tabs.next_when_sleeping() {
                Some(next) => self.activate_tab(next),
                None => {
                    self.open_tab(&InternalPage::NewTab.display_url(), Placement::After(id));
                }
            }
        }
        self.sleep_tab(id, true);
    }

    /// Put a tab to sleep. The page is first asked for its scroll position
    /// (and whether media is playing) with a short timeout.
    fn sleep_tab(&mut self, id: TabId, force: bool) {
        let Some(tab) = self.tabs.get(id) else { return };
        if tab.state != TabState::Background
            || is_new_tab(&tab.url)
            || self.pending_sleep.contains_key(&id)
            || self.tabs.is_in_split(id)
        {
            return;
        }
        if self.views.kind(id).is_some_and(|kind| kind != ViewKind::Internal)
            && self.views.eval_tab_with_result(id, &page_scripts::sleep_probe(tab.typed), ScriptKind::SleepProbe)
        {
            let deadline = Instant::now() + SLEEP_PROBE_TIMEOUT;
            self.pending_sleep.insert(id, PendingSleep { deadline, force });
            return;
        }
        self.pending_sleep.insert(id, PendingSleep { deadline: Instant::now(), force });
        self.finish_sleep(id, None);
    }

    fn finish_sleep(&mut self, id: TabId, probe: Option<SleepProbe>) {
        let Some(pending) = self.pending_sleep.remove(&id) else { return };
        if self.tabs.is_in_split(id) {
            // It came on screen before the page answered.
            return;
        }
        let Some(tab) = self.tabs.get_mut(id) else { return };
        // A page that is busy gives no answer in time: what was typed in it may still be there.
        if tab.keep_awake && !pending.force {
            // Marked while the page was asked.
            return;
        }
        let has_something = probe.map_or(tab.typed, |p| p.playing_media || p.unsaved);
        if has_something && !pending.force {
            tab.stays_awake_until = Some(Instant::now() + ASK_AGAIN_AFTER);
            return;
        }
        if let Some(p) = probe {
            tab.scroll = (p.scroll.0 > 0.0 || p.scroll.1 > 0.0).then_some(p.scroll);
        }
        if self.tabs.set_sleeping(id) {
            self.views.close_tab_view(id);
            self.stats.record_tab_slept(45);
            tracing::debug!("tab {id} is now sleeping");
            self.mark_changed();
            // Settings got its numbers before the tabs it put to sleep were ready for it.
            for page in self.tabs_showing(InternalPage::Settings) {
                let (awake, sleeping) = (self.views.awake_count(), self.tabs.sleeping_count());
                let counts = serde_json::json!({ "type": "tabCounts", "awake": awake, "sleeping": sleeping });
                self.send_to_page(page, Capability::Settings, &counts);
            }
        }
    }

    fn sleep_inactive_now(&mut self) {
        let policy = self.effective_sleep_policy();
        for id in memory::tabs_to_sleep_now(self.tabs.tabs(), &policy) {
            if !self.tabs.is_in_split(id) {
                self.sleep_tab(id, false);
            }
        }
    }

    fn tab_action(&mut self, id: TabId, action: TabAction) {
        let Some(tab) = self.tabs.get(id) else { return };
        match action {
            TabAction::Duplicate => {
                let url = tab.url.clone();
                self.open_tab(&url, Placement::After(id));
            }
            TabAction::TogglePin => {
                let pinned = !tab.pinned;
                self.tabs.set_pinned(id, pinned);
                self.mark_changed();
            }
            TabAction::ToggleKeepAwake => {
                if self.tabs.toggle_keep_awake(id).is_some() {
                    // A page that was stopped while it was hidden goes on at once.
                    if self.views.is_put_away(id) {
                        self.views.rest_tab(id, Rest::Not);
                        self.rest(id);
                    }
                    self.mark_changed();
                }
            }
            TabAction::ToggleMute => {
                let muted = !tab.muted;
                if let Some(t) = self.tabs.get_mut(id) {
                    t.muted = muted;
                }
                self.views.set_muted(id, muted);
                self.chrome_dirty = true;
            }
            TabAction::Sleep => self.sleep_on_request(id),
            TabAction::Close => self.close_tab(id),
            TabAction::CloseOthers => {
                self.activate_tab(id);
                self.close_tabs(self.tabs.others_to_close(id));
            }
            TabAction::AddToNewGroup => {
                let color = next_group_color(self.tabs.groups().len());
                let pinned = self.config.appearance.auto_pin_tab_groups;
                self.tabs.create_group("", color, Some(id), pinned);
                self.mark_changed();
            }
            TabAction::RemoveFromGroup => {
                if self.tabs.set_tab_group(id, None) {
                    self.mark_changed();
                }
            }
            TabAction::OpenInSplit => {
                if let Some(other) = self.split_partner(id) {
                    let (primary, secondary) = if self.tabs.active_id() == Some(other) { (other, id) } else { (id, other) };
                    self.enter_split_view(primary, secondary, SplitOrientation::Horizontal);
                }
            }
        }
    }

    fn mark_changed(&mut self) {
        self.chrome_dirty = true;
        if self.storage_policy.allows_session_write() {
            self.session_dirty = true;
        }
    }

    // ------------------------------------------------------------------
    // Navigation
    // ------------------------------------------------------------------

    /// Load `display_url` in `tab` (or a new tab when there is none). Moves
    /// the tab between the New Tab page, internal views and website views
    /// as needed.
    fn load_in_tab(&mut self, tab: Option<TabId>, display_url: &str) {
        self.load_in_tab_inner(tab, display_url, true);
    }

    fn load_in_tab_inner(&mut self, tab: Option<TabId>, display_url: &str, record_history: bool) {
        let (processed_url, upgraded_from, stripped_params) = self.preprocess_navigation_url(display_url);
        if stripped_params > 0 {
            self.stats.record_params_stripped(stripped_params);
        }
        let Some(id) = tab.filter(|id| self.tabs.get(*id).is_some()) else {
            self.open_tab(&processed_url, Placement::End);
            return;
        };
        let shown = navigation::without_credentials(&processed_url);
        self.keep_login_address(id, &shown, &processed_url);
        let display_url = &*shown;
        self.pending_aborts.remove(&id);
        maybe_shrink_map(&mut self.pending_aborts);
        self.history_moves.remove(&id);
        if let Some(orig) = upgraded_from {
            self.stats.record_https_upgrade();
            self.https_upgraded.insert(id, (orig, display_url.to_string()));
        } else {
            self.https_upgraded.remove(&id);
        }
        self.tab_errors.remove(&id);
        self.tab_has_saved_passwords.remove(&id);
        maybe_shrink_map(&mut self.tab_errors);
        let old_url = self.tabs.get(id).map(|t| t.url.clone()).unwrap_or_default();
        let is_active = self.tabs.active_id() == Some(id);
        if self.find.tab == Some(id) {
            self.close_find();
        }
        if record_history && let Some(t) = self.tabs.get_mut(id) {
            t.push_history(&old_url, display_url);
        }
        if display_url != old_url {
            self.drop_drafts(id, true);
        }
        self.tabs.set_url(id, display_url);
        // Same internal page, other `#section`: no title event will follow.
        let same_internal_page =
            protocol::page_of(&old_url).is_some() && protocol::page_of(&old_url) == protocol::page_of(display_url);
        if !same_internal_page {
            self.tabs.set_title(id, "");
        }
        self.refresh_favicon(id);
        let target_kind = ViewKind::for_url(display_url);
        let current_kind = self.views.kind(id);
        let host_changed = navigation::host_of(&old_url) != navigation::host_of(display_url);
        let has_site_ex = navigation::host_of(display_url)
            .is_some_and(|h| !self.config.privacy.exception_for(&h).is_empty())
            || navigation::host_of(&old_url).is_some_and(|h| !self.config.privacy.exception_for(&h).is_empty());

        if is_new_tab(display_url) {
            if is_active {
                let left = self.leave_page(id);
                self.show_over(left, id, true);
            } else {
                self.views.destroy_tab_view(id);
            }
            self.tabs.set_loading(id, false);
            self.tabs.set_history(id, false, false);
        } else if current_kind == Some(target_kind)
            && navigation::can_open(display_url)
            && !(target_kind == ViewKind::Web && (self.old_protections.contains(&id) || host_changed && has_site_ex))
        {
            self.views.new_load(id);
            if let Some(view) = self.views.view(id)
                && let Err(e) = view.load_url(&protocol::to_load_url(&self.address_to_load(id, display_url)))
            {
                tracing::warn!("load failed: {e}");
            }
            self.views.focus_tab(id);
            if let Some(t) = self.tabs.get_mut(id) {
                t.update_nav_flags(false, false);
                t.load_pending = true;
            }
        } else {
            // New view: different kind, other protections, or no view yet (New Tab / asleep).
            self.tabs.set_history(id, false, false);
            if is_active {
                // Not over the page on screen before there is something to see.
                let left = self.leave_page(id);
                self.create_view(id, display_url, false);
                self.show_over(left, id, false);
            } else {
                self.views.destroy_tab_view(id);
                self.activate_tab(id);
            }
        }
        if is_active {
            // Half of a Split View has the window alone while it shows the New Tab page.
            self.sync_split_views();
            if is_new_tab(display_url) {
                self.focus_address_bar();
            }
        }
        self.mark_changed();
    }

    fn navigate(&mut self, tab: Option<TabId>, input: &str) {
        let search = &self.config.search;
        if let Some(target) = navigation::resolve_input(input, search) {
            if matches!(target, OmniboxTarget::Search(_)) {
                self.stats.record_search(&search_stats_name(search, input));
            }
            let url = target.into_url();
            self.load_in_tab(tab, &url);
        }
    }

    /// Focus an existing tab showing `page`, or open one.
    fn open_internal(&mut self, page: InternalPage) {
        self.hide_overlay();
        let existing = self.tabs.tabs().iter().find(|t| protocol::page_of(&t.url) == Some(page)).map(|t| t.id);
        match existing {
            Some(id) => self.activate_tab(id),
            None => {
                self.open_tab(&page.display_url(), Placement::AfterActive);
            }
        }
    }

    /// Focus an existing tab showing `page` (or open one) and jump to `#hash`.
    fn open_internal_with_hash(&mut self, page: InternalPage, hash: &str) {
        self.hide_overlay();
        let target_url = format!("{}#{hash}", page.display_url());
        let existing = self.tabs.tabs().iter().find(|t| protocol::page_of(&t.url) == Some(page)).map(|t| t.id);
        match existing {
            Some(id) => {
                let had_view = self.views.view(id).is_some();
                self.tabs.set_url(id, &target_url);
                self.activate_tab(id);
                if had_view
                    && let Some(view) = self.views.view(id)
                    && let Err(e) = view.load_url(&protocol::to_load_url(&target_url))
                {
                    tracing::warn!("hash navigation failed: {e}");
                }
                self.chrome_dirty = true;
            }
            None => {
                self.open_tab(&target_url, Placement::AfterActive);
            }
        }
    }

    fn with_active_view(&self, f: impl FnOnce(&wry::WebView) -> wry::Result<()>) {
        if let Some(view) = self.tabs.active_id().and_then(|id| self.views.view(id))
            && let Err(e) = f(view)
        {
            tracing::warn!("web view action failed: {e}");
        }
    }

    fn go_back(&mut self) {
        let Some(id) = self.tabs.active_id() else { return };
        let is_web_view = self.views.kind(id) == Some(ViewKind::Web);
        let view_can = is_web_view && self.views.view(id).is_some_and(|v| v.can_go_back().unwrap_or(false));
        if view_can {
            self.history_moves.insert(id, HistoryMove::back());
            self.drop_drafts(id, true);
            self.views.new_load(id);
            self.with_active_view(|v| v.go_back());
            return;
        }
        let back = self.tabs.get_mut(id).and_then(|t| t.pop_back());
        if let Some(url) = back {
            self.load_in_tab_inner(Some(id), &url, false);
            self.history_moves.insert(id, HistoryMove::back());
            self.chrome_dirty = true;
        }
    }

    fn go_forward(&mut self) {
        let Some(id) = self.tabs.active_id() else { return };
        let is_web_view = self.views.kind(id) == Some(ViewKind::Web);
        let view_can = is_web_view && self.views.view(id).is_some_and(|v| v.can_go_forward().unwrap_or(false));
        if view_can {
            self.history_moves.insert(id, HistoryMove::forward());
            self.drop_drafts(id, true);
            self.views.new_load(id);
            self.with_active_view(|v| v.go_forward());
            return;
        }
        let next = self.tabs.get_mut(id).and_then(|t| t.pop_forward());
        if let Some(url) = next {
            self.load_in_tab_inner(Some(id), &url, false);
            self.history_moves.insert(id, HistoryMove::forward());
            self.chrome_dirty = true;
        }
    }

    fn reload(&mut self) {
        if let Some(id) = self.tabs.active_id()
            && let Some(err_url) = self.tab_errors.get(&id).map(|e| e.url.clone())
        {
            self.load_in_tab_inner(Some(id), &err_url, false);
            return;
        }
        match self.tabs.active_id() {
            Some(id) if self.old_protections.contains(&id) => self.renew_view(id),
            Some(id) => self.reload_view(id),
            None => {}
        }
    }

    /// Load the page of the active tab again in a new view, with the protections of now.
    pub(super) fn renew_view(&mut self, id: TabId) {
        let Some(url) = self.tabs.get(id).map(|t| t.url.clone()) else { return };
        let left = self.leave_page(id);
        self.create_view(id, &url, false);
        self.show_over(left, id, false);
        self.relayout();
    }

    /// Engines ignore a reload until the view has shown a page: ask for the address again then, or
    /// the end of the load that is under way would count as replaced.
    fn reload_view(&self, id: TabId) {
        let Some(view) = self.views.view(id) else { return };
        self.views.new_load(id);
        let blank = self.blank_views.contains(&id) && !self.tab_errors.contains_key(&id);
        let asked = self.tabs.get(id).filter(|_| blank);
        let result = match asked {
            Some(tab) => platform::load_again(view, &protocol::to_load_url(&self.address_to_load(id, &tab.url))),
            None => view.reload(),
        };
        if let Err(e) = result {
            tracing::warn!("reload failed: {e}");
        }
    }

    fn stop_loading(&mut self) {
        let Some(id) = self.tabs.active_id() else { return };
        let Some(view) = self.views.view(id) else { return };
        platform::stop_loading(view);
        // WKWebView does not tell that the load ended.
        self.tabs.set_loading(id, false);
        self.chrome_dirty = true;
    }

    fn toggle_fullscreen(&mut self) {
        let page = self.full_screen.toggle();
        self.end_full_screen_of(page);
        self.follow_full_screen();
    }

    /// The page of a tab has an element that fills it, or no longer has one.
    fn on_page_full_screen(&mut self, id: TabId, on: bool) {
        if on && self.tabs.active_id() != Some(id) && self.tabs.is_in_split(id) {
            // The page beside the active one: it is the one that the person clicked.
            self.activate_tab(id);
        }
        let before = self.full_screen;
        self.full_screen.page_says(id, on);
        // The engine can answer after another tab came to the front.
        let late = self.full_screen.leave_other_than(self.tabs.active_id());
        self.end_full_screen_of(late);
        if self.full_screen != before {
            self.follow_full_screen();
        }
    }

    /// Another tab comes to the front, or this one gets another page: a video doesn't keep the window.
    fn leave_page_full_screen(&mut self, active: Option<TabId>) {
        if let Some(page) = self.full_screen.leave_other_than(active) {
            self.end_full_screen_of(Some(page));
            self.follow_full_screen();
        }
    }

    /// Tell a page that no element of it fills it any more.
    fn end_full_screen_of(&self, page: Option<TabId>) {
        if let Some(id) = page {
            self.views.eval_tab(id, page_scripts::LEAVE_FULL_SCREEN);
        }
    }

    /// Bring the window, the pages and the top bar to what `full_screen` says.
    fn follow_full_screen(&mut self) {
        self.hide_overlay();
        // Before the window: it asks for them while it changes.
        self.views.set_full_screen(self.titlebar_metrics());
        self.sync_split_views();
        self.chrome_dirty = true;
    }

    fn select_tab(&mut self, id: Option<TabId>) {
        if let Some(id) = id {
            self.activate_tab(id);
        }
    }

    fn shortcut(&mut self, action: Shortcut) {
        let active = self.tabs.active_id();
        if self.app.is_some() && !crate::webapps::has_command(action) {
            return;
        }
        match action {
            Shortcut::NewTab => {
                self.open_new_tab(self.new_tab_place());
                self.focus_address_bar();
            }
            Shortcut::NewWindow => {
                let _ = self.proxy.send_event(UserEvent::NewWindow);
            }
            Shortcut::NewPrivateWindow => {
                let _ = self.proxy.send_event(UserEvent::OpenPrivateWindow { urls: Vec::new() });
            }
            Shortcut::CloseTab => {
                if let Some(id) = active {
                    self.close_tab(id);
                }
            }
            Shortcut::ReopenClosedTab => self.reopen_closed(),
            // The second time to the question of the page.
            Shortcut::FocusAddressBar
                if self.overlay.panel == Some(overlay::PanelKind::Prompt) && self.views.chrome_has_keyboard() =>
            {
                self.views.focus_overlay();
            }
            Shortcut::FocusAddressBar => self.focus_address_bar(),
            Shortcut::Reload => self.reload(),
            Shortcut::NextTab => self.select_tab(self.tabs.next_id_for_ctrl_tab(true, self.config.tabs.mru_ctrl_tab)),
            Shortcut::PreviousTab => {
                self.select_tab(self.tabs.next_id_for_ctrl_tab(false, self.config.tabs.mru_ctrl_tab))
            }
            Shortcut::LastTab => self.select_tab(self.tabs.last()),
            Shortcut::Back => self.go_back(),
            Shortcut::Forward => self.go_forward(),
            Shortcut::ToggleSidebar => {
                let mut next = self.config.clone();
                next.appearance.toggle_sidebar();
                self.apply_config(next);
            }
            Shortcut::ToggleBookmarksBar => {
                let mut next = self.config.clone();
                next.appearance.toggle_bookmarks_bar();
                self.apply_config(next);
            }
            Shortcut::TabSearch => self.open_tab_search(),
            Shortcut::ToggleSplit => self.toggle_split_view(),
            Shortcut::OpenMenu => self.views.eval_chrome("window.mb && window.mb.openMenu();"),
            Shortcut::OpenSettings => self.open_internal(InternalPage::Settings),
            Shortcut::ToggleFullscreen => self.toggle_fullscreen(),
            Shortcut::Find => self.open_find(),
            Shortcut::ZoomIn => self.menu_zoom(1),
            Shortcut::ZoomOut => self.menu_zoom(-1),
            Shortcut::ZoomReset => self.menu_zoom(0),
            Shortcut::Print => {
                if let Some(id) = active {
                    self.views.print(id);
                }
            }
            Shortcut::BookmarkPage => {
                if !self.is_private() {
                    self.views.eval_chrome("window.mb && window.mb.openPanel('bookmark');");
                }
            }
            Shortcut::OpenHistory => self.open_internal(InternalPage::History),
            Shortcut::OpenBookmarks => self.open_internal(InternalPage::Bookmarks),
            Shortcut::OpenDownloads => self.open_internal(InternalPage::Downloads),
            Shortcut::OpenStats => self.open_internal(InternalPage::Stats),
            Shortcut::OpenPasswords => self.open_internal(InternalPage::Passwords),
            Shortcut::OpenTimeMachine => self.open_internal(InternalPage::TimeMachine),
            Shortcut::OpenWorkspaces => self.show_workspaces(false),
            Shortcut::OpenProfiles => self.show_profiles(None),
            Shortcut::SaveSnapshot => self.save_active_tab(true),
            Shortcut::SearchSettings => self.search_settings(),
            Shortcut::Home => self.go_home(),
            Shortcut::DuplicateTab => self.active_tab_action(TabAction::Duplicate),
            Shortcut::PinTab => self.active_tab_action(TabAction::TogglePin),
            Shortcut::MuteTab => self.active_tab_action(TabAction::ToggleMute),
            Shortcut::SleepTab => self.active_tab_action(TabAction::Sleep),
            Shortcut::KeepTabAwake => self.active_tab_action(TabAction::ToggleKeepAwake),
            Shortcut::CapturePage => self.capture_page(),
            Shortcut::CloseWindow => self.views.close_window(),
            Shortcut::Escape => {
                if self.overlay.panel == Some(overlay::PanelKind::Prompt) {
                    self.refuse_question();
                } else if self.views.overlay_visible() {
                    self.hide_overlay();
                    if let Some(id) = active {
                        self.views.focus_tab(id);
                    }
                } else if self.find.tab.is_some() {
                    self.close_find();
                } else if self.full_screen.escape() {
                    self.follow_full_screen();
                }
            }
            n => self.select_tab(n.tab_number().and_then(|n| self.tabs.nth(n))),
        }
    }

    fn active_tab_action(&mut self, action: TabAction) {
        if let Some(id) = self.tabs.active_id() {
            self.tab_action(id, action);
        }
    }

    fn go_home(&mut self) {
        let home = self.config.home_page.clone();
        self.load_in_tab(self.tabs.active_id(), &home);
    }

    fn search_settings(&mut self) {
        let is_open = |t: &tabs::Tab| protocol::page_of(&t.url) == Some(InternalPage::Settings);
        if self.tabs.tabs().iter().any(|t| is_open(t) && self.views.has_view(t.id)) {
            self.open_internal(InternalPage::Settings);
            self.open_find();
        } else {
            self.open_internal_with_hash(InternalPage::Settings, "search");
        }
    }

    /// Settings waits for the new keys of a command, and these came.
    fn on_keys_recorded(&mut self, combo: Combo) {
        let settings =
            self.tabs.active().filter(|t| protocol::page_of(&t.url) == Some(InternalPage::Settings)).map(|t| t.id);
        let problem = combo.refusal();
        if problem.is_none() || settings.is_none() {
            keys::record(false);
        }
        match settings {
            Some(id) => {
                let label = combo.label(&self.config.language);
                let msg = serde_json::json!({
                    "type": "shortcutRecorded", "keys": combo.to_string(), "label": label, "problem": problem,
                });
                self.send_to_page(id, Capability::Settings, &msg);
            }
            // The page is gone, or another window came to the front.
            None => {
                if let Some(command) = keys::command(combo) {
                    self.shortcut(command);
                }
            }
        }
    }

    fn focus_address_bar(&mut self) {
        if self.app.is_some() || self.full_screen.is_on() && !self.layout().expanded {
            return;
        }
        self.views.focus_chrome();
        self.views.eval_chrome("window.mb && window.mb.focusAddress();");
    }

    fn reopen_closed(&mut self) {
        if let Some(id) = self.tabs.reopen_closed(Instant::now()) {
            self.refresh_favicon(id);
            self.activate_tab(id);
        }
    }

    // ------------------------------------------------------------------
    // Zoom (per site, remembered in the database)
    // ------------------------------------------------------------------

    fn zoom_active(&mut self, step: i8) {
        let Some(id) = self.tabs.active_id() else { return };
        if !self.views.has_view(id) {
            return;
        }
        let current = self.tabs.get(id).map_or(1.0, |t| t.zoom);
        let level = if step == 0 { 1.0 } else { zoom::step(current, step) };
        self.set_tab_zoom(id, level, true);
    }

    fn set_tab_zoom(&mut self, id: TabId, level: f64, remember: bool) {
        let level = zoom::clamp(level);
        let Some(tab) = self.tabs.get_mut(id) else { return };
        tab.zoom = level;
        let host = navigation::host_of(&tab.url);
        self.views.set_zoom(id, level);
        if remember && self.storage_policy.allows_zoom_write() && let Some(host) = host {
            if zoom::is_default(level) {
                self.zoom_levels.remove(&host);
            } else {
                self.zoom_levels.insert(host.clone(), level);
            }
            self.tell_windows(News::Zoom { host: host.clone(), level });
            self.storage.send(Job::SetZoom { host, level });
        }
        self.chrome_dirty = true;
    }

    /// Apply the remembered zoom of `url`'s site to a tab (falling back to `config.default_zoom`).
    fn apply_site_zoom(&mut self, id: TabId, url: &str, force: bool) {
        let default_lvl = f64::from(self.config.default_zoom) / 100.0;
        let level = navigation::host_of(url).and_then(|h| self.zoom_levels.get(&h).copied()).unwrap_or(default_lvl);
        let current = self.tabs.get(id).map_or(1.0, |t| t.zoom);
        if force || (level - current).abs() > 0.001 {
            self.set_tab_zoom(id, level, false);
        }
    }

    // ------------------------------------------------------------------
    // Favicons
    // ------------------------------------------------------------------

    /// Show the known icon for a tab's site right away (or none).
    fn refresh_favicon(&mut self, id: TabId) {
        let Some(tab) = self.tabs.get_mut(id) else { return };
        tab.favicon = favicons::origin_of(&tab.url).and_then(|o| self.favicon_keys.get(&o).cloned());
    }

    /// The tab goes to another page, so nothing typed there is waiting any more. Unless it was
    /// a command of the person (`commanded`), the top bar keeps an address being typed right now.
    fn drop_drafts(&mut self, id: TabId, commanded: bool) {
        if self.tabs.clear_drafts(id) && self.tabs.active_id() == Some(id) {
            self.views.eval_chrome(&format!("window.mb && window.mb.dropDraft({id}, {commanded});"));
        }
    }

    /// The page in the tab is at `url` now: its icon must be that site's too.
    fn show_address(&mut self, id: TabId, url: &str) {
        if self.tabs.get(id).is_some_and(|t| t.url != url && !t.load_pending) {
            self.drop_drafts(id, false);
        }
        let origin_changed = self.tabs.get(id).map(|t| favicons::origin_of(&t.url)) != Some(favicons::origin_of(url));
        self.tabs.set_url(id, url);
        if origin_changed {
            self.refresh_favicon(id);
        }
    }

    fn set_favicon_key(&mut self, origin: String, key: String) {
        for t in self.tabs.tabs().iter().map(|t| t.id).collect::<Vec<_>>() {
            if let Some(tab) = self.tabs.get_mut(t)
                && favicons::origin_of(&tab.url).as_deref() == Some(origin.as_str())
            {
                tab.favicon = Some(key.clone());
            }
        }
        self.favicon_keys.insert(origin, key);
        self.chrome_dirty = true;
    }

    // ------------------------------------------------------------------
    // Events
    // ------------------------------------------------------------------

    pub fn handle_user_event(&mut self, event: UserEvent) {
        match event {
            UserEvent::Ipc { source, url, body, .. } => self.on_ipc(source, &url, &body),
            // A view that is gone can still have something in the queue: it is not about the page of now.
            UserEvent::TitleChanged { tab, view, .. } | UserEvent::PageLoad { tab, view, .. }
                if !self.views.is_current(tab, view) => {}
            UserEvent::TitleChanged { tab, title, .. } => self.on_title(tab, &title),
            UserEvent::PageLoad { tab, finished, url, .. } => self.on_page_load(tab, finished, &url),
            UserEvent::TimeMachine { event, .. } => self.on_machine(event),
            UserEvent::News { news, .. } => self.on_news(news),
            // main.rs has all the windows.
            UserEvent::OpenWindow { .. }
            | UserEvent::NewWindow
            | UserEvent::TabLeaves { .. }
            | UserEvent::TabDrag { .. }
            | UserEvent::TabDropHere { .. } => {}
            UserEvent::NewWindowRequested { opener, url, click, .. } => self.on_new_window(opener, &url, click),
            UserEvent::CrossNavigate { tab, url, .. } => {
                let display = protocol::to_display_url(&url);
                let of_extension = self.views.kind(tab) == Some(ViewKind::Extension);
                let ok = if of_extension { is_web(&display) } else { is_new_tab(&display) || !protocol::is_internal(&display) };
                if ok && self.tabs.get(tab).is_some() {
                    self.load_in_tab(Some(tab), &display);
                }
            }
            UserEvent::Tab { tab, signal, .. } => self.on_tab_signal(tab, signal),
            UserEvent::ExtensionPanel { news, .. } => self.on_extension_panel(news),
            UserEvent::Extensions { news, .. } => self.on_extensions(news),
            UserEvent::Script { tab, kind, result, .. } => self.on_script(tab, kind, &result),
            UserEvent::Storage(event) => self.on_storage(event),
            UserEvent::Download { notice, .. } => self.on_download(notice),
            UserEvent::DrawerMoves { .. } => {
                self.views.slide_drawer(self.layout());
            }
            UserEvent::EngineAnswers { tab, answers, .. } => self.on_site_answers(tab, Capability::Settings, &answers, true),
            UserEvent::TabMemory { tab, memory, .. } => {
                self.measured.keep(tab, memory, Instant::now());
                self.overlay.card_changed(tab);
            }
            UserEvent::CardPicture { tab, url, picture, .. } => {
                if self.shows_card_pictures() && self.tabs.get(tab).is_some_and(|t| t.url == url) {
                    self.cards.keep(tab, &url, picture, Instant::now());
                    self.overlay.card_changed(tab);
                }
            }
            UserEvent::WallpaperSoftened { task, blur, picture, .. } => {
                if task == self.wallpaper_task {
                    let file = self.paths.wallpaper().file(blur);
                    self.storage.send(Job::SaveFile { path: file.clone(), bytes: picture });
                    self.paths.wallpaper().keep_only(blur);
                    self.place_wallpaper(file);
                }
            }
            UserEvent::DataCleared { ok, .. } => self.clear_step_done(ok),
            UserEvent::KeyringAnswered { unlocked, .. } => self.on_keyring_answered(unlocked),
            UserEvent::Menu(choice) => {
                self.note_action();
                match choice {
                    MenuChoice::About => self.open_internal(InternalPage::About),
                    MenuChoice::Settings => self.shortcut(Shortcut::OpenSettings),
                    MenuChoice::Quit => {}
                }
            }
            UserEvent::UpdateChecked { manual, outcome, .. } => self.on_update_checked(manual, outcome),
            UserEvent::UpdateStep { step, .. } => self.on_update_step(step),
            UserEvent::MigrationLoaded { tab, cap, payload, .. } => {
                self.on_migration_loaded(tab, cap, *payload);
            }
            UserEvent::MigrationProgress { tab, cap, stage, percent, .. } => {
                self.on_migration_progress(tab, cap, &stage, percent);
            }
            UserEvent::DefaultBrowserAsked { tab, cap, done, .. } => self.ask_default_browser(tab, cap, !done),
            UserEvent::DefaultBrowser { tab, cap, standing, unchanged, .. } => {
                let answer = serde_json::json!({ "type": "defaultBrowser", "standing": standing, "unchanged": unchanged });
                self.send_to_page(tab, cap, &answer);
            }
            UserEvent::MemoryNow { tab, now, .. } => {
                self.send_to_page(tab, Capability::Stats, &serde_json::json!({ "type": "memoryNow", "now": now }));
            }
            UserEvent::MigrationPreview { tab, cap, preview, .. } => {
                self.on_migration_preview(tab, cap, preview);
            }
            UserEvent::AdblockLoaded { .. } => self.on_adblock_loaded(),
            UserEvent::ShortcutIcons { done, .. } => {
                self.tell_about_shortcuts(&serde_json::json!({ "type": "shortcutIcons", "done": done }));
            }
            UserEvent::ListsChecked { tier, checked, .. } => self.on_lists_checked(tier, checked),
            UserEvent::FileDropped { url, .. } => {
                // Over a page of its own, the engine opens the file there. An empty tab takes it as well.
                let empty = self.tabs.active_id().filter(|&id| self.tabs.get(id).is_some_and(|tab| is_new_tab(&tab.url)));
                match empty {
                    Some(id) => self.navigate(Some(id), &url),
                    None => _ = self.open_tab(&url, self.new_tab_place()),
                }
            }
            UserEvent::DiagnosticsReady { tab, url, payload, .. } => {
                // The tab may show the error of another address by now.
                if self.tab_errors.get(&tab).is_some_and(|e| e.url == url) {
                    self.send_to_page(tab, Capability::ErrorPage, &payload);
                    if payload["text"].is_string()
                        && let Some(tab) = self.tabs.get_mut(tab)
                    {
                        tab.long_lines = Some(false);
                    }
                }
            }
            UserEvent::DeferredNavigationAbort { tab, url, code, load, .. } => {
                self.on_deferred_navigation_abort(tab, url, code, &load);
            }
            UserEvent::UninstallStarted { reply, result, .. } => {
                if let Err(error) = result {
                    self.on_uninstall_failed(reply, &error);
                }
            }
            UserEvent::WindowSignal { signal, .. } => match signal {
                WindowEventSignal::NavigateBack => {
                    self.note_action();
                    self.go_back();
                }
                WindowEventSignal::NavigateForward => {
                    self.note_action();
                    self.go_forward();
                }
                WindowEventSignal::Keys(pressed) => {
                    self.note_action();
                    match pressed {
                        Pressed::Command(command) => self.shortcut(command),
                        Pressed::Recorded(combo) => self.on_keys_recorded(combo),
                        Pressed::Extension(name) => self.on_extension_key(&name),
                    }
                }
                WindowEventSignal::MaximizedChanged(max) => {
                    if self.maximized != max {
                        self.maximized = max;
                        self.sync_titlebar_metrics();
                        self.chrome_dirty = true;
                    }
                }
                WindowEventSignal::Activated => self.on_window_focused(),
                WindowEventSignal::PowerChanged => self.refresh_power_status(),
                WindowEventSignal::SystemThemeChanged => self.on_system_theme(),
                WindowEventSignal::ScaleChanged => self.scale_changed(),
            },
            UserEvent::OpenPrivateWindow { .. } | UserEvent::Open(_) | UserEvent::Launch { .. } | UserEvent::Quit => {}
        }
    }

    fn on_title(&mut self, tab: TabId, title: &str) {
        if self.tabs.get(tab).is_none() || !self.views.has_view(tab) {
            return;
        }
        let title = tabs::cut(title.trim(), tabs::TITLE_LIMIT);
        self.tabs.set_title(tab, title);
        self.follow_address(tab);
        if self.storage_policy.allows_history_write()
            && let Some(t) = self.tabs.get(tab)
            && is_web(&t.url)
            && !title.is_empty()
            // The title of an error page is not the one of the address that failed.
            && !self.tab_errors.contains_key(&tab)
            && !self.engine_errors.contains(&tab)
        {
            if self.titles.changed(tab, &t.url, title, Instant::now()) {
                self.storage.send(Job::SetTitle { url: t.url.clone(), title: title.to_string() });
                self.mark_changed();
            } else {
                // The session takes it with the history: see `tick`.
                self.chrome_dirty = true;
            }
            return;
        }
        self.mark_changed();
    }

    /// Take over the address that a page gave itself. Two engines also name the address of a load that
    /// has shown nothing yet: next to the page that is still there it would be a lie, and one that a
    /// page can stage. What the person is typing in the bar stays.
    fn follow_address(&mut self, tab: TabId) {
        let Some(Ok(url)) = self.views.view(tab).map(|v| v.url()) else { return };
        let url = protocol::to_display_url(&navigation::without_credentials(&url));
        let Some(t) = self.tabs.get(tab) else { return };
        if t.url == url || t.load_pending || !navigation::is_within_site(&t.url, &url) {
            return;
        }
        let new_page = !navigation::is_same_page(&t.url, &url);
        // A step back or forward inside an app loads nothing, and is no visit.
        let moved = self.history_moves.remove(&tab).is_some();
        self.tabs.set_url(tab, &url);
        self.mark_changed();
        if new_page && is_web(&url) {
            self.settle_soon(tab, !moved);
            self.notice_page(tab);
            self.store_moves(tab, &url);
        }
    }

    fn sync_history(&mut self, tab: TabId) {
        if let Some(view) = self.views.view(tab) {
            let back = view.can_go_back().unwrap_or(false);
            let forward = view.can_go_forward().unwrap_or(false);
            self.tabs.set_history(tab, back, forward);
        }
    }

    fn on_page_load(&mut self, tab: TabId, finished: bool, url: &str) {
        if self.tabs.get(tab).is_none() || !self.views.has_view(tab) {
            return;
        }
        if !finished {
            self.engine_errors.remove(&tab);
        }
        // The previous page was cut short by this navigation, which only starts now.
        if self.replaced_loads.remove(&tab) && finished {
            return;
        }
        let mut display = protocol::to_display_url(&navigation::without_credentials(url));
        // The engine leaves out that it shows the source: it would go to the history as a visit.
        if is_web(&display) && self.tabs.get(tab).is_some_and(|t| navigation::shows_source_of(&t.url).is_some()) {
            display.insert_str(0, navigation::SOURCE_OF);
        }
        let is_error_page =
            protocol::page_of(&display) == Some(InternalPage::Error) && self.tab_errors.contains_key(&tab);
        // The view with the failed load is gone, but its last events can still arrive (with the
        // failed address, the previous page's or none): they say nothing about the error page.
        if self.tab_errors.contains_key(&tab) && !is_error_page {
            return;
        }
        let has_page = !display.is_empty() && display != "about:blank";
        // WebKit shows an empty page for an address that it refuses, and reports no error.
        if !finished
            && !has_page
            && let Some(t) = self.tabs.get(tab).filter(|t| t.load_pending && navigation::webkit_refuses(&t.url))
        {
            let url = t.url.clone();
            self.show_navigation_error(tab, url, "ERR_ADDRESS_INVALID".to_string());
            return;
        }
        self.tabs.set_loading(tab, !finished);
        self.windows.borrow_mut().used(Instant::now());
        if finished && has_page && self.tabs.get(tab).is_some_and(|t| t.title.is_empty()) {
            // The same address again, or a load that was stopped or had nothing to show: the title is
            // the one from before, and no engine tells it again.
            self.views.eval_tab_with_result(tab, "document.title", ScriptKind::Title);
        }
        if has_page && !is_error_page {
            self.show_address(tab, &display);
            if finished {
                // It has no scripts, or nobody sees it.
                self.views.website_arrived(tab);
            } else {
                if self.blank_views.remove(&tab) && !platform::SHOWS_BEFORE_DRAWING {
                    self.views.website_arrived(tab);
                }
                if let Some(t) = self.tabs.get_mut(tab) {
                    t.load_pending = false;
                }
            }
        }
        self.sync_history(tab);
        // The end of the page that was left can still arrive: it says nothing about the move.
        let new_visit = self.history_moves.get(&tab) != Some(&HistoryMove::Loading);
        if !finished || !new_visit {
            let can_go_forward =
                self.tabs.get(tab).is_some_and(|t| t.can_go_forward || !t.forward_stack.is_empty());
            let asked = self.history_moves.remove(&tab);
            if let Some(loading) = asked.filter(|_| !finished).and_then(|m| m.page_started(can_go_forward)) {
                self.history_moves.insert(tab, loading);
            }
        }
        if !finished {
            self.page_questions_end(tab, &display);
            if let Some(t) = self.tabs.get_mut(tab) {
                t.typed = false;
                t.long_lines = None;
                t.stays_awake_until = None;
                t.set_playing_audio(false, Instant::now());
            }
            if self.config.tabs.link_preview {
                let ours = self.views.kind(tab) == Some(ViewKind::Internal);
                self.views.eval_tab(tab, &link_preview::script(self.link_look(), ours));
            }
            self.clear_block_counts(tab);
            self.hide_known_ads(tab, &display);
            self.style_page(tab, &display);
            self.views.darken(tab, &display);
            self.tab_has_saved_passwords.remove(&tab);
            if self.find.tab == Some(tab) {
                self.close_find();
            }
            self.apply_site_zoom(tab, &display, false);
        } else if let Some(t) = self.tabs.get(tab) {
            let url = t.url.clone();
            let title = t.title.clone();
            let scroll = t.scroll;
            if self.views.kind(tab) == Some(ViewKind::Web) {
                self.views.eval_tab_with_result(tab, page_scripts::FILE_PROBE, ScriptKind::PageFile);
            }
            // While an error shows, the tab keeps the address that failed: nothing was visited.
            // Nor when the first load of the tab was stopped or had nothing to show.
            if has_page && is_web(&url) && !self.tab_errors.contains_key(&tab) && !self.engine_errors.contains(&tab) {
                // HTTPS upgrade succeeded cleanly.
                if url.starts_with("https://") {
                    self.https_upgraded.remove(&tab);
                }
                if new_visit {
                    self.stats.record_page_visit(&url);
                }
                self.hide_ads(tab, &url);
                self.notice_page(tab);
                if new_visit && self.storage_policy.allows_history_write() {
                    self.storage.send(Job::RecordVisit { url: url.clone(), title });
                }
                if self.storage_policy.allows_favicon_disk_write() {
                    self.views.eval_tab_with_result(tab, favicons::DISCOVERY_SCRIPT, ScriptKind::Favicon);
                }
                self.style_page(tab, &url); // Some sites throw away the sheets that they don't know.
                if !self.userscripts.is_empty() && self.views.kind(tab) == Some(ViewKind::Web) {
                    // For the page that is there now: a site can have sent the person on by itself.
                    let there = self.views.view(tab).and_then(|v| v.url().ok()).unwrap_or_default();
                    for js in crate::userscripts::scripts(&self.userscripts.rules, &there) {
                        self.views.eval_tab(tab, &js);
                    }
                }
                // Inject hover preloading (0 bytes when Off / Private / Energy Saver).
                if self.views.kind(tab) == Some(ViewKind::Web) {
                    let preload_js = preload::build_hover_preload_script(
                        self.config.performance.preload.mode,
                        self.is_private(),
                        self.energy_saver_active(),
                    );
                    if !preload_js.is_empty() {
                        self.views.eval_tab(tab, &preload_js);
                    }
                }
            }
            if let Some((x, y)) = scroll {
                self.views.eval_tab(tab, &page_scripts::restore_scroll(x, y));
                if let Some(t) = self.tabs.get_mut(tab) {
                    t.scroll = None;
                }
            }
            if !self.leaving.is_warm(tab) && self.tabs.get(tab).is_some_and(|t| !is_new_tab(&t.url)) {
                self.put_away(tab);
            }
        }
        self.mark_changed();
    }

    /// What the system lacks to play videos, while the person wasn't told so beside a video. Never in a
    /// private window, which can't remember that it was said.
    fn lack_of_codecs(&self) -> Option<Missing> {
        if self.is_private() || self.paths.codecs_told_file().exists() {
            return None;
        }
        platform::missing_codecs()
    }

    /// A video of this tab can't play, and its engine lacks the codec: said once in a profile.
    fn on_video_failed(&mut self, tab: TabId) {
        let Some(missing) = self.lack_of_codecs() else { return };
        let Some(address) = self.tabs.get(tab).map(|t| t.url.clone()) else { return };
        // A disk that keeps no mark would bring the panel back with each video.
        if let Err(e) = owner_only::create_file(&self.paths.codecs_told_file()) {
            return tracing::warn!("could not note that the missing codecs were named: {e}");
        }
        tracing::info!("a video needs codecs of the system: {}", missing.command.as_deref().unwrap_or("no command"));
        self.on_question(tab, Question { id: hold(|_| {}), address, ask: Ask::Codecs(missing) });
    }

    /// The page of a tab asks for another tab. `click`: what the engine knows about how the person
    /// clicked; where it can't tell, the page did just before.
    fn on_new_window(&mut self, opener: TabId, url: &str, click: Option<LinkClick>) {
        if id_of_address(url).is_some() {
            return self.extension_opens(Some(opener), url);
        }
        let told = self.link_click.take_if(|(tab, _, at)| *tab == opener && at.elapsed() < CLICK_OPENS_WITHIN);
        let click = told.map(|(_, click, _)| click).or(click);
        let display = protocol::to_display_url(url);
        // Websites may only open websites.
        let ours = self.views.kind(opener) == Some(ViewKind::Internal) && protocol::loads_in_internal_view(&display);
        if !is_web(&display) && !ours {
            // `target="_blank"` with an address for another program (the other engines don't come here with it).
            if let (Some(tab), Some(_)) = (self.tabs.get(opener), outside_address(&display)) {
                let (id, address) = (hold(|_| {}), tab.url.clone());
                self.on_question(opener, Question { id, address, ask: Ask::Outside { url: display, clicked: true } });
            }
            return;
        }
        let placement = match self.config.tabs.placement {
            NewTabPlacement::Next if self.tabs.get(opener).is_some() => Placement::After(opener),
            _ => Placement::End,
        };
        self.open_link(Some(opener), &display, placement, click);
    }

    fn on_tab_signal(&mut self, id: TabId, signal: TabSignal) {
        if self.tabs.get(id).is_none() {
            match signal {
                // The tab closed at once, but its file is wanted.
                TabSignal::DownloadRequested(request) => self.on_download_requested(request),
                TabSignal::Asks(question) => crate::prompts::settle(question.id, Reply::default()),
                _ => {}
            }
            return;
        }
        match signal {
            TabSignal::PlayingAudio(playing) => {
                if let Some(t) = self.tabs.get_mut(id) {
                    t.set_playing_audio(playing, Instant::now());
                }
                self.chrome_dirty = true;
                if self.views.is_put_away(id) {
                    self.put_away(id);
                }
            }
            TabSignal::FullScreen(on) => self.on_page_full_screen(id, on),
            TabSignal::Asks(question) => self.on_question(id, question),
            TabSignal::AddressChanged => {
                if self.views.has_view(id) && !self.tab_errors.contains_key(&id) {
                    self.follow_address(id);
                    self.sync_history(id);
                    self.chrome_dirty = true;
                }
            }
            TabSignal::Blocked { domain, is_tracker, shown } => {
                if let Some(address) = shown.filter(|_| self.config.adblock.cosmetic_hiding) {
                    let (_, boxes) = self.boxes.entry(id).or_insert_with(|| (Instant::now() + HIDE_BOXES_IN, Vec::new()));
                    if boxes.len() < 200 {
                        boxes.push(address);
                    }
                }
                if let Some(t) = self.tabs.get_mut(id) {
                    t.blocked = t.blocked.saturating_add(1);
                }
                *self.blocked_network_by_tab.entry(id).or_insert(0) += 1;
                self.stats.record_ad_blocked(domain.as_deref(), is_tracker);
                if self.tabs.active_id() == Some(id) {
                    self.chrome_dirty = true;
                    if self.overlay.panel == Some(overlay::PanelKind::Shield) {
                        self.overlay.refresh_pending = true;
                    }
                }
            }
            TabSignal::WindowRefused(url) => {
                if let Some(t) = self.tabs.get_mut(id) {
                    t.blocked = t.blocked.saturating_add(1);
                }
                *self.blocked_network_by_tab.entry(id).or_insert(0) += 1;
                self.adblock.record_refused_window();
                if is_web(&url) {
                    self.refused_windows.insert(id, url);
                }
                if self.tabs.active_id() == Some(id) {
                    self.chrome_dirty = true;
                    self.overlay.data_changed(overlay::PanelKind::Shield);
                }
            }
            TabSignal::ContextMenu(info) => {
                self.show_web_context_menu(id, info);
            }
            TabSignal::ZoomStep(step) => {
                let current = self.tabs.get(id).map_or(1.0, |t| t.zoom);
                self.set_tab_zoom(id, zoom::step(current, step), true);
            }
            TabSignal::ZoomChanged(level) => {
                let current = self.tabs.get(id).map_or(1.0, |t| t.zoom);
                if (zoom::clamp(level) - current).abs() > 0.001 {
                    self.set_tab_zoom(id, level, true);
                }
            }
            TabSignal::OpenTab(url) => self.on_new_window(id, &url, None),
            TabSignal::OpenLink { url, click } => self.on_new_window(id, &url, Some(click)),
            TabSignal::PopupOpened => self.note_popup(),
            TabSignal::CloseRequested => self.close_tab(id),
            TabSignal::LoadStarted(load) => {
                // The answer can take long: from now on there is something to stop.
                if load.is_current() && !self.tab_errors.contains_key(&id) {
                    self.tabs.set_loading(id, true);
                    self.chrome_dirty = true;
                }
                if platform::BLOCK_COUNT_PROBE {
                    // Ready by the time the page starts.
                    self.adblock.load();
                }
            }
            TabSignal::LoadReplaced => {
                self.replaced_loads.insert(id);
            }
            TabSignal::EngineErrorPage => {
                self.engine_errors.insert(id);
            }
            TabSignal::BecameDownload => self.leave_download(id),
            TabSignal::NotShown { url, declared } => {
                if crate::files::local_path(&url).is_some() {
                    self.show_navigation_error(id, url, FILE_NOT_SHOWN.to_string());
                } else {
                    let now = Instant::now();
                    self.not_shown.retain(|(_, _, at)| now.duration_since(*at) < SHOWS_WITHIN);
                    self.not_shown.push((url, declared, now));
                }
            }
            TabSignal::NavigationFailed { url, code, load } => {
                self.on_navigation_failed(id, url, code, load);
            }
            TabSignal::DownloadRequested(request) => {
                self.pending_aborts.remove(&id);
                maybe_shrink_map(&mut self.pending_aborts);
                let url = request.url.clone();
                self.on_download_requested(request);
                if !is_web(&url) {
                    // The page made the file itself, and stays as it is.
                    return;
                }
                self.recent_download_tabs.insert(id, (url.clone(), Instant::now()));
                if self.tabs.len() > 1 {
                    let close_blank_dl_tab = self.tabs.get(id).is_some_and(|t| {
                        !t.pinned
                            && t.back_stack.is_empty()
                            && !t.can_go_back
                            && (t.url.is_empty()
                                || t.url == "about:blank"
                                || t.url == url
                                || self.blank_views.contains(&id))
                    });
                    if close_blank_dl_tab {
                        self.close_tab(id);
                    }
                }
                self.leave_download(id);
            }
        }
    }

    /// The tab was opened at a file and never showed a page. Keeping that address would
    /// download the file again whenever the tab wakes up or the session is restored.
    fn leave_download(&mut self, id: TabId) {
        if !self.blank_views.contains(&id) {
            return;
        }
        let only_tab = self.tabs.len() == 1;
        let Some(tab) = self.tabs.get_mut(id) else { return };
        if tab.back_stack.is_empty() && !tab.pinned && !only_tab {
            self.close_tab(id);
        } else {
            let previous = tab.drop_current().unwrap_or_else(|| InternalPage::NewTab.display_url());
            self.load_in_tab_inner(Some(id), &previous, false);
        }
        // The address may be on disk already: a crash now would download the file again.
        self.save_session(Instant::now());
    }

    fn on_navigation_failed(&mut self, id: TabId, url: String, code: String, load: LoadId) {
        if self.tabs.get(id).is_none() {
            return;
        }
        tracing::info!("load failed in tab {id}: {code}{}", if load.is_current() { "" } else { " (replaced, ignored)" });
        if !load.is_current() {
            return;
        }
        let now = Instant::now();
        if should_suppress_download_error(self.recent_download_tabs.get(&id), &code, now) {
            return;
        }
        if self
            .recent_download_tabs
            .get(&id)
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) > Duration::from_secs(4))
        {
            self.recent_download_tabs.remove(&id);
            maybe_shrink_map(&mut self.recent_download_tabs);
        }
        // If an active HTTPS-Only upgrade already transitioned this tab to the
        // HTTPS warning interstitial, do not overwrite it with `gunwale://error`.
        if self.tabs.get(id).is_some_and(|t| protocol::page_of(&t.url) == Some(InternalPage::HttpsWarning)) {
            return;
        }
        // On fast servers (or loopback), WebView2 can emit CONNECTION_ABORTED
        // slightly before WebResourceResponseReceived / DownloadStarting finishes
        // crossing IPC. Wait briefly via a one-shot wake before replacing the tab.
        // The same for a reload that the engine may still start.
        if code == "ERR_CONNECTION_ABORTED" || !load.is_settled() {
            self.pending_aborts.insert(id, (url.clone(), now));
            let proxy = self.proxy.clone();
            let window = self.views.window_id();
            let _ = std::thread::Builder::new().name("gw-abort-grace".into()).spawn(move || {
                std::thread::sleep(Duration::from_millis(220));
                let _ = proxy.send_event(UserEvent::DeferredNavigationAbort { window, tab: id, url, code, load });
            });
            return;
        }
        self.show_navigation_error(id, url, code);
    }

    fn on_deferred_navigation_abort(&mut self, id: TabId, url: String, code: String, load: &LoadId) {
        let matches_pending = self.pending_aborts.get(&id).is_some_and(|(u, _)| u == &url);
        if !matches_pending {
            return;
        }
        self.pending_aborts.remove(&id);
        maybe_shrink_map(&mut self.pending_aborts);
        if self.tabs.get(id).is_none() || !load.is_current() {
            return;
        }
        if should_suppress_download_error(self.recent_download_tabs.get(&id), &code, Instant::now()) {
            return;
        }
        if self.tabs.get(id).is_some_and(|t| protocol::page_of(&t.url) == Some(InternalPage::HttpsWarning)) {
            return;
        }
        self.show_navigation_error(id, url, code);
    }

    fn show_navigation_error(&mut self, id: TabId, url: String, code: String) {
        // Each engine has its own error, or none, for these.
        let url = navigation::without_credentials(&url).into_owned();
        let mut code = if navigation::is_blocked_port(&url) { "ERR_UNSAFE_PORT".to_string() } else { code };
        // The address of a file that the person asked for. A site that sends there is refused as before.
        let failed = matches!(categorize_error_code(&code), "conn" | "redirect");
        if failed && crate::files::local_path(&url).is_some() && self.tabs.get(id).is_some_and(|tab| tab.url == url) {
            code = FILE_NOT_SHOWN.to_string();
        }
        let host = match url.split_once(':') {
            Some((scheme, _)) if code == "ERR_UNKNOWN_URL_SCHEME" => scheme.to_ascii_lowercase(),
            _ if code == FILE_NOT_SHOWN || code == "ERR_IMAGE_DAMAGED" => downloads::file_name_from_url(&url),
            _ => navigation::host_of(&url).unwrap_or_default(),
        };
        let is_ad_redirect = adblock::is_ad_click_url(&url);
        let (category, clean_target_url, clean_target_host) = if is_ad_redirect {
            let target = adblock::extract_clean_redirect_target(&url);
            (
                "ad_redirect".to_string(),
                target.as_ref().map(|t| t.url.clone()),
                target.map(|t| t.host),
            )
        } else {
            (categorize_error_code(&code).to_string(), None, None)
        };
        if let Some((original, upgraded)) = self.https_upgraded.remove(&id)
            && url.starts_with("https://")
            && navigation::host_of(&url) == navigation::host_of(&upgraded)
            && may_open_over_http(&code)
        {
            let original = navigation::without_credentials(&original).into_owned();
            let encoded = utf8_percent_encode(&original, NON_ALPHANUMERIC).to_string();
            self.https_warnings.insert(id, original);
            self.load_in_tab(Some(id), &format!("{}?url={encoded}", InternalPage::HttpsWarning.display_url()));
            return;
        }

        let prev_url = self.tabs.get(id).map(|t| t.url.clone()).unwrap_or_default();
        // An address that only redirected here was never shown: going back to it would fail again.
        if !prev_url.is_empty()
            && prev_url != url
            && protocol::page_of(&prev_url) != Some(InternalPage::Error)
            && let Some(t) = self.tabs.get_mut(id).filter(|t| !t.load_pending)
        {
            t.push_history(&prev_url, &url);
        }

        self.tab_errors.insert(
            id,
            TabErrorInfo {
                url: url.clone(),
                host,
                code,
                category,
                clean_target_url,
                clean_target_host,
                is_ad_redirect,
            },
        );
        self.clear_block_counts(id);
        // Keep the failing URL visible in the omnibox while loading `gunwale://error` internally.
        self.tabs.set_url(id, &url);
        self.tabs.set_loading(id, false);
        if self.full_screen.page() == Some(id) {
            self.leave_page_full_screen(None);
        }
        self.views.destroy_tab_view(id);
        let visible = self.tabs.active_id() == Some(id) || self.tabs.is_in_split(id);
        let error_display = InternalPage::Error.display_url();
        self.create_view(id, &error_display, visible);
        self.tabs.set_loading(id, false);
        if visible {
            self.relayout();
        }
        self.mark_changed();
    }

    fn on_script(&mut self, tab: TabId, kind: ScriptKind, result: &str) {
        match kind {
            ScriptKind::SleepProbe => {
                let probe = page_scripts::parse_sleep_probe(result);
                self.finish_sleep(tab, probe);
            }
            ScriptKind::PageFile => {
                let Some(t) = self.tabs.get_mut(tab) else { return };
                match page_scripts::page_file(result) {
                    PageFile::Text => t.long_lines = Some(false),
                    PageFile::Damaged if !t.loading => {
                        let url = t.url.clone();
                        self.show_navigation_error(tab, url, "ERR_IMAGE_DAMAGED".to_string());
                    }
                    _ => {}
                }
            }
            ScriptKind::Plays => {
                // It may be back, or do something else by now: then this is asked again when that is over.
                let quiet = self.tabs.get(tab).is_some_and(|t| !t.playing_audio && !t.loading && !t.keep_awake);
                if quiet && self.views.is_put_away(tab) {
                    let plays = page_scripts::plays(result);
                    self.views.rest_tab(tab, if plays { Rest::Not } else { Rest::Stopped });
                }
            }
            ScriptKind::ScrollTop => {
                if let Some(y) = page_scripts::parse_scroll_top(result)
                    && let Some(to) = self.tabs.get_mut(tab).and_then(|t| t.clicked_again(y))
                {
                    self.views.eval_tab(tab, &page_scripts::scroll_to(to));
                }
            }
            ScriptKind::Favicon => {
                if !self.storage_policy.allows_favicon_disk_write() {
                    return;
                }
                let Some(page) = self.tabs.get(tab).map(|t| t.url.clone()) else { return };
                let answer = page_scripts::parse_string(result).unwrap_or_default();
                let Some(declared) = favicons::declared_icon(&page, &answer) else { return };
                let (Some(origin), Some(icon_url)) =
                    (favicons::origin_of(&page), favicons::choose_icon_url(&page, declared))
                else {
                    return;
                };
                self.storage.send(Job::CheckFavicon { origin, icon_url });
            }
            ScriptKind::Find => self.on_find_result(tab, result),
            ScriptKind::BlockProbe => self.on_block_probe(tab, result),
            ScriptKind::Hidden => self.on_hidden(tab, result),
            ScriptKind::Unsaved => self.on_unsaved_probe(tab, result),
            ScriptKind::Title => {
                if self.tabs.get(tab).is_some_and(|t| !t.loading && t.title.is_empty())
                    && let Ok(title) = serde_json::from_str::<String>(result)
                {
                    self.on_title(tab, &title);
                }
            }
        }
    }

    /// Keyboard focus to the active page (or the top bar on the New Tab
    /// page, which it draws).
    fn focus_active(&self) {
        match self.tabs.active_id() {
            Some(id) if self.views.has_view(id) => self.views.focus_tab(id),
            _ => self.views.focus_chrome(),
        }
    }

    fn clear_block_counts(&mut self, tab: TabId) {
        if let Some(t) = self.tabs.get_mut(tab) {
            t.blocked = 0;
        }
        self.blocked_urls.remove(&tab);
        self.blocked_network_by_tab.remove(&tab);
        self.blocked_cosmetic_by_tab.remove(&tab);
        self.boxes.remove(&tab);
        self.refused_windows.remove(&tab);
    }

    fn hide_boxes(&mut self, now: Instant) -> Option<Instant> {
        let due: Vec<TabId> = self.boxes.iter().filter(|(_, (at, _))| now >= *at).map(|(tab, _)| *tab).collect();
        for tab in due {
            if let Some((_, addresses)) = self.boxes.remove(&tab).filter(|_| self.views.has_view(tab)) {
                self.views.eval_tab(tab, &page_scripts::hide_boxes(&addresses));
            }
        }
        self.boxes.values().map(|(at, _)| *at).min()
    }

    fn on_hidden(&mut self, tab: TabId, result: &str) {
        let hidden = page_scripts::parse_hidden(result);
        if self.tab_errors.contains_key(&tab) {
            return;
        }
        let Some(t) = self.tabs.get_mut(tab) else { return };
        // The page is asked more than once: only what is new counts.
        let before = self.blocked_cosmetic_by_tab.get(&tab).copied().unwrap_or(0);
        let more = hidden.elements.saturating_sub(before);
        if more > 0 {
            self.blocked_cosmetic_by_tab.insert(tab, hidden.elements);
            t.blocked = t.blocked.saturating_add(more);
            self.adblock.record_cosmetic_hidden(u64::from(more));
            self.stats.record_cosmetic_hidden(u64::from(more));
            if self.tabs.active_id() == Some(tab) {
                self.chrome_dirty = true;
                if self.overlay.panel == Some(overlay::PanelKind::Shield) {
                    self.overlay.refresh_pending = true;
                }
            }
        }
        if hidden.classes.is_empty() && hidden.ids.is_empty() {
            return;
        }
        if self.adblock.wants_names() && !self.adblock.is_ready() {
            // The page is asked again once they are there: the window doesn't wait for them.
            self.unhidden.insert(tab);
            self.adblock.load();
            return;
        }
        let css = self
            .tabs
            .get(tab)
            .filter(|t| is_web(&t.url))
            .and_then(|t| self.adblock.cosmetic_css_for_names(&t.url, &hidden.classes, &hidden.ids));
        if let Some(css) = css {
            let js = page_scripts::hide(Some(&css), Hiding::Names, false);
            self.views.eval_tab_with_result(tab, &js, ScriptKind::Hidden);
        }
    }

    /// The fonts and the styles that the person chose for websites. They go in before the page draws
    /// anything, so that nobody sees it without them.
    fn style_page(&mut self, tab: TabId, url: &str) {
        if !is_web(url) || self.views.kind(tab) != Some(ViewKind::Web) {
            return;
        }
        let look = &self.config.appearance;
        let fonts = web_font_scripts(look.web_font_size, &look.web_fonts, false);
        for js in fonts.into_iter().chain(crate::userscripts::styles(&self.userscripts.rules, url)) {
            self.views.eval_tab(tab, &js);
        }
    }

    /// The websites that are open follow a change of the fonts.
    fn sync_web_fonts(&self) {
        let look = &self.config.appearance;
        let scripts = web_font_scripts(look.web_font_size, &look.web_fonts, true);
        for (id, _) in self.views.awake().filter(|(_, kind)| *kind == ViewKind::Web) {
            scripts.iter().for_each(|js| self.views.eval_tab(id, js));
        }
    }

    /// Before the page draws anything: hide what the rules for its address name. No counting yet.
    fn hide_known_ads(&mut self, tab: TabId, url: &str) {
        self.settling.remove(&tab);
        if !is_web(url) || self.adblock.is_inactive_on(url) {
            return;
        }
        if !self.adblock.is_ready() {
            // They come in a moment, long before the page is complete.
            self.adblock.load();
        } else if let Some(css) = self.adblock.cosmetic_css_for(url) {
            self.views.eval_tab(tab, &page_scripts::hide(Some(&css), Hiding::Page, false));
        }
    }

    /// What the blocker does with a page that has loaded: count what is missing and hide what is left.
    fn hide_ads(&mut self, tab: TabId, url: &str) {
        if self.adblock.is_inactive_on(url) {
            return;
        }
        if !self.adblock.is_ready() {
            // Seldom: they are read while the page starts to load.
            self.unhidden.insert(tab);
            self.adblock.load();
            return;
        }
        self.unhidden.remove(&tab);
        self.probe_blocked(tab);
        // Pure CSS, no scripts of the lists. Counted by the elements it hides, not by the rules.
        let css = self.adblock.cosmetic_css_for(url);
        let look = self.adblock.wants_names();
        if css.is_some() || look {
            let js = page_scripts::hide(css.as_deref(), Hiding::Page, look);
            self.views.eval_tab_with_result(tab, &js, ScriptKind::Hidden);
        }
        self.settle_soon(tab, false);
    }

    /// A page has loaded, or an app shows another one (`visit`): see to it in a moment. Its title and
    /// its ads come by then, and an address that only passes by is no visit.
    fn settle_soon(&mut self, tab: TabId, visit: bool) {
        if visit || self.adblock.wants_names() {
            self.settling.insert(tab, Settling { at: Instant::now() + SETTLES_IN, visit });
        }
    }

    fn settle(&mut self, now: Instant) -> Option<Instant> {
        if self.settling.is_empty() {
            return None;
        }
        let due: Vec<TabId> = self.settling.iter().filter(|(_, s)| now >= s.at).map(|(tab, _)| *tab).collect();
        for tab in due {
            let visit = self.settling.remove(&tab).is_some_and(|s| s.visit);
            let page = self.tabs.get(tab).filter(|t| !t.loading && is_web(&t.url));
            let Some((url, title)) = page.map(|t| (t.url.clone(), t.title.clone())) else { continue };
            if !self.views.has_view(tab) || self.tab_errors.contains_key(&tab) || self.engine_errors.contains(&tab) {
                continue;
            }
            if self.adblock.wants_names() && !self.adblock.is_inactive_on(&url) {
                if self.adblock.is_ready() {
                    let look = page_scripts::hide(None, Hiding::Page, true);
                    self.views.eval_tab_with_result(tab, &look, ScriptKind::Hidden);
                } else {
                    self.unhidden.insert(tab);
                    self.adblock.load();
                }
            }
            if visit {
                self.stats.record_page_visit(&url);
                if self.storage_policy.allows_history_write() {
                    self.storage.send(Job::RecordVisit { url, title });
                }
            }
        }
        self.settling.values().map(|s| s.at).min()
    }

    fn on_adblock_loaded(&mut self) {
        // Reading or compiling the rules leaves a lot behind.
        self.windows.borrow_mut().used(Instant::now());
        if !self.adblock.loaded() {
            return;
        }
        for tab in std::mem::take(&mut self.unhidden) {
            let url = self.tabs.get(tab).filter(|t| !t.loading && is_web(&t.url)).map(|t| t.url.clone());
            if let Some(url) = url.filter(|_| self.views.has_view(tab)) {
                self.hide_ads(tab, &url);
            }
        }
        // Pages that started while the rules were on their way.
        let started = |t: &&tabs::Tab| t.loading && !t.load_pending && is_web(&t.url) && self.views.has_view(t.id);
        let started: Vec<(TabId, String)> =
            self.tabs.tabs().iter().filter(started).map(|t| (t.id, t.url.clone())).collect();
        for (tab, url) in started {
            self.hide_known_ads(tab, &url);
        }
    }

    /// Scan the page for resources the native filter blocked (engines that
    /// block without telling us). Runs at load end and when the shield opens.
    pub(super) fn probe_blocked(&mut self, tab: TabId) {
        if !platform::BLOCK_COUNT_PROBE {
            return;
        }
        let Some(url) = self.tabs.get(tab).map(|t| t.url.clone()) else { return };
        if is_web(&url) && !self.adblock.is_inactive_on(&url) && self.views.has_view(tab) {
            self.views.eval_tab_with_result(tab, page_scripts::BLOCK_PROBE, ScriptKind::BlockProbe);
        }
    }

    fn on_block_probe(&mut self, tab: TabId, result: &str) {
        let Some(page) = self.tabs.get(tab).map(|t| t.url.clone()) else { return };
        if self.adblock.is_inactive_on(&page) {
            return;
        }
        if !self.adblock.is_ready() {
            // The page is asked again once they are there.
            self.unhidden.insert(tab);
            self.adblock.load();
            return;
        }
        let seen = self.blocked_urls.entry(tab).or_default();
        let before = seen.len();
        let mut newly_blocked: Vec<Option<String>> = Vec::new();
        let mut boxes = Vec::new();
        for (url, kind) in page_scripts::parse_block_probe(result) {
            if !seen.contains(&url) && self.adblock.check(&url, &page, kind) {
                newly_blocked.push(navigation::host_of(&url));
                if matches!(kind, ResourceType::Image | ResourceType::Subdocument) {
                    boxes.push(url.clone());
                }
                seen.insert(url);
            }
        }
        if !boxes.is_empty() && self.config.adblock.cosmetic_hiding {
            self.views.eval_tab(tab, &page_scripts::hide_boxes(&boxes));
        }
        if seen.len() == before {
            return;
        }
        let count = u32::try_from(seen.len()).unwrap_or(u32::MAX);
        for dom in newly_blocked {
            self.stats.record_ad_blocked(dom.as_deref(), false);
        }
        if let Some(t) = self.tabs.get_mut(tab) {
            t.blocked = count.saturating_add(self.blocked_cosmetic_by_tab.get(&tab).copied().unwrap_or(0));
        }
        self.blocked_network_by_tab.insert(tab, count);
        if self.tabs.active_id() == Some(tab) {
            self.chrome_dirty = true;
            if self.overlay.panel == Some(overlay::PanelKind::Shield) {
                self.overlay.refresh_pending = true;
            }
        }
    }

    /// What the page of a tab may ask, from the view that it is in and its address.
    fn rights_of(&self, tab: TabId, url: &str) -> Capability {
        Capability::of_view(Source::Tab(tab), url, self.views.kind(tab) == Some(ViewKind::Internal))
    }

    fn on_ipc(&mut self, source: Source, url: &str, body: &str) {
        let cap = match source {
            Source::Tab(tab) => self.rights_of(tab, url),
            Source::Chrome | Source::Overlay => Capability::of_view(source, url, true),
        };
        let token = match source {
            Source::Tab(id) => self.views.token(id),
            Source::Chrome | Source::Overlay => None,
        };
        match ipc::authorize(cap, body, token) {
            Ok(msg) => {
                if msg.is_action() {
                    self.note_action();
                }
                if self.is_private() && !msg.allowed_in_private() {
                    self.refuse_in_private(source, cap, &msg);
                } else {
                    self.dispatch(source, cap, msg);
                }
            }
            Err(reason) => {
                let page = navigation::redact_url_for_log(url);
                tracing::warn!("rejected IPC message from {source:?} ({page}): {reason:?}");
                // A file that was never read must not look imported.
                if let Source::Tab(id) = source
                    && matches!(cap, Capability::Settings | Capability::Passwords)
                    && ipc::is_import(body)
                {
                    let key = if reason == ipc::Denied::TooLarge { "importTooLarge" } else { "importUnreadable" };
                    self.import_failed(id, cap, key);
                }
            }
        }
    }

    fn dispatch(&mut self, source: Source, cap: Capability, msg: IpcMessage) {
        let source_tab = match source {
            Source::Tab(id) => Some(id),
            Source::Chrome | Source::Overlay => None,
        };
        match msg {
            IpcMessage::Ready => match source {
                Source::Chrome => {
                    let first = !std::mem::replace(&mut self.chrome_ready, true);
                    self.chrome_dirty = true;
                    // The first New Tab asked for the address bar before there was one. Not when the
                    // person has gone to another window or program by now.
                    let on_new_tab = self.tabs.active_id().is_some_and(|id| !self.views.has_view(id));
                    if first && on_new_tab && platform::is_active(&self.views.window) {
                        self.focus_address_bar();
                    }
                }
                Source::Tab(id) if cap == Capability::ErrorPage => {
                    self.send_page_state(id, cap);
                }
                Source::Tab(id) if cap == Capability::Stats => {
                    self.send_page_state(id, cap);
                    self.request_stats(self.last_stats_range);
                }
                _ => {}
            },
            IpcMessage::NewTab { url } => {
                let target = url.as_deref().and_then(|u| navigation::resolve_input(u, &self.config.search));
                let place = self.new_tab_place();
                match target {
                    Some(target) => self.open_tab(&target.into_url(), place),
                    None => self.open_new_tab(place),
                };
            }
            IpcMessage::OpenLink { url, shift } => {
                let target = navigation::resolve_input(&url, &self.config.search);
                if let Some(target) = target {
                    let opener = self.tabs.active_id();
                    self.open_link(opener, &target.into_url(), self.new_tab_place(), Some(LinkClick { shift }));
                }
            }
            IpcMessage::NewPrivateWindow => {
                let _ = self.proxy.send_event(UserEvent::OpenPrivateWindow { urls: Vec::new() });
            }
            IpcMessage::OpenUpdateRelease => self.open_update_release(),
            IpcMessage::ShowUpdate => self.show_update(),
            IpcMessage::InstallUpdate => self.install_update(),
            IpcMessage::RestartForUpdate => self.restart_for_update(),
            IpcMessage::UpdateLater => self.leave_update_for_later(),
            IpcMessage::DismissUpdate { version } | IpcMessage::SkipUpdateVersion { version } => {
                self.skip_update_version(&version);
            }
            IpcMessage::WindowMinimize => self.views.minimize(),
            IpcMessage::WindowToggleMaximize => {
                let max = self.views.toggle_maximize();
                self.maximized = max;
                self.sync_titlebar_metrics();
                self.chrome_dirty = true;
            }
            IpcMessage::WindowClose => self.views.close_window(),
            IpcMessage::CloseWindowNow { ask_again } => {
                if !ask_again && !self.is_private() {
                    let mut next = self.config.clone();
                    next.tabs.confirm_close_multiple = false;
                    self.apply_config(next);
                }
                self.exit_requested = true;
            }
            IpcMessage::WindowDrag => self.views.start_drag(),
            IpcMessage::ToggleSidebar => self.shortcut(Shortcut::ToggleSidebar),
            IpcMessage::CapturePage => self.capture_page(),
            IpcMessage::OpenSidebar { on } => {
                self.open_drawer(on);
            }
            IpcMessage::SetSidebarWidth { width } => {
                let mut next = self.config.clone();
                next.appearance.sidebar_width = width.clamp(160, 360);
                self.apply_config(next);
            }
            IpcMessage::CaretRests { on } => platform::rest_caret(on),
            IpcMessage::SetTitlebarMetrics { drag_height, left_reserved, right_reserved } => {
                self.views.set_titlebar_metrics(TitlebarMetrics {
                    drag_height,
                    left_reserved,
                    right_reserved,
                    fullscreen: self.full_screen.is_on(),
                    maximized: self.maximized,
                });
            }
            IpcMessage::SaveNewTabPrefs { prefs } => {
                let mut next = self.config.clone();
                next.new_tab = prefs;
                self.apply_config(next);
            }
            IpcMessage::GetNewTabSummary => {
                if !self.is_private() {
                    self.flush_stats(Instant::now());
                    self.query(QueryTarget::Startup, Query::Totals);
                }
            }
            IpcMessage::SetSearchEngine { engine, url } => {
                let mut next = self.config.clone();
                next.search.engine = engine;
                if engine == SearchEngine::Custom {
                    next.search.custom_url = url;
                }
                self.apply_config(next);
            }
            IpcMessage::SaveNotes { text, known, edit } => self.save_notes(&text, &known, edit),
            IpcMessage::SetNewTabWallpaper { data_url } => {
                self.save_wallpaper_data_url(source_tab.map(|t| (t, cap)), &data_url);
            }
            IpcMessage::ClearNewTabWallpaper => {
                self.clear_wallpaper(source_tab.map(|t| (t, cap)));
            }
            IpcMessage::ActivateTab { id, again: true } => {
                self.views.eval_tab_with_result(id, page_scripts::SCROLL_TOP, ScriptKind::ScrollTop);
            }
            IpcMessage::ActivateTab { id, .. } => {
                if source == Source::Overlay {
                    self.hide_overlay();
                }
                self.activate_tab(id);
            }
            IpcMessage::CloseTab { id } => {
                self.close_tab(id);
                if source == Source::Overlay && self.overlay.panel == Some(overlay::PanelKind::TabSearch) {
                    self.overlay.refresh_pending = true;
                }
            }
            IpcMessage::ReopenClosedTab => self.reopen_closed(),
            IpcMessage::ReopenClosedAt { index } => {
                if let Some(id) = self.tabs.reopen_closed_at(index, Instant::now()) {
                    self.refresh_favicon(id);
                    self.activate_tab(id);
                }
                if source == Source::Overlay {
                    self.hide_overlay();
                }
            }
            IpcMessage::CreateTabGroup { tab_id, name, color } => {
                let pinned = self.config.appearance.auto_pin_tab_groups;
                self.tabs.create_group(&name, color, Some(tab_id), pinned);
                self.mark_changed();
            }
            IpcMessage::RenameTabGroup { id, name } => {
                if self.tabs.rename_group(id, &name) {
                    self.mark_changed();
                }
            }
            IpcMessage::SetTabGroupColor { id, color } => {
                if self.tabs.set_group_color(id, color) {
                    self.mark_changed();
                }
            }
            IpcMessage::ToggleTabGroup { id } => {
                if self.tabs.toggle_group_collapsed(id).is_some() {
                    self.mark_changed();
                }
            }
            IpcMessage::SetTabGroupPinned { id, pinned } => {
                if self.tabs.set_group_pinned(id, pinned) {
                    self.mark_changed();
                }
            }
            IpcMessage::SetTabGroup { tab_id, group_id } => {
                if self.tabs.set_tab_group(tab_id, group_id) {
                    self.mark_changed();
                }
            }
            IpcMessage::MoveTabToGroup { id, group_id, index } => {
                if self.tabs.move_tab_to_group(id, group_id, index) {
                    self.mark_changed();
                }
            }
            IpcMessage::NewTabInGroup { group_id } => {
                if self.tabs.group(group_id).is_some() {
                    let placement =
                        self.tabs.last_index_in_group(group_id).map_or(Placement::End, |i| Placement::At(i + 1));
                    let id = self.open_new_tab(placement);
                    self.tabs.move_tab_to_group(id, Some(group_id), None);
                    self.mark_changed();
                }
            }
            IpcMessage::UngroupTabs { id } => {
                if self.tabs.ungroup(id) {
                    self.mark_changed();
                }
            }
            IpcMessage::CloseTabGroup { id } => self.close_group(id),
            IpcMessage::EnterSplitView { primary, secondary, orientation } => {
                self.enter_split_view(primary, secondary, orientation);
            }
            IpcMessage::ExitSplitView => self.exit_split_view(),
            IpcMessage::SwapSplitView => self.swap_split_view(),
            IpcMessage::SetSplitRatio { ratio } => self.set_split_ratio(ratio),
            IpcMessage::TabHover { id, x, y } => self.show_tab_hover(id, x, y),
            IpcMessage::TabHoverEnd => self.hide_tab_hover(),
            IpcMessage::SearchTabs { query } => self.search_tabs(query),
            IpcMessage::PickDownloadFolder => {
                if let Some(id) = source_tab {
                    self.pick_download_folder(id, cap);
                }
            }
            IpcMessage::SetAutostart { enabled } => {
                if let Some(id) = source_tab {
                    self.set_autostart(id, cap, enabled);
                }
            }
            IpcMessage::UseOpenPagesForStartup => {
                if let Some(id) = source_tab {
                    self.use_open_pages_for_startup(id, cap);
                }
            }
            IpcMessage::GetPowerStatus => {
                if let Some(id) = source_tab {
                    self.send_power_status(id, cap);
                }
            }
            IpcMessage::CheckUpdatesChannel { channel } => self.check_updates_channel(channel),
            IpcMessage::VaultList => {
                if let Some(id) = source_tab {
                    self.vault_list(id, cap);
                }
            }
            IpcMessage::VaultSavePassword { entry } => {
                if let Some(id) = source_tab {
                    self.vault_save_password(id, cap, entry);
                }
            }
            IpcMessage::VaultDeletePassword { id: entry_id } => {
                if let Some(id) = source_tab {
                    self.vault_delete_password(id, cap, entry_id);
                }
            }
            IpcMessage::VaultClearPasswords { confirm } => {
                if let Some(id) = source_tab {
                    self.vault_clear_passwords(id, cap, &confirm);
                }
            }
            IpcMessage::VaultExportPasswordsCsv => {
                if let Some(id) = source_tab {
                    self.vault_export_passwords_csv(id, cap);
                }
            }
            IpcMessage::VaultImportPasswordsCsv { csv } => {
                if let Some(id) = source_tab {
                    self.vault_import_passwords_csv(id, cap, &csv);
                }
            }
            IpcMessage::VaultSavePayment { entry } => {
                if let Some(id) = source_tab {
                    self.vault_save_payment(id, cap, entry);
                }
            }
            IpcMessage::VaultDeletePayment { id: entry_id } => {
                if let Some(id) = source_tab {
                    self.vault_delete_payment(id, cap, entry_id);
                }
            }
            IpcMessage::VaultSaveContact { entry } => {
                if let Some(id) = source_tab {
                    self.vault_save_contact(id, cap, entry);
                }
            }
            IpcMessage::VaultDeleteContact { id: entry_id } => {
                if let Some(id) = source_tab {
                    self.vault_delete_contact(id, cap, entry_id);
                }
            }
            IpcMessage::VaultSaveDocument { entry } => {
                if let Some(id) = source_tab {
                    self.vault_save_document(id, cap, entry);
                }
            }
            IpcMessage::VaultDeleteDocument { id: entry_id } => {
                if let Some(id) = source_tab {
                    self.vault_delete_document(id, cap, entry_id);
                }
            }
            IpcMessage::VaultWipeAll { confirm } => {
                if let Some(id) = source_tab {
                    self.vault_wipe_all(id, cap, &confirm);
                }
            }
            IpcMessage::VaultSecret { kind, id, copy } => {
                if let Some(tab) = source_tab {
                    self.vault_secret(tab, cap, kind, id, copy);
                }
            }
            IpcMessage::TabContextMenu { id, x, y } => self.show_tab_menu(id, x, y),
            IpcMessage::TabGroupContextMenu { group_id, x, y } => self.show_tab_group_menu(group_id, x, y),
            IpcMessage::NewTabContextMenu { x, y } => self.show_new_tab_menu(x, y),
            IpcMessage::ToolbarContextMenu { bookmark: Some(url), x, y, .. } => self.show_bookmark_menu(url, x, y),
            IpcMessage::BookmarksMenu { folder, from, x, y } => self.show_bookmarks_menu(folder, from, x, y),
            IpcMessage::ToolbarContextMenu { more, x, y, .. } if !more.is_empty() => self.show_more_menu(&more, x, y),
            IpcMessage::ToolbarContextMenu { button, x, y, .. } => self.show_toolbar_menu(button.as_deref(), x, y),
            IpcMessage::ContextMenuAction { action, tab_id, group_id, value, url } => {
                self.handle_context_menu_action(&action, tab_id, group_id, value, url);
            }
            IpcMessage::LoginEvent { kind, origin, username, password, .. } => {
                if let Some(id) = source_tab {
                    self.handle_login_event(id, &kind, &origin, username, password);
                }
            }
            IpcMessage::PasswordPromptAction { action, origin, username, password, entry_id } => {
                self.handle_password_prompt_action(&action, &origin, username, password, entry_id);
            }
            IpcMessage::PromptAnswer { id, yes, remember, stop, text, password } => {
                self.answer_question(id, Reply { yes, remember, text, password }, stop);
            }
            IpcMessage::VideoFailed { token } => {
                if let Some(id) = source_tab.filter(|&id| self.views.verify_tab_token(id, &token)) {
                    self.on_video_failed(id);
                }
            }
            IpcMessage::AskHandler { scheme, url, token } => {
                if let Some(id) = source_tab.filter(|&id| self.views.verify_tab_token(id, &token)) {
                    self.on_handler_asked(id, scheme, url);
                }
            }
            IpcMessage::StoreAsks { act, id, token } => {
                if let Some(tab) = source_tab.filter(|&tab| self.views.verify_tab_token(tab, &token)) {
                    self.on_store_asks(tab, act, &id);
                }
            }
            IpcMessage::GetSiteAnswers => {
                if let Some(id) = source_tab {
                    self.send_site_answers(id, cap);
                }
            }
            IpcMessage::ForgetSiteAnswer { origin, name } => self.forget_site_answer(origin, name),
            IpcMessage::UninstallApp { delete_data } => {
                self.uninstall_app(source_tab.map(|t| (t, cap)), delete_data);
            }
            IpcMessage::GetStats { range } => {
                self.request_stats(StatsRange::parse(&range));
            }
            IpcMessage::GetMemory => {
                if let Some(tab) = source_tab {
                    self.measure_memory(tab);
                }
            }
            IpcMessage::ResetStats { confirm } => {
                if confirm {
                    self.reset_stats();
                }
            }
            IpcMessage::TabAction { id, action } => self.tab_action(id, action),
            IpcMessage::Back => self.go_back(),
            IpcMessage::Forward => self.go_forward(),
            IpcMessage::Reload => self.reload(),
            IpcMessage::Stop => self.stop_loading(),
            IpcMessage::Home => self.go_home(),
            IpcMessage::RecordShortcut { on } => keys::record(on),
            IpcMessage::OpenSettings => self.open_internal(InternalPage::Settings),
            IpcMessage::MainMenu { x, y, keyboard, button } => self.show_main_menu(x, y, keyboard, button),
            IpcMessage::ToggleDarkSites => self.toggle_dark_sites(),
            IpcMessage::SleepInactiveTabs => {
                self.sleep_inactive_now();
                if let Some(id) = source_tab {
                    self.send_page_state(id, cap);
                }
            }
            IpcMessage::FocusStrip => self.views.focus_chrome(),
            IpcMessage::FocusPage => {
                self.hide_overlay();
                self.focus_active();
            }
            IpcMessage::TabDrag { id, step, outside, x, y } => {
                let window = self.window_id();
                let _ = self.proxy.send_event(UserEvent::TabDrag { window, tab: id, step, outside, grab: (x, y) });
            }
            IpcMessage::TabDropHere { index, group_id } => {
                let window = self.window_id();
                let _ = self.proxy.send_event(UserEvent::TabDropHere { window, index, group: group_id });
            }
            IpcMessage::MoveTab { id, index } => {
                if self.tabs.move_tab(id, index) {
                    self.mark_changed();
                }
            }
            IpcMessage::Suggest { text, x, y, width, inline } => self.suggest(text, x, y, width, inline),
            IpcMessage::SaveDraft { id, field, text } => self.tabs.set_draft(id, field, text.as_deref()),
            IpcMessage::NewTabShown { id } => {
                if platform::SHOWS_BEFORE_DRAWING {
                    self.on_tab_drawn(id);
                } else if self.tabs.active_id() == Some(id) {
                    self.finish_leaving();
                }
            }
            IpcMessage::PageDrawn { token } => {
                if let Some(id) = source_tab.filter(|&id| self.views.verify_tab_token(id, &token)) {
                    self.on_tab_drawn(id);
                }
            }
            IpcMessage::PageUsed { token } => {
                if let Some(id) = source_tab.filter(|&id| self.views.verify_tab_token(id, &token)) {
                    self.note_page_use(id);
                }
            }
            IpcMessage::PagePressed { token } => {
                if source_tab.is_some_and(|id| self.views.verify_tab_token(id, &token)) {
                    self.close_menu_on_press();
                }
            }
            IpcMessage::Pressed => self.close_menu_on_press(),
            IpcMessage::PageTyped { token } => {
                if let Some(id) = source_tab.filter(|&id| self.views.verify_tab_token(id, &token)) {
                    if let Some(tab) = self.tabs.get_mut(id) {
                        tab.typed = true;
                    }
                    self.note_page_use(id);
                }
            }
            IpcMessage::LinkClicked { token, shift } => {
                if let Some(id) = source_tab.filter(|&id| self.views.verify_tab_token(id, &token)) {
                    self.link_click = Some((id, LinkClick { shift }, Instant::now()));
                }
            }
            IpcMessage::SuggestSelect { index } => {
                self.views.eval_overlay(&format!("window.ov && window.ov.select({index});"));
            }
            IpcMessage::OpenPanel { panel, x, y } => self.open_panel(panel, x, y),
            IpcMessage::PrepareOverlay => self.prepare_overlay(),
            IpcMessage::ZoomReset => self.zoom_active(0),
            IpcMessage::SaveQuickLinks { links } => {
                if !self.is_private() {
                    let mut next = self.config.clone();
                    next.quick_links = links;
                    self.apply_config(next);
                }
            }
            // Only a name can follow the `#`, whoever sent it.
            IpcMessage::OpenPage { page, section }
                if !section.is_empty() && section.bytes().all(|b| b.is_ascii_lowercase()) =>
            {
                self.open_internal_with_hash(page.page(), &section);
            }
            IpcMessage::OpenPage { page, .. } => self.open_internal(page.page()),
            IpcMessage::Navigate { input } => {
                let from_chrome_ui = matches!(source, Source::Chrome | Source::Overlay);
                if from_chrome_ui {
                    self.hide_overlay();
                    self.views.eval_chrome("window.mb && window.mb.blurAddress();");
                }
                let tab = source_tab.or(self.tabs.active_id());
                let current = tab.and_then(|id| self.tabs.get(id)).map(|t| t.url.clone()).unwrap_or_default();
                if from_chrome_ui && let Some(id) = tab {
                    self.drop_drafts(id, true);
                }
                self.navigate(tab, navigation::whole_address(&input, &current));
                if from_chrome_ui && let Some(id) = self.tabs.active_id() {
                    self.views.focus_tab(id);
                }
            }
            IpcMessage::CloseOverlay { focus } => {
                self.close_overlay_from_ipc(focus);
            }
            IpcMessage::OverlayReady => self.overlay_ready(),
            IpcMessage::OverlaySize { height } => self.overlay_size(height),
            IpcMessage::Find { text, forward } => self.find_text(text, forward),
            IpcMessage::FindClose => {
                self.close_find();
                if let Some(id) = self.tabs.active_id() {
                    self.views.focus_tab(id);
                }
            }
            IpcMessage::SaveBookmark { url, title, address } => self.save_bookmark(&url, &title, address.as_deref()),
            IpcMessage::RemoveBookmark { url } => {
                self.remove_bookmark(&url);
                if source == Source::Overlay {
                    self.hide_overlay();
                }
            }
            IpcMessage::Workspace { act, name } => self.on_workspace(act, &name),
            IpcMessage::Profile { act, id, name } => self.on_profile(act, id.as_deref(), &name),
            IpcMessage::WebApp { act, site, name } => self.on_web_app(act, &site, &name),
            IpcMessage::Extension { act, id, mark } => self.on_extension_act(act, &id, &mark),
            IpcMessage::SetSitePaused { paused } => self.set_site_paused(paused),
            IpcMessage::SetBlocker { enabled } => self.set_blocker_enabled(enabled),
            IpcMessage::SetSiteException { pause_adblock, allow_fingerprinting, allow_webgl, allow_http } => {
                self.set_site_exception(pause_adblock, allow_fingerprinting, allow_webgl, allow_http);
            }
            IpcMessage::ReloadWithoutProtections => self.reload_without_protections(),
            IpcMessage::OpenRefusedWindow => {
                if let Some((id, url)) = self.tabs.active_id().and_then(|id| Some((id, self.refused_windows.remove(&id)?))) {
                    self.hide_overlay();
                    self.on_new_window(id, &url, None);
                }
            }
            IpcMessage::Shortcut { action, .. } => self.shortcut(action),
            IpcMessage::GetState => {
                if let Some(id) = source_tab {
                    self.send_page_state(id, cap);
                }
            }
            IpcMessage::SaveConfig { config, edit } => {
                self.apply_config(*config);
                if let Some(id) = source_tab {
                    let mut state = self.page_state(id, cap);
                    state["edit"] = edit.into();
                    self.send_to_page(id, cap, &state);
                }
            }
            IpcMessage::ResetConfig => {
                self.stay_out_of_startup();
                self.apply_config(self.config.as_it_came());
                if let Some(id) = source_tab {
                    self.send_page_state(id, cap);
                }
            }
            IpcMessage::TimeMachine { n, ask } => self.on_ask(source_tab, cap, n, ask),
            IpcMessage::ClearBrowsingData {
                history,
                cache,
                cookies,
                downloads,
                favicons,
                site_prefs,
                forms,
                snapshots,
                range,
            } => {
                self.clear_browsing_data(
                    source_tab.map(|t| (t, cap)),
                    history,
                    cache,
                    cookies,
                    downloads,
                    favicons,
                    site_prefs,
                    forms,
                    snapshots,
                    range,
                );
            }
            IpcMessage::DeleteAllBookmarks { confirm } => {
                self.delete_all_bookmarks(source_tab.map(|t| (t, cap)), &confirm);
            }
            IpcMessage::FactoryReset { confirm } => {
                self.factory_reset(source_tab.map(|t| (t, cap)), &confirm);
            }
            IpcMessage::DetectBrowsers => {
                if let Some(id) = source_tab {
                    self.detect_browsers(id, cap);
                }
            }
            IpcMessage::PreviewBrowser { browser_id, history_range } => {
                if let Some(id) = source_tab {
                    self.preview_browser(id, cap, &browser_id, history_range);
                }
            }
            IpcMessage::ImportFromBrowser {
                browser_id,
                bookmarks,
                preserve_folders,
                history,
                history_range,
                quick_links,
                search_engines,
                tabs,
                duplicate_policy,
            } => {
                if let Some(id) = source_tab {
                    self.import_from_browser(
                        id,
                        cap,
                        &browser_id,
                        ImportOptions {
                            bookmarks,
                            preserve_folders,
                            history,
                            history_range,
                            quick_links,
                            search_engines,
                            tabs,
                            duplicate_policy,
                        },
                    );
                }
            }
            IpcMessage::GetLatestImportBatch => {
                if let Some(id) = source_tab {
                    self.request_latest_import_batch(id, cap);
                }
            }
            IpcMessage::UndoImportBatch { batch_id } => {
                if let Some(id) = source_tab {
                    self.undo_import_batch(id, cap, &batch_id);
                }
            }
            IpcMessage::UpdateAdblockLists => self.check_lists(true),
            IpcMessage::GetDefaultBrowser => {
                if let Some(id) = source_tab {
                    self.ask_default_browser(id, cap, false);
                }
            }
            IpcMessage::MakeDefaultBrowser => {
                if let Some(tab) = source_tab {
                    let (proxy, window) = (self.proxy.clone(), self.views.window_id());
                    platform::make_default_browser(move |done| {
                        let _ = proxy.send_event(UserEvent::DefaultBrowserAsked { window, tab, cap, done });
                    });
                }
            }
            IpcMessage::GetVideoPackages => {
                if let Some(id) = source_tab {
                    let missing = platform::missing_codecs();
                    if let Some(command) = missing.as_ref().and_then(|missing| missing.command.as_deref()) {
                        // `packaging/linux/try_codecs.sh` runs this very command.
                        tracing::info!("the system lacks codecs for videos: {command}");
                    }
                    let answer = serde_json::json!({ "type": "videoPackages", "missing": missing });
                    self.send_to_page(id, cap, &answer);
                }
            }
            IpcMessage::CopyVideoCommand => {
                if let Some(command) = platform::missing_codecs().and_then(|missing| missing.command) {
                    self.copy_text_to_clipboard(&command);
                }
            }
            IpcMessage::SetShortcutIcons => {
                if self.gives_shortcut_icons() {
                    self.give_shortcut_icons();
                }
            }
            IpcMessage::CompleteOnboarding => {
                let mut next = self.config.clone();
                next.onboarding_completed = true;
                self.apply_config(next);
                if let Some(id) = source_tab {
                    self.load_in_tab_inner(Some(id), &InternalPage::NewTab.display_url(), false);
                }
            }
            IpcMessage::ExportBookmarksHtml => {
                if let Some(id) = source_tab {
                    self.export_bookmarks_html(id, cap);
                }
            }
            IpcMessage::ImportBookmarksHtml { html } => {
                if let Some(id) = source_tab {
                    self.import_bookmarks_html(id, cap, &html);
                }
            }
            IpcMessage::ExportTheme { theme } => {
                if let Some(id) = source_tab {
                    self.export_theme(id, cap, &theme);
                }
            }
            IpcMessage::ExportPortableConfig => {
                if let Some(id) = source_tab {
                    self.export_portable_config(id, cap);
                }
            }
            IpcMessage::PreviewImport { json, whole } => {
                if let Some(id) = source_tab {
                    self.preview_import(id, cap, &json, whole);
                }
            }
            IpcMessage::AnswerImport { number, accept } => {
                if let Some(id) = source_tab {
                    self.answer_import(id, cap, number, accept);
                }
            }
            IpcMessage::ExportCustomization => {
                if let Some(id) = source_tab {
                    self.export_customization(id, cap);
                }
            }
            IpcMessage::ResetAppearance => {
                let mut next = self.config.clone();
                next.reset_appearance();
                self.apply_config(next);
                if let Some(id) = source_tab {
                    self.send_page_state(id, cap);
                }
            }
            IpcMessage::GetUserscripts => {
                if let Some(id) = source_tab {
                    self.send_userscripts(id, cap);
                }
            }
            IpcMessage::SaveUserscripts { rules } => {
                if let Some(id) = source_tab {
                    self.save_userscripts(id, cap, rules);
                }
            }
            IpcMessage::CheckForUpdates => self.start_update_check(true),
            IpcMessage::SetMemorySaver { enabled } => {
                if self.config.performance.memory_saver != enabled {
                    self.config.performance.memory_saver = enabled;
                    self.save_config();
                    self.chrome_dirty = true;
                }
                for tab_id in self.tabs_showing(InternalPage::About) {
                    self.send_page_state(tab_id, Capability::About);
                }
                for tab_id in self.tabs_showing(InternalPage::Settings) {
                    self.send_page_state(tab_id, Capability::Settings);
                }
            }
            IpcMessage::HttpsWarningAction { action, url } => {
                let Some(id) = source_tab else { return };
                if action != HttpsWarningAction::Back && self.https_warnings.get(&id) != Some(&url) {
                    // The page of an earlier start, or one that nobody was sent to. Asking for the address again
                    // brings the warning when it is due.
                    if is_web(&url) {
                        self.load_in_tab(Some(id), &url);
                    }
                    return;
                }
                match action {
                    HttpsWarningAction::Back => {
                        self.go_back();
                        if self.tabs.get(id).is_some_and(|t| protocol::page_of(&t.url) == Some(InternalPage::HttpsWarning))
                        {
                            self.load_in_tab(Some(id), &InternalPage::NewTab.display_url());
                        }
                    }
                    HttpsWarningAction::ContinueOnce => {
                        if url.starts_with("http://")
                            && let Some(host) = navigation::host_of(&url)
                        {
                            self.temp_http_allowed.insert(host);
                            self.load_in_tab(Some(id), &url);
                        }
                    }
                    HttpsWarningAction::AllowSite => {
                        if url.starts_with("http://")
                            && let Some(host) = navigation::host_of(&url)
                        {
                            let mut next = self.config.clone();
                            let mut ex = next.privacy.exception_for(&host);
                            ex.allow_http = true;
                            next.privacy.set_site_exception(&host, ex);
                            self.apply_config(next);
                            self.load_in_tab(Some(id), &url);
                        }
                    }
                }
            }
            IpcMessage::ErrorPageAction { action } => {
                let Some(id) = source_tab else { return };
                let info = self.tab_errors.get(&id).cloned();
                match action.as_str() {
                    "retry" => {
                        if let Some(info) = info {
                            self.load_in_tab_inner(Some(id), &info.url, false);
                        }
                    }
                    "back" => {
                        let prev = self.tabs.get_mut(id).and_then(|t| t.pop_back());
                        if let Some(prev_url) = prev {
                            self.load_in_tab_inner(Some(id), &prev_url, false);
                            self.chrome_dirty = true;
                        } else {
                            self.load_in_tab_inner(Some(id), &InternalPage::NewTab.display_url(), false);
                        }
                    }
                    "openCleanTarget" => {
                        if let Some(target) = info.and_then(|i| i.clean_target_url)
                            && is_web(&target)
                        {
                            self.load_in_tab(Some(id), &target);
                        }
                    }
                    "allowOnce" => {
                        if let Some(info) = info {
                            if !info.host.is_empty() {
                                self.adblock.allow_once_host(&info.host);
                            }
                            self.load_in_tab_inner(Some(id), &info.url, false);
                        }
                    }
                    "runDiagnostics" => {
                        let (url, host) = info
                            .map(|i| (i.url, i.host))
                            .unwrap_or_default();
                        self.run_error_diagnostics(id, url, host);
                    }
                    "openFile" | "revealFile" => {
                        if let Some(path) = info.filter(|i| i.code == FILE_NOT_SHOWN).and_then(|i| crate::files::local_path(&i.url)) {
                            let runs = crate::files::look_at(&path).is_none_or(|kind| kind == crate::files::Kind::Program);
                            if runs || action == "revealFile" {
                                platform::reveal_path(&path);
                            } else {
                                platform::open_path(&path);
                            }
                        }
                    }
                    "openNetworkSettings" => {
                        let ok = self.open_network_settings();
                        self.send_to_page(
                            id,
                            Capability::ErrorPage,
                            &serde_json::json!({ "type": "networkSettingsOpened", "ok": ok }),
                        );
                    }
                    _ => {}
                }
            }
            IpcMessage::GetHistory { query, offset } => {
                if let Some(id) = source_tab {
                    if self.is_private() {
                        self.send_to_page(
                            id,
                            cap,
                            &serde_json::json!({ "type": "history", "query": query, "offset": offset, "entries": [], "more": false }),
                        );
                    } else {
                        self.query(
                            QueryTarget::Page(id, cap),
                            Query::History { text: query, limit: pages::HISTORY_PAGE, offset },
                        );
                    }
                }
            }
            IpcMessage::DeleteHistory { url } => {
                if self.storage_policy.allows_history_write() {
                    self.delete_history(url);
                }
            }
            IpcMessage::GetBookmarks { query } => {
                if let Some(id) = source_tab {
                    if self.is_private() {
                        self.send_to_page(
                            id,
                            cap,
                            &serde_json::json!({ "type": "bookmarks", "items": [], "folders": [] }),
                        );
                    } else {
                        self.query(QueryTarget::Page(id, cap), Query::Bookmarks { text: query });
                    }
                }
            }
            IpcMessage::GetBookmarkFolders => {
                if let Some(id) = source_tab {
                    self.get_bookmark_folders(id, cap);
                }
            }
            IpcMessage::CreateBookmarkFolder { name, parent_id } => self.create_bookmark_folder(&name, parent_id),
            IpcMessage::RenameBookmarkFolder { id, name } => self.rename_bookmark_folder(id, &name),
            IpcMessage::DeleteBookmarkFolder { id } => self.delete_bookmark_folder(id),
            IpcMessage::MoveBookmarkToFolder { url, folder_id } => self.move_bookmark_to_folder(&url, folder_id),
            IpcMessage::PlaceBookmark { url, next_to, after } => {
                self.storage.send(Job::PlaceBookmark { url, next_to, after });
            }
            IpcMessage::RenameBookmark { url, title, address } => {
                let error = self.rename_bookmark(&url, &title, address.as_deref()).err();
                if let Some(id) = source_tab {
                    self.send_to_page(id, cap, &serde_json::json!({ "type": "bookmarkEdited", "error": error }));
                }
            }
            IpcMessage::GetDownloads => {
                if let Some(id) = source_tab {
                    if self.is_private() {
                        let items: Vec<serde_json::Value> =
                            self.downloads.borrow().items().iter().map(|d| pages::download_json(d, &self.config.language)).collect();
                        self.send_to_page(id, cap, &serde_json::json!({ "type": "downloads", "items": items }));
                    } else {
                        self.query(QueryTarget::Page(id, cap), Query::Downloads { limit: pages::DOWNLOADS_PAGE });
                    }
                }
            }
            IpcMessage::OpenDownload { id } => self.open_download(&id, false),
            IpcMessage::ShowDownload { id } => self.open_download(&id, true),
            IpcMessage::RemoveDownload { id } => self.remove_download(&id),
            IpcMessage::PauseDownload { id } => self.pause_download(&id),
            IpcMessage::ResumeDownload { id } => self.resume_download(&id),
            IpcMessage::CancelDownload { id } => self.cancel_download(&id),
            IpcMessage::KeepDownload { id } => self.keep_download(&id),
            IpcMessage::ToggleOpenWhenDone { id } => self.toggle_open_when_done(&id),
            IpcMessage::RetryDownload { id } => self.retry_download(&id),
            IpcMessage::OpenDownloadsFolder => self.open_downloads_folder(),
            IpcMessage::PauseAllDownloads => self.pause_all_downloads(),
            IpcMessage::ClearDownloads => self.clear_downloads(),
        }
    }

    // ------------------------------------------------------------------
    // Native Gunwale Context Menus (reuses the single overlay WebView)
    // ------------------------------------------------------------------

    fn workspaces_row(&self) -> serde_json::Value {
        let lang = self.config.language.as_str();
        serde_json::json!({
            "label": i18n::t(lang, "contextMenu.workspaces"),
            "action": "workspaces",
            "shortcut": keys::label(Shortcut::OpenWorkspaces, lang),
        })
    }

    fn show_tab_menu(&mut self, id: TabId, x: f64, y: f64) {
        let Some(tab) = self.tabs.get(id) else { return };
        let lang = self.config.language.as_str();
        let is_active = self.tabs.active_id() == Some(id);
        let can_sleep =
            !is_active && tab.state == TabState::Background && !is_new_tab(&tab.url) && !self.tabs.is_in_split(id);
        let has_others = !self.tabs.others_to_close(id).is_empty();
        let has_right = !self.tabs.tabs_to_right_to_close(id).is_empty();
        let has_web_view = self.views.kind(id) == Some(ViewKind::Web);
        let has_view = self.views.has_view(id);
        let in_group = tab.group_id.is_some();
        let can_split = self.fits_in_split(id) && self.split_partner(id).is_some();
        let can_bookmark = is_web(&tab.url) && !self.is_private();
        let can_copy_url = !tab.url.is_empty() && !is_new_tab(&tab.url);
        let can_reopen = self.tabs.closed_count() > 0;
        let tab_url = tab.url.clone();
        let tab_pinned = tab.pinned;
        let tab_muted = tab.muted;
        let tab_keeps_awake = tab.keep_awake;

        let mut items: Vec<serde_json::Value> = Vec::new();
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.newTabRight"),
            "action": "newTabRight",
            "tabId": id,
        }));
        if !tab_pinned {
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.addToNewGroup"),
                "action": "addToNewGroup",
                "tabId": id,
            }));
            if !self.tabs.groups().is_empty() {
                let default_group_name = i18n::t(lang, "tabs.groupDefaultName");
                let group_sub: Vec<serde_json::Value> = self
                    .tabs
                    .groups()
                    .iter()
                    .map(|g| {
                        let label = if g.name.trim().is_empty() { default_group_name.as_str() } else { g.name.as_str() };
                        serde_json::json!({
                            "label": label,
                            "action": "addToGroup",
                            "tabId": id,
                            "groupId": g.id,
                            "color": group_color_hex(g.color),
                        })
                    })
                    .collect();
                items.push(serde_json::json!({
                    "label": i18n::t(lang, "contextMenu.addToGroup"),
                    "submenu": group_sub,
                }));
            }
        }
        if in_group {
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.removeFromGroup"),
                "action": "removeFromGroup",
                "tabId": id,
            }));
        }
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.openInSplit"),
            "action": "openInSplit",
            "tabId": id,
            "disabled": !can_split,
        }));
        if self.gives_tab(id) {
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.moveToNewWindow"),
                "action": "moveToNewWindow",
                "tabId": id,
                "disabled": self.is_all_there_is(id),
            }));
        }
        items.push(serde_json::json!({ "type": "separator" }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.reloadTab"),
            "action": "reloadTab",
            "tabId": id,
            "disabled": !has_view,
        }));
        if platform::CAN_MUTE {
            items.push(serde_json::json!({
                "label": i18n::t(lang, if tab_muted { "contextMenu.unmuteTab" } else { "contextMenu.muteTab" }),
                "action": "toggleMute",
                "tabId": id,
                "disabled": !(has_web_view || tab_muted),
            }));
        }
        items.push(serde_json::json!({
            "label": i18n::t(lang, if tab_pinned { "contextMenu.unpinTab" } else { "contextMenu.pinTab" }),
            "action": "togglePin",
            "tabId": id,
        }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, if tab_keeps_awake { "contextMenu.letTabSleep" } else { "contextMenu.keepTabAwake" }),
            "action": "toggleKeepAwake",
            "tabId": id,
            // A New Tab page has nothing to keep awake, unless the mark came along from another page.
            "disabled": is_new_tab(&tab_url) && !tab_keeps_awake,
        }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.sleepTab"),
            "action": "sleepTab",
            "tabId": id,
            "disabled": !can_sleep,
        }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.duplicateTab"),
            "action": "duplicateTab",
            "tabId": id,
        }));
        items.push(serde_json::json!({ "type": "separator" }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.bookmarkTab"),
            "action": "bookmarkTab",
            "tabId": id,
            "disabled": !can_bookmark,
        }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.copyUrl"),
            "action": "copyUrl",
            "tabId": id,
            "url": tab_url,
            "disabled": !can_copy_url,
        }));
        items.push(serde_json::json!({ "type": "separator" }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.closeTab"),
            "action": "closeTab",
            "tabId": id,
            "shortcut": keys::label(Shortcut::CloseTab, lang),
        }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.closeOtherTabs"),
            "action": "closeOtherTabs",
            "tabId": id,
            "disabled": !has_others,
        }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.closeTabsRight"),
            "action": "closeTabsRight",
            "tabId": id,
            "disabled": !has_right,
        }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.reopenClosedTab"),
            "action": "reopenClosedTab",
            "shortcut": keys::label(Shortcut::ReopenClosedTab, lang),
            "disabled": !can_reopen,
        }));
        if !self.is_private() {
            items.push(serde_json::json!({ "type": "separator" }));
            items.push(self.workspaces_row());
            items.extend(self.profiles_row());
            items.extend(self.web_apps_row().map(|mut row| {
                row["tabId"] = id.into();
                row
            }));
        }

        self.show_context_menu(x, y, serde_json::Value::Array(items));
    }

    fn show_tab_group_menu(&mut self, group_id: TabGroupId, x: f64, y: f64) {
        if self.tabs.group(group_id).is_none() {
            return;
        }
        let lang = self.config.language.as_str();
        let colors: Vec<serde_json::Value> = TabGroupColor::ALL
            .into_iter()
            .map(|c| {
                serde_json::json!({
                    "label": i18n::t(lang, &format!("overlay.colors.{}", c.as_str())),
                    "action": "groupColor",
                    "groupId": group_id,
                    "value": c.as_str(),
                    "color": group_color_hex(c),
                })
            })
            .collect();
        let items = serde_json::json!([
            {
                "label": i18n::t(lang, "contextMenu.groupNewTab"),
                "action": "groupNewTab",
                "groupId": group_id,
            },
            {
                "label": i18n::t(lang, "contextMenu.groupRename"),
                "action": "groupRename",
                "groupId": group_id,
            },
            {
                "label": i18n::t(lang, "contextMenu.groupColor"),
                "submenu": colors,
            },
            { "type": "separator" },
            {
                "label": i18n::t(lang, "contextMenu.groupUngroup"),
                "action": "groupUngroup",
                "groupId": group_id,
            },
            {
                "label": i18n::t(lang, "contextMenu.groupClose"),
                "action": "groupClose",
                "groupId": group_id,
                "danger": true,
            },
        ]);
        self.show_context_menu(x, y, items);
    }

    fn show_web_context_menu(&mut self, tab_id: TabId, info: WebContextMenuInfo) {
        let Some(tab) = self.tabs.get(tab_id) else {
            platform::close_page_menu();
            return;
        };
        let lang = self.config.language.as_str();
        let tab_url = tab.url.clone();
        let can_back = tab.can_go_back || !tab.back_stack.is_empty();
        let can_forward = tab.can_go_forward || !tab.forward_stack.is_empty();
        let is_web_page = is_web(&tab_url) && !self.tab_errors.contains_key(&tab_id);

        let mut items: Vec<serde_json::Value> = Vec::new();
        if let Some(link) = info.link_url.as_deref().filter(|u| !u.is_empty()) {
            let link_web = is_web(link);
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.openLinkNewTab"),
                "action": "openLinkNewTab",
                "url": link,
                "disabled": !link_web,
            }));
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.openLinkPrivate"),
                "action": "openLinkPrivate",
                "url": link,
                "disabled": !link_web,
            }));
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.openLinkSplit"),
                "action": "openLinkSplit",
                "url": link,
                "disabled": !link_web,
            }));
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.copyLink"),
                "action": "copyLink",
                "url": link,
            }));
            items.push(serde_json::json!({ "type": "separator" }));
        }

        if let Some(img) = info.image_url.as_deref().filter(|u| !u.is_empty()) {
            items.extend(image_menu(lang, img, info.can_copy_image));
            items.push(serde_json::json!({ "type": "separator" }));
        }

        if let Some(sel) = info.selection_text.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if !info.is_editable {
                items.push(serde_json::json!({
                    "label": i18n::t(lang, "contextMenu.copy"),
                    "action": "copy",
                    "value": selection_to_copy(sel),
                    "shortcut": keys::editing('C', lang),
                }));
            }
            let preview = truncate_selection_preview(sel, 28);
            let search_label = i18n::t(lang, "contextMenu.searchWith")
                .replace("{text}", &preview)
                .replace("{engine}", &self.config.search.engine_name());
            items.push(serde_json::json!({
                "label": search_label,
                "action": "searchSelection",
                "value": sel.chars().take(LONGEST_SEARCH).collect::<String>(),
            }));
            items.push(serde_json::json!({ "type": "separator" }));
        }

        if info.is_editable {
            let has_sel = info.selection_text.as_deref().is_some_and(|s| !s.is_empty());
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.undo"),
                "action": "undo",
                "shortcut": keys::editing('Z', lang),
            }));
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.cut"),
                "action": "cut",
                "shortcut": keys::editing('X', lang),
                "disabled": !has_sel,
            }));
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.copy"),
                "action": "copy",
                "value": selection_to_copy(info.selection_text.as_deref().unwrap_or("")),
                "shortcut": keys::editing('C', lang),
                "disabled": !has_sel,
            }));
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.paste"),
                "action": "paste",
                "shortcut": keys::editing('V', lang),
            }));
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.selectAll"),
                "action": "selectAll",
                "shortcut": keys::editing('A', lang),
            }));
            items.push(serde_json::json!({ "type": "separator" }));
        }

        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.back"),
            "action": "back",
            "shortcut": keys::label(Shortcut::Back, lang),
            "disabled": !can_back,
        }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.forward"),
            "action": "forward",
            "shortcut": keys::label(Shortcut::Forward, lang),
            "disabled": !can_forward,
        }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.reload"),
            "action": "reload",
            "shortcut": keys::label(Shortcut::Reload, lang),
        }));
        items.push(serde_json::json!({ "type": "separator" }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.savePageAs"),
            "action": "savePageAs",
            "url": tab_url,
            "disabled": !is_web_page,
        }));
        if is_web_page && !self.is_private() {
            if self.config.time_machine.enabled {
                items.push(serde_json::json!({
                    "label": i18n::t(lang, "contextMenu.saveSnapshot"),
                    "action": "saveSnapshot",
                    "shortcut": keys::label(Shortcut::SaveSnapshot, lang),
                }));
            }
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.showSnapshots"),
                "action": "showSnapshots",
            }));
        }
        if let Some(long) = self.tabs.get(tab_id).and_then(|tab| tab.long_lines) {
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.wrapLines"),
                "icon": if long { "" } else { "check" },
                "action": "wrapLines",
            }));
        }
        if self.config.dark_sites.on && is_web_page {
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.darkenSite"),
                "icon": if self.config.dark_sites.covers(&tab_url) { "check" } else { "" },
                "action": "darkenSite",
            }));
        }
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.print"),
            "action": "print",
            "shortcut": keys::label(Shortcut::Print, lang),
        }));
        items.push(serde_json::json!({ "type": "separator" }));
        if platform::VIEW_SOURCE {
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.viewSource"),
                "action": "viewSource",
                "url": tab_url,
                "disabled": !is_web_page,
            }));
        }
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.inspect"),
            "action": "inspect",
            "disabled": !is_web_page,
        }));

        let (ox, oy) = self.views.tab_origin(tab_id, self.layout());
        self.show_context_menu(ox + info.x, oy + info.y, serde_json::Value::Array(items));
    }

    fn show_new_tab_menu(&mut self, x: f64, y: f64) {
        let lang = self.config.language.as_str();
        let can_reopen = self.tabs.closed_count() > 0;
        let mut items = serde_json::json!([
            {
                "label": i18n::t(lang, "contextMenu.customizeNewTab"),
                "action": "customizeNewTab",
            },
            {
                "label": i18n::t(lang, "contextMenu.newTab"),
                "action": "newTab",
                "shortcut": keys::label(Shortcut::NewTab, lang),
            },
            {
                "label": i18n::t(lang, "contextMenu.reopenClosedTab"),
                "action": "reopenClosedTab",
                "shortcut": keys::label(Shortcut::ReopenClosedTab, lang),
                "disabled": !can_reopen,
            },
            { "type": "separator" },
            {
                "label": i18n::t(lang, "contextMenu.statistics"),
                "action": "openStats",
            },
            {
                "label": i18n::t(lang, "contextMenu.settings"),
                "action": "openSettings",
                "shortcut": keys::label(Shortcut::OpenSettings, lang),
            },
        ]);
        if let Some(rows) = items.as_array_mut().filter(|_| !self.is_private()) {
            rows.insert(3, self.workspaces_row());
            if let Some(row) = self.profiles_row() {
                rows.insert(4, row);
            }
        }
        self.show_context_menu(x, y, items);
    }

    /// The buttons of the toolbar that have no room, under the last one. A hidden button isn't there.
    fn show_more_menu(&mut self, buttons: &[ipc::NoRoom], x: f64, y: f64) {
        if self.menu_closed_now(overlay::MORE_MENU) {
            return;
        }
        let lang = self.config.language.as_str();
        let mut items: Vec<_> = buttons
            .iter()
            .filter_map(|button| match button {
                ipc::NoRoom::Extension { extension } => self.extension_row(extension),
                ipc::NoRoom::Button { button, off } => {
                    let label = match button.as_str() {
                        "extensions" | "forward" => format!("chrome.{button}"),
                        key => TOOLBAR_MENU_BUTTONS.iter().find(|(k, _)| *k == key)?.1.to_string(),
                    };
                    let mut row = serde_json::json!({
                        "label": i18n::t(lang, &label),
                        "icon": more_icon(button),
                        "action": "pressButton",
                        "value": button,
                        "disabled": off,
                    });
                    if button == "darkSites" {
                        row["checked"] = serde_json::json!(self.config.dark_sites.on);
                    }
                    Some(row)
                }
            })
            .collect();
        items.push(serde_json::json!({ "type": "separator" }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.customizeToolbar"),
            "icon": "settings",
            "action": "customizeToolbar",
        }));
        self.show_context_menu(x, y, serde_json::Value::Array(items));
    }

    fn show_toolbar_menu(&mut self, button: Option<&str>, x: f64, y: f64) {
        let lang = self.config.language.as_str();
        let tb = &self.config.appearance.toolbar_buttons;
        let mut items: Vec<serde_json::Value> = Vec::new();

        if let Some(key) = button
            && let Some((_, label_key)) = TOOLBAR_MENU_BUTTONS.iter().find(|(k, _)| *k == key)
        {
            let btn_label = i18n::t(lang, label_key);
            items.push(serde_json::json!({
                "label": i18n::t(lang, "contextMenu.hideFromToolbar").replace("{name}", &btn_label),
                "icon": "eyeOff",
                "action": "hideToolbarButton",
                "value": key,
            }));
            items.push(serde_json::json!({ "type": "separator" }));
        }

        let submenu: Vec<serde_json::Value> = TOOLBAR_MENU_BUTTONS
            .iter()
            .filter(|(key, _)| offers_toolbar_button(key, self.config.time_machine.enabled))
            .filter_map(|(key, label_key)| {
                let enabled = toolbar_button_get(tb, key)?;
                Some(serde_json::json!({
                    "label": i18n::t(lang, label_key),
                    "icon": if enabled { "check" } else { "" },
                    "action": "toggleToolbarButton",
                    "value": key,
                    "checked": enabled,
                }))
            })
            .collect();

        items.push(serde_json::json!({
            "type": "submenu",
            "label": i18n::t(lang, "contextMenu.toolbarButtons"),
            "icon": "settings",
            "submenu": submenu,
        }));
        items.push(serde_json::json!({ "type": "separator" }));
        items.push(serde_json::json!({
            "label": i18n::t(lang, "contextMenu.customizeToolbar"),
            "icon": "settings",
            "action": "customizeToolbar",
        }));

        self.show_context_menu(x, y, serde_json::Value::Array(items));
    }

    pub(super) fn copy_text_to_clipboard(&self, text: &str) {
        if !platform::copy_text(&self.views.window, text) {
            tracing::warn!("could not write to the clipboard");
        }
    }

    fn handle_context_menu_action(
        &mut self,
        action: &str,
        tab_id: Option<TabId>,
        group_id: Option<TabGroupId>,
        value: Option<String>,
        url: Option<String>,
    ) {
        // These change what the menu shows: it stays open.
        match action {
            "bookmarksMenu" => return self.change_bookmarks_menu(value.and_then(|id| id.parse().ok()), url),
            "mainBookmarks" => return self.change_bookmarks_menu(None, None),
            "mainMenu" => return self.fill_main_menu(),
            "zoomIn" => return self.menu_zoom(1),
            "zoomOut" => return self.menu_zoom(-1),
            "zoomReset" => return self.menu_zoom(0),
            _ => {}
        }
        // The engine acts when the menu it is waiting for closes.
        if action == "copyImage"
            && let Some(tab) = self.tabs.active()
            && let Some(view) = self.views.view(tab.id)
            && let Some(image) = url.as_deref()
        {
            platform::copy_image(view, image, &tab.url);
        }
        let pasted = action == "paste"
            && self.tabs.active_id().and_then(|id| self.views.view(id)).is_some_and(platform::paste_from_menu);
        self.hide_overlay();
        // The menu had the keyboard: give it back before the action, which may move it elsewhere.
        self.focus_active();
        match action {
            "saveSnapshot" => self.save_active_tab(true),
            "showSnapshots" => self.show_in_machine(None, false),
            "workspaces" => self.show_workspaces(false),
            "profiles" => self.show_profiles(None),
            "webApps" => {
                self.select_tab(tab_id);
                self.show_web_apps(false);
            }
            "newTabRight" => {
                let placement = tab_id.map_or(Placement::AfterActive, Placement::After);
                self.open_new_tab(placement);
                self.focus_address_bar();
            }
            "newTab" => {
                self.open_new_tab(self.new_tab_place());
                self.focus_address_bar();
            }
            "addToNewGroup" => {
                if let Some(id) = tab_id {
                    self.tab_action(id, TabAction::AddToNewGroup);
                }
            }
            "addToGroup" => {
                if let (Some(tid), Some(gid)) = (tab_id, group_id)
                    && self.tabs.move_tab_to_group(tid, Some(gid), None)
                {
                    self.mark_changed();
                }
            }
            "removeFromGroup" => {
                if let Some(id) = tab_id {
                    self.tab_action(id, TabAction::RemoveFromGroup);
                }
            }
            "openInSplit" => {
                if let Some(id) = tab_id {
                    self.tab_action(id, TabAction::OpenInSplit);
                }
            }
            "moveToNewWindow" => {
                if let Some(tab) = tab_id.filter(|&id| self.gives_tab(id)) {
                    let _ = self.proxy.send_event(UserEvent::TabLeaves { window: self.window_id(), tab });
                }
            }
            "reloadTab" => {
                if let Some(id) = tab_id {
                    if self.tabs.active_id() == Some(id) {
                        self.reload();
                    } else {
                        self.reload_view(id);
                    }
                }
            }
            "toggleMute" => {
                if let Some(id) = tab_id {
                    self.tab_action(id, TabAction::ToggleMute);
                }
            }
            "togglePin" => {
                if let Some(id) = tab_id {
                    self.tab_action(id, TabAction::TogglePin);
                }
            }
            "toggleKeepAwake" => {
                if let Some(id) = tab_id {
                    self.tab_action(id, TabAction::ToggleKeepAwake);
                }
            }
            "sleepTab" => {
                if let Some(id) = tab_id {
                    self.tab_action(id, TabAction::Sleep);
                }
            }
            "duplicateTab" => {
                if let Some(id) = tab_id {
                    self.tab_action(id, TabAction::Duplicate);
                }
            }
            "bookmarkTab" => {
                if !self.is_private()
                    && let Some(id) = tab_id
                    && let Some((u, title)) =
                        self.tabs.get(id).filter(|t| is_web(&t.url)).map(|t| (t.url.clone(), t.title.clone()))
                {
                    let label = if title.trim().is_empty() { u.clone() } else { title };
                    self.add_bookmark(&u, &label);
                }
            }
            "editBookmark" => self.edit_bookmark(),
            "removeBookmark" => {
                if let Some(u) = url {
                    self.remove_bookmark(&u);
                }
            }
            "moveBookmark" => {
                if let Some(u) = url {
                    self.move_bookmark_to_folder(&u, value.and_then(|id| id.parse().ok()));
                }
            }
            "manageBookmarks" => self.open_internal(InternalPage::Bookmarks),
            "newBookmarkFolder" => {
                let inside = value.and_then(|id| id.parse::<i64>().ok()).map_or(String::new(), |id| format!("={id}"));
                self.open_internal_with_hash(InternalPage::Bookmarks, &format!("new-folder{inside}"));
            }
            "copyUrl" | "copyLink" | "copyImageUrl" => {
                let target = url.or_else(|| tab_id.and_then(|id| self.tabs.get(id)).map(|t| t.url.clone()));
                if let Some(text) = target.filter(|s| !s.is_empty()) {
                    self.copy_text_to_clipboard(&text);
                }
            }
            "closeTab" => {
                if let Some(id) = tab_id {
                    self.close_tab(id);
                }
            }
            "closeOtherTabs" => {
                if let Some(id) = tab_id {
                    self.tab_action(id, TabAction::CloseOthers);
                }
            }
            "closeTabsRight" => {
                if let Some(id) = tab_id {
                    self.close_tabs(self.tabs.tabs_to_right_to_close(id));
                }
            }
            "reopenClosedTab" => self.reopen_closed(),
            "groupNewTab" => {
                if let Some(gid) = group_id
                    && self.tabs.group(gid).is_some()
                {
                    let placement =
                        self.tabs.last_index_in_group(gid).map_or(Placement::End, |i| Placement::At(i + 1));
                    let id = self.open_new_tab(placement);
                    self.tabs.move_tab_to_group(id, Some(gid), None);
                    self.mark_changed();
                }
            }
            "groupRename" => {
                if let Some(gid) = group_id {
                    self.views.focus_chrome();
                    self.views.eval_chrome(&format!(
                        "window.mb && window.mb.renameGroup && window.mb.renameGroup({gid});"
                    ));
                }
            }
            "groupColor" => {
                if let (Some(gid), Some(col_str)) = (group_id, value.as_deref())
                    && let Some(color) = TabGroupColor::parse(col_str)
                    && self.tabs.set_group_color(gid, color)
                {
                    self.mark_changed();
                }
            }
            "groupUngroup" => {
                if let Some(gid) = group_id
                    && self.tabs.ungroup(gid)
                {
                    self.mark_changed();
                }
            }
            "groupClose" => {
                if let Some(gid) = group_id {
                    self.close_group(gid);
                }
            }
            "openLinkNewTab" | "openImageNewTab" => {
                if let (Some(target), Some(page)) = (url.filter(|u| is_web(u)), self.tabs.active_id()) {
                    self.open_link(Some(page), &target, Placement::After(page), Some(LinkClick { shift: false }));
                }
            }
            "openLinkPrivate" => {
                if let Some(target) = url.filter(|u| is_web(u)) {
                    let _ = self.proxy.send_event(UserEvent::OpenPrivateWindow { urls: vec![target] });
                }
            }
            "openLinkSplit" => {
                if let Some(target) = url.filter(|u| is_web(u)) {
                    let primary = self.tabs.active_id();
                    let secondary = self.open_tab(&target, Placement::AfterActive);
                    if let Some(p) = primary
                        && p != secondary
                    {
                        self.enter_split_view(p, secondary, SplitOrientation::Horizontal);
                    }
                }
            }
            "saveImageAs" | "savePageAs" => {
                let target = url.or_else(|| self.tabs.active().map(|t| t.url.clone()));
                if let Some(target_url) = target.filter(|u| is_web(u)) {
                    let mut suggested = downloads::file_name_from_url(&target_url);
                    if action == "savePageAs" && !suggested.contains('.') {
                        suggested = format!("{suggested}.html");
                    }
                    let referer = self.tabs.active().filter(|t| is_web(&t.url)).map(|t| t.url.clone());
                    self.save_from_menu(PendingDownload {
                        url: target_url,
                        referer,
                        not_a_page: action != "savePageAs" && downloads::is_no_page(&suggested),
                        suggested_name: suggested,
                        ..Default::default()
                    });
                }
            }
            "copy" => {
                if let Some(sel) = value.filter(|s| !s.is_empty()) {
                    self.copy_text_to_clipboard(&sel);
                } else if let Some(id) = self.tabs.active_id() {
                    self.views.edit(id, "Copy", "try{document.execCommand('copy');}catch(_){}");
                }
            }
            "searchSelection" => {
                if let Some(q) = value.map(|v| v.trim().to_string()).filter(|s| !s.is_empty()) {
                    let search_url = navigation::search_url(&self.config.search, &q);
                    self.stats.record_search(&search_stats_name(&self.config.search, ""));
                    self.open_tab(&search_url, Placement::AfterActive);
                }
            }
            "undo" => {
                if let Some(id) = self.tabs.active_id() {
                    self.views.edit(id, "Undo", "try{document.execCommand('undo');}catch(_){}");
                }
            }
            "cut" => {
                if let Some(id) = self.tabs.active_id() {
                    self.views.edit(id, "Cut", "try{document.execCommand('cut');}catch(_){}");
                }
            }
            "paste" if pasted => {}
            "paste" => {
                if let Some(id) = self.tabs.active_id() {
                    self.views.edit(
                        id,
                        "Paste",
                        "(function(){try{if(document.execCommand('paste'))return;if(navigator.clipboard&&navigator.clipboard.readText){navigator.clipboard.readText().then(function(t){var el=document.activeElement;if(!el)return;if('value' in el&&typeof el.selectionStart==='number'){var s=el.selectionStart,e=el.selectionEnd;el.setRangeText(t,s,e,'end');el.dispatchEvent(new Event('input',{bubbles:true}));}else{document.execCommand('insertText',false,t);}}).catch(function(){});}}catch(_){}})();",
                    );
                }
            }
            "selectAll" => {
                if let Some(id) = self.tabs.active_id() {
                    self.views.edit(id, "SelectAll", "try{document.execCommand('selectAll');}catch(_){}");
                }
            }
            "back" => self.go_back(),
            "forward" => self.go_forward(),
            "reload" => self.reload(),
            "print" => {
                if let Some(id) = self.tabs.active_id() {
                    self.views.print(id);
                }
            }
            "viewSource" => {
                let target = url.or_else(|| self.tabs.active().map(|t| t.url.clone()));
                if let Some(target_url) = target.filter(|u| is_web(u)) {
                    self.open_tab(&format!("{}{target_url}", navigation::SOURCE_OF), Placement::AfterActive);
                }
            }
            "inspect" => {
                if let Some(id) = self.tabs.active_id() {
                    self.views.open_devtools(id);
                }
            }
            "customizeNewTab" => {
                self.views.eval_chrome("window.mb && window.mb.openNtpCustomize();");
            }
            "openStats" => self.open_internal(InternalPage::Stats),
            "openSettings" => self.open_internal(InternalPage::Settings),
            "command" => {
                if let Some(command) = value.as_deref().and_then(Shortcut::named) {
                    self.shortcut(command);
                }
            }
            "openExtensions" => self.show_extensions(),
            "openAbout" => self.open_internal(InternalPage::About),
            "pressButton" => {
                if let Some(key) = value {
                    self.views.eval_chrome(&format!("window.mb && window.mb.pressButton({});", serde_json::json!(key)));
                }
            }
            "useExtension" => {
                if let Some(id) = value {
                    self.on_extension_act(ipc::ExtensionAct::Use, &id, "");
                }
            }
            "hideToolbarButton" => {
                if let Some(key) = value.as_deref() {
                    let mut next = self.config.clone();
                    if let Some(flag) = toolbar_button_mut(&mut next.appearance.toolbar_buttons, key) {
                        *flag = false;
                        self.apply_config(next);
                    }
                }
            }
            "toggleToolbarButton" => {
                if let Some(key) = value.as_deref() {
                    let mut next = self.config.clone();
                    if let Some(flag) = toolbar_button_mut(&mut next.appearance.toolbar_buttons, key) {
                        *flag = !*flag;
                        self.apply_config(next);
                    }
                }
            }
            "darkenSite" => {
                if let Some(url) = self.tabs.active().map(|tab| tab.url.clone()) {
                    let mut next = self.config.clone();
                    next.dark_sites.toggle(&url);
                    self.apply_config(next);
                }
            }
            "wrapLines" => {
                let long = self.tabs.active_id().and_then(|id| self.tabs.get_mut(id)).and_then(|tab| {
                    let long = tab.long_lines.as_mut()?;
                    *long = !*long;
                    Some((tab.id, *long))
                });
                if let Some((id, long)) = long {
                    let lines = if long { "long" } else { "" };
                    self.views.eval_tab(id, &format!("document.documentElement.dataset.lines = \"{lines}\";"));
                }
            }
            "customizeToolbar" => self.open_internal_with_hash(InternalPage::Settings, "toolbar"),
            _ => {}
        }
    }

    // ------------------------------------------------------------------
    // Smart Login Popup & Autofill
    // ------------------------------------------------------------------

    fn handle_login_event(
        &mut self,
        tab_id: TabId,
        kind: &str,
        origin: &str,
        username: String,
        password: String,
    ) {
        if self.is_private() {
            return;
        }
        let Some(norm_origin) = autofill::normalize_origin(origin) else { return };
        let Some(tab_url) = self.tabs.get(tab_id).map(|t| t.url.clone()) else { return };
        if !autofill::origin_matches(&norm_origin, &tab_url) {
            return;
        }
        let host = navigation::host_of(&norm_origin).unwrap_or_else(|| norm_origin.clone());

        match kind {
            "formDetected" => {
                if !self.config.autofill.passwords_enabled {
                    return;
                }
                let matches = self.vault_passwords_for_origin(&norm_origin);
                let changed = if matches.is_empty() {
                    self.tab_has_saved_passwords.remove(&tab_id)
                } else {
                    self.tab_has_saved_passwords.insert(tab_id)
                };
                if changed {
                    self.chrome_dirty = true;
                }
                if !self.config.autofill.fill_only_on_click
                    && self.tabs.active_id() == Some(tab_id)
                    && let [login] = matches.as_slice()
                {
                    self.views.eval_tab(tab_id, &build_autofill_script(login, false));
                }
            }
            "fieldFocused" => {
                if !self.config.autofill.passwords_enabled || self.tabs.active_id() != Some(tab_id) {
                    return;
                }
                if matches!(
                    self.overlay.panel,
                    Some(overlay::PanelKind::PasswordPrompt | overlay::PanelKind::PasswordAutofill)
                ) {
                    return;
                }
                let matches = self.vault_passwords_for_origin(&norm_origin);
                if matches.is_empty() {
                    return;
                }
                if self.tab_has_saved_passwords.insert(tab_id) {
                    self.chrome_dirty = true;
                }
                let entries: Vec<serde_json::Value> = matches
                    .into_iter()
                    .map(|e| serde_json::json!({ "id": e.id, "username": e.username }))
                    .collect();
                self.show_password_autofill(None, &host, &norm_origin, entries);
            }
            "submitted" => {
                if !self.config.autofill.offer_save_passwords
                    || password.is_empty()
                    || self.tabs.active_id() != Some(tab_id)
                {
                    return;
                }
                if self
                    .config
                    .autofill
                    .never_save_origins
                    .iter()
                    .any(|o| o.eq_ignore_ascii_case(&norm_origin))
                {
                    return;
                }
                let existing = self.vault_passwords_for_origin(&norm_origin);
                if existing.iter().any(|e| e.username == username && e.password == password) {
                    return;
                }
                let is_update = existing.iter().any(|e| e.username == username);
                self.show_password_prompt(is_update, &host, &norm_origin, &username, &password);
            }
            _ => {}
        }
    }

    pub(super) fn open_password_autofill_panel(&mut self, anchor: Option<(f64, f64)>) {
        if self.is_private() {
            return;
        }
        let Some(active_url) = self.tabs.active().filter(|t| is_web(&t.url)).map(|t| t.url.clone()) else {
            return;
        };
        let Some(norm_origin) = autofill::normalize_origin(&active_url) else { return };
        let host = navigation::host_of(&norm_origin).unwrap_or_else(|| norm_origin.clone());
        let matches = self.vault_passwords_for_origin(&norm_origin);
        let entries: Vec<serde_json::Value> =
            matches.into_iter().map(|e| serde_json::json!({ "id": e.id, "username": e.username })).collect();
        self.show_password_autofill(anchor, &host, &norm_origin, entries);
    }

    fn handle_password_prompt_action(
        &mut self,
        action: &str,
        origin: &str,
        username: String,
        password: String,
        entry_id: Option<i64>,
    ) {
        if self.is_private() {
            self.hide_overlay();
            return;
        }
        match action {
            "save" => {
                if let Some(origin) = autofill::normalize_origin(origin)
                    && !password.is_empty()
                {
                    self.save_login(PasswordEntry { origin, username, password, ..Default::default() });
                }
                self.hide_overlay();
            }
            "notNow" => {
                self.hide_overlay();
            }
            "never" => {
                if let Some(norm_origin) = autofill::normalize_origin(origin) {
                    let mut next = self.config.clone();
                    if !next.autofill.never_save_origins.iter().any(|o| o.eq_ignore_ascii_case(&norm_origin)) {
                        next.autofill.never_save_origins.push(norm_origin);
                        self.apply_config(next);
                    }
                }
                self.hide_overlay();
            }
            "fill" => {
                if let Some(eid) = entry_id
                    && let Some(active_id) = self.tabs.active_id()
                    && let Some(active_url) = self.tabs.get(active_id).map(|t| t.url.clone())
                {
                    let found = self
                        .vault_passwords_for_origin(&active_url)
                        .into_iter()
                        .find(|e| e.id == eid && autofill::origin_matches(&e.origin, &active_url));
                    if let Some(entry) = found {
                        self.views.eval_tab(active_id, &build_autofill_script(&entry, true));
                    }
                }
                self.hide_overlay();
            }
            "manage" => {
                self.hide_overlay();
                self.open_internal(InternalPage::Passwords);
            }
            _ => {
                self.hide_overlay();
            }
        }
    }

    /// Save the login of the page's form, over the one saved for the same user name.
    pub(super) fn save_login(&mut self, mut entry: PasswordEntry) {
        if let Err(e) = self.ensure_vault() {
            tracing::warn!("could not open the vault to save a login: {e}");
            if self.keyring_request == KeyringRequest::Asking {
                self.login_to_save = Some(entry);
            }
            return;
        }
        entry.id = self
            .vault_passwords_for_origin(&entry.origin)
            .into_iter()
            .find(|e| e.username == entry.username)
            .map_or(0, |e| e.id);
        if let Err(e) = self.ensure_vault().and_then(|vault| vault.save_password(&entry)) {
            tracing::warn!("could not save login credential: {e}");
        } else if let Some(active_id) = self.tabs.active_id()
            && self.tabs.get(active_id).is_some_and(|t| autofill::origin_matches(&entry.origin, &t.url))
        {
            self.tab_has_saved_passwords.insert(active_id);
            self.chrome_dirty = true;
        }
    }

    // ------------------------------------------------------------------
    // Local Statistics Flush / Query / Reset
    // ------------------------------------------------------------------

    fn record_energy_elapsed(&mut self, now: Instant) {
        let elapsed = now.saturating_duration_since(self.last_energy_tick).as_secs();
        if elapsed > 0 {
            if self.energy_saver_active() {
                self.stats.record_energy_saver_secs(elapsed);
            }
            self.last_energy_tick = now;
        }
    }

    fn flush_stats(&mut self, now: Instant) {
        self.last_stats_flush = now;
        if self.is_private() {
            return;
        }
        if let Some(delta) = self.stats.take_delta() {
            self.storage.send(Job::FlushStats(delta));
        }
    }

    pub(super) fn request_stats(&mut self, range: StatsRange) {
        self.last_stats_range = range;
        if self.is_private() {
            let snap = crate::stats::StatsSnapshot { range, ..Default::default() };
            self.on_stats_loaded(snap);
            return;
        }
        let now = Instant::now();
        self.record_energy_elapsed(now);
        self.flush_stats(now);
        self.storage.send(Job::QueryStats { range });
    }

    fn reset_stats(&mut self) {
        self.stats = StatsRecorder::new(self.is_private());
        self.last_stats_flush = Instant::now();
        self.last_energy_tick = Instant::now();
        if self.is_private() {
            self.on_stats_reset();
            return;
        }
        self.storage.send(Job::ResetStats);
    }

    // ------------------------------------------------------------------
    // Preferences
    // ------------------------------------------------------------------

    /// What the person chose. What the browser keeps there for itself stays as it is.
    /// The switch of the toolbar: the same choice as the one in Settings, for every website.
    fn toggle_dark_sites(&mut self) {
        let mut next = self.config.clone();
        next.dark_sites.on = !next.dark_sites.on;
        self.apply_config(next);
        self.settings_pages_follow();
    }

    fn apply_config(&mut self, mut next: Config) {
        next.updates = self.config.updates.accept_choices(&next.updates);
        next.adblock = self.config.adblock.accept_choices(&next.adblock);
        self.take_config(next, true);
    }

    /// `own`: changed in this window, which saves them. Otherwise another window did.
    fn take_config(&mut self, mut next: Config, own: bool) {
        next.new_tab.has_wallpaper = !self.is_private() && self.paths.wallpaper().exists();
        if self.is_private() {
            // They are the same in every window.
            next.shortcuts = self.config.shortcuts.clone();
        }
        next.sanitize();
        // While it follows the system it is told about every change.
        if next.appearance.follows_system() && !self.config.appearance.follows_system() {
            self.system_dark = platform::system_prefers_dark();
        }
        let relayout = next.appearance.chrome_height() != self.config.appearance.chrome_height()
            || next.appearance.layout != self.config.appearance.layout
            || next.appearance.sidebar_width_px() != self.config.appearance.sidebar_width_px()
            || next.appearance.bookmarks_bar_mode != self.config.appearance.bookmarks_bar_mode;
        let theme_changed = next.appearance != self.config.appearance
            || next.performance.energy_saver != self.config.performance.energy_saver;
        let lang_changed = next.language != self.config.language;
        let keys_changed = next.shortcuts != self.config.shortcuts;
        let filters_changed = next.adblock.rule_key_differs(&self.config.adblock)
            || next.privacy.paused_sites != self.config.privacy.paused_sites;
        let notes_turned_on = next.new_tab.show_notes && !self.config.new_tab.show_notes;
        let tier = next.adblock.tier;
        let lists_choice = |blocker: &adblock::AdBlockConfig| (blocker.tier, blocker.enabled, blocker.auto_update_lists);
        let lists_choice_changed = lists_choice(&next.adblock) != lists_choice(&self.config.adblock);
        self.adblock.set_cache_path(self.paths.filters_dir().join(adblock::tier_snapshot_filename(tier)));
        self.adblock.set_override_rules_path(self.paths.filters_dir().join(adblock::tier_rules_filename(tier)));
        self.adblock.configure(&next.adblock, &next.privacy.paused_sites);
        let video_script = |c: &Config| video_ads::script(self.video_mark, &c.adblock, &c.privacy.paused_sites);
        let video_ads = video_script(&next);
        if video_ads != video_script(&self.config) {
            let change = video_ads::change(self.video_mark, &next.adblock, &next.privacy.paused_sites);
            self.views.change_video_ads(&video_ads, &change);
        }
        if !next.privacy.toggles_match(&self.config.privacy) {
            let websites = self.tabs.tabs().iter().map(|t| t.id).filter(|&id| self.views.kind(id) == Some(ViewKind::Web));
            self.old_protections.extend(websites);
        }
        *self.shared_privacy.borrow_mut() = next.privacy.clone();
        self.views.set_privacy_policy(request_policy(&next.privacy));
        self.views.set_remember_forms(next.autofill.remember_forms);
        let restore_changed = next.performance.restore_tabs != self.config.performance.restore_tabs;
        *self.download_folder.borrow_mut() = next.downloads.folder.clone();
        self.ask_before_download.set(next.downloads.ask_before_download);
        let auto_check_changed = next.updates.auto_check != self.config.updates.auto_check
            || next.updates.auto_install != self.config.updates.auto_install;
        let energy_mode_changed = next.performance.energy_saver.mode != self.config.performance.energy_saver.mode;
        let machine_changed = next.time_machine != self.config.time_machine;
        let link_preview_changed = next.tabs.link_preview != self.config.tabs.link_preview;
        let fonts = |look: &crate::config::Appearance| (look.web_font_size, look.web_fonts.clone());
        let fonts_changed = fonts(&next.appearance) != fonts(&self.config.appearance);
        let picture = |prefs: &NewTabPrefs| (prefs.has_wallpaper, prefs.image_blur);
        let picture_changed = picture(&next.new_tab) != picture(&self.config.new_tab);
        let dark_sites_changed = next.dark_sites != self.config.dark_sites;
        let icon_changed = next.appearance.icon != self.config.appearance.icon;
        self.config = next;
        if lists_choice_changed {
            self.other_lists();
        }
        if !self.shows_card_pictures() {
            self.cards.clear();
        }
        if auto_check_changed {
            self.update_choices_changed();
        }
        self.sync_theme_watch();
        if energy_mode_changed {
            // Decide with the battery as it is now, not as it was at the last look.
            self.refresh_power_status();
            self.sync_power_watch();
        }
        if notes_turned_on && !self.is_private() {
            self.windows.borrow_mut().read_notes(&self.paths.notes_file());
        }
        if own {
            self.save_config();
        }
        if picture_changed {
            self.show_wallpaper();
        }
        if link_preview_changed {
            self.sync_link_previews(true);
        }
        if machine_changed {
            self.machine_prefs_changed();
        }
        if fonts_changed {
            self.sync_web_fonts();
        }
        if theme_changed {
            self.retheme();
        }
        if dark_sites_changed {
            self.views.change_dark_sites(&self.config.dark_sites);
        }
        if icon_changed && own && self.gives_shortcut_icons() {
            self.give_shortcut_icons();
        }
        if keys_changed {
            keys::use_changes(&self.config.shortcuts);
            self.show_new_keys();
        }
        if lang_changed {
            platform::set_menu_bar(&|key| i18n::t(&self.config.language, key));
            self.views.set_language(&self.config.language);
            self.broadcast_locale();
            translate_titles(&mut self.tabs, &self.config.language);
            self.downloads_dirty = true;
            self.push_update_status();
            self.profile = self.read_profile_name();
            self.name_window();
        }
        if filters_changed {
            self.views.engine().refresh_filters();
        }
        if relayout {
            self.hide_overlay();
            self.relayout();
        }
        if restore_changed && self.storage_policy.allows_session_write() {
            self.session_dirty = true;
        }
        self.chrome_dirty = true;
    }

    /// The shortcuts of the system open the main profile, and a private window changes nothing of it.
    fn gives_shortcut_icons(&self) -> bool {
        platform::ICON_SHORTCUTS && !self.is_private() && crate::profiles::here().is_none()
    }

    /// The shortcuts get the chosen icon, which is the one the taskbar shows. Away from the window:
    /// the system can take seconds with it. Only the newest choice is done, and Settings is told.
    fn give_shortcut_icons(&self) {
        let (data, ship) = (self.paths.data_dir.clone(), self.config.appearance.icon);
        let (proxy, window) = (self.proxy.clone(), self.window_id());
        self.tell_about_shortcuts(&serde_json::json!({ "type": "shortcutIcons", "working": true }));
        SHORTCUT_ICONS.give(Box::new(move || {
            let done = platform::set_shortcut_icons(&data, ship)
                .inspect_err(|e| tracing::warn!("the shortcuts keep their icon: {e}"));
            let _ = proxy.send_event(UserEvent::ShortcutIcons { window, done: done.ok() });
        }));
    }

    fn tell_about_shortcuts(&self, message: &serde_json::Value) {
        for tab in self.tabs_showing(InternalPage::Settings) {
            self.send_to_page(tab, Capability::Settings, message);
        }
    }

    /// Serialise and write a file on the storage thread (atomic write).
    fn save_file<T: serde::Serialize>(&self, path: std::path::PathBuf, value: &T) {
        match serde_json::to_vec_pretty(value) {
            Ok(bytes) => self.storage.send(Job::SaveFile { path, bytes }),
            Err(e) => tracing::error!("could not serialise {}: {e}", path.display()),
        }
    }

    // ------------------------------------------------------------------
    // Timers and persistence (0% idle CPU when nothing is pending)
    // ------------------------------------------------------------------

    /// Run timers. Returns `Some(when)` if the event loop needs a wakeup, or
    /// `None` when completely idle so the OS event loop sleeps with 0% CPU.
    pub fn tick(&mut self, now: Instant) -> Option<Instant> {
        let mut deadline: Option<Instant> = None;
        let mut push_deadline = |t: Instant| {
            deadline = Some(match deadline {
                Some(cur) => cur.min(t),
                None => t,
            });
        };

        if !platform::POWER_EVENTS && self.power_watch.is_some() && self.power_status.has_battery {
            if now >= self.next_power_check {
                self.refresh_power_status();
            }
            push_deadline(self.next_power_check);
        }

        if let Some(at) = self.shortcuts_due {
            if now < at {
                push_deadline(at);
            } else {
                self.shortcuts_due = None;
                if self.gives_shortcut_icons() {
                    self.give_shortcut_icons();
                }
            }
        }

        self.rest_app();
        // Memory Saver only needs a timer when enabled AND there is at least one awake background tab.
        let has_bg_awake = self.tabs.tabs().iter().any(|t| t.state == TabState::Background && !is_new_tab(&t.url));
        let policy = self.effective_sleep_policy();
        if has_bg_awake && policy.needs_timer() {
            if now >= self.next_memory_check {
                self.next_memory_check = now + memory::CHECK_INTERVAL;
                let pressure = if policy.sooner_when_low { platform::memory_pressure() } else { Default::default() };
                let due = memory::tabs_due_for_sleep(self.tabs.tabs(), &policy, pressure, now);
                if !due.is_empty() {
                    tracing::debug!("{} tab(s) to sleep, memory of the computer: {pressure:?}", due.len());
                }
                for id in due {
                    if !self.tabs.is_in_split(id) {
                        self.sleep_tab(id, false);
                    }
                }
                self.flush();
            }
            push_deadline(self.next_memory_check);
        }
        if has_bg_awake && policy.awake_limit > 0 {
            let has_page = |t: &tabs::Tab| !is_new_tab(&t.url);
            let on_screen = |id| self.tabs.is_in_split(id);
            let (over, next) = memory::tabs_over_limit(self.tabs.tabs(), &policy, has_page, on_screen, now);
            for id in over {
                self.sleep_tab(id, false);
            }
            if let Some(next) = next {
                push_deadline(next);
            }
        }

        if let Some((clear_at, _)) = &self.pending_clipboard_clear {
            if now >= *clear_at {
                if let Some((_, secret)) = self.pending_clipboard_clear.take() {
                    platform::clear_copied_text(&self.views.window, &secret, false);
                }
            } else {
                push_deadline(*clear_at);
            }
        }

        if self.vault.is_some() {
            let closes = self.vault_used + VAULT_REST;
            if now >= closes {
                self.vault = None;
            } else {
                push_deadline(closes);
            }
        }

        if let Some(until) = self.leaving.until {
            if now >= until {
                self.finish_leaving();
            } else {
                push_deadline(until);
            }
        }
        let (cold, next) = self.leaving.cooled(now);
        for id in cold {
            if platform::TRIMS_PAGES {
                // One that loads or plays is asked when that is over, and it was left again.
                if self.tabs.get(id).is_some_and(|t| !t.loading && !t.playing_audio) {
                    self.views.trim_tab(id);
                }
            } else {
                self.put_away(id);
            }
        }
        if let Some(at) = next {
            push_deadline(at);
        }

        if let Some(at) = self.show_first_list(now) {
            push_deadline(at);
        }
        if let Some(at) = self.settle(now) {
            push_deadline(at);
        }
        if let Some(at) = self.hide_boxes(now) {
            push_deadline(at);
        }

        let expired: Vec<TabId> =
            self.pending_sleep.iter().filter(|(_, p)| now >= p.deadline).map(|(&id, _)| id).collect();
        for id in expired {
            self.finish_sleep(id, None);
        }
        if let Some(next) = self.pending_sleep.values().map(|p| p.deadline).min() {
            push_deadline(next);
        }

        let tabs = &self.tabs;
        if let Some(at) = self.views.rest_deeply(now, |id| tabs.get(id).is_some_and(|t| t.playing_audio || t.loading)) {
            push_deadline(at);
        }

        // A video without sound may fill the screen.
        let busy = self.full_screen.page().is_some() || tabs.tabs().iter().any(|t| t.loading || t.playing_audio);
        let since_input = || platform::since_use(self.views.chrome());
        let (now_is_the_time, next) = self.windows.borrow_mut().cleanup(self.number, busy, now, since_input);
        if now_is_the_time {
            self.views.give_memory_back();
        }
        if let Some(next) = next {
            push_deadline(next);
        }

        // A panel that was asked for shows once its page has said how tall it is.
        let may_rest = self.overlay.ready && self.overlay.panel.is_none();
        let (dropped, next) = self.views.drop_idle_overlay(now, may_rest);
        if dropped {
            self.overlay.ready = false;
        }
        if let Some(next) = next {
            push_deadline(next);
        }
        if self.views.idle_without_sites(now) {
            self.adblock.release();
        }
        // WebKit blocks with a copy of its own. Ours only counts and hides, when a page loads.
        if platform::BLOCK_COUNT_PROBE
            && let Some(at) = self.adblock.unused_since().map(|used| used + RULES_KEPT_FOR)
        {
            if now < at {
                push_deadline(at);
            } else {
                self.adblock.release();
                platform::release_freed_memory();
            }
        }
        if let Some(next) = self.views.tidy_memory(now) {
            push_deadline(next);
        }

        let (titles, next) = self.titles.due(now);
        for (url, title) in titles {
            self.storage.send(Job::SetTitle { url, title });
            self.session_dirty = true;
        }
        if let Some(next) = next {
            push_deadline(next);
        }

        if self.session_dirty && self.storage_policy.allows_session_write() {
            let save_at = self.last_session_save + SESSION_SAVE_DELAY;
            if now >= save_at {
                self.save_session(now);
            } else {
                push_deadline(save_at);
            }
        }

        if !self.is_private() {
            // The time with the Energy Saver on is no reason to write: it goes with the rest.
            if self.stats.is_dirty() {
                let flush_at = self.last_stats_flush + STATS_FLUSH_INTERVAL;
                if now >= flush_at {
                    self.record_energy_elapsed(now);
                    self.flush_stats(now);
                } else {
                    push_deadline(flush_at);
                }
            }
        }

        if let Some(at) = self.tick_downloads(now) {
            push_deadline(at);
        }

        if let Some(at) = self.tick_machine(now) {
            push_deadline(at);
        }

        if let Some(at) = self.tick_updates(now) {
            push_deadline(at);
        }

        if let Some(at) = self.tick_lists(now) {
            push_deadline(at);
        }

        if let Some(at) = self.tick_extensions(now) {
            push_deadline(at);
        }

        deadline
    }

    fn save_session(&mut self, now: Instant) {
        self.session_dirty = false;
        self.last_session_save = now;
        self.session_changed();
        if !self.storage_policy.allows_session_write() {
            return;
        }
        self.update_shown();
        self.write_session();
        self.keep_place(false);
    }

    /// Save everything before the window closes. Safe to call twice. The
    /// caller then stops the storage thread, which flushes pending writes.
    /// `comes_back`: the browser ends, so the next start opens this window again.
    /// `comes_back`: the next start shows it again. `ending`: every window closes now.
    pub fn shutdown(&mut self, comes_back: bool, ending: bool) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        // Nobody would do it later.
        if let Some((_, secret)) = self.pending_clipboard_clear.take() {
            platform::clear_copied_text(&self.views.window, &secret, comes_back);
        }
        self.end_downloads();
        self.cards.clear();
        let now = Instant::now();
        self.record_energy_elapsed(now);
        self.flush_stats(now);
        if self.storage_policy.allows_session_write() {
            self.save_session(now);
        }
        self.keep_place(true);
        if self.saves_sessions() {
            self.commit_session("", false);
        }
        if !comes_back && !self.is_private() {
            // The windows of sites belong to the engine, which goes on with the other windows.
            self.leave_windows();
            return;
        }
        if !ending {
            // The windows of sites that were installed stay, and one with tabs can open beside them.
            self.leave_list();
        }
        self.views.close_popups();
    }
}

pub(crate) fn should_suppress_download_error(
    recent: Option<&(String, Instant)>,
    code: &str,
    now: Instant,
) -> bool {
    let Some((_, started_at)) = recent else { return false };
    if now.saturating_duration_since(*started_at) > Duration::from_secs(4) {
        return false;
    }
    matches!(code, "ERR_CONNECTION_ABORTED" | "ERR_ABORTED" | "ERR_FAILED")
}

fn maybe_shrink_map<K: Eq + std::hash::Hash, V>(map: &mut HashMap<K, V>) {
    if map.capacity() > map.len().saturating_mul(4) + 16 {
        map.shrink_to_fit();
    }
}

fn count_query_params(url_str: &str) -> u64 {
    url::Url::parse(url_str).map(|u| u.query_pairs().count() as u64).unwrap_or(0)
}

/// The engine that answers `text`, as the statistics name it.
fn search_stats_name(search: &Search, text: &str) -> String {
    if let Some((engine, _)) = search.by_keyword(text) {
        return engine.name.clone();
    }
    match search.engine {
        SearchEngine::DuckDuckGo => "duckduckgo".into(),
        SearchEngine::Google => "google".into(),
        SearchEngine::Brave => "brave".into(),
        SearchEngine::Startpage => "startpage".into(),
        SearchEngine::Custom => search.engine_name().into_owned(),
    }
}

fn group_color_hex(color: TabGroupColor) -> &'static str {
    match color {
        TabGroupColor::Blue => "#3b82f6",
        TabGroupColor::Purple => "#a855f7",
        TabGroupColor::Pink => "#ec4899",
        TabGroupColor::Red => "#ef4444",
        TabGroupColor::Orange => "#f97316",
        TabGroupColor::Yellow => "#eab308",
        TabGroupColor::Green => "#22c55e",
        TabGroupColor::Teal => "#14b8a6",
        TabGroupColor::Gray => "#94a3b8",
    }
}

const TOOLBAR_MENU_BUTTONS: [(&str, &str); 17] = [
    ("downloads", "settings.appearance.btnDownloads"),
    ("privateWindow", "settings.appearance.btnPrivate"),
    ("stats", "settings.appearance.btnStats"),
    ("home", "settings.appearance.btnHome"),
    ("tabSearch", "settings.appearance.tabSearchBtn"),
    ("shield", "settings.appearance.btnShield"),
    ("star", "settings.appearance.btnStar"),
    ("sleepIndicator", "settings.appearance.btnSleep"),
    ("energyIndicator", "settings.appearance.energyIndicatorBtn"),
    ("bookmarks", "settings.appearance.btnBookmarks"),
    ("splitView", "settings.appearance.btnSplitView"),
    ("sidebar", "settings.appearance.btnSidebar"),
    ("tabCount", "settings.appearance.btnTabCount"),
    ("capture", "settings.appearance.btnCapture"),
    ("timeMachine", "settings.appearance.btnTimeMachine"),
    ("zoom", "settings.appearance.btnZoom"),
    ("darkSites", "settings.appearance.btnDarkSites"),
];

/// The picture of a button in the menu of those without room, as `ICONS` of the overlay names it.
fn more_icon(button: &str) -> &str {
    match button {
        "downloads" => "download",
        "privateWindow" => "hat",
        "stats" => "chart",
        "home" => "home",
        "tabSearch" => "tabList",
        "tabCount" => "tabs",
        "bookmarks" => "ribbon",
        "splitView" => "split",
        "capture" => "photo",
        "timeMachine" => "rewind",
        "darkSites" => "contrast",
        "extensions" => "puzzle",
        _ => "forward",
    }
}

/// A button that could not show is not offered: the one of the Time Machine while it is off.
fn offers_toolbar_button(key: &str, time_machine_on: bool) -> bool {
    key != "timeMachine" || time_machine_on
}

fn toolbar_button_get(tb: &ToolbarButtons, key: &str) -> Option<bool> {
    toolbar_button_mut(&mut tb.clone(), key).map(|on| *on)
}

fn toolbar_button_mut<'a>(tb: &'a mut ToolbarButtons, key: &str) -> Option<&'a mut bool> {
    match key {
        "downloads" => Some(&mut tb.downloads),
        "privateWindow" => Some(&mut tb.private_window),
        "stats" => Some(&mut tb.stats),
        "home" => Some(&mut tb.home),
        "tabSearch" => Some(&mut tb.tab_search),
        "shield" => Some(&mut tb.shield),
        "star" => Some(&mut tb.star),
        "sleepIndicator" => Some(&mut tb.sleep_indicator),
        "energyIndicator" => Some(&mut tb.energy_indicator),
        "bookmarks" => Some(&mut tb.bookmarks),
        "splitView" => Some(&mut tb.split_view),
        "sidebar" => Some(&mut tb.sidebar),
        "tabCount" => Some(&mut tb.tab_count),
        "capture" => Some(&mut tb.capture),
        "timeMachine" => Some(&mut tb.time_machine),
        "zoom" => Some(&mut tb.zoom),
        "darkSites" => Some(&mut tb.dark_sites),
        _ => None,
    }
}

/// What the page menu offers for an image.
fn image_menu(lang: &str, url: &str, can_copy: bool) -> [serde_json::Value; 4] {
    let web = is_web(url);
    [
        ("openImageNewTab", web),
        ("saveImageAs", web),
        ("copyImage", can_copy),
        ("copyImageUrl", true),
    ]
    .map(|(action, enabled)| {
        serde_json::json!({
            "label": i18n::t(lang, &format!("contextMenu.{action}")),
            "action": action,
            "url": url,
            "disabled": !enabled,
        })
    })
}

/// The text of a menu goes to the panel that draws it and back, and a page decides how long it is. A longer
/// one (in bytes) is copied by the engine: for that the value is empty.
const LONGEST_SELECTION: usize = 65_536;
/// Letters of a selection that go to the search engine.
const LONGEST_SEARCH: usize = 2_000;

fn selection_to_copy(text: &str) -> &str {
    if text.len() > LONGEST_SELECTION { "" } else { text }
}

fn truncate_selection_preview(text: &str, max_chars: usize) -> String {
    let compact: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    for (idx, ch) in compact.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

/// Puts a login into the form of the page. The page may have changed since the tab was asked for its
/// address, so the script looks at the origin itself: a page can't change what `location` says.
/// `replace` is for a login that the person picked; otherwise fields with text stay as they are.
fn build_autofill_script(login: &PasswordEntry, replace: bool) -> String {
    let [origin, username, password] =
        [&login.origin, &login.username, &login.password].map(|text| page_scripts::js_string(text));
    format!(
        r#"(function(){{
  "use strict";
  if(location.origin!=={origin})return;
  var U={username},P={password};
  function vis(el){{
    if(!el||el.disabled||el.readOnly)return false;
    var r=el.getBoundingClientRect();
    if(r.width<=0||r.height<=0)return false;
    var st=getComputedStyle(el);
    return st.display!=='none'&&st.visibility!=='hidden';
  }}
  function setVal(el,val){{
    if(!el)return;
    var proto=window.HTMLInputElement&&window.HTMLInputElement.prototype;
    var desc=proto&&Object.getOwnPropertyDescriptor(proto,'value');
    if(desc&&desc.set){{desc.set.call(el,val);}}else{{el.value=val;}}
    el.dispatchEvent(new Event('input',{{bubbles:true}}));
    el.dispatchEvent(new Event('change',{{bubbles:true}}));
  }}
  var pwInputs=Array.prototype.slice.call(document.querySelectorAll('input[type="password"]')).filter(vis);
  var pw=pwInputs[0]||null;
  var scope=(pw&&pw.form)||document;
  var userSel='input[type="email"],input[type="text"],input[autocomplete="username"],input[name*="user" i],input[name*="email" i],input[name*="login" i],input:not([type])';
  var candidates=Array.prototype.slice.call(scope.querySelectorAll(userSel)).filter(function(el){{
    if(!vis(el))return false;
    var t=(el.type||'text').toLowerCase();
    return t==='text'||t==='email'||t==='tel'||t==='username';
  }});
  var userEl=null;
  if(pw&&candidates.length){{
    for(var i=candidates.length-1;i>=0;i--){{
      if(candidates[i].compareDocumentPosition(pw)&Node.DOCUMENT_POSITION_FOLLOWING){{userEl=candidates[i];break;}}
    }}
  }}
  if(!userEl)userEl=candidates[0]||null;
  if(!{replace}&&((userEl&&userEl.value)||(pw&&pw.value)))return;
  if(userEl&&U)setVal(userEl,U);
  if(pw&&P)setVal(pw,P);
}})();"#
    )
}

/// A window that opens with an empty tab, whatever the browser starts with.
pub fn new_tab_session(config: &Config) -> Session {
    let tab = SessionTab { url: config.new_tab_url(), ..Default::default() };
    Session { tabs: vec![tab], wanted: true, ..Default::default() }
}

/// The New Tab page that is all there is in a window, with nothing typed in it.
fn only_empty_tab(tabs: &TabManager) -> Option<TabId> {
    let [tab] = tabs.tabs() else { return None };
    let empty = is_new_tab(&tab.url) && tab.omnibox_draft.is_none() && tab.search_draft.is_none() && !tab.pinned;
    empty.then_some(tab.id)
}

/// Whether the saved tabs open again: the preference, or an update that restarted the browser.
fn restores_tabs(config: &Config, session: &Session) -> bool {
    session.restart
        || session.wanted
        || (config.startup_behavior == StartupBehavior::Restore && config.performance.restore_tabs)
}

/// The address of a tab as the session file keeps it: nothing for a kind that can't be opened again
/// (that tab doesn't return) and at most `SESSION_URL_LIMIT`, as the whole file is written at once.
fn session_address(url: &str) -> String {
    if !navigation::can_open(url) {
        return String::new();
    }
    if url.len() <= SESSION_URL_LIMIT {
        return url.to_string();
    }
    // Half an address opens nothing: leave out whole parts, from the end.
    let shorter = url.split(['?', '#']).next().filter(|u| u.len() <= SESSION_URL_LIMIT).map(str::to_string);
    shorter.or_else(|| favicons::origin_of(url)).unwrap_or_default()
}

/// What `session.json` keeps. Text that was typed and not sent only goes to the disk for the few
/// seconds of a restart.
fn session_of(tabs: &TabManager, restart: bool, maximized: bool) -> Session {
    let groups = tabs.groups();
    Session {
        tabs: tabs
            .tabs()
            .iter()
            .map(|t| SessionTab {
                url: session_address(&t.url),
                title: t.title.clone(),
                pinned: t.pinned,
                keep_awake: t.keep_awake,
                scroll: t.scroll.map(|(x, y)| [x, y]),
                group: t.group_id.and_then(|id| groups.iter().position(|g| g.id == id)),
                omnibox_draft: t.omnibox_draft.clone().filter(|_| restart),
                search_draft: t.search_draft.clone().filter(|_| restart),
            })
            .collect(),
        active_index: tabs.active_id().and_then(|id| tabs.index_of(id)).unwrap_or(0),
        groups: groups
            .iter()
            .map(|g| SessionGroup {
                name: g.name.clone(),
                color: g.color,
                collapsed: g.collapsed,
                pinned_to_bookmarks: g.pinned_to_bookmarks,
            })
            .collect(),
        split: tabs.pair().and_then(|sv| {
            Some(SessionSplit {
                primary: tabs.index_of(sv.primary)?,
                secondary: tabs.index_of(sv.secondary)?,
                ratio: sv.ratio,
                orientation: sv.orientation,
            })
        }),
        restart,
        maximized: maximized && restart,
        ..Default::default()
    }
}

/// Puts the saved tabs back, asleep, with their groups and typed text. Returns the one that was in front.
fn reopen_tabs(tabs: &mut TabManager, session: &Session, now: Instant) -> Option<TabId> {
    let mut ids = Vec::with_capacity(session.tabs.len());
    let mut active = None;
    for (i, t) in session.tabs.iter().enumerate() {
        if navigation::normalize_url(&t.url).is_none() {
            continue;
        }
        let id = tabs.open(&t.url, &t.title, Placement::End, t.pinned, true, now);
        if let Some(tab) = tabs.get_mut(id) {
            tab.scroll = t.scroll.map(|[x, y]| (x, y));
            tab.keep_awake = t.keep_awake;
        }
        tabs.set_draft(id, DraftField::Omnibox, t.omnibox_draft.as_deref());
        tabs.set_draft(id, DraftField::Search, t.search_draft.as_deref());
        ids.push((id, i, t.group));
        if i == session.active_index {
            active = Some(id);
        }
    }
    for (g, saved) in session.groups.iter().enumerate() {
        let members: Vec<TabId> = ids.iter().filter(|(.., of)| *of == Some(g)).map(|&(id, ..)| id).collect();
        if members.is_empty() {
            continue;
        }
        let group = tabs.create_group(&saved.name, saved.color, None, saved.pinned_to_bookmarks);
        for id in members {
            tabs.set_tab_group(id, Some(group));
        }
        if saved.collapsed {
            tabs.toggle_group_collapsed(group);
        }
    }
    let at_place = |place| ids.iter().find(|(_, i, _)| *i == place).map(|&(id, ..)| id);
    if let Some(split) = session.split
        && let Some(primary) = at_place(split.primary)
        && let Some(secondary) = at_place(split.secondary)
        && tabs.enter_split(primary, secondary, split.orientation)
    {
        tabs.set_split_ratio(split.ratio);
    }
    active.or(ids.last().map(|&(id, ..)| id))
}

/// Tabs with our own pages take the title of the language in use, also while they are asleep.
fn translate_titles(tabs: &mut TabManager, language: &str) {
    let ours: Vec<(TabId, &str)> = tabs
        .tabs()
        .iter()
        .filter_map(|t| Some((t.id, protocol::page_of(&t.url)?.title_key()?)))
        .collect();
    for (id, key) in ours {
        tabs.set_title(id, &i18n::t(language, key));
    }
}

fn page_cap(page: InternalPage) -> Option<Capability> {
    match page {
        InternalPage::Settings => Some(Capability::Settings),
        InternalPage::History => Some(Capability::History),
        InternalPage::Bookmarks => Some(Capability::Bookmarks),
        InternalPage::Downloads => Some(Capability::Downloads),
        InternalPage::About => Some(Capability::About),
        InternalPage::HttpsWarning => Some(Capability::HttpsWarning),
        InternalPage::Welcome => Some(Capability::Welcome),
        InternalPage::Passwords => Some(Capability::Passwords),
        InternalPage::Error => Some(Capability::ErrorPage),
        InternalPage::Stats => Some(Capability::Stats),
        InternalPage::TimeMachine => Some(Capability::TimeMachine),
        InternalPage::Chrome | InternalPage::Overlay | InternalPage::NewTab => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ColorMode;

    #[test]
    fn the_toolbar_menu_offers_the_time_machine_only_while_it_is_on() {
        let offered = |on: bool| -> Vec<&str> {
            super::TOOLBAR_MENU_BUTTONS.iter().map(|(key, _)| *key).filter(|key| super::offers_toolbar_button(key, on)).collect()
        };
        assert!(!offered(false).contains(&"timeMachine"));
        assert!(offered(true).contains(&"timeMachine"));
        assert_eq!(offered(false).len() + 1, offered(true).len(), "nothing else goes");
    }

    #[test]
    fn addresses_in_the_session_file_are_short_and_can_be_opened_again() {
        assert_eq!(session_address("https://a.test/x?y"), "https://a.test/x?y");
        assert_eq!(session_address("javascript:alert(1)"), "");
        assert_eq!(session_address("data:text/html,private"), "");
        let long = "x".repeat(SESSION_URL_LIMIT);
        assert_eq!(session_address(&format!("https://a.test/x?{long}")), "https://a.test/x");
        assert_eq!(session_address(&format!("https://a.test/{long}")), "https://a.test");
    }

    /// B71-1: what was left in the language before.
    #[test]
    fn sleeping_tabs_with_our_pages_follow_the_language() {
        let mut tabs = TabManager::new();
        for page in InternalPage::ALL {
            tabs.open(&page.display_url(), "Einstellungen", Placement::End, false, true, Instant::now());
        }
        tabs.open("https://a.test/settings", "Einstellungen", Placement::End, false, true, Instant::now());
        for (lang, _) in i18n::available_languages() {
            translate_titles(&mut tabs, lang);
            for tab in tabs.tabs() {
                match protocol::page_of(&tab.url).and_then(InternalPage::title_key) {
                    Some(key) => assert!(tab.title == i18n::t(lang, key) && tab.title != key, "{lang} {}", tab.url),
                    None => assert_eq!(tab.title, "Einstellungen", "{}", tab.url),
                }
            }
        }
        assert!(InternalPage::ALL.into_iter().all(|page| page.opens_in_tab() == page.title_key().is_some()));
    }

    #[test]
    fn a_restart_brings_tabs_groups_and_typed_text_back() {
        let now = Instant::now();
        let mut tabs = TabManager::new();
        let ids: Vec<TabId> = ["https://a.test/", "https://b.test/", "https://c.test/", "https://d.test/"]
            .iter()
            .map(|url| tabs.open(url, "Title", Placement::End, false, false, now))
            .collect();
        tabs.set_pinned(ids[0], true);
        let empty = tabs.create_group("Empty", TabGroupColor::Red, None, false);
        let work = tabs.create_group("Work", TabGroupColor::Teal, Some(ids[1]), true);
        tabs.set_tab_group(ids[2], Some(work));
        tabs.toggle_group_collapsed(work);
        tabs.set_draft(ids[3], DraftField::Omnibox, Some("half typed"));
        tabs.set_draft(ids[3], DraftField::Search, Some("boats"));
        tabs.activate(ids[3], now);
        assert_ne!(empty, work);
        assert!(tabs.enter_split(ids[3], ids[2], SplitOrientation::Vertical) && tabs.set_split_ratio(0.3));

        let saved = session_of(&tabs, true, true);
        assert!(saved.restart && saved.maximized);
        let json = serde_json::to_string(&saved).unwrap();
        let mut back = TabManager::new();
        let active = reopen_tabs(&mut back, &serde_json::from_str(&json).unwrap(), now);

        let urls = |t: &TabManager| t.tabs().iter().map(|t| t.url.clone()).collect::<Vec<_>>();
        assert_eq!(urls(&back), urls(&tabs));
        assert!(back.tabs()[0].pinned && back.tabs().iter().all(|t| !t.is_awake()));
        let [group] = back.groups() else { panic!("one group with tabs") };
        assert_eq!((group.name.as_str(), group.color), ("Work", TabGroupColor::Teal));
        assert!(group.collapsed && group.pinned_to_bookmarks);
        let grouped = |t: &TabManager| t.tabs().iter().map(|t| t.group_id.is_some()).collect::<Vec<_>>();
        assert_eq!(grouped(&back), grouped(&tabs));
        let front = back.get(active.unwrap()).unwrap();
        assert_eq!(front.url, "https://d.test/");
        assert_eq!(front.omnibox_draft.as_deref(), Some("half typed"));
        assert_eq!(front.search_draft.as_deref(), Some("boats"));
        let split = back.pair().unwrap();
        let of = |id| back.get(id).unwrap().url.as_str();
        assert_eq!((of(split.primary), of(split.secondary)), (urls(&tabs)[3].as_str(), urls(&tabs)[2].as_str()));
        assert_eq!((split.ratio, split.orientation), (0.3, SplitOrientation::Vertical));
        tabs.activate(ids[0], now);
        assert_eq!(session_of(&tabs, false, false).split, saved.split, "another tab has the window");
    }

    #[test]
    fn every_load_error_has_its_own_message() {
        for (code, category) in [
            ("ERR_CONNECTION_REFUSED", "conn"),
            ("ERR_CONNECTION_RESET", "conn"),
            ("ERR_CONNECTION_CLOSED", "conn"),
            ("ERR_FAILED", "conn"),
            // A server that hangs up without an answer (WebView2).
            ("ERR_INVALID_RESPONSE", "conn"),
            ("ERR_NAME_NOT_RESOLVED", "dns"),
            ("ERR_CONNECTION_TIMED_OUT", "timeout"),
            ("ERR_INTERNET_DISCONNECTED", "offline"),
            ("ERR_CERT_AUTHORITY_INVALID", "cert"),
            ("ERR_SSL_PROTOCOL_ERROR", "conn"),
            ("ERR_UNSAFE_PORT", "blocked"),
            ("ERR_ADDRESS_INVALID", "blocked"),
            ("ERR_BLOCKED_BY_RESPONSE", "refused"),
            ("ERR_PAGE_CRASHED", "crashed"),
            ("ERR_OUT_OF_MEMORY", "memory"),
            ("ERR_NO_SOUND_PLUGINS", "no_sound"),
            ("ERR_HTTP_BLOCKED_BY_SYSTEM", "http_blocked"),
            ("HTTP ERROR 404", "http"),
        ] {
            assert_eq!(categorize_error_code(code), category, "{code}");
        }
    }

    #[test]
    fn http_is_offered_only_where_it_may_work() {
        let offered = |code: &str| may_open_over_http(code);
        for code in ["ERR_FAILED", "ERR_CONNECTION_REFUSED", "ERR_CONNECTION_TIMED_OUT", "ERR_SSL_PROTOCOL_ERROR"] {
            assert!(offered(code), "{code}");
        }
        for bad in [
            "DATE_INVALID",
            "AUTHORITY_INVALID",
            "COMMON_NAME_INVALID",
            "REVOKED",
            "INVALID",
            "WEAK_SIGNATURE_ALGORITHM",
            "CONTAINS_ERRORS",
            "NO_REVOCATION_MECHANISM",
        ] {
            assert!(!offered(&format!("ERR_CERT_{bad}")), "{bad}");
        }
        assert!(!offered("ERR_BAD_SSL_CLIENT_AUTH_CERT"));
        for code in ["ERR_NAME_NOT_RESOLVED", "ERR_INTERNET_DISCONNECTED", "ERR_UNSAFE_PORT", "HTTP ERROR 404"] {
            assert!(!offered(code), "{code}");
        }
    }

    #[test]
    fn typed_text_only_reaches_the_disk_for_a_restart() {
        let mut tabs = TabManager::new();
        let id = tabs.open("https://a.test/", "", Placement::End, false, false, Instant::now());
        tabs.set_draft(id, DraftField::Omnibox, Some("secret"));
        let json = serde_json::to_string(&session_of(&tabs, false, true)).unwrap();
        assert!(!json.contains("secret") && !json.contains("restart"), "{json}");
    }

    #[test]
    fn a_new_window_has_one_empty_tab_whatever_the_startup_preference() {
        let mut config = Config { startup_behavior: StartupBehavior::Pages, ..Config::default() };
        config.startup_pages = vec!["https://a.test/".into()];
        let session = new_tab_session(&config);
        assert!(restores_tabs(&config, &session) && session.windows.is_empty());
        let mut tabs = TabManager::new();
        assert!(reopen_tabs(&mut tabs, &session, Instant::now()).is_some());
        assert_eq!(tabs.tabs().iter().map(|t| t.url.as_str()).collect::<Vec<_>>(), [config.new_tab_url()]);
    }

    #[test]
    fn a_link_takes_the_place_of_a_new_tab_page_only_when_nothing_else_is_there() {
        let now = Instant::now();
        let blank = Config::default().new_tab_url();
        let mut tabs = TabManager::new();
        assert_eq!(only_empty_tab(&tabs), None);
        let first = tabs.open(&blank, "", Placement::End, false, true, now);
        assert_eq!(only_empty_tab(&tabs), Some(first));
        tabs.set_draft(first, DraftField::Search, Some("boats"));
        assert_eq!(only_empty_tab(&tabs), None, "what was typed stays");
        tabs.clear_drafts(first);
        tabs.open("https://a.test/", "", Placement::End, false, true, now);
        assert_eq!(only_empty_tab(&tabs), None);
        let mut site = TabManager::new();
        site.open("https://a.test/", "", Placement::End, false, true, now);
        assert_eq!(only_empty_tab(&site), None);
    }

    #[test]
    fn an_update_restores_tabs_whatever_the_startup_preference() {
        let mut config = Config::default();
        config.performance.restore_tabs = false;
        config.startup_behavior = StartupBehavior::NewTab;
        assert!(!restores_tabs(&config, &Session::default()));
        assert!(restores_tabs(&config, &Session { restart: true, ..Default::default() }));
        config.performance.restore_tabs = true;
        config.startup_behavior = StartupBehavior::Restore;
        assert!(restores_tabs(&config, &Session::default()));
    }

    #[test]
    fn the_previous_tab_leaves_when_the_next_one_is_drawn() {
        let now = Instant::now();
        let later = now + Duration::from_millis(100);
        let mut l = Leaving::default();
        // Nothing to wait for: it goes at once.
        assert_eq!(l.switch([1], 2, false, now), [1]);
        assert_eq!((l.until, l.switch([], 3, true, now)), (None, vec![]));
        assert_eq!(l.until, None, "nothing on screen, nothing to wait for");

        // Held until the next tab is ready, however fast the person goes through the tabs.
        assert!(l.switch([1], 2, true, now).is_empty());
        assert!(l.switch([2], 3, true, later).is_empty());
        assert_eq!((l.tabs.as_slice(), l.until), ([1, 2].as_slice(), Some(now + LEAVING_LIMIT)));
        l.hurry(later);
        assert_eq!(l.until, Some(later));
        l.hurry(now + LEAVING_LIMIT * 2);
        assert_eq!(l.until, Some(later), "never longer");
        assert_eq!((l.take(), l.until), (vec![1, 2], None));
        l.hurry(later);
        assert_eq!(l.until, None);

        // Back to the tab still on screen: only the others go.
        assert!(l.switch([1], 2, true, now).is_empty());
        assert_eq!(l.switch([2], 1, true, later), [2]);
        assert_eq!((l.tabs.len(), l.until), (0, None));
        // On to a tab that needs no wait.
        assert!(l.switch([1], 2, true, now).is_empty());
        assert_eq!(l.switch([], 3, false, later), [1]);
        // Both halves of a split view stay until the next tab is drawn.
        assert!(l.switch([4, 5], 6, true, now).is_empty());
        assert_eq!(l.take(), [4, 5]);

        // The New Tab page covers what is loaded under it.
        assert!(l.switch_from_new_tab([], now).is_empty());
        assert_eq!((l.new_tab, l.until), (true, Some(now + LEAVING_LIMIT)));
        assert_eq!(l.switch_from_new_tab([2], later), [2], "nobody saw it");
        assert_eq!(l.until, Some(now + LEAVING_LIMIT), "the time goes on");
        assert_eq!(l.switch([3], 4, true, later), [3], "back at the New Tab page, which is there already");
        assert_eq!((l.new_tab, l.until), (false, None));
    }

    #[test]
    fn a_tab_just_left_is_still_drawn_for_a_while() {
        let now = Instant::now();
        let mut l = Leaving::default();
        assert_eq!(l.keep_warm(1, now), None);
        assert_eq!(l.keep_warm(2, now + Duration::from_secs(1)), None);
        // Going back to it needs no wait, and it is not in line to be hidden any more.
        assert_eq!(l.switch([3], 1, true, now), [3]);
        assert_eq!((l.is_warm(1), l.is_warm(2), l.until), (false, true, None));
        // Only a few of them: the oldest one makes room.
        assert_eq!(l.keep_warm(3, now + Duration::from_secs(2)), None);
        assert_eq!(l.keep_warm(1, now + Duration::from_secs(3)), Some(2));

        // Nothing is drawn, and nothing wakes the browser, once their time is over.
        assert_eq!(l.cooled(now + WARM_FOR), (vec![], Some(now + Duration::from_secs(2) + WARM_FOR)));
        assert_eq!(l.cooled(now + Duration::from_secs(2) + WARM_FOR).0, [3]);
        assert_eq!(l.cooled(now + Duration::from_secs(3) + WARM_FOR), (vec![1], None));
        assert_eq!(l.cooled(now + Duration::from_secs(60)), (vec![], None));

        // One that was heard a moment ago is looked at later, whichever comes first.
        l.look_again(6, now + Duration::from_secs(60));
        l.look_again(6, now + Duration::from_secs(80));
        l.keep_warm(7, now);
        assert_eq!(l.cooled(now + WARM_FOR), (vec![7], Some(now + Duration::from_secs(80))));
        assert_eq!(l.cooled(now + Duration::from_secs(80)), (vec![6], None));

        // Where none may stay under the active one, all of them go at once.
        l.keep_warm(4, now);
        l.keep_warm(5, now);
        assert_eq!(l.take_warm().collect::<Vec<_>>(), [4, 5]);
        assert_eq!(l.cooled(now), (vec![], None));
    }

    #[test]
    fn images_can_be_copied_and_so_can_their_address() {
        let enabled = |url: &str, can_copy| {
            image_menu("en", url, can_copy)
                .into_iter()
                .filter(|item| item["disabled"] == false && item["url"] == url)
                .map(|item| item["action"].as_str().unwrap_or_default().to_string())
                .collect::<Vec<_>>()
        };
        let all = ["openImageNewTab", "saveImageAs", "copyImage", "copyImageUrl"];
        assert_eq!(enabled("https://a.example/p.png", true), all);
        assert_eq!(enabled("data:image/png;base64,AA==", true), all[2..]);
        assert_eq!(enabled("https://a.example/p.png", false), ["openImageNewTab", "saveImageAs", "copyImageUrl"]);
        assert_eq!(image_menu("pt-BR", "https://a.example/p.png", true)[2]["label"], "Copiar imagem");
    }

    #[test]
    fn websites_keep_their_fonts_until_others_are_chosen() {
        assert!(web_font_scripts(WebFontSize::Medium, &WebFonts::default(), false).is_empty());
        assert_eq!(web_font_scripts(WebFontSize::Medium, &WebFonts::default(), true).len(), 2, "open pages go back");

        let custom = WebFonts {
            standard: "Inter; } body{background:red}".into(),
            serif: "Georgia".into(),
            sans: String::new(),
            mono: "JetBrains Mono".into(),
            min_size: 14,
        };
        let scripts = web_font_scripts(WebFontSize::Large, &custom, false);
        assert!(scripts[0].contains("mb-web-fonts") && scripts[0].contains("JetBrains Mono"));
        assert!(!scripts[0].contains("background:red"));
        assert!(scripts[1].ends_with("(18,14)"));
        // A size alone needs no sheet for the families.
        assert_eq!(web_font_scripts(WebFontSize::Small, &WebFonts::default(), false), [page_scripts::font_sizes(14, 0)]);
    }

    #[test]
    fn theme_colors_respect_system_and_explicit_color_modes() {
        let mut cfg = Config::default();
        cfg.appearance.theme = Theme::TokyoNight;

        cfg.appearance.color_mode = ColorMode::System;
        assert!(!theme_colors_for(&cfg, false, false).dark);
        assert!(theme_colors_for(&cfg, false, true).dark);

        cfg.appearance.color_mode = ColorMode::Light;
        assert!(!theme_colors_for(&cfg, false, true).dark);

        cfg.appearance.color_mode = ColorMode::Dark;
        assert!(theme_colors_for(&cfg, false, false).dark);
    }

    #[test]
    fn page_cap_maps_passwords_and_excludes_chrome_overlay_newtab() {
        assert_eq!(page_cap(InternalPage::Passwords), Some(Capability::Passwords));
        assert_eq!(page_cap(InternalPage::Settings), Some(Capability::Settings));
        assert_eq!(page_cap(InternalPage::Stats), Some(Capability::Stats));
        assert_eq!(page_cap(InternalPage::Chrome), None);
        assert_eq!(page_cap(InternalPage::Overlay), None);
        assert_eq!(page_cap(InternalPage::NewTab), None);
    }

    #[test]
    fn maybe_shrink_map_bounds_capacity_after_churn() {
        let mut map: HashMap<TabId, u32> = HashMap::new();
        for id in 1..=64 {
            map.insert(id, id as u32);
        }
        assert!(map.capacity() >= 64);
        for id in 1..=63 {
            map.remove(&id);
            maybe_shrink_map(&mut map);
        }
        assert_eq!(map.len(), 1);
        // Removed entries can still take room, so the bound is the one that triggers the shrink.
        assert!(map.capacity() <= 4 + 16, "expected bounded capacity after churn, got {}", map.capacity());
    }

    #[test]
    fn suppress_download_error_only_matches_recent_abort_codes() {
        let t0 = Instant::now();
        let recent = ("https://download.mozilla.org/firefox".to_string(), t0);

        assert!(should_suppress_download_error(Some(&recent), "ERR_CONNECTION_ABORTED", t0 + Duration::from_secs(1)));
        assert!(should_suppress_download_error(Some(&recent), "ERR_ABORTED", t0 + Duration::from_secs(4)));
        assert!(should_suppress_download_error(Some(&recent), "ERR_FAILED", t0));

        assert!(!should_suppress_download_error(
            Some(&recent),
            "ERR_CONNECTION_ABORTED",
            t0 + Duration::from_secs(4) + Duration::from_millis(1)
        ));
        assert!(!should_suppress_download_error(Some(&recent), "ERR_NAME_NOT_RESOLVED", t0 + Duration::from_secs(1)));
        assert!(!should_suppress_download_error(None, "ERR_CONNECTION_ABORTED", t0));
    }
}
