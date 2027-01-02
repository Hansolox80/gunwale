//! The Time Machine and the tabs: when a page is looked at, what `scheme://timemachine` and the panel
//! of the toolbar button ask, and what they get. The work itself is in [`crate::timemachine`], on its
//! own thread; here nothing reads or writes a file.
//!
//! A look at a page takes these steps, each with an event in between:
//! `read_page` (the script) → `consider` (is it new?) → `page_files` → `finish` (write it).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Value, json};

use super::overlay::PanelKind;
use super::{Browser, QueryTarget, UserEvent, is_web, reopen_tabs};
use crate::config::{Session, SessionGroup, SessionSplit, SessionTab};
use crate::ipc::Capability;
use crate::protocol::{self, InternalPage};
use crate::storage::{Query, unix_now};
use crate::tabs::{Placement, TabId, TabState};
use crate::timemachine::address::{self, Refusal};
use crate::timemachine::ask::{Ask, Format, NAME_LIMIT, NOTE_LIMIT, Pick, RestoreTo};
use crate::timemachine::library::{Handle, Library, Request, Step};
use crate::timemachine::store::{Kind, Saved, Snapshot, Store, Usage, from_hex};
use crate::timemachine::{self, CaptureMode, report};
use crate::webview::ViewKind;
use crate::{downloads, platform, stats};

/// A page has loaded, or came on the screen: it is looked at this much later.
const SETTLED_AFTER: Duration = Duration::from_secs(4);
/// Reading a page takes a few hundredths of a second. Nobody may feel them while writing or scrolling.
const QUIET: Duration = Duration::from_millis(700);
const TRY_AGAIN: Duration = Duration::from_secs(1);
/// For no longer than this: a mouse on an uneven table never rests.
const WAIT_FOR_QUIET: Duration = Duration::from_secs(20);
/// A page that doesn't answer.
const LOOK_LIMIT: Duration = Duration::from_secs(20);
const FILES_LIMIT: Duration = Duration::from_secs(8);
/// A page that is opened to be compared: how long it may load, and how long its pictures get.
const COMPARE_LIMIT: Duration = Duration::from_secs(40);
const COMPARE_AFTER: Duration = Duration::from_millis(2500);
/// How long the tabs may change before the session is saved again.
const SESSION_AFTER: Duration = Duration::from_secs(12 * 60);
/// Closing this many tabs at once is worth a session before.
const MANY_TABS: usize = 5;
/// The state of the panel while the Time Machine is turned off.
const OFF: &str = "off";
/// Rows of the panel.
const LAST: usize = 3;
const MOST_IN_TIMELINE: usize = 400;
const MOST_FOUND: usize = 60;
/// The text of a page that goes to the clipboard, in bytes.
const COPY_LIMIT: usize = 8 * 1024 * 1024;

/// What the thread of the Time Machine and the engine tell the window.
#[derive(Debug, Clone)]
pub enum MachineEvent {
    /// How often this page was saved, and when it was looked at last.
    Marked { tab: TabId, url: String, count: i64, seen_at: Option<i64> },
    /// A page is new: these files of it are needed. `fonts`: the second round.
    Wanted { tab: TabId, look: u64, ticket: u64, files: Vec<String>, fonts: bool },
    Ended { tab: TabId, look: u64, end: End },
    Last { url: String, count: i64, snapshots: Vec<Snapshot> },
    Answer { page: TabId, cap: Capability, n: u32, data: Option<Value>, changed: bool },
    /// The page of this snapshot has to be saved as it is now.
    CompareNow { page: TabId, n: u32, url: Option<String> },
    CopyText { page: TabId, n: u32, text: String },
    /// `count`: how many tabs were asked for.
    Restore { page: TabId, n: u32, windows: Vec<Session>, to: RestoreTo },
    Cleared { ok: bool },
}

/// How a look at a page ended.
#[derive(Debug, Clone)]
pub enum End {
    Saved(Box<Snapshot>),
    /// Nothing changed since this one.
    Same(Box<Snapshot>),
    Refused(Refusal),
    Failed,
}

/// Why a page is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Auto,
    /// The person asked, and the panel tells how it went.
    Asked,
    /// The page of the Time Machine waits for it. The tab is only there for that.
    Compare { page: TabId, n: u32 },
}

struct Look {
    number: u64,
    /// The clean address.
    url: String,
    purpose: Purpose,
    ticket: Option<u64>,
    /// While files come: a snapshot without some of them is better than none.
    enough: Option<platform::Enough>,
    until: Instant,
}

/// What is known about the page of a tab.
struct Mark {
    url: String,
    count: i64,
    seen_at: Option<i64>,
}

/// A page that is looked at soon.
struct Due {
    at: Instant,
    until: Instant,
}

/// A tab whose page is loading, to be compared.
struct Loading {
    page: TabId,
    n: u32,
    until: Instant,
}

/// The panel of the toolbar button.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Panel {
    #[serde(skip)]
    url: String,
    host: String,
    count: i64,
    last: Vec<Snapshot>,
    /// `saving`, `saved`, `same`, `failed`, or the end of a key that says why not.
    state: &'static str,
    /// Of the snapshot that `state` is about.
    saved: Option<Snapshot>,
    /// Only the result: the person used the keys or the menu of the page.
    brief: bool,
}

/// The part of a window that belongs to the Time Machine. A private window has none of it.
#[derive(Default)]
pub(super) struct Machine {
    library: Option<Handle>,
    looks: HashMap<TabId, Look>,
    number: u64,
    marks: HashMap<TabId, Mark>,
    due: HashMap<TabId, Due>,
    loading: HashMap<TabId, Loading>,
    panel: Panel,
    /// Only the newest search goes on.
    search: Arc<AtomicU64>,
    session_due: Option<Instant>,
}

impl Machine {
    pub fn new(library: Option<Handle>) -> Self {
        Self { library, ..Default::default() }
    }

    pub fn is_brief(&self) -> bool {
        self.panel.brief
    }

    /// A tab was closed, or its view is gone.
    pub fn forget(&mut self, tab: TabId) {
        self.marks.remove(&tab);
        self.due.remove(&tab);
        self.loading.remove(&tab);
        self.drop_look(tab);
    }

