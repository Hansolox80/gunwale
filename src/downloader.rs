//! High-speed pure-Rust HTTP/HTTPS multi-part download engine.
//!
//! Features:
//! * No probe: the first request (`GET` with `Range: bytes=0-`) is already the download, and its
//!   answer tells the size and whether the server sends parts.
//! * On Windows the web engine got the file first, and holds that answer until ours is known to be
//!   the same file ([`DownloadRequest::offered`]). Many sites give a file only once, or only to the
//!   request that the page sent: the engine writes those itself.
//! * When enabled and the server supports byte ranges for files at or above
//!   `min_multipart_bytes` (default 2 MiB), splits the transfer into parallel
//!   segments (up to 16 workers, resolved via [`DownloadAccelConnections`])
//!   writing directly to `<dest>.gwpart` at exact offsets with a fixed 64 KiB
//!   buffer per worker (< 1 MiB RAM regardless of file size).
//! * Dynamic work-stealing: idle workers split the tail of the largest
//!   remaining active segment (when >= 256 KiB remains) so slow connections
//!   never stall the final 10%.
//! * Automatic single-stream fallback when a server rejects parallel ranges
//!   (`403` / `429`) or ignores `Range` headers.
//! * True zero-CPU pause/resume via `Condvar`, clean cancellation with `.gwpart`
//!   removal, retry with backoff for transient chunk errors, and throttled
//!   (~120 ms) progress notifications with smoothed speed & ETA.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::config::DownloadAccelConnections;
use crate::downloads::{is_taken, unique_path};
use crate::i18n;
use crate::outside::{self, UNSAFE};
use crate::privacy::referrer_for_navigation;

/// Default minimum file size before enabling parallel multi-part segments (2 MiB).
pub const MIN_MULTIPART_BYTES: u64 = 2 * 1024 * 1024;

/// Fixed per-worker read buffer (64 KiB) so memory stays well under 1 MiB even
/// with 16 parallel workers on multi-gigabyte downloads.
pub const WORKER_BUF_BYTES: usize = 64 * 1024;

/// Minimum remaining bytes in an active slice before an idle worker steals half.
const MIN_STEAL_REMAINING_BYTES: u64 = 256 * 1024;

/// Minimum slice size when deciding how many parallel workers to spawn.
const MIN_SLICE_BYTES: u64 = 64 * 1024;

/// Maximum parallel segment workers.
const MAX_WORKERS: usize = 16;

/// Progress notification throttle interval (~8 Hz, never floods the UI loop).
const PROGRESS_INTERVAL: Duration = Duration::from_millis(120);

/// Retry backoff delays for transient chunk errors.
const RETRY_BACKOFF_MS: [u64; 3] = [250, 600, 1200];

/// Retry backoff delays for transient network / HTTP 5xx errors in single-stream mode.
const SINGLE_RETRY_BACKOFF_MS: [u64; 2] = [300, 800];

/// Maximum manual redirect hops followed for probes and transfers.
const MAX_REDIRECTS: usize = 10;

/// How long a server may say nothing in the middle of a file. After it the connection is given up, and
/// the rest is asked for on a new one.
pub const SILENCE: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 30 });

/// How often a server fell silent without bringing much in between. The first time can be the network.
#[derive(Default)]
struct Silences {
    times: u8,
    at: u64,
}

impl Silences {
    /// Whether another try is worth it: `false` for a server that sends a little and stops, each time.
    fn go_on(&mut self, received: u64) -> bool {
        const WORTH: u64 = 1024 * 1024;
        self.times = if received >= self.at + WORTH { 1 } else { self.times + 1 };
        self.at = received;
        self.times < 2
    }
}

fn is_silence(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::TimedOut || e.to_string().starts_with("timeout")
}

/// How long a part may wait for its first byte before another connection takes it over: a server that
/// serves one connection at a time lets the others wait without an answer.
const LATE: Duration = Duration::from_secs(3);

/// Configuration and metadata for a single download job.
#[derive(Debug, Clone)]
pub struct DownloadRequest {
    pub id: u64,
    pub url: String,
    pub dest_path: PathBuf,
    /// The person chose a file that is already there. Without this none is ever replaced.
    pub replaces: bool,
    pub user_agent: Option<String>,
    pub referer: Option<String>,
    pub cookies: Option<String>,
    pub accelerated: bool,
    pub connections: DownloadAccelConnections,
    pub min_multipart_bytes: u64,
    /// The web engine holds the file open, and it has this many bytes. Only an answer with the same
    /// file in parts is taken; any other one ends with [`DownloaderEvent::Refused`].
    pub offered: Option<u64>,
    /// The file is no web page. A site that answers with one asks for something else first.
    pub not_a_page: bool,
}

impl DownloadRequest {
    /// Construct a request with the standard 2 MiB multi-part threshold.
    pub fn new(
        id: u64,
        url: String,
        dest_path: PathBuf,
        accelerated: bool,
        connections: DownloadAccelConnections,
    ) -> Self {
        Self {
            id,
            url,
            dest_path,
            replaces: false,
            user_agent: None,
            referer: None,
            cookies: None,
            accelerated,
            connections,
            min_multipart_bytes: MIN_MULTIPART_BYTES,
            offered: None,
            not_a_page: false,
        }
    }
}

/// Progress and completion notifications emitted by the downloader.
#[derive(Debug, Clone)]
pub enum DownloaderEvent {
    /// Our answer is the file that the engine holds: it can let go of it.
    Accepted {
        id: u64,
    },
    /// Our answer is another one, or none came. Nothing was written, and nothing else follows.
    Refused {
        id: u64,
    },
    Progress {
        id: u64,
        received: u64,
        total: Option<u64>,
        speed_bps: u64,
        eta_secs: Option<u64>,
        segments: u8,
    },
    Finished {
        id: u64,
        success: bool,
        cancelled: bool,
        final_path: Option<PathBuf>,
        total: Option<u64>,
        error: Option<String>,
    },
}

/// Shared pause / resume / cancel handle for a running download.
///
/// While paused, worker threads sleep on a `Condvar` with 0% CPU until
/// [`resume`](Self::resume) or [`cancel`](Self::cancel) is called.
#[derive(Clone, Debug)]
pub struct DownloadControl {
    paused: Arc<AtomicBool>,
    /// How many times it was paused: one that is over already counts for a server that hung up meanwhile.
    pauses: Arc<AtomicUsize>,
    cancelled: Arc<AtomicBool>,
    gate: Arc<(Mutex<()>, Condvar)>,
    /// The unfinished file, while there is one.
    part: Arc<Mutex<Option<PathBuf>>>,
    /// Who writes a file that the web engine holds ([`DownloadRequest::offered`]): `true` once that is
    /// settled, so that never both do.
    settled: Arc<AtomicBool>,
}

impl Default for DownloadControl {
    fn default() -> Self {
        Self::new()
    }
}

impl DownloadControl {
    pub fn new() -> Self {
        Self {
            paused: Arc::new(AtomicBool::new(false)),
            pauses: Arc::default(),
            cancelled: Arc::new(AtomicBool::new(false)),
            gate: Arc::new((Mutex::new(()), Condvar::new())),
            part: Arc::default(),
            settled: Arc::default(),
        }
    }

    /// The web engine writes the file after all. `false`: too late, this downloader has begun.
    pub fn withdraw(&self) -> bool {
        let withdrawn = self.settle();
        if withdrawn {
            self.cancel();
        }
        withdrawn
    }

    /// The first who asks decides.
    fn settle(&self) -> bool {
        !self.settled.swap(true, Ordering::SeqCst)
    }

    pub fn pause(&self) {
        self.pauses.fetch_add(1, Ordering::SeqCst);
        self.paused.store(true, Ordering::SeqCst);
    }

    pub fn resume(&self) {
        self.paused.store(false, Ordering::SeqCst);
        let _guard = self.gate.0.lock();
        self.gate.1.notify_all();
    }

    /// Stop for good. The unfinished file goes here and now: a worker can wait a minute more for a
    /// silent server, and the browser may be closing.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.paused.store(false, Ordering::SeqCst);
        self.drop_part();
        let _guard = self.gate.0.lock();
        self.gate.1.notify_all();
    }

    fn part(&self) -> MutexGuard<'_, Option<PathBuf>> {
        self.part.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Remove the unfinished file. The workers may still have it open: no system minds.
    fn drop_part(&self) {
        if let Some(path) = self.part().take()
            && let Err(e) = fs::remove_file(&path)
            && e.kind() != io::ErrorKind::NotFound
        {
            tracing::warn!("an unfinished download could not be removed: {e}");
        }
    }

    /// An empty `<dest>.gwpart`. One left by a download that was killed goes away, and so does a link
    /// somebody put there: the file it points at stays as it is.
    fn create_part(&self, path: &Path) -> io::Result<File> {
        let mut part = self.part();
        if self.is_cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let file = crate::downloads::create_new(path, false)?;
        *part = Some(path.to_path_buf());
        Ok(file)
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Block with 0% CPU while paused. Returns `false` if cancelled.
    fn wait_if_paused(&self) -> bool {
        if self.is_cancelled() {
            return false;
        }
        if !self.is_paused() {
            return true;
        }
        let Ok(mut guard) = self.gate.0.lock() else {
            return !self.is_cancelled();
        };
        while self.is_paused() && !self.is_cancelled() {
            match self.gate.1.wait(guard) {
                Ok(g) => guard = g,
                Err(poisoned) => guard = poisoned.into_inner(),
            }
        }
        !self.is_cancelled()
    }

    /// Sleep for `dur` unless cancelled early. Returns `false` if cancelled.
    fn sleep_interruptible(&self, dur: Duration) -> bool {
        if self.is_cancelled() {
            return false;
        }
        let Ok(guard) = self.gate.0.lock() else {
            return !self.is_cancelled();
        };
        let _ = self.gate.1.wait_timeout_while(guard, dur, |_| !self.is_cancelled());
        !self.is_cancelled()
    }
}

/// Spawn a background coordinator thread for `request`, streaming
/// [`DownloaderEvent`]s into `on_event`. Returns the [`DownloadControl`] handle.
pub fn spawn<F>(request: DownloadRequest, on_event: F) -> DownloadControl
where
    F: Fn(DownloaderEvent) + Send + Sync + 'static,
{
    let control = DownloadControl::new();
    let ctrl_thread = control.clone();
    let id = request.id;
    let on_event = Arc::new(on_event);
    let tell = Arc::clone(&on_event);
    let offered = request.offered.is_some();
    let spawned = std::thread::Builder::new()
        .name(format!("gw-dl-{id}"))
        .spawn(move || run_download(request, ctrl_thread, on_event));
    if let Err(e) = spawned {
        tracing::error!("could not spawn download thread for {id}: {e}");
        tell(if offered {
            DownloaderEvent::Refused { id }
        } else {
            DownloaderEvent::Finished { id, success: false, cancelled: false, final_path: None, total: None, error: None }
        });
    }
    control
}

/// Run a download synchronously on the calling thread (used by `spawn` and unit tests).
pub fn run_blocking<F>(request: DownloadRequest, control: DownloadControl, on_event: F)
where
    F: Fn(DownloaderEvent) + Send + Sync + 'static,
{
    run_download(request, control, Arc::new(on_event));
}

type Answer = ureq::http::Response<ureq::Body>;

/// The answer to the first request, which already brings the file from its first byte.
struct Opened {
    final_url: String,
    total: Option<u64>,
    supports_range: bool,
    /// `None` when the server did not accept that request: a plain one follows.
    answer: Option<Answer>,
    /// The server said nothing until the time was up.
    silent: bool,
}

/// Start of the error of a download whose folder can't be used; the folder follows.
pub const NO_FOLDER: &str = "no folder: ";
/// Start of the error of a whole file that another program held for too long or took away.
pub const TAKEN: &str = "taken by another program: ";
/// Start of the error of a file that SmartScreen refused.
pub const BLOCKED: &str = "blocked: ";
/// Start of the error when the site has no file for us, without a number that says why.
pub const NOT_GIVEN: &str = "not given: ";
/// The error of a file whose server keeps the connection and sends nothing.
pub const SILENT: &str = "silent: no byte came";
/// Start of the error when no answer came at all.
const NO_ANSWER: &str = "no answer: ";
/// The error of a file that turned out to be a web page.
const PAGE_INSTEAD: &str = "a page instead of the file";

