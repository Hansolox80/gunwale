//! Real favicons for tabs, bookmarks, history and Quick Links, without slowing
//! pages down or growing memory.
//!
//! * **Discovery**: after a page finishes loading, Rust asks the page (with a
//!   one-off `evaluate_script`, not a resident script) for its best
//!   `<link rel="icon">`. Pages never get a new IPC command for this.
//! * **Download** happens on a dedicated fetcher thread ([`spawn_fetcher`]):
//!   short timeouts, a 512 KB cap, `Content-Type` checks, no cookies.
//! * **Normalisation**: raster icons are decoded and, when larger than
//!   [`ICON_SIZE`] px, resized (Lanczos) to a crisp HiDPI PNG. SVG icons are
//!   kept as vectors after [`sanitize_svg`] (no scripts, handlers or external
//!   references).
//! * **Cache**: a strictly bounded in-memory LRU ([`FaviconCache`]: 64 icons /
//!   1 MB) in front of the SQLite table (14-day TTL, 8 MB budget). The UI loads
//!   icons from the internal scheme (`<scheme>://favicon/<key>`) with random,
//!   unguessable keys, so websites cannot probe which sites were visited.

use std::collections::hash_map::{DefaultHasher, RandomState};
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{BuildHasher, BuildHasherDefault, Hasher};
use std::io::Cursor;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use url::Url;

use crate::outside::{self, is_local};
use crate::storage::{Job, StorageHandle};

/// Edge of stored raster icons: 64 px = 32 px at 2x / 16 px at 4x.
pub const ICON_SIZE: u32 = 64;
/// Largest icon download accepted.
pub const MAX_DOWNLOAD: u64 = 512 * 1024;
/// Memory cache limits.
pub const CACHE_ENTRIES: usize = 64;
pub const CACHE_BYTES: usize = 1024 * 1024;

/// Random 64-bit key (hex). Keys are stored with the icon, never derived
/// from the site, so they reveal nothing.
pub fn new_key() -> String {
    let mut h = RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    format!("{:016x}", h.finish())
}

/// A key is exactly 16 lowercase hex digits.
pub fn is_valid_key(key: &str) -> bool {
    key.len() == 16 && key.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `https://host[:port]` for web URLs; `None` for anything else.
pub fn origin_of(url: &str) -> Option<String> {
    let u = Url::parse(url).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    Some(u.origin().ascii_serialization())
}

/// Built-in crisp SVG asset path for default Quick Links (zero network, zero RAM).
pub fn default_quicklink_icon(url: &str) -> Option<&'static str> {
    let u = Url::parse(url).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    let host = u.host_str()?.trim_end_matches('.').to_ascii_lowercase();
    let bare = host.strip_prefix("www.").unwrap_or(&host);
    match bare {
        "wikipedia.org" => Some("/assets/ql/wikipedia.svg"),
        "github.com" => Some("/assets/ql/github.svg"),
        "youtube.com" => Some("/assets/ql/youtube.svg"),
        "news.ycombinator.com" => Some("/assets/ql/hackernews.svg"),
        _ => None,
    }
}

/// Returns the `www.`-toggled origin for `url`, if it is an HTTP(S) URL with a domain host.
fn toggled_www_origin(u: &Url) -> Option<String> {
    let host = u.host_str()?;
    let alt_host = if let Some(stripped) = host.strip_prefix("www.") {
        if stripped.is_empty() {
            return None;
        }
        stripped.to_string()
    } else {
        format!("www.{host}")
    };
    let mut alt = u.clone();
    alt.set_host(Some(&alt_host)).ok()?;
    Some(alt.origin().ascii_serialization())
}

/// Look up a cached favicon key for `url`, first trying its exact origin and
/// then toggling a leading `www.` on the host (e.g. `https://reddit.com` <-> `https://www.reddit.com`).
pub fn lookup_favicon_key<'a>(keys: &'a HashMap<String, String>, url: &str) -> Option<&'a str> {
    let u = Url::parse(url).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    let origin = u.origin().ascii_serialization();
    if let Some(key) = keys.get(&origin) {
        return Some(key.as_str());
    }
    let alt_origin = toggled_www_origin(&u)?;
    keys.get(&alt_origin).map(String::as_str)
}

