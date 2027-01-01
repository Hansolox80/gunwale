//! Removing the browser from its own Settings page.
//!
//! Nothing is removed while the browser runs. An installed copy on Windows opens its uninstaller,
//! which waits for the browser to close; a package of the system goes through the package manager,
//! which asks for the password first; any other copy leaves a small script behind that waits for the
//! end of this process, removes the files and then itself.
//!
//! Only this copy is ever removed. The registry can lead to another one, installed next to a
//! portable copy, so it only answers for the folder this program runs from.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use aes_gcm::aead::Generate;

use crate::branding;
use crate::config::Paths;
use crate::platform::update::{as_launched, detach};
use crate::update_install::{self, Install};

/// Why the browser is still there. Nothing was removed then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UninstallError {
    /// The person did not give administrator rights.
    Refused,
    /// The program belongs to the system or to somebody else.
    NotAllowed,
    /// Another profile is open, or this is one: its process would hold the program.
    OtherProfile,
    Failed(String),
}

impl UninstallError {
    /// Text for the page, when there is a better one than the error of the system.
    pub fn i18n_key(&self) -> Option<&'static str> {
        match self {
            Self::Refused => Some("uninstall.refused"),
            Self::NotAllowed => Some("uninstall.notAllowed"),
            Self::OtherProfile => Some("uninstall.otherProfile"),
            Self::Failed(_) => None,
        }
    }
}

impl std::fmt::Display for UninstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Refused => f.write_str("no administrator rights"),
            Self::NotAllowed => f.write_str("this program may not remove its own file"),
            Self::OtherProfile => f.write_str("another profile is open"),
            Self::Failed(text) => f.write_str(text),
        }
    }
}

fn failed(e: std::io::Error) -> UninstallError {
    UninstallError::Failed(e.to_string())
}

/// Start removing this copy. After `Ok` every window has to close, private ones too: what was
/// started waits for the end of this process.
///
/// It can take as long as the person needs for the password question, so call it off the event loop.
pub fn launch_uninstall(delete_data: bool, paths: &Paths) -> Result<(), UninstallError> {
    if branding::FROM_STORE {
        return Err(UninstallError::Failed("Windows removes this copy, in its own settings".into()));
    }
    if crate::profiles::here().is_some() || crate::profiles::other_open(paths) {
        return Err(UninstallError::OtherProfile);
    }
    let (install, program) = update_install::detect().map_err(failed)?;
    match install {
        Install::WindowsSetup { all_users } => {
            // The installer erases only the usual folders, and a profile somewhere else is not in them.
            let erase = delete_data && std::env::var_os(Paths::PROFILE_DIR_ENV).is_none();
            // It can still end without having removed anything, so "Start with Windows" is left to it.
            return open_setup_uninstaller(&program.with_file_name("uninstall.exe"), all_users, erase);
        }
        Install::Program | Install::AppImage | Install::MacApp => {
            start_cleanup(Cleanup::new(Some(&program), paths, delete_data)?)?;
        }
        Install::Deb => {
            remove_package(&program)?;
            start_cleanup(Cleanup::new(None, paths, delete_data)?)?;
        }
        Install::MacDisk | Install::Unknown => return Err(UninstallError::NotAllowed),
    }
    if let Err(e) = crate::startup::forget_autostart() {
        tracing::warn!("the entry that opens the browser with the system stays: {e}");
    }
    Ok(())
}

/// Arguments of the installer's `uninstall.exe`: it asks nothing that was answered here.
fn setup_uninstaller_args(all_users: bool, delete_data: bool) -> [&'static str; 2] {
    [
        if delete_data { "/REMOVE_DATA=1" } else { "/REMOVE_DATA=0" },
        if all_users { "/AllUsers" } else { "/CurrentUser" },
    ]
}

fn open_setup_uninstaller(uninstaller: &Path, all_users: bool, delete_data: bool) -> Result<(), UninstallError> {
    let mut command = Command::new(uninstaller);
    command.args(setup_uninstaller_args(all_users, delete_data));
    if !all_users {
        // The uninstallers up to 1.0-b7.1 ask for administrator rights that they don't need, and
        // then Windows doesn't start them from here at all.
        command.env("__COMPAT_LAYER", "RunAsInvoker");
    }
    start(&mut command)
}

