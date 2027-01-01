//! The normal windows of one profile. There is usually one; a saved session can open in another. They
//! share the engine, the settings, the bookmarks and `session.json`. Private windows are apart from
//! them, and from each other.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::extensions::Shared;
use super::{Browser, UserEvent, session_of};
use crate::adblock::AdBlockConfig;
use crate::config::{Config, Session};
use crate::memory::Cleanup;
use crate::storage::{Job, StorageEvent};
use crate::userscripts::UserScriptRule;

/// The windows that are open, in the order they were opened, and what each of them shows.
#[derive(Debug, Default)]
pub(super) struct Open {
    windows: BTreeMap<u32, Shown>,
    opened: u32,
    cleanup: Cleanup,
    pub extensions: Shared,
    /// The note of the New Tab page, once a window showed it. One text for all of them.
    notes: Option<String>,
}

#[derive(Debug, Default)]
struct Shown {
    session: Session,
    downloads: usize,
    /// A page of it loads or plays.
    busy: bool,
    /// What its hidden tabs take, in MB.
    hidden: f32,
}

pub(super) type SharedWindows = Rc<RefCell<Open>>;

impl Open {
    /// A window opens: its number.
    pub fn add(&mut self) -> u32 {
        self.opened += 1;
        self.windows.insert(self.opened, Shown::default());
        self.used(Instant::now());
        self.opened
    }

    /// Before the first window opens: the engine has to know whether there are any.
    pub fn with(extensions: Shared) -> SharedWindows {
        Rc::new(RefCell::new(Self { extensions, ..Self::default() }))
    }

    pub fn notes(&self) -> &str {
        self.notes.as_deref().unwrap_or_default()
    }

    /// The file is read once: what was saved since may still be on its way to the disk.
    pub fn read_notes(&mut self, file: &Path) -> &mut String {
        self.notes.get_or_insert_with(|| std::fs::read_to_string(file).unwrap_or_default())
    }

    pub fn len(&self) -> usize {
        self.windows.len()
    }

    fn show(&mut self, number: u32, session: Session) {
        if let Some(window) = self.windows.get_mut(&number) {
            window.session = session;
        }
    }

    pub fn set_downloads(&mut self, number: u32, running: usize) {
        if let Some(window) = self.windows.get_mut(&number) {
            window.downloads = running;
        }
    }

    pub fn downloads(&self) -> usize {
        self.windows.values().map(|w| w.downloads).sum()
    }

