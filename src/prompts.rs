//! What pages want the person to answer: a right (the camera), a message (`alert`), a sign-in.
//!
//! The engine holds each question until [`settle`] is called with its number. A window shows one at a
//! time, of the tab in front, in the panel that every question shares.

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::Instant;

use serde_json::{Value, json};

use crate::dialogs::{Dialog, DialogGuard, MESSAGE_LIMIT};
use crate::extensions::manifest::Line;
use crate::extensions::{self, Source};
use crate::protocol;
use crate::tabs::{TabId, cut};

/// Questions of one tab that wait at the same time. What comes after them is refused.
const MOST_WAITING: usize = 6;
/// Longest address given to another program: what Windows takes without trouble.
const ADDRESS_LIMIT: usize = 2048;

/// What the person answered. The default says no.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    pub yes: bool,
    /// Not only for this visit.
    pub remember: bool,
    /// What was written: the answer to a page, or the user name.
    pub text: String,
    pub password: String,
}

type Answer = Box<dyn FnOnce(Reply)>;

thread_local! {
    /// The number of the last question, and what the engine waits for.
    static HELD: RefCell<(u64, HashMap<u64, Answer>)> = RefCell::default();
}

/// Keep what answers the engine. Returns the number of the question.
pub fn hold(answer: impl FnOnce(Reply) + 'static) -> u64 {
    HELD.with_borrow_mut(|(last, held)| {
        *last += 1;
        held.insert(*last, Box::new(answer));
        *last
    })
}

/// Answer the engine. Only the first answer counts.
pub fn settle(id: u64, reply: Reply) {
    let answer = HELD.with_borrow_mut(|(_, held)| {
        let answer = held.remove(&id);
        if held.is_empty() {
            held.shrink_to_fit();
        }
        answer
    });
    if let Some(answer) = answer {
        answer(reply);
    }
}

/// What a site gets only when the person allows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Right {
    Location,
    Notifications,
    Camera,
    Microphone,
    Clipboard,
    Midi,
    Screens,
    Fonts,
    Files,
    Downloads,
}

impl Right {
    pub const ALL: [Self; 10] = [
        Self::Location,
        Self::Notifications,
        Self::Camera,
        Self::Microphone,
        Self::Clipboard,
        Self::Midi,
        Self::Screens,
        Self::Fonts,
        Self::Files,
        Self::Downloads,
    ];

    /// Its name in the database and in the texts (`permissions.<name>`).
    pub fn name(self) -> &'static str {
        match self {
            Self::Location => "location",
            Self::Notifications => "notifications",
            Self::Camera => "camera",
            Self::Microphone => "microphone",
            Self::Clipboard => "clipboard",
            Self::Midi => "midi",
            Self::Screens => "screens",
            Self::Fonts => "fonts",
            Self::Files => "files",
            Self::Downloads => "downloads",
        }
    }
}

/// The name of a question about `rights` in the texts.
pub fn name_of(rights: &[Right]) -> &'static str {
    match rights {
        [] => "",
        [right] => right.name(),
        _ => "cameraAndMicrophone",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ask {
    /// One right, or the camera and the microphone.
    Rights(Vec<Right>),
    /// The site wants to open the links of this kind (`mailto`) at `url`, with the link for `%s`.
    Handler { scheme: String, url: String },
    /// An address for another program. `clicked`: the person asked for it.
    Outside { url: String, clicked: bool },
    /// `alert`, `confirm` and `prompt`.
    Message(String),
    Confirm(String),
    Input { message: String, text: String },
    /// The page has something that was not saved.
    Leave,
    /// A server asks for a name and a password.
    SignIn { realm: String },
    /// An extension wants more rights, or to be removed. Not a page: the tab only shows it.
    Extension(Box<OfExtension>),
}

/// What an extension asks, as the browser knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfExtension {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub source: Source,
    /// Empty: it goes, because it wants to or because its page in a store was used for that (`by_store`).
    pub rights: Vec<extensions::manifest::Right>,
    /// The new ones of them, in sentences.
    pub may: Vec<Line>,
    pub by_store: bool,
}

impl Ask {
    /// The names under which an answer is kept.
    pub fn names(&self) -> Vec<String> {
        match self {
            Self::Rights(rights) => rights.iter().map(|r| r.name().to_string()).collect(),
            Self::Handler { scheme, .. } => vec![format!("handler:{scheme}")],
            Self::Outside { url, .. } => vec![format!("outside:{}", scheme_of(url))],
            _ => Vec::new(),
        }
    }

    /// The kind of question, for the panel and the log.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Rights(_) => "right",
            Self::Handler { .. } => "handler",
            Self::Outside { .. } => "outside",
            Self::Message(_) => "message",
            Self::Confirm(_) => "confirm",
            Self::Input { .. } => "input",
            Self::Leave => "leave",
            Self::SignIn { .. } => "signIn",
            Self::Extension(_) => "extension",
        }
    }

    fn is_message(&self) -> bool {
        matches!(self, Self::Message(_) | Self::Confirm(_) | Self::Input { .. })
    }

    /// The files of the computer are asked about at each visit.
    pub fn can_remember(&self) -> bool {
        match self {
            Self::Rights(rights) => !rights.contains(&Right::Files),
            Self::Handler { .. } | Self::Outside { .. } => true,
            _ => false,
        }
    }
}

