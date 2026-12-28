//! Omnibox logic: decide whether typed text is a URL or a search, normalise
//! URLs, build search URLs and classify connection security.
//!
//! Everything here is pure and covered by unit tests.

use std::borrow::Cow;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::branding::PROTOCOL_SCHEME;
use crate::config::Search;
use crate::downloads::is_direction_mark;

/// Search engines offered in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum SearchEngine {
    #[default]
    DuckDuckGo,
    Google,
    Brave,
    Startpage,
    Custom,
}

impl SearchEngine {
    /// The ones that come with the browser, with their names.
    pub const BUILT_IN: [(Self, &'static str); 4] = [
        (Self::DuckDuckGo, "DuckDuckGo"),
        (Self::Google, "Google"),
        (Self::Brave, "Brave Search"),
        (Self::Startpage, "Startpage"),
    ];

    /// Query template; `%s` is replaced by the URL-encoded query.
    pub fn template(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "https://duckduckgo.com/?q=%s",
            SearchEngine::Google => "https://www.google.com/search?q=%s",
            SearchEngine::Brave => "https://search.brave.com/search?q=%s",
            SearchEngine::Startpage => "https://www.startpage.com/do/search?q=%s",
            // Custom engines fall back to DuckDuckGo when their template is invalid.
            SearchEngine::Custom => "https://duckduckgo.com/?q=%s",
        }
    }
}

/// What the omnibox decided to do with the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OmniboxTarget {
    /// Load this (normalised) URL.
    Url(String),
    /// Run a search; the value is the full search URL.
    Search(String),
    /// An address the browser doesn't open, such as `javascript:` or `chrome://settings`. It
    /// gets a local error page: what was typed must not reach the search engine.
    Refused(String),
}

impl OmniboxTarget {
    pub fn into_url(self) -> String {
        match self {
            OmniboxTarget::Url(u) | OmniboxTarget::Search(u) | OmniboxTarget::Refused(u) => u,
        }
    }
}

/// Connection security indicator shown next to the address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Security {
    Secure,
    Insecure,
    Internal,
    None,
}

/// How long the page asked for with Back or Forward may take to answer.
const HISTORY_MOVE_LIMIT: Duration = Duration::from_secs(20);

/// Tells a page shown again with Back or Forward, which is not a new visit,
/// from a page opened by any other means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryMove {
    Asked { back: bool, at: Instant },
    /// The page the move asked for is loading.
    Loading,
}

impl HistoryMove {
    pub fn back() -> Self {
        Self::Asked { back: true, at: Instant::now() }
    }

    pub fn forward() -> Self {
        Self::Asked { back: false, at: Instant::now() }
    }

    /// The tab started to show a page: is it the one the move asked for? Moves
    /// inside one page load nothing, so the page may come from a later click,
    /// which leaves nothing to go forward to.
    pub fn page_started(self, can_go_forward: bool) -> Option<Self> {
        let Self::Asked { back, at } = self else { return None };
        (at.elapsed() < HISTORY_MOVE_LIMIT && (can_go_forward || !back)).then_some(Self::Loading)
    }
}

/// Whether a page at `from` can get the address `to` by itself. An app can change everything after
/// the host; anything else needs a load, and until that shows its page the address is not true.
pub fn is_within_site(from: &str, to: &str) -> bool {
    let (Ok(from), Ok(to)) = (Url::parse(from), Url::parse(to)) else { return false };
    let place = |url: &Url| (url.scheme().to_string(), url.host_str().map(str::to_string), url.port_or_known_default());
    place(&from) == place(&to)
}

/// Whether two addresses are places in the same page.
pub fn is_same_page(a: &str, b: &str) -> bool {
    let page = |url: &str| url.split('#').next().map(str::to_string);
    page(a) == page(b)
}

/// Longest address the address bar shows (bytes), the same as the field's `maxlength`.
pub const SHOWN_URL_LIMIT: usize = 16 * 1024;

/// Enter on an address too long for the bar must open all of it, not the part that fits.
pub fn whole_address<'a>(input: &'a str, current: &'a str) -> &'a str {
    if current.len() > SHOWN_URL_LIMIT && input == crate::tabs::cut(current, SHOWN_URL_LIMIT) { current } else { input }
}

/// Resolve omnibox input. Returns `None` for empty input.
pub fn resolve_input(input: &str, search: &Search) -> Option<OmniboxTarget> {
    let text = &unbroken(input);
    if text.is_empty() {
        return None;
    }
    if let Some((engine, words)) = search.by_keyword(text) {
        return Some(OmniboxTarget::Search(fill(&engine.url, words)));
    }
    if let Some(url) = normalize_url(text) {
        return Some(OmniboxTarget::Url(url));
    }
    if is_refused(text) {
        return Some(OmniboxTarget::Refused(text.to_string()));
    }
    Some(OmniboxTarget::Search(search_url(search, text)))
}

/// The input without line breaks and tabs. Text copied from a document or a terminal can break an
/// address in two: the pieces are joined when they make one address, and are words otherwise.
fn unbroken(input: &str) -> Cow<'_, str> {
    const BREAKS: [char; 3] = ['\r', '\n', '\t'];
    let text = input.trim();
    if !text.contains(BREAKS) {
        return Cow::Borrowed(text);
    }
    let mut pieces = text.split(BREAKS).map(str::trim).filter(|p| !p.is_empty());
    let first = pieces.next().unwrap_or_default();
    let rest: Vec<&str> = pieces.collect();
    let starts_address = first.contains("://") || normalize_url(first).is_some();
    // Two addresses on two lines are not one.
    if starts_address && !rest.iter().any(|p| p.contains("://")) {
        let joined = first.to_string() + &rest.concat();
        if normalize_url(&joined).is_some() || is_refused(&joined) {
            return Cow::Owned(joined);
        }
    }
    Cow::Owned(std::iter::once(first).chain(rest).collect::<Vec<_>>().join(" "))
}

