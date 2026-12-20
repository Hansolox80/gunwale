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

use crate::config::{Config, MAX_QUICK_LINKS, QuickLink};
use crate::favicons;
use crate::navigation;
use crate::storage::{Bookmark, Store, unix_now};

/// Seconds between the Windows/WebKit epoch (`1601-01-01`) and Unix epoch (`1970-01-01`).
const WEBKIT_EPOCH_OFFSET_SECS: i64 = 11_644_473_600;

/// Safety cap for history rows imported in one operation.
pub const MAX_IMPORT_HISTORY: usize = 5_000;

/// Maximum `Preferences` / `Bookmarks` / backup JSON size accepted (8 MB).
const MAX_JSON_BYTES: u64 = 8 * 1024 * 1024;

/// Current version of the portable JSON backup format.
pub const PORTABLE_FORMAT_VERSION: u32 = 1;

/// Maximum folder nesting depth walked in Chromium bookmark trees.
const MAX_BOOKMARK_DEPTH: usize = 64;

/// Maximum errors recorded in [`ImportResult::errors`].
const MAX_IMPORT_ERRORS: usize = 20;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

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
    pub family: BrowserFamily,
    pub profile_path: PathBuf,
    pub has_bookmarks: bool,
    pub has_history: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ImportOptions {
    pub bookmarks: bool,
    pub history: bool,
    pub quick_links: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedBookmark {
    pub url: String,
    pub title: String,
    pub added_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedHistoryEntry {
    pub url: String,
    pub title: String,
    pub visit_count: i64,
    pub last_visit: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ImportResult {
    pub bookmarks_imported: usize,
    pub bookmarks_skipped: usize,
    pub history_imported: usize,
    pub quick_links_added: usize,
    pub errors: Vec<String>,
}

/// Portable settings + userscripts export bundle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PortableBackup {
    pub format_version: u32,
    pub config: Config,
    pub userscripts: serde_json::Value,
}

impl Default for PortableBackup {
    fn default() -> Self {
        Self {
            format_version: PORTABLE_FORMAT_VERSION,
            config: Config::default(),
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
        let base = std::env::temp_dir().join(format!("mbrowser-import-{pid}-{seq}-{nanos}.sqlite"));
        let guard =
            Self { wal_path: append_suffix(&base, "-wal"), shm_path: append_suffix(&base, "-shm"), db_path: base };

        fs::copy(source, &guard.db_path).map_err(|e| format!("could not copy {}: {e}", source.display()))?;

        // Copy WAL and SHM sidecars when present so uncommitted WAL pages are
        // visible without ever touching the source browser's files.
        let src_wal = append_suffix(source, "-wal");
        if src_wal.is_file()
            && let Err(e) = fs::copy(&src_wal, &guard.wal_path)
        {
            tracing::debug!("could not copy WAL sidecar {}: {e}", src_wal.display());
        }
        let src_shm = append_suffix(source, "-shm");
        if src_shm.is_file()
            && let Err(e) = fs::copy(&src_shm, &guard.shm_path)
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
    let mut found = Vec::new();
    let mut seen_ids = HashSet::new();

    for root in platform_browser_roots() {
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

fn read_chromium_profile_display_name(profile_dir: &Path, fallback: &str) -> String {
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
    fallback.to_string()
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

    if flat_profile {
        let has_bookmarks = root.join("Bookmarks").is_file();
        let has_history = root.join("History").is_file();
        if has_bookmarks || has_history {
            let profile_name = read_chromium_profile_display_name(root, "Default");
            push_unique_browser(
                out,
                seen_ids,
                DetectedBrowser {
                    id: format!("{slug}:default"),
                    name: name.to_string(),
                    profile_name,
                    family: BrowserFamily::Chromium,
                    profile_path: root.to_path_buf(),
                    has_bookmarks,
                    has_history,
                },
            );
            return;
        }
    }

    const CANDIDATES: [&str; 6] = ["Default", "Profile 1", "Profile 2", "Profile 3", "Profile 4", "Profile 5"];
    for dir_name in CANDIDATES {
        let profile_dir = root.join(dir_name);
        if !profile_dir.is_dir() {
            continue;
        }
        let has_bookmarks = profile_dir.join("Bookmarks").is_file();
        let has_history = profile_dir.join("History").is_file();
        if !has_bookmarks && !has_history {
            continue;
        }
        let profile_name = read_chromium_profile_display_name(&profile_dir, dir_name);
        push_unique_browser(
            out,
            seen_ids,
            DetectedBrowser {
                id: format!("{slug}:{}", slugify(dir_name)),
                name: name.to_string(),
                profile_name,
                family: BrowserFamily::Chromium,
                profile_path: profile_dir,
                has_bookmarks,
                has_history,
            },
        );
    }
}

fn parse_gecko_profiles_ini(root: &Path, ini: &str) -> Vec<(String, PathBuf)> {
    let mut results = Vec::new();
    let mut in_profile = false;
    let mut name: Option<String> = None;
    let mut path: Option<String> = None;
    let mut is_relative = true;

    let flush = |results: &mut Vec<(String, PathBuf)>,
                 name: &mut Option<String>,
                 path: &mut Option<String>,
                 is_relative: &mut bool| {
        if let Some(raw_path) = path.take() {
            let normalized = raw_path.trim().replace('\\', "/");
            if !normalized.is_empty() {
                let resolved = if *is_relative {
                    let mut p = root.to_path_buf();
                    for seg in normalized.split('/').filter(|s| !s.is_empty() && *s != ".") {
                        if seg == ".." {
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
                results.push((label, resolved));
            }
        }
        *name = None;
        *is_relative = true;
    };

    for line in ini.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            if in_profile {
                flush(&mut results, &mut name, &mut path, &mut is_relative);
            }
            let section = &line[1..line.len() - 1];
            in_profile = section.len() >= 7 && section[..7].eq_ignore_ascii_case("profile");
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
            }
        }
    }
    if in_profile {
        flush(&mut results, &mut name, &mut path, &mut is_relative);
    }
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
                family: BrowserFamily::Gecko,
                profile_path: profile_dir,
                has_bookmarks: true,
                has_history: true,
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
            slug: "firefox",
            name: "Mozilla Firefox",
            family: BrowserFamily::Gecko,
            path: home.join(".mozilla").join("firefox"),
            flat_profile: false,
        },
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
    ]
}

// ---------------------------------------------------------------------------
// Parsers (Chromium & Firefox)
// ---------------------------------------------------------------------------

/// Parse a Chromium `Bookmarks` JSON file. Recursively walks
/// `roots.{bookmark_bar,other,synced}`, keeps only `http://` / `https://` URLs,
/// converts WebKit timestamps to Unix seconds, and deduplicates by URL.
pub fn parse_chromium_bookmarks_json(json: &str) -> Result<Vec<ImportedBookmark>, String> {
    let root: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("invalid Chromium bookmarks JSON: {e}"))?;
    let Some(roots) = root.get("roots").and_then(|v| v.as_object()) else {
        return Err("missing 'roots' object in Chromium bookmarks JSON".to_string());
    };

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for key in ["bookmark_bar", "other", "synced"] {
        if let Some(node) = roots.get(key) {
            walk_chromium_node(node, 0, &mut out, &mut seen);
        }
    }
    Ok(out)
}

fn walk_chromium_node(
    node: &serde_json::Value,
    depth: usize,
    out: &mut Vec<ImportedBookmark>,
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
            if is_http_url(url) && seen.insert(url.to_string()) {
                let title = obj.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                let raw_ts = obj
                    .get("date_added")
                    .and_then(|v| v.as_str().and_then(|s| s.parse::<i64>().ok()).or_else(|| v.as_i64()))
                    .unwrap_or(0);
                out.push(ImportedBookmark { url: url.to_string(), title, added_at: webkit_to_unix_secs(raw_ts) });
            }
        }
        return;
    }
    if let Some(children) = obj.get("children").and_then(|v| v.as_array()) {
        for child in children {
            walk_chromium_node(child, depth + 1, out, seen);
        }
    }
}

/// Read up to `limit` history entries from a Chromium `History` SQLite database
/// via a safe temporary copy.
pub fn read_chromium_history(history_db: &Path, limit: usize) -> Result<Vec<ImportedHistoryEntry>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    with_temp_sqlite_copy(history_db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT url, COALESCE(title, ''), COALESCE(visit_count, 1), COALESCE(last_visit_time, 0)
             FROM urls
             WHERE url LIKE 'http://%' OR url LIKE 'https://%'
             ORDER BY last_visit_time DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (raw_url, title, visits, last_visit_raw) = row?;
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

/// Read bookmarks from a Firefox / Gecko `places.sqlite` database via a safe
/// temporary copy.
pub fn read_firefox_bookmarks(places_db: &Path) -> Result<Vec<ImportedBookmark>, String> {
    with_temp_sqlite_copy(places_db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT p.url, COALESCE(NULLIF(b.title, ''), p.title, ''), COALESCE(b.dateAdded, 0)
             FROM moz_bookmarks b
             INNER JOIN moz_places p ON b.fk = p.id
             WHERE b.type = 1
               AND (p.url LIKE 'http://%' OR p.url LIKE 'https://%')
             ORDER BY b.dateAdded ASC, b.id ASC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))?;
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for row in rows {
            let (raw_url, title, date_added) = row?;
            let url = raw_url.trim();
            if is_http_url(url) && seen.insert(url.to_string()) {
                out.push(ImportedBookmark {
                    url: url.to_string(),
                    title: title.trim().to_string(),
                    added_at: prtime_to_unix_secs(date_added),
                });
            }
        }
        Ok(out)
    })
}