/// What a page asks, as the engine tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    /// From [`hold`].
    pub id: u64,
    /// The address of the page that asks, or of the server for a sign-in: the engine's word.
    pub address: String,
    pub ask: Ask,
}

/// What the person decided before, from the database.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Known {
    /// About the site that asks: name, allowed, and the address of a [`Ask::Handler`].
    pub answers: Vec<(String, bool, String)>,
    /// The site that opens the links of this kind.
    pub handler: Option<String>,
}

/// What to do with a question now.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// It is answered already.
    Answered(Waiting, bool),
    /// What was decided before for this site has to be read first ([`Prompts::known`]).
    Read { origin: String, scheme: Option<String> },
    /// It is on the screen, or waits for its turn.
    Wait,
}

/// A question that has no answer yet.
#[derive(Debug, PartialEq, Eq)]
pub struct Waiting {
    pub tab: TabId,
    /// What one answer settles. The first is the number of the question.
    pub ids: Vec<u64>,
    /// Under what its answer is kept. None for a file: it is asked about each time.
    pub origin: Option<String>,
    /// How the question names who asks.
    pub site: String,
    pub ask: Ask,
    /// The page shows one message after the other: the person can refuse the rest.
    pub can_stop: bool,
    reading: bool,
}

impl Waiting {
    pub fn id(&self) -> u64 {
        self.ids.first().copied().unwrap_or_default()
    }

    /// What the panel shows. `keeps`: this window keeps answers at all.
    pub fn content(&self, keeps: bool) -> Value {
        let mut content = json!({
            "panel": "prompt",
            "id": self.id(),
            "kind": self.ask.kind(),
            "site": self.site,
            "remember": keeps && self.origin.is_some() && self.ask.can_remember(),
        });
        let mut set = |name: &str, value: Value| content[name] = value;
        match &self.ask {
            Ask::Rights(rights) => set("right", json!(name_of(rights))),
            Ask::Handler { scheme, .. } => set("scheme", json!(scheme)),
            Ask::Outside { url, .. } => {
                set("scheme", json!(scheme_of(url)));
                set("message", json!(cut(url, 300)));
            }
            Ask::Message(message) | Ask::Confirm(message) | Ask::Input { message, .. } => {
                set("message", json!(cut(message, MESSAGE_LIMIT)));
                set("canStop", json!(self.can_stop));
                if let Ask::Input { text, .. } = &self.ask {
                    set("text", json!(cut(text, MESSAGE_LIMIT)));
                }
            }
            Ask::Leave => {}
            Ask::Extension(asked) => {
                set("icon", json!(asked.icon));
                set("source", json!(asked.source));
                set("may", json!(asked.may));
                set("byStore", json!(asked.by_store));
            }
            Ask::SignIn { realm } => {
                set("message", json!(cut(realm, 200)));
                set("insecure", json!(self.origin.as_deref().is_some_and(|o| o.starts_with("http://"))));
            }
        }
        content
    }
}

/// The questions of one window. Empty when no page asks for anything.
#[derive(Debug, Default)]
pub struct Prompts {
    waiting: Vec<Waiting>,
    /// What was answered for this visit only: it ends when the tab leaves the site.
    visit: Vec<(TabId, String, String, bool)>,
    /// The tabs whose page showed a message.
    guards: Vec<(TabId, DialogGuard)>,
}

impl Prompts {
    /// A page of `tab` asks. `page`: how the question names a page that has no site of its own.
    /// `keeps`: answers of earlier visits can be read here (not in a private window).
    pub fn ask(&mut self, tab: TabId, question: Question, page: &str, keeps: bool, now: Instant) -> Next {
        let Question { id, address, ask } = question;
        let who = who_asks(&address);
        let known = who.is_some();
        let (origin, mut site) = who.unwrap_or_default();
        if let Ask::Extension(asked) = &ask {
            site.clone_from(&asked.name);
        } else if site.is_empty() {
            site = page.to_string();
        }
        let mut new = Waiting { tab, ids: vec![id], origin, site, ask, can_stop: false, reading: false };
        if new.ask.is_message() {
            match self.guard(tab).opens(now) {
                Dialog::Refused => return Next::Answered(new, false),
                shown => new.can_stop = shown == Dialog::WithChoice,
            }
        } else if !known && !new.ask.names().is_empty() {
            return Next::Answered(new, false);
        }
        if let Some(answer) = new.origin.as_deref().and_then(|origin| self.of_this_visit(tab, origin, &new.ask)) {
            return Next::Answered(new, answer);
        }
        if self.waiting.iter().filter(|w| w.tab == tab).count() >= MOST_WAITING {
            return Next::Answered(new, false);
        }
        let reads = keeps && new.ask.can_remember();
        let scheme = if let Ask::Outside { url, .. } = &new.ask { Some(scheme_of(url)) } else { None };
        let next = new.origin.clone().filter(|_| reads).map_or(Next::Wait, |origin| Next::Read { origin, scheme });
        new.reading = next != Next::Wait;
        let reading = new.reading;
        self.waiting.push(new);
        if !reading {
            self.join(id);
        }
        next
    }

