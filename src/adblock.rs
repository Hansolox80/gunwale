//! Built-in Ad & Tracker Blocker with cosmetic filtering and snapshot caching.
//!
//! Two curated, MIT-licensed rule lists drive every platform:
//!
//! * `filters/builtin.txt` — split into [`ADS_RULES`], [`TRACKER_RULES`]
//!   (all `$third-party`), and [`EXCEPTIONS_RULES`] (CAPTCHAs, auth, payments,
//!   CDNs), keeping [`BUILTIN_RULES`] intact for existing callers.
//! * `filters/annoyances.txt` — [`ANNOYANCES_RULES`], optional cookie-consent,
//!   GDPR, newsletter popup, and empty ad-container rules (network + cosmetic).
//!
//! * **Windows (WebView2)**: every subresource request goes through
//!   `WebResourceRequested`; [`AdBlocker::check`] runs the Rust matcher (Brave's
//!   `adblock` crate) and blocked requests get an empty response before the
//!   network is touched.
//! * **Linux (WebKitGTK) and macOS (WKWebView)**: active network rules are
//!   converted into WebKit's native content-blocker JSON
//!   ([`content_blocker_json`]).
//!
//! Top-level navigations are never blocked (the user chose to go there).
//! Empty, `about:blank`, or non-http(s) `source_url` values are treated as
//! same-site safe so `$third-party` tracker rules never break initial
//! subresources requested before the document origin finishes updating.
//! Per-site pauses ("Pause blocker on this site") are host based.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use url::Url;

const SECTION_ADS_MARKER: &str = "! === SECTION: ADS ===";
const SECTION_TRACKERS_MARKER: &str = "! === SECTION: TRACKERS ===";
const SECTION_EXCEPTIONS_MARKER: &str = "! === SECTION: EXCEPTIONS ===";

/// The full embedded built-in rule list (ads + trackers + exceptions).
pub const BUILTIN_RULES: &str = include_str!("../filters/builtin.txt");

/// Advertising hosts and generic ad-server URL patterns.
pub const ADS_RULES: &str = section_between(BUILTIN_RULES, SECTION_ADS_MARKER, Some(SECTION_TRACKERS_MARKER));

/// Third-party tracking, analytics, and session-replay rules (`$third-party`).
pub const TRACKER_RULES: &str =
    section_between(BUILTIN_RULES, SECTION_TRACKERS_MARKER, Some(SECTION_EXCEPTIONS_MARKER));

/// Exception rules for CAPTCHAs, auth flows, payments, and common CDNs.
pub const EXCEPTIONS_RULES: &str = section_between(BUILTIN_RULES, SECTION_EXCEPTIONS_MARKER, None);

/// Optional curated annoyances list (cookie banners, GDPR overlays, popups, ad slots).
pub const ANNOYANCES_RULES: &str = include_str!("../filters/annoyances.txt");

/// Minimum interval between automatic filter-list update checks (1 week).
pub const RULES_UPDATE_INTERVAL_SECS: i64 = 7 * 24 * 3600;

/// Maximum number of CSS selectors emitted for a single page.
pub const MAX_COSMETIC_SELECTORS: usize = 200;

/// Maximum size accepted when downloading a remote filter-list update (2 MiB).
pub const MAX_LIST_DOWNLOAD_BYTES: u64 = 2 * 1024 * 1024;

/// Maximum size retained from user-supplied custom rules (256 KiB).
pub const MAX_CUSTOM_RULES_BYTES: usize = 256 * 1024;

/// Magic/version header for serialized [`RuleEngine`] snapshots.
const SNAPSHOT_MAGIC: &[u8; 4] = b"MBAB";
const SNAPSHOT_VERSION: u32 = 1;

/// Magic/version header for on-disk fingerprint-keyed snapshot cache files.
const CACHE_MAGIC: &[u8; 4] = b"MBAC";
const CACHE_VERSION: u32 = 1;

/// Sorted list of common two-label public suffixes for lightweight `same_site` checks.
const MULTI_PART_SUFFIXES: &[&str] = &[
    "ac.jp", "ac.uk", "co.id", "co.il", "co.in", "co.jp", "co.ke", "co.kr", "co.nz", "co.th", "co.uk", "co.za",
    "com.ar", "com.au", "com.br", "com.cn", "com.co", "com.eg", "com.es", "com.hk", "com.mx", "com.my", "com.ng",
    "com.pe", "com.ph", "com.pk", "com.pl", "com.pt", "com.sa", "com.sg", "com.tr", "com.tw", "com.ua", "com.vn",
    "edu.au", "edu.br", "go.jp", "gov.au", "gov.br", "gov.cn", "gov.in", "gov.uk", "me.uk", "mil.br", "ne.jp",
    "net.au", "net.br", "net.cn", "net.in", "net.nz", "net.uk", "or.jp", "or.kr", "org.au", "org.br", "org.cn",
    "org.in", "org.mx", "org.nz", "org.uk", "org.za",
];

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    let last = haystack.len() - needle.len();
    let mut i = 0;
    while i <= last {
        let mut j = 0;
        while j < needle.len() && haystack[i + j] == needle[j] {
            j += 1;
        }
        if j == needle.len() {
            return Some(i);
        }
        i += 1;
    }
    None
}

const fn slice_bytes(bytes: &[u8], start: usize, end: usize) -> &[u8] {
    let (_, rest) = bytes.split_at(start);
    let (mid, _) = rest.split_at(end - start);
    mid
}

const fn section_between(text: &'static str, start_marker: &str, end_marker: Option<&str>) -> &'static str {
    let bytes = text.as_bytes();
    let Some(marker_pos) = find_bytes(bytes, start_marker.as_bytes()) else {
        panic!("missing section marker in filters/builtin.txt");
    };
    let after_marker = marker_pos + start_marker.len();
    let start = if after_marker < bytes.len() && bytes[after_marker] == b'\r' {
        if after_marker + 1 < bytes.len() && bytes[after_marker + 1] == b'\n' {
            after_marker + 2
        } else {
            after_marker + 1
        }
    } else if after_marker < bytes.len() && bytes[after_marker] == b'\n' {
        after_marker + 1
    } else {
        after_marker
    };
    let end = match end_marker {
        Some(em) => {
            let tail = slice_bytes(bytes, start, bytes.len());
            let Some(rel) = find_bytes(tail, em.as_bytes()) else {
                panic!("missing end section marker in filters/builtin.txt");
            };
            start + rel
        }
        None => bytes.len(),
    };
    match core::str::from_utf8(slice_bytes(bytes, start, end)) {
        Ok(s) => s,
        Err(_) => panic!("section slice is not valid UTF-8"),
    }
}

/// Persistent configuration for the built-in ad & tracker blocker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AdBlockConfig {
    pub enabled: bool,
    pub block_ads: bool,
    pub block_trackers: bool,
    pub block_annoyances: bool,
    pub cosmetic_hiding: bool,
    pub custom_rules: String,
    pub auto_update_lists: bool,
    pub last_updated: i64,
    pub lists_etag: String,
}

