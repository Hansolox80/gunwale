//! Private browsing isolation and ephemeral profile management.
//!
//! A Private Window never writes history, saved session tabs, zoom levels,
//! disk-cached favicons, download history or config mutations to persistent
//! browser storage ([`StoragePolicy::Ephemeral`]). Its web engine runs against
//! a disposable temporary profile directory ([`PrivateProfile`]) created under
//! the OS temp directory and deleted when the private window closes.
//!
//! A bookmark that the person saves there stays.
//!
//! If the process crashes before cleanup finishes, [`cleanup_orphaned_profiles`]
//! removes leftover directories from dead instances on the next launch without
//! touching active sibling instances or unrelated files.

use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::storage::Store;

/// Waits between the checks that the private profile is really gone.
const CLEANUP_CHECKS_MS: [u64; 5] = [250, 1_000, 2_500, 5_000, 20_000];

/// When the program ends: how long a folder has to stay gone if nobody knows whether the engine
/// still runs, and how long to try.
const GONE_FOR: Duration = Duration::from_millis(600);
const FINISH_LIMIT: Duration = Duration::from_secs(4);

/// After folders of a dead copy were removed: its engine may still have been ending.
const SECOND_SWEEP: Duration = Duration::from_secs(3);

/// Private profiles whose checks have not finished yet.
static BEING_CLEANED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Every private profile this process made. They are never orphans while it runs.
static OURS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The last cleanup, once every window is closed: the threads of [`PrivateProfile::cleanup_async`]
/// end with the program. Without a private window it only waits for the engine, where that is known: a page
/// in an endless loop went on for 10 s without us, with a whole core.
///
/// The engine needs the event loop of this process to end (WebView2 waits for it when a site had
/// opened a window of its own), so call [`Self::step`] from the loop instead of blocking it.
pub struct Ending {
    dirs: Vec<PathBuf>,
    over: bool,
    quiet: Duration,
    limit: Duration,
    start: Instant,
    last_seen: Instant,
    next: Instant,
}

impl Ending {
    pub fn start() -> Self {
        let recent = BEING_CLEANED.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default();
        let mut dirs = OURS.lock().map(|mut d| std::mem::take(&mut *d)).unwrap_or_default();
        // Those of long ago are gone. Look once: nothing else would remove them today.
        dirs.retain(|d| recent.contains(d) || d.exists());
        Self::of(dirs, GONE_FOR, FINISH_LIMIT)
    }

    fn of(dirs: Vec<PathBuf>, quiet: Duration, limit: Duration) -> Self {
        let start = Instant::now();
        Self { dirs, over: false, quiet, limit, start, last_seen: start, next: start }
    }

    /// Remove the folders until the engine has ended or, when that is not known, until none has
    /// come back for a while. Says when to call it again, or `None` when it is over.
    ///
    /// `engine_ended` is [`crate::platform::engine_ended`].
    pub fn step(&mut self, engine_ended: impl Fn(Duration) -> Option<bool>) -> Option<Instant> {
        if self.over {
            return None;
        }
        if Instant::now() < self.next {
            return Some(self.next);
        }
        // Before the folders are removed: what the engine wrote last goes with them.
        let ended = engine_ended(self.start.elapsed());
        for dir in self.dirs.iter().filter(|d| d.exists()) {
            self.last_seen = Instant::now();
            let _ = fs::remove_dir_all(dir);
        }
        let done = match ended {
            Some(ended) => ended && !self.dirs.iter().any(|d| d.exists()),
            None => self.dirs.is_empty() || self.last_seen.elapsed() >= self.quiet,
        };
        if !done && self.start.elapsed() < self.limit {
            self.next = Instant::now() + Duration::from_millis(20);
            return Some(self.next);
        }
        if !done && !self.dirs.is_empty() {
            tracing::warn!("a private profile is still in use; the next start removes it");
        }
        self.over = true;
        None
    }

    /// All of it at once, when the system ends the program and with it the loop.
    pub fn finish(&mut self, engine_ended: impl Fn(Duration) -> Option<bool>) {
        while let Some(next) = self.step(&engine_ended) {
            thread::sleep(next.saturating_duration_since(Instant::now()));
        }
    }
}

/// Prefix shared by every ephemeral private browsing profile directory.
pub const PRIVATE_DIR_PREFIX: &str = "gunwale-private-";

