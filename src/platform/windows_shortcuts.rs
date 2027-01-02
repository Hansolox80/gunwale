//! Shortcuts that open an installed site ([`crate::webapps`]): one on the desktop, one in the Start menu.
//! And the icon of those that open the browser itself.

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    IPersistFile, STGM, STGM_READ, STGM_READWRITE,
};
use windows::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_PublicDesktop, FOLDERID_RoamingAppData,
    IShellLinkW, KF_FLAG_DEFAULT, SHCNE_CREATE, SHCNE_DELETE, SHCNE_ID, SHCNE_UPDATEITEM, SHCNF_FLUSH, SHCNF_PATHW,
    SHChangeNotify, SHGetKnownFolderPath, ShellLink,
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
/// which keeps the file. Shortcuts of sites and of other copies stay as they are, and so does one with a
/// picture that the person chose. One that has the icon already isn't written again.
///
/// The taskbar shows the icon of such a shortcut, not that of the window, so without this a chosen style
/// is seen only inside the browser.
pub fn set_shortcut_icons(data: &Path, ship: ShipIcon) -> io::Result<Shortcuts> {
    // It runs on a thread of its own, which has no COM yet.
    let _com = Com::new();
    let folder = data.join("icons");
    if let Ok(roaming) = folder_path(&FOLDERID_RoamingAppData) {
        put_pins_back(&folder.join(PINS), &roaming.join(TASKBAR));
    }
    let program = std::env::current_exe()?;
    let links = own_shortcuts(&program);
    give(&links, &program, &folder, ship)
}

struct Com(bool);

impl Com {
    fn new() -> Self {
        // SAFETY: undone by `drop` when it did something.
        Self(unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: this thread initialised it.
            unsafe { CoUninitialize() }
        }
    }
}

/// `folder` keeps the files of the styles.
fn give(links: &[PathBuf], program: &Path, folder: &Path, ship: ShipIcon) -> io::Result<Shortcuts> {
    let mut done = Shortcuts::default();
    if links.is_empty() {
        return Ok(done);
    }
    let icon = if ship == ShipIcon::Classic {
        Some(program.with_file_name("gunwale.ico")).filter(|file| file.exists()).unwrap_or_else(|| program.into())
    } else {
        // Windows remembers a picture by the name of its file: another picture has another name.
        let file = folder.join(format!("{}.ico", ship.id()));
        if std::fs::read(&file).ok().as_deref() != Some(ship.ico()) {
            owner_only::create_dir(folder)?;
            std::fs::write(&file, ship.ico())?;
        }
        file
    };
    for link in links {
        match icon_of(link) {
            Ok(old) if same_path(&old, &icon) => done.changed += 1,
            Ok(old) if !is_ours(&old, program, folder) => done.refused += 1,
            Ok(_) => match set_icon(link, &icon) {
                Ok(()) => {
                    done.changed += 1;
                    if is_pin(link)
                        && let Err(e) = made_again(link, &folder.join(PINS))
                    {
                        tracing::warn!("the taskbar may show the icon from before until the next sign-in: {e}");
                    }
                }
                Err(e) => {
                    tracing::warn!("a shortcut keeps its icon: {e}");
                    done.refused += 1;
                }
            },
            Err(e) => {
                tracing::warn!("a shortcut could not be read: {e}");
                done.refused += 1;
            }
        }
    }
    // Nothing names the files of the styles before any more, unless a shortcut was left as it was.
    if done.refused == 0 {
        for file in std::fs::read_dir(folder).into_iter().flatten().flatten().map(|file| file.path()) {
            if file != icon {
                let _ = std::fs::remove_file(file);
            }
        }
    }
    Ok(done)
}

/// Whether the file is the one of a button on the taskbar.
fn is_pin(link: &Path) -> bool {
    let named = |folder: Option<&Path>, name: &str| {
        folder.and_then(Path::file_name).is_some_and(|found| found.eq_ignore_ascii_case(name))
    };
    named(link.parent(), "TaskBar") && named(link.parent().and_then(Path::parent), "User Pinned")
}

/// How long the file of a button stays away: Windows takes the news in after the call that brings it, and
/// a file that is back by then changes nothing.
const AWAY: Duration = Duration::from_millis(1000);

/// Where a copy of the file of a button is kept while that file is away.
const PINS: &str = "pins";
const TASKBAR: &str = r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar";

