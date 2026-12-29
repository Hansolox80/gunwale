//! Internal `scheme://` protocol: serves the embedded UI (top bar and internal
//! pages) straight from the binary, and converts between the URL users see
//! (`gunwale://settings`) and the URL each engine actually loads.
//!
//! WebView2 (Windows) exposes custom schemes as `https://<scheme>.<host>/`, so
//! on Windows the load URL differs from the display URL. Everything else in the
//! app works with display URLs only.

use std::borrow::Cow;

use url::Url;
use wry::http::{Request, Response, StatusCode, header};

use crate::assets::Packed;
use crate::branding::PROTOCOL_SCHEME;
use crate::i18n;
use crate::packed;
use crate::platform;
use crate::timemachine::live::{self, Place, Role, Served};

/// Pages served by the internal protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InternalPage {
    /// The top bar (and the New Tab page it draws). Never loadable in a tab.
    Chrome,
    /// Suggestions, find bar and popovers. Never loadable in a tab.
    Overlay,
    /// Display URL of the New Tab page; drawn by the top bar, not a document.
    NewTab,
    Settings,
    History,
    Bookmarks,
    Downloads,
    About,
    HttpsWarning,
    Welcome,
    Passwords,
    Error,
    Stats,
    /// Saved pages and sessions. The saved pages themselves are files of the same host.
    TimeMachine,
}

impl InternalPage {
    pub const ALL: [InternalPage; 14] = [
        Self::Chrome,
        Self::Overlay,
        Self::NewTab,
        Self::Settings,
        Self::History,
        Self::Bookmarks,
        Self::Downloads,
        Self::About,
        Self::HttpsWarning,
        Self::Welcome,
        Self::Passwords,
        Self::Error,
        Self::Stats,
        Self::TimeMachine,
    ];

    pub fn host(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Overlay => "overlay",
            Self::NewTab => "newtab",
            Self::Settings => "settings",
            Self::History => "history",
            Self::Bookmarks => "bookmarks",
            Self::Downloads => "downloads",
            Self::About => "about",
            Self::HttpsWarning => "https-warning",
            Self::Welcome => "welcome",
            Self::Passwords => "passwords",
            Self::Error => "error",
            Self::Stats => "stats",
            Self::TimeMachine => "timemachine",
        }
    }

    /// Pages that load inside a tab's web view.
    pub fn opens_in_tab(self) -> bool {
        matches!(
            self,
            Self::Settings
                | Self::History
                | Self::Bookmarks
                | Self::Downloads
                | Self::About
                | Self::HttpsWarning
                | Self::Welcome
                | Self::Passwords
                | Self::Error
                | Self::Stats
                | Self::TimeMachine
        )
    }

    /// Text with the title of a page that opens in a tab, for a tab that is asleep. The page sets the
    /// same one when it loads.
    pub fn title_key(self) -> Option<&'static str> {
        Some(match self {
            Self::Settings => "settings.title",
            Self::History => "history.title",
            Self::Bookmarks => "bookmarks.title",
            Self::Downloads => "downloads.title",
            Self::About => "about.title",
            Self::HttpsWarning => "httpsWarning.title",
            Self::Welcome => "welcome.title",
            Self::Passwords => "passwords.title",
            Self::Error => "errorPage.pageTitle",
            Self::Stats => "stats.title",
            Self::TimeMachine => "timeMachine.title",
            Self::Chrome | Self::Overlay | Self::NewTab => return None,
        })
    }

    pub fn from_host(host: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.host().eq_ignore_ascii_case(host))
    }

    /// `gunwale://settings` style URL shown to the user.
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
    let ending = if known_hosts().any(|known| known == host) { "" } else { UNKNOWN_HOST_ENDING };
    // Whatever would end the host before that ending: `<scheme>://com\` is `https://<scheme>.com\`.
    let whole = host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'));
    let host = if whole { host } else { "unknown" };
    format!("https://{PROTOCOL_SCHEME}.{host}{ending}{path}")
}

#[cfg(not(target_os = "windows"))]
fn load_url_for(host: &str, path: &str) -> String {
    format!("{PROTOCOL_SCHEME}://{host}{path}")
}

/// Every host that we serve: the pages and the ones that only have files.
pub fn known_hosts() -> impl Iterator<Item = &'static str> {
    InternalPage::ALL.into_iter().map(InternalPage::host).chain([FAVICON_HOST, ASSETS_HOST, WALLPAPER_HOST, SAVED_HOST])
}

/// Ending of the WebView2 form of a host that we don't serve. It is reserved (RFC 2606), so
/// `<scheme>://app` can never load the website `https://<scheme>.app`.
const UNKNOWN_HOST_ENDING: &str = ".invalid";

/// Stands for the page of an address of ours that nobody writes like that: with a user name, a port or
/// a host that can't be. No page has this name.
const NO_PAGE: &str = "unknown";

