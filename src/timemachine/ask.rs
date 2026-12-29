//! What our pages ask of the Time Machine: one message (`IpcMessage::TimeMachine`) with one of these.

use serde::Deserialize;

use super::CaptureMode;
use super::live::Keep;
use crate::ipc::Capability;

/// Longest note, and longest name of a session (letters).
pub const NOTE_LIMIT: usize = 500;
pub const NAME_LIMIT: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Format {
    /// One file with its pictures in it, to look at anywhere.
    Html,
    Markdown,
    Text,
    Links,
}

/// Where the tabs of a saved session go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RestoreTo {
    NewWindow,
    /// In the place of what is open, which is saved first.
    Replace,
    /// Next to the tabs of this window.
    Here,
}

/// A tab of a saved session: its window and its place there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Pick(pub usize, pub usize);

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "what", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum Ask {
    /// The preferences, the space that is taken and the domains.
    State,
    /// Only the space (Settings).
    Usage,
    Timeline {
        domain: String,
        #[serde(default)]
        page: Option<i64>,
    },
    /// One snapshot, and the one before it.
    Snapshot { id: i64 },
    /// Where the page at this address is kept.
    Find { url: String },
    Text { id: i64 },
    Links { id: i64 },
    Images { id: i64 },
    Compare {
        a: i64,
        b: i64,
        /// Also the lines that are the same.
        #[serde(default)]
        all: bool,
    },
    Search { text: String },
    Icons { origins: Vec<String> },

    Pin { id: i64, on: bool },
    Note { id: i64, text: String },
    Delete { id: i64 },
    DeletePage { id: i64 },
    DeleteDomain { domain: String },
    DeleteUnpinned,

    Mode { mode: CaptureMode },
    Watch { domain: String, on: bool },
    Never { domain: String, on: bool },

    /// Save the page of the active tab (the panel of the toolbar button).
    SaveTab {
        #[serde(default)]
        keep: Keep,
    },
    /// The files of a page that was saved with its scripts, and where it runs.
    Scripts { id: i64 },
    /// One text of it.
    Script { id: i64, n: i64 },
    /// What the person made of it. Without a text: the one that was saved again.
    EditScript { id: i64, n: i64, #[serde(default)] text: Option<String> },
    /// Save the page of this snapshot as it is now, to compare the two.
    CompareNow { id: i64 },
    /// Open the page of the Time Machine at a snapshot.
    Show {
        #[serde(default)]
        id: Option<i64>,
        #[serde(default)]
        compare: bool,
    },
    Open { url: String },
    Copy { text: String },
    CopyText { id: i64 },
    Export {
        id: i64,
        #[serde(rename = "as")]
        format: Format,
    },
    SaveImage { id: i64, hash: String },

    Sessions,
    Session { id: i64 },
    SaveSession { name: String },
    NameSession { id: i64, name: String },
    PinSession { id: i64, on: bool },
    DeleteSession { id: i64 },
    Restore {
        id: i64,
        to: RestoreTo,
        /// Only these tabs. Empty: all of them.
        #[serde(default)]
        picks: Vec<Pick>,
    },
}

impl Ask {
    /// Who may ask this. The page of the Time Machine may ask everything but what the panel is for.
    pub fn is_allowed(&self, cap: Capability) -> bool {
        match cap {
            Capability::TimeMachine => !matches!(self, Self::SaveTab { .. }),
            Capability::Overlay => matches!(self, Self::SaveTab { .. } | Self::Show { .. }),
            Capability::Settings => matches!(self, Self::Usage | Self::DeleteUnpinned),
            _ => false,
        }
    }

    /// The person did something, the page didn't only fill itself.
    pub fn is_action(&self) -> bool {
        !matches!(
            self,
            Self::State
                | Self::Usage
                | Self::Timeline { .. }
                | Self::Snapshot { .. }
                | Self::Find { .. }
                | Self::Text { .. }
                | Self::Links { .. }
                | Self::Images { .. }
                | Self::Scripts { .. }
                | Self::Script { .. }
                | Self::Compare { .. }
                | Self::Icons { .. }
                | Self::Sessions
                | Self::Session { .. }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(json: &str) -> Ask {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn questions_are_read_from_json() {
        assert_eq!(ask(r#"{"what":"state"}"#), Ask::State);
        assert_eq!(ask(r#"{"what":"timeline","domain":"a.example"}"#), Ask::Timeline { domain: "a.example".into(), page: None });
        assert_eq!(ask(r#"{"what":"export","id":3,"as":"markdown"}"#), Ask::Export { id: 3, format: Format::Markdown });
        assert_eq!(
            ask(r#"{"what":"restore","id":3,"to":"newWindow","picks":[[0,2],[1,0]]}"#),
            Ask::Restore { id: 3, to: RestoreTo::NewWindow, picks: vec![Pick(0, 2), Pick(1, 0)] }
        );
        for bad in [r#"{"what":"nothing"}"#, r#"{"what":"pin","id":1}"#, r#"{"what":"delete","id":1,"sql":"x"}"#, r#"{"what":"pin","id":-1.5,"on":true}"#] {
            assert!(serde_json::from_str::<Ask>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn who_may_ask_what() {
        use Capability as C;
        let save = ask(r#"{"what":"saveTab"}"#);
        assert_eq!(save, Ask::SaveTab { keep: Keep::Look }, "scripts only when somebody says so");
        assert_eq!(ask(r#"{"what":"saveTab","keep":"scripts"}"#), Ask::SaveTab { keep: Keep::Scripts });
        for scripts in [r#"{"what":"scripts","id":1}"#, r#"{"what":"script","id":1,"n":0}"#, r#"{"what":"editScript","id":1,"n":0,"text":"x"}"#] {
            let scripts = ask(scripts);
            assert!(scripts.is_allowed(C::TimeMachine) && !scripts.is_allowed(C::Overlay) && !scripts.is_allowed(C::Settings));
            assert_eq!(scripts.is_action(), matches!(scripts, Ask::EditScript { .. }));
        }
        let delete = Ask::DeleteDomain { domain: "a".into() };
        assert!(save.is_allowed(C::Overlay) && !save.is_allowed(C::TimeMachine) && !save.is_allowed(C::Settings));
        assert!(delete.is_allowed(C::TimeMachine) && !delete.is_allowed(C::Overlay) && !delete.is_allowed(C::Settings));
        assert!(Ask::DeleteUnpinned.is_allowed(C::Settings) && Ask::Usage.is_allowed(C::Settings));
        for cap in [C::Web, C::Chrome, C::History, C::Bookmarks, C::Downloads, C::About, C::Welcome, C::Passwords, C::Stats, C::ErrorPage] {
            assert!(!Ask::State.is_allowed(cap) && !save.is_allowed(cap) && !delete.is_allowed(cap), "{cap:?}");
        }
    }
}