impl Default for AdBlockConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            block_ads: true,
            block_trackers: true,
            block_annoyances: false,
            cosmetic_hiding: true,
            custom_rules: String::new(),
            auto_update_lists: true,
            last_updated: 0,
            lists_etag: String::new(),
        }
    }
}

impl AdBlockConfig {
    fn rule_key_differs(&self, other: &Self) -> bool {
        self.enabled != other.enabled
            || self.block_ads != other.block_ads
            || self.block_trackers != other.block_trackers
            || self.block_annoyances != other.block_annoyances
            || self.cosmetic_hiding != other.cosmetic_hiding
            || self.custom_rules != other.custom_rules
            || self.lists_etag != other.lists_etag
    }
}

/// What kind of resource a request loads (maps to filter `$type` options).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceType {
    /// Top-level page. Never blocked.
    Document,
    Subdocument,
    Script,
    Image,
    Stylesheet,
    Font,
    Media,
    Xhr,
    Ping,
    WebSocket,
    Other,
}

impl ResourceType {
    fn as_filter_type(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Subdocument => "subdocument",
            Self::Script => "script",
            Self::Image => "image",
            Self::Stylesheet => "stylesheet",
            Self::Font => "font",
            Self::Media => "media",
            Self::Xhr => "xmlhttprequest",
            Self::Ping => "ping",
            Self::WebSocket => "websocket",
            Self::Other => "other",
        }
    }

    /// Best guess from a URL path, for engines that do not report the type.
    pub fn guess_from_url(url: &str) -> Self {
        let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
        let ext = path.rsplit('/').next().and_then(|f| f.rsplit_once('.')).map(|(_, e)| e).unwrap_or("");
        match ext {
            "js" | "mjs" => Self::Script,
            "css" => Self::Stylesheet,
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "avif" => Self::Image,
            "woff" | "woff2" | "ttf" | "otf" => Self::Font,
            "mp4" | "webm" | "mp3" | "m3u8" | "ogg" => Self::Media,
            "html" | "htm" => Self::Subdocument,
            _ => Self::Other,
        }
    }
}

/// Anything that can decide whether a request should be blocked.
pub trait ContentFilter {
    fn should_block(&self, url: &str, source_url: &str, kind: ResourceType) -> bool;
}

/// Result of checking a remote filter-list endpoint for updates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListUpdateResult {
    /// Server returned `304 Not Modified`; local rules are still current.
    NotModified,
    /// Server returned a new validated rule list (already persisted atomically).
    Updated { rules: String, etag: String },
}

fn parse_http_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    if matches!(url.scheme(), "http" | "https" | "ws" | "wss") && url.host_str().is_some_and(|h| !h.is_empty()) {
        Some(url)
    } else {
        None
    }
}

fn parse_page_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    if matches!(url.scheme(), "http" | "https") && url.host_str().is_some_and(|h| !h.is_empty()) {
        Some(url)
    } else {
        None
    }
}

fn registrable_domain(url_str: &str) -> Option<String> {
    let url = parse_http_url(url_str)?;
    let host = url.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let ip_candidate = host.trim_start_matches('[').trim_end_matches(']');
    if ip_candidate.parse::<IpAddr>().is_ok() {
        return Some(ip_candidate.to_string());
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() <= 2 {
        return Some(host);
    }
    let tail2 = format!("{}.{}", labels[labels.len() - 2], labels[labels.len() - 1]);
    if MULTI_PART_SUFFIXES.binary_search(&tail2.as_str()).is_ok() {
        Some(format!("{}.{tail2}", labels[labels.len() - 3]))
    } else {
        Some(tail2)
    }
}

/// Returns `true` when both URLs are http(s)/ws(s) and share the same registrable site.
///
/// Handles subdomains (e.g. `gs.statcounter.com`, `www.statcounter.com`, and
/// `statcounter.com` are all same-site), ports, case differences, IP literals,
/// and common multi-part public suffixes (`co.uk`, `com.br`, `org.uk`,
/// `com.au`, `co.jp`, `net.br`, `gov.br`, `edu.br`, etc.).
pub fn same_site(a: &str, b: &str) -> bool {
    matches!((registrable_domain(a), registrable_domain(b)), (Some(da), Some(db)) if da == db)
}

fn clamp_custom_rules(raw: &str) -> &str {
    if raw.len() <= MAX_CUSTOM_RULES_BYTES {
        return raw;
    }
    let mut end = MAX_CUSTOM_RULES_BYTES;
    while !raw.is_char_boundary(end) {
        end -= 1;
    }
    &raw[..end]
}

fn has_cosmetic_rules(text: &str) -> bool {
    text.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.is_empty()
            && !trimmed.starts_with('!')
            && !trimmed.starts_with('[')
            && (trimmed.contains("##") || trimmed.contains("#?#"))
    })
}

fn build_engine(rules: &str, cosmetic_enabled: bool) -> adblock::Engine {
    let mut set = adblock::lists::FilterSet::new(false);
    let rule_types =
        if cosmetic_enabled { adblock::lists::RuleTypes::All } else { adblock::lists::RuleTypes::NetworkOnly };
    let opts = adblock::lists::ParseOptions { rule_types, ..Default::default() };
    set.add_filter_list(rules.to_string(), opts);
    adblock::Engine::new_with_filter_set(set)
}

fn build_rules_parts(cfg: &AdBlockConfig, override_rules: Option<&str>) -> String {
    if !cfg.enabled {
        return String::new();
    }
    let mut out = String::new();
    if cfg.block_ads {
        out.push_str(ADS_RULES);
        out.push('\n');
    }
    if cfg.block_trackers {
        out.push_str(TRACKER_RULES);
        out.push('\n');
    }
    if cfg.block_annoyances {
        out.push_str(ANNOYANCES_RULES);
        out.push('\n');
    }
    if let Some(extra) = override_rules
        && !extra.trim().is_empty()
    {
        out.push_str(extra);
        out.push('\n');
    }
    let custom = clamp_custom_rules(&cfg.custom_rules).trim();
    if !out.is_empty() || !custom.is_empty() {
        out.push_str(EXCEPTIONS_RULES);
        out.push('\n');
    }
    out
}

/// Builds the combined Adblock Plus rule text for the given configuration.
pub fn rules_for_config(cfg: &AdBlockConfig) -> String {
    rules_for_config_with_override(cfg, None)
}

fn rules_for_config_with_override(cfg: &AdBlockConfig, override_rules: Option<&str>) -> String {
    let mut out = build_rules_parts(cfg, override_rules);
    if cfg.enabled {
        let custom = clamp_custom_rules(&cfg.custom_rules).trim();
        if !custom.is_empty() {
            out.push_str(custom);
            out.push('\n');
        }
    }
    out
}

