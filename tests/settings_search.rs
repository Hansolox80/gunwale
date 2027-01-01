//! The search of the Settings page, run by WebKit's script engine with the real texts of
//! every language. The script is the same on every system.
#![cfg(target_os = "linux")]

use gunwale::i18n;
use javascriptcore::{Context, ContextExt, ExceptionExt};

/// Runs `code` with `T` (the texts of `lang`) and `row(section, group, label, more…)`, which
/// makes an entry from locale keys the way the page does.
fn eval(lang: &str, code: &str) -> String {
    let context = Context::new();
    let setup = format!(
        r#"
        var window = this;
        var T = {};
        function t(key) {{ return key.split(".").reduce(function (o, k) {{ return o[k]; }}, T); }}
        "#,
        i18n::locale(lang)
    );
    let helpers = r#"
        var S = window.MBSettingsSearch, n = 0;
        function row(section, group, label) {
            var more = Array.prototype.slice.call(arguments, 3).map(t).join(" ");
            return {
                section: section, place: n++, title: t(label), heading: S.normalize(t(label)), text: S.normalize(more),
                group: S.normalize(t(group)), name: S.normalize(t("settings.nav." + section)),
            };
        }
        var P = "settings.privacy.", A = "settings.appearance.", M = "settings.performance.";
        var rows = [
            row("appearance", A + "theme", A + "colorMode", A + "colorDark", A + "colorLight", A + "colorSystem"),
            row("appearance", A + "interfaceGroup", A + "language", A + "languageHint"),
            row("performance", M + "memorySaver", M + "memorySaverToggle"),
            row("performance", M + "graphicsGroup", M + "hardware", M + "hardwareHint"),
            row("performance", M + "graphicsGroup", M + "captureVideos", M + "captureVideosHint"),
            row("privacy", P + "networkGroup", P + "httpsOnly", P + "httpsOnlyHint"),
            row("privacy", P + "networkGroup", P + "blockThirdPartyCookies", P + "blockThirdPartyCookiesHint"),
            row("privacy", P + "data", P + "clearWhat", P + "clearHistory", P + "clearCookies"),
            row("downloads", "settings.downloads.speedGroup", "settings.downloads.accelTitle", "settings.downloads.accelHint"),
        ];
        function titles(query) { return S.find(rows, query).map(function (e) { return e.title; }).join("|"); }
    "#;
    for (name, code) in [("setup", &*setup), ("search", include_str!("../ui/pages/settings_search.js")), ("helpers", helpers)] {
        let _ = context.evaluate_with_source_uri(code, name, 1);
        if let Some(e) = context.exception() {
            panic!("{name}:{}: {}", e.line_number(), e.message().unwrap_or_default());
        }
    }
    let value = context.evaluate(code);
    if let Some(e) = context.exception() {
        panic!("{}: {code}", e.message().unwrap_or_default());
    }
    value.map(|v| v.to_string()).unwrap_or_default()
}

fn title(lang: &str, key: &str) -> String {
    i18n::t(lang, key)
}

