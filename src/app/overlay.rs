//! The overlay view: address bar suggestions, the find bar and the small
//! popovers (bookmark, blocker shield, downloads).
//!
//! Content is pushed as JSON with `window.ov.show(...)`; the overlay page
//! renders it and reports its height (`overlaySize`), and only then is the
//! view placed and shown, so it never flashes at the wrong size.

use std::time::{Duration, Instant};

use serde_json::json;

use super::{Browser, QueryTarget, is_new_tab, is_web};
use crate::adblock::AdBlocker;
use crate::config::sanitize_hosts;
use crate::ipc::Panel;
use crate::navigation::{self, OmniboxTarget};
use crate::page_scripts;
use crate::protocol;
use crate::storage::{Bookmark, Job, Query, Suggestion, unix_now};
use crate::tabs::TabId;
use crate::webview::LogicalRect;

/// Suggestions from history and bookmarks (plus the typed text itself).
const SUGGESTIONS: usize = 6;
const FIND_WIDTH: f64 = 380.0;
const MARGIN: f64 = 8.0;
/// A popover closed this recently by losing focus counts as "toggled off".
const REOPEN_GUARD: Duration = Duration::from_millis(350);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelKind {
    Suggestions,
    Find,
    Bookmark,
    Shield,
    Downloads,
}

#[derive(Debug, Default)]
pub(super) struct OverlayState {
    /// The overlay page has loaded.
    pub ready: bool,
    pub panel: Option<PanelKind>,
    /// Where the panel goes (height comes from the page).
    anchor: Option<LogicalRect>,
    last_height: f64,
    /// Script to run once the page is ready.
    pending: Option<String>,
    /// Latest text typed in the address bar (older answers are dropped).
    suggest_text: String,
    /// Where the suggestion list goes (under the address bar).
    anchor_hint: Option<LogicalRect>,
    /// The panel's data changed while it was open (re-render on flush).
    pub refresh_pending: bool,
    /// Which popover closed last, and when: a click on its button that
    /// blurred (and so closed) the popover must not open it again.
    closed: Option<(PanelKind, Instant)>,
}

#[derive(Debug, Default)]
pub(super) struct FindState {
    pub tab: Option<TabId>,
    text: String,
    total: u32,
    current: u32,
}

fn panel_width(panel: Panel) -> f64 {
    match panel {
        Panel::Bookmark => 320.0,
        Panel::Shield => 340.0,
        Panel::Downloads => 360.0,
    }
}

impl Browser {
    fn show_panel(&mut self, kind: PanelKind, anchor: LogicalRect, mut content: serde_json::Value) {
        match self.views.ensure_overlay() {
            Ok(true) => self.overlay.ready = false,
            Ok(false) => {}
            Err(e) => {
                tracing::error!("could not create the overlay: {e}");
                return;
            }
        }
        if self.overlay.panel != Some(kind) {
            // Hide the previous panel until the new one reports its size.
            self.views.hide_overlay();
        }
        self.overlay.panel = Some(kind);
        self.overlay.anchor = Some(anchor);
        // The page lays the panel out at this width before the view is
        // placed, so the height it reports is the final one.
        content["width"] = json!(anchor.width);
        content["appearance"] = json!(self.config.appearance);
        let js = format!("window.ov && window.ov.show({content});");
        if self.overlay.ready {
            self.views.eval_overlay(&js);
        } else {
            self.overlay.pending = Some(js);
        }
    }

    pub(super) fn overlay_ready(&mut self) {
        self.overlay.ready = true;
        if let Some(js) = self.overlay.pending.take() {
            self.views.eval_overlay(&js);
        }
    }

