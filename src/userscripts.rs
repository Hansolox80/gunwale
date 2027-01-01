//! Ultra-lightweight per-site Custom CSS & Custom JS manager.
//!
//! * Zero RAM / zero I/O cost when unused: [`UserScriptStore::load_lazy`] returns
//!   an empty store immediately if `userscripts.json` does not exist on disk.
//! * Never runs on internal (`gunwale://`), `about:`, `file:`, `data:`, or
//!   `javascript:` pages — only `http://` and `https://` websites.
//! * Generated injection scripts run strictly in page context with zero
//!   references to any browser IPC bridge or secret token.

use std::collections::HashSet;
use std::io;
use std::path::Path;

use aes_gcm::aead::Generate;
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use url::{Host, Url};

use crate::page_scripts::{js_string, style};

use crate::protocol;

/// File name under the browser's config directory.
pub const USERSCRIPTS_FILE: &str = "userscripts.json";

/// Maximum number of userscript rules kept in the store.
pub const MAX_RULES: usize = 200;

/// Maximum byte length of `css` or `js` per rule (64 KB).
pub const MAX_CODE_LEN: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UserScriptRule {
    pub id: String,
    pub name: String,
    pub pattern: String,
    pub enabled: bool,
    pub css: String,
    pub js: String,
}

impl Default for UserScriptRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            pattern: String::new(),
            enabled: true,
            css: String::new(),
            js: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UserScriptStore {
    pub rules: Vec<UserScriptRule>,
}

impl UserScriptStore {
    /// Load `userscripts.json` only if it already exists on disk; otherwise
    /// returns an empty store with zero parsing and zero allocations.
    pub fn load_lazy(path: &Path) -> Self {
        if !path.exists() {
            return Self::default();
        }
        let mut store: Self = crate::config::load_json_or_default(path);
        store.sanitize();
        store
    }

    /// Persist the sanitized store atomically to `path`.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        crate::config::save_json(path, self)
    }

    /// Normalise rule fields, drop entries with an empty pattern, cap code
    /// lengths and rule count, and assign unique IDs where missing or duplicated.
    pub fn sanitize(&mut self) {
        let mut seen_ids = HashSet::new();
        let mut next_id = 1usize;
        let mut cleaned = Vec::with_capacity(self.rules.len().min(MAX_RULES));

        for mut rule in std::mem::take(&mut self.rules) {
            if cleaned.len() >= MAX_RULES {
                break;
            }
            rule.pattern = rule.pattern.trim().chars().take(512).collect();
            if rule.pattern.is_empty() {
                continue;
            }
            rule.name = rule.name.trim().chars().take(80).collect();
            if rule.name.is_empty() {
                rule.name = rule.pattern.chars().take(80).collect();
            }
            truncate_utf8_bytes(&mut rule.css, MAX_CODE_LEN);
            truncate_utf8_bytes(&mut rule.js, MAX_CODE_LEN);

            rule.id = rule.id.trim().chars().take(64).collect();
            if rule.id.is_empty() || !seen_ids.insert(rule.id.clone()) {
                loop {
                    let candidate = format!("rule-{next_id}");
                    next_id += 1;
                    if seen_ids.insert(candidate.clone()) {
                        rule.id = candidate;
                        break;
                    }
                }
            }
            cleaned.push(rule);
        }

        self.rules = cleaned;
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn has_active_rules(&self) -> bool {
        self.rules.iter().any(|r| r.enabled && (!r.css.trim().is_empty() || !r.js.trim().is_empty()))
    }
}

