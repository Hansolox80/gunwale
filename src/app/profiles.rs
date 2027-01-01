//! The panel of the profiles, and what the windows of this one say about it. The list is read from its file
//! each time: another profile is another process, and may have changed it.

use serde_json::json;

use super::overlay::PanelKind;
use super::{Browser, random_seed};
use crate::config::Paths;
use crate::ipc::ProfileAct;
use crate::profiles::{self, LIMIT, NotDeleted, Profiles};
use crate::{branding, i18n, platform};

const PANEL_WIDTH: f64 = 360.0;

impl Browser {
    /// What the profile of this window is called. `None` while there is only one.
    pub(super) fn read_profile_name(&self) -> Option<String> {
        let all = Profiles::load(&Paths::resolve()?);
        all.name(profiles::here(), &i18n::t(&self.config.language, "profiles.main")).map(str::to_string)
    }

    /// A window that comes to the front looks again: another process can have made, named or deleted one.
    pub(super) fn refresh_profile(&mut self) {
        let name = self.read_profile_name();
        if name != self.profile {
            self.profile = name;
            self.chrome_dirty = true;
            self.name_window();
        }
    }

    /// The title that the taskbar and the list of windows show.
    pub(super) fn name_window(&self) {
        let title = window_title(&self.config.language, self.app.as_ref().map(|a| a.name.as_str()), self.is_private(), self.profile.as_deref());
        self.views.window.set_title(&title);
    }

    pub(super) fn profiles_row(&self) -> Option<serde_json::Value> {
        let lang = self.config.language.as_str();
        platform::has_profiles().then(|| {
            json!({
                "label": i18n::t(lang, "contextMenu.profiles"),
                "action": "profiles",
                "shortcut": crate::keys::label(crate::ipc::Shortcut::OpenProfiles, lang),
            })
        })
    }

    /// `problem`: why the last thing was not done, a key of `profiles`, and the name that it is about.
    pub(super) fn show_profiles(&mut self, problem: Option<(&str, &str)>) {
        if !self.is_normal() || !platform::has_profiles() {
            return;
        }
        let Some(main) = Paths::resolve() else { return };
        let lang = self.config.language.as_str();
        let all = Profiles::load(&main);
        let unnamed = i18n::t(lang, "profiles.main");
        let row = |id: Option<&str>, name: &str| {
            json!({
                "id": id,
                "name": name,
                "here": profiles::here() == id,
                "open": profiles::is_open(&main, id),
            })
        };
        let first = if all.main.is_empty() { &unnamed } else { &all.main };
        let others = all.list.iter().map(|p| row(Some(&p.id), &p.name));
        let items: Vec<_> = std::iter::once(row(None, first)).chain(others).collect();
        let content = json!({
            "panel": "profiles",
            "items": items,
            "full": all.list.len() >= LIMIT,
            "limit": crate::workspaces::NAME_LIMIT,
            "problem": problem.map(|(key, name)| i18n::t(lang, &format!("profiles.{key}")).replace("{name}", name)),
        });
        let anchor = self.top_right_anchor(PANEL_WIDTH);
        self.show_panel(PanelKind::Profiles, anchor, content);
    }

    /// `id`: `None` is the main profile.
    pub(super) fn on_profile(&mut self, act: ProfileAct, id: Option<&str>, name: &str) {
        if !self.is_normal() || !platform::has_profiles() {
            return;
        }
        let Some(main) = Paths::resolve() else { return };
        let problem = match act {
            ProfileAct::Show => None,
            ProfileAct::Open => match profiles::open(id, &[]) {
                Ok(()) => return self.hide_overlay(),
                Err(e) => Some(failed(&e)),
            },
            ProfileAct::New => match profiles::create(&main, name, random_seed(), &self.config) {
                Ok(Some(new)) => match profiles::open(Some(&new), &[]) {
                    Ok(()) => {
                        self.refresh_profile();
                        return self.hide_overlay();
                    }
                    Err(e) => Some(failed(&e)),
                },
                Ok(None) => Some("nameTaken"),
                Err(e) => Some(failed(&e)),
            },
            ProfileAct::Rename => match profiles::rename(&main, id, name) {
                Ok(true) => None,
                Ok(false) => Some("nameTaken"),
                Err(e) => Some(failed(&e)),
            },
            ProfileAct::Remove => match profiles::delete(&main, id.unwrap_or_default()) {
                Ok(()) => None,
                Err(NotDeleted::Open) => Some("isOpen"),
                Err(NotDeleted::Failed(e)) => Some(failed(&e)),
            },
        };
        self.refresh_profile();
        let about = Profiles::load(&main).name(id, "").unwrap_or_default().to_string();
        self.show_profiles(problem.map(|key| (key, about.as_str())));
    }
}

fn failed(e: &std::io::Error) -> &'static str {
    tracing::error!("the profiles did not change: {e}");
    "failed"
}

/// `app`: the installed site that the window is for.
pub(super) fn window_title(lang: &str, app: Option<&str>, private: bool, profile: Option<&str>) -> String {
    let private = private.then(|| i18n::t(lang, "chrome.privateBadge"));
    let parts = [Some(app.unwrap_or(branding::APP_NAME)), private.as_deref(), profile];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" — ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_says_which_profile_it_is() {
        let name = branding::APP_NAME;
        assert_eq!(window_title("en", None, false, None), name);
        assert_eq!(window_title("en", None, false, Some("Work")), format!("{name} — Work"));
        assert_eq!(window_title("en", None, true, Some("Work")), format!("{name} — Private — Work"));
        assert_eq!(window_title("en", Some("Mail"), false, Some("Work")), "Mail — Work");
    }
}
