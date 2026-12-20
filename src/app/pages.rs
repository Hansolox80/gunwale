//! Internal pages (Settings, History, Bookmarks, Downloads, About), answers
//! from the storage thread, downloads and "Clear browsing data".

use serde_json::json;

use super::{Browser, ClearJob, DownloadNotice, QueryTarget, UserEvent};
use crate::downloads::{self, DownloadItem};
use crate::ipc::{Capability, Source};
use crate::platform::{self, ClearKinds};
use crate::protocol::{self, InternalPage};
use crate::storage::{Answer, ClearSelection, DownloadRecord, DownloadState, Job, StorageEvent};
use crate::tabs::TabId;

/// History entries per page (the History page loads more on scroll).
pub(super) const HISTORY_PAGE: usize = 100;
/// Stored downloads shown on the Downloads page.
pub(super) const DOWNLOADS_PAGE: usize = 200;

/// A session download as the UI sees it (`s<n>` ids).
pub(super) fn download_json(item: &DownloadItem) -> serde_json::Value {
    json!({
        "id": format!("s{}", item.id),
        "fileName": item.file_name,
        "url": item.url,
        "state": item.state,
        "received": item.received,
        "total": item.total,
    })
}

fn record_json(record: &DownloadRecord) -> serde_json::Value {
    json!({
        "id": format!("d{}", record.id),
        "fileName": record.file_name,
        "url": record.url,
        "state": record.state,
        "received": record.received,
        "total": record.total,
        "startedAt": record.started_at,
    })
}

/// `s12` -> session 12, `d7` -> stored 7.
enum DownloadRef {
    Session(u64),
    Stored(i64),
}

fn parse_download_id(id: &str) -> Option<DownloadRef> {
    let (kind, n) = id.split_at_checked(1)?;
    match kind {
        "s" => n.parse().ok().map(DownloadRef::Session),
        "d" => n.parse().ok().map(DownloadRef::Stored),
        _ => None,
    }
}

impl Browser {
    // ------------------------------------------------------------------
    // Page state and replies
    // ------------------------------------------------------------------

    fn page_state(&self, cap: Capability) -> serde_json::Value {
        let stats = json!({
            "tabs": self.tabs.len(),
            "awake": self.views.awake_count(),
            "sleeping": self.tabs.sleeping_count(),
            "blocked": self.adblock.blocked_count(),
            "memorySaver": self.config.performance.memory_saver,
            "sleepAfter": self.config.performance.sleep_after,
        });
        match cap {
            Capability::Settings => json!({
                "type": "state",
                "config": self.config,
                "stats": stats,
                "restartRequired": self.config.performance.hardware_acceleration != self.startup_hardware_acceleration,
                "defaultDownloadFolder": downloads::download_dir("").display().to_string(),
            }),
            Capability::About => json!({
                "type": "state",
                "appearance": self.config.appearance,
                "stats": stats,
            }),
            Capability::History | Capability::Bookmarks | Capability::Downloads => json!({
                "type": "state",
                "appearance": self.config.appearance,
            }),
            Capability::Chrome | Capability::Overlay | Capability::Web => json!({ "type": "state" }),
        }
    }

    pub(super) fn send_page_state(&self, tab: TabId, cap: Capability) {
        let state = self.page_state(cap);
        self.send_to_page(tab, cap, &state);
    }

    /// Reply to an internal page, re-checking that the tab still shows that
    /// page (it could have navigated away in the meantime).
    pub(super) fn send_to_page(&self, tab: TabId, cap: Capability, value: &serde_json::Value) {
        if matches!(cap, Capability::Web | Capability::Chrome | Capability::Overlay) {
            return;
        }
        let Some(view) = self.views.view(tab) else { return };
        let still_same = view.url().map(|u| Capability::of(Source::Tab(tab), &u) == cap).unwrap_or(false);
        if still_same {
            self.views.eval_tab(tab, &format!("window.mbReceive && window.mbReceive({value});"));
        }
    }

    /// Tabs currently showing an internal page.
    fn tabs_showing(&self, page: InternalPage) -> Vec<TabId> {
        self.tabs
            .tabs()
            .iter()
            .filter(|t| protocol::page_of(&t.url) == Some(page) && self.views.has_view(t.id))
            .map(|t| t.id)
            .collect()
    }

    // ------------------------------------------------------------------
    // Storage answers
    // ------------------------------------------------------------------

