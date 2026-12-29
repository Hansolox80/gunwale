//! The private local channel between copies of the browser that use the same
//! profile (see `launch.rs`): a Unix socket, or a named pipe on Windows. Both
//! are reachable only by the user who owns the profile.

#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
pub use windows_pipe::*;

#[cfg(unix)]
mod unix {
    use std::fs::{self, DirBuilder};
    use std::io::{self, Read, Write};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    /// Socket paths are limited to about 100 bytes, less than a path may have.
    const MAX_SOCKET_PATH: usize = 100;

    pub struct InstanceListener(UnixListener);

    fn current_uid() -> u32 {
        // SAFETY: `geteuid` has no preconditions and only reads the process credentials.
        unsafe { libc::geteuid() }
    }

    /// A folder that belongs to this person alone, so nobody else can take the socket's name or connect to it.
    fn private_dir(path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok_and(|meta| {
            meta.file_type().is_dir()
                && meta.uid() == current_uid()
                && (meta.mode() & 0o077) == 0
        })
    }

    /// Short folder for the socket of this account. The folder of a profile can be longer than a
    /// Unix socket path allows, so the socket never lives inside it.
    fn short_runtime_dir() -> io::Result<PathBuf> {
        let dir = Path::new("/tmp").join(format!("{}-{}", crate::branding::APP_ID, current_uid()));
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        match builder.create(&dir) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        // Never follow a link or use a folder that belongs to somebody else.
        let meta = fs::symlink_metadata(&dir)?;
        if !meta.file_type().is_dir() || meta.uid() != current_uid() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the runtime folder of the instance socket belongs to another account",
            ));
        }
        if meta.mode() & 0o077 != 0 {
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(dir)
    }

    fn fits(path: &Path) -> bool {
        path.as_os_str().len() <= MAX_SOCKET_PATH
    }

    /// `XDG_RUNTIME_DIR` when it is private and the socket path fits there, otherwise the short
    /// per-user folder. The file name keeps the hash of the whole profile, so two profiles never
    /// share a socket.
    fn socket_path(profile: &Path) -> io::Result<PathBuf> {
        let name = format!("{}.sock", super::channel_name(profile));
        if let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|dir| !dir.is_empty()) {
            let dir = Path::new(&dir);
            let path = dir.join(&name);
            if fits(&path) && private_dir(dir) {
                return Ok(path);
            }
        }
        let path = short_runtime_dir()?.join(&name);
        if fits(&path) {
            Ok(path)
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidInput, "path of the instance socket is too long"))
        }
    }

    impl InstanceListener {
        /// Call only while holding the profile lock: a socket left by a crash is replaced.
        pub fn bind(profile: &Path) -> io::Result<Self> {
            let path = socket_path(profile)?;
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
        UnixStream::connect(socket_path(profile)?).map(InstanceStream)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_long_profile_path_still_has_a_short_private_socket() {
            let dir = tempfile::tempdir().unwrap();
            let mut profile = dir.path().to_path_buf();
            while profile.as_os_str().len() <= MAX_SOCKET_PATH + 80 {
                profile.push("a-profile-folder-with-a-long-name");
            }
            let path = socket_path(&profile).unwrap();
            assert!(fits(&path), "{} bytes: {}", path.as_os_str().len(), path.display());
            assert!(private_dir(path.parent().unwrap()));
            assert!(path.file_name().unwrap().to_string_lossy().ends_with(".sock"));
            assert!(path.file_name().unwrap().to_string_lossy().contains("-"));

            let _listener = InstanceListener::bind(&profile).unwrap();
            assert!(UnixStream::connect(&path).is_ok());
            assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        }

        #[test]
        fn two_profiles_get_two_sockets() {
            let dir = tempfile::tempdir().unwrap();
            let one = dir.path().join("profile-one");
            let two = dir.path().join("profile-two");
            assert_ne!(socket_path(&one).unwrap(), socket_path(&two).unwrap());
            let first = InstanceListener::bind(&one).unwrap();
            let second = InstanceListener::bind(&two).unwrap();
            assert!(connect_instance(&one).is_ok());
            assert!(connect_instance(&two).is_ok());
            drop((first, second));
        }
    }
}

#[cfg(windows)]
mod windows_pipe {
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::Path;
    use std::time::{Duration, Instant};

    use aes_gcm::aead::OsRng;
    use aes_gcm::aead::rand_core::RngCore;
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
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, PeekNamedPipe,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{HSTRING, PWSTR};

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
        format!("{}-{:016x}{:016x}", crate::branding::APP_ID, OsRng.next_u64(), OsRng.next_u64())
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