/// What the download list says about a failure, in the person's language. `error` is our own text
/// for the log, which has the details.
pub fn reason_text(language: &str, error: &str) -> String {
    if let Some(folder) = error.strip_prefix(NO_FOLDER) {
        return i18n::t(language, "downloads.folderUnavailable").replace("{folder}", folder);
    }
    if let Some((_, status)) = error.rsplit_once("HTTP status ") {
        return i18n::t(language, "downloads.reasonServer").replace("{status}", status);
    }
    let what = error.split(':').next().unwrap_or_default();
    let disk = what.contains("part file") || what.starts_with("disk write") || what.starts_with("could not");
    let key = match error {
        _ if disk => "downloads.reasonDisk",
        PAGE_INSTEAD => "downloads.reasonPage",
        _ if error.starts_with(TAKEN) => "downloads.reasonTaken",
        _ if error.starts_with(BLOCKED) => "downloads.reasonBlocked",
        _ if error.contains(UNSAFE) => "downloads.reasonUnsafe",
        _ if error.starts_with(NOT_GIVEN) => "downloads.reasonNotGiven",
        _ if error.starts_with(NO_ANSWER) => "downloads.reasonNoAnswer",
        _ if error.starts_with(SILENT) || error.contains("timeout") => "downloads.reasonSilent",
        _ => "downloads.reasonConnection",
    };
    i18n::t(language, key)
}

fn same_origin(a: &str, b: &str) -> bool {
    let (Ok(ua), Ok(ub)) = (url::Url::parse(a), url::Url::parse(b)) else {
        return false;
    };
    ua.scheme().eq_ignore_ascii_case(ub.scheme())
        && ua.host_str().zip(ub.host_str()).is_some_and(|(ha, hb)| ha.eq_ignore_ascii_case(hb))
        && ua.port_or_known_default() == ub.port_or_known_default()
}

/// Where a download is until it is whole.
pub fn part_path_for(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".gwpart");
    PathBuf::from(os)
}

/// `from`: where the download began.
fn build_agent(from: &str) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(None)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        // For each read: a limit for the whole body would cut every download that takes longer.
        .timeout_per_read(Some(SILENCE))
        .max_redirects(0)
        .http_status_as_error(false)
        .build();
    outside::Guard::new(from).agent(config)
}

fn default_user_agent() -> String {
    format!("{}/{}", crate::branding::APP_NAME, crate::branding::APP_VERSION)
}

fn apply_common_headers<B>(
    mut req: ureq::RequestBuilder<B>,
    info: &DownloadRequest,
    target_url: &str,
) -> ureq::RequestBuilder<B> {
    let ua = info.user_agent.as_deref().filter(|s| !s.is_empty());
    req = req.header("Accept-Encoding", "identity");
    req = match ua {
        Some(v) => req.header("User-Agent", v),
        None => req.header("User-Agent", &default_user_agent()),
    };
    // As a browser does by default: another site learns the site of the page and not its address, and
    // one without encryption learns nothing.
    if let Some(referer) = info.referer.as_deref().and_then(|r| referrer_for_navigation(r, target_url, true)) {
        req = req.header("Referer", &referer);
    }
    if let Some(ref cookies) = info.cookies
        && !cookies.is_empty()
        && same_origin(&info.url, target_url)
    {
        req = req.header("Cookie", cookies);
    }
    req
}

fn call_following_redirects(
    agent: &ureq::Agent,
    start_url: &str,
    info: &DownloadRequest,
    range_header: Option<&str>,
) -> Result<(String, Answer), String> {
    let mut current_url = start_url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let mut builder = apply_common_headers(agent.get(&current_url), info, &current_url);
        if let Some(range) = range_header {
            builder = builder.header("Range", range);
        }
        let res = builder.call().map_err(|e| e.to_string())?;
        let status = res.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let Some(loc) = res
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return Ok((current_url, res));
            };
            let base = url::Url::parse(&current_url).map_err(|e| format!("invalid redirect URL: {e}"))?;
            let next = outside::redirect(&base, loc);
            current_url = next.ok_or_else(|| format!("{UNSAFE}a redirect leads there"))?.into();
            continue;
        }
        return Ok((current_url, res));
    }
    Err("too many redirects".to_string())
}

fn parse_content_length(res: &Answer) -> Option<u64> {
    res.headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn parse_content_range_total(header_val: &str) -> Option<u64> {
    // e.g. "bytes 0-0/1048576" or "bytes */0"
    let (_, total_part) = header_val.split_once('/')?;
    let trimmed = total_part.trim();
    if trimmed == "*" {
        return None;
    }
    trimmed.parse::<u64>().ok()
}

/// First byte and file size (when known) of the part a `206` answer carries.
fn parse_content_range(header_val: &str) -> Option<(u64, Option<u64>)> {
    let range = header_val.trim().strip_prefix("bytes")?;
    let start = range.split_once('-')?.0.trim().parse().ok()?;
    Some((start, parse_content_range_total(range)))
}

fn content_range_total(res: &Answer) -> Option<u64> {
    res.headers().get("content-range").and_then(|v| v.to_str().ok()).and_then(parse_content_range_total)
}

/// Whether a `206` answer starts at `offset` of the file being downloaded.
/// Anything else (a cache that returns another part, a file replaced by one of
/// another size, no `Content-Range` at all) would corrupt the file in silence.
fn continues_at(res: &Answer, offset: u64, total: Option<u64>) -> bool {
    res.headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .and_then(parse_content_range)
        .is_some_and(|(start, size)| {
            start == offset && size.is_none_or(|size| total.is_none_or(|total| size == total))
        })
}

/// Whether an answer is a web page to look at. A server can also call a file so by mistake, but then
/// it says that the answer is to be saved.
fn is_page(res: &Answer) -> bool {
    let header = |name| res.headers().get(name).and_then(|v| v.to_str().ok()).unwrap_or_default().trim_start();
    let starts = |text: &str, with: &str| text.get(..with.len()).is_some_and(|start| start.eq_ignore_ascii_case(with));
    is_page_type(header("content-type")) && !starts(header("content-disposition"), "attachment")
}

/// Whether a content type is that of a web page.
pub fn is_page_type(content_type: &str) -> bool {
    let kind = content_type.split(';').next().unwrap_or_default().trim();
    ["text/html", "application/xhtml+xml"].iter().any(|page| kind.eq_ignore_ascii_case(page))
}

/// Ask for the file at once, from its first byte on. The answer tells its size and whether the server
/// sends parts, so nothing is asked about it before: each question would be one more round trip, and
/// often one more connection, before the first byte.
fn open_download(agent: &ureq::Agent, req: &DownloadRequest) -> Opened {
    let refused = Opened { final_url: req.url.clone(), total: None, supports_range: false, answer: None, silent: false };
    let (final_url, res) = match call_following_redirects(agent, &req.url, req, Some("bytes=0-")) {
        Ok(answered) => answered,
        Err(e) => return Opened { silent: e.starts_with("timeout"), ..refused },
    };
    match res.status().as_u16() {
        206 if continues_at(&res, 0, None) => {
            Opened { final_url, total: content_range_total(&res), supports_range: true, answer: Some(res), silent: false }
        }
        200 => {
            Opened { final_url, total: parse_content_length(&res), supports_range: false, answer: Some(res), silent: false }
        }
        // An empty file has no first byte, and some servers want no `Range` at all.
        _ => refused,
    }
}

/// Write all of `buf` at exact file `offset` without moving a shared cursor.
#[cfg(windows)]
fn write_all_at(file: &File, mut offset: u64, mut buf: &[u8]) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = file.seek_write(buf, offset)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "failed to write chunk to disk"));
        }
        buf = &buf[n..];
        offset += n as u64;
    }
    Ok(())
}

/// Write all of `buf` at exact file `offset` without moving a shared cursor.
#[cfg(unix)]
fn write_all_at(file: &File, mut offset: u64, mut buf: &[u8]) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    while !buf.is_empty() {
        let n = file.write_at(buf, offset)?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "failed to write chunk to disk"));
        }
        buf = &buf[n..];
        offset += n as u64;
    }
    Ok(())
}

/// What Windows reads before it opens a file from the Internet (zone 3). The address and the page it
/// came from are left out: they can hold private tokens, and whoever gets the file can read them.
#[cfg(any(windows, test))]
const MARK_OF_THE_WEB: &str = "[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=about:internet\r\n";

/// Put the [`MARK_OF_THE_WEB`] on a file, in its `Zone.Identifier` stream.
#[cfg(windows)]
pub fn mark_from_internet(path: &Path) -> io::Result<()> {
    let mut tries_left = 10;
    loop {
        match mark_once(path) {
            Err(e) if is_in_use(&e) && tries_left > 0 => {
                tries_left -= 1;
                std::thread::sleep(Duration::from_millis(50));
            }
            result => return result,
        }
    }
}

#[cfg(windows)]
fn mark_once(path: &Path) -> io::Result<()> {
    // An antivirus may have taken the file away, and to write the stream would make a new, empty one.
    fs::metadata(path)?;
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    fs::write(&stream, MARK_OF_THE_WEB)
}

/// An antivirus reads new files, and keeps them to itself for a moment.
#[cfg(windows)]
pub fn is_in_use(e: &io::Error) -> bool {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    matches!(e.raw_os_error(), Some(ACCESS_DENIED | SHARING_VIOLATION | LOCK_VIOLATION))
}

/// Why a whole file didn't get its name. An antivirus answers with numbers of its own, or takes the file
/// away: then the folder and the free space have nothing to do with it.
pub fn save_error(e: &io::Error) -> String {
    #[cfg(windows)]
    {
        const FILE_NOT_FOUND: i32 = 2;
        const VIRUS_INFECTED: i32 = 225;
        const VIRUS_DELETED: i32 = 226;
        if is_in_use(e) || matches!(e.raw_os_error(), Some(FILE_NOT_FOUND | VIRUS_INFECTED | VIRUS_DELETED)) {
            return format!("{TAKEN}{e}");
        }
    }
    format!("could not save file: {e}")
}

/// Give a whole file its name and its mark, and say which name it got. One try, for a thread that
/// can't wait: when the file [is in use](is_in_use), ask again a little later.
#[cfg(windows)]
pub fn save_once(part: &Path, dest: &Path, replaces: bool) -> io::Result<PathBuf> {
    match mark_once(part) {
        Err(e) if is_in_use(&e) => return Err(e),
        Err(e) => tracing::warn!("a download could not be marked as coming from the Internet: {e}"),
        Ok(()) => {}
    }
    let dest = free_name(dest, replaces);
    fs::rename(part, &dest)?;
    Ok(dest)
}

/// The name for a whole file. Another program may have written one of this name meanwhile.
fn free_name(dest: &Path, replaces: bool) -> PathBuf {
    if replaces || !is_taken(dest) {
        return dest.to_path_buf();
    }
    let (dir, name) = (dest.parent().unwrap_or(Path::new("")), dest.file_name().unwrap_or_default());
    unique_path(dir, &name.to_string_lossy(), is_taken, &HashSet::new())
}

/// The part file again, for one more worker. Never through a link.
fn open_part(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    #[cfg(windows)]
    {
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        std::os::windows::fs::OpenOptionsExt::custom_flags(&mut options, FILE_FLAG_OPEN_REPARSE_POINT);
    }
    options.open(path)
}

/// Tell the system that a file came from the Internet. FAT32, exFAT and some network drives have no
/// place for that: the file is as good there as before.
pub fn mark_as_download(file: &Path) {
    #[cfg(windows)]
    let marked = mark_from_internet(file);
    #[cfg(not(windows))]
    let marked = crate::platform::quarantine(file);
    if let Err(e) = marked {
        tracing::warn!("a file could not be marked as coming from the Internet: {e}");
    }
}

/// Whether the file has the mark, so that the system asks before it runs a program. On a disk that keeps
/// no marks there is none, and Linux has none.
pub fn is_marked(file: &Path) -> bool {
    #[cfg(windows)]
    {
        let mut stream = file.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        File::open(stream).is_ok()
    }
    #[cfg(not(windows))]
    crate::platform::is_quarantined(file)
}

/// Atomically finalize `<dest>.gwpart` -> `<dest>` (handling Windows overwrite semantics).
fn finalize_part_file(part: &Path, dest: &Path) -> io::Result<()> {
    // The rename keeps the mark, so the file never has its own name without it.
    mark_as_download(part);
    match crate::config::patiently(|| fs::rename(part, dest)) {
        Ok(()) => Ok(()),
        Err(first_err) => {
            #[cfg(windows)]
            {
                if dest.exists() {
                    let _ = fs::remove_file(dest);
                    if fs::rename(part, dest).is_ok() {
                        return Ok(());
                    }
                }
            }
            Err(first_err)
        }
    }
}

