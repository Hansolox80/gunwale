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
//! * **Linux (WebKitGTK) and macOS (WKWebView)**: the same rules (downloaded
//!   lists, toggles and custom rules) are converted into WebKit's native
//!   content-blocker JSON ([`NativeFilter`]).
//!
//! Top-level navigations are never blocked (the user chose to go there).
//! Empty, `about:blank`, or non-http(s) `source_url` values are treated as
//! same-site safe so `$third-party` tracker rules never break initial
//! subresources requested before the document origin finishes updating.
//! Per-site pauses ("Pause blocker on this site") are host based.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::public_suffix;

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

/// Lean core tracker subset used by [`AdBlockTier::Compact`] to minimize memory
/// while still blocking the highest-volume third-party analytics and pixels.
const COMPACT_TRACKER_RULES: &str = "\
||google-analytics.com^$third-party
||ssl.google-analytics.com^$third-party
||analytics.google.com^$third-party
||stats.g.doubleclick.net^$third-party
||scorecardresearch.com^$third-party
||quantserve.com^$third-party
||hotjar.com^$third-party
||hotjar.io^$third-party
||fullstory.com^$third-party
||mixpanel.com^$third-party
||segment.io^$third-party
||cdn.segment.com^$third-party
||amplitude.com^$third-party
||nr-data.net^$third-party
||js-agent.newrelic.com^$third-party
||omtrdc.net^$third-party
||demdex.net^$third-party
||clarity.ms^$third-party
||bat.bing.com^$third-party
||mc.yandex.ru^$third-party
||statcounter.com^$third-party
||pixel.facebook.com^$third-party
||connect.facebook.net/en_US/fbevents.js$third-party
||facebook.com/tr$third-party
||analytics.twitter.com^$third-party
||px.ads.linkedin.com^$third-party
/gtag/js$script,third-party
/analytics.js$script,third-party
/ga.js$script,third-party
/fbevents.js$script,third-party
/pixel.gif?$image,third-party
/beacon.gif?$image,third-party
/1x1.gif?$image,third-party
";

/// Minimum interval between automatic filter-list update checks (1 week).
pub const RULES_UPDATE_INTERVAL_SECS: i64 = 7 * 24 * 3600;

/// Maximum number of CSS selectors emitted for a single page.
pub const MAX_COSMETIC_SELECTORS: usize = 200;

/// Maximum size accepted when downloading a single remote filter-list update (8 MiB).
pub const MAX_LIST_DOWNLOAD_BYTES: u64 = 8 * 1024 * 1024;

/// Maximum size accepted for a merged multi-source tier cache file on disk (24 MiB).
const MAX_MERGED_RULES_BYTES: u64 = 24 * 1024 * 1024;

/// Maximum size retained from user-supplied custom rules (256 KiB).
pub const MAX_CUSTOM_RULES_BYTES: usize = 256 * 1024;

/// Duration of a one-time temporary host bypass triggered from `gunwale://error`.
pub const TEMP_ALLOW_DURATION: Duration = Duration::from_secs(30);

/// Characters percent-encoded when packing per-source ETags into a composite string.
const ETAG_ENCODE_SET: &AsciiSet = &CONTROLS.add(b';').add(b'=').add(b'%').add(b'|');

const SOURCE_START_PREFIX: &str = "! === GUNWALE_SOURCE_START: ";
const SOURCE_END_PREFIX: &str = "! === GUNWALE_SOURCE_END: ";
const SOURCE_MARKER_SUFFIX: &str = " ===";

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

/// Selectable filter-list size tier balancing memory footprint and blocking coverage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum AdBlockTier {
    Compact,
    #[default]
    Standard,
    Full,
}

/// Metadata for a curated public Adblock Plus / uBlock filter list source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicFilterSource {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub license: &'static str,
    pub min_tier: AdBlockTier,
}

/// Catalog of curated public filter lists available for tier updates.
pub const PUBLIC_FILTER_SOURCES: &[PublicFilterSource] = &[
    PublicFilterSource {
        id: "peter-lowe",
        name: "Peter Lowe's Ad and Tracking Server List",
        url: "https://pgl.yoyo.org/adservers/serverlist.php?hostformat=adblockplus&showintro=0&mimetype=plaintext",
        license: "Permissive (pgl.yoyo.org)",
        min_tier: AdBlockTier::Compact,
    },
    PublicFilterSource {
        id: "easylist",
        name: "EasyList",
        url: "https://easylist.to/easylist/easylist.txt",
        license: "GPL-3.0 / CC BY-SA 3.0",
        min_tier: AdBlockTier::Standard,
    },
    PublicFilterSource {
        id: "easyprivacy",
        name: "EasyPrivacy",
        url: "https://easylist.to/easylist/easyprivacy.txt",
        license: "GPL-3.0 / CC BY-SA 3.0",
        min_tier: AdBlockTier::Standard,
    },
    PublicFilterSource {
        id: "ublock-filters",
        name: "uBlock Origin Filters",
        url: "https://ublockorigin.github.io/uAssets/filters/filters.txt",
        license: "GPL-3.0",
        min_tier: AdBlockTier::Standard,
    },
    PublicFilterSource {
        id: "easylist-cookie",
        name: "EasyList Cookie",
        url: "https://secure.fanboy.co.nz/fanboy-cookiemonster.txt",
        license: "GPL-3.0 / CC BY-SA 3.0",
        min_tier: AdBlockTier::Full,
    },
    PublicFilterSource {
        id: "fanboy-annoyances",
        name: "Fanboy's Annoyances",
        url: "https://secure.fanboy.co.nz/fanboy-annoyance.txt",
        license: "GPL-3.0 / CC BY-SA 3.0",
        min_tier: AdBlockTier::Full,
    },
];

/// Returns the public filter list sources included in `tier`.
pub fn sources_for_tier(tier: AdBlockTier) -> Vec<&'static PublicFilterSource> {
    PUBLIC_FILTER_SOURCES.iter().filter(|s| s.min_tier <= tier).collect()
}

/// Binary snapshot filename for `tier`.
pub fn tier_snapshot_filename(tier: AdBlockTier) -> &'static str {
    match tier {
        AdBlockTier::Compact => "adblock-compact.bin",
        AdBlockTier::Standard => "adblock-standard.bin",
        AdBlockTier::Full => "adblock-full.bin",
    }
}

/// Merged downloaded rules filename for `tier`.
pub fn tier_rules_filename(tier: AdBlockTier) -> &'static str {
    match tier {
        AdBlockTier::Compact => "adblock-compact.txt",
        AdBlockTier::Standard => "adblock-standard.txt",
        AdBlockTier::Full => "adblock-full.txt",
    }
}

/// Persistent configuration for the built-in ad & tracker blocker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AdBlockConfig {
    pub enabled: bool,
    #[serde(default)]
    pub tier: AdBlockTier,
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
            tier: AdBlockTier::Standard,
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
    fn effective_block_annoyances(&self) -> bool {
        self.block_annoyances || self.tier == AdBlockTier::Full
    }

    fn rule_key_differs(&self, other: &Self) -> bool {
        self.enabled != other.enabled
            || self.tier != other.tier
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

fn strip_http_scheme(raw: &str) -> Option<&str> {
    let b = raw.as_bytes();
    if b.len() >= 8 && b[..8].eq_ignore_ascii_case(b"https://") {
        Some(&raw[8..])
    } else if b.len() >= 7 && b[..7].eq_ignore_ascii_case(b"http://") {
        Some(&raw[7..])
    } else if b.len() >= 6 && b[..6].eq_ignore_ascii_case(b"wss://") {
        Some(&raw[6..])
    } else if b.len() >= 5 && b[..5].eq_ignore_ascii_case(b"ws://") {
        Some(&raw[5..])
    } else {
        None
    }
}

/// Zero-allocation host extractor for `http://`, `https://`, `ws://`, `wss://` URLs.
/// Strips userinfo, port, path/query/fragment, and trailing dots without calling `Url::parse`.
/// One pass over the authority: this runs up to three times for every request a page makes.
pub(crate) fn http_host_slice(raw: &str) -> Option<&str> {
    let after_scheme = strip_http_scheme(raw.trim())?;
    let bytes = after_scheme.as_bytes();
    let (mut start, mut end) = (0, bytes.len());
    let mut colon = None;
    let mut colons = 0;
    let mut has_space = false;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'/' | b'?' | b'#' | b'\\' => {
                end = i;
                break;
            }
            b'@' => (start, colon, colons, has_space) = (i + 1, None, 0, false),
            b':' => (colon, colons) = (Some(i), colons + 1),
            0..=b' ' | 0x7f => has_space = true,
            _ => {}
        }
    }
    if start == end || has_space {
        return None;
    }
    if bytes[start] == b'[' {
        return ipv6_host(&after_scheme[start..end]);
    }
    if colons > 1 {
        return None;
    }
    let host_end = colon.unwrap_or(end);
    if colon.is_some_and(|c| !bytes[c + 1..end].iter().all(u8::is_ascii_digit)) {
        return None;
    }
    let host = after_scheme[start..host_end].trim_end_matches('.');
    (!host.is_empty()).then_some(host)
}