    fn drop_look(&mut self, tab: TabId) -> Option<Look> {
        let look = self.looks.remove(&tab)?;
        if let (Some(ticket), Some(library)) = (look.ticket, &self.library) {
            library.run(move |lib| lib.abandon(ticket));
        }
        Some(look)
    }
}

/// Send an event to a window from any thread.
fn sender(browser: &Browser) -> impl Fn(MachineEvent) + Clone + Send + use<> {
    let (proxy, window) = (browser.proxy.clone(), browser.views.window_id());
    move |event| {
        let _ = proxy.send_event(UserEvent::TimeMachine { window, event });
    }
}

/// `2026-12-27 14:05`, by the clock of this computer.
fn local_time(at: i64) -> String {
    let local = at + (stats::local_now_secs() - unix_now());
    let time = local.rem_euclid(86_400);
    format!("{} {:02}:{:02}", stats::day_key_from_unix(local), time / 3600, time % 3600 / 60)
}

/// The name of a file that is made from a snapshot.
fn export_name(snapshot: &Snapshot, ending: &str) -> String {
    let title = match snapshot.title.trim() {
        "" => snapshot.domain.as_str(),
        title => title,
    };
    let short: String = title.chars().take(80).map(|c| if matches!(c, '/' | '\\' | ':') { ' ' } else { c }).collect();
    let stamp = local_time(snapshot.taken_at).replace(':', ".");
    downloads::sanitize_file_name(&format!("{} {stamp}{ending}", short.trim()))
}

/// Write a file into the downloads folder. The answer has its name, or what went wrong.
fn save_as(folder: &std::path::Path, name: &str, bytes: &[u8]) -> Option<Value> {
    match downloads::save_new(folder, name, bytes, false) {
        Ok(path) => {
            // What is in it came from a website.
            crate::downloader::mark_as_download(&path);
            Some(json!({ "name": path.file_name().map(|n| n.to_string_lossy()) }))
        }
        Err(e) => {
            tracing::warn!("could not save a file of the Time Machine: {e}");
            None
        }
    }
}

fn picture_ending(mime: &str) -> &'static str {
    match mime {
        "image/png" => ".png",
        "image/gif" => ".gif",
        "image/webp" => ".webp",
        "image/svg+xml" => ".svg",
        "image/avif" => ".avif",
        _ => ".jpg",
    }
}

fn to_json(value: impl Serialize) -> Option<Value> {
    serde_json::to_value(value).ok()
}

/// What the tabs of a window were, for a session of the Time Machine: without the keys that an address
/// can hold, and without what was being typed.
pub(super) fn commit_of(mut session: Session) -> Session {
    for tab in &mut session.tabs {
        tab.url = if is_web(&tab.url) { address::clean_link(&tab.url) } else { tab.url.clone() };
        (tab.omnibox_draft, tab.search_draft, tab.scroll) = (None, None, None);
    }
    (session.restart, session.maximized, session.workspace, session.place) = (false, false, None, None);
    session
}

/// The part of `windows` that the person picked, as one window. All of it when nothing was picked.
fn picked(windows: Vec<Session>, picks: &[Pick]) -> Vec<Session> {
    if picks.is_empty() {
        return windows;
    }
    let mut out = Session::default();
    for (w, window) in windows.iter().enumerate() {
        let chosen: Vec<usize> =
            (0..window.tabs.len()).filter(|&t| picks.iter().any(|&Pick(pw, pt)| (pw, pt) == (w, t))).collect();
        let first = out.tabs.len();
        let mut groups: HashMap<usize, usize> = HashMap::new();
        for &t in &chosen {
            let tab = &window.tabs[t];
            let group = tab.group.and_then(|g| {
                let saved: &SessionGroup = window.groups.get(g)?;
                Some(*groups.entry(g).or_insert_with(|| {
                    out.groups.push(saved.clone());
                    out.groups.len() - 1
                }))
            });
            out.tabs.push(SessionTab { group, ..tab.clone() });
        }
        let place = |tab: usize| chosen.iter().position(|&t| t == tab).map(|p| p + first);
        if out.split.is_none()
            && let Some(split) = window.split
            && let (Some(primary), Some(secondary)) = (place(split.primary), place(split.secondary))
        {
            out.split = Some(SessionSplit { primary, secondary, ..split });
        }
        if let Some(active) = place(window.active_index) {
            out.active_index = active;
        }
    }
    vec![out]
}

impl Browser {
    // ------------------------------------------------------------------
    // Looking at pages
    // ------------------------------------------------------------------

    /// The page of a tab has loaded, changed its address or came on the screen.
    pub(super) fn notice_page(&mut self, tab: TabId) {
        let Some(library) = self.machine.library.clone() else { return };
        // Turned off, a page costs nothing: not even the question whether it was saved before.
        let page = self.tabs.get(tab).filter(|t| self.config.time_machine.enabled && is_web(&t.url));
        let Some(url) = page.map(|t| address::clean(&t.url)) else {
            self.machine.marks.remove(&tab);
            self.machine.due.remove(&tab);
            return;
        };
        if let Some(waiting) = self.machine.loading.remove(&tab) {
            let Loading { page, n, until } = waiting;
            // Again when it goes on to another address.
            self.machine.loading.insert(tab, Loading { page, n, until: until.min(Instant::now() + COMPARE_AFTER) });
            return;
        }
        let prefs = &self.config.time_machine;
        let automatic = prefs.automatic(&url);
        if self.machine.marks.get(&tab).is_none_or(|mark| mark.url != url) {
            self.machine.marks.remove(&tab);
            if automatic.is_some() || self.config.appearance.toolbar_buttons.time_machine {
                let send = sender(self);
                let asked = url.clone();
                library.run(move |lib| {
                    let (count, seen_at) = lib.ask(|store| Ok((store.of_page(&asked, 0)?.0, store.last_seen(&asked)?)));
                    send(MachineEvent::Marked { tab, url: asked, count, seen_at });
                });
            }
        }
        match automatic {
            Some((_, wait)) if !self.was_just_seen(tab, &url, wait) => {
                let now = Instant::now();
                self.machine.due.insert(tab, Due { at: now + SETTLED_AFTER, until: now + WAIT_FOR_QUIET });
            }
            _ => drop(self.machine.due.remove(&tab)),
        }
    }

