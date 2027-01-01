//! The Time Machine: pages and sessions as they were, kept on this computer only.
//!
//! * `capture.js` reads the page that is open, once and without touching it;
//! * [`page`] writes it again without scripts and without the internet ([`css`], [`images`],
//!   [`address`]), and takes its text, links and pictures out of it;
//! * [`store`] keeps every part once, under the hash of its content;
//! * [`library`] is the thread that does all of that; [`diff`] and [`report`] compare.
//!
//! What starts a snapshot, and what the person sees, is in `app/timemachine.rs`.

pub mod address;
pub mod ask;
pub mod css;
pub mod diff;
pub mod files;
pub mod images;
pub mod library;
pub mod page;
pub mod report;
pub mod store;

use serde::{Deserialize, Serialize};

/// Reads a page (see `platform::read_page`).
pub const CAPTURE: &str = include_str!("capture.js");

/// When pages are saved without being asked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum CaptureMode {
    /// Pages that someone stays on, when they changed.
    #[default]
    Smart,
    /// Only the domains with a star.
    Watched,
    /// Only with the button.
    Manual,
}

/// Domains whose pages are mostly private letters or money. The person can take them off the list.
const PRIVATE_DOMAINS: &[&str] = &[
    "mail.google.com", "messages.google.com", "outlook.live.com", "outlook.office.com", "mail.yahoo.com", "mail.proton.me",
    "web.whatsapp.com", "web.telegram.org", "paypal.com",
];
const MOST_DOMAINS: usize = 500;
/// Megabytes that the file may take.
pub const LIMITS: [u32; 5] = [100, 250, 500, 1024, 2048];
/// Minutes between two looks at the same page.
pub const COOLDOWNS: [u32; 5] = [15, 60, 180, 720, 1440];
/// The same for a domain with a star: every visit counts, a reload in between doesn't.
const WATCHED_COOLDOWN: i64 = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TimeMachinePrefs {
    /// Off, nothing is saved: no page, no session, no look at a page, and nothing on a timer. What was
    /// saved before stays until the person deletes it. A field of its own and not a value of `mode`: an
    /// older version would take an unknown mode for `Smart`.
    pub enabled: bool,
    pub mode: CaptureMode,
    pub cooldown_minutes: u32,
    pub limit_mb: u32,
    /// Never saved, also not with the button.
    pub never: Vec<String>,
    /// With a star: saved whenever they changed.
    pub watched: Vec<String>,
    /// Save the open tabs now and then.
    pub sessions: bool,
}

impl Default for TimeMachinePrefs {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: CaptureMode::Smart,
            cooldown_minutes: 60,
            limit_mb: 250,
            never: PRIVATE_DOMAINS.iter().map(|d| (*d).to_string()).collect(),
            watched: Vec::new(),
            sessions: true,
        }
    }
}

impl TimeMachinePrefs {
    pub fn sanitize(&mut self) {
        let nearest = |value: u32, choices: &[u32]| choices.iter().copied().min_by_key(|c| c.abs_diff(value)).unwrap_or(value);
        self.cooldown_minutes = nearest(self.cooldown_minutes, &COOLDOWNS);
        self.limit_mb = nearest(self.limit_mb, &LIMITS);
        for list in [&mut self.never, &mut self.watched] {
            let mut seen = std::collections::HashSet::new();
            *list = std::mem::take(list).iter().filter_map(|d| domain_from(d)).filter(|d| seen.insert(d.clone())).take(MOST_DOMAINS).collect();
        }
        // Both at once makes no sense, and the careful one counts.
        let never = &self.never;
        self.watched.retain(|d| !address::is_listed(d, never));
    }

    pub fn limit_bytes(&self) -> i64 {
        i64::from(self.limit_mb) * 1024 * 1024
    }

    /// Whether and how a page is saved by itself: what kind of snapshot it is, and how many seconds
    /// have to pass between two.
    pub fn automatic(&self, url: &str) -> Option<(store::Kind, i64)> {
        if !self.enabled || address::refusal(url, &self.never).is_some() {
            return None;
        }
        let watched = address::domain_of(url).is_some_and(|d| address::is_listed(&d, &self.watched));
        match self.mode {
            CaptureMode::Smart | CaptureMode::Watched if watched => Some((store::Kind::Watched, WATCHED_COOLDOWN)),
            CaptureMode::Smart => Some((store::Kind::Auto, i64::from(self.cooldown_minutes) * 60)),
            CaptureMode::Watched | CaptureMode::Manual => None,
        }
    }
}

