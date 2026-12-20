//! Memory Saver: decides which background tabs should be put to sleep.
//!
//! Sleeping a tab means the window layer drops its `WebView` (freeing the web
//! engine's memory for it) and keeps only its URL and title. The decision logic
//! lives here, free of any engine types, so it can be tested precisely.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::tabs::{Tab, TabId, TabState};

/// How often the event loop checks for tabs to put to sleep.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(30);

/// "Sleep inactive tabs after" choices shown in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SleepAfter {
    #[serde(rename = "5m")]
    Minutes5,
    #[serde(rename = "10m")]
    Minutes10,
    #[default]
    #[serde(rename = "15m")]
    Minutes15,
    #[serde(rename = "30m")]
    Minutes30,
    #[serde(rename = "1h")]
    Hour1,
    #[serde(rename = "never")]
    Never,
}

impl SleepAfter {
    pub fn duration(self) -> Option<Duration> {
        let minutes = match self {
            SleepAfter::Minutes5 => 5,
            SleepAfter::Minutes10 => 10,
            SleepAfter::Minutes15 => 15,
            SleepAfter::Minutes30 => 30,
            SleepAfter::Hour1 => 60,
            SleepAfter::Never => return None,
        };
        Some(Duration::from_secs(minutes * 60))
    }
}

/// The user's Memory Saver preferences.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepPolicy {
    pub enabled: bool,
    pub after: SleepAfter,
    pub keep_pinned_awake: bool,
}

impl SleepPolicy {
    /// A tab may sleep only if it is in the background, is not a pinned tab
    /// the user wants kept awake, and is not playing sound (music or video
    /// would stop).
    fn may_sleep(&self, tab: &Tab) -> bool {
        tab.state == TabState::Background && !(tab.pinned && self.keep_pinned_awake) && !tab.playing_audio
    }
}

/// Background tabs whose inactivity exceeded the configured limit.
pub fn tabs_due_for_sleep(tabs: &[Tab], policy: &SleepPolicy, now: Instant) -> Vec<TabId> {
    if !policy.enabled {
        return Vec::new();
    }
    let Some(limit) = policy.after.duration() else {
        return Vec::new();
    };
    tabs.iter()
        .filter(|t| policy.may_sleep(t))
        .filter(|t| now.saturating_duration_since(t.last_active_at) >= limit)
        .map(|t| t.id)
        .collect()
}

