//! What Windows shows of an installed site ([`crate::webapps`]): the shortcuts that open it, one on the
//! desktop and one in the Start menu, and the button of its window in the taskbar. And the icon of those
//! that open the browser itself.
//!
//! The window of a site and its shortcuts have the same name for Windows (`AppUserModelID`), and no other
//! window has it. So the site gets a button of its own there, which can be pinned, and a pinned shortcut
//! becomes the button of the window.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use tao::dpi::PhysicalSize;
use tao::platform::windows::{IconExtWindows, WindowExtWindows};
use tao::window::{Icon, Window};
use windows::Win32::Foundation::{HANDLE, HWND, PROPERTYKEY};
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_AppUserModel_ID, PKEY_AppUserModel_RelaunchCommand, PKEY_AppUserModel_RelaunchDisplayNameResource,
    PKEY_AppUserModel_RelaunchIconResource,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantToStringAlloc};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM, STGM_READ, STGM_READWRITE,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::PropertiesSystem::{IPropertyStore, SHGetPropertyStoreForWindow};
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_PublicDesktop, FOLDERID_RoamingAppData,
    IShellLinkW, KF_FLAG_DEFAULT, SHCNE_UPDATEITEM, SHCNF_PATHW, SHChangeNotify, SHGetKnownFolderPath, SHStrDupW,
    ShellLink,
};
use windows::core::{GUID, HSTRING, Interface, PWSTR};

use crate::branding;
use crate::downloads::unique_path;
use crate::owner_only;
use crate::ship_icon::{ShipIcon, Shortcuts};

/// Whether sites can be installed. The program of a package has no path that a shortcut could name.
pub const SITE_SHORTCUTS: bool = !branding::FROM_STORE;

/// How Windows knows an installed site.
#[derive(Debug, Clone, Copy)]
pub struct SiteLook<'a> {
    /// See [`crate::webapps::system_id`].
    pub id: &'a str,
    pub name: &'a str,
    /// What starts this program with it.
    pub argument: &'a str,
    /// An icon file. `None`: the icon of the browser.
    pub icon: Option<&'a Path>,
}

/// Files that start this program with the site. A file that is there already is never replaced. An
/// error when there is no place for any.
pub fn create_site_shortcuts(site: SiteLook) -> io::Result<Vec<PathBuf>> {
    let program = std::env::current_exe()?;
    let mut made = Vec::new();
    let mut error = None;
    for folder in [&FOLDERID_Desktop, &FOLDERID_Programs] {
        match folder_path(folder).and_then(|dir| write_shortcut(&dir, &program, site)) {
            Ok(file) => made.push(file),
            Err(e) => error = Some(e),
        }
    }
    match error {
        Some(e) if made.is_empty() => Err(e),
        Some(e) => {
            tracing::warn!("only one shortcut was made: {e}");
            Ok(made)
        }
        None => Ok(made),
    }
}

/// Whether the shortcuts of this program can have another icon. The tile of a package can't.
pub const ICON_SHORTCUTS: bool = !branding::FROM_STORE;

/// Gives the shortcuts that open this program, and nothing with it, the icon `ship`: on the desktop, in the
/// Start menu and on the taskbar. Classic is what the installer wrote. `data` is the folder of the profile,
/// which keeps the file. Shortcuts of sites and of other copies stay as they are.
pub fn set_shortcut_icons(data: &Path, ship: ShipIcon) -> io::Result<Shortcuts> {
    let program = std::env::current_exe()?;
    let folder = data.join("icons");
    let icon = if ship == ShipIcon::Classic {
        Some(program.with_file_name("gunwale.ico")).filter(|file| file.exists()).unwrap_or_else(|| program.clone())
    } else {
        // Windows remembers a picture by the name of its file: another picture has another name.
        let file = folder.join(format!("{}.ico", ship.id()));
        owner_only::create_dir(&folder)?;
        std::fs::write(&file, ship.ico())?;
        file
    };
    let mut done = Shortcuts::default();
    for link in own_shortcuts(&program) {
        match set_icon(&link, &icon) {
            Ok(()) => done.changed += 1,
            Err(e) => {
                tracing::warn!("a shortcut keeps its icon: {e}");
                done.refused += 1;
            }
        }
    }
    // Nothing names the files of the styles before any more, unless a shortcut could not be changed.
    if done.refused == 0 {
        for file in std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|file| file.path()) {
            if file != icon {
                let _ = std::fs::remove_file(file);
            }
        }
    }
    Ok(done)
}

