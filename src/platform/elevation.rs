//! A browser that the person did not mean to run as administrator.
//!
//! The installer, or a terminal, can start it with administrator rights. The engine gives them up
//! for its own processes, which then belong to the Explorer instead of the browser; the file field of
//! a page opens no dialog and reports a cancelled choice; links from other programs can't reach the
//! browser, and files can't be dropped on it. Chrome and Edge start again as the person too.

/// Start again with the rights of the person's desktop. Returns true when that worked and this
/// process should end.
#[cfg(not(target_os = "windows"))]
pub fn relaunch_as_person() -> std::io::Result<bool> {
    Ok(false)
}

#[cfg(target_os = "windows")]
pub use windows_impl::relaunch as relaunch_as_person;

#[cfg(target_os = "windows")]
mod windows_impl {
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Security::{
        DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, TOKEN_ACCESS_MASK, TOKEN_ADJUST_DEFAULT,
        TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_ELEVATION_TYPE, TOKEN_QUERY,
        TokenElevationType, TokenElevationTypeFull, TokenPrimary,
    };
    use windows::Win32::System::Environment::GetCommandLineW;
    use windows::Win32::System::Threading::{
        CREATE_UNICODE_ENVIRONMENT, CREATE_PROCESS_LOGON_FLAGS, CreateProcessWithTokenW, GetCurrentProcess, OpenProcess,
        OpenProcessToken, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, STARTUPINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, GetShellWindow, GetWindowThreadProcessId};
    use windows::core::{HSTRING, PCWSTR, PWSTR};

    fn raw(handle: &OwnedHandle) -> HANDLE {
        HANDLE(handle.as_raw_handle())
    }

    fn token_of(process: HANDLE, access: TOKEN_ACCESS_MASK) -> io::Result<OwnedHandle> {
        let mut token = HANDLE::default();
        // SAFETY: a live process handle; the new handle has one owner from here on.
        unsafe {
            OpenProcessToken(process, access, &mut token)?;
            Ok(OwnedHandle::from_raw_handle(token.0))
        }
    }

    /// Whether the rights come from the question "Do you want to allow this app to make changes?".
    /// Where Windows never asks (the built-in administrator), everything of the person runs so.
    fn is_raised(token: &OwnedHandle) -> io::Result<bool> {
        let mut kind = TOKEN_ELEVATION_TYPE::default();
        let mut size = 0;
        // SAFETY: the buffer is as large as it says.
        unsafe {
            GetTokenInformation(
                raw(token),
                TokenElevationType,
                Some((&raw mut kind).cast()),
                size_of::<TOKEN_ELEVATION_TYPE>() as u32,
                &mut size,
            )?;
        }
        Ok(kind == TokenElevationTypeFull)
    }

    pub fn relaunch() -> io::Result<bool> {
        // SAFETY: the pseudo handle of this process is always valid.
        if !is_raised(&token_of(unsafe { GetCurrentProcess() }, TOKEN_QUERY)?)? {
            return Ok(false);
        }
        // The desktop runs as the person, without administrator rights.
        // SAFETY: plain calls; every handle gets one owner.
        let desktop = unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(GetShellWindow(), Some(&mut pid));
            if pid == 0 {
                return Err(io::Error::other("no desktop"));
            }
            OwnedHandle::from_raw_handle(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?.0)
        };
        let token = token_of(raw(&desktop), TOKEN_QUERY | TOKEN_DUPLICATE)?;
        if is_raised(&token)? {
            return Ok(false);
        }
        let mut copy = HANDLE::default();
        // SAFETY: `token` is live; the copy gets one owner.
        let copy = unsafe {
            DuplicateTokenEx(
                raw(&token),
                TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT | TOKEN_ADJUST_SESSIONID,
                None,
                SecurityImpersonation,
                TokenPrimary,
                &mut copy,
            )?;
            OwnedHandle::from_raw_handle(copy.0)
        };

        let program = HSTRING::from(std::env::current_exe()?.as_os_str());
        // SAFETY: the command line of this process, which lives as long as it.
        let given = unsafe { GetCommandLineW() };
        // SAFETY: the same text, which ends in zero.
        let mut command: Vec<u16> = unsafe { given.as_wide() }.iter().copied().chain([0]).collect();
        let environment = environment_block(std::env::vars_os());
        let folder = std::env::current_dir().ok().map(|d| HSTRING::from(d.as_os_str()));
        let start = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut started = PROCESS_INFORMATION::default();
        // SAFETY: every buffer lives until the call returns and ends in zero; the handles get owners.
        unsafe {
            CreateProcessWithTokenW(
                raw(&copy),
                CREATE_PROCESS_LOGON_FLAGS(0),
                &program,
                Some(PWSTR(command.as_mut_ptr())),
                CREATE_UNICODE_ENVIRONMENT,
                Some(environment.as_ptr().cast()),
                folder.as_ref().map_or(PCWSTR::null(), |f| PCWSTR::from_raw(f.as_ptr())),
                &start,
                &mut started,
            )?;
            drop(OwnedHandle::from_raw_handle(started.hThread.0));
            drop(OwnedHandle::from_raw_handle(started.hProcess.0));
            // Its window opens in front, as this one's would have.
            let _ = AllowSetForegroundWindow(started.dwProcessId);
        }
        Ok(true)
    }

    /// `NAME=value` texts, each ending in zero, and one more zero.
    fn environment_block(vars: impl Iterator<Item = (impl AsRef<OsStr>, impl AsRef<OsStr>)>) -> Vec<u16> {
        let mut block = Vec::new();
        for (name, value) in vars {
            block.extend(name.as_ref().encode_wide());
            block.push(u16::from(b'='));
            block.extend(value.as_ref().encode_wide());
            block.push(0);
        }
        block.push(0);
        block
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn the_environment_goes_along() {
            let block = super::environment_block([("A", "1"), ("LONG_NAME", "ção")].into_iter());
            assert_eq!(String::from_utf16(&block).unwrap(), "A=1\0LONG_NAME=ção\0\0");
        }

        /// Test runs are not raised, or have a desktop that is not.
        #[test]
        fn asking_twice_is_harmless() {
            let token = super::token_of(unsafe { super::GetCurrentProcess() }, super::TOKEN_QUERY).unwrap();
            assert!(super::is_raised(&token).is_ok());
        }
    }
}