/// An address of ours in either form, as `(host, path-with-query)`: `gunwale://host/path`, and
/// `https://gunwale.host/path`, which WebView2 loads.
///
/// The parser is the one of the standard that the engines follow, so an address means the same here
/// and there: with tabs in it, `\` for `/`, a port that is the usual one or `%73` for `s`. What points
/// to one of our hosts in any other way than [`load_url_for`] writes it is ours too, so that no site
/// can go there, but it is no page ([`NO_PAGE`]). A website whose name starts like ours is a website.
fn split_internal(url: &str) -> Option<(String, String)> {
    let Ok(parsed) = Url::parse(url) else {
        // No engine loads it. It still has our scheme, and is no website.
        let scheme = url.trim_start().split(':').next()?;
        return scheme.eq_ignore_ascii_case(PROTOCOL_SCHEME).then(|| (NO_PAGE.into(), "/".into()));
    };
    let plain = parsed.username().is_empty() && parsed.password().is_none() && parsed.port().is_none();
    let host = parsed.host_str().unwrap_or_default();
    let host = match parsed.scheme() {
        PROTOCOL_SCHEME if plain && !host.is_empty() => host.to_ascii_lowercase(),
        PROTOCOL_SCHEME => NO_PAGE.to_string(),
        web @ ("https" | "http") => {
            let host = host.strip_prefix(PROTOCOL_SCHEME)?.strip_prefix('.')?;
            let known = |host: &str| known_hosts().any(|known| known == host);
            if known(host.trim_end_matches('.')) {
                if plain && web == "https" && known(host) { host } else { NO_PAGE }.to_string()
            } else {
                let unknown = host.strip_suffix(UNKNOWN_HOST_ENDING)?;
                (plain && !unknown.is_empty() && !known(unknown)).then(|| unknown.to_string())?
            }
        }
        _ => return None,
    };
    let path = &parsed[url::Position::BeforePath..];
    let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
    Some((host, path))
}

/// Host serving cached favicons: `<scheme>://favicon/<key>`.
pub const FAVICON_HOST: &str = "favicon";

/// Host serving embedded static UI images: `<scheme>://assets/ship-mark.svg`.
pub const ASSETS_HOST: &str = "assets";

/// Host serving the optional local New Tab wallpaper image.
pub const WALLPAPER_HOST: &str = "wallpaper";

/// Host of pages that were saved with their scripts, while they run: `<scheme>://saved/<hash>/https/…`
/// ([`Place`]). It is no page of ours, so nothing there has any right.
pub const SAVED_HOST: &str = "saved";

/// URL of a cached favicon for the UI.
pub fn favicon_url(key: &str) -> String {
    load_url_for(FAVICON_HOST, &format!("/{key}"))
}

/// URL of the optional custom New Tab wallpaper (`?v=<version>` busts cache).
pub fn wallpaper_url(version: u64) -> String {
    load_url_for(WALLPAPER_HOST, &format!("/bg?v={version}"))
}

/// Origin of the favicon host as it appears in CSP source lists.
fn favicon_origin() -> String {
    load_url_for(FAVICON_HOST, "")
}

/// Origin of the wallpaper host as it appears in CSP source lists.
fn wallpaper_origin() -> String {
    load_url_for(WALLPAPER_HOST, "")
}

/// True for internal URLs a tab's internal view may show: our pages and the
/// "not found" page for unknown hosts, but never the top bar, the overlay or
/// the New Tab page (drawn by the top bar).
pub fn loads_in_internal_view(url: &str) -> bool {
    is_internal(url)
        && !matches!(page_of(url), Some(InternalPage::Chrome | InternalPage::Overlay | InternalPage::NewTab))
        && split_internal(url)
            .is_some_and(|(host, _)| ![FAVICON_HOST, WALLPAPER_HOST, ASSETS_HOST, SAVED_HOST].contains(&host.as_str()))
}

/// Which internal page (if any) a URL points to, in either form.
pub fn page_of(url: &str) -> Option<InternalPage> {
    split_internal(url).and_then(|(host, _)| InternalPage::from_host(&host))
}

/// True for any address of ours, a known page or not: a website may never load it.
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

const TOKENS_CSS: Packed = packed!("ui/shared/tokens.css");
const MOTION_CSS: Packed = packed!("ui/shared/motion.css");
const COMMON_JS: Packed = packed!("ui/shared/common.js");
const NEW_TAB_JS: Packed = packed!("ui/shared/newtab.js");
const CHROME_HTML: Packed = packed!("ui/chrome/index.html");
const CHROME_CSS: Packed = packed!("ui/chrome/styles.css");
const CHROME_JS: Packed = packed!("ui/chrome/app.js");
const PAGES_CSS: Packed = packed!("ui/pages/pages.css");
const CHROME_NTP_JS: Packed = packed!("ui/chrome/ntp.js");
const OVERLAY_HTML: Packed = packed!("ui/overlay/index.html");
const OVERLAY_CSS: Packed = packed!("ui/overlay/overlay.css");
const OVERLAY_JS: Packed = packed!("ui/overlay/overlay.js");
const HISTORY_HTML: Packed = packed!("ui/pages/history.html");
const HISTORY_JS: Packed = packed!("ui/pages/history.js");
const BOOKMARKS_HTML: Packed = packed!("ui/pages/bookmarks.html");
const BOOKMARKS_JS: Packed = packed!("ui/pages/bookmarks.js");
const DOWNLOADS_HTML: Packed = packed!("ui/pages/downloads.html");
const DOWNLOADS_JS: Packed = packed!("ui/pages/downloads.js");
const LISTS_JS: Packed = packed!("ui/pages/lists.js");
const SETTINGS_HTML: Packed = packed!("ui/pages/settings.html");
const SETTINGS_CSS: Packed = packed!("ui/pages/settings.css");
const SETTINGS_JS: Packed = packed!("ui/pages/settings.js");
const SETTINGS_SEARCH_JS: Packed = packed!("ui/pages/settings_search.js");
const ABOUT_HTML: Packed = packed!("ui/pages/about.html");
const ABOUT_JS: Packed = packed!("ui/pages/about.js");
const NOT_FOUND_HTML: Packed = packed!("ui/pages/notfound.html");
const NOT_FOUND_JS: Packed = packed!("ui/pages/notfound.js");
const HTTPS_WARNING_HTML: Packed = packed!("ui/pages/https_warning.html");
const HTTPS_WARNING_JS: Packed = packed!("ui/pages/https_warning.js");
const WELCOME_HTML: Packed = packed!("ui/pages/welcome.html");
const WELCOME_CSS: Packed = packed!("ui/pages/welcome.css");
const WELCOME_JS: Packed = packed!("ui/pages/welcome.js");
const PASSWORDS_HTML: Packed = packed!("ui/pages/passwords.html");
const PASSWORDS_JS: Packed = packed!("ui/pages/passwords.js");
const ERROR_HTML: Packed = packed!("ui/pages/error.html");
const ERROR_CSS: Packed = packed!("ui/pages/error.css");
const ERROR_JS: Packed = packed!("ui/pages/error.js");
const STATS_HTML: Packed = packed!("ui/pages/stats.html");
const STATS_CSS: Packed = packed!("ui/pages/stats.css");
const STATS_JS: Packed = packed!("ui/pages/stats.js");
const TIME_MACHINE_HTML: Packed = packed!("ui/pages/timemachine.html");
const TIME_MACHINE_CSS: Packed = packed!("ui/pages/timemachine.css");
const TIME_MACHINE_JS: Packed = packed!("ui/pages/timemachine.js");
const TIME_MACHINE_DIFF_JS: Packed = packed!("ui/pages/timemachine_compare.js");
const TIME_MACHINE_RUN_JS: Packed = packed!("ui/pages/timemachine_run.js");

