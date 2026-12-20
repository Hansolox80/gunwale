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
//! * `pages.rs` — internal pages, storage answers, downloads, clearing data;
//! * `render.rs` — the top bar state snapshot.

mod overlay;
mod pages;
mod render;

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, Instant};

use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::Fullscreen;

use crate::adblock::AdBlocker;
use crate::config::{Config, Paths, Session};
use crate::downloads::{self, Downloads};
use crate::favicons::{self, SharedFavicons};
use crate::i18n;
use crate::ipc::{self, Capability, IpcMessage, Shortcut, Source, TabAction};
use crate::memory;
use crate::navigation;
use crate::page_scripts::{self, SleepProbe};
use crate::platform::{self, DownloadHooks, TabHooks, TabSignal};
use crate::protocol::{self, InternalPage};
use crate::storage::{Bookmark, DownloadRecord, Job, Query, StorageEvent, StorageHandle, Tag};
use crate::tabs::{Activation, Placement, TabId, TabManager, TabState};
use crate::webview::{Layout, ViewError, ViewKind, Views};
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

/// Events delivered to the event loop from web view callbacks, the storage
/// thread and menus.
#[derive(Debug, Clone)]
pub enum UserEvent {
    Ipc {
        source: Source,
        url: String,
        body: String,
    },
    TitleChanged {
        tab: TabId,
        title: String,
    },
    PageLoad {
        tab: TabId,
        finished: bool,
        url: String,
    },
    NewWindowRequested {
        opener: TabId,
        url: String,
    },
    /// An internal page's view wants to show a website or the New Tab page
    /// (or the other way round): the tab needs a view of the other kind.
    CrossNavigate {
        tab: TabId,
        url: String,
    },
    Tab {
        tab: TabId,
        signal: TabSignal,
    },
    Script {
        tab: TabId,
        kind: ScriptKind,
        result: String,
    },
    Storage(StorageEvent),
    Download(DownloadNotice),
    DataCleared {
        ok: bool,
    },
    Menu(String),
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
}

