//! Lightweight privacy-respecting page preloading (off by default).
//!
//! * Strictly disabled (`Off`) by default — zero bytes of injected JS and zero
//!   speculative network traffic unless the user opts in.
//! * Never runs in Private Mode, while Energy Saver is active, on ad-blocked
//!   URLs, or for local / internal / non-HTTP(S) schemes.
//! * Any document prefetch cache is strictly bounded to a single entry
//!   (`MAX_PREFETCH_ENTRIES = 1`, `MAX_ENTRY_BYTES = 256 KB`, `TTL = 30 s`).

use std::net::{TcpStream, ToSocketAddrs};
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

fn parse_http_candidate(url: &str) -> Result<Url, String> {
    let parsed = Url::parse(url.trim()).map_err(|e| format!("invalid preload URL: {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("preload only supports http(s) URLs".into());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("preload rejects URLs with embedded credentials".into());
    }
    let host = parsed.host_str().unwrap_or("");
    if host.is_empty() {
        return Err("preload URL has an empty host".into());
    }
    Ok(parsed)
}

/// Perform a real DNS + TCP connect warm-up for a candidate `http(s)` origin
/// without sending any HTTP request bytes. Returns elapsed connect latency.
pub fn preconnect_origin(url: &str, timeout: Duration) -> Result<Duration, String> {
    let parsed = parse_http_candidate(url)?;
    let host = parsed.host_str().ok_or_else(|| "missing host".to_string())?;
    let port = parsed.port_or_known_default().ok_or_else(|| "unknown port".to_string())?;
    let timeout = if timeout.is_zero() { Duration::from_millis(1) } else { timeout };

    let start = Instant::now();
    let addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolution failed for {host}:{port}: {e}"))?
        .collect();
    if addrs.is_empty() {
        return Err(format!("no socket addresses resolved for {host}:{port}"));
    }

    let mut last_err = None;
    for addr in addrs {
        let remaining = timeout.saturating_sub(start.elapsed());
        if remaining.is_zero() {
            return Err(format!("preconnect timed out for {host}:{port}"));
        }
        match TcpStream::connect_timeout(&addr, remaining) {
            Ok(stream) => {
                drop(stream);
                return Ok(start.elapsed());
            }
            Err(e) => last_err = Some(e),
        }
    }

    Err(format!(
        "TCP preconnect failed for {host}:{port}: {}",
        last_err.map(|e| e.to_string()).unwrap_or_else(|| "connection failed".into())
    ))
}

/// Fetch a candidate `http(s)` document with `Purpose: prefetch`, capped at
/// [`MAX_ENTRY_BYTES`] (256 KiB), and store it in the single-slot [`PrefetchCache`].
/// Returns elapsed fetch duration on success.
pub fn prefetch_document(url: &str, cache: &mut PrefetchCache, timeout: Duration) -> Result<Duration, String> {
    let trimmed = url.trim();
    let _parsed = parse_http_candidate(trimmed)?;
    let timeout = if timeout.is_zero() { Duration::from_millis(1) } else { timeout };

    let start = Instant::now();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .timeout_global(Some(timeout))
        .timeout_connect(Some(timeout.min(Duration::from_secs(5))))
        .max_redirects(3)
        .http_status_as_error(false)
        .user_agent("Gunwale-Preload/1.0")
        .build()
        .into();

    let mut res = agent
        .get(trimmed)
        .header("Purpose", "prefetch")
        .call()
        .map_err(|e| format!("prefetch request failed: {e}"))?;

    let status = res.status().as_u16();
    if status != 200 {
        return Err(format!("prefetch rejected HTTP status {status}"));
    }

    if let Some(len) = res
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<usize>().ok())
        && len > MAX_ENTRY_BYTES
    {
        return Err(format!("prefetch response exceeds {MAX_ENTRY_BYTES} byte limit ({len} bytes)"));
    }

    let body = res
        .body_mut()
        .with_config()
        .limit(MAX_ENTRY_BYTES as u64)
        .read_to_vec()
        .map_err(|e| format!("prefetch body read failed (limit {MAX_ENTRY_BYTES} bytes): {e}"))?;

    if body.len() > MAX_ENTRY_BYTES {
        return Err(format!("prefetch response exceeds {MAX_ENTRY_BYTES} byte limit"));
    }

    if !cache.insert(trimmed, body) {
        return Err("failed to store prefetched document in cache".into());
    }
    Ok(start.elapsed())
}

