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

/// What the process of a page takes now. `shared`: it draws pages of other tabs too.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageMemory {
    pub mb: f32,
    pub shared: bool,
}

/// How long the card of a tab shows the same number before it asks again.
const FRESH_FOR: Duration = Duration::from_millis(2500);

/// The memory of pages, asked only while a person looks at the card of a tab. `None`: the engine
/// could not tell.
#[derive(Debug, Default)]
pub struct Measured {
    kept: Vec<(TabId, Instant, Option<PageMemory>)>,
    asked: Option<(TabId, Instant)>,
}

impl Measured {
    pub fn of(&self, tab: TabId, now: Instant) -> Option<Option<PageMemory>> {
        let fresh = |at: Instant| now.saturating_duration_since(at) < FRESH_FOR;
        self.kept.iter().find(|(t, at, _)| *t == tab && fresh(*at)).map(|(.., memory)| *memory)
    }

    /// Whether to ask the engine about `tab`: not twice for one look.
    pub fn ask(&mut self, tab: TabId, now: Instant) -> bool {
        let waits = self.asked.is_some_and(|(t, at)| t == tab && now.saturating_duration_since(at) < FRESH_FOR);
        if waits || self.of(tab, now).is_some() {
            return false;
        }
        self.asked = Some((tab, now));
        true
    }

    pub fn keep(&mut self, tab: TabId, memory: Option<PageMemory>, now: Instant) {
        self.kept.retain(|(t, at, _)| *t != tab && now.saturating_duration_since(*at) < FRESH_FOR);
        self.kept.push((tab, now, memory));
        self.asked.take_if(|(t, _)| *t == tab);
    }
}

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

/// How much memory the computer still has for programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Pressure {
    #[default]
    Fine,
    Low,
    VeryLow,
}

impl Pressure {
    /// `available`: what programs can still get, in bytes. A tenth of a large computer is plenty, so
    /// the limits stop growing at 16 GB.
    pub fn of(available: u64, total: u64) -> Self {
        let share = total.min(16 << 30);
        match available {
            _ if total == 0 => Self::Fine,
            a if a < share / 20 => Self::VeryLow,
            a if a < share / 10 => Self::Low,
            _ => Self::Fine,
        }
    }

    /// How long a tab may stay unused.
    fn limit(self) -> Option<Duration> {
        match self {
            Self::Fine => None,
            Self::Low => Some(Duration::from_secs(120)),
            Self::VeryLow => Some(Duration::from_secs(20)),
        }
    }
}

/// A line of the "keep playing" list as a host name: `https://www.SoundCloud.com/x` is
/// `soundcloud.com`. `None` for a line that names no site.
pub fn site_entry(line: &str) -> Option<String> {
    let line = line.trim().to_ascii_lowercase();
    // Only at the start: a query can hold an address of its own.
    let has_scheme = line.split_once("://").is_some_and(|(scheme, _)| !scheme.contains(['/', '?', '#']));
    let address = if has_scheme { line } else { format!("https://{line}") };
    crate::navigation::host_of(&address).filter(|h| !h.is_empty())
}

/// Whether the address is on a listed site or a subdomain of one.
pub fn keeps_playing(url: &str, sites: &[String]) -> bool {
    let Some(host) = crate::navigation::host_of(url) else { return false };
    sites.iter().any(|s| host.strip_suffix(s.as_str()).is_some_and(|rest| rest.is_empty() || rest.ends_with('.')))
}

/// With a limit of awake tabs, one that was just left (or just opened) is spared for this long.
const JUST_LEFT: Duration = Duration::from_secs(10);

/// Largest limit of awake tabs. More makes no difference to anyone.
pub const MAX_AWAKE_LIMIT: u32 = 100;

/// The Memory Saver in force.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SleepPolicy {
    /// Tabs sleep when they were not used for this long.
    pub after: Option<Duration>,
    pub keep_pinned_awake: bool,
    /// They sleep sooner while the computer is short of memory.
    pub sooner_when_low: bool,
    /// Most tabs awake at the same time, the one on screen included. 0: no limit.
    pub awake_limit: u32,
}

