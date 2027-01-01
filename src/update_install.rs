//! One-click updates: download the right file of a release, check it, and put it in place.
//!
//! 1. [`prepare`] runs on its own thread while the browser is still in use. It reads the release's
//!    `SHA256SUMS.txt`, picks the file that matches how this copy was installed, downloads it and
//!    compares its checksum. A wrong file is deleted and nothing else happens.
//! 2. [`Prepared::start_helper`] starts this program again ([`APPLY_ARG`]) **before** the browser
//!    closes, so a failure here leaves the browser open. On Windows it is the installed program
//!    itself: a copy of it in the profile looked like malware to Windows Defender, which removed it
//!    and stopped every update from 1.0-b4. Windows lets a running program be renamed.
//! 3. The browser saves everything, tells the helper to go on ([`Helper::go`]) and ends. The helper
//!    waits for that end, checks the file again, replaces the program, and opens it. If the new
//!    version does not start, the old one comes back.
//!
//! An automatic update takes the same steps. It stops after the first one when the system would ask
//! for a password, and [`stage`] leaves it for the next start, which [`take_staged`] picks up before
//! there is a window.
//!
//! The person's data is never part of this: the only folder used is `update` ([`folder`]). Every
//! step is written to `update.log` next to it, with the error of the system when one fails.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::branding;
use crate::platform::update as system;
use crate::updater::{self, UpdateInfo};
use crate::uninstaller;

/// `<program> --apply-update <plan> <program to replace>`: what the helper is started with.
pub const APPLY_ARG: &str = "--apply-update";

const SUMS_FILE: &str = "SHA256SUMS.txt";
const PLAN_FILE: &str = "plan.json";
const FAILURE_FILE: &str = "failure.json";
/// Present when the next start has to install what is in the folder.
const STAGED_FILE: &str = "next-start";
const LOG_FILE: &str = "update.log";
/// The log starts again above this size, keeping the end.
const LOG_LIMIT: u64 = 64 * 1024;
/// Far above any release so far (about 20 MB) and low enough to protect the disk.
const MAX_FILE_BYTES: u64 = 400 * 1024 * 1024;
const MAX_SUMS_BYTES: u64 = 64 * 1024;
const GO: &str = "go";
/// How long the program may stay locked after the browser ended (Windows, antivirus).
const REPLACE_TIMEOUT: Duration = Duration::from_secs(20);
/// A version that ends with an error this soon after opening is broken.
const TRIAL: Duration = Duration::from_secs(8);
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);

/// How this copy of the browser was installed, which decides the file it needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Install {
    WindowsSetup { all_users: bool },
    /// The loose program: Windows portable, or a Linux binary anywhere the person can write.
    Program,
    AppImage,
    Deb,
    MacApp,
    /// A Mac application in a place this user cannot change.
    MacDisk,
    /// Installed by something we do not know: the person has to do it.
    Unknown,
}

impl Install {
    /// Installing shows a question of the system, or needs the person's hands.
    fn asks_the_person(self) -> bool {
        matches!(self, Self::Deb | Self::MacDisk | Self::WindowsSetup { all_users: true })
    }
}

/// Why an update stopped. Every case leaves the current version working.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InstallError {
    Offline,
    Timeout,
    Server,
    /// The connection ended in the middle of a file.
    Interrupted,
    /// The release has no file for this system (or is still being published).
    NoFile,
    /// The downloaded file is not the published one.
    Mismatch,
    Disk,
    /// The person did not give administrator rights.
    Denied,
    /// The system does not let this program change the files, for a reason it does not tell.
    NoAccess,
    /// The antivirus blocked or removed a file of the update.
    Antivirus,
    /// Something still has the program open, so it cannot be replaced.
    InUse,
    /// The new version does not run here.
    Broken,
    Failed,
}

/// An update that stopped: why, in which step, and what the system said.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    pub error: InstallError,
    pub step: String,
    /// Number of the system's error, or the exit code of the installer.
    #[serde(default)]
    pub code: Option<i64>,
    #[serde(default)]
    pub detail: String,
    /// The version that was being installed.
    #[serde(default)]
    pub version: String,
}

impl Failure {
    fn new(error: InstallError, step: &str, detail: impl std::fmt::Display) -> Self {
        Self { error, step: step.into(), code: None, detail: detail.to_string(), version: String::new() }
    }

    fn io(step: &str, e: &io::Error) -> Self {
        let code = e.raw_os_error().map(i64::from);
        Self { code, ..Self::new(InstallError::of(e, cfg!(windows)), step, e) }
    }

    /// Short enough to read aloud: `helper-225`.
    pub fn short_code(&self) -> String {
        match self.code {
            Some(code) => format!("{}-{code}", self.step),
            None => self.step.clone(),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?} [{}] {}", self.error, self.short_code(), self.detail)
    }
}

impl InstallError {
    /// What an error of the system means in an update.
    fn of(e: &io::Error, windows: bool) -> Self {
        // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION, ERROR_VIRUS_INFECTED,
        // ERROR_VIRUS_DELETED and ERROR_CANCELLED (the question of the User Account Control).
        match e.raw_os_error() {
            Some(32 | 33) if windows => return Self::InUse,
            Some(225 | 226) if windows => return Self::Antivirus,
            Some(1223) if windows => return Self::Denied,
            _ => {}
        }
        match e.kind() {
            // The update wrote each of these files a moment ago.
            io::ErrorKind::NotFound if windows => Self::Antivirus,
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => Self::NoAccess,
            io::ErrorKind::ExecutableFileBusy => Self::InUse,
            _ => Self::Disk,
        }
    }

    /// The connection or the server failed: the same update can work in an hour.
    pub fn is_passing(self) -> bool {
        matches!(self, Self::Offline | Self::Timeout | Self::Server | Self::Interrupted | Self::NoFile)
    }

    pub fn i18n_key(self) -> &'static str {
        match self {
            Self::Offline => "settings.about.updateErrOffline",
            Self::Timeout => "settings.about.updateErrTimeout",
            Self::Server => "settings.about.updateErrServer",
            Self::Interrupted => "settings.about.installErrInterrupted",
            Self::NoFile => "settings.about.installErrNoFile",
            Self::Mismatch => "settings.about.installErrMismatch",
            Self::Disk => "settings.about.installErrDisk",
            Self::Denied => "settings.about.installErrDenied",
            Self::NoAccess => "settings.about.installErrNoAccess",
            Self::Antivirus => "settings.about.installErrAntivirus",
            Self::InUse => "settings.about.installErrInUse",
            Self::Broken => "settings.about.installErrBroken",
            Self::Failed => "settings.about.installErrFailed",
        }
    }
}

/// What the thread that prepares an update reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Downloading { percent: u8 },
    Verifying,
    Installing,
    Ready(Prepared),
    /// Downloaded and checked, but the system will ask for a password to install it.
    NeedsPermission(Prepared),
    /// The disk image is open: the person drags the application over the old one.
    OpenedDisk,
    Failed { failure: Failure, command: Option<String> },
}

/// Everything is downloaded and checked. Only the restart is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    dir: PathBuf,
}

/// What the helper has to do, written down so that it needs nothing from the browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Plan {
    install: Install,
    version: String,
    /// The program (or Mac application) to replace and open.
    target: PathBuf,
    /// The checked download. `None` when the system already installed it.
    payload: Option<PathBuf>,
    sha256: String,
    /// Addresses to open with the new version.
    #[serde(default)]
    urls: Vec<String>,
}

/// Folder of a running update, inside the browser's own data. Emptied before and after each use.
pub fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("update")
}

/// Write a line about an update to `update.log`, next to the folder `dir`. Both programs of an
/// update do, so nothing is lost when one of them is stopped.
fn log(dir: &Path, text: impl std::fmt::Display) {
    tracing::info!("update: {text}");
    let Some(path) = dir.parent().map(|data| data.join(LOG_FILE)) else { return };
    if path.metadata().is_ok_and(|meta| meta.len() > LOG_LIMIT)
        && let Ok(old) = fs::read_to_string(&path)
    {
        let mut from = old.len() / 2;
        while !old.is_char_boundary(from) {
            from += 1;
        }
        let rest = old[from..].split_once('\n').map_or("", |(_, rest)| rest);
        let _ = fs::write(&path, rest);
    }
    let _ = crate::owner_only::prepare_file(&path);
    let line = format!("{} {} ({}) {text}\n", crate::stats::utc_stamp(), env!("CARGO_PKG_VERSION"), std::process::id());
    // One write, so lines of two programs never mix.
    let _ = File::options().append(true).open(path).and_then(|mut file| file.write_all(line.as_bytes()));
}

/// Keeps the `?` of a step short: `.map_err(at("swap"))`.
fn at(step: &'static str) -> impl Fn(io::Error) -> Failure {
    move |e| Failure::io(step, &e)
}

// ----------------------------------------------------------------------
// Which file
// ----------------------------------------------------------------------

/// End of the name of the published file for this kind of installation.
fn file_ending(install: Install, os: &str, arch: &str) -> Option<&'static str> {
    Some(match (install, os, arch) {
        (Install::WindowsSetup { .. }, "windows", "x86_64") => "-windows-x64-setup.exe",
        (Install::Program, "windows", "x86_64") => "-windows-x64.exe",
        (Install::Program, "linux", "x86_64") => "-linux-x86_64",
        (Install::AppImage, "linux", "x86_64") => "-linux-x86_64.appimage",
        (Install::Deb, "linux", "x86_64") => "_amd64.deb",
        (Install::MacApp, "macos", "aarch64") => "-macos-arm64.zip",
        (Install::MacApp, "macos", "x86_64") => "-macos-x86_64.zip",
        (Install::MacDisk, "macos", "aarch64") => "-macos-arm64.dmg",
        (Install::MacDisk, "macos", "x86_64") => "-macos-x86_64.dmg",
        _ => return None,
    })
}