/// How fast something arrives, without the jumps, and how long the rest takes.
#[derive(Debug)]
pub(crate) struct SpeedTracker {
    last_at: Instant,
    last_bytes: u64,
    smoothed_bps: f64,
}

impl SpeedTracker {
    pub(crate) fn new() -> Self {
        Self { last_at: Instant::now(), last_bytes: 0, smoothed_bps: 0.0 }
    }

    pub(crate) fn sample(&mut self, bytes: u64, total: Option<u64>, paused: bool) -> (u64, Option<u64>) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_at).as_secs_f64();
        if paused {
            self.last_at = now;
            self.last_bytes = bytes;
            self.smoothed_bps = 0.0;
            return (0, None);
        }
        if dt > 0.01 {
            let delta = bytes.saturating_sub(self.last_bytes) as f64;
            let inst = delta / dt;
            self.smoothed_bps = if self.smoothed_bps == 0.0 {
                inst
            } else {
                0.35 * inst + 0.65 * self.smoothed_bps
            };
            self.last_at = now;
            self.last_bytes = bytes;
        }
        let speed = self.smoothed_bps.round().max(0.0) as u64;
        let eta = total.and_then(|t| {
            if t > bytes && speed > 0 { Some((t - bytes).div_ceil(speed)) } else { None }
        });
        (speed, eta)
    }
}

#[derive(Debug, Clone, Copy)]
struct ActiveSlice {
    cursor: u64,
    end: u64,
    active: bool,
    /// Since when it waits for the first byte.
    waits: Option<Instant>,
}

impl ActiveSlice {
    fn new(cursor: u64, end: u64) -> Self {
        Self { cursor, end, active: true, waits: Some(Instant::now()) }
    }

    fn is_late(&self) -> bool {
        self.active && self.cursor > 0 && self.waits.is_some_and(|since| since.elapsed() >= LATE)
    }
}

struct WorkPool {
    /// The first part, for worker 0: its answer is already open.
    start: Option<(u64, u64)>,
    queue: Vec<(u64, u64)>,
    active: Vec<ActiveSlice>,
    total: u64,
    /// The connections that still work.
    working: usize,
    fallback_to_single: bool,
    fatal_error: Option<String>,
}

impl WorkPool {
    fn new(total: u64, num_workers: usize) -> Self {
        let mut queue = Vec::with_capacity(num_workers);
        let chunk = total / (num_workers as u64);
        let mut start = 0u64;
        for i in 0..num_workers {
            let end = if i + 1 == num_workers {
                total - 1
            } else {
                (start + chunk).saturating_sub(1)
            };
            if start <= end {
                queue.push((start, end));
            }
            start = end + 1;
        }
        queue.reverse();
        let active = vec![ActiveSlice { cursor: 0, end: 0, active: false, waits: None }; num_workers];
        let start = queue.pop();
        Self { start, queue, active, total, working: num_workers, fallback_to_single: false, fatal_error: None }
    }

    /// The server doesn't want this connection next to the others: leave what is missing to them.
    /// `false` for the last one, which has nobody to leave it to.
    fn step_back(&mut self, worker_id: usize, cursor: u64) -> bool {
        if self.working < 2 {
            return false;
        }
        let slice = &mut self.active[worker_id];
        if slice.active && cursor <= slice.end {
            self.queue.push((cursor, slice.end));
        }
        slice.active = false;
        self.working -= 1;
        true
    }

    /// The part right after that of `worker_id`, when nobody loads it: an answer that goes on to the end
    /// of the file brings that one too. Many links work for one request only.
    fn go_on(&mut self, worker_id: usize) -> Option<u64> {
        let next = self.active[worker_id].end + 1;
        let end = if let Some(at) = self.queue.iter().position(|&(start, _)| start == next) {
            self.queue.swap_remove(at).1
        } else {
            // Also one that isn't late yet: a server that refuses it may say so only after this one is done,
            // and a link for one request can't be asked again.
            let waiting = self.active.iter_mut().find(|slice| {
                slice.active && slice.cursor == next && slice.waits.is_some() && slice.end >= next
            })?;
            // It finds nothing left to do once its answer comes.
            std::mem::replace(&mut waiting.end, next - 1)
        };
        self.active[worker_id].end = end;
        Some(end)
    }

    /// Pop the next slice or dynamically steal the upper half of the largest
    /// remaining active slice (if >= 256 KiB remains).
    fn acquire(&mut self, worker_id: usize) -> Option<(u64, u64)> {
        if self.fallback_to_single || self.fatal_error.is_some() {
            self.active[worker_id].active = false;
            return None;
        }
        let own = if worker_id == 0 { self.start.take() } else { None };
        if let Some((start, end)) = own.or_else(|| self.queue.pop()) {
            self.active[worker_id] = ActiveSlice::new(start, end);
            return Some((start, end));
        }
        // All of a part that still waits for its first byte.
        if let Some(late) = self.active.iter_mut().enumerate().find_map(|(id, slice)| {
            (id != worker_id && slice.is_late() && slice.cursor <= slice.end).then_some(slice)
        }) {
            let (start, end) = (late.cursor, late.end);
            late.end = start - 1;
            self.active[worker_id] = ActiveSlice::new(start, end);
            return Some((start, end));
        }

        // Dynamic work-stealing: find the active slice with the most remaining bytes.
        let mut best_idx = None;
        let mut best_rem = 0u64;
        for (idx, slice) in self.active.iter().enumerate() {
            if idx == worker_id || !slice.active || slice.cursor > slice.end {
                continue;
            }
            let rem = slice.end - slice.cursor + 1;
            if rem >= MIN_STEAL_REMAINING_BYTES && rem > best_rem {
                best_rem = rem;
                best_idx = Some(idx);
            }
        }
        if let Some(victim_idx) = best_idx {
            let victim = &mut self.active[victim_idx];
            let half = (victim.end - victim.cursor) / 2;
            let mid = victim.cursor + half;
            if mid < victim.end {
                let stolen_start = mid + 1;
                let stolen_end = victim.end;
                victim.end = mid;
                self.active[worker_id] = ActiveSlice::new(stolen_start, stolen_end);
                return Some((stolen_start, stolen_end));
            }
        }

        self.active[worker_id].active = false;
        None
    }
}

enum MultipartOutcome {
    Done,
    FallbackToSingle,
    Failed(String),
}

fn run_download(
    request: DownloadRequest,
    control: DownloadControl,
    on_event: Arc<dyn Fn(DownloaderEvent) + Send + Sync>,
) {
    let mut total = None;
    let mut dest = request.dest_path.clone();
    let agent = build_agent(&request.url);
    let opened = open_download(&agent, &request);
    if let Some(size) = request.offered {
        let page = request.not_a_page && opened.answer.as_ref().is_some_and(is_page);
        if !opened.supports_range || opened.total != Some(size) || page || !control.settle() {
            on_event(DownloaderEvent::Refused { id: request.id });
            return;
        }
        on_event(DownloaderEvent::Accepted { id: request.id });
    }
    let saved = transfer(&request, &agent, opened, &control, &on_event, &mut total).and_then(|()| {
        let part = control.part().take().ok_or("cancelled")?;
        dest = free_name(&dest, request.replaces);
        let named = finalize_part_file(&part, &dest).or_else(|e| {
            // Another program may have the file open that it should replace. All of it came, so it stays,
            // under the next free name.
            let other = free_name(&dest, false);
            if other == dest {
                return Err(e);
            }
            dest = other;
            finalize_part_file(&part, &dest)
        });
        // Without any name it stays where it is.
        named.map_err(|e| save_error(&e))
    });
    control.drop_part();
    // Whatever the transfer says: once cancelled, its file is gone and nothing works.
    let cancelled = control.is_cancelled();
    if cancelled && saved.is_ok() {
        // While the file got its name.
        let _ = fs::remove_file(&dest);
    }
    let success = saved.is_ok() && !cancelled;
    let error = saved.err().filter(|_| !cancelled);
    if let Some(error) = &error {
        tracing::warn!("download {} failed: {error}", request.id);
    }
    let final_path = success.then_some(dest);
    on_event(DownloaderEvent::Finished { id: request.id, success, cancelled, final_path, total, error });
}

/// Get the whole file into its `.gwpart`. After a cancel the answer means nothing.
fn transfer(
    request: &DownloadRequest,
    agent: &ureq::Agent,
    mut opened: Opened,
    control: &DownloadControl,
    on_event: &Arc<dyn Fn(DownloaderEvent) + Send + Sync>,
    total: &mut Option<u64>,
) -> Result<(), String> {
    if request.not_a_page && opened.answer.as_ref().is_some_and(is_page) {
        return Err(PAGE_INSTEAD.to_string());
    }
    let part_path = part_path_for(&request.dest_path);
    if let Some(parent) = request.dest_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("could not create download folder: {e}"))?;
    }
    *total = opened.total;

    let want_multipart = request.accelerated
        && opened.supports_range
        && opened.total.is_some_and(|t| t >= request.min_multipart_bytes && t >= MIN_SLICE_BYTES * 2);
    if want_multipart
        && let Some(size) = opened.total
    {
        let max_by_size = (size / MIN_SLICE_BYTES).max(1) as usize;
        let workers = request.connections.resolve(size).min(max_by_size).clamp(1, MAX_WORKERS);
        if workers > 1 {
            let first = opened.answer.take();
            match run_multipart(request, &opened.final_url, first, &part_path, size, workers, control, on_event) {
                MultipartOutcome::Done => return Ok(()),
                MultipartOutcome::Failed(error) => return Err(error),
                MultipartOutcome::FallbackToSingle => {
                    tracing::debug!("download {}: no parallel ranges, one stream instead", request.id);
                    control.drop_part();
                    // Re-resolve from the original URL so expiring signed CDN redirects stay fresh.
                    opened.final_url = request.url.clone();
                }
            }
        }
    }
    // Either a small file, a server without ranges, no acceleration, or the 403/429 fallback.
    run_single_stream(agent, request, &part_path, opened, control, on_event, total)
}

