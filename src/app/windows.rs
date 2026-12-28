//! The normal windows of one profile. There is usually one; a saved session can open in another. They
//! share the engine, the settings, the bookmarks and `session.json`. Private windows are apart from
//! them, and from each other.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::{Browser, UserEvent, session_of};
use crate::adblock::AdBlockConfig;
use crate::config::{Config, Session, WindowPlace};
use crate::ipc::Shortcut;
use crate::keys;
use crate::memory::Cleanup;
use crate::storage::StorageEvent;
use crate::userscripts::UserScriptRule;

/// The windows that are open, in the order they were opened, and what each of them shows.
#[derive(Debug, Default)]
pub(super) struct Open {
    windows: BTreeMap<u32, Shown>,
    /// Windows that were closed while others stayed, the last one at the end. Only in memory.
    closed: Vec<(Session, Instant)>,
    opened: u32,
    cleanup: Cleanup,
}

#[derive(Debug, Default)]
struct Shown {
    session: Session,
    /// By which a person knows it, in the menus of the others. None: it has no tabs.
    name: Option<String>,
    downloads: usize,
    /// A page of it loads or plays.
    busy: bool,
    /// It has the page of a website.
    sites: bool,
}

pub(super) type SharedWindows = Rc<RefCell<Open>>;

/// How many closed windows can come back.
const CLOSED_LIMIT: usize = 5;

/// Letters of a title in the menu that names the windows.
const NAME_LIMIT: usize = 50;

impl Open {
    /// A window opens: its number.
    pub fn add(&mut self) -> u32 {
        self.opened += 1;
        self.windows.insert(self.opened, Shown::default());
        self.used(Instant::now());
        self.opened
    }

    /// The windows with tabs except `number`, the last one opened first: their numbers, and the names by
    /// which a person knows them.
    pub fn others(&self, number: u32) -> Vec<(u32, String)> {
        let others = self.windows.iter().rev().filter(|&(&n, _)| n != number);
        others.filter_map(|(&n, w)| Some((n, w.name.clone()?))).collect()
    }

    pub fn len(&self) -> usize {
        self.windows.len()
    }

    fn show(&mut self, number: u32, session: Session) {
        if let Some(window) = self.windows.get_mut(&number) {
            window.session = session;
        }
    }

    /// The window closes and the others stay: `Ctrl+Shift+T` brings it back to its `place`, or as large as the
    /// screen without one. One that only shows a new tab has nothing to bring.
    fn remember(&mut self, number: u32, place: Option<WindowPlace>, now: Instant) {
        let Some(window) = self.windows.get_mut(&number) else { return };
        let is_large = place.is_none();
        let session = std::mem::take(&mut window.session);
        // A session that says how large it was also says that it comes back.
        let session = Session { place, wanted: true, restart: is_large, maximized: is_large, ..session };
        if session.tabs.iter().all(|tab| super::is_new_tab(&tab.url)) {
            return;
        }
        if self.closed.len() == CLOSED_LIMIT {
            self.closed.remove(0);
        }
        self.closed.push((session, now));
    }

    /// The window that was closed last, when that was after `tab`: a tab that was closed then comes first.
    pub fn reopen(&mut self, tab: Option<Instant>) -> Option<Session> {
        if !self.window_is_next(tab) {
            return None;
        }
        self.closed.pop().map(|(session, _)| session)
    }

    /// Whether [`reopen`](Self::reopen) has one.
    pub fn window_is_next(&self, tab: Option<Instant>) -> bool {
        self.closed.last().is_some_and(|&(_, at)| tab.is_none_or(|tab| at >= tab))
    }

    /// The history goes, and they are part of it.
    pub fn forget_closed(&mut self) {
        self.closed = Vec::new();
    }

    pub fn set_downloads(&mut self, number: u32, running: usize) {
        if let Some(window) = self.windows.get_mut(&number) {
            window.downloads = running;
        }
    }

    pub fn downloads(&self) -> usize {
        self.windows.values().map(|w| w.downloads).sum()
    }

    /// Whether one of them has a website open: they share the rules of the blocker.
    pub fn any_sites(&mut self, number: u32, has: bool) -> bool {
        if let Some(window) = self.windows.get_mut(&number) {
            window.sites = has;
        }
        self.windows.values().any(|w| w.sites)
    }

