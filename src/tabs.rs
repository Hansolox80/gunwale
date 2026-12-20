//! Tab model: ordering, activation, pinning, sleeping state and the stack of
//! recently closed tabs.
//!
//! This module never touches a `WebView`. The window layer (`webview.rs`) keeps
//! the live web views keyed by [`TabId`] and follows the decisions made here,
//! which keeps the state machine fully unit-testable.

use std::collections::VecDeque;
use std::time::Instant;

use serde::Serialize;

pub type TabId = u64;

/// Maximum number of closed tabs remembered for "Reopen closed tab".
pub const CLOSED_STACK_LIMIT: usize = 25;

/// Lifecycle state of a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TabState {
    /// The visible tab. Exactly one tab is active while any tab exists.
    Active,
    /// Has a live web view but is hidden.
    Background,
    /// The web view was destroyed to free memory; only url/title are kept.
    Sleeping,
}

#[derive(Debug, Clone)]
pub struct Tab {
    pub id: TabId,
    /// Display URL (internal pages use the `scheme://host` form).
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub last_active_at: Instant,
    pub state: TabState,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    /// The page is playing sound right now (reported by the engine).
    pub playing_audio: bool,
    /// The user muted this tab.
    pub muted: bool,
    /// Scroll position saved when the tab went to sleep, restored on wake.
    pub scroll: Option<(f64, f64)>,
    /// Requests the Ad & Tracker Blocker stopped on the current page.
    pub blocked: u32,
    /// Page zoom (1.0 = 100%).
    pub zoom: f64,
    /// Opaque key of the cached favicon (served by the internal scheme).
    pub favicon: Option<String>,
    /// Page to return to on "Back" when the current web view has no history
    /// of its own (the tab moved between the New Tab page, internal pages and
    /// websites, which use separate engine views).
    pub back_url: Option<String>,
}

impl Tab {
    pub fn is_awake(&self) -> bool {
        self.state != TabState::Sleeping
    }
}

/// What is remembered about a closed tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedTab {
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub index: usize,
}

/// Where a new tab is inserted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    End,
    AfterActive,
    After(TabId),
    At(usize),
}

/// Result of activating a tab; tells the window layer what to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Activation {
    pub previous: Option<TabId>,
    pub current: TabId,
    /// The tab was sleeping and its web view must be (re)created.
    pub needs_wake: bool,
}

/// Result of closing a tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseOutcome {
    pub closed: TabId,
    /// Set when the closed tab was active and another tab took its place.
    pub activation: Option<Activation>,
}

#[derive(Debug)]
pub struct TabManager {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    next_id: TabId,
    closed: VecDeque<ClosedTab>,
}

impl Default for TabManager {
    fn default() -> Self {
        Self::new()
    }
}