fn sanitize_css_selector(raw: &str) -> Option<&str> {
    let s = raw.trim();
    if s.is_empty() || s.len() > 256 {
        return None;
    }
    if s.bytes().any(|b| matches!(b, b'{' | b'}' | b';' | b'@' | b'<' | b'\0' | b'\r' | b'\n' | b'\\')) {
        return None;
    }
    if s.contains("/*") || s.contains("*/") {
        return None;
    }
    Some(s)
}

fn format_cosmetic_css(selectors: impl IntoIterator<Item = String>) -> Option<(String, usize)> {
    let mut clean: Vec<String> =
        selectors.into_iter().filter_map(|sel| sanitize_css_selector(&sel).map(str::to_owned)).collect();
    if clean.is_empty() {
        return None;
    }
    clean.sort_unstable();
    clean.dedup();
    clean.truncate(MAX_COSMETIC_SELECTORS);
    let count = clean.len();
    Some((format!("{} {{ display: none !important; }}", clean.join(", ")), count))
}

fn write_bytes_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("adblock");
    let tmp = path.with_file_name(format!(".{name}.{}.{seq}.tmp", std::process::id()));
    let result = (|| {
        let mut f = File::create(&tmp)?;
        f.write_all(data)?;
        f.flush()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Rust matcher built from Adblock Plus rules, with optional cosmetic filtering
/// and binary snapshot serialization.
pub struct RuleEngine {
    engine: adblock::Engine,
    /// Separate network-only matcher for user `custom_rules`, checked even on
    /// same-site essential subresources so explicit user rules still apply.
    custom_engine: Option<adblock::Engine>,
    cosmetic_enabled: bool,
}

impl RuleEngine {
    /// Builds a network-only engine from raw Adblock Plus rules.
    pub fn from_rules(rules: &str) -> Self {
        Self::from_rules_with_cosmetic(rules, false)
    }

    /// Builds an engine from raw rules, parsing cosmetic selectors only when `cosmetic_enabled` is true.
    pub fn from_rules_with_cosmetic(rules: &str, cosmetic_enabled: bool) -> Self {
        Self { engine: build_engine(rules, cosmetic_enabled), custom_engine: None, cosmetic_enabled }
    }

    /// Builds an engine combining `base_rules` and user `custom_rules`, keeping
    /// a dedicated network-only matcher for `custom_rules` when non-empty.
    pub fn from_rules_with_custom(base_rules: &str, custom_rules: &str, cosmetic_enabled: bool) -> Self {
        let custom = clamp_custom_rules(custom_rules).trim();
        let combined = if custom.is_empty() {
            base_rules.to_string()
        } else {
            let mut s = String::with_capacity(base_rules.len() + custom.len() + 2);
            s.push_str(base_rules);
            s.push('\n');
            s.push_str(custom);
            s.push('\n');
            s
        };
        let custom_engine = if custom.is_empty() { None } else { Some(build_engine(custom, false)) };
        Self { engine: build_engine(&combined, cosmetic_enabled), custom_engine, cosmetic_enabled }
    }

    /// Builds an engine for the given [`AdBlockConfig`].
    pub fn from_config(cfg: &AdBlockConfig) -> Self {
        Self::from_config_with_override(cfg, None)
    }

    fn from_config_with_override(cfg: &AdBlockConfig, override_rules: Option<&str>) -> Self {
        if !cfg.enabled {
            return Self::from_rules("");
        }
        let base = build_rules_parts(cfg, override_rules);
        let parse_cosmetic =
            cfg.cosmetic_hiding && (cfg.block_annoyances || has_cosmetic_rules(&cfg.custom_rules) || override_rules.is_some_and(has_cosmetic_rules));
        Self::from_rules_with_custom(&base, &cfg.custom_rules, parse_cosmetic)
    }

    /// Builds a network-only engine from [`BUILTIN_RULES`].
    pub fn builtin() -> Self {
        Self::from_rules(BUILTIN_RULES)
    }

    /// True if this engine was built with cosmetic filter rules parsed.
    pub fn cosmetic_enabled(&self) -> bool {
        self.cosmetic_enabled
    }

    /// Serializes this engine into a self-describing binary snapshot.
    pub fn to_bytes(&self) -> Vec<u8> {
        let main = self.engine.serialize();
        let custom = self.custom_engine.as_ref().map(adblock::Engine::serialize);
        let custom_len = custom.as_ref().map_or(0, Vec::len);
        let mut out = Vec::with_capacity(17 + main.len() + custom_len);
        out.extend_from_slice(SNAPSHOT_MAGIC);
        out.extend_from_slice(&SNAPSHOT_VERSION.to_le_bytes());
        out.push(u8::from(self.cosmetic_enabled));
        out.extend_from_slice(&(main.len() as u32).to_le_bytes());
        out.extend_from_slice(&main);
        out.extend_from_slice(&(custom_len as u32).to_le_bytes());
        if let Some(bytes) = custom {
            out.extend_from_slice(&bytes);
        }
        out
    }

    /// Restores a [`RuleEngine`] from bytes produced by [`to_bytes`](Self::to_bytes).
    /// Returns `None` on magic/version mismatch, truncation, or corrupt data.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 17 || &bytes[..4] != SNAPSHOT_MAGIC {
            return None;
        }
        let version = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
        if version != SNAPSHOT_VERSION {
            return None;
        }
        let flags = bytes[8];
        if flags & !1 != 0 {
            return None;
        }
        let cosmetic_enabled = flags & 1 != 0;
        let main_len = u32::from_le_bytes(bytes[9..13].try_into().ok()?) as usize;
        let main_end = 13usize.checked_add(main_len)?;
        let custom_len_end = main_end.checked_add(4)?;
        if bytes.len() < custom_len_end {
            return None;
        }
        let custom_len = u32::from_le_bytes(bytes[main_end..custom_len_end].try_into().ok()?) as usize;
        let total_end = custom_len_end.checked_add(custom_len)?;
        if bytes.len() != total_end {
            return None;
        }
        let mut engine = adblock::Engine::default();
        engine.deserialize(&bytes[13..main_end]).ok()?;
        let custom_engine = if custom_len > 0 {
            let mut ce = adblock::Engine::default();
            ce.deserialize(&bytes[custom_len_end..total_end]).ok()?;
            Some(ce)
        } else {
            None
        };
        Some(Self { engine, custom_engine, cosmetic_enabled })
    }

    /// Loads a cached snapshot from `path` if its header matches `fp` and `cosmetic_enabled`.
    pub fn load_cached(path: &Path, fp: &str, cosmetic_enabled: bool) -> Option<Self> {
        let data = fs::read(path).ok()?;
        if data.len() < 11 || &data[..4] != CACHE_MAGIC {
            return None;
        }
        let version = u32::from_le_bytes(data[4..8].try_into().ok()?);
        if version != CACHE_VERSION {
            return None;
        }
        let cached_cosmetic = data[8] != 0;
        if cached_cosmetic != cosmetic_enabled {
            return None;
        }
        let fp_len = u16::from_le_bytes(data[9..11].try_into().ok()?) as usize;
        let fp_end = 11usize.checked_add(fp_len)?;
        if data.len() < fp_end || &data[11..fp_end] != fp.as_bytes() {
            return None;
        }
        Self::from_bytes(&data[fp_end..])
    }

    /// Saves a snapshot atomically to `path`, keyed by `fp` and `cosmetic_enabled`.
    pub fn save_cached(&self, path: &Path, fp: &str) -> std::io::Result<()> {
        let payload = self.to_bytes();
        let fp_bytes = fp.as_bytes();
        let fp_len = u16::try_from(fp_bytes.len())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "fingerprint too long"))?;
        let mut out = Vec::with_capacity(11 + fp_bytes.len() + payload.len());
        out.extend_from_slice(CACHE_MAGIC);
        out.extend_from_slice(&CACHE_VERSION.to_le_bytes());
        out.push(u8::from(self.cosmetic_enabled));
        out.extend_from_slice(&fp_len.to_le_bytes());
        out.extend_from_slice(fp_bytes);
        out.extend_from_slice(&payload);
        write_bytes_atomic(path, &out)
    }

    /// Returns sanitized hide-selector CSS and its selector count for `page_url`.
    ///
    /// Uses `url_cosmetic_resources` only and strictly ignores `injected_script`
    /// so untrusted filter scripts are never executed.
    pub fn cosmetic_rules_for(&self, page_url: &str) -> Option<(String, usize)> {
        if !self.cosmetic_enabled || parse_page_url(page_url).is_none() {
            return None;
        }
        let resources = self.engine.url_cosmetic_resources(page_url);
        let _ignored_script = resources.injected_script;
        format_cosmetic_css(resources.hide_selectors)
    }

    /// Returns sanitized hide-selector CSS for `page_url`, or `None` when disabled or empty.
    pub fn cosmetic_css_for(&self, page_url: &str) -> Option<String> {
        self.cosmetic_rules_for(page_url).map(|(css, _)| css)
    }

    /// Resolves generic simple class/id cosmetic selectors present on `page_url`
    /// (respecting host exceptions and `$generichide`).
    pub fn cosmetic_rules_for_elements(
        &self,
        page_url: &str,
        classes: &[String],
        ids: &[String],
    ) -> Option<(String, usize)> {
        if !self.cosmetic_enabled || parse_page_url(page_url).is_none() || (classes.is_empty() && ids.is_empty()) {
            return None;
        }
        let resources = self.engine.url_cosmetic_resources(page_url);
        if resources.generichide {
            return None;
        }
        let matched = self.engine.hidden_class_id_selectors(classes, ids, &resources.exceptions);
        format_cosmetic_css(matched)
    }
}

