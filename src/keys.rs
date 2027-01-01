//! Keyboard shortcuts: which keys give which command. The code of each system asks [`pressed`] before
//! a page sees the key, so one map counts in the bar, in the panels, in pages and in their frames.
//!
//! Pure, apart from the map in use, which all windows share.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use serde::Serialize;
use serde_json::{Value, json};

use crate::i18n;
use crate::ipc::Shortcut;
use crate::platform::{MAC_KEYS, PICTURE_IN_PICTURE};

/// What the person changed: the name of a command and its new keys, or nothing for none at all.
pub type Changes = BTreeMap<String, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A capital letter, a digit or one of the signs of [`NAMED`], as printed on the key.
    Char(char),
    F(u8),
    Tab,
    PageUp,
    PageDown,
    Home,
    End,
    Insert,
    Delete,
    Left,
    Right,
    Up,
    Down,
}

/// The keys that have a name in the settings file.
const NAMED: [(&str, Key); 22] = [
    ("Plus", Key::Char('+')),
    ("Minus", Key::Char('-')),
    ("Comma", Key::Char(',')),
    ("Period", Key::Char('.')),
    ("Slash", Key::Char('/')),
    ("Backslash", Key::Char('\\')),
    ("Semicolon", Key::Char(';')),
    ("Quote", Key::Char('\'')),
    ("Backquote", Key::Char('`')),
    ("BracketLeft", Key::Char('[')),
    ("BracketRight", Key::Char(']')),
    ("Tab", Key::Tab),
    ("PageUp", Key::PageUp),
    ("PageDown", Key::PageDown),
    ("Home", Key::Home),
    ("End", Key::End),
    ("Insert", Key::Insert),
    ("Delete", Key::Delete),
    ("Left", Key::Left),
    ("Right", Key::Right),
    ("Up", Key::Up),
    ("Down", Key::Down),
];

impl Key {
    /// The key with this letter, digit or sign on it.
    pub fn of_char(c: char) -> Option<Self> {
        let c = if c == '=' { '+' } else { c.to_ascii_uppercase() };
        let key = Self::Char(c);
        (c.is_ascii_uppercase() || c.is_ascii_digit() || NAMED.iter().any(|(_, named)| *named == key)).then_some(key)
    }

    /// The key that writes `plain` when it is alone, and `us` on an American keyboard. The second one
    /// counts for the row of digits, which writes signs on some keyboards (French, Czech), and for
    /// alphabets without these letters (Russian, Greek).
    pub fn on_layout(plain: Option<char>, us: Option<char>) -> Option<Self> {
        let of_another_alphabet = |c: char| c.is_alphabetic() && c > '\u{24f}';
        match (plain, us) {
            (Some('-'), _) => Some(Self::Char('-')),
            (_, Some(digit)) if digit.is_ascii_digit() => Some(Self::Char(digit)),
            (Some(c), Some(us)) if of_another_alphabet(c) => Self::of_char(us),
            (Some(c), _) => Self::of_char(c),
            (None, _) => None,
        }
    }

    fn named(name: &str) -> Option<Self> {
        if let Some((_, key)) = NAMED.iter().find(|(n, _)| *n == name) {
            return Some(*key);
        }
        if let Some(number) = name.strip_prefix('F').and_then(|n| n.parse().ok()) {
            return (1..=24).contains(&number).then_some(Self::F(number));
        }
        let mut chars = name.chars();
        let only = chars.next().filter(|c| c.is_ascii_alphanumeric())?;
        chars.next().is_none().then(|| Self::Char(only.to_ascii_uppercase()))
    }
}

/// Keys that are down together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Combo {
    /// Ctrl, or Cmd on macOS.
    main: bool,
    /// Ctrl on macOS.
    control: bool,
    /// Alt, or Option on macOS.
    alt: bool,
    shift: bool,
    key: Key,
}

/// Why a command can't have these keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Refusal {
    /// Alone, or with Shift, the key writes.
    Writes,
    /// They edit a text, or belong to the system.
    Reserved,
}

impl Combo {
    pub fn new(main: bool, control: bool, alt: bool, shift: bool, key: Key) -> Self {
        // "+" needs Shift on many keyboards.
        let shift = shift && !matches!(key, Key::Char('+' | '-'));
        Self { main, control, alt, shift, key }
    }

