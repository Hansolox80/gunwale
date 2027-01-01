//! Updates as the window sees them: when to look for one, what the update card shows, and the
//! restart into the new version. A copy from the Microsoft Store does none of it. The network is in `updater.rs`, the files in `update_install.rs`.

use std::cell::OnceCell;
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;

use super::{Browser, ScriptKind, UserEvent, page_cap, unix_now};
use crate::ipc::Capability;
use crate::page_scripts;
use crate::platform;
use crate::private_mode;
use crate::protocol::InternalPage;
use crate::tabs::{Placement, TabId};
use crate::updater::{self, UpdateChannel, UpdateOutcome};
use crate::branding;
use crate::update_install::{self, Failure, Helper, Prepared, Step};

/// Time for the helper of the last update to end, so its folder can go away.
const LEFTOVERS_AFTER: Duration = Duration::from_secs(30);

/// How long the notice waits before an automatic restart.
const COUNTDOWN: Duration = Duration::from_secs(5);
/// How long after opening an update may still restart the browser by itself. Later it waits for the
/// next start, unless the person clicks.
const JUST_OPENED: Duration = Duration::from_secs(120);
/// For the answers of the open pages. One that does not answer may have something unsaved.
const ASK_PAGES_LIMIT: Duration = Duration::from_millis(700);

/// How much a restart would take from the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Use {
    /// Nothing was touched since the browser opened.
    None,
    /// A click, a key or scrolling, some seconds ago or more.
    Before,
    JustNow,
    /// Text in a form, or perhaps in a frame.
    Unsaved,
}

impl Use {
    fn since(last: Option<Instant>) -> Self {
        match last {
            None => Self::None,
            Some(at) if at.elapsed() < COUNTDOWN => Self::JustNow,
            Some(_) => Self::Before,
        }
    }
}

/// Looking for what a restart would interrupt.
#[derive(Debug)]
struct PagesAsked {
    waiting: HashSet<TabId>,
    until: Instant,
    most: Use,
    /// The countdown is over: this decides.
    last: bool,
}

/// What an automatic update that is ready does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    Restart,
    CountDown,
    /// The notice stays, without a countdown.
    Wait,
}

/// `counted`: the countdown is over.
fn next_step(most: Use, counted: bool) -> Next {
    match most {
        Use::Unsaved => Next::Wait,
        Use::None => Next::Restart,
        Use::Before if counted => Next::Restart,
        Use::JustNow if counted => Next::Wait,
        Use::Before | Use::JustNow => Next::CountDown,
    }
}

