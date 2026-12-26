//! Command line and single instance: what a launch asks for, and handing it to
//! the copy of the browser that already uses the same profile.
//!
//! The first copy holds an exclusive lock on a file in the profile (the OS
//! releases it even after a crash) and listens on a private local channel
//! ([`platform::InstanceListener`]). Later copies send their request there and
//! exit, so two processes never write the same session and database.

use std::ffi::OsString;
use std::fs::{File, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::{branding, config, i18n, navigation, platform};

const LOCK_FILE: &str = "instance.lock";
/// How long a second copy waits for the first one, which may still be starting or closing.
const HANDOVER_TIMEOUT: Duration = Duration::from_secs(15);
const RETRY_EVERY: Duration = Duration::from_millis(100);
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
/// How long a program that connected may take to say what it wants. A copy of ours says it at once.
const REQUEST_TIMEOUT: Duration = Duration::from_millis(750);
/// Programs answered at the same time.
const MAX_CONNECTIONS: usize = 8;
const ACK: &str = "ok";

/// What to show when the browser is opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchRequest {
    pub urls: Vec<String>,
    pub private: bool,
    /// Lets the desktop bring the window to the front (Linux launchers).
    pub activation: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    Open(LaunchRequest),
}

/// Reads the command line. The second value lists arguments that mean nothing to us.
pub fn parse_args(args: impl IntoIterator<Item = OsString>, dir: &Path) -> (Command, Vec<String>) {
    let mut request = LaunchRequest::default();
    let mut unknown = Vec::new();
    let mut only_addresses = false;
    for arg in args {
        let text = arg.to_string_lossy();
        if !only_addresses && text.starts_with('-') {
            match text.as_ref() {
                "--" => only_addresses = true,
                "-h" | "--help" => return (Command::Help, Vec::new()),
                "-V" | "--version" => return (Command::Version, Vec::new()),
                "--private" => request.private = true,
                "--autostart" => {}
                _ => unknown.push(text.into_owned()),
            }
        } else if let Some(url) = address_of(&text, &dir.join(&arg)) {
            request.urls.push(url);
        } else {
            unknown.push(text.into_owned());
        }
    }
    (Command::Open(request), unknown)
}

/// An address, or a file that exists, as a URL. Never a search.
fn address_of(text: &str, path: &Path) -> Option<String> {
    if !text.contains("://") && path.is_file() {
        return Url::from_file_path(path.canonicalize().ok()?).ok().map(Into::into);
    }
    navigation::normalize_url(text)
}

pub fn version_text() -> String {
    format!("{} {}", branding::APP_NAME, branding::APP_VERSION)
}

pub fn help_text(lang: &str) -> String {
    let t = |key: &str| i18n::t(lang, key);
    format!(
        "{}\n\n{}\n\n  --private        {}\n  -V, --version    {}\n  -h, --help       {}",
        version_text(),
        t("cli.usage").replace("{command}", env!("CARGO_PKG_NAME")),
        t("cli.private"),
        t("cli.version"),
        t("cli.help"),
    )
}

/// The language chosen in Settings, for text printed before the browser starts.
pub fn language() -> String {
    config::Paths::resolve().map(|p| config::load_config(&p.config_file())).unwrap_or_default().language
}

/// Holds the profile while this process lives.
pub struct Instance {
    _lock: Option<File>,
    listener: Option<platform::InstanceListener>,
}

pub enum Launch {
    /// This process is the browser.
    First(Instance),
    /// Another process took the request.
    HandedOver,
    /// Another process has the profile but does not answer.
    NotResponding,
}

