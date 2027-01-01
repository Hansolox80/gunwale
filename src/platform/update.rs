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

/// Starts a program that is no child of this one: it stays when we end, and nothing of it stays with us
/// when it does (Unix keeps the entry of a child until its parent asks for it).
pub fn start_apart(command: &mut Command) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `fork` and `_exit` are all that runs between the two programs, and both may be used there.
        unsafe {
            command.pre_exec(|| match libc::fork() {
                -1 => Err(io::Error::last_os_error()),
                0 => Ok(()),
                _ => libc::_exit(0),
            });
        }
    }
    let mut started = detach(command).spawn()?;
    #[cfg(unix)]
    let _ = started.wait();
    #[cfg(not(unix))]
    let _ = &mut started;
    Ok(())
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

/// Give a program the environment and the limits this process was started with, without what the browser set for
/// its own engine and what belonged to that one launch. The browser changes nothing elsewhere.
pub fn as_launched(command: &mut Command) -> &mut Command {
    #[cfg(target_os = "linux")]
    if let Ok(raw) = std::fs::read("/proc/self/environ") {
        command.env_clear().envs(launch_environment(&raw));
    }
    #[cfg(target_os = "linux")]
    super::linux::with_files_at_start(command);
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

/// How the application in the folder `bundle` ended, if it did within `limit`. macOS opened it: this
/// process is not its parent. `None` when it goes on, or when there is no telling.
#[cfg(target_os = "macos")]
pub fn opened_app_ended(bundle: &Path, limit: std::time::Duration) -> Option<std::process::ExitStatus> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::process::ExitStatusExt;

    let deadline = std::time::Instant::now() + limit;
    let pid = loop {
        // Only those of this person: of the others nobody tells how they end.
        // SAFETY: it only reads a number of this process.
        let me = unsafe { libc::geteuid() }.to_string();
        let running = Command::new("/bin/ps").args(["-x", "-U", &me, "-o", "pid=,comm="]).output().ok()?;
        let running = String::from_utf8_lossy(&running.stdout);
        if let Some(pid) = process_in(bundle, &running) {
            break pid;
        }
        // It can run from a folder that macOS made for it.
        let runs = running.lines().any(|line| line.trim_end().ends_with(concat!("/", env!("CARGO_PKG_NAME"))));
        if std::time::Instant::now() >= deadline {
            // Never seen in all this time: it ended before anybody looked.
            return (!runs).then(|| ExitStatusExt::from_raw(1 << 8));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let limit = deadline.saturating_duration_since(std::time::Instant::now());
    let wait = libc::timespec { tv_sec: limit.as_secs().cast_signed(), tv_nsec: limit.subsec_nanos().into() };
    let watch = libc::kevent {
        ident: pid,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT | libc::NOTE_EXITSTATUS,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    let mut told = watch;
    // SAFETY: the queue is new and closed at the end; the other pointers are to live values.
    let count = unsafe {
        let queue = libc::kqueue();
        if queue < 0 {
            return None;
        }
        let queue = OwnedFd::from_raw_fd(queue);
        libc::kevent(queue.as_raw_fd(), &raw const watch, 1, &raw mut told, 1, &raw const wait)
    };
    (count == 1 && told.flags & libc::EV_ERROR == 0).then(|| ExitStatusExt::from_raw(told.data as i32))
}

/// The number of the process whose program is in `folder`, in lines of `ps`: `  512 /path/to/program`.
#[cfg(target_os = "macos")]
fn process_in(folder: &Path, running: &str) -> Option<usize> {
    running.lines().find_map(|line| {
        let (pid, program) = line.trim_start().split_once(' ')?;
        Path::new(program.trim()).starts_with(folder).then(|| pid.parse().ok())?
    })
}

/// Elsewhere the program is started by this process, which learns how it ended.
#[cfg(not(target_os = "macos"))]
pub fn opened_app_ended(_bundle: &Path, _limit: std::time::Duration) -> Option<std::process::ExitStatus> {
    None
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
    fn the_engine_may_open_more_files_and_other_programs_as_many_as_before() {
        let allowed = |give: fn(&mut Command) -> &mut Command| {
            let out = give(Command::new("/bin/sh").args(["-c", "ulimit -Sn; ulimit -Hn"])).output().unwrap();
            let text = String::from_utf8(out.stdout).unwrap();
            // "unlimited" is no number.
            text.lines().map(|line| line.parse().unwrap_or(u64::MAX)).collect::<Vec<_>>()
        };
        let most = allowed(|command| command)[1];
        // SAFETY: a valid struct. Fewer files than usual are still enough for the other tests.
        let set = unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &libc::rlimit { rlim_cur: 1000, rlim_max: most }) };
        assert_eq!(set, 0);
        super::super::linux::allow_more_files();
        assert_eq!(allowed(|command| command), [most.min(65_536), most]);
        assert_eq!(allowed(as_launched), [1000, most]);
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_program_is_found_by_its_folder() {
        let running = "    1 /sbin/launchd\n  512 /Applications/An app.app/Contents/MacOS/app\n 9 /Applications/An app.app.old/x\n";
        assert_eq!(process_in(Path::new("/Applications/An app.app"), running), Some(512));
        assert_eq!(process_in(Path::new("/Applications/Other.app"), running), None);
    }

    /// What [`the_end_of_an_app_is_seen`] opens: this file, copied into a folder like an application.
    #[test]
    #[ignore = "ends the process"]
    fn an_app_that_ends() {
        std::thread::sleep(Duration::from_millis(1500));
        std::process::exit(3);
    }

    #[test]
    fn the_end_of_an_app_is_seen() {
        let folder = tempfile::tempdir().unwrap();
        let bundle = folder.path().canonicalize().unwrap().join("Some app.app");
        let program = bundle.join("Contents/MacOS/some app");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        // A shell in between, so that it is no child of this process.
        let opened = Command::new("/bin/sh")
            .args(["-c", "\"$0\" --ignored --exact platform::update::tests::an_app_that_ends >/dev/null 2>&1 &"])
            .arg(&program)
            .status()
            .unwrap();
        assert!(opened.success());
        let deadline = Instant::now() + Duration::from_secs(10);
        let running = || Command::new("/bin/ps").args(["-axo", "pid=,comm="]).output().unwrap().stdout;
        while process_in(&bundle, &String::from_utf8_lossy(&running())).is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(opened_app_ended(&bundle, Duration::from_millis(50)), None, "it still runs");
        let ended = opened_app_ended(&bundle, Duration::from_secs(20)).expect("its end is told");
        assert_eq!(ended.code(), Some(3), "{ended}");
        let gone = opened_app_ended(&bundle, Duration::from_millis(50)).expect("it ended before anybody looked");
        assert!(!gone.success());
    }
}
