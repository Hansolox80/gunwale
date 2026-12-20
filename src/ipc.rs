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
use crate::userscripts::UserScriptRule;

/// Which web view a message came from (set by Rust, not by the page).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Chrome,
    /// The overlay view (Omnibox suggestions, find bar, popovers).
    Overlay,
    Tab(TabId),
}

/// What a sender is allowed to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// The top bar (which also draws the New Tab page): full tab and
    /// navigation control.
    Chrome,
    /// The overlay view: suggestions, find bar, bookmark/blocker/download popovers.
    Overlay,
    /// `scheme://settings`: read/write preferences.
    Settings,
    /// `scheme://history`: read and delete history.
    History,
    /// `scheme://bookmarks`: read, rename and delete bookmarks.
    Bookmarks,
    /// `scheme://downloads`: list, open and remove downloads.
    Downloads,
    /// `scheme://about`: read-only stats.
    About,
    /// `scheme://https-warning`: HTTPS-Only interstitial actions.
    HttpsWarning,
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
            Source::Overlay => match protocol::page_of(url) {
                Some(InternalPage::Overlay) => Capability::Overlay,
                _ => Capability::Web,
            },
            Source::Tab(_) => match protocol::page_of(url) {
                Some(InternalPage::Settings) => Capability::Settings,
                Some(InternalPage::History) => Capability::History,
                Some(InternalPage::Bookmarks) => Capability::Bookmarks,
                Some(InternalPage::Downloads) => Capability::Downloads,
                Some(InternalPage::About) => Capability::About,
                Some(InternalPage::HttpsWarning) => Capability::HttpsWarning,
                // A tab can never hold chrome or overlay privileges, even if
                // it somehow managed to load those pages. The New Tab page is
                // drawn by the top bar, never inside a tab.
                Some(InternalPage::Chrome | InternalPage::Overlay | InternalPage::NewTab) | None => Capability::Web,
            },
        }
    }
}

/// Keyboard shortcuts. Names match `ui/shared/common.js` and the init script.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Shortcut {
    NewTab,
    NewPrivateWindow,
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
    Find,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Print,
    BookmarkPage,
    OpenHistory,
    OpenBookmarks,
    OpenDownloads,
    /// Escape: closes the find bar / popovers.
    Escape,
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
    ToggleMute,
    Sleep,
    Close,
    CloseOthers,
}

