//! The panel of the workspaces, and what it asks for. The file is read each time: it is small, only
//! the person asks for it, and another window can have changed it.

use serde_json::json;

use super::overlay::PanelKind;
use super::timemachine::commit_of;
use super::{Browser, is_new_tab, session_of};
use crate::config::{Session, load_json_or_default, save_json};
use crate::ipc::WorkspaceAct;
use crate::timemachine::ask::RestoreTo;
use crate::workspaces::Workspaces;

const PANEL_WIDTH: f64 = 340.0;

impl Browser {
    fn workspaces(&self) -> Workspaces {
        load_json_or_default(&self.paths.workspaces_file())
    }

    /// Private windows keep nothing, so they have none.
    pub(super) fn show_workspaces(&mut self, failed: bool) {
        if self.is_private() {
            return;
        }
        let all = self.workspaces();
        let current = self.workspace.as_deref().and_then(|name| all.find(name)).map(|w| w.name.as_str());
        let items: Vec<_> =
            all.list.iter().map(|w| json!({ "name": w.name, "tabs": w.session.tabs.len() })).collect();
        let content = json!({
            "panel": "workspaces",
            "items": items,
            "current": current,
            "canSave": !self.has_only_new_tabs(),
            "limit": crate::workspaces::NAME_LIMIT,
            "failed": failed,
        });
        let anchor = self.top_right_anchor(PANEL_WIDTH);
        self.show_panel(PanelKind::Workspaces, anchor, content);
    }

    fn has_only_new_tabs(&self) -> bool {
        self.tabs.tabs().iter().all(|t| is_new_tab(&t.url))
    }

    pub(super) fn on_workspace(&mut self, act: WorkspaceAct, name: &str) {
        if self.is_private() {
            return;
        }
        let mut all = self.workspaces();
        let changed = match act {
            WorkspaceAct::Open => {
                let Some(mut session) = all.find(name).map(|w| w.session.clone()) else {
                    return self.show_workspaces(false);
                };
                session.workspace = Some(name.to_string());
                self.hide_overlay();
                // A window with nothing in it is the place for them. Tabs that are open stay.
                let to = if self.has_only_new_tabs() { RestoreTo::Replace } else { RestoreTo::NewWindow };
                return self.restore_commit(vec![session], to);
            }
            // As in the sessions of the Time Machine: without the keys that an address can hold.
            WorkspaceAct::Save if self.has_only_new_tabs() => false,
            WorkspaceAct::Save => all.save(name, commit_of(session_of(&self.tabs, false, false))),
            WorkspaceAct::Remove => all.remove(name),
        };
        let written = changed && self.write_workspaces(&all);
        if written && act == WorkspaceAct::Save {
            self.workspace = Some(crate::workspaces::clean_name(name));
            self.session_dirty = true;
        }
        self.show_workspaces(!written);
    }

    fn write_workspaces(&self, all: &Workspaces) -> bool {
        save_json(&self.paths.workspaces_file(), all)
            .inspect_err(|e| tracing::error!("the workspaces were not written: {e}"))
            .is_ok()
    }

    /// The tabs that an import found in another browser, unless they are here already.
    pub(super) fn new_tabs_of_import(&self, found: Session) -> Option<Session> {
        let session = commit_of(found);
        (!session.tabs.is_empty() && !self.workspaces().has_tabs(&session)).then_some(session)
    }

    /// They get a workspace with the name of that browser. Returns the name.
    pub(super) fn keep_imported_tabs(&self, from: &str, session: Session, import: &str) -> Option<String> {
        let mut all = self.workspaces();
        all.add_imported(from, session, import).filter(|_| self.write_workspaces(&all))
    }

    pub(super) fn forget_imported_tabs(&self, import: &str) {
        let mut all = self.workspaces();
        if all.undo_import(import) {
            self.write_workspaces(&all);
        }
    }
}
