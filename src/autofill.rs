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

use serde::{Deserialize, Serialize};
use url::Url;

/// Allowed clipboard auto-clear timeouts in seconds (`0` disables clearing).
pub const ALLOWED_CLIPBOARD_CLEAR_SECS: [u32; 4] = [0, 15, 30, 60];
pub const DEFAULT_CLIPBOARD_CLEAR_SECS: u32 = 30;

/// User autofill preferences persisted inside `config.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AutofillPrefs {
    pub passwords_enabled: bool,
    pub offer_save_passwords: bool,
    /// Opt-in: disabled by default.
    pub payments_enabled: bool,
    pub contacts_enabled: bool,
    /// Opt-in: disabled by default.
    pub documents_enabled: bool,
    /// Require an explicit user click/selection before filling form fields
    /// (protects against invisible tracking/phishing autofill scripts).
    pub fill_only_on_click: bool,
    /// Seconds before sensitive values copied from the vault are cleared from
    /// the clipboard (`0 | 15 | 30 | 60`).
    pub clipboard_clear_secs: u32,
}

impl Default for AutofillPrefs {
    fn default() -> Self {
        Self {
            passwords_enabled: true,
            offer_save_passwords: true,
            payments_enabled: false,
            contacts_enabled: true,
            documents_enabled: false,
            fill_only_on_click: true,
            clipboard_clear_secs: DEFAULT_CLIPBOARD_CLEAR_SECS,
        }
    }
}

impl AutofillPrefs {
    /// Sanitize preference fields loaded from disk or settings IPC.
    pub fn sanitize(&mut self) {
        if !ALLOWED_CLIPBOARD_CLEAR_SECS.contains(&self.clipboard_clear_secs) {
            self.clipboard_clear_secs = DEFAULT_CLIPBOARD_CLEAR_SECS;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_security_posture() {
        let prefs = AutofillPrefs::default();
        assert!(prefs.passwords_enabled);
        assert!(prefs.offer_save_passwords);
        assert!(!prefs.payments_enabled, "payments must be opt-in");
        assert!(prefs.contacts_enabled);
        assert!(!prefs.documents_enabled, "documents must be opt-in");
        assert!(prefs.fill_only_on_click, "fill_only_on_click must default to true");
        assert_eq!(prefs.clipboard_clear_secs, 30);
    }

    #[test]
    fn serde_camel_case_and_defaults() {
        let parsed: AutofillPrefs = serde_json::from_str("{}").expect("empty object parses");
        assert_eq!(parsed, AutofillPrefs::default());

        let json = serde_json::to_string(&parsed).expect("serialize");
        assert!(json.contains("\"passwordsEnabled\":true"));
        assert!(json.contains("\"offerSavePasswords\":true"));
        assert!(json.contains("\"paymentsEnabled\":false"));
        assert!(json.contains("\"contactsEnabled\":true"));
        assert!(json.contains("\"documentsEnabled\":false"));
        assert!(json.contains("\"fillOnlyOnClick\":true"));
        assert!(json.contains("\"clipboardClearSecs\":30"));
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
