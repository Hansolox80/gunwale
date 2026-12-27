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
use crate::ipc::{Capability, Panel};
use crate::navigation::{self, OmniboxTarget};
use crate::page_scripts;
use crate::platform;
use crate::protocol::{self, InternalPage};
use crate::storage::{Bookmark, InlineSuggestion, Job, Query, Suggestion, unix_now};
use crate::tabs::TabId;
use crate::webview::LogicalRect;

/// Suggestions from history and bookmarks (plus the typed text itself).
const SUGGESTIONS: usize = 6;
/// Longer texts (bytes) are never searched in history: a paste, not something being typed.
const SUGGEST_LIMIT: usize = 4 * 1024;
/// Without an overlay, the list waits for a break this long in the typing. See
/// [`platform::NEW_VIEW_MIXES_KEYS`].
const TYPING_BREAK: Duration = Duration::from_millis(60);
const FIND_WIDTH: f64 = 380.0;
const TAB_SEARCH_WIDTH: f64 = 380.0;
const HOVER_CARD_WIDTH: f64 = 280.0;
const CONTEXT_MENU_WIDTH: f64 = 280.0;
const PASSWORD_POPUP_WIDTH: f64 = 330.0;
const MARGIN: f64 = 8.0;
/// A popover closed this recently by losing focus counts as "toggled off".
const REOPEN_GUARD: Duration = Duration::from_millis(300);
/// Ignore unsolicited blur closes right after a popover opens (WebView2 focus handoff race).
const OPEN_GRACE: Duration = Duration::from_millis(320);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PanelKind {
    Suggestions,
    Find,
    Bookmark,
    Shield,
    Downloads,
    TabSearch,
    HoverCard,
    ContextMenu,
    PasswordPrompt,
    PasswordAutofill,
}

/// Normalize a bookmark URL entered by the user; rejects empty or non-web addresses.
fn normalize_bookmark_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        return matches!(parsed.scheme(), "http" | "https").then(|| parsed.to_string());
    }
    let with_scheme = format!("https://{trimmed}");
    url::Url::parse(&with_scheme)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some_and(|h| h.contains('.')))
        .map(|u| u.to_string())
}

#[derive(Debug, Default)]
pub(super) struct OverlayState {
    /// The overlay page has loaded.
    pub ready: bool,
    pub panel: Option<PanelKind>,
    /// Where the panel goes (height comes from the page).
    anchor: Option<LogicalRect>,
    /// Horizontal offset (px from right edge) of the caret pointer for anchored popovers.
    caret_right: f64,
    last_height: f64,
    /// Script to run once the page is ready.
    pending: Option<String>,
    /// Latest text typed in the address bar (older answers are dropped).
    suggest_text: String,
    /// When that text was typed.
    typed_at: Option<Instant>,
    /// The list that waits for a break in the typing.
    first_list: Option<(LogicalRect, serde_json::Value)>,
    /// Latest query typed inside Tab Search.
    tab_search_query: String,
    /// Where the suggestion list goes (under the address bar).
    anchor_hint: Option<LogicalRect>,
    /// The panel's data changed while it was open (re-render on flush).
    pub refresh_pending: bool,
    /// The top bar shows no tooltips for now.
    tooltips_quiet: bool,
    /// Which popover closed last, and when: a click on its button that
    /// blurred (and so closed) the popover must not open it again.
    closed: Option<(PanelKind, Instant)>,
    /// When the current overlay panel was opened or first became visible.
    opened_at: Option<Instant>,
}

impl OverlayState {
    /// Whether to re-render now. While the overlay page loads the request waits: what the panel
    /// shows first was collected before the data that changed.
    fn take_refresh(&mut self) -> bool {
        self.ready && std::mem::take(&mut self.refresh_pending)
    }

    /// What the `kind` panel shows is out of date.
    pub fn data_changed(&mut self, kind: PanelKind) {
        self.refresh_pending |= self.panel == Some(kind);
    }

    /// Until when the first list waits: a break counts from the last letter, not from the answer.
    fn first_list_at(&self) -> Option<Instant> {
        self.first_list.as_ref()?;
        Some(self.typed_at? + TYPING_BREAK)
    }

