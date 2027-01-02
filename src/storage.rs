//! Local storage: history, bookmarks, per-site zoom, favicons and downloads in
//! one SQLite database (WAL mode), plus atomic config/session writes.
//!
//! [`Store`] is the synchronous, fully tested data layer. The browser never
//! calls it from the UI thread: [`spawn`] moves it to a dedicated worker
//! thread and returns a [`StorageHandle`]. Jobs are sent over a channel and
//! answers come back as [`StorageEvent`]s through a callback (the event loop
//! proxy), so the `tao`/`wry` thread never waits for the disk.
//!
//! Schema (`PRAGMA user_version` = [`SCHEMA_VERSION`]):
//!
//! ```text
//! history          (id, url UNIQUE, title, visit_count, last_visit, import_batch_id) idx last_visit, import_batch_id
//! bookmark_folders (id, name, parent_id, position, is_toolbar, import_batch_id)      idx parent_id, import_batch_id
//! bookmarks        (id, url UNIQUE, title, added_at, position, folder_id, import_batch_id) idx folder_id, import_batch_id
//! import_batches   (id PRIMARY KEY, source_name, created_at, *_count)
//! zoom             (host PRIMARY KEY, level)
//! site_answers     (origin, name, allow, url, decided_at) PRIMARY KEY (origin, name)
//! favicons         (origin PRIMARY KEY, key UNIQUE, mime, data BLOB, fetched_at)
//! downloads        (id, url, path, file_name, state, received, total, started_at, finished_at)
//! stats_daily      (day PRIMARY KEY, ads_blocked, trackers_blocked, ..., tod_0..tod_3)
//! stats_domains    (day, kind, domain, count) PRIMARY KEY (day, kind, domain)
//! stats_counters   (key PRIMARY KEY, value)
//! ```

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::{Connection, ErrorCode, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::autocomplete::{Candidates, Typed};
use crate::favicons::{self, FaviconCache, SharedFavicons};
use crate::navigation::{lower_host, without_credentials};
use crate::prompts::Known;

pub const SCHEMA_VERSION: i32 = 6;

/// A time from another program or a file (Unix seconds). Nothing was visited before 1970 or in the
/// future, and the pages can't show a year far from now.
fn sane_time(at: i64, now: i64) -> i64 {
    at.clamp(0, now)
}

/// The address of a page as the history keeps it.
fn history_address(url: &str) -> String {
    lower_host(&without_credentials(url)).into_owned()
}
/// History rows kept (oldest visits are dropped first).
pub const MAX_HISTORY: usize = 50_000;
/// Download records kept on the Downloads page.
pub const MAX_DOWNLOADS: usize = 500;

pub fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub visit_count: i64,
    /// Seconds since the Unix epoch.
    pub last_visit: i64,
    pub favicon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    pub added_at: i64,
    pub favicon: Option<String>,
    #[serde(default)]
    pub folder_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookmarkFolder {
    pub id: i64,
    pub name: String,
    pub parent_id: Option<i64>,
    pub position: i64,
    pub is_toolbar: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportBatchSummary {
    pub id: String,
    pub source_name: String,
    pub created_at: i64,
    pub bookmarks_count: usize,
    pub folders_count: usize,
    pub history_count: usize,
    pub quick_links_count: usize,
    pub search_engines_count: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DuplicatePolicy {
    #[default]
    Skip,
    Merge,
}

/// Folder descriptor used by [`Store::import_bookmarks_with_folders`].
/// `parent_index` references an earlier (or arbitrary) entry in the same slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportFolder {
    pub parent_index: Option<usize>,
    pub name: String,
    pub is_toolbar: bool,
}

/// Bookmark descriptor used by [`Store::import_bookmarks_with_folders`].
/// `folder_index` references an entry in the `folders` slice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportBookmark {
    pub url: String,
    pub title: String,
    pub added_at: i64,
    pub folder_index: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoImportResult {
    pub batch_id: String,
    pub bookmarks_deleted: usize,
    pub folders_deleted: usize,
    pub history_deleted: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub url: String,
    pub title: String,
    pub bookmarked: bool,
    pub favicon: Option<String>,
}

/// What the address bar completes in place, see [`crate::autocomplete`].
#[derive(Debug, Clone, PartialEq)]
pub struct InlineSuggestion {
    /// What was typed and the rest.
    pub text: String,
    pub page: Suggestion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadState {
    InProgress,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl DownloadState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "inProgress",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "inProgress" => Self::InProgress,
            "paused" => Self::Paused,
            "completed" => Self::Completed,
            "cancelled" => Self::Cancelled,
            _ => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadRecord {
    pub id: i64,
    pub url: String,
    pub path: String,
    pub file_name: String,
    pub state: DownloadState,
    pub received: i64,
    pub total: Option<i64>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}

/// What the person decided about a site for good ([`crate::prompts`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SiteAnswer {
    pub origin: String,
    /// See [`crate::prompts::Ask::names`].
    pub name: String,
    pub allow: bool,
}

/// What to clear from "Clear browsing data".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClearSelection {
    pub history: bool,
    pub downloads: bool,
    pub zoom: bool,
    pub favicons: bool,
    pub bookmarks: bool,
    /// What the person answered to sites ([`SiteAnswer`]).
    pub permissions: bool,
    /// When set, only entries at or after this Unix timestamp are deleted.
    pub since: Option<i64>,
}

/// A file next to the database: its name with something more at the end.
fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(ending);
    PathBuf::from(name)
}

/// Where a damaged database goes ([`Store::open_or_start_again`]).
fn set_aside(path: &Path) -> PathBuf {
    beside(path, ".corrupt")
}

/// SQL for "one of `columns` holds the text", and the value of its parameter `?1`. SQLite compares
/// letters without case only from A to Z: any other text goes through [`holds`].
fn search(text: &str, columns: [&str; 2]) -> (String, String) {
    let found = |test: &str| columns.map(|column| test.replace("{}", column)).join(" OR ");
    if text.is_ascii() {
        (found("{} LIKE ?1 ESCAPE '\\'"), like_pattern(text))
    } else {
        (found("holds({}, ?1)"), text.to_lowercase())
    }
}

/// Whether a text of the database holds one in small letters.
fn holds(ctx: &mut Context<'_>) -> rusqlite::Result<bool> {
    let (text, wanted) = (ctx.get_raw(0).as_str()?, ctx.get_raw(1).as_str()?);
    Ok(text.to_lowercase().contains(wanted))
}

/// Escape `%`, `_` and `\` for a `LIKE ... ESCAPE '\'` pattern.
fn like_pattern(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('%');
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('%');
    out
}

/// Only real web pages go into history.
pub fn is_recordable(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// The synchronous data layer (one connection, used by one thread).
pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = path.parent() {
            let _ = crate::owner_only::create_dir(dir);
        }
        let _ = crate::owner_only::prepare_file(path);
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// [`Self::open`], and when the file is no database any more, a new one. The damaged file stays
    /// beside it: without this, history and bookmarks would be empty and refuse new ones for good.
    fn open_or_start_again(path: &Path) -> rusqlite::Result<Self> {
        let error = match Self::open(path) {
            Err(e) if matches!(e.sqlite_error_code(), Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)) => e,
            other => return other,
        };
        let aside = set_aside(path);
        tracing::error!("{} is damaged ({error}); it is now {}", path.display(), aside.display());
        if let Err(e) = std::fs::rename(path, &aside) {
            tracing::error!("could not move it: {e}");
            return Err(error);
        }
        // They belong to the file that is gone.
        for ending in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(beside(path, ending));
        }
        Self::open(path)
    }

    pub fn open_in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        // WAL: readers never block the writer; NORMAL sync is safe with WAL.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        // Keep SQLite memory lean: file-backed temp tables, ~256 KB cache, no mmap.
        conn.pragma_update(None, "temp_store", "FILE")?;
        conn.pragma_update(None, "cache_size", -256)?;
        conn.pragma_update(None, "mmap_size", 0)?;
        // What is deleted is overwritten: it could be read in the file otherwise.
        conn.pragma_update(None, "secure_delete", "ON")?;
        conn.create_scalar_function(
            "holds",
            2,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            holds,
        )?;
        let store = Self { conn };
        store.migrate()?;
        store.sync_local_offset();
        Ok(store)
    }

    /// Older versions kept passwords that were part of an address, and what an import said about
    /// times and hosts, as it came. (The history has at most some ten thousand pages.)
    fn repair_pages(&self, now: i64) -> rusqlite::Result<()> {
        for (table, column) in [("history", "last_visit"), ("bookmarks", "added_at"), ("downloads", "started_at")] {
            self.conn.execute(
                &format!("UPDATE {table} SET {column} = MIN(MAX({column}, 0), ?1) WHERE {column} NOT BETWEEN 0 AND ?1"),
                params![now],
            )?;
            let mut stmt = self.conn.prepare(&format!("SELECT id, url FROM {table}"))?;
            let mut rows = stmt.query([])?;
            let mut changed = Vec::new();
            while let Some(row) = rows.next()? {
                let url = row.get_ref(1)?.as_str().unwrap_or_default();
                // A bookmark with a login in it is there because someone wanted it.
                let clean = if table == "bookmarks" { lower_host(url).into_owned() } else { history_address(url) };
                if clean != url {
                    changed.push((row.get::<_, i64>(0)?, clean));
                }
            }
            for (id, url) in changed {
                // The same page can be there already, under its right address.
                let sql = format!("UPDATE OR IGNORE {table} SET url = ?2 WHERE id = ?1");
                if self.conn.execute(&sql, params![id, url])? == 0 {
                    self.conn.execute(&format!("DELETE FROM {table} WHERE id = ?1"), params![id])?;
                }
            }
        }
        Ok(())
    }

    /// SQLite knows the device's time zone; statistics are kept in local days.
    fn sync_local_offset(&self) {
        let offset = self.conn.query_row(
            "SELECT CAST(strftime('%s','now','localtime') AS INTEGER) - CAST(strftime('%s','now') AS INTEGER)",
            [],
            |r| r.get::<_, i64>(0),
        );
        if let Ok(secs) = offset {
            crate::stats::set_local_offset(secs);
        }
    }

    fn has_column(&self, table: &str, column: &str) -> rusqlite::Result<bool> {
        let mut stmt = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let name: String = row.get(1)?;
            if name.eq_ignore_ascii_case(column) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn migrate(&self) -> rusqlite::Result<()> {
        let version: i32 = self.conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version < 1 {
            self.conn.execute_batch(
                "BEGIN;
                 CREATE TABLE IF NOT EXISTS history (
                     id INTEGER PRIMARY KEY,
                     url TEXT NOT NULL UNIQUE,
                     title TEXT NOT NULL DEFAULT '',
                     visit_count INTEGER NOT NULL DEFAULT 1,
                     last_visit INTEGER NOT NULL);
                 CREATE INDEX IF NOT EXISTS history_last_visit ON history(last_visit DESC);
                 CREATE TABLE IF NOT EXISTS bookmarks (
                     id INTEGER PRIMARY KEY,
                     url TEXT NOT NULL UNIQUE,
                     title TEXT NOT NULL DEFAULT '',
                     added_at INTEGER NOT NULL,
                     position INTEGER NOT NULL DEFAULT 0);
                 CREATE TABLE IF NOT EXISTS zoom (
                     host TEXT PRIMARY KEY,
                     level REAL NOT NULL);
                 CREATE TABLE IF NOT EXISTS favicons (
                     origin TEXT PRIMARY KEY,
                     key TEXT NOT NULL UNIQUE,
                     mime TEXT NOT NULL,
                     data BLOB NOT NULL,
                     fetched_at INTEGER NOT NULL);
                 CREATE TABLE IF NOT EXISTS downloads (
                     id INTEGER PRIMARY KEY,
                     url TEXT NOT NULL,
                     path TEXT NOT NULL,
                     file_name TEXT NOT NULL,
                     state TEXT NOT NULL,
                     received INTEGER NOT NULL DEFAULT 0,
                     total INTEGER,
                     started_at INTEGER NOT NULL,
                     finished_at INTEGER);
                 PRAGMA user_version = 1;
                 COMMIT;",
            )?;
        }
        if version < 2 {
            self.conn.execute_batch(
                "BEGIN;
                 CREATE INDEX IF NOT EXISTS downloads_state ON downloads(state);
                 CREATE INDEX IF NOT EXISTS favicons_fetched_at ON favicons(fetched_at);
                 PRAGMA user_version = 2;
                 COMMIT;",
            )?;
        }
        if version < 3 {
            let has_bm_folder = self.has_column("bookmarks", "folder_id")?;
            let has_bm_batch = self.has_column("bookmarks", "import_batch_id")?;
            let has_hist_batch = self.has_column("history", "import_batch_id")?;
            self.conn.execute_batch("BEGIN")?;
            let res = (|| -> rusqlite::Result<()> {
                self.conn.execute_batch(
                    "CREATE TABLE IF NOT EXISTS bookmark_folders (
                         id INTEGER PRIMARY KEY AUTOINCREMENT,
                         name TEXT NOT NULL,
                         parent_id INTEGER REFERENCES bookmark_folders(id) ON DELETE CASCADE,
                         position INTEGER NOT NULL DEFAULT 0,
                         is_toolbar INTEGER NOT NULL DEFAULT 0,
                         import_batch_id TEXT
                     );
                     CREATE TABLE IF NOT EXISTS import_batches (
                         id TEXT PRIMARY KEY,
                         source_name TEXT NOT NULL,
                         created_at INTEGER NOT NULL,
                         bookmarks_count INTEGER NOT NULL DEFAULT 0,
                         folders_count INTEGER NOT NULL DEFAULT 0,
                         history_count INTEGER NOT NULL DEFAULT 0,
                         quick_links_count INTEGER NOT NULL DEFAULT 0,
                         search_engines_count INTEGER NOT NULL DEFAULT 0
                     );",
                )?;
                if !has_bm_folder {
                    self.conn.execute_batch(
                        "ALTER TABLE bookmarks ADD COLUMN folder_id INTEGER REFERENCES bookmark_folders(id) ON DELETE SET NULL;",
                    )?;
                }
                if !has_bm_batch {
                    self.conn.execute_batch("ALTER TABLE bookmarks ADD COLUMN import_batch_id TEXT;")?;
                }
                if !has_hist_batch {
                    self.conn.execute_batch("ALTER TABLE history ADD COLUMN import_batch_id TEXT;")?;
                }
                self.conn.execute_batch(
                    "CREATE INDEX IF NOT EXISTS bookmarks_folder_id ON bookmarks(folder_id);
                     CREATE INDEX IF NOT EXISTS bookmarks_import_batch_id ON bookmarks(import_batch_id);
                     CREATE INDEX IF NOT EXISTS history_import_batch_id ON history(import_batch_id);
                     CREATE INDEX IF NOT EXISTS bookmark_folders_parent_id ON bookmark_folders(parent_id);
                     CREATE INDEX IF NOT EXISTS bookmark_folders_import_batch_id ON bookmark_folders(import_batch_id);
                     PRAGMA user_version = 3;",
                )?;
                Ok(())
            })();
            match res {
                Ok(()) => self.conn.execute_batch("COMMIT")?,
                Err(e) => {
                    let _ = self.conn.execute_batch("ROLLBACK");
                    return Err(e);
                }
            }
        }
        if version < 4 {
            self.conn.execute_batch(
                "BEGIN;
                 CREATE TABLE IF NOT EXISTS stats_daily (
                     day TEXT PRIMARY KEY,
                     ads_blocked INTEGER NOT NULL DEFAULT 0,
                     trackers_blocked INTEGER NOT NULL DEFAULT 0,
                     cosmetic_hidden INTEGER NOT NULL DEFAULT 0,
                     params_stripped INTEGER NOT NULL DEFAULT 0,
                     https_upgrades INTEGER NOT NULL DEFAULT 0,
                     page_visits INTEGER NOT NULL DEFAULT 0,
                     searches INTEGER NOT NULL DEFAULT 0,
                     tabs_opened INTEGER NOT NULL DEFAULT 0,
                     tabs_slept INTEGER NOT NULL DEFAULT 0,
                     memory_saved_kb INTEGER NOT NULL DEFAULT 0,
                     peak_tabs INTEGER NOT NULL DEFAULT 0,
                     energy_saver_secs INTEGER NOT NULL DEFAULT 0,
                     preload_hits INTEGER NOT NULL DEFAULT 0,
                     downloads_completed INTEGER NOT NULL DEFAULT 0,
                     downloads_bytes INTEGER NOT NULL DEFAULT 0,
                     downloads_accelerated INTEGER NOT NULL DEFAULT 0,
                     download_speed_sum_bps INTEGER NOT NULL DEFAULT 0,
                     download_speed_samples INTEGER NOT NULL DEFAULT 0,
                     download_peak_speed_bps INTEGER NOT NULL DEFAULT 0,
                     tod_0 INTEGER NOT NULL DEFAULT 0,
                     tod_1 INTEGER NOT NULL DEFAULT 0,
                     tod_2 INTEGER NOT NULL DEFAULT 0,
                     tod_3 INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE TABLE IF NOT EXISTS stats_domains (
                     day TEXT NOT NULL,
                     kind TEXT NOT NULL,
                     domain TEXT NOT NULL,
                     count INTEGER NOT NULL DEFAULT 0,
                     PRIMARY KEY (day, kind, domain)
                 );
                 CREATE INDEX IF NOT EXISTS stats_domains_kind_day ON stats_domains(kind, day);
                 CREATE TABLE IF NOT EXISTS stats_counters (
                     key TEXT PRIMARY KEY,
                     value INTEGER NOT NULL DEFAULT 0
                 );
                 PRAGMA user_version = 4;
                 COMMIT;",
            )?;
        }
        if version < 5 {
            self.conn.execute_batch("BEGIN")?;
            let done = self.repair_pages(unix_now()).and_then(|()| {
                self.conn.execute_batch("PRAGMA user_version = 5; COMMIT;")
            });
            if let Err(e) = done {
                let _ = self.conn.execute_batch("ROLLBACK");
                return Err(e);
            }
        }
        if version < 6 {
            self.conn.execute_batch(
                "BEGIN;
                 CREATE TABLE IF NOT EXISTS site_answers (
                     origin TEXT NOT NULL,
                     name TEXT NOT NULL,
                     allow INTEGER NOT NULL,
                     url TEXT NOT NULL DEFAULT '',
                     decided_at INTEGER NOT NULL,
                     PRIMARY KEY (origin, name)
                 ) WITHOUT ROWID;
                 PRAGMA user_version = 6;
                 COMMIT;",
            )?;
        }
        Ok(())
    }

    /// Release unused SQLite heap buffers back to the allocator.
    pub fn shrink_memory(&self) {
        let _ = self.conn.execute_batch("PRAGMA shrink_memory;");
    }

    // ---------------------------------------------------------------- history

    /// A page that came with an import belongs to the person once it is visited here: undoing the
    /// import leaves it.
    pub fn record_visit(&self, url: &str, title: &str, at: i64) -> rusqlite::Result<()> {
        if !is_recordable(url) {
            return Ok(());
        }
        let url = &*without_credentials(url);
        self.conn.execute(
            "INSERT INTO history (url, title, visit_count, last_visit) VALUES (?1, ?2, 1, ?3)
             ON CONFLICT(url) DO UPDATE SET
                 visit_count = visit_count + 1,
                 last_visit = excluded.last_visit,
                 import_batch_id = NULL,
                 title = CASE WHEN excluded.title <> '' THEN excluded.title ELSE title END",
            params![url, title, at],
        )?;
        self.prune_history()
    }

    /// Titles usually arrive after the visit was recorded. A bookmark that was added before it has its address
    /// as its name; one without a name stays so. True when a bookmark got one.
    pub fn set_title(&self, url: &str, title: &str) -> rusqlite::Result<bool> {
        if title.is_empty() || !is_recordable(url) {
            return Ok(false);
        }
        self.conn.execute("UPDATE history SET title = ?2 WHERE url = ?1", params![url, title])?;
        let named = "UPDATE bookmarks SET title = ?2 WHERE url = ?1 AND title = url AND title <> ?2";
        Ok(self.conn.execute(named, params![url, title])? > 0)
    }

    fn prune_history(&self) -> rusqlite::Result<()> {
        let count: i64 = self.conn.query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))?;
        let excess = count - MAX_HISTORY as i64;
        if excess > 0 {
            self.conn.execute(
                "DELETE FROM history WHERE id IN (SELECT id FROM history ORDER BY last_visit ASC LIMIT ?1)",
                params![excess],
            )?;
        }
        Ok(())
    }

    /// Most recent first, optionally filtered by text in the title or URL.
    pub fn history(&self, query: &str, limit: usize, offset: usize) -> rusqlite::Result<Vec<HistoryEntry>> {
        let (found, text) = search(query.trim(), ["url", "title"]);
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT url, title, visit_count, last_visit FROM history
             WHERE {found} ORDER BY last_visit DESC LIMIT ?2 OFFSET ?3"
        ))?;
        let rows = stmt.query_map(params![text, limit as i64, offset as i64], |r| {
            Ok(HistoryEntry {
                url: r.get(0)?,
                title: r.get(1)?,
                visit_count: r.get(2)?,
                last_visit: r.get(3)?,
                favicon: None,
            })
        })?;
        let mut out = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let icons = self.all_favicon_keys()?;
        for e in &mut out {
            e.favicon = favicons::origin_of(&e.url).and_then(|o| icons.get(&o).cloned());
        }
        Ok(out)
    }

    pub fn delete_history_url(&self, url: &str) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM history WHERE url = ?1", params![url])?;
        Ok(())
    }

    pub fn history_count(&self) -> rusqlite::Result<i64> {
        self.conn.query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))
    }

    /// Address bar suggestions from history and bookmarks. Pages whose host
    /// starts with the typed text come first, then bookmarks, then the most
    /// visited and most recent.
    pub fn suggest(&self, query: &str, limit: usize) -> rusqlite::Result<Vec<Suggestion>> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let host_prefix = |p: &str| {
            let mut s = String::from(p);
            for c in q.chars() {
                if matches!(c, '%' | '_' | '\\') {
                    s.push('\\');
                }
                s.push(c);
            }
            s.push('%');
            s
        };
        let (visited, text) = search(&q, ["h.url", "h.title"]);
        let (bookmarked, _) = search(&q, ["b.url", "b.title"]);
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT url, title, bm FROM (
                 SELECT h.url AS url, h.title AS title, (b.url IS NOT NULL) AS bm,
                        h.visit_count AS visits, h.last_visit AS recent
                   FROM history h LEFT JOIN bookmarks b ON b.url = h.url
                  WHERE {visited}
                 UNION ALL
                 SELECT b.url, b.title, 1, 0, b.added_at
                   FROM bookmarks b
                  WHERE ({bookmarked})
                    AND NOT EXISTS (SELECT 1 FROM history h WHERE h.url = b.url))
             ORDER BY (url LIKE ?2 ESCAPE '\\' OR url LIKE ?3 ESCAPE '\\'
                       OR url LIKE ?4 ESCAPE '\\' OR url LIKE ?5 ESCAPE '\\') DESC,
                      bm DESC, visits DESC, recent DESC
             LIMIT ?6"
        ))?;
        let rows = stmt.query_map(
            params![
                text,
                host_prefix("https://"),
                host_prefix("https://www."),
                host_prefix("http://"),
                host_prefix("http://www."),
                limit as i64
            ],
            |r| Ok(Suggestion { url: r.get(0)?, title: r.get(1)?, bookmarked: r.get(2)?, favicon: None }),
        )?;
        let mut out = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        for s in &mut out {
            s.favicon = self.favicon_key_for(&s.url)?;
        }
        Ok(out)
    }

    /// The favicon of a page. Not for long lists: it asks the database each time.
    fn favicon_key_for(&self, url: &str) -> rusqlite::Result<Option<String>> {
        favicons::origin_of(url).map_or(Ok(None), |origin| self.favicon_key(&origin))
    }

    /// The best address in history and bookmarks that starts with what is being typed.
    pub fn complete(&self, text: &str, now: i64) -> rusqlite::Result<Option<InlineSuggestion>> {
        let Some(typed) = Typed::parse(text) else { return Ok(None) };
        let ranges = typed.ranges();
        let mut found = Candidates::new(typed, now);
        let mut history = self
            .conn
            .prepare_cached("SELECT url, title, visit_count, last_visit FROM history WHERE url >= ?1 AND url < ?2")?;
        let mut bookmarks =
            self.conn.prepare_cached("SELECT url, title FROM bookmarks WHERE url >= ?1 AND url < ?2")?;
        for (from, to) in &ranges {
            let mut rows = history.query(params![from, to])?;
            while let Some(row) = rows.next()? {
                found.visited(row.get_ref(0)?.as_str()?, row.get_ref(1)?.as_str()?, row.get(2)?, row.get(3)?);
            }
            let mut rows = bookmarks.query(params![from, to])?;
            while let Some(row) = rows.next()? {
                found.bookmarked(row.get_ref(0)?.as_str()?, row.get_ref(1)?.as_str()?);
            }
        }
        let Some(best) = found.best() else { return Ok(None) };
        let favicon = self.favicon_key_for(&best.url)?;
        Ok(Some(InlineSuggestion {
            text: best.text,
            page: Suggestion { url: best.url, title: best.title, bookmarked: best.bookmarked, favicon },
        }))
    }

    // -------------------------------------------------------------- bookmarks

    pub fn add_bookmark(&self, url: &str, title: &str, at: i64) -> rusqlite::Result<bool> {
        self.add_bookmark_in_folder(url, title, at, None)
    }

    pub fn add_bookmark_in_folder(
        &self,
        url: &str,
        title: &str,
        at: i64,
        folder_id: Option<i64>,
    ) -> rusqlite::Result<bool> {
        let position: i64 =
            self.conn.query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM bookmarks", [], |r| r.get(0))?;
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO bookmarks (url, title, added_at, position, folder_id) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![lower_host(url), title, at, position, folder_id],
        )?;
        Ok(n > 0)
    }

    pub fn bookmark_id_by_url(&self, url: &str) -> Option<i64> {
        self.conn.query_row("SELECT id FROM bookmarks WHERE url = ?1", params![url], |r| r.get(0)).ok()
    }

    /// Rename the bookmark of `url` and move it to `address`. It keeps its folder and its place. Another
    /// bookmark that has the address already stays, and this one doesn't change.
    pub fn rename_bookmark(&self, url: &str, title: &str, address: &str) -> rusqlite::Result<bool> {
        let sql = "UPDATE bookmarks SET title = ?2, url = ?3 WHERE url = ?1";
        Ok(self.conn.execute(sql, params![url, title, address])? > 0)
    }

    /// Put a bookmark right before the one of `next_to`, or after it. Its folder stays the same.
    pub fn place_bookmark(&self, url: &str, next_to: &str, after: bool) -> rusqlite::Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let place = "SELECT position + ?2 FROM bookmarks WHERE url = ?1";
        let Some(place) = tx.query_row(place, params![next_to, after], |r| r.get::<_, i64>(0)).optional()? else {
            return Ok(false);
        };
        tx.execute("UPDATE bookmarks SET position = position + 1 WHERE position >= ?1", params![place])?;
        let moved = tx.execute("UPDATE bookmarks SET position = ?2 WHERE url = ?1", params![url, place])? > 0;
        tx.commit()?;
        Ok(moved)
    }

    pub fn remove_bookmark(&self, url: &str) -> rusqlite::Result<bool> {
        Ok(self.conn.execute("DELETE FROM bookmarks WHERE url = ?1", params![url])? > 0)
    }

    pub fn is_bookmarked(&self, url: &str) -> rusqlite::Result<bool> {
        self.conn.query_row("SELECT EXISTS(SELECT 1 FROM bookmarks WHERE url = ?1)", params![url], |r| r.get(0))
    }

    /// In the user's order (oldest first), optionally filtered.
    pub fn bookmarks(&self, query: &str) -> rusqlite::Result<Vec<Bookmark>> {
        let (found, text) = search(query.trim(), ["url", "title"]);
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT url, title, added_at, folder_id FROM bookmarks WHERE {found} ORDER BY position ASC"
        ))?;
        let rows = stmt.query_map(params![text], |r| {
            Ok(Bookmark { url: r.get(0)?, title: r.get(1)?, added_at: r.get(2)?, favicon: None, folder_id: r.get(3)? })
        })?;
        let mut out = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let icons = self.all_favicon_keys()?;
        for b in &mut out {
            b.favicon = favicons::origin_of(&b.url).and_then(|o| icons.get(&o).cloned());
        }
        Ok(out)
    }

    // ------------------------------------------------------- bookmark folders

    pub fn list_bookmark_folders(&self) -> Vec<BookmarkFolder> {
        let mut stmt = match self.conn.prepare_cached(
            // Up to 1.0-b8 a folder made on the page could say that it is the bar: only an imported one is.
            "SELECT id, name, parent_id, position, is_toolbar AND import_batch_id IS NOT NULL
             FROM bookmark_folders
             ORDER BY parent_id IS NOT NULL ASC, parent_id ASC, position ASC, id ASC",
        ) {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!("list_bookmark_folders failed: {e}");
                return Vec::new();
            }
        };
        let rows = match stmt.query_map([], |r| {
            Ok(BookmarkFolder {
                id: r.get(0)?,
                name: r.get(1)?,
                parent_id: r.get(2)?,
                position: r.get(3)?,
                is_toolbar: r.get::<_, i64>(4)? != 0,
            })
        }) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("list_bookmark_folders query failed: {e}");
                return Vec::new();
            }
        };
        rows.filter_map(|r| match r {
            Ok(f) => Some(f),
            Err(e) => {
                tracing::warn!("list_bookmark_folders row failed: {e}");
                None
            }
        })
        .collect()
    }

    /// Find the folder that is already there for `(name, parent_id)`, or create it. Our bar shows what is at the
    /// top of the list and in the bar of every browser that was imported, so all of that is one place: there
    /// a name is one folder, and a second bar, whatever its browser calls it, is the first one.
    /// Returns `(folder_id, created_now)`. Reusing an existing folder never
    /// overwrites its `import_batch_id`.
    pub fn ensure_bookmark_folder(
        &self,
        name: &str,
        parent_id: Option<i64>,
        is_toolbar: bool,
        batch_id: Option<&str>,
    ) -> Option<(i64, bool)> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        let find = |question: &str, values: &[&dyn rusqlite::ToSql]| {
            self.conn.query_row(question, values, |r| r.get::<_, i64>(0)).optional().ok().flatten()
        };
        let bar = (is_toolbar && parent_id.is_none())
            .then(|| find(&format!("SELECT MIN(id) FROM ({BARS}) HAVING COUNT(*) > 0"), &[]))
            .flatten();
        let existing = bar.or_else(|| {
            find(
                &format!(
                    "SELECT id FROM bookmark_folders
                     WHERE name = ?1 AND (parent_id IS ?2 OR (
                         (?2 IS NULL OR ?2 IN ({BARS})) AND (parent_id IS NULL OR parent_id IN ({BARS})) AND id NOT IN ({BARS})))
                     ORDER BY parent_id IS ?2 DESC, id ASC LIMIT 1"
                ),
                &[&trimmed, &parent_id],
            )
        });
        if let Some(id) = existing {
            return Some((id, false));
        }
        let position: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(position), 0) + 1 FROM bookmark_folders WHERE parent_id IS ?1",
                params![parent_id],
                |r| r.get(0),
            )
            .unwrap_or(1);
        let batch_opt = batch_id.filter(|s| !s.is_empty());
        match self.conn.execute(
            "INSERT INTO bookmark_folders (name, parent_id, position, is_toolbar, import_batch_id)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![trimmed, parent_id, position, i64::from(is_toolbar), batch_opt],
        ) {
            Ok(_) => Some((self.conn.last_insert_rowid(), true)),
            Err(e) => {
                tracing::warn!("ensure_bookmark_folder failed for '{trimmed}': {e}");
                None
            }
        }
    }

    pub fn create_bookmark_folder(&self, name: &str, parent_id: Option<i64>) -> Option<BookmarkFolder> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return None;
        }
        let position: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(position), 0) + 1 FROM bookmark_folders WHERE parent_id IS ?1",
                params![parent_id],
                |r| r.get(0),
            )
            .unwrap_or(1);
        match self.conn.execute(
            "INSERT INTO bookmark_folders (name, parent_id, position, is_toolbar, import_batch_id)
             VALUES (?1, ?2, ?3, 0, NULL)",
            params![trimmed, parent_id, position],
        ) {
            Ok(_) => Some(BookmarkFolder {
                id: self.conn.last_insert_rowid(),
                name: trimmed.to_string(),
                parent_id,
                position,
                is_toolbar: false,
            }),
            Err(e) => {
                tracing::warn!("create_bookmark_folder failed for '{trimmed}': {e}");
                None
            }
        }
    }

    pub fn rename_bookmark_folder(&self, id: i64, name: &str) -> bool {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return false;
        }
        self.conn
            .execute("UPDATE bookmark_folders SET name = ?2 WHERE id = ?1", params![id, trimmed])
            .is_ok_and(|n| n > 0)
    }

    pub fn delete_bookmark_folder(&self, id: i64) -> bool {
        self.conn.execute("DELETE FROM bookmark_folders WHERE id = ?1", params![id]).is_ok_and(|n| n > 0)
    }

    pub fn move_bookmark_to_folder(&self, id: i64, folder_id: Option<i64>) -> bool {
        self.conn
            .execute("UPDATE bookmarks SET folder_id = ?2 WHERE id = ?1", params![id, folder_id])
            .is_ok_and(|n| n > 0)
    }

    pub fn move_bookmark_url_to_folder(&self, url: &str, folder_id: Option<i64>) -> bool {
        self.conn
            .execute("UPDATE bookmarks SET folder_id = ?2 WHERE url = ?1", params![url, folder_id])
            .is_ok_and(|n| n > 0)
    }

    /// Clear all bookmarks and bookmark folders.
    pub fn clear_all_bookmarks(&self) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM bookmarks", [])?;
        self.conn.execute("DELETE FROM bookmark_folders", [])?;
        Ok(())
    }

    // ------------------------------------------------------------------- zoom

    /// Remember the zoom for `host`; 100% removes the entry.
    pub fn set_zoom(&self, host: &str, level: f64) -> rusqlite::Result<()> {
        if (level - 1.0).abs() < 1e-6 {
            self.conn.execute("DELETE FROM zoom WHERE host = ?1", params![host])?;
        } else {
            self.conn.execute(
                "INSERT INTO zoom (host, level) VALUES (?1, ?2) ON CONFLICT(host) DO UPDATE SET level = excluded.level",
                params![host, level],
            )?;
        }
        Ok(())
    }

    pub fn zoom_levels(&self) -> rusqlite::Result<Vec<(String, f64)>> {
        let mut stmt = self.conn.prepare_cached("SELECT host, level FROM zoom")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    // ----------------------------------------------------------- site answers

    /// Keep an answer about `origin`. One site opens the links of a kind: another one takes its place.
    pub fn set_site_answers(&self, origin: &str, names: &[String], allow: bool, url: &str, at: i64) -> rusqlite::Result<()> {
        for name in names {
            if allow && name.starts_with("handler:") {
                self.conn.execute("DELETE FROM site_answers WHERE name = ?1 AND allow", params![name])?;
            }
            self.conn.execute(
                "INSERT OR REPLACE INTO site_answers (origin, name, allow, url, decided_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![origin, name, allow, url, at],
            )?;
        }
        Ok(())
    }

    /// What is known about `origin`, and which site opens the links of the kind `scheme`.
    pub fn known_answers(&self, origin: &str, scheme: Option<&str>) -> rusqlite::Result<Known> {
        let mut stmt = self.conn.prepare("SELECT name, allow, url FROM site_answers WHERE origin = ?1")?;
        let answers = stmt.query_map([origin], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
        let handler = match scheme {
            Some(scheme) => self
                .conn
                .query_row(
                    "SELECT url FROM site_answers WHERE name = ?1 AND allow",
                    [format!("handler:{scheme}")],
                    |r| r.get(0),
                )
                .optional()?,
            None => None,
        };
        Ok(Known { answers, handler })
    }

    pub fn site_answers(&self) -> rusqlite::Result<Vec<SiteAnswer>> {
        let mut stmt = self.conn.prepare("SELECT origin, name, allow FROM site_answers ORDER BY origin, name LIMIT 2000")?;
        let rows = stmt.query_map([], |r| Ok(SiteAnswer { origin: r.get(0)?, name: r.get(1)?, allow: r.get(2)? }))?;
        rows.collect()
    }

    pub fn forget_site_answer(&self, origin: &str, name: &str) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM site_answers WHERE origin = ?1 AND name = ?2", params![origin, name])?;
        Ok(())
    }

    // --------------------------------------------------------------- favicons

    /// Store (or replace) the icon of `origin`. Returns its opaque key, which
    /// stays the same across updates so the UI's cached URLs keep working.
    pub fn put_favicon(&self, origin: &str, mime: &str, data: &[u8], at: i64) -> rusqlite::Result<String> {
        let key = match self.favicon_key(origin)? {
            Some(k) => k,
            None => favicons::new_key(),
        };
        self.conn.execute(
            "INSERT INTO favicons (origin, key, mime, data, fetched_at) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(origin) DO UPDATE SET mime = excluded.mime, data = excluded.data, fetched_at = excluded.fetched_at",
            params![origin, key, mime, data, at],
        )?;
        Ok(key)
    }

    pub fn favicon_key(&self, origin: &str) -> rusqlite::Result<Option<String>> {
        self.conn.query_row("SELECT key FROM favicons WHERE origin = ?1", params![origin], |r| r.get(0)).optional()
    }

    /// `(key, fetched_at)` of the icon for `origin`.
    pub fn favicon_info(&self, origin: &str) -> rusqlite::Result<Option<(String, i64)>> {
        self.conn
            .query_row("SELECT key, fetched_at FROM favicons WHERE origin = ?1", params![origin], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
    }

    fn all_favicon_keys(&self) -> rusqlite::Result<std::collections::HashMap<String, String>> {
        let mut stmt = self.conn.prepare_cached("SELECT origin, key FROM favicons")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut map = std::collections::HashMap::new();
        for pair in rows {
            let (origin, key) = pair?;
            map.insert(origin, key);
        }
        Ok(map)
    }

    /// What `work` writes stays only if all of it worked. One can be inside another.
    fn all_or_nothing<T>(&self, work: impl FnOnce() -> rusqlite::Result<T>) -> rusqlite::Result<T> {
        self.conn.execute_batch("SAVEPOINT work")?;
        let done = work().and_then(|value| self.conn.execute_batch("RELEASE work").map(|()| value));
        done.inspect_err(|_| {
            let _ = self.conn.execute_batch("ROLLBACK TO work; RELEASE work");
        })
    }

    /// Import a nested folder tree and bookmarks inside one transaction, tagging
    /// newly created folders and bookmarks with `batch_id`.
    /// Returns `(bookmarks_added, folders_added, duplicates_skipped)`.
    pub fn import_bookmarks_with_folders(
        &self,
        folders: &[ImportFolder],
        bookmarks: &[ImportBookmark],
        batch_id: &str,
        duplicate_policy: DuplicatePolicy,
    ) -> rusqlite::Result<(usize, usize, usize)> {
        if folders.is_empty() && bookmarks.is_empty() {
            return Ok((0, 0, 0));
        }
        let batch_opt = (!batch_id.is_empty()).then_some(batch_id);
        let mut bookmarks_added = 0usize;
        let mut folders_added = 0usize;
        let mut duplicates_skipped = 0usize;

        self.all_or_nothing(|| -> rusqlite::Result<()> {
            let mut resolved: Vec<Option<i64>> = vec![None; folders.len()];
            // 0 = unvisited, 1 = visiting (cycle guard), 2 = resolved
            let mut state: Vec<u8> = vec![0; folders.len()];

            fn resolve_folder(
                store: &Store,
                idx: usize,
                folders: &[ImportFolder],
                resolved: &mut [Option<i64>],
                state: &mut [u8],
                batch_opt: Option<&str>,
                folders_added: &mut usize,
            ) -> Option<i64> {
                if idx >= folders.len() {
                    return None;
                }
                match state[idx] {
                    2 => return resolved[idx],
                    1 => return None,
                    _ => {}
                }
                state[idx] = 1;
                let parent_id = folders[idx].parent_index.and_then(|pi| {
                    if pi == idx {
                        None
                    } else {
                        resolve_folder(store, pi, folders, resolved, state, batch_opt, folders_added)
                    }
                });
                let name = folders[idx].name.trim();
                let id = if name.is_empty() {
                    parent_id
                } else {
                    match store.ensure_bookmark_folder(name, parent_id, folders[idx].is_toolbar, batch_opt) {
                        Some((fid, created)) => {
                            if created {
                                *folders_added += 1;
                            }
                            Some(fid)
                        }
                        None => parent_id,
                    }
                };
                resolved[idx] = id;
                state[idx] = 2;
                id
            }

            for idx in 0..folders.len() {
                resolve_folder(self, idx, folders, &mut resolved, &mut state, batch_opt, &mut folders_added);
            }

            let mut position: i64 =
                self.conn.query_row("SELECT COALESCE(MAX(position), 0) FROM bookmarks", [], |r| r.get(0))?;
            let mut select_existing =
                self.conn.prepare_cached("SELECT id, title, folder_id FROM bookmarks WHERE url = ?1")?;
            let mut insert_stmt = self.conn.prepare_cached(
                "INSERT INTO bookmarks (url, title, added_at, position, folder_id, import_batch_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            let mut update_stmt =
                self.conn.prepare_cached("UPDATE bookmarks SET title = ?2, folder_id = ?3 WHERE id = ?1")?;

            for bm in bookmarks {
                let url = &*lower_host(bm.url.trim());
                if !is_recordable(url) {
                    duplicates_skipped += 1;
                    continue;
                }
                let incoming_title = bm.title.trim();
                let incoming_folder = bm.folder_index.and_then(|i| resolved.get(i).copied().flatten());
                let existing: Option<(i64, String, Option<i64>)> = select_existing
                    .query_row(params![url], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .optional()?;
                match existing {
                    None => {
                        position += 1;
                        insert_stmt.execute(params![
                            url,
                            incoming_title,
                            sane_time(bm.added_at, unix_now()),
                            position,
                            incoming_folder,
                            batch_opt
                        ])?;
                        bookmarks_added += 1;
                    }
                    Some((id, cur_title, cur_folder)) => match duplicate_policy {
                        DuplicatePolicy::Skip => {
                            duplicates_skipped += 1;
                        }
                        DuplicatePolicy::Merge => {
                            let next_title = if !incoming_title.is_empty() { incoming_title } else { cur_title.as_str() };
                            let next_folder = incoming_folder.or(cur_folder);
                            if next_title != cur_title || next_folder != cur_folder {
                                // Keep existing import_batch_id untouched so undoing this batch never deletes pre-existing rows.
                                update_stmt.execute(params![id, next_title, next_folder])?;
                            } else {
                                duplicates_skipped += 1;
                            }
                        }
                    },
                }
            }
            Ok(())
        })?;
        Ok((bookmarks_added, folders_added, duplicates_skipped))
    }

    /// Batch-import history entries tagged with an optional `batch_id`,
    /// merging visit counts and latest timestamps on duplicates while leaving
    /// existing rows' `import_batch_id` untouched.
    /// Returns `(added, skipped)`.
    pub fn import_history_with_batch(&self, entries: &[HistoryEntry], batch_id: Option<&str>) -> rusqlite::Result<(usize, usize)> {
        self.import_history_with_batch_policy(entries, batch_id, DuplicatePolicy::Merge)
    }

    /// Batch-import history entries tagged with an optional `batch_id` and
    /// configurable [`DuplicatePolicy`]. Returns `(added, skipped)`.
    pub fn import_history_with_batch_policy(
        &self,
        entries: &[HistoryEntry],
        batch_id: Option<&str>,
        duplicate_policy: DuplicatePolicy,
    ) -> rusqlite::Result<(usize, usize)> {
        if entries.is_empty() {
            return Ok((0, 0));
        }
        let batch_opt = batch_id.filter(|s| !s.is_empty());
        let mut added = 0usize;
        let mut skipped = 0usize;

        self.all_or_nothing(|| -> rusqlite::Result<()> {
            let mut exists_stmt = self.conn.prepare_cached("SELECT 1 FROM history WHERE url = ?1")?;
            let mut insert_stmt = self.conn.prepare_cached(
                "INSERT INTO history (url, title, visit_count, last_visit, import_batch_id)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            let mut merge_stmt = self.conn.prepare_cached(
                "UPDATE history
                    SET visit_count = MAX(visit_count, ?2),
                        last_visit = MAX(last_visit, ?3),
                        title = CASE WHEN title = '' AND ?4 <> '' THEN ?4 ELSE title END
                  WHERE url = ?1",
            )?;
            for entry in entries {
                let url = &history_address(entry.url.trim());
                if !is_recordable(url) {
                    skipped += 1;
                    continue;
                }
                let last_visit = sane_time(entry.last_visit, unix_now());
                let visits = entry.visit_count.max(1);
                let title = entry.title.trim();
                let exists: bool = exists_stmt.query_row(params![url], |_| Ok(true)).optional()?.unwrap_or(false);
                if !exists {
                    insert_stmt.execute(params![url, title, visits, last_visit, batch_opt])?;
                    added += 1;
                } else {
                    if duplicate_policy == DuplicatePolicy::Merge {
                        merge_stmt.execute(params![url, visits, last_visit, title])?;
                    }
                    skipped += 1;
                }
            }
            self.prune_history()?;
            Ok(())
        })?;
        Ok((added, skipped))
    }

    pub fn record_import_batch(&self, summary: &ImportBatchSummary) {
        if summary.id.trim().is_empty() {
            return;
        }
        if let Err(e) = self.conn.execute(
            "INSERT OR REPLACE INTO import_batches
                (id, source_name, created_at, bookmarks_count, folders_count, history_count, quick_links_count, search_engines_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                summary.id,
                summary.source_name,
                summary.created_at,
                summary.bookmarks_count as i64,
                summary.folders_count as i64,
                summary.history_count as i64,
                summary.quick_links_count as i64,
                summary.search_engines_count as i64,
            ],
        ) {
            tracing::warn!("record_import_batch failed for '{}': {e}", summary.id);
        }
    }

    pub fn latest_import_batch(&self) -> Option<ImportBatchSummary> {
        self.conn
            .query_row(
                "SELECT id, source_name, created_at, bookmarks_count, folders_count, history_count, quick_links_count, search_engines_count
                 FROM import_batches
                 ORDER BY created_at DESC, rowid DESC
                 LIMIT 1",
                [],
                |r| {
                    Ok(ImportBatchSummary {
                        id: r.get(0)?,
                        source_name: r.get(1)?,
                        created_at: r.get(2)?,
                        bookmarks_count: r.get::<_, i64>(3)?.max(0) as usize,
                        folders_count: r.get::<_, i64>(4)?.max(0) as usize,
                        history_count: r.get::<_, i64>(5)?.max(0) as usize,
                        quick_links_count: r.get::<_, i64>(6)?.max(0) as usize,
                        search_engines_count: r.get::<_, i64>(7)?.max(0) as usize,
                    })
                },
            )
            .optional()
            .ok()
            .flatten()
    }

    /// Remove every bookmark, folder, and history row created by `batch_id`,
    /// preserving any pre-existing user data (including user bookmarks moved into
    /// an imported folder or user subfolders created inside one).
    pub fn undo_import_batch(&self, batch_id: &str) -> UndoImportResult {
        let mut out = UndoImportResult { batch_id: batch_id.to_string(), ..Default::default() };
        if batch_id.trim().is_empty() {
            return out;
        }
        if let Err(e) = self.conn.execute_batch("BEGIN") {
            tracing::warn!("undo_import_batch BEGIN failed: {e}");
            return out;
        }
        let res = (|| -> rusqlite::Result<()> {
            out.bookmarks_deleted =
                self.conn.execute("DELETE FROM bookmarks WHERE import_batch_id = ?1", params![batch_id])?;
            // Detach any non-batch bookmarks and non-batch subfolders referencing folders in this batch
            // so ON DELETE CASCADE / SET NULL never removes pre-existing user items.
            self.conn.execute(
                "UPDATE bookmarks
                    SET folder_id = NULL
                  WHERE folder_id IN (SELECT id FROM bookmark_folders WHERE import_batch_id = ?1)
                    AND COALESCE(import_batch_id, '') <> ?1",
                params![batch_id],
            )?;
            self.conn.execute(
                "UPDATE bookmark_folders
                    SET parent_id = NULL
                  WHERE parent_id IN (SELECT id FROM bookmark_folders WHERE import_batch_id = ?1)
                    AND COALESCE(import_batch_id, '') <> ?1",
                params![batch_id],
            )?;
            // Count before deleting because SQLite's sqlite3_changes() does not count
            // child rows removed via ON DELETE CASCADE.
            out.folders_deleted = self
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM bookmark_folders WHERE import_batch_id = ?1",
                    params![batch_id],
                    |r| r.get::<_, i64>(0),
                )?
                .max(0) as usize;
            self.conn.execute("DELETE FROM bookmark_folders WHERE import_batch_id = ?1", params![batch_id])?;
            out.history_deleted =
                self.conn.execute("DELETE FROM history WHERE import_batch_id = ?1", params![batch_id])?;
            self.conn.execute("DELETE FROM import_batches WHERE id = ?1", params![batch_id])?;
            Ok(())
        })();
        match res {
            Ok(()) => {
                if let Err(e) = self.conn.execute_batch("COMMIT") {
                    tracing::warn!("undo_import_batch COMMIT failed: {e}");
                    let _ = self.conn.execute_batch("ROLLBACK");
                    return UndoImportResult { batch_id: batch_id.to_string(), ..Default::default() };
                }
                self.shrink_memory();
                out
            }
            Err(e) => {
                tracing::warn!("undo_import_batch failed for '{batch_id}': {e}");
                let _ = self.conn.execute_batch("ROLLBACK");
                UndoImportResult { batch_id: batch_id.to_string(), ..Default::default() }
            }
        }
    }

    pub fn favicon_by_key(&self, key: &str) -> rusqlite::Result<Option<(String, Vec<u8>)>> {
        self.conn
            .query_row("SELECT mime, data FROM favicons WHERE key = ?1", params![key], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
    }

    /// Drop icons older than `ttl` seconds, then the oldest ones until the
    /// table holds at most `max_bytes`.
    pub fn prune_favicons(&self, now: i64, ttl: i64, max_bytes: i64) -> rusqlite::Result<usize> {
        let mut removed = self.conn.execute("DELETE FROM favicons WHERE fetched_at < ?1", params![now - ttl])?;
        loop {
            let total: i64 =
                self.conn.query_row("SELECT COALESCE(SUM(LENGTH(data)), 0) FROM favicons", [], |r| r.get(0))?;
            if total <= max_bytes {
                break;
            }
            let n = self.conn.execute(
                "DELETE FROM favicons WHERE origin = (SELECT origin FROM favicons ORDER BY fetched_at ASC LIMIT 1)",
                [],
            )?;
            if n == 0 {
                break;
            }
            removed += n;
        }
        Ok(removed)
    }

    // -------------------------------------------------------------- downloads

    pub fn add_download(&self, url: &str, path: &str, file_name: &str, at: i64) -> rusqlite::Result<i64> {
        let url = &*without_credentials(url);
        self.conn.execute(
            "INSERT INTO downloads (url, path, file_name, state, started_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![url, path, file_name, DownloadState::InProgress.as_str(), at],
        )?;
        let id = self.conn.last_insert_rowid();
        self.conn.execute(
            "DELETE FROM downloads WHERE id NOT IN (SELECT id FROM downloads ORDER BY started_at DESC LIMIT ?1)",
            params![MAX_DOWNLOADS as i64],
        )?;
        Ok(id)
    }

    pub fn finish_download(
        &self,
        id: i64,
        state: DownloadState,
        path: Option<&str>,
        received: i64,
        at: i64,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE downloads SET state = ?2, path = COALESCE(?3, path), received = MAX(received, ?4), finished_at = ?5
             WHERE id = ?1",
            params![id, state.as_str(), path, received, at],
        )?;
        Ok(())
    }

    pub fn downloads(&self, limit: usize) -> rusqlite::Result<Vec<DownloadRecord>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, url, path, file_name, state, received, total, started_at, finished_at
             FROM downloads ORDER BY started_at DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok(DownloadRecord {
                id: r.get(0)?,
                url: r.get(1)?,
                path: r.get(2)?,
                file_name: r.get(3)?,
                state: DownloadState::parse(&r.get::<_, String>(4)?),
                received: r.get(5)?,
                total: r.get(6)?,
                started_at: r.get(7)?,
                finished_at: r.get(8)?,
            })
        })?;
        rows.collect()
    }

    pub fn remove_download(&self, id: i64) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM downloads WHERE id = ?1", params![id])?;
        Ok(())
    }

    /// Downloads that were running when the browser was killed can never
    /// finish: show them as interrupted, and take away what they left on disk.
    pub fn fail_unfinished_downloads(&self, at: i64) -> rusqlite::Result<()> {
        let mut unfinished = self.conn.prepare("SELECT path FROM downloads WHERE state = 'inProgress'")?;
        for path in unfinished.query_map([], |r| r.get::<_, String>(0))?.flatten() {
            let _ = std::fs::remove_file(crate::downloader::part_path_for(Path::new(&path)));
        }
        self.conn.execute(
            "UPDATE downloads SET state = 'failed', finished_at = ?1 WHERE state = 'inProgress'",
            params![at],
        )?;
        Ok(())
    }

    // ------------------------------------------------------------------ stats

    /// Persist a batched local statistics delta inside a single transaction.
    pub fn record_stats_delta(&mut self, delta: &crate::stats::StatsDelta) -> rusqlite::Result<()> {
        let day = delta.day_key.trim();
        if day.is_empty() {
            return Ok(());
        }
        // Follows daylight saving changes and trips across time zones.
        self.sync_local_offset();
        let to_i64 = |v: u64| v.min(i64::MAX as u64) as i64;
        let tod_activity = to_i64(delta.page_visits.saturating_add(delta.searches));
        let mut tod = [0i64; 4];
        tod[usize::from(delta.hour_bucket.min(3))] = tod_activity;

        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO stats_daily (
                 day, ads_blocked, trackers_blocked, cosmetic_hidden, params_stripped, https_upgrades,
                 page_visits, searches, tabs_opened, tabs_slept, memory_saved_kb, peak_tabs,
                 energy_saver_secs, downloads_completed, downloads_bytes,
                 downloads_accelerated, download_speed_sum_bps, download_speed_samples,
                 download_peak_speed_bps, tod_0, tod_1, tod_2, tod_3
             ) VALUES (
                 ?1, ?2, ?3, ?4, ?5, ?6,
                 ?7, ?8, ?9, ?10, ?11, ?12,
                 ?13, ?14, ?15,
                 ?16, ?17, ?18,
                 ?19, ?20, ?21, ?22, ?23
             )
             ON CONFLICT(day) DO UPDATE SET
                 ads_blocked = ads_blocked + excluded.ads_blocked,
                 trackers_blocked = trackers_blocked + excluded.trackers_blocked,
                 cosmetic_hidden = cosmetic_hidden + excluded.cosmetic_hidden,
                 params_stripped = params_stripped + excluded.params_stripped,
                 https_upgrades = https_upgrades + excluded.https_upgrades,
                 page_visits = page_visits + excluded.page_visits,
                 searches = searches + excluded.searches,
                 tabs_opened = tabs_opened + excluded.tabs_opened,
                 tabs_slept = tabs_slept + excluded.tabs_slept,
                 memory_saved_kb = memory_saved_kb + excluded.memory_saved_kb,
                 peak_tabs = MAX(peak_tabs, excluded.peak_tabs),
                 energy_saver_secs = energy_saver_secs + excluded.energy_saver_secs,
                 downloads_completed = downloads_completed + excluded.downloads_completed,
                 downloads_bytes = downloads_bytes + excluded.downloads_bytes,
                 downloads_accelerated = downloads_accelerated + excluded.downloads_accelerated,
                 download_speed_sum_bps = download_speed_sum_bps + excluded.download_speed_sum_bps,
                 download_speed_samples = download_speed_samples + excluded.download_speed_samples,
                 download_peak_speed_bps = MAX(download_peak_speed_bps, excluded.download_peak_speed_bps),
                 tod_0 = tod_0 + excluded.tod_0,
                 tod_1 = tod_1 + excluded.tod_1,
                 tod_2 = tod_2 + excluded.tod_2,
                 tod_3 = tod_3 + excluded.tod_3",
            params![
                day,
                to_i64(delta.ads_blocked),
                to_i64(delta.trackers_blocked),
                to_i64(delta.cosmetic_hidden),
                to_i64(delta.params_stripped),
                to_i64(delta.https_upgrades),
                to_i64(delta.page_visits),
                to_i64(delta.searches),
                to_i64(delta.tabs_opened),
                to_i64(delta.tabs_slept),
                to_i64(delta.memory_saved_kb),
                to_i64(delta.peak_tabs),
                to_i64(delta.energy_saver_secs),
                to_i64(delta.downloads_completed),
                to_i64(delta.downloads_bytes),
                to_i64(delta.downloads_accelerated),
                to_i64(delta.download_speed_sum_bps),
                to_i64(delta.download_speed_samples),
                to_i64(delta.download_peak_speed_bps),
                tod[0],
                tod[1],
                tod[2],
                tod[3],
            ],
        )?;

        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO stats_domains (day, kind, domain, count)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(day, kind, domain) DO UPDATE SET
                     count = count + excluded.count",
            )?;
            for (kind, entries) in [
                ("visited", delta.visited_domains.as_slice()),
                ("blocked", delta.blocked_domains.as_slice()),
                ("engine", delta.search_engines.as_slice()),
                ("dlcat", delta.download_categories.as_slice()),
            ] {
                for (name, count) in entries {
                    let trimmed = name.trim();
                    if trimmed.is_empty() || *count == 0 {
                        continue;
                    }
                    stmt.execute(params![day, kind, trimmed, to_i64(*count)])?;
                }
            }
        }

        tx.commit()?;
        Ok(())
    }

    fn stats_domains_for_kind(&self, kind: &str, cutoff: Option<&str>, limit: i64) -> rusqlite::Result<Vec<(String, u64)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT domain, SUM(count) AS total
               FROM stats_domains
              WHERE kind = ?1 AND (?2 IS NULL OR day >= ?2)
              GROUP BY domain
              ORDER BY total DESC, domain ASC
              LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![kind, cutoff, limit], |r| {
            let domain: String = r.get(0)?;
            let total: i64 = r.get(1)?;
            Ok((domain, total.max(0) as u64))
        })?;
        rows.collect()
    }

    /// Ads and trackers blocked, and the bytes that sleeping tabs gave back, since the first day.
    pub fn totals(&self) -> rusqlite::Result<(u64, u64)> {
        let sum = |row: &rusqlite::Row<'_>, column| row.get::<_, i64>(column).map(|v| v.max(0) as u64);
        self.conn.query_row(
            "SELECT COALESCE(SUM(ads_blocked + trackers_blocked), 0), COALESCE(SUM(memory_saved_kb), 0) FROM stats_daily",
            [],
            |row| Ok((sum(row, 0)?, sum(row, 1)?.saturating_mul(1024))),
        )
    }

    /// Aggregate locally stored browsing, privacy, and performance stats for `range`.
    pub fn query_stats(&self, range: crate::stats::StatsRange) -> rusqlite::Result<crate::stats::StatsSnapshot> {
        use crate::stats::{DailyPoint, DomainStat, NamedCount, StatsRange, StatsSnapshot};

        let now = crate::stats::local_now_secs();
        let cutoff: Option<String> = match range {
            StatsRange::Today => Some(crate::stats::day_key_offset(now, 0)),
            StatsRange::Days7 => Some(crate::stats::day_key_offset(now, -6)),
            StatsRange::Days30 => Some(crate::stats::day_key_offset(now, -29)),
            StatsRange::All => None,
        };
        let cutoff_ref = cutoff.as_deref();
        let to_u64 = |v: i64| v.max(0) as u64;

        let mut ads_blocked = 0u64;
        let mut trackers_blocked = 0u64;
        let mut cosmetic_hidden = 0u64;
        let mut params_stripped = 0u64;
        let mut https_upgrades = 0u64;
        let mut page_visits = 0u64;
        let mut searches = 0u64;
        let mut tabs_opened = 0u64;
        let mut tabs_slept = 0u64;
        let mut memory_saved_kb = 0u64;
        let mut peak_tabs = 0u64;
        let mut energy_saver_secs = 0u64;
        let mut downloads_completed = 0u64;
        let mut downloads_bytes = 0u64;
        let mut downloads_accelerated = 0u64;
        let mut download_speed_sum_bps = 0u64;
        let mut download_speed_samples = 0u64;
        let mut peak_download_speed_bps = 0u64;
        let mut time_of_day = [0u64; 4];
        let mut daily = Vec::new();

        {
            let mut stmt = self.conn.prepare_cached(
                "SELECT day, ads_blocked, trackers_blocked, cosmetic_hidden, params_stripped, https_upgrades,
                        page_visits, searches, tabs_opened, tabs_slept, memory_saved_kb, peak_tabs,
                        energy_saver_secs, downloads_completed, downloads_bytes,
                        downloads_accelerated, download_speed_sum_bps, download_speed_samples,
                        download_peak_speed_bps, tod_0, tod_1, tod_2, tod_3
                   FROM stats_daily
                  WHERE (?1 IS NULL OR day >= ?1)
                  ORDER BY day ASC",
            )?;
            let mut rows = stmt.query(params![cutoff_ref])?;
            while let Some(r) = rows.next()? {
                let day: String = r.get(0)?;
                let row_ads = to_u64(r.get(1)?);
                let row_trackers = to_u64(r.get(2)?);
                let row_cosmetic = to_u64(r.get(3)?);
                let row_params = to_u64(r.get(4)?);
                let row_https = to_u64(r.get(5)?);
                let row_visits = to_u64(r.get(6)?);
                let row_searches = to_u64(r.get(7)?);
                let row_tabs_opened = to_u64(r.get(8)?);
                let row_tabs_slept = to_u64(r.get(9)?);
                let row_mem_kb = to_u64(r.get(10)?);
                let row_peak_tabs = to_u64(r.get(11)?);
                let row_energy = to_u64(r.get(12)?);
                let row_dl_done = to_u64(r.get(13)?);
                let row_dl_bytes = to_u64(r.get(14)?);
                let row_dl_accel = to_u64(r.get(15)?);
                let row_dl_speed_sum = to_u64(r.get(16)?);
                let row_dl_speed_samples = to_u64(r.get(17)?);
                let row_dl_peak = to_u64(r.get(18)?);
                let row_tod0 = to_u64(r.get(19)?);
                let row_tod1 = to_u64(r.get(20)?);
                let row_tod2 = to_u64(r.get(21)?);
                let row_tod3 = to_u64(r.get(22)?);

                ads_blocked = ads_blocked.saturating_add(row_ads);
                trackers_blocked = trackers_blocked.saturating_add(row_trackers);
                cosmetic_hidden = cosmetic_hidden.saturating_add(row_cosmetic);
                params_stripped = params_stripped.saturating_add(row_params);
                https_upgrades = https_upgrades.saturating_add(row_https);
                page_visits = page_visits.saturating_add(row_visits);
                searches = searches.saturating_add(row_searches);
                tabs_opened = tabs_opened.saturating_add(row_tabs_opened);
                tabs_slept = tabs_slept.saturating_add(row_tabs_slept);
                memory_saved_kb = memory_saved_kb.saturating_add(row_mem_kb);
                peak_tabs = peak_tabs.max(row_peak_tabs);
                energy_saver_secs = energy_saver_secs.saturating_add(row_energy);
                downloads_completed = downloads_completed.saturating_add(row_dl_done);
                downloads_bytes = downloads_bytes.saturating_add(row_dl_bytes);
                downloads_accelerated = downloads_accelerated.saturating_add(row_dl_accel);
                download_speed_sum_bps = download_speed_sum_bps.saturating_add(row_dl_speed_sum);
                download_speed_samples = download_speed_samples.saturating_add(row_dl_speed_samples);
                peak_download_speed_bps = peak_download_speed_bps.max(row_dl_peak);
                time_of_day[0] = time_of_day[0].saturating_add(row_tod0);
                time_of_day[1] = time_of_day[1].saturating_add(row_tod1);
                time_of_day[2] = time_of_day[2].saturating_add(row_tod2);
                time_of_day[3] = time_of_day[3].saturating_add(row_tod3);

                daily.push(DailyPoint {
                    day,
                    visits: row_visits,
                    blocked: row_ads.saturating_add(row_trackers),
                    searches: row_searches,
                });
            }
        }

        let total_blocked = ads_blocked.saturating_add(trackers_blocked);
        let estimated_data_saved_bytes =
            crate::stats::estimate_data_saved_bytes(ads_blocked, trackers_blocked, cosmetic_hidden);
        let estimated_time_saved_ms = crate::stats::estimate_time_saved_ms(total_blocked);
        let memory_saved_bytes = memory_saved_kb.saturating_mul(1024);
        let avg_download_speed_bps = download_speed_sum_bps.checked_div(download_speed_samples).unwrap_or(0);
        let days_in_range = range.fixed_days().unwrap_or(daily.len() as u64);

        let top_blocked_domains = self
            .stats_domains_for_kind("blocked", cutoff_ref, 10)?
            .into_iter()
            .map(|(domain, count)| DomainStat { domain, count, favicon: None })
            .collect();

        let visited_rows = self.stats_domains_for_kind("visited", cutoff_ref, 10)?;
        let icons = if visited_rows.is_empty() { std::collections::HashMap::new() } else { self.all_favicon_keys()? };
        let top_visited_domains = visited_rows
            .into_iter()
            .map(|(domain, count)| {
                let favicon = icons
                    .get(&format!("https://{domain}"))
                    .or_else(|| icons.get(&format!("https://www.{domain}")))
                    .or_else(|| icons.get(&format!("http://{domain}")))
                    .or_else(|| icons.get(&format!("http://www.{domain}")))
                    .map(|key| crate::protocol::favicon_url(key));
                DomainStat { domain, count, favicon }
            })
            .collect();

        let search_engines = self
            .stats_domains_for_kind("engine", cutoff_ref, 20)?
            .into_iter()
            .map(|(name, count)| NamedCount { name, count })
            .collect();

        let download_categories = self
            .stats_domains_for_kind("dlcat", cutoff_ref, 20)?
            .into_iter()
            .map(|(name, count)| NamedCount { name, count })
            .collect();

        Ok(StatsSnapshot {
            range,
            days_in_range,
            ads_blocked,
            trackers_blocked,
            total_blocked,
            cosmetic_hidden,
            params_stripped,
            https_upgrades,
            estimated_data_saved_bytes,
            estimated_time_saved_ms,
            tabs_slept,
            memory_saved_bytes,
            peak_tabs,
            tabs_opened,
            energy_saver_secs,
            page_visits,
            searches,
            downloads_completed,
            downloads_bytes,
            downloads_accelerated,
            avg_download_speed_bps,
            peak_download_speed_bps,
            time_of_day,
            daily,
            top_blocked_domains,
            top_visited_domains,
            search_engines,
            download_categories,
            live_awake_tabs: 0,
            live_sleeping_tabs: 0,
        })
    }

    /// Delete all locally stored statistics rows inside a single transaction.
    pub fn reset_stats(&mut self) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM stats_daily", [])?;
        tx.execute("DELETE FROM stats_domains", [])?;
        tx.execute("DELETE FROM stats_counters", [])?;
        tx.commit()?;
        Ok(())
    }

    // ------------------------------------------------------------------ clear

    pub fn clear(&self, what: ClearSelection) -> rusqlite::Result<()> {
        if what.history {
            match what.since {
                Some(cutoff) => {
                    self.conn.execute("DELETE FROM history WHERE last_visit >= ?1", params![cutoff])?;
                }
                None => {
                    self.conn.execute("DELETE FROM history", [])?;
                    if let Some(path) = self.conn.path() {
                        let _ = std::fs::remove_file(set_aside(Path::new(path)));
                    }
                }
            }
            // The statistics say which sites were visited, by day.
            let first_day = what.since.map(|cutoff| {
                crate::stats::day_key_from_unix(crate::stats::local_now_secs() - (unix_now() - cutoff).max(0))
            });
            self.conn.execute(
                "DELETE FROM stats_domains WHERE kind = 'visited' AND (?1 IS NULL OR day >= ?1)",
                params![first_day],
            )?;
        }
        if what.downloads {
            match what.since {
                Some(cutoff) => {
                    self.conn.execute(
                        "DELETE FROM downloads WHERE state <> 'inProgress' AND started_at >= ?1",
                        params![cutoff],
                    )?;
                }
                None => {
                    self.conn.execute("DELETE FROM downloads WHERE state <> 'inProgress'", [])?;
                }
            }
        }
        if what.zoom {
            self.conn.execute("DELETE FROM zoom", [])?;
        }
        if what.permissions {
            self.conn.execute(
                "DELETE FROM site_answers WHERE ?1 IS NULL OR decided_at >= ?1",
                params![what.since],
            )?;
        }
        if what.favicons {
            match what.since {
                Some(cutoff) => {
                    self.conn.execute("DELETE FROM favicons WHERE fetched_at >= ?1", params![cutoff])?;
                }
                None => {
                    self.conn.execute("DELETE FROM favicons", [])?;
                }
            }
        }
        if what.bookmarks {
            self.clear_all_bookmarks()?;
        }
        if what.bookmarks && what.history && what.since.is_none() {
            self.conn.execute("DELETE FROM import_batches", [])?;
        }
        // Writes the file again without the free places, where versions before 1.0-b8 left what they
        // deleted, and gives the space back. The data is gone already if there is no room for it.
        if let Err(e) = self.conn.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE); PRAGMA shrink_memory;") {
            tracing::warn!("could not compact the database: {e}");
        }
        Ok(())
    }

    /// Compact the WAL and refresh query planner statistics on clean exit.
    pub fn shutdown_maintenance(&self) {
        if let Err(e) = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA optimize;") {
            tracing::debug!("SQLite shutdown maintenance failed: {e}");
        }
    }
}

