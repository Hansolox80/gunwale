//! A tab goes to another normal window. Where the engine can do that (`platform::MOVES_PAGES`), its page
//! goes with it as it is: a video plays on, what was typed stays, and a file on its way comes along.
//! `main.rs` has the windows, so it carries the tab from one to the other: first the page
//! ([`Browser::send_page`]), which the system can refuse, and only then what this program knows of it.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use tao::dpi::PhysicalPosition;
use tao::window::WindowId;

use super::dragging::DropPlace;
use super::pages::MovedFile;
use super::{Browser, PendingAbort, Settling, UserEvent};
use crate::config::{Session, SessionTab, WindowPlace};
use crate::i18n;
use crate::ipc::Source;
use crate::navigation::{self, HistoryMove};
use crate::platform;
use crate::protocol::InternalPage;
use crate::storage::Job;
use crate::tabs::{Activation, Placement, Tab, TabId, TabState};
use crate::webview::{Page, ViewId, ViewKind};

/// A place on the screen in physical pixels, over all monitors.
pub type Point = (f64, f64);

/// Where a tab goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MoveTo {
    NewWindow,
    /// The window with this number.
    Window(u32),
}

/// A tab between two windows, with what its page still needs there.
pub struct MovedTab {
    tab: Tab,
    page: Option<Page>,
    /// What the engine still writes for the page.
    files: Vec<MovedFile>,
    login_address: Option<String>,
    /// The address that the warning about HTTP is about, and the hosts that the person let through after it.
    https_warning: Option<String>,
    http_allowed: Vec<String>,
    allowed_once: Option<(String, Instant)>,
    /// A load that failed: it can still become a download.
    pending_abort: Option<PendingAbort>,
    recent_download: Option<(String, Instant)>,
    upgraded: Option<(String, String)>,
    history_move: Option<HistoryMove>,
    blocked_urls: Option<HashSet<String>>,
    blocked_network: Option<u32>,
    blocked_cosmetic: Option<u32>,
    refused_window: Option<String>,
    boxes: Option<(Instant, Vec<String>)>,
    settling: Option<Settling>,
    is_unhidden: bool,
    is_blank: bool,
    is_replaced: bool,
    has_old_protections: bool,
    has_engine_error: bool,
    has_saved_passwords: bool,
}

impl Browser {
    /// Whether this window can let the tab go. One that is alone in its window only goes to another that
    /// is open: a new one would be the same again.
    pub fn can_move(&self, id: TabId, to: MoveTo) -> bool {
        self.is_normal()
            && self.tabs.get(id).is_some()
            && match to {
                MoveTo::NewWindow => self.tabs.len() > 1,
                MoveTo::Window(number) => number != self.number,
            }
    }

    pub fn number(&self) -> u32 {
        self.number
    }

    /// The top bar says where it was dropped, in its own CSS pixels.
    pub(super) fn drop_tab(&self, tab: TabId, x: f64, y: f64) {
        let window = &self.views.window;
        let Ok(origin) = window.inner_position() else {
            // Wayland tells no window where it is.
            self.move_tab_to(tab, MoveTo::NewWindow);
            return;
        };
        let scale = window.scale_factor();
        let at = (f64::from(origin.x) + x * scale, f64::from(origin.y) + y * scale);
        if self.is_normal() && self.tabs.get(tab).is_some() {
            let _ = self.proxy.send_event(UserEvent::DropTab { window: self.window_id(), tab, at });
        }
    }

    pub fn has_tab(&self, id: TabId) -> bool {
        self.tabs.get(id).is_some()
    }

    /// The tab whose page this is.
    pub fn tab_of(&self, page: ViewId) -> Option<TabId> {
        self.views.tab_of(page)
    }

    /// Whether this window is the one that a person sees at `at`.
    pub fn is_seen_at(&self, at: Point) -> bool {
        self.is_normal() && platform::is_seen_at(&self.views.window, at, None)
    }

