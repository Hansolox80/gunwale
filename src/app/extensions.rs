//! The extensions of the person in the windows: adding one, what its button does, new versions, and what
//! Settings says about them. What may happen to the list is decided in [`crate::extensions`].

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tao::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};

use super::overlay::PanelKind;
use super::windows::News;
use super::{Browser, Placement, UserEvent, is_web, page_cap, unix_now};
use crate::keys;
use crate::config::save_json;
use crate::extensions::install::{self, Failure, Origin, Place, Ready};
use crate::extensions::manifest::{self, Right, explain};
use crate::extensions::{Badge, side_script, package, Asked, Extension, Extensions, Refusals, Source, Step, id_of_address, leftover, page_script};
use crate::ipc::{ExtensionAct, StoreAct};
use crate::prompts::{Ask, OfExtension, Question, hold};
use crate::protocol::InternalPage;
use crate::tabs::{Tab, TabId};
use crate::webapps::WebApp;
use crate::webview::{LogicalRect, PanelNews};
use crate::{favicons, platform, private_mode};

pub(super) const PANEL_WIDTH: f64 = 340.0;
/// Of the side panel, as wide as other browsers make theirs at first.
pub(super) const SIDE_WIDTH: u32 = 360;
/// How often the stores are asked for newer versions, and when to try again without an answer.
const CHECK_EVERY: u64 = 24 * 60 * 60;
const TRY_AGAIN: u64 = 60 * 60;
/// The pages of the person come first.
const CHECK_AFTER: Duration = Duration::from_secs(60);
/// A click on the button of an open panel takes the keyboard from it first, which closes it.
const REOPEN_GUARD: Duration = Duration::from_millis(300);

/// What all windows of a profile share.
#[derive(Debug, Default)]
pub(super) struct Shared {
    pub all: Extensions,
    /// What the engine could not do since the start.
    failed: HashSet<String>,
    /// The last step of the engine.
    last: Option<Step>,
    /// The window that talks with the engine about them.
    busy: Option<u32>,
    /// The engine was asked since the start what it has.
    compared: bool,
    /// Our part of each was compared with that of this version of the browser.
    is_current: bool,
    refusals: Refusals,
    /// The number on the button of each, while the browser runs.
    badges: HashMap<String, Badge>,
    /// Packages that are unpacked now, or wait for the answer of the person.
    unpacked: usize,
}

impl Shared {
    pub fn new(all: Extensions) -> Self {
        Self { all, ..Self::default() }
    }

    /// The window is gone, and with it the answer that it waited for.
    pub fn window_closes(&mut self, number: u32) {
        self.busy.take_if(|busy| *busy == number);
    }
}

/// What the panel under the button shows.
#[derive(Debug, Default)]
enum Shows {
    #[default]
    List,
    Getting(u64),
    /// One that is not on the list yet.
    Review(Box<Ready>),
    /// A newer version, which may do more.
    Update(String),
    Failed(Failure),
    Added(String),
    /// It asked for its side panel, which the person has not turned on.
    Side(String),
}

/// What one window has open.
#[derive(Debug, Default)]
pub(super) struct ExtensionPanels {
    shows: Shows,
    asked: u64,
    /// To run in the panel once its page is there: it can't show anything before.
    first: Option<String>,
    closed: Option<(String, Instant)>,
    /// What the page of the open panel asked for. Zero until it did.
    size: (f64, f64),
    /// It starts again with what the person allowed. `true`: its panel comes back then.
    restarts: Option<(String, bool)>,
    /// When to ask the stores.
    due: Option<Instant>,
    checking: bool,
    /// How the last question to the stores ended, and what the extensions take.
    result: Option<&'static str>,
    memory: (HashMap<String, f32>, Option<f32>),
    /// The page of a store that waits for the end of what its button began.
    store: Option<TabId>,
    /// The page that an extension wanted in the side panel before the person turned that on.
    side_wanted: Option<(String, String)>,
}

/// An answer that comes from another thread, or later from the engine.
#[derive(Debug, Clone)]
pub enum ExtensionNews {
    Got { asked: u64, result: Result<Box<Ready>, Failure> },
    /// Newer versions, each with the mark of the one that it is for. `whole`: every store answered.
    Newer { found: Vec<(String, Ready)>, whole: bool, by_hand: bool },
    There(Option<HashMap<String, bool>>),
    Done(Step, Option<bool>),
    Memory(HashMap<String, f32>, Option<f32>),
    /// The person answered what an extension asked, under this number, or for its button (none).
    Decided { id: String, number: Option<String>, rights: Vec<Right>, yes: bool },
    /// The button of a store that removes: in this tab.
    Leaves { id: String, tab: TabId, yes: bool },
}

impl Browser {
    /// Whether this window has to do with extensions at all.
    pub(super) fn may_extend(&self) -> bool {
        platform::EXTENSIONS && self.is_normal()
    }

    fn with_extensions<T>(&self, work: impl FnOnce(&mut Shared) -> T) -> T {
        work(&mut self.windows.borrow_mut().extensions)
    }

    pub(super) fn extension<T>(&self, id: &str, of: impl FnOnce(&Extension) -> T) -> Option<T> {
        self.windows.borrow().extensions.all.find(id).map(of)
    }

    fn send_later(&self) -> impl Fn(ExtensionNews) + Send + use<> {
        let (proxy, window) = (self.proxy.clone(), self.window_id());
        move |news| {
            let _ = proxy.send_event(UserEvent::Extensions { window, news });
        }
    }

    // ------------------------------------------------------------------
    // The list and the engine
    // ------------------------------------------------------------------

    /// Change the list. It is on the disk when this returns, or nothing changed.
    fn change_extensions(&mut self, change: impl FnOnce(&mut Extensions) -> bool) -> bool {
        let mut next = self.with_extensions(|shared| shared.all.clone());
        if !change(&mut next) {
            return false;
        }
        if let Err(e) = save_json(&self.paths.extensions_file(), &next) {
            tracing::error!("the list of extensions was not written: {e}");
            return false;
        }
        self.with_extensions(|shared| shared.all = next);
        self.show_extensions_again();
        self.tell_windows(News::Extensions);
        true
    }

