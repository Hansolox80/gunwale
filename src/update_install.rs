//! One-click updates: download the right file of a release, check it, and put it in place.
//!
//! 1. [`prepare`] runs on its own thread while the browser is still in use. It reads the release's
//!    `SHA256SUMS.txt`, picks the file that matches how this copy was installed, downloads it and
//!    compares its checksum. A wrong file is deleted and nothing else happens.
//! 2. [`Prepared::start_helper`] starts a copy of this program ([`APPLY_ARG`]) **before** the
//!    browser closes, so a failure here leaves the browser open.
//! 3. The browser saves everything, tells the helper to go on ([`Helper::go`]) and ends. The helper
//!    waits for that end, checks the file again, replaces the program, and opens it. If the new
//!    version does not start, the old one comes back.
//!
//! The person's data is never part of this: the only folder used is `update` ([`folder`]).

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::platform::update as system;
use crate::updater::{self, UpdateInfo};
use crate::uninstaller;

/// `<program> --apply-update <plan>`: what the helper is started with.
pub const APPLY_ARG: &str = "--apply-update";

const SUMS_FILE: &str = "SHA256SUMS.txt";
const PLAN_FILE: &str = "plan.json";
const FAILURE_FILE: &str = "failure.json";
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
    /// The new version does not run here.
    Broken,
    Failed,
}

impl InstallError {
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
    /// The disk image is open: the person drags the application over the old one.
    OpenedDisk,
    Failed { error: InstallError, command: Option<String> },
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
}

/// Folder of a running update, inside the browser's own data. Emptied before and after each use.
pub fn folder(data_dir: &Path) -> PathBuf {
    data_dir.join("update")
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

/// How this copy was installed, and the program (or Mac application) to replace.
fn detect() -> io::Result<(Install, PathBuf)> {
    let exe = std::env::current_exe()?;
    #[cfg(target_os = "linux")]
    if let Some(image) = std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|p| p.is_file()) {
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
        let all_users = uninstaller::detect_windows_install_mode().is_some_and(|m| m.trim() == "AllUsers");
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
    Command::new("dpkg-query")
        .arg("-S")
        .arg(exe)
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success())
}

// ----------------------------------------------------------------------
// Download and check (while the browser is open)
// ----------------------------------------------------------------------

/// Whether this copy can update itself. When not, the page offers the release page instead.
pub fn supported() -> bool {
    detect().is_ok_and(|(install, _)| {
        file_ending(install, std::env::consts::OS, std::env::consts::ARCH).is_some()
    })
}

/// Download and check `info` on a thread of its own. The last report is `Ready`, `OpenedDisk` or `Failed`.
pub fn spawn(info: UpdateInfo, data_dir: PathBuf, report: impl Fn(Step) + Send + 'static) {
    let work = move || {
        let dir = folder(&data_dir);
        let step = prepare(&info, &dir, &report).unwrap_or_else(|error| {
            tracing::warn!("update to {} stopped: {error:?}", info.version);
            let mut command = None;
            if error == InstallError::Denied {
                // The file is checked: it stays so the command can install it.
                command = read_plan(&dir).ok().and_then(|p| p.payload).map(|p| format!("sudo apt install '{}'", p.display()));
            } else {
                let _ = fs::remove_dir_all(&dir);
            }
            Step::Failed { error, command }
        });
        report(step);
    };
    if let Err(e) = std::thread::Builder::new().name("update".into()).spawn(work) {
        tracing::warn!("could not start the update: {e}");
    }
}

