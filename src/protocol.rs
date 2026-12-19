//! Internal `scheme://` protocol: serves the embedded UI (top bar and internal
//! pages) straight from the binary, and converts between the URL users see
//! (`mbrowser://settings`) and the URL each engine actually loads.
//!
//! WebView2 (Windows) exposes custom schemes as `https://<scheme>.<host>/`, so
//! on Windows the load URL differs from the display URL. Everything else in the
//! app works with display URLs only.

use std::borrow::Cow;

use wry::http::{Request, Response, StatusCode, header};

use crate::branding::PROTOCOL_SCHEME;
use crate::i18n;

/// Pages served by the internal protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InternalPage {
    /// The top bar. Never loadable inside a tab.
    Chrome,
    NewTab,
    Settings,
    About,
}

impl InternalPage {
    pub const ALL: [InternalPage; 4] = [Self::Chrome, Self::NewTab, Self::Settings, Self::About];

    pub fn host(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::NewTab => "newtab",
            Self::Settings => "settings",
            Self::About => "about",
        }
    }

    pub fn from_host(host: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.host().eq_ignore_ascii_case(host))
    }

    /// `mbrowser://settings` style URL shown to the user.
    pub fn display_url(self) -> String {
        format!("{PROTOCOL_SCHEME}://{}", self.host())
    }

    /// URL the engine must load for this page.
    pub fn load_url(self) -> String {
        load_url_for(self.host(), "/")
    }
}

#[cfg(target_os = "windows")]
fn load_url_for(host: &str, path: &str) -> String {
    format!("https://{PROTOCOL_SCHEME}.{host}{path}")
}

#[cfg(not(target_os = "windows"))]
fn load_url_for(host: &str, path: &str) -> String {
    format!("{PROTOCOL_SCHEME}://{host}{path}")
}

/// Parse either URL form into `(host, path-with-query)`.
/// Accepts `mbrowser://host/path` and the WebView2 form `http(s)://mbrowser.host/path`.
fn split_internal(url: &str) -> Option<(String, String)> {
    let lower = url.to_ascii_lowercase();
    let scheme_prefix = format!("{PROTOCOL_SCHEME}://");
    let rest_start = if lower.starts_with(&scheme_prefix) {
        scheme_prefix.len()
    } else {
        let mut found = None;
        for web in ["https://", "http://"] {
            let prefix = format!("{web}{PROTOCOL_SCHEME}.");
            if lower.starts_with(&prefix) {
                found = Some(prefix.len());
            }
        }
        found?
    };
    let rest = &url[rest_start..];
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = rest[..end].to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let path = &rest[end..];
    let path = if path.is_empty() || path.starts_with(['?', '#']) { format!("/{path}") } else { path.to_string() };
    Some((host, path))
}

/// Which internal page (if any) a URL points to, in either form.
pub fn page_of(url: &str) -> Option<InternalPage> {
    split_internal(url).and_then(|(host, _)| InternalPage::from_host(&host))
}

/// True for any URL in the internal scheme, known page or not.
pub fn is_internal(url: &str) -> bool {
    split_internal(url).is_some()
}

/// Engine URL -> URL shown in the address bar.
pub fn to_display_url(raw: &str) -> String {
    match split_internal(raw) {
        Some((host, path)) if path == "/" || path == "/index.html" => format!("{PROTOCOL_SCHEME}://{host}"),
        Some((host, path)) => format!("{PROTOCOL_SCHEME}://{host}{path}"),
        None => raw.to_string(),
    }
}