    fn should_ignore_close(&self, focus: bool, now: Instant) -> bool {
        !focus && self.opened_at.is_some_and(|t| now.saturating_duration_since(t) < OPEN_GRACE)
    }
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
        Panel::Downloads => 368.0,
        Panel::TabSearch => TAB_SEARCH_WIDTH,
        Panel::HoverCard => HOVER_CARD_WIDTH,
        Panel::PasswordAutofill => PASSWORD_POPUP_WIDTH,
    }
}

fn suggestion_row(page: &Suggestion) -> serde_json::Value {
    json!({
        "kind": if page.bookmarked { "bookmark" } else { "history" },
        "title": page.title,
        "url": page.url,
        "favicon": page.favicon.as_deref().map(protocol::favicon_url),
    })
}

impl Browser {
    /// Create the overlay before it is asked for, so the panel shows with the click. One that
    /// nobody opens is dropped again a few seconds later.
    pub(super) fn prepare_overlay(&mut self) {
        if self.overlay.panel.is_some() {
            return;
        }
        match self.views.ensure_overlay(false) {
            Ok(true) => self.overlay.ready = false,
            Ok(false) => {}
            Err(e) => tracing::debug!("could not prepare the overlay: {e}"),
        }
    }

    fn show_panel(&mut self, kind: PanelKind, anchor: LogicalRect, mut content: serde_json::Value) {
        match self.views.ensure_overlay(true) {
            Ok(true) => self.overlay.ready = false,
            Ok(false) => {}
            Err(e) => {
                tracing::error!("could not create the overlay: {e}");
                return;
            }
        }
        let prev_kind = self.overlay.panel;
        if prev_kind != Some(kind) {
            // Hide the previous panel until the new one reports its size.
            self.views.hide_overlay();
            if prev_kind == Some(PanelKind::ContextMenu) {
                platform::close_page_menu();
            }
        }
        self.overlay.first_list = None;
        self.overlay.panel = Some(kind);
        self.overlay.anchor = Some(anchor);
        self.overlay.opened_at = Some(Instant::now());
        // The find bar stays for as long as the person reads: the top bar keeps its tooltips.
        self.quiet_tooltips(kind != PanelKind::Find);
        if matches!(
            prev_kind,
            Some(
                PanelKind::Downloads
                    | PanelKind::Shield
                    | PanelKind::TabSearch
                    | PanelKind::Bookmark
                    | PanelKind::ContextMenu
            )
        ) || matches!(
            kind,
            PanelKind::Downloads
                | PanelKind::Shield
                | PanelKind::TabSearch
                | PanelKind::Bookmark
                | PanelKind::ContextMenu
        ) {
            self.chrome_dirty = true;
        }
        // The page lays the panel out at this width before the view is
        // placed, so the height it reports is the final one.
        content["width"] = json!(anchor.width);
        content["appearance"] = self.appearance_payload();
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
        let mut rect = LogicalRect { height: self.overlay.last_height, ..anchor };
        if kind == PanelKind::ContextMenu {
            let (w, h) = self.views.window_size();
            let max_h = (h - 2.0 * MARGIN).max(40.0);
            rect.height = rect.height.min(max_h);
            if rect.x + rect.width > w - MARGIN {
                rect.x = (w - rect.width - MARGIN).max(MARGIN);
            }
            if rect.y + rect.height > h - MARGIN {
                if anchor.y - rect.height >= MARGIN {
                    rect.y = anchor.y - rect.height;
                } else {
                    rect.y = (h - rect.height - MARGIN).max(MARGIN);
                }
            }
        }
        // Suggestions and hover cards never steal keyboard focus.
        let focus = !matches!(kind, PanelKind::Suggestions | PanelKind::HoverCard);
        let was_visible = self.views.overlay_visible();
        if !was_visible {
            self.overlay.opened_at = Some(Instant::now());
        }
        self.views.show_overlay(rect, focus && !was_visible);
    }

    pub(super) fn show_context_menu(&mut self, x: f64, y: f64, items: serde_json::Value) {
        if !(x.is_finite() && y.is_finite()) {
            return;
        }
        let (w, h) = self.views.window_size();
        let width = CONTEXT_MENU_WIDTH.min((w - 2.0 * MARGIN).max(160.0));
        let anchor = LogicalRect {
            x: x.clamp(MARGIN, (w - width - MARGIN).max(MARGIN)),
            y: y.clamp(MARGIN, (h - MARGIN).max(MARGIN)),
            width,
            height: 0.0,
        };
        self.show_panel(
            PanelKind::ContextMenu,
            anchor,
            json!({
                "panel": "contextMenu",
                "items": items,
            }),
        );
    }

