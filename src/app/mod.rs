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
//! * `render.rs` — the top bar state snapshot.

mod overlay;
mod pages;
mod render;

use std::cell::RefCell;
use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::rc::Rc;
use std::time::{Duration, Instant};

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Fullscreen, WindowId};

use crate::adblock::{self, AdBlocker, ListUpdateResult};
use crate::branding;
use crate::config::{
    ColorMode, Config, LayoutMode, NewTabPlacement, Paths, QuickLink, Session, StartupBehavior, Theme, WebFontSize,
    WebFonts,
};
use crate::downloads::{self, Downloads};
use crate::energy::{self, EnergySaverMode, PowerStatus};
use crate::favicons::{self, SharedFavicons};
use crate::i18n;
use crate::ipc::{self, Capability, HttpsWarningAction, IpcMessage, Shortcut, Source, TabAction};
use crate::memory::{self, SleepAfter};
use crate::migration::{
    AdvancedImportOptions, BrowserPreview, DetectedBrowser, DetectedSearchEngine, DuplicatePolicy, ImportOptions,
};
use crate::navigation;
use crate::page_scripts::{self, SleepProbe};
use crate::platform::{
    self, DownloadHooks, PrivacyRequestPolicy, TabHooks, TabSignal, TitlebarMetrics, WindowEventSignal,
    WindowThemeColors,
};
use crate::preload;
use crate::privacy::{self, PrivacySettings};
use crate::private_mode::{PrivateProfile, StoragePolicy};
use crate::protocol::{self, InternalPage};
use crate::storage::{
    Bookmark, BookmarkFolder, DownloadRecord, HistoryEntry, ImportBatchSummary, ImportBookmark, ImportFolder, Job,
    Query, StorageEvent, StorageHandle, Tag, unix_now,
};
use crate::tabs::{Activation, Placement, SplitOrientation, TabGroupColor, TabId, TabManager, TabState};
use crate::updater::{self, UpdateOutcome};
use crate::userscripts::UserScriptStore;
use crate::vault::Vault;
use crate::webview::{Layout, SidebarSide, TabPrivacyOptions, ViewError, ViewKind, Views};
use crate::zoom;

use overlay::{FindState, OverlayState};

/// Minimum time between two session writes.
const SESSION_SAVE_DELAY: Duration = Duration::from_secs(3);
/// How long a tab may take to report its scroll position before sleeping.
const SLEEP_PROBE_TIMEOUT: Duration = Duration::from_millis(400);

/// Which script result is coming back from a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptKind {
    Favicon,
    SleepProbe,
    Find,
    /// Resources referenced by the page (blocked counter, see
    /// `platform::BLOCK_COUNT_PROBE`).
    BlockProbe,
}

/// Download progress reported by the engine hooks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadNotice {
    Started(u64),
    Progress(u64),
    Finished(u64),
}

/// Extracted data returned from the off-UI migration thread.
#[derive(Debug, Clone)]
pub struct MigrationPayload {
    pub batch_id: Option<String>,
    pub source_name: String,
    pub folders: Vec<ImportFolder>,
    pub bookmarks_v3: Vec<ImportBookmark>,
    pub bookmarks: Vec<(String, String, i64)>,
    pub history: Vec<HistoryEntry>,
    pub quick_links: Vec<QuickLink>,
    pub search_engines: Vec<DetectedSearchEngine>,
    pub duplicate_policy: DuplicatePolicy,
    pub errors: Vec<String>,
}

