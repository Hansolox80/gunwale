//! The top bar state snapshot (`window.mb.update(...)`), pushed at most once
//! per event-loop iteration.

use serde::Serialize;

use super::{Browser, is_new_tab, is_web};
use crate::config::{Appearance, QuickLink};
use crate::navigation::{self, Security};
use crate::protocol;
use crate::storage::DownloadState;
use crate::tabs::{TabId, TabState};
use crate::zoom;

/// Bookmarks shown on the bookmarks bar (the rest are on the Bookmarks page).
const BAR_ITEMS: usize = 40;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TabInfo<'a> {
    id: TabId,
    title: &'a str,
    url: &'a str,
    pinned: bool,
    state: TabState,
    loading: bool,
    favicon: Option<String>,
    audio: bool,
    muted: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NewTabInfo<'a> {
    quick_links: Vec<LinkInfo<'a>>,
    show_badge: bool,
    sleeping: usize,
    is_private: bool,
}

/// A Quick Link with its site icon, if one is cached.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinkInfo<'a> {
    title: &'a str,
    url: &'a str,
    favicon: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShieldInfo {
    active: bool,
    blocked: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadsInfo {
    /// Show the downloads button (this session has downloads).
    visible: bool,
    active: usize,
    /// Overall progress 0..1 of running downloads with a known size.
    progress: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BarItem<'a> {
    title: &'a str,
    url: &'a str,
    favicon: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdatePill<'a> {
    version: &'a str,
    release_url: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChromeState<'a> {
    tabs: Vec<TabInfo<'a>>,
    active_id: Option<TabId>,
    url: &'a str,
    security: Security,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    can_reopen: bool,
    sleeping_count: usize,
    memory_saver: bool,
    fullscreen: bool,
    is_private: bool,
    chrome_height: u32,
    appearance: &'a Appearance,
    /// Present while the active tab shows the New Tab page.
    new_tab: Option<NewTabInfo<'a>>,
    /// Zoom percentage when it is not 100%.
    zoom: Option<u32>,
    bookmarkable: bool,
    bookmarked: bool,
    shield: Option<ShieldInfo>,
    downloads: DownloadsInfo,
    bookmarks_bar: Vec<BarItem<'a>>,
    update: Option<UpdatePill<'a>>,
}

impl Browser {
    fn link_info<'a>(&self, link: &'a QuickLink) -> LinkInfo<'a> {
        let favicon = crate::favicons::origin_of(&link.url)
            .and_then(|o| self.favicon_keys.get(&o))
            .map(|k| protocol::favicon_url(k));
        LinkInfo { title: &link.title, url: &link.url, favicon }
    }

    /// Push the top bar state if anything changed since the last push.
    pub fn flush(&mut self) {
        if self.downloads_dirty {
            self.flush_downloads();
        }
        if self.overlay.refresh_pending {
            self.refresh_panel();
        }
        if !(self.chrome_dirty && self.chrome_ready) {
            return;
        }
        self.chrome_dirty = false;
        let json = {
            let state = self.chrome_state();
            serde_json::to_string(&state)
        };
        match json {
            Ok(json) => self.views.eval_chrome(&format!("window.mb && window.mb.update({json});")),
            Err(e) => tracing::error!("could not serialise top bar state: {e}"),
        }
    }

    fn chrome_state(&self) -> ChromeState<'_> {
        let active = self.tabs.active();
        let url = active.map_or("", |t| t.url.as_str());
        let web = is_web(url);
        let has_view = active.is_some_and(|t| self.views.has_view(t.id));
        let is_private = self.is_private();
        let downloads = {
            let model = self.downloads.borrow();
            let running: Vec<_> = model.items().iter().filter(|d| d.state == DownloadState::InProgress).collect();
            let (got, total) = running
                .iter()
                .filter_map(|d| d.total.map(|t| (d.received, t)))
                .fold((0u64, 0u64), |(g, t), (r, n)| (g + r.min(n), t + n));
            DownloadsInfo {
                visible: !model.items().is_empty(),
                active: running.len(),
                progress: (total > 0).then(|| got as f64 / total as f64),
            }
        };
        let bar = if self.config.appearance.show_bookmarks_bar && !is_private {
            self.bookmarks
                .iter()
                .take(BAR_ITEMS)
                .map(|b| BarItem {
                    title: &b.title,
                    url: &b.url,
                    favicon: crate::favicons::origin_of(&b.url)
                        .and_then(|o| self.favicon_keys.get(&o))
                        .or(b.favicon.as_ref())
                        .map(|k| protocol::favicon_url(k)),
                })
                .collect()
        } else {
            Vec::new()
        };
        let update = if is_private {
            None
        } else {
            self.visible_update()
                .map(|info| UpdatePill { version: &info.version, release_url: &info.release_url })
        };
        ChromeState {
            tabs: self
                .tabs
                .tabs()
                .iter()
                .map(|t| TabInfo {
                    id: t.id,
                    title: &t.title,
                    url: &t.url,
                    pinned: t.pinned,
                    state: t.state,
                    loading: t.loading,
                    favicon: t.favicon.as_deref().map(protocol::favicon_url),
                    audio: t.playing_audio,
                    muted: t.muted,
                })
                .collect(),
            active_id: self.tabs.active_id(),
            url,
            security: navigation::security_of(url),
            loading: active.is_some_and(|t| t.loading),
            can_go_back: active.is_some_and(|t| t.can_go_back || t.back_url.is_some()),
            can_go_forward: active.is_some_and(|t| t.can_go_forward),
            can_reopen: self.tabs.closed_count() > 0,
            sleeping_count: self.tabs.sleeping_count(),
            memory_saver: self.config.performance.memory_saver,
            fullscreen: self.fullscreen,
            is_private,
            chrome_height: self.config.appearance.chrome_height(),
            appearance: &self.config.appearance,
            new_tab: is_new_tab(url).then(|| NewTabInfo {
                quick_links: if is_private {
                    Vec::new()
                } else {
                    self.config.quick_links.iter().map(|l| self.link_info(l)).collect()
                },
                show_badge: self.config.appearance.show_new_tab_badge && self.config.performance.memory_saver,
                sleeping: self.tabs.sleeping_count(),
                is_private,
            }),
            zoom: active.filter(|t| has_view && !zoom::is_default(t.zoom)).map(|t| zoom::percent(t.zoom)),
            bookmarkable: web && !is_private,
            bookmarked: web && !is_private && self.bookmark_urls.contains(url),
            shield: (web && has_view && crate::platform::CONTENT_BLOCKING).then(|| ShieldInfo {
                active: !self.adblock.is_inactive_on(url),
                blocked: active.map_or(0, |t| t.blocked),
            }),
            downloads,
            bookmarks_bar: bar,
            update,
        }
    }
}