impl SleepPolicy {
    /// Whether somebody has to look at the clock from time to time.
    pub fn needs_timer(&self) -> bool {
        self.after.is_some() || self.sooner_when_low
    }

    /// A tab may sleep only if it is in the background, is not a pinned tab
    /// the user wants kept awake, and is not playing sound (music or video
    /// would stop).
    fn may_sleep(&self, tab: &Tab) -> bool {
        tab.state == TabState::Background && !(tab.pinned && self.keep_pinned_awake) && !tab.playing_audio && !tab.keep_playing
    }

    /// As [`Self::may_sleep`], for tabs that nobody asked to sleep: a page that said no is left alone
    /// for a while.
    fn may_sleep_by_itself(&self, tab: &Tab, now: Instant) -> bool {
        self.may_sleep(tab) && tab.stays_awake_until.is_none_or(|until| now >= until)
    }
}

/// Background tabs whose inactivity exceeded the limit.
pub fn tabs_due_for_sleep(tabs: &[Tab], policy: &SleepPolicy, pressure: Pressure, now: Instant) -> Vec<TabId> {
    let low = pressure.limit().filter(|_| policy.sooner_when_low);
    let Some(limit) = policy.after.into_iter().chain(low).min() else { return Vec::new() };
    tabs.iter()
        .filter(|t| policy.may_sleep_by_itself(t, now))
        .filter(|t| now.saturating_duration_since(t.last_active_at) >= limit)
        .map(|t| t.id)
        .collect()
}

/// The tabs over the limit of awake ones: those that nobody used for longest go first. Some may have
/// to wait a moment: then the second value says when to ask again.
///
/// `uses_memory` is false for tabs without a page of their own, `on_screen` true for both halves of a
/// split view.
pub fn tabs_over_limit(
    tabs: &[Tab],
    policy: &SleepPolicy,
    uses_memory: impl Fn(&Tab) -> bool,
    on_screen: impl Fn(TabId) -> bool,
    now: Instant,
) -> (Vec<TabId>, Option<Instant>) {
    let awake: Vec<&Tab> = tabs.iter().filter(|t| t.is_awake() && uses_memory(t)).collect();
    let over = awake.len().saturating_sub(policy.awake_limit as usize);
    if policy.awake_limit == 0 || over == 0 {
        return (Vec::new(), None);
    }
    // A page that loads has no title or place to come back to yet. Its end brings us here again.
    let mut ready: Vec<&Tab> =
        awake.into_iter().filter(|t| !t.loading && !on_screen(t.id) && policy.may_sleep_by_itself(t, now)).collect();
    ready.sort_by_key(|t| t.last_active_at);
    ready.truncate(over);
    let (left_long_ago, just_left): (Vec<&Tab>, Vec<&Tab>) =
        ready.into_iter().partition(|t| now.saturating_duration_since(t.last_active_at) >= JUST_LEFT);
    let next = just_left.iter().map(|t| t.last_active_at + JUST_LEFT).min();
    (left_long_ago.into_iter().map(|t| t.id).collect(), next)
}

/// "Sleep Inactive Tabs Now": every background tab, regardless of time.
/// Works even when the automatic timer is off, since the user asked for it.
pub fn tabs_to_sleep_now(tabs: &[Tab], policy: &SleepPolicy) -> Vec<TabId> {
    tabs.iter().filter(|t| policy.may_sleep(t)).map(|t| t.id).collect()
}

/// How long nobody has used the browser when it gives memory back.
const LEFT_ALONE: Duration = Duration::from_secs(20);
/// A page doesn't tell of somebody who only scrolls: in the active window it waits until this has passed.
const HANDS_OFF: Duration = Duration::from_secs(5);
/// When to look again if it wasn't the time.
const LOOK_AGAIN: Duration = Duration::from_secs(10);
/// The least time from one to the next.
const NOT_SOONER: Duration = Duration::from_secs(60);

/// When the browser gives back what it has in memory and doesn't use: once after each time of use, for
/// all windows together, because they share the engine.
#[derive(Debug, Default)]
pub struct Cleanup {
    due: Option<Instant>,
    last: Option<Instant>,
}