/// What the update card is doing.
#[derive(Debug, Default)]
pub(super) enum Stage {
    #[default]
    Idle,
    Checking,
    UpToDate,
    CheckFailed(&'static str),
    Downloading(u8),
    Verifying,
    /// The system's package manager is working (it asks for the password).
    Installing,
    /// Restarting now would stop downloads or close private windows: the person decides.
    AskRestart { prepared: Prepared, downloads: usize, private_windows: u64 },
    /// Downloaded without being asked for. It goes in at the next start, or at `restart_at`.
    Staged { prepared: Prepared, restart_at: Option<Instant>, hidden: bool },
    /// Downloaded without being asked for, and the system will want a password.
    NeedsPermission(Prepared),
    Restarting,
    OpenedDisk,
    InstallFailed { failure: Failure, command: Option<String> },
}

impl Stage {
    fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading(_) | Self::Verifying | Self::Installing | Self::Restarting
        )
    }

    /// A checked file waits for the person or for the next start.
    fn is_waiting(&self) -> bool {
        matches!(self, Self::AskRestart { .. } | Self::Staged { .. } | Self::NeedsPermission(_))
    }

    fn to_json(&self) -> serde_json::Value {
        match self {
            Self::Idle => json!({ "stage": "idle" }),
            Self::Checking => json!({ "stage": "checking" }),
            Self::UpToDate => json!({ "stage": "upToDate" }),
            Self::CheckFailed(key) => json!({ "stage": "checkFailed", "errorKey": key }),
            Self::Downloading(percent) => json!({ "stage": "downloading", "percent": percent }),
            Self::Verifying => json!({ "stage": "verifying" }),
            Self::Installing => json!({ "stage": "installing" }),
            Self::AskRestart { downloads, private_windows, .. } => {
                json!({ "stage": "askRestart", "downloads": downloads, "privateWindows": private_windows })
            }
            Self::Restarting => json!({ "stage": "restarting" }),
            Self::OpenedDisk => json!({ "stage": "openedDisk" }),
            Self::Staged { .. } => json!({ "stage": "staged" }),
            Self::NeedsPermission(_) => json!({ "stage": "needsPermission" }),
            Self::InstallFailed { failure, command } => json!({
                "stage": "installFailed",
                "errorKey": failure.error.i18n_key(),
                "errorCode": failure.short_code(),
                "command": command,
            }),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Updates {
    pub(super) stage: Stage,
    next_check: Option<Instant>,
    remove_leftovers_at: Option<Instant>,
    /// Asked once: how the browser was installed does not change while it runs.
    can_install: OnceCell<bool>,
    /// The update that is running was not asked for.
    automatic: bool,
    /// Calls off the download that is running, when nobody asked for it.
    stop: Option<Arc<AtomicBool>>,
    opened_at: Option<Instant>,
    /// Last time the person did something that this window was told about.
    last_action: Option<Instant>,
    /// Pages that said that they were used. `None`: the pages don't tell, so any of them may have been.
    touched: Option<HashSet<TabId>>,
    /// A sign-in may be going on in its own window, which nobody asks.
    popup_opened: bool,
    asked: Option<PagesAsked>,
}

/// The Store brings them, or the main profile does it for all.
fn no_updates() -> bool {
    branding::FROM_STORE || crate::profiles::here().is_some()
}

impl Browser {
    /// Called before the first page is made: an automatic update has to know whether it was used.
    pub(super) fn watch_first_use(&mut self) {
        if !no_updates() && !platform::SEES_INPUT && !self.is_private() && self.config.updates.is_automatic() {
            self.views.ask_for_use(JUST_OPENED);
            self.updates.touched = Some(HashSet::new());
        }
    }

    pub(super) fn start_updates(&mut self) {
        if no_updates() || self.is_private() || !self.leads() {
            return;
        }
        let now = Instant::now();
        self.updates.opened_at = Some(now);
        self.plan_first_check(now);
        if update_install::has_leftovers(&self.paths.data_dir) {
            self.updates.remove_leftovers_at = Some(now + LEFTOVERS_AFTER);
            if let Some(failure) = update_install::take_failure(&self.paths.data_dir) {
                tracing::warn!("the last update was undone: {failure}");
                self.remember_failed_update(&failure);
                self.updates.stage = Stage::InstallFailed { failure, command: None };
                self.show_update();
            }
        }
    }

    fn plan_first_check(&mut self, now: Instant) {
        self.updates.next_check = (!no_updates() && !self.is_private() && self.leads())
            .then(|| updater::first_check(&self.config.updates, unix_now()))
            .flatten()
            .map(|secs| now + Duration::from_secs(secs));
    }

    /// The switches for automatic updates were changed, in this window or in another one. It counts at
    /// once: on, the browser looks as it does at a start; off, what nobody asked for ends here.
    pub(super) fn update_choices_changed(&mut self) {
        if self.config.updates.is_automatic() {
            self.plan_first_check(Instant::now());
            return;
        }
        if let Some(stop) = self.updates.stop.take()
            && self.updates.automatic
        {
            stop.store(true, Ordering::SeqCst);
            if matches!(self.updates.stage, Stage::Downloading(_) | Stage::Verifying) {
                self.set_update_stage(Stage::Idle);
            }
        }
        self.call_off_staged();
        // Off altogether, this plans nothing. With only the installing off, a check a day stays.
        self.schedule_update_check(updater::STARTUP_DELAY_SECS);
    }

    /// Plan the next automatic check: at most one a day, also when the window stays open for days.
    pub(super) fn schedule_update_check(&mut self, at_least_secs: u64) {
        self.updates.next_check = (!no_updates() && !self.is_private() && self.leads())
            .then(|| updater::next_auto_check(&self.config.updates, unix_now()))
            .flatten()
            .map(|secs| Instant::now() + Duration::from_secs(secs.max(at_least_secs)));
    }

    /// Due work of the updates. Returns when to wake up for the next.
    pub(super) fn tick_updates(&mut self, now: Instant) -> Option<Instant> {
        if self.updates.next_check.is_some_and(|at| now >= at) {
            self.updates.next_check = None;
            self.start_update_check(false);
        }
        if self.updates.remove_leftovers_at.is_some_and(|at| now >= at) {
            self.updates.remove_leftovers_at = None;
            if !self.updates.stage.is_busy() && !self.updates.stage.is_waiting() {
                update_install::remove_leftovers(&self.paths.data_dir);
            }
        }
        if self.updates.asked.as_ref().is_some_and(|asked| now >= asked.until || asked.waiting.is_empty()) {
            self.pages_answered();
        }
        if let Stage::Staged { restart_at: Some(at), .. } = &self.updates.stage
            && self.updates.asked.is_none()
            && now >= *at
        {
            self.ask_pages(true);
        }
        let restart_at = match &self.updates.stage {
            Stage::Staged { restart_at, .. } if self.updates.asked.is_none() => *restart_at,
            _ => None,
        };
        let asked = self.updates.asked.as_ref().map(|asked| asked.until);
        [self.updates.next_check, self.updates.remove_leftovers_at, restart_at, asked].into_iter().flatten().min()
    }

    pub(super) fn visible_update(&self) -> Option<&updater::UpdateInfo> {
        if no_updates() {
            return None;
        }
        let info = self.config.updates.cached_latest.as_ref()?;
        updater::is_visible_update(&self.config.updates, branding::APP_VERSION, info).then_some(info)
    }

    /// Open the card of the update (the pill in the bar, the About page).
    pub(super) fn show_update(&mut self) {
        self.open_internal_with_hash(InternalPage::Settings, "about");
    }

    pub(super) fn start_update_check(&mut self, manual: bool) {
        if no_updates() || !updater::may_check(&self.config.updates, manual) {
            return;
        }
        if self.updates.stage.is_busy() || self.updates.stage.is_waiting() {
            self.push_update_status();
            if !manual {
                // The one that is under way may fail: the daily check goes on.
                self.schedule_update_check(updater::RETRY_SECS);
            }
            return;
        }
        if manual {
            // Asking for updates also means asking about the one that was skipped.
            self.config.updates.skipped_version.clear();
        }
        if manual || !self.failure_is_told() {
            self.set_update_stage(Stage::Checking);
        }
        let prefs = &self.config.updates;
        let (etag, channel) = (prefs.etag.clone(), prefs.channel);
        let (proxy, window) = (self.proxy.clone(), self.views.window_id());
        updater::spawn_check_channel(branding::APP_VERSION.to_string(), etag, channel, move |outcome| {
            let _ = proxy.send_event(UserEvent::UpdateChecked { window, manual, outcome });
        });
    }

    /// The card says why an update stopped. A check that nobody asked for leaves that there: the
    /// first one comes two seconds after the start that tells it.
    fn failure_is_told(&self) -> bool {
        matches!(self.updates.stage, Stage::InstallFailed { .. })
    }

    pub(super) fn check_updates_channel(&mut self, channel: UpdateChannel) {
        self.config.updates.choose_channel(channel);
        self.save_updates();
        if self.config.updates.auto_check {
            self.start_update_check(true);
        } else if !self.updates.stage.is_busy() && !self.updates.stage.is_waiting() {
            // Choosing a channel is not asking to look: "Check now" does that.
            self.set_update_stage(Stage::Idle);
        }
    }

    pub(super) fn on_update_checked(&mut self, manual: bool, outcome: UpdateOutcome) {
        let prefs = &mut self.config.updates;
        let (found, new_etag) = match outcome {
            UpdateOutcome::UpdateAvailable { info, etag } => (Some(Some(info)), etag),
            UpdateOutcome::UpToDate { etag } => (Some(None), etag),
            UpdateOutcome::NotModified => (None, None),
            UpdateOutcome::Error(err) => {
                tracing::warn!("update check failed: {err}");
                // An automatic check fails in silence and tries again later.
                let key = updater::error_i18n_key(updater::classify_error(&err));
                if manual || !self.failure_is_told() {
                    self.set_update_stage(if manual { Stage::CheckFailed(key) } else { Stage::Idle });
                }
                self.schedule_update_check(updater::RETRY_SECS);
                return;
            }
        };
        prefs.last_checked = unix_now();
        if let Some(latest) = found {
            prefs.cached_latest = latest;
        }
        if let Some(etag) = new_etag {
            prefs.etag = etag;
        }
        self.save_updates();
        if manual || !self.failure_is_told() {
            let stage = if self.visible_update().is_some() || !manual { Stage::Idle } else { Stage::UpToDate };
            self.set_update_stage(stage);
        }
        self.schedule_update_check(0);
        if !manual {
            self.update_without_asking();
        }
    }

    /// Automatic updates are on and there is a new version: get it now. Not over the message that the
    /// last one failed: that is there until the next start.
    fn update_without_asking(&mut self) {
        if self.failure_is_told() {
            return;
        }
        let Some(info) = self.visible_update() else { return };
        if updater::may_install_itself(&self.config.updates, branding::APP_VERSION, &info.version)
            && *self.updates.can_install.get_or_init(update_install::supported)
        {
            self.download_update(true);
        }
    }

    /// No automatic update tries this version again. A click still does.
    fn remember_failed_update(&mut self, failure: &Failure) {
        if !failure.version.is_empty() {
            self.config.updates.remember_failure(&failure.version, failure.short_code());
            self.save_updates();
        }
    }

    pub(super) fn skip_update_version(&mut self, version: &str) {
        self.config.updates.skipped_version = version.trim().to_string();
        self.call_off_staged();
        self.save_updates();
        self.set_update_stage(Stage::Idle);
    }

    pub(super) fn open_update_release(&mut self) {
        let url = self
            .visible_update()
            .map(|u| u.release_url.clone())
            .filter(|u| u.starts_with("https://"))
            .unwrap_or_else(branding::releases_page_url);
        self.open_tab(&url, Placement::End);
    }

    fn save_updates(&mut self) {
        self.chrome_dirty = true;
        self.save_config();
    }

    // ------------------------------------------------------------------
    // Install and restart
    // ------------------------------------------------------------------

    /// "Update and restart", or "Try again".
    pub(super) fn install_update(&mut self) {
        if self.is_private() || no_updates() {
            return;
        }
        match &self.updates.stage {
            // It is coming already, without being asked for: now it was.
            stage if stage.is_busy() => self.updates.automatic = false,
            // The person saw the warning about downloads and private windows, and clicked again.
            Stage::AskRestart { prepared, .. } => {
                let prepared = prepared.clone();
                self.restart_into(&prepared);
            }
            Stage::Staged { .. } => self.restart_for_update(),
            Stage::NeedsPermission(prepared) => {
                let prepared = prepared.clone();
                self.updates.automatic = false;
                self.set_update_stage(Stage::Verifying);
                let (proxy, window) = (self.proxy.clone(), self.views.window_id());
                update_install::spawn_rest(&prepared, move |step| {
                    let _ = proxy.send_event(UserEvent::UpdateStep { window, step });
                });
            }
            _ => self.download_update(false),
        }
    }

    fn download_update(&mut self, automatic: bool) {
        let Some(info) = self.visible_update().cloned() else { return };
        self.updates.automatic = automatic;
        let stop = Arc::new(AtomicBool::new(false));
        self.updates.stop = automatic.then(|| stop.clone());
        self.set_update_stage(Stage::Downloading(0));
        let (proxy, window) = (self.proxy.clone(), self.views.window_id());
        update_install::spawn(info, &self.paths.data_dir, automatic, stop, move |step| {
            let _ = proxy.send_event(UserEvent::UpdateStep { window, step });
        });
    }

    pub(super) fn on_update_step(&mut self, step: Step) {
        // A report that was on its way when the person turned the automatic updates off.
        if self.updates.automatic && !self.config.updates.is_automatic() {
            return;
        }
        let stage = match step {
            Step::Downloading { percent } => Stage::Downloading(percent),
            Step::Verifying => Stage::Verifying,
            Step::Installing => Stage::Installing,
            Step::OpenedDisk => Stage::OpenedDisk,
            Step::Failed { failure, .. } if self.updates.automatic && failure.error.is_passing() => {
                // Nobody asked, and it can work later.
                self.schedule_update_check(updater::RETRY_SECS);
                Stage::Idle
            }
            Step::Failed { failure, command } => {
                if !failure.error.is_passing() {
                    self.remember_failed_update(&failure);
                }
                Stage::InstallFailed { failure, command }
            }
            Step::NeedsPermission(prepared) if self.updates.automatic => Stage::NeedsPermission(prepared),
            Step::NeedsPermission(prepared) | Step::Ready(prepared) if !self.updates.automatic => {
                self.restart_or_ask(prepared);
                return;
            }
            Step::NeedsPermission(prepared) | Step::Ready(prepared) => {
                // Whatever happens to this window, the next start has it.
                prepared.stage();
                self.updates.stage = Stage::Staged { prepared, restart_at: None, hidden: false };
                if self.may_restart_itself() {
                    self.ask_pages(false);
                }
                self.chrome_dirty = true;
                self.push_update_status();
                return;
            }
        };
        self.set_update_stage(stage);
    }

    fn restart_or_ask(&mut self, prepared: Prepared) {
        self.windows.borrow_mut().set_downloads(self.number, self.downloads.borrow().active_count());
        let (downloads, private_windows) = (self.windows.borrow().downloads(), private_mode::open_windows());
        if downloads == 0 && private_windows == 0 {
            self.restart_into(&prepared);
        } else {
            self.set_update_stage(Stage::AskRestart { prepared, downloads, private_windows });
        }
    }

    /// "Restart now" in the notice.
    pub(super) fn restart_for_update(&mut self) {
        let Stage::Staged { prepared, .. } = &self.updates.stage else { return };
        let prepared = prepared.clone();
        self.updates.asked = None;
        self.restart_or_ask(prepared);
        if matches!(self.updates.stage, Stage::AskRestart { .. }) {
            self.show_update();
        }
    }

    /// "Apply on close" in the notice: it goes in before the next window opens.
    pub(super) fn leave_update_for_later(&mut self) {
        self.updates.asked = None;
        if let Stage::Staged { restart_at, hidden, .. } = &mut self.updates.stage {
            (*restart_at, *hidden) = (None, true);
            self.chrome_dirty = true;
        }
    }

    /// The person skipped the version, or does not want automatic updates any more.
    pub(super) fn call_off_staged(&mut self) {
        if let Stage::Staged { prepared, .. } = &self.updates.stage {
            prepared.unstage();
            self.updates.asked = None;
            self.set_update_stage(Stage::Idle);
        }
    }

    /// The person did something in the top bar or an internal page, or used a shortcut.
    pub(super) fn note_action(&mut self) {
        let now = Instant::now();
        self.updates.last_action = Some(now);
        self.windows.borrow_mut().used(now);
    }

    /// The person clicked, typed or scrolled in the page of a tab.
    pub(super) fn note_page_use(&mut self, tab: TabId) {
        if let Some(touched) = &mut self.updates.touched {
            touched.insert(tab);
        }
        self.note_action();
    }

    pub(super) fn note_popup(&mut self) {
        self.updates.popup_opened = true;
    }

    /// Only a window that has just been opened, with nothing that a restart would stop.
    fn may_restart_itself(&self) -> bool {
        self.updates.opened_at.is_some_and(|at| at.elapsed() < JUST_OPENED)
            && self.config.onboarding_completed
            && !self.full_screen.is_on()
            && self.downloads.borrow().active_count() == 0
            && private_mode::open_windows() == 0
            && self.is_only_window()
            && self.is_normal()
            && !self.updates.popup_opened
            && !self.tabs.tabs().iter().any(|t| t.playing_audio)
    }

    /// Ask the open pages whether the person left something unsaved there.
    fn ask_pages(&mut self, last: bool) {
        let input = platform::last_input();
        let ask = |id: TabId| {
            if platform::SEES_INPUT && input.is_none() {
                return false; // no page was touched
            }
            let touched = self.updates.touched.as_ref().is_none_or(|pages| pages.contains(&id));
            self.views.eval_tab_with_result(id, &page_scripts::unsaved_probe(touched), ScriptKind::Unsaved)
        };
        let waiting = self.tabs.tabs().iter().map(|t| t.id).filter(|&id| ask(id)).collect();
        let most = Use::since(self.updates.last_action.max(input));
        self.updates.asked = Some(PagesAsked { waiting, until: Instant::now() + ASK_PAGES_LIMIT, most, last });
    }

    pub(super) fn on_unsaved_probe(&mut self, tab: TabId, result: &str) {
        if let Some(asked) = &mut self.updates.asked
            && asked.waiting.remove(&tab)
            && page_scripts::has_unsaved(result)
        {
            asked.most = Use::Unsaved;
        }
    }

    fn pages_answered(&mut self) {
        let Some(asked) = self.updates.asked.take() else { return };
        let most = if asked.waiting.is_empty() { asked.most } else { Use::Unsaved };
        let may = self.may_restart_itself();
        let Stage::Staged { prepared, restart_at, .. } = &mut self.updates.stage else { return };
        *restart_at = None;
        match next_step(most, asked.last) {
            Next::Restart if may => {
                let prepared = prepared.clone();
                self.restart_into(&prepared);
            }
            Next::CountDown if may => *restart_at = Some(Instant::now() + COUNTDOWN),
            _ => {}
        }
        self.chrome_dirty = true;
    }

    /// What the notice in the top bar says: nothing, that the update is ready, or in how many
    /// seconds the browser restarts.
    pub(super) fn update_notice(&self) -> Option<Option<u64>> {
        match &self.updates.stage {
            Stage::Staged { hidden: false, restart_at, .. } if self.updates.asked.is_none() || restart_at.is_some() => {
                Some(restart_at.map(|at| at.saturating_duration_since(Instant::now()).as_millis().div_ceil(1000) as u64))
            }
            _ => None,
        }
    }

    fn restart_into(&mut self, prepared: &Prepared) {
        match prepared.start_helper() {
            Ok(helper) => {
                self.set_update_stage(Stage::Restarting);
                self.restarting = true;
                self.restart_helper = Some(helper);
            }
            Err(failure) => {
                let _ = update_install::take_failure(&self.paths.data_dir); // told here
                self.remember_failed_update(&failure);
                self.set_update_stage(Stage::InstallFailed { failure, command: None });
            }
        }
    }

    /// The person wants to begin again with the same version: the engine takes something up only then.
    pub(super) fn restart_again(&mut self) {
        self.restarting = true;
        self.restart_helper = Some(Helper::Again);
    }

    /// The event loop closes every window when this returns something.
    pub fn take_restart(&mut self) -> Option<Helper> {
        self.restart_helper.take()
    }

    // ------------------------------------------------------------------
    // The card
    // ------------------------------------------------------------------

    fn set_update_stage(&mut self, stage: Stage) {
        self.updates.stage = stage;
        self.chrome_dirty = true;
        self.push_update_status();
    }

    /// Everything the card shows: the version that was found and what is happening with it.
    pub(super) fn update_status(&self) -> serde_json::Value {
        let mut status = self.updates.stage.to_json();
        status["type"] = json!("updateStatus");
        status["autoCheck"] = json!(self.config.updates.auto_check);
        status["channel"] = json!(self.config.updates.channel);
        if let Some(info) = self.visible_update() {
            let notes = info.notes.for_language(&self.config.language);
            status["available"] = json!({
                "version": info.version,
                "displayVersion": branding::format_display_version(&info.version),
                "name": info.display_name(),
                "channelName": branding::channel_name_for(&info.version),
                "summary": notes.summary,
                "highlights": notes.highlights,
                "canInstall": !self.is_private() && *self.updates.can_install.get_or_init(update_install::supported),
            });
        }
        status
    }

    pub(super) fn push_update_status(&self) {
        let targets: Vec<(TabId, Capability)> = [InternalPage::Settings, InternalPage::About]
            .into_iter()
            .flat_map(|page| self.tabs_showing(page).into_iter().filter_map(move |tab| Some((tab, page_cap(page)?))))
            .collect();
        if targets.is_empty() {
            return;
        }
        let status = self.update_status();
        for (tab, cap) in targets {
            self.send_to_page(tab, cap, &status);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unused_browser_restarts_at_once() {
        assert_eq!(next_step(Use::since(None), false), Next::Restart);
        for used in [Use::Before, Use::since(Some(Instant::now()))] {
            assert_eq!(next_step(used, false), Next::CountDown, "{used:?}");
        }
        // Five seconds later: gone on using it, or not.
        assert_eq!(next_step(Use::Before, true), Next::Restart);
        assert_eq!(next_step(Use::JustNow, true), Next::Wait);
        // Never in the middle of a form.
        for counted in [false, true] {
            assert_eq!(next_step(Use::Unsaved, counted), Next::Wait);
        }
    }
}
