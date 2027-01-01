//! The customization in one file: what the first sections of Settings change, and nothing else.
//! Passwords, cookies, history, privacy choices and scripts never get in, so a person can also hand
//! the file to somebody else.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value, json};

use crate::config::{CONFIG_VERSION, Config, NtpBackgroundMode, migrate, read_over};
use crate::navigation::without_credentials;

/// The members of [`Config`] that are in the file.
const PARTS: [&str; 7] = ["appearance", "defaultZoom", "newTab", "quickLinks", "tabs", "search", "shortcuts"];
/// The picture of the New Tab page, as a `data:` address.
const PICTURE: &str = "newTabPicture";

/// The file as text. `picture` (JPEG) only goes in while the New Tab page shows it.
pub fn write(config: &Config, picture: Option<&[u8]>) -> serde_json::Result<String> {
    let mut shared = config.clone();
    let address = |url: &mut String| *url = without_credentials(url).into_owned();
    shared.quick_links.iter_mut().for_each(|link| address(&mut link.url));
    shared.search.engines.iter_mut().for_each(|engine| address(&mut engine.url));
    address(&mut shared.search.custom_url);
    address(&mut shared.new_tab.custom_url);

    let mut all = serde_json::to_value(&shared)?;
    let mut file = json!({ "kind": "customization", "version": CONFIG_VERSION });
    for part in PARTS {
        file[part] = all[part].take();
    }
    if let Some(new_tab) = file["newTab"].as_object_mut() {
        new_tab.remove("hasWallpaper");
    }
    if let Some(picture) = picture.filter(|_| config.new_tab.background_mode == NtpBackgroundMode::Image) {
        file[PICTURE] = format!("data:image/jpeg;base64,{}", BASE64.encode(picture)).into();
    }
    serde_json::to_string_pretty(&file)
}

/// What a file brings.
#[derive(Debug, PartialEq)]
pub struct Found {
    /// The settings of now, with the customization of the file in its place.
    pub config: Config,
    pub picture: Option<String>,
}

/// `None` when there is no customization in the file. A backup of all the settings has one too.
/// What the file doesn't say stays as it is `now`.
pub fn read(text: &str, now: &Config) -> Option<Found> {
    let mut file: Value = serde_json::from_str(text).ok()?;
    if let Some(all) = file.get_mut("config") {
        file = all.take();
    }
    if !file.is_object() {
        return None;
    }
    migrate(&mut file);
    let mut now = now.clone();
    if file.get("shortcuts").is_some_and(Value::is_object) {
        // Together with the ones of the file, two commands could have the same keys.
        now.shortcuts.clear();
    }
    let mut settings = serde_json::to_value(&now).ok()?;
    let mut found = false;
    for part in PARTS {
        if let Some(new) = file.get_mut(part) {
            found |= lay_over(&mut settings[part], new.take());
        }
    }
    let picture = file.get(PICTURE).and_then(Value::as_str).map(str::to_string);
    found.then(|| Found { config: read_over(&now, settings), picture })
}

