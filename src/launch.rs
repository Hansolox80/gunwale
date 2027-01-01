//! Command line and single instance: what a launch asks for, and handing it to
//! the copy of the browser that already uses the same profile.
//!
//! The first copy holds an exclusive lock on a file in the profile (the OS
//! releases it even after a crash) and listens on a private local channel
//! ([`platform::InstanceListener`]). Later copies send their request there and
//! exit, so two processes never write the same session and database.

use std::ffi::{OsStr, OsString};
use std::fs::{self, File, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::{branding, config, i18n, navigation, platform, profiles, webapps};

const LOCK_FILE: &str = "instance.lock";
/// How long a second copy waits for the first one, which may still be starting or closing.
const HANDOVER_TIMEOUT: Duration = Duration::from_secs(15);
const RETRY_EVERY: Duration = Duration::from_millis(100);
const MAX_REQUEST_BYTES: usize = 1024 * 1024;
/// How long a program that connected may take to say what it wants. A copy of ours says it at once.
const REQUEST_TIMEOUT: Duration = Duration::from_millis(750);
/// Programs answered at the same time.
const MAX_CONNECTIONS: usize = 8;
/// How long the other copy may take to read the answer before its connection closes.
const FAREWELL: Duration = Duration::from_secs(1);
/// Addresses that one request can open.
const MAX_ADDRESSES: usize = 100;
const ACK: &str = "ok";

/// What the command line says before a custom user-data directory.
pub const USER_DATA_DIR_ARGUMENT: &str = "--user-data-dir=";
const USER_DATA_DIR_FLAG: &str = "--user-data-dir";

/// What to show when the browser is opened.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchRequest {
    pub urls: Vec<String>,
    pub private: bool,
    /// A site that has a window of its own ([`crate::webapps`]).
    pub app: Option<String>,
    /// Which profile, by its id or its name ([`crate::profiles`]). It only counts where the program starts:
    /// a copy that runs already belongs to one.
    #[serde(skip)]
    pub profile: Option<String>,
    /// Custom root folder (`--user-data-dir`). Only counts at process start.
    #[serde(skip)]
    pub user_data_dir: Option<PathBuf>,
    /// Lets the desktop bring the window to the front (Linux launchers).
    pub activation: Option<String>,
}

impl LaunchRequest {
    /// The request with only addresses that the browser opens, written as it writes them. Our own pages
    /// are among them: a program of this person could start the browser with one just as well.
    pub fn checked(mut self) -> Self {
        let asked = self.urls.len();
        self.urls = self.urls.iter().filter_map(|url| navigation::normalize_url(url)).take(MAX_ADDRESSES).collect();
        if self.urls.len() < asked {
            tracing::warn!("{} of {asked} addresses were left out", asked - self.urls.len());
        }
        self
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Version,
    Open(LaunchRequest),
}

fn strip_os_prefix<'a>(arg: &'a OsStr, prefix: &str) -> Option<&'a OsStr> {
    let rest = arg.as_encoded_bytes().strip_prefix(prefix.as_bytes())?;
    // SAFETY: `prefix` is ASCII, so splitting after it preserves the UTF-8/WTF-8 encoding of `arg`.
    Some(unsafe { OsStr::from_encoded_bytes_unchecked(rest) })
}

fn resolve_symlink(path: &mut PathBuf, left: &mut usize) -> bool {
    loop {
        let Ok(meta) = fs::symlink_metadata(&*path) else { return true };
        if !meta.file_type().is_symlink() {
            return true;
        }
        let Some(next_left) = left.checked_sub(1) else { return false };
        *left = next_left;
        let Ok(target) = fs::read_link(&*path) else { return false };
        let next = if target.is_absolute() {
            target
        } else {
            path.parent().map_or_else(|| target.clone(), |p| p.join(&target))
        };
        let Some(norm) = normalize_path(&next, left) else { return false };
        *path = norm;
    }
}

