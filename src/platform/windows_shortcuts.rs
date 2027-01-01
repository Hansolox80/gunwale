//! Shortcuts that open an installed site ([`crate::webapps`]): one on the desktop, one in the Start menu.
//! And the icon of those that open the browser itself.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile, STGM, STGM_READ, STGM_READWRITE};
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_PublicDesktop, FOLDERID_RoamingAppData,
    IShellLinkW, KF_FLAG_DEFAULT, SHCNE_UPDATEITEM, SHCNF_PATHW, SHChangeNotify, SHGetKnownFolderPath, ShellLink,
};
use windows::core::{GUID, HSTRING, Interface};

use crate::branding;
use crate::downloads::unique_path;
use crate::owner_only;
use crate::ship_icon::{ShipIcon, Shortcuts};

/// Whether sites can be installed. The program of a package has no path that a shortcut could name.
pub const SITE_SHORTCUTS: bool = !branding::FROM_STORE;

/// Files that start this program with `argument`. A file that is there already is never replaced. An
/// error when there is no place for any.
pub fn create_site_shortcuts(name: &str, argument: &str, icon: Option<&Path>) -> io::Result<Vec<PathBuf>> {
    let program = std::env::current_exe()?;
    let mut made = Vec::new();
    let mut error = None;
    for folder in [&FOLDERID_Desktop, &FOLDERID_Programs] {
        match folder_path(folder).and_then(|dir| write_shortcut(&dir, name, &program, argument, icon)) {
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

fn write_shortcut(dir: &Path, name: &str, program: &Path, argument: &str, icon: Option<&Path>) -> io::Result<PathBuf> {
    let file = unique_path(dir, &format!("{}.lnk", name.replace(['/', '\\'], "-")), Path::exists, &HashSet::new());
    // SAFETY: COM is initialized on the thread of the windows; every text lives until the call ends.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(program))?;
        link.SetArguments(&HSTRING::from(argument))?;
        link.SetDescription(&HSTRING::from(name))?;
        link.SetIconLocation(&HSTRING::from(icon.unwrap_or(program)), 0)?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(file.as_path()), true)?;
    }
    Ok(file)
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
        let make = || write_shortcut(&dir, "Correio: Ação/x", &program, "--app=00000000000000ab", None).unwrap();
        let (first, second) = (make(), make());
        assert!(first != second && first.exists() && second.exists(), "no file is replaced");
        assert_eq!(first.parent(), Some(dir.as_path()));

        // SAFETY: the buffer is as long as the call is told.
        let argument = unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.cast::<IPersistFile>().unwrap().Load(&HSTRING::from(first.as_path()), STGM_READ).unwrap();
            let mut text = [0u16; 260];
            link.GetArguments(&mut text).unwrap();
            String::from_utf16_lossy(&text)
        };
        assert_eq!(argument.trim_end_matches('\0'), "--app=00000000000000ab");

        // The browser's own shortcut gets another icon, and that of a site keeps its own.
        let own = write_shortcut(&dir, "Browser", &program, "", Some(&program)).unwrap();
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
}
