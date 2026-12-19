//! Typed IPC between the web UIs and Rust, plus the authorisation rules.
//!
//! Security model:
//! * Every message is tagged with where it came from (the top bar, or a tab)
//!   *by Rust* when the web view is created, never by the page itself.
//! * A message from a tab is additionally classified by the URL that sent it:
//!   only our own internal pages get a privileged capability.
//! * External websites ([`Capability::Web`]) may only send keyboard shortcuts,
//!   and only with the per-tab secret token that our initialization script
//!   keeps inside a closure (page scripts cannot read it).

use serde::{Deserialize, Serialize};

use crate::config::{Config, QuickLink};
use crate::protocol::{self, InternalPage};
use crate::tabs::TabId;

/// Which web view a message came from (set by Rust, not by the page).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Chrome,
    Tab(TabId),
}

/// What a sender is allowed to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// The top bar: full tab and navigation control.
    Chrome,
    /// `scheme://settings`: read/write preferences.
    Settings,
    /// `scheme://newtab`: navigate and edit quick links.
    NewTab,
    /// `scheme://about`: read-only stats.
    About,
    /// Any website: keyboard shortcuts only.
    Web,
}

impl Capability {
    /// Classify a sender. `url` is the URL the engine reports for the message.
    pub fn of(source: Source, url: &str) -> Capability {
        match source {
            // The top bar view only ever loads the chrome page (its navigation
            // handler blocks everything else), but verify anyway.
            Source::Chrome => match protocol::page_of(url) {
                Some(InternalPage::Chrome) => Capability::Chrome,
                _ => Capability::Web,
            },
            Source::Tab(_) => match protocol::page_of(url) {
                Some(InternalPage::Settings) => Capability::Settings,
                Some(InternalPage::NewTab) => Capability::NewTab,
                Some(InternalPage::About) => Capability::About,
                // A tab can never hold chrome privileges, even if it somehow
                // managed to load the chrome page.
                Some(InternalPage::Chrome) | None => Capability::Web,
            },
        }
    }
}

/// Keyboard shortcuts. Names match `ui/shared/common.js` and the init script.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Shortcut {
    NewTab,
    CloseTab,
    ReopenClosedTab,
    FocusAddressBar,
    Reload,
    NextTab,
    PreviousTab,
    #[serde(rename = "tab-1")]
    Tab1,
    #[serde(rename = "tab-2")]
    Tab2,
    #[serde(rename = "tab-3")]
    Tab3,
    #[serde(rename = "tab-4")]
    Tab4,
    #[serde(rename = "tab-5")]
    Tab5,
    #[serde(rename = "tab-6")]
    Tab6,
    #[serde(rename = "tab-7")]
    Tab7,
    #[serde(rename = "tab-8")]
    Tab8,
    LastTab,
    Back,
    Forward,
    OpenSettings,
    ToggleFullscreen,
}

impl Shortcut {
    /// 1-based tab index for `Ctrl+1..8`.
    pub fn tab_number(self) -> Option<usize> {
        Some(match self {
            Shortcut::Tab1 => 1,
            Shortcut::Tab2 => 2,
            Shortcut::Tab3 => 3,
            Shortcut::Tab4 => 4,
            Shortcut::Tab5 => 5,
            Shortcut::Tab6 => 6,
            Shortcut::Tab7 => 7,
            Shortcut::Tab8 => 8,
            _ => return None,
        })
    }
}

/// Actions from the tab context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabAction {
    Duplicate,
    TogglePin,
    Sleep,
    Close,
    CloseOthers,
}

impl TabAction {
    pub const ALL: [TabAction; 5] = [Self::Duplicate, Self::TogglePin, Self::Sleep, Self::Close, Self::CloseOthers];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Duplicate => "duplicate",
            Self::TogglePin => "toggle-pin",
            Self::Sleep => "sleep",
            Self::Close => "close",
            Self::CloseOthers => "close-others",
        }
    }

    /// Encode as a native menu item id: `tab:<action>:<id>`.
    pub fn menu_id(self, tab: TabId) -> String {
        format!("tab:{}:{tab}", self.as_str())
    }

    pub fn parse_menu_id(id: &str) -> Option<(TabAction, TabId)> {
        let mut parts = id.splitn(3, ':');
        if parts.next()? != "tab" {
            return None;
        }
        let action = parts.next()?;
        let tab = parts.next()?.parse().ok()?;
        Self::ALL.into_iter().find(|a| a.as_str() == action).map(|a| (a, tab))
    }
}