/// Insert `url`'s exact origin and its `www.`-toggled counterpart into `out`
/// for zero-network SQLite cache warming.
pub fn collect_lookup_origins(url: &str, out: &mut HashSet<String>) {
    let Ok(u) = Url::parse(url) else { return };
    if !matches!(u.scheme(), "http" | "https") {
        return;
    }
    out.insert(u.origin().ascii_serialization());
    if let Some(alt) = toggled_www_origin(&u) {
        out.insert(alt);
    }
}

// ---------------------------------------------------------------------------
// Memory cache
// ---------------------------------------------------------------------------

/// LRU bounded by entry count and total bytes.
#[derive(Default)]
pub struct FaviconCache {
    map: HashMap<String, (String, Arc<[u8]>)>,
    order: VecDeque<String>,
    bytes: usize,
}

pub type SharedFavicons = Arc<Mutex<FaviconCache>>;

pub fn shared_cache() -> SharedFavicons {
    Arc::new(Mutex::new(FaviconCache::default()))
}

impl FaviconCache {
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn insert(&mut self, key: String, mime: String, data: Vec<u8>) {
        if data.len() > CACHE_BYTES {
            return;
        }
        if let Some((_, old)) = self.map.remove(&key) {
            self.bytes -= old.len();
            self.order.retain(|k| k != &key);
        }
        self.bytes += data.len();
        self.order.push_back(key.clone());
        self.map.insert(key, (mime, data.into()));
        while self.map.len() > CACHE_ENTRIES || self.bytes > CACHE_BYTES {
            let Some(oldest) = self.order.pop_front() else { break };
            if let Some((_, d)) = self.map.remove(&oldest) {
                self.bytes -= d.len();
            }
        }
    }

    /// Returns the icon and marks it as recently used.
    pub fn get(&mut self, key: &str) -> Option<(String, Arc<[u8]>)> {
        let hit = self.map.get(key).cloned()?;
        if let Some(pos) = self.order.iter().position(|k| k == key)
            && let Some(k) = self.order.remove(pos)
        {
            self.order.push_back(k);
        }
        Some(hit)
    }
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

/// Evaluated in the page once it has loaded. Returns the page's origin and, on
/// the next line, the best icon URL (SVG first, then the PNG closest to 64 px),
/// or "" when none is declared. See [`declared_icon`].
pub const DISCOVERY_SCRIPT: &str = r#"(function(){var b="",s=-1,l=document.querySelectorAll('link[rel~="icon" i],link[rel="shortcut icon" i],link[rel~="apple-touch-icon" i]');for(var i=0;i<l.length;i++){var e=l[i],h=e.href;if(!h)continue;var t=(e.type||"").toLowerCase(),r=(e.rel||"").toLowerCase(),v=0;if(t.indexOf("svg")>=0||/\.svg([?#]|$)/i.test(h))v=1000;else{var m=/(\d+)x(\d+)/.exec((e.sizes&&e.sizes.value)||""),n=m?parseInt(m[1],10):(r.indexOf("apple")>=0?180:16);v=n>=32?500-Math.abs(64-n):n;}if(r.indexOf("apple")>=0)v-=50;if(v>s){s=v;b=h;}}return location.origin+"\n"+b;})()"#;

/// The icon URL in a [`DISCOVERY_SCRIPT`] result, or `None` when another page
/// answered: the tab may have moved on (or not yet) while the script ran.
pub fn declared_icon<'a>(page_url: &str, result: &'a str) -> Option<&'a str> {
    let (origin, icon) = result.split_once('\n')?;
    (origin_of(origin)? == origin_of(page_url)?).then_some(icon)
}

/// Decide which URL to fetch for a page: the declared icon if it is a usable
/// web or `data:` URL, otherwise `/favicon.ico` of the page's origin.
/// Icons on local-network addresses are only accepted for local pages, and those of secure pages
/// are asked for in a secure way, as the engines do with pictures.
pub fn choose_icon_url(page_url: &str, declared: &str) -> Option<String> {
    let page = Url::parse(page_url).ok()?;
    if !matches!(page.scheme(), "http" | "https") {
        return None;
    }
    let declared = declared.trim();
    if declared.starts_with("data:image/") && declared.len() <= (MAX_DOWNLOAD as usize) * 2 {
        return Some(declared.to_string());
    }
    if let Ok(icon) = Url::parse(declared)
        && let Some(icon) = safe_icon_url(&page, icon)
    {
        return Some(icon.to_string());
    }
    page.join("/favicon.ico").ok().map(|u| u.to_string())
}

