//! Autofill preferences and strict origin matching.
//!
//! Security defaults:
//! - Passwords & contacts are enabled by default; payments & documents are
//!   opt-in (`false`).
//! - `fill_only_on_click` defaults to `true` to defend against hidden
//!   credential-harvesting / phishing inputs that attempt to harvest silent
//!   autofill values.
//! - [`origin_matches`] enforces strict Web Origin (`scheme://host[:port]`)
//!   equality and **never** matches an `https://` credential onto an `http://`
//!   page (preventing protocol-downgrade credential theft).

use std::collections::HashSet;
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::branding::PROTOCOL_SCHEME;
use crate::protocol::known_hosts;

/// Allowed clipboard auto-clear timeouts in seconds (`0` disables clearing).
pub const ALLOWED_CLIPBOARD_CLEAR_SECS: [u32; 4] = [0, 15, 30, 60];
pub const DEFAULT_CLIPBOARD_CLEAR_SECS: u32 = 30;
/// Maximum number of "never save passwords for this site" origins persisted.
pub const MAX_NEVER_SAVE_ORIGINS: usize = 500;

/// User autofill preferences persisted inside `config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AutofillPrefs {
    pub passwords_enabled: bool,
    pub offer_save_passwords: bool,
    /// Which tabs the vault shows, besides the one of the passwords. What is saved stays.
    pub payments_enabled: bool,
    pub contacts_enabled: bool,
    pub documents_enabled: bool,
    /// The engine keeps what is typed in the forms of websites and suggests it (Windows). It has
    /// nothing to do with the vault.
    pub remember_forms: bool,
    /// Require an explicit user click/selection before filling form fields
    /// (protects against invisible tracking/phishing autofill scripts).
    pub fill_only_on_click: bool,
    /// Seconds before sensitive values copied from the vault are cleared from
    /// the clipboard (`0 | 15 | 30 | 60`).
    pub clipboard_clear_secs: u32,
    /// Canonical Web Origins where the user opted to never offer saving passwords.
    #[serde(default)]
    pub never_save_origins: Vec<String>,
}

impl Default for AutofillPrefs {
    fn default() -> Self {
        Self {
            passwords_enabled: true,
            offer_save_passwords: true,
            payments_enabled: true,
            contacts_enabled: true,
            documents_enabled: true,
            remember_forms: true,
            fill_only_on_click: true,
            clipboard_clear_secs: DEFAULT_CLIPBOARD_CLEAR_SECS,
            never_save_origins: Vec::new(),
        }
    }
}

impl AutofillPrefs {
    /// Sanitize preference fields loaded from disk or settings IPC.
    pub fn sanitize(&mut self) {
        if !ALLOWED_CLIPBOARD_CLEAR_SECS.contains(&self.clipboard_clear_secs) {
            self.clipboard_clear_secs = DEFAULT_CLIPBOARD_CLEAR_SECS;
        }
        let mut seen = HashSet::new();
        let mut clean = Vec::with_capacity(self.never_save_origins.len().min(MAX_NEVER_SAVE_ORIGINS));
        for raw in &self.never_save_origins {
            if clean.len() >= MAX_NEVER_SAVE_ORIGINS {
                break;
            }
            if let Some(origin) = normalize_origin(raw)
                && seen.insert(origin.clone())
            {
                clean.push(origin);
            }
        }
        self.never_save_origins = clean;
    }
}

/// Extract a canonical Web Origin (`scheme://host[:port]`) for `http` and
/// `https` URLs only.
///
/// - Lowercases scheme and hostname.
/// - Strips default ports (`:80` for `http`, `:443` for `https`).
/// - Preserves non-default ports and IPv6 bracket notation.
/// - Rejects non-HTTP(S) schemes (`file:`, `javascript:`, `data:`, `ftp:`,
///   `about:`, etc.) and malformed URLs.
pub fn normalize_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = parsed.host_str()?;
    if host.is_empty() {
        return None;
    }
    let host = host.to_ascii_lowercase();
    match parsed.port() {
        Some(port) => Some(format!("{scheme}://{host}:{port}")),
        None => Some(format!("{scheme}://{host}")),
    }
}