fn prepare(info: &UpdateInfo, dir: &Path, report: &impl Fn(Step)) -> Result<Step, InstallError> {
    report(Step::Downloading { percent: 0 });
    let (install, target) = detect().map_err(disk)?;
    let ending = file_ending(install, std::env::consts::OS, std::env::consts::ARCH).ok_or(InstallError::NoFile)?;
    let base = updater::download_base(&info.tag).ok_or(InstallError::NoFile)?;
    let payload = fetch(&base, &info.version, ending, dir, report)?;

    let plan = Plan { install, version: info.version.clone(), target, sha256: payload.sha256, payload: Some(payload.path) };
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
    report: &impl Fn(Step),
) -> Result<Payload, InstallError> {
    let agent = updater::download_agent();
    let sums = open(&agent, &format!("{base}/{SUMS_FILE}"))?
        .into_body()
        .into_with_config()
        .limit(MAX_SUMS_BYTES)
        .read_to_string()
        .map_err(net)?;
    let (name, sha256) = choose_file(&sums, version, ending).ok_or(InstallError::NoFile)?;

    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(disk(e)),
        _ => {}
    }
    crate::owner_only::create_dir(dir).map_err(disk)?;
    let path = dir.join(&name);
    download(&agent, &format!("{base}/{name}"), &path, report)?;

    report(Step::Verifying);
    verify(&path, &sha256)?;
    Ok(Payload { path, sha256 })
}

fn open(agent: &ureq::Agent, url: &str) -> Result<ureq::http::Response<ureq::Body>, InstallError> {
    let response = agent.get(url).call().map_err(net)?;
    match response.status().as_u16() {
        200 => Ok(response),
        404 => Err(InstallError::NoFile),
        status => {
            tracing::warn!("update server answered {status}");
            Err(InstallError::Server)
        }
    }
}

fn download(agent: &ureq::Agent, url: &str, path: &Path, report: &impl Fn(Step)) -> Result<(), InstallError> {
    let response = open(agent, url)?;
    let total = response.body().content_length().unwrap_or(0);
    if total > MAX_FILE_BYTES {
        return Err(InstallError::Server);
    }
    let mut body = response.into_body().into_with_config().limit(MAX_FILE_BYTES).reader();
    let mut file = File::create_new(path).map_err(disk)?;
    let mut buffer = vec![0; 64 * 1024];
    let (mut received, mut shown) = (0u64, 0);
    loop {
        let n = match body.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // The server answered, so the internet is there: say what happened instead of "offline".
            Err(e) => {
                return Err(match net(ureq::Error::from(e)) {
                    InstallError::Timeout => InstallError::Timeout,
                    _ => InstallError::Interrupted,
                });
            }
        };
        file.write_all(&buffer[..n]).map_err(disk)?;
        received += n as u64;
        let percent = (received * 100).checked_div(total).unwrap_or(0).min(100) as u8;
        if percent != shown {
            shown = percent;
            report(Step::Downloading { percent });
        }
    }
    file.sync_all().map_err(disk)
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
fn verify(path: &Path, expected: &str) -> Result<(), InstallError> {
    let found = sha256_of(path).map_err(disk)?;
    if found == expected {
        return Ok(());
    }
    tracing::error!("{} has the checksum {found} instead of {expected}: deleted", path.display());
    fs::remove_file(path).map_err(disk)?;
    Err(InstallError::Mismatch)
}

/// Everything that can be done, or can fail, before the browser has to close.
fn finish_preparing(mut plan: Plan, dir: &Path, report: &impl Fn(Step)) -> Result<Step, InstallError> {
    let payload = plan.payload.clone().ok_or(InstallError::Failed)?;
    // First of all: a package manager replaces the program this copy is made from.
    let helper = helper_path(dir);
    std::env::current_exe().and_then(|exe| fs::copy(exe, &helper)).map_err(disk)?;
    system::make_executable(&helper).map_err(disk)?;

    match plan.install {
        Install::Program | Install::AppImage => {
            system::make_executable(&payload).map_err(disk)?;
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
                _ => Err(InstallError::Failed),
            };
        }
        Install::WindowsSetup { .. } => {}
        Install::Unknown => return Err(InstallError::NoFile),
    }
    write_json(&dir.join(PLAN_FILE), &plan)?;
    Ok(Step::Ready(Prepared { dir: dir.to_path_buf() }))
}

fn helper_path(dir: &Path) -> PathBuf {
    dir.join(format!("{}-updater{}", env!("CARGO_PKG_NAME"), std::env::consts::EXE_SUFFIX))
}

