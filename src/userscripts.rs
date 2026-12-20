//! Ultra-lightweight per-site Custom CSS & Custom JS manager.
//!
//! * Zero RAM / zero I/O cost when unused: [`UserScriptStore::load_lazy`] returns
//!   an empty store immediately if `userscripts.json` does not exist on disk.
//! * Never runs on internal (`mbrowser://`), `about:`, `file:`, `data:`, or
//!   `javascript:` pages — only `http://` and `https://` websites.
//! * Generated injection scripts run strictly in page context with zero
//!   references to any browser IPC bridge or secret token.

use std::collections::HashSet;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use url::Url;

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

/// Match a rule pattern (single or comma-separated) against `url`.
///
/// Only `http://` and `https://` URLs can ever match; internal pages,
/// `about:`, `file:`, `javascript:`, and `data:` always return `false`.
pub fn pattern_matches(pattern: &str, url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    let Some(raw_host) = parsed.host_str() else {
        return false;
    };
    let host = raw_host.trim_end_matches('.').to_ascii_lowercase();
    let path = parsed.path().to_ascii_lowercase();

    pattern.split(',').any(|part| single_pattern_matches(part, &host, &path))
}

fn single_pattern_matches(raw: &str, host: &str, path: &str) -> bool {
    let p = raw.trim().to_ascii_lowercase();
    if p.is_empty() {
        return false;
    }
    let p = p
        .strip_prefix("https://")
        .or_else(|| p.strip_prefix("http://"))
        .or_else(|| p.strip_prefix("*://"))
        .unwrap_or(&p);
    if p.is_empty() {
        return false;
    }
    if p == "*" || p == "*/*" {
        return true;
    }

    let (host_pat, path_pat) = match p.find('/') {
        Some(idx) => (&p[..idx], Some(&p[idx..])),
        None => (p, None),
    };
    let host_pat = host_pat.trim_end_matches('.');
    if host_pat.is_empty() {
        return false;
    }

    if !host_matches(host_pat, host) {
        return false;
    }

    match path_pat {
        None => true,
        Some(pp) => path_matches(pp, path),
    }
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

/// Safely encode `text` as a JavaScript string literal, escaping `<`, `>`,
/// U+2028, and U+2029 so sequences like `</style>` or `</script>` never appear
/// verbatim in the generated script.
fn safe_js_string(text: &str) -> String {
    let raw = serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_string());
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out
}

/// Build the JavaScript payload to inject matching CSS and JS rules into `url`.
///
/// Returns `None` immediately (zero allocation) when `rules` is empty or no
/// enabled rule matches `url` with non-empty CSS or JS.
pub fn build_injection_script(rules: &[UserScriptRule], url: &str) -> Option<String> {
    if rules.is_empty() {
        return None;
    }

    let mut css_parts: Vec<&str> = Vec::new();
    let mut js_parts: Vec<&str> = Vec::new();

    for rule in rules {
        if !rule.enabled || !pattern_matches(&rule.pattern, url) {
            continue;
        }
        if !rule.css.trim().is_empty() {
            css_parts.push(rule.css.as_str());
        }
        if !rule.js.trim().is_empty() {
            js_parts.push(rule.js.as_str());
        }
    }

    if css_parts.is_empty() && js_parts.is_empty() {
        return None;
    }

    let mut script = String::new();

    if !css_parts.is_empty() {
        let combined_css = css_parts.join("\n");
        let encoded_css = safe_js_string(&combined_css);
        script.push_str("(function(){\"use strict\";var c=");
        script.push_str(&encoded_css);
        script.push_str(
            ";function a(){var r=document.head||document.documentElement;if(!r)return false;\
             var s=document.createElement(\"style\");s.setAttribute(\"data-mb-userscript\",\"1\");\
             s.textContent=c;r.appendChild(s);return true;}\
             if(!a())document.addEventListener(\"DOMContentLoaded\",a,{once:true});})();\n",
        );
    }

    if !js_parts.is_empty() {
        script.push_str("(function(){\"use strict\";function r(){\n");
        for js in js_parts {
            script.push_str("(function(){\"use strict\";try{\n");
            script.push_str(js);
            script.push_str("\n}catch(e){console.error(\"[userscript]\",e);}})();\n");
        }
        script.push_str(
            "}if(document.readyState===\"loading\")document.addEventListener(\"DOMContentLoaded\",r,{once:true});\
             else r();})();",
        );
    }

    Some(script)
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

        // Path wildcard.
        assert!(pattern_matches("github.com/org/*", "https://github.com/org/repo"));
        assert!(pattern_matches("github.com/org/*", "https://github.com/org/"));
        assert!(pattern_matches("github.com/org/*", "https://github.com/org"));
        assert!(!pattern_matches("github.com/org/*", "https://github.com/other/repo"));
        assert!(!pattern_matches("github.com/org/*", "https://github.com/organization/repo"));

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
    fn disabled_and_empty_stores_produce_none() {
        let empty = UserScriptStore::default();
        assert!(empty.is_empty());
        assert!(!empty.has_active_rules());
        assert_eq!(build_injection_script(&empty.rules, "https://example.com/"), None);

        let disabled = vec![rule("*", false, "body{color:red}", "console.log(1)")];
        assert_eq!(build_injection_script(&disabled, "https://example.com/"), None);

        let blank_code = vec![rule("*", true, "   ", "\n")];
        assert_eq!(build_injection_script(&blank_code, "https://example.com/"), None);
    }

    #[test]
    fn generated_script_escapes_css_isolates_js_and_exposes_no_ipc() {
        let rules = vec![rule(
            "*.example.com",
            true,
            "body::after { content: \"hi </style>\\n\"; }\n/* line 2 */",
            "document.title = 'Custom'; // trailing comment",
        )];

        let script = build_injection_script(&rules, "https://www.example.com/").unwrap();
        assert!(script.contains("data-mb-userscript"));
        assert!(!script.contains("</style>"), "raw </style> must be escaped");
        assert!(script.contains("\\u003c/style\\u003e"));
        assert!(script.contains("\"use strict\""));
        assert!(script.contains("try{"));
        assert!(script.contains("console.error(\"[userscript]\",e)"));
        assert!(script.contains("// trailing comment\n}catch(e)"), "trailing comment must not eat catch");

        // Security invariant: never expose any IPC bridge or token.
        for forbidden in ["window.ipc", "ipc.postMessage", "messageHandlers", "chrome.webview", "__mbToken"] {
            assert!(!script.contains(forbidden), "userscript must never reference {forbidden}");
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