    /// Where `at` is in this window, in CSS pixels.
    pub(super) fn in_window(&self, at: Point) -> Option<(f64, f64)> {
        let window = &self.views.window;
        let (origin, scale) = (window.inner_position().ok()?, window.scale_factor());
        Some(((at.0 - f64::from(origin.x)) / scale, (at.1 - f64::from(origin.y)) / scale))
    }

    /// The top bar shows the tabs of the window.
    pub fn is_drawn(&self) -> bool {
        self.chrome_ready && !self.chrome_dirty
    }

    /// A new window for a tab that was dropped at `at`: as large as this one, with the tab under the
    /// pointer.
    pub fn window_at(&self, at: Point) -> Session {
        let window = &self.views.window;
        let is_usual = !window.is_maximized() && !self.full_screen.is_on();
        let size = is_usual.then(|| window.outer_size()).map(|size| (size.width, size.height));
        let place = WindowPlace { corner: self.corner_for(at), size };
        let is_large = self.is_at_the_top(at);
        Session { arriving: true, place: Some(place), restart: is_large, maximized: is_large, ..Default::default() }
    }

    /// Pushed against the upper edge of the screen a window fills it, as everywhere in the system.
    pub(super) fn is_at_the_top(&self, at: Point) -> bool {
        let monitor = self.views.window.monitor_from_point(at.0, at.1);
        monitor.is_some_and(|monitor| at.1 < f64::from(monitor.position().y) + 2.0)
    }

    /// The only tab of this window was dropped at `at`, where no other window is: the window goes there.
    pub fn follow_its_tab(&self, tab: TabId, at: Point) {
        let window = &self.views.window;
        let is_alone = self.tabs.len() == 1 && self.tabs.get(tab).is_some();
        if is_alone && !window.is_maximized() && !self.full_screen.is_on() {
            window.set_outer_position(PhysicalPosition::<i32>::from(self.corner_for(at)));
        }
    }

    fn corner_for(&self, at: Point) -> (i32, i32) {
        let window = &self.views.window;
        let monitor = window.monitor_from_point(at.0, at.1).or_else(|| window.current_monitor());
        let screen = monitor.as_ref().map(|m| (m.position(), m.size()));
        let screen = screen.map(|(at, size)| [at.x.into(), at.y.into(), size.width.into(), size.height.into()]);
        let scale = monitor.map_or_else(|| window.scale_factor(), |m| m.scale_factor());
        corner_for(at, tab_in_window(self.grab().unwrap_or(HALF_A_TAB), scale), screen, scale)
    }

    /// A tab that was dropped on the strip of this window takes its place there.
    pub fn settle_at(&mut self, tab: TabId, at: Point) {
        let Some((x, y)) = self.in_window(at) else { return };
        // The strip has to know the tab first.
        self.flush();
        self.views.eval_chrome(&format!("window.mb && window.mb.placeTab({tab}, {x:.1}, {y:.1});"));
    }

    /// What another window starts with: one new tab.
    pub fn new_window(&self) -> Session {
        let tab = SessionTab { url: self.config.new_tab_url(), ..Default::default() };
        Session { tabs: vec![tab], wanted: true, ..Default::default() }
    }

    pub(super) fn move_tab_to(&self, tab: TabId, to: MoveTo) {
        if self.can_move(tab, to) {
            let _ = self.proxy.send_event(UserEvent::MoveTab { window: self.window_id(), tab, to });
        }
    }

    /// The rows of the menu of a tab that take it to another window.
    pub(super) fn move_rows(&self, id: TabId) -> Vec<serde_json::Value> {
        if !self.is_normal() {
            return Vec::new(); // each private window has a profile of its own
        }
        let lang = self.config.language.as_str();
        let to_new = |label: &str| {
            serde_json::json!({
                "label": i18n::t(lang, label),
                "action": "moveToNewWindow",
                "tabId": id,
                "disabled": !self.can_move(id, MoveTo::NewWindow),
            })
        };
        let others = self.windows.borrow().others(self.number);
        if others.is_empty() {
            return vec![to_new("contextMenu.moveToNewWindow")];
        }
        let mut rows = vec![to_new("chrome.newWindow"), serde_json::json!({ "type": "separator" })];
        rows.extend(others.into_iter().map(|(number, name)| {
            let action = "moveToWindow";
            serde_json::json!({ "label": name, "action": action, "tabId": id, "value": number.to_string() })
        }));
        let label = i18n::t(lang, "contextMenu.moveToWindow");
        vec![serde_json::json!({ "label": label, "action": "moveTab", "submenu": rows })]
    }