impl ContentFilter for RuleEngine {
    fn should_block(&self, url: &str, source_url: &str, kind: ResourceType) -> bool {
        if kind == ResourceType::Document || parse_http_url(url).is_none() {
            return false;
        }
        let has_valid_source = parse_http_url(source_url).is_some();
        let is_same_site = has_valid_source && same_site(url, source_url);
        // When `source_url` is empty, `about:blank`, or non-http(s) (common before
        // WebView2 finishes updating `sender.Source()`), pass `url` as source so
        // `$third-party` tracker rules never falsely fire on first-party assets.
        let effective_source = if has_valid_source { source_url } else { url };

        let Ok(req) = adblock::request::Request::new(url, effective_source, kind.as_filter_type(), "GET") else {
            return false;
        };

        // Never let built-in ad/tracker lists break essential first-party assets
        // on the user's visited site. Explicit user custom rules still apply.
        if is_same_site
            && matches!(kind, ResourceType::Stylesheet | ResourceType::Font | ResourceType::Image | ResourceType::Media)
        {
            return self.custom_engine.as_ref().is_some_and(|ce| ce.check_network_request(&req).should_block());
        }

        self.engine.check_network_request(&req).should_block()
    }
}

/// The rules in WebKit content-blocker format (used on Linux and macOS).
pub fn content_blocker_json(rules: &str) -> String {
    let mut set = adblock::lists::FilterSet::new(true);
    let opts =
        adblock::lists::ParseOptions { rule_types: adblock::lists::RuleTypes::NetworkOnly, ..Default::default() };
    set.add_filter_list(rules.to_string(), opts);
    match set.into_content_blocking() {
        Ok((rules, _)) => serde_json::to_string(&rules).unwrap_or_else(|_| "[]".into()),
        Err(()) => "[]".into(),
    }
}

/// Stable identifier for a rule list; a new list means a new compiled filter.
pub fn fingerprint(rules: &str) -> String {
    let mut h = DefaultHasher::new();
    rules.hash(&mut h);
    format!("mb-{:016x}", h.finish())
}

/// Returns `true` when automatic list updates are enabled and due (weekly).
pub fn should_auto_update(cfg: &AdBlockConfig, now: i64) -> bool {
    cfg.enabled
        && cfg.auto_update_lists
        && (cfg.last_updated <= 0 || now.saturating_sub(cfg.last_updated) >= RULES_UPDATE_INTERVAL_SECS)
}

fn validate_update_url(raw: &str) -> Result<(), String> {
    let url = Url::parse(raw).map_err(|e| format!("invalid filter list URL: {e}"))?;
    match url.scheme() {
        "https" => Ok(()),
        "http" => {
            let host = url.host_str().unwrap_or("");
            if matches!(host, "localhost" | "127.0.0.1" | "[::1]") {
                Ok(())
            } else {
                Err("filter list updates require HTTPS".into())
            }
        }
        _ => Err("unsupported filter list URL scheme".into()),
    }
}

fn validate_filter_list(text: &str) -> Result<(), String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("downloaded filter list is empty".into());
    }
    let head = trimmed.get(..64).unwrap_or(trimmed).to_ascii_lowercase();
    if head.starts_with("<!doctype") || head.starts_with("<html") {
        return Err("downloaded content is HTML, not a filter list".into());
    }
    let has_rule = trimmed.lines().any(|line| {
        let l = line.trim();
        !l.is_empty() && !l.starts_with('!') && !l.starts_with('[')
    });
    if !has_rule {
        return Err("downloaded filter list contains no rules".into());
    }
    Ok(())
}

