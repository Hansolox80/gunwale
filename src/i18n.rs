//! Minimal internationalisation layer.
//!
//! All UI strings live in `ui/locales/<lang>.json` (nested objects, dot-path
//! keys). The JSON is embedded in the binary. Web UIs receive it through the
//! generated `/i18n.js` script; native strings (the tab context menu) use
//! [`t`]. The `{app}` placeholder is replaced with [`branding::APP_NAME`], and `{ctrl}` with the
//! name of that key on this system ([`platform::COMMAND_KEY`](crate::platform::COMMAND_KEY)).
//!
//! Adding a language = adding `ui/locales/<lang>.json`, one line in [`LOCALES`] and
//! one in `build.rs`. No UI code changes; the tests then check it against English.
//!
//! Only the language in use stays unpacked in memory: another one takes its place.

use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;

use crate::assets::Packed;
use crate::branding;
use crate::{packed, platform};
use crate::protocol::InternalPage;
use crate::ship_icon::ShipIcon;

/// `(language code, display name, embedded JSON)`.
pub const LOCALES: &[(&str, &str, Packed)] = &[
    ("en", "English", packed!("ui/locales/en.json")),
    ("pt-BR", "Português (Brasil)", packed!("ui/locales/pt-BR.json")),
    ("fr", "Français", packed!("ui/locales/fr.json")),
    ("ru", "Русский", packed!("ui/locales/ru.json")),
    ("tr", "Türkçe", packed!("ui/locales/tr.json")),
    ("hi", "हिन्दी", packed!("ui/locales/hi.json")),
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

/// The first of `wanted`, the languages that the system names in the order of the person, that this browser
/// has. `pt_BR.UTF-8`, `pt-PT` and `pt` are all the Portuguese that there is.
pub fn first_known(wanted: &[String]) -> &'static str {
    let main = |code: &str| code.split(['-', '_', '.', '@']).next().unwrap_or_default().to_ascii_lowercase();
    let known = |wanted: &String| LOCALES.iter().map(|(code, ..)| *code).find(|code| main(code) == main(wanted));
    wanted.iter().find_map(known).unwrap_or(DEFAULT_LANGUAGE)
}

fn parse(json: &str) -> Value {
    let text = json.replace("{app}", branding::APP_NAME).replace("{ctrl}", crate::platform::COMMAND_KEY);
    serde_json::from_str(&text).unwrap_or_else(|e| {
        tracing::error!("invalid locale file: {e}");
        Value::Object(Default::default())
    })
}

/// Parsed locale for `lang`, falling back to English. The last one asked for stays
/// in memory, and only that one.
pub fn locale(lang: &str) -> Arc<Value> {
    static ACTIVE: Mutex<Option<(usize, Arc<Value>)>> = Mutex::new(None);
    let index = lang_index(lang);
    let mut active = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, value)) = active.as_ref().filter(|(i, _)| *i == index) {
        return Arc::clone(value);
    }
    let value = Arc::new(load(index));
    *active = Some((index, Arc::clone(&value)));
    value
}

fn load(index: usize) -> Value {
    LOCALES.get(index).map_or(Value::Null, |(_, _, packed)| parse(&packed.text()))
}

/// Display name of a language code, e.g. `"English"`.
pub fn language_name(lang: &str) -> &'static str {
    let norm = normalize_language(lang);
    LOCALES.iter().find(|(code, ..)| *code == norm).map_or("English", |(_, name, _)| name)
}

fn find<'a>(strings: &'a Value, key: &str) -> Option<&'a str> {
    key.split('.').try_fold(strings, |node, part| node.get(part))?.as_str()
}

/// Look up a dot-path key. A text missing in `lang` comes from English, unpacked only for
/// that; the key itself comes back when nobody has it, so gaps are visible.
pub fn t(lang: &str, key: &str) -> String {
    if let Some(text) = find(&locale(lang), key) {
        return text.to_string();
    }
    let english = lang_index(DEFAULT_LANGUAGE);
    if lang_index(lang) != english
        && let Some(text) = find(&load(english), key)
    {
        return text.to_string();
    }
    key.to_string()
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
        // What follows `https://<scheme>.` in our own addresses; anything else is a website.
        "hosts": crate::protocol::known_hosts().collect::<Vec<_>>(),
        "version": branding::APP_VERSION,
        "displayVersion": branding::display_version(),
        "build": branding::BUILD,
        "codename": branding::CODENAME,
        "channel": branding::channel_name(),
        "license": branding::LICENSE,
        "repository": branding::REPOSITORY_URL,
        "support": branding::SUPPORT_URL,
        "releasesUrl": branding::releases_page_url(),
        "language": lang,
        "languageName": language_name(lang),
        "languages": langs,
        "platform": std::env::consts::OS,
        "fromStore": branding::FROM_STORE,
        "icons": ShipIcon::ALL.iter().map(|style| style.id()).collect::<Vec<_>>(),
        "iconShortcuts": platform::ICON_SHORTCUTS,
        // Not the main one: what belongs to the program and not to a profile is set there.
        "profiles": crate::platform::has_profiles(),
        "otherProfile": crate::profiles::here().is_some(),
        "keys": crate::keys::labels(lang),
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
            "timeMachine": InternalPage::TimeMachine.load_url(),
        },
    })
}

