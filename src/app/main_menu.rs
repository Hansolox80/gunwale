//! The menu of the button with three lines: what it lists, and what its rows do.
//!
//! It is built when it opens and dropped with its panel: nothing of it stays. Bookmarks are listed only
//! when the person opens their row, from the list that the bar and the star already keep.

use serde_json::{Value, json};

use super::overlay::{CONTEXT_MENU_WIDTH, MAIN_MENU, PanelKind};
use super::{Browser, is_web};
use crate::i18n;
use crate::ipc::Shortcut;
use crate::keys;
use crate::platform;

/// What decides which rows there are.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Ctx {
    /// A normal window: a private one keeps no lists of its own.
    pub normal: bool,
    /// The tab in front shows a page (not the New Tab page).
    pub has_page: bool,
    /// And that page is a website.
    pub web: bool,
    /// How large the page is drawn, in percent.
    pub zoom: u32,
    pub time_machine: bool,
    pub extensions: bool,
    pub profiles: bool,
    pub install_sites: bool,
}

/// The rows of the menu. `t` gives a text, `keys` the keys of a command (empty when it has none).
pub(super) fn items(ctx: Ctx, t: impl Fn(&str) -> String, keys: impl Fn(Shortcut) -> String) -> Vec<Value> {
    // A row that does what the keys of `command` do.
    let row = |label: &str, icon: &str, command: Shortcut| {
        json!({
            "label": t(label), "icon": icon, "action": "command", "value": command.name(),
            "shortcut": keys(command),
        })
    };
    let off = |mut row: Value, disabled: bool| {
        row["disabled"] = json!(disabled);
        row
    };
    let separator = || json!({ "type": "separator" });

    let mut items = vec![json!({
        "type": "actions",
        "items": [
            row("chrome.newTab", "plus", Shortcut::NewTab),
            row("chrome.newWindow", "window", Shortcut::NewWindow),
            row("mainMenu.privateWindow", "private", Shortcut::NewPrivateWindow),
        ],
    })];
    items.push(separator());
    if ctx.normal {
        items.push(json!({
            "label": t("pages.bookmarks"), "icon": "ribbon", "action": "mainBookmarks", "drill": true,
            "shortcut": keys(Shortcut::OpenBookmarks),
        }));
        items.push(row("pages.history", "clock", Shortcut::OpenHistory));
    }
    items.push(row("pages.downloads", "download", Shortcut::OpenDownloads));
    if ctx.normal {
        if ctx.extensions {
            items.push(json!({ "label": t("chrome.extensions"), "icon": "puzzle", "action": "openExtensions" }));
        }
        if ctx.time_machine {
            items.push(row("chrome.timeMachine", "rewind", Shortcut::OpenTimeMachine));
        }
        items.push(row("pages.passwords", "key", Shortcut::OpenPasswords));
    }
    items.push(row("pages.settings", "settings", Shortcut::OpenSettings));
    items.push(separator());
    items.push(json!({
        "type": "zoom",
        "label": t("mainMenu.zoom"),
        "value": format!("{}%", ctx.zoom),
        "disabled": !ctx.has_page,
        "out": t("settings.shortcuts.zoomOut"),
        "in": t("settings.shortcuts.zoomIn"),
        "reset": t("settings.shortcuts.zoomReset"),
        "full": t("settings.shortcuts.fullscreen"),
    }));
    items.push(off(row("contextMenu.print", "print", Shortcut::Print), !ctx.has_page));
    items.push(off(row("settings.shortcuts.find", "search", Shortcut::Find), !ctx.has_page));
    items.push(off(
        json!({ "label": t("contextMenu.savePageAs"), "icon": "save", "action": "savePageAs" }),
        !ctx.web,
    ));
    items.push(off(row("chrome.capture", "photo", Shortcut::CapturePage), !ctx.web));
    items.push(separator());
    if ctx.normal {
        items.push(row("contextMenu.workspaces", "tabs", Shortcut::OpenWorkspaces));
        if ctx.profiles {
            items.push(row("contextMenu.profiles", "person", Shortcut::OpenProfiles));
        }
        if ctx.install_sites {
            items.push(off(json!({ "label": t("contextMenu.webApps"), "icon": "external", "action": "webApps" }), !ctx.web));
        }
        items.push(row("pages.stats", "chart", Shortcut::OpenStats));
    }
    items.push(json!({ "label": t("about.title"), "icon": "info", "action": "openAbout" }));
    items
}

impl Browser {
    fn main_menu_context(&self) -> Ctx {
        let tab = self.tabs.active();
        let has_page = tab.is_some_and(|t| self.views.has_view(t.id));
        Ctx {
            normal: self.is_normal(),
            has_page,
            web: has_page && tab.is_some_and(|t| is_web(&t.url)),
            zoom: tab.map_or(100, |t| (t.zoom * 100.0).round() as u32),
            time_machine: self.config.time_machine.enabled,
            extensions: platform::EXTENSIONS,
            profiles: platform::has_profiles(),
            install_sites: platform::SITE_SHORTCUTS,
        }
    }