/// Read up to `limit` history entries from a Firefox / Gecko `places.sqlite`
/// database via a safe temporary copy.
pub fn read_firefox_history(places_db: &Path, limit: usize) -> Result<Vec<ImportedHistoryEntry>, String> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    with_temp_sqlite_copy(places_db, |conn| {
        let mut stmt = conn.prepare(
            "SELECT url, COALESCE(title, ''), COALESCE(visit_count, 1), last_visit_date
             FROM moz_places
             WHERE last_visit_date IS NOT NULL
               AND (url LIKE 'http://%' OR url LIKE 'https://%')
             ORDER BY last_visit_date DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (raw_url, title, visits, last_visit_raw) = row?;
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
    bookmarks: &[ImportedBookmark],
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
            out.push(QuickLink { title, url });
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
                out.push(QuickLink { title, url });
            }
        }
    }

    out
}

fn push_error(errors: &mut Vec<String>, msg: String) {
    if errors.len() < MAX_IMPORT_ERRORS {
        errors.push(msg);
    }
}

/// Import selected data (bookmarks, history, and/or quick links) from a
/// detected browser profile into `store`, returning import counts/errors and
/// any newly suggested [`QuickLink`]s to append to `Config::quick_links`.
pub fn import_from_profile(
    browser: &DetectedBrowser,
    opts: &ImportOptions,
    store: &Store,
    existing_quick_links: &[QuickLink],
) -> (ImportResult, Vec<QuickLink>) {
    let mut result = ImportResult::default();
    let now = unix_now();

    let mut bookmarks = Vec::new();
    if opts.bookmarks || opts.quick_links {
        let loaded = match browser.family {
            BrowserFamily::Chromium => {
                let path = browser.profile_path.join("Bookmarks");
                read_text_capped(&path, MAX_JSON_BYTES).and_then(|s| parse_chromium_bookmarks_json(&s))
            }
            BrowserFamily::Gecko => read_firefox_bookmarks(&browser.profile_path.join("places.sqlite")),
        };
        match loaded {
            Ok(list) => bookmarks = list,
            Err(e) if opts.bookmarks => push_error(&mut result.errors, format!("bookmarks: {e}")),
            Err(_) => {}
        }
    }

    if opts.bookmarks && !bookmarks.is_empty() {
        let batch: Vec<(String, String, i64)> = bookmarks
            .iter()
            .map(|bm| (bm.url.clone(), bm.title.clone(), if bm.added_at > 0 { bm.added_at } else { now }))
            .collect();
        match store.import_bookmarks_batch(&batch) {
            Ok((inserted, skipped)) => {
                result.bookmarks_imported = inserted;
                result.bookmarks_skipped = skipped;
            }
            Err(e) => push_error(&mut result.errors, format!("bookmarks import failed: {e}")),
        }
    }

    let mut history = Vec::new();
    if opts.history || opts.quick_links {
        let loaded = match browser.family {
            BrowserFamily::Chromium => read_chromium_history(&browser.profile_path.join("History"), MAX_IMPORT_HISTORY),
            BrowserFamily::Gecko => {
                read_firefox_history(&browser.profile_path.join("places.sqlite"), MAX_IMPORT_HISTORY)
            }
        };
        match loaded {
            Ok(list) => history = list,
            Err(e) if opts.history => push_error(&mut result.errors, format!("history: {e}")),
            Err(_) => {}
        }
    }

    if opts.history && !history.is_empty() {
        let batch: Vec<(String, String, i64, i64)> = history
            .iter()
            .map(|entry| {
                let at = if entry.last_visit > 0 { entry.last_visit } else { now };
                (entry.url.clone(), entry.title.clone(), entry.visit_count.max(1), at)
            })
            .collect();
        match store.import_history_batch(&batch) {
            Ok(imported) => result.history_imported = imported,
            Err(e) => push_error(&mut result.errors, format!("history import failed: {e}")),
        }
    }

    let added_quick_links = if opts.quick_links {
        let remaining = MAX_QUICK_LINKS.saturating_sub(existing_quick_links.len());
        let links = extract_top_quick_links(&history, &bookmarks, existing_quick_links, remaining);
        result.quick_links_added = links.len();
        links
    } else {
        Vec::new()
    };

    (result, added_quick_links)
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
        let Some(semi) = rest.find(';') else {
            out.push_str(rest);
            return out;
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

/// Export bookmarks in the universal Netscape Bookmark File HTML format
/// understood by every major browser.
pub fn export_netscape_html(bookmarks: &[Bookmark]) -> String {
    let mut out = String::with_capacity(256 + bookmarks.len() * 96);
    out.push_str("<!DOCTYPE NETSCAPE-Bookmark-file-1>\n");
    out.push_str("<!-- This is an automatically generated file.\n");
    out.push_str("     It will be read and overwritten.\n");
    out.push_str("     DO NOT EDIT! -->\n");
    out.push_str("<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n");
    out.push_str("<TITLE>Bookmarks</TITLE>\n");
    out.push_str("<H1>Bookmarks</H1>\n");
    out.push_str("<DL><p>\n");
    for b in bookmarks {
        let href = escape_html(&b.url);
        let title = escape_html(&b.title);
        let added = b.added_at.max(0);
        out.push_str(&format!("    <DT><A HREF=\"{href}\" ADD_DATE=\"{added}\">{title}</A>\n"));
    }
    out.push_str("</DL><p>\n");
    out
}

/// Parse bookmarks from a Netscape Bookmarks HTML file (case-insensitive `<a
/// href="..." add_date="...">title</a>`, HTML entity unescaping, `http://` /
/// `https://` filtering, and URL deduplication).
pub fn import_netscape_html(html: &str) -> Vec<ImportedBookmark> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let bytes = html.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        let Some(rel_lt) = html[i..].find('<') else {
            break;
        };
        let tag_start = i + rel_lt;
        if tag_start + 2 >= bytes.len() {
            break;
        }
        let next = bytes[tag_start + 1];
        let after = bytes[tag_start + 2];
        if !(next.eq_ignore_ascii_case(&b'a') && after.is_ascii_whitespace()) {
            i = tag_start + 1;
            continue;
        }

        // Find end of opening `<a ...>` tag while respecting quoted attributes.
        let Some(tag_end) = find_tag_end(html, tag_start + 2) else {
            break;
        };
        let attrs = &html[tag_start + 2..tag_end];
        let content_start = tag_end + 1;

        let Some((content_end, next_pos)) = find_closing_a(html, content_start) else {
            i = content_start;
            continue;
        };

        let (href_opt, add_date) = parse_anchor_attrs(attrs);
        if let Some(raw_href) = href_opt {
            let url = unescape_html(raw_href.trim());
            let url = url.trim();
            if is_http_url(url) && seen.insert(url.to_string()) {
                let title = unescape_html(html[content_start..content_end].trim());
                out.push(ImportedBookmark { url: url.to_string(), title, added_at: add_date.max(0) });
            }
        }
        i = next_pos;
    }

    out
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

fn find_closing_a(html: &str, from: usize) -> Option<(usize, usize)> {
    let bytes = html.as_bytes();
    let mut i = from;
    while i < bytes.len() {
        let rel = html[i..].find('<')?;
        let pos = i + rel;
        if pos + 3 < bytes.len() && bytes[pos + 1] == b'/' && bytes[pos + 2].eq_ignore_ascii_case(&b'a') {
            let mut end = pos + 3;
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
    if raw.len() as u64 > MAX_JSON_BYTES {
        return Err(format!("backup exceeds {MAX_JSON_BYTES} byte limit"));
    }
    let mut bundle: PortableBackup =
        serde_json::from_str(raw).map_err(|e| format!("invalid portable backup JSON: {e}"))?;
    if bundle.format_version > PORTABLE_FORMAT_VERSION {
        return Err(format!(
            "unsupported backup format version {} (max supported: {PORTABLE_FORMAT_VERSION})",
            bundle.format_version
        ));
    }
    bundle.config.sanitize();
    Ok((bundle.config, bundle.userscripts))
}

#[cfg(test)]
mod tests {
    use super::*;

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

        let list = parse_chromium_bookmarks_json(json).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(
            list[0],
            ImportedBookmark {
                url: "https://www.rust-lang.org/".into(),
                title: "Rust Lang".into(),
                added_at: 1_704_067_200,
            }
        );
        assert_eq!(list[1].url, "https://docs.rs/");
        assert_eq!(list[1].title, "Docs.rs");
        assert_eq!(list[2].url, "http://example.com/path");
        assert_eq!(list[2].added_at, 0);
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
        let entries = read_chromium_history(&db_path, 10).unwrap();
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

        let bms = read_firefox_bookmarks(&places_path).unwrap();
        let hist = read_firefox_history(&places_path, 10).unwrap();

        // Verify with_temp_sqlite_copy never opens the source DB in-place and
        // always deletes the temp DB + -wal/-shm sidecars on return and on panic.
        let opened_path: PathBuf = with_temp_sqlite_copy(&places_path, |c| {
            c.query_row("PRAGMA database_list", [], |r| r.get::<_, String>(2)).map(PathBuf::from)
        })
        .unwrap();
        assert_ne!(opened_path, places_path, "source DB must never be opened directly");
        assert!(!opened_path.exists(), "temp sqlite copy must be removed after return");
        assert!(!append_suffix(&opened_path, "-wal").exists(), "temp -wal must be removed");
        assert!(!append_suffix(&opened_path, "-shm").exists(), "temp -shm must be removed");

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
            ImportedBookmark {
                url: "https://mozilla.org/".into(),
                title: "Mozilla Home".into(),
                added_at: 1_704_067_200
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
    fn import_from_profile_deduplicates_and_extracts_quick_links() {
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

        let store = Store::open_in_memory().unwrap();
        store.add_bookmark("https://existing.example/", "Existing", 100).unwrap();

        let browser = DetectedBrowser {
            id: "chrome:default".into(),
            name: "Google Chrome".into(),
            profile_name: "Default".into(),
            family: BrowserFamily::Chromium,
            profile_path: profile,
            has_bookmarks: true,
            has_history: true,
        };
        let existing_ql = vec![QuickLink { title: "GitHub".into(), url: "https://github.com/".into() }];
        let opts = ImportOptions { bookmarks: true, history: true, quick_links: true };

        let (res, added_ql) = import_from_profile(&browser, &opts, &store, &existing_ql);
        assert!(res.errors.is_empty(), "unexpected errors: {:?}", res.errors);
        assert_eq!(res.bookmarks_imported, 1);
        assert_eq!(res.bookmarks_skipped, 1);
        assert_eq!(res.history_imported, 2);
        assert_eq!(res.quick_links_added, 3);
        assert!(added_ql.iter().all(|q| !q.url.contains("github.com")), "existing quick link must not be duplicated");
        assert_eq!(added_ql[0].url, "https://rust-lang.org/");
    }

    #[test]
    fn netscape_html_round_trip_escaping_and_deduplication() {
        let original = vec![
            Bookmark {
                url: "https://example.com/search?a=1&b=2".into(),
                title: "A & <B> \"Quoted\" 'Single'".into(),
                added_at: 1_704_067_200,
                favicon: None,
            },
            Bookmark {
                url: "https://rust-lang.org/".into(),
                title: "Rust".into(),
                added_at: 1_700_000_000,
                favicon: None,
            },
        ];

        let html = export_netscape_html(&original);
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
        let imported = import_netscape_html(&messy);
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
    }
}