/// The address with its scheme and host in lower case, as engines give them. Imported ones may
/// have capitals there, and would then never match the same page.
pub fn lower_host(url: &str) -> Cow<'_, str> {
    let Some(start) = url.find("://").map(|at| at + 3) else { return Cow::Borrowed(url) };
    let end = url[start..].find(['/', '?', '#']).map_or(url.len(), |at| start + at);
    // The name and the password before the host keep their capitals.
    let host = url[start..end].rfind('@').map_or(start, |at| start + at + 1);
    if !url[..start].bytes().chain(url[host..end].bytes()).any(|b| b.is_ascii_uppercase()) {
        return Cow::Borrowed(url);
    }
    let lower = |part: &str| part.to_ascii_lowercase();
    Cow::Owned(format!("{}{}{}{}", lower(&url[..start]), &url[start..host], lower(&url[host..end]), &url[end..]))
}

/// Whether the text is an address of a kind that the browser doesn't open. Text that only looks a
/// bit like one (`define:word`, `about: the book`) is a search, as in other browsers.
fn is_refused(text: &str) -> bool {
    let Some((scheme, rest)) = text.split_once(':') else { return false };
    let scheme = scheme.to_ascii_lowercase();
    if !scheme.starts_with(|c: char| c.is_ascii_lowercase())
        || !scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return false;
    }
    match scheme.as_str() {
        "http" | "https" | "file" => false,
        "javascript" | "vbscript" => true,
        "data" | "blob" | "filesystem" => rest.starts_with(|c: char| !c.is_whitespace()),
        "about" | "view-source" => !rest.is_empty() && !rest.contains(char::is_whitespace),
        _ => rest.starts_with("//"),
    }
}

/// The website inside `view-source:http://…` or `view-source:https://…`, if that is what it is.
/// The source of anything else is never opened.
pub fn view_source_of(url: &str) -> Option<&str> {
    let (scheme, inner) = url.split_once(':')?;
    if !scheme.eq_ignore_ascii_case("view-source") {
        return None;
    }
    if inner.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let parsed = Url::parse(inner).ok()?;
    (matches!(parsed.scheme(), "http" | "https") && parsed.host().is_some()).then_some(inner)
}

/// The address a tab keeps after a page loaded: a `view-source:` tab goes on showing the source,
/// because WebView2 reports the address inside it and not the one it was given. The reported page
/// must be the one inside the stored address: after Back, the stored address can be a source page
/// that the tab left, and an ordinary page must not turn into a source tab.
pub fn keep_view_source(shown: &str, reported: String) -> String {
    let same = view_source_of(shown)
        .and_then(|inner| Some(Url::parse(inner).ok()? == Url::parse(&reported).ok()?))
        .unwrap_or(false);
    let is_inner = reported.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("https://"))
        || reported.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("http://"));
    if same && is_inner {
        format!("view-source:{reported}")
    } else {
        reported
    }
}

/// Whether a tab can load the address. The others get the error page.
pub fn can_open(url: &str) -> bool {
    let is = |scheme: &str| url.get(..scheme.len()).is_some_and(|s| s.eq_ignore_ascii_case(scheme));
    url.is_empty()
        || url.eq_ignore_ascii_case("about:blank")
        || is("http:")
        || is("https:")
        || is("file:")
        || (is(PROTOCOL_SCHEME) && url[PROTOCOL_SCHEME.len()..].starts_with(':'))
        || (is("view-source:") && crate::platform::VIEW_SOURCE && view_source_of(url).is_some())
}

/// Whether a saved tab with this address comes back after a restart: one the omnibox would take, or
/// the source of a website where the engine shows it.
pub fn can_restore(url: &str) -> bool {
    normalize_url(url).is_some() || (can_open(url) && view_source_of(url).is_some())
}

/// Whether a site may open a window of its own at this address: a website, or an empty page that it
/// fills in itself. Our pages, files and addresses with a page inside them get none.
pub fn may_open_window(url: &str) -> bool {
    // `window.open("")` is an empty page too.
    url.is_empty()
        || Url::parse(url).is_ok_and(|u| match u.scheme() {
            "http" | "https" => u.has_host() && !crate::protocol::is_internal(url),
            "about" => u.path() == "blank",
            _ => false,
        })
}

/// Title of a window that a site opened: the site first, then what the page calls itself. A page that
/// says "Your bank" in its title can't take the place of the site.
pub fn window_title(url: &str, title: &str) -> String {
    let site = match Url::parse(url) {
        Ok(u) if matches!(u.scheme(), "http" | "https") => {
            let host = u.host_str().unwrap_or_default();
            let scheme = if u.scheme() == "https" { "" } else { "http://" };
            u.port().map_or_else(|| format!("{scheme}{host}"), |port| format!("{scheme}{host}:{port}"))
        }
        _ => "about:blank".to_string(),
    };
    let title: String =
        title.chars().map(|c| if c.is_control() { ' ' } else { c }).filter(|&c| !is_direction_mark(c)).collect();
    match crate::tabs::cut(title.trim(), crate::tabs::TITLE_LIMIT) {
        "" => site,
        title => format!("{site} \u{2014} {title}"),
    }
}

