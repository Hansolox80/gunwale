//! Internal pages (Settings, History, Bookmarks, Downloads, About, HttpsWarning),
//! answers from the storage thread, downloads, migration, userscripts, updater,
//! and granular double-confirmed data clearing.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::json;

use super::windows::News;
use super::{
    FILE_NOT_SHOWN, SHOWS_WITHIN,
    Browser, ClearJob, DownloadNotice, KeyringRequest, MigrationPayload, PendingDownload, QueryTarget,
    UserEvent, is_new_tab, is_web, maybe_shrink_map,
};
use crate::config::{Config, StartupBehavior};
use crate::customization;
use crate::downloader::{self, DownloadRequest, DownloaderEvent};
use crate::downloads::{self, DownloadItem};
use crate::energy;
use crate::files;
use crate::i18n;
use crate::import_preview;
use crate::ipc::{self, Capability, ClearRange, ExtensionAct, IpcMessage, Source};
use crate::migration::{self, BrowserPreview, DuplicatePolicy, HistoryRange, ImportOptions};
use crate::platform::{self, ClearKinds};
use crate::profiles;
use crate::prompts::Known;
use crate::protocol::{self, InternalPage};
use crate::startup;
use crate::storage::{
    Answer, ClearSelection, DownloadRecord, DownloadState, ImportBatchSummary, Job, Query, StorageEvent, unix_now,
};
use crate::tabs::{Placement, TabId};
use crate::uninstaller::{self, UninstallError};
use crate::userscripts::UserScriptRule;
use crate::vault::{
    ContactProfile, DocumentEntry, OpenError, PasswordEntry, PaymentMethod, SecretKind, Vault, VaultCounts,
};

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
        "state": if item.asks { json!("unsure") } else { json!(item.state) },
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

