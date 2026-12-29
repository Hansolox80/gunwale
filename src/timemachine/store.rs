//! The file of the Time Machine (`timemachine.sqlite3`), made like a repository of Git: every text,
//! style sheet and picture is kept once, under the hash of its content, and a snapshot only names
//! what it is made of. Used by the worker of [`super::library`] alone.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt::Write as _;
use std::path::Path;

use aes_gcm::aead::OsRng;
use aes_gcm::aead::rand_core::RngCore;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::diff::{self, Change};
use super::live::{Listed, LiveFile, MOST_EDITED, Place, Role, Served, key_of};
use super::page::{Block, Hash, Image, Link, Page, hash_of, hex};
use crate::config::Session;

/// Not more than this is read of one text in the file: it can't be larger, unless the file is damaged.
const MOST_UNPACKED: usize = 32 * 1024 * 1024;
/// Sessions that were saved by themselves. The oldest go first.
const MOST_SESSIONS: usize = 200;
const PACKING: u8 = 6;

/// Why a snapshot exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Auto,
    Manual,
    Watched,
}

impl Kind {
    fn number(self) -> i64 {
        match self {
            Self::Auto => 0,
            Self::Manual => 1,
            Self::Watched => 2,
        }
    }

    fn of(number: i64) -> Self {
        match number {
            1 => Self::Manual,
            2 => Self::Watched,
            _ => Self::Auto,
        }
    }
}