/// The address without the user name and the password it may carry (`https://user:password@site/`).
/// Only the engine gets those: they are never shown nor saved.
pub fn without_credentials(url: &str) -> Cow<'_, str> {
    // The outer `view-source:` is no URL to the parser: the inner website keeps them.
    if let Some(inner) = view_source_of(url)
        && let Cow::Owned(clean) = without_credentials(inner)
    {
        return Cow::Owned(format!("view-source:{clean}"));
    }
    // The common case, without parsing: no `@` before the path.
    let authority = url.split_once("://").map_or("", |(_, rest)| rest.split(['/', '?', '#', '\\']).next().unwrap_or_default());
    if !authority.contains('@') {
        return Cow::Borrowed(url);
    }
    match Url::parse(url) {
        Ok(mut parsed) if !parsed.username().is_empty() || parsed.password().is_some() => {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            Cow::Owned(parsed.to_string())
        }
        _ => Cow::Borrowed(url),
    }
}

/// An address as it may go to the log or to a terminal: without the user name, the password, the query
/// and the fragment, where sites put their keys.
pub fn redact_url_for_log(url: &str) -> String {
    let Ok(mut parsed) = Url::parse(url) else { return "(unreadable address)".into() };
    match parsed.scheme() {
        "http" | "https" | "ws" | "wss" | "ftp" | "file" | PROTOCOL_SCHEME => {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.set_query(None);
            parsed.set_fragment(None);
            parsed.into()
        }
        // `data:`, `blob:` and the rest are all content.
        scheme => format!("{scheme}:\u{2026}"),
    }
}

/// The address that searches for `query` with the engine in use.
pub fn search_url(search: &Search, query: &str) -> String {
    let own = search.engine == SearchEngine::Custom && is_valid_custom_template(&search.custom_url);
    fill(if own { search.custom_url.trim() } else { search.engine.template() }, query)
}

/// The template with the words in the place of `%s`, or at its end.
fn fill(template: &str, words: &str) -> String {
    let (before, after) = template.split_once("%s").unwrap_or((template, ""));
    let mut encoded: String = url::form_urlencoded::byte_serialize(words.as_bytes()).collect();
    // A plus is a space only after the question mark.
    if !before.contains('?') {
        encoded = encoded.replace('+', "%20");
    }
    format!("{before}{encoded}{after}")
}

/// A search template is an http(s) address, and the words can't change the site.
pub fn is_valid_custom_template(template: &str) -> bool {
    let site = |words: &str| {
        let url = Url::parse(&template.trim().replace("%s", words)).ok()?;
        matches!(url.scheme(), "http" | "https").then(|| url.host_str().map(str::to_string)).flatten()
    };
    site("a").is_some_and(|host| site("b") == Some(host))
}

/// The address of a bookmark after a person edited it, or `None` when the browser couldn't open it.
/// Text that wasn't touched stays as it was saved.
pub fn edited_address(text: &str, saved: &str) -> Option<String> {
    let text = text.trim();
    if text == saved {
        return Some(saved.to_string());
    }
    normalize_url(text).filter(|url| is_site_or_file(url))
}

/// A website, or a file of this computer. A file on another one is neither: Windows signs in there by itself,
/// and so gives away the name and a hash of the password of the person.
fn is_site_or_file(url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else { return false };
    match parsed.scheme() {
        "http" | "https" => !crate::protocol::is_internal(url),
        "file" => parsed.host().is_none(),
        _ => false,
    }
}

/// The address of the home page, or `None` when it can't be one.
pub fn home_address(text: &str) -> Option<String> {
    normalize_url(text).filter(|url| is_site_or_file(url) || crate::protocol::page_of(url).is_some())
}

/// If `text` looks like a URL, return it normalised (with a scheme).
pub fn normalize_url(text: &str) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text.chars().any(char::is_whitespace) {
        return None;
    }

    // Explicit schemes we accept as-is.
    let lower = text.to_ascii_lowercase();
    let internal_prefix = format!("{PROTOCOL_SCHEME}:");
    if lower.starts_with(&internal_prefix) {
        return normalize_internal(text);
    }
    if lower == "about:blank" {
        return Some("about:blank".to_string());
    }
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://") {
        let url = Url::parse(text).ok()?;
        if url.scheme() != "file" && url.host().is_none() {
            return None;
        }
        return Some(url.to_string());
    }

    // No scheme: split off host[:port] from the rest.
    let split_at = text.find(['/', '?', '#']).unwrap_or(text.len());
    let (authority, rest) = text.split_at(split_at);
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let (host, port) = split_host_port(authority)?;
    if let Some(port) = port
        && (port.is_empty() || !port.chars().all(|c| c.is_ascii_digit()) || port.parse::<u16>().is_err())
    {
        return None;
    }

    let scheme = if is_local_host(host) {
        "http"
    } else if host.parse::<Ipv4Addr>().is_ok() || is_plausible_domain(host) {
        "https"
    } else if port.is_some() && is_plausible_hostname_label(host) {
        // e.g. `devbox:8080` on a local network.
        "http"
    } else {
        return None;
    };

    let candidate = format!("{scheme}://{authority}{rest}");
    let url = Url::parse(&candidate).ok()?;
    url.host()?;
    Some(url.to_string())
}