/// Strict Web Origin equality check between a stored credential origin and a
/// target page URL.
///
/// Never matches:
/// - `https://` stored credentials onto an `http://` page (downgrade refusal)
/// - `http://` stored credentials onto an `https://` page
/// - Different subdomains (`example.com` vs `sub.example.com`)
/// - Different ports (`:8443` vs default `:443`)
/// - Non-HTTP(S) or invalid URLs
pub fn origin_matches(stored: &str, page_url: &str) -> bool {
    let Some(stored_origin) = normalize_origin(stored) else {
        return false;
    };
    let Some(page_origin) = normalize_origin(page_url) else {
        return false;
    };
    if stored_origin.starts_with("https://") && page_origin.starts_with("http://") {
        return false;
    }
    stored_origin == page_origin
}

/// Pure classifier that decides whether a form/input context is a real login
/// or signup flow rather than a search bar, comment box, chat input, filter,
/// or newsletter signup.
///
/// Rules:
/// - Any search input (`is_search_input == true`) is unconditionally rejected.
/// - A visible password field or explicit auth `autocomplete` (`current-password`,
///   `new-password`, `username`) is accepted immediately.
/// - Multi-step email/username login forms (no password field rendered yet)
///   are accepted only when `form_hint` (form action + submit button text)
///   contains no search/comment/chat/newsletter/subscribe/filter terms AND
///   explicitly indicates authentication intent.
pub fn is_likely_login_context(
    has_password_field: bool,
    has_auth_autocomplete: bool,
    form_hint: &str,
    is_search_input: bool,
) -> bool {
    if is_search_input {
        return false;
    }
    if has_password_field || has_auth_autocomplete {
        return true;
    }

    let hint = form_hint.trim().to_lowercase();
    if hint.is_empty() {
        return false;
    }

    const REJECT_TERMS: &[&str] = &[
        "search",
        "pesquis",
        "buscar",
        "comment",
        "coment",
        "chat",
        "newsletter",
        "subscribe",
        "unsubscribe",
        "filter",
        "filtro",
    ];
    if REJECT_TERMS.iter().any(|term| hint.contains(term)) {
        return false;
    }

    const AUTH_TERMS: &[&str] = &[
        "login",
        "log in",
        "log-in",
        "sign in",
        "signin",
        "sign-in",
        "entrar",
        "acessar",
        "fazer login",
        "iniciar sessão",
        "iniciar sessao",
        "/auth",
        "authenticate",
    ];
    AUTH_TERMS.iter().any(|term| hint.contains(term))
}