/// Fetches an updated filter list using conditional `If-None-Match` (`ETag`).
///
/// Uses a 12s timeout and a 2 MiB response limit. `304 Not Modified` returns
/// [`ListUpdateResult::NotModified`] without rewriting `cache_path`. Validated
/// updates are persisted atomically to `cache_path`.
pub fn update_rules_blocking(url: &str, etag: &str, cache_path: &Path) -> Result<ListUpdateResult, String> {
    validate_update_url(url)?;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(Duration::from_secs(12)))
        .timeout_connect(Some(Duration::from_secs(5)))
        .max_redirects(3)
        .http_status_as_error(false)
        .user_agent("mBrowser-AdBlock/1.0")
        .build()
        .into();

    let mut req = agent.get(url);
    let clean_etag = etag.trim();
    if !clean_etag.is_empty() {
        req = req.header("If-None-Match", clean_etag);
    }

    let mut res = req.call().map_err(|e| format!("filter list request failed: {e}"))?;
    let status = res.status().as_u16();
    if status == 304 {
        return Ok(ListUpdateResult::NotModified);
    }
    if status != 200 {
        return Err(format!("unexpected HTTP status {status}"));
    }

    let new_etag = res
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| v.len() <= 256)
        .unwrap_or("")
        .to_string();

    let body = res
        .body_mut()
        .with_config()
        .limit(MAX_LIST_DOWNLOAD_BYTES)
        .read_to_vec()
        .map_err(|e| format!("failed to read filter list body: {e}"))?;
    let text = String::from_utf8(body).map_err(|e| format!("filter list is not valid UTF-8: {e}"))?;
    validate_filter_list(&text)?;
    write_bytes_atomic(cache_path, text.as_bytes()).map_err(|e| format!("failed to save filter list: {e}"))?;

    Ok(ListUpdateResult::Updated { rules: text, etag: new_etag })
}

fn host_of(url: &str) -> Option<String> {
    Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_ascii_lowercase()))
}

enum FilterBackend {
    Engine(Box<RuleEngine>),
    Custom(Box<dyn ContentFilter>),
}

impl FilterBackend {
    fn should_block(&self, url: &str, source_url: &str, kind: ResourceType) -> bool {
        match self {
            Self::Engine(engine) => engine.should_block(url, source_url, kind),
            Self::Custom(filter) => filter.should_block(url, source_url, kind),
        }
    }

    fn as_engine(&self) -> Option<&RuleEngine> {
        match self {
            Self::Engine(engine) => Some(engine),
            Self::Custom(_) => None,
        }
    }
}

/// The blocker used by the browser: matcher + config + per-site pauses +
/// session counters. Lives on the UI thread (shared via `Rc`).
///
/// Initialization is strictly lazy: [`new`](Self::new) and
/// [`configure`](Self::configure) never build or load `adblock::Engine` until
/// the first real web request requires it.
pub struct AdBlocker {
    config: RefCell<AdBlockConfig>,
    blocked_network: Cell<u64>,
    blocked_cosmetic: Cell<u64>,
    paused: RefCell<HashSet<String>>,
    cache_path: RefCell<Option<PathBuf>>,
    override_rules_path: RefCell<Option<PathBuf>>,
    engine: RefCell<Option<FilterBackend>>,
    make: Option<fn() -> Box<dyn ContentFilter>>,
}

impl AdBlocker {
    pub fn new(enabled: bool, paused_sites: &[String]) -> Self {
        let cfg = AdBlockConfig { enabled, ..AdBlockConfig::default() };
        let blocker = Self {
            config: RefCell::new(cfg),
            blocked_network: Cell::new(0),
            blocked_cosmetic: Cell::new(0),
            paused: RefCell::new(HashSet::new()),
            cache_path: RefCell::new(None),
            override_rules_path: RefCell::new(None),
            engine: RefCell::new(None),
            make: None,
        };
        blocker.set_paused_sites(paused_sites);
        blocker
    }

    pub fn with_filter_factory(enabled: bool, paused_sites: &[String], make: fn() -> Box<dyn ContentFilter>) -> Self {
        let cfg = AdBlockConfig { enabled, ..AdBlockConfig::default() };
        let blocker = Self {
            config: RefCell::new(cfg),
            blocked_network: Cell::new(0),
            blocked_cosmetic: Cell::new(0),
            paused: RefCell::new(HashSet::new()),
            cache_path: RefCell::new(None),
            override_rules_path: RefCell::new(None),
            engine: RefCell::new(None),
            make: Some(make),
        };
        blocker.set_paused_sites(paused_sites);
        blocker
    }

    /// Updates blocker configuration and per-site pauses without eagerly
    /// building the engine. Drops any cached engine only when rule-affecting
    /// fields changed.
    pub fn configure(&self, cfg: &AdBlockConfig, paused_sites: &[String]) {
        let changed = self.config.borrow().rule_key_differs(cfg);
        *self.config.borrow_mut() = cfg.clone();
        self.set_paused_sites(paused_sites);
        if changed {
            *self.engine.borrow_mut() = None;
        }
    }

    /// Returns a copy of the active [`AdBlockConfig`].
    pub fn config(&self) -> AdBlockConfig {
        self.config.borrow().clone()
    }

    /// Sets the on-disk binary snapshot cache path (read/written lazily).
    pub fn set_cache_path(&self, path: PathBuf) {
        *self.cache_path.borrow_mut() = Some(path);
    }

    /// Sets an optional downloaded filter-list override file (loaded lazily).
    pub fn set_override_rules_path(&self, path: PathBuf) {
        let changed = self.override_rules_path.borrow().as_ref() != Some(&path);
        *self.override_rules_path.borrow_mut() = Some(path);
        if changed {
            *self.engine.borrow_mut() = None;
        }
    }

    /// Builds the active Adblock Plus rule text for `cfg`.
    pub fn rules_for_config(cfg: &AdBlockConfig) -> String {
        rules_for_config(cfg)
    }

    /// True if `cfg` can produce cosmetic hide selectors without scanning empty engines.
    pub fn has_cosmetic_for(&self, cfg: &AdBlockConfig) -> bool {
        cfg.enabled && cfg.cosmetic_hiding && (cfg.block_annoyances || has_cosmetic_rules(&cfg.custom_rules))
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.config.borrow_mut().enabled = enabled;
    }

    pub fn is_enabled(&self) -> bool {
        self.config.borrow().enabled
    }

    /// Total blocked items (network requests + cosmetic elements hidden).
    pub fn blocked_count(&self) -> u64 {
        self.blocked_network.get().saturating_add(self.blocked_cosmetic.get())
    }

    /// Network requests blocked during this session.
    pub fn blocked_network_count(&self) -> u64 {
        self.blocked_network.get()
    }

    /// Cosmetic elements reported as hidden during this session.
    pub fn blocked_cosmetic_count(&self) -> u64 {
        self.blocked_cosmetic.get()
    }

    /// Adds `count` hidden cosmetic elements to the session counter.
    pub fn record_cosmetic_hidden(&self, count: u64) {
        self.blocked_cosmetic.set(self.blocked_cosmetic.get().saturating_add(count));
    }

    pub fn set_paused_sites(&self, hosts: &[String]) {
        *self.paused.borrow_mut() = hosts.iter().map(|h| h.trim_start_matches("www.").to_ascii_lowercase()).collect();
    }

    /// Host key used for "Pause blocker on this site" (`www.` is ignored).
    pub fn site_key(page_url: &str) -> Option<String> {
        host_of(page_url)
    }

    /// True when the blocker does nothing on `page_url` (off, or paused there).
    pub fn is_inactive_on(&self, page_url: &str) -> bool {
        !self.config.borrow().enabled || host_of(page_url).is_some_and(|h| self.paused.borrow().contains(&h))
    }