    /// The page of the tab goes to the window of `to`, before the tab does. False: the system didn't let it go,
    /// and it is where it was.
    pub fn send_page(&mut self, id: TabId, to: &Self) -> bool {
        if self.find.tab == Some(id) {
            self.close_find();
        }
        if self.full_screen.page() == Some(id) {
            self.leave_page_full_screen(None);
        }
        self.hide_overlay();
        // What is still drawn under the active page can be this one.
        self.finish_leaving();
        self.views.send_page(id, &to.views.window)
    }

    /// Nothing came to this new window: it closes again.
    pub fn stay_away(&mut self) {
        self.exit_requested = true;
    }

    /// The tab leaves this window for `to`, where its page is already ([`send_page`](Self::send_page)). The
    /// last one takes the window with it, and another window goes on with its files. Where the engine can't do
    /// that, the window stays and shows them.
    pub fn give_tab(&mut self, id: TabId, to: &Self) -> Option<MovedTab> {
        let tab = self.tabs.get(id)?;
        let addresses = std::iter::once(&tab.url).chain(&tab.back_stack).chain(&tab.forward_stack);
        let hosts: HashSet<String> = addresses.filter_map(|url| navigation::host_of(url)).collect();
        let http_allowed = self.temp_http_allowed.intersection(&hosts).cloned().collect();
        let allowed_once = self.adblock.allowed_once(&tab.url);
        let (page, files) = self.views.take_page(id, &self.reach.downloads, &to.reach.downloads);
        let files = files.into_iter().filter_map(|id| self.give_download(id)).collect();
        let is_last = self.tabs.len() == 1;
        let files_go_on = platform::MOVES_PAGES || platform::DOWNLOADS_GO_ON;
        if is_last && !files_go_on && self.downloads.borrow().active_count() > 0 {
            self.open_tab(&InternalPage::Downloads.display_url(), Placement::End);
        } else {
            self.exit_requested |= is_last;
        }
        self.leaving.warm.retain(|&(tab, _)| tab != id);
        if let Some((url, title)) = self.titles.forget(id) {
            self.storage.send(Job::SetTitle { url, title });
        }
        self.pending_sleep.remove(&id);
        self.tab_errors.remove(&id);
        self.cards.forget(id);
        self.import.forget(id);
        self.machine.forget(id);

        let old_split = self.tabs.split_view();
        let (tab, activation) = self.tabs.take(id, Instant::now())?;
        let moved = MovedTab {
            tab,
            page,
            files,
            login_address: self.login_addresses.remove(&id),
            https_warning: self.https_warnings.remove(&id),
            http_allowed,
            allowed_once,
            pending_abort: self.pending_aborts.remove(&id),
            recent_download: self.recent_download_tabs.remove(&id),
            upgraded: self.https_upgraded.remove(&id),
            history_move: self.history_moves.remove(&id),
            blocked_urls: self.blocked_urls.remove(&id),
            blocked_network: self.blocked_network_by_tab.remove(&id),
            blocked_cosmetic: self.blocked_cosmetic_by_tab.remove(&id),
            refused_window: self.refused_windows.remove(&id),
            boxes: self.boxes.remove(&id),
            settling: self.settling.remove(&id),
            is_unhidden: self.unhidden.remove(&id),
            is_blank: self.blank_views.remove(&id),
            is_replaced: self.replaced_loads.remove(&id),
            has_old_protections: self.old_protections.remove(&id),
            has_engine_error: self.engine_errors.remove(&id),
            has_saved_passwords: self.tab_has_saved_passwords.remove(&id),
        };
        // One that the engine can't move is loaded again over there.
        self.views.close_tab_view(id);
        self.views.set_split(self.tabs.split_view());
        match activation {
            Some(activation) => self.apply_activation(Activation { previous: None, ..activation }),
            None => self.put_split_away(old_split, id),
        }
        self.mark_changed();
        Some(moved)
    }

