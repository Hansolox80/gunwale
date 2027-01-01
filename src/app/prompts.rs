//! The questions of pages in this window: when the panel shows one, and what an answer does.
//! The rules are in [`crate::prompts`].

use std::time::Instant;

use serde_json::json;

use super::overlay::PanelKind;
use super::windows::News;
use super::{Browser, QueryTarget, is_web};
use crate::extensions;
use crate::ipc::Capability;
use crate::navigation;
use crate::platform;
use crate::prompts::{self, Ask, Known, Next, Question, Reply, Waiting};
use crate::storage::{Job, Query, SiteAnswer};
use crate::tabs::{Placement, TabId};
use crate::webview::LogicalRect;

const QUESTION_WIDTH: f64 = 380.0;
const MARGIN: f64 = 8.0;
/// The panel covers this much of the top bar: no page can draw there.
const OVER_BAR: f64 = 10.0;

impl Browser {
    /// A page of `tab` asks for something.
    pub(super) fn on_question(&mut self, tab: TabId, question: Question) {
        let private = self.is_private();
        let never = matches!(question.ask, Ask::Rights(_) | Ask::Handler { .. });
        if private && never || self.tabs.get(tab).is_none() {
            return prompts::settle(question.id, Reply::default());
        }
        let id = question.id;
        tracing::debug!("question {id} of tab {tab}: {} {:?}", question.ask.kind(), question.ask.names());
        let page = self.name_of_page(tab);
        match self.prompts.ask(tab, question, &page, !private, Instant::now()) {
            Next::Answered(asked, yes) => self.settle_question(asked, Reply { yes, ..Reply::default() }, None),
            Next::Read { origin, scheme } => {
                self.query(QueryTarget::Question(id), Query::KnownAnswers { origin, scheme });
            }
            Next::Wait => self.question_came(tab),
        }
    }

    /// How a question names the page of `tab` when that has no address of its own (a frame without one, an
    /// extension).
    fn name_of_page(&self, tab: TabId) -> String {
        let Some(tab) = self.tabs.get(tab) else { return String::new() };
        if let Some(name) = extensions::id_of_address(&tab.url).and_then(|id| self.extension(id, |e| e.now.name.clone())) {
            return name;
        }
        prompts::who_asks(&tab.url).map(|(_, site)| site).unwrap_or_default()
    }

    pub(super) fn on_known_answers(&mut self, id: u64, known: Known) {
        match self.prompts.known(id, known) {
            // The engine keeps its own answer from then.
            Some((asked, yes, site)) => self.settle_question(asked, Reply { yes, remember: true, ..Reply::default() }, site),
            None => {
                if let Some(tab) = self.prompts.tab_of(id) {
                    self.question_came(tab);
                }
            }
        }
    }

    /// Another panel makes room, unless the person writes in it or has to answer it first.
    fn question_came(&mut self, tab: TabId) {
        let waits = [PanelKind::Prompt, PanelKind::Suggestions, PanelKind::CloseQuestion, PanelKind::PasswordPrompt];
        if self.question_in_front().is_some_and(|(of, ..)| of == tab)
            && self.overlay.panel.is_some_and(|open| !waits.contains(&open))
        {
            self.hide_overlay();
        }
    }

    /// Tab, number and size of the question to show now: of the tab in front, or of the one next to it.
    fn question_in_front(&self) -> Option<(TabId, u64, usize)> {
        let active = self.tabs.active_id()?;
        let beside = self.tabs.split_view().map(|split| if split.primary == active { split.secondary } else { split.primary });
        [Some(active), beside].into_iter().flatten().find_map(|tab| {
            let front = self.prompts.front(tab)?;
            Some((tab, front.id(), front.ids.len()))
        })
    }

    /// Bring the panel in line with the pages: part of every `flush`.
    pub(super) fn sync_question(&mut self) {
        let open = self.overlay.panel;
        for tab in self.prompts.tabs() {
            if self.tabs.get(tab).is_none() || !self.views.has_view(tab) && !self.prompts.is_of_extension(tab) {
                self.page_questions_end(tab, "");
            }
        }
        let wanted = self.question_in_front();
        match (open, wanted) {
            (Some(PanelKind::Prompt), None) => {
                let had_keyboard = self.views.overlay_has_keyboard();
                self.hide_overlay();
                if had_keyboard {
                    self.focus_active();
                }
            }
            (Some(PanelKind::Prompt), Some(wanted)) if self.overlay.question != Some(wanted) => self.show_question(wanted),
            (None | Some(PanelKind::HoverCard), Some(wanted)) => self.show_question(wanted),
            _ => {}
        }
    }

    fn show_question(&mut self, wanted: (TabId, u64, usize)) {
        // The page that fills the screen could draw the bar around the question.
        self.leave_page_full_screen(None);
        let keeps = !self.is_private();
        let Some(content) = self.prompts.front(wanted.0).map(|asked| asked.content(keeps)) else { return };
        let anchor = self.question_anchor(wanted.0);
        self.show_panel(PanelKind::Prompt, anchor, content);
        self.overlay.question = Some(wanted);
    }