/// `[::1]` out of `[::1]:8080`.
fn ipv6_host(host_port: &str) -> Option<&str> {
    let close = host_port.find(']')?;
    if close <= 1 {
        return None;
    }
    let rest = &host_port[close + 1..];
    if !rest.is_empty() && !rest.strip_prefix(':')?.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(&host_port[..=close])
}

fn parse_page_url(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    if matches!(url.scheme(), "http" | "https") && url.host_str().is_some_and(|h| !h.is_empty()) {
        Some(url)
    } else {
        None
    }
}

/// Extract the registrable domain slice from a lowercased, dot-trimmed host.
fn registrable_slice(host: &str) -> Option<&str> {
    if host.is_empty() {
        return None;
    }
    if host.starts_with('[') && host.ends_with(']') {
        let inner = &host[1..host.len() - 1];
        return inner.parse::<IpAddr>().ok().map(|_| inner);
    }
    if host.as_bytes().last().is_some_and(u8::is_ascii_digit) && host.parse::<IpAddr>().is_ok() {
        return Some(host);
    }
    let Some(last_dot) = host.rfind('.') else {
        return Some(host);
    };
    let Some(prev_dot) = host[..last_dot].rfind('.') else {
        return Some(host);
    };
    let tail2 = &host[prev_dot + 1..];
    if MULTI_PART_SUFFIXES.binary_search(&tail2).is_ok() {
        match host[..prev_dot].rfind('.') {
            Some(prev2_dot) => Some(&host[prev2_dot + 1..]),
            None => Some(host),
        }
    } else {
        Some(tail2)
    }
}

fn lowercase_into_stack<'a>(raw: &str, buf: &'a mut [u8; 256]) -> Option<&'a str> {
    let trimmed = raw.trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > buf.len() {
        return None;
    }
    for (dst, &src) in buf.iter_mut().zip(trimmed.as_bytes()) {
        *dst = src.to_ascii_lowercase();
    }
    std::str::from_utf8(&buf[..trimmed.len()]).ok()
}

/// Settles most pairs by comparing them from the end: equal hosts are the same
/// site, and hosts that share nothing but a top-level domain are not.
fn same_site_shortcut(host_a: &str, host_b: &str) -> Option<bool> {
    let (a, b) = (host_a.trim_end_matches('.').as_bytes(), host_b.trim_end_matches('.').as_bytes());
    if a.is_empty() || b.is_empty() || a[0] == b'[' || b[0] == b'[' {
        return None;
    }
    let mut dots = 0;
    let mut starts_with_dot = false;
    let mut shared = 0;
    for (x, y) in a.iter().rev().zip(b.iter().rev()) {
        if !x.eq_ignore_ascii_case(y) {
            break;
        }
        shared += 1;
        starts_with_dot = *x == b'.';
        dots += usize::from(starts_with_dot);
    }
    if shared == a.len() && shared == b.len() {
        return Some(true);
    }
    (dots == usize::from(starts_with_dot)).then_some(false)
}

/// Zero-allocation same-site comparison for two pre-extracted hosts using
/// stack buffers (`[u8; 256]`) for ASCII lowercasing and suffix lookup.
pub(crate) fn same_site_hosts(host_a: &str, host_b: &str) -> bool {
    if let Some(answer) = same_site_shortcut(host_a, host_b) {
        return answer;
    }
    let mut buf_a = [0u8; 256];
    let mut buf_b = [0u8; 256];
    match (lowercase_into_stack(host_a, &mut buf_a), lowercase_into_stack(host_b, &mut buf_b)) {
        (Some(la), Some(lb)) => {
            matches!((registrable_slice(la), registrable_slice(lb)), (Some(da), Some(db)) if da == db)
        }
        _ => {
            let la = host_a.trim_end_matches('.').to_ascii_lowercase();
            let lb = host_b.trim_end_matches('.').to_ascii_lowercase();
            matches!((registrable_slice(&la), registrable_slice(&lb)), (Some(da), Some(db)) if da == db)
        }
    }
}

/// Returns `true` when both URLs are http(s)/ws(s) and share the same registrable site.
///
/// Handles subdomains (e.g. `gs.statcounter.com`, `www.statcounter.com`, and
/// `statcounter.com` are all same-site), ports, case differences, IP literals,
/// and common multi-part public suffixes (`co.uk`, `com.br`, `org.uk`,
/// `com.au`, `co.jp`, `net.br`, `gov.br`, `edu.br`, etc.).
pub fn same_site(a: &str, b: &str) -> bool {
    matches!((http_host_slice(a), http_host_slice(b)), (Some(ha), Some(hb)) if same_site_hosts(ha, hb))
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
    public_suffix::install();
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
        match cfg.tier {
            AdBlockTier::Compact => out.push_str(COMPACT_TRACKER_RULES),
            AdBlockTier::Standard | AdBlockTier::Full => out.push_str(TRACKER_RULES),
        }
        out.push('\n');
    }
    if cfg.effective_block_annoyances() {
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

fn count_rules_in_str(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let l = line.trim();
            !l.is_empty() && !l.starts_with('!') && !l.starts_with('[')
        })
        .count()
}

fn count_builtin_rules_for_config(cfg: &AdBlockConfig) -> usize {
    if !cfg.enabled {
        return 0;
    }
    let mut total = 0usize;
    if cfg.block_ads {
        total += count_rules_in_str(ADS_RULES);
    }
    if cfg.block_trackers {
        total += match cfg.tier {
            AdBlockTier::Compact => count_rules_in_str(COMPACT_TRACKER_RULES),
            AdBlockTier::Standard | AdBlockTier::Full => count_rules_in_str(TRACKER_RULES),
        };
    }
    if cfg.effective_block_annoyances() {
        total += count_rules_in_str(ANNOYANCES_RULES);
    }
    let custom = clamp_custom_rules(&cfg.custom_rules).trim();
    if total > 0 || !custom.is_empty() {
        total += count_rules_in_str(EXCEPTIONS_RULES);
    }
    if !custom.is_empty() {
        total += count_rules_in_str(custom);
    }
    total
}

/// Whether the switches in Settings leave a downloaded list on. The lists that mix ads and
/// trackers count as ads.
fn source_enabled(cfg: &AdBlockConfig, id: &str) -> bool {
    match id {
        "easylist" | "peter-lowe" | "ublock-filters" => cfg.block_ads,
        "easyprivacy" => cfg.block_trackers,
        _ => true,
    }
}

/// The downloaded lists that are switched on. Text outside the source markers is kept.
fn enabled_sources(cfg: &AdBlockConfig, merged: String) -> String {
    if cfg.block_ads && cfg.block_trackers {
        return merged;
    }
    let mut out = String::with_capacity(merged.len());
    let mut skipping = false;
    for line in merged.split_inclusive('\n') {
        if let Some(id) = line.strip_prefix(SOURCE_START_PREFIX) {
            skipping = !source_enabled(cfg, id.trim_end().trim_end_matches(SOURCE_MARKER_SUFFIX).trim());
        } else if line.starts_with(SOURCE_END_PREFIX) {
            skipping = false;
        } else if !skipping {
            out.push_str(line);
        }
    }
    out
}

/// Reads downloaded rules, unless the file is missing, too big or not a filter list.
fn read_rules_file(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if meta.len() > MAX_MERGED_RULES_BYTES {
        return None;
    }
    let text = fs::read_to_string(path).ok()?;
    validate_filter_list(&text).ok()?;
    Some(text)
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
        crate::owner_only::create_dir(parent)?;
    }
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("adblock");
    let tmp = path.with_file_name(format!(".{name}.{}.{seq}.tmp", std::process::id()));
    let result = (|| {
        let mut f = crate::owner_only::create_file(&tmp)?;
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
        let parse_cosmetic = cfg.cosmetic_hiding
            && (cfg.effective_block_annoyances()
                || has_cosmetic_rules(&cfg.custom_rules)
                || override_rules.is_some_and(has_cosmetic_rules));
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
        public_suffix::install();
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
        if kind == ResourceType::Document {
            return false;
        }
        let Some(url_host) = http_host_slice(url) else {
            return false;
        };
        let src_host = http_host_slice(source_url);
        let is_same_site = src_host.is_some_and(|sh| same_site_hosts(url_host, sh));

        // Never let built-in ad/tracker lists break essential first-party assets
        // on the user's visited site. Explicit user custom rules still apply.
        if is_same_site
            && matches!(kind, ResourceType::Stylesheet | ResourceType::Font | ResourceType::Image | ResourceType::Media)
        {
            let Some(ce) = self.custom_engine.as_ref() else {
                return false;
            };
            let Ok(req) = adblock::request::Request::new(url, source_url, kind.as_filter_type(), "GET") else {
                return false;
            };
            return ce.check_network_request(&req).should_block();
        }

        // When `source_url` is empty, `about:blank`, or non-http(s) (common before
        // WebView2 finishes updating `sender.Source()`), pass `url` as source so
        // `$third-party` tracker rules never falsely fire on first-party assets.
        let effective_source = if src_host.is_some() { source_url } else { url };

        let Ok(req) = adblock::request::Request::new(url, effective_source, kind.as_filter_type(), "GET") else {
            return false;
        };

        self.engine.check_network_request(&req).should_block()
    }
}

