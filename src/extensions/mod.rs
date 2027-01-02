//! The extensions of the person: which there are, which version of each, and what has to be done so that
//! the engine has the same ones.
//!
//! Every version has a folder of its own. A newer one waits beside the one in use, which goes only when
//! the engine has said that it took the new one. All of it is written down before the engine is asked,
//! so a failure, or the end of the browser in the middle, leaves the version that worked.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::keys::ExtensionKeys;
use crate::config::{Paths, each_known, known, load_json_or_default};
use crate::protocol;

pub mod install;
pub mod manifest;
pub mod package;

use manifest::{Details, Right, added, version_of};

pub const SCHEME: &str = "chrome-extension";
/// The engine was asked to take a version, and the answer is not known: it can have any of them.
const UNSURE: &str = "?";
/// More than this and the list is no help any more.
pub const LIMIT: usize = 50;
/// What an extension can ask for at once, and what it can have from such questions.
const MOST_RIGHTS: usize = 50;
const MOST_GRANTED: usize = 500;
/// The same question comes back sooner only from a loop. After so many times "no" it doesn't come back at
/// all until the next start.
const LOOPS_WITHIN: Duration = Duration::from_secs(5);
const MOST_TIMES: u32 = 3;
/// How small and how large a window of an extension can be, in logical pixels.
const WINDOW_SIDES: (u32, u32) = (200, 4096);

/// Our part of an extension: see the file.
fn compat(mark: &str) -> String {
    include_str!("compat.js").replace("{mark}", mark)
}

/// The scripts for a page of the extension. `panel`: the one under its button, and whether a page that the
/// extension can see is behind it.
pub fn page_script(mark: &str, panel: Option<bool>) -> String {
    let Some(over_a_page) = panel else { return compat(mark) };
    format!("window.name = \"{mark}{}\";\n{}", if over_a_page { "" } else { "-" }, compat(mark))
}

/// What its page in the side panel gets: it stays while the pages in front change.
pub fn side_script(mark: &str) -> String {
    format!("window.name = \"{mark}^\";\n{}", compat(mark))
}

/// What the pages of the two stores get. `name`: that of the function that answers them.
pub fn store_script(name: &str) -> String {
    include_str!("store.js").replace("{name}", name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Source {
    Chrome,
    Edge,
    /// A file or a folder of the person: nobody asks for newer versions.
    #[default]
    Own,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Version {
    /// Names its folder, and our files in it: 128 random bits.
    pub mark: String,
    pub version: String,
    #[serde(deserialize_with = "known")]
    pub name: String,
    pub rights: Vec<Right>,
    #[serde(deserialize_with = "known")]
    pub popup: String,
    #[serde(deserialize_with = "known")]
    pub options: String,
    #[serde(deserialize_with = "known")]
    pub icon: String,
    /// It may only work on the page where its button is used.
    #[serde(deserialize_with = "known")]
    pub asks_site: bool,
    /// Its page for new tabs, or empty.
    #[serde(deserialize_with = "known")]
    pub new_tab: String,
    /// Its commands for keys.
    #[serde(deserialize_with = "known")]
    pub commands: Vec<manifest::Command>,
    /// It has a side panel.
    #[serde(deserialize_with = "known")]
    pub side: bool,
    /// What it wants to do and the engine can't: the names are in `extensions.lacks.*`.
    #[serde(deserialize_with = "known")]
    pub lacks: Vec<String>,
    /// On the disk.
    #[serde(deserialize_with = "known")]
    pub bytes: u64,
}

impl Version {
    pub fn new(mark: String, bytes: u64, details: Details) -> Self {
        let Details { name, version, rights, popup, options, icon, asks_site, new_tab, commands, side, lacks } = details;
        Self { mark, version, name, rights, popup, options, icon, asks_site, new_tab, commands, side, lacks, bytes }
    }

    fn is_whole(&self) -> bool {
        is_mark(&self.mark)
    }
}

/// It names a folder.
fn is_mark(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Extension {
    pub id: String,
    #[serde(deserialize_with = "known")]
    pub source: Source,
    #[serde(deserialize_with = "known")]
    pub enabled: bool,
    /// Its picture is in the toolbar.
    #[serde(deserialize_with = "known")]
    pub pinned: bool,
    /// The person chose its page for new tabs. One at most.
    #[serde(deserialize_with = "known")]
    pub new_tab: bool,
    /// The person turned its side panel on: while it is open it uses memory like a website.
    #[serde(deserialize_with = "known")]
    pub side: bool,
    /// The version in use.
    pub now: Version,
    /// A newer one.
    pub next: Option<Version>,
    /// `next` may do more: it waits for the person.
    pub asks: bool,
    /// The engine was told to take `next`. Nobody knows yet how that ended.
    pub tried: bool,
    /// The mark of the version that the engine said it has, or [`UNSURE`]. Empty: it never heard of any.
    pub placed: String,
    /// A version that the engine or the person did not take.
    #[serde(deserialize_with = "known")]
    pub refused: String,
    /// What it asked for while it ran, and the person allowed. Each version that may have it gets it.
    #[serde(deserialize_with = "known")]
    pub granted: Vec<Right>,
}

/// The number on the button of an extension. The engine keeps it and draws none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Badge {
    /// Four letters at most, as Chrome shows them. Empty: none.
    pub text: String,
    /// The colour behind it, or nothing for that of the browser.
    pub color: Option<[u8; 3]>,
}

impl Badge {
    fn of(told: &serde_json::Value) -> Option<Self> {
        let text = told["t"].as_str()?.chars().filter(|c| !c.is_control()).take(4).collect();
        let part = |at: usize| told["c"][at].as_u64().and_then(|n| u8::try_from(n).ok());
        // A colour that was never set has no opacity.
        let color = (|| Some(([part(0)?, part(1)?, part(2)?], part(3)?)))().filter(|(_, opacity)| *opacity > 0);
        Some(Self { text, color: color.map(|(color, _)| color) })
    }
}

/// What an extension asks of the browser itself, through `compat.js`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// A new tab with this address, in front or not.
    Tab { address: String, front: bool },
    /// A small window with this page of its own, and the size that it named (logical pixels).
    Window { address: String, size: Option<(u32, u32)> },
    /// More rights. `number`: what it calls this question.
    Rights { number: String, rights: Vec<Right> },
    /// It gives these back.
    Back(Vec<Right>),
    /// To be removed.
    Leave { number: String },
    /// The number of its button is another one.
    Badge(Badge),
    /// Its side panel with this page of its own. `toggle`: the button was used, which also closes it.
    Side { address: String, toggle: bool },
}

/// What the person refused since the start: an extension can ask again without end.
#[derive(Debug, Default)]
pub struct Refusals(Vec<(String, Vec<Right>, u32, Instant)>);

impl Refusals {
    /// Whether the answer is "no" without a question.
    pub fn has(&self, id: &str, rights: &[Right], now: Instant) -> bool {
        self.0.iter().any(|(of, what, times, last)| {
            of == id && what == rights && (*times >= MOST_TIMES || now.saturating_duration_since(*last) < LOOPS_WITHIN)
        })
    }

    pub fn add(&mut self, id: &str, rights: Vec<Right>, now: Instant) {
        match self.0.iter_mut().find(|(of, what, ..)| of == id && *what == rights) {
            Some((_, _, times, last)) => (*times, *last) = (*times + 1, now),
            None => {
                if self.0.len() >= MOST_RIGHTS {
                    self.0.remove(0);
                }
                self.0.push((id.to_string(), rights, 1, now));
            }
        }
    }

    /// The person decided about this extension in another place.
    pub fn forget(&mut self, id: &str) {
        self.0.retain(|(of, ..)| of != id);
    }
}

/// What `extensions.json` has, in the order they were installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Extensions {
    #[serde(deserialize_with = "each_known")]
    pub list: Vec<Extension>,
    /// Removed ones that the engine still has.
    #[serde(deserialize_with = "each_known")]
    pub removed: Vec<String>,
    /// When the stores were asked for newer versions, in seconds since 1970.
    #[serde(deserialize_with = "known")]
    pub checked: u64,
}

/// What the engine has to do next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Add { id: String, mark: String },
    Enable { id: String, on: bool },
    Remove { id: String },
}

