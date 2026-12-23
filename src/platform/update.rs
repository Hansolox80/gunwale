//! What installing an update needs from each system: running programs quietly, asking for
//! administrator rights, and starting the browser again the way the person had started it.

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::Command;

/// No console window flashes on Windows.
pub fn quiet(command: &mut Command) -> &mut Command {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Outlive this process, also when the terminal it was started from closes.
pub fn detach(command: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    quiet(command)
}

pub fn make_executable(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// The environment this process was started with, without what the browser set for its own engine
/// and what belonged to that one launch. `None` where the browser changes nothing.
pub fn launch_environment() -> Option<Vec<(OsString, OsString)>> {
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::ffi::OsStringExt;
        const ONE_LAUNCH: [&str; 6] =
            ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID", "APPIMAGE", "APPDIR", "ARGV0", "OWD"];
        let raw = std::fs::read("/proc/self/environ").ok()?;
        let vars = raw
            .split(|&b| b == 0)
            .filter_map(|entry| {
                let at = entry.iter().position(|&b| b == b'=')?;
                let name = OsString::from_vec(entry[..at].to_vec());
                (at > 0 && !ONE_LAUNCH.iter().any(|v| name == **v))
                    .then(|| (name, OsString::from_vec(entry[at + 1..].to_vec())))
            })
            .collect();
        Some(vars)
    }
    #[cfg(not(target_os = "linux"))]
    None
}

/// Runs an installer that needs administrator rights and waits for it. Windows asks the person first.
#[cfg(target_os = "windows")]
pub fn run_as_administrator(program: &Path, args: &str) -> io::Result<u32> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{HSTRING, PCWSTR, w};

    let file = HSTRING::from(program.as_os_str());
    let args = HSTRING::from(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR::from_raw(file.as_ptr()),
        lpParameters: PCWSTR::from_raw(args.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: the strings live until the call returns; the process handle is closed once below.
    unsafe {
        ShellExecuteExW(&mut info).map_err(io::Error::other)?;
        if info.hProcess.is_invalid() {
            return Err(io::Error::other("the installer did not start"));
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1;
        let read = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        read.map_err(io::Error::other)?;
        Ok(code)
    }
}

#[cfg(not(target_os = "windows"))]
pub fn run_as_administrator(_program: &Path, _args: &str) -> io::Result<u32> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}