/// Takes the file of a button away and puts the same bytes back. A button on the taskbar keeps the
/// picture that it had when it was made, whatever Windows is told about the file, until the file is there
/// anew. A copy stays in `keep` until then: the button is the person's.
fn made_again(file: &Path, keep: &Path) -> io::Result<()> {
    let bytes = std::fs::read(file)?;
    let copy = keep.join(file.file_name().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?);
    owner_only::create_dir(keep)?;
    std::fs::write(&copy, &bytes)?;
    std::fs::remove_file(file)?;
    told(SHCNE_DELETE, file);
    std::thread::sleep(AWAY);
    let back = std::fs::write(file, &bytes).or_else(|_| std::fs::write(file, &bytes));
    told(SHCNE_CREATE, file);
    if back.is_ok() {
        let _ = std::fs::remove_file(copy);
    }
    back
}

/// A copy that is still there means that the program ended, or couldn't write, while a button was away.
fn put_pins_back(keep: &Path, taskbar: &Path) {
    for copy in std::fs::read_dir(keep).into_iter().flatten().flatten().map(|file| file.path()) {
        let Some(file) = copy.file_name().map(|name| taskbar.join(name)) else { continue };
        if file.exists() || std::fs::copy(&copy, &file).is_ok() {
            told(SHCNE_CREATE, &file);
            let _ = std::fs::remove_file(copy);
        }
    }
}

/// Tells Windows what happened to a file, and waits until it was handed on.
fn told(what: SHCNE_ID, file: &Path) {
    let name = HSTRING::from(file);
    // SAFETY: the text lives until the call ends.
    unsafe { SHChangeNotify(what, SHCNF_PATHW | SHCNF_FLUSH, Some(name.as_ptr().cast()), None) }
}

