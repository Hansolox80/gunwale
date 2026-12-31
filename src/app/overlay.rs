//! The overlay view: address bar suggestions, the find bar and the small
//! popovers (bookmark, blocker shield, downloads).
//!
//! Content is pushed as JSON with `window.ov.show(...)`; the overlay page
//! renders it and reports its height (`overlaySize`), and only then is the
//! view placed and shown, so it never flashes at the wrong size.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::json;

use super::{Browser, QueryTarget, UserEvent, is_new_tab, is_web};
use crate::adblock::AdBlocker;
use crate::config::{StartupBehavior, sanitize_hosts};
use crate::ipc::{Capability, Panel};
use crate::navigation::{self, OmniboxTarget};
use crate::page_scripts;
use crate::platform;
use crate::protocol::{self, InternalPage};
use crate::storage::{Bookmark, InlineSuggestion, Job, Query, Suggestion, unix_now};
use crate::tabs::{TabId, TabState};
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
const TIME_MACHINE_WIDTH: f64 = 320.0;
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
    CloseQuestion,
    TimeMachine,
    Workspaces,
    WebApps,
}

impl PanelKind {
    /// Its button in the top bar shows that it is open.
    fn has_button(self) -> bool {
        matches!(self, Self::Downloads | Self::Shield | Self::TabSearch | Self::Bookmark | Self::TimeMachine)
    }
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
    /// The bookmark of the bar whose menu opened last, and where: its popover opens there too. None
    /// for the star, which is about the page on screen.
    bar_bookmark: Option<(String, f64, f64)>,
    /// Where the suggestion list goes (under the address bar).
    anchor_hint: Option<LogicalRect>,
    /// The tab that the hover card is about.
    hover: Option<TabId>,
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

    /// There is something new for the card of `tab`.
    pub fn card_changed(&mut self, tab: TabId) {
        self.refresh_pending |= self.panel == Some(PanelKind::HoverCard) && self.hover == Some(tab);
    }

    /// Until when the first list waits: a break counts from the last letter, not from the answer.
    fn first_list_at(&self) -> Option<Instant> {
        self.first_list.as_ref()?;
        Some(self.typed_at? + TYPING_BREAK)
    }