/// In the folder for temporary files: Windows keeps a folder that a program was started in.
fn start(command: &mut Command) -> Result<(), UninstallError> {
    detach(command)
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(failed)
}

/// The files of a Debian package belong to the system, which asks for the password.
fn remove_package(program: &Path) -> Result<(), UninstallError> {
    let owner = Command::new("/usr/bin/dpkg-query").arg("-S").arg(program).stdin(Stdio::null()).output().map_err(failed)?;
    let Some(package) = package_in(&String::from_utf8_lossy(&owner.stdout)) else {
        return Err(UninstallError::NotAllowed);
    };
    let status = Command::new("/usr/bin/pkexec")
        .args(["apt-get", "remove", "-y", "-o", "DPkg::Lock::Timeout=60", &package])
        .stdin(Stdio::null())
        .status()
        .map_err(failed)?;
    match status.code() {
        Some(0) => Ok(()),
        // What pkexec answers for a question that was closed, or that it could not ask.
        Some(126 | 127) => Err(UninstallError::Refused),
        _ => Err(UninstallError::Failed(format!("apt-get: {status}"))),
    }
}

/// Name of the package in an answer of `dpkg-query -S`: `gunwale: /usr/bin/gunwale`.
fn package_in(answer: &str) -> Option<String> {
    let (name, _) = answer.lines().next()?.split_once(": ")?;
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b':');
    (name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.bytes().all(plain)).then(|| name.to_string())
}

/// Files that come with the portable copy, besides the program.
const PORTABLE_FILES: [&str; 4] = ["LICENSE", "THIRD-PARTY-NOTICES.md", "README.md", "PORTABLE.txt"];

/// The folder of `program`, when it holds the portable copy and nothing else.
fn portable_folder(program: &Path) -> Option<PathBuf> {
    let (dir, name) = (program.parent()?, program.file_name()?);
    let mut marked = false;
    for entry in std::fs::read_dir(dir).ok()? {
        let file = entry.ok()?.file_name();
        marked |= file == "PORTABLE.txt";
        if file != name && !PORTABLE_FILES.iter().any(|known| file == *known) {
            return None;
        }
    }
    (marked && is_safe_removal_path(dir)).then(|| dir.to_path_buf())
}

/// What the script removes, in this order.
#[derive(Debug, PartialEq, Eq)]
enum Item {
    File(PathBuf),
    /// With everything in it.
    Folder(PathBuf),
    /// Only when nothing is left in it.
    EmptyFolder(PathBuf),
}

/// What is left to do once this process has ended.
struct Cleanup {
    pid: u32,
    items: Vec<Item>,
}

impl Cleanup {
    fn new(program: Option<&Path>, paths: &Paths, delete_data: bool) -> Result<Self, UninstallError> {
        let mut items = Vec::new();
        if let Some(program) = program {
            if !is_safe_removal_path(program) {
                return Err(UninstallError::NotAllowed);
            }
            // A Mac application is a folder.
            let is_app = program.extension().is_some_and(|e| e.eq_ignore_ascii_case("app"));
            items.push(if is_app { Item::Folder(program.into()) } else { Item::File(program.into()) });
            if cfg!(windows)
                && let Some(dir) = portable_folder(program)
            {
                items.extend(PORTABLE_FILES.iter().map(|file| Item::File(dir.join(file))));
                items.push(Item::EmptyFolder(dir));
            }
        }
        if delete_data {
            items.extend(data_items(paths));
        }
        Ok(Self { pid: std::process::id(), items })
    }
}

fn data_items(paths: &Paths) -> Vec<Item> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut add = |dir: PathBuf| {
        if is_safe_removal_path(&dir) && !dirs.iter().any(|known| same_path(known, &dir)) {
            dirs.push(dir);
        }
    };
    add(paths.config_dir.clone());
    add(paths.data_dir.clone());
    // The engine of a Mac keeps the data of the sites under the name of the application.
    if cfg!(target_os = "macos")
        && std::env::var_os(Paths::PROFILE_DIR_ENV).is_none()
        && let Some(home) = directories::BaseDirs::new()
    {
        for folder in ["WebKit", "HTTPStorages", "Caches"] {
            add(home.home_dir().join("Library").join(folder).join(branding::APP_ID));
        }
    }
    let mut items: Vec<Item> = dirs.into_iter().map(Item::Folder).collect();
    // Windows: `<organisation>\<name>\config`. The two above are ours as well.
    for dir in [&paths.config_dir, &paths.data_dir] {
        if let Some(name) = dir.parent()
            && let Some(organisation) = name.parent()
            && name.file_name().is_some_and(|n| n == branding::CONFIG_DIR_NAME)
            && organisation.file_name().is_some_and(|n| n == branding::ORGANIZATION)
        {
            items.push(Item::EmptyFolder(name.to_path_buf()));
            items.push(Item::EmptyFolder(organisation.to_path_buf()));
        }
    }
    items
}

