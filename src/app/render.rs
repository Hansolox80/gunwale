//! The top bar state snapshot (`window.mb.update(...)`), pushed at most once
//! per event-loop iteration.


use std::collections::HashSet;

use serde::Serialize;

use super::{Browser, is_new_tab, is_web};
use crate::branding;
use crate::config::{NewTabPrefs, QuickLink, TabDoubleClick, Theme};
use crate::energy::PowerStatus;
use crate::navigation::{self, SearchEngine, Security};
use crate::protocol;
use crate::storage::{Bookmark, BookmarkFolder, DownloadState};
use crate::tabs::{SplitView, TabGroup, TabGroupId, TabId, TabState, cut};
use crate::zoom;

/// Bookmarks shown on the bookmarks bar (the rest are on the Bookmarks page).
const BAR_ITEMS: usize = 40;
/// The tab strip only needs the site of each address (bytes).
const TAB_URL_LIMIT: usize = 2048;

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
    group_id: Option<TabGroupId>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NewTabInfo<'a> {
    quick_links: Vec<LinkInfo<'a>>,
    is_private: bool,
    prefs: &'a NewTabPrefs,
    wallpaper_url: Option<String>,
    notes: &'a str,
    /// What the search box can search with.
    engines: Vec<EngineInfo<'a>>,
}

#[derive(Serialize)]
struct EngineInfo<'a> {
    name: &'a str,
    engine: SearchEngine,
    /// The template of a custom one.
    #[serde(skip_serializing_if = "str::is_empty")]
    url: &'a str,
    /// In use.
    on: bool,
}

/// A Quick Link with its site icon, if one is cached.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinkInfo<'a> {
    title: &'a str,
    url: &'a str,
    favicon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    color: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShieldInfo {
    active: bool,
    blocked: u32,
    blocked_network: u32,
    blocked_cosmetic: u32,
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

/// One entry of the bookmarks bar: a bookmark, or a folder whose bookmarks open from its menu.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum BarItem<'a> {
    Bookmark {
        title: &'a str,
        url: &'a str,
        favicon: Option<String>,
    },
    Folder {
        id: i64,
        title: &'a str,
    },
}

/// One entry of the bar before its icons are looked up.
pub(super) enum BarEntry<'a> {
    Bookmark(&'a Bookmark),
    Folder(&'a BookmarkFolder),
}

/// Whether `folder` sits directly in a toolbar folder, so the bar shows it as a folder.
pub(super) fn is_bar_folder(folders: &[BookmarkFolder], folder: &BookmarkFolder) -> bool {
    folder.parent_id.is_some_and(|parent| {
        folders.iter().any(|f| f.id == parent && f.is_toolbar && f.parent_id.is_none())
    })
}

/// What the bar shows, in order. The bookmarks and folders directly in a toolbar folder keep the
/// order they had there (their position among the children of the folder). Bookmarks with no
/// folder follow them in their own order. A bookmark inside a folder never sits on the bar itself.
pub(super) fn bar_entries<'a>(
    bookmarks: &'a [Bookmark],
    folders: &'a [BookmarkFolder],
) -> Vec<BarEntry<'a>> {
    let toolbar: HashSet<i64> =
        folders.iter().filter(|f| f.is_toolbar && f.parent_id.is_none()).map(|f| f.id).collect();
    let mut bar: Vec<(i64, u8, i64, BarEntry<'_>)> = Vec::new();
    for b in bookmarks {
        if b.folder_id.is_some_and(|id| toolbar.contains(&id)) {
            bar.push((b.position, 0, 0, BarEntry::Bookmark(b)));
        }
    }
    for f in folders {
        if is_bar_folder(folders, f) {
            bar.push((f.position, 1, f.id, BarEntry::Folder(f)));
        }
    }
    bar.sort_by_key(|(position, kind, id, _)| (*position, *kind, *id));
    let mut entries: Vec<BarEntry<'_>> = bar.into_iter().map(|(_, _, _, entry)| entry).collect();
    let mut unfiled: Vec<&Bookmark> = bookmarks.iter().filter(|b| b.folder_id.is_none()).collect();
    unfiled.sort_by_key(|b| b.position);
    entries.extend(unfiled.into_iter().map(BarEntry::Bookmark));
    entries
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UpdatePill<'a> {
    version: &'a str,
    display_version: String,
    /// An automatic update is ready and offers to restart.
    ready: bool,
    /// Until it does so by itself.
    seconds: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChromeState<'a> {
    tabs: Vec<TabInfo<'a>>,
    active_id: Option<TabId>,
    url: &'a str,
    /// What was left half-written in the active tab.
    omnibox_draft: Option<&'a str>,
    search_draft: Option<&'a str>,
    security: Security,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    can_reopen: bool,
    sleeping_count: usize,
    memory_saver: bool,
    fullscreen: bool,
    maximized: bool,
    custom_window_controls: bool,
    macos_traffic_lights_pad: u32,
    is_private: bool,
    /// The window is for one site.
    #[serde(skip_serializing_if = "Option::is_none")]
    app: Option<serde_json::Value>,
    chrome_height: u32,
    sidebar_width: u32,
    double_click: TabDoubleClick,
    wheel_switches: bool,
    appearance: serde_json::Value,
    resolved_theme: Theme,
    groups: &'a [TabGroup],
    pinned_tab_groups: Vec<&'a TabGroup>,
    split: Option<SplitView>,
    energy_saver_active: bool,
    power_status: PowerStatus,
    /// Present while the active tab shows the New Tab page.
    new_tab: Option<NewTabInfo<'a>>,
    /// Zoom percentage when it is not 100%.
    zoom: Option<u32>,
    bookmarkable: bool,
    bookmarked: bool,
    has_saved_passwords: bool,
    shield: Option<ShieldInfo>,
    downloads: DownloadsInfo,
    /// The page in front was saved before.
    has_snapshots: bool,
    active_panel: Option<&'static str>,
    bookmarks_bar: Vec<BarItem<'a>>,
    /// More entries exist than were sent (`BAR_ITEMS`).
    bookmarks_bar_more: bool,
    update: Option<UpdatePill<'a>>,
}