fn normalize_internal(text: &str) -> Option<String> {
    // Accept `gunwale://settings`, `gunwale:settings`, `GUNWALE://About/`.
    let after = &text[PROTOCOL_SCHEME.len() + 1..];
    let after = after.trim_start_matches('/');
    let host: String = after.split(['/', '?', '#']).next().unwrap_or_default().to_ascii_lowercase();
    if host.is_empty() || !host.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    let rest = &after[host.len()..];
    Some(format!("{PROTOCOL_SCHEME}://{host}{rest}"))
}

fn split_host_port(authority: &str) -> Option<(&str, Option<&str>)> {
    if let Some(stripped) = authority.strip_prefix('[') {
        // IPv6 literal: [::1]:8080
        let end = stripped.find(']')?;
        let host = &authority[..end + 2];
        let after = &stripped[end + 1..];
        let port = match after.strip_prefix(':') {
            Some(p) => Some(p),
            None if after.is_empty() => None,
            None => return None,
        };
        return Some((host, port));
    }
    match authority.rsplit_once(':') {
        Some((h, p)) => Some((h, Some(p))),
        None => Some((authority, None)),
    }
}

/// `localhost`, loopback, private and link-local addresses get `http://`.
pub fn is_local_host(host: &str) -> bool {
    let h = host.trim_matches(['[', ']']).to_ascii_lowercase();
    // `localhost.` is the same name, written to its end.
    let h = h.strip_suffix('.').unwrap_or(&h);
    if h == "localhost" || h.ends_with(".localhost") || h.ends_with(".local") {
        return true;
    }
    h.parse().is_ok_and(is_local_ip)
}

/// Whether an address is of this computer or its network, and not of the Internet.
pub fn is_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_local_v4(v4),
        IpAddr::V6(v6) => inner_v4(v6).map_or_else(|| is_local_v6(v6), is_local_v4),
    }
}

fn is_local_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    // 0.x, 100.64.x to 100.127.x (shared by the customers of a provider, and by VPNs), and all from 224 on:
    // multicast, reserved and broadcast.
    ip.is_loopback() || ip.is_private() || ip.is_link_local() || a == 0 || (a == 100 && b & 0xc0 == 64) || a >= 224
}

fn is_local_v6(ip: Ipv6Addr) -> bool {
    let first = ip.segments()[0];
    // This computer, unique local, link and site local, multicast, and a translator of the own network.
    ip.is_loopback()
        || ip.is_unspecified()
        || (first & 0xfe00) == 0xfc00
        || (first & 0xff80) == 0xfe80
        || (first & 0xff00) == 0xff00
        || ip.segments()[..3] == [0x64, 0xff9b, 1]
}

/// The older address that a newer one only wraps: `::ffff:127.0.0.1`, `::127.0.0.1`, the one of a translator
/// (`64:ff9b::7f00:1`) and of 6to4 (`2002:7f00:1::`).
fn inner_v4(ip: Ipv6Addr) -> Option<Ipv4Addr> {
    let from = |high: u16, low: u16| Ipv4Addr::from((u32::from(high) << 16) | u32::from(low));
    match ip.segments() {
        [0, 0, 0, 0, 0, 0, 0, 0 | 1] => None,
        [0, 0, 0, 0, 0, 0 | 0xffff, high, low] | [0x64, 0xff9b, 0, 0, 0, 0, high, low] | [0x2002, high, low, ..] => {
            Some(from(high, low))
        }
        _ => None,
    }
}

fn is_plausible_hostname_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 63
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label.chars().all(|c| c.is_alphanumeric() || c == '-')
}

/// A domain needs at least two labels and an alphabetic TLD (or punycode).
fn is_plausible_domain(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 || !labels.iter().all(|l| is_plausible_hostname_label(l)) {
        return false;
    }
    let tld = labels[labels.len() - 1];
    tld.starts_with("xn--") || (tld.chars().count() >= 2 && tld.chars().all(char::is_alphabetic))
}

/// Classify a (display) URL for the address bar security indicator.
pub fn security_of(url: &str) -> Security {
    if let Some(inner) = view_source_of(url) {
        return security_of(inner);
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("https://") {
        Security::Secure
    } else if lower.starts_with("http://") {
        Security::Insecure
    } else if lower.starts_with(&format!("{PROTOCOL_SCHEME}:")) {
        Security::Internal
    } else {
        Security::None
    }
}

/// Ports of other services (mail, SSH, printers...) that no web page may reach: the "bad ports" of
/// the Fetch standard, and 0. Sorted.
const BLOCKED_PORTS: [u16; 83] = [
    0, 1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102, 103, 104, 109,
    110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465, 512, 513, 514, 515, 526, 530, 531,
    532, 540, 548, 554, 556, 563, 587, 601, 636, 989, 990, 993, 995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060,
    5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669, 6679, 6697, 10080,
];

/// Whether browsers refuse to open the address because of its port.
pub fn is_blocked_port(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| has_blocked_port(&u))
}

fn has_blocked_port(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.port().is_some_and(|p| BLOCKED_PORTS.binary_search(&p).is_ok())
}

/// Whether WebKit may refuse the address before it connects: then it shows an empty page and
/// reports no error. Newer versions refuse `0.0.0.0` too.
pub fn webkit_refuses(url: &str) -> bool {
    Url::parse(url).is_ok_and(|u| {
        has_blocked_port(&u) || matches!(u.host(), Some(url::Host::Ipv4(ip)) if ip.is_unspecified())
    })
}

