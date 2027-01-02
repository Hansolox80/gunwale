//! The public lists of the ad blocker: which there are, when they are due, how they come, and which
//! ones didn't.
//!
//! One file holds all lists of a tier, each between two marks and with the tag of its server, so that
//! a list without changes is not sent again. One that doesn't come leaves its last copy in use, and
//! is asked for again after some minutes ([`pause_after`]) and not a week later. Which ones didn't come
//! stays in the settings ([`AdBlockConfig::lists_missing`]), for Settings and the shield to say.
//!
//! Only what this browser can apply is kept: see [`usable_rules`].

use std::collections::HashMap;
use std::fmt::Display;
use std::io::{Error, Read};
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::adblock::{self, AdBlockConfig, AdBlockTier};
use crate::{branding, outside};

/// How often all lists of a tier are asked for, in seconds.
const EVERY: i64 = 7 * 24 * 3600;
const FIRST_PAUSE: Duration = Duration::from_secs(5 * 60);
const LAST_PAUSE: Duration = Duration::from_secs(24 * 3600);
/// The largest list has a quarter of this.
const MAX_LIST_BYTES: u64 = 8 * 1024 * 1024;
/// All lists of a tier together.
pub(crate) const MAX_FILE_BYTES: u64 = 24 * 1024 * 1024;
/// With fewer rules it is a message, and not a list.
const MIN_RULES: usize = 100;

/// Around each list in the file of a tier. The names are of the first versions, which wrote them too.
pub(crate) const START: &str = "! === GUNWALE_SOURCE_START: ";
pub(crate) const END: &str = "! === GUNWALE_SOURCE_END: ";
const TAG: &str = "! === GUNWALE_SOURCE_TAG: ";
pub(crate) const CLOSE: &str = " ===";

/// A public list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub license: &'static str,
    /// The smallest tier that has it.
    pub tier: AdBlockTier,
}

pub const SOURCES: &[Source] = &[
    Source {
        id: "peter-lowe",
        name: "Peter Lowe's Ad and Tracking Server List",
        url: "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=adblockplus&showintro=0&mimetype=plaintext",
        license: "Permissive (pgl.yoyo.org)",
        tier: AdBlockTier::Compact,
    },
    Source {
        id: "easylist",
        name: "EasyList",
        url: "https://easylist.to/easylist/easylist.txt",
        license: "GPL-3.0 / CC BY-SA 3.0",
        tier: AdBlockTier::Balanced,
    },
    Source {
        id: "easyprivacy",
        name: "EasyPrivacy",
        url: "https://easylist.to/easylist/easyprivacy.txt",
        license: "GPL-3.0 / CC BY-SA 3.0",
        tier: AdBlockTier::Balanced,
    },
    Source {
        id: "ublock-filters",
        name: "uBlock Origin Filters",
        // The whole list. `uAssets/filters/filters.txt` is the first of its 11 parts, and names the others.
        url: "https://ublockorigin.github.io/uAssetsCDN/filters/filters.min.txt",
        license: "GPL-3.0",
        tier: AdBlockTier::Balanced,
    },
    Source {
        id: "easylist-cookie",
        name: "EasyList Cookie",
        url: "https://secure.fanboy.co.nz/fanboy-cookiemonster.txt",
        license: "GPL-3.0 / CC BY-SA 3.0",
        tier: AdBlockTier::Full,
    },
    Source {
        id: "fanboy-annoyances",
        name: "Fanboy's Annoyances",
        url: "https://secure.fanboy.co.nz/fanboy-annoyance.txt",
        license: "GPL-3.0 / CC BY-SA 3.0",
        tier: AdBlockTier::Full,
    },
];

/// The lists of `tier`.
pub fn sources(tier: AdBlockTier) -> impl Iterator<Item = &'static Source> {
    SOURCES.iter().filter(move |source| source.tier <= tier)
}

/// Why a list didn't come.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    /// Nobody answered, or the connection ended before the list did.
    Connection,
    /// The server answered with an error.
    Server,
    /// What came is not a list.
    Content,
    /// It came, and the file could not be written.
    Disk,
}

/// A list that the last try didn't bring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingList {
    pub id: String,
    pub reason: Reason,
    /// The copy from before is in use.
    pub kept: bool,
}

