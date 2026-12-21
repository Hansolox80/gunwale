//! Minimalist, privacy-respecting update checker with zero background daemon.
//!
//! * Never runs on cold start (`STARTUP_DELAY_SECS` gives the UI priority).
//! * Throttled to at most once every 24 hours (`CHECK_INTERVAL_SECS`) and
//!   fully opt-out via [`UpdatePrefs::auto_check`].
//! * Uses `If-None-Match` (`ETag`) so unchanged checks return `304 Not Modified`
//!   with zero body bytes transferred.
//! * Never downloads or executes binaries: only surfaces a link to the official
//!   GitHub Release page after validating the URL and comparing SemVer.

use std::cmp::Ordering;
use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use url::Url;

/// Minimum interval between automatic update checks (24 hours).
pub const CHECK_INTERVAL_SECS: i64 = 24 * 3600;

/// Delay after launch before an automatic check may fire so cold start is untouched.
pub const STARTUP_DELAY_SECS: u64 = 15;

/// Upper bound on GitHub Releases API response size (128 KB).
const MAX_RESPONSE_BYTES: u64 = 128 * 1024;

/// Maximum release-notes summary length kept in [`UpdateInfo::notes`].
const MAX_NOTES_CHARS: usize = 500;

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
    pub cached_latest: Option<UpdateInfo>,
}

impl Default for UpdatePrefs {
    fn default() -> Self {
        Self {
            auto_check: true,
            last_checked: 0,
            etag: String::new(),
            skipped_version: String::new(),
            cached_latest: None,
        }
    }
}

/// Metadata about an available release.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub release_url: String,
    pub notes: String,
    pub published_at: String,
}

/// Outcome of a single update check request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOutcome {
    UpdateAvailable { info: UpdateInfo, etag: Option<String> },
    UpToDate { etag: Option<String> },
    NotModified,
    Error(String),
}

/// Whether an automatic update check should run at `now_secs`.
pub fn should_auto_check(prefs: &UpdatePrefs, now_secs: i64) -> bool {
    prefs.auto_check && now_secs.saturating_sub(prefs.last_checked) >= CHECK_INTERVAL_SECS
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
}

fn truncate_notes(raw: &str, max_chars: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let cut = max_chars.saturating_sub(1);
    let mut out: String = trimmed.chars().take(cut).collect();
    while out.ends_with(char::is_whitespace) {
        out.pop();
    }
    out.push('…');
    out
}

fn is_valid_github_release_url(url: &str) -> bool {
    url.starts_with("https://github.com/")
        && Url::parse(url).is_ok_and(|u| u.scheme() == "https" && u.host_str() == Some("github.com"))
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
    let release_url = release.html_url.trim().to_string();
    if !is_valid_github_release_url(&release_url) {
        return UpdateOutcome::Error("release URL must be on https://github.com/".to_string());
    }
    let version = parsed_ver.to_string();
    if !is_newer(current_version, &version) {
        return UpdateOutcome::UpToDate { etag };
    }
    let notes = release.body.as_deref().map(|b| truncate_notes(b, MAX_NOTES_CHARS)).unwrap_or_default();
    let published_at = release.published_at.unwrap_or_default().trim().to_string();
    UpdateOutcome::UpdateAvailable { info: UpdateInfo { version, release_url, notes, published_at }, etag }
}

/// Perform a blocking update check against `endpoint`.
///
/// Uses the operating system's native TLS stack, a 10 s global timeout, a
/// 128 KB body limit, and conditional `If-None-Match` requests.
pub fn check_endpoint_blocking(endpoint: &str, current_version: &str, etag: &str) -> UpdateOutcome {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(Duration::from_secs(10)))
        .timeout_connect(Some(Duration::from_secs(5)))
        .max_redirects(4)
        .http_status_as_error(false)
        .user_agent(format!("{}/{current_version}", crate::branding::APP_NAME))
        .build()
        .into();

    let mut req = agent.get(endpoint).header("Accept", "application/vnd.github+json");
    if !etag.is_empty() {
        req = req.header("If-None-Match", etag);
    }

    let mut res = match req.call() {
        Ok(r) => r,
        Err(e) => return UpdateOutcome::Error(format!("request failed: {e}")),
    };

    let status = res.status().as_u16();
    if status == 304 {
        return UpdateOutcome::NotModified;
    }
    if status != 200 {
        return UpdateOutcome::Error(format!("unexpected HTTP status {status}"));
    }

    let new_etag =
        res.headers().get("etag").and_then(|v| v.to_str().ok()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());

    let bytes = match res.body_mut().with_config().limit(MAX_RESPONSE_BYTES).read_to_vec() {
        Ok(b) => b,
        Err(e) => return UpdateOutcome::Error(format!("failed to read release body: {e}")),
    };
    let text = match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => return UpdateOutcome::Error(format!("release body is not UTF-8: {e}")),
    };

    parse_github_release(&text, current_version, new_etag)
}

