//! Minimal internationalisation layer.
//!
//! All UI strings live in `ui/locales/<lang>.json` (nested objects, dot-path
//! keys). The JSON is embedded in the binary. Web UIs receive it through the
//! generated `/i18n.js` script; native strings (the tab context menu) use
//! [`t`]. The `{app}` placeholder is replaced with [`branding::APP_NAME`].
//!
//! Adding a language = adding `ui/locales/<lang>.json` and one line in
//! [`LOCALES`]. No UI code changes.

use std::sync::OnceLock;

use serde_json::Value;

use crate::branding;
use crate::protocol::InternalPage;

/// `(language code, display name, embedded JSON)`.
pub const LOCALES: &[(&str, &str, &str)] = &[
    ("en", "English", include_str!("../ui/locales/en.json")),
    ("pt-BR", "Português (Brasil)", include_str!("../ui/locales/pt-BR.json")),
];

pub const DEFAULT_LANGUAGE: &str = "en";

/// Returns `(code, display_name)` pairs for every bundled language.
pub fn available_languages() -> Vec<(&'static str, &'static str)> {
    LOCALES.iter().map(|(code, name, _)| (*code, *name)).collect()
}

/// Normalize a language code to one of our bundled locales (default `"en"`).
pub fn normalize_language(lang: &str) -> &'static str {
    let trimmed = lang.trim();
    LOCALES
        .iter()
        .find(|(code, ..)| code.eq_ignore_ascii_case(trimmed))
        .map_or(DEFAULT_LANGUAGE, |(code, ..)| *code)
}

fn parse(json: &str) -> Value {
    let text = json.replace("{app}", branding::APP_NAME);
    serde_json::from_str(&text).unwrap_or_else(|e| {
        tracing::error!("invalid locale file: {e}");
        Value::Object(Default::default())
    })
}

/// Parsed locale for `lang`, falling back to English.
pub fn locale(lang: &str) -> &'static Value {
    static CACHE: OnceLock<Vec<(&'static str, Value)>> = OnceLock::new();
    let all = CACHE.get_or_init(|| LOCALES.iter().map(|(code, _, json)| (*code, parse(json))).collect());
    let norm = normalize_language(lang);
    all.iter()
        .find(|(code, _)| *code == norm)
        .or_else(|| all.iter().find(|(code, _)| *code == DEFAULT_LANGUAGE))
        .map(|(_, v)| v)
        .expect("default locale is embedded")
}

/// Display name of a language code, e.g. `"English"`.
pub fn language_name(lang: &str) -> &'static str {
    let norm = normalize_language(lang);
    LOCALES.iter().find(|(code, ..)| *code == norm).map_or("English", |(_, name, _)| name)
}

/// Look up a dot-path key; returns the key itself when missing so gaps are visible.
pub fn t(lang: &str, key: &str) -> String {
    let mut node = locale(lang);
    for part in key.split('.') {
        match node.get(part) {
            Some(next) => node = next,
            None => return key.to_string(),
        }
    }
    node.as_str().map_or_else(|| key.to_string(), str::to_string)
}

/// Metadata object shared by `/i18n.js` and live locale updates.
pub fn meta_json(lang: &str) -> Value {
    let lang = normalize_language(lang);
    let langs: Vec<Value> = LOCALES
        .iter()
        .map(|(code, name, _)| serde_json::json!({ "code": code, "name": name }))
        .collect();
    serde_json::json!({
        "appName": branding::APP_NAME,
        "scheme": branding::PROTOCOL_SCHEME,
        "version": branding::APP_VERSION,
        "license": branding::LICENSE,
        "repository": branding::REPOSITORY_URL,
        "releasesUrl": branding::releases_page_url(),
        "language": lang,
        "languageName": language_name(lang),
        "languages": langs,
        "platform": std::env::consts::OS,
        // Engine URLs of internal pages, for links between them.
        "pages": {
            "newtab": InternalPage::NewTab.load_url(),
            "settings": InternalPage::Settings.load_url(),
            "history": InternalPage::History.load_url(),
            "bookmarks": InternalPage::Bookmarks.load_url(),
            "downloads": InternalPage::Downloads.load_url(),
            "about": InternalPage::About.load_url(),
        },
    })
}

/// JavaScript served at `/i18n.js` to every internal page.
pub fn script(lang: &str) -> String {
    let lang = normalize_language(lang);
    format!("window.MB_I18N = {};\nwindow.MB_META = {};\n", locale(lang), meta_json(lang))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn collect_keys(val: &Value, prefix: &str, out: &mut BTreeSet<String>) {
        match val {
            Value::Object(map) => {
                for (k, v) in map {
                    let path = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
                    collect_keys(v, &path, out);
                }
            }
            _ => {
                out.insert(prefix.to_string());
            }
        }
    }

    #[test]
    fn english_locale_parses_and_resolves_keys() {
        assert!(locale("en").is_object());
        assert_eq!(t("en", "tabMenu.closeTab"), "Close Tab");
        assert_eq!(t("en", "missing.key"), "missing.key");
    }

    #[test]
    fn pt_br_locale_parses_and_resolves_keys() {
        assert!(locale("pt-BR").is_object());
        assert_eq!(normalize_language("pt-br"), "pt-BR");
        assert_eq!(language_name("pt-BR"), "Português (Brasil)");
        assert_ne!(t("pt-BR", "tabMenu.closeTab"), "tabMenu.closeTab");
        assert_ne!(t("pt-BR", "settings.title"), "settings.title");
    }

    #[test]
    fn en_and_pt_br_have_exact_key_parity() {
        let mut en_keys = BTreeSet::new();
        let mut pt_keys = BTreeSet::new();
        collect_keys(locale("en"), "", &mut en_keys);
        collect_keys(locale("pt-BR"), "", &mut pt_keys);
        assert!(en_keys.len() >= 350, "expected full Phase 3 key set, got {}", en_keys.len());
        let missing_in_pt: Vec<_> = en_keys.difference(&pt_keys).collect();
        let extra_in_pt: Vec<_> = pt_keys.difference(&en_keys).collect();
        assert!(missing_in_pt.is_empty(), "keys missing in pt-BR.json: {missing_in_pt:?}");
        assert!(extra_in_pt.is_empty(), "extra keys in pt-BR.json: {extra_in_pt:?}");
    }

    #[test]
    fn unknown_language_falls_back_to_english() {
        assert_eq!(t("xx", "tabMenu.closeTab"), "Close Tab");
    }

    #[test]
    fn app_placeholder_is_replaced_in_all_locales() {
        for (code, _, raw) in LOCALES {
            assert!(raw.contains("{app}"), "{code} must use {{app}}");
            assert!(
                !raw.contains(branding::APP_NAME),
                "locale {code} must use {{app}}, not the product name"
            );
            assert!(
                !raw.contains(&format!("{}://", branding::PROTOCOL_SCHEME)),
                "locale {code} must not hardcode the internal scheme"
            );
            assert!(script(code).contains(branding::APP_NAME));
            assert!(!script(code).contains("{app}"));
        }
    }
}
