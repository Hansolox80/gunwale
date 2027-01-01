//! A tab goes from one normal window to another, or to one of its own. Its page isn't loaded again: the
//! view changes the window that it is in (`Views::take_in`), and the tab keeps its id, so all that is
//! known about it goes along. What stays behind belongs to the window: the group of the tab, its
//! workspace, and the downloads that run.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use tao::dpi::{PhysicalPosition, PhysicalSize};
use tao::window::WindowId;

use super::{Browser, Job, QueryTarget, UserEvent, is_web};
use crate::config::{Session, SessionTab};
use crate::ipc::Source;
use crate::protocol::InternalPage;
use crate::tabs::{Activation, TabGroupId, TabId};

fn move_entry<T>(from: &mut HashMap<TabId, T>, to: &mut HashMap<TabId, T>, id: TabId) {
    if let Some(value) = from.remove(&id) {
        to.insert(id, value);
    }
}

fn move_mark(from: &mut HashSet<TabId>, to: &mut HashSet<TabId>, id: TabId) {
    if from.remove(&id) {
        to.insert(id);
    }
}

/// What a window shows until the tab is there that it was opened for.
pub fn waiting_session() -> Session {
    let tab = SessionTab { url: InternalPage::NewTab.display_url(), ..Default::default() };
    Session { tabs: vec![tab], wanted: true, ..Default::default() }
}

impl UserEvent {
    /// The tab that this comes from, and the window that it was in then.
    pub fn from_tab(&mut self) -> Option<(&mut WindowId, TabId)> {
        match self {
            Self::Ipc { window, source: Source::Tab(tab), .. }
            | Self::TitleChanged { window, tab, .. }
            | Self::PageLoad { window, tab, .. }
            | Self::NewWindowRequested { window, opener: tab, .. }
            | Self::CrossNavigate { window, tab, .. }
            | Self::Tab { window, tab, .. }
            | Self::Script { window, tab, .. }
            | Self::MigrationLoaded { window, tab, .. }
            | Self::MigrationProgress { window, tab, .. }
            | Self::MigrationPreview { window, tab, .. } => Some((window, *tab)),
            _ => None,
        }
    }
}

impl Browser {
    pub fn has_tab(&self, id: TabId) -> bool {
        self.tabs.get(id).is_some()
    }

    /// Whether other windows of the profile may get this tab. A private one never leaves its window, and
    /// the window of a site has no strip to take it from.
    pub fn gives_tab(&self, id: TabId) -> bool {
        self.is_normal() && self.has_tab(id)
    }

    /// Whether the window has nothing but the tabs that go with `id`.
    pub fn is_all_there_is(&self, id: TabId) -> bool {
        self.tabs.leaves_with(id).len() == self.tabs.len()
    }