/// The new version runs here (right processor, no missing libraries) and is the one we asked for.
fn probe(program: &Path, version: &str) -> Result<(), InstallError> {
    let mut command = Command::new(program);
    command.arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = system::quiet(&mut command).spawn().map_err(|e| {
        tracing::error!("the new version does not start: {e}");
        InstallError::Broken
    })?;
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
    tracing::error!("the new version answered {text:?} instead of {version}");
    Err(InstallError::Broken)
}

fn install_deb(package: &Path) -> Result<(), InstallError> {
    let status = Command::new("pkexec")
        // Unlike `dpkg -i`, this also brings what the new version may need, and waits its turn.
        .args(["apt-get", "install", "-y", "-o", "DPkg::Lock::Timeout=60"])
        .arg(package)
        .stdin(Stdio::null())
        .status()
        .map_err(|_| InstallError::Denied)?;
    if status.success() {
        return Ok(());
    }
    tracing::warn!("the package was not installed: {status}");
    // Refused, no way to ask, or another package manager is busy: the command works later.
    Err(InstallError::Denied)
}

fn unpack_app(archive: &Path, into: &Path) -> Result<PathBuf, InstallError> {
    fs::create_dir_all(into).map_err(disk)?;
    let ok = Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(archive).arg(into).status().is_ok_and(|s| s.success());
    if !ok {
        return Err(InstallError::Disk);
    }
    unpacked_app(into).ok_or(InstallError::Broken)
}

fn unpacked_app(dir: &Path) -> Option<PathBuf> {
    fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "app"))
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), InstallError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(|_| InstallError::Failed)?;
    fs::write(path, bytes).map_err(disk)
}

fn read_plan(dir: &Path) -> io::Result<Plan> {
    serde_json::from_slice(&fs::read(dir.join(PLAN_FILE))?).map_err(io::Error::other)
}

fn disk(e: io::Error) -> InstallError {
    tracing::warn!("update: {e}");
    InstallError::Disk
}

fn net(e: ureq::Error) -> InstallError {
    let text = updater::format_transport_error(e);
    tracing::warn!("update: {text}");
    match updater::classify_error(&text) {
        updater::UpdateErrorKind::Offline => InstallError::Offline,
        updater::UpdateErrorKind::Timeout => InstallError::Timeout,
        _ => InstallError::Server,
    }
}

// ----------------------------------------------------------------------
// Restart
// ----------------------------------------------------------------------

impl Prepared {
    /// Start the program that finishes the job. It does nothing until [`Helper::go`].
    pub fn start_helper(&self) -> Result<Helper, InstallError> {
        let mut command = Command::new(helper_path(&self.dir));
        command
            .arg(APPLY_ARG)
            .arg(self.dir.join(PLAN_FILE))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(dir) = self.dir.parent() {
            command.current_dir(dir);
        }
        if let Some(vars) = system::launch_environment() {
            command.env_clear().envs(vars);
        }
        match system::detach(&mut command).spawn() {
            Ok(child) => Ok(Helper(child)),
            Err(e) => {
                tracing::error!("could not start the updater: {e}");
                Err(InstallError::Failed)
            }
        }
    }
}

/// The waiting helper. Dropping it without [`Helper::go`] calls the update off.
#[derive(Debug)]
pub struct Helper(Child);

impl Helper {
    /// Everything is saved: the helper replaces the program as soon as this process ends.
    pub fn go(mut self) {
        let Some(mut pipe) = self.0.stdin.take() else { return };
        if writeln!(pipe, "{GO}").and_then(|()| pipe.flush()).is_ok() {
            // The pipe closes when this process ends: that is the signal the helper waits for.
            std::mem::forget(pipe);
        }
    }
}

/// The plan's path when this process was started as the helper.
pub fn helper_plan(mut args: impl Iterator<Item = OsString>) -> Option<PathBuf> {
    (args.next()? == APPLY_ARG).then(|| args.next().map(PathBuf::from)).flatten()
}

