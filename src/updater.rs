//! Minimalist, privacy-respecting update checker with zero background daemon.
//!
//! * Never holds the start: the first check comes after the window is drawn.
//! * With [`UpdatePrefs::auto_install`] (the default) one check at every start, and one every
//!   24 hours (`CHECK_INTERVAL_SECS`) in windows that stay open for days. Without it, one every
//!   24 hours at most. [`UpdatePrefs::auto_check`] turns all of it off. A check that failed (no
//!   network) is tried again after `RETRY_SECS`.
//! * Uses `If-None-Match` (`ETag`) so unchanged checks return `304 Not Modified`
//!   with zero body bytes transferred.
//! * Supports [`UpdateChannel::Stable`] (with automatic fallback from
//!   `/releases/latest` to `/releases?per_page=10` on HTTP `404`) and
//!   [`UpdateChannel::Beta`] (evaluating pre-releases via `/releases?per_page=10`).
//! * Only finds releases. Downloading and installing one lives in `update_install.rs`, and when it
//!   may happen without a click in `app/updates.rs`.

use std::cmp::Ordering;
use std::fmt;
use std::io::ErrorKind;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use url::Url;

use crate::release_notes::{self, Notes};

/// Minimum interval between automatic update checks (24 hours).
pub const CHECK_INTERVAL_SECS: i64 = 24 * 3600;

/// Delay after launch before an automatic check may fire so cold start is untouched.
pub const STARTUP_DELAY_SECS: u64 = 10;

/// The same when updates install themselves: the window is there, and few have started to use it.
pub const AUTO_INSTALL_DELAY_SECS: u64 = 2;

/// Wait after an automatic check that failed.
pub const RETRY_SECS: u64 = 3600;

/// Upper bound on GitHub Releases API response size. The 10 releases it brings have notes in every
/// language and every file: 30 to 40 KB each. Past this limit no update is ever found again.
const MAX_RESPONSE_BYTES: u64 = 4 * 1024 * 1024;

/// GitHub REST API version header value.
const GITHUB_API_VERSION: &str = "2022-11-28";

/// Release channel followed by the update checker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UpdateChannel {
    Stable,
    Beta,
}

impl UpdateChannel {
    /// Default channel for a given SemVer string: pre-release builds (`-beta`,
    /// `-rc`, etc.) follow [`Self::Beta`]; stable builds follow [`Self::Stable`].
    pub fn default_for_version(ver: &str) -> Self {
        if ver.contains('-') { Self::Beta } else { Self::Stable }
    }
}

impl Default for UpdateChannel {
    fn default() -> Self {
        Self::default_for_version(crate::branding::APP_VERSION)
    }
}

/// Structured category for update-check failures so the UI can show actionable messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateErrorKind {
    Offline,
    RateLimited,
    Timeout,
    HttpStatus(u16),
    InvalidResponse,
}

/// Classify a raw updater error string into a structured [`UpdateErrorKind`].
pub fn classify_error(err: &str) -> UpdateErrorKind {
    let lower = err.to_ascii_lowercase();

    if lower.contains("timeout") || lower.contains("timed out") || lower.contains("deadline") {
        return UpdateErrorKind::Timeout;
    }

    if lower.contains("rate limit")
        || lower.contains("ratelimit")
        || lower.contains("too many requests")
        || lower.contains("http 429")
        || lower.contains("status 429")
    {
        return UpdateErrorKind::RateLimited;
    }

    if let Some(code) = extract_http_status(&lower) {
        if code == 403 || code == 429 {
            return UpdateErrorKind::RateLimited;
        }
        return UpdateErrorKind::HttpStatus(code);
    }

    if lower.contains("offline")
        || lower.contains("host not found")
        || lower.contains("no such host")
        || lower.contains("dns")
        || lower.contains("failed to lookup")
        || lower.contains("could not resolve")
        || lower.contains("name or service not known")
        || lower.contains("network is unreachable")
        || lower.contains("host unreachable")
        || lower.contains("connection failed")
        || lower.contains("connection refused")
        || lower.contains("connection reset")
        || lower.contains("connection aborted")
        || lower.contains("not connected")
        || lower.contains("network io error")
    {
        return UpdateErrorKind::Offline;
    }

    UpdateErrorKind::InvalidResponse
}

fn extract_http_status(lower: &str) -> Option<u16> {
    for marker in ["http status ", "status ", "http "] {
        let mut search = lower;
        while let Some(idx) = search.find(marker) {
            let after = &search[idx + marker.len()..];
            let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.len() == 3
                && let Ok(code) = digits.parse::<u16>()
                && (100..=599).contains(&code)
            {
                return Some(code);
            }
            search = after;
        }
    }
    None
}

/// Map an [`UpdateErrorKind`] to its locale string key.
pub fn error_i18n_key(kind: UpdateErrorKind) -> &'static str {
    match kind {
        UpdateErrorKind::Offline => "settings.about.updateErrOffline",
        UpdateErrorKind::RateLimited => "settings.about.updateErrRateLimit",
        UpdateErrorKind::Timeout => "settings.about.updateErrTimeout",
        UpdateErrorKind::HttpStatus(_) => "settings.about.updateErrServer",
        UpdateErrorKind::InvalidResponse => "settings.about.updateError",
    }
}

/// Semantic version (`major.minor.patch[-pre]`) with SemVer 2.0.0 ordering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Option<String>,
}

impl SemVer {
    /// Parse `X.Y.Z` or `X.Y.Z-pre` (tolerating a leading `v` or `V` and
    /// ignoring optional `+build` metadata).
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let s = s.strip_prefix('v').or_else(|| s.strip_prefix('V')).unwrap_or(s);
        let without_build = s.split_once('+').map_or(s, |(before, _)| before);
        let (core, pre) = match without_build.split_once('-') {
            Some((c, p)) => {
                if p.is_empty()
                    || p.split('.')
                        .any(|part| part.is_empty() || !part.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-'))
                {
                    return None;
                }
                (c, Some(p.to_string()))
            }
            None => (without_build, None),
        };

        let mut parts = core.split('.');
        let major = parse_num_part(parts.next()?)?;
        let minor = parse_num_part(parts.next()?)?;
        let patch = parse_num_part(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self { major, minor, patch, pre })
    }
}

fn parse_num_part(part: &str) -> Option<u64> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse::<u64>().ok()
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.pre {
            Some(pre) => write!(f, "{}.{}.{}-{pre}", self.major, self.minor, self.patch),
            None => write!(f, "{}.{}.{}", self.major, self.minor, self.patch),
        }
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| compare_prerelease(self.pre.as_deref(), other.pre.as_deref()))
    }
}

