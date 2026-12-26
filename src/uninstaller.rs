//! In-app uninstaller support for installed (NSIS) and portable builds across OSes.
//!
//! Never runs destructive commands inline while the process is alive; instead,
//! it disables OS autostart and launches either the native NSIS `uninstall.exe`
//! (with `/REMOVE_DATA=1` or `/REMOVE_DATA=0`) or a detached, self-deleting
//! cleanup script that waits for the current PID to exit first.

use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::branding;

/// Strategy selected to uninstall the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UninstallMode {
    InstalledNsis,
    PortableScript,
    UnixCleanup,
}

/// Resolved command plan for invoking an uninstaller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallPlan {
    pub mode: UninstallMode,
    pub command: String,
    pub args: Vec<String>,
}

/// Build command-line arguments for the Windows NSIS uninstaller.
///
/// Includes `/REMOVE_DATA=1` or `/REMOVE_DATA=0`, plus `/CurrentUser` or
/// `/AllUsers` when an install mode is detected in the registry.
pub fn build_nsis_args(delete_data: bool) -> Vec<String> {
    build_nsis_args_with_mode(delete_data, detect_windows_install_mode().as_deref())
}

/// Pure helper for building NSIS arguments with an explicit optional `install_mode`.
pub fn build_nsis_args_with_mode(delete_data: bool, install_mode: Option<&str>) -> Vec<String> {
    let mut args = vec![if delete_data {
        "/REMOVE_DATA=1".to_string()
    } else {
        "/REMOVE_DATA=0".to_string()
    }];
    if let Some(mode) = install_mode {
        match mode.trim() {
            "CurrentUser" => args.push("/CurrentUser".to_string()),
            "AllUsers" => args.push("/AllUsers".to_string()),
            _ => {}
        }
    }
    args
}

/// Locate the NSIS `uninstall.exe` for an installed Windows copy.
///
/// Checks `exe_dir\uninstall.exe` first, then the Windows uninstall registry
/// entry (`Software\Microsoft\Windows\CurrentVersion\Uninstall\Gunwale`).
pub fn find_installed_uninstaller(exe_dir: &Path) -> Option<PathBuf> {
    let direct = exe_dir.join("uninstall.exe");
    if direct.is_file() {
        return Some(direct);
    }
    find_registered_uninstaller_windows()
}

/// Extract the `.exe` path from a Windows `UninstallString` such as
/// `"C:\Program Files\Gunwale\uninstall.exe" /AllUsers`.
pub fn parse_uninstall_exe_from_command(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let exe_str = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next()?
    } else {
        trimmed.split_whitespace().next()?
    };
    let exe_str = exe_str.trim();
    if exe_str.is_empty() {
        return None;
    }
    Some(PathBuf::from(exe_str))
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
            if !val.trim().is_empty() && paths_roughly_equal(path, env_path) {
                return false;
            }
        }
    }
    true
}

fn paths_roughly_equal(a: &Path, b: &Path) -> bool {
    let sa = a.to_string_lossy().trim_end_matches(['\\', '/']).to_ascii_lowercase();
    let sb = b.to_string_lossy().trim_end_matches(['\\', '/']).to_ascii_lowercase();
    sa == sb
}

/// Sanitize a path for safe interpolation inside double-quoted Windows `.cmd` arguments.
fn sanitize_windows_cmd_path(path: &Path) -> Option<String> {
    if !is_safe_removal_path(path) {
        return None;
    }
    let s = path.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    if s.chars().any(|c| matches!(c, '"' | '\r' | '\n' | '\0' | '&' | '|' | '<' | '>' | '^')) {
        return None;
    }
    Some(s.replace('%', "%%"))
}

/// Single-quote a path safely for POSIX `/bin/sh`.
fn quote_posix_path(path: &Path) -> Option<String> {
    if !is_safe_removal_path(path) {
        return None;
    }
    let s = path.to_string_lossy();
    if s.chars().any(|c| matches!(c, '\0' | '\r' | '\n')) {
        return None;
    }
    let escaped = s.replace('\'', "'\\''");
    Some(format!("'{escaped}'"))
}