    fn was_just_seen(&self, tab: TabId, url: &str, wait: i64) -> bool {
        let seen = self.machine.marks.get(&tab).filter(|mark| mark.url == url).and_then(|mark| mark.seen_at);
        let now = unix_now();
        seen.is_some_and(|seen| (seen..seen + wait).contains(&now))
    }

    /// Whether the page of the active tab was saved before (the dot on the toolbar button).
    pub(super) fn has_snapshots(&self) -> bool {
        let mark = self.tabs.active_id().and_then(|id| self.machine.marks.get(&id));
        mark.is_some_and(|mark| mark.count > 0)
    }

    /// Whether a snapshot can be made of the page in this tab.
    fn can_look_at(&self, tab: TabId) -> bool {
        self.tabs.get(tab).is_some_and(|t| is_web(&t.url))
            && self.views.kind(tab) == Some(ViewKind::Web)
            && !self.tab_errors.contains_key(&tab)
            && !self.engine_errors.contains(&tab)
    }

    fn look_at(&mut self, tab: TabId, kind: Kind, purpose: Purpose) -> bool {
        self.machine.due.remove(&tab);
        if !self.config.time_machine.enabled {
            return false;
        }
        let Some(library) = self.machine.library.clone().filter(|_| self.can_look_at(tab)) else { return false };
        let Some(url) = self.tabs.get(tab).map(|t| address::clean(&t.url)) else { return false };
        self.machine.drop_look(tab);
        self.machine.number += 1;
        let look = self.machine.number;
        let until = Instant::now() + LOOK_LIMIT;
        self.machine.looks.insert(tab, Look { number: look, url: url.clone(), purpose, ticket: None, enough: None, until });
        let Some(view) = self.views.view(tab) else { return false };
        let send = sender(self);
        let request = Request { url, kind, never: self.config.time_machine.never.clone() };
        let done = move |answer: Option<String>| {
            let Some(answer) = answer else {
                return send(MachineEvent::Ended { tab, look, end: End::Failed });
            };
            library.run(move |lib| {
                let end = match lib.consider(&answer, request, unix_now()) {
                    Step::Wanted { ticket, files } => {
                        return send(MachineEvent::Wanted { tab, look, ticket, files, fonts: false });
                    }
                    Step::Same(snapshot) => End::Same(snapshot),
                    Step::Refused(why) => End::Refused(why),
                    Step::Failed => End::Failed,
                };
                send(MachineEvent::Ended { tab, look, end });
            });
        };
        platform::read_page(view, timemachine::CAPTURE, Box::new(done));
        true
    }

    /// The page is new: get its style sheets, pictures and fonts from the engine, then write it.
    fn fetch_files(&mut self, tab: TabId, look: u64, ticket: u64, files: Vec<String>, fonts: bool) {
        let Some(library) = self.machine.library.clone() else { return };
        let there = self.tabs.get(tab).map(|t| address::clean(&t.url));
        let current = self.machine.looks.get_mut(&tab).filter(|l| l.number == look);
        let view = self.views.view(tab);
        let (Some(current), Some(view)) = (current.filter(|l| Some(&l.url) == there.as_ref()), view) else {
            return library.run(move |lib| lib.abandon(ticket));
        };
        current.ticket = Some(ticket);
        let limit = self.config.time_machine.limit_bytes();
        let send = sender(self);
        let end = {
            let send = send.clone();
            move |lib: &mut Library| {
                let end = match lib.finish(ticket, limit, unix_now()) {
                    Some(Saved::New(snapshot)) => End::Saved(Box::new(snapshot)),
                    Some(Saved::Same(snapshot)) => End::Same(Box::new(snapshot)),
                    None => End::Failed,
                };
                send(MachineEvent::Ended { tab, look, end });
            }
        };
        if files.is_empty() {
            return library.run(end);
        }
        let asked = files.clone();
        let done = move |got| {
            library.run(move |lib| {
                let more = lib.take_files(ticket, got, &asked);
                if fonts || platform::FILES_AT_ONCE || more.is_empty() {
                    end(lib);
                } else {
                    send(MachineEvent::Wanted { tab, look, ticket, files: more, fonts: true });
                }
            });
        };
        let enough = platform::page_files(view, files, Box::new(done));
        if let Some(current) = self.machine.looks.get_mut(&tab).filter(|l| l.number == look) {
            current.enough = Some(enough);
            current.until = Instant::now() + FILES_LIMIT;
        }
    }

    fn look_ended(&mut self, tab: TabId, look: u64, end: End) {
        if self.machine.looks.get(&tab).is_none_or(|l| l.number != look) {
            return;
        }
        let Some(Look { url, purpose, .. }) = self.machine.looks.remove(&tab) else { return };
        match &end {
            End::Refused(why) => tracing::debug!("a page was not saved: {why:?}"),
            End::Failed => tracing::debug!("a page could not be saved"),
            End::Saved(_) | End::Same(_) => {}
        }
        if let End::Saved(snapshot) | End::Same(snapshot) = &end {
            let mark = self.machine.marks.entry(tab).or_insert_with(|| Mark { url: url.clone(), count: 0, seen_at: None });
            if mark.url == url {
                mark.count = (mark.count + i64::from(matches!(end, End::Saved(_)))).max(1);
                mark.seen_at = Some(snapshot.seen_at.max(snapshot.taken_at));
            }
            self.chrome_dirty = true;
        }
        match purpose {
            Purpose::Auto => {}
            Purpose::Asked => {
                let panel = &mut self.machine.panel;
                (panel.state, panel.saved) = match &end {
                    End::Saved(snapshot) => ("saved", Some((**snapshot).clone())),
                    End::Same(snapshot) => ("same", Some((**snapshot).clone())),
                    End::Refused(why) => (why.key(), None),
                    End::Failed => ("failed", None),
                };
                self.overlay.data_changed(PanelKind::TimeMachine);
                self.ask_last(&url);
            }
            Purpose::Compare { page, n } => {
                let data = match &end {
                    End::Saved(snapshot) => json!({ "id": snapshot.id, "same": false }),
                    End::Same(snapshot) => json!({ "id": snapshot.id, "same": true }),
                    End::Refused(why) => json!({ "why": why.key() }),
                    End::Failed => Value::Null,
                };
                self.reply(page, Capability::TimeMachine, n, (!data.is_null()).then_some(data));
                self.close_after_comparing(tab);
            }
        }
        if matches!(end, End::Saved(_)) {
            self.tell_pages();
        }
    }