fn compare_prerelease(a: Option<&str>, b: Option<&str>) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater, // 1.0.0 > 1.0.0-rc.1
        (Some(_), None) => Ordering::Less,
        (Some(pa), Some(pb)) => {
            let mut ia = pa.split('.');
            let mut ib = pb.split('.');
            loop {
                match (ia.next(), ib.next()) {
                    (None, None) => return Ordering::Equal,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(sa), Some(sb)) => {
                        let na = parse_num_part(sa);
                        let nb = parse_num_part(sb);
                        let ord = match (na, nb) {
                            (Some(x), Some(y)) => x.cmp(&y),
                            (Some(_), None) => Ordering::Less,
                            (None, Some(_)) => Ordering::Greater,
                            (None, None) => sa.cmp(sb),
                        };
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                }
            }
        }
    }
}

/// Returns `true` iff both inputs are valid SemVer strings and `candidate > current`.
pub fn is_newer(current: &str, candidate: &str) -> bool {
    match (SemVer::parse(current), SemVer::parse(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

/// Persisted update checker preferences and ETag cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UpdatePrefs {
    pub auto_check: bool,
    pub last_checked: i64,
    pub etag: String,
    pub skipped_version: String,
    /// Download a new version and install it without a click, soon after the browser opens.
    pub auto_install: bool,
    /// The version that could not be installed, and why. No version up to this one is installed
    /// again by itself: only a newer one, or a click.
    pub last_failed_auto_update_version: String,
    pub last_failed_auto_update_reason: String,
    pub cached_latest: Option<UpdateInfo>,
    #[serde(default)]
    pub channel: UpdateChannel,
    /// The person picked the channel. Otherwise it follows the installed version, so a
    /// pre-release never looks for updates in a channel that has none.
    pub channel_chosen: bool,
    /// Version that made the last check: its `etag` says nothing to another version. Empty in a
    /// file from before this was written down, unlike the default.
    #[serde(default)]
    pub checked_by: String,
}

impl UpdatePrefs {
    /// Repair what an older version (or another channel) left in the file.
    pub fn sanitize(&mut self, current_version: &str) {
        if !self.channel_chosen {
            self.channel = UpdateChannel::default_for_version(current_version);
        }
        if self.checked_by != current_version {
            self.checked_by = current_version.to_string();
            self.forget_check();
        }
        // A later version is installed: the failure is history.
        if !is_newer(current_version, &self.last_failed_auto_update_version) {
            self.forget_failure();
        }
    }

    /// Whether this copy updates itself. Without the checks there is nothing to install.
    pub fn is_automatic(&self) -> bool {
        self.auto_check && self.auto_install
    }

    pub fn remember_failure(&mut self, version: &str, reason: String) {
        self.last_failed_auto_update_version = version.to_string();
        self.last_failed_auto_update_reason = reason;
    }

    pub fn forget_failure(&mut self) {
        self.last_failed_auto_update_version.clear();
        self.last_failed_auto_update_reason.clear();
    }

    /// The next check asks GitHub for the whole answer again.
    pub fn forget_check(&mut self) {
        self.last_checked = 0;
        self.etag.clear();
        self.cached_latest = None;
    }

    /// The settings pages send back the whole configuration, as it was when they opened. What the
    /// checks wrote since then stays; only the choices on the page change.
    pub fn accept_choices(&self, from_page: &Self) -> Self {
        let mut next = Self { auto_check: from_page.auto_check, auto_install: from_page.auto_install, ..self.clone() };
        if from_page.channel != self.channel {
            next.choose_channel(from_page.channel);
            // Back to the defaults: follow the version again.
            next.channel_chosen = from_page.channel_chosen || from_page.channel != UpdateChannel::default();
        }
        next
    }

    pub fn choose_channel(&mut self, channel: UpdateChannel) {
        self.channel = channel;
        self.channel_chosen = true;
        self.forget_check();
    }
}

impl Default for UpdatePrefs {
    fn default() -> Self {
        Self {
            auto_check: true,
            last_checked: 0,
            etag: String::new(),
            skipped_version: String::new(),
            auto_install: true,
            last_failed_auto_update_version: String::new(),
            last_failed_auto_update_reason: String::new(),
            cached_latest: None,
            channel: UpdateChannel::default_for_version(crate::branding::APP_VERSION),
            channel_chosen: false,
            checked_by: crate::branding::APP_VERSION.to_string(),
        }
    }
}

/// Metadata about an available release.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    /// Git tag, part of the addresses of the files.
    pub tag: String,
    pub release_url: String,
    #[serde(flatten)]
    pub notes: Notes,
    pub published_at: String,
}

impl UpdateInfo {
    /// "Gunwale 1.0-b4 — Keel". The code name belongs to a line of versions (`major.minor`).
    pub fn display_name(&self) -> String {
        let name = format!("{} {}", crate::branding::APP_NAME, crate::branding::format_display_version(&self.version));
        let same_line = SemVer::parse(&self.version)
            .zip(SemVer::parse(crate::branding::APP_VERSION))
            .is_some_and(|(a, b)| (a.major, a.minor) == (b.major, b.minor));
        if same_line { format!("{name} — {}", crate::branding::CODENAME) } else { name }
    }
}

/// Outcome of a single update check request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOutcome {
    UpdateAvailable { info: UpdateInfo, etag: Option<String> },
    UpToDate { etag: Option<String> },
    NotModified,
    Error(String),
}

/// Seconds until the next automatic check, or `None` when they are off.
///
/// A date in the future (the clock was wrong) counts as never.
pub fn next_auto_check(prefs: &UpdatePrefs, now_secs: i64) -> Option<u64> {
    if !prefs.auto_check {
        return None;
    }
    let since = now_secs.saturating_sub(prefs.last_checked);
    Some(if since < 0 { 0 } else { u64::try_from(CHECK_INTERVAL_SECS - since).unwrap_or(0) })
}

/// When a window that looks for updates plans its first check: at the start, and again when the
/// person turns automatic updates on. `None`: they are off, nothing is planned.
pub fn first_check(prefs: &UpdatePrefs, now_secs: i64) -> Option<u64> {
    if prefs.is_automatic() {
        // At every start, not once a day. Nothing new costs one short answer (304).
        Some(AUTO_INSTALL_DELAY_SECS)
    } else {
        next_auto_check(prefs, now_secs).map(|secs| secs.max(STARTUP_DELAY_SECS))
    }
}

/// Whether a check may go out now. One that nobody asked for only while automatic checks are on.
pub fn may_check(prefs: &UpdatePrefs, manual: bool) -> bool {
    manual || prefs.auto_check
}