    /// Over the page that asks, and over the edge of the top bar.
    pub(super) fn question_anchor(&self, tab: TabId) -> LogicalRect {
        let page = self.views.page_area(self.layout(), tab);
        let width = QUESTION_WIDTH.min((page.width - 2.0 * MARGIN).max(240.0));
        let top = f64::from(self.layout().content_top());
        LogicalRect {
            x: (page.x + (page.width - width) / 2.0).max(0.0),
            y: if top > 0.0 { top - OVER_BAR } else { MARGIN },
            width,
            height: 0.0,
        }
    }

    /// The answer of the panel. `stop`: no more messages from this page.
    pub(super) fn answer_question(&mut self, id: u64, reply: Reply, stop: bool) {
        let Some(asked) = self.prompts.answer(id, reply.yes, stop, Instant::now()) else { return };
        let is_handler = matches!(asked.ask, Ask::Handler { .. });
        // A site that opens links does so until the person takes it back.
        if let Some(origin) = asked.origin.clone()
            && (reply.remember || is_handler && reply.yes)
            && asked.ask.can_remember()
            && !self.is_private()
        {
            let url = if let Ask::Handler { url, .. } = &asked.ask { url.clone() } else { String::new() };
            self.storage.send(Job::SetSiteAnswers { origin, names: asked.ask.names(), allow: reply.yes, url });
        }
        let of_extension = if let Ask::Extension(of) = &asked.ask {
            if !reply.yes && !of.by_store {
                self.extension_was_refused(&of.id, of.rights.clone());
            }
            Some(of.id.clone())
        } else {
            None
        };
        self.settle_question(asked, reply, None);
        // The panel of the extension is still there, behind the question.
        if of_extension.is_some() && self.views.panel() == of_extension.as_deref() {
            self.views.focus_panel();
        } else {
            self.focus_active();
        }
    }

    /// Escape, wherever it was pressed.
    pub(super) fn refuse_question(&mut self) {
        if let Some((_, id, _)) = self.overlay.question {
            self.answer_question(id, Reply::default(), false);
        }
    }

    /// `site`: opens the address instead of another program.
    fn settle_question(&mut self, asked: Waiting, reply: Reply, site: Option<String>) {
        if let Ask::Outside { url, .. } = &asked.ask
            && reply.yes
        {
            match (site.map(|at| prompts::handled(&at, url)).filter(|at| is_web(at)), prompts::outside_address(url)) {
                (Some(at), _) => {
                    self.open_tab(&at, Placement::After(asked.tab));
                }
                (None, Some(address)) if platform::open_in_program(&address) => {}
                _ => tracing::warn!("nothing opened {}", navigation::redact_url_for_log(url)),
            }
        }
        tracing::debug!("question {:?} answered: {}", asked.ids, reply.yes);
        for id in asked.ids {
            prompts::settle(id, reply.clone());
        }
    }

    /// The tab shows the page at `address` now, or none: what the page before it asked has no answer.
    pub(super) fn page_questions_end(&mut self, tab: TabId, address: &str) {
        for asked in self.prompts.page_changed(tab, address) {
            self.settle_question(asked, Reply::default(), None);
        }
    }

    /// The site of `tab` wants to open the links of a kind.
    pub(super) fn on_handler_asked(&mut self, tab: TabId, scheme: String, url: String) {
        let Some(address) = self.tabs.get(tab).map(|t| t.url.clone()) else { return };
        // The switch that refuses what sites ask for.
        if self.config.privacy.clipboard_permissions_guard {
            return;
        }
        if prompts::may_handle(&address, &scheme, &url) {
            let id = prompts::hold(|_| {});
            self.on_question(tab, Question { id, address, ask: Ask::Handler { scheme, url } });
        }
    }

    // ------------------------------------------------------------------
    // Settings
    // ------------------------------------------------------------------

    /// What was decided for each site. The answers that the engine keeps itself come in a second message.
    pub(super) fn send_site_answers(&mut self, tab: TabId, cap: Capability) {
        self.query(QueryTarget::Page(tab, cap), Query::SiteAnswers);
        self.views.engine_answers(tab);
    }

    /// `engine`: kept by the engine and not by us.
    pub(super) fn on_site_answers(&self, tab: TabId, cap: Capability, answers: &[SiteAnswer], engine: bool) {
        self.send_to_page(tab, cap, &json!({ "type": "siteAnswers", "answers": answers, "engine": engine }));
    }

    pub(super) fn forget_site_answer(&mut self, origin: String, name: String) {
        if self.is_private() {
            return;
        }
        self.prompts.forget(Some(&origin));
        self.tell_windows(News::ForgetAnswers(Some(origin.clone())));
        self.views.forget_answer(&origin, &name);
        self.storage.send(Job::ForgetSiteAnswer { origin, name });
    }
}
