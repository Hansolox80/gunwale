//! Installed sites: the panel that adds and removes them, and what is different in their windows.

use std::path::PathBuf;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::json;
use tao::window::WindowId;

use super::overlay::PanelKind;
use super::{Browser, ScriptKind, UserEvent, is_new_tab, random_seed};
use crate::config::{Appearance, save_json};
use crate::ipc::WebAppAct;
use crate::launch::LaunchRequest;
use crate::manifest::{self, Fetched};
use crate::tabs::{TabId, TabState};
use crate::webapps::{ARGUMENT, WebApp, WebApps, can_install, icon_file, preview_file};
use crate::{favicons, i18n, navigation, owner_only, platform};

const PANEL_WIDTH: f64 = 340.0;

/// A picture of one of the panels as a `data:` URL: what the overlay may show under its CSP.
pub(super) fn data_url(png: &[u8]) -> String {
    format!("data:image/png;base64,{}", BASE64.encode(png))
}

impl Browser {
    /// The site that this window is for. `None`: a window with tabs.
    pub fn app_id(&self) -> Option<&str> {
        self.app.as_ref().map(|a| a.id.as_str())
    }

    /// A window that keeps the tabs of the person: neither private nor of one site.
    pub fn is_normal(&self) -> bool {
        !self.is_private() && self.app.is_none()
    }

