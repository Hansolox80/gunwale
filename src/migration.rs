//! Browser data migration (auto-detect Chromium & Gecko profiles, safe temp-copy
//! SQLite readers, Netscape Bookmarks HTML import/export, and portable JSON
//! settings bundles).
//!
//! Nothing runs at startup and nothing allocates until a function here is
//! explicitly called. Live browser databases are never opened in place: every
//! SQLite read copies the database (and any `-wal`/`-shm` sidecars) to a unique
//! temporary location guarded by an RAII cleaner, and opens only that copy
//! read-only.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::config::{Config, KeywordEngine, MAX_QUICK_LINKS, QuickLink, Session};
use crate::favicons;
use crate::navigation;
use crate::owner_only;
pub use crate::storage::DuplicatePolicy;
use crate::storage::{
    Bookmark, BookmarkFolder, HistoryEntry, ImportBookmark, ImportFolder, unix_now,
};

mod open_tabs;

/// Seconds between the Windows/WebKit epoch (`1601-01-01`) and Unix epoch (`1970-01-01`).
const WEBKIT_EPOCH_OFFSET_SECS: i64 = 11_644_473_600;

/// Safety cap for history rows imported in one operation.
pub const MAX_IMPORT_HISTORY: usize = 5_000;

/// Maximum `Preferences` / `Bookmarks` / backup JSON size accepted (32 MB).
const MAX_JSON_BYTES: u64 = 32 * 1024 * 1024;

/// Current version of the portable JSON backup format.
pub const PORTABLE_FORMAT_VERSION: u32 = 1;

/// Maximum folder nesting depth walked in Chromium bookmark trees.
const MAX_BOOKMARK_DEPTH: usize = 64;

/// What a Chromium browser saves on this computer, and what belongs to the account of the person.
const CHROMIUM_BOOKMARKS: [&str; 2] = ["Bookmarks", "AccountBookmarks"];

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);
static BATCH_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Generate a unique import batch ID combining current Unix millis and a monotonic counter.
pub fn generate_import_batch_id() -> String {
    let seq = BATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
    let millis = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    format!("import-{millis}-{seq}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BrowserFamily {
    Chromium,
    Gecko,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedBrowser {
    pub id: String,
    pub name: String,
    pub profile_name: String,
    pub icon_id: String,
    pub family: BrowserFamily,
    pub profile_path: PathBuf,
    pub has_bookmarks: bool,
    pub has_history: bool,
    pub has_top_sites: bool,
    pub has_search_engines: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HistoryRange {
    Days30,
    #[default]
    Days90,
    All,
}

impl HistoryRange {
    /// Unix-seconds lower bound (`last_visit >= cutoff`), or `None` for [`HistoryRange::All`].
    pub fn cutoff_unix(self, now: i64) -> Option<i64> {
        match self {
            Self::Days30 => Some(now.saturating_sub(30 * 24 * 3600)),
            Self::Days90 => Some(now.saturating_sub(90 * 24 * 3600)),
            Self::All => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImportOptions {
    pub bookmarks: bool,
    pub preserve_folders: bool,
    pub history: bool,
    pub history_range: HistoryRange,
    pub quick_links: bool,
    pub search_engines: bool,
    pub tabs: bool,
    pub duplicate_policy: DuplicatePolicy,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedSearchEngine {
    #[serde(flatten)]
    pub engine: KeywordEngine,
    pub is_default: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BrowserPreview {
    pub browser_id: String,
    pub history_range: HistoryRange,
    pub bookmarks_count: usize,
    pub folders_count: usize,
    pub history_count: usize,
    pub quick_links_count: usize,
    pub search_engines_count: usize,
    pub tabs_count: usize,
    pub detected_default_search: Option<DetectedSearchEngine>,
    /// As in [`Found`].
    #[serde(skip)]
    pub unread: Vec<&'static str>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BookmarkTree {
    pub folders: Vec<ImportFolder>,
    pub bookmarks: Vec<ImportBookmark>,
    /// Bookmarks that stay behind: an address that is there already, or that is not of a web page.
    pub left_out: usize,
}

impl BookmarkTree {
    /// Whether the address is one to bring. Counts it as left out otherwise.
    fn takes(&mut self, url: &str, seen: &mut HashSet<String>) -> bool {
        let new = is_http_url(url) && seen.insert(url.to_string());
        self.left_out += usize::from(!new);
        new
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedHistoryEntry {
    pub url: String,
    pub title: String,
    pub visit_count: i64,
    pub last_visit: i64,
}

/// What a browser has for the person: read, and not saved yet.
#[derive(Debug, Clone, Default)]
pub struct Found {
    pub folders: Vec<ImportFolder>,
    pub bookmarks: Vec<ImportBookmark>,
    /// See [`BookmarkTree::left_out`].
    pub left_out: usize,
    pub history: Vec<HistoryEntry>,
    pub quick_links: Vec<QuickLink>,
    pub search_engines: Vec<DetectedSearchEngine>,
    /// The tabs that are open there, of all windows.
    pub tabs: Session,
    /// What could not be read, by the keys of `settings.migration` that name it.
    pub unread: Vec<&'static str>,
}

/// Portable settings + userscripts export bundle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PortableBackup<C: Default = Config> {
    pub format_version: u32,
    pub config: C,
    pub userscripts: serde_json::Value,
}

impl<C: Default> Default for PortableBackup<C> {
    fn default() -> Self {
        Self {
            format_version: PORTABLE_FORMAT_VERSION,
            config: C::default(),
            userscripts: serde_json::Value::Array(Vec::new()),
        }
    }
}

// ---------------------------------------------------------------------------
// Timestamp & URL helpers
// ---------------------------------------------------------------------------

fn webkit_to_unix_secs(micros: i64) -> i64 {
    if micros <= 0 {
        return 0;
    }
    (micros / 1_000_000).saturating_sub(WEBKIT_EPOCH_OFFSET_SECS).max(0)
}

fn prtime_to_unix_secs(micros: i64) -> i64 {
    if micros <= 0 { 0 } else { micros / 1_000_000 }
}

fn is_http_url(url: &str) -> bool {
    let b = url.as_bytes();
    let has_scheme = (b.len() > 7 && b[..7].eq_ignore_ascii_case(b"http://"))
        || (b.len() > 8 && b[..8].eq_ignore_ascii_case(b"https://"));
    has_scheme && Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some())
}

fn read_text_capped(path: &Path, max_bytes: u64) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
    if meta.len() > max_bytes {
        return Err(format!("{} exceeds {max_bytes} byte limit", path.display()));
    }
    fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn slugify(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev_dash = false;
    for c in text.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() { "profile".to_string() } else { out }
}

// ---------------------------------------------------------------------------
// Safe temp-copy SQLite reader
// ---------------------------------------------------------------------------

fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os: OsString = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

/// The folder for temporary files can be everybody's, and the original can be open to others.
fn copy_for_us(from: &Path, to: &Path) -> std::io::Result<()> {
    std::io::copy(&mut fs::File::open(from)?, &mut owner_only::create_new_file(to)?).map(drop)
}

/// How the copies are named. One stays behind when the browser is ended in the middle of an import.
const COPY_PREFIX: &str = "gunwale-import-";

fn remove_old_copies(folder: &Path) {
    // Another window may be importing right now.
    let Some(hour_ago) = SystemTime::now().checked_sub(std::time::Duration::from_secs(3600)) else { return };
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.file_name().to_str().is_some_and(|name| name.starts_with(COPY_PREFIX))
            && entry.metadata().and_then(|data| data.modified()).is_ok_and(|at| at < hour_ago)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// RAII guard that removes the temporary SQLite copy and its WAL/SHM sidecars
/// when dropped (including on error or panic).
struct TempSqliteGuard {
    db_path: PathBuf,
    wal_path: PathBuf,
    shm_path: PathBuf,
}

impl TempSqliteGuard {
    fn copy_from(source: &Path) -> Result<Self, String> {
        if !source.is_file() {
            return Err(format!("database file does not exist: {}", source.display()));
        }
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let pid = std::process::id();
        let folder = std::env::temp_dir();
        static TIDY: std::sync::Once = std::sync::Once::new();
        TIDY.call_once(|| remove_old_copies(&folder));
        let base = folder.join(format!("{COPY_PREFIX}{pid}-{seq}-{nanos}.sqlite"));
        let guard =
            Self { wal_path: append_suffix(&base, "-wal"), shm_path: append_suffix(&base, "-shm"), db_path: base };

        copy_for_us(source, &guard.db_path).map_err(|e| format!("could not copy {}: {e}", source.display()))?;

        // Copy WAL and SHM sidecars when present so uncommitted WAL pages are
        // visible without ever touching the source browser's files.
        let src_wal = append_suffix(source, "-wal");
        if src_wal.is_file()
            && let Err(e) = copy_for_us(&src_wal, &guard.wal_path)
        {
            tracing::debug!("could not copy WAL sidecar {}: {e}", src_wal.display());
        }
        let src_shm = append_suffix(source, "-shm");
        if src_shm.is_file()
            && let Err(e) = copy_for_us(&src_shm, &guard.shm_path)
        {
            tracing::debug!("could not copy SHM sidecar {}: {e}", src_shm.display());
        }

        Ok(guard)
    }
}

impl Drop for TempSqliteGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.shm_path);
        let _ = fs::remove_file(&self.wal_path);
        let _ = fs::remove_file(&self.db_path);
    }
}

/// Safely open a SQLite database by copying it (plus `-wal`/`-shm` sidecars) to
/// a unique temporary file, opening the copy read-only, running `f`, and always
/// deleting the temporary files afterwards.
pub fn with_temp_sqlite_copy<T>(
    source: &Path,
    f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
) -> Result<T, String> {
    let guard = TempSqliteGuard::copy_from(source)?;
    let result = {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(&guard.db_path, flags)
            .map_err(|e| format!("could not open sqlite copy of {}: {e}", source.display()))?;
        f(&conn).map_err(|e| format!("sqlite query failed on {}: {e}", source.display()))
    };
    drop(guard);
    result
}

// ---------------------------------------------------------------------------
// Auto-detection
// ---------------------------------------------------------------------------

struct BrowserRoot {
    slug: &'static str,
    name: &'static str,
    family: BrowserFamily,
    path: PathBuf,
    flat_profile: bool,
}

/// Scan standard OS profile locations for installed Chromium- and Gecko-based
/// browsers that have bookmarks or history available to import.
pub fn detect_browsers() -> Vec<DetectedBrowser> {
    scan_roots(platform_browser_roots())
}

fn scan_roots(roots: Vec<BrowserRoot>) -> Vec<DetectedBrowser> {
    let mut found = Vec::new();
    let mut seen_ids = HashSet::new();

    for root in roots {
        match root.family {
            BrowserFamily::Chromium => {
                scan_chromium_root(root.slug, root.name, &root.path, root.flat_profile, &mut found, &mut seen_ids);
            }
            BrowserFamily::Gecko => {
                scan_gecko_root(root.slug, root.name, &root.path, &mut found, &mut seen_ids);
            }
        }
    }

    found
}

fn push_unique_browser(out: &mut Vec<DetectedBrowser>, seen_ids: &mut HashSet<String>, mut browser: DetectedBrowser) {
    if !seen_ids.insert(browser.id.clone()) {
        let base = browser.id.clone();
        let mut n = 2usize;
        while !seen_ids.insert(format!("{base}-{n}")) {
            n += 1;
        }
        browser.id = format!("{base}-{n}");
    }
    out.push(browser);
}

fn read_chromium_local_state_profiles(root: &Path) -> (Vec<String>, HashMap<String, String>) {
    let mut dirs = Vec::new();
    let mut names = HashMap::new();
    let local_state = root.join("Local State");
    let Ok(text) = read_text_capped(&local_state, MAX_JSON_BYTES) else {
        return (dirs, names);
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
        return (dirs, names);
    };
    let Some(cache) = val.get("profile").and_then(|p| p.get("info_cache")).and_then(|c| c.as_object()) else {
        return (dirs, names);
    };
    for (dir_name, info) in cache {
        if dir_name.is_empty() || dir_name.contains('/') || dir_name.contains('\\') || dir_name == ".." {
            continue;
        }
        dirs.push(dir_name.clone());
        let friendly = info
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| info.get("user_name").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()));
        if let Some(label) = friendly {
            names.insert(dir_name.clone(), label.to_string());
        }
    }
    sort_chromium_profile_dirs(&mut dirs);
    (dirs, names)
}

fn sort_chromium_profile_dirs(dirs: &mut [String]) {
    let rank = |name: &str| -> (u8, Option<usize>, String) {
        if name == "Default" {
            (0, Some(0), name.to_string())
        } else if let Some(rest) = name.strip_prefix("Profile ")
            && let Ok(n) = rest.parse::<usize>()
        {
            (1, Some(n), name.to_string())
        } else {
            (2, None, name.to_ascii_lowercase())
        }
    };
    dirs.sort_by_key(|d| rank(d));
}

fn is_skipped_chromium_dir(name: &str) -> bool {
    name.eq_ignore_ascii_case("System Profile") || name.eq_ignore_ascii_case("Guest Profile")
}

fn chromium_profile_capabilities(profile_dir: &Path) -> (bool, bool, bool, bool) {
    let has_bookmarks = CHROMIUM_BOOKMARKS.iter().any(|name| profile_dir.join(name).is_file());
    let has_history = profile_dir.join("History").is_file();
    let has_top_sites = profile_dir.join("Top Sites").is_file() || has_history;
    let has_search_engines = profile_dir.join("Web Data").is_file();
    (has_bookmarks, has_history, has_top_sites, has_search_engines)
}

fn read_chromium_profile_display_name(
    profile_dir: &Path,
    dir_name: &str,
    local_state_names: &HashMap<String, String>,
) -> String {
    if let Some(name) = local_state_names.get(dir_name)
        && !name.trim().is_empty()
    {
        return name.trim().to_string();
    }
    let prefs = profile_dir.join("Preferences");
    if let Ok(text) = read_text_capped(&prefs, MAX_JSON_BYTES)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(name) = val.get("profile").and_then(|p| p.get("name")).and_then(|n| n.as_str())
    {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    dir_name.to_string()
}

fn scan_chromium_root(
    slug: &str,
    name: &str,
    root: &Path,
    flat_profile: bool,
    out: &mut Vec<DetectedBrowser>,
    seen_ids: &mut HashSet<String>,
) {
    if !root.is_dir() {
        return;
    }

    let (state_dirs, local_state_names) = read_chromium_local_state_profiles(root);

    if flat_profile {
        let (has_bookmarks, has_history, has_top_sites, has_search_engines) = chromium_profile_capabilities(root);
        if has_bookmarks || has_history {
            let profile_name = read_chromium_profile_display_name(root, "Default", &local_state_names);
            push_unique_browser(
                out,
                seen_ids,
                DetectedBrowser {
                    id: format!("{slug}:default"),
                    name: name.to_string(),
                    profile_name,
                    icon_id: slug.to_string(),
                    family: BrowserFamily::Chromium,
                    profile_path: root.to_path_buf(),
                    has_bookmarks,
                    has_history,
                    has_top_sites,
                    has_search_engines,
                },
            );
            return;
        }
    }

    let mut candidates = state_dirs;
    let mut seen_dirs: HashSet<String> = candidates.iter().cloned().collect();
    if let Ok(entries) = fs::read_dir(root) {
        let mut extra = Vec::new();
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let Some(dir_name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if is_skipped_chromium_dir(&dir_name) || seen_dirs.contains(&dir_name) {
                continue;
            }
            if dir_name == "Default" || dir_name.starts_with("Profile ") {
                extra.push(dir_name);
            }
        }
        sort_chromium_profile_dirs(&mut extra);
        for d in extra {
            if seen_dirs.insert(d.clone()) {
                candidates.push(d);
            }
        }
    }
    sort_chromium_profile_dirs(&mut candidates);

    for dir_name in candidates {
        if is_skipped_chromium_dir(&dir_name) {
            continue;
        }
        let profile_dir = root.join(&dir_name);
        if !profile_dir.is_dir() {
            continue;
        }
        let (has_bookmarks, has_history, has_top_sites, has_search_engines) =
            chromium_profile_capabilities(&profile_dir);
        if !has_bookmarks && !has_history {
            continue;
        }
        let profile_name = read_chromium_profile_display_name(&profile_dir, &dir_name, &local_state_names);
        push_unique_browser(
            out,
            seen_ids,
            DetectedBrowser {
                id: format!("{slug}:{}", slugify(&dir_name)),
                name: name.to_string(),
                profile_name,
                icon_id: slug.to_string(),
                family: BrowserFamily::Chromium,
                profile_path: profile_dir,
                has_bookmarks,
                has_history,
                has_top_sites,
                has_search_engines,
            },
        );
    }
}

/// As bytes: `text` comes from files of other programs, and the prefix can end inside a letter of it.
fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.as_bytes().get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix.as_bytes()))
}

fn parse_gecko_profiles_ini(root: &Path, ini: &str) -> Vec<(String, PathBuf)> {
    parse_gecko_profiles_ini_detailed(root, ini).into_iter().map(|(label, path, _)| (label, path)).collect()
}

fn parse_gecko_profiles_ini_detailed(root: &Path, ini: &str) -> Vec<(String, PathBuf, bool)> {
    let mut results = Vec::new();
    let mut in_profile = false;
    let mut name: Option<String> = None;
    let mut path: Option<String> = None;
    let mut is_relative = true;
    let mut is_default = false;

    let flush = |results: &mut Vec<(String, PathBuf, bool)>,
                 name: &mut Option<String>,
                 path: &mut Option<String>,
                 is_relative: &mut bool,
                 is_default: &mut bool| {
        if let Some(raw_path) = path.take() {
            let normalized = raw_path.trim().replace('\\', "/");
            if !normalized.is_empty() {
                let resolved = if *is_relative {
                    let mut p = root.to_path_buf();
                    for seg in normalized.split('/').filter(|s| !s.is_empty() && *s != ".") {
                        if seg == ".." {
                            *name = None;
                            *is_relative = true;
                            *is_default = false;
                            return;
                        }
                        p.push(seg);
                    }
                    p
                } else {
                    PathBuf::from(raw_path.trim())
                };
                let label = name
                    .take()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| resolved.file_name().and_then(|n| n.to_str()).map(|s| s.to_string()))
                    .unwrap_or_else(|| "default".to_string());
                results.push((label, resolved, *is_default));
            }
        }
        *name = None;
        *is_relative = true;
        *is_default = false;
    };

    for line in ini.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if in_profile {
                flush(&mut results, &mut name, &mut path, &mut is_relative, &mut is_default);
            }
            let section = &line[1..line.len() - 1];
            in_profile = starts_with_ignore_case(section, "profile");
            continue;
        }
        if !in_profile {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let k = k.trim();
            let v = v.trim();
            if k.eq_ignore_ascii_case("name") {
                name = Some(v.to_string());
            } else if k.eq_ignore_ascii_case("path") {
                path = Some(v.to_string());
            } else if k.eq_ignore_ascii_case("isrelative") {
                is_relative = v != "0";
            } else if k.eq_ignore_ascii_case("default") {
                is_default = v == "1";
            }
        }
    }
    if in_profile {
        flush(&mut results, &mut name, &mut path, &mut is_relative, &mut is_default);
    }
    // Place explicit Default=1 profile(s) first while keeping relative order.
    results.sort_by_key(|(_, _, def)| !*def);
    results
}