/// How long until the lists are asked for without the person. `there`: the file of the tier exists.
pub fn due_in(blocker: &AdBlockConfig, there: bool, now: i64) -> Option<Duration> {
    if !blocker.enabled || !blocker.auto_update_lists {
        return None;
    }
    let left = if there && blocker.lists_missing.is_empty() { until_all(blocker, now) } else { 0 };
    Some(Duration::from_secs(left.unsigned_abs()))
}

/// The seconds until all lists are due again. A clock that went back counts as due.
fn until_all(blocker: &AdBlockConfig, now: i64) -> i64 {
    let age = now.saturating_sub(blocker.lists_checked);
    if (0..EVERY).contains(&age) { EVERY - age } else { 0 }
}

/// How long to wait after this many tries in a row that didn't bring everything.
pub fn pause_after(failures: u32) -> Duration {
    (FIRST_PAUSE * 2u32.pow(failures.saturating_sub(1).min(10))).min(LAST_PAUSE)
}

/// Which lists to ask for: `None` stands for all of them.
pub fn wanted(blocker: &AdBlockConfig, by_hand: bool, now: i64) -> Option<Vec<String>> {
    (!by_hand && until_all(blocker, now) > 0).then(|| blocker.lists_missing.iter().map(|list| list.id.clone()).collect())
}

/// What a check gave.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    /// All lists were asked for, and somebody answered.
    pub all: bool,
    /// Names the content of the file, when it changed.
    pub version: Option<String>,
    pub missing: Vec<MissingList>,
}

impl Checked {
    /// In one word, for Settings.
    pub fn result(&self) -> &'static str {
        match (self.missing.is_empty(), self.version.is_some()) {
            (true, true) => "updated",
            (true, false) => "upToDate",
            (false, _) if self.all || self.version.is_some() => "updatedPartly",
            (false, _) => "updateError",
        }
    }
}

/// Ask for the lists in `only`, those that the file doesn't have, or all of them. It takes as long as
/// the servers do: not for the thread of the windows.
pub fn check(tier: AdBlockTier, only: Option<&[String]>, file: &Path) -> Checked {
    let lists: Vec<(&str, String)> = sources(tier).map(|source| (source.id, address(source))).collect();
    check_lists(&lists, only, file)
}

/// `MB_LIST_SERVER=http://127.0.0.1:…` replaces the servers in debug builds, to see them fail.
fn address(source: &Source) -> String {
    let server = if cfg!(debug_assertions) { std::env::var("MB_LIST_SERVER").ok() } else { None };
    server.map_or_else(|| source.url.to_string(), |server| format!("{server}/{}", source.id))
}

fn check_lists(sources: &[(&str, String)], only: Option<&[String]>, file: &Path) -> Checked {
    let agent = agent();
    let mut copies = read_copies(file);
    let mut checked = Checked::default();
    let mut answered = false;
    let mut new = Vec::new();
    for (id, url) in sources {
        let copy = copies.remove(*id);
        let kept = copy.is_some();
        let missing = |reason| MissingList { id: id.to_string(), reason, kept };
        if kept && only.is_some_and(|only| !only.iter().any(|one| one == id)) {
            continue;
        }
        match fetch(&agent, url, copy.as_ref()) {
            Ok(list) => {
                answered = true;
                new.extend(list.map(|list| (*id, list, missing(Reason::Disk))));
            }
            Err((reason, said)) => {
                tracing::warn!("the filter list {id} didn't come: {said}");
                checked.missing.push(missing(reason));
            }
        }
    }
    checked.all = only.is_none() && answered;
    if !new.is_empty() {
        let (lists, mut lost): (Vec<_>, Vec<_>) = new.into_iter().map(|(id, list, lost)| ((id, list), lost)).unzip();
        match save(sources, lists, file) {
            Ok(text) => checked.version = Some(adblock::fingerprint(&text)),
            Err(e) => {
                tracing::warn!("the filter lists could not be saved: {e}");
                checked.missing.append(&mut lost);
            }
        }
    }
    checked
}

/// Put new lists in the file. The others stay as they are in it by now: two windows can ask at the
/// same time, and what one of them wrote is not undone by the other.
fn save(sources: &[(&str, String)], new: Vec<(&str, List)>, file: &Path) -> std::io::Result<String> {
    static WRITES: Mutex<()> = Mutex::new(());
    let _alone = WRITES.lock().unwrap_or_else(PoisonError::into_inner);
    let mut lists = read_copies(file);
    lists.extend(new.into_iter().map(|(id, list)| (id.to_string(), list)));
    let lists: Vec<_> = sources.iter().filter_map(|(id, _)| Some((*id, lists.remove(*id)?))).collect();
    let text = write_lists(&lists);
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(Error::other("too big"));
    }
    adblock::write_bytes_atomic(file, text.as_bytes()).map(|()| text)
}