// ---------------------------------------------------------------------------
// Worker thread
// ---------------------------------------------------------------------------

/// Opaque routing tag chosen by the caller; echoed in the answer.
pub type Tag = u64;

pub enum Query {
    History {
        text: String,
        limit: usize,
        offset: usize,
    },
    Bookmarks {
        text: String,
    },
    Suggest {
        text: String,
        limit: usize,
        /// Also look for an address to complete in place.
        inline: bool,
    },
    IsBookmarked {
        url: String,
    },
    Downloads {
        limit: usize,
    },
    ZoomLevels,
    /// What the person decided about a site, and who opens the links of a kind.
    KnownAnswers {
        origin: String,
        scheme: Option<String>,
    },
    SiteAnswers,
    /// Favicon keys for these origins (tabs restored from the session).
    FaviconKeys {
        origins: Vec<String>,
    },
    BookmarkFolders,
    LatestImportBatch,
    Stats {
        range: crate::stats::StatsRange,
    },
    /// What the New Tab page sums up.
    Totals,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    /// The database could not be read.
    Failed,
    History {
        text: String,
        offset: usize,
        entries: Vec<HistoryEntry>,
    },
    Bookmarks(Vec<Bookmark>),
    Suggest {
        text: String,
        items: Vec<Suggestion>,
        inline: Option<InlineSuggestion>,
    },
    Bookmarked {
        url: String,
        bookmarked: bool,
    },
    Downloads(Vec<DownloadRecord>),
    ZoomLevels(Vec<(String, f64)>),
    KnownAnswers(Known),
    SiteAnswers(Vec<SiteAnswer>),
    /// `origin -> key` for every origin that has a stored icon.
    FaviconKeys(Vec<(String, String)>),
    /// A favicon was stored (after a download) under this key.
    FaviconStored {
        origin: String,
        key: String,
    },
    /// A download record was created; `local` is the caller's own id.
    DownloadAdded {
        local: u64,
        id: i64,
    },
    /// Bookmarks changed (added, renamed or removed).
    BookmarksChanged,
    BookmarkFolders(Vec<BookmarkFolder>),
    LatestImportBatch(Option<ImportBatchSummary>),
    Imported {
        batch_id: String,
        bookmarks_added: usize,
        folders_added: usize,
        duplicates_skipped: usize,
        history_added: usize,
        history_skipped: usize,
    },
    ImportUndone(UndoImportResult),
    /// Whether what was chosen is gone.
    Cleared(bool),
    StatsLoaded(Box<crate::stats::StatsSnapshot>),
    Totals {
        blocked: u64,
        memory_saved_bytes: u64,
    },
    StatsReset,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StorageEvent {
    pub tag: Tag,
    pub answer: Answer,
}

type FaviconResponder = Box<dyn FnOnce(Option<(String, Vec<u8>)>) + Send>;
type FileResponder = Box<dyn FnOnce(Option<Vec<u8>>) + Send>;

pub enum Job {
    RecordVisit {
        url: String,
        title: String,
    },
    SetTitle {
        url: String,
        title: String,
    },
    DeleteHistory {
        url: String,
    },
    Query {
        tag: Tag,
        query: Query,
    },
    AddBookmark {
        url: String,
        title: String,
    },
    /// A new name, and a new address unless it is the same.
    RenameBookmark {
        url: String,
        title: String,
        address: String,
    },
    PlaceBookmark {
        url: String,
        next_to: String,
        after: bool,
    },
    RemoveBookmark {
        url: String,
    },
    SetZoom {
        host: String,
        level: f64,
    },
    SetSiteAnswers {
        origin: String,
        names: Vec<String>,
        allow: bool,
        url: String,
    },
    ForgetSiteAnswer {
        origin: String,
        name: String,
    },
    /// Favicons downloaded by the favicon fetcher.
    PutFavicon {
        origin: String,
        mime: String,
        data: Vec<u8>,
    },
    /// Read an icon for the internal protocol (cache miss).
    LoadFavicon {
        key: String,
        respond: FaviconResponder,
    },
    /// Read a file of the profile for the internal protocol.
    ReadFile {
        path: PathBuf,
        respond: FileResponder,
    },
    /// Delete a file, after everything that was sent before to be written in it.
    RemoveFile {
        path: PathBuf,
    },
    /// Is the stored icon of `origin` fresh? If not (or missing), the worker
    /// forwards the URL to the fetcher.
    CheckFavicon {
        origin: String,
        icon_url: String,
    },
    AddDownload {
        local: u64,
        url: String,
        path: String,
        file_name: String,
    },
    FinishDownload {
        id: i64,
        state: DownloadState,
        path: Option<String>,
        received: i64,
    },
    RemoveDownload {
        id: i64,
    },
    Clear {
        tag: Tag,
        what: ClearSelection,
    },
    CreateBookmarkFolder {
        tag: Tag,
        name: String,
        parent_id: Option<i64>,
    },
    RenameBookmarkFolder {
        id: i64,
        name: String,
    },
    DeleteBookmarkFolder {
        id: i64,
    },
    MoveBookmarkToFolder {
        id: i64,
        folder_id: Option<i64>,
    },
    MoveBookmarkUrlToFolder {
        url: String,
        folder_id: Option<i64>,
    },
    /// What was read from another browser or a file, with its folders. It can be undone as a whole.
    ImportBatch {
        tag: Tag,
        batch_id: String,
        source_name: String,
        folders: Vec<ImportFolder>,
        bookmarks: Vec<ImportBookmark>,
        history: Vec<HistoryEntry>,
        duplicate_policy: DuplicatePolicy,
        quick_links_count: usize,
        search_engines_count: usize,
        /// They go into a workspace, and make an import that can be undone too.
        tabs_count: usize,
    },
    UndoImportBatch {
        tag: Tag,
        batch_id: String,
    },
    /// Persist a batched local statistics delta.
    FlushStats(crate::stats::StatsDelta),
    /// Load aggregated local statistics for the requested time range.
    QueryStats {
        range: crate::stats::StatsRange,
    },
    /// Clear all locally stored statistics tables.
    ResetStats,
    /// Atomic file write (config.json / session.json).
    SaveFile {
        path: PathBuf,
        bytes: Vec<u8>,
    },
    Shutdown,
}

/// Cheap, cloneable sender to the storage thread.
#[derive(Clone)]
pub struct StorageHandle {
    tx: Sender<Job>,
}

impl StorageHandle {
    pub fn send(&self, job: Job) {
        if self.tx.send(job).is_err() {
            tracing::error!("storage thread is gone; a change was not saved");
        }
    }