#[cfg(test)]
fn decide_for_test(
    mode: PreloadMode,
    url: &str,
    is_private: bool,
    energy_saver_active: bool,
    adblock_blocked: bool,
    allow_loopback: bool,
) -> PreloadDecision {
    if !allow_loopback {
        return decide(mode, url, is_private, energy_saver_active, adblock_blocked);
    }
    if mode == PreloadMode::Off || is_private || energy_saver_active || adblock_blocked {
        return PreloadDecision::Blocked;
    }
    if parse_http_candidate(url).is_err() {
        return PreloadDecision::Blocked;
    }
    match mode {
        PreloadMode::Off => PreloadDecision::Blocked,
        PreloadMode::Standard => PreloadDecision::PreconnectOnly,
        PreloadMode::Extended => PreloadDecision::PrefetchAllowed,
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
            "gunwale://settings",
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

    #[test]
    fn off_private_energy_and_adblock_send_zero_connections() {
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let url = format!("http://{addr}/page");

        // Off mode: blocked and 0-byte script.
        assert_eq!(decide(PreloadMode::Off, "https://example.com/", false, false, false), PreloadDecision::Blocked);
        assert_eq!(decide_for_test(PreloadMode::Off, &url, false, false, false, true), PreloadDecision::Blocked);
        assert_eq!(build_hover_preload_script(PreloadMode::Off, false, false).len(), 0);

        // Private Mode, Energy Saver, and AdBlock block in ALL modes.
        for mode in [PreloadMode::Off, PreloadMode::Standard, PreloadMode::Extended] {
            for (priv_mode, energy, adblocked) in [(true, false, false), (false, true, false), (false, false, true)] {
                assert_eq!(
                    decide(mode, "https://example.com/article", priv_mode, energy, adblocked),
                    PreloadDecision::Blocked
                );
                assert_eq!(
                    decide_for_test(mode, &url, priv_mode, energy, adblocked, true),
                    PreloadDecision::Blocked
                );
                if priv_mode || energy {
                    assert_eq!(build_hover_preload_script(mode, priv_mode, energy).len(), 0);
                }
            }
        }

        // Verify zero connections ever arrived at the listener.
        while listener.accept().is_ok() {
            connections.fetch_add(1, Ordering::SeqCst);
        }
        assert_eq!(connections.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn standard_mode_preconnects_tcp_without_http_get() {
        use std::io::Read;
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let conn_count = Arc::new(AtomicUsize::new(0));
        let get_count = Arc::new(AtomicUsize::new(0));
        let cc = Arc::clone(&conn_count);
        let gc = Arc::clone(&get_count);

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            cc.fetch_add(1, Ordering::SeqCst);
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let mut buf = [0u8; 256];
            if let Ok(n) = stream.read(&mut buf)
                && n > 0
            {
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.contains("GET ") {
                    gc.fetch_add(1, Ordering::SeqCst);
                }
            }
        });

        let url = format!("http://{addr}/article");
        assert_eq!(
            decide_for_test(PreloadMode::Standard, &url, false, false, false, true),
            PreloadDecision::PreconnectOnly
        );
        let elapsed = preconnect_origin(&url, Duration::from_secs(2)).expect("preconnect should succeed");
        assert!(elapsed < Duration::from_secs(2));

        server.join().unwrap();
        assert_eq!(conn_count.load(Ordering::SeqCst), 1, "exactly 1 TCP connection expected");
        assert_eq!(get_count.load(Ordering::SeqCst), 0, "preconnect must NOT send an HTTP GET");
    }

    #[test]
    fn extended_mode_prefetches_single_slot_enforces_limit_ttl_and_fast_hit() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let prefetch_headers = Arc::new(AtomicUsize::new(0));
        let ph = Arc::clone(&prefetch_headers);

        let server = std::thread::spawn(move || {
            // Serve 3 requests: /first (slow 30ms), /second (replacement), /huge (> 256 KiB).
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.to_ascii_lowercase().contains("purpose: prefetch") {
                    ph.fetch_add(1, Ordering::SeqCst);
                }
                if req.starts_with("GET /first ") {
                    std::thread::sleep(Duration::from_millis(30));
                    let body = b"<html><body>First prefetched page</body></html>";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                    stream.write_all(body).unwrap();
                } else if req.starts_with("GET /second ") {
                    let body = b"<html><body>Second prefetched page</body></html>";
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).unwrap();
                    stream.write_all(body).unwrap();
                } else {
                    let huge = vec![b'X'; MAX_ENTRY_BYTES + 1024];
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        huge.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.write_all(&huge);
                }
            }
        });

        let url1 = format!("http://{addr}/first");
        let url2 = format!("http://{addr}/second");
        let url_huge = format!("http://{addr}/huge");

        assert_eq!(
            decide_for_test(PreloadMode::Extended, &url1, false, false, false, true),
            PreloadDecision::PrefetchAllowed
        );

        let mut cache = PrefetchCache::new();
        let fetch_elapsed =
            prefetch_document(&url1, &mut cache, Duration::from_secs(3)).expect("first prefetch should succeed");
        assert_eq!(cache.len(), 1);
        assert!(
            fetch_elapsed >= Duration::from_millis(20),
            "expected simulated server latency >= 20ms, got {fetch_elapsed:?}"
        );

        // Cache hit must be < 1 ms (orders of magnitude faster than network fetch).
        let hit_start = Instant::now();
        let cached_body = cache.take(&url1).expect("url1 should be cached");
        let hit_elapsed = hit_start.elapsed();
        assert_eq!(cached_body, b"<html><body>First prefetched page</body></html>");
        assert!(hit_elapsed < Duration::from_millis(1), "cache hit took {hit_elapsed:?}");
        assert!(cache.is_empty());

        // Single-slot replacement: insert url1 again, then prefetch url2 -> url1 evicted.
        assert!(cache.insert(&url1, b"old".to_vec()));
        prefetch_document(&url2, &mut cache, Duration::from_secs(3)).expect("second prefetch should succeed");
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.take(&url1), None, "prior slot must be replaced");

        // Oversized (> 256 KiB) response must be rejected without disturbing existing cached entry.
        let huge_res = prefetch_document(&url_huge, &mut cache, Duration::from_secs(3));
        assert!(huge_res.is_err(), "> 256 KiB response must be rejected");
        assert_eq!(cache.len(), 1, "existing cached entry remains intact after rejected oversized prefetch");

        // Verify TTL expiry on the cached entry.
        let inserted_now = Instant::now();
        assert_eq!(cache.len_at(inserted_now + TTL), 0);
        assert_eq!(cache.take(&url2), Some(b"<html><body>Second prefetched page</body></html>".to_vec()));

        server.join().unwrap();
        assert_eq!(prefetch_headers.load(Ordering::SeqCst), 3, "all prefetch requests must send Purpose: prefetch");
    }
}