/// Becomes the browser of this profile or hands `request` to the one that is running.
pub fn start(profile: &Path, request: &LaunchRequest) -> Launch {
    let deadline = Instant::now() + HANDOVER_TIMEOUT;
    loop {
        match lock_profile(profile) {
            Ok(Some(lock)) => {
                let listener = platform::InstanceListener::bind(profile)
                    .inspect_err(|e| eprintln!("{}: {e}", branding::APP_NAME))
                    .ok();
                return Launch::First(Instance { _lock: Some(lock), listener });
            }
            Ok(None) => {}
            Err(e) => {
                // A file system without locks: better two copies than none.
                eprintln!("{}: {e}", branding::APP_NAME);
                return Launch::First(Instance { _lock: None, listener: None });
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if hand_over(profile, request, left) {
            return Launch::HandedOver;
        }
        if left.is_zero() {
            return Launch::NotResponding;
        }
        // The first copy is starting (not listening yet) or closing (about to unlock).
        std::thread::sleep(RETRY_EVERY);
    }
}

fn lock_profile(profile: &Path) -> io::Result<Option<File>> {
    crate::owner_only::create_dir(profile)?;
    let file = File::options().create(true).truncate(false).write(true).open(profile.join(LOCK_FILE))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// `true` once the running copy confirms that it handled the request.
fn hand_over(profile: &Path, request: &LaunchRequest, timeout: Duration) -> bool {
    let Ok(mut stream) = platform::connect_instance(profile) else { return false };
    let Ok(mut line) = serde_json::to_string(request) else { return false };
    line.push('\n');
    let (done, answer) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reply = String::new();
        let sent = stream.write_all(line.as_bytes()).and_then(|()| stream.flush());
        let _ = sent.and_then(|()| BufReader::new(stream).take(16).read_line(&mut reply));
        let _ = done.send(reply.trim() == ACK);
    });
    answer.recv_timeout(timeout).unwrap_or(false)
}

impl Instance {
    /// Waits for requests on a sleeping thread. `on_request` must report on the
    /// sender once it handled the request; dropping it makes the other copy retry.
    ///
    /// Each program that connects has its own thread for the moment it takes, so one that says
    /// nothing doesn't keep the others waiting.
    pub fn listen(&mut self, on_request: impl Fn(LaunchRequest, mpsc::Sender<()>) + Send + Sync + 'static) {
        let Some(mut listener) = self.listener.take() else { return };
        let on_request = Arc::new(on_request);
        // Every thread has a copy: the count tells how many are busy.
        let busy = Arc::new(());
        let _ = std::thread::Builder::new().name("instance".into()).spawn(move || {
            loop {
                match listener.accept() {
                    Ok(stream) => {
                        if Arc::strong_count(&busy) > MAX_CONNECTIONS {
                            tracing::debug!("launch request ignored: too many at once");
                            continue; // closes it: that copy tries again
                        }
                        let (on_request, busy) = (Arc::clone(&on_request), Arc::clone(&busy));
                        let _ = std::thread::Builder::new().name("instance-request".into()).spawn(move || {
                            let _busy = busy;
                            if let Err(e) = answer(stream, &*on_request) {
                                tracing::debug!("launch request ignored: {e}");
                            }
                        });
                    }
                    Err(e) => {
                        tracing::warn!("not listening for other launches any more: {e}");
                        return;
                    }
                }
            }
        });
    }
}

/// The first line that arrives, which must be here within `REQUEST_TIMEOUT`.
fn read_request(stream: &mut platform::InstanceStream) -> io::Result<Vec<u8>> {
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let mut line = Vec::new();
    let mut part = [0u8; 4096];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let count = stream.read_within(&mut part, left)?;
        if let Some(end) = part[..count].iter().position(|&b| b == b'\n') {
            line.extend_from_slice(&part[..end]);
            return Ok(line);
        }
        line.extend_from_slice(&part[..count]);
        if count == 0 || line.len() > MAX_REQUEST_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
}

fn answer(
    mut stream: platform::InstanceStream,
    on_request: &impl Fn(LaunchRequest, mpsc::Sender<()>),
) -> io::Result<()> {
    let line = read_request(&mut stream)?;
    let mut request: LaunchRequest = serde_json::from_slice(&line)?;
    request.urls.retain(|url| navigation::normalize_url(url).is_some());
    let (handled, wait) = mpsc::channel();
    on_request(request, handled);
    if wait.recv().is_ok() {
        writeln!(stream, "{ACK}")?;
        stream.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str], dir: &Path) -> (Command, Vec<String>) {
        parse_args(args.iter().map(OsString::from), dir)
    }

    fn open(urls: &[&str], private: bool) -> Command {
        Command::Open(LaunchRequest { urls: urls.iter().map(ToString::to_string).collect(), private, activation: None })
    }

    #[test]
    fn command_line_is_understood() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        assert_eq!(parse(&[], dir), (open(&[], false), vec![]));
        assert_eq!(parse(&["--version"], dir).0, Command::Version);
        assert_eq!(parse(&["https://a.test", "-h"], dir).0, Command::Help);
        assert_eq!(
            parse(&["https://a.test/x?y=1", "example.com", "--private"], dir),
            (open(&["https://a.test/x?y=1", "https://example.com/"], true), vec![])
        );
        assert_eq!(parse(&["--autostart"], dir), (open(&[], false), vec![]));
        assert_eq!(
            parse(&["--nope", "two words", "javascript:alert(1)", "--", "--private"], dir),
            (open(&[], false), ["--nope", "two words", "javascript:alert(1)", "--private"].map(String::from).to_vec())
        );
    }

    #[test]
    fn existing_files_open_as_pages() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("my page.html"), "x").unwrap();
        let (Command::Open(request), unknown) = parse(&["my page.html"], dir.path()) else { panic!() };
        assert!(unknown.is_empty());
        assert!(request.urls[0].starts_with("file:///") && request.urls[0].ends_with("/my%20page.html"));
    }

    #[test]
    fn help_is_translated() {
        for (lang, _) in crate::i18n::available_languages() {
            let help = help_text(lang);
            assert!(help.starts_with(&version_text()) && help.contains("--private"), "{help}");
            assert!(!help.contains("cli.") && !help.contains('{'), "{help}");
        }
        assert_ne!(help_text("en"), help_text("pt-BR"));
    }

    #[test]
    fn second_copy_hands_its_request_over() {
        let dir = tempfile::tempdir().unwrap();
        let Launch::First(mut first) = start(dir.path(), &LaunchRequest::default()) else { panic!() };
        let (seen, requests) = mpsc::channel();
        first.listen(move |request, handled| {
            seen.send(request).unwrap();
            handled.send(()).unwrap();
        });
        let request = LaunchRequest { urls: vec!["https://a.test/".into()], private: true, activation: Some("t".into()) };
        assert!(matches!(start(dir.path(), &request), Launch::HandedOver));
        assert_eq!(requests.recv().unwrap(), request);
        assert!(matches!(start(dir.path(), &request), Launch::HandedOver), "keeps listening");
    }

    #[test]
    fn a_silent_connection_does_not_hold_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let Launch::First(mut first) = start(dir.path(), &LaunchRequest::default()) else { panic!() };
        first.listen(|_, handled| handled.send(()).unwrap());
        let _silent: Vec<_> = (0..3).map(|_| platform::connect_instance(dir.path()).unwrap()).collect();
        let mut half = platform::connect_instance(dir.path()).unwrap();
        half.write_all(b"{\"urls\":[").unwrap();
        let asked = Instant::now();
        assert!(matches!(start(dir.path(), &LaunchRequest::default()), Launch::HandedOver));
        assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());

        // With all places taken it still gets through, once those run out of time.
        let _more: Vec<_> = (0..MAX_CONNECTIONS).filter_map(|_| platform::connect_instance(dir.path()).ok()).collect();
        assert!(matches!(start(dir.path(), &LaunchRequest::default()), Launch::HandedOver));
        assert!(asked.elapsed() < 4 * REQUEST_TIMEOUT, "{:?}", asked.elapsed());
    }

    #[test]
    fn programs_that_leave_at_once_do_not_end_the_listening() {
        let dir = tempfile::tempdir().unwrap();
        let Launch::First(mut first) = start(dir.path(), &LaunchRequest::default()) else { panic!() };
        first.listen(|_, handled| handled.send(()).unwrap());
        for _ in 0..300 {
            drop(platform::connect_instance(dir.path()));
        }
        assert!(hand_over_soon(dir.path()));
    }

    /// Like `start`, without its long wait.
    fn hand_over_soon(profile: &Path) -> bool {
        let until = Instant::now() + 4 * REQUEST_TIMEOUT;
        while Instant::now() < until {
            if hand_over(profile, &LaunchRequest::default(), REQUEST_TIMEOUT) {
                return true;
            }
            std::thread::sleep(RETRY_EVERY);
        }
        false
    }

    #[test]
    fn copy_started_while_the_first_one_closes_takes_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let Launch::First(first) = start(dir.path(), &LaunchRequest::default()) else { panic!() };
        let closing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(250));
            drop(first);
        });
        assert!(matches!(start(dir.path(), &LaunchRequest::default()), Launch::First(_)));
        closing.join().unwrap();
    }
}