    /// A handle connected to nothing (tests, or when the database is unusable).
    pub fn disconnected() -> Self {
        let (tx, _rx) = mpsc::channel();
        Self { tx }
    }
}

pub struct StorageThread {
    pub handle: StorageHandle,
    join: Option<JoinHandle<()>>,
}

impl StorageThread {
    /// Flush pending writes and stop the thread (called at exit).
    pub fn shutdown(&mut self) {
        self.handle.send(Job::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

/// Favicon freshness: refetch after this many seconds (14 days).
pub const FAVICON_TTL: i64 = 14 * 24 * 3600;
/// Disk budget for favicons.
pub const FAVICON_DISK_BUDGET: i64 = 8 * 1024 * 1024;

/// Start the worker. `sink` receives answers on the worker thread (it is the
/// event loop proxy, which is thread-safe). `fetch` is called with icon URLs
/// that need downloading (the favicon fetcher's queue).
pub fn spawn(
    path: PathBuf,
    cache: SharedFavicons,
    sink: impl Fn(StorageEvent) + Send + 'static,
    fetch: impl Fn(String, String) + Send + 'static,
) -> StorageThread {
    let (tx, rx) = mpsc::channel::<Job>();
    let join = std::thread::Builder::new()
        .name("storage".into())
        .spawn(move || {
            let store = match Store::open_or_start_again(&path) {
                Ok(s) => Some(s),
                Err(e) => {
                    tracing::error!("could not open {}: {e}; history and bookmarks are disabled", path.display());
                    None
                }
            };
            if let Some(s) = &store {
                let now = unix_now();
                if let Err(e) = s.fail_unfinished_downloads(now) {
                    tracing::warn!("downloads cleanup failed: {e}");
                }
                if let Err(e) = s.prune_favicons(now, FAVICON_TTL * 2, FAVICON_DISK_BUDGET) {
                    tracing::warn!("favicon cleanup failed: {e}");
                }
                s.shrink_memory();
            }
            run(store, rx, &cache, &sink, &fetch);
        })
        .ok();
    if join.is_none() {
        tracing::error!("could not start the storage thread");
    }
    StorageThread { handle: StorageHandle { tx }, join }
}

fn run(
    mut store: Option<Store>,
    rx: Receiver<Job>,
    cache: &SharedFavicons,
    sink: &dyn Fn(StorageEvent),
    fetch: &dyn Fn(String, String),
) {
    for job in rx {
        if let Job::Shutdown = job {
            break;
        }
        if let Job::SaveFile { path, bytes } = &job {
            if let Err(e) = crate::config::write_atomic(path, bytes) {
                tracing::error!("could not save {}: {e}", path.display());
            }
            continue;
        }
        if let Job::ReadFile { path, respond } = job {
            respond(std::fs::read(path).ok());
            continue;
        }
        if let Job::RemoveFile { path } = &job {
            let _ = std::fs::remove_file(path);
            continue;
        }
        if let Job::LoadFavicon { key, respond } = job {
            let found = store.as_ref().and_then(|s| s.favicon_by_key(&key).ok().flatten());
            if let Some((mime, data)) = &found
                && let Ok(mut c) = cache.lock()
            {
                c.insert(key.clone(), mime.clone(), data.clone());
            }
            respond(found);
            continue;
        }
        let asked = match &job {
            Job::Query { tag, .. } | Job::ImportBatch { tag, .. } => Some(*tag),
            Job::QueryStats { .. } => Some(0),
            _ => None,
        };
        let Some(store) = store.as_mut() else {
            if let Job::Clear { tag, .. } = job {
                sink(StorageEvent { tag, answer: Answer::Cleared(false) });
            }
            if let Some(tag) = asked {
                sink(StorageEvent { tag, answer: Answer::Failed });
            }
            continue;
        };
        if let Err(e) = handle(store, job, cache, sink, fetch) {
            tracing::warn!("storage error: {e}");
            // Whoever asked waits for an answer.
            if let Some(tag) = asked {
                sink(StorageEvent { tag, answer: Answer::Failed });
            }
        }
    }
    if let Some(store) = store.as_ref() {
        store.shutdown_maintenance();
    }
}

fn handle(
    store: &mut Store,
    job: Job,
    cache: &SharedFavicons,
    sink: &dyn Fn(StorageEvent),
    fetch: &dyn Fn(String, String),
) -> rusqlite::Result<()> {
    let now = unix_now();
    match job {
        Job::RecordVisit { url, title } => store.record_visit(&url, &title, now)?,
        Job::SetTitle { url, title } => {
            if store.set_title(&url, &title)? {
                sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
            }
        }
        Job::DeleteHistory { url } => store.delete_history_url(&url)?,
        Job::Query { tag, query } => {
            let answer = match query {
                Query::History { text, limit, offset } => {
                    let entries = store.history(&text, limit, offset)?;
                    Answer::History { text, offset, entries }
                }
                Query::Bookmarks { text } => Answer::Bookmarks(store.bookmarks(&text)?),
                Query::Suggest { text, limit, inline } => {
                    let items = store.suggest(&text, limit)?;
                    let inline = if inline { store.complete(&text, now)? } else { None };
                    Answer::Suggest { text, items, inline }
                }
                Query::IsBookmarked { url } => {
                    let bookmarked = store.is_bookmarked(&url)?;
                    Answer::Bookmarked { url, bookmarked }
                }
                Query::Downloads { limit } => Answer::Downloads(store.downloads(limit)?),
                Query::ZoomLevels => Answer::ZoomLevels(store.zoom_levels()?),
                Query::KnownAnswers { origin, scheme } => {
                    Answer::KnownAnswers(store.known_answers(&origin, scheme.as_deref())?)
                }
                Query::SiteAnswers => Answer::SiteAnswers(store.site_answers()?),
                Query::FaviconKeys { origins } => {
                    let mut out = Vec::new();
                    for o in origins {
                        if let Some(k) = store.favicon_key(&o)? {
                            out.push((o, k));
                        }
                    }
                    Answer::FaviconKeys(out)
                }
                Query::BookmarkFolders => Answer::BookmarkFolders(store.list_bookmark_folders()),
                Query::LatestImportBatch => Answer::LatestImportBatch(store.latest_import_batch()),
                Query::Stats { range } => Answer::StatsLoaded(Box::new(store.query_stats(range)?)),
                Query::Totals => {
                    let (blocked, memory_saved_bytes) = store.totals()?;
                    Answer::Totals { blocked, memory_saved_bytes }
                }
            };
            sink(StorageEvent { tag, answer });
        }
        Job::AddBookmark { url, title } => {
            store.add_bookmark(&url, &title, now)?;
            sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
        }
        Job::RenameBookmark { url, title, address } => {
            // Also after a failure: the lists in memory have the new address already.
            let done = store.rename_bookmark(&url, &title, &address);
            sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
            done?;
        }
        Job::PlaceBookmark { url, next_to, after } => {
            store.place_bookmark(&url, &next_to, after)?;
            sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
        }
        Job::RemoveBookmark { url } => {
            store.remove_bookmark(&url)?;
            sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
        }
        Job::SetZoom { host, level } => store.set_zoom(&host, level)?,
        Job::SetSiteAnswers { origin, names, allow, url } => {
            store.set_site_answers(&origin, &names, allow, &url, now)?;
        }
        Job::ForgetSiteAnswer { origin, name } => store.forget_site_answer(&origin, &name)?,
        Job::PutFavicon { origin, mime, data } => {
            let key = store.put_favicon(&origin, &mime, &data, now)?;
            if let Ok(mut c) = cache.lock() {
                c.insert(key.clone(), mime, data);
            }
            sink(StorageEvent { tag: 0, answer: Answer::FaviconStored { origin, key } });
        }
        Job::CheckFavicon { origin, icon_url } => match store.favicon_info(&origin)? {
            Some((key, fetched_at)) if now - fetched_at < FAVICON_TTL => {
                sink(StorageEvent { tag: 0, answer: Answer::FaviconStored { origin, key } });
            }
            existing => {
                if let Some((key, _)) = existing {
                    // Show the stale icon right away while a fresh one downloads.
                    sink(StorageEvent { tag: 0, answer: Answer::FaviconStored { origin: origin.clone(), key } });
                }
                fetch(origin, icon_url);
            }
        },
        Job::AddDownload { local, url, path, file_name } => {
            let id = store.add_download(&url, &path, &file_name, now)?;
            sink(StorageEvent { tag: 0, answer: Answer::DownloadAdded { local, id } });
        }
        Job::FinishDownload { id, state, path, received } => {
            store.finish_download(id, state, path.as_deref(), received, now)?
        }
        Job::RemoveDownload { id } => store.remove_download(id)?,
        Job::Clear { tag, what } => {
            let cleared = store.clear(what);
            if let Err(e) = &cleared {
                tracing::warn!("could not clear the database: {e}");
            }
            if what.favicons
                && let Ok(mut c) = cache.lock()
            {
                *c = FaviconCache::default();
            }
            if what.bookmarks {
                sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
            }
            // Without an answer the page would wait for ever, and nothing could be cleared again.
            sink(StorageEvent { tag, answer: Answer::Cleared(cleared.is_ok()) });
        }
        Job::CreateBookmarkFolder { tag, name, parent_id } => {
            let _ = store.create_bookmark_folder(&name, parent_id);
            sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
            sink(StorageEvent { tag, answer: Answer::BookmarkFolders(store.list_bookmark_folders()) });
        }
        Job::RenameBookmarkFolder { id, name } => {
            if store.rename_bookmark_folder(id, &name) {
                sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
            }
        }
        Job::DeleteBookmarkFolder { id } => {
            if store.delete_bookmark_folder(id) {
                sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
            }
        }
        Job::MoveBookmarkToFolder { id, folder_id } => {
            if store.move_bookmark_to_folder(id, folder_id) {
                sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
            }
        }
        Job::MoveBookmarkUrlToFolder { url, folder_id } => {
            if store.move_bookmark_url_to_folder(&url, folder_id) {
                sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
            }
        }
        Job::ImportBatch {
            tag,
            batch_id,
            source_name,
            folders,
            bookmarks,
            history,
            duplicate_policy,
            quick_links_count,
            search_engines_count,
            tabs_count,
        } => {
            let ((bm_added, folders_added, duplicates_skipped), (hist_added, hist_skipped)) = store.all_or_nothing(|| {
                Ok((
                    store.import_bookmarks_with_folders(&folders, &bookmarks, &batch_id, duplicate_policy)?,
                    store.import_history_with_batch_policy(&history, Some(&batch_id), duplicate_policy)?,
                ))
            })?;
            if !batch_id.is_empty()
                && (bm_added > 0 || folders_added > 0 || hist_added > 0 || quick_links_count + search_engines_count + tabs_count > 0)
            {
                store.record_import_batch(&ImportBatchSummary {
                    id: batch_id.clone(),
                    source_name,
                    created_at: now,
                    bookmarks_count: bm_added,
                    folders_count: folders_added,
                    history_count: hist_added,
                    quick_links_count,
                    search_engines_count,
                });
            }
            if bm_added > 0 || folders_added > 0 {
                sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
            }
            store.shrink_memory();
            sink(StorageEvent {
                tag,
                answer: Answer::Imported {
                    batch_id,
                    bookmarks_added: bm_added,
                    folders_added,
                    duplicates_skipped,
                    history_added: hist_added,
                    history_skipped: hist_skipped,
                },
            });
        }
        Job::UndoImportBatch { tag, batch_id } => {
            let undone = store.undo_import_batch(&batch_id);
            if undone.bookmarks_deleted > 0 || undone.folders_deleted > 0 {
                sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
            }
            sink(StorageEvent { tag, answer: Answer::ImportUndone(undone) });
        }
        Job::FlushStats(delta) => {
            store.record_stats_delta(&delta)?;
        }
        Job::QueryStats { range } => {
            let snapshot = store.query_stats(range)?;
            sink(StorageEvent { tag: 0, answer: Answer::StatsLoaded(Box::new(snapshot)) });
        }
        Job::ResetStats => {
            store.reset_stats()?;
            sink(StorageEvent { tag: 0, answer: Answer::StatsReset });
        }
        Job::LoadFavicon { .. }
        | Job::SaveFile { .. }
        | Job::ReadFile { .. }
        | Job::RemoveFile { .. }
        | Job::Shutdown => {}
    }
    Ok(())
}

/// The bars of other browsers, as [`Store::list_bookmark_folders`] and `bookmarks_bar::is_bar` tell them.
const BARS: &str = "SELECT id FROM bookmark_folders WHERE parent_id IS NULL AND is_toolbar AND import_batch_id IS NOT NULL";

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::open_in_memory().unwrap()
    }

    #[test]
    fn a_damaged_file_makes_room_for_a_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("storage.sqlite3");
        let damaged = [b'?'; 4096];
        std::fs::write(&path, damaged).unwrap();
        std::fs::write(dir.path().join("storage.sqlite3-wal"), b"old").unwrap();
        assert!(Store::open(&path).is_err());

        let store = Store::open_or_start_again(&path).unwrap();
        store.add_bookmark("https://a.test/", "A", 1).unwrap();
        drop(store);
        assert_eq!(std::fs::read(dir.path().join("storage.sqlite3.corrupt")).unwrap(), damaged, "nothing is thrown away");
        let again = Store::open_or_start_again(&path).unwrap();
        assert!(again.is_bookmarked("https://a.test/").unwrap(), "a good file is left alone");
        // A folder in its place is no damaged file.
        assert!(Store::open_or_start_again(dir.path()).is_err());
        assert!(dir.path().is_dir());
    }

