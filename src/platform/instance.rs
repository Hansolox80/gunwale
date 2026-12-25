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
}

#[cfg(windows)]
mod windows_pipe {
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::Path;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::{ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE};
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, PeekNamedPipe,
    };
    use windows::core::HSTRING;

    /// How long the pipe may be busy: for a moment after each connection, until there is a new end.
    const BUSY_LIMIT: Duration = Duration::from_millis(250);

    pub struct InstanceListener {
        name: HSTRING,
        /// The pipe end the next copy connects to.
        next: File,
    }

    /// One connection. Closing a pipe discards what the other side has not read
    /// yet, so `flush` waits for it.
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

        pub fn accept(&mut self) -> io::Result<InstanceStream> {
            // SAFETY: the handle stays open for the whole (blocking) call.
            if let Err(e) = unsafe { ConnectNamedPipe(HANDLE(self.next.as_raw_handle()), None) }
                // Someone came before this call, and may have left again: reading tells.
                && ![ERROR_PIPE_CONNECTED, ERROR_NO_DATA].iter().any(|early| e.code() == early.to_hresult())
            {
                return Err(e.into());
            }
            let next = create_pipe(&self.name, false)?;
            Ok(InstanceStream(std::mem::replace(&mut self.next, next)))
        }
    }

    pub fn connect_instance(profile: &Path) -> io::Result<InstanceStream> {
        let name = pipe_name(profile);
        let deadline = Instant::now() + BUSY_LIMIT;
        loop {
            match File::options().read(true).write(true).open(&name) {
                Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY.0 as i32) && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                result => return result.map(InstanceStream),
            }
        }
    }
}

/// A name for the channel that is different for every profile.
fn channel_name(profile: &std::path::Path) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    profile.hash(&mut hasher);
    format!("{}-{:016x}", crate::branding::APP_ID, hasher.finish())
}