/// Marker file locked exclusively while a [`PrivateProfile`] is live.
const LOCK_FILE: &str = ".lock";

/// Subdirectory passed to the web engine (`WebContext`) inside a private profile.
const WEB_DATA_SUBDIR: &str = "web-data";

/// Fallback staleness threshold used on platforms/cases where no lock file exists.
#[cfg(target_os = "linux")]
const ORPHAN_MAX_AGE: Duration = Duration::from_secs(12 * 60 * 60);

static PROFILE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Private windows open in this process.
static OPEN: AtomicU64 = AtomicU64::new(0);

pub fn open_windows() -> u64 {
    OPEN.load(Ordering::Relaxed)
}

/// Governs whether a window may persist state to the user's normal profile on
/// disk (`storage.sqlite3`, `session.json`, `config.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StoragePolicy {
    /// Normal window: persistent storage is allowed.
    #[default]
    Persistent,
    /// Private window: all persistent writes are denied.
    Ephemeral,
}

impl StoragePolicy {
    /// True when this policy belongs to a Private Window.
    pub fn is_ephemeral(&self) -> bool {
        matches!(self, Self::Ephemeral)
    }

    pub fn allows_history_write(&self) -> bool {
        matches!(self, Self::Persistent)
    }

    pub fn allows_session_write(&self) -> bool {
        matches!(self, Self::Persistent)
    }

    pub fn allows_favicon_disk_write(&self) -> bool {
        matches!(self, Self::Persistent)
    }

    pub fn allows_zoom_write(&self) -> bool {
        matches!(self, Self::Persistent)
    }

    pub fn allows_download_history_write(&self) -> bool {
        matches!(self, Self::Persistent)
    }

    pub fn allows_config_write(&self) -> bool {
        matches!(self, Self::Persistent)
    }
}

/// Ephemeral on-disk profile directory backing a single Private Window's web
/// engine (`WebContext`). Removed automatically on drop or via [`cleanup_async`].
#[derive(Debug)]
pub struct PrivateProfile {
    dir: PathBuf,
    cleaned: bool,
    /// Exclusive OS file lock held while this profile is active so sibling
    /// browser processes never mistake it for a crashed orphan.
    lock: Option<File>,
}

impl PrivateProfile {
    /// Create a fresh ephemeral profile directory, in memory where the system has a place for that.
    pub fn create() -> io::Result<Self> {
        if let Some(base) = crate::platform::folder_in_memory() {
            match Self::create_in(&base) {
                Ok(profile) => return Ok(profile),
                Err(e) => tracing::warn!("no private folder in memory: {e}"),
            }
        }
        Self::create_in(&std::env::temp_dir())
    }

    /// Create a fresh ephemeral profile directory inside `base`.
    pub fn create_in(base: &Path) -> io::Result<Self> {
        fs::create_dir_all(base)?;
        let pid = std::process::id();

        for _ in 0..64 {
            let seq = PROFILE_SEQ.fetch_add(1, Ordering::Relaxed);
            let ts = unix_millis();
            let dir = base.join(format!("{PRIVATE_DIR_PREFIX}{pid}-{seq}-{ts}"));

            match create_private_dir(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }

            let web_data = dir.join(WEB_DATA_SUBDIR);
            if let Err(e) = create_private_dir(&web_data) {
                let _ = fs::remove_dir_all(&dir);
                return Err(e);
            }
            crate::platform::without_disk_cache(&web_data);

            let lock = match create_lock_file(&dir.join(LOCK_FILE)) {
                Ok(f) => Some(f),
                Err(e) => {
                    let _ = fs::remove_dir_all(&dir);
                    return Err(e);
                }
            };

            OPEN.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut ours) = OURS.lock() {
                ours.push(dir.clone());
            }
            return Ok(Self { dir, cleaned: false, lock });
        }