    /// The list is another one: whatever shows it follows.
    pub(super) fn show_extensions_again(&mut self) {
        self.tell_extension_keys();
        let lost = self.views.docked().is_some_and(|id| self.extension(id, |e| e.enabled && e.side && e.now.side) != Some(true));
        if lost {
            self.close_side();
        }
        let is_over = |url: &str| id_of_address(url).is_some() && self.extension_page(url).is_none();
        let over: Vec<TabId> = self.tabs.tabs().iter().filter(|t| is_over(&t.url)).map(|t| t.id).collect();
        over.into_iter().for_each(|tab| self.close_tab(tab));
        self.chrome_dirty = true;
        self.overlay.data_changed(PanelKind::Extensions);
        self.tell_extensions_page();
        let stores: Vec<TabId> = self.tabs.tabs().iter().filter(|t| install::store_of(&t.url).is_some()).map(|t| t.id).collect();
        stores.into_iter().for_each(|tab| self.tell_store(tab, "here", true));
    }

    /// A page changed its address by itself. A store shows another extension then.
    pub(super) fn store_moves(&self, tab: TabId, url: &str) {
        if install::store_of(url).is_some() {
            self.tell_store(tab, "here", true);
        }
    }

    fn tell_extensions_page(&mut self) {
        let state = json!({ "type": "extensions", "extensions": self.extensions_state() });
        let Some(cap) = page_cap(InternalPage::Settings) else { return };
        for tab in self.tabs_showing(InternalPage::Settings) {
            self.send_to_page(tab, cap, &state);
        }
    }

    /// A website opens. The first one since the start brings the engine in line with the list.
    pub(super) fn website_opens(&mut self) {
        if self.engine_switches.extensions && !self.with_extensions(|shared| shared.compared) {
            self.sync_extensions();
        }
    }

    /// Bring the engine in line with the list, a step at a time. Without extensions it was started
    /// without them, and the list waits for the next start.
    fn sync_extensions(&mut self) {
        let number = self.number;
        if !self.engine_switches.extensions || self.with_extensions(|shared| shared.busy.is_some()) {
            return self.sweep_extensions();
        }
        let tell = self.send_later();
        let (needed, view) = match self.views.lasting_site_view() {
            Ok(found) => found,
            Err(e) => return tracing::error!("no view to change the extensions with: {e}"),
        };
        platform::extensions_there(view, move |there| {
            tell(ExtensionNews::There(there));
            drop(needed);
        });
        self.with_extensions(|shared| (shared.busy, shared.compared) = (Some(number), true));
    }

    fn on_extensions_there(&mut self, there: Option<HashMap<String, bool>>) {
        let Some(there) = there else {
            return self.with_extensions(|shared| (shared.busy, shared.last) = (None, None));
        };
        let failed = self.with_extensions(|shared| shared.failed.clone());
        let (mut step, mut same) = (None, false);
        let before = self.with_extensions(|shared| shared.all.clone());
        let dir = self.paths.extensions_dir();
        let is_first = self.with_extensions(|shared| !std::mem::replace(&mut shared.is_current, true));
        let saved = self.change_extensions(|all| {
            if is_first {
                all.read_again(|version| !manifest::is_current(&dir.join(&version.mark), &version.mark));
            }
            step = all.next_step(&there, &failed);
            same = *all == before;
            !same
        });
        let Some(step) = step.filter(|_| saved || same) else {
            self.with_extensions(|shared| (shared.busy, shared.last) = (None, None));
            self.show_extensions_again();
            return self.sweep_extensions();
        };
        let tell = self.send_later();
        if let Step::Add { id, mark } = &step {
            let granted = self.extension(id, |e| e.granted.clone()).unwrap_or_default();
            if let Err(e) = manifest::renew(&dir.join(mark), mark, &granted) {
                tracing::error!("the files of an extension were not made ready: {e}");
                return tell(ExtensionNews::Done(step, Some(false)));
            }
        }
        match self.views.lasting_site_view() {
            Ok((needed, view)) => {
                let did = step.clone();
                platform::change_extensions(view, &step, &dir, move |ok| {
                    tell(ExtensionNews::Done(did, ok));
                    drop(needed);
                });
            }
            Err(e) => {
                tracing::error!("no view to change the extensions with: {e}");
                self.with_extensions(|shared| shared.busy = None);
            }
        }
    }

    fn on_extension_step(&mut self, step: &Step, ok: Option<bool>) {
        self.with_extensions(|shared| shared.busy = None);
        let Some(ok) = ok else { return };
        // The same step twice in a row: the engine said yes and did nothing.
        let ok = ok && self.with_extensions(|shared| shared.last.replace(step.clone())).as_ref() != Some(step);
        tracing::info!("extensions: {step:?} {}", if ok { "done" } else { "refused" });
        // Its page at the side belongs to what the engine had before.
        if self.views.docked() == Some(step.id()) {
            self.close_side();
        }
        let mut goes_on = true;
        self.change_extensions(|all| {
            goes_on = all.done(step, ok);
            true
        });
        if !goes_on {
            self.with_extensions(|shared| shared.failed.insert(step.id().to_string()));
        }
        if let Some((id, opens)) = self.extensions.restarts.take_if(|(id, _)| id == step.id()) {
            self.extension_is_back(&id, opens && ok);
        }
        self.sync_extensions();
    }

    /// Delete what no version of the list needs, once nobody works with it.
    fn sweep_extensions(&self) {
        let dir = self.paths.extensions_dir();
        let old = self.with_extensions(|shared| {
            let is_used = shared.busy.is_some() || shared.unpacked > 0 || !shared.all.removed.is_empty();
            if is_used { Vec::new() } else { leftover(&dir, &shared.all.marks()) }
        });
        if old.is_empty() {
            return;
        }
        let deleted = std::thread::Builder::new().name("old-extensions".into()).spawn(move || {
            for folder in old {
                if let Err(e) = std::fs::remove_dir_all(folder) {
                    tracing::warn!("an old version of an extension was not deleted: {e}");
                }
            }
        });
        if let Err(e) = deleted {
            tracing::warn!("no thread to delete old extensions: {e}");
        }
    }

