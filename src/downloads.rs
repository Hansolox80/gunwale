//! Downloads: where files go, safe file names, never overwriting existing
//! files (`report.pdf` -> `report (1).pdf`), and the list of this session's
//! downloads with their progress.
//!
//! This module is pure: the platform layer reports engine events
//! (start / progress / finish) and the app keeps a [`Downloads`] model that
//! the top bar popover and the Downloads page render. Finished downloads are
//! also stored in SQLite (`storage.rs`) for the Downloads page history.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use aes_gcm::aead::Generate;
use serde::Serialize;

use crate::downloader::{SpeedTracker, part_path_for};
use crate::storage::DownloadState;

/// Session downloads kept in memory for the popover.
pub const MAX_SESSION_ITEMS: usize = 50;

/// Windows reserves the names of its devices in every folder, whatever follows the first point and with
/// spaces before it. The ports are numbered with superscript digits too.
fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end().to_lowercase();
    let port = stem.strip_prefix("com").or_else(|| stem.strip_prefix("lpt"));
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul" | "conin$" | "conout$")
        || port.is_some_and(|n| matches!(n, "¹" | "²" | "³") || (n.len() == 1 && n.as_bytes()[0].is_ascii_digit()))
}

/// Letters that nobody sees, and that are no part of a word or of an emoji.
fn is_invisible(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{180e}' | '\u{200b}' | '\u{2060}'..='\u{2064}')
}

/// Longest name (bytes). File systems take 255, and ` (10000)` and `.gwpart` can still follow.
const NAME_LIMIT: usize = 200;
/// Longest extension kept when a name is cut (bytes).
const EXTENSION_LIMIT: usize = 32;

/// What an engine leaves where it could not read a letter.
const LOST: char = char::REPLACEMENT_CHARACTER;

/// Marks that show the rest of a text in another direction: `annexe\u{202e}gpj.exe` looks like a
/// picture. Also the byte order mark, which nobody sees.
pub fn is_direction_mark(c: char) -> bool {
    matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

/// Make a suggested name safe on every OS: no folders, no control or
/// reserved characters, no reserved device names, bounded length. Letters that got lost on the
/// way ([`LOST`]) become one `_`.
pub fn sanitize_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut before = None;
    let mut out: String = last
        .chars()
        .filter(|&c| !is_direction_mark(c) && !is_invisible(c))
        .filter(|&c| !(before.replace(c) == Some(LOST) && c == LOST))
        .map(|c| if c.is_control() || matches!(c, LOST | '<' | '>' | ':' | '"' | '|' | '?' | '*') { '_' } else { c })
        .collect();
    // Windows drops the ones at the end, and a file that starts with a point is hidden elsewhere.
    out = out.trim_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
    if out.len() > NAME_LIMIT {
        let (base, ext) = match split_ext(&out) {
            (_, ext) if ext.len() > EXTENSION_LIMIT => (out.as_str(), ""),
            parts => parts,
        };
        // In bytes, which is what file systems count, and never inside a character.
        out = crate::tabs::cut(base, NAME_LIMIT - ext.len()).trim_end_matches(['.', ' ']).to_string() + ext;
    }
    // Last, because cutting a name can leave one of these.
    if is_device(&out) {
        out = format!("_{out}");
    }
    if out.is_empty() { "download".to_string() } else { out }
}

/// Split `archive.tar.gz` into (`archive`, `.tar.gz`), `a.pdf` into (`a`, `.pdf`).
fn split_ext(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    for double in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if lower.ends_with(double) && lower.len() > double.len() {
            let at = name.len() - double.len();
            return (&name[..at], &name[at..]);
        }
    }
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// File name for a URL when the server suggests none.
pub fn file_name_from_url(url: &str) -> String {
    let name = url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.path_segments()
                .and_then(|mut s| s.next_back().map(str::to_string))
                .filter(|s| !s.is_empty())
                .map(|s| text_of(&percent_encoding::percent_decode_str(&s).collect::<Vec<u8>>()))
        })
        .unwrap_or_default();
    sanitize_file_name(&name)
}

/// Bytes that should be UTF-8 and may be Latin-1, as old servers send them. A text of UTF-8 letters
/// with a broken one, cut by the server, only loses that one.
fn text_of(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_string();
    }
    let (mut letters, mut broken) = (0, 0);
    for chunk in bytes.utf8_chunks() {
        letters += chunk.valid().chars().filter(|c| !c.is_ascii()).count();
        broken += usize::from(!chunk.invalid().is_empty());
    }
    if letters > broken {
        bytes.utf8_chunks().map(|c| c.valid()).collect()
    } else {
        bytes.iter().copied().map(char::from).collect()
    }
}

/// A header as text. Engines give the bytes of a header one character each, so a name that a server
/// sent as UTF-8 arrives as `Ã©`.
fn header_text(header: &str) -> std::borrow::Cow<'_, str> {
    if header.is_ascii() {
        return header.into();
    }
    match header.chars().map(|c| u8::try_from(c).ok()).collect::<Option<Vec<u8>>>() {
        Some(bytes) => text_of(&bytes).into(),
        None => header.into(),
    }
}

/// The parts of a header between `;`, except inside quotes.
fn header_parts(header: &str) -> impl Iterator<Item = &str> {
    let (mut quoted, mut escaped) = (false, false);
    header.split(move |c| {
        let ends = c == ';' && !quoted;
        quoted ^= c == '"' && !escaped;
        escaped = quoted && c == '\\' && !escaped;
        ends
    })
}

/// The value of a parameter without its quotes. A backslash keeps the quote after it; anywhere else
/// it stays, because some servers send Windows paths.
fn unquote(value: &str) -> String {
    match value.strip_prefix('"') {
        Some(rest) => rest.strip_suffix('"').unwrap_or(rest).replace("\\\"", "\""),
        None => value.to_string(),
    }
}

/// File name offered by a `Content-Disposition` header (`filename*=` wins
/// over `filename=`), sanitized; empty when the header has none.
pub fn file_name_from_disposition(header: &str) -> String {
    match name_in_disposition(header) {
        Some(name) if !name.trim().is_empty() => sanitize_file_name(&name),
        _ => String::new(),
    }
}

/// The same, for an engine that may have lost the letters of the header (libsoup does with
/// Latin-1): a name without any letter left takes the one of the address and keeps its ending.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn file_name_for_response(header: &str, url: &str) -> String {
    let name = file_name_from_disposition(header);
    let (base, ext) = split_ext(&name);
    if !header_text(header).contains(LOST) || base.chars().any(char::is_alphanumeric) {
        return name;
    }
    let from_url = file_name_from_url(url);
    sanitize_file_name(&format!("{}{ext}", split_ext(&from_url).0))
}

/// Whether letters of the header are gone: the engine may know a better name.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn lost_letters(header: &str) -> bool {
    header_text(header).contains(LOST)
}