    /// Something was done or loaded in one of them.
    pub fn used(&mut self, now: Instant) {
        self.cleanup.used(now);
    }

    /// Whether the browser is to give memory back now, and when to ask again. The engine is one for all
    /// windows: none of them may be `busy`.
    pub fn cleanup(&mut self, number: u32, busy: bool, now: Instant, since_input: impl FnOnce() -> Duration) -> (bool, Option<Instant>) {
        if let Some(window) = self.windows.get_mut(&number) {
            window.busy = busy;
        }
        self.cleanup.check(now, self.windows.values().any(|w| w.busy), since_input)
    }

    pub fn sessions(&self) -> Vec<Session> {
        self.windows.values().map(|w| w.session.clone()).filter(|s| !s.tabs.is_empty()).collect()
    }

    /// What `session.json` keeps: the first window, with the others in it. An older version reads the
    /// first one.
    fn file(&self) -> Session {
        let mut all = self.sessions().into_iter();
        let mut first = all.next().unwrap_or_default();
        first.windows = all.collect();
        first
    }
}

/// The title of the tab in front, and how many more there are.
fn name_of(title: &str, tabs: usize) -> String {
    let title: String = title.trim().chars().take(NAME_LIMIT).collect();
    if tabs > 1 { format!("{title} (+{})", tabs - 1) } else { title }
}

/// Something that a normal window changed for all of them.
#[derive(Debug, Clone)]
pub enum News {
    Settings(Box<Config>),
    Scripts(Vec<UserScriptRule>),
    Zoom { host: String, level: f64 },
    /// The browsing data was cleared.
    ForgetVisits,
    /// The stored list of downloads changed. `cleared`: what is over left it.
    Downloads { cleared: bool },
    /// The vault is gone: a window that has it open must not write to it any more.
    VaultErased,
}

impl Browser {
    /// What this window shows, in the list of all of them.
    pub(super) fn update_shown(&self) {
        if self.app.is_some() {
            return; // a site that was installed is opened by its shortcut
        }
        let mut session = session_of(&self.tabs, self.restarting, self.maximized);
        session.workspace.clone_from(&self.workspace);
        self.windows.borrow_mut().show(self.number, session);
    }

    /// Where the window is, for one that opens there again. None: it fills the screen.
    fn place(&self) -> Option<WindowPlace> {
        let window = &self.views.window;
        if window.is_maximized() || self.full_screen.is_on() {
            return None;
        }
        let (corner, size) = (window.outer_position().ok()?, window.outer_size());
        Some(WindowPlace { corner: (corner.x, corner.y), size: Some((size.width, size.height)) })
    }

    /// Whether a window comes back before the last closed tab of this one.
    pub(super) fn window_is_next(&self) -> bool {
        self.is_normal() && self.windows.borrow().window_is_next(self.tabs.closed_tabs().back().map(|tab| tab.at))
    }

    /// Bring back what was closed last: a tab of this window, or another window.
    pub(super) fn reopen_closed(&mut self) {
        if self.window_is_next() {
            let last_tab = self.tabs.closed_tabs().back().map(|tab| tab.at);
            let mut session = self.windows.borrow_mut().reopen(last_tab);
            // The monitor can be gone, and one that was minimized was nowhere.
            let is_seen = |place: &WindowPlace| {
                let (x, y) = (f64::from(place.corner.0) + 60.0, f64::from(place.corner.1) + 20.0);
                self.views.window.monitor_from_point(x, y).is_some()
            };
            if let Some(session) = &mut session {
                session.place = session.place.filter(is_seen);
            }
            return self.open_windows(session.into_iter().collect());
        }
        if let Some(id) = self.tabs.reopen_closed(Instant::now()) {
            self.refresh_favicon(id);
            self.activate_tab(id);
        }
    }

    /// The row of a menu for [`reopen_closed`](Self::reopen_closed).
    pub(super) fn reopen_row(&self) -> serde_json::Value {
        let (lang, is_window) = (self.config.language.as_str(), self.window_is_next());
        let label = if is_window { "contextMenu.reopenClosedWindow" } else { "contextMenu.reopenClosedTab" };
        serde_json::json!({
            "label": crate::i18n::t(lang, label),
            "action": "reopenClosedTab",
            "shortcut": keys::label(Shortcut::ReopenClosedTab, lang),
            "disabled": !is_window && self.tabs.closed_count() == 0,
        })
    }