    /// The tab was opened by itself: it goes again, unless the person has looked at it.
    fn close_after_comparing(&mut self, tab: TabId) {
        let untouched = |t: &crate::tabs::Tab| t.state == TabState::Background && !t.typed && !t.pinned;
        if self.tabs.active_id() != Some(tab) && self.tabs.get(tab).is_some_and(untouched) {
            self.close_tab(tab);
        } else {
            self.mute(tab, false);
        }
    }

    fn mute(&mut self, tab: TabId, muted: bool) {
        if let Some(t) = self.tabs.get_mut(tab) {
            t.muted = muted;
            self.views.set_muted(tab, muted);
        }
    }

    /// Looks that are due, and the session. Returns when to come back.
    pub(super) fn tick_machine(&mut self, now: Instant) -> Option<Instant> {
        self.machine.library.as_ref()?;
        for tab in self.machine.due.iter().filter(|(_, d)| now >= d.at).map(|(&tab, _)| tab).collect::<Vec<_>>() {
            self.look_when_quiet(tab, now);
        }
        let late: Vec<TabId> = self.machine.looks.iter().filter(|(_, l)| now >= l.until).map(|(&tab, _)| tab).collect();
        for tab in late {
            let look = self.machine.looks.get_mut(&tab);
            if let Some(enough) = look.and_then(|l| l.enough.take().inspect(|_| l.until = now + LOOK_LIMIT)) {
                enough();
                continue;
            }
            let number = self.machine.looks.get(&tab).map_or(0, |l| l.number);
            if let (Some(ticket), Some(library)) = (self.machine.looks.get(&tab).and_then(|l| l.ticket), &self.machine.library) {
                library.run(move |lib| lib.abandon(ticket));
            }
            self.look_ended(tab, number, End::Failed);
        }
        let ready: Vec<TabId> = self.machine.loading.iter().filter(|(_, l)| now >= l.until).map(|(&tab, _)| tab).collect();
        for tab in ready {
            let Some(Loading { page, n, .. }) = self.machine.loading.remove(&tab) else { continue };
            if !self.look_at(tab, Kind::Manual, Purpose::Compare { page, n }) {
                self.reply(page, Capability::TimeMachine, n, None);
                self.close_after_comparing(tab);
            }
        }
        if self.machine.session_due.is_some_and(|at| now >= at) {
            self.commit_session("", false);
        }
        let machine = &self.machine;
        let times = machine.due.values().map(|d| d.at);
        let times = times.chain(machine.looks.values().map(|l| l.until)).chain(machine.loading.values().map(|l| l.until));
        times.chain(machine.session_due).min()
    }

    fn look_when_quiet(&mut self, tab: TabId, now: Instant) {
        let Some(due) = self.machine.due.remove(&tab) else { return };
        // It is looked at again when it comes back on the screen, or has loaded.
        let on_screen = (self.tabs.active_id() == Some(tab) || self.tabs.is_in_split(tab)) && !self.views.window.is_minimized();
        let Some(page) = self.tabs.get(tab).filter(|t| on_screen && !t.loading && !self.full_screen.is_on()) else { return };
        let url = address::clean(&page.url);
        let Some((kind, wait)) = self.config.time_machine.automatic(&url) else { return };
        if self.was_just_seen(tab, &url, wait) || self.machine.looks.contains_key(&tab) {
            return;
        }
        // What is typed in another program is not for this page.
        if now < due.until && self.views.window.is_focused() && platform::since_input() < QUIET {
            self.machine.due.insert(tab, Due { at: now + TRY_AGAIN, ..due });
            return;
        }
        self.look_at(tab, kind, Purpose::Auto);
    }

    pub(super) fn on_machine(&mut self, event: MachineEvent) {
        match event {
            MachineEvent::Marked { tab, url, count, seen_at } => {
                if self.tabs.get(tab).is_some_and(|t| address::clean(&t.url) == url) {
                    self.machine.marks.insert(tab, Mark { url, count, seen_at });
                    self.chrome_dirty |= self.tabs.active_id() == Some(tab);
                }
            }
            MachineEvent::Wanted { tab, look, ticket, files, fonts } => self.fetch_files(tab, look, ticket, files, fonts),
            MachineEvent::Ended { tab, look, end } => self.look_ended(tab, look, end),
            MachineEvent::Last { url, count, snapshots } => {
                let panel = &mut self.machine.panel;
                if panel.url == url {
                    (panel.count, panel.last) = (count, snapshots);
                    self.overlay.data_changed(PanelKind::TimeMachine);
                }
            }
            MachineEvent::Answer { page, cap, n, data, changed } => {
                self.reply(page, cap, n, data);
                if changed {
                    self.saved_pages_changed();
                }
            }
            MachineEvent::CompareNow { page, n, url } => self.compare_now(page, n, url),
            MachineEvent::CopyText { page, n, text } => {
                self.copy_text_to_clipboard(&text);
                self.reply(page, Capability::TimeMachine, n, Some(json!({})));
            }
            MachineEvent::Restore { page, n, windows, to } => {
                let tabs: usize = windows.iter().map(|w| w.tabs.len()).sum();
                self.reply(page, Capability::TimeMachine, n, (tabs > 0).then(|| json!({ "tabs": tabs })));
                if tabs > 0 {
                    self.restore_commit(windows, to);
                }
            }
            MachineEvent::Cleared { ok } => {
                self.clear_step_done(ok);
                self.saved_pages_changed();
            }
        }
    }

    // ------------------------------------------------------------------
    // The page and the panel
    // ------------------------------------------------------------------

    fn reply(&self, page: TabId, cap: Capability, n: u32, data: Option<Value>) {
        self.send_to_page(page, cap, &json!({ "type": "timeMachine", "n": n, "ok": data.is_some(), "data": data }));
    }

    /// Ask the thread something for a page. `changed`: it changes what the others show.
    fn ask_library(
        &self,
        page: TabId,
        cap: Capability,
        n: u32,
        changed: bool,
        question: impl FnOnce(&mut Library) -> Option<Value> + Send + 'static,
    ) {
        let Some(library) = &self.machine.library else { return self.reply(page, cap, n, None) };
        let send = sender(self);
        library.run(move |lib| {
            let data = question(lib);
            send(MachineEvent::Answer { page, cap, n, data, changed });
        });
    }