    /// Give the tab `id` of `from` to `to`, at `index` of its strip or at the end. With `replace`, what
    /// `to` had goes: it was opened for this tab.
    pub fn move_tab(from: &mut Self, to: &mut Self, id: TabId, index: Option<usize>, replace: bool) -> bool {
        if !from.gives_tab(id) || !to.is_normal() {
            return false;
        }
        let now = Instant::now();
        let ids = from.tabs.leaves_with(id);
        let before: Vec<TabId> = to.tabs.tabs().iter().map(|t| t.id).filter(|_| replace).collect();

        // What this window does with them ends.
        if from.find.tab.is_some_and(|tab| ids.contains(&tab)) {
            from.close_find();
        }
        if from.full_screen.page().is_some_and(|page| ids.contains(&page)) {
            from.leave_page_full_screen(None);
        }
        from.hide_overlay();
        from.leaving.forget(&ids);
        from.opened_behind = None;
        let mut pages = Vec::new();
        for &tab in &ids {
            from.pending_sleep.remove(&tab);
            from.cards.forget(tab);
            from.machine.forget(tab);
            if let Some((url, title)) = from.titles.forget(tab) {
                from.storage.send(Job::SetTitle { url, title });
            }
            pages.extend(from.views.give_away(tab).map(|page| (tab, page)));
        }
        let (tabs, pair, next) = from.tabs.take(&ids, now);
        if let Some(next) = next {
            from.apply_activation(Activation { previous: None, ..next });
        }
        from.mark_changed();

        for (tab, page) in pages {
            to.views.take_in(tab, page, std::rc::Rc::clone(&to.house));
        }
        for &tab in &ids {
            move_entry(&mut from.https_upgraded, &mut to.https_upgraded, tab);
            move_entry(&mut from.https_warnings, &mut to.https_warnings, tab);
            move_entry(&mut from.tab_errors, &mut to.tab_errors, tab);
            move_entry(&mut from.login_addresses, &mut to.login_addresses, tab);
            move_entry(&mut from.history_moves, &mut to.history_moves, tab);
            move_entry(&mut from.recent_download_tabs, &mut to.recent_download_tabs, tab);
            move_entry(&mut from.pending_aborts, &mut to.pending_aborts, tab);
            move_entry(&mut from.blocked_urls, &mut to.blocked_urls, tab);
            move_entry(&mut from.blocked_network_by_tab, &mut to.blocked_network_by_tab, tab);
            move_entry(&mut from.blocked_cosmetic_by_tab, &mut to.blocked_cosmetic_by_tab, tab);
            move_entry(&mut from.settling, &mut to.settling, tab);
            move_entry(&mut from.refused_windows, &mut to.refused_windows, tab);
            move_entry(&mut from.boxes, &mut to.boxes, tab);
            move_mark(&mut from.replaced_loads, &mut to.replaced_loads, tab);
            move_mark(&mut from.engine_errors, &mut to.engine_errors, tab);
            move_mark(&mut from.blank_views, &mut to.blank_views, tab);
            move_mark(&mut from.old_protections, &mut to.old_protections, tab);
            move_mark(&mut from.tab_has_saved_passwords, &mut to.tab_has_saved_passwords, tab);
            move_mark(&mut from.unhidden, &mut to.unhidden, tab);
            from.prompts.give(tab, &mut to.prompts);
        }
        // Answers of the database that a page of ours waits for.
        let asked = |_: &u64, target: &mut QueryTarget| match target {
            QueryTarget::Page(tab, _) | QueryTarget::DeleteBookmarks(tab, _) | QueryTarget::ImportReply { tab, .. } => {
                ids.contains(tab)
            }
            _ => false,
        };
        to.queries.extend(from.queries.extract_if(asked));

        let shows_sites = tabs.iter().any(|t| t.is_awake() && is_web(&t.url));
        to.tabs.put(tabs, pair, index);
        if shows_sites {
            to.adblock.load();
            to.website_opens();
        }
        to.activate_tab(id);
        for tab in before {
            to.views.close_tab_view(tab);
            to.tabs.take(&[tab], now);
        }
        to.relayout();
        to.mark_changed();
        if from.tabs.is_empty() {
            from.end_without_tabs();
        }
        true
    }

    /// The tab came to this window over a group: it is a part of it now.
    pub fn join_group(&mut self, id: TabId, group: TabGroupId, index: usize) {
        if self.tabs.leaves_with(id).len() == 1 && self.tabs.move_tab_to_group(id, Some(group), Some(index)) {
            self.mark_changed();
        }
    }

    /// The last tab went to another window.
    fn end_without_tabs(&mut self) {
        if self.downloads.borrow().active_count() > 0 {
            // The window would take the downloads with it: it stays and shows them.
            self.open_tab(&InternalPage::Downloads.display_url(), super::Placement::End);
        } else {
            self.exit_requested = true;
        }
    }

    /// The size of the window when it is neither maximized nor full.
    pub fn free_size(&self) -> Option<PhysicalSize<u32>> {
        let window = &self.views.window;
        (!self.views.is_maximized() && window.fullscreen().is_none()).then(|| window.inner_size())
    }

    pub fn place_window(&self, at: Option<PhysicalPosition<i32>>, size: Option<PhysicalSize<u32>>) {
        if let Some(size) = size {
            crate::platform::set_size(&self.views.window, size);
        }
        if let Some(at) = at {
            if self.views.is_maximized() {
                self.views.window.set_maximized(false);
            }
            self.views.window.set_outer_position(at);
        }
    }
}
