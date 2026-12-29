//! What a site says about itself: its web app manifest (name, start, icons, colours) and what the
//! page itself declares (a raster icon and `<meta name="theme-color">` when the manifest has none).
//!
//! * **Discovery**: when the Installed Sites panel opens, Rust asks the page once (with
//!   `evaluate_script`, not a resident script) for its manifest, theme color and raster icon links.
//!   Pages never get a new IPC command for this.
//! * **Download** happens on a thread that starts with the request and ends with the answer
//!   ([`spawn_fetch`]): short timeouts, size caps, `Content-Type` checks, no cookies, the manifest
//!   only inside the site of the page, icons only where a picture of the page may come from, and a
//!   budget of requests for the whole try.
//! * **Use**: the panel suggests the name and shows the icon and colour, and the installed app
//!   starts at `start_url`, takes the square raster icon for its shortcut and window, and wears the
//!   manifest (or page) colours. Nothing is kept once the panel closes.

use std::time::Duration;

use serde::Deserialize;
use url::Url;

use crate::favicons::{self, MAX_DOWNLOAD};
use crate::outside;
use crate::workspaces::clean_name;

/// Largest manifest read.
pub const MAX_MANIFEST: u64 = 256 * 1024;
/// Most icons looked at in one manifest.
const MAX_ICONS: usize = 32;
/// Longest address kept.
const MAX_SRC: usize = 2048;
/// Longest `<meta name="theme-color">` value kept.
const MAX_THEME: usize = 64;
/// Most raster icons taken from the page itself.
const MAX_DECLARED: usize = 8;
const MAX_REDIRECTS: usize = 4;
/// Requests for the whole try, redirects included: the manifest and at most five icons normally,
/// with room for a few redirects.
const MAX_REQUESTS: usize = 12;
/// Icons tried from the manifest, from the page, before `/favicon.ico`.
const MAX_MANIFEST_ICONS: usize = 2;
const MAX_DECLARED_ICONS: usize = 2;

/// Evaluated in the page when the panel opens. Returns a JSON string with the page's origin, its
/// declared manifest, its `<meta name="theme-color">` and its raster icon links. See
/// [`parse_discovery`].
pub const DISCOVERY_SCRIPT: &str = r#"(function(){var d=document,o=location.origin,m="",t="",c=[],seen={},l=d.querySelector('link[rel~="manifest" i]');if(l&&l.href)m=String(l.href).slice(0,2048);var ms=d.querySelectorAll('meta[name="theme-color" i]');for(var i=0;i<ms.length;i++){var v=String(ms[i].getAttribute("content")||"").trim();if(v){t=v.slice(0,64);break;}}var ls=d.querySelectorAll('link[rel~="icon" i],link[rel="shortcut icon" i],link[rel~="apple-touch-icon" i],link[rel~="apple-touch-icon-precomposed" i]');for(i=0;i<ls.length&&c.length<8;i++){var e=ls[i],h=e.href;if(!h)continue;h=String(h);if(h.length>2048||seen[h])continue;var ty=(e.getAttribute("type")||"").toLowerCase(),r=(e.getAttribute("rel")||"").toLowerCase();if(ty.indexOf("svg")>=0||/\.svg([?#]|$)/i.test(h))continue;seen[h]=1;var sz=0,mm=/^\s*(\d+)x(\d+)\s*$/i.exec((e.sizes&&e.sizes.value)||"");if(mm&&mm[1]===mm[2])sz=parseInt(mm[1],10);if(sz>4096)sz=0;if(!sz&&r.indexOf("apple")>=0)sz=180;c.push([h,sz,r.indexOf("apple")>=0]);}return JSON.stringify({origin:o,manifest:m,theme:t,icons:c});})()"#;

/// What the page declared when the panel opened.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Discovery {
    pub origin: String,
    /// The address of `<link rel="manifest">`, or empty.
    pub manifest: String,
    /// The content of `<meta name="theme-color">`, or empty.
    pub theme: String,
    /// Raster icon links of the page: `(address, declared square size or 0, apple-touch-icon)`.
    pub icons: Vec<(String, u32, bool)>,
}

impl Discovery {
    /// Nothing here is worth a request.
    pub fn is_empty(&self) -> bool {
        self.manifest.is_empty() && self.theme.is_empty() && self.icons.is_empty()
    }
}