/// Build the document-start initialization script that detects real login and
/// signup forms on website tabs without polling or `MutationObserver` overhead.
///
/// Security posture mirrors `shortcut_script` in `webview.rs`:
/// - Sealed IIFE capturing `TOKEN`, native `postMessage`, and `JSON.stringify`
///   at document start so later page scripts cannot intercept or spoof events.
/// - Immediately exits in popup windows (`window.opener`).
/// - Strictly rejects search, filter, comment, chat, and newsletter inputs
///   when no visible password field is present.
pub fn build_login_detector_script(token: &str) -> String {
    let token_literal = serde_json::to_string(token).unwrap_or_else(|_| "\"\"".to_string());
    format!(
        r#"(function () {{
  "use strict";
  if (window.opener) return;
  var TOKEN = {token_literal};
  var stringify = JSON.stringify;
  var send = null;
  try {{
    var h = window.webkit && window.webkit.messageHandlers && window.webkit.messageHandlers.ipc;
    if (h && typeof h.postMessage === "function") {{
      send = h.postMessage.bind(h);
    }} else if (window.chrome && window.chrome.webview && typeof window.chrome.webview.postMessage === "function") {{
      send = window.chrome.webview.postMessage.bind(window.chrome.webview);
    }}
  }} catch (_) {{}}
  if (!send) return;

  var AUTH_AC_RE = /\b(current-password|new-password|username)\b/i;
  var NOISE_RE = /\b(search|pesquis\w*|buscar|busca|comment\w*|coment\w*|chat|newsletter|subscrib\w*|unsubscrib\w*|filter|filtro)\b/i;
  var AUTH_HINT_RE = /(login|log[\s-]?in|sign[\s-]?in|signin|entrar|acessar|fazer login|iniciar sess[aã]o|\/auth\b|authenticate)/i;

  // No login has a name or password this long: never copy or compare longer texts.
  var MAX_VALUE = 256;

  function shortValue(el) {{
    var value = el.value || "";
    return value.length > MAX_VALUE ? "" : value;
  }}

  var formReported = false;
  var lastFocusAt = 0;
  var lastSubmitSig = "";
  var lastSubmitAt = 0;

  function pageOrigin() {{
    try {{
      var proto = window.location && window.location.protocol;
      if (proto !== "http:" && proto !== "https:") return null;
      var origin = window.location.origin;
      if (!origin || origin === "null") return null;
      return origin;
    }} catch (_) {{
      return null;
    }}
  }}

  function emit(payload) {{
    try {{
      send(stringify(payload));
    }} catch (_) {{}}
  }}

  function isVisible(el) {{
    if (!el || el.disabled) return false;
    var type = (el.getAttribute && (el.getAttribute("type") || "text").toLowerCase()) || "";
    if (type === "hidden") return false;
    try {{
      var style = window.getComputedStyle(el);
      if (style && (style.display === "none" || style.visibility === "hidden" || style.opacity === "0")) {{
        return false;
      }}
    }} catch (_) {{}}
    return el.offsetWidth > 0 || el.offsetHeight > 0 || (el.getClientRects && el.getClientRects().length > 0);
  }}

  function hasAuthAutocomplete(el) {{
    if (!el || !el.getAttribute) return false;
    var ac = (el.getAttribute("autocomplete") || "").toLowerCase();
    return AUTH_AC_RE.test(ac);
  }}

  function isSearchOrNoiseInput(el) {{
    if (!el || !el.tagName || el.tagName.toLowerCase() !== "input") return true;
    var type = (el.getAttribute("type") || "text").toLowerCase();
    if (
      type === "search" || type === "hidden" || type === "checkbox" ||
      type === "radio" || type === "submit" || type === "button" ||
      type === "reset" || type === "file" || type === "range" ||
      type === "color" || type === "date" || type === "image"
    ) {{
      return true;
    }}
    var role = (el.getAttribute("role") || "").toLowerCase();
    if (role === "search" || role === "searchbox" || role === "combobox") return true;
    if (el.closest && el.closest('[role="search"], form[role="search"], search')) return true;
    if (type === "password" || hasAuthAutocomplete(el)) return false;
    var meta = [
      el.name || "",
      el.id || "",
      el.placeholder || "",
      el.getAttribute("aria-label") || ""
    ].join(" ");
    return NOISE_RE.test(meta);
  }}

  function isCredentialField(el) {{
    if (!el || !el.tagName || el.tagName.toLowerCase() !== "input") return false;
    if (!isVisible(el)) return false;
    if (isSearchOrNoiseInput(el)) return false;
    var type = (el.getAttribute("type") || "text").toLowerCase();
    return type === "password" || type === "email" || type === "text" || type === "tel" || hasAuthAutocomplete(el);
  }}

  function findContainer(el) {{
    if (!el) return null;
    if (el.form) return el.form;
    if (el.closest) {{
      var form = el.closest("form");
      if (form) return form;
    }}
    var node = el.parentElement;
    for (var depth = 0; node && depth < 4; depth++, node = node.parentElement) {{
      if (node.querySelector && node.querySelector('input[type="password"]')) {{
        return node;
      }}
      if (node === document.body) break;
    }}
    return el.parentElement || null;
  }}

  function formHintText(container) {{
    if (!container) return "";
    var parts = [];
    if (container.getAttribute) {{
      parts.push(container.getAttribute("action") || "");
      parts.push(container.id || "");
      parts.push(container.getAttribute("aria-label") || "");
    }}
    if (container.querySelectorAll) {{
      var btns = container.querySelectorAll('button, input[type="submit"], input[type="button"], [role="button"]');
      for (var i = 0; i < btns.length && i < 6; i++) {{
        var b = btns[i];
        if (!isVisible(b)) continue;
        parts.push((b.value || b.textContent || "").slice(0, 256).trim().slice(0, 64));
      }}
    }}
    return parts.join(" ").toLowerCase();
  }}

  function containerHasVisiblePassword(container) {{
    if (!container || !container.querySelectorAll) return false;
    var pws = container.querySelectorAll('input[type="password"]');
    for (var i = 0; i < pws.length; i++) {{
      if (isVisible(pws[i])) return true;
    }}
    return false;
  }}

  function isRealLoginContainer(container, focusedInput) {{
    if (!container) return false;
    var role = container.getAttribute ? (container.getAttribute("role") || "").toLowerCase() : "";
    if (role === "search") return false;
    if (focusedInput && isSearchOrNoiseInput(focusedInput)) return false;

    var hasPassword = containerHasVisiblePassword(container);
    var hasAuthAc = false;
    var hasCandidateText = false;
    if (container.querySelectorAll) {{
      var inputs = container.querySelectorAll("input");
      for (var i = 0; i < inputs.length; i++) {{
        var inp = inputs[i];
        if (!isVisible(inp)) continue;
        if (isSearchOrNoiseInput(inp)) continue;
        if (hasAuthAutocomplete(inp)) hasAuthAc = true;
        var t = (inp.getAttribute("type") || "text").toLowerCase();
        if (t === "email" || t === "text" || t === "tel") hasCandidateText = true;
      }}
    }}

    if (hasPassword || hasAuthAc) return true;
    if (!hasCandidateText) return false;

    var hint = formHintText(container);
    if (!hint || NOISE_RE.test(hint)) return false;
    return AUTH_HINT_RE.test(hint);
  }}

  function reportFormOnce() {{
    if (formReported) return;
    var origin = pageOrigin();
    if (!origin) return;
    formReported = true;
    emit({{ cmd: "loginEvent", token: TOKEN, kind: "formDetected", origin: origin }});
  }}

  function scanForLoginForm() {{
    if (formReported) return;
    var pws = document.querySelectorAll('input[type="password"]');
    for (var i = 0; i < pws.length; i++) {{
      if (isVisible(pws[i])) {{
        reportFormOnce();
        return;
      }}
    }}
    var authInputs = document.querySelectorAll('input[autocomplete]');
    for (var j = 0; j < authInputs.length; j++) {{
      var el = authInputs[j];
      if (isVisible(el) && !isSearchOrNoiseInput(el) && hasAuthAutocomplete(el)) {{
        reportFormOnce();
        return;
      }}
    }}
  }}

  function extractAndEmitSubmission(container) {{
    if (!container || !container.querySelectorAll) return;
    var origin = pageOrigin();
    if (!origin) return;

    var pws = container.querySelectorAll('input[type="password"]');
    var password = "";
    var pwEl = null;
    for (var i = 0; i < pws.length; i++) {{
      if (isVisible(pws[i]) && shortValue(pws[i])) {{
        pwEl = pws[i];
        password = shortValue(pws[i]);
        break;
      }}
    }}
    if (!password) return;

    var username = "";
    var inputs = container.querySelectorAll("input");
    for (var j = 0; j < inputs.length; j++) {{
      var inp = inputs[j];
      if (inp === pwEl) break;
      if (!isVisible(inp) || isSearchOrNoiseInput(inp)) continue;
      var t = (inp.getAttribute("type") || "text").toLowerCase();
      if (t === "password") continue;
      var val = shortValue(inp).trim();
      if (!val) continue;
      var ac = (inp.getAttribute("autocomplete") || "").toLowerCase();
      if (ac.indexOf("username") !== -1 || t === "email") {{
        username = val;
        break;
      }}
      username = val;
    }}

    var now = Date.now();
    var sig = origin + "\u0000" + username + "\u0000" + password;
    if (sig === lastSubmitSig && now - lastSubmitAt < 1500) return;
    lastSubmitSig = sig;
    lastSubmitAt = now;

    emit({{
      cmd: "loginEvent",
      token: TOKEN,
      kind: "submitted",
      origin: origin,
      username: username,
      password: password
    }});
  }}

  if (document.readyState === "loading") {{
    document.addEventListener("DOMContentLoaded", scanForLoginForm, {{ passive: true, once: true }});
  }} else {{
    scanForLoginForm();
  }}

  document.addEventListener("focusin", function (e) {{
    if (!e.isTrusted) return;
    var el = e.target;
    if (!isCredentialField(el)) return;
    var container = findContainer(el);
    if (!isRealLoginContainer(container, el)) return;
    reportFormOnce();
    var now = Date.now();
    if (now - lastFocusAt < 400) return;
    var origin = pageOrigin();
    if (!origin) return;
    lastFocusAt = now;
    emit({{ cmd: "loginEvent", token: TOKEN, kind: "fieldFocused", origin: origin }});
  }}, {{ capture: true, passive: true }});

  document.addEventListener("submit", function (e) {{
    var form = e.target;
    if (!isRealLoginContainer(form, null)) return;
    extractAndEmitSubmission(form);
  }}, {{ capture: true, passive: true }});

  document.addEventListener("click", function (e) {{
    if (!e.isTrusted || !e.target || !e.target.closest) return;
    var btn = e.target.closest('button, input[type="submit"], input[type="button"], [role="button"]');
    if (!btn) return;
    var container = findContainer(btn);
    if (!containerHasVisiblePassword(container)) return;
    extractAndEmitSubmission(container);
  }}, {{ capture: true, passive: true }});
}})();"#
    )
}