    /// The menu under its button, whose right and lower edges are `right` and `bottom`. Asked for again
    /// while it is open, or right after the click that closed it, it stays closed.
    pub(super) fn show_main_menu(&mut self, right: f64, bottom: f64, keyboard: bool, from_button: bool) {
        if self.app.is_some() || self.layout().fullscreen {
            return;
        }
        if self.overlay.panel == Some(PanelKind::ContextMenu) && self.overlay.in_main_menu {
            self.hide_overlay();
            self.focus_active();
            return;
        }
        if self.menu_closed_now(MAIN_MENU) {
            return;
        }
        self.overlay.menu_at = (right, bottom);
        self.overlay.menu_keyboard = keyboard;
        self.overlay.return_to_button = keyboard && from_button;
        self.fill_main_menu();
    }

    /// Also in place of the list of bookmarks that one of its rows opened.
    pub(super) fn fill_main_menu(&mut self) {
        let lang = self.config.language.clone();
        let rows = items(self.main_menu_context(), |key| i18n::t(&lang, key), |command| keys::label(command, &lang));
        let (right, bottom) = self.overlay.menu_at;
        let focus = self.overlay.menu_keyboard;
        self.show_menu(right - CONTEXT_MENU_WIDTH, bottom, json!({ "items": rows, "focusFirst": focus }));
        self.overlay.bar_menu = MAIN_MENU;
        self.overlay.in_main_menu = true;
        self.chrome_dirty = true;
    }

    /// The new size of the page, for the row of the menu that shows it. The menu stays open.
    pub(super) fn menu_zoom(&mut self, step: i8) {
        self.zoom_active(step);
        if !self.overlay.in_main_menu {
            return;
        }
        let percent = self.tabs.active().map_or(100, |t| (t.zoom * 100.0).round() as u32);
        self.views.eval_overlay(&format!("window.ov && window.ov.menuZoom(\"{percent}%\");"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx {
        Ctx {
            normal: true,
            has_page: true,
            web: true,
            zoom: 110,
            time_machine: false,
            extensions: true,
            profiles: true,
            install_sites: true,
        }
    }

    fn labels(items: &[Value]) -> Vec<String> {
        items
            .iter()
            .flat_map(|item| match item["type"].as_str() {
                Some("actions") => item["items"].as_array().cloned().unwrap_or_default(),
                Some("separator") => Vec::new(),
                _ => vec![item.clone()],
            })
            .filter_map(|item| item["label"].as_str().map(str::to_string))
            .collect()
    }

    fn build(ctx: Ctx) -> Vec<Value> {
        items(ctx, |key| key.to_string(), |_| String::new())
    }

    #[test]
    fn a_normal_window_reaches_every_list_and_the_settings() {
        let labels = labels(&build(ctx()));
        for wanted in [
            "chrome.newTab",
            "chrome.newWindow",
            "mainMenu.privateWindow",
            "pages.bookmarks",
            "pages.history",
            "pages.downloads",
            "chrome.extensions",
            "pages.settings",
            "mainMenu.zoom",
            "contextMenu.print",
            "settings.shortcuts.find",
        ] {
            assert!(labels.iter().any(|l| l == wanted), "{wanted} is missing: {labels:?}");
        }
        assert!(!labels.iter().any(|l| l == "chrome.timeMachine"), "off, it has no row");
    }

    #[test]
    fn the_time_machine_has_a_row_only_while_it_is_on() {
        let on = labels(&build(Ctx { time_machine: true, ..ctx() }));
        assert!(on.iter().any(|l| l == "chrome.timeMachine"));
    }

    #[test]
    fn a_private_window_lists_nothing_that_it_does_not_keep() {
        let labels = labels(&build(Ctx { normal: false, time_machine: true, ..ctx() }));
        for hidden in [
            "pages.bookmarks",
            "pages.history",
            "chrome.extensions",
            "chrome.timeMachine",
            "pages.passwords",
            "pages.stats",
            "contextMenu.workspaces",
            "contextMenu.profiles",
            "contextMenu.webApps",
        ] {
            assert!(!labels.iter().any(|l| l == hidden), "{hidden} is in a private window: {labels:?}");
        }
        assert!(labels.iter().any(|l| l == "pages.settings") && labels.iter().any(|l| l == "pages.downloads"));
    }

    #[test]
    fn a_new_tab_page_has_nothing_to_print_find_or_zoom() {
        let items = build(Ctx { has_page: false, web: false, ..ctx() });
        for item in &items {
            let label = item["label"].as_str().unwrap_or_default();
            if ["mainMenu.zoom", "contextMenu.print", "settings.shortcuts.find", "contextMenu.savePageAs"].contains(&label) {
                assert_eq!(item["disabled"], true, "{label}");
            }
        }
    }

    #[test]
    fn the_keys_shown_are_the_ones_of_the_person() {
        let items = items(ctx(), |key| key.to_string(), |command| format!("<{}>", command.name()));
        let settings = items.iter().find(|i| i["label"] == "pages.settings").unwrap();
        assert_eq!(settings["shortcut"], "<open-settings>");
        assert_eq!(items[0]["items"][2]["shortcut"], "<new-private-window>");
    }

    #[test]
    fn every_command_of_the_menu_is_one_that_the_keys_know() {
        let mut ctx = ctx();
        ctx.time_machine = true;
        let items = build(ctx);
        let rows = items.iter().flat_map(|i| i["items"].as_array().cloned().unwrap_or_else(|| vec![i.clone()]));
        for row in rows.filter(|row| row["action"] == "command") {
            let name = row["value"].as_str().unwrap();
            assert!(Shortcut::named(name).is_some(), "{name}");
        }
    }
}