/// The discovery result of a [`DISCOVERY_SCRIPT`] call, or `None` when another page answered:
/// the tab may have moved on (or not yet) while the script ran.
pub fn parse_discovery(page_url: &str, result: &str) -> Option<Discovery> {
    if result.len() > 64 * 1024 {
        return None;
    }
    let mut found: Discovery = serde_json::from_str(result).ok()?;
    if favicons::origin_of(found.origin.trim())? != favicons::origin_of(page_url)? {
        return None;
    }
    found.origin = found.origin.trim().to_string();
    found.manifest = found.manifest.trim().to_string();
    if found.manifest.len() > MAX_SRC {
        found.manifest.clear();
    }
    found.theme = found.theme.trim().to_string();
    if found.theme.len() > MAX_THEME {
        found.theme.clear();
    }
    found.icons.retain(|(href, ..)| {
        let href = href.trim();
        !href.is_empty() && href.len() <= MAX_SRC
    });
    found.icons.truncate(MAX_DECLARED);
    for icon in &mut found.icons {
        icon.0 = icon.0.trim().to_string();
    }
    Some(found)
}

/// An icon that the manifest lists.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Icon {
    pub src: String,
    /// As written: "192x192", "any", or several sizes with spaces between them.
    pub sizes: String,
    /// The media type, from the `type` key.
    pub kind: String,
    /// "any", "maskable", "monochrome", or more than one with spaces between them.
    pub purpose: String,
}

/// What was read of a manifest. What is not of the right kind is left out.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Manifest {
    pub name: Option<String>,
    pub short_name: Option<String>,
    /// As written in the manifest; resolve it with [`start_url`].
    pub start_url: Option<String>,
    pub icons: Vec<Icon>,
    /// `#rrggbb` in lowercase, or `None` when the colour was not hex.
    pub theme_color: Option<String>,
    /// `#rrggbb` in lowercase, or `None` when the colour was not hex.
    pub background_color: Option<String>,
}

/// What the manifest gave, ready for the Installed Sites panel.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Fetched {
    /// The name to suggest: the short one when there is one.
    pub name: Option<String>,
    /// Where the app starts when it is the same site as the page and can be installed.
    pub start_url: Option<String>,
    pub theme_color: Option<String>,
    pub background_color: Option<String>,
    /// The icon as a PNG, for the shortcut of the app.
    pub icon: Option<Vec<u8>>,
}

impl Fetched {
    /// Nothing here makes a difference to the panel.
    pub fn is_empty(&self) -> bool {
        self.name.is_none()
            && self.start_url.is_none()
            && self.theme_color.is_none()
            && self.background_color.is_none()
            && self.icon.is_none()
    }
}

impl Manifest {
    /// Reads a manifest from its bytes. A part that is not what it should be is left out; only
    /// something that is not a JSON object at all gives `None`.
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        // Some servers put a byte order mark before the JSON.
        let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(bytes);
        let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        let object = value.as_object()?;
        let text =
            |key: &str| object.get(key).and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty());
        let name = |key: &str| text(key).map(clean_name).filter(|s| !s.is_empty());
        let icons = object
            .get("icons")
            .and_then(serde_json::Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|icon| {
                        let icon = icon.as_object()?;
                        let field = |key: &str| {
                            icon.get(key).and_then(serde_json::Value::as_str).map(str::trim).unwrap_or_default()
                        };
                        let src = field("src");
                        (!src.is_empty() && src.len() <= MAX_SRC).then(|| Icon {
                            src: src.to_string(),
                            sizes: field("sizes").to_string(),
                            kind: field("type").to_string(),
                            purpose: field("purpose").to_string(),
                        })
                    })
                    .take(MAX_ICONS)
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            name: name("name"),
            short_name: name("short_name"),
            start_url: text("start_url").map(str::to_string),
            icons,
            theme_color: text("theme_color").and_then(hex_color),
            background_color: text("background_color").and_then(hex_color),
        })
    }

    /// The name to suggest for the app: the short one when there is one.
    pub fn suggested_name(&self) -> Option<&str> {
        self.short_name.as_deref().or(self.name.as_deref())
    }
}

/// A colour as `#rrggbb` in lowercase, or `None` when it is not hex. CSS allows more than `#rgb`
/// and `#rrggbb`; only what is short and sure is kept.
pub fn hex_color(raw: &str) -> Option<String> {
    let hex = raw.trim().strip_prefix('#')?;
    let digits: String = match hex.len() {
        3 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 => hex.to_string(),
        _ => return None,
    };
    digits.bytes().all(|b| b.is_ascii_hexdigit()).then(|| format!("#{}", digits.to_ascii_lowercase()))
}

