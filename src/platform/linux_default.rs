//! The default browser of a Linux desktop: a list of the person (`mimeapps.list`) that names the entry of
//! a program for each kind of link and file. A package brings that entry. An AppImage or a loose program
//! has none, so it writes one of its own when the person asks for it here, and only then.

use std::ffi::{CString, c_char};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gtk::gio::{self, prelude::*};
use gtk::glib::{self, translate::FromGlibPtrFull};

use super::update::as_launched;
use crate::default_browser::{Standing, Way, desktop_entry, program_of_entry, xfce_helper};
use crate::ship_icon::ShipIcon;
use crate::{branding, startup};

/// The entry that the packages bring.
pub(super) const PACKAGED: &str = "gunwale.desktop";
const LINKS: [&str; 2] = ["x-scheme-handler/http", "x-scheme-handler/https"];
const FILES: [&str; 2] = ["text/html", "application/xhtml+xml"];
/// Plasma and XFCE keep the browser in a place of their own too, and this program knows where.
const SETTINGS_OF_THE_DESKTOP: &str = "xdg-settings";

unsafe extern "C" {
    /// Of GIO; its bindings leave out what only Unix has. Null when the file isn't an entry.
    fn g_desktop_app_info_new_from_filename(file: *const c_char) -> *mut gio::ffi::GAppInfo;
}

pub(super) fn own_entry() -> String {
    format!("{}.desktop", branding::APP_ID)
}

fn read_entry(file: &Path) -> Option<gio::AppInfo> {
    let file = CString::new(file.as_os_str().as_bytes()).ok()?;
    // SAFETY: a text that ends in zero, and what comes back is null or ours.
    unsafe {
        let entry = g_desktop_app_info_new_from_filename(file.as_ptr());
        (!entry.is_null()).then(|| gio::AppInfo::from_glib_full(entry))
    }
}

/// Whether an entry starts the program in the file `own`.
fn starts(entry: &gio::AppInfo, own: &Path) -> bool {
    entry.commandline().is_some_and(|command| is_command_of(&command.to_string_lossy(), own))
}

fn is_command_of(command: &str, own: &Path) -> bool {
    let named = program_of_entry(command);
    let found = named.and_then(|named| if named.is_absolute() { Some(named) } else { glib::find_program_in_path(named) });
    found.and_then(|path| path.canonicalize().ok()).is_some_and(|path| own.canonicalize().ok() == Some(path))
}

fn on_desktop(wanted: &str) -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|names| names.split(':').any(|name| name.eq_ignore_ascii_case(wanted)))
}

/// XFCE opens the links of most programs (`xdg-open`) with a helper: its own file for each browser, which
/// one that the person wrote in its settings has too. `id` is the name that it gives to the chosen one.
fn xfce_opens(id: &str, own: &Path) -> bool {
    let file = Path::new("xfce4/helpers").join(id);
    let dirs = std::iter::once(glib::user_data_dir()).chain(glib::system_data_dirs());
    let helper = dirs.map(|dir| dir.join(&file)).find(|file| file.is_file());
    let list = glib::KeyFile::new();
    helper.is_some_and(|helper| {
        list.load_from_file(helper, glib::KeyFileFlags::NONE).is_ok()
            && list
                .value("Desktop Entry", "X-XFCE-CommandsWithParameter")
                .is_ok_and(|command| is_command_of(&command, own))
    })
}

