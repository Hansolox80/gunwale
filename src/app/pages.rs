//! Internal pages (Settings, History, Bookmarks, Downloads, About, HttpsWarning),
//! answers from the storage thread, downloads, migration, userscripts, updater,
//! and granular double-confirmed data clearing.

use serde_json::json;

use super::{Browser, ClearJob, DownloadNotice, MigrationPayload, QueryTarget, UserEvent};
use crate::branding;
use crate::config::Config;
use crate::downloads::{self, DownloadItem};
use crate::i18n;
use crate::ipc::{Capability, ClearRange, Source};
use crate::migration::{self, BrowserFamily, ImportOptions};
use crate::platform::{self, ClearKinds};
use crate::protocol::{self, InternalPage};
use crate::storage::{Answer, ClearSelection, DownloadRecord, DownloadState, Job, StorageEvent, unix_now};
use crate::tabs::{Placement, TabId};
use crate::updater::{self, UpdateOutcome};
use crate::userscripts::UserScriptRule;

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

/// Extract the `url` query parameter from `mbrowser://https-warning?url=...`.
fn extract_warning_target(tab_url: &str) -> String {
    let Some((_, query)) = tab_url.split_once('?') else { return String::new() };
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        if k == "url" {
            return v.into_owned();
        }
    }
    String::new()
}

impl Browser {
    // ------------------------------------------------------------------
    // Page state, replies, and live locale broadcast
    // ------------------------------------------------------------------