fn normalize_path(path: &Path, left: &mut usize) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !resolve_symlink(&mut out, left) {
                    return None;
                }
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !out.has_root() {
                    out.push(comp);
                }
            }
            _ => out.push(comp),
        }
    }
    Some(if out.as_os_str().is_empty() { PathBuf::from(".") } else { out })
}

fn resolve_dir(raw: &OsStr, base: &Path) -> Option<PathBuf> {
    if raw.to_string_lossy().trim().is_empty() {
        return None;
    }
    let path = Path::new(raw);
    let mut left = 16;
    normalize_path(&if path.is_absolute() { path.to_path_buf() } else { base.join(path) }, &mut left)
}

/// The `--user-data-dir=<DIR>` argument for relaunches when a custom root was chosen.
pub fn user_data_dir_arg() -> Option<OsString> {
    let dir = config::Paths::user_data_dir()?;
    let mut arg = OsString::from(USER_DATA_DIR_ARGUMENT);
    arg.push(dir.as_os_str());
    Some(arg)
}

/// Reads the command line. The second value lists arguments that mean nothing to us.
pub fn parse_args(args: impl IntoIterator<Item = OsString>, dir: &Path) -> (Command, Vec<String>) {
    let mut request = LaunchRequest::default();
    let mut unknown = Vec::new();
    let mut only_addresses = false;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        if !only_addresses && text.starts_with('-') {
            match text.as_ref() {
                "--" => only_addresses = true,
                "-h" | "--help" => return (Command::Help, Vec::new()),
                "-V" | "--version" => return (Command::Version, Vec::new()),
                "--private" => request.private = true,
                "--autostart" => {}
                app if app.strip_prefix(webapps::ARGUMENT).is_some_and(webapps::is_id) => {
                    request.app = app.strip_prefix(webapps::ARGUMENT).map(Into::into);
                }
                named if named.strip_prefix(profiles::ARGUMENT).is_some_and(|name| !name.trim().is_empty()) => {
                    request.profile = named.strip_prefix(profiles::ARGUMENT).map(Into::into);
                }
                data if data == USER_DATA_DIR_FLAG || strip_os_prefix(&arg, USER_DATA_DIR_ARGUMENT).is_some() => {
                    let raw = strip_os_prefix(&arg, USER_DATA_DIR_ARGUMENT).map(OsStr::to_os_string).or_else(|| args.next());
                    match raw.as_deref().and_then(|s| resolve_dir(s, dir)) {
                        Some(path) => request.user_data_dir = Some(path),
                        None => unknown.push(text.into_owned()),
                    }
                }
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

/// The normal window that answers a launch. `windows`: the last one used first, and whether each is on
/// the virtual desktop that the person sees. Showing one of another desktop changes the desktop: only
/// links do that, because they belong to the browser that is open. `None`: a new window, here.
pub fn window_for<T: Copy>(windows: &[(T, bool)], with_links: bool) -> Option<T> {
    let here = windows.iter().find(|(_, here)| *here);
    here.or(windows.first().filter(|_| with_links)).map(|(window, _)| *window)
}

pub fn version_text() -> String {
    let build = branding::BUILD.map(|commit| format!(" ({commit})")).unwrap_or_default();
    format!("{} {}{build}", branding::APP_NAME, branding::APP_VERSION)
}

pub fn help_text(lang: &str) -> String {
    let t = |key: &str| i18n::t(lang, key);
    let profile = format!("--profile={}", t("cli.profileName"));
    let data = format!("{USER_DATA_DIR_ARGUMENT}{}", t("cli.userDataDirName"));
    let rows = [
        ("--private", t("cli.private")),
        (profile.as_str(), t("cli.profile")),
        (data.as_str(), t("cli.userDataDir")),
        ("-V, --version", t("cli.version")),
        ("-h, --help", t("cli.help")),
    ];
    let width = rows.iter().map(|(flag, _)| flag.chars().count()).max().unwrap_or(0) + 2;
    let options = rows.iter().map(|(flag, desc)| format!("  {flag:<width$}{desc}")).collect::<Vec<_>>().join("\n");
    format!(
        "{}\n\n{}\n\n{options}",
        version_text(),
        t("cli.usage").replace("{command}", env!("CARGO_PKG_NAME")).replace("{count}", &MAX_ADDRESSES.to_string()),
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
    /// Another process took the request. The file of that program, when it isn't the one of this one.
    HandedOver(Option<PathBuf>),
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
                    .inspect_err(|e| eprintln!("{}: other launches can't reach this one: {e}", branding::APP_NAME))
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
        if let Some(other) = hand_over(profile, request, left) {
            return Launch::HandedOver(other);
        }
        if left.is_zero() {
            return Launch::NotResponding;
        }
        // The first copy is starting (not listening yet) or closing (about to unlock).
        std::thread::sleep(RETRY_EVERY);
    }
}

/// Whether a copy of the browser has this profile now.
pub fn is_open(profile: &Path) -> bool {
    let file = File::options().write(true).open(profile.join(LOCK_FILE));
    file.is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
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

/// Something once the running copy confirms that it handled the request: its file, if it is another program.
fn hand_over(profile: &Path, request: &LaunchRequest, timeout: Duration) -> Option<Option<PathBuf>> {
    let mut stream = platform::connect_instance(profile).ok()?;
    let mut line = serde_json::to_string(request).ok()?;
    // Before it has the request: afterwards it may end.
    let other = stream.program().filter(|other| !is_this_program(&other.file)).map(|other| other.shown);
    line.push('\n');
    let (done, answer) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reply = String::new();
        let sent = stream.write_all(line.as_bytes());
        let _ = sent.and_then(|()| BufReader::new(stream).take(16).read_line(&mut reply));
        let _ = done.send(reply.trim() == ACK);
    });
    answer.recv_timeout(timeout).unwrap_or(false).then_some(other)
}

/// The program at the other end of a connection.
pub struct OtherProgram {
    /// Where its bytes can be read.
    pub file: PathBuf,
    /// What the person knows it by: the AppImage, and not the place where the system opened it.
    pub shown: PathBuf,
}

/// The same place, or a copy with the same bytes. Two builds can have the same version. What can't be
/// read counts as the same: nothing is said then.
fn is_this_program(other: &Path) -> bool {
    let Ok(own) = std::env::current_exe() else { return true };
    own == other || same_bytes(&own, other).unwrap_or(true)
}

fn same_bytes(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut left, mut right) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
    loop {
        let count = a.read(&mut left)?;
        if count == 0 {
            return Ok(true);
        }
        b.read_exact(&mut right[..count])?;
        if left[..count] != right[..count] {
            return Ok(false);
        }
    }
}

/// Another copy of the browser answered this start: which one, and how to get this one. Two copies in
/// use at the same time would write the same profile. Said only to a person who just opened the program:
/// a link or a site is where it belongs.
pub fn tell_of_other_copy(other: &Path) {
    let own = std::env::var_os("APPIMAGE").map(PathBuf::from).or_else(|| std::env::current_exe().ok()).unwrap_or_default();
    let text = i18n::t(&language(), "launch.otherCopy");
    platform::say(&text.replace("{other}", &other.display().to_string()).replace("{own}", &own.display().to_string()));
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
    let request: LaunchRequest = serde_json::from_slice(&line)?;
    let (handled, wait) = mpsc::channel();
    on_request(request.checked(), handled);
    if wait.recv().is_ok() {
        writeln!(stream, "{ACK}")?;
        stream.until_read(FAREWELL);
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
        Command::Open(LaunchRequest { urls: urls.iter().map(ToString::to_string).collect(), private, ..Default::default() })
    }

    #[test]
    fn a_launch_stays_on_the_virtual_desktop_of_the_person() {
        let (used, other) = (1, 2);
        assert_eq!(window_for(&[(used, true), (other, true)], false), Some(used));
        assert_eq!(window_for(&[(used, false), (other, true)], false), Some(other));
        assert_eq!(window_for(&[(used, false), (other, true)], true), Some(other));
        // None is here: a new one, but links go to the browser that is open.
        assert_eq!(window_for(&[(used, false), (other, false)], false), None);
        assert_eq!(window_for(&[(used, false), (other, false)], true), Some(used));
        assert_eq!(window_for::<i32>(&[], true), None);
    }

    #[test]
    fn a_shortcut_names_a_site_by_its_id() {
        let dir = Path::new("/");
        let asked = |arg: &str| match parse_args([OsString::from(arg)], dir) {
            (Command::Open(request), unknown) => (request.app, unknown.len()),
            other => panic!("{other:?}"),
        };
        assert_eq!(asked("--app=00000000000000ab"), (Some("00000000000000ab".into()), 0));
        for wrong in ["--app=", "--app", "--app=https://a.test/", "--app=../../x", "--app=00000000000000abc"] {
            assert_eq!(asked(wrong), (None, 1), "{wrong}");
        }
    }

    #[test]
    fn a_profile_is_named_and_never_sent_to_another_copy() {
        let dir = Path::new("/");
        let asked = |args: &[&str]| match parse(args, dir) {
            (Command::Open(request), unknown) => (request, unknown.len()),
            other => panic!("{other:?}"),
        };
        let (request, unknown) = asked(&["--profile=My work", "--private", "https://a.test/"]);
        assert_eq!((request.profile.as_deref(), request.private, request.urls.len(), unknown), (Some("My work"), true, 1, 0));
        let sent = serde_json::to_string(&request).unwrap();
        assert!(!sent.contains("My work"), "{sent}");
        for nothing in ["--profile=", "--profile", "--profile=  "] {
            assert_eq!(asked(&[nothing]), (LaunchRequest::default(), 1), "{nothing}");
        }
        // As a program of the system hands over a link: never a switch.
        assert_eq!(asked(&["--", "--profile=x"]), (LaunchRequest::default(), 1));
    }

    #[test]
    fn user_data_dir_is_parsed_and_not_forwarded() {
        let dir = tempfile::tempdir().unwrap();
        let abs = dir.path().join("custom");
        let abs_flag = format!("--user-data-dir={}", abs.display());
        let (Command::Open(req), unknown) = parse(&[&abs_flag, "https://a.test/"], dir.path()) else { panic!() };
        assert_eq!((req.user_data_dir.as_deref(), req.urls.len(), unknown.len()), (Some(abs.as_path()), 1, 0));
        let sent = serde_json::to_string(&req).unwrap();
        assert!(!sent.contains("custom"), "{sent}");

        let (Command::Open(rel), unknown) = parse(&["--user-data-dir", "portable"], dir.path()) else { panic!() };
        assert_eq!((rel.user_data_dir, unknown.len()), (Some(dir.path().join("portable")), 0));

        let nested = dir.path().join("sub");
        let (Command::Open(dotdot), unknown) = parse(&["--user-data-dir=../portable "], &nested) else { panic!() };
        assert_eq!((dotdot.user_data_dir, unknown.len()), (Some(dir.path().join("portable ")), 0));

        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            use std::os::unix::fs::symlink;
            let mut raw = OsString::from("--user-data-dir=");
            raw.push(OsStr::from_bytes(b"dir-\xff"));
            let (Command::Open(req), unknown) = parse_args([raw], dir.path()) else { panic!() };
            assert_eq!((req.user_data_dir, unknown.len()), (Some(dir.path().join(OsStr::from_bytes(b"dir-\xff"))), 0));

            let target = dir.path().join("elsewhere/deep");
            std::fs::create_dir_all(&target).unwrap();
            symlink(&target, dir.path().join("link")).unwrap();
            let (Command::Open(sym), unknown) = parse(&["--user-data-dir=link/../portable"], dir.path()) else {
                panic!()
            };
            assert_eq!((sym.user_data_dir, unknown.len()), (Some(dir.path().join("elsewhere/portable")), 0));

            symlink("loop/..", dir.path().join("loop")).unwrap();
            let (Command::Open(cyclic), unknown) = parse(&["--user-data-dir=loop/../portable"], dir.path()) else {
                panic!()
            };
            assert_eq!((cyclic.user_data_dir, unknown.len()), (None, 1));
        }

        for empty in ["--user-data-dir=", "--user-data-dir=  ", "--user-data-dir"] {
            let (Command::Open(req), unknown) = parse(&[empty], dir.path()) else { panic!() };
            assert_eq!((req.user_data_dir, unknown.len()), (None, 1), "{empty}");
        }
        let (Command::Open(after_sep), unknown) = parse(&["--", "--user-data-dir=x"], dir.path()) else { panic!() };
        assert_eq!((after_sep.user_data_dir, unknown.len()), (None, 1));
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
        assert_eq!(parse(&["file:///tmp/a.html"], dir), (open(&["file:///tmp/a.html"], false), vec![]));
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
        let request = LaunchRequest { urls: vec!["https://a.test/".into()], private: true, activation: Some("t".into()), ..Default::default() };
        assert!(matches!(start(dir.path(), &request), Launch::HandedOver(None)));
        assert_eq!(requests.recv().unwrap(), request);
        assert!(matches!(start(dir.path(), &request), Launch::HandedOver(None)), "keeps listening");
    }

    #[test]
    fn a_start_knows_which_program_answered() {
        let dir = tempfile::tempdir().unwrap();
        let Launch::First(mut first) = start(dir.path(), &LaunchRequest::default()) else { panic!() };
        first.listen(|_, handled| handled.send(()).unwrap());
        let other = platform::connect_instance(dir.path()).unwrap().program().expect("the system says who listens");
        assert!(is_this_program(&other.file), "{}", other.file.display());
        assert_eq!(other.shown.canonicalize().unwrap(), std::env::current_exe().unwrap().canonicalize().unwrap());

        // The same bytes in another place are the same program, another build isn't, whatever its version.
        let at = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let long = vec![7u8; 100_000];
        let mut changed = long.clone();
        changed[99_999] = 8;
        let (a, b, c, d) = (at("a", &long), at("b", &long), at("c", &changed), at("d", b"short"));
        assert!(same_bytes(&a, &b).unwrap());
        assert!(!same_bytes(&a, &c).unwrap() && !same_bytes(&a, &d).unwrap());
        assert!(!is_this_program(&a));
        assert!(is_this_program(&dir.path().join("nothing")), "nothing is said about what can't be read");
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
        assert!(matches!(start(dir.path(), &LaunchRequest::default()), Launch::HandedOver(None)));
        assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());

        // With all places taken it still gets through, once those run out of time.
        let _more: Vec<_> = (0..MAX_CONNECTIONS).filter_map(|_| platform::connect_instance(dir.path()).ok()).collect();
        assert!(matches!(start(dir.path(), &LaunchRequest::default()), Launch::HandedOver(None)));
        assert!(asked.elapsed() < 4 * REQUEST_TIMEOUT, "{:?}", asked.elapsed());
    }

    #[test]
    fn programs_that_never_read_the_answer_do_not_end_the_listening() {
        let dir = tempfile::tempdir().unwrap();
        let Launch::First(mut first) = start(dir.path(), &LaunchRequest::default()) else { panic!() };
        first.listen(|_, handled| handled.send(()).unwrap());
        let _rude: Vec<_> = (0..MAX_CONNECTIONS)
            .filter_map(|_| {
                let mut stream = platform::connect_instance(dir.path()).ok()?;
                stream.write_all(b"{\"urls\":[]}\n").ok()?;
                Some(stream)
            })
            .collect();
        assert!(hand_over_soon(dir.path()));
    }

    #[test]
    fn a_request_has_only_addresses_that_open_and_not_too_many() {
        let checked = |urls: &[&str]| {
            let urls = urls.iter().map(ToString::to_string).collect();
            LaunchRequest { urls, ..Default::default() }.checked().urls
        };
        assert_eq!(checked(&["example.com", "javascript:alert(1)", "HTTPS://A.test"]), [
            "https://example.com/",
            "https://a.test/"
        ]);
        assert_eq!(checked(&["https://a.test/"; 5000]).len(), MAX_ADDRESSES);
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
            if hand_over(profile, &LaunchRequest::default(), REQUEST_TIMEOUT).is_some() {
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
