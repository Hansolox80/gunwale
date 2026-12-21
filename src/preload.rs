//! Lightweight privacy-respecting page preloading (off by default).
//!
//! * Strictly disabled (`Off`) by default — zero bytes of injected JS and zero
//!   speculative network traffic unless the user opts in.
//! * Never runs in Private Mode, while Energy Saver is active, on ad-blocked
//!   URLs, or for local / internal / non-HTTP(S) schemes.
//! * Any document prefetch cache is strictly bounded to a single entry
//!   (`MAX_PREFETCH_ENTRIES = 1`, `MAX_ENTRY_BYTES = 256 KB`, `TTL = 30 s`).

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::navigation;

/// Maximum number of prefetched documents retained at once.
pub const MAX_PREFETCH_ENTRIES: usize = 1;

/// Maximum payload size accepted by [`PrefetchCache`] (256 KiB).
pub const MAX_ENTRY_BYTES: usize = 256 * 1024;

/// Lifetime of a cached prefetched entry before it expires.
pub const TTL: Duration = Duration::from_secs(30);

/// User-configurable preloading intensity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum PreloadMode {
    #[default]
    Off,
    Standard,
    Extended,
}

/// Persisted preloading settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct PreloadConfig {
    pub mode: PreloadMode,
}

/// Policy decision for a candidate preload URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreloadDecision {
    Blocked,
    PreconnectOnly,
    PrefetchAllowed,
}

/// Decide whether `url` may be preconnected or prefetched under the current
/// privacy, energy, and ad-blocker state.
pub fn decide(
    mode: PreloadMode,
    url: &str,
    is_private: bool,
    energy_saver_active: bool,
    adblock_blocked: bool,
) -> PreloadDecision {
    if mode == PreloadMode::Off || is_private || energy_saver_active || adblock_blocked {
        return PreloadDecision::Blocked;
    }

    let Ok(parsed) = Url::parse(url.trim()) else {
        return PreloadDecision::Blocked;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return PreloadDecision::Blocked;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return PreloadDecision::Blocked;
    }
    let Some(host) = parsed.host_str() else {
        return PreloadDecision::Blocked;
    };
    if host.is_empty() || navigation::is_local_host(host) {
        return PreloadDecision::Blocked;
    }

    match mode {
        PreloadMode::Off => PreloadDecision::Blocked,
        PreloadMode::Standard => PreloadDecision::PreconnectOnly,
        PreloadMode::Extended => PreloadDecision::PrefetchAllowed,
    }
}

#[derive(Debug, Clone)]
struct PrefetchEntry {
    url: String,
    body: Vec<u8>,
    inserted_at: Instant,
}

/// Strictly bounded single-slot document prefetch cache.
#[derive(Debug, Default)]
pub struct PrefetchCache {
    slot: Option<PrefetchEntry>,
}

impl PrefetchCache {
    pub fn new() -> Self {
        Self { slot: None }
    }

    /// Store a prefetched payload for `url`, replacing any previous entry.
    ///
    /// Returns `false` and leaves the cache untouched if `url` is empty or
    /// `body` exceeds [`MAX_ENTRY_BYTES`].
    pub fn insert(&mut self, url: impl Into<String>, body: Vec<u8>) -> bool {
        self.insert_at(url, body, Instant::now())
    }

    /// Deterministic variant of [`Self::insert`] using an explicit timestamp.
    pub fn insert_at(&mut self, url: impl Into<String>, body: Vec<u8>, now: Instant) -> bool {
        let url = url.into();
        if url.is_empty() || body.len() > MAX_ENTRY_BYTES {
            return false;
        }
        // Single-slot cap: replacing `self.slot` enforces MAX_PREFETCH_ENTRIES == 1.
        const _: () = assert!(MAX_PREFETCH_ENTRIES == 1);
        self.slot = Some(PrefetchEntry { url, body, inserted_at: now });
        true
    }

    /// Consume and return the cached body for `url` if present and unexpired.
    pub fn take(&mut self, url: &str) -> Option<Vec<u8>> {
        self.take_at(url, Instant::now())
    }

    /// Deterministic variant of [`Self::take`] using an explicit timestamp.
    pub fn take_at(&mut self, url: &str, now: Instant) -> Option<Vec<u8>> {
        let entry = self.slot.as_ref()?;
        if now.saturating_duration_since(entry.inserted_at) >= TTL {
            self.slot = None;
            return None;
        }
        if entry.url == url { self.slot.take().map(|e| e.body) } else { None }
    }