/// Name and SHA-256 of the file to download, from the text of `SHA256SUMS.txt`.
///
/// The version must be part of the name, so checksums of another release never match.
fn choose_file(sums: &str, version: &str, ending: &str) -> Option<(String, String)> {
    let version = version.to_ascii_lowercase();
    let mut found = sums.lines().filter_map(|line| {
        let (hash, name) = line.trim().split_once(char::is_whitespace)?;
        let name = name.trim_start().trim_start_matches('*');
        let lower = name.to_ascii_lowercase();
        let before = lower.strip_suffix(ending)?.strip_suffix(&version)?;
        let hash = hash.to_ascii_lowercase();
        (hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
            && !before.ends_with(|c: char| c.is_ascii_digit() || c == '.')
            && is_plain_name(name))
        .then(|| (name.to_string(), hash))
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// Safe as a file name and inside an address.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['.', '-'])
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
}

/// The AppImage that `exe` runs from. A program that another AppImage started inherits the variables of
/// that one, so `exe` has to be in the folder that they name.
#[cfg(target_os = "linux")]
pub fn own_appimage(exe: &Path) -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    appimage_of(exe, &var("APPDIR")?, var("APPIMAGE")?)
}

#[cfg(target_os = "linux")]
fn appimage_of(exe: &Path, folder: &Path, image: PathBuf) -> Option<PathBuf> {
    let inside = fs::canonicalize(folder).is_ok_and(|folder| folder.parent().is_some() && exe.starts_with(folder));
    (inside && image.is_file()).then_some(image)
}

/// The program (or Mac application) that an update of this copy replaces: the second part of [`detect`].
fn this_program() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    #[cfg(target_os = "linux")]
    {
        if let Some(image) = own_appimage(&exe) {
            return Ok(image);
        }
        // The package manager has replaced it by now.
        if let Some(path) = exe.to_str().and_then(|path| path.strip_suffix(" (deleted)")) {
            return Ok(path.into());
        }
    }
    Ok(uninstaller::macos_app_bundle_root(&exe).filter(|_| cfg!(target_os = "macos")).unwrap_or(exe))
}

/// How this copy was installed, and the program (or Mac application) to replace.
pub fn detect() -> io::Result<(Install, PathBuf)> {
    let exe = std::env::current_exe()?;
    #[cfg(target_os = "linux")]
    if let Some(image) = own_appimage(&exe) {
        let install = if replaceable(&image) { Install::AppImage } else { Install::Unknown };
        return Ok((install, image));
    }
    if cfg!(target_os = "macos") {
        let Some(bundle) = uninstaller::macos_app_bundle_root(&exe) else { return Ok((Install::Unknown, exe)) };
        // An application that was not moved out of Downloads runs from a random read-only place.
        let install = if replaceable(&bundle) { Install::MacApp } else { Install::MacDisk };
        return Ok((install, bundle));
    }
    if cfg!(target_os = "windows") && exe.with_file_name("uninstall.exe").is_file() {
        let listed = exe.parent().and_then(uninstaller::installed_for_everyone);
        let all_users = listed == Some(true) || !replaceable(&exe);
        return Ok((Install::WindowsSetup { all_users }, exe));
    }
    if cfg!(target_os = "linux") && exe.starts_with("/usr") && owned_by_dpkg(&exe) {
        return Ok((Install::Deb, exe));
    }
    Ok((if replaceable(&exe) { Install::Program } else { Install::Unknown }, exe))
}

/// The old program can be renamed and a new one written next to it.
fn replaceable(target: &Path) -> bool {
    let Some(dir) = target.parent() else { return false };
    let probe = dir.join(format!(".{}-update-{}", env!("CARGO_PKG_NAME"), std::process::id()));
    let ok = File::create_new(&probe).is_ok();
    let _ = fs::remove_file(probe);
    ok
}

fn owned_by_dpkg(exe: &Path) -> bool {
    let owner = Command::new("/usr/bin/dpkg-query").arg("-S").arg(exe).stdin(Stdio::null()).output();
    let ours = concat!(env!("CARGO_PKG_NAME"), ":");
    owner.is_ok_and(|out| out.status.success() && out.stdout.starts_with(ours.as_bytes()))
}

// ----------------------------------------------------------------------
// Download and check (while the browser is open)
// ----------------------------------------------------------------------

/// Whether this copy can update itself. When not, the page offers the release page instead. The helper
/// reads only the profile that the system names ([`crate::config::Paths::of_the_updater`]).
pub fn supported() -> bool {
    let known_profile = crate::config::Paths::resolve().is_some_and(|paths| {
        crate::config::Paths::of_the_updater().is_some_and(|own| own.data_dir == paths.data_dir)
    });
    known_profile && detect().is_ok_and(|(install, _)| {
        file_ending(install, std::env::consts::OS, std::env::consts::ARCH).is_some()
    })
}

/// Download, check and prepare `info` on a thread of its own. The last report is `Ready`,
/// `OpenedDisk` or `Failed`. `quiet` means that nobody asked: when the system would want a
/// password, the last report is `NeedsPermission` and [`spawn_rest`] does what is left.
///
/// Setting `stop` calls it off: the download ends with the next piece that arrives, and there is no
/// last report.
pub fn spawn(info: UpdateInfo, data_dir: &Path, quiet: bool, stop: Arc<AtomicBool>, report: impl Fn(Step) + Send + 'static) {
    let version = info.version.clone();
    run(version, folder(data_dir), stop, report, move |dir, stop, report| prepare(&info, dir, quiet, stop, report));
}

/// The rest of an update that waited for the person.
pub fn spawn_rest(prepared: &Prepared, report: impl Fn(Step) + Send + 'static) {
    let version = read_plan(&prepared.dir).map(|plan| plan.version).unwrap_or_default();
    run(version, prepared.dir.clone(), Arc::default(), report, |dir, _, report| {
        let plan = read_plan(dir).map_err(at("plan"))?;
        let payload = plan.payload.as_ref().ok_or_else(|| Failure::new(InstallError::Failed, "plan", "no file"))?;
        report(Step::Verifying);
        verify(payload, &plan.sha256)?;
        finish_preparing(plan, dir, report)
    });
}

fn run<R: Fn(Step) + Send + 'static>(
    version: String,
    dir: PathBuf,
    stop: Arc<AtomicBool>,
    report: R,
    work: impl FnOnce(&Path, &AtomicBool, &R) -> Result<Step, Failure> + Send + 'static,
) {
    let spawned = std::thread::Builder::new().name("update".into()).spawn(move || {
        let result = work(&dir, &stop, &report);
        if stop.load(Ordering::SeqCst) {
            // What is on the disk goes with the leftovers of a later start: the next download may
            // already be using this folder.
            log(&dir, "called off: automatic updates were turned off");
            return;
        }
        let step = result.unwrap_or_else(|failure| {
            let failure = Failure { version, ..failure };
            log(&dir, format_args!("{} not installed: {failure}", failure.version));
            let mut command = None;
            if failure.error == InstallError::Denied {
                // The file is checked: it stays so the command can install it.
                command = read_plan(&dir).ok().and_then(|p| p.payload).map(|p| install_command(&p));
            } else {
                let _ = fs::remove_dir_all(&dir);
            }
            Step::Failed { failure, command }
        });
        report(step);
    });
    if let Err(e) = spawned {
        tracing::warn!("could not start the update: {e}");
    }
}

fn prepare(
    info: &UpdateInfo,
    dir: &Path,
    quiet: bool,
    stop: &AtomicBool,
    report: &impl Fn(Step),
) -> Result<Step, Failure> {
    report(Step::Downloading { percent: 0 });
    let (install, target) = detect().map_err(at("detect"))?;
    let no_file = || Failure::new(InstallError::NoFile, "choose", format_args!("no file for {install:?}"));
    let ending = file_ending(install, std::env::consts::OS, std::env::consts::ARCH).ok_or_else(no_file)?;
    let base = updater::download_base(&info.tag).ok_or_else(no_file)?;
    log(dir, format_args!("getting {} for {install:?}, automatic: {quiet}", info.version));
    let payload = fetch(&base, &info.version, ending, dir, stop, report)?;
    log(dir, format_args!("downloaded and checked, SHA-256 {}", payload.sha256));

    let plan = Plan {
        install,
        version: info.version.clone(),
        target,
        sha256: payload.sha256,
        payload: Some(payload.path),
        urls: Vec::new(),
    };
    if quiet && plan.install.asks_the_person() {
        write_json(&dir.join(PLAN_FILE), &plan)?;
        return Ok(Step::NeedsPermission(Prepared { dir: dir.to_path_buf() }));
    }
    finish_preparing(plan, dir, report)
}

struct Payload {
    path: PathBuf,
    sha256: String,
}