#[allow(clippy::too_many_arguments)]
fn run_multipart(
    request: &DownloadRequest,
    target_url: &str,
    mut first: Option<Answer>,
    part_path: &Path,
    total: u64,
    num_workers: usize,
    control: &DownloadControl,
    on_event: &Arc<dyn Fn(DownloaderEvent) + Send + Sync>,
) -> MultipartOutcome {
    // Pre-allocate exact target size once so every worker can write to its offset
    // through an independent OS file handle with zero lock contention.
    {
        let file = match control.create_part(part_path) {
            Ok(f) => f,
            Err(e) => return MultipartOutcome::Failed(format!("create part file: {e}")),
        };
        crate::platform::allow_holes(&file);
        if let Err(e) = file.set_len(total) {
            return MultipartOutcome::Failed(format!("preallocate part file: {e}"));
        }
    }

    let pool = Arc::new(Mutex::new(WorkPool::new(total, num_workers)));
    let received = Arc::new(AtomicU64::new(0));
    let remaining_workers = Arc::new(AtomicUsize::new(num_workers));
    let done_signal = Arc::new((Mutex::new(()), Condvar::new()));

    let mut handles = Vec::with_capacity(num_workers);
    for worker_id in 0..num_workers {
        let req_clone = request.clone();
        let target_clone = target_url.to_string();
        let part_clone = part_path.to_path_buf();
        let pool_clone = Arc::clone(&pool);
        let recv_clone = Arc::clone(&received);
        let ctrl_clone = control.clone();
        let opened = first.take();
        let rem_clone = Arc::clone(&remaining_workers);
        let done_clone = Arc::clone(&done_signal);

        let spawned = std::thread::Builder::new()
            .name(format!("gw-dl-{}-w{worker_id}", request.id))
            .spawn(move || {
                multipart_worker(
                    worker_id,
                    &req_clone,
                    &target_clone,
                    opened,
                    &part_clone,
                    &pool_clone,
                    &recv_clone,
                    &ctrl_clone,
                );
                if rem_clone.fetch_sub(1, Ordering::SeqCst) == 1 {
                    let _g = done_clone.0.lock();
                    done_clone.1.notify_all();
                }
            });
        match spawned {
            Ok(h) => handles.push(h),
            Err(e) => {
                if let Ok(mut p) = pool.lock() {
                    p.fatal_error = Some(format!("spawn worker {worker_id}: {e}"));
                }
                if remaining_workers.fetch_sub(1, Ordering::SeqCst) == 1 {
                    let _g = done_signal.0.lock();
                    done_signal.1.notify_all();
                }
            }
        }
    }

    // Coordinator progress loop: wakes every 120 ms (or immediately when all
    // workers finish) and emits smoothed speed & ETA without flooding the UI.
    let mut tracker = SpeedTracker::new();
    let segments = u8::try_from(num_workers).unwrap_or(MAX_WORKERS as u8);
    loop {
        if remaining_workers.load(Ordering::SeqCst) == 0 {
            break;
        }
        let guard = match done_signal.0.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        };
        if remaining_workers.load(Ordering::SeqCst) == 0 {
            break;
        }
        let _ = done_signal.1.wait_timeout(guard, PROGRESS_INTERVAL);
        if control.is_cancelled() {
            // Without the workers: one that waits for a silent server ends when its time is up.
            return MultipartOutcome::Failed("cancelled".to_string());
        }
        if remaining_workers.load(Ordering::SeqCst) == 0 {
            break;
        }
        let bytes = received.load(Ordering::Relaxed);
        if bytes == total {
            // What still waits for an answer has nothing left to write.
            handles.clear();
            break;
        }
        let (speed_bps, eta_secs) = tracker.sample(bytes, Some(total), control.is_paused());
        on_event(DownloaderEvent::Progress {
            id: request.id,
            received: bytes,
            total: Some(total),
            speed_bps,
            eta_secs,
            segments,
        });
    }

    // Join all workers so every OS file handle on `part_path` is closed before rename/delete.
    for h in handles {
        let _ = h.join();
    }

    let (fallback, fatal) = match pool.lock() {
        Ok(p) => (p.fallback_to_single, p.fatal_error.clone()),
        Err(p) => {
            let guard = p.into_inner();
            (guard.fallback_to_single, guard.fatal_error.clone())
        }
    };

    if fallback {
        return MultipartOutcome::FallbackToSingle;
    }
    if let Some(err) = fatal {
        return MultipartOutcome::Failed(err);
    }

    let got = received.load(Ordering::Relaxed);
    if got != total {
        return MultipartOutcome::Failed(format!("incomplete multi-part transfer: {got}/{total} bytes"));
    }

    // Emit final 100% progress snapshot before rename.
    let (speed_bps, _) = tracker.sample(total, Some(total), false);
    on_event(DownloaderEvent::Progress {
        id: request.id,
        received: total,
        total: Some(total),
        speed_bps,
        eta_secs: Some(0),
        segments,
    });
    MultipartOutcome::Done
}