const HTML: &str = "text/html; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";
const SVG: &str = "image/svg+xml";

const SHIP_MARK_SVG: &[u8] = include_bytes!("../assets/icons/ship-mark.svg");
const SHIP_MARK_SMALL_SVG: &[u8] = include_bytes!("../assets/icons/ship-mark-small.svg");
const QL_WIKIPEDIA_SVG: &[u8] = include_bytes!("../assets/icons/quicklinks/wikipedia.svg");
const QL_GITHUB_SVG: &[u8] = include_bytes!("../assets/icons/quicklinks/github.svg");
const QL_YOUTUBE_SVG: &[u8] = include_bytes!("../assets/icons/quicklinks/youtube.svg");
const QL_HACKERNEWS_SVG: &[u8] = include_bytes!("../assets/icons/quicklinks/hackernews.svg");

fn static_asset(path: &str) -> Option<(&'static [u8], &'static str, bool)> {
    match path {
        "/assets/ship-mark.svg" | "/ship-mark.svg" => Some((SHIP_MARK_SVG, SVG, true)),
        "/assets/ship-mark-small.svg" => Some((SHIP_MARK_SMALL_SVG, SVG, true)),
        "/assets/ql/wikipedia.svg" | "/ql/wikipedia.svg" => Some((QL_WIKIPEDIA_SVG, SVG, true)),
        "/assets/ql/github.svg" | "/ql/github.svg" => Some((QL_GITHUB_SVG, SVG, true)),
        "/assets/ql/youtube.svg" | "/ql/youtube.svg" => Some((QL_YOUTUBE_SVG, SVG, true)),
        "/assets/ql/hackernews.svg" | "/ql/hackernews.svg" => Some((QL_HACKERNEWS_SVG, SVG, true)),
        _ => None,
    }
}

fn respond_immutable_asset(
    bytes: &'static [u8],
    mime: &'static str,
    sandbox_csp: bool,
) -> Response<Cow<'static, [u8]>> {
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer");
    if sandbox_csp {
        builder = builder.header("Content-Security-Policy", FAVICON_CSP);
    }
    builder.body(Cow::Borrowed(bytes)).unwrap_or_else(|e| {
        tracing::error!("failed to build immutable asset response: {e}");
        Response::new(Cow::Borrowed(&b""[..]))
    })
}

/// Content Security Policy for every internal document: no inline scripts, no
/// remote code, and no framing by other origins (blocks clickjacking).
/// Images may also come from the favicon host (random-key cached icons) and
/// the local New Tab wallpaper host. Only the Time Machine has frames: the pages it saved.
pub fn csp(page: Option<InternalPage>) -> String {
    let frames = match page {
        // Also what keeps a page that runs there from going anywhere else.
        Some(InternalPage::TimeMachine) if platform::RUNS_SAVED_SCRIPTS => {
            format!("frame-src 'self' {}; ", load_url_for(SAVED_HOST, ""))
        }
        Some(InternalPage::TimeMachine) => "frame-src 'self'; ".to_string(),
        _ => String::new(),
    };
    format!(
        "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
img-src 'self' data: {} {}; font-src 'self' data:; connect-src 'self'; {frames}base-uri 'none'; form-action 'none'; \
frame-ancestors 'none'",
        favicon_origin(),
        wallpaper_origin()
    )
}

/// What the page of the Time Machine shows of a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedPage {
    /// The page as it was, without scripts.
    View(i64),
    /// A picture, a style sheet or a font of it, by its hash.
    File(String),
}

/// The saved page or file that `url` names. `None` for every other address, the page itself too.
pub fn saved_page_of(url: &str) -> Option<SavedPage> {
    let (host, path) = split_internal(url)?;
    if host != InternalPage::TimeMachine.host() {
        return None;
    }
    let path = path.split(['?', '#']).next().unwrap_or_default();
    if let Some(id) = path.strip_prefix("/view/") {
        return Some(SavedPage::View(id.parse().unwrap_or(-1)));
    }
    path.strip_prefix("/blob/").map(|hash| SavedPage::File(hash.to_string()))
}