/// Whether `version` can be installed without a click: automatic updates are on, it was not skipped,
/// and it is newer than the last one that failed.
pub fn may_install_itself(prefs: &UpdatePrefs, current_version: &str, version: &str) -> bool {
    let failed = &prefs.last_failed_auto_update_version;
    let info = UpdateInfo { version: version.to_string(), ..UpdateInfo::default() };
    prefs.is_automatic()
        && is_visible_update(prefs, current_version, &info)
        && (failed.is_empty() || is_newer(failed, version))
}

/// Whether `info` should be presented as an available update to the user.
pub fn is_visible_update(prefs: &UpdatePrefs, current_version: &str, info: &UpdateInfo) -> bool {
    if !is_newer(current_version, &info.version) {
        return false;
    }
    if prefs.skipped_version == info.version {
        return false;
    }
    if !prefs.skipped_version.is_empty()
        && let (Some(skipped), Some(cand)) = (SemVer::parse(&prefs.skipped_version), SemVer::parse(&info.version))
        && skipped == cand
    {
        return false;
    }
    true
}

#[derive(Deserialize)]
struct GithubRelease {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

/// A page of a release of this repository, and of no other on the same site. Compared after the address was
/// read (`..` and a port are gone or seen by then); GitHub doesn't tell capital letters apart.
fn is_release_page(url: &str) -> bool {
    let ours = format!("{}/releases/", crate::branding::REPOSITORY_URL);
    let Ok(url) = Url::parse(url) else { return false };
    url.as_str().get(..ours.len()).is_some_and(|start| start.eq_ignore_ascii_case(&ours))
}

fn release_to_info(release: &GithubRelease, parsed_ver: &SemVer) -> UpdateInfo {
    UpdateInfo {
        version: parsed_ver.to_string(),
        release_url: release.html_url.trim().to_string(),
        tag: release.tag_name.trim().to_string(),
        notes: release.body.as_deref().map(release_notes::read).unwrap_or_default(),
        published_at: release.published_at.as_deref().unwrap_or_default().trim().to_string(),
    }
}

/// Parse a GitHub `/releases/latest` JSON payload and compare it against
/// `current_version`.
pub fn parse_github_release(json: &str, current_version: &str, etag: Option<String>) -> UpdateOutcome {
    let release: GithubRelease = match serde_json::from_str(json) {
        Ok(r) => r,
        Err(e) => return UpdateOutcome::Error(format!("invalid release JSON: {e}")),
    };
    if release.draft {
        return UpdateOutcome::UpToDate { etag };
    }
    let Some(parsed_ver) = SemVer::parse(&release.tag_name) else {
        return UpdateOutcome::Error(format!("invalid release version: {:?}", release.tag_name));
    };
    let release_url = release.html_url.trim();
    if !is_release_page(release_url) {
        return UpdateOutcome::Error("the release isn't one of this repository".to_string());
    }
    let info = release_to_info(&release, &parsed_ver);
    if !is_newer(current_version, &info.version) {
        return UpdateOutcome::UpToDate { etag };
    }
    UpdateOutcome::UpdateAvailable { info, etag }
}

/// Parse a GitHub `/releases?per_page=10` JSON array, filtering by `channel`,
/// selecting the highest eligible SemVer release, and comparing against
/// `current_version`.
pub fn parse_github_releases_list(
    json: &str,
    current_version: &str,
    channel: UpdateChannel,
    etag: Option<String>,
) -> UpdateOutcome {
    let releases: Vec<GithubRelease> = match serde_json::from_str(json) {
        Ok(list) => list,
        Err(e) => return UpdateOutcome::Error(format!("invalid releases list JSON: {e}")),
    };

    let mut best: Option<(SemVer, &GithubRelease)> = None;
    for release in &releases {
        if release.draft {
            continue;
        }
        let Some(ver) = SemVer::parse(&release.tag_name) else {
            continue;
        };
        if channel == UpdateChannel::Stable && (release.prerelease || ver.pre.is_some()) {
            continue;
        }
        if !is_release_page(release.html_url.trim()) {
            continue;
        }
        if best.as_ref().is_none_or(|(best_ver, _)| ver > *best_ver) {
            best = Some((ver, release));
        }
    }

    let Some((best_ver, best_release)) = best else {
        return UpdateOutcome::UpToDate { etag };
    };
    let info = release_to_info(best_release, &best_ver);
    if !is_newer(current_version, &info.version) {
        return UpdateOutcome::UpToDate { etag };
    }
    UpdateOutcome::UpdateAvailable { info, etag }
}

type AgentConfig = ureq::config::ConfigBuilder<ureq::typestate::AgentScope>;

/// Everything about an update comes over HTTPS, redirects too. Who can publish a release can still publish a
/// program: a signature made offline is planned, see "Signed updates" in design.md.
fn agent_config(current_version: &str) -> AgentConfig {
    let user_agent = format!("{}/{current_version} (+{})", crate::branding::APP_NAME, crate::branding::REPOSITORY_URL);
    ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .https_only(test_server().is_none() && !cfg!(test))
        .max_redirects(4)
        .http_status_as_error(false)
        .user_agent(user_agent)
}

fn build_agent(current_version: &str) -> ureq::Agent {
    let config = agent_config(current_version)
        .timeout_global(Some(Duration::from_secs(10)))
        .timeout_connect(Some(Duration::from_secs(5)))
        .build();
    crate::outside::agent(config)
}

/// For the files of a release: they take minutes on a slow line.
pub(crate) fn download_agent() -> ureq::Agent {
    let config = agent_config(crate::branding::APP_VERSION)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(30 * 60)))
        .build();
    crate::outside::agent(config)
}

/// `MB_UPDATE_SERVER=http://127.0.0.1:…` replaces GitHub in debug builds, to try a whole update.
fn test_server() -> Option<String> {
    if cfg!(debug_assertions) { std::env::var("MB_UPDATE_SERVER").ok() } else { None }
}

/// Where the files of the release `tag` are.
pub(crate) fn download_base(tag: &str) -> Option<String> {
    let safe = !tag.is_empty()
        && !tag.contains("..")
        && tag.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'));
    let site = test_server().unwrap_or_else(|| crate::branding::REPOSITORY_URL.to_string());
    safe.then(|| format!("{site}/releases/download/{tag}"))
}

pub(crate) fn format_transport_error(err: ureq::Error) -> String {
    match err {
        ureq::Error::Timeout(t) => format!("request timed out: {t:?}"),
        ureq::Error::HostNotFound => "offline: host not found".to_string(),
        ureq::Error::ConnectionFailed => "offline: connection failed".to_string(),
        ureq::Error::Io(ref io_err) if io_err.kind() == ErrorKind::TimedOut => {
            format!("request timed out: {io_err}")
        }
        ureq::Error::Io(ref io_err) => format!("network io error: {io_err}"),
        other => format!("request failed: {other}"),
    }
}