/// Best-effort hostname of a URL, used for monogram icons and blocking.
pub fn host_of(url: &str) -> Option<String> {
    Url::parse(url).ok()?.host_str().map(|h| h.trim_start_matches("www.").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_websites_get_a_window() {
        let ours = |rest: &str| format!("{PROTOCOL_SCHEME}{rest}");
        for url in ["https://exemplo.com", "http://exemplo.com:8080/a?b", "about:blank", "about:blank#x", ""] {
            assert!(may_open_window(url), "{url}");
        }
        for url in [
            &ours("://settings"),
            &format!("https://{}", ours(".passwords")),
            &format!("https://x@{}", ours(".settings/")),
            &format!("https://{}", ours(".%73ettings/")),
            "file:///etc/passwd",
            "file:///C:/Windows/win.ini",
            "data:text/html,<h1>x</h1>",
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            " java\tscript:alert(1)",
            "about:config",
            "blob:https://exemplo.com/1",
            "view-source:https://exemplo.com",
            "ms-settings:privacy",
            "https://",
            "exemplo.com",
        ] {
            assert!(!may_open_window(url), "{url}");
        }
    }

    #[test]
    fn the_site_comes_first_in_the_title_of_its_window() {
        for (url, title, shown) in [
            ("https://exemplo.com/a?b", "T\u{ed}tulo da p\u{e1}gina", "exemplo.com \u{2014} T\u{ed}tulo da p\u{e1}gina"),
            ("http://exemplo.com/", "x", "http://exemplo.com \u{2014} x"),
            ("https://exemplo.com:8443/", "", "exemplo.com:8443"),
            ("https://exemplo.com:443/", " ", "exemplo.com"),
            ("https://user:key@evil.com/", "accounts.google.com", "evil.com \u{2014} accounts.google.com"),
            ("https://\u{430}pple.com/", "", "xn--pple-43d.com"),
            ("https://evil.com/", "\u{202e}moc.knab\n\t", "evil.com \u{2014} moc.knab"),
            ("about:blank", "Your bank", "about:blank \u{2014} Your bank"),
            ("", "Your bank", "about:blank \u{2014} Your bank"),
        ] {
            assert_eq!(window_title(url, title), shown, "{url}");
        }
        assert!(window_title("https://a.b/", &"\u{e9}".repeat(5000)).len() < 600);
    }

    #[test]
    fn the_log_gets_no_keys() {
        for (url, logged) in [
            ("https://site.com/login?token=SECRET&a=1#SECRET", "https://site.com/login"),
            ("https://user:SECRET@site.com:8443/a%20b/c?", "https://site.com:8443/a%20b/c"),
            ("http://[::1]:80/x#SECRET", "http://[::1]/x"),
            ("wss://site.com/live?key=SECRET", "wss://site.com/live"),
            ("data:text/html,SECRET", "data:\u{2026}"),
            ("blob:https://site.com/SECRET", "blob:\u{2026}"),
            ("SECRET not an address?SECRET", "(unreadable address)"),
            ("", "(unreadable address)"),
        ] {
            assert_eq!(redact_url_for_log(url), logged);
        }
    }
    use crate::config::KeywordEngine;

    fn url(input: &str) -> Option<String> {
        normalize_url(input)
    }

    fn target(input: &str) -> OmniboxTarget {
        resolve_input(input, &Search::default()).unwrap()
    }

    #[test]
    fn an_app_can_change_its_own_address_and_no_more() {
        let page = "https://shop.example/a?x=1#top";
        for own in ["https://shop.example/b", "https://shop.example:443/", "https://shop.example/a?x=1#end"] {
            assert!(is_within_site(page, own), "{own}");
        }
        for other in [
            "https://bank.example/",
            "http://shop.example/a",
            "https://shop.example:81/",
            "https://a.shop.example/",
            "https://shop.example@bank.example/",
            "",
            "about:blank",
            "file:///a",
        ] {
            assert!(!is_within_site(page, other), "{other}");
        }
        assert!(is_within_site("file:///C:/a.html", "file:///C:/a.html#b"));
        assert!(is_same_page(page, "https://shop.example/a?x=1") && is_same_page(page, "https://shop.example/a?x=1#b"));
        assert!(!is_same_page(page, "https://shop.example/a?x=2") && !is_same_page(page, "https://shop.example/"));
    }

    #[test]
    fn addresses_of_other_kinds_never_become_searches() {
        for text in [
            "javascript:alert(1)",
            "JavaScript: alert(1)",
            "data:text/html,<h1>a b</h1>",
            "about:config",
            "chrome://settings",
            "foo+bar://x y",
        ] {
            assert_eq!(target(text), OmniboxTarget::Refused(text.to_string()));
            assert!(!can_open(text), "{text}");
        }
        assert_eq!(target("view-source:https://a.test/"), OmniboxTarget::Refused("view-source:https://a.test/".into()));
        for text in ["define:word", "about: the book", "data: what is it", "éé:/", "a b://c", "site:a.test x"] {
            assert!(matches!(target(text), OmniboxTarget::Search(_)), "{text}");
        }
        let internal = crate::branding::internal_url("settings");
        for url in ["", "about:blank", "https://a.test/", "HTTP://a.test", "file:///tmp/x", &internal] {
            assert!(can_open(url), "{url}");
        }
    }

    #[test]
    fn a_view_source_tab_opens_only_where_the_engine_shows_it() {
        assert_eq!(view_source_of("view-source:https://a.test/x?y=1"), Some("https://a.test/x?y=1"));
        assert_eq!(view_source_of("VIEW-SOURCE:http://a.test/"), Some("http://a.test/"));
        assert_eq!(view_source_of("https://a.test/"), None);
        for bad in [
            "view-source:",
            "view-source:javascript:alert(1)",
            "view-source:file:///tmp/x",
            "view-source:about:blank",
            "view-source:https://",
            "view-source:https://a.test/ b",
        ] {
            assert_eq!(view_source_of(bad), None, "{bad}");
        }
        assert_eq!(can_open("view-source:https://a.test/"), crate::platform::VIEW_SOURCE);
        assert!(!can_open("view-source:javascript:alert(1)"));
        assert!(!can_open("view-source:file:///tmp/x"));
        assert_eq!(can_restore("view-source:https://a.test/"), crate::platform::VIEW_SOURCE);
        assert!(!can_restore("view-source:javascript:alert(1)"));
        assert!(!can_restore("javascript:alert(1)"));
        assert!(can_restore("https://a.test/") && can_restore("about:blank"));
    }

    #[test]
    fn a_view_source_tab_keeps_its_address() {
        assert_eq!(
            keep_view_source("view-source:https://a.test/", "https://a.test/".to_string()),
            "view-source:https://a.test/"
        );
        assert_eq!(
            keep_view_source("view-source:https://a.test", "https://a.test/".to_string()),
            "view-source:https://a.test/"
        );
        // Back to an ordinary page whose stored address is still the source page it left.
        assert_eq!(
            keep_view_source("view-source:https://a.test/", "https://b.test/".to_string()),
            "https://b.test/"
        );
        // A source page that went on to another address is an ordinary page now.
        assert_eq!(
            keep_view_source("view-source:https://a.test/old", "http://a.test/new".to_string()),
            "http://a.test/new"
        );
        assert_eq!(keep_view_source("https://a.test/", "https://b.test/".to_string()), "https://b.test/");
        let error = crate::branding::internal_url("error");
        assert_eq!(keep_view_source("view-source:https://a.test/", error.clone()), error);
    }

    #[test]
    fn an_address_broken_in_lines_is_one_address() {
        let joined = |s: &str| OmniboxTarget::Url(s.to_string());
        assert_eq!(target("http://127.0.0.1:8080/\ne\tcho\r\n"), joined("http://127.0.0.1:8080/echo"));
        assert_eq!(target("https://\nexample.com/a"), joined("https://example.com/a"));
        assert_eq!(target("example.com/long-\r\n  path"), joined("https://example.com/long-path"));
        let search = |q: &str| OmniboxTarget::Search(search_url(&Search::default(), q));
        assert_eq!(target("two\nwords"), search("two words"));
        assert_eq!(target("https://a.test/\nhttps://b.test/"), search("https://a.test/ https://b.test/"));
    }

    #[test]
    fn hosts_are_compared_in_lower_case() {
        for (url, lower) in [
            ("HTTPS://GitHub.COM/Rust-Lang?Q=A", "https://github.com/Rust-Lang?Q=A"),
            ("https://Me:Pass@A.test", "https://Me:Pass@a.test"),
            ("https://a.test/B", "https://a.test/B"),
            ("Café", "Café"),
        ] {
            assert_eq!(lower_host(url), lower);
        }
    }

    #[test]
    fn credentials_are_taken_out_of_addresses() {
        for (url, clean) in [
            ("http://user:pass@127.0.0.1:81/a?b#c", "http://127.0.0.1:81/a?b#c"),
            ("https://user@a.test/", "https://a.test/"),
            ("https://us%40er:p%3A@a.test/", "https://a.test/"),
            ("https://a.test/@me?x=a:b@c", "https://a.test/@me?x=a:b@c"),
            ("https://a.test", "https://a.test"),
            ("not an address", "not an address"),
            ("view-source:https://user:pass@a.test/x?y", "view-source:https://a.test/x?y"),
            ("VIEW-SOURCE:http://user@a.test/", "view-source:http://a.test/"),
            ("view-source:https://a.test/@me", "view-source:https://a.test/@me"),
        ] {
            assert_eq!(without_credentials(url), clean);
        }
    }

    #[test]
    fn only_the_page_a_history_move_asked_for_is_a_revisit() {
        assert_eq!(HistoryMove::back().page_started(true), Some(HistoryMove::Loading));
        assert_eq!(HistoryMove::forward().page_started(false), Some(HistoryMove::Loading));
        // Going back inside the page and then following a link: a new page.
        assert_eq!(HistoryMove::back().page_started(false), None);
        // Another page took over before the first one finished.
        assert_eq!(HistoryMove::Loading.page_started(true), None);
        if let Some(at) = Instant::now().checked_sub(HISTORY_MOVE_LIMIT) {
            assert_eq!(HistoryMove::Asked { back: false, at }.page_started(true), None);
        }
    }

    #[test]
    fn bare_domains_get_https() {
        assert_eq!(url("example.com").as_deref(), Some("https://example.com/"));
        assert_eq!(url("Example.COM/path?q=1").as_deref(), Some("https://example.com/path?q=1"));
        assert_eq!(url("sub.domain.co.uk").as_deref(), Some("https://sub.domain.co.uk/"));
        assert_eq!(url("example.com:8443").as_deref(), Some("https://example.com:8443/"));
    }

    #[test]
    fn addresses_of_the_local_network() {
        for local in [
            "localhost.", "a.localhost", "router.local.", "127.0.0.1", "10.1.2.3", "172.16.0.1", "192.168.1.1", "169.254.169.254",
            "0.0.0.0", "0.1.2.3", "100.64.0.1", "100.127.255.255", "224.0.0.1", "255.255.255.255", "[::1]", "[::]",
            "[fd00::1]", "[fe80::1]", "[fec0::1]", "[ff02::1]", "[::ffff:127.0.0.1]", "[::ffff:c0a8:101]", "[::127.0.0.1]",
            "[64:ff9b::7f00:1]", "[64:ff9b:1::1]", "[2002:7f00:1::]",
        ] {
            assert!(is_local_host(local), "{local}");
        }
        for other in [
            "example.com", "localhost.example.com", "local", "8.8.8.8", "100.63.0.1", "100.128.0.1", "172.32.0.1", "223.255.255.1",
            "[2606:4700::1111]", "[::ffff:8.8.8.8]", "[64:ff9b::808:808]", "[2002:808:808::1]",
        ] {
            assert!(!is_local_host(other), "{other}");
        }
    }

    #[test]
    fn local_hosts_get_http() {
        assert_eq!(url("localhost").as_deref(), Some("http://localhost/"));
        assert_eq!(url("localhost:3000").as_deref(), Some("http://localhost:3000/"));
        assert_eq!(url("localhost:3000/api").as_deref(), Some("http://localhost:3000/api"));
        assert_eq!(url("127.0.0.1:8080").as_deref(), Some("http://127.0.0.1:8080/"));
        assert_eq!(url("192.168.1.10").as_deref(), Some("http://192.168.1.10/"));
        assert_eq!(url("[::1]:8080").as_deref(), Some("http://[::1]:8080/"));
        assert_eq!(url("devbox:8080").as_deref(), Some("http://devbox:8080/"));
        assert_eq!(url("printer.local").as_deref(), Some("http://printer.local/"));
    }

    #[test]
    fn public_ip_gets_https() {
        assert_eq!(url("8.8.8.8").as_deref(), Some("https://8.8.8.8/"));
    }

    #[test]
    fn explicit_schemes_are_kept() {
        assert_eq!(url("https://example.com").as_deref(), Some("https://example.com/"));
        assert_eq!(url("http://example.com/a").as_deref(), Some("http://example.com/a"));
        assert_eq!(url("HTTPS://Example.com").as_deref(), Some("https://example.com/"));
        assert_eq!(url("about:blank").as_deref(), Some("about:blank"));
        assert!(url("file:///tmp/a.html").is_some());
        assert!(url("https://").is_none());
    }

    #[test]
    fn internal_urls_are_normalised() {
        let s = PROTOCOL_SCHEME;
        assert_eq!(url(&format!("{s}://settings")), Some(format!("{s}://settings")));
        assert_eq!(url(&format!("{s}:about")), Some(format!("{s}://about")));
        assert_eq!(url(&format!("{}://NewTab", s.to_uppercase())), Some(format!("{s}://newtab")));
        assert_eq!(url(&format!("{s}://")), None);
    }

    #[test]
    fn non_urls_become_searches() {
        for q in ["hello world", "rust", "3.14", "what is rust?", "foo:bar", "user@example.com", "a."] {
            assert!(url(q).is_none(), "{q:?} should not be a URL");
        }
    }

    #[test]
    fn resolve_input_dispatches() {
        let google = Search { engine: SearchEngine::Google, ..Default::default() };
        assert_eq!(resolve_input("   ", &google), None);
        assert_eq!(resolve_input("example.com", &google), Some(OmniboxTarget::Url("https://example.com/".into())));
        assert_eq!(
            resolve_input("rust lang", &google),
            Some(OmniboxTarget::Search("https://www.google.com/search?q=rust+lang".into()))
        );
    }

    #[test]
    fn a_keyword_sends_the_words_to_its_engine() {
        let mut search = Search { engine: SearchEngine::Google, ..Default::default() };
        let maps = KeywordEngine {
            name: "Maps".into(),
            keyword: "mapa".into(),
            url: "https://maps.example/find/%s/all?z=1".into(),
        };
        search.engines.push(maps);
        let opens = |text: &str| resolve_input(text, &search).unwrap().into_url();
        assert_eq!(opens("yt rust 2024"), "https://www.youtube.com/results?search_query=rust+2024");
        assert_eq!(opens("  GH  gunwale "), "https://github.com/search?q=gunwale", "capitals and spaces don't matter");
        assert_eq!(opens("yt https://example.com/a?b=c"), "https://www.youtube.com/results?search_query=https%3A%2F%2Fexample.com%2Fa%3Fb%3Dc");
        assert_eq!(opens("mapa são luís/ma"), "https://maps.example/find/s%C3%A3o%20lu%C3%ADs%2Fma/all?z=1");
        // The keyword alone, inside other words, or of nobody.
        for text in ["yt", "yt ", "ytx rust", "rust yt", "w rust"] {
            assert!(opens(text).starts_with("https://www.google.com/search?q="), "{text}");
        }
        assert_eq!(opens("yt.example"), "https://yt.example/");
    }

    #[test]
    fn search_urls_encode_queries() {
        let with = |engine, words: &str| search_url(&Search { engine, ..Default::default() }, words);
        assert_eq!(with(SearchEngine::DuckDuckGo, "a&b=c"), "https://duckduckgo.com/?q=a%26b%3Dc");
        assert_eq!(with(SearchEngine::Brave, "café"), "https://search.brave.com/search?q=caf%C3%A9");
        assert!(with(SearchEngine::Startpage, "x").starts_with("https://www.startpage.com/"));
    }

    #[test]
    fn custom_search_templates() {
        let with = |template: &str| {
            search_url(&Search { engine: SearchEngine::Custom, custom_url: template.into(), ..Default::default() }, "rust")
        };
        assert_eq!(with("https://kagi.com/search?q=%s"), "https://kagi.com/search?q=rust");
        assert_eq!(with("https://example.org/find?term="), "https://example.org/find?term=rust");
        // Invalid template falls back to DuckDuckGo.
        assert_eq!(with("javascript:alert(%s)"), "https://duckduckgo.com/?q=rust");
        for bad in ["", "https://", "https://%s.example/", "https://example.org:%s/", "ftp://example.org/%s"] {
            assert!(!is_valid_custom_template(bad), "{bad}");
        }
    }

    #[test]
    fn security_classification() {
        assert_eq!(security_of("https://a.com"), Security::Secure);
        assert_eq!(security_of("http://a.com"), Security::Insecure);
        assert_eq!(security_of(&format!("{PROTOCOL_SCHEME}://newtab")), Security::Internal);
        assert_eq!(security_of("about:blank"), Security::None);
        assert_eq!(security_of("view-source:https://a.test/"), Security::Secure);
        assert_eq!(security_of("view-source:http://a.test/"), Security::Insecure);
    }

    #[test]
    fn ports_that_browsers_block() {
        assert!(BLOCKED_PORTS.is_sorted());
        for url in [
            "http://127.0.0.1:9/",
            "http://localhost:9/path?q=1",
            "https://example.com:9/",
            "http://example.com:0/",
            "https://example.com:22/",
            "http://[::1]:6667/",
            "http://example.com:10080/",
        ] {
            assert!(is_blocked_port(url), "{url}");
            assert!(webkit_refuses(url), "{url}");
        }
        for url in [
            "http://example.com/",
            "http://example.com:80/",
            "https://example.com:443/",
            "http://localhost:3000/",
            "http://127.0.0.1:59999/",
            "https://example.com:8443/:9/",
            "http://example.com/?u=http://127.0.0.1:9/",
            "about:blank",
            "file:///tmp/a.html",
            "ftp://example.com:21/",
            "not a url",
        ] {
            assert!(!is_blocked_port(url), "{url}");
            assert!(!webkit_refuses(url), "{url}");
        }
    }

    #[test]
    fn the_address_of_no_machine_is_refused_by_webkit_only() {
        for url in ["http://0.0.0.0:8000/", "https://0.0.0.0/", "http://0/"] {
            assert!(webkit_refuses(url), "{url}");
            assert!(!is_blocked_port(url), "{url}");
        }
        assert!(!webkit_refuses("http://10.0.0.0/"));
        assert!(!webkit_refuses("http://0.0.0.0.example.com/"));
    }

    #[test]
    fn host_extraction() {
        assert_eq!(host_of("https://www.example.com/x").as_deref(), Some("example.com"));
        assert_eq!(host_of("not a url"), None);
    }

    #[test]
    fn enter_on_an_address_too_long_for_the_bar_opens_all_of_it() {
        let long = format!("https://a.example/?q={}", "x".repeat(SHOWN_URL_LIMIT));
        let shown = crate::tabs::cut(&long, SHOWN_URL_LIMIT);
        assert_eq!(whole_address(shown, &long), long);
        assert_eq!(whole_address("https://b.example/", &long), "https://b.example/");
        assert_eq!(whole_address("https://a.example/", "https://a.example/page"), "https://a.example/");
    }

    #[test]
    fn the_home_page_is_a_site_a_page_of_ours_or_a_file_of_this_computer() {
        assert_eq!(home_address("a.test").as_deref(), Some("https://a.test/"));
        assert_eq!(home_address("file:///home/me/start.html").as_deref(), Some("file:///home/me/start.html"));
        let newtab = crate::branding::internal_url("newtab");
        assert_eq!(home_address(&newtab), Some(newtab));
        for bad in ["file://evil.test/share/a", r"file:\\evil.test\share", "about:blank", "javascript:x"] {
            assert_eq!(home_address(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_edited_bookmark_keeps_only_addresses_that_open() {
        let saved = "https://me:secret@a.test/Path";
        let edited = |text| edited_address(text, saved);
        assert_eq!(edited(" https://me:secret@a.test/Path ").as_deref(), Some(saved), "nothing changed");
        assert_eq!(edited("B.test/New?q=1").as_deref(), Some("https://b.test/New?q=1"));
        assert_eq!(edited("https://me:other@a.test/").as_deref(), Some("https://me:other@a.test/"));
        assert_eq!(edited("localhost:8080").as_deref(), Some("http://localhost:8080/"));
        let internal = format!("{PROTOCOL_SCHEME}://settings");
        let engine_form = format!("https://{PROTOCOL_SCHEME}.passwords/");
        for bad in ["", "  ", "two words", "javascript:alert(1)", "data:text/html,x", "about:blank", "https://", &internal, &engine_form]
        {
            assert_eq!(edited(bad), None, "{bad}");
        }
        assert_eq!(edited_address("javascript:x", "javascript:x").as_deref(), Some("javascript:x"), "an old one can be renamed");
    }
}
