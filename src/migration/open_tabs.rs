//! The tabs that are open in another browser, or were when it closed. Only addresses of websites, their
//! titles and which ones are pinned; never what was typed, and no private window: no browser writes those.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{MAX_JSON_BYTES, is_http_url};
use crate::config::{Session, SessionTab};

/// Tabs of one import. Far more than anybody looks at, and a damaged file can't fill the memory.
const MOST_TABS: usize = 5_000;
/// Letters of a title.
const TITLE_LIMIT: usize = 300;
const LONGEST_ADDRESS: usize = 16 * 1024;

struct Tab {
    url: String,
    title: String,
    pinned: bool,
    active: bool,
}

/// The tabs of all windows one after the other, pinned ones first, as in a window of ours.
fn session(mut tabs: Vec<Tab>) -> Session {
    tabs.retain(|t| is_http_url(&t.url) && t.url.len() <= LONGEST_ADDRESS);
    tabs.truncate(MOST_TABS);
    tabs.sort_by_key(|t| !t.pinned);
    Session {
        active_index: tabs.iter().position(|t| t.active).unwrap_or_default(),
        tabs: tabs
            .into_iter()
            .map(|t| SessionTab {
                title: t.title.chars().take(TITLE_LIMIT).collect(),
                url: t.url,
                pinned: t.pinned,
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    }
}

fn read(file: &Path) -> Result<Vec<u8>, String> {
    let size = fs::metadata(file).map_err(|e| e.to_string())?.len();
    if size > MAX_JSON_BYTES {
        return Err(format!("the session has {size} bytes"));
    }
    fs::read(file).map_err(|e| e.to_string())
}

/// The browser wrote them so that only itself can read them.
pub(super) const LOCKED: &str = "the session is encrypted";

/// `Session_<when>` with the latest time in a folder of Chromium.
fn latest(folder: &Path) -> Option<(u64, PathBuf)> {
    let files = fs::read_dir(folder).ok()?.flatten().filter_map(|entry| {
        let when = entry.file_name().to_str()?.strip_prefix("Session_")?.parse().ok()?;
        Some((when, entry.path()))
    });
    files.max_by_key(|(when, _)| *when)
}

pub(super) fn of_chromium(profile: &Path) -> Result<Session, String> {
    // Microseconds. A browser that writes both makes them in the same moment.
    const TOGETHER: u64 = 60_000_000;
    let locked = latest(&profile.join("Sessions_Encrypted")).map_or(0, |(when, _)| when);
    let file = match latest(&profile.join("Sessions")) {
        // Tabs from before it kept them for itself would pass for the open ones.
        Some((when, _)) if locked > when.saturating_add(TOGETHER) => return Err(LOCKED.into()),
        Some((_, file)) => file,
        None if locked > 0 => return Err(LOCKED.into()),
        // A profile that was never open has none.
        None => match profile.join("Current Session") {
            old if old.is_file() => old,
            _ => return Ok(Session::default()),
        },
    };
    tabs_of_commands(&read(&file)?).map(session)
}

#[derive(Default)]
struct ChromiumTab {
    window: i32,
    place: i32,
    pages: BTreeMap<i32, (String, String)>,
    page: i32,
    pinned: bool,
}

/// Reads numbers and texts as Chromium packs them.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn number(&mut self) -> Option<i32> {
        let (first, rest) = self.0.split_first_chunk::<4>()?;
        self.0 = rest;
        Some(i32::from_le_bytes(*first))
    }

    /// Texts are filled up to four bytes. The last one of a command may not be.
    fn bytes(&mut self, count: usize) -> Option<&[u8]> {
        let text = self.0.get(..count)?;
        self.0 = self.0.get(count.next_multiple_of(4)..).unwrap_or_default();
        Some(text)
    }

    fn text(&mut self) -> Option<String> {
        let count = usize::try_from(self.number()?).ok()?;
        Some(String::from_utf8_lossy(self.bytes(count)?).into_owned())
    }

    fn wide_text(&mut self) -> Option<String> {
        let count = usize::try_from(self.number()?).ok()?.checked_mul(2)?;
        let units: Vec<u16> = self.bytes(count)?.as_chunks().0.iter().map(|two| u16::from_le_bytes(*two)).collect();
        Some(String::from_utf16_lossy(&units))
    }
}