/// Put what `new` has over `old`, name by name. Something of another kind is left out.
fn lay_over(old: &mut Value, new: Value) -> bool {
    match (old, new) {
        (Value::Object(old), Value::Object(new)) => {
            for (name, value) in new {
                match old.get_mut(&name) {
                    Some(old) => drop(lay_over(old, value)),
                    // One that is only written when it has a value, or of a newer version.
                    None => drop(old.insert(name, value)),
                }
            }
            true
        }
        (old, new) => {
            let same = std::mem::discriminant(old) == std::mem::discriminant(&new);
            if same {
                *old = new;
            }
            same
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::config::{Density, KeywordEngine, LayoutMode, QuickLink, StartupBehavior, TabDoubleClick, Theme};
    use crate::navigation::SearchEngine;
    use crate::ship_icon::ShipIcon;

    /// Something chosen in every section.
    fn chosen() -> Config {
        let mut c = Config::default();
        c.appearance.theme = Theme::NordDark;
        c.appearance.layout = LayoutMode::SidebarLeft;
        c.appearance.density = Density::Compact;
        c.appearance.icon = ShipIcon::Forest;
        c.appearance.toolbar_buttons.stats = !c.appearance.toolbar_buttons.stats;
        c.default_zoom = 120;
        c.new_tab.show_clock = true;
        c.new_tab.greeting_text = "Rafa".into();
        c.new_tab.background_mode = NtpBackgroundMode::Image;
        c.quick_links = vec![QuickLink { title: "A".into(), url: "https://a.test/".into(), color: None }];
        c.tabs.double_click = TabDoubleClick::Duplicate;
        let own = |name: &str, keyword: &str, url: &str| KeywordEngine { name: name.into(), keyword: keyword.into(), url: url.into() };
        c.search.engines = vec![own("Mine", "m", "https://m.test/?q=%s")];
        c.search.engine = SearchEngine::Custom;
        c.search.custom_url = "https://m.test/?q=%s".into();
        c.shortcuts.insert("new-tab".into(), "Mod+Shift+Y".into());
        c.sanitize();
        c
    }

    #[test]
    fn an_icon_that_nobody_knows_here_is_the_classic_one() {
        let file = write(&chosen(), None).unwrap();
        assert!(file.contains(r#""icon": "forest""#));
        for icon in [r#""icon": "of a newer version""#, r#""icon": 7"#] {
            let found = read(&file.replace(r#""icon": "forest""#, icon), &Config::default()).unwrap();
            assert_eq!(found.config.appearance.icon, ShipIcon::Classic, "{icon}");
            assert_eq!(found.config.appearance.density, Density::Compact, "the rest comes in");
        }
        let mut config = chosen();
        config.reset_appearance();
        assert_eq!(config.appearance.icon, ShipIcon::Classic);
    }

    fn parts(config: &Config) -> Vec<Value> {
        let all = serde_json::to_value(config).unwrap();
        PARTS.iter().map(|part| all[part].clone()).collect()
    }

    #[test]
    fn every_setting_is_either_customization_or_stays_here() {
        let stay = [
            "version", "language", "homePage", "onboardingCompleted", "startupBehavior", "startupPages", "startWithOs",
            "performance", "privacy", "adblock", "autofill", "downloads", "updates", "timeMachine", "siteDatabases",
            "darkSites",
        ];
        let all = serde_json::to_value(Config::default()).unwrap();
        let known: BTreeSet<&str> = PARTS.into_iter().chain(stay).collect();
        let real: BTreeSet<&str> = all.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(real, known, "a new setting: does it belong in the file that people share?");

        let file: Value = serde_json::from_str(&write(&chosen(), Some(b"picture")).unwrap()).unwrap();
        let names: BTreeSet<&str> = file.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(names, PARTS.into_iter().chain(["kind", "version", PICTURE]).collect());
    }

    #[test]
    fn another_profile_gets_the_customization_and_keeps_the_rest() {
        let chosen = chosen();
        let text = write(&chosen, Some(b"picture")).unwrap();
        let mut other = Config { language: "fr".into(), startup_behavior: StartupBehavior::NewTab, ..Default::default() };
        other.privacy.https_only = true;
        other.shortcuts.insert("close-tab".into(), String::new());
        other.sanitize();
        let found = read(&text, &other).unwrap();
        assert_eq!(parts(&found.config), parts(&chosen));
        assert_eq!(found.picture.as_deref(), Some("data:image/jpeg;base64,cGljdHVyZQ=="));
        let mut back = found.config;
        (back.appearance, back.default_zoom, back.new_tab) = (other.appearance.clone(), other.default_zoom, other.new_tab.clone());
        (back.quick_links, back.tabs) = (other.quick_links.clone(), other.tabs.clone());
        (back.search, back.shortcuts) = (other.search.clone(), other.shortcuts.clone());
        assert_eq!(back, other, "language, start, privacy and the others stay");
    }

    #[test]
    fn a_file_may_have_only_a_part_or_everything() {
        let now = chosen();
        let found = read(r#"{"appearance":{"theme":"oled-black","unheardOf":1}}"#, &now).unwrap().config;
        let mut only_the_theme = now.clone();
        only_the_theme.appearance.theme = Theme::OledBlack;
        assert_eq!(found, only_the_theme);
        // Of a newer version, with things that this one doesn't have.
        let newer = json!({
            "version": 9,
            "appearance": { "theme": "aurora", "density": "spacious" },
            "quickLinks": [{ "title": "B", "url": "https://b.test/" }, { "title": "C", "url": 5 }],
            "shortcuts": { "close-tab": "Mod+Shift+K" },
        });
        let found = read(&newer.to_string(), &now).unwrap().config;
        assert_eq!((found.appearance.theme, found.appearance.density), (now.appearance.theme, Density::Spacious));
        assert_eq!(found.quick_links.iter().map(|l| &*l.title).collect::<Vec<_>>(), ["B"]);
        assert_eq!(found.shortcuts.into_iter().collect::<Vec<_>>(), [("close-tab".into(), "Mod+Shift+K".into())]);

        // A backup of all the settings: only its customization is taken.
        let mut all = Config { language: "ru".into(), ..Default::default() };
        all.appearance.theme = Theme::Dracula;
        let backup = json!({ "formatVersion": 1, "config": all, "userscripts": [] }).to_string();
        let found = read(&backup, &now).unwrap().config;
        assert_eq!((found.appearance.theme, found.language.as_str()), (Theme::Dracula, "en"));
        assert!(found.shortcuts.is_empty());
    }

    #[test]
    fn a_file_with_something_else_changes_nothing() {
        let now = chosen();
        for text in ["", "null", "[]", "{}", "7", r#"{"kind":"customization"}"#, r#"{"config":[]}"#, r#"{"roots":{}}"#] {
            assert_eq!(read(text, &now), None, "{text}");
        }
        for text in [r#"{"appearance":5,"shortcuts":[],"search":null}"#, r#"{"quickLinks":{}}"#] {
            assert_eq!(read(text, &now), None, "{text}");
        }
        let odd = r#"{"appearance":{"theme":["x"],"toolbarButtons":true},"defaultZoom":"big","tabs":{}}"#;
        assert_eq!(read(odd, &now).unwrap().config, now);
    }

    #[test]
    fn no_password_leaves_in_an_address() {
        let mut c = chosen();
        c.quick_links[0].url = "https://me:secret@a.test/".into();
        c.new_tab.custom_url = "https://me:secret@b.test/".into();
        c.search.engines[0].url = "https://me:secret@c.test/?q=%s".into();
        c.search.custom_url = c.search.engines[0].url.clone();
        let text = write(&c, None).unwrap();
        assert!(!text.contains("secret") && !text.contains("me:"), "{text}");
        assert!(text.contains("https://c.test/?q=%s"), "{text}");
    }

    #[test]
    fn the_picture_goes_along_while_it_shows() {
        let mut c = chosen();
        assert!(write(&c, Some(b"x")).unwrap().contains(PICTURE));
        c.new_tab.background_mode = NtpBackgroundMode::Pattern;
        assert!(!write(&c, Some(b"x")).unwrap().contains(PICTURE));
    }
}