/// A saved page runs nothing and loads nothing but the files that were saved with it. It has the origin
/// of the page around it, which scrolls it and never gives it a script.
fn saved_page_csp() -> String {
    "default-src 'none'; img-src 'self' data:; style-src 'self' 'unsafe-inline'; font-src 'self' data:; base-uri 'none'; \
form-action 'none'; frame-ancestors 'self'; sandbox allow-same-origin"
        .to_string()
}

/// What a page that was saved with its scripts may do: run them, and load the files that were saved with
/// it. It has no origin, no storage, no network, no windows and no downloads. `webrtc` needs its own
/// word, and WebView2 159 doesn't keep to it: `NO_WEBRTC` in `webview.rs` is what stops it.
fn saved_run_csp() -> String {
    let files = load_url_for(SAVED_HOST, "");
    let around = load_url_for(InternalPage::TimeMachine.host(), "");
    format!(
        "default-src 'none'; script-src {files} 'unsafe-inline' 'unsafe-eval'; style-src {files} 'unsafe-inline'; \
img-src {files} data: blob:; font-src {files} data:; media-src data: blob:; base-uri 'none'; form-action 'none'; \
frame-ancestors {around}; webrtc 'block'; sandbox allow-scripts allow-forms"
    )
}

/// What a page asks for while it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedRun {
    /// Our script that puts it together.
    Loader,
    File(Place),
    /// No address of a saved file.
    Nothing,
}

/// The file of a running page that `url` names. `None` for every other address.
pub fn saved_run_of(url: &str) -> Option<SavedRun> {
    let (host, path) = split_internal(url)?;
    (host == SAVED_HOST).then(|| match path.as_str() {
        "/run.js" => SavedRun::Loader,
        path => Place::parse(path).map_or(SavedRun::Nothing, SavedRun::File),
    })
}

/// Where a page runs that was saved with its scripts.
pub fn saved_run_url(place: &Place) -> String {
    load_url_for(SAVED_HOST, &place.path())
}

pub fn saved_run_loader() -> Response<Cow<'static, [u8]>> {
    respond_to_run(StatusCode::OK, Role::Script.served_as(""), TIME_MACHINE_RUN_JS.text().into_owned().into_bytes())
}

/// The answer to a running page. `None` when there is no such file.
pub fn saved_run_response(place: &Place, found: Option<Served>) -> Response<Cow<'static, [u8]>> {
    let Some(Served { role, mime, bytes }) = found else {
        return respond_to_run(StatusCode::NOT_FOUND, "text/plain", Vec::new());
    };
    let bytes = match role {
        Role::Document => live::document(&String::from_utf8_lossy(&bytes)).into_bytes(),
        Role::Style => live::style(&String::from_utf8_lossy(&bytes), place).into_bytes(),
        Role::Script | Role::Picture | Role::Font => bytes,
    };
    respond_to_run(StatusCode::OK, role.served_as(&mime), bytes)
}

/// Every answer has the policy, also the ones that are no page: a frame can open a drawing too.
fn respond_to_run(status: StatusCode, mime: &str, bytes: Vec<u8>) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, mime)
        // The person may have edited it since.
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        // A page without an origin asks for its modules and fonts as another site does.
        .header("Access-Control-Allow-Origin", "*")
        .header("Content-Security-Policy", saved_run_csp())
        .body(Cow::Owned(bytes))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(&b""[..])))
}

/// A saved page or a file of one, with its kind. `None` when it is gone.
pub fn saved_page_response(found: Option<(String, Vec<u8>)>) -> Response<Cow<'static, [u8]>> {
    let Some((mime, bytes)) = found else {
        return respond(None, StatusCode::NOT_FOUND, "text/plain", Cow::Borrowed(""));
    };
    let is_page = mime == HTML;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        // The name of a file is its hash: it never changes.
        .header(header::CACHE_CONTROL, if is_page { "no-store" } else { "max-age=600" })
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header("Content-Security-Policy", if is_page { saved_page_csp() } else { FAVICON_CSP.to_string() })
        .body(Cow::Owned(bytes))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(&b""[..])))
}

/// The kind of a saved page, for [`saved_page_response`].
pub const SAVED_PAGE: &str = HTML;

/// CSP for favicons themselves: an SVG opened directly can run nothing.
const FAVICON_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; sandbox";