impl TabAction {
    pub const ALL: [TabAction; 6] =
        [Self::Duplicate, Self::TogglePin, Self::ToggleMute, Self::Sleep, Self::Close, Self::CloseOthers];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Duplicate => "duplicate",
            Self::TogglePin => "toggle-pin",
            Self::ToggleMute => "toggle-mute",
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
#[serde(tag = "cmd", rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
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
    /// Drag-and-drop reorder in the tab strip (index in the final order).
    MoveTab {
        id: TabId,
        index: usize,
    },
    /// Typing in the address bar: ask for suggestions. The rectangle is the
    /// address bar's, in top bar CSS pixels, so the list can sit under it.
    Suggest {
        text: String,
        x: f64,
        y: f64,
        width: f64,
    },
    /// Arrow keys in the address bar moved the highlighted suggestion.
    SuggestSelect {
        index: i32,
    },
    /// Open a popover under a top bar button (right edge `x`, bottom `y`).
    OpenPanel {
        panel: Panel,
        x: f64,
        y: f64,
    },
    /// Reset the active tab's zoom (click on the zoom badge).
    ZoomReset,
    /// Quick Links on the New Tab page (drawn by the top bar).
    SaveQuickLinks {
        links: Vec<QuickLink>,
    },
    OpenPage {
        page: PageName,
    },
    /// Open a new isolated Private Browsing window.
    NewPrivateWindow,
    /// Open the latest release page from the top-bar update pill.
    OpenUpdateRelease,
    /// Dismiss the top-bar update pill for a version.
    DismissUpdate {
        version: String,
    },
    // --- top bar + overlay --------------------------------------------------
    /// Omnibox / search box / suggestion submission.
    Navigate {
        input: String,
    },
    /// Hide the overlay (suggestions or popover). `focus`: give the keyboard
    /// back to the page (closed with Escape or a button, not by a click
    /// elsewhere, which already moved the focus).
    CloseOverlay {
        #[serde(default)]
        focus: bool,
    },
    // --- overlay ------------------------------------------------------------
    /// The overlay page is ready to receive content.
    OverlayReady,
    /// The overlay content changed height (CSS pixels).
    OverlaySize {
        height: f64,
    },
    /// Find bar: search text in the active tab.
    Find {
        text: String,
        #[serde(default = "default_true")]
        forward: bool,
    },
    FindClose,
    /// Bookmark popover: save (add or rename) the active tab's bookmark.
    SaveBookmark {
        title: String,
    },
    /// Blocker popover: pause or resume the blocker on the active site.
    SetSitePaused {
        paused: bool,
    },
    /// Shield popover: per-site privacy exceptions for the active tab's host.
    SetSiteException {
        #[serde(default)]
        pause_adblock: Option<bool>,
        #[serde(default)]
        allow_fingerprinting: Option<bool>,
        #[serde(default)]
        allow_webgl: Option<bool>,
        #[serde(default)]
        allow_http: Option<bool>,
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
    ClearBrowsingData {
        #[serde(default = "default_true")]
        history: bool,
        #[serde(default = "default_true")]
        cache: bool,
        #[serde(default = "default_true")]
        cookies: bool,
        #[serde(default)]
        downloads: bool,
        #[serde(default)]
        favicons: bool,
        #[serde(default)]
        site_prefs: bool,
        #[serde(default)]
        range: ClearRange,
    },
    /// Permanently delete all bookmarks (double-confirmed with word `"DELETE"`).
    DeleteAllBookmarks {
        confirm: String,
    },
    /// Factory reset profile (double-confirmed with word `"RESET"`).
    FactoryReset {
        confirm: String,
    },
    /// Scan installed browsers for migration.
    DetectBrowsers,
    /// Import data from a detected browser profile.
    ImportFromBrowser {
        browser_id: String,
        #[serde(default = "default_true")]
        bookmarks: bool,
        #[serde(default)]
        history: bool,
        #[serde(default)]
        quick_links: bool,
    },
    /// Export bookmarks as standard Netscape HTML (saved into downloads folder).
    ExportBookmarksHtml,
    /// Import bookmarks from Netscape HTML text.
    ImportBookmarksHtml {
        html: String,
    },
    /// Export portable settings + theme + privacy + userscripts JSON.
    ExportPortableConfig,
    /// Import portable settings + rules JSON.
    ImportPortableConfig {
        json: String,
    },
    /// Load per-site userscript & custom CSS rules.
    GetUserscripts,
    /// Save per-site userscript & custom CSS rules.
    SaveUserscripts {
        rules: Vec<UserScriptRule>,
    },
    /// Trigger an on-demand lightweight GitHub Releases update check.
    CheckForUpdates,
    /// Skip notification for a specific version.
    SkipUpdateVersion {
        version: String,
    },
    /// HTTPS-Only interstitial button click.
    HttpsWarningAction {
        action: HttpsWarningAction,
        url: String,
    },
    // --- history / bookmarks / downloads pages -----------------------------
    GetHistory {
        #[serde(default)]
        query: String,
        #[serde(default)]
        offset: usize,
    },
    DeleteHistory {
        url: String,
    },
    GetBookmarks {
        #[serde(default)]
        query: String,
    },
    RenameBookmark {
        url: String,
        title: String,
    },
    /// Also used by the bookmark popover.
    RemoveBookmark {
        url: String,
    },
    GetDownloads,
    /// Download ids: `s<n>` for this session's downloads, `d<n>` for stored ones.
    OpenDownload {
        id: String,
    },
    ShowDownload {
        id: String,
    },
    RemoveDownload {
        id: String,
    },
    ClearDownloads,
}

fn default_true() -> bool {
    true
}

/// Time range for granular Clear Browsing Data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ClearRange {
    #[serde(rename = "1h")]
    LastHour,
    #[serde(rename = "24h")]
    Last24Hours,
    #[serde(rename = "7d")]
    Last7Days,
    #[default]
    #[serde(rename = "all")]
    All,
}

impl ClearRange {
    pub fn cutoff_since(self, now_secs: i64) -> Option<i64> {
        match self {
            Self::LastHour => Some(now_secs.saturating_sub(3_600)),
            Self::Last24Hours => Some(now_secs.saturating_sub(86_400)),
            Self::Last7Days => Some(now_secs.saturating_sub(7 * 86_400)),
            Self::All => None,
        }
    }
}