/// The file is a list of what happened to the windows and tabs. What is left at its end is open. A command
/// that isn't known, or is cut off because the browser is writing, counts for nothing.
fn tabs_of_commands(file: &[u8]) -> Result<Vec<Tab>, String> {
    let mut rest = match file.split_first_chunk::<8>() {
        Some(([b'S', b'N', b'S', b'S', 1 | 3, 0, 0, 0], rest)) => rest,
        _ => return Err("the session has a form that isn't known".into()),
    };
    let mut tabs: HashMap<i32, ChromiumTab> = HashMap::new();
    // The place of the tab in front, and whether it is a window with tabs (not a popup or an app).
    let mut windows: BTreeMap<i32, (i32, bool)> = BTreeMap::new();
    while let Some((size, after)) = rest.split_first_chunk::<2>() {
        let Some((command, after)) = after.split_at_checked(usize::from(u16::from_le_bytes(*size))) else { break };
        rest = after;
        if let Some((&kind, body)) = command.split_first() {
            run_command(kind, &mut Reader(body), &mut tabs, &mut windows);
        }
    }
    let order: Vec<i32> = windows.keys().copied().collect();
    let mut open: Vec<ChromiumTab> =
        tabs.into_values().filter(|t| windows.get(&t.window).is_some_and(|&(_, normal)| normal)).collect();
    open.sort_by_key(|t| (order.iter().position(|&w| w == t.window), t.place));
    let mut nth = (0, 0);
    Ok(open
        .into_iter()
        .filter_map(|mut tab| {
            nth = if nth.0 == tab.window { (tab.window, nth.1 + 1) } else { (tab.window, 0) };
            let active = windows.get(&tab.window).is_some_and(|&(front, _)| front == nth.1);
            let (url, title) = tab.pages.remove(&tab.page).or_else(|| tab.pages.pop_last().map(|(_, page)| page))?;
            Some(Tab { url, title, pinned: tab.pinned, active })
        })
        .collect())
}

fn run_command(
    kind: u8,
    body: &mut Reader,
    tabs: &mut HashMap<i32, ChromiumTab>,
    windows: &mut BTreeMap<i32, (i32, bool)>,
) -> Option<()> {
    // The size of the packed part comes first where there are texts.
    if kind == 6 {
        body.number()?;
    }
    let id = body.number()?;
    match kind {
        0 => {
            windows.entry(id).or_insert((0, true));
            tabs.entry(body.number()?).or_default().window = id;
        }
        2 => tabs.entry(id).or_default().place = body.number()?,
        // The pages after this one are gone: the person went back and on to another.
        5 => drop(tabs.get_mut(&id)?.pages.split_off(&body.number()?)),
        6 => {
            let (place, url, title) = (body.number()?, body.text()?, body.wide_text().unwrap_or_default());
            tabs.entry(id).or_default().pages.insert(place, (url, title));
        }
        7 => tabs.entry(id).or_default().page = body.number()?,
        8 => windows.entry(id).or_insert((0, true)).0 = body.number()?,
        9 => windows.entry(id).or_insert((0, true)).1 = body.number()? == 0,
        11 => forget_pages(tabs.get_mut(&id)?, 0, body.number()?),
        12 => tabs.entry(id).or_default().pinned = body.0.first() == Some(&1),
        16 => drop(tabs.remove(&id)),
        17 => {
            windows.remove(&id);
            tabs.retain(|_, tab| tab.window != id);
        }
        24 => forget_pages(tabs.get_mut(&id)?, body.number()?, body.number()?),
        _ => {}
    }
    Some(())
}

/// `count` pages from `first` on are out of the list of a tab, and those after them move up.
fn forget_pages(tab: &mut ChromiumTab, first: i32, count: i32) {
    let Some(end) = first.checked_add(count).filter(|_| first >= 0 && count > 0) else { return };
    let after = tab.pages.split_off(&end);
    tab.pages.split_off(&first);
    tab.pages.extend(after.into_iter().map(|(place, page)| (place - count, page)));
    if tab.page >= end {
        tab.page -= count;
    } else if tab.page >= first {
        tab.page = (first - 1).max(0);
    }
}