fn truncate_utf8_bytes(s: &mut String, max_bytes: usize) {
    if s.len() <= max_bytes {
        return;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
}

// ---------------------------------------------------------------------------
// Pattern matching
// ---------------------------------------------------------------------------

/// What an address writes with `%` in its path, besides letters with accents.
const PATH: &AsciiSet = &CONTROLS.add(b' ').add(b'"').add(b'<').add(b'>').add(b'`').add(b'{').add(b'}');

/// Match a rule pattern (single or comma-separated) against `url`.
///
/// Only `http://` and `https://` URLs can ever match; internal pages,
/// `about:`, `file:`, `javascript:`, and `data:` always return `false`. On Windows our own pages load
/// from an `https://` address: they never match either.
pub fn pattern_matches(pattern: &str, url: &str) -> bool {
    if protocol::is_internal(url) {
        return false;
    }
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let Some(raw_host) = parsed.host_str() else {
        return false;
    };
    let page = Page {
        is_https: parsed.scheme() == "https",
        host: raw_host.trim_end_matches('.').to_ascii_lowercase(),
        port: parsed.port_or_known_default(),
        path: parsed.path().to_ascii_lowercase(),
        query: parsed.query().map(str::to_ascii_lowercase),
    };
    pattern.split(',').any(|part| single_pattern_matches(part, &page))
}

/// The parts of an address that patterns look at.
struct Page {
    is_https: bool,
    host: String,
    port: Option<u16>,
    path: String,
    query: Option<String>,
}

fn single_pattern_matches(raw: &str, page: &Page) -> bool {
    let p = raw.trim().to_ascii_lowercase();
    // A rule for `http://` goes on working where the site has moved to HTTPS, and never the other way.
    if p.starts_with("https://") && !page.is_https {
        return false;
    }
    let p = p
        .strip_prefix("https://")
        .or_else(|| p.strip_prefix("http://"))
        .or_else(|| p.strip_prefix("*://"))
        .unwrap_or(&p);
    if p == "*" || p == "*/*" {
        return true;
    }

    let (host_pat, path_pat) = match p.find('/') {
        Some(idx) => (&p[..idx], Some(&p[idx..])),
        None => (p, None),
    };
    let (host_pat, port) = split_port(host_pat);
    if port.is_some_and(|port| port != "*" && port.parse().ok() != page.port) {
        return false;
    }
    if !host_matches(&as_in_addresses(host_pat.trim_end_matches('.')), &page.host) {
        return false;
    }

    match path_pat {
        None => true,
        Some(pp) => {
            let pp = utf8_percent_encode(pp, PATH).to_string().to_ascii_lowercase();
            // What comes after `?` counts only for the patterns that have one.
            match &page.query {
                Some(query) if pp.contains('?') => path_matches(&pp, &format!("{}?{query}", page.path)),
                _ => path_matches(&pp, &page.path),
            }
        }
    }
}

/// `localhost:3000` in two. The colons of `[::1]` are not a port.
fn split_port(host: &str) -> (&str, Option<&str>) {
    match host.rsplit_once(':') {
        Some((name, port)) if port == "*" || (!port.is_empty() && port.bytes().all(|b| b.is_ascii_digit())) => {
            (name, Some(port))
        }
        _ => (host, None),
    }
}

/// A name with accents as it stands in an address: `münchen.de` is `xn--mnchen-3ya.de` there.
fn as_in_addresses(host_pat: &str) -> String {
    let (star, name) = match host_pat.strip_prefix("*.") {
        Some(name) => ("*.", name),
        None => ("", host_pat),
    };
    if name.is_ascii() {
        return host_pat.to_string();
    }
    Host::parse(name).map_or_else(|_| host_pat.to_string(), |host| format!("{star}{host}"))
}

fn host_matches(host_pat: &str, host: &str) -> bool {
    if host_pat == "*" {
        return true;
    }
    if let Some(base) = host_pat.strip_prefix("*.") {
        if base.is_empty() {
            return false;
        }
        return host == base
            || (host.len() > base.len()
                && host.ends_with(base)
                && host.as_bytes()[host.len() - base.len() - 1] == b'.');
    }
    host == host_pat
        || (!host_pat.starts_with("www.")
            && host.len() == host_pat.len() + 4
            && host.starts_with("www.")
            && &host[4..] == host_pat)
}

fn path_matches(path_pat: &str, path: &str) -> bool {
    if path_pat == "/" || path_pat == "/*" {
        return true;
    }
    if let Some(prefix) = path_pat.strip_suffix('*')
        && !prefix.contains('*')
    {
        if path.starts_with(prefix) {
            return true;
        }
        if let Some(no_slash) = prefix.strip_suffix('/') {
            return path == no_slash;
        }
        return false;
    }
    if path_pat.contains('*') {
        return wildcard_match(path_pat.as_bytes(), path.as_bytes());
    }
    path == path_pat || path.trim_end_matches('/') == path_pat.trim_end_matches('/')
}

fn wildcard_match(pattern: &[u8], text: &[u8]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while ti < text.len() {
        if pi < pattern.len() && pattern[pi] == text[ti] {
            pi += 1;
            ti += 1;
        } else if pi < pattern.len() && pattern[pi] == b'*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(s) = star_idx {
            pi = s + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < pattern.len() && pattern[pi] == b'*' {
        pi += 1;
    }
    pi == pattern.len()
}

// ---------------------------------------------------------------------------
// Injection script builder
// ---------------------------------------------------------------------------

fn rules_for<'a>(rules: &'a [UserScriptRule], url: &str) -> impl Iterator<Item = &'a UserScriptRule> {
    rules.iter().filter(move |rule| rule.enabled && pattern_matches(&rule.pattern, url))
}