    /// The open pages of the Time Machine show something that is no longer true.
    fn tell_pages(&self) {
        for tab in self.tabs_showing(InternalPage::TimeMachine) {
            self.send_to_page(tab, Capability::TimeMachine, &json!({ "type": "timeMachineChanged" }));
        }
    }

    fn saved_pages_changed(&mut self) {
        self.machine.marks.clear();
        self.chrome_dirty = true;
        if let Some(tab) = self.tabs.active_id() {
            self.notice_page(tab);
        }
        self.tell_pages();
    }

    /// What the page needs at once, without the thread.
    pub(super) fn machine_state(&self) -> Value {
        json!({
            "type": "state",
            "appearance": self.appearance_payload(),
            "isPrivate": self.is_private(),
            "prefs": self.config.time_machine,
        })
    }

    pub(super) fn on_ask(&mut self, tab: Option<TabId>, cap: Capability, n: u32, ask: Ask) {
        let Some(page) = tab else {
            // The panel.
            match ask {
                Ask::SaveTab => self.save_active_tab(false),
                Ask::Show { id, compare } => self.show_in_machine(id, compare),
                _ => {}
            }
            return;
        };
        let folder = downloads::download_dir(&self.config.downloads.folder);
        let now = unix_now();
        match ask {
            Ask::State => self.ask_library(page, cap, n, false, |lib| {
                let usage: Usage = lib.ask(|store| store.usage());
                Some(json!({ "usage": usage, "domains": lib.ask(|store| store.domains()) }))
            }),
            Ask::Usage => self.ask_library(page, cap, n, false, |lib| to_json(lib.ask(|store| store.usage()))),
            Ask::Timeline { domain, page: of } => self.ask_library(page, cap, n, false, move |lib| {
                let pages = lib.ask(|store| store.pages(&domain));
                let snapshots = lib.ask(|store| store.timeline(&domain, of, MOST_IN_TIMELINE));
                Some(json!({ "pages": pages, "snapshots": snapshots }))
            }),
            Ask::Find { url } => self.ask_library(page, cap, n, false, move |lib| {
                let url = address::clean(&url);
                let (_, last) = lib.ask(|store| store.of_page(&url, 1));
                Some(json!({ "domain": address::domain_of(&url), "page": last.first().map(|s| s.page), "id": last.first().map(|s| s.id) }))
            }),
            Ask::Snapshot { id } => self.ask_library(page, cap, n, false, move |lib| {
                lib.ask(|store| {
                    store.used(id, now)?;
                    Ok(Some(json!({ "snapshot": store.snapshot(id)?, "before": store.before(id)? })))
                })
            }),
            Ask::Text { id } => {
                self.ask_library(page, cap, n, false, move |lib| lib.ask(|store| report::text(store, id).map(Some)));
            }
            Ask::Links { id } => {
                self.ask_library(page, cap, n, false, move |lib| lib.ask(|store| report::all_links(store, id).map(Some)));
            }
            Ask::Images { id } => {
                self.ask_library(page, cap, n, false, move |lib| lib.ask(|store| report::all_images(store, id).map(Some)));
            }
            Ask::Compare { a, b, all } => {
                self.ask_library(page, cap, n, false, move |lib| lib.ask(|store| report::compare(store, a, b, all).map(Some)));
            }
            Ask::Search { text } => {
                let (search, mine) = (Arc::clone(&self.machine.search), u64::from(n));
                search.store(mine, Ordering::Relaxed);
                self.ask_library(page, cap, n, false, move |lib| {
                    let old = || search.load(Ordering::Relaxed) != mine;
                    to_json(lib.ask(|store| store.search(&text, MOST_FOUND, &old)))
                });
            }
            Ask::Icons { mut origins } => {
                origins.truncate(200);
                self.query(QueryTarget::Page(page, cap), Query::FaviconKeys { origins });
            }

            Ask::Pin { id, on } => self.ask_library(page, cap, n, true, move |lib| change(lib, |store| store.pin(id, on))),
            Ask::Note { id, text } => {
                let text: String = text.trim().chars().take(NOTE_LIMIT).collect();
                self.ask_library(page, cap, n, true, move |lib| change(lib, |store| store.note(id, &text)));
            }
            Ask::Delete { id } => self.ask_library(page, cap, n, true, move |lib| change(lib, |store| store.delete(id))),
            Ask::DeletePage { id } => {
                self.ask_library(page, cap, n, true, move |lib| change(lib, |store| store.delete_page(id)));
            }
            Ask::DeleteDomain { domain } => {
                self.ask_library(page, cap, n, true, move |lib| change(lib, |store| store.delete_domain(&domain)));
            }
            Ask::DeleteUnpinned => self.ask_library(page, cap, n, true, |lib| {
                lib.ask(|store| store.delete_unpinned().and_then(|()| Ok(to_json(store.usage()?))))
            }),

            Ask::Mode { mode } => self.change_machine(|prefs| prefs.mode = mode),
            Ask::Watch { domain, on } => {
                self.change_machine(|prefs| {
                    prefs.watched.retain(|d| *d != domain);
                    if on {
                        prefs.never.retain(|d| *d != domain);
                        prefs.watched.push(domain);
                        // The star alone would do nothing there.
                        if prefs.mode == CaptureMode::Manual {
                            prefs.mode = CaptureMode::Watched;
                        }
                    }
                });
            }
            Ask::Never { domain, on } => {
                self.change_machine(|prefs| {
                    prefs.never.retain(|d| *d != domain);
                    if on {
                        prefs.never.push(domain);
                    }
                });
            }

            Ask::SaveTab => {}
            Ask::CompareNow { id } => {
                let Some(library) = &self.machine.library else { return self.reply(page, cap, n, None) };
                let send = sender(self);
                library.run(move |lib| {
                    let url = lib.ask(|store| Ok(Some(store.snapshot(id)?.url)));
                    send(MachineEvent::CompareNow { page, n, url });
                });
            }
            Ask::Show { id, compare } => self.show_in_machine(id, compare),
            Ask::Open { url } => {
                if is_web(&url) {
                    self.open_tab(&url, Placement::After(page));
                }
            }
            Ask::Copy { text } => {
                self.copy_text_to_clipboard(&text);
                self.reply(page, cap, n, Some(json!({})));
            }
            Ask::CopyText { id } => {
                let Some(library) = &self.machine.library else { return self.reply(page, cap, n, None) };
                let send = sender(self);
                library.run(move |lib| {
                    let mut text = lib.ask(|store| Ok(report::plain(&store.blocks(id)?)));
                    text.truncate(crate::tabs::cut(&text, COPY_LIMIT).len());
                    send(MachineEvent::CopyText { page, n, text });
                });
            }
            Ask::Export { id, format } => self.ask_library(page, cap, n, false, move |lib| {
                let (name, text) = lib.ask(|store| {
                    let snapshot = store.snapshot(id)?;
                    let (ending, text) = match format {
                        Format::Html => (".html", report::html(store, id)?),
                        Format::Markdown => {
                            (".md", report::markdown(&snapshot, &store.blocks(id)?, &local_time(snapshot.taken_at)))
                        }
                        Format::Text => (".txt", report::plain(&store.blocks(id)?)),
                        Format::Links => (" links.md", report::link_list(&store.links(id)?)),
                    };
                    Ok(Some((export_name(&snapshot, ending), text)))
                })?;
                save_as(&folder, &name, text.as_bytes())
            }),
            Ask::SaveImage { id, hash } => self.ask_library(page, cap, n, false, move |lib| {
                let hash = from_hex(&hash)?;
                let (name, bytes) = lib.ask(|store| {
                    let Some((mime, bytes)) = store.file(&hash)? else { return Ok(None) };
                    let snapshot = store.snapshot(id)?;
                    // A picture of this snapshot, and not any file that another page brought.
                    let image = store.images(id)?.into_iter().find(|image| image.file == Some(hash));
                    let Some(image) = image.filter(|_| mime.starts_with("image/")) else { return Ok(None) };
                    // In its page it can run nothing. Opened as a file, a drawing is a page of its own.
                    let drawn = mime == "image/svg+xml";
                    let Some(bytes) = (if drawn { crate::favicons::sanitize_svg(&bytes) } else { Some(bytes) }) else {
                        return Ok(None);
                    };
                    let name = downloads::file_name_from_url(&image.url);
                    // The picture was made smaller, and can be of another kind than its address says.
                    let stem = name.rsplit_once('.').map_or(name.as_str(), |(stem, _)| stem);
                    let stem = if stem.is_empty() { snapshot.domain.as_str() } else { stem };
                    Ok(Some((downloads::sanitize_file_name(&format!("{stem}{}", picture_ending(&mime))), bytes)))
                })?;
                save_as(&folder, &name, &bytes)
            }),

            Ask::Sessions => self.ask_library(page, cap, n, false, |lib| to_json(lib.ask(|store| store.sessions()))),
            Ask::Session { id } => {
                self.ask_library(page, cap, n, false, move |lib| lib.ask(|store| Ok(to_json(store.session(id)?))));
            }
            Ask::SaveSession { .. } if !self.config.time_machine.enabled => self.reply(page, cap, n, None),
            Ask::SaveSession { name } => {
                let name: String = name.trim().chars().take(NAME_LIMIT).collect();
                let windows = self.open_session();
                self.ask_library(page, cap, n, true, move |lib| {
                    let store = lib.store()?;
                    match store.save_session(&windows, &name, true, now) {
                        Ok(Some(saved)) => to_json(saved),
                        Ok(None) => None,
                        Err(e) => {
                            tracing::warn!("no session saved: {e}");
                            None
                        }
                    }
                });
            }
            Ask::NameSession { id, name } => {
                let name: String = name.trim().chars().take(NAME_LIMIT).collect();
                self.ask_library(page, cap, n, true, move |lib| change(lib, |store| store.name_session(id, &name)));
            }
            Ask::PinSession { id, on } => {
                self.ask_library(page, cap, n, true, move |lib| change(lib, |store| store.pin_session(id, on)));
            }
            Ask::DeleteSession { id } => {
                self.ask_library(page, cap, n, true, move |lib| change(lib, |store| store.delete_session(id)));
            }
            Ask::Restore { id, to, picks } => {
                let Some(library) = &self.machine.library else { return self.reply(page, cap, n, None) };
                let send = sender(self);
                library.run(move |lib| {
                    let windows = picked(lib.ask(|store| store.session(id)), &picks);
                    send(MachineEvent::Restore { page, n, windows, to });
                });
            }
        }
    }

