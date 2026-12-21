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

use crate::adblock::AdBlocker;
use crate::branding;
use crate::config::{Config, Paths, QuickLink, Session};
use crate::downloads::{self, Downloads};
use crate::favicons::{self, SharedFavicons};
use crate::i18n;
use crate::ipc::{self, Capability, HttpsWarningAction, IpcMessage, Shortcut, Source, TabAction};
use crate::memory::{self, SleepAfter};
use crate::migration::{DetectedBrowser, ImportOptions};
use crate::navigation;
use crate::page_scripts::{self, SleepProbe};
use crate::platform::{self, DownloadHooks, PrivacyRequestPolicy, TabHooks, TabSignal, WindowThemeColors};
use crate::privacy::{self, PrivacySettings};
use crate::private_mode::{PrivateProfile, StoragePolicy};
use crate::protocol::{self, InternalPage};
use crate::storage::{Bookmark, DownloadRecord, Job, Query, StorageEvent, StorageHandle, Tag, unix_now};
use crate::tabs::{Activation, Placement, TabId, TabManager, TabState};
use crate::updater::{self, UpdateOutcome};
use crate::userscripts::UserScriptStore;
use crate::webview::{Layout, TabPrivacyOptions, ViewError, ViewKind, Views};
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
    pub bookmarks: Vec<(String, String, i64)>,
    pub history: Vec<(String, String, i64, i64)>,
    pub quick_links: Vec<QuickLink>,
    pub error: Option<String>,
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
}

/// Where a storage answer should go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    bookmarks: Vec<Bookmark>,
    bookmark_urls: HashSet<String>,
    /// Lazy per-site userscripts & custom CSS (empty = zero overhead).
    userscripts: UserScriptStore,
    /// Cached detected browsers (empty until the user opens Migration).
    detected_browsers: Vec<DetectedBrowser>,
    /// Hardware acceleration as applied at startup (changes need a restart).
    startup_hardware_acceleration: bool,
    fullscreen: bool,
    chrome_ready: bool,
    chrome_dirty: bool,
    downloads_dirty: bool,
    session_dirty: bool,
    last_session_save: Instant,
    next_memory_check: Instant,
    /// Deferred 15-second startup update check (None if skipped/already done/private).
    pending_update_check: Option<Instant>,
    update_checking: bool,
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