/// Events delivered to the event loop from web view callbacks, the storage
/// thread, updater, migration worker, and menus.
#[derive(Debug, Clone)]
pub enum UserEvent {
    Ipc {
        window: WindowId,
        source: Source,
        url: String,
        body: String,
    },
    TitleChanged {
        window: WindowId,
        tab: TabId,
        title: String,
    },
    PageLoad {
        window: WindowId,
        tab: TabId,
        finished: bool,
        url: String,
    },
    NewWindowRequested {
        window: WindowId,
        opener: TabId,
        url: String,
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
    DataCleared {
        window: WindowId,
        ok: bool,
    },
    Menu(String),
    /// Open a new isolated Private Browsing window inside the event loop.
    OpenPrivateWindow,
    /// Lightweight update check finished.
    UpdateChecked {
        window: WindowId,
        manual: bool,
        reply: Option<(TabId, Capability)>,
        outcome: UpdateOutcome,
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
    MigrationPreview {
        window: WindowId,
        tab: TabId,
        cap: Capability,
        preview: BrowserPreview,
    },
    AdblockUpdated {
        window: WindowId,
        reply: Option<(TabId, Capability)>,
        result: Result<ListUpdateResult, String>,
    },
    /// Native OS window events (frameless controls, focus, mouse back/forward, shortcuts).
    WindowSignal {
        window: WindowId,
        signal: WindowEventSignal,
    },
}

/// Where a storage answer should go.
#[derive(Debug, Clone, PartialEq, Eq)]
enum QueryTarget {
    /// Reply to an internal page in a tab.
    Page(TabId, Capability),
    Suggest,
    /// Full bookmark list (bookmarks bar, star state).
    BookmarkCache,
    Startup,
    Clear,
    DeleteBookmarks(TabId, Capability),
    ImportReply {
        tab: TabId,
        cap: Capability,
        quick_links_added: usize,
    },
    ImportReplyV3 {
        tab: TabId,
        cap: Capability,
        source_name: String,
        quick_links_added: usize,
        search_engines_found: usize,
        errors: Vec<String>,
    },
}

struct PendingSleep {
    deadline: Instant,
    /// The user asked for this tab specifically (sleep even if media plays).
    force: bool,
}

/// "Clear browsing data" waits for the database and the engine.
struct ClearJob {
    reply: Option<(TabId, Capability)>,
    pending: u8,
    ok: bool,
    is_factory_reset: bool,
}

pub struct Browser {
    views: Views,
    tabs: TabManager,
    config: Config,
    paths: Paths,
    proxy: EventLoopProxy<UserEvent>,
    storage: StorageHandle,
    storage_policy: StoragePolicy,
    private_profile: Option<PrivateProfile>,
    adblock: Rc<AdBlocker>,
    shared_privacy: Rc<RefCell<PrivacySettings>>,
    session_seed: u64,
    /// Hosts allowed to load HTTP for this session ("Continue to HTTP once").
    temp_http_allowed: HashSet<String>,
    /// Tabs whose navigation was auto-upgraded from HTTP to HTTPS: `tab -> (orig_http, upgraded_https)`.
    https_upgraded: HashMap<TabId, (String, String)>,
    downloads: Rc<RefCell<Downloads>>,
    download_folder: Rc<RefCell<String>>,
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
    /// Local New Tab scratchpad notes (loaded lazily only if enabled).
    notes_text: String,
    wallpaper_version: u64,
    /// Cached detected browsers (empty until the user opens Migration).
    detected_browsers: Vec<DetectedBrowser>,
    /// Hardware acceleration as applied at startup (changes need a restart).
    startup_hardware_acceleration: bool,
    /// Snapshot of host battery / AC state (queried on demand, never idle-polled).
    power_status: PowerStatus,
    /// OS dark mode preference (queried once at startup and when switching to System mode).
    system_dark: bool,
    /// Local encrypted vault — opened lazily on first Vault command ONLY (0 RAM when unused).
    vault: Option<Vault>,
    /// Whether the optional side panel is currently open.
    side_panel_open: bool,
    /// Scheduled clipboard auto-clear for copied vault secrets (None when idle).
    pending_clipboard_clear: Option<(Instant, String)>,
    fullscreen: bool,
    maximized: bool,
    chrome_ready: bool,
    chrome_dirty: bool,
    downloads_dirty: bool,
    session_dirty: bool,
    last_session_save: Instant,
    next_memory_check: Instant,
    /// Deferred 15-second startup update check (None if skipped/already done/private).
    pending_update_check: Option<Instant>,
    update_checking: bool,
    /// Deferred weekly AdBlock list update check.
    pending_adblock_update: Option<Instant>,
    overlay: OverlayState,
    find: FindState,
    pending_sleep: HashMap<TabId, PendingSleep>,
    queries: HashMap<Tag, QueryTarget>,
    next_tag: Tag,
    clearing: Option<ClearJob>,
    /// Kept alive while a native context menu may be open.
    context_menu: Option<muda::Menu>,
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

fn power_status_from(sys: platform::SystemPower) -> PowerStatus {
    PowerStatus { has_battery: sys.has_battery, on_battery: sys.on_battery, battery_percent: sys.battery_percent }
}

fn theme_colors_for(config: &Config, private: bool, system_dark: bool) -> WindowThemeColors {
    let resolved = config.appearance.resolved_theme(system_dark);
    let (bg, text, dark) = resolved.window_colors_with_custom(private, &config.appearance.custom_theme);
    WindowThemeColors { bg, text, dark }
}

fn t_or(lang: &str, key: &str, fallback: &str) -> String {
    let val = i18n::t(lang, key);
    if val == key { fallback.to_string() } else { val }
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

/// Build a tiny, injection-safe style script for external web pages ONLY when
/// the user customized web font size or font families. Returns `None` (0 bytes)
/// when defaults are active.
fn build_web_fonts_script(size: WebFontSize, fonts: &WebFonts) -> Option<String> {
    if !fonts.is_customized(size) {
        return None;
    }
    let mut css = String::new();
    if size != WebFontSize::Medium || fonts.min_size > 0 {
        let base_px = size.px().max(fonts.min_size);
        css.push_str(&format!("html{{font-size:{base_px}px;}}"));
    }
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
    if css.is_empty() {
        return None;
    }
    let css_json = serde_json::to_string(&css).ok()?;
    Some(format!(
        "(function(){{var s=document.getElementById('mb-web-fonts');if(!s){{s=document.createElement('style');s.id='mb-web-fonts';(document.head||document.documentElement).appendChild(s);}}s.textContent={css_json};}})();"
    ))
}

fn sidebar_side_for(mode: LayoutMode) -> SidebarSide {
    match mode {
        LayoutMode::SidebarLeft => SidebarSide::Left,
        LayoutMode::SidebarRight => SidebarSide::Right,
        LayoutMode::Standard | LayoutMode::Compact => SidebarSide::None,
    }
}

/// Download callbacks: they run inside engine signals, update the shared
/// session model and notify the event loop.
fn download_hooks(
    window: WindowId,
    model: &Rc<RefCell<Downloads>>,
    folder: &Rc<RefCell<String>>,
    proxy: &EventLoopProxy<UserEvent>,
) -> DownloadHooks {
    let (m_start, f_start, p_start) = (Rc::clone(model), Rc::clone(folder), proxy.clone());
    let (m_progress, p_progress) = (Rc::clone(model), proxy.clone());
    let (m_finish, p_finish) = (Rc::clone(model), proxy.clone());
    let m_url = Rc::clone(model);
    DownloadHooks {
        start: Rc::new(move |url, suggested| {
            let dir = downloads::download_dir(&f_start.borrow());
            if let Err(e) = std::fs::create_dir_all(&dir) {
                tracing::warn!("could not create {}: {e}", dir.display());
                return None;
            }
            let (id, path) = m_start.borrow_mut().start(url, &dir, suggested, |p| p.exists());
            let _ = p_start.send_event(UserEvent::Download { window, notice: DownloadNotice::Started(id) });
            Some((id, path))
        }),
        progress: Rc::new(move |id, received, total| {
            m_progress.borrow_mut().progress(id, received, total);
            let _ = p_progress.send_event(UserEvent::Download { window, notice: DownloadNotice::Progress(id) });
        }),
        finish: Rc::new(move |id, success, path| {
            m_finish.borrow_mut().finish(id, success, path);
            let _ = p_finish.send_event(UserEvent::Download { window, notice: DownloadNotice::Finished(id) });
        }),
        by_url: Rc::new(move |url| m_url.borrow().running_for_url(url)),
    }
}

impl Browser {
    pub fn new(
        target: &EventLoopWindowTarget<UserEvent>,
        proxy: EventLoopProxy<UserEvent>,
        paths: Paths,
        config: Config,
        session: Session,
        storage: StorageHandle,
        favicons: SharedFavicons,
    ) -> Result<Self, ViewError> {
        Self::build(target, proxy, paths, config, session, storage, favicons, StoragePolicy::Persistent, None)
    }

    /// Launch an isolated Private Browsing window with its own ephemeral profile,
    /// zero persistent writes, and hardened privacy protections enabled by default.
    pub fn new_private(
        target: &EventLoopWindowTarget<UserEvent>,
        proxy: EventLoopProxy<UserEvent>,
        paths: Paths,
        base_config: &Config,
    ) -> Result<Self, ViewError> {
        let profile = PrivateProfile::create().map_err(|e| {
            tracing::error!("could not create private profile directory: {e}");
            ViewError::WebView(wry::Error::InitScriptError)
        })?;
        let mut config = base_config.clone();
        config.privacy = PrivacySettings::private_window_defaults();
        config.performance.restore_tabs = false;
        config.home_page = InternalPage::NewTab.display_url();
        Self::build(
            target,
            proxy,
            paths,
            config,
            Session::default(),
            StorageHandle::disconnected(),
            favicons::shared_cache(),
            StoragePolicy::Ephemeral,
            Some(profile),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        target: &EventLoopWindowTarget<UserEvent>,
        proxy: EventLoopProxy<UserEvent>,
        paths: Paths,
        config: Config,
        session: Session,
        storage: StorageHandle,
        favicons: SharedFavicons,
        storage_policy: StoragePolicy,
        private_profile: Option<PrivateProfile>,
    ) -> Result<Self, ViewError> {
        let is_private = storage_policy.is_ephemeral();
        let adblock = Rc::new(AdBlocker::new(config.adblock.enabled, &config.privacy.paused_sites));
        adblock.set_cache_path(paths.adblock_cache_file());
        adblock.set_override_rules_path(paths.adblock_override_file());
        adblock.configure(&config.adblock, &config.privacy.paused_sites);
        let shared_privacy = Rc::new(RefCell::new(config.privacy.clone()));
        let downloads = Rc::new(RefCell::new(Downloads::new()));
        let download_folder = Rc::new(RefCell::new(config.downloads.folder.clone()));

        // Start expanded when the first visible tab will be the New Tab page.
        let show_welcome = !is_private && !config.onboarding_completed;
        let restoring = !is_private
            && !show_welcome
            && config.startup_behavior == StartupBehavior::Restore
            && config.performance.restore_tabs
            && !session.tabs.is_empty();
        let first_url = if show_welcome {
            InternalPage::Welcome.display_url()
        } else if restoring {
            session.tabs.get(session.active_index).or(session.tabs.first()).map(|t| t.url.clone()).unwrap_or_default()
        } else if config.startup_behavior == StartupBehavior::Pages && !config.startup_pages.is_empty() {
            config.startup_pages[0].clone()
        } else {
            config.home_page.clone()
        };
        let layout = Layout {
            chrome_height: config.appearance.chrome_height_for(is_new_tab(&first_url)),
            sidebar_side: sidebar_side_for(config.appearance.layout),
            sidebar_width: config.appearance.sidebar_width_px(),
            fullscreen: false,
            expanded: is_new_tab(&first_url),
        };
        let web_data_dir = private_profile
            .as_ref()
            .map_or_else(|| paths.web_data_dir.clone(), |p| p.web_data_dir());
        let power_status = power_status_from(platform::system_power());
        let system_dark = platform::system_prefers_dark();
        let theme_colors = theme_colors_for(&config, is_private, system_dark);
        let title = if is_private {
            format!("{} — {}", branding::APP_NAME, i18n::t(&config.language, "chrome.privateBadge"))
        } else {
            branding::APP_NAME.to_string()
        };
        // Placeholder WindowId updated immediately once Views::new creates the window;
        // download hooks read the final window id via an Rc<Cell<Option<WindowId>>>.
        let win_cell: Rc<std::cell::Cell<Option<WindowId>>> = Rc::new(std::cell::Cell::new(None));
        let hooks = {
            let (m_start, f_start, p_start, w_start) =
                (Rc::clone(&downloads), Rc::clone(&download_folder), proxy.clone(), Rc::clone(&win_cell));
            let (m_progress, p_progress, w_progress) = (Rc::clone(&downloads), proxy.clone(), Rc::clone(&win_cell));
            let (m_finish, p_finish, w_finish) = (Rc::clone(&downloads), proxy.clone(), Rc::clone(&win_cell));
            let m_url = Rc::clone(&downloads);
            DownloadHooks {
                start: Rc::new(move |url, suggested| {
                    let dir = downloads::download_dir(&f_start.borrow());
                    if let Err(e) = std::fs::create_dir_all(&dir) {
                        tracing::warn!("could not create {}: {e}", dir.display());
                        return None;
                    }
                    let (id, path) = m_start.borrow_mut().start(url, &dir, suggested, |p| p.exists());
                    if let Some(window) = w_start.get() {
                        let _ = p_start.send_event(UserEvent::Download { window, notice: DownloadNotice::Started(id) });
                    }
                    Some((id, path))
                }),
                progress: Rc::new(move |id, received, total| {
                    m_progress.borrow_mut().progress(id, received, total);
                    if let Some(window) = w_progress.get() {
                        let _ = p_progress
                            .send_event(UserEvent::Download { window, notice: DownloadNotice::Progress(id) });
                    }
                }),
                finish: Rc::new(move |id, success, path| {
                    m_finish.borrow_mut().finish(id, success, path);
                    if let Some(window) = w_finish.get() {
                        let _ =
                            p_finish.send_event(UserEvent::Download { window, notice: DownloadNotice::Finished(id) });
                    }
                }),
                by_url: Rc::new(move |url| m_url.borrow().running_for_url(url)),
            }
        };
        let _ = download_hooks; // keep helper signature available for clarity

        let views = Views::new(
            target,
            proxy.clone(),
            &paths,
            web_data_dir,
            layout,
            config.performance.hardware_acceleration,
            is_private,
            theme_colors,
            &title,
            &config.language,
            favicons,
            storage.clone(),
            hooks,
        )?;
        win_cell.set(Some(views.window_id()));

        let now = Instant::now();
        // Lazy userscripts: 0 allocation if userscripts.json doesn't exist; disabled in private windows.
        let userscripts = if is_private {
            UserScriptStore::default()
        } else {
            UserScriptStore::load_lazy(&paths.userscripts_file())
        };
        // Schedule one lightweight update check 15s after startup (zero cold-start cost, max 1x/24h).
        let pending_update_check = if !is_private && updater::should_auto_check(&config.updates, unix_now()) {
            Some(now + Duration::from_secs(updater::STARTUP_DELAY_SECS))
        } else {
            None
        };
        let pending_adblock_update = if !is_private && adblock::should_auto_update(&config.adblock, unix_now()) {
            Some(now + Duration::from_secs(updater::STARTUP_DELAY_SECS + 5))
        } else {
            None
        };
        let notes_text = if !is_private && config.new_tab.show_notes {
            std::fs::read_to_string(paths.notes_file()).unwrap_or_default()
        } else {
            String::new()
        };
        let wallpaper_loaded = (!is_private && config.new_tab.has_wallpaper)
            .then(|| std::fs::read(paths.wallpaper_file()).ok())
            .flatten()
            .map(|bytes| ("image/jpeg".to_string(), bytes));
        let maximized = views.is_maximized();
        if wallpaper_loaded.is_some() {
            views.set_wallpaper(wallpaper_loaded);
        }

        let mut browser = Self {
            views,
            tabs: TabManager::new(),
            startup_hardware_acceleration: config.performance.hardware_acceleration,
            config,
            paths,
            proxy,
            storage,
            storage_policy,
            private_profile,
            adblock,
            shared_privacy,
            session_seed: random_seed(),
            temp_http_allowed: HashSet::new(),
            https_upgraded: HashMap::new(),
            downloads,
            download_folder,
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
            notes_text,
            wallpaper_version: 1,
            detected_browsers: Vec::new(),
            power_status,
            system_dark,
            vault: None,
            side_panel_open: false,
            pending_clipboard_clear: None,
            fullscreen: false,
            maximized,
            chrome_ready: false,
            chrome_dirty: true,
            downloads_dirty: false,
            session_dirty: false,
            last_session_save: now,
            next_memory_check: now + memory::CHECK_INTERVAL,
            pending_update_check,
            update_checking: false,
            pending_adblock_update,
            overlay: OverlayState::default(),
            find: FindState::default(),
            pending_sleep: HashMap::new(),
            queries: HashMap::new(),
            next_tag: 1,
            clearing: None,
            context_menu: None,
            exit_requested: false,
            shut_down: false,
        };
        browser.sync_titlebar_metrics();
        browser.restore_session(session);
        if !is_private {
            browser.query(QueryTarget::Startup, Query::ZoomLevels);
            browser.query(QueryTarget::BookmarkCache, Query::Bookmarks { text: String::new() });
            browser.query(QueryTarget::BookmarkCache, Query::BookmarkFolders);
            browser.query(QueryTarget::BookmarkCache, Query::LatestImportBatch);
            let origins: Vec<String> = {
                let set: HashSet<String> =
                    browser.tabs.tabs().iter().filter_map(|t| favicons::origin_of(&t.url)).collect();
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
        let mut val = serde_json::to_value(&self.config.appearance).unwrap_or_else(|_| serde_json::json!({}));
        if let Some(obj) = val.as_object_mut() {
            obj.insert("resolvedTheme".to_string(), serde_json::json!(self.resolved_theme()));
            obj.insert("energySaverActive".to_string(), serde_json::json!(self.energy_saver_active()));
        }
        val
    }

    pub(super) fn refresh_power_status(&mut self) -> bool {
        let was_active = self.energy_saver_active();
        let next = power_status_from(platform::system_power());
        if next != self.power_status {
            self.power_status = next;
            self.chrome_dirty = true;
        }
        let now_active = self.energy_saver_active();
        if now_active != was_active {
            self.chrome_dirty = true;
            self.broadcast_appearance_to_internal_pages();
            if self.overlay.panel.is_some() {
                self.overlay.refresh_pending = true;
            }
            return true;
        }
        false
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
        ] {
            for tab_id in self.tabs_showing(page) {
                if let Some(cap) = page_cap(page) {
                    self.send_page_state(tab_id, cap);
                }
            }
        }
    }

    fn effective_sleep_policy(&self) -> memory::SleepPolicy {
        let base = self.config.performance.sleep_policy();
        let user_mins = if base.enabled { base.after.duration().map(|d| d.as_secs() / 60) } else { None };
        let eff_mins = energy::effective_sleep_minutes(user_mins, self.energy_saver_active());
        match eff_mins {
            None => memory::SleepPolicy {
                enabled: false,
                after: SleepAfter::Never,
                keep_pinned_awake: base.keep_pinned_awake,
            },
            Some(m) => {
                let after = match m {
                    0..=5 => SleepAfter::Minutes5,
                    6..=10 => SleepAfter::Minutes10,
                    11..=15 => SleepAfter::Minutes15,
                    16..=30 => SleepAfter::Minutes30,
                    _ => SleepAfter::Hour1,
                };
                memory::SleepPolicy { enabled: true, after, keep_pinned_awake: base.keep_pinned_awake }
            }
        }
    }

    /// Take ownership of the ephemeral private profile directory so the caller
    /// can drop `Browser` (releasing WebView/WebContext handles) before wiping disk.
    pub fn take_private_profile(&mut self) -> Option<PrivateProfile> {
        self.private_profile.take()
    }

    /// Restore saved tabs as *sleeping* (no web view, almost no memory); only
    /// the previously active tab is loaded. Shows `mbrowser://welcome` on first launch.
    fn restore_session(&mut self, session: Session) {
        let now = Instant::now();
        if !self.is_private() && !self.config.onboarding_completed {
            self.open_tab(&InternalPage::Welcome.display_url(), Placement::End);
            return;
        }
        if !self.is_private() {
            match self.config.startup_behavior {
                StartupBehavior::Restore if self.config.performance.restore_tabs && !session.tabs.is_empty() => {
                    let mut ids = Vec::with_capacity(session.tabs.len());
                    for t in session.tabs.iter().filter(|t| navigation::normalize_url(&t.url).is_some()) {
                        let id = self.tabs.open(&t.url, &t.title, Placement::End, t.pinned, true, now);
                        if let Some(tab) = self.tabs.get_mut(id) {
                            tab.scroll = t.scroll.map(|[x, y]| (x, y));
                        }
                        ids.push(id);
                    }
                    if let Some(&id) = ids.get(session.active_index.min(ids.len().saturating_sub(1))) {
                        self.activate_tab(id);
                        return;
                    }
                }
                StartupBehavior::Pages if !self.config.startup_pages.is_empty() => {
                    let pages = self.config.startup_pages.clone();
                    let mut first = None;
                    for p in pages {
                        let id = self.tabs.open(&p, "", Placement::End, false, true, now);
                        if first.is_none() {
                            first = Some(id);
                        }
                    }
                    if let Some(id) = first {
                        self.activate_tab(id);
                        return;
                    }
                }
                _ => {}
            }
        }
        let home = self.config.home_page.clone();
        self.open_tab(&home, Placement::End);
    }

    fn layout(&self) -> Layout {
        let expanded = self.tabs.active().is_some_and(|t| is_new_tab(&t.url));
        Layout {
            chrome_height: self.config.appearance.chrome_height_for(expanded),
            sidebar_side: sidebar_side_for(self.config.appearance.layout),
            sidebar_width: self.config.appearance.sidebar_width_px(),
            fullscreen: self.fullscreen,
            expanded,
        }
    }

    pub fn sync_titlebar_metrics(&self) {
        let drag_height = match (self.config.appearance.layout, self.config.appearance.density) {
            (LayoutMode::Standard, crate::config::Density::Comfortable) => 40,
            (LayoutMode::Standard, crate::config::Density::Compact) => 34,
            (_, crate::config::Density::Comfortable) => 44,
            (_, crate::config::Density::Compact) => 38,
        };
        let right_reserved = if platform::CUSTOM_WINDOW_CONTROLS { 138 } else { 44 };
        let left_reserved = platform::MACOS_TRAFFIC_LIGHTS_PAD + 200;
        self.views.set_titlebar_metrics(TitlebarMetrics {
            drag_height,
            left_reserved,
            right_reserved,
            fullscreen: self.fullscreen,
            maximized: self.maximized,
        });
    }

    pub fn on_window_focused(&mut self) {
        if self.views.overlay_visible() {
            self.views.focus_overlay();
        } else {
            self.focus_active();
        }
    }

    pub fn exit_requested(&self) -> bool {
        self.exit_requested
    }

    pub fn relayout(&mut self) {
        let layout = self.layout();
        self.views.relayout(layout);
        self.sync_titlebar_metrics();
        self.reposition_overlay();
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
    /// Returns `(final_url, upgraded_from_http_original)`.
    fn preprocess_navigation_url(&self, raw_url: &str) -> (String, Option<String>) {
        if !is_web(raw_url) {
            return (raw_url.to_string(), None);
        }
        let stripped = if self.config.privacy.strip_tracking_params {
            privacy::strip_tracking_params(raw_url)
        } else {
            raw_url.to_string()
        };
        if let Some(upgraded) = privacy::https_upgrade_target(
            &stripped,
            self.config.privacy.https_only,
            &self.temp_http_allowed,
            &self.config.privacy.site_exceptions,
        ) {
            return (upgraded, Some(stripped));
        }
        (stripped, None)
    }

    fn open_tab(&mut self, display_url: &str, placement: Placement) -> TabId {
        let (final_url, upgraded_from) = self.preprocess_navigation_url(display_url);
        let id = self.tabs.open(&final_url, "", placement, false, true, Instant::now());
        if let Some(orig) = upgraded_from {
            self.https_upgraded.insert(id, (orig, final_url));
        }
        self.refresh_favicon(id);
        self.activate_tab(id);
        id
    }

    fn activate_tab(&mut self, id: TabId) {
        if let Some(activation) = self.tabs.activate(id, Instant::now()) {
            self.apply_activation(activation);
        }
    }

    /// Native hooks for a website tab: engine signals become events.
    fn tab_hooks(&self, id: TabId) -> TabHooks {
        let proxy = self.proxy.clone();
        let window = self.views.window_id();
        let blocker = Rc::clone(&self.adblock);
        let filter = Rc::clone(&self.adblock);
        let priv_ref = Rc::clone(&self.shared_privacy);
        TabHooks {
            signal: Rc::new(move |signal| {
                let _ = proxy.send_event(UserEvent::Tab { window, tab: id, signal });
            }),
            block: Rc::new(move |url, page, kind| blocker.check(url, page, kind)),
            filter_active: Rc::new(move |page| !filter.is_inactive_on(page)),
            privacy_policy: Rc::new(move || {
                let p = priv_ref.borrow();
                PrivacyRequestPolicy {
                    gpc: p.global_privacy_control,
                    dnt: p.do_not_track,
                    strict_referrer: p.strict_referrer,
                    clipboard_permissions_guard: p.clipboard_permissions_guard,
                    block_beacon_ping: p.block_beacon_ping,
                }
            }),
        }
    }

    /// Create the engine view for a tab (never for the New Tab page).
    pub(super) fn create_view(&mut self, id: TabId, url: &str, visible: bool) -> bool {
        if is_new_tab(url) {
            return false;
        }
        let hooks = self.tab_hooks(id);
        let layout = self.layout();
        let host = navigation::host_of(url);
        let privacy_opts = TabPrivacyOptions {
            block_third_party_cookies: self.config.privacy.block_third_party_cookies,
            block_webgl: self.config.privacy.is_webgl_blocked(host.as_deref()),
            webrtc_ip_protection: self.config.privacy.webrtc_ip_protection,
        };
        let privacy_script = if ViewKind::for_url(url) == ViewKind::Web {
            privacy::build_protection_script(&self.config.privacy, host.as_deref(), self.session_seed)
        } else {
            String::new()
        };
        if let Err(e) =
            self.views.create_tab_view(id, url, visible, layout, hooks, privacy_opts, &privacy_script)
        {
            tracing::error!("could not load tab {id}: {e}");
            return false;
        }
        self.tabs.set_loading(id, true);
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
        self.hide_overlay();
        let stay_in_split = self.tabs.split_view().is_some_and(|sv| sv.primary == act.current || sv.secondary == act.current);
        if !stay_in_split
            && let Some(sv) = self.tabs.split_view()
        {
            self.tabs.exit_split();
            self.views.set_split(None);
            for tid in [sv.primary, sv.secondary] {
                if tid != act.current {
                    let can_suspend =
                        self.tabs.get(tid).is_some_and(|t| !t.playing_audio && !t.loading && !is_new_tab(&t.url));
                    self.views.set_tab_visible(tid, false, can_suspend);
                }
            }
        }
        if let Some(prev) = act.previous
            && !(stay_in_split && self.tabs.is_in_split(prev))
        {
            // Suspend finished, non-audio web tabs when hidden; keep loading tabs running until done.
            let can_suspend =
                self.tabs.get(prev).is_some_and(|t| !t.playing_audio && !t.loading && !is_new_tab(&t.url));
            self.views.set_tab_visible(prev, false, can_suspend);
        }
        let url = self.tabs.get(act.current).map(|t| t.url.clone()).unwrap_or_default();
        if self.views.has_view(act.current) {
            self.views.set_tab_visible(act.current, true, false);
        } else if !is_new_tab(&url) {
            self.create_view(act.current, &url, true);
        }
        if stay_in_split {
            self.sync_split_views();
        } else {
            self.views.set_split(self.tabs.split_view());
            self.relayout();
        }
        if is_new_tab(&url) {
            self.focus_address_bar();
        }
        self.mark_changed();
    }

    fn sync_split_views(&mut self) {
        let split = self.tabs.split_view();
        self.views.set_split(split);
        if let Some(sv) = split {
            let active = self.tabs.active_id();
            for tid in [sv.primary, sv.secondary] {
                let Some(url) = self.tabs.get(tid).map(|t| t.url.clone()) else { continue };
                if !is_new_tab(&url) {
                    if let Some(tab) = self.tabs.get_mut(tid)
                        && tab.state == TabState::Sleeping
                    {
                        tab.state = if active == Some(tid) { TabState::Active } else { TabState::Background };
                    }
                    if self.views.has_view(tid) {
                        self.views.set_tab_visible(tid, true, false);
                    } else {
                        self.create_view(tid, &url, true);
                    }
                }
            }
            if let Some(act) = active.filter(|&a| a == sv.primary || a == sv.secondary)
                && self.views.has_view(act)
            {
                self.views.focus_tab(act);
            }
        }
        self.relayout();
    }

    fn enter_split_view(&mut self, primary: TabId, secondary: TabId, orientation: SplitOrientation) {
        let old_split = self.tabs.split_view();
        if !self.tabs.enter_split(primary, secondary, orientation) {
            return;
        }
        if let Some(old) = old_split {
            for tid in [old.primary, old.secondary] {
                if tid != primary && tid != secondary && self.tabs.active_id() != Some(tid) {
                    let can_suspend =
                        self.tabs.get(tid).is_some_and(|t| !t.playing_audio && !t.loading && !is_new_tab(&t.url));
                    self.views.set_tab_visible(tid, false, can_suspend);
                }
            }
        }
        let active = self.tabs.active_id();
        if active != Some(primary) && active != Some(secondary) {
            self.activate_tab(primary);
        } else {
            self.sync_split_views();
            self.mark_changed();
        }
    }

    fn exit_split_view(&mut self) {
        let old_split = self.tabs.split_view();
        if !self.tabs.exit_split() {
            return;
        }
        self.views.set_split(None);
        if let Some(sv) = old_split {
            let active = self.tabs.active_id();
            for tid in [sv.primary, sv.secondary] {
                if Some(tid) != active {
                    let can_suspend =
                        self.tabs.get(tid).is_some_and(|t| !t.playing_audio && !t.loading && !is_new_tab(&t.url));
                    self.views.set_tab_visible(tid, false, can_suspend);
                }
            }
        }
        self.relayout();
        self.mark_changed();
    }

    fn swap_split_view(&mut self) {
        if self.tabs.swap_split() {
            self.views.set_split(self.tabs.split_view());
            self.relayout();
            self.mark_changed();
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
            && let Some(other) = self.tabs.next_id_after(active, true).filter(|&o| o != active)
        {
            self.enter_split_view(active, other, SplitOrientation::Horizontal);
        }
    }

    fn close_tab(&mut self, id: TabId) {
        if self.tabs.get(id).is_none() {
            return;
        }
        if self.tabs.len() == 1 {
            if self.config.tabs.close_window_with_last_tab || self.is_private() {
                self.exit_requested = true;
                return;
            }
            // Keep the window open with a fresh New Tab.
            let home = InternalPage::NewTab.display_url();
            self.open_tab(&home, Placement::End);
        }
        if self.find.tab == Some(id) {
            self.close_find();
        }
        let old_split = self.tabs.split_view();
        self.pending_sleep.remove(&id);
        self.blocked_urls.remove(&id);
        self.blocked_network_by_tab.remove(&id);
        self.blocked_cosmetic_by_tab.remove(&id);
        self.https_upgraded.remove(&id);
        if let Some(outcome) = self.tabs.close(id, Instant::now()) {
            self.views.destroy_tab_view(id);
            self.views.set_split(self.tabs.split_view());
            if let Some(act) = outcome.activation {
                self.apply_activation(act);
            } else if let Some(sv) = old_split
                && self.tabs.split_view().is_none()
            {
                let active = self.tabs.active_id();
                for tid in [sv.primary, sv.secondary] {
                    if tid != id && Some(tid) != active {
                        let can_suspend =
                            self.tabs.get(tid).is_some_and(|t| !t.playing_audio && !t.loading && !is_new_tab(&t.url));
                        self.views.set_tab_visible(tid, false, can_suspend);
                    }
                }
                self.relayout();
            }
        }
        self.mark_changed();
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
        if self.views.kind(id) == Some(ViewKind::Web)
            && self.views.eval_tab_with_result(id, page_scripts::SLEEP_PROBE, ScriptKind::SleepProbe)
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
        let Some(tab) = self.tabs.get_mut(id) else { return };
        if let Some(p) = probe {
            if p.playing_media && !pending.force {
                // Media that the engine did not report as audio: keep it awake.
                tab.playing_audio = true;
                self.chrome_dirty = true;
                return;
            }
            tab.scroll = (p.scroll.0 > 0.0 || p.scroll.1 > 0.0).then_some(p.scroll);
        }
        if self.tabs.set_sleeping(id) {
            self.views.destroy_tab_view(id);
            tracing::debug!("tab {id} is now sleeping");
            self.mark_changed();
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
            TabAction::ToggleMute => {
                let muted = !tab.muted;
                if let Some(t) = self.tabs.get_mut(id) {
                    t.muted = muted;
                }
                self.views.set_muted(id, muted);
                self.chrome_dirty = true;
            }
            TabAction::Sleep => self.sleep_tab(id, true),
            TabAction::Close => self.close_tab(id),
            TabAction::CloseOthers => {
                for other in self.tabs.others_to_close(id) {
                    self.close_tab(other);
                }
                self.activate_tab(id);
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
                let active = self.tabs.active_id();
                let pair = match active {
                    Some(act) if act != id => Some((act, id)),
                    _ => self.tabs.next_id_after(id, true).filter(|&o| o != id).map(|o| (id, o)),
                };
                if let Some((primary, secondary)) = pair {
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
        let (processed_url, upgraded_from) = self.preprocess_navigation_url(display_url);
        let display_url = processed_url.as_str();
        let Some(id) = tab.filter(|id| self.tabs.get(*id).is_some()) else {
            self.open_tab(display_url, Placement::End);
            return;
        };
        if let Some(orig) = upgraded_from {
            self.https_upgraded.insert(id, (orig, display_url.to_string()));
        } else {
            self.https_upgraded.remove(&id);
        }
        let old_url = self.tabs.get(id).map(|t| t.url.clone()).unwrap_or_default();
        let is_active = self.tabs.active_id() == Some(id);
        if self.find.tab == Some(id) {
            self.close_find();
        }
        if record_history && let Some(t) = self.tabs.get_mut(id) {
            t.push_history(&old_url, display_url);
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
            self.views.destroy_tab_view(id);
            self.tabs.set_loading(id, false);
            self.tabs.set_history(id, false, false);
        } else if current_kind == Some(target_kind) && !(target_kind == ViewKind::Web && host_changed && has_site_ex) {
            if let Some(view) = self.views.view(id)
                && let Err(e) = view.load_url(&protocol::to_load_url(display_url))
            {
                tracing::warn!("load failed: {e}");
            }
            self.views.focus_tab(id);
            if let Some(t) = self.tabs.get_mut(id) {
                t.update_nav_flags(false, false);
            }
        } else {
            // New view: different kind, per-site exception change, or no view yet (New Tab / asleep).
            self.views.destroy_tab_view(id);
            self.tabs.set_history(id, false, false);
            if is_active {
                self.create_view(id, display_url, true);
            } else {
                self.activate_tab(id);
            }
        }
        if is_active {
            self.relayout();
            if is_new_tab(display_url) {
                self.focus_address_bar();
            }
        }
        self.mark_changed();
    }

    fn navigate(&mut self, tab: Option<TabId>, input: &str) {
        let search = &self.config.search;
        if let Some(target) = navigation::resolve_input(input, search.engine, &search.custom_url) {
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
            self.with_active_view(|v| v.go_back());
            return;
        }
        let back = self.tabs.get_mut(id).and_then(|t| t.pop_back());
        if let Some(url) = back {
            self.load_in_tab_inner(Some(id), &url, false);
            self.chrome_dirty = true;
        }
    }

    fn go_forward(&mut self) {
        let Some(id) = self.tabs.active_id() else { return };
        let is_web_view = self.views.kind(id) == Some(ViewKind::Web);
        let view_can = is_web_view && self.views.view(id).is_some_and(|v| v.can_go_forward().unwrap_or(false));
        if view_can {
            self.with_active_view(|v| v.go_forward());
            return;
        }
        let next = self.tabs.get_mut(id).and_then(|t| t.pop_forward());
        if let Some(url) = next {
            self.load_in_tab_inner(Some(id), &url, false);
            self.chrome_dirty = true;
        }
    }

    fn reload(&mut self) {
        self.with_active_view(|v| v.reload());
    }

    fn toggle_fullscreen(&mut self) {
        self.fullscreen = !self.fullscreen;
        let mode = self.fullscreen.then_some(Fullscreen::Borderless(None));
        self.views.window.set_fullscreen(mode);
        self.hide_overlay();
        self.relayout();
        self.chrome_dirty = true;
    }

    fn select_tab(&mut self, id: Option<TabId>) {
        if let Some(id) = id {
            self.activate_tab(id);
        }
    }

    fn shortcut(&mut self, action: Shortcut) {
        let active = self.tabs.active_id();
        match action {
            Shortcut::NewTab => {
                self.open_tab(&InternalPage::NewTab.display_url(), Placement::End);
                self.focus_address_bar();
            }
            Shortcut::NewPrivateWindow => {
                let _ = self.proxy.send_event(UserEvent::OpenPrivateWindow);
            }
            Shortcut::CloseTab => {
                if let Some(id) = active {
                    self.close_tab(id);
                }
            }
            Shortcut::ReopenClosedTab => self.reopen_closed(),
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
                if self.config.appearance.layout.is_sidebar() {
                    let mut next = self.config.clone();
                    next.appearance.sidebar_collapsed = !next.appearance.sidebar_collapsed;
                    self.apply_config(next);
                }
            }
            Shortcut::TabSearch => self.open_tab_search(),
            Shortcut::ToggleSplit => self.toggle_split_view(),
            Shortcut::ToggleSidePanel => {
                self.side_panel_open = !self.side_panel_open;
                self.chrome_dirty = true;
            }
            Shortcut::OpenSettings => self.open_internal(InternalPage::Settings),
            Shortcut::ToggleFullscreen => self.toggle_fullscreen(),
            Shortcut::Find => self.open_find(),
            Shortcut::ZoomIn => self.zoom_active(1),
            Shortcut::ZoomOut => self.zoom_active(-1),
            Shortcut::ZoomReset => self.zoom_active(0),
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
            Shortcut::Escape => {
                if self.views.overlay_visible() {
                    self.hide_overlay();
                    if let Some(id) = active {
                        self.views.focus_tab(id);
                    }
                } else if self.find.tab.is_some() {
                    self.close_find();
                }
            }
            n => self.select_tab(n.tab_number().and_then(|n| self.tabs.nth(n))),
        }
    }

    fn focus_address_bar(&mut self) {
        if self.fullscreen && !self.layout().expanded {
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
            UserEvent::TitleChanged { tab, title, .. } => self.on_title(tab, &title),
            UserEvent::PageLoad { tab, finished, url, .. } => self.on_page_load(tab, finished, &url),
            UserEvent::NewWindowRequested { opener, url, .. } => self.on_new_window(opener, &url),
            UserEvent::CrossNavigate { tab, url, .. } => {
                let display = protocol::to_display_url(&url);
                let ok = is_new_tab(&display) || !protocol::is_internal(&display);
                if ok && self.tabs.get(tab).is_some() {
                    self.load_in_tab(Some(tab), &display);
                }
            }
            UserEvent::Tab { tab, signal, .. } => self.on_tab_signal(tab, signal),
            UserEvent::Script { tab, kind, result, .. } => self.on_script(tab, kind, &result),
            UserEvent::Storage(event) => self.on_storage(event),
            UserEvent::Download { notice, .. } => self.on_download(notice),
            UserEvent::DataCleared { ok, .. } => self.clear_step_done(ok),
            UserEvent::Menu(id) => {
                self.context_menu = None;
                if let Some((action, tab)) = TabAction::parse_menu_id(&id) {
                    self.tab_action(tab, action);
                }
            }
            UserEvent::UpdateChecked { manual, reply, outcome, .. } => {
                self.on_update_checked(manual, reply, outcome);
            }
            UserEvent::MigrationLoaded { tab, cap, payload, .. } => {
                self.on_migration_loaded(tab, cap, *payload);
            }
            UserEvent::MigrationProgress { tab, cap, stage, percent, .. } => {
                self.on_migration_progress(tab, cap, &stage, percent);
            }
            UserEvent::MigrationPreview { tab, cap, preview, .. } => {
                self.on_migration_preview(tab, cap, preview);
            }
            UserEvent::AdblockUpdated { reply, result, .. } => {
                self.on_adblock_updated(reply, result);
            }
            UserEvent::WindowSignal { signal, .. } => match signal {
                WindowEventSignal::NavigateBack => self.go_back(),
                WindowEventSignal::NavigateForward => self.go_forward(),
                WindowEventSignal::Shortcut(name) => {
                    if let Ok(action) = serde_json::from_value::<Shortcut>(serde_json::Value::String(name)) {
                        self.shortcut(action);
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
            },
            UserEvent::OpenPrivateWindow => {}
        }
    }

    fn on_title(&mut self, tab: TabId, title: &str) {
        if self.tabs.get(tab).is_none() || !self.views.has_view(tab) {
            return;
        }
        let title = title.trim();
        self.tabs.set_title(tab, title);
        // Single-page apps change the URL without a page load; the title
        // change is a cheap moment to resync it.
        if let Some(Ok(url)) = self.views.view(tab).map(|v| v.url()) {
            let display = protocol::to_display_url(&url);
            if !display.is_empty() && display != "about:blank" {
                self.tabs.set_url(tab, &display);
            }
        }
        if self.storage_policy.allows_history_write()
            && let Some(t) = self.tabs.get(tab)
            && is_web(&t.url)
            && !title.is_empty()
        {
            self.storage.send(Job::SetTitle { url: t.url.clone(), title: title.to_string() });
        }
        self.mark_changed();
    }

    fn on_page_load(&mut self, tab: TabId, finished: bool, url: &str) {
        if self.tabs.get(tab).is_none() || !self.views.has_view(tab) {
            return;
        }
        let display = protocol::to_display_url(url);
        self.tabs.set_loading(tab, !finished);
        if !display.is_empty() && display != "about:blank" {
            let origin_changed =
                self.tabs.get(tab).map(|t| favicons::origin_of(&t.url)) != Some(favicons::origin_of(&display));
            self.tabs.set_url(tab, &display);
            if origin_changed {
                self.refresh_favicon(tab);
            }
        }
        if let Some(view) = self.views.view(tab) {
            let back = view.can_go_back().unwrap_or(false);
            let forward = view.can_go_forward().unwrap_or(false);
            self.tabs.set_history(tab, back, forward);
        }
        if !finished {
            if let Some(t) = self.tabs.get_mut(tab) {
                t.blocked = 0;
                t.playing_audio = false;
            }
            self.blocked_urls.remove(&tab);
            self.blocked_network_by_tab.remove(&tab);
            self.blocked_cosmetic_by_tab.remove(&tab);
            if self.find.tab == Some(tab) {
                self.close_find();
            }
            self.apply_site_zoom(tab, &display, false);
        } else if let Some(t) = self.tabs.get(tab) {
            let url = t.url.clone();
            let title = t.title.clone();
            let scroll = t.scroll;
            if is_web(&url) {
                // HTTPS upgrade succeeded cleanly.
                if url.starts_with("https://") {
                    self.https_upgraded.remove(&tab);
                }
                self.probe_blocked(tab);
                // Domain-specific lightweight cosmetic element hiding (pure CSS, zero scripts).
                if let Some((css, count)) = self.adblock.cosmetic_rules_for(&url) {
                    let css_json = serde_json::to_string(&css).unwrap_or_else(|_| "\"\"".into());
                    let js = format!(
                        "(function(){{var s=document.getElementById('mb-cosmetic');if(!s){{s=document.createElement('style');s.id='mb-cosmetic';(document.head||document.documentElement).appendChild(s);}}s.textContent={css_json};}})();"
                    );
                    self.views.eval_tab(tab, &js);
                    let c = u32::try_from(count).unwrap_or(u32::MAX);
                    self.adblock.record_cosmetic_hidden(count as u64);
                    self.blocked_cosmetic_by_tab.insert(tab, c);
                    if let Some(t_mut) = self.tabs.get_mut(tab) {
                        t_mut.blocked = t_mut.blocked.saturating_add(c);
                    }
                }
                if self.storage_policy.allows_history_write() {
                    self.storage.send(Job::RecordVisit { url: url.clone(), title });
                }
                if self.storage_policy.allows_favicon_disk_write() {
                    self.views.eval_tab_with_result(tab, favicons::DISCOVERY_SCRIPT, ScriptKind::Favicon);
                }
                // Inject matching lightweight Userscripts / Custom CSS (zero cost when empty).
                if !self.userscripts.is_empty()
                    && let Some(js) = crate::userscripts::build_injection_script(&self.userscripts.rules, &url)
                {
                    self.views.eval_tab(tab, &js);
                }
                // Inject hover preloading (0 bytes when Off / Private / Energy Saver) and
                // customized web-content fonts (external web pages ONLY, never internal chrome/NTP).
                if self.views.kind(tab) == Some(ViewKind::Web) {
                    let preload_js = preload::build_hover_preload_script(
                        self.config.performance.preload.mode,
                        self.is_private(),
                        self.energy_saver_active(),
                    );
                    if !preload_js.is_empty() {
                        self.views.eval_tab(tab, &preload_js);
                    }
                    if let Some(fonts_js) =
                        build_web_fonts_script(self.config.appearance.web_font_size, &self.config.appearance.web_fonts)
                    {
                        self.views.eval_tab(tab, &fonts_js);
                    }
                }
            }
            if let Some((x, y)) = scroll {
                self.views.eval_tab(tab, &page_scripts::restore_scroll(x, y));
                if let Some(t) = self.tabs.get_mut(tab) {
                    t.scroll = None;
                }
            }
            if self.tabs.active_id() != Some(tab)
                && !self.tabs.is_in_split(tab)
                && self.tabs.get(tab).is_some_and(|t| !t.playing_audio && !is_new_tab(&t.url))
            {
                self.views.set_tab_visible(tab, false, true);
            }
        }
        self.mark_changed();
    }

    fn on_new_window(&mut self, opener: TabId, url: &str) {
        let display = protocol::to_display_url(url);
        // Websites may only open websites.
        if is_web(&display) {
            let placement = match self.config.tabs.placement {
                NewTabPlacement::Next if self.tabs.get(opener).is_some() => Placement::After(opener),
                _ => Placement::End,
            };
            if self.config.tabs.focus_new_tab {
                self.open_tab(&display, placement);
            } else {
                let (final_url, upgraded_from) = self.preprocess_navigation_url(&display);
                let id = self.tabs.open(&final_url, "", placement, false, true, Instant::now());
                if let Some(orig) = upgraded_from {
                    self.https_upgraded.insert(id, (orig, final_url));
                }
                self.refresh_favicon(id);
                self.mark_changed();
            }
        }
    }

    fn on_tab_signal(&mut self, id: TabId, signal: TabSignal) {
        if self.tabs.get(id).is_none() {
            return;
        }
        match signal {
            TabSignal::PlayingAudio(playing) => {
                if let Some(t) = self.tabs.get_mut(id) {
                    t.playing_audio = playing;
                }
                self.chrome_dirty = true;
            }
            TabSignal::Blocked => {
                if let Some(t) = self.tabs.get_mut(id) {
                    t.blocked = t.blocked.saturating_add(1);
                }
                *self.blocked_network_by_tab.entry(id).or_insert(0) += 1;
                if self.tabs.active_id() == Some(id) {
                    self.chrome_dirty = true;
                    if self.overlay.panel == Some(overlay::PanelKind::Shield) {
                        self.overlay.refresh_pending = true;
                    }
                }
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
            TabSignal::OpenTab(url) => self.on_new_window(id, &url),
            TabSignal::CloseRequested => self.close_tab(id),
            TabSignal::HttpsUpgradeFailed(failed_url) => {
                if let Some((orig_http, upgraded)) = self.https_upgraded.remove(&id)
                    && (failed_url == upgraded || navigation::host_of(&failed_url) == navigation::host_of(&upgraded))
                {
                    let encoded = utf8_percent_encode(&orig_http, NON_ALPHANUMERIC).to_string();
                    let warn_url = format!("{}?url={encoded}", InternalPage::HttpsWarning.display_url());
                    self.load_in_tab(Some(id), &warn_url);
                }
            }
        }
    }

    fn on_script(&mut self, tab: TabId, kind: ScriptKind, result: &str) {
        match kind {
            ScriptKind::SleepProbe => {
                let probe = page_scripts::parse_sleep_probe(result);
                self.finish_sleep(tab, probe);
            }
            ScriptKind::Favicon => {
                if !self.storage_policy.allows_favicon_disk_write() {
                    return;
                }
                let Some(page) = self.tabs.get(tab).map(|t| t.url.clone()) else { return };
                let declared = page_scripts::parse_string(result).unwrap_or_default();
                let (Some(origin), Some(icon_url)) =
                    (favicons::origin_of(&page), favicons::choose_icon_url(&page, &declared))
                else {
                    return;
                };
                self.storage.send(Job::CheckFavicon { origin, icon_url });
            }
            ScriptKind::Find => self.on_find_result(tab, result),
            ScriptKind::BlockProbe => self.on_block_probe(tab, result),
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
        let seen = self.blocked_urls.entry(tab).or_default();
        let before = seen.len();
        for (url, kind) in page_scripts::parse_block_probe(result) {
            if !seen.contains(&url) && self.adblock.check(&url, &page, kind) {
                seen.insert(url);
            }
        }
        if seen.len() == before {
            return;
        }
        let count = u32::try_from(seen.len()).unwrap_or(u32::MAX);
        if let Some(t) = self.tabs.get_mut(tab) {
            t.blocked = count;
        }
        if self.tabs.active_id() == Some(tab) {
            self.chrome_dirty = true;
            if self.overlay.panel == Some(overlay::PanelKind::Shield) {
                self.overlay.refresh_pending = true;
            }
        }
    }

    fn on_ipc(&mut self, source: Source, url: &str, body: &str) {
        let cap = Capability::of(source, url);
        let token = match source {
            Source::Tab(id) => self.views.token(id),
            Source::Chrome | Source::Overlay => None,
        };
        match ipc::authorize(cap, body, token) {
            Ok(msg) => self.dispatch(source, cap, msg),
            Err(reason) => tracing::warn!("rejected IPC message from {source:?} ({url}): {reason:?}"),
        }
    }

    fn dispatch(&mut self, source: Source, cap: Capability, msg: IpcMessage) {
        let source_tab = match source {
            Source::Tab(id) => Some(id),
            Source::Chrome | Source::Overlay => None,
        };
        match msg {
            IpcMessage::Ready => {
                self.chrome_ready = true;
                self.chrome_dirty = true;
            }
            IpcMessage::NewTab { url } => {
                let target = url.as_deref().and_then(|u| {
                    navigation::resolve_input(u, self.config.search.engine, &self.config.search.custom_url)
                });
                let url = target.map_or_else(|| InternalPage::NewTab.display_url(), |t| t.into_url());
                self.open_tab(&url, Placement::End);
            }
            IpcMessage::NewPrivateWindow => {
                let _ = self.proxy.send_event(UserEvent::OpenPrivateWindow);
            }
            IpcMessage::OpenUpdateRelease => self.open_update_release(),
            IpcMessage::DismissUpdate { version } | IpcMessage::SkipUpdateVersion { version } => {
                self.skip_update_version(version);
            }
            IpcMessage::WindowMinimize => self.views.minimize(),
            IpcMessage::WindowToggleMaximize => {
                let max = self.views.toggle_maximize();
                self.maximized = max;
                self.sync_titlebar_metrics();
                self.chrome_dirty = true;
            }
            IpcMessage::WindowClose => self.views.close_window(),
            IpcMessage::WindowDrag => self.views.start_drag(),
            IpcMessage::ToggleSidebar => {
                if self.config.appearance.layout.is_sidebar() {
                    let mut next = self.config.clone();
                    next.appearance.sidebar_collapsed = !next.appearance.sidebar_collapsed;
                    self.apply_config(next);
                }
            }
            IpcMessage::SetSidebarWidth { width } => {
                let mut next = self.config.clone();
                next.appearance.sidebar_width = width.clamp(160, 360);
                self.apply_config(next);
            }
            IpcMessage::SetTitlebarMetrics { drag_height, left_reserved, right_reserved } => {
                self.views.set_titlebar_metrics(TitlebarMetrics {
                    drag_height,
                    left_reserved,
                    right_reserved,
                    fullscreen: self.fullscreen,
                    maximized: self.maximized,
                });
            }
            IpcMessage::SaveNewTabPrefs { prefs } => {
                let mut next = self.config.clone();
                next.new_tab = prefs;
                self.apply_config(next);
            }
            IpcMessage::SaveNotes { text } => self.save_notes(&text),
            IpcMessage::SetNewTabWallpaper { data_url } => {
                self.save_wallpaper_data_url(source_tab.map(|t| (t, cap)), &data_url);
            }
            IpcMessage::ClearNewTabWallpaper => {
                self.clear_wallpaper(source_tab.map(|t| (t, cap)));
            }
            IpcMessage::ActivateTab { id } => {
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
            IpcMessage::UngroupTabs { id } => {
                if self.tabs.ungroup(id) {
                    self.mark_changed();
                }
            }
            IpcMessage::CloseTabGroup { id } => {
                let ids: Vec<TabId> =
                    self.tabs.tabs().iter().filter(|t| t.group_id == Some(id)).map(|t| t.id).collect();
                for tid in ids {
                    self.close_tab(tid);
                }
                self.tabs.ungroup(id);
                self.mark_changed();
            }
            IpcMessage::EnterSplitView { primary, secondary, orientation } => {
                self.enter_split_view(primary, secondary, orientation);
            }
            IpcMessage::ExitSplitView => self.exit_split_view(),
            IpcMessage::SwapSplitView => self.swap_split_view(),
            IpcMessage::SetSplitRatio { ratio } => self.set_split_ratio(ratio),
            IpcMessage::ToggleSidePanel => {
                self.side_panel_open = !self.side_panel_open;
                self.chrome_dirty = true;
            }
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
            IpcMessage::CheckUpdatesChannel { channel } => {
                self.check_updates_channel(channel, source_tab.map(|t| (t, cap)));
            }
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
            IpcMessage::CopySecret { text } => {
                if let Some(id) = source_tab {
                    self.copy_secret(id, cap, text);
                }
            }
            IpcMessage::TabContextMenu { id, x, y } => self.show_tab_menu(id, x, y),
            IpcMessage::TabAction { id, action } => self.tab_action(id, action),
            IpcMessage::Back => self.go_back(),
            IpcMessage::Forward => self.go_forward(),
            IpcMessage::Reload => self.reload(),
            IpcMessage::Stop => self.with_active_view(|v| v.evaluate_script("window.stop();")),
            IpcMessage::Home => {
                let home = self.config.home_page.clone();
                self.load_in_tab(self.tabs.active_id(), &home);
            }
            IpcMessage::OpenSettings => self.open_internal(InternalPage::Settings),
            IpcMessage::SleepInactiveTabs => {
                self.sleep_inactive_now();
                if let Some(id) = source_tab {
                    self.send_page_state(id, cap);
                }
            }
            IpcMessage::FocusPage => {
                self.hide_overlay();
                self.focus_active();
            }
            IpcMessage::MoveTab { id, index } => {
                if self.tabs.move_tab(id, index) {
                    self.mark_changed();
                }
            }
            IpcMessage::Suggest { text, x, y, width } => self.suggest(text, x, y, width),
            IpcMessage::SuggestSelect { index } => {
                self.views.eval_overlay(&format!("window.ov && window.ov.select({index});"));
            }
            IpcMessage::OpenPanel { panel, x, y } => self.open_panel(panel, x, y),
            IpcMessage::ZoomReset => self.zoom_active(0),
            IpcMessage::SaveQuickLinks { links } => {
                if !self.is_private() {
                    let mut next = self.config.clone();
                    next.quick_links = links;
                    self.apply_config(next);
                }
            }
            IpcMessage::OpenPage { page } => self.open_internal(page.page()),
            IpcMessage::Navigate { input } => {
                let from_chrome_ui = matches!(source, Source::Chrome | Source::Overlay);
                if from_chrome_ui {
                    self.hide_overlay();
                    self.views.eval_chrome("window.mb && window.mb.blurAddress();");
                }
                let tab = source_tab.or(self.tabs.active_id());
                self.navigate(tab, &input);
                if from_chrome_ui && let Some(id) = self.tabs.active_id() {
                    self.views.focus_tab(id);
                }
            }
            IpcMessage::CloseOverlay { focus } => {
                self.hide_overlay();
                if focus {
                    self.focus_active();
                }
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
            IpcMessage::SaveBookmark { title } => self.save_bookmark(&title),
            IpcMessage::RemoveBookmark { url } => {
                self.remove_bookmark(&url);
                if source == Source::Overlay {
                    self.hide_overlay();
                }
            }
            IpcMessage::SetSitePaused { paused } => self.set_site_paused(paused),
            IpcMessage::SetSiteException { pause_adblock, allow_fingerprinting, allow_webgl, allow_http } => {
                self.set_site_exception(pause_adblock, allow_fingerprinting, allow_webgl, allow_http);
            }
            IpcMessage::ReloadWithoutProtections => self.reload_without_protections(),
            IpcMessage::Shortcut { action, .. } => self.shortcut(action),
            IpcMessage::GetState => {
                if let Some(id) = source_tab {
                    self.send_page_state(id, cap);
                }
            }
            IpcMessage::SaveConfig { config } => {
                self.apply_config(*config);
                if let Some(id) = source_tab {
                    self.send_page_state(id, cap);
                }
            }
            IpcMessage::ResetConfig => {
                self.apply_config(Config::default());
                if let Some(id) = source_tab {
                    self.send_page_state(id, cap);
                }
            }
            IpcMessage::ClearBrowsingData { history, cache, cookies, downloads, favicons, site_prefs, range } => {
                self.clear_browsing_data(
                    source_tab.map(|t| (t, cap)),
                    history,
                    cache,
                    cookies,
                    downloads,
                    favicons,
                    site_prefs,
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
            IpcMessage::ImportFromBrowser { browser_id, bookmarks, history, quick_links } => {
                if let Some(id) = source_tab {
                    self.import_from_browser(id, cap, &browser_id, ImportOptions { bookmarks, history, quick_links });
                }
            }
            IpcMessage::PreviewBrowser { browser_id, history_range } => {
                if let Some(id) = source_tab {
                    self.preview_browser(id, cap, &browser_id, history_range);
                }
            }
            IpcMessage::ImportFromBrowserV3 {
                browser_id,
                bookmarks,
                preserve_folders,
                history,
                history_range,
                quick_links,
                search_engines,
                duplicate_policy,
            } => {
                if let Some(id) = source_tab {
                    self.import_from_browser_v3(
                        id,
                        cap,
                        &browser_id,
                        AdvancedImportOptions {
                            bookmarks,
                            preserve_folders,
                            history,
                            history_range,
                            quick_links,
                            search_engines,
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
            IpcMessage::UpdateAdblockLists => {
                self.start_adblock_list_update(source_tab.map(|t| (t, cap)));
            }
            IpcMessage::OpenDefaultApps => {
                let ok = platform::open_default_apps_settings();
                if let Some(id) = source_tab {
                    self.send_to_page(id, cap, &serde_json::json!({ "type": "defaultAppsOpened", "ok": ok }));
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
            IpcMessage::ExportPortableConfig => {
                if let Some(id) = source_tab {
                    self.export_portable_config(id, cap);
                }
            }
            IpcMessage::ImportPortableConfig { json } => {
                if let Some(id) = source_tab {
                    self.import_portable_config(id, cap, &json);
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
            IpcMessage::CheckForUpdates => {
                self.start_update_check(true, source_tab.map(|t| (t, cap)));
            }
            IpcMessage::HttpsWarningAction { action, url } => {
                let Some(id) = source_tab else { return };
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
                    self.storage.send(Job::DeleteHistory { url });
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
            IpcMessage::CreateBookmarkFolder { name, parent_id, is_toolbar } => {
                self.create_bookmark_folder(&name, parent_id, is_toolbar);
            }
            IpcMessage::RenameBookmarkFolder { id, name } => self.rename_bookmark_folder(id, &name),
            IpcMessage::DeleteBookmarkFolder { id } => self.delete_bookmark_folder(id),
            IpcMessage::MoveBookmarkToFolder { url, folder_id } => self.move_bookmark_to_folder(&url, folder_id),
            IpcMessage::RenameBookmark { url, title } => self.rename_bookmark(&url, &title),
            IpcMessage::GetDownloads => {
                if let Some(id) = source_tab {
                    if self.is_private() {
                        let items: Vec<serde_json::Value> =
                            self.downloads.borrow().items().iter().map(pages::download_json).collect();
                        self.send_to_page(id, cap, &serde_json::json!({ "type": "downloads", "items": items }));
                    } else {
                        self.query(QueryTarget::Page(id, cap), Query::Downloads { limit: pages::DOWNLOADS_PAGE });
                    }
                }
            }
            IpcMessage::OpenDownload { id } => self.open_download(&id, false),
            IpcMessage::ShowDownload { id } => self.open_download(&id, true),
            IpcMessage::RemoveDownload { id } => self.remove_download(&id),
            IpcMessage::ClearDownloads => self.clear_downloads(),
        }
    }

    fn show_tab_menu(&mut self, id: TabId, x: f64, y: f64) {
        let Some(tab) = self.tabs.get(id) else { return };
        let lang = self.config.language.as_str();
        let item = |action: TabAction, key: &str, enabled: bool| {
            muda::MenuItem::with_id(action.menu_id(id), i18n::t(lang, key), enabled, None)
        };
        let is_active = self.tabs.active_id() == Some(id);
        let pin_key = if tab.pinned { "tabMenu.unpinTab" } else { "tabMenu.pinTab" };
        let mute_key = if tab.muted { "tabMenu.unmuteTab" } else { "tabMenu.muteTab" };
        let can_sleep = !is_active && tab.state == TabState::Background && !is_new_tab(&tab.url) && !self.tabs.is_in_split(id);
        let has_others = !self.tabs.others_to_close(id).is_empty();
        let has_view = self.views.kind(id) == Some(ViewKind::Web);
        let in_group = tab.group_id.is_some();
        let can_split = self.tabs.len() >= 2;

        let menu = muda::Menu::new();
        let duplicate = item(TabAction::Duplicate, "tabMenu.duplicateTab", true);
        let pin = item(TabAction::TogglePin, pin_key, true);
        let mute = item(TabAction::ToggleMute, mute_key, has_view || tab.muted);
        let sleep = item(TabAction::Sleep, "tabMenu.sleepTab", can_sleep);
        let sep_group = muda::PredefinedMenuItem::separator();
        let add_group = muda::MenuItem::with_id(
            TabAction::AddToNewGroup.menu_id(id),
            t_or(lang, "tabMenu.addToNewGroup", "Add Tab to New Group"),
            !tab.pinned,
            None,
        );
        let remove_group = muda::MenuItem::with_id(
            TabAction::RemoveFromGroup.menu_id(id),
            t_or(lang, "tabMenu.removeFromGroup", "Remove from Group"),
            in_group,
            None,
        );
        let open_split = muda::MenuItem::with_id(
            TabAction::OpenInSplit.menu_id(id),
            t_or(lang, "tabMenu.openInSplit", "Open in Split View"),
            can_split,
            None,
        );
        let close = item(TabAction::Close, "tabMenu.closeTab", true);
        let close_others = item(TabAction::CloseOthers, "tabMenu.closeOtherTabs", has_others);
        let separator = muda::PredefinedMenuItem::separator();
        let result = menu.append_items(&[
            &duplicate,
            &pin,
            &mute,
            &sleep,
            &sep_group,
            &add_group,
            &remove_group,
            &open_split,
            &separator,
            &close,
            &close_others,
        ]);
        if let Err(e) = result {
            tracing::warn!("could not build tab menu: {e}");
            return;
        }
        self.hide_overlay();
        crate::platform::show_context_menu(&menu, &self.views.window, tao::dpi::LogicalPosition::new(x, y));
        self.context_menu = Some(menu);
    }

    // ------------------------------------------------------------------
    // Preferences
    // ------------------------------------------------------------------

    fn apply_config(&mut self, mut next: Config) {
        next.sanitize();
        if next.appearance.color_mode == ColorMode::System {
            self.system_dark = platform::system_prefers_dark();
        }
        let relayout = next.appearance.chrome_height() != self.config.appearance.chrome_height()
            || next.appearance.layout != self.config.appearance.layout
            || next.appearance.sidebar_width_px() != self.config.appearance.sidebar_width_px()
            || next.appearance.bookmarks_bar_mode != self.config.appearance.bookmarks_bar_mode;
        let theme_changed = next.appearance.theme != self.config.appearance.theme
            || next.appearance.color_mode != self.config.appearance.color_mode
            || next.appearance.custom_theme != self.config.appearance.custom_theme
            || next.appearance.accent_color != self.config.appearance.accent_color
            || next.appearance.corner_style != self.config.appearance.corner_style
            || next.appearance.border_intensity != self.config.appearance.border_intensity
            || next.appearance.ui_font != self.config.appearance.ui_font
            || next.appearance.ui_scale != self.config.appearance.ui_scale
            || next.appearance.motion != self.config.appearance.motion
            || next.performance.energy_saver != self.config.performance.energy_saver;
        let lang_changed = next.language != self.config.language;
        let filters_changed =
            next.adblock != self.config.adblock || next.privacy.paused_sites != self.config.privacy.paused_sites;
        let notes_turned_on = next.new_tab.show_notes && !self.config.new_tab.show_notes;
        self.adblock.configure(&next.adblock, &next.privacy.paused_sites);
        *self.shared_privacy.borrow_mut() = next.privacy.clone();
        let restore_changed = next.performance.restore_tabs != self.config.performance.restore_tabs;
        *self.download_folder.borrow_mut() = next.downloads.folder.clone();
        self.config = next;
        if notes_turned_on && self.notes_text.is_empty() && !self.is_private() {
            self.notes_text = std::fs::read_to_string(self.paths.notes_file()).unwrap_or_default();
        }
        if self.storage_policy.allows_config_write() {
            self.save_file(self.paths.config_file(), &self.config);
        }
        if theme_changed {
            self.views.set_window_theme(theme_colors_for(&self.config, self.is_private(), self.system_dark));
            // Propagate theme/appearance immediately to every open internal page & overlay.
            self.broadcast_appearance_to_internal_pages();
            if self.overlay.panel.is_some() {
                self.overlay.refresh_pending = true;
            }
        }
        if lang_changed {
            self.views.set_language(&self.config.language);
            self.broadcast_locale();
            if self.is_private() {
                let title = format!("{} — {}", branding::APP_NAME, i18n::t(&self.config.language, "chrome.privateBadge"));
                self.views.window.set_title(&title);
            }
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

        // Memory Saver only needs a timer when enabled (or Energy Saver battery mode
        // is watching a laptop battery) AND there is at least one awake background tab.
        let has_bg_awake = self.tabs.tabs().iter().any(|t| t.state == TabState::Background && !is_new_tab(&t.url));
        let battery_mode = matches!(
            self.config.performance.energy_saver.mode,
            EnergySaverMode::Below20 | EnergySaverMode::OnBattery
        );
        let eff_policy = self.effective_sleep_policy();
        let memory_active = has_bg_awake
            && ((eff_policy.enabled && eff_policy.after != SleepAfter::Never)
                || (battery_mode && self.power_status.has_battery));
        if memory_active {
            if now >= self.next_memory_check {
                self.next_memory_check = now + memory::CHECK_INTERVAL;
                if battery_mode {
                    self.refresh_power_status();
                }
                let policy = self.effective_sleep_policy();
                let due = memory::tabs_due_for_sleep(self.tabs.tabs(), &policy, now);
                for id in due {
                    if !self.tabs.is_in_split(id) {
                        self.sleep_tab(id, false);
                    }
                }
                self.flush();
            }
            push_deadline(self.next_memory_check);
        }

        if let Some((clear_at, _)) = &self.pending_clipboard_clear {
            if now >= *clear_at {
                if let Some((_, secret)) = self.pending_clipboard_clear.take() {
                    let secret_json = serde_json::to_string(&secret).unwrap_or_else(|_| "\"\"".to_string());
                    let js = format!(
                        "(function(){{try{{if(!navigator.clipboard)return;navigator.clipboard.readText().then(function(cur){{if(cur==={secret_json})return navigator.clipboard.writeText('');}}).catch(function(){{navigator.clipboard.writeText('').catch(function(){{}});}});}}catch(_){{}}}})();"
                    );
                    self.views.eval_chrome(&js);
                }
            } else {
                push_deadline(*clear_at);
            }
        }

        let expired: Vec<TabId> =
            self.pending_sleep.iter().filter(|(_, p)| now >= p.deadline).map(|(&id, _)| id).collect();
        for id in expired {
            self.finish_sleep(id, None);
        }
        if let Some(next) = self.pending_sleep.values().map(|p| p.deadline).min() {
            push_deadline(next);
        }

        let (dropped, next) = self.views.drop_idle_overlay(now);
        if dropped {
            self.overlay.ready = false;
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

        if let Some(check_at) = self.pending_update_check {
            if now >= check_at {
                self.pending_update_check = None;
                self.start_update_check(false, None);
            } else {
                push_deadline(check_at);
            }
        }

        if let Some(ad_at) = self.pending_adblock_update {
            if now >= ad_at {
                self.pending_adblock_update = None;
                self.start_adblock_list_update(None);
            } else {
                push_deadline(ad_at);
            }
        }

        deadline
    }

    fn save_session(&mut self, now: Instant) {
        self.session_dirty = false;
        self.last_session_save = now;
        if !self.storage_policy.allows_session_write() {
            return;
        }
        let session = if self.config.performance.restore_tabs {
            Session {
                tabs: self
                    .tabs
                    .tabs()
                    .iter()
                    .map(|t| crate::config::SessionTab {
                        url: t.url.clone(),
                        title: t.title.clone(),
                        pinned: t.pinned,
                        scroll: t.scroll.map(|(x, y)| [x, y]),
                    })
                    .collect(),
                active_index: self.tabs.active_id().and_then(|id| self.tabs.index_of(id)).unwrap_or(0),
            }
        } else {
            // Respect the user's choice: keep no list of open sites on disk.
            Session::default()
        };
        self.save_file(self.paths.session_file(), &session);
    }

    /// Save everything before the window closes. Safe to call twice. The
    /// caller then stops the storage thread, which flushes pending writes.
    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.pending_clipboard_clear = None;
        if self.storage_policy.allows_session_write() {
            self.save_session(Instant::now());
        }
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
        InternalPage::Chrome | InternalPage::Overlay | InternalPage::NewTab => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_fonts_script_is_none_by_default_and_sanitizes_custom_fonts() {
        assert!(build_web_fonts_script(WebFontSize::Medium, &WebFonts::default()).is_none());

        let custom = WebFonts {
            standard: "Inter; } body{background:red}".into(),
            serif: "Georgia".into(),
            sans: String::new(),
            mono: "JetBrains Mono".into(),
            min_size: 14,
        };
        let js = build_web_fonts_script(WebFontSize::Large, &custom).expect("customized fonts generate script");
        assert!(js.contains("mb-web-fonts"));
        assert!(js.contains("html{font-size:18px;}"));
        assert!(js.contains("JetBrains Mono"));
        assert!(!js.contains("background:red"));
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
        assert_eq!(page_cap(InternalPage::Chrome), None);
        assert_eq!(page_cap(InternalPage::Overlay), None);
        assert_eq!(page_cap(InternalPage::NewTab), None);
    }
}