/// The file with `ending`, downloaded into an empty `dir` and equal to its published checksum.
fn fetch(
    base: &str,
    version: &str,
    ending: &str,
    dir: &Path,
    stop: &AtomicBool,
    report: &impl Fn(Step),
) -> Result<Payload, Failure> {
    called_off(stop)?;
    let agent = updater::download_agent();
    let sums = open(&agent, &format!("{base}/{SUMS_FILE}"))?
        .into_body()
        .into_with_config()
        .limit(MAX_SUMS_BYTES)
        .read_to_string()
        .map_err(|e| net("sums", e))?;
    let (name, sha256) = choose_file(&sums, version, ending)
        .ok_or_else(|| Failure::new(InstallError::NoFile, "choose", format_args!("no {ending} in {SUMS_FILE}")))?;

    let path = dir.join(&name);
    // The update of an earlier start, still waiting for the person.
    if sha256_of(&path).is_ok_and(|found| found == sha256) {
        return Ok(Payload { path, sha256 });
    }
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(Failure::io("folder", &e)),
        _ => {}
    }
    crate::owner_only::create_dir(dir).map_err(at("folder"))?;
    called_off(stop)?;
    download(&agent, &format!("{base}/{name}"), &path, stop, report)?;

    report(Step::Verifying);
    verify(&path, &sha256)?;
    Ok(Payload { path, sha256 })
}

/// Fails once the download was called off, so that nothing more is asked for.
fn called_off(stop: &AtomicBool) -> Result<(), Failure> {
    if stop.load(Ordering::SeqCst) {
        return Err(Failure::new(InstallError::Interrupted, "download", "called off"));
    }
    Ok(())
}

fn open(agent: &ureq::Agent, url: &str) -> Result<ureq::http::Response<ureq::Body>, Failure> {
    let response = agent.get(url).call().map_err(|e| net("connect", e))?;
    let error = match response.status().as_u16() {
        200 => return Ok(response),
        404 => InstallError::NoFile,
        _ => InstallError::Server,
    };
    let status = response.status().as_u16();
    Err(Failure { code: Some(status.into()), ..Failure::new(error, "http", format_args!("the server answered {status}")) })
}

fn download(
    agent: &ureq::Agent,
    url: &str,
    path: &Path,
    stop: &AtomicBool,
    report: &impl Fn(Step),
) -> Result<(), Failure> {
    let response = open(agent, url)?;
    let total = response.body().content_length().unwrap_or(0);
    if total > MAX_FILE_BYTES {
        return Err(Failure::new(InstallError::Server, "download", format_args!("{total} bytes are too many")));
    }
    let mut body = response.into_body().into_with_config().limit(MAX_FILE_BYTES).reader();
    let mut file = File::create_new(path).map_err(at("download"))?;
    let mut buffer = vec![0; 64 * 1024];
    let (mut received, mut shown) = (0u64, 0);
    loop {
        called_off(stop)?;
        let n = match body.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // The server answered, so the internet is there: say what happened instead of "offline".
            Err(e) => {
                let failure = net("download", ureq::Error::from(e));
                let error = if failure.error == InstallError::Timeout { failure.error } else { InstallError::Interrupted };
                return Err(Failure { error, ..failure });
            }
        };
        file.write_all(&buffer[..n]).map_err(at("download"))?;
        received += n as u64;
        let percent = (received * 100).checked_div(total).unwrap_or(0).min(100) as u8;
        if percent != shown {
            shown = percent;
            report(Step::Downloading { percent });
        }
    }
    file.sync_all().map_err(at("download"))
}

fn sha256_of(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match file.read(&mut buffer)? {
            0 => break,
            n => hasher.update(&buffer[..n]),
        }
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Deletes the file and fails unless it is exactly the published one.
fn verify(path: &Path, expected: &str) -> Result<(), Failure> {
    let found = sha256_of(path).map_err(at("verify"))?;
    if found == expected {
        return Ok(());
    }
    let _ = fs::remove_file(path);
    Err(Failure::new(InstallError::Mismatch, "verify", format_args!("SHA-256 is {found} instead of {expected}")))
}

/// Like [`verify`], and on Windows nobody can change the file while the answer is kept: it may run as
/// administrator then, and again to put the old version back.
fn hold(path: &Path, expected: &str) -> Result<File, Failure> {
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        const FILE_SHARE_READ: u32 = 1;
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, FILE_SHARE_READ);
    }
    let held = options.open(path).map_err(at("verify"))?;
    match verify(path, expected) {
        Ok(()) => Ok(held),
        Err(e) => {
            // Now it can be removed on Windows too.
            drop(held);
            if e.error == InstallError::Mismatch {
                let _ = fs::remove_file(path);
            }
            Err(e)
        }
    }
}

/// Everything that can be done, or can fail, before the browser has to close.
fn finish_preparing(mut plan: Plan, dir: &Path, report: &impl Fn(Step)) -> Result<Step, Failure> {
    let payload = plan.payload.clone().ok_or_else(|| Failure::new(InstallError::Failed, "plan", "no file"))?;
    if cfg!(unix) {
        // First of all: a package manager replaces the program this copy is made from.
        let helper = helper_path(dir).map_err(at("helper"))?;
        std::env::current_exe().and_then(|exe| fs::copy(exe, &helper)).map_err(at("helper"))?;
        system::make_executable(&helper).map_err(at("helper"))?;
    }

    match plan.install {
        Install::Program | Install::AppImage => {
            system::make_executable(&payload).map_err(at("prepare"))?;
            probe(&payload, &plan.version)?;
        }
        Install::Deb => {
            write_json(&dir.join(PLAN_FILE), &plan)?;
            report(Step::Installing);
            install_deb(&payload)?;
            plan.payload = None;
        }
        Install::MacApp => {
            let bundle = unpack_app(&payload, &dir.join("app"))?;
            probe(&bundle.join("Contents/MacOS").join(env!("CARGO_PKG_NAME")), &plan.version)?;
        }
        Install::MacDisk => {
            return match Command::new("/usr/bin/open").arg(&payload).status() {
                Ok(status) if status.success() => Ok(Step::OpenedDisk),
                Ok(status) => Err(Failure::new(InstallError::Failed, "disk-image", status)),
                Err(e) => Err(Failure::io("disk-image", &e)),
            };
        }
        Install::WindowsSetup { .. } => {}
        Install::Unknown => return Err(Failure::new(InstallError::NoFile, "choose", "unknown installation")),
    }
    write_json(&dir.join(PLAN_FILE), &plan)?;
    Ok(Step::Ready(Prepared { dir: dir.to_path_buf() }))
}

/// The program that finishes the update: this one on Windows, see the top of the file.
fn helper_path(dir: &Path) -> io::Result<PathBuf> {
    if cfg!(windows) { std::env::current_exe() } else { Ok(dir.join(concat!(env!("CARGO_PKG_NAME"), "-updater"))) }
}

/// The new version runs here (right processor, no missing libraries) and is the one we asked for.
fn probe(program: &Path, version: &str) -> Result<(), Failure> {
    let mut command = Command::new(program);
    command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = system::quiet(system::as_launched(&mut command)).spawn().map_err(does_not_start("probe"))?;
    let deadline = Instant::now() + PROBE_TIMEOUT;
    let ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
        }
    };
    let mut text = String::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_string(&mut text);
    }
    let says_version = text.split_whitespace().any(|word| word == version);
    if ok && says_version {
        return Ok(());
    }
    Err(Failure::new(InstallError::Broken, "probe", format_args!("answered {text:?} instead of {version}")))
}

/// The new version could not be opened. Unless the system names another reason, it does not fit
/// this computer.
fn does_not_start(step: &'static str) -> impl Fn(io::Error) -> Failure {
    move |e| {
        let failure = Failure::io(step, &e);
        let known = matches!(failure.error, InstallError::Antivirus | InstallError::InUse);
        Failure { error: if known { failure.error } else { InstallError::Broken }, ..failure }
    }
}

/// What the person can type in a terminal.
fn install_command(package: &Path) -> String {
    format!("sudo apt install '{}'", package.display().to_string().replace('\'', r"'\''"))
}

fn install_deb(package: &Path) -> Result<(), Failure> {
    let status = Command::new("/usr/bin/pkexec")
        // Unlike `dpkg -i`, this also brings what the new version may need, and waits its turn.
        .args(["apt-get", "install", "-y", "-o", "DPkg::Lock::Timeout=60"])
        .arg(package)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| Failure { error: InstallError::Denied, ..Failure::io("package", &e) })?;
    if status.success() {
        return Ok(());
    }
    // Refused, no way to ask, or another package manager is busy: the command works later.
    let code = status.code().map(i64::from);
    Err(Failure { code, ..Failure::new(InstallError::Denied, "package", format_args!("not installed: {status}")) })
}

fn unpack_app(archive: &Path, into: &Path) -> Result<PathBuf, Failure> {
    fs::create_dir_all(into).map_err(at("unpack"))?;
    let ok = Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(archive).arg(into).status().is_ok_and(|s| s.success());
    if !ok {
        return Err(Failure::new(InstallError::Disk, "unpack", "ditto failed"));
    }
    unpacked_app(into).ok_or_else(|| Failure::new(InstallError::Broken, "unpack", "no application inside"))
}

fn unpacked_app(dir: &Path) -> Option<PathBuf> {
    let is_app = |entry: &fs::DirEntry| {
        entry.path().extension().is_some_and(|e| e == "app") && entry.file_type().is_ok_and(|kind| kind.is_dir())
    };
    fs::read_dir(dir).ok()?.flatten().find(is_app).map(|entry| entry.path())
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), Failure> {
    crate::config::save_json(path, value).map_err(at("plan"))
}