    fn page_state(&self, tab: TabId, cap: Capability) -> serde_json::Value {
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
                "update": self.visible_update(),
                "isPrivate": self.is_private(),
            }),
            Capability::About => json!({
                "type": "state",
                "appearance": self.config.appearance,
                "stats": stats,
            }),
            Capability::HttpsWarning => {
                let target = self.tabs.get(tab).map(|t| extract_warning_target(&t.url)).unwrap_or_default();
                json!({
                    "type": "state",
                    "appearance": self.config.appearance,
                    "targetUrl": target,
                })
            }
            Capability::History | Capability::Bookmarks | Capability::Downloads => json!({
                "type": "state",
                "appearance": self.config.appearance,
            }),
            Capability::Chrome | Capability::Overlay | Capability::Web => json!({ "type": "state" }),
        }
    }

    pub(super) fn send_page_state(&self, tab: TabId, cap: Capability) {
        let state = self.page_state(tab, cap);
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

    /// Push live locale strings & metadata to the top bar, overlay, and every
    /// open internal page so language switches apply instantly without restart.
    pub(super) fn broadcast_locale(&self) {
        let lang = self.config.language.as_str();
        let strings = i18n::locale(lang);
        let meta = i18n::meta_json(lang);
        self.views.eval_chrome(&format!("window.mb && window.mb.setLocale && window.mb.setLocale({strings}, {meta});"));
        if self.views.overlay_exists() {
            self.views
                .eval_overlay(&format!("window.ov && window.ov.setLocale && window.ov.setLocale({strings}, {meta});"));
        }
        let msg = json!({ "type": "locale", "strings": strings, "meta": meta });
        for t in self.tabs.tabs() {
            if self.views.has_view(t.id) && protocol::loads_in_internal_view(&t.url) {
                self.views.eval_tab(t.id, &format!("window.mbReceive && window.mbReceive({msg});"));
            }
        }
    }

    /// Tabs currently showing an internal page.
    pub(super) fn tabs_showing(&self, page: InternalPage) -> Vec<TabId> {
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
                if !self.is_private() {
                    self.query(QueryTarget::BookmarkCache, crate::storage::Query::Bookmarks { text: String::new() });
                    for tab in self.tabs_showing(InternalPage::Bookmarks) {
                        self.send_to_page(tab, Capability::Bookmarks, &json!({ "type": "bookmarksChanged" }));
                    }
                }
            }
            Answer::Imported { bookmarks_imported, bookmarks_skipped, history_imported } => {
                if let Some(QueryTarget::ImportReply { tab, cap, quick_links_added }) = target {
                    self.send_to_page(
                        tab,
                        cap,
                        &json!({
                            "type": "importResult",
                            "ok": true,
                            "bookmarksImported": bookmarks_imported,
                            "bookmarksSkipped": bookmarks_skipped,
                            "historyImported": history_imported,
                            "quickLinksAdded": quick_links_added,
                        }),
                    );
                }
            }
            Answer::Cleared => match target {
                Some(QueryTarget::Clear) => self.clear_step_done(true),
                Some(QueryTarget::DeleteBookmarks(tab, cap)) => {
                    self.send_to_page(tab, cap, &json!({ "type": "bookmarksDeleted", "ok": true }));
                }
                _ => {}
            },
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
                // Private mode downloads the file to disk but NEVER writes to storage.sqlite3.
                if self.storage_policy.allows_download_history_write()
                    && let Some(item) = self.downloads.borrow().get(id)
                {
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
                if self.storage_policy.allows_download_history_write() {
                    let model = self.downloads.borrow();
                    if let Some(item) = model.get(id)
                        && let Some(db) = item.db_id
                    {
                        self.storage.send(finish_job(db, item));
                    }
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
        if self.storage_policy.allows_download_history_write() {
            let tag = self.new_tag(QueryTarget::Startup);
            self.storage.send(Job::Clear { tag, what: ClearSelection { downloads: true, ..ClearSelection::default() } });
        }
        for tab in self.tabs_showing(InternalPage::Downloads) {
            self.send_downloads_page(tab, Capability::Downloads);
        }
        self.downloads_dirty = true;
        self.chrome_dirty = true;
    }

    // ------------------------------------------------------------------
    // Clear browsing data & Double-Confirmed Destructive Actions
    // ------------------------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    pub(super) fn clear_browsing_data(
        &mut self,
        reply: Option<(TabId, Capability)>,
        history: bool,
        cache: bool,
        cookies: bool,
        downloads: bool,
        favicons: bool,
        site_prefs: bool,
        range: ClearRange,
    ) {
        if self.clearing.is_some() {
            return; // already running
        }
        let cutoff = range.cutoff_since(unix_now());
        let clear_favicons = favicons || cache;
        let engine = cache || cookies;
        let db_pending = !self.is_private();
        let pending = u8::from(db_pending) + u8::from(engine);
        if pending == 0 {
            if let Some((tab, cap)) = reply {
                self.send_to_page(tab, cap, &json!({ "type": "cleared", "ok": true }));
            }
            return;
        }
        self.clearing = Some(ClearJob { reply, pending, ok: true, is_factory_reset: false });
        if db_pending {
            let tag = self.new_tag(QueryTarget::Clear);
            let what = ClearSelection {
                history,
                downloads,
                zoom: site_prefs,
                favicons: clear_favicons,
                bookmarks: false,
                since: cutoff,
            };
            self.storage.send(Job::Clear { tag, what });
        }
        if downloads {
            self.downloads.borrow_mut().clear_finished();
            self.stored_downloads.retain(|r| r.state == DownloadState::InProgress);
            self.downloads_dirty = true;
        }
        if clear_favicons {
            self.favicon_keys.clear();
            for id in self.tabs.tabs().iter().map(|t| t.id).collect::<Vec<_>>() {
                if let Some(t) = self.tabs.get_mut(id) {
                    t.favicon = None;
                }
            }
            self.chrome_dirty = true;
        }
        if site_prefs {
            self.zoom_levels.clear();
            let mut next = self.config.clone();
            next.privacy.paused_sites.clear();
            next.privacy.site_exceptions.clear();
            self.apply_config(next);
            if let Some((tab, cap)) = reply {
                self.send_page_state(tab, cap);
            }
        }
        if engine {
            let proxy = self.proxy.clone();
            let window = self.views.window_id();
            self.views.clear_data(
                ClearKinds { cache, cookies, since_epoch_secs: cutoff },
                Box::new(move |ok| {
                    let _ = proxy.send_event(UserEvent::DataCleared { window, ok });
                }),
            );
        }
    }

    pub(super) fn delete_all_bookmarks(&mut self, reply: Option<(TabId, Capability)>, confirm: &str) {
        if confirm.trim() != "DELETE" {
            tracing::warn!("rejected deleteAllBookmarks without DELETE confirmation token");
            return;
        }
        if self.is_private() {
            return;
        }
        self.bookmarks.clear();
        self.bookmark_urls.clear();
        self.chrome_dirty = true;
        let target = match reply {
            Some((tab, cap)) => QueryTarget::DeleteBookmarks(tab, cap),
            None => QueryTarget::Startup,
        };
        let tag = self.new_tag(target);
        self.storage.send(Job::Clear {
            tag,
            what: ClearSelection { bookmarks: true, ..ClearSelection::default() },
        });
    }

    pub(super) fn factory_reset(&mut self, reply: Option<(TabId, Capability)>, confirm: &str) {
        if confirm.trim() != "RESET" {
            tracing::warn!("rejected factoryReset without RESET confirmation token");
            return;
        }
        if self.clearing.is_some() {
            return;
        }
        self.bookmarks.clear();
        self.bookmark_urls.clear();
        self.zoom_levels.clear();
        self.favicon_keys.clear();
        self.temp_http_allowed.clear();
        self.downloads.borrow_mut().clear_finished();
        self.stored_downloads.clear();
        self.userscripts.rules.clear();
        let _ = std::fs::remove_file(self.paths.userscripts_file());
        self.apply_config(Config::default());

        let db_pending = !self.is_private();
        let pending = u8::from(db_pending) + 1;
        self.clearing = Some(ClearJob { reply, pending, ok: true, is_factory_reset: true });
        if db_pending {
            let tag = self.new_tag(QueryTarget::Clear);
            self.storage.send(Job::Clear {
                tag,
                what: ClearSelection {
                    history: true,
                    downloads: true,
                    zoom: true,
                    favicons: true,
                    bookmarks: true,
                    since: None,
                },
            });
        }
        let proxy = self.proxy.clone();
        let window = self.views.window_id();
        self.views.clear_data(
            ClearKinds { cache: true, cookies: true, since_epoch_secs: None },
            Box::new(move |ok| {
                let _ = proxy.send_event(UserEvent::DataCleared { window, ok });
            }),
        );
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
            if job.is_factory_reset {
                self.send_to_page(tab, cap, &json!({ "type": "factoryResetDone", "ok": job.ok }));
                self.send_page_state(tab, cap);
                self.send_userscripts(tab, cap);
            } else {
                self.send_to_page(tab, cap, &json!({ "type": "cleared", "ok": job.ok }));
            }
        }
    }

    // ------------------------------------------------------------------
    // Migration (Multi-browser import + Netscape HTML + Portable JSON)
    // ------------------------------------------------------------------

    pub(super) fn detect_browsers(&mut self, tab: TabId, cap: Capability) {
        self.detected_browsers = migration::detect_browsers();
        let list: Vec<serde_json::Value> = self
            .detected_browsers
            .iter()
            .map(|b| {
                json!({
                    "id": b.id,
                    "name": b.name,
                    "profileName": b.profile_name,
                    "hasBookmarks": b.has_bookmarks,
                    "hasHistory": b.has_history,
                })
            })
            .collect();
        self.send_to_page(tab, cap, &json!({ "type": "browsers", "browsers": list }));
    }

    pub(super) fn import_from_browser(
        &mut self,
        tab: TabId,
        cap: Capability,
        browser_id: &str,
        opts: ImportOptions,
    ) {
        if self.is_private() {
            return;
        }
        if self.detected_browsers.is_empty() {
            self.detected_browsers = migration::detect_browsers();
        }
        let Some(browser) = self.detected_browsers.iter().find(|b| b.id == browser_id).cloned() else {
            self.send_to_page(
                tab,
                cap,
                &json!({ "type": "importResult", "ok": false, "error": "Selected browser profile not found" }),
            );
            return;
        };
        let proxy = self.proxy.clone();
        let window = self.views.window_id();
        let existing_links = self.config.quick_links.clone();
        // Run safe temp-copy SQLite / JSON extraction on a single disposable thread.
        let _ = std::thread::Builder::new().name("migration".into()).spawn(move || {
            let mut bms = Vec::new();
            let mut hist = Vec::new();
            let mut err: Option<String> = None;

            match browser.family {
                BrowserFamily::Chromium => {
                    if opts.bookmarks || opts.quick_links {
                        let path = browser.profile_path.join("Bookmarks");
                        if path.is_file() {
                            match std::fs::read_to_string(&path)
                                .map_err(|e| e.to_string())
                                .and_then(|s| migration::parse_chromium_bookmarks_json(&s))
                            {
                                Ok(v) => bms = v,
                                Err(e) => err = Some(e),
                            }
                        }
                    }
                    if opts.history || opts.quick_links {
                        let path = browser.profile_path.join("History");
                        if path.is_file() {
                            match migration::read_chromium_history(&path, migration::MAX_IMPORT_HISTORY) {
                                Ok(v) => hist = v,
                                Err(e) => err = Some(e),
                            }
                        }
                    }
                }
                BrowserFamily::Gecko => {
                    let places = browser.profile_path.join("places.sqlite");
                    if places.is_file() {
                        if opts.bookmarks || opts.quick_links {
                            match migration::read_firefox_bookmarks(&places) {
                                Ok(v) => bms = v,
                                Err(e) => err = Some(e),
                            }
                        }
                        if opts.history || opts.quick_links {
                            match migration::read_firefox_history(&places, migration::MAX_IMPORT_HISTORY) {
                                Ok(v) => hist = v,
                                Err(e) => err = Some(e),
                            }
                        }
                    }
                }
            }

            let new_links = if opts.quick_links {
                let remaining = crate::config::MAX_QUICK_LINKS.saturating_sub(existing_links.len());
                migration::extract_top_quick_links(&hist, &bms, &existing_links, remaining)
            } else {
                Vec::new()
            };
            let bm_rows: Vec<(String, String, i64)> =
                if opts.bookmarks { bms.into_iter().map(|b| (b.url, b.title, b.added_at)).collect() } else { Vec::new() };
            let hist_rows: Vec<(String, String, i64, i64)> = if opts.history {
                hist.into_iter().map(|h| (h.url, h.title, h.visit_count, h.last_visit)).collect()
            } else {
                Vec::new()
            };
            let _ = proxy.send_event(UserEvent::MigrationLoaded {
                window,
                tab,
                cap,
                payload: Box::new(MigrationPayload {
                    bookmarks: bm_rows,
                    history: hist_rows,
                    quick_links: new_links,
                    error: err,
                }),
            });
        });
    }

    pub(super) fn on_migration_loaded(&mut self, tab: TabId, cap: Capability, payload: MigrationPayload) {
        if let Some(err) = payload.error
            && payload.bookmarks.is_empty()
            && payload.history.is_empty()
            && payload.quick_links.is_empty()
        {
            self.send_to_page(tab, cap, &json!({ "type": "importResult", "ok": false, "error": err }));
            return;
        }
        let added_links = payload.quick_links.len();
        if added_links > 0 {
            let mut next = self.config.clone();
            next.quick_links.extend(payload.quick_links);
            self.apply_config(next);
        }
        let tag = self.new_tag(QueryTarget::ImportReply { tab, cap, quick_links_added: added_links });
        self.storage.send(Job::ImportBatch {
            tag,
            bookmarks: payload.bookmarks,
            history: payload.history,
        });
    }

    pub(super) fn export_bookmarks_html(&self, tab: TabId, cap: Capability) {
        let html = migration::export_netscape_html(&self.bookmarks);
        let dir = downloads::download_dir(&self.config.downloads.folder);
        let res = std::fs::create_dir_all(&dir).and_then(|()| {
            let path = downloads::unique_path(&dir, "bookmarks.html", |p| p.exists(), &std::collections::HashSet::new());
            crate::config::write_atomic(&path, html.as_bytes()).map(|()| path)
        });
        match res {
            Ok(path) => self.send_to_page(
                tab,
                cap,
                &json!({ "type": "exportResult", "ok": true, "path": path.display().to_string() }),
            ),
            Err(e) => {
                self.send_to_page(tab, cap, &json!({ "type": "exportResult", "ok": false, "error": e.to_string() }))
            }
        }
    }

    pub(super) fn import_bookmarks_html(&mut self, tab: TabId, cap: Capability, html: &str) {
        if self.is_private() {
            return;
        }
        let parsed = migration::import_netscape_html(html);
        let rows: Vec<(String, String, i64)> = parsed.into_iter().map(|b| (b.url, b.title, b.added_at)).collect();
        let tag = self.new_tag(QueryTarget::ImportReply { tab, cap, quick_links_added: 0 });
        self.storage.send(Job::ImportBatch { tag, bookmarks: rows, history: Vec::new() });
    }

    pub(super) fn export_portable_config(&self, tab: TabId, cap: Capability) {
        let scripts_val = serde_json::to_value(&self.userscripts.rules).unwrap_or(serde_json::Value::Array(Vec::new()));
        let json_str = match migration::export_portable_json(&self.config, &scripts_val) {
            Ok(s) => s,
            Err(e) => {
                self.send_to_page(tab, cap, &json!({ "type": "exportResult", "ok": false, "error": e }));
                return;
            }
        };
        let dir = downloads::download_dir(&self.config.downloads.folder);
        let res = std::fs::create_dir_all(&dir).and_then(|()| {
            let path =
                downloads::unique_path(&dir, "settings-backup.json", |p| p.exists(), &std::collections::HashSet::new());
            crate::config::write_atomic(&path, json_str.as_bytes()).map(|()| path)
        });
        match res {
            Ok(path) => self.send_to_page(
                tab,
                cap,
                &json!({ "type": "exportResult", "ok": true, "path": path.display().to_string() }),
            ),
            Err(e) => {
                self.send_to_page(tab, cap, &json!({ "type": "exportResult", "ok": false, "error": e.to_string() }))
            }
        }
    }

    pub(super) fn import_portable_config(&mut self, tab: TabId, cap: Capability, raw: &str) {
        match migration::import_portable_json(raw) {
            Ok((imported_cfg, scripts_val)) => {
                self.apply_config(imported_cfg);
                if let Ok(rules) = serde_json::from_value::<Vec<UserScriptRule>>(scripts_val) {
                    self.save_userscripts(tab, cap, rules);
                }
                self.send_to_page(tab, cap, &json!({ "type": "portableImported", "ok": true }));
                self.send_page_state(tab, cap);
            }
            Err(e) => {
                self.send_to_page(tab, cap, &json!({ "type": "portableImported", "ok": false, "error": e }));
            }
        }
    }

    // ------------------------------------------------------------------
    // Userscripts & Custom CSS
    // ------------------------------------------------------------------

    pub(super) fn send_userscripts(&self, tab: TabId, cap: Capability) {
        self.send_to_page(tab, cap, &json!({ "type": "userscripts", "rules": self.userscripts.rules }));
    }

    pub(super) fn save_userscripts(&mut self, tab: TabId, cap: Capability, rules: Vec<UserScriptRule>) {
        self.userscripts.rules = rules;
        self.userscripts.sanitize();
        if self.storage_policy.allows_config_write() {
            self.save_file(self.paths.userscripts_file(), &self.userscripts);
        }
        self.send_userscripts(tab, cap);
    }

    // ------------------------------------------------------------------
    // Lightweight Update Checker
    // ------------------------------------------------------------------

    pub(super) fn visible_update(&self) -> Option<&updater::UpdateInfo> {
        self.config
            .updates
            .cached_latest
            .as_ref()
            .filter(|info| updater::is_visible_update(&self.config.updates, branding::APP_VERSION, info))
    }

    pub(super) fn start_update_check(&mut self, manual: bool, reply: Option<(TabId, Capability)>) {
        if self.update_checking {
            return;
        }
        self.update_checking = true;
        let current = branding::APP_VERSION.to_string();
        let etag = self.config.updates.etag.clone();
        let proxy = self.proxy.clone();
        let window = self.views.window_id();
        updater::spawn_check(current, etag, move |outcome| {
            let _ = proxy.send_event(UserEvent::UpdateChecked { window, manual, reply, outcome });
        });
    }

    pub(super) fn on_update_checked(
        &mut self,
        manual: bool,
        reply: Option<(TabId, Capability)>,
        outcome: UpdateOutcome,
    ) {
        self.update_checking = false;
        let now = unix_now();
        let mut config_changed = false;
        let status_payload = match outcome {
            UpdateOutcome::UpdateAvailable { info, etag } => {
                self.config.updates.last_checked = now;
                if let Some(tag) = etag {
                    self.config.updates.etag = tag;
                }
                self.config.updates.cached_latest = Some(info.clone());
                config_changed = true;
                self.chrome_dirty = true;
                json!({ "type": "updateStatus", "status": "available", "info": info })
            }
            UpdateOutcome::UpToDate { etag } => {
                self.config.updates.last_checked = now;
                if let Some(tag) = etag {
                    self.config.updates.etag = tag;
                }
                self.config.updates.cached_latest = None;
                config_changed = true;
                self.chrome_dirty = true;
                json!({ "type": "updateStatus", "status": "upToDate" })
            }
            UpdateOutcome::NotModified => {
                self.config.updates.last_checked = now;
                config_changed = true;
                if let Some(info) = self.visible_update().cloned() {
                    json!({ "type": "updateStatus", "status": "available", "info": info })
                } else {
                    json!({ "type": "updateStatus", "status": "upToDate" })
                }
            }
            UpdateOutcome::Error(err) => {
                tracing::debug!("update check failed: {err}");
                json!({ "type": "updateStatus", "status": "error", "error": err })
            }
        };
        if config_changed && self.storage_policy.allows_config_write() {
            self.save_file(self.paths.config_file(), &self.config);
        }
        if manual && let Some((tab, cap)) = reply {
            self.send_to_page(tab, cap, &status_payload);
        }
    }

    pub(super) fn skip_update_version(&mut self, version: String) {
        let mut next = self.config.clone();
        next.updates.skipped_version = version.trim().to_string();
        self.apply_config(next);
        for tab in self.tabs_showing(InternalPage::Settings) {
            self.send_page_state(tab, Capability::Settings);
        }
    }

    pub(super) fn open_update_release(&mut self) {
        let url = self
            .visible_update()
            .map(|u| u.release_url.clone())
            .filter(|u| u.starts_with("https://"))
            .unwrap_or_else(branding::releases_page_url);
        self.open_tab(&url, Placement::End);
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

    #[test]
    fn warning_target_url_extracts_cleanly() {
        let u = format!("{}://https-warning?url=http%3A%2F%2Fexample.com%2Fpath", branding::PROTOCOL_SCHEME);
        assert_eq!(extract_warning_target(&u), "http://example.com/path");
        assert_eq!(extract_warning_target(&branding::internal_url("https-warning")), "");
    }
}