    fn read_override_rules(&self) -> Option<String> {
        let path = self.override_rules_path.borrow().clone()?;
        let meta = fs::metadata(&path).ok()?;
        if meta.len() > MAX_LIST_DOWNLOAD_BYTES {
            return None;
        }
        let text = fs::read_to_string(&path).ok()?;
        validate_filter_list(&text).ok()?;
        Some(text)
    }

    fn build_backend(&self) -> FilterBackend {
        if let Some(make) = self.make {
            return FilterBackend::Custom(make());
        }
        let cfg = self.config.borrow().clone();
        let override_rules = self.read_override_rules();
        let parse_cosmetic = cfg.cosmetic_hiding
            && (cfg.block_annoyances
                || has_cosmetic_rules(&cfg.custom_rules)
                || override_rules.as_deref().is_some_and(has_cosmetic_rules));
        let cache_path = self.cache_path.borrow().clone();

        if let Some(ref path) = cache_path {
            let full_rules = rules_for_config_with_override(&cfg, override_rules.as_deref());
            let fp = fingerprint(&full_rules);
            if let Some(cached) = RuleEngine::load_cached(path, &fp, parse_cosmetic) {
                tracing::debug!("adblock engine loaded from snapshot cache");
                return FilterBackend::Engine(Box::new(cached));
            }
            let engine = RuleEngine::from_config_with_override(&cfg, override_rules.as_deref());
            if let Err(e) = engine.save_cached(path, &fp) {
                tracing::debug!("could not persist adblock snapshot cache: {e}");
            }
            return FilterBackend::Engine(Box::new(engine));
        }

        FilterBackend::Engine(Box::new(RuleEngine::from_config_with_override(&cfg, override_rules.as_deref())))
    }

    fn ensure_engine(&self) {
        if self.engine.borrow().is_none() {
            let backend = self.build_backend();
            *self.engine.borrow_mut() = Some(backend);
        }
    }

    /// Returns true if the internal `adblock::Engine` has already been initialized.
    #[cfg(test)]
    fn is_initialized(&self) -> bool {
        self.engine.borrow().is_some()
    }

    /// Returns sanitized hide-selector CSS for `page_url`, or `None` when
    /// inactive, disabled, or no cosmetic rules apply.
    pub fn cosmetic_css_for(&self, page_url: &str) -> Option<String> {
        self.cosmetic_rules_for(page_url).map(|(css, _)| css)
    }

    /// Returns sanitized hide-selector CSS and its selector count for `page_url`.
    pub fn cosmetic_rules_for(&self, page_url: &str) -> Option<(String, usize)> {
        if self.is_inactive_on(page_url) || parse_page_url(page_url).is_none() {
            return None;
        }
        let cfg = self.config.borrow().clone();
        if !cfg.cosmetic_hiding || (!self.has_cosmetic_for(&cfg) && self.override_rules_path.borrow().is_none()) {
            return None;
        }
        self.ensure_engine();
        self.engine.borrow().as_ref().and_then(FilterBackend::as_engine).and_then(|e| e.cosmetic_rules_for(page_url))
    }

    /// Returns true (and counts it) if the request must be blocked.
    /// `source_url` is the page that made the request.
    pub fn check(&self, url: &str, source_url: &str, kind: ResourceType) -> bool {
        if self.is_inactive_on(source_url) {
            return false;
        }
        self.ensure_engine();
        let block = self.engine.borrow().as_ref().is_some_and(|e| e.should_block(url, source_url, kind));
        if block {
            self.blocked_network.set(self.blocked_network.get().saturating_add(1));
            tracing::debug!("blocked {url}");
        }
        block
    }