/// Where an icon may be asked for: on the web, never in the local network from a page outside it,
/// and never in a weaker way than the page itself. A `data:` URL is not one that can be asked for.
pub fn safe_icon_url(page: &Url, mut icon: Url) -> Option<Url> {
    if !matches!(page.scheme(), "http" | "https") || !matches!(icon.scheme(), "http" | "https") {
        return None;
    }
    if !(is_local(page) || !is_local(&icon)) {
        return None;
    }
    if page.scheme() == "https" && !is_local(&icon) {
        let _ = icon.set_scheme("https");
    }
    Some(icon)
}

// ---------------------------------------------------------------------------
// Normalisation and sanitisation
// ---------------------------------------------------------------------------

/// Accept an SVG only if it is a plain vector image: no scripts, event
/// handlers, foreign content, entities, or references outside the document.
/// Internal pages also display icons through `<img>` (where SVG scripts never
/// run) and with a strict CSP, so this is defence in depth.
pub fn sanitize_svg(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() as u64 > MAX_DOWNLOAD {
        return None;
    }
    let lower = std::str::from_utf8(bytes).ok()?.to_ascii_lowercase();
    let safe = lower.contains("<svg")
        && runs_nothing(&lower)
        && (!lower.contains("&#") || runs_nothing(&with_letters(&lower)));
    safe.then(|| bytes.to_vec())
}

/// The numbers that stand for letters (`&#106;`, `&#x6a;`) as those letters.
fn with_letters(text: &str) -> String {
    let mut parts = text.split("&#");
    let mut out = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let letter = part.split_once(';').and_then(|(number, rest)| {
            let code = match number.strip_prefix('x') {
                Some(hex) => u32::from_str_radix(hex, 16),
                None => number.parse(),
            };
            Some((char::from_u32(code.ok()?)?, rest))
        });
        match letter {
            Some((letter, rest)) => {
                out.push(letter.to_ascii_lowercase());
                out.push_str(rest);
            }
            None => out.push_str(part),
        }
    }
    out
}

fn runs_nothing(lower: &str) -> bool {
    // An address may have line ends and tabs between its letters.
    let joined: String = lower.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
    if joined.contains("javascript:") || ["<!entity", "<!doctype", "@import"].iter().any(|f| lower.contains(f)) {
        return false;
    }
    // By the name behind a prefix too: `<x:script>` is a script when `x` stands for SVG.
    const FORBIDDEN: [&str; 7] = ["script", "foreignobject", "iframe", "embed", "object", "handler", "listener"];
    let runs = |tag: &str| {
        let name = tag.split(|c: char| c.is_whitespace() || matches!(c, '>' | '/')).next().unwrap_or_default();
        FORBIDDEN.contains(&name.rsplit(':').next().unwrap_or_default())
    };
    if lower.split('<').skip(1).any(runs) {
        return false;
    }
    // Attributes: handlers of events, what an animation makes one of, and addresses outside the drawing.
    for (at, _) in lower.match_indices('=') {
        let before = lower[..at].trim_end();
        let name = before
            .rsplit(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '/'))
            .next()
            .unwrap_or_default();
        let value = lower[at + 1..].trim_start().trim_start_matches(['"', '\'']).trim_start();
        let is_handler =
            |name: &str| name.len() > 2 && name.starts_with("on") && name.bytes().all(|b| b.is_ascii_alphabetic());
        let refused = match name.rsplit(':').next().unwrap_or_default() {
            "href" | "src" => !value.starts_with('#'),
            "attributename" => {
                let target = value.split(['"', '\'']).next().unwrap_or_default().trim();
                target.ends_with("href") || is_handler(target)
            }
            name => is_handler(name),
        };
        if refused {
            return false;
        }
    }
    lower.match_indices("url(").all(|(at, _)| lower[at + 4..].trim_start_matches(['"', '\'', ' ']).starts_with('#'))
}

/// A stored picture as an icon file of the desktop. One that is drawn (SVG) has none.
pub fn to_ico(png: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    let picture = image::load_from_memory_with_format(png, image::ImageFormat::Png).map_err(std::io::Error::other)?;
    picture
        .into_rgba8()
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Ico)
        .map_err(std::io::Error::other)?;
    Ok(out)
}