fn scan_gecko_root(
    slug: &str,
    name: &str,
    root: &Path,
    out: &mut Vec<DetectedBrowser>,
    seen_ids: &mut HashSet<String>,
) {
    if !root.is_dir() {
        return;
    }

    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();

    let ini_path = root.join("profiles.ini");
    if ini_path.is_file()
        && let Ok(ini) = read_text_capped(&ini_path, 512 * 1024)
    {
        candidates.extend(parse_gecko_profiles_ini(root, &ini));
    }

    // Fallback directory scan (covers installs without profiles.ini or extra profiles).
    for scan_dir in [root.to_path_buf(), root.join("Profiles")] {
        if let Ok(entries) = fs::read_dir(&scan_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_dir() && p.join("places.sqlite").is_file() {
                    let label = p.file_name().and_then(|n| n.to_str()).unwrap_or("default").to_string();
                    candidates.push((label, p));
                }
            }
        }
    }

    for (label, profile_dir) in candidates {
        if !profile_dir.join("places.sqlite").is_file() {
            continue;
        }
        let canon = fs::canonicalize(&profile_dir).unwrap_or_else(|_| profile_dir.clone());
        if !seen_paths.insert(canon) {
            continue;
        }
        let dir_slug = profile_dir.file_name().and_then(|n| n.to_str()).map(slugify).unwrap_or_else(|| slugify(&label));
        push_unique_browser(
            out,
            seen_ids,
            DetectedBrowser {
                id: format!("{slug}:{dir_slug}"),
                name: name.to_string(),
                profile_name: label,
                icon_id: slug.to_string(),
                family: BrowserFamily::Gecko,
                profile_path: profile_dir,
                has_bookmarks: true,
                has_history: true,
                has_top_sites: true,
                has_search_engines: false,
            },
        );
    }
}

#[cfg(target_os = "windows")]
fn platform_browser_roots() -> Vec<BrowserRoot> {
    let mut roots = Vec::new();
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let roaming = std::env::var_os("APPDATA").map(PathBuf::from);

    if let Some(ref l) = local {
        roots.push(BrowserRoot {
            slug: "chrome",
            name: "Google Chrome",
            family: BrowserFamily::Chromium,
            path: l.join("Google").join("Chrome").join("User Data"),
            flat_profile: false,
        });
        roots.push(BrowserRoot {
            slug: "edge",
            name: "Microsoft Edge",
            family: BrowserFamily::Chromium,
            path: l.join("Microsoft").join("Edge").join("User Data"),
            flat_profile: false,
        });
        roots.push(BrowserRoot {
            slug: "brave",
            name: "Brave",
            family: BrowserFamily::Chromium,
            path: l.join("BraveSoftware").join("Brave-Browser").join("User Data"),
            flat_profile: false,
        });
        roots.push(BrowserRoot {
            slug: "vivaldi",
            name: "Vivaldi",
            family: BrowserFamily::Chromium,
            path: l.join("Vivaldi").join("User Data"),
            flat_profile: false,
        });
        roots.push(BrowserRoot {
            slug: "chromium",
            name: "Chromium",
            family: BrowserFamily::Chromium,
            path: l.join("Chromium").join("User Data"),
            flat_profile: false,
        });
        roots.push(BrowserRoot {
            slug: "helium",
            name: "Helium",
            family: BrowserFamily::Chromium,
            path: l.join("imput").join("Helium").join("User Data"),
            flat_profile: false,
        });
        // Arc on Windows (MSIX package under %LOCALAPPDATA%\Packages\TheBrowserCompany.Arc_*).
        let packages = l.join("Packages");
        if let Ok(entries) = fs::read_dir(&packages) {
            for entry in entries.flatten() {
                let fname = entry.file_name();
                let Some(s) = fname.to_str() else { continue };
                if starts_with_ignore_case(s, "TheBrowserCompany.Arc_") {
                    let arc_user_data = entry.path().join("LocalCache").join("Local").join("Arc").join("User Data");
                    if arc_user_data.is_dir() {
                        roots.push(BrowserRoot {
                            slug: "arc",
                            name: "Arc",
                            family: BrowserFamily::Chromium,
                            path: arc_user_data,
                            flat_profile: false,
                        });
                    }
                }
            }
        }
    }

    if let Some(ref r) = roaming {
        roots.push(BrowserRoot {
            slug: "opera",
            name: "Opera",
            family: BrowserFamily::Chromium,
            path: r.join("Opera Software").join("Opera Stable"),
            flat_profile: true,
        });
        roots.push(BrowserRoot {
            slug: "opera-gx",
            name: "Opera GX",
            family: BrowserFamily::Chromium,
            path: r.join("Opera Software").join("Opera GX Stable"),
            flat_profile: true,
        });
        roots.push(BrowserRoot {
            slug: "firefox",
            name: "Mozilla Firefox",
            family: BrowserFamily::Gecko,
            path: r.join("Mozilla").join("Firefox"),
            flat_profile: false,
        });
        roots.push(BrowserRoot {
            slug: "librewolf",
            name: "LibreWolf",
            family: BrowserFamily::Gecko,
            path: r.join("librewolf"),
            flat_profile: false,
        });
        roots.push(BrowserRoot {
            slug: "waterfox",
            name: "Waterfox",
            family: BrowserFamily::Gecko,
            path: r.join("Waterfox"),
            flat_profile: false,
        });
        roots.push(BrowserRoot {
            slug: "zen",
            name: "Zen Browser",
            family: BrowserFamily::Gecko,
            path: r.join("zen"),
            flat_profile: false,
        });
    }

    roots
}