    pub(super) fn on_extensions(&mut self, news: ExtensionNews) {
        match news {
            ExtensionNews::There(there) => self.on_extensions_there(there),
            ExtensionNews::Done(step, ok) => self.on_extension_step(&step, ok),
            ExtensionNews::Got { asked, result } => self.on_extension_got(asked, result),
            ExtensionNews::Newer { found, whole, by_hand } => self.on_newer_extensions(found, whole, by_hand),
            ExtensionNews::Decided { id, number, rights, yes } => self.on_extension_decided(&id, number, &rights, yes),
            ExtensionNews::Leaves { id, tab, yes } => {
                if yes {
                    self.on_extension_act(ExtensionAct::Remove, &id, "");
                }
                self.tell_store(tab, "remove", yes);
            }
            ExtensionNews::Memory(scripts, total) => {
                self.extensions.memory = (scripts, total);
                self.show_extensions_again();
            }
        }
    }

    /// Remove them all, with what they kept.
    pub(super) fn forget_extensions(&mut self) {
        let ids: Vec<String> = self.with_extensions(|shared| shared.all.list.iter().map(|e| e.id.clone()).collect());
        if !ids.is_empty() && self.change_extensions(|all| ids.iter().map(|id| all.remove(id)).count() > 0) {
            self.sync_extensions();
        }
    }

    // ------------------------------------------------------------------
    // Adding one
    // ------------------------------------------------------------------

    /// The extension of the store whose page is on the screen, unless it is here already.
    pub(super) fn extension_on_screen(&self) -> Option<(Source, String)> {
        let page = self.tabs.active().filter(|t| self.may_extend() && !self.tab_errors.contains_key(&t.id))?;
        install::store_page(&page.url).filter(|(_, id)| self.extension(id, |_| ()).is_none())
    }

    /// The person used the button of the store itself, and not ours in the address bar.
    pub(super) fn is_extension_wanted(&self, download: &str) -> bool {
        install::is_store_button(download) && self.extension_on_screen().is_some()
    }

    /// The page of a store used what Chrome and Edge give it. It gets the box that our own button opens, and
    /// hears how that ended.
    pub(super) fn on_store_asks(&mut self, tab: TabId, act: StoreAct, id: &str) {
        let page = self.tabs.get(tab).filter(|t| self.may_extend() && !self.tab_errors.contains_key(&t.id));
        let store = page.and_then(|t| install::store_of(&t.url));
        let is_here = self.extension(id, |e| e.enabled);
        let name = match act {
            StoreAct::List => return self.tell_store(tab, "here", true),
            StoreAct::Add => "add",
            StoreAct::Remove => "remove",
            StoreAct::Enable => "enable",
        };
        let Some(store) = store.filter(|_| package::is_id(id) && self.tabs.active_id() == Some(tab)) else {
            return self.tell_store(tab, name, false);
        };
        match (act, is_here) {
            (StoreAct::Add, None) => {
                self.get_extension(Origin::Store(store, id.to_string()));
                self.extensions.store = Some(tab);
            }
            (StoreAct::Remove, Some(_)) => {
                let Some(of) = self.extension(id, |e| OfExtension {
                    id: id.to_string(),
                    name: e.now.name.clone(),
                    icon: e.now.icon.clone(),
                    source: e.source,
                    rights: Vec::new(),
                    may: Vec::new(),
                    by_store: true,
                }) else {
                    return;
                };
                let (tell, address) = (self.send_later(), format!("{}://{id}/", crate::extensions::SCHEME));
                let id = id.to_string();
                let answer = hold(move |reply| tell(ExtensionNews::Leaves { id, tab, yes: reply.yes }));
                self.on_question(tab, Question { id: answer, address, ask: Ask::Extension(Box::new(of)) });
            }
            (_, here) => {
                if act == StoreAct::Enable && here == Some(false) {
                    self.on_extension_act(ExtensionAct::Enable, id, "");
                }
                self.tell_store(tab, name, here.is_some() || act == StoreAct::Remove);
            }
        }
    }

    /// Tell the page of a store how the extension that it shows stands, and how `what` ended.
    fn tell_store(&self, tab: TabId, what: &str, yes: bool) {
        let shown = self.tabs.get(tab).and_then(|t| install::store_page(&t.url)).filter(|_| self.may_extend());
        let here = shown.and_then(|(_, id)| self.extension(&id, |e| (id.clone(), e.enabled)));
        let (id, on) = here.unwrap_or_default();
        self.views.tell_store(tab, &json!([what, id, on, yes]));
    }

    /// What the button of a store began is over.
    fn store_waited(&mut self, yes: bool) {
        if let Some(tab) = self.extensions.store.take() {
            self.tell_store(tab, "add", yes);
        }
    }

    /// Get it and read it, on a thread of its own. The person is asked when that is done.
    fn get_extension(&mut self, from: Origin) {
        self.drop_review();
        self.extensions.asked += 1;
        let asked = self.extensions.asked;
        let (dir, language, tell) = (self.paths.extensions_dir(), self.config.language.clone(), self.send_later());
        self.with_extensions(|shared| shared.unpacked += 1);
        let work = move || {
            let engine = wry::webview_version().unwrap_or_default();
            let result = install::get(&from, &Place { dir: &dir, language: &language, engine: &engine });
            tell(ExtensionNews::Got { asked, result: result.map(Box::new) });
        };
        self.extensions.shows = match std::thread::Builder::new().name("extension".into()).spawn(work) {
            Ok(_) => Shows::Getting(asked),
            Err(_) => {
                self.with_extensions(|shared| shared.unpacked -= 1);
                Shows::Failed(Failure::Disk)
            }
        };
        self.show_extensions();
    }

