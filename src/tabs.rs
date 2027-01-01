//! Tab model: ordering, activation, pinning, sleeping state and the stack of
//! recently closed tabs.
//!
//! This module never touches a `WebView`. The window layer (`webview.rs`) keeps
//! the live web views keyed by [`TabId`] and follows the decisions made here,
//! which keeps the state machine fully unit-testable.

use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::hash::{BuildHasher, BuildHasherDefault};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::protocol::{self, InternalPage};

pub type TabId = u64;
pub type TabGroupId = u64;

/// Maximum number of closed tabs remembered for "Reopen closed tab".
pub const CLOSED_STACK_LIMIT: usize = 25;

/// Maximum entries kept in a tab's unified cross-view navigation stack.
pub const TAB_HISTORY_LIMIT: usize = 100;

/// Longest page title kept (bytes). A page can set a title of megabytes, and every title goes
/// to the top bar with each update.
pub const TITLE_LIMIT: usize = 512;

/// Longest text kept for a tab's unfinished address or search (bytes).
pub const DRAFT_LIMIT: usize = 8 * 1024;

/// The start of `text` that fits in `max` bytes, without splitting a character.
pub fn cut(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// After so many questions without an answer a hidden tab isn't asked for its memory any more.
const MOST_MISSES: u8 = 3;

/// The addresses in which the person wrote something. Only a number of each is kept.
#[derive(Debug, Clone, Default)]
pub struct TypedAt(Vec<u64>);

impl TypedAt {
    fn number(url: &str) -> u64 {
        BuildHasherDefault::<DefaultHasher>::default().hash_one(url)
    }

    pub fn note(&mut self, url: &str) {
        let number = Self::number(url);
        // The one used last goes last.
        self.0.retain(|n| *n != number);
        // Back leads no further than the history of the tab.
        if self.0.len() >= TAB_HISTORY_LIMIT {
            self.0.remove(0);
        }
        self.0.push(number);
    }

    pub fn has(&self, url: &str) -> bool {
        !self.0.is_empty() && self.0.contains(&Self::number(url))
    }

    /// The page at `url` opens: whether somebody wrote in it before.
    pub fn visit(&mut self, url: &str) -> bool {
        let there = self.has(url);
        if there {
            self.note(url);
        }
        there
    }
}

/// The two texts a person can leave half-written in a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DraftField {
    /// The address bar.
    Omnibox,
    /// The search box of the New Tab page (`Ctrl+K`).
    Search,
}

/// Color palette for tab groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TabGroupColor {
    #[default]
    Blue,
    Purple,
    Pink,
    Red,
    Orange,
    Yellow,
    Green,
    Teal,
    Gray,
}

impl TabGroupColor {
    pub const ALL: [TabGroupColor; 9] = [
        Self::Blue,
        Self::Purple,
        Self::Pink,
        Self::Red,
        Self::Orange,
        Self::Yellow,
        Self::Green,
        Self::Teal,
        Self::Gray,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Blue => "blue",
            Self::Purple => "purple",
            Self::Pink => "pink",
            Self::Red => "red",
            Self::Orange => "orange",
            Self::Yellow => "yellow",
            Self::Green => "green",
            Self::Teal => "teal",
            Self::Gray => "gray",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str().eq_ignore_ascii_case(s.trim()))
    }
}

/// Visual and lifecycle metadata for a tab group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TabGroup {
    pub id: TabGroupId,
    pub name: String,
    pub color: TabGroupColor,
    pub collapsed: bool,
    pub pinned_to_bookmarks: bool,
}

/// Orientation of a side-by-side / top-and-bottom split view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum SplitOrientation {
    #[default]
    Horizontal,
    Vertical,
}

/// Two tabs that the person put side by side, in the views that they have.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SplitView {
    pub primary: TabId,
    pub secondary: TabId,
    pub ratio: f32,
    pub orientation: SplitOrientation,
}

impl SplitView {
    pub fn has(&self, id: TabId) -> bool {
        self.primary == id || self.secondary == id
    }
}

/// Matching open tab returned by [`TabManager::search`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenTabMatch {
    pub id: TabId,
    pub title: String,
    pub url: String,
    pub active: bool,
    pub sleeping: bool,
    pub playing_audio: bool,
    pub muted: bool,
    pub pinned: bool,
    pub group_name: Option<String>,
    pub group_color: Option<TabGroupColor>,
    pub favicon: Option<String>,
}

/// Matching recently closed tab returned by [`TabManager::search`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClosedTabMatch {
    pub index: usize,
    pub title: String,
    pub url: String,
}

/// Where the page was when a click on its tab took it to the top.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LeftAt {
    y: f64,
    /// A click at the top was already let go.
    waited: bool,
}

/// Combined open and recently-closed results from [`TabManager::search`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TabSearchResult {
    pub open: Vec<OpenTabMatch>,
    pub closed: Vec<ClosedTabMatch>,
}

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
    /// The person wrote something in the page that is open.
    pub typed: bool,
    /// Where the person wrote something, also in pages before it. Back, Forward and a reload bring the
    /// text back, and the page doesn't tell.
    pub typed_at: TypedAt,
    /// The engine shows a text file. `Some(true)`: with its long lines, not wrapped.
    pub long_lines: Option<bool>,
    /// The page had a reason not to sleep: it isn't asked again until then.
    pub stays_awake_until: Option<Instant>,
    /// What the processes of the page take while the tab is hidden, in MB, once the engine was asked. 0 if
    /// that says nothing: another tab shares them, or there was no answer.
    pub hidden_mb: Option<f32>,
    /// How often the engine could not tell it.
    pub memory_misses: u8,
    /// Goes up with every start and end of a load: an answer that was asked for before is of another page.
    pub loads: u32,
    /// Scroll position saved when the tab went to sleep, restored on wake.
    pub scroll: Option<(f64, f64)>,
    /// See [`Tab::clicked_again`].
    pub left_at: Option<LeftAt>,
    /// Requests the Ad & Tracker Blocker stopped on the current page.
    pub blocked: u32,
    /// Page zoom (1.0 = 100%).
    pub zoom: f64,
    /// Opaque key of the cached favicon (served by the internal scheme).
    pub favicon: Option<String>,
    /// Page to return to on "Back" when the current web view has no history
    /// of its own (legacy mirror of `back_stack.last()`).
    pub back_url: Option<String>,
    /// Unified cross-view Back stack (`Home` <-> internal pages <-> websites).
    pub back_stack: Vec<String>,
    /// Unified cross-view Forward stack.
    pub forward_stack: Vec<String>,
    /// Optional tab group membership.
    pub group_id: Option<TabGroupId>,
    /// Address typed and not opened yet. An erased address is `Some("")`. Never saved to disk.
    pub omnibox_draft: Option<String>,
    /// Search typed in the New Tab page and not made yet. Never saved to disk.
    pub search_draft: Option<String>,
    /// A load was asked for and its page has not started: the address may still change
    /// (a redirect) without anyone having left the page.
    pub load_pending: bool,
}

/// From the end of the sound of a page until it may be stopped or put to sleep: the next video of a list
/// comes meanwhile, or somebody in a call speaks again.
pub const SOUND_MAY_COME_BACK: Duration = Duration::from_secs(60);

impl Tab {
    pub fn is_awake(&self) -> bool {
        self.state != TabState::Sleeping
    }

    /// What its page takes isn't known any more.
    pub fn forget_memory(&mut self) {
        self.hidden_mb = None;
        self.memory_misses = 0;
    }

    /// The answer of the engine about a hidden tab. Without one it is asked again at the next looks, and
    /// then no more: it counts as nothing.
    pub fn keep_memory(&mut self, mb: Option<f32>) {
        self.memory_misses = if mb.is_some() { 0 } else { self.memory_misses.saturating_add(1) };
        self.hidden_mb = mb.or((self.memory_misses >= MOST_MISSES).then_some(0.0));
    }

    /// The engine says whether the page makes sound. It says no after 2 s of silence, also in the middle
    /// of a film.
    pub fn set_playing_audio(&mut self, playing: bool, now: Instant) {
        if self.playing_audio && !playing {
            self.stays_awake_until = self.stays_awake_until.max(Some(now + SOUND_MAY_COME_BACK));
        }
        self.playing_audio = playing;
    }

    /// Record a navigation from `from` to `to` in the unified stack, clearing
    /// any stale forward entries (like a real browser history stack).
    pub fn push_history(&mut self, from: &str, to: &str) {
        if from.is_empty() || to.is_empty() || from == "about:blank" || to == "about:blank" || from == to {
            return;
        }
        if self.back_stack.last().map(String::as_str) != Some(from) {
            self.back_stack.push(from.to_string());
            if self.back_stack.len() > TAB_HISTORY_LIMIT {
                let drop_n = self.back_stack.len() - TAB_HISTORY_LIMIT;
                self.back_stack.drain(0..drop_n);
            }
        }
        self.forward_stack.clear();
        self.back_url = self.back_stack.last().cloned();
    }

    /// Pop the previous destination for Back, pushing `self.url` onto Forward.
    pub fn pop_back(&mut self) -> Option<String> {
        let prev = self.back_stack.pop()?;
        if !self.url.is_empty() && self.url != "about:blank" && self.url != prev {
            self.forward_stack.push(self.url.clone());
            if self.forward_stack.len() > TAB_HISTORY_LIMIT {
                let drop_n = self.forward_stack.len() - TAB_HISTORY_LIMIT;
                self.forward_stack.drain(0..drop_n);
            }
        }
        self.back_url = self.back_stack.last().cloned();
        Some(prev)
    }