/// The helper: wait for the browser to end, install, open the browser again.
pub fn run_helper(plan_path: &Path) {
    let mut input = io::stdin().lock();
    let mut word = String::new();
    if input.read_line(&mut word).is_err() || word.trim() != GO {
        return;
    }
    let _ = io::copy(&mut input, &mut io::sink());
    let Some(dir) = plan_path.parent() else { return };
    let Ok(plan) = read_plan(dir) else { return };
    if let Err(error) = apply(&plan, dir) {
        let _ = write_json(&dir.join(FAILURE_FILE), &error);
        let _ = open_browser(&plan);
    }
}

/// Put the new version in place and open it, or put the old one back.
fn apply(plan: &Plan, dir: &Path) -> Result<(), InstallError> {
    let Some(payload) = &plan.payload else {
        return open_browser(plan).map(|_| ()).map_err(disk);
    };
    // It waited on the disk since it was checked.
    verify(payload, &plan.sha256)?;
    let old = old_path(&plan.target);
    match plan.install {
        Install::Program | Install::AppImage => swap(payload, &plan.target, &old)?,
        Install::MacApp => {
            let bundle = unpacked_app(&dir.join("app")).ok_or(InstallError::Failed)?;
            swap(&bundle, &plan.target, &old)?;
        }
        Install::WindowsSetup { all_users } => {
            let backup = dir.join("previous.exe");
            fs::copy(&plan.target, &backup).map_err(disk)?;
            if let Err(e) = run_setup(payload, all_users, &plan.target, &backup) {
                restore_copy(&backup, &plan.target);
                return Err(e);
            }
            return match trial(plan) {
                Ok(()) => Ok(()),
                Err(e) => {
                    restore_copy(&backup, &plan.target);
                    Err(e)
                }
            };
        }
        Install::Deb | Install::MacDisk | Install::Unknown => return Err(InstallError::Failed),
    }
    if let Err(e) = trial(plan) {
        let _ = remove_any(&plan.target);
        retry(|| fs::rename(&old, &plan.target)).map_err(disk)?;
        return Err(e);
    }
    let _ = remove_any(&old);
    Ok(())
}

fn old_path(target: &Path) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".old");
    target.with_file_name(name)
}

/// Replace `target` with `new`, keeping it as `old`. On failure `target` is what it was.
fn swap(new: &Path, target: &Path, old: &Path) -> Result<(), InstallError> {
    // First next to the target: a rename inside one folder is atomic, a copy between disks is not.
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(".new");
    let near = target.with_file_name(name);
    let result = (|| {
        remove_any(&near)?;
        copy_any(new, &near)?;
        remove_any(old)?;
        retry(|| fs::rename(target, old))?;
        retry(|| fs::rename(&near, target)).inspect_err(|_| {
            let _ = retry(|| fs::rename(old, target));
        })
    })();
    if result.is_err() {
        let _ = remove_any(&near);
    }
    result.map_err(disk)
}

fn copy_any(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        // Keeps the links and permissions of a Mac application.
        let status = Command::new("/usr/bin/ditto").arg(from).arg(to).status()?;
        return status.success().then_some(()).ok_or_else(|| io::Error::other("ditto failed"));
    }
    fs::copy(from, to)?;
    system::make_executable(to)?;
    File::open(to).and_then(|f| f.sync_all()).or_else(|e| if cfg!(windows) { Ok(()) } else { Err(e) })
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

fn restore_copy(backup: &Path, target: &Path) {
    let same = sha256_of(backup).ok().zip(sha256_of(target).ok()).is_some_and(|(a, b)| a == b);
    if !same && let Err(e) = retry(|| fs::copy(backup, target).map(|_| ())) {
        tracing::error!("could not restore the previous version: {e}");
    }
}

/// Arguments of the silent installer. `/UPDATE` keeps shortcuts and default apps as they are.
fn setup_args(all_users: bool) -> [&'static str; 3] {
    ["/S", "/UPDATE", if all_users { "/AllUsers" } else { "/CurrentUser" }]
}