/// The address of the manifest when it is of the same site as the page and on the web. A page
/// without one declares nothing, which is not the page itself.
pub fn manifest_url(page_url: &str, declared: &str) -> Option<Url> {
    let declared = declared.trim();
    if declared.is_empty() {
        return None;
    }
    let page = Url::parse(page_url).ok()?;
    let manifest = page.join(declared).ok()?;
    same_site(&page, &manifest).then_some(manifest)
}

/// A colour of `<meta name="theme-color">`: hex as in a manifest, or `rgb()`/`rgba()` with numbers
/// 0–255 or percentages. A colour that nobody can see (alpha 0) is not one.
pub fn css_color(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if let Some(hex) = hex_color(raw) {
        return Some(hex);
    }
    let lower = raw.to_ascii_lowercase();
    let inner = lower.strip_prefix("rgb(").or_else(|| lower.strip_prefix("rgba("))?.strip_suffix(')')?;
    let parts: Vec<&str> = inner
        .split(|c: char| c == ',' || c == '/' || c.is_ascii_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    let (channels, alpha) = match parts.len() {
        3 => (&parts[..3], None),
        4 => (&parts[..3], Some(parts[3])),
        _ => return None,
    };
    let channel = |part: &str| -> Option<u8> {
        let (number, percent) = match part.strip_suffix('%') {
            Some(number) => (number, true),
            None => (part, false),
        };
        let value: f64 = number.parse().ok()?;
        let max = if percent { 100.0 } else { 255.0 };
        if !value.is_finite() || !(0.0..=max).contains(&value) {
            return None;
        }
        Some((if percent { value * 255.0 / 100.0 } else { value }).round() as u8)
    };
    let red = channel(channels[0])?;
    let green = channel(channels[1])?;
    let blue = channel(channels[2])?;
    if let Some(alpha) = alpha {
        let (number, max) = match alpha.strip_suffix('%') {
            Some(number) => (number, 100.0),
            None => (alpha, 1.0),
        };
        let value: f64 = number.parse().ok()?;
        if !value.is_finite() || value <= 0.0 || value > max {
            return None;
        }
    }
    Some(format!("#{red:02x}{green:02x}{blue:02x}"))
}

/// Where the app starts: `start_url` of the manifest, resolved against the address the manifest
/// came from (after its redirects), when it is the same site as the page and can be installed,
/// without a name and password in it. `None` leaves the page the person was on.
pub fn start_url(manifest_url: &Url, page_url: &str, declared: &str) -> Option<String> {
    let page = Url::parse(page_url).ok()?;
    let start = manifest_url.join(declared.trim()).ok()?;
    if !same_site(&page, &start) {
        return None;
    }
    let start = crate::navigation::without_credentials(start.as_str()).into_owned();
    crate::webapps::can_install(&start).then_some(start)
}

/// The icons that the shortcut may take, best first, resolved against the manifest. Icons that are
/// drawn (SVG), monochrome, or not square are passed over. A picture may come from a content site of
/// the page's, but never from the local network for a page outside it, and never over a weaker
/// connection than the page's (`favicons::safe_icon_url`).
pub fn ranked_icons(manifest_url: &Url, page_url: &str, icons: &[Icon]) -> Vec<Url> {
    let Ok(page) = Url::parse(page_url) else { return Vec::new() };
    let mut ranked: Vec<(i64, Url)> = Vec::new();
    for icon in icons {
        let Ok(at) = manifest_url.join(icon.src.trim()) else { continue };
        let kind = icon.kind.to_ascii_lowercase();
        let path = at.path().to_ascii_lowercase();
        if kind.contains("svg") || path.ends_with(".svg") || path.ends_with(".svgz") {
            continue;
        }
        let Some(at) = favicons::safe_icon_url(&page, at) else { continue };
        let Some(score) = icon_score(icon) else { continue };
        if let Some(existing) = ranked.iter_mut().find(|(_, seen)| *seen == at) {
            existing.0 = existing.0.max(score);
        } else {
            ranked.push((score, at));
        }
    }
    ranked.sort_by_key(|a| std::cmp::Reverse(a.0));
    ranked.into_iter().map(|(_, at)| at).collect()
}

/// The best icon of the manifest, if any.
pub fn best_icon(manifest_url: &Url, page_url: &str, icons: &[Icon]) -> Option<Url> {
    ranked_icons(manifest_url, page_url, icons).into_iter().next()
}

/// Raster icons that the page itself declared, best first. A declared square size counts as it is
/// (an apple-touch icon says 180 when it doesn't say); a bare `icon` link is a last resort.
fn declared_icons(page: &Url, icons: &[(String, u32, bool)]) -> Vec<Url> {
    let mut ranked: Vec<(i64, Url)> = Vec::new();
    for (href, size, apple) in icons {
        let Ok(at) = page.join(href.trim()) else { continue };
        let Some(at) = favicons::safe_icon_url(page, at) else { continue };
        let side = if *size > 0 {
            i64::from(*size)
        } else if *apple {
            180
        } else {
            32
        };
        let score = match side {
            128..=4096 => 300 - ((side - 256).abs() / 2).min(250),
            side => side,
        };
        if let Some(existing) = ranked.iter_mut().find(|(_, seen)| *seen == at) {
            existing.0 = existing.0.max(score);
        } else {
            ranked.push((score, at));
        }
    }
    ranked.sort_by_key(|a| std::cmp::Reverse(a.0));
    ranked.into_iter().map(|(_, at)| at).collect()
}

/// How good an icon is for a shortcut on the desktop: the largest is not always the best, and one
/// that leaves room for the system (`maskable`) comes after one that fills its square.
fn icon_score(icon: &Icon) -> Option<i64> {
    let purposes = icon.purpose.to_ascii_lowercase();
    let purposes: Vec<&str> = purposes.split_whitespace().collect();
    if purposes.contains(&"monochrome") {
        return None;
    }
    // "any maskable" fills its square too, so only a maskable one comes after.
    let base = if purposes.contains(&"maskable") && !purposes.contains(&"any") { 600 } else { 1000 };
    let sizes = icon.sizes.trim();
    if sizes.is_empty() || sizes.eq_ignore_ascii_case("any") {
        return Some(base);
    }
    // "192x192 512x512": the square one closest to 256 px. Small ones count for what they are.
    let bonus = sizes
        .split_whitespace()
        .filter_map(|size| {
            let lower = size.to_ascii_lowercase();
            let (width, height) = lower.split_once('x')?;
            let side: i64 = width.parse().ok()?;
            (height.parse::<i64>().ok()? == side && side > 0).then_some(match side {
                side if side >= 128 => 300 - ((side - 256).abs() / 2).min(250),
                side => side,
            })
        })
        .max()?;
    Some(base + bonus)
}

/// Same scheme, host and port as the page.
fn same_site(page: &Url, other: &Url) -> bool {
    matches!(page.scheme(), "http" | "https") && other.origin() == page.origin()
}

/// Read what the page declared on a short-lived thread: its manifest (same site, JSON), the colour
/// of the page and the square raster icon that an app of the desktop can use. `done` runs on that
/// thread before it ends, with `None` when nothing here makes a difference to the panel. Returns
/// whether the thread was started.
pub fn spawn_fetch(
    discovery: Discovery,
    page_url: String,
    done: impl FnOnce(Option<Fetched>) + Send + 'static,
) -> bool {
    let spawned = std::thread::Builder::new().name("manifest".into()).spawn(move || done(fetch(&discovery, &page_url)));
    match spawned {
        Ok(_) => true,
        Err(e) => {
            tracing::warn!("could not start the manifest thread: {e}");
            false
        }
    }
}

fn fetch(discovery: &Discovery, page_url: &str) -> Option<Fetched> {
    let page = Url::parse(page_url).ok()?;
    if !matches!(page.scheme(), "http" | "https") {
        return None;
    }
    let guard = outside::Guard::new(page_url);
    fetch_with(&agent(&guard), discovery, page_url)
}

fn fetch_with(agent: &ureq::Agent, discovery: &Discovery, page_url: &str) -> Option<Fetched> {
    let page = Url::parse(page_url).ok()?;
    if !matches!(page.scheme(), "http" | "https") {
        return None;
    }
    let mut budget = MAX_REQUESTS;
    let mut found = Fetched::default();
    let mut manifest_icons = Vec::new();
    // The manifest itself is read only from the site of the page, redirects included; what it says
    // of its own site is of the address it ends on.
    if let Some(manifest_at) = manifest_url(page_url, &discovery.manifest)
        && let Some((content_type, body, at)) = download(agent, manifest_at, MAX_MANIFEST, Some(&page), &mut budget)
        && is_json(&content_type)
        && let Some(manifest) = Manifest::parse(&body)
    {
        found.name = manifest.suggested_name().map(str::to_string);
        found.start_url = manifest.start_url.as_deref().and_then(|raw| start_url(&at, page_url, raw));
        found.theme_color = manifest.theme_color.clone();
        found.background_color = manifest.background_color;
        manifest_icons = ranked_icons(&at, page_url, &manifest.icons);
    }
    // The colour of the page itself counts only when the manifest didn't give one.
    if found.theme_color.is_none() {
        found.theme_color = css_color(&discovery.theme);
    }
    let mut candidates: Vec<Url> = Vec::new();
    let mut add = |list: Vec<Url>, cap: usize| {
        let mut added = 0;
        for at in list {
            if added >= cap || candidates.contains(&at) {
                continue;
            }
            candidates.push(at);
            added += 1;
        }
    };
    add(manifest_icons, MAX_MANIFEST_ICONS);
    add(declared_icons(&page, &discovery.icons), MAX_DECLARED_ICONS);
    // `/favicon.ico` only when there was something to read: a page that declares nothing has its
    // icon in the browser already.
    if (!discovery.manifest.is_empty() || !discovery.icons.is_empty())
        && let Ok(fallback) = page.join("/favicon.ico")
        && let Some(fallback) = favicons::safe_icon_url(&page, fallback)
    {
        add(vec![fallback], 1);
    }
    for at in candidates {
        if budget == 0 {
            break;
        }
        let Some((content_type, bytes, _)) = download(agent, at, MAX_DOWNLOAD, None, &mut budget) else { continue };
        // A drawn (SVG) picture has no pixels for a shortcut, and a wide one would be squeezed.
        if let Some(png) = favicons::process_square_png(&content_type, &bytes) {
            found.icon = Some(png);
            break;
        }
    }
    (!found.is_empty()).then_some(found)
}

fn agent(guard: &outside::Guard) -> ureq::Agent {
    guard.agent(
        ureq::Agent::config_builder()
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
            .user_agent("Mozilla/5.0 (manifest)")
            .build(),
    )
}

/// A manifest comes as JSON. An HTML page that a server sends instead is not one.
fn is_json(content_type: &str) -> bool {
    let ct = content_type.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    ct.is_empty() || ct.contains("json") || ct == "text/plain" || ct == "application/octet-stream"
}

/// GET with the cap of `limit` bytes, following redirects where [`outside::redirect`] allows them.
/// With `same_origin` given, the redirects have to stay inside the site of that page: a manifest
/// says what its own site is. Each request, redirects included, spends one of `budget`. The answer
/// comes with the address it came from.
fn download(
    agent: &ureq::Agent,
    url: Url,
    limit: u64,
    same_origin: Option<&Url>,
    budget: &mut usize,
) -> Option<(String, Vec<u8>, Url)> {
    let mut url = url;
    for _ in 0..=MAX_REDIRECTS {
        if *budget == 0 {
            return None;
        }
        *budget -= 1;
        let mut res = agent.get(url.as_str()).call().ok()?;
        let header = |name| res.headers().get(name).and_then(|v| v.to_str().ok());
        if res.status().is_redirection() {
            let next = outside::redirect(&url, header("location")?)?;
            if same_origin.is_some_and(|page| next.origin() != page.origin()) {
                return None;
            }
            url = next;
            continue;
        }
        let content_type = header("content-type").unwrap_or("").to_string();
        let body = res.body_mut().with_config().limit(limit).read_to_vec().ok()?;
        return Some((content_type, body, url));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest_at() -> Url {
        Url::parse("https://app.example/static/manifest.webmanifest").unwrap()
    }

    #[test]
    fn only_the_page_itself_says_what_it_declares() {
        let page = "https://app.example/inbox";
        let answer = r##"{"origin":"https://app.example","manifest":"https://app.example/m.json","theme":"#112233","icons":[["/i.png",192,false],["https://cdn.example/a.png",0,true]]}"##;
        let found = parse_discovery(page, answer).unwrap();
        assert_eq!(found.origin, "https://app.example");
        assert_eq!(found.manifest, "https://app.example/m.json");
        assert_eq!(found.theme, "#112233");
        assert_eq!(
            found.icons,
            vec![("/i.png".to_string(), 192, false), ("https://cdn.example/a.png".to_string(), 0, true)]
        );
        assert!(!found.is_empty());
        assert!(Discovery::default().is_empty());
        // Another tab answered, or the page had no origin.
        let other = answer.replace("https://app.example\"", "https://other.example\"");
        assert!(parse_discovery(page, &other).is_none());
        assert!(parse_discovery("about:blank", r#"{"origin":"null"}"#).is_none());
        assert!(parse_discovery(page, "not json").is_none());
        // What is too long or empty is left out, and only a few icons are kept.
        let many: Vec<String> = (0..20).map(|i| format!("[\"https://app.example/{i}.png\",64,false]")).collect();
        let long = "x".repeat(MAX_SRC + 1);
        let answer = format!(
            r#"{{"origin":"https://app.example","manifest":"{long}","theme":"{}","icons":[{},["  ",1,false],["{long}",1,false]]}}"#,
            "y".repeat(MAX_THEME + 1),
            many.join(",")
        );
        let found = parse_discovery(page, &answer).unwrap();
        assert_eq!(found.manifest, "");
        assert_eq!(found.theme, "");
        assert_eq!(found.icons.len(), MAX_DECLARED, "only a few are kept");
        assert!(found.icons.iter().all(|(href, ..)| href.starts_with("https://app.example/")));
        let huge = format!(r#"{{"origin":"https://app.example","manifest":"{}"}}"#, "a".repeat(70_000));
        assert!(parse_discovery(page, &huge).is_none());
    }

    #[test]
    fn a_colour_of_the_page_is_hex_or_rgb() {
        assert_eq!(css_color("#abc").as_deref(), Some("#aabbcc"));
        assert_eq!(css_color(" #112233 ").as_deref(), Some("#112233"));
        assert_eq!(css_color("rgb(17, 34, 51)").as_deref(), Some("#112233"));
        assert_eq!(css_color("rgba(255, 255, 255, 0.98)").as_deref(), Some("#ffffff"));
        assert_eq!(css_color("rgb(100% 0% 50%)").as_deref(), Some("#ff0080"));
        assert_eq!(css_color("rgb(17 34 51 / 50%)").as_deref(), Some("#112233"));
        for wrong in ["red", "rgba(1,2,3,0)", "rgb(1,2)", "rgb(1,2,3,4,5)", "rgb(300,0,0)", "rgb(1,2,abc)", "", "#1234"]
        {
            assert_eq!(css_color(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_manifest_keeps_what_it_understands_and_leaves_the_rest_out() {
        let json = br##"{
            "name": "  App\u202e  of   Things ",
            "short_name": "  ",
            "start_url": "./start?from=manifest",
            "theme_color": "#AbC",
            "background_color": "#112233",
            "icons": [
                {"src": "/a.png", "sizes": "192x192", "type": "image/png", "purpose": "any"},
                {"src": 4},
                {"src": "/b.svg", "sizes": "any", "type": "image/svg+xml"},
                "nope"
            ]
        }"##;
        let manifest = Manifest::parse(json).unwrap();
        assert_eq!(manifest.name.as_deref(), Some("App of Things"));
        assert_eq!(manifest.short_name, None);
        assert_eq!(manifest.suggested_name(), Some("App of Things"));
        assert_eq!(manifest.start_url.as_deref(), Some("./start?from=manifest"));
        assert_eq!(manifest.theme_color.as_deref(), Some("#aabbcc"));
        assert_eq!(manifest.background_color.as_deref(), Some("#112233"));
        assert_eq!(
            manifest.icons,
            vec![
                Icon { src: "/a.png".into(), sizes: "192x192".into(), kind: "image/png".into(), purpose: "any".into() },
                Icon { src: "/b.svg".into(), sizes: "any".into(), kind: "image/svg+xml".into(), purpose: "".into() },
            ]
        );
        assert_eq!(manifest.icons.len(), 2, "the ones without an address are not there");
        assert_eq!(Manifest::parse(b"\xef\xbb\xbf{\"short_name\":\"Mail\"}").unwrap().suggested_name(), Some("Mail"));
        assert_eq!(Manifest::parse(b"[1, 2]"), None);
        assert_eq!(Manifest::parse(b"<html>not a manifest</html>"), None);
    }

    #[test]
    fn colours_are_short_hex_or_nothing() {
        assert_eq!(hex_color("#abc").as_deref(), Some("#aabbcc"));
        assert_eq!(hex_color(" #A1B2C3 ").as_deref(), Some("#a1b2c3"));
        for wrong in ["red", "rgb(1,2,3)", "#12", "#1234", "#gggggg", "112233", "#11223344", ""] {
            assert_eq!(hex_color(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn only_a_manifest_of_json_is_read() {
        for good in ["application/manifest+json", "application/json; charset=utf-8", "text/plain", ""] {
            assert!(is_json(good), "{good}");
        }
        for wrong in ["text/html", "image/png", "application/xml"] {
            assert!(!is_json(wrong), "{wrong}");
        }
    }

    #[test]
    fn a_manifest_of_a_site_of_this_computer_gives_its_name_start_icon_and_colours() {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for stream in listener.incoming().take(3) {
                let mut stream = stream.unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let (status, location, content_type, body): (&str, &str, &str, Vec<u8>) =
                    if request.starts_with("GET /m.json ") {
                        // The manifest has moved: what it says is of the address it ends on.
                        ("302 Found", "/v2/m.json", "text/plain", Vec::new())
                    } else if request.starts_with("GET /v2/m.json ") {
                        let json = r##"{"name":"Local App","start_url":"./start",
                            "theme_color":"#336699","background_color":"#fff",
                            "icons":[{"src":"i.png","sizes":"192x192","type":"image/png"}]}"##;
                        ("200 OK", "", "application/manifest+json", json.as_bytes().to_vec())
                    } else if request.starts_with("GET /v2/i.png ") {
                        let picture = image::RgbaImage::from_pixel(192, 192, image::Rgba([30, 120, 200, 255]));
                        let mut png = Vec::new();
                        image::DynamicImage::ImageRgba8(picture)
                            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
                            .unwrap();
                        ("200 OK", "", "image/png", png)
                    } else {
                        ("200 OK", "", "text/plain", Vec::new())
                    };
                let mut head =
                    format!("HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n", body.len());
                if !location.is_empty() {
                    head.push_str(&format!("Location: {location}\r\n"));
                }
                head.push_str("Connection: close\r\n\r\n");
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        let page = format!("http://127.0.0.1:{port}/app");
        let discovery = Discovery { manifest: "m.json".into(), ..Default::default() };
        let guard = outside::Guard::new(&page);
        // Like the agent of the fetcher: no redirect is followed by the library itself.
        let agent = guard.agent(ureq::Agent::config_builder().proxy(None).max_redirects(0).build());
        let found = fetch_with(&agent, &discovery, &page).unwrap();
        server.join().unwrap();
        assert_eq!(found.name.as_deref(), Some("Local App"));
        // The start and the icon are of the address the manifest ends on, not the first one.
        assert_eq!(found.start_url.as_deref(), Some(format!("http://127.0.0.1:{port}/v2/start").as_str()));
        assert_eq!(found.theme_color.as_deref(), Some("#336699"));
        assert_eq!(found.background_color.as_deref(), Some("#ffffff"));
        let icon = image::load_from_memory(found.icon.as_deref().unwrap()).unwrap();
        assert_eq!((icon.width(), icon.height()), (64, 64), "the picture is made small for a shortcut");
        assert!(!found.is_empty());
        assert!(Fetched::default().is_empty());
    }

    #[test]
    fn a_page_without_a_manifest_gives_its_own_colour_and_a_square_icon() {
        use std::io::{Read as _, Write as _};
        let png = |width, height| {
            let picture = image::RgbaImage::from_pixel(width, height, image::Rgba([30, 120, 200, 255]));
            let mut out = Vec::new();
            image::DynamicImage::ImageRgba8(picture)
                .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
                .unwrap();
            out
        };
        let (wide, square) = (png(256, 128), png(96, 96));
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for stream in listener.incoming().take(2) {
                let mut stream = stream.unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let body = if request.starts_with("GET /wide.png ") { &wide } else { &square };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
            }
        });
        let page = format!("http://127.0.0.1:{port}/app");
        let discovery = Discovery {
            manifest: String::new(),
            theme: "rgba(17, 34, 51, 1)".into(),
            icons: vec![("/wide.png".into(), 192, false), ("/square.png".into(), 96, false)],
            ..Default::default()
        };
        let guard = outside::Guard::new(&page);
        let agent = guard.agent(ureq::Agent::config_builder().proxy(None).max_redirects(0).build());
        let found = fetch_with(&agent, &discovery, &page).unwrap();
        server.join().unwrap();
        assert_eq!(found.theme_color.as_deref(), Some("#112233"));
        assert_eq!(found.background_color, None);
        assert_eq!(found.name, None);
        let icon = image::load_from_memory(found.icon.as_deref().unwrap()).unwrap();
        assert_eq!((icon.width(), icon.height()), (64, 64), "the wide one was passed over");
    }

    #[test]
    fn the_manifest_is_of_the_page_site_and_so_is_the_start() {
        let page = "https://app.example/inbox/1";
        let manifest = manifest_url(page, "/static/manifest.webmanifest").unwrap();
        assert_eq!(manifest.as_str(), "https://app.example/static/manifest.webmanifest");
        assert!(manifest_url(page, "https://cdn.example/manifest.json").is_none());
        assert!(manifest_url(page, "http://app.example/manifest.json").is_none());
        assert!(manifest_url(page, "javascript:alert(1)").is_none());
        assert!(manifest_url(page, "").is_none(), "no manifest is not the page itself");
        assert!(manifest_url(page, "  ").is_none());
        assert!(manifest_url("http://app.example/", "https://app.example/manifest.json").is_none());

        let start = start_url(&manifest, page, "./start?from=manifest");
        assert_eq!(start.as_deref(), Some("https://app.example/static/start?from=manifest"));
        assert_eq!(start_url(&manifest, page, "https://app.example/").as_deref(), Some("https://app.example/"));
        assert_eq!(start_url(&manifest, page, "https://other.example/"), None, "another site");
        assert_eq!(start_url(&manifest, page, "http://app.example/"), None, "not secure");
        assert_eq!(start_url(&manifest, page, "javascript:alert(1)"), None);
        assert_eq!(
            start_url(&manifest, page, "https://me:secret@app.example/start").as_deref(),
            Some("https://app.example/start"),
            "no name and password in it"
        );
    }

    #[test]
    fn the_icon_of_the_shortcut_is_a_square_picture_of_the_site() {
        let manifest = manifest_at();
        let page = "https://app.example/inbox";
        let icon = |src: &str, sizes: &str, kind: &str, purpose: &str| Icon {
            src: src.into(),
            sizes: sizes.into(),
            kind: kind.into(),
            purpose: purpose.into(),
        };
        let best = |icons: &[Icon]| best_icon(&manifest, page, icons).map(|at| at.to_string());

        assert_eq!(best(&[]), None);
        let many = [
            icon("/icons/48.png", "48x48", "image/png", "any"),
            icon("/icons/512.png", "512x512", "image/png", "any"),
            icon("/icons/192.png", "192x192", "image/png", "any"),
            icon("/icons/wide.png", "256x128", "image/png", "any"),
            icon("vector.svg", "any", "image/svg+xml", "any"),
            icon("drawn", "96x96", "image/svg+xml", "any"),
            icon("/icons/mask.png", "512x512", "image/png", "maskable"),
            icon("/icons/mono.png", "256x256", "image/png", "monochrome"),
            icon("http://[bad", "256x256", "image/png", "any"),
        ];
        // 192 px is nearest to the 256 px that a shortcut likes best.
        assert_eq!(best(&many).as_deref(), Some("https://app.example/icons/192.png"));
        // A picture may come from a content site of the page's, over a safe connection.
        assert_eq!(
            best(&[icon("https://cdn.example/icon.png", "256x256", "image/png", "any")]).as_deref(),
            Some("https://cdn.example/icon.png")
        );
        assert_eq!(
            best(&[icon("http://cdn.example/icon.png", "192x192", "image/png", "any")]).as_deref(),
            Some("https://cdn.example/icon.png"),
            "not over a weaker connection than the page"
        );
        // From a page outside, never into the local network.
        assert_eq!(best(&[icon("http://127.0.0.1/i.png", "192x192", "image/png", "any")]), None);
        assert_eq!(best(&[icon("http://localhost/i.png", "192x192", "image/png", "any")]), None);
        // Several sizes mean the best of them.
        let both = [
            icon("/icons/48.png", "48x48", "image/png", "any"),
            icon("/icons/both.png", "512x512 192x192", "image/png", "any"),
        ];
        assert_eq!(best(&both).as_deref(), Some("https://app.example/icons/both.png"));
        // One that leaves room for the system comes after one that fills its square.
        let plain_and_maskable = [
            icon("/icons/mask.png", "512x512", "image/png", "maskable"),
            icon("/icons/48.png", "48x48", "image/png", "any"),
        ];
        assert_eq!(best(&plain_and_maskable).as_deref(), Some("https://app.example/icons/48.png"));
        // "any maskable" fills its square too, so it comes before one that is only maskable.
        let both_purposes = [
            icon("/icons/mask.png", "512x512", "image/png", "maskable"),
            icon("/icons/two.png", "192x192", "image/png", "any maskable"),
        ];
        assert_eq!(best(&both_purposes).as_deref(), Some("https://app.example/icons/two.png"));
        assert_eq!(best(&[icon("/a.png", "any", "image/png", "")]).as_deref(), Some("https://app.example/a.png"));
        let relative = [icon("relative/icon.png", "192x192", "image/png", "any")];
        assert_eq!(best(&relative).as_deref(), Some("https://app.example/static/relative/icon.png"));
        assert_eq!(best(&[icon("data:image/png;base64,AAAA", "192x192", "image/png", "any")]), None);
    }
}