fn name_in_disposition(header: &str) -> Option<String> {
    let mut plain = None;
    let mut extended = None;
    let header = header_text(header);
    for part in header_parts(&header).skip(1) {
        let Some((key, value)) = part.split_once('=') else { continue };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "filename*" => {
                // RFC 5987: charset'language'percent-encoded
                let value = unquote(value);
                let (charset, encoded) = match value.splitn(3, '\'').collect::<Vec<_>>()[..] {
                    [charset, _, encoded] => (charset, encoded),
                    _ => ("", value.as_str()),
                };
                let bytes = percent_encoding::percent_decode_str(encoded);
                extended = Some(if charset.eq_ignore_ascii_case("iso-8859-1") {
                    bytes.map(char::from).collect()
                } else {
                    text_of(&bytes.collect::<Vec<u8>>())
                });
            }
            "filename" => {
                // Some servers write `%C3%A9` here too. It has to be read before the name is cut,
                // or the cut can fall inside a letter.
                let value = unquote(value);
                let decoded = percent_encoding::percent_decode_str(&value).decode_utf8().map(|t| t.into_owned());
                plain = Some(decoded.unwrap_or(value));
            }
            _ => {}
        }
    }
    extended.or(plain)
}

/// Whether something has this name. A link counts, also one that leads nowhere: writing to it would
/// create the file it points at, outside the folder.
pub fn is_taken(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// Whether a new download can't have this name: something has it, or a file still waits for it. That is
/// one of another copy of the browser, or a whole one that another program held for too long.
pub fn is_spoken_for(path: &Path) -> bool {
    is_taken(path) || is_taken(&part_path_for(path))
}

/// Create a file that nobody has yet. Never writes through a link that is already there.
/// `secret` keeps other people of this computer out of it.
pub fn create_new(path: &Path, secret: bool) -> io::Result<File> {
    let mut options = File::options();
    // Together with `create_new`, no system follows a link here.
    options.write(true).create_new(true);
    #[cfg(unix)]
    if secret {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    #[cfg(not(unix))]
    let _ = secret; // The folder of the person is already closed to others.
    options.open(path)
}

/// Write a new file in `dir`, under `file_name` or the next free name.
pub fn save_new(dir: &Path, file_name: &str, bytes: &[u8], secret: bool) -> io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let mut attempts = 0;
    loop {
        let path = unique_path(dir, file_name, is_taken, &HashSet::new());
        match create_new(&path, secret) {
            Ok(mut file) => {
                return file.write_all(bytes).and_then(|()| file.sync_all()).map(|()| path.clone()).inspect_err(|_| {
                    let _ = std::fs::remove_file(&path);
                });
            }
            // Someone else took the name in between.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempts < 16 => attempts += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Write a file that only this person may read, also over the one that is there. For a place that the
/// person has just chosen in a dialog.
pub fn save_secret(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let mut hidden = std::ffi::OsString::from(".");
    hidden.push(name);
    let beside = path.with_file_name(hidden).with_extension(format!("{:016x}.tmp", u64::generate()));
    let written = create_new(&beside, true)
        .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()))
        .and_then(|()| std::fs::rename(&beside, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written
}

/// Make sure that files can be saved in `dir`, creating it if it is missing.
pub fn prepare_folder(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let probe = dir.join(format!(".{}-{}.tmp", env!("CARGO_PKG_NAME"), std::process::id()));
    match create_new(&probe, true) {
        Ok(_) => std::fs::remove_file(&probe),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e),
    }
}

/// Whether opening a file starts a program that a stranger wrote, on any of the systems. Packages stay
/// out: what installs them asks first.
pub fn runs(name: &str) -> bool {
    const KINDS: [&str; 45] = [
        "app", "appimage", "application", "appref-ms", "bash", "bat", "cmd", "com", "command", "cpl", "csh",
        "desktop", "exe", "hta", "inf", "jar", "jnlp", "js", "jse", "lnk", "msc", "msi", "msp", "pif", "ps1", "psm1",
        "py", "pyw", "reg", "run", "scf", "scr", "sct", "settingcontent-ms", "sh", "terminal", "tool", "url", "vb",
        "vbe", "vbs", "webloc", "workflow", "wsf", "wsh",
    ];
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext).to_ascii_lowercase();
    KINDS.binary_search(&ext.as_str()).is_ok()
}

/// Whether a file runs something when it is opened, or brings files that do: programs, scripts, documents
/// with macros, what Windows opens with a tool of its own, packed files and disk images. SmartScreen knows
/// these by their reputation.
pub fn is_program(name: &str) -> bool {
    const KINDS: [&str; 80] = [
        "7z", "ade", "adp", "appinstaller", "application", "appref-ms", "appx", "appxbundle", "bat", "cab", "chm",
        "cmd", "com", "cpl", "diagcab", "dll", "docm", "dotm", "exe", "gadget", "hlp", "hta", "img", "inf", "ins",
        "iqy", "iso", "isp", "jar", "jnlp", "js", "jse", "library-ms", "lnk", "mde", "msc", "msi", "msix",
        "msixbundle", "msp", "mst", "ocx", "pif", "potm", "ppam", "ppkg", "pptm", "ps1", "psm1", "rar", "rdp", "reg",
        "scf", "scr", "sct", "search-ms", "searchconnector-ms", "settingcontent-ms", "slk", "sys", "theme",
        "themepack", "udl", "url", "vb", "vbe", "vbs", "vhd", "vhdx", "website", "wim", "ws", "wsf", "wsh", "xbap",
        "xlam", "xll", "xlsm", "xltm", "zip",
    ];
    let kind = split_ext(name).1.trim_start_matches('.').to_ascii_lowercase();
    KINDS.contains(&kind.as_str())
}

/// Whether a name can't be that of a web page. A page can have any ending, or none, but nobody wants
/// one under the name of a program, a picture or a document.
pub fn is_no_page(name: &str) -> bool {
    is_program(name) || crate::stats::categorize_filename(name) != crate::stats::DownloadCategory::Other
}

/// Whether the web engine writes a file that it offers. It has the answer of the site already, and
/// often the only one that there is. Ours asks again, which is worth it for a big file: that one can
/// come in parts at once. What SmartScreen has to look at (`checked`) has to stay with the engine.
pub fn engine_writes(url: &str, name: &str, total: Option<u64>, accelerated: bool, checked: bool) -> bool {
    let from_site = url.starts_with("http://") || url.starts_with("https://");
    let big = total.is_some_and(|total| total >= crate::downloader::MIN_MULTIPART_BYTES);
    !(from_site && accelerated && big) || (checked && is_program(name))
}

/// Whether a file that is asked for once more, or from a menu, has to come through the engine: ours has no
/// SmartScreen. `error`: why it failed before. `checked`: SmartScreen looks at what the engine downloads.
pub fn only_through_engine(name: &str, error: Option<&str>, checked: bool) -> bool {
    error.is_some_and(|error| error.starts_with(crate::downloader::BLOCKED)) || (checked && is_program(name))
}

/// Whether the engine has so much of a file already that another start would only take longer.
pub fn is_ahead(has: u64, total: Option<u64>) -> bool {
    total.is_none_or(|total| has.saturating_mul(4) >= total)
}

/// How the names of running downloads are compared: `A.pdf` and `a.pdf` are one file on Windows and macOS.
fn name_key(path: &Path) -> PathBuf {
    if cfg!(any(windows, target_os = "macos")) { path.to_string_lossy().to_lowercase().into() } else { path.to_path_buf() }
}

/// First free path for `file_name` in `dir`: `name.ext`, `name (1).ext`, ...
/// `taken` covers files on disk; `reserved` covers downloads still running, by their [`name_key`].
pub fn unique_path(dir: &Path, file_name: &str, taken: impl Fn(&Path) -> bool, reserved: &HashSet<PathBuf>) -> PathBuf {
    let name = sanitize_file_name(file_name);
    let (base, ext) = split_ext(&name);
    let mut candidate = dir.join(&name);
    let mut n = 1;
    while taken(&candidate) || reserved.contains(&name_key(&candidate)) {
        candidate = dir.join(format!("{base} ({n}){ext}"));
        n += 1;
        if n > 10_000 {
            break;
        }
    }
    candidate
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadItem {
    /// Session id (also used by the UI).
    pub id: u64,
    /// Row id in SQLite once stored.
    #[serde(skip)]
    pub db_id: Option<i64>,
    pub url: String,
    pub file_name: String,
    pub path: PathBuf,
    pub received: u64,
    pub total: Option<u64>,
    pub state: DownloadState,
    pub speed_bps: u64,
    pub eta_secs: Option<u64>,
    pub segments: u8,
    pub accelerated: bool,
    pub open_when_done: bool,
    /// The web engine of Linux and macOS offers no pause.
    pub can_pause: bool,
    /// The file is whole, but SmartScreen doesn't know it or gave no answer: the person decides.
    pub asks: bool,
    pub error: Option<String>,
    /// When its last byte came, or it began.
    #[serde(skip)]
    heard: Instant,
}

/// How long a server without a size for its file may say nothing: it can be making the file right then.
const LONG_SILENCE: Duration = Duration::from_secs(5 * 60);

/// Until when an engine's download may go on without a new byte. `None`: it has no reason to hurry.
fn patience(d: &DownloadItem) -> Option<Instant> {
    // A whole file waits for its name, for a virus scanner or for the person, and not for the server.
    // One that the engine said nothing about yet can wait for the person as well.
    let began = d.received > 0 || d.total.is_some();
    let waits = began && d.state == DownloadState::InProgress && !d.asks && d.total.is_none_or(|total| d.received < total);
    waits.then(|| d.heard + if d.total.is_some() { crate::downloader::SILENCE } else { LONG_SILENCE })
}

/// This session's downloads.
#[derive(Debug, Default)]
pub struct Downloads {
    items: Vec<DownloadItem>,
    /// How fast the downloads of the web engine go: it doesn't say.
    speeds: HashMap<u64, SpeedTracker>,
}

/// The windows share the engine's downloads: no two have the same id.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// The names of running downloads, by their [`name_key`]. The windows live on one thread and save to
    /// the same folders, so one of them never takes the file of another.
    static RESERVED_NAMES: RefCell<HashSet<PathBuf>> = RefCell::default();
}

pub fn is_running(d: &DownloadItem) -> bool {
    matches!(d.state, DownloadState::InProgress | DownloadState::Paused)
}

fn release(path: &Path) {
    RESERVED_NAMES.with_borrow_mut(|names| names.remove(&name_key(path)));
}

/// The path that a person chose, or the next free one when another download writes to it, or when a
/// whole file waits there for its name. The dialog knows of neither.
fn beside_others(path: PathBuf) -> PathBuf {
    RESERVED_NAMES.with_borrow(|names| {
        if !names.contains(&name_key(&path)) && !is_taken(&part_path_for(&path)) {
            return path;
        }
        let (dir, name) = (path.parent().unwrap_or(Path::new("")), path.file_name().unwrap_or_default());
        unique_path(dir, &name.to_string_lossy(), is_spoken_for, names)
    })
}

impl Downloads {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a new download and choose where it is saved.
    pub fn start(&mut self, url: &str, dir: &Path, suggested: &str, taken: impl Fn(&Path) -> bool) -> (u64, PathBuf) {
        let name = if suggested.trim().is_empty() { file_name_from_url(url) } else { sanitize_file_name(suggested) };
        let path = RESERVED_NAMES.with_borrow(|names| unique_path(dir, &name, taken, names));
        self.start_at(url, path, None, false)
    }

    /// Register a new download at a path that somebody chose. Returns where it really goes: to the next
    /// free name while another download has that one.
    pub fn start_at(&mut self, url: &str, path: PathBuf, total: Option<u64>, accelerated: bool) -> (u64, PathBuf) {
        let path = beside_others(path);
        RESERVED_NAMES.with_borrow_mut(|names| names.insert(name_key(&path)));
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| file_name_from_url(url));
        self.items.insert(
            0,
            DownloadItem {
                id,
                db_id: None,
                url: url.to_string(),
                file_name,
                path: path.clone(),
                received: 0,
                total: total.filter(|t| *t > 0),
                state: DownloadState::InProgress,
                speed_bps: 0,
                eta_secs: None,
                segments: 1,
                accelerated,
                open_when_done: false,
                can_pause: false,
                asks: false,
                error: None,
                heard: Instant::now(),
            },
        );
        // The list forgets the oldest that are over. One that runs stays: without a place here it was
        // stopped, and a site can start more than that at once.
        let mut room = MAX_SESSION_ITEMS.saturating_sub(self.active_count());
        self.items.retain(|d| {
            let (runs, fits) = (is_running(d), room > 0);
            room = room.saturating_sub(usize::from(!runs));
            runs || fits
        });
        (id, path)
    }

    /// Reserve a unique path in `dir` without overwriting existing or active downloads.
    pub fn reserve_unique_path(&self, dir: &Path, suggested: &str, url: &str, taken: impl Fn(&Path) -> bool) -> PathBuf {
        let name = if suggested.trim().is_empty() { file_name_from_url(url) } else { sanitize_file_name(suggested) };
        RESERVED_NAMES.with_borrow(|names| unique_path(dir, &name, taken, names))
    }

    pub fn get(&self, id: u64) -> Option<&DownloadItem> {
        self.items.iter().find(|d| d.id == id)
    }

    pub fn set_db_id(&mut self, id: u64, db_id: i64) {
        if let Some(d) = self.items.iter_mut().find(|d| d.id == id) {
            d.db_id = Some(db_id);
        }
    }

    /// Returns `false` once the download is no longer wanted, so that whoever is transferring it stops.
    pub fn progress(&mut self, id: u64, received: u64, total: Option<u64>) -> bool {
        let running = |d: &DownloadItem| matches!(d.state, DownloadState::InProgress | DownloadState::Paused);
        let Some(d) = self.items.iter_mut().find(|d| d.id == id && running(d)) else {
            return false;
        };
        if d.received != received {
            d.heard = Instant::now();
        }
        d.received = received;
        d.total = total.filter(|t| *t > 0);
        let speed = self.speeds.entry(id).or_insert_with(SpeedTracker::new);
        (d.speed_bps, d.eta_secs) = speed.sample(received, d.total, d.state == DownloadState::Paused);
        true
    }

    /// The person has to say whether to keep the file of `id`.
    pub fn ask(&mut self, id: u64) {
        if let Some(d) = self.items.iter_mut().find(|d| d.id == id && d.state == DownloadState::InProgress) {
            (d.asks, d.can_pause, d.speed_bps, d.eta_secs) = (true, false, 0, None);
        }
    }

    /// The downloads of the web engine whose server fell silent: no engine gives those up. Also when to look
    /// at the others again. `ours`: what our own downloader looks after.
    pub fn silent(&self, now: Instant, ours: impl Fn(u64) -> bool) -> (Vec<u64>, Option<Instant>) {
        let waiting = || self.items.iter().filter(|d| !ours(d.id)).filter_map(|d| Some((d.id, patience(d)?)));
        let silent = waiting().filter(|(_, until)| now >= *until).map(|(id, _)| id).collect();
        (silent, waiting().map(|(_, until)| until).filter(|until| now < *until).min())
    }

    /// Begin a download anew, in its row and under its name. It gets another id: what the engine still says of
    /// the old one doesn't count.
    pub fn begin_anew(&mut self, id: u64) -> Option<u64> {
        let d = self.items.iter_mut().find(|d| d.id == id && is_running(d))?;
        d.id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        (d.received, d.speed_bps, d.eta_secs, d.heard) = (0, 0, None, Instant::now());
        self.speeds.remove(&id);
        Some(d.id)
    }

    /// Mark a download as one that can be paused and resumed.
    pub fn allow_pause(&mut self, id: u64) {
        if let Some(d) = self.items.iter_mut().find(|d| d.id == id) {
            d.can_pause = true;
        }
    }

    /// Update progress with live speed, ETA, and active parallel segment count.
    pub fn progress_detailed(
        &mut self,
        id: u64,
        received: u64,
        total: Option<u64>,
        speed_bps: u64,
        eta_secs: Option<u64>,
        segments: u8,
    ) {
        if let Some(d) = self
            .items
            .iter_mut()
            .find(|d| d.id == id && matches!(d.state, DownloadState::InProgress | DownloadState::Paused))
        {
            d.received = received;
            if let Some(t) = total.filter(|t| *t > 0) {
                d.total = Some(t);
            }
            d.speed_bps = if d.state == DownloadState::Paused { 0 } else { speed_bps };
            d.eta_secs = if d.state == DownloadState::Paused { None } else { eta_secs };
            d.segments = segments.max(1);
            if d.segments > 1 {
                d.accelerated = true;
            }
        }
    }

    /// Pause or resume an active download. Returns true if state changed.
    pub fn set_paused(&mut self, id: u64, paused: bool) -> bool {
        let Some(d) = self.items.iter_mut().find(|d| d.id == id) else { return false };
        match (d.state, paused) {
            (DownloadState::InProgress, true) => {
                d.state = DownloadState::Paused;
                d.speed_bps = 0;
                d.eta_secs = None;
                true
            }
            (DownloadState::Paused, false) => {
                (d.state, d.heard) = (DownloadState::InProgress, Instant::now());
                true
            }
            _ => false,
        }
    }

    /// Toggle auto-open on completion for an active or paused download.
    /// Returns `Some(new_value)` if changed, `None` for missing or terminal items.
    pub fn toggle_open_when_done(&mut self, id: u64) -> Option<bool> {
        let item = self.items.iter_mut().find(|d| d.id == id)?;
        if !matches!(item.state, DownloadState::InProgress | DownloadState::Paused) {
            return None;
        }
        item.open_when_done = !item.open_when_done;
        Some(item.open_when_done)
    }

    /// Consume and reset `open_when_done` when a download reaches a terminal state.
    pub fn take_open_when_done(&mut self, id: u64) -> bool {
        if let Some(item) = self.items.iter_mut().find(|d| d.id == id) {
            std::mem::take(&mut item.open_when_done)
        } else {
            false
        }
    }

    /// Record or clear a short failure message for a session download.
    pub fn set_error(&mut self, id: u64, err: Option<String>) {
        if let Some(item) = self.items.iter_mut().find(|d| d.id == id) {
            item.error = err;
        }
    }

    /// Mark an active/paused download as cancelled and release its reserved path.
    pub fn cancel(&mut self, id: u64) -> Option<&DownloadItem> {
        // The button can be pressed just as the file is finished.
        let item = self.items.iter_mut().find(|d| d.id == id && is_running(d))?;
        release(&item.path);
        self.speeds.remove(&id);
        item.state = DownloadState::Cancelled;
        item.asks = false;
        item.speed_bps = 0;
        item.eta_secs = None;
        item.open_when_done = false;
        item.error = None;
        Some(item)
    }

    /// Mark a download as done. Returns the finished item.
    pub fn finish(&mut self, id: u64, success: bool, final_path: Option<PathBuf>) -> Option<&DownloadItem> {
        let item = self.items.iter_mut().find(|d| d.id == id)?;
        // The engine tells the end of a cancelled one too, and another may have its name by then.
        if is_running(item) {
            release(&item.path);
        }
        self.speeds.remove(&id);
        item.asks = false;
        item.speed_bps = 0;
        item.eta_secs = None;
        let path = final_path.as_ref().unwrap_or(&item.path);
        // Some engines call it done when the server closed the connection too soon.
        let cut_short = success
            && item.total.is_some_and(|total| {
                item.received < total && std::fs::metadata(path).is_ok_and(|meta| meta.len() < total)
            });
        if cut_short {
            // Half a file under its final name would pass for the whole one.
            let _ = std::fs::remove_file(path);
            tracing::warn!("a download ended before its last byte");
        }
        let success = success && !cut_short;
        if item.state != DownloadState::Cancelled {
            item.state = if success { DownloadState::Completed } else { DownloadState::Failed };
        }
        if let Some(p) = final_path {
            item.file_name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            item.path = p;
        }
        if success {
            item.error = None;
            // Small files finish before any progress report: the size on
            // disk is the truth.
            if let Ok(meta) = std::fs::metadata(&item.path) {
                item.received = item.received.max(meta.len());
            }
            if let Some(t) = item.total {
                item.received = item.received.max(t);
            }
            item.total = Some(item.received);
        } else {
            item.open_when_done = false;
        }
        Some(item)
    }

    /// Find the running download for a URL (engines that only report URLs).
    pub fn running_for_url(&self, url: &str) -> Option<u64> {
        self.items
            .iter()
            .find(|d| d.url == url && matches!(d.state, DownloadState::InProgress | DownloadState::Paused))
            .map(|d| d.id)
    }

    pub fn remove(&mut self, id: u64) {
        self.items.retain(|d| d.id != id || matches!(d.state, DownloadState::InProgress | DownloadState::Paused));
    }

    pub fn clear_finished(&mut self) {
        self.items.retain(|d| matches!(d.state, DownloadState::InProgress | DownloadState::Paused));
    }

    pub fn active_count(&self) -> usize {
        self.items.iter().filter(|d| matches!(d.state, DownloadState::InProgress | DownloadState::Paused)).count()
    }

    pub fn items(&self) -> &[DownloadItem] {
        &self.items
    }
}

/// The user's Downloads folder (configured, or the OS default).
pub fn download_dir(configured: &str) -> PathBuf {
    if !configured.is_empty() {
        return PathBuf::from(configured);
    }
    directories::UserDirs::new()
        .and_then(|u| u.download_dir().map(Path::to_path_buf))
        .or_else(|| directories::UserDirs::new().map(|u| u.home_dir().join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bytes of a header as an engine gives them: one character each.
    fn as_engine(bytes: &[u8]) -> String {
        bytes.iter().copied().map(char::from).collect()
    }

    #[test]
    fn long_names_with_accents_stay_whole() {
        for count in [3, 100, 150] {
            let name = "é".repeat(count) + ".pdf";
            let escaped = "%C3%A9".repeat(count) + ".pdf";
            let latin1 = [vec![0xe9; count], b".pdf".to_vec()].concat();
            let raw = |name: &[u8]| as_engine(&[b"attachment; filename=\"", name, b"\""].concat());
            for (header, how) in [
                (format!("attachment; filename*=UTF-8''{escaped}"), "filename*"),
                (format!("attachment; filename=\"x.pdf\"; filename*=UTF-8''{escaped}"), "both"),
                (format!("attachment; filename=\"{name}\""), "text"),
                (raw(name.as_bytes()), "raw UTF-8"),
                (raw(&latin1), "raw Latin-1"),
                (format!("attachment; filename=\"{escaped}\""), "escaped in filename"),
                (format!("attachment; filename*=UTF-8''{}.pdf", "%E9".repeat(count)), "Latin-1 called UTF-8"),
            ] {
                // Also after the second pass, when the place on disk is chosen.
                let first = file_name_from_disposition(&header);
                for got in [first.clone(), sanitize_file_name(&first)] {
                    let letters = got.strip_suffix(".pdf").unwrap_or_else(|| panic!("{how}: {got}"));
                    assert!(letters.chars().all(|c| c == 'é'), "{how}: {got}");
                    assert_eq!(letters.chars().count(), count.min((NAME_LIMIT - 4) / 2), "{how}");
                    assert!(got.len() <= NAME_LIMIT, "{how}: {} bytes", got.len());
                }
            }
        }
    }

    #[test]
    fn broken_letters_in_names() {
        // Cut by the server inside a letter: only that one is gone.
        let cut = [b"attachment; filename=\"", &"é".repeat(100).as_bytes()[..151], b".pdf\""].concat();
        assert_eq!(file_name_from_disposition(&as_engine(&cut)), "é".repeat(75) + ".pdf");

        // What libsoup makes of Latin-1: the letters are gone before we see the header.
        let url = "https://a.com/files/report.php?id=1";
        let header = |name: &str| as_engine(format!("attachment; filename=\"{name}\"").as_bytes());
        let lost = header("Relat\u{fffd}rio n\u{fffd}\u{fffd} 3.pdf");
        assert!(lost_letters(&lost));
        assert_eq!(file_name_for_response(&lost, url), "Relat_rio n_ 3.pdf");
        assert_eq!(file_name_for_response(&header(&("\u{fffd}".repeat(100) + ".pdf")), url), "report.pdf");
        assert_eq!(file_name_for_response(&header("---.pdf"), url), "---.pdf", "the server's own choice");
        assert_eq!(file_name_for_response(&header("é.pdf"), url), "é.pdf");
        assert!(!lost_letters(&header("é.pdf")));
        assert_eq!(sanitize_file_name(&"\u{fffd}".repeat(300)), "_");
    }

    #[test]
    fn disposition_file_names() {
        assert_eq!(file_name_from_disposition(r#"attachment; filename="report final.pdf""#), "report final.pdf");
        assert_eq!(file_name_from_disposition("attachment; filename=a.zip"), "a.zip");
        assert_eq!(
            file_name_from_disposition(
                r#"attachment; filename="fallback.txt"; filename*=UTF-8''na%C3%AFve%20caf%C3%A9.txt"#
            ),
            "naïve café.txt"
        );
        assert_eq!(file_name_from_disposition(r#"attachment; filename="../../etc/passwd""#), "passwd");
        assert_eq!(file_name_from_disposition("attachment; filename*=\"UTF-8''%C3%A9.txt\""), "é.txt");
        assert_eq!(file_name_from_disposition("attachment; filename*=iso-8859-1'en'%E9.txt"), "é.txt");
        assert_eq!(file_name_from_disposition("attachment; filename=\"\u{c3}\u{a9}.txt\""), "é.txt", "raw UTF-8");
        assert_eq!(file_name_from_disposition("attachment; filename=\"\u{e9}.txt\""), "é.txt", "raw Latin-1");
        assert_eq!(file_name_from_disposition("attachment; filename=\"日本.txt\""), "日本.txt");
        assert_eq!(file_name_from_disposition(r#"attachment; filename="a;b=\"c\".txt"; size=3"#), "a;b=_c_.txt");
        assert_eq!(file_name_from_disposition(r#"attachment; filename="C:\dir\a.txt""#), "a.txt");
        assert_eq!(file_name_from_disposition("attachment; filename=\"r%C3%A9sum%C3%A9 100%.pdf\""), "résumé 100%.pdf");
        assert_eq!(file_name_from_disposition("attachment; filename=\"dir%2F..%2Fevil%3F.exe\""), "evil_.exe");
        assert_eq!(file_name_from_disposition("inline"), "");
        assert_eq!(file_name_from_disposition(""), "");
    }

    #[test]
    fn file_names_are_sanitized() {
        assert_eq!(sanitize_file_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_file_name("C:\\Windows\\evil.exe"), "evil.exe");
        assert_eq!(sanitize_file_name("re:port?.pdf"), "re_port_.pdf");
        for device in ["CON.txt", "con .txt", "Aux", "NUL.tar.gz", "conin$.txt", "COM0", "lpt¹.txt", "COM9 .a.b"] {
            assert_eq!(sanitize_file_name(device), format!("_{device}"));
        }
        assert_eq!(sanitize_file_name("C\u{200b}ON\u{2060}.txt"), "_CON.txt");
        assert_eq!(sanitize_file_name(&format!("CON{}.txt", " ".repeat(250))), "_CON.txt");
        for file in ["console.txt", "com.txt", "com10.txt", "lpt.txt", "COMé", "my con.txt"] {
            assert_eq!(sanitize_file_name(file), file);
        }
        assert_eq!(sanitize_file_name("  .hidden. "), "hidden");
        assert_eq!(sanitize_file_name(""), "download");
        assert_eq!(sanitize_file_name("a\u{0}b"), "a_b");
        let long = format!("{}.zip", "x".repeat(400));
        let s = sanitize_file_name(&long);
        assert!(s.ends_with(".zip") && s.len() == 200);
    }

    #[test]
    fn long_names_are_cut_by_bytes_between_characters() {
        for (letter, ending) in [("é", ".pdf"), ("日", ".tar.gz"), ("😀", ".pdf"), ("x", ""), ("a\u{301}", ".é")] {
            let name = sanitize_file_name(&(letter.repeat(150) + ending));
            assert!(name.len() <= 200 && name.ends_with(ending) && name.starts_with(letter), "{name}");
            assert!(name.len() > 190 || letter.len() * 150 < 190, "{name}");
        }
        let endless = sanitize_file_name(&format!("a.{}", "é".repeat(300)));
        assert!(endless.len() <= 200 && endless.starts_with("a.é"), "{endless}");

        // The longest name still fits a file system, with everything that can follow it.
        let dir = tempfile::tempdir().unwrap();
        let long = "é".repeat(150) + ".pdf";
        for n in ["", " (1)", " (2)"] {
            let path = save_new(dir.path(), &long, b"x", false).unwrap();
            assert!(path.to_string_lossy().ends_with(&format!("é{n}.pdf")), "{}", path.display());
            let mut part = path.into_os_string();
            part.push(".gwpart");
            File::create(part).unwrap();
        }
    }

    #[test]
    fn names_cannot_hide_their_extension() {
        assert_eq!(sanitize_file_name("annexe\u{202e}gpj.exe"), "annexegpj.exe");
        assert_eq!(sanitize_file_name("\u{2066}a\u{2069}\u{200f}.txt\u{feff}"), "a.txt");
        assert_eq!(sanitize_file_name("\u{202e}"), "download");
        assert_eq!(sanitize_file_name("👩\u{200d}💻.txt"), "👩\u{200d}💻.txt", "joined emoji stay");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_never_followed() {
        let (dir, outside) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let target = outside.path().join("target");
        std::os::unix::fs::symlink(&target, dir.path().join("bookmarks.html")).unwrap();
        for secret in [false, true] {
            let saved = save_new(dir.path(), "bookmarks.html", b"mine", secret).unwrap();
            let name = format!("bookmarks ({}).html", 1 + u8::from(secret));
            assert_eq!(saved, dir.path().join(name));
            use std::os::unix::fs::PermissionsExt;
            let mode = saved.metadata().unwrap().permissions().mode();
            assert!(!secret || mode & 0o077 == 0, "{mode:o}");
        }
        assert!(!target.exists());
        assert!(create_new(&dir.path().join("bookmarks.html"), false).is_err() && !target.exists());
    }

    #[test]
    fn a_folder_that_takes_no_files_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        assert!(prepare_folder(&dir.path().join("a/b")).is_ok());
        assert_eq!(std::fs::read_dir(dir.path().join("a/b")).unwrap().count(), 0);
        std::fs::write(dir.path().join("file"), "x").unwrap();
        assert!(prepare_folder(&dir.path().join("file")).is_err());
        assert!(prepare_folder(&dir.path().join("file/inside")).is_err());
    }

    #[test]
    fn a_secret_file_replaces_the_one_that_was_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("passwords.csv");
        std::fs::write(&path, "an older and longer one").unwrap();
        save_secret(&path, b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "nothing is left beside it");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert!(save_secret(&dir.path().join("missing/passwords.csv"), b"x").is_err());
    }

    #[test]
    fn half_a_file_is_not_a_finished_download() {
        let dir = tempfile::tempdir().unwrap();
        let mut downloads = Downloads::new();
        let mut finish = |on_disk: usize, received: u64, total: Option<u64>| {
            let (id, path) = downloads.start("https://a.test/cut.bin", dir.path(), "cut.bin", is_taken);
            std::fs::write(&path, vec![0; on_disk]).unwrap();
            downloads.progress(id, received, total);
            let state = downloads.finish(id, true, None).unwrap().state;
            (state, path.exists())
        };
        assert_eq!(finish(200, 200, Some(5000)), (DownloadState::Failed, false));
        assert_eq!(finish(5000, 200, Some(5000)), (DownloadState::Completed, true), "the last report was early");
        assert_eq!(finish(200, 200, None), (DownloadState::Completed, true), "the server gave no size");
        assert_eq!(finish(0, 0, None), (DownloadState::Completed, true));
    }

    #[test]
    fn who_writes_a_file() {
        let small = Some(304 * 1024);
        let big = Some(80 * 1024 * 1024);
        let writes = |url, name, total, checked| engine_writes(url, name, total, true, checked);
        assert!(writes("https://a.test/a.exe", "a.exe", small, false), "one request is enough for it");
        assert!(writes("https://a.test/a.zip", "a.zip", None, false), "without a size it can't come in parts");
        assert!(writes("blob:https://a.test/1", "a.zip", big, false), "only the page has it");
        assert!(!writes("https://a.test/a.exe", "a.exe", big, false));
        assert!(writes("https://a.test/a.exe", "a.exe", big, true), "SmartScreen looks at it");
        assert!(!writes("https://a.test/a.mp4", "a.mp4", big, true));
        assert!(engine_writes("https://a.test/a.mp4", "a.mp4", big, false, false), "parts are turned off");
        assert!(!is_ahead(0, big) && !is_ahead(19 << 20, big) && is_ahead(20 << 20, big));
    }

    #[test]
    fn what_was_blocked_never_comes_without_a_look() {
        let blocked = format!("{}7", crate::downloader::BLOCKED);
        assert!(only_through_engine("a.pdf", Some(&blocked), false), "also when SmartScreen was turned off since");
        assert!(only_through_engine("a.exe", Some("network error: 1"), true) && only_through_engine("a.exe", None, true));
        assert!(!only_through_engine("a.exe", Some("network error: 1"), false), "nobody would look at it there either");
        assert!(!only_through_engine("a.pdf", None, true));
    }

    #[test]
    fn kinds_of_files() {
        for name in ["app.JAR", "a.desktop", "x.pdf.exe", "wsf.wsh", "a.app", "b.sh"] {
            assert!(runs(name), "{name}");
        }
        for name in ["exe", "a.zip", "a.deb", "a.dmg", "a.docx", "a.exe.pdf", ""] {
            assert!(!runs(name), "{name}");
        }
        for name in ["WaveTaskbar (1).exe", "setup.MSI", "a.tar.ps1", "x.lnk", "a.zip", "a.SettingContent-ms", "b.xlsm"] {
            assert!(is_program(name) && is_no_page(name), "{name}");
        }
        for name in ["report.pdf", "photo.JPG", "a.tar.gz", "notes.txt"] {
            assert!(!is_program(name) && is_no_page(name), "{name}");
        }
        for name in ["index.html", "download.php", "article", "exe", "page.aspx"] {
            assert!(!is_program(name) && !is_no_page(name), "{name}");
        }
    }

    #[test]
    fn the_engine_says_no_speed_and_a_paused_download_goes_on() {
        let mut d = Downloads::new();
        let (id, _) = d.start("https://x.com/a.exe", Path::new("/dl"), "a.exe", |_| false);
        d.allow_pause(id);
        assert!(d.progress(id, 0, Some(9_000_000)));
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(d.progress(id, 3_000_000, Some(9_000_000)));
        let item = d.get(id).unwrap();
        assert!(item.speed_bps > 0 && item.eta_secs.is_some());
        assert!(d.set_paused(id, true));
        assert!(d.progress(id, 3_000_100, Some(9_000_000)), "a pause is no reason to stop");
        assert_eq!((d.get(id).unwrap().speed_bps, d.get(id).unwrap().state), (0, DownloadState::Paused));
        assert!(d.set_paused(id, false));

        d.ask(id);
        let item = d.get(id).unwrap();
        assert!(item.asks && !item.can_pause && item.state == DownloadState::InProgress);
        d.finish(id, true, None);
        assert!(!d.get(id).unwrap().asks, "SmartScreen answered meanwhile");
        d.ask(id);
        assert!(!d.get(id).unwrap().asks);
        assert!(!d.progress(id, 1, None));
    }

    #[test]
    fn names_from_urls() {
        assert_eq!(file_name_from_url("https://a.com/files/report%202024.pdf?x=1"), "report 2024.pdf");
        assert_eq!(file_name_from_url("https://a.com/r%E9sum%e9.pdf"), "résumé.pdf", "Latin-1");
        assert_eq!(file_name_from_url("https://a.com/"), "download");
    }

    #[test]
    fn never_overwrites_existing_files() {
        let dir = Path::new("/dl");
        let on_disk: HashSet<PathBuf> =
            ["/dl/report.pdf", "/dl/report (1).pdf", "/dl/a.tar.gz"].iter().map(PathBuf::from).collect();
        let taken = |p: &Path| on_disk.contains(p);
        let none = HashSet::new();
        assert_eq!(unique_path(dir, "report.pdf", taken, &none), PathBuf::from("/dl/report (2).pdf"));
        assert_eq!(unique_path(dir, "a.tar.gz", taken, &none), PathBuf::from("/dl/a (1).tar.gz"));
        assert_eq!(unique_path(dir, "new.txt", taken, &none), PathBuf::from("/dl/new.txt"));
        assert_eq!(unique_path(dir, "README", taken, &none), PathBuf::from("/dl/README"));
    }

    #[test]
    fn concurrent_downloads_get_distinct_names() {
        let mut d = Downloads::new();
        let dir = Path::new("/dl");
        let (a, pa) = d.start("https://x.com/f.zip", dir, "f.zip", |_| false);
        let (b, pb) = d.start("https://x.com/f.zip", dir, "f.zip", |_| false);
        assert_ne!(a, b);
        assert_eq!(pa, PathBuf::from("/dl/f.zip"));
        assert_eq!(pb, PathBuf::from("/dl/f (1).zip"));
        assert_eq!(d.active_count(), 2);
        assert_eq!(d.running_for_url("https://x.com/f.zip"), Some(b), "newest first");
    }

    #[test]
    fn progress_and_completion() {
        let mut d = Downloads::new();
        let (id, _) = d.start("https://x.com/big.iso", Path::new("/dl"), "", |_| false);
        assert_eq!(d.get(id).unwrap().file_name, "big.iso");
        d.progress(id, 512, Some(1024));
        assert_eq!(d.get(id).unwrap().received, 512);
        assert_eq!(d.get(id).unwrap().total, Some(1024));
        let done = d.finish(id, true, None).unwrap();
        assert_eq!(done.state, DownloadState::Completed);
        assert_eq!(done.received, 1024);
        d.progress(id, 1, Some(2));
        assert_eq!(d.get(id).unwrap().received, 1024, "finished downloads ignore late progress");
        // The name is free again once the download is done.
        let (_, again) = d.start("https://x.com/big.iso", Path::new("/dl"), "big.iso", |_| false);
        assert_eq!(again, PathBuf::from("/dl/big.iso"));
        let (failed, _) = d.start("https://x.com/x", Path::new("/dl"), "x", |_| false);
        assert_eq!(d.finish(failed, false, None).unwrap().state, DownloadState::Failed);
        d.clear_finished();
        assert_eq!(d.items().len(), 1);
    }

    #[test]
    fn session_list_is_bounded() {
        let mut d = Downloads::new();
        for i in 0..(MAX_SESSION_ITEMS + 5) {
            let (id, _) = d.start(&format!("https://x.com/{i}"), Path::new("/dl"), "", |_| false);
            d.finish(id, true, None);
        }
        assert_eq!(d.items().len(), MAX_SESSION_ITEMS);
        // A page that starts more at once than the list has places for: none of them stops.
        let running: Vec<u64> =
            (0..MAX_SESSION_ITEMS + 5).map(|_| d.start("https://x.com/a.jpg", Path::new("/dl"), "a.jpg", |_| false).0).collect();
        assert!(running.iter().all(|&id| d.progress(id, 1, None)));
        assert_eq!(d.items().len(), running.len(), "what is over makes room");
        for id in running {
            d.cancel(id);
        }
        d.start("https://x.com/b.jpg", Path::new("/dl"), "b.jpg", |_| false);
        assert_eq!((d.items().len(), d.items()[0].file_name.as_str()), (MAX_SESSION_ITEMS, "b.jpg"));
        let left = d.items()[0].id;
        d.cancel(left);
    }

    #[test]
    fn pause_resume_cancel_and_detailed_progress() {
        let mut d = Downloads::new();
        let (id, _) = d.start_at("https://x.com/game.iso", PathBuf::from("/dl/game.iso"), Some(10_000), true);
        assert!(d.get(id).unwrap().accelerated);
        assert_eq!(d.active_count(), 1);

        d.progress_detailed(id, 4_000, Some(10_000), 2_000, Some(3), 4);
        let item = d.get(id).unwrap();
        assert_eq!(item.received, 4_000);
        assert_eq!(item.speed_bps, 2_000);
        assert_eq!(item.eta_secs, Some(3));
        assert_eq!(item.segments, 4);

        assert!(d.set_paused(id, true));
        let item = d.get(id).unwrap();
        assert_eq!(item.state, DownloadState::Paused);
        assert_eq!(item.speed_bps, 0);
        assert_eq!(item.eta_secs, None);
        assert_eq!(d.active_count(), 1, "paused downloads remain active");

        assert!(d.set_paused(id, false));
        assert_eq!(d.get(id).unwrap().state, DownloadState::InProgress);

        assert_eq!(d.cancel(id).unwrap().state, DownloadState::Cancelled);
        assert_eq!(d.active_count(), 0);
        // Reserved path is released on cancel.
        let path = d.reserve_unique_path(Path::new("/dl"), "game.iso", "https://x.com/game.iso", |_| false);
        assert_eq!(path, PathBuf::from("/dl/game.iso"));
    }

    #[test]
    fn open_when_done_and_error_respect_download_state() {
        let mut d = Downloads::new();
        let (id, _) = d.start_at("https://x.com/app.exe", PathBuf::from("/dl/app.exe"), Some(100), false);
        assert!(!d.get(id).unwrap().open_when_done);
        assert_eq!(d.toggle_open_when_done(id), Some(true));
        assert!(d.get(id).unwrap().open_when_done);

        // Still toggleable while paused.
        assert!(d.set_paused(id, true));
        assert_eq!(d.toggle_open_when_done(id), Some(false));
        assert_eq!(d.toggle_open_when_done(id), Some(true));

        // Missing id is ignored.
        assert_eq!(d.toggle_open_when_done(999), None);

        // Completing preserves flag until consumed via take_open_when_done, and refuses further toggles.
        d.set_error(id, Some("stale".into()));
        d.finish(id, true, None);
        assert_eq!(d.get(id).unwrap().error, None);
        assert_eq!(d.toggle_open_when_done(id), None);
        assert!(d.take_open_when_done(id));
        assert!(!d.take_open_when_done(id));

        // Failed download clears open_when_done, stores error, and rejects toggles.
        let (fail_id, _) = d.start_at("https://x.com/bad.exe", PathBuf::from("/dl/bad.exe"), Some(50), false);
        assert_eq!(d.toggle_open_when_done(fail_id), Some(true));
        d.finish(fail_id, false, None);
        d.set_error(fail_id, Some("HTTP status 404".into()));
        let failed = d.get(fail_id).unwrap();
        assert!(!failed.open_when_done);
        assert_eq!(failed.error.as_deref(), Some("HTTP status 404"));
        assert_eq!(d.toggle_open_when_done(fail_id), None);

        // Cancelled download clears open_when_done and error, and rejects toggles.
        let (cancel_id, _) = d.start_at("https://x.com/c.exe", PathBuf::from("/dl/c.exe"), Some(50), false);
        assert_eq!(d.toggle_open_when_done(cancel_id), Some(true));
        d.set_error(cancel_id, Some("temp".into()));
        d.cancel(cancel_id);
        let cancelled = d.get(cancel_id).unwrap();
        assert!(!cancelled.open_when_done);
        assert_eq!(cancelled.error, None);
        assert_eq!(d.toggle_open_when_done(cancel_id), None);
    }

    #[test]
    fn a_finished_file_cannot_be_cancelled_any_more() {
        let mut d = Downloads::new();
        let (id, path) = d.start("https://x.com/a.zip", Path::new("/dl"), "a.zip", |_| false);
        d.finish(id, true, None);
        assert!(d.cancel(id).is_none(), "the click came a moment late");
        assert_eq!((d.get(id).unwrap().state, &d.get(id).unwrap().path), (DownloadState::Completed, &path));
    }

    #[test]
    fn two_windows_never_give_the_same_id() {
        let (mut a, mut b) = (Downloads::new(), Downloads::new());
        let mut ids: Vec<u64> = (0..4).map(|n| if n % 2 == 0 { &mut a } else { &mut b }.start_at("https://x.com/", "/dl/a".into(), None, false).0).collect();
        ids.dedup();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), 4);
    }

    #[test]
    fn two_windows_never_write_to_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let named = |name: &str| dir.path().join(name);
        let (mut a, mut b) = (Downloads::new(), Downloads::new());
        let start = |d: &mut Downloads| d.start("https://a.test/setup.exe", dir.path(), "setup.exe", is_spoken_for);
        let (first, path) = start(&mut a);
        assert_eq!(path, named("setup.exe"));
        assert_eq!(start(&mut b).1, named("setup (1).exe"), "nothing is on the disk yet");
        assert_eq!(b.reserve_unique_path(dir.path(), "setup.exe", "", is_spoken_for), named("setup (2).exe"));
        let chosen = |d: &mut Downloads, name: &str| {
            let (id, path) = d.start_at("https://a.test/", named(name), None, false);
            d.cancel(id);
            path
        };
        assert_eq!(chosen(&mut b, "setup.exe"), named("setup (2).exe"), "chosen in the dialog");
        assert_eq!(chosen(&mut b, "other.exe"), named("other.exe"));
        a.cancel(first);
        let (again, path) = start(&mut b);
        assert_eq!(path, named("setup.exe"), "it is free again");
        a.finish(first, false, None);
        assert_eq!(chosen(&mut a, "setup.exe"), named("setup (2).exe"), "the end of the old one comes late");
        b.finish(again, false, None);
        assert_eq!(chosen(&mut a, "setup.exe"), named("setup.exe"));
        let close = |d: &mut Downloads| {
            let running: Vec<u64> = d.items().iter().filter(|d| is_running(d)).map(|d| d.id).collect();
            running.into_iter().for_each(|id| assert!(d.finish(id, false, None).is_some()));
        };
        close(&mut b);
        assert_eq!(start(&mut a).1, named("setup.exe"), "that window closed");
        close(&mut a);
        // A whole file that could not get its name is never replaced by the next one.
        std::fs::write(named("setup.exe.gwpart"), "whole").unwrap();
        assert_eq!(start(&mut a).1, named("setup (1).exe"));
        assert_eq!(chosen(&mut b, "setup.exe"), named("setup (2).exe"), "the dialog doesn't show it");
        close(&mut a);
    }

    #[test]
    fn a_cancelled_download_tells_the_engine_to_stop() {
        let mut d = Downloads::new();
        let (id, _) = d.start("https://a.test/f.bin", Path::new("/tmp"), "f.bin", |_| false);
        assert!(d.progress(id, 10, Some(100)));
        d.cancel(id);
        assert!(!d.progress(id, 20, Some(100)));
        assert_eq!(d.get(id).unwrap().received, 10);
        // The engine reports the end of the transfer after the cancel: the state must not change.
        d.finish(id, true, None);
        assert_eq!(d.get(id).unwrap().state, DownloadState::Cancelled);
    }

    #[test]
    fn only_our_own_engine_offers_pause() {
        let mut d = Downloads::new();
        let (native, _) = d.start("https://a.test/f.bin", Path::new("/tmp"), "f.bin", |_| false);
        let (own, _) = d.start_at("https://a.test/g.bin", PathBuf::from("/tmp/g.bin"), None, true);
        d.allow_pause(own);
        assert!(!d.get(native).unwrap().can_pause);
        assert!(d.get(own).unwrap().can_pause);
    }

    #[test]
    fn a_silent_server_is_not_waited_for_without_end() {
        let dir = tempfile::tempdir().unwrap();
        let mut d = Downloads::default();
        let mut add = |name: &str, received, total| {
            let (id, _) = d.start("https://example.org/get", dir.path(), name, |_| false);
            d.progress(id, received, total);
            id
        };
        let one_percent = add("a.torrent", 400, Some(40_000));
        let (no_size, whole) = (add("b.zip", 400, None), add("c.zip", 9, Some(9)));
        let (paused, ours, asks) = (add("d", 1, Some(9)), add("e", 1, Some(9)), add("f", 1, Some(9)));
        d.set_paused(paused, true);
        d.ask(asks);
        let now = Instant::now();
        let soon = |d: &Downloads, after| d.silent(now + after, |id| id == ours);
        let (none, next) = soon(&d, Duration::ZERO);
        assert!(none.is_empty() && next.is_some_and(|at| at <= now + crate::downloader::SILENCE), "{none:?}");
        assert_eq!(soon(&d, crate::downloader::SILENCE).0, [one_percent]);
        let (late, never) = soon(&d, LONG_SILENCE);
        assert_eq!((late, never), (vec![no_size, one_percent], None), "{whole} is only waiting for its name");

        // The row begins anew, and what the engine says about the old one doesn't count.
        let path = d.get(one_percent).unwrap().path.clone();
        let anew = d.begin_anew(one_percent).unwrap();
        assert!(!d.progress(one_percent, 500, Some(40_000)) && d.finish(one_percent, false, None).is_none());
        let row = d.get(anew).unwrap();
        assert_eq!((row.received, row.state, &row.path), (0, DownloadState::InProgress, &path));
        assert!(!d.silent(Instant::now(), |_| false).0.contains(&anew));
        assert_eq!(d.begin_anew(whole + 1000), None);
    }
}