    /// `Mod+Shift+T`, where `Mod` is Ctrl, or Cmd on macOS.
    fn parse(text: &str, mac: bool) -> Option<Self> {
        let (held, key) = text.rsplit_once('+').unwrap_or(("", text));
        let (mut main, mut control, mut alt, mut shift) = (false, false, false, false);
        for name in held.split('+').filter(|name| !name.is_empty()) {
            match name {
                "Mod" => main = true,
                "Ctrl" if mac => control = true,
                "Ctrl" => main = true,
                "Alt" => alt = true,
                "Shift" => shift = true,
                _ => return None,
            }
        }
        Some(Self::new(main, control, alt, shift, Key::named(key)?))
    }

    pub fn refusal(self) -> Option<Refusal> {
        self.refusal_on(MAC_KEYS)
    }

    fn refusal_on(self, mac: bool) -> Option<Refusal> {
        let Self { main, control, alt, shift, key } = self;
        let letter = |letters: &str| matches!(key, Key::Char(c) if letters.contains(c));
        let moves = matches!(
            key,
            Key::Left | Key::Right | Key::Up | Key::Down | Key::Home | Key::End | Key::Insert | Key::Delete
        );
        // Option writes letters of its own on macOS.
        let writes = !main && !control && (!alt || mac) && !matches!(key, Key::F(_));
        if writes && !(alt && moves) {
            return Some(Refusal::Writes);
        }
        let only_main = main && !control && !alt;
        let edits = only_main && (moves || letter("VZ") || !shift && (letter("ACX") || !mac && letter("Y")));
        let of_the_system = if mac {
            only_main && (key == Key::Tab || !shift && letter("HMQ"))
                || control && !main && matches!(key, Key::Char('A'..='Z'))
                || alt && !main && moves
        } else {
            alt && !main && matches!(key, Key::Tab | Key::F(4))
        };
        (edits || of_the_system).then_some(Refusal::Reserved)
    }

    /// As menus write it: `Ctrl+Shift+T`, or `⇧⌘T` on macOS.
    pub fn label(self, lang: &str) -> String {
        self.label_on(lang, MAC_KEYS)
    }

    fn label_on(self, lang: &str, mac: bool) -> String {
        let key = match self.key {
            Key::Char(c) => c.to_string(),
            Key::F(number) => format!("F{number}"),
            Key::Tab => "Tab".into(),
            Key::Left => "←".into(),
            Key::Right => "→".into(),
            Key::Up => "↑".into(),
            Key::Down => "↓".into(),
            Key::PageUp => i18n::t(lang, "keys.pageUp"),
            Key::PageDown => i18n::t(lang, "keys.pageDown"),
            Key::Home => i18n::t(lang, "keys.home"),
            Key::End => i18n::t(lang, "keys.end"),
            Key::Insert => i18n::t(lang, "keys.insert"),
            Key::Delete => i18n::t(lang, "keys.delete"),
        };
        let held = [self.control, self.alt, self.shift, self.main];
        if mac {
            let signs: String = held.iter().zip(['⌃', '⌥', '⇧', '⌘']).filter(|(on, _)| **on).map(|(_, c)| c).collect();
            return signs + &key;
        }
        let mut label = String::new();
        for (on, name) in [(self.main, "Ctrl"), (self.alt, "Alt"), (self.shift, &*i18n::t(lang, "keys.shift"))] {
            if on {
                label = label + name + "+";
            }
        }
        label + &key
    }
}

/// As in the settings file.
impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in [(self.main, "Mod+"), (self.control, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+")] {
            if on {
                f.write_str(name)?;
            }
        }
        match self.key {
            Key::F(number) => write!(f, "F{number}"),
            key => match NAMED.iter().find(|(_, named)| *named == key) {
                Some((name, _)) => f.write_str(name),
                None => match key {
                    Key::Char(c) => write!(f, "{c}"),
                    _ => Ok(()),
                },
            },
        }
    }
}

