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

use crate::assets::Packed;
use crate::branding;
use crate::packed;
use crate::protocol::InternalPage;

/// `(language code, display name, embedded JSON)`.
pub const LOCALES: &[(&str, &str, Packed)] = &[
    ("en", "English", packed!("ui/locales/en.json")),
    ("pt-BR", "Português (Brasil)", packed!("ui/locales/pt-BR.json")),
    ("fr", "Français", packed!("ui/locales/fr.json")),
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

/// Parsed locale for `lang`, falling back to English. Only the languages that
/// are actually used get parsed and stay in memory.
pub fn locale(lang: &str) -> &'static Value {
    static CACHE: [OnceLock<Value>; LOCALES.len()] = [const { OnceLock::new() }; LOCALES.len()];
    let index = lang_index(lang);
    CACHE[index].get_or_init(|| parse(&LOCALES[index].2.text()))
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
        "displayVersion": branding::display_version(),
        "codename": branding::CODENAME,
        "channel": branding::channel_name(),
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
            "error": InternalPage::Error.load_url(),
            "stats": InternalPage::Stats.load_url(),
            "passwords": InternalPage::Passwords.load_url(),
        },
    })
}

/// Partition bucket for `/i18n.js` caching and live locale broadcasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
enum PageBucket {
    Chrome = 0,
    Overlay = 1,
    About = 2,
    Welcome = 3,
    History = 4,
    Bookmarks = 5,
    Downloads = 6,
    Passwords = 7,
    HttpsWarning = 8,
    NotFound = 9,
    ErrorPage = 10,
    Stats = 11,
    Full = 12,
}

impl PageBucket {
    const COUNT: usize = 13;

    fn of(page: Option<InternalPage>) -> Self {
        match page {
            Some(InternalPage::Chrome) => Self::Chrome,
            Some(InternalPage::Overlay) => Self::Overlay,
            Some(InternalPage::About) => Self::About,
            Some(InternalPage::Welcome) => Self::Welcome,
            Some(InternalPage::History) => Self::History,
            Some(InternalPage::Bookmarks) => Self::Bookmarks,
            Some(InternalPage::Downloads) => Self::Downloads,
            Some(InternalPage::Passwords) => Self::Passwords,
            Some(InternalPage::HttpsWarning) => Self::HttpsWarning,
            Some(InternalPage::Error) => Self::ErrorPage,
            Some(InternalPage::Stats) => Self::Stats,
            None => Self::NotFound,
            Some(InternalPage::Settings | InternalPage::NewTab) => Self::Full,
        }
    }

    fn namespaces(self) -> Option<&'static [&'static str]> {
        match self {
            Self::Chrome => Some(&["chrome", "newtab", "tabs", "contextMenu"]),
            Self::Overlay => Some(&["chrome", "overlay", "tabs", "contextMenu", "loginPopup", "downloads"]),
            Self::About => Some(&["about"]),
            Self::Welcome => Some(&["welcome", "settings"]),
            Self::History => Some(&["history", "pages"]),
            Self::Bookmarks => Some(&["bookmarks", "pages"]),
            Self::Downloads => Some(&["downloads", "pages"]),
            Self::Passwords => Some(&["modal", "pages", "passwords", "settings"]),
            Self::HttpsWarning => Some(&["httpsWarning"]),
            Self::NotFound => Some(&["notFound"]),
            Self::ErrorPage => Some(&["errorPage"]),
            Self::Stats => Some(&["stats", "pages"]),
            Self::Full => None,
        }
    }
}

fn lang_index(lang: &str) -> usize {
    let norm = normalize_language(lang);
    LOCALES.iter().position(|(code, ..)| *code == norm).unwrap_or(0)
}

/// Partitioned locale JSON object for `page`, avoiding shipping large unused
/// namespaces (like `settings`) to the top bar, overlay, and lightweight pages.
pub fn locale_for_page(lang: &str, page: Option<InternalPage>) -> Value {
    let full = locale(lang);
    let Some(keys) = PageBucket::of(page).namespaces() else {
        return full.clone();
    };
    let mut map = serde_json::Map::with_capacity(keys.len());
    if let Some(obj) = full.as_object() {
        for &k in keys {
            if let Some(v) = obj.get(k) {
                map.insert(k.to_string(), v.clone());
            }
        }
    }
    Value::Object(map)
}