/// Perform a blocking update check against the configured GitHub Releases API
/// endpoint (`crate::branding::releases_api_url()`).
pub fn check_now_blocking(current_version: &str, etag: &str) -> UpdateOutcome {
    let endpoint = crate::branding::releases_api_url();
    check_endpoint_blocking(&endpoint, current_version, etag)
}

/// Spawn a single disposable thread named `"updater"` that checks for updates
/// once, invokes `on_done`, and exits immediately.
pub fn spawn_check(current_version: String, etag: String, on_done: impl FnOnce(UpdateOutcome) + Send + 'static) {
    let spawned = std::thread::Builder::new().name("updater".into()).spawn(move || {
        let outcome = check_now_blocking(&current_version, &etag);
        on_done(outcome);
    });
    if let Err(e) = spawned {
        tracing::warn!("could not start the updater thread: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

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
        assert!(is_newer("1.0.0-beta.1", "1.0.0"));
        assert!(is_newer("1.0.0-rc.2", "1.0.0-rc.10"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("1.0.0", "1.0.0-rc.1"));
        assert!(!is_newer("0.2.0", "0.1.9"));

        for bad in ["", "v", "1.0", "1.0.0.0", "1.a.0", "1.0.0-", "1.0.0-a..b", "not-a-version"] {
            assert!(SemVer::parse(bad).is_none(), "{bad:?} should be rejected");
            assert!(!is_newer("0.1.0", bad));
        }
    }

    #[test]
    fn auto_check_throttling_and_opt_out() {
        let mut prefs = UpdatePrefs::default();
        assert!(prefs.auto_check);
        assert!(should_auto_check(&prefs, CHECK_INTERVAL_SECS));

        prefs.last_checked = 1_700_000_000;
        assert!(!should_auto_check(&prefs, 1_700_000_000 + CHECK_INTERVAL_SECS - 1));
        assert!(should_auto_check(&prefs, 1_700_000_000 + CHECK_INTERVAL_SECS));

        prefs.auto_check = false;
        assert!(!should_auto_check(&prefs, 1_700_000_000 + CHECK_INTERVAL_SECS * 10));
    }

    #[test]
    fn visible_update_respects_skipped_version() {
        let info = UpdateInfo {
            version: "0.2.0".into(),
            release_url: "https://github.com/Hansolox80/mbrowser/releases/tag/v0.2.0".into(),
            notes: "New features".into(),
            published_at: "2026-01-01T00:00:00Z".into(),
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
        let long_body = "x".repeat(800);
        let newer_json = serde_json::json!({
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/Hansolox80/mbrowser/releases/tag/v0.2.0",
            "body": long_body,
            "published_at": "2026-03-10T12:00:00Z"
        })
        .to_string();

        match parse_github_release(&newer_json, "0.1.0", Some("\"etag-1\"".into())) {
            UpdateOutcome::UpdateAvailable { info, etag } => {
                assert_eq!(info.version, "0.2.0");
                assert_eq!(info.release_url, "https://github.com/Hansolox80/mbrowser/releases/tag/v0.2.0");
                assert!(info.notes.chars().count() <= MAX_NOTES_CHARS);
                assert!(info.notes.ends_with('…'));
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

        // Spoofed/non-GitHub release URL must be rejected.
        let bad_url = r#"{"tag_name":"v9.9.9","html_url":"https://github.com.evil.example/dl","body":"hi"}"#;
        assert!(matches!(parse_github_release(bad_url, "0.1.0", None), UpdateOutcome::Error(_)));

        let http_url = r#"{"tag_name":"v9.9.9","html_url":"http://github.com/a/b","body":"hi"}"#;
        assert!(matches!(parse_github_release(http_url, "0.1.0", None), UpdateOutcome::Error(_)));
    }

    #[test]
    fn mock_http_server_etag_200_and_304() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let endpoint = format!("http://{addr}/repos/Hansolox80/mbrowser/releases/latest");

        let server = std::thread::spawn(move || {
            let expected_etag = "\"mb-release-v020\"";
            let payload = r#"{"tag_name":"v0.2.0","html_url":"https://github.com/Hansolox80/mbrowser/releases/tag/v0.2.0","body":"Fast & light","published_at":"2026-04-01T00:00:00Z"}"#;
            let mut saw_if_none_match = false;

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
            saw_if_none_match
        });

        // 1st check (no ETag) -> 200 OK with UpdateAvailable + ETag.
        let first = check_endpoint_blocking(&endpoint, "0.1.0", "");
        let received_etag = match first {
            UpdateOutcome::UpdateAvailable { info, etag } => {
                assert_eq!(info.version, "0.2.0");
                assert_eq!(info.notes, "Fast & light");
                etag.expect("server sent ETag")
            }
            other => panic!("expected UpdateAvailable, got {other:?}"),
        };
        assert_eq!(received_etag, "\"mb-release-v020\"");

        // 2nd check (with ETag) -> 304 Not Modified.
        let second = check_endpoint_blocking(&endpoint, "0.1.0", &received_etag);
        assert_eq!(second, UpdateOutcome::NotModified);

        assert!(server.join().unwrap(), "server must have received If-None-Match header");
    }
}
