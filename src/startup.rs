//! Startup URL validation and cross-platform OS autostart helpers.

use crate::branding;
use crate::navigation;

/// Maximum number of custom startup pages persisted and opened on launch.
pub const MAX_STARTUP_PAGES: usize = 12;

/// Trim, validate, deduplicate, and cap a list of startup page URLs.
///
/// Only `http://`, `https://`, and internal `<PROTOCOL_SCHEME>://` URLs are
/// retained (bare domains such as `example.com` are normalised to `https://`
/// via [`navigation::normalize_url`]).
pub fn sanitize_startup_pages(raw: &[String]) -> Vec<String> {
    let internal_prefix = format!("{}://", branding::PROTOCOL_SCHEME);
    let mut out = Vec::new();
    for entry in raw {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(url) = navigation::normalize_url(trimmed) else {
            continue;
        };
        let allowed =
            url.starts_with("http://") || url.starts_with("https://") || url.starts_with(&internal_prefix);
        if !allowed || out.contains(&url) {
            continue;
        }
        out.push(url);
        if out.len() >= MAX_STARTUP_PAGES {
            break;
        }
    }
    out
}

/// Escape an executable path for a Freedesktop `.desktop` `Exec=` quoted string.
pub(crate) fn escape_desktop_exec_arg(exe_path: &str) -> String {
    let mut out = String::with_capacity(exe_path.len() + 2);
    out.push('"');
    for ch in exe_path.chars() {
        if matches!(ch, '\0' | '\r' | '\n') {
            continue;
        }
        if matches!(ch, '"' | '`' | '$' | '\\') {
            // One for the command, and one more for the file that it stands in, as the specification says.
            out.push_str(r"\\");
        }
        if ch == '\\' {
            out.push('\\');
        }
        if ch == '%' {
            // Alone it stands for the files that are opened.
            out.push('%');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

/// Escape a string for safe inclusion inside an XML text node.
fn escape_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\0' | '\r' | '\n' => {}
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

/// Format a Freedesktop `~/.config/autostart/<APP_ID>.desktop` entry.
pub fn format_linux_autostart_desktop(exe_path: &str) -> String {
    let name = branding::APP_NAME;
    let id = branding::APP_ID;
    let exec = escape_desktop_exec_arg(exe_path.trim());
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name={name}\n\
         Comment=Start {name} on login\n\
         Exec={exec}\n\
         Icon={id}\n\
         Terminal=false\n\
         StartupNotify=false\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

/// Format a macOS `~/Library/LaunchAgents/<APP_ID>.plist` property list.
pub fn format_macos_launch_agent_plist(exe_path: &str) -> String {
    let label = escape_xml(branding::APP_ID);
    let app_name = escape_xml(branding::APP_NAME);
    let exe = escape_xml(exe_path.trim());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
             <key>Label</key>\n\
             <string>{label}</string>\n\
             <key>Comment</key>\n\
             <string>Start {app_name} on login</string>\n\
             <key>ProgramArguments</key>\n\
             <array>\n\
                 <string>{exe}</string>\n\
             </array>\n\
             <key>RunAtLoad</key>\n\
             <true/>\n\
         </dict>\n\
         </plist>\n"
    )
}

/// Format a Windows `HKCU\...\Run` command line for `exe_path`.
///
/// Strips any leading `\\?\` extended-length prefix (`\\?\UNC\` stands for the `\\` of a network
/// path), removes embedded quotes/control characters, quotes the path so spaces always work, and
/// appends `--autostart`.
pub fn format_windows_run_command(exe_path: &str) -> String {
    let stripped: String = exe_path.chars().filter(|c| !matches!(c, '"' | '\r' | '\n' | '\0')).collect();
    let trimmed = stripped.trim();
    let (start, path) = match trimmed.strip_prefix(r"\\?\UNC\") {
        Some(share) => (r"\\", share),
        None => ("", trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed)),
    };
    format!("\"{start}{}\" --autostart", path.trim())
}

/// Whether a Windows `StartupApproved\Run` binary value marks an entry as disabled.
/// Windows stores an odd first byte (e.g. `0x03`) when disabled and even (e.g. `0x02`) when enabled.
#[cfg(any(all(windows, not(feature = "store")), test))]
fn is_startup_approved_disabled_bytes(data: &[u8]) -> bool {
    data.first().is_some_and(|&b| (b & 0x01) != 0)
}

/// Whether the browser is currently registered to launch at OS login.
pub fn is_autostart_enabled() -> bool {
    os::is_autostart_enabled()
}

/// Whether the OS startup manager (e.g. Windows Task Manager / Startup Apps)
/// has disabled the registered autostart entry.
pub fn is_autostart_blocked_by_os() -> bool {
    os::is_autostart_blocked_by_os()
}

/// Register (`enabled = true`) or unregister (`enabled = false`) launch at OS login.
pub fn set_autostart(enabled: bool) -> Result<(), String> {
    os::set_autostart(enabled)
}

/// This copy is being removed, or its settings go back to how they came. An entry that opens another
/// copy stays.
#[cfg(not(feature = "store"))]
pub fn forget_autostart() -> Result<(), String> {
    let Some(entry) = os::entry() else { return Ok(()) };
    let program = program().map_err(|e| e.to_string())?;
    if opens(&entry, &program.to_string_lossy()) { os::set_autostart(false) } else { Ok(()) }
}

/// The entry belongs to the package.
#[cfg(feature = "store")]
pub fn forget_autostart() -> Result<(), String> {
    os::set_autostart(false)
}

/// Whether the entry of the system, as this system writes it, opens `program`.
#[cfg(not(feature = "store"))]
fn opens(entry: &str, program: &str) -> bool {
    if cfg!(target_os = "windows") {
        entry.eq_ignore_ascii_case(&format_windows_run_command(program))
    } else if cfg!(target_os = "macos") {
        entry.contains(&format!("<string>{}</string>", escape_xml(program)))
    } else {
        entry.contains(&escape_desktop_exec_arg(program))
    }
}

/// The file that starts this copy again. An AppImage runs from a folder that is gone when it ends.
pub(crate) fn program() -> std::io::Result<std::path::PathBuf> {
    let exe = std::env::current_exe()?;
    #[cfg(target_os = "linux")]
    if let Some(image) = crate::update_install::own_appimage(&exe) {
        return Ok(image);
    }
    // Windows: the same text whatever way the program was opened.
    Ok(if cfg!(windows) { std::fs::canonicalize(&exe).unwrap_or(exe) } else { exe })
}

// Windows ignores the `Run` key of a packaged program.
#[cfg(all(target_os = "windows", feature = "store"))]
use crate::platform::package as os;

#[cfg(all(target_os = "windows", not(feature = "store")))]
mod os {
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_BINARY, REG_OPTION_NON_VOLATILE, REG_SZ,
        REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW,
    };
    use windows::core::{HSTRING, PCWSTR};

    use crate::branding;

    const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const STARTUP_APPROVED_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

    fn has_run_entry() -> bool {
        let subkey = HSTRING::from(RUN_SUBKEY);
        let value_name = HSTRING::from(branding::APP_NAME);
        let mut hkey = HKEY::default();
        // SAFETY: valid UTF-16 HSTRING and writable HKEY output pointer.
        let open_err = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, Some(0), KEY_READ, &mut hkey) };
        if open_err != ERROR_SUCCESS {
            return false;
        }
        let mut value_type = REG_VALUE_TYPE::default();
        let mut size_bytes: u32 = 0;
        // SAFETY: `hkey` is open; `lpdata` is `None` so Windows only queries type & byte length.
        let query_err = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR::from_raw(value_name.as_ptr()),
                None,
                Some(&mut value_type),
                None,
                Some(&mut size_bytes),
            )
        };
        // SAFETY: `hkey` was opened by `RegOpenKeyExW`.
        let _ = unsafe { RegCloseKey(hkey) };
        query_err == ERROR_SUCCESS && value_type == REG_SZ && size_bytes > 2
    }

    fn is_startup_approved_disabled() -> bool {
        let subkey = HSTRING::from(STARTUP_APPROVED_SUBKEY);
        let value_name = HSTRING::from(branding::APP_NAME);
        let mut hkey = HKEY::default();
        // SAFETY: valid UTF-16 HSTRING and writable HKEY output pointer.
        let open_err = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, Some(0), KEY_READ, &mut hkey) };
        if open_err != ERROR_SUCCESS {
            return false;
        }
        let mut value_type = REG_VALUE_TYPE::default();
        let mut buf = [0u8; 32];
        let mut size_bytes = buf.len() as u32;
        // SAFETY: `hkey` is open and `buf` is valid writable storage of length `size_bytes`.
        let query_err = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR::from_raw(value_name.as_ptr()),
                None,
                Some(&mut value_type),
                Some(buf.as_mut_ptr()),
                Some(&mut size_bytes),
            )
        };
        // SAFETY: `hkey` was opened by `RegOpenKeyExW`.
        let _ = unsafe { RegCloseKey(hkey) };
        if (query_err == ERROR_SUCCESS || query_err == ERROR_MORE_DATA)
            && value_type == REG_BINARY
            && size_bytes >= 1
        {
            let len = (size_bytes as usize).min(buf.len());
            super::is_startup_approved_disabled_bytes(&buf[..len])
        } else {
            false
        }
    }

    fn clear_startup_approved_entry() {
        let subkey = HSTRING::from(STARTUP_APPROVED_SUBKEY);
        let value_name = HSTRING::from(branding::APP_NAME);
        let mut hkey = HKEY::default();
        // SAFETY: valid UTF-16 HSTRING and writable HKEY output pointer.
        let open_err = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, Some(0), KEY_SET_VALUE, &mut hkey) };
        if open_err != ERROR_SUCCESS {
            return;
        }
        // SAFETY: `hkey` is open for `KEY_SET_VALUE`; best-effort cleanup ignoring `ERROR_FILE_NOT_FOUND`.
        let _ = unsafe { RegDeleteValueW(hkey, PCWSTR::from_raw(value_name.as_ptr())) };
        // SAFETY: `hkey` was opened by `RegOpenKeyExW`.
        let _ = unsafe { RegCloseKey(hkey) };
    }

    pub fn entry() -> Option<String> {
        crate::uninstaller::read_registry_string(HKEY_CURRENT_USER, RUN_SUBKEY, branding::APP_NAME)
    }

    pub fn is_autostart_enabled() -> bool {
        has_run_entry() && !is_startup_approved_disabled()
    }

    pub fn is_autostart_blocked_by_os() -> bool {
        has_run_entry() && is_startup_approved_disabled()
    }

    pub fn set_autostart(enabled: bool) -> Result<(), String> {
        let subkey = HSTRING::from(RUN_SUBKEY);
        let value_name = HSTRING::from(branding::APP_NAME);

        if enabled {
            let exe = super::program().map_err(|e| format!("could not locate current executable: {e}"))?;
            let command = super::format_windows_run_command(&exe.to_string_lossy());
            let utf16: Vec<u16> = command.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes: Vec<u8> = utf16.iter().flat_map(|u| u.to_le_bytes()).collect();

            let mut hkey = HKEY::default();
            // SAFETY: valid UTF-16 HSTRING and writable HKEY output pointer.
            let create_err = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    &subkey,
                    Some(0),
                    None,
                    REG_OPTION_NON_VOLATILE,
                    KEY_SET_VALUE,
                    None,
                    &mut hkey,
                    None,
                )
            };
            if create_err != ERROR_SUCCESS {
                return Err(format!("RegCreateKeyExW failed with code {}", create_err.0));
            }
            // SAFETY: `hkey` is open for `KEY_SET_VALUE`; `bytes` is a NUL-terminated UTF-16LE buffer.
            let set_err = unsafe {
                RegSetValueExW(hkey, PCWSTR::from_raw(value_name.as_ptr()), Some(0), REG_SZ, Some(&bytes))
            };
            // SAFETY: `hkey` was opened by `RegCreateKeyExW`.
            let _ = unsafe { RegCloseKey(hkey) };
            if set_err != ERROR_SUCCESS {
                return Err(format!("RegSetValueExW failed with code {}", set_err.0));
            }
            // Remove any stale Windows StartupApproved disabled override so login launch works.
            clear_startup_approved_entry();
            Ok(())
        } else {
            let mut hkey = HKEY::default();
            // SAFETY: valid UTF-16 HSTRING and writable HKEY output pointer.
            let open_err = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, Some(0), KEY_SET_VALUE, &mut hkey) };
            if open_err == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            if open_err != ERROR_SUCCESS {
                return Err(format!("RegOpenKeyExW failed with code {}", open_err.0));
            }
            // SAFETY: `hkey` is open for `KEY_SET_VALUE`.
            let del_err = unsafe { RegDeleteValueW(hkey, PCWSTR::from_raw(value_name.as_ptr())) };
            // SAFETY: `hkey` was opened by `RegOpenKeyExW`.
            let _ = unsafe { RegCloseKey(hkey) };
            if del_err != ERROR_SUCCESS && del_err != ERROR_FILE_NOT_FOUND {
                return Err(format!("RegDeleteValueW failed with code {}", del_err.0));
            }
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
mod os {
    use std::fs;
    use std::io::ErrorKind;
    use std::path::PathBuf;