    /// The hidden tabs of window `number` take `mb`. Answers what those of the others take.
    pub fn hidden_elsewhere(&mut self, number: u32, mb: f32) -> f32 {
        if let Some(window) = self.windows.get_mut(&number) {
            window.hidden = mb;
        }
        self.windows.iter().filter(|(other, _)| **other != number).map(|(_, window)| window.hidden).sum()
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

/// Something that a normal window changed for all of them.
#[derive(Debug, Clone)]
pub enum News {
    Settings(Box<Config>),
    Scripts(Vec<UserScriptRule>),
    Zoom { host: String, level: f64 },
    /// The number on the button of an extension is another one.
    Badges,
    /// The browsing data was cleared.
    ForgetVisits,
    /// The stored list of downloads changed. `cleared`: what is over left it.
    Downloads { cleared: bool },
    /// The vault is gone: a window that has it open must not write to it any more.
    VaultErased,
    /// The person took back what was decided for this site, or for all.
    ForgetAnswers(Option<String>),
    /// The list of extensions is another one.
    Extensions,
    /// The note of the New Tab page has another text.
    Notes,
}

/// The note after a window saved `new`, which it wrote over `known`, when it is `now` by that time:
/// another window may have changed it. What somebody wrote stays, also when both changed the same words.
fn merge_notes(known: &str, now: &str, new: &str) -> String {
    if now == known || now.is_empty() {
        return new.to_string();
    }
    if new == known || new == now || new.is_empty() {
        return now.to_string();
    }
    let (theirs, ours) = (now.split_once(known), new.split_once(known));
    match (theirs, ours) {
        (Some((before, after)), _) if !known.is_empty() => [before, new, after].concat(),
        (_, Some((before, after))) if !known.is_empty() => [before, now, after].concat(),
        _ => format!("{now}\n{new}"),
    }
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

    /// This window closes for good while others stay: it doesn't come back with them.
    pub(super) fn leave_windows(&self) {
        self.leave_list();
        self.write_session();
    }

    pub(super) fn leave_list(&self) {
        let mut open = self.windows.borrow_mut();
        open.windows.remove(&self.number);
        open.extensions.window_closes(self.number);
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
                let shield_changed = config.adblock.enabled != self.config.adblock.enabled
                    || config.privacy.paused_sites != self.config.privacy.paused_sites;
                self.take_config(*config, false);
                if shield_changed {
                    self.settings_pages_follow();
                }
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
            News::ForgetAnswers(origin) => self.prompts.forget(origin.as_deref()),
            News::VaultErased => self.close_erased_vault(),
            News::Notes => self.chrome_dirty = true,
            News::Badges => self.chrome_dirty = true,
            News::Extensions => {
                self.show_extensions_again();
                self.plan_extension_check();
            }
        }
    }

    /// Write the settings, and give them to the other windows.
    pub(super) fn save_config(&self) {
        if self.storage_policy.allows_config_write() {
            self.save_file(self.paths.config_file(), &self.config);
            self.tell_windows(News::Settings(Box::new(self.config.clone())));
        }
    }

    /// `edit` numbers what this window saves, see `NewTabInfo::notes_edit`.
    pub(super) fn save_notes(&mut self, text: &str, known: &str, edit: u32) {
        if self.is_private() {
            return;
        }
        self.notes_edit = edit;
        let path = self.paths.notes_file();
        let mut open = self.windows.borrow_mut();
        let now = open.read_notes(&path);
        *now = merge_notes(known, now, text);
        self.chrome_dirty |= now != text;
        self.storage.send(Job::SaveFile { path, bytes: now.clone().into_bytes() });
        drop(open);
        self.tell_windows(News::Notes);
    }

    pub(super) fn forget_notes(&mut self) {
        self.windows.borrow_mut().notes = Some(String::new());
        // After the last words that may still wait to be saved.
        self.storage.send(Job::RemoveFile { path: self.paths.notes_file() });
        self.tell_windows(News::Notes);
    }

    /// The window that looked for updates closed. This one does it from now on.
    pub fn lead(&mut self) {
        self.leads = true;
        self.start_lists();
        self.schedule_update_check(crate::updater::STARTUP_DELAY_SECS);
        self.plan_extension_check();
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
    fn the_hidden_tabs_of_all_windows_share_a_limit() {
        let mut open = Open::default();
        let (a, b) = (open.add(), open.add());
        assert_eq!(open.hidden_elsewhere(a, 800.0), 0.0);
        assert_eq!(open.hidden_elsewhere(b, 300.0), 800.0);
        assert_eq!(open.hidden_elsewhere(a, 500.0), 300.0);
        open.windows.remove(&a);
        assert_eq!(open.hidden_elsewhere(b, 300.0), 0.0, "a closed window takes nothing");
    }

    #[test]
    fn a_note_written_in_two_windows_loses_nothing() {
        // Known to the window that saves, as it is by now, what it saves, and what comes out.
        for (known, now, new, all) in [
            ("milk", "milk", "milk, eggs", "milk, eggs"),
            ("", "", "milk", "milk"),
            ("milk", "milk", "", ""),
            // Another window wrote meanwhile.
            ("milk", "milk\neggs", "milk\nbread", "milk\nbread\neggs"),
            ("milk", "eggs, milk", "milk, bread", "eggs, milk, bread"),
            ("", "milk", "bread", "milk\nbread"),
            ("milk", "MILK", "milk\nbread", "MILK\nbread"),
            ("milk", "2 milk", "mill", "2 mill"),
            ("milk", "Milk", "mill", "Milk\nmill"),
            // It took everything out, or this one did.
            ("milk", "", "milk\nbread", "milk\nbread"),
            ("milk", "milk\neggs", "", "milk\neggs"),
            ("milk", "milk\neggs", "milk", "milk\neggs"),
            ("milk", "eggs", "eggs", "eggs"),
        ] {
            assert_eq!(merge_notes(known, now, new), all, "{known:?} {now:?} {new:?}");
        }
    }

    #[test]
    fn the_note_is_read_once_and_is_the_same_for_every_window() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt");
        std::fs::write(&file, "milk").unwrap();
        let mut open = Open::default();
        assert_eq!(open.notes(), "", "no window shows it");
        assert_eq!(open.read_notes(&file), "milk");
        // Taken out by one window, and not yet written, when another one opens.
        open.read_notes(&file).clear();
        assert_eq!((&*open.read_notes(&file).clone(), open.notes()), ("", ""));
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