    fn change_machine(&mut self, change: impl FnOnce(&mut timemachine::TimeMachinePrefs)) {
        let mut next = self.config.clone();
        change(&mut next.time_machine);
        next.sanitize();
        self.apply_config(next);
    }

    /// The preferences of the Time Machine changed, here or in Settings.
    pub(super) fn machine_prefs_changed(&mut self) {
        for tab in self.tabs_showing(InternalPage::TimeMachine) {
            self.send_page_state(tab, Capability::TimeMachine);
        }
        self.machine.due.clear();
        if !self.config.time_machine.enabled {
            return self.stop_machine();
        }
        if let Some(tab) = self.tabs.active_id() {
            self.notice_page(tab);
        }
        if let Some(library) = &self.machine.library {
            let limit = self.config.time_machine.limit_bytes();
            library.run(move |lib| {
                lib.ask(|store| store.keep_under(limit, None));
            });
        }
    }

    /// Turned off: what is under way ends here and writes nothing, and no timer stays. The file isn't
    /// touched.
    fn stop_machine(&mut self) {
        let looks: Vec<TabId> = self.machine.looks.keys().copied().collect();
        for tab in looks {
            match self.machine.drop_look(tab).map(|look| look.purpose) {
                Some(Purpose::Asked) => {
                    self.machine.panel.state = OFF;
                    self.overlay.data_changed(PanelKind::TimeMachine);
                }
                Some(Purpose::Compare { page, n }) => {
                    self.reply(page, Capability::TimeMachine, n, None);
                    self.close_after_comparing(tab);
                }
                Some(Purpose::Auto) | None => {}
            }
        }
        for (tab, Loading { page, n, .. }) in std::mem::take(&mut self.machine.loading) {
            self.reply(page, Capability::TimeMachine, n, None);
            self.close_after_comparing(tab);
        }
        self.machine.session_due = None;
        self.machine.marks.clear();
        self.chrome_dirty = true;
    }