fn theme_colors_for(config: &Config, private: bool) -> WindowThemeColors {
    let (bg, text, dark) = config.appearance.theme.window_colors(private);
    WindowThemeColors { bg, text, dark }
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
        let adblock = Rc::new(AdBlocker::new(config.privacy.ad_blocker, &config.privacy.paused_sites));
        let shared_privacy = Rc::new(RefCell::new(config.privacy.clone()));
        let downloads = Rc::new(RefCell::new(Downloads::new()));
        let download_folder = Rc::new(RefCell::new(config.downloads.folder.clone()));

        // Start expanded when the first visible tab will be the New Tab page.
        let restoring = !is_private && config.performance.restore_tabs && !session.tabs.is_empty();
        let first_url = if restoring {
            session.tabs.get(session.active_index).or(session.tabs.first()).map(|t| t.url.clone()).unwrap_or_default()
        } else {
            config.home_page.clone()
        };
        let layout = Layout {
            chrome_height: config.appearance.chrome_height(),
            fullscreen: false,
            expanded: is_new_tab(&first_url),
        };
        let web_data_dir = private_profile
            .as_ref()
            .map_or_else(|| paths.web_data_dir.clone(), |p| p.web_data_dir());
        let theme_colors = theme_colors_for(&config, is_private);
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
            bookmarks: Vec::new(),
            bookmark_urls: HashSet::new(),
            userscripts,
            detected_browsers: Vec::new(),
            fullscreen: false,
            chrome_ready: false,
            chrome_dirty: true,
            downloads_dirty: false,
            session_dirty: false,
            last_session_save: now,
            next_memory_check: now + memory::CHECK_INTERVAL,
            pending_update_check,
            update_checking: false,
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
        browser.restore_session(session);
        if !is_private {
            browser.query(QueryTarget::Startup, Query::ZoomLevels);
            browser.query(QueryTarget::BookmarkCache, Query::Bookmarks { text: String::new() });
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

    /// Take ownership of the ephemeral private profile directory so the caller
    /// can drop `Browser` (releasing WebView/WebContext handles) before wiping disk.
    pub fn take_private_profile(&mut self) -> Option<PrivateProfile> {
        self.private_profile.take()
    }

    /// Restore saved tabs as *sleeping* (no web view, almost no memory); only
    /// the previously active tab is loaded.
    fn restore_session(&mut self, session: Session) {
        let now = Instant::now();
        if !self.is_private() && self.config.performance.restore_tabs && !session.tabs.is_empty() {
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
        let home = self.config.home_page.clone();
        self.open_tab(&home, Placement::End);
    }

    fn layout(&self) -> Layout {
        let expanded = self.tabs.active().is_some_and(|t| is_new_tab(&t.url));
        Layout { chrome_height: self.config.appearance.chrome_height(), fullscreen: self.fullscreen, expanded }
    }

    pub fn exit_requested(&self) -> bool {
        self.exit_requested
    }

    pub fn relayout(&mut self) {
        let layout = self.layout();
        self.views.relayout(layout);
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
        if let Some(prev) = act.previous {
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
        self.relayout();
        if is_new_tab(&url) {
            self.focus_address_bar();
        }
        self.mark_changed();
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
        self.pending_sleep.remove(&id);
        self.blocked_urls.remove(&id);
        self.https_upgraded.remove(&id);
        if let Some(outcome) = self.tabs.close(id, Instant::now()) {
            self.views.destroy_tab_view(id);
            if let Some(act) = outcome.activation {
                self.apply_activation(act);
            }
        }
        self.mark_changed();
    }

    /// Put a tab to sleep. The page is first asked for its scroll position
    /// (and whether media is playing) with a short timeout.
    fn sleep_tab(&mut self, id: TabId, force: bool) {
        let Some(tab) = self.tabs.get(id) else { return };
        if tab.state != TabState::Background || is_new_tab(&tab.url) || self.pending_sleep.contains_key(&id) {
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
        for id in memory::tabs_to_sleep_now(self.tabs.tabs(), &self.config.performance.sleep_policy()) {
            self.sleep_tab(id, false);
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
            if self.views.destroy_tab_view(id) {
                self.set_back_url(id, &old_url);
            }
            self.tabs.set_loading(id, false);
            self.tabs.set_history(id, false, false);
        } else if current_kind == Some(target_kind) && !(target_kind == ViewKind::Web && host_changed && has_site_ex) {
            if let Some(view) = self.views.view(id)
                && let Err(e) = view.load_url(&protocol::to_load_url(display_url))
            {
                tracing::warn!("load failed: {e}");
            }
            self.views.focus_tab(id);
        } else {
            // New view: different kind, per-site exception change, or no view yet (New Tab / asleep).
            self.views.destroy_tab_view(id);
            if current_kind.is_some() || is_new_tab(&old_url) {
                self.set_back_url(id, &old_url);
            }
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

    fn set_back_url(&mut self, id: TabId, old_url: &str) {
        if let Some(t) = self.tabs.get_mut(id) {
            t.back_url = (!old_url.is_empty()).then(|| old_url.to_string());
        }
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
        let view_can = self.views.view(id).is_some_and(|v| v.can_go_back().unwrap_or(false));
        if view_can {
            self.with_active_view(|v| v.go_back());
            return;
        }
        let back = self.tabs.get_mut(id).and_then(|t| t.back_url.take());
        if let Some(url) = back {
            self.load_in_tab(Some(id), &url);
            // Going back is not a new step forward: no "back" from there.
            if let Some(t) = self.tabs.get_mut(id) {
                t.back_url = None;
            }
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
            Shortcut::NextTab => self.select_tab(active.and_then(|id| self.tabs.next_id_after(id, true))),
            Shortcut::PreviousTab => self.select_tab(active.and_then(|id| self.tabs.next_id_after(id, false))),
            Shortcut::LastTab => self.select_tab(self.tabs.last()),
            Shortcut::Back => self.go_back(),
            Shortcut::Forward => self.with_active_view(|v| v.go_forward()),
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

    /// Apply the remembered zoom of `url`'s site to a tab.
    fn apply_site_zoom(&mut self, id: TabId, url: &str, force: bool) {
        let level = navigation::host_of(url).and_then(|h| self.zoom_levels.get(&h).copied()).unwrap_or(1.0);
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
            }
            if let Some((x, y)) = scroll {
                self.views.eval_tab(tab, &page_scripts::restore_scroll(x, y));
                if let Some(t) = self.tabs.get_mut(tab) {
                    t.scroll = None;
                }
            }
            if self.tabs.active_id() != Some(tab)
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
            let placement = if self.tabs.get(opener).is_some() { Placement::After(opener) } else { Placement::End };
            self.open_tab(&display, placement);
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
            IpcMessage::ActivateTab { id } => self.activate_tab(id),
            IpcMessage::CloseTab { id } => self.close_tab(id),
            IpcMessage::ReopenClosedTab => self.reopen_closed(),
            IpcMessage::TabContextMenu { id, x, y } => self.show_tab_menu(id, x, y),
            IpcMessage::TabAction { id, action } => self.tab_action(id, action),
            IpcMessage::Back => self.go_back(),
            IpcMessage::Forward => self.with_active_view(|v| v.go_forward()),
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
                        self.send_to_page(id, cap, &serde_json::json!({ "type": "bookmarks", "items": [] }));
                    } else {
                        self.query(QueryTarget::Page(id, cap), Query::Bookmarks { text: query });
                    }
                }
            }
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
        let can_sleep = !is_active && tab.state == TabState::Background && !is_new_tab(&tab.url);
        let has_others = !self.tabs.others_to_close(id).is_empty();
        let has_view = self.views.kind(id) == Some(ViewKind::Web);

        let menu = muda::Menu::new();
        let duplicate = item(TabAction::Duplicate, "tabMenu.duplicateTab", true);
        let pin = item(TabAction::TogglePin, pin_key, true);
        let mute = item(TabAction::ToggleMute, mute_key, has_view || tab.muted);
        let sleep = item(TabAction::Sleep, "tabMenu.sleepTab", can_sleep);
        let close = item(TabAction::Close, "tabMenu.closeTab", true);
        let close_others = item(TabAction::CloseOthers, "tabMenu.closeOtherTabs", has_others);
        let separator = muda::PredefinedMenuItem::separator();
        let result = menu.append_items(&[&duplicate, &pin, &mute, &sleep, &separator, &close, &close_others]);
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
        let relayout = next.appearance.chrome_height() != self.config.appearance.chrome_height();
        let theme_changed = next.appearance.theme != self.config.appearance.theme;
        let lang_changed = next.language != self.config.language;
        let filters_changed = next.privacy.ad_blocker != self.config.privacy.ad_blocker
            || next.privacy.paused_sites != self.config.privacy.paused_sites;
        self.adblock.set_enabled(next.privacy.ad_blocker);
        self.adblock.set_paused_sites(&next.privacy.paused_sites);
        *self.shared_privacy.borrow_mut() = next.privacy.clone();
        let restore_changed = next.performance.restore_tabs != self.config.performance.restore_tabs;
        *self.download_folder.borrow_mut() = next.downloads.folder.clone();
        self.config = next;
        if self.storage_policy.allows_config_write() {
            self.save_file(self.paths.config_file(), &self.config);
        }
        if theme_changed {
            self.views.set_window_theme(theme_colors_for(&self.config, self.is_private()));
            // Propagate theme/appearance immediately to every open internal page.
            for page in [
                InternalPage::Settings,
                InternalPage::History,
                InternalPage::Bookmarks,
                InternalPage::Downloads,
                InternalPage::About,
                InternalPage::HttpsWarning,
            ] {
                for tab_id in self.tabs_showing(page) {
                    if let Some(cap) = page_cap(page) {
                        self.send_page_state(tab_id, cap);
                    }
                }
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

        // Memory Saver only needs a timer when enabled AND there is at least one
        // awake background tab that could eventually sleep.
        let has_bg_awake = self.tabs.tabs().iter().any(|t| t.state == TabState::Background && !is_new_tab(&t.url));
        let memory_active = self.config.performance.memory_saver
            && self.config.performance.sleep_after != SleepAfter::Never
            && has_bg_awake;
        if memory_active {
            if now >= self.next_memory_check {
                self.next_memory_check = now + memory::CHECK_INTERVAL;
                let due = memory::tabs_due_for_sleep(self.tabs.tabs(), &self.config.performance.sleep_policy(), now);
                for id in due {
                    self.sleep_tab(id, false);
                }
                self.flush();
            }
            push_deadline(self.next_memory_check);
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
        InternalPage::Chrome | InternalPage::Overlay | InternalPage::NewTab => None,
    }
}