fn run_setup(setup: &Path, all_users: bool, target: &Path, backup: &Path) -> Result<(), InstallError> {
    // The installer skips a file it cannot replace: wait until nothing holds the program.
    retry(|| File::options().write(true).open(target).map(|_| ())).or_else(|e| {
        // Without administrator rights the file is never writable, which says nothing about locks.
        if all_users { Ok(()) } else { Err(disk(e)) }
    })?;
    let args = setup_args(all_users);
    let code = if all_users {
        system::run_as_administrator(setup, &args.join(" ")).map_err(|_| InstallError::Denied)?
    } else {
        let mut command = Command::new(setup);
        // The installer asks Windows for "the highest rights available", which an installation in
        // the person's own folder does not need.
        command.args(args).env("__COMPAT_LAYER", "RunAsInvoker").stdin(Stdio::null());
        system::quiet(&mut command).status().map_err(disk)?.code().unwrap_or(1) as u32
    };
    let changed = sha256_of(target).map_err(disk)? != sha256_of(backup).map_err(disk)?;
    if code == 0 && changed { Ok(()) } else { Err(InstallError::Failed) }
}

fn open_browser(plan: &Plan) -> io::Result<Child> {
    let mut command = if plan.install == Install::MacApp {
        let mut open = Command::new("/usr/bin/open");
        open.arg("-n").arg(&plan.target);
        open
    } else {
        Command::new(&plan.target)
    };
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    system::detach(&mut command).spawn()
}

/// Open the new version and watch its first seconds.
fn trial(plan: &Plan) -> Result<(), InstallError> {
    let mut child = open_browser(plan).map_err(|_| InstallError::Broken)?;
    let deadline = Instant::now() + TRIAL;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => return if status.success() { Ok(()) } else { Err(InstallError::Broken) },
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break,
        }
    }
    Ok(())
}

// ----------------------------------------------------------------------
// The next start
// ----------------------------------------------------------------------

/// Why the last update did not work, once.
pub fn take_failure(data_dir: &Path) -> Option<InstallError> {
    let path = folder(data_dir).join(FAILURE_FILE);
    let error = serde_json::from_slice(&fs::read(&path).ok()?).ok();
    let _ = fs::remove_file(path);
    error
}

/// Whether an update left files behind (the helper cannot delete itself).
pub fn has_leftovers(data_dir: &Path) -> bool {
    folder(data_dir).is_dir()
}