    /// The look of this window. The settings stay as they are for the others.
    pub(super) fn look(&self) -> std::borrow::Cow<'_, Appearance> {
        use std::borrow::Cow;
        if self.app.is_some() { Cow::Owned(self.config.appearance.of_app()) } else { Cow::Borrowed(&self.config.appearance) }
    }

    /// What the bar of the window says.
    pub(super) fn app_state(&self) -> Option<serde_json::Value> {
        let app = self.app.as_ref()?;
        let page = self.tabs.active().filter(|t| !self.tab_errors.contains_key(&t.id));
        Some(json!({
            "name": app.name,
            "address": page.and_then(|t| app.stranger(&t.url)),
            "themeColor": app.bar_color(),
            "icon": self.app_icon,
        }))
    }

    /// The window has one page. Everything else goes to a normal window.
    pub(super) fn open_outside(&self, url: &str) -> Option<TabId> {
        let page = self.app.as_ref().and(self.tabs.active_id())?;
        let request = LaunchRequest { urls: vec![url.to_string()], ..Default::default() };
        let _ = self.proxy.send_event(UserEvent::Open(request));
        Some(page)
    }

    /// Minimized, the page of the window is like a tab in the background: the Memory Saver puts it to
    /// sleep by the same rules. It comes back with the window.
    pub(super) fn rest_app(&mut self) {
        if self.app.is_none() {
            return;
        }
        let Some(id) = self.tabs.active_id() else { return };
        let state = self.tabs.get(id).map(|t| t.state);
        match (self.views.window.is_minimized(), state) {
            (true, Some(TabState::Active)) => self.tabs.rest_active(std::time::Instant::now()),
            (false, Some(TabState::Background | TabState::Sleeping)) => {
                self.pending_sleep.remove(&id);
                self.activate_tab(id);
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------
    // The panel
    // ------------------------------------------------------------------

    /// The rows for it in a menu: none where no shortcut can be made.
    pub(super) fn web_apps_row(&self) -> Option<serde_json::Value> {
        let lang = self.config.language.as_str();
        (platform::SITE_SHORTCUTS && self.is_normal()).then(|| {
            json!({
                "label": i18n::t(lang, "contextMenu.webApps"),
                "action": "webApps",
            })
        })
    }

    pub(super) fn show_web_apps(&mut self, failed: bool) {
        if !self.is_normal() || !platform::SITE_SHORTCUTS {
            return;
        }
        // What was read for another page (or before the panel closed) says nothing about this page.
        let page = self
            .tabs
            .active()
            .filter(|t| can_install(&t.url) && !self.tab_errors.contains_key(&t.id))
            .map(|t| (t.id, t.url.clone()));
        let page_url = page.as_ref().map(|(_, url)| url.as_str());
        if self.overlay.site_manifest.as_ref().is_some_and(|(url, _)| Some(url.as_str()) != page_url) {
            self.overlay.site_manifest = None;
        }
        let asking = self.overlay.manifest_asked.as_ref().is_some_and(|(url, _)| Some(url.as_str()) == page_url);
        if let Some((tab, url)) = page
            && !asking
            && self.overlay.site_manifest.is_none()
        {
            let serial = self.overlay.manifest_seq.wrapping_add(1);
            if self.views.eval_tab_with_result(tab, manifest::DISCOVERY_SCRIPT, ScriptKind::Manifest) {
                self.overlay.manifest_seq = serial;
                self.overlay.manifest_asked = Some((url, serial));
            }
        }
        let content = self.web_apps_content(failed);
        let anchor = self.top_right_anchor(PANEL_WIDTH);
        self.show_panel(PanelKind::WebApps, anchor, content);
    }

    /// What the Installed Sites panel shows. `failed`: the last try to install did not work.
    pub(super) fn web_apps_content(&self, failed: bool) -> serde_json::Value {
        let apps = WebApps::load(&self.paths);
        let dir = self.paths.app_icons_dir();
        let items: Vec<_> = apps
            .list
            .iter()
            .map(|a| {
                let icon = crate::webapps::icon_png(&dir, &a.id).map(|png| data_url(&png));
                json!({
                    "id": a.id,
                    "name": a.name,
                    "host": navigation::host_of(&a.url),
                    "icon": icon,
                })
            })
            .collect();
        let page = self.tabs.active().filter(|t| can_install(&t.url) && !self.tab_errors.contains_key(&t.id));
        let manifest = self
            .overlay
            .site_manifest
            .as_ref()
            .filter(|(url, _)| page.is_some_and(|t| &t.url == url))
            .map(|(_, found)| found);
        // The colour the window of the app would wear: the manifest's (or the page's), else the one
        // behind the page. Only what the bar itself accepts.
        let theme = manifest
            .and_then(|m| m.theme_color.as_deref().or(m.background_color.as_deref()))
            .filter(|colour| crate::config::parse_hex_rgb(colour).is_some());
        json!({
            "panel": "webApps",
            "items": items,
            "site": page.map(|t| t.url.as_str()),
            "host": page.and_then(|t| navigation::host_of(&t.url)),
            "title": page.map(|t| crate::workspaces::clean_name(&t.title)).filter(|t| !t.is_empty()),
            // The site's own name, when its manifest gave one: the field shows it instead of the title.
            "name": manifest.and_then(|m| m.name.as_deref()),
            // Its picture: the manifest's square picture first, else the icon of the page itself.
            "icon": manifest.and_then(|m| m.icon.as_deref()).map(data_url),
            "favicon": page.and_then(|t| t.favicon.as_deref()).map(crate::protocol::favicon_url),
            "theme": theme,
            "limit": crate::workspaces::NAME_LIMIT,
            "failed": failed,
        })
    }

    /// The page said what it declares: read its manifest and icon, unless the panel closed or the
    /// page moved on.
    pub(super) fn on_manifest_script(&mut self, tab: TabId, result: &str) {
        if self.overlay.panel != Some(PanelKind::WebApps) {
            return;
        }
        // The request stays noted until the thread is started, so a second one is not made meanwhile.
        let Some((page, serial)) = self.overlay.manifest_asked.clone() else { return };
        let current =
            self.tabs.active().is_some_and(|t| t.id == tab && t.url == page && !self.tab_errors.contains_key(&t.id));
        let discovery = current
            .then(|| crate::page_scripts::parse_string(result).unwrap_or_default())
            .and_then(|answer| manifest::parse_discovery(&page, &answer))
            .filter(|found| !found.is_empty());
        let Some(discovery) = discovery else {
            // Nothing to read (or another page answered): let the panel ask again when it opens.
            self.overlay.manifest_asked = None;
            return;
        };
        let (proxy, window) = (self.proxy.clone(), self.window_id());
        let started = manifest::spawn_fetch(discovery, page.clone(), move |found| {
            let _ = proxy.send_event(UserEvent::Manifest { window, tab, page, serial, found });
        });
        if !started {
            // Without a thread no answer will come: the next open asks the page again.
            self.overlay.manifest_asked = None;
        }
    }

    /// The manifest arrived, for the panel and the page that asked for it.
    pub(super) fn on_manifest(&mut self, tab: TabId, page: &str, serial: u64, found: Option<Fetched>) {
        let asked = self.overlay.panel == Some(PanelKind::WebApps)
            && self.overlay.manifest_asked.as_ref().is_some_and(|(url, number)| url == page && *number == serial);
        if !asked {
            return;
        }
        self.overlay.manifest_asked = None;
        let Some(found) = found.filter(|found| !found.is_empty()) else { return };
        let current = self.tabs.active().is_some_and(|t| {
            t.id == tab && t.url == page && can_install(&t.url) && !self.tab_errors.contains_key(&t.id)
        });
        if !current {
            return;
        }
        self.overlay.site_manifest = Some((page.to_string(), found));
        self.overlay.refresh_pending = true;
    }

    pub(super) fn on_web_app(&mut self, act: WebAppAct, site: &str, name: &str) {
        if !self.is_normal() || !platform::SITE_SHORTCUTS {
            return;
        }
        match act {
            WebAppAct::Open => {
                self.hide_overlay();
                self.open_app(site);
            }
            WebAppAct::Install => match self.install_app(site, name) {
                Some(id) => {
                    self.hide_overlay();
                    self.open_app(&id);
                }
                None => self.show_web_apps(true),
            },
            WebAppAct::Remove => {
                let mut apps = WebApps::load(&self.paths);
                let removed = apps.remove(site);
                let saved = save_json(&self.paths.apps_file(), &apps)
                    .inspect_err(|e| tracing::error!("the list of sites was not written: {e}"));
                if let Some(app) = removed.filter(|_| saved.is_ok()) {
                    app.remove_shortcuts();
                    let dir = self.paths.app_icons_dir();
                    let _ = std::fs::remove_file(icon_file(&dir, &app.id));
                    let _ = std::fs::remove_file(preview_file(&dir, &app.id));
                }
                self.show_web_apps(saved.is_err());
            }
        }
    }

    fn open_app(&self, id: &str) {
        let request = LaunchRequest { app: Some(id.to_string()), ..Default::default() };
        let _ = self.proxy.send_event(UserEvent::Open(request));
    }

    /// `site`: what the panel showed. The page can have gone somewhere else since then.
    fn install_app(&mut self, site: &str, name: &str) -> Option<String> {
        let tab = self.tabs.active().filter(|t| t.url == site && !is_new_tab(&t.url))?;
        // What the site's manifest said while the panel was open.
        let manifest = self.overlay.site_manifest.as_ref().filter(|(url, _)| url == site).map(|(_, found)| found);
        let start = manifest.and_then(|m| m.start_url.as_deref()).unwrap_or(site);
        let mut apps = WebApps::load(&self.paths);
        let app = apps.install(name, start, random_seed())?;
        let id = app.id.clone();
        if let Some(found) = manifest {
            app.theme_color = found.theme_color.clone();
            app.background_color = found.background_color.clone();
        }
        let icon = manifest
            .and_then(|m| m.icon.as_deref())
            .and_then(|png| self.write_icon_png(png, &id))
            .or_else(|| tab.favicon.clone().and_then(|key| self.write_app_icon(&key, &id)));
        match platform::create_site_shortcuts(&app.name, &format!("{ARGUMENT}{id}"), icon.as_deref()) {
            Ok(files) => app.shortcuts = files,
            Err(e) => {
                tracing::error!("no shortcut was made: {e}");
                return None;
            }
        }
        let made = app.clone();
        if let Err(e) = save_json(&self.paths.apps_file(), &apps) {
            tracing::error!("the list of sites was not written: {e}");
            made.remove_shortcuts();
            return None;
        }
        Some(id)
    }

    /// The icon of the site as the desktop wants it. Without one the shortcut has ours.
    fn write_app_icon(&self, key: &str, id: &str) -> Option<PathBuf> {
        let (mime, picture) = self.views.favicon(key)?;
        // A drawn (SVG) picture has no pixels for a shortcut.
        (mime == "image/png").then(|| self.write_icon_png(&picture, id)).flatten()
    }

    /// Writes both forms of the picture: the `.ico` for the shortcut and the `.png` for the bar
    /// and the taskbar button of the window.
    fn write_icon_png(&self, picture: &[u8], id: &str) -> Option<PathBuf> {
        let dir = self.paths.app_icons_dir();
        let file = icon_file(&dir, id);
        let preview = preview_file(&dir, id);
        let written = owner_only::create_dir(&dir).and_then(|()| {
            let ico = favicons::to_ico(picture)?;
            std::io::Write::write_all(&mut owner_only::create_file(&file)?, &ico)?;
            std::io::Write::write_all(&mut owner_only::create_file(&preview)?, picture)
        });
        written.inspect_err(|e| tracing::warn!("the site has no picture for its shortcut: {e}")).ok().map(|()| file)
    }
}

/// The window of the site `id`, if it is open.
pub fn window_of<'a>(windows: impl IntoIterator<Item = (&'a WindowId, &'a Browser)>, id: &str) -> Option<WindowId> {
    windows.into_iter().find(|(_, b)| b.app_id() == Some(id)).map(|(id, _)| *id)
}

/// Every installed site and what was made for it. For a factory reset, and before the browser is removed.
pub(super) fn forget_all(paths: &crate::config::Paths) {
    WebApps::load(paths).list.iter().for_each(WebApp::remove_shortcuts);
    let _ = std::fs::remove_file(paths.apps_file());
    let _ = std::fs::remove_dir_all(paths.app_icons_dir());
}
