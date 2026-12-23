//! Updates as the window sees them: when to look for one, what the update card shows, and the
//! restart into the new version. The network is in `updater.rs`, the files in `update_install.rs`.

use std::cell::OnceCell;
use std::time::{Duration, Instant};

use serde_json::json;

use super::{Browser, UserEvent, page_cap, unix_now};
use crate::ipc::Capability;
use crate::private_mode;
use crate::protocol::InternalPage;
use crate::tabs::{Placement, TabId};
use crate::updater::{self, UpdateChannel, UpdateOutcome};
use crate::branding;
use crate::update_install::{self, Helper, Prepared, Step};

/// Time for the helper of the last update to end, so its folder can go away.
const LEFTOVERS_AFTER: Duration = Duration::from_secs(30);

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
    Restarting,
    OpenedDisk,
    InstallFailed { key: &'static str, command: Option<String> },
}

impl Stage {
    fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading(_) | Self::Verifying | Self::Installing | Self::Restarting
        )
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
            Self::InstallFailed { key, command } => {
                json!({ "stage": "installFailed", "errorKey": key, "command": command })
            }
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
}

impl Browser {
    pub(super) fn start_updates(&mut self) {
        if self.is_private() {
            return;
        }
        let now = Instant::now();
        self.schedule_update_check(updater::STARTUP_DELAY_SECS);
        if update_install::has_leftovers(&self.paths.data_dir) {
            self.updates.remove_leftovers_at = Some(now + LEFTOVERS_AFTER);
            if let Some(error) = update_install::take_failure(&self.paths.data_dir) {
                tracing::warn!("the last update was undone: {error:?}");
                self.updates.stage = Stage::InstallFailed { key: error.i18n_key(), command: None };
                self.show_update();
            }
        }
    }

    /// Plan the next automatic check: at most one a day, also when the window stays open for days.
    pub(super) fn schedule_update_check(&mut self, at_least_secs: u64) {
        self.updates.next_check = (!self.is_private())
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
            if !self.updates.stage.is_busy() && !matches!(self.updates.stage, Stage::AskRestart { .. }) {
                update_install::remove_leftovers(&self.paths.data_dir);
            }
        }
        [self.updates.next_check, self.updates.remove_leftovers_at].into_iter().flatten().min()
    }

    pub(super) fn visible_update(&self) -> Option<&updater::UpdateInfo> {
        let info = self.config.updates.cached_latest.as_ref()?;
        updater::is_visible_update(&self.config.updates, branding::APP_VERSION, info).then_some(info)
    }

    /// Open the card of the update (the pill in the bar, the About page).
    pub(super) fn show_update(&mut self) {
        self.open_internal_with_hash(InternalPage::Settings, "about");
    }

    pub(super) fn start_update_check(&mut self, manual: bool) {
        if self.updates.stage.is_busy() || matches!(self.updates.stage, Stage::AskRestart { .. }) {
            self.push_update_status();
            return;
        }
        if manual {
            // Asking for updates also means asking about the one that was skipped.
            self.config.updates.skipped_version.clear();
        }
        self.set_update_stage(Stage::Checking);
        let prefs = &self.config.updates;
        let (etag, channel) = (prefs.etag.clone(), prefs.channel);
        let (proxy, window) = (self.proxy.clone(), self.views.window_id());
        updater::spawn_check_channel(branding::APP_VERSION.to_string(), etag, channel, move |outcome| {
            let _ = proxy.send_event(UserEvent::UpdateChecked { window, manual, outcome });
        });
    }

    pub(super) fn check_updates_channel(&mut self, channel: UpdateChannel) {
        self.config.updates.choose_channel(channel);
        self.save_updates();
        self.start_update_check(true);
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
                self.set_update_stage(if manual { Stage::CheckFailed(key) } else { Stage::Idle });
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
        let stage = if self.visible_update().is_some() || !manual { Stage::Idle } else { Stage::UpToDate };
        self.set_update_stage(stage);
        self.schedule_update_check(0);
    }

    pub(super) fn skip_update_version(&mut self, version: &str) {
        self.config.updates.skipped_version = version.trim().to_string();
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
        if self.storage_policy.allows_config_write() {
            self.save_file(self.paths.config_file(), &self.config);
        }
    }

    // ------------------------------------------------------------------
    // Install and restart
    // ------------------------------------------------------------------

    /// "Update and restart".
    pub(super) fn install_update(&mut self) {
        if self.is_private() || self.updates.stage.is_busy() {
            return;
        }
        // The person saw the warning about downloads and private windows, and clicked again.
        if let Stage::AskRestart { prepared, .. } = &self.updates.stage {
            let prepared = prepared.clone();
            self.restart_into(&prepared);
            return;
        }
        let Some(info) = self.visible_update().cloned() else { return };
        self.set_update_stage(Stage::Downloading(0));
        let (proxy, window) = (self.proxy.clone(), self.views.window_id());
        update_install::spawn(info, self.paths.data_dir.clone(), move |step| {
            let _ = proxy.send_event(UserEvent::UpdateStep { window, step });
        });
    }

    pub(super) fn on_update_step(&mut self, step: Step) {
        let stage = match step {
            Step::Downloading { percent } => Stage::Downloading(percent),
            Step::Verifying => Stage::Verifying,
            Step::Installing => Stage::Installing,
            Step::OpenedDisk => Stage::OpenedDisk,
            Step::Failed { error, command } => Stage::InstallFailed { key: error.i18n_key(), command },
            Step::Ready(prepared) => {
                let (downloads, private_windows) = (self.downloads.borrow().active_count(), private_mode::open_windows());
                if downloads == 0 && private_windows == 0 {
                    self.restart_into(&prepared);
                    return;
                }
                Stage::AskRestart { prepared, downloads, private_windows }
            }
        };
        self.set_update_stage(stage);
    }

    fn restart_into(&mut self, prepared: &Prepared) {
        match prepared.start_helper() {
            Ok(helper) => {
                self.set_update_stage(Stage::Restarting);
                self.restarting = true;
                self.restart_helper = Some(helper);
            }
            Err(error) => self.set_update_stage(Stage::InstallFailed { key: error.i18n_key(), command: None }),
        }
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
                "canInstall": self.updates.can_install.get_or_init(update_install::supported),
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