    /// Same decision as [`check`](Self::check) for counting requests the
    /// engine already blocked natively (no side effects besides the counter).
    pub fn count_if_blocked(&self, url: &str, source_url: &str, kind: ResourceType) -> bool {
        self.check(url, source_url, kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const PAGE: &str = "https://news.example.com/article";

    #[test]
    fn blocks_ads_and_trackers_on_subresources() {
        let e = RuleEngine::builtin();
        assert!(e.should_block("https://securepubads.g.doubleclick.net/tag/js/gpt.js", PAGE, ResourceType::Script));
        assert!(e.should_block(
            "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js",
            PAGE,
            ResourceType::Script
        ));
        assert!(e.should_block("https://www.google-analytics.com/analytics.js", PAGE, ResourceType::Script));
        assert!(e.should_block("https://static.hotjar.com/c/hotjar-1.js", PAGE, ResourceType::Script));
        assert!(e.should_block("https://ib.adnxs.com/ut/v3", PAGE, ResourceType::Xhr));
        assert!(e.should_block("https://sb.scorecardresearch.com/p?c1=2", PAGE, ResourceType::Image));
        assert!(
            e.should_block("https://ads.example.net/pagead/show.js", PAGE, ResourceType::Script),
            "generic pattern"
        );
    }

    #[test]
    fn statcounter_first_party_assets_are_never_blocked() {
        let e = RuleEngine::builtin();
        let assets = [
            ("https://statcounter.com/css/packed/globalstats-5ae9d9a527.css", ResourceType::Stylesheet),
            ("https://statcounter.com/images/cat_browser_market_share_25.svg", ResourceType::Image),
            ("https://www.statcounter.com/js/fusioncharts.js", ResourceType::Script),
        ];
        let sources = [
            "https://gs.statcounter.com/",
            "https://www.statcounter.com/",
            "",
            "about:blank",
        ];
        for src in sources {
            for (url, kind) in assets {
                assert!(!e.should_block(url, src, kind), "must allow {url} when source={src:?}");
            }
        }
        // Third-party tracking pixel on another site is still blocked.
        assert!(e.should_block("https://c.statcounter.com/t.png", PAGE, ResourceType::Image));
    }

    #[test]
    fn same_site_handles_subdomains_ports_ips_and_multipart_suffixes() {
        assert!(same_site("https://gs.statcounter.com/", "https://statcounter.com/"));
        assert!(same_site("https://gs.statcounter.com/", "https://www.statcounter.com/"));
        assert!(same_site("https://shop.site.com.br/", "https://cdn.site.com.br/app.css"));
        assert!(!same_site("https://a.com.br/", "https://b.com.br/"));
        assert!(same_site("https://sub.example.co.uk/", "https://www.example.co.uk/"));
        assert!(!same_site("https://a.co.uk/", "https://b.co.uk/"));
        assert!(same_site("https://a.example.org.uk/", "https://b.example.org.uk/"));
        assert!(same_site("https://a.example.com.au/", "https://b.example.com.au/"));
        assert!(same_site("https://a.example.co.jp/", "https://b.example.co.jp/"));
        assert!(same_site("https://a.example.net.br/", "https://b.example.net.br/"));
        assert!(same_site("https://a.example.gov.br/", "https://b.example.gov.br/"));
        assert!(same_site("https://a.example.edu.br/", "https://b.example.edu.br/"));
        assert!(same_site("http://localhost:3000/a", "http://localhost:8080/b"));
        assert!(same_site("https://127.0.0.1:8443/a", "http://127.0.0.1:9000/b"));
        assert!(!same_site("https://127.0.0.1/", "https://127.0.0.2/"));
        assert!(same_site("https://[::1]:8080/", "http://[::1]/"));
        assert!(!same_site("https://evilstatcounter.com/", "https://statcounter.com/"));
        assert!(!same_site("about:blank", "https://statcounter.com/"));
        assert!(!same_site("", "https://statcounter.com/"));
        assert!(MULTI_PART_SUFFIXES.windows(2).all(|w| w[0] < w[1]), "suffix list must stay sorted");
    }

    #[test]
    fn legitimate_requests_and_exceptions_are_allowed() {
        let e = RuleEngine::builtin();
        for (url, kind) in [
            ("https://news.example.com/static/app.js", ResourceType::Script),
            ("https://cdn.jsdelivr.net/npm/vue@3/dist/vue.global.js", ResourceType::Script),
            ("https://fonts.gstatic.com/s/inter/v12/a.woff2", ResourceType::Font),
            ("https://i.ytimg.com/vi/abc/hqdefault.jpg", ResourceType::Image),
            ("https://api.github.com/repos/x/y", ResourceType::Xhr),
            ("https://en.wikipedia.org/wiki/Main_Page", ResourceType::Document),
            ("https://www.google.com/recaptcha/api.js", ResourceType::Script),
            ("https://hcaptcha.com/1/api.js", ResourceType::Script),
            ("https://challenges.cloudflare.com/turnstile/v0/api.js", ResourceType::Script),
            ("https://news.example.com/uploads/2024/ads-policy.png", ResourceType::Image),
        ] {
            assert!(!e.should_block(url, PAGE, kind), "{url}");
        }
        // Exception rule overrides a blocking rule.
        let with_ex = RuleEngine::from_rules("||example.org/app.js\n@@||example.org/app.js");
        assert!(!with_ex.should_block("https://example.org/app.js", PAGE, ResourceType::Script));
    }

    #[test]
    fn first_party_analytics_and_top_level_navigation_are_allowed() {
        let e = RuleEngine::builtin();
        assert!(!e.should_block("https://www.hotjar.com/pricing", "https://www.hotjar.com/", ResourceType::Document));
        assert!(!e.should_block("https://mixpanel.com/home/app.js", "https://mixpanel.com/home", ResourceType::Script));
        assert!(!e.should_block("https://doubleclick.net/", "", ResourceType::Document));
        assert!(!e.should_block("https://doubleclick.net/logo.svg", "https://doubleclick.net/", ResourceType::Image));
        assert!(!e.should_block("not a url", PAGE, ResourceType::Script));
    }

    #[test]
    fn category_toggles_and_custom_rules_work() {
        let ads_only = AdBlockConfig { block_ads: true, block_trackers: false, ..AdBlockConfig::default() };
        let e_ads = RuleEngine::from_config(&ads_only);
        assert!(e_ads.should_block("https://securepubads.g.doubleclick.net/tag/js/gpt.js", PAGE, ResourceType::Script));
        assert!(!e_ads.should_block("https://static.hotjar.com/c/hotjar-1.js", PAGE, ResourceType::Script));

        let trackers_only = AdBlockConfig { block_ads: false, block_trackers: true, ..AdBlockConfig::default() };
        let e_trk = RuleEngine::from_config(&trackers_only);
        assert!(
            !e_trk.should_block("https://securepubads.g.doubleclick.net/tag/js/gpt.js", PAGE, ResourceType::Script)
        );
        assert!(e_trk.should_block("https://static.hotjar.com/c/hotjar-1.js", PAGE, ResourceType::Script));

        let with_annoy = AdBlockConfig { block_annoyances: true, ..AdBlockConfig::default() };
        let e_annoy = RuleEngine::from_config(&with_annoy);
        assert!(e_annoy.should_block("https://consent.cookiebot.com/uc.js", PAGE, ResourceType::Script));
        assert!(!e_ads.should_block("https://consent.cookiebot.com/uc.js", PAGE, ResourceType::Script));

        let with_custom = AdBlockConfig {
            custom_rules: "||news.example.com/custom-promo.png\n||blocked-by-user.example^".into(),
            ..AdBlockConfig::default()
        };
        let e_custom = RuleEngine::from_config(&with_custom);
        assert!(e_custom.should_block("https://blocked-by-user.example/x.js", PAGE, ResourceType::Script));
        assert!(
            e_custom.should_block("https://news.example.com/custom-promo.png", PAGE, ResourceType::Image),
            "explicit user custom rule still blocks same-site image"
        );
    }

    #[test]
    fn binary_snapshot_round_trip_and_disk_cache() {
        let cfg = AdBlockConfig {
            block_annoyances: true,
            custom_rules: "example.org##.promo-slot\n||news.example.com/u.png".into(),
            ..AdBlockConfig::default()
        };
        let orig = RuleEngine::from_config(&cfg);
        let bytes = orig.to_bytes();
        let restored = RuleEngine::from_bytes(&bytes).expect("snapshot should deserialize");

        for (url, src, kind) in [
            ("https://securepubads.g.doubleclick.net/tag/js/gpt.js", PAGE, ResourceType::Script),
            ("https://c.statcounter.com/t.png", PAGE, ResourceType::Image),
            ("https://statcounter.com/css/packed/globalstats-5ae9d9a527.css", "", ResourceType::Stylesheet),
            ("https://news.example.com/u.png", PAGE, ResourceType::Image),
            ("https://consent.cookiebot.com/uc.js", PAGE, ResourceType::Script),
            ("https://api.github.com/repos/x/y", PAGE, ResourceType::Xhr),
        ] {
            assert_eq!(orig.should_block(url, src, kind), restored.should_block(url, src, kind), "{url}");
        }
        assert_eq!(orig.cosmetic_css_for("https://example.org/"), restored.cosmetic_css_for("https://example.org/"));
        assert!(RuleEngine::from_bytes(b"BAD!").is_none());
        assert!(RuleEngine::from_bytes(&bytes[..bytes.len() - 1]).is_none());

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("engine.cache");
        let fp = fingerprint(&rules_for_config(&cfg));
        orig.save_cached(&path, &fp).unwrap();
        assert!(RuleEngine::load_cached(&path, &fp, orig.cosmetic_enabled()).is_some());
        assert!(RuleEngine::load_cached(&path, "mb-different", orig.cosmetic_enabled()).is_none());
        assert!(RuleEngine::load_cached(&path, &fp, !orig.cosmetic_enabled()).is_none());
    }

    #[test]
    fn cosmetic_css_generation_and_sanitization() {
        let cfg = AdBlockConfig {
            cosmetic_hiding: true,
            block_annoyances: false,
            custom_rules: "example.org##.promo-banner\nexample.org##div[data-evil=\"</style><script>alert(1)</script>\"]"
                .into(),
            ..AdBlockConfig::default()
        };
        let e = RuleEngine::from_config(&cfg);
        let (css, count) = e.cosmetic_rules_for("https://example.org/page").expect("domain rule should apply");
        assert!(css.contains(".promo-banner"));
        assert!(css.contains("display: none !important;"));
        assert!(!css.to_ascii_lowercase().contains("</style>"));
        assert_eq!(count, 1, "unsafe selector must be stripped");
        assert!(e.cosmetic_css_for("https://unrelated.example/").is_none());

        // Disabled cosmetic filtering always returns None and avoids parsing cosmetic rules.
        let disabled = AdBlockConfig { cosmetic_hiding: false, block_annoyances: true, ..AdBlockConfig::default() };
        let e_off = RuleEngine::from_config(&disabled);
        assert!(!e_off.cosmetic_enabled());
        assert!(e_off.cosmetic_css_for("https://example.org/").is_none());

        // Annoyances list provides both attribute selectors and class/id selectors.
        let annoy = AdBlockConfig { block_annoyances: true, cosmetic_hiding: true, ..AdBlockConfig::default() };
        let e_annoy = RuleEngine::from_config(&annoy);
        let css_annoy = e_annoy.cosmetic_css_for("https://site.example/").expect("annoyance selectors");
        assert!(css_annoy.contains("[id^=\"google_ads_\"]"));
        assert!(!css_annoy.to_ascii_lowercase().contains("</style>"));
        let (elem_css, elem_count) = e_annoy
            .cosmetic_rules_for_elements("https://site.example/", &["adsbygoogle".into(), "cookie-banner".into()], &[])
            .expect("element selectors");
        assert!(elem_css.contains(".adsbygoogle"));
        assert!(elem_css.contains(".cookie-banner"));
        assert_eq!(elem_count, 2);
    }

    #[test]
    fn blocker_lazy_init_counters_and_site_pause() {
        let b = AdBlocker::new(true, &[]);
        assert!(!b.is_initialized(), "AdBlocker::new must stay lazy");
        b.configure(&AdBlockConfig::default(), &["www.paused.example".into()]);
        assert!(!b.is_initialized(), "configure must stay lazy");

        let ad = "https://ad.doubleclick.net/ddm/ad.js";
        assert!(b.check(ad, PAGE, ResourceType::Script));
        assert!(b.is_initialized());
        assert!(!b.check("https://news.example.com/app.js", PAGE, ResourceType::Script));
        assert_eq!(b.blocked_network_count(), 1);
        assert_eq!(b.blocked_cosmetic_count(), 0);
        b.record_cosmetic_hidden(3);
        assert_eq!(b.blocked_cosmetic_count(), 3);
        assert_eq!(b.blocked_count(), 4);

        b.set_paused_sites(&["www.news.example.com".to_string()]);
        assert!(b.is_inactive_on(PAGE));
        assert!(!b.check(ad, PAGE, ResourceType::Script), "paused on this site");
        assert!(b.check(ad, "https://other.example.org/", ResourceType::Script), "but not elsewhere");
        b.set_paused_sites(&[]);
        b.set_enabled(false);
        assert!(!b.check(ad, PAGE, ResourceType::Script));
        assert_eq!(b.blocked_network_count(), 2);
    }

    #[test]
    fn auto_update_weekly_throttle_and_etag_fetch() {
        let now = 1_700_000_000;
        let mut cfg = AdBlockConfig::default();
        assert!(should_auto_update(&cfg, now), "never updated yet");
        cfg.last_updated = now;
        assert!(!should_auto_update(&cfg, now + RULES_UPDATE_INTERVAL_SECS - 1));
        assert!(should_auto_update(&cfg, now + RULES_UPDATE_INTERVAL_SECS));
        cfg.auto_update_lists = false;
        assert!(!should_auto_update(&cfg, now + RULES_UPDATE_INTERVAL_SECS * 10));
        cfg.auto_update_lists = true;
        cfg.enabled = false;
        assert!(!should_auto_update(&cfg, now + RULES_UPDATE_INTERVAL_SECS * 10));

        // Local HTTP server test for 200 + ETag and 304 Not Modified.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 1024];
                let n = stream.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                if req.contains("if-none-match: \"v1\"") {
                    stream.write_all(b"HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                } else {
                    let body = "! test\n||example-tracker.test^$third-party\n";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nETag: \"v1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                }
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("override.txt");
        let url = format!("http://{addr}/list.txt");
        match update_rules_blocking(&url, "", &cache).unwrap() {
            ListUpdateResult::Updated { rules, etag } => {
                assert_eq!(etag, "\"v1\"");
                assert!(rules.contains("example-tracker.test"));
            }
            ListUpdateResult::NotModified => panic!("expected 200"),
        }
        assert_eq!(update_rules_blocking(&url, "\"v1\"", &cache).unwrap(), ListUpdateResult::NotModified);
        handle.join().unwrap();
    }

    #[test]
    fn site_keys_ignore_www() {
        assert_eq!(AdBlocker::site_key("https://www.Example.com/a").as_deref(), Some("example.com"));
        assert_eq!(AdBlocker::site_key("about:blank"), None);
    }

    #[test]
    fn webkit_content_blocker_json_is_generated() {
        let json = content_blocker_json(BUILTIN_RULES);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let rules = v.as_array().unwrap();
        assert!(rules.len() > 200, "{} rules", rules.len());
        assert!(rules.iter().any(|r| r["action"]["type"] == "block"));
        assert!(rules.iter().any(|r| r["action"]["type"] == "ignore-previous-rules"), "exceptions are kept");
        assert!(json.contains("doubleclick"));
    }

    #[test]
    fn sections_are_extracted_cleanly() {
        assert!(ADS_RULES.contains("||doubleclick.net^"));
        assert!(!ADS_RULES.contains("||statcounter.com^"));
        assert!(TRACKER_RULES.contains("||statcounter.com^$third-party"));
        assert!(!TRACKER_RULES.contains("||doubleclick.net^"));
        assert!(EXCEPTIONS_RULES.contains("@@||challenges.cloudflare.com^"));
        assert!(ANNOYANCES_RULES.contains("##.adsbygoogle"));
        assert!(ANNOYANCES_RULES.contains("##[id^=\"google_ads_\"]"));
        assert!(ANNOYANCES_RULES.contains("##.cookie-banner"));
        assert!(ANNOYANCES_RULES.contains("##.cookie-consent"));
    }

    #[test]
    fn fingerprint_changes_with_rules() {
        assert_eq!(fingerprint("a"), fingerprint("a"));
        assert_ne!(fingerprint("a"), fingerprint("b"));
        assert!(fingerprint(BUILTIN_RULES).starts_with("mb-"));
    }

    #[test]
    fn resource_type_guess() {
        assert_eq!(ResourceType::guess_from_url("https://a.com/x/app.min.js?v=2"), ResourceType::Script);
        assert_eq!(ResourceType::guess_from_url("https://a.com/p.gif#x"), ResourceType::Image);
        assert_eq!(ResourceType::guess_from_url("https://a.com/api/data"), ResourceType::Other);
    }
}