enum FetchResult {
    Ok { body: String, etag: Option<String> },
    NotModified,
    NotFound,
    Error(String),
}

fn fetch_json(agent: &ureq::Agent, endpoint: &str, etag: &str) -> FetchResult {
    let mut req = agent
        .get(endpoint)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", GITHUB_API_VERSION);
    if !etag.is_empty() {
        req = req.header("If-None-Match", etag);
    }

    let mut res = match req.call() {
        Ok(r) => r,
        Err(e) => return FetchResult::Error(format_transport_error(e)),
    };

    let status = res.status().as_u16();
    if status == 304 {
        return FetchResult::NotModified;
    }
    if status == 404 {
        return FetchResult::NotFound;
    }
    if status == 429 {
        return FetchResult::Error("rate limit exceeded (HTTP 429)".to_string());
    }
    if status == 403 {
        let remaining_zero = res
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim() == "0");
        if remaining_zero {
            return FetchResult::Error("rate limit exceeded (HTTP 403)".to_string());
        }
        return FetchResult::Error("unexpected HTTP status 403".to_string());
    }
    if status != 200 {
        return FetchResult::Error(format!("unexpected HTTP status {status}"));
    }

    let new_etag =
        res.headers().get("etag").and_then(|v| v.to_str().ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());

    let bytes = match res.body_mut().with_config().limit(MAX_RESPONSE_BYTES).read_to_vec() {
        Ok(b) => b,
        Err(e) => return FetchResult::Error(format!("failed to read release body: {e}")),
    };
    let body = match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => return FetchResult::Error(format!("release body is not UTF-8: {e}")),
    };

    FetchResult::Ok { body, etag: new_etag }
}

/// Perform a blocking update check against a single `/releases/latest` endpoint.
///
/// Uses the operating system's native TLS stack, a 10 s global timeout, a
/// 512 KB body limit, and conditional `If-None-Match` requests.
pub fn check_endpoint_blocking(endpoint: &str, current_version: &str, etag: &str) -> UpdateOutcome {
    let agent = build_agent(current_version);
    match fetch_json(&agent, endpoint, etag) {
        FetchResult::Ok { body, etag } => parse_github_release(&body, current_version, etag),
        FetchResult::NotModified => UpdateOutcome::NotModified,
        FetchResult::NotFound => UpdateOutcome::Error("unexpected HTTP status 404".to_string()),
        FetchResult::Error(msg) => UpdateOutcome::Error(msg),
    }
}

/// Perform a blocking update check using both the `/releases/latest` and
/// `/releases?per_page=10` endpoints according to `channel`.
///
/// * [`UpdateChannel::Beta`] queries `list_endpoint` directly so pre-releases
///   are considered.
/// * [`UpdateChannel::Stable`] queries `latest_endpoint` first and automatically
///   falls back to `list_endpoint` on HTTP `404` (which GitHub returns when a
///   repository only has pre-releases).
pub fn check_endpoints_blocking(
    latest_endpoint: &str,
    list_endpoint: &str,
    current_version: &str,
    etag: &str,
    channel: UpdateChannel,
) -> UpdateOutcome {
    let agent = build_agent(current_version);

    match channel {
        UpdateChannel::Beta => match fetch_json(&agent, list_endpoint, etag) {
            FetchResult::Ok { body, etag } => parse_github_releases_list(&body, current_version, channel, etag),
            FetchResult::NotModified => UpdateOutcome::NotModified,
            FetchResult::NotFound => UpdateOutcome::Error("unexpected HTTP status 404".to_string()),
            FetchResult::Error(msg) => UpdateOutcome::Error(msg),
        },
        UpdateChannel::Stable => match fetch_json(&agent, latest_endpoint, etag) {
            FetchResult::Ok { body, etag } => parse_github_release(&body, current_version, etag),
            FetchResult::NotModified => UpdateOutcome::NotModified,
            FetchResult::NotFound => match fetch_json(&agent, list_endpoint, etag) {
                FetchResult::Ok { body, etag } => {
                    parse_github_releases_list(&body, current_version, UpdateChannel::Stable, etag)
                }
                FetchResult::NotModified => UpdateOutcome::NotModified,
                FetchResult::NotFound => UpdateOutcome::Error("unexpected HTTP status 404".to_string()),
                FetchResult::Error(msg) => UpdateOutcome::Error(msg),
            },
            FetchResult::Error(msg) => UpdateOutcome::Error(msg),
        },
    }
}

/// Perform a blocking update check against GitHub Releases for `channel`.
pub fn check_now_for_channel(current_version: &str, etag: &str, channel: UpdateChannel) -> UpdateOutcome {
    let (latest, list) = match test_server() {
        Some(site) => (format!("{site}/releases/latest"), format!("{site}/releases?per_page=10")),
        None => (crate::branding::releases_api_url(), crate::branding::releases_list_api_url()),
    };
    check_endpoints_blocking(&latest, &list, current_version, etag, channel)
}

/// Perform a blocking update check using the default channel for `current_version`.
pub fn check_now_blocking(current_version: &str, etag: &str) -> UpdateOutcome {
    let channel = UpdateChannel::default_for_version(current_version);
    check_now_for_channel(current_version, etag, channel)
}

/// Spawn a single disposable thread named `"updater"` that checks for updates
/// once on `channel`, invokes `on_done`, and exits immediately.
pub fn spawn_check_channel(
    current_version: String,
    etag: String,
    channel: UpdateChannel,
    on_done: impl FnOnce(UpdateOutcome) + Send + 'static,
) {
    let spawned = std::thread::Builder::new().name("updater".into()).spawn(move || {
        let outcome = check_now_for_channel(&current_version, &etag, channel);
        on_done(outcome);
    });
    if let Err(e) = spawned {
        tracing::warn!("could not start the updater thread: {e}");
    }
}