/// Partition bucket for `/i18n.js` and live locale broadcasts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageBucket {
    Chrome,
    Overlay,
    About,
    Welcome,
    History,
    Bookmarks,
    Downloads,
    Passwords,
    HttpsWarning,
    NotFound,
    ErrorPage,
    Stats,
    TimeMachine,
    Full,
}

impl PageBucket {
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
            Some(InternalPage::TimeMachine) => Self::TimeMachine,
            None => Self::NotFound,
            Some(InternalPage::Settings | InternalPage::NewTab) => Self::Full,
        }
    }

    fn namespaces(self) -> Option<&'static [&'static str]> {
        match self {
            Self::Chrome => Some(&["chrome", "newtab", "tabs", "contextMenu"]),
            Self::Overlay => Some(&["chrome", "overlay", "tabs", "contextMenu", "loginPopup", "permissions", "dialogs", "videos", "downloads", "machine", "workspaces", "profiles", "webApps", "extensions"]),
            Self::About => Some(&["about"]),
            Self::Welcome => Some(&["welcome", "settings", "videos"]),
            Self::History => Some(&["history", "pages"]),
            Self::Bookmarks => Some(&["bookmarks", "pages"]),
            Self::Downloads => Some(&["downloads", "pages"]),
            Self::Passwords => Some(&["modal", "pages", "passwords", "settings"]),
            Self::HttpsWarning => Some(&["httpsWarning"]),
            Self::NotFound => Some(&["notFound"]),
            Self::ErrorPage => Some(&["errorPage"]),
            // Sizes and speeds are written like the ones of the downloads.
            Self::Stats => Some(&["modal", "stats", "pages", "downloads"]),
            Self::TimeMachine => Some(&["modal", "timeMachine", "machine", "pages", "downloads", "history"]),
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
        return Value::clone(&full);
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

/// `/i18n.js` for `page`. Made for each request: a page asks for it once.
pub fn script_for_page(lang: &str, page: Option<InternalPage>) -> String {
    let lang = normalize_language(lang);
    format!("window.MB_I18N={};window.MB_META={};", locale_for_page(lang, page), meta_json(lang))
}

/// JavaScript served at `/i18n.js` with the full locale dictionary.
pub fn script(lang: &str) -> String {
    let lang = normalize_language(lang);
    format!("window.MB_I18N = {};\nwindow.MB_META = {};\n", locale(lang), meta_json(lang))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    #[test]
    fn a_new_profile_speaks_the_language_of_the_system() {
        let first = |wanted: &[&str]| first_known(&wanted.iter().map(ToString::to_string).collect::<Vec<_>>());
        for (system, language) in [
            // As Linux, Windows and macOS write them.
            ("pt_BR.UTF-8", "pt-BR"),
            ("pt-BR", "pt-BR"),
            ("pt-PT", "pt-BR"),
            ("en_US.UTF-8", "en"),
            ("en-GB", "en"),
            ("fr_CA@euro", "fr"),
            ("ru-RU", "ru"),
            ("tr", "tr"),
            ("hi-Deva-IN", "hi"),
            ("de-DE", "en"),
            ("C", "en"),
            ("", "en"),
        ] {
            assert_eq!(first(&[system]), language, "{system}");
        }
        assert_eq!(first(&["de-DE", "fr-FR", "en-US"]), "fr", "the next one that the person reads");
        assert_eq!(first(&["en-US", "pt-BR"]), "en");
        assert_eq!(first(&[]), "en");
    }

    /// Every text of a file, in English order of the keys. Anything but texts is an error.
    fn texts(json: &str) -> Result<BTreeMap<String, String>, String> {
        fn walk(node: &Value, path: &str, out: &mut BTreeMap<String, String>) -> Result<(), String> {
            match node {
                Value::Object(map) => map.iter().try_for_each(|(k, v)| {
                    walk(v, &if path.is_empty() { k.clone() } else { format!("{path}.{k}") }, out)
                }),
                Value::String(text) => {
                    out.insert(path.to_string(), text.clone());
                    Ok(())
                }
                other => Err(format!("{path} is not a text: {other}")),
            }
        }
        let mut out = BTreeMap::new();
        walk(&serde_json::from_str(json).map_err(|e| e.to_string())?, "", &mut out)?;
        Ok(out)
    }

    /// `{name}` and `%s` in a text, sorted.
    fn placeholders(text: &str) -> Vec<&str> {
        let mut found: Vec<&str> = text
            .match_indices('{')
            .filter_map(|(at, _)| text.get(at..=at + text.get(at..)?.find('}')?))
            .chain(text.matches("%s"))
            .collect();
        found.sort_unstable();
        found
    }

    /// What is wrong with a translation; empty when it matches English.
    fn problems(english: &str, translation: &str) -> Vec<String> {
        let (en, other) = match (texts(english), texts(translation)) {
            (Ok(en), Ok(other)) => (en, other),
            (en, other) => return en.err().into_iter().chain(other.err()).collect(),
        };
        let mut found: Vec<String> = other.keys().filter(|k| !en.contains_key(*k)).map(|k| format!("extra: {k}")).collect();
        for (key, text) in &en {
            match other.get(key) {
                None => found.push(format!("missing: {key}")),
                Some(t) if t.trim().is_empty() => found.push(format!("empty: {key}")),
                Some(t) if placeholders(t) != placeholders(text) => found.push(format!("placeholders: {key}: {t}")),
                Some(_) => {}
            }
        }
        found
    }

    #[test]
    fn english_locale_parses_and_resolves_keys() {
        assert!(locale("en").is_object());
        assert_eq!(t("en", "contextMenu.closeTab"), "Close tab");
        assert_eq!(t("en", "missing.key"), "missing.key");
        assert_eq!(t("ru", "missing.key"), "missing.key");
        assert_eq!(t("ru", "settings"), "settings", "a group is not a text");
    }

    #[test]
    fn every_language_resolves_its_own_texts() {
        for (code, name, close) in [
            ("pt-BR", "Português (Brasil)", "Fechar aba"),
            ("fr", "Français", "Fermer l’onglet"),
            ("ru", "Русский", "Закрыть вкладку"),
            ("tr", "Türkçe", "Sekmeyi kapat"),
            ("hi", "हिन्दी", "टैब बंद करें"),
        ] {
            assert_eq!(normalize_language(&code.to_lowercase()), code);
            assert_eq!(language_name(code), name);
            assert_eq!(t(code, "contextMenu.closeTab"), close);
        }
    }

    /// Every file of the folder, so a new language can't be left out of the list or of this test.
    #[test]
    fn every_locale_file_matches_english() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/locales");
        let read = |code: &str| std::fs::read_to_string(folder.join(format!("{code}.json"))).unwrap();
        let mut files: Vec<String> = std::fs::read_dir(&folder)
            .unwrap()
            .filter_map(|f| f.unwrap().file_name().into_string().unwrap().strip_suffix(".json").map(str::to_string))
            .collect();
        files.sort();
        let mut listed: Vec<&str> = available_languages().into_iter().map(|(code, _)| code).collect();
        listed.sort_unstable();
        assert_eq!(files, listed, "LOCALES and ui/locales have the same languages");
        let english = read("en");
        assert!(texts(&english).unwrap().len() > 1_100);
        for code in &files {
            assert_eq!(problems(&english, &read(code)), Vec::<String>::new(), "{code}.json");
        }
    }

    /// French uses the text for one also for zero, so a written "1" would say one where there is none.
    #[test]
    fn the_text_for_one_carries_the_number() {
        for (code, _) in available_languages() {
            let texts = texts(&locale(code).to_string()).unwrap();
            let ones: Vec<_> = texts.iter().filter(|(k, _)| k.ends_with("One")).collect();
            assert!(ones.len() >= 4, "{code}");
            for (key, text) in ones {
                let other = format!("{}Other", key.trim_end_matches("One"));
                assert!(texts.contains_key(&other), "{code}: {other}");
                assert_eq!(placeholders(text), placeholders(&texts[&other]), "{code}: {key}");
                assert!(text.contains("{count}"), "{code}: {key}");
            }
        }
    }

    #[test]
    fn the_check_of_the_translations_finds_each_kind_of_mistake() {
        let en = r#"{"a":{"b":"{n} of {total}","c":"Put %s here"},"d":"Text"}"#;
        assert!(problems(en, r#"{"a":{"b":"{total}: {n}","c":"%s aqui"},"d":"Texto"}"#).is_empty(), "another order is fine");
        assert_eq!(problems(en, r#"{"a":{"b":"{n}","c":"x"},"d":" ","e":"y"}"#), [
            "extra: e",
            "placeholders: a.b: {n}",
            "placeholders: a.c: x",
            "empty: d"
        ]);
        assert_eq!(problems(en, r#"{"a":{"b":"{n} {total}","c":"%s"}}"#), ["missing: d"]);
        assert_eq!(problems(en, r#"{"d":1}"#).len(), 1, "only texts");
        assert_eq!(problems(en, "{").len(), 1, "not JSON");
    }

    #[test]
    fn only_the_language_in_use_stays_in_memory() {
        // Other tests may ask for a language at the same time, so compare what was dropped.
        let french = Arc::downgrade(&locale("fr"));
        for _ in 0..1000 {
            locale("ru");
            if french.upgrade().is_none() {
                return;
            }
            // One that holds it needs some milliseconds, and a hundred rounds without a break took less.
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("the previous language is still there");
    }

    #[test]
    fn unknown_language_falls_back_to_english() {
        assert_eq!(t("xx", "contextMenu.closeTab"), "Close tab");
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
            assert!(!script(code).contains("{app}") && !script(code).contains("{ctrl}"));
        }
    }

    #[test]
    fn chrome_i18n_script_is_partitioned_and_compact() {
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