pub(super) fn of_gecko(profile: &Path) -> Result<Session, String> {
    // The first is there while the browser is closed, the second while it runs.
    let files = ["sessionstore.jsonlz4", "sessionstore-backups/recovery.jsonlz4"];
    let Some(file) = files.iter().map(|name| profile.join(name)).find(|file| file.is_file()) else {
        return Ok(Session::default());
    };
    let text = unpack_mozlz4(&read(&file)?).ok_or("the session is damaged")?;
    let state: GeckoState = serde_json::from_slice(&text).map_err(|e| e.to_string())?;
    let windows = state.windows.into_iter().filter(|w| !w.is_private && !w.is_popup);
    Ok(session(
        windows
            .flat_map(|w| {
                w.tabs.into_iter().enumerate().filter_map(move |(n, mut tab)| {
                    // Both count from 1.
                    let at = tab.index.unwrap_or(tab.entries.len()).clamp(1, tab.entries.len().max(1)) - 1;
                    let page = (at < tab.entries.len()).then(|| tab.entries.swap_remove(at))?;
                    Some(Tab { url: page.url, title: page.title, pinned: tab.pinned, active: w.selected == n + 1 })
                })
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
struct GeckoState {
    windows: Vec<GeckoWindow>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct GeckoWindow {
    tabs: Vec<GeckoTab>,
    selected: usize,
    is_private: bool,
    is_popup: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct GeckoTab {
    entries: Vec<GeckoPage>,
    index: Option<usize>,
    pinned: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct GeckoPage {
    url: String,
    title: String,
}

/// The form in which Firefox packs its files: a mark, the size, and one block of LZ4.
fn unpack_mozlz4(file: &[u8]) -> Option<Vec<u8>> {
    let (size, mut block) = file.strip_prefix(b"mozLz40\0")?.split_first_chunk::<4>()?;
    let size = u32::from_le_bytes(*size) as usize;
    if size as u64 > MAX_JSON_BYTES {
        return None;
    }
    let mut out = Vec::with_capacity(size);
    // 15 means that the next bytes belong to the number too, up to the first one that isn't 255.
    let length = |from: &mut &[u8], short: u8| {
        let mut total = usize::from(short);
        let mut last = if short == 15 { 255 } else { 0 };
        while last == 255 {
            let (&more, rest) = from.split_first()?;
            (total, last, *from) = (total + usize::from(more), more, rest);
        }
        Some(total)
    };
    while let Some((&token, rest)) = block.split_first() {
        block = rest;
        let (new, rest) = length(&mut block, token >> 4).and_then(|count| block.split_at_checked(count))?;
        out.extend_from_slice(new);
        let Some((back, rest)) = rest.split_first_chunk::<2>() else { break };
        block = rest;
        let count = length(&mut block, token & 15)? + 4;
        let start = out.len().checked_sub(usize::from(u16::from_le_bytes(*back))).filter(|&at| at < out.len())?;
        if out.len() + count > size {
            return None;
        }
        // What it repeats may begin in what it is writing: byte by byte.
        for at in start..start + count {
            out.push(out[at]);
        }
    }
    (out.len() == size).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file of commands: what a browser writes while its person uses it.
    fn file(commands: &[(u8, Vec<u8>)]) -> Vec<u8> {
        let mut out = b"SNSS\x03\0\0\0".to_vec();
        for (kind, body) in commands {
            out.extend((body.len() as u16 + 1).to_le_bytes());
            out.push(*kind);
            out.extend(body);
        }
        out
    }

    fn numbers(all: &[i32]) -> Vec<u8> {
        all.iter().flat_map(|n| n.to_le_bytes()).collect()
    }

    fn page(tab: i32, place: i32, url: &str, title: &str) -> (u8, Vec<u8>) {
        let mut body = numbers(&[0, tab, place, url.len() as i32]);
        body.extend(url.as_bytes());
        body.resize(body.len().next_multiple_of(4), 0);
        let title: Vec<u16> = title.encode_utf16().collect();
        body.extend(numbers(&[title.len() as i32]));
        body.extend(title.iter().flat_map(|unit| unit.to_le_bytes()));
        body.resize(body.len().next_multiple_of(4), 0);
        (6, body)
    }

    fn seen(session: &Session) -> Vec<(&str, &str, bool)> {
        session.tabs.iter().map(|t| (t.url.as_str(), t.title.as_str(), t.pinned)).collect()
    }

    #[test]
    fn what_is_left_of_the_commands_is_open() {
        let pinned = [numbers(&[13]), vec![1]].concat();
        let commands = [
            (9, numbers(&[1, 0])),
            (0, numbers(&[1, 11])),
            (2, numbers(&[11, 1])),
            page(11, 0, "https://a.example/", "A"),
            page(11, 1, "https://a.example/later", "Später 🚢"),
            (0, numbers(&[1, 12])),
            (2, numbers(&[12, 0])),
            page(12, 0, "https://b.example/", "B"),
            page(12, 1, "https://b.example/left", ""),
            // Back to the first page.
            (7, numbers(&[12, 0])),
            (7, numbers(&[11, 1])),
            (0, numbers(&[1, 13])),
            (2, numbers(&[13, 2])),
            page(13, 0, "https://pinned.example/", "P"),
            (12, pinned),
            // The New Tab page isn't a website, and one tab was closed.
            (0, numbers(&[1, 14])),
            (2, numbers(&[14, 3])),
            page(14, 0, "chrome://newtab/", "New Tab"),
            (0, numbers(&[1, 15])),
            (2, numbers(&[15, 4])),
            page(15, 0, "https://closed.example/", ""),
            (16, numbers(&[15, 0, 0, 0])),
            (8, numbers(&[1, 1])),
            // A popup, and a window that was closed.
            (9, numbers(&[2, 1])),
            (0, numbers(&[2, 21])),
            page(21, 0, "https://popup.example/", ""),
            (9, numbers(&[3, 0])),
            (0, numbers(&[3, 31])),
            page(31, 0, "https://gone.example/", ""),
            (17, numbers(&[3, 0, 0, 0])),
            (200, vec![1, 2]),
        ];
        let whole = file(&commands);
        let read = session(tabs_of_commands(&whole).unwrap());
        let want = [
            ("https://pinned.example/", "P", true),
            ("https://b.example/", "B", false),
            ("https://a.example/later", "Später 🚢", false),
        ];
        assert_eq!(seen(&read), want);
        assert_eq!(read.active_index, 2, "the tab in front, in its new place");
        // The browser is writing: the file can end anywhere.
        for end in 8..whole.len() {
            assert!(tabs_of_commands(&whole[..end]).is_ok(), "cut at {end}");
        }
        for form in [&b"SNSS\x04\0\0\0"[..], b"SNSS", b"", b"mozLz40\0"] {
            assert!(tabs_of_commands(form).is_err(), "one that nobody can read isn't an empty one");
        }
    }

    #[test]
    fn pages_that_a_tab_forgot_move_its_place() {
        let list = |commands: &[(u8, Vec<u8>)]| {
            let mut all = vec![(0, numbers(&[1, 5]))];
            all.extend((0..6).map(|n| page(5, n, &format!("https://{n}.example/"), "")));
            all.extend(commands.iter().cloned());
            tabs_of_commands(&file(&all)).unwrap().pop().map(|tab| tab.url).unwrap_or_default()
        };
        assert_eq!(list(&[(7, numbers(&[5, 4])), (11, numbers(&[5, 2]))]), "https://4.example/");
        assert_eq!(list(&[(7, numbers(&[5, 4])), (24, numbers(&[5, 1, 2]))]), "https://4.example/");
        assert_eq!(list(&[(7, numbers(&[5, 2])), (24, numbers(&[5, 1, 2]))]), "https://0.example/");
        assert_eq!(list(&[(7, numbers(&[5, 5])), (5, numbers(&[5, 3])), (7, numbers(&[5, 2]))]), "https://2.example/");
        for odd in [[5, i32::MAX, i32::MAX], [5, -4, 9], [5, 3, -1], [5, i32::MIN, i32::MIN]] {
            list(&[(24, numbers(&odd)), (11, numbers(&odd)), (5, numbers(&odd))]);
        }
    }

    #[test]
    fn a_session_that_the_browser_keeps_for_itself_is_not_taken_for_an_old_one() {
        let profile = tempfile::tempdir().unwrap();
        let put = |name: &str, bytes: &[u8]| {
            let file = profile.path().join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, bytes).unwrap();
        };
        let with = |url| file(&[(0, numbers(&[1, 2])), page(2, 0, url, "")]);
        let urls = || of_chromium(profile.path()).map(|s| s.tabs.into_iter().map(|t| t.url).collect::<Vec<_>>());
        assert_eq!(urls(), Ok(vec![]), "a profile that was never open");
        put("Current Session", &with("https://long-ago.example/"));
        assert_eq!(urls().unwrap(), ["https://long-ago.example/"]);
        put("Sessions/Session_13442992835361907", &with("https://before.example/"));
        put("Sessions/Session_13442993683158305", &with("https://now.example/"));
        put("Sessions/Tabs_13442999999999999", b"the closed ones");
        put("Sessions_Encrypted/Session_13442993683158475", b"?");
        assert_eq!(urls().unwrap(), ["https://now.example/"], "both are of the same moment");
        put("Sessions_Encrypted/Session_13442999683158475", b"?");
        assert_eq!(urls().unwrap_err(), LOCKED);
        fs::remove_dir_all(profile.path().join("Sessions")).unwrap();
        assert_eq!(urls().unwrap_err(), LOCKED);
    }

    #[test]
    fn firefox_has_its_tabs_in_a_packed_file() {
        let json = br#"{"version":["sessionrestore",1],"windows":[{"selected":2,"tabs":[
            {"entries":[{"url":"https://a.example/","title":"A"},{"url":"https://a.example/2","title":"A2"}],"index":1},
            {"entries":[{"url":"https://b.example/","title":"B","x":[1]}],"index":1,"pinned":true},
            {"entries":[{"url":"about:newtab"}]},{"entries":[],"index":9},{"entries":[{"url":"https://c.example/"}],"index":7}]},
            {"isPrivate":true,"tabs":[{"entries":[{"url":"https://private.example/"}]}]},
            {"isPopup":true,"tabs":[{"entries":[{"url":"https://popup.example/"}]}]}]}"#;
        // One block of new bytes alone, with its long number.
        let packed = |text: &[u8]| {
            let mut out = [b"mozLz40\0".as_slice(), &(text.len() as u32).to_le_bytes(), &[0xf0]].concat();
            let more = text.len() - 15;
            out.extend(vec![255; more / 255]);
            out.push((more % 255) as u8);
            out.extend(text);
            out
        };
        let profile = tempfile::tempdir().unwrap();
        assert_eq!(of_gecko(profile.path()), Ok(Session::default()));
        fs::create_dir(profile.path().join("sessionstore-backups")).unwrap();
        fs::write(profile.path().join("sessionstore-backups/recovery.jsonlz4"), packed(json)).unwrap();
        let read = of_gecko(profile.path()).unwrap();
        let want = [("https://b.example/", "B", true), ("https://a.example/", "A", false), ("https://c.example/", "", false)];
        assert_eq!((seen(&read).as_slice(), read.active_index), (want.as_slice(), 0));
        fs::write(profile.path().join("sessionstore.jsonlz4"), b"mozLz40\0\x04\0\0\0\x40ab").unwrap();
        assert!(of_gecko(profile.path()).is_err(), "damaged isn't empty");
    }

    #[test]
    fn packed_text_can_repeat_itself() {
        let unpack = |size: u32, block: &[u8]| unpack_mozlz4(&[b"mozLz40\0", &size.to_le_bytes()[..], block].concat());
        // "ab", then ten bytes from two back, then "c".
        assert_eq!(unpack(13, &[0x26, b'a', b'b', 2, 0, 0x10, b'c']).as_deref(), Some(&b"ababababababc"[..]));
        // 4 + 15 + 1 bytes from one back.
        assert_eq!(unpack(21, &[0x1f, b'z', 1, 0, 1, 0]).as_deref(), Some(&[b'z'; 21][..]));
        for (size, wrong) in [
            (12, &[0x26, b'a', b'b', 2, 0, 0x10, b'c'][..]), // more than it says
            (50, &[0x26, b'a', b'b', 2, 0]),                 // less
            (13, &[0x26, b'a', b'b', 9, 0]),                 // from before the beginning
            (13, &[0x26, b'a', b'b', 0, 0]),                 // from nowhere
            (13, &[0xf0, 255, 255]),                         // a number without an end
            (u32::MAX, &[0x10, b'a']),
        ] {
            assert_eq!(unpack(size, wrong), None, "{wrong:?}");
        }
    }
}