#[cfg(target_os = "macos")]
fn platform_browser_roots() -> Vec<BrowserRoot> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let app_support = home.join("Library").join("Application Support");
    vec![
        BrowserRoot {
            slug: "chrome",
            name: "Google Chrome",
            family: BrowserFamily::Chromium,
            path: app_support.join("Google").join("Chrome"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "edge",
            name: "Microsoft Edge",
            family: BrowserFamily::Chromium,
            path: app_support.join("Microsoft Edge"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "brave",
            name: "Brave",
            family: BrowserFamily::Chromium,
            path: app_support.join("BraveSoftware").join("Brave-Browser"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "opera",
            name: "Opera",
            family: BrowserFamily::Chromium,
            path: app_support.join("com.operasoftware.Opera"),
            flat_profile: true,
        },
        BrowserRoot {
            slug: "opera-gx",
            name: "Opera GX",
            family: BrowserFamily::Chromium,
            path: app_support.join("com.operasoftware.OperaGX"),
            flat_profile: true,
        },
        BrowserRoot {
            slug: "vivaldi",
            name: "Vivaldi",
            family: BrowserFamily::Chromium,
            path: app_support.join("Vivaldi"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "chromium",
            name: "Chromium",
            family: BrowserFamily::Chromium,
            path: app_support.join("Chromium"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "helium",
            name: "Helium",
            family: BrowserFamily::Chromium,
            path: app_support.join("net.imput.helium"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "arc",
            name: "Arc",
            family: BrowserFamily::Chromium,
            path: app_support.join("Arc").join("User Data"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "firefox",
            name: "Mozilla Firefox",
            family: BrowserFamily::Gecko,
            path: app_support.join("Firefox"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "librewolf",
            name: "LibreWolf",
            family: BrowserFamily::Gecko,
            path: app_support.join("LibreWolf"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "waterfox",
            name: "Waterfox",
            family: BrowserFamily::Gecko,
            path: app_support.join("Waterfox"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "zen",
            name: "Zen Browser",
            family: BrowserFamily::Gecko,
            path: app_support.join("zen"),
            flat_profile: false,
        },
    ]
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn platform_browser_roots() -> Vec<BrowserRoot> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| home.join(".config"));
    browser_roots_in(&home, &config)
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn browser_roots_in(home: &Path, config: &Path) -> Vec<BrowserRoot> {
    let firefox = |path| BrowserRoot {
        slug: "firefox",
        name: "Mozilla Firefox",
        family: BrowserFamily::Gecko,
        path,
        flat_profile: false,
    };
    vec![
        BrowserRoot {
            slug: "chrome",
            name: "Google Chrome",
            family: BrowserFamily::Chromium,
            path: config.join("google-chrome"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "edge",
            name: "Microsoft Edge",
            family: BrowserFamily::Chromium,
            path: config.join("microsoft-edge"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "brave",
            name: "Brave",
            family: BrowserFamily::Chromium,
            path: config.join("BraveSoftware").join("Brave-Browser"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "opera",
            name: "Opera",
            family: BrowserFamily::Chromium,
            path: config.join("opera"),
            flat_profile: true,
        },
        BrowserRoot {
            slug: "opera-gx",
            name: "Opera GX",
            family: BrowserFamily::Chromium,
            path: config.join("opera-gx"),
            flat_profile: true,
        },
        BrowserRoot {
            slug: "vivaldi",
            name: "Vivaldi",
            family: BrowserFamily::Chromium,
            path: config.join("vivaldi"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "chromium",
            name: "Chromium",
            family: BrowserFamily::Chromium,
            path: config.join("chromium"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "helium",
            name: "Helium",
            family: BrowserFamily::Chromium,
            path: config.join("net.imput.helium"),
            flat_profile: false,
        },
        // Snap and Flatpak keep each app's files in a folder of its own.
        BrowserRoot {
            slug: "chromium",
            name: "Chromium",
            family: BrowserFamily::Chromium,
            path: home.join("snap/chromium/common/chromium"),
            flat_profile: false,
        },
        firefox(home.join(".mozilla/firefox")),
        // New profiles since Firefox 147.
        firefox(config.join("mozilla/firefox")),
        firefox(home.join("snap/firefox/common/.mozilla/firefox")),
        firefox(home.join("snap/firefox/common/.config/mozilla/firefox")),
        firefox(home.join(".var/app/org.mozilla.firefox/.mozilla/firefox")),
        firefox(home.join(".var/app/org.mozilla.firefox/config/mozilla/firefox")),
        BrowserRoot {
            slug: "librewolf",
            name: "LibreWolf",
            family: BrowserFamily::Gecko,
            path: home.join(".librewolf"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "waterfox",
            name: "Waterfox",
            family: BrowserFamily::Gecko,
            path: home.join(".waterfox"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "zen",
            name: "Zen Browser",
            family: BrowserFamily::Gecko,
            path: home.join(".zen"),
            flat_profile: false,
        },
        // New profiles since Zen 1.18.6.
        BrowserRoot {
            slug: "zen",
            name: "Zen Browser",
            family: BrowserFamily::Gecko,
            path: config.join("zen"),
            flat_profile: false,
        },
        BrowserRoot {
            slug: "zen",
            name: "Zen Browser",
            family: BrowserFamily::Gecko,
            path: home.join(".var/app/app.zen_browser.zen/.zen"),
            flat_profile: false,
        },
    ]
}

// ---------------------------------------------------------------------------
// Parsers (Chromium & Firefox)
// ---------------------------------------------------------------------------

/// Parse a Chromium `Bookmarks` JSON file with its folders (`bookmark_bar` is marked
/// `is_toolbar = true`). Keeps only `http://` / `https://` addresses, each one once, converts WebKit
/// timestamps to Unix seconds, and leaves out folders that end up empty.
pub fn parse_chromium_bookmarks_tree(json: &str) -> Result<BookmarkTree, String> {
    let mut tree = BookmarkTree::default();
    add_chromium_bookmarks(json, &mut tree, &mut HashSet::new())?;
    Ok(tree)
}

/// All the bookmarks of a Chromium profile. A new one has no file yet.
fn read_chromium_bookmarks(profile_dir: &Path) -> Result<BookmarkTree, String> {
    let mut tree = BookmarkTree::default();
    let mut seen = HashSet::new();
    for file in CHROMIUM_BOOKMARKS.map(|name| profile_dir.join(name)).iter().filter(|file| file.is_file()) {
        add_chromium_bookmarks(&read_text_capped(file, MAX_JSON_BYTES)?, &mut tree, &mut seen)?;
    }
    Ok(tree)
}

fn add_chromium_bookmarks(json: &str, tree: &mut BookmarkTree, seen: &mut HashSet<String>) -> Result<(), String> {
    let root: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("invalid Chromium bookmarks JSON: {e}"))?;
    let Some(roots) = root.get("roots").and_then(|v| v.as_object()) else {
        return Err("missing 'roots' object in Chromium bookmarks JSON".to_string());
    };
    // Opera has the bar where the others do, and nearly everything else in roots of its own. Its trash
    // and its pinboards stay there.
    let of_opera = roots.get("custom_root");
    for (key, fallback_name, is_toolbar) in [
        ("bookmark_bar", "Bookmarks bar", true),
        ("other", "Other bookmarks", false),
        ("synced", "Mobile bookmarks", false),
        ("userRoot", "Other bookmarks", false),
        ("unsorted", "Unsorted bookmarks", false),
        ("speedDial", "Speed Dials", false),
    ] {
        if let Some(node) = roots.get(key).or_else(|| of_opera?.get(key)) {
            walk_chromium_tree_node(node, None, Some(fallback_name), is_toolbar, 0, tree, seen);
        }
    }
    Ok(())
}

fn walk_chromium_tree_node(
    node: &serde_json::Value,
    parent_index: Option<usize>,
    fallback_folder_name: Option<&str>,
    is_toolbar: bool,
    depth: usize,
    tree: &mut BookmarkTree,
    seen: &mut HashSet<String>,
) {
    if depth > MAX_BOOKMARK_DEPTH {
        return;
    }
    let Some(obj) = node.as_object() else {
        return;
    };
    let kind = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if kind == "url" {
        if let Some(raw_url) = obj.get("url").and_then(|v| v.as_str()) {
            let url = raw_url.trim();
            if tree.takes(url, seen) {
                let title = obj.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                let raw_ts = obj
                    .get("date_added")
                    .and_then(|v| v.as_str().and_then(|s| s.parse::<i64>().ok()).or_else(|| v.as_i64()))
                    .unwrap_or(0);
                tree.bookmarks.push(ImportBookmark {
                    url: url.to_string(),
                    title,
                    added_at: webkit_to_unix_secs(raw_ts),
                    folder_index: parent_index,
                });
            }
        }
        return;
    }
    let Some(children) = obj.get("children").and_then(|v| v.as_array()) else {
        return;
    };
    let folder_name = obj
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(fallback_folder_name)
        .unwrap_or("");

    let folders_before = tree.folders.len();
    let bms_before = tree.bookmarks.len();
    let this_folder_idx = if folder_name.is_empty() {
        parent_index
    } else {
        // The account has a bookmarks bar of its own: the two become one.
        let same = |f: &ImportFolder| f.parent_index.is_none() && f.name == folder_name;
        let known = tree.folders.iter().position(same).filter(|_| depth == 0);
        Some(known.unwrap_or_else(|| {
            tree.folders.push(ImportFolder { parent_index, name: folder_name.to_string(), is_toolbar });
            tree.folders.len() - 1
        }))
    };
    for child in children {
        walk_chromium_tree_node(child, this_folder_idx, None, false, depth + 1, tree, seen);
    }
    // Truncate back if this subtree produced no new valid bookmarks.
    if tree.bookmarks.len() == bms_before {
        tree.folders.truncate(folders_before);
    }
}

/// Read up to `limit` history entries from a Chromium `History` SQLite database
/// via a safe temporary copy, optionally filtered by [`HistoryRange`].
pub fn read_chromium_history_range(
    history_db: &Path,
    range: HistoryRange,
    now: i64,
    limit: usize,
) -> Result<Vec<ImportedHistoryEntry>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let cutoff_wk = range
        .cutoff_unix(now)
        .map(|u| u.saturating_add(WEBKIT_EPOCH_OFFSET_SECS).saturating_mul(1_000_000));
    with_temp_sqlite_copy(history_db, |conn| {
        let mut out = Vec::new();
        let map_row = |r: &rusqlite::Row<'_>| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))
        };
        let collected: Vec<(String, String, i64, i64)> = if let Some(cutoff) = cutoff_wk {
            let mut stmt = conn.prepare(
                "SELECT url, COALESCE(title, ''), COALESCE(visit_count, 1), COALESCE(last_visit_time, 0)
                 FROM urls
                 WHERE (url LIKE 'http://%' OR url LIKE 'https://%')
                   AND last_visit_time >= ?1
                 ORDER BY last_visit_time DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![cutoff, limit as i64], map_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            let mut stmt = conn.prepare(
                "SELECT url, COALESCE(title, ''), COALESCE(visit_count, 1), COALESCE(last_visit_time, 0)
                 FROM urls
                 WHERE url LIKE 'http://%' OR url LIKE 'https://%'
                 ORDER BY last_visit_time DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit as i64], map_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        for (raw_url, title, visits, last_visit_raw) in collected {
            let url = raw_url.trim();
            if !is_http_url(url) {
                continue;
            }
            out.push(ImportedHistoryEntry {
                url: url.to_string(),
                title: title.trim().to_string(),
                visit_count: visits.max(1),
                last_visit: webkit_to_unix_secs(last_visit_raw),
            });
        }
        Ok(out)
    })
}

fn sqlite_table_columns(conn: &Connection, table: &str) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
    let mut cols = HashSet::new();
    for c in rows {
        cols.insert(c?.to_ascii_lowercase());
    }
    Ok(cols)
}

/// The folders that Gecko makes itself, and which one is the bar. It shows them under its own names: in
/// the database they are called "unfiled" or "menu", in every language.
fn gecko_root(guid: &str) -> Option<(&'static str, bool)> {
    match guid {
        "toolbar_____" => Some(("bookmarks.toolbarFolder", true)),
        "menu________" => Some(("settings.migration.folderMenu", false)),
        "unfiled_____" => Some(("settings.migration.folderOther", false)),
        "mobile______" => Some(("settings.migration.folderMobile", false)),
        _ => None,
    }
}

/// Read bookmarks from a Firefox / Gecko `places.sqlite` database preserving
/// the full nested folder hierarchy (`toolbar_____` marked `is_toolbar = true`).
/// Falls back to a flat list on minimal schemas missing `parent`. `lang`: for the names of its own folders.
pub fn read_firefox_bookmarks_tree(places_db: &Path, lang: &str) -> Result<BookmarkTree, String> {
    with_temp_sqlite_copy(places_db, |conn| {
        let cols = sqlite_table_columns(conn, "moz_bookmarks")?;
        if !cols.contains("parent") {
            let mut stmt = conn.prepare(
                "SELECT p.url, COALESCE(NULLIF(b.title, ''), p.title, ''), COALESCE(b.dateAdded, 0)
                 FROM moz_bookmarks b
                 INNER JOIN moz_places p ON b.fk = p.id
                 WHERE b.type = 1
                   AND p.url NOT LIKE 'place:%'
                 ORDER BY b.dateAdded ASC, b.id ASC",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
            })?;
            let mut tree = BookmarkTree::default();
            let mut seen = HashSet::new();
            for row in rows {
                let (raw_url, title, date_added) = row?;
                let url = raw_url.trim();
                if tree.takes(url, &mut seen) {
                    tree.bookmarks.push(ImportBookmark {
                        url: url.to_string(),
                        title: title.trim().to_string(),
                        added_at: prtime_to_unix_secs(date_added),
                        folder_index: None,
                    });
                }
            }
            return Ok(tree);
        }

        let has_guid = cols.contains("guid");
        let has_pos = cols.contains("position");
        let guid_expr = if has_guid { "COALESCE(guid, '')" } else { "''" };
        let pos_expr = if has_pos { "COALESCE(position, 0)" } else { "0" };

        struct FfFolder {
            id: i64,
            parent: i64,
            title: String,
            guid: String,
            position: i64,
        }
        struct FfBookmark {
            id: i64,
            parent: i64,
            url: String,
            title: String,
            added_at: i64,
            position: i64,
        }

        let mut folders: HashMap<i64, FfFolder> = HashMap::new();
        let mut child_folders: HashMap<i64, Vec<i64>> = HashMap::new();
        {
            let sql = format!(
                "SELECT id, COALESCE(parent, 0), COALESCE(title, ''), {guid_expr}, {pos_expr}
                 FROM moz_bookmarks WHERE type = 2"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |r| {
                Ok(FfFolder {
                    id: r.get(0)?,
                    parent: r.get(1)?,
                    title: r.get(2)?,
                    guid: r.get(3)?,
                    position: r.get(4)?,
                })
            })?;
            for row in rows {
                let f = row?;
                child_folders.entry(f.parent).or_default().push(f.id);
                folders.insert(f.id, f);
            }
        }
        for list in child_folders.values_mut() {
            list.sort_by_key(|id| folders.get(id).map_or((0, *id), |f| (f.position, f.id)));
        }

        let mut child_bms: HashMap<i64, Vec<FfBookmark>> = HashMap::new();
        {
            let sql = format!(
                "SELECT b.id, COALESCE(b.parent, 0), p.url, COALESCE(NULLIF(b.title, ''), p.title, ''),
                        COALESCE(b.dateAdded, 0), {pos_expr}
                 FROM moz_bookmarks b
                 INNER JOIN moz_places p ON b.fk = p.id
                 WHERE b.type = 1
                   AND p.url NOT LIKE 'place:%'"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map([], |r| {
                Ok(FfBookmark {
                    id: r.get(0)?,
                    parent: r.get(1)?,
                    url: r.get(2)?,
                    title: r.get(3)?,
                    added_at: r.get(4)?,
                    position: r.get(5)?,
                })
            })?;
            for row in rows {
                let bm = row?;
                child_bms.entry(bm.parent).or_default().push(bm);
            }
        }
        for list in child_bms.values_mut() {
            list.sort_by_key(|b| (b.position, b.id));
        }

        let mut root_ids: Vec<i64> = Vec::new();
        if let Some(root_f) = folders.values().find(|f| f.guid == "root________") {
            if let Some(kids) = child_folders.get(&root_f.id) {
                root_ids.extend(kids.iter().copied());
            }
        } else {
            for f in folders.values() {
                if f.parent == 0 || !folders.contains_key(&f.parent) {
                    root_ids.push(f.id);
                }
            }
            root_ids.sort_by_key(|id| folders.get(id).map_or((0, *id), |f| (f.position, f.id)));
        }

        #[allow(clippy::too_many_arguments)]
        fn walk_ff(
            folder_id: i64,
            parent_index: Option<usize>,
            depth: usize,
            folders: &HashMap<i64, FfFolder>,
            child_folders: &HashMap<i64, Vec<i64>>,
            child_bms: &HashMap<i64, Vec<FfBookmark>>,
            visited: &mut HashSet<i64>,
            seen_urls: &mut HashSet<String>,
            tree: &mut BookmarkTree,
            lang: &str,
        ) {
            if depth > MAX_BOOKMARK_DEPTH || !visited.insert(folder_id) {
                return;
            }
            let Some(f) = folders.get(&folder_id) else {
                return;
            };
            if f.guid == "tags________" {
                return;
            }
            let (name, is_toolbar) = match gecko_root(&f.guid) {
                Some((key, is_toolbar)) => (crate::i18n::t(lang, key), is_toolbar),
                None => (f.title.trim().to_string(), false),
            };
            let folders_before = tree.folders.len();
            let bms_before = tree.bookmarks.len();
            let this_idx = if !name.is_empty() && f.guid != "root________" {
                let idx = tree.folders.len();
                tree.folders.push(ImportFolder { parent_index, name, is_toolbar });
                Some(idx)
            } else {
                parent_index
            };
            if let Some(bms) = child_bms.get(&folder_id) {
                for bm in bms {
                    let url = bm.url.trim();
                    if tree.takes(url, seen_urls) {
                        tree.bookmarks.push(ImportBookmark {
                            url: url.to_string(),
                            title: bm.title.trim().to_string(),
                            added_at: prtime_to_unix_secs(bm.added_at),
                            folder_index: this_idx,
                        });
                    }
                }
            }
            if let Some(kids) = child_folders.get(&folder_id) {
                for kid in kids {
                    walk_ff(*kid, this_idx, depth + 1, folders, child_folders, child_bms, visited, seen_urls, tree, lang);
                }
            }
            if tree.bookmarks.len() == bms_before {
                tree.folders.truncate(folders_before);
            }
        }

        let mut tree = BookmarkTree::default();
        let mut visited = HashSet::new();
        let mut seen_urls = HashSet::new();
        // Top-level bookmarks directly under root (parent = 0 or missing folder).
        if let Some(bms) = child_bms.get(&0) {
            for bm in bms {
                let url = bm.url.trim();
                if tree.takes(url, &mut seen_urls) {
                    tree.bookmarks.push(ImportBookmark {
                        url: url.to_string(),
                        title: bm.title.trim().to_string(),
                        added_at: prtime_to_unix_secs(bm.added_at),
                        folder_index: None,
                    });
                }
            }
        }
        for rid in root_ids {
            walk_ff(rid, None, 0, &folders, &child_folders, &child_bms, &mut visited, &mut seen_urls, &mut tree, lang);
        }
        Ok(tree)
    })
}

/// Read up to `limit` history entries from a Firefox / Gecko `places.sqlite`
/// database via a safe temporary copy, optionally filtered by [`HistoryRange`].
pub fn read_firefox_history_range(
    places_db: &Path,
    range: HistoryRange,
    now: i64,
    limit: usize,
) -> Result<Vec<ImportedHistoryEntry>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let cutoff_pr = range.cutoff_unix(now).map(|u| u.saturating_mul(1_000_000));
    with_temp_sqlite_copy(places_db, |conn| {
        let map_row = |r: &rusqlite::Row<'_>| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))
        };
        let collected: Vec<(String, String, i64, i64)> = if let Some(cutoff) = cutoff_pr {
            let mut stmt = conn.prepare(
                "SELECT url, COALESCE(title, ''), COALESCE(visit_count, 1), last_visit_date
                 FROM moz_places
                 WHERE last_visit_date IS NOT NULL
                   AND last_visit_date >= ?1
                   AND (url LIKE 'http://%' OR url LIKE 'https://%')
                 ORDER BY last_visit_date DESC
                 LIMIT ?2",
            )?;
            let rows = stmt.query_map(params![cutoff, limit as i64], map_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        } else {
            let mut stmt = conn.prepare(
                "SELECT url, COALESCE(title, ''), COALESCE(visit_count, 1), last_visit_date
                 FROM moz_places
                 WHERE last_visit_date IS NOT NULL
                   AND (url LIKE 'http://%' OR url LIKE 'https://%')
                 ORDER BY last_visit_date DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit as i64], map_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut out = Vec::new();
        for (raw_url, title, visits, last_visit_raw) in collected {
            let url = raw_url.trim();
            if !is_http_url(url) {
                continue;
            }
            out.push(ImportedHistoryEntry {
                url: url.to_string(),
                title: title.trim().to_string(),
                visit_count: visits.max(1),
                last_visit: prtime_to_unix_secs(last_visit_raw),
            });
        }
        Ok(out)
    })
}

/// Read top sites from Chromium's `Top Sites` SQLite database via a safe
/// temporary copy, falling back to the most-visited rows in `History`.
pub fn read_chromium_top_sites(profile_dir: &Path, limit: usize) -> Result<Vec<ImportedHistoryEntry>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let top_sites_db = profile_dir.join("Top Sites");
    if top_sites_db.is_file() {
        let from_top = with_temp_sqlite_copy(&top_sites_db, |conn| {
            let mut stmt = conn.prepare(
                "SELECT url, COALESCE(title, ''), COALESCE(url_rank, 0)
                 FROM top_sites
                 WHERE url LIKE 'http://%' OR url LIKE 'https://%'
                 ORDER BY url_rank ASC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![limit as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
            })?;
            let mut out = Vec::new();
            for row in rows {
                let (raw_url, title, rank) = row?;
                let url = raw_url.trim();
                if !is_http_url(url) {
                    continue;
                }
                let score = (1000i64.saturating_sub(rank.max(0))).max(1);
                out.push(ImportedHistoryEntry {
                    url: url.to_string(),
                    title: title.trim().to_string(),
                    visit_count: score,
                    last_visit: 0,
                });
            }
            Ok(out)
        });
        if let Ok(list) = from_top
            && !list.is_empty()
        {
            return Ok(list);
        }
    }

    let history_db = profile_dir.join("History");
    if !history_db.is_file() {
        return Ok(Vec::new());
    }
    with_temp_sqlite_copy(&history_db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT url, COALESCE(title, ''), COALESCE(visit_count, 1), COALESCE(last_visit_time, 0)
             FROM urls
             WHERE url LIKE 'http://%' OR url LIKE 'https://%'
             ORDER BY visit_count DESC, last_visit_time DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (raw_url, title, visits, last_visit_raw) = row?;
            let url = raw_url.trim();
            if is_http_url(url) {
                out.push(ImportedHistoryEntry {
                    url: url.to_string(),
                    title: title.trim().to_string(),
                    visit_count: visits.max(1),
                    last_visit: webkit_to_unix_secs(last_visit_raw),
                });
            }
        }
        Ok(out)
    })
}

/// Read top-visited sites from Firefox / Gecko's `places.sqlite` via a safe
/// temporary copy.
pub fn read_firefox_top_sites(places_db: &Path, limit: usize) -> Result<Vec<ImportedHistoryEntry>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    with_temp_sqlite_copy(places_db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT url, COALESCE(title, ''), COALESCE(visit_count, 1), COALESCE(last_visit_date, 0)
             FROM moz_places
             WHERE url LIKE 'http://%' OR url LIKE 'https://%'
             ORDER BY visit_count DESC, last_visit_date DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (raw_url, title, visits, last_visit_raw) = row?;
            let url = raw_url.trim();
            if is_http_url(url) {
                out.push(ImportedHistoryEntry {
                    url: url.to_string(),
                    title: title.trim().to_string(),
                    visit_count: visits.max(1),
                    last_visit: prtime_to_unix_secs(last_visit_raw),
                });
            }
        }
        Ok(out)
    })
}

fn normalize_search_template(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed
        .replace("{google:baseURL}", "https://www.google.com/")
        .replace("{searchTerms}", "%s")
        .replace("{searchterms}", "%s")
        .replace("{inputEncoding}", "UTF-8")
        .replace("{outputEncoding}", "UTF-8");
    // Drop templates that still contain unresolved browser-specific placeholders
    // or non-http(s) URLs.
    if normalized.contains('{') || normalized.contains('}') {
        return None;
    }
    if !normalized.contains("%s") || !navigation::is_valid_custom_template(&normalized) {
        return None;
    }
    Some(normalized)
}

/// The search engines that the person uses, from a copy of a Chromium `Web Data` file: the default one
/// and those with a keyword of their own. Chromium also notes one for each site with a search box,
/// which it doesn't use by itself. `default_keyword`: what the preferences call the default one.
fn read_chromium_search_engines(web_data_db: &Path, default_keyword: Option<&str>) -> Result<Vec<DetectedSearchEngine>, String> {
    with_temp_sqlite_copy(web_data_db, |conn| {
        let cols = sqlite_table_columns(conn, "keywords")?;
        if !cols.contains("keyword") || !cols.contains("url") {
            return Ok(Vec::new());
        }
        let default_id: Option<i64> = conn
            .query_row("SELECT value FROM meta WHERE key = 'Default Search Provider ID'", [], |r| r.get::<_, String>(0))
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok());

        let id_expr = if cols.contains("id") { "id" } else { "rowid" };
        let name_expr = if cols.contains("short_name") { "COALESCE(short_name, '')" } else { "''" };
        let most_used = if cols.contains("usage_count") { "COALESCE(usage_count, 0) DESC," } else { "" };
        // Older versions don't say which ones are in use: the noted ones have the name of the site.
        let active_expr = if cols.contains("is_active") { "is_active = 1" } else { "instr(keyword, '.') = 0" };
        let sql = format!(
            "SELECT {id_expr}, {name_expr}, COALESCE(keyword, ''), COALESCE(url, ''), {active_expr}
             FROM keywords
             ORDER BY {most_used} {id_expr} ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<bool>>(4)?.unwrap_or(false),
            ))
        })?;
        let mut out = Vec::new();
        let mut seen_templates = HashSet::new();
        for row in rows {
            let (id, raw_name, raw_kw, raw_url, active) = row?;
            let keyword = raw_kw.trim();
            let is_default = match default_id {
                Some(default) => default == id,
                None => default_keyword.is_some_and(|default| keyword.eq_ignore_ascii_case(default)),
            };
            if keyword.is_empty() || !(active || is_default) {
                continue;
            }
            let Some(url_template) = normalize_search_template(&raw_url) else {
                continue;
            };
            if !seen_templates.insert(url_template.clone()) {
                continue;
            }
            let name = {
                let n = raw_name.trim();
                if !n.is_empty() { n.to_string() } else { keyword.to_string() }
            };
            let engine = KeywordEngine { name, keyword: keyword.to_string(), url: url_template };
            out.push(DetectedSearchEngine { engine, is_default });
        }
        out.sort_by_key(|e| !e.is_default);
        Ok(out)
    })
}

/// Read search engines from a Chromium profile directory, consulting both
/// `Web Data` and `Preferences` (for default engine fallback detection).
pub fn read_chromium_search_engines_from_profile(profile_dir: &Path) -> Result<Vec<DetectedSearchEngine>, String> {
    let web_data = profile_dir.join("Web Data");
    if !web_data.is_file() {
        return Ok(Vec::new());
    }
    let prefs = read_text_capped(&profile_dir.join("Preferences"), MAX_JSON_BYTES).unwrap_or_default();
    let prefs: serde_json::Value = serde_json::from_str(&prefs).unwrap_or_default();
    let default_keyword = prefs["default_search_provider_data"]["template_url_data"]["keyword"].as_str().map(str::trim);
    read_chromium_search_engines(&web_data, default_keyword)
}

// ---------------------------------------------------------------------------
// Quick-link extraction & profile import
// ---------------------------------------------------------------------------

fn origin_dedup_key(url: &str) -> Option<(String, String)> {
    let origin = favicons::origin_of(url)?;
    let parsed = Url::parse(&origin).ok()?;
    let host = parsed.host_str()?.trim_start_matches("www.").to_ascii_lowercase();
    let key = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };
    Some((key, origin))
}