    fn on_extension_got(&mut self, asked: u64, result: Result<Box<Ready>, Failure>) {
        let waits = matches!(self.extensions.shows, Shows::Getting(wanted) if wanted == asked);
        match result {
            Ok(ready) if waits => self.extensions.shows = Shows::Review(ready),
            other => {
                self.with_extensions(|shared| shared.unpacked -= 1);
                self.sweep_extensions();
                match other {
                    Err(failure) if waits => {
                        self.extensions.shows = Shows::Failed(failure);
                        self.store_waited(false);
                    }
                    _ => return,
                }
            }
        }
        self.show_extensions();
    }

    /// The person closed the question: what waited for the answer goes.
    fn drop_review(&mut self) {
        if let Shows::Review(_) = std::mem::take(&mut self.extensions.shows) {
            self.with_extensions(|shared| shared.unpacked -= 1);
            self.sweep_extensions();
        }
        self.store_waited(false);
    }

    /// The person agrees with what was on the screen: `mark` names that version.
    fn accept_extension(&mut self, id: &str, mark: &str) {
        let (saved, next) = match std::mem::take(&mut self.extensions.shows) {
            Shows::Review(ready) if ready.id == id && ready.version.mark == mark => {
                self.with_extensions(|shared| {
                    shared.unpacked -= 1;
                    shared.failed.remove(id);
                });
                let saved = self.change_extensions(|all| all.install(&ready.id, ready.source, ready.version));
                (saved, Shows::Added(id.to_string()))
            }
            Shows::Update(shown) if shown == id => {
                (self.change_extensions(|all| all.answer(id, mark, true)), Shows::List)
            }
            other => {
                self.extensions.shows = other;
                return;
            }
        };
        self.extensions.shows = if saved { next } else { Shows::Failed(Failure::Disk) };
        self.store_waited(saved);
        self.sync_extensions();
        self.plan_extension_check();
        self.show_extensions();
    }

    // ------------------------------------------------------------------
    // Newer versions
    // ------------------------------------------------------------------

    /// Only for extensions of a store, and only the window that leads asks.
    pub(super) fn plan_extension_check(&mut self) {
        let last = self.with_extensions(|shared| {
            let from_store = shared.all.list.iter().any(|e| e.enabled && e.source != Source::Own);
            from_store.then_some(shared.all.checked)
        });
        let mine = self.may_extend() && self.leads() && self.engine_switches.extensions && !self.extensions.checking;
        self.extensions.due = last.filter(|_| mine).map(|last| {
            let left = (last + CHECK_EVERY).saturating_sub(unix_now().max(0) as u64).min(CHECK_EVERY);
            Instant::now() + Duration::from_secs(left).max(CHECK_AFTER)
        });
    }

    /// Run the timers. Without extensions there are none.
    pub(super) fn tick_extensions(&mut self, now: Instant) -> Option<Instant> {
        if self.extensions.due.is_some_and(|due| now >= due) {
            self.check_extensions(false);
        }
        self.views.end_extension_views(now).into_iter().chain(self.extensions.due).min()
    }

    fn check_extensions(&mut self, by_hand: bool) {
        self.extensions.due = None;
        if self.extensions.checking {
            return;
        }
        let wanted: Vec<Extension> = self.with_extensions(|shared| {
            shared.unpacked += 1;
            shared.all.list.iter().filter(|e| e.enabled && e.source != Source::Own && e.next.is_none()).cloned().collect()
        });
        let (dir, language, tell) = (self.paths.extensions_dir(), self.config.language.clone(), self.send_later());
        let work = move || {
            let engine = wry::webview_version().unwrap_or_default();
            let place = Place { dir: &dir, language: &language, engine: &engine };
            let (mut found, mut whole) = (Vec::new(), true);
            for e in wanted {
                match install::update(e.source, &e.id, &e.now.version, |version| e.wants(version), &place) {
                    Ok(Some(ready)) => found.push((e.now.mark, ready)),
                    Ok(None) | Err(Failure::NotInStore) => {}
                    Err(failure) => {
                        tracing::warn!("no newer version of an extension: {failure:?}");
                        whole &= failure != Failure::Connection;
                    }
                }
            }
            tell(ExtensionNews::Newer { found, whole, by_hand });
        };
        self.extensions.checking = std::thread::Builder::new().name("extensions".into()).spawn(work).is_ok();
        if !self.extensions.checking {
            self.with_extensions(|shared| shared.unpacked -= 1);
        }
        self.extensions.result = None;
        self.show_extensions_again();
    }

    /// They work from the next start on, or at once when the person asked for them.
    fn on_newer_extensions(&mut self, found: Vec<(String, Ready)>, whole: bool, by_hand: bool) {
        self.extensions.checking = false;
        self.with_extensions(|shared| shared.unpacked -= 1);
        let mut came = 0;
        let now = unix_now().max(0) as u64;
        self.change_extensions(|all| {
            came = found.into_iter().filter(|(after, new)| all.offer(&new.id, after, new.version.clone())).count();
            all.checked = if whole { now } else { now.saturating_sub(CHECK_EVERY - TRY_AGAIN) };
            true
        });
        self.extensions.result = by_hand.then_some(match (whole, came) {
            (_, 1..) => "found",
            (true, 0) => "current",
            (false, 0) => "noAnswer",
        });
        self.plan_extension_check();
        self.show_extensions_again();
        if by_hand && came > 0 {
            self.sync_extensions();
        } else {
            self.sweep_extensions();
        }
    }

    // ------------------------------------------------------------------
    // What an extension asks for while it runs
    // ------------------------------------------------------------------