    pub(super) fn on_storage(&mut self, event: StorageEvent) {
        let target = self.queries.remove(&event.tag);
        match event.answer {
            Answer::History { text, offset, mut entries } => {
                let Some(QueryTarget::Page(tab, cap)) = target else { return };
                for e in &mut entries {
                    e.favicon = e.favicon.take().map(|k| protocol::favicon_url(&k));
                }
                let more = entries.len() == HISTORY_PAGE;
                self.send_to_page(
                    tab,
                    cap,
                    &json!({ "type": "history", "query": text, "offset": offset, "entries": entries, "more": more }),
                );
            }
            Answer::Bookmarks(mut list) => match target {
                Some(QueryTarget::Page(tab, cap)) => {
                    for b in &mut list {
                        b.favicon = b.favicon.take().map(|k| protocol::favicon_url(&k));
                    }
                    self.send_to_page(tab, cap, &json!({ "type": "bookmarks", "items": list }));
                }
                _ => {
                    self.bookmark_urls = list.iter().map(|b| b.url.clone()).collect();
                    self.bookmarks = list;
                    self.chrome_dirty = true;
                }
            },
            Answer::Suggest { text, items } => self.show_suggestions(&text, items),
            Answer::Bookmarked { .. } => {}
            Answer::Downloads(records) => {
                let Some(QueryTarget::Page(tab, cap)) = target else { return };
                self.stored_downloads = records;
                self.send_downloads_page(tab, cap);
            }
            Answer::ZoomLevels(levels) => {
                self.zoom_levels = levels.into_iter().collect();
                if let Some(id) = self.tabs.active_id() {
                    let url = self.tabs.get(id).map(|t| t.url.clone()).unwrap_or_default();
                    if self.views.has_view(id) {
                        self.apply_site_zoom(id, &url, false);
                    }
                }
            }
            Answer::FaviconKeys(pairs) => {
                for (origin, key) in pairs {
                    self.set_favicon_key(origin, key);
                }
            }
            Answer::FaviconStored { origin, key } => self.set_favicon_key(origin, key),
            Answer::DownloadAdded { local, id } => {
                let mut model = self.downloads.borrow_mut();
                model.set_db_id(local, id);
                if let Some(item) = model.get(local).filter(|d| d.state != DownloadState::InProgress) {
                    self.storage.send(finish_job(id, item));
                }
            }
            Answer::BookmarksChanged => {
                self.query(QueryTarget::BookmarkCache, crate::storage::Query::Bookmarks { text: String::new() });
                for tab in self.tabs_showing(InternalPage::Bookmarks) {
                    self.send_to_page(tab, Capability::Bookmarks, &json!({ "type": "bookmarksChanged" }));
                }
            }
            Answer::Cleared => {
                if target == Some(QueryTarget::Clear) {
                    self.clear_step_done(true);
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Downloads
    // ------------------------------------------------------------------

    fn send_downloads_page(&self, tab: TabId, cap: Capability) {
        let model = self.downloads.borrow();
        let session: Vec<serde_json::Value> = model.items().iter().map(download_json).collect();
        let in_session: Vec<i64> = model.items().iter().filter_map(|d| d.db_id).collect();
        let stored: Vec<serde_json::Value> =
            self.stored_downloads.iter().filter(|r| !in_session.contains(&r.id)).map(record_json).collect();
        let items: Vec<serde_json::Value> = session.into_iter().chain(stored).collect();
        self.send_to_page(tab, cap, &json!({ "type": "downloads", "items": items }));
    }

    pub(super) fn on_download(&mut self, notice: DownloadNotice) {
        match notice {
            DownloadNotice::Started(id) => {
                if let Some(item) = self.downloads.borrow().get(id) {
                    self.storage.send(Job::AddDownload {
                        local: id,
                        url: item.url.clone(),
                        path: item.path.display().to_string(),
                        file_name: item.file_name.clone(),
                    });
                }
            }
            DownloadNotice::Progress(_) => {}
            DownloadNotice::Finished(id) => {
                let model = self.downloads.borrow();
                if let Some(item) = model.get(id)
                    && let Some(db) = item.db_id
                {
                    self.storage.send(finish_job(db, item));
                }
            }
        }
        self.downloads_dirty = true;
        self.chrome_dirty = true;
    }

    /// Push download progress to open popovers and Downloads pages.
    pub(super) fn flush_downloads(&mut self) {
        self.downloads_dirty = false;
        if self.overlay.panel == Some(super::overlay::PanelKind::Downloads) {
            self.refresh_panel();
        }
        let items: Vec<serde_json::Value> = self.downloads.borrow().items().iter().map(download_json).collect();
        let msg = json!({ "type": "progress", "items": items });
        for tab in self.tabs_showing(InternalPage::Downloads) {
            self.send_to_page(tab, Capability::Downloads, &msg);
        }
    }

    fn download_path(&self, id: &str) -> Option<(std::path::PathBuf, bool)> {
        match parse_download_id(id)? {
            DownloadRef::Session(n) => {
                let model = self.downloads.borrow();
                let item = model.get(n)?;
                Some((item.path.clone(), item.state == DownloadState::Completed))
            }
            DownloadRef::Stored(n) => {
                let record = self.stored_downloads.iter().find(|r| r.id == n)?;
                Some((std::path::PathBuf::from(&record.path), record.state == DownloadState::Completed))
            }
        }
    }

    /// Open a finished download, or show it in its folder. Only paths from
    /// our own records are ever opened.
    pub(super) fn open_download(&mut self, id: &str, reveal: bool) {
        let Some((path, completed)) = self.download_path(id) else { return };
        if reveal {
            if path.exists() {
                platform::reveal_path(&path);
            } else if let Some(dir) = path.parent().filter(|d| d.is_dir()) {
                platform::open_path(dir);
            }
        } else if completed && path.is_file() {
            platform::open_path(&path);
        }
    }

    pub(super) fn remove_download(&mut self, id: &str) {
        match parse_download_id(id) {
            Some(DownloadRef::Session(n)) => {
                let db = self.downloads.borrow().get(n).and_then(|d| d.db_id);
                self.downloads.borrow_mut().remove(n);
                if let Some(db) = db {
                    self.storage.send(Job::RemoveDownload { id: db });
                }
            }
            Some(DownloadRef::Stored(n)) => {
                self.stored_downloads.retain(|r| r.id != n);
                self.storage.send(Job::RemoveDownload { id: n });
            }
            None => return,
        }
        self.downloads_dirty = true;
        self.chrome_dirty = true;
    }

    pub(super) fn clear_downloads(&mut self) {
        self.downloads.borrow_mut().clear_finished();
        self.stored_downloads.retain(|r| r.state == DownloadState::InProgress);
        let tag = self.new_tag(QueryTarget::Startup);
        self.storage.send(Job::Clear { tag, what: ClearSelection { downloads: true, ..ClearSelection::default() } });
        for tab in self.tabs_showing(InternalPage::Downloads) {
            self.send_downloads_page(tab, Capability::Downloads);
        }
        self.downloads_dirty = true;
        self.chrome_dirty = true;
    }

    // ------------------------------------------------------------------
    // Clear browsing data
    // ------------------------------------------------------------------

    pub(super) fn clear_browsing_data(
        &mut self,
        reply: Option<(TabId, Capability)>,
        history: bool,
        cache: bool,
        cookies: bool,
        downloads: bool,
    ) {
        if self.clearing.is_some() {
            return; // already running
        }
        let engine = cache || cookies;
        self.clearing = Some(ClearJob { reply, pending: if engine { 2 } else { 1 }, ok: true });
        let tag = self.new_tag(QueryTarget::Clear);
        let what = ClearSelection { history, downloads, zoom: false, favicons: cache };
        self.storage.send(Job::Clear { tag, what });
        if downloads {
            self.downloads.borrow_mut().clear_finished();
            self.stored_downloads.retain(|r| r.state == DownloadState::InProgress);
            self.downloads_dirty = true;
        }
        if cache {
            self.favicon_keys.clear();
            for id in self.tabs.tabs().iter().map(|t| t.id).collect::<Vec<_>>() {
                if let Some(t) = self.tabs.get_mut(id) {
                    t.favicon = None;
                }
            }
            self.chrome_dirty = true;
        }
        if engine {
            let proxy = self.proxy.clone();
            self.views.clear_data(
                ClearKinds { cache, cookies },
                Box::new(move |ok| {
                    let _ = proxy.send_event(UserEvent::DataCleared { ok });
                }),
            );
        }
    }

    pub(super) fn clear_step_done(&mut self, ok: bool) {
        let Some(job) = &mut self.clearing else { return };
        job.ok &= ok;
        job.pending = job.pending.saturating_sub(1);
        if job.pending > 0 {
            return;
        }
        let Some(job) = self.clearing.take() else { return };
        if let Some((tab, cap)) = job.reply {
            self.send_to_page(tab, cap, &json!({ "type": "cleared", "ok": job.ok }));
        }
    }
}

fn finish_job(db_id: i64, item: &DownloadItem) -> Job {
    Job::FinishDownload {
        id: db_id,
        state: item.state,
        path: Some(item.path.display().to_string()),
        received: i64::try_from(item.received).unwrap_or(i64::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn download_ids_are_parsed_strictly() {
        assert!(matches!(parse_download_id("s12"), Some(DownloadRef::Session(12))));
        assert!(matches!(parse_download_id("d7"), Some(DownloadRef::Stored(7))));
        assert!(parse_download_id("x1").is_none());
        assert!(parse_download_id("s").is_none());
        assert!(parse_download_id("s-1").is_none());
        assert!(parse_download_id("../etc").is_none());
        assert!(parse_download_id("").is_none());
    }
}