pub fn remove_leftovers(data_dir: &Path) {
    if let Err(e) = fs::remove_dir_all(folder(data_dir)) {
        tracing::debug!("update files stay until the next start: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufReader;
    use std::net::TcpListener;
    use std::sync::Mutex;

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
                stream.write_all(&body[..body.len().min(most)]).unwrap();
            }
        });
        base
    }

    const FILE: &str = "gunwale-v1.0.0-beta.4-linux-x86_64";
    /// SHA-256 of "hello\n" (`echo hello | sha256sum`).
    const HELLO: &str = "5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03";

    fn fetch_from(base: &str, dir: &Path) -> (Result<Payload, InstallError>, Vec<Step>) {
        let steps = Mutex::new(Vec::new());
        let got = fetch(base, "1.0.0-beta.4", "-linux-x86_64", dir, &|step| steps.lock().unwrap().push(step));
        (got, steps.into_inner().unwrap())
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
        assert_eq!(fetch_from(&base, &dir).0.err(), Some(InstallError::Mismatch));
        assert!(!dir.join(FILE).exists());
    }

    #[test]
    fn a_download_that_stops_halfway_is_not_a_missing_connection() {
        let tmp = tempfile::tempdir().unwrap();
        let sums = format!("{HELLO}  {FILE}\n");
        let most = sums.len();
        let base = serve_part(vec![(SUMS_FILE, sums.into()), (FILE, vec![b'x'; 200_000])], 2, most);
        assert_eq!(fetch_from(&base, &tmp.path().join("update")).0.err(), Some(InstallError::Interrupted));
    }

    #[test]
    fn a_release_without_checksums_or_file_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("update");
        assert_eq!(fetch_from(&serve(vec![], 1), &dir).0.err(), Some(InstallError::NoFile));
        let only_sums = serve(vec![(SUMS_FILE, format!("{HELLO}  {FILE}\n").into())], 2);
        assert_eq!(fetch_from(&only_sums, &dir).0.err(), Some(InstallError::NoFile));
        let no_server = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert_eq!(fetch_from(&format!("http://{no_server}"), &dir).0.err(), Some(InstallError::Offline));
    }

    #[test]
    fn the_helper_is_only_the_helper_when_asked() {
        let args = |list: &[&str]| helper_plan(list.iter().map(OsString::from));
        assert_eq!(args(&[APPLY_ARG, "/a/plan.json"]), Some(PathBuf::from("/a/plan.json")));
        assert_eq!(args(&[APPLY_ARG]), None);
        assert_eq!(args(&["https://a.test", APPLY_ARG, "x"]), None);
        assert_eq!(args(&[]), None);
    }

    #[test]
    fn the_silent_installer_keeps_who_it_was_installed_for() {
        assert_eq!(setup_args(false), ["/S", "/UPDATE", "/CurrentUser"]);
        assert_eq!(setup_args(true), ["/S", "/UPDATE", "/AllUsers"]);
    }

    #[test]
    fn failures_are_told_once() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(take_failure(tmp.path()), None);
        fs::create_dir(folder(tmp.path())).unwrap();
        write_json(&folder(tmp.path()).join(FAILURE_FILE), &InstallError::Broken).unwrap();
        assert!(has_leftovers(tmp.path()));
        assert_eq!(take_failure(tmp.path()), Some(InstallError::Broken));
        assert_eq!(take_failure(tmp.path()), None);
        remove_leftovers(tmp.path());
        assert!(!has_leftovers(tmp.path()));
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
            };
            (tmp, plan, dir)
        }

        fn is_old(plan: &Plan) -> bool {
            fs::read_to_string(&plan.target).unwrap().contains("# old")
        }

        #[test]
        fn the_new_version_replaces_the_old_one() {
            let (tmp, plan, dir) = installed("touch \"$0.ran\"; exit 0");
            apply(&plan, &dir).unwrap();
            assert!(!is_old(&plan));
            assert!(tmp.path().join("app.ran").exists(), "it was opened");
            assert!(!tmp.path().join("app.old").exists() && !tmp.path().join("app.new").exists());
        }

        #[test]
        fn a_version_that_crashes_is_rolled_back() {
            let (tmp, plan, dir) = installed("exit 3");
            assert_eq!(apply(&plan, &dir), Err(InstallError::Broken));
            assert!(is_old(&plan));
            assert!(!tmp.path().join("app.old").exists());
        }

        #[test]
        fn a_file_changed_after_the_check_is_not_installed() {
            let (_tmp, plan, dir) = installed("exit 0");
            script(plan.payload.as_ref().unwrap(), "exit 0 # changed");
            assert_eq!(apply(&plan, &dir), Err(InstallError::Mismatch));
            assert!(is_old(&plan));
        }

        #[test]
        fn a_folder_that_cannot_change_keeps_the_old_version() {
            let (tmp, mut plan, dir) = installed("exit 0");
            plan.target = tmp.path().join("missing/app");
            assert_eq!(apply(&plan, &dir), Err(InstallError::Disk));
        }

        #[test]
        fn only_the_expected_version_is_ready() {
            let tmp = tempfile::tempdir().unwrap();
            let program = tmp.path().join("new");
            script(&program, "echo App 2.0.0");
            assert_eq!(probe(&program, "2.0.0"), Ok(()));
            assert_eq!(probe(&program, "2.0.1"), Err(InstallError::Broken));
            script(&program, "echo App 2.0.0; exit 1");
            assert_eq!(probe(&program, "2.0.0"), Err(InstallError::Broken));
            fs::write(&program, "for another processor").unwrap();
            assert_eq!(probe(&program, "2.0.0"), Err(InstallError::Broken));
        }
    }
}