    /// Forget the current address, which showed nothing, and return the one before it.
    pub fn drop_current(&mut self) -> Option<String> {
        let prev = self.back_stack.pop();
        self.back_url = self.back_stack.last().cloned();
        prev
    }

    /// Pop the next destination for Forward, pushing `self.url` onto Back.
    pub fn pop_forward(&mut self) -> Option<String> {
        let next = self.forward_stack.pop()?;
        if !self.url.is_empty() && self.url != "about:blank" && self.url != next {
            self.back_stack.push(self.url.clone());
            if self.back_stack.len() > TAB_HISTORY_LIMIT {
                let drop_n = self.back_stack.len() - TAB_HISTORY_LIMIT;
                self.back_stack.drain(0..drop_n);
            }
        }
        self.back_url = self.back_stack.last().cloned();
        Some(next)
    }

    /// Recompute `can_go_back` / `can_go_forward` combining engine history and
    /// the unified cross-view stack.
    pub fn update_nav_flags(&mut self, engine_back: bool, engine_forward: bool) {
        self.can_go_back = engine_back || !self.back_stack.is_empty();
        self.can_go_forward = engine_forward || !self.forward_stack.is_empty();
        self.back_url = self.back_stack.last().cloned();
    }
}

/// What is remembered about a closed tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedTab {
    pub id: TabId,
    pub url: String,
    pub title: String,
    pub pinned: bool,
    pub index: usize,
    /// The group it was in, which ends with its last tab.
    pub group: Option<TabGroup>,
    pub omnibox_draft: Option<String>,
    pub search_draft: Option<String>,
}

/// Where a new tab is inserted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    End,
    AfterActive,
    /// Beside the tab that it comes from, in the same group.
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
    groups: Vec<TabGroup>,
    next_group_id: TabGroupId,
    mru: Vec<TabId>,
    pair: Option<SplitView>,
}

impl Default for TabManager {
    fn default() -> Self {
        Self::new()
    }
}

impl Tab {
    /// A click on the tab that is already open, with its page at `y`: where the page goes.
    ///
    /// The first click goes to the top, the second does nothing, in case it was one too many, and
    /// the third goes back. Whoever scrolled meanwhile starts again.
    pub fn clicked_again(&mut self, y: f64) -> Option<f64> {
        if y >= 1.0 {
            self.left_at = Some(LeftAt { y, waited: false });
            return Some(0.0);
        }
        match self.left_at.as_mut()? {
            left if !left.waited => {
                left.waited = true;
                None
            }
            _ => self.left_at.take().map(|left| left.y),
        }
    }
}