    fn top_right_anchor(&self, target_width: f64) -> LogicalRect {
        let (w, _) = self.views.window_size();
        let width = target_width.min((w - 2.0 * MARGIN).max(220.0));
        let layout = self.layout();
        let top = f64::from(layout.content_top());
        let right_side = if layout.sidebar_side == crate::webview::SidebarSide::Right {
            f64::from(layout.sidebar_px())
        } else {
            0.0
        };
        LogicalRect { x: (w - right_side - width - MARGIN - 8.0).max(MARGIN), y: top + MARGIN, width, height: 0.0 }
    }

    pub(super) fn show_password_prompt(
        &mut self,
        is_update: bool,
        host: &str,
        origin: &str,
        username: &str,
        password: &str,
    ) {
        let anchor = self.top_right_anchor(PASSWORD_POPUP_WIDTH);
        self.show_panel(
            PanelKind::PasswordPrompt,
            anchor,
            json!({
                "panel": "passwordPrompt",
                "isUpdate": is_update,
                "host": host,
                "origin": origin,
                "username": username,
                "password": password,
            }),
        );
    }

    pub(super) fn show_password_autofill(
        &mut self,
        anchor: Option<(f64, f64)>,
        host: &str,
        origin: &str,
        entries: Vec<serde_json::Value>,
    ) {
        let rect = if let Some((x, y)) = anchor.filter(|(x, y)| x.is_finite() && y.is_finite()) {
            let (w, _) = self.views.window_size();
            let width = PASSWORD_POPUP_WIDTH.min((w - 2.0 * MARGIN).max(220.0));
            LogicalRect {
                x: (x - width).clamp(MARGIN, (w - width - MARGIN).max(MARGIN)),
                y: y + 6.0,
                width,
                height: 0.0,
            }
        } else {
            self.top_right_anchor(PASSWORD_POPUP_WIDTH)
        };
        self.show_panel(
            PanelKind::PasswordAutofill,
            rect,
            json!({
                "panel": "passwordAutofill",
                "host": host,
                "origin": origin,
                "entries": entries,
            }),
        );
    }