impl TabManager {
    pub fn new() -> Self {
        Self { tabs: Vec::new(), active: None, next_id: 1, closed: VecDeque::new() }
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active_id(&self) -> Option<TabId> {
        self.active
    }

    pub fn active(&self) -> Option<&Tab> {
        self.active.and_then(|id| self.get(id))
    }

    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == id)
    }

    pub fn get_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    pub fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    pub fn closed_count(&self) -> usize {
        self.closed.len()
    }

    pub fn sleeping_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.state == TabState::Sleeping).count()
    }

    fn pinned_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.pinned).count()
    }

    /// Insert a new tab. If `activate` is false the tab starts in the
    /// `Background` state (it gets a live web view but stays hidden), unless
    /// `sleeping` is true, in which case no web view is expected at all.
    pub fn open(
        &mut self,
        url: &str,
        title: &str,
        placement: Placement,
        pinned: bool,
        sleeping: bool,
        now: Instant,
    ) -> TabId {
        let id = self.next_id;
        self.next_id += 1;
        let tab = Tab {
            id,
            url: url.to_string(),
            title: title.to_string(),
            pinned,
            last_active_at: now,
            state: if sleeping { TabState::Sleeping } else { TabState::Background },
            loading: false,
            can_go_back: false,
            can_go_forward: false,
            playing_audio: false,
            muted: false,
            scroll: None,
            blocked: 0,
            zoom: 1.0,
            favicon: None,
            back_url: None,
        };
        let raw_index = match placement {
            Placement::End => self.tabs.len(),
            Placement::AfterActive => self.active.and_then(|a| self.index_of(a)).map_or(self.tabs.len(), |i| i + 1),
            Placement::After(other) => self.index_of(other).map_or(self.tabs.len(), |i| i + 1),
            Placement::At(i) => i.min(self.tabs.len()),
        };
        // Pinned tabs always stay grouped on the left.
        let pinned_count = self.pinned_count();
        let index = if pinned { raw_index.min(pinned_count) } else { raw_index.max(pinned_count) };
        self.tabs.insert(index, tab);
        id
    }

    /// Make `id` the active tab.
    pub fn activate(&mut self, id: TabId, now: Instant) -> Option<Activation> {
        self.get(id)?;
        let previous = self.active.filter(|&p| p != id);
        if let Some(prev) = previous.and_then(|p| self.get_mut(p)) {
            if prev.state == TabState::Active {
                prev.state = TabState::Background;
            }
            prev.last_active_at = now;
        }
        let tab = self.get_mut(id)?;
        let needs_wake = tab.state == TabState::Sleeping;
        tab.state = TabState::Active;
        tab.last_active_at = now;
        self.active = Some(id);
        Some(Activation { previous, current: id, needs_wake })
    }

    /// Close a tab and remember it. Chooses the right neighbour (or left) as
    /// the new active tab when the active one closes.
    pub fn close(&mut self, id: TabId, now: Instant) -> Option<CloseOutcome> {
        let index = self.index_of(id)?;
        let tab = self.tabs.remove(index);
        self.closed.push_back(ClosedTab { url: tab.url, title: tab.title, pinned: tab.pinned, index });
        while self.closed.len() > CLOSED_STACK_LIMIT {
            self.closed.pop_front();
        }
        let mut activation = None;
        if self.active == Some(id) {
            self.active = None;
            if !self.tabs.is_empty() {
                let next = self.tabs[index.min(self.tabs.len() - 1)].id;
                activation = self.activate(next, now);
            }
        }
        Some(CloseOutcome { closed: id, activation })
    }

    /// Pop the most recently closed tab and reinsert it (inactive).
    pub fn reopen_closed(&mut self, now: Instant) -> Option<TabId> {
        let closed = self.closed.pop_back()?;
        Some(self.open(&closed.url, &closed.title, Placement::At(closed.index), closed.pinned, false, now))
    }

    /// Pin or unpin a tab, moving it to the boundary of the pinned group.
    pub fn set_pinned(&mut self, id: TabId, pinned: bool) -> bool {
        let Some(index) = self.index_of(id) else { return false };
        if self.tabs[index].pinned == pinned {
            return true;
        }
        let mut tab = self.tabs.remove(index);
        tab.pinned = pinned;
        let boundary = self.pinned_count();
        self.tabs.insert(boundary, tab);
        true
    }

    /// Mark a tab as sleeping. The active tab can never sleep.
    pub fn set_sleeping(&mut self, id: TabId) -> bool {
        if self.active == Some(id) {
            return false;
        }
        match self.get_mut(id) {
            Some(tab) if tab.state == TabState::Background => {
                tab.state = TabState::Sleeping;
                tab.loading = false;
                tab.playing_audio = false;
                true
            }
            _ => false,
        }
    }

    /// Move a tab to `to` (index in the final order). Pinned tabs stay in the
    /// pinned group and unpinned tabs after it: the target is clamped to the
    /// tab's own group. Returns true if the order changed.
    pub fn move_tab(&mut self, id: TabId, to: usize) -> bool {
        let Some(from) = self.index_of(id) else { return false };
        let pinned_count = self.pinned_count();
        let (lo, hi) = if self.tabs[from].pinned { (0, pinned_count - 1) } else { (pinned_count, self.tabs.len() - 1) };
        let to = to.clamp(lo, hi);
        if to == from {
            return false;
        }
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        true
    }

    /// Ids of every tab except `keep` that "Close Other Tabs" should close
    /// (pinned tabs are kept, like other browsers do).
    pub fn others_to_close(&self, keep: TabId) -> Vec<TabId> {
        self.tabs.iter().filter(|t| t.id != keep && !t.pinned).map(|t| t.id).collect()
    }

    pub fn next_id_after(&self, id: TabId, forward: bool) -> Option<TabId> {
        let len = self.tabs.len();
        if len == 0 {
            return None;
        }
        let index = self.index_of(id)?;
        let next = if forward { (index + 1) % len } else { (index + len - 1) % len };
        Some(self.tabs[next].id)
    }

    /// Tab at 1-based position `n` (Ctrl+1..8).
    pub fn nth(&self, n: usize) -> Option<TabId> {
        n.checked_sub(1).and_then(|i| self.tabs.get(i)).map(|t| t.id)
    }

    pub fn last(&self) -> Option<TabId> {
        self.tabs.last().map(|t| t.id)
    }

    pub fn set_title(&mut self, id: TabId, title: &str) {
        if let Some(t) = self.get_mut(id) {
            t.title = title.to_string();
        }
    }

    pub fn set_url(&mut self, id: TabId, url: &str) {
        if let Some(t) = self.get_mut(id)
            && t.url != url
        {
            t.url = url.to_string();
        }
    }

    pub fn set_loading(&mut self, id: TabId, loading: bool) {
        if let Some(t) = self.get_mut(id) {
            t.loading = loading;
        }
    }

    pub fn set_history(&mut self, id: TabId, back: bool, forward: bool) {
        if let Some(t) = self.get_mut(id) {
            t.can_go_back = back;
            t.can_go_forward = forward;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn open(m: &mut TabManager, url: &str, now: Instant) -> TabId {
        m.open(url, url, Placement::End, false, false, now)
    }

    #[test]
    fn open_and_activate() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        assert_eq!(m.get(a).unwrap().state, TabState::Background);
        let act = m.activate(a, now).unwrap();
        assert_eq!(act, Activation { previous: None, current: a, needs_wake: false });
        let act = m.activate(b, now + Duration::from_secs(1)).unwrap();
        assert_eq!(act.previous, Some(a));
        assert_eq!(m.get(a).unwrap().state, TabState::Background);
        assert_eq!(m.get(b).unwrap().state, TabState::Active);
        assert_eq!(m.get(a).unwrap().last_active_at, now + Duration::from_secs(1));
        assert!(m.activate(999, now).is_none());
    }

    #[test]
    fn activating_same_tab_has_no_previous() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        m.activate(a, now);
        assert_eq!(m.activate(a, now).unwrap().previous, None);
    }

    #[test]
    fn placement_after_active() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let _b = open(&mut m, "b", now);
        m.activate(a, now);
        let c = m.open("c", "c", Placement::AfterActive, false, false, now);
        assert_eq!(m.index_of(c), Some(1));
    }

    #[test]
    fn close_active_picks_right_then_left_neighbour() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        let c = open(&mut m, "c", now);
        m.activate(b, now);
        let out = m.close(b, now).unwrap();
        assert_eq!(out.activation.unwrap().current, c);
        let out = m.close(c, now).unwrap();
        assert_eq!(out.activation.unwrap().current, a);
        let out = m.close(a, now).unwrap();
        assert!(out.activation.is_none());
        assert!(m.is_empty());
        assert_eq!(m.active_id(), None);
    }

    #[test]
    fn closing_background_tab_keeps_active() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        m.activate(a, now);
        assert!(m.close(b, now).unwrap().activation.is_none());
        assert_eq!(m.active_id(), Some(a));
    }

    #[test]
    fn reopen_closed_restores_position_and_order() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let _a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        let c = open(&mut m, "c", now);
        m.close(b, now);
        m.close(c, now);
        let c2 = m.reopen_closed(now).unwrap();
        assert_eq!(m.get(c2).unwrap().url, "c");
        let b2 = m.reopen_closed(now).unwrap();
        assert_eq!(m.get(b2).unwrap().url, "b");
        assert_eq!(m.index_of(b2), Some(1));
        assert!(m.reopen_closed(now).is_none());
    }

    #[test]
    fn closed_stack_is_bounded() {
        let now = Instant::now();
        let mut m = TabManager::new();
        for i in 0..(CLOSED_STACK_LIMIT + 10) {
            let id = open(&mut m, &i.to_string(), now);
            m.close(id, now);
        }
        assert_eq!(m.closed_count(), CLOSED_STACK_LIMIT);
    }

    #[test]
    fn pinned_tabs_stay_on_the_left() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        let c = open(&mut m, "c", now);
        assert!(m.set_pinned(c, true));
        assert_eq!(m.index_of(c), Some(0));
        assert!(m.set_pinned(b, true));
        assert_eq!(m.index_of(b), Some(1));
        // A new unpinned tab can never land inside the pinned group.
        let d = m.open("d", "d", Placement::At(0), false, false, now);
        assert_eq!(m.index_of(d), Some(2));
        assert!(m.set_pinned(c, false));
        assert_eq!(m.index_of(c), Some(1));
        assert_eq!(m.index_of(a), Some(3));
        assert!(!m.set_pinned(999, true));
    }

    #[test]
    fn close_others_keeps_pinned() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        let c = open(&mut m, "c", now);
        m.set_pinned(a, true);
        assert_eq!(m.others_to_close(b), vec![c]);
    }

    #[test]
    fn sleeping_state_machine() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        m.activate(a, now);
        assert!(!m.set_sleeping(a), "active tab cannot sleep");
        assert!(m.set_sleeping(b));
        assert!(!m.set_sleeping(b), "already sleeping");
        assert_eq!(m.sleeping_count(), 1);
        let act = m.activate(b, now).unwrap();
        assert!(act.needs_wake);
        assert_eq!(m.get(b).unwrap().state, TabState::Active);
        assert_eq!(m.sleeping_count(), 0);
    }

    #[test]
    fn restored_tabs_can_start_sleeping() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = m.open("a", "A", Placement::End, false, true, now);
        assert_eq!(m.get(a).unwrap().state, TabState::Sleeping);
        assert!(m.activate(a, now).unwrap().needs_wake);
    }

    #[test]
    fn move_tab_stays_inside_its_group() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        let c = open(&mut m, "c", now);
        let d = open(&mut m, "d", now);
        m.set_pinned(a, true);
        m.set_pinned(b, true);
        // Order: [a, b | c, d]
        assert!(m.move_tab(d, 2));
        assert_eq!(m.tabs().iter().map(|t| t.id).collect::<Vec<_>>(), vec![a, b, d, c]);
        // An unpinned tab cannot enter the pinned group.
        assert!(!m.move_tab(d, 0));
        assert_eq!(m.index_of(d), Some(2));
        // A pinned tab cannot leave it.
        assert!(m.move_tab(a, 99));
        assert_eq!(m.tabs().iter().map(|t| t.id).collect::<Vec<_>>(), vec![b, a, d, c]);
        assert!(!m.move_tab(999, 0));
        assert!(!m.move_tab(c, 3), "already there");
    }

    #[test]
    fn sleeping_clears_audio_flag() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        m.activate(a, now);
        m.get_mut(b).unwrap().playing_audio = true;
        m.get_mut(b).unwrap().playing_audio = false;
        assert!(m.set_sleeping(b));
        assert!(!m.get(b).unwrap().playing_audio);
    }

    #[test]
    fn cycling_and_nth() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        let c = open(&mut m, "c", now);
        assert_eq!(m.next_id_after(c, true), Some(a));
        assert_eq!(m.next_id_after(a, false), Some(c));
        assert_eq!(m.next_id_after(a, true), Some(b));
        assert_eq!(m.nth(2), Some(b));
        assert_eq!(m.nth(0), None);
        assert_eq!(m.nth(9), None);
        assert_eq!(m.last(), Some(c));
    }
}
