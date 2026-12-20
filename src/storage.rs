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
//! history   (id, url UNIQUE, title, visit_count, last_visit)   idx last_visit
//! bookmarks (id, url UNIQUE, title, added_at, position)
//! zoom      (host PRIMARY KEY, level)
//! favicons  (origin PRIMARY KEY, key UNIQUE, mime, data BLOB, fetched_at)
//! downloads (id, url, path, file_name, state, received, total, started_at, finished_at)
//! ```

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::favicons::{self, FaviconCache, SharedFavicons};

pub const SCHEMA_VERSION: i32 = 2;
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

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    pub added_at: i64,
    pub favicon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub url: String,
    pub title: String,
    pub bookmarked: bool,
    pub favicon: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadState {
    InProgress,
    Completed,
    Failed,
    Cancelled,
}

impl DownloadState {
    fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "inProgress",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "inProgress" => Self::InProgress,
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

/// What to clear from "Clear browsing data".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClearSelection {
    pub history: bool,
    pub downloads: bool,
    pub zoom: bool,
    pub favicons: bool,
    pub bookmarks: bool,
    /// When set, only entries at or after this Unix timestamp are deleted.
    pub since: Option<i64>,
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
            let _ = std::fs::create_dir_all(dir);
        }
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> rusqlite::Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> rusqlite::Result<Self> {
        // WAL: readers never block the writer; NORMAL sync is safe with WAL.
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // Keep SQLite memory lean: file-backed temp tables, ~512 KB cache, no mmap.
        conn.pragma_update(None, "temp_store", "FILE")?;
        conn.pragma_update(None, "cache_size", -512)?;
        conn.pragma_update(None, "mmap_size", 0)?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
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
        Ok(())
    }

    /// Release unused SQLite heap buffers back to the allocator.
    pub fn shrink_memory(&self) {
        let _ = self.conn.execute_batch("PRAGMA shrink_memory;");
    }

    // ---------------------------------------------------------------- history

    pub fn record_visit(&self, url: &str, title: &str, at: i64) -> rusqlite::Result<()> {
        if !is_recordable(url) {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO history (url, title, visit_count, last_visit) VALUES (?1, ?2, 1, ?3)
             ON CONFLICT(url) DO UPDATE SET
                 visit_count = visit_count + 1,
                 last_visit = excluded.last_visit,
                 title = CASE WHEN excluded.title <> '' THEN excluded.title ELSE title END",
            params![url, title, at],
        )?;
        self.prune_history()
    }

    /// Titles usually arrive after the visit was recorded.
    pub fn set_title(&self, url: &str, title: &str) -> rusqlite::Result<()> {
        if title.is_empty() || !is_recordable(url) {
            return Ok(());
        }
        self.conn.execute("UPDATE history SET title = ?2 WHERE url = ?1", params![url, title])?;
        self.conn.execute("UPDATE bookmarks SET title = ?2 WHERE url = ?1 AND title = ''", params![url, title])?;
        Ok(())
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
        let mut stmt = self.conn.prepare_cached(
            "SELECT url, title, visit_count, last_visit FROM history
             WHERE ?1 = '' OR url LIKE ?2 ESCAPE '\\' OR title LIKE ?2 ESCAPE '\\'
             ORDER BY last_visit DESC LIMIT ?3 OFFSET ?4",
        )?;
        let q = query.trim();
        let rows = stmt.query_map(params![q, like_pattern(q), limit as i64, offset as i64], |r| {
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
        let mut stmt = self.conn.prepare_cached(
            "SELECT url, title, bm FROM (
                 SELECT h.url AS url, h.title AS title, (b.url IS NOT NULL) AS bm,
                        h.visit_count AS visits, h.last_visit AS recent
                   FROM history h LEFT JOIN bookmarks b ON b.url = h.url
                  WHERE h.url LIKE ?1 ESCAPE '\\' OR h.title LIKE ?1 ESCAPE '\\'
                 UNION ALL
                 SELECT b.url, b.title, 1, 0, b.added_at
                   FROM bookmarks b
                  WHERE (b.url LIKE ?1 ESCAPE '\\' OR b.title LIKE ?1 ESCAPE '\\')
                    AND NOT EXISTS (SELECT 1 FROM history h WHERE h.url = b.url))
             ORDER BY (url LIKE ?2 ESCAPE '\\' OR url LIKE ?3 ESCAPE '\\'
                       OR url LIKE ?4 ESCAPE '\\' OR url LIKE ?5 ESCAPE '\\') DESC,
                      bm DESC, visits DESC, recent DESC
             LIMIT ?6",
        )?;
        let rows = stmt.query_map(
            params![
                like_pattern(&q),
                host_prefix("https://"),
                host_prefix("https://www."),
                host_prefix("http://"),
                host_prefix("http://www."),
                limit as i64
            ],
            |r| Ok(Suggestion { url: r.get(0)?, title: r.get(1)?, bookmarked: r.get(2)?, favicon: None }),
        )?;
        let mut out = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let icons = self.all_favicon_keys()?;
        for s in &mut out {
            s.favicon = favicons::origin_of(&s.url).and_then(|o| icons.get(&o).cloned());
        }
        Ok(out)
    }

    // -------------------------------------------------------------- bookmarks

    pub fn add_bookmark(&self, url: &str, title: &str, at: i64) -> rusqlite::Result<bool> {
        let position: i64 =
            self.conn.query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM bookmarks", [], |r| r.get(0))?;
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO bookmarks (url, title, added_at, position) VALUES (?1, ?2, ?3, ?4)",
            params![url, title, at, position],
        )?;
        Ok(n > 0)
    }

    pub fn rename_bookmark(&self, url: &str, title: &str) -> rusqlite::Result<bool> {
        Ok(self.conn.execute("UPDATE bookmarks SET title = ?2 WHERE url = ?1", params![url, title])? > 0)
    }

    pub fn remove_bookmark(&self, url: &str) -> rusqlite::Result<bool> {
        Ok(self.conn.execute("DELETE FROM bookmarks WHERE url = ?1", params![url])? > 0)
    }

    pub fn is_bookmarked(&self, url: &str) -> rusqlite::Result<bool> {
        self.conn.query_row("SELECT EXISTS(SELECT 1 FROM bookmarks WHERE url = ?1)", params![url], |r| r.get(0))
    }

    /// In the user's order (oldest first), optionally filtered.
    pub fn bookmarks(&self, query: &str) -> rusqlite::Result<Vec<Bookmark>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT url, title, added_at FROM bookmarks
             WHERE ?1 = '' OR url LIKE ?2 ESCAPE '\\' OR title LIKE ?2 ESCAPE '\\'
             ORDER BY position ASC",
        )?;
        let q = query.trim();
        let rows = stmt.query_map(params![q, like_pattern(q)], |r| {
            Ok(Bookmark { url: r.get(0)?, title: r.get(1)?, added_at: r.get(2)?, favicon: None })
        })?;
        let mut out = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let icons = self.all_favicon_keys()?;
        for b in &mut out {
            b.favicon = favicons::origin_of(&b.url).and_then(|o| icons.get(&o).cloned());
        }
        Ok(out)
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

    /// Batch-import bookmarks inside one transaction, deduplicating by URL.
    /// Returns `(inserted, skipped)`.
    pub fn import_bookmarks_batch(&self, items: &[(String, String, i64)]) -> rusqlite::Result<(usize, usize)> {
        if items.is_empty() {
            return Ok((0, 0));
        }
        let mut inserted = 0usize;
        let mut skipped = 0usize;
        self.conn.execute_batch("BEGIN")?;
        let res = (|| -> rusqlite::Result<()> {
            let mut position: i64 =
                self.conn.query_row("SELECT COALESCE(MAX(position), 0) FROM bookmarks", [], |r| r.get(0))?;
            let mut stmt = self.conn.prepare_cached(
                "INSERT OR IGNORE INTO bookmarks (url, title, added_at, position) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (url, title, added_at) in items {
                if !is_recordable(url) {
                    skipped += 1;
                    continue;
                }
                position += 1;
                let n = stmt.execute(params![url, title, added_at, position])?;
                if n > 0 {
                    inserted += 1;
                } else {
                    skipped += 1;
                }
            }
            Ok(())
        })();
        match res {
            Ok(()) => {
                self.conn.execute_batch("COMMIT")?;
                Ok((inserted, skipped))
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    /// Batch-import history entries inside one transaction, preserving max visit counts and latest timestamps.
    pub fn import_history_batch(&self, items: &[(String, String, i64, i64)]) -> rusqlite::Result<usize> {
        if items.is_empty() {
            return Ok(0);
        }
        let mut imported = 0usize;
        self.conn.execute_batch("BEGIN")?;
        let res = (|| -> rusqlite::Result<()> {
            let mut stmt = self.conn.prepare_cached(
                "INSERT INTO history (url, title, visit_count, last_visit) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(url) DO UPDATE SET
                     visit_count = MAX(visit_count, excluded.visit_count),
                     last_visit = MAX(last_visit, excluded.last_visit),
                     title = CASE WHEN title = '' AND excluded.title <> '' THEN excluded.title ELSE title END",
            )?;
            for (url, title, visits, last_visit) in items {
                if !is_recordable(url) {
                    continue;
                }
                let visits = (*visits).max(1);
                stmt.execute(params![url, title, visits, last_visit])?;
                imported += 1;
            }
            self.prune_history()?;
            Ok(())
        })();
        match res {
            Ok(()) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(imported)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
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

    /// Downloads that were running when the browser last closed can never
    /// finish; show them as interrupted.
    pub fn fail_unfinished_downloads(&self, at: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE downloads SET state = 'failed', finished_at = ?1 WHERE state = 'inProgress'",
            params![at],
        )?;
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
                }
            }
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
            self.conn.execute("DELETE FROM bookmarks", [])?;
        }
        // Give the space back and keep the WAL from growing.
        self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA shrink_memory;")?;
        Ok(())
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
    },
    IsBookmarked {
        url: String,
    },
    Downloads {
        limit: usize,
    },
    ZoomLevels,
    /// Favicon keys for these origins (tabs restored from the session).
    FaviconKeys {
        origins: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Answer {
    History {
        text: String,
        offset: usize,
        entries: Vec<HistoryEntry>,
    },
    Bookmarks(Vec<Bookmark>),
    Suggest {
        text: String,
        items: Vec<Suggestion>,
    },
    Bookmarked {
        url: String,
        bookmarked: bool,
    },
    Downloads(Vec<DownloadRecord>),
    ZoomLevels(Vec<(String, f64)>),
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
    /// Batch import finished.
    Imported {
        bookmarks_imported: usize,
        bookmarks_skipped: usize,
        history_imported: usize,
    },
    Cleared,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StorageEvent {
    pub tag: Tag,
    pub answer: Answer,
}

type FaviconResponder = Box<dyn FnOnce(Option<(String, Vec<u8>)>) + Send>;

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
    RenameBookmark {
        url: String,
        title: String,
    },
    RemoveBookmark {
        url: String,
    },
    SetZoom {
        host: String,
        level: f64,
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
    /// Batch import from another browser or Netscape HTML.
    ImportBatch {
        tag: Tag,
        bookmarks: Vec<(String, String, i64)>,
        history: Vec<(String, String, i64, i64)>,
    },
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
            let store = match Store::open(&path) {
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
    store: Option<Store>,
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
        let Some(store) = store.as_ref() else { continue };
        if let Err(e) = handle(store, job, cache, sink, fetch) {
            tracing::warn!("storage error: {e}");
        }
    }
}

fn handle(
    store: &Store,
    job: Job,
    cache: &SharedFavicons,
    sink: &dyn Fn(StorageEvent),
    fetch: &dyn Fn(String, String),
) -> rusqlite::Result<()> {
    let now = unix_now();
    match job {
        Job::RecordVisit { url, title } => store.record_visit(&url, &title, now)?,
        Job::SetTitle { url, title } => store.set_title(&url, &title)?,
        Job::DeleteHistory { url } => store.delete_history_url(&url)?,
        Job::Query { tag, query } => {
            let answer = match query {
                Query::History { text, limit, offset } => {
                    let entries = store.history(&text, limit, offset)?;
                    Answer::History { text, offset, entries }
                }
                Query::Bookmarks { text } => Answer::Bookmarks(store.bookmarks(&text)?),
                Query::Suggest { text, limit } => {
                    let items = store.suggest(&text, limit)?;
                    Answer::Suggest { text, items }
                }
                Query::IsBookmarked { url } => {
                    let bookmarked = store.is_bookmarked(&url)?;
                    Answer::Bookmarked { url, bookmarked }
                }
                Query::Downloads { limit } => Answer::Downloads(store.downloads(limit)?),
                Query::ZoomLevels => Answer::ZoomLevels(store.zoom_levels()?),
                Query::FaviconKeys { origins } => {
                    let mut out = Vec::new();
                    for o in origins {
                        if let Some(k) = store.favicon_key(&o)? {
                            out.push((o, k));
                        }
                    }
                    Answer::FaviconKeys(out)
                }
            };
            sink(StorageEvent { tag, answer });
        }
        Job::AddBookmark { url, title } => {
            store.add_bookmark(&url, &title, now)?;
            sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
        }
        Job::RenameBookmark { url, title } => {
            store.rename_bookmark(&url, &title)?;
            sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
        }
        Job::RemoveBookmark { url } => {
            store.remove_bookmark(&url)?;
            sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
        }
        Job::SetZoom { host, level } => store.set_zoom(&host, level)?,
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
            store.clear(what)?;
            if what.favicons
                && let Ok(mut c) = cache.lock()
            {
                *c = FaviconCache::default();
            }
            if what.bookmarks {
                sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
            }
            sink(StorageEvent { tag, answer: Answer::Cleared });
        }
        Job::ImportBatch { tag, bookmarks, history } => {
            let (bm_in, bm_skip) = store.import_bookmarks_batch(&bookmarks)?;
            let hist_in = store.import_history_batch(&history)?;
            if bm_in > 0 {
                sink(StorageEvent { tag: 0, answer: Answer::BookmarksChanged });
            }
            store.shrink_memory();
            sink(StorageEvent {
                tag,
                answer: Answer::Imported {
                    bookmarks_imported: bm_in,
                    bookmarks_skipped: bm_skip,
                    history_imported: hist_in,
                },
            });
        }
        Job::LoadFavicon { .. } | Job::SaveFile { .. } | Job::Shutdown => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Store {
        Store::open_in_memory().unwrap()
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
        s.suggest("warm", 6).unwrap();
        let t = std::time::Instant::now();
        let items = s.suggest("site123", 6).unwrap();
        let elapsed = t.elapsed();
        assert_eq!(items.len(), 6);
        // Generous bound for debug builds on slow CI; release is ~1-3 ms.
        assert!(elapsed.as_millis() < 250, "suggest took {elapsed:?}");
    }

    #[test]
    fn bookmarks_add_rename_remove_and_search() {
        let s = store();
        assert!(s.add_bookmark("https://a.com/", "A", 1).unwrap());
        assert!(!s.add_bookmark("https://a.com/", "A again", 2).unwrap(), "no duplicates");
        assert!(s.add_bookmark("https://b.com/", "", 3).unwrap());
        s.set_title("https://b.com/", "Bee").unwrap();
        assert!(s.rename_bookmark("https://a.com/", "Alpha").unwrap());
        let all = s.bookmarks("").unwrap();
        assert_eq!(all.iter().map(|b| b.title.as_str()).collect::<Vec<_>>(), vec!["Alpha", "Bee"]);
        assert_eq!(s.bookmarks("bee").unwrap().len(), 1);
        assert!(s.is_bookmarked("https://a.com/").unwrap());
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
        let id2 = s.add_download("https://a.com/g.zip", "/tmp/g.zip", "g.zip", 30).unwrap();
        s.fail_unfinished_downloads(40).unwrap();
        assert_eq!(s.downloads(10).unwrap()[0].state, DownloadState::Failed);
        s.remove_download(id2).unwrap();
        assert_eq!(s.downloads(10).unwrap().len(), 1);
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
        worker.shutdown();
        assert_eq!(std::fs::read(&file).unwrap(), b"{}", "pending writes are flushed on shutdown");
    }
}