fn read_plan(dir: &Path) -> io::Result<Plan> {
    serde_json::from_slice(&fs::read(dir.join(PLAN_FILE))?).map_err(io::Error::other)
}

fn net(step: &str, e: ureq::Error) -> Failure {
    let text = updater::format_transport_error(e);
    let error = match updater::classify_error(&text) {
        updater::UpdateErrorKind::Offline => InstallError::Offline,
        updater::UpdateErrorKind::Timeout => InstallError::Timeout,
        _ => InstallError::Server,
    };
    Failure::new(error, step, text)
}

// ----------------------------------------------------------------------
// Restart
// ----------------------------------------------------------------------

impl Prepared {
    /// Start the program that finishes the job. It does nothing until [`Helper::go`].
    pub fn start_helper(&self) -> Result<Helper, Failure> {
        let started = self.spawn_helper();
        match &started {
            Ok(Helper::Update(child)) => log(&self.dir, format_args!("the updater waits, process {}", child.id())),
            Ok(Helper::Again) => {}
            Err(failure) => log(&self.dir, format_args!("the updater did not start: {failure}")),
        }
        started
    }

    fn spawn_helper(&self) -> Result<Helper, Failure> {
        let plan = read_plan(&self.dir).map_err(at("plan"))?;
        let program = this_program().map_err(at("helper"))?;
        let helper = helper_path(&self.dir).map_err(at("helper"))?;
        check_plan(&plan, &self.dir, &program, installed_as(&program, &helper))?;
        // Until the new version runs, a helper that is stopped halfway counts as a failure.
        let stopped = Failure { version: plan.version, ..Failure::new(InstallError::Failed, "stopped", "the updater did not finish") };
        write_json(&self.dir.join(FAILURE_FILE), &stopped)?;
        let _ = fs::remove_file(self.dir.join(STAGED_FILE));

        let mut command = Command::new(helper);
        command
            .arg(APPLY_ARG)
            .arg(self.dir.join(PLAN_FILE))
            .arg(program)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(dir) = self.dir.parent() {
            command.current_dir(dir);
        }
        system::detach(system::as_launched(&mut command)).spawn().map(Helper::Update).map_err(|e| {
            let failure = Failure { version: stopped.version, ..Failure::io("helper", &e) };
            // Whoever asked may not have a window yet to tell it.
            let _ = write_json(&self.dir.join(FAILURE_FILE), &failure);
            failure
        })
    }

    /// Install at the next start instead of now.
    pub fn stage(&self) {
        log(&self.dir, "waits for the next start");
        if let Err(e) = crate::owner_only::create_file(&self.dir.join(STAGED_FILE)) {
            tracing::warn!("the update can't wait for the next start: {e}");
        }
    }

    /// Not at the next start after all.
    pub fn unstage(&self) {
        let _ = fs::remove_file(self.dir.join(STAGED_FILE));
    }
}

/// The update that an earlier start left ready, for the start of the program: nothing is open yet,
/// so it can go in at once. `urls` open with the new version. Only once: whatever happens, the
/// start after this one is a normal one.
pub fn take_staged(data_dir: &Path, prefs: &updater::UpdatePrefs, urls: &[String]) -> Option<Prepared> {
    let dir = folder(data_dir);
    fs::remove_file(dir.join(STAGED_FILE)).ok()?;
    let mut plan = read_plan(&dir).ok()?;
    // An update that asks the system for a password is never left for the next start.
    let by_itself = updater::may_install_itself(prefs, env!("CARGO_PKG_VERSION"), &plan.version);
    if !by_itself || plan.install.asks_the_person() {
        return None;
    }
    plan.urls = urls.to_vec();
    write_json(&dir.join(PLAN_FILE), &plan).ok()?;
    Some(Prepared { dir })
}

/// What opens the browser again.
#[derive(Debug)]
pub enum Helper {
    /// It waits. Dropping it without [`Helper::go`] calls the update off.
    Update(Child),
    /// The same version again: nobody has to wait.
    Again,
}

impl Helper {
    /// Everything is saved: the helper replaces the program as soon as this process ends.
    pub fn go(self) {
        let Self::Update(mut child) = self else {
            // The new copy waits for the profile until this process has ended.
            let program = std::env::current_exe();
            if let Err(e) = program.and_then(|program| {
                system::detach(
                    Command::new(program).args(crate::launch::user_data_dir_arg()).args(crate::profiles::argument()),
                )
                .spawn()
            }) {
                tracing::error!("the browser did not open again: {e}");
            }
            return;
        };
        let Some(mut pipe) = child.stdin.take() else { return };
        if writeln!(pipe, "{GO}").and_then(|()| pipe.flush()).is_ok() {
            // The pipe closes when this process ends: that is the signal the helper waits for.
            std::mem::forget(pipe);
        }
    }
}

/// What this process was started with as the helper: the plan, and the program that it replaces.
pub fn helper_plan(mut args: impl Iterator<Item = OsString>) -> Option<(PathBuf, PathBuf)> {
    (args.next()? == APPLY_ARG).then(|| Some((args.next()?.into(), args.next()?.into()))).flatten()
}

/// The folder of the updates of this profile, when `plan` is the file in it: not one of another
/// folder, nor one that a link or `..` leads to.
fn folder_of_plan(plan: &Path, data_dir: &Path) -> io::Result<PathBuf> {
    let dir = fs::canonicalize(data_dir)?.join("update");
    let own = fs::symlink_metadata(&dir)?.is_dir()
        && fs::symlink_metadata(plan)?.is_file()
        && fs::canonicalize(plan)? == dir.join(PLAN_FILE);
    own.then_some(dir).ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "not the plan of this profile"))
}

/// How `program`, the browser that started `helper`, was installed. `None` when it is another program:
/// anybody can start the helper and name one, and it would be replaced and opened under our name.
///
/// On Windows the helper is the installed program itself. Elsewhere it is a copy, made before the update:
/// the same bytes prove a loose program or a Mac application, and `dpkg` answers for the one that it has
/// replaced by now. An AppImage keeps its program packed, so only its kind of file can be checked.
fn installed_as(program: &Path, helper: &Path) -> Option<Install> {
    let program = fs::canonicalize(program).ok()?;
    if cfg!(windows) {
        let (install, this) = detect().ok()?;
        return (fs::canonicalize(this).ok()? == program).then_some(install);
    }
    let same = |file: &Path| sha256_of(file).is_ok_and(|sum| sha256_of(helper).is_ok_and(|own| own == sum));
    if cfg!(target_os = "macos") {
        let inside = program.join("Contents/MacOS").join(env!("CARGO_PKG_NAME"));
        return same(&inside).then_some(Install::MacApp);
    }
    if program.starts_with("/usr") && owned_by_dpkg(&program) {
        return Some(Install::Deb);
    }
    if same(&program) {
        return Some(Install::Program);
    }
    is_appimage(&program).then_some(Install::AppImage)
}

/// An ELF program with the mark of an AppImage of the second kind.
fn is_appimage(file: &Path) -> bool {
    let mut head = [0; 11];
    let read = File::open(file).and_then(|mut file| file.read_exact(&mut head));
    read.is_ok() && head.starts_with(b"\x7fELF") && head.ends_with(b"AI\x02")
}

/// Whether the plan is about this copy of the browser and the file that it downloaded. It waited on the
/// disk, perhaps for days, and says what to replace and with what.
fn check_plan(plan: &Plan, dir: &Path, program: &Path, installed: Option<Install>) -> Result<(), Failure> {
    let refused = |why: &str| Err(Failure::new(InstallError::Mismatch, "plan", why));
    let same = |a: &Path, b: &Path| fs::canonicalize(a).is_ok_and(|a| fs::canonicalize(b).is_ok_and(|b| a == b));
    if !same(&plan.target, program) {
        return refused("it replaces another program");
    }
    if installed != Some(plan.install) {
        return refused("the browser was not installed this way");
    }
    if !updater::is_newer(env!("CARGO_PKG_VERSION"), &plan.version) {
        return refused("it is not a newer version");
    }
    // Without a file, the system has installed the new version already.
    let Some(payload) = &plan.payload else {
        return if plan.install == Install::Deb { Ok(()) } else { refused("it has no file") };
    };
    let plain = fs::symlink_metadata(payload).is_ok_and(|file| file.is_file());
    if !plain || !payload.parent().is_some_and(|parent| same(parent, dir)) {
        return refused("its file is not in the folder of the updates");
    }
    if plan.sha256.len() != 64 || !plan.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return refused("it has no checksum");
    }
    Ok(())
}

/// The helper: wait for the browser to end, install, open the browser again.
pub fn run_helper(plan_path: &Path, program: &Path, data_dir: &Path) {
    let mut input = io::stdin().lock();
    let mut word = String::new();
    if input.read_line(&mut word).is_err() || word.trim() != GO {
        return;
    }
    let _ = io::copy(&mut input, &mut io::sink());
    let dir = match folder_of_plan(plan_path, data_dir) {
        Ok(dir) => dir,
        Err(e) => return log(&folder(data_dir), format_args!("the plan was refused: {e}")),
    };
    let dir = dir.as_path();
    let mut plan = match read_plan(dir) {
        Ok(plan) => plan,
        Err(e) => return log(dir, format_args!("the plan can't be read: {e}")),
    };
    let installed = std::env::current_exe().ok().and_then(|helper| installed_as(program, &helper));
    if installed.is_none() {
        // Neither replaced nor opened, whatever the plan says about it.
        return log(dir, format_args!("refused: {} is not the browser that this updater belongs to", program.display()));
    }
    let checked = check_plan(&plan, dir, program, installed);
    log(dir, format_args!("the browser ended, installing {} ({:?})", plan.version, plan.install));
    let failure_file = dir.join(FAILURE_FILE);
    if checked.is_err() {
        // What opens again below is the browser, and nothing that a refused plan names.
        plan.target = program.to_path_buf();
        plan.install = installed.unwrap_or(plan.install);
        plan.urls.clear();
    }
    match checked.and_then(|()| apply(&plan, dir)) {
        Ok(()) => {
            let _ = fs::remove_file(failure_file);
            log(dir, format_args!("{} is in place", plan.version));
        }
        Err(failure) => {
            let failure = Failure { version: plan.version.clone(), ..failure };
            log(dir, format_args!("undone: {failure}"));
            let _ = write_json(&failure_file, &failure);
            if let Err(e) = open_browser(&plan) {
                log(dir, format_args!("the browser did not open again: {e}"));
            }
        }
    }
}

