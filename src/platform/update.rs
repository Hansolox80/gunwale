//! What installing an update needs from each system: running programs quietly, asking for
//! administrator rights, and starting the browser again the way the person had started it.

#[cfg(target_os = "linux")]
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

/// Give a program the environment this process was started with, without what the browser set for
/// its own engine and what belonged to that one launch. The browser changes nothing elsewhere.
pub fn as_launched(command: &mut Command) -> &mut Command {
    #[cfg(target_os = "linux")]
    if let Ok(raw) = std::fs::read("/proc/self/environ") {
        command.env_clear().envs(launch_environment(&raw));
    }
    #[cfg(target_os = "linux")]
    super::linux::restore_open_files(command);
    command
}

/// `NAME=value` texts, each ending in zero, as the kernel keeps them from the start of a process.
#[cfg(target_os = "linux")]
fn launch_environment(raw: &[u8]) -> impl Iterator<Item = (OsString, OsString)> {
    use std::os::unix::ffi::OsStringExt;
    const ONE_LAUNCH: [&str; 6] =
        ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID", "APPIMAGE", "APPDIR", "ARGV0", "OWD"];
    raw.split(|&b| b == 0).filter_map(|entry| {
        let at = entry.iter().position(|&b| b == b'=')?;
        let name = OsString::from_vec(entry[..at].to_vec());
        (at > 0 && !ONE_LAUNCH.iter().any(|v| name == **v))
            .then(|| (name, OsString::from_vec(entry[at + 1..].to_vec())))
    })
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
        ShellExecuteExW(&mut info).map_err(system_error)?;
        if info.hProcess.is_invalid() {
            return Err(io::Error::other("the installer did not start"));
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1;
        let read = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        read.map_err(system_error)?;
        Ok(code)
    }
}

/// Keeps the number of the error: 1223 means that the person said no to the question of Windows.
#[cfg(target_os = "windows")]
fn system_error(e: windows::core::Error) -> io::Error {
    match windows::Win32::Foundation::WIN32_ERROR::from_error(&e) {
        Some(code) => io::Error::from_raw_os_error(code.0 as i32),
        None => io::Error::other(e),
    }
}

#[cfg(not(target_os = "windows"))]
pub fn run_as_administrator(_program: &Path, _args: &str) -> io::Result<u32> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn programs_get_the_environment_of_the_launch() {
        let raw = b"HOME=/home/a\0GDK_GL=gles\0EMPTY=\0A=b=c\0APPIMAGE=/x\0DESKTOP_STARTUP_ID=1\0=odd\0noise\0";
        let vars: Vec<_> = launch_environment(raw).map(|(n, v)| format!("{n:?}{v:?}").replace('"', " ")).collect();
        assert_eq!(vars, [" HOME  /home/a ", " GDK_GL  gles ", " EMPTY   ", " A  b=c "]);
    }

    #[test]
    fn what_was_set_since_the_launch_stays_here() {
        let mut command = Command::new("env");
        // As if this process had set it: a child gets it only through the command.
        command.env("GDK_GL", "disable").env("__EGL_VENDOR_LIBRARY_FILENAMES", "/x.json");
        let out = as_launched(&mut command).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("PATH="), "{text}");
        assert!(!text.contains("__EGL_VENDOR_LIBRARY_FILENAMES") && !text.contains("GDK_GL=disable"), "{text}");
    }

    #[test]
    fn web_processes_get_more_open_files_and_other_programs_do_not() {
        let limit = |command: &mut Command| {
            let out = command.args(["-c", "ulimit -Sn"]).output().unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_owned()
        };
        let before = limit(&mut Command::new("sh"));
        crate::platform::linux::raise_open_files();
        let most = String::from_utf8(Command::new("sh").args(["-c", "ulimit -Hn"]).output().unwrap().stdout).unwrap();
        if let (Ok(before), Ok(most)) = (before.parse::<u64>(), most.trim().parse::<u64>()) {
            assert_eq!(limit(&mut Command::new("sh")), before.max(most.min(65_536)).to_string());
        }
        assert_eq!(limit(as_launched(&mut Command::new("sh"))), before);
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use windows::Win32::Foundation::{ERROR_CANCELLED, ERROR_VIRUS_INFECTED};

    #[test]
    fn errors_of_windows_keep_their_number() {
        for code in [ERROR_CANCELLED, ERROR_VIRUS_INFECTED] {
            assert_eq!(super::system_error(code.into()).raw_os_error(), Some(code.0 as i32));
        }
    }
}