/// Leave a script behind that waits for the end of this process and removes what is left.
fn start_cleanup(cleanup: Cleanup) -> Result<PathBuf, UninstallError> {
    let ending = if cfg!(windows) { "cmd" } else { "sh" };
    // Everybody can write to that folder on some systems: nobody knows the name before the file is
    // there, and nobody else can read or change it then.
    let name = format!("{}-uninstall-{:016x}.{ending}", env!("CARGO_PKG_NAME"), u64::generate());
    let file = std::env::temp_dir().join(&name);
    let (text, mut command) = if cfg!(windows) {
        let mut command = Command::new(system32("cmd.exe"));
        // From the folder it is started in: `cmd` would take some letters of a path for commands.
        command.args(["/D", "/C", &format!(r".\{name}")]);
        let (text, variables) = windows_script(&cleanup);
        command.envs(variables);
        (text, command)
    } else {
        let mut command = Command::new("/bin/sh");
        as_launched(&mut command).arg(&file);
        (unix_script(&cleanup)?, command)
    };
    crate::owner_only::create_new_file(&file)
        .and_then(|mut script| std::io::Write::write_all(&mut script, text.as_bytes()))
        .map_err(failed)?;
    start(&mut command).map(|()| file)
}

/// A program of Windows, never another one with the same name.
fn system32(program: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Path::new(&root).join("System32").join(program)
}