    /// The tab arrives, in front of the others: at the end, or where the strip made room for it. Returns
    /// its id in this window.
    pub fn take_tab(&mut self, moved: MovedTab, place: Option<DropPlace>) -> TabId {
        if place.is_some() {
            self.tab_dropped();
        }
        let index = place.and_then(|place| place.index);
        let MovedTab { mut tab, page, .. } = moved;
        if page.is_none() {
            (tab.state, tab.loading, tab.playing_audio) = (TabState::Sleeping, false, false);
        }
        let id = self.tabs.put(tab, index.map_or(Placement::End, Placement::At));
        if let Some(group) = place.and_then(|place| place.group) {
            self.tabs.move_tab_to_group(id, Some(group), index);
        }
        fn keep<T>(map: &mut HashMap<TabId, T>, id: TabId, value: Option<T>) {
            if let Some(value) = value {
                map.insert(id, value);
            }
        }
        keep(&mut self.login_addresses, id, moved.login_address);
        keep(&mut self.https_warnings, id, moved.https_warning);
        self.temp_http_allowed.extend(moved.http_allowed);
        if let Some(allowed) = moved.allowed_once {
            self.adblock.keep_allowed(allowed);
        }
        if let Some(page) = page {
            self.views.put_page(id, page, &self.reach);
            keep(&mut self.recent_download_tabs, id, moved.recent_download);
            if let Some(abort) = moved.pending_abort {
                self.wait_for_download(id, abort);
            }
            keep(&mut self.https_upgraded, id, moved.upgraded);
            keep(&mut self.history_moves, id, moved.history_move);
            keep(&mut self.blocked_urls, id, moved.blocked_urls);
            keep(&mut self.blocked_network_by_tab, id, moved.blocked_network);
            keep(&mut self.blocked_cosmetic_by_tab, id, moved.blocked_cosmetic);
            keep(&mut self.refused_windows, id, moved.refused_window);
            keep(&mut self.boxes, id, moved.boxes);
            keep(&mut self.settling, id, moved.settling);
            for (tabs, is_in) in [
                (&mut self.unhidden, moved.is_unhidden),
                (&mut self.blank_views, moved.is_blank),
                (&mut self.replaced_loads, moved.is_replaced),
                (&mut self.old_protections, moved.has_old_protections),
                (&mut self.engine_errors, moved.has_engine_error),
                (&mut self.tab_has_saved_passwords, moved.has_saved_passwords),
            ] {
                if is_in {
                    tabs.insert(id);
                }
            }
        }
        self.take_downloads(moved.files);
        // At once: the window that it left can close right now, and would let the rules of the blocker go.
        self.windows.borrow_mut().any_sites(self.number, self.views.has_sites());
        let url = self.tabs.get(id).map(|t| t.url.clone()).unwrap_or_default();
        if self.views.kind(id) == Some(ViewKind::Web) && !self.adblock.is_inactive_on(&url) {
            // It can be the only website: then nobody has asked for the rules yet.
            self.adblock.load();
        }
        self.activate_tab(id);
        self.mark_changed();
        id
    }
}

/// How far the pointer is from the front edge of a tab when nobody says it, in CSS pixels.
const HALF_A_TAB: f64 = 94.0;

/// Where the first tab of a window is, `grab` from its front edge: with the frame of the window and the
/// space in front of the strip.
pub(super) fn tab_in_window(grab: f64, scale: f64) -> (i32, i32) {
    (((16.0 + grab) * scale).round() as i32, (20.0 * scale).round() as i32)
}