/// What `xdg-settings` answers, without its line end. `None`: it isn't there, or refused.
fn settings_of_the_desktop(arguments: &[&str]) -> Option<String> {
    let mut command = Command::new(SETTINGS_OF_THE_DESKTOP);
    let output = as_launched(&mut command).args(arguments).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The person has chosen this browser, and the entry that it wrote then names another place. GIO passes
/// over an entry whose program is gone, so it opens the next browser and doesn't tell.
fn was_moved(own: &Path) -> bool {
    let read = |file: PathBuf, group: &str, key: &str| {
        let list = glib::KeyFile::new();
        list.load_from_file(file, glib::KeyFileFlags::NONE).ok()?;
        list.string(group, key).ok()
    };
    let chosen = read(glib::user_config_dir().join("mimeapps.list"), "Default Applications", LINKS[0]);
    if chosen.is_none_or(|names| names.split(';').next() != Some(own_entry().as_str())) {
        return false;
    }
    let exec = read(glib::user_data_dir().join("applications").join(own_entry()), "Desktop Entry", "Exec");
    exec.and_then(|exec| program_of_entry(&exec)).is_none_or(|program| program != own)
}

fn standing(own: &Path) -> Standing {
    let opened_by = |kind: &str| gio::AppInfo::default_for_type(kind, false);
    let here = |kind: &&str| opened_by(kind).is_some_and(|entry| starts(&entry, own));
    let mut links = LINKS.iter().all(here);
    let xfce = on_desktop("XFCE");
    if links && (xfce || on_desktop("KDE")) {
        let chosen = settings_of_the_desktop(&["get", "default-web-browser"]);
        links = chosen.is_none_or(|id| if xfce { xfce_opens(&id, own) } else { [PACKAGED, &own_entry()].contains(&id.as_str()) });
    }
    Standing {
        links: Some(links),
        files: Some(FILES.iter().take(1).all(here)),
        way: if !links && was_moved(own) { Way::Repairs } else { Way::Sets },
    }
}

/// Whole or not at all: the desktop reads such a file at any time.
pub(super) fn write_whole(file: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let half = file.with_extension("new");
    std::fs::write(&half, bytes)?;
    std::fs::rename(&half, file)
}

fn own_icon(data: &Path) -> PathBuf {
    data.join("icons/hicolor/256x256/apps").join(format!("{}.png", branding::APP_ID))
}

/// The entry of this copy: the one of its package, or its own, written now with the place that it has now.
fn entry_of_this_copy(own: &Path) -> Result<gio::AppInfo, String> {
    let packaged = glib::system_data_dirs().into_iter().find_map(|dir| {
        read_entry(&dir.join("applications").join(PACKAGED)).filter(|entry| starts(entry, own))
    });
    if let Some(entry) = packaged {
        return Ok(entry);
    }
    let data = glib::user_data_dir();
    let icon = own_icon(&data);
    // One that is there may be another style that the person asked for.
    let has_icon = icon.exists() || write_whole(&icon, ShipIcon::Classic.png(256).unwrap_or_default()).is_ok();
    let file = data.join("applications").join(own_entry());
    write_whole(&file, desktop_entry(own, has_icon.then_some(icon.as_path())).as_bytes())
        .map_err(|e| format!("could not write the entry for the desktop: {e}"))?;
    read_entry(&file).ok_or_else(|| "the desktop can't read the entry".into())
}

fn choose(own: &Path) -> Result<(), String> {
    let entry = entry_of_this_copy(own)?;
    let xfce = on_desktop("XFCE");
    if xfce && entry.id().is_some_and(|id| id == own_entry()) {
        // `xdg-settings` would write one too, but not again for a copy that was moved.
        let data = glib::user_data_dir();
        let icon = own_icon(&data);
        let helper = xfce_helper(own, icon.exists().then_some(&icon)).ok_or("XFCE can't open a program with this name")?;
        write_whole(&data.join("xfce4/helpers").join(own_entry()), helper.as_bytes())
            .map_err(|e| format!("could not write the entry for XFCE: {e}"))?;
    }
    for kind in LINKS.iter().chain(&FILES) {
        entry.set_as_default_for_type(kind).map_err(|e| format!("could not change what opens {kind}: {e}"))?;
    }
    if (xfce || on_desktop("KDE")) && let Some(id) = entry.id() {
        let _ = settings_of_the_desktop(&["set", "default-web-browser", &id]);
    }
    Ok(())
}

/// On a thread for the moment that it takes: files are read, and other programs asked.
fn aside(work: impl FnOnce(&Path) + Send + 'static) {
    let started = std::thread::Builder::new().name("default-browser".into()).spawn(move || match startup::program() {
        Ok(own) => work(&own),
        Err(e) => tracing::warn!("could not find the file of this program: {e}"),
    });
    if let Err(e) = started {
        tracing::warn!("could not ask for the default browser: {e}");
    }
}

pub fn default_browser(done: impl FnOnce(Standing) + Send + 'static) {
    aside(|own| done(standing(own)));
}

pub fn make_default_browser(done: impl FnOnce(bool) + Send + 'static) {
    aside(|own| {
        let changed = choose(own).inspect_err(|e| tracing::warn!("{e}")).is_ok();
        done(changed);
    });
}