    use crate::branding;

    fn desktop_file_path() -> Option<PathBuf> {
        let base = directories::BaseDirs::new()?;
        Some(base.config_dir().join("autostart").join(format!("{}.desktop", branding::APP_ID)))
    }

    pub fn entry() -> Option<String> {
        fs::read_to_string(desktop_file_path()?).ok()
    }

    pub fn is_autostart_enabled() -> bool {
        desktop_file_path().is_some_and(|p| p.is_file())
    }

    pub fn is_autostart_blocked_by_os() -> bool {
        false
    }

    pub fn set_autostart(enabled: bool) -> Result<(), String> {
        let path = desktop_file_path().ok_or_else(|| "could not resolve Linux autostart directory".to_string())?;
        if enabled {
            let exe = super::program().map_err(|e| format!("could not locate current executable: {e}"))?;
            let exe_str = exe.to_string_lossy();
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("could not create autostart directory: {e}"))?;
            }
            let contents = super::format_linux_autostart_desktop(&exe_str);
            fs::write(&path, contents).map_err(|e| format!("could not write desktop autostart file: {e}"))?;
        } else if let Err(e) = fs::remove_file(&path)
            && e.kind() != ErrorKind::NotFound
        {
            return Err(format!("could not remove desktop autostart file: {e}"));
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod os {
    use std::fs;
    use std::io::ErrorKind;
    use std::path::PathBuf;

    use crate::branding;

    fn plist_file_path() -> Option<PathBuf> {
        let base = directories::BaseDirs::new()?;
        Some(base.home_dir().join("Library").join("LaunchAgents").join(format!("{}.plist", branding::APP_ID)))
    }

    pub fn entry() -> Option<String> {
        fs::read_to_string(plist_file_path()?).ok()
    }

    pub fn is_autostart_enabled() -> bool {
        plist_file_path().is_some_and(|p| p.is_file())
    }

    pub fn is_autostart_blocked_by_os() -> bool {
        false
    }

    pub fn set_autostart(enabled: bool) -> Result<(), String> {
        let path = plist_file_path().ok_or_else(|| "could not resolve macOS LaunchAgents directory".to_string())?;
        if enabled {
            let exe = super::program().map_err(|e| format!("could not locate current executable: {e}"))?;
            let exe_str = exe.to_string_lossy();
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("could not create LaunchAgents directory: {e}"))?;
            }
            let contents = super::format_macos_launch_agent_plist(&exe_str);
            fs::write(&path, contents).map_err(|e| format!("could not write LaunchAgent plist: {e}"))?;
        } else if let Err(e) = fs::remove_file(&path)
            && e.kind() != ErrorKind::NotFound
        {
            return Err(format!("could not remove LaunchAgent plist: {e}"));
        }
        Ok(())
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
mod os {
    pub fn is_autostart_enabled() -> bool {
        false
    }

    pub fn is_autostart_blocked_by_os() -> bool {
        false
    }

    pub fn set_autostart(_enabled: bool) -> Result<(), String> {
        Err("autostart is not supported on this platform".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_startup_pages_trims_validates_deduplicates_and_caps() {
        let s = branding::PROTOCOL_SCHEME;
        let raw: Vec<String> = vec![
            "  https://example.com  ".into(),
            "https://example.com/".into(), // duplicate after normalization
            "example.org/docs".into(),
            format!("  {s}://settings  "),
            format!("{}://Settings", s.to_uppercase()), // duplicate internal
            "http://localhost:3000/app".into(),
            "file:///etc/passwd".into(),
            "about:blank".into(),
            "javascript:alert(1)".into(),
            "ftp://files.example.com".into(),
            "not a valid url".into(),
            "   ".into(),
        ];

        let sanitized = sanitize_startup_pages(&raw);
        assert_eq!(
            sanitized,
            vec![
                "https://example.com/".to_string(),
                "https://example.org/docs".to_string(),
                format!("{s}://settings"),
                "http://localhost:3000/app".to_string(),
            ]
        );

        // Caps at MAX_STARTUP_PAGES (12).
        let many: Vec<String> = (1..=20).map(|i| format!("https://site{i}.example.com/")).collect();
        let capped = sanitize_startup_pages(&many);
        assert_eq!(capped.len(), MAX_STARTUP_PAGES);
        assert_eq!(capped.first().map(String::as_str), Some("https://site1.example.com/"));
        assert_eq!(capped.last().map(String::as_str), Some("https://site12.example.com/"));
    }

    #[test]
    fn linux_autostart_desktop_formatting() {
        let content = format_linux_autostart_desktop("/usr/local/bin/gunwale");
        assert!(content.starts_with("[Desktop Entry]\n"));
        assert!(content.contains(&format!("Name={}\n", branding::APP_NAME)));
        assert!(content.contains(&format!("Icon={}\n", branding::APP_ID)));
        assert!(content.contains("Exec=\"/usr/local/bin/gunwale\"\n"));
        assert!(content.contains("X-GNOME-Autostart-enabled=true\n"));

        // Escapes quotes, dollar signs, and strips newlines.
        let tricky = format_linux_autostart_desktop("/opt/my \"app\"/$HOME\n/gunwale");
        assert!(tricky.contains(r#"Exec="/opt/my \\"app\\"/\\$HOME/gunwale""#));
        assert!(!tricky.contains("Exec=\"/opt/my \"app\"/$HOME\n/gunwale\""));
        assert_eq!(escape_desktop_exec_arg("/opt/100%u/a"), r#""/opt/100%%u/a""#);
    }

    #[test]
    fn macos_launch_agent_plist_formatting() {
        let content = format_macos_launch_agent_plist("/Applications/Gunwale.app/Contents/MacOS/gunwale");
        assert!(content.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(content.contains(&format!("<string>{}</string>", branding::APP_ID)));
        assert!(content.contains("<string>/Applications/Gunwale.app/Contents/MacOS/gunwale</string>"));
        assert!(content.contains("<key>RunAtLoad</key>"));
        assert!(content.contains("<true/>"));

        // Escapes XML metacharacters.
        let tricky = format_macos_launch_agent_plist("/Users/a&b/<app>/gunwale");
        assert!(tricky.contains("<string>/Users/a&amp;b/&lt;app&gt;/gunwale</string>"));
    }

    #[test]
    fn windows_run_command_formats_unc_spaces_and_quotes() {
        assert_eq!(
            format_windows_run_command(r"D:\Antigravity Projetos\Software\gunwale.exe"),
            r#""D:\Antigravity Projetos\Software\gunwale.exe" --autostart"#
        );
        assert_eq!(
            format_windows_run_command(r"\\?\C:\Program Files\Gunwale\gunwale.exe"),
            r#""C:\Program Files\Gunwale\gunwale.exe" --autostart"#
        );
        assert_eq!(
            format_windows_run_command("  \"\\\\?\\D:\\My Apps\\gunwale.exe\"\r\n\0 "),
            r#""D:\My Apps\gunwale.exe" --autostart"#
        );
        assert_eq!(
            format_windows_run_command(r"\\?\UNC\server\Apps & more\gunwale.exe"),
            r#""\\server\Apps & more\gunwale.exe" --autostart"#
        );
        assert_eq!(
            format_windows_run_command(r"\\server\apps\gunwale.exe"),
            r#""\\server\apps\gunwale.exe" --autostart"#
        );
    }

    #[cfg(not(feature = "store"))]
    #[test]
    fn only_the_entry_of_this_copy_is_forgotten() {
        let (this, other) = if cfg!(windows) {
            (r"\\?\C:\Apps\João & co\gunwale.exe", r"C:\Programs\gunwale.exe")
        } else {
            ("/home/a/$HOME & co/gunwale", "/opt/gunwale")
        };
        let entry = |program: &str| {
            if cfg!(windows) {
                format_windows_run_command(program).to_uppercase()
            } else if cfg!(target_os = "macos") {
                format_macos_launch_agent_plist(program)
            } else {
                format_linux_autostart_desktop(program)
            }
        };
        let ascii = |text: String| text.replace('Ã', "ã");
        assert!(opens(&ascii(entry(this)), this));
        assert!(!opens(&entry(other), this) && !opens(&entry(this), other) && !opens("", this));
    }

    #[test]
    fn startup_approved_bytes_detect_disabled_bit() {
        assert!(!is_startup_approved_disabled_bytes(&[]));
        assert!(!is_startup_approved_disabled_bytes(&[0x02, 0x00, 0x00, 0x00]));
        assert!(is_startup_approved_disabled_bytes(&[0x03, 0x00, 0x00, 0x00]));
        assert!(is_startup_approved_disabled_bytes(&[0x01]));
    }
}
