//! The menu bar of macOS. The system takes the keys of copy, paste, undo, hide, minimize and quit from
//! it. Without one they do nothing, in pages neither: `wry` leaves the Command keys of its views to it.

use std::cell::RefCell;
use std::sync::Arc;

use muda::accelerator::{Accelerator, Code, Modifiers};
use muda::{Menu, MenuEvent, MenuItem, PredefinedMenuItem as Item, Submenu};

use super::MenuChoice;
use crate::branding;

const ABOUT: &str = "about";
const SETTINGS: &str = "settings";
const QUIT: &str = "quit";

thread_local! {
    /// A menu bar that is dropped goes from the screen.
    static SHOWN: RefCell<Option<Menu>> = const { RefCell::new(None) };
}

/// `chosen` gets what the system doesn't do by itself.
pub fn on_menu(chosen: impl Fn(MenuChoice) + Send + Sync + 'static) {
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| match event.id.as_ref() {
        ABOUT => chosen(MenuChoice::About),
        SETTINGS => chosen(MenuChoice::Settings),
        QUIT => chosen(MenuChoice::Quit),
        _ => {}
    })));
}

/// Show the menu bar, with the words that `text` gives for the keys of the language files.
pub fn set_menu_bar(text: &dyn Fn(&str) -> String) {
    match build(text) {
        Ok(menu) => {
            menu.init_for_nsapp();
            SHOWN.replace(Some(menu));
        }
        Err(e) => tracing::error!("no menu bar: {e}"),
    }
}

fn build(text: &dyn Fn(&str) -> String) -> muda::Result<Menu> {
    let line = Item::separator;
    // The keys of the settings can be changed, so they are not written there.
    let own = |id: &str, key: &str, keys| MenuItem::with_id(id, text(key), true, keys);
    let app = Submenu::with_items(
        branding::APP_NAME,
        true,
        &[
            &own(ABOUT, "menuBar.about", None),
            &line(),
            &own(SETTINGS, "menuBar.settings", None),
            &line(),
            &Item::hide(Some(&text("menuBar.hide"))),
            &Item::hide_others(Some(&text("menuBar.hideOthers"))),
            &Item::show_all(Some(&text("menuBar.showAll"))),
            &line(),
            &own(QUIT, "menuBar.quit", Some(Accelerator::new(Modifiers::META, Code::KeyQ))),
        ],
    )?;
    let edit = Submenu::with_items(
        text("menuBar.edit"),
        true,
        &[
            &Item::undo(Some(&text("contextMenu.undo"))),
            &Item::redo(Some(&text("menuBar.redo"))),
            &line(),
            &Item::cut(Some(&text("contextMenu.cut"))),
            &Item::copy(Some(&text("contextMenu.copy"))),
            &Item::paste(Some(&text("contextMenu.paste"))),
            &Item::paste_and_match_style(Some(&text("menuBar.pasteText"))),
            &Item::select_all(Some(&text("contextMenu.selectAll"))),
        ],
    )?;
    let window = Submenu::with_items(
        text("menuBar.window"),
        true,
        &[
            &Item::minimize(Some(&text("chrome.minimize"))),
            &line(),
            &Item::bring_all_to_front(Some(&text("menuBar.bringToFront"))),
        ],
    )?;
    let menu = Menu::with_items(&[&app, &edit, &window])?;
    window.set_as_windows_menu_for_nsapp();
    Ok(menu)
}