/// How a snapshot differs from the one before it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Delta {
    pub added: usize,
    pub removed: usize,
    pub links_added: usize,
    pub links_removed: usize,
    pub images_added: usize,
    pub images_removed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub id: i64,
    /// Of everything in it, as 64 digits. The first six are its name on the screen.
    pub hash: String,
    pub page: i64,
    pub domain: String,
    pub url: String,
    pub title: String,
    pub taken_at: i64,
    /// The page was still the same then.
    pub seen_at: i64,
    pub kind: Kind,
    pub note: String,
    pub pinned: bool,
    /// `None` for the first one of a page.
    pub delta: Option<Delta>,
    /// Bytes on the disk of all its parts, before packing, and how many of them were new.
    pub size: i64,
    pub raw: i64,
    pub fresh: i64,
    pub lines: i64,
    pub links: i64,
    pub images: i64,
    pub width: i64,
    /// It was saved with its scripts.
    pub live: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Domain {
    pub name: String,
    pub snapshots: i64,
    pub pages: i64,
    pub last_at: i64,
    /// One of its pages, for the icon.
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedPage {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub snapshots: i64,
    pub last_at: i64,
}

/// A page whose saved text holds what was searched for.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    #[serde(flatten)]
    pub snapshot: Snapshot,
    /// The words around it. Empty when the title or the address was enough.
    pub around: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Usage {
    /// Bytes of the file that are in use.
    pub used: i64,
    pub snapshots: i64,
    pub pinned: i64,
    pub pages: i64,
    pub sessions: i64,
    /// What the snapshots would take if each had its own copy of everything.
    pub alone: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedSession {
    pub id: i64,
    pub hash: String,
    pub saved_at: i64,
    /// Saved by the person, not by itself.
    pub manual: bool,
    pub name: String,
    pub pinned: bool,
    pub tabs: i64,
    pub groups: i64,
    pub windows: i64,
    /// Against the session before. `None` for the first one.
    pub opened: Option<i64>,
    pub closed: Option<i64>,
    pub size: i64,
}

pub enum Saved {
    New(Snapshot),
    /// Nothing changed since this one.
    Same(Snapshot),
}

/// What a snapshot is made from.
pub struct Commit<'a> {
    pub url: &'a str,
    pub domain: &'a str,
    pub title: &'a str,
    pub kind: Kind,
    pub now: i64,
    pub content: Hash,
    pub width: i64,
    pub page: &'a Page,
    /// Its scripts come with it.
    pub scripts: bool,
}

pub struct Store {
    conn: Connection,
}

type Answer<T> = rusqlite::Result<T>;

const SNAPSHOT: &str = "SELECT s.id, s.hash, s.page, p.domain, p.url, s.title, s.taken_at, s.seen_at, s.kind, s.note, s.pinned,
    s.added, s.removed, s.links_added, s.links_removed, s.images_added, s.images_removed, s.size, s.raw, s.fresh, s.lines, s.links,
    s.images, s.width, EXISTS(SELECT 1 FROM live WHERE snapshot = s.id) FROM snapshots s JOIN pages p ON p.id = s.page";
const SESSION: &str = "SELECT id, hash, saved_at, manual, name, pinned, tabs, groups, windows, opened, closed, length(data) FROM sessions";

fn snapshot_of(row: &Row) -> Answer<Snapshot> {
    let hash: Vec<u8> = row.get(1)?;
    let count = |i| Ok::<_, rusqlite::Error>(row.get::<_, Option<i64>>(i)?.unwrap_or(0).max(0) as usize);
    let delta = match row.get::<_, Option<i64>>(11)? {
        None => None,
        Some(_) => Some(Delta {
            added: count(11)?,
            removed: count(12)?,
            links_added: count(13)?,
            links_removed: count(14)?,
            images_added: count(15)?,
            images_removed: count(16)?,
        }),
    };
    Ok(Snapshot {
        id: row.get(0)?,
        hash: hex(&hash),
        page: row.get(2)?,
        domain: row.get(3)?,
        url: row.get(4)?,
        title: row.get(5)?,
        taken_at: row.get(6)?,
        seen_at: row.get(7)?,
        kind: Kind::of(row.get(8)?),
        note: row.get(9)?,
        pinned: row.get(10)?,
        delta,
        size: row.get(17)?,
        raw: row.get(18)?,
        fresh: row.get(19)?,
        lines: row.get(20)?,
        links: row.get(21)?,
        images: row.get(22)?,
        width: row.get(23)?,
        live: row.get(24)?,
    })
}

fn session_of(row: &Row) -> Answer<SavedSession> {
    let hash: Vec<u8> = row.get(1)?;
    Ok(SavedSession {
        id: row.get(0)?,
        hash: hex(&hash),
        saved_at: row.get(2)?,
        manual: row.get(3)?,
        name: row.get(4)?,
        pinned: row.get(5)?,
        tabs: row.get(6)?,
        groups: row.get(7)?,
        windows: row.get(8)?,
        opened: row.get(9)?,
        closed: row.get(10)?,
        size: row.get(11)?,
    })
}

impl Store {
    pub fn open(path: &Path) -> Answer<Self> {
        if let Some(dir) = path.parent() {
            let _ = crate::owner_only::create_dir(dir);
        }
        let _ = crate::owner_only::prepare_file(path);
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Answer<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Answer<Self> {
        // Only works before the first table: the file gives back what snapshots leave behind.
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        // One thread reads and writes: a log next to the file would only write everything twice.
        conn.pragma_update(None, "journal_mode", "DELETE")?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "temp_store", "FILE")?;
        conn.pragma_update(None, "cache_size", -512)?;
        conn.pragma_update(None, "mmap_size", 0)?;
        conn.pragma_update(None, "secure_delete", "ON")?;
        conn.execute_batch(
            "BEGIN;
            CREATE TABLE IF NOT EXISTS blobs(id INTEGER PRIMARY KEY, hash BLOB NOT NULL UNIQUE, mime TEXT NOT NULL,
                raw INTEGER NOT NULL, packed INTEGER NOT NULL, data BLOB NOT NULL);
            CREATE TABLE IF NOT EXISTS pages(id INTEGER PRIMARY KEY, domain TEXT NOT NULL, url TEXT NOT NULL UNIQUE, title TEXT NOT NULL);
            CREATE INDEX IF NOT EXISTS pages_domain ON pages(domain);
            CREATE TABLE IF NOT EXISTS snapshots(id INTEGER PRIMARY KEY, hash BLOB NOT NULL,
                page INTEGER NOT NULL REFERENCES pages(id) ON DELETE CASCADE, title TEXT NOT NULL,
                taken_at INTEGER NOT NULL, seen_at INTEGER NOT NULL, used_at INTEGER NOT NULL, kind INTEGER NOT NULL,
                note TEXT NOT NULL DEFAULT '', pinned INTEGER NOT NULL DEFAULT 0, content BLOB NOT NULL,
                html INTEGER NOT NULL REFERENCES blobs(id), body INTEGER NOT NULL REFERENCES blobs(id),
                link_list INTEGER NOT NULL REFERENCES blobs(id), image_list INTEGER NOT NULL REFERENCES blobs(id),
                added INTEGER, removed INTEGER, links_added INTEGER, links_removed INTEGER, images_added INTEGER, images_removed INTEGER,
                size INTEGER NOT NULL, raw INTEGER NOT NULL, fresh INTEGER NOT NULL,
                lines INTEGER NOT NULL, links INTEGER NOT NULL, images INTEGER NOT NULL, width INTEGER NOT NULL);
            CREATE INDEX IF NOT EXISTS snapshots_page ON snapshots(page, taken_at);
            CREATE INDEX IF NOT EXISTS snapshots_used ON snapshots(pinned, used_at);
            CREATE TABLE IF NOT EXISTS uses(snapshot INTEGER NOT NULL REFERENCES snapshots(id) ON DELETE CASCADE,
                blob INTEGER NOT NULL REFERENCES blobs(id), PRIMARY KEY(snapshot, blob)) WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS uses_blob ON uses(blob);
            CREATE INDEX IF NOT EXISTS snapshots_hash ON snapshots(hash);
            CREATE TABLE IF NOT EXISTS live(snapshot INTEGER NOT NULL REFERENCES snapshots(id) ON DELETE CASCADE,
                n INTEGER NOT NULL, key BLOB NOT NULL, url TEXT NOT NULL, role INTEGER NOT NULL,
                blob INTEGER NOT NULL REFERENCES blobs(id), edited BLOB, PRIMARY KEY(snapshot, n)) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS sessions(id INTEGER PRIMARY KEY, hash BLOB NOT NULL, saved_at INTEGER NOT NULL,
                manual INTEGER NOT NULL, name TEXT NOT NULL DEFAULT '', pinned INTEGER NOT NULL DEFAULT 0, content BLOB NOT NULL,
                tabs INTEGER NOT NULL, groups INTEGER NOT NULL, windows INTEGER NOT NULL, opened INTEGER, closed INTEGER,
                data BLOB NOT NULL);
            CREATE INDEX IF NOT EXISTS sessions_time ON sessions(saved_at);
            PRAGMA user_version = 1;
            COMMIT;",
        )?;
        Ok(Self { conn })
    }

    // --- Snapshots of pages ---------------------------------------------------------------------

    /// When this page was last looked at, for the wait between two snapshots.
    pub fn last_seen(&self, url: &str) -> Answer<Option<i64>> {
        self.conn
            .query_row(
                "SELECT MAX(s.seen_at) FROM snapshots s JOIN pages p ON p.id = s.page WHERE p.url = ?1",
                [url],
                |row| row.get(0),
            )
            .optional()
            .map(Option::flatten)
    }

    /// The newest snapshot when its content is this one. It is written down that the page was still
    /// the same at `now`; nothing else is.
    pub fn unchanged(&mut self, url: &str, content: &Hash, now: i64) -> Answer<Option<Snapshot>> {
        let sql = format!("{SNAPSHOT} WHERE p.url = ?1 ORDER BY s.taken_at DESC, s.id DESC LIMIT 1");
        let Some(last) = self.conn.query_row(&sql, [url], snapshot_of).optional()? else { return Ok(None) };
        let same = self
            .conn
            .execute("UPDATE snapshots SET seen_at = MAX(seen_at, ?1) WHERE id = ?2 AND content = ?3", params![now, last.id, content])?;
        Ok((same > 0).then_some(Snapshot { seen_at: now.max(last.seen_at), ..last }))
    }

    pub fn save(&mut self, commit: &Commit) -> Answer<Saved> {
        // Scripts of today don't go into a snapshot of another day: clearing the last hour would leave them.
        if let Some(same) = self.unchanged(commit.url, &commit.content, commit.now)?.filter(|same| same.live || !commit.scripts) {
            return Ok(Saved::Same(same));
        }
        let page = commit.page;
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO pages(domain, url, title) VALUES(?1, ?2, ?3) ON CONFLICT(url) DO UPDATE SET title = excluded.title",
            params![commit.domain, commit.url, commit.title],
        )?;
        let id: i64 = tx.query_row("SELECT id FROM pages WHERE url = ?1", [commit.url], |row| row.get(0))?;
        let before: Option<(i64, Vec<u8>)> = tx
            .query_row("SELECT id, hash FROM snapshots WHERE page = ?1 ORDER BY taken_at DESC, id DESC LIMIT 1", [id], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .optional()?;
        let delta = match &before {
            Some((before, _)) => Some(delta_from(&tx, *before, page)?),
            None => None,
        };
        let mut hash = Sha256::new();
        hash.update(commit.url.as_bytes());
        hash.update(commit.now.to_le_bytes());
        hash.update(commit.content);
        hash.update(before.map(|(_, hash)| hash).unwrap_or_default());
        // A page that runs with its scripts must not work out the name of another one, and with it its files.
        let mut unknown = [0; 16];
        OsRng.fill_bytes(&mut unknown);
        hash.update(unknown);
        let hash: Hash = hash.finalize().into();

        let mut used = Vec::with_capacity(page.files.len() + 4);
        for file in &page.files {
            used.push(keep(&tx, &file.hash, file.mime, &file.bytes)?);
        }
        let parts = [write_blocks(&page.blocks), write_links(&page.links), write_images(&page.images)];
        let html = keep(&tx, &hash_of(page.html.as_bytes()), "text/html", page.html.as_bytes())?;
        let mut lists = [0; 3];
        for (at, part) in lists.iter_mut().zip(&parts) {
            let blob = keep(&tx, &hash_of(part.as_bytes()), "text/plain", part.as_bytes())?;
            *at = blob.id;
            used.push(blob);
        }
        let html_id = html.id;
        used.push(html);
        used.sort_unstable_by_key(|blob| (blob.id, !blob.new));
        used.dedup_by_key(|blob| blob.id);
        let sum = |of: fn(&Kept) -> i64| used.iter().map(of).sum::<i64>();
        let numbers = delta.map(|d| {
            [d.added, d.removed, d.links_added, d.links_removed, d.images_added, d.images_removed].map(|n| n as i64)
        });
        let number = |i: usize| numbers.map(|n| n[i]);
        tx.execute(
            "INSERT INTO snapshots(hash, page, title, taken_at, seen_at, used_at, kind, content, html, body, link_list, image_list,
                added, removed, links_added, links_removed, images_added, images_removed, size, raw, fresh, lines, links, images, width)
             VALUES(?1, ?2, ?3, ?4, ?4, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
            params![
                hash,
                id,
                commit.title,
                commit.now,
                commit.kind.number(),
                commit.content,
                html_id,
                lists[0],
                lists[1],
                lists[2],
                number(0),
                number(1),
                number(2),
                number(3),
                number(4),
                number(5),
                sum(|b| b.size),
                sum(|b| b.raw),
                sum(|b| if b.new { b.size } else { 0 }),
                page.blocks.len() as i64,
                page.links.len() as i64,
                page.images.len() as i64,
                commit.width,
            ],
        )?;
        let snapshot = tx.last_insert_rowid();
        {
            let mut use_blob = tx.prepare("INSERT INTO uses(snapshot, blob) VALUES(?1, ?2)")?;
            for blob in &used {
                use_blob.execute([snapshot, blob.id])?;
            }
        }
        tx.commit()?;
        self.snapshot(snapshot).map(Saved::New)
    }

    /// The files of a page that was saved with its scripts, next to its snapshot. They are there once: what
    /// the person edited is never written over.
    pub fn keep_live(&mut self, id: i64, files: &[LiveFile]) -> Answer<Snapshot> {
        let before = self.snapshot(id)?;
        if before.live || files.is_empty() {
            return Ok(before);
        }
        let tx = self.conn.transaction()?;
        let (mut size, mut raw, mut fresh) = (0, 0, 0);
        for (n, file) in files.iter().enumerate() {
            let Some(key) = key_of(&file.url) else { continue };
            let blob = keep(&tx, &hash_of(&file.bytes), file.mime, &file.bytes)?;
            // Named in `uses` like every other part, so an older version drops it with its snapshot too.
            if tx.execute("INSERT OR IGNORE INTO uses(snapshot, blob) VALUES(?1, ?2)", [id, blob.id])? > 0 {
                size += blob.size;
                raw += blob.raw;
                fresh += if blob.new { blob.size } else { 0 };
            }
            tx.execute(
                "INSERT INTO live(snapshot, n, key, url, role, blob) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                params![id, n as i64, key, super::address::clean(&file.url), file.role.number(), blob.id],
            )?;
        }
        tx.execute(
            "UPDATE snapshots SET size = size + ?1, raw = raw + ?2, fresh = fresh + ?3 WHERE id = ?4",
            [size, raw, fresh, id],
        )?;
        tx.commit()?;
        self.snapshot(id)
    }

    /// The files of a page that was saved with its scripts, the page itself first.
    pub fn live_files(&self, id: i64) -> Answer<Vec<Listed>> {
        let mut found = self.conn.prepare(
            "SELECT l.n, l.url, l.role, b.raw, l.edited IS NOT NULL FROM live l JOIN blobs b ON b.id = l.blob WHERE l.snapshot = ?1 ORDER BY l.n",
        )?;
        let file = |row: &Row| {
            let (n, url, size, edited) = (row.get(0)?, row.get(1)?, row.get(3)?, row.get(4)?);
            Ok(Role::of(row.get(2)?).map(|role| Listed { n, url, role, size, edited }))
        };
        found.query_map([id], file)?.filter_map(Answer::transpose).collect()
    }

    /// A text of it as it is now. `None` for a picture, or when it is too long to be edited.
    pub fn live_text(&self, id: i64, n: i64) -> Answer<Option<String>> {
        let found = self.live_file("l.snapshot = ?1 AND l.n = ?2", params![id, n])?;
        let text = found.filter(|file| file.role.is_text() && file.bytes.len() <= MOST_EDITED);
        Ok(text.map(|file| String::from_utf8_lossy(&file.bytes).into_owned()))
    }

    /// Write what the person made of a text, or go back to the one that was saved. False when it can't be.
    pub fn edit_live(&self, id: i64, n: i64, text: Option<&str>) -> Answer<bool> {
        if text.is_some_and(|text| text.len() > MOST_EDITED) || self.live_text(id, n)?.is_none() {
            return Ok(false);
        }
        let edited = text.map(|text| pack(text.as_bytes()));
        Ok(self.conn.execute("UPDATE live SET edited = ?1 WHERE snapshot = ?2 AND n = ?3", params![edited, id, n])? > 0)
    }

    /// The file that a running page asks for. Only one of its own snapshot.
    pub fn live_at(&self, place: &Place) -> Answer<Option<Served>> {
        self.live_file("s.hash = ?1 AND l.key = ?2", params![place.snapshot, place.key()])
    }

    fn live_file(&self, which: &str, values: impl rusqlite::Params) -> Answer<Option<Served>> {
        let sql = format!(
            "SELECT l.role, b.mime, b.packed, b.data, l.edited FROM snapshots s JOIN live l ON l.snapshot = s.id
             JOIN blobs b ON b.id = l.blob WHERE {which}"
        );
        let file = |row: &Row| {
            let Some(role) = Role::of(row.get(0)?) else { return Ok(None) };
            let bytes = match row.get(4)? {
                Some(edited) => unpacked(true, edited),
                None => unpacked(row.get(2)?, row.get(3)?),
            };
            Ok(Some(Served { role, mime: row.get(1)?, bytes }))
        };
        self.conn.query_row(&sql, values, file).optional().map(Option::flatten)
    }

    pub fn snapshot(&self, id: i64) -> Answer<Snapshot> {
        self.conn.query_row(&format!("{SNAPSHOT} WHERE s.id = ?1"), [id], snapshot_of)
    }

    /// Whether snapshots of this page exist, and the newest ones.
    pub fn of_page(&self, url: &str, most: usize) -> Answer<(i64, Vec<Snapshot>)> {
        let count = self.conn.query_row(
            "SELECT COUNT(*) FROM snapshots s JOIN pages p ON p.id = s.page WHERE p.url = ?1",
            [url],
            |row| row.get(0),
        )?;
        let sql = format!("{SNAPSHOT} WHERE p.url = ?1 ORDER BY s.taken_at DESC, s.id DESC LIMIT ?2");
        Ok((count, self.list(&sql, params![url, most as i64])?))
    }

    fn list(&self, sql: &str, values: impl rusqlite::Params) -> Answer<Vec<Snapshot>> {
        self.conn.prepare(sql)?.query_map(values, snapshot_of)?.collect()
    }

    pub fn domains(&self) -> Answer<Vec<Domain>> {
        let mut found = self.conn.prepare(
            "SELECT p.domain, COUNT(s.id), COUNT(DISTINCT p.id), MAX(s.taken_at), p.url FROM pages p JOIN snapshots s ON s.page = p.id
             GROUP BY p.domain ORDER BY MAX(s.taken_at) DESC",
        )?;
        let domain = |row: &Row| {
            Ok(Domain { name: row.get(0)?, snapshots: row.get(1)?, pages: row.get(2)?, last_at: row.get(3)?, url: row.get(4)? })
        };
        found.query_map([], domain)?.collect()
    }

    pub fn pages(&self, domain: &str) -> Answer<Vec<SavedPage>> {
        let mut found = self.conn.prepare(
            "SELECT p.id, p.url, p.title, COUNT(s.id), MAX(s.taken_at) FROM pages p JOIN snapshots s ON s.page = p.id
             WHERE p.domain = ?1 GROUP BY p.id ORDER BY MAX(s.taken_at) DESC",
        )?;
        let page = |row: &Row| {
            Ok(SavedPage { id: row.get(0)?, url: row.get(1)?, title: row.get(2)?, snapshots: row.get(3)?, last_at: row.get(4)? })
        };
        found.query_map([domain], page)?.collect()
    }

    /// The newest snapshots of a domain, or of one of its pages, the oldest of them first.
    pub fn timeline(&self, domain: &str, page: Option<i64>, most: usize) -> Answer<Vec<Snapshot>> {
        let sql = format!(
            "{SNAPSHOT} WHERE p.domain = ?1 AND (?2 IS NULL OR p.id = ?2) ORDER BY s.taken_at DESC, s.id DESC LIMIT ?3"
        );
        let mut found = self.list(&sql, params![domain, page, most as i64])?;
        found.reverse();
        Ok(found)
    }

    /// The snapshot of the same page before this one.
    pub fn before(&self, id: i64) -> Answer<Option<Snapshot>> {
        let sql = format!(
            "{SNAPSHOT} WHERE s.page = (SELECT page FROM snapshots WHERE id = ?1) AND s.id < ?1 ORDER BY s.id DESC LIMIT 1"
        );
        self.conn.query_row(&sql, [id], snapshot_of).optional()
    }

    /// Someone looks at it: it is not the first to go when the space is full.
    pub fn used(&self, id: i64, now: i64) -> Answer<()> {
        // Once a day is enough to know, and writes nothing while someone looks around.
        self.conn.execute("UPDATE snapshots SET used_at = ?1 WHERE id = ?2 AND used_at < ?1 - 86400", [now, id]).map(drop)
    }

    pub fn pin(&self, id: i64, pinned: bool) -> Answer<()> {
        self.conn.execute("UPDATE snapshots SET pinned = ?1 WHERE id = ?2", params![pinned, id]).map(drop)
    }

    pub fn note(&self, id: i64, note: &str) -> Answer<()> {
        self.conn.execute("UPDATE snapshots SET note = ?1 WHERE id = ?2", params![note, id]).map(drop)
    }

    pub fn delete(&mut self, id: i64) -> Answer<()> {
        self.conn.execute("DELETE FROM snapshots WHERE id = ?1", [id])?;
        self.sweep()
    }

    pub fn delete_domain(&mut self, domain: &str) -> Answer<()> {
        self.conn.execute("DELETE FROM pages WHERE domain = ?1", [domain])?;
        self.sweep()
    }

    pub fn delete_page(&mut self, page: i64) -> Answer<()> {
        self.conn.execute("DELETE FROM pages WHERE id = ?1", [page])?;
        self.sweep()
    }

    /// Everything that isn't pinned.
    pub fn delete_unpinned(&mut self) -> Answer<()> {
        self.conn.execute("DELETE FROM snapshots WHERE pinned = 0", [])?;
        self.sweep()
    }

    /// Snapshots and sessions from this moment on, pinned or not.
    pub fn delete_since(&mut self, since: i64) -> Answer<()> {
        self.conn.execute("DELETE FROM snapshots WHERE taken_at >= ?1", [since])?;
        // Seen in that time: it says that the person was there.
        self.conn.execute("UPDATE snapshots SET seen_at = taken_at WHERE seen_at >= ?1", [since])?;
        self.conn.execute("DELETE FROM sessions WHERE saved_at >= ?1", [since])?;
        self.sweep()
    }

    /// Drop what no snapshot names any more, and give the space back to the disk.
    fn sweep(&mut self) -> Answer<()> {
        self.conn.execute_batch(
            "BEGIN;
             DELETE FROM pages WHERE NOT EXISTS (SELECT 1 FROM snapshots WHERE page = pages.id);
             DELETE FROM blobs WHERE NOT EXISTS (SELECT 1 FROM uses WHERE blob = blobs.id);
             COMMIT;",
        )?;
        self.conn.prepare("PRAGMA incremental_vacuum")?.query([])?.next().map(drop)
    }

    pub fn used_bytes(&self) -> Answer<i64> {
        let ask = |what: &str| self.conn.query_row(&format!("PRAGMA {what}"), [], |row| row.get::<_, i64>(0));
        Ok((ask("page_count")? - ask("freelist_count")?) * ask("page_size")?)
    }

    /// Make room: the snapshots that nobody pinned or looked at for the longest time go, until the file
    /// is under the limit. `newest` stays, whatever it takes. Returns how many went.
    pub fn keep_under(&mut self, limit: i64, newest: Option<i64>) -> Answer<usize> {
        let mut gone = 0;
        while self.used_bytes()? > limit {
            // More than one at a time: the space of each is only known when it is gone.
            let over = self.used_bytes()? - limit * 95 / 100;
            let mut oldest = self
                .conn
                .prepare("SELECT id, MAX(fresh, 4096) FROM snapshots WHERE pinned = 0 AND id IS NOT ?1 ORDER BY used_at, id LIMIT 200")?;
            let mut found = Vec::new();
            let mut sum = 0;
            let mut rows = oldest.query([newest])?;
            while sum < over
                && let Some(row) = rows.next()?
            {
                found.push(row.get::<_, i64>(0)?);
                sum += row.get::<_, i64>(1)?;
            }
            drop(rows);
            drop(oldest);
            if found.is_empty() {
                break;
            }
            let tx = self.conn.transaction()?;
            for id in &found {
                tx.execute("DELETE FROM snapshots WHERE id = ?1", [id])?;
            }
            tx.commit()?;
            gone += found.len();
            self.sweep()?;
        }
        Ok(gone)
    }

    pub fn usage(&self) -> Answer<Usage> {
        let used = self.used_bytes()?;
        self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(pinned), 0), COUNT(DISTINCT page), COALESCE(SUM(size), 0), (SELECT COUNT(*) FROM sessions) FROM snapshots",
            [],
            |row| {
                Ok(Usage {
                    used,
                    snapshots: row.get(0)?,
                    pinned: row.get(1)?,
                    pages: row.get(2)?,
                    alone: row.get(3)?,
                    sessions: row.get(4)?,
                })
            },
        )
    }

    // --- What is in a snapshot ------------------------------------------------------------------

    pub fn html(&self, id: i64) -> Answer<String> {
        self.part(id, "html")
    }

    pub fn blocks(&self, id: i64) -> Answer<Vec<Block>> {
        self.part(id, "body").map(|text| read_blocks(&text))
    }

    pub fn links(&self, id: i64) -> Answer<Vec<Link>> {
        self.part(id, "link_list").map(|text| read_links(&text))
    }

    pub fn images(&self, id: i64) -> Answer<Vec<Image>> {
        self.part(id, "image_list").map(|text| read_images(&text))
    }

    fn part(&self, id: i64, column: &str) -> Answer<String> {
        part_of(&self.conn, id, column)
    }

    /// What a saved file takes, before it was packed.
    pub fn file_size(&self, hash: &Hash) -> Answer<Option<i64>> {
        self.conn.query_row("SELECT raw FROM blobs WHERE hash = ?1", [hash], |row| row.get(0)).optional()
    }

    /// A file by the hash of its content, with its type.
    pub fn file(&self, hash: &[u8]) -> Answer<Option<(String, Vec<u8>)>> {
        self.conn
            .query_row("SELECT mime, packed, data FROM blobs WHERE hash = ?1", [hash], |row| {
                Ok((row.get(0)?, unpacked(row.get(1)?, row.get(2)?)))
            })
            .optional()
    }

    /// The same, but only when it belongs to this snapshot.
    pub fn file_of(&self, id: i64, hash: &[u8]) -> Answer<Option<(String, Vec<u8>)>> {
        self.conn
            .query_row(
                "SELECT mime, packed, data FROM blobs JOIN uses ON uses.blob = blobs.id WHERE hash = ?1 AND uses.snapshot = ?2",
                params![hash, id],
                |row| Ok((row.get(0)?, unpacked(row.get(1)?, row.get(2)?))),
            )
            .optional()
    }

    /// Pages whose address, title, note or saved text holds `query`, the newest of each. Text is only
    /// looked through until `enough` says so.
    pub fn search(&self, query: &str, most: usize, enough: &dyn Fn() -> bool) -> Answer<Vec<Found>> {
        let wanted = folded(query.trim());
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let mut out: Vec<Found> = Vec::new();
        let mut found = std::collections::HashSet::new();
        let sql = format!("{SNAPSHOT} ORDER BY s.taken_at DESC, s.id DESC");
        let mut all = self.conn.prepare(&sql)?;
        let mut rest = Vec::new();
        for snapshot in all.query_map([], snapshot_of)? {
            let snapshot = snapshot?;
            if found.contains(&snapshot.page) {
                continue;
            }
            if out.len() < most && [&snapshot.title, &snapshot.url, &snapshot.note].iter().any(|t| folded(t).contains(&wanted)) {
                found.insert(snapshot.page);
                out.push(Found { snapshot, around: String::new() });
            } else {
                rest.push((snapshot.id, snapshot.page));
            }
        }
        // Pages can have the same text, which is kept once: the line that was found in it, if any.
        let mut read: HashMap<i64, Option<String>> = HashMap::new();
        for (id, page) in rest {
            if out.len() >= most || enough() {
                break;
            }
            let body: i64 = self.conn.query_row("SELECT body FROM snapshots WHERE id = ?1", [id], |row| row.get(0))?;
            if found.contains(&page) {
                continue;
            }
            let line = match read.entry(body) {
                Entry::Occupied(known) => known.into_mut(),
                Entry::Vacant(new) => {
                    let text = self.part(id, "body")?;
                    let line = text.lines().find(|line| folded(line).contains(&wanted));
                    new.insert(line.map(|line| around(line.get(1..).unwrap_or_default(), &wanted)))
                }
            };
            if let Some(around) = line {
                found.insert(page);
                out.push(Found { snapshot: self.snapshot(id)?, around: around.clone() });
            }
        }
        Ok(out)
    }

    // --- Sessions -------------------------------------------------------------------------------

    /// Save the tabs of every window. `None` when it is the session that was saved last (one that the
    /// person saves by name is always new).
    pub fn save_session(&mut self, windows: &[Session], name: &str, manual: bool, now: i64) -> Answer<Option<SavedSession>> {
        let content = content_of(windows);
        let last: Option<(i64, Vec<u8>, Vec<u8>)> = self
            .conn
            .query_row("SELECT id, content, data FROM sessions ORDER BY saved_at DESC, id DESC LIMIT 1", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .optional()?;
        let addresses = |windows: &[Session]| -> Vec<String> {
            windows.iter().flat_map(|w| &w.tabs).map(|t| t.url.clone()).filter(|u| !u.is_empty()).collect()
        };
        let tabs = addresses(windows);
        if tabs.is_empty() || (!manual && last.as_ref().is_some_and(|(_, old, _)| old == &content)) {
            return Ok(None);
        }
        let change = last.map(|(_, _, data)| {
            let old = addresses(&read_windows(&data));
            (left_over(&tabs, &old), left_over(&old, &tabs))
        });
        let mut hash = Sha256::new();
        hash.update(content);
        hash.update(now.to_le_bytes());
        hash.update(name.as_bytes());
        let hash: Hash = hash.finalize().into();
        let data = pack(&serde_json::to_vec(windows).unwrap_or_default());
        let groups: usize = windows.iter().map(|w| w.groups.len()).sum();
        self.conn.execute(
            "INSERT INTO sessions(hash, saved_at, manual, name, content, tabs, groups, windows, opened, closed, data)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                hash,
                now,
                manual,
                name,
                content,
                tabs.len() as i64,
                groups as i64,
                windows.len() as i64,
                change.map(|c| c.0),
                change.map(|c| c.1),
                data
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.conn.execute(
            "DELETE FROM sessions WHERE id IN (SELECT id FROM sessions WHERE manual = 0 AND pinned = 0 AND name = ''
             ORDER BY saved_at DESC, id DESC LIMIT -1 OFFSET ?1)",
            [MOST_SESSIONS as i64],
        )?;
        self.conn.query_row(&format!("{SESSION} WHERE id = ?1"), [id], session_of).map(Some)
    }

    /// The saved sessions, the newest first.
    pub fn sessions(&self) -> Answer<Vec<SavedSession>> {
        self.conn.prepare(&format!("{SESSION} ORDER BY saved_at DESC, id DESC"))?.query_map([], session_of)?.collect()
    }

    pub fn session(&self, id: i64) -> Answer<Vec<Session>> {
        self.conn.query_row("SELECT data FROM sessions WHERE id = ?1", [id], |row| row.get(0)).map(|data: Vec<u8>| read_windows(&data))
    }

    pub fn name_session(&self, id: i64, name: &str) -> Answer<()> {
        self.conn.execute("UPDATE sessions SET name = ?1 WHERE id = ?2", params![name, id]).map(drop)
    }

    pub fn pin_session(&self, id: i64, pinned: bool) -> Answer<()> {
        self.conn.execute("UPDATE sessions SET pinned = ?1 WHERE id = ?2", params![pinned, id]).map(drop)
    }

    pub fn delete_session(&mut self, id: i64) -> Answer<()> {
        self.conn.execute("DELETE FROM sessions WHERE id = ?1", [id])?;
        self.sweep()
    }
}