    fn of_this_visit(&self, tab: TabId, origin: &str, ask: &Ask) -> Option<bool> {
        let said = |name: &str| {
            let is = |(of, at, what, _): &&(TabId, String, String, bool)| *of == tab && at == origin && what == name;
            self.visit.iter().find(is).map(|(.., allow)| *allow)
        };
        let names = ask.names();
        match ask {
            // Asked for again with a click: the person may have changed their mind.
            Ask::Outside { clicked: true, .. } => names.iter().find_map(|n| said(n)).filter(|allow| *allow),
            // One "no" is about every kind of link.
            Ask::Handler { .. } => {
                let refused = |(of, at, what, allow): &(TabId, String, String, bool)| {
                    *of == tab && at == origin && what.starts_with("handler:") && !allow
                };
                self.visit.iter().any(refused).then_some(false)
            }
            _ if names.iter().any(|n| said(n) == Some(false)) => Some(false),
            _ => (!names.is_empty() && names.iter().all(|n| said(n) == Some(true))).then_some(true),
        }
    }

    /// What was decided before is read now. Returns the answer, when that has one, and the site that
    /// opens the address instead of another program.
    pub fn known(&mut self, id: u64, known: Known) -> Option<(Waiting, bool, Option<String>)> {
        let at = self.waiting.iter().position(|w| w.reading && w.id() == id)?;
        let waiting = &mut self.waiting[at];
        waiting.reading = false;
        let said = |name: &str| known.answers.iter().find(|(what, ..)| what == name);
        let names = waiting.ask.names();
        let refused = names.iter().any(|n| said(n).is_some_and(|(_, allow, _)| !allow));
        let allowed = !refused
            && names.iter().all(|n| {
                said(n).is_some_and(|(_, _, at)| match &waiting.ask {
                    // At another address of the site it is another question.
                    Ask::Handler { url, .. } => at == url,
                    _ => true,
                })
            });
        if refused || allowed || known.handler.is_some() {
            return Some((self.waiting.remove(at), !refused, known.handler.filter(|_| !refused)));
        }
        self.join(id);
        None
    }

    /// Put a question together with one that waits already: the same again, or the microphone after the
    /// camera (some engines ask for them one by one).
    fn join(&mut self, id: u64) {
        let Some(at) = self.waiting.iter().position(|w| w.id() == id) else { return };
        let new = &self.waiting[at];
        let film = |ask: &Ask| match ask {
            Ask::Rights(rights) => rights.iter().all(|r| matches!(r, Right::Camera | Right::Microphone)),
            _ => false,
        };
        let again = |w: &Waiting| matches!(w.ask, Ask::Extension(_)) && w.ask == new.ask;
        let same = |w: &Waiting| {
            if w.reading || w.id() == id || w.tab != new.tab {
                return false;
            }
            again(w) || w.origin.is_some()
                && w.origin == new.origin
                && !w.ask.names().is_empty()
                && (w.ask == new.ask || film(&w.ask) && film(&new.ask))
        };
        let Some(first) = self.waiting.iter().position(same) else { return };
        let new = self.waiting.remove(at);
        let first = &mut self.waiting[if at < first { first - 1 } else { first }];
        first.ids.extend(new.ids);
        if let (Ask::Rights(rights), Ask::Rights(more)) = (&mut first.ask, new.ask) {
            for right in more {
                if !rights.contains(&right) {
                    rights.push(right);
                }
            }
        }
    }

    /// The question that `tab` shows now.
    pub fn front(&self, tab: TabId) -> Option<&Waiting> {
        self.waiting.iter().find(|w| w.tab == tab && !w.reading)
    }

    /// The person answered. `stop`: no more messages of this page.
    pub fn answer(&mut self, id: u64, yes: bool, stop: bool, now: Instant) -> Option<Waiting> {
        let at = self.waiting.iter().position(|w| !w.reading && w.id() == id)?;
        let done = self.waiting.remove(at);
        if let Some(origin) = &done.origin {
            for name in done.ask.names() {
                self.visit.retain(|(tab, at, what, _)| !(*tab == done.tab && at == origin && *what == name));
                self.visit.push((done.tab, origin.clone(), name, yes));
            }
        }
        if done.ask.is_message() {
            self.guard(done.tab).closed(now, stop);
        }
        Some(done)
    }