    /// How long this panel has been open. None when it isn't.
    pub(super) fn open_for(&self, kind: PanelKind) -> Option<Duration> {
        (self.panel == Some(kind)).then(|| self.opened_at.map_or(Duration::ZERO, |t| t.elapsed()))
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
        Panel::TimeMachine => TIME_MACHINE_WIDTH,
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

    pub(super) fn show_panel(&mut self, kind: PanelKind, anchor: LogicalRect, mut content: serde_json::Value) {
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
        if prev_kind.is_some_and(PanelKind::has_button) || kind.has_button() {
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
        if kind == PanelKind::HoverCard {
            // Next to a tab at the end of a sidebar.
            let bottom = self.views.window_size().1 - MARGIN;
            rect.y = rect.y.min(bottom - rect.height).max(MARGIN);
        }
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
        // Suggestions and hover cards never steal keyboard focus. Nor does the word that a page was saved.
        let only_tells = kind == PanelKind::TimeMachine && self.machine.is_brief();
        let focus = !matches!(kind, PanelKind::Suggestions | PanelKind::HoverCard) && !only_tells;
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

    pub(super) fn top_right_anchor(&self, target_width: f64) -> LogicalRect {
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

    /// Tells whether the page was saved, for the keys and the menu of the page.
    pub(super) fn show_machine_panel(&mut self) {
        let Some(content) = self.panel_state() else { return };
        let anchor = self.top_right_anchor(TIME_MACHINE_WIDTH);
        self.show_panel(PanelKind::TimeMachine, anchor, content);
    }

    /// Asks before a window with several tabs closes.
    pub(super) fn show_close_question(&mut self) {
        let anchor = self.top_right_anchor(PASSWORD_POPUP_WIDTH);
        self.show_panel(
            PanelKind::CloseQuestion,
            anchor,
            json!({
                "panel": "closeQuestion",
                "tabs": self.tabs.len(),
                "comeBack": !self.is_private()
                    && self.is_only_window()
                    && self.config.startup_behavior == StartupBehavior::Restore,
                "canStopAsking": !self.is_private(),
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

    /// Window resized or layout changed: move the find bar and an open question, close the rest.
    pub(super) fn reposition_overlay(&mut self) {
        match self.overlay.panel {
            Some(kind @ (PanelKind::Find | PanelKind::CloseQuestion)) => {
                let anchor = if kind == PanelKind::Find {
                    self.find_anchor()
                } else {
                    self.top_right_anchor(PASSWORD_POPUP_WIDTH)
                };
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
            PanelKind::Downloads | PanelKind::Shield | PanelKind::Bookmark | PanelKind::TimeMachine => {
                self.chrome_dirty = true;
            }
            PanelKind::ContextMenu => platform::close_page_menu(),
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
        if let Some(target) = navigation::resolve_input(text, search) {
            let is_search = matches!(target, OmniboxTarget::Search(_));
            let url = target.into_url();
            if !list.iter().any(|v| v["url"] == url) {
                let (engine, words) = match search.by_keyword(text) {
                    Some((engine, words)) => (engine.name.as_str().into(), words),
                    None => (search.engine_name(), text),
                };
                list.push(if is_search {
                    json!({ "kind": "search", "title": words.trim(), "url": url, "engine": engine })
                } else {
                    json!({ "kind": "url", "title": text.trim(), "url": url })
                });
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
        if matches!(panel, Panel::Bookmark | Panel::PasswordAutofill | Panel::TimeMachine) && self.is_private() {
            return;
        }
        let kind = match panel {
            Panel::Bookmark => PanelKind::Bookmark,
            Panel::Shield => PanelKind::Shield,
            Panel::Downloads => PanelKind::Downloads,
            Panel::TabSearch => PanelKind::TabSearch,
            Panel::HoverCard => PanelKind::HoverCard,
            Panel::PasswordAutofill => PanelKind::PasswordAutofill,
            Panel::TimeMachine => PanelKind::TimeMachine,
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
        if kind == PanelKind::TimeMachine {
            self.fill_panel(false);
        }
        let mut is_new = false;
        if kind == PanelKind::Bookmark {
            self.overlay.bar_bookmark = None;
            // The star and Ctrl+D add the bookmark right away; the popover edits it. On a saved page they
            // never remove it, on purpose (#14): that takes Remove, in the popover or in a menu.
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
        if kind == PanelKind::HoverCard {
            return self.hover_content(self.overlay.hover?);
        }
        if kind == PanelKind::TimeMachine {
            return self.panel_state();
        }
        let appearance = self.appearance_payload();
        if kind == PanelKind::Downloads {
            let model = self.downloads.borrow();
            let mut items: Vec<serde_json::Value> =
                model.items().iter().take(12).map(|d| super::pages::download_json(d, &self.config.language)).collect();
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
                let url = self.overlay.bar_bookmark.as_ref().map_or(&active.url, |(url, ..)| url);
                let bookmark = self.bookmarks.iter().find(|b| b.url == *url);
                json!({
                    "panel": "bookmark",
                    "appearance": appearance,
                    "url": url,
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
                    "listsMissing": self.lists_are_missing(),
                    "refusedWindow": self.refused_windows.get(&active.id).and_then(|url| navigation::host_of(url)),
                    "protections": {
                        "resistFingerprinting": p.resist_fingerprinting && host != crate::privacy::SIGN_IN_OF_GOOGLE,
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
            | PanelKind::PasswordAutofill
            | PanelKind::CloseQuestion
            | PanelKind::TimeMachine
            | PanelKind::Workspaces
            | PanelKind::WebApps => return None,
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
        let on_screen = self.tabs.active_id() == Some(id) || self.tabs.is_in_split(id);
        let awake = tab.state != TabState::Sleeping;
        self.cards.used(id);
        let (w, h) = self.views.window_size();
        let width = HOVER_CARD_WIDTH.min((w - 2.0 * MARGIN).max(120.0));
        let anchor = LogicalRect {
            x: x.clamp(MARGIN, (w - width - MARGIN).max(MARGIN)),
            y: (y + 6.0).clamp(MARGIN, (h - 48.0).max(MARGIN)),
            width,
            height: 0.0,
        };
        if awake && self.config.appearance.hover_card.show_memory && self.measured.ask(id, Instant::now()) {
            let (proxy, window) = (self.proxy.clone(), self.views.window_id());
            self.views.tab_memory(
                id,
                Box::new(move |memory| {
                    let _ = proxy.send_event(UserEvent::TabMemory { window, tab: id, memory });
                }),
            );
        }
        if on_screen && self.shows_card_pictures() {
            self.take_card_picture(id);
        }
        let Some(content) = self.hover_content(id) else { return };
        self.overlay.hover = Some(id);
        self.show_panel(PanelKind::HoverCard, anchor, content);
    }

    fn hover_content(&self, id: TabId) -> Option<serde_json::Value> {
        let tab = self.tabs.get(id)?;
        let group = tab.group_id.and_then(|gid| self.tabs.group(gid));
        let card = &self.config.appearance.hover_card;
        // The New Tab page is part of the top bar and has no process of its own.
        let memory = card.show_memory.then(|| match self.measured.of(id, Instant::now()) {
            _ if tab.state == TabState::Sleeping => json!({ "is": "freed" }),
            _ if !self.views.has_view(id) => json!({ "is": "none" }),
            None => json!({ "is": "asked" }),
            Some(None) => json!({ "is": "unknown" }),
            Some(Some(now)) => json!({ "is": "known", "mb": now.mb, "shared": now.shared }),
        });
        // Without one the card shows the icon of the site in its place.
        let picture = self.shows_card_pictures().then(|| {
            let picture = self.cards.of(id, &tab.url);
            picture.map(|jpeg| format!("data:image/jpeg;base64,{}", BASE64.encode(jpeg))).unwrap_or_default()
        });
        Some(json!({
            "panel": "hoverCard",
            "id": tab.id,
            "title": tab.title,
            "url": tab.url,
            "security": crate::navigation::security_of(&tab.url),
            "state": tab.state,
            "memory": memory,
            "audio": tab.playing_audio,
            "muted": tab.muted,
            "favicon": tab.favicon.as_deref().map(protocol::favicon_url),
            "groupName": group.map(|g| g.name.as_str()),
            "groupColor": group.map(|g| g.color),
            "picture": picture,
        }))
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

    pub(super) fn add_bookmark(&mut self, url: &str, title: &str) {
        if self.is_private() {
            return;
        }
        self.storage.send(Job::AddBookmark { url: url.to_string(), title: title.to_string() });
        if self.bookmark_urls.insert(url.to_string()) {
            let favicon = crate::favicons::origin_of(url).and_then(|o| self.favicon_keys.get(&o).cloned());
            let position = self.bookmarks.iter().map(|b| b.position).max().unwrap_or(0) + 1;
            self.bookmarks.insert(
                0,
                Bookmark {
                    url: url.to_string(),
                    title: title.to_string(),
                    added_at: unix_now(),
                    favicon,
                    folder_id: None,
                    position,
                },
            );
        }
        self.chrome_dirty = true;
    }

    /// The popover is done with the bookmark of `url`. Only the page on screen can get a new one. With an
    /// address, the popover stays open until it is one that can be saved.
    pub(super) fn save_bookmark(&mut self, url: &str, title: &str, address: Option<&str>) {
        if self.is_private() {
            return;
        }
        if !self.bookmark_urls.contains(url) && self.tabs.active().is_some_and(|t| t.url == url && is_web(url)) {
            self.add_bookmark(url, if title.trim().is_empty() { url } else { title.trim() });
        }
        match self.rename_bookmark(url, title, address) {
            Ok(()) if address.is_some() => {
                self.hide_overlay();
                self.focus_active();
            }
            Ok(()) => {}
            Err(text) => self.views.eval_overlay(&format!("window.ov && window.ov.addressRefused({});", json!(text))),
        }
    }

    /// Menu of a bookmark on the bar. Private windows have no bar.
    pub(super) fn show_bookmark_menu(&mut self, url: String, x: f64, y: f64) {
        if self.is_private() || !self.bookmark_urls.contains(&url) {
            return;
        }
        let text = |key| crate::i18n::t(&self.config.language, key);
        let mut items = Vec::new();
        if is_web(&url) {
            items.push(json!({ "label": text("contextMenu.openLinkNewTab"), "action": "openLinkNewTab", "url": url }));
            items.push(json!({ "label": text("contextMenu.openLinkPrivate"), "action": "openLinkPrivate", "url": url }));
        }
        items.push(json!({ "label": text("contextMenu.copyLink"), "action": "copyLink", "url": url }));
        items.push(json!({ "type": "separator" }));
        items.push(json!({ "label": text("overlay.bookmarkEdit"), "action": "editBookmark" }));
        items.push(json!({ "label": text("overlay.remove"), "action": "removeBookmark", "url": url }));
        self.overlay.bar_bookmark = Some((url, x, y));
        self.show_context_menu(x, y, json!(items));
    }

    /// The menu of a folder on the bar: its bookmarks open in the tab on screen, and the folders
    /// inside it unfold in place.
    pub(super) fn show_bookmark_folder_menu(&mut self, folder_id: i64, x: f64, y: f64) {
        if self.is_private() || !self.is_normal() {
            return;
        }
        let on_bar = self
            .bookmark_folders
            .iter()
            .find(|f| f.id == folder_id)
            .is_some_and(|f| super::render::is_bar_folder(&self.bookmark_folders, f));
        if !on_bar {
            return;
        }
        let mut seen = HashSet::new();
        let items = self.folder_menu_items(folder_id, &mut seen);
        self.show_context_menu(x, y, json!(items));
    }

    /// A bookmark row of a menu: it opens in the tab on screen.
    fn bookmark_menu_item(&self, b: &Bookmark) -> serde_json::Value {
        let label = if b.title.trim().is_empty() { b.url.as_str() } else { b.title.trim() };
        json!({
            "label": label,
            "action": "openBookmark",
            "url": b.url,
            "favicon": self.bookmark_favicon(b),
        })
    }

    /// What a folder holds for its menu, in the order of the folder: its bookmarks and its folders
    /// share one order. A folder that holds nothing shows why it is empty.
    fn folder_menu_items(&self, folder_id: i64, seen: &mut HashSet<i64>) -> Vec<serde_json::Value> {
        if !seen.insert(folder_id) {
            return Vec::new();
        }
        let lang = self.config.language.as_str();
        let mut rows: Vec<(i64, u8, i64, serde_json::Value)> = Vec::new();
        for b in self.bookmarks.iter().filter(|b| b.folder_id == Some(folder_id)) {
            rows.push((b.position, 0, 0, self.bookmark_menu_item(b)));
        }
        for child in self.bookmark_folders.iter().filter(|f| f.parent_id == Some(folder_id)) {
            let submenu = self.folder_menu_items(child.id, seen);
            if !submenu.is_empty() {
                rows.push((child.position, 1, child.id, json!({ "label": child.name, "submenu": submenu })));
            }
        }
        rows.sort_by_key(|(position, kind, id, _)| (*position, *kind, *id));
        let mut items: Vec<serde_json::Value> = rows.into_iter().map(|(_, _, _, item)| item).collect();
        if items.is_empty() {
            items.push(json!({ "label": crate::i18n::t(lang, "bookmarks.emptyFolder"), "disabled": true }));
        }
        items
    }

    /// The menu of the bar entries that did not fit on the bar, starting at `from`.
    pub(super) fn show_bookmarks_bar_menu(&mut self, from: usize, x: f64, y: f64) {
        if self.is_private() || !self.is_normal() {
            return;
        }
        let items: Vec<serde_json::Value> = {
            let entries = super::render::bar_entries(&self.bookmarks, &self.bookmark_folders);
            let mut items = Vec::new();
            for entry in entries.into_iter().skip(from) {
                match entry {
                    super::render::BarEntry::Bookmark(b) => items.push(self.bookmark_menu_item(b)),
                    super::render::BarEntry::Folder(f) => {
                        let mut seen = HashSet::new();
                        let submenu = self.folder_menu_items(f.id, &mut seen);
                        items.push(json!({ "label": f.name, "submenu": submenu }));
                    }
                }
            }
            items
        };
        if items.is_empty() {
            return;
        }
        self.show_context_menu(x, y, json!(items));
    }

    /// The popover of the star, for the bookmark whose menu was open.
    pub(super) fn edit_bookmark(&mut self) {
        let Some((x, y)) =
            self.overlay.bar_bookmark.as_ref().filter(|(url, ..)| self.bookmark_urls.contains(url)).map(|&(_, x, y)| (x, y))
        else {
            return;
        };
        let (w, _) = self.views.window_size();
        let width = panel_width(Panel::Bookmark).min(w - 2.0 * MARGIN);
        let anchor =
            LogicalRect { x: x.clamp(MARGIN, (w - width - MARGIN).max(MARGIN)), y: y + 6.0, width, height: 0.0 };
        if let Some(content) = self.panel_content(PanelKind::Bookmark) {
            self.show_panel(PanelKind::Bookmark, anchor, content);
        }
    }

    /// Give a bookmark another name, and another address if there is one. The error is the text to show.
    pub(super) fn rename_bookmark(&mut self, url: &str, title: &str, address: Option<&str>) -> Result<(), String> {
        if self.is_private() {
            return Ok(());
        }
        let refused = |key| Err(crate::i18n::t(&self.config.language, key));
        let Some(address) = navigation::edited_address(address.unwrap_or(url), url) else {
            return refused("newtab.invalidUrl");
        };
        if address != url && self.bookmark_urls.contains(&address) {
            return refused("bookmarks.addressTaken");
        }
        let Some(b) = self.bookmarks.iter_mut().find(|b| b.url == url) else { return Ok(()) };
        if !title.trim().is_empty() {
            b.title = title.trim().to_string();
        }
        if address != url {
            b.url.clone_from(&address);
            b.favicon = crate::favicons::origin_of(&address).and_then(|o| self.favicon_keys.get(&o).cloned());
            self.bookmark_urls.remove(url);
            self.bookmark_urls.insert(address.clone());
        }
        self.storage.send(Job::RenameBookmark { url: url.to_string(), title: b.title.clone(), address });
        self.chrome_dirty = true;
        Ok(())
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
        let Some(host) = self.tabs.get(id).and_then(|t| AdBlocker::site_key(&t.url)) else { return };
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
            self.renew_view(id);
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

    /// The star and Ctrl+D both arrive in `open_panel`, which needs a window to run: its text is
    /// checked instead. Asked for in issue #14.
    #[test]
    fn opening_the_bookmark_panel_never_removes_a_bookmark() {
        let code = include_str!("overlay.rs");
        let open_panel = code.split("fn open_panel(").nth(1).and_then(|c| c.split("fn panel_content(").next()).unwrap();
        assert!(open_panel.contains("self.add_bookmark("), "this is the code of the star");
        assert!(!open_panel.contains("remove_bookmark") && !open_panel.contains("RemoveBookmark"));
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