struct Kept {
    id: i64,
    size: i64,
    raw: i64,
    new: bool,
}

/// Write a file, unless it is there already.
fn keep(conn: &Connection, hash: &Hash, mime: &str, bytes: &[u8]) -> Answer<Kept> {
    let known = conn
        .query_row("SELECT id, length(data), raw FROM blobs WHERE hash = ?1", [hash], |row| {
            Ok(Kept { id: row.get(0)?, size: row.get(1)?, raw: row.get(2)?, new: false })
        })
        .optional()?;
    if let Some(known) = known {
        return Ok(known);
    }
    let packs = mime.starts_with("text/") || mime == "image/svg+xml" || mime == "font/ttf" || mime == "font/otf";
    let small = packs.then(|| pack(bytes)).filter(|small| small.len() < bytes.len());
    let data = small.as_deref().unwrap_or(bytes);
    conn.execute(
        "INSERT INTO blobs(hash, mime, raw, packed, data) VALUES(?1, ?2, ?3, ?4, ?5)",
        params![hash, mime, bytes.len() as i64, small.is_some(), data],
    )?;
    Ok(Kept { id: conn.last_insert_rowid(), size: data.len() as i64, raw: bytes.len() as i64, new: true })
}

fn part_of(conn: &Connection, id: i64, column: &str) -> Answer<String> {
    let sql = format!("SELECT b.packed, b.data FROM blobs b JOIN snapshots s ON s.{column} = b.id WHERE s.id = ?1");
    conn.query_row(&sql, [id], |row| Ok(String::from_utf8_lossy(&unpacked(row.get(0)?, row.get(1)?)).into_owned()))
}