/// Address bar URL -> URL the engine should load.
pub fn to_load_url(display: &str) -> String {
    match split_internal(display) {
        Some((host, path)) => load_url_for(&host, &path),
        None => display.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Embedded assets
// ---------------------------------------------------------------------------

const TOKENS_CSS: &str = include_str!("../ui/shared/tokens.css");
const COMMON_JS: &str = include_str!("../ui/shared/common.js");
const SHORTCUTS_JS: &str = include_str!("../ui/shared/shortcuts.js");
const CHROME_HTML: &str = include_str!("../ui/chrome/index.html");
const CHROME_CSS: &str = include_str!("../ui/chrome/styles.css");
const CHROME_JS: &str = include_str!("../ui/chrome/app.js");
const PAGES_CSS: &str = include_str!("../ui/pages/pages.css");
const NEWTAB_HTML: &str = include_str!("../ui/pages/newtab.html");
const NEWTAB_JS: &str = include_str!("../ui/pages/newtab.js");
const SETTINGS_HTML: &str = include_str!("../ui/pages/settings.html");
const SETTINGS_JS: &str = include_str!("../ui/pages/settings.js");
const ABOUT_HTML: &str = include_str!("../ui/pages/about.html");
const ABOUT_JS: &str = include_str!("../ui/pages/about.js");
const NOT_FOUND_HTML: &str = include_str!("../ui/pages/notfound.html");
const NOT_FOUND_JS: &str = include_str!("../ui/pages/notfound.js");

const HTML: &str = "text/html; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";

/// Content Security Policy for every internal document: no inline scripts, no
/// remote code, and no framing by other origins (blocks clickjacking).
pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
img-src 'self' data:; font-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'none'; \
frame-ancestors 'none'";

/// Look up an asset for `page` at `path`. Shared assets are served on every
/// host (including unknown ones, so the "not found" page can be translated).
fn asset(page: Option<InternalPage>, path: &str, lang: &str) -> Option<(Cow<'static, str>, &'static str)> {
    let path = path.split(['?', '#']).next().unwrap_or("/");
    let shared = match path {
        "/shared/pages.css" => Some((Cow::Borrowed(PAGES_CSS), CSS)),
        "/shared/notfound.js" => Some((Cow::Borrowed(NOT_FOUND_JS), JS)),
        "/shared/tokens.css" => Some((Cow::Borrowed(TOKENS_CSS), CSS)),
        "/shared/common.js" => Some((Cow::Borrowed(COMMON_JS), JS)),
        "/shared/shortcuts.js" => Some((Cow::Borrowed(SHORTCUTS_JS), JS)),
        "/i18n.js" => Some((Cow::Owned(i18n::script(lang)), JS)),
        _ => None,
    };
    if shared.is_some() {
        return shared;
    }
    let page = page?;
    let found: Option<(&'static str, &'static str)> = match (page, path) {
        (InternalPage::Chrome, "/" | "/index.html") => Some((CHROME_HTML, HTML)),
        (InternalPage::Chrome, "/styles.css") => Some((CHROME_CSS, CSS)),
        (InternalPage::Chrome, "/app.js") => Some((CHROME_JS, JS)),
        (InternalPage::NewTab, "/" | "/index.html") => Some((NEWTAB_HTML, HTML)),
        (InternalPage::NewTab, "/newtab.js") => Some((NEWTAB_JS, JS)),
        (InternalPage::Settings, "/" | "/index.html") => Some((SETTINGS_HTML, HTML)),
        (InternalPage::Settings, "/settings.js") => Some((SETTINGS_JS, JS)),
        (InternalPage::About, "/" | "/index.html") => Some((ABOUT_HTML, HTML)),
        (InternalPage::About, "/about.js") => Some((ABOUT_JS, JS)),
        (InternalPage::NewTab | InternalPage::Settings | InternalPage::About, "/pages.css") => Some((PAGES_CSS, CSS)),
        _ => None,
    };
    found.map(|(body, mime)| (Cow::Borrowed(body), mime))
}

fn respond(status: StatusCode, mime: &str, body: Cow<'static, str>) -> Response<Cow<'static, [u8]>> {
    let bytes: Cow<'static, [u8]> = match body {
        Cow::Borrowed(s) => Cow::Borrowed(s.as_bytes()),
        Cow::Owned(s) => Cow::Owned(s.into_bytes()),
    };
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer");
    if mime == HTML {
        builder = builder.header("Content-Security-Policy", CSP).header("X-Frame-Options", "DENY");
    }
    builder.body(bytes).unwrap_or_else(|e| {
        tracing::error!("failed to build protocol response: {e}");
        Response::new(Cow::Borrowed(&b""[..]))
    })
}

/// Serve a request made to the internal scheme. Stateless and thread-safe, so
/// the same handler can be registered once on a shared web context.
pub fn handle(request: &Request<Vec<u8>>, lang: &str) -> Response<Cow<'static, [u8]>> {
    let uri = request.uri().to_string();
    let Some((host, path)) = split_internal(&uri) else {
        return respond(StatusCode::BAD_REQUEST, HTML, Cow::Borrowed(NOT_FOUND_HTML));
    };
    match asset(InternalPage::from_host(&host), &path, lang) {
        Some((body, mime)) => respond(StatusCode::OK, mime, body),
        None => respond(StatusCode::NOT_FOUND, HTML, Cow::Borrowed(NOT_FOUND_HTML)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(rest: &str) -> String {
        format!("{PROTOCOL_SCHEME}{rest}")
    }

    #[test]
    fn page_detection_accepts_both_url_forms() {
        assert_eq!(page_of(&s("://settings")), Some(InternalPage::Settings));
        assert_eq!(page_of(&s("://NewTab/")), Some(InternalPage::NewTab));
        assert_eq!(page_of(&format!("https://{PROTOCOL_SCHEME}.about/")), Some(InternalPage::About));
        assert_eq!(page_of(&format!("http://{PROTOCOL_SCHEME}.chrome/index.html")), Some(InternalPage::Chrome));
        assert_eq!(page_of(&s("://unknown")), None);
        assert!(is_internal(&s("://unknown")));
        assert_eq!(page_of("https://example.com/"), None);
        assert_eq!(page_of(&format!("https://evil.com/{PROTOCOL_SCHEME}.settings")), None);
        assert_eq!(page_of(&format!("https://{PROTOCOL_SCHEME}example.com/")), None);
    }

    #[test]
    fn display_and_load_urls_round_trip() {
        let display = s("://settings");
        assert_eq!(to_display_url(&to_load_url(&display)), display);
        assert_eq!(to_display_url(&format!("https://{PROTOCOL_SCHEME}.newtab/")), s("://newtab"));
        assert_eq!(to_display_url("https://example.com/"), "https://example.com/");
        assert_eq!(to_load_url("https://example.com/"), "https://example.com/");
        assert_eq!(to_display_url(&s("://settings/?section=privacy")), s("://settings/?section=privacy"));
    }

    fn get(url: &str) -> Response<Cow<'static, [u8]>> {
        let req = Request::builder().uri(url).body(Vec::new()).unwrap();
        handle(&req, "en")
    }

    #[test]
    fn serves_pages_with_security_headers() {
        for page in InternalPage::ALL {
            let res = get(&page.load_url());
            assert_eq!(res.status(), StatusCode::OK, "{page:?}");
            assert_eq!(res.headers()[header::CONTENT_TYPE], HTML);
            assert!(res.headers()["Content-Security-Policy"].to_str().unwrap().contains("frame-ancestors 'none'"));
        }
    }

    #[test]
    fn serves_shared_assets_and_rejects_unknown_paths() {
        let res = get(&load_url_for("settings", "/shared/tokens.css"));
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[header::CONTENT_TYPE], CSS);
        let res = get(&load_url_for("about", "/i18n.js"));
        assert!(String::from_utf8_lossy(res.body()).contains("MB_I18N"));
        // Chrome assets are not reachable from a tab page host and vice versa.
        assert_eq!(get(&load_url_for("newtab", "/app.js")).status(), StatusCode::NOT_FOUND);
        assert_eq!(get(&load_url_for("chrome", "/settings.js")).status(), StatusCode::NOT_FOUND);
        assert_eq!(get(&load_url_for("nope", "/")).status(), StatusCode::NOT_FOUND);
        assert_eq!(get(&load_url_for("settings", "/../../etc/passwd")).status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn ui_files_never_hardcode_the_product_name() {
        for (name, body) in [
            ("chrome/index.html", CHROME_HTML),
            ("chrome/app.js", CHROME_JS),
            ("pages/newtab.html", NEWTAB_HTML),
            ("pages/settings.html", SETTINGS_HTML),
            ("pages/about.html", ABOUT_HTML),
            ("pages/settings.js", SETTINGS_JS),
            ("pages/newtab.js", NEWTAB_JS),
            ("pages/about.js", ABOUT_JS),
            ("shared/common.js", COMMON_JS),
            ("pages/notfound.html", NOT_FOUND_HTML),
            ("pages/notfound.js", NOT_FOUND_JS),
        ] {
            assert!(!body.contains(crate::branding::APP_NAME), "{name} hardcodes the product name");
            assert!(!body.contains(&s("://")), "{name} hardcodes the internal scheme");
        }
    }

    #[test]
    fn html_has_no_inline_scripts() {
        for body in [CHROME_HTML, NEWTAB_HTML, SETTINGS_HTML, ABOUT_HTML, NOT_FOUND_HTML] {
            for (i, _) in body.match_indices("<script") {
                let tag_end = body[i..].find('>').unwrap() + i;
                assert!(body[i..tag_end].contains("src="), "inline <script> would be blocked by the CSP");
            }
        }
    }
}