/// WebKit refuses a whole list that has more rules than this.
const MAX_NATIVE_RULES: usize = 150_000;

/// Changes when the conversion below does, so filters compiled by older versions are rebuilt.
const NATIVE_FILTER_VERSION: u32 = 1;

/// Images, styles, fonts and media of the visited site itself are only blocked by the user's
/// own rules, like in [`RuleEngine::should_block`]. Placed after the lists and before them.
const FIRST_PARTY_GUARD: &str = r#"{"action":{"type":"ignore-previous-rules"},"trigger":{"url-filter":".*","load-type":["first-party"],"resource-type":["image","style-sheet","font","media"]}}"#;

/// What WebKit has to compile for the current settings (Linux and macOS). Making one reads no
/// rules, so the UI thread can compare [`identifier`](Self::identifier) with the filter in use
/// and leave [`to_json`](Self::to_json) to another thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeFilter {
    /// Same settings and lists, same identifier.
    pub identifier: String,
    config: AdBlockConfig,
    lists: Option<PathBuf>,
}

impl NativeFilter {
    fn new(config: AdBlockConfig, lists: Option<PathBuf>) -> Self {
        let lists = lists.and_then(|path| {
            let meta = fs::metadata(&path).ok().filter(|m| m.len() <= MAX_MERGED_RULES_BYTES)?;
            Some((path, meta.len(), meta.modified().ok()))
        });
        let mut h = DefaultHasher::new();
        NATIVE_FILTER_VERSION.hash(&mut h);
        rules_for_config(&config).hash(&mut h);
        lists.hash(&mut h);
        Self { identifier: format!("mb-{:016x}", h.finish()), config, lists: lists.map(|(path, ..)| path) }
    }

    /// The same settings without the downloaded lists, for when WebKit refuses to compile them.
    pub fn without_lists(&self) -> Option<Self> {
        self.lists.is_some().then(|| Self::new(self.config.clone(), None))
    }

    /// The rules in WebKit content-blocker format, or `None` when there is nothing to block.
    /// Slow with the full lists: not for the UI thread.
    pub fn to_json(&self) -> Option<String> {
        let lists = self.lists.as_deref().and_then(read_rules_file);
        let lists = lists.map(|text| enabled_sources(&self.config, text));
        let base = build_rules_parts(&self.config, lists.as_deref());
        let custom = if self.config.enabled { clamp_custom_rules(&self.config.custom_rules) } else { "" };
        content_blocker_json(&base, custom)
    }
}

/// Converts Adblock Plus rules to WebKit's format. Blocking rules come first and exceptions
/// last, because WebKit goes by order. `None` when no rule can be converted.
pub fn content_blocker_json(rules: &str, custom_rules: &str) -> Option<String> {
    public_suffix::install();
    let exceptions = |text: &str| text.lines().filter(|l| l.trim_start().starts_with("@@")).count();
    // A rule becomes two at most. Room is kept for everything but the blocking rules of the
    // lists, which are the ones cut when there are too many.
    let reserved = 2 * (exceptions(rules) + custom_rules.lines().count() + 1);
    let mut json = String::from("[");
    let mut allow = String::new();
    let blocking = push_native_rules(rules, MAX_NATIVE_RULES.saturating_sub(reserved), &mut json, &mut allow);
    if blocking > 0 {
        json.push_str(FIRST_PARTY_GUARD);
        json.push(',');
    }
    if blocking + push_native_rules(custom_rules, usize::MAX, &mut json, &mut allow) == 0 {
        return None;
    }
    json.push_str(&allow);
    let own_pages = serde_json::to_string(&adblock::content_blocking::ignore_previous_fp_documents()).ok()?;
    json.push_str(&own_pages);
    json.push(']');
    Some(json)
}

/// Appends the converted rules, each followed by a comma, and returns how many block something.
fn push_native_rules(rules: &str, max: usize, block: &mut String, allow: &mut String) -> usize {
    use adblock::content_blocking::{CbRuleEquivalent, CbType};
    use adblock::lists::{ParseOptions, ParsedLine, RuleTypes, parse_filter};

    let options = ParseOptions { rule_types: RuleTypes::NetworkOnly, ..Default::default() };
    // WebKit only takes ASCII.
    let parse = |line| match parse_filter(line, true, options) {
        Ok(ParsedLine::Network(filter)) if line.is_ascii() => Some(filter),
        _ => None,
    };
    let disabled: HashSet<_> = rules
        .lines()
        .filter(|l| l.contains("badfilter"))
        .filter_map(parse)
        .filter(|f| f.is_badfilter())
        .map(|f| f.get_id())
        .collect();
    let mut count = 0;
    let mut dropped = 0usize;
    for line in rules.lines() {
        let Some(filter) = parse(line).filter(|f| !f.is_badfilter() && !disabled.contains(&f.get_id())) else {
            continue;
        };
        let Ok(converted) = CbRuleEquivalent::try_from(filter) else { continue };
        for mut rule in converted {
            fix_separators(line, &mut rule.trigger.url_filter);
            // One rule that WebKit does not accept would cost the whole list.
            if rule.trigger.url_filter.is_empty() {
                continue;
            }
            let out = match rule.action.typ {
                CbType::IgnorePreviousRules => &mut *allow,
                _ if count == max => {
                    dropped += 1;
                    continue;
                }
                _ => {
                    count += 1;
                    &mut *block
                }
            };
            if let Ok(text) = serde_json::to_string(&rule) {
                out.push_str(&text);
                out.push(',');
            }
        }
    }
    if dropped > 0 {
        tracing::warn!("the filter lists have {dropped} rules more than the engine accepts");
    }
    count
}

/// The conversion drops the `^` that ends a pattern, so `||t.co^` would also block `t.com`, and
/// keeps the ones in the middle as plain text, which no address has.
fn fix_separators(rule: &str, url_filter: &mut String) {
    if url_filter.contains("\\^") {
        *url_filter = url_filter.replace("\\^", "[^a-zA-Z0-9_.%-]");
    }
    let pattern = rule.trim().trim_start_matches("@@");
    let pattern = pattern.split_once('$').map_or(pattern, |(pattern, _)| pattern);
    if let Some(host) = pattern.strip_prefix("||").and_then(|p| p.strip_suffix('^'))
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        url_filter.push_str("[/:]");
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
/// Uses a 12s timeout and an 8 MiB response limit. `304 Not Modified` returns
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
        .user_agent("Gunwale-AdBlock/1.0")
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

fn parse_composite_etag(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let trimmed = raw.trim();
    let body = trimmed.strip_prefix("v1|").unwrap_or(trimmed);
    for pair in body.split(';') {
        let Some((id, val)) = pair.split_once('=') else {
            continue;
        };
        let id = id.trim();
        let val = val.trim();
        if id.is_empty() || val.is_empty() {
            continue;
        }
        if let Ok(decoded) = percent_decode_str(val).decode_utf8() {
            let clean = decoded.trim();
            if !clean.is_empty() && clean.len() <= 256 {
                map.insert(id.to_string(), clean.to_string());
            }
        }
    }
    map
}

fn format_composite_etag(entries: &[(String, String)]) -> String {
    let parts: Vec<String> = entries
        .iter()
        .filter(|(id, val)| !id.is_empty() && !val.is_empty())
        .map(|(id, val)| format!("{id}={}", utf8_percent_encode(val, ETAG_ENCODE_SET)))
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!("v1|{}", parts.join(";"))
    }
}