fn own_shortcuts(program: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> =
        [&FOLDERID_Desktop, &FOLDERID_PublicDesktop].into_iter().filter_map(|folder| folder_path(folder).ok()).collect();
    for menu in [&FOLDERID_Programs, &FOLDERID_CommonPrograms].into_iter().filter_map(|folder| folder_path(folder).ok()) {
        folders.extend([menu.join(branding::APP_NAME), menu]);
    }
    if let Ok(roaming) = folder_path(&FOLDERID_RoamingAppData) {
        folders.push(roaming.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"));
    }
    let files = folders.iter().flat_map(|folder| std::fs::read_dir(folder).into_iter().flatten().flatten());
    let links = files.map(|file| file.path()).filter(|file| file.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")));
    links.filter(|link| opens_only(link, program)).collect()
}

fn read_shortcut(file: &Path, mode: STGM) -> windows::core::Result<IShellLinkW> {
    // SAFETY: COM is initialized on the thread of the windows; the text lives until the call ends.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?.Load(&HSTRING::from(file), mode)?;
        Ok(link)
    }
}

/// `file` starts `program` without a word after it.
fn opens_only(file: &Path, program: &Path) -> bool {
    let Ok(link) = read_shortcut(file, STGM_READ) else { return false };
    let (mut path, mut arguments) = ([0u16; 1024], [0u16; 1024]);
    // SAFETY: the calls are told how long the buffers are.
    let read = unsafe { link.GetPath(&mut path, std::ptr::null_mut(), 0).and_then(|()| link.GetArguments(&mut arguments)) };
    let target = String::from_utf16_lossy(path.split(|&c| c == 0).next().unwrap_or_default());
    let own = program.to_string_lossy();
    read.is_ok() && arguments[0] == 0 && target.to_lowercase() == own.trim_start_matches(r"\\?\").to_lowercase()
}

fn set_icon(file: &Path, icon: &Path) -> windows::core::Result<()> {
    let link = read_shortcut(file, STGM_READWRITE)?;
    let name = HSTRING::from(file);
    // SAFETY: every text lives until the call ends.
    unsafe {
        link.SetIconLocation(&HSTRING::from(icon), 0)?;
        link.cast::<IPersistFile>()?.Save(&name, true)?;
        SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, Some(name.as_ptr().cast()), None);
    }
    Ok(())
}

fn folder_path(folder: &GUID) -> io::Result<PathBuf> {
    // SAFETY: the text belongs to us and is freed once it was copied.
    unsafe {
        let raw = SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None::<HANDLE>)?;
        let path = raw.to_hstring();
        CoTaskMemFree(Some(raw.0.cast()));
        Ok(PathBuf::from(path.to_os_string()))
    }
}

fn write_shortcut(dir: &Path, program: &Path, site: SiteLook) -> io::Result<PathBuf> {
    let file = unique_path(dir, &format!("{}.lnk", site.name.replace(['/', '\\'], "-")), Path::exists, &HashSet::new());
    // SAFETY: COM is initialized on the thread of the windows; every text lives until the call ends.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(program))?;
        link.SetArguments(&HSTRING::from(site.argument))?;
        link.SetDescription(&HSTRING::from(site.name))?;
        link.SetIconLocation(&HSTRING::from(site.icon.unwrap_or(program)), 0)?;
        let store = link.cast::<IPropertyStore>()?;
        set_text(&store, &PKEY_AppUserModel_ID, site.id)?;
        store.Commit()?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(file.as_path()), true)?;
    }
    Ok(file)
}

/// Shortcuts from before the site had its name for Windows get it.
pub fn name_site_shortcuts(files: &[PathBuf], site: SiteLook) {
    for file in files.iter().filter(|f| f.is_file()) {
        if let Err(e) = name_shortcut(file, site) {
            tracing::warn!("a shortcut has no button of its own in the taskbar: {e}");
        }
    }
}