fn pack(bytes: &[u8]) -> Vec<u8> {
    miniz_oxide::deflate::compress_to_vec(bytes, PACKING)
}

fn unpacked(packed: bool, data: Vec<u8>) -> Vec<u8> {
    if !packed {
        return data;
    }
    miniz_oxide::inflate::decompress_to_vec_with_limit(&data, MOST_UNPACKED).unwrap_or_default()
}

fn delta_from(conn: &Connection, before: i64, page: &Page) -> Answer<Delta> {
    let text = read_blocks(&part_of(conn, before, "body")?);
    let lines = |blocks: &[Block]| blocks.iter().map(|b| b.text.clone()).collect::<Vec<_>>();
    let (added, removed) = diff::count(&diff::runs(&lines(&text), &lines(&page.blocks)));
    let links = compare_links(&read_links(&part_of(conn, before, "link_list")?), &page.links);
    let images = compare_images(&read_images(&part_of(conn, before, "image_list")?), &page.images);
    let count = |list: &[Change], change| list.iter().filter(|c| **c == change).count();
    let of = |changes: Vec<(Change, usize)>| changes.into_iter().map(|c| c.0).collect::<Vec<_>>();
    let (links, images) = (of(links), of(images));
    Ok(Delta {
        added,
        removed,
        links_added: count(&links, Change::Added),
        links_removed: count(&links, Change::Removed),
        images_added: count(&images, Change::Added),
        images_removed: count(&images, Change::Removed),
    })
}