/// The domain that someone typed or pasted: `https://www.example.org/x` is `example.org`.
pub fn domain_from(text: &str) -> Option<String> {
    let text = text.trim().trim_start_matches("*.").trim_end_matches('/');
    let url = if text.contains("://") { text.to_string() } else { format!("https://{text}") };
    address::domain_of(&url).filter(|d| d.len() <= 253 && !d.contains(char::is_whitespace))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_saved_until_somebody_turns_it_on() {
        let mut prefs = TimeMachinePrefs::default();
        assert!(!prefs.enabled, "a new profile");
        // Off beats every other choice, also a site with a star.
        prefs.watched = vec!["news.example".into()];
        for mode in [CaptureMode::Smart, CaptureMode::Watched, CaptureMode::Manual] {
            prefs.mode = mode;
            assert_eq!(prefs.automatic("https://news.example/"), None, "{mode:?}");
            assert_eq!(prefs.automatic("https://a.example/"), None, "{mode:?}");
        }
        prefs.mode = CaptureMode::Smart;
        prefs.enabled = true;
        assert!(prefs.automatic("https://a.example/").is_some());
    }

    #[test]
    fn whoever_had_it_before_keeps_the_choices_and_finds_it_off() {
        // As beta.8 wrote it: there was no switch, so nobody ever turned it on.
        let old = r#"{"mode":"watched","cooldownMinutes":180,"limitMb":500,"never":["bank.example"],"watched":["news.example"],"sessions":false}"#;
        let prefs: TimeMachinePrefs = serde_json::from_str(old).unwrap();
        assert!(!prefs.enabled);
        assert_eq!((prefs.mode, prefs.cooldown_minutes, prefs.limit_mb, prefs.sessions), (CaptureMode::Watched, 180, 500, false));
        assert_eq!((prefs.never, prefs.watched), (vec!["bank.example".to_string()], vec!["news.example".to_string()]));
    }

    #[test]
    fn the_switch_stays_through_a_save() {
        for enabled in [false, true] {
            let prefs = TimeMachinePrefs { enabled, ..Default::default() };
            let back: TimeMachinePrefs = serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
            assert_eq!(back, prefs);
        }
    }

    #[test]
    fn when_a_page_is_saved_by_itself() {
        let mut prefs = TimeMachinePrefs {
            enabled: true,
            watched: vec!["news.example".into()],
            never: vec!["bank.example".into()],
            ..Default::default()
        };
        let auto = |prefs: &TimeMachinePrefs, url| prefs.automatic(url);
        assert_eq!(auto(&prefs, "https://a.example/"), Some((store::Kind::Auto, 3600)));
        assert_eq!(auto(&prefs, "https://www.news.example/x"), Some((store::Kind::Watched, 60)));
        for never in ["https://my.bank.example/", "https://a.example/login", "about:blank", "file:///c:/x"] {
            assert_eq!(auto(&prefs, never), None, "{never}");
        }
        prefs.mode = CaptureMode::Watched;
        assert_eq!((auto(&prefs, "https://a.example/"), auto(&prefs, "https://news.example/").is_some()), (None, true));
        prefs.mode = CaptureMode::Manual;
        assert_eq!(auto(&prefs, "https://news.example/"), None);
    }

    #[test]
    fn preferences_are_repaired() {
        let mut prefs = TimeMachinePrefs {
            cooldown_minutes: 0,
            limit_mb: 9_999_999,
            never: ["https://www.Bank.example/x", " bank.example ", "", "no domain at all", "*.b.example"].map(String::from).to_vec(),
            watched: vec!["my.bank.example".into(), "c.example".into()],
            ..Default::default()
        };
        prefs.sanitize();
        assert_eq!((prefs.cooldown_minutes, prefs.limit_mb), (15, 2048));
        assert_eq!(prefs.never, ["bank.example", "b.example"]);
        assert_eq!(prefs.watched, ["c.example"]);
        let mut usual = TimeMachinePrefs::default();
        usual.sanitize();
        assert_eq!(usual, TimeMachinePrefs::default());
    }
}
