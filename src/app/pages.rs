//! Internal pages (Settings, History, Bookmarks, Downloads, About, HttpsWarning),
//! answers from the storage thread, downloads, migration, userscripts, updater,
//! and granular double-confirmed data clearing.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::json;

use super::{
    Browser, ClearJob, DownloadNotice, KeyringRequest, MigrationPayload, PendingDownloadRequest, QueryTarget,
    UserEvent, is_new_tab, maybe_shrink_map,
};
use crate::config::{Config, StartupBehavior};
use crate::customization;
use crate::downloader::{self, DownloadRequest, DownloaderEvent};
use crate::downloads::{self, DownloadItem};
use crate::energy;
use crate::i18n;
use crate::ipc::{self, Capability, ClearRange, IpcMessage, Source};
use crate::migration::{self, AdvancedImportOptions, BrowserFamily, BrowserPreview, DuplicatePolicy, HistoryRange, ImportOptions};
use crate::platform::{self, ClearKinds};
use crate::protocol::{self, InternalPage};
use crate::startup;
use crate::storage::{Answer, ClearSelection, DownloadRecord, DownloadState, ImportBatchSummary, Job, StorageEvent, unix_now};
use crate::tabs::TabId;
use crate::uninstaller::{self, UninstallError};
use crate::userscripts::UserScriptRule;
use crate::vault::{ContactProfile, DocumentEntry, OpenError, PasswordEntry, PaymentMethod, Vault, VaultCounts};

/// History entries per page (the History page loads more on scroll).
pub(super) const HISTORY_PAGE: usize = 100;
/// Stored downloads shown on the Downloads page.
pub(super) const DOWNLOADS_PAGE: usize = 200;

/// A session download as the UI sees it (`s<n>` ids). Why it failed is said in the language of now.
pub(super) fn download_json(item: &DownloadItem, language: &str) -> serde_json::Value {
    json!({
        "id": format!("s{}", item.id),
        "fileName": item.file_name,
        "url": item.url,
        "state": item.state,
        "received": item.received,
        "total": item.total,
        "speedBps": item.speed_bps,
        "etaSecs": item.eta_secs,
        "segments": item.segments,
        "accelerated": item.accelerated,
        "canPause": item.can_pause,
        "openWhenDone": item.open_when_done,
        "error": item.error.as_deref().map(|e| downloader::reason_text(language, e)),
    })
}

pub(super) fn record_json(record: &DownloadRecord) -> serde_json::Value {
    json!({
        "id": format!("d{}", record.id),
        "fileName": record.file_name,
        "url": record.url,
        "state": record.state,
        "received": record.received,
        "total": record.total,
        "startedAt": record.started_at,
        "openWhenDone": false,
        "error": serde_json::Value::Null,
    })
}

/// `s12` -> session 12, `d7` -> stored 7.
enum DownloadRef {
    Session(u64),
    Stored(i64),
}

fn export_result(kind: &str, saved: std::io::Result<PathBuf>) -> serde_json::Value {
    match saved {
        Ok(path) => json!({ "type": kind, "ok": true, "path": path.display().to_string() }),
        Err(e) => json!({ "type": kind, "ok": false, "error": e.to_string() }),
    }
}

fn parse_download_id(id: &str) -> Option<DownloadRef> {
    let (kind, n) = id.split_at_checked(1)?;
    match kind {
        "s" => n.parse().ok().map(DownloadRef::Session),
        "d" => n.parse().ok().map(DownloadRef::Stored),
        _ => None,
    }
}

/// Extract the `url` query parameter from `gunwale://https-warning?url=...`.
fn extract_warning_target(tab_url: &str) -> String {
    let Some((_, query)) = tab_url.split_once('?') else { return String::new() };
    for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
        if k == "url" {
            return v.into_owned();
        }
    }
    String::new()
}

/// Letters kept of the notes on the New Tab page.
const NOTES_LIMIT: usize = 16_384;

impl Browser {
    // ------------------------------------------------------------------
    // Page state, replies, and live locale broadcast
    // ------------------------------------------------------------------