/// A list as it is in the file.
#[derive(Debug, Default, PartialEq, Eq)]
struct List {
    /// The `ETag` of the server, or the date of the list where it gives none.
    tag: String,
    rules: String,
}

fn write_lists(lists: &[(&str, List)]) -> String {
    let mut text = String::with_capacity(lists.iter().map(|(_, list)| list.rules.len() + 256).sum());
    for (id, List { tag, rules }) in lists {
        text.push_str(&format!("{START}{id}{CLOSE}\n{TAG}{tag}{CLOSE}\n{rules}{END}{id}{CLOSE}\n"));
    }
    text
}

fn read_copies(file: &Path) -> HashMap<String, List> {
    let mut lists = HashMap::new();
    if std::fs::metadata(file).is_ok_and(|m| m.len() > MAX_FILE_BYTES) {
        return lists;
    }
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let named = |line: &str, mark| Some(line.strip_prefix(mark)?.trim_end().strip_suffix(CLOSE)?.trim().to_string());
    let mut open: Option<(String, List)> = None;
    for line in text.split_inclusive('\n') {
        if let Some(id) = named(line, START) {
            open = Some((id, List::default()));
        } else if let Some(id) = named(line, END) {
            lists.extend(open.take().filter(|(opened, list)| *opened == id && !list.rules.is_empty()));
        } else if let Some((_, list)) = &mut open {
            match named(line, TAG) {
                Some(tag) => list.tag = tag,
                None => list.rules.push_str(line),
            }
        }
    }
    lists
}

fn agent() -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .https_only(!cfg!(any(test, debug_assertions)))
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_recv_response(Some(Duration::from_secs(20)))
        // A slow connection gets its time, a silent one doesn't. One limit for the whole list was too
        // short for the first.
        .timeout_per_read(Some(Duration::from_secs(20)))
        .timeout_global(Some(Duration::from_secs(5 * 60)))
        .max_redirects(3)
        .http_status_as_error(false)
        .user_agent(format!("{}-AdBlock/1.0", branding::APP_NAME))
        .build();
    outside::agent(config)
}

/// The list at `url`, or nothing when `copy` is still the same.
fn fetch(agent: &ureq::Agent, url: &str, copy: Option<&List>) -> Result<Option<List>, (Reason, String)> {
    fn failed(reason: Reason) -> impl Fn(&dyn Display) -> (Reason, String) {
        move |said| (reason, said.to_string())
    }
    let mut request = agent.get(url);
    if let Some(tag) = copy.map(|copy| &copy.tag).filter(|tag| !tag.is_empty()) {
        request = request.header(if tag.ends_with('"') { "If-None-Match" } else { "If-Modified-Since" }, tag);
    }
    let mut answer = request.call().map_err(|e| failed(Reason::Connection)(&e))?;
    match answer.status().as_u16() {
        304 if copy.is_some() => return Ok(None),
        200 => {}
        status => return Err(failed(Reason::Server)(&format!("HTTP {status}"))),
    }
    let header = |name| answer.headers().get(name)?.to_str().ok().map(str::trim).filter(|value| value.len() <= 256);
    let tag = header("etag").or_else(|| header("last-modified")).unwrap_or_default().to_string();
    let mut bytes = Vec::new();
    let mut body = answer.body_mut().as_reader().take(MAX_LIST_BYTES + 1);
    body.read_to_end(&mut bytes).map_err(|e| failed(Reason::Connection)(&e))?;
    if bytes.len() as u64 > MAX_LIST_BYTES {
        return Err(failed(Reason::Content)(&"too big"));
    }
    let text = String::from_utf8(bytes).map_err(|e| failed(Reason::Content)(&e))?;
    let rules = usable_rules(&text).ok_or_else(|| failed(Reason::Content)(&"this is not a list"))?;
    // A piece of the list, sent as if it was all of it.
    if copy.is_some_and(|copy| rules.len() < copy.rules.len() / 4) {
        return Err(failed(Reason::Content)(&format!("only {} KB came", rules.len() / 1024)));
    }
    Ok(copy.is_none_or(|copy| copy.rules != rules).then_some(List { tag, rules }))
}