/// Lazily cached `/i18n.js` payload for `(lang, page)` — zero heap allocations
/// per request after the first load of each `(lang, page)` bucket.
pub fn script_for_page(lang: &str, page: Option<InternalPage>) -> &'static str {
    static CACHE: OnceLock<Box<[OnceLock<String>]>> = OnceLock::new();
    let slots = CACHE.get_or_init(|| {
        (0..LOCALES.len() * PageBucket::COUNT)
            .map(|_| OnceLock::new())
            .collect::<Vec<_>>()
            .into_boxed_slice()
    });
    let l_idx = lang_index(lang);
    let b_idx = PageBucket::of(page) as usize;
    let idx = l_idx * PageBucket::COUNT + b_idx;
    match slots.get(idx) {
        Some(slot) => slot.get_or_init(|| {
            let norm = LOCALES.get(l_idx).map_or(DEFAULT_LANGUAGE, |(code, ..)| *code);
            let strings = locale_for_page(norm, page);
            let meta = meta_json(norm);
            format!("window.MB_I18N={strings};window.MB_META={meta};")
        }),
        None => "window.MB_I18N={};window.MB_META={};",
    }
}

/// JavaScript served at `/i18n.js` with the full locale dictionary.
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
    fn fr_has_the_keys_and_placeholders_of_en() {
        fn placeholders(text: &str) -> Vec<&str> {
            let mut found: Vec<_> =
                text.split('{').skip(1).filter_map(|part| part.split_once('}').map(|(name, _)| name)).collect();
            found.sort_unstable();
            found
        }
        let (mut en_keys, mut fr_keys) = (BTreeSet::new(), BTreeSet::new());
        collect_keys(locale("en"), "", &mut en_keys);
        collect_keys(locale("fr"), "", &mut fr_keys);
        assert_eq!(en_keys, fr_keys);
        for key in &en_keys {
            assert_eq!(placeholders(&t("en", key)), placeholders(&t("fr", key)), "{key}");
        }
        assert_eq!(language_name("FR"), "Français");
    }

    #[test]
    fn unknown_language_falls_back_to_english() {
        assert_eq!(t("xx", "tabMenu.closeTab"), "Close Tab");
    }

    #[test]
    fn app_placeholder_is_replaced_in_all_locales() {
        for (code, _, packed) in LOCALES {
            let raw = packed.text();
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

    #[test]
    fn chrome_i18n_script_is_partitioned_compact_and_cached() {
        let chrome_obj = locale_for_page("en", Some(InternalPage::Chrome));
        assert!(chrome_obj.get("chrome").is_some());
        assert!(chrome_obj.get("newtab").is_some());
        assert!(chrome_obj.get("tabs").is_some());
        assert!(chrome_obj.get("settings").is_none(), "chrome must never load the settings dictionary");

        let js = script_for_page("en", Some(InternalPage::Chrome));
        let i18n_part = js.split(";window.MB_META=").next().unwrap();
        assert!(i18n_part.contains("\"chrome\":{"));
        assert!(i18n_part.contains("\"newtab\":{"));
        assert!(i18n_part.contains("\"tabs\":{"));
        assert!(!i18n_part.contains("\"settings\":{"), "chrome /i18n.js must never embed the settings dictionary");
        assert!(
            js.len() < 12 * 1024,
            "chrome /i18n.js should stay under 12 KB, got {} bytes",
            js.len()
        );
        // Repeated lookups hit the OnceLock cache (exact same static pointer).
        let js2 = script_for_page("en", Some(InternalPage::Chrome));
        assert_eq!(js.as_ptr(), js2.as_ptr());

        // Meta carries dynamic branding fields.
        let meta = meta_json("en");
        assert_eq!(meta["displayVersion"], branding::display_version());
        assert_eq!(meta["codename"], branding::CODENAME);
        assert_eq!(meta["channel"], branding::channel_name());

        // Settings still gets full dictionary; About only gets about namespace.
        let about_obj = locale_for_page("en", Some(InternalPage::About));
        assert!(about_obj.get("about").is_some());
        assert!(about_obj.get("settings").is_none());
        let settings_js = script_for_page("en", Some(InternalPage::Settings));
        assert!(settings_js.contains("\"settings\":{"));
    }
}