    /// The tab shows another page now, or none (`address` is empty). Returns what nobody can answer any more.
    #[must_use]
    pub fn page_changed(&mut self, tab: TabId, address: &str) -> Vec<Waiting> {
        let origin = who_asks(address).and_then(|(origin, _)| origin);
        self.visit.retain(|(of, at, ..)| *of != tab || Some(at) == origin.as_ref());
        self.guards.retain(|(of, _)| *of != tab);
        let gone = self.waiting.extract_if(.., |w| w.tab == tab).collect();
        if self.waiting.is_empty() && self.visit.is_empty() && self.guards.is_empty() {
            *self = Self::default();
        }
        gone
    }

    /// Whether `tab` shows a question that no page of it asked: a New Tab page has none.
    pub fn is_of_extension(&self, tab: TabId) -> bool {
        self.waiting.iter().any(|w| w.tab == tab && matches!(w.ask, Ask::Extension(_)))
    }

    /// Whether the extension `id` waits for an answer.
    pub fn extension_waits(&self, id: &str) -> bool {
        self.waiting.iter().any(|w| matches!(&w.ask, Ask::Extension(asked) if asked.id == id))
    }

    /// The tab goes to another window, with what its page asked and what was answered.
    pub fn give(&mut self, tab: TabId, to: &mut Self) {
        to.waiting.extend(self.waiting.extract_if(.., |w| w.tab == tab));
        to.visit.extend(self.visit.extract_if(.., |v| v.0 == tab));
        to.guards.extend(self.guards.extract_if(.., |g| g.0 == tab));
    }

    pub fn tab_of(&self, id: u64) -> Option<TabId> {
        self.waiting.iter().find(|w| w.ids.contains(&id)).map(|w| w.tab)
    }

    /// The tabs that something is kept of.
    pub fn tabs(&self) -> Vec<TabId> {
        let kept = self.waiting.iter().map(|w| w.tab).chain(self.visit.iter().map(|v| v.0));
        kept.chain(self.guards.iter().map(|g| g.0)).collect()
    }

    /// The person took an answer back in Settings.
    pub fn forget(&mut self, origin: Option<&str>) {
        self.visit.retain(|(_, at, ..)| origin.is_some_and(|origin| at != origin));
    }

    fn guard(&mut self, tab: TabId) -> &mut DialogGuard {
        let at = self.guards.iter().position(|(of, _)| *of == tab).unwrap_or_else(|| {
            self.guards.push((tab, DialogGuard::default()));
            self.guards.len() - 1
        });
        &mut self.guards[at].1
    }
}

/// The page that asks: its origin, under which the answer is kept, and how the question names it. An answer
/// for `https://a.example` says nothing about `http://a.example` or another port, which can be somebody else.
/// A file of the disk is asked about each time, and so is an extension (the window knows its name). Other
/// pages without a site get nothing.
///
/// WebKitGTK and WebView2 don't tell which frame asks. They refuse the frames of other sites by themselves
/// unless the page passes the right on to them (`allow="camera"`): then the page is the one to ask about.
pub fn who_asks(address: &str) -> Option<(Option<String>, String)> {
    if protocol::is_internal(address) {
        return None;
    }
    let page = url::Url::parse(address).ok()?;
    match page.scheme() {
        "http" | "https" => {
            let origin = page.origin().ascii_serialization();
            let name = origin.strip_prefix("https://").unwrap_or(&origin).to_string();
            Some((Some(origin), name))
        }
        "file" => Some((None, page.path().chars().take(100).collect())),
        extensions::SCHEME => Some((None, String::new())),
        _ => None,
    }
}

fn scheme_of(url: &str) -> String {
    url.split(':').next().unwrap_or_default().to_ascii_lowercase()
}

/// Whether this address is for a program of the system, and how it is handed over: nothing in it can end the
/// address early in a command line. None for what pages, the engine or the system use themselves.
pub fn outside_address(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let refused = [
        "http", "https", "ws", "wss", "ftp", "file", "data", "blob", "filesystem", "about", "javascript", "vbscript",
        "view-source", "chrome", "chrome-extension", "edge", "devtools", "shell", "res", "mk", "hcp", "ie.http",
        "ms-help", "ms-msdt", "search-ms", "search", "ms-officecmd", "vnd.ms.radio", "afp", "disk", "disks",
    ];
    // One letter is a disk of Windows: `c:/x.exe` would start a program.
    if refused.contains(&parsed.scheme()) || parsed.scheme().len() < 2 || protocol::is_internal(url) {
        return None;
    }
    let mut safe = String::with_capacity(parsed.as_str().len());
    for c in parsed.as_str().chars() {
        match c {
            '"' | '\'' | '<' | '>' | '`' | '\\' | '|' | '^' | '{' | '}' | ' ' => {
                safe.push_str(&format!("%{:02X}", u32::from(c)));
            }
            c if c.is_ascii_control() || !c.is_ascii() => return None,
            c => safe.push(c),
        }
    }
    (safe.len() <= ADDRESS_LIMIT).then_some(safe)
}