    /// Ask the person in the box that sites use too, in the tab `tab`. No rights: it wants to be removed.
    /// `number` is None when the browser itself asks, for the button of the extension.
    fn extension_wants(&mut self, tab: TabId, id: &str, number: Option<String>, rights: Vec<Right>) {
        let dir = self.paths.extensions_dir();
        let of = self.extension(id, |e| {
            let new = rights.iter().filter(|right| !e.has(right) && !right.is_harmless());
            let (may, mark) = (explain(new), &e.now.mark);
            let can = e.enabled && manifest::may_ask(&dir.join(mark), mark, &rights);
            let (name, icon) = (e.now.name.clone(), e.now.icon.clone());
            can.then(|| OfExtension { id: id.to_string(), name, icon, source: e.source, rights: rights.clone(), may, by_store: false })
        });
        let is_refused = self.with_extensions(|shared| shared.refusals.has(id, &rights, Instant::now()));
        let tell = self.send_later();
        let decided = {
            let id = id.to_string();
            move |yes| tell(ExtensionNews::Decided { id, number, rights, yes })
        };
        match of.flatten() {
            Some(of) if !is_refused => {
                // Nothing that says something about the person: no browser mentions it.
                if of.may.is_empty() && !of.rights.is_empty() {
                    return decided(true);
                }
                let address = format!("{}://{id}/", crate::extensions::SCHEME);
                let question = Question { id: hold(move |reply| decided(reply.yes)), address, ask: Ask::Extension(Box::new(of)) };
                self.on_question(tab, question);
            }
            _ => decided(false),
        }
    }

    pub(super) fn extension_was_refused(&self, id: &str, rights: Vec<Right>) {
        self.with_extensions(|shared| shared.refusals.add(id, rights, Instant::now()));
    }

    fn on_extension_decided(&mut self, id: &str, number: Option<String>, rights: &[Right], yes: bool) {
        tracing::info!("extension {id}: {rights:?} {}", if yes { "allowed" } else { "refused" });
        if yes && rights.is_empty() {
            return self.on_extension_act(ExtensionAct::Remove, id, "");
        }
        if yes && self.change_extensions(|all| all.grant(id, rights)) {
            let opens = number.is_none() || self.views.panel() == Some(id);
            self.extensions.restarts = Some((id.to_string(), opens));
            return self.sync_extensions();
        }
        let (Some(number), Some(mark)) = (number, self.extension(id, |e| e.now.mark.clone())) else { return };
        if let Ok((needed, view)) = self.views.lasting_site_view() {
            platform::tell_extension(view, id, &format!("self[{0}] && self[{0}].no({1})", json!(mark), json!(number)), needed);
        }
    }

    /// The engine started it again: what was open of it belongs to the one before.
    fn extension_is_back(&mut self, id: &str, opens: bool) {
        self.close_extension();
        let pages: Vec<TabId> = self.tabs.tabs().iter().filter(|t| id_of_address(&t.url) == Some(id)).map(|t| t.id).collect();
        for tab in pages {
            self.reload_view(tab);
        }
        if opens {
            self.extensions.closed = None;
            self.use_extension(id);
        }
    }

    // ------------------------------------------------------------------
    // The button of an extension
    // ------------------------------------------------------------------

    /// Open its panel, or tell it that its button was used.
    fn use_extension(&mut self, id: &str) {
        let just_closed = self.extensions.closed.take().is_some_and(|(last, at)| last == id && at.elapsed() < REOPEN_GUARD);
        if self.close_extension() || just_closed || !self.engine_switches.extensions {
            return;
        }
        let page = self.tabs.active().filter(|t| is_web(&t.url)).and_then(|t| Some((t.id, favicons::origin_of(&t.url)?)));
        // It may work only where its button is used: the person allows it each site once.
        let site = page.map(|(tab, origin)| (tab, Right::Site(format!("{origin}/*"))));
        let asks = |e: &Extension| site.clone().filter(|(_, site)| e.enabled && e.now.asks_site && !e.has(site));
        if let Some(Some((tab, site))) = self.extension(id, asks) {
            return self.extension_wants(tab, id, None, vec![site]);
        }
        // Our own pages, and a new tab, are nothing that it can see.
        let seen = |t: &Tab| (is_web(&t.url) || id_of_address(&t.url).is_some()) && !self.tab_errors.contains_key(&t.id);
        let over_a_page = self.tabs.active().is_some_and(seen);
        let Some(Some((url, first, script))) = self.extension(id, |e| {
            let now = &e.now;
            let first = now.popup.is_empty().then(|| format!("self[{}]()", json!(now.mark)));
            let page = if first.is_some() { e.address(&format!("{}.html", now.mark)) } else { e.address(&now.popup) };
            e.enabled.then(|| (page, first, page_script(&now.mark, Some(over_a_page))))
        }) else {
            return;
        };
        self.hide_overlay();
        self.extensions.size = (0.0, 0.0);
        self.extensions.first = first;
        if let Err(e) = self.views.open_panel(id, &url, script) {
            tracing::error!("the panel of an extension did not open: {e}");
        }
        self.chrome_dirty = true;
        self.website_opens();
    }

    /// The extension wants its side panel. It gets it once the person has turned that on.
    fn side_asked(&mut self, id: &str, address: String, toggle: bool) {
        let Some(Some(on)) = self.extension(id, |e| (e.enabled && e.now.side).then_some(e.side)) else { return };
        if !self.may_extend() || !self.engine_switches.extensions {
            return;
        }
        if !on {
            self.extensions.side_wanted = Some((id.to_string(), address));
            self.drop_review();
            self.extensions.shows = Shows::Side(id.to_string());
            return self.show_extensions();
        }
        if toggle && self.views.docked() == Some(id) {
            return self.close_side();
        }
        self.open_side(id, &address);
    }

    fn open_side(&mut self, id: &str, address: &str) {
        let Some(script) = self.extension(id, |e| side_script(&e.now.mark)) else { return };
        if let Err(e) = self.views.open_docked(id, address, script) {
            tracing::error!("the side panel of an extension did not open: {e}");
        }
        self.relayout();
        // The panel of its button would cover it. And the page in front gets the keyboard, so that the
        // engine names that page to the side panel.
        self.close_extension();
        if platform::is_active(&self.views.window)
            && let Some(tab) = self.tabs.active_id()
        {
            self.views.focus_tab(tab);
        }
        self.chrome_dirty = true;
        self.website_opens();
    }