fn parse_cached_tier_sections(cache_path: &Path) -> HashMap<String, String> {
    let mut sections = HashMap::new();
    let Ok(meta) = fs::metadata(cache_path) else {
        return sections;
    };
    if meta.len() > MAX_MERGED_RULES_BYTES {
        return sections;
    }
    let Ok(content) = fs::read_to_string(cache_path) else {
        return sections;
    };
    let mut current_id: Option<String> = None;
    let mut buf = String::new();
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix(SOURCE_START_PREFIX)
            && let Some(id) = rest.strip_suffix(SOURCE_MARKER_SUFFIX)
        {
            current_id = Some(id.trim().to_string());
            buf.clear();
            continue;
        }
        if let Some(rest) = line.strip_prefix(SOURCE_END_PREFIX)
            && let Some(id) = rest.strip_suffix(SOURCE_MARKER_SUFFIX)
        {
            if current_id.as_deref() == Some(id.trim()) && !buf.trim().is_empty() {
                sections.insert(id.trim().to_string(), std::mem::take(&mut buf));
            }
            current_id = None;
            continue;
        }
        if current_id.is_some() {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    sections
}

fn sanitize_merged_list_body(raw: &str) -> String {
    let stripped = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut out = String::with_capacity(stripped.len());
    for line in stripped.lines() {
        let trimmed = line.trim();
        // Skip duplicate ABP header lines when concatenating multiple lists.
        if trimmed.starts_with("[Adblock") && trimmed.ends_with(']') {
            continue;
        }
        // Avoid accidental marker collisions from untrusted comments.
        if trimmed.starts_with(SOURCE_START_PREFIX) || trimmed.starts_with(SOURCE_END_PREFIX) {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn update_sources_blocking(
    sources: &[(&str, &str)],
    etag: &str,
    cache_path: &Path,
) -> Result<ListUpdateResult, String> {
    if sources.is_empty() {
        return Err("no filter list sources configured for tier".into());
    }
    for &(_, url) in sources {
        validate_update_url(url)?;
    }

    let prev_etags = parse_composite_etag(etag);
    let cached_sections = parse_cached_tier_sections(cache_path);
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(Duration::from_secs(20)))
        .timeout_connect(Some(Duration::from_secs(6)))
        .max_redirects(3)
        .http_status_as_error(false)
        .user_agent("Gunwale-AdBlock/1.0")
        .build()
        .into();

    let mut any_updated = false;
    let mut succeeded = 0usize;
    let mut last_err = String::new();
    let mut merged = String::from("! Gunwale merged public filter lists\n");
    let mut new_etags: Vec<(String, String)> = Vec::with_capacity(sources.len());

    for &(id, url) in sources {
        let cached_body = cached_sections.get(id);
        let prev_tag = prev_etags.get(id);

        let mut req = agent.get(url);
        // Only send If-None-Match when we have a cached section to preserve on 304.
        if cached_body.is_some()
            && let Some(tag) = prev_tag
        {
            req = req.header("If-None-Match", tag.as_str());
        }

        let fetched = (|| -> Result<Option<(String, String)>, String> {
            let mut res = req.call().map_err(|e| format!("{id}: request failed: {e}"))?;
            let status = res.status().as_u16();
            if status == 304 {
                return Ok(None);
            }
            if status != 200 {
                return Err(format!("{id}: unexpected HTTP status {status}"));
            }
            let resp_etag = res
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
                .map_err(|e| format!("{id}: failed to read body: {e}"))?;
            let text = String::from_utf8(body).map_err(|e| format!("{id}: invalid UTF-8: {e}"))?;
            validate_filter_list(&text).map_err(|e| format!("{id}: {e}"))?;
            Ok(Some((sanitize_merged_list_body(&text), resp_etag)))
        })();

        match fetched {
            Ok(None) => {
                // 304 Not Modified: keep cached section and prior ETag.
                if let Some(body) = cached_body {
                    merged.push_str(SOURCE_START_PREFIX);
                    merged.push_str(id);
                    merged.push_str(SOURCE_MARKER_SUFFIX);
                    merged.push('\n');
                    merged.push_str(body);
                    if !body.ends_with('\n') {
                        merged.push('\n');
                    }
                    merged.push_str(SOURCE_END_PREFIX);
                    merged.push_str(id);
                    merged.push_str(SOURCE_MARKER_SUFFIX);
                    merged.push('\n');
                    if let Some(tag) = prev_tag {
                        new_etags.push((id.to_string(), tag.clone()));
                    }
                    succeeded += 1;
                }
            }
            Ok(Some((body, resp_etag))) => {
                any_updated = true;
                succeeded += 1;
                merged.push_str(SOURCE_START_PREFIX);
                merged.push_str(id);
                merged.push_str(SOURCE_MARKER_SUFFIX);
                merged.push('\n');
                merged.push_str(&body);
                if !body.ends_with('\n') {
                    merged.push('\n');
                }
                merged.push_str(SOURCE_END_PREFIX);
                merged.push_str(id);
                merged.push_str(SOURCE_MARKER_SUFFIX);
                merged.push('\n');
                if !resp_etag.is_empty() {
                    new_etags.push((id.to_string(), resp_etag));
                }
            }
            Err(err) => {
                last_err = err;
                if let Some(body) = cached_body {
                    merged.push_str(SOURCE_START_PREFIX);
                    merged.push_str(id);
                    merged.push_str(SOURCE_MARKER_SUFFIX);
                    merged.push('\n');
                    merged.push_str(body);
                    if !body.ends_with('\n') {
                        merged.push('\n');
                    }
                    merged.push_str(SOURCE_END_PREFIX);
                    merged.push_str(id);
                    merged.push_str(SOURCE_MARKER_SUFFIX);
                    merged.push('\n');
                    if let Some(tag) = prev_tag {
                        new_etags.push((id.to_string(), tag.clone()));
                    }
                }
            }
        }
    }

    if succeeded == 0 {
        return Err(if last_err.is_empty() { "all filter list downloads failed".into() } else { last_err });
    }
    if !any_updated {
        return Ok(ListUpdateResult::NotModified);
    }

    validate_filter_list(&merged)?;
    write_bytes_atomic(cache_path, merged.as_bytes()).map_err(|e| format!("failed to save merged filter list: {e}"))?;
    Ok(ListUpdateResult::Updated { rules: merged, etag: format_composite_etag(&new_etags) })
}

/// Fetches all public filter list sources for `tier`, merges validated rules cleanly,
/// and writes them atomically to `cache_path`. Uses composite per-source `ETag`
/// headers so unchanged lists return [`ListUpdateResult::NotModified`].
pub fn update_tier_lists_blocking(
    tier: AdBlockTier,
    etag: &str,
    cache_path: &Path,
) -> Result<ListUpdateResult, String> {
    let sources: Vec<(&str, &str)> = sources_for_tier(tier).into_iter().map(|s| (s.id, s.url)).collect();
    update_sources_blocking(&sources, etag, cache_path)
}

/// Clean destination extracted from an ad/tracker click-redirect URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanRedirectTarget {
    pub url: String,
    pub host: String,
}

const AD_REDIRECT_DOMAINS: &[&str] = &[
    "ad.doubleclick.net",
    "adclick.g.doubleclick.net",
    "doubleclick.net",
    "googleadservices.com",
    "pagead2.googlesyndication.com",
    "clickserve.dartsearch.net",
    "bat.bing.com",
    "ojrq.net",
    "click.linksynergy.com",
    "anrdoezrs.net",
    "tkqlhce.com",
    "dpbolvw.net",
    "awstrack.me",
    "ad.atdmt.com",
    "adsrvr.org",
    "criteo.com",
    "outbrain.com",
    "taboola.com",
];

const REDIRECT_QUERY_PARAMS: &[&str] = &[
    "adurl",
    "ds_dest_url",
    "murl",
    "url",
    "u",
    "dest",
    "destination",
    "redirect",
    "redirect_url",
    "target",
    "q",
    "r",
];

fn host_matches_domain(host_lower: &str, domain: &str) -> bool {
    host_lower == domain
        || (host_lower.len() > domain.len()
            && host_lower.as_bytes()[host_lower.len() - domain.len() - 1] == b'.'
            && host_lower.ends_with(domain))
}

/// Returns `true` if `host` matches a known ad/tracker click-redirect domain
/// (exact or subdomain match).
pub fn is_ad_redirect_domain(host: &str) -> bool {
    let normalized = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }
    AD_REDIRECT_DOMAINS.iter().any(|&domain| host_matches_domain(&normalized, domain))
}

/// Returns `true` if `raw_url` is a known ad/tracker click-redirect URL.
pub fn is_ad_click_url(raw_url: &str) -> bool {
    let Ok(parsed) = Url::parse(raw_url.trim()) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    if is_ad_redirect_domain(&lower) {
        return true;
    }
    let path = parsed.path();
    if matches!(lower.as_str(), "bing.com" | "www.bing.com") && path.starts_with("/aclick") {
        return true;
    }
    if matches!(lower.as_str(), "google.com" | "www.google.com")
        && (path.starts_with("/aclk") || path.starts_with("/pagead/"))
    {
        return true;
    }
    false
}

fn decode_candidate_url(raw: &str) -> Option<Url> {
    let mut candidate = raw.trim().to_string();
    if candidate.is_empty() {
        return None;
    }
    // `Url::query_pairs()` already decodes once; only percent-decode further when
    // the value is still percent-encoded before the scheme separator (e.g. `https%3A%2F%2F`).
    for _ in 0..2 {
        let lower = candidate.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            break;
        }
        if lower.starts_with("http%") || lower.starts_with("https%") {
            match percent_decode_str(&candidate).decode_utf8() {
                Ok(decoded) if decoded != candidate => candidate = decoded.trim().to_string(),
                _ => break,
            }
        } else {
            break;
        }
    }
    let parsed = Url::parse(&candidate).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?;
    if host.is_empty() || host.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
        return None;
    }
    Some(parsed)
}

