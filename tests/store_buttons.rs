//! The buttons of the two stores of extensions in Settings.

use gunwale::ipc::{self, Capability};

const SETTINGS: &str = include_str!("../ui/pages/settings.js");

/// The messages that the top bar and the New Tab page send for a link. No other page may send them, so
/// a button that used the helper there did nothing at all, without a word.
#[test]
fn settings_asks_for_no_link_as_the_top_bar_does() {
    for cmd in [r#"{"cmd":"navigate","input":"https://a.example/"}"#, r#"{"cmd":"openLink","url":"https://a.example/"}"#] {
        assert!(ipc::authorize(Capability::Settings, cmd, None).is_err(), "{cmd}");
    }
    assert!(!SETTINGS.contains("openLink"), "Settings must not use the helper of the top bar for links");
}

/// Each button sends a command of Settings, and that command is allowed there.
#[test]
fn each_button_of_a_store_sends_what_settings_may_send() {
    for (button, act) in [("chrome-store", "chromeStore"), ("edge-store", "edgeStore")] {
        let line = SETTINGS.lines().find(|line| line.contains(&format!("onClick(\"{button}\""))).unwrap_or_default();
        assert!(line.contains(&format!("act(\"{act}\")")), "{button}: {line}");
        let message = format!(r#"{{"cmd":"extension","act":"{act}","id":"","mark":""}}"#);
        assert!(ipc::authorize(Capability::Settings, &message, None).is_ok(), "{message}");
    }
}
