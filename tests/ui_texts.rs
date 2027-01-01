//! Every text that the screens and the program ask for by name exists. A missing one shows its name.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use gunwale::config::Config;
use gunwale::i18n;
use serde_json::Value;

fn files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap().map(Result::unwrap) {
        let path = entry.path();
        if path.is_dir() {
            files(&path, found);
        } else if path.extension().is_some_and(|e| e == "js" || e == "html" || e == "rs") {
            found.push(path);
        }
    }
}

/// The names of the texts in `tree`, or the paths of the settings.
fn names(tree: &Value, prefix: &str, out: &mut BTreeSet<String>) {
    for (key, value) in tree.as_object().into_iter().flatten() {
        let name = format!("{prefix}{key}");
        if value.is_object() {
            names(value, &format!("{name}."), out);
        }
        out.insert(name);
    }
}

/// `a.b` and `a.b.`, made of letters and digits.
fn looks_like_a_name(word: &str) -> bool {
    word.contains('.') && !word.starts_with('.') && word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
}

#[test]
fn every_text_that_is_asked_for_exists() {
    let (mut texts, mut settings) = (BTreeSet::new(), BTreeSet::new());
    names(&i18n::locale("en"), "", &mut texts);
    names(&serde_json::to_value(Config::default()).unwrap(), "", &mut settings);
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut sources = Vec::new();
    files(&root.join("ui"), &mut sources);
    files(&root.join("src"), &mut sources);

    let (mut seen, mut missing) = (0, Vec::new());
    for path in sources {
        let text = fs::read_to_string(&path).unwrap();
        // The Time Machine asks through `t(key)` and `many(key, n)`, which put this in front.
        let short = text.contains("MB.t(\"timeMachine.\" + key");
        let mut before = "";
        for quoted in text.split(['"', '\'', '`']) {
            let call = |name: &str| before.strip_suffix(name).is_some_and(|b| !b.ends_with(|c: char| c.is_alphanumeric() || c == '.'));
            if short && (call("t(") || call("many(")) {
                seen += 1;
                let word = format!("timeMachine.{quoted}");
                let known = if call("many(") {
                    ["One", "Other"].iter().all(|form| texts.contains(&format!("{word}{form}")))
                } else {
                    texts.range(word.clone()..).next().is_some_and(|name| *name == word || (word.ends_with('.') && name.starts_with(&word)))
                };
                if !known {
                    missing.push(format!("{}: {word}", path.strip_prefix(root).unwrap().display()));
                }
            }
            // One name, several (`data-search`) or values with their texts (`data-options`).
            let words: Vec<&str> = quoted.split_whitespace().map(|word| word.split_once('=').map_or(word, |(_, name)| name)).collect();
            let plain = |word: &&str| word.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
            if words.iter().all(plain) {
                for word in words.into_iter().filter(|word| looks_like_a_name(word)) {
                    if !texts.contains(word.split('.').next().unwrap_or_default()) {
                        continue;
                    }
                    seen += 1;
                    let known = if before.ends_with("plural(") && !word.ends_with('.') {
                        ["One", "Other"].iter().all(|form| texts.contains(&format!("{word}{form}")))
                    } else {
                        // The rest of a name can come when it runs: `"pages." + name`.
                        settings.contains(word) || texts.range(word.to_owned()..).next().is_some_and(|name| name.starts_with(word))
                    };
                    let is_file = [".rs", ".html", ".json", ".csv", ".exe", ".com", ".invalid", ".webview", ".lock", ".ini"].iter().any(|end| word.ends_with(end));
                    if !known && !is_file {
                        missing.push(format!("{}: {word}", path.strip_prefix(root).unwrap().display()));
                    }
                }
            }
            before = quoted;
        }
    }
    assert!(seen > 1_000, "{seen}");
    assert!(missing.is_empty(), "{missing:#?}");
}

/// The files of the packages have texts of their own, and a new language is easily forgotten there.
#[test]
fn the_packages_speak_each_language() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging");
    // On Windows Git may write its own line ends.
    let read = |file: &str| fs::read_to_string(folder.join(file)).unwrap().replace('\r', "");
    let (entry, start, app) = (read("linux/gunwale.desktop"), read("linux/AppRun"), read("macos/build_app.sh"));
    for (code, _) in i18n::available_languages() {
        assert!(app.contains(&format!("\nusage_texts {code} \"")), "{code}: build_app.sh");
        if code != i18n::DEFAULT_LANGUAGE {
            let short = code.split('-').next().unwrap_or(code);
            assert!(start.contains(&format!("\n  {short}*)\n")), "{code}: AppRun");
            assert!(entry.contains(&format!("\nComment[{}]=", code.replace('-', "_"))), "{code}: gunwale.desktop");
        }
    }
    // Each language of the start script has every text.
    let languages = i18n::available_languages().len();
    for text in ["title", "engine", "library", "with_command", "with_any", "missing", "old"] {
        assert_eq!(start.matches(&format!("\n    {text}=\"")).count(), languages, "{text}");
    }
}

/// #58: with the sidebar these could be chosen and did nothing. The styles say which choices leave a layout out.
#[test]
fn a_choice_that_a_layout_has_no_use_for_is_off_there() {
    let (page, styles) = (include_str!("../ui/pages/settings.html"), include_str!("../ui/chrome/styles.css"));
    let without_sidebar = r#":not([data-layout="sidebarLeft"]):not([data-layout="sidebarRight"])"#;
    for (choice, attribute, layouts) in [
        ("tabWidth", "data-tab-width", "standard|compact"),
        ("tabOverflow", "data-tab-overflow", "standard|compact"),
        ("omniboxStyle", "data-omnibox-style", "standard|sidebarLeft|sidebarRight"),
    ] {
        let row = page.lines().find(|line| line.contains(&format!("data-segmented=\"appearance.{choice}\""))).expect("its row");
        assert!(row.contains(&format!("data-requires=\"appearance.layout={layouts}\"")), "{choice}");
        assert!(row.contains("data-hint="), "{choice} says why");
        for rule in styles.lines().filter(|line| line.contains(attribute)) {
            let left_out = if layouts.contains("sidebar") {
                rule.contains(r#":not([data-layout="compact"])"#) || rule.contains(r#"[data-layout="sidebar"#)
            } else {
                rule.contains(without_sidebar)
            };
            assert!(left_out, "{choice} acts elsewhere too: {rule}");
        }
    }
    // This one has a form for each layout.
    for layout in ["standard", "compact", "sidebarLeft", "sidebarRight"] {
        assert!(styles.contains(&format!(r#"[data-layout="{layout}"][data-tab-style="attached"]"#)), "{layout}");
    }
}