impl Browser {
    fn link_info<'a>(&self, link: &'a QuickLink) -> LinkInfo<'a> {
        let favicon = crate::favicons::default_quicklink_icon(&link.url)
            .map(str::to_string)
            .or_else(|| {
                crate::favicons::lookup_favicon_key(&self.favicon_keys, &link.url).map(protocol::favicon_url)
            });
        LinkInfo { title: &link.title, url: &link.url, favicon, color: link.color.as_deref() }
    }

    /// Address of the cached icon of a bookmark, if there is one.
    pub(super) fn bookmark_favicon(&self, b: &Bookmark) -> Option<String> {
        crate::favicons::origin_of(&b.url)
            .and_then(|o| self.favicon_keys.get(&o))
            .or(b.favicon.as_ref())
            .map(|k| protocol::favicon_url(k))
    }

    fn engines(&self) -> Vec<EngineInfo<'_>> {
        let search = &self.config.search;
        let custom = search.engine == SearchEngine::Custom;
        let built_in = SearchEngine::BUILT_IN.iter().map(|&(engine, name)| EngineInfo {
            name,
            engine,
            url: "",
            on: search.engine == engine,
        });
        let saved = search.engines.iter().map(|e| EngineInfo {
            name: &e.name,
            engine: SearchEngine::Custom,
            url: &e.url,
            on: custom && e.url == search.custom_url,
        });
        built_in.chain(saved).collect()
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
                visible: true,
                active: running.len(),
                progress: (total > 0).then_some(got as f64 / total as f64),
            }
        };
        let active_panel = match self.overlay.panel {
            Some(super::overlay::PanelKind::Downloads) => Some("downloads"),
            Some(super::overlay::PanelKind::Shield) => Some("shield"),
            Some(super::overlay::PanelKind::TimeMachine) => Some("timeMachine"),
            Some(super::overlay::PanelKind::Workspaces) => Some("workspaces"),
            Some(super::overlay::PanelKind::WebApps) => Some("webApps"),
            Some(super::overlay::PanelKind::TabSearch) => Some("tabSearch"),
            Some(super::overlay::PanelKind::Bookmark) => Some("bookmark"),
            Some(super::overlay::PanelKind::HoverCard) => Some("hoverCard"),
            Some(super::overlay::PanelKind::Find) => Some("find"),
            Some(super::overlay::PanelKind::Suggestions) => Some("suggestions"),
            Some(super::overlay::PanelKind::ContextMenu) => Some("contextMenu"),
            Some(super::overlay::PanelKind::PasswordPrompt) => Some("passwordPrompt"),
            Some(super::overlay::PanelKind::PasswordAutofill) => Some("passwordAutofill"),
            Some(super::overlay::PanelKind::CloseQuestion) => Some("closeQuestion"),
            None => None,
        };
        let on_new_tab = is_new_tab(url);
        let (bar, bookmarks_bar_more) =
            if self.config.appearance.bookmarks_bar_visible(on_new_tab) && self.is_normal() {
                let entries = bar_entries(&self.bookmarks, &self.bookmark_folders);
                let more = entries.len() > BAR_ITEMS;
                let items = entries
                    .into_iter()
                    .take(BAR_ITEMS)
                    .map(|entry| match entry {
                        BarEntry::Bookmark(b) => {
                            BarItem::Bookmark { title: &b.title, url: &b.url, favicon: self.bookmark_favicon(b) }
                        }
                        BarEntry::Folder(f) => BarItem::Folder { id: f.id, title: &f.name },
                    })
                    .collect();
                (items, more)
            } else {
                (Vec::new(), false)
            };
        let wallpaper_url = (on_new_tab && !is_private && self.config.new_tab.has_wallpaper)
            .then(|| protocol::wallpaper_url(self.wallpaper_version));
        let update = if !self.is_normal() {
            None
        } else {
            let notice = self.update_notice();
            self.visible_update()
                .map(|info| UpdatePill {
                    ready: notice.is_some(),
                    seconds: notice.flatten(),
                    version: &info.version,
                    display_version: branding::format_display_version(&info.version),
                })
        };
        let pinned_tab_groups = if self.config.appearance.show_tab_groups_in_bookmarks && !is_private {
            self.tabs.groups().iter().filter(|g| g.pinned_to_bookmarks).collect()
        } else {
            Vec::new()
        };
        ChromeState {
            tabs: self
                .tabs
                .tabs()
                .iter()
                .map(|t| TabInfo {
                    id: t.id,
                    title: &t.title,
                    url: cut(&t.url, TAB_URL_LIMIT),
                    pinned: t.pinned,
                    state: t.state,
                    loading: t.loading,
                    favicon: t.favicon.as_deref().map(protocol::favicon_url),
                    audio: t.playing_audio,
                    muted: t.muted,
                    group_id: t.group_id,
                })
                .collect(),
            active_id: self.tabs.active_id(),
            url: cut(url, navigation::SHOWN_URL_LIMIT),
            omnibox_draft: active.and_then(|t| t.omnibox_draft.as_deref()),
            search_draft: active.and_then(|t| t.search_draft.as_deref()),
            security: match self.tabs.active_id() {
                // Nothing was loaded from the address, so there is no secure connection.
                Some(id) if self.tab_errors.contains_key(&id) => Security::Insecure,
                _ => navigation::security_of(url),
            },
            loading: active.is_some_and(|t| t.loading),
            can_go_back: active.is_some_and(|t| t.can_go_back || !t.back_stack.is_empty()),
            can_go_forward: active.is_some_and(|t| t.can_go_forward || !t.forward_stack.is_empty()),
            can_reopen: self.tabs.closed_count() > 0,
            sleeping_count: self.tabs.sleeping_count(),
            memory_saver: self.config.performance.memory_saver,
            fullscreen: self.full_screen.is_on(),
            maximized: self.maximized,
            custom_window_controls: crate::platform::CUSTOM_WINDOW_CONTROLS,
            macos_traffic_lights_pad: crate::platform::MACOS_TRAFFIC_LIGHTS_PAD,
            is_private,
            app: self.app_state(),
            chrome_height: self.look().chrome_height_for(on_new_tab),
            sidebar_width: self.look().sidebar_width_px(),
            double_click: self.config.tabs.double_click,
            wheel_switches: self.config.tabs.wheel_switches,
            appearance: self.appearance_payload(),
            resolved_theme: self.resolved_theme(),
            groups: self.tabs.groups(),
            pinned_tab_groups,
            split: self.tabs.split_view(),
            energy_saver_active: self.energy_saver_active(),
            power_status: self.power_status,
            new_tab: on_new_tab.then(|| NewTabInfo {
                quick_links: if is_private {
                    Vec::new()
                } else {
                    self.config.quick_links.iter().map(|l| self.link_info(l)).collect()
                },
                is_private,
                prefs: &self.config.new_tab,
                wallpaper_url,
                notes: if is_private { "" } else { &self.notes_text },
                engines: self.engines(),
            }),
            zoom: active.filter(|t| has_view && !zoom::is_default(t.zoom)).map(|t| zoom::percent(t.zoom)),
            bookmarkable: web && !is_private,
            bookmarked: web && !is_private && self.bookmark_urls.contains(url),
            has_saved_passwords: web && !is_private && active.is_some_and(|t| self.tab_has_saved_passwords.contains(&t.id)),
            shield: (web && has_view && crate::platform::CONTENT_BLOCKING).then(|| ShieldInfo {
                active: !self.adblock.is_inactive_on(url),
                blocked: active.map_or(0, |t| t.blocked),
                blocked_network: active.map_or(0, |t| {
                    self.blocked_network_by_tab.get(&t.id).copied().unwrap_or(t.blocked)
                }),
                blocked_cosmetic: active.map_or(0, |t| self.blocked_cosmetic_by_tab.get(&t.id).copied().unwrap_or(0)),
            }),
            downloads,
            has_snapshots: web && self.has_snapshots(),
            active_panel,
            bookmarks_bar: bar,
            bookmarks_bar_more,
            update,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bookmark(url: &str, folder_id: Option<i64>) -> Bookmark {
        Bookmark { url: url.to_string(), title: url.to_string(), added_at: 0, favicon: None, folder_id, position: 0 }
    }

    fn bookmark_at(url: &str, folder_id: Option<i64>, position: i64) -> Bookmark {
        Bookmark { position, ..bookmark(url, folder_id) }
    }

    fn folder(id: i64, name: &str, parent_id: Option<i64>, position: i64, is_toolbar: bool) -> BookmarkFolder {
        BookmarkFolder { id, name: name.to_string(), parent_id, position, is_toolbar }
    }

    #[test]
    fn the_bar_shows_folders_and_keeps_the_bookmarks_inside_them() {
        // A Firefox import: bookmarks and folders of the toolbar keep their shared sibling order,
        // while the other root folders and the bookmarks inside a folder are not part of the bar.
        let bookmarks = vec![
            bookmark_at("https://top.test/", None, 1),
            bookmark_at("https://unfiled2.test/", None, 2),
            bookmark_at("https://gmail.test/", Some(3), 0),
            bookmark_at("https://tutorial.test/", Some(4), 0),
            bookmark_at("https://menu.test/", Some(1), 0),
            bookmark_at("https://nested.test/", Some(5), 0),
            bookmark_at("https://whatsapp.test/", Some(3), 3),
            bookmark_at("https://late.test/", Some(3), 4),
        ];
        let folders = vec![
            folder(1, "Bookmarks menu", None, 1, false),
            folder(3, "Bookmarks bar", None, 2, true),
            folder(4, "Tutorial", Some(3), 1, false),
            folder(5, "Nested", Some(4), 0, false),
            folder(6, "Entertainment", Some(3), 2, false),
        ];
        let got: Vec<String> = bar_entries(&bookmarks, &folders)
            .into_iter()
            .map(|entry| match entry {
                BarEntry::Bookmark(b) => format!("bm:{}", b.url),
                BarEntry::Folder(f) => format!("folder:{}", f.name),
            })
            .collect();
        assert_eq!(
            got,
            [
                "bm:https://gmail.test/",
                "folder:Tutorial",
                "folder:Entertainment",
                "bm:https://whatsapp.test/",
                "bm:https://late.test/",
                "bm:https://top.test/",
                "bm:https://unfiled2.test/",
            ]
        );
        assert!(is_bar_folder(&folders, &folders[2]));
        assert!(!is_bar_folder(&folders, &folders[3]), "a folder inside a folder stays in the menu");
    }

    #[test]
    fn a_folder_created_on_the_bar_sits_in_the_toolbar_folder() {
        let bookmarks = vec![bookmark("https://work.test/", Some(11))];
        let folders = vec![
            folder(10, "Bookmarks bar", None, 1, true),
            folder(11, "Work", Some(10), 1, false),
        ];
        let got: Vec<String> = bar_entries(&bookmarks, &folders)
            .into_iter()
            .map(|entry| match entry {
                BarEntry::Bookmark(b) => format!("bm:{}", b.url),
                BarEntry::Folder(f) => format!("folder:{}", f.name),
            })
            .collect();
        assert_eq!(got, ["folder:Work"]);
    }
}