    pub(super) fn overlay_size(&mut self, height: f64) {
        let (Some(kind), Some(anchor)) = (self.overlay.panel, self.overlay.anchor) else { return };
        if !height.is_finite() || height <= 0.0 {
            return;
        }
        self.overlay.last_height = height.min(900.0);
        let rect = LogicalRect { height: self.overlay.last_height, ..anchor };
        // Suggestions keep the keyboard in the address bar.
        let focus = kind != PanelKind::Suggestions;
        let was_visible = self.views.overlay_visible();
        self.views.show_overlay(rect, focus && !was_visible);
    }

    /// Window resized or layout changed: move the find bar, close the rest.
    pub(super) fn reposition_overlay(&mut self) {
        match self.overlay.panel {
            Some(PanelKind::Find) => {
                let anchor = self.find_anchor();
                self.overlay.anchor = Some(anchor);
                if self.views.overlay_visible() {
                    let rect = LogicalRect { height: self.overlay.last_height.max(1.0), ..anchor };
                    self.views.show_overlay(rect, false);
                }
            }
            Some(_) => self.hide_overlay(),
            None => {}
        }
    }

    pub(super) fn hide_overlay(&mut self) {
        let Some(kind) = self.overlay.panel.take() else { return };
        self.overlay.closed = Some((kind, Instant::now()));
        self.overlay.anchor = None;
        self.overlay.pending = None;
        self.views.hide_overlay();
        self.views.eval_overlay("window.ov && window.ov.hide();");
        match kind {
            PanelKind::Find => self.close_find_highlights(),
            PanelKind::Suggestions => {
                self.overlay.suggest_text.clear();
                self.views.eval_chrome("window.mb && window.mb.suggestionsClosed();");
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------
    // Suggestions
    // ------------------------------------------------------------------

    pub(super) fn suggest(&mut self, text: String, x: f64, y: f64, width: f64) {
        if text.trim().is_empty() {
            if self.overlay.panel == Some(PanelKind::Suggestions) {
                self.hide_overlay();
            }
            self.overlay.suggest_text.clear();
            return;
        }
        let (w, h) = self.views.window_size();
        if !(x.is_finite() && y.is_finite() && width.is_finite()) {
            return;
        }
        let x = x.clamp(0.0, w);
        let width = width.clamp(200.0, (w - x).max(200.0));
        self.overlay.anchor_hint = Some(LogicalRect { x, y: (y + 4.0).min(h), width, height: 0.0 });
        self.overlay.suggest_text = text.clone();
        if self.is_private() {
            // Private windows never read persistent history/bookmarks for suggestions.
            self.show_suggestions(&text, Vec::new());
            return;
        }
        self.query(QueryTarget::Suggest, Query::Suggest { text, limit: SUGGESTIONS });
    }

    pub(super) fn show_suggestions(&mut self, text: &str, items: Vec<Suggestion>) {
        if text != self.overlay.suggest_text || text.is_empty() {
            return; // stale answer: the user kept typing
        }
        let Some(anchor) = self.overlay.anchor_hint else { return };
        let search = &self.config.search;
        let mut list = Vec::with_capacity(items.len() + 1);
        if let Some(target) = navigation::resolve_input(text, search.engine, &search.custom_url) {
            let kind = if matches!(target, OmniboxTarget::Search(_)) { "search" } else { "url" };
            let url = target.into_url();
            list.push(json!({ "kind": kind, "title": text.trim(), "url": url, "engine": search.engine }));
        }
        for s in items {
            if list.iter().any(|v| v["url"] == s.url) {
                continue;
            }
            let favicon = s.favicon.as_deref().map(protocol::favicon_url);
            list.push(json!({
                "kind": if s.bookmarked { "bookmark" } else { "history" },
                "title": s.title,
                "url": s.url,
                "favicon": favicon,
            }));
        }
        let items = serde_json::Value::Array(list);
        self.views.eval_chrome(&format!("window.mb && window.mb.setSuggestions({items});"));
        self.show_panel(PanelKind::Suggestions, anchor, json!({ "panel": "suggestions", "items": items }));
    }

    // ------------------------------------------------------------------
    // Popovers
    // ------------------------------------------------------------------

    pub(super) fn open_panel(&mut self, panel: Panel, x: f64, y: f64) {
        if !(x.is_finite() && y.is_finite()) {
            return;
        }
        if panel == Panel::Bookmark && self.is_private() {
            return;
        }
        let kind = match panel {
            Panel::Bookmark => PanelKind::Bookmark,
            Panel::Shield => PanelKind::Shield,
            Panel::Downloads => PanelKind::Downloads,
        };
        // A second click on the same button closes it.
        if self.overlay.panel == Some(kind) && self.views.overlay_visible() {
            self.hide_overlay();
            return;
        }
        if self.overlay.closed.is_some_and(|(k, at)| k == kind && at.elapsed() < REOPEN_GUARD) {
            return;
        }
        let (w, _) = self.views.window_size();
        let width = panel_width(panel).min(w - 2.0 * MARGIN);
        let anchor = LogicalRect {
            x: (x - width).clamp(MARGIN, (w - width - MARGIN).max(MARGIN)),
            y: y + 6.0,
            width,
            height: 0.0,
        };
        let mut is_new = false;
        if kind == PanelKind::Bookmark {
            // The star adds the bookmark right away; the popover edits it.
            let Some((url, title)) =
                self.tabs.active().filter(|t| is_web(&t.url)).map(|t| (t.url.clone(), t.title.clone()))
            else {
                return;
            };
            if !self.bookmark_urls.contains(&url) {
                let title = if title.is_empty() { url.clone() } else { title };
                self.add_bookmark(&url, &title);
                is_new = true;
            }
        }
        if kind == PanelKind::Shield
            && let Some(id) = self.tabs.active_id()
        {
            self.probe_blocked(id); // late-loaded ads; the panel refreshes
        }
        let Some(mut content) = self.panel_content(kind) else { return };
        if kind == PanelKind::Bookmark {
            content["isNew"] = json!(is_new);
        }
        self.show_panel(kind, anchor, content);
    }

    /// Current data for a popover.
    fn panel_content(&self, kind: PanelKind) -> Option<serde_json::Value> {
        let active = self.tabs.active()?;
        Some(match kind {
            PanelKind::Bookmark => {
                let bookmark = self.bookmarks.iter().find(|b| b.url == active.url);
                json!({
                    "panel": "bookmark",
                    "appearance": self.config.appearance,
                    "url": active.url,
                    "title": bookmark.map_or(active.title.as_str(), |b| b.title.as_str()),
                    "bookmarked": bookmark.is_some(),
                })
            }
            PanelKind::Shield => {
                let host = AdBlocker::site_key(&active.url).unwrap_or_default();
                let p = &self.config.privacy;
                let ex = if host.is_empty() {
                    crate::privacy::SiteException::default()
                } else {
                    p.exception_for(&host)
                };
                json!({
                    "panel": "shield",
                    "appearance": self.config.appearance,
                    "host": host,
                    "enabled": p.ad_blocker,
                    "paused": p.paused_sites.contains(&host) || ex.pause_adblock,
                    "blockedPage": active.blocked,
                    "blockedTotal": self.adblock.blocked_count(),
                    "protections": {
                        "resistFingerprinting": p.resist_fingerprinting,
                        "blockWebgl": p.block_webgl,
                        "httpsOnly": p.https_only,
                        "webrtcIpProtection": p.webrtc_ip_protection,
                        "stripTrackingParams": p.strip_tracking_params,
                    },
                    "exceptions": {
                        "pauseAdblock": ex.pause_adblock || p.paused_sites.contains(&host),
                        "allowFingerprinting": ex.allow_fingerprinting,
                        "allowWebgl": ex.allow_webgl,
                        "allowHttp": ex.allow_http,
                    },
                })
            }
            PanelKind::Downloads => {
                let items: Vec<serde_json::Value> =
                    self.downloads.borrow().items().iter().take(6).map(super::pages::download_json).collect();
                json!({ "panel": "downloads", "appearance": self.config.appearance, "items": items })
            }
            PanelKind::Suggestions | PanelKind::Find => return None,
        })
    }

    /// Re-render an open popover whose data changed (downloads progress,
    /// blocked counter). Called from `flush`.
    pub(super) fn refresh_panel(&mut self) {
        self.overlay.refresh_pending = false;
        let Some(kind) = self.overlay.panel else { return };
        if !self.overlay.ready {
            return;
        }
        if let Some(content) = self.panel_content(kind) {
            self.views.eval_overlay(&format!("window.ov && window.ov.update({content});"));
        }
    }

    // ------------------------------------------------------------------
    // Bookmarks (star)
    // ------------------------------------------------------------------

    fn add_bookmark(&mut self, url: &str, title: &str) {
        if self.is_private() {
            return;
        }
        self.storage.send(Job::AddBookmark { url: url.to_string(), title: title.to_string() });
        if self.bookmark_urls.insert(url.to_string()) {
            let favicon = crate::favicons::origin_of(url).and_then(|o| self.favicon_keys.get(&o).cloned());
            self.bookmarks
                .insert(0, Bookmark { url: url.to_string(), title: title.to_string(), added_at: unix_now(), favicon });
        }
        self.chrome_dirty = true;
    }

    pub(super) fn save_bookmark(&mut self, title: &str) {
        if self.is_private() {
            return;
        }
        let Some(url) = self.tabs.active().filter(|t| is_web(&t.url)).map(|t| t.url.clone()) else { return };
        let title = title.trim();
        if self.bookmark_urls.contains(&url) {
            self.rename_bookmark(&url, title);
        } else {
            self.add_bookmark(&url, if title.is_empty() { &url } else { title });
        }
    }

    pub(super) fn rename_bookmark(&mut self, url: &str, title: &str) {
        if self.is_private() {
            return;
        }
        let title = title.trim();
        if title.is_empty() {
            return;
        }
        self.storage.send(Job::RenameBookmark { url: url.to_string(), title: title.to_string() });
        if let Some(b) = self.bookmarks.iter_mut().find(|b| b.url == url) {
            b.title = title.to_string();
        }
        self.chrome_dirty = true;
    }

    pub(super) fn remove_bookmark(&mut self, url: &str) {
        if self.is_private() {
            return;
        }
        self.storage.send(Job::RemoveBookmark { url: url.to_string() });
        self.bookmark_urls.remove(url);
        self.bookmarks.retain(|b| b.url != url);
        self.chrome_dirty = true;
    }

    // ------------------------------------------------------------------
    // Blocker shield & per-site privacy exceptions
    // ------------------------------------------------------------------

    pub(super) fn set_site_paused(&mut self, paused: bool) {
        let Some(id) = self.tabs.active_id() else { return };
        let Some(host) = self.tabs.get(id).and_then(|t| AdBlocker::site_key(&t.url)) else { return };
        let mut next = self.config.clone();
        let mut ex = next.privacy.exception_for(&host);
        ex.pause_adblock = paused;
        next.privacy.set_site_exception(&host, ex);
        next.privacy.paused_sites.retain(|h| *h != host);
        if paused {
            next.privacy.paused_sites.push(host);
        }
        next.privacy.paused_sites = sanitize_hosts(next.privacy.paused_sites);
        self.apply_config(next);
        // Reload so the page loads with (or without) its blocked content.
        self.reload();
        self.overlay.refresh_pending = true;
    }

    pub(super) fn set_site_exception(
        &mut self,
        pause_adblock: Option<bool>,
        allow_fingerprinting: Option<bool>,
        allow_webgl: Option<bool>,
        allow_http: Option<bool>,
    ) {
        let Some(id) = self.tabs.active_id() else { return };
        let Some((url, host)) = self.tabs.get(id).and_then(|t| AdBlocker::site_key(&t.url).map(|h| (t.url.clone(), h)))
        else {
            return;
        };
        let mut next = self.config.clone();
        let mut ex = next.privacy.exception_for(&host);
        let need_recreate = allow_fingerprinting.is_some() || allow_webgl.is_some();
        if let Some(v) = pause_adblock {
            ex.pause_adblock = v;
        }
        if let Some(v) = allow_fingerprinting {
            ex.allow_fingerprinting = v;
        }
        if let Some(v) = allow_webgl {
            ex.allow_webgl = v;
        }
        if let Some(v) = allow_http {
            ex.allow_http = v;
        }
        next.privacy.set_site_exception(&host, ex);
        self.apply_config(next);
        if need_recreate {
            // Recreate the tab view so initialization scripts & WebGL settings reflect the new exception.
            self.views.destroy_tab_view(id);
            self.create_view(id, &url, true);
        } else {
            self.reload();
        }
        self.overlay.refresh_pending = true;
    }

    // ------------------------------------------------------------------
    // Find in page
    // ------------------------------------------------------------------

    fn find_anchor(&self) -> LogicalRect {
        let (w, _) = self.views.window_size();
        let width = FIND_WIDTH.min(w - 2.0 * MARGIN);
        let top = f64::from(self.layout().content_top());
        LogicalRect { x: (w - width - MARGIN - 8.0).max(MARGIN), y: top + MARGIN, width, height: 0.0 }
    }

    pub(super) fn open_find(&mut self) {
        let Some(id) = self.tabs.active_id() else { return };
        let searchable = self.tabs.get(id).is_some_and(|t| !is_new_tab(&t.url)) && self.views.has_view(id);
        if !searchable {
            return;
        }
        if self.find.tab != Some(id) {
            self.close_find_highlights();
            self.find = FindState { tab: Some(id), ..FindState::default() };
        }
        let anchor = self.find_anchor();
        let content = json!({
            "panel": "find",
            "text": self.find.text,
            "total": self.find.total,
            "current": self.find.current,
        });
        self.show_panel(PanelKind::Find, anchor, content);
        if self.views.overlay_visible() {
            self.views.focus_overlay(); // already on screen: just take the keyboard
        }
    }

    pub(super) fn find_text(&mut self, text: String, forward: bool) {
        let Some(id) = self.find.tab.filter(|&t| Some(t) == self.tabs.active_id()) else { return };
        if text.is_empty() {
            self.find.text.clear();
            self.find.total = 0;
            self.find.current = 0;
            self.views.eval_tab(id, page_scripts::FIND_CLEAR);
            self.views.eval_overlay("window.ov && window.ov.findResult({\"total\":0,\"current\":0});");
            return;
        }
        let step = if text == self.find.text { if forward { 1 } else { -1 } } else { 0 };
        self.find.text = text;
        // Internal pages are searched the same way as websites.
        let js = page_scripts::find(&self.find.text, step);
        self.views.eval_tab_with_result(id, &js, super::ScriptKind::Find);
    }

    pub(super) fn on_find_result(&mut self, tab: TabId, result: &str) {
        if self.find.tab != Some(tab) {
            return;
        }
        let Some(r) = page_scripts::parse_find(result) else { return };
        self.find.total = r.total;
        self.find.current = r.current;
        self.views.eval_overlay(&format!(
            "window.ov && window.ov.findResult({});",
            json!({ "total": r.total, "current": r.current })
        ));
    }

    fn close_find_highlights(&mut self) {
        if let Some(id) = self.find.tab.take() {
            self.views.eval_tab(id, page_scripts::FIND_CLEAR);
        }
        self.find = FindState::default();
    }

    pub(super) fn close_find(&mut self) {
        if self.overlay.panel == Some(PanelKind::Find) {
            self.hide_overlay();
        } else {
            self.close_find_highlights();
        }
    }
}