/// Decode a raster icon, keeping its pixels. Other formats are refused by the limits.
fn decode_raster(bytes: &[u8]) -> Option<image::RgbaImage> {
    let reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(32 * 1024 * 1024);
    let mut reader = reader;
    reader.limits(limits);
    // One pixel format from here on: the resizer is compiled once, not once per format.
    reader.decode().ok().map(image::DynamicImage::into_rgba8)
}

fn encode_icon(mut img: image::RgbaImage) -> Option<Vec<u8>> {
    if let Some((width, height)) = shrink_to_fit(img.dimensions(), (ICON_SIZE, ICON_SIZE)) {
        img = image::imageops::resize(&img, width, height, image::imageops::FilterType::Lanczos3);
    }
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

/// Decode a raster icon and return a PNG no larger than [`ICON_SIZE`].
/// Small icons are re-encoded as-is (never upscaled).
pub fn normalize_raster(bytes: &[u8]) -> Option<Vec<u8>> {
    encode_icon(decode_raster(bytes)?)
}

/// Like [`normalize_raster`], but only a picture that is square: an app of the desktop draws its
/// picture in a square and a wide one would be squeezed there.
pub fn normalize_raster_square(bytes: &[u8]) -> Option<Vec<u8>> {
    let img = decode_raster(bytes)?;
    (img.width() == img.height()).then(|| encode_icon(img))?
}

/// Size that fits `(width, height)` inside `max` with the same proportions, or
/// `None` if it already fits. Images are never enlarged.
pub fn shrink_to_fit((width, height): (u32, u32), max: (u32, u32)) -> Option<(u32, u32)> {
    if width <= max.0 && height <= max.1 {
        return None;
    }
    let ratio = f64::min(f64::from(max.0) / f64::from(width), f64::from(max.1) / f64::from(height));
    let scale = |side: u32| ((f64::from(side) * ratio).round() as u32).max(1);
    Some((scale(width), scale(height)))
}

fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let text = String::from_utf8_lossy(head).to_ascii_lowercase();
    text.trim_start().starts_with("<?xml") && text.contains("<svg") || text.trim_start().starts_with("<svg")
}

/// The media type of an icon is one that a picture can come with. An HTML error page served at
/// `/favicon.ico` is not one.
fn acceptable_icon_type(content_type: &str) -> Option<String> {
    let ct = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let acceptable = ct.is_empty()
        || ct.starts_with("image/")
        || ct == "application/octet-stream"
        || ct == "binary/octet-stream"
        || ct == "text/plain"
        || ct == "application/xml"
        || ct == "text/xml";
    acceptable.then_some(ct)
}

/// Validate the server's content type and turn the body into a stored icon:
/// `(mime, bytes)`.
pub fn process(content_type: &str, bytes: &[u8]) -> Option<(String, Vec<u8>)> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_DOWNLOAD {
        return None;
    }
    let ct = acceptable_icon_type(content_type)?;
    if ct.contains("svg") || looks_like_svg(bytes) {
        return sanitize_svg(bytes).map(|svg| ("image/svg+xml".to_string(), svg));
    }
    normalize_raster(bytes).map(|png| ("image/png".to_string(), png))
}

/// A raster picture for the icon of an installed site: a drawn (SVG) picture has no pixels that a
/// shortcut or a taskbar button could show, and only a square one fits there.
pub fn process_square_png(content_type: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_DOWNLOAD {
        return None;
    }
    let ct = acceptable_icon_type(content_type)?;
    if ct.contains("svg") || looks_like_svg(bytes) {
        return None;
    }
    normalize_raster_square(bytes)
}

/// Decode a `data:image/...` URL into `(content type, bytes)`.
pub fn decode_data_url(url: &str) -> Option<(String, Vec<u8>)> {
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let base64 = meta.ends_with(";base64");
    let ct = meta.trim_end_matches(";base64").split(';').next().unwrap_or("").to_string();
    let bytes = if base64 { decode_base64(data)? } else { percent_decode(data) };
    Some((ct, bytes))
}

fn decode_base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut buf, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        buf = (buf << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Some(out)
}