/// False when nothing had to change.
fn name_shortcut(file: &Path, site: SiteLook) -> io::Result<bool> {
    // SAFETY: COM is initialized on the thread of the windows; every text lives until the call ends, and
    // the buffer is as long as the call is told.
    unsafe {
        let link = read_shortcut(file, STGM_READWRITE)?;
        let store = link.cast::<IPropertyStore>()?;
        if get_text(&store, &PKEY_AppUserModel_ID).as_deref() == Some(site.id) {
            return Ok(false);
        }
        let (mut argument, mut target) = ([0u16; 1024], [0u16; 1024]);
        link.GetArguments(&mut argument)?;
        link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
        let program = std::env::current_exe()?;
        if text_of(&argument) != site.argument || !text_of(&target).eq_ignore_ascii_case(&program.to_string_lossy()) {
            return Ok(false); // somebody made another one of it
        }
        set_text(&store, &PKEY_AppUserModel_ID, site.id)?;
        store.Commit()?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(file), true)?;
    }
    Ok(true)
}

/// The window of a site gets a button of its own in the taskbar, with the picture of the site. Pinned
/// there, it starts the site again.
pub fn dress_site_window(window: &Window, site: SiteLook) {
    if let Some(file) = site.icon {
        let of_size = |size: f64| {
            let edge = (size * window.scale_factor()).round() as u32;
            Icon::from_path(file, Some(PhysicalSize::new(edge, edge)))
                .inspect_err(|e| tracing::warn!("the window has no picture of its site: {e}"))
                .ok()
        };
        if let (Some(small), Some(large)) = (of_size(16.0), of_size(32.0)) {
            window.set_window_icon(Some(small));
            window.set_taskbar_icon(Some(large));
        }
    }
    if let Err(e) = name_window(HWND(window.hwnd() as _), site) {
        tracing::warn!("the window of a site shares the button of the browser: {e}");
    }
}

fn name_window(window: HWND, site: SiteLook) -> io::Result<()> {
    let program = std::env::current_exe()?;
    let command = format!("\"{}\" {}", program.display(), site.argument);
    let icon = format!("{},0", site.icon.unwrap_or(&program).display());
    // SAFETY: a window of this thread; every text lives until the call ends, which copies it.
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(window)?;
        // Windows reads them when it hears of the name, so that comes last.
        set_text(&store, &PKEY_AppUserModel_RelaunchCommand, &command)?;
        set_text(&store, &PKEY_AppUserModel_RelaunchDisplayNameResource, site.name)?;
        set_text(&store, &PKEY_AppUserModel_RelaunchIconResource, &icon)?;
        set_text(&store, &PKEY_AppUserModel_ID, site.id)?;
    }
    Ok(())
}

/// Before the window closes: Windows would keep what [`dress_site_window`] told it.
pub fn undress_site_window(window: &Window) {
    // SAFETY: a window of this thread that still exists.
    let store = unsafe { SHGetPropertyStoreForWindow::<IPropertyStore>(HWND(window.hwnd() as _)) };
    let Ok(store) = store else { return };
    for key in [
        &PKEY_AppUserModel_RelaunchCommand,
        &PKEY_AppUserModel_RelaunchDisplayNameResource,
        &PKEY_AppUserModel_RelaunchIconResource,
        &PKEY_AppUserModel_ID,
    ] {
        // SAFETY: an empty value takes the property away.
        let _ = unsafe { store.SetValue(key, &PROPVARIANT::default()) };
    }
}

/// # Safety
/// COM is initialized on this thread.
unsafe fn set_text(store: &IPropertyStore, key: &PROPERTYKEY, text: &str) -> windows::core::Result<()> {
    let mut value = PROPVARIANT::default();
    // SAFETY: the copy is of the kind that the value frees when it goes.
    unsafe {
        let copy = SHStrDupW(&HSTRING::from(text))?;
        let inner = &mut *value.Anonymous.Anonymous;
        inner.Anonymous.pwszVal = copy;
        inner.vt = VT_LPWSTR;
        store.SetValue(key, &value)
    }
}

