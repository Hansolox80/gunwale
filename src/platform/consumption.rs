//! The memory of every process of this program, read once when it is asked for. Can take some milliseconds
//! for each process: never on the thread of the window.

#[cfg(target_os = "linux")]
pub use linux::processes;
#[cfg(target_os = "macos")]
pub use macos::processes;
#[cfg(windows)]
pub use windows_tree::processes;
#[cfg(windows)]
pub(super) use windows_tree::{command_line, kind_of};

#[cfg(target_os = "linux")]
mod linux {
    use std::fs;

    use crate::consumption::{Kind, Process, tree};

    /// The kernel keeps 15 letters of a name.
    fn kind_of(name: &str) -> Option<Kind> {
        match name {
            _ if name.starts_with("WebKitWeb") => Some(Kind::Pages),
            _ if name.starts_with("WebKitGPU") => Some(Kind::Graphics),
            _ if name.starts_with("WebKit") => Some(Kind::Services),
            // What WebKit's sandbox starts, where a distribution turns it on.
            "bwrap" | "xdg-dbus-proxy" => Some(Kind::Services),
            _ => None,
        }
    }

    /// `engine` is of no use here: they are all our children.
    pub fn processes(_engine: Option<u32>) -> Vec<Process> {
        let us = std::process::id();
        let mut all = Vec::new();
        for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Some(id) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
            let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else { continue };
            let Some((name, parent)) = super::super::linux_engine_end::name_and_parent(&stat) else { continue };
            all.push((id, parent as u32, kind_of(name)));
        }
        let engine = tree(&all, &[us], Option::is_some).into_iter().filter_map(|(id, kind)| Some((id, kind?)));
        engine.chain([(us, Kind::Own)]).filter_map(|(id, kind)| memory(id, kind)).collect()
    }

    /// What it has alone, and its part of what it shares with others (PSS).
    fn memory(process: u32, kind: Kind) -> Option<Process> {
        let all = fs::read_to_string(format!("/proc/{process}/smaps_rollup")).ok()?;
        let mb = |name: &str| {
            let line = all.lines().find_map(|line| line.strip_prefix(name))?;
            Some(line.split_whitespace().next()?.parse::<f32>().ok()? / 1024.0)
        };
        let ram = mb("Pss:")?;
        Some(Process { kind, ram, reserved: mb("SwapPss:").map(|moved| ram + moved) })
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::CStr;

    use crate::consumption::{Kind, Process};

    /// `engine` is of no use here: the system starts them, and knows for which program.
    pub fn processes(_engine: Option<u32>) -> Vec<Process> {
        let us = std::process::id() as libc::pid_t;
        let own = memory(us, Kind::Own);
        let Some(program_of) = responsible() else { return own.into_iter().collect() };
        let mut ids = vec![0 as libc::pid_t; 16 * 1024];
        // SAFETY: the buffer is as large as it says. The answer is how many numbers were written.
        let count = unsafe { libc::proc_listallpids(ids.as_mut_ptr().cast(), size_of_val(ids.as_slice()) as i32) };
        ids.truncate(usize::try_from(count).unwrap_or(0));
        // SAFETY: plain numbers.
        let ours = unsafe { program_of(us) };
        let engine = ids.into_iter().filter(|&id| id > 0 && id != us).filter_map(|id| {
            let kind = kind_of(&name_of(id)?)?;
            // SAFETY: as above.
            (unsafe { program_of(id) } == ours).then_some((id, kind))
        });
        own.into_iter().chain(engine.filter_map(|(id, kind)| memory(id, kind))).collect()
    }

    fn kind_of(name: &str) -> Option<Kind> {
        let part = name.strip_prefix("com.apple.WebKit.")?;
        Some(match part {
            _ if part.starts_with("WebContent") => Kind::Pages,
            _ if part.starts_with("GPU") => Kind::Graphics,
            _ => Kind::Services,
        })
    }

    /// The program for which the system runs a process, as the Activity Monitor groups them. It is in the
    /// library of the system and in no header, so it may be gone one day.
    fn responsible() -> Option<unsafe extern "C" fn(libc::pid_t) -> libc::pid_t> {
        // SAFETY: the name ends with a zero. The function has had this form since macOS 10.14.
        unsafe {
            let found = libc::dlsym(libc::RTLD_DEFAULT, c"responsibility_get_pid_responsible_for_pid".as_ptr());
            (!found.is_null()).then(|| std::mem::transmute::<*mut libc::c_void, unsafe extern "C" fn(libc::pid_t) -> libc::pid_t>(found))
        }
    }

    fn name_of(process: libc::pid_t) -> Option<String> {
        let mut name = [0u8; 128];
        // SAFETY: at most as many bytes as there is room for.
        let length = unsafe { libc::proc_name(process, name.as_mut_ptr().cast(), name.len() as u32) };
        (length > 0).then(|| CStr::from_bytes_until_nul(&name).map(|name| name.to_string_lossy().into_owned()).unwrap_or_default())
    }

    /// The number of the Activity Monitor. It has in it what the system made smaller or moved to the disk.
    fn memory(process: libc::pid_t, kind: Kind) -> Option<Process> {
        super::super::macos::footprint_mb(process).map(|ram| Process { kind, ram, reserved: None })
    }
}