/// Build the Windows portable self-deleting `.cmd` cleanup script.
pub fn build_windows_cleanup_script(
    pid: u32,
    exe_path: &Path,
    data_dirs: &[PathBuf],
    delete_data: bool,
) -> String {
    let app_name = branding::APP_NAME;
    let mut script = String::with_capacity(1024);
    script.push_str("@echo off\r\n");
    script.push_str("setlocal EnableExtensions\r\n");
    script.push_str(&format!(
        "for /L %%i in (1,1,15) do (\r\n  tasklist /FI \"PID eq {pid}\" 2>nul | find \"{pid}\" >nul\r\n  if errorlevel 1 goto :proceed\r\n  ping -n 2 127.0.0.1 >nul\r\n)\r\n"
    ));
    script.push_str(":proceed\r\n");

    // Remove common shortcuts if present.
    script.push_str(&format!("if exist \"%USERPROFILE%\\Desktop\\{app_name}.lnk\" del /f /q \"%USERPROFILE%\\Desktop\\{app_name}.lnk\" >nul 2>&1\r\n"));
    script.push_str(&format!(
        "if exist \"%APPDATA%\\Microsoft\\Windows\\Start Menu\\Programs\\{app_name}\\{app_name}.lnk\" del /f /q \"%APPDATA%\\Microsoft\\Windows\\Start Menu\\Programs\\{app_name}\\{app_name}.lnk\" >nul 2>&1\r\n"
    ));
    script.push_str(&format!(
        "if exist \"%APPDATA%\\Microsoft\\Windows\\Start Menu\\Programs\\{app_name}\" rmdir \"%APPDATA%\\Microsoft\\Windows\\Start Menu\\Programs\\{app_name}\" >nul 2>&1\r\n"
    ));

    if delete_data {
        for dir in data_dirs {
            if let Some(clean) = sanitize_windows_cmd_path(dir) {
                script.push_str(&format!("if exist \"{clean}\" rmdir /s /q \"{clean}\" >nul 2>&1\r\n"));
            }
        }
    }

    if let Some(clean_exe) = sanitize_windows_cmd_path(exe_path) {
        script.push_str(&format!(
            "for /L %%j in (1,1,5) do (\r\n  if not exist \"{clean_exe}\" goto :cleanup_self\r\n  del /f /q \"{clean_exe}\" >nul 2>&1\r\n  if not exist \"{clean_exe}\" goto :cleanup_self\r\n  ping -n 2 127.0.0.1 >nul\r\n)\r\n"
        ));
    }

    script.push_str(":cleanup_self\r\n");
    script.push_str("del /f /q \"%~f0\" >nul 2>&1\r\n");
    script
}

/// Build the Linux/macOS self-deleting `/bin/sh` cleanup script.
pub fn build_unix_cleanup_script(
    pid: u32,
    exe_path: &Path,
    data_dirs: &[PathBuf],
    delete_data: bool,
) -> String {
    let app_id = branding::APP_ID;
    let mut script = String::with_capacity(1024);
    script.push_str("#!/bin/sh\n");
    script.push_str("i=0\n");
    script.push_str(&format!(
        "while [ \"$i\" -lt 15 ] && kill -0 {pid} 2>/dev/null; do\n  sleep 1\n  i=$((i + 1))\ndone\n"
    ));

    // Remove desktop entries and LaunchAgent plists if present.
    script.push_str(&format!("rm -f -- \"$HOME/.local/share/applications/{app_id}.desktop\" 2>/dev/null || true\n"));
    script.push_str(&format!("rm -f -- \"$HOME/.config/autostart/{app_id}.desktop\" 2>/dev/null || true\n"));
    script.push_str(&format!("rm -f -- \"$HOME/Library/LaunchAgents/{app_id}.plist\" 2>/dev/null || true\n"));

    if delete_data {
        for dir in data_dirs {
            if let Some(quoted) = quote_posix_path(dir) {
                script.push_str(&format!("rm -rf -- {quoted} 2>/dev/null || true\n"));
            }
        }
    }

    // On macOS, if running inside an `.app/Contents/MacOS/<bin>` bundle, remove the `.app` bundle;
    // otherwise remove the binary itself.
    let target = macos_app_bundle_root(exe_path).unwrap_or_else(|| exe_path.to_path_buf());
    if let Some(quoted) = quote_posix_path(&target) {
        if target.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("app")) {
            script.push_str(&format!("rm -rf -- {quoted} 2>/dev/null || true\n"));
        } else {
            script.push_str(&format!("rm -f -- {quoted} 2>/dev/null || true\n"));
        }
    }

    script.push_str("rm -f -- \"$0\" 2>/dev/null || true\n");
    script
}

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