    /// Drop any cached entry immediately.
    pub fn clear(&mut self) {
        self.slot = None;
    }

    /// Number of currently live (unexpired) entries (`0` or `1`).
    pub fn len(&self) -> usize {
        self.len_at(Instant::now())
    }

    /// Deterministic variant of [`Self::len`] using an explicit timestamp.
    pub fn len_at(&self, now: Instant) -> usize {
        match &self.slot {
            Some(entry) if now.saturating_duration_since(entry.inserted_at) < TTL => 1,
            _ => 0,
        }
    }

    /// Whether the cache currently holds no live entry.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Build the lightweight hover-preload script injected into normal web pages.
///
/// Returns an empty string (`""`, 0 bytes) whenever preloading is `Off`, in
/// Private Mode, or while Energy Saver is active.
pub fn build_hover_preload_script(mode: PreloadMode, is_private: bool, energy_saver_active: bool) -> String {
    if mode == PreloadMode::Off || is_private || energy_saver_active {
        return String::new();
    }

    let allow_prefetch = matches!(mode, PreloadMode::Extended);
    format!(
        r#"(function(){{
if(window.__mbPreloadActive)return;
window.__mbPreloadActive=true;
var PREFETCH={allow_prefetch};
var MAX_HOSTS=4;
var DELAY_MS=125;
var hosts=Object.create(null);
var hostCount=0;
var timer=0;
var activeLink=null;
function isLocal(h){{
h=(h||'').toLowerCase();
return !h||h==='localhost'||h==='127.0.0.1'||h==='::1'||h==='[::1]'||h.endsWith('.local')||h.endsWith('.localhost');
}}
function trigger(a){{
if(!document.head||!a||!a.href||a.hasAttribute('download'))return;
var u;
try{{u=new URL(a.href,location.href);}}catch(_){{return;}}
if((u.protocol!=='http:'&&u.protocol!=='https:')||isLocal(u.hostname))return;
if(u.origin!==location.origin&&!hosts[u.origin]&&hostCount<MAX_HOSTS){{
hosts[u.origin]=true;
hostCount++;
var pc=document.createElement('link');
pc.rel='preconnect';
pc.href=u.origin;
pc.setAttribute('data-mb-preconnect','1');
document.head.appendChild(pc);
}}
if(PREFETCH){{
if(u.origin===location.origin&&u.pathname===location.pathname&&u.search===location.search)return;
var prev=document.head.querySelector('link[data-mb-prefetch="1"]');
if(prev){{
if(prev.href===u.href)return;
prev.remove();
}}
var pf=document.createElement('link');
pf.rel='prefetch';
pf.as='document';
pf.href=u.href;
pf.setAttribute('data-mb-prefetch','1');
document.head.appendChild(pf);
}}
}}
document.addEventListener('mouseover',function(ev){{
var t=ev.target&&ev.target.closest?ev.target.closest('a[href]'):null;
if(!t||t===activeLink)return;
activeLink=t;
clearTimeout(timer);
timer=setTimeout(function(){{if(activeLink===t)trigger(t);}},DELAY_MS);
}},{{passive:true}});
document.addEventListener('mouseout',function(ev){{
if(!activeLink)return;
var rel=ev.relatedTarget;
if(rel&&activeLink.contains(rel))return;
clearTimeout(timer);
activeLink=null;
}},{{passive:true}});
}})();"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_serde() {
        let cfg = PreloadConfig::default();
        assert_eq!(cfg.mode, PreloadMode::Off);
        assert_eq!(serde_json::to_string(&cfg).unwrap(), r#"{"mode":"off"}"#);
        assert_eq!(serde_json::from_str::<PreloadConfig>("{}").unwrap(), cfg);
        assert_eq!(serde_json::from_str::<PreloadMode>("\"standard\"").unwrap(), PreloadMode::Standard);
        assert_eq!(serde_json::from_str::<PreloadMode>("\"extended\"").unwrap(), PreloadMode::Extended);
    }

    #[test]
    fn decide_blocks_when_off_private_energy_adblock_or_non_public_http() {
        let public = "https://example.com/article";

        // Normal allowances.
        assert_eq!(decide(PreloadMode::Standard, public, false, false, false), PreloadDecision::PreconnectOnly);
        assert_eq!(decide(PreloadMode::Extended, public, false, false, false), PreloadDecision::PrefetchAllowed);
        assert_eq!(
            decide(PreloadMode::Standard, "http://example.org/page", false, false, false),
            PreloadDecision::PreconnectOnly
        );

        // Mode off / private / energy saver / adblock.
        assert_eq!(decide(PreloadMode::Off, public, false, false, false), PreloadDecision::Blocked);
        assert_eq!(decide(PreloadMode::Extended, public, true, false, false), PreloadDecision::Blocked);
        assert_eq!(decide(PreloadMode::Extended, public, false, true, false), PreloadDecision::Blocked);
        assert_eq!(decide(PreloadMode::Extended, public, false, false, true), PreloadDecision::Blocked);
        assert_eq!(decide(PreloadMode::Standard, public, true, false, false), PreloadDecision::Blocked);

        // Non-HTTP(S), internal, localhost, private IP, credentialed, and malformed URLs.
        let blocked_urls = [
            "",
            "not a url",
            "mbrowser://settings",
            "about:blank",
            "file:///etc/hosts",
            "javascript:alert(1)",
            "data:text/html,hi",
            "ftp://example.com/file",
            "http://localhost:3000/",
            "https://sub.localhost/test",
            "http://printer.local/status",
            "http://127.0.0.1:8080/",
            "http://192.168.1.1/",
            "http://10.0.0.1/",
            "http://[::1]:8000/",
            "https://user:pass@example.com/",
        ];
        for bad in blocked_urls {
            assert_eq!(
                decide(PreloadMode::Extended, bad, false, false, false),
                PreloadDecision::Blocked,
                "{bad:?} must be blocked"
            );
        }
    }

    #[test]
    fn prefetch_cache_single_slot_size_and_ttl() {
        let t0 = Instant::now();
        let mut cache = PrefetchCache::new();
        assert_eq!(cache.len_at(t0), 0);
        assert!(cache.is_empty());

        // Oversized entry rejected.
        assert!(!cache.insert_at("https://a.example/", vec![0u8; MAX_ENTRY_BYTES + 1], t0));
        assert_eq!(cache.len_at(t0), 0);

        // Empty URL rejected.
        assert!(!cache.insert_at("", vec![1, 2, 3], t0));
        assert_eq!(cache.len_at(t0), 0);

        // Exact max size accepted.
        assert!(cache.insert_at("https://a.example/", vec![7u8; MAX_ENTRY_BYTES], t0));
        assert_eq!(cache.len_at(t0), 1);

        // Single-slot eviction: inserting B replaces A.
        assert!(cache.insert_at("https://b.example/", b"hello".to_vec(), t0));
        assert_eq!(cache.len_at(t0), 1);
        assert_eq!(cache.take_at("https://a.example/", t0), None);
        assert_eq!(cache.take_at("https://b.example/", t0), Some(b"hello".to_vec()));
        assert_eq!(cache.len_at(t0), 0);

        // TTL expiry at 30s.
        assert!(cache.insert_at("https://c.example/", b"fresh".to_vec(), t0));
        assert_eq!(cache.len_at(t0 + Duration::from_secs(29)), 1);
        assert_eq!(cache.len_at(t0 + TTL), 0);
        assert_eq!(cache.take_at("https://c.example/", t0 + TTL), None);

        // Clear removes entry.
        assert!(cache.insert_at("https://d.example/", b"x".to_vec(), t0));
        cache.clear();
        assert_eq!(cache.len_at(t0), 0);
        assert_eq!(cache.take_at("https://d.example/", t0), None);
    }

    #[test]
    fn hover_script_is_empty_when_disabled_and_scoped_when_enabled() {
        assert!(build_hover_preload_script(PreloadMode::Off, false, false).is_empty());
        assert!(build_hover_preload_script(PreloadMode::Standard, true, false).is_empty());
        assert!(build_hover_preload_script(PreloadMode::Extended, true, false).is_empty());
        assert!(build_hover_preload_script(PreloadMode::Standard, false, true).is_empty());
        assert!(build_hover_preload_script(PreloadMode::Extended, false, true).is_empty());

        let std_js = build_hover_preload_script(PreloadMode::Standard, false, false);
        assert!(!std_js.is_empty());
        assert!(std_js.contains("PREFETCH=false"));
        assert!(std_js.contains("MAX_HOSTS=4"));
        assert!(std_js.contains("preconnect"));
        assert!(std_js.contains("mouseover"));

        let ext_js = build_hover_preload_script(PreloadMode::Extended, false, false);
        assert!(!ext_js.is_empty());
        assert!(ext_js.contains("PREFETCH=true"));
        assert!(ext_js.contains("prefetch"));
        assert!(ext_js.contains("data-mb-prefetch"));
    }
}