/// What stops a script outside the site that its rule was compared with. The page can go somewhere else
/// between that moment and the one in which the engine runs the script, and frames are other pages.
fn elsewhere(url: &str) -> Option<String> {
    let origin = Url::parse(url).ok()?.origin();
    origin.is_tuple().then(|| {
        format!("window!==window.top||window.location.origin!=={}", js_string(&origin.ascii_serialization()))
    })
}

/// Scripts that give the page at `url` its styles, each rule a sheet of its own: a bracket that is
/// missing in one leaves the others alone. Run once more they change nothing.
pub fn styles(rules: &[UserScriptRule], url: &str) -> Vec<String> {
    let Some(elsewhere) = elsewhere(url) else { return Vec::new() };
    rules_for(rules, url)
        .filter(|rule| !rule.css.trim().is_empty())
        .enumerate()
        .map(|(i, rule)| format!("if(!({elsewhere})){}", style(&format!("user-{i}"), &rule.css, false)))
        .collect()
}

/// The scripts of the person for `url`. Each one runs by itself: the engine reads a whole script before
/// it starts, so a mistake in one would stop everything that comes in the same text.
///
/// Brackets in the script of a rule could close ours, and what follows would run without the question
/// where it is. `break` then stands outside the block with its name, which nobody can guess: that is a
/// mistake in the text, and the engine runs nothing of it.
pub fn scripts(rules: &[UserScriptRule], url: &str) -> Vec<String> {
    let Some(elsewhere) = elsewhere(url) else { return Vec::new() };
    rules_for(rules, url)
        .filter(|rule| !rule.js.trim().is_empty())
        .map(|rule| {
            let end = format!("e{:016x}", u64::generate());
            format!(
                "(function(){{\"use strict\";if({elsewhere})return;function r(){{{end}:{{try{{\n{}\n}}catch(e){{console.error({},e);}}break {end};}}}}\
                 if(document.readyState===\"loading\")document.addEventListener(\"DOMContentLoaded\",r,{{once:true}});\
                 else r();}})();",
                rule.js,
                js_string(&format!("[{}]", rule.name)),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(pattern: &str, enabled: bool, css: &str, js: &str) -> UserScriptRule {
        UserScriptRule {
            id: "r1".into(),
            name: "Rule".into(),
            pattern: pattern.into(),
            enabled,
            css: css.into(),
            js: js.into(),
        }
    }

    fn everything(rules: &[UserScriptRule], url: &str) -> Vec<String> {
        styles(rules, url).into_iter().chain(scripts(rules, url)).collect()
    }

    #[test]
    fn our_own_pages_never_match_in_any_form() {
        use crate::branding::PROTOCOL_SCHEME as SCHEME;

        for page in ["passwords", "settings", "chrome", "no-such-page.invalid"] {
            for url in [format!("https://{SCHEME}.{page}/"), format!("http://{SCHEME}.{page}/x"), format!("{SCHEME}://{page}")] {
                for pattern in ["*", "*/*", &url, &format!("{SCHEME}.*"), &format!("*.{page}")] {
                    assert!(!pattern_matches(pattern, &url), "{pattern} matched {url}");
                }
                let rule = rule("*", true, "p{}", "1");
                assert!(everything(&[rule], &url).is_empty(), "{url}");
            }
        }
        assert!(pattern_matches("*", &format!("https://{SCHEME}.netlify.app/")), "a website with a name like ours");
    }

    #[test]
    fn pattern_matching_domains_wildcards_paths_and_schemes() {
        // Universal wildcard matches http/https only.
        assert!(pattern_matches("*", "https://example.com/"));
        assert!(pattern_matches("*", "http://localhost:8080/app"));

        // Subdomain wildcard.
        assert!(pattern_matches("*.youtube.com", "https://youtube.com/"));
        assert!(pattern_matches("*.youtube.com", "https://www.youtube.com/watch?v=1"));
        assert!(pattern_matches("*.youtube.com", "https://m.music.youtube.com/"));
        assert!(!pattern_matches("*.youtube.com", "https://notyoutube.com/"));

        // Bare domain matches exact + www.
        assert!(pattern_matches("youtube.com", "https://youtube.com/"));
        assert!(pattern_matches("youtube.com", "https://www.youtube.com/"));
        assert!(!pattern_matches("youtube.com", "https://music.youtube.com/"));
        assert!(!pattern_matches("youtube.com", "https://notyoutube.com/"));

        // Written out, HTTPS is a condition. HTTP is none: most sites have moved since.
        assert!(pattern_matches("https://bank.example/*", "https://bank.example/a"));
        assert!(!pattern_matches("https://bank.example/*", "http://bank.example/a"));
        assert!(pattern_matches("http://bank.example/*", "https://bank.example/a"));

        // Path wildcard.
        assert!(pattern_matches("github.com/org/*", "https://github.com/org/repo"));
        assert!(pattern_matches("github.com/org/*", "https://github.com/org/"));
        assert!(pattern_matches("github.com/org/*", "https://github.com/org"));
        assert!(!pattern_matches("github.com/org/*", "https://github.com/other/repo"));
        assert!(!pattern_matches("github.com/org/*", "https://github.com/organization/repo"));

        // Ports, names and paths with accents, and what comes after `?`.
        assert!(pattern_matches("localhost:3000", "http://localhost:3000/app"));
        assert!(!pattern_matches("localhost:3000", "http://localhost:8080/app"));
        assert!(pattern_matches("localhost", "http://localhost:8080/app"));
        assert!(pattern_matches("localhost:*/app/*", "http://localhost:8080/app/x"));
        assert!(pattern_matches("example.com:443", "https://example.com/"));
        assert!(pattern_matches("[::1]:8080", "http://[::1]:8080/"));
        assert!(pattern_matches("[::1]", "http://[::1]:8080/"));
        assert!(pattern_matches("münchen.de", "https://www.münchen.de/"));
        assert!(pattern_matches("*.café.example", "https://a.café.example/menu"));
        assert!(pattern_matches("example.com/Ação/*", "https://example.com/Ação/1"));
        assert!(pattern_matches("example.com/two words", "https://example.com/two%20words"));
        assert!(pattern_matches("youtube.com/watch?v=*", "https://www.youtube.com/watch?v=abc"));
        assert!(!pattern_matches("youtube.com/watch?v=*", "https://www.youtube.com/watch"));
        assert!(pattern_matches("youtube.com/watch", "https://www.youtube.com/watch?v=abc"));

        // Tolerates scheme prefix and comma-separated lists.
        assert!(pattern_matches("https://example.com", "https://example.com/page"));
        assert!(pattern_matches("a.com, *.b.com", "https://sub.b.com/x"));

        // Strictly rejects non-web schemes.
        let internal = crate::branding::internal_url("settings");
        for forbidden in [
            internal.as_str(),
            "about:blank",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "data:text/html,<h1>hi</h1>",
        ] {
            assert!(!pattern_matches("*", forbidden), "{forbidden} must never match");
        }
    }

    #[test]
    fn disabled_and_empty_rules_run_nothing() {
        let empty = UserScriptStore::default();
        assert!(empty.is_empty());
        assert!(!empty.has_active_rules());
        assert!(everything(&empty.rules, "https://example.com/").is_empty());

        let disabled = vec![rule("*", false, "body{color:red}", "console.log(1)")];
        assert!(everything(&disabled, "https://example.com/").is_empty());

        let blank_code = vec![rule("*", true, "   ", "\n")];
        assert!(everything(&blank_code, "https://example.com/").is_empty());
    }

    #[test]
    fn a_mistake_in_one_rule_leaves_the_others_alone() {
        let rules = [
            rule("*.example.com", true, "body { color: red", "if ( {"),
            rule("*.example.com", true, "a::after { content: \"hi\\n\"; }", "document.title = 'Custom'; // note"),
            rule("other.example", true, "p{}", "1"),
        ];
        let url = "https://www.example.com/";

        let sheets = styles(&rules, url);
        assert_eq!(sheets.len(), 2, "one sheet for each rule");
        assert!(sheets[0].contains("mb-user-0") && sheets[1].contains("mb-user-1"));
        assert!(!sheets[1].contains("color: red"));

        let scripts = scripts(&rules, url);
        assert_eq!(scripts.len(), 2, "one script for each rule");
        assert!(!scripts[1].contains("if ( {"));
        assert!(scripts[1].contains("// note\n}catch(e)"), "a comment at the end must not eat what follows");
        assert!(scripts[1].contains("console.error(\"[Rule]\",e)"));

        for script in sheets.iter().chain(&scripts) {
            let guard = "window!==window.top||window.location.origin!==\"https://www.example.com\"";
            assert!(script.find(guard).is_some_and(|at| at < 60), "nothing runs before the look at the address");
        }

        // Security invariant: never expose any IPC bridge or token.
        for script in sheets.iter().chain(&scripts) {
            for forbidden in ["window.ipc", "ipc.postMessage", "messageHandlers", "chrome.webview", "__mbToken"] {
                assert!(!script.contains(forbidden), "userscript must never reference {forbidden}");
            }
        }
    }

    #[test]
    fn lazy_load_missing_file_does_not_create_anything() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(USERSCRIPTS_FILE);
        assert!(!path.exists());
        let store = UserScriptStore::load_lazy(&path);
        assert!(store.is_empty());
        assert!(!path.exists(), "load_lazy must not create missing files");
    }

    #[test]
    fn sanitize_assigns_unique_ids_drops_empty_patterns_and_caps_code() {
        let mut store = UserScriptStore {
            rules: vec![
                UserScriptRule {
                    id: "".into(),
                    name: "".into(),
                    pattern: "  ".into(),
                    enabled: true,
                    css: "a{}".into(),
                    js: "".into(),
                },
                UserScriptRule {
                    id: "dup".into(),
                    name: "".into(),
                    pattern: "example.com".into(),
                    enabled: true,
                    css: "a".repeat(MAX_CODE_LEN + 50),
                    js: "".into(),
                },
                UserScriptRule {
                    id: "dup".into(),
                    name: "Second".into(),
                    pattern: "*.rust-lang.org".into(),
                    enabled: true,
                    css: "".into(),
                    js: "1+1".into(),
                },
            ],
        };
        store.sanitize();
        assert_eq!(store.rules.len(), 2);
        assert_eq!(store.rules[0].id, "dup");
        assert_eq!(store.rules[0].name, "example.com");
        assert_eq!(store.rules[0].css.len(), MAX_CODE_LEN);
        assert_ne!(store.rules[1].id, "dup");
        assert!(!store.rules[1].id.is_empty());
        assert!(store.has_active_rules());
    }
}
