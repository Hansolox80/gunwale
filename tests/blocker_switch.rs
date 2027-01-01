//! The two switches of the shield, "every site" and "this site", are one setting and one list.
//! Neither may forget the other.

use gunwale::adblock::{AdBlocker, ResourceType};
use gunwale::config::{Config, load_config, save_json};

/// The blocker as a start would make it from the settings.
fn blocker(config: &Config) -> AdBlocker {
    let blocker = AdBlocker::new(config.adblock.enabled, &config.privacy.paused_sites);
    blocker.configure(&config.adblock, &config.privacy.paused_sites);
    blocker
}

/// Whether the blocker acts on a page of each of the two sites.
fn acts(blocker: &AdBlocker) -> [bool; 2] {
    ["https://paused.test/a", "https://other.test/a"].map(|page| !blocker.is_inactive_on(page))
}

#[test]
fn the_switch_for_every_site_and_the_pause_of_one_live_side_by_side() {
    let file = std::env::temp_dir().join(format!("blocker-switch-{}.json", std::process::id()));
    let mut config = Config::default();
    assert!(config.adblock.enabled, "a new profile blocks");

    let mut exception = config.privacy.exception_for("paused.test");
    exception.pause_adblock = true;
    config.privacy.set_site_exception("paused.test", exception);
    assert_eq!(acts(&blocker(&config)), [false, true]);

    // Off for every site, and read back as the next start does.
    config.adblock.enabled = false;
    config.sanitize();
    save_json(&file, &config).expect("a file in the temporary folder");
    let mut config = load_config(&file);
    assert!(!config.adblock.enabled, "it stays off");
    let off = blocker(&config);
    assert_eq!(acts(&off), [false, false]);
    assert!(off.native_filter().is_none(), "WebKit gets no list");
    off.load();
    assert!(!off.check("https://ads.test/ad.js", "https://other.test/a", ResourceType::Script));
    assert!(off.unused_since().is_none() && !off.is_ready(), "and no rules are read into memory");

    // On again: the site that was paused still is.
    config.adblock.enabled = true;
    config.sanitize();
    save_json(&file, &config).expect("the same file");
    let config = load_config(&file);
    let _ = std::fs::remove_file(&file);
    assert!(config.privacy.exception_for("paused.test").pause_adblock);
    assert_eq!(acts(&blocker(&config)), [false, true]);
}