/// User action on the HTTPS-Only interstitial page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HttpsWarningAction {
    Back,
    ContinueOnce,
    AllowSite,
}

/// Popovers shown in the overlay view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Panel {
    Bookmark,
    Shield,
    Downloads,
}

/// Internal pages that can be opened from the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PageName {
    Settings,
    History,
    Bookmarks,
    Downloads,
    About,
}

impl PageName {
    pub fn page(self) -> InternalPage {
        match self {
            Self::Settings => InternalPage::Settings,
            Self::History => InternalPage::History,
            Self::Bookmarks => InternalPage::Bookmarks,
            Self::Downloads => InternalPage::Downloads,
            Self::About => InternalPage::About,
        }
    }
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
    // Settings may import Netscape HTML bookmarks or portable config JSON;
    // every other capability stays tightly bounded at 64 KB.
    let limit = if cap == Capability::Settings { 2 * 1024 * 1024 } else { 64 * 1024 };
    if body.len() > limit {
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
                | M::NewPrivateWindow
                | M::OpenUpdateRelease
                | M::DismissUpdate { .. }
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
                | M::MoveTab { .. }
                | M::Suggest { .. }
                | M::SuggestSelect { .. }
                | M::OpenPanel { .. }
                | M::ZoomReset
                | M::SaveQuickLinks { .. }
                | M::OpenPage { .. }
                | M::Navigate { .. }
                | M::CloseOverlay { .. }
                | M::Shortcut { .. }
        ),
        Capability::Overlay => matches!(
            msg,
            M::OverlayReady
                | M::OverlaySize { .. }
                | M::Navigate { .. }
                | M::CloseOverlay { .. }
                | M::Find { .. }
                | M::FindClose
                | M::SaveBookmark { .. }
                | M::RemoveBookmark { .. }
                | M::SetSitePaused { .. }
                | M::SetSiteException { .. }
                | M::OpenDownload { .. }
                | M::ShowDownload { .. }
                | M::OpenPage { .. }
                | M::Shortcut { .. }
        ),
        Capability::Settings => matches!(
            msg,
            M::GetState
                | M::SaveConfig { .. }
                | M::ResetConfig
                | M::ClearBrowsingData { .. }
                | M::DeleteAllBookmarks { .. }
                | M::FactoryReset { .. }
                | M::DetectBrowsers
                | M::ImportFromBrowser { .. }
                | M::ExportBookmarksHtml
                | M::ImportBookmarksHtml { .. }
                | M::ExportPortableConfig
                | M::ImportPortableConfig { .. }
                | M::GetUserscripts
                | M::SaveUserscripts { .. }
                | M::CheckForUpdates
                | M::SkipUpdateVersion { .. }
                | M::OpenUpdateRelease
                | M::SleepInactiveTabs
                | M::Shortcut { .. }
        ),
        Capability::History => {
            matches!(msg, M::GetState | M::GetHistory { .. } | M::DeleteHistory { .. } | M::Shortcut { .. })
        }
        Capability::Bookmarks => matches!(
            msg,
            M::GetState
                | M::GetBookmarks { .. }
                | M::RenameBookmark { .. }
                | M::RemoveBookmark { .. }
                | M::OpenPage { .. }
                | M::Shortcut { .. }
        ),
        Capability::Downloads => matches!(
            msg,
            M::GetState
                | M::GetDownloads
                | M::OpenDownload { .. }
                | M::ShowDownload { .. }
                | M::RemoveDownload { .. }
                | M::ClearDownloads
                | M::Shortcut { .. }
        ),
        Capability::About => matches!(msg, M::GetState | M::Shortcut { .. }),
        Capability::HttpsWarning => {
            matches!(msg, M::GetState | M::HttpsWarningAction { .. } | M::Shortcut { .. })
        }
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
        assert_eq!(Capability::of(Source::Tab(1), &internal("history")), Capability::History);
        assert_eq!(Capability::of(Source::Tab(1), &internal("bookmarks")), Capability::Bookmarks);
        assert_eq!(Capability::of(Source::Tab(1), &internal("downloads")), Capability::Downloads);
        assert_eq!(Capability::of(Source::Tab(1), &internal("about")), Capability::About);
        assert_eq!(Capability::of(Source::Tab(1), &internal("chrome")), Capability::Web);
        assert_eq!(Capability::of(Source::Tab(1), &internal("overlay")), Capability::Web);
        assert_eq!(Capability::of(Source::Tab(1), &internal("newtab")), Capability::Web);
        assert_eq!(Capability::of(Source::Overlay, &internal("overlay")), Capability::Overlay);
        assert_eq!(Capability::of(Source::Overlay, &internal("chrome")), Capability::Web);
        assert_eq!(Capability::of(Source::Overlay, "https://evil.com/"), Capability::Web);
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

