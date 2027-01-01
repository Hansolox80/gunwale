//! The private local channel between copies of the browser that use the same
//! profile (see `launch.rs`): a Unix socket, or a named pipe on Windows. Both
//! are reachable only by the user who owns the profile.

#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
pub use windows_pipe::*;

#[cfg(unix)]
mod unix {
    use std::fs;
    use std::io;
    use std::os::unix::fs::PermissionsExt;
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use crate::launch::OtherProgram;

    const SOCKET_FILE: &str = "instance.sock";
    /// Socket paths are limited to about 100 bytes, less than a path may have.
    const MAX_SOCKET_PATH: usize = 100;

    pub struct InstanceListener(UnixListener);

    fn socket_path(profile: &Path) -> PathBuf {
        let path = profile.join(SOCKET_FILE);
        if path.as_os_str().len() <= MAX_SOCKET_PATH {
            return path;
        }
        short_dir().map_or(path, |dir| dir.join(format!("{}.sock", super::channel_name(profile))))
    }

    /// A folder with a short path in which nobody else can put anything.
    #[cfg(not(target_os = "macos"))]
    fn short_dir() -> Option<PathBuf> {
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
    }

    /// The system makes one for each person, `/var/folders/…/0/`, and doesn't clean it as it does the
    /// one for temporary files.
    #[cfg(target_os = "macos")]
    fn short_dir() -> Option<PathBuf> {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let mut path = [0u8; libc::PATH_MAX as usize];
        // SAFETY: it writes at most as many bytes as the buffer has, and says how many it wanted.
        let len = unsafe { libc::confstr(libc::_CS_DARWIN_USER_DIR, path.as_mut_ptr().cast(), path.len()) };
        // The zero at the end is counted.
        let path = path.get(..len.checked_sub(1)?).filter(|path| !path.is_empty())?;
        Some(PathBuf::from(OsStr::from_bytes(path)))
    }

    impl InstanceListener {
        /// Call only while holding the profile lock: a socket left by a crash is replaced.
        pub fn bind(profile: &Path) -> io::Result<Self> {
            let path = socket_path(profile);
            let _ = fs::remove_file(&path);
            let listener = UnixListener::bind(&path)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            Ok(Self(listener))
        }

        pub fn accept(&mut self) -> io::Result<InstanceStream> {
            Ok(InstanceStream(self.0.accept()?.0))
        }
    }

    /// One connection.
    pub struct InstanceStream(UnixStream);

    impl InstanceStream {
        /// Like `read`, but waits at most `limit`.
        pub fn read_within(&mut self, buf: &mut [u8], limit: Duration) -> io::Result<usize> {
            self.0.set_read_timeout(Some(limit))?;
            self.0.read(buf)
        }

        /// The program at the other end.
        #[cfg(not(target_os = "macos"))]
        pub fn program(&self) -> Option<OtherProgram> {
            use std::os::fd::AsRawFd;
            use std::os::unix::ffi::OsStrExt;
            let mut who = libc::ucred { pid: 0, uid: 0, gid: 0 };
            let mut size = size_of::<libc::ucred>() as libc::socklen_t;
            // SAFETY: the socket is open, and the call writes at most `size` bytes into `who`.
            let asked = unsafe {
                let place = (&raw mut who).cast();
                libc::getsockopt(self.0.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, place, &mut size)
            };
            if asked != 0 || who.pid <= 0 {
                return None;
            }
            let process = PathBuf::from(format!("/proc/{}", who.pid));
            let file = process.join("exe");
            let from_image = fs::read(process.join("environ")).ok().and_then(|all| {
                let line = all.split(|&b| b == 0).find_map(|line| line.strip_prefix(b"APPIMAGE="))?;
                Some(PathBuf::from(std::ffi::OsStr::from_bytes(line)))
            });
            let shown = from_image.or_else(|| fs::read_link(&file).ok())?;
            Some(OtherProgram { file, shown })
        }