    pub(super) fn close_side(&mut self) {
        if self.views.close_docked() {
            self.relayout();
            self.chrome_dirty = true;
        }
    }

    /// The head of the side panel, which the top bar draws.
    pub(super) fn extension_side(&self) -> Option<Value> {
        let id = self.views.docked()?;
        self.extension(id, |e| json!({ "name": e.now.name, "icon": e.now.icon, "width": SIDE_WIDTH }))
    }

    /// The keys of a command of an extension were pressed: `ext:<id>:<command>`.
    pub(super) fn on_extension_key(&mut self, name: &str) {
        let command = name.strip_prefix("ext:").and_then(|rest| rest.split_once(':'));
        let Some((id, command)) = command.filter(|_| self.may_extend() && self.engine_switches.extensions) else {
            return;
        };
        if command == manifest::BUTTON {
            return self.use_extension(id);
        }
        // A page of ours tells the extension, and goes.
        let Some(Some((url, first, script))) = self.extension(id, |e| {
            let mark = &e.now.mark;
            let first = format!("self[{}]({})", json!(mark), json!(command));
            let script = page_script(mark, Some(true));
            e.enabled.then(|| (e.address(&format!("{mark}.html")), first, script))
        }) else {
            return;
        };
        self.close_extension();
        self.extensions.size = (0.0, 0.0);
        self.extensions.first = Some(first);
        if let Err(e) = self.views.open_panel(id, &url, script) {
            tracing::error!("a command did not reach its extension: {e}");
        }
    }

    /// The keys of the extensions follow their list.
    pub(super) fn tell_extension_keys(&self) {
        keys::use_extensions(self.windows.borrow().extensions.all.commands());
    }

    /// Returns whether one was open.
    pub(super) fn close_extension(&mut self) -> bool {
        let open = self.views.panel().map(str::to_string);
        self.chrome_dirty |= open.is_some();
        self.extensions.closed = open.map(|id| (id, Instant::now()));
        self.views.close_panel()
    }

    /// Its panel, as large as it said, under the toolbar.
    pub(super) fn place_extension(&mut self) {
        let (width, height) = self.extensions.size;
        if width <= 0.0 {
            return;
        }
        let (_, window) = self.views.window_size();
        let anchor = self.top_right_anchor(width);
        let height = height.min(window - anchor.y - 8.0).max(1.0);
        self.views.place_panel(LogicalRect { height, ..anchor });
    }

    /// A pinned one in the menu of the buttons without room.
    pub(super) fn extension_row(&self, id: &str) -> Option<Value> {
        self.extension(id, |e| {
            json!({ "label": e.now.name, "image": e.now.icon, "pinned": e.pinned, "action": "useExtension", "value": e.id })
        })
    }

    pub(super) fn on_extension_panel(&mut self, news: PanelNews) {
        match &news {
            // Also after it closed.
            PanelNews::Opens(address) => return self.extension_opens(None, address),
            PanelNews::SideOver => return self.close_side(),
            _ => {}
        }
        if self.views.panel().is_none() {
            return;
        }
        match news {
            PanelNews::Loaded => {
                if let Some(first) = self.extensions.first.take() {
                    self.views.eval_panel(&first);
                }
            }
            // The page that only tells of the click shows nothing.
            PanelNews::Size(width, height) if self.extensions.first.is_none() => {
                self.extensions.size = (width, height);
                self.place_extension();
            }
            // Another program has the keyboard, or a question of the engine about this extension.
            PanelNews::Over(false) if !platform::is_active(&self.views.window) => {}
            // Our question about it has.
            PanelNews::Over(false) if self.views.panel().is_some_and(|id| self.prompts.extension_waits(id)) => {}
            PanelNews::Over(by_itself) => {
                self.close_extension();
                if by_itself && let Some(tab) = self.tabs.active_id() {
                    self.views.focus_tab(tab);
                }
            }
            PanelNews::Size(..) | PanelNews::Opens(_) | PanelNews::SideOver => {}
        }
    }

    /// A page asked for a tab with the address of an extension. `opener`: the tab it is in. Only the
    /// extension itself can ask, for websites and pages of its own.
    pub(super) fn extension_opens(&mut self, opener: Option<TabId>, address: &str) {
        let asked = self.with_extensions(|shared| shared.all.asked(address).map(|(e, asked)| (e.id.clone(), asked)));
        let page = opener.and_then(|id| self.tabs.get(id)).map(|t| t.url.as_str());
        let owner = match opener {
            Some(_) => page.and_then(id_of_address),
            None => self.extensions.closed.as_ref().map(|(id, _)| id.as_str()).or(self.views.panel()).or(self.views.docked()),
        };
        let (target, front) = match asked {
            Some((_, Asked::Tab { address, front })) => (address, front),
            Some((id, Asked::Badge(badge))) => {
                let changed = self.with_extensions(|shared| {
                    let none = badge.text.is_empty();
                    let before = if none { shared.badges.remove(&id) } else { shared.badges.insert(id, badge.clone()) };
                    before != (!none).then_some(badge)
                });
                if changed {
                    self.chrome_dirty = true;
                    self.tell_windows(News::Badges);
                }
                return;
            }
            Some((id, Asked::Window { address, size })) => return self.window_asked(&id, address, size),
            Some((id, Asked::Side { address, toggle })) => return self.side_asked(&id, address, toggle),
            Some((id, Asked::Back(rights))) => {
                self.take_back(&id, |right| rights.contains(right));
                return;
            }
            Some((id, Asked::Rights { .. } | Asked::Leave { .. })) if !self.may_extend() => {
                return tracing::warn!("extension {id}: no questions in this window");
            }
            // In the tab of the extension when one of its pages asks there, else over the page in front.
            Some((id, asked)) => {
                let (number, rights) = match asked {
                    Asked::Rights { number, rights } => (number, rights),
                    Asked::Leave { number } => (number, Vec::new()),
                    Asked::Tab { .. } | Asked::Window { .. } | Asked::Back(_) | Asked::Badge(_) | Asked::Side { .. } => return,
                };
                let own = opener.filter(|_| owner == Some(&id));
                if let Some(tab) = own.or(self.tabs.active_id()) {
                    self.extension_wants(tab, &id, Some(number), rights);
                }
                return;
            }
            // A link in a page of its own.
            None if owner.and_then(|id| self.extension(id, |e| e.may_open(address))) == Some(true) => (address.to_string(), true),
            None => return tracing::warn!("a page may not open the page of an extension"),
        };
        let place = opener.map_or(Placement::AfterActive, Placement::After);
        if front {
            self.open_tab(&target, place);
        } else {
            self.open_behind(opener, &target, place);
        }
    }