/// Every message a web UI can send.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "cmd", rename_all = "camelCase", deny_unknown_fields)]
pub enum IpcMessage {
    // --- top bar -----------------------------------------------------------
    /// The UI finished loading and wants its initial state.
    Ready,
    NewTab {
        #[serde(default)]
        url: Option<String>,
    },
    ActivateTab {
        id: TabId,
    },
    CloseTab {
        id: TabId,
    },
    ReopenClosedTab,
    TabContextMenu {
        id: TabId,
        x: f64,
        y: f64,
    },
    TabAction {
        id: TabId,
        action: TabAction,
    },
    Back,
    Forward,
    Reload,
    Stop,
    Home,
    OpenSettings,
    SleepInactiveTabs,
    /// Escape in the address bar: give focus back to the page.
    FocusPage,
    // --- top bar + new tab page -------------------------------------------
    /// Omnibox / search box submission.
    Navigate {
        input: String,
    },
    // --- keyboard shortcuts (any sender; websites need the token) ----------
    Shortcut {
        action: Shortcut,
        #[serde(default)]
        token: Option<String>,
    },
    // --- internal pages ----------------------------------------------------
    /// Ask for the page's state (config, stats, quick links...).
    GetState,
    SaveConfig {
        config: Box<Config>,
    },
    ResetConfig,
    ClearBrowsingData,
    SaveQuickLinks {
        links: Vec<QuickLink>,
    },
}

/// Why a message was refused (logged, never shown to pages).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denied {
    Malformed,
    NotAllowed,
    BadToken,
}

/// Parse and authorise a raw message. `tab_token` is the secret of the
/// sending tab (if the sender is a tab).
pub fn authorize(cap: Capability, body: &str, tab_token: Option<&str>) -> Result<IpcMessage, Denied> {
    // Cap the size: no legitimate UI message comes close.
    if body.len() > 64 * 1024 {
        return Err(Denied::Malformed);
    }
    let msg: IpcMessage = serde_json::from_str(body).map_err(|_| Denied::Malformed)?;
    if !is_allowed(cap, &msg) {
        return Err(Denied::NotAllowed);
    }
    if cap == Capability::Web {
        let IpcMessage::Shortcut { token, .. } = &msg else { return Err(Denied::NotAllowed) };
        match (token.as_deref(), tab_token) {
            (Some(given), Some(expected)) if constant_time_eq(given.as_bytes(), expected.as_bytes()) => {}
            _ => return Err(Denied::BadToken),
        }
    }
    Ok(msg)
}