/// The script for Windows, and its variables. `cmd` reads a file in the code page of the country,
/// so the text is plain ASCII and every path is a variable, which it also never reads as a command.
fn windows_script(cleanup: &Cleanup) -> (String, Vec<(String, OsString)>) {
    let mut lines = vec![
        "@echo off".to_string(),
        "setlocal EnableExtensions DisableDelayedExpansion".into(),
        r#"set "SYS=%SystemRoot%\System32""#.into(),
        "for /L %%i in (1,1,30) do (".into(),
        format!(
            r#"  "%SYS%\tasklist.exe" /NH /FI "PID eq {0}" 2>nul | "%SYS%\find.exe" " {0} " >nul || goto :ended"#,
            cleanup.pid
        ),
        r#"  "%SYS%\ping.exe" -n 2 127.0.0.1 >nul"#.into(),
        ")".into(),
        ":ended".into(),
    ];
    let mut variables = Vec::new();
    for (i, item) in cleanup.items.iter().enumerate() {
        let (path, remove) = match item {
            Item::File(path) => (path, "del /f /q"),
            Item::Folder(path) => (path, "rmdir /s /q"),
            Item::EmptyFolder(path) => (path, "rmdir"),
        };
        let text = path.to_string_lossy();
        // No path of Windows has one, and here it would end the text and begin a command.
        if text.contains('"') {
            continue;
        }
        let plain = text.strip_prefix(r"\\?\").map_or_else(|| path.clone().into_os_string(), Into::into);
        variables.push((format!("GONE{i}"), plain));
        if matches!(item, Item::EmptyFolder(_)) {
            lines.push(format!(r#"{remove} "%GONE{i}%" >nul 2>&1"#));
            continue;
        }
        // The engine that is ending, or an antivirus, can hold a file for some seconds.
        lines.push(format!(r#"for /L %%i in (1,1,10) do if exist "%GONE{i}%" ("#));
        lines.push(format!(r#"  {remove} "%GONE{i}%" >nul 2>&1"#));
        lines.push(format!(r#"  if exist "%GONE{i}%" "%SYS%\ping.exe" -n 2 127.0.0.1 >nul"#));
        lines.push(")".into());
    }
    lines.push(r#"del /f /q "%~f0" >nul 2>&1"#.into());
    lines.push(String::new());
    (lines.join("\r\n"), variables)
}

/// The script for Linux and macOS.
fn unix_script(cleanup: &Cleanup) -> Result<String, UninstallError> {
    let app_id = branding::APP_ID;
    let mut lines = vec![
        "#!/bin/sh".to_string(),
        "i=0".into(),
        format!("while [ \"$i\" -lt 30 ] && kill -0 {} 2>/dev/null; do", cleanup.pid),
        "  sleep 1".into(),
        "  i=$((i + 1))".into(),
        "done".into(),
        // Made by the person, by a tool for AppImages or when this copy became the default browser.
        format!("rm -f -- \"$HOME/.local/share/applications/{app_id}.desktop\" 2>/dev/null"),
        // The same for XFCE, which then goes back to the browser of the system.
        format!("rm -f -- \"$HOME/.local/share/xfce4/helpers/{app_id}.desktop\" 2>/dev/null"),
        format!("sed -i '/^WebBrowser={app_id}$/d' \"$HOME/.config/xfce4/helpers.rc\" 2>/dev/null"),
        format!("rm -f -- \"$HOME/.local/share/icons/hicolor/256x256/apps/{app_id}.png\" 2>/dev/null"),
        // The icon of another style in the menu, which ends with this name (`platform::linux_icons`).
        "for f in \"$HOME\"/.local/share/icons/hicolor/*/apps/gunwale.png; do".into(),
        format!("  tail -c {} \"$f\" 2>/dev/null | grep -qF '{app_id}' && rm -f -- \"$f\"", app_id.len()),
        "done".into(),
    ];
    for item in &cleanup.items {
        let (path, remove) = match item {
            Item::File(path) => (path, "rm -f"),
            Item::Folder(path) => (path, "rm -rf"),
            Item::EmptyFolder(path) => (path, "rmdir"),
        };
        let quoted = quote_posix_path(path).ok_or(UninstallError::NotAllowed)?;
        lines.push(format!("{remove} -- {quoted} 2>/dev/null"));
    }
    lines.push("rm -f -- \"$0\" 2>/dev/null".into());
    lines.push(String::new());
    Ok(lines.join("\n"))
}

/// Single-quote a path safely for POSIX `/bin/sh`.
fn quote_posix_path(path: &Path) -> Option<String> {
    let s = path.to_str()?;
    if !is_safe_removal_path(path) || s.contains(['\0', '\r', '\n']) {
        return None;
    }
    Some(format!("'{}'", s.replace('\'', "'\\''")))
}

/// Safety guard ensuring we never emit a delete command for empty paths,
/// relative paths, traversal paths, filesystem roots, or top-level system dirs.
pub fn is_safe_removal_path(path: &Path) -> bool {
    let raw = path.as_os_str().to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains('\r') || trimmed.contains('\n') {
        return false;
    }
    if !path.is_absolute() {
        return false;
    }
    let mut normal_count = 0usize;
    let mut first_normal: Option<String> = None;
    for comp in path.components() {
        match comp {
            Component::ParentDir => return false,
            Component::Normal(seg) => {
                normal_count += 1;
                if first_normal.is_none() {
                    first_normal = Some(seg.to_string_lossy().to_ascii_lowercase());
                }
            }
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
        }
    }
    // Never delete filesystem roots (`/`, `C:\`) or top-level OS dirs (`C:\Users`, `/home`, `C:\Windows`).
    if normal_count < 2 {
        return false;
    }
    if matches!(
        first_normal.as_deref(),
        Some("windows" | "system32" | "syswow64" | "bin" | "sbin" | "lib" | "etc" | "boot" | "proc" | "sys" | "dev")
    ) {
        return false;
    }
    // Never delete the user's home or base AppData/Temp roots themselves.
    for env_key in ["USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Ok(val) = std::env::var(env_key) {
            let env_path = Path::new(val.trim());
            if !val.trim().is_empty() && same_path(path, env_path) {
                return false;
            }
        }
    }
    true
}

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    let plain = |path: &Path| {
        let text = path.to_string_lossy();
        text.strip_prefix(r"\\?\").unwrap_or(&text).trim_end_matches(['\\', '/']).to_ascii_lowercase()
    };
    plain(a) == plain(b)
}

/// `X.app` for `X.app/Contents/MacOS/program`.
pub fn macos_app_bundle_root(exe_path: &Path) -> Option<PathBuf> {
    let macos_dir = exe_path.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let bundle = contents_dir.parent()?;
    if bundle.extension()?.to_str()?.eq_ignore_ascii_case("app") {
        Some(bundle.to_path_buf())
    } else {
        None
    }
}

/// A text of the registry (64-bit view).
#[cfg(target_os = "windows")]
pub fn read_registry_string(root: windows::Win32::System::Registry::HKEY, subkey: &str, name: &str) -> Option<String> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        HKEY, KEY_READ, KEY_WOW64_64KEY, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
        RegQueryValueExW,
    };
    use windows::core::{HSTRING, PCWSTR};

    let subkey_h = HSTRING::from(subkey);
    let name_h = HSTRING::from(name);
    let mut hkey = HKEY::default();
    // SAFETY: valid UTF-16 HSTRING and writable HKEY output pointer.
    let open_err = unsafe { RegOpenKeyExW(root, &subkey_h, Some(0), KEY_READ | KEY_WOW64_64KEY, &mut hkey) };
    if open_err != ERROR_SUCCESS {
        return None;
    }

    let mut value_type = REG_VALUE_TYPE::default();
    let mut size_bytes: u32 = 0;
    // SAFETY: `hkey` is open; `lpdata` is `None` so Windows returns the needed buffer size.
    let size_err = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR::from_raw(name_h.as_ptr()),
            None,
            Some(&mut value_type),
            None,
            Some(&mut size_bytes),
        )
    };
    if size_err != ERROR_SUCCESS || (value_type != REG_SZ && value_type != REG_EXPAND_SZ) || size_bytes < 2 {
        // SAFETY: `hkey` was opened by `RegOpenKeyExW`.
        let _ = unsafe { RegCloseKey(hkey) };
        return None;
    }

    let mut buf = vec![0u8; size_bytes as usize];
    // SAFETY: `hkey` is open and `buf` has length `size_bytes`.
    let read_err = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR::from_raw(name_h.as_ptr()),
            None,
            Some(&mut value_type),
            Some(buf.as_mut_ptr()),
            Some(&mut size_bytes),
        )
    };
    // SAFETY: `hkey` was opened by `RegOpenKeyExW`.
    let _ = unsafe { RegCloseKey(hkey) };
    if read_err != ERROR_SUCCESS {
        return None;
    }

    let words: Vec<u16> = buf
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .take_while(|&w| w != 0)
        .collect();
    let value = String::from_utf16_lossy(&words).trim().to_string();
    (!value.is_empty()).then_some(value)
}

#[cfg(target_os = "windows")]
fn uninstall_subkey() -> String {
    format!(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\{}", branding::APP_NAME)
}

/// Say in Windows' list of installed applications that `version` is the one in place, where this
/// person's installation is in that list. The installer of an update that was undone wrote its own.
#[cfg(target_os = "windows")]
pub fn list_version(version: &str) -> std::io::Result<()> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    use windows::core::{HSTRING, w};

    let subkey = uninstall_subkey();
    if read_registry_string(HKEY_CURRENT_USER, &subkey, "DisplayVersion").is_none() {
        return Ok(());
    }
    let text: Vec<u16> = version.encode_utf16().chain([0]).collect();
    let (data, size) = (text.as_ptr().cast(), size_of_val(text.as_slice()) as u32);
    // SAFETY: both names end in zero, and `text` lives through the call and is `size` bytes long.
    let result = unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(subkey), w!("DisplayVersion"), REG_SZ.0, Some(data), size)
    };
    result.ok().map_err(Into::into)
}

#[cfg(not(target_os = "windows"))]
pub fn list_version(_version: &str) -> std::io::Result<()> {
    Ok(())
}

/// Whether the copy in `dir` was installed for everyone on this computer, from Windows' list of
/// installed applications. `None` when `dir` is not in it: the list can hold another copy.
#[cfg(target_os = "windows")]
pub fn installed_for_everyone(dir: &Path) -> Option<bool> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let subkey = uninstall_subkey();
    [(HKEY_CURRENT_USER, false), (HKEY_LOCAL_MACHINE, true)].into_iter().find_map(|(root, everyone)| {
        let location = read_registry_string(root, &subkey, "InstallLocation")?;
        same_path(Path::new(&location), dir).then_some(everyone)
    })
}