/// The rules of a list that this browser applies. Comments go, and so do rules that need a script,
/// which only take memory, and those for other kinds of browsers. `None`: this is not a list.
fn usable_rules(text: &str) -> Option<String> {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if text.starts_with(['<', '{']) {
        return None;
    }
    let mut rules = String::with_capacity(text.len());
    let mut count = 0;
    // The open `!#if`, and whether each one is for us.
    let mut ours: Vec<bool> = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(what) = line.strip_prefix("!#") {
            if let Some(condition) = what.strip_prefix("if ") {
                ours.push(is_ours(condition));
            } else if what.starts_with("else") {
                ours.last_mut().into_iter().for_each(|last| *last = !*last);
            } else if what.starts_with("endif") {
                ours.pop();
            }
        } else if !ours.contains(&false) && adblock::is_usable_rule(line) {
            rules.push_str(line);
            rules.push('\n');
            count += 1;
        }
    }
    (count >= MIN_RULES).then_some(rules)
}

/// What the lists call this browser.
const NAMES: [&str; 3] = ["ext_ublock", "cap_user_stylesheet", if cfg!(windows) { "env_chromium" } else { "env_safari" }];

/// Whether the rules after `!#if` are for this browser.
fn is_ours(condition: &str) -> bool {
    let holds = |word: &str| match word.trim().strip_prefix('!') {
        Some(word) => !NAMES.contains(&word.trim()),
        None => NAMES.contains(&word.trim()),
    };
    condition.split("||").any(|all| all.split("&&").all(holds))
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::Arc;

    use super::*;

    const NOW: i64 = 1_700_000_000;

    fn missing(id: &str, reason: Reason, kept: bool) -> MissingList {
        MissingList { id: id.into(), reason, kept }
    }

    #[test]
    fn a_failure_is_tried_again_soon_and_the_rest_once_a_week() {
        let fresh = AdBlockConfig { lists_checked: NOW, ..Default::default() };
        let due = |blocker: &AdBlockConfig, there, now| due_in(blocker, there, now).map(|wait| wait.as_secs() as i64);
        assert_eq!(due(&AdBlockConfig::default(), false, NOW), Some(0), "never asked for");
        assert_eq!(due(&AdBlockConfig::default(), true, NOW), Some(0), "a profile of an older version");
        assert_eq!(due(&fresh, true, NOW), Some(EVERY));
        assert_eq!(due(&fresh, true, NOW + EVERY - 1), Some(1));
        assert_eq!(due(&fresh, true, NOW + EVERY * 5), Some(0));
        assert_eq!(due(&fresh, true, NOW - 60), Some(0), "the clock went back");
        assert_eq!(due(&fresh, false, NOW), Some(0), "somebody removed the file");
        let failed = AdBlockConfig { lists_missing: vec![missing("easylist", Reason::Connection, false)], ..fresh.clone() };
        assert_eq!(due(&failed, true, NOW), Some(0));
        for off in [
            AdBlockConfig { enabled: false, ..failed.clone() },
            AdBlockConfig { auto_update_lists: false, ..failed.clone() },
        ] {
            assert_eq!(due(&off, false, NOW + EVERY * 5), None);
        }

        // Only what is missing, unless the week is over or the person asks.
        assert_eq!(wanted(&failed, false, NOW), Some(vec!["easylist".into()]));
        assert_eq!(wanted(&failed, true, NOW), None);
        assert_eq!(wanted(&failed, false, NOW + EVERY), None);

        let minutes = |failures| pause_after(failures).as_secs() / 60;
        assert_eq!([1, 2, 3, 9, 10, 4_000_000].map(minutes), [5, 10, 20, 1280, 1440, 1440]);
    }

    #[test]
    fn only_rules_for_this_browser_stay() {
        let filler: String = (0..MIN_RULES).map(|n| format!("||ad{n}.test^\n")).collect();
        let rest = |text: &str| usable_rules(&(filler.clone() + text)).map(|rules| rules[filler.len()..].to_string());
        assert_eq!(rest("! Title: a list\r\n\r\n[Adblock Plus 2.0]\n  ##.ad \r\n").unwrap(), "##.ad\n");
        assert_eq!(rest("a.test##+js(set, a, 1)\na.test##^script\na.test##.b:has-text(Ad)\nb.test#@#+js()\n").unwrap(), "");
        let (us, others) = if cfg!(windows) { ("env_chromium", "env_safari") } else { ("env_safari", "env_chromium") };
        let blocks = format!(
            "!#if {us}\n||a.test^\n!#else\n||b.test^\n!#endif\n!#if !{others}\n||c.test^\n!#if env_mobile\n||d.test^\n!#endif\n!#endif\n\
             !#if env_mobile || {us} && !ext_ubol\n||e.test^\n!#endif\n!#if something_new\n||f.test^\n!#endif\n!#endif\n||g.test^\n"
        );
        assert_eq!(rest(&blocks).unwrap(), "||a.test^\n||c.test^\n||e.test^\n||g.test^\n");
        // Not lists: a page, an answer of a program, a message.
        for other in [format!("\u{feff}\n<!-- a page -->\n{filler}"), format!("{{\n{filler}"), "Too many requests".into(), String::new()] {
            assert_eq!(usable_rules(&other), None, "{:.20}", other);
        }
    }

    type Asked = Arc<Mutex<Vec<String>>>;

    /// A server that gives `answer(path, condition)`, and what it was asked.
    fn server(answer: impl Fn(&str, &str) -> String + Send + 'static) -> (String, Asked) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = Arc::clone(&asked);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut request = [0; 4096];
                let n = stream.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..n]).to_ascii_lowercase();
                let path = request.split(' ').nth(1).unwrap_or("").trim_start_matches('/').to_string();
                let condition = request.lines().find(|line| line.starts_with("if-")).unwrap_or("").to_string();
                // First: who gets the answer may look at once.
                seen.lock().unwrap().push(format!("{path} {condition}").trim().to_string());
                let _ = stream.write_all(answer(&path, &condition).as_bytes());
            }
        });
        (address, asked)
    }

    fn ok(headers: &str, body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    fn list(name: &str, rules: usize) -> String {
        (0..rules).map(|n| format!("||{name}{n}.test^\n")).collect()
    }

    const SAME: &str = "HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

    /// `one` has a tag, `two` a date and `three` neither. `broken` says what `two` does this time.
    fn servers(broken: &Arc<Mutex<String>>) -> (Vec<(&'static str, String)>, Asked) {
        let broken = Arc::clone(broken);
        let (address, asked) = server(move |path, condition| match path {
            "one" if condition == "if-none-match: w/\"a1\"" => SAME.into(),
            "one" => ok("ETag: W/\"a1\"\r\n", &list("one", 150)),
            "two" if !broken.lock().unwrap().is_empty() => broken.lock().unwrap().clone(),
            "two" if condition == "if-modified-since: fri, 18 dec 2026 18:55:06 gmt" => SAME.into(),
            "two" => ok("Last-Modified: Fri, 18 Dec 2026 18:55:06 GMT\r\n", &list("two", 150)),
            _ => ok("", &list("three", 150)),
        });
        (["one", "two", "three"].map(|id| (id, format!("{address}/{id}"))).to_vec(), asked)
    }

    #[test]
    fn each_list_has_its_own_result() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lists.txt");
        let broken = Arc::new(Mutex::new("HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()));
        let (lists, asked) = servers(&broken);
        let requests = || std::mem::take(&mut *asked.lock().unwrap());
        let in_file = || {
            let mut ids: Vec<_> = read_copies(&file).into_keys().collect();
            ids.sort();
            ids.join(" ")
        };

        // One server is broken at the first start: the others count, and the person is told.
        let first = check_lists(&lists, None, &file);
        assert_eq!(first.missing, [missing("two", Reason::Server, false)]);
        assert_eq!((first.all, first.version.is_some(), first.result()), (true, true, "updatedPartly"));
        assert_eq!(in_file(), "one three");
        assert_eq!(requests(), ["one", "two", "three"]);

        // It works again: only that one is asked for, and the others stay.
        broken.lock().unwrap().clear();
        let second = check_lists(&lists, Some(&["two".into()]), &file);
        assert_eq!((second.all, second.missing.len(), second.result()), (false, 0, "updated"));
        assert_ne!(second.version, first.version);
        assert_eq!(in_file(), "one three two");
        assert_eq!(requests(), ["two"]);

        // Nothing new a week later: the file is not written, or every rule would be read again.
        let time = std::fs::metadata(&file).unwrap().modified().unwrap();
        let third = check_lists(&lists, None, &file);
        assert_eq!(third, Checked { all: true, version: None, missing: vec![] });
        assert_eq!(third.result(), "upToDate");
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), time);
        assert_eq!(
            requests(),
            ["one if-none-match: w/\"a1\"", "two if-modified-since: fri, 18 dec 2026 18:55:06 gmt", "three"]
        );

        // Whatever goes wrong later, the copy stays in use.
        let half = "HTTP/1.1 200 OK\r\nContent-Length: 5000\r\nConnection: close\r\n\r\n||a.test^\n".to_string();
        for (answer, reason) in [
            (ok("", "<html><h1>Sign in to the network</h1></html>"), Reason::Content),
            (ok("", &list("two", 30)), Reason::Content),
            (ok("", "Rate limit exceeded"), Reason::Content),
            ("HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(), Reason::Server),
            (half, Reason::Connection),
            ("nonsense".into(), Reason::Connection),
        ] {
            *broken.lock().unwrap() = answer.clone();
            let bad = check_lists(&lists, None, &file);
            assert_eq!(bad.missing, [missing("two", reason, true)], "{answer:.60}");
            assert_eq!((bad.all, &bad.version, bad.result()), (true, &None, "updatedPartly"));
            assert_eq!(in_file(), "one three two");
        }

        // A file that lost a list gets it back, whatever was asked for.
        broken.lock().unwrap().clear();
        std::fs::write(&file, std::fs::read_to_string(&file).unwrap().replace("SOURCE_END: one", "SOURCE_END: on")).unwrap();
        requests();
        assert_eq!(check_lists(&lists, Some(&[]), &file).result(), "updated");
        assert_eq!((in_file(), requests()), ("one three two".into(), vec!["one".to_string()]));
    }

    #[test]
    fn without_a_network_or_a_disk_nothing_is_lost() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lists.txt");
        let nobody = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let offline = check_lists(&[("one", format!("http://{nobody}/one"))], None, &file);
        assert_eq!(offline.missing, [missing("one", Reason::Connection, false)]);
        assert_eq!((offline.all, offline.result()), (false, "updateError"));
        assert!(!file.exists());

        let (lists, _) = servers(&Arc::default());
        let folder_in_the_way = dir.path().join("folder");
        std::fs::create_dir_all(folder_in_the_way.join("x")).unwrap();
        let full = check_lists(&lists[..1], None, &folder_in_the_way);
        assert_eq!(full.missing, [missing("one", Reason::Disk, false)]);
        assert_eq!(full.version, None);
    }

    #[test]
    fn two_windows_that_ask_at_once_keep_the_lists_of_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lists.txt");
        let sources = ["a", "b"].map(|id| (id, String::new()));
        let copy = |rules: &str| List { tag: "\"1\"".into(), rules: format!("{rules}\n") };
        save(&sources, vec![("a", copy("||old.test^")), ("b", copy("||old.test^"))], &file).unwrap();
        std::thread::scope(|windows| {
            windows.spawn(|| save(&sources, vec![("a", copy("||new-a.test^"))], &file).unwrap());
            windows.spawn(|| save(&sources, vec![("b", copy("||new-b.test^"))], &file).unwrap());
        });
        let lists = read_copies(&file);
        assert_eq!((&lists["a"], &lists["b"]), (&copy("||new-a.test^"), &copy("||new-b.test^")));
    }

    /// The file of the versions until 1.0-b7.1 has no tags.
    #[test]
    fn a_file_of_an_older_version_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lists.txt");
        let old = format!("! Merged lists\n{START}one{CLOSE}\r\n! Title: One\r\n||a.test^\r\n{END}one{CLOSE}\r\n");
        std::fs::write(&file, old).unwrap();
        let copies = read_copies(&file);
        assert_eq!(copies["one"], List { tag: String::new(), rules: "! Title: One\r\n||a.test^\r\n".into() });
    }

    #[test]
    fn every_list_is_in_the_tiers_that_say_so() {
        let ids = |tier| sources(tier).map(|source| source.id).collect::<Vec<_>>();
        assert_eq!(ids(AdBlockTier::Compact), ["peter-lowe"]);
        assert_eq!(ids(AdBlockTier::Balanced), ["peter-lowe", "easylist", "easyprivacy", "ublock-filters"]);
        assert_eq!(ids(AdBlockTier::Full).len(), SOURCES.len());
        assert!(SOURCES.iter().all(|source| source.url.starts_with("https://")));
    }
}