/// The capability table.
pub fn is_allowed(cap: Capability, msg: &IpcMessage) -> bool {
    use IpcMessage as M;
    match cap {
        Capability::Chrome => matches!(
            msg,
            M::Ready
                | M::NewTab { .. }
                | M::ActivateTab { .. }
                | M::CloseTab { .. }
                | M::ReopenClosedTab
                | M::TabContextMenu { .. }
                | M::TabAction { .. }
                | M::Back
                | M::Forward
                | M::Reload
                | M::Stop
                | M::Home
                | M::OpenSettings
                | M::SleepInactiveTabs
                | M::FocusPage
                | M::Navigate { .. }
                | M::Shortcut { .. }
        ),
        Capability::Settings => matches!(
            msg,
            M::GetState
                | M::SaveConfig { .. }
                | M::ResetConfig
                | M::ClearBrowsingData
                | M::SleepInactiveTabs
                | M::Shortcut { .. }
        ),
        Capability::NewTab => {
            matches!(
                msg,
                M::GetState | M::Navigate { .. } | M::SaveQuickLinks { .. } | M::OpenSettings | M::Shortcut { .. }
            )
        }
        Capability::About => matches!(msg, M::GetState | M::Shortcut { .. }),
        Capability::Web => matches!(msg, M::Shortcut { .. }),
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::branding::PROTOCOL_SCHEME;

    fn internal(host: &str) -> String {
        InternalPage::from_host(host).unwrap().load_url()
    }

    #[test]
    fn capability_classification() {
        assert_eq!(Capability::of(Source::Chrome, &internal("chrome")), Capability::Chrome);
        assert_eq!(Capability::of(Source::Chrome, "https://evil.com/"), Capability::Web);
        assert_eq!(Capability::of(Source::Tab(1), &internal("settings")), Capability::Settings);
        assert_eq!(Capability::of(Source::Tab(1), &internal("newtab")), Capability::NewTab);
        assert_eq!(Capability::of(Source::Tab(1), &internal("about")), Capability::About);
        assert_eq!(Capability::of(Source::Tab(1), &internal("chrome")), Capability::Web);
        assert_eq!(Capability::of(Source::Tab(1), "https://example.com/"), Capability::Web);
        assert_eq!(
            Capability::of(Source::Tab(1), &format!("https://example.com/{PROTOCOL_SCHEME}://settings")),
            Capability::Web
        );
    }

    #[test]
    fn websites_cannot_send_privileged_commands() {
        for body in [
            r#"{"cmd":"saveConfig","config":{}}"#,
            r#"{"cmd":"newTab"}"#,
            r#"{"cmd":"closeTab","id":1}"#,
            r#"{"cmd":"getState"}"#,
            r#"{"cmd":"navigate","input":"x"}"#,
            r#"{"cmd":"clearBrowsingData"}"#,
        ] {
            assert_eq!(authorize(Capability::Web, body, Some("t")), Err(Denied::NotAllowed), "{body}");
        }
    }

    #[test]
    fn website_shortcuts_need_the_right_token() {
        let ok = r#"{"cmd":"shortcut","action":"new-tab","token":"secret"}"#;
        assert!(matches!(
            authorize(Capability::Web, ok, Some("secret")),
            Ok(IpcMessage::Shortcut { action: Shortcut::NewTab, .. })
        ));
        assert_eq!(authorize(Capability::Web, ok, Some("other")), Err(Denied::BadToken));
        assert_eq!(authorize(Capability::Web, ok, None), Err(Denied::BadToken));
        let missing = r#"{"cmd":"shortcut","action":"new-tab"}"#;
        assert_eq!(authorize(Capability::Web, missing, Some("secret")), Err(Denied::BadToken));
    }

    #[test]
    fn internal_pages_have_narrow_capabilities() {
        let save = r#"{"cmd":"saveConfig","config":{}}"#;
        assert!(authorize(Capability::Settings, save, None).is_ok());
        assert_eq!(authorize(Capability::NewTab, save, None), Err(Denied::NotAllowed));
        assert_eq!(authorize(Capability::About, save, None), Err(Denied::NotAllowed));
        let links = r#"{"cmd":"saveQuickLinks","links":[{"title":"a","url":"a.com"}]}"#;
        assert!(authorize(Capability::NewTab, links, None).is_ok());
        assert_eq!(authorize(Capability::Settings, links, None), Err(Denied::NotAllowed));
        let close = r#"{"cmd":"closeTab","id":3}"#;
        assert_eq!(authorize(Capability::Settings, close, None), Err(Denied::NotAllowed));
        assert!(authorize(Capability::Chrome, close, None).is_ok());
    }

    #[test]
    fn malformed_messages_are_rejected() {
        for body in
            ["", "null", "{}", r#"{"cmd":"rmRf"}"#, r#"{"cmd":"closeTab"}"#, r#"{"cmd":"closeTab","id":1,"extra":1}"#]
        {
            assert_eq!(authorize(Capability::Chrome, body, None), Err(Denied::Malformed), "{body}");
        }
        let huge = format!(r#"{{"cmd":"navigate","input":"{}"}}"#, "a".repeat(70_000));
        assert_eq!(authorize(Capability::Chrome, &huge, None), Err(Denied::Malformed));
    }

    #[test]
    fn shortcut_names() {
        let s: Shortcut = serde_json::from_str("\"tab-3\"").unwrap();
        assert_eq!(s.tab_number(), Some(3));
        let s: Shortcut = serde_json::from_str("\"reopen-closed-tab\"").unwrap();
        assert_eq!(s, Shortcut::ReopenClosedTab);
        assert_eq!(Shortcut::LastTab.tab_number(), None);
    }

    #[test]
    fn menu_ids_round_trip() {
        for action in TabAction::ALL {
            assert_eq!(TabAction::parse_menu_id(&action.menu_id(42)), Some((action, 42)));
        }
        assert_eq!(TabAction::parse_menu_id("tab:explode:1"), None);
        assert_eq!(TabAction::parse_menu_id("other:close:1"), None);
        assert_eq!(TabAction::parse_menu_id("tab:close:x"), None);
    }
}