/// Every command that keys can give, with the usual ones on Windows and Linux, and on macOS where they
/// are others. Menus and Settings show the first ones.
const COMMANDS: &[(Shortcut, &str, Option<&str>)] = &[
    (Shortcut::NewTab, "Mod+T", None),
    (Shortcut::CloseTab, "Mod+W", None),
    (Shortcut::ReopenClosedTab, "Mod+Shift+T", None),
    (Shortcut::DuplicateTab, "", None),
    (Shortcut::PinTab, "", None),
    (Shortcut::MuteTab, "", None),
    (Shortcut::SleepTab, "", None),
    (Shortcut::NextTab, "Ctrl+Tab Ctrl+PageDown", None),
    (Shortcut::PreviousTab, "Ctrl+Shift+Tab Ctrl+PageUp", None),
    (Shortcut::Tab1, "Mod+1", None),
    (Shortcut::Tab2, "Mod+2", None),
    (Shortcut::Tab3, "Mod+3", None),
    (Shortcut::Tab4, "Mod+4", None),
    (Shortcut::Tab5, "Mod+5", None),
    (Shortcut::Tab6, "Mod+6", None),
    (Shortcut::Tab7, "Mod+7", None),
    (Shortcut::Tab8, "Mod+8", None),
    (Shortcut::LastTab, "Mod+9", None),
    (Shortcut::TabSearch, "Mod+Shift+A", None),
    (Shortcut::NewWindow, "Mod+N", None),
    (Shortcut::NewPrivateWindow, "Mod+Shift+N", None),
    (Shortcut::CloseWindow, "", None),
    (Shortcut::ToggleFullscreen, "F11", Some("Ctrl+Mod+F F11")),
    (Shortcut::ToggleSplit, "Mod+Alt+S Alt+Shift+S", Some("Mod+Alt+S")),
    (Shortcut::ToggleSidebar, "Mod+B", None),
    (Shortcut::ToggleBookmarksBar, "Mod+Shift+B", None),
    (Shortcut::Back, "Alt+Left", Some("Mod+BracketLeft")),
    (Shortcut::Forward, "Alt+Right", Some("Mod+BracketRight")),
    (Shortcut::Reload, "Mod+R F5 Mod+F5 Shift+F5", None),
    (Shortcut::Home, "Alt+Home", Some("Mod+Shift+H")),
    (Shortcut::FocusAddressBar, "Mod+L F6", None),
    (Shortcut::Find, "Mod+F F3 Mod+F3 Shift+F3", None),
    (Shortcut::BookmarkPage, "Mod+D", None),
    (Shortcut::Print, "Mod+P", None),
    (Shortcut::CapturePage, "", None),
    (Shortcut::PictureInPicture, if PICTURE_IN_PICTURE { "Alt+P" } else { "" }, Some("")),
    (Shortcut::ZoomIn, "Mod+Plus", None),
    (Shortcut::ZoomOut, "Mod+Minus", None),
    (Shortcut::ZoomReset, "Mod+0", None),
    (Shortcut::OpenBookmarks, "Mod+Shift+O", None),
    (Shortcut::OpenHistory, "Mod+H", Some("Mod+Y")),
    (Shortcut::OpenDownloads, "Mod+J", Some("Mod+Shift+J")),
    (Shortcut::OpenStats, "", None),
    (Shortcut::OpenPasswords, "", None),
    (Shortcut::OpenTimeMachine, "", None),
    (Shortcut::OpenWorkspaces, "", None),
    (Shortcut::OpenProfiles, "", None),
    (Shortcut::SaveSnapshot, "", None),
    // Chrome's and Edge's. On macOS Option writes letters, and the menu bar is there.
    (Shortcut::OpenMenu, "Alt+F", Some("")),
    (Shortcut::OpenSettings, "Mod+Comma", None),
    (Shortcut::SearchSettings, "", None),
];

/// The usual keys of a command, the main ones first.
fn usual(command: Shortcut, mac: bool) -> impl Iterator<Item = Combo> {
    let row = COMMANDS.iter().find(|(c, ..)| *c == command);
    let keys = row.map_or("", |&(_, keys, on_mac)| on_mac.filter(|_| mac).unwrap_or(keys));
    keys.split_ascii_whitespace().filter_map(move |text| Combo::parse(text, mac))
}