/// Whether a page at `page` may ask to open the links of `scheme` at `url`: the kinds that the HTML standard
/// lists, and only at an address of the same site.
pub fn may_handle(page: &str, scheme: &str, url: &str) -> bool {
    const KINDS: [&str; 24] = [
        "bitcoin", "ftp", "ftps", "geo", "im", "irc", "ircs", "magnet", "mailto", "matrix", "mms", "news", "nntp",
        "openpgp4fpr", "sftp", "sip", "sms", "smsto", "ssh", "tel", "urn", "webcal", "wtai", "xmpp",
    ];
    let own = |s: &str| s.strip_prefix("web+").is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase()));
    let site = |address: &str| who_asks(address).and_then(|(origin, _)| origin);
    (KINDS.contains(&scheme) || own(scheme))
        && url.contains("%s")
        && url.len() <= ADDRESS_LIMIT
        && site(page).is_some_and(|origin| is_safe(&origin) && site(url) == Some(origin))
}

/// Nobody on the way can change a page of `origin`: HTTPS, or this computer.
fn is_safe(origin: &str) -> bool {
    let Ok(at) = url::Url::parse(origin) else { return false };
    at.scheme() == "https"
        || match at.host() {
            Some(url::Host::Domain(name)) => name == "localhost",
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        }
}