    /// The settings that the engine takes up at the next start.
    fn waiting_for_restart(&self) -> Vec<&'static str> {
        let (now, next) = (self.engine_switches, self.config.engine_switches());
        [
            ("hardwareAcceleration", now.hardware_acceleration != next.hardware_acceleration),
            ("captureVideos", now.capture_videos != next.capture_videos),
            ("shareSites", now.share_sites != next.share_sites),
            ("smartScreen", now.smart_screen != next.smart_screen),
        ]
        .into_iter()
        .filter_map(|(name, waits)| waits.then_some(name))
        .collect()
    }

    pub(super) fn page_state(&self, tab: TabId, cap: Capability) -> serde_json::Value {
        let stats = json!({
            "tabs": self.tabs.len(),
            "awake": self.views.awake_count(),
            "sleeping": self.tabs.sleeping_count(),
            "blocked": self.adblock.blocked_count(),
            "blockedNetwork": self.adblock.blocked_network_count(),
            "blockedCosmetic": self.adblock.blocked_cosmetic_count(),
            "memorySaver": self.config.performance.memory_saver,
            "sleepAfter": self.config.performance.sleep_after,
        });
        let appearance = self.appearance_payload();
        let energy_active = self.energy_saver_active();
        match cap {
            Capability::Settings => json!({
                "type": "state",
                "config": self.config,
                "shortcuts": crate::keys::list(&self.config.language),
                "appearance": appearance,
                "stats": stats,
                "restartRequired": self.waiting_for_restart(),
                "defaultDownloadFolder": downloads::download_dir("").display().to_string(),
                "update": self.update_status(),
                "isPrivate": self.is_private(),
                "latestImportBatch": self.latest_import_batch,
                "wallpaperUrl": self.config.new_tab.has_wallpaper.then(|| protocol::wallpaper_url(self.wallpaper_version)),
                "powerStatus": self.power_status,
                "energySaverActive": energy_active,
                "availableEnergyModes": energy::available_modes(self.power_status.has_battery),
                "autostartEnabled": startup::is_autostart_enabled(),
                "autostartBlocked": startup::is_autostart_blocked_by_os(),
                "adblockSources": crate::adblock::sources_for_tier(self.config.adblock.tier),
                "adblockRuleCount": self.adblock.active_rule_count(),
            }),
            Capability::Welcome => json!({
                "type": "state",
                "config": self.config,
                "appearance": appearance,
                "stats": stats,
                "defaultDownloadFolder": downloads::download_dir("").display().to_string(),
                "isPrivate": self.is_private(),
                "latestImportBatch": self.latest_import_batch,
                "powerStatus": self.power_status,
                "energySaverActive": energy_active,
                "availableEnergyModes": energy::available_modes(self.power_status.has_battery),
                "autostartEnabled": startup::is_autostart_enabled(),
                "autostartBlocked": startup::is_autostart_blocked_by_os(),
                "adblockSources": crate::adblock::sources_for_tier(self.config.adblock.tier),
                "adblockRuleCount": self.adblock.active_rule_count(),
            }),
            Capability::About => json!({
                "type": "state",
                "appearance": appearance,
                "stats": stats,
                "update": self.update_status(),
            }),
            Capability::HttpsWarning => {
                let target = self.tabs.get(tab).map(|t| extract_warning_target(&t.url)).unwrap_or_default();
                json!({
                    "type": "state",
                    "appearance": appearance,
                    "targetUrl": target,
                })
            }
            Capability::History | Capability::Bookmarks | Capability::Downloads => json!({
                "type": "state",
                "appearance": appearance,
                "isPrivate": self.is_private(),
            }),
            Capability::Passwords => json!({
                "type": "state",
                "appearance": appearance,
                "isPrivate": self.is_private(),
                "autofill": self.config.autofill,
            }),
            Capability::Stats => json!({
                "type": "state",
                "appearance": appearance,
                "isPrivate": self.is_private(),
            }),
            Capability::ErrorPage => self.error_state_payload(tab),
            Capability::Chrome | Capability::Overlay | Capability::Web => json!({ "type": "state" }),
        }
    }

    pub(super) fn error_state_payload(&self, tab: TabId) -> serde_json::Value {
        let appearance = self.appearance_payload();
        if let Some(info) = self.tab_errors.get(&tab) {
            json!({
                "type": "errorState",
                "appearance": appearance,
                "url": info.url,
                "host": info.host,
                "code": info.code,
                "category": info.category,
                "cleanTargetUrl": info.clean_target_url,
                "cleanTargetHost": info.clean_target_host,
                "isAdRedirect": info.is_ad_redirect,
            })
        } else {
            json!({
                "type": "errorState",
                "appearance": appearance,
                "url": "",
                "host": "",
                "code": "ERR_FAILED",
                "category": "conn",
                "cleanTargetUrl": serde_json::Value::Null,
                "cleanTargetHost": serde_json::Value::Null,
                "isAdRedirect": false,
            })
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
        let meta = i18n::meta_json(lang);
        let chrome_strings = i18n::locale_for_page(lang, Some(InternalPage::Chrome));
        self.views.eval_chrome(&format!(
            "window.mb && window.mb.setLocale && window.mb.setLocale({chrome_strings}, {meta});"
        ));
        if self.views.overlay_exists() {
            let overlay_strings = i18n::locale_for_page(lang, Some(InternalPage::Overlay));
            self.views.eval_overlay(&format!(
                "window.ov && window.ov.setLocale && window.ov.setLocale({overlay_strings}, {meta});"
            ));
        }
        for t in self.tabs.tabs() {
            if self.views.has_view(t.id) {
                let view_url = self.views.view(t.id).and_then(|v| v.url().ok()).unwrap_or_else(|| t.url.clone());
                if protocol::loads_in_internal_view(&view_url) {
                    let strings = i18n::locale_for_page(lang, protocol::page_of(&view_url));
                    let msg = json!({ "type": "locale", "strings": strings, "meta": meta });
                    self.views.eval_tab(t.id, &format!("window.mbReceive && window.mbReceive({msg});"));
                }
            }
        }
    }

    /// The keys of a command changed: the bar writes them in its tooltips.
    pub(super) fn show_new_keys(&self) {
        let meta = i18n::meta_json(&self.config.language);
        self.views.eval_chrome(&format!("window.mb && window.mb.setLocale && window.mb.setLocale(null, {meta});"));
    }

    /// Tabs currently showing an internal page.
    pub(super) fn tabs_showing(&self, page: InternalPage) -> Vec<TabId> {
        self.tabs
            .tabs()
            .iter()
            .filter(|t| {
                self.views.has_view(t.id)
                    && (protocol::page_of(&t.url) == Some(page)
                        || (page == InternalPage::Error && self.tab_errors.contains_key(&t.id)))
            })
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
                    self.send_to_page(
                        tab,
                        cap,
                        &json!({ "type": "bookmarks", "items": list, "folders": self.bookmark_folders }),
                    );
                }
                _ => {
                    self.bookmark_urls = list.iter().map(|b| b.url.clone()).collect();
                    self.bookmarks = list;
                    self.chrome_dirty = true;
                }
            },
            Answer::BookmarkFolders(folders) => {
                self.bookmark_folders = folders.clone();
                if let Some(QueryTarget::Page(tab, cap)) = target {
                    self.send_to_page(tab, cap, &json!({ "type": "bookmarkFolders", "folders": folders }));
                }
            }
            Answer::Totals { blocked, memory_saved_bytes } => {
                self.views.eval_chrome(&format!("window.mbNtp && window.mbNtp.showSummary({blocked}, {memory_saved_bytes});"));
            }
            Answer::LatestImportBatch(summary) => {
                self.latest_import_batch = summary.clone();
                if let Some(QueryTarget::Page(tab, cap)) = target {
                    self.send_to_page(tab, cap, &json!({ "type": "latestImportBatch", "batch": summary }));
                }
            }
            Answer::ImportBatchV3 {
                batch_id,
                bookmarks_added,
                folders_added,
                duplicates_skipped,
                history_added,
                history_skipped,
            } => {
                if let Some(QueryTarget::ImportReplyV3 {
                    tab,
                    cap,
                    source_name,
                    quick_links_added,
                    search_engines_found,
                    errors,
                }) = target
                {
                    let summary = ImportBatchSummary {
                        id: batch_id.clone(),
                        source_name,
                        created_at: unix_now(),
                        bookmarks_count: bookmarks_added,
                        folders_count: folders_added,
                        history_count: history_added,
                        quick_links_count: quick_links_added,
                        search_engines_count: search_engines_found,
                    };
                    self.latest_import_batch = Some(summary.clone());
                    self.send_to_page(
                        tab,
                        cap,
                        &json!({
                            "type": "importResult",
                            "ok": true,
                            "batchId": batch_id,
                            "bookmarksImported": bookmarks_added,
                            "bookmarksSkipped": duplicates_skipped,
                            "foldersAdded": folders_added,
                            "historyImported": history_added,
                            "historySkipped": history_skipped,
                            "quickLinksAdded": quick_links_added,
                            "searchEnginesFound": search_engines_found,
                            "errors": errors,
                            "latestImportBatch": summary,
                        }),
                    );
                }
            }
            Answer::ImportUndone(undone) => {
                if self.latest_import_batch.as_ref().is_some_and(|b| b.id == undone.batch_id) {
                    self.latest_import_batch = None;
                }
                if let Some(QueryTarget::Page(tab, cap)) = target {
                    self.send_to_page(tab, cap, &json!({ "type": "importUndone", "ok": true, "result": undone }));
                }
            }
            Answer::Suggest { text, items, inline } => self.show_suggestions(&text, items, inline),
            Answer::Bookmarked { .. } => {}
            Answer::Downloads(records) => {
                self.stored_downloads = records;
                match target {
                    Some(QueryTarget::Page(tab, cap)) => self.send_downloads_page(tab, cap),
                    Some(QueryTarget::DownloadsPopover)
                        if self.overlay.panel == Some(super::overlay::PanelKind::Downloads) =>
                    {
                        self.overlay.refresh_pending = true;
                    }
                    _ => {}
                }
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
                if let Some(item) =
                    model.get(local).filter(|d| !matches!(d.state, DownloadState::InProgress | DownloadState::Paused))
                {
                    self.storage.send(finish_job(id, item));
                }
            }
            Answer::BookmarksChanged => {
                if !self.is_private() {
                    self.query(QueryTarget::BookmarkCache, crate::storage::Query::Bookmarks { text: String::new() });
                    self.query(QueryTarget::BookmarkCache, crate::storage::Query::BookmarkFolders);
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
            Answer::StatsLoaded(snap) => self.on_stats_loaded(*snap),
            Answer::StatsReset => self.on_stats_reset(),
        }
    }

    pub(super) fn on_stats_loaded(&mut self, mut snap: crate::stats::StatsSnapshot) {
        snap.live_rust_ram_bytes = crate::stats::current_process_ram_bytes();
        snap.live_awake_tabs = self.views.awake_count();
        snap.live_sleeping_tabs = self.tabs.sleeping_count();
        for d in &mut snap.top_visited_domains {
            if let Some(key) = d.favicon.take() {
                d.favicon = Some(protocol::favicon_url(&key));
            }
        }
        let mut stats_val = serde_json::to_value(&snap).unwrap_or_else(|_| json!({}));
        if let Some(obj) = stats_val.as_object_mut() {
            if let Some(top_visited) = obj.get("topVisitedDomains").cloned() {
                obj.entry("topSites".to_string()).or_insert(top_visited);
            }
            obj.entry("timeSavedMs".to_string()).or_insert_with(|| json!(snap.estimated_time_saved_ms));
            obj.entry("days".to_string()).or_insert_with(|| json!(snap.days_in_range));
        }
        let payload = json!({
            "type": "statsData",
            "appearance": self.appearance_payload(),
            "stats": stats_val,
        });
        for tab in self.tabs_showing(InternalPage::Stats) {
            self.send_to_page(tab, Capability::Stats, &payload);
        }
    }

    pub(super) fn on_stats_reset(&mut self) {
        let payload = json!({ "type": "statsReset", "ok": true });
        for tab in self.tabs_showing(InternalPage::Stats) {
            self.send_to_page(tab, Capability::Stats, &payload);
        }
        self.request_stats(self.last_stats_range);
    }

    /// Off the event loop: a package of the system asks for the password first.
    pub(super) fn uninstall_app(&mut self, reply: Option<(TabId, Capability)>, delete_data: bool) {
        let (window, proxy, paths) = (self.views.window_id(), self.proxy.clone(), self.paths.clone());
        let started = std::thread::Builder::new().name("uninstall".into()).spawn(move || {
            let result = uninstaller::launch_uninstall(delete_data, &paths);
            let _ = proxy.send_event(UserEvent::UninstallStarted { window, reply, result });
        });
        if let Err(e) = started {
            self.on_uninstall_failed(reply, &UninstallError::Failed(e.to_string()));
        }
    }

    pub(super) fn on_uninstall_failed(&mut self, reply: Option<(TabId, Capability)>, error: &UninstallError) {
        tracing::warn!("the browser was not removed: {error}");
        if let Some((tab, cap)) = reply {
            let payload = json!({
                "type": "uninstallResult",
                "ok": false,
                "errorKey": error.i18n_key(),
                "error": error.to_string(),
            });
            self.send_to_page(tab, cap, &payload);
        }
    }

    // ------------------------------------------------------------------
    // Downloads
    // ------------------------------------------------------------------

    fn send_downloads_page(&self, tab: TabId, cap: Capability) {
        let model = self.downloads.borrow();
        let lang = &self.config.language;
        let session: Vec<serde_json::Value> = model.items().iter().map(|d| download_json(d, lang)).collect();
        let in_session: Vec<i64> = model.items().iter().filter_map(|d| d.db_id).collect();
        let stored: Vec<serde_json::Value> =
            self.stored_downloads.iter().filter(|r| !in_session.contains(&r.id)).map(record_json).collect();
        let items: Vec<serde_json::Value> = session.into_iter().chain(stored).collect();
        self.send_to_page(tab, cap, &json!({ "type": "downloads", "items": items }));
    }

    pub(super) fn start_save_as_download(&mut self, req: PendingDownloadRequest) {
        let dir = downloads::download_dir(&self.config.downloads.folder);
        #[cfg(target_os = "windows")]
        {
            let hwnd = self.views.hwnd_raw();
            let suggested = downloads::sanitize_file_name(&req.suggested_name);
            let default_dir = dir.is_dir().then_some(dir);
            let proxy = self.proxy.clone();
            let window = self.views.window_id();
            let _ = std::thread::Builder::new().name("gw-ctx-save-dialog".into()).spawn(move || {
                let chosen_path = platform::pick_save_file_off_thread(hwnd, default_dir, suggested);
                let _ = proxy.send_event(UserEvent::Download {
                    window,
                    notice: DownloadNotice::SaveChosen { request: req, chosen_path },
                });
            });
        }
        #[cfg(not(target_os = "windows"))]
        {
            let suggested = downloads::sanitize_file_name(&req.suggested_name);
            if let Some(dest) = self.views.pick_save_file(dir.is_dir().then_some(dir.as_path()), &suggested) {
                self.start_accelerated_download(req, dest);
            }
        }
    }

    pub(super) fn on_download_requested(&mut self, req: PendingDownloadRequest) {
        let dir = downloads::download_dir(&self.config.downloads.folder);
        if self.config.downloads.ask_before_download {
            let hwnd = self.views.hwnd_raw();
            let suggested = downloads::sanitize_file_name(&req.suggested_name);
            let default_dir = dir.is_dir().then_some(dir);
            let proxy = self.proxy.clone();
            let window = self.views.window_id();
            let _ = std::thread::Builder::new().name("gw-save-dialog".into()).spawn(move || {
                let chosen_path = platform::pick_save_file_off_thread(hwnd, default_dir, suggested);
                let _ = proxy.send_event(UserEvent::Download {
                    window,
                    notice: DownloadNotice::SaveChosen { request: req, chosen_path },
                });
            });
            return;
        }
        if let Err(e) = downloads::prepare_folder(&dir) {
            tracing::warn!("no files can be saved in the downloads folder: {e}");
            self.on_download(DownloadNotice::NoFolder { request: req });
            return;
        }
        let dest = self.downloads.borrow().reserve_unique_path(&dir, &req.suggested_name, &req.url, downloads::is_taken);
        self.start_accelerated_download(req, dest);
    }

    pub(super) fn on_blob_download_ask_path(&mut self, token: u64, suggested_name: String) {
        let dir = downloads::download_dir(&self.config.downloads.folder);
        let hwnd = self.views.hwnd_raw();
        let suggested = downloads::sanitize_file_name(&suggested_name);
        let default_dir = dir.is_dir().then_some(dir);
        let proxy = self.proxy.clone();
        let window = self.views.window_id();
        let _ = std::thread::Builder::new().name("gw-blob-save".into()).spawn(move || {
            let chosen_path = platform::pick_save_file_off_thread(hwnd, default_dir, suggested);
            let _ = proxy.send_event(UserEvent::Download {
                window,
                notice: DownloadNotice::BlobSaveChosen { token, chosen_path },
            });
        });
    }

    fn remember_download_request(&mut self, id: u64, req: PendingDownloadRequest) {
        self.download_requests.insert(id, req);
        if self.download_requests.len() > downloads::MAX_SESSION_ITEMS {
            let keep: std::collections::HashSet<u64> =
                self.downloads.borrow().items().iter().map(|d| d.id).collect();
            self.download_requests.retain(|k, _| keep.contains(k));
            while self.download_requests.len() > downloads::MAX_SESSION_ITEMS {
                let Some(&oldest) = self.download_requests.keys().min() else { break };
                self.download_requests.remove(&oldest);
            }
            maybe_shrink_map(&mut self.download_requests);
        }
    }

    fn prune_download_requests(&mut self) {
        let keep: std::collections::HashSet<u64> = self.downloads.borrow().items().iter().map(|d| d.id).collect();
        self.download_requests.retain(|k, _| keep.contains(k));
        maybe_shrink_map(&mut self.download_requests);
    }

    fn notify_download_started(&self) {
        if !self.fullscreen {
            self.views.eval_chrome("window.mb && window.mb.onDownloadStarted && window.mb.onDownloadStarted();");
        }
    }

    fn start_accelerated_download(&mut self, req: PendingDownloadRequest, dest_path: PathBuf) {
        let accelerated = self.config.downloads.accelerated;
        let connections = self.config.downloads.accel_connections;
        let id = self.downloads.borrow_mut().start_at(&req.url, dest_path.clone(), req.total_bytes, accelerated);
        self.remember_download_request(id, req.clone());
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
        let dl_req = DownloadRequest {
            id,
            url: req.url,
            dest_path,
            user_agent: req.user_agent,
            referer: req.referer,
            cookies: req.cookies,
            accelerated,
            connections,
            min_multipart_bytes: downloader::MIN_MULTIPART_BYTES,
        };
        let proxy = self.proxy.clone();
        let window = self.views.window_id();
        let ctrl = downloader::spawn(dl_req, move |ev| {
            let notice = match ev {
                DownloaderEvent::Progress { id, received, total, speed_bps, eta_secs, segments } => {
                    DownloadNotice::AccelProgress { id, received, total, speed_bps, eta_secs, segments }
                }
                DownloaderEvent::Finished { id, success, cancelled, final_path, total, error } => {
                    DownloadNotice::AccelFinished { id, success, cancelled, final_path, total, error }
                }
            };
            let _ = proxy.send_event(UserEvent::Download { window, notice });
        });
        self.active_downloads.insert(id, ctrl);
        self.downloads.borrow_mut().allow_pause(id);
        self.notify_download_started();
        self.downloads_dirty = true;
        self.chrome_dirty = true;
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
                self.notify_download_started();
            }
            DownloadNotice::Progress(_) => {}
            DownloadNotice::Picture { url, saved } => {
                let id = {
                    let mut model = self.downloads.borrow_mut();
                    match saved {
                        Ok((path, bytes)) => {
                            let id = model.start_at(&url, path.clone(), Some(bytes), false);
                            model.progress(id, bytes, Some(bytes));
                            model.finish(id, true, Some(path));
                            id
                        }
                        Err(error) => {
                            // No address: there is nothing to download again.
                            let dir = downloads::download_dir(&self.config.downloads.folder);
                            let (id, _) = model.start("", &dir, "", |_| false);
                            model.finish(id, false, None);
                            model.set_error(id, Some(error));
                            id
                        }
                    }
                };
                self.on_download(DownloadNotice::Started(id));
                self.on_download(DownloadNotice::Finished(id));
                return;
            }
            DownloadNotice::NoFolder { request } => {
                let dir = downloads::download_dir(&self.config.downloads.folder);
                let error = format!("{}{}", downloader::NO_FOLDER, dir.display());
                let id = {
                    let mut model = self.downloads.borrow_mut();
                    let (id, _) = model.start(&request.url, &dir, &request.suggested_name, |_| false);
                    model.finish(id, false, None);
                    model.set_error(id, Some(error));
                    id
                };
                self.remember_download_request(id, request);
                self.on_download(DownloadNotice::Started(id));
                self.on_download(DownloadNotice::Finished(id));
                return;
            }
            DownloadNotice::Finished(id) => {
                let (completed_stat, open_path) = {
                    let mut model = self.downloads.borrow_mut();
                    if self.storage_policy.allows_download_history_write()
                        && let Some(item) = model.get(id)
                        && let Some(db) = item.db_id
                    {
                        self.storage.send(finish_job(db, item));
                    }
                    let stat = model.get(id).filter(|it| it.state == DownloadState::Completed).map(|it| {
                        (it.file_name.clone(), it.total.unwrap_or(it.received), it.speed_bps, it.accelerated)
                    });
                    let open_when_done = model.take_open_when_done(id);
                    let path = (stat.is_some() && open_when_done)
                        .then(|| model.get(id).map(|it| it.path.clone()))
                        .flatten();
                    (stat, path)
                };
                if let Some((file_name, bytes, speed_bps, accelerated)) = completed_stat {
                    let peak = self.download_peak_speed.remove(&id).unwrap_or(speed_bps).max(speed_bps);
                    self.stats.record_download_completed(&file_name, bytes, speed_bps, peak, accelerated);
                } else {
                    self.download_peak_speed.remove(&id);
                }
                maybe_shrink_map(&mut self.download_peak_speed);
                if let Some(path) = open_path
                    && path.is_file()
                {
                    platform::open_path(&path);
                }
                if self.config.downloads.show_panel_on_complete && self.overlay.panel.is_none() {
                    self.views.eval_chrome(
                        "window.mb && window.mb.onDownloadComplete && window.mb.onDownloadComplete();",
                    );
                }
            }
            DownloadNotice::SaveChosen { request, chosen_path } => {
                if let Some(dest) = chosen_path {
                    self.start_accelerated_download(request, dest);
                }
                return;
            }
            DownloadNotice::BlobSaveChosen { token, chosen_path } => {
                platform::complete_blob_download(token, chosen_path);
                return;
            }
            DownloadNotice::AccelProgress { id, received, total, speed_bps, eta_secs, segments } => {
                let peak = self.download_peak_speed.entry(id).or_insert(0);
                *peak = (*peak).max(speed_bps);
                self.downloads.borrow_mut().progress_detailed(id, received, total, speed_bps, eta_secs, segments);
            }
            DownloadNotice::AccelFinished { id, success, cancelled, final_path, total, error } => {
                self.active_downloads.remove(&id);
                maybe_shrink_map(&mut self.active_downloads);
                let (completed_stat, open_path) = {
                    let mut model = self.downloads.borrow_mut();
                    if cancelled {
                        model.cancel(id);
                    } else {
                        if let Some(t) = total {
                            let cur = if success { t } else { model.get(id).map_or(0, |d| d.received) };
                            model.progress(id, cur, Some(t));
                        }
                        model.finish(id, success, final_path);
                        model.set_error(id, error.filter(|_| !success));
                    }
                    if self.storage_policy.allows_download_history_write()
                        && let Some(item) = model.get(id)
                        && let Some(db) = item.db_id
                    {
                        self.storage.send(finish_job(db, item));
                    }
                    let stat = if success && !cancelled {
                        model.get(id).map(|it| {
                            (it.file_name.clone(), it.total.unwrap_or(it.received), it.speed_bps, it.accelerated)
                        })
                    } else {
                        None
                    };
                    let open_when_done = model.take_open_when_done(id);
                    let path = (stat.is_some() && open_when_done)
                        .then(|| model.get(id).map(|it| it.path.clone()))
                        .flatten();
                    (stat, path)
                };
                if let Some((file_name, bytes, speed_bps, accelerated)) = completed_stat {
                    let peak = self.download_peak_speed.remove(&id).unwrap_or(speed_bps).max(speed_bps);
                    self.stats.record_download_completed(&file_name, bytes, speed_bps, peak, accelerated);
                } else {
                    self.download_peak_speed.remove(&id);
                }
                maybe_shrink_map(&mut self.download_peak_speed);
                if let Some(path) = open_path
                    && path.is_file()
                {
                    platform::open_path(&path);
                }
                if success && self.config.downloads.show_panel_on_complete && self.overlay.panel.is_none() {
                    self.views.eval_chrome(
                        "window.mb && window.mb.onDownloadComplete && window.mb.onDownloadComplete();",
                    );
                }
            }
        }
        self.downloads_dirty = true;
        self.chrome_dirty = true;
    }

    pub(super) fn pause_download(&mut self, id: &str) {
        let Some(DownloadRef::Session(n)) = parse_download_id(id) else { return };
        if let Some(ctrl) = self.active_downloads.get(&n) {
            ctrl.pause();
            if self.downloads.borrow_mut().set_paused(n, true) {
                self.downloads_dirty = true;
                self.chrome_dirty = true;
            }
        }
    }

    pub(super) fn resume_download(&mut self, id: &str) {
        let Some(DownloadRef::Session(n)) = parse_download_id(id) else { return };
        if let Some(ctrl) = self.active_downloads.get(&n) {
            ctrl.resume();
            if self.downloads.borrow_mut().set_paused(n, false) {
                self.downloads_dirty = true;
                self.chrome_dirty = true;
            }
        }
    }

    pub(super) fn cancel_download(&mut self, id: &str) {
        let Some(DownloadRef::Session(n)) = parse_download_id(id) else { return };
        if let Some(ctrl) = self.active_downloads.remove(&n) {
            ctrl.cancel();
            maybe_shrink_map(&mut self.active_downloads);
        } else {
            self.views.engine().cancel_download(n);
        }
        {
            let mut model = self.downloads.borrow_mut();
            if let Some(item) = model.cancel(n)
                && self.storage_policy.allows_download_history_write()
                && let Some(db) = item.db_id
            {
                self.storage.send(finish_job(db, item));
            }
        }
        self.downloads_dirty = true;
        self.chrome_dirty = true;
    }

    pub(super) fn toggle_open_when_done(&mut self, id: &str) {
        let Some(DownloadRef::Session(n)) = parse_download_id(id) else { return };
        if self.downloads.borrow_mut().toggle_open_when_done(n).is_some() {
            self.downloads_dirty = true;
            self.chrome_dirty = true;
        }
    }

    pub(super) fn retry_download(&mut self, id: &str) {
        let req = match parse_download_id(id) {
            Some(DownloadRef::Session(n)) => {
                let model = self.downloads.borrow();
                let Some(item) = model
                    .get(n)
                    .filter(|d| matches!(d.state, DownloadState::Failed | DownloadState::Cancelled))
                else {
                    return;
                };
                self.download_requests.get(&n).cloned().unwrap_or_else(|| PendingDownloadRequest {
                    url: item.url.clone(),
                    suggested_name: item.file_name.clone(),
                    referer: None,
                    user_agent: None,
                    cookies: None,
                    total_bytes: item.total,
                })
            }
            Some(DownloadRef::Stored(n)) => {
                let Some(record) = self
                    .stored_downloads
                    .iter()
                    .find(|r| r.id == n && matches!(r.state, DownloadState::Failed | DownloadState::Cancelled))
                else {
                    return;
                };
                PendingDownloadRequest {
                    url: record.url.clone(),
                    suggested_name: record.file_name.clone(),
                    referer: None,
                    user_agent: None,
                    cookies: None,
                    total_bytes: record.total.and_then(|t| u64::try_from(t).ok()),
                }
            }
            None => return,
        };
        if !(req.url.starts_with("http://") || req.url.starts_with("https://")) {
            return;
        }
        self.on_download_requested(req);
    }

    pub(super) fn open_downloads_folder(&mut self) {
        let dir = downloads::download_dir(&self.config.downloads.folder);
        if dir.is_dir() || std::fs::create_dir_all(&dir).is_ok() {
            platform::open_path(&dir);
        }
    }

    pub(super) fn pause_all_downloads(&mut self) {
        let ids: Vec<u64> = self
            .downloads
            .borrow()
            .items()
            .iter()
            .filter(|d| d.state == DownloadState::InProgress && self.active_downloads.contains_key(&d.id))
            .map(|d| d.id)
            .collect();
        let mut changed = false;
        for id in ids {
            if let Some(ctrl) = self.active_downloads.get(&id) {
                ctrl.pause();
                changed |= self.downloads.borrow_mut().set_paused(id, true);
            }
        }
        if changed {
            self.downloads_dirty = true;
            self.chrome_dirty = true;
        }
    }

    /// Push download progress to open popovers and Downloads pages.
    pub(super) fn flush_downloads(&mut self) {
        self.downloads_dirty = false;
        self.overlay.data_changed(super::overlay::PanelKind::Downloads);
        let lang = &self.config.language;
        let items: Vec<serde_json::Value> =
            self.downloads.borrow().items().iter().map(|d| download_json(d, lang)).collect();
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
                self.prune_download_requests();
                if let Some(db) = db {
                    // The same download can also be in the list read from disk: it must not come back from there.
                    self.stored_downloads.retain(|r| r.id != db);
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
        self.prune_download_requests();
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
            self.prune_download_requests();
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

    /// A private window asked for something of the normal profile ([`IpcMessage::allowed_in_private`]).
    /// The page that waits for an answer gets one, and shows again what is true.
    pub(super) fn refuse_in_private(&mut self, source: Source, cap: Capability, msg: &IpcMessage) {
        use IpcMessage as M;
        let tab = match source {
            Source::Tab(id) => id,
            Source::Overlay => return self.hide_overlay(),
            Source::Chrome => return,
        };
        let kind = match msg {
            M::ImportFromBrowser { .. }
            | M::ImportFromBrowserV3 { .. }
            | M::ImportBookmarksHtml { .. }
            | M::ImportPortableConfig { .. }
            | M::ImportCustomization { .. } => return self.import_failed(tab, cap, "privateNotice"),
            M::ClearBrowsingData { .. } => "cleared",
            M::DeleteAllBookmarks { .. } => "bookmarksDeleted",
            M::FactoryReset { .. } => "factoryResetDone",
            M::UninstallApp { .. } => "uninstallResult",
            M::SaveUserscripts { .. } => "userscripts",
            _ => "privateRefused",
        };
        self.send_to_page(tab, cap, &json!({ "type": kind, "ok": false, "private": true }));
        self.send_page_state(tab, cap);
    }

    /// Tell a page that a file was not imported, with a text of `settings.migration`.
    pub(super) fn import_failed(&self, tab: TabId, cap: Capability, key: &str) {
        let error = i18n::t(&self.config.language, &format!("settings.migration.{key}"));
        self.send_to_page(tab, cap, &json!({ "type": "importFailed", "error": error }));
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
        // Settings, scripts, vault and wallpaper are files of the normal profile.
        if self.is_private() {
            if let Some((tab, cap)) = reply {
                self.send_to_page(tab, cap, &json!({ "type": "factoryResetDone", "ok": false, "private": true }));
            }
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
        self.prune_download_requests();
        self.stored_downloads.clear();
        self.userscripts.rules.clear();
        let _ = std::fs::remove_file(self.paths.userscripts_file());
        self.paths.wallpaper().remove();
        self.notes_text.clear();
        // After the last words that may still wait to be saved.
        self.storage.send(Job::RemoveFile { path: self.paths.notes_file() });
        if let Some(v) = &self.vault {
            let _ = v.wipe_all();
        }
        self.apply_config(Config::default());

        self.clearing = Some(ClearJob { reply, pending: 2, ok: true, is_factory_reset: true });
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
                    "iconId": b.icon_id,
                    "hasBookmarks": b.has_bookmarks,
                    "hasHistory": b.has_history,
                    "hasTopSites": b.has_top_sites,
                    "hasSearchEngines": b.has_search_engines,
                })
            })
            .collect();
        self.send_to_page(tab, cap, &json!({ "type": "browsers", "browsers": list }));
    }

    pub(super) fn preview_browser(
        &mut self,
        tab: TabId,
        cap: Capability,
        browser_id: &str,
        history_range: HistoryRange,
    ) {
        if self.detected_browsers.is_empty() {
            self.detected_browsers = migration::detect_browsers();
        }
        let Some(browser) = self.detected_browsers.iter().find(|b| b.id == browser_id).cloned() else {
            return;
        };
        let proxy = self.proxy.clone();
        let window = self.views.window_id();
        let existing_links = self.config.quick_links.clone();
        let _ = std::thread::Builder::new().name("migration-preview".into()).spawn(move || {
            let preview = migration::preview_browser(&browser, history_range, &existing_links);
            let _ = proxy.send_event(UserEvent::MigrationPreview { window, tab, cap, preview });
        });
    }

    pub(super) fn on_migration_preview(&self, tab: TabId, cap: Capability, preview: BrowserPreview) {
        self.send_to_page(tab, cap, &json!({ "type": "browserPreview", "preview": preview }));
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn import_from_browser_v3(
        &mut self,
        tab: TabId,
        cap: Capability,
        browser_id: &str,
        opts: AdvancedImportOptions,
    ) {
        if self.is_private() {
            return self.import_failed(tab, cap, "privateNotice");
        }
        if self.detected_browsers.is_empty() {
            self.detected_browsers = migration::detect_browsers();
        }
        let Some(browser) = self.detected_browsers.iter().find(|b| b.id == browser_id).cloned() else {
            let error = i18n::t(&self.config.language, "settings.migration.profileGone");
            self.send_to_page(tab, cap, &json!({ "type": "importResult", "ok": false, "error": error }));
            return;
        };
        let proxy = self.proxy.clone();
        let window = self.views.window_id();
        let existing_links = self.config.quick_links.clone();
        let _ = std::thread::Builder::new().name("migration-v3".into()).spawn(move || {
            let source_name = if browser.profile_name.is_empty() || browser.profile_name == browser.name {
                browser.name.clone()
            } else {
                format!("{} ({})", browser.name, browser.profile_name)
            };
            let batch_id = migration::generate_import_batch_id();
            let send_prog = |stage: &str, percent: u8| {
                let _ = proxy.send_event(UserEvent::MigrationProgress {
                    window,
                    tab,
                    cap,
                    stage: stage.to_string(),
                    percent,
                });
            };
            send_prog("reading", 10);
            let mut folders = Vec::new();
            let mut bms = Vec::new();
            let mut hist = Vec::new();
            let mut search_engines = Vec::new();
            let mut errors = Vec::new();
            match browser.family {
                BrowserFamily::Chromium => {
                    if opts.bookmarks || opts.quick_links {
                        let path = browser.profile_path.join("Bookmarks");
                        if path.is_file() {
                            match std::fs::read_to_string(&path)
                                .map_err(|e| e.to_string())
                                .and_then(|s| migration::parse_chromium_bookmarks_tree(&s))
                            {
                                Ok(tree) => {
                                    folders = tree.folders;
                                    bms = tree.bookmarks;
                                }
                                Err(e) => errors.push(e),
                            }
                        }
                    }
                    send_prog("history", 35);
                    let now = unix_now();
                    if opts.history || opts.quick_links {
                        let path = browser.profile_path.join("History");
                        if path.is_file() {
                            match migration::read_chromium_history_range(
                                &path,
                                opts.history_range,
                                now,
                                migration::MAX_IMPORT_HISTORY,
                            ) {
                                Ok(v) => hist = v,
                                Err(e) => errors.push(e),
                            }
                        }
                    }
                    if opts.search_engines {
                        send_prog("search", 60);
                        match migration::read_chromium_search_engines_from_profile(&browser.profile_path) {
                            Ok(v) => search_engines = v,
                            Err(e) => errors.push(e),
                        }
                    }
                }
                BrowserFamily::Gecko => {
                    let places = browser.profile_path.join("places.sqlite");
                    if places.is_file() {
                        if opts.bookmarks || opts.quick_links {
                            match migration::read_firefox_bookmarks_tree(&places) {
                                Ok(tree) => {
                                    folders = tree.folders;
                                    bms = tree.bookmarks;
                                }
                                Err(e) => errors.push(e),
                            }
                        }
                        send_prog("history", 45);
                        if opts.history || opts.quick_links {
                            match migration::read_firefox_history_range(
                                &places,
                                opts.history_range,
                                unix_now(),
                                migration::MAX_IMPORT_HISTORY,
                            ) {
                                Ok(v) => hist = v,
                                Err(e) => errors.push(e),
                            }
                        }
                    }
                }
            }
            send_prog("saving", 75);
            let quick_links = if opts.quick_links {
                let remaining = crate::config::MAX_QUICK_LINKS.saturating_sub(existing_links.len());
                let top_entries = match browser.family {
                    BrowserFamily::Chromium => migration::read_chromium_top_sites(&browser.profile_path, remaining),
                    BrowserFamily::Gecko => {
                        migration::read_firefox_top_sites(&browser.profile_path.join("places.sqlite"), remaining)
                    }
                }
                .unwrap_or_default();
                let mut candidates = if !top_entries.is_empty() {
                    let empty_bms = Vec::new();
                    migration::extract_top_quick_links(&top_entries, &empty_bms, &existing_links, remaining)
                } else {
                    Vec::new()
                };
                if candidates.is_empty() {
                    let flat_bms: Vec<migration::ImportedBookmark> = bms
                        .iter()
                        .map(|b| migration::ImportedBookmark {
                            url: b.url.clone(),
                            title: b.title.clone(),
                            added_at: b.added_at,
                        })
                        .collect();
                    candidates = migration::extract_top_quick_links(&hist, &flat_bms, &existing_links, remaining);
                }
                candidates
            } else {
                Vec::new()
            };
            let (final_folders, final_bms) = if opts.bookmarks {
                if opts.preserve_folders {
                    (folders, bms)
                } else {
                    (
                        Vec::new(),
                        bms.into_iter()
                            .map(|mut b| {
                                b.folder_index = None;
                                b
                            })
                            .collect(),
                    )
                }
            } else {
                (Vec::new(), Vec::new())
            };
            let final_hist: Vec<crate::storage::HistoryEntry> = if opts.history {
                hist.into_iter()
                    .map(|h| crate::storage::HistoryEntry {
                        url: h.url,
                        title: h.title,
                        visit_count: h.visit_count,
                        last_visit: h.last_visit,
                        favicon: None,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let _ = proxy.send_event(UserEvent::MigrationLoaded {
                window,
                tab,
                cap,
                payload: Box::new(MigrationPayload {
                    batch_id: Some(batch_id),
                    source_name,
                    folders: final_folders,
                    bookmarks_v3: final_bms,
                    bookmarks: Vec::new(),
                    history: final_hist,
                    quick_links,
                    search_engines,
                    duplicate_policy: opts.duplicate_policy,
                    errors,
                }),
            });
        });
    }

    pub(super) fn on_migration_progress(&self, tab: TabId, cap: Capability, stage: &str, percent: u8) {
        self.send_to_page(tab, cap, &json!({ "type": "importProgress", "stage": stage, "percent": percent }));
    }

    pub(super) fn undo_import_batch(&mut self, tab: TabId, cap: Capability, batch_id: &str) {
        if self.is_private() || batch_id.trim().is_empty() {
            return;
        }
        let tag = self.new_tag(QueryTarget::Page(tab, cap));
        self.storage.send(Job::UndoImportBatch { tag, batch_id: batch_id.trim().to_string() });
    }

    pub(super) fn request_latest_import_batch(&mut self, tab: TabId, cap: Capability) {
        if self.is_private() {
            self.send_to_page(tab, cap, &json!({ "type": "latestImportBatch", "batch": null }));
            return;
        }
        self.query(QueryTarget::Page(tab, cap), crate::storage::Query::LatestImportBatch);
    }

    pub(super) fn get_bookmark_folders(&mut self, tab: TabId, cap: Capability) {
        if self.is_private() {
            self.send_to_page(tab, cap, &json!({ "type": "bookmarkFolders", "folders": [] }));
            return;
        }
        self.query(QueryTarget::Page(tab, cap), crate::storage::Query::BookmarkFolders);
    }

    pub(super) fn create_bookmark_folder(&mut self, name: &str, parent_id: Option<i64>, is_toolbar: bool) {
        if self.is_private() {
            return;
        }
        let tag = self.new_tag(QueryTarget::BookmarkCache);
        self.storage.send(Job::CreateBookmarkFolder {
            tag,
            name: name.trim().to_string(),
            parent_id,
            is_toolbar,
        });
    }

    pub(super) fn rename_bookmark_folder(&mut self, id: i64, name: &str) {
        if !self.is_private() {
            self.storage.send(Job::RenameBookmarkFolder { id, name: name.trim().to_string() });
        }
    }

    pub(super) fn delete_bookmark_folder(&mut self, id: i64) {
        if !self.is_private() {
            self.storage.send(Job::DeleteBookmarkFolder { id });
        }
    }

    pub(super) fn move_bookmark_to_folder(&mut self, url: &str, folder_id: Option<i64>) {
        if !self.is_private() {
            self.storage.send(Job::MoveBookmarkUrlToFolder { url: url.to_string(), folder_id });
        }
    }

    /// Hand the picture of the New Tab page to the views, with the blur that was chosen. The softened
    /// copy is made the first time it is wanted, and the picture on screen stays until it is there.
    pub(super) fn show_wallpaper(&mut self) {
        self.wallpaper_task += 1;
        if !self.config.new_tab.has_wallpaper {
            self.views.set_wallpaper(None);
            return;
        }
        let (picture, blur) = (self.paths.wallpaper(), self.config.new_tab.image_blur);
        let file = picture.file(blur);
        if file.is_file() {
            self.place_wallpaper(file);
            return;
        }
        let (proxy, window, task) = (self.proxy.clone(), self.views.window_id(), self.wallpaper_task);
        std::thread::spawn(move || {
            if let Some(picture) = picture.softened(blur) {
                let _ = proxy.send_event(UserEvent::WallpaperSoftened { window, task, blur, picture });
            }
        });
    }

    pub(super) fn place_wallpaper(&mut self, file: PathBuf) {
        self.wallpaper_version += 1;
        self.views.set_wallpaper(Some(file));
        self.chrome_dirty = true;
        for tab in self.tabs_showing(InternalPage::Settings) {
            self.send_page_state(tab, Capability::Settings);
        }
    }

    pub(super) fn save_wallpaper_data_url(&mut self, tab: Option<(TabId, Capability)>, data_url: &str) {
        if self.is_private() {
            return; // the picture belongs to the normal profile
        }
        let saved = crate::wallpaper::from_data_url(data_url).is_some_and(|picture| {
            let result = self.paths.wallpaper().save(&picture);
            result.inspect_err(|e| tracing::warn!("could not keep the New Tab picture: {e}")).is_ok()
        });
        if saved {
            let mut next = self.config.clone();
            next.new_tab.background_mode = crate::config::NtpBackgroundMode::Image;
            self.apply_config(next);
            self.show_wallpaper();
        }
        if let Some((tab, cap)) = tab {
            self.send_to_page(tab, cap, &json!({ "type": "wallpaperResult", "ok": saved }));
        }
    }

    pub(super) fn clear_wallpaper(&mut self, tab: Option<(TabId, Capability)>) {
        if self.is_private() {
            return;
        }
        self.paths.wallpaper().remove();
        let mut next = self.config.clone();
        if next.new_tab.background_mode == crate::config::NtpBackgroundMode::Image {
            next.new_tab.background_mode = crate::config::NtpBackgroundMode::Solid;
        }
        self.apply_config(next);
        if let Some((tab, cap)) = tab {
            self.send_page_state(tab, cap);
        }
    }

    pub(super) fn save_notes(&mut self, text: &str) {
        if self.is_private() {
            return;
        }
        self.notes_text = text.chars().take(NOTES_LIMIT).collect();
        let bytes = self.notes_text.clone().into_bytes();
        self.storage.send(Job::SaveFile { path: self.paths.notes_file(), bytes });
    }

    pub(super) fn start_adblock_list_update(&mut self, reply: Option<(TabId, Capability)>) {
        let tier = self.config.adblock.tier;
        let etag = self.config.adblock.lists_etag.clone();
        let rules_path = self.paths.filters_dir().join(crate::adblock::tier_rules_filename(tier));
        let proxy = self.proxy.clone();
        let window = self.views.window_id();
        let _ = std::thread::Builder::new().name("adblock-update".into()).spawn(move || {
            let result = crate::adblock::update_tier_lists_blocking(tier, &etag, &rules_path);
            let _ = proxy.send_event(UserEvent::AdblockUpdated { window, reply, result });
        });
    }

    pub(super) fn on_adblock_updated(
        &mut self,
        reply: Option<(TabId, Capability)>,
        result: Result<crate::adblock::ListUpdateResult, String>,
    ) {
        use crate::adblock::ListUpdateResult;
        let payload = match result {
            Ok(ListUpdateResult::Updated { rules, etag }) => {
                let bytes = rules.len();
                let mut next = self.config.clone();
                next.adblock.last_updated = unix_now();
                if !etag.is_empty() {
                    next.adblock.lists_etag = etag;
                }
                self.apply_config(next);
                let rule_count = self.adblock.active_rule_count();
                json!({
                    "type": "adblockUpdateStatus",
                    "status": "updated",
                    "bytes": bytes,
                    "ruleCount": rule_count,
                })
            }
            Ok(ListUpdateResult::NotModified) => {
                self.config.adblock.last_updated = unix_now();
                if self.storage_policy.allows_config_write() {
                    self.save_file(self.paths.config_file(), &self.config);
                }
                json!({ "type": "adblockUpdateStatus", "status": "upToDate" })
            }
            Err(err) => {
                tracing::debug!("adblock update failed: {err}");
                json!({ "type": "adblockUpdateStatus", "status": "error", "error": err })
            }
        };
        if let Some((tab, cap)) = reply {
            self.send_to_page(tab, cap, &payload);
        }
    }

    pub(super) fn import_from_browser(
        &mut self,
        tab: TabId,
        cap: Capability,
        browser_id: &str,
        opts: ImportOptions,
    ) {
        if self.is_private() {
            return self.import_failed(tab, cap, "privateNotice");
        }
        if self.detected_browsers.is_empty() {
            self.detected_browsers = migration::detect_browsers();
        }
        let Some(browser) = self.detected_browsers.iter().find(|b| b.id == browser_id).cloned() else {
            let error = i18n::t(&self.config.language, "settings.migration.profileGone");
            self.send_to_page(tab, cap, &json!({ "type": "importResult", "ok": false, "error": error }));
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
                    batch_id: None,
                    source_name: browser.name.clone(),
                    folders: Vec::new(),
                    bookmarks_v3: Vec::new(),
                    bookmarks: bm_rows,
                    history: hist_rows.into_iter().map(|(url, title, visit_count, last_visit)| {
                        crate::storage::HistoryEntry { url, title, visit_count, last_visit, favicon: None }
                    }).collect(),
                    quick_links: new_links,
                    search_engines: Vec::new(),
                    duplicate_policy: DuplicatePolicy::Skip,
                    errors: err.into_iter().collect(),
                }),
            });
        });
    }

    pub(super) fn on_migration_loaded(&mut self, tab: TabId, cap: Capability, payload: MigrationPayload) {
        if !payload.errors.is_empty()
            && payload.bookmarks.is_empty()
            && payload.bookmarks_v3.is_empty()
            && payload.history.is_empty()
            && payload.quick_links.is_empty()
        {
            self.send_to_page(
                tab,
                cap,
                &json!({ "type": "importResult", "ok": false, "error": payload.errors.join("; ") }),
            );
            return;
        }
        let added_links = payload.quick_links.len();
        let mut search_engines_added = 0;
        if added_links > 0 || !payload.search_engines.is_empty() {
            let mut next = self.config.clone();
            if added_links > 0 {
                next.quick_links.extend(payload.quick_links);
            }
            search_engines_added = next.search.take_over(payload.search_engines.iter().map(|e| (&e.engine, e.is_default)));
            self.apply_config(next);
        }
        // Light async favicon pre-warm for up to 32 imported bookmarks.
        for bm in payload.bookmarks_v3.iter().take(32) {
            if let Some(origin) = crate::favicons::origin_of(&bm.url)
                && !self.favicon_keys.contains_key(&origin)
            {
                let icon_url = format!("{origin}/favicon.ico");
                self.storage.send(Job::CheckFavicon { origin, icon_url });
            }
        }
        if let Some(batch_id) = payload.batch_id {
            let source_name = payload.source_name.clone();
            let tag = self.new_tag(QueryTarget::ImportReplyV3 {
                tab,
                cap,
                source_name: source_name.clone(),
                quick_links_added: added_links,
                search_engines_found: search_engines_added,
                errors: payload.errors,
            });
            self.storage.send(Job::ImportBatchV3 {
                tag,
                batch_id,
                source_name,
                folders: payload.folders,
                bookmarks: payload.bookmarks_v3,
                history: payload.history,
                duplicate_policy: payload.duplicate_policy,
                quick_links_count: added_links,
                search_engines_count: search_engines_added,
            });
            return;
        }
        let tag = self.new_tag(QueryTarget::ImportReply { tab, cap, quick_links_added: added_links });
        let hist_rows = payload
            .history
            .into_iter()
            .map(|h| (h.url, h.title, h.visit_count, h.last_visit))
            .collect();
        self.storage.send(Job::ImportBatch {
            tag,
            bookmarks: payload.bookmarks,
            history: hist_rows,
        });
    }

    pub(super) fn export_bookmarks_html(&self, tab: TabId, cap: Capability) {
        let html = migration::export_netscape_html_with_folders(&self.bookmarks, &self.bookmark_folders);
        let saved = self.save_export("bookmarks.html", html.as_bytes(), false);
        self.send_to_page(tab, cap, &export_result("exportResult", saved));
    }

    /// The colours on the page: what was picked a moment ago may not be saved yet.
    pub(super) fn export_theme(&self, tab: TabId, cap: Capability, theme: &crate::config::CustomTheme) {
        let saved = serde_json::to_vec_pretty(theme)
            .map_err(std::io::Error::other)
            .and_then(|json| self.save_export("custom-theme.json", &json, false));
        self.send_to_page(tab, cap, &export_result("themeExported", saved));
    }

    /// Write a file for the person to the downloads folder, under a name that is free.
    /// `secret` keeps other people of this computer out of it.
    fn save_export(&self, name: &str, bytes: &[u8], secret: bool) -> std::io::Result<PathBuf> {
        downloads::save_new(&downloads::download_dir(&self.config.downloads.folder), name, bytes, secret)
    }

    pub(super) fn import_bookmarks_html(&mut self, tab: TabId, cap: Capability, html: &str) {
        if self.is_private() {
            return self.import_failed(tab, cap, "privateNotice");
        }
        if html.len() > ipc::IMPORT_LIMIT {
            return self.import_failed(tab, cap, "importTooLarge");
        }
        let tree = migration::import_netscape_html_tree(html);
        if tree.bookmarks.is_empty() && tree.folders.is_empty() {
            return self.import_failed(tab, cap, "importNoBookmarks");
        }
        let batch_id = migration::generate_import_batch_id();
        let tag = self.new_tag(QueryTarget::ImportReplyV3 {
            tab,
            cap,
            source_name: "Netscape HTML".to_string(),
            quick_links_added: 0,
            search_engines_found: 0,
            errors: Vec::new(),
        });
        self.storage.send(Job::ImportBatchV3 {
            tag,
            batch_id,
            source_name: "Netscape HTML".to_string(),
            folders: tree.folders,
            bookmarks: tree.bookmarks,
            history: Vec::new(),
            duplicate_policy: DuplicatePolicy::Skip,
            quick_links_count: 0,
            search_engines_count: 0,
        });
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
        let saved = self.save_export("settings-backup.json", json_str.as_bytes(), false);
        self.send_to_page(tab, cap, &export_result("exportResult", saved));
    }

    pub(super) fn import_portable_config(&mut self, tab: TabId, cap: Capability, raw: &str) {
        if self.is_private() {
            return self.import_failed(tab, cap, "privateNotice");
        }
        if raw.len() > ipc::IMPORT_LIMIT {
            return self.import_failed(tab, cap, "importTooLarge");
        }
        match migration::import_portable_json(raw) {
            Ok((imported_cfg, scripts_val)) => {
                self.apply_config(imported_cfg);
                if let Ok(rules) = serde_json::from_value::<Vec<UserScriptRule>>(scripts_val) {
                    self.save_userscripts(tab, cap, rules);
                }
                self.send_to_page(tab, cap, &json!({ "type": "portableImported", "ok": true }));
                self.send_page_state(tab, cap);
            }
            // The other file that the browser writes.
            Err(_) if self.use_customization(raw) => {
                self.send_to_page(tab, cap, &json!({ "type": "portableImported", "ok": true }));
                self.send_page_state(tab, cap);
            }
            Err(e) => {
                tracing::warn!("settings backup not imported: {e}");
                self.import_failed(tab, cap, "importNotBackup");
            }
        }
    }

    pub(super) fn export_customization(&self, tab: TabId, cap: Capability) {
        let picture =
            self.config.new_tab.has_wallpaper.then(|| std::fs::read(self.paths.wallpaper().file(0)).ok()).flatten();
        let saved = customization::write(&self.config, picture.as_deref())
            .map_err(std::io::Error::other)
            .and_then(|json| self.save_export("customization.json", json.as_bytes(), false));
        self.send_to_page(tab, cap, &export_result("customizationExported", saved));
    }

    pub(super) fn import_customization(&mut self, tab: TabId, cap: Capability, raw: &str) {
        if raw.len() > ipc::IMPORT_LIMIT {
            return self.import_failed(tab, cap, "importTooLarge");
        }
        let answers = |config: &Config| (config.search.engine, config.search.custom_url.clone());
        let before = answers(&self.config);
        let ok = self.use_customization(raw);
        // Somebody else may have made the file: say where the searches go from now on.
        let engine = (answers(&self.config) != before).then(|| self.config.search.engine_name().into_owned());
        self.send_to_page(tab, cap, &json!({ "type": "customizationImported", "ok": ok, "engine": engine }));
        self.send_page_state(tab, cap);
    }

    /// False when there is no customization in the file.
    fn use_customization(&mut self, raw: &str) -> bool {
        let Some(found) = customization::read(raw, &self.config) else { return false };
        // First, so that the page finds its picture.
        let picture = found.picture.and_then(|url| crate::wallpaper::from_data_url(&url));
        let new_picture = picture.is_some_and(|picture| {
            let result = self.paths.wallpaper().save(&picture);
            result.inspect_err(|e| tracing::warn!("could not keep the New Tab picture: {e}")).is_ok()
        });
        self.apply_config(found.config);
        if new_picture {
            self.show_wallpaper();
        }
        true
    }

    // ------------------------------------------------------------------
    // Userscripts & Custom CSS
    // ------------------------------------------------------------------

    pub(super) fn send_userscripts(&self, tab: TabId, cap: Capability) {
        self.send_to_page(tab, cap, &json!({ "type": "userscripts", "rules": self.userscripts.rules }));
    }

    pub(super) fn save_userscripts(&mut self, tab: TabId, cap: Capability, rules: Vec<UserScriptRule>) {
        // A private window neither reads nor changes the scripts of the normal profile.
        if self.is_private() {
            self.send_to_page(tab, cap, &json!({ "type": "userscripts", "rules": [], "private": true }));
            return;
        }
        self.userscripts.rules = rules;
        self.userscripts.sanitize();
        if self.storage_policy.allows_config_write() {
            self.save_file(self.paths.userscripts_file(), &self.userscripts);
        }
        self.send_userscripts(tab, cap);
    }

    // ------------------------------------------------------------------
    // Power Status, Startup & Download Folder Settings
    // ------------------------------------------------------------------

    pub(super) fn send_power_status(&mut self, tab: TabId, cap: Capability) {
        self.refresh_power_status();
        self.push_power_status(tab, cap);
    }

    pub(super) fn push_power_status(&self, tab: TabId, cap: Capability) {
        self.send_to_page(
            tab,
            cap,
            &json!({
                "type": "powerStatus",
                "status": self.power_status,
                "active": self.energy_saver_active(),
                "availableModes": energy::available_modes(self.power_status.has_battery),
            }),
        );
    }

    pub(super) fn set_autostart(&mut self, tab: TabId, cap: Capability, enabled: bool) {
        match startup::set_autostart(enabled) {
            Ok(()) => {
                self.config.start_with_os = enabled;
                if self.storage_policy.allows_config_write() {
                    self.save_file(self.paths.config_file(), &self.config);
                }
                self.send_to_page(
                    tab,
                    cap,
                    &json!({
                        "type": "autostartResult",
                        "ok": true,
                        "enabled": enabled,
                        "error": serde_json::Value::Null,
                    }),
                );
            }
            Err(err) => {
                tracing::warn!("set_autostart({enabled}) failed: {err}");
                self.send_to_page(
                    tab,
                    cap,
                    &json!({
                        "type": "autostartResult",
                        "ok": false,
                        "enabled": startup::is_autostart_enabled(),
                        "error": err,
                    }),
                );
            }
        }
    }

    pub(super) fn use_open_pages_for_startup(&mut self, tab: TabId, cap: Capability) {
        let raw: Vec<String> = self
            .tabs
            .tabs()
            .iter()
            .filter(|t| !is_new_tab(&t.url))
            .map(|t| t.url.clone())
            .collect();
        let pages = startup::sanitize_startup_pages(&raw);
        let mut next = self.config.clone();
        next.startup_pages = pages;
        if !next.startup_pages.is_empty() {
            next.startup_behavior = StartupBehavior::Pages;
        }
        self.apply_config(next);
        self.send_page_state(tab, cap);
    }

    pub(super) fn pick_download_folder(&mut self, tab: TabId, cap: Capability) {
        let initial = downloads::download_dir(&self.config.downloads.folder);
        if let Some(dir) = self.views.pick_folder(initial.is_dir().then_some(initial.as_path())) {
            let mut next = self.config.clone();
            next.downloads.folder = dir.display().to_string();
            self.apply_config(next);
            self.send_page_state(tab, cap);
        }
    }

    // ------------------------------------------------------------------
    // Lazy Local Encrypted Vault (Settings & Passwords ONLY)
    // ------------------------------------------------------------------

    pub(super) fn ensure_vault(&mut self) -> Result<&Vault, String> {
        self.open_vault(true)
    }

    /// `wanted` is false when no one asked for the vault: a page has a login form.
    fn open_vault(&mut self, wanted: bool) -> Result<&Vault, String> {
        if self.vault.is_none() {
            let opened = Vault::open(&self.paths.data_dir, self.is_private()).map_err(|e| match e {
                OpenError::KeyringLocked => {
                    self.request_keyring(wanted);
                    i18n::t(&self.config.language, "passwords.keyringLocked")
                }
                OpenError::KeyMissing => i18n::t(&self.config.language, "passwords.keyMissing"),
                OpenError::Damaged => i18n::t(&self.config.language, "passwords.damaged"),
                OpenError::Other(e) => {
                    tracing::warn!("the vault can't be opened: {e}");
                    String::new()
                }
            })?;
            self.vault = Some(opened);
        }
        self.vault.as_ref().ok_or_else(String::new)
    }

    /// Does something with the vault. A failure comes back as a text for the person, or empty: then
    /// the page has its own, and the log has the reason.
    fn with_vault<T>(&mut self, act: impl FnOnce(&Vault) -> Result<T, String>) -> Result<T, String> {
        act(self.ensure_vault()?).map_err(|e| {
            tracing::warn!("the vault: {e}");
            String::new()
        })
    }

    /// Have the system ask for the keyring's password, without holding the
    /// window. After a refusal, only something the person does asks again.
    fn request_keyring(&mut self, wanted: bool) {
        if self.keyring_request == KeyringRequest::Asking
            || (self.keyring_request == KeyringRequest::Refused && !wanted)
        {
            return;
        }
        let (proxy, window, data_dir) = (self.proxy.clone(), self.window_id(), self.paths.data_dir.clone());
        let asked = std::thread::Builder::new().name("vault-unlock".into()).spawn(move || {
            let unlocked = crate::vault::unlock_keyring(&data_dir);
            let _ = proxy.send_event(UserEvent::KeyringAnswered { window, unlocked });
        });
        if asked.is_ok() {
            self.keyring_request = KeyringRequest::Asking;
        }
    }

    /// Finish what was waiting for the keyring: the open vault pages and a login to save.
    pub(super) fn on_keyring_answered(&mut self, unlocked: bool) {
        self.keyring_request = KeyringRequest::Refused;
        let login = self.login_to_save.take();
        if !unlocked || self.open_vault(false).is_err() {
            return;
        }
        self.keyring_request = KeyringRequest::Idle;
        if let Some(login) = login {
            self.save_login(login);
        }
        let pages: Vec<(TabId, Capability)> = self
            .tabs
            .tabs()
            .iter()
            .map(|t| (t.id, Capability::of(Source::Tab(t.id), &t.url)))
            .filter(|(id, cap)| {
                matches!(cap, Capability::Settings | Capability::Passwords) && self.views.has_view(*id)
            })
            .collect();
        for (id, cap) in pages {
            self.vault_list(id, cap);
        }
    }

    /// Lazy password lookup for an origin: returns empty without opening SQLite
    /// when no vault file exists on disk yet (preserves 0-RAM idle posture).
    pub(super) fn vault_passwords_for_origin(&mut self, page_url: &str) -> Vec<PasswordEntry> {
        if self.is_private() {
            return Vec::new();
        }
        if self.vault.is_none() && !self.paths.data_dir.join(crate::vault::VAULT_DB_FILE).is_file() {
            return Vec::new();
        }
        self.open_vault(false)
            .and_then(|v| v.passwords_for_origin(page_url))
            .unwrap_or_default()
    }

    pub(super) fn vault_list(&mut self, tab: TabId, cap: Capability) {
        if !matches!(cap, Capability::Settings | Capability::Passwords) {
            return;
        }
        let is_private = self.is_private();
        let all = cap == Capability::Settings;
        let listed = self.with_vault(|v| {
            let passwords = v.list_passwords()?;
            let (payments, contacts, documents) =
                if all { (v.list_payments()?, v.list_contacts()?, v.list_documents()?) } else { Default::default() };
            let counts = v.counts();
            let saved = counts.passwords + if all { counts.payments + counts.contacts + counts.documents } else { 0 };
            let read = passwords.len() + payments.len() + contacts.len() + documents.len();
            Ok(json!({
                "type": "vaultData",
                "ok": true,
                "isPrivate": is_private,
                "passwords": passwords,
                "payments": payments,
                "contacts": contacts,
                "documents": documents,
                "counts": counts,
                "damaged": saved > read,
            }))
        });
        let payload = listed
            .unwrap_or_else(|e| json!({ "type": "vaultData", "ok": false, "isPrivate": is_private, "error": e }));
        self.send_to_page(tab, cap, &payload);
    }

    pub(super) fn vault_save_password(&mut self, tab: TabId, cap: Capability, entry: PasswordEntry) {
        if !matches!(cap, Capability::Settings | Capability::Passwords) {
            return;
        }
        let payload = match self.with_vault(|v| Ok((v.save_password(&entry)?, v.counts()))) {
            Ok((saved, counts)) => {
                json!({ "type": "vaultSaved", "kind": "password", "ok": true, "entry": saved, "counts": counts })
            }
            Err(e) => json!({ "type": "vaultSaved", "kind": "password", "ok": false, "error": e }),
        };
        self.send_to_page(tab, cap, &payload);
    }

    pub(super) fn vault_delete_password(&mut self, tab: TabId, cap: Capability, id: i64) {
        if !matches!(cap, Capability::Settings | Capability::Passwords) {
            return;
        }
        let payload = match self.with_vault(|v| Ok((v.delete_password(id)?, v.counts()))) {
            Ok((deleted, counts)) => {
                json!({ "type": "vaultDeleted", "kind": "password", "ok": true, "id": id, "deleted": deleted, "counts": counts })
            }
            Err(e) => json!({ "type": "vaultDeleted", "kind": "password", "ok": false, "id": id, "error": e }),
        };
        self.send_to_page(tab, cap, &payload);
    }

    pub(super) fn vault_clear_passwords(&mut self, tab: TabId, cap: Capability, confirm: &str) {
        if !matches!(cap, Capability::Settings | Capability::Passwords) {
            return;
        }
        if confirm.trim() != "DELETE" {
            tracing::warn!("rejected vaultClearPasswords without DELETE confirmation token");
            self.send_to_page(
                tab,
                cap,
                &json!({ "type": "vaultCleared", "kind": "passwords", "ok": false, "error": "confirmation required" }),
            );
            return;
        }
        let payload = match self.with_vault(|v| Ok((v.clear_passwords()?, v.counts()))) {
            Ok((removed, counts)) => {
                json!({ "type": "vaultCleared", "kind": "passwords", "ok": true, "removed": removed, "counts": counts })
            }
            Err(e) => json!({ "type": "vaultCleared", "kind": "passwords", "ok": false, "error": e }),
        };
        self.send_to_page(tab, cap, &payload);
    }

    pub(super) fn vault_export_passwords_csv(&mut self, tab: TabId, cap: Capability) {
        if !matches!(cap, Capability::Settings | Capability::Passwords) {
            return;
        }
        let csv = self.with_vault(Vault::export_passwords_csv);
        let saved = csv
            .map_err(std::io::Error::other)
            .and_then(|csv| self.save_export("passwords.csv", csv.as_bytes(), true));
        self.send_to_page(tab, cap, &export_result("vaultExportResult", saved));
    }

    pub(super) fn vault_import_passwords_csv(&mut self, tab: TabId, cap: Capability, csv: &str) {
        if !matches!(cap, Capability::Settings | Capability::Passwords) {
            return;
        }
        if csv.len() > ipc::IMPORT_LIMIT {
            return self.import_failed(tab, cap, "importTooLarge");
        }
        let payload = match self.with_vault(|v| Ok((v.import_passwords_csv(csv)?, v.counts()))) {
            Ok((None, _)) => return self.import_failed(tab, cap, "importNoColumns"),
            Ok((Some((imported, skipped)), counts)) => json!({
                "type": "vaultImportResult",
                "ok": true,
                "imported": imported,
                "skipped": skipped,
                "counts": counts,
            }),
            Err(e) => json!({ "type": "vaultImportResult", "ok": false, "error": e }),
        };
        self.send_to_page(tab, cap, &payload);
    }

    pub(super) fn vault_save_payment(&mut self, tab: TabId, cap: Capability, entry: PaymentMethod) {
        if cap != Capability::Settings {
            return;
        }
        let payload = match self.with_vault(|v| Ok((v.save_payment(&entry)?, v.counts()))) {
            Ok((saved, counts)) => {
                json!({ "type": "vaultSaved", "kind": "payment", "ok": true, "entry": saved, "counts": counts })
            }
            Err(e) => json!({ "type": "vaultSaved", "kind": "payment", "ok": false, "error": e }),
        };
        self.send_to_page(tab, cap, &payload);
    }

    pub(super) fn vault_delete_payment(&mut self, tab: TabId, cap: Capability, id: i64) {
        if cap != Capability::Settings {
            return;
        }
        let payload = match self.with_vault(|v| Ok((v.delete_payment(id)?, v.counts()))) {
            Ok((deleted, counts)) => {
                json!({ "type": "vaultDeleted", "kind": "payment", "ok": true, "id": id, "deleted": deleted, "counts": counts })
            }
            Err(e) => json!({ "type": "vaultDeleted", "kind": "payment", "ok": false, "id": id, "error": e }),
        };
        self.send_to_page(tab, cap, &payload);
    }

    pub(super) fn vault_save_contact(&mut self, tab: TabId, cap: Capability, entry: ContactProfile) {
        if cap != Capability::Settings {
            return;
        }
        let payload = match self.with_vault(|v| Ok((v.save_contact(&entry)?, v.counts()))) {
            Ok((saved, counts)) => {
                json!({ "type": "vaultSaved", "kind": "contact", "ok": true, "entry": saved, "counts": counts })
            }
            Err(e) => json!({ "type": "vaultSaved", "kind": "contact", "ok": false, "error": e }),
        };
        self.send_to_page(tab, cap, &payload);
    }

    pub(super) fn vault_delete_contact(&mut self, tab: TabId, cap: Capability, id: i64) {
        if cap != Capability::Settings {
            return;
        }
        let payload = match self.with_vault(|v| Ok((v.delete_contact(id)?, v.counts()))) {
            Ok((deleted, counts)) => {
                json!({ "type": "vaultDeleted", "kind": "contact", "ok": true, "id": id, "deleted": deleted, "counts": counts })
            }
            Err(e) => json!({ "type": "vaultDeleted", "kind": "contact", "ok": false, "id": id, "error": e }),
        };
        self.send_to_page(tab, cap, &payload);
    }

    pub(super) fn vault_save_document(&mut self, tab: TabId, cap: Capability, entry: DocumentEntry) {
        if cap != Capability::Settings {
            return;
        }
        let payload = match self.with_vault(|v| Ok((v.save_document(&entry)?, v.counts()))) {
            Ok((saved, counts)) => {
                json!({ "type": "vaultSaved", "kind": "document", "ok": true, "entry": saved, "counts": counts })
            }
            Err(e) => json!({ "type": "vaultSaved", "kind": "document", "ok": false, "error": e }),
        };
        self.send_to_page(tab, cap, &payload);
    }

    pub(super) fn vault_delete_document(&mut self, tab: TabId, cap: Capability, id: i64) {
        if cap != Capability::Settings {
            return;
        }
        let payload = match self.with_vault(|v| Ok((v.delete_document(id)?, v.counts()))) {
            Ok((deleted, counts)) => {
                json!({ "type": "vaultDeleted", "kind": "document", "ok": true, "id": id, "deleted": deleted, "counts": counts })
            }
            Err(e) => json!({ "type": "vaultDeleted", "kind": "document", "ok": false, "id": id, "error": e }),
        };
        self.send_to_page(tab, cap, &payload);
    }

    pub(super) fn vault_wipe_all(&mut self, tab: TabId, cap: Capability, confirm: &str) {
        if cap != Capability::Settings {
            return;
        }
        if confirm.trim() != "RESET" {
            tracing::warn!("rejected vaultWipeAll without RESET confirmation token");
            self.send_to_page(
                tab,
                cap,
                &json!({ "type": "vaultWiped", "ok": false, "error": "confirmation required" }),
            );
            return;
        }
        let wiped = if self.vault.is_none() && !self.is_private() {
            // Not open, maybe because its key is gone: the files go as they are.
            Vault::erase(&self.paths.data_dir).map(|()| (0, VaultCounts::default()))
        } else {
            self.with_vault(|v| Ok((v.wipe_all()?, v.counts())))
        };
        let payload = match wiped {
            Ok((removed, counts)) => {
                json!({ "type": "vaultWiped", "ok": true, "removed": removed, "counts": counts })
            }
            Err(e) => json!({ "type": "vaultWiped", "ok": false, "error": e }),
        };
        self.send_to_page(tab, cap, &payload);
    }

    pub(super) fn copy_secret(&mut self, tab: TabId, cap: Capability, text: String) {
        if !matches!(cap, Capability::Settings | Capability::Passwords) {
            return;
        }
        self.copy_text_to_clipboard(&text);
        let clear_secs = self.config.autofill.clipboard_clear_secs;
        if clear_secs > 0 {
            let clear_at = Instant::now() + Duration::from_secs(u64::from(clear_secs));
            self.pending_clipboard_clear = Some((clear_at, text));
        } else {
            self.pending_clipboard_clear = None;
        }
        self.send_to_page(
            tab,
            cap,
            &json!({ "type": "secretCopied", "ok": true, "clearAfterSecs": clear_secs }),
        );
    }

    pub(super) fn run_error_diagnostics(&self, tab: TabId, url: String, host: String) {
        let proxy = self.proxy.clone();
        let window = self.views.window_id();
        let _ = std::thread::Builder::new().name("gw-net-diag".into()).spawn(move || {
            let payload = run_network_diagnostics(&url, &host);
            let _ = proxy.send_event(UserEvent::DiagnosticsReady { window, tab, payload });
        });
    }

    pub(super) fn open_network_settings(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            std::process::Command::new("explorer.exe")
                .arg("ms-settings:network-proxy")
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .is_ok()
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }
}

