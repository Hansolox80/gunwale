//! Workspaces: the tabs of a window under a name, to close them and come back later.
//!
//! They are the sessions that `session.json` has, in a file of their own. Nothing of it stays in
//! memory: the panel reads the file when it opens, and the tabs of a workspace come back asleep.
//! It is saved when the person says so, never by itself.

use serde::{Deserialize, Serialize};

use crate::config::{Session, each_known, known};
use crate::downloads::is_direction_mark;

/// Letters in a name.
pub const NAME_LIMIT: usize = 60;
/// More than this and the list is no help any more.
pub const LIMIT: usize = 100;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Workspace {
    #[serde(deserialize_with = "known")]
    pub name: String,
    #[serde(deserialize_with = "known")]
    pub session: Session,
    /// The import that brought these tabs from another browser, so that undoing it takes them away. Not of
    /// a workspace that the person has saved since.
    #[serde(deserialize_with = "known", skip_serializing_if = "Option::is_none")]
    pub import: Option<String>,
}

/// What `workspaces.json` has, in the order they were made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Workspaces {
    #[serde(deserialize_with = "each_known")]
    pub list: Vec<Workspace>,
}

/// A name as it is kept: one line, without the characters that nobody sees. Empty when nothing is left.
pub fn clean_name(name: &str) -> String {
    let seen: String = name.chars().filter(|&c| !is_direction_mark(c) && c != '\u{200b}').collect();
    let words = seen.split_whitespace().collect::<Vec<_>>().join(" ");
    words.chars().take(NAME_LIMIT).collect::<String>().trim_end().to_string()
}

/// Two names that only differ in capital letters are the same one.
fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

impl Workspaces {
    pub fn find(&self, name: &str) -> Option<&Workspace> {
        self.list.iter().find(|w| same(&w.name, name))
    }

    /// Puts the tabs under `name`. One that has that name already gets them in its place. False when
    /// there is no name, no tab, or no room.
    pub fn save(&mut self, name: &str, mut session: Session) -> bool {
        let name = clean_name(name);
        if name.is_empty() || session.tabs.is_empty() {
            return false;
        }
        // A window has one. The name is that of the workspace itself.
        (session.windows, session.workspace) = (Vec::new(), None);
        if let Some(old) = self.list.iter_mut().find(|w| same(&w.name, &name)) {
            *old = Workspace { name, session, import: None };
            return true;
        }
        if self.list.len() >= LIMIT {
            return false;
        }
        self.list.push(Workspace { name, session, import: None });
        true
    }

    /// Whether these tabs are kept already, whatever the name.
    pub fn has_tabs(&self, session: &Session) -> bool {
        let same = |w: &Workspace| w.session.tabs.iter().map(|t| &t.url).eq(session.tabs.iter().map(|t| &t.url));
        self.list.iter().any(same)
    }

    /// Puts the tabs that `import` brought under `name`, or "name 2" when that is taken: nothing that is
    /// there changes. Returns the name, or `None` as [`save`](Self::save) does.
    pub fn add_imported(&mut self, name: &str, session: Session, import: &str) -> Option<String> {
        let name = clean_name(name);
        let numbered = |n: usize| {
            let short: String = name.chars().take(NAME_LIMIT - 4).collect();
            format!("{} {n}", short.trim_end())
        };
        let free = std::iter::once(name.clone()).chain((2..).map(numbered)).find(|name| self.find(name).is_none())?;
        if !self.save(&free, session) {
            return None;
        }
        self.list.last_mut()?.import = Some(import.to_string());
        Some(free)
    }