        Err(io::Error::new(io::ErrorKind::AlreadyExists, "could not allocate unique private profile directory"))
    }

    /// Directory passed to the OS web engine for ephemeral cookies/cache/storage.
    pub fn web_data_dir(&self) -> PathBuf {
        self.dir.join(WEB_DATA_SUBDIR)
    }

    /// Root directory of this ephemeral profile.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Best-effort synchronous recursive removal of the profile directory.
    pub fn cleanup(&mut self) {
        if self.cleaned {
            return;
        }
        if let Some(lock_file) = self.lock.take() {
            let _ = lock_file.unlock();
            drop(lock_file);
        }
        match fs::remove_dir_all(&self.dir) {
            Ok(()) => {
                self.cleaned = true;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.cleaned = true;
            }
            Err(e) => {
                tracing::debug!("could not remove private profile {} immediately: {e}", self.dir.display());
            }
        }
    }

    /// Remove the profile directory now, then check again from one small disposable thread.
    ///
    /// The engine outlives the window for a moment: it can hold files open (Windows), or write the
    /// visited origins back into a directory that was already removed (WebKitGTK).
    pub fn cleanup_async(mut self) {
        self.cleanup();
        // `Drop` must not run a second synchronous removal on the UI thread.
        self.cleaned = true;
        let dir = self.dir.clone();
        if let Ok(mut pending) = BEING_CLEANED.lock() {
            pending.push(dir.clone());
        }
        let _ = thread::Builder::new().name("mb-private-cleanup".to_string()).spawn(move || {
            for delay_ms in CLEANUP_CHECKS_MS {
                thread::sleep(Duration::from_millis(delay_ms));
                if let Err(e) = fs::remove_dir_all(&dir)
                    && e.kind() != io::ErrorKind::NotFound
                {
                    tracing::debug!("private profile cleanup retry failed for {}: {e}", dir.display());
                }
            }
            if let Ok(mut pending) = BEING_CLEANED.lock() {
                pending.retain(|d| d != &dir);
            }
            if dir.exists() {
                tracing::warn!(
                    "could not remove private profile {} after retries; will clean up on next launch",
                    dir.display()
                );
            }
        });
    }
}

impl Drop for PrivateProfile {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::Relaxed);
        if !self.cleaned {
            self.cleanup();
        }
    }
}

/// Remove orphaned private profile directories left behind by previously crashed
/// browser instances. Returns how many directories were removed.
///
/// Takes a few seconds when there were any: call it from a background thread.
pub fn cleanup_orphaned_profiles() -> usize {
    let bases: Vec<PathBuf> = crate::platform::folder_in_memory().into_iter().chain([std::env::temp_dir()]).collect();
    let sweep = || bases.iter().map(|base| cleanup_orphaned_profiles_in(base)).sum();
    let removed = sweep();
    if removed > 0 {
        thread::sleep(SECOND_SWEEP);
        sweep();
    }
    removed
}

/// Remove orphaned `gunwale-private-*` subdirectories inside `base`.
///
/// Never follows symlinks, never touches unrelated directories, never removes
/// profiles made by this process, and skips profiles whose `.lock` file is still
/// held by a live sibling browser process.
pub fn cleanup_orphaned_profiles_in(base: &Path) -> usize {
    let Ok(entries) = fs::read_dir(base) else {
        return 0;
    };
    let ours = OURS.lock().map(|d| d.clone()).unwrap_or_default();
    let mut removed = 0;

    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        // `file_type.is_dir()` does not follow symlinks.
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        let Some(pid) = parse_profile_pid(name_str) else {
            continue;
        };
        let path = entry.path();
        if ours.contains(&path) {
            continue;
        }
        if !is_orphan_profile(pid, &path) {
            continue;
        }
        if fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }

    removed
}

/// Parse `<pid>` from `gunwale-private-<pid>-...`.
fn parse_profile_pid(dir_name: &str) -> Option<u32> {
    let rest = dir_name.strip_prefix(PRIVATE_DIR_PREFIX)?;
    let pid_part = rest.split('-').next()?;
    if pid_part.is_empty() || !pid_part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    pid_part.parse::<u32>().ok()
}