/// Put the new version in place and open it, or put the old one back.
fn apply(plan: &Plan, dir: &Path) -> Result<(), Failure> {
    let Some(payload) = &plan.payload else {
        return open_browser(plan).map(drop).map_err(does_not_start("open"));
    };
    // It waited on the disk since it was checked.
    let _held = hold(payload, &plan.sha256)?;
    let old = old_path(&plan.target);
    match plan.install {
        Install::Program | Install::AppImage => swap(payload, &plan.target, &old, Some(&plan.sha256))?,
        Install::MacApp => {
            // From the file that was just checked: what was unpacked before lay open on the disk.
            let app = dir.join("app");
            remove_any(&app).map_err(at("unpack"))?;
            swap(&unpack_app(payload, &app)?, &plan.target, &old, None)?;
        }
        Install::WindowsSetup { all_users } => {
            let result = run_setup(payload, all_users, &plan.target, &old).and_then(|()| {
                // The installer could hold another version than its name says, an older one too.
                probe(&plan.target, &plan.version)?;
                log(dir, "the installer is done, opening the new version");
                trial(plan)
            });
            return result.inspect_err(|_| roll_back_setup(payload, all_users, &plan.target, &old, dir));
        }
        Install::Deb | Install::MacDisk | Install::Unknown => {
            return Err(Failure::new(InstallError::Failed, "plan", "nothing to replace"));
        }
    }
    log(dir, "the program is replaced, opening the new version");
    if let Err(failure) = trial(plan) {
        let _ = remove_any(&plan.target);
        retry(|| fs::rename(&old, &plan.target)).map_err(at("restore"))?;
        return Err(failure);
    }
    // On Windows this helper still runs from it: the new version removes it later.
    let _ = remove_any(&old);
    Ok(())
}

fn old_path(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    target.with_file_name(name)
}

/// Replace `target` with `new`, keeping it as `old`. On failure `target` is what it was. With a
/// checksum, the copy that takes its place is checked too.
fn swap(new: &Path, target: &Path, old: &Path, sha256: Option<&str>) -> Result<(), Failure> {
    // First next to the target: a rename inside one folder is atomic, a copy between disks is not.
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    let near = target.with_file_name(name);
    let copied = remove_any(&near).and_then(|()| copy_any(new, &near)).map_err(at("swap"));
    let result = copied.and_then(|()| sha256.map_or(Ok(()), |sha256| verify(&near, sha256))).and_then(|()| {
        remove_any(old).and_then(|()| retry(|| fs::rename(target, old))).map_err(at("swap"))?;
        retry(|| fs::rename(&near, target)).map_err(at("swap")).inspect_err(|_| {
            let _ = retry(|| fs::rename(old, target));
        })
    });
    if result.is_err() {
        let _ = remove_any(&near);
    }
    result
}

fn copy_any(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        // Keeps the links and permissions of a Mac application.
        let status = Command::new("/usr/bin/ditto").arg(from).arg(to).status()?;
        return status.success().then_some(()).ok_or_else(|| io::Error::other("ditto failed"));
    }
    // A file of its own, never one that somebody put there meanwhile, nor where a link leads.
    let mut file = File::create_new(to)?;
    io::copy(&mut File::open(from)?, &mut file)?;
    system::make_executable(to)?;
    file.sync_all()
}