    /// The other windows call this one by what the top bar shows now.
    pub(super) fn tell_name(&self) {
        let Some(tab) = self.tabs.active().filter(|_| self.is_normal()) else { return };
        let name = match (tab.title.trim(), super::is_new_tab(&tab.url)) {
            (_, true) => name_of(&crate::i18n::t(&self.config.language, "chrome.untitled"), self.tabs.len()),
            ("", _) => name_of(&tab.url, self.tabs.len()),
            (title, _) => name_of(title, self.tabs.len()),
        };
        if let Some(window) = self.windows.borrow_mut().windows.get_mut(&self.number) {
            window.name = Some(name);
        }
    }

    pub(super) fn is_only_window(&self) -> bool {
        self.windows.borrow().len() <= 1
    }

    /// The list of open tabs that the next start reads.
    pub(super) fn write_session(&self) {
        if !self.is_normal() {
            return;
        }
        let session = if self.config.performance.restore_tabs || self.restarting {
            self.windows.borrow().file()
        } else {
            // Respect the user's choice: keep no list of open sites on disk.
            Session::default()
        };
        self.save_file(self.paths.session_file(), &session);
    }

    /// This window closes for good while others stay: it doesn't come back with them, but the person can
    /// open it again.
    pub(super) fn leave_windows(&self) {
        self.windows.borrow_mut().remember(self.number, self.place(), Instant::now());
        self.leave_list();
        self.write_session();
    }

    pub(super) fn leave_list(&self) {
        let mut open = self.windows.borrow_mut();
        open.windows.remove(&self.number);
        if !open.any_sites(self.number, false) {
            // Its websites were the last ones.
            self.adblock.release();
        }
    }

    /// The other normal windows follow.
    pub(super) fn tell_windows(&self, news: News) {
        if !self.is_private() && !self.is_only_window() {
            let _ = self.proxy.send_event(UserEvent::News { from: self.window_id(), news });
        }
    }

    pub fn on_news(&mut self, news: News) {
        match news {
            News::Settings(config) => {
                let asked = |blocker: &AdBlockConfig| (blocker.lists_checked, blocker.lists_missing.clone());
                let lists_came = asked(&config.adblock) != asked(&self.config.adblock);
                self.take_config(*config, false);
                if lists_came {
                    self.after_lists();
                }
                self.tell_lists(None);
            }
            News::Scripts(rules) => self.userscripts.rules = rules,
            News::Zoom { host, level } => {
                if crate::zoom::is_default(level) {
                    self.zoom_levels.remove(&host);
                } else {
                    self.zoom_levels.insert(host, level);
                }
            }
            News::ForgetVisits => self.forget_visits(),
            News::Downloads { cleared } => self.read_downloads_again(cleared),
            News::VaultErased => self.close_erased_vault(),
        }
    }

    /// Write the settings, and give them to the other windows.
    pub(super) fn save_config(&self) {
        if self.storage_policy.allows_config_write() {
            self.save_file(self.paths.config_file(), &self.config);
            self.tell_windows(News::Settings(Box::new(self.config.clone())));
        }
    }

    /// The window that looked for updates closed. This one does it from now on.
    pub fn lead(&mut self) {
        self.leads = true;
        self.start_lists();
        self.schedule_update_check(crate::updater::STARTUP_DELAY_SECS);
    }

    pub fn leads(&self) -> bool {
        self.leads
    }

    /// Every window comes back after the update, as it is now.
    pub fn will_restart(&mut self) {
        self.restarting = true;
        self.update_shown();
    }