impl Step {
    pub fn id(&self) -> &str {
        match self {
            Self::Add { id, .. } | Self::Enable { id, .. } | Self::Remove { id } => id,
        }
    }
}

impl Extensions {
    pub fn load(paths: &Paths) -> Self {
        let mut all: Self = load_json_or_default(&paths.extensions_file());
        all.repair();
        all
    }

    fn repair(&mut self) {
        let mut seen = HashSet::new();
        self.list.retain(|e| package::is_id(&e.id) && e.now.is_whole() && seen.insert(e.id.clone()));
        self.removed.retain(|id| package::is_id(id) && !seen.contains(id));
        for extension in &mut self.list {
            if extension.next.as_ref().is_some_and(|next| !next.is_whole()) {
                extension.next = None;
            }
            // The browser ended while the engine took it, and maybe because of it.
            if extension.tried {
                extension.drop_next();
            }
        }
    }

    pub fn find(&self, id: &str) -> Option<&Extension> {
        self.list.iter().find(|e| e.id == id)
    }

    pub fn find_mut(&mut self, id: &str) -> Option<&mut Extension> {
        self.list.iter_mut().find(|e| e.id == id)
    }

    /// The person chooses whose page new tabs open: this one's, or again the page of the browser.
    pub fn choose_new_tab(&mut self, id: &str, on: bool) -> bool {
        if self.find(id).is_none_or(|e| on && e.now.new_tab.is_empty()) {
            return false;
        }
        for e in &mut self.list {
            e.new_tab = if e.id == id { on } else { e.new_tab && !on };
        }
        true
    }

    /// The person turns its side panel on or off.
    pub fn choose_side(&mut self, id: &str, on: bool) -> bool {
        match self.find_mut(id) {
            Some(e) if !on || e.now.side => {
                e.side = on;
                true
            }
            _ => false,
        }
    }

    /// The commands of those that are on, for the keys.
    pub fn commands(&self) -> Vec<ExtensionKeys> {
        let on = self.list.iter().filter(|e| e.enabled);
        on.flat_map(|e| {
            e.now.commands.iter().map(|command| ExtensionKeys {
                name: format!("ext:{}:{}", e.id, command.name),
                label: command.description.clone(),
                extension: e.now.name.clone(),
                suggested: command.keys.clone(),
            })
        })
        .collect()
    }

    /// The page for new tabs that the person chose, while its extension is on.
    pub fn new_tab_page(&self) -> Option<String> {
        let chosen = self.list.iter().find(|e| e.new_tab && e.enabled && !e.now.new_tab.is_empty())?;
        Some(chosen.address(&chosen.now.new_tab))
    }