/// The upper left corner of a window whose tab was dropped at `at`, held at `grip`. The tab comes under the
/// pointer, and enough of the bar stays on the screen (`[x, y, width, height]`) to take the window by it.
fn corner_for(at: Point, grip: (i32, i32), screen: Option<[f64; 4]>, scale: f64) -> (i32, i32) {
    let (mut x, mut y) = (at.0 - f64::from(grip.0), at.1 - f64::from(grip.1));
    if let Some([left, top, width, height]) = screen {
        x = x.min(left + width - 220.0 * scale).max(left);
        y = y.min(top + height - 120.0 * scale).max(top);
    }
    (x.round() as i32, y.round() as i32)
}

/// Tabs that went to another window while their page had already told something: that follows them.
#[derive(Debug, Default)]
pub struct Moves(HashMap<(WindowId, TabId), (WindowId, TabId)>);

impl Moves {
    pub fn begin(&mut self, from: (WindowId, TabId), to: (WindowId, TabId)) {
        self.0.insert(from, to);
    }

    /// Everything that was told before the move has arrived.
    pub fn end(&mut self, from: (WindowId, TabId)) {
        self.0.remove(&from);
        if self.0.is_empty() {
            self.0 = HashMap::new();
        }
    }

    pub fn redirect(&self, mut event: UserEvent) -> UserEvent {
        if self.0.is_empty() {
            return event;
        }
        let (window, tab) = match &mut event {
            UserEvent::Ipc { window, source: Source::Tab(tab), .. }
            | UserEvent::TitleChanged { window, tab, .. }
            | UserEvent::PageLoad { window, tab, .. }
            | UserEvent::NewWindowRequested { window, opener: tab, .. }
            | UserEvent::CrossNavigate { window, tab, .. }
            | UserEvent::Tab { window, tab, .. }
            | UserEvent::Script { window, tab, .. } => (window, tab),
            _ => return event,
        };
        // It can have gone on from there.
        for _ in 0..self.0.len() {
            let Some(&to) = self.0.get(&(*window, *tab)) else { break };
            (*window, *tab) = to;
        }
        event
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_opens_under_the_tab_that_was_dropped() {
        let screen = Some([0.0, 0.0, 1920.0, 1080.0]);
        let corner_for = |at, screen, scale| corner_for(at, tab_in_window(HALF_A_TAB, scale), screen, scale);
        assert_eq!(corner_for((800.0, 500.0), screen, 1.0), (690, 480));
        assert_eq!(corner_for((800.0, 500.0), screen, 2.0), (580, 460));
        assert_eq!(corner_for((20.0, 5.0), screen, 1.0), (0, 0));
        assert_eq!(corner_for((1919.0, 1079.0), screen, 1.0), (1700, 960), "the bar can still be taken");
        // A monitor to the left of the first one, and none that is known.
        assert_eq!(corner_for((-1900.0, 300.0), Some([-1920.0, 0.0, 1920.0, 1080.0]), 1.0), (-1920, 280));
        assert_eq!(corner_for((-5000.0, 300.0), None, 1.0), (-5110, 280));
    }

    #[test]
    fn what_a_page_told_before_the_move_follows_its_tab() {
        // SAFETY: only compared, never given to the system.
        let [a, b, c] = [1usize, 2, 3].map(|_| unsafe { WindowId::dummy() });
        let title = |window, tab| UserEvent::CrossNavigate { window, tab, url: String::new() };
        let place = |moves: &Moves, tab| {
            let UserEvent::CrossNavigate { tab, .. } = moves.redirect(title(a, tab)) else { unreachable!() };
            tab
        };
        let mut moves = Moves::default();
        assert_eq!(place(&moves, 1), 1);
        moves.begin((a, 1), (b, 5));
        moves.begin((b, 5), (c, 9));
        assert_eq!((place(&moves, 1), place(&moves, 2)), (9, 2), "on to where it is now, and only this one");
        moves.end((a, 1));
        assert_eq!(place(&moves, 1), 1);
        // Back to where it was: no endless way.
        moves.begin((a, 1), (b, 5));
        moves.begin((b, 5), (a, 1));
        place(&moves, 1);
    }
}