fn same_path(a: &Path, b: &Path) -> bool {
    let plain = |path: &Path| path.to_string_lossy().trim_start_matches(r"\\?\").to_lowercase();
    plain(a) == plain(b)
}

/// Whether the picture of a shortcut is one that we or the installer put there: none, the program itself,
/// the installer's file or a file of a style, of this profile or of another.
fn is_ours(icon: &Path, program: &Path, folder: &Path) -> bool {
    let name = |path: &Path| path.file_name().map(|name| name.to_string_lossy().to_lowercase());
    icon.as_os_str().is_empty()
        || same_path(icon, program)
        || name(icon).as_deref() == Some("gunwale.ico")
        || icon.parent().is_some_and(|parent| same_path(parent, folder))
        || of_a_style(icon)
}

/// A file of a style in the folder of another profile, which may be gone by now: the name of a style, in a
/// folder "icons", and nothing there or that style's picture.
fn of_a_style(icon: &Path) -> bool {
    let named = |part: Option<&std::ffi::OsStr>, text: &str| part.is_some_and(|part| part.eq_ignore_ascii_case(text));
    named(icon.parent().and_then(Path::file_name), "icons")
        && named(icon.extension(), "ico")
        && ShipIcon::ALL.iter().any(|style| {
            named(icon.file_stem(), style.id())
                && std::fs::read(icon).map_or_else(|e| e.kind() == io::ErrorKind::NotFound, |bytes| bytes == style.ico())
        })
}

fn icon_of(file: &Path) -> windows::core::Result<PathBuf> {
    let (mut text, mut index) = ([0u16; 1024], 0);
    // SAFETY: the buffer is as long as the call is told.
    unsafe { read_shortcut(file, STGM_READ)?.GetIconLocation(&mut text, &mut index)? };
    Ok(PathBuf::from(String::from_utf16_lossy(text.split(|&c| c == 0).next().unwrap_or_default())))
}

fn own_shortcuts(program: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> =
        [&FOLDERID_Desktop, &FOLDERID_PublicDesktop].into_iter().filter_map(|folder| folder_path(folder).ok()).collect();
    for menu in [&FOLDERID_Programs, &FOLDERID_CommonPrograms].into_iter().filter_map(|folder| folder_path(folder).ok()) {
        folders.extend([menu.join(branding::APP_NAME), menu]);
    }
    if let Ok(roaming) = folder_path(&FOLDERID_RoamingAppData) {
        folders.push(roaming.join(TASKBAR));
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

    #[test]
    fn a_style_is_written_to_a_file_that_the_shortcuts_name() {
        // SAFETY: once for the thread of this test, which ends with it.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (program, folder) = (dir.path().join("gunwale.exe"), dir.path().join("data").join("icons"));
        let installers = dir.path().join("gunwale.ico");
        std::fs::write(&program, b"").unwrap();
        std::fs::write(&installers, ShipIcon::Classic.ico()).unwrap();
        let make = |name: &str, icon: &Path| write_shortcut(dir.path(), name, &program, "", Some(icon)).unwrap();
        let links = [make("Start menu", &installers), make("Desktop", &program)];
        let icon = |link: &Path| icon_of(link).unwrap();

        for ship in [ShipIcon::Outline, ShipIcon::Poster, ShipIcon::Minimal] {
            let file = folder.join(format!("{}.ico", ship.id()));
            assert_eq!(give(&links, &program, &folder, ship).unwrap(), Shortcuts { changed: 2, refused: 0 });
            assert_eq!(std::fs::read(&file).unwrap(), ship.ico());
            assert!(links.iter().all(|link| same_path(&icon(link), &file)), "{ship:?}");
            assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "the file of the style before is gone");
        }
        // Again: nothing is written a second time.
        let written = || std::fs::metadata(&links[0]).unwrap().modified().unwrap();
        let before = written();
        assert_eq!(give(&links, &program, &folder, ShipIcon::Minimal).unwrap(), Shortcuts { changed: 2, refused: 0 });
        assert_eq!(written(), before);
        assert_eq!(give(&links, &program, &folder, ShipIcon::Classic).unwrap(), Shortcuts { changed: 2, refused: 0 });
        assert!(links.iter().all(|link| same_path(&icon(link), &installers)));

        // A picture of the person stays, and the answer says so.
        let mine = dir.path().join("mine.ico");
        set_icon(&links[1], &mine).unwrap();
        assert_eq!(give(&links, &program, &folder, ShipIcon::Forest).unwrap(), Shortcuts { changed: 1, refused: 1 });
        assert!(same_path(&icon(&links[1]), &mine));

        // A style that another profile gave is still ours, also when that folder is gone.
        let other = dir.path().join("other").join("icons").join("forest.ico");
        for link in &links {
            set_icon(link, &other).unwrap();
        }
        assert_eq!(give(&links, &program, &folder, ShipIcon::Classic).unwrap(), Shortcuts { changed: 2, refused: 0 });
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, b"a picture of the person, under the name of a style").unwrap();
        set_icon(&links[1], &other).unwrap();
        assert_eq!(give(&links, &program, &folder, ShipIcon::Classic).unwrap(), Shortcuts { changed: 1, refused: 1 });

        // One that can't be written, as those of an installation for all users, is counted as left.
        let locked = make("Locked", &installers);
        let lock = |on: bool| {
            let mut rights = std::fs::metadata(&locked).unwrap().permissions();
            rights.set_readonly(on);
            std::fs::set_permissions(&locked, rights).unwrap();
        };
        lock(true);
        let both = [links[0].clone(), locked.clone()];
        assert_eq!(give(&both, &program, &folder, ShipIcon::Forest).unwrap(), Shortcuts { changed: 1, refused: 1 });
        assert!(same_path(&icon(&locked), &installers));
        lock(false);

        // The file of a button on the taskbar is made anew, and stays a shortcut with the style.
        let pins = dir.path().join("User Pinned").join("TaskBar");
        std::fs::create_dir_all(&pins).unwrap();
        let pin = [write_shortcut(&pins, "Pinned", &program, "", Some(&installers)).unwrap()];
        assert!(is_pin(&pin[0]) && !is_pin(&links[0]));
        assert_eq!(give(&pin, &program, &folder, ShipIcon::Forest).unwrap(), Shortcuts { changed: 1, refused: 0 });
        assert!(same_path(&icon(&pin[0]), &folder.join("forest.ico")));
        assert_eq!(std::fs::read_dir(folder.join(PINS)).unwrap().count(), 0, "no copy is left");

        // The program ended while the file was away.
        std::fs::rename(&pin[0], folder.join(PINS).join("Pinned.lnk")).unwrap();
        put_pins_back(&folder.join(PINS), &pins);
        assert!(same_path(&icon(&pin[0]), &folder.join("forest.ico")));
        assert_eq!(std::fs::read_dir(folder.join(PINS)).unwrap().count(), 0);

        // A folder that can't be written is an error, never silence.
        let blocked = dir.path().join("mine.ico");
        std::fs::write(&blocked, b"a file where the folder would be").unwrap();
        assert!(give(&links, &program, &blocked.join("icons"), ShipIcon::Forest).is_err());
        assert_eq!(give(&[], &program, &blocked.join("icons"), ShipIcon::Forest).unwrap(), Shortcuts::default());
    }
}