        #[cfg(target_os = "macos")]
        pub fn program(&self) -> Option<OtherProgram> {
            use std::os::fd::AsRawFd;
            use std::os::unix::ffi::OsStrExt;
            let mut pid: libc::pid_t = 0;
            let mut size = size_of::<libc::pid_t>() as libc::socklen_t;
            let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
            // SAFETY: the socket is open; both calls write at most as much as they are told there is room for.
            let length = unsafe {
                let place = (&raw mut pid).cast();
                if libc::getsockopt(self.0.as_raw_fd(), libc::SOL_LOCAL, libc::LOCAL_PEERPID, place, &mut size) != 0 {
                    return None;
                }
                libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32)
            };
            let file = PathBuf::from(std::ffi::OsStr::from_bytes(path.get(..usize::try_from(length).ok()?)?));
            // What the person sees is the `.app`.
            let bundle = file.ancestors().find(|dir| dir.extension().is_some_and(|ending| ending == "app"));
            let shown = bundle.unwrap_or(&file).to_path_buf();
            (length > 0).then_some(OtherProgram { file, shown })
        }

        /// What was written stays there for the other side, also once this one is closed.
        pub fn until_read(&mut self, _limit: Duration) {}
    }

    impl Read for InstanceStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for InstanceStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }

    pub fn connect_instance(profile: &Path) -> io::Result<InstanceStream> {
        UnixStream::connect(socket_path(profile)).map(InstanceStream)
    }

    #[cfg(test)]
    mod tests {
        use std::os::unix::fs::MetadataExt;

        use super::*;

        #[test]
        fn a_profile_with_a_long_path_is_reached_too() {
            let short = short_dir();
            #[cfg(target_os = "macos")]
            assert!(short.is_some(), "the system has one for each person");
            let Some(short) = short else { return };
            let (dir, folder) = (tempfile::tempdir().unwrap(), fs::metadata(&short).unwrap());
            let profile = dir.path().join("a".repeat(MAX_SOCKET_PATH));
            fs::create_dir(&profile).unwrap();
            assert_eq!(folder.uid(), fs::metadata(&profile).unwrap().uid());
            assert_eq!(folder.mode() & 0o022, 0, "others can't write in {}", short.display());
            let _first = InstanceListener::bind(&profile).unwrap();
            assert!(connect_instance(&profile).is_ok());
            let socket = socket_path(&profile);
            assert_ne!(socket, socket_path(&profile.join("another")), "each profile has its own");
            assert!(socket.starts_with(&short) && socket.as_os_str().len() <= MAX_SOCKET_PATH, "{}", socket.display());
            fs::remove_file(socket).unwrap();
        }
    }
}