/// The address at which a site opens `link`.
pub fn handled(handler: &str, link: &str) -> String {
    let link = percent_encoding::utf8_percent_encode(link, percent_encoding::NON_ALPHANUMERIC);
    handler.replacen("%s", &link.to_string(), 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    const MAIL: &str = "https://mail.example/inbox?x=1";

    fn question(id: u64, address: &str, ask: Ask) -> Question {
        Question { id, address: address.into(), ask }
    }

    fn rights(id: u64, address: &str, rights: &[Right]) -> Question {
        question(id, address, Ask::Rights(rights.to_vec()))
    }

    /// Asks in a window that keeps no answers. None: it waits.
    fn ask(prompts: &mut Prompts, tab: TabId, question: Question) -> Option<bool> {
        match prompts.ask(tab, question, "", false, Instant::now()) {
            Next::Answered(_, yes) => Some(yes),
            Next::Wait => None,
            Next::Read { .. } => panic!("nothing is kept here"),
        }
    }

    fn shown(prompts: &Prompts, tab: TabId) -> Option<u64> {
        prompts.front(tab).map(Waiting::id)
    }

    #[test]
    fn a_permission_is_for_one_origin() {
        let key = |address: &str| who_asks(address).and_then(|(origin, _)| origin);
        let name = |address: &str| who_asks(address).map(|(_, name)| name).unwrap_or_default();
        assert_eq!(key("https://a.example/x?y#z").as_deref(), Some("https://a.example"));
        assert_eq!(key("https://a.example:443/"), key("https://a.example/other"));
        for other in ["http://a.example/", "https://a.example:8443/", "https://b.a.example/"] {
            assert_ne!(key(other), key("https://a.example/"), "{other}");
        }
        assert_eq!(name("https://a.example/x"), "a.example");
        assert_eq!(name("https://bank.example@evil.example/"), "evil.example", "never the name before the @");
        assert_eq!(name("https://b\u{430}nk.example/"), "xn--bnk-6cd.example", "letters of another alphabet show");
        assert_eq!(name("http://localhost:3000/x"), "http://localhost:3000", "the question says what is unusual");
        assert_eq!(who_asks("file:///home/a/page.html"), Some((None, "/home/a/page.html".into())), "asked each time");
        for nobody in ["about:blank", "data:text/html,x", "blob:null/1", ""] {
            assert_eq!(who_asks(nobody), None, "{nobody}");
        }
        assert_eq!(who_asks(&protocol::InternalPage::Settings.load_url()), None);
    }

    #[test]
    fn a_question_is_answered_once() {
        let told = Rc::new(Cell::new(0));
        let id = hold({
            let told = Rc::clone(&told);
            move |reply| told.set(told.get() + if reply.yes { 1 } else { 10 })
        });
        settle(id, Reply { yes: true, ..Reply::default() });
        settle(id, Reply::default());
        assert_eq!(told.get(), 1);
        assert_ne!(hold(|_| {}), id);
    }

    #[test]
    fn a_page_gets_one_box_at_a_time() {
        let mut prompts = Prompts::default();
        assert_eq!(ask(&mut prompts, 1, rights(1, MAIL, &[Right::Location])), None);
        assert_eq!(ask(&mut prompts, 1, rights(2, MAIL, &[Right::Notifications])), None);
        // The same again belongs to the one that waits.
        for id in 3..60 {
            assert_eq!(ask(&mut prompts, 1, rights(id, MAIL, &[Right::Location])), None);
        }
        assert_eq!(shown(&prompts, 1), Some(1));
        assert_eq!(shown(&prompts, 2), None, "another tab has nothing to do with it");
        let first = prompts.answer(1, false, false, Instant::now()).unwrap();
        assert_eq!(first.ids.len(), 58);
        assert_eq!(shown(&prompts, 1), Some(2));
        assert_eq!(prompts.answer(1, true, false, Instant::now()), None, "it is gone");
        // One "no" holds until the tab leaves the site.
        assert_eq!(ask(&mut prompts, 1, rights(70, MAIL, &[Right::Location])), Some(false));
        assert_eq!(ask(&mut prompts, 2, rights(71, MAIL, &[Right::Location])), None);
    }

    #[test]
    fn what_a_page_asked_goes_with_its_tab() {
        let (mut here, mut there) = (Prompts::default(), Prompts::default());
        for tab in [1, 2] {
            ask(&mut here, tab, rights(tab, MAIL, &[Right::Location]));
            here.answer(tab, false, false, Instant::now());
            ask(&mut here, tab, rights(10 + tab, MAIL, &[Right::Camera]));
        }
        here.give(1, &mut there);
        assert_eq!((shown(&here, 1), shown(&there, 1)), (None, Some(11)), "it waits there");
        assert_eq!(ask(&mut there, 1, rights(20, MAIL, &[Right::Location])), Some(false), "a no stays a no");
        assert_eq!((shown(&here, 2), shown(&there, 2)), (Some(12), None), "the other tab has its own");
    }

    #[test]
    fn too_many_questions_are_refused() {
        let mut prompts = Prompts::default();
        let messages = |id| question(id, MAIL, Ask::Confirm(format!("{id}")));
        let asked: Vec<_> = (1..=10).map(|id| ask(&mut prompts, 1, messages(id))).collect();
        assert_eq!(asked.iter().filter(|n| n.is_none()).count(), MOST_WAITING);
        assert_eq!(asked[9], Some(false));
        assert!(!prompts.waiting[1].can_stop && prompts.waiting[2].can_stop, "from the third in a row on");
        prompts.answer(1, true, true, Instant::now());
        assert_eq!(ask(&mut prompts, 1, messages(20)), Some(false), "the person wants no more of them");
        assert_eq!(prompts.page_changed(1, MAIL).len(), MOST_WAITING - 1);
        assert_eq!(ask(&mut prompts, 1, messages(21)), None, "another page");
    }

    #[test]
    fn camera_and_microphone_are_one_question() {
        let mut prompts = Prompts::default();
        ask(&mut prompts, 1, rights(1, MAIL, &[Right::Camera]));
        assert_eq!(prompts.front(1).unwrap().content(true)["right"], "camera");
        ask(&mut prompts, 1, rights(2, MAIL, &[Right::Microphone]));
        ask(&mut prompts, 1, rights(3, "https://other.example/", &[Right::Microphone]));
        assert_eq!(prompts.waiting.len(), 2, "another site asks for itself");
        assert_eq!(prompts.front(1).unwrap().content(true)["right"], "cameraAndMicrophone");
        let done = prompts.answer(1, true, false, Instant::now()).unwrap();
        assert_eq!((done.ids, done.ask.names()), (vec![1, 2], vec!["camera".to_string(), "microphone".into()]));
        assert_eq!(ask(&mut prompts, 1, rights(4, MAIL, &[Right::Microphone])), Some(true));
        assert_eq!(ask(&mut prompts, 1, rights(5, MAIL, &[Right::Location])), None, "one right says nothing about another");
    }

    #[test]
    fn an_answer_ends_when_the_tab_leaves_the_site() {
        let mut prompts = Prompts::default();
        ask(&mut prompts, 1, rights(1, MAIL, &[Right::Camera]));
        prompts.answer(1, true, false, Instant::now());
        assert_eq!(prompts.page_changed(1, "https://mail.example/other"), []);
        assert_eq!(ask(&mut prompts, 1, rights(2, MAIL, &[Right::Camera])), Some(true));
        for elsewhere in ["http://mail.example/", "https://sub.mail.example/", "https://mail.example:444/"] {
            assert_eq!(ask(&mut prompts, 1, rights(3, elsewhere, &[Right::Camera])), None, "{elsewhere}");
        }
        assert_eq!(prompts.page_changed(1, "https://other.example/").len(), 3, "the questions go with their page");
        assert_eq!(ask(&mut prompts, 1, rights(4, MAIL, &[Right::Camera])), None);
        prompts.answer(4, true, false, Instant::now());
        prompts.forget(Some("https://mail.example"));
        assert_eq!(ask(&mut prompts, 1, rights(5, MAIL, &[Right::Camera])), None, "taken back in Settings");
        assert_eq!(prompts.page_changed(1, "").len(), 1);
        assert_eq!((prompts.waiting.capacity(), prompts.visit.capacity(), prompts.guards.capacity()), (0, 0, 0));
    }

    #[test]
    fn an_extension_asks_under_its_name() {
        let mut prompts = Prompts::default();
        let page = "chrome-extension://aaaabbbbccccddddeeeeffffgggghhhh/options.html";
        let asks = question(1, page, Ask::Confirm("Delete?".into()));
        assert_eq!(prompts.ask(1, asks, "Notes", true, Instant::now()), Next::Wait);
        let shown = prompts.front(1).unwrap().content(true);
        assert_eq!((&shown["kind"], &shown["site"]), (&json!("confirm"), &json!("Notes")));
        let asks = rights(2, page, &[Right::Microphone]);
        assert_eq!(prompts.ask(2, asks, "Notes", true, Instant::now()), Next::Wait, "asked about each time");
        assert_eq!(prompts.front(2).unwrap().content(true)["remember"], false);
    }

    #[test]
    fn a_burst_of_an_extension_is_one_question_after_the_other() {
        let asks = |id: u64, names: &[&str]| {
            let rights: Vec<_> = names.iter().map(|name| extensions::manifest::Right::Api(name.to_string())).collect();
            let may = extensions::manifest::explain(&rights);
            let of = OfExtension { id: "a".repeat(32), name: "Vault".into(), icon: String::new(), source: Source::Chrome, rights, may, by_store: false };
            question(id, "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/", Ask::Extension(Box::new(of)))
        };
        let mut prompts = Prompts::default();
        // The name of the page that the question lies over is not the one that asks.
        assert_eq!(prompts.ask(1, asks(1, &["privacy"]), "bank.example", true, Instant::now()), Next::Wait);
        for id in 2..20 {
            prompts.ask(1, asks(id, &["privacy"]), "", true, Instant::now());
        }
        ask(&mut prompts, 1, asks(20, &["history"]));
        ask(&mut prompts, 2, asks(21, &["privacy"]));
        let shown = prompts.front(1).unwrap().content(true);
        assert_eq!((&shown["kind"], &shown["site"], &shown["remember"]), (&json!("extension"), &json!("Vault"), &json!(false)));
        assert_eq!(shown["may"][0]["text"], "privacy");
        assert!(prompts.is_of_extension(2) && !prompts.is_of_extension(3) && prompts.extension_waits(&"a".repeat(32)));
        assert_eq!(prompts.answer(1, false, false, Instant::now()).unwrap().ids.len(), 19, "one answer for the same question");
        assert_eq!(prompts.front(1).unwrap().id(), 20);
        assert_eq!(prompts.page_changed(1, "").len(), 1);
        assert!(!prompts.is_of_extension(1));
    }

    #[test]
    fn earlier_answers_are_read_first() {
        let known = |answers: &[(&str, bool)]| Known {
            answers: answers.iter().map(|(name, allow)| (name.to_string(), *allow, String::new())).collect(),
            handler: None,
        };
        let mut prompts = Prompts::default();
        let asks = |prompts: &mut Prompts, id, which: &[Right]| {
            let next = prompts.ask(1, rights(id, MAIL, which), "", true, Instant::now());
            assert_eq!(next, Next::Read { origin: "https://mail.example".into(), scheme: None });
            assert_eq!(shown(prompts, 1), None, "nothing shows until then");
        };
        asks(&mut prompts, 1, &[Right::Camera]);
        let (done, yes, _) = prompts.known(1, known(&[("camera", true)])).unwrap();
        assert_eq!((done.ids, yes), (vec![1], true));
        asks(&mut prompts, 2, &[Right::Camera, Right::Microphone]);
        assert!(!prompts.known(2, known(&[("camera", true), ("microphone", false)])).unwrap().1);
        asks(&mut prompts, 3, &[Right::Camera, Right::Microphone]);
        assert_eq!(prompts.known(3, known(&[("camera", true)])), None, "half an answer is none");
        assert_eq!(shown(&prompts, 1), Some(3));
        assert_eq!(prompts.known(3, known(&[("microphone", false)])), None, "read once");
        // Files are asked about each time, and so is everything in a window that keeps nothing.
        let files = prompts.ask(2, rights(4, MAIL, &[Right::Files]), "", true, Instant::now());
        assert_eq!((files, prompts.front(2).unwrap().content(true)["remember"].clone()), (Next::Wait, json!(false)));
        assert_eq!(prompts.front(1).unwrap().content(true)["remember"], true);
        assert_eq!(prompts.front(1).unwrap().content(false)["remember"], false);
    }

    #[test]
    fn a_site_opens_links_only_after_a_yes() {
        let mut prompts = Prompts::default();
        let handler = |id, url: &str| question(id, MAIL, Ask::Handler { scheme: "mailto".into(), url: url.into() });
        let at = "https://mail.example/?to=%s";
        let known = Known { answers: vec![("handler:mailto".into(), true, at.into())], handler: None };
        prompts.ask(1, handler(1, at), "", true, Instant::now());
        assert!(prompts.known(1, known.clone()).unwrap().1, "allowed at this address before");
        prompts.ask(1, handler(2, "https://mail.example/other?to=%s"), "", true, Instant::now());
        assert_eq!(prompts.known(2, known), None);
        prompts.answer(2, false, false, Instant::now());
        let another = Ask::Handler { scheme: "web+mail".into(), url: at.into() };
        assert!(matches!(prompts.ask(1, question(3, MAIL, another), "", true, Instant::now()), Next::Answered(_, false)));

        for (scheme, url, may) in [
            ("mailto", at, true),
            ("web+mail", at, true),
            ("mailto", "https://mail.example/", false),
            ("mailto", "https://evil.example/?to=%s", false),
            ("mailto", "http://mail.example/?to=%s", false),
            ("https", at, false),
            ("file", at, false),
            ("web+", at, false),
            ("web+A1", at, false),
        ] {
            assert_eq!(may_handle(MAIL, scheme, url), may, "{scheme} {url}");
        }
        for (page, may) in [
            ("http://mail.example/", false),
            ("http://localhost.example/", false),
            ("http://192.168.0.2/", false),
            ("http://localhost:3000/", true),
            ("http://127.0.0.1:3000/", true),
        ] {
            assert_eq!(may_handle(page, "mailto", &format!("{page}?to=%s")), may, "{page}");
        }
        assert_eq!(handled(at, "mailto:a@b.example?subject=x&body=%20"), "https://mail.example/?to=mailto%3Aa%40b%2Eexample%3Fsubject%3Dx%26body%3D%2520");
    }

    #[test]
    fn another_program_opens_only_after_a_yes() {
        let mut prompts = Prompts::default();
        let link = |id, clicked| question(id, MAIL, Ask::Outside { url: "zoommtg://x/join?a=1".into(), clicked });
        assert_eq!(ask(&mut prompts, 1, link(1, false)), None);
        prompts.answer(1, false, false, Instant::now());
        assert_eq!(ask(&mut prompts, 1, link(2, false)), Some(false), "the page goes on asking by itself");
        assert_eq!(ask(&mut prompts, 1, link(3, true)), None, "a click asks again");
        let next = prompts.ask(2, question(4, MAIL, Ask::Outside { url: "MailTo:a@b".into(), clicked: true }), "", true, Instant::now());
        assert_eq!(next, Next::Read { origin: "https://mail.example".into(), scheme: Some("mailto".into()) });
        let (done, yes, site) = prompts.known(4, Known { answers: vec![], handler: Some("https://m.example/?u=%s".into()) }).unwrap();
        assert_eq!((done.id(), yes, site.as_deref()), (4, true, Some("https://m.example/?u=%s")));
    }

    #[test]
    fn an_address_for_a_program_has_nothing_that_ends_it() {
        assert_eq!(outside_address("mailto:a@b.example?subject=Hi").as_deref(), Some("mailto:a@b.example?subject=Hi"));
        assert_eq!(
            outside_address("tool:x\" --run 'calc' \\\\s\\c").as_deref(),
            Some("tool:x%22%20--run%20%27calc%27%20%5C%5Cs%5Cc")
        );
        for refused in [
            "https://a.example/", "file:///etc/passwd", "javascript:alert(1)", "data:text/html,x", "about:blank",
            "ms-msdt:/id", "search-ms:query=x", "SHELL:startup", "chrome-extension://x/y.html", "C:/x.exe", "nothing",
        ] {
            assert_eq!(outside_address(refused), None, "{refused}");
        }
        assert_eq!(outside_address(&protocol::InternalPage::Settings.display_url()), None);
        assert_eq!(outside_address(&format!("mailto:{}", "a".repeat(3000))), None);
    }

    #[test]
    fn a_sign_in_says_when_the_password_travels_open() {
        let mut prompts = Prompts::default();
        ask(&mut prompts, 1, question(1, "http://nas.example/", Ask::SignIn { realm: "Files".into() }));
        ask(&mut prompts, 2, question(2, "https://nas.example/", Ask::SignIn { realm: "Files".into() }));
        assert_eq!(prompts.front(1).unwrap().content(true)["insecure"], true);
        let content = prompts.front(2).unwrap().content(true);
        assert_eq!((&content["insecure"], &content["site"], &content["remember"]), (&json!(false), &json!("nas.example"), &json!(false)));
    }

    #[test]
    fn messages_now_and_then_go_on() {
        let mut prompts = Prompts::default();
        let mut now = Instant::now();
        for id in 1..10 {
            assert_eq!(prompts.ask(1, question(id, MAIL, Ask::Message("x".into())), "", true, now), Next::Wait);
            assert!(!prompts.answer(id, true, false, now).unwrap().can_stop);
            now += Duration::from_secs(6);
        }
        // An empty frame has no address: the site of the tab stands there.
        prompts.ask(1, question(50, "about:blank", Ask::Message("x".repeat(9000))), "a.example", true, now);
        let content = prompts.front(1).unwrap().content(true);
        assert_eq!((content["site"].as_str(), content["message"].as_str().map(str::len)), (Some("a.example"), Some(MESSAGE_LIMIT)));
    }
}