    /// The extension wants a small window for a page of its own. It is like that of an installed site: one
    /// page, and a bar with the name of the extension.
    fn window_asked(&self, id: &str, url: String, size: Option<(u32, u32)>) {
        if let Some(Some(name)) = self.extension(id, |e| e.enabled.then(|| e.now.name.clone())) {
            let app = WebApp { name, url, ..WebApp::default() };
            let _ = self.proxy.send_event(UserEvent::ExtensionWindow { window: self.window_id(), app, size });
        }
    }

    /// This window is the one that an extension asked for in `beside`: as large as it said, in the middle of that.
    pub fn place_over(&self, beside: &Self, size: Option<(u32, u32)>) {
        let (own, other) = (&self.views.window, &beside.views.window);
        let Some((width, height)) = size else { return self.show_beside(beside) };
        own.set_min_inner_size(None::<LogicalSize<f64>>);
        let scale = other.scale_factor();
        let mut size = LogicalSize::new(width, height).to_physical::<u32>(scale);
        if let Some(screen) = other.current_monitor().map(|monitor| monitor.size()) {
            size = PhysicalSize::new(size.width.min(screen.width), size.height.min(screen.height));
        }
        // A minimized window is nowhere.
        let corner = other.outer_position().ok().filter(|_| !other.is_minimized()).map(|at| {
            let around = other.outer_size();
            let middle = |around: u32, own: u32| (around.saturating_sub(own) / 2) as i32;
            PhysicalPosition::new(at.x + middle(around.width, size.width), at.y + middle(around.height, size.height))
        });
        self.place_window(corner, Some(size));
    }

    /// The extension starts again without these.
    fn take_back(&mut self, id: &str, is: impl Fn(&Right) -> bool) {
        self.with_extensions(|shared| shared.refusals.forget(id));
        if self.change_extensions(|all| all.take_back(id, is)) {
            self.extensions.restarts = Some((id.to_string(), false));
            self.sync_extensions();
        }
    }

    /// The scripts for a tab that shows a page of an extension. `None`: it can't be shown.
    pub(super) fn extension_page(&self, url: &str) -> Option<String> {
        let id = id_of_address(url).filter(|_| self.engine_switches.extensions)?;
        self.extension(id, |e| e.enabled.then(|| page_script(&e.now.mark, None)))?
    }

    // ------------------------------------------------------------------
    // What the person sees
    // ------------------------------------------------------------------

    pub(super) fn on_extension_act(&mut self, act: ExtensionAct, id: &str, mark: &str) {
        if !self.may_extend() {
            return;
        }
        match act {
            ExtensionAct::Use => self.use_extension(id),
            ExtensionAct::Get => {
                if let Some((source, id)) = self.extension_on_screen() {
                    self.get_extension(Origin::Store(source, id));
                }
            }
            ExtensionAct::GetFile => {
                if let Some(file) = self.views.pick_package() {
                    self.get_extension(Origin::File(file));
                }
            }
            ExtensionAct::GetFolder => {
                if let Some(folder) = self.views.pick_folder(None) {
                    self.get_extension(Origin::Folder(folder));
                }
            }
            ExtensionAct::Accept => self.accept_extension(id, mark),
            ExtensionAct::Decline => {
                if let Shows::Update(_) = self.extensions.shows {
                    self.change_extensions(|all| all.answer(id, mark, false));
                    self.sweep_extensions();
                }
                self.drop_review();
                self.hide_overlay();
            }
            ExtensionAct::Review => {
                self.drop_review();
                self.extensions.shows = Shows::Update(id.to_string());
                self.show_extensions();
            }
            ExtensionAct::Enable | ExtensionAct::Disable => {
                let on = act == ExtensionAct::Enable;
                self.with_extensions(|shared| shared.failed.remove(id));
                if self.change_extensions(|all| all.find_mut(id).map(|e| e.enabled = on).is_some()) {
                    self.sync_extensions();
                    self.plan_extension_check();
                }
            }
            ExtensionAct::Pin => {
                self.change_extensions(|all| all.find_mut(id).map(|e| e.pinned = mark == "on").is_some());
            }
            ExtensionAct::NewTab => {
                self.change_extensions(|all| all.choose_new_tab(id, mark == "on"));
            }
            ExtensionAct::Side => {
                self.change_extensions(|all| all.choose_side(id, mark == "on"));
                // Turned on where it was asked for: it opens.
                let wanted = self.extensions.side_wanted.take_if(|(of, _)| of == id && mark == "on");
                if let Some((id, address)) = wanted {
                    self.drop_review();
                    self.hide_overlay();
                    self.open_side(&id, &address);
                }
            }
            ExtensionAct::CloseSide => self.close_side(),
            ExtensionAct::Remove => {
                let removed = self.change_extensions(|all| {
                    let before = all.list.len();
                    all.remove(id);
                    all.list.len() != before
                });
                if removed {
                    self.close_extension();
                    self.sync_extensions();
                    self.plan_extension_check();
                }
            }
            ExtensionAct::TakeBack => self.take_back(id, |right| right.name() == mark),
            ExtensionAct::Options => {
                let page = self.extension(id, |e| (!e.now.options.is_empty()).then(|| e.address(&e.now.options)));
                if let Some(page) = page.flatten().filter(|page| self.extension_page(page).is_some()) {
                    self.open_tab(&page, Placement::AfterActive);
                }
            }
            ExtensionAct::Update => self.check_extensions(true),
            ExtensionAct::Measure => self.measure_extensions(),
            ExtensionAct::Restart => self.restart_again(),
        }
    }