/// A command that an extension declares. Its name is `ext:<id>:<command>`, as in the settings file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtensionKeys {
    pub name: String,
    /// What it says of itself, and what its extension is called.
    pub label: String,
    pub extension: String,
    /// The keys that it asks for, as Chrome writes them, or none.
    pub suggested: String,
}

/// Whether a name of the settings file is of a command of an extension.
fn of_extension(name: &str) -> bool {
    name.strip_prefix("ext:").is_some_and(|rest| rest.split_once(':').is_some_and(|(id, c)| !id.is_empty() && !c.is_empty()))
}

/// The keys that an extension asks for, when they are keys that a command may have.
fn suggested(text: &str, mac: bool) -> Option<Combo> {
    Combo::parse(text, mac).filter(|combo| combo.refusal_on(mac).is_none())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Bound {
    Command(Shortcut),
    Extension(Arc<str>),
}

/// What each combination does. The first one of a command is its main one.
struct Keymap(Vec<(Combo, Bound)>);

impl Keymap {
    /// The keys that the person chose, then the usual ones that are still free, then those that
    /// extensions ask for and nothing else has.
    fn new(changes: &Changes, extensions: &[ExtensionKeys], mac: bool) -> Self {
        let mut map = Self(Vec::new());
        for (name, text) in changes {
            let bound = Shortcut::named(name)
                .map(Bound::Command)
                .or_else(|| extensions.iter().find(|e| e.name == *name).map(|e| Bound::Extension(e.name.as_str().into())));
            if let (Some(bound), Some(combo)) = (bound, Combo::parse(text, mac)) {
                map.add(combo, bound);
            }
        }
        for &(command, ..) in COMMANDS {
            let add = |combo| map.add(combo, Bound::Command(command));
            match changes.get(&command.name()).map(String::as_str) {
                None => usual(command, mac).for_each(add),
                Some("") => {}
                Some(_) => usual(command, mac).skip(1).for_each(add),
            }
        }
        for extension in extensions.iter().filter(|e| !changes.contains_key(&e.name)) {
            if let Some(combo) = suggested(&extension.suggested, mac) {
                map.add(combo, Bound::Extension(extension.name.as_str().into()));
            }
        }
        map
    }

    fn add(&mut self, combo: Combo, bound: Bound) {
        if self.bound(combo).is_none() {
            self.0.push((combo, bound));
        }
    }

    fn bound(&self, combo: Combo) -> Option<&Bound> {
        self.0.iter().find(|(c, _)| *c == combo).map(|(_, bound)| bound)
    }

    fn command(&self, combo: Combo) -> Option<Shortcut> {
        match self.bound(combo) {
            Some(Bound::Command(command)) => Some(*command),
            _ => None,
        }
    }

    fn keys_of(&self, command: Shortcut) -> impl Iterator<Item = Combo> {
        self.keys_bound(Bound::Command(command))
    }

    fn keys_bound(&self, bound: Bound) -> impl Iterator<Item = Combo> {
        self.0.iter().filter(move |(_, b)| *b == bound).map(|&(combo, _)| combo)
    }
}

/// Keeps what this version knows, each combination once and written in one way.
pub fn tidy(changes: &mut Changes) {
    tidy_on(changes, MAC_KEYS);
}

fn tidy_on(changes: &mut Changes, mac: bool) {
    let mut taken = Vec::new();
    // WKWebView can't mute a page.
    let exists = |c: &Shortcut| {
        COMMANDS.iter().any(|(known, ..)| known == c)
            && !(mac && *c == Shortcut::MuteTab)
            && (PICTURE_IN_PICTURE || *c != Shortcut::PictureInPicture)
    };
    changes.retain(|name, text| {
        let command = Shortcut::named(name).filter(exists);
        // Which extensions there are isn't known here. An empty value takes their keys away.
        if command.is_none() && !of_extension(name) {
            return false;
        }
        let main = command.and_then(|command| usual(command, mac).next());
        if text.is_empty() {
            return main.is_some() || of_extension(name);
        }
        let Some(combo) = Combo::parse(text, mac).filter(|c| c.refusal_on(mac).is_none() && !taken.contains(c)) else {
            return false;
        };
        taken.push(combo);
        *text = combo.to_string();
        main != Some(combo)
    });
}

static CURRENT: LazyLock<RwLock<Keymap>> = LazyLock::new(|| RwLock::new(Keymap::new(&Changes::new(), &[], MAC_KEYS)));
/// What the map is made of.
static CHOSEN: RwLock<(Changes, Vec<ExtensionKeys>)> = RwLock::new((Changes::new(), Vec::new()));
static RECORDING: AtomicBool = AtomicBool::new(false);
/// The window with the keyboard runs no extensions: their keys go to its pages.
static NO_EXTENSIONS: AtomicBool = AtomicBool::new(false);

fn choose(change: impl FnOnce(&mut (Changes, Vec<ExtensionKeys>))) {
    let mut chosen = CHOSEN.write().unwrap_or_else(PoisonError::into_inner);
    change(&mut chosen);
    *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = Keymap::new(&chosen.0, &chosen.1, MAC_KEYS);
}

/// From now on, in every window.
pub fn use_changes(changes: &Changes) {
    choose(|chosen| chosen.0 = changes.clone());
}

/// The commands of the extensions that are on.
pub fn use_extensions(extensions: Vec<ExtensionKeys>) {
    choose(|chosen| chosen.1 = extensions);
}

/// The window that has the keyboard now runs extensions, or doesn't.
pub fn extensions_here(run: bool) {
    NO_EXTENSIONS.store(!run, Ordering::Relaxed);
}

/// While Settings waits for the new keys of a command, they don't give another one.
pub fn record(on: bool) {
    RECORDING.store(on, Ordering::Relaxed);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pressed {
    Command(Shortcut),
    Recorded(Combo),
    /// A command of an extension, by its name.
    Extension(Arc<str>),
}

/// What these keys do in the browser. `None`: they go to the page.
pub fn pressed(combo: Combo) -> Option<Pressed> {
    if RECORDING.load(Ordering::Relaxed) {
        return (combo.refusal() != Some(Refusal::Writes)).then_some(Pressed::Recorded(combo));
    }
    match CURRENT.read().unwrap_or_else(PoisonError::into_inner).bound(combo)? {
        Bound::Command(command) => Some(Pressed::Command(*command)),
        Bound::Extension(name) => (!NO_EXTENSIONS.load(Ordering::Relaxed)).then(|| Pressed::Extension(name.clone())),
    }
}

pub fn command(combo: Combo) -> Option<Shortcut> {
    CURRENT.read().unwrap_or_else(PoisonError::into_inner).command(combo)
}

/// The main keys of a command as menus write them; empty when it has none.
pub fn label(command: Shortcut, lang: &str) -> String {
    let map = CURRENT.read().unwrap_or_else(PoisonError::into_inner);
    map.keys_of(command).next().map(|combo| combo.label(lang)).unwrap_or_default()
}

/// The keys that copy, paste and so on, which can't be changed.
pub fn editing(letter: char, lang: &str) -> String {
    Combo::new(true, false, false, false, Key::Char(letter)).label(lang)
}

/// The labels for the tooltips of the bar.
pub fn labels(lang: &str) -> Value {
    let labels = COMMANDS.iter().map(|&(command, ..)| (command.name(), Value::from(label(command, lang))));
    Value::Object(labels.filter(|(_, label)| label != "").collect())
}

/// For the list in Settings: the keys of each command, the main ones first, with their labels, and the
/// usual main ones.
pub fn list(lang: &str) -> Value {
    let map = CURRENT.read().unwrap_or_else(PoisonError::into_inner);
    let row = |keys: Vec<Combo>, usual: Option<Combo>| {
        json!({
            "keys": keys.iter().map(Combo::to_string).collect::<Vec<_>>(),
            "labels": keys.iter().map(|k| k.label(lang)).collect::<Vec<_>>(),
            "usual": usual.map(|k| k.to_string()).unwrap_or_default(),
            "usualLabel": usual.map(|k| k.label(lang)).unwrap_or_default(),
        })
    };
    let ours = COMMANDS.iter().map(|&(command, ..)| {
        (command.name(), row(map.keys_of(command).collect(), usual(command, MAC_KEYS).next()))
    });
    let mut rows: serde_json::Map<String, Value> = ours.collect();
    for extension in &CHOSEN.read().unwrap_or_else(PoisonError::into_inner).1 {
        let keys = map.keys_bound(Bound::Extension(extension.name.as_str().into())).collect();
        let asked = suggested(&extension.suggested, MAC_KEYS);
        let mut row = row(keys, asked);
        row["name"] = extension.label.as_str().into();
        row["extension"] = extension.extension.as_str().into();
        rows.insert(extension.name.clone(), row);
    }
    Value::Object(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changes(list: &[(&str, &str)]) -> Changes {
        list.iter().map(|(name, keys)| (name.to_string(), keys.to_string())).collect()
    }

    fn does(map: &Keymap, keys: &str, mac: bool) -> Option<Shortcut> {
        map.command(Combo::parse(keys, mac).unwrap())
    }

    fn main_of(map: &Keymap, command: Shortcut) -> String {
        map.keys_of(command).next().map(|c| c.to_string()).unwrap_or_default()
    }

    #[test]
    fn the_usual_keys_are_right_on_each_system() {
        for mac in [false, true] {
            let map = Keymap::new(&Changes::new(), &[], mac);
            let mut count = 0;
            for &(command, keys, on_mac) in COMMANDS {
                assert_eq!(Shortcut::named(&command.name()), Some(command));
                let keys = on_mac.filter(|_| mac).unwrap_or(keys);
                for text in keys.split(' ').filter(|text| !text.is_empty()) {
                    let combo = Combo::parse(text, mac).unwrap_or_else(|| panic!("{text}"));
                    assert_eq!(combo.refusal_on(mac), None, "{text}");
                    assert_eq!(map.command(combo), Some(command), "{text} is there twice");
                    assert_eq!(Combo::parse(&combo.to_string(), mac), Some(combo), "{text}");
                    count += 1;
                }
            }
            assert_eq!(count, map.0.len());
        }
        let map = Keymap::new(&Changes::new(), &[], false);
        assert_eq!(does(&map, "Ctrl+Shift+Tab", false), Some(Shortcut::PreviousTab));
        assert_eq!(does(&map, "Alt+Shift+S", false), Some(Shortcut::ToggleSplit));
        assert_eq!(does(&map, "Shift+F6", false), None);
        assert_eq!(does(&map, "Ctrl+N", false), Some(Shortcut::NewWindow));
        assert_eq!(does(&map, "Ctrl+Shift+N", false), Some(Shortcut::NewPrivateWindow));
        let map = Keymap::new(&Changes::new(), &[], true);
        assert_eq!(does(&map, "Ctrl+Tab", true), Some(Shortcut::NextTab));
        assert_eq!(does(&map, "Mod+Y", true), Some(Shortcut::OpenHistory));
        assert_eq!((does(&map, "Mod+N", true), does(&map, "Ctrl+N", true)), (Some(Shortcut::NewWindow), None));
        assert_eq!(does(&map, "Alt+Left", true), None, "moves a word back in a text");
    }

    #[test]
    fn a_page_can_only_be_muted_where_the_engine_can() {
        for mac in [false, true] {
            let mut chosen = changes(&[("mute-tab", "Mod+Shift+M")]);
            tidy_on(&mut chosen, mac);
            assert_eq!(chosen.is_empty(), mac);
        }
    }

    #[test]
    fn a_change_takes_its_keys_from_the_command_that_had_them() {
        let map = Keymap::new(&changes(&[("home", "Mod+R"), ("new-tab", "Mod+Alt+T"), ("reopen-closed-tab", "")]), &[], false);
        assert_eq!(does(&map, "Mod+R", false), Some(Shortcut::Home));
        assert_eq!(does(&map, "Alt+Home", false), None);
        assert_eq!(main_of(&map, Shortcut::Reload), "F5", "the next of its own");
        assert_eq!(does(&map, "Mod+T", false), None);
        assert_eq!(main_of(&map, Shortcut::NewTab), "Mod+Alt+T");
        assert_eq!(main_of(&map, Shortcut::ReopenClosedTab), "");
        // The other ones of a command stay, unless it should have none.
        let map = Keymap::new(&changes(&[("reload", "Mod+Shift+R"), ("find", "")]), &[], false);
        assert_eq!(map.keys_of(Shortcut::Reload).map(|c| c.to_string()).collect::<Vec<_>>()[..2], ["Mod+Shift+R", "F5"]);
        assert_eq!(does(&map, "F3", false), None);
    }

    #[test]
    fn what_a_file_says_is_checked() {
        let mut found = changes(&[
            ("back", "Alt+Left"),
            ("close-tab", "Mod+Shift+K"),
            ("duplicate-tab", "Shift+Mod+K"),
            ("escape", "Mod+E"),
            ("find", ""),
            ("home", "Mod+C"),
            ("mute-tab", "M"),
            ("new-tab", "Mod+Nothing"),
            ("pin-tab", ""),
            ("print", "Shift+Mod+Plus"),
            ("reload", "Ctrl+Alt+f12"),
            ("sleep-tab", "Ctrl+Alt+F12"),
            ("time-travel", "Mod+E"),
        ]);
        tidy_on(&mut found, false);
        let kept = [("close-tab", "Mod+Shift+K"), ("find", ""), ("print", "Mod+Plus"), ("sleep-tab", "Mod+Alt+F12")];
        assert_eq!(found, changes(&kept));
        let before = found.clone();
        tidy_on(&mut found, false);
        assert_eq!(found, before);
    }

    #[test]
    fn typing_and_the_system_keep_their_keys() {
        let refusal = |keys: &str, mac| Combo::parse(keys, mac).unwrap().refusal_on(mac);
        for keys in ["A", "Shift+A", "7", "Home", "Shift+Insert", "Tab"] {
            assert_eq!([refusal(keys, false), refusal(keys, true)], [Some(Refusal::Writes); 2], "{keys}");
        }
        for keys in ["Mod+C", "Mod+V", "Mod+Shift+V", "Mod+Shift+Z", "Mod+Left", "Mod+Shift+End", "Mod+Insert"] {
            assert_eq!([refusal(keys, false), refusal(keys, true)], [Some(Refusal::Reserved); 2], "{keys}");
        }
        for keys in ["F7", "Shift+F2", "Mod+Shift+C", "Mod+Alt+A", "Mod+Slash", "Mod+Alt+Down"] {
            assert_eq!([refusal(keys, false), refusal(keys, true)], [None; 2], "{keys}");
        }
        for (keys, others, mac) in [
            ("Alt+K", None, Some(Refusal::Writes)),
            ("Alt+Up", None, Some(Refusal::Reserved)),
            ("Alt+F4", Some(Refusal::Reserved), None),
            ("Mod+Y", Some(Refusal::Reserved), None),
            ("Mod+Q", None, Some(Refusal::Reserved)),
            ("Mod+Tab", None, Some(Refusal::Reserved)),
        ] {
            assert_eq!([refusal(keys, false), refusal(keys, true)], [others, mac], "{keys}");
        }
        assert_eq!(refusal("Ctrl+K", true), Some(Refusal::Reserved), "erases to the end of the line");
    }

    #[test]
    fn labels_are_those_of_the_keyboard() {
        let label = |keys: &str, lang: &str, mac| Combo::parse(keys, mac).unwrap().label_on(lang, mac);
        assert_eq!(label("Mod+Shift+T", "en", false), "Ctrl+Shift+T");
        assert_eq!(label("Mod+Shift+T", "fr", false), "Ctrl+Maj+T");
        assert_eq!(label("Mod+Alt+Plus", "en", false), "Ctrl+Alt++");
        assert_eq!(label("Alt+Left", "ru", false), "Alt+←");
        assert_eq!(label("Mod+Shift+T", "fr", true), "⇧⌘T");
        assert_eq!(label("Ctrl+Mod+F", "en", true), "⌃⌘F");
        assert_eq!(label("Shift+F11", "pt-BR", false), "Shift+F11");
        for (lang, _) in crate::i18n::available_languages() {
            for (name, _) in NAMED {
                let text = label(&format!("Mod+{name}"), lang, false);
                assert!(!text.contains("keys."), "{lang}: {text}");
            }
        }
    }

    #[test]
    fn a_key_is_the_one_of_the_layout() {
        let key = |plain, us| Key::on_layout(Some(plain), Some(us));
        for (name, plain, us, expected) in [
            ("American", 't', 't', Some('T')),
            ("American", '=', '=', Some('+')),
            ("French, where A is on Q", 'a', 'q', Some('A')),
            ("French, 4", '\'', '4', Some('4')),
            ("French, the minus on 6", '-', '6', Some('-')),
            ("Czech, 1", '+', '1', Some('1')),
            ("German", 'ü', '[', None),
            ("German, the minus", '-', '/', Some('-')),
            ("Russian", 'е', 't', Some('T')),
            ("Russian, comma", 'б', ',', Some(',')),
            ("Greek", 'ς', 'w', Some('W')),
            ("Hebrew", 'א', 't', Some('T')),
        ] {
            assert_eq!(key(plain, us), expected.map(Key::Char), "{name}");
        }
        assert_eq!(Key::on_layout(None, Some('`')), None, "it waits for the letter below the accent");
    }

    #[test]
    fn while_settings_waits_the_keys_give_no_command() {
        let new_tab = Combo::parse("Mod+T", MAC_KEYS).unwrap();
        let letter = Combo::parse("T", MAC_KEYS).unwrap();
        assert_eq!(pressed(new_tab), Some(Pressed::Command(Shortcut::NewTab)));
        record(true);
        assert_eq!((pressed(new_tab), pressed(letter)), (Some(Pressed::Recorded(new_tab)), None));
        record(false);
        assert_eq!(pressed(letter), None);
        assert!(!label(Shortcut::NewTab, "en").is_empty());
        assert_eq!(label(Shortcut::SleepTab, "en"), "");
        assert_eq!(list("en")["new-tab"]["keys"], json!(["Mod+T"]));
        assert!(labels("en").get("sleep-tab").is_none());
    }

    /// The rows are in the page, so that the search of Settings finds them.
    #[test]
    fn settings_lists_every_command() {
        let page = include_str!("../ui/pages/settings.html");
        let mut rows: Vec<&str> = page.split("data-command=\"").skip(1).filter_map(|t| t.split('"').next()).collect();
        rows.sort_unstable();
        // One row for all the numbers.
        let numbers = |name: &String| !matches!(&**name, "tab-2" | "tab-3" | "tab-4" | "tab-5" | "tab-6" | "tab-7" | "tab-8");
        let mut names: Vec<String> = COMMANDS.iter().map(|(c, ..)| c.name()).filter(numbers).collect();
        names.sort_unstable();
        assert_eq!(rows, names);
    }

    #[test]
    fn keys_of_extensions_come_after_ours_and_the_person_changes_them() {
        let one = |name: &str, suggested: &str| ExtensionKeys {
            name: format!("ext:abc:{name}"),
            label: name.into(),
            extension: "Probe".into(),
            suggested: suggested.into(),
        };
        // The first asks for what a new tab has, the last for keys that write.
        let extensions = [one("taken", "Ctrl+T"), one("free", "Alt+Shift+K"), one("writes", "Shift+K")];
        let bound = |map: &Keymap, keys: &str| map.bound(Combo::parse(keys, false).unwrap()).cloned();
        let extension = |name: &str| Some(Bound::Extension(format!("ext:abc:{name}").into()));

        let map = Keymap::new(&Changes::new(), &extensions, false);
        assert_eq!(bound(&map, "Mod+T"), Some(Bound::Command(Shortcut::NewTab)));
        assert_eq!(bound(&map, "Alt+Shift+K"), extension("free"));
        assert_eq!(bound(&map, "Shift+K"), None);

        // The person gives the keys of a new tab to the extension, and takes those of the other away.
        let chosen = changes(&[("ext:abc:taken", "Mod+T"), ("ext:abc:free", "")]);
        let map = Keymap::new(&chosen, &extensions, false);
        assert_eq!(bound(&map, "Mod+T"), extension("taken"));
        assert_eq!(bound(&map, "Alt+Shift+K"), None);

        // Kept in the settings file also while nobody knows which extensions there are.
        let mut found = changes(&[("ext:abc:free", ""), ("ext:abc:taken", "Ctrl+Shift+Y"), ("ext:abc", "Mod+J")]);
        tidy_on(&mut found, false);
        assert_eq!(found, changes(&[("ext:abc:free", ""), ("ext:abc:taken", "Mod+Shift+Y")]));
    }
}