fn quick_link_title(raw_title: &str, origin: &str) -> String {
    let trimmed: String = raw_title.trim().chars().take(40).collect();
    if !trimmed.is_empty() {
        return trimmed;
    }
    navigation::host_of(origin).unwrap_or_else(|| origin.to_string())
}

/// Select up to `max_new` distinct top origins (ranked by cumulative
/// `visit_count`, falling back to bookmarks when history is sparse) without
/// duplicating any origin already present in `existing`.
pub fn extract_top_quick_links(
    history: &[ImportedHistoryEntry],
    bookmarks: &[ImportBookmark],
    existing: &[QuickLink],
    max_new: usize,
) -> Vec<QuickLink> {
    if max_new == 0 {
        return Vec::new();
    }

    let mut seen_keys: HashSet<String> =
        existing.iter().filter_map(|q| origin_dedup_key(&q.url).map(|(k, _)| k)).collect();

    struct OriginScore {
        origin: String,
        title: String,
        is_root_title: bool,
        best_visits: i64,
        total_visits: i64,
        latest_visit: i64,
    }

    let mut by_key: HashMap<String, OriginScore> = HashMap::new();
    for entry in history {
        let Some((key, origin)) = origin_dedup_key(&entry.url) else {
            continue;
        };
        if seen_keys.contains(&key) {
            continue;
        }
        let is_root = Url::parse(&entry.url).is_ok_and(|u| u.path() == "/" && u.query().is_none());
        let visits = entry.visit_count.max(1);
        let slot = by_key.entry(key).or_insert_with(|| OriginScore {
            origin: origin.clone(),
            title: String::new(),
            is_root_title: false,
            best_visits: 0,
            total_visits: 0,
            latest_visit: 0,
        });
        slot.total_visits = slot.total_visits.saturating_add(visits);
        slot.latest_visit = slot.latest_visit.max(entry.last_visit);
        let candidate_title = entry.title.trim();
        let better_title = !candidate_title.is_empty()
            && (slot.title.is_empty()
                || (is_root && !slot.is_root_title)
                || (is_root == slot.is_root_title && visits > slot.best_visits));
        if better_title {
            slot.title = candidate_title.to_string();
            slot.is_root_title = is_root;
            slot.best_visits = visits;
            slot.origin = origin;
        }
    }

    let mut ranked: Vec<(String, OriginScore)> = by_key.into_iter().collect();
    ranked.sort_by(|a, b| {
        b.1.total_visits
            .cmp(&a.1.total_visits)
            .then_with(|| b.1.latest_visit.cmp(&a.1.latest_visit))
            .then_with(|| a.1.origin.cmp(&b.1.origin))
    });

    let mut out = Vec::with_capacity(max_new.min(ranked.len() + bookmarks.len()));
    for (key, score) in ranked {
        if out.len() >= max_new {
            break;
        }
        if seen_keys.insert(key) {
            let url = format!("{}/", score.origin);
            let title = quick_link_title(&score.title, &score.origin);
            out.push(QuickLink { title, url, color: None });
        }
    }

    if out.len() < max_new {
        for bm in bookmarks {
            if out.len() >= max_new {
                break;
            }
            let Some((key, origin)) = origin_dedup_key(&bm.url) else {
                continue;
            };
            if seen_keys.insert(key) {
                let url = format!("{origin}/");
                let title = quick_link_title(&bm.title, &origin);
                out.push(QuickLink { title, url, color: None });
            }
        }
    }

    out
}

/// What was read, or nothing and a note about it.
fn or_note<T: Default>(result: Result<T, String>, what: &'static str, asked: bool, unread: &mut Vec<&'static str>) -> T {
    result.unwrap_or_else(|e| {
        tracing::warn!("import, {what}: {e}");
        if asked {
            unread.push(what);
        }
        T::default()
    })
}