    /// Whether the engine has to run them at the next start. It costs memory, so not for nothing.
    pub fn need_engine(&self) -> bool {
        !self.removed.is_empty() || self.list.iter().any(|e| e.enabled)
    }

    /// The person said yes to `version`. One that is there already keeps running until the engine has
    /// taken this one.
    pub fn install(&mut self, id: &str, source: Source, version: Version) -> bool {
        if !package::is_id(id) || !version.is_whole() || self.find(id).is_none() && self.list.len() >= LIMIT {
            return false;
        }
        self.removed.retain(|removed| removed != id);
        let Some(there) = self.find_mut(id) else {
            let id = id.to_string();
            self.list.push(Extension { id, source, enabled: true, now: version, ..Default::default() });
            return true;
        };
        there.source = source;
        there.enabled = true;
        there.asks = false;
        there.refused.clear();
        if there.placed.is_empty() {
            (there.now, there.next) = (version, None);
        } else {
            (there.next, there.tried) = (Some(version), false);
        }
        true
    }

    /// With everything that waited for it.
    pub fn remove(&mut self, id: &str) {
        let Some(at) = self.list.iter().position(|e| e.id == id) else { return };
        let gone = self.list.remove(at);
        // The engine was never told of it.
        if !gone.placed.is_empty() {
            self.removed.push(gone.id);
        }
    }

    /// A newer version came for the one with the mark `after`. It counts only while that one is in use:
    /// the person can have removed it meanwhile, or installed another. Returns whether it was taken.
    pub fn offer(&mut self, id: &str, after: &str, version: Version) -> bool {
        let Some(there) = self.find_mut(id).filter(|e| e.now.mark == after && e.next.is_none()) else { return false };
        if !version.is_whole() || !there.wants(&version.version) {
            return false;
        }
        there.asks = !there.more(&version).is_empty();
        there.next = Some(version);
        true
    }

    /// The person saw what the version `mark` may do, and agrees or not.
    pub fn answer(&mut self, id: &str, mark: &str, yes: bool) -> bool {
        let Some(there) = self.find_mut(id) else { return false };
        if !there.asks || there.next.as_ref().is_none_or(|next| next.mark != mark) {
            return false;
        }
        there.asks = false;
        if !yes {
            there.drop_next();
        }
        true
    }

    /// What the engine has to do so that it has what the list says. `there`: its extensions, and whether
    /// each runs. `failed`: what it could not do for these is not asked again until the next start.
    /// The list has to be on the disk before the engine hears of a [`Step::Add`].
    pub fn next_step(&mut self, there: &HashMap<String, bool>, failed: &HashSet<String>) -> Option<Step> {
        self.removed.retain(|id| there.contains_key(id));
        if let Some(id) = self.removed.iter().find(|id| !failed.contains(*id)) {
            return Some(Step::Remove { id: id.clone() });
        }
        self.list.iter_mut().filter(|e| !failed.contains(&e.id)).find_map(|e| {
            let id = e.id.clone();
            let runs = there.get(&id).copied();
            if !e.enabled {
                return (runs == Some(true)).then_some(Step::Enable { id, on: false });
            }
            // Before the one in use, which may be one that never worked.
            if let Some(next) = e.next.as_ref().filter(|_| !e.asks) {
                (e.tried, e.placed) = (true, UNSURE.into());
                return Some(Step::Add { id, mark: next.mark.clone() });
            }
            if e.placed != e.now.mark || runs.is_none() {
                e.placed = UNSURE.into();
                return Some(Step::Add { id, mark: e.now.mark.clone() });
            }
            (runs == Some(false)).then_some(Step::Enable { id, on: true })
        })
    }

    /// How the engine did it. Returns false when it has to do nothing more for this extension now.
    pub fn done(&mut self, step: &Step, ok: bool) -> bool {
        let Step::Add { id, mark } = step else { return ok };
        let Some(there) = self.find_mut(id) else { return true };
        if there.now.mark == *mark {
            if ok {
                there.placed.clone_from(mark);
            }
            return ok;
        }
        if there.next.as_ref().is_none_or(|next| next.mark != *mark) {
            return true; // the person removed it, or chose another one meanwhile
        }
        if ok {
            there.now = there.next.take().unwrap_or_default();
            there.placed.clone_from(mark);
            there.tried = false;
        } else {
            // The one before it goes to the engine again.
            there.drop_next();
        }
        true
    }

    /// The folders that the list still needs.
    pub fn marks(&self) -> HashSet<&str> {
        self.list.iter().flat_map(|e| [Some(&e.now), e.next.as_ref()]).flatten().map(|v| v.mark.as_str()).collect()
    }

    /// The person allowed what the extension asked for. The engine gets the same version again, with that.
    pub fn grant(&mut self, id: &str, rights: &[Right]) -> bool {
        let Some(there) = self.find_mut(id) else { return false };
        let new: Vec<Right> = rights.iter().filter(|right| !there.granted.contains(right)).cloned().collect();
        if new.is_empty() || there.granted.len() + new.len() > MOST_GRANTED {
            return false;
        }
        there.granted.extend(new);
        there.placed = UNSURE.into();
        true
    }

    /// The person or the extension takes back what `is` names.
    pub fn take_back(&mut self, id: &str, is: impl Fn(&Right) -> bool) -> bool {
        let Some(there) = self.find_mut(id).filter(|e| e.granted.iter().any(&is)) else { return false };
        there.granted.retain(|right| !is(right));
        there.placed = UNSURE.into();
        true
    }

