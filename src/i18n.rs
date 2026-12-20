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
const LOCALES: &[(&str, &str, &str)] = &[("en", "English", include_str!("../ui/locales/en.json"))];

pub const DEFAULT_LANGUAGE: &str = "en";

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
    all.iter()
        .find(|(code, _)| *code == lang)
        .or_else(|| all.iter().find(|(code, _)| *code == DEFAULT_LANGUAGE))
        .map(|(_, v)| v)
        .expect("default locale is embedded")
}

/// Display name of a language code, e.g. `"English"`.
pub fn language_name(lang: &str) -> &'static str {
    LOCALES.iter().find(|(code, ..)| *code == lang).map_or("English", |(_, name, _)| name)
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

/// JavaScript served at `/i18n.js` to every internal page.
pub fn script(lang: &str) -> String {
    let meta = serde_json::json!({
        "appName": branding::APP_NAME,
        "scheme": branding::PROTOCOL_SCHEME,
        "version": branding::APP_VERSION,
        "license": branding::LICENSE,
        "repository": branding::REPOSITORY_URL,
        "language": lang,
        "languageName": language_name(lang),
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
    });
    format!("window.MB_I18N = {};\nwindow.MB_META = {};\n", locale(lang), meta)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_locale_parses_and_resolves_keys() {
        assert!(locale("en").is_object());
        assert_eq!(t("en", "tabMenu.closeTab"), "Close Tab");
        assert_eq!(t("en", "missing.key"), "missing.key");
    }

    #[test]
    fn unknown_language_falls_back_to_english() {
        assert_eq!(t("xx", "tabMenu.closeTab"), "Close Tab");
    }

    #[test]
    fn app_placeholder_is_replaced() {
        let raw = LOCALES[0].2;
        assert!(raw.contains("{app}"));
        assert!(!raw.contains(branding::APP_NAME), "locale files must use {{app}}, not the product name");
        assert!(script("en").contains(branding::APP_NAME));
        assert!(!script("en").contains("{app}"));
    }
}