/// Extract a clean host (IPv6 brackets stripped) and port for on-demand diagnostics.
pub(crate) fn target_host_and_port(url: &str, fallback_host: &str) -> (String, u16) {
    if let Ok(parsed) = url::Url::parse(url) {
        let host = parsed
            .host_str()
            .map(|h| h.trim_start_matches('[').trim_end_matches(']').to_string())
            .unwrap_or_default();
        let port = parsed.port_or_known_default().unwrap_or(443);
        if !host.is_empty() {
            return (host, port);
        }
    }
    let clean = fallback_host.trim().trim_start_matches('[').trim_end_matches(']').to_string();
    (clean, 443)
}

/// Run real connectivity, DNS resolution, and TCP reachability checks off the UI thread.
pub(crate) fn run_network_diagnostics(url: &str, fallback_host: &str) -> serde_json::Value {
    use std::net::{SocketAddr, TcpStream, ToSocketAddrs};

    let (host, port) = target_host_and_port(url, fallback_host);

    let probe_primary: SocketAddr = "1.1.1.1:443".parse().expect("static socket addr");
    let probe_fallback: SocketAddr = "8.8.8.8:53".parse().expect("static socket addr");
    let network_ok = TcpStream::connect_timeout(&probe_primary, Duration::from_millis(1600)).is_ok()
        || TcpStream::connect_timeout(&probe_fallback, Duration::from_millis(1200)).is_ok();

    let mut addrs: Vec<SocketAddr> = Vec::new();
    let mut dns_ips: Vec<String> = Vec::new();
    if !host.is_empty()
        && let Ok(iter) = (host.as_str(), port).to_socket_addrs()
    {
        for addr in iter {
            let ip = addr.ip().to_string();
            if !dns_ips.contains(&ip) && dns_ips.len() < 2 {
                dns_ips.push(ip);
            }
            addrs.push(addr);
        }
    }
    let dns_ok = !dns_ips.is_empty();

    let (tcp_ok, latency_ms) = if let Some(addr) = addrs.first() {
        let start = Instant::now();
        if TcpStream::connect_timeout(addr, Duration::from_millis(2200)).is_ok() {
            (true, Some(u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)))
        } else {
            (false, None)
        }
    } else {
        (false, None)
    };

    json!({
        "type": "diagnosticsResult",
        "host": host,
        "port": port,
        "networkOk": network_ok,
        "dnsOk": dns_ok,
        "dnsIps": dns_ips,
        "tcpOk": tcp_ok,
        "latencyMs": latency_ms,
    })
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
    use crate::branding;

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

    #[test]
    fn target_host_and_port_handles_defaults_custom_ipv6_and_fallback() {
        assert_eq!(target_host_and_port("https://example.com/path", ""), ("example.com".to_string(), 443));
        assert_eq!(target_host_and_port("http://example.com/path", ""), ("example.com".to_string(), 80));
        assert_eq!(target_host_and_port("https://example.com:8443/api", ""), ("example.com".to_string(), 8443));
        assert_eq!(target_host_and_port("http://[::1]:8080/health", ""), ("::1".to_string(), 8080));
        assert_eq!(target_host_and_port("not a valid url", "fallback.example"), ("fallback.example".to_string(), 443));
        assert_eq!(target_host_and_port("", "[2001:db8::1]"), ("2001:db8::1".to_string(), 443));
    }
}