/// Build the platform-appropriate portable/self-deleting cleanup script.
pub fn build_portable_cleanup_script(
    pid: u32,
    exe_path: &Path,
    data_dirs: &[PathBuf],
    delete_data: bool,
) -> String {
    #[cfg(target_os = "windows")]
    {
        build_windows_cleanup_script(pid, exe_path, data_dirs, delete_data)
    }
    #[cfg(not(target_os = "windows"))]
    {
        build_unix_cleanup_script(pid, exe_path, data_dirs, delete_data)
    }
}

/// Launch the appropriate uninstaller detached from the current process.
///
/// Always disables OS autostart first. The caller should initiate a clean
/// browser shutdown immediately after `Ok(...)` is returned so the launched
/// uninstaller can remove files cleanly.
pub fn launch_uninstall(delete_data: bool, config_dir: &Path, data_dir: &Path) -> Result<UninstallMode, String> {
    // The registry may lead to the uninstaller of another copy, installed from GitHub.
    if branding::FROM_STORE {
        return Err("Windows removes this copy, in its own settings".to_string());
    }
    let _ = crate::startup::set_autostart(false);

    let exe_path = std::env::current_exe().map_err(|e| format!("could not locate current executable: {e}"))?;
    let exe_dir = exe_path
        .parent()
        .ok_or_else(|| "could not determine executable directory".to_string())?;

    let mut data_dirs = Vec::new();
    for dir in [config_dir, data_dir] {
        let pb = dir.to_path_buf();
        if !data_dirs.iter().any(|existing: &PathBuf| paths_roughly_equal(existing, &pb)) {
            data_dirs.push(pb);
        }
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};

        if let Some(uninstaller) = find_installed_uninstaller(exe_dir) {
            let args = build_nsis_args(delete_data);
            Command::new(&uninstaller)
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("could not launch uninstaller {}: {e}", uninstaller.display()))?;
            return Ok(UninstallMode::InstalledNsis);
        }

        let pid = std::process::id();
        let script = build_portable_cleanup_script(pid, &exe_path, &data_dirs, delete_data);
        let script_path = std::env::temp_dir().join(format!("gunwale-uninstall-{pid}.cmd"));
        std::fs::write(&script_path, script)
            .map_err(|e| format!("could not write uninstall helper {}: {e}", script_path.display()))?;

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        Command::new("cmd.exe")
            .args(["/C", &script_path.to_string_lossy()])
            .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("could not spawn uninstall helper: {e}"))?;
        Ok(UninstallMode::PortableScript)
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = exe_dir;
        use std::process::{Command, Stdio};

        let pid = std::process::id();
        let script = build_portable_cleanup_script(pid, &exe_path, &data_dirs, delete_data);
        let script_path = std::env::temp_dir().join(format!("gunwale-uninstall-{pid}.sh"));
        std::fs::write(&script_path, script)
            .map_err(|e| format!("could not write uninstall helper {}: {e}", script_path.display()))?;

        crate::platform::update::as_launched(&mut Command::new("/bin/sh"))
            .arg(&script_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("could not spawn uninstall helper: {e}"))?;
        Ok(UninstallMode::UnixCleanup)
    }
}

#[cfg(target_os = "windows")]
fn read_registry_string(root: windows::Win32::System::Registry::HKEY, subkey: &str, name: &str) -> Option<String> {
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

#[cfg(target_os = "windows")]
fn find_registered_uninstaller_windows() -> Option<PathBuf> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let subkey = uninstall_subkey();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if let Some(loc) = read_registry_string(root, &subkey, "InstallLocation") {
            let candidate = PathBuf::from(loc).join("uninstall.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
        if let Some(cmd) = read_registry_string(root, &subkey, "UninstallString")
            && let Some(candidate) = parse_uninstall_exe_from_command(&cmd)
            && candidate.is_file()
        {
            return Some(candidate);
        }
    }
    None
}

#[cfg(not(target_os = "windows"))]
fn find_registered_uninstaller_windows() -> Option<PathBuf> {
    None
}

#[cfg(target_os = "windows")]
pub fn detect_windows_install_mode() -> Option<String> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let subkey = uninstall_subkey();
    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        if let Some(mode) = read_registry_string(root, &subkey, "InstallMode") {
            return Some(mode);
        }
    }
    None
}