/// Read what `opts` asks for from the files of another browser, which stay as they are. The preview
/// counts what this finds, so both always say the same. `lang`: for the folders that the other browser
/// names itself. `progress` hears each step, and how much of the work is done.
pub fn read_browser(
    browser: &DetectedBrowser,
    opts: &ImportOptions,
    existing_quick_links: &[QuickLink],
    lang: &str,
    progress: impl Fn(&str, u8),
) -> Found {
    let mut found = Found::default();
    let dir = &browser.profile_path;
    let places = dir.join("places.sqlite");
    let gecko = browser.family == BrowserFamily::Gecko;

    if opts.bookmarks || opts.quick_links {
        progress("reading", 10);
        let tree =
            if gecko { read_firefox_bookmarks_tree(&places, lang) } else { read_chromium_bookmarks(dir) };
        let tree = or_note(tree, "importBookmarks", opts.bookmarks, &mut found.unread);
        (found.folders, found.bookmarks, found.left_out) = (tree.folders, tree.bookmarks, tree.left_out);
    }

    let room = if opts.quick_links { MAX_QUICK_LINKS.saturating_sub(existing_quick_links.len()) } else { 0 };
    if room > 0 {
        // More than there is room for: the person may have some of them already.
        let limit = MAX_QUICK_LINKS * 2;
        let top = if gecko { read_firefox_top_sites(&places, limit) } else { read_chromium_top_sites(dir, limit) };
        let top = or_note(top, "importQuickLinks", false, &mut found.unread);
        found.quick_links = extract_top_quick_links(&top, &[], existing_quick_links, room);
    }

    let links_missing = room > 0 && found.quick_links.is_empty();
    if opts.history || links_missing {
        progress("history", 35);
        let range = if opts.history { opts.history_range } else { HistoryRange::All };
        let history = match if gecko { places } else { dir.join("History") } {
            // A profile that never opened a page has no file.
            file if !file.is_file() => Ok(Vec::new()),
            file if gecko => read_firefox_history_range(&file, range, unix_now(), MAX_IMPORT_HISTORY),
            file => read_chromium_history_range(&file, range, unix_now(), MAX_IMPORT_HISTORY),
        };
        let history = or_note(history, "importHistory", opts.history, &mut found.unread);
        if links_missing {
            found.quick_links = extract_top_quick_links(&history, &found.bookmarks, existing_quick_links, room);
        }
        if opts.history {
            found.history = history.into_iter().map(HistoryEntry::from).collect();
        }
    }

    if opts.search_engines && !gecko {
        progress("search", 60);
        let engines = read_chromium_search_engines_from_profile(dir);
        found.search_engines = or_note(engines, "importSearchEngines", true, &mut found.unread);
    }

    if opts.tabs {
        let tabs = if gecko { open_tabs::of_gecko(dir) } else { open_tabs::of_chromium(dir) };
        let what = if tabs.as_ref().is_err_and(|e| e == open_tabs::LOCKED) { "tabsLocked" } else { "importTabs" };
        found.tabs = or_note(tabs, what, true, &mut found.unread);
    }

    if !opts.bookmarks {
        found.left_out = 0;
        found.bookmarks.clear();
    }
    if !opts.bookmarks || !opts.preserve_folders {
        found.folders.clear();
        found.bookmarks.iter_mut().for_each(|b| b.folder_index = None);
    }
    progress("saving", 75);
    found
}

impl From<ImportedHistoryEntry> for HistoryEntry {
    fn from(entry: ImportedHistoryEntry) -> Self {
        let ImportedHistoryEntry { url, title, visit_count, last_visit } = entry;
        Self { url, title, visit_count, last_visit, favicon: None }
    }
}

/// How much of each kind an import from `browser` would bring.
pub fn preview_browser(
    browser: &DetectedBrowser,
    range: HistoryRange,
    existing_quick_links: &[QuickLink],
    lang: &str,
) -> BrowserPreview {
    let everything = ImportOptions {
        bookmarks: true,
        preserve_folders: true,
        history: true,
        history_range: range,
        quick_links: true,
        search_engines: true,
        tabs: true,
        duplicate_policy: DuplicatePolicy::Skip,
    };
    let found = read_browser(browser, &everything, existing_quick_links, lang, |_, _| {});
    BrowserPreview {
        browser_id: browser.id.clone(),
        history_range: range,
        bookmarks_count: found.bookmarks.len(),
        folders_count: found.folders.len(),
        history_count: found.history.len(),
        quick_links_count: found.quick_links.len(),
        search_engines_count: found.search_engines.len(),
        tabs_count: found.tabs.tabs.len(),
        detected_default_search: found.search_engines.into_iter().find(|e| e.is_default),
        unread: found.unread,
    }
}