#[cfg(not(target_os = "windows"))]
pub fn installed_for_everyone(_dir: &Path) -> Option<bool> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_uninstaller_hears_what_was_answered_here() {
        assert_eq!(setup_uninstaller_args(false, true), ["/REMOVE_DATA=1", "/CurrentUser"]);
        assert_eq!(setup_uninstaller_args(true, false), ["/REMOVE_DATA=0", "/AllUsers"]);
        // The other side of the contract.
        let script = include_str!("../packaging/windows/installer.nsi");
        for word in [r#""/REMOVE_DATA=""#, r#""/AllUsers""#, r#""/CurrentUser""#, "RequestExecutionLevel user"] {
            assert!(script.contains(word), "{word}");
        }
        assert!(!script.contains("MULTIUSER_EXECUTIONLEVEL") && !script.contains("RequestExecutionLevel highest"));
    }

    #[test]
    fn windows_can_always_choose_this_browser() {
        let script = include_str!("../packaging/windows/installer.nsi");
        let listed = script.find(r#"WriteRegStr SHCTX "Software\RegisteredApplications""#).expect("the installer lists it");
        let section = script[..listed].rfind("\nSection ").map(|start| script[start..].trim_start());
        // A hidden section: there is no box to leave it out with.
        assert!(section.is_some_and(|section| section.starts_with(r#"Section "-"#)));
        assert!(script.contains(r#"DeleteRegValue SHCTX "Software\RegisteredApplications""#), "it goes when removed");
    }

    #[test]
    fn only_the_name_of_a_package_reaches_the_package_manager() {
        assert_eq!(package_in("gunwale: /usr/bin/gunwale\n").as_deref(), Some("gunwale"));
        assert_eq!(package_in("gunwale:amd64: /usr/bin/gunwale\n").as_deref(), Some("gunwale:amd64"));
        for odd in ["", "gunwale", "--purge: /usr/bin/gunwale", "a b: /x", "$(x): /x"] {
            assert_eq!(package_in(odd), None, "{odd}");
        }
    }

    #[test]
    fn safety_guard_rejects_roots_relative_and_system_paths() {
        assert!(!is_safe_removal_path(Path::new("")));
        assert!(!is_safe_removal_path(Path::new("relative/path")));
        assert!(!is_safe_removal_path(Path::new("/")));
        assert!(!is_safe_removal_path(Path::new("/home")));
        assert!(!is_safe_removal_path(Path::new("/etc/gunwale")));
        assert!(!is_safe_removal_path(Path::new("/tmp/../etc")));
        #[cfg(target_os = "windows")]
        {
            assert!(!is_safe_removal_path(Path::new(r"C:\")));
            assert!(!is_safe_removal_path(Path::new(r"C:\Users")));
            assert!(!is_safe_removal_path(Path::new(r"C:\Windows\Temp")));
            assert!(!is_safe_removal_path(Path::new(r"C:\Users\alice\..\bob")));
            assert!(is_safe_removal_path(Path::new(r"C:\Users\alice\AppData\Roaming\Gunwale Project\Gunwale")));
        }
        #[cfg(not(target_os = "windows"))]
        {
            assert!(is_safe_removal_path(Path::new("/home/alice/.config/Gunwale")));
        }
    }

    fn paths_in(root: &Path) -> Paths {
        Paths {
            config_dir: root.join("config"),
            data_dir: root.join("data"),
            web_data_dir: root.join("data").join("web-data"),
        }
    }

    #[test]
    fn the_data_stays_unless_asked() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("program");
        std::fs::write(&program, b"x").unwrap();
        let paths = paths_in(dir.path());
        let keep = Cleanup::new(Some(&program), &paths, false).unwrap();
        assert_eq!(keep.items, [Item::File(program.clone())]);
        let erase = Cleanup::new(Some(&program), &paths, true).unwrap();
        for folder in [&paths.config_dir, &paths.data_dir] {
            assert!(erase.items.contains(&Item::Folder(folder.clone())), "{:?}", erase.items);
        }
        assert_eq!(erase.pid, std::process::id());
    }

    #[test]
    fn roots_and_folders_of_the_system_never_reach_a_script() {
        let root = Path::new(if cfg!(windows) { r"C:\" } else { "/" });
        let paths = Paths { config_dir: root.into(), data_dir: root.into(), web_data_dir: root.into() };
        assert_eq!(data_items(&paths).into_iter().filter(|i| *i == Item::Folder(root.into())).count(), 0);
        assert!(matches!(Cleanup::new(Some(root), &paths, false), Err(UninstallError::NotAllowed)));
        assert_eq!(quote_posix_path(Path::new("/home/a/it's $HOME")).as_deref().filter(|_| cfg!(unix)),
            cfg!(unix).then_some(r"'/home/a/it'\''s $HOME'"));
    }

    #[test]
    fn folders_of_the_organisation_go_when_they_are_empty() {
        let top = std::env::temp_dir().join(branding::ORGANIZATION);
        let name = top.join(branding::CONFIG_DIR_NAME);
        let paths = paths_in(&name);
        let items = data_items(&paths);
        let at = |item: Item| items.iter().position(|i| *i == item).unwrap_or_else(|| panic!("{items:?}"));
        assert!(at(Item::Folder(paths.data_dir.clone())) < at(Item::EmptyFolder(name.clone())));
        assert!(at(Item::EmptyFolder(name)) < at(Item::EmptyFolder(top)));
        // Another folder that happens to be above belongs to the person.
        let items = data_items(&paths_in(&std::env::temp_dir().join("My folder")));
        assert!(items.iter().all(|i| matches!(i, Item::Folder(_))), "{items:?}");
    }

    #[test]
    fn a_folder_with_other_files_is_not_the_portable_copy() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("program.exe");
        std::fs::write(&program, b"x").unwrap();
        assert_eq!(portable_folder(&program), None, "no PORTABLE.txt: any folder with the program in it");
        for file in PORTABLE_FILES {
            std::fs::write(dir.path().join(file), b"x").unwrap();
        }
        assert_eq!(portable_folder(&program).as_deref(), Some(dir.path()));
        std::fs::write(dir.path().join("thesis.docx"), b"x").unwrap();
        assert_eq!(portable_folder(&program), None);
    }

    /// The real script, with a program that is still running when it starts and with letters that a
    /// shell or the code page of a country would change.
    #[test]
    fn no_path_ends_the_text_of_the_windows_script() {
        let item = |path: &str| Item::Folder(PathBuf::from(path));
        let cleanup = Cleanup { pid: 1, items: vec![item(r#"C:\a" & calc & "\b"#), item(r"C:\a\b")] };
        let (text, variables) = windows_script(&cleanup);
        assert_eq!(variables, [("GONE1".to_string(), OsString::from(r"C:\a\b"))]);
        assert!(!text.contains("GONE0"));
    }

    #[test]
    fn the_script_waits_for_the_program_and_removes_only_what_it_should() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("João & Zoë 100% (1) '日本'");
        let app = home.join("app folder");
        std::fs::create_dir_all(&app).unwrap();
        let program = app.join(if cfg!(windows) { "program.exe" } else { "program" });
        let source = if cfg!(windows) { system32("ping.exe") } else { "/bin/sleep".into() };
        std::fs::copy(source, &program).unwrap();
        for file in PORTABLE_FILES {
            std::fs::write(app.join(file), b"x").unwrap();
        }
        let paths = paths_in(&home);
        for folder in [&paths.config_dir, &paths.web_data_dir] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("file"), b"x").unwrap();
        }
        let neighbour = home.join("config of the person");
        std::fs::create_dir(&neighbour).unwrap();

        let args: &[&str] = if cfg!(windows) { &["-n", "3", "127.0.0.1"] } else { &["2"] };
        let mut running = Command::new(&program).args(args).stdout(Stdio::null()).spawn().unwrap();
        let mut cleanup = Cleanup::new(Some(&program), &paths, true).unwrap();
        cleanup.pid = running.id();
        let script = start_cleanup(cleanup).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&script).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::thread::sleep(std::time::Duration::from_millis(700));
        assert!(program.exists() && paths.config_dir.exists(), "nothing goes while the program runs");
        running.wait().unwrap();

        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while (script.exists() || program.exists()) && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!script.exists(), "the script removes itself last");
        assert!(!program.exists() && !paths.config_dir.exists() && !paths.data_dir.exists());
        assert_eq!(app.exists(), cfg!(unix), "the folder of the portable copy goes with it on Windows");
        assert!(neighbour.exists());
    }
}