/// Look up an asset for `page` at `path`. Shared assets are served on every
/// host (including unknown ones, so the "not found" page can be translated).
fn asset(page: Option<InternalPage>, path: &str, lang: &str) -> Option<(Cow<'static, str>, &'static str)> {
    let path = path.split(['?', '#']).next().unwrap_or("/");
    if path == "/i18n.js" {
        return Some((Cow::Owned(i18n::script_for_page(lang, page)), JS));
    }
    let shared = match path {
        "/shared/pages.css" => Some((PAGES_CSS, CSS)),
        "/shared/notfound.js" => Some((NOT_FOUND_JS, JS)),
        "/shared/tokens.css" => Some((TOKENS_CSS, CSS)),
        "/shared/motion.css" => Some((MOTION_CSS, CSS)),
        "/shared/common.js" => Some((COMMON_JS, JS)),
        "/shared/newtab.js" => Some((NEW_TAB_JS, JS)),
        "/shared/lists.js" => Some((LISTS_JS, JS)),
        _ => None,
    };
    if let Some((file, mime)) = shared {
        return Some((file.text(), mime));
    }
    let page = page?;
    let found = match (page, path) {
        (InternalPage::Chrome, "/" | "/index.html") => Some((CHROME_HTML, HTML)),
        (InternalPage::Chrome, "/styles.css") => Some((CHROME_CSS, CSS)),
        (InternalPage::Chrome, "/app.js") => Some((CHROME_JS, JS)),
        (InternalPage::Chrome, "/ntp.js") => Some((CHROME_NTP_JS, JS)),
        (InternalPage::Overlay, "/" | "/index.html") => Some((OVERLAY_HTML, HTML)),
        (InternalPage::Overlay, "/overlay.css") => Some((OVERLAY_CSS, CSS)),
        (InternalPage::Overlay, "/overlay.js") => Some((OVERLAY_JS, JS)),
        (InternalPage::Settings, "/" | "/index.html") => Some((SETTINGS_HTML, HTML)),
        (InternalPage::Settings, "/settings.css") => Some((SETTINGS_CSS, CSS)),
        (InternalPage::Settings, "/settings.js") => Some((SETTINGS_JS, JS)),
        (InternalPage::Settings, "/settings-search.js") => Some((SETTINGS_SEARCH_JS, JS)),
        (InternalPage::History, "/" | "/index.html") => Some((HISTORY_HTML, HTML)),
        (InternalPage::History, "/history.js") => Some((HISTORY_JS, JS)),
        (InternalPage::Bookmarks, "/" | "/index.html") => Some((BOOKMARKS_HTML, HTML)),
        (InternalPage::Bookmarks, "/bookmarks.js") => Some((BOOKMARKS_JS, JS)),
        (InternalPage::Downloads, "/" | "/index.html") => Some((DOWNLOADS_HTML, HTML)),
        (InternalPage::Downloads, "/downloads.js") => Some((DOWNLOADS_JS, JS)),
        (InternalPage::About, "/" | "/index.html") => Some((ABOUT_HTML, HTML)),
        (InternalPage::About, "/about.js") => Some((ABOUT_JS, JS)),
        (InternalPage::HttpsWarning, "/" | "/index.html") => Some((HTTPS_WARNING_HTML, HTML)),
        (InternalPage::HttpsWarning, "/https-warning.js") => Some((HTTPS_WARNING_JS, JS)),
        (InternalPage::Welcome, "/" | "/index.html") => Some((WELCOME_HTML, HTML)),
        (InternalPage::Welcome, "/welcome.css") => Some((WELCOME_CSS, CSS)),
        (InternalPage::Welcome, "/welcome.js") => Some((WELCOME_JS, JS)),
        (InternalPage::Passwords, "/" | "/index.html") => Some((PASSWORDS_HTML, HTML)),
        (InternalPage::Passwords, "/passwords.js") => Some((PASSWORDS_JS, JS)),
        (InternalPage::Error, "/" | "/index.html") => Some((ERROR_HTML, HTML)),
        (InternalPage::Error, "/error.css") => Some((ERROR_CSS, CSS)),
        (InternalPage::Error, "/error.js") => Some((ERROR_JS, JS)),
        (InternalPage::Stats, "/" | "/index.html") => Some((STATS_HTML, HTML)),
        (InternalPage::Stats, "/stats.css") => Some((STATS_CSS, CSS)),
        (InternalPage::Stats, "/stats.js") => Some((STATS_JS, JS)),
        (InternalPage::TimeMachine, "/" | "/index.html") => Some((TIME_MACHINE_HTML, HTML)),
        (InternalPage::TimeMachine, "/timemachine.css") => Some((TIME_MACHINE_CSS, CSS)),
        (InternalPage::TimeMachine, "/timemachine.js") => Some((TIME_MACHINE_JS, JS)),
        (InternalPage::TimeMachine, "/compare.js") => Some((TIME_MACHINE_DIFF_JS, JS)),
        _ => None,
    };
    found.map(|(file, mime)| (file.text(), mime))
}

fn respond(
    page: Option<InternalPage>,
    status: StatusCode,
    mime: &str,
    body: Cow<'static, str>,
) -> Response<Cow<'static, [u8]>> {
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
        builder = builder.header("Content-Security-Policy", csp(page)).header("X-Frame-Options", "DENY");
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
        return respond(None, StatusCode::BAD_REQUEST, HTML, NOT_FOUND_HTML.text());
    };
    let clean_path = path.split(['?', '#']).next().unwrap_or("/");
    if host == ASSETS_HOST {
        return match static_asset(clean_path) {
            Some((bytes, mime, sandbox_csp)) => respond_immutable_asset(bytes, mime, sandbox_csp),
            None => respond(None, StatusCode::NOT_FOUND, "text/plain", Cow::Borrowed("")),
        };
    }
    if (clean_path.starts_with("/assets/") || clean_path.starts_with("/ql/") || clean_path == "/ship-mark.svg")
        && let Some((bytes, mime, sandbox_csp)) = static_asset(clean_path)
    {
        return respond_immutable_asset(bytes, mime, sandbox_csp);
    }
    let page = InternalPage::from_host(&host);
    match asset(page, &path, lang) {
        Some((body, mime)) => respond(page, StatusCode::OK, mime, body),
        None => respond(None, StatusCode::NOT_FOUND, HTML, NOT_FOUND_HTML.text()),
    }
}

/// If `uri` is a favicon request, returns its key (validated).
pub fn favicon_key_of(uri: &str) -> Option<String> {
    let (host, path) = split_internal(uri)?;
    if host != FAVICON_HOST {
        return None;
    }
    let key = path.trim_start_matches('/').split(['?', '#']).next()?.to_string();
    crate::favicons::is_valid_key(&key).then_some(key)
}