fn extract_clean_redirect_recursive(parsed: &Url, depth: u8) -> Option<CleanRedirectTarget> {
    let pairs: Vec<(String, String)> =
        parsed.query_pairs().map(|(k, v)| (k.to_ascii_lowercase(), v.into_owned())).collect();

    for &param in REDIRECT_QUERY_PARAMS {
        for (key, val) in &pairs {
            if key != param {
                continue;
            }
            let Some(dest) = decode_candidate_url(val) else {
                continue;
            };
            let Some(dest_host) = dest.host_str() else {
                continue;
            };
            let normalized_host = dest_host.trim_end_matches('.').to_ascii_lowercase();
            if is_ad_redirect_domain(&normalized_host) || is_ad_click_url(dest.as_str()) {
                if depth < 2
                    && let Some(nested) = extract_clean_redirect_recursive(&dest, depth + 1)
                {
                    return Some(nested);
                }
                continue;
            }
            return Some(CleanRedirectTarget { url: dest.into(), host: normalized_host });
        }
    }
    None
}

/// Inspects an ad/tracker click-redirect URL and extracts the clean final
/// `http(s)` destination if present (unwrapping up to 2 nested redirect hops).
/// Rejects non-HTTP(S) schemes (`javascript:`, `data:`, `file:`, `gunwale:`)
/// and destinations that are themselves ad redirect domains.
pub fn extract_clean_redirect_target(raw_url: &str) -> Option<CleanRedirectTarget> {
    let parsed = Url::parse(raw_url.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    extract_clean_redirect_recursive(&parsed, 0)
}

fn host_of(url: &str) -> Option<String> {
    Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_ascii_lowercase()))
}