    /// Every Phase 2 feature (history, bookmarks, downloads, blocker
    /// exceptions, find in page, zoom, panels, tab order) is out of reach of
    /// websites, even with the tab's secret token.
    #[test]
    fn websites_cannot_use_any_phase2_command() {
        for body in [
            r#"{"cmd":"getHistory","query":"bank"}"#,
            r#"{"cmd":"deleteHistory","url":"https://a.com/"}"#,
            r#"{"cmd":"getBookmarks"}"#,
            r#"{"cmd":"renameBookmark","url":"https://a.com/","title":"x"}"#,
            r#"{"cmd":"removeBookmark","url":"https://a.com/"}"#,
            r#"{"cmd":"saveBookmark","title":"x"}"#,
            r#"{"cmd":"getDownloads"}"#,
            r#"{"cmd":"openDownload","id":"s1"}"#,
            r#"{"cmd":"showDownload","id":"d1"}"#,
            r#"{"cmd":"removeDownload","id":"d1"}"#,
            r#"{"cmd":"clearDownloads"}"#,
            r#"{"cmd":"setSitePaused","paused":true}"#,
            r#"{"cmd":"find","text":"password"}"#,
            r#"{"cmd":"findClose"}"#,
            r#"{"cmd":"zoomReset"}"#,
            r#"{"cmd":"moveTab","id":1,"index":0}"#,
            r#"{"cmd":"suggest","text":"a","x":0,"y":0,"width":10}"#,
            r#"{"cmd":"openPanel","panel":"downloads","x":0,"y":0}"#,
            r#"{"cmd":"openPage","page":"history"}"#,
            r#"{"cmd":"overlayReady"}"#,
            r#"{"cmd":"overlaySize","height":10}"#,
            r#"{"cmd":"closeOverlay"}"#,
            r#"{"cmd":"saveQuickLinks","links":[]}"#,
            r#"{"cmd":"clearBrowsingData","history":true,"cache":true,"cookies":true}"#,
        ] {
            assert_eq!(authorize(Capability::Web, body, Some("t")), Err(Denied::NotAllowed), "{body}");
            // Not even by smuggling the token into a privileged command.
            let with_token = body.replacen('}', r#","token":"t"}"#, 1);
            assert!(authorize(Capability::Web, &with_token, Some("t")).is_err(), "{with_token}");
        }
    }

    #[test]
    fn new_pages_have_narrow_capabilities() {
        let history = r#"{"cmd":"getHistory","query":""}"#;
        assert!(authorize(Capability::History, history, None).is_ok());
        assert_eq!(authorize(Capability::Bookmarks, history, None), Err(Denied::NotAllowed));
        assert_eq!(authorize(Capability::Settings, history, None), Err(Denied::NotAllowed));
        let remove_bm = r#"{"cmd":"removeBookmark","url":"https://a.com/"}"#;
        assert!(authorize(Capability::Bookmarks, remove_bm, None).is_ok());
        assert!(authorize(Capability::Overlay, remove_bm, None).is_ok());
        assert_eq!(authorize(Capability::History, remove_bm, None), Err(Denied::NotAllowed));
        let open = r#"{"cmd":"openDownload","id":"s1"}"#;
        assert!(authorize(Capability::Downloads, open, None).is_ok());
        assert_eq!(authorize(Capability::About, open, None), Err(Denied::NotAllowed));
        // The overlay cannot drive tabs or change settings.
        for body in [r#"{"cmd":"closeTab","id":1}"#, r#"{"cmd":"saveConfig","config":{}}"#, r#"{"cmd":"newTab"}"#] {
            assert_eq!(authorize(Capability::Overlay, body, None), Err(Denied::NotAllowed), "{body}");
        }
        // Pages cannot pause the blocker or reorder tabs.
        let pause = r#"{"cmd":"setSitePaused","paused":true}"#;
        assert_eq!(authorize(Capability::Settings, pause, None), Err(Denied::NotAllowed));
        assert!(authorize(Capability::Overlay, pause, None).is_ok());
        let mv = r#"{"cmd":"moveTab","id":2,"index":0}"#;
        assert!(authorize(Capability::Chrome, mv, None).is_ok());
        assert_eq!(authorize(Capability::Bookmarks, mv, None), Err(Denied::NotAllowed));
    }

    #[test]
    fn clear_browsing_data_defaults() {
        let msg = authorize(Capability::Settings, r#"{"cmd":"clearBrowsingData"}"#, None).unwrap();
        assert_eq!(
            msg,
            IpcMessage::ClearBrowsingData {
                history: true,
                cache: true,
                cookies: true,
                downloads: false,
                favicons: false,
                site_prefs: false,
                range: ClearRange::All,
            }
        );
    }

    /// Every Phase 3 feature (migration, destructive resets, privacy exceptions,
    /// userscripts, updater, private windows, HTTPS warning bypass) MUST be
    /// completely unreachable from websites and userscripts even with a valid token.
    #[test]
    fn websites_and_userscripts_cannot_use_any_phase3_command() {
        for body in [
            r#"{"cmd":"newPrivateWindow"}"#,
            r#"{"cmd":"openUpdateRelease"}"#,
            r#"{"cmd":"dismissUpdate","version":"9.9.9"}"#,
            r#"{"cmd":"setSiteException","allowFingerprinting":true,"allowWebgl":true,"allowHttp":true}"#,
            r#"{"cmd":"deleteAllBookmarks","confirm":"DELETE"}"#,
            r#"{"cmd":"factoryReset","confirm":"RESET"}"#,
            r#"{"cmd":"detectBrowsers"}"#,
            r#"{"cmd":"importFromBrowser","browserId":"chrome:Default","bookmarks":true,"history":true}"#,
            r#"{"cmd":"exportBookmarksHtml"}"#,
            r#"{"cmd":"importBookmarksHtml","html":"<a href='https://a.com'>a</a>"}"#,
            r#"{"cmd":"exportPortableConfig"}"#,
            r#"{"cmd":"importPortableConfig","json":"{}"}"#,
            r#"{"cmd":"getUserscripts"}"#,
            r#"{"cmd":"saveUserscripts","rules":[]}"#,
            r#"{"cmd":"checkForUpdates"}"#,
            r#"{"cmd":"skipUpdateVersion","version":"1.0.0"}"#,
            r#"{"cmd":"httpsWarningAction","action":"allowSite","url":"http://example.com/"}"#,
        ] {
            assert_eq!(authorize(Capability::Web, body, Some("t")), Err(Denied::NotAllowed), "{body}");
            let with_token = body.replacen('}', r#","token":"t"}"#, 1);
            assert!(authorize(Capability::Web, &with_token, Some("t")).is_err(), "{with_token}");
        }
        // Cross-capability checks: Settings cannot trigger HTTPS warning or private window directly;
        // HttpsWarning cannot touch Settings or Migration.
        assert_eq!(
            authorize(Capability::HttpsWarning, r#"{"cmd":"detectBrowsers"}"#, None),
            Err(Denied::NotAllowed)
        );
        assert_eq!(
            authorize(Capability::HttpsWarning, r#"{"cmd":"factoryReset","confirm":"RESET"}"#, None),
            Err(Denied::NotAllowed)
        );
        assert!(
            authorize(
                Capability::HttpsWarning,
                r#"{"cmd":"httpsWarningAction","action":"continueOnce","url":"http://a.com/"}"#,
                None
            )
            .is_ok()
        );
        assert_eq!(
            authorize(Capability::History, r#"{"cmd":"saveUserscripts","rules":[]}"#, None),
            Err(Denied::NotAllowed)
        );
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
        assert_eq!(authorize(Capability::History, save, None), Err(Denied::NotAllowed));
        assert_eq!(authorize(Capability::About, save, None), Err(Denied::NotAllowed));
        let links = r#"{"cmd":"saveQuickLinks","links":[{"title":"a","url":"a.com"}]}"#;
        assert!(authorize(Capability::Chrome, links, None).is_ok(), "the New Tab page lives in the top bar");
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
        let s: Shortcut = serde_json::from_str("\"zoom-in\"").unwrap();
        assert_eq!(s, Shortcut::ZoomIn);
        let s: Shortcut = serde_json::from_str("\"open-downloads\"").unwrap();
        assert_eq!(s, Shortcut::OpenDownloads);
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