#[allow(clippy::too_many_arguments)]
fn multipart_worker(
    worker_id: usize,
    request: &DownloadRequest,
    target_url: &str,
    mut opened: Option<Answer>,
    part_path: &Path,
    pool: &Arc<Mutex<WorkPool>>,
    received: &Arc<AtomicU64>,
    control: &DownloadControl,
) {
    let file = match open_part(part_path) {
        Ok(f) => f,
        Err(e) => {
            if let Ok(mut p) = pool.lock() {
                p.fatal_error.get_or_insert_with(|| format!("open part file: {e}"));
            }
            return;
        }
    };
    let agent = build_agent(&request.url);
    let mut buf = vec![0u8; WORKER_BUF_BYTES];
    let (mut mine, mut silences) = (0u64, Silences::default());

    loop {
        if !control.wait_if_paused() {
            return;
        }
        let next_slice = match pool.lock() {
            Ok(mut p) => {
                let next = p.acquire(worker_id);
                if next.is_none() {
                    p.working = p.working.saturating_sub(1);
                }
                next
            }
            Err(_) => return,
        };
        let Some((mut cursor, initial_end)) = next_slice else {
            return;
        };
        let mut current_end = initial_end;
        let mut attempt = 0usize;

        while cursor <= current_end {
            if !control.wait_if_paused() {
                return;
            }
            // Refresh end boundary in case another worker stole our tail while we paused/retried.
            if let Ok(p) = pool.lock() {
                if p.fallback_to_single || p.fatal_error.is_some() {
                    return;
                }
                current_end = p.active[worker_id].end;
            }
            if cursor > current_end {
                break;
            }

            let range_hdr = format!("bytes={cursor}-{current_end}");
            let first = opened.take().filter(|_| cursor == 0);
            // The first request asked for all of the file.
            let to_the_end = first.is_some();
            if !to_the_end && let Ok(mut p) = pool.lock() {
                p.active[worker_id].waits = Some(Instant::now());
            }
            let call_res = match first {
                Some(answer) => Ok(answer),
                None => call_following_redirects(&agent, target_url, request, Some(&range_hdr)).map(|(_, r)| r),
            };
            let step_back = |cursor| pool.lock().is_ok_and(|mut p| p.step_back(worker_id, cursor));

            let mut res = match call_res {
                Ok(r) => r,
                Err(e) => {
                    // A connection can break by chance once.
                    if (attempt > 0 || e.starts_with("timeout")) && step_back(cursor) {
                        return;
                    }
                    if attempt < RETRY_BACKOFF_MS.len() {
                        let delay = Duration::from_millis(RETRY_BACKOFF_MS[attempt]);
                        attempt += 1;
                        if !control.sleep_interruptible(delay) {
                            return;
                        }
                        continue;
                    }
                    if let Ok(mut p) = pool.lock() {
                        p.fatal_error.get_or_insert_with(|| format!("range request failed: {e}"));
                    }
                    return;
                }
            };

            let status = res.status().as_u16();
            // Too many connections for the server, or it gives the file only once.
            if status != 206 && step_back(cursor) {
                return;
            }
            if matches!(status, 200 | 416 | 405 | 501) || (attempt == RETRY_BACKOFF_MS.len() && status != 206) {
                if let Ok(mut p) = pool.lock() {
                    p.fallback_to_single = true;
                }
                return;
            }
            if status != 206 {
                if attempt < RETRY_BACKOFF_MS.len() {
                    let delay = Duration::from_millis(RETRY_BACKOFF_MS[attempt]);
                    attempt += 1;
                    if !control.sleep_interruptible(delay) {
                        return;
                    }
                }
                continue;
            }

            if let Ok(mut p) = pool.lock()
                && !continues_at(&res, cursor, Some(p.total))
            {
                if !p.step_back(worker_id, cursor) {
                    p.fallback_to_single = true;
                }
                return;
            }

            let mut reader = res.body_mut().as_reader();
            let mut paused_mid_stream = false;
            let (mut io_failed, mut silent) = (false, false);

            loop {
                if control.is_cancelled() {
                    return;
                }
                if control.is_paused() {
                    // Close stream cleanly while paused; on resume we issue a fresh Range from `cursor`.
                    paused_mid_stream = true;
                    break;
                }
                // Check latest end boundary (may have been shrunk by a work-stealing thief).
                if let Ok(p) = pool.lock() {
                    if p.fallback_to_single || p.fatal_error.is_some() {
                        return;
                    }
                    current_end = p.active[worker_id].end;
                }
                if cursor > current_end {
                    let more = pool.lock().ok().filter(|_| to_the_end).and_then(|mut p| p.go_on(worker_id));
                    let Some(end) = more else { break };
                    current_end = end;
                }
                let remaining = (current_end - cursor + 1) as usize;
                let max_read = buf.len().min(remaining);

                match reader.read(&mut buf[..max_read]) {
                    Ok(0) => break,
                    Ok(n) => {
                        // Re-check end after blocking read in case a thief stole the tail mid-read.
                        let write_len = if let Ok(mut p) = pool.lock() {
                            if p.fallback_to_single || p.fatal_error.is_some() {
                                return;
                            }
                            current_end = p.active[worker_id].end;
                            if cursor > current_end {
                                0
                            } else {
                                let rem_now = (current_end - cursor + 1) as usize;
                                let take = n.min(rem_now);
                                p.active[worker_id].cursor = cursor + take as u64;
                                p.active[worker_id].waits = None;
                                take
                            }
                        } else {
                            return;
                        };
                        if write_len == 0 {
                            break;
                        }
                        if let Err(e) = write_all_at(&file, cursor, &buf[..write_len]) {
                            if let Ok(mut p) = pool.lock() {
                                p.fatal_error.get_or_insert_with(|| format!("disk write failed: {e}"));
                            }
                            return;
                        }
                        cursor += write_len as u64;
                        mine += write_len as u64;
                        received.fetch_add(write_len as u64, Ordering::Relaxed);
                        attempt = 0; // progress made: reset transient retry counter
                        if write_len < n {
                            break;
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        io_failed = true;
                        silent = is_silence(&e) && !silences.go_on(mine);
                        break;
                    }
                }
            }

            if paused_mid_stream {
                continue;
            }
            if cursor > current_end {
                break;
            }
            if io_failed || cursor <= current_end {
                if (attempt > 0 || silent) && step_back(cursor) {
                    return;
                }
                if silent {
                    if let Ok(mut p) = pool.lock() {
                        p.fatal_error.get_or_insert_with(|| SILENT.to_string());
                    }
                    return;
                }
                if attempt < RETRY_BACKOFF_MS.len() {
                    let delay = Duration::from_millis(RETRY_BACKOFF_MS[attempt]);
                    attempt += 1;
                    if !control.sleep_interruptible(delay) {
                        return;
                    }
                    continue;
                }
                if let Ok(mut p) = pool.lock() {
                    p.fatal_error.get_or_insert_with(|| "stream truncated before range end".to_string());
                }
                return;
            }
        }
    }
}

fn run_single_stream(
    agent: &ureq::Agent,
    request: &DownloadRequest,
    part_path: &Path,
    opened: Opened,
    control: &DownloadControl,
    on_event: &Arc<dyn Fn(DownloaderEvent) + Send + Sync>,
    total: &mut Option<u64>,
) -> Result<(), String> {
    let cancelled = || Err("cancelled".to_string());
    let file = control.create_part(part_path).map_err(|e| format!("create part file: {e}"))?;
    let mut buf = vec![0u8; WORKER_BUF_BYTES];
    let mut received = 0u64;
    let Opened { final_url: mut current_url, total: _, mut supports_range, answer: mut first, silent } = opened;
    let mut tracker = SpeedTracker::new();
    let mut last_emit = Instant::now() - PROGRESS_INTERVAL;
    // A server that says nothing gets one more request, not three: each takes half a minute.
    let mut attempt = if silent { SINGLE_RETRY_BACKOFF_MS.len() } else { 0 };
    // Paused with the connection open, because the server can't go on from the middle. It may close it.
    let mut pauses = control.pauses.load(Ordering::SeqCst);
    let mut started_over = false;
    let mut silences = Silences::default();

    loop {
        if !control.wait_if_paused() {
            return cancelled();
        }

        let resuming = received > 0 && supports_range;
        let range_hdr = resuming.then(|| format!("bytes={received}-"));

        let answered = match first.take() {
            Some(answer) => Ok((current_url.clone(), answer)),
            None => call_following_redirects(agent, &current_url, request, range_hdr.as_deref()),
        };
        let mut res = match answered {
            Ok((resolved_url, r)) => {
                current_url = resolved_url;
                r
            }
            Err(e) => {
                if attempt < SINGLE_RETRY_BACKOFF_MS.len() && (received == 0 || supports_range) {
                    let delay = Duration::from_millis(SINGLE_RETRY_BACKOFF_MS[attempt]);
                    attempt += 1;
                    if !control.sleep_interruptible(delay) {
                        return cancelled();
                    }
                    continue;
                }
                return Err(if received == 0 { format!("{NO_ANSWER}{e}") } else { format!("network error: {e}") });
            }
        };

        let status = res.status().as_u16();
        if received == 0 && request.not_a_page && (200..=299).contains(&status) && is_page(&res) {
            return Err(PAGE_INSTEAD.to_string());
        }
        if (500..=599).contains(&status) {
            if attempt < SINGLE_RETRY_BACKOFF_MS.len() && (received == 0 || supports_range) {
                let delay = Duration::from_millis(SINGLE_RETRY_BACKOFF_MS[attempt]);
                attempt += 1;
                if !control.sleep_interruptible(delay) {
                    return cancelled();
                }
                continue;
            }
            return Err(format!("HTTP status {status}"));
        }
        if resuming && status == 200 {
            // Server ignored Range on resume: restart cleanly from byte 0.
            supports_range = false;
            received = 0;
            if let Err(e) = file.set_len(0) {
                return Err(format!("truncate part file: {e}"));
            }
            if let Some(cl) = parse_content_length(&res) {
                *total = Some(cl);
            }
        } else if resuming && status == 206 {
            if !continues_at(&res, received, *total) {
                // Not the part we are missing: start over, without asking for parts.
                supports_range = false;
                received = 0;
                if let Err(e) = file.set_len(0) {
                    return Err(format!("truncate part file: {e}"));
                }
                continue;
            }
            *total = content_range_total(&res).or(*total);
        } else if (200..=299).contains(&status) {
            // A `206` can carry less than the whole file.
            if status != 206
                && let Some(cl) = parse_content_length(&res)
            {
                *total = Some(cl);
            }
            if res
                .headers()
                .get("accept-ranges")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.to_ascii_lowercase().contains("bytes"))
            {
                supports_range = true;
            }
        } else {
            return Err(format!("HTTP status {status}"));
        }

        let mut reader = res.body_mut().as_reader();
        let mut paused_reconnect = false;
        let mut stream_err: Option<String> = None;

        loop {
            if control.is_cancelled() {
                return cancelled();
            }
            if control.is_paused() {
                let (_, _) = tracker.sample(received, *total, true);
                on_event(DownloaderEvent::Progress {
                    id: request.id,
                    received,
                    total: *total,
                    speed_bps: 0,
                    eta_secs: None,
                    segments: 1,
                });
                if supports_range {
                    // Close socket while paused; resume seamlessly with Range header.
                    paused_reconnect = true;
                    break;
                }
                if !control.wait_if_paused() {
                    return cancelled();
                }
            }

            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Err(e) = write_all_at(&file, received, &buf[..n]) {
                        return Err(format!("disk write failed: {e}"));
                    }
                    received += n as u64;
                    attempt = 0;
                    if last_emit.elapsed() >= PROGRESS_INTERVAL {
                        last_emit = Instant::now();
                        let (speed_bps, eta_secs) = tracker.sample(received, *total, false);
                        on_event(DownloaderEvent::Progress {
                            id: request.id,
                            received,
                            total: *total,
                            speed_bps,
                            eta_secs,
                            segments: 1,
                        });
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    if is_silence(&e) && !silences.go_on(received) {
                        return Err(SILENT.to_string());
                    }
                    stream_err = Some(e.to_string());
                    break;
                }
            }
        }

        if paused_reconnect {
            continue;
        }
        // Without a length, the end of the connection looks like the end of the file.
        let has_end = total.is_some() || res.headers().contains_key("transfer-encoding");
        // The pause can also come while this waits for the server.
        let before = std::mem::replace(&mut pauses, control.pauses.load(Ordering::SeqCst));
        if before != pauses && (stream_err.is_some() || !has_end || total.is_some_and(|t| received < t)) {
            tracing::debug!("download {}: the server did not wait, from the start again", request.id);
            received = 0;
            file.set_len(0).map_err(|e| format!("truncate part file: {e}"))?;
            continue;
        }
        // Without parts a lost connection means the whole file again: once, not for ever.
        let cut = stream_err.is_some() || total.is_some_and(|t| received < t);
        if cut && !supports_range && !std::mem::replace(&mut started_over, true) {
            received = 0;
            file.set_len(0).map_err(|e| format!("truncate part file: {e}"))?;
            if !control.sleep_interruptible(Duration::from_millis(SINGLE_RETRY_BACKOFF_MS[0])) {
                return cancelled();
            }
            continue;
        }
        if let Some(err) = stream_err {
            if supports_range && attempt < SINGLE_RETRY_BACKOFF_MS.len() {
                let delay = Duration::from_millis(SINGLE_RETRY_BACKOFF_MS[attempt]);
                attempt += 1;
                if !control.sleep_interruptible(delay) {
                    return cancelled();
                }
                continue;
            }
            return Err(format!("stream error: {err}"));
        }
        if let Some(expected) = *total
            && received < expected
        {
            if supports_range && attempt < SINGLE_RETRY_BACKOFF_MS.len() {
                let delay = Duration::from_millis(SINGLE_RETRY_BACKOFF_MS[attempt]);
                attempt += 1;
                if !control.sleep_interruptible(delay) {
                    return cancelled();
                }
                continue;
            }
            return Err(format!("short read: {received}/{expected}"));
        }

        let _ = file.sync_data();
        drop(file);
        *total = Some(total.unwrap_or(received));
        let (speed_bps, _) = tracker.sample(received, *total, false);
        on_event(DownloaderEvent::Progress {
            id: request.id,
            received,
            total: *total,
            speed_bps,
            eta_secs: Some(0),
            segments: 1,
        });
        return Ok(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    use std::io::{BufRead, BufReader, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};

    fn deterministic_payload(len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
        for _ in 0..len {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            out.push((x >> 32) as u8);
        }
        out
    }

    fn hash_bytes(bytes: &[u8]) -> u64 {
        let mut h = DefaultHasher::new();
        bytes.hash(&mut h);
        h.finish()
    }

    /// Lightweight local HTTP test server supporting optional `Range` requests
    /// and per-connection bandwidth throttling.
    struct TestServer {
        addr: SocketAddr,
        stop: Arc<AtomicBool>,
        /// Method of each request.
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            let _ = TcpStream::connect(self.addr);
        }
    }

    fn start_test_server(payload: Arc<Vec<u8>>, support_range: bool, rate_bps_per_conn: Option<u64>) -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let data = Arc::clone(&payload);
                let log = Arc::clone(&log);
                std::thread::spawn(move || {
                    handle_test_conn(stream, &data, support_range, rate_bps_per_conn, &log);
                });
            }
        });

        TestServer { addr, stop, requests }
    }

    /// A server that can't send parts, and that hangs up in the middle of the first answer, a moment
    /// after `paused`.
    fn impatient_server(payload: Vec<u8>, with_length: bool, paused: Arc<AtomicBool>) -> (SocketAddr, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (addr, answers) = (listener.local_addr().unwrap(), Arc::new(AtomicUsize::new(0)));
        let count = Arc::clone(&answers);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let first = count.fetch_add(1, Ordering::SeqCst) == 0;
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                while lines.next().is_some_and(|line| line.is_ok_and(|line| !line.is_empty())) {}
                let length = if with_length { format!("Content-Length: {}\r\n", payload.len()) } else { String::new() };
                let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\n{length}Connection: close\r\n\r\n").as_bytes());
                let _ = stream.write_all(if first { &payload[..payload.len() / 2] } else { &payload });
                if first {
                    while !paused.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    std::thread::sleep(Duration::from_millis(300));
                }
            }
        });
        (addr, answers)
    }

    #[test]
    fn a_pause_that_the_server_does_not_wait_for_costs_a_new_start() {
        // At once, or when the download waits for more already.
        for (with_length, pause_after, rests) in
            [(true, 0, 1200), (false, 0, 1200), (true, 300, 1200), (false, 300, 1200), (true, 300, 0)]
        {
            let payload = deterministic_payload(300_000);
            let was_paused = Arc::new(AtomicBool::new(false));
            let (addr, answers) = impatient_server(payload.clone(), with_length, Arc::clone(&was_paused));
            let dir = tempfile::tempdir().unwrap();
            let request = DownloadRequest::new(
                1,
                format!("http://{addr}/file"),
                dir.path().join("file.bin"),
                true,
                DownloadAccelConnections::Auto,
            );
            let (tx, rx) = std::sync::mpsc::channel();
            let control = spawn(request, move |event| drop(tx.send(event)));
            let mut paused = false;
            let ended = loop {
                match rx.recv_timeout(Duration::from_secs(20)).expect("the download ends") {
                    DownloaderEvent::Progress { received, .. } if received > 0 && !paused => {
                        paused = true;
                        let (control, was_paused) = (control.clone(), Arc::clone(&was_paused));
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_millis(pause_after));
                            control.pause();
                            was_paused.store(true, Ordering::SeqCst);
                            std::thread::sleep(Duration::from_millis(rests));
                            control.resume();
                        });
                    }
                    DownloaderEvent::Finished { success, final_path, error, .. } => break (success, final_path, error),
                    _ => {}
                }
            };
            assert!(paused, "it went on after a pause");
            assert_eq!(ended, (true, Some(dir.path().join("file.bin")), None));
            assert!(fs::read(dir.path().join("file.bin")).unwrap() == payload, "the whole file, once");
            assert_eq!(answers.load(Ordering::SeqCst), 2);
        }
    }

    #[test]
    fn a_file_that_appeared_meanwhile_is_not_replaced() {
        let payload = Arc::new(deterministic_payload(200_000));
        let server = start_test_server(Arc::clone(&payload), false, Some(400_000));
        let dir = tempfile::tempdir().unwrap();
        let theirs = dir.path().join("report.pdf");
        for (replaces, name, expected) in [(false, "report (1).pdf", "theirs"), (true, "report.pdf", "")] {
            let _ = fs::remove_file(&theirs);
            let mut request = DownloadRequest::new(
                1,
                format!("http://{}/file", server.addr),
                theirs.clone(),
                false,
                DownloadAccelConnections::Auto,
            );
            request.replaces = replaces;
            let (tx, rx) = std::sync::mpsc::channel();
            let _control = spawn(request, move |event| drop(tx.send(event)));
            fs::write(&theirs, "theirs").unwrap();
            let path = loop {
                if let DownloaderEvent::Finished { final_path, .. } = rx.recv_timeout(Duration::from_secs(20)).unwrap() {
                    break final_path.expect("it worked");
                }
            };
            assert_eq!(path, dir.path().join(name));
            assert!(fs::read(&path).unwrap() == *payload);
            assert!(replaces || fs::read_to_string(&theirs).unwrap() == expected);
        }
    }

    /// The person replaces a file that another program still has open.
    #[cfg(windows)]
    #[test]
    fn a_whole_file_is_never_thrown_away() {
        use std::os::windows::fs::OpenOptionsExt;
        let payload = Arc::new(deterministic_payload(50_000));
        let server = start_test_server(Arc::clone(&payload), false, None);
        let dir = tempfile::tempdir().unwrap();
        let theirs = dir.path().join("report.pdf");
        fs::write(&theirs, "theirs").unwrap();
        let only_to_read = File::options().read(true).share_mode(1).open(&theirs).unwrap();
        let url = format!("http://{}/file", server.addr);
        let mut request = DownloadRequest::new(1, url, theirs.clone(), false, DownloadAccelConnections::Auto);
        request.replaces = true;
        let (tx, rx) = std::sync::mpsc::channel();
        let _control = spawn(request, move |event| drop(tx.send(event)));
        let path = loop {
            if let DownloaderEvent::Finished { final_path, .. } = rx.recv_timeout(Duration::from_secs(20)).unwrap() {
                break final_path.expect("it has another name");
            }
        };
        assert_eq!(path, dir.path().join("report (1).pdf"));
        assert!(fs::read(&path).unwrap() == *payload);
        drop(only_to_read);
        assert_eq!(fs::read_to_string(&theirs).unwrap(), "theirs");

        let taken_away = dir.path().join("setup.exe.gwpart");
        assert!(save_once(&taken_away, &dir.path().join("setup.exe"), false).is_err());
        assert!(!taken_away.exists() && !dir.path().join("setup.exe").exists(), "no empty file in its place");
    }

    fn handle_test_conn(mut stream: TcpStream, payload: &[u8], support_range: bool, rate_bps: Option<u64>, log: &Mutex<Vec<String>>) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
        let Ok(cloned) = stream.try_clone() else { return };
        let mut reader = BufReader::new(cloned);

        let mut request_line = String::new();
        if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
            return;
        }
        let method = request_line.split_whitespace().next().unwrap_or("GET").to_string();
        log.lock().unwrap().push(method.clone());
        let mut range_hdr: Option<String> = None;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case("range")
            {
                range_hdr = Some(v.trim().to_string());
            }
        }

        let total = payload.len();
        if method == "HEAD" {
            let accept = if support_range { "Accept-Ranges: bytes\r\n" } else { "Accept-Ranges: none\r\n" };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {total}\r\n{accept}Connection: close\r\n\r\n"
            );
            let _ = stream.write_all(resp.as_bytes());
            return;
        }

        if support_range
            && let Some(r) = range_hdr
            && let Some(spec) = r.strip_prefix("bytes=")
            && let Some((s, e)) = spec.split_once('-')
        {
            let start = s.parse::<usize>().unwrap_or(0);
            let end = if e.is_empty() {
                total.saturating_sub(1)
            } else {
                e.parse::<usize>().unwrap_or(total.saturating_sub(1)).min(total.saturating_sub(1))
            };
            if start <= end && end < total {
                let slice = &payload[start..=end];
                let hdr = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {}-{}/{}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                    slice.len(),
                    start,
                    end,
                    total
                );
                if stream.write_all(hdr.as_bytes()).is_ok() {
                    write_throttled(&mut stream, slice, rate_bps);
                }
                return;
            }
        }

        let hdr = format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n");
        if stream.write_all(hdr.as_bytes()).is_ok() {
            write_throttled(&mut stream, payload, rate_bps);
        }
    }

    fn write_throttled(stream: &mut TcpStream, data: &[u8], rate_bps: Option<u64>) {
        let Some(bps) = rate_bps else {
            let _ = stream.write_all(data);
            return;
        };
        let chunk_size = 16 * 1024;
        let started = Instant::now();
        let mut sent = 0usize;
        for chunk in data.chunks(chunk_size) {
            if stream.write_all(chunk).is_err() {
                return;
            }
            sent += chunk.len();
            let target_elapsed = Duration::from_secs_f64(sent as f64 / bps as f64);
            let actual = started.elapsed();
            if target_elapsed > actual {
                std::thread::sleep(target_elapsed - actual);
            }
        }
    }

    #[test]
    fn multipart_is_faster_and_byte_exact_under_per_conn_throttle() {
        let payload = Arc::new(deterministic_payload(512 * 1024));
        let expected_hash = hash_bytes(&payload);
        // Throttle each connection to 256 KiB/s (~2.0s single-stream vs ~0.5s with 4 connections).
        let server = start_test_server(Arc::clone(&payload), true, Some(256 * 1024));
        let url = format!("http://{}/archive.bin", server.addr);
        let dir = tempfile::tempdir().unwrap();

        // The best of a few: a busy computer makes any one of them slow.
        let mut speedup = 0.0;
        for run in 0..3 {
            // 1. Single-stream baseline
            let single_dest = dir.path().join(format!("single{run}.bin"));
            let mut req_single =
                DownloadRequest::new(1, url.clone(), single_dest.clone(), false, DownloadAccelConnections::Four);
            req_single.min_multipart_bytes = 64 * 1024;
            let t0 = Instant::now();
            run_blocking(req_single, DownloadControl::new(), |_| {});
            let single_dur = t0.elapsed();

            let single_bytes = fs::read(&single_dest).expect("single output exists");
            assert_eq!(single_bytes.len(), payload.len());
            assert_eq!(hash_bytes(&single_bytes), expected_hash);

            // 2. Multi-part accelerated (4 connections)
            let multi_dest = dir.path().join(format!("multi{run}.bin"));
            let mut req_multi =
                DownloadRequest::new(2, url.clone(), multi_dest.clone(), true, DownloadAccelConnections::Four);
            req_multi.min_multipart_bytes = 64 * 1024;
            let max_segments = Arc::new(AtomicUsize::new(0));
            let max_seg_cb = Arc::clone(&max_segments);
            let t1 = Instant::now();
            run_blocking(req_multi, DownloadControl::new(), move |ev| {
                if let DownloaderEvent::Progress { segments, .. } = ev {
                    max_seg_cb.fetch_max(segments as usize, Ordering::Relaxed);
                }
            });
            let multi_dur = t1.elapsed();

            let multi_bytes = fs::read(&multi_dest).expect("multi output exists");
            assert_eq!(multi_bytes.len(), payload.len());
            assert_eq!(hash_bytes(&multi_bytes), expected_hash);
            assert_eq!(multi_bytes, *payload);
            assert!(!part_path_for(&multi_dest).exists(), ".gwpart must be renamed away");
            assert!(max_segments.load(Ordering::Relaxed) >= 4, "expected 4 parallel segments");

            speedup = single_dur.as_secs_f64() / multi_dur.as_secs_f64().max(0.001);
            if speedup >= 2.2 {
                break;
            }
        }
        assert!(speedup >= 2.2, "expected >= 2.2x speedup from 4-part download, got {speedup:.2}x");
    }

    /// A server whose `206` answers always carry the first bytes of the file,
    /// whatever part was asked for. With `cut`, the first plain answer stops
    /// halfway, so the client has to ask for the rest.
    fn start_wrong_range_server(payload: Arc<Vec<u8>>, cut: bool) -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let cut = Arc::new(AtomicBool::new(cut));

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                let data = Arc::clone(&payload);
                let cut = Arc::clone(&cut);
                std::thread::spawn(move || {
                    let Ok(cloned) = stream.try_clone() else { return };
                    let mut lines = BufReader::new(cloned).lines().map_while(Result::ok);
                    let head = lines.next().unwrap_or_default().starts_with("HEAD");
                    let asked = lines.take_while(|l| !l.is_empty()).find_map(|l| {
                        let (start, end) = l.to_ascii_lowercase().strip_prefix("range: bytes=")?.split_once('-').map(
                            |(s, e)| (s.parse::<usize>().unwrap_or(0), e.parse::<usize>().unwrap_or(usize::MAX)),
                        )?;
                        Some(end.min(data.len() - 1) - start + 1)
                    });
                    let total = data.len();
                    let (status, body) = match asked {
                        Some(len) => (format!("206 Partial Content\r\nContent-Range: bytes 0-{}/{total}", len - 1), len),
                        None => ("200 OK".to_string(), total),
                    };
                    let header =
                        format!("HTTP/1.1 {status}\r\nContent-Length: {body}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n");
                    let _ = stream.write_all(header.as_bytes());
                    if !head {
                        let sent = if asked.is_none() && cut.swap(false, Ordering::SeqCst) { body / 2 } else { body };
                        let _ = stream.write_all(&data[..sent]);
                    }
                });
            }
        });
        TestServer { addr, stop, requests: Arc::default() }
    }

    #[test]
    fn a_part_from_the_wrong_place_never_reaches_the_file() {
        let payload = Arc::new(deterministic_payload(512 * 1024));
        let dir = tempfile::tempdir().unwrap();
        // In parts, and in one stream that has to be resumed.
        for accelerated in [true, false] {
            let server = start_wrong_range_server(Arc::clone(&payload), !accelerated);
            let dest = dir.path().join(format!("file-{accelerated}.bin"));
            let url = format!("http://{}/file.bin", server.addr);
            let mut req = DownloadRequest::new(11, url, dest.clone(), accelerated, DownloadAccelConnections::Four);
            req.min_multipart_bytes = 64 * 1024;
            run_blocking(req, DownloadControl::new(), |_| {});
            let bytes = fs::read(&dest).expect("the download finishes");
            assert!(bytes == *payload, "corrupted file (in parts: {accelerated}, {} bytes)", bytes.len());
        }
    }

    #[test]
    fn the_first_answer_already_brings_the_file() {
        let dir = tempfile::tempdir().unwrap();
        for (ranges, len, requests) in [(true, 64 * 1024, 1), (false, 512 * 1024, 1), (true, 512 * 1024, 4)] {
            let payload = Arc::new(deterministic_payload(len));
            // Slow enough that no part ends early and helps another one, which is a new request.
            let server = start_test_server(Arc::clone(&payload), ranges, Some(256 * 1024));
            let dest = dir.path().join(format!("{ranges}-{len}.bin"));
            let url = format!("http://{}/file.bin", server.addr);
            let mut req = DownloadRequest::new(12, url, dest.clone(), true, DownloadAccelConnections::Four);
            req.min_multipart_bytes = 256 * 1024;
            run_blocking(req, DownloadControl::new(), |_| {});
            assert!(fs::read(&dest).expect("the download finishes") == *payload);
            let asked = server.requests.lock().unwrap();
            assert!(!asked.iter().any(|m| m == "HEAD"), "asked about the file instead of asking for it");
            assert!(asked.len() <= requests, "{} requests, {requests} are enough", asked.len());
        }
    }

    #[test]
    fn a_download_can_take_as_long_as_it_needs() {
        let agent = build_agent("");
        let limits = agent.config().timeouts();
        assert_eq!((limits.global, limits.per_call, limits.recv_body), (None, None, None));
    }

    #[test]
    fn a_failure_is_told_in_words() {
        let say = |error: &str| reason_text("pt-BR", error);
        let (lost, disk) = (say("stream error: Peer disconnected"), say("create part file: denied"));
        assert!(lost != disk && !lost.contains("Peer") && !disk.contains("denied"), "{lost} {disk}");
        for error in ["network error: could not connect", "short read: 1/2", "stream truncated before range end"] {
            assert_eq!(say(error), lost, "{error}");
        }
        for error in ["preallocate part file: x", "disk write failed: x", "could not save file: x"] {
            assert_eq!(say(error), disk, "{error}");
        }
        for error in ["HTTP status 404", "unexpected range HTTP status 404"] {
            assert!(say(error).contains("404") && !say(error).contains("HTTP"), "{error}");
        }
        let unsafe_address = say(&format!("other: {UNSAFE}in the local network"));
        assert!(unsafe_address != lost && !unsafe_address.contains(UNSAFE), "{unsafe_address}");
        let error = format!("{NO_FOLDER}D:\\Fotos: 2026");
        for (lang, _) in crate::i18n::available_languages() {
            let text = reason_text(lang, &error);
            assert!(text.contains("D:\\Fotos: 2026") && !text.contains(NO_FOLDER), "{text}");
        }
    }

    #[test]
    fn content_range_is_read_whole() {
        assert_eq!(parse_content_range("bytes 100-199/1000"), Some((100, Some(1000))));
        assert_eq!(parse_content_range("bytes 0-0/*"), Some((0, None)));
        assert_eq!(parse_content_range("bytes */1000"), None);
        assert_eq!(parse_content_range("items 0-1/2"), None);
        assert_eq!(parse_content_range(""), None);
    }

    #[test]
    fn non_range_server_falls_back_transparently_to_single_stream() {
        let payload = Arc::new(deterministic_payload(192 * 1024));
        let server = start_test_server(Arc::clone(&payload), false, None);
        let url = format!("http://{}/plain.bin", server.addr);
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("plain.bin");

        let mut req = DownloadRequest::new(10, url, dest.clone(), true, DownloadAccelConnections::Four);
        req.min_multipart_bytes = 64 * 1024;
        let finished = Arc::new(AtomicBool::new(false));
        let fin_cb = Arc::clone(&finished);
        run_blocking(req, DownloadControl::new(), move |ev| {
            if let DownloaderEvent::Finished { success, .. } = ev {
                fin_cb.store(success, Ordering::SeqCst);
            }
        });

        assert!(finished.load(Ordering::SeqCst));
        assert_eq!(fs::read(&dest).unwrap(), *payload);
        assert!(!part_path_for(&dest).exists());
        #[cfg(windows)]
        assert_eq!(mark_of(&dest), MARK_OF_THE_WEB);
        #[cfg(windows)]
        assert!(is_marked(&dest) && !is_marked(dir.path()));
    }

    #[test]
    fn the_mark_of_the_web_names_the_internet_and_no_address() {
        let lines: Vec<_> = MARK_OF_THE_WEB.split("\r\n").collect();
        assert_eq!(lines, ["[ZoneTransfer]", "ZoneId=3", "HostUrl=about:internet", ""]);
        assert!(!MARK_OF_THE_WEB.contains("http") && !MARK_OF_THE_WEB.contains("Referrer"));
    }

    #[cfg(windows)]
    fn mark_of(path: &Path) -> String {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        fs::read_to_string(stream).unwrap_or_default()
    }

    #[cfg(windows)]
    #[test]
    fn a_file_has_the_mark_as_soon_as_it_has_its_name() {
        let dir = tempfile::tempdir().unwrap();
        // Also over a file that is already there, and with letters outside ASCII.
        let dest = dir.path().join("instalação ё.exe");
        let part = part_path_for(&dest);
        fs::write(&dest, "old").unwrap();
        fs::write(&part, "new").unwrap();
        finalize_part_file(&part, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"new");
        assert_eq!(mark_of(&dest), MARK_OF_THE_WEB);
    }

    /// A file system without streams refuses the mark; so does a path that has no place for one.
    #[cfg(windows)]
    #[test]
    fn a_mark_that_does_not_fit_is_an_error_and_no_panic() {
        let dir = tempfile::tempdir().unwrap();
        assert!(mark_from_internet(&dir.path().join("missing").join("file.zip")).is_err());
    }

    #[test]
    fn cancel_removes_part_file_cleanly() {
        let payload = Arc::new(deterministic_payload(512 * 1024));
        // Slow throttle so cancel lands mid-flight.
        let server = start_test_server(Arc::clone(&payload), true, Some(64 * 1024));
        let url = format!("http://{}/slow.bin", server.addr);
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("slow.bin");
        let part = part_path_for(&dest);

        let mut req = DownloadRequest::new(20, url, dest.clone(), true, DownloadAccelConnections::Four);
        req.min_multipart_bytes = 64 * 1024;
        let control = DownloadControl::new();
        let ctrl_cancel = control.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            ctrl_cancel.cancel();
        });

        let was_cancelled = Arc::new(AtomicBool::new(false));
        let was_success = Arc::new(AtomicBool::new(false));
        let c_cb = Arc::clone(&was_cancelled);
        let s_cb = Arc::clone(&was_success);
        run_blocking(req, control, move |ev| {
            if let DownloaderEvent::Finished { success, cancelled, .. } = ev {
                s_cb.store(success, Ordering::SeqCst);
                c_cb.store(cancelled, Ordering::SeqCst);
            }
        });

        assert!(!was_success.load(Ordering::SeqCst));
        assert!(was_cancelled.load(Ordering::SeqCst));
        assert!(!dest.exists(), "cancelled download must not leave final file");
        assert!(!part.exists(), "cancelled download must delete .gwpart");
    }

    /// A server that stops in the middle: nothing arrives that would wake the workers up.
    #[test]
    fn cancel_does_not_wait_for_a_silent_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut open = Vec::new();
            for mut stream in listener.incoming().flatten() {
                let mut ask = [0; 1024];
                let n = stream.read(&mut ask).unwrap_or(0);
                let ask = String::from_utf8_lossy(&ask[..n]).to_ascii_lowercase();
                let parts = ask.contains("/parts");
                let from: u64 = ask.split_once("range: bytes=").map_or(0, |(_, r)| r.split_once('-').unwrap().0.parse().unwrap());
                let head = if parts {
                    format!("206 Partial Content\r\nContent-Range: bytes {from}-999999/1000000\r\nContent-Length: {}", 1_000_000 - from)
                } else {
                    "200 OK\r\nContent-Length: 1000000".to_string()
                };
                let _ = write!(stream, "HTTP/1.1 {head}\r\n\r\nbegin");
                open.push(stream); // and not a byte more
            }
        });
        for kind in ["parts", "stream"] {
            let dir = tempfile::tempdir().unwrap();
            let dest = dir.path().join("file.bin");
            let url = format!("http://{addr}/{kind}");
            let mut req = DownloadRequest::new(21, url, dest.clone(), true, DownloadAccelConnections::Four);
            req.min_multipart_bytes = 1;
            let (tell, told) = std::sync::mpsc::channel();
            let control = spawn(req, move |ev| drop(tell.send(ev)));
            let started = Instant::now();
            while !part_path_for(&dest).exists() && started.elapsed() < Duration::from_secs(10) {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(Duration::from_millis(100));
            assert!(part_path_for(&dest).exists(), "{kind}: it started");
            control.cancel();
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0, "{kind}: the partial file goes with the cancel");
            if kind == "parts" {
                let end = told.iter().find_map(|ev| match ev {
                    DownloaderEvent::Finished { success, cancelled, .. } => Some((success, cancelled)),
                    _ => None,
                });
                assert_eq!(end, Some((false, true)));
                assert!(started.elapsed() < Duration::from_secs(20), "it does not wait for its workers");
            }
            // The same place is free for another try.
            assert!(DownloadControl::new().create_part(&part_path_for(&dest)).is_ok());
        }
    }

    /// A server with one answer for everything. An empty one means that it says nothing.
    fn server_that_says(head: &'static str, body: &'static [u8]) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut open = Vec::new();
            for mut stream in listener.incoming().flatten() {
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                while lines.next().is_some_and(|line| line.is_ok_and(|line| !line.is_empty())) {}
                if head.is_empty() {
                    open.push(stream);
                    continue;
                }
                let _ = write!(stream, "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(body);
            }
        });
        addr
    }

    /// Ask for a file that the web engine holds, with this many bytes. Everything that is told.
    fn take_over(addr: SocketAddr, size: u64, dest: &Path) -> Vec<DownloaderEvent> {
        let url = format!("http://{addr}/file");
        let mut request = DownloadRequest::new(1, url, dest.to_path_buf(), true, DownloadAccelConnections::Four);
        (request.offered, request.not_a_page) = (Some(size), true);
        let (tell, told) = std::sync::mpsc::channel();
        let _control = spawn(request, move |event| drop(tell.send(event)));
        told.iter().filter(|event| !matches!(event, DownloaderEvent::Progress { .. })).collect()
    }

    #[test]
    fn the_file_that_the_engine_holds_is_taken_only_when_it_is_the_same() {
        let payload = Arc::new(deterministic_payload(300_000));
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("setup.exe");
        let size = payload.len() as u64;

        let with_parts = start_test_server(Arc::clone(&payload), true, None);
        let told = take_over(with_parts.addr, size, &dest);
        assert!(
            matches!(told[..], [DownloaderEvent::Accepted { id: 1 }, DownloaderEvent::Finished { success: true, .. }]),
            "{told:?}"
        );
        assert!(fs::read(&dest).unwrap() == *payload);
        fs::remove_file(&dest).unwrap();

        let in_one_piece = start_test_server(Arc::clone(&payload), false, None);
        for (addr, size, what) in [
            (with_parts.addr, size + 1, "another size"),
            (in_one_piece.addr, size, "no parts"),
            (server_that_says("403 Forbidden", b"no"), size, "only for the browser"),
            (server_that_says("410 Gone", b"gone"), size, "only once"),
            (server_that_says("200 OK\r\nContent-Type: text/html", b"<h1>Just a moment"), size, "a page"),
        ] {
            let told = take_over(addr, size, &dest);
            assert!(matches!(told[..], [DownloaderEvent::Refused { id: 1 }]), "{what}: {told:?}");
            assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0, "{what}: nothing is written");
        }
    }

    #[test]
    fn only_one_writes_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let ask = |addr: SocketAddr| {
            let url = format!("http://{addr}/file");
            let dest = dir.path().join("a.iso");
            let mut request = DownloadRequest::new(1, url, dest, true, DownloadAccelConnections::Four);
            request.offered = Some(300_000);
            let (tell, told) = std::sync::mpsc::channel();
            (spawn(request, move |event| drop(tell.send(event))), told)
        };
        let (control, _told) = ask(server_that_says("", b""));
        assert!(control.withdraw(), "no answer yet: the engine writes it");
        assert!(control.is_cancelled());
        assert!(!control.withdraw(), "that is settled");

        let slow = start_test_server(Arc::new(deterministic_payload(300_000)), true, Some(100_000));
        let (control, told) = ask(slow.addr);
        assert!(matches!(told.recv_timeout(Duration::from_secs(20)), Ok(DownloaderEvent::Accepted { .. })));
        assert!(!control.withdraw(), "too late, this one has begun");
        assert!(!control.is_cancelled());
        control.cancel();
    }

    #[test]
    fn a_page_is_not_saved_as_a_program() {
        let get = |addr: SocketAddr, not_a_page| {
            let dir = tempfile::tempdir().unwrap();
            let dest = dir.path().join("setup.exe");
            let url = format!("http://{addr}/setup.exe");
            let mut request = DownloadRequest::new(1, url, dest, true, DownloadAccelConnections::Four);
            request.not_a_page = not_a_page;
            let (tell, told) = std::sync::mpsc::channel();
            let _control = spawn(request, move |event| drop(tell.send(event)));
            let error = told.iter().find_map(|event| match event {
                DownloaderEvent::Finished { error, .. } => Some(error),
                _ => None,
            });
            (error.unwrap(), fs::read_dir(dir.path()).unwrap().count())
        };
        let page = server_that_says("200 OK\r\nContent-Type: text/html; charset=utf-8", b"<h1>Sign in</h1>");
        assert_eq!(get(page, true), (Some(PAGE_INSTEAD.to_string()), 0));
        assert_eq!(get(page, false), (None, 1), "a page is what was asked for");
        let odd = "200 OK\r\nContent-Type: text/html\r\nContent-Disposition: attachment; filename=setup.exe";
        assert_eq!(get(server_that_says(odd, b"MZ"), true), (None, 1), "a server that names every file so");
    }

    #[test]
    fn each_end_has_its_reason() {
        for (error, key) in [
            (PAGE_INSTEAD, "downloads.reasonPage"),
            ("no answer: timeout: global", "downloads.reasonNoAnswer"),
            ("not given: 33", "downloads.reasonNotGiven"),
            ("blocked: 5", "downloads.reasonBlocked"),
            ("disk write failed: 3", "downloads.reasonDisk"),
            ("could not save file: Access denied", "downloads.reasonDisk"),
            ("taken by another program: x", "downloads.reasonTaken"),
            ("network error: 9", "downloads.reasonConnection"),
        ] {
            assert_eq!(reason_text("en", error), i18n::t("en", key), "{error}");
        }
    }

    #[test]
    fn nothing_is_created_after_a_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let control = DownloadControl::new();
        control.cancel();
        assert!(control.create_part(&dir.path().join("a.gwpart")).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn same_origin_blocks_cross_origin_cookie_leak_on_redirect() {
        assert!(same_origin("https://example.com/a", "https://example.com/b/c"));
        assert!(same_origin("https://EXAMPLE.com:443/a", "https://example.com/b"));
        assert!(!same_origin("https://example.com/a", "https://cdn.example.net/b"));
        assert!(!same_origin("https://example.com/a", "http://example.com/b"));
        assert!(!same_origin("http://127.0.0.1:8080/a", "http://127.0.0.1:8081/b"));

        let mut req = DownloadRequest::new(
            1,
            "http://127.0.0.1:8080/start".into(),
            PathBuf::from("out.bin"),
            false,
            DownloadAccelConnections::Four,
        );
        req.cookies = Some("session=secret".into());
        let agent = build_agent("");
        let same = apply_common_headers(agent.get("http://127.0.0.1:8080/next"), &req, "http://127.0.0.1:8080/next")
            .headers_ref()
            .and_then(|h| h.get("cookie"))
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        assert_eq!(same.as_deref(), Some("session=secret"));

        let cross = apply_common_headers(agent.get("http://127.0.0.1:9090/next"), &req, "http://127.0.0.1:9090/next")
            .headers_ref()
            .and_then(|h| h.get("cookie"))
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        assert_eq!(cross, None);
    }

    #[test]
    fn another_site_does_not_learn_the_address_of_the_page() {
        let mut req = DownloadRequest::new(
            1,
            "https://cdn.test/file.bin".into(),
            PathBuf::from("out.bin"),
            false,
            DownloadAccelConnections::Four,
        );
        req.referer = Some("https://app.test/doc?token=XYZ#part".into());
        let agent = build_agent("");
        let sent = |to: &str| {
            let request = apply_common_headers(agent.get(to), &req, to);
            request.headers_ref().and_then(|h| h.get("referer")).and_then(|v| v.to_str().ok()).map(str::to_string)
        };
        assert_eq!(sent("https://app.test/file.bin").as_deref(), Some("https://app.test/doc?token=XYZ"));
        assert_eq!(sent("https://cdn.test/file.bin").as_deref(), Some("https://app.test/"));
        assert_eq!(sent("http://cdn.test/file.bin"), None);
    }

    #[test]
    fn redirect_and_head_405_fallback_completes_byte_exact_with_percent_name() {
        let payload = Arc::new(deterministic_payload(192 * 1024));
        let expected_hash = hash_bytes(&payload);
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind redirect test server");
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let received_cookie_on_target = Arc::new(Mutex::new(None::<String>));
        let cookie_slot = Arc::clone(&received_cookie_on_target);

        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { continue };
                let data = Arc::clone(&payload);
                let cookie_out = Arc::clone(&cookie_slot);
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let Ok(cloned) = stream.try_clone() else { return };
                    let mut reader = BufReader::new(cloned);
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        return;
                    }
                    let mut parts = line.split_whitespace();
                    let method = parts.next().unwrap_or("GET").to_string();
                    let path = parts.next().unwrap_or("/").to_string();
                    let mut range_hdr: Option<String> = None;
                    let mut cookie_hdr: Option<String> = None;
                    loop {
                        let mut hdr = String::new();
                        if reader.read_line(&mut hdr).unwrap_or(0) == 0 || hdr == "\r\n" || hdr == "\n" {
                            break;
                        }
                        if let Some((k, v)) = hdr.split_once(':') {
                            if k.trim().eq_ignore_ascii_case("range") {
                                range_hdr = Some(v.trim().to_string());
                            } else if k.trim().eq_ignore_ascii_case("cookie") {
                                cookie_hdr = Some(v.trim().to_string());
                            }
                        }
                    }

                    if path == "/start" {
                        let resp = "HTTP/1.1 302 Found\r\nLocation: /files/Firefox%20Installer.exe\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                        let _ = stream.write_all(resp.as_bytes());
                        return;
                    }
                    if path == "/files/Firefox%20Installer.exe" {
                        if let Some(c) = cookie_hdr {
                            *cookie_out.lock().unwrap() = Some(c);
                        }
                        if method == "HEAD" {
                            let resp = "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = stream.write_all(resp.as_bytes());
                            return;
                        }
                        let total = data.len();
                        if let Some(r) = range_hdr
                            && let Some(spec) = r.strip_prefix("bytes=")
                            && let Some((s, e)) = spec.split_once('-')
                        {
                            let start = s.parse::<usize>().unwrap_or(0);
                            let end = if e.is_empty() {
                                total.saturating_sub(1)
                            } else {
                                e.parse::<usize>().unwrap_or(total.saturating_sub(1)).min(total.saturating_sub(1))
                            };
                            if start <= end && end < total {
                                let slice = &data[start..=end];
                                let hdr = format!(
                                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{total}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                                    slice.len()
                                );
                                if stream.write_all(hdr.as_bytes()).is_ok() {
                                    let _ = stream.write_all(slice);
                                }
                                return;
                            }
                        }
                        let hdr = format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n");
                        if stream.write_all(hdr.as_bytes()).is_ok() {
                            let _ = stream.write_all(&data);
                        }
                    }
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let file_name = percent_encoding::percent_decode_str("Firefox%20Installer.exe").decode_utf8_lossy();
        let dest = dir.path().join(crate::downloads::sanitize_file_name(&file_name));
        assert_eq!(dest.file_name().and_then(|n| n.to_str()), Some("Firefox Installer.exe"));

        let mut req = DownloadRequest::new(
            42,
            format!("http://{addr}/start"),
            dest.clone(),
            true,
            DownloadAccelConnections::Four,
        );
        req.min_multipart_bytes = 64 * 1024;
        req.cookies = Some("sid=ok".into());

        let result_err: Arc<Mutex<Option<String>>> = Arc::default();
        let err_cb = Arc::clone(&result_err);
        let ok = Arc::new(AtomicBool::new(false));
        let ok_cb = Arc::clone(&ok);
        run_blocking(req, DownloadControl::new(), move |ev| {
            if let DownloaderEvent::Finished { success, error, .. } = ev {
                ok_cb.store(success, Ordering::SeqCst);
                *err_cb.lock().unwrap() = error;
            }
        });

        stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(addr);

        assert!(ok.load(Ordering::SeqCst), "download should succeed: {:?}", result_err.lock().unwrap());
        assert_eq!(*result_err.lock().unwrap(), None);
        assert_eq!(received_cookie_on_target.lock().unwrap().as_deref(), Some("sid=ok"));
        let bytes = fs::read(&dest).unwrap();
        assert_eq!(hash_bytes(&bytes), expected_hash);
    }

    /// Servers as they are, and what the person gets from each: the file, whole.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Odd {
        /// More than one connection at a time gets this status.
        OnlyOne(u16),
        /// The others wait, without an answer.
        OnlyOneAnswers,
        /// A link for one request.
        Once,
        /// The same, and the others hear about it only when the first one is done with its part.
        OnceSaidLate,
        /// Never more than so many bytes for a range.
        Short(usize),
        /// No size.
        NoLength,
        /// Hangs up in the middle of each answer.
        Cuts,
        /// Can't send parts, and hangs up in the middle of the first answer.
        CutsOnce,
        /// Sends one hundredth of the first answer, and nothing after that.
        StopsOnce,
        /// The same each time.
        Stops,
        /// Refuses any range.
        NoRange,
        Redirects,
    }

    fn odd_server(payload: Arc<Vec<u8>>, odd: Odd) -> TestServer {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().unwrap();
        let (stop, requests) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Vec::new())));
        let (stop_bg, log, busy) = (Arc::clone(&stop), Arc::clone(&requests), Arc::new(AtomicUsize::new(0)));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_bg.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let (data, log, busy) = (Arc::clone(&payload), Arc::clone(&log), Arc::clone(&busy));
                std::thread::spawn(move || {
                    let others = busy.fetch_add(1, Ordering::SeqCst);
                    let _ = answer_oddly(stream, &data, odd, others, &log);
                    busy.fetch_sub(1, Ordering::SeqCst);
                });
            }
        });
        TestServer { addr, stop, requests }
    }

    fn answer_oddly(mut stream: TcpStream, data: &[u8], odd: Odd, others: usize, log: &Mutex<Vec<String>>) -> io::Result<()> {
        let lines: Vec<String> =
            BufReader::new(stream.try_clone()?).lines().map_while(Result::ok).take_while(|l| !l.is_empty()).collect();
        let Some(asked) = lines.first().cloned() else { return Ok(()) };
        let turn = {
            let mut log = log.lock().unwrap();
            log.push(asked.clone());
            log.len()
        };
        let wait = |mut stream: TcpStream| {
            // Until the other side has enough of it.
            let _ = io::Read::read(&mut stream, &mut [0]);
            Ok(())
        };
        let mut say = |status: &str, more: &str| write!(stream, "HTTP/1.1 {status}\r\n{more}Connection: close\r\n\r\n");
        let empty = "Content-Length: 0\r\n";
        match odd {
            Odd::OnlyOne(status) if others > 0 => return say(&format!("{status} No"), empty),
            Odd::OnlyOneAnswers if others > 0 => return wait(stream),
            Odd::Once if turn > 1 => return say("403 Forbidden", empty),
            Odd::OnceSaidLate if turn > 1 => {
                std::thread::sleep(Duration::from_millis(600));
                return say("403 Forbidden", empty);
            }
            Odd::Redirects if !asked.contains("there") => return say("302 Found", &format!("Location: /there\r\n{empty}")),
            _ => {}
        }
        let range = lines.iter().find_map(|l| {
            let (start, end) = l.to_ascii_lowercase().strip_prefix("range: bytes=")?.split_once('-').map(|(s, e)| (s.parse(), e.parse()))?;
            Some((start.unwrap_or(0), end.unwrap_or(usize::MAX).min(data.len() - 1)))
        });
        let mut sent = match (range, odd) {
            (Some(_), Odd::NoRange) => return say("416 Range Not Satisfiable", empty),
            (Some((start, end)), odd) if !matches!(odd, Odd::NoLength | Odd::CutsOnce) => {
                let end = if let Odd::Short(most) = odd { end.min(start + most - 1) } else { end };
                let size = format!("Content-Range: bytes {start}-{end}/{}\r\nContent-Length: {}\r\n", data.len(), end + 1 - start);
                say("206 Partial Content", &size)?;
                &data[start..=end]
            }
            _ => {
                say("200 OK", &if odd == Odd::NoLength { String::new() } else { format!("Content-Length: {}\r\n", data.len()) })?;
                data
            }
        };
        let stops = odd == Odd::Stops || (odd == Odd::StopsOnce && turn == 1);
        if stops {
            sent = &sent[..sent.len() / 100];
        } else if odd == Odd::Cuts || (odd == Odd::CutsOnce && turn == 1) {
            sent = &sent[..(sent.len() / 2).max(4096).min(sent.len())];
        }
        // Slow enough that the other connections come meanwhile.
        for piece in sent.chunks(32 * 1024) {
            stream.write_all(piece)?;
            std::thread::sleep(Duration::from_millis(4));
        }
        if stops { wait(stream) } else { Ok(()) }
    }

    /// Smaller than one part, and big enough for several.
    const SMALL_AND_BIG: [usize; 2] = [40_000, 3 * 1024 * 1024];

    fn get_oddly(odd: Odd, len: usize) -> (Option<u64>, Option<String>, Vec<String>, Duration) {
        let payload = Arc::new(deterministic_payload(len));
        let server = odd_server(Arc::clone(&payload), odd);
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("linux.iso.torrent");
        // Nothing in the address says what it is.
        let req = DownloadRequest::new(1, format!("http://{}/get", server.addr), dest.clone(), true, DownloadAccelConnections::Four);
        let (events, start) = (Arc::new(Mutex::new(None)), Instant::now());
        let told = Arc::clone(&events);
        run_blocking(req, DownloadControl::new(), move |event| {
            if let DownloaderEvent::Finished { error, .. } = event {
                *told.lock().unwrap() = error;
            }
        });
        let error = events.lock().unwrap().take();
        (fs::read(&dest).ok().map(|b| hash_bytes(&b)), error, server.requests.lock().unwrap().clone(), start.elapsed())
    }

    #[test]
    fn a_file_comes_whole_from_any_server() {
        use Odd::*;
        let servers = [
            OnlyOne(503), OnlyOne(429), OnlyOne(403), OnlyOneAnswers, Once, OnceSaidLate, Short(100_000), NoLength, Cuts, CutsOnce,
            StopsOnce, NoRange, Redirects,
        ];
        let tries: Vec<_> = servers
            .into_iter()
            .flat_map(|odd| SMALL_AND_BIG.map(|len| (odd, len, std::thread::spawn(move || get_oddly(odd, len)))))
            .collect();
        for (odd, len, got) in tries {
            let (hash, error, requests, took) = got.join().unwrap();
            assert_eq!(hash, Some(hash_bytes(&deterministic_payload(len))), "{odd:?} {len}: {error:?} {requests:?}");
            assert!(took < SILENCE + Duration::from_secs(20), "{odd:?} {len} took {took:?}");
        }
    }

    #[test]
    fn a_pause_in_the_middle_keeps_the_file_whole() {
        let len = SMALL_AND_BIG[1];
        let payload = Arc::new(deterministic_payload(len));
        for odd in [Odd::OnlyOne(503), Odd::OnlyOneAnswers, Odd::Short(100_000), Odd::NoRange, Odd::NoLength, Odd::Cuts] {
            let server = odd_server(Arc::clone(&payload), odd);
            let dir = tempfile::tempdir().unwrap();
            let dest = dir.path().join("a.iso");
            let req = DownloadRequest::new(1, format!("http://{}/get", server.addr), dest.clone(), true, DownloadAccelConnections::Four);
            let (control, first) = (DownloadControl::new(), AtomicBool::new(true));
            let (by_person, paused) = (control.clone(), Arc::new(AtomicU64::new(0)));
            let at = Arc::clone(&paused);
            run_blocking(req, control, move |event| {
                if let DownloaderEvent::Progress { received, .. } = event
                    && received > 0
                    && first.swap(false, Ordering::SeqCst)
                {
                    at.store(received, Ordering::SeqCst);
                    by_person.pause();
                    let by_person = by_person.clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(400));
                        by_person.resume();
                    });
                }
            });
            assert!((1..len as u64).contains(&paused.load(Ordering::SeqCst)), "{odd:?} was not paused in the middle");
            let same = fs::read(&dest).is_ok_and(|file| hash_bytes(&file) == hash_bytes(&payload));
            assert!(same, "{odd:?}: {:?}", server.requests.lock().unwrap());
        }
    }

    #[test]
    fn a_server_that_falls_silent_is_given_up_with_a_reason() {
        let silent = i18n::t("en", "downloads.reasonSilent");
        for got in SMALL_AND_BIG.map(|len| std::thread::spawn(move || get_oddly(Odd::Stops, len))) {
            let (hash, error, requests, took) = got.join().unwrap();
            assert_eq!(hash, None, "a part of the file never gets its name");
            assert_eq!(error.map(|e| reason_text("en", &e)).as_deref(), Some(silent.as_str()), "{requests:?} {took:?}");
        }
    }
}