fn normalize_host_key(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let host = http_host_slice(trimmed).unwrap_or_else(|| {
        let without_path = trimmed.split(['/', '?', '#']).next().unwrap_or(trimmed);
        let without_user = without_path.rsplit('@').next().unwrap_or(without_path);
        if without_user.starts_with('[') {
            without_user.find(']').map(|i| &without_user[..=i]).unwrap_or(without_user)
        } else {
            without_user.split(':').next().unwrap_or(without_user)
        }
    });
    let host = host.trim_end_matches('.');
    if host.is_empty() || host.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
        return None;
    }
    let bare = if host.len() >= 4 && host.as_bytes()[..4].eq_ignore_ascii_case(b"www.") {
        &host[4..]
    } else {
        host
    };
    if bare.is_empty() {
        return None;
    }
    Some(bare.to_ascii_lowercase())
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CachedRuleCount {
    count: usize,
    override_stamp: Option<(u64, Option<SystemTime>)>,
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
    temp_allowed: RefCell<HashMap<String, Instant>>,
    cache_path: RefCell<Option<PathBuf>>,
    override_rules_path: RefCell<Option<PathBuf>>,
    cached_rule_count: Cell<Option<CachedRuleCount>>,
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
            temp_allowed: RefCell::new(HashMap::new()),
            cache_path: RefCell::new(None),
            override_rules_path: RefCell::new(None),
            cached_rule_count: Cell::new(None),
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
            temp_allowed: RefCell::new(HashMap::new()),
            cache_path: RefCell::new(None),
            override_rules_path: RefCell::new(None),
            cached_rule_count: Cell::new(None),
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
            self.cached_rule_count.set(None);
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
            self.cached_rule_count.set(None);
        }
    }

    /// Builds the active Adblock Plus rule text for `cfg`.
    pub fn rules_for_config(cfg: &AdBlockConfig) -> String {
        rules_for_config(cfg)
    }

    /// True if `cfg` can produce cosmetic hide selectors without scanning empty engines.
    pub fn has_cosmetic_for(&self, cfg: &AdBlockConfig) -> bool {
        cfg.enabled
            && cfg.cosmetic_hiding
            && (cfg.effective_block_annoyances() || has_cosmetic_rules(&cfg.custom_rules))
    }

    /// Counts active non-comment rules in the active tier plus any on-disk
    /// override list. Cached cheaply and NEVER initializes `adblock::Engine`.
    pub fn active_rule_count(&self) -> usize {
        let cfg = self.config.borrow().clone();
        if !cfg.enabled {
            return 0;
        }
        let override_path = self.override_rules_path.borrow().clone();
        let current_stamp = override_path
            .as_ref()
            .and_then(|p| fs::metadata(p).ok())
            .filter(|m| m.len() <= MAX_MERGED_RULES_BYTES)
            .map(|m| (m.len(), m.modified().ok()));

        if let Some(cached) = self.cached_rule_count.get()
            && cached.override_stamp == current_stamp
        {
            return cached.count;
        }

        let mut total = count_builtin_rules_for_config(&cfg);
        if current_stamp.is_some()
            && let Some(ref path) = override_path
            && let Some(text) = read_rules_file(path)
        {
            total += count_rules_in_str(&enabled_sources(&cfg, text));
        }

        self.cached_rule_count.set(Some(CachedRuleCount { count: total, override_stamp: current_stamp }));
        total
    }

    pub fn set_enabled(&self, enabled: bool) {
        let mut cfg = self.config.borrow_mut();
        if cfg.enabled != enabled {
            cfg.enabled = enabled;
            self.cached_rule_count.set(None);
        }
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

    /// Temporarily allows `host` (and its subdomains) for [`TEMP_ALLOW_DURATION`]
    /// (30s) so `gunwale://error`'s "Allow and open original link this time"
    /// bypasses blocking during redirects and subresource loads.
    pub fn allow_once_host(&self, host: &str) {
        self.allow_once_host_for(host, TEMP_ALLOW_DURATION);
    }

    fn allow_once_host_for(&self, host: &str, duration: Duration) {
        let Some(key) = normalize_host_key(host) else {
            return;
        };
        let now = Instant::now();
        let mut map = self.temp_allowed.borrow_mut();
        map.retain(|_, exp| *exp > now);
        map.insert(key, now + duration);
    }

    /// Returns `true` if `url` (or bare host) is currently within a one-time
    /// temporary bypass window. Prunes expired entries lazily.
    pub fn is_temporarily_allowed(&self, url: &str) -> bool {
        if self.temp_allowed.borrow().is_empty() {
            return false;
        }
        let now = Instant::now();
        let mut map = self.temp_allowed.borrow_mut();
        map.retain(|_, exp| *exp > now);
        if map.is_empty() {
            return false;
        }
        let Some(key) = normalize_host_key(url) else {
            return false;
        };
        map.keys().any(|allowed| host_matches_domain(&key, allowed))
    }

    /// Host key used for "Pause blocker on this site" (`www.` is ignored).
    pub fn site_key(page_url: &str) -> Option<String> {
        host_of(page_url)
    }

    /// True when the blocker does nothing on `page_url` (off, paused there, or
    /// within a one-time temporary host bypass window).
    pub fn is_inactive_on(&self, page_url: &str) -> bool {
        if !self.config.borrow().enabled {
            return true;
        }
        if self.is_temporarily_allowed(page_url) {
            return true;
        }
        let paused = self.paused.borrow();
        if paused.is_empty() {
            return false;
        }
        let Some(host) = http_host_slice(page_url) else {
            return false;
        };
        let bare = if host.len() >= 4 && host.as_bytes()[..4].eq_ignore_ascii_case(b"www.") {
            &host[4..]
        } else {
            host
        };
        let mut buf = [0u8; 256];
        if let Some(key) = lowercase_into_stack(bare, &mut buf) {
            return paused.contains(key);
        }
        let key = bare.to_ascii_lowercase();
        paused.contains(&key)
    }

    fn read_override_rules(&self) -> Option<String> {
        let text = read_rules_file(self.override_rules_path.borrow().as_deref()?)?;
        Some(enabled_sources(&self.config.borrow(), text))
    }

    /// The filter WebKit should be using now, or `None` when the blocker is off.
    pub fn native_filter(&self) -> Option<NativeFilter> {
        let config = self.config.borrow().clone();
        config.enabled.then(|| NativeFilter::new(config, self.override_rules_path.borrow().clone()))
    }

    fn build_backend(&self) -> FilterBackend {
        if let Some(make) = self.make {
            return FilterBackend::Custom(make());
        }
        let cfg = self.config.borrow().clone();
        let override_rules = self.read_override_rules();
        let parse_cosmetic = cfg.cosmetic_hiding
            && (cfg.effective_block_annoyances()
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

    /// Forget the rules in memory while no site is open. The next request loads them again from
    /// the snapshot, as after a start.
    pub fn release(&self) {
        *self.engine.borrow_mut() = None;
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
        if kind == ResourceType::Document || self.is_inactive_on(source_url) || self.is_temporarily_allowed(url) {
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

    /// The straightforward version of `http_host_slice`, kept to check the one-pass one.
    fn reference_host_slice(raw: &str) -> Option<&str> {
        let after_scheme = strip_http_scheme(raw.trim())?;
        let authority_end = after_scheme
            .as_bytes()
            .iter()
            .position(|&b| matches!(b, b'/' | b'?' | b'#' | b'\\'))
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..authority_end];
        if authority.is_empty() {
            return None;
        }
        let host_port = match authority.rfind('@') {
            Some(at) => &authority[at + 1..],
            None => authority,
        };
        if host_port.is_empty() {
            return None;
        }
        let host = if host_port.starts_with('[') {
            let close = host_port.find(']')?;
            if close <= 1 {
                return None;
            }
            let rest = &host_port[close + 1..];
            if !rest.is_empty() {
                let port = rest.strip_prefix(':')?;
                if !port.is_empty() && !port.bytes().all(|b| b.is_ascii_digit()) {
                    return None;
                }
            }
            &host_port[..=close]
        } else {
            let bare = match host_port.rfind(':') {
                Some(colon) => {
                    let port = &host_port[colon + 1..];
                    if !port.is_empty() && !port.bytes().all(|b| b.is_ascii_digit()) {
                        return None;
                    }
                    &host_port[..colon]
                }
                None => host_port,
            };
            if bare.contains(':') {
                return None;
            }
            bare
        };
        let host = host.trim_end_matches('.');
        if host.is_empty() || host.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control()) {
            return None;
        }
        Some(host)
    }

    #[test]
    fn one_pass_host_functions_agree_with_the_plain_ones() {
        // Every combination of up to 6 of these pieces after the scheme.
        let pieces = ["a", "WWW", ".", ":", "80", "@", "/", "[::1]", " ", "?x", "co.uk"];
        let mut urls = vec![String::new()];
        let mut level = urls.clone();
        for _ in 0..5 {
            level = level.iter().flat_map(|u| pieces.iter().map(move |p| format!("{u}{p}"))).collect();
            urls.extend(level.iter().cloned());
        }
        for u in &urls {
            let url = format!("https://{u}");
            assert_eq!(http_host_slice(&url), reference_host_slice(&url), "{url}");
        }

        let hosts = [
            "a.com", "b.com", "www.a.com", "A.COM", "a.com.", "xa.com", "com", "a.co.uk", "b.co.uk", "x.a.co.uk", "co.uk",
            "localhost", "foo.localhost", "1.2.3.4", "5.2.3.4", "1.2.3.40", "[::1]", "[::2]", "a.b.com.br", "b.com.br",
            "x.com.br", "uk", "a.uk", ".", "",
        ];
        for a in hosts {
            for b in hosts {
                let Some(quick) = same_site_shortcut(a, b) else { continue };
                let (la, lb) = (a.trim_end_matches('.').to_ascii_lowercase(), b.trim_end_matches('.').to_ascii_lowercase());
                let plain = matches!((registrable_slice(&la), registrable_slice(&lb)), (Some(x), Some(y)) if x == y);
                assert_eq!(quick, plain, "{a} / {b}");
            }
        }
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
    fn rules_leave_memory_with_the_last_site_and_come_back_with_the_next() {
        let b = AdBlocker::new(true, &[]);
        let ad = "https://ad.doubleclick.net/ddm/ad.js";
        assert!(b.check(ad, PAGE, ResourceType::Script));
        b.release();
        assert!(!b.is_initialized());
        assert_eq!(b.blocked_network_count(), 1, "the count of the session stays");
        assert!(b.check(ad, PAGE, ResourceType::Script), "and the next page is protected");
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
        let json = content_blocker_json(BUILTIN_RULES, "").unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        let rules = v.as_array().unwrap();
        assert!(rules.len() > 200, "{} rules", rules.len());
        assert!(rules.iter().any(|r| r["action"]["type"] == "block"));
        assert!(rules.iter().any(|r| r["action"]["type"] == "ignore-previous-rules"), "exceptions are kept");
        assert!(json.contains("doubleclick"));
    }

    fn native_rules(filter: &NativeFilter) -> Vec<serde_json::Value> {
        filter.to_json().map_or_else(Vec::new, |json| serde_json::from_str(&json).unwrap())
    }

    /// Whether some blocking rule is about `host`.
    fn natively_blocks(rules: &[serde_json::Value], host: &str) -> bool {
        let escaped = host.replace('.', "\\.");
        rules.iter().any(|r| {
            r["action"]["type"] == "block" && r["trigger"]["url-filter"].as_str().unwrap().contains(&escaped)
        })
    }

    #[test]
    fn native_filter_follows_the_settings_and_lists() {
        let dir = tempfile::tempdir().unwrap();
        let lists = dir.path().join("adblock-standard.txt");
        let write = |ad: &str| {
            let text = format!(
                "{SOURCE_START_PREFIX}easylist{SOURCE_MARKER_SUFFIX}\n||{ad}^\n{SOURCE_END_PREFIX}easylist{SOURCE_MARKER_SUFFIX}\n\
                 {SOURCE_START_PREFIX}easyprivacy{SOURCE_MARKER_SUFFIX}\n||listed-tracker.test^$third-party\n{SOURCE_END_PREFIX}easyprivacy{SOURCE_MARKER_SUFFIX}\n"
            );
            fs::write(&lists, text).unwrap();
        };
        write("listed-ad.test");
        let blocker = AdBlocker::new(true, &[]);
        blocker.set_override_rules_path(lists.clone());
        let with = |change: fn(&mut AdBlockConfig)| {
            let mut cfg = AdBlockConfig::default();
            change(&mut cfg);
            blocker.configure(&cfg, &[]);
            blocker.native_filter()
        };

        let all = with(|_| {}).unwrap();
        let rules = native_rules(&all);
        for host in ["googlesyndication.com", "hotjar.com", "listed-ad.test", "listed-tracker.test"] {
            assert!(natively_blocks(&rules, host), "{host}");
        }
        assert_eq!(all, with(|_| {}).unwrap(), "same settings, same filter");

        let no_ads = with(|c| c.block_ads = false).unwrap();
        let rules = native_rules(&no_ads);
        assert!(!natively_blocks(&rules, "googlesyndication.com") && !natively_blocks(&rules, "listed-ad.test"));
        assert!(natively_blocks(&rules, "hotjar.com") && natively_blocks(&rules, "listed-tracker.test"));
        // The counter agrees with what the engine really blocks.
        assert!(!blocker.check("https://listed-ad.test/a.js", PAGE, ResourceType::Script));
        assert!(blocker.check("https://listed-tracker.test/a.js", PAGE, ResourceType::Script));

        let no_trackers = with(|c| c.block_trackers = false).unwrap();
        let rules = native_rules(&no_trackers);
        assert!(natively_blocks(&rules, "listed-ad.test") && !natively_blocks(&rules, "listed-tracker.test"));

        let custom = with(|c| c.custom_rules = "||my-rule.test^".into()).unwrap();
        assert!(natively_blocks(&native_rules(&custom), "my-rule.test"));

        let compact = with(|c| c.tier = AdBlockTier::Compact).unwrap();
        let ids = [&all, &no_ads, &no_trackers, &custom, &compact].map(|f| f.identifier.clone());
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());

        write("another-listed-ad.test");
        assert_ne!(with(|_| {}).unwrap().identifier, all.identifier, "a list update is a new filter");
        assert!(!natively_blocks(&native_rules(&all.without_lists().unwrap()), "listed-tracker.test"));

        let nothing = with(|c| (c.block_ads, c.block_trackers) = (false, false)).unwrap().without_lists().unwrap();
        assert_eq!(nothing.to_json(), None);
        assert!(with(|c| c.enabled = false).is_none());
    }

    #[test]
    fn native_rules_match_whole_hosts_and_separators() {
        let filter_of = |rule: &str| {
            let rules: Vec<serde_json::Value> = serde_json::from_str(&content_blocker_json(rule, "").unwrap()).unwrap();
            rules[0]["trigger"]["url-filter"].as_str().unwrap().to_string()
        };
        assert!(filter_of("||t.co^").ends_with("t\\.co[/:]"), "must not block t.com");
        assert!(filter_of("||t.co^$third-party").ends_with("t\\.co[/:]"));
        assert!(filter_of("||ads.example/x^$script").ends_with("example/x"));
        assert!(!filter_of("||ads.example^*/banner").contains("\\^"));
    }

    #[test]
    fn native_rules_keep_exceptions_and_custom_rules_within_the_limit() {
        let mut lists: String = (0..MAX_NATIVE_RULES + 500).map(|i| format!("||h{i}.test^\n")).collect();
        lists.push_str("@@||allowed.test^\n||é.test^\n||gone.test^\n||gone.test^$badfilter\n");
        let json = content_blocker_json(&lists, "||my-rule.test^").unwrap();
        let rules: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
        assert!(rules.len() <= MAX_NATIVE_RULES, "{}", rules.len());
        assert!(natively_blocks(&rules, "my-rule.test") && !natively_blocks(&rules, "gone.test"));
        let at = |text: &str| rules.iter().position(|r| r.to_string().contains(text)).unwrap();
        assert!(at("first-party") < at("my-rule"), "own rules also apply to the visited site");
        assert!(at("my-rule") < at("allowed"), "exceptions come last");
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

    #[test]
    fn http_host_slice_extracts_hosts_without_allocations() {
        assert_eq!(http_host_slice("https://Example.COM:443/path?q=1#h"), Some("Example.COM"));
        assert_eq!(http_host_slice("HTTP://user:pass@sub.site.com.:8080/a"), Some("sub.site.com"));
        assert_eq!(http_host_slice("wss://socket.example.org/ws"), Some("socket.example.org"));
        assert_eq!(http_host_slice("https://[::1]:8443/api"), Some("[::1]"));
        assert_eq!(http_host_slice("http://127.0.0.1:3000/"), Some("127.0.0.1"));
        assert_eq!(http_host_slice("about:blank"), None);
        assert_eq!(http_host_slice("data:image/png;base64,AA=="), None);
        assert_eq!(http_host_slice("https:///no-host"), None);
        assert_eq!(http_host_slice("not a url"), None);
    }

    #[test]
    fn tier_serde_defaults_filenames_and_public_catalog() {
        let def = AdBlockConfig::default();
        assert_eq!(def.tier, AdBlockTier::Standard);

        let parsed: AdBlockConfig = serde_json::from_str("{}").unwrap();
        assert_eq!(parsed.tier, AdBlockTier::Standard);
        assert_eq!(serde_json::to_string(&AdBlockTier::Compact).unwrap(), "\"compact\"");
        assert_eq!(serde_json::to_string(&AdBlockTier::Standard).unwrap(), "\"standard\"");
        assert_eq!(serde_json::to_string(&AdBlockTier::Full).unwrap(), "\"full\"");
        assert_eq!(serde_json::from_str::<AdBlockTier>("\"compact\"").unwrap(), AdBlockTier::Compact);
        assert_eq!(serde_json::from_str::<AdBlockTier>("\"standard\"").unwrap(), AdBlockTier::Standard);
        assert_eq!(serde_json::from_str::<AdBlockTier>("\"full\"").unwrap(), AdBlockTier::Full);

        assert_eq!(tier_snapshot_filename(AdBlockTier::Compact), "adblock-compact.bin");
        assert_eq!(tier_snapshot_filename(AdBlockTier::Standard), "adblock-standard.bin");
        assert_eq!(tier_snapshot_filename(AdBlockTier::Full), "adblock-full.bin");
        assert_eq!(tier_rules_filename(AdBlockTier::Compact), "adblock-compact.txt");
        assert_eq!(tier_rules_filename(AdBlockTier::Standard), "adblock-standard.txt");
        assert_eq!(tier_rules_filename(AdBlockTier::Full), "adblock-full.txt");

        assert_eq!(MAX_LIST_DOWNLOAD_BYTES, 8 * 1024 * 1024);

        let compact = sources_for_tier(AdBlockTier::Compact);
        let standard = sources_for_tier(AdBlockTier::Standard);
        let full = sources_for_tier(AdBlockTier::Full);

        assert_eq!(compact.len(), 1);
        assert!(compact[0].url.contains("pgl.yoyo.org"));
        assert_eq!(standard.len(), 4);
        assert!(standard.iter().any(|s| s.url == "https://easylist.to/easylist/easylist.txt"));
        assert!(standard.iter().any(|s| s.url == "https://easylist.to/easylist/easyprivacy.txt"));
        assert!(standard.iter().any(|s| s.url == "https://ublockorigin.github.io/uAssets/filters/filters.txt"));
        assert_eq!(full.len(), 6);
        assert!(full.iter().any(|s| s.url == "https://secure.fanboy.co.nz/fanboy-cookiemonster.txt"));
        assert!(full.iter().any(|s| s.url == "https://secure.fanboy.co.nz/fanboy-annoyance.txt"));

        // Tier change invalidates rule key.
        let mut other = def.clone();
        other.tier = AdBlockTier::Full;
        assert!(def.rule_key_differs(&other));
    }

    #[test]
    fn tiers_select_appropriate_rules_blocking_and_cosmetic_hiding() {
        let compact_cfg = AdBlockConfig { tier: AdBlockTier::Compact, ..AdBlockConfig::default() };
        let standard_cfg = AdBlockConfig { tier: AdBlockTier::Standard, ..AdBlockConfig::default() };
        let full_cfg = AdBlockConfig { tier: AdBlockTier::Full, ..AdBlockConfig::default() };

        let compact_rules = rules_for_config(&compact_cfg);
        let standard_rules = rules_for_config(&standard_cfg);
        let full_rules = rules_for_config(&full_cfg);

        assert!(count_rules_in_str(&compact_rules) < count_rules_in_str(&standard_rules));
        assert!(count_rules_in_str(&standard_rules) < count_rules_in_str(&full_rules));

        // Compact blocks core ads & core trackers, skips long-tail trackers and annoyances by default.
        let e_compact = RuleEngine::from_config(&compact_cfg);
        assert!(e_compact.should_block("https://ad.doubleclick.net/ddm/ad.js", PAGE, ResourceType::Script));
        assert!(e_compact.should_block("https://googlesyndication.com/pagead/show.js", PAGE, ResourceType::Script));
        assert!(e_compact.should_block(
            "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js",
            PAGE,
            ResourceType::Script
        ));
        assert!(e_compact.should_block("https://www.google-analytics.com/analytics.js", PAGE, ResourceType::Script));
        assert!(!e_compact.should_block("https://consent.cookiebot.com/uc.js", PAGE, ResourceType::Script));
        assert!(!e_compact.should_block("https://cdn.pendo.io/agent/static/pendo.js", PAGE, ResourceType::Script));

        // Standard blocks full built-in trackers.
        let e_standard = RuleEngine::from_config(&standard_cfg);
        assert!(e_standard.should_block("https://cdn.pendo.io/agent/static/pendo.js", PAGE, ResourceType::Script));
        assert!(!e_standard.should_block("https://consent.cookiebot.com/uc.js", PAGE, ResourceType::Script));
        assert!(e_standard.cosmetic_css_for("https://site.example/").is_none());

        // Full automatically enables annoyances network + cosmetic hiding even when block_annoyances == false.
        let e_full = RuleEngine::from_config(&full_cfg);
        assert!(e_full.cosmetic_enabled());
        assert!(e_full.should_block("https://consent.cookiebot.com/uc.js", PAGE, ResourceType::Script));
        let css = e_full.cosmetic_css_for("https://site.example/").expect("Full tier enables cosmetic hiding");
        assert!(css.contains("[id^=\"google_ads_\"]"));
        let (elem_css, count) = e_full
            .cosmetic_rules_for_elements("https://site.example/", &["adsbygoogle".into(), "cookie-banner".into()], &[])
            .expect("Full tier hides ad & cookie containers");
        assert!(elem_css.contains(".adsbygoogle"));
        assert!(elem_css.contains(".cookie-banner"));
        assert_eq!(count, 2);
    }

    #[test]
    fn active_rule_count_stays_lazy_and_includes_override_file() {
        let blocker = AdBlocker::new(true, &[]);
        assert!(!blocker.is_initialized());

        let std_count = blocker.active_rule_count();
        assert!(std_count > 200);
        assert!(!blocker.is_initialized(), "active_rule_count must NEVER initialize adblock::Engine");

        blocker.configure(&AdBlockConfig { tier: AdBlockTier::Compact, ..AdBlockConfig::default() }, &[]);
        let compact_count = blocker.active_rule_count();
        assert!(compact_count < std_count);
        assert!(!blocker.is_initialized());

        blocker.configure(&AdBlockConfig { tier: AdBlockTier::Full, ..AdBlockConfig::default() }, &[]);
        let full_count = blocker.active_rule_count();
        assert!(full_count > std_count);
        assert!(!blocker.is_initialized());

        let dir = tempfile::tempdir().unwrap();
        let override_path = dir.path().join(tier_rules_filename(AdBlockTier::Full));
        fs::write(&override_path, "! extra\n||extra-one.example^\n||extra-two.example^\n").unwrap();
        blocker.set_override_rules_path(override_path);
        assert_eq!(blocker.active_rule_count(), full_count + 2);
        assert!(!blocker.is_initialized(), "override file count must still stay lazy");

        blocker.set_enabled(false);
        assert_eq!(blocker.active_rule_count(), 0);
        assert!(!blocker.is_initialized());
    }

    #[test]
    fn multi_source_tier_update_merges_and_respects_composite_etag() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            for _ in 0..4 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                let req_lower = req.to_ascii_lowercase();
                if req.starts_with("GET /list-a ") {
                    if req_lower.contains("if-none-match: \"etag-a1\"") {
                        stream
                            .write_all(b"HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                            .unwrap();
                    } else {
                        let body = "[Adblock Plus 2.0]\n! list A\n||tracker-a.test^$third-party\n";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nETag: \"etag-a1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        stream.write_all(resp.as_bytes()).unwrap();
                    }
                } else if req_lower.contains("if-none-match: \"etag-b1\"") {
                    stream
                        .write_all(b"HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                        .unwrap();
                } else {
                    let body = "! list B\n||ad-b.test^\n";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nETag: \"etag-b1\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                }
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("adblock-standard.txt");
        let url_a = format!("http://{addr}/list-a");
        let url_b = format!("http://{addr}/list-b");
        let sources = [("list-a", url_a.as_str()), ("list-b", url_b.as_str())];

        let etag = match update_sources_blocking(&sources, "", &cache).unwrap() {
            ListUpdateResult::Updated { rules, etag } => {
                assert!(rules.contains("||tracker-a.test^$third-party"));
                assert!(rules.contains("||ad-b.test^"));
                assert!(!etag.is_empty());
                etag
            }
            ListUpdateResult::NotModified => panic!("expected merged update"),
        };

        // Second call with composite etag receives 304 for both lists -> NotModified.
        assert_eq!(update_sources_blocking(&sources, &etag, &cache).unwrap(), ListUpdateResult::NotModified);
        handle.join().unwrap();
    }

    #[test]
    fn clean_redirect_extractor_handles_real_ad_clicks_nested_hops_and_rejects_unsafe() {
        // Domain & click URL detection.
        assert!(is_ad_redirect_domain("ad.doubleclick.net"));
        assert!(is_ad_redirect_domain("ADCLICK.G.DOUBLECLICK.NET."));
        assert!(is_ad_redirect_domain("sub.googleadservices.com"));
        assert!(is_ad_redirect_domain("click.linksynergy.com"));
        assert!(is_ad_redirect_domain("taboola.com"));
        assert!(!is_ad_redirect_domain("notdoubleclick.net"));
        assert!(!is_ad_redirect_domain("www.mozilla.org"));

        assert!(is_ad_click_url("https://ad.doubleclick.net/searchads/link/click?lid=1&ds_dest_url=https%3A%2F%2Fexample.com"));
        assert!(is_ad_click_url("https://www.google.com/aclk?sa=l&adurl=https%3A%2F%2Fexample.com"));
        assert!(is_ad_click_url("https://google.com/pagead/aclk?adurl=https%3A%2F%2Fexample.com"));
        assert!(is_ad_click_url("https://www.bing.com/aclick?ld=e8&u=https%3A%2F%2Fexample.com"));
        assert!(!is_ad_click_url("https://www.google.com/search?q=rust"));
        assert!(!is_ad_click_url("https://www.bing.com/search?q=rust"));

        // Realistic DoubleClick Search Ads redirect with ds_dest_url.
        let dc_url = "https://ad.doubleclick.net/searchads/link/click?lid=437000789&ds_s_kwgid=587000012&ds_dest_url=https%3A%2F%2Fshop.example.org%2Fitem%3Fid%3D42%26ref%3Dtop";
        let dc_target = extract_clean_redirect_target(dc_url).expect("should extract ds_dest_url");
        assert_eq!(dc_target.url, "https://shop.example.org/item?id=42&ref=top");
        assert_eq!(dc_target.host, "shop.example.org");

        // Realistic Google Ad Services redirect with adurl.
        let gads_url = "https://www.googleadservices.com/pagead/aclk?sa=L&ai=DChcSEwi&ohost=www.google.com&adurl=https%3A%2F%2Fwww.mozilla.org%2Ffirefox%2F";
        let gads_target = extract_clean_redirect_target(gads_url).expect("should extract adurl");
        assert_eq!(gads_target.url, "https://www.mozilla.org/firefox/");
        assert_eq!(gads_target.host, "www.mozilla.org");

        // Nested 2-hop redirect: googleadservices -> ad.doubleclick.net -> clean site.
        let inner = "https://ad.doubleclick.net/searchads/link/click?ds_dest_url=https%3A%2F%2Fwww.rust-lang.org%2Flearn";
        let nested = format!(
            "https://www.googleadservices.com/pagead/aclk?sa=L&adurl={}",
            utf8_percent_encode(inner, percent_encoding::NON_ALPHANUMERIC)
        );
        let nested_target = extract_clean_redirect_target(&nested).expect("should unwrap nested ad redirect");
        assert_eq!(nested_target.url, "https://www.rust-lang.org/learn");
        assert_eq!(nested_target.host, "www.rust-lang.org");

        // Double-percent-encoded destination.
        let double_enc = "https://ad.doubleclick.net/click?ds_dest_url=https%253A%252F%252Fdocs.rs%252Furl";
        let de_target = extract_clean_redirect_target(double_enc).expect("should decode double-encoded URL");
        assert_eq!(de_target.url, "https://docs.rs/url");
        assert_eq!(de_target.host, "docs.rs");

        // Rejects unsafe schemes and ad-domain-only destinations.
        for bad in [
            "https://ad.doubleclick.net/click?adurl=javascript%3Aalert(1)",
            "https://ad.doubleclick.net/click?adurl=data%3Atext%2Fhtml%2C%3Cscript%3E",
            "https://ad.doubleclick.net/click?adurl=file%3A%2F%2F%2Fetc%2Fpasswd",
            "https://ad.doubleclick.net/click?adurl=gunwale%3A%2F%2Fsettings",
            "https://googleadservices.com/pagead/aclk?adurl=https%3A%2F%2Fad.doubleclick.net%2Fdeadend",
            "https://ad.doubleclick.net/click?foo=bar",
            "javascript:alert(1)",
        ] {
            assert_eq!(extract_clean_redirect_target(bad), None, "must reject {bad}");
        }
    }

    #[test]
    fn allow_once_host_temporarily_bypasses_and_expires() {
        let blocker = AdBlocker::new(true, &[]);
        let ad_url = "https://ad.doubleclick.net/ddm/ad.js";
        assert!(!blocker.is_temporarily_allowed(ad_url));

        // Calling allow_once_host stays lazy.
        blocker.allow_once_host("WWW.Ad.Doubleclick.Net.");
        assert!(!blocker.is_initialized(), "allow_once_host must stay lazy");
        assert!(blocker.is_temporarily_allowed(ad_url));
        assert!(blocker.is_temporarily_allowed("https://sub.ad.doubleclick.net/pixel"));
        assert!(!blocker.is_temporarily_allowed("https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js"));

        // Respected by is_inactive_on and check (both as source_url and target url).
        assert!(blocker.is_inactive_on("https://ad.doubleclick.net/searchads/link/click"));
        assert!(!blocker.check(ad_url, PAGE, ResourceType::Script), "temporarily allowed host must bypass check");
        assert!(
            !blocker.check("https://static.hotjar.com/c/hotjar-1.js", "https://ad.doubleclick.net/landing", ResourceType::Script),
            "subresources on temporarily allowed page must be allowed"
        );
        // Unrelated ad host is still blocked.
        assert!(blocker.check(
            "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js",
            PAGE,
            ResourceType::Script
        ));

        // Short expiry prunes cleanly and resumes blocking.
        let b2 = AdBlocker::new(true, &[]);
        b2.allow_once_host_for("ad.doubleclick.net", Duration::from_millis(15));
        assert!(b2.is_temporarily_allowed(ad_url));
        std::thread::sleep(Duration::from_millis(25));
        assert!(!b2.is_temporarily_allowed(ad_url));
        assert!(b2.check(ad_url, PAGE, ResourceType::Script));
    }
}