pub struct Browser {
    views: Views,
    tabs: TabManager,
    config: Config,
    paths: Paths,
    proxy: EventLoopProxy<UserEvent>,
    storage: StorageHandle,
    adblock: Rc<AdBlocker>,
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
    /// Hardware acceleration as applied at startup (changes need a restart).
    startup_hardware_acceleration: bool,
    fullscreen: bool,
    chrome_ready: bool,
    chrome_dirty: bool,
    downloads_dirty: bool,
    session_dirty: bool,
    last_session_save: Instant,
    next_memory_check: Instant,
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

/// Download callbacks: they run inside engine signals, update the shared
/// session model and notify the event loop.
fn download_hooks(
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
            let _ = p_start.send_event(UserEvent::Download(DownloadNotice::Started(id)));
            Some((id, path))
        }),
        progress: Rc::new(move |id, received, total| {
            m_progress.borrow_mut().progress(id, received, total);
            let _ = p_progress.send_event(UserEvent::Download(DownloadNotice::Progress(id)));
        }),
        finish: Rc::new(move |id, success, path| {
            m_finish.borrow_mut().finish(id, success, path);
            let _ = p_finish.send_event(UserEvent::Download(DownloadNotice::Finished(id)));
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
        let adblock = Rc::new(AdBlocker::new(config.privacy.ad_blocker, &config.privacy.paused_sites));
        let downloads = Rc::new(RefCell::new(Downloads::new()));
        let download_folder = Rc::new(RefCell::new(config.downloads.folder.clone()));
        let hooks = download_hooks(&downloads, &download_folder, &proxy);

        // Start expanded when the first visible tab will be the New Tab page.
        let restoring = config.performance.restore_tabs && !session.tabs.is_empty();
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
        let views = Views::new(
            target,
            proxy.clone(),
            &paths,
            layout,
            config.performance.hardware_acceleration,
            &config.language,
            favicons,
            storage.clone(),
            hooks,
        )?;
        let now = Instant::now();
        let mut browser = Self {
            views,
            tabs: TabManager::new(),
            startup_hardware_acceleration: config.performance.hardware_acceleration,
            config,
            paths,
            proxy,
            storage,
            adblock,
            downloads,
            download_folder,
            stored_downloads: Vec::new(),
            zoom_levels: HashMap::new(),
            favicon_keys: HashMap::new(),
            blocked_urls: HashMap::new(),
            bookmarks: Vec::new(),
            bookmark_urls: HashSet::new(),
            fullscreen: false,
            chrome_ready: false,
            chrome_dirty: true,
            downloads_dirty: false,
            session_dirty: false,
            last_session_save: now,
            next_memory_check: now + memory::CHECK_INTERVAL,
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
        browser.query(QueryTarget::Startup, Query::ZoomLevels);
        browser.query(QueryTarget::BookmarkCache, Query::Bookmarks { text: String::new() });
        let origins: Vec<String> = {
            let set: HashSet<String> = browser.tabs.tabs().iter().filter_map(|t| favicons::origin_of(&t.url)).collect();
            set.into_iter().collect()
        };
        if !origins.is_empty() {
            browser.query(QueryTarget::Startup, Query::FaviconKeys { origins });
        }
        Ok(browser)
    }

    /// Restore saved tabs as *sleeping* (no web view, almost no memory); only
    /// the previously active tab is loaded.
    fn restore_session(&mut self, session: Session) {
        let now = Instant::now();
        if self.config.performance.restore_tabs && !session.tabs.is_empty() {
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

    fn open_tab(&mut self, display_url: &str, placement: Placement) -> TabId {
        let id = self.tabs.open(display_url, "", placement, false, true, Instant::now());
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
        let blocker = Rc::clone(&self.adblock);
        let filter = Rc::clone(&self.adblock);
        TabHooks {
            signal: Rc::new(move |signal| {
                let _ = proxy.send_event(UserEvent::Tab { tab: id, signal });
            }),
            block: Rc::new(move |url, page, kind| blocker.check(url, page, kind)),
            filter_active: Rc::new(move |page| !filter.is_inactive_on(page)),
        }
    }

    /// Create the engine view for a tab (never for the New Tab page).
    fn create_view(&mut self, id: TabId, url: &str, visible: bool) -> bool {
        if is_new_tab(url) {
            return false;
        }
        let hooks = self.tab_hooks(id);
        let layout = self.layout();
        if let Err(e) = self.views.create_tab_view(id, url, visible, layout, hooks) {
            tracing::error!("could not load tab {id}: {e}");
            return false;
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
        self.hide_overlay();
        if let Some(prev) = act.previous {
            self.views.set_tab_visible(prev, false);
        }
        let url = self.tabs.get(act.current).map(|t| t.url.clone()).unwrap_or_default();
        if self.views.has_view(act.current) {
            self.views.set_tab_visible(act.current, true);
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
            if self.config.tabs.close_window_with_last_tab {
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
        self.session_dirty = true;
    }

    // ------------------------------------------------------------------
    // Navigation
    // ------------------------------------------------------------------

    /// Load `display_url` in `tab` (or a new tab when there is none). Moves
    /// the tab between the New Tab page, internal views and website views
    /// as needed.
    fn load_in_tab(&mut self, tab: Option<TabId>, display_url: &str) {
        let Some(id) = tab.filter(|id| self.tabs.get(*id).is_some()) else {
            self.open_tab(display_url, Placement::End);
            return;
        };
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

        if is_new_tab(display_url) {
            if self.views.destroy_tab_view(id) {
                self.set_back_url(id, &old_url);
            }
            self.tabs.set_loading(id, false);
            self.tabs.set_history(id, false, false);
        } else if current_kind == Some(target_kind) {
            if let Some(view) = self.views.view(id)
                && let Err(e) = view.load_url(&protocol::to_load_url(display_url))
            {
                tracing::warn!("load failed: {e}");
            }
            self.views.focus_tab(id);
        } else {
            // New view: different kind, or no view yet (New Tab page / asleep).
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

    /// `from_web`: the key was pressed inside a website tab.
    fn shortcut(&mut self, action: Shortcut) {
        let active = self.tabs.active_id();
        match action {
            Shortcut::NewTab => {
                self.open_tab(&InternalPage::NewTab.display_url(), Placement::End);
                self.focus_address_bar();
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
            Shortcut::BookmarkPage => self.views.eval_chrome("window.mb && window.mb.openPanel('bookmark');"),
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
        if remember && let Some(host) = host {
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
            UserEvent::Ipc { source, url, body } => self.on_ipc(source, &url, &body),
            UserEvent::TitleChanged { tab, title } => self.on_title(tab, &title),
            UserEvent::PageLoad { tab, finished, url } => self.on_page_load(tab, finished, &url),
            UserEvent::NewWindowRequested { opener, url } => self.on_new_window(opener, &url),
            UserEvent::CrossNavigate { tab, url } => {
                let display = protocol::to_display_url(&url);
                let ok = is_new_tab(&display) || !protocol::is_internal(&display);
                if ok && self.tabs.get(tab).is_some() {
                    self.load_in_tab(Some(tab), &display);
                }
            }
            UserEvent::Tab { tab, signal } => self.on_tab_signal(tab, signal),
            UserEvent::Script { tab, kind, result } => self.on_script(tab, kind, &result),
            UserEvent::Storage(event) => self.on_storage(event),
            UserEvent::Download(notice) => self.on_download(notice),
            UserEvent::DataCleared { ok } => self.clear_step_done(ok),
            UserEvent::Menu(id) => {
                self.context_menu = None;
                if let Some((action, tab)) = TabAction::parse_menu_id(&id) {
                    self.tab_action(tab, action);
                }
            }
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
        if let Some(t) = self.tabs.get(tab)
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
                self.probe_blocked(tab);
                self.storage.send(Job::RecordVisit { url, title });
                self.views.eval_tab_with_result(tab, favicons::DISCOVERY_SCRIPT, ScriptKind::Favicon);
            }
            if let Some((x, y)) = scroll {
                self.views.eval_tab(tab, &page_scripts::restore_scroll(x, y));
                if let Some(t) = self.tabs.get_mut(tab) {
                    t.scroll = None;
                }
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
        }
    }

    fn on_script(&mut self, tab: TabId, kind: ScriptKind, result: &str) {
        match kind {
            ScriptKind::SleepProbe => {
                let probe = page_scripts::parse_sleep_probe(result);
                self.finish_sleep(tab, probe);
            }
            ScriptKind::Favicon => {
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
                let mut next = self.config.clone();
                next.quick_links = links;
                self.apply_config(next);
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
            IpcMessage::ClearBrowsingData { history, cache, cookies, downloads } => {
                self.clear_browsing_data(source_tab.map(|t| (t, cap)), history, cache, cookies, downloads);
            }
            IpcMessage::GetHistory { query, offset } => {
                if let Some(id) = source_tab {
                    self.query(
                        QueryTarget::Page(id, cap),
                        Query::History { text: query, limit: pages::HISTORY_PAGE, offset },
                    );
                }
            }
            IpcMessage::DeleteHistory { url } => self.storage.send(Job::DeleteHistory { url }),
            IpcMessage::GetBookmarks { query } => {
                if let Some(id) = source_tab {
                    self.query(QueryTarget::Page(id, cap), Query::Bookmarks { text: query });
                }
            }
            IpcMessage::RenameBookmark { url, title } => self.rename_bookmark(&url, &title),
            IpcMessage::GetDownloads => {
                if let Some(id) = source_tab {
                    self.query(QueryTarget::Page(id, cap), Query::Downloads { limit: pages::DOWNLOADS_PAGE });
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
        let filters_changed = next.privacy.ad_blocker != self.config.privacy.ad_blocker
            || next.privacy.paused_sites != self.config.privacy.paused_sites;
        self.adblock.set_enabled(next.privacy.ad_blocker);
        self.adblock.set_paused_sites(&next.privacy.paused_sites);
        let restore_changed = next.performance.restore_tabs != self.config.performance.restore_tabs;
        *self.download_folder.borrow_mut() = next.downloads.folder.clone();
        self.config = next;
        self.save_file(self.paths.config_file(), &self.config);
        if filters_changed {
            self.views.engine().refresh_filters();
        }
        if relayout {
            self.hide_overlay();
            self.relayout();
        }
        if restore_changed {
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
    // Timers and persistence
    // ------------------------------------------------------------------

    /// Run timers. Returns when the event loop should wake up next.
    pub fn tick(&mut self, now: Instant) -> Instant {
        if now >= self.next_memory_check {
            self.next_memory_check = now + memory::CHECK_INTERVAL;
            let due = memory::tabs_due_for_sleep(self.tabs.tabs(), &self.config.performance.sleep_policy(), now);
            for id in due {
                self.sleep_tab(id, false);
            }
            self.flush();
        }
        let mut deadline = self.next_memory_check;

        let expired: Vec<TabId> =
            self.pending_sleep.iter().filter(|(_, p)| now >= p.deadline).map(|(&id, _)| id).collect();
        for id in expired {
            self.finish_sleep(id, None);
        }
        if let Some(next) = self.pending_sleep.values().map(|p| p.deadline).min() {
            deadline = deadline.min(next);
        }

        let (dropped, next) = self.views.drop_idle_overlay(now);
        if dropped {
            self.overlay.ready = false;
        }
        if let Some(next) = next {
            deadline = deadline.min(next);
        }

        if self.session_dirty {
            let save_at = self.last_session_save + SESSION_SAVE_DELAY;
            if now >= save_at {
                self.save_session(now);
            } else {
                deadline = deadline.min(save_at);
            }
        }
        deadline
    }

    fn save_session(&mut self, now: Instant) {
        self.session_dirty = false;
        self.last_session_save = now;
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
        self.save_session(Instant::now());
    }
}