/// Which links went (their place in `old`) and came (their place in `new`), by where they lead.
pub fn compare_links(old: &[Link], new: &[Link]) -> Vec<(Change, usize)> {
    changes(old, new, |link| link.url.clone())
}

/// The same for pictures. One with another content under the same address went and came.
pub fn compare_images(old: &[Image], new: &[Image]) -> Vec<(Change, usize)> {
    changes(old, new, |image| match image.file {
        // The same picture under another address is no change.
        Some(file) => hex(&file),
        None => super::address::without_query(&image.url).to_string(),
    })
}

fn changes<T>(old: &[T], new: &[T], key: impl Fn(&T) -> String) -> Vec<(Change, usize)> {
    let keys = |list: &[T]| list.iter().map(&key).collect::<std::collections::HashSet<_>>();
    let (was, is) = (keys(old), keys(new));
    let missing = |list: &[T], other: &std::collections::HashSet<String>, change| {
        list.iter().enumerate().filter(|(_, x)| !other.contains(&key(x))).map(|(i, _)| (change, i)).collect::<Vec<_>>()
    };
    let mut out = missing(old, &is, Change::Removed);
    out.extend(missing(new, &was, Change::Added));
    out
}

/// How many of `list` are not in `other`, one for one.
fn left_over(list: &[String], other: &[String]) -> i64 {
    let mut there = std::collections::HashMap::new();
    other.iter().for_each(|url| *there.entry(url).or_insert(0) += 1);
    let gone = list.iter().filter(|url| match there.get_mut(url) {
        Some(n) if *n > 0 => {
            *n -= 1;
            false
        }
        _ => true,
    });
    gone.count() as i64
}