/// "Sleep Inactive Tabs Now": every background tab, regardless of time.
/// Works even when the automatic timer is off, since the user asked for it.
pub fn tabs_to_sleep_now(tabs: &[Tab], policy: &SleepPolicy) -> Vec<TabId> {
    tabs.iter().filter(|t| policy.may_sleep(t)).map(|t| t.id).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tabs::{Placement, TabManager};

    const MIN: Duration = Duration::from_secs(60);

    fn policy(after: SleepAfter) -> SleepPolicy {
        SleepPolicy { enabled: true, after, keep_pinned_awake: true }
    }

    /// Three tabs: `a` active, `b` and `c` in the background since `t0`.
    fn setup(t0: Instant) -> (TabManager, TabId, TabId, TabId) {
        let mut m = TabManager::new();
        let a = m.open("a", "a", Placement::End, false, false, t0);
        let b = m.open("b", "b", Placement::End, false, false, t0);
        let c = m.open("c", "c", Placement::End, false, false, t0);
        m.activate(a, t0);
        (m, a, b, c)
    }

    #[test]
    fn durations() {
        assert_eq!(SleepAfter::Minutes5.duration(), Some(5 * MIN));
        assert_eq!(SleepAfter::Hour1.duration(), Some(60 * MIN));
        assert_eq!(SleepAfter::Never.duration(), None);
    }

    #[test]
    fn nothing_sleeps_before_the_limit() {
        let t0 = Instant::now();
        let (m, ..) = setup(t0);
        assert!(tabs_due_for_sleep(m.tabs(), &policy(SleepAfter::Minutes5), t0 + 4 * MIN).is_empty());
    }

    #[test]
    fn background_tabs_sleep_after_the_limit_but_not_the_active_one() {
        let t0 = Instant::now();
        let (m, a, b, c) = setup(t0);
        let due = tabs_due_for_sleep(m.tabs(), &policy(SleepAfter::Minutes5), t0 + 5 * MIN);
        assert_eq!(due, vec![b, c]);
        assert!(!due.contains(&a));
    }

    #[test]
    fn last_activity_resets_the_clock() {
        let t0 = Instant::now();
        let (mut m, a, b, c) = setup(t0);
        m.activate(b, t0 + 4 * MIN);
        m.activate(a, t0 + 4 * MIN);
        let due = tabs_due_for_sleep(m.tabs(), &policy(SleepAfter::Minutes5), t0 + 6 * MIN);
        assert_eq!(due, vec![c]);
    }

    #[test]
    fn pinned_tabs_respect_keep_awake() {
        let t0 = Instant::now();
        let (mut m, _a, b, c) = setup(t0);
        m.set_pinned(b, true);
        let p = policy(SleepAfter::Minutes5);
        assert_eq!(tabs_due_for_sleep(m.tabs(), &p, t0 + 10 * MIN), vec![c]);
        let p = SleepPolicy { keep_pinned_awake: false, ..p };
        let mut due = tabs_due_for_sleep(m.tabs(), &p, t0 + 10 * MIN);
        due.sort();
        assert_eq!(due, vec![b, c]);
    }

    #[test]
    fn disabled_or_never_sleeps_nothing() {
        let t0 = Instant::now();
        let (m, ..) = setup(t0);
        let off = SleepPolicy { enabled: false, ..policy(SleepAfter::Minutes5) };
        assert!(tabs_due_for_sleep(m.tabs(), &off, t0 + 600 * MIN).is_empty());
        assert!(tabs_due_for_sleep(m.tabs(), &policy(SleepAfter::Never), t0 + 600 * MIN).is_empty());
    }

    #[test]
    fn already_sleeping_tabs_are_skipped() {
        let t0 = Instant::now();
        let (mut m, _a, b, c) = setup(t0);
        m.set_sleeping(b);
        assert_eq!(tabs_due_for_sleep(m.tabs(), &policy(SleepAfter::Minutes5), t0 + 9 * MIN), vec![c]);
    }

    #[test]
    fn sleep_now_ignores_time_and_enabled_flag() {
        let t0 = Instant::now();
        let (m, _a, b, c) = setup(t0);
        let off = SleepPolicy { enabled: false, ..policy(SleepAfter::Never) };
        assert_eq!(tabs_to_sleep_now(m.tabs(), &off), vec![b, c]);
    }

    #[test]
    fn tabs_playing_audio_never_sleep() {
        let t0 = Instant::now();
        let (mut m, _a, b, c) = setup(t0);
        m.get_mut(b).unwrap().playing_audio = true;
        let p = policy(SleepAfter::Minutes5);
        assert_eq!(tabs_due_for_sleep(m.tabs(), &p, t0 + 600 * MIN), vec![c]);
        assert_eq!(tabs_to_sleep_now(m.tabs(), &p), vec![c], "Sleep Now also spares it");
        // Once the sound stops, the normal rules apply again.
        m.get_mut(b).unwrap().playing_audio = false;
        assert_eq!(tabs_due_for_sleep(m.tabs(), &p, t0 + 600 * MIN), vec![b, c]);
    }

    #[test]
    fn serde_names_match_settings_values() {
        assert_eq!(serde_json::to_string(&SleepAfter::Minutes30).unwrap(), "\"30m\"");
        assert_eq!(serde_json::from_str::<SleepAfter>("\"never\"").unwrap(), SleepAfter::Never);
    }
}