#[cfg(windows)]
mod windows_tree {
    use windows::Wdk::System::Threading::{NtQueryInformationProcess, PROCESSINFOCLASS};
    use windows::Win32::Foundation::{CloseHandle, HANDLE, UNICODE_STRING};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX, PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    use crate::consumption::{Kind, Process, tree};

    const ENGINE: &str = "msedgewebview2.exe";

    /// `engine`: the main process of the engine. Windows can start it through the Explorer, so it is not
    /// always our child.
    pub fn processes(engine: Option<u32>) -> Vec<Process> {
        let us = std::process::id();
        let roots: Vec<u32> = engine.into_iter().chain([us]).collect();
        let found = tree(&all(), &roots, |is_engine| *is_engine).into_iter().map(|(id, _)| id);
        found.map(|id| (id, None)).chain([(us, Some(Kind::Own))]).filter_map(|(id, kind)| memory(id, kind)).collect()
    }

    /// Every process with its parent, and whether it is one of the engine.
    fn all() -> Vec<(u32, u32, bool)> {
        let mut found = Vec::new();
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        // SAFETY: the list lives until `CloseHandle`, and `entry` says how large it is.
        unsafe {
            let Ok(list) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return found };
            let mut more = Process32FirstW(list, &mut entry);
            while more.is_ok() {
                let length = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..length]);
                found.push((entry.th32ProcessID, entry.th32ParentProcessID, name.eq_ignore_ascii_case(ENGINE)));
                more = Process32NextW(list, &mut entry);
            }
            let _ = CloseHandle(list);
        }
        found
    }

    /// The RAM is what the Task Manager shows (private working set). Windows 10 before 22H2 doesn't tell
    /// it so easily: what the process asked for stands in its place then, which is more.
    fn memory(process: u32, kind: Option<Kind>) -> Option<Process> {
        let mut now = PROCESS_MEMORY_COUNTERS_EX2::default();
        // SAFETY: the handle lives until `CloseHandle`, and each call gets the size of what it fills. The
        // older structure is the start of the newer one.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
            let ask = |size: usize, now: &mut PROCESS_MEMORY_COUNTERS_EX2| {
                GetProcessMemoryInfo(handle, (&raw mut *now).cast(), size as u32).is_ok() && now.PrivateUsage > 0
            };
            let read = ask(size_of::<PROCESS_MEMORY_COUNTERS_EX2>(), &mut now)
                || ask(size_of::<PROCESS_MEMORY_COUNTERS_EX>(), &mut now);
            let kind = kind.unwrap_or_else(|| kind_of(&command_line(handle).unwrap_or_default()));
            let _ = CloseHandle(handle);
            let mb = |bytes: usize| (bytes as f64 / 1_048_576.0) as f32;
            let reserved = read.then(|| mb(now.PrivateUsage))?;
            let ram = Some(now.PrivateWorkingSetSize).filter(|&bytes| bytes > 0).map_or(reserved, mb);
            Some(Process { kind, ram, reserved: Some(reserved) })
        }
    }

    /// The engine says it on the command line.
    pub fn kind_of(command: &str) -> Kind {
        let has = |word: &str| command.split_ascii_whitespace().any(|part| part == word);
        match () {
            () if has("--extension-process") => Kind::Extensions,
            () if has("--type=renderer") => Kind::Pages,
            () if has("--type=gpu-process") => Kind::Graphics,
            () => Kind::Services,
        }
    }

    /// The command line of a process.
    ///
    /// # Safety
    /// `process` is open.
    pub unsafe fn command_line(process: HANDLE) -> Option<String> {
        const COMMAND_LINE: PROCESSINFOCLASS = PROCESSINFOCLASS(60);
        let mut buffer = vec![0u64; 8 * 1024];
        let size = std::mem::size_of_val(buffer.as_slice()) as u32;
        // SAFETY: Windows writes a `UNICODE_STRING` at the start of the buffer, which is aligned for it, and
        // the text that it points to after it in the same buffer.
        unsafe {
            NtQueryInformationProcess(process, COMMAND_LINE, buffer.as_mut_ptr().cast(), size, &mut 0).ok().ok()?;
            let text = &*buffer.as_ptr().cast::<UNICODE_STRING>();
            (!text.Buffer.is_null())
                .then(|| String::from_utf16_lossy(std::slice::from_raw_parts(text.Buffer.0, usize::from(text.Length) / 2)))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_engine_says_what_a_process_is_for() {
            let of = |more: &str| kind_of(&format!("\"C:\\x y\\msedgewebview2.exe\" {more} --user-data-dir=C:\\p"));
            assert_eq!(of("--type=renderer"), Kind::Pages);
            assert_eq!(of("--type=renderer --extension-process"), Kind::Extensions);
            assert_eq!(of("--type=gpu-process"), Kind::Graphics);
            assert_eq!([of("--type=crashpad-handler"), of("--embedded-browser-webview=1")], [Kind::Services; 2]);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn this_process_is_counted() {
        let own: Vec<_> = super::processes(None).into_iter().filter(|p| p.kind == crate::consumption::Kind::Own).collect();
        assert!(own.len() == 1 && own[0].ram > 0.1, "{own:?}");
    }
}
