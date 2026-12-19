//! Central application state and command dispatch.
//!
//! [`Browser`] owns the tab model, the preferences and the window/web views,
//! and turns IPC messages, engine callbacks, menu clicks and timer ticks into
//! state changes. The top bar is re-rendered from a single JSON snapshot that
//! is pushed at most once per event-loop iteration.

use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::window::Fullscreen;

use crate::config::{self, Appearance, Config, Paths, Session, SessionTab};
use crate::i18n;
use crate::ipc::{self, Capability, IpcMessage, Shortcut, Source, TabAction};
use crate::memory;
use crate::navigation::{self, Security};
use crate::protocol::{self, InternalPage};
use crate::tabs::{Activation, Placement, TabId, TabManager, TabState};
use crate::webview::{Layout, ViewError, Views};

/// Minimum time between two session writes.
const SESSION_SAVE_DELAY: Duration = Duration::from_secs(3);

/// Events delivered to the event loop from web view callbacks and menus.
#[derive(Debug, Clone)]
pub enum UserEvent {
    Ipc { source: Source, url: String, body: String },
    TitleChanged { tab: TabId, title: String },
    PageLoad { tab: TabId, finished: bool, url: String },
    NewWindowRequested { opener: TabId, url: String },
    Menu(String),
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TabInfo<'a> {
    id: TabId,
    title: &'a str,
    url: &'a str,
    pinned: bool,
    state: TabState,
    loading: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChromeState<'a> {
    tabs: Vec<TabInfo<'a>>,
    active_id: Option<TabId>,
    url: &'a str,
    security: Security,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    can_reopen: bool,
    sleeping_count: usize,
    memory_saver: bool,
    fullscreen: bool,
    chrome_height: u32,
    appearance: &'a Appearance,
}

pub struct Browser {
    views: Views,
    tabs: TabManager,
    config: Config,
    paths: Paths,
    /// Hardware acceleration as applied at startup (changes need a restart).
    startup_hardware_acceleration: bool,
    fullscreen: bool,
    chrome_ready: bool,
    chrome_dirty: bool,
    session_dirty: bool,
    last_session_save: Instant,
    next_memory_check: Instant,
    /// Kept alive while a native context menu may be open.
    context_menu: Option<muda::Menu>,
    exit_requested: bool,
    shut_down: bool,
}

impl Browser {
    pub fn new(
        target: &EventLoopWindowTarget<UserEvent>,
        proxy: EventLoopProxy<UserEvent>,
        paths: Paths,
        config: Config,
        session: Session,
    ) -> Result<Self, ViewError> {
        let layout = Layout { chrome_height: config.appearance.chrome_height(), fullscreen: false };
        let views = Views::new(
            target,
            proxy,
            &paths,
            layout,
            config.performance.hardware_acceleration,
            config.privacy.ad_blocker,
            &config.language,
        )?;
        let now = Instant::now();
        let mut browser = Self {
            views,
            tabs: TabManager::new(),
            startup_hardware_acceleration: config.performance.hardware_acceleration,
            config,
            paths,
            fullscreen: false,
            chrome_ready: false,
            chrome_dirty: true,
            session_dirty: false,
            last_session_save: now,
            next_memory_check: now + memory::CHECK_INTERVAL,
            context_menu: None,
            exit_requested: false,
            shut_down: false,
        };
        browser.restore_session(session);
        Ok(browser)
    }

