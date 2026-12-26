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
        let mut before = "";
        for quoted in text.split(['"', '\'', '`']) {
            // One name, several (`data-search`) or values with their texts (`data-options`).
            let words: Vec<&str> = quoted.split_whitespace().map(|word| word.split_once('=').map_or(word, |(_, name)| name)).collect();
            let plain = |word: &&str| word.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
            if words.iter().all(plain) {
                for word in words.into_iter().filter(|word| looks_like_a_name(word)) {
                    if !texts.contains(word.split('.').next().unwrap_or_default()) {
                        continue;
                    }
                    seen += 1;
                    let known = if before.ends_with("plural(") {
                        ["One", "Other"].iter().all(|form| texts.contains(&format!("{word}{form}")))
                    } else {
                        // The rest of a name can come when it runs: `"pages." + name`.
                        settings.contains(word) || texts.range(word.to_owned()..).next().is_some_and(|name| name.starts_with(word))
                    };
                    let is_file = [".rs", ".html", ".csv", ".exe", ".com", ".invalid", ".webview"].iter().any(|end| word.ends_with(end));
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