fn percent_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            // From the bytes: the address comes from the page, and a letter can start after the `%`.
            && let Some(&[high, low]) = b.get(i + 1..i + 3)
            && let Some((high, low)) = char::from(high).to_digit(16).zip(char::from(low).to_digit(16))
        {
            out.push((high * 16 + low) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

// ---------------------------------------------------------------------------
// Fetcher thread
// ---------------------------------------------------------------------------

/// Queue of icons to download. Cloneable and thread-safe.
#[derive(Clone)]
pub struct Fetcher {
    tx: mpsc::Sender<(String, String)>,
}

impl Fetcher {
    pub fn fetch(&self, origin: String, icon_url: String) {
        let _ = self.tx.send((origin, icon_url));
    }
}

/// What was asked for a moment ago: several tabs of a site want the same icon at once, and a site
/// without one would be asked again with every page.
#[derive(Default)]
struct Recent(HashMap<u64, Instant>);

impl Recent {
    const WITH_ICON: Duration = Duration::from_secs(10);
    const WITHOUT: Duration = Duration::from_secs(10 * 60);

    /// The icon can be in its address, so only a number of it is kept.
    fn id(origin: &str, url: &str) -> u64 {
        BuildHasherDefault::<DefaultHasher>::default().hash_one((origin, url))
    }

    fn is_waiting(&self, origin: &str, url: &str, now: Instant) -> bool {
        self.0.get(&Self::id(origin, url)).is_some_and(|until| now < *until)
    }

    fn note(&mut self, origin: &str, url: &str, found: bool, now: Instant) {
        self.0.retain(|_, until| now < *until);
        self.0.insert(Self::id(origin, url), now + if found { Self::WITH_ICON } else { Self::WITHOUT });
    }
}

/// Start the fetcher. Downloads run one at a time (icons are tiny), each with
/// a hard time limit, and results go to the storage thread.
pub fn spawn_fetcher(storage: StorageHandle) -> Fetcher {
    let (tx, rx) = mpsc::channel::<(String, String)>();
    let spawned = std::thread::Builder::new().name("favicons".into()).spawn(move || {
        let guard = outside::Guard::default();
        let config = ureq::Agent::config_builder()
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .provider(ureq::tls::TlsProvider::NativeTls)
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .timeout_global(Some(Duration::from_secs(8)))
            .timeout_connect(Some(Duration::from_secs(4)))
            .max_redirects(0)
            .http_status_as_error(true)
            .user_agent("Mozilla/5.0 (favicon)")
            .build();
        let agent = guard.agent(config);
        let mut recent = Recent::default();
        for (origin, url) in rx {
            if recent.is_waiting(&origin, &url, Instant::now()) {
                continue;
            }
            guard.ask_for(&origin);
            let icon = download(&agent, &url).and_then(|(ct, body)| process(&ct, &body)).or_else(|| {
                // Fall back to /favicon.ico when the declared icon failed.
                let fallback = Url::parse(&origin).ok()?.join("/favicon.ico").ok()?.to_string();
                if fallback == url {
                    return None;
                }
                download(&agent, &fallback).and_then(|(ct, body)| process(&ct, &body))
            });
            recent.note(&origin, &url, icon.is_some(), Instant::now());
            if let Some((mime, data)) = icon {
                storage.send(Job::PutFavicon { origin, mime, data });
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("could not start the favicon thread: {e}");
    }
    Fetcher { tx }
}

const MAX_REDIRECTS: usize = 4;

/// Redirects are followed here, one by one, because of where they may lead.
fn download(agent: &ureq::Agent, url: &str) -> Option<(String, Vec<u8>)> {
    if url.starts_with("data:") {
        return decode_data_url(url);
    }
    let mut url = Url::parse(url).ok()?;
    for _ in 0..=MAX_REDIRECTS {
        let mut res = agent.get(url.as_str()).call().ok()?;
        let header = |name| res.headers().get(name).and_then(|v| v.to_str().ok());
        if res.status().is_redirection() {
            url = outside::redirect(&url, header("location")?)?;
            continue;
        }
        let ct = header("content-type").unwrap_or("").to_string();
        let body = res.body_mut().with_config().limit(MAX_DOWNLOAD).read_to_vec().ok()?;
        return Some((ct, body));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 30, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img).write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    fn dims(bytes: &[u8]) -> (u32, u32) {
        let img = image::load_from_memory(bytes).unwrap();
        (img.width(), img.height())
    }

    #[test]
    fn icons_are_never_taken_from_another_page() {
        let wiki = "https://en.wikipedia.org\nhttps://en.wikipedia.org/w.png";
        assert_eq!(declared_icon("https://en.wikipedia.org/wiki/A", wiki), Some("https://en.wikipedia.org/w.png"));
        assert_eq!(declared_icon("https://github.com/", wiki), None);
        assert_eq!(declared_icon("https://github.com/", "https://github.com\n"), Some(""));
        assert_eq!(declared_icon("https://github.com/", ""), None);
        assert_eq!(declared_icon("about:blank", "null\n"), None);
    }

    #[test]
    fn shrinking_keeps_proportions_and_never_enlarges() {
        assert_eq!(shrink_to_fit((64, 64), (64, 64)), None);
        assert_eq!(shrink_to_fit((16, 16), (64, 64)), None);
        assert_eq!(shrink_to_fit((256, 128), (64, 64)), Some((64, 32)));
        assert_eq!(shrink_to_fit((4000, 3000), (1920, 1080)), Some((1440, 1080)));
        assert_eq!(shrink_to_fit((5000, 1), (64, 64)), Some((64, 1)));
    }

    #[test]
    fn an_icon_is_asked_for_again_after_a_while() {
        let start = Instant::now();
        let later = |secs| start + Duration::from_secs(secs);
        let mut recent = Recent::default();
        recent.note("https://a.example", "https://a.example/i.png", true, start);
        recent.note("https://b.example", "https://b.example/favicon.ico", false, start);
        assert!(recent.is_waiting("https://a.example", "https://a.example/i.png", later(1)));
        assert!(!recent.is_waiting("https://a.example", "https://a.example/other.png", later(1)));
        // After "clear browsing data" the next page of the site brings its icon back.
        assert!(!recent.is_waiting("https://a.example", "https://a.example/i.png", later(10)));
        assert!(recent.is_waiting("https://b.example", "https://b.example/favicon.ico", later(599)));
        assert!(!recent.is_waiting("https://b.example", "https://b.example/favicon.ico", later(600)));
        recent.note("https://c.example", "https://c.example/i.png", true, later(600));
        assert_eq!(recent.0.len(), 1, "what is over leaves the memory");
    }

    #[test]
    fn letters_after_a_percent_sign_are_not_cut() {
        // The page writes this address: cutting it in the middle of `é` ended the program.
        assert_eq!(percent_decode("%aé%é%2"), "%aé%é%2".as_bytes());
        assert_eq!(percent_decode("%41%c3%A9%+1"), "Aé%+1".as_bytes());
    }

    #[test]
    fn keys_are_random_and_validated() {
        let a = new_key();
        assert!(is_valid_key(&a));
        assert_ne!(a, new_key());
        assert!(!is_valid_key("../../etc/passwd"));
        assert!(!is_valid_key("ABCDEF0123456789"));
    }

    #[test]
    fn origins() {
        assert_eq!(origin_of("https://www.example.com/a?b").as_deref(), Some("https://www.example.com"));
        assert_eq!(origin_of("http://localhost:8080/x").as_deref(), Some("http://localhost:8080"));
        assert_eq!(origin_of("file:///etc/passwd"), None);
        assert_eq!(origin_of(&crate::branding::internal_url("settings")), None);
    }

    #[test]
    fn large_icons_are_downscaled_small_ones_kept() {
        let big = normalize_raster(&png(512, 512)).unwrap();
        assert_eq!(dims(&big), (ICON_SIZE, ICON_SIZE));
        let wide = normalize_raster(&png(256, 128)).unwrap();
        assert_eq!(dims(&wide), (ICON_SIZE, ICON_SIZE / 2), "aspect ratio is preserved");
        let small = normalize_raster(&png(16, 16)).unwrap();
        assert_eq!(dims(&small), (16, 16), "never upscaled");
        assert!(normalize_raster(b"<html>not an image</html>").is_none());
    }

    #[test]
    fn content_type_is_validated() {
        assert!(process("image/png", &png(32, 32)).is_some());
        assert!(process("image/x-icon; charset=binary", &png(32, 32)).is_some());
        assert!(process("text/html", &png(32, 32)).is_none(), "HTML error pages are refused");
        assert!(process("image/png", &[]).is_none());
        let huge = vec![0u8; MAX_DOWNLOAD as usize + 1];
        assert!(process("image/png", &huge).is_none());
    }

    #[test]
    fn an_app_icon_is_a_square_picture_not_a_drawing() {
        assert_eq!(dims(&process_square_png("image/png", &png(180, 180)).unwrap()), (64, 64));
        assert_eq!(dims(&process_square_png("image/png", &png(48, 48)).unwrap()), (48, 48));
        assert!(process_square_png("image/png", &png(256, 128)).is_none(), "a wide picture is not an app icon");
        assert!(process_square_png("text/html", &png(64, 64)).is_none());
        let svg =
            br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect width="16" height="16"/></svg>"#;
        assert!(process_square_png("image/svg+xml", svg).is_none(), "a drawing has no pixels for a shortcut");
        assert!(process_square_png("image/png", svg).is_none());
        assert!(normalize_raster_square(&png(16, 16)).is_some());
        assert!(normalize_raster_square(b"not a picture").is_none());
    }

    #[test]
    fn clean_svg_is_kept_as_vector() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><defs><linearGradient id="g"/></defs><circle cx="8" cy="8" r="6" fill="url(#g)"/><use href="#g"/></svg>"##;
        let (mime, out) = process("image/svg+xml", svg).unwrap();
        assert_eq!(mime, "image/svg+xml");
        assert_eq!(out, svg.to_vec());
    }

    #[test]
    fn malicious_svg_is_rejected() {
        for bad in [
            r#"<svg><script>alert(1)</script></svg>"#,
            r#"<svg onload="alert(1)"></svg>"#,
            r#"<svg><rect ONCLICK = "x()"/></svg>"#,
            r#"<svg><a href="javascript:alert(1)"><rect/></a></svg>"#,
            r#"<svg><image href="https://tracker.example/p.png"/></svg>"#,
            r#"<svg><foreignObject><div>x</div></foreignObject></svg>"#,
            r#"<!DOCTYPE svg [<!ENTITY x "y">]><svg>&x;</svg>"#,
            r#"<svg><style>@import url(https://evil.example/a.css);</style></svg>"#,
            r#"<svg><rect fill="url(https://evil.example/#x)"/></svg>"#,
            r#"<svg xmlns:x="http://www.w3.org/2000/svg"><x:script>alert(1)</x:script></svg>"#,
            r#"<svg><a href = "&#106;avascript:alert(1)"><rect/></a></svg>"#,
            r#"<svg><a><animate attributeName="xlink:href" values="x"/></a></svg>"#,
            r##"<svg><a href="#a"><set attributeName='onclick' to="x()"/></a></svg>"##,
            r##"<svg><a href="#a"><set to="java&#x0A;script:x()"/></a></svg>"##,
            r#"<?xml-stylesheet href="https://evil.example/a.css"?><svg/>"#,
        ] {
            assert!(sanitize_svg(bad.as_bytes()).is_none(), "{bad}");
        }
        assert!(sanitize_svg(b"not svg at all").is_none());
    }

    #[test]
    fn data_urls_are_decoded() {
        let (ct, bytes) = decode_data_url("data:image/svg+xml,%3Csvg%3E%3C/svg%3E").unwrap();
        assert_eq!(ct, "image/svg+xml");
        assert_eq!(bytes, b"<svg></svg>");
        let (ct, bytes) = decode_data_url("data:image/png;base64,iVBORw0KGgo=").unwrap();
        assert_eq!(ct, "image/png");
        assert_eq!(bytes, [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        assert!(decode_data_url("data:image/png;base64,!!!").is_none());
    }

    #[test]
    fn icon_url_choice_and_fallback() {
        assert_eq!(
            choose_icon_url("https://example.com/a/b", "https://cdn.example.com/i.svg").as_deref(),
            Some("https://cdn.example.com/i.svg")
        );
        assert_eq!(
            choose_icon_url("https://example.com/a/b", "").as_deref(),
            Some("https://example.com/favicon.ico"),
            "fallback to /favicon.ico"
        );
        assert_eq!(
            choose_icon_url("https://example.com/", "javascript:alert(1)").as_deref(),
            Some("https://example.com/favicon.ico")
        );
        assert_eq!(
            choose_icon_url("https://example.com/", "http://192.168.1.1/admin").as_deref(),
            Some("https://example.com/favicon.ico"),
            "public pages cannot point the fetcher at the local network"
        );
        assert_eq!(
            choose_icon_url("http://localhost:3000/", "http://localhost:3000/i.png").as_deref(),
            Some("http://localhost:3000/i.png")
        );
        assert_eq!(choose_icon_url(&crate::branding::internal_url("newtab"), ""), None);
        assert_eq!(
            choose_icon_url("https://example.com/", "http://cdn.example.com/i.png").as_deref(),
            Some("https://cdn.example.com/i.png"),
            "nobody on the way sees which page it is for"
        );
    }

    #[test]
    fn an_icon_is_found_behind_redirects() {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok);
                let asked = lines.next().unwrap_or_default();
                while lines.next().is_some_and(|line| !line.is_empty()) {}
                let answer = if asked.contains("/icon") {
                    "200 OK\r\nContent-Type: image/png\r\nContent-Length: 3\r\n\r\nabc"
                } else if asked.contains("/one") {
                    "301 Moved\r\nLocation: /two\r\nContent-Length: 0\r\n\r\n"
                } else if asked.contains("/two") {
                    "302 Found\r\nLocation: icon\r\nContent-Length: 0\r\n\r\n"
                } else {
                    "302 Found\r\nLocation: /round\r\nContent-Length: 0\r\n\r\n"
                };
                // Each answer ends its connection. Without saying so, the next request may take it again.
                let _ = write!(stream, "HTTP/1.1 {}", answer.replacen("\r\n", "\r\nConnection: close\r\n", 1));
            }
        });
        let agent: ureq::Agent = ureq::Agent::config_builder().max_redirects(0).build().into();
        let icon = download(&agent, &format!("{address}/one"));
        assert_eq!(icon, Some(("image/png".to_string(), b"abc".to_vec())));
        assert_eq!(download(&agent, &format!("{address}/round")), None, "it leads nowhere");
    }

    #[test]
    fn cache_is_bounded_and_lru() {
        let mut c = FaviconCache::default();
        for i in 0..(CACHE_ENTRIES + 10) {
            c.insert(format!("{i:016x}"), "image/png".into(), vec![0; 100]);
        }
        assert_eq!(c.len(), CACHE_ENTRIES);
        assert!(c.get(&format!("{:016x}", 0)).is_none(), "oldest evicted");
        // Touching an entry protects it from eviction across CACHE_ENTRIES - 1 new inserts.
        let keep = format!("{:016x}", 20);
        assert!(c.get(&keep).is_some());
        for i in 1000..(1000 + CACHE_ENTRIES - 1) {
            c.insert(format!("{i:016x}"), "image/png".into(), vec![0; 100]);
        }
        assert!(c.get(&keep).is_some());
        // Byte budget.
        let mut c = FaviconCache::default();
        for i in 0..40 {
            c.insert(format!("{i:016x}"), "image/png".into(), vec![0; 100 * 1024]);
        }
        assert!(c.bytes() <= CACHE_BYTES);
        assert!(c.len() <= CACHE_BYTES / (100 * 1024));
    }

    #[test]
    fn quicklink_default_icons_and_www_fallback_lookup() {
        assert_eq!(default_quicklink_icon("https://www.wikipedia.org/"), Some("/assets/ql/wikipedia.svg"));
        assert_eq!(default_quicklink_icon("https://WIKIPEDIA.ORG/wiki/Rust"), Some("/assets/ql/wikipedia.svg"));
        assert_eq!(default_quicklink_icon("https://github.com/"), Some("/assets/ql/github.svg"));
        assert_eq!(default_quicklink_icon("https://www.youtube.com/watch?v=1"), Some("/assets/ql/youtube.svg"));
        assert_eq!(default_quicklink_icon("https://news.ycombinator.com/"), Some("/assets/ql/hackernews.svg"));
        assert_eq!(default_quicklink_icon("https://reddit.com/"), None);
        assert_eq!(default_quicklink_icon("javascript:alert(1)"), None);

        let mut keys = HashMap::new();
        keys.insert("https://www.reddit.com".to_string(), "0123456789abcdef".to_string());
        keys.insert("https://example.org".to_string(), "fedcba9876543210".to_string());

        assert_eq!(lookup_favicon_key(&keys, "https://reddit.com/r/rust"), Some("0123456789abcdef"));
        assert_eq!(lookup_favicon_key(&keys, "https://www.reddit.com/"), Some("0123456789abcdef"));
        assert_eq!(lookup_favicon_key(&keys, "https://www.example.org/docs"), Some("fedcba9876543210"));
        assert_eq!(lookup_favicon_key(&keys, "https://example.org/"), Some("fedcba9876543210"));
        assert_eq!(lookup_favicon_key(&keys, "https://unknown.example/"), None);
        assert_eq!(lookup_favicon_key(&keys, "about:blank"), None);
    }
}