    pub(super) fn close_overlay_from_ipc(&mut self, focus: bool) {
        if self.overlay.should_ignore_close(focus, Instant::now()) {
            return;
        }
        self.hide_overlay();
        if focus {
            self.focus_active();
        }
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

    /// A tooltip is drawn above every view, so none may show over an open panel.
    fn quiet_tooltips(&mut self, quiet: bool) {
        if self.overlay.tooltips_quiet != quiet {
            self.overlay.tooltips_quiet = quiet;
            self.views.eval_chrome(&format!("window.mb && window.mb.quietTips({quiet});"));
            self.views.allow_tooltips(self.tabs.active_id(), !quiet);
        }
    }

    pub(super) fn hide_overlay(&mut self) {
        // An answer still on its way must not open the list again, maybe over another tab.
        self.overlay.suggest_text.clear();
        if self.overlay.first_list.take().is_some() {
            self.views.eval_chrome("window.mb && window.mb.suggestionsClosed();");
        }
        let Some(kind) = self.overlay.panel.take() else { return };
        self.overlay.closed = Some((kind, Instant::now()));
        self.overlay.opened_at = None;
        self.overlay.anchor = None;
        self.overlay.pending = None;
        self.views.hide_overlay();
        self.quiet_tooltips(false);
        self.views.eval_overlay("window.ov && window.ov.hide();");
        match kind {
            PanelKind::Find => self.close_find_highlights(),
            PanelKind::Suggestions => {
                self.views.eval_chrome("window.mb && window.mb.suggestionsClosed();");
            }
            PanelKind::TabSearch => {
                self.overlay.tab_search_query.clear();
                self.chrome_dirty = true;
            }
            PanelKind::Downloads | PanelKind::Shield | PanelKind::Bookmark => {
                self.chrome_dirty = true;
            }
            PanelKind::ContextMenu => {
                platform::close_page_menu();
                self.chrome_dirty = true;
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------
    // Suggestions
    // ------------------------------------------------------------------

    pub(super) fn suggest(&mut self, text: String, x: f64, y: f64, width: f64, inline: bool) {
        if text.trim().is_empty() || text.len() > SUGGEST_LIMIT {
            self.overlay.suggest_text.clear();
            self.overlay.first_list = None;
            if self.overlay.panel == Some(PanelKind::Suggestions) {
                self.hide_overlay();
            }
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
        self.overlay.typed_at = Some(Instant::now());
        if self.is_private() {
            // Private windows never read persistent history/bookmarks for suggestions.
            self.show_suggestions(&text, Vec::new(), None);
            return;
        }
        self.query(QueryTarget::Suggest, Query::Suggest { text, limit: SUGGESTIONS, inline });
    }

    pub(super) fn show_suggestions(&mut self, text: &str, items: Vec<Suggestion>, inline: Option<InlineSuggestion>) {
        if text != self.overlay.suggest_text || text.is_empty() {
            return; // stale answer: the user kept typing
        }
        let Some(anchor) = self.overlay.anchor_hint else { return };
        let search = &self.config.search;
        let mut list = Vec::with_capacity(items.len() + 2);
        // The first row is what Enter opens: the address completed in the bar, when there is one.
        let completed = inline.as_ref().map(|i| json!({ "text": i.text, "url": i.page.url }));
        if let Some(InlineSuggestion { text, page }) = inline {
            list.push(if page.title.is_empty() {
                json!({
                    "kind": "url",
                    "title": text,
                    "url": page.url,
                    "favicon": page.favicon.as_deref().map(protocol::favicon_url),
                })
            } else {
                suggestion_row(&page)
            });
        }
        if let Some(target) = navigation::resolve_input(text, search.engine, &search.custom_url) {
            let kind = if matches!(target, OmniboxTarget::Search(_)) { "search" } else { "url" };
            let url = target.into_url();
            if !list.iter().any(|v| v["url"] == url) {
                list.push(json!({ "kind": kind, "title": text.trim(), "url": url, "engine": search.engine }));
            }
        }
        for s in items {
            if list.iter().any(|v| v["url"] == s.url) {
                continue;
            }
            list.push(suggestion_row(&s));
        }
        let items = serde_json::Value::Array(list);
        let completed = completed.unwrap_or_default();
        let asked = json!(text);
        self.views.eval_chrome(&format!("window.mb && window.mb.setSuggestions({items}, {completed}, {asked});"));
        let content = json!({ "panel": "suggestions", "items": items });
        if platform::NEW_VIEW_MIXES_KEYS && !self.views.overlay_exists() {
            self.overlay.first_list = Some((anchor, content));
        } else {
            self.show_panel(PanelKind::Suggestions, anchor, content);
        }
    }

    /// Show the list that waited for a break in the typing. Returns when to look again.
    pub(super) fn show_first_list(&mut self, now: Instant) -> Option<Instant> {
        let at = self.overlay.first_list_at()?;
        if now < at {
            return Some(at);
        }
        let (anchor, content) = self.overlay.first_list.take()?;
        self.show_panel(PanelKind::Suggestions, anchor, content);
        None
    }

    // ------------------------------------------------------------------
    // Popovers
    // ------------------------------------------------------------------

    pub(super) fn open_panel(&mut self, panel: Panel, x: f64, y: f64) {
        if !(x.is_finite() && y.is_finite()) {
            return;
        }
        if (panel == Panel::Bookmark || panel == Panel::PasswordAutofill) && self.is_private() {
            return;
        }
        let kind = match panel {
            Panel::Bookmark => PanelKind::Bookmark,
            Panel::Shield => PanelKind::Shield,
            Panel::Downloads => PanelKind::Downloads,
            Panel::TabSearch => PanelKind::TabSearch,
            Panel::HoverCard => PanelKind::HoverCard,
            Panel::PasswordAutofill => PanelKind::PasswordAutofill,
        };
        // A second click on the same button closes it.
        if self.overlay.panel == Some(kind) && self.views.overlay_visible() {
            self.hide_overlay();
            return;
        }
        if self.overlay.closed.is_some_and(|(k, at)| k == kind && at.elapsed() < REOPEN_GUARD) {
            return;
        }
        if kind == PanelKind::PasswordAutofill {
            self.open_password_autofill_panel(Some((x, y)));
            return;
        }
        if kind == PanelKind::TabSearch {
            self.overlay.tab_search_query.clear();
        }
        let (w, _) = self.views.window_size();
        let width = panel_width(panel).min(w - 2.0 * MARGIN);
        let anchor = LogicalRect {
            x: (x - width).clamp(MARGIN, (w - width - MARGIN).max(MARGIN)),
            y: y + 6.0,
            width,
            height: 0.0,
        };
        if kind == PanelKind::Downloads {
            let max_caret = (anchor.width - 14.0).max(14.0);
            self.overlay.caret_right = (anchor.x + anchor.width - (x - 15.0)).clamp(14.0, max_caret);
            if !self.is_private() && self.downloads.borrow().items().len() < 6 && self.stored_downloads.is_empty() {
                self.query(QueryTarget::DownloadsPopover, Query::Downloads { limit: super::pages::DOWNLOADS_PAGE });
            }
        }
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
        if kind == PanelKind::TabSearch {
            return Some(self.tab_search_content(&self.overlay.tab_search_query));
        }
        let appearance = self.appearance_payload();
        if kind == PanelKind::Downloads {
            let model = self.downloads.borrow();
            let mut items: Vec<serde_json::Value> =
                model.items().iter().take(12).map(super::pages::download_json).collect();
            if items.len() < 6 && !self.is_private() {
                let in_session: Vec<i64> = model.items().iter().filter_map(|d| d.db_id).collect();
                let remaining = 12usize.saturating_sub(items.len());
                let stored = self
                    .stored_downloads
                    .iter()
                    .filter(|r| !in_session.contains(&r.id))
                    .take(remaining)
                    .map(super::pages::record_json);
                items.extend(stored);
            }
            return Some(json!({
                "panel": "downloads",
                "appearance": appearance,
                "caretRight": self.overlay.caret_right,
                "items": items,
            }));
        }
        let active = self.tabs.active()?;
        Some(match kind {
            PanelKind::Bookmark => {
                let bookmark = self.bookmarks.iter().find(|b| b.url == active.url);
                json!({
                    "panel": "bookmark",
                    "appearance": appearance,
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
                    "appearance": appearance,
                    "host": host,
                    "enabled": self.config.adblock.enabled,
                    "paused": p.paused_sites.contains(&host) || ex.pause_adblock,
                    "blockedPage": active.blocked,
                    "blockedNetwork": self.blocked_network_by_tab.get(&active.id).copied().unwrap_or(0),
                    "blockedCosmetic": self.blocked_cosmetic_by_tab.get(&active.id).copied().unwrap_or(0),
                    "blockedTotal": self.adblock.blocked_count(),
                    "protections": {
                        "resistFingerprinting": p.resist_fingerprinting,
                        "blockWebgl": p.block_webgl,
                        "httpsOnly": p.https_only,
                        "webrtcIpProtection": p.webrtc_ip_protection,
                        "stripTrackingParams": p.strip_tracking_params,
                        "cosmeticHiding": self.config.adblock.cosmetic_hiding,
                    },
                    "exceptions": {
                        "pauseAdblock": ex.pause_adblock || p.paused_sites.contains(&host),
                        "allowFingerprinting": ex.allow_fingerprinting,
                        "allowWebgl": ex.allow_webgl,
                        "allowHttp": ex.allow_http,
                    },
                })
            }
            PanelKind::Downloads
            | PanelKind::TabSearch
            | PanelKind::Suggestions
            | PanelKind::Find
            | PanelKind::HoverCard
            | PanelKind::ContextMenu
            | PanelKind::PasswordPrompt
            | PanelKind::PasswordAutofill => return None,
        })
    }

    // ------------------------------------------------------------------
    // Tab Search & Tab Hover Card
    // ------------------------------------------------------------------

    fn tab_search_content(&self, query: &str) -> serde_json::Value {
        let mut res = self.tabs.search(query);
        for item in &mut res.open {
            item.favicon = item.favicon.take().map(|k| protocol::favicon_url(&k));
        }
        json!({
            "panel": "tabSearch",
            "appearance": self.appearance_payload(),
            "query": query,
            "open": res.open,
            "closed": res.closed,
        })
    }

    fn tab_search_anchor(&self) -> LogicalRect {
        let (w, _) = self.views.window_size();
        let width = TAB_SEARCH_WIDTH.min(w - 2.0 * MARGIN);
        let layout = self.layout();
        let top = f64::from(layout.content_top());
        let right_side = if layout.sidebar_side == crate::webview::SidebarSide::Right {
            f64::from(layout.sidebar_px())
        } else {
            0.0
        };
        LogicalRect { x: (w - right_side - width - MARGIN - 8.0).max(MARGIN), y: top + MARGIN, width, height: 0.0 }
    }

    pub(super) fn open_tab_search(&mut self) {
        if self.overlay.panel == Some(PanelKind::TabSearch) && self.views.overlay_visible() {
            self.hide_overlay();
            return;
        }
        self.overlay.tab_search_query.clear();
        let anchor = self.tab_search_anchor();
        let content = self.tab_search_content("");
        self.show_panel(PanelKind::TabSearch, anchor, content);
        if self.views.overlay_visible() {
            self.views.focus_overlay();
        }
    }

    pub(super) fn search_tabs(&mut self, query: String) {
        self.overlay.tab_search_query = query;
        let content = self.tab_search_content(&self.overlay.tab_search_query);
        if self.overlay.panel == Some(PanelKind::TabSearch) && self.overlay.ready {
            self.views.eval_overlay(&format!("window.ov && window.ov.update({content});"));
        } else {
            let anchor = self.tab_search_anchor();
            self.show_panel(PanelKind::TabSearch, anchor, content);
        }
    }

    pub(super) fn show_tab_hover(&mut self, id: TabId, x: f64, y: f64) {
        if !self.config.appearance.hover_card.enabled || !(x.is_finite() && y.is_finite()) {
            return;
        }
        // Never interrupt another active popover or find bar.
        if self.overlay.panel.is_some_and(|p| p != PanelKind::HoverCard) {
            return;
        }
        let Some(tab) = self.tabs.get(id) else { return };
        let memory_mb = if self.config.appearance.hover_card.show_memory && self.views.has_view(id) {
            self.views.tab_memory_mb(id)
        } else {
            None
        };
        let group = tab.group_id.and_then(|gid| self.tabs.group(gid));
        let (w, h) = self.views.window_size();
        let width = HOVER_CARD_WIDTH.min((w - 2.0 * MARGIN).max(120.0));
        let anchor = LogicalRect {
            x: x.clamp(MARGIN, (w - width - MARGIN).max(MARGIN)),
            y: (y + 6.0).clamp(MARGIN, (h - 48.0).max(MARGIN)),
            width,
            height: 0.0,
        };
        let content = json!({
            "panel": "hoverCard",
            "id": tab.id,
            "title": tab.title,
            "url": tab.url,
            "state": tab.state,
            "memoryMb": memory_mb,
            "audio": tab.playing_audio,
            "muted": tab.muted,
            "pinned": tab.pinned,
            "favicon": tab.favicon.as_deref().map(protocol::favicon_url),
            "groupName": group.map(|g| g.name.as_str()),
            "groupColor": group.map(|g| g.color),
        });
        self.show_panel(PanelKind::HoverCard, anchor, content);
    }

    pub(super) fn hide_tab_hover(&mut self) {
        if self.overlay.panel == Some(PanelKind::HoverCard) {
            // The pointer leaves a tab while an address is typed: its suggestions still come.
            let typing = std::mem::take(&mut self.overlay.suggest_text);
            self.hide_overlay();
            self.overlay.suggest_text = typing;
        }
    }

    /// Re-render an open popover whose data changed (downloads progress,
    /// blocked counter). Called from `flush`.
    pub(super) fn refresh_panel(&mut self) {
        if !self.overlay.take_refresh() {
            return;
        }
        let Some(kind) = self.overlay.panel else { return };
        if let Some(content) = self.panel_content(kind) {
            self.views.eval_overlay(&format!("window.ov && window.ov.update({content});"));
        }
    }

    // ------------------------------------------------------------------
    // Bookmarks (star)
    // ------------------------------------------------------------------

    pub(super) fn bookmark_anchor(&self) -> Option<(f64, f64)> {
        self.overlay.anchor.map(|a| (a.x, a.y))
    }

    pub(super) fn open_bookmark_editor(
        &mut self,
        mode: &str,
        url: &str,
        title: &str,
        x: f64,
        y: f64,
    ) {
        if self.is_private() {
            return;
        }
        let (w, h) = self.views.window_size();
        let width = panel_width(Panel::Bookmark).min((w - 2.0 * MARGIN).max(200.0));
        let anchor = LogicalRect {
            x: x.clamp(MARGIN, (w - width - MARGIN).max(MARGIN)),
            y: y.clamp(MARGIN, (h - 48.0).max(MARGIN)),
            width,
            height: 0.0,
        };
        let content = json!({
            "panel": "bookmark",
            "mode": mode,
            "url": url,
            "title": title,
            "bookmarked": mode == "edit",
            "isNew": false,
        });
        self.show_panel(PanelKind::Bookmark, anchor, content);
    }

    pub(super) fn add_bookmark(&mut self, url: &str, title: &str) {
        if self.is_private() {
            return;
        }
        self.storage.send(Job::AddBookmark { url: url.to_string(), title: title.to_string() });
        if self.bookmark_urls.insert(url.to_string()) {
            let favicon = crate::favicons::origin_of(url).and_then(|o| self.favicon_keys.get(&o).cloned());
            self.bookmarks.insert(
                0,
                Bookmark { url: url.to_string(), title: title.to_string(), added_at: unix_now(), favicon, folder_id: None },
            );
        }
        self.chrome_dirty = true;
    }

    pub(super) fn save_bookmark(
        &mut self,
        title: &str,
        original_url: Option<&str>,
        new_url: Option<&str>,
    ) {
        if self.is_private() {
            return;
        }
        let title = title.trim();
        let fallback_url = original_url
            .filter(|u| !u.is_empty())
            .map(str::to_string)
            .or_else(|| self.tabs.active().filter(|t| is_web(&t.url)).map(|t| t.url.clone()));
        let Some(orig) = fallback_url else {
            if let Some(target) = new_url.and_then(normalize_bookmark_url) {
                self.add_bookmark(&target, if title.is_empty() { &target } else { title });
            }
            return;
        };
        let target_url = match new_url {
            Some(raw) if !raw.trim().is_empty() => match normalize_bookmark_url(raw) {
                Some(norm) => norm,
                None => return,
            },
            _ => orig.clone(),
        };
        let final_title = if title.is_empty() { target_url.as_str() } else { title };
        if self.bookmark_urls.contains(&orig) {
            self.update_bookmark(&orig, &target_url, final_title);
        } else {
            self.add_bookmark(&target_url, final_title);
        }
    }

    pub(super) fn rename_bookmark(&mut self, url: &str, title: &str) {
        self.update_bookmark(url, url, title);
    }

    pub(super) fn update_bookmark(&mut self, old_url: &str, new_url: &str, title: &str) {
        if self.is_private() {
            return;
        }
        let Some(new_url) = normalize_bookmark_url(new_url) else {
            return;
        };
        let title = title.trim();
        if title.is_empty() {
            return;
        }
        if old_url == new_url {
            self.storage.send(Job::RenameBookmark { url: old_url.to_string(), title: title.to_string() });
            if let Some(b) = self.bookmarks.iter_mut().find(|b| b.url == old_url) {
                b.title = title.to_string();
            }
        } else {
            self.storage.send(Job::UpdateBookmark {
                old_url: old_url.to_string(),
                new_url: new_url.clone(),
                title: title.to_string(),
            });
            self.bookmark_urls.remove(old_url);
            self.bookmark_urls.insert(new_url.clone());
            // Keep one entry for the destination URL.
            self.bookmarks.retain(|b| b.url != new_url);
            if let Some(b) = self.bookmarks.iter_mut().find(|b| b.url == old_url) {
                b.url = new_url.clone();
                b.title = title.to_string();
                b.favicon = crate::favicons::origin_of(&new_url).and_then(|o| self.favicon_keys.get(&o).cloned());
            } else {
                let favicon = crate::favicons::origin_of(&new_url).and_then(|o| self.favicon_keys.get(&o).cloned());
                self.bookmarks.insert(
                    0,
                    Bookmark {
                        url: new_url,
                        title: title.to_string(),
                        added_at: unix_now(),
                        favicon,
                        folder_id: None,
                    },
                );
            }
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
        let Some((url, host)) = self.tabs.get(id).and_then(|t| AdBlocker::site_key(&t.url).map(|h| (t.url.clone(), h)))
        else {
            return;
        };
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
        // Recreate the tab view so both native filters and JS blockers (e.g. beacon guard) update immediately.
        self.views.destroy_tab_view(id);
        self.create_view(id, &url, true);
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
        let need_recreate = pause_adblock.is_some() || allow_fingerprinting.is_some() || allow_webgl.is_some();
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

    pub(super) fn reload_without_protections(&mut self) {
        self.set_site_exception(Some(true), Some(true), Some(true), Some(true));
        self.hide_overlay();
    }

    // ------------------------------------------------------------------
    // Find in page
    // ------------------------------------------------------------------

    fn find_anchor(&self) -> LogicalRect {
        let (w, _) = self.views.window_size();
        let width = FIND_WIDTH.min(w - 2.0 * MARGIN);
        let layout = self.layout();
        let top = f64::from(layout.content_top());
        let right_side = if layout.sidebar_side == crate::webview::SidebarSide::Right {
            f64::from(layout.sidebar_px())
        } else {
            0.0
        };
        LogicalRect { x: (w - right_side - width - MARGIN - 8.0).max(MARGIN), y: top + MARGIN, width, height: 0.0 }
    }

    pub(super) fn open_find(&mut self) {
        let Some(id) = self.tabs.active_id() else { return };
        let searchable = self.tabs.get(id).is_some_and(|t| !is_new_tab(&t.url)) && self.views.has_view(id);
        if !searchable {
            return;
        }
        // Settings has a search of its own, which also finds what isn't on screen.
        if self.tabs.get(id).is_some_and(|t| protocol::page_of(&t.url) == Some(InternalPage::Settings)) {
            self.views.focus_tab(id);
            self.send_to_page(id, Capability::Settings, &json!({ "type": "focusSearch" }));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_grace_ignores_immediate_blur_close_but_allows_explicit_close() {
        let t0 = Instant::now();
        let state = OverlayState { opened_at: Some(t0), ..OverlayState::default() };

        // Unsolicited blur within OPEN_GRACE is ignored.
        assert!(state.should_ignore_close(false, t0 + Duration::from_millis(50)));
        assert!(state.should_ignore_close(false, t0 + OPEN_GRACE - Duration::from_millis(1)));

        // Explicit close (Escape / close button) is always honored immediately.
        assert!(!state.should_ignore_close(true, t0 + Duration::from_millis(10)));

        // Blur after OPEN_GRACE closes normally.
        assert!(!state.should_ignore_close(false, t0 + OPEN_GRACE));
        assert!(!state.should_ignore_close(false, t0 + Duration::from_secs(1)));

        // Without an open timestamp, never ignore close.
        let empty = OverlayState::default();
        assert!(!empty.should_ignore_close(false, t0));
    }

    #[test]
    fn the_first_list_waits_for_a_break_in_the_typing() {
        let t0 = Instant::now();
        let mut state = OverlayState { typed_at: Some(t0), ..OverlayState::default() };
        assert!(state.first_list_at().is_none(), "nothing waits");
        state.first_list = Some((LogicalRect { x: 0.0, y: 0.0, width: 200.0, height: 0.0 }, json!("g")));
        assert_eq!(state.first_list_at(), Some(t0 + TYPING_BREAK), "the answer took part of the break");
        let second = t0 + TYPING_BREAK / 2;
        state.typed_at = Some(second);
        assert_eq!(state.first_list_at(), Some(second + TYPING_BREAK), "another letter came");
    }

    #[test]
    fn data_that_arrives_while_the_panel_loads_is_shown_once_it_is_ready() {
        let mut state = OverlayState { refresh_pending: true, ..OverlayState::default() };
        assert!(!state.take_refresh(), "the page can't draw yet");
        assert!(state.refresh_pending, "so the request waits");
        state.ready = true;
        assert!(state.take_refresh());
        assert!(!state.take_refresh(), "once");
    }

    #[test]
    fn a_download_that_changes_or_goes_away_redraws_the_open_downloads_panel() {
        let mut state = OverlayState { ready: true, panel: Some(PanelKind::Downloads), ..OverlayState::default() };
        assert!(!state.take_refresh(), "nothing new");
        state.data_changed(PanelKind::Downloads);
        assert!(state.take_refresh());
        state.panel = Some(PanelKind::Shield);
        state.data_changed(PanelKind::Downloads);
        assert!(!state.take_refresh(), "another panel is open");
    }
}