    /// Icons for the page that asked: `origin -> address`.
    pub(super) fn send_icons(&self, page: TabId, pairs: Vec<(String, String)>) {
        let icons: serde_json::Map<String, Value> =
            pairs.into_iter().map(|(origin, key)| (origin, protocol::favicon_url(&key).into())).collect();
        self.send_to_page(page, Capability::TimeMachine, &json!({ "type": "icons", "icons": icons }));
    }

    /// The person wants to save the page in front. `brief`: with the keys or the menu of the page, so a
    /// small panel tells how it went.
    pub(super) fn save_active_tab(&mut self, brief: bool) {
        let Some(tab) = self.tabs.active_id().filter(|_| self.machine.library.is_some()) else { return };
        if !self.config.time_machine.enabled {
            // Keys pressed to save a page get an answer: why nothing was saved.
            if brief {
                self.fill_panel(true);
                self.machine.panel.state = OFF;
                self.show_machine_panel();
            }
            return;
        }
        if brief {
            self.fill_panel(true);
        }
        self.machine.panel.state = "saving";
        if !self.look_at(tab, Kind::Manual, Purpose::Asked) {
            self.machine.panel.state = Refusal::NotWeb.key();
        }
        if brief {
            self.show_machine_panel();
        } else {
            self.overlay.data_changed(PanelKind::TimeMachine);
        }
    }

    /// What the panel shows about the active tab.
    pub(super) fn fill_panel(&mut self, brief: bool) {
        let Some(tab) = self.tabs.active() else { return };
        let mark = self.machine.marks.get(&tab.id);
        let refused = address::refusal(&tab.url, &self.config.time_machine.never);
        let is_page = self.can_look_at(tab.id);
        let url = address::clean(&tab.url);
        self.machine.panel = Panel {
            host: address::domain_of(&tab.url).unwrap_or_default(),
            count: mark.filter(|m| m.url == url).map_or(0, |m| m.count),
            state: if !self.config.time_machine.enabled {
                OFF
            } else if is_page {
                refused.map_or("", Refusal::key)
            } else {
                Refusal::NotWeb.key()
            },
            url: url.clone(),
            brief,
            ..Panel::default()
        };
        if is_page {
            self.ask_last(&url);
        }
    }

    fn ask_last(&self, url: &str) {
        let Some(library) = &self.machine.library else { return };
        let (send, url) = (sender(self), url.to_string());
        library.run(move |lib| {
            let (count, snapshots) = lib.ask(|store| store.of_page(&url, LAST));
            send(MachineEvent::Last { url, count, snapshots });
        });
    }

    pub(super) fn panel_state(&self) -> Option<Value> {
        let mut panel = to_json(&self.machine.panel)?;
        panel["panel"] = "timeMachine".into();
        panel["appearance"] = self.appearance_payload();
        Some(panel)
    }

    /// Open the page of the Time Machine: at a snapshot, or at the page in front.
    pub(super) fn show_in_machine(&mut self, id: Option<i64>, compare: bool) {
        let here = self.tabs.active().filter(|t| is_web(&t.url)).map(|t| address::clean(&t.url));
        let at = match (id, here) {
            (Some(id), _) if compare => format!("compare={id}"),
            (Some(id), _) => format!("snapshot={id}"),
            (None, Some(url)) => format!("url={}", percent_encoding::utf8_percent_encode(&url, percent_encoding::NON_ALPHANUMERIC)),
            (None, None) => return self.open_internal(InternalPage::TimeMachine),
        };
        self.open_internal_with_hash(InternalPage::TimeMachine, &at);
    }

    /// Save the page at `url` as it is now, for the page of the Time Machine.
    fn compare_now(&mut self, page: TabId, n: u32, url: Option<String>) {
        let Some(url) = url.filter(|_| self.config.time_machine.enabled) else {
            return self.reply(page, Capability::TimeMachine, n, None);
        };
        if let Some(why) = address::refusal(&url, &self.config.time_machine.never) {
            return self.reply(page, Capability::TimeMachine, n, Some(json!({ "why": why.key() })));
        }
        // A tab that shows it can be hours old, so the page is always loaded again, out of sight.
        let before: Vec<TabId> = self.tabs.tabs().iter().map(|t| t.id).collect();
        self.open_behind(Some(page), &url, Placement::After(page));
        let opened = self.tabs.tabs().iter().map(|t| t.id).find(|id| !before.contains(id));
        match opened.filter(|&tab| self.views.has_view(tab)) {
            Some(tab) => {
                self.mute(tab, true);
                let until = Instant::now() + COMPARE_LIMIT;
                self.machine.loading.insert(tab, Loading { page, n, until });
            }
            None => self.reply(page, Capability::TimeMachine, n, None),
        }
    }

    // ------------------------------------------------------------------
    // Sessions
    // ------------------------------------------------------------------

    /// What is open now, one entry for each window.
    fn open_session(&self) -> Vec<Session> {
        self.update_shown();
        self.windows.borrow().sessions().into_iter().map(commit_of).collect()
    }

    /// The tabs changed: the session is saved when some time has passed, not each time.
    pub(super) fn session_changed(&mut self) {
        if self.machine.library.is_some() && self.saves_sessions() {
            self.machine.session_due.get_or_insert_with(|| Instant::now() + SESSION_AFTER);
        }
    }

    /// Before many tabs are closed at once.
    pub(super) fn commit_before_closing(&mut self, tabs: usize) {
        if tabs >= MANY_TABS && self.saves_sessions() {
            self.commit_session("", false);
        }
    }

    /// Sessions that nobody asked for.
    pub(super) fn saves_sessions(&self) -> bool {
        self.config.time_machine.enabled && self.config.time_machine.sessions
    }