/// What makes two sessions the same one: tabs, their order and their groups, not where they are scrolled.
fn content_of(windows: &[Session]) -> Hash {
    let mut all = String::new();
    for window in windows {
        let _ = writeln!(all, "window {:?}", window.split.as_ref().map(|s| (s.primary, s.secondary)));
        for tab in &window.tabs {
            let _ = writeln!(all, "{} {} {:?}", tab.url, tab.pinned, tab.group);
        }
        for group in &window.groups {
            let _ = writeln!(all, "{} {:?}", group.name, group.color);
        }
    }
    hash_of(all.as_bytes())
}

fn read_windows(data: &[u8]) -> Vec<Session> {
    serde_json::from_slice(&unpacked(true, data.to_vec())).unwrap_or_default()
}

// --- Lists as texts: one line for each entry, its fields between tabs -------------------------------

fn field(text: &str) -> String {
    text.replace(['\t', '\n', '\r'], " ")
}

pub fn write_blocks(blocks: &[Block]) -> String {
    blocks.iter().fold(String::new(), |mut out, b| {
        out.push(b.kind);
        out.push_str(&b.text.replace(['\n', '\r'], " "));
        out.push('\n');
        out
    })
}

fn read_blocks(text: &str) -> Vec<Block> {
    text.lines().filter_map(|line| Some(Block { kind: line.chars().next()?, text: line.get(1..)?.to_string() })).collect()
}

fn write_links(links: &[Link]) -> String {
    links.iter().fold(String::new(), |mut out, l| {
        let _ = writeln!(out, "{}\t{}", field(&l.url), field(&l.text));
        out
    })
}

fn read_links(text: &str) -> Vec<Link> {
    let link = |line: &str| line.split_once('\t').map(|(url, text)| Link { url: url.to_string(), text: text.to_string() });
    text.lines().filter_map(link).collect()
}

fn write_images(images: &[Image]) -> String {
    images.iter().fold(String::new(), |mut out, i| {
        let file = i.file.map(|f| hex(&f)).unwrap_or_default();
        let _ = writeln!(out, "{file}\t{}\t{}\t{}\t{}", i.width, i.height, field(&i.url), field(&i.alt));
        out
    })
}

fn read_images(text: &str) -> Vec<Image> {
    let image = |line: &str| {
        let mut parts = line.splitn(5, '\t');
        let file = parts.next().and_then(from_hex);
        let (width, height) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        Some(Image { file, width, height, url: parts.next()?.to_string(), alt: parts.next()?.to_string() })
    };
    text.lines().filter_map(image).collect()
}

/// The hash that 64 digits stand for.
pub fn from_hex(text: &str) -> Option<Hash> {
    let digits = text.as_bytes();
    if digits.len() != 64 {
        return None;
    }
    let mut out = [0; 32];
    for (byte, pair) in out.iter_mut().zip(digits.as_chunks::<2>().0) {
        *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(out)
}

// --- Search -----------------------------------------------------------------------------------------

/// Small letters without accents: `maquina` finds `Máquina`.
pub fn folded(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).map(plain).collect()
}

fn plain(c: char) -> char {
    match c {
        'à'..='å' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' => 'o',
        'ù'..='ü' => 'u',
        'ý' | 'ÿ' => 'y',
        'ё' => 'е',
        c => c,
    }
}