    /// The engine has to read these again: our part of them is of another version of the browser.
    pub fn read_again(&mut self, is_old: impl Fn(&Version) -> bool) {
        for there in self.list.iter_mut().filter(|e| !e.placed.is_empty() && is_old(&e.now)) {
            there.placed = UNSURE.into();
        }
    }

    /// The extension that asks for something with this address (see `compat.js`), and for what. It opens only
    /// websites and its own pages: never a page of ours, a file or a page of another extension.
    pub fn asked(&self, address: &str) -> Option<(&Extension, Asked)> {
        let url = Url::parse(address).ok().filter(|url| url.scheme() == SCHEME)?;
        let extension = self.find(url.host_str()?)?;
        let mark = url.path().strip_prefix('/')?.strip_suffix(".html")?;
        if mark != extension.now.mark && extension.next.as_ref().is_none_or(|next| !extension.tried || next.mark != mark) {
            return None;
        }
        let asked = percent_encoding::percent_decode_str(url.fragment()?).decode_utf8().ok()?;
        let what = asked.chars().next()?;
        let rest = asked.get(what.len_utf8()..)?;
        let request = || serde_json::from_str::<serde_json::Value>(rest).ok();
        let number = |request: &serde_json::Value| {
            let number = request["n"].as_str().filter(|n| n.len() <= 20 && n.bytes().all(|b| b.is_ascii_alphanumeric()));
            number.map(str::to_string)
        };
        let rights = |request: &serde_json::Value| {
            Some(manifest::asked_for(request)).filter(|rights| (1..=MOST_RIGHTS).contains(&rights.len()))
        };
        let asked = match what {
            '+' | '-' if extension.may_open(rest) => Asked::Tab { address: rest.to_string(), front: what == '+' },
            '=' => {
                let request = request()?;
                let address = request["u"].as_str().filter(|address| id_of_address(address) == Some(extension.id.as_str()))?;
                let side = |name: &str| Some((request[name].as_f64()? as u32).clamp(WINDOW_SIDES.0, WINDOW_SIDES.1));
                Asked::Window { address: address.to_string(), size: side("w").zip(side("h")) }
            }
            '?' => request().and_then(|r| Some(Asked::Rights { number: number(&r)?, rights: rights(&r)? }))?,
            '!' => Asked::Back(request().as_ref().and_then(rights)?),
            '*' => Asked::Badge(request().as_ref().and_then(Badge::of)?),
            '^' => {
                let (how, address) = rest.split_at_checked(1)?;
                let own = id_of_address(address) == Some(extension.id.as_str());
                (own && matches!(how, "+" | "~")).then(|| Asked::Side { address: address.to_string(), toggle: how == "~" })?
            }
            'x' => Asked::Leave { number: request().as_ref().and_then(number)? },
            _ => return None,
        };
        Some((extension, asked))
    }
}

impl Extension {
    /// Only websites and pages of its own.
    pub fn may_open(&self, address: &str) -> bool {
        Url::parse(address).is_ok_and(|url| match url.scheme() {
            "http" | "https" => !protocol::is_internal(address),
            SCHEME => url.host_str() == Some(&self.id),
            _ => false,
        })
    }

    /// Whether it may do this already.
    pub fn has(&self, right: &Right) -> bool {
        self.now.rights.iter().chain(&self.granted).any(|there| there == right || there.covers(right))
    }

    /// What `version` may do and this one, with all that the person allowed, may not.
    pub fn more<'a>(&self, version: &'a Version) -> Vec<&'a Right> {
        let has: Vec<Right> = self.now.rights.iter().chain(&self.granted).cloned().collect();
        added(&has, &version.rights)
    }

    /// The address of one of its files.
    pub fn address(&self, file: &str) -> String {
        let root = format!("{SCHEME}://{}/", self.id);
        Url::parse(&root).and_then(|url| url.join(file)).map_or(root, String::from)
    }

    /// Whether a version of the store is newer than what is here, and was not refused.
    pub fn wants(&self, version: &str) -> bool {
        let new = version_of(version);
        new.is_some() && new > version_of(&self.now.version) && new != version_of(&self.refused)
    }

    fn drop_next(&mut self) {
        if let Some(next) = self.next.take() {
            self.refused = next.version;
        }
        (self.asks, self.tried) = (false, false);
    }
}

/// Which extension an address belongs to.
pub fn id_of_address(address: &str) -> Option<&str> {
    let id = address.strip_prefix(SCHEME)?.strip_prefix("://")?.get(..32)?;
    package::is_id(id).then_some(id)
}