    /// Restore saved tabs as *sleeping* (no web view, almost no memory); only
    /// the previously active tab is loaded.
    fn restore_session(&mut self, session: Session) {
        let now = Instant::now();
        if self.config.performance.restore_tabs && !session.tabs.is_empty() {
            let mut ids = Vec::with_capacity(session.tabs.len());
            for t in session.tabs.iter().filter(|t| navigation::normalize_url(&t.url).is_some()) {
                ids.push(self.tabs.open(&t.url, &t.title, Placement::End, t.pinned, true, now));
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
        Layout { chrome_height: self.config.appearance.chrome_height(), fullscreen: self.fullscreen }
    }

    pub fn exit_requested(&self) -> bool {
        self.exit_requested
    }

    pub fn relayout(&mut self) {
        self.views.relayout(self.layout());
    }

    // ------------------------------------------------------------------
    // Tab lifecycle
    // ------------------------------------------------------------------

    fn open_tab(&mut self, display_url: &str, placement: Placement) -> TabId {
        let id = self.tabs.open(display_url, "", placement, false, true, Instant::now());
        self.activate_tab(id);
        id
    }

    fn activate_tab(&mut self, id: TabId) {
        if let Some(activation) = self.tabs.activate(id, Instant::now()) {
            self.apply_activation(activation);
        }
    }

    /// Make the web views follow an activation decided by the tab model.
    fn apply_activation(&mut self, act: Activation) {
        if let Some(prev) = act.previous {
            self.views.set_tab_visible(prev, false);
        }
        if self.views.has_view(act.current) {
            self.views.set_tab_visible(act.current, true);
        } else {
            let url = self.tabs.get(act.current).map(|t| t.url.clone()).unwrap_or_default();
            if let Err(e) = self.views.create_tab_view(act.current, &url, true, self.layout()) {
                tracing::error!("could not load tab {}: {e}", act.current);
            }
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
        if let Some(outcome) = self.tabs.close(id, Instant::now()) {
            self.views.destroy_tab_view(id);
            if let Some(act) = outcome.activation {
                self.apply_activation(act);
            }
        }
        self.mark_changed();
    }

    fn sleep_tab(&mut self, id: TabId) {
        if self.tabs.set_sleeping(id) {
            self.views.destroy_tab_view(id);
            tracing::debug!("tab {id} is now sleeping");
            self.mark_changed();
        }
    }

    fn sleep_inactive_now(&mut self) {
        for id in memory::tabs_to_sleep_now(self.tabs.tabs(), &self.config.performance.sleep_policy()) {
            self.sleep_tab(id);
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
            TabAction::Sleep => self.sleep_tab(id),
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

    /// Load `display_url` in `tab` (or a new tab when there is none).
    fn load_in_tab(&mut self, tab: Option<TabId>, display_url: &str) {
        let Some(id) = tab.filter(|id| self.tabs.get(*id).is_some()) else {
            self.open_tab(display_url, Placement::End);
            return;
        };
        self.tabs.set_url(id, display_url);
        self.tabs.set_title(id, "");
        match self.views.view(id) {
            Some(view) => {
                if let Err(e) = view.load_url(&protocol::to_load_url(display_url)) {
                    tracing::warn!("load failed: {e}");
                }
                self.views.focus_tab(id);
            }
            None => self.activate_tab(id),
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
        let existing = self.tabs.tabs().iter().find(|t| protocol::page_of(&t.url) == Some(page)).map(|t| t.id);
        match existing {
            Some(id) => self.activate_tab(id),
            None => {
                self.open_tab(&page.display_url(), Placement::AfterActive);
            }
        }
    }

    fn with_active_view(&self, f: impl FnOnce(&wry::WebView) -> wry::Result<()>) {
        if let Some(view) = self.tabs.active_id().and_then(|id| self.views.view(id)) {
            if let Err(e) = f(view) {
                tracing::warn!("web view action failed: {e}");
            }
        }
    }

    fn toggle_fullscreen(&mut self) {
        self.fullscreen = !self.fullscreen;
        let mode = self.fullscreen.then_some(Fullscreen::Borderless(None));
        self.views.window.set_fullscreen(mode);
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
            Shortcut::CloseTab => {
                if let Some(id) = active {
                    self.close_tab(id);
                }
            }
            Shortcut::ReopenClosedTab => self.reopen_closed(),
            Shortcut::FocusAddressBar => self.focus_address_bar(),
            Shortcut::Reload => self.with_active_view(|v| v.reload()),
            Shortcut::NextTab => self.select_tab(active.and_then(|id| self.tabs.next_id_after(id, true))),
            Shortcut::PreviousTab => self.select_tab(active.and_then(|id| self.tabs.next_id_after(id, false))),
            Shortcut::LastTab => self.select_tab(self.tabs.last()),
            Shortcut::Back => self.with_active_view(|v| v.go_back()),
            Shortcut::Forward => self.with_active_view(|v| v.go_forward()),
            Shortcut::OpenSettings => self.open_internal(InternalPage::Settings),
            Shortcut::ToggleFullscreen => self.toggle_fullscreen(),
            n => self.select_tab(n.tab_number().and_then(|n| self.tabs.nth(n))),
        }
    }

    fn focus_address_bar(&mut self) {
        if self.fullscreen {
            return;
        }
        self.views.focus_chrome();
        self.views.eval_chrome("window.mb && window.mb.focusAddress();");
    }

    fn reopen_closed(&mut self) {
        if let Some(id) = self.tabs.reopen_closed(Instant::now()) {
            self.activate_tab(id);
        }
    }

    // ------------------------------------------------------------------
    // Events
    // ------------------------------------------------------------------

    pub fn handle_user_event(&mut self, event: UserEvent) {
        match event {
            UserEvent::Ipc { source, url, body } => self.on_ipc(source, &url, &body),
            UserEvent::TitleChanged { tab, title } => {
                self.tabs.set_title(tab, title.trim());
                // Single-page apps change the URL without a page load; the
                // title change is a cheap moment to resync it.
                if let Some(Ok(url)) = self.views.view(tab).map(|v| v.url()) {
                    self.tabs.set_url(tab, &protocol::to_display_url(&url));
                }
                self.mark_changed();
            }
            UserEvent::PageLoad { tab, finished, url } => {
                self.tabs.set_loading(tab, !finished);
                if !url.is_empty() {
                    self.tabs.set_url(tab, &protocol::to_display_url(&url));
                }
                if let Some(view) = self.views.view(tab) {
                    let back = view.can_go_back().unwrap_or(false);
                    let forward = view.can_go_forward().unwrap_or(false);
                    self.tabs.set_history(tab, back, forward);
                }
                self.mark_changed();
            }
            UserEvent::NewWindowRequested { opener, url } => {
                let display = protocol::to_display_url(&url);
                let allowed = display.starts_with("http://")
                    || display.starts_with("https://")
                    || protocol::is_internal(&display);
                if allowed && protocol::page_of(&display) != Some(InternalPage::Chrome) {
                    self.open_tab(&display, Placement::After(opener));
                }
            }
            UserEvent::Menu(id) => {
                self.context_menu = None;
                if let Some((action, tab)) = TabAction::parse_menu_id(&id) {
                    self.tab_action(tab, action);
                }
            }
        }
    }

    fn on_ipc(&mut self, source: Source, url: &str, body: &str) {
        let cap = Capability::of(source, url);
        let token = match source {
            Source::Tab(id) => self.views.token(id),
            Source::Chrome => None,
        };
        match ipc::authorize(cap, body, token) {
            Ok(msg) => self.dispatch(source, cap, msg),
            Err(reason) => tracing::warn!("rejected IPC message from {source:?} ({url}): {reason:?}"),
        }
    }

    fn dispatch(&mut self, source: Source, cap: Capability, msg: IpcMessage) {
        let source_tab = match source {
            Source::Tab(id) => Some(id),
            Source::Chrome => None,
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
                if protocol::page_of(&url) == Some(InternalPage::NewTab) {
                    self.focus_address_bar();
                }
            }
            IpcMessage::ActivateTab { id } => self.activate_tab(id),
            IpcMessage::CloseTab { id } => self.close_tab(id),
            IpcMessage::ReopenClosedTab => self.reopen_closed(),
            IpcMessage::TabContextMenu { id, x, y } => self.show_tab_menu(id, x, y),
            IpcMessage::TabAction { id, action } => self.tab_action(id, action),
            IpcMessage::Back => self.with_active_view(|v| v.go_back()),
            IpcMessage::Forward => self.with_active_view(|v| v.go_forward()),
            IpcMessage::Reload => self.with_active_view(|v| v.reload()),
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
                if let Some(id) = self.tabs.active_id() {
                    self.views.focus_tab(id);
                }
            }
            IpcMessage::Navigate { input } => {
                let tab = source_tab.or(self.tabs.active_id());
                self.navigate(tab, &input);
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
            IpcMessage::ClearBrowsingData => {
                let ok = self.views.clear_browsing_data();
                if let Some(id) = source_tab {
                    self.send_to_page(id, cap, &json!({ "type": "cleared", "ok": ok }));
                }
            }
            IpcMessage::SaveQuickLinks { links } => {
                let mut next = self.config.clone();
                next.quick_links = links;
                self.apply_config(next);
                if let Some(id) = source_tab {
                    self.send_page_state(id, cap);
                }
            }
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
        let can_sleep = !is_active && tab.state == TabState::Background;
        let has_others = !self.tabs.others_to_close(id).is_empty();

        let menu = muda::Menu::new();
        let duplicate = item(TabAction::Duplicate, "tabMenu.duplicateTab", true);
        let pin = item(TabAction::TogglePin, pin_key, true);
        let sleep = item(TabAction::Sleep, "tabMenu.sleepTab", can_sleep);
        let close = item(TabAction::Close, "tabMenu.closeTab", true);
        let close_others = item(TabAction::CloseOthers, "tabMenu.closeOtherTabs", has_others);
        let separator = muda::PredefinedMenuItem::separator();
        let result = menu.append_items(&[&duplicate, &pin, &sleep, &separator, &close, &close_others]);
        if let Err(e) = result {
            tracing::warn!("could not build tab menu: {e}");
            return;
        }
        crate::platform::show_context_menu(&menu, &self.views.window, tao::dpi::LogicalPosition::new(x, y));
        self.context_menu = Some(menu);
    }

    // ------------------------------------------------------------------
    // Preferences and internal pages
    // ------------------------------------------------------------------

    fn apply_config(&mut self, mut next: Config) {
        next.sanitize();
        let relayout = next.appearance.chrome_height() != self.config.appearance.chrome_height();
        self.views.adblock().set_enabled(next.privacy.ad_blocker);
        let restore_changed = next.performance.restore_tabs != self.config.performance.restore_tabs;
        self.config = next;
        if let Err(e) = config::save_json(&self.paths.config_file(), &self.config) {
            tracing::error!("could not save preferences: {e}");
        }
        if relayout {
            self.relayout();
        }
        if restore_changed {
            self.session_dirty = true;
        }
        self.chrome_dirty = true;
    }

    fn page_state(&self, cap: Capability) -> serde_json::Value {
        let stats = json!({
            "tabs": self.tabs.len(),
            "awake": self.views.awake_count(),
            "sleeping": self.tabs.sleeping_count(),
            "blocked": self.views.adblock().blocked_count(),
            "memorySaver": self.config.performance.memory_saver,
            "sleepAfter": self.config.performance.sleep_after,
        });
        match cap {
            Capability::Settings => json!({
                "type": "state",
                "config": self.config,
                "stats": stats,
                "restartRequired": self.config.performance.hardware_acceleration != self.startup_hardware_acceleration,
            }),
            Capability::NewTab => json!({
                "type": "state",
                "quickLinks": self.config.quick_links,
                "appearance": self.config.appearance,
                "showBadge": self.config.appearance.show_new_tab_badge && self.config.performance.memory_saver,
                "stats": stats,
            }),
            Capability::About => json!({
                "type": "state",
                "appearance": self.config.appearance,
                "stats": stats,
            }),
            Capability::Chrome | Capability::Web => json!({ "type": "state" }),
        }
    }

    fn send_page_state(&self, tab: TabId, cap: Capability) {
        let state = self.page_state(cap);
        self.send_to_page(tab, cap, &state);
    }

    /// Reply to an internal page, re-checking that the tab still shows that
    /// page (it could have navigated away in the meantime).
    fn send_to_page(&self, tab: TabId, cap: Capability, value: &serde_json::Value) {
        let Some(view) = self.views.view(tab) else { return };
        let still_same = view.url().map(|u| Capability::of(Source::Tab(tab), &u) == cap).unwrap_or(false);
        if !still_same || cap == Capability::Web {
            return;
        }
        self.views.eval_tab(tab, &format!("window.mbReceive && window.mbReceive({value});"));
    }

    // ------------------------------------------------------------------
    // Rendering, timers, persistence
    // ------------------------------------------------------------------

    /// Push the top bar state if anything changed since the last push.
    pub fn flush(&mut self) {
        if !(self.chrome_dirty && self.chrome_ready) {
            return;
        }
        self.chrome_dirty = false;
        let active = self.tabs.active();
        let url = active.map_or("", |t| t.url.as_str());
        let state = ChromeState {
            tabs: self
                .tabs
                .tabs()
                .iter()
                .map(|t| TabInfo {
                    id: t.id,
                    title: &t.title,
                    url: &t.url,
                    pinned: t.pinned,
                    state: t.state,
                    loading: t.loading,
                })
                .collect(),
            active_id: self.tabs.active_id(),
            url,
            security: navigation::security_of(url),
            loading: active.is_some_and(|t| t.loading),
            can_go_back: active.is_some_and(|t| t.can_go_back),
            can_go_forward: active.is_some_and(|t| t.can_go_forward),
            can_reopen: self.tabs.closed_count() > 0,
            sleeping_count: self.tabs.sleeping_count(),
            memory_saver: self.config.performance.memory_saver,
            fullscreen: self.fullscreen,
            chrome_height: self.config.appearance.chrome_height(),
            appearance: &self.config.appearance,
        };
        match serde_json::to_string(&state) {
            Ok(json) => self.views.eval_chrome(&format!("window.mb && window.mb.update({json});")),
            Err(e) => tracing::error!("could not serialise top bar state: {e}"),
        }
    }

    /// Run timers. Returns when the event loop should wake up next.
    pub fn tick(&mut self, now: Instant) -> Instant {
        if now >= self.next_memory_check {
            self.next_memory_check = now + memory::CHECK_INTERVAL;
            let due = memory::tabs_due_for_sleep(self.tabs.tabs(), &self.config.performance.sleep_policy(), now);
            for id in due {
                self.sleep_tab(id);
            }
            self.flush();
        }
        let mut deadline = self.next_memory_check;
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
                    .map(|t| SessionTab { url: t.url.clone(), title: t.title.clone(), pinned: t.pinned })
                    .collect(),
                active_index: self.tabs.active_id().and_then(|id| self.tabs.index_of(id)).unwrap_or(0),
            }
        } else {
            // Respect the user's choice: keep no list of open sites on disk.
            Session::default()
        };
        if let Err(e) = config::save_json(&self.paths.session_file(), &session) {
            tracing::error!("could not save session: {e}");
        }
    }

    /// Save everything before the window closes. Safe to call twice.
    pub fn shutdown(&mut self) {
        if self.shut_down {
            return;
        }
        self.shut_down = true;
        self.save_session(Instant::now());
    }
}