fn is_orphan_profile(pid: u32, dir: &Path) -> bool {
    let lock_path = dir.join(LOCK_FILE);
    match OpenOptions::new().read(true).write(true).open(&lock_path) {
        Ok(file) => match file.try_lock() {
            Ok(()) => {
                // Lock succeeded -> no live process owns this profile.
                // Release handle immediately so Windows can delete the directory.
                let _ = file.unlock();
                drop(file);
                true
            }
            Err(TryLockError::WouldBlock) => false,
            Err(TryLockError::Error(_)) => fallback_orphan_check(pid, dir),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => fallback_orphan_check(pid, dir),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => false,
        Err(_) => false,
    }
}

#[cfg(target_os = "linux")]
fn fallback_orphan_check(pid: u32, dir: &Path) -> bool {
    // The number may belong to another program by now, or to this process: in a container the
    // browser gets the same one every time.
    let name = |pid: u32| fs::read(format!("/proc/{pid}/comm")).ok();
    let us = std::process::id();
    pid == us || name(pid).is_none_or(|n| Some(n) != name(us)) || is_older_than(dir, ORPHAN_MAX_AGE)
}

#[cfg(not(target_os = "linux"))]
fn fallback_orphan_check(_pid: u32, _dir: &Path) -> bool {
    // Caller already verified that this process did not make it and that no live
    // `.lock` file is held. On Windows, any still-running WebView2 holds open file
    // handles inside `web-data`, causing `remove_dir_all` to fail harmlessly.
    true
}

#[cfg(target_os = "linux")]
fn is_older_than(path: &Path, age: Duration) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    SystemTime::now().duration_since(modified).is_ok_and(|elapsed| elapsed >= age)
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        DirBuilder::new().create(path)
    }
}

fn create_lock_file(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.create_new(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let file = opts.open(path)?;
    file.try_lock().map_err(|e| match e {
        TryLockError::WouldBlock => io::Error::new(io::ErrorKind::WouldBlock, "private profile lock busy"),
        TryLockError::Error(err) => err,
    })?;
    Ok(file)
}

fn unix_millis() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// Snapshot of persistent browser state (`storage.sqlite3` and `session.json`)
/// used to audit that a private browsing session left zero persistent trace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrivateSessionAudit {
    pub history_rows: i64,
    pub download_rows: usize,
    pub zoom_rows: usize,
    pub session_bytes: Option<Vec<u8>>,
}

impl PrivateSessionAudit {
    /// Capture current row counts from `store` and the exact on-disk contents
    /// of `session_path` (if present).
    pub fn capture(store: &Store, session_path: &Path) -> rusqlite::Result<Self> {
        Ok(Self {
            history_rows: store.history_count()?,
            download_rows: store.downloads(usize::MAX)?.len(),
            zoom_rows: store.zoom_levels()?.len(),
            session_bytes: fs::read(session_path).ok(),
        })
    }