impl TabManager {
    pub fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: None,
            next_id: 1,
            closed: VecDeque::new(),
            groups: Vec::new(),
            next_group_id: 1,
            mru: Vec::new(),
            pair: None,
        }
    }

    /// For one of several windows: a tab keeps its id when it goes to another one, so no two windows give
    /// the same. Pages of ours read ids as numbers, which are whole up to 2^53.
    pub fn of_window() -> Self {
        static WINDOWS: AtomicU64 = AtomicU64::new(0);
        let number = WINDOWS.fetch_add(1, Ordering::Relaxed);
        Self { next_id: (number << 32) + 1, ..Self::new() }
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

    /// The closed tabs are part of the history: they go with it.
    pub fn forget_closed(&mut self) {
        self.closed = VecDeque::new();
    }

    pub fn closed_tabs(&self) -> &VecDeque<ClosedTab> {
        &self.closed
    }

    pub fn sleeping_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.state == TabState::Sleeping).count()
    }

    fn pinned_count(&self) -> usize {
        self.tabs.iter().filter(|t| t.pinned).count()
    }

    /// An id that no tab has or gets.
    pub fn spare_id(&mut self) -> TabId {
        let id = self.next_id;
        self.next_id += 1;
        id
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
        let id = self.spare_id();
        let tab = Tab {
            id,
            url: url.to_string(),
            title: cut(title, TITLE_LIMIT).to_string(),
            pinned,
            last_active_at: now,
            state: if sleeping { TabState::Sleeping } else { TabState::Background },
            loading: false,
            can_go_back: false,
            can_go_forward: false,
            playing_audio: false,
            muted: false,
            scroll: None,
            left_at: None,
            blocked: 0,
            zoom: 1.0,
            favicon: None,
            back_url: None,
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            group_id: None,
            omnibox_draft: None,
            search_draft: None,
            load_pending: false,
            typed: false,
            typed_at: TypedAt::default(),
            long_lines: None,
            stays_awake_until: None,
            hidden_mb: None,
            memory_misses: 0,
            loads: 0,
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
        if let Placement::After(other) = placement
            && !pinned
            && let Some(group) = self.get(other).and_then(|t| t.group_id)
            && let Some(tab) = self.get_mut(id)
        {
            tab.group_id = Some(group);
        }
        self.keep_groups_together();
        id
    }

    /// The strip shows each group in one piece: what landed between its tabs goes after them.
    fn keep_groups_together(&mut self) {
        let places: Vec<usize> = (self.tabs.iter().enumerate())
            .map(|(i, t)| t.group_id.and_then(|g| self.tabs.iter().position(|o| o.group_id == Some(g))).unwrap_or(i))
            .collect();
        if places.is_sorted() {
            return;
        }
        let mut tabs: Vec<(usize, Tab)> = places.into_iter().zip(std::mem::take(&mut self.tabs)).collect();
        tabs.sort_by_key(|&(place, _)| place);
        self.tabs = tabs.into_iter().map(|(_, tab)| tab).collect();
    }

    /// Make `id` the active tab.
    pub fn activate(&mut self, id: TabId, now: Instant) -> Option<Activation> {
        self.get(id)?;
        let previous = self.active.filter(|&p| p != id);
        let halves = self.split_view().map(|sv| [sv.primary, sv.secondary]);
        for left in previous.into_iter().chain(halves.into_iter().flatten()) {
            let Some(tab) = self.get_mut(left) else { continue };
            if tab.state == TabState::Active {
                tab.state = TabState::Background;
            }
            tab.last_active_at = now;
        }
        let tab = self.get_mut(id)?;
        let needs_wake = tab.state == TabState::Sleeping;
        tab.state = TabState::Active;
        tab.last_active_at = now;
        tab.forget_memory();
        self.active = Some(id);
        self.mru.retain(|&tid| tid != id);
        self.mru.push(id);
        Some(Activation { previous, current: id, needs_wake })
    }

    /// The tab to show when the ones in `closing` go: the other half of the split view, or else the
    /// nearest one, to the right first. A tab of a collapsed group only when there is no other.
    pub fn next_after_closing(&self, closing: &[TabId]) -> Option<TabId> {
        let stays = |id: TabId| !closing.contains(&id);
        let active = self.active?;
        if let Some(split) = self.split_view() {
            let other = if split.primary == active { split.secondary } else { split.primary };
            if stays(other) {
                return Some(other);
            }
        }
        let at = self.index_of(active)?;
        let near = || self.tabs[at..].iter().chain(self.tabs[..at].iter().rev()).filter(|t| stays(t.id));
        let shown = |t: &&Tab| !t.group_id.and_then(|g| self.group(g)).is_some_and(|g| g.collapsed);
        near().find(shown).or_else(|| near().next()).map(|t| t.id)
    }

    /// The tab to show when the one on screen goes to sleep: the last used one that is awake, so that
    /// no page is loaded for it, or else the last used one.
    pub fn next_when_sleeping(&self) -> Option<TabId> {
        let active = self.active?;
        let used = || self.mru.iter().rev().copied().filter(|&id| id != active);
        let awake = |&id: &TabId| self.get(id).is_some_and(|t| t.state != TabState::Sleeping);
        used().find(awake).or_else(|| used().next()).or_else(|| self.next_after_closing(&[active]))
    }

    /// Close a tab and remember it. When it was the active one, [`Self::next_after_closing`] says
    /// which tab takes its place.
    pub fn close(&mut self, id: TabId, now: Instant) -> Option<CloseOutcome> {
        let index = self.index_of(id)?;
        let next = self.next_after_closing(&[id]);
        let tab = self.tabs.remove(index);
        self.ask_again();
        self.closed.push_back(ClosedTab {
            id,
            url: tab.url,
            title: tab.title,
            pinned: tab.pinned,
            index,
            group: tab.group_id.and_then(|g| self.group(g)).cloned(),
            omnibox_draft: tab.omnibox_draft,
            search_draft: tab.search_draft,
        });
        while self.closed.len() > CLOSED_STACK_LIMIT {
            self.closed.pop_front();
        }
        self.mru.retain(|&tid| tid != id);
        self.pair.take_if(|pair| pair.has(id));
        if let Some(gid) = tab.group_id {
            self.prune_empty_group(gid);
        }
        let mut activation = None;
        if self.active == Some(id) {
            self.active = None;
            activation = next.and_then(|next| self.activate(next, now));
        }
        if self.tabs.capacity() > self.tabs.len().saturating_mul(4) + 16 {
            self.tabs.shrink_to_fit();
        }
        if self.mru.capacity() > self.mru.len().saturating_mul(4) + 16 {
            self.mru.shrink_to_fit();
        }
        if self.groups.capacity() > self.groups.len().saturating_mul(4) + 16 {
            self.groups.shrink_to_fit();
        }
        Some(CloseOutcome { closed: id, activation })
    }

    /// The tabs that go to another window when `id` does: a pair stays together.
    pub fn leaves_with(&self, id: TabId) -> Vec<TabId> {
        let pair = self.pair.filter(|pair| pair.has(id));
        self.tabs.iter().map(|t| t.id).filter(|&t| t == id || pair.is_some_and(|pair| pair.has(t))).collect()
    }

    /// Give tabs to another window. They leave their group, and are not among the closed ones. Returns
    /// them with the pair that they are, and which tab is active now when it was one of them.
    pub fn take(&mut self, ids: &[TabId], now: Instant) -> (Vec<Tab>, Option<SplitView>, Option<Activation>) {
        let next = self.next_after_closing(ids);
        let (mut gone, stay): (Vec<Tab>, Vec<Tab>) =
            std::mem::take(&mut self.tabs).into_iter().partition(|t| ids.contains(&t.id));
        self.tabs = stay;
        self.mru.retain(|id| !ids.contains(id));
        let pair = self.pair.take_if(|pair| ids.contains(&pair.primary) || ids.contains(&pair.secondary));
        for tab in &mut gone {
            if let Some(group) = tab.group_id.take() {
                self.prune_empty_group(group);
            }
        }
        let mut activation = None;
        if self.active.is_some_and(|id| ids.contains(&id)) {
            self.active = None;
            activation = next.and_then(|next| self.activate(next, now));
        }
        let pair = pair.filter(|pair| ids.contains(&pair.primary) && ids.contains(&pair.secondary));
        (gone, pair, activation)
    }

    /// Tabs of another window, from `index` on (`None`: at the end). None of them is active yet. Pinned
    /// ones stay pinned, among the others that are.
    pub fn put(&mut self, tabs: Vec<Tab>, pair: Option<SplitView>, index: Option<usize>) {
        let at = index.unwrap_or(self.tabs.len()).min(self.tabs.len());
        for (i, mut tab) in tabs.into_iter().enumerate() {
            if tab.state == TabState::Active {
                tab.state = TabState::Background;
            }
            let pinned = self.pinned_count();
            let at = if tab.pinned { (at + i).min(pinned) } else { (at + i).max(pinned) };
            self.tabs.insert(at, tab);
        }
        self.keep_groups_together();
        if pair.is_some() {
            self.pair = pair;
        }
    }

    /// Pop the most recently closed tab and reinsert it (inactive).
    pub fn reopen_closed(&mut self, now: Instant) -> Option<TabId> {
        let closed = self.closed.pop_back()?;
        Some(self.restore(closed, now))
    }

    /// Reopen the closed tab at reverse index `rev_index` (0 = most recently closed).
    pub fn reopen_closed_at(&mut self, rev_index: usize, now: Instant) -> Option<TabId> {
        let len = self.closed.len();
        if rev_index >= len {
            return None;
        }
        let pos = len - 1 - rev_index;
        let closed = self.closed.remove(pos)?;
        Some(self.restore(closed, now))
    }

    fn restore(&mut self, closed: ClosedTab, now: Instant) -> TabId {
        let id = self.open(&closed.url, &closed.title, Placement::At(closed.index), closed.pinned, false, now);
        if let Some(tab) = self.get_mut(id) {
            tab.omnibox_draft = closed.omnibox_draft;
            tab.search_draft = closed.search_draft;
        }
        if let Some(group) = closed.group {
            let gid = group.id;
            if self.group(gid).is_none() {
                self.groups.push(TabGroup { collapsed: false, ..group });
            }
            self.set_tab_group(id, Some(gid));
        }
        id
    }

    /// Remember what is being typed in a tab (`None` once it is opened or given up). The last
    /// characters can arrive just after the tab was closed: they still belong to it.
    pub fn set_draft(&mut self, id: TabId, field: DraftField, text: Option<&str>) {
        let text = text.map(|t| cut(t, DRAFT_LIMIT).to_string());
        let (omnibox, search) = if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == id) {
            (&mut tab.omnibox_draft, &mut tab.search_draft)
        } else if let Some(tab) = self.closed.iter_mut().find(|t| t.id == id) {
            (&mut tab.omnibox_draft, &mut tab.search_draft)
        } else {
            return;
        };
        match field {
            DraftField::Omnibox => *omnibox = text,
            DraftField::Search => *search = text.filter(|t| !t.is_empty()),
        }
    }

    /// The tab went to another page. Returns whether something typed was dropped.
    pub fn clear_drafts(&mut self, id: TabId) -> bool {
        let Some(tab) = self.get_mut(id) else { return false };
        let omnibox = tab.omnibox_draft.take();
        let search = tab.search_draft.take();
        omnibox.is_some() || search.is_some()
    }

    /// Pin or unpin a tab, moving it to the boundary of the pinned group.
    pub fn set_pinned(&mut self, id: TabId, pinned: bool) -> bool {
        let Some(index) = self.index_of(id) else { return false };
        if self.tabs[index].pinned == pinned {
            return true;
        }
        let mut tab = self.tabs.remove(index);
        tab.pinned = pinned;
        let prev_group = if pinned { tab.group_id.take() } else { None };
        let boundary = self.pinned_count();
        self.tabs.insert(boundary, tab);
        if let Some(gid) = prev_group {
            self.prune_empty_group(gid);
        }
        true
    }

    /// The tab on screen counts as one in the background: its window is minimized. It stays the active
    /// one, and [`Self::activate`] brings it back.
    pub fn rest_active(&mut self, now: Instant) {
        if let Some(tab) = self.active.and_then(|id| self.get_mut(id)).filter(|t| t.state == TabState::Active) {
            tab.state = TabState::Background;
            tab.last_active_at = now;
        }
    }

    /// Half of a split view is gone from the screen. Nobody may have clicked in it for long, but it was
    /// seen until now.
    pub fn left_screen(&mut self, id: TabId, now: Instant) {
        if let Some(tab) = self.get_mut(id).filter(|t| t.state == TabState::Background) {
            tab.last_active_at = now;
            tab.forget_memory();
        }
    }

    /// The process that a tab shared with the one that goes can be its own now.
    fn ask_again(&mut self) {
        self.tabs.iter_mut().filter(|t| t.hidden_mb == Some(0.0)).for_each(|t| t.hidden_mb = None);
    }

    /// Mark a tab as sleeping. A tab that is on screen can never sleep.
    pub fn set_sleeping(&mut self, id: TabId) -> bool {
        match self.get_mut(id) {
            Some(tab) if tab.state == TabState::Background => {
                tab.state = TabState::Sleeping;
                tab.loading = false;
                tab.playing_audio = false;
                tab.typed = false;
                tab.typed_at = TypedAt::default();
                tab.stays_awake_until = None;
                tab.hidden_mb = None;
                self.ask_again();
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
        self.keep_groups_together();
        self.index_of(id) != Some(from)
    }

    /// Ids of every tab except `keep` that "Close Other Tabs" should close
    /// (pinned tabs are kept, like other browsers do).
    pub fn others_to_close(&self, keep: TabId) -> Vec<TabId> {
        self.tabs.iter().filter(|t| t.id != keep && !t.pinned).map(|t| t.id).collect()
    }

    /// Ids of every non-pinned tab strictly to the right of `id`.
    pub fn tabs_to_right_to_close(&self, id: TabId) -> Vec<TabId> {
        let Some(idx) = self.index_of(id) else {
            return Vec::new();
        };
        self.tabs[idx + 1..].iter().filter(|t| !t.pinned).map(|t| t.id).collect()
    }

    /// Close all non-pinned tabs strictly to the right of `id`, returning the
    /// closed tab ids in left-to-right order.
    pub fn close_tabs_to_right(&mut self, id: TabId) -> Vec<TabId> {
        let to_close = self.tabs_to_right_to_close(id);
        let now = Instant::now();
        for &tid in &to_close {
            self.close(tid, now);
        }
        to_close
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
            t.title = cut(title, TITLE_LIMIT).to_string();
        }
    }

    pub fn set_url(&mut self, id: TabId, url: &str) {
        if let Some(t) = self.get_mut(id)
            && t.url != url
        {
            t.url = url.to_string();
            t.left_at = None;
        }
    }

    pub fn set_loading(&mut self, id: TabId, loading: bool) {
        if let Some(t) = self.get_mut(id) {
            t.loading = loading;
            // Another page, or the same with more in it.
            t.forget_memory();
            t.loads = t.loads.wrapping_add(1);
        }
    }

    pub fn set_history(&mut self, id: TabId, back: bool, forward: bool) {
        if let Some(t) = self.get_mut(id) {
            t.update_nav_flags(back, forward);
        }
    }

    // ── Tab Groups ──────────────────────────────────────────────────────

    pub fn groups(&self) -> &[TabGroup] {
        &self.groups
    }

    pub fn group(&self, id: TabGroupId) -> Option<&TabGroup> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn create_group(
        &mut self,
        name: &str,
        color: TabGroupColor,
        initial_tab: Option<TabId>,
        pinned_to_bookmarks: bool,
    ) -> TabGroupId {
        let gid = self.next_group_id;
        self.next_group_id += 1;
        self.groups.push(TabGroup {
            id: gid,
            name: name.to_string(),
            color,
            collapsed: false,
            pinned_to_bookmarks,
        });
        if let Some(tid) = initial_tab {
            self.set_tab_group(tid, Some(gid));
            // The tab may have closed just before.
            self.prune_empty_group(gid);
        }
        gid
    }

    pub fn rename_group(&mut self, id: TabGroupId, name: &str) -> bool {
        if let Some(g) = self.groups.iter_mut().find(|g| g.id == id) {
            g.name = name.to_string();
            true
        } else {
            false
        }
    }

    pub fn set_group_color(&mut self, id: TabGroupId, color: TabGroupColor) -> bool {
        if let Some(g) = self.groups.iter_mut().find(|g| g.id == id) {
            g.color = color;
            true
        } else {
            false
        }
    }

    pub fn toggle_group_collapsed(&mut self, id: TabGroupId) -> Option<bool> {
        let g = self.groups.iter_mut().find(|g| g.id == id)?;
        g.collapsed = !g.collapsed;
        Some(g.collapsed)
    }

    pub fn set_group_pinned(&mut self, id: TabGroupId, pinned: bool) -> bool {
        if let Some(g) = self.groups.iter_mut().find(|g| g.id == id) {
            g.pinned_to_bookmarks = pinned;
            self.prune_empty_group(id);
            true
        } else {
            false
        }
    }

    pub fn set_tab_group(&mut self, tab_id: TabId, group_id: Option<TabGroupId>) -> bool {
        if self.index_of(tab_id).is_none() {
            return false;
        }
        if let Some(gid) = group_id
            && !self.groups.iter().any(|g| g.id == gid)
        {
            return false;
        }
        if group_id.is_some() && self.get(tab_id).is_some_and(|t| t.pinned) {
            self.set_pinned(tab_id, false);
        }
        let prev_group = {
            let Some(tab) = self.get_mut(tab_id) else { return false };
            let prev = tab.group_id;
            if prev == group_id {
                return true;
            }
            tab.group_id = group_id;
            prev
        };
        if let Some(old_gid) = prev_group {
            self.prune_empty_group(old_gid);
        }
        // It goes to the others of its group, on the side where it was: they don't come to it.
        let from = self.index_of(tab_id).unwrap_or(0);
        let mut others = (self.tabs.iter().enumerate())
            .filter(|(_, t)| group_id.is_some() && t.group_id == group_id && t.id != tab_id)
            .map(|(i, _)| i);
        if let Some(first) = others.next() {
            let last = others.next_back().unwrap_or(first);
            if from < first {
                self.move_tab(tab_id, first - 1);
            } else if from > last {
                self.move_tab(tab_id, last + 1);
            }
        }
        self.keep_groups_together();
        true
    }

    pub fn last_index_in_group(&self, group_id: TabGroupId) -> Option<usize> {
        self.tabs.iter().rposition(|t| t.group_id == Some(group_id))
    }

    pub fn move_tab_to_group(
        &mut self,
        id: TabId,
        group_id: Option<TabGroupId>,
        index: Option<usize>,
    ) -> bool {
        if self.index_of(id).is_none() {
            return false;
        }
        if let Some(gid) = group_id
            && self.group(gid).is_none()
        {
            return false;
        }
        if !self.set_tab_group(id, group_id) {
            return false;
        }
        if let Some(gid) = group_id
            && let Some(g) = self.groups.iter_mut().find(|g| g.id == gid)
            && g.collapsed
        {
            g.collapsed = false;
        }
        if let Some(to) = index {
            self.move_tab(id, to);
        } else if let Some(gid) = group_id
            && let Some(from) = self.index_of(id)
            && let Some(last_other) = self.tabs.iter().rposition(|t| t.id != id && t.group_id == Some(gid))
        {
            let target = if from < last_other { last_other } else { last_other + 1 };
            self.move_tab(id, target);
        }
        true
    }

    pub fn ungroup(&mut self, group_id: TabGroupId) -> bool {
        let Some(pos) = self.groups.iter().position(|g| g.id == group_id) else {
            return false;
        };
        self.groups.remove(pos);
        for tab in &mut self.tabs {
            if tab.group_id == Some(group_id) {
                tab.group_id = None;
            }
        }
        true
    }

    pub fn close_group_tabs(&mut self, group_id: TabGroupId, now: Instant) -> Vec<TabId> {
        if !self.groups.iter().any(|g| g.id == group_id) {
            return Vec::new();
        }
        let ids: Vec<TabId> =
            self.tabs.iter().filter(|t| t.group_id == Some(group_id)).map(|t| t.id).collect();
        for &tid in &ids {
            self.close(tid, now);
        }
        self.groups.retain(|g| g.id != group_id);
        ids
    }

    fn prune_empty_group(&mut self, group_id: TabGroupId) {
        if !self.tabs.iter().any(|t| t.group_id == Some(group_id)) {
            self.groups.retain(|g| g.id != group_id || g.pinned_to_bookmarks);
        }
    }

    // ── MRU Ctrl+Tab ────────────────────────────────────────────────────

    /// Returns the second-most-recent tab (the previously active tab), falling
    /// back to `next_id_after(active, true)` if fewer than 2 MRU entries exist.
    pub fn next_id_mru(&self) -> Option<TabId> {
        if self.mru.len() >= 2 {
            return Some(self.mru[self.mru.len() - 2]);
        }
        self.active.and_then(|a| self.next_id_after(a, true))
    }

    /// Returns the next tab for `Ctrl+Tab` / `Ctrl+Shift+Tab`. Uses MRU when
    /// `use_mru && forward`, otherwise sequential order via `next_id_after`.
    pub fn next_id_for_ctrl_tab(&self, forward: bool, use_mru: bool) -> Option<TabId> {
        if use_mru && forward {
            self.next_id_mru()
        } else {
            self.active.and_then(|a| self.next_id_after(a, forward))
        }
    }

    // ── Split View ──────────────────────────────────────────────────────

    /// The two tabs that belong together until the person ends it, or closes one of them.
    pub fn pair(&self) -> Option<SplitView> {
        self.pair
    }

    /// The pair while it is on the screen: with one of its tabs in front. Any other tab has the window
    /// alone, and so has a New Tab page, which the top bar draws in the whole of it.
    pub fn split_view(&self) -> Option<SplitView> {
        let pair = self.pair.filter(|pair| self.active.is_some_and(|id| pair.has(id)))?;
        let has_page = |id| self.get(id).is_some_and(|t| protocol::page_of(&t.url) != Some(InternalPage::NewTab));
        (has_page(pair.primary) && has_page(pair.secondary)).then_some(pair)
    }

    pub fn enter_split(
        &mut self,
        primary: TabId,
        secondary: TabId,
        orientation: SplitOrientation,
    ) -> bool {
        if primary == secondary || self.get(primary).is_none() || self.get(secondary).is_none() {
            return false;
        }
        self.pair = Some(SplitView { primary, secondary, ratio: 0.5, orientation });
        true
    }

    /// The tab to show beside `id`: the first one after it that `fits`, around the strip.
    pub fn split_partner(&self, id: TabId, fits: impl Fn(&Tab) -> bool) -> Option<TabId> {
        let at = self.index_of(id)?;
        self.tabs[at + 1..].iter().chain(&self.tabs[..at]).find(|t| fits(t)).map(|t| t.id)
    }

    pub fn exit_split(&mut self) -> bool {
        self.pair.take().is_some()
    }

    pub fn swap_split(&mut self) -> bool {
        let Some(sv) = self.pair.as_mut() else {
            return false;
        };
        std::mem::swap(&mut sv.primary, &mut sv.secondary);
        true
    }

    pub fn set_split_ratio(&mut self, ratio: f32) -> bool {
        if ratio.is_nan() {
            return false;
        }
        let Some(sv) = self.pair.as_mut() else {
            return false;
        };
        sv.ratio = ratio.clamp(0.25, 0.75);
        true
    }

    pub fn set_split_orientation(&mut self, orientation: SplitOrientation) -> bool {
        let Some(sv) = self.pair.as_mut() else {
            return false;
        };
        sv.orientation = orientation;
        true
    }

    pub fn is_in_split(&self, id: TabId) -> bool {
        self.split_view().is_some_and(|sv| sv.has(id))
    }

    // ── Tab Search ──────────────────────────────────────────────────────

    /// Case-insensitive substring search across open tabs (title, URL, and
    /// group name) and recently closed tabs (title and URL). An empty query
    /// returns all open tabs plus up to 10 most recently closed tabs.
    pub fn search(&self, query: &str) -> TabSearchResult {
        let q = query.trim().to_lowercase();
        let open = self
            .tabs
            .iter()
            .filter_map(|tab| {
                let group = tab.group_id.and_then(|gid| self.group(gid));
                let matches = q.is_empty()
                    || tab.title.to_lowercase().contains(&q)
                    || tab.url.to_lowercase().contains(&q)
                    || group.is_some_and(|g| g.name.to_lowercase().contains(&q));
                matches.then(|| OpenTabMatch {
                    id: tab.id,
                    title: tab.title.clone(),
                    url: tab.url.clone(),
                    active: self.active == Some(tab.id),
                    sleeping: tab.state == TabState::Sleeping,
                    playing_audio: tab.playing_audio,
                    muted: tab.muted,
                    pinned: tab.pinned,
                    group_name: group.map(|g| g.name.clone()),
                    group_color: group.map(|g| g.color),
                    favicon: tab.favicon.clone(),
                })
            })
            .collect();

        let closed_limit = if q.is_empty() { 10 } else { CLOSED_STACK_LIMIT };
        let closed = self
            .closed
            .iter()
            .rev()
            .enumerate()
            .filter(|(_, c)| {
                q.is_empty()
                    || c.title.to_lowercase().contains(&q)
                    || c.url.to_lowercase().contains(&q)
            })
            .take(closed_limit)
            .map(|(index, c)| ClosedTabMatch {
                index,
                title: c.title.clone(),
                url: c.url.clone(),
            })
            .collect();

        TabSearchResult { open, closed }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// The strip in letters: `P` pinned, a digit for the group, `.` for none.
    fn strip(m: &TabManager) -> String {
        let place = |t: &Tab| match t.group_id {
            Some(g) => g.to_string(),
            None if t.pinned => "P".into(),
            None => ".".into(),
        };
        m.tabs().iter().map(place).collect()
    }

    #[test]
    fn the_places_where_somebody_wrote_are_known_by_their_address() {
        let mut typed = TypedAt::default();
        assert!(!typed.has("https://a.test/form"));
        typed.note("https://a.test/form");
        typed.note("https://a.test/form");
        assert!(typed.has("https://a.test/form") && !typed.has("https://a.test/other"));
        assert_eq!(typed.0.len(), 1);
        for i in 0..TAB_HISTORY_LIMIT {
            typed.note(&format!("https://b.test/{i}"));
        }
        assert_eq!(typed.0.len(), TAB_HISTORY_LIMIT);
        assert!(!typed.has("https://a.test/form") && typed.has("https://b.test/0"), "the oldest one goes");
        typed.note("https://b.test/0");
        assert!(typed.visit("https://b.test/1") && !typed.visit("https://a.test/form"));
        typed.note("https://c.test/");
        assert!(typed.has("https://b.test/0") && typed.has("https://b.test/1"), "but not one that was used again");
        assert!(!typed.has("https://b.test/2"));
    }

    /// Whatever a person does with tabs, and however fast, the strip stays in order.
    #[test]
    fn tabs_that_go_to_another_window_stay_what_they_are() {
        let now = Instant::now();
        let mut from = TabManager::of_window();
        let ids = ["a", "b", "c", "d"]
            .map(|name| from.open(&format!("https://{name}.test/"), name, Placement::End, name == "a", false, now));
        let [a, b, c, d] = ids;
        from.activate(b, now);
        let group = from.create_group("g", TabGroupColor::Blue, Some(b), false);
        assert!(from.set_tab_group(c, Some(group)));
        from.get_mut(b).unwrap().push_history("https://old.test/", "https://b.test/");
        let mut to = TabManager::of_window();
        let x = to.open("https://x.test/", "x", Placement::End, true, false, now);
        let y = to.open("https://y.test/", "y", Placement::End, false, false, now);
        assert!(!ids.contains(&x) && !ids.contains(&y));
        to.activate(y, now);

        // Out of its group, with its history. The one on its right takes its place, and nothing was closed.
        assert_eq!(from.leaves_with(b), [b]);
        let (tabs, pair, next) = from.take(&[b], now);
        assert_eq!((pair, next.map(|act| act.current), from.closed_count()), (None, Some(c), 0));
        assert!(from.group(group).is_some());
        to.put(tabs, pair, Some(0));
        let order = |m: &TabManager| m.tabs().iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!((order(&to), to.active_id()), (vec![x, b, y], Some(y)));
        let moved = to.get(b).unwrap();
        assert_eq!((moved.group_id, moved.back_stack.len(), moved.state), (None, 1, TabState::Background));

        // The last one of a group takes the group with it. A pinned one stays pinned.
        let (tabs, ..) = from.take(&[c], now);
        assert!(from.group(group).is_none());
        to.put(tabs, None, None);
        let (tabs, ..) = from.take(&[a], now);
        to.put(tabs, None, None);
        assert_eq!(order(&to), [x, a, b, y, c]);
        assert!(to.get(a).unwrap().pinned);

        // The last tab leaves nothing to show.
        assert_eq!(from.active_id(), Some(d));
        let (tabs, _, next) = from.take(&[d], now);
        assert!(from.is_empty() && next.is_none() && from.active_id().is_none());
        // A pair goes as one, also while another tab is in front.
        to.put(tabs, None, None);
        assert!(to.enter_split(c, d, SplitOrientation::Vertical));
        to.activate(x, now);
        assert_eq!(to.leaves_with(d), [c, d]);
        let (tabs, pair, next) = to.take(&[c, d], now);
        assert_eq!((next, to.pair()), (None, None));
        from.put(tabs, pair, Some(9));
        from.activate(d, now);
        assert!(from.split_view().is_some_and(|sv| (sv.primary, sv.secondary) == (c, d)));
    }

    #[test]
    fn any_order_of_actions_keeps_the_strip_whole() {
        let now = Instant::now();
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut below = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n.max(1) as u64) as usize
        };
        let mut m = TabManager::new();
        for step in 0..20_000 {
            let any = |m: &TabManager, n: usize| m.tabs().get(n % m.len().max(1)).map_or(0, |t| t.id);
            let a = any(&m, below(99));
            let b = any(&m, below(99));
            let group = m.groups().get(below(4)).map(|g| g.id);
            match below(17) {
                0 | 1 => {
                    let place = [Placement::End, Placement::AfterActive, Placement::After(a), Placement::At(below(30))][below(4)];
                    let id = m.open("https://a.test", "", place, below(6) == 0, below(3) == 0, now);
                    if below(2) == 0 {
                        m.activate(id, now);
                    }
                }
                2 | 3 => drop(m.close(a, now)),
                4 => drop(m.reopen_closed(now)),
                5 => drop(m.reopen_closed_at(below(30), now)),
                6 => drop(m.activate(a, now)),
                7 => drop(m.set_pinned(a, below(2) == 0)),
                8 => drop(m.move_tab(a, below(30))),
                9 => drop(m.create_group("g", TabGroupColor::Red, Some(a), below(5) == 0)),
                10 => drop(m.set_tab_group(a, group)),
                11 => drop(m.move_tab_to_group(a, group, (below(2) == 0).then(|| below(30)))),
                12 => drop(group.map(|g| m.toggle_group_collapsed(g))),
                13 => drop(group.map(|g| if below(2) == 0 { m.ungroup(g) } else { !m.close_group_tabs(g, now).is_empty() })),
                14 => drop(m.enter_split(a, b, SplitOrientation::Vertical)),
                15 => drop(m.set_sleeping(a)),
                _ => drop(m.close_tabs_to_right(a)),
            }
            let shown = strip(&m);
            let mut runs: Vec<char> = shown.chars().collect();
            runs.dedup();
            let groups: Vec<char> = runs.iter().copied().filter(|c| c.is_ascii_digit()).collect();
            if m.groups().iter().all(|g| g.id < 10) {
                let mut once = groups.clone();
                once.sort_unstable();
                once.dedup();
                assert_eq!(once.len(), groups.len(), "step {step}: a group in two pieces, {shown}");
            }
            let pinned = m.tabs().iter().take_while(|t| t.pinned).count();
            assert!(m.tabs()[pinned..].iter().all(|t| !t.pinned), "step {step}: {shown}");
            assert!(m.tabs().iter().all(|t| !(t.pinned && t.group_id.is_some())), "step {step}: {shown}");
            for t in m.tabs() {
                assert!(t.group_id.is_none_or(|g| m.group(g).is_some()), "step {step}: a group that is gone");
                assert_eq!(t.state == TabState::Active, m.active_id() == Some(t.id), "step {step}: {t:?}");
            }
            for g in m.groups() {
                assert!(g.pinned_to_bookmarks || m.tabs().iter().any(|t| t.group_id == Some(g.id)), "step {step}: {g:?}");
            }
            assert!(m.active_id().is_none_or(|id| m.get(id).is_some()), "step {step}");
            assert!(m.pair().is_none_or(|s| m.get(s.primary).is_some() && m.get(s.secondary).is_some()), "step {step}");
            assert!(m.next_id_mru().is_none_or(|id| m.get(id).is_some()), "step {step}");
        }
    }

    #[test]
    fn a_new_tab_never_lands_between_the_tabs_of_a_group() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|url| open(&mut m, url, now));
        let g = m.create_group("g", TabGroupColor::Red, Some(b), false);
        m.set_tab_group(d, Some(g));
        assert_eq!(strip(&m), ".11.", "d went to b");
        m.activate(b, now);
        m.open("settings", "", Placement::AfterActive, false, false, now);
        assert_eq!(strip(&m), ".11..", "a page of ours is of no group");
        m.open("link", "", Placement::After(b), false, false, now);
        assert_eq!(strip(&m), ".111..", "a link opened from the group is");
        m.set_tab_group(b, None);
        assert_eq!(strip(&m), "..11..", "b left where it was, on the side");
        assert_eq!((m.index_of(a), m.index_of(b)), (Some(0), Some(1)));
        m.move_tab(c, 3);
        assert_eq!(strip(&m), "..11..", "and nothing is dropped between them");
        assert_eq!(m.index_of(c), Some(4));
    }

    #[test]
    fn a_tab_comes_back_to_its_group() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let [_, b, c, _] = ["a", "b", "c", "d"].map(|url| open(&mut m, url, now));
        let g = m.create_group("work", TabGroupColor::Teal, Some(b), false);
        m.set_tab_group(c, Some(g));
        m.close(b, now);
        let b = m.reopen_closed(now).unwrap();
        assert_eq!((strip(&m), m.index_of(b)), (".11.".into(), Some(1)));
        // The group ends with its last tab, and comes back with the first one of them.
        m.toggle_group_collapsed(g);
        m.close_group_tabs(g, now);
        assert!(m.groups().is_empty());
        m.reopen_closed(now);
        let back = m.groups()[0].clone();
        assert_eq!((back.name.as_str(), back.color, back.collapsed), ("work", TabGroupColor::Teal, false));
        m.reopen_closed(now);
        assert_eq!(strip(&m), ".11.");
    }

    #[test]
    fn half_of_a_split_view_is_hidden_from_when_it_leaves_the_screen() {
        let start = Instant::now();
        let later = start + Duration::from_secs(3600);
        let mut m = TabManager::new();
        let [a, b] = ["a", "b"].map(|url| open(&mut m, url, start));
        m.activate(a, start);
        m.enter_split(a, b, SplitOrientation::Horizontal);
        m.get_mut(b).unwrap().hidden_mb = Some(300.0);
        m.exit_split();
        [a, b].iter().for_each(|&id| m.left_screen(id, later));
        assert_eq!((m.get(b).unwrap().last_active_at, m.get(b).unwrap().hidden_mb), (later, None));
        assert_eq!(m.get(a).unwrap().last_active_at, start, "the active one is still there");

        let tab = m.get_mut(b).unwrap();
        for left in [None, None, Some(0.0)] {
            tab.keep_memory(None);
            assert_eq!(tab.hidden_mb, left, "asked three times, then no more");
        }
        tab.forget_memory();
        tab.keep_memory(None);
        assert_eq!(tab.hidden_mb, None);
    }

    #[test]
    fn the_other_half_of_a_split_view_stays_on_screen() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|url| open(&mut m, url, now));
        m.activate(a, now);
        m.enter_split(a, d, SplitOrientation::Horizontal);
        assert_eq!(m.close(a, now).unwrap().activation.unwrap().current, d);
        assert_eq!(m.split_view(), None);
        // Without one: the nearest tab that the strip shows.
        let g = m.create_group("g", TabGroupColor::Red, Some(c), false);
        m.toggle_group_collapsed(g);
        assert_eq!(m.next_after_closing(&[d]), Some(b), "not the one in the collapsed group");
        assert_eq!(m.next_after_closing(&[d, b]), Some(c), "but it is better than none");
        assert_eq!(m.next_after_closing(&[d, b, c]), None);
        let page = |t: &Tab| t.url != "c";
        assert_eq!((m.split_partner(b, page), m.split_partner(d, page)), (Some(d), Some(b)));
        assert_eq!(m.split_partner(b, |_| false), None);
    }

    fn open(m: &mut TabManager, url: &str, now: Instant) -> TabId {
        m.open(url, url, Placement::End, false, false, now)
    }

    #[test]
    fn a_click_on_the_open_tab_goes_to_the_top_and_the_third_goes_back() {
        let mut m = TabManager::default();
        let id = open(&mut m, "https://a.test/", Instant::now());
        let mut click = |y| m.get_mut(id).unwrap().clicked_again(y);
        assert_eq!(click(0.0), None, "nothing to do at the top");
        assert_eq!(click(1840.5), Some(0.0));
        assert_eq!(click(0.0), None, "one too many");
        assert_eq!(click(0.0), Some(1840.5));
        // Back there, it starts again, and so does whoever scrolled in between.
        assert_eq!(click(1840.5), Some(0.0));
        assert_eq!(click(300.0), Some(0.0));
        assert_eq!((click(0.0), click(0.0), click(0.0)), (None, Some(300.0), None));
        // Another page has nothing to go back to.
        assert_eq!(click(500.0), Some(0.0));
        m.set_url(id, "https://a.test/other");
        let mut click = |y| m.get_mut(id).unwrap().clicked_again(y);
        assert_eq!((click(0.0), click(0.0)), (None, None));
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
    fn close_tabs_to_right_closes_only_unpinned_right_neighbours() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        let c = open(&mut m, "c", now);
        let d = open(&mut m, "d", now);
        let e = open(&mut m, "e", now);
        m.set_pinned(a, true);
        m.set_pinned(b, true);
        m.activate(e, now);

        // Order: [a(pin), b(pin), c, d, e]. Right of `a` skips pinned `b`.
        assert_eq!(m.tabs_to_right_to_close(a), vec![c, d, e]);
        // Right of `c` closes `d` and `e`, leaving [a, b, c] and moving active to `c`.
        let closed = m.close_tabs_to_right(c);
        assert_eq!(closed, vec![d, e]);
        assert_eq!(m.tabs().iter().map(|t| t.id).collect::<Vec<_>>(), vec![a, b, c]);
        assert_eq!(m.active_id(), Some(c));
        // Right of rightmost tab or unknown tab closes nothing.
        assert!(m.close_tabs_to_right(c).is_empty());
        assert!(m.close_tabs_to_right(999).is_empty());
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

        // The window of an installed site, minimized: its only tab sleeps and comes back.
        m.rest_active(now);
        assert!(m.set_sleeping(b));
        m.rest_active(now);
        assert_eq!((m.active_id(), m.get(b).unwrap().state), (Some(b), TabState::Sleeping));
        let act = m.activate(b, now).unwrap();
        assert!(act.needs_wake && act.previous.is_none());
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

    #[test]
    fn unified_history_home_settings_back_and_forward() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let id = open(&mut m, "gunwale://newtab", now);
        let t = m.get_mut(id).unwrap();
        t.push_history("gunwale://newtab", "gunwale://settings");
        t.url = "gunwale://settings".into();
        t.update_nav_flags(false, false);
        assert!(t.can_go_back);
        assert!(!t.can_go_forward);

        let dest = t.pop_back().unwrap();
        assert_eq!(dest, "gunwale://newtab");
        t.url = dest;
        t.update_nav_flags(false, false);
        assert!(!t.can_go_back);
        assert!(t.can_go_forward);

        let fwd = t.pop_forward().unwrap();
        assert_eq!(fwd, "gunwale://settings");
        t.url = fwd;
        t.update_nav_flags(false, false);
        assert!(t.can_go_back);
        assert!(!t.can_go_forward);
    }

    #[test]
    fn unified_history_home_site_settings_round_trip() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let id = open(&mut m, "gunwale://newtab", now);
        let t = m.get_mut(id).unwrap();
        t.push_history("gunwale://newtab", "https://example.com/");
        t.url = "https://example.com/".into();
        t.push_history("https://example.com/", "gunwale://settings");
        t.url = "gunwale://settings".into();
        assert_eq!(t.pop_back().as_deref(), Some("https://example.com/"));
        t.url = "https://example.com/".into();
        assert_eq!(t.pop_back().as_deref(), Some("gunwale://newtab"));
        t.url = "gunwale://newtab".into();
        assert_eq!(t.pop_back(), None);
        assert_eq!(t.forward_stack, vec!["gunwale://settings", "https://example.com/"]);
        assert_eq!(t.pop_forward().as_deref(), Some("https://example.com/"));
        t.url = "https://example.com/".into();
        t.push_history("https://example.com/", "https://github.com/");
        assert!(t.forward_stack.is_empty(), "new navigation clears forward stack");
    }

    #[test]
    fn unified_history_stack_is_bounded() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let id = open(&mut m, "https://start.example/", now);
        let t = m.get_mut(id).unwrap();
        for i in 0..(TAB_HISTORY_LIMIT + 25) {
            let from = format!("https://example.com/{i}");
            let to = format!("https://example.com/{}", i + 1);
            t.push_history(&from, &to);
            t.url = to;
        }
        assert_eq!(t.back_stack.len(), TAB_HISTORY_LIMIT);
    }

    #[test]
    fn tab_groups_lifecycle_and_auto_prune() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "https://a.example", now);
        let b = open(&mut m, "https://b.example", now);
        let c = open(&mut m, "https://c.example", now);

        // Pinning then grouping unpins the tab cleanly.
        assert!(m.set_pinned(a, true));
        let g1 = m.create_group("Work", TabGroupColor::Blue, Some(a), false);
        assert!(!m.get(a).unwrap().pinned);
        assert_eq!(m.get(a).unwrap().group_id, Some(g1));
        assert_eq!(m.groups().len(), 1);
        assert_eq!(m.group(g1).unwrap().name, "Work");
        assert_eq!(m.group(g1).unwrap().color, TabGroupColor::Blue);
        assert!(!m.group(g1).unwrap().collapsed);
        assert!(!m.group(g1).unwrap().pinned_to_bookmarks);

        // Rename, recolor, collapse, pin to bookmarks.
        assert!(m.rename_group(g1, "Research"));
        assert_eq!(m.group(g1).unwrap().name, "Research");
        assert!(!m.rename_group(999, "Nope"));

        assert!(m.set_group_color(g1, TabGroupColor::Teal));
        assert_eq!(m.group(g1).unwrap().color, TabGroupColor::Teal);
        assert!(!m.set_group_color(999, TabGroupColor::Red));

        assert_eq!(m.toggle_group_collapsed(g1), Some(true));
        assert_eq!(m.toggle_group_collapsed(g1), Some(false));
        assert_eq!(m.toggle_group_collapsed(999), None);

        assert!(m.set_group_pinned(g1, true));
        assert!(m.group(g1).unwrap().pinned_to_bookmarks);
        assert!(!m.set_group_pinned(999, true));

        // Add b to g1, then remove both a and b: pinned group stays alive when empty.
        assert!(m.set_tab_group(b, Some(g1)));
        assert!(!m.set_tab_group(999, Some(g1)));
        assert!(!m.set_tab_group(b, Some(999)));
        assert!(m.set_tab_group(a, None));
        assert!(m.set_tab_group(b, None));
        assert!(m.group(g1).is_some(), "pinned_to_bookmarks group should not auto-prune");

        // Unpinned group auto-prunes when its last tab leaves.
        let g2 = m.create_group("Temp", TabGroupColor::Orange, Some(a), false);
        assert!(m.set_tab_group(a, Some(g1)));
        assert!(m.group(g2).is_none(), "empty unpinned group should auto-prune when tab moves out");

        // Unpinned group auto-prunes when its last tab closes.
        let g3 = m.create_group("Ephemeral", TabGroupColor::Pink, Some(b), false);
        assert!(m.set_tab_group(c, Some(g3)));
        m.close(b, now);
        assert!(m.group(g3).is_some(), "still has tab c");
        m.close(c, now);
        assert!(m.group(g3).is_none(), "last tab closed should auto-prune group");
    }

    #[test]
    fn tab_groups_ungroup_and_close_group_tabs() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "https://a.example", now);
        let b = open(&mut m, "https://b.example", now);
        let c = open(&mut m, "https://c.example", now);
        let d = open(&mut m, "https://d.example", now);

        let g1 = m.create_group("Docs", TabGroupColor::Purple, Some(a), false);
        assert!(m.set_tab_group(b, Some(g1)));
        assert!(m.ungroup(g1));
        assert!(!m.ungroup(g1));
        assert!(m.group(g1).is_none());
        assert_eq!(m.get(a).unwrap().group_id, None);
        assert_eq!(m.get(b).unwrap().group_id, None);

        // close_group_tabs closes member tabs and removes group even if pinned_to_bookmarks.
        let g2 = m.create_group("Saved", TabGroupColor::Green, Some(b), true);
        assert!(m.set_tab_group(c, Some(g2)));
        let closed = m.close_group_tabs(g2, now);
        assert_eq!(closed, vec![b, c]);
        assert!(m.group(g2).is_none());
        assert!(m.get(b).is_none());
        assert!(m.get(c).is_none());
        assert!(m.get(a).is_some());
        assert!(m.get(d).is_some());
        assert!(m.close_group_tabs(999, now).is_empty());
    }

    #[test]
    fn move_tab_to_group_handles_drag_in_out_contiguous_and_expand() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "https://a.example", now);
        let b = open(&mut m, "https://b.example", now);
        let c = open(&mut m, "https://c.example", now);
        let d = open(&mut m, "https://d.example", now);

        let g1 = m.create_group("Work", TabGroupColor::Blue, Some(b), false);
        assert_eq!(m.last_index_in_group(g1), Some(1));
        assert_eq!(m.last_index_in_group(999), None);

        // Collapse g1, then drag d (after group) into g1 with index=None:
        // should expand g1 and move d right after b so group stays contiguous.
        assert_eq!(m.toggle_group_collapsed(g1), Some(true));
        assert!(m.move_tab_to_group(d, Some(g1), None));
        assert!(!m.group(g1).unwrap().collapsed, "collapsed group expands on drop");
        assert_eq!(m.get(d).unwrap().group_id, Some(g1));
        assert_eq!(m.tabs().iter().map(|t| t.id).collect::<Vec<_>>(), vec![a, b, d, c]);
        assert_eq!(m.last_index_in_group(g1), Some(2));

        // Drag a (before group) into g1 with index=None -> moves right after d.
        assert!(m.move_tab_to_group(a, Some(g1), None));
        assert_eq!(m.get(a).unwrap().group_id, Some(g1));
        assert_eq!(m.tabs().iter().map(|t| t.id).collect::<Vec<_>>(), vec![b, d, a, c]);
        assert_eq!(m.last_index_in_group(g1), Some(2));

        // Drag d out of group to index 3.
        assert!(m.move_tab_to_group(d, None, Some(3)));
        assert_eq!(m.get(d).unwrap().group_id, None);
        assert_eq!(m.tabs().iter().map(|t| t.id).collect::<Vec<_>>(), vec![b, a, c, d]);

        // Drag pinned tab into group -> unpins and places contiguously.
        assert!(m.set_pinned(c, true));
        assert!(m.move_tab_to_group(c, Some(g1), None));
        assert!(!m.get(c).unwrap().pinned);
        assert_eq!(m.get(c).unwrap().group_id, Some(g1));
        assert_eq!(m.tabs().iter().map(|t| t.id).collect::<Vec<_>>(), vec![b, a, c, d]);

        // Invalid tab or invalid group returns false without mutating.
        assert!(!m.move_tab_to_group(999, Some(g1), None));
        assert!(!m.move_tab_to_group(d, Some(999), None));
        assert_eq!(m.get(d).unwrap().group_id, None);
    }

    #[test]
    fn a_tab_that_goes_to_sleep_makes_way_for_one_that_is_awake() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = m.open("a", "a", Placement::End, false, false, now);
        assert_eq!(m.next_when_sleeping(), None);
        m.activate(a, now);
        assert_eq!(m.next_when_sleeping(), None, "no other tab");
        let restored = m.open("r", "r", Placement::End, false, true, now);
        assert_eq!(m.next_when_sleeping(), Some(restored), "never used, but there is no other");
        let b = m.open("b", "b", Placement::End, false, false, now);
        let c = m.open("c", "c", Placement::End, false, false, now);
        for id in [b, c, a] {
            m.activate(id, now);
        }
        assert_eq!(m.next_when_sleeping(), Some(c), "the one before");
        m.set_sleeping(c);
        assert_eq!(m.next_when_sleeping(), Some(b), "no page is loaded for it");
        m.set_sleeping(b);
        assert_eq!(m.next_when_sleeping(), Some(c), "all of them sleep: the one before");
    }

    #[test]
    fn mru_ctrl_tab_toggles_between_two_most_recent() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        let c = open(&mut m, "c", now);

        // With only 1 MRU entry, falls back to next_id_after(active, true).
        m.activate(a, now);
        assert_eq!(m.next_id_mru(), Some(b));
        assert_eq!(m.next_id_for_ctrl_tab(true, true), Some(b));

        // Activate c so MRU is [a, c]. Ctrl+Tab (MRU) toggles c <-> a.
        m.activate(c, now);
        assert_eq!(m.next_id_for_ctrl_tab(true, true), Some(a));
        m.activate(a, now);
        assert_eq!(m.next_id_for_ctrl_tab(true, true), Some(c));

        // Sequential Ctrl+Tab (use_mru = false) and reverse Ctrl+Shift+Tab (forward = false).
        assert_eq!(m.next_id_for_ctrl_tab(true, false), Some(b));
        assert_eq!(m.next_id_for_ctrl_tab(false, true), Some(c));
        assert_eq!(m.next_id_for_ctrl_tab(false, false), Some(c));

        // Closing a tab prunes it from MRU.
        m.activate(b, now); // MRU: [c, a, b]
        m.close(a, now); // MRU: [c, b]
        assert_eq!(m.next_id_mru(), Some(c));
    }

    #[test]
    fn a_split_view_waits_while_another_tab_has_the_window() {
        let now = Instant::now();
        let later = |secs| now + Duration::from_secs(secs);
        let mut m = TabManager::new();
        let [c, a, b] = ["c", "a", "b"].map(|url| open(&mut m, url, now));
        m.activate(a, now);
        assert!(m.enter_split(a, b, SplitOrientation::Horizontal) && m.set_split_ratio(0.3));
        let pair = m.split_view();
        assert!(pair.is_some());

        // A tab that is open, a new one, and back by either half.
        m.activate(c, later(10));
        assert_eq!((m.split_view(), m.pair(), m.is_in_split(a)), (None, pair, false));
        // Both were on the screen until then: the page beside the active one is not older.
        assert_eq!([a, b].map(|id| m.get(id).unwrap().last_active_at), [later(10); 2]);
        m.activate(b, later(20));
        assert_eq!(m.split_view(), pair);
        let new = m.open("gunwale://newtab", "", Placement::End, false, false, later(30));
        m.activate(new, later(30));
        assert_eq!(m.split_view(), None);
        m.close(new, later(40));
        assert_eq!(m.split_view(), pair, "the nearest tab is one of the two");

        // The New Tab page takes the whole window, and gives it back.
        m.set_url(b, "gunwale://newtab");
        assert_eq!((m.split_view(), m.pair()), (None, pair));
        m.set_url(b, "b");
        assert_eq!(m.split_view(), pair);

        // Only one of the two, or the person, ends it.
        m.activate(c, later(50));
        m.close(a, later(60));
        assert_eq!(m.pair(), None);
    }

    #[test]
    fn split_view_lifecycle_and_auto_exit_on_close() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        let c = open(&mut m, "c", now);
        m.activate(a, now);

        assert_eq!(m.split_view(), None);
        assert!(!m.enter_split(a, a, SplitOrientation::Horizontal));
        assert!(!m.enter_split(a, 999, SplitOrientation::Horizontal));
        assert!(!m.swap_split());
        assert!(!m.set_split_ratio(0.6));
        assert!(!m.set_split_orientation(SplitOrientation::Vertical));
        assert!(!m.exit_split());

        assert!(m.enter_split(a, b, SplitOrientation::Horizontal));
        assert_eq!(
            m.split_view(),
            Some(SplitView {
                primary: a,
                secondary: b,
                ratio: 0.5,
                orientation: SplitOrientation::Horizontal,
            })
        );
        assert!(m.is_in_split(a));
        assert!(m.is_in_split(b));
        assert!(!m.is_in_split(c));

        // Ratio clamps to 0.25..=0.75 and rejects NaN.
        assert!(m.set_split_ratio(0.1));
        assert_eq!(m.split_view().unwrap().ratio, 0.25);
        assert!(m.set_split_ratio(0.95));
        assert_eq!(m.split_view().unwrap().ratio, 0.75);
        assert!(!m.set_split_ratio(f32::NAN));
        assert_eq!(m.split_view().unwrap().ratio, 0.75);

        // Swap and orientation change.
        assert!(m.swap_split());
        assert_eq!(m.split_view().unwrap().primary, b);
        assert_eq!(m.split_view().unwrap().secondary, a);
        assert!(m.set_split_orientation(SplitOrientation::Vertical));
        assert_eq!(m.split_view().unwrap().orientation, SplitOrientation::Vertical);

        // Closing unrelated tab keeps split active.
        m.close(c, now);
        assert!(m.split_view().is_some());

        // Closing secondary (or primary) auto-exits split.
        m.close(a, now);
        assert_eq!(m.split_view(), None);
        assert!(!m.is_in_split(b));

        // Explicit exit_split works too.
        let d = open(&mut m, "d", now);
        assert!(m.enter_split(b, d, SplitOrientation::Horizontal));
        assert!(m.exit_split());
        assert_eq!(m.pair(), None);
    }

    #[test]
    fn tab_search_open_closed_group_and_reopen_at() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let t1 = m.open("https://rust-lang.org", "Rust Language", Placement::End, false, false, now);
        let t2 = m.open("https://github.com/org/repo", "Project Repo", Placement::End, false, false, now);
        let t3 = m.open("https://news.ycombinator.com", "Hacker News", Placement::End, false, true, now);
        m.activate(t1, now);
        m.get_mut(t1).unwrap().playing_audio = true;
        m.get_mut(t1).unwrap().favicon = Some("fav-rust".into());
        let g = m.create_group("Engineering", TabGroupColor::Blue, Some(t2), false);
        assert_eq!(m.get(t2).unwrap().group_id, Some(g));

        // Create 12 closed tabs to verify empty query caps closed results at 10 (most recent first).
        for i in 0..12 {
            let id = m.open(
                &format!("https://archive.example/{i}"),
                &format!("Archived Page {i}"),
                Placement::End,
                false,
                false,
                now,
            );
            m.close(id, now);
        }
        assert_eq!(m.closed_tabs().len(), 12);

        let all = m.search("");
        assert_eq!(all.open.len(), 3);
        assert_eq!(all.closed.len(), 10);
        assert_eq!(all.closed[0].index, 0);
        assert_eq!(all.closed[0].title, "Archived Page 11");
        assert_eq!(all.closed[9].index, 9);
        assert_eq!(all.closed[9].title, "Archived Page 2");

        // Verify OpenTabMatch metadata.
        let m1 = all.open.iter().find(|o| o.id == t1).unwrap();
        assert!(m1.active);
        assert!(!m1.sleeping);
        assert!(m1.playing_audio);
        assert_eq!(m1.favicon.as_deref(), Some("fav-rust"));
        let m2 = all.open.iter().find(|o| o.id == t2).unwrap();
        assert_eq!(m2.group_name.as_deref(), Some("Engineering"));
        assert_eq!(m2.group_color, Some(TabGroupColor::Blue));
        let m3 = all.open.iter().find(|o| o.id == t3).unwrap();
        assert!(m3.sleeping);

        // Case-insensitive match by group name.
        let by_group = m.search("engineer");
        assert_eq!(by_group.open.len(), 1);
        assert_eq!(by_group.open[0].id, t2);
        assert!(by_group.closed.is_empty());

        // Case-insensitive match by URL + closed tab title.
        let by_url = m.search("RUST-LANG");
        assert_eq!(by_url.open.len(), 1);
        assert_eq!(by_url.open[0].id, t1);

        let by_closed = m.search("page 5");
        assert!(by_closed.open.is_empty());
        assert_eq!(by_closed.closed.len(), 1);
        assert_eq!(by_closed.closed[0].title, "Archived Page 5");
        // Page 5 is rev_index = 11 - 5 = 6.
        let rev_idx = by_closed.closed[0].index;
        assert_eq!(rev_idx, 6);

        let reopened = m.reopen_closed_at(rev_idx, now).unwrap();
        assert_eq!(m.get(reopened).unwrap().title, "Archived Page 5");
        assert_eq!(m.closed_tabs().len(), 11);
        assert!(m.reopen_closed_at(99, now).is_none());
    }

    #[test]
    fn fifty_tab_churn_keeps_bounded_capacity_and_no_leaks() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let anchor = open(&mut m, "https://anchor.example/", now);
        m.activate(anchor, now);
        let mut ids = Vec::with_capacity(50);
        for i in 0..50 {
            let id = open(&mut m, &format!("https://churn{i}.example/"), now);
            m.activate(id, now);
            ids.push(id);
        }
        assert_eq!(m.len(), 51);
        for id in ids {
            assert!(m.close(id, now).is_some());
        }
        assert_eq!(m.len(), 1);
        assert_eq!(m.active_id(), Some(anchor));
        assert!(m.closed_count() <= CLOSED_STACK_LIMIT);
        assert!(m.tabs.capacity() <= 16, "tabs capacity not shrunk: {}", m.tabs.capacity());
        assert!(m.mru.capacity() <= 16, "mru capacity not shrunk: {}", m.mru.capacity());
        assert_eq!(m.mru, vec![anchor]);
    }

    #[test]
    fn dropping_the_current_address_leaves_no_trace_of_it() {
        let mut m = TabManager::new();
        let id = m.open("https://a.test/file.zip", "", Placement::End, false, true, Instant::now());
        let t = m.get_mut(id).unwrap();
        assert_eq!(t.drop_current(), None);
        t.push_history("https://a.test/", "https://a.test/file.zip");
        assert_eq!(t.drop_current().as_deref(), Some("https://a.test/"));
        assert!(t.back_stack.is_empty() && t.forward_stack.is_empty() && t.back_url.is_none());
    }

    #[test]
    fn huge_titles_are_cut_between_characters() {
        let mut m = TabManager::new();
        let id = m.open("https://a.example/", "", Placement::End, false, true, Instant::now());
        m.set_title(id, &"é".repeat(1_000_000));
        assert_eq!(m.get(id).map(|t| t.title.len()), Some(TITLE_LIMIT));
        assert_eq!(cut("aé", 2), "a");
        assert_eq!(cut("short", 100), "short");
    }

    fn drafts(m: &TabManager, id: TabId) -> (Option<&str>, Option<&str>) {
        m.get(id).map_or((None, None), |t| (t.omnibox_draft.as_deref(), t.search_draft.as_deref()))
    }

    #[test]
    fn drafts_stay_with_their_tab_and_come_back_when_it_is_reopened() {
        let now = Instant::now();
        let mut m = TabManager::new();
        let a = open(&mut m, "a", now);
        let b = open(&mut m, "b", now);
        m.activate(a, now);
        m.set_draft(a, DraftField::Omnibox, Some(""));
        m.set_draft(a, DraftField::Search, Some("tea"));
        m.activate(b, now);
        assert_eq!(drafts(&m, b), (None, None));
        assert_eq!(drafts(&m, a), (Some(""), Some("tea")), "an erased address is a draft too");

        m.close(a, now);
        m.set_draft(a, DraftField::Omnibox, Some("last key"));
        let again = m.reopen_closed(now).unwrap();
        assert_eq!(drafts(&m, again), (Some("last key"), Some("tea")), "keys that arrive after the tab closed count");
        m.close(again, now);
        let again = m.reopen_closed_at(0, now).unwrap();
        assert_eq!(drafts(&m, again), (Some("last key"), Some("tea")));

        assert!(m.clear_drafts(again));
        assert!(!m.clear_drafts(again));
        m.set_draft(again, DraftField::Search, Some(""));
        m.set_draft(999, DraftField::Omnibox, Some("nobody"));
        assert_eq!(drafts(&m, again), (None, None));
        assert_eq!(drafts(&m, b), (None, None));
    }

    #[test]
    fn drafts_are_bounded_and_go_away_with_the_oldest_closed_tabs() {
        let now = Instant::now();
        let mut m = TabManager::new();
        for i in 0..CLOSED_STACK_LIMIT + 5 {
            let id = open(&mut m, "a", now);
            m.set_draft(id, DraftField::Omnibox, Some(&format!("{i} {}", "x".repeat(1_000_000))));
            m.close(id, now);
        }
        assert_eq!(m.closed_count(), CLOSED_STACK_LIMIT);
        for closed in m.closed_tabs() {
            let draft = closed.omnibox_draft.as_ref().unwrap();
            assert!(draft.len() <= DRAFT_LIMIT && draft.capacity() <= DRAFT_LIMIT);
        }
        assert!(m.closed_tabs()[0].omnibox_draft.as_ref().unwrap().starts_with("5 "));
    }

    #[test]
    fn windows_do_not_share_drafts() {
        // Every window, private or not, has its own tabs and its own closed tabs.
        let now = Instant::now();
        let (mut private, mut normal) = (TabManager::new(), TabManager::new());
        let secret = open(&mut private, "a", now);
        let id = open(&mut normal, "a", now);
        private.set_draft(secret, DraftField::Omnibox, Some("secret"));
        private.close(secret, now);
        assert_eq!(drafts(&normal, id), (None, None));
        assert!(normal.reopen_closed(now).is_none());
    }
}