    /// Takes away what `import` brought. False when nothing is left of it.
    pub fn undo_import(&mut self, import: &str) -> bool {
        let before = self.list.len();
        self.list.retain(|w| w.import.as_deref() != Some(import));
        self.list.len() < before
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.list.len();
        self.list.retain(|w| !same(&w.name, name));
        self.list.len() < before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SessionTab;

    fn tabs(urls: &[&str]) -> Session {
        let tab = |url: &&str| SessionTab { url: (*url).to_string(), ..Default::default() };
        Session { tabs: urls.iter().map(tab).collect(), ..Default::default() }
    }

    #[test]
    fn a_name_has_one_set_of_tabs() {
        let mut all = Workspaces::default();
        assert!(all.save("  Trip to\n Lisbon ", tabs(&["https://a.example/"])));
        assert!(all.save("Work", tabs(&["https://b.example/"])));
        assert!(all.save("trip to lisbon", tabs(&["https://c.example/", "https://d.example/"])));
        let names: Vec<&str> = all.list.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, ["trip to lisbon", "Work"], "in its place");
        assert_eq!(all.find("TRIP TO LISBON").map(|w| w.session.tabs.len()), Some(2));
        assert!(!all.save(" \u{202e}\u{200b} ", tabs(&["https://a.example/"])), "nothing that can be read");
        assert!(!all.save("Empty", Session::default()));
        assert!(all.remove("work") && !all.remove("work"));
        for n in 0..LIMIT {
            all.save(&format!("n {n}"), tabs(&["https://a.example/"]));
        }
        assert_eq!(all.list.len(), LIMIT);
        assert!(all.save("n 1", tabs(&["https://z.example/"])), "a full list can still be changed");
        assert_eq!(clean_name(&"é".repeat(200)).chars().count(), NAME_LIMIT);
    }

    #[test]
    fn a_file_of_another_version_loses_only_what_it_cannot_say() {
        let text = r#"{"list":[{"name":"A","color":"later",
            "session":{"tabs":[{"url":"https://a.example/","pinned":"?"}],"groups":7}},{"name":[]}]}"#;
        let read: Workspaces = serde_json::from_str(text).unwrap();
        assert_eq!((read.list.len(), read.list[0].name.as_str()), (2, "A"));
        assert_eq!(read.list[0].session, tabs(&["https://a.example/"]));
        let mut all = Workspaces::default();
        // Of a window that belongs to another one, with other windows next to it.
        let of_b = Session { workspace: Some("B".into()), windows: vec![tabs(&["x"])], ..tabs(&["https://a.example/"]) };
        all.save("A", of_b);
        let again: Workspaces = serde_json::from_str(&serde_json::to_string(&all).unwrap()).unwrap();
        assert_eq!(again, all);
        assert_eq!(again.list[0].session, tabs(&["https://a.example/"]));
    }

    #[test]
    fn imported_tabs_change_nothing_and_can_go_again() {
        let mut all = Workspaces::default();
        all.save("Brave", tabs(&["https://mine.example/"]));
        let came = tabs(&["https://a.example/", "https://b.example/"]);
        assert!(!all.has_tabs(&came));
        assert_eq!(all.add_imported("Brave", came.clone(), "one").as_deref(), Some("Brave 2"));
        assert!(all.has_tabs(&came), "a second import brings nothing new");
        assert_eq!(all.find("brave").map(|w| w.session.tabs.len()), Some(1), "the person's own stays");
        let long = "é".repeat(80);
        let names = [0, 1].map(|_| all.add_imported(&long, came.clone(), "two").unwrap());
        assert!(names[0] != names[1] && names.iter().all(|n| clean_name(n) == *n), "{names:?}");
        all = serde_json::from_str(&serde_json::to_string(&all).unwrap()).unwrap();
        assert!(all.undo_import("one") && !all.undo_import("one"));
        assert_eq!(all.list.len(), 3);
        // Saved again by the person: it is theirs now.
        all.save(&names[0], came.clone());
        assert!(all.undo_import("two"));
        assert_eq!(all.list.iter().map(|w| &*w.name).collect::<Vec<_>>(), ["Brave", &*names[0]]);
        assert_eq!(all.add_imported(" ", came, "three"), None);
    }
}