/// Some words before and behind the place that was found.
fn around(line: &str, wanted: &str) -> String {
    let letters: Vec<char> = line.chars().collect();
    let small: Vec<char> = letters.iter().map(|c| plain(c.to_lowercase().next().unwrap_or(*c))).collect();
    let wanted: Vec<char> = wanted.chars().collect();
    let at = small.windows(wanted.len().max(1)).position(|w| w == wanted.as_slice()).unwrap_or(0);
    let start = at.saturating_sub(50);
    let end = (at + wanted.len() + 90).min(letters.len());
    let mut out: String = letters[start..end].iter().collect();
    if start > 0 {
        out.insert(0, '…');
    }
    if end < letters.len() {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{SessionSplit, SessionTab};
    use crate::timemachine::page::File;

    fn page(lines: &[&str], links: &[&str], file: &[u8]) -> Page {
        let blocks: Vec<Block> = lines.iter().map(|t| Block { kind: 'p', text: (*t).to_string() }).collect();
        Page {
            html: format!("<p>{}", lines.join("<p>")),
            links: links.iter().map(|u| Link { text: "x\ty".into(), url: (*u).to_string() }).collect(),
            images: vec![Image { url: "https://a.example/i.png".into(), alt: "A\tb".into(), width: 4, height: 5, file: Some(hash_of(file)) }],
            files: vec![File { hash: hash_of(file), mime: "image/png", bytes: file.to_vec() }],
            blocks,
        }
    }

    fn commit(store: &mut Store, url: &str, now: i64, page: &Page) -> Saved {
        let content = hash_of(write_blocks(&page.blocks).as_bytes());
        let domain = super::super::address::domain_of(url).unwrap();
        store.save(&Commit { url, domain: &domain, title: "Título", kind: Kind::Auto, now, content, width: 1200, page, scripts: false }).unwrap()
    }

    fn new(saved: Saved) -> Snapshot {
        match saved {
            Saved::New(s) => s,
            Saved::Same(s) => panic!("nothing new: {s:?}"),
        }
    }

    fn blobs(store: &Store) -> i64 {
        store.conn.query_row("SELECT COUNT(*) FROM blobs", [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn a_page_that_did_not_change_is_not_written_again() {
        let mut store = Store::open_in_memory().unwrap();
        let first = page(&["one", "two"], &["https://a.example/1"], b"logo");
        let a = new(commit(&mut store, "https://a.example/", 100, &first));
        assert_eq!((a.delta, a.taken_at, a.fresh, a.lines), (None, 100, a.size, 2));
        let before = blobs(&store);
        let Saved::Same(same) = commit(&mut store, "https://a.example/", 5000, &first) else { panic!("written again") };
        assert_eq!((same.id, same.seen_at, blobs(&store)), (a.id, 5000, before));
        assert_eq!(store.last_seen("https://a.example/").unwrap(), Some(5000));
        assert_eq!(store.last_seen("https://a.example/other").unwrap(), None);

        let second = page(&["one", "2", "three"], &["https://a.example/2"], b"logo");
        let b = new(commit(&mut store, "https://a.example/", 9000, &second));
        let delta = Delta { added: 2, removed: 1, links_added: 1, links_removed: 1, images_added: 0, images_removed: 0 };
        assert_eq!(b.delta, Some(delta));
        assert!(b.fresh < b.size, "the logo is there once");
        assert_ne!(a.hash, b.hash);
        assert_eq!(store.before(b.id).unwrap().unwrap().id, a.id);
        assert_eq!(store.before(a.id).unwrap(), None);
    }

    #[test]
    fn what_was_saved_comes_back() {
        let mut store = Store::open_in_memory().unwrap();
        let saved = page(&["um\nlinha", "ação"], &["https://a.example/1"], b"\x89PNG bytes");
        let id = new(commit(&mut store, "https://a.example/x", 1, &saved)).id;
        assert_eq!(store.html(id).unwrap(), saved.html);
        assert_eq!(store.blocks(id).unwrap()[1].text, "ação");
        assert_eq!(store.links(id).unwrap(), [Link { text: "x y".into(), url: "https://a.example/1".into() }]);
        let images = store.images(id).unwrap();
        assert_eq!((images[0].alt.as_str(), images[0].width, images[0].file), ("A b", 4, saved.images[0].file));
        let (mime, bytes) = store.file(&images[0].file.unwrap()).unwrap().unwrap();
        assert_eq!((mime.as_str(), bytes.as_slice()), ("image/png", b"\x89PNG bytes".as_slice()));
        assert!(store.file(&[0; 32]).unwrap().is_none());
        assert_eq!(from_hex(&hex(&[7; 32])), Some([7; 32]));
        assert_eq!(from_hex("é"), None);
    }

    #[test]
    fn the_name_of_a_snapshot_can_not_be_worked_out() {
        let name = || {
            let mut store = Store::open_in_memory().unwrap();
            new(commit(&mut store, "https://a.example/", 1, &page(&["one"], &[], b"logo"))).hash
        };
        assert_ne!(name(), name(), "the same page at the same time");
    }

    #[test]
    fn a_page_with_its_scripts() {
        let mut store = Store::open_in_memory().unwrap();
        let a = new(commit(&mut store, "https://a.example/", 1, &page(&["one"], &[], b"logo")));
        let b = new(commit(&mut store, "https://b.example/", 2, &page(&["two"], &[], b"logo")));
        assert!(!a.live && store.keep_live(a.id, &[]).unwrap() == a);
        let files = [
            LiveFile::text("https://a.example/", Role::Document, b"<p>one?".to_vec()),
            LiveFile::text("https://a.example/app.js?token=secret", Role::Script, b"run()".to_vec()),
            LiveFile { url: "https://a.example/i.png".into(), role: Role::Picture, mime: "image/png", bytes: b"logo".to_vec() },
        ];
        let live = store.keep_live(a.id, &files).unwrap();
        assert!(live.live && live.raw == a.raw + 12, "the logo was there already: {live:?}");
        let listed = store.live_files(a.id).unwrap();
        assert_eq!(listed.iter().map(|f| (f.role, f.size, f.edited)).collect::<Vec<_>>(), [(Role::Document, 7, false), (Role::Script, 5, false), (Role::Picture, 4, false)]);
        assert_eq!(listed[1].url, "https://a.example/app.js", "without its key");

        let run = |store: &Store, snapshot: &Snapshot, url: &str| {
            let place = Place::new(from_hex(&snapshot.hash).unwrap(), url).unwrap();
            store.live_at(&place).unwrap().map(|file| String::from_utf8(file.bytes).unwrap())
        };
        assert_eq!(run(&store, &a, "https://a.example/").as_deref(), Some("<p>one?"));
        assert_eq!(run(&store, &a, "https://a.example/app.js?token=secret").as_deref(), Some("run()"));
        assert_eq!(run(&store, &a, "https://a.example/other.js"), None);
        assert_eq!(run(&store, &b, "https://a.example/app.js?token=secret"), None, "of another page");
        // At the address of the files that a saved page only shows, a script is no script.
        assert_eq!(store.file(&hash_of(b"run()")).unwrap().unwrap().0, "text/plain");

        assert!(store.edit_live(a.id, 1, Some("ação()")).unwrap());
        assert_eq!(store.live_text(a.id, 1).unwrap().as_deref(), Some("ação()"));
        assert_eq!(run(&store, &a, "https://a.example/app.js?token=secret").as_deref(), Some("ação()"));
        assert!(store.keep_live(a.id, &files).unwrap().live);
        assert!(store.live_files(a.id).unwrap()[1].edited, "saving it again keeps what was edited");
        assert!(store.edit_live(a.id, 1, None).unwrap());
        assert_eq!(store.live_text(a.id, 1).unwrap().as_deref(), Some("run()"));
        assert!(!store.edit_live(a.id, 2, Some("x")).unwrap(), "a picture");
        assert!(!store.edit_live(a.id, 9, Some("x")).unwrap() && !store.edit_live(b.id, 1, Some("x")).unwrap());
        assert!(!store.edit_live(a.id, 1, Some(&"x".repeat(MOST_EDITED + 1))).unwrap());

        store.delete(a.id).unwrap();
        assert_eq!(store.conn.query_row("SELECT COUNT(*) FROM live", [], |row| row.get::<_, i64>(0)).unwrap(), 0);
        assert!(store.file(&hash_of(b"run()")).unwrap().is_none());
        store.delete(b.id).unwrap();
        assert_eq!(blobs(&store), 0);
    }

    #[test]
    fn what_no_snapshot_names_is_dropped() {
        let mut store = Store::open_in_memory().unwrap();
        let a = new(commit(&mut store, "https://a.example/", 1, &page(&["one"], &[], b"logo")));
        let b = new(commit(&mut store, "https://b.example/", 2, &page(&["two"], &[], b"logo")));
        store.delete(a.id).unwrap();
        assert!(store.file(&hash_of(b"logo")).unwrap().is_some(), "the other page shows it too");
        assert_eq!(store.domains().unwrap().iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["b.example"]);
        store.delete(b.id).unwrap();
        assert_eq!(blobs(&store), 0);
    }

    #[test]
    fn the_oldest_make_room_and_pinned_ones_stay() {
        let mut store = Store::open_in_memory().unwrap();
        let mut ids = Vec::new();
        for n in 0..30u8 {
            let mut noise = vec![n; 40_000];
            noise.iter_mut().enumerate().for_each(|(i, b)| *b = b.wrapping_mul(31).wrapping_add((i % 251) as u8));
            ids.push(new(commit(&mut store, "https://a.example/", i64::from(n), &page(&[&n.to_string()], &[], &noise))).id);
        }
        store.pin(ids[0], true).unwrap();
        store.used(ids[1], 200_000).unwrap();
        let limit = 500_000;
        assert!(store.used_bytes().unwrap() > limit);
        assert!(store.keep_under(limit, ids.last().copied()).unwrap() > 10);
        assert!(store.used_bytes().unwrap() <= limit);
        let left: Vec<i64> = store.timeline("a.example", None, 100).unwrap().iter().map(|s| s.id).collect();
        assert!(left.contains(&ids[0]) && left.contains(&ids[1]) && left.contains(&ids[29]) && !left.contains(&ids[2]), "{left:?}");
        assert_eq!(store.keep_under(limit, None).unwrap(), 0);
        store.delete_unpinned().unwrap();
        assert_eq!(store.usage().unwrap().snapshots, 1);
        store.pin(ids[0], false).unwrap();
        store.keep_under(0, None).unwrap();
        assert_eq!(store.usage().unwrap().snapshots, 0, "and it ends when there is nothing left to drop");
    }

    #[test]
    fn deleting_a_time_takes_what_is_pinned_too() {
        let mut store = Store::open_in_memory().unwrap();
        let old = new(commit(&mut store, "https://a.example/", 100, &page(&["old"], &[], b"1")));
        commit(&mut store, "https://a.example/", 900, &page(&["old"], &[], b"1"));
        let recent = new(commit(&mut store, "https://b.example/", 800, &page(&["new"], &[], b"2")));
        store.pin(recent.id, true).unwrap();
        store.save_session(&[window(&["https://a.example/"])], "", true, 850).unwrap();
        store.delete_since(500).unwrap();
        let left = store.timeline("a.example", None, 9).unwrap();
        assert_eq!((left.len(), left[0].id, left[0].seen_at), (1, old.id, 100));
        assert_eq!((store.usage().unwrap().snapshots, store.sessions().unwrap().len()), (1, 0));
    }

    #[test]
    fn pages_with_the_same_text_are_all_found() {
        let mut store = Store::open_in_memory().unwrap();
        for (at, url) in ["https://a.example/", "https://a.example/two", "https://b.example/"].into_iter().enumerate() {
            commit(&mut store, url, at as i64, &page(&["a keel"], &[], b"1"));
        }
        let found = store.search("keel", 10, &|| false).unwrap();
        assert_eq!(found.iter().filter(|f| f.around == "a keel").count(), 3);
    }

    #[test]
    fn text_is_found_without_accents_and_with_the_words_around_it() {
        let mut store = Store::open_in_memory().unwrap();
        let far = format!("{} A Máquina do Tempo {}", "a ".repeat(60), "b ".repeat(90));
        commit(&mut store, "https://a.example/one", 1, &page(&["nada", &far], &[], b"1"));
        commit(&mut store, "https://a.example/one", 2, &page(&["nada mais", &far], &[], b"1"));
        commit(&mut store, "https://maquina.example/", 3, &page(&["x"], &[], b"1"));
        let found = store.search(" MAQUINA ", 10, &|| false).unwrap();
        assert_eq!(found.iter().map(|f| f.snapshot.taken_at).collect::<Vec<_>>(), [3, 2], "the newest of each page");
        assert!(found[1].around.contains("Máquina do Tempo") && found[1].around.starts_with('…'), "{}", found[1].around);
        assert!(store.search("titulo", 10, &|| false).unwrap().len() == 2);
        assert!(store.search("tempo", 10, &|| true).unwrap().is_empty());
        assert!(store.search("  ", 10, &|| false).unwrap().is_empty());
    }

    fn window(urls: &[&str]) -> Session {
        Session { tabs: urls.iter().map(|u| SessionTab { url: (*u).to_string(), ..Default::default() }).collect(), ..Default::default() }
    }

    #[test]
    fn a_session_is_saved_when_its_tabs_changed() {
        let mut store = Store::open_in_memory().unwrap();
        let mut one = window(&["https://a.example/", "https://b.example/"]);
        let first = store.save_session(&[one.clone()], "", false, 1).unwrap().unwrap();
        assert_eq!((first.tabs, first.opened, first.manual), (2, None, false));
        one.tabs[0].scroll = Some([0.0, 5.0]);
        assert_eq!(store.save_session(&[one.clone()], "", false, 2).unwrap(), None, "only scrolled");
        assert!(store.save_session(&[one.clone()], "Compras", true, 3).unwrap().is_some_and(|s| s.manual && s.name == "Compras"));
        one.split = Some(SessionSplit { primary: 0, secondary: 1, ..Default::default() });
        assert!(store.save_session(&[one.clone()], "", false, 4).unwrap().is_some());
        let two = window(&["https://b.example/", "https://c.example/", "https://c.example/"]);
        let last = store.save_session(&[two, one.clone()], "", false, 5).unwrap().unwrap();
        assert_eq!((last.windows, last.tabs, last.opened, last.closed), (2, 5, Some(3), Some(0)));
        assert_eq!(store.session(last.id).unwrap()[1], one);
        assert_eq!(store.save_session(&[Session::default()], "", true, 6).unwrap(), None, "nothing is open");
        assert_eq!(store.sessions().unwrap()[0].id, last.id);
        store.name_session(last.id, "Estudo").unwrap();
        store.delete_session(first.id).unwrap();
        assert_eq!(store.sessions().unwrap().len(), 3);
    }

    #[test]
    fn old_sessions_that_nobody_named_go() {
        let mut store = Store::open_in_memory().unwrap();
        store.save_session(&[window(&["https://a.example/"])], "Named", true, 0).unwrap();
        for n in 0..MOST_SESSIONS as i64 + 5 {
            store.save_session(&[window(&[&format!("https://a.example/{n}")])], "", false, n + 1).unwrap();
        }
        let left = store.sessions().unwrap();
        assert_eq!((left.len(), left.last().unwrap().name.as_str()), (MOST_SESSIONS + 1, "Named"));
    }

    #[test]
    fn a_picture_that_was_replaced_counts_on_both_sides() {
        let image = |url: &str, file: Option<&[u8]>| Image { url: url.into(), alt: String::new(), width: 1, height: 1, file: file.map(hash_of) };
        let old = [image("https://a.example/1.png?v=1", Some(b"1")), image("https://a.example/2.png?v=1", None)];
        let new = [image("https://a.example/1.png?v=2", Some(b"x")), image("https://a.example/2.png?v=2", None)];
        assert_eq!(compare_images(&old, &new), [(Change::Removed, 0), (Change::Added, 0)]);
        assert_eq!(compare_images(&old, &old), []);
    }
}