/// A download of the stored list. One that runs does so in another window: this one shows its own.
pub(super) fn record_json(record: &DownloadRecord) -> serde_json::Value {
    json!({
        "id": format!("d{}", record.id),
        "fileName": record.file_name,
        "url": record.url,
        "state": if record.state == DownloadState::InProgress { "elsewhere" } else { record.state.as_str() },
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

/// An entry of the vault for the list of a page: whether it has a secret, never which.
fn without_secret(entry: &impl serde::Serialize, field: &str) -> serde_json::Value {
    let mut entry = json!(entry);
    if let Some(fields) = entry.as_object_mut() {
        let secret = fields.remove(field);
        let has = secret.as_ref().and_then(|s| s.as_str()).is_some_and(|s| !s.is_empty());
        fields.insert("hasSecret".into(), has.into());
    }
    entry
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


/// How long our own downloader may take to get the file that the web engine holds already.
const ANSWER_LIMIT: Duration = Duration::from_secs(5);
/// How often to look whether the engine is faster.
const OFFER_CHECK: Duration = Duration::from_millis(200);

/// How long the engine may take to remove what it wrote of a file that our own downloader begins anew.
const REMOVAL_LIMIT: Duration = Duration::from_secs(3);

/// A download of the web engine whose server fell silent. Our own downloader asks for the file once more, as
/// soon as the engine has let go of it.
pub(super) struct TakenOver {
    id: u64,
    request: PendingDownload,
    until: Instant,
}

/// What the web engine holds while our own downloader asks for the same file.
pub(super) struct Offered {
    offer: u64,
    /// Until when our own downloader may answer.
    until: Instant,
    /// The person chose a file that is already there.
    replaces: bool,
}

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
                "adblockLists": self.lists_status(),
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
            Capability::TimeMachine => self.machine_state(),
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
        if cap == Capability::ErrorPage
            && let Some(url) = self.tab_errors.get(&tab).filter(|e| e.code == FILE_NOT_SHOWN).map(|e| e.url.clone())
        {
            self.describe_file(tab, url);
        }
    }

    /// Settings saves all settings at once: with its older copy, the next choice there took back what
    /// was changed somewhere else.
    pub(super) fn settings_pages_follow(&self) {
        for tab in self.tabs_showing(InternalPage::Settings) {
            self.send_page_state(tab, Capability::Settings);
        }
    }

    /// Reply to an internal page, re-checking that the tab still shows that
    /// page (it could have navigated away in the meantime).
    pub(super) fn send_to_page(&self, tab: TabId, cap: Capability, value: &serde_json::Value) {
        if matches!(cap, Capability::Web | Capability::Chrome | Capability::Overlay) {
            return;
        }
        let Some(view) = self.views.view(tab) else { return };
        let still_same = view.url().is_ok_and(|u| self.rights_of(tab, &u) == cap);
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
        if !self.is_for_me(&event) {
            return;
        }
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
                // They come after the bookmarks, and the bar may have been drawn in between.
                self.chrome_dirty = true;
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
            Answer::Imported {
                batch_id,
                bookmarks_added,
                folders_added,
                duplicates_skipped,
                history_added,
                history_skipped,
            } => {
                if let Some(QueryTarget::ImportReply {
                    tab,
                    cap,
                    source_name,
                    left_out,
                    quick_links_added,
                    search_engines_found,
                    tabs,
                    mut warning,
                }) = target
                {
                    let tabs_found = tabs.as_ref().map_or(0, |session| session.tabs.len());
                    let workspace = tabs.and_then(|session| self.keep_imported_tabs(&source_name, *session, &batch_id));
                    let tabs_added = if workspace.is_some() { tabs_found } else { 0 };
                    if tabs_added < tabs_found {
                        let lost = i18n::t(&self.config.language, "settings.migration.tabsNotSaved");
                        warning = Some(warning.map_or(lost.clone(), |before| format!("{before} {lost}")));
                    }
                    let added =
                        bookmarks_added + folders_added + history_added + quick_links_added + search_engines_found + tabs_added;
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
                    // Nothing new came: the import before it is still the one to undo.
                    if added > 0 {
                        self.latest_import_batch = Some(summary);
                    }
                    self.send_to_page(
                        tab,
                        cap,
                        &json!({
                            "type": "importResult",
                            "ok": true,
                            "batchId": batch_id,
                            "bookmarksImported": bookmarks_added,
                            "bookmarksSkipped": duplicates_skipped + left_out,
                            "foldersAdded": folders_added,
                            "historyImported": history_added,
                            "historySkipped": history_skipped,
                            "quickLinksAdded": quick_links_added,
                            "searchEnginesFound": search_engines_found,
                            "tabsAdded": tabs_added,
                            "workspace": workspace,
                            "warning": warning,
                            "latestImportBatch": self.latest_import_batch,
                        }),
                    );
                }
            }
            Answer::ImportUndone(undone) => {
                self.forget_imported_tabs(&undone.batch_id);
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
                if let Some(QueryTarget::Page(tab, _)) = target {
                    return self.send_icons(tab, pairs);
                }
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
                    self.store_download(finish_job(id, item));
                }
            }
            Answer::BookmarksChanged => {
                if !self.is_private() {
                    self.query(QueryTarget::BookmarkCache, Query::Bookmarks { text: String::new() });
                    self.query(QueryTarget::BookmarkCache, Query::BookmarkFolders);
                    for tab in self.tabs_showing(InternalPage::Bookmarks) {
                        self.send_to_page(tab, Capability::Bookmarks, &json!({ "type": "bookmarksChanged" }));
                    }
                }
            }
            Answer::Cleared(ok) => match target {
                Some(QueryTarget::Clear) => self.clear_step_done(ok),
                Some(QueryTarget::DeleteBookmarks(tab, cap)) => {
                    self.send_to_page(tab, cap, &json!({ "type": "bookmarksDeleted", "ok": ok }));
                }
                _ => {}
            },
            Answer::StatsLoaded(snap) => self.on_stats_loaded(*snap),
            Answer::StatsReset => self.on_stats_reset(),
            Answer::KnownAnswers(known) => {
                if let Some(QueryTarget::Question(id)) = target {
                    self.on_known_answers(id, known);
                }
            }
            Answer::SiteAnswers(answers) => {
                if let Some(QueryTarget::Page(tab, cap)) = target {
                    self.on_site_answers(tab, cap, &answers, false);
                }
            }
            Answer::Failed => {
                let failed = json!({ "type": "readFailed" });
                match target {
                    // Nothing is known: the person decides.
                    Some(QueryTarget::Question(id)) => self.on_known_answers(id, Known::default()),
                    Some(QueryTarget::Page(tab, cap)) => self.send_to_page(tab, cap, &failed),
                    Some(QueryTarget::ImportReply { tab, cap, .. }) => self.import_failed(tab, cap, "importNotSaved"),
                    // The numbers of the statistics come without a tag.
                    None if event.tag == 0 => {
                        for tab in self.tabs_showing(InternalPage::Stats) {
                            self.send_to_page(tab, Capability::Stats, &failed);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    pub(super) fn on_stats_loaded(&mut self, mut snap: crate::stats::StatsSnapshot) {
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
            if result.is_ok() {
                // They would open nothing.
                super::webapps::forget_all(&paths);
                profiles::forget_outside(&paths, delete_data);
            }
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

    /// Ask where to save a file, and go on with the answer.
    pub(super) fn start_save_as_download(&mut self, req: PendingDownload) {
        let dir = downloads::download_dir(&self.config.downloads.folder);
        let suggested = downloads::sanitize_file_name(&req.suggested_name);
        #[cfg(target_os = "windows")]
        {
            let hwnd = self.views.hwnd_raw();
            let default_dir = dir.is_dir().then_some(dir);
            let proxy = self.proxy.clone();
            let window = self.views.window_id();
            let offer = req.offer;
            let dialog = std::thread::Builder::new().name("gw-save-dialog".into()).spawn(move || {
                let chosen_path = platform::pick_save_file_off_thread(hwnd, default_dir, suggested);
                let _ = proxy.send_event(UserEvent::Download {
                    window,
                    notice: DownloadNotice::SaveChosen { request: req, chosen_path },
                });
            });
            if let Err(e) = dialog {
                tracing::error!("could not ask where to save a file: {e}");
                offer.into_iter().for_each(platform::drop_offer);
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            if let Some(dest) = self.views.pick_save_file(dir.is_dir().then_some(dir.as_path()), &suggested) {
                self.start_download(req, dest);
            }
        }
    }

    pub(super) fn on_download_requested(&mut self, req: PendingDownload) {
        if self.is_extension_wanted(&req.url) {
            req.offer.into_iter().for_each(platform::drop_offer);
            return self.on_extension_act(ExtensionAct::Get, "", "");
        }
        if self.config.downloads.ask_before_download {
            return self.start_save_as_download(req);
        }
        let dir = downloads::download_dir(&self.config.downloads.folder);
        if let Err(e) = downloads::prepare_folder(&dir) {
            tracing::warn!("no files can be saved in the downloads folder: {e}");
            req.offer.into_iter().for_each(platform::drop_offer);
            self.on_download(DownloadNotice::NoFolder { request: req });
            return;
        }
        let (name, url) = (&req.suggested_name, &req.url);
        let dest = self.downloads.borrow().reserve_unique_path(&dir, name, url, downloads::is_spoken_for);
        self.start_download(req, dest);
    }

    fn remember_download_request(&mut self, id: u64, req: PendingDownload) {
        // To ask for it again, without what the engine had.
        self.download_requests.insert(id, PendingDownload { offer: None, ..req });
        if self.download_requests.len() > downloads::MAX_SESSION_ITEMS {
            self.prune_download_requests();
        }
    }

    fn prune_download_requests(&mut self) {
        let keep: std::collections::HashSet<u64> = self.downloads.borrow().items().iter().map(|d| d.id).collect();
        self.download_requests.retain(|k, _| keep.contains(k));
        maybe_shrink_map(&mut self.download_requests);
    }

    fn notify_download_started(&self) {
        if !self.full_screen.is_on() {
            self.views.eval_chrome("window.mb && window.mb.onDownloadStarted && window.mb.onDownloadStarted();");
        }
    }

    /// Save a file, by the web engine or by our own downloader ([`downloads::engine_writes`]).
    fn start_download(&mut self, req: PendingDownload, dest: PathBuf) {
        let prefs = &self.config.downloads;
        // The engine reads on while the person looks for a folder.
        let engine = req.offer.is_some_and(|offer| {
            downloads::engine_writes(&req.url, &req.suggested_name, req.total_bytes, prefs.accelerated, req.checked)
                || downloads::is_ahead(platform::offered_bytes(offer), req.total_bytes)
        });
        let (id, dest) = {
            let mut model = self.downloads.borrow_mut();
            let started = model.start_at(&req.url, dest, req.total_bytes, prefs.accelerated && !engine);
            model.allow_pause(started.0);
            started
        };
        // A name that the browser chose is free: only the dialog offers one that isn't, and asks. A
        // file that appears later was never part of that question.
        let replaces = downloads::is_taken(&dest);
        self.remember_download_request(id, req.clone());
        self.store_start(id);
        // The site gave the engine nothing: ours would only say why, and never bring a program that
        // SmartScreen didn't see.
        let unseen = req.offer.is_none() && downloads::only_through_engine(&req.suggested_name, None, self.checks_files());
        match req.offer {
            None if unseen => {
                let error = Some(format!("{}no answer for the engine", downloader::NOT_GIVEN));
                self.end_download(id, false, false, None, None, error);
            }
            Some(offer) if engine => self.let_engine_write(id, offer, replaces),
            _ => self.fetch(id, req, dest, replaces),
        }
        self.notify_download_started();
        self.downloads_dirty = true;
        self.chrome_dirty = true;
    }

    /// Our own downloader asks for the file. What the engine offered stays open until there is an answer.
    fn fetch(&mut self, id: u64, req: PendingDownload, dest_path: PathBuf, replaces: bool) {
        let offered = req.offer.and(req.total_bytes);
        if let Some(offer) = req.offer {
            self.offered.insert(id, Offered { offer, until: Instant::now() + ANSWER_LIMIT, replaces });
        }
        let dl_req = DownloadRequest {
            id,
            url: req.url,
            replaces,
            dest_path,
            user_agent: req.user_agent,
            referer: req.referer,
            cookies: req.cookies,
            accelerated: self.config.downloads.accelerated,
            connections: self.config.downloads.accel_connections,
            min_multipart_bytes: downloader::MIN_MULTIPART_BYTES,
            offered,
            not_a_page: req.not_a_page,
        };
        let proxy = self.proxy.clone();
        let window = self.views.window_id();
        let ctrl = downloader::spawn(dl_req, move |ev| {
            let notice = match ev {
                DownloaderEvent::Accepted { id } => DownloadNotice::AccelAccepted { id },
                DownloaderEvent::Refused { id } => DownloadNotice::AccelRefused { id },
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
    }

    /// The web engine writes the file that it offered.
    fn let_engine_write(&mut self, id: u64, offer: u64, replaces: bool) {
        let Some((dest, paused)) =
            self.downloads.borrow().get(id).map(|d| (d.path.clone(), d.state == DownloadState::Paused))
        else {
            return platform::drop_offer(offer);
        };
        if !platform::take_offer(offer, id, &dest, replaces) {
            let error = Some(format!("{}the engine has it no more", downloader::NOT_GIVEN));
            self.end_download(id, false, false, None, None, error);
        } else if paused {
            platform::pause_download(id, true);
        }
    }

    /// Our own downloader got no such file, or no answer in time: the engine still has it.
    fn give_back(&mut self, id: u64) {
        let Some(Offered { offer, replaces, .. }) = self.offered.remove(&id) else { return };
        if self.active_downloads.get(&id).is_some_and(|ctrl| !ctrl.withdraw()) {
            // It began in this very moment.
            return platform::drop_offer(offer);
        }
        self.active_downloads.remove(&id);
        tracing::debug!("download {id}: the site gives the file only to the engine");
        self.let_engine_write(id, offer, replaces);
    }

    /// Follow what the web engine writes, and wait no longer than needed for our own downloader.
    /// Returns when to come back.
    pub(super) fn tick_downloads(&mut self, now: Instant) -> Option<Instant> {
        let model = self.downloads.borrow();
        let total = |id: u64| model.get(id).and_then(|d| d.total);
        let given_back = |(&id, held): (&u64, &Offered)| {
            (now >= held.until || downloads::is_ahead(platform::offered_bytes(held.offer), total(id))).then_some(id)
        };
        let back: Vec<u64> = self.offered.iter().filter_map(given_back).collect();
        drop(model);
        for id in back {
            self.give_back(id);
        }
        let look = platform::check_downloads(now);
        self.views.release_parked();
        let silence = self.end_silence(now);
        let soon = (!self.offered.is_empty() || !self.taken_over.is_empty()).then_some(now + OFFER_CHECK);
        soon.into_iter().chain(look).chain(silence).min()
    }

    /// A server can keep a connection open and send nothing, and no engine gives such a download up: it stood
    /// at 1 % for good. Our own downloader asks once more, and says why when that doesn't help either.
    /// Returns when the next one has waited for long enough.
    fn end_silence(&mut self, now: Instant) -> Option<Instant> {
        let ours = |id| self.active_downloads.contains_key(&id) || self.offered.contains_key(&id);
        let (silent, next) = self.downloads.borrow().silent(now, |id| ours(id) || self.taken_over.iter().any(|t| t.id == id));
        for id in silent {
            tracing::info!("download {id}: the server fell silent");
            let known = self.download_requests.get(&id).filter(|req| is_web(&req.url));
            let known = known.filter(|req| !downloads::only_through_engine(&req.suggested_name, None, self.checks_files()));
            match known.cloned() {
                Some(request) => {
                    self.download_requests.remove(&id);
                    self.download_peak_speed.remove(&id);
                    let Some(new) = self.downloads.borrow_mut().begin_anew(id) else { continue };
                    self.views.engine().cancel_download(id);
                    self.remember_download_request(new, request.clone());
                    // What the engine called a file is one. A page instead of it asks for something else first.
                    let request = PendingDownload { not_a_page: true, offer: None, ..request };
                    self.taken_over.push(TakenOver { id: new, request, until: now + REMOVAL_LIMIT });
                }
                None => {
                    self.end_download(id, false, false, None, None, Some(downloader::SILENT.into()));
                    self.views.engine().cancel_download(id);
                }
            }
            self.downloads_dirty = true;
            self.chrome_dirty = true;
        }
        let model = Rc::clone(&self.downloads);
        let left = |path: &Path| downloads::is_taken(path) || downloads::is_taken(&downloader::part_path_for(path));
        let ready = |t: &mut TakenOver| now >= t.until || model.borrow().get(t.id).is_none_or(|d| !left(&d.path));
        let ready: Vec<TakenOver> = self.taken_over.extract_if(.., ready).collect();
        for TakenOver { id, request, .. } in ready {
            let found = self.downloads.borrow().get(id).filter(|d| downloads::is_running(d)).map(|d| (d.path.clone(), d.state));
            let Some((path, state)) = found else { continue };
            self.fetch(id, request, path, false);
            if state == DownloadState::Paused
                && let Some(ctrl) = self.active_downloads.get(&id)
            {
                ctrl.pause();
            }
        }
        next
    }

    pub(super) fn on_download(&mut self, notice: DownloadNotice) {
        match notice {
            DownloadNotice::Started(id) => {
                self.store_start(id);
                self.notify_download_started();
            }
            DownloadNotice::Progress(id) => {
                let speed = self.downloads.borrow().get(id).filter(|d| d.state == DownloadState::InProgress).map(|d| d.speed_bps);
                if let Some(speed) = speed {
                    let peak = self.download_peak_speed.entry(id).or_insert(0);
                    *peak = (*peak).max(speed);
                }
            }
            DownloadNotice::Unsure(_) => {
                // It needs an answer, whatever the panel does with files that are done.
                self.show_downloads();
            }
            DownloadNotice::Picture { url, saved } => {
                let id = {
                    let mut model = self.downloads.borrow_mut();
                    match saved {
                        Ok((path, bytes)) => {
                            let (id, _) = model.start_at(&url, path.clone(), Some(bytes), false);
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
            DownloadNotice::Finished(id) => self.settle_download(id, true),
            DownloadNotice::SaveChosen { request, chosen_path } => {
                match chosen_path {
                    Some(dest) => self.start_download(request, dest),
                    None => request.offer.into_iter().for_each(platform::drop_offer),
                }
                return;
            }
            // A notice of one that was cancelled, or that the engine has by now.
            DownloadNotice::AccelAccepted { id }
            | DownloadNotice::AccelRefused { id }
            | DownloadNotice::AccelProgress { id, .. }
            | DownloadNotice::AccelFinished { id, .. }
                if !self.active_downloads.contains_key(&id) =>
            {
                return;
            }
            DownloadNotice::AccelAccepted { id } => {
                if let Some(held) = self.offered.remove(&id) {
                    platform::drop_offer(held.offer);
                }
                return;
            }
            DownloadNotice::AccelRefused { id } => self.give_back(id),
            DownloadNotice::AccelProgress { id, received, total, speed_bps, eta_secs, segments } => {
                let peak = self.download_peak_speed.entry(id).or_insert(0);
                *peak = (*peak).max(speed_bps);
                self.downloads.borrow_mut().progress_detailed(id, received, total, speed_bps, eta_secs, segments);
            }
            DownloadNotice::AccelFinished { id, success, cancelled, final_path, total, error } => {
                self.end_download(id, success, cancelled, final_path, total, error);
            }
        }
        self.downloads_dirty = true;
        self.chrome_dirty = true;
    }

    /// Our own downloader is done with a file.
    fn end_download(
        &mut self,
        id: u64,
        success: bool,
        cancelled: bool,
        final_path: Option<PathBuf>,
        total: Option<u64>,
        error: Option<String>,
    ) {
        self.active_downloads.remove(&id);
        maybe_shrink_map(&mut self.active_downloads);
        {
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
        }
        self.settle_download(id, success);
    }

    /// A download is over: store it, count it, and open what the person asked for.
    fn settle_download(&mut self, id: u64, show_panel: bool) {
        self.store_end(id);
        let peak = self.download_peak_speed.remove(&id).unwrap_or_default();
        maybe_shrink_map(&mut self.download_peak_speed);
        let mut show_panel = show_panel;
        let open = self.downloads.borrow_mut().take_open_when_done(id);
        let done = self.downloads.borrow().get(id).filter(|d| d.state == DownloadState::Completed).cloned();
        if let Some(item) = done {
            self.stats.record_download_completed(
                &item.file_name,
                item.total.unwrap_or(item.received),
                item.speed_bps,
                peak,
                item.accelerated,
            );
            show_panel &= !self.show_after_all(&item.url, &item.path);
            if open && item.path.is_file() {
                // Nobody looks when a program would start by itself.
                if downloads::runs(&item.file_name) {
                    platform::reveal_path(&item.path);
                } else {
                    platform::open_path(&item.path);
                }
            }
        }
        if show_panel && self.config.downloads.show_panel_on_complete {
            self.show_downloads();
        }
    }

    /// Open the panel, unless another one is open.
    fn show_downloads(&self) {
        if self.overlay.panel.is_none() {
            self.views.eval_chrome("window.mb && window.mb.onDownloadComplete && window.mb.onDownloadComplete();");
        }
    }

    pub(super) fn pause_download(&mut self, id: &str) {
        if let Some(DownloadRef::Session(n)) = parse_download_id(id) {
            self.set_download_paused(n, true);
        }
    }

    pub(super) fn resume_download(&mut self, id: &str) {
        if let Some(DownloadRef::Session(n)) = parse_download_id(id) {
            self.set_download_paused(n, false);
        }
    }

    fn set_download_paused(&mut self, id: u64, paused: bool) {
        let done = match self.active_downloads.get(&id) {
            Some(ctrl) if paused => {
                ctrl.pause();
                true
            }
            Some(ctrl) => {
                ctrl.resume();
                true
            }
            None => self.taken_over.iter().any(|t| t.id == id) || platform::pause_download(id, paused),
        };
        if done && self.downloads.borrow_mut().set_paused(id, paused) {
            self.downloads_dirty = true;
            self.chrome_dirty = true;
        }
    }

    /// Keep a file that SmartScreen said nothing about.
    pub(super) fn keep_download(&mut self, id: &str) {
        if let Some(DownloadRef::Session(n)) = parse_download_id(id) {
            platform::keep_download(n);
        }
    }

    pub(super) fn cancel_download(&mut self, id: &str) {
        let Some(DownloadRef::Session(n)) = parse_download_id(id) else { return };
        if let Some(held) = self.offered.remove(&n) {
            platform::drop_offer(held.offer);
        }
        if let Some(ctrl) = self.active_downloads.remove(&n) {
            ctrl.cancel();
            maybe_shrink_map(&mut self.active_downloads);
        } else {
            self.views.engine().cancel_download(n);
        }
        self.download_peak_speed.remove(&n);
        if self.downloads.borrow_mut().cancel(n).is_some() {
            self.store_end(n);
        }
        self.downloads_dirty = true;
        self.chrome_dirty = true;
    }

    /// The window closes, and what runs in it ends, except where the engine goes on without it. It may have a
    /// whole file whose end it didn't tell: that one stays.
    pub(super) fn end_downloads(&mut self) {
        let mut ours: Vec<u64> = self.active_downloads.keys().copied().collect();
        for ctrl in self.active_downloads.values() {
            ctrl.cancel();
        }
        self.active_downloads.clear();
        self.offered.clear();
        ours.extend(self.taken_over.drain(..).map(|t| t.id));
        let ids: Vec<u64> =
            self.downloads.borrow().items().iter().filter(|d| downloads::is_running(d)).map(|d| d.id).collect();
        self.gone.set(true);
        self.views.end_downloads();
        for id in ids.into_iter().filter(|id| !platform::DOWNLOADS_GO_ON || ours.contains(id)) {
            {
                // Nobody would tell the end later, and the other windows would show it as one that runs. When
                // its file could not be removed, the next start does that, but only for one without an end.
                let mut model = self.downloads.borrow_mut();
                let left = |d: &DownloadItem| downloads::is_taken(&downloader::part_path_for(&d.path));
                if model.get(id).is_some_and(|d| downloads::is_running(d) && !left(d)) {
                    model.finish(id, false, None);
                }
            }
            self.store_end(id);
        }
    }

    /// The stored list changes, which the other windows show too.
    fn store_download(&self, job: Job) {
        self.storage.send(job);
        self.tell_windows(News::Downloads { cleared: false });
    }

    /// The stored list gets a download that starts. A private window has no list.
    fn store_start(&self, id: u64) {
        if self.storage_policy.allows_download_history_write()
            && let Some(item) = self.downloads.borrow().get(id)
        {
            self.store_download(Job::AddDownload {
                local: id,
                url: item.url.clone(),
                path: item.path.display().to_string(),
                file_name: item.file_name.clone(),
            });
        }
    }

    /// The stored list learns how a download ended.
    fn store_end(&self, id: u64) {
        let job = end_of_download(&self.downloads.borrow(), id);
        if let Some(job) = job.filter(|_| self.storage_policy.allows_download_history_write()) {
            self.store_download(job);
        }
    }

    /// Another window started or ended a download, or took some off the list.
    pub(super) fn read_downloads_again(&mut self, cleared: bool) {
        if cleared {
            self.downloads.borrow_mut().clear_finished();
            self.prune_download_requests();
            self.downloads_dirty = true;
            self.chrome_dirty = true;
        }
        let tabs = self.tabs_showing(InternalPage::Downloads);
        let panel = self.overlay.panel == Some(super::overlay::PanelKind::Downloads);
        if tabs.is_empty() && !panel {
            // The panel reads it when it opens.
            self.stored_downloads.clear();
        }
        let shown = tabs.into_iter().map(|tab| QueryTarget::Page(tab, Capability::Downloads));
        for target in shown.chain(panel.then_some(QueryTarget::DownloadsPopover)) {
            self.query(target, Query::Downloads { limit: DOWNLOADS_PAGE });
        }
    }

    pub(super) fn toggle_open_when_done(&mut self, id: &str) {
        let Some(DownloadRef::Session(n)) = parse_download_id(id) else { return };
        if self.downloads.borrow_mut().toggle_open_when_done(n).is_some() {
            self.downloads_dirty = true;
            self.chrome_dirty = true;
        }
    }

    /// Whether SmartScreen looks at what the engine downloads.
    fn checks_files(&self) -> bool {
        cfg!(windows) && self.engine_switches.smart_screen
    }

    /// Ask for a file from a menu, with a question where to save it.
    pub(super) fn save_from_menu(&mut self, req: PendingDownload) {
        if downloads::only_through_engine(&req.suggested_name, None, self.checks_files()) {
            return self.download_in_tab(&req.url);
        }
        self.start_save_as_download(req);
    }

    /// Let the engine ask for a file. The tab closes when the answer is one ([`Self::on_download_requested`]).
    fn download_in_tab(&mut self, url: &str) {
        self.open_behind(None, url, Placement::End);
    }

    pub(super) fn retry_download(&mut self, id: &str) {
        let mut before = None;
        let req = match parse_download_id(id) {
            Some(DownloadRef::Session(n)) => {
                let model = self.downloads.borrow();
                let Some(item) = model
                    .get(n)
                    .filter(|d| matches!(d.state, DownloadState::Failed | DownloadState::Cancelled))
                else {
                    return;
                };
                before = item.error.clone();
                self.download_requests.get(&n).cloned().unwrap_or_else(|| PendingDownload {
                    url: item.url.clone(),
                    suggested_name: item.file_name.clone(),
                    total_bytes: item.total,
                    not_a_page: downloads::is_no_page(&item.file_name),
                    ..Default::default()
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
                PendingDownload {
                    url: record.url.clone(),
                    suggested_name: record.file_name.clone(),
                    total_bytes: record.total.and_then(|t| u64::try_from(t).ok()),
                    not_a_page: downloads::is_no_page(&record.file_name),
                    ..Default::default()
                }
            }
            None => return,
        };
        if !is_web(&req.url) {
            return;
        }
        if downloads::only_through_engine(&req.suggested_name, before.as_deref(), self.checks_files()) {
            self.download_in_tab(&req.url);
        } else {
            self.on_download_requested(req);
        }
    }

    pub(super) fn open_downloads_folder(&mut self) {
        let dir = downloads::download_dir(&self.config.downloads.folder);
        if dir.is_dir() || std::fs::create_dir_all(&dir).is_ok() {
            platform::open_path(&dir);
        }
    }

    pub(super) fn pause_all_downloads(&mut self) {
        let running = |d: &&DownloadItem| d.state == DownloadState::InProgress && d.can_pause;
        let ids: Vec<u64> = self.downloads.borrow().items().iter().filter(running).map(|d| d.id).collect();
        for id in ids {
            self.set_download_paused(id, true);
        }
    }

    /// Push download progress to open popovers and Downloads pages.
    pub(super) fn flush_downloads(&mut self) {
        self.downloads_dirty = false;
        self.windows.borrow_mut().set_downloads(self.number, self.downloads.borrow().active_count());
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
            // Without the mark of a download the system would start it and ask nothing: the file manager
            // of the person decides then.
            let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
            if downloads::runs(&name) && !downloader::is_marked(&path) {
                platform::reveal_path(&path);
            } else {
                platform::open_path(&path);
            }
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
                    self.store_download(Job::RemoveDownload { id: db });
                }
            }
            Some(DownloadRef::Stored(n)) => {
                self.stored_downloads.retain(|r| r.id != n);
                self.store_download(Job::RemoveDownload { id: n });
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
            self.tell_windows(News::Downloads { cleared: true });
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
        forms: bool,
        snapshots: bool,
        range: ClearRange,
    ) {
        if self.clearing.is_some() {
            return; // already running
        }
        let cutoff = range.cutoff_since(unix_now());
        let clear_favicons = favicons || cache;
        let kinds = ClearKinds {
            cache,
            cookies,
            history,
            downloads,
            forms,
            permissions: site_prefs,
            everything: false,
            since_epoch_secs: cutoff,
        };
        let engine = kinds != ClearKinds { since_epoch_secs: cutoff, ..Default::default() };
        let db_pending = !self.is_private();
        let snapshots = snapshots && self.clear_machine(cutoff);
        let pending = u8::from(db_pending) + u8::from(engine) + u8::from(snapshots);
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
                permissions: site_prefs,
                since: cutoff,
            };
            self.storage.send(Job::Clear { tag, what });
        }
        if history {
            self.forget_visits();
            self.tell_windows(News::ForgetVisits);
            if cutoff.is_none() {
                // A list of open tabs that could not be read.
                let _ = std::fs::remove_file(crate::config::set_aside(&self.paths.session_file()));
            }
        }
        if downloads {
            self.downloads.borrow_mut().clear_finished();
            self.prune_download_requests();
            self.stored_downloads.retain(|r| r.state == DownloadState::InProgress);
            self.downloads_dirty = true;
            self.tell_windows(News::Downloads { cleared: true });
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
            self.prompts.forget(None);
            self.tell_windows(News::ForgetAnswers(None));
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
            self.clear_engine(kinds);
        }
    }

    /// The end is told as [`UserEvent::DataCleared`].
    fn clear_engine(&mut self, kinds: ClearKinds) {
        let (proxy, window) = (self.proxy.clone(), self.views.window_id());
        let done = move |ok| drop(proxy.send_event(UserEvent::DataCleared { window, ok }));
        self.views.clear_data(kinds, Box::new(done));
    }

    /// The engine forgets what was typed in the forms of every website.
    pub fn forget_forms(&mut self) {
        self.views.clear_data(ClearKinds { forms: true, ..Default::default() }, Box::new(|_| {}));
    }

    /// What this window remembers of visited sites besides the pages that are open.
    pub(super) fn forget_visits(&mut self) {
        self.tabs.forget_closed();
        self.stats.forget_sites();
    }

    /// The engine can't forget one address, so its whole history goes when a person removes a page
    /// from ours: it only gives visited links their colour.
    pub(super) fn delete_history(&mut self, url: String) {
        self.storage.send(Job::DeleteHistory { url });
        self.views.clear_data(ClearKinds { history: true, ..Default::default() }, Box::new(|_| {}));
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
            | M::ImportBookmarksHtml { .. }
            | M::PreviewImport { .. }
            | M::AnswerImport { .. } => return self.import_failed(tab, cap, "privateNotice"),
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
        let _ = std::fs::remove_file(self.paths.workspaces_file());
        super::webapps::forget_all(&self.paths);
        self.forget_extensions();
        self.workspace = None;
        self.paths.wallpaper().remove();
        self.forget_notes();
        let vault = self.erase_vault();
        if let Err(e) = &vault {
            tracing::error!("the vault was not erased: {e}");
        }
        self.stay_out_of_startup();
        self.apply_config(Config::default());
        self.forget_visits();
        self.tell_windows(News::ForgetVisits);
        self.tell_windows(News::Downloads { cleared: true });
        self.tell_windows(News::Scripts(Vec::new()));
        let of_browser = [self.paths.session_file(), self.paths.config_file()];
        for file in of_browser.into_iter().chain([self.paths.workspaces_file(), self.paths.apps_file(), self.paths.window_file()]) {
            let _ = std::fs::remove_file(crate::config::set_aside(&file));
        }
        self.stats.take_delta();
        self.storage.send(Job::ResetStats);

        let pending = 2 + u8::from(self.clear_machine(None));
        self.clearing = Some(ClearJob { reply, pending, ok: vault.is_ok(), is_factory_reset: true });
        let tag = self.new_tag(QueryTarget::Clear);
        self.storage.send(Job::Clear {
            tag,
            what: ClearSelection {
                history: true,
                downloads: true,
                zoom: true,
                favicons: true,
                bookmarks: true,
                permissions: true,
                since: None,
            },
        });
        self.clear_engine(ClearKinds { everything: true, ..Default::default() });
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

    /// The browser that the person chose, while its profile is still there.
    fn detected_browser(&mut self, id: &str) -> Option<migration::DetectedBrowser> {
        if self.detected_browsers.is_empty() {
            self.detected_browsers = migration::detect_browsers();
        }
        self.detected_browsers.iter().find(|b| b.id == id && b.profile_path.is_dir()).cloned()
    }

    pub(super) fn preview_browser(
        &mut self,
        tab: TabId,
        cap: Capability,
        browser_id: &str,
        history_range: HistoryRange,
    ) {
        let Some(browser) = self.detected_browser(browser_id) else {
            let preview = BrowserPreview { browser_id: browser_id.to_string(), history_range, ..Default::default() };
            let warning = i18n::t(&self.config.language, "settings.migration.profileGone");
            self.send_to_page(tab, cap, &json!({ "type": "browserPreview", "preview": preview, "warning": warning }));
            return;
        };
        let proxy = self.proxy.clone();
        let window = self.views.window_id();
        let existing_links = self.config.quick_links.clone();
        let lang = self.config.language.clone();
        let _ = std::thread::Builder::new().name("migration-preview".into()).spawn(move || {
            let preview = migration::preview_browser(&browser, history_range, &existing_links, &lang);
            let _ = proxy.send_event(UserEvent::MigrationPreview { window, tab, cap, preview });
        });
    }

    pub(super) fn on_migration_preview(&self, tab: TabId, cap: Capability, preview: BrowserPreview) {
        let name = self.detected_browsers.iter().find(|b| b.id == preview.browser_id).map_or("", |b| b.name.as_str());
        let warning = self.not_read(name, &preview.unread);
        self.send_to_page(tab, cap, &json!({ "type": "browserPreview", "preview": preview, "warning": warning }));
    }

    /// What of the browser `from` could not be read, for the person.
    fn not_read(&self, from: &str, unread: &[&str]) -> Option<String> {
        let text = |key: &str| i18n::t(&self.config.language, &format!("settings.migration.{key}")).replace("{name}", from);
        // Closing the other browser, as the first sentence says, doesn't help with these.
        let (locked, files): (Vec<&str>, Vec<&str>) = unread.iter().partition(|&&what| what == "tabsLocked");
        let list = files.into_iter().map(text).collect::<Vec<_>>().join(", ");
        let files = (!list.is_empty()).then(|| text("notRead").replace("{list}", &list));
        let said: Vec<String> = files.into_iter().chain(locked.into_iter().map(text)).collect();
        (!said.is_empty()).then(|| said.join(" "))
    }

    pub(super) fn import_from_browser(&mut self, tab: TabId, cap: Capability, browser_id: &str, opts: ImportOptions) {
        if self.is_private() {
            return self.import_failed(tab, cap, "privateNotice");
        }
        let Some(browser) = self.detected_browser(browser_id) else {
            let error = i18n::t(&self.config.language, "settings.migration.profileGone");
            self.send_to_page(tab, cap, &json!({ "type": "importResult", "ok": false, "error": error }));
            return;
        };
        let proxy = self.proxy.clone();
        let window = self.views.window_id();
        let existing_links = self.config.quick_links.clone();
        let lang = self.config.language.clone();
        let reads = std::thread::Builder::new().name("migration".into()).spawn(move || {
            let source_name = if browser.profile_name.is_empty() || browser.profile_name == browser.name {
                browser.name.clone()
            } else {
                format!("{} ({})", browser.name, browser.profile_name)
            };
            let found = migration::read_browser(&browser, &opts, &existing_links, &lang, |stage, percent| {
                let stage = stage.to_string();
                let _ = proxy.send_event(UserEvent::MigrationProgress { window, tab, cap, stage, percent });
            });
            let payload = Box::new(MigrationPayload { source_name, found, duplicate_policy: opts.duplicate_policy });
            let _ = proxy.send_event(UserEvent::MigrationLoaded { window, tab, cap, payload });
        });
        if let Err(e) = reads {
            self.send_to_page(tab, cap, &json!({ "type": "importResult", "ok": false, "error": e.to_string() }));
        }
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
        self.query(QueryTarget::Page(tab, cap), Query::LatestImportBatch);
    }

    pub(super) fn get_bookmark_folders(&mut self, tab: TabId, cap: Capability) {
        if self.is_private() {
            self.send_to_page(tab, cap, &json!({ "type": "bookmarkFolders", "folders": [] }));
            return;
        }
        self.query(QueryTarget::Page(tab, cap), Query::BookmarkFolders);
    }

    pub(super) fn create_bookmark_folder(&mut self, name: &str, parent_id: Option<i64>) {
        if self.is_private() {
            return;
        }
        let tag = self.new_tag(QueryTarget::BookmarkCache);
        self.storage.send(Job::CreateBookmarkFolder { tag, name: name.trim().to_string(), parent_id });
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

    pub(super) fn on_migration_loaded(&mut self, tab: TabId, cap: Capability, payload: MigrationPayload) {
        let MigrationPayload { source_name, found, duplicate_policy } = payload;
        let warning = self.not_read(&source_name, &found.unread);
        let nothing = found.bookmarks.is_empty()
            && found.history.is_empty()
            && found.quick_links.is_empty()
            && found.search_engines.is_empty()
            && found.tabs.tabs.is_empty();
        if nothing {
            let empty = || i18n::t(&self.config.language, "settings.migration.importNothing").replace("{name}", &source_name);
            let error = warning.unwrap_or_else(empty);
            self.send_to_page(tab, cap, &json!({ "type": "importResult", "ok": false, "error": error }));
            return;
        }
        let tabs = self.new_tabs_of_import(found.tabs);
        let tabs_count = tabs.as_ref().map_or(0, |session| session.tabs.len());
        let added_links = found.quick_links.len();
        let mut search_engines_added = 0;
        if added_links > 0 || !found.search_engines.is_empty() {
            let mut next = self.config.clone();
            next.quick_links.extend(found.quick_links);
            search_engines_added = next.search.take_over(found.search_engines.iter().map(|e| (&e.engine, e.is_default)));
            self.apply_config(next);
            // These pages save all settings at once, and would write the older ones over what just came.
            for (page, cap) in [(InternalPage::Settings, Capability::Settings), (InternalPage::Welcome, Capability::Welcome)] {
                for tab in self.tabs_showing(page) {
                    self.send_page_state(tab, cap);
                }
            }
        }
        // Light async favicon pre-warm for up to 32 imported bookmarks.
        for bm in found.bookmarks.iter().take(32) {
            if let Some(origin) = crate::favicons::origin_of(&bm.url)
                && !self.favicon_keys.contains_key(&origin)
            {
                let icon_url = format!("{origin}/favicon.ico");
                self.storage.send(Job::CheckFavicon { origin, icon_url });
            }
        }
        let tag = self.new_tag(QueryTarget::ImportReply {
            tab,
            cap,
            source_name: source_name.clone(),
            left_out: found.left_out,
            quick_links_added: added_links,
            search_engines_found: search_engines_added,
            tabs: tabs.map(Box::new),
            warning,
        });
        self.storage.send(Job::ImportBatch {
            tag,
            batch_id: migration::generate_import_batch_id(),
            source_name,
            folders: found.folders,
            bookmarks: found.bookmarks,
            history: found.history,
            duplicate_policy,
            quick_links_count: added_links,
            search_engines_count: search_engines_added,
            tabs_count,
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
        let tag = self.new_tag(QueryTarget::ImportReply {
            tab,
            cap,
            source_name: "Netscape HTML".to_string(),
            left_out: tree.left_out,
            quick_links_added: 0,
            search_engines_found: 0,
            tabs: None,
            warning: None,
        });
        self.storage.send(Job::ImportBatch {
            tag,
            batch_id,
            source_name: "Netscape HTML".to_string(),
            folders: tree.folders,
            bookmarks: tree.bookmarks,
            history: Vec::new(),
            duplicate_policy: DuplicatePolicy::Skip,
            quick_links_count: 0,
            search_engines_count: 0,
            tabs_count: 0,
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

    /// Read a file with settings, and tell the page what it would change.
    pub(super) fn preview_import(&mut self, tab: TabId, cap: Capability, raw: &str, whole: bool) {
        if raw.len() > ipc::IMPORT_LIMIT {
            return self.import_failed(tab, cap, "importTooLarge");
        }
        let Some(import) = import_preview::read(raw, &self.config, whole) else {
            if whole {
                return self.import_failed(tab, cap, "importNotBackup");
            }
            return self.send_to_page(tab, cap, &json!({ "type": "customizationImported", "ok": false }));
        };
        let mut answer = import_preview::summary(&self.config, &self.userscripts.rules, &import);
        answer["type"] = "importPreview".into();
        answer["whole"] = whole.into();
        answer["number"] = self.import.ask(tab, whole, import).into();
        self.send_to_page(tab, cap, &answer);
    }

    /// The person saw the summary: use the file, or forget it.
    pub(super) fn answer_import(&mut self, tab: TabId, cap: Capability, number: u64, accept: bool) {
        let Some((whole, import)) = self.import.answer(tab, number).filter(|_| accept) else { return };
        let had = self.userscripts.rules.len();
        let engine = |config: &Config| (config.search.engine, config.search.custom_url.clone());
        let before = engine(&self.config);
        // First, so that the page finds its picture.
        let picture = import.picture.and_then(|url| crate::wallpaper::from_data_url(&url));
        let new_picture = picture.is_some_and(|picture| {
            let result = self.paths.wallpaper().save(&picture);
            result.inspect_err(|e| tracing::warn!("could not keep the New Tab picture: {e}")).is_ok()
        });
        self.apply_config(import.config);
        if new_picture {
            self.show_wallpaper();
        }
        if !import.scripts.is_empty() {
            let rules = import_preview::with_imported(&self.userscripts.rules, import.scripts);
            self.save_userscripts(tab, cap, rules);
        }
        // Somebody else may have made the file: say where the searches go from now on.
        let engine = (engine(&self.config) != before).then(|| self.config.search.engine_name().into_owned());
        let kind = if whole { "portableImported" } else { "customizationImported" };
        let scripts = self.userscripts.rules.len().saturating_sub(had);
        self.send_to_page(tab, cap, &json!({ "type": kind, "ok": true, "engine": engine, "scripts": scripts }));
        self.send_page_state(tab, cap);
    }

    pub(super) fn export_customization(&self, tab: TabId, cap: Capability) {
        let picture =
            self.config.new_tab.has_wallpaper.then(|| std::fs::read(self.paths.wallpaper().file(0)).ok()).flatten();
        let saved = customization::write(&self.config, picture.as_deref())
            .map_err(std::io::Error::other)
            .and_then(|json| self.save_export("customization.json", json.as_bytes(), false));
        self.send_to_page(tab, cap, &export_result("customizationExported", saved));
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
            self.tell_windows(News::Scripts(self.userscripts.rules.clone()));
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

    /// Settings that go back to how they came don't open the browser with the system.
    pub(super) fn stay_out_of_startup(&mut self) {
        if self.config.start_with_os
            && profiles::here().is_none()
            && let Err(e) = startup::forget_autostart()
        {
            tracing::warn!("the browser still starts with the system: {e}");
        }
    }

    pub(super) fn set_autostart(&mut self, tab: TabId, cap: Capability, enabled: bool) {
        // The entry of the system starts the main profile, which has the switch for it.
        let done = if profiles::here().is_none() { startup::set_autostart(enabled) } else { Err("another profile".into()) };
        match done {
            Ok(()) => {
                self.config.start_with_os = enabled;
                self.save_config();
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
        self.vault_used = Instant::now();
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
            .map(|t| (t.id, self.rights_of(t.id, &t.url)))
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
            // The page asks for each secret when the person wants to see it.
            Ok(json!({
                "type": "vaultData",
                "ok": true,
                "isPrivate": is_private,
                "passwords": passwords.iter().map(|e| without_secret(e, "password")).collect::<Vec<_>>(),
                "payments": payments.iter().map(|e| without_secret(e, "number")).collect::<Vec<_>>(),
                "contacts": contacts,
                "documents": documents.iter().map(|e| without_secret(e, "number")).collect::<Vec<_>>(),
                "counts": counts,
                "damaged": saved > read,
            }))
        });
        let mut payload = listed
            .unwrap_or_else(|e| json!({ "type": "vaultData", "ok": false, "isPrivate": is_private, "error": e }));
        payload["keyInFile"] = (!is_private && crate::vault::key_is_readable(&self.paths.data_dir)).into();
        self.send_to_page(tab, cap, &payload);
    }

    pub(super) fn vault_save_password(&mut self, tab: TabId, cap: Capability, entry: PasswordEntry) {
        if !matches!(cap, Capability::Settings | Capability::Passwords) {
            return;
        }
        let payload = match self.with_vault(|v| Ok((v.save_password(&entry)?, v.counts()))) {
            Ok((saved, counts)) => {
                json!({ "type": "vaultSaved", "kind": "password", "ok": true, "entry": without_secret(&saved, "password"), "counts": counts })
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
        let csv = self.with_vault(Vault::export_passwords_csv).map_err(std::io::Error::other);
        let marked = csv.as_ref().map_or(0, |(_, marked)| *marked);
        // Everybody who can read the file can read them: the person chooses the place.
        let saved = match csv {
            Err(e) => Err(e),
            Ok((csv, _)) => {
                let folder = downloads::download_dir(&self.config.downloads.folder);
                let folder = folder.is_dir().then_some(folder.as_path());
                let Some(path) = self.views.pick_save_file(folder, "passwords.csv") else { return };
                downloads::save_secret(&path, csv.as_bytes()).map(|()| path)
            }
        };
        let mut answer = export_result("vaultExportResult", saved);
        answer["marked"] = marked.into();
        self.send_to_page(tab, cap, &answer);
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
                json!({ "type": "vaultSaved", "kind": "payment", "ok": true, "entry": without_secret(&saved, "number"), "counts": counts })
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
                json!({ "type": "vaultSaved", "kind": "document", "ok": true, "entry": without_secret(&saved, "number"), "counts": counts })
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

    /// The files go as they are: the vault may never have been open, or its key may be gone.
    fn erase_vault(&mut self) -> Result<(), String> {
        if self.is_private() {
            return self.with_vault(|vault| vault.wipe_all().map(drop));
        }
        self.close_erased_vault();
        self.tell_windows(News::VaultErased);
        Vault::erase(&self.paths.data_dir)
    }

    pub(super) fn close_erased_vault(&mut self) {
        self.vault = None;
        self.login_to_save = None;
        self.chrome_dirty |= !self.tab_has_saved_passwords.is_empty();
        self.tab_has_saved_passwords.clear();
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
        let payload = match self.erase_vault() {
            Ok(()) => json!({ "type": "vaultWiped", "ok": true, "counts": VaultCounts::default() }),
            Err(e) => json!({ "type": "vaultWiped", "ok": false, "error": e }),
        };
        self.send_to_page(tab, cap, &payload);
    }

    /// The page of the passwords has only passwords, Settings has all.
    pub(super) fn vault_secret(&mut self, tab: TabId, cap: Capability, kind: SecretKind, id: i64, copy: bool) {
        if cap != Capability::Settings && !(cap == Capability::Passwords && kind == SecretKind::Password) {
            return;
        }
        match self.with_vault(|v| v.secret(kind, id)) {
            Ok(Some(secret)) if copy => self.copy_secret(tab, cap, secret),
            answer => {
                let error = answer.as_ref().err().cloned();
                let secret = answer.ok().flatten();
                let ok = secret.is_some();
                let answer = json!({ "type": "vaultSecret", "ok": ok, "kind": kind, "id": id, "secret": secret, "error": error });
                self.send_to_page(tab, cap, &answer);
            }
        }
    }

    fn copy_secret(&mut self, tab: TabId, cap: Capability, text: String) {
        if !platform::copy_secret(&self.views.window, &text) {
            tracing::warn!("could not write to the clipboard");
            let failed = json!({ "type": "secretCopied", "ok": false });
            return self.send_to_page(tab, cap, &failed);
        }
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
            let _ = proxy.send_event(UserEvent::DiagnosticsReady { window, tab, url, payload });
        });
    }

    /// Tell the page about a file that the engine doesn't show what it is. A disk can be slow.
    fn describe_file(&self, tab: TabId, url: String) {
        let (proxy, window) = (self.proxy.clone(), self.views.window_id());
        let _ = std::thread::Builder::new().name("gw-file".into()).spawn(move || {
            let Some(path) = files::local_path(&url) else { return };
            let kind = files::look_at(&path);
            let text = kind.filter(|kind| *kind == files::Kind::Text).and_then(|_| files::read_text(&path));
            let (text, more) = text.unzip();
            let kind = kind.map_or("missing", files::Kind::name);
            let payload = json!({ "type": "fileState", "kind": kind, "text": text, "more": more });
            let _ = proxy.send_event(UserEvent::DiagnosticsReady { window, tab, url, payload });
        });
    }

    /// A link led to this file, and only the type that the server gave it made it a download.
    fn show_after_all(&mut self, url: &str, path: &Path) -> bool {
        let Some(at) = self.not_shown.iter().position(|(given, ..)| given == url) else { return false };
        let (_, declared, since) = self.not_shown.swap_remove(at);
        let kind = files::look_at(path).filter(|kind| files::is_for_a_tab(*kind, &declared));
        let Some(address) = kind.and_then(|_| url::Url::from_file_path(path).ok()) else { return false };
        if since.elapsed() > SHOWS_WITHIN {
            return false;
        }
        self.open_tab(address.as_str(), Placement::AfterActive);
        true
    }

    pub(super) fn open_network_settings(&self) -> bool {
        cfg!(target_os = "windows") && platform::open_path(Path::new("ms-settings:network-proxy"))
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

/// What the stored list has to know of a download that is over. One of a private window isn't in it.
pub(super) fn end_of_download(model: &downloads::Downloads, id: u64) -> Option<Job> {
    let item = model.get(id).filter(|d| !downloads::is_running(d))?;
    Some(finish_job(item.db_id?, item))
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
    fn a_list_says_that_there_is_a_secret_and_not_which() {
        let entry = |password: &str| crate::vault::PasswordEntry {
            username: "ana".into(),
            password: password.into(),
            ..Default::default()
        };
        let sent = without_secret(&entry("s3cret"), "password");
        assert!(!sent.to_string().contains("s3cret"));
        assert_eq!((&sent["username"], &sent["hasSecret"]), (&json!("ana"), &json!(true)));
        assert_eq!(without_secret(&entry(""), "password")["hasSecret"], false);
    }

    /// The folders are asked for after the bookmarks, and come in an answer of their own. Without a new
    /// drawing the bar stayed without them, and without what is in them. The answer needs a browser to
    /// run: its text is checked instead.
    #[test]
    fn folders_that_arrive_draw_the_bookmarks_bar_again() {
        let code = include_str!("pages.rs");
        let answer = code.split("Answer::BookmarkFolders(folders) => {").nth(1).unwrap();
        let answer = answer.split("Answer::Totals").next().unwrap();
        assert!(answer.contains("self.chrome_dirty = true;"));
    }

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