#[test]
fn accents_case_and_spaces_make_no_difference() {
    for (text, same) in [
        ("  Économie   D’ÉNERGIE ", "economie d'energie"),
        ("Configurações", "configuracoes"),
        ("Œuvre", "oeuvre"),
        ("Чёрная ТЁМНАЯ", "черная темная"),
        ("20\u{a0}%", "20 %"),
        ("Işık IŞIK İZLEYİCİ ağ", "isik isik izleyici ag"),
        // The signs of the vowels are part of the word.
        ("कुकी  और इतिहास", "कुकी और इतिहास"),
    ] {
        assert_eq!(eval("en", &format!("S.normalize({})", serde_json::json!(text))), same);
    }
    // "й" is a letter, not an "и" with an accent, also when typed as two characters.
    assert_eq!(eval("en", r#"S.normalize("СВОЙ") === "свой" && S.normalize("свои\u0306") === "свой""#), "true");
}

#[test]
fn each_language_finds_its_words() {
    for (lang, query, key) in [
        ("en", "hardw", "settings.performance.hardware"),
        ("pt-BR", "aceleracao", "settings.performance.hardware"),
        ("pt-BR", "GRAVAÇÕES", "settings.performance.captureVideos"),
        ("fr", "acceleration materielle", "settings.performance.hardware"),
        ("fr", "ACCÉLÉRATION", "settings.performance.hardware"),
        ("ru", "ускорение", "settings.performance.hardware"),
        ("ru", "УСКОРЕНИЕ", "settings.performance.hardware"),
        ("ru", "зашифрованные", "settings.privacy.httpsOnly"),
        ("ru", "темный", "settings.appearance.colorMode"),
        ("ru", "тёмный", "settings.appearance.colorMode"),
        ("tr", "donanım", "settings.performance.hardware"),
        ("tr", "DONANİM", "settings.performance.hardware"),
        ("tr", "donanim", "settings.performance.hardware"),
        ("hi", "हार्डवेयर", "settings.performance.hardware"),
    ] {
        let found = eval(lang, &format!("titles({})", serde_json::json!(query)));
        assert_eq!(found.split('|').next(), Some(&*title(lang, key)), "{lang}: {query}: {found}");
    }
}

#[test]
fn hints_options_and_groups_count_but_after_the_names() {
    // "cookies" is in the name of one row and only in an option of the other.
    let found = eval("en", r#"titles("cookies")"#);
    assert_eq!(found, "Block third-party cookies|What to clear");
    assert_eq!(eval("en", r#"titles("discord")"#), "Show videos in screen recordings", "words of the hint");
    assert_eq!(eval("en", r#"titles("dark")"#), "Mode", "names of options");
    // A second word can come from the group or the section.
    assert_eq!(eval("en", r#"titles("graphics discord")"#), "Show videos in screen recordings");
    assert_eq!(eval("en", r#"titles("privacy cookies")"#), "Block third-party cookies|What to clear");
    // The group alone doesn't bring all its rows: here only the one whose hint has the word.
    assert_eq!(eval("en", r#"titles("graphics")"#), "Hardware acceleration");
}

#[test]
fn nothing_found_and_nothing_typed_are_empty() {
    for query in ["", "   ", "zzzz", "cookies zzzz", ".*", "[a"] {
        assert_eq!(eval("en", &format!("titles({})", serde_json::json!(query))), "", "{query:?}");
    }
}

/// The rows of the page as they are, one for each tag with a label, and one for each section.
fn real_rows() -> String {
    let html = include_str!("../ui/pages/settings.html");
    let value = |tag: &str, name: &str| {
        let from = tag.find(&format!(" {name}=\""))? + name.len() + 3;
        Some(tag[from..].split('"').next()?.to_string())
    };
    let (mut section, mut group, mut rows) = (String::new(), String::new(), Vec::new());
    for tag in html.split('<').filter_map(|part| part.split('>').next()) {
        if tag.starts_with("section ") {
            section = value(tag, "id").unwrap_or_default();
            group.clear();
        }
        group = value(tag, "data-title").unwrap_or(group);
        let label = value(tag, "data-label").or_else(|| value(tag, "data-i18n").filter(|_| tag.starts_with("h2 ")));
        let more = [value(tag, "data-hint"), value(tag, "data-search")].into_iter().flatten();
        let more: Vec<String> = more.flat_map(|keys| keys.split(' ').map(str::to_string).collect::<Vec<_>>()).collect();
        match (label, rows.last_mut()) {
            (Some(label), _) => rows.push((section.clone(), group.clone(), label, more)),
            // Words of a section stand in the line under its title.
            (None, Some((_, _, label, words))) if tag.starts_with("p ") && label.starts_with("settings.nav.") => words.extend(more),
            _ => {}
        }
    }
    assert!(rows.len() > 100, "{}", rows.len());
    let rows: Vec<String> = rows
        .iter()
        .map(|(section, group, label, more)| {
            let texts: Vec<String> = more.iter().map(|key| format!("t({key:?})")).collect();
            let group = if group.is_empty() { "\"\"".to_string() } else { format!("t({group:?})") };
            format!(
                "{{section: {section:?}, place: 0, title: {label:?}, heading: S.normalize(t({label:?})), \
                 text: S.normalize([{}].join(\" \")), group: S.normalize({group}), name: \"\"}}",
                texts.join(", ")
            )
        })
        .collect();
    format!("rows = [{}]; ", rows.join(","))
}

/// What people type who don't know our names: somebody looked for SmartScreen in the settings of
/// Windows.
#[test]
fn the_words_that_people_know_find_the_row() {
    let rows = real_rows();
    let (safety, ads) = ("settings.privacy.smartScreen", "settings.privacy.adBlockerToggle");
    let extensions = "settings.nav.extensions";
    let (scripts, memory) = ("settings.nav.scripts", "settings.performance.memorySaverToggle");
    for (lang, query, first) in [
        ("en", "smartscreen", safety),
        ("en", "antivirus", safety),
        ("en", "blocked download", safety),
        ("en", "exe", safety),
        ("pt-BR", "smartscreen", safety),
        ("pt-BR", "antivirus", safety),
        ("pt-BR", "arquivo bloqueado", safety),
        ("fr", "fichier bloqué", safety),
        ("ru", "вирус", safety),
        ("en", "adblock", ads),
        ("en", "youtube ads", "settings.adblock.blockAds"),
        ("pt-BR", "anúncios youtube", "settings.adblock.blockAds"),
        ("pt-BR", "propaganda", ads),
        ("fr", "pub youtube", "settings.adblock.blockAds"),
        ("ru", "адблок", ads),
        ("en", "tampermonkey", scripts),
        ("pt-BR", "extensão", extensions),
        ("en", "addon", extensions),
        ("ru", "плагин", extensions),
        ("en", "touch id", "settings.autofill.passkeys"),
        ("pt-BR", "passkey", "settings.autofill.passkeys"),
        ("en", "ram", memory),
        // Not "enquadramento".
        ("pt-BR", "ram", memory),
        ("fr", "ram", memory),
        ("ru", "озу", memory),
        ("en", "donate", "settings.support.free"),
        ("pt-BR", "doar", "settings.support.free"),
        ("fr", "soutenir", "settings.support.free"),
        ("ru", "донат", "settings.support.free"),
        ("pt-BR", "patreon", "settings.support.free"),
        ("tr", "virüs", safety),
        ("tr", "reklam engelleyici", ads),
        // Turkish adds its endings to the word, so both rows start with it: the switch comes first.
        ("tr", "youtube reklam", ads),
        ("tr", "eklenti", extensions),
        ("tr", "ram", memory),
        ("hi", "वायरस", safety),
        ("hi", "विज्ञापन ब्लॉकर", ads),
        ("hi", "youtube विज्ञापन", ads),
        ("hi", "एक्सटेंशन", extensions),
        ("hi", "रैम", memory),
    ] {
        let found = eval(lang, &format!("{rows} titles({})", serde_json::json!(query)));
        assert_eq!(found.split('|').next(), Some(first), "{lang}: {query}: {found}");
    }
    let found = eval("en", &format!("{rows} titles(\"download\")"));
    assert!(found.split('|').any(|title| title == safety), "{found}");
}