#[cfg(windows)]
mod windows_pipe {
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use aes_gcm::aead::Generate;
    use windows::Win32::Foundation::{
        ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, LocalFree,
    };
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SDDL_REVISION_1,
        SE_KERNEL_OBJECT,
    };
    use windows::Win32::Security::{
        GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, TOKEN_QUERY,
        TOKEN_USER, TokenUser,
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    };
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, PeekNamedPipe,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows::core::{HSTRING, PWSTR};

    use crate::launch::OtherProgram;

    /// The name of the pipe, in the folder of the profile. Pipes have one list for the whole computer:
    /// another person could take a name that they can guess, and get the addresses that are opened.
    const NAME_FILE: &str = "instance.pipe";

    /// How long the pipe may be busy: for a moment after each connection, until there is a new end.
    const BUSY_LIMIT: Duration = Duration::from_millis(250);

    pub struct InstanceListener {
        name: HSTRING,
        who: OnlyMe,
        /// The pipe end the next copy connects to.
        next: File,
    }

    /// One connection. Closing a pipe discards what the other side has not read yet: see `until_read`.
    pub struct InstanceStream(File);

    impl InstanceStream {
        /// Like `read`, but waits at most `limit`. A pipe has no such thing of its own.
        pub fn read_within(&mut self, buf: &mut [u8], limit: Duration) -> io::Result<usize> {
            let deadline = Instant::now() + limit;
            loop {
                let mut ready = 0u32;
                // SAFETY: the handle is open while `self` lives and `ready` outlives the call.
                unsafe { PeekNamedPipe(HANDLE(self.0.as_raw_handle()), None, 0, None, Some(&mut ready), None) }?;
                if ready > 0 {
                    return self.0.read(buf);
                }
                if Instant::now() >= deadline {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// The program at the other end.
        pub fn program(&self) -> Option<OtherProgram> {
            let mut id = 0;
            let mut path = [0u16; 1024];
            let mut length = path.len() as u32;
            // SAFETY: the pipe is open, the handle of the process gets one owner, and `path` is as long as it says.
            unsafe {
                GetNamedPipeServerProcessId(HANDLE(self.0.as_raw_handle()), &mut id).ok()?;
                let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
                let _process = OwnedHandle::from_raw_handle(process.0);
                QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length).ok()?;
            }
            let file = PathBuf::from(String::from_utf16_lossy(path.get(..length as usize)?));
            Some(OtherProgram { shown: file.clone(), file })
        }

        /// Waits until the other side has gone, which it does once it has the answer, or for `limit`.
        pub fn until_read(&mut self, limit: Duration) {
            let deadline = Instant::now() + limit;
            // SAFETY: the handle is open while `self` lives, and nothing is written.
            while unsafe { PeekNamedPipe(HANDLE(self.0.as_raw_handle()), None, 0, None, None, None) }.is_ok()
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    impl Read for InstanceStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for InstanceStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }

        /// Nothing waits here: `FlushFileBuffers` would until the other side has read it all, for good
        /// when it never does.
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn new_name() -> String {
        format!("{}-{:016x}{:016x}", crate::branding::APP_ID, u64::generate(), u64::generate())
    }

    fn pipe_path(name: &str) -> String {
        format!(r"\\.\pipe\{name}")
    }

    /// The account of a security id as Windows writes it, `S-1-5-21-…`.
    ///
    /// # Safety
    /// `sid` is valid.
    unsafe fn account(sid: PSID) -> io::Result<String> {
        let mut text = PWSTR::null();
        // SAFETY: the text belongs to us and is freed once it was copied.
        unsafe {
            ConvertSidToStringSidW(sid, &mut text)?;
            let account = text.to_string();
            LocalFree(Some(HLOCAL(text.0.cast())));
            account.map_err(io::Error::other)
        }
    }

    /// The account that this process runs as.
    fn own_account() -> io::Result<String> {
        let mut token = HANDLE::default();
        // As large as an id can be, and laid out for the structure in front of it.
        let mut user = [0u64; 32];
        let mut size = 0;
        // SAFETY: the handle gets one owner; the buffer is as large as it says and outlives its pointers.
        unsafe {
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
            let _token = OwnedHandle::from_raw_handle(token.0);
            let (buffer, length) = (user.as_mut_ptr().cast(), size_of_val(&user) as u32);
            GetTokenInformation(token, TokenUser, Some(buffer), length, &mut size)?;
            account((*user.as_ptr().cast::<TOKEN_USER>()).User.Sid)
        }
    }

    /// Whose pipe this is. Nobody can make one that belongs to another person.
    fn owner(pipe: &File) -> io::Result<String> {
        let (mut sid, mut descriptor) = (PSID::default(), PSECURITY_DESCRIPTOR::default());
        // SAFETY: an open handle; `sid` points into the descriptor, which is freed after its last use.
        unsafe {
            let handle = HANDLE(pipe.as_raw_handle());
            let what = OWNER_SECURITY_INFORMATION;
            GetSecurityInfo(handle, SE_KERNEL_OBJECT, what, Some(&mut sid), None, None, None, Some(&mut descriptor))
                .ok()?;
            let owner = account(sid);
            LocalFree(Some(HLOCAL(descriptor.0)));
            owner
        }
    }

    /// Lets the person use what is made with it, and nobody else.
    struct OnlyMe(PSECURITY_DESCRIPTOR);

    // SAFETY: memory that nothing changes, freed once.
    unsafe impl Send for OnlyMe {}

    impl OnlyMe {
        fn new() -> io::Result<Self> {
            let me = own_account()?;
            let rules = HSTRING::from(format!("O:{me}D:P(A;;GA;;;{me})"));
            let mut descriptor = PSECURITY_DESCRIPTOR::default();
            // SAFETY: the text outlives the call, and the descriptor is freed with `self`.
            unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(&rules, SDDL_REVISION_1, &mut descriptor, None)?;
            }
            Ok(Self(descriptor))
        }
    }

    impl Drop for OnlyMe {
        fn drop(&mut self) {
            // SAFETY: Windows made it for us with `LocalAlloc`.
            unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
        }
    }

    fn create_pipe(name: &HSTRING, who: &OnlyMe, first: bool) -> io::Result<File> {
        let mut access = PIPE_ACCESS_DUPLEX;
        if first {
            access |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        let security = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: who.0.0,
            bInheritHandle: false.into(),
        };
        // SAFETY: `name`, `security` and what it points to outlive the call.
        let handle = unsafe {
            CreateNamedPipeW(name, access, mode, PIPE_UNLIMITED_INSTANCES, 4096, 4096, 0, Some(&security))
        };
        if handle.is_invalid() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a valid handle that nothing else owns.
        Ok(unsafe { File::from_raw_handle(handle.0) })
    }

    impl InstanceListener {
        pub fn bind(profile: &Path) -> io::Result<Self> {
            let (name, who) = (new_name(), OnlyMe::new()?);
            let path = HSTRING::from(pipe_path(&name));
            let next = create_pipe(&path, &who, true)?;
            // Only now can another copy find it.
            crate::owner_only::create_file(&profile.join(NAME_FILE))?.write_all(name.as_bytes())?;
            Ok(Self { name: path, who, next })
        }

        pub fn accept(&mut self) -> io::Result<InstanceStream> {
            // SAFETY: the handle stays open for the whole (blocking) call.
            if let Err(e) = unsafe { ConnectNamedPipe(HANDLE(self.next.as_raw_handle()), None) }
                // Someone came before this call, and may have left again: reading tells.
                && ![ERROR_PIPE_CONNECTED, ERROR_NO_DATA].iter().any(|early| e.code() == early.to_hresult())
            {
                return Err(e.into());
            }
            let next = create_pipe(&self.name, &self.who, false)?;
            Ok(InstanceStream(std::mem::replace(&mut self.next, next)))
        }
    }

    pub fn connect_instance(profile: &Path) -> io::Result<InstanceStream> {
        let name = std::fs::read_to_string(profile.join(NAME_FILE))?;
        // It is a name and not the path of something else.
        if !name.starts_with(crate::branding::APP_ID) || name.contains(['\\', '/']) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let deadline = Instant::now() + BUSY_LIMIT;
        // The other side may see who we are, and not act as us.
        let mut options = File::options();
        options.read(true).write(true).security_qos_flags(SECURITY_IDENTIFICATION.0);
        loop {
            match options.open(pipe_path(&name)) {
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(pipe) if owner(&pipe)? != own_account()? => return Err(io::ErrorKind::PermissionDenied.into()),
                result => return result.map(InstanceStream),
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_pipe_is_ours_and_its_name_is_only_in_the_profile() {
            let dir = tempfile::tempdir().unwrap();
            let name = || std::fs::read_to_string(dir.path().join(NAME_FILE)).unwrap();
            let first = InstanceListener::bind(dir.path()).unwrap();
            let old = name();
            assert_eq!(owner(&first.next).unwrap(), own_account().unwrap());
            assert!(own_account().unwrap().starts_with("S-1-"));
            assert!(connect_instance(dir.path()).is_ok());
            drop(first);
            let _second = InstanceListener::bind(dir.path()).unwrap();
            assert_ne!(name(), old, "nobody can take the name before us");
            for odd in ["", "other", "..\\pipe\\x"] {
                std::fs::write(dir.path().join(NAME_FILE), odd).unwrap();
                assert!(connect_instance(dir.path()).is_err(), "{odd}");
            }
        }
    }
}

/// A name for the socket that is different for every profile.
#[cfg(unix)]
fn channel_name(profile: &std::path::Path) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    profile.hash(&mut hasher);
    format!("{}-{:016x}", crate::branding::APP_ID, hasher.finish())
}