/// Versions before 1.0-b8 let the engine of Windows keep what was typed in the pages of the browser
/// itself, as plain text: addresses, searches, and the names, streets and notes of the vault. This
/// takes out those fields and leaves the ones of websites. `file` belongs to the engine, which must
/// not be running. How many texts are gone; an error means that some can still be there.
pub fn forget_own_pages(file: &Path) -> rusqlite::Result<usize> {
    if !file.is_file() {
        return Ok(0);
    }
    let mut file = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    // The engine of the window that closed for an update can need a moment more.
    file.busy_timeout(Duration::from_secs(2))?;
    file.pragma_update(None, "secure_delete", "ON")?;
    let has_texts = "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name = 'autofill_edge_field_values')";
    if !file.query_row(has_texts, [], |row| row.get::<_, bool>(0))? {
        return Ok(0);
    }
    let hosts: Vec<_> = known_hosts().map(|host| format!("'{PROTOCOL_SCHEME}.{host}'")).collect();
    let own = format!("FROM autofill_edge_field_client_info WHERE domain_value IN ({})", hosts.join(","));
    let both = file.transaction()?;
    let sql = format!("DELETE FROM autofill_edge_field_values WHERE field_id IN (SELECT field_id {own})");
    let texts = both.execute(&sql, [])?;
    both.execute(&format!("DELETE {own}"), [])?;
    both.commit()?;
    Ok(texts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_fields_of_our_own_pages_are_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Web Data");
        assert_eq!(forget_own_pages(&path), Ok(0), "no engine was here");
        assert!(!path.exists());
        let file = Connection::open(&path).unwrap();
        file.execute_batch("CREATE TABLE autofill (name TEXT, value TEXT)").unwrap();
        assert_eq!(forget_own_pages(&path), Ok(0), "an engine without these fields");
        // As in WebView2 159, with the columns that count.
        file.execute_batch(
            "CREATE TABLE autofill_edge_field_client_info (field_id VARCHAR PRIMARY KEY, domain_value VARCHAR);
             CREATE TABLE autofill_edge_field_values (field_id VARCHAR, value VARCHAR, PRIMARY KEY (field_id, value));",
        )
        .unwrap();
        let hosts = ["passwords", "settings", "chrome", "netlify.app", "com"];
        let hosts = hosts.map(|host| format!("{PROTOCOL_SCHEME}.{host}"));
        for (id, host) in hosts.iter().map(String::as_str).chain(["shop.example"]).enumerate() {
            let id = id.to_string();
            file.execute("INSERT INTO autofill_edge_field_client_info VALUES (?1, ?2)", [&*id, host]).unwrap();
            for text in ["Main Street 1", "a note"] {
                file.execute("INSERT INTO autofill_edge_field_values VALUES (?1, ?2)", [&*id, text]).unwrap();
            }
        }
        assert_eq!(forget_own_pages(&path), Ok(6));
        let left = |sql: &str| {
            let mut rows = file.prepare(sql).unwrap();
            let found = rows.query_map([], |row| row.get::<_, String>(0)).unwrap();
            found.collect::<Result<Vec<_>, _>>().unwrap()
        };
        let websites = [&*hosts[3], &*hosts[4], "shop.example"];
        assert_eq!(left("SELECT domain_value FROM autofill_edge_field_client_info ORDER BY field_id"), websites);
        assert_eq!(left("SELECT DISTINCT field_id FROM autofill_edge_field_values ORDER BY field_id"), ["3", "4", "5"]);
        assert_eq!(forget_own_pages(&path), Ok(0), "once is enough");
        file.execute_batch("DROP TABLE autofill_edge_field_client_info").unwrap();
        assert!(forget_own_pages(&path).is_err(), "nobody knows whose they are");
        std::fs::write(&path, "no database at all, only text that is long enough").unwrap();
        assert!(forget_own_pages(&path).is_err());
    }

    #[test]
    fn defaults_match_security_posture() {
        let prefs = AutofillPrefs::default();
        assert!(prefs.passwords_enabled);
        assert!(prefs.offer_save_passwords);
        assert!(prefs.payments_enabled && prefs.contacts_enabled && prefs.documents_enabled, "every tab is there");
        assert!(prefs.remember_forms);
        assert!(prefs.fill_only_on_click, "fill_only_on_click must default to true");
        assert_eq!(prefs.clipboard_clear_secs, 30);
        assert!(prefs.never_save_origins.is_empty());
    }

    #[test]
    fn serde_camel_case_and_defaults() {
        let parsed: AutofillPrefs = serde_json::from_str("{}").expect("empty object parses");
        assert_eq!(parsed, AutofillPrefs::default());

        let json = serde_json::to_string(&parsed).expect("serialize");
        assert!(json.contains("\"passwordsEnabled\":true"));
        assert!(json.contains("\"offerSavePasswords\":true"));
        assert!(json.contains("\"rememberForms\":true"));
        assert!(json.contains("\"contactsEnabled\":true"));
        assert!(json.contains("\"documentsEnabled\":true"));
        assert!(json.contains("\"fillOnlyOnClick\":true"));
        assert!(json.contains("\"clipboardClearSecs\":30"));
        assert!(json.contains("\"neverSaveOrigins\":[]"));
    }

    #[test]
    fn sanitize_never_save_origins_normalizes_dedupes_and_caps() {
        let mut p = AutofillPrefs {
            never_save_origins: vec![
                "HTTPS://Example.COM:443/login".into(),
                "https://example.com/other".into(), // duplicate after normalization
                "http://localhost:8080/signin".into(),
                "javascript:alert(1)".into(),       // invalid scheme
                "not-a-url".into(),                 // malformed
                "file:///etc/passwd".into(),        // non-HTTP(S)
                "https://sub.example.com:8443".into(),
            ],
            ..AutofillPrefs::default()
        };
        p.sanitize();
        assert_eq!(
            p.never_save_origins,
            vec![
                "https://example.com".to_string(),
                "http://localhost:8080".to_string(),
                "https://sub.example.com:8443".to_string(),
            ]
        );

        // Verify 500-entry cap.
        let mut big = AutofillPrefs {
            never_save_origins: (0..600).map(|i| format!("https://site{i}.example.com/login")).collect(),
            ..AutofillPrefs::default()
        };
        big.sanitize();
        assert_eq!(big.never_save_origins.len(), MAX_NEVER_SAVE_ORIGINS);
        assert_eq!(big.never_save_origins[0], "https://site0.example.com");
        assert_eq!(big.never_save_origins[499], "https://site499.example.com");
    }

    #[test]
    fn login_context_classifier_accepts_auth_and_rejects_noise() {
        // Explicit password field or auth autocomplete -> accepted (unless search input).
        assert!(is_likely_login_context(true, false, "", false));
        assert!(is_likely_login_context(false, true, "", false));
        assert!(is_likely_login_context(true, true, "search", false));

        // Search inputs are ALWAYS rejected even if other flags are set.
        assert!(!is_likely_login_context(true, true, "/auth/login", true));
        assert!(!is_likely_login_context(false, false, "Sign in", true));

        // Multi-step email/username forms without password field yet.
        assert!(is_likely_login_context(false, false, "/auth/step1 Continue", false));
        assert!(is_likely_login_context(false, false, "Sign in", false));
        assert!(is_likely_login_context(false, false, "Log In to account", false));
        assert!(is_likely_login_context(false, false, "Entrar", false));
        assert!(is_likely_login_context(false, false, "Acessar conta", false));
        assert!(is_likely_login_context(false, false, "Fazer login", false));
        assert!(is_likely_login_context(false, false, "INICIAR SESSÃO", false));
        assert!(is_likely_login_context(false, false, "authenticate user", false));

        // Reject search, comment, chat, newsletter, subscribe, filter, and generic forms.
        assert!(!is_likely_login_context(false, false, "Search articles", false));
        assert!(!is_likely_login_context(false, false, "Search login help", false));
        assert!(!is_likely_login_context(false, false, "Add a comment", false));
        assert!(!is_likely_login_context(false, false, "Send chat message", false));
        assert!(!is_likely_login_context(false, false, "Subscribe to our newsletter", false));
        assert!(!is_likely_login_context(false, false, "Filter results", false));
        assert!(!is_likely_login_context(false, false, "Continue", false));
        assert!(!is_likely_login_context(false, false, "", false));
    }

    #[test]
    fn login_detector_script_seals_token_and_rejects_search() {
        let token = "deadbeef0123456789abcdef01234567";
        let script = build_login_detector_script(token);

        assert!(script.contains(token), "script must embed sealed token");
        assert!(script.contains("if (window.opener) return;"), "must skip popup windows");
        assert!(script.contains("loginEvent"), "must emit loginEvent IPC command");
        assert!(script.contains("formDetected"), "must emit formDetected");
        assert!(script.contains("fieldFocused"), "must emit fieldFocused");
        assert!(script.contains("submitted"), "must emit submitted");
        assert!(script.contains(r#"type === "search""#), "must reject search inputs");
        assert!(script.contains(r#"[role="search"]"#), "must reject search landmarks");
        assert!(script.contains("DOMContentLoaded"), "must use passive DOMContentLoaded");
        assert!(script.contains("focusin"), "must listen to focusin");
        assert!(script.contains("submit"), "must listen to submit");
        assert!(script.contains("click"), "must listen to click for JS-handled forms");
        assert!(!script.contains("setInterval"), "must not poll with setInterval");
        assert!(!script.contains("MutationObserver"), "must not attach MutationObserver");
    }

    #[test]
    fn sanitize_clipboard_clear_secs() {
        for valid in [0, 15, 30, 60] {
            let mut p = AutofillPrefs { clipboard_clear_secs: valid, ..AutofillPrefs::default() };
            p.sanitize();
            assert_eq!(p.clipboard_clear_secs, valid);
        }

        for invalid in [1, 10, 29, 45, 90, 999, u32::MAX] {
            let mut p = AutofillPrefs { clipboard_clear_secs: invalid, ..AutofillPrefs::default() };
            p.sanitize();
            assert_eq!(p.clipboard_clear_secs, 30, "invalid {invalid} should sanitize to 30");
        }
    }

    #[test]
    fn normalize_origin_canonicalizes_http_and_https() {
        assert_eq!(
            normalize_origin("HTTPS://Example.COM:443/login?next=/app#top"),
            Some("https://example.com".to_string())
        );
        assert_eq!(
            normalize_origin("http://Example.COM:80/signin"),
            Some("http://example.com".to_string())
        );
        assert_eq!(
            normalize_origin("http://localhost:8080/dashboard"),
            Some("http://localhost:8080".to_string())
        );
        assert_eq!(
            normalize_origin("https://[::1]:8443/secret"),
            Some("https://[::1]:8443".to_string())
        );
        assert_eq!(
            normalize_origin("  https://user:pass@Sub.Example.org/path  "),
            Some("https://sub.example.org".to_string())
        );
    }

    #[test]
    fn normalize_origin_rejects_non_http_and_invalid() {
        assert_eq!(normalize_origin(""), None);
        assert_eq!(normalize_origin("   "), None);
        assert_eq!(normalize_origin("example.com"), None);
        assert_eq!(normalize_origin("javascript:alert(1)"), None);
        assert_eq!(normalize_origin("data:text/html,<h1>hi</h1>"), None);
        assert_eq!(normalize_origin("file:///etc/passwd"), None);
        assert_eq!(normalize_origin("ftp://files.example.com/a"), None);
        assert_eq!(normalize_origin("about:blank"), None);
        assert_eq!(normalize_origin("android://hash@com.example.app"), None);
    }

    #[test]
    fn origin_matches_enforces_strict_origin_and_refuses_https_to_http_downgrade() {
        // Exact matches (ignoring path/query/fragment/case/default port)
        assert!(origin_matches("https://example.com", "https://EXAMPLE.COM:443/login?a=1#h"));
        assert!(origin_matches("http://localhost:3000/a", "http://localhost:3000/b"));
        assert!(origin_matches("https://[::1]:8443/x", "https://[::1]:8443/y"));

        // CRITICAL: HTTPS stored credential must NEVER match an HTTP page!
        assert!(!origin_matches("https://example.com", "http://example.com"));
        assert!(!origin_matches("https://example.com/login", "http://example.com/login"));
        assert!(!origin_matches("https://example.com:443", "http://example.com:80"));

        // HTTP stored credential must not match HTTPS either (strict origin).
        assert!(!origin_matches("http://example.com", "https://example.com"));

        // Subdomains and lookalikes must never match.
        assert!(!origin_matches("https://example.com", "https://sub.example.com"));
        assert!(!origin_matches("https://sub.example.com", "https://example.com"));
        assert!(!origin_matches("https://example.com", "https://example.com.evil.test"));

        // Port mismatch must never match.
        assert!(!origin_matches("https://example.com:8443", "https://example.com"));
        assert!(!origin_matches("http://localhost:3000", "http://localhost:3001"));

        // Non-HTTP(S) schemes must never match.
        assert!(!origin_matches("file:///a", "file:///a"));
        assert!(!origin_matches("https://example.com", "about:blank"));
        assert!(!origin_matches("https://example.com", "javascript:alert(1)"));
    }
}
