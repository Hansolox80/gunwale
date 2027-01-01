//! Installed sites: the panel that adds and removes them, and what is different in their windows.

use std::path::{Path, PathBuf};

use serde_json::json;
use tao::window::WindowId;

use super::overlay::PanelKind;
use super::{Browser, UserEvent, is_new_tab, random_seed};
use crate::config::{Appearance, save_json};
use crate::ipc::WebAppAct;
use crate::launch::LaunchRequest;
use crate::tabs::{TabId, TabState};
use crate::platform::SiteLook;
use crate::webapps::{ARGUMENT, WebApp, WebApps, can_install, icon_file, system_id};
use crate::{favicons, i18n, navigation, owner_only, platform};

const PANEL_WIDTH: f64 = 340.0;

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
        self.config.appearance.of_window(self.app.is_some(), self.is_private())
    }

    /// What the bar of the window says.
    pub(super) fn app_state(&self) -> Option<serde_json::Value> {
        let app = self.app.as_ref()?;
        let page = self.tabs.active().filter(|t| !self.tab_errors.contains_key(&t.id));
        // Its bar has no room for more than one name.
        let name = match &self.profile {
            Some(profile) => format!("{} — {profile}", app.name),
            None => app.name.clone(),
        };
        Some(json!({ "name": name, "address": page.and_then(|t| app.stranger(&t.url)) }))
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

    /// The window has the picture of the site and a button of its own in the taskbar. Shortcuts from
    /// before that belong to the same button from now on.
    pub(super) fn dress_app(&self) {
        let Some(app) = self.app.as_ref().filter(|_| platform::SITE_SHORTCUTS) else { return };
        let icon = icon_file(&self.paths.app_icons_dir(), &app.id);
        with_look(app, Some(&*icon).filter(|f| f.is_file()), |look| {
            platform::dress_site_window(&self.views.window, look);
            platform::name_site_shortcuts(&app.shortcuts, look);
        });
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
        let apps = WebApps::load(&self.paths);
        let items: Vec<_> = apps
            .list
            .iter()
            .map(|a| json!({ "id": a.id, "name": a.name, "host": navigation::host_of(&a.url) }))
            .collect();
        let page = self.tabs.active().filter(|t| can_install(&t.url) && !self.tab_errors.contains_key(&t.id));
        let content = json!({
            "panel": "webApps",
            "items": items,
            "site": page.map(|t| t.url.as_str()),
            "host": page.and_then(|t| navigation::host_of(&t.url)),
            "title": page.map(|t| crate::workspaces::clean_name(&t.title)),
            "limit": crate::workspaces::NAME_LIMIT,
            "failed": failed,
        });
        let anchor = self.top_right_anchor(PANEL_WIDTH);
        self.show_panel(PanelKind::WebApps, anchor, content);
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
                    let _ = std::fs::remove_file(icon_file(&self.paths.app_icons_dir(), &app.id));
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
        let icon = tab.favicon.clone();
        let mut apps = WebApps::load(&self.paths);
        let app = apps.install(name, site, random_seed())?;
        let id = app.id.clone();
        let icon = icon.and_then(|key| self.write_app_icon(&key, &id));
        match with_look(app, icon.as_deref(), platform::create_site_shortcuts) {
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
        let (_, picture) = self.views.favicon(key)?;
        let dir = self.paths.app_icons_dir();
        let file = icon_file(&dir, id);
        let written = owner_only::create_dir(&dir).and_then(|()| {
            std::io::Write::write_all(&mut owner_only::create_file(&file)?, &favicons::to_ico(&picture)?)
        });
        written.inspect_err(|e| tracing::warn!("the site has no picture for its shortcut: {e}")).ok().map(|()| file)
    }
}

/// `app` as the system knows it.
fn with_look<T>(app: &WebApp, icon: Option<&Path>, show: impl FnOnce(SiteLook) -> T) -> T {
    let profile = crate::profiles::argument().map(|argument| format!("{argument} ")).unwrap_or_default();
    let (id, argument) = (system_id(&app.id), format!("{profile}{ARGUMENT}{}", app.id));
    show(SiteLook { id: &id, name: &app.name, argument: &argument, icon })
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
