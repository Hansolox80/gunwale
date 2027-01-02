//! The top bar state snapshot (`window.mb.update(...)`), pushed at most once
//! per event-loop iteration.


use serde::Serialize;

use super::{Browser, is_new_tab, is_web};
use crate::branding;
use crate::config::{NewTabPrefs, QuickLink, TabDoubleClick, Theme};
use crate::bookmarks_bar::{Entry, entries};
use crate::energy::PowerStatus;
use crate::navigation::{self, SearchEngine, Security};
use crate::protocol;
use crate::storage::DownloadState;
use crate::tabs::{SplitView, TabGroup, TabGroupId, TabId, TabState, cut};
use crate::zoom;

/// What the bookmarks bar gets at most. The rest is in the menu of its last button.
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
    /// See [`crate::tabs::Tab::keep_awake`].
    keep_awake: bool,
    group_id: Option<TabGroupId>,
    /// Belongs to a Split View, also while another tab has the window.
    paired: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NewTabInfo<'a> {
    quick_links: Vec<LinkInfo<'a>>,
    is_private: bool,
    prefs: &'a NewTabPrefs,
    wallpaper_url: Option<String>,
    notes: String,
    /// The last note that this window saved is in `notes`: one that says less is from before it.
    notes_edit: u32,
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
    /// The blocker is off for every site, which is not the pause of this one.
    off: bool,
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BarItem<'a> {
    title: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder: Option<i64>,
    favicon: Option<String>,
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
    /// Its name, when there is more than one.
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<&'a str>,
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
    time_machine_button: bool,
    /// Websites are darkened: what the switch of the toolbar shows.
    dark_sites: bool,
    active_panel: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    extensions: Option<serde_json::Value>,
    /// The head of the side panel of an extension.
    #[serde(skip_serializing_if = "Option::is_none")]
    side: Option<serde_json::Value>,
    bookmarks_bar: Vec<BarItem<'a>>,
    /// The bar has more than that.
    bookmarks_more: bool,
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
        self.sync_question();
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
            Some(super::overlay::PanelKind::ContextMenu) if self.overlay.in_main_menu => Some("menu"),
            Some(super::overlay::PanelKind::Downloads) => Some("downloads"),
            Some(super::overlay::PanelKind::Shield) => Some("shield"),
            Some(super::overlay::PanelKind::TimeMachine) => Some("timeMachine"),
            Some(super::overlay::PanelKind::Workspaces) => Some("workspaces"),
            Some(super::overlay::PanelKind::Profiles) => Some("profiles"),
            Some(super::overlay::PanelKind::WebApps) => Some("webApps"),
            Some(super::overlay::PanelKind::Extensions) => Some("extensions"),
            Some(super::overlay::PanelKind::TabSearch) => Some("tabSearch"),
            Some(super::overlay::PanelKind::Bookmark) => Some("bookmark"),
            Some(super::overlay::PanelKind::HoverCard) => Some("hoverCard"),
            Some(super::overlay::PanelKind::Find) => Some("find"),
            Some(super::overlay::PanelKind::Suggestions) => Some("suggestions"),
            Some(super::overlay::PanelKind::ContextMenu) => Some("contextMenu"),
            Some(super::overlay::PanelKind::PasswordPrompt) => Some("passwordPrompt"),
            Some(super::overlay::PanelKind::PasswordAutofill) => Some("passwordAutofill"),
            Some(super::overlay::PanelKind::CloseQuestion) => Some("closeQuestion"),
            Some(super::overlay::PanelKind::Prompt) => Some("prompt"),
            None => None,
        };
        let on_new_tab = is_new_tab(url);
        let mut bar = if self.look().bookmarks_bar_visible(on_new_tab) {
            entries(&self.bookmark_folders, &self.bookmarks, None)
                .take(BAR_ITEMS + 1)
                .map(|entry| match entry {
                    Entry::Folder(f) => BarItem { title: &f.name, url: None, folder: Some(f.id), favicon: None },
                    Entry::Page(b) => {
                        BarItem { title: &b.title, url: Some(&b.url), folder: None, favicon: self.bookmark_icon(b) }
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let bookmarks_more = bar.len() > BAR_ITEMS;
        bar.truncate(BAR_ITEMS);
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
        let pair = self.tabs.pair();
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
                    keep_awake: t.keep_awake,
                    group_id: t.group_id,
                    paired: pair.is_some_and(|sv| sv.has(t.id)),
                })
                .collect(),
            active_id: self.tabs.active_id(),
            // The page of an extension for new tabs has no address to show, as ours has none.
            url: if self.extension_new_tab().as_deref() == Some(url) { "" } else { cut(url, navigation::SHOWN_URL_LIMIT) },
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
            profile: self.profile.as_deref(),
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
                notes: self.windows.borrow().notes().to_string(),
                notes_edit: self.notes_edit,
                engines: self.engines(),
            }),
            zoom: active.filter(|t| has_view && !zoom::is_default(t.zoom)).map(|t| zoom::percent(t.zoom)),
            bookmarkable: web && !is_private,
            bookmarked: web && !is_private && self.bookmark_urls.contains(url),
            has_saved_passwords: web && !is_private && active.is_some_and(|t| self.tab_has_saved_passwords.contains(&t.id)),
            shield: (web && has_view && crate::platform::CONTENT_BLOCKING).then(|| ShieldInfo {
                active: !self.adblock.is_inactive_on(url),
                off: !self.config.adblock.enabled,
                blocked: active.map_or(0, |t| t.blocked),
                blocked_network: active.map_or(0, |t| {
                    self.blocked_network_by_tab.get(&t.id).copied().unwrap_or(t.blocked)
                }),
                blocked_cosmetic: active.map_or(0, |t| self.blocked_cosmetic_by_tab.get(&t.id).copied().unwrap_or(0)),
            }),
            downloads,
            has_snapshots: web && self.has_snapshots(),
            time_machine_button: !is_private && self.config.shows_time_machine_button(),
            dark_sites: self.config.dark_sites.on,
            active_panel,
            extensions: self.extension_buttons(),
            side: self.extension_side(),
            bookmarks_bar: bar,
            bookmarks_more,
            update,
        }
    }
}