/// # Safety
/// COM is initialized on this thread.
unsafe fn get_text(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    // SAFETY: the text belongs to us and is freed once it was copied.
    unsafe {
        let value = store.GetValue(key).ok()?;
        if value.is_empty() {
            return None;
        }
        let raw: PWSTR = PropVariantToStringAlloc(&value).ok()?;
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        text
    }
}

/// What a call wrote into a buffer.
fn text_of(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

    use super::*;

    #[test]
    fn a_shortcut_starts_the_program_with_the_site() {
        // SAFETY: once for the thread of this test, which ends with it.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().unwrap();
        let dir = std::env::temp_dir().join(format!("shortcuts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let program = std::env::current_exe().unwrap();
        let site = SiteLook { id: "Test.Site.ab", name: "Correio: Ação/x", argument: "--app=00000000000000ab", icon: None };
        let make = || write_shortcut(&dir, &program, site).unwrap();
        let (first, second) = (make(), make());
        assert!(first != second && first.exists() && second.exists(), "no file is replaced");
        assert_eq!(first.parent(), Some(dir.as_path()));

        assert_eq!(read(&first), ("--app=00000000000000ab".into(), Some("Test.Site.ab".into())));

        // The browser's own shortcut gets another icon, and that of a site keeps its own.
        let own = write_shortcut(&dir, &program, SiteLook { id: "", name: "Browser", argument: "", icon: None }).unwrap();
        assert!(opens_only(&own, &program) && !opens_only(&first, &program) && !opens_only(&own, &dir.join("other.exe")));
        let icon = dir.join("forest.ico");
        set_icon(&own, &icon).unwrap();
        let (mut text, mut index) = ([0u16; 260], 7);
        // SAFETY: the buffer is as long as the call is told.
        unsafe { read_shortcut(&own, STGM_READ).unwrap().GetIconLocation(&mut text, &mut index).unwrap() };
        assert_eq!((String::from_utf16_lossy(&text).trim_end_matches('\0'), index), (&*icon.to_string_lossy(), 0));
        assert!(opens_only(&own, &program), "it still opens the same");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Its argument and its name for Windows.
    fn read(file: &Path) -> (String, Option<String>) {
        // SAFETY: the buffer is as long as the call is told.
        unsafe {
            let link = read_shortcut(file, STGM_READ).unwrap();
            let mut argument = [0u16; 260];
            link.GetArguments(&mut argument).unwrap();
            (text_of(&argument), get_text(&link.cast().unwrap(), &PKEY_AppUserModel_ID))
        }
    }

    #[test]
    fn an_older_shortcut_gets_the_name_of_the_site() {
        // SAFETY: once for the thread of this test, which ends with it.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let program = std::env::current_exe().unwrap();
        let site = SiteLook { id: "Test.Site.ab", name: "Mail", argument: "--app=00000000000000ab", icon: None };
        let older = write_shortcut(dir.path(), &program, SiteLook { id: "", ..site }).unwrap();
        assert_ne!(read(&older).1.as_deref(), Some(site.id));
        assert!(name_shortcut(&older, site).unwrap());
        assert_eq!(read(&older), (site.argument.into(), Some(site.id.into())));
        assert!(!name_shortcut(&older, site).unwrap(), "nothing is left to do");

        let other = write_shortcut(dir.path(), &program, SiteLook { id: "", argument: "--private", ..site }).unwrap();
        assert!(!name_shortcut(&other, site).unwrap(), "one that the person changed stays");
        let elsewhere = dir.path().join("other.exe");
        std::fs::write(&elsewhere, "x").unwrap();
        let other = write_shortcut(dir.path(), &elsewhere, SiteLook { id: "", ..site }).unwrap();
        assert!(!name_shortcut(&other, site).unwrap(), "and one that starts another program");
        let gone = dir.path().join("gone.lnk");
        name_site_shortcuts(std::slice::from_ref(&gone), site);
        assert!(!gone.exists(), "one that the person removed doesn't come back");
    }
}