// ---------------------------------------------------------------------------
// Universal Netscape Bookmarks HTML
// ---------------------------------------------------------------------------

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn unescape_html(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        // The longest is `&#x10ffff;`, with room for some zeros.
        let Some(semi) = rest.bytes().take(16).position(|b| b == b';') else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            s if s.starts_with("#x") || s.starts_with("#X") => {
                u32::from_str_radix(&s[2..], 16).ok().and_then(char::from_u32)
            }
            s if s.starts_with('#') => s[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        if let Some(ch) = decoded {
            out.push(ch);
            rest = &rest[semi + 1..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

/// Export bookmarks (preserving nested folders) in the universal Netscape
/// Bookmark File HTML format understood by every major browser.
pub fn export_netscape_html_with_folders(bookmarks: &[Bookmark], folders: &[BookmarkFolder]) -> String {
    let mut out = String::with_capacity(256 + bookmarks.len() * 96 + folders.len() * 64);
    out.push_str("<!DOCTYPE NETSCAPE-Bookmark-file-1>\n");
    out.push_str("<!-- This is an automatically generated file.\n");
    out.push_str("     It will be read and overwritten.\n");
    out.push_str("     DO NOT EDIT! -->\n");
    out.push_str("<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n");
    out.push_str("<TITLE>Bookmarks</TITLE>\n");
    out.push_str("<H1>Bookmarks</H1>\n");
    out.push_str("<DL><p>\n");

    let folder_ids: HashSet<i64> = folders.iter().map(|f| f.id).collect();
    let mut child_folders: HashMap<Option<i64>, Vec<&BookmarkFolder>> = HashMap::new();
    for f in folders {
        let key = f.parent_id.filter(|pid| folder_ids.contains(pid));
        child_folders.entry(key).or_default().push(f);
    }
    for list in child_folders.values_mut() {
        list.sort_by_key(|f| (f.position, f.id));
    }

    let mut bms_by_folder: HashMap<Option<i64>, Vec<&Bookmark>> = HashMap::new();
    for b in bookmarks {
        let key = b.folder_id.filter(|fid| folder_ids.contains(fid));
        bms_by_folder.entry(key).or_default().push(b);
    }

    #[allow(clippy::too_many_arguments)]
    fn write_level(
        out: &mut String,
        parent: Option<i64>,
        depth: usize,
        child_folders: &HashMap<Option<i64>, Vec<&BookmarkFolder>>,
        bms_by_folder: &HashMap<Option<i64>, Vec<&Bookmark>>,
        visited: &mut HashSet<i64>,
    ) {
        if depth > MAX_BOOKMARK_DEPTH {
            return;
        }
        let indent = "    ".repeat(depth);
        if let Some(bms) = bms_by_folder.get(&parent) {
            for b in bms {
                // Any program can read this file: a name and a password in an address stay out of it.
                let href = escape_html(&crate::navigation::without_credentials(&b.url));
                let title = escape_html(&b.title);
                let added = b.added_at.max(0);
                out.push_str(&format!("{indent}<DT><A HREF=\"{href}\" ADD_DATE=\"{added}\">{title}</A>\n"));
            }
        }
        if let Some(subfolders) = child_folders.get(&parent) {
            for f in subfolders {
                if !visited.insert(f.id) {
                    continue;
                }
                let name = escape_html(&f.name);
                let toolbar_attr = if f.is_toolbar { " PERSONAL_TOOLBAR_FOLDER=\"true\"" } else { "" };
                out.push_str(&format!("{indent}<DT><H3{toolbar_attr}>{name}</H3>\n"));
                out.push_str(&format!("{indent}<DL><p>\n"));
                write_level(out, Some(f.id), depth + 1, child_folders, bms_by_folder, visited);
                out.push_str(&format!("{indent}</DL><p>\n"));
            }
        }
    }

    let mut visited = HashSet::new();
    write_level(&mut out, None, 1, &child_folders, &bms_by_folder, &mut visited);
    out.push_str("</DL><p>\n");
    out
}

/// Parse bookmarks and nested folders (`<DT><H3>Folder</H3><DL><p>...</DL><p>`)
/// from a Netscape Bookmarks HTML file, deduplicating by URL and omitting empty
/// folders.
pub fn import_netscape_html_tree(html: &str) -> BookmarkTree {
    let mut tree = BookmarkTree::default();
    let mut seen = HashSet::new();
    let mut stack: Vec<Option<usize>> = Vec::new();
    let mut pending_folder: Option<(String, bool)> = None;

    let bytes = html.as_bytes();
    let mut i = 0;
    // Where one search for the end of a title found nothing, no later one does: a file with many of
    // them would be read to its end each time.
    let (mut h3_ends, mut a_ends) = (true, true);

    while i < bytes.len() {
        let Some(rel_lt) = html[i..].find('<') else {
            break;
        };
        let tag_start = i + rel_lt;
        if tag_start + 2 >= bytes.len() {
            break;
        }
        let rest = &bytes[tag_start + 1..];

        // Closing `</dl>`
        if rest.len() >= 3
            && rest[0] == b'/'
            && rest[1].eq_ignore_ascii_case(&b'd')
            && rest[2].eq_ignore_ascii_case(&b'l')
            && rest.get(3).is_none_or(|b| *b == b'>' || b.is_ascii_whitespace())
        {
            pending_folder = None;
            let _ = stack.pop();
            i = find_tag_end(html, tag_start + 4).map_or(bytes.len(), |e| e + 1);
            continue;
        }

        // Opening `<dl ...>`
        if rest.len() >= 2
            && rest[0].eq_ignore_ascii_case(&b'd')
            && rest[1].eq_ignore_ascii_case(&b'l')
            && rest.get(2).is_none_or(|b| *b == b'>' || b.is_ascii_whitespace())
        {
            if let Some((name, is_toolbar)) = pending_folder.take() {
                if stack.len() <= MAX_BOOKMARK_DEPTH {
                    let parent_index = stack.iter().rev().find_map(|o| *o);
                    let idx = tree.folders.len();
                    tree.folders.push(ImportFolder { parent_index, name, is_toolbar });
                    stack.push(Some(idx));
                } else {
                    stack.push(None);
                }
            } else {
                stack.push(None);
            }
            i = find_tag_end(html, tag_start + 3).map_or(bytes.len(), |e| e + 1);
            continue;
        }

        // Opening `<h3 ...>Folder</h3>`
        if rest.len() >= 2
            && rest[0].eq_ignore_ascii_case(&b'h')
            && rest[1] == b'3'
            && rest.get(2).is_none_or(|b| *b == b'>' || b.is_ascii_whitespace())
        {
            let Some(tag_end) = find_tag_end(html, tag_start + 3) else {
                break;
            };
            let attrs = &html[tag_start + 3..tag_end];
            let content_start = tag_end + 1;
            let end = if h3_ends { find_closing_tag(html, content_start, b"h3") } else { None };
            h3_ends = end.is_some();
            let Some((content_end, next_pos)) = end else {
                i = content_start;
                continue;
            };
            let name = unescape_html(html[content_start..content_end].trim());
            let is_toolbar = attr_value_eq_ignore_case(attrs, "personal_toolbar_folder", "true");
            if !name.trim().is_empty() {
                pending_folder = Some((name.trim().to_string(), is_toolbar));
            } else {
                pending_folder = None;
            }
            i = next_pos;
            continue;
        }

        // Opening `<a ...>Title</a>`
        if rest.len() >= 2 && rest[0].eq_ignore_ascii_case(&b'a') && rest[1].is_ascii_whitespace() {
            pending_folder = None;
            let Some(tag_end) = find_tag_end(html, tag_start + 2) else {
                break;
            };
            let attrs = &html[tag_start + 2..tag_end];
            let content_start = tag_end + 1;
            let end = if a_ends { find_closing_tag(html, content_start, b"a") } else { None };
            a_ends = end.is_some();
            let Some((content_end, next_pos)) = end else {
                i = content_start;
                continue;
            };
            let (href_opt, add_date) = parse_anchor_attrs(attrs);
            if let Some(raw_href) = href_opt {
                let url = unescape_html(raw_href.trim());
                let url = url.trim();
                if tree.takes(url, &mut seen) {
                    let title = unescape_html(html[content_start..content_end].trim());
                    let folder_index = stack.iter().rev().find_map(|o| *o);
                    tree.bookmarks.push(ImportBookmark {
                        url: url.to_string(),
                        title,
                        added_at: add_date.max(0),
                        folder_index,
                    });
                }
            }
            i = next_pos;
            continue;
        }

        i = tag_start + 1;
    }

    prune_empty_import_folders(tree)
}

fn prune_empty_import_folders(BookmarkTree { folders, mut bookmarks, left_out }: BookmarkTree) -> BookmarkTree {
    let mut keep = vec![false; folders.len()];
    for bm in &bookmarks {
        let mut cur = bm.folder_index;
        let mut steps = 0usize;
        while let Some(idx) = cur {
            if idx >= folders.len() || keep[idx] || steps > folders.len() {
                break;
            }
            keep[idx] = true;
            cur = folders[idx].parent_index;
            steps += 1;
        }
    }
    let mut remap: Vec<Option<usize>> = vec![None; folders.len()];
    let mut kept_folders = Vec::new();
    for (idx, f) in folders.into_iter().enumerate() {
        if keep[idx] {
            let new_idx = kept_folders.len();
            remap[idx] = Some(new_idx);
            kept_folders.push(f);
        }
    }
    for f in &mut kept_folders {
        f.parent_index = f.parent_index.and_then(|pi| remap.get(pi).copied().flatten());
    }
    for bm in &mut bookmarks {
        bm.folder_index = bm.folder_index.and_then(|fi| remap.get(fi).copied().flatten());
    }
    BookmarkTree { folders: kept_folders, bookmarks, left_out }
}

fn find_tag_end(html: &str, from: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut quote: u8 = 0;
    let mut i = from;
    while i < bytes.len() {
        let b = bytes[i];
        if quote != 0 {
            if b == quote {
                quote = 0;
            }
        } else if b == b'"' || b == b'\'' {
            quote = b;
        } else if b == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_closing_tag(html: &str, from: usize, tag_lower: &[u8]) -> Option<(usize, usize)> {
    let bytes = html.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        let rel = html[i..].find('<')?;
        let pos = i + rel;
        let after_slash = pos + 2;
        if after_slash + tag_lower.len() <= bytes.len()
            && bytes[pos + 1] == b'/'
            && bytes[after_slash..after_slash + tag_lower.len()].eq_ignore_ascii_case(tag_lower)
        {
            let mut end = after_slash + tag_lower.len();
            while end < bytes.len() && bytes[end].is_ascii_whitespace() {
                end += 1;
            }
            if end < bytes.len() && bytes[end] == b'>' {
                return Some((pos, end + 1));
            }
        }
        i = pos + 1;
    }
    None
}

fn attr_value_eq_ignore_case(attrs: &str, target_name: &str, expected_value: &str) -> bool {
    let bytes = attrs.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let name = &attrs[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let val = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != q {
                i += 1;
            }
            let slice = &attrs[start..i];
            if i < bytes.len() {
                i += 1;
            }
            slice
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            &attrs[start..i]
        };
        if name.eq_ignore_ascii_case(target_name) && val.trim().eq_ignore_ascii_case(expected_value) {
            return true;
        }
    }
    false
}

fn parse_anchor_attrs(attrs: &str) -> (Option<String>, i64) {
    let bytes = attrs.as_bytes();
    let mut i = 0;
    let mut href = None;
    let mut add_date = 0i64;

    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let name = &attrs[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1; // skip '='
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let val = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != q {
                i += 1;
            }
            let slice = &attrs[start..i];
            if i < bytes.len() {
                i += 1;
            }
            slice
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            &attrs[start..i]
        };

        if name.eq_ignore_ascii_case("href") {
            href = Some(val.to_string());
        } else if name.eq_ignore_ascii_case("add_date")
            && let Ok(ts) = val.trim().parse::<i64>()
        {
            add_date = ts;
        }
    }

    (href, add_date)
}

// ---------------------------------------------------------------------------
// Portable Settings JSON Bundle
// ---------------------------------------------------------------------------

/// Export settings and userscripts as a portable pretty-printed JSON bundle.
pub fn export_portable_json(config: &Config, userscripts_json: &serde_json::Value) -> Result<String, String> {
    let bundle = PortableBackup {
        format_version: PORTABLE_FORMAT_VERSION,
        config: config.clone(),
        userscripts: userscripts_json.clone(),
    };
    serde_json::to_string_pretty(&bundle).map_err(|e| format!("failed to serialize backup: {e}"))
}

/// Import and sanitize a portable settings + userscripts JSON bundle.
pub fn import_portable_json(raw: &str) -> Result<(Config, serde_json::Value), String> {
    let bundle: PortableBackup<serde_json::Value> =
        serde_json::from_str(raw).map_err(|e| format!("invalid portable backup JSON: {e}"))?;
    if !bundle.config.is_object() {
        return Err("invalid portable backup JSON: no settings in it".to_string());
    }
    if bundle.format_version > PORTABLE_FORMAT_VERSION {
        return Err(format!(
            "unsupported backup format version {} (max supported: {PORTABLE_FORMAT_VERSION})",
            bundle.format_version
        ));
    }
    Ok((crate::config::read_config(bundle.config), bundle.userscripts))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Store;

    #[cfg(target_os = "linux")]
    #[test]
    fn browsers_installed_as_snap_or_flatpak_are_found() {
        let home = tempfile::tempdir().expect("tempdir");
        for profile in [
            ".mozilla/firefox/a.default",
            ".config/mozilla/firefox/b.default",
            "snap/firefox/common/.mozilla/firefox/c.default",
            "snap/firefox/common/.config/mozilla/firefox/d.default",
            ".var/app/org.mozilla.firefox/.mozilla/firefox/e.default",
            ".var/app/org.mozilla.firefox/config/mozilla/firefox/f.default",
            ".zen/g.default",
            ".config/zen/h.default",
            ".var/app/app.zen_browser.zen/.zen/i.default",
        ] {
            let dir = home.path().join(profile);
            fs::create_dir_all(&dir).expect("profile");
            fs::write(dir.join("places.sqlite"), b"").expect("places");
        }
        let chromium = home.path().join("snap/chromium/common/chromium/Default");
        fs::create_dir_all(&chromium).expect("profile");
        fs::write(chromium.join("Bookmarks"), b"{}").expect("bookmarks");
        let helium = home.path().join(".config/net.imput.helium/Default");
        fs::create_dir_all(&helium).expect("profile");
        fs::write(helium.join("Bookmarks"), b"{}").expect("bookmarks");

        let found = scan_roots(browser_roots_in(home.path(), &home.path().join(".config")));
        let ids: Vec<&str> = found.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "helium:default",
                "chromium:default",
                "firefox:a-default",
                "firefox:b-default",
                "firefox:c-default",
                "firefox:d-default",
                "firefox:e-default",
                "firefox:f-default",
                "zen:g-default",
                "zen:h-default",
                "zen:i-default"
            ]
        );
    }

    #[test]
    fn chromium_bookmarks_json_nested_timestamps_and_filtering() {
        // 2024-01-01 00:00:00 UTC = 1_704_067_200 Unix
        // WebKit micros = (1_704_067_200 + 11_644_473_600) * 1_000_000 = 13_348_540_800_000_000
        let json = r#"{
            "checksum": "abc",
            "roots": {
                "bookmark_bar": {
                    "type": "folder",
                    "name": "Bookmarks bar",
                    "children": [
                        {
                            "type": "url",
                            "name": "Rust Lang",
                            "url": "https://www.rust-lang.org/",
                            "date_added": "13348540800000000"
                        },
                        {
                            "type": "url",
                            "name": "Internal Chrome",
                            "url": "chrome://settings",
                            "date_added": "13348540800000000"
                        },
                        {
                            "type": "url",
                            "name": "Bookmarklet",
                            "url": "javascript:alert(1)",
                            "date_added": "13348540800000000"
                        },
                        {
                            "type": "folder",
                            "name": "Nested",
                            "children": [
                                {
                                    "type": "url",
                                    "name": "Docs.rs",
                                    "url": "https://docs.rs/",
                                    "date_added": "13348540800000000"
                                }
                            ]
                        }
                    ]
                },
                "other": {
                    "type": "folder",
                    "name": "Other bookmarks",
                    "children": [
                        {
                            "type": "url",
                            "name": "Duplicate Rust",
                            "url": "https://www.rust-lang.org/",
                            "date_added": "13348540800000000"
                        },
                        {
                            "type": "url",
                            "name": "Example HTTP",
                            "url": "http://example.com/path",
                            "date_added": "0"
                        }
                    ]
                },
                "synced": {
                    "type": "folder",
                    "children": []
                }
            }
        }"#;

        let list = parse_chromium_bookmarks_tree(json).unwrap().bookmarks;
        assert_eq!(list.len(), 3);
        assert_eq!(
            list[0],
            ImportBookmark {
                url: "https://www.rust-lang.org/".into(),
                title: "Rust Lang".into(),
                added_at: 1_704_067_200,
                folder_index: Some(0),
            }
        );
        assert_eq!(list[1].url, "https://docs.rs/");
        assert_eq!(list[1].title, "Docs.rs");
        assert_eq!(list[2].url, "http://example.com/path");
        assert_eq!(list[2].added_at, 0);
    }

    #[test]
    fn opera_keeps_most_bookmarks_in_roots_of_its_own() {
        let root = |name: &str, link: &str| {
            format!(
                r#"{{"type":"folder","name":"{name}","children":[{{"type":"url","name":"{link}","url":"https://{link}.example/"}}]}}"#
            )
        };
        let json = format!(
            r#"{{"roots":{{"bookmark_bar":{},"custom_root":{{"speedDial":{},"trash":{},"unsorted":{},"userRoot":{}}},
               "other":{{"type":"folder","name":"Other bookmarks","children":[]}}}}}}"#,
            root("Bookmarks bar", "bar"),
            root("Speed Dials", "dial"),
            root("Trash", "thrown-away"),
            root("Unsorted bookmarks", "bar"),
            root("Other bookmarks", "mine"),
        );
        let tree = parse_chromium_bookmarks_tree(&json).unwrap();
        let place = |b: &ImportBookmark| (tree.folders[b.folder_index.unwrap()].name.clone(), b.title.clone());
        let found: Vec<_> = tree.bookmarks.iter().map(place).collect();
        let want = [("Bookmarks bar", "bar"), ("Other bookmarks", "mine"), ("Speed Dials", "dial")];
        assert_eq!(found, want.map(|(folder, title)| (folder.to_string(), title.to_string())));
        assert_eq!(tree.left_out, 1, "the one that is on the bar already is counted, and not lost in silence");
    }

    #[test]
    fn what_a_file_has_and_we_leave_out_is_counted() {
        let link = |address: &str| format!("<DT><A HREF=\"{address}\">x</A>\n");
        let all = ["https://a.test/", "javascript:alert(1)", "https://a.test/", "file:///home/me/a.html", "https://b.test/"];
        let tree = import_netscape_html_tree(&format!("<DL><p>\n{}</DL><p>", all.map(link).concat()));
        assert_eq!((tree.bookmarks.len(), tree.left_out), (2, 3));
    }

    #[test]
    fn simulated_chromium_history_sqlite_temp_copy_and_timestamp() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("History");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE urls (
                id INTEGER PRIMARY KEY,
                url LONGVARCHAR,
                title LONGVARCHAR,
                visit_count INTEGER DEFAULT 0 NOT NULL,
                last_visit_time INTEGER NOT NULL
            );",
        )
        .unwrap();
        // 2024-01-01 00:00:00 UTC in WebKit micros.
        let wk_2024: i64 = (1_704_067_200 + WEBKIT_EPOCH_OFFSET_SECS) * 1_000_000;
        let wk_2023: i64 = (1_672_531_200 + WEBKIT_EPOCH_OFFSET_SECS) * 1_000_000;
        conn.execute(
            "INSERT INTO urls (url, title, visit_count, last_visit_time) VALUES (?1, ?2, ?3, ?4)",
            params!["https://github.com/", "GitHub", 42, wk_2024],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO urls (url, title, visit_count, last_visit_time) VALUES (?1, ?2, ?3, ?4)",
            params!["http://example.org/old", "Example", 3, wk_2023],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO urls (url, title, visit_count, last_visit_time) VALUES (?1, ?2, ?3, ?4)",
            params!["chrome://extensions", "Extensions", 99, wk_2024],
        )
        .unwrap();

        // Keep `conn` open while reading via temp copy (simulates running browser).
        let entries = read_chromium_history_range(&db_path, HistoryRange::All, 0, 10).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            entries[0],
            ImportedHistoryEntry {
                url: "https://github.com/".into(),
                title: "GitHub".into(),
                visit_count: 42,
                last_visit: 1_704_067_200,
            }
        );
        assert_eq!(entries[1].url, "http://example.org/old");
        assert_eq!(entries[1].last_visit, 1_672_531_200);
        drop(conn);
    }

    #[test]
    fn simulated_firefox_places_sqlite_and_temp_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let places_path = dir.path().join("places.sqlite");
        let conn = Connection::open(&places_path).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        conn.execute_batch(
            "CREATE TABLE moz_places (
                id INTEGER PRIMARY KEY,
                url LONGVARCHAR,
                title LONGVARCHAR,
                visit_count INTEGER DEFAULT 0,
                last_visit_date INTEGER
            );
            CREATE TABLE moz_bookmarks (
                id INTEGER PRIMARY KEY,
                type INTEGER,
                fk INTEGER,
                title LONGVARCHAR,
                dateAdded INTEGER
            );",
        )
        .unwrap();

        let pr_2024: i64 = 1_704_067_200 * 1_000_000;
        let pr_2023: i64 = 1_672_531_200 * 1_000_000;
        conn.execute(
            "INSERT INTO moz_places (id, url, title, visit_count, last_visit_date) VALUES (1, ?1, ?2, 15, ?3)",
            params!["https://mozilla.org/", "Mozilla", pr_2024],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_places (id, url, title, visit_count, last_visit_date) VALUES (2, ?1, ?2, 5, ?3)",
            params!["https://wiki.archlinux.org/", "ArchWiki", pr_2023],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_places (id, url, title, visit_count, last_visit_date) VALUES (3, ?1, ?2, 1, ?3)",
            params!["place:sort=8&maxResults=10", "Most Visited", pr_2024],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_bookmarks (id, type, fk, title, dateAdded) VALUES (10, 1, 1, 'Mozilla Home', ?1)",
            params![pr_2024],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_bookmarks (id, type, fk, title, dateAdded) VALUES (11, 2, NULL, 'Folder', ?1)",
            params![pr_2024],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_bookmarks (id, type, fk, title, dateAdded) VALUES (12, 1, 3, 'Smart Query', ?1)",
            params![pr_2024],
        )
        .unwrap();

        assert!(append_suffix(&places_path, "-wal").is_file(), "test fixture should have an active -wal sidecar");

        let bms = read_firefox_bookmarks_tree(&places_path, "en").unwrap().bookmarks;
        let hist = read_firefox_history_range(&places_path, HistoryRange::All, 0, 10).unwrap();

        // Verify with_temp_sqlite_copy never opens the source DB in-place and
        // always deletes the temp DB + -wal/-shm sidecars on return and on panic.
        let opened_path: PathBuf = with_temp_sqlite_copy(&places_path, |c| {
            let copy = c.query_row("PRAGMA database_list", [], |r| r.get::<_, String>(2)).map(PathBuf::from)?;
            #[cfg(unix)]
            for file in [copy.clone(), append_suffix(&copy, "-wal")] {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o600, "others on this computer can't read {}", file.display());
            }
            Ok(copy)
        })
        .unwrap();
        assert_ne!(opened_path, places_path, "source DB must never be opened directly");
        assert!(!opened_path.exists(), "temp sqlite copy must be removed after return");
        assert!(!append_suffix(&opened_path, "-wal").exists(), "temp -wal must be removed");
        assert!(!append_suffix(&opened_path, "-shm").exists(), "temp -shm must be removed");

        // What an import left that was ended in the middle.
        let names = ["1-1-1.sqlite", "2-1-1.sqlite"].map(|end| format!("{COPY_PREFIX}{end}"));
        let [old, new, other] = [&*names[0], &*names[1], "other.sqlite"].map(|name| dir.path().join(name));
        let long_ago = SystemTime::now() - std::time::Duration::from_secs(7200);
        for (file, at) in [(&old, long_ago), (&new, SystemTime::now()), (&other, long_ago)] {
            fs::File::create(file).unwrap().set_modified(at).unwrap();
        }
        remove_old_copies(dir.path());
        assert_eq!([&old, &new, &other].map(|file| file.exists()), [false, true, true]);

        let panic_path = std::sync::Mutex::new(None::<PathBuf>);
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = with_temp_sqlite_copy(&places_path, |c| -> rusqlite::Result<()> {
                let p = c.query_row("PRAGMA database_list", [], |r| r.get::<_, String>(2))?;
                *panic_path.lock().unwrap() = Some(PathBuf::from(p));
                panic!("simulated reader panic");
            });
        }));
        assert!(panicked.is_err());
        let p = panic_path.into_inner().unwrap().expect("closure ran before panicking");
        assert!(!p.exists(), "temp sqlite copy must be removed even after panic");
        assert!(!append_suffix(&p, "-wal").exists(), "temp -wal must be removed after panic");
        assert!(!append_suffix(&p, "-shm").exists(), "temp -shm must be removed after panic");

        assert_eq!(bms.len(), 1);
        assert_eq!(
            bms[0],
            ImportBookmark {
                url: "https://mozilla.org/".into(),
                title: "Mozilla Home".into(),
                added_at: 1_704_067_200,
                folder_index: None,
            }
        );
        assert_eq!(hist.len(), 2);
        assert_eq!(hist[0].url, "https://mozilla.org/");
        assert_eq!(hist[0].visit_count, 15);
        assert_eq!(hist[0].last_visit, 1_704_067_200);
        assert_eq!(hist[1].url, "https://wiki.archlinux.org/");
        assert_eq!(hist[1].last_visit, 1_672_531_200);
        drop(conn);
    }

    #[test]
    fn quick_links_are_the_most_visited_sites_that_are_not_there_yet() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("Default");
        fs::create_dir_all(&profile).unwrap();

        fs::write(
            profile.join("Bookmarks"),
            r#"{"roots":{"bookmark_bar":{"type":"folder","children":[
                {"type":"url","name":"Existing","url":"https://existing.example/","date_added":"13348540800000000"},
                {"type":"url","name":"Fresh","url":"https://fresh.example/","date_added":"13348540800000000"}
            ]}}}"#,
        )
        .unwrap();

        let hist_db = profile.join("History");
        let conn = Connection::open(&hist_db).unwrap();
        conn.execute_batch(
            "CREATE TABLE urls (id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INT, last_visit_time INT);",
        )
        .unwrap();
        let wk = (1_704_067_200 + WEBKIT_EPOCH_OFFSET_SECS) * 1_000_000;
        conn.execute(
            "INSERT INTO urls (url, title, visit_count, last_visit_time) VALUES (?1, ?2, ?3, ?4)",
            params!["https://github.com/org/repo", "Repo", 50, wk],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO urls (url, title, visit_count, last_visit_time) VALUES (?1, ?2, ?3, ?4)",
            params!["https://rust-lang.org/", "Rust", 20, wk],
        )
        .unwrap();
        drop(conn);

        let mut browser = DetectedBrowser {
            id: "chrome:default".into(),
            name: "Google Chrome".into(),
            profile_name: "Default".into(),
            icon_id: "chrome".into(),
            family: BrowserFamily::Chromium,
            profile_path: profile,
            has_bookmarks: true,
            has_history: true,
            has_top_sites: true,
            has_search_engines: false,
        };
        let existing_ql = vec![QuickLink { title: "GitHub".into(), url: "https://github.com/".into(), color: None }];
        let links_only = ImportOptions {
            bookmarks: false,
            preserve_folders: true,
            history: false,
            history_range: HistoryRange::Days30,
            quick_links: true,
            search_engines: false,
            tabs: false,
            duplicate_policy: DuplicatePolicy::Skip,
        };
        let urls = |found: &Found| found.quick_links.iter().map(|q| q.url.clone()).collect::<Vec<_>>();

        let found = read_browser(&browser, &links_only, &existing_ql, "en", |_, _| {});
        assert_eq!(urls(&found), ["https://rust-lang.org/"], "GitHub is there already, and bookmarks are no visits");
        assert!(found.bookmarks.is_empty() && found.history.is_empty(), "nobody asked for them");
        let preview = preview_browser(&browser, HistoryRange::All, &existing_ql, "en");
        assert_eq!((preview.quick_links_count, preview.bookmarks_count, preview.history_count), (1, 2, 2));

        // Without any visit, the bookmarks are what there is.
        let quiet = dir.path().join("Quiet");
        fs::create_dir_all(&quiet).unwrap();
        fs::copy(browser.profile_path.join("Bookmarks"), quiet.join("Bookmarks")).unwrap();
        browser.profile_path = quiet;
        let found = read_browser(&browser, &links_only, &existing_ql, "en", |_, _| {});
        assert_eq!(urls(&found), ["https://existing.example/", "https://fresh.example/"]);
        assert!(found.unread.is_empty(), "a file that doesn't exist yet is no failure: {:?}", found.unread);

        // What can't be read is named, but only when it was asked for.
        fs::write(browser.profile_path.join("Bookmarks"), "{ not json").unwrap();
        fs::write(browser.profile_path.join("History"), "not a database at all").unwrap();
        let all = ImportOptions { bookmarks: true, history: true, ..links_only };
        assert_eq!(read_browser(&browser, &all, &[], "en", |_, _| {}).unread, ["importBookmarks", "importHistory"]);
        let preview = preview_browser(&browser, HistoryRange::All, &[], "en");
        assert_eq!(preview.unread, ["importBookmarks", "importHistory"], "said before the import too");
        assert!(read_browser(&browser, &links_only, &[], "en", |_, _| {}).unread.is_empty());
    }

    #[test]
    fn the_page_tells_how_much_history_comes() {
        for (lang, _) in crate::i18n::available_languages() {
            let digits: String =
                crate::i18n::t(lang, "settings.migration.historyLimit").chars().filter(char::is_ascii_digit).collect();
            assert_eq!(digits, MAX_IMPORT_HISTORY.to_string(), "{lang}");
        }
    }

    #[test]
    fn bookmarks_of_the_account_come_too() {
        let dir = tempfile::tempdir().unwrap();
        let file = |bar: &str, other: &str| {
            format!(
                r#"{{"roots":{{"bookmark_bar":{{"type":"folder","name":"Barra de favoritos","children":[{bar}]}},
                   "other":{{"type":"folder","name":"Outros favoritos","children":[{other}]}},
                   "synced":{{"type":"folder","name":"Favoritos do celular","children":[]}}}}}}"#
            )
        };
        let link = |name: &str| format!(r#"{{"type":"url","name":"{name}","url":"https://{name}.example/","date_added":"0"}}"#);
        let folder = format!(r#"{{"type":"folder","name":"Barra de favoritos","children":[{}]}}"#, link("deep"));
        fs::write(dir.path().join("AccountBookmarks"), file(&[link("mine"), link("both"), folder].join(","), "")).unwrap();
        assert!(chromium_profile_capabilities(dir.path()).0, "the only file is that of the account");
        fs::write(dir.path().join("Bookmarks"), file(&link("both"), &link("else"))).unwrap();

        let tree = read_chromium_bookmarks(dir.path()).unwrap();
        let folders: Vec<_> = tree.folders.iter().map(|f| (f.name.as_str(), f.parent_index, f.is_toolbar)).collect();
        assert_eq!(
            folders,
            [("Barra de favoritos", None, true), ("Outros favoritos", None, false), ("Barra de favoritos", Some(0), false)],
            "one bar, and a folder inside it may have the same name"
        );
        let links: Vec<_> = tree.bookmarks.iter().map(|b| (b.title.as_str(), b.folder_index)).collect();
        assert_eq!(links, [("both", Some(0)), ("else", Some(1)), ("mine", Some(0)), ("deep", Some(2))]);
    }

    #[test]
    fn an_exported_bookmark_has_no_password() {
        let url = "https://me:secret@a.test/x".to_string();
        let mark = Bookmark { url, title: "A".into(), added_at: 0, favicon: None, folder_id: None };
        let html = export_netscape_html_with_folders(&[mark], &[]);
        assert!(html.contains("https://a.test/x") && !html.contains("secret"), "{html}");
    }

    #[test]
    fn netscape_html_round_trip_escaping_and_deduplication() {
        let original = vec![
            Bookmark {
                url: "https://example.com/search?a=1&b=2".into(),
                title: "A & <B> \"Quoted\" 'Single'".into(),
                added_at: 1_704_067_200,
                favicon: None,
                folder_id: None,
            },
            Bookmark {
                url: "https://rust-lang.org/".into(),
                title: "Rust".into(),
                added_at: 1_700_000_000,
                favicon: None,
                folder_id: None,
            },
        ];

        let html = export_netscape_html_with_folders(&original, &[]);
        assert!(html.starts_with("<!DOCTYPE NETSCAPE-Bookmark-file-1>"));
        assert!(html.contains("&amp;"));
        assert!(html.contains("&lt;B&gt;"));
        assert!(html.contains("&quot;Quoted&quot;"));

        // Add a duplicate, a lowercase tag, and a non-http link to verify parser hygiene.
        let messy = format!(
            "{html}\n<dt><a href='https://rust-lang.org/' add_date='999'>Dup</a>\n\
             <DT><A HREF=\"javascript:alert(1)\">Bad</A>\n\
             <dt><a href=\"http://extra.example/\" add_date=\"42\">Extra &amp; More</a>"
        );
        let imported = import_netscape_html_tree(&messy).bookmarks;
        assert_eq!(imported.len(), 3);
        assert_eq!(imported[0].url, original[0].url);
        assert_eq!(imported[0].title, original[0].title);
        assert_eq!(imported[0].added_at, original[0].added_at);
        assert_eq!(imported[1].url, original[1].url);
        assert_eq!(imported[1].title, "Rust");
        assert_eq!(imported[2].url, "http://extra.example/");
        assert_eq!(imported[2].title, "Extra & More");
        assert_eq!(imported[2].added_at, 42);
    }

    #[test]
    fn portable_json_round_trip_and_sanitization() {
        let mut cfg = Config::default();
        cfg.appearance.accent_color = "not-a-color; bad".into();
        cfg.home_page = "   ".into();
        cfg.downloads.folder = "relative/path".into();
        let scripts = serde_json::json!([
            { "id": "r1", "name": "Test", "pattern": "*.example.com", "enabled": true, "css": "body{}", "js": "" }
        ]);

        let exported = export_portable_json(&cfg, &scripts).unwrap();
        let (imported_cfg, imported_scripts) = import_portable_json(&exported).unwrap();

        assert_eq!(imported_cfg.appearance.accent_color, crate::config::DEFAULT_ACCENT);
        assert_eq!(imported_cfg.home_page, crate::branding::internal_url("newtab"));
        assert!(imported_cfg.downloads.folder.is_empty());
        assert_eq!(imported_scripts, scripts);

        // Reject unsupported future format version.
        let future = r#"{"formatVersion": 999, "config": {}, "userscripts": []}"#;
        assert!(import_portable_json(future).is_err());
    }

    #[test]
    fn scan_chromium_and_gecko_roots_on_temp_dirs() {
        let dir = tempfile::tempdir().unwrap();

        // Chromium root with Default + Profile 1 (only Profile 1 has Preferences display name).
        let chrome_root = dir.path().join("Chrome");
        let p_def = chrome_root.join("Default");
        let p_one = chrome_root.join("Profile 1");
        fs::create_dir_all(&p_def).unwrap();
        fs::create_dir_all(&p_one).unwrap();
        fs::write(p_def.join("Bookmarks"), "{}").unwrap();
        fs::write(p_one.join("History"), "").unwrap();
        fs::write(p_one.join("Preferences"), r#"{"profile":{"name":"Work"}}"#).unwrap();

        let mut found = Vec::new();
        let mut seen = HashSet::new();
        scan_chromium_root("chrome", "Google Chrome", &chrome_root, false, &mut found, &mut seen);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].profile_name, "Default");
        assert!(found[0].has_bookmarks && !found[0].has_history);
        assert_eq!(found[1].profile_name, "Work");
        assert!(!found[1].has_bookmarks && found[1].has_history);

        // Gecko root with profiles.ini.
        let ff_root = dir.path().join("Firefox");
        let ff_prof = ff_root.join("Profiles").join("abcd.default-release");
        fs::create_dir_all(&ff_prof).unwrap();
        fs::write(ff_prof.join("places.sqlite"), "").unwrap();
        fs::write(
            ff_root.join("profiles.ini"),
            "[Profile0]\nName=default-release\nIsRelative=1\nPath=Profiles/abcd.default-release\n",
        )
        .unwrap();

        let mut ff_found = Vec::new();
        scan_gecko_root("firefox", "Mozilla Firefox", &ff_root, &mut ff_found, &mut seen);
        assert_eq!(ff_found.len(), 1);
        assert_eq!(ff_found[0].family, BrowserFamily::Gecko);
        assert_eq!(ff_found[0].profile_name, "default-release");
        assert!(ff_found[0].has_bookmarks && ff_found[0].has_history);
        assert!(ff_found[0].has_top_sites && !ff_found[0].has_search_engines);
        assert_eq!(ff_found[0].icon_id, "firefox");
    }

    #[test]
    fn chromium_local_state_multi_profile_friendly_names_and_caps() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("ChromeUserData");
        for name in ["Default", "Profile 1", "Profile 10", "Profile 2", "System Profile", "Guest Profile"] {
            let p = root.join(name);
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("Bookmarks"), "{}").unwrap();
        }
        fs::write(root.join("Profile 1").join("Top Sites"), "").unwrap();
        fs::write(root.join("Profile 2").join("Web Data"), "").unwrap();
        fs::write(root.join("Profile 10").join("Preferences"), r#"{"profile":{"name":"Fallback Prefs"}}"#).unwrap();
        fs::write(
            root.join("Local State"),
            r#"{
                "profile": {
                    "info_cache": {
                        "Default": { "name": "Pessoal", "user_name": "me@example.com" },
                        "Profile 1": { "name": "", "user_name": "work@corp.example" },
                        "Profile 2": { "name": "Estudos" },
                        "System Profile": { "name": "System" }
                    }
                }
            }"#,
        )
        .unwrap();

        let mut found = Vec::new();
        let mut seen = HashSet::new();
        scan_chromium_root("chrome", "Google Chrome", &root, false, &mut found, &mut seen);
        let labels: Vec<(&str, &str)> = found.iter().map(|b| (b.id.as_str(), b.profile_name.as_str())).collect();
        assert_eq!(
            labels,
            vec![
                ("chrome:default", "Pessoal"),
                ("chrome:profile-1", "work@corp.example"),
                ("chrome:profile-2", "Estudos"),
                ("chrome:profile-10", "Fallback Prefs"),
            ]
        );
        assert!(found[1].has_top_sites && !found[1].has_search_engines);
        assert!(found[2].has_search_engines && !found[2].has_top_sites);
        assert!(found.iter().all(|b| b.icon_id == "chrome"));
    }

    #[test]
    fn gecko_profiles_ini_relative_absolute_default_and_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let ff_root = dir.path().join("Firefox");
        let abs_prof = dir.path().join("ExternalProfile");
        let rel_prof = ff_root.join("Profiles").join("rel123.default-release");
        fs::create_dir_all(&abs_prof).unwrap();
        fs::create_dir_all(&rel_prof).unwrap();
        fs::write(abs_prof.join("places.sqlite"), "").unwrap();
        fs::write(rel_prof.join("places.sqlite"), "").unwrap();

        let ini = format!(
            "[Profile0]\nName=External\nIsRelative=0\nPath={}\n\n\
             [Profile1]\nName=Main\nIsRelative=1\nPath=Profiles/rel123.default-release\nDefault=1\n\n\
             [Profile2]\nName=Escape\nIsRelative=1\nPath=../../evil\n\n\
             [abcdefé]\nPath=x\n[é]\n[]\n[",
            abs_prof.display()
        );
        let parsed = parse_gecko_profiles_ini(&ff_root, &ini);
        assert_eq!(parsed.len(), 2, "traversal entry must be rejected");
        assert_eq!(parsed[0].0, "Main", "Default=1 profile must come first");
        assert_eq!(parsed[0].1, rel_prof);
        assert_eq!(parsed[1].0, "External");
        assert_eq!(parsed[1].1, abs_prof);
    }

    #[test]
    fn newer_chromium_says_which_engines_are_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let conn = Connection::open(dir.path().join("Web Data")).unwrap();
        conn.execute_batch(
            "CREATE TABLE keywords (id INTEGER PRIMARY KEY, short_name TEXT, keyword TEXT, url TEXT, is_active INTEGER);
             INSERT INTO keywords VALUES (1, 'Google', 'google.com', '{google:baseURL}search?q={searchTerms}', 0);
             INSERT INTO keywords VALUES (2, 'Shop', 'shop.example', 'https://shop.example/?q={searchTerms}', 0);
             INSERT INTO keywords VALUES (3, 'Maps', 'maps.example', 'https://maps.example/?q={searchTerms}', 1);
             INSERT INTO keywords VALUES (4, 'Off', 'off', 'https://off.example/?q={searchTerms}', NULL);",
        )
        .unwrap();
        drop(conn);
        let prefs = r#"{"default_search_provider_data":{"template_url_data":{"keyword":"google.com"}}}"#;
        fs::write(dir.path().join("Preferences"), prefs).unwrap();
        let engines = read_chromium_search_engines_from_profile(dir.path()).unwrap();
        let found: Vec<_> = engines.iter().map(|e| (&*e.engine.name, e.is_default)).collect();
        assert_eq!(found, [("Google", true), ("Maps", false)]);
    }

    #[test]
    fn chromium_tree_top_sites_search_engines_preview_and_progress() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("Default");
        fs::create_dir_all(&profile).unwrap();

        // Bookmarks JSON with nested folders + empty synced root.
        fs::write(
            profile.join("Bookmarks"),
            r#"{
                "roots": {
                    "bookmark_bar": {
                        "type": "folder",
                        "name": "Bookmarks bar",
                        "children": [
                            {"type": "url", "name": "Rust", "url": "https://www.rust-lang.org/", "date_added": "13348540800000000"},
                            {"type": "folder", "name": "Dev", "children": [
                                {"type": "url", "name": "Docs.rs", "url": "https://docs.rs/", "date_added": "13348540800000000"}
                            ]}
                        ]
                    },
                    "other": {
                        "type": "folder",
                        "name": "Other bookmarks",
                        "children": [
                            {"type": "folder", "name": "Empty", "children": []}
                        ]
                    },
                    "synced": {"type": "folder", "name": "Mobile", "children": []}
                }
            }"#,
        )
        .unwrap();

        // History with 1 recent (10 days ago) and 1 old (120 days ago).
        let now = unix_now();
        let wk_recent = (now - 10 * 24 * 3600 + WEBKIT_EPOCH_OFFSET_SECS) * 1_000_000;
        let wk_old = (now - 120 * 24 * 3600 + WEBKIT_EPOCH_OFFSET_SECS) * 1_000_000;
        {
            let conn = Connection::open(profile.join("History")).unwrap();
            conn.execute_batch(
                "CREATE TABLE urls (id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INT, last_visit_time INT);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO urls (url, title, visit_count, last_visit_time) VALUES ('https://recent.example/', 'Recent', 5, ?1)",
                params![wk_recent],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO urls (url, title, visit_count, last_visit_time) VALUES ('https://old.example/', 'Old', 2, ?1)",
                params![wk_old],
            )
            .unwrap();
        }

        // Top Sites SQLite.
        {
            let conn = Connection::open(profile.join("Top Sites")).unwrap();
            conn.execute_batch(
                "CREATE TABLE top_sites (url TEXT PRIMARY KEY, url_rank INTEGER, title TEXT);
                 INSERT INTO top_sites (url, url_rank, title) VALUES ('https://github.com/', 0, 'GitHub');
                 INSERT INTO top_sites (url, url_rank, title) VALUES ('https://crates.io/', 1, 'Crates');",
            )
            .unwrap();
        }

        // Web Data SQLite with valid, default, google:baseURL, and invalid search engines.
        {
            let conn = Connection::open(profile.join("Web Data")).unwrap();
            conn.execute_batch(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
                 CREATE TABLE keywords (id INTEGER PRIMARY KEY, short_name TEXT, keyword TEXT, url TEXT, usage_count INTEGER);
                 INSERT INTO meta (key, value) VALUES ('Default Search Provider ID', '2');
                 INSERT INTO keywords VALUES (1, 'Google', 'google.com', '{google:baseURL}search?q={searchTerms}', 10);
                 INSERT INTO keywords VALUES (2, 'Kagi', 'kagi', 'https://kagi.com/search?q={searchTerms}', 5);
                 INSERT INTO keywords VALUES (5, 'Rust docs', 'docs', 'https://docs.rs/releases/search?query={searchTerms}', 2);
                 INSERT INTO keywords VALUES (3, 'EvilJS', 'bad', 'javascript:alert({searchTerms})', 1);
                 INSERT INTO keywords VALUES (4, 'Unresolved', 'weird', 'https://x.test/?q={searchTerms}&e={unknownToken}', 1);",
            )
            .unwrap();
        }

        let tree = parse_chromium_bookmarks_tree(&fs::read_to_string(profile.join("Bookmarks")).unwrap()).unwrap();
        assert_eq!(tree.folders.len(), 2, "empty folders must be omitted");
        assert_eq!(tree.folders[0].name, "Bookmarks bar");
        assert!(tree.folders[0].is_toolbar);
        assert_eq!(tree.folders[1].name, "Dev");
        assert_eq!(tree.folders[1].parent_index, Some(0));
        assert_eq!(tree.bookmarks.len(), 2);

        let engines = read_chromium_search_engines_from_profile(&profile).unwrap();
        let found: Vec<_> = engines.iter().map(|e| (&*e.engine.name, &*e.engine.url, e.is_default)).collect();
        assert_eq!(
            found,
            [
                ("Kagi", "https://kagi.com/search?q=%s", true),
                ("Rust docs", "https://docs.rs/releases/search?query=%s", false),
            ],
            "not the ones that the browser only noted"
        );

        let browser = DetectedBrowser {
            id: "chrome:default".into(),
            name: "Google Chrome".into(),
            profile_name: "Personal".into(),
            icon_id: "chrome".into(),
            family: BrowserFamily::Chromium,
            profile_path: profile,
            has_bookmarks: true,
            has_history: true,
            has_top_sites: true,
            has_search_engines: true,
        };

        let preview = preview_browser(&browser, HistoryRange::Days90, &[], "en");
        assert_eq!((preview.browser_id.as_str(), preview.history_range), ("chrome:default", HistoryRange::Days90));
        assert_eq!(preview.bookmarks_count, 2);
        assert_eq!(preview.folders_count, 2);
        assert_eq!(preview.history_count, 1, "120-day-old visit excluded by 90d range");
        assert_eq!(preview.quick_links_count, 2, "the most visited sites, as the page says");
        assert_eq!(preview.search_engines_count, 2);
        assert_eq!(preview.detected_default_search.as_ref().unwrap().engine.name, "Kagi");

        let store = Store::open_in_memory().unwrap();
        let stages = std::sync::Mutex::new(Vec::<String>::new());
        let opts = ImportOptions {
            bookmarks: true,
            preserve_folders: true,
            history: true,
            history_range: HistoryRange::Days30,
            quick_links: true,
            search_engines: true,
            tabs: false,
            duplicate_policy: DuplicatePolicy::Skip,
        };
        let found = read_browser(&browser, &opts, &[], "en", |stage, _| stages.lock().unwrap().push(stage.to_string()));
        assert!(found.unread.is_empty());
        assert_eq!(stages.into_inner().unwrap(), ["reading", "history", "search", "saving"]);
        assert_eq!(found.quick_links[0].url, "https://github.com/");
        assert_eq!(found.search_engines.len(), 2);
        let (added, folders, _) =
            store.import_bookmarks_with_folders(&found.folders, &found.bookmarks, "batch", opts.duplicate_policy).unwrap();
        assert_eq!((added, folders), (2, 2));
        assert_eq!(store.import_history_with_batch_policy(&found.history, Some("batch"), opts.duplicate_policy).unwrap(), (1, 0));
        let flat = read_browser(&browser, &ImportOptions { preserve_folders: false, ..opts }, &[], "en", |_, _| {});
        assert!(flat.folders.is_empty() && flat.bookmarks.iter().all(|b| b.folder_index.is_none()));

        // Undo removes everything created by this batch.
        let undone = store.undo_import_batch("batch");
        assert_eq!(undone.bookmarks_deleted, 2);
        assert_eq!(undone.folders_deleted, 2);
        assert_eq!(undone.history_deleted, 1);
        assert!(store.bookmarks("").unwrap().is_empty());
        assert!(store.list_bookmark_folders().is_empty());
        assert_eq!(store.history_count().unwrap(), 0);
    }

    #[test]
    fn firefox_places_nested_folders_and_history_range() {
        let dir = tempfile::tempdir().unwrap();
        let places = dir.path().join("places.sqlite");
        let now = unix_now();
        let pr_10d = (now - 10 * 24 * 3600) * 1_000_000;
        let pr_60d = (now - 60 * 24 * 3600) * 1_000_000;
        let pr_200d = (now - 200 * 24 * 3600) * 1_000_000;
        {
            let conn = Connection::open(&places).unwrap();
            conn.execute_batch(
                "CREATE TABLE moz_places (id INTEGER PRIMARY KEY, url TEXT, title TEXT, visit_count INT, last_visit_date INT);
                 CREATE TABLE moz_bookmarks (id INTEGER PRIMARY KEY, type INT, fk INT, parent INT, position INT, title TEXT, guid TEXT, dateAdded INT);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO moz_places VALUES (1, 'https://mozilla.org/', 'Mozilla', 12, ?1)",
                params![pr_10d],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO moz_places VALUES (2, 'https://rust-lang.org/', 'Rust', 4, ?1)",
                params![pr_60d],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO moz_places VALUES (3, 'https://ancient.example/', 'Ancient', 1, ?1)",
                params![pr_200d],
            )
            .unwrap();
            // Folder tree: root -> toolbar -> News; root -> tags -> TagA (ignored!).
            conn.execute_batch(
                "INSERT INTO moz_bookmarks VALUES (1, 2, NULL, 0, 0, '', 'root________', 0);
                 INSERT INTO moz_bookmarks VALUES (2, 2, NULL, 1, 0, 'toolbar', 'toolbar_____', 0);
                 INSERT INTO moz_bookmarks VALUES (3, 2, NULL, 2, 0, 'News', 'news________', 0);
                 INSERT INTO moz_bookmarks VALUES (4, 2, NULL, 1, 1, 'tags', 'tags________', 0);
                 INSERT INTO moz_bookmarks VALUES (5, 2, NULL, 4, 0, 'TagA', 'taga________', 0);
                 INSERT INTO moz_bookmarks VALUES (10, 1, 1, 3, 0, 'Mozilla', 'bm1_________', 1000000);
                 INSERT INTO moz_bookmarks VALUES (11, 1, 2, 5, 0, 'Tagged', 'bm2_________', 1000000);",
            )
            .unwrap();
        }

        let tree = read_firefox_bookmarks_tree(&places, "pt-BR").unwrap();
        assert_eq!(tree.folders.len(), 2);
        assert_eq!(tree.folders[0].name, "Barra de favoritos");
        assert!(tree.folders[0].is_toolbar);
        assert_eq!(tree.folders[1].name, "News");
        assert_eq!(tree.folders[1].parent_index, Some(0));
        assert_eq!(tree.bookmarks.len(), 1, "bookmarks under tags________ must be skipped");
        assert_eq!(tree.bookmarks[0].url, "https://mozilla.org/");
        assert_eq!(tree.bookmarks[0].folder_index, Some(1));

        assert_eq!(read_firefox_history_range(&places, HistoryRange::Days30, now, 100).unwrap().len(), 1);
        assert_eq!(read_firefox_history_range(&places, HistoryRange::Days90, now, 100).unwrap().len(), 2);
        assert_eq!(read_firefox_history_range(&places, HistoryRange::All, now, 100).unwrap().len(), 3);
    }

    #[test]
    fn a_file_without_ends_is_read_once() {
        assert_eq!(unescape_html("a &amp; b & c; &#x41;&#0066; &nope; &"), "a & b & c; AB &nope; &");
        let started = std::time::Instant::now();
        let tags = "<A HREF=\"https://a.test/\">x<H3>y &".repeat(60_000);
        assert!(import_netscape_html_tree(&tags).bookmarks.is_empty());
        let title = format!("<A HREF=\"https://a.test/\">{}</A>", "& ".repeat(1_000_000));
        assert_eq!(import_netscape_html_tree(&title).bookmarks.len(), 1);
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
    }

    #[test]
    fn netscape_html_nested_folder_round_trip() {
        let folders = vec![
            BookmarkFolder { id: 1, name: "Bar & Tools".into(), parent_id: None, position: 1, is_toolbar: true },
            BookmarkFolder { id: 2, name: "Sub".into(), parent_id: Some(1), position: 1, is_toolbar: false },
        ];
        let bms = vec![
            Bookmark {
                url: "https://root.example/".into(),
                title: "Root".into(),
                added_at: 100,
                favicon: None,
                folder_id: None,
            },
            Bookmark {
                url: "https://sub.example/".into(),
                title: "Sub Link".into(),
                added_at: 200,
                favicon: None,
                folder_id: Some(2),
            },
        ];

        let html = export_netscape_html_with_folders(&bms, &folders);
        assert!(html.contains("PERSONAL_TOOLBAR_FOLDER=\"true\""));
        assert!(html.contains("Bar &amp; Tools"));

        let extra = format!("{html}\n<DT><H3>Empty Folder</H3>\n<DL><p>\n</DL><p>\n");
        let tree = import_netscape_html_tree(&extra);
        assert_eq!(tree.folders.len(), 2, "empty folder must be omitted");
        assert_eq!(tree.folders[0].name, "Bar & Tools");
        assert!(tree.folders[0].is_toolbar);
        assert_eq!(tree.folders[1].name, "Sub");
        assert_eq!(tree.folders[1].parent_index, Some(0));
        assert_eq!(tree.bookmarks.len(), 2);
        assert_eq!(tree.bookmarks[0].folder_index, None);
        assert_eq!(tree.bookmarks[1].folder_index, Some(1));
    }
}
