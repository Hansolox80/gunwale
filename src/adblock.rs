//! Built-in Ad & Tracker Blocker (foundation).
//!
//! Phase 1 ships a small, fast domain blocklist applied to navigations (top
//! level, and frames where the engine reports them). The [`ContentFilter`]
//! trait is the seam for Phase 2, where an EasyList-capable engine (e.g. the
//! `adblock` crate) plus per-request interception can be plugged in without
//! touching the rest of the browser.

use std::cell::Cell;
use std::collections::HashSet;

use url::Url;

/// Kind of request being checked. Phase 1 only sees navigations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestKind {
    Navigation,
    Subresource,
}

/// Anything that can decide whether a request should be blocked.
pub trait ContentFilter {
    fn should_block(&self, url: &str, kind: RequestKind) -> bool;
}

/// Well-known ad and tracking domains. Subdomains are matched too.
const BUILTIN_DOMAINS: &[&str] = &[
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "google-analytics.com",
    "adservice.google.com",
    "pagead2.googlesyndication.com",
    "adnxs.com",
    "adsrvr.org",
    "amazon-adsystem.com",
    "criteo.com",
    "criteo.net",
    "taboola.com",
    "outbrain.com",
    "scorecardresearch.com",
    "quantserve.com",
    "moatads.com",
    "pubmatic.com",
    "rubiconproject.com",
    "openx.net",
    "casalemedia.com",
    "advertising.com",
    "adform.net",
    "smartadserver.com",
    "yieldmo.com",
    "zedo.com",
    "hotjar.com",
    "mouseflow.com",
    "crazyegg.com",
    "popads.net",
    "propellerads.com",
    "adcash.com",
    "exoclick.com",
    "mgid.com",
    "revcontent.com",
    "bidswitch.net",
    "media.net",
    "teads.tv",
    "sharethrough.com",
];

/// Exact/suffix domain matcher.
#[derive(Debug, Clone, Default)]
pub struct DomainBlocklist {
    domains: HashSet<String>,
}

impl DomainBlocklist {
    pub fn builtin() -> Self {
        Self::from_domains(BUILTIN_DOMAINS.iter().copied())
    }

    pub fn from_domains<'a>(domains: impl IntoIterator<Item = &'a str>) -> Self {
        Self { domains: domains.into_iter().map(|d| d.trim().trim_start_matches('.').to_ascii_lowercase()).collect() }
    }

    pub fn len(&self) -> usize {
        self.domains.len()
    }

    pub fn is_empty(&self) -> bool {
        self.domains.is_empty()
    }

    /// True if `host` or any parent domain is listed.
    pub fn matches_host(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let mut candidate = host.as_str();
        loop {
            if self.domains.contains(candidate) {
                return true;
            }
            match candidate.split_once('.') {
                Some((_, parent)) if parent.contains('.') || self.domains.contains(parent) => candidate = parent,
                _ => return false,
            }
        }
    }
}

impl ContentFilter for DomainBlocklist {
    fn should_block(&self, url: &str, _kind: RequestKind) -> bool {
        match Url::parse(url) {
            Ok(u) if matches!(u.scheme(), "http" | "https" | "ws" | "wss") => {
                u.host_str().is_some_and(|h| self.matches_host(h))
            }
            _ => false,
        }
    }
}

/// The blocker used by the browser: a filter plus an on/off switch and a
/// counter. Shared (via `Rc`) with every tab's navigation handler.
pub struct AdBlocker {
    enabled: Cell<bool>,
    blocked: Cell<u64>,
    filter: Box<dyn ContentFilter>,
}

impl AdBlocker {
    pub fn new(enabled: bool) -> Self {
        Self::with_filter(enabled, Box::new(DomainBlocklist::builtin()))
    }

    pub fn with_filter(enabled: bool, filter: Box<dyn ContentFilter>) -> Self {
        Self { enabled: Cell::new(enabled), blocked: Cell::new(0), filter }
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

    /// Returns true (and counts it) if the request must be blocked.
    pub fn check(&self, url: &str, kind: RequestKind) -> bool {
        let block = self.enabled.get() && self.filter.should_block(url, kind);
        if block {
            self.blocked.set(self.blocked.get() + 1);
            tracing::debug!("blocked {url}");
        }
        block
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_domains_and_subdomains_only() {
        let list = DomainBlocklist::from_domains(["doubleclick.net", "ads.example.org"]);
        assert!(list.matches_host("doubleclick.net"));
        assert!(list.matches_host("stats.g.doubleclick.net"));
        assert!(list.matches_host("DOUBLECLICK.NET."));
        assert!(list.matches_host("x.ads.example.org"));
        assert!(!list.matches_host("example.org"));
        assert!(!list.matches_host("notdoubleclick.net"));
        assert!(!list.matches_host("doubleclick.net.evil.com"));
    }

    #[test]
    fn filter_only_checks_web_urls() {
        let list = DomainBlocklist::builtin();
        assert!(!list.is_empty());
        assert!(list.should_block("https://securepubads.doubleclick.net/tag", RequestKind::Navigation));
        assert!(!list.should_block("https://example.com/", RequestKind::Navigation));
        assert!(!list.should_block("about:blank", RequestKind::Navigation));
        assert!(!list.should_block("not a url", RequestKind::Subresource));
    }

    #[test]
    fn blocker_switch_and_counter() {
        let b = AdBlocker::new(true);
        assert!(b.check("https://ad.doubleclick.net/", RequestKind::Navigation));
        assert!(!b.check("https://example.com/", RequestKind::Navigation));
        assert_eq!(b.blocked_count(), 1);
        b.set_enabled(false);
        assert!(!b.check("https://ad.doubleclick.net/", RequestKind::Navigation));
        assert_eq!(b.blocked_count(), 1);
    }
}
