//! Local storage foundation for Phase 2 (history and bookmarks).
//!
//! Phase 1 defines the data model and a small JSON-backed store with bounded
//! size so it can never grow without limit. Nothing records history yet; the
//! browser will start feeding [`LocalStore::record_visit`] in Phase 2.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::{load_json_or_default, save_json};

/// History entries kept on disk (oldest are dropped first).
pub const MAX_HISTORY: usize = 5_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    /// Seconds since the Unix epoch.
    pub visited_at: u64,
    pub visit_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub url: String,
    pub title: String,
    pub added_at: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoreData {
    pub history: Vec<HistoryEntry>,
    pub bookmarks: Vec<Bookmark>,
}

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// JSON-file store. Small by design; Phase 2 may swap in SQLite behind the
/// same methods if history search needs it.
#[derive(Debug)]
pub struct LocalStore {
    path: PathBuf,
    data: StoreData,
}

impl LocalStore {
    pub fn open(path: &Path) -> Self {
        Self { path: path.to_path_buf(), data: load_json_or_default(path) }
    }

    pub fn data(&self) -> &StoreData {
        &self.data
    }

    pub fn record_visit(&mut self, url: &str, title: &str, at: u64) {
        if let Some(entry) = self.data.history.iter_mut().find(|e| e.url == url) {
            entry.visit_count = entry.visit_count.saturating_add(1);
            entry.visited_at = at;
            if !title.is_empty() {
                entry.title = title.to_string();
            }
        } else {
            self.data.history.push(HistoryEntry {
                url: url.into(),
                title: title.into(),
                visited_at: at,
                visit_count: 1,
            });
        }
        if self.data.history.len() > MAX_HISTORY {
            self.data.history.sort_by_key(|e| std::cmp::Reverse(e.visited_at));
            self.data.history.truncate(MAX_HISTORY);
        }
    }

    pub fn add_bookmark(&mut self, url: &str, title: &str, at: u64) -> bool {
        if self.is_bookmarked(url) {
            return false;
        }
        self.data.bookmarks.push(Bookmark { url: url.into(), title: title.into(), added_at: at });
        true
    }

    pub fn remove_bookmark(&mut self, url: &str) -> bool {
        let before = self.data.bookmarks.len();
        self.data.bookmarks.retain(|b| b.url != url);
        before != self.data.bookmarks.len()
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.data.bookmarks.iter().any(|b| b.url == url)
    }

    pub fn clear_history(&mut self) {
        self.data.history.clear();
    }

    pub fn save(&self) -> std::io::Result<()> {
        save_json(&self.path, &self.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visits_bookmarks_and_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("storage.json");
        let mut s = LocalStore::open(&path);
        s.record_visit("https://a.com/", "A", 10);
        s.record_visit("https://a.com/", "", 20);
        assert_eq!(s.data().history.len(), 1);
        assert_eq!(s.data().history[0].visit_count, 2);
        assert_eq!(s.data().history[0].title, "A");
        assert!(s.add_bookmark("https://a.com/", "A", 30));
        assert!(!s.add_bookmark("https://a.com/", "A", 31));
        s.save().unwrap();
        let mut reopened = LocalStore::open(&path);
        assert!(reopened.is_bookmarked("https://a.com/"));
        assert!(reopened.remove_bookmark("https://a.com/"));
        reopened.clear_history();
        assert!(reopened.data().history.is_empty());
    }

    #[test]
    fn history_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = LocalStore::open(&dir.path().join("s.json"));
        for i in 0..(MAX_HISTORY + 5) {
            s.record_visit(&format!("https://site{i}.com/"), "", i as u64);
        }
        assert_eq!(s.data().history.len(), MAX_HISTORY);
        assert!(s.data().history.iter().all(|e| e.visited_at >= 5));
    }
}