    /// The page that shows them opened: the list at once, and what they take when it is known.
    fn measure_extensions(&mut self) {
        self.tell_extensions_page();
        if !self.engine_switches.extensions {
            return;
        }
        let tell = self.send_later();
        if let Ok((needed, view)) = self.views.lasting_site_view() {
            platform::extensions_memory(view, move |scripts, total| {
                tell(ExtensionNews::Memory(scripts, total));
                drop(needed);
            });
        }
    }

    /// Whether the engine has to be started again before it runs any.
    fn extensions_wait(&self) -> bool {
        !self.engine_switches.extensions && self.with_extensions(|shared| shared.all.need_engine())
    }

    /// The buttons in the toolbar: that of all of them, while there are any, and the pinned ones.
    /// The page of the extension that the person chose for new tabs. Never in a private window.
    pub(super) fn extension_new_tab(&self) -> Option<String> {
        if !self.may_extend() {
            return None;
        }
        self.windows.borrow().extensions.all.new_tab_page()
    }

    pub(super) fn extension_buttons(&self) -> Option<Value> {
        if !self.may_extend() {
            return None;
        }
        let on_screen = self.extension_on_screen().is_some();
        let open = self.views.panel();
        let shared = &self.windows.borrow().extensions;
        let list = &shared.all.list;
        (on_screen || !list.is_empty()).then(|| {
            let pinned = list.iter().filter(|e| e.pinned && e.enabled);
            let badge = |id: &str| shared.badges.get(id).map(|b| json!({ "text": b.text, "color": b.color }));
            json!({
                "any": !list.is_empty(),
                "canAdd": on_screen,
                "asks": list.iter().any(|e| e.asks),
                "open": open,
                "pinned": pinned
                    .map(|e| json!({ "id": e.id, "name": e.now.name, "icon": e.now.icon, "badge": badge(&e.id) }))
                    .collect::<Vec<_>>(),
            })
        })
    }

    /// What Settings shows, and the panel.
    pub(super) fn extensions_state(&self) -> Value {
        let waits = self.extensions_wait();
        let own = &self.extensions;
        let windows = self.windows.borrow();
        let shared = &windows.extensions;
        let items = shared.all.list.iter().map(|e| {
            json!({
                "id": e.id,
                "name": e.now.name,
                "version": e.now.version,
                "icon": e.now.icon,
                "source": e.source,
                "enabled": e.enabled,
                "pinned": e.pinned,
                "hasNewTab": !e.now.new_tab.is_empty(),
                "hasSide": e.now.side,
                "side": e.side,
                "newTab": e.new_tab,
                "options": !e.now.options.is_empty(),
                "bytes": e.now.bytes,
                "asks": e.asks,
                "failed": shared.failed.contains(&e.id),
                "memory": own.memory.0.get(&e.id),
                "may": explain(&e.now.rights),
                "lacks": e.now.lacks,
                "granted": e.granted.iter().map(|right| json!({ "right": right.name(), "may": explain([right]) })).collect::<Vec<_>>(),
            })
        });
        json!({
            "items": items.collect::<Vec<_>>(),
            "runs": self.engine_switches.extensions,
            "waits": waits,
            "privateWindows": private_mode::open_windows(),
            "downloads": windows.downloads(),
            "checking": own.checking,
            "result": own.result,
            "memory": own.memory.1,
        })
    }

    pub(super) fn show_extensions(&mut self) {
        if self.overlay.panel == Some(PanelKind::Extensions) {
            self.overlay.data_changed(PanelKind::Extensions);
        } else if let Some(content) = self.extensions_panel() {
            let anchor = self.top_right_anchor(PANEL_WIDTH);
            self.show_panel(PanelKind::Extensions, anchor, content);
        }
    }

    /// The panel closed.
    pub(super) fn extensions_hidden(&mut self) {
        // It opens again when the package is there.
        if !matches!(self.extensions.shows, Shows::Getting(_)) {
            self.drop_review();
        }
    }

    pub(super) fn extensions_panel(&self) -> Option<Value> {
        let mut content = self.extensions_state();
        content["panel"] = json!("extensions");
        content["canAdd"] = json!(self.extension_on_screen().is_some());
        let review = |id: &str, name: &str, new: &crate::extensions::Version, old: Option<&Extension>| {
            let rights = old.map_or_else(|| new.rights.iter().collect(), |old| old.more(new));
            json!({
                "id": id, "mark": new.mark, "name": name, "version": new.version, "icon": new.icon,
                "may": explain(rights), "isUpdate": old.is_some(), "lacks": if old.is_none() { new.lacks.as_slice() } else { &[] },
            })
        };
        match &self.extensions.shows {
            Shows::List => {}
            Shows::Getting(_) => content["getting"] = json!(true),
            Shows::Review(ready) => {
                content["review"] = review(&ready.id, &ready.version.name, &ready.version, None);
                content["review"]["source"] = json!(ready.source);
            }
            Shows::Update(id) => {
                let update = self.extension(id, |e| {
                    // The name that the person knows: a version that is not accepted can say any.
                    let next = e.next.as_ref().filter(|_| e.asks)?;
                    Some(review(id, &e.now.name, next, Some(e)))
                });
                content["review"] = update.flatten()?;
            }
            Shows::Failed(failure) => content["failure"] = json!(failure),
            Shows::Added(id) => content["added"] = json!(self.extension(id, |e| e.now.name.clone())?),
            Shows::Side(id) => {
                content["sideOffer"] = self.extension(id, |e| json!({ "id": id, "name": e.now.name }))?;
            }
        }
        Some(content)
    }
}