/// Spawn a single disposable thread named `"updater"` that checks for updates
/// once (using the default channel for `current_version`), invokes `on_done`,
/// and exits immediately.
pub fn spawn_check(current_version: String, etag: String, on_done: impl FnOnce(UpdateOutcome) + Send + 'static) {
    let channel = UpdateChannel::default_for_version(&current_version);
    spawn_check_channel(current_version, etag, channel, on_done);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    #[test]
    fn updates_install_themselves_unless_told_otherwise() {
        // New profiles, and files of versions that did not know the setting.
        let old: UpdatePrefs = serde_json::from_str(r#"{"autoCheck":true,"skippedVersion":""}"#).unwrap();
        for prefs in [UpdatePrefs::default(), old] {
            assert!(prefs.auto_install && prefs.is_automatic());
            assert!(may_install_itself(&prefs, "1.0.0-beta.6", "1.0.0-beta.7"));
            assert!(!may_install_itself(&prefs, "1.0.0-beta.6", "1.0.0-beta.6"));
        }
        let page = UpdatePrefs { auto_install: false, ..UpdatePrefs::default() };
        assert!(!UpdatePrefs::default().accept_choices(&page).auto_install, "the switch is a choice of the page");
        let no_checks = UpdatePrefs { auto_check: false, ..UpdatePrefs::default() };
        assert!(!may_install_itself(&no_checks, "1.0.0", "1.0.1"));
        let skipped = UpdatePrefs { skipped_version: "1.0.1".into(), ..UpdatePrefs::default() };
        assert!(!may_install_itself(&skipped, "1.0.0", "1.0.1") && may_install_itself(&skipped, "1.0.0", "1.0.2"));
    }

    #[test]
    fn a_version_that_failed_is_not_tried_again_by_itself() {
        let mut prefs = UpdatePrefs::default();
        prefs.remember_failure("1.0.0-beta.7", "helper-225".into());
        let saved = serde_json::to_string(&prefs).unwrap();
        assert!(saved.contains(r#""lastFailedAutoUpdateVersion":"1.0.0-beta.7""#), "{saved}");
        let mut prefs: UpdatePrefs = serde_json::from_str(&saved).unwrap();
        prefs.sanitize("1.0.0-beta.6");
        assert!(!may_install_itself(&prefs, "1.0.0-beta.6", "1.0.0-beta.7"));
        // A person still sees it, and the next version is another matter.
        let info = UpdateInfo { version: "1.0.0-beta.7".into(), ..UpdateInfo::default() };
        assert!(is_visible_update(&prefs, "1.0.0-beta.6", &info));
        assert!(may_install_itself(&prefs, "1.0.0-beta.6", "1.0.0-beta.8"));
        assert!(may_install_itself(&prefs, "1.0.0-beta.6", "1.0.0"));
        // It was installed after all.
        prefs.sanitize("1.0.0-beta.7");
        assert_eq!(prefs.last_failed_auto_update_version, "");
    }

    #[test]
    fn semver_parsing_and_ordering() {
        assert_eq!(SemVer::parse("v0.2.0"), Some(SemVer { major: 0, minor: 2, patch: 0, pre: None }));
        assert_eq!(
            SemVer::parse("V1.2.3-rc.1"),
            Some(SemVer { major: 1, minor: 2, patch: 3, pre: Some("rc.1".into()) })
        );
        assert_eq!(SemVer::parse("1.0.0+build.42"), Some(SemVer { major: 1, minor: 0, patch: 0, pre: None }));

        assert!(is_newer("0.1.0", "v0.2.0"));
        assert!(is_newer("0.2.0", "0.10.0"));
        assert!(is_newer("1.0.0-beta", "1.0.0-beta.2"));
        assert!(is_newer("1.0.0-beta.2", "1.0.0"));
        assert!(is_newer("1.0.0-beta", "1.0.0"));
        assert!(is_newer("1.0.0-beta.1", "1.0.0"));
        assert!(is_newer("1.0.0-rc.2", "1.0.0-rc.10"));
        assert!(!is_newer("1.0.0-beta.2", "1.0.0-beta"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("1.0.0", "1.0.0-rc.1"));
        assert!(!is_newer("0.2.0", "0.1.9"));

        let v_beta = SemVer::parse("1.0.0-beta").unwrap();
        let v_beta2 = SemVer::parse("1.0.0-beta.2").unwrap();
        let v_final = SemVer::parse("1.0.0").unwrap();
        assert!(v_beta < v_beta2);
        assert!(v_beta2 < v_final);

        for bad in ["", "v", "1.0", "1.0.0.0", "1.a.0", "1.0.0-", "1.0.0-a..b", "not-a-version"] {
            assert!(SemVer::parse(bad).is_none(), "{bad:?} should be rejected");
            assert!(!is_newer("0.1.0", bad));
        }
    }

    #[test]
    fn update_channel_defaults_and_serde() {
        assert_eq!(UpdateChannel::default_for_version("1.0.0-beta"), UpdateChannel::Beta);
        assert_eq!(UpdateChannel::default_for_version("1.0.0-beta.2"), UpdateChannel::Beta);
        assert_eq!(UpdateChannel::default_for_version("1.0.0"), UpdateChannel::Stable);

        assert_eq!(serde_json::to_string(&UpdateChannel::Stable).unwrap(), "\"stable\"");
        assert_eq!(serde_json::to_string(&UpdateChannel::Beta).unwrap(), "\"beta\"");

        // Backward compatibility: old JSON without `channel` deserializes cleanly.
        let legacy: UpdatePrefs = serde_json::from_str(r#"{"autoCheck":false,"etag":"x"}"#).unwrap();
        assert!(!legacy.auto_check);
        assert_eq!(legacy.etag, "x");
        assert_eq!(legacy.channel, UpdateChannel::default_for_version(crate::branding::APP_VERSION));
    }

    #[test]
    fn with_automatic_updates_off_nothing_is_planned_and_nothing_goes_out() {
        const NOW: i64 = 1_700_000_000;
        let off = UpdatePrefs { auto_check: false, last_checked: 0, ..UpdatePrefs::default() };
        // At the start, and whenever a window plans the next one.
        assert_eq!(first_check(&off, NOW), None);
        assert_eq!(next_auto_check(&off, NOW), None);
        assert!(!may_check(&off, false), "not even one that was planned before");
        assert!(may_check(&off, true), "Check now works");
        // On again, without a restart of the browser: it looks as at a start, however lately it did.
        let on = UpdatePrefs { auto_check: true, last_checked: NOW, ..off.clone() };
        assert_eq!(first_check(&on, NOW), Some(AUTO_INSTALL_DELAY_SECS));
        assert!(may_check(&on, false));
        // Looking without installing keeps to once a day.
        let tells = UpdatePrefs { auto_install: false, ..on };
        assert_eq!(first_check(&tells, NOW), Some(CHECK_INTERVAL_SECS as u64));
    }

    #[test]
    fn the_choice_stays_through_a_save_a_new_version_and_a_check_by_hand() {
        const NOW: i64 = 1_700_000_000;
        // As an older version wrote it: the same two names.
        let mut saved: UpdatePrefs =
            serde_json::from_str(r#"{"autoCheck":false,"autoInstall":true,"checkedBy":"1.0.0-beta.7"}"#).unwrap();
        saved.sanitize("1.0.0-beta.9");
        assert!(!saved.auto_check && saved.auto_install, "neither turned around nor lost");
        // A check by hand, another channel, a newer version installed: none turns it on.
        saved.choose_channel(UpdateChannel::Stable);
        saved.last_checked = NOW;
        saved.sanitize("1.0.0");
        let again: UpdatePrefs = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();
        assert!(!again.auto_check);
        assert!(!again.is_automatic() && first_check(&again, NOW).is_none());
        let tells: UpdatePrefs = serde_json::from_str(r#"{"autoInstall":false}"#).unwrap();
        assert!(tells.auto_check && !tells.auto_install);
    }

    #[test]
    fn automatic_checks_run_once_a_day() {
        const NOW: i64 = 1_700_000_000;
        let day = CHECK_INTERVAL_SECS;
        let checked = |last_checked| UpdatePrefs { last_checked, ..Default::default() };
        assert_eq!(next_auto_check(&checked(0), NOW), Some(0), "never checked");
        assert_eq!(next_auto_check(&checked(NOW), NOW), Some(day as u64), "just checked: the next is planned");
        assert_eq!(next_auto_check(&checked(NOW - day + 60), NOW), Some(60));
        assert_eq!(next_auto_check(&checked(NOW - 9 * day), NOW), Some(0));
        assert_eq!(next_auto_check(&checked(NOW + 9 * day), NOW), Some(0), "the clock was wrong");
        let off = UpdatePrefs { auto_check: false, ..Default::default() };
        assert_eq!(next_auto_check(&off, NOW), None);
    }

    #[test]
    fn the_channel_follows_the_version_until_the_person_picks_one() {
        // What 1.0-b3 left behind: a pre-release looking only for stable versions.
        let mut prefs: UpdatePrefs = serde_json::from_str(
            r#"{"autoCheck":true,"lastChecked":5,"etag":"x","channel":"stable",
                "cachedLatest":{"version":"1.0.0-beta.3","notes":"**raw**","releaseUrl":"https://github.com/a"}}"#,
        )
        .unwrap();
        prefs.sanitize("1.0.0-beta.4");
        assert_eq!(prefs.channel, UpdateChannel::Beta);
        assert_eq!((prefs.last_checked, prefs.etag.as_str(), &prefs.cached_latest), (0, "", &None), "asks again");

        prefs.last_checked = 7;
        prefs.etag = "y".into();
        prefs.sanitize("1.0.0-beta.4");
        assert_eq!((prefs.last_checked, prefs.etag.as_str()), (7, "y"), "same version: nothing to forget");
        prefs.sanitize("1.0.0");
        assert_eq!(prefs.channel, UpdateChannel::Stable);

        prefs.choose_channel(UpdateChannel::Stable);
        prefs.sanitize("1.1.0-beta.1");
        assert_eq!(prefs.channel, UpdateChannel::Stable);
    }

    #[test]
    fn an_old_settings_page_does_not_undo_a_check() {
        let page = UpdatePrefs { auto_check: false, etag: "old".into(), last_checked: 1, ..Default::default() };
        let now = UpdatePrefs {
            etag: "new".into(),
            last_checked: 9,
            skipped_version: "2.0.0".into(),
            cached_latest: Some(UpdateInfo::default()),
            ..Default::default()
        };
        assert_eq!(now.accept_choices(&page), UpdatePrefs { auto_check: false, ..now.clone() });

        let other = UpdatePrefs { channel: UpdateChannel::Stable, ..now.clone() };
        let next = UpdatePrefs { channel: UpdateChannel::Beta, ..now }.accept_choices(&other);
        assert!(next.channel == UpdateChannel::Stable && next.channel_chosen && next.etag.is_empty());
    }

    #[test]
    fn names_people_know() {
        let named = |version: &str| UpdateInfo { version: version.into(), ..Default::default() }.display_name();
        let app = crate::branding::APP_NAME;
        assert_eq!(named("1.0.0-beta.4"), format!("{app} 1.0-b4 — {}", crate::branding::CODENAME));
        assert_eq!(named("1.0.1"), format!("{app} 1.0.1 — {}", crate::branding::CODENAME));
        assert_eq!(named("7.0.0"), format!("{app} 7.0"));
    }

    #[test]
    fn files_only_come_from_our_releases() {
        assert_eq!(
            download_base("v1.0.0-beta.4"),
            Some(format!("{}/releases/download/v1.0.0-beta.4", crate::branding::REPOSITORY_URL))
        );
        for bad in ["", "../../other", "v1/x", "v1?x", "v1..2", "v1#"] {
            assert_eq!(download_base(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn visible_update_respects_skipped_version() {
        let info = UpdateInfo {
            version: "0.2.0".into(),
            release_url: "https://github.com/Hansolox80/gunwale/releases/tag/v0.2.0".into(),
            published_at: "2026-01-01T00:00:00Z".into(),
            ..Default::default()
        };
        let mut prefs = UpdatePrefs::default();
        assert!(is_visible_update(&prefs, "0.1.0", &info));
        assert!(!is_visible_update(&prefs, "0.2.0", &info));
        assert!(!is_visible_update(&prefs, "0.3.0", &info));

        prefs.skipped_version = "0.2.0".into();
        assert!(!is_visible_update(&prefs, "0.1.0", &info));

        prefs.skipped_version = "v0.2.0".into();
        assert!(!is_visible_update(&prefs, "0.1.0", &info));

        prefs.skipped_version = "0.1.9".into();
        assert!(is_visible_update(&prefs, "0.1.0", &info));
    }

    #[test]
    fn parse_github_release_cases() {
        let newer_json = serde_json::json!({
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/Hansolox80/gunwale/releases/tag/v0.2.0",
            "body": "One **bold** sentence.\n\n> **Channel:** x\n\n## Highlights\n- **Fast:** very.",
            "published_at": "2026-03-10T12:00:00Z"
        })
        .to_string();

        match parse_github_release(&newer_json, "0.1.0", Some("\"etag-1\"".into())) {
            UpdateOutcome::UpdateAvailable { info, etag } => {
                assert_eq!(info.version, "0.2.0");
                assert_eq!(info.release_url, "https://github.com/Hansolox80/gunwale/releases/tag/v0.2.0");
                assert_eq!(info.tag, "v0.2.0");
                assert_eq!(info.notes.summary, "One bold sentence.");
                assert_eq!(info.notes.highlights[0].title, "Fast");
                assert_eq!(info.published_at, "2026-03-10T12:00:00Z");
                assert_eq!(etag.as_deref(), Some("\"etag-1\""));
            }
            other => panic!("expected UpdateAvailable, got {other:?}"),
        }

        // Same version -> UpToDate.
        assert_eq!(
            parse_github_release(&newer_json, "0.2.0", Some("\"etag-1\"".into())),
            UpdateOutcome::UpToDate { etag: Some("\"etag-1\"".into()) }
        );

        // Older candidate -> UpToDate.
        assert_eq!(parse_github_release(&newer_json, "0.5.0", None), UpdateOutcome::UpToDate { etag: None });

        // Only a page of a release of this repository, over HTTPS.
        let ours = crate::branding::REPOSITORY_URL;
        assert!(is_release_page(&format!("{ours}/releases/tag/1.0.0")));
        assert!(is_release_page(&format!("{}/releases/tag/1.0.0", ours.to_lowercase())), "GitHub takes both");
        for other in [
            "https://github.com/somebody/else/releases/tag/1.0.0",
            &format!("{ours}-fork/releases/tag/1.0.0"),
            &format!("{ours}/releases/../../../somebody/else"),
            &format!("{ours}/issues/1"),
            &ours.replace("github.com", "github.com:8443"),
            &format!("{}/releases/tag/1.0.0", ours.replace("https://", "https://github.com@evil.example/")),
            &format!("{}/releases/tag/1.0.0", ours.replace("https:", "http:")),
            "",
        ] {
            assert!(!is_release_page(other), "{other}");
        }
        let bad_url = r#"{"tag_name":"v9.9.9","html_url":"https://github.com.evil.example/dl","body":"hi"}"#;
        assert!(matches!(parse_github_release(bad_url, "0.1.0", None), UpdateOutcome::Error(_)));

        let http_url = r#"{"tag_name":"v9.9.9","html_url":"http://github.com/a/b","body":"hi"}"#;
        assert!(matches!(parse_github_release(http_url, "0.1.0", None), UpdateOutcome::Error(_)));
    }

    #[test]
    fn parse_releases_list_stable_vs_beta_and_draft_filtering() {
        let list_json = serde_json::json!([
            {
                "tag_name": "v2.0.0",
                "html_url": "https://github.com/Hansolox80/gunwale/releases/tag/v2.0.0",
                "body": "Draft should be ignored",
                "draft": true,
                "prerelease": false
            },
            {
                "tag_name": "v1.0.0-beta.2",
                "html_url": "https://github.com/Hansolox80/gunwale/releases/tag/v1.0.0-beta.2",
                "body": "Beta 2",
                "draft": false,
                "prerelease": true
            },
            {
                "tag_name": "v1.0.0-beta",
                "html_url": "https://github.com/Hansolox80/gunwale/releases/tag/v1.0.0-beta",
                "body": "Beta 1",
                "draft": false,
                "prerelease": true
            },
            {
                "tag_name": "v0.9.0",
                "html_url": "https://github.com/Hansolox80/gunwale/releases/tag/v0.9.0",
                "body": "Stable 0.9",
                "draft": false,
                "prerelease": false
            }
        ])
        .to_string();

        // Beta channel picks highest SemVer including prereleases (1.0.0-beta.2), skipping draft 2.0.0.
        match parse_github_releases_list(&list_json, "1.0.0-beta", UpdateChannel::Beta, Some("\"e1\"".into())) {
            UpdateOutcome::UpdateAvailable { info, etag } => {
                assert_eq!(info.version, "1.0.0-beta.2");
                assert_eq!(etag.as_deref(), Some("\"e1\""));
            }
            other => panic!("expected UpdateAvailable for Beta, got {other:?}"),
        }

        // Current >= latest on Beta -> UpToDate (never Error!).
        assert_eq!(
            parse_github_releases_list(&list_json, "1.0.0-beta.2", UpdateChannel::Beta, Some("\"e1\"".into())),
            UpdateOutcome::UpToDate { etag: Some("\"e1\"".into()) }
        );
        assert_eq!(
            parse_github_releases_list(&list_json, "1.0.0", UpdateChannel::Beta, None),
            UpdateOutcome::UpToDate { etag: None }
        );

        // Stable channel skips prereleases (1.0.0-beta.2) and picks 0.9.0.
        match parse_github_releases_list(&list_json, "0.8.0", UpdateChannel::Stable, None) {
            UpdateOutcome::UpdateAvailable { info, .. } => assert_eq!(info.version, "0.9.0"),
            other => panic!("expected 0.9.0 on Stable, got {other:?}"),
        }

        // Stable channel when current is already >= 0.9.0 -> UpToDate.
        assert_eq!(
            parse_github_releases_list(&list_json, "0.9.0", UpdateChannel::Stable, None),
            UpdateOutcome::UpToDate { etag: None }
        );

        // Repo with ONLY pre-releases on Stable channel -> UpToDate (never Error!).
        let only_pre = serde_json::json!([
            {
                "tag_name": "v1.0.0-beta",
                "html_url": "https://github.com/Hansolox80/gunwale/releases/tag/v1.0.0-beta",
                "draft": false,
                "prerelease": true
            }
        ])
        .to_string();
        assert_eq!(
            parse_github_releases_list(&only_pre, "0.1.0", UpdateChannel::Stable, Some("\"pre\"".into())),
            UpdateOutcome::UpToDate { etag: Some("\"pre\"".into()) }
        );
    }

    #[test]
    fn error_classification_and_i18n_keys() {
        assert_eq!(classify_error("unexpected HTTP status 403"), UpdateErrorKind::RateLimited);
        assert_eq!(classify_error("rate limit exceeded (HTTP 403)"), UpdateErrorKind::RateLimited);
        assert_eq!(classify_error("rate limit exceeded (HTTP 429)"), UpdateErrorKind::RateLimited);
        assert_eq!(error_i18n_key(UpdateErrorKind::RateLimited), "settings.about.updateErrRateLimit");

        assert_eq!(classify_error("request timed out: Global"), UpdateErrorKind::Timeout);
        assert_eq!(classify_error("operation timed out"), UpdateErrorKind::Timeout);
        assert_eq!(error_i18n_key(UpdateErrorKind::Timeout), "settings.about.updateErrTimeout");

        assert_eq!(classify_error("offline: host not found"), UpdateErrorKind::Offline);
        assert_eq!(classify_error("request failed: dns failed to lookup address"), UpdateErrorKind::Offline);
        assert_eq!(classify_error("network io error: connection refused"), UpdateErrorKind::Offline);
        assert_eq!(error_i18n_key(UpdateErrorKind::Offline), "settings.about.updateErrOffline");

        assert_eq!(classify_error("unexpected HTTP status 502"), UpdateErrorKind::HttpStatus(502));
        assert_eq!(classify_error("unexpected HTTP status 500"), UpdateErrorKind::HttpStatus(500));
        assert_eq!(error_i18n_key(UpdateErrorKind::HttpStatus(502)), "settings.about.updateErrServer");

        assert_eq!(classify_error("invalid release JSON: EOF"), UpdateErrorKind::InvalidResponse);
        assert_eq!(error_i18n_key(UpdateErrorKind::InvalidResponse), "settings.about.updateError");
    }

    #[test]
    fn mock_http_server_etag_200_and_304() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let endpoint = format!("http://{addr}/repos/Hansolox80/gunwale/releases/latest");

        let server = std::thread::spawn(move || {
            let expected_etag = "\"mb-release-v020\"";
            let payload = r#"{"tag_name":"v0.2.0","html_url":"https://github.com/Hansolox80/gunwale/releases/tag/v0.2.0","body":"Fast & light","published_at":"2026-04-01T00:00:00Z"}"#;
            let mut saw_if_none_match = false;
            let mut saw_api_version = false;
            let mut saw_user_agent_repo = false;

            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut headers = Vec::new();
                loop {
                    let mut line = String::new();
                    let n = reader.read_line(&mut line).unwrap();
                    if n == 0 || line == "\r\n" || line == "\n" {
                        break;
                    }
                    headers.push(line);
                }

                for h in &headers {
                    if let Some((k, v)) = h.split_once(':') {
                        if k.trim().eq_ignore_ascii_case("x-github-api-version") && v.trim() == GITHUB_API_VERSION {
                            saw_api_version = true;
                        }
                        if k.trim().eq_ignore_ascii_case("user-agent")
                            && v.contains(crate::branding::APP_NAME)
                            && v.contains(crate::branding::REPOSITORY_URL)
                        {
                            saw_user_agent_repo = true;
                        }
                    }
                }

                let inm = headers.iter().find_map(|h| {
                    let (k, v) = h.split_once(':')?;
                    k.trim().eq_ignore_ascii_case("if-none-match").then(|| v.trim().to_string())
                });

                if inm.as_deref() == Some(expected_etag) {
                    saw_if_none_match = true;
                    let resp = "HTTP/1.1 304 Not Modified\r\nConnection: close\r\n\r\n";
                    stream.write_all(resp.as_bytes()).unwrap();
                } else {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: {expected_etag}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                        payload.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                }
            }
            (saw_if_none_match, saw_api_version, saw_user_agent_repo)
        });

        // 1st check (no ETag) -> 200 OK with UpdateAvailable + ETag.
        let first = check_endpoint_blocking(&endpoint, "0.1.0", "");
        let received_etag = match first {
            UpdateOutcome::UpdateAvailable { info, etag } => {
                assert_eq!(info.version, "0.2.0");
                assert_eq!(info.notes.summary, "Fast & light");
                etag.expect("server sent ETag")
            }
            other => panic!("expected UpdateAvailable, got {other:?}"),
        };
        assert_eq!(received_etag, "\"mb-release-v020\"");

        // 2nd check (with ETag) -> 304 Not Modified.
        let second = check_endpoint_blocking(&endpoint, "0.1.0", &received_etag);
        assert_eq!(second, UpdateOutcome::NotModified);

        let (inm, api_ver, ua) = server.join().unwrap();
        assert!(inm, "server must have received If-None-Match header");
        assert!(api_ver, "server must have received X-GitHub-Api-Version header");
        assert!(ua, "server must have received User-Agent with app name & repo URL");
    }

    #[test]
    fn mock_http_404_on_latest_falls_back_to_releases_list() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let latest_url = format!("http://{addr}/repos/Hansolox80/gunwale/releases/latest");
        let list_url = format!("http://{addr}/repos/Hansolox80/gunwale/releases?per_page=10");

        let server = std::thread::spawn(move || {
            let list_payload = serde_json::json!([
                {
                    "tag_name": "v1.0.0-beta.2",
                    "html_url": "https://github.com/Hansolox80/gunwale/releases/tag/v1.0.0-beta.2",
                    "body": "Pre-release only",
                    "draft": false,
                    "prerelease": true
                }
            ])
            .to_string();

            // 1: Stable -> /latest (404), 2: Stable fallback -> /releases (200),
            // 3: Beta -> /releases directly (200), 4: Rate-limited 403 -> /releases (403).
            for req_idx in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut req_line = String::new();
                reader.read_line(&mut req_line).unwrap();
                loop {
                    let mut line = String::new();
                    let n = reader.read_line(&mut line).unwrap();
                    if n == 0 || line == "\r\n" || line == "\n" {
                        break;
                    }
                }

                if req_idx == 3 {
                    let body = r#"{"message":"API rate limit exceeded"}"#;
                    let resp = format!(
                        "HTTP/1.1 403 Forbidden\r\nX-RateLimit-Remaining: 0\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                } else if req_line.contains("/releases/latest") {
                    let body = r#"{"message":"Not Found"}"#;
                    let resp = format!(
                        "HTTP/1.1 404 Not Found\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                } else {
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"list-etag\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{list_payload}",
                        list_payload.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                }
            }
        });

        // Stable hits /latest (404) -> falls back to /releases -> only pre-releases -> UpToDate (never Error!).
        let stable_out = check_endpoints_blocking(&latest_url, &list_url, "1.0.0-beta", "", UpdateChannel::Stable);
        assert_eq!(stable_out, UpdateOutcome::UpToDate { etag: Some("\"list-etag\"".into()) });

        // Beta hits /releases directly -> finds 1.0.0-beta.2 newer than 1.0.0-beta.
        match check_endpoints_blocking(&latest_url, &list_url, "1.0.0-beta", "", UpdateChannel::Beta) {
            UpdateOutcome::UpdateAvailable { info, etag } => {
                assert_eq!(info.version, "1.0.0-beta.2");
                assert_eq!(etag.as_deref(), Some("\"list-etag\""));
            }
            other => panic!("expected UpdateAvailable for Beta, got {other:?}"),
        }

        // 403 rate limit classifies as RateLimited.
        match check_endpoints_blocking(&latest_url, &list_url, "1.0.0-beta", "", UpdateChannel::Beta) {
            UpdateOutcome::Error(msg) => {
                assert_eq!(classify_error(&msg), UpdateErrorKind::RateLimited);
                assert_eq!(error_i18n_key(classify_error(&msg)), "settings.about.updateErrRateLimit");
            }
            other => panic!("expected Error(RateLimited), got {other:?}"),
        }

        server.join().unwrap();
    }

    #[test]
    #[ignore = "hits live GitHub API"]
    fn live_github_releases_check() {
        let beta = check_now_for_channel(crate::branding::APP_VERSION, "", UpdateChannel::Beta);
        assert!(
            matches!(beta, UpdateOutcome::UpToDate { .. } | UpdateOutcome::UpdateAvailable { .. }),
            "live Beta check failed: {beta:?}"
        );
        let stable = check_now_for_channel(crate::branding::APP_VERSION, "", UpdateChannel::Stable);
        assert!(
            matches!(stable, UpdateOutcome::UpToDate { .. } | UpdateOutcome::UpdateAvailable { .. }),
            "live Stable check (with 404 fallback) failed: {stable:?}"
        );
    }
}