    /// Answers of the database go to every normal window: its own, and those that are for all.
    pub fn is_for_me(&self, event: &StorageEvent) -> bool {
        event.tag == 0 || self.queries.contains_key(&event.tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SessionTab;
    use crate::protocol::InternalPage;

    fn session(url: &str) -> Session {
        Session { tabs: vec![SessionTab { url: url.into(), ..Default::default() }], ..Default::default() }
    }

    #[test]
    fn the_file_has_every_window_and_an_older_version_reads_the_first() {
        let mut open = Open::default();
        let (a, b, c) = (open.add(), open.add(), open.add());
        open.show(a, session("https://a.test/"));
        open.show(b, session("https://b.test/"));
        // A window that has not said anything yet.
        assert_eq!((open.len(), open.file().windows.len()), (3, 1));
        open.show(c, session("https://c.test/"));
        let json = serde_json::to_string(&open.file()).unwrap();
        let back: Session = serde_json::from_str(&json).unwrap();
        assert_eq!(back.tabs[0].url, "https://a.test/");
        assert_eq!(back.windows.iter().map(|w| w.tabs[0].url.as_str()).collect::<Vec<_>>(), ["https://b.test/", "https://c.test/"]);
        // The first one closes: the next takes its place.
        open.windows.remove(&a);
        assert_eq!(open.file().tabs[0].url, "https://b.test/");
        open.set_downloads(b, 2);
        open.set_downloads(a, 7);
        assert_eq!(open.downloads(), 2);
    }

    #[test]
    fn a_closed_window_comes_back_before_the_tabs_that_were_closed_earlier() {
        let mut open = Open::default();
        let now = Instant::now();
        let at = |seconds| now + Duration::from_secs(seconds);
        let close = |open: &mut Open, url: &str, seconds| {
            let number = open.add();
            open.show(number, session(url));
            open.remember(number, None, at(seconds));
            open.windows.remove(&number);
        };
        assert!(open.reopen(None).is_none());
        close(&mut open, &InternalPage::NewTab.display_url(), 1);
        assert!(!open.window_is_next(None), "a window with a new tab only");
        close(&mut open, "https://a.test/", 10);
        assert!(open.reopen(Some(at(11))).is_none(), "the tab was closed after it");
        assert!(open.window_is_next(Some(at(9))));
        let back = open.reopen(Some(at(9))).unwrap();
        assert!(back.wanted && back.tabs[0].url == "https://a.test/");
        assert!(open.reopen(None).is_none(), "once");
        for n in 0..9 {
            close(&mut open, &format!("https://{n}.test/"), 20 + n);
        }
        assert_eq!(open.closed.len(), CLOSED_LIMIT);
        assert_eq!(open.reopen(None).unwrap().tabs[0].url, "https://8.test/", "the last one first");
        open.forget_closed();
        assert!(open.reopen(None).is_none(), "the history was cleared");
        // It never goes to the disk, nor back to the next start.
        close(&mut open, "https://b.test/", 60);
        assert!(!serde_json::to_string(&open.file()).unwrap().contains("b.test"));
    }

    #[test]
    fn a_menu_names_the_other_windows_by_what_they_show() {
        let mut open = Open::default();
        let (a, b, site) = (open.add(), open.add(), open.add());
        for (number, title, tabs) in [(a, " News\n", 3), (b, &*"ä".repeat(200), 1)] {
            open.windows.get_mut(&number).unwrap().name = Some(name_of(title, tabs));
        }
        assert_eq!(open.others(site), [(b, "ä".repeat(NAME_LIMIT)), (a, "News (+2)".into())]);
        assert_eq!(open.others(a).len(), 1, "a site in a window of its own has no tabs");
    }

    #[test]
    fn the_rules_stay_while_one_window_has_a_website() {
        let mut open = Open::default();
        let (a, b) = (open.add(), open.add());
        assert!(!open.any_sites(a, false));
        assert!(open.any_sites(b, true));
        assert!(open.any_sites(a, false), "the other window needs them");
        open.windows.remove(&b);
        assert!(!open.any_sites(b, true), "it is gone, whatever it still says");
    }

    #[test]
    fn a_page_that_plays_in_one_window_keeps_the_memory_of_all() {
        let mut open = Open::default();
        let (a, b) = (open.add(), open.add());
        let (later, still) = (Instant::now() + Duration::from_secs(60), || Duration::MAX);
        assert_eq!(open.cleanup(b, true, later, still), (false, None));
        assert_eq!(open.cleanup(a, false, later, still), (false, None), "the other window plays");
        assert_eq!(open.cleanup(b, false, later, still), (true, None));
        assert_eq!(open.cleanup(a, false, later, still), (false, None), "once for all of them");
        open.used(later);
        open.cleanup(b, true, later, still);
        open.windows.remove(&b);
        assert!(open.cleanup(a, false, later + Duration::from_secs(60), still).0, "the window that played is gone");
    }
}