/// True if `uri` targets the local New Tab wallpaper route.
pub fn is_wallpaper_url(uri: &str) -> bool {
    split_internal(uri).is_some_and(|(host, _)| host == WALLPAPER_HOST)
}

/// Response for the optional New Tab wallpaper (or 404).
pub fn wallpaper_response(jpeg: Option<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let Some(bytes) = jpeg else {
        return respond(None, StatusCode::NOT_FOUND, "text/plain", Cow::Borrowed(""));
    };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/jpeg")
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", FAVICON_CSP)
        .body(Cow::Owned(bytes))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(&b""[..])))
}

/// Response for a cached favicon (or 404).
pub fn favicon_response(icon: Option<(String, Vec<u8>)>) -> Response<Cow<'static, [u8]>> {
    let Some((mime, data)) = icon else {
        return respond(None, StatusCode::NOT_FOUND, "text/plain", Cow::Borrowed(""));
    };
    let mime = if mime == "image/svg+xml" { "image/svg+xml" } else { "image/png" };
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        // Keys never change meaning, but the icon behind a key can be refreshed.
        .header(header::CACHE_CONTROL, "max-age=3600")
        .header("X-Content-Type-Options", "nosniff")
        .header("Content-Security-Policy", FAVICON_CSP)
        .body(Cow::Owned(data))
        .unwrap_or_else(|_| Response::new(Cow::Borrowed(&b""[..])))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(rest: &str) -> String {
        format!("{PROTOCOL_SCHEME}{rest}")
    }

    #[test]
    fn an_address_of_ours_never_loads_a_website() {
        let part = |s: &str| s.replace("app", PROTOCOL_SCHEME);
        for host in ["com\\", "com\\.evil", "x@evil.com", "x@evil.com\\", "evil.com:443", "com%2f", "co m", "é.com", "com", "com."] {
            let load = to_load_url(&format!("{PROTOCOL_SCHEME}://{host}/a"));
            if let Ok(url) = url::Url::parse(&load)
                && matches!(url.scheme(), "http" | "https")
            {
                let real = url.host_str().unwrap_or_default().trim_end_matches('.').to_string();
                assert!(real.starts_with(&part("app.")) && real.ends_with(".invalid"), "{host} loads {load}");
                assert!(is_internal(&load), "{host}: {load}");
            }
        }
    }

    #[test]
    fn page_detection_accepts_both_url_forms() {
        assert_eq!(page_of(&s("://settings")), Some(InternalPage::Settings));
        assert_eq!(page_of(&s("://NewTab/")), Some(InternalPage::NewTab));
        assert_eq!(page_of(&format!("https://{PROTOCOL_SCHEME}.about/")), Some(InternalPage::About));
        assert_eq!(page_of(&format!("https://{PROTOCOL_SCHEME}.chrome/index.html")), Some(InternalPage::Chrome));
        assert_eq!(page_of(&s("://history")), Some(InternalPage::History));
        assert_eq!(page_of(&s("://stats")), Some(InternalPage::Stats));
        assert_eq!(page_of(&s("://overlay/")), Some(InternalPage::Overlay));
        assert_eq!(page_of(&s("://unknown")), None);
        assert!(is_internal(&s("://unknown")));
        assert_eq!(page_of("https://example.com/"), None);
        assert_eq!(page_of(&format!("https://evil.com/{PROTOCOL_SCHEME}.settings")), None);
        assert_eq!(page_of(&format!("https://{PROTOCOL_SCHEME}example.com/")), None);
    }

    #[test]
    fn websites_that_start_with_our_name_are_websites() {
        for rest in [
            ".netlify.app/",
            ".netlify.app/settings",
            ".app/",
            ".dev",
            ".com/?q=1",
            ".site/privacy",
            ".settings.example.com/",
            ".settings@evil.com/",
            ".settings.invalid/",
            ".invalid/",
            "-app.com/",
            ".github.io/#settings",
        ] {
            for web in ["https", "http"] {
                let url = format!("{web}://{PROTOCOL_SCHEME}{rest}");
                assert!(!is_internal(&url), "{url}");
                assert!(!loads_in_internal_view(&url), "{url}");
                assert_eq!(page_of(&url), None, "{url}");
                assert_eq!(to_display_url(&url), url);
                assert_eq!(to_load_url(&url), url);
            }
        }
    }

    /// Each of them would load a page of ours in an engine that has our scheme, or looks like it.
    #[test]
    fn other_ways_to_write_our_addresses_are_ours_and_no_page() {
        let name = PROTOCOL_SCHEME;
        let (half, rest) = name.split_at(3);
        for url in [
            format!("https://evil.com@{name}.settings/"),
            format!("https://evil.com:secret@{name}.settings/"),
            format!("https://{name}.settings:8443/"),
            format!("https://{name}.settings./"),
            format!("http://{name}.settings/"),
            format!("http://{name}.settings:443/"),
            format!("{name}://settings:443/"),
            format!("{name}://evil.com@settings/"),
            format!("{name}://settings\\@evil.com/"),
            format!("{name}://set tings/"),
            format!("{name}://%73ettings/"),
            format!("{name}:settings"),
            format!("{name}://"),
        ] {
            assert!(is_internal(&url), "a website could load {url}");
            assert_eq!(page_of(&url), None, "{url}");
            assert!(!loads_in_internal_view(&to_load_url(&url)) || page_of(&to_load_url(&url)).is_none(), "{url}");
        }
        // The engines read these as the plain address, and so do we.
        for url in [
            format!("https://{name}.settings:443/"),
            format!("https://{name}.%73ettings/"),
            format!("https:\\\\{name}.settings\\"),
            format!("https://{name}.sett\tings/"),
            format!(" \t https://{name}.settings/"),
            format!("HTTPS://{}.SETTINGS/", name.to_ascii_uppercase()),
            format!("{half}\t{rest}://settings"),
        ] {
            assert!(is_internal(&url), "a website could load {url:?}");
            assert_eq!(page_of(&url), Some(InternalPage::Settings), "{url:?}");
        }
    }

    #[test]
    fn unknown_internal_pages_never_load_a_website() {
        for host in ["app", "site", "netlify.app", "nope"] {
            let display = s(&format!("://{host}"));
            assert!(loads_in_internal_view(&display), "{display}");
            let load = to_load_url(&display);
            assert!(!load.contains(&format!("{PROTOCOL_SCHEME}.{host}/")), "{load}");
            assert!(loads_in_internal_view(&load), "{load}");
            assert_eq!(to_display_url(&load), display);
            assert_eq!(get(&load).status(), StatusCode::NOT_FOUND);
        }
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
        for page in InternalPage::ALL.into_iter().filter(|p| *p != InternalPage::NewTab) {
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
        let res = get(&load_url_for("error", "/error.css"));
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers()[header::CONTENT_TYPE], CSS);
        assert_eq!(get(&load_url_for("settings", "/error.css")).status(), StatusCode::NOT_FOUND);
        for page in ["settings", "stats", "welcome"] {
            let res = get(&load_url_for(page, &format!("/{page}.css")));
            assert_eq!(res.status(), StatusCode::OK, "{page}.css");
            assert!(res.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/css"));
        }
        assert_eq!(get(&load_url_for("about", "/settings.css")).status(), StatusCode::NOT_FOUND);
        let res = get(&load_url_for("about", "/i18n.js"));
        assert!(String::from_utf8_lossy(res.body()).contains("MB_I18N"));
        // Chrome assets are not reachable from a tab page host and vice versa.
        assert_eq!(get(&load_url_for("settings", "/app.js")).status(), StatusCode::NOT_FOUND);
        assert_eq!(get(&load_url_for("chrome", "/settings.js")).status(), StatusCode::NOT_FOUND);
        assert_eq!(get(&load_url_for("history", "/overlay.js")).status(), StatusCode::NOT_FOUND);
        // Embedded quick-link SVGs are served immutably with sandboxed CSP.
        for url in [
            load_url_for(ASSETS_HOST, "/ql/wikipedia.svg"),
            load_url_for("chrome", "/assets/ql/wikipedia.svg"),
            load_url_for("chrome", "/assets/ql/github.svg"),
            load_url_for("chrome", "/assets/ql/youtube.svg"),
            load_url_for("chrome", "/assets/ql/hackernews.svg"),
        ] {
            let res = get(&url);
            assert_eq!(res.status(), StatusCode::OK, "{url}");
            assert_eq!(res.headers()[header::CONTENT_TYPE], SVG);
            assert_eq!(res.headers()[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
            assert_eq!(res.headers()["X-Content-Type-Options"], "nosniff");
            assert!(res.headers()["Content-Security-Policy"].to_str().unwrap().contains("sandbox"));
            assert!(!res.body().is_empty());
        }
        // Pure vector ship-mark SVG is served immutably with sandboxed CSP.
        for url in [
            load_url_for(ASSETS_HOST, "/ship-mark.svg"),
            load_url_for("chrome", "/assets/ship-mark.svg"),
            load_url_for("about", "/assets/ship-mark.svg"),
            load_url_for("settings", "/assets/ship-mark-small.svg"),
            load_url_for("chrome", "/ship-mark.svg"),
        ] {
            let res = get(&url);
            assert_eq!(res.status(), StatusCode::OK, "{url}");
            assert_eq!(res.headers()[header::CONTENT_TYPE], SVG);
            assert_eq!(res.headers()[header::CACHE_CONTROL], "public, max-age=31536000, immutable");
            assert_eq!(res.headers()["X-Content-Type-Options"], "nosniff");
            assert!(res.headers()["Content-Security-Policy"].to_str().unwrap().contains("sandbox"));
            assert!(String::from_utf8_lossy(res.body()).contains("<svg"));
        }
        assert_eq!(get(&load_url_for(ASSETS_HOST, "/nope.png")).status(), StatusCode::NOT_FOUND);
        assert!(!loads_in_internal_view(&s("://assets/ship-mark.svg")));
        // The New Tab page is drawn by the top bar: nothing to load in a tab.
        assert_eq!(get(&load_url_for("newtab", "/")).status(), StatusCode::NOT_FOUND);
        assert_eq!(get(&load_url_for("nope", "/")).status(), StatusCode::NOT_FOUND);
        assert_eq!(get(&load_url_for("settings", "/../../etc/passwd")).status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn ui_files_never_hardcode_the_product_name() {
        for (name, body) in [
            ("chrome/index.html", CHROME_HTML),
            ("chrome/app.js", CHROME_JS),
            ("chrome/ntp.js", CHROME_NTP_JS),
            ("overlay/index.html", OVERLAY_HTML),
            ("overlay/overlay.js", OVERLAY_JS),
            ("pages/settings.html", SETTINGS_HTML),
            ("pages/about.html", ABOUT_HTML),
            ("pages/settings.js", SETTINGS_JS),
            ("pages/settings_search.js", SETTINGS_SEARCH_JS),
            ("pages/about.js", ABOUT_JS),
            ("pages/history.html", HISTORY_HTML),
            ("pages/history.js", HISTORY_JS),
            ("pages/bookmarks.html", BOOKMARKS_HTML),
            ("pages/bookmarks.js", BOOKMARKS_JS),
            ("pages/downloads.html", DOWNLOADS_HTML),
            ("pages/downloads.js", DOWNLOADS_JS),
            ("pages/lists.js", LISTS_JS),
            ("shared/common.js", COMMON_JS),
            ("shared/newtab.js", NEW_TAB_JS),
            ("shared/motion.css", MOTION_CSS),
            ("pages/notfound.html", NOT_FOUND_HTML),
            ("pages/notfound.js", NOT_FOUND_JS),
            ("pages/https_warning.html", HTTPS_WARNING_HTML),
            ("pages/https_warning.js", HTTPS_WARNING_JS),
            ("pages/welcome.html", WELCOME_HTML),
            ("pages/welcome.js", WELCOME_JS),
            ("pages/passwords.html", PASSWORDS_HTML),
            ("pages/passwords.js", PASSWORDS_JS),
            ("pages/error.html", ERROR_HTML),
            ("pages/error.css", ERROR_CSS),
            ("pages/error.js", ERROR_JS),
            ("pages/stats.html", STATS_HTML),
            ("pages/stats.js", STATS_JS),
        ] {
            let body = body.text();
            assert!(!body.contains(crate::branding::APP_NAME), "{name} hardcodes the product name");
            assert!(!body.contains(&s("://")), "{name} hardcodes the internal scheme");
        }
    }

    #[test]
    fn favicon_urls_are_validated() {
        let key = "0123456789abcdef";
        assert_eq!(favicon_key_of(&favicon_url(key)).as_deref(), Some(key));
        assert_eq!(favicon_key_of(&load_url_for("favicon", "/../../etc/passwd")), None);
        assert_eq!(favicon_key_of(&load_url_for("settings", "/0123456789abcdef")), None);
        let res = favicon_response(Some(("image/svg+xml".into(), b"<svg/>".to_vec())));
        assert_eq!(res.headers()[header::CONTENT_TYPE], "image/svg+xml");
        assert!(res.headers()["Content-Security-Policy"].to_str().unwrap().contains("sandbox"));
        assert_eq!(favicon_response(None).status(), StatusCode::NOT_FOUND);
        assert!(csp(None).contains(&favicon_origin()));
    }

    #[test]
    fn html_has_no_inline_scripts() {
        for body in [
            CHROME_HTML,
            OVERLAY_HTML,
            SETTINGS_HTML,
            HISTORY_HTML,
            BOOKMARKS_HTML,
            DOWNLOADS_HTML,
            ABOUT_HTML,
            NOT_FOUND_HTML,
            HTTPS_WARNING_HTML,
            WELCOME_HTML,
            PASSWORDS_HTML,
            ERROR_HTML,
            STATS_HTML,
        ] {
            let body = body.text();
            for (i, _) in body.match_indices("<script") {
                let tag_end = body[i..].find('>').unwrap() + i;
                assert!(body[i..tag_end].contains("src="), "inline <script> would be blocked by the CSP");
            }
        }
    }

    #[test]
    fn a_saved_page_runs_shut_in() {
        let place = Place::new([7; 32], "https://a.example/app/?v=1").unwrap();
        let url = saved_run_url(&place);
        assert_eq!(saved_run_of(&url), Some(SavedRun::File(place.clone())));
        assert_eq!(saved_run_of(&load_url_for(SAVED_HOST, "/run.js")), Some(SavedRun::Loader));
        assert_eq!(saved_run_of(&load_url_for(SAVED_HOST, "/view/1")), Some(SavedRun::Nothing));
        for other in [InternalPage::TimeMachine.load_url(), "https://a.example/run.js".into()] {
            assert_eq!(saved_run_of(&other), None, "{other}");
        }
        // It is an address of ours that is no page: no website can go there, and no tab can show it.
        assert!(is_internal(&url) && !loads_in_internal_view(&url) && page_of(&url).is_none() && saved_page_of(&url).is_none());

        let served = |role, bytes: &[u8]| Some(Served { role, mime: "text/plain".into(), bytes: bytes.to_vec() });
        for res in [
            saved_run_loader(),
            saved_run_response(&place, None),
            saved_run_response(&place, served(Role::Document, b"<p>x")),
            saved_run_response(&place, served(Role::Script, b"run()")),
            saved_run_response(&place, served(Role::Style, b"a{}")),
            saved_run_response(&place, served(Role::Picture, b"<svg/>")),
        ] {
            let policy = res.headers()["Content-Security-Policy"].to_str().unwrap();
            let sandbox = policy.split(';').map(str::trim).find(|part| part.starts_with("sandbox")).unwrap();
            assert_eq!(sandbox, "sandbox allow-scripts allow-forms", "never with an origin, windows or downloads");
            for word in ["default-src 'none'", "webrtc 'block'", "form-action 'none'", "base-uri 'none'"] {
                assert!(policy.contains(word), "{word} in {policy}");
            }
            assert!(!policy.contains("connect-src") && !policy.contains('*') && !policy.contains("'self'"), "{policy}");
            let ours = policy.split([' ', ';']).filter(|word| word.contains("//"));
            assert!(ours.clone().count() > 0 && ours.clone().all(is_internal), "{policy}");
            assert_eq!(res.headers()["X-Content-Type-Options"], "nosniff");
        }
        // Only the page around it may show one, and that page still runs only our own scripts.
        assert!(csp(Some(InternalPage::TimeMachine)).contains("script-src 'self';"));
        assert!(!csp(Some(InternalPage::Settings)).contains("frame-src"));
    }
}