    /// True if no persistent state changed between two snapshots.
    pub fn is_unchanged_from(&self, before: &Self) -> bool {
        self == before
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::config::{self, SESSION_FILE, STORAGE_FILE, Session, SessionTab};
    use crate::storage::{DownloadState, Store};

    #[test]
    fn ephemeral_storage_policy_denies_all_persistent_writes() {
        let ephemeral = StoragePolicy::Ephemeral;
        assert!(ephemeral.is_ephemeral());
        assert!(!ephemeral.allows_history_write());
        assert!(!ephemeral.allows_session_write());
        assert!(!ephemeral.allows_favicon_disk_write());
        assert!(!ephemeral.allows_zoom_write());
        assert!(!ephemeral.allows_download_history_write());
        assert!(!ephemeral.allows_config_write());

        let persistent = StoragePolicy::Persistent;
        assert!(!persistent.is_ephemeral());
        assert!(persistent.allows_history_write());
        assert!(persistent.allows_session_write());
        assert!(persistent.allows_favicon_disk_write());
        assert!(persistent.allows_zoom_write());
        assert!(persistent.allows_download_history_write());
        assert!(persistent.allows_config_write());
    }

    #[test]
    fn private_profile_creates_unique_dirs_and_cleans_up_on_drop() {
        let base = tempfile::tempdir().unwrap();
        let dir_a;
        let dir_b;
        {
            let a = PrivateProfile::create_in(base.path()).unwrap();
            let b = PrivateProfile::create_in(base.path()).unwrap();
            dir_a = a.dir().to_path_buf();
            dir_b = b.dir().to_path_buf();

            assert_ne!(dir_a, dir_b);
            assert!(dir_a.exists());
            assert!(a.web_data_dir().is_dir());
            assert!(dir_b.exists());
            assert!(b.web_data_dir().is_dir());
            #[cfg(target_os = "linux")]
            assert!(a.web_data_dir().join("WebKitCache").is_file(), "the engine can't make the folder of its cache");

            // Simulate engine writing cookies/cache inside web-data.
            fs::write(a.web_data_dir().join("Cookies"), b"ephemeral-cookie").unwrap();
            fs::write(b.web_data_dir().join("Cache"), b"ephemeral-cache").unwrap();

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&dir_a).unwrap().permissions().mode() & 0o777;
                assert_eq!(mode, 0o700, "private profile directory must be owner-only");
            }
        }
        // Dropping both profiles leaves zero files or directories behind.
        assert!(!dir_a.exists());
        assert!(!dir_b.exists());
        let leftovers: Vec<_> = fs::read_dir(base.path()).unwrap().collect();
        assert!(leftovers.is_empty(), "expected zero leftovers, found {leftovers:?}");
    }

    #[test]
    fn private_profile_cleanup_async_removes_directory() {
        let base = tempfile::tempdir().unwrap();
        let profile = PrivateProfile::create_in(base.path()).unwrap();
        let dir = profile.dir().to_path_buf();
        fs::write(profile.web_data_dir().join("state.bin"), b"data").unwrap();
        profile.cleanup_async();
        assert!(!dir.exists());
    }

    #[test]
    fn private_profile_stays_gone_when_the_engine_writes_after_the_window_closed() {
        let base = tempfile::tempdir().unwrap();
        let profile = PrivateProfile::create_in(base.path()).unwrap();
        let dir = profile.dir().to_path_buf();
        profile.cleanup_async();
        // What WebKitGTK does while it shuts down.
        let late = dir.join("web-data").join("storage");
        fs::create_dir_all(&late).unwrap();
        fs::write(late.join("origin"), "https://example.org").unwrap();
        let gone = (0..60).any(|_| {
            thread::sleep(Duration::from_millis(50));
            !dir.exists()
        });
        assert!(gone, "visited origins were left on disk");
    }

    /// A private folder, and an engine that writes into it after each `pause` (in milliseconds) and
    /// ends when there is none. The flag says that it has ended.
    fn late_engine(base: &Path, pause: impl Fn(u32) -> Option<u64> + Send + 'static) -> (PathBuf, Arc<AtomicBool>) {
        let dir = base.join(format!("{PRIVATE_DIR_PREFIX}1-0-0"));
        let origin = dir.join("web-data").join("storage").join("origin");
        fs::create_dir_all(&dir).unwrap();
        let ended = Arc::new(AtomicBool::new(false));
        let over = Arc::clone(&ended);
        thread::spawn(move || {
            for ms in (0..).map_while(pause) {
                thread::sleep(Duration::from_millis(ms));
                let _ = fs::create_dir_all(origin.parent().unwrap()).and_then(|()| fs::write(&origin, "https://a.example"));
            }
            over.store(true, Ordering::SeqCst);
        });
        (dir, ended)
    }

    const MS: fn(u64) -> Duration = Duration::from_millis;

    /// Whether `limit` was enough.
    fn finish(dirs: &[PathBuf], quiet: Duration, limit: Duration, ended: impl Fn(Duration) -> Option<bool>) -> bool {
        let mut ending = Ending::of(dirs.to_vec(), quiet, limit);
        ending.finish(ended);
        ending.start.elapsed() < limit
    }

    #[test]
    fn ending_leaves_the_event_loop_to_the_engine() {
        let base = tempfile::tempdir().unwrap();
        let (dir, _) = late_engine(base.path(), |_| None);
        let mut ending = Ending::of(vec![dir.clone()], MS(0), MS(60_000));
        // The engine ends only after the loop has worked for it a few times.
        for _ in 0..3 {
            assert_eq!(ending.step(|_| Some(false)), Some(ending.next), "it has to look again");
            // Other events come in between, before it is time.
            ending.next = Instant::now() + MS(60_000);
            assert_eq!(ending.step(|_| unreachable!()), Some(ending.next));
            ending.next = ending.start;
        }
        assert!(ending.step(|_| Some(true)).is_none() && !dir.exists());
        assert!(ending.step(|_| unreachable!()).is_none(), "it is over");
    }

    #[test]
    fn a_normal_window_waits_for_the_engine_too() {
        let mut ending = Ending::of(Vec::new(), GONE_FOR, MS(60_000));
        assert_eq!(ending.step(|_| Some(false)), Some(ending.next), "a page still runs");
        ending.next = ending.start;
        assert_eq!(ending.step(|_| Some(true)), None);
        // Where the system doesn't tell, nothing is waited for.
        assert_eq!(Ending::of(Vec::new(), GONE_FOR, MS(60_000)).step(|_| None), None);
        assert!(!finish(&[], GONE_FOR, MS(50), |_| Some(false)), "an engine that never ends doesn't hold the program");
    }

    #[test]
    fn ending_waits_until_the_engine_has_ended() {
        let base = tempfile::tempdir().unwrap();
        // Quiet for longer than a folder has to stay gone, and then it writes.
        let (dir, ended) = late_engine(base.path(), |n| (n == 0).then_some(GONE_FOR.as_millis() as u64 + 100));
        let asked = |_| Some(ended.load(Ordering::SeqCst));
        assert!(finish(std::slice::from_ref(&dir), GONE_FOR, MS(5_000), asked));
        assert!(ended.load(Ordering::SeqCst) && !dir.exists(), "it left before the engine was done");
    }

    #[test]
    fn ending_is_quick_when_the_engine_has_ended() {
        let base = tempfile::tempdir().unwrap();
        let (dir, _) = late_engine(base.path(), |_| None);
        let (start, long) = (Instant::now(), MS(60_000));
        assert!(finish(std::slice::from_ref(&dir), long, long, |_| Some(true)));
        assert!(!dir.exists() && start.elapsed() < MS(5_000));
        assert!(finish(&[], long, long, |_| Some(true)));
    }

    #[test]
    fn ending_tells_a_stuck_engine_how_long_it_took() {
        let base = tempfile::tempdir().unwrap();
        let (dir, _) = late_engine(base.path(), |_| None);
        let left = std::slice::from_ref(&dir);
        // It ends only because somebody kills it after a while.
        assert!(finish(left, MS(0), MS(5_000), |waited| Some(waited >= MS(100))));
        let start = Instant::now();
        assert!(!finish(left, MS(0), MS(100), |_| Some(false)), "nothing helped");
        assert!(start.elapsed() >= MS(100));
    }

    #[test]
    fn ending_waits_until_the_folder_stays_gone_when_nobody_knows_more() {
        let base = tempfile::tempdir().unwrap();
        let (dir, ended) = late_engine(base.path(), |n| (n < 8).then_some(40));
        let left = std::slice::from_ref(&dir);
        // Far longer than the pauses: on a busy machine a write can come much later than asked.
        assert!(!finish(left, MS(1_500), MS(100), |_| None), "still being written");
        assert!(finish(left, MS(1_500), MS(20_000), |_| None));
        assert!(ended.load(Ordering::SeqCst) && !dir.exists(), "it left before the engine was done");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_reused_process_number_does_not_protect_an_orphan() {
        let base = tempfile::tempdir().unwrap();
        let ours = PrivateProfile::create_in(base.path()).unwrap();
        // Left by an earlier copy that had our number (containers), and by one whose number now
        // belongs to the system's first process. The engine wrote both back without a lock.
        let left = [std::process::id(), 1].map(|pid| base.path().join(format!("{PRIVATE_DIR_PREFIX}{pid}-7-1700000000")));
        for dir in &left {
            fs::create_dir_all(dir.join("web-data").join("storage")).unwrap();
        }
        assert_eq!(cleanup_orphaned_profiles_in(base.path()), 2);
        assert!(left.iter().all(|d| !d.exists()) && ours.dir().exists());
    }

    #[test]
    fn orphan_cleanup_removes_dead_profiles_and_preserves_active_and_unrelated() {
        let base = tempfile::tempdir().unwrap();

        // Active profile owned by current PID.
        let active = PrivateProfile::create_in(base.path()).unwrap();

        // Unrelated directory and regular file with matching prefix.
        let unrelated_dir = base.path().join("other-app-temp");
        fs::create_dir(&unrelated_dir).unwrap();
        let unrelated_file = base.path().join(format!("{PRIVATE_DIR_PREFIX}999999-0-0"));
        fs::write(&unrelated_file, b"not a dir").unwrap();

        // Simulated dead-PID orphan directories (one with stale unlocked .lock, one without).
        let dead_pid = u32::MAX - 1;
        let orphan_1 = base.path().join(format!("{PRIVATE_DIR_PREFIX}{dead_pid}-1-1700000000"));
        fs::create_dir_all(orphan_1.join("web-data")).unwrap();
        fs::write(orphan_1.join("web-data").join("Cookies"), b"stale").unwrap();

        let orphan_2 = base.path().join(format!("{PRIVATE_DIR_PREFIX}{dead_pid}-2-1700000001"));
        fs::create_dir_all(&orphan_2).unwrap();
        fs::write(orphan_2.join(LOCK_FILE), b"").unwrap();

        // Simulated live sibling instance (different PID, actively holding `.lock`).
        let sibling_dir = base.path().join(format!("{PRIVATE_DIR_PREFIX}{dead_pid}-3-1700000002"));
        fs::create_dir_all(&sibling_dir).unwrap();
        let sibling_lock = create_lock_file(&sibling_dir.join(LOCK_FILE)).unwrap();

        let removed = cleanup_orphaned_profiles_in(base.path());
        assert_eq!(removed, 2);
        assert!(!orphan_1.exists(), "orphan without lock file must be removed");
        assert!(!orphan_2.exists(), "orphan with unlocked .lock must be removed");
        assert!(active.dir().exists(), "current PID active profile must stay");
        assert!(sibling_dir.exists(), "locked sibling profile must stay");
        assert!(unrelated_dir.exists(), "unrelated directory must stay");
        assert!(unrelated_file.exists(), "non-directory entry must stay");

        // Once the sibling releases its lock (exits/crashes), cleanup removes it.
        let _ = sibling_lock.unlock();
        drop(sibling_lock);
        assert_eq!(cleanup_orphaned_profiles_in(base.path()), 1);
        assert!(!sibling_dir.exists());

        drop(active);
        assert!(!base.path().join(format!("{PRIVATE_DIR_PREFIX}{}-0", std::process::id())).exists());
    }

    #[test]
    fn private_session_leaves_zero_trace_in_sqlite_and_session_json() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join(STORAGE_FILE);
        let session_path = dir.path().join(SESSION_FILE);

        // Seed realistic pre-existing normal-window state.
        let store = Store::open(&db_path).unwrap();
        store.record_visit("https://normal.example.com/", "Normal", 1_700_000_000).unwrap();
        store.set_zoom("normal.example.com", 1.25).unwrap();
        let initial_session = Session {
            tabs: vec![SessionTab {
                url: "https://normal.example.com/".into(),
                title: "Normal".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        config::save_json(&session_path, &initial_session).unwrap();

        let before = PrivateSessionAudit::capture(&store, &session_path).unwrap();
        assert_eq!(before.history_rows, 1);
        assert_eq!(before.download_rows, 0);
        assert_eq!(before.zoom_rows, 1);

        // Run a simulated private browsing session governed by StoragePolicy::Ephemeral.
        let policy = StoragePolicy::Ephemeral;
        let private_dir;
        {
            let profile = PrivateProfile::create_in(dir.path()).unwrap();
            private_dir = profile.dir().to_path_buf();
            fs::write(profile.web_data_dir().join("SessionStorage"), b"secret-private-site").unwrap();

            if policy.allows_history_write() {
                store.record_visit("https://secret.private.example/", "Secret", 1_700_000_100).unwrap();
            }
            if policy.allows_zoom_write() {
                store.set_zoom("secret.private.example", 1.5).unwrap();
            }
            if policy.allows_favicon_disk_write() {
                store.put_favicon("https://secret.private.example", "image/png", b"png", 1_700_000_100).unwrap();
            }
            if policy.allows_download_history_write() {
                let id = store
                    .add_download("https://secret.private.example/file.pdf", "/tmp/file.pdf", "file.pdf", 1_700_000_100)
                    .unwrap();
                store.finish_download(id, DownloadState::Completed, None, 1024, 1_700_000_101).unwrap();
            }
            if policy.allows_session_write() {
                let private_session = Session {
                    tabs: vec![SessionTab {
                        url: "https://secret.private.example/".into(),
                        title: "Secret".into(),
                        ..Default::default()
                    }],
                    ..Default::default()
                };
                config::save_json(&session_path, &private_session).unwrap();
            }
        }

        // Ephemeral profile is completely gone, and persistent storage is byte-for-byte unchanged.
        assert!(!private_dir.exists());
        let after = PrivateSessionAudit::capture(&store, &session_path).unwrap();
        assert!(after.is_unchanged_from(&before));
        assert_eq!(store.favicon_key("https://secret.private.example").unwrap(), None);
        assert_eq!(config::load_json_or_default::<Session>(&session_path), initial_session);
    }
}