fn remove_any(path: &Path) -> io::Result<()> {
    let removed = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
    match removed {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// The program can stay locked for a moment after it ends.
fn retry(mut action: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    let deadline = Instant::now() + if cfg!(windows) { REPLACE_TIMEOUT } else { Duration::ZERO };
    loop {
        match action() {
            Err(e) if Instant::now() < deadline && e.kind() != io::ErrorKind::NotFound => {
                std::thread::sleep(Duration::from_millis(200));
            }
            result => return result,
        }
    }
}

/// Exit codes of our installer besides 0.
const SETUP_IN_USE: u32 = 3;
const SETUP_NOT_WRITTEN: u32 = 4;

/// Arguments of the silent installer. `/UPDATE` keeps shortcuts and default apps as they are.
fn setup_args(all_users: bool) -> [&'static str; 3] {
    ["/S", "/UPDATE", if all_users { "/AllUsers" } else { "/CurrentUser" }]
}

/// The installer moves the program to `old`, also while it runs, and writes the new one. Its exit
/// codes are in `installer.nsi`.
fn run_setup(setup: &Path, all_users: bool, target: &Path, old: &Path) -> Result<(), Failure> {
    let _ = remove_any(old);
    let before = sha256_of(target).map_err(at("setup"))?;
    let code = start_setup(setup, all_users, &setup_args(all_users)).map_err(at("setup"))?;
    let failed = |error, detail: &str| {
        Err(Failure { code: Some(code.into()), ..Failure::new(error, "setup", detail) })
    };
    match code {
        0 => {}
        SETUP_IN_USE => return failed(InstallError::InUse, "the program could not be moved"),
        SETUP_NOT_WRITTEN => return failed(InstallError::NoAccess, "the program could not be written"),
        _ => return failed(InstallError::Failed, "the installer stopped"),
    }
    match sha256_of(target) {
        Ok(after) if after != before => Ok(()),
        Ok(_) => failed(InstallError::Failed, "the installer changed nothing"),
        Err(e) => Err(Failure::io("setup", &e)),
    }
}

/// Asks the installer for the program that it moved to `old`. That is this helper itself, so the
/// installer learns here which version Windows lists again.
const ROLLBACK_ARGS: [&str; 3] = ["/S", concat!("/ROLLBACK=", env!("CARGO_PKG_VERSION")), "/AllUsers"];

fn start_setup(setup: &Path, all_users: bool, args: &[&str]) -> io::Result<u32> {
    if all_users {
        return system::run_as_administrator(setup, &args.join(" "));
    }
    let mut command = Command::new(setup);
    // The installers up to 1.0-b7.1 ask Windows for "the highest rights available", which an
    // installation in the person's own folder does not need.
    command.args(args).env("__COMPAT_LAYER", "RunAsInvoker").stdin(Stdio::null());
    Ok(system::quiet(&mut command).status()?.code().unwrap_or(1) as u32)
}

/// Put the program back that the installer moved to `old`.
fn roll_back_setup(setup: &Path, all_users: bool, target: &Path, old: &Path, dir: &Path) {
    if !old.is_file() {
        return; // the installer stopped before it moved anything, or put it back itself
    }
    let restored = if all_users {
        start_setup(setup, true, &ROLLBACK_ARGS).and_then(|code| match code {
            0 => Ok(()),
            code => Err(io::Error::other(format!("the installer answered {code}"))),
        })
    } else {
        retry(|| remove_any(target)).and_then(|()| retry(|| fs::rename(old, target))).inspect(|()| {
            if let Err(e) = uninstaller::list_version(branding::APP_VERSION) {
                log(dir, format_args!("Windows still lists the other version: {e}"));
            }
        })
    };
    match restored {
        Ok(()) => log(dir, "the previous version is back"),
        Err(e) => log(dir, format_args!("the previous version could not be put back: {e}")),
    }
}

/// A page or a file of the disk, as the start of the program passes them on. Never an option.
fn is_address(text: &str) -> bool {
    url::Url::parse(text).is_ok_and(|url| matches!(url.scheme(), "http" | "https" | "file"))
}

fn open_browser(plan: &Plan) -> io::Result<Child> {
    let mut command = if plan.install == Install::MacApp {
        let mut open = Command::new("/usr/bin/open");
        open.arg("-n").arg(&plan.target);
        if !plan.urls.is_empty() {
            open.arg("--args");
        }
        open
    } else {
        Command::new(&plan.target)
    };
    command.args(plan.urls.iter().filter(|url| is_address(url)));
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    system::detach(&mut command).spawn()
}

/// Open the new version and watch its first seconds.
fn trial(plan: &Plan) -> Result<(), Failure> {
    let deadline = Instant::now() + TRIAL;
    // Linux refuses a program that somebody still has open for writing, for the moment that this takes.
    let mut tries = 20;
    let mut child = loop {
        match open_browser(plan) {
            Err(e) if e.kind() == io::ErrorKind::ExecutableFileBusy && tries > 0 => tries -= 1,
            opened => break opened.map_err(does_not_start("open"))?,
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let mut ended = None;
    while ended.is_none() && Instant::now() < deadline {
        match child.try_wait() {
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Ok(status) => ended = status,
            Err(_) => break,
        }
    }
    // `open` was only the messenger: it ends as soon as the application runs.
    if plan.install == Install::MacApp && ended.is_some_and(|status| status.success()) {
        ended = system::opened_app_ended(&plan.target, deadline.saturating_duration_since(Instant::now()));
    }
    match ended {
        Some(status) if !status.success() => {
            let code = status.code().map(i64::from);
            let ended = Failure::new(InstallError::Broken, "open", format_args!("the new version ended: {status}"));
            Err(Failure { code, ..ended })
        }
        _ => Ok(()),
    }
}

// ----------------------------------------------------------------------
// The next start
// ----------------------------------------------------------------------

/// Why the last update did not work, once.
pub fn take_failure(data_dir: &Path) -> Option<Failure> {
    let path = folder(data_dir).join(FAILURE_FILE);
    let bytes = fs::read(&path).ok()?;
    let _ = fs::remove_file(path);
    // 1.0-b4 and b5 wrote only the kind of error.
    let failure = serde_json::from_slice(&bytes).ok().or_else(|| {
        serde_json::from_slice(&bytes).ok().map(|error| Failure::new(error, "install", "told by an older version"))
    })?;
    // This is the new version, still on trial.
    (failure.version != env!("CARGO_PKG_VERSION")).then_some(failure)
}

/// Whether an update left files behind (the helper cannot delete itself). One that waits for the
/// person or for the next start is no leftover.
pub fn has_leftovers(data_dir: &Path) -> bool {
    let dir = folder(data_dir);
    let waiting = || {
        read_plan(&dir).is_ok_and(|plan| {
            updater::is_newer(env!("CARGO_PKG_VERSION"), &plan.version) && plan.payload.is_some_and(|file| file.is_file())
        })
    };
    replaced_program().is_some() || (dir.is_dir() && !(waiting() && !dir.join(FAILURE_FILE).exists()))
}

pub fn remove_leftovers(data_dir: &Path) {
    if let Err(e) = fs::remove_dir_all(folder(data_dir)) {
        tracing::debug!("update files stay until the next start: {e}");
    }
    if let Some(old) = replaced_program()
        && let Err(e) = fs::remove_file(old)
    {
        tracing::debug!("the replaced program stays until the next start: {e}");
    }
}

/// The version before this one: on Windows the helper ran from it, so it could not go away then.
fn replaced_program() -> Option<PathBuf> {
    std::env::current_exe().ok().filter(|_| cfg!(windows)).map(|exe| old_path(&exe)).filter(|old| old.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;
    use std::net::TcpListener;
    use std::sync::Mutex;

    #[test]
    fn a_command_for_the_terminal_holds_any_name() {
        assert_eq!(install_command(Path::new("/tmp/a b.deb")), "sudo apt install '/tmp/a b.deb'");
        assert_eq!(install_command(Path::new("/tmp/a'; b.deb")), r"sudo apt install '/tmp/a'\''; b.deb'");
    }

    const NAMES: [&str; 11] = [
        "Gunwale-v1.0.0-beta.4-linux-x86_64.AppImage",
        "Gunwale-v1.0.0-beta.4-macos-arm64.dmg",
        "Gunwale-v1.0.0-beta.4-macos-arm64.zip",
        "Gunwale-v1.0.0-beta.4-macos-x86_64.dmg",
        "Gunwale-v1.0.0-beta.4-macos-x86_64.zip",
        "gunwale-v1.0.0-beta.4-linux-x86_64",
        "gunwale-v1.0.0-beta.4-linux-x86_64.tar.gz",
        "gunwale-v1.0.0-beta.4-windows-x64-portable.zip",
        "gunwale-v1.0.0-beta.4-windows-x64-setup.exe",
        "gunwale-v1.0.0-beta.4-windows-x64.exe",
        "gunwale_1.0.0-beta.4_amd64.deb",
    ];

    fn sums(names: &[&str]) -> String {
        names.iter().enumerate().map(|(i, n)| format!("{:064x}  {n}\n", i + 1)).collect()
    }

    fn pick(sums: &str, install: Install, os: &str, arch: &str) -> Option<String> {
        choose_file(sums, "1.0.0-beta.4", file_ending(install, os, arch)?).map(|(name, _)| name)
    }

    #[test]
    fn each_system_gets_its_file() {
        let list = sums(&NAMES);
        let user = Install::WindowsSetup { all_users: false };
        let everyone = Install::WindowsSetup { all_users: true };
        for (install, os, arch, name) in [
            (user, "windows", "x86_64", NAMES[8]),
            (everyone, "windows", "x86_64", NAMES[8]),
            (Install::Program, "windows", "x86_64", NAMES[9]),
            (Install::Program, "linux", "x86_64", NAMES[5]),
            (Install::AppImage, "linux", "x86_64", NAMES[0]),
            (Install::Deb, "linux", "x86_64", NAMES[10]),
            (Install::MacApp, "macos", "aarch64", NAMES[2]),
            (Install::MacApp, "macos", "x86_64", NAMES[4]),
            (Install::MacDisk, "macos", "aarch64", NAMES[1]),
            (Install::MacDisk, "macos", "x86_64", NAMES[3]),
        ] {
            assert_eq!(pick(&list, install, os, arch).as_deref(), Some(name), "{install:?} {os} {arch}");
        }
        // Nothing is published for these.
        assert_eq!(pick(&list, Install::Program, "linux", "aarch64"), None);
        assert_eq!(pick(&list, user, "windows", "aarch64"), None);
        assert_eq!(pick(&list, Install::Unknown, "linux", "x86_64"), None);
    }

    #[test]
    fn names_without_the_v_work_too() {
        let list = sums(&NAMES).replace("-v1", "-1");
        let name = pick(&list, Install::Program, "linux", "x86_64");
        assert_eq!(name.as_deref(), Some("gunwale-1.0.0-beta.4-linux-x86_64"));
    }

    #[test]
    fn bad_checksum_lists_choose_nothing() {
        let ending = "-linux-x86_64";
        let good = format!("{:064x} *gunwale-v1.0.0-beta.4-linux-x86_64", 7);
        assert_eq!(choose_file(&good, "1.0.0-beta.4", ending).unwrap().1, format!("{:064x}", 7));
        for (list, why) in [
            (good.replace("beta.4", "beta.3"), "another release"),
            (good.replace("v1.0.0", "v11.0.0"), "another version with the same end"),
            (good.replace("gunwale-", "../gunwale-"), "a path"),
            (good.replace("gunwale-", "a b/gunwale-"), "a path with spaces"),
            (good[1..].to_string(), "a short checksum"),
            (good.replacen('0', "x", 1), "not a checksum"),
            (format!("{good}\n{}", good.replace("gunwale", "other")), "two candidates"),
            (String::new(), "an empty list"),
        ] {
            assert_eq!(choose_file(&list, "1.0.0-beta.4", ending), None, "{why}");
        }
    }

    /// A server with `files`, for as many requests as there are answers to give.
    fn serve(files: Vec<(&'static str, Vec<u8>)>, requests: usize) -> String {
        serve_part(files, requests, usize::MAX)
    }

    /// The same, closing the connection after `most` bytes of each file.
    fn serve_part(files: Vec<(&'static str, Vec<u8>)>, requests: usize, most: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for _ in 0..requests {
                let (mut stream, _) = listener.accept().unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|l| l.is_ok_and(|l| !l.is_empty())) {}
                let path = first.split_whitespace().nth(1).unwrap().trim_start_matches('/');
                let (status, body) = files
                    .iter()
                    .find(|(name, _)| *name == path)
                    .map_or(("404 Not Found", &b""[..]), |(_, body)| ("200 OK", body));
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                stream.write_all(head.as_bytes()).unwrap();
                let _ = stream.write_all(&body[..body.len().min(most)]); // the client may hang up
            }
        });
        base
    }

    const FILE: &str = "gunwale-v1.0.0-beta.4-linux-x86_64";
    /// SHA-256 of "hello\n" (`echo hello | sha256sum`).
    const HELLO: &str = "5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03";

    fn fetch_from(base: &str, dir: &Path) -> (Result<Payload, Failure>, Vec<Step>) {
        let steps = Mutex::new(Vec::new());
        let got = fetch(base, "1.0.0-beta.4", "-linux-x86_64", dir, &AtomicBool::new(false), &|step| {
            steps.lock().unwrap().push(step)
        });
        (got, steps.into_inner().unwrap())
    }

    #[test]
    fn a_download_that_is_called_off_asks_for_nothing_more() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("update");
        let fetch_with = |base: &str, stop: &AtomicBool, off_at_first_piece: bool| {
            let steps = Mutex::new(Vec::new());
            let got = fetch(base, "1.0.0-beta.4", "-linux-x86_64", &dir, stop, &|step| {
                steps.lock().unwrap().push(step);
                stop.store(off_at_first_piece, Ordering::SeqCst);
            });
            (got.err().map(|f| f.step), steps.into_inner().unwrap())
        };
        // Before the first request: a server that is not there is never missed.
        let no_server = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let (failed, steps) = fetch_with(&format!("http://{no_server}"), &AtomicBool::new(true), false);
        assert_eq!(failed.as_deref(), Some("download"), "called off, not a connection error");
        assert!(steps.is_empty());
        // In the middle of the file: the rest is left on the server.
        let size = 4_000_000;
        let base = serve(vec![(SUMS_FILE, format!("{HELLO}  {FILE}\n").into()), (FILE, vec![b'x'; size])], 2);
        let (failed, steps) = fetch_with(&base, &AtomicBool::new(false), true);
        assert_eq!(failed.as_deref(), Some("download"));
        assert!(!steps.contains(&Step::Verifying), "{steps:?}");
        assert!(fs::metadata(dir.join(FILE)).unwrap().len() < size as u64);
    }

    #[test]
    fn a_file_with_the_published_checksum_is_accepted() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("update");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(FILE), "left from an update that stopped").unwrap();
        let base = serve(vec![(SUMS_FILE, format!("{HELLO}  {FILE}\n").into()), (FILE, b"hello\n".to_vec())], 2);
        let (got, steps) = fetch_from(&base, &dir);
        let payload = got.unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(fs::read(&payload.path).unwrap(), b"hello\n");
        assert_eq!(payload.sha256, HELLO);
        assert_eq!(steps, [Step::Downloading { percent: 100 }, Step::Verifying]);
    }

    #[test]
    fn a_tampered_file_is_deleted_and_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("update");
        let base = serve(vec![(SUMS_FILE, format!("{HELLO}  {FILE}\n").into()), (FILE, b"hellO\n".to_vec())], 2);
        assert_eq!(fetch_from(&base, &dir).0.err().map(|f| f.error), Some(InstallError::Mismatch));
        assert!(!dir.join(FILE).exists());
    }

    #[test]
    fn a_download_that_stops_halfway_is_not_a_missing_connection() {
        let tmp = tempfile::tempdir().unwrap();
        let sums = format!("{HELLO}  {FILE}\n");
        let most = sums.len();
        let base = serve_part(vec![(SUMS_FILE, sums.into()), (FILE, vec![b'x'; 200_000])], 2, most);
        assert_eq!(fetch_from(&base, &tmp.path().join("update")).0.err().map(|f| f.error), Some(InstallError::Interrupted));
    }

    #[test]
    fn a_release_without_checksums_or_file_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("update");
        assert_eq!(fetch_from(&serve(vec![], 1), &dir).0.err().map(|f| f.error), Some(InstallError::NoFile));
        let only_sums = serve(vec![(SUMS_FILE, format!("{HELLO}  {FILE}\n").into())], 2);
        assert_eq!(fetch_from(&only_sums, &dir).0.err().map(|f| f.error), Some(InstallError::NoFile));
        let no_server = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert_eq!(fetch_from(&format!("http://{no_server}"), &dir).0.err().map(|f| f.error), Some(InstallError::Offline));
    }

    #[test]
    fn the_helper_is_only_the_helper_when_asked() {
        let args = |list: &[&str]| helper_plan(list.iter().map(OsString::from));
        assert_eq!(args(&[APPLY_ARG, "/a/plan.json", "/app"]), Some(("/a/plan.json".into(), "/app".into())));
        assert_eq!(args(&[APPLY_ARG, "/a/plan.json"]), None, "it has to say which program");
        assert_eq!(args(&[APPLY_ARG]), None);
        assert_eq!(args(&["https://a.test", APPLY_ARG, "x"]), None);
        assert_eq!(args(&[]), None);
    }

    #[test]
    fn only_the_plan_of_this_profile_is_read() {
        let tmp = tempfile::tempdir().unwrap();
        let (data, other) = (tmp.path().join("data"), tmp.path().join("other"));
        for dir in [&data, &other] {
            fs::create_dir_all(folder(dir)).unwrap();
            fs::write(folder(dir).join(PLAN_FILE), "{}").unwrap();
            fs::write(dir.join(PLAN_FILE), "{}").unwrap();
        }
        let own = folder(&data);
        fs::write(own.join("other.json"), "{}").unwrap();
        assert_eq!(folder_of_plan(&own.join(PLAN_FILE), &data).unwrap(), fs::canonicalize(&own).unwrap());
        for plan in [
            folder(&other).join(PLAN_FILE),
            data.join(PLAN_FILE),
            own.join("other.json"),
            own.join("missing.json"),
            own.join("../plan.json"),
            own.join("../../other/update/plan.json"),
        ] {
            assert!(folder_of_plan(&plan, &data).is_err(), "{}", plan.display());
        }
        #[cfg(unix)]
        {
            // A link in the folder, and a folder that is a link.
            fs::remove_file(own.join(PLAN_FILE)).unwrap();
            std::os::unix::fs::symlink(folder(&other).join(PLAN_FILE), own.join(PLAN_FILE)).unwrap();
            assert!(folder_of_plan(&own.join(PLAN_FILE), &data).is_err());
            fs::remove_dir_all(&own).unwrap();
            std::os::unix::fs::symlink(folder(&other), &own).unwrap();
            assert!(folder_of_plan(&own.join(PLAN_FILE), &data).is_err());
        }
    }

    #[test]
    fn a_plan_replaces_only_this_program_with_its_own_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = folder(tmp.path());
        fs::create_dir(&dir).unwrap();
        let (program, another) = (tmp.path().join("app"), tmp.path().join("another"));
        for file in [&program, &another, &dir.join(FILE), &tmp.path().join(FILE)] {
            fs::write(file, "x").unwrap();
        }
        let good = Plan {
            install: Install::Program,
            version: "99.0.0".into(),
            target: program.clone(),
            payload: Some(dir.join(FILE)),
            sha256: HELLO.into(),
            urls: Vec::new(),
        };
        let refused = |change: &dyn Fn(&mut Plan)| {
            let mut plan = good.clone();
            change(&mut plan);
            check_plan(&plan, &dir, &program, Some(Install::Program)).is_err()
        };
        assert!(!refused(&|_| ()));
        assert!(refused(&|p| p.payload = None), "only a package manager installs by itself");
        assert!(refused(&|p| p.install = Install::WindowsSetup { all_users: true }), "this would ask for a password");
        assert!(refused(&|p| p.version = env!("CARGO_PKG_VERSION").into()));
        assert!(refused(&|p| p.version = "1.0.0-beta.1".into()), "an old version with known faults");
        let deb = Plan { install: Install::Deb, payload: None, ..good.clone() };
        assert!(check_plan(&deb, &dir, &program, Some(Install::Deb)).is_ok());
        assert!(check_plan(&good, &dir, &program, None).is_err());
        assert!(refused(&|p| p.target = another.clone()));
        assert!(refused(&|p| p.target = tmp.path().join("missing")));
        assert!(refused(&|p| p.payload = Some(tmp.path().join(FILE))), "a file of another folder");
        assert!(refused(&|p| p.payload = Some(dir.join("..").join(FILE))));
        assert!(refused(&|p| p.payload = Some(dir.join("missing"))));
        assert!(refused(&|p| p.payload = Some(dir.clone())));
        assert!(refused(&|p| p.sha256.clear()));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&another, dir.join("link")).unwrap();
            assert!(refused(&|p| p.payload = Some(dir.join("link"))));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_helper_knows_the_browser_that_it_was_copied_from() {
        let tmp = tempfile::tempdir().unwrap();
        let [program, helper, image] = ["app", "helper", "app.AppImage"].map(|name| tmp.path().join(name));
        fs::write(&program, "the browser").unwrap();
        fs::copy(&program, &helper).unwrap();
        fs::write(&image, b"\x7fELF\x02\x01\x01\x00AI\x02 and the rest").unwrap();
        assert_eq!(installed_as(&program, &helper), Some(Install::Program));
        assert_eq!(installed_as(&image, &helper), Some(Install::AppImage));
        for other in ["/bin/sh", "/usr/bin/env", "/missing"] {
            assert_eq!(installed_as(Path::new(other), &helper), None, "{other}");
        }
        fs::write(&program, "another program").unwrap();
        assert_eq!(installed_as(&program, &helper), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_variables_of_another_appimage_say_nothing_about_this_program() {
        let tmp = tempfile::tempdir().unwrap();
        let mount = fs::canonicalize(tmp.path()).unwrap().join("mount");
        fs::create_dir(&mount).unwrap();
        let image = tmp.path().join("other.AppImage");
        fs::write(&image, "x").unwrap();
        let of = |exe: &Path, folder: &Path| appimage_of(exe, folder, image.clone());
        assert_eq!(of(&mount.join("usr/bin/app"), &mount), Some(image.clone()));
        assert_eq!(of(Path::new("/home/a/app"), &mount), None);
        assert_eq!(of(Path::new("/home/a/app"), Path::new("/")), None);
        assert_eq!(of(Path::new("/home/a/app"), Path::new("")), None);
    }

    #[test]
    fn only_addresses_reach_the_new_version() {
        for good in ["https://a.test/?q=1", "http://a.test/", "file:///home/a/page.html"] {
            assert!(is_address(good), "{good}");
        }
        for bad in ["--apply-update", "-V", "", "a.test", "javascript:alert(1)", "/bin/sh"] {
            assert!(!is_address(bad), "{bad}");
        }
    }

    #[test]
    fn a_copy_that_differs_never_takes_the_place_of_the_program() {
        let tmp = tempfile::tempdir().unwrap();
        let [new, target, old] = ["new", "app", "app.old"].map(|name| tmp.path().join(name));
        fs::write(&new, "changed").unwrap();
        fs::write(&target, "old").unwrap();
        let why = swap(&new, &target, &old, Some(HELLO)).map_err(|failure| failure.error);
        assert_eq!(why, Err(InstallError::Mismatch));
        assert!(copy_any(&new, &target).is_err(), "it never writes into a file that is there");
        assert_eq!(fs::read(&target).unwrap(), b"old");
        assert!(!old.exists() && !tmp.path().join("app.new").exists());
        fs::write(&new, "hello\n").unwrap();
        assert_eq!(swap(&new, &target, &old, Some(HELLO)), Ok(()));
        assert_eq!(fs::read(&target).unwrap(), b"hello\n");
    }

    #[test]
    fn the_silent_installer_keeps_who_it_was_installed_for() {
        assert_eq!(setup_args(false), ["/S", "/UPDATE", "/CurrentUser"]);
        assert_eq!(setup_args(true), ["/S", "/UPDATE", "/AllUsers"]);
    }

    /// The installer reads these words, and it is from another version than this program.
    #[test]
    fn the_installer_hears_which_version_is_back() {
        assert_eq!(ROLLBACK_ARGS.join(" "), format!("/S /ROLLBACK={} /AllUsers", branding::APP_VERSION));
        let script = include_str!("../packaging/windows/installer.nsi");
        for word in [r#""/UPDATE""#, r#""/ROLLBACK""#, r#""/ROLLBACK=""#] {
            assert!(script.contains(&format!("${{GetOptions}} \"$0\" {word} $1")), "{word}");
        }
    }

    #[test]
    fn failures_are_told_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = folder(tmp.path());
        assert_eq!(take_failure(tmp.path()), None);
        fs::create_dir(&dir).unwrap();
        let failure = Failure {
            code: Some(225),
            version: "99.0.0".into(),
            ..Failure::new(InstallError::Antivirus, "helper", "blocked")
        };
        write_json(&dir.join(FAILURE_FILE), &failure).unwrap();
        assert!(has_leftovers(tmp.path()));
        assert_eq!(take_failure(tmp.path()), Some(failure.clone()));
        assert_eq!(take_failure(tmp.path()), None);
        assert_eq!(failure.short_code(), "helper-225");

        // This is the version that the helper is still watching: not a failure.
        let mine = Failure { version: env!("CARGO_PKG_VERSION").into(), ..failure };
        write_json(&dir.join(FAILURE_FILE), &mine).unwrap();
        assert_eq!(take_failure(tmp.path()), None);
        // The file of 1.0-b5.
        fs::write(dir.join(FAILURE_FILE), "\"broken\"").unwrap();
        assert_eq!(take_failure(tmp.path()).map(|f| f.error), Some(InstallError::Broken));
        remove_leftovers(tmp.path());
        assert!(!has_leftovers(tmp.path()));
    }

    #[test]
    fn errors_of_the_system_have_their_own_words() {
        let of = |code, windows| InstallError::of(&io::Error::from_raw_os_error(code), windows);
        // ERROR_VIRUS_INFECTED is what stopped every update of 1.0-b4 on a real computer.
        for (code, error) in [(225, InstallError::Antivirus), (32, InstallError::InUse), (1223, InstallError::Denied)] {
            assert_eq!(of(code, true), error, "{code}");
        }
        let missing = io::Error::from(io::ErrorKind::NotFound);
        assert_eq!(InstallError::of(&missing, true), InstallError::Antivirus, "removed after it was written");
        assert_eq!(InstallError::of(&missing, false), InstallError::Disk);
        assert_eq!(InstallError::of(&io::Error::from(io::ErrorKind::PermissionDenied), true), InstallError::NoAccess);
    }

    #[test]
    fn a_checked_update_waits_for_one_start_only() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = folder(tmp.path());
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(FILE), "new").unwrap();
        let plan = Plan {
            install: Install::Program,
            version: "99.0.0".into(),
            target: tmp.path().join("app"),
            payload: Some(dir.join(FILE)),
            sha256: HELLO.into(),
            urls: Vec::new(),
        };
        write_json(&dir.join(PLAN_FILE), &plan).unwrap();
        let prepared = Prepared { dir: dir.clone() };
        let prefs = updater::UpdatePrefs::default();
        let urls = ["https://a.test/".to_string()];
        assert_eq!(take_staged(tmp.path(), &prefs, &urls), None, "nobody left it for the next start");
        assert!(!has_leftovers(tmp.path()), "it waits for the person");

        prepared.stage();
        assert_eq!(take_staged(tmp.path(), &prefs, &urls), Some(prepared.clone()));
        assert_eq!(read_plan(&dir).unwrap().urls, urls);
        assert_eq!(take_staged(tmp.path(), &prefs, &urls), None);

        // It failed once, was skipped, or the person turned this off: a normal start.
        for change in [
            |p: &mut updater::UpdatePrefs| p.remember_failure("99.0.0", "open-3".into()),
            |p: &mut updater::UpdatePrefs| p.skipped_version = "99.0.0".into(),
            |p: &mut updater::UpdatePrefs| p.auto_install = false,
            |p: &mut updater::UpdatePrefs| p.auto_check = false,
        ] {
            let mut prefs = updater::UpdatePrefs::default();
            change(&mut prefs);
            prepared.stage();
            assert_eq!(take_staged(tmp.path(), &prefs, &[]), None);
            assert!(!dir.join(STAGED_FILE).exists());
        }

        // Somebody else wrote it: this one would show the system's question for a password.
        write_json(&dir.join(PLAN_FILE), &Plan { install: Install::WindowsSetup { all_users: true }, ..plan }).unwrap();
        prepared.stage();
        assert_eq!(take_staged(tmp.path(), &prefs, &[]), None);
    }

    #[test]
    fn a_file_that_is_already_here_is_not_downloaded_again() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("update");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(FILE), "hello\n").unwrap();
        // One answer only: the list of checksums.
        let base = serve(vec![(SUMS_FILE, format!("{HELLO}  {FILE}\n").into())], 1);
        let (got, steps) = fetch_from(&base, &dir);
        assert_eq!(got.unwrap_or_else(|e| panic!("{e}")).sha256, HELLO);
        assert!(steps.is_empty());
    }

    #[test]
    fn the_log_does_not_grow_for_ever() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(LOG_FILE);
        fs::write(&path, "older é line\n".repeat(6000)).unwrap();
        log(&folder(tmp.path()), "the last line");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.len() < LOG_LIMIT as usize && text.ends_with("the last line\n") && text.starts_with("older"));
    }

    #[cfg(unix)]
    mod programs {
        use super::*;

        fn script(path: &Path, body: &str) -> String {
            fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
            system::make_executable(path).unwrap();
            sha256_of(path).unwrap()
        }

        /// An installed old version, a downloaded new one, and the plan between them.
        fn installed(new_body: &str) -> (tempfile::TempDir, Plan, PathBuf) {
            let tmp = tempfile::tempdir().unwrap();
            let dir = folder(tmp.path());
            fs::create_dir(&dir).unwrap();
            let (target, payload) = (tmp.path().join("app"), dir.join("new"));
            script(&target, "exit 0 # old");
            let sha256 = script(&payload, new_body);
            let plan = Plan {
                install: Install::Program,
                version: "2.0.0".into(),
                target,
                payload: Some(payload),
                sha256,
                urls: vec!["https://a.test/".into()],
            };
            (tmp, plan, dir)
        }

        fn why(result: Result<(), Failure>) -> Option<InstallError> {
            result.err().map(|failure| failure.error)
        }

        fn is_old(plan: &Plan) -> bool {
            fs::read_to_string(&plan.target).unwrap().contains("# old")
        }

        #[test]
        fn the_new_version_replaces_the_old_one() {
            let (tmp, plan, dir) = installed("echo \"$@\" > \"$0.ran\"; exit 0");
            apply(&plan, &dir).unwrap();
            assert!(!is_old(&plan));
            assert_eq!(fs::read_to_string(tmp.path().join("app.ran")).unwrap(), "https://a.test/\n", "it was opened");
            let log = fs::read_to_string(tmp.path().join(LOG_FILE)).unwrap();
            assert!(log.contains("the program is replaced"), "{log}");
            assert!(!tmp.path().join("app.old").exists() && !tmp.path().join("app.new").exists());
        }

        #[test]
        fn a_version_that_crashes_is_rolled_back() {
            let (tmp, plan, dir) = installed("exit 3");
            assert_eq!(why(apply(&plan, &dir)), Some(InstallError::Broken));
            assert!(is_old(&plan));
            assert!(!tmp.path().join("app.old").exists());
        }

        #[test]
        fn a_file_changed_after_the_check_is_not_installed() {
            let (_tmp, plan, dir) = installed("exit 0");
            script(plan.payload.as_ref().unwrap(), "exit 0 # changed");
            assert_eq!(why(apply(&plan, &dir)), Some(InstallError::Mismatch));
            assert!(is_old(&plan));
        }

        #[test]
        fn a_folder_that_cannot_change_keeps_the_old_version() {
            let (tmp, mut plan, dir) = installed("exit 0");
            plan.target = tmp.path().join("missing/app");
            assert_eq!(why(apply(&plan, &dir)), Some(InstallError::Disk));
        }

        #[test]
        fn only_the_expected_version_is_ready() {
            let tmp = tempfile::tempdir().unwrap();
            let program = tmp.path().join("new");
            script(&program, "echo App 2.0.0");
            assert_eq!(probe(&program, "2.0.0"), Ok(()));
            assert_eq!(why(probe(&program, "2.0.1")), Some(InstallError::Broken));
            script(&program, "echo App 2.0.0; exit 1");
            assert_eq!(why(probe(&program, "2.0.0")), Some(InstallError::Broken));
            fs::write(&program, "for another processor").unwrap();
            assert_eq!(why(probe(&program, "2.0.0")), Some(InstallError::Broken));
        }
    }
}