impl Cleanup {
    /// Something was opened, done or loaded.
    pub fn used(&mut self, now: Instant) {
        let soonest = self.last.map_or(now, |last| last + NOT_SOONER);
        self.due = Some((now + LEFT_ALONE).max(soonest));
    }

    /// Whether to do it now, and when to ask again. `busy`: a page loads or plays, and the end of that
    /// is an event, so it needs no timer. `since_input`: how long nobody has touched the keyboard or
    /// the mouse in a window of the browser.
    pub fn check(&mut self, now: Instant, busy: bool, since_input: impl FnOnce() -> Duration) -> (bool, Option<Instant>) {
        let Some(due) = self.due else { return (false, None) };
        if now < due {
            return (false, Some(due));
        }
        if busy {
            return (false, None);
        }
        if since_input() < HANDS_OFF {
            self.due = Some(now + LOOK_AGAIN);
            return (false, self.due);
        }
        (self.due, self.last) = (None, Some(now));
        (true, None)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn memory_goes_back_once_after_each_time_of_use() {
        let (start, mut cleanup) = (Instant::now(), Cleanup::default());
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let still = || Duration::from_secs(60);
        assert_eq!(cleanup.check(at(0), false, still), (false, None), "nothing was opened yet");
        cleanup.used(at(0));
        cleanup.used(at(3));
        assert_eq!(cleanup.check(at(20), false, still), (false, Some(at(23))));
        assert_eq!(cleanup.check(at(23), true, still), (false, None), "a page that plays for hours needs no timer");
        assert_eq!(cleanup.check(at(33), false, || Duration::from_secs(1)), (false, Some(at(43))), "somebody scrolls");
        assert_eq!(cleanup.check(at(43), false, still), (true, None));
        assert_eq!(cleanup.check(at(500), false, still), (false, None), "no timer goes on");
        cleanup.used(at(44));
        assert_eq!(cleanup.check(at(64), false, still), (false, Some(at(103))), "not one after the other");
        assert!(cleanup.check(at(103), false, still).0);
        cleanup.used(at(900));
        assert!(cleanup.check(at(920), false, still).0);
    }

    #[test]
    fn a_card_asks_once_for_the_memory_of_its_tab() {
        let (start, memory) = (Instant::now(), Some(PageMemory { mb: 42.0, shared: false }));
        let mut measured = Measured::default();
        assert!(measured.ask(1, start));
        assert!(!measured.ask(1, start + Duration::from_millis(100)), "the answer is on its way");
        assert!(measured.ask(2, start), "the neighbour is another question");
        measured.keep(1, memory, start);
        assert_eq!(measured.of(1, start + Duration::from_secs(1)), Some(memory));
        assert!(!measured.ask(1, start + Duration::from_secs(1)));
        assert_eq!(measured.of(1, start + Duration::from_secs(3)), None, "too old");
        assert!(measured.ask(1, start + Duration::from_secs(3)));
        measured.keep(3, None, start + Duration::from_secs(4));
        assert_eq!(measured.of(3, start + Duration::from_secs(4)), Some(None), "the engine could not tell");
        assert_eq!(measured.kept.len(), 1, "old numbers are not collected");
    }

    use super::*;
    use crate::tabs::{Placement, TabManager};

    const MIN: Duration = Duration::from_secs(60);

    fn policy(after: SleepAfter) -> SleepPolicy {
        SleepPolicy { after: after.duration(), keep_pinned_awake: true, sooner_when_low: false, awake_limit: 0 }
    }

    fn due(m: &TabManager, policy: &SleepPolicy, now: Instant) -> Vec<TabId> {
        tabs_due_for_sleep(m.tabs(), policy, Pressure::Fine, now)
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
        assert!(due(&m, &policy(SleepAfter::Minutes5), t0 + 4 * MIN).is_empty());
    }

    #[test]
    fn background_tabs_sleep_after_the_limit_but_not_the_active_one() {
        let t0 = Instant::now();
        let (m, a, b, c) = setup(t0);
        let sleepy = due(&m, &policy(SleepAfter::Minutes5), t0 + 5 * MIN);
        assert_eq!(sleepy, vec![b, c]);
        assert!(!sleepy.contains(&a));
    }

    #[test]
    fn last_activity_resets_the_clock() {
        let t0 = Instant::now();
        let (mut m, a, b, c) = setup(t0);
        m.activate(b, t0 + 4 * MIN);
        m.activate(a, t0 + 4 * MIN);
        assert_eq!(due(&m, &policy(SleepAfter::Minutes5), t0 + 6 * MIN), vec![c]);
    }

    #[test]
    fn pinned_tabs_respect_keep_awake() {
        let t0 = Instant::now();
        let (mut m, _a, b, c) = setup(t0);
        m.set_pinned(b, true);
        let p = policy(SleepAfter::Minutes5);
        assert_eq!(due(&m, &p, t0 + 10 * MIN), vec![c]);
        let p = SleepPolicy { keep_pinned_awake: false, ..p };
        let mut both = due(&m, &p, t0 + 10 * MIN);
        both.sort();
        assert_eq!(both, vec![b, c]);
    }

    #[test]
    fn never_means_never() {
        let t0 = Instant::now();
        let (m, ..) = setup(t0);
        assert!(due(&m, &policy(SleepAfter::Never), t0 + 600 * MIN).is_empty());
        assert!(!policy(SleepAfter::Never).needs_timer());
    }

    #[test]
    fn a_computer_short_of_memory_lets_tabs_sleep_sooner() {
        const GB: u64 = 1 << 30;
        for (available, total, is) in [
            (8 * GB, 16 * GB, Pressure::Fine),
            (3 * GB / 2, 16 * GB, Pressure::Low),
            (GB / 2, 16 * GB, Pressure::VeryLow),
            // Large computers have the same limits as one of 16 GB, small ones lower ones.
            (2 * GB, 128 * GB, Pressure::Fine),
            (GB / 2, 4 * GB, Pressure::Fine),
            (GB / 3, 4 * GB, Pressure::Low),
            (0, 4 * GB, Pressure::VeryLow),
            // The system didn't say.
            (0, 0, Pressure::Fine),
        ] {
            assert_eq!(Pressure::of(available, total), is, "{available} of {total}");
        }

        let t0 = Instant::now();
        let (m, _a, b, c) = setup(t0);
        let sooner = SleepPolicy { sooner_when_low: true, ..policy(SleepAfter::Minutes15) };
        let at = |policy, pressure, seconds| {
            tabs_due_for_sleep(m.tabs(), &policy, pressure, t0 + Duration::from_secs(seconds))
        };
        assert!(at(sooner, Pressure::Fine, 14 * 60).is_empty());
        assert!(at(sooner, Pressure::Low, 119).is_empty());
        assert_eq!(at(sooner, Pressure::Low, 120), [b, c]);
        assert_eq!(at(sooner, Pressure::VeryLow, 20), [b, c]);
        assert!(at(policy(SleepAfter::Minutes15), Pressure::VeryLow, 60).is_empty(), "only when it is on");
        let only_when_low = SleepPolicy { sooner_when_low: true, ..policy(SleepAfter::Never) };
        assert!(only_when_low.needs_timer() && at(only_when_low, Pressure::Fine, 9_999).is_empty());
        assert_eq!(at(only_when_low, Pressure::Low, 120), [b, c]);
    }

    #[test]
    fn a_limit_of_awake_tabs_spares_the_ones_used_last() {
        let t0 = Instant::now();
        let at = |seconds| t0 + Duration::from_secs(seconds);
        let mut m = TabManager::new();
        let ids: Vec<TabId> = (0..6)
            .map(|n| m.open(&format!("https://{n}.test/"), "", Placement::End, false, false, at(n)))
            .collect();
        for t in &ids {
            m.set_loading(*t, false);
        }
        // Used in this order: 2, 0, and 5 is on screen.
        m.activate(ids[2], at(20));
        m.activate(ids[0], at(30));
        m.activate(ids[5], at(40));
        let limit = |awake_limit| SleepPolicy { awake_limit, ..policy(SleepAfter::Never) };
        let over = |m: &TabManager, n, now| tabs_over_limit(m.tabs(), &limit(n), |_| true, |_| false, now);
        assert_eq!(over(&m, 0, at(99)), (vec![], None), "no limit");
        assert_eq!(over(&m, 6, at(99)), (vec![], None));
        assert_eq!(over(&m, 4, at(99)).0, [ids[1], ids[3]]);
        assert_eq!(over(&m, 1, at(99)).0, [ids[1], ids[3], ids[4], ids[2], ids[0]], "never the one on screen");

        let beside = tabs_over_limit(m.tabs(), &limit(4), |_| true, |id| id == ids[1], at(99)).0;
        assert_eq!(beside, [ids[3], ids[4]], "nor the one beside it");

        // The tab that was left at 40 s gets its ten seconds.
        let (now, next) = over(&m, 1, at(45));
        assert!(!now.contains(&ids[0]) && next == Some(at(50)), "{now:?} {next:?}");

        // Pinned, with sound, loading, or a page that said no: the next one goes instead.
        m.set_pinned(ids[1], true);
        m.get_mut(ids[3]).unwrap().playing_audio = true;
        m.set_loading(ids[4], true);
        m.get_mut(ids[2]).unwrap().stays_awake_until = Some(at(200));
        assert_eq!(over(&m, 4, at(99)).0, [ids[0]]);
        assert_eq!(over(&m, 4, at(200)).0, [ids[2], ids[0]]);
        // A New Tab page has no page of its own to free.
        let has_page = |t: &Tab| t.id != ids[3] && t.id != ids[4];
        let (none, _) = tabs_over_limit(m.tabs(), &limit(4), has_page, |_| false, at(99));
        assert!(none.is_empty());
    }

    #[test]
    fn already_sleeping_tabs_are_skipped() {
        let t0 = Instant::now();
        let (mut m, _a, b, c) = setup(t0);
        m.set_sleeping(b);
        assert_eq!(due(&m, &policy(SleepAfter::Minutes5), t0 + 9 * MIN), vec![c]);
    }

    #[test]
    fn sleep_now_ignores_time() {
        let t0 = Instant::now();
        let (m, _a, b, c) = setup(t0);
        assert_eq!(tabs_to_sleep_now(m.tabs(), &policy(SleepAfter::Never)), vec![b, c]);
    }

    #[test]
    fn listed_sites_match_their_subdomains_only() {
        let sites = vec![site_entry(" https://www.SoundCloud.com/discover ").unwrap()];
        assert_eq!(sites, ["soundcloud.com"]);
        assert!(keeps_playing("https://m.soundcloud.com/a", &sites));
        assert!(!keeps_playing("https://notsoundcloud.com/", &sites));
        assert_eq!(site_entry("soundcloud.com/x?u=https://example.com").as_deref(), Some("soundcloud.com"));
        assert_eq!(site_entry("  "), None);
    }

    #[test]
    fn tabs_playing_audio_never_sleep() {
        let t0 = Instant::now();
        let (mut m, _a, b, c) = setup(t0);
        m.get_mut(b).unwrap().playing_audio = true;
        let p = policy(SleepAfter::Minutes5);
        assert_eq!(due(&m, &p, t0 + 600 * MIN), vec![c]);
        assert_eq!(tabs_to_sleep_now(m.tabs(), &p), vec![c], "Sleep Now also spares it");
        // Once the sound stops, the normal rules apply again.
        m.get_mut(b).unwrap().playing_audio = false;
        assert_eq!(due(&m, &p, t0 + 600 * MIN), vec![b, c]);
    }

    #[test]
    fn serde_names_match_settings_values() {
        assert_eq!(serde_json::to_string(&SleepAfter::Minutes30).unwrap(), "\"30m\"");
        assert_eq!(serde_json::from_str::<SleepAfter>("\"never\"").unwrap(), SleepAfter::Never);
    }
}