    pub(super) fn commit_session(&mut self, name: &str, manual: bool) {
        self.machine.session_due = None;
        let Some(library) = self.machine.library.as_ref().filter(|_| self.config.time_machine.enabled) else { return };
        let (windows, name, now) = (self.open_session(), name.to_string(), unix_now());
        // A browser that shows only its own pages has nothing to come back to.
        if !windows.iter().flat_map(|w| &w.tabs).any(|t| is_web(&t.url)) {
            return;
        }
        library.run(move |lib| {
            let Some(store) = lib.store() else { return };
            if let Err(e) = store.save_session(&windows, &name, manual, now) {
                tracing::warn!("no session saved: {e}");
            }
        });
    }

    pub(super) fn open_windows(&self, windows: Vec<Session>) {
        for mut session in windows {
            session.wanted = true;
            let _ = self.proxy.send_event(UserEvent::OpenWindow { session: Box::new(session) });
        }
    }

    pub(super) fn restore_commit(&mut self, mut windows: Vec<Session>, to: RestoreTo) {
        match to {
            RestoreTo::NewWindow => self.open_windows(windows),
            RestoreTo::Here => {
                let mut front = None;
                for session in &windows {
                    front = front.or(reopen_tabs(&mut self.tabs, session, Instant::now()));
                }
                self.mark_changed();
                if let Some(tab) = front {
                    self.activate_tab(tab);
                }
            }
            RestoreTo::Replace => {
                self.commit_session("", false);
                let old: Vec<TabId> = self.tabs.tabs().iter().map(|t| t.id).collect();
                let first = windows.remove(0);
                let Some(front) = reopen_tabs(&mut self.tabs, &first, Instant::now()) else { return };
                self.workspace = first.workspace;
                self.activate_tab(front);
                for tab in old {
                    self.close_tab(tab);
                }
                self.mark_changed();
                self.open_windows(windows);
            }
        }
    }

    // ------------------------------------------------------------------
    // Clearing
    // ------------------------------------------------------------------

    /// Delete what was saved since a time, or everything. [`MachineEvent::Cleared`] tells the end.
    /// False when this window has no Time Machine.
    pub(super) fn clear_machine(&mut self, since: Option<i64>) -> bool {
        let Some(library) = self.machine.library.clone() else { return false };
        for tab in self.machine.looks.keys().copied().collect::<Vec<_>>() {
            self.machine.drop_look(tab);
        }
        self.machine.due.clear();
        self.machine.session_due = None;
        let send = sender(self);
        library.run(move |lib| {
            let ok = match since {
                None => lib.erase(),
                Some(since) => !lib.exists() || lib.store().is_some_and(|store| store.delete_since(since).is_ok()),
            };
            send(MachineEvent::Cleared { ok });
        });
        true
    }
}

/// `None`, which the page shows as a failure, when it was not done.
fn change(lib: &mut Library, act: impl FnOnce(&mut Store) -> rusqlite::Result<()>) -> Option<Value> {
    lib.ask(|store| act(store).map(|()| Some(json!({}))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::{SplitOrientation, TabGroupColor};

    fn tab(url: &str, group: Option<usize>) -> SessionTab {
        SessionTab { url: url.into(), title: url.into(), group, ..Default::default() }
    }

    fn group(name: &str) -> SessionGroup {
        SessionGroup { name: name.into(), color: TabGroupColor::Teal, ..Default::default() }
    }

    fn window() -> Session {
        Session {
            tabs: vec![tab("https://a.example/", None), tab("https://b.example/", Some(1)), tab("https://c.example/", Some(0)), tab("https://d.example/", Some(1))],
            groups: vec![group("One"), group("Two")],
            split: Some(SessionSplit { primary: 1, secondary: 3, ratio: 0.5, orientation: SplitOrientation::Vertical }),
            active_index: 3,
            ..Default::default()
        }
    }

    #[test]
    fn picked_tabs_keep_their_group_and_their_split() {
        let all = picked(vec![window(), window()], &[]);
        assert_eq!(all.len(), 2, "everything stays as it was");
        let some = picked(vec![window(), window()], &[Pick(1, 3), Pick(1, 1), Pick(0, 0), Pick(7, 7)]);
        let [one] = some.as_slice() else { panic!("one window") };
        let urls: Vec<&str> = one.tabs.iter().map(|t| t.url.as_str()).collect();
        assert_eq!(urls, ["https://a.example/", "https://b.example/", "https://d.example/"], "in their order");
        assert_eq!(one.tabs.iter().map(|t| t.group).collect::<Vec<_>>(), [None, Some(0), Some(0)]);
        assert_eq!(one.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Two"]);
        assert_eq!((one.split.unwrap().primary, one.split.unwrap().secondary, one.active_index), (1, 2, 2));
        let half = picked(vec![window()], &[Pick(0, 1)]);
        assert!(half[0].split.is_none(), "half a pair is no pair");
        assert!(picked(vec![window()], &[Pick(9, 0)])[0].tabs.is_empty());
    }

    #[test]
    fn a_session_keeps_no_keys_and_no_drafts() {
        let mut session = window();
        session.tabs[0].url = "https://a.example/x?token=secret&page=2".into();
        session.tabs[0].omnibox_draft = Some("half typed".into());
        session.tabs[1].url = InternalPage::Settings.display_url();
        session.restart = true;
        let saved = commit_of(session);
        assert_eq!(saved.tabs[0].url, "https://a.example/x?page=2");
        assert!(saved.tabs[0].omnibox_draft.is_none() && !saved.restart);
        assert_eq!(saved.tabs[1].url, InternalPage::Settings.display_url());
    }

    #[test]
    fn names_of_files_say_what_and_when() {
        let snapshot = |title: &str| Snapshot {
            id: 1,
            hash: String::new(),
            page: 1,
            domain: "a.example".into(),
            url: "https://a.example/".into(),
            title: title.into(),
            taken_at: 0,
            seen_at: 0,
            kind: Kind::Auto,
            note: String::new(),
            pinned: false,
            delta: None,
            size: 0,
            raw: 0,
            fresh: 0,
            lines: 0,
            links: 0,
            images: 0,
            width: 0,
        };
        let name = export_name(&snapshot("News: a/b?"), ".md");
        assert!(name.starts_with("News  a b") && name.ends_with(".md") && !name.contains(['/', ':', '?']), "{name}");
        assert!(export_name(&snapshot(" "), ".html").starts_with("a.example "));
        let long = export_name(&snapshot(&"x".repeat(500)), " links.md");
        assert!(long.ends_with(" links.md") && long.len() < 130, "{long}");
    }
}
