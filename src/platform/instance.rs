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
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};

    const SOCKET_FILE: &str = "instance.sock";
    /// Socket paths are limited to about 100 bytes, less than a path may have.
    const MAX_SOCKET_PATH: usize = 100;

    pub struct InstanceListener(UnixListener);

    fn socket_path(profile: &Path) -> PathBuf {
        let path = profile.join(SOCKET_FILE);
        match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(dir) if path.as_os_str().len() > MAX_SOCKET_PATH => {
                Path::new(&dir).join(super::channel_name(profile)).with_extension("sock")
            }
            _ => path,
        }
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

        pub fn accept(&mut self) -> io::Result<UnixStream> {
            Ok(self.0.accept()?.0)
        }
    }

    pub fn connect_instance(profile: &Path) -> io::Result<UnixStream> {
        UnixStream::connect(socket_path(profile))
    }
}

#[cfg(windows)]
mod windows_pipe {
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::Path;

    use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE};
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows::core::HSTRING;

    pub struct InstanceListener {
        name: HSTRING,
        /// The pipe end the next copy connects to.
        next: File,
    }

    /// One connection. Closing a pipe discards what the other side has not read
    /// yet, so `flush` waits for it.
    pub struct PipeStream(File);

    impl Read for PipeStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for PipeStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.sync_all()
        }
    }

    fn pipe_name(profile: &Path) -> String {
        format!(r"\\.\pipe\{}", super::channel_name(profile))
    }

    fn create_pipe(name: &HSTRING, first: bool) -> io::Result<File> {
        let mut access = PIPE_ACCESS_DUPLEX;
        if first {
            access |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        // SAFETY: `name` outlives the call; the default security lets only this user write.
        let handle = unsafe { CreateNamedPipeW(name, access, mode, PIPE_UNLIMITED_INSTANCES, 4096, 4096, 0, None) };
        if handle.is_invalid() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a valid handle that nothing else owns.
        Ok(unsafe { File::from_raw_handle(handle.0) })
    }

    impl InstanceListener {
        pub fn bind(profile: &Path) -> io::Result<Self> {
            let name = HSTRING::from(pipe_name(profile));
            let next = create_pipe(&name, true)?;
            Ok(Self { name, next })
        }

        pub fn accept(&mut self) -> io::Result<PipeStream> {
            // SAFETY: the handle stays open for the whole (blocking) call.
            if let Err(e) = unsafe { ConnectNamedPipe(HANDLE(self.next.as_raw_handle()), None) }
                && e.code() != ERROR_PIPE_CONNECTED.to_hresult()
            {
                return Err(e.into());
            }
            let next = create_pipe(&self.name, false)?;
            Ok(PipeStream(std::mem::replace(&mut self.next, next)))
        }
    }

    pub fn connect_instance(profile: &Path) -> io::Result<PipeStream> {
        File::options().read(true).write(true).open(pipe_name(profile)).map(PipeStream)
    }
}

/// A name for the channel that is different for every profile.
fn channel_name(profile: &std::path::Path) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    profile.hash(&mut hasher);
    format!("{}-{:016x}", crate::branding::APP_ID, hasher.finish())
}