#[cfg(not(target_os = "windows"))]
pub fn detect_windows_install_mode() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nsis_args_encode_remove_data_and_install_mode() {
        assert_eq!(build_nsis_args_with_mode(true, None), vec!["/REMOVE_DATA=1"]);
        assert_eq!(build_nsis_args_with_mode(false, None), vec!["/REMOVE_DATA=0"]);
        assert_eq!(
            build_nsis_args_with_mode(true, Some("CurrentUser")),
            vec!["/REMOVE_DATA=1", "/CurrentUser"]
        );
        assert_eq!(
            build_nsis_args_with_mode(false, Some("AllUsers")),
            vec!["/REMOVE_DATA=0", "/AllUsers"]
        );
        assert_eq!(build_nsis_args_with_mode(false, Some("Bogus")), vec!["/REMOVE_DATA=0"]);
    }

    #[test]
    fn parse_uninstall_command_extracts_executable() {
        assert_eq!(
            parse_uninstall_exe_from_command(r#""C:\Program Files\Gunwale\uninstall.exe" /AllUsers"#),
            Some(PathBuf::from(r"C:\Program Files\Gunwale\uninstall.exe"))
        );
        assert_eq!(
            parse_uninstall_exe_from_command(r"C:\Gunwale\uninstall.exe /CurrentUser"),
            Some(PathBuf::from(r"C:\Gunwale\uninstall.exe"))
        );
        assert_eq!(parse_uninstall_exe_from_command("   "), None);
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

    #[test]
    fn windows_cleanup_script_respects_delete_data_and_guards_roots() {
        #[cfg(target_os = "windows")]
        let (exe, data, root) = (
            PathBuf::from(r"C:\Users\alice\Apps\Gunwale\gunwale.exe"),
            PathBuf::from(r"C:\Users\alice\AppData\Roaming\Gunwale Project\Gunwale"),
            PathBuf::from(r"C:\"),
        );
        #[cfg(not(target_os = "windows"))]
        let (exe, data, root) = (
            PathBuf::from("/opt/gunwale/gunwale"),
            PathBuf::from("/home/alice/.config/Gunwale"),
            PathBuf::from("/"),
        );

        let keep = build_windows_cleanup_script(4242, &exe, &[data.clone(), root.clone()], false);
        assert!(keep.contains("PID eq 4242"));
        assert!(keep.contains("del /f /q \"%~f0\""));
        assert!(!keep.contains(&data.to_string_lossy().to_string()), "delete_data=false must keep data dirs");
        assert!(keep.contains(&exe.to_string_lossy().to_string()));

        let wipe = build_windows_cleanup_script(4242, &exe, &[data.clone(), root], true);
        assert!(wipe.contains(&format!("rmdir /s /q \"{}\"", data.to_string_lossy())));
        assert!(!wipe.contains("rmdir /s /q \"C:\\\""), "root path must never be emitted");
        assert!(!wipe.contains("rmdir /s /q \"/\""), "root path must never be emitted");
    }

    #[test]
    fn unix_cleanup_script_respects_delete_data_and_macos_bundles() {
        #[cfg(not(target_os = "windows"))]
        {
            let exe = PathBuf::from("/Users/alice/Applications/Gunwale.app/Contents/MacOS/gunwale");
            let data = PathBuf::from("/Users/alice/Library/Application Support/Gunwale");
            let root = PathBuf::from("/");

            let keep = build_unix_cleanup_script(999, &exe, &[data.clone(), root.clone()], false);
            assert!(keep.contains("kill -0 999"));
            assert!(!keep.contains("Application Support/Gunwale"));
            assert!(keep.contains("rm -rf -- '/Users/alice/Applications/Gunwale.app'"));
            assert!(keep.contains("rm -f -- \"$0\""));

            let wipe = build_unix_cleanup_script(999, &exe, &[data, root], true);
            assert!(wipe.contains("rm -rf -- '/Users/alice/Library/Application Support/Gunwale'"));
            assert!(!wipe.contains("rm -rf -- '/'"));
        }
    }

    #[test]
    fn find_installed_uninstaller_detects_sibling_file() {
        let dir = tempfile::tempdir().unwrap();
        let uninst = dir.path().join("uninstall.exe");
        std::fs::write(&uninst, b"stub").unwrap();
        assert_eq!(find_installed_uninstaller(dir.path()), Some(uninst));
    }
}