    #[test]
    fn schema_is_created_and_versioned() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.sqlite3");
        {
            let s = Store::open(&path).unwrap();
            s.record_visit("https://a.com/", "A", 1).unwrap();
        }
        let s = Store::open(&path).unwrap(); // re-open: migration is idempotent
        let v: i32 = s.conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        assert_eq!(v, SCHEMA_VERSION);
        let mode: String = s.conn.pragma_query_value(None, "journal_mode", |r| r.get(0)).unwrap();
        assert_eq!(mode.to_lowercase(), "wal");
        assert_eq!(s.history_count().unwrap(), 1);
    }

    #[test]
    fn visits_are_counted_and_titles_kept() {
        let s = store();
        s.record_visit("https://a.com/", "A", 10).unwrap();
        s.record_visit("https://a.com/", "", 20).unwrap();
        s.record_visit("https://b.com/", "", 15).unwrap();
        s.set_title("https://b.com/", "Bee").unwrap();
        let h = s.history("", 10, 0).unwrap();
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].url, "https://a.com/", "most recent first");
        assert_eq!(h[0].visit_count, 2);
        assert_eq!(h[0].title, "A");
        assert_eq!(h[1].title, "Bee");
    }

    #[test]
    fn internal_pages_are_not_recorded() {
        let s = store();
        s.record_visit(&crate::branding::internal_url("settings"), "Settings", 1).unwrap();
        s.record_visit("about:blank", "", 1).unwrap();
        assert_eq!(s.history_count().unwrap(), 0);
    }

    #[test]
    fn history_search_and_paging() {
        let s = store();
        for i in 0..30 {
            s.record_visit(&format!("https://site{i}.com/page"), &format!("Page {i}"), i).unwrap();
        }
        s.record_visit("https://rust-lang.org/", "Rust 100%_done", 100).unwrap();
        assert_eq!(s.history("rust", 10, 0).unwrap().len(), 1);
        assert_eq!(s.history("100%", 10, 0).unwrap().len(), 1, "LIKE wildcards are escaped");
        assert_eq!(s.history("_", 50, 0).unwrap().len(), 1);
        let page2 = s.history("", 10, 10).unwrap();
        assert_eq!(page2.len(), 10);
        assert_eq!(page2[0].url, "https://site20.com/page");
        s.delete_history_url("https://rust-lang.org/").unwrap();
        assert!(s.history("rust", 10, 0).unwrap().is_empty());
    }

    #[test]
    fn logins_strange_times_and_capitals_never_reach_the_database() {
        let s = Store::open_in_memory().unwrap();
        let now = unix_now();
        s.record_visit("https://me:secret@a.test/x", "A", now).unwrap();
        let far = i64::MAX / 1_000_000;
        let entry = |url: &str, title: &str, last_visit| HistoryEntry {
            url: url.into(),
            title: title.into(),
            visit_count: 1,
            last_visit,
            favicon: None,
        };
        s.import_history_with_batch(&[entry("HTTPS://B.Test/Path", "B", far), entry("https://u:p@c.test/", "C", -5)], None).unwrap();
        let github = ImportBookmark { url: "https://GitHub.com/".into(), title: "G".into(), added_at: far, folder_index: None };
        s.import_bookmarks_with_folders(&[], &[github], "", DuplicatePolicy::Skip).unwrap();
        s.add_download("https://me:secret@a.test/f.zip", "/tmp/f.zip", "f.zip", now).unwrap();
        let all = s.history("", 10, 0).unwrap();
        let urls: Vec<&str> = all.iter().map(|e| e.url.as_str()).collect();
        assert!(urls.contains(&"https://a.test/x") && urls.contains(&"https://b.test/Path"), "{urls:?}");
        assert!(all.iter().all(|e| (0..=unix_now()).contains(&e.last_visit) && !e.url.contains('@')));
        let download: String = s.conn.query_row("SELECT url FROM downloads", [], |r| r.get(0)).unwrap();
        assert_eq!(download, "https://a.test/f.zip");
        assert_eq!(s.complete("gith", now).unwrap().unwrap().text, "github.com");
    }

    #[test]
    fn rows_of_older_versions_are_repaired_once() {
        let s = Store::open_in_memory().unwrap();
        s.conn
            .execute_batch(
                "INSERT INTO history (url, title, last_visit) VALUES
                     ('https://me:secret@a.test/', 'A', 9000000000000), ('https://a.test/', 'A', 5), ('https://B.test/', 'B', -1);
                 INSERT INTO bookmarks (url, title, added_at) VALUES ('https://Me:P@C.test/', 'C', 9000000000000);
                 PRAGMA user_version = 4;",
            )
            .unwrap();
        s.migrate().unwrap();
        let mut urls: Vec<String> = s.history("", 10, 0).unwrap().into_iter().map(|e| e.url).collect();
        urls.sort();
        assert_eq!(urls, ["https://a.test/", "https://b.test/"]);
        let (url, at): (String, i64) =
            s.conn.query_row("SELECT url, added_at FROM bookmarks", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(url, "https://Me:P@c.test/");
        assert!(at <= unix_now());
    }

    #[test]
    fn history_is_bounded() {
        let s = store();
        s.conn.execute_batch("BEGIN").unwrap();
        for i in 0..(MAX_HISTORY as i64 + 3) {
            s.conn
                .execute(
                    "INSERT INTO history (url, title, visit_count, last_visit) VALUES (?1, '', 1, ?2)",
                    params![format!("https://s{i}.com/"), i],
                )
                .unwrap();
        }
        s.conn.execute_batch("COMMIT").unwrap();
        s.record_visit("https://new.com/", "", i64::MAX).unwrap();
        assert_eq!(s.history_count().unwrap(), MAX_HISTORY as i64);
        assert!(s.history("s0.com", 5, 0).unwrap().is_empty(), "oldest dropped first");
    }

    #[test]
    fn suggestions_rank_host_prefix_and_bookmarks() {
        let s = store();
        s.record_visit("https://example.com/github", "About GitHub", 50).unwrap();
        for _ in 0..5 {
            s.record_visit("https://news.ycombinator.com/item?id=1", "GitHub thread", 60).unwrap();
        }
        s.record_visit("https://github.com/", "GitHub", 10).unwrap();
        s.add_bookmark("https://docs.github.com/", "Docs", 5).unwrap();
        let items = s.suggest("git", 6).unwrap();
        let urls: Vec<_> = items.iter().map(|i| i.url.as_str()).collect();
        assert_eq!(urls[0], "https://github.com/", "host starts with the text");
        assert!(urls.contains(&"https://docs.github.com/"), "bookmarks are suggested too");
        assert!(items.iter().any(|i| i.bookmarked));
        assert_eq!(items.len(), 4);
        assert!(s.suggest("   ", 6).unwrap().is_empty());
        assert!(s.suggest("zzz", 6).unwrap().is_empty());
    }

    #[test]
    fn the_address_bar_completes_from_history_and_bookmarks() {
        let s = store();
        s.record_visit("https://github.com/rust-lang/rust", "Rust", 1000).unwrap();
        s.record_visit("https://gitlab.com/", "GitLab", 900).unwrap();
        s.add_bookmark("https://www.example.org/", "Example", 1).unwrap();
        s.put_favicon("https://github.com", "image/png", b"x", 1).unwrap();
        let first = |text: &str| s.complete(text, 1000).unwrap();
        let github = first("g").expect("one letter is enough");
        assert_eq!((github.text.as_str(), github.page.url.as_str()), ("github.com", "https://github.com/"));
        assert!(github.page.favicon.is_some());
        assert_eq!(first("gitl").unwrap().page.title, "GitLab");
        let saved = first("exa").unwrap();
        assert_eq!((saved.text.as_str(), saved.page.url.as_str()), ("example.org", "https://www.example.org/"));
        assert!(saved.page.bookmarked);
        assert_eq!(first("rust"), None, "titles are suggestions, not addresses");
        assert_eq!(first("github com"), None);
        s.delete_history_url("https://github.com/rust-lang/rust").unwrap();
        assert_eq!(first("gith"), None, "forgotten with its page");
    }

    #[test]
    fn a_profile_of_an_older_version_suggests_from_the_first_letter() {
        // Tables as 1.0-b1 (2), 1.0-b2 and 1.0-b3 (3 and 4) left them.
        for version in [2, 3, 4] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("storage.sqlite3");
            {
                let s = Store::open(&path).unwrap();
                s.record_visit("https://github.com/", "GitHub", 1000).unwrap();
                s.add_bookmark("https://www.example.org/", "Example", 1).unwrap();
                if version == 2 {
                    s.conn
                        .execute_batch(
                            "ALTER TABLE bookmarks DROP COLUMN folder_id;
                             ALTER TABLE bookmarks DROP COLUMN import_batch_id;
                             DROP TABLE bookmark_folders;
                             DROP TABLE import_batches;",
                        )
                        .ok();
                }
                if version < 4 {
                    s.conn
                        .execute_batch("DROP TABLE stats_daily; DROP TABLE stats_domains; DROP TABLE stats_counters;")
                        .unwrap();
                }
                s.conn.pragma_update(None, "user_version", version).unwrap();
            }
            let s = Store::open(&path).unwrap();
            assert_eq!(s.suggest("g", 6).unwrap()[0].url, "https://github.com/", "from version {version}");
            assert_eq!(s.complete("g", 1000).unwrap().unwrap().text, "github.com", "from version {version}");
            assert!(s.suggest("e", 6).unwrap().iter().any(|i| i.bookmarked), "from version {version}");
        }
    }

    #[test]
    fn suggestions_are_fast() {
        let s = store();
        s.conn.execute_batch("BEGIN").unwrap();
        for i in 0..20_000 {
            s.conn
                .execute(
                    "INSERT INTO history (url, title, visit_count, last_visit) VALUES (?1, ?2, ?3, ?4)",
                    params![format!("https://site{i}.example.org/path/{i}"), format!("Title number {i}"), i % 7, i],
                )
                .unwrap();
        }
        s.conn.execute_batch("COMMIT").unwrap();
        // The best of a few: a busy computer makes any one of them slow.
        let best = |ask: &dyn Fn()| {
            let time = |_| {
                let t = std::time::Instant::now();
                ask();
                t.elapsed()
            };
            (0..5).map(time).min().unwrap()
        };
        let elapsed = best(&|| assert_eq!(s.suggest("site123", 6).unwrap().len(), 6));
        // Generous bound for debug builds on slow CI; release is ~1-3 ms.
        assert!(elapsed.as_millis() < 250, "suggest took {elapsed:?}");
        // The first letter of every address there is.
        let elapsed = best(&|| assert!(s.complete("s", 20_000).unwrap().is_some()));
        assert!(elapsed.as_millis() < 500, "complete took {elapsed:?}");
    }

    #[test]
    fn bookmarks_add_rename_remove_and_search() {
        let s = store();
        assert!(s.add_bookmark("https://a.com/", "A", 1).unwrap());
        assert!(!s.add_bookmark("https://a.com/", "A again", 2).unwrap(), "no duplicates");
        assert!(s.add_bookmark("https://b.com/", "https://b.com/", 3).unwrap());
        assert!(s.set_title("https://b.com/", "Bee").unwrap(), "it was added before the page had a title");
        assert!(!s.set_title("https://b.com/", "Bee 2").unwrap());
        assert!(s.rename_bookmark("https://a.com/", "Alpha", "https://a.com/").unwrap());
        let all = s.bookmarks("").unwrap();
        assert_eq!(all.iter().map(|b| b.title.as_str()).collect::<Vec<_>>(), vec!["Alpha", "Bee"]);
        assert_eq!(s.bookmarks("bee").unwrap().len(), 1);
        assert!(s.rename_bookmark("https://a.com/", "Lost", "https://b.com/").is_err(), "that address is taken");
        assert_eq!(s.bookmarks("").unwrap(), all, "both are still there");
        assert!(s.rename_bookmark("https://a.com/", "Moved", "https://c.com/").unwrap());
        let moved = s.bookmarks("").unwrap().into_iter().map(|b| (b.url, b.title)).collect::<Vec<_>>();
        assert_eq!(moved[0], ("https://c.com/".into(), "Moved".into()), "in the same place");
        assert!(s.rename_bookmark("https://c.com/", "Alpha", "https://a.com/").unwrap());
        assert!(s.is_bookmarked("https://a.com/").unwrap());
        assert!(s.rename_bookmark("https://a.com/", "", "https://a.com/").unwrap());
        assert!(!s.set_title("https://a.com/", "Alpha").unwrap());
        assert_eq!(s.bookmarks("").unwrap()[0].title, "", "a name that somebody took away doesn't come back");
        assert!(s.remove_bookmark("https://a.com/").unwrap());
        assert!(!s.is_bookmarked("https://a.com/").unwrap());
        assert!(!s.remove_bookmark("https://a.com/").unwrap());
    }

    #[test]
    fn zoom_per_host() {
        let s = store();
        s.set_zoom("example.com", 1.25).unwrap();
        s.set_zoom("rust-lang.org", 0.9).unwrap();
        s.set_zoom("example.com", 1.5).unwrap();
        let mut z = s.zoom_levels().unwrap();
        z.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(z, vec![("example.com".into(), 1.5), ("rust-lang.org".into(), 0.9)]);
        s.set_zoom("example.com", 1.0).unwrap();
        assert_eq!(s.zoom_levels().unwrap().len(), 1, "100% is the default and is not stored");
    }

    #[test]
    fn favicons_keep_their_key_and_are_pruned() {
        let s = store();
        let k1 = s.put_favicon("https://a.com", "image/png", &[1, 2, 3], 100).unwrap();
        let k2 = s.put_favicon("https://a.com", "image/png", &[4, 5], 200).unwrap();
        assert_eq!(k1, k2, "the key is stable across updates");
        assert_eq!(s.favicon_by_key(&k1).unwrap(), Some(("image/png".into(), vec![4, 5])));
        s.record_visit("https://a.com/page", "A", 1).unwrap();
        assert_eq!(s.history("", 1, 0).unwrap()[0].favicon.as_deref(), Some(k1.as_str()));
        s.put_favicon("https://old.com", "image/png", &[0; 10], 1).unwrap();
        assert_eq!(s.prune_favicons(600, 500, 1_000_000).unwrap(), 1, "expired by TTL");
        s.put_favicon("https://b.com", "image/png", &[0; 100], 300).unwrap();
        assert_eq!(s.prune_favicons(301, 1_000, 50).unwrap(), 2, "disk budget drops oldest first");
        assert!(s.favicon_by_key(&k1).unwrap().is_none());
    }

    #[test]
    fn downloads_lifecycle() {
        let s = store();
        let id = s.add_download("https://a.com/f.zip", "/tmp/f.zip", "f.zip", 10).unwrap();
        assert_eq!(s.downloads(10).unwrap()[0].state, DownloadState::InProgress);
        s.finish_download(id, DownloadState::Completed, Some("/tmp/f (1).zip"), 2048, 20).unwrap();
        let d = &s.downloads(10).unwrap()[0];
        assert_eq!(d.state, DownloadState::Completed);
        assert_eq!(d.path, "/tmp/f (1).zip");
        assert_eq!(d.received, 2048);
        let dir = tempfile::tempdir().unwrap();
        let (file, part) = (dir.path().join("g.zip"), dir.path().join("g.zip.gwpart"));
        let mine = dir.path().join("other.zip.gwpart");
        for path in [&file, &part, &mine] {
            std::fs::write(path, "x").unwrap();
        }
        let id2 = s.add_download("https://a.com/g.zip", file.to_str().unwrap(), "g.zip", 30).unwrap();
        s.fail_unfinished_downloads(40).unwrap();
        assert_eq!(s.downloads(10).unwrap()[0].state, DownloadState::Failed);
        assert!(!part.exists(), "what a killed browser left");
        assert!(file.exists() && mine.exists(), "and nothing else");
        s.remove_download(id2).unwrap();
        assert_eq!(s.downloads(10).unwrap().len(), 1);
    }

    #[test]
    fn text_is_found_whatever_its_case() {
        let s = store();
        for (at, (url, title)) in [
            ("https://epoca.example/", "ÉPOCA Negócios"),
            ("https://ya.example/", "Яндекс"),
            ("https://strasse.example/", "Straße"),
            ("https://plain.example/%C3%89", "Nothing else"),
        ]
        .into_iter()
        .enumerate()
        {
            s.record_visit(url, title, at as i64).unwrap();
            s.add_bookmark(url, title, at as i64).unwrap();
        }
        for (typed, wanted) in [
            ("época", "https://epoca.example/"),
            ("Época neg", "https://epoca.example/"),
            ("яндекс", "https://ya.example/"),
            ("ЯНД", "https://ya.example/"),
            ("STRAß", "https://strasse.example/"),
            ("NEG", "https://epoca.example/"),
        ] {
            let one = |found: Vec<String>| assert_eq!(found, [wanted], "{typed}");
            one(s.history(typed, 10, 0).unwrap().into_iter().map(|e| e.url).collect());
            one(s.bookmarks(typed).unwrap().into_iter().map(|b| b.url).collect());
            one(s.suggest(typed, 10).unwrap().into_iter().map(|p| p.url).collect());
        }
        assert!(s.history("é_oca", 10, 0).unwrap().is_empty(), "no letter stands for another");
        assert_eq!(s.history(" ", 10, 0).unwrap().len(), 4);
        assert_eq!(s.bookmarks("").unwrap().len(), 4);
    }

    /// What was visited must not be readable in the files either.
    #[test]
    fn nothing_of_the_history_stays_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("storage.sqlite3");
        std::fs::write(set_aside(&path), "https://secret.example/ of a damaged file").unwrap();
        let mut s = Store::open(&path).unwrap();
        for i in 0..400 {
            s.record_visit(&format!("https://secret.example/{i}"), "A secret title", 1_000 + i).unwrap();
        }
        s.add_bookmark("https://kept.example/", "Kept", 1).unwrap();
        s.record_stats_delta(&crate::stats::StatsDelta {
            day_key: "2026-01-05".into(),
            page_visits: 400,
            visited_domains: vec![("secret.example".into(), 400)],
            blocked_domains: vec![("ads.example".into(), 3)],
            ..Default::default()
        })
        .unwrap();
        let readable = |word: &str| {
            std::fs::read_dir(dir.path()).unwrap().flatten().any(|file| {
                let bytes = std::fs::read(file.path()).unwrap_or_default();
                bytes.windows(word.len()).any(|part| part == word.as_bytes())
            })
        };
        assert!(readable("secret.example"));
        let before = std::fs::metadata(&path).unwrap().len();
        s.clear(ClearSelection { history: true, ..Default::default() }).unwrap();
        assert!(!readable("secret.example") && !readable("A secret title"));
        assert!(readable("kept.example") && readable("ads.example"));
        assert!(std::fs::metadata(&path).unwrap().len() < before, "the space goes back");
        let stats = s.query_stats(crate::stats::StatsRange::All).unwrap();
        assert_eq!((stats.page_visits, stats.top_visited_domains.len()), (400, 0), "numbers without names");
        // One page alone.
        s.record_visit("https://other.example/a", "Other", 5_000).unwrap();
        s.delete_history_url("https://other.example/a").unwrap();
        s.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
        assert!(!readable("other.example"));
    }

    #[test]
    fn the_sites_of_the_last_days_go_with_the_history_of_that_time() {
        let mut s = store();
        let today = crate::stats::current_day_key();
        for (day, site) in [("2020-01-01", "old.example"), (today.as_str(), "new.example")] {
            let visited_domains = vec![(site.to_string(), 1)];
            s.record_stats_delta(&crate::stats::StatsDelta { day_key: day.into(), visited_domains, ..Default::default() }).unwrap();
        }
        let since = Some(unix_now() - 60);
        s.clear(ClearSelection { history: true, since, ..Default::default() }).unwrap();
        let left = s.query_stats(crate::stats::StatsRange::All).unwrap().top_visited_domains;
        assert_eq!(left.iter().map(|d| d.domain.as_str()).collect::<Vec<_>>(), ["old.example"]);
    }

    #[test]
    fn a_page_visited_after_an_import_stays_when_the_import_is_undone() {
        let s = store();
        let page =
            |url: &str| HistoryEntry { url: url.into(), title: String::new(), visit_count: 1, last_visit: 5, favicon: None };
        s.import_history_with_batch(&[page("https://a.example/"), page("https://b.example/")], Some("one")).unwrap();
        s.record_visit("https://a.example/", "A", 50).unwrap();
        s.undo_import_batch("one");
        let left: Vec<String> = s.history("", 10, 0).unwrap().into_iter().map(|e| e.url).collect();
        assert_eq!(left, ["https://a.example/"]);
    }

    #[test]
    fn clearing_always_gets_an_answer() {
        let (tx, rx) = mpsc::channel();
        let sink = move |event| drop(tx.send(event));
        let ask = |store| {
            let (jobs, work) = mpsc::channel();
            jobs.send(Job::Clear { tag: 7, what: ClearSelection { history: true, ..Default::default() } }).unwrap();
            drop(jobs);
            run(store, work, &favicons::shared_cache(), &sink, &|_, _| {});
            rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap()
        };
        assert_eq!(ask(None), StorageEvent { tag: 7, answer: Answer::Cleared(false) }, "no database could be opened");
        let broken = store();
        broken.conn.execute_batch("DROP TABLE history").unwrap();
        assert_eq!(ask(Some(broken)), StorageEvent { tag: 7, answer: Answer::Cleared(false) });
        assert_eq!(ask(Some(store())), StorageEvent { tag: 7, answer: Answer::Cleared(true) });
    }

    #[test]
    fn clear_selection() {
        let s = store();
        s.record_visit("https://a.com/", "A", 1).unwrap();
        s.add_bookmark("https://a.com/", "A", 1).unwrap();
        s.set_zoom("a.com", 2.0).unwrap();
        s.add_download("https://a.com/f", "/tmp/f", "f", 1).unwrap();
        s.clear(ClearSelection { history: true, ..Default::default() }).unwrap();
        assert_eq!(s.history_count().unwrap(), 0);
        assert_eq!(s.bookmarks("").unwrap().len(), 1, "bookmarks are never cleared");
        assert_eq!(s.zoom_levels().unwrap().len(), 1);
        s.clear(ClearSelection { downloads: true, zoom: true, ..Default::default() }).unwrap();
        assert!(s.zoom_levels().unwrap().is_empty());
        assert_eq!(s.downloads(10).unwrap().len(), 1, "running downloads are kept");
    }

    #[test]
    fn an_answer_about_a_site_is_kept_until_it_is_taken_back() {
        let s = store();
        let set = |origin: &str, name: &str, allow, url: &str, at| {
            s.set_site_answers(origin, &[name.to_string()], allow, url, at).unwrap();
        };
        let (mail, other) = ("https://mail.example", "https://other.example");
        set(mail, "camera", true, "", 10);
        set(mail, "camera", false, "", 20);
        set("http://mail.example", "camera", true, "", 20);
        set(mail, "handler:mailto", true, "https://mail.example/?u=%s", 30);
        let known = s.known_answers(mail, None).unwrap();
        assert_eq!(known.answers.len(), 2);
        assert!(known.answers.contains(&("camera".into(), false, String::new())), "the last answer counts");
        assert_eq!(known.handler, None, "only asked for with a kind of link");
        assert_eq!(s.known_answers(other, Some("mailto")).unwrap().handler.as_deref(), Some("https://mail.example/?u=%s"));

        set(other, "handler:mailto", true, "https://other.example/%s", 40);
        let mailto = |s: &Store| s.site_answers().unwrap().into_iter().filter(|a| a.name == "handler:mailto").map(|a| a.origin).collect::<Vec<_>>();
        assert_eq!(mailto(&s), [other], "one site opens them");
        set(mail, "handler:mailto", false, "", 50);
        assert_eq!(s.known_answers(mail, Some("mailto")).unwrap().handler.as_deref(), Some("https://other.example/%s"));

        s.forget_site_answer(other, "handler:mailto").unwrap();
        assert_eq!(s.known_answers(mail, Some("mailto")).unwrap().handler, None);
        s.clear(ClearSelection { permissions: true, since: Some(30), ..Default::default() }).unwrap();
        assert_eq!(s.site_answers().unwrap().len(), 2, "what is older stays");
        s.clear(ClearSelection { permissions: true, ..Default::default() }).unwrap();
        assert_eq!(s.site_answers().unwrap(), []);
    }

    #[test]
    fn worker_answers_queries_and_saves_files() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let cache = favicons::shared_cache();
        let mut worker = spawn(
            dir.path().join("db.sqlite3"),
            cache,
            move |e| {
                let _ = tx.send(e);
            },
            |_, _| {},
        );
        let h = worker.handle.clone();
        h.send(Job::RecordVisit { url: "https://a.com/".into(), title: "A".into() });
        h.send(Job::Query { tag: 7, query: Query::History { text: String::new(), limit: 5, offset: 0 } });
        let ev = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(ev.tag, 7);
        assert!(matches!(ev.answer, Answer::History { ref entries, .. } if entries.len() == 1));
        let file = dir.path().join("cfg").join("x.json");
        h.send(Job::SaveFile { path: file.clone(), bytes: b"{}".to_vec() });
        // Jobs keep their order: what is read is what was written, and what is deleted stays deleted.
        let note = dir.path().join("note");
        let (tx, read) = mpsc::channel();
        for text in ["one", "two"] {
            h.send(Job::SaveFile { path: note.clone(), bytes: text.into() });
            let tx = tx.clone();
            h.send(Job::ReadFile { path: note.clone(), respond: Box::new(move |bytes| tx.send(bytes).unwrap()) });
        }
        h.send(Job::RemoveFile { path: note.clone() });
        worker.shutdown();
        assert_eq!(std::fs::read(&file).unwrap(), b"{}", "pending writes are flushed on shutdown");
        assert_eq!(read.try_iter().map(Option::unwrap).collect::<Vec<_>>(), [b"one", b"two"]);
        assert!(!note.exists());
    }

    #[test]
    fn a_question_that_fails_is_answered_too() {
        let import = |tag| {
            let url = "https://a.example/".to_string();
            let mark = ImportBookmark { url: url.clone(), title: "A".into(), added_at: 1, folder_index: None };
            Job::ImportBatch {
                tag,
                batch_id: "one".into(),
                source_name: String::new(),
                folders: Vec::new(),
                bookmarks: vec![mark],
                history: vec![HistoryEntry { url, title: "A".into(), visit_count: 1, last_visit: 1, favicon: None }],
                duplicate_policy: DuplicatePolicy::Skip,
                quick_links_count: 0,
                search_engines_count: 0,
                tabs_count: 0,
            }
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite3");
        let (tx, rx) = mpsc::channel();
        let mut worker = spawn(path.clone(), favicons::shared_cache(), move |e| drop(tx.send(e)), |_, _| {});
        let history = || Query::History { text: String::new(), limit: 5, offset: 0 };
        let answer = || rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        worker.handle.send(Job::Query { tag: 1, query: history() });
        assert!(matches!(answer(), StorageEvent { tag: 1, answer: Answer::History { .. } }));

        Connection::open(&path).unwrap().execute_batch("DROP TABLE history; DROP TABLE stats_daily;").unwrap();
        worker.handle.send(Job::Query { tag: 2, query: history() });
        worker.handle.send(Job::QueryStats { range: crate::stats::StatsRange::Today });
        worker.handle.send(Job::Query { tag: 3, query: Query::Bookmarks { text: String::new() } });
        assert!(matches!(answer(), StorageEvent { tag: 2, answer: Answer::Failed }));
        assert!(matches!(answer(), StorageEvent { tag: 0, answer: Answer::Failed }));
        assert!(matches!(answer(), StorageEvent { tag: 3, answer: Answer::Bookmarks(_) }), "the others go on");
        // Tabs alone are an import that can be undone too: they went into a workspace.
        let mut tabs = import(7);
        if let Job::ImportBatch { bookmarks, history, tabs_count, .. } = &mut tabs {
            (*bookmarks, *history, *tabs_count) = (Vec::new(), Vec::new(), 2);
        }
        worker.handle.send(tabs);
        answer();
        worker.handle.send(Job::Query { tag: 8, query: Query::LatestImportBatch });
        assert!(matches!(answer(), StorageEvent { answer: Answer::LatestImportBatch(Some(batch)), .. } if batch.id == "one"));
        // The bookmarks could be written and the history not: the import failed, and leaves nothing behind.
        worker.handle.send(import(5));
        assert!(matches!(answer(), StorageEvent { tag: 5, answer: Answer::Failed }));
        worker.handle.send(Job::Query { tag: 6, query: Query::Bookmarks { text: String::new() } });
        assert!(matches!(answer(), StorageEvent { tag: 6, answer: Answer::Bookmarks(list) } if list.is_empty()));
        worker.shutdown();

        // A folder where the file should be: nothing can be opened.
        let folder = dir.path().join("folder.sqlite3");
        std::fs::create_dir(&folder).unwrap();
        let (tx, rx) = mpsc::channel();
        let mut worker = spawn(folder, favicons::shared_cache(), move |e| drop(tx.send(e)), |_, _| {});
        worker.handle.send(Job::Query { tag: 4, query: history() });
        worker.handle.send(import(5));
        for tag in [4, 5] {
            let event = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
            assert!(matches!(event, StorageEvent { tag: t, answer: Answer::Failed } if t == tag));
        }
        worker.shutdown();
    }

    #[test]
    fn schema_v2_upgrades_to_v3_without_data_loss() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy_v2.sqlite3");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE history (
                     id INTEGER PRIMARY KEY,
                     url TEXT NOT NULL UNIQUE,
                     title TEXT NOT NULL DEFAULT '',
                     visit_count INTEGER NOT NULL DEFAULT 1,
                     last_visit INTEGER NOT NULL);
                 CREATE INDEX history_last_visit ON history(last_visit DESC);
                 CREATE TABLE bookmarks (
                     id INTEGER PRIMARY KEY,
                     url TEXT NOT NULL UNIQUE,
                     title TEXT NOT NULL DEFAULT '',
                     added_at INTEGER NOT NULL,
                     position INTEGER NOT NULL DEFAULT 0);
                 CREATE TABLE zoom (host TEXT PRIMARY KEY, level REAL NOT NULL);
                 CREATE TABLE favicons (origin TEXT PRIMARY KEY, key TEXT NOT NULL UNIQUE, mime TEXT NOT NULL, data BLOB NOT NULL, fetched_at INTEGER NOT NULL);
                 CREATE TABLE downloads (id INTEGER PRIMARY KEY, url TEXT NOT NULL, path TEXT NOT NULL, file_name TEXT NOT NULL, state TEXT NOT NULL, received INTEGER NOT NULL DEFAULT 0, total INTEGER, started_at INTEGER NOT NULL, finished_at INTEGER);
                 INSERT INTO history (url, title, visit_count, last_visit) VALUES ('https://old.example/', 'Old Site', 7, 1000);
                 INSERT INTO bookmarks (url, title, added_at, position) VALUES ('https://saved.example/', 'Saved', 500, 1);
                 PRAGMA user_version = 2;",
            )
            .unwrap();
        }
        let s = Store::open(&path).unwrap();
        let v: i32 = s.conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let h = s.history("", 10, 0).unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].url, "https://old.example/");
        assert_eq!(h[0].visit_count, 7);
        let b = s.bookmarks("").unwrap();
        assert_eq!(b.len(), 1);
        assert_eq!(b[0].url, "https://saved.example/");
        assert_eq!(b[0].folder_id, None);
        assert!(s.list_bookmark_folders().is_empty());
        assert!(s.latest_import_batch().is_none());
        // Re-opening must be idempotent.
        drop(s);
        let s2 = Store::open(&path).unwrap();
        assert_eq!(s2.bookmarks("").unwrap().len(), 1);
        assert_eq!(s2.history_count().unwrap(), 1);
    }

    #[test]
    fn a_bookmark_goes_next_to_another_and_all_the_others_stay() {
        let s = store();
        let folder = s.create_bookmark_folder("Work", None).unwrap().id;
        for name in ["a", "b", "c", "d"] {
            s.add_bookmark(&format!("https://{name}.test/"), name, 1).unwrap();
        }
        assert!(s.move_bookmark_url_to_folder("https://d.test/", Some(folder)));
        let order = |moved: &str, next_to: &str, after| {
            let done = s.place_bookmark(&format!("https://{moved}.test/"), &format!("https://{next_to}.test/"), after).unwrap();
            (done, s.bookmarks("").unwrap().into_iter().map(|b| b.title).collect::<String>())
        };
        assert_eq!(order("d", "b", false), (true, "adbc".into()));
        assert_eq!(order("a", "c", true), (true, "dbca".into()));
        assert_eq!(order("b", "b", true), (true, "dbca".into()), "next to itself");
        assert_eq!(order("b", "gone", true), (false, "dbca".into()));
        assert_eq!(order("gone", "b", true), (false, "dbca".into()));
        assert_eq!(s.bookmarks("").unwrap()[0].folder_id, Some(folder), "in the same folder");
        s.add_bookmark("https://e.test/", "e", 2).unwrap();
        assert_eq!(s.bookmarks("").unwrap()[4].title, "e", "a new one is the last");
    }

    #[test]
    fn bookmark_folder_crud_and_move() {
        let s = store();
        let root = s.create_bookmark_folder("Dev", None).unwrap();
        s.conn.execute("UPDATE bookmark_folders SET is_toolbar = 1", []).unwrap();
        assert!(!s.list_bookmark_folders()[0].is_toolbar, "1.0-b8 wrote that for folders of the person");
        assert_eq!(root.parent_id, None);
        let child = s.create_bookmark_folder("Rust", Some(root.id)).unwrap();
        assert_eq!(child.parent_id, Some(root.id));
        assert!(s.rename_bookmark_folder(child.id, "Rust Lang"));
        assert!(!s.rename_bookmark_folder(child.id, "   "));

        let (same_id, created) = s.ensure_bookmark_folder("Dev", None, true, Some("b1")).unwrap();
        assert_eq!(same_id, root.id);
        assert!(!created);

        s.add_bookmark("https://rust-lang.org/", "Rust", 10).unwrap();
        let bm_id = s.bookmark_id_by_url("https://rust-lang.org/").unwrap();
        assert!(s.move_bookmark_to_folder(bm_id, Some(child.id)));
        assert_eq!(s.bookmarks("").unwrap()[0].folder_id, Some(child.id));

        // Deleting root cascades to child folder and sets bookmark folder_id = NULL.
        assert!(s.delete_bookmark_folder(root.id));
        assert!(s.list_bookmark_folders().is_empty());
        let bms = s.bookmarks("").unwrap();
        assert_eq!(bms.len(), 1);
        assert_eq!(bms[0].folder_id, None);
    }

    /// Chrome, then Edge: each one calls its bar something else, and both bars are on ours.
    #[test]
    fn a_folder_that_two_browsers_have_is_on_the_bar_once() {
        let s = store();
        s.create_bookmark_folder("Home", None).unwrap();
        let of = |bar: &str, page: &str| {
            let folder = |parent_index, name: &str, is_toolbar| ImportFolder { parent_index, name: name.into(), is_toolbar };
            let folders = [
                folder(None, bar, true),
                folder(Some(0), "Work", false),
                folder(Some(1), "Rust", false),
                folder(Some(0), "Home", false),
                folder(None, "Other", false),
                folder(Some(4), "Work", false),
            ];
            let page = |name: &str, folder_index| ImportBookmark {
                url: format!("https://{name}.{page}.test/"),
                title: format!("{name} {page}"),
                added_at: 1,
                folder_index,
            };
            (folders, [page("bar", Some(0)), page("work", Some(1)), page("rust", Some(2)), page("home", Some(3)), page("deep", Some(5))])
        };
        let on_the_bar = |folder| {
            let (folders, pages) = (s.list_bookmark_folders(), s.bookmarks("").unwrap());
            let entries = crate::bookmarks_bar::entries(&folders, &pages, folder).map(|entry| match entry {
                crate::bookmarks_bar::Entry::Folder(f) => (f.name.clone(), Some(f.id)),
                crate::bookmarks_bar::Entry::Page(b) => (b.title.clone(), None),
            });
            entries.collect::<Vec<_>>()
        };
        let names = |folder| on_the_bar(folder).into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        let (folders, pages) = of("Bookmarks bar", "chrome");
        assert_eq!(s.import_bookmarks_with_folders(&folders, &pages, "1", DuplicatePolicy::Skip).unwrap(), (5, 5, 0));
        assert_eq!(names(None), ["Home", "Other", "Work", "bar chrome"]);
        let (folders, pages) = of("Favorites bar", "edge");
        assert_eq!(s.import_bookmarks_with_folders(&folders, &pages, "2", DuplicatePolicy::Skip).unwrap(), (5, 0, 0));
        assert_eq!(names(None), ["Home", "Other", "Work", "bar chrome", "bar edge"]);
        let work = on_the_bar(None).into_iter().find(|(name, _)| name == "Work").unwrap().1;
        assert_eq!(names(work), ["Rust", "work chrome", "work edge"]);

        // What goes with the second import is only what it brought.
        assert_eq!(s.undo_import_batch("2").bookmarks_deleted, 5);
        assert_eq!(names(None), ["Home", "Other", "Work", "bar chrome"]);
        assert_eq!(names(work), ["Rust", "work chrome"]);
    }

    #[test]
    fn import_folders_duplicate_policies_and_undo() {
        let s = store();
        // Pre-existing user data that must survive undo.
        let user_folder = s.create_bookmark_folder("My Folder", None).unwrap();
        s.add_bookmark_in_folder("https://existing.example/", "Old Title", 10, Some(user_folder.id)).unwrap();
        s.record_visit("https://keep-hist.example/", "Keep", 50).unwrap();

        let folders = vec![
            ImportFolder { parent_index: None, name: "Bookmarks bar".into(), is_toolbar: true },
            ImportFolder { parent_index: Some(0), name: "Work".into(), is_toolbar: false },
            ImportFolder { parent_index: None, name: "My Folder".into(), is_toolbar: false },
        ];
        let bms = vec![
            ImportBookmark { url: "https://existing.example/".into(), title: "New Title".into(), added_at: 20, folder_index: Some(1) },
            ImportBookmark { url: "https://new1.example/".into(), title: "New 1".into(), added_at: 21, folder_index: Some(1) },
            ImportBookmark { url: "https://new2.example/".into(), title: "New 2".into(), added_at: 22, folder_index: Some(2) },
        ];

        // First import with Skip keeps existing bookmark title/folder unchanged.
        let (added, folders_added, skipped) = s.import_bookmarks_with_folders(&folders, &bms, "batch-1", DuplicatePolicy::Skip).unwrap();
        assert_eq!(added, 2);
        assert_eq!(folders_added, 2, "My Folder is reused and not re-created");
        assert_eq!(skipped, 1);

        let existing = s.bookmarks("existing.example").unwrap();
        assert_eq!(existing[0].title, "Old Title");
        assert_eq!(existing[0].folder_id, Some(user_folder.id));

        let hist_items = vec![
            HistoryEntry { url: "https://hist-new.example/".into(), title: "Hist New".into(), visit_count: 4, last_visit: 90, favicon: None },
            HistoryEntry { url: "https://keep-hist.example/".into(), title: "Keep Alt".into(), visit_count: 9, last_visit: 100, favicon: None },
        ];
        let (h_added, h_skipped) = s.import_history_with_batch(&hist_items, Some("batch-1")).unwrap();
        assert_eq!(h_added, 1);
        assert_eq!(h_skipped, 1);

        s.record_import_batch(&ImportBatchSummary {
            id: "batch-1".into(),
            source_name: "Chrome".into(),
            created_at: 200,
            bookmarks_count: added,
            folders_count: folders_added,
            history_count: h_added,
            quick_links_count: 0,
            search_engines_count: 0,
        });
        assert_eq!(s.latest_import_batch().unwrap().id, "batch-1");

        // User creates a subfolder inside an imported folder and moves their own bookmark into it.
        let bar_id = s.list_bookmark_folders().into_iter().find(|f| f.name == "Bookmarks bar").unwrap().id;
        let user_sub = s.create_bookmark_folder("User Sub", Some(bar_id)).unwrap();

        // Undo removes 100% of batch-1 folders, bookmarks, and history while preserving user data & subfolder.
        let undone = s.undo_import_batch("batch-1");
        assert_eq!(undone.bookmarks_deleted, 2);
        assert_eq!(undone.folders_deleted, 2);
        assert_eq!(undone.history_deleted, 1);
        assert!(s.latest_import_batch().is_none());
        let rem_bms = s.bookmarks("").unwrap();
        assert_eq!(rem_bms.len(), 1);
        assert_eq!(rem_bms[0].url, "https://existing.example/");
        let rem_folders: Vec<String> = s.list_bookmark_folders().into_iter().map(|f| f.name).collect();
        assert!(rem_folders.contains(&"My Folder".to_string()));
        assert!(rem_folders.contains(&"User Sub".to_string()));
        assert_eq!(s.list_bookmark_folders().into_iter().find(|f| f.id == user_sub.id).unwrap().parent_id, None);
        assert_eq!(s.history_count().unwrap(), 1);

        // Merge policy updates title and folder of existing bookmark.
        let (m_added, _, m_skipped) = s.import_bookmarks_with_folders(
            &folders[..2],
            &[bms[0].clone()],
            "batch-2",
            DuplicatePolicy::Merge,
        ).unwrap();
        assert_eq!(m_added, 0);
        assert_eq!(m_skipped, 0);
        let merged = s.bookmarks("existing.example").unwrap();
        assert_eq!(merged[0].title, "New Title");
        assert_ne!(merged[0].folder_id, Some(user_folder.id));
    }

    #[test]
    fn clear_bookmarks_also_clears_folders() {
        let s = store();
        let f = s.create_bookmark_folder("Temp", None).unwrap();
        s.add_bookmark_in_folder("https://t.example/", "T", 1, Some(f.id)).unwrap();
        s.clear(ClearSelection { bookmarks: true, ..Default::default() }).unwrap();
        assert!(s.bookmarks("").unwrap().is_empty());
        assert!(s.list_bookmark_folders().is_empty());
    }

    #[test]
    fn schema_v3_upgrades_to_v4_without_data_loss() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy_v3.sqlite3");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE history (
                     id INTEGER PRIMARY KEY,
                     url TEXT NOT NULL UNIQUE,
                     title TEXT NOT NULL DEFAULT '',
                     visit_count INTEGER NOT NULL DEFAULT 1,
                     last_visit INTEGER NOT NULL,
                     import_batch_id TEXT);
                 CREATE TABLE bookmark_folders (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     name TEXT NOT NULL,
                     parent_id INTEGER REFERENCES bookmark_folders(id) ON DELETE CASCADE,
                     position INTEGER NOT NULL DEFAULT 0,
                     is_toolbar INTEGER NOT NULL DEFAULT 0,
                     import_batch_id TEXT);
                 CREATE TABLE bookmarks (
                     id INTEGER PRIMARY KEY,
                     url TEXT NOT NULL UNIQUE,
                     title TEXT NOT NULL DEFAULT '',
                     added_at INTEGER NOT NULL,
                     position INTEGER NOT NULL DEFAULT 0,
                     folder_id INTEGER REFERENCES bookmark_folders(id) ON DELETE SET NULL,
                     import_batch_id TEXT);
                 CREATE TABLE import_batches (
                     id TEXT PRIMARY KEY,
                     source_name TEXT NOT NULL,
                     created_at INTEGER NOT NULL,
                     bookmarks_count INTEGER NOT NULL DEFAULT 0,
                     folders_count INTEGER NOT NULL DEFAULT 0,
                     history_count INTEGER NOT NULL DEFAULT 0,
                     quick_links_count INTEGER NOT NULL DEFAULT 0,
                     search_engines_count INTEGER NOT NULL DEFAULT 0);
                 CREATE TABLE zoom (host TEXT PRIMARY KEY, level REAL NOT NULL);
                 CREATE TABLE favicons (origin TEXT PRIMARY KEY, key TEXT NOT NULL UNIQUE, mime TEXT NOT NULL, data BLOB NOT NULL, fetched_at INTEGER NOT NULL);
                 CREATE TABLE downloads (id INTEGER PRIMARY KEY, url TEXT NOT NULL, path TEXT NOT NULL, file_name TEXT NOT NULL, state TEXT NOT NULL, received INTEGER NOT NULL DEFAULT 0, total INTEGER, started_at INTEGER NOT NULL, finished_at INTEGER);
                 INSERT INTO history (url, title, visit_count, last_visit) VALUES ('https://keep.example/', 'Keep', 3, 1234);
                 PRAGMA user_version = 3;",
            )
            .unwrap();
        }
        let mut s = Store::open(&path).unwrap();
        let v: i32 = s.conn.pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        assert_eq!(s.history_count().unwrap(), 1);

        // Verify v4 tables exist and accept writes immediately after upgrade.
        let today = crate::stats::current_day_key();
        s.record_stats_delta(&crate::stats::StatsDelta {
            day_key: today,
            hour_bucket: 1,
            ads_blocked: 5,
            page_visits: 2,
            ..Default::default()
        })
        .unwrap();
        let snap = s.query_stats(crate::stats::StatsRange::Today).unwrap();
        assert_eq!(snap.ads_blocked, 5);
        assert_eq!(snap.page_visits, 2);
    }

    #[test]
    fn stats_record_query_ranges_favicons_and_reset() {
        use crate::stats::{StatsDelta, StatsRange};

        let mut s = store();
        let now = crate::stats::local_now_secs();
        let day_today = crate::stats::day_key_offset(now, 0);
        let day_3_ago = crate::stats::day_key_offset(now, -3);
        let day_15_ago = crate::stats::day_key_offset(now, -15);
        let day_60_ago = crate::stats::day_key_offset(now, -60);

        // Store favicons using both bare and www origins to verify lookup fallback.
        let k_rust = s.put_favicon("https://rust-lang.org", "image/png", &[1, 2, 3], now).unwrap();
        let k_mdn = s.put_favicon("https://www.mdn.dev", "image/png", &[4, 5, 6], now).unwrap();

        // Today: two deltas that must merge additively and preserve MAX peaks.
        s.record_stats_delta(&StatsDelta {
            day_key: day_today.clone(),
            hour_bucket: 1,
            ads_blocked: 10,
            trackers_blocked: 4,
            cosmetic_hidden: 3,
            params_stripped: 2,
            https_upgrades: 1,
            page_visits: 5,
            searches: 2,
            tabs_opened: 4,
            tabs_slept: 1,
            memory_saved_kb: 64 * 1024,
            peak_tabs: 8,
            energy_saver_secs: 90,
            downloads_completed: 1,
            downloads_bytes: 1_000_000,
            downloads_accelerated: 1,
            download_speed_sum_bps: 2_000_000,
            download_speed_samples: 1,
            download_peak_speed_bps: 3_000_000,
            visited_domains: vec![("rust-lang.org".into(), 3), ("mdn.dev".into(), 2)],
            blocked_domains: vec![("doubleclick.net".into(), 9)],
            search_engines: vec![("DuckDuckGo".into(), 2)],
            download_categories: vec![("archives".into(), 1)],
        })
        .unwrap();
        s.record_stats_delta(&StatsDelta {
            day_key: day_today.clone(),
            hour_bucket: 3,
            ads_blocked: 5,
            trackers_blocked: 1,
            page_visits: 3,
            searches: 1,
            peak_tabs: 5, // lower than 8 -> MAX must keep 8
            downloads_completed: 1,
            downloads_bytes: 500_000,
            download_speed_sum_bps: 4_000_000,
            download_speed_samples: 1,
            download_peak_speed_bps: 5_000_000, // higher than 3M -> MAX updates to 5M
            visited_domains: vec![("rust-lang.org".into(), 3)],
            blocked_domains: vec![("doubleclick.net".into(), 1), ("tracker.test".into(), 5)],
            search_engines: vec![("Kagi".into(), 1)],
            download_categories: vec![("docs".into(), 1)],
            ..Default::default()
        })
        .unwrap();

        // 3 days ago (included in 7d, 30d, All; excluded from Today).
        s.record_stats_delta(&StatsDelta {
            day_key: day_3_ago.clone(),
            hour_bucket: 2,
            ads_blocked: 20,
            trackers_blocked: 10,
            page_visits: 12,
            searches: 4,
            peak_tabs: 11,
            visited_domains: vec![("mdn.dev".into(), 12)],
            blocked_domains: vec![("ads.example".into(), 25)],
            ..Default::default()
        })
        .unwrap();

        // 15 days ago (included in 30d, All; excluded from 7d).
        s.record_stats_delta(&StatsDelta {
            day_key: day_15_ago.clone(),
            hour_bucket: 0,
            ads_blocked: 7,
            page_visits: 6,
            ..Default::default()
        })
        .unwrap();

        // 60 days ago (included in All only).
        s.record_stats_delta(&StatsDelta {
            day_key: day_60_ago.clone(),
            hour_bucket: 0,
            ads_blocked: 100,
            page_visits: 50,
            ..Default::default()
        })
        .unwrap();

        // Today range checks.
        let today_snap = s.query_stats(StatsRange::Today).unwrap();
        assert_eq!(today_snap.range, StatsRange::Today);
        assert_eq!(today_snap.days_in_range, 1);
        assert_eq!(today_snap.ads_blocked, 15);
        assert_eq!(today_snap.trackers_blocked, 5);
        assert_eq!(today_snap.total_blocked, 20);
        assert_eq!(today_snap.cosmetic_hidden, 3);
        assert_eq!(today_snap.params_stripped, 2);
        assert_eq!(today_snap.https_upgrades, 1);
        assert_eq!(
            today_snap.estimated_data_saved_bytes,
            crate::stats::estimate_data_saved_bytes(15, 5, 3)
        );
        assert_eq!(
            today_snap.estimated_time_saved_ms,
            crate::stats::estimate_time_saved_ms(20)
        );
        assert_eq!(today_snap.memory_saved_bytes, 64 * 1024 * 1024);
        assert_eq!(today_snap.peak_tabs, 8);
        assert_eq!(today_snap.page_visits, 8);
        assert_eq!(today_snap.searches, 3);
        assert_eq!(today_snap.avg_download_speed_bps, 3_000_000);
        assert_eq!(today_snap.peak_download_speed_bps, 5_000_000);
        assert_eq!(today_snap.time_of_day, [0, 7, 0, 4]);
        assert_eq!(today_snap.daily.len(), 1);
        assert_eq!(today_snap.daily[0].day, day_today);
        assert_eq!(today_snap.daily[0].blocked, 20);
        assert_eq!(today_snap.top_visited_domains[0].domain, "rust-lang.org");
        assert_eq!(today_snap.top_visited_domains[0].count, 6);
        assert_eq!(
            today_snap.top_visited_domains[0].favicon.as_deref(),
            Some(crate::protocol::favicon_url(&k_rust).as_str())
        );
        assert_eq!(today_snap.top_visited_domains[1].domain, "mdn.dev");
        assert_eq!(
            today_snap.top_visited_domains[1].favicon.as_deref(),
            Some(crate::protocol::favicon_url(&k_mdn).as_str())
        );
        assert_eq!(today_snap.top_blocked_domains[0].domain, "doubleclick.net");
        assert_eq!(today_snap.top_blocked_domains[0].count, 10);
        assert_eq!(today_snap.search_engines.len(), 2);
        assert_eq!(today_snap.download_categories.len(), 2);

        // 7-day range includes day_3_ago + day_today chronologically.
        let d7 = s.query_stats(StatsRange::Days7).unwrap();
        assert_eq!(d7.days_in_range, 7);
        assert_eq!(d7.ads_blocked, 35);
        assert_eq!(d7.trackers_blocked, 15);
        assert_eq!(d7.total_blocked, 50);
        assert_eq!(d7.peak_tabs, 11);
        assert_eq!(d7.daily.len(), 2);
        assert_eq!(d7.daily[0].day, day_3_ago);
        assert_eq!(d7.daily[1].day, day_today);
        assert_eq!(d7.top_visited_domains[0].domain, "mdn.dev");
        assert_eq!(d7.top_visited_domains[0].count, 14);
        assert_eq!(d7.top_blocked_domains[0].domain, "ads.example");

        // 30-day range adds day_15_ago.
        let d30 = s.query_stats(StatsRange::Days30).unwrap();
        assert_eq!(d30.days_in_range, 30);
        assert_eq!(d30.ads_blocked, 42);
        assert_eq!(d30.daily.len(), 3);
        assert_eq!(d30.daily[0].day, day_15_ago);

        // All range includes all 4 days.
        let all = s.query_stats(StatsRange::All).unwrap();
        assert_eq!(all.days_in_range, 4);
        assert_eq!(all.ads_blocked, 142);
        assert_eq!(all.page_visits, 76);
        assert_eq!(all.daily.len(), 4);
        assert_eq!(all.daily[0].day, day_60_ago);
        assert_eq!(s.totals().unwrap(), (all.total_blocked, all.memory_saved_bytes));
        assert!(all.memory_saved_bytes > 0);

        // Reset clears every stats table cleanly.
        s.reset_stats().unwrap();
        let after_reset = s.query_stats(StatsRange::All).unwrap();
        assert_eq!(after_reset.total_blocked, 0);
        assert_eq!(s.totals().unwrap(), (0, 0));
        assert_eq!(after_reset.page_visits, 0);
        assert!(after_reset.daily.is_empty());
        assert!(after_reset.top_blocked_domains.is_empty());
        assert!(after_reset.top_visited_domains.is_empty());
        assert!(after_reset.search_engines.is_empty());
        assert!(after_reset.download_categories.is_empty());
    }

    #[test]
    fn worker_handles_stats_jobs() {
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = mpsc::channel();
        let cache = favicons::shared_cache();
        let mut worker = spawn(
            dir.path().join("stats_worker.sqlite3"),
            cache,
            move |e| {
                let _ = tx.send(e);
            },
            |_, _| {},
        );
        let h = worker.handle.clone();
        h.send(Job::FlushStats(crate::stats::StatsDelta {
            day_key: crate::stats::current_day_key(),
            hour_bucket: 2,
            ads_blocked: 12,
            page_visits: 3,
            ..Default::default()
        }));
        h.send(Job::QueryStats { range: crate::stats::StatsRange::Today });
        let ev1 = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(matches!(ev1.answer, Answer::StatsLoaded(ref snap) if snap.ads_blocked == 12 && snap.page_visits == 3));

        h.send(Job::ResetStats);
        let ev2 = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(ev2.answer, Answer::StatsReset);

        h.send(Job::Query { tag: 99, query: Query::Stats { range: crate::stats::StatsRange::All } });
        let ev3 = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(ev3.tag, 99);
        assert!(matches!(ev3.answer, Answer::StatsLoaded(ref snap) if snap.total_blocked == 0));

        worker.shutdown();
    }
}
