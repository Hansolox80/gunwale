//! Built-in Ad & Tracker Blocker.
//!
//! One rule list (`filters/builtin.txt`, Adblock Plus syntax, curated for this
//! project) drives every platform:
//!
//! * **Windows (WebView2)**: every subresource request goes through
//!   `WebResourceRequested`; [`AdBlocker::check`] runs the Rust matcher (Brave's
//!   `adblock` crate) and blocked requests get an empty response before the
//!   network is touched.
//! * **Linux (WebKitGTK) and macOS (WKWebView)**: the same rules are converted
//!   once into WebKit's native content-blocker JSON ([`content_blocker_json`]),
//!   compiled by the engine in the background and cached on disk. Matching
//!   then happens inside WebKit itself, with no per-request work on our UI
//!   thread. The Rust matcher is still used to count blocked requests.
//!
//! Top-level navigations are never blocked (the user chose to go there);
//! everything a page loads by itself (scripts, images, frames, XHR, beacons)
//! is checked. Per-site pauses ("Pause blocker on this site") are host based.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use url::Url;

/// The embedded rule list.
pub const BUILTIN_RULES: &str = include_str!("../filters/builtin.txt");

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

/// Rust matcher built from Adblock Plus rules.
pub struct RuleEngine {
    engine: adblock::Engine,
}

impl RuleEngine {
    pub fn from_rules(rules: &str) -> Self {
        let mut set = adblock::lists::FilterSet::new(false);
        let opts =
            adblock::lists::ParseOptions { rule_types: adblock::lists::RuleTypes::NetworkOnly, ..Default::default() };
        set.add_filter_list(rules.to_string(), opts);
        Self { engine: adblock::Engine::new_with_filter_set(set) }
    }

    pub fn builtin() -> Self {
        Self::from_rules(BUILTIN_RULES)
    }
}

impl ContentFilter for RuleEngine {
    fn should_block(&self, url: &str, source_url: &str, kind: ResourceType) -> bool {
        if kind == ResourceType::Document || !(url.starts_with("http") || url.starts_with("ws")) {
            return false;
        }
        match adblock::request::Request::new(url, source_url, kind.as_filter_type(), "GET") {
            Ok(req) => self.engine.check_network_request(&req).should_block(),
            Err(_) => false,
        }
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

fn host_of(url: &str) -> Option<String> {
    Url::parse(url).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_ascii_lowercase()))
}

/// The blocker used by the browser: matcher + on/off switch + per-site pauses
/// + a session counter. Lives on the UI thread (shared via `Rc`).
pub struct AdBlocker {
    enabled: Cell<bool>,
    blocked: Cell<u64>,
    paused: RefCell<HashSet<String>>,
    /// Built on first use so startup does not pay for it.
    engine: OnceCell<Box<dyn ContentFilter>>,
    make: fn() -> Box<dyn ContentFilter>,
}

impl AdBlocker {
    pub fn new(enabled: bool, paused_sites: &[String]) -> Self {
        Self::with_filter_factory(enabled, paused_sites, || Box::new(RuleEngine::builtin()))
    }

    pub fn with_filter_factory(enabled: bool, paused_sites: &[String], make: fn() -> Box<dyn ContentFilter>) -> Self {
        let blocker = Self {
            enabled: Cell::new(enabled),
            blocked: Cell::new(0),
            paused: RefCell::new(HashSet::new()),
            engine: OnceCell::new(),
            make,
        };
        blocker.set_paused_sites(paused_sites);
        blocker
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.set(enabled);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.get()
    }

    pub fn blocked_count(&self) -> u64 {
        self.blocked.get()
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
        !self.enabled.get() || host_of(page_url).is_some_and(|h| self.paused.borrow().contains(&h))
    }

    /// Returns true (and counts it) if the request must be blocked.
    /// `source_url` is the page that made the request.
    pub fn check(&self, url: &str, source_url: &str, kind: ResourceType) -> bool {
        if self.is_inactive_on(source_url) {
            return false;
        }
        let block = self.engine.get_or_init(self.make).should_block(url, source_url, kind);
        if block {
            self.blocked.set(self.blocked.get() + 1);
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
    fn legitimate_requests_are_allowed() {
        let e = RuleEngine::builtin();
        for (url, kind) in [
            ("https://news.example.com/static/app.js", ResourceType::Script),
            ("https://cdn.jsdelivr.net/npm/vue@3/dist/vue.global.js", ResourceType::Script),
            ("https://fonts.gstatic.com/s/inter/v12/a.woff2", ResourceType::Font),
            ("https://i.ytimg.com/vi/abc/hqdefault.jpg", ResourceType::Image),
            ("https://api.github.com/repos/x/y", ResourceType::Xhr),
            ("https://www.google.com/recaptcha/api.js", ResourceType::Script),
            ("https://news.example.com/uploads/2024/ads-policy.png", ResourceType::Image),
        ] {
            assert!(!e.should_block(url, PAGE, kind), "{url}");
        }
    }

    #[test]
    fn first_party_analytics_and_top_level_navigation_are_allowed() {
        let e = RuleEngine::builtin();
        // Tracker rules are third-party only: the analytics vendor's own site works.
        assert!(!e.should_block("https://www.hotjar.com/pricing", "https://www.hotjar.com/", ResourceType::Document));
        assert!(!e.should_block("https://mixpanel.com/home/app.js", "https://mixpanel.com/home", ResourceType::Script));
        // Typing an ad domain in the address bar still opens it.
        assert!(!e.should_block("https://doubleclick.net/", "", ResourceType::Document));
        assert!(!e.should_block("not a url", PAGE, ResourceType::Script));
    }

    #[test]
    fn blocker_switch_counter_and_site_pause() {
        let b = AdBlocker::new(true, &[]);
        let ad = "https://ad.doubleclick.net/ddm/ad.js";
        assert!(b.check(ad, PAGE, ResourceType::Script));
        assert!(!b.check("https://news.example.com/app.js", PAGE, ResourceType::Script));
        assert_eq!(b.blocked_count(), 1);
        b.set_paused_sites(&["www.news.example.com".to_string()]);
        assert!(b.is_inactive_on(PAGE));
        assert!(!b.check(ad, PAGE, ResourceType::Script), "paused on this site");
        assert!(b.check(ad, "https://other.example.org/", ResourceType::Script), "but not elsewhere");
        b.set_paused_sites(&[]);
        b.set_enabled(false);
        assert!(!b.check(ad, PAGE, ResourceType::Script));
        assert_eq!(b.blocked_count(), 2);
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