/// The folders of versions that nobody needs any more.
pub fn leftover(dir: &Path, needed: &HashSet<&str>) -> Vec<PathBuf> {
    let folders = dir.read_dir().into_iter().flatten().flatten();
    let is_old = |name: &std::ffi::OsStr| name.to_str().is_some_and(|name| is_mark(name) && !needed.contains(name));
    folders.filter(|entry| is_old(&entry.file_name())).map(|entry| entry.path()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn version(number: u32, sites: &[&str]) -> Version {
        Version {
            mark: format!("{number:032x}"),
            version: format!("{number}.0"),
            rights: sites.iter().map(|site| Right::Site(site.to_string())).collect(),
            ..Default::default()
        }
    }

    /// An engine that takes everything but the versions in `refuses`, and what it has: the version and
    /// whether it runs.
    #[derive(Default, Clone)]
    struct Engine {
        has: HashMap<String, (String, bool)>,
        refuses: HashSet<String>,
    }

    impl Engine {
        fn there(&self) -> HashMap<String, bool> {
            self.has.iter().map(|(id, (_, on))| (id.clone(), *on)).collect()
        }

        fn does(&mut self, step: &Step) -> bool {
            match step {
                Step::Add { mark, .. } if self.refuses.contains(mark) => return false,
                Step::Add { id, mark } => {
                    let on = self.has.get(id).is_none_or(|(_, on)| *on);
                    self.has.insert(id.clone(), (mark.clone(), on));
                }
                Step::Enable { id, on } => match self.has.get_mut(id) {
                    Some(there) => there.1 = *on,
                    None => return false,
                },
                Step::Remove { id } => drop(self.has.remove(id)),
            }
            true
        }
    }

    /// All steps, or the first `stop` of them: the browser ends then, `told` before the engine did the
    /// last one or after it. What is on the disk comes back, as at the next start.
    fn run(all: &mut Extensions, engine: &mut Engine, stop: usize, told: bool) -> usize {
        let mut failed = HashSet::new();
        for steps in 0.. {
            assert!(steps < 20, "it never ends: {all:?}");
            let Some(step) = all.next_step(&engine.there(), &failed) else { return steps };
            let disk = serde_json::to_string(all).unwrap();
            if steps == stop {
                if !told {
                    engine.does(&step);
                }
                *all = serde_json::from_str(&disk).unwrap();
                all.repair();
                return steps;
            }
            if !all.done(&step, engine.does(&step)) {
                failed.insert(step.id().to_string());
            }
        }
        0
    }

    fn runs(engine: &Engine, id: &str) -> Option<String> {
        engine.has.get(id).filter(|(_, on)| *on).map(|(mark, _)| mark.clone())
    }

    fn installed() -> (Extensions, Engine) {
        let (mut all, mut engine) = (Extensions::default(), Engine::default());
        assert!(all.install(A, Source::Chrome, version(1, &["https://a.test/*"])));
        assert_eq!(run(&mut all, &mut engine, 99, true), 1);
        assert_eq!(runs(&engine, A), Some(version(1, &[]).mark));
        (all, engine)
    }

    #[test]
    fn only_the_person_chooses_the_page_of_new_tabs() {
        let (mut all, _) = installed();
        let with_page = |number| Version { new_tab: "new.html".into(), ..version(number, &[]) };
        assert!(all.install(B, Source::Edge, with_page(2)));
        assert_eq!(all.new_tab_page(), None, "not by itself");
        assert!(!all.choose_new_tab(A, true), "it has no such page");
        assert!(all.choose_new_tab(B, true));
        assert_eq!(all.new_tab_page().as_deref(), Some(&*format!("chrome-extension://{B}/new.html")));
        all.find_mut(B).unwrap().enabled = false;
        assert_eq!(all.new_tab_page(), None, "an extension that is off");
        all.find_mut(B).unwrap().enabled = true;
        assert!(all.choose_new_tab(B, false));
        assert_eq!(all.new_tab_page(), None, "and back again");
        assert!(all.choose_new_tab(B, true));
        all.remove(B);
        assert_eq!(all.new_tab_page(), None, "gone with it");
    }

    #[test]
    fn the_side_panel_is_off_until_the_person_turns_it_on() {
        let (mut all, _) = installed();
        assert!(all.install(B, Source::Edge, Version { side: true, ..version(2, &[]) }));
        assert!(!all.find(B).unwrap().side);
        assert!(!all.choose_side(A, true), "it has none");
        assert!(all.choose_side(B, true) && all.find(B).unwrap().side);
        assert!(all.choose_side(B, false) && !all.find(B).unwrap().side);
    }

    /// The end of the browser at any moment of an update, and an engine that refuses it or not: one of the
    /// two versions runs after it, and its files are still needed.
    #[test]
    fn an_update_that_ends_in_the_middle_leaves_a_version_that_works() {
        for refused in [false, true] {
            for stop in 0..4 {
                for told in [false, true] {
                    let (mut all, mut engine) = installed();
                    let (old, new) = (version(1, &[]).mark, version(2, &[]).mark);
                    if refused {
                        engine.refuses.insert(new.clone());
                    }
                    assert!(all.offer(A, &old, version(2, &["https://a.test/*"])));
                    run(&mut all, &mut engine, stop, told);
                    let case = format!("refused {refused}, stopped at {stop}, told {told}");
                    // Before the browser goes on, whatever the engine has now is on the disk.
                    let there = engine.has[A].0.clone();
                    assert!(all.marks().contains(there.as_str()) || there == new, "{case}");
                    assert!(all.marks().contains(old.as_str()) || there == new, "{case}: the old one is gone too early");
                    // The next start.
                    run(&mut all, &mut engine, 99, true);
                    let now = runs(&engine, A).expect(&case);
                    assert_eq!(all.find(A).unwrap().now.mark, now, "{case}");
                    assert_eq!(all.marks(), HashSet::from([now.as_str()]), "{case}");
                    let interrupted = stop == 0;
                    assert_eq!(now, if refused || interrupted { old } else { new }, "{case}");
                    // One that did not work is not tried again and again. A newer one is.
                    if refused || interrupted {
                        assert!(!all.offer(A, &now, version(2, &[])), "{case}");
                        assert!(all.offer(A, &now, version(3, &[])), "{case}");
                    }
                }
            }
        }
    }

    #[test]
    fn an_update_that_may_do_more_waits_for_the_person() {
        let (mut all, mut engine) = installed();
        let (one, two) = (version(1, &[]).mark, version(2, &[]).mark);
        assert!(all.offer(A, &one, version(2, &["https://a.test/*", "<all_urls>"])));
        for _ in 0..3 {
            run(&mut all, &mut engine, 99, true);
            all = serde_json::from_str(&serde_json::to_string(&all).unwrap()).unwrap();
            all.repair();
        }
        assert_eq!(runs(&engine, A), Some(one.clone()));
        assert!(all.find(A).unwrap().asks && all.marks().contains(two.as_str()));
        // Yes to something else that was on the screen says nothing about this one.
        assert!(!all.answer(A, &version(3, &[]).mark, true) && !all.answer(B, &two, true));
        assert_eq!(run(&mut all, &mut engine, 99, true), 0);
        let mut refused = all.clone();
        assert!(refused.answer(A, &two, false));
        assert_eq!(run(&mut refused, &mut engine, 99, true), 0);
        assert!(!refused.offer(A, &one, version(2, &[])), "the person said no to it");
        let e = refused.find(A).unwrap();
        assert!(!e.wants(&e.refused) && !e.wants(&format!("{}.0", e.refused)), "however a store writes it");
        assert!(all.answer(A, &two, true));
        run(&mut all, &mut engine, 99, true);
        assert_eq!(runs(&engine, A), Some(two));
    }

    #[test]
    fn a_removed_one_never_comes_back_by_itself() {
        let (all, engine) = installed();
        let (one, two) = (version(1, &[]).mark, || version(2, &["<all_urls>"]));
        for waiting in [false, true] {
            for stop in 0..2 {
                let (mut all, mut engine) = (all.clone(), engine.clone());
                if waiting {
                    assert!(all.offer(A, &one, two()));
                }
                all.remove(A);
                // The download that was on its way comes after it, and so does the answer of the person.
                assert!(!all.offer(A, &one, two()) && !all.answer(A, &two().mark, true));
                assert!(all.marks().is_empty() && all.need_engine());
                run(&mut all, &mut engine, stop, false);
                run(&mut all, &mut engine, 99, true);
                assert_eq!(engine.there(), HashMap::new());
                assert_eq!(run(&mut all, &mut engine, 99, true), 0);
                assert!(!all.need_engine(), "{all:?}");
                // Only the person brings it back.
                assert!(all.install(A, Source::Chrome, version(1, &[])));
                run(&mut all, &mut engine, 99, true);
                assert_eq!(runs(&engine, A), Some(one.clone()));
                // A download for the one before it is nothing for this one.
                assert!(!all.offer(A, &version(9, &[]).mark, two()));
            }
        }
    }

    #[test]
    fn the_engine_runs_what_is_on() {
        let (mut all, mut engine) = installed();
        all.find_mut(A).unwrap().enabled = false;
        assert!(!all.need_engine());
        run(&mut all, &mut engine, 99, true);
        assert_eq!((runs(&engine, A), engine.has.len()), (None, 1));
        // A newer version of one that is off waits.
        assert!(all.offer(A, &version(1, &[]).mark, version(2, &[])));
        assert_eq!(run(&mut all, &mut engine, 99, true), 0);
        all.find_mut(A).unwrap().enabled = true;
        run(&mut all, &mut engine, 99, true);
        assert_eq!(runs(&engine, A), Some(version(2, &[]).mark));
        // It let it go by itself: the person did not.
        engine.has.clear();
        run(&mut all, &mut engine, 99, true);
        assert_eq!(runs(&engine, A), Some(version(2, &[]).mark));
        // Others that the engine has are not ours.
        engine.has.insert(B.into(), ("of the engine".into(), true));
        assert_eq!(run(&mut all, &mut engine, 99, true), 0);
    }

    #[test]
    fn one_that_the_engine_refuses_holds_nobody_up() {
        let (mut all, mut engine) = (Extensions::default(), Engine::default());
        engine.refuses.insert(version(1, &[]).mark);
        all.install(A, Source::Own, version(1, &[]));
        all.install(B, Source::Own, version(5, &[]));
        run(&mut all, &mut engine, 99, true);
        assert_eq!((runs(&engine, A), runs(&engine, B)), (None, Some(version(5, &[]).mark)));
        // The person installs a better one.
        all.install(A, Source::Own, version(2, &[]));
        run(&mut all, &mut engine, 99, true);
        assert_eq!(runs(&engine, A), Some(version(2, &[]).mark));
    }

    /// Removed while the engine takes it, or after an update ended in the middle: the engine may have it.
    #[test]
    fn what_the_engine_may_have_is_removed_there_too() {
        for (update, stop) in [(false, 0), (true, 0), (true, 1)] {
            for told in [false, true] {
                let (mut all, mut engine) = (Extensions::default(), Engine::default());
                if update {
                    (all, engine) = installed();
                    assert!(all.offer(A, &version(1, &[]).mark, version(2, &[])));
                } else {
                    all.install(A, Source::Own, version(1, &[]));
                }
                run(&mut all, &mut engine, stop, told);
                all.remove(A);
                run(&mut all, &mut engine, 99, true);
                assert_eq!(engine.there(), HashMap::new(), "update {update}, stopped at {stop}, told {told}");
            }
        }
    }

    #[test]
    fn a_newer_version_helps_one_that_never_worked() {
        let (mut all, mut engine) = (Extensions::default(), Engine::default());
        engine.refuses.insert(version(1, &[]).mark);
        all.install(A, Source::Chrome, version(1, &[]));
        run(&mut all, &mut engine, 99, true);
        assert!(all.offer(A, &version(1, &[]).mark, version(2, &[])));
        run(&mut all, &mut engine, 99, true);
        assert_eq!(runs(&engine, A), Some(version(2, &[]).mark));
    }

    #[test]
    fn an_extension_opens_websites_and_its_own_pages() {
        let (mut all, _) = installed();
        all.install(B, Source::Own, version(2, &[]));
        let (a, b) = (version(1, &[]).mark, version(2, &[]).mark);
        let ask = |id: &str, mark: &str, target: &str| {
            let target = percent_encoding::utf8_percent_encode(target, percent_encoding::NON_ALPHANUMERIC);
            all.asked(&format!("chrome-extension://{id}/{mark}.html#{target}")).map(|(e, asked)| match asked {
                Asked::Tab { address, front } => (e.id.clone(), address, front),
                other => panic!("{other:?}"),
            })
        };
        assert_eq!(ask(A, &a, "+https://a.test/?x=1#y"), Some((A.into(), "https://a.test/?x=1#y".into(), true)));
        assert_eq!(ask(A, &a, "-http://a.test/"), Some((A.into(), "http://a.test/".into(), false)));
        let own = format!("chrome-extension://{A}/options.html");
        assert_eq!(ask(A, &a, &format!("+{own}")), Some((A.into(), own.clone(), true)));
        // Somebody who doesn't know the name of A, B with its own name for A, and the other way round.
        assert_eq!(ask(A, &b, "+https://a.test/"), None);
        assert_eq!(ask(B, &a, "+https://a.test/"), None);
        assert_eq!(ask(B, &b, &format!("+{own}")), None);
        assert_eq!(all.asked(&own), None);
        let settings = protocol::to_load_url(&format!("{}://settings", crate::branding::PROTOCOL_SCHEME));
        for target in [
            &format!("{}://settings", crate::branding::PROTOCOL_SCHEME), &settings, "file:///C:/a", "javascript:alert(1)",
            "data:text/html,x", "about:blank", "chrome://settings", "edge://flags", "https://", "",
        ] {
            assert_eq!(ask(A, &a, &format!("+{target}")), None, "{target}");
        }
        assert_eq!(ask(A, &a, "https://a.test/"), None);
    }

    #[test]
    fn an_extension_asks_the_browser_and_nobody_else_does_for_it() {
        let (all, _) = installed();
        let mark = version(1, &[]).mark;
        let ask = |mark: &str, what: &str| {
            let what = percent_encoding::utf8_percent_encode(what, percent_encoding::NON_ALPHANUMERIC);
            all.asked(&format!("chrome-extension://{A}/{mark}.html#{what}")).map(|(_, asked)| asked)
        };
        let privacy = vec![Right::Api("privacy".into())];
        let request = r#"{"permissions":["privacy"],"origins":[],"n":"a1"}"#;
        assert_eq!(ask(&mark, &format!("?{request}")), Some(Asked::Rights { number: "a1".into(), rights: privacy.clone() }));
        assert_eq!(ask(&mark, &format!("!{request}")), Some(Asked::Back(privacy)));
        assert_eq!(ask(&mark, r#"x{"n":"b2"}"#), Some(Asked::Leave { number: "b2".into() }));
        assert_eq!(ask(&version(2, &[]).mark, &format!("?{request}")), None);
        let badge = |what: &str| match ask(&mark, what) {
            Some(Asked::Badge(badge)) => Some((badge.text, badge.color)),
            _ => None,
        };
        assert_eq!(badge(r#"*{"t":"12","c":[255,0,0,255]}"#), Some(("12".into(), Some([255, 0, 0]))));
        assert_eq!(badge(r#"*{"t":"123456\n","c":[0,0,0,0]}"#), Some(("1234".into(), None)));
        assert_eq!(badge(r#"*{"t":"","c":[]}"#), Some((String::new(), None)));
        assert_eq!(badge(r#"*{"c":[]}"#), None);
        // Its side panel shows only pages of its own.
        let side = |what: &str| ask(&mark, what);
        let page = format!("chrome-extension://{A}/side.html");
        assert_eq!(side(&format!("^+{page}")), Some(Asked::Side { address: page.clone(), toggle: false }));
        assert_eq!(side(&format!("^~{page}")), Some(Asked::Side { address: page.clone(), toggle: true }));
        for odd in [format!("^+chrome-extension://{B}/side.html"), "^+https://a.test/".into(), format!("^!{page}"), "^".into(), "^ü".into()] {
            assert_eq!(side(&odd), None, "{odd}");
        }
        // So does a small window of its own.
        let window = |address: &str, more: &str| ask(&mark, &format!(r#"={{"u":"{address}"{more}}}"#));
        let asked = |size| Some(Asked::Window { address: page.clone(), size });
        assert_eq!(window(&page, r#","w":380,"h":630"#), asked(Some((380, 630))));
        assert_eq!(window(&page, r#","w":1,"h":1e9"#), asked(Some(WINDOW_SIDES)));
        assert_eq!(window(&page, r#","w":380"#), asked(None));
        for odd in [format!("chrome-extension://{B}/side.html"), "https://a.test/".into(), "javascript:x".into(), String::new()] {
            assert_eq!(window(&odd, ""), None, "{odd}");
        }
        // The number goes into a script. Nothing asked for is no question, and neither is all at once.
        let many = json_of_rights(MOST_RIGHTS + 1);
        for odd in [r#"?{"permissions":["privacy"],"n":"\")//"}"#, r#"?{"permissions":["privacy"]}"#, r#"?{"n":"a"}"#, "?", "?x", "x{}", "x", "ü", &many] {
            assert_eq!(ask(&mark, odd), None, "{odd}");
        }
    }

    fn json_of_rights(count: usize) -> String {
        let names: Vec<String> = (0..count).map(|i| format!("p{i}")).collect();
        format!("?{}", serde_json::json!({ "permissions": names, "n": "a" }))
    }

    #[test]
    fn what_was_allowed_stays_through_versions_until_it_is_taken_back() {
        let (mut all, mut engine) = installed();
        let api = |name: &str| Right::Api(name.into());
        assert!(all.grant(A, &[api("privacy"), Right::Site("https://*/*".into())]));
        assert!(!all.grant(A, &[api("privacy")]), "twice the same is no reason to start it again");
        assert_eq!(all.next_step(&engine.there(), &HashSet::new()), Some(Step::Add { id: A.into(), mark: version(1, &[]).mark }));
        run(&mut all, &mut engine, 99, true);
        assert!(all.next_step(&engine.there(), &HashSet::new()).is_none());
        let e = all.find(A).unwrap();
        assert!(e.has(&api("privacy")) && e.has(&Right::Site("https://a.test/*".into())) && !e.has(&Right::Site("http://a.test/*".into())));

        // A version that has it from the start asks for nothing new.
        let mut newer = version(2, &[]);
        newer.rights = vec![api("privacy")];
        assert!(all.offer(A, &version(1, &[]).mark, newer));
        assert!(!all.find(A).unwrap().asks);
        run(&mut all, &mut engine, 99, true);
        let kept = serde_json::to_string(&all).unwrap();
        assert_eq!(serde_json::from_str::<Extensions>(&kept).unwrap(), all);
        assert_eq!(all.find(A).unwrap().granted.len(), 2);

        assert!(all.take_back(A, |right| right.name() == "privacy"));
        assert!(!all.take_back(A, |right| right.name() == "privacy"));
        assert_eq!(all.find(A).unwrap().granted, [Right::Site("https://*/*".into())]);
        assert_eq!(run(&mut all, &mut engine, 99, true), 1);
    }

    #[test]
    fn a_no_ends_a_loop_and_not_a_second_try() {
        let (mut refusals, start) = (Refusals::default(), Instant::now());
        let after = |seconds: u64| start + Duration::from_secs(seconds);
        let privacy = vec![Right::Api("privacy".into())];
        assert!(!refusals.has(A, &privacy, start));
        refusals.add(A, privacy.clone(), start);
        assert!(refusals.has(A, &privacy, after(1)), "a loop");
        assert!(!refusals.has(A, &privacy, after(6)) && !refusals.has(B, &privacy, after(1)) && !refusals.has(A, &[], after(1)));
        refusals.add(A, privacy.clone(), after(6));
        refusals.add(A, privacy.clone(), after(20));
        assert!(refusals.has(A, &privacy, after(100_000)), "three times are enough");
        refusals.forget(A);
        assert!(!refusals.has(A, &privacy, after(21)));
    }

    #[test]
    fn a_file_that_somebody_changed_names_no_folder_of_others() {
        let odd = format!(
            r#"{{ "list": [
                {{ "id": "{A}", "enabled": true, "now": {{ "mark": "../../x" }} }},
                {{ "id": "x", "now": {{ "mark": "{0}" }} }},
                {{ "id": "{B}", "enabled": 7, "now": {{ "mark": "{0}" }}, "next": {{ "mark": ".." }}, "future": 1 }},
                {{ "id": "{B}", "now": {{ "mark": "{0}" }} }}, 5 ], "removed": ["{B}", "x", 3] }}"#,
            version(1, &[]).mark
        );
        let mut all: Extensions = serde_json::from_str(&odd).unwrap();
        all.repair();
        assert_eq!(all.list.len(), 1);
        assert_eq!((all.list[0].id.as_str(), all.list[0].enabled, &all.list[0].next), (B, false, &None));
        assert!(all.removed.is_empty());
    }

    #[test]
    fn only_folders_that_nobody_needs_go() {
        let dir = tempfile::tempdir().unwrap();
        let (one, two) = (version(1, &[]).mark, version(2, &[]).mark);
        for name in [one.as_str(), &two, "other"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        assert_eq!(leftover(dir.path(), &HashSet::from([one.as_str()])), [dir.path().join(two)]);
        assert!(leftover(&dir.path().join("none"), &HashSet::new()).is_empty());
    }

    #[test]
    fn an_address_belongs_to_an_extension() {
        assert_eq!(id_of_address(&format!("chrome-extension://{A}/x.html")), Some(A));
        for other in ["chrome-extension://abc/", "https://a.test/", "chrome-extension://", "chrome-extension://éééééééééééééééééééé"] {
            assert_eq!(id_of_address(other), None);
        }
    }
}
