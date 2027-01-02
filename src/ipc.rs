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
use sha2::{Digest, Sha256};

use crate::config::{Config, NewTabPrefs, QuickLink};
use crate::migration::{DuplicatePolicy, HistoryRange};
use crate::navigation::SearchEngine;
use crate::protocol::{self, InternalPage};
use crate::tabs::{DraftField, SplitOrientation, TabGroupColor, TabGroupId, TabId};
use crate::timemachine::ask::Ask;
use crate::updater::UpdateChannel;
use crate::userscripts::UserScriptRule;
use crate::vault::{ContactProfile, DocumentEntry, PasswordEntry, PaymentMethod, SecretKind};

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
    /// `scheme://about`: stats, memory saver toggle, and update checks.
    About,
    /// `scheme://https-warning`: HTTPS-Only interstitial actions.
    HttpsWarning,
    /// `scheme://welcome`: first-run onboarding wizard.
    Welcome,
    /// `scheme://passwords`: dedicated local encrypted password manager.
    Passwords,
    /// `scheme://error`: native navigation error & ad-redirect interstitial.
    ErrorPage,
    /// `scheme://stats`: local privacy, browsing, memory and download statistics.
    Stats,
    /// `scheme://timemachine`: saved pages and sessions.
    TimeMachine,
    /// Any website: keyboard shortcuts and token-verified login events only.
    Web,
}

impl Capability {
    /// What a view may ask. A tab has the rights of a page of ours only when Rust made its view for one
    /// (`ours`): a view for websites is a website, whatever address it reports.
    pub fn of_view(source: Source, url: &str, ours: bool) -> Capability {
        if matches!(source, Source::Tab(_)) && !ours { Capability::Web } else { Self::of(source, url) }
    }

    /// Classify a sender. `url` is the URL the engine reports for the message.
    fn of(source: Source, url: &str) -> Capability {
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
                Some(InternalPage::Welcome) => Capability::Welcome,
                Some(InternalPage::Passwords) => Capability::Passwords,
                Some(InternalPage::Error) => Capability::ErrorPage,
                Some(InternalPage::Stats) => Capability::Stats,
                // A saved page has the same host, and no rights at all.
                Some(InternalPage::TimeMachine) if protocol::saved_page_of(url).is_none() => Capability::TimeMachine,
                Some(InternalPage::TimeMachine) => Capability::Web,
                // A tab can never hold chrome or overlay privileges, even if
                // it somehow managed to load those pages. The New Tab page is
                // drawn by the top bar, never inside a tab.
                Some(InternalPage::Chrome | InternalPage::Overlay | InternalPage::NewTab) | None => Capability::Web,
            },
        }
    }
}

/// What a keyboard shortcut does. The keys are in [`crate::keys`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Shortcut {
    NewTab,
    NewWindow,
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
    /// The menu of the button with three lines.
    OpenMenu,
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
    ToggleSidebar,
    ToggleBookmarksBar,
    TabSearch,
    ToggleSplit,
    Home,
    DuplicateTab,
    PinTab,
    MuteTab,
    SleepTab,
    KeepTabAwake,
    CapturePage,
    OpenStats,
    OpenPasswords,
    OpenTimeMachine,
    OpenWorkspaces,
    OpenProfiles,
    SaveSnapshot,
    SearchSettings,
    CloseWindow,
    /// Escape: closes the find bar / popovers.
    Escape,
}

impl Shortcut {
    /// As in messages and in the settings file: `new-tab`.
    pub fn name(self) -> String {
        serde_json::to_value(self).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
    }

    pub fn named(name: &str) -> Option<Self> {
        serde_json::from_value(name.into()).ok()
    }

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

/// How far a dragged tab is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DragStep {
    Move,
    /// The button was let go.
    Drop,
    /// Escape, or the tab is gone.
    Cancel,
}

/// Actions from the tab context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TabAction {
    Duplicate,
    TogglePin,
    ToggleMute,
    Sleep,
    ToggleKeepAwake,
    Close,
    CloseOthers,
    AddToNewGroup,
    RemoveFromGroup,
    OpenInSplit,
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
    /// A bookmark or a link of the New Tab page, in a tab of its own.
    OpenLink {
        url: String,
        #[serde(default)]
        shift: bool,
    },
    ActivateTab {
        id: TabId,
        /// A click on the tab that is already open: to the top of its page, and back.
        #[serde(default)]
        again: bool,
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
    TabGroupContextMenu {
        group_id: TabGroupId,
        x: f64,
        y: f64,
    },
    NewTabContextMenu {
        x: f64,
        y: f64,
    },
    ToolbarContextMenu {
        #[serde(default)]
        button: Option<String>,
        /// The address of the bookmark that was clicked on the bar.
        #[serde(default)]
        bookmark: Option<String>,
        /// The buttons that have no room: their menu was asked for.
        #[serde(default)]
        more: Vec<NoRoom>,
        x: f64,
        y: f64,
    },
    /// What is in a folder of the bookmarks bar, or on the bar itself from the entry `from` on.
    BookmarksMenu {
        #[serde(default)]
        folder: Option<i64>,
        #[serde(default)]
        from: usize,
        x: f64,
        y: f64,
    },
    ContextMenuAction {
        action: String,
        #[serde(default)]
        tab_id: Option<TabId>,
        #[serde(default)]
        group_id: Option<TabGroupId>,
        #[serde(default)]
        value: Option<String>,
        #[serde(default)]
        url: Option<String>,
    },
    /// Token-authenticated login form signal from a website tab's init script.
    LoginEvent {
        token: String,
        kind: String,
        origin: String,
        #[serde(default)]
        username: String,
        #[serde(default)]
        password: String,
    },
    /// User action in the smart login save/autofill popup (Overlay only).
    PasswordPromptAction {
        action: String,
        origin: String,
        #[serde(default)]
        username: String,
        #[serde(default)]
        password: String,
        #[serde(default)]
        entry_id: Option<i64>,
    },
    /// What the person answered to the question of a page (Overlay only).
    PromptAnswer {
        id: u64,
        yes: bool,
        #[serde(default)]
        remember: bool,
        /// No more messages from this page.
        #[serde(default)]
        stop: bool,
        #[serde(default)]
        text: String,
        #[serde(default)]
        password: String,
    },
    /// What was decided for each site (Settings only), and one of them taken back.
    GetSiteAnswers,
    ForgetSiteAnswer {
        origin: String,
        name: String,
    },
    /// Launch the native uninstaller (Settings only).
    UninstallApp {
        delete_data: bool,
    },
    /// Query local statistics for a time range (`today`, `7d`, `30d`, `all`).
    GetStats {
        range: String,
    },
    /// What all processes of the browser take now (the page of the statistics only).
    GetMemory,
    /// Reset all locally stored statistics (requires `confirm: true`).
    ResetStats {
        confirm: bool,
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
    /// The switch of the toolbar: darken websites, on or off.
    ToggleDarkSites,
    /// The menu under the button with three lines, whose right and lower edges are `x` and `y`.
    MainMenu {
        x: f64,
        y: f64,
        /// Asked for with a key: the first row is marked.
        #[serde(default)]
        keyboard: bool,
        /// With the keyboard on the button, which gets it back with Esc.
        #[serde(default)]
        button: bool,
    },
    SleepInactiveTabs,
    /// Escape in the address bar: give focus back to the page.
    FocusPage,
    /// A tab is dragged: Escape has to reach the strip.
    FocusStrip,
    /// Drag-and-drop reorder in the tab strip (index in the final order).
    MoveTab {
        id: TabId,
        index: usize,
    },
    /// The pointer holds a tab: at each of its moves, and at the end. `outside`: it is clear of the strip.
    /// `x`, `y`: where it would be in a window that has only this tab, in CSS pixels.
    TabDrag {
        id: TabId,
        step: DragStep,
        #[serde(default)]
        outside: bool,
        #[serde(default)]
        x: f64,
        #[serde(default)]
        y: f64,
    },
    /// A tab of another window was let go over this strip: its place here, and its group.
    TabDropHere {
        index: usize,
        #[serde(default)]
        group_id: Option<TabGroupId>,
    },
    /// Typing in the address bar: ask for suggestions. The rectangle is the
    /// address bar's, in top bar CSS pixels, so the list can sit under it.
    Suggest {
        text: String,
        x: f64,
        y: f64,
        width: f64,
        /// The text may be completed in place (not after Backspace, a paste or while composing).
        #[serde(default)]
        inline: bool,
    },
    /// What is being typed in tab `id`, sent with every change; `None` when it was given up.
    SaveDraft {
        id: TabId,
        field: DraftField,
        text: Option<String>,
    },
    /// The New Tab page of tab `id` is drawn, so the page it replaced can go.
    NewTabShown {
        id: TabId,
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
    /// The pointer rests on something that opens a popover: get its view ready.
    PrepareOverlay,
    /// Reset the active tab's zoom (click on the zoom badge).
    ZoomReset,
    /// Quick Links on the New Tab page (drawn by the top bar).
    SaveQuickLinks {
        links: Vec<QuickLink>,
    },
    /// `section`: the part of Settings to show.
    OpenPage {
        page: PageName,
        #[serde(default)]
        section: String,
    },
    /// Open a new isolated Private Browsing window.
    NewPrivateWindow,
    /// Open the latest release page from the top-bar update pill.
    OpenUpdateRelease,
    /// Open the update card in Settings.
    ShowUpdate,
    /// Download, check and install the update that was found, then restart.
    InstallUpdate,
    /// An automatic update is ready: restart now, or install it at the next start.
    RestartForUpdate,
    UpdateLater,
    /// Dismiss the top-bar update pill for a version.
    DismissUpdate {
        version: String,
    },
    // --- frameless window controls & sidebar (Chrome only) -----------------
    WindowMinimize,
    WindowToggleMaximize,
    WindowClose,
    /// The answer to the question about closing a window with several tabs (overlay only).
    CloseWindowNow {
        ask_again: bool,
    },
    WindowDrag,
    ToggleSidebar,
    /// Save a picture of the page to the downloads folder.
    CapturePage,
    /// The pointer rests on the narrow sidebar, or has left it.
    OpenSidebar {
        on: bool,
    },
    SetSidebarWidth {
        width: u32,
    },
    SetTitlebarMetrics {
        drag_height: u32,
        left_reserved: u32,
        right_reserved: u32,
    },
    /// The keyboard is in the bar, whose text cursor should not blink, or has left it.
    CaretRests {
        on: bool,
    },
    /// Save New Tab preferences directly from the live New Tab drawer.
    SaveNewTabPrefs {
        prefs: NewTabPrefs,
    },
    /// Save the note of the New Tab page, written over the text `known`: another
    /// window may have saved since. `edit` numbers what this window saved.
    SaveNotes {
        text: String,
        known: String,
        edit: u32,
    },
    /// Set or clear custom New Tab wallpaper (base64 data URL from local file).
    SetNewTabWallpaper {
        data_url: String,
    },
    ClearNewTabWallpaper,
    /// The New Tab page shows what was blocked and saved so far.
    GetNewTabSummary,
    /// The engine picked in the search box of the New Tab page. `url`: the template of a custom one.
    SetSearchEngine {
        engine: SearchEngine,
        #[serde(default)]
        url: String,
    },
    // --- tab groups, split view, tab search, hover card ---------------------
    CreateTabGroup {
        tab_id: TabId,
        name: String,
        #[serde(default)]
        color: TabGroupColor,
    },
    RenameTabGroup {
        id: TabGroupId,
        name: String,
    },
    SetTabGroupColor {
        id: TabGroupId,
        color: TabGroupColor,
    },
    ToggleTabGroup {
        id: TabGroupId,
    },
    SetTabGroupPinned {
        id: TabGroupId,
        pinned: bool,
    },
    SetTabGroup {
        tab_id: TabId,
        #[serde(default)]
        group_id: Option<TabGroupId>,
    },
    MoveTabToGroup {
        id: TabId,
        #[serde(default)]
        group_id: Option<TabGroupId>,
        #[serde(default)]
        index: Option<usize>,
    },
    NewTabInGroup {
        group_id: TabGroupId,
    },
    UngroupTabs {
        id: TabGroupId,
    },
    CloseTabGroup {
        id: TabGroupId,
    },
    EnterSplitView {
        primary: TabId,
        secondary: TabId,
        #[serde(default)]
        orientation: SplitOrientation,
    },
    ExitSplitView,
    SwapSplitView,
    SetSplitRatio {
        ratio: f32,
    },
    TabHover {
        id: TabId,
        x: f64,
        y: f64,
    },
    TabHoverEnd,
    SearchTabs {
        #[serde(default)]
        query: String,
    },
    ReopenClosedAt {
        index: usize,
    },
    // --- startup, downloads, power & updates -------------------------------
    PickDownloadFolder,
    SetAutostart {
        enabled: bool,
    },
    UseOpenPagesForStartup,
    GetPowerStatus,
    CheckUpdatesChannel {
        channel: UpdateChannel,
    },
    // --- local encrypted vault (Settings & Passwords ONLY, NEVER Web) ------
    VaultList,
    VaultSavePassword {
        entry: PasswordEntry,
    },
    VaultDeletePassword {
        id: i64,
    },
    VaultClearPasswords {
        confirm: String,
    },
    VaultExportPasswordsCsv,
    VaultImportPasswordsCsv {
        csv: String,
    },
    VaultSavePayment {
        entry: PaymentMethod,
    },
    VaultDeletePayment {
        id: i64,
    },
    VaultSaveContact {
        entry: ContactProfile,
    },
    VaultDeleteContact {
        id: i64,
    },
    VaultSaveDocument {
        entry: DocumentEntry,
    },
    VaultDeleteDocument {
        id: i64,
    },
    VaultWipeAll {
        confirm: String,
    },
    /// The secret of one entry, for the page or, with `copy`, only for the clipboard.
    VaultSecret {
        kind: SecretKind,
        id: i64,
        #[serde(default)]
        copy: bool,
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
    /// The top bar got a press of the main button while a panel was open. A menu normally closes
    /// because it loses the keyboard: one that never got it has only this.
    Pressed,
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
    /// Bookmark popover: save (add or rename) a bookmark. `address` is the new address, and only comes
    /// when the person is done: a popover that lost the keyboard may have half of one.
    SaveBookmark {
        url: String,
        title: String,
        #[serde(default)]
        address: Option<String>,
    },
    /// The panel of the workspaces. `name` is the one to act on.
    Workspace {
        act: WorkspaceAct,
        name: String,
    },
    /// The panel of the profiles. An `id` of null is the main one, `name` is for a new one or another name.
    Profile {
        act: ProfileAct,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        name: String,
    },
    /// The panel of the installed sites. To install, `site` is the address that the panel showed; else
    /// it is the id of one.
    WebApp {
        act: WebAppAct,
        site: String,
        #[serde(default)]
        name: String,
    },
    /// The extensions. `mark` is the version that the person saw when they answer for it.
    Extension {
        act: ExtensionAct,
        #[serde(default)]
        id: String,
        #[serde(default)]
        mark: String,
    },
    /// Blocker popover: pause or resume the blocker on the active site.
    SetSitePaused {
        paused: bool,
    },
    /// Shield popover: the blocker on or off for every site. The pauses of single sites stay as they are.
    SetBlocker {
        enabled: bool,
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
    /// Shield popover one-click button: pause protections on site & reload.
    ReloadWithoutProtections,
    /// Shield popover: open the window that the site tried to open by itself.
    OpenRefusedWindow,
    // --- keyboard shortcuts (any sender; websites need the token) ----------
    Shortcut {
        action: Shortcut,
        #[serde(default)]
        token: Option<String>,
    },
    /// Settings waits for the new keys of a command (`on`), or not any more.
    RecordShortcut {
        on: bool,
    },
    /// The page of a tab that was hidden has drawn a frame (any tab, with its token).
    PageDrawn {
        token: String,
    },
    /// The person clicked, typed or scrolled in the page of a tab (any tab, with its token).
    PageUsed {
        token: String,
    },
    /// The main button went down in the page of a tab (any tab, with its token): as [`Self::Pressed`],
    /// where the engine doesn't say it itself.
    PagePressed {
        token: String,
    },
    /// The site wants to open the links of this kind (`navigator.registerProtocolHandler`; any tab, with
    /// its token).
    AskHandler {
        scheme: String,
        url: String,
        token: String,
    },
    /// The page of a store of extensions used what Chrome and Edge give it (`extensions/store.js`).
    StoreAsks {
        act: StoreAct,
        #[serde(default)]
        id: String,
        token: String,
    },
    /// The person wrote in a field of the page, for the first time since it opened (any tab, with its
    /// token).
    PageTyped {
        token: String,
    },
    /// The person clicked in the page with the middle button or with Ctrl: the engine asks for the
    /// tab of the link next (any tab, with its token).
    LinkClicked {
        token: String,
        #[serde(default)]
        shift: bool,
    },
    // --- internal pages ----------------------------------------------------
    /// Ask for the page's state (config, stats, quick links...).
    GetState,
    SaveConfig {
        config: Box<Config>,
        /// Counts the changes of the page: the answer repeats it.
        #[serde(default)]
        edit: u32,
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
        /// What was typed in the forms of websites.
        #[serde(default)]
        forms: bool,
        /// The snapshots and sessions of the Time Machine.
        #[serde(default)]
        snapshots: bool,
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
    /// Preview real item counts before importing from a browser profile.
    PreviewBrowser {
        browser_id: String,
        #[serde(default)]
        history_range: HistoryRange,
    },
    /// Import data with full folder hierarchy, history filter, search engines & batch undo.
    ImportFromBrowser {
        browser_id: String,
        #[serde(default = "default_true")]
        bookmarks: bool,
        #[serde(default = "default_true")]
        preserve_folders: bool,
        #[serde(default)]
        history: bool,
        #[serde(default)]
        history_range: HistoryRange,
        #[serde(default)]
        quick_links: bool,
        #[serde(default)]
        search_engines: bool,
        #[serde(default)]
        tabs: bool,
        #[serde(default)]
        duplicate_policy: DuplicatePolicy,
    },
    GetLatestImportBatch,
    UndoImportBatch {
        batch_id: String,
    },
    UpdateAdblockLists,
    /// Whether links of other programs open here, as the system says now.
    GetDefaultBrowser,
    MakeDefaultBrowser,
    /// The package that the system lacks to play videos (Linux).
    GetVideoPackages,
    /// The command that installs it goes to the clipboard: ours, never a text of the page.
    CopyVideoCommand,
    /// A video couldn't play, and the engine lacks the codec for it (any tab, with its token).
    VideoFailed {
        token: String,
    },
    /// The shortcuts of the system get the icon that the settings name.
    SetShortcutIcons,
    CompleteOnboarding,
    /// Export bookmarks as standard Netscape HTML (saved into downloads folder).
    ExportBookmarksHtml,
    /// Import bookmarks from Netscape HTML text.
    ImportBookmarksHtml {
        html: String,
    },
    /// Export portable settings + theme + privacy + userscripts JSON.
    ExportPortableConfig,
    /// Save the colours of the custom theme as a file.
    ExportTheme { theme: crate::config::CustomTheme },
    /// Say what a file with settings would change (`import_preview`). `whole`: everything of a backup, or
    /// only the customization in it. Nothing changes yet.
    PreviewImport { json: String, whole: bool },
    /// The answer to that question, by its number: use the file, or forget it.
    AnswerImport { number: u64, accept: bool },
    /// Save themes, layout, New Tab page, search engines and shortcuts as a file (see `customization`).
    ExportCustomization,
    /// Themes, layout and toolbar as they came. The rest of the customization stays.
    ResetAppearance,
    /// Load per-site userscript & custom CSS rules.
    GetUserscripts,
    /// Save per-site userscript & custom CSS rules.
    SaveUserscripts {
        rules: Vec<UserScriptRule>,
    },
    /// Trigger an on-demand lightweight GitHub Releases update check.
    CheckForUpdates,
    /// Toggle Memory Saver directly from the About page.
    SetMemorySaver {
        enabled: bool,
    },
    /// Skip notification for a specific version.
    SkipUpdateVersion {
        version: String,
    },
    /// HTTPS-Only interstitial button click.
    HttpsWarningAction {
        action: HttpsWarningAction,
        url: String,
    },
    /// Native error page button click (`retry`, `back`, `openCleanTarget`, `allowOnce`).
    ErrorPageAction {
        action: String,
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
    GetBookmarkFolders,
    CreateBookmarkFolder {
        name: String,
        #[serde(default)]
        parent_id: Option<i64>,
    },
    RenameBookmarkFolder {
        id: i64,
        name: String,
    },
    DeleteBookmarkFolder {
        id: i64,
    },
    MoveBookmarkToFolder {
        url: String,
        #[serde(default)]
        folder_id: Option<i64>,
    },
    /// A bookmark was dragged next to the one of `next_to`.
    PlaceBookmark {
        url: String,
        next_to: String,
        after: bool,
    },
    RenameBookmark {
        url: String,
        title: String,
        #[serde(default)]
        address: Option<String>,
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
    PauseDownload {
        id: String,
    },
    ResumeDownload {
        id: String,
    },
    CancelDownload {
        id: String,
    },
    /// The person wants a file that SmartScreen said nothing about.
    KeepDownload {
        id: String,
    },
    ToggleOpenWhenDone {
        id: String,
    },
    RetryDownload {
        id: String,
    },
    OpenDownloadsFolder,
    PauseAllDownloads,
    ClearDownloads,
    /// The answer repeats `n`.
    TimeMachine {
        #[serde(default)]
        n: u32,
        ask: Ask,
    },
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
    TabSearch,
    HoverCard,
    PasswordAutofill,
    TimeMachine,
    Extensions,
}

/// A button of the toolbar that has no room: one of ours, or that of a pinned extension.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum NoRoom {
    Extension { extension: String },
    Button {
        button: String,
        /// It can't be used now.
        #[serde(default)]
        off: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExtensionAct {
    /// Its button in the toolbar.
    Use,
    /// The one of the store on the screen, a file, or a folder.
    Get,
    GetFile,
    GetFolder,
    /// The person read what it may do, and says yes or no.
    Accept,
    Decline,
    /// Show what a newer version may do.
    Review,
    Enable,
    Disable,
    /// `mark` is `on` for a button in the toolbar.
    Pin,
    /// `mark` is `on` for its page as that of new tabs.
    NewTab,
    /// `mark` is `on` for its side panel.
    Side,
    /// The person closed the side panel.
    CloseSide,
    Remove,
    /// What the person allowed it later. `mark` is the right.
    TakeBack,
    Options,
    /// Ask the stores for newer versions.
    Update,
    Measure,
    Restart,
    /// A store in a tab of its own, from the buttons of Settings.
    ChromeStore,
    EdgeStore,
}

/// What the button of a store asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StoreAct {
    /// How the extension on the screen stands.
    List,
    Add,
    Remove,
    Enable,
}

impl ExtensionAct {
    /// Only the panel can say yes: it shows what an extension may do.
    fn is_allowed(self, cap: Capability) -> bool {
        match cap {
            Capability::Chrome => matches!(self, Self::Use | Self::Get | Self::CloseSide),
            Capability::Overlay => {
                !matches!(self, Self::Measure | Self::Update | Self::TakeBack | Self::ChromeStore | Self::EdgeStore)
            }
            Capability::Settings => !matches!(self, Self::Use | Self::Get | Self::Accept | Self::Decline),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceAct {
    /// The tabs of this window go there, in place of what it had.
    Save,
    Open,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProfileAct {
    /// Show the panel, from the name in the top bar or from Settings.
    Show,
    /// A window of that profile. This one stays.
    Open,
    New,
    Rename,
    /// Everything of it is erased.
    Remove,
}

impl ProfileAct {
    fn is_allowed(self, cap: Capability) -> bool {
        match cap {
            Capability::Overlay => true,
            Capability::Chrome | Capability::Settings => self == Self::Show,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WebAppAct {
    Install,
    Open,
    Remove,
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
    Passwords,
    Stats,
    TimeMachine,
}

impl PageName {
    pub fn page(self) -> InternalPage {
        match self {
            Self::Settings => InternalPage::Settings,
            Self::History => InternalPage::History,
            Self::Bookmarks => InternalPage::Bookmarks,
            Self::Downloads => InternalPage::Downloads,
            Self::About => InternalPage::About,
            Self::Passwords => InternalPage::Passwords,
            Self::Stats => InternalPage::Stats,
            Self::TimeMachine => InternalPage::TimeMachine,
        }
    }
}

impl IpcMessage {
    /// The person did something. Pages also send some messages by themselves, or while the pointer
    /// only passes over them.
    pub fn is_action(&self) -> bool {
        if let Self::TimeMachine { ask, .. } = self {
            return ask.is_action();
        }
        !matches!(
            self,
            Self::Ready
                | Self::PageDrawn { .. }
                // Counts once its token is checked.
                | Self::PageUsed { .. }
                | Self::PagePressed { .. }
                | Self::PageTyped { .. }
                | Self::AskHandler { .. }
                | Self::StoreAsks { .. }
                | Self::GetSiteAnswers
                | Self::NewTabShown { .. }
                | Self::TabHover { .. }
                | Self::TabHoverEnd
                | Self::OpenSidebar { .. }
                | Self::DetectBrowsers
                | Self::VaultList
                | Self::SetTitlebarMetrics { .. }
                | Self::CaretRests { .. }
                | Self::PrepareOverlay
                | Self::OverlayReady
                | Self::OverlaySize { .. }
                | Self::OpenPanel { panel: Panel::HoverCard, .. }
                | Self::GetState
                | Self::GetStats { .. }
                | Self::GetMemory
                | Self::GetPowerStatus
                | Self::GetDefaultBrowser
                | Self::GetVideoPackages
                | Self::VideoFailed { .. }
                | Self::GetUserscripts
                | Self::GetHistory { .. }
                | Self::GetBookmarks { .. }
                | Self::GetBookmarkFolders
                | Self::GetLatestImportBatch
                | Self::GetDownloads
                | Self::GetNewTabSummary
                | Self::RestartForUpdate
                | Self::UpdateLater
                | Self::Extension { act: ExtensionAct::Measure, .. }
        )
    }
}

impl IpcMessage {
    /// Whether a private window may do this. Its own settings last until it closes, so it can change
    /// them. What would change, erase or save something of the normal profile, or of the whole
    /// browser, takes a normal window. No `_` here: a new command has to be put on one side.
    pub fn allowed_in_private(&self) -> bool {
        match self {
            Self::ResetConfig
            | Self::ClearBrowsingData { .. }
            | Self::DeleteAllBookmarks { .. }
            | Self::FactoryReset { .. }
            | Self::UninstallApp { .. }
            | Self::ResetStats { .. }
            | Self::DeleteHistory { .. }
            | Self::SaveBookmark { .. }
            | Self::RemoveBookmark { .. }
            | Self::Workspace { .. }
            | Self::Profile { .. }
            | Self::WebApp { .. }
            // A private tab keeps to its window, and no other tab comes in.
            | Self::TabDrag { .. }
            | Self::TabDropHere { .. }
            | Self::RenameBookmark { .. }
            | Self::CreateBookmarkFolder { .. }
            | Self::RenameBookmarkFolder { .. }
            | Self::DeleteBookmarkFolder { .. }
            | Self::MoveBookmarkToFolder { .. }
            | Self::PlaceBookmark { .. }
            | Self::ExportBookmarksHtml
            | Self::ImportBookmarksHtml { .. }
            | Self::ExportPortableConfig
            | Self::PreviewImport { .. }
            | Self::AnswerImport { .. }
            | Self::ExportCustomization
            | Self::ResetAppearance
            | Self::ImportFromBrowser { .. }
            | Self::UndoImportBatch { .. }
            | Self::SaveUserscripts { .. }
            | Self::SaveQuickLinks { .. }
            | Self::SaveNotes { .. }
            | Self::SetNewTabWallpaper { .. }
            | Self::ClearNewTabWallpaper
            | Self::UseOpenPagesForStartup
            | Self::SetAutostart { .. }
            | Self::SetShortcutIcons
            | Self::RecordShortcut { .. }
            | Self::UpdateAdblockLists
            | Self::InstallUpdate
            | Self::RestartForUpdate
            | Self::SkipUpdateVersion { .. }
            | Self::VaultSavePassword { .. }
            | Self::VaultDeletePassword { .. }
            | Self::VaultClearPasswords { .. }
            | Self::VaultExportPasswordsCsv
            | Self::VaultImportPasswordsCsv { .. }
            | Self::VaultSavePayment { .. }
            | Self::VaultDeletePayment { .. }
            | Self::VaultSaveContact { .. }
            | Self::VaultDeleteContact { .. }
            | Self::VaultSaveDocument { .. }
            | Self::VaultDeleteDocument { .. }
            | Self::VaultWipeAll { .. }
            | Self::PasswordPromptAction { .. }
            | Self::GetSiteAnswers
            | Self::ForgetSiteAnswer { .. }
            // Neither saves nor shows anything there.
            | Self::TimeMachine { .. } => false,
            // Its page asks by itself, and gets nothing.
            Self::Extension { act, .. } => *act == ExtensionAct::Measure,

            // The window, its tabs and its panels.
            Self::Ready
            | Self::NewTab { .. }
            | Self::OpenLink { .. }
            | Self::LinkClicked { .. }
            | Self::ActivateTab { .. }
            | Self::CloseTab { .. }
            | Self::ReopenClosedTab
            | Self::ReopenClosedAt { .. }
            | Self::MoveTab { .. }
            | Self::TabAction { .. }
            | Self::TabHover { .. }
            | Self::TabHoverEnd
            | Self::SearchTabs { .. }
            | Self::CreateTabGroup { .. }
            | Self::RenameTabGroup { .. }
            | Self::SetTabGroupColor { .. }
            | Self::ToggleTabGroup { .. }
            | Self::SetTabGroupPinned { .. }
            | Self::SetTabGroup { .. }
            | Self::MoveTabToGroup { .. }
            | Self::NewTabInGroup { .. }
            | Self::UngroupTabs { .. }
            | Self::CloseTabGroup { .. }
            | Self::EnterSplitView { .. }
            | Self::ExitSplitView
            | Self::SwapSplitView
            | Self::SetSplitRatio { .. }
            | Self::SleepInactiveTabs
            | Self::TabContextMenu { .. }
            | Self::TabGroupContextMenu { .. }
            | Self::NewTabContextMenu { .. }
            | Self::ToolbarContextMenu { .. }
            | Self::BookmarksMenu { .. }
            | Self::ContextMenuAction { .. }
            | Self::NewPrivateWindow
            | Self::WindowMinimize
            | Self::WindowToggleMaximize
            | Self::WindowClose
            | Self::CloseWindowNow { .. }
            | Self::WindowDrag
            | Self::SetTitlebarMetrics { .. }
            | Self::CaretRests { .. }
            | Self::OpenPanel { .. }
            | Self::PrepareOverlay
            | Self::OverlayReady
            | Self::OverlaySize { .. }
            | Self::CloseOverlay { .. }
            | Self::Shortcut { .. }
            | Self::PageDrawn { .. }
            | Self::PageUsed { .. }
            | Self::PagePressed { .. }
            | Self::Pressed
            | Self::PageTyped { .. }
            | Self::PromptAnswer { .. }
            | Self::AskHandler { .. }
            // It has an answer there, too: no.
            | Self::StoreAsks { .. }
            | Self::NewTabShown { .. }
            | Self::FocusStrip
            | Self::FocusPage => true,

            // Going to a page, and what is on it.
            Self::Back
            | Self::Forward
            | Self::Reload
            | Self::Stop
            | Self::Home
            | Self::Navigate { .. }
            | Self::Suggest { .. }
            | Self::SuggestSelect { .. }
            | Self::SaveDraft { .. }
            | Self::OpenPage { .. }
            | Self::OpenSettings
            | Self::MainMenu { .. }
            | Self::ToggleDarkSites
            | Self::Find { .. }
            | Self::FindClose
            | Self::ZoomReset
            | Self::ReloadWithoutProtections
            | Self::OpenRefusedWindow
            | Self::ErrorPageAction { .. }
            | Self::HttpsWarningAction { .. }
            | Self::LoginEvent { .. } => true,

            // Settings of this window only.
            Self::SaveConfig { .. }
            | Self::SaveNewTabPrefs { .. }
            | Self::SetSearchEngine { .. }
            | Self::SetMemorySaver { .. }
            | Self::SetSitePaused { .. }
            | Self::SetBlocker { .. }
            | Self::SetSiteException { .. }
            | Self::ToggleSidebar
            | Self::OpenSidebar { .. }
            | Self::CapturePage
            | Self::SetSidebarWidth { .. }
            | Self::PickDownloadFolder
            | Self::CompleteOnboarding
            | Self::CheckUpdatesChannel { .. }
            | Self::UpdateLater
            | Self::DismissUpdate { .. } => true,

            // Only reads, or opens something of the system. Each answers for a private window.
            Self::GetState
            | Self::GetStats { .. }
            | Self::GetMemory
            | Self::GetNewTabSummary
            | Self::GetPowerStatus
            | Self::GetHistory { .. }
            | Self::GetBookmarks { .. }
            | Self::GetBookmarkFolders
            | Self::GetDownloads
            | Self::GetUserscripts
            | Self::GetLatestImportBatch
            | Self::DetectBrowsers
            | Self::PreviewBrowser { .. }
            | Self::VaultList
            | Self::VaultSecret { .. }
            | Self::ExportTheme { .. }
            | Self::GetDefaultBrowser
            | Self::MakeDefaultBrowser
            | Self::GetVideoPackages
            | Self::CopyVideoCommand
            | Self::VideoFailed { .. }
            | Self::CheckForUpdates
            | Self::ShowUpdate
            | Self::OpenUpdateRelease => true,

            // The downloads of this window.
            Self::OpenDownload { .. }
            | Self::ShowDownload { .. }
            | Self::RemoveDownload { .. }
            | Self::PauseDownload { .. }
            | Self::ResumeDownload { .. }
            | Self::CancelDownload { .. }
            | Self::KeepDownload { .. }
            | Self::ToggleOpenWhenDone { .. }
            | Self::RetryDownload { .. }
            | Self::OpenDownloadsFolder
            | Self::PauseAllDownloads
            | Self::ClearDownloads => true,
        }
    }
}

/// Why a message was refused (logged, never shown to pages).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denied {
    Malformed,
    TooLarge,
    NotAllowed,
    BadToken,
}

/// Largest file that a page may import: bookmarks, settings or passwords.
pub const IMPORT_LIMIT: usize = 16 * 1024 * 1024;

/// Whether the message carries a whole file. The command is always its first field.
pub fn is_import(body: &str) -> bool {
    let start = &body.as_bytes()[..body.len().min(48)];
    ["importBookmarksHtml", "previewImport", "vaultImportPasswordsCsv"]
        .iter()
        .any(|cmd| start.windows(cmd.len()).any(|part| part == cmd.as_bytes()))
}

/// Parse and authorise a raw message. `tab_token` is the secret of the
/// sending tab (if the sender is a tab).
pub fn authorize(cap: Capability, body: &str, tab_token: Option<&str>) -> Result<IpcMessage, Denied> {
    // Settings/Welcome may import Netscape HTML, portable config JSON, or a local wallpaper image;
    // Chrome stays bounded at 64 KB except for `setNewTabWallpaper`.
    let limit = match cap {
        // Quotes and line ends take two bytes each in a message.
        Capability::Settings | Capability::Passwords if is_import(body) => 2 * IMPORT_LIMIT,
        Capability::Settings | Capability::Welcome | Capability::Passwords => 4 * 1024 * 1024,
        // A block of text to copy.
        Capability::TimeMachine => 1024 * 1024,
        // The New Tab page takes pictures of up to 8 MB, a third more as text.
        Capability::Chrome if body.contains("\"setNewTabWallpaper\"") => 12 * 1024 * 1024,
        // The note twice. Two windows that wrote at once can make it longer than its field allows.
        Capability::Chrome if body.contains("\"saveNotes\"") => 1024 * 1024,
        _ => 64 * 1024,
    };
    if body.len() > limit {
        return Err(Denied::TooLarge);
    }
    let msg: IpcMessage = serde_json::from_str(body).map_err(|_| Denied::Malformed)?;
    if !is_allowed(cap, &msg) {
        return Err(Denied::NotAllowed);
    }
    if cap == Capability::Web {
        let given = match &msg {
            IpcMessage::Shortcut { token, .. } => token.as_deref(),
            IpcMessage::LoginEvent { token, .. }
            | IpcMessage::PageDrawn { token }
            | IpcMessage::PageUsed { token }
            | IpcMessage::PagePressed { token }
            | IpcMessage::PageTyped { token }
            | IpcMessage::VideoFailed { token }
            | IpcMessage::AskHandler { token, .. }
            | IpcMessage::StoreAsks { token, .. }
            | IpcMessage::LinkClicked { token, .. } => Some(token.as_str()),
            _ => return Err(Denied::NotAllowed),
        };
        // The login detector has a secret of its own: one that leaks there opens nothing else.
        let expected = match &msg {
            IpcMessage::LoginEvent { .. } => tab_token.map(login_token),
            _ => tab_token.map(str::to_owned),
        };
        match (given, expected) {
            (Some(given), Some(expected)) if constant_time_eq(given.as_bytes(), expected.as_bytes()) => {}
            _ => return Err(Denied::BadToken),
        }
    }
    Ok(msg)
}

/// The name of the function that tells a store how its question ended. It opens nothing.
pub fn store_name(tab_token: &str) -> String {
    Sha256::digest(format!("store {tab_token}")).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The secret of the login detector of a tab, made from the tab's own. It can't be turned back.
pub fn login_token(tab_token: &str) -> String {
    Sha256::digest(format!("login {tab_token}")).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The capability table.
pub fn is_allowed(cap: Capability, msg: &IpcMessage) -> bool {
    use IpcMessage as M;
    if let M::TimeMachine { ask, .. } = msg {
        return ask.is_allowed(cap);
    }
    if let M::Extension { act, .. } = msg {
        return act.is_allowed(cap);
    }
    if let M::Profile { act, .. } = msg {
        return act.is_allowed(cap);
    }
    if matches!(msg, M::AskHandler { .. } | M::StoreAsks { .. } | M::VideoFailed { .. }) {
        return cap == Capability::Web;
    }
    if matches!(msg, M::PageDrawn { .. } | M::PageUsed { .. } | M::PagePressed { .. } | M::PageTyped { .. } | M::LinkClicked { .. }) {
        return !matches!(cap, Capability::Chrome | Capability::Overlay);
    }
    // The program sees the keys before a page does (`crate::keys`). Only Escape comes from there.
    if let M::Shortcut { action, .. } = msg {
        return *action == Shortcut::Escape || matches!(cap, Capability::Chrome | Capability::Overlay);
    }
    match cap {
        Capability::Chrome => matches!(
            msg,
            M::Ready
                | M::NewTab { .. }
                | M::OpenLink { .. }
                | M::NewPrivateWindow
                | M::ShowUpdate
                | M::RestartForUpdate
                | M::UpdateLater
                | M::DismissUpdate { .. }
                | M::ActivateTab { .. }
                | M::CloseTab { .. }
                | M::ReopenClosedTab
                | M::TabContextMenu { .. }
                | M::TabGroupContextMenu { .. }
                | M::NewTabContextMenu { .. }
                | M::ToolbarContextMenu { .. }
                | M::BookmarksMenu { .. }
                | M::MainMenu { .. }
                | M::ToggleDarkSites
                | M::MoveBookmarkToFolder { .. }
                | M::PlaceBookmark { .. }
                | M::TabAction { .. }
                | M::Back
                | M::Forward
                | M::Reload
                | M::Stop
                | M::Home
                | M::OpenSettings
                | M::SleepInactiveTabs
                | M::FocusPage
                | M::FocusStrip
                | M::MoveTab { .. }
                | M::TabDrag { .. }
                | M::TabDropHere { .. }
                | M::Suggest { .. }
                | M::SaveDraft { .. }
                | M::NewTabShown { .. }
                | M::SuggestSelect { .. }
                | M::OpenPanel { .. }
                | M::PrepareOverlay
                | M::ZoomReset
                | M::SaveQuickLinks { .. }
                | M::OpenPage { .. }
                | M::Navigate { .. }
                | M::CloseOverlay { .. }
                | M::Pressed
                | M::WindowMinimize
                | M::WindowToggleMaximize
                | M::WindowClose
                | M::WindowDrag
                | M::ToggleSidebar
                | M::OpenSidebar { .. }
                | M::CapturePage
                | M::SetSidebarWidth { .. }
                | M::SetTitlebarMetrics { .. }
                | M::CaretRests { .. }
                | M::SaveNewTabPrefs { .. }
                | M::GetNewTabSummary
                | M::SetSearchEngine { .. }
                | M::SaveNotes { .. }
                | M::SetNewTabWallpaper { .. }
                | M::ClearNewTabWallpaper
                | M::CreateTabGroup { .. }
                | M::RenameTabGroup { .. }
                | M::SetTabGroupColor { .. }
                | M::ToggleTabGroup { .. }
                | M::SetTabGroupPinned { .. }
                | M::SetTabGroup { .. }
                | M::MoveTabToGroup { .. }
                | M::NewTabInGroup { .. }
                | M::UngroupTabs { .. }
                | M::CloseTabGroup { .. }
                | M::EnterSplitView { .. }
                | M::ExitSplitView
                | M::SwapSplitView
                | M::SetSplitRatio { .. }
                | M::TabHover { .. }
                | M::TabHoverEnd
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
                | M::Workspace { .. }
                | M::WebApp { .. }
                | M::CopyVideoCommand
                | M::SetSitePaused { .. }
                | M::SetBlocker { .. }
                | M::SetSiteException { .. }
                | M::ReloadWithoutProtections
                | M::OpenRefusedWindow
                | M::OpenDownload { .. }
                | M::ShowDownload { .. }
                | M::RemoveDownload { .. }
                | M::PauseDownload { .. }
                | M::ResumeDownload { .. }
                | M::CancelDownload { .. }
                | M::KeepDownload { .. }
                | M::ToggleOpenWhenDone { .. }
                | M::RetryDownload { .. }
                | M::OpenDownloadsFolder
                | M::PauseAllDownloads
                | M::ClearDownloads
                | M::OpenPage { .. }
                | M::SearchTabs { .. }
                | M::ActivateTab { .. }
                | M::CloseTab { .. }
                | M::ReopenClosedAt { .. }
                | M::ContextMenuAction { .. }
                | M::PasswordPromptAction { .. }
                | M::PromptAnswer { .. }
                | M::CloseWindowNow { .. }
        ),
        Capability::Settings => matches!(
            msg,
            M::GetState
                | M::GetSiteAnswers
                | M::ForgetSiteAnswer { .. }
                | M::NewTab { .. }
                | M::SaveConfig { .. }
                | M::ResetConfig
                | M::SaveNewTabPrefs { .. }
                | M::SetNewTabWallpaper { .. }
                | M::ClearNewTabWallpaper
                | M::ClearBrowsingData { .. }
                | M::DeleteAllBookmarks { .. }
                | M::FactoryReset { .. }
                | M::DetectBrowsers
                | M::PreviewBrowser { .. }
                | M::ImportFromBrowser { .. }
                | M::GetLatestImportBatch
                | M::UndoImportBatch { .. }
                | M::ExportBookmarksHtml
                | M::ImportBookmarksHtml { .. }
                | M::ExportPortableConfig
                | M::ExportTheme { .. }
                | M::PreviewImport { .. }
                | M::AnswerImport { .. }
                | M::ExportCustomization
                | M::ResetAppearance
                | M::GetUserscripts
                | M::SaveUserscripts { .. }
                | M::UpdateAdblockLists
                | M::GetDefaultBrowser
                | M::MakeDefaultBrowser
                | M::GetVideoPackages
                | M::CopyVideoCommand
                | M::SetShortcutIcons
                | M::CheckForUpdates
                | M::CheckUpdatesChannel { .. }
                | M::SkipUpdateVersion { .. }
                | M::OpenUpdateRelease
                | M::InstallUpdate
                | M::RestartForUpdate
                | M::UpdateLater
                | M::SleepInactiveTabs
                | M::PickDownloadFolder
                | M::SetAutostart { .. }
                | M::UseOpenPagesForStartup
                | M::GetPowerStatus
                | M::RecordShortcut { .. }
                | M::OpenPage { .. }
                | M::ClearDownloads
                | M::VaultList
                | M::VaultSavePassword { .. }
                | M::VaultDeletePassword { .. }
                | M::VaultClearPasswords { .. }
                | M::VaultExportPasswordsCsv
                | M::VaultImportPasswordsCsv { .. }
                | M::VaultSavePayment { .. }
                | M::VaultDeletePayment { .. }
                | M::VaultSaveContact { .. }
                | M::VaultDeleteContact { .. }
                | M::VaultSaveDocument { .. }
                | M::VaultDeleteDocument { .. }
                | M::VaultWipeAll { .. }
                | M::VaultSecret { .. }
                | M::UninstallApp { .. }
        ),
        Capability::History => {
            matches!(msg, M::GetState | M::GetHistory { .. } | M::DeleteHistory { .. })
        }
        Capability::Bookmarks => matches!(
            msg,
            M::GetState
                | M::GetBookmarks { .. }
                | M::GetBookmarkFolders
                | M::CreateBookmarkFolder { .. }
                | M::RenameBookmarkFolder { .. }
                | M::DeleteBookmarkFolder { .. }
                | M::MoveBookmarkToFolder { .. }
                | M::PlaceBookmark { .. }
                | M::RenameBookmark { .. }
                | M::RemoveBookmark { .. }
                | M::OpenPage { .. }
        ),
        Capability::Downloads => matches!(
            msg,
            M::GetState
                | M::GetDownloads
                | M::OpenDownload { .. }
                | M::ShowDownload { .. }
                | M::RemoveDownload { .. }
                | M::PauseDownload { .. }
                | M::ResumeDownload { .. }
                | M::CancelDownload { .. }
                | M::KeepDownload { .. }
                | M::ToggleOpenWhenDone { .. }
                | M::RetryDownload { .. }
                | M::OpenDownloadsFolder
                | M::PauseAllDownloads
                | M::ClearDownloads
        ),
        Capability::About => matches!(
            msg,
            M::GetState
                | M::SetMemorySaver { .. }
                | M::CheckForUpdates
                | M::ShowUpdate
                | M::OpenPage { .. }
        ),
        Capability::HttpsWarning => {
            matches!(msg, M::GetState | M::HttpsWarningAction { .. })
        }
        Capability::Welcome => matches!(
            msg,
            M::GetState
                | M::SaveConfig { .. }
                | M::DetectBrowsers
                | M::PreviewBrowser { .. }
                | M::ImportFromBrowser { .. }
                | M::GetLatestImportBatch
                | M::UndoImportBatch { .. }
                | M::CompleteOnboarding
                | M::GetDefaultBrowser
                | M::MakeDefaultBrowser
                | M::GetVideoPackages
                | M::CopyVideoCommand
                | M::OpenPage { .. }
                | M::GetPowerStatus
        ),
        Capability::Passwords => matches!(
            msg,
            M::GetState
                | M::VaultList
                | M::VaultSavePassword { .. }
                | M::VaultDeletePassword { .. }
                | M::VaultClearPasswords { .. }
                | M::VaultExportPasswordsCsv
                | M::VaultImportPasswordsCsv { .. }
                | M::VaultSecret { .. }
                | M::OpenPage { .. }
        ),
        Capability::ErrorPage => {
            matches!(msg, M::Ready | M::GetState | M::ErrorPageAction { .. })
        }
        Capability::Stats => {
            matches!(
                msg,
                M::Ready | M::GetState | M::GetStats { .. } | M::GetMemory | M::ResetStats { .. } | M::OpenPage { .. }
            )
        }
        Capability::TimeMachine => matches!(msg, M::GetState | M::OpenPage { .. }),
        Capability::Web => matches!(msg, M::LoginEvent { .. }),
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
    fn whole_files_can_be_imported() {
        let message = |cmd: &str, field: &str, bytes: usize| {
            let whole = if cmd == "previewImport" { r#","whole":true"# } else { "" };
            format!(r#"{{"cmd":"{cmd}"{whole},"{field}":"{}"}}"#, "x".repeat(bytes))
        };
        let files = [
            ("importBookmarksHtml", "html"),
            ("previewImport", "json"),
            ("vaultImportPasswordsCsv", "csv"),
        ];
        for (cmd, field) in files {
            let body = message(cmd, field, 9 * 1024 * 1024);
            assert!(authorize(Capability::Settings, &body, None).is_ok(), "{cmd}");
            assert_eq!(authorize(Capability::Web, &body, Some("t")), Err(Denied::TooLarge));
        }
        let huge = message("importBookmarksHtml", "html", 2 * IMPORT_LIMIT);
        assert_eq!(authorize(Capability::Settings, &huge, None), Err(Denied::TooLarge));
        // The name of the command elsewhere opens nothing.
        let other = message("saveNotes", "importBookmarksHtml", 5 * 1024 * 1024);
        assert!(!is_import(&other[..10]) && authorize(Capability::About, &other, None).is_err());
        assert!(!is_import("é".repeat(40).as_str()));
    }

    /// A file used to change everything as soon as it was chosen.
    #[test]
    fn no_command_imports_settings_without_a_question() {
        for cmd in ["importPortableConfig", "importCustomization"] {
            let body = format!(r#"{{"cmd":"{cmd}","json":"{{}}"}}"#);
            assert_eq!(authorize(Capability::Settings, &body, None), Err(Denied::Malformed), "{cmd}");
        }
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
        for site in ["netlify.app", "settings.example.com", "settings:8443", "settings.invalid"] {
            let url = format!("https://{PROTOCOL_SCHEME}.{site}/");
            assert_eq!(Capability::of(Source::Tab(1), &url), Capability::Web, "{url}");
        }
    }

    #[test]
    fn a_view_for_websites_never_gets_the_rights_of_a_page() {
        for page in InternalPage::ALL {
            for url in [page.load_url(), page.display_url()] {
                assert_eq!(Capability::of_view(Source::Tab(1), &url, false), Capability::Web, "{url}");
            }
        }
        let name = PROTOCOL_SCHEME;
        for url in [
            format!("https://evil.com@{name}.settings/"),
            format!("https://{name}.settings:443/"),
            format!("https://{name}.%73ettings/"),
            format!("https:\\\\{name}.settings\\"),
            format!("https://{name}.set\ttings/"),
        ] {
            assert_eq!(Capability::of_view(Source::Tab(1), &url, false), Capability::Web, "{url:?}");
            assert!(protocol::is_internal(&url), "and no website goes there: {url:?}");
        }
        assert_eq!(Capability::of_view(Source::Tab(1), &internal("settings"), true), Capability::Settings);
        assert_eq!(Capability::of_view(Source::Tab(1), "https://example.com/", true), Capability::Web);
        // The bar and the panels have no kind of view: their address decides, as before.
        assert_eq!(Capability::of_view(Source::Chrome, &internal("chrome"), false), Capability::Chrome);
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
            r#"{"cmd":"renameBookmark","url":"https://a.com/","title":"x","address":"https://b.com/"}"#,
            r#"{"cmd":"removeBookmark","url":"https://a.com/"}"#,
            r#"{"cmd":"saveBookmark","url":"https://a.test/","title":"x","address":"https://b.test/"}"#,
            r#"{"cmd":"workspace","act":"open","name":"x"}"#,
            r#"{"cmd":"profile","act":"show"}"#,
            r#"{"cmd":"profile","act":"remove","id":"00000000000000ab"}"#,
            r#"{"cmd":"webApp","act":"open","site":"x"}"#,
            r#"{"cmd":"extension","act":"use","id":"x"}"#,
            r#"{"cmd":"getDownloads"}"#,
            r#"{"cmd":"openDownload","id":"s1"}"#,
            r#"{"cmd":"showDownload","id":"d1"}"#,
            r#"{"cmd":"removeDownload","id":"d1"}"#,
            r#"{"cmd":"clearDownloads"}"#,
            r#"{"cmd":"setSitePaused","paused":true}"#,
            r#"{"cmd":"openRefusedWindow"}"#,
            r#"{"cmd":"find","text":"password"}"#,
            r#"{"cmd":"findClose"}"#,
            r#"{"cmd":"zoomReset"}"#,
            r#"{"cmd":"moveTab","id":1,"index":0}"#,
            r#"{"cmd":"tabDrag","id":1,"step":"drop","outside":true}"#,
            r#"{"cmd":"tabDropHere","index":0}"#,
            r#"{"cmd":"suggest","text":"a","x":0,"y":0,"width":10}"#,
            r#"{"cmd":"openPanel","panel":"downloads","x":0,"y":0}"#,
            r#"{"cmd":"prepareOverlay"}"#,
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
        // The overlay cannot open arbitrary tabs, access the vault, or change settings.
        for body in [r#"{"cmd":"saveConfig","config":{}}"#, r#"{"cmd":"newTab"}"#, r#"{"cmd":"vaultList"}"#] {
            assert_eq!(authorize(Capability::Overlay, body, None), Err(Denied::NotAllowed), "{body}");
        }
        for body in [
            r#"{"cmd":"workspace","act":"save","name":"x"}"#,
            r#"{"cmd":"profile","act":"new","name":"x"}"#,
            r#"{"cmd":"profile","act":"remove","id":"00000000000000ab"}"#,
            r#"{"cmd":"webApp","act":"install","site":"https://a.test/","name":"x"}"#,
        ] {
            assert!(!authorize(Capability::Overlay, body, None).unwrap().allowed_in_private());
            assert_eq!(authorize(Capability::Settings, body, None), Err(Denied::NotAllowed));
        }
        // Pages cannot pause the blocker or reorder tabs.
        let pause = r#"{"cmd":"setSitePaused","paused":true}"#;
        let off = r#"{"cmd":"setBlocker","enabled":false}"#;
        for command in [pause, off] {
            // Settings has its own switch and saves it with everything else.
            assert_eq!(authorize(Capability::Settings, command, None), Err(Denied::NotAllowed), "{command}");
            assert_eq!(authorize(Capability::Web, command, None), Err(Denied::NotAllowed), "{command}");
            assert!(authorize(Capability::Overlay, command, None).is_ok(), "{command}");
        }
        let mv = r#"{"cmd":"moveTab","id":2,"index":0}"#;
        let drag = r#"{"cmd":"tabDrag","id":2,"step":"move","outside":true,"x":40.5,"y":20}"#;
        for mv in [mv, drag, r#"{"cmd":"tabDropHere","index":1,"groupId":3}"#] {
            assert!(authorize(Capability::Chrome, mv, None).is_ok(), "{mv}");
            assert_eq!(authorize(Capability::Bookmarks, mv, None), Err(Denied::NotAllowed));
            assert_eq!(authorize(Capability::Overlay, mv, None), Err(Denied::NotAllowed));
        }
    }

    /// B71-2: "Reset…" and "Clear data…" of a private window reached for the normal profile.
    #[test]
    fn a_private_window_never_touches_the_normal_profile() {
        for body in [
            r#"{"cmd":"resetConfig"}"#,
            r#"{"cmd":"clearBrowsingData"}"#,
            r#"{"cmd":"clearBrowsingData","cookies":true,"sitePrefs":true}"#,
            r#"{"cmd":"deleteAllBookmarks","confirm":"DELETE"}"#,
            r#"{"cmd":"factoryReset","confirm":"RESET"}"#,
            r#"{"cmd":"vaultWipeAll","confirm":"RESET"}"#,
            r#"{"cmd":"vaultExportPasswordsCsv"}"#,
            r#"{"cmd":"previewImport","json":"{}","whole":true}"#,
            r#"{"cmd":"answerImport","number":1,"accept":true}"#,
            r#"{"cmd":"exportPortableConfig"}"#,
            r#"{"cmd":"exportCustomization"}"#,
            r#"{"cmd":"resetAppearance"}"#,
            r#"{"cmd":"setAutostart","enabled":true}"#,
            r#"{"cmd":"uninstallApp","deleteData":true}"#,
            r#"{"cmd":"useOpenPagesForStartup"}"#,
        ] {
            let msg = authorize(Capability::Settings, body, None).unwrap();
            assert!(!msg.allowed_in_private(), "{body}");
        }
        let reset = authorize(Capability::Stats, r#"{"cmd":"resetStats","confirm":true}"#, None).unwrap();
        assert!(!reset.allowed_in_private());
        for body in [r#"{"cmd":"getState"}"#, r#"{"cmd":"saveConfig","config":{}}"#, r#"{"cmd":"checkForUpdates"}"#] {
            assert!(authorize(Capability::Settings, body, None).unwrap().allowed_in_private(), "{body}");
        }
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
                forms: false,
                range: ClearRange::All,
                snapshots: false,
            }
        );
    }

    /// Only the panel shows what an extension may do, so only there the person can say yes.
    #[test]
    fn an_extension_is_accepted_in_its_panel_and_nowhere_else() {
        use Capability::*;
        for act in [
            "use", "get", "getFile", "getFolder", "accept", "decline", "review", "enable", "disable", "pin", "remove",
            "takeBack", "options", "update", "measure", "restart", "newTab", "side", "closeSide",
        ] {
            let body = format!(r#"{{"cmd":"extension","act":"{act}","id":"x","mark":"y"}}"#);
            let may = |cap| authorize(cap, &body, Some("t"));
            // The × of the side panel is in the head that the top bar draws.
            assert_eq!(may(Chrome).is_ok(), matches!(act, "use" | "get" | "closeSide"), "{act}");
            assert_eq!(may(Overlay).is_ok(), !matches!(act, "update" | "measure" | "takeBack"), "{act}");
            assert_eq!(may(Settings).is_ok(), !matches!(act, "use" | "get" | "accept" | "decline"), "{act}");
            for cap in [History, Bookmarks, Downloads, About, HttpsWarning, Welcome, Passwords, ErrorPage, Stats, TimeMachine, Web] {
                assert!(may(cap).is_err(), "{act} from {cap:?}");
            }
            let msg = may(Settings).or(may(Overlay)).unwrap();
            assert_eq!(msg.allowed_in_private(), act == "measure", "{act}");
            assert_eq!(msg.is_action(), act != "measure", "{act}");
        }
    }

    #[test]
    fn a_store_asks_with_the_token_of_its_tab_and_only_as_a_website() {
        let asks = |act: &str, token: &str| format!(r#"{{"cmd":"storeAsks","act":"{act}","id":"x","token":"{token}"}}"#);
        for act in ["list", "add", "remove", "enable"] {
            let msg = authorize(Capability::Web, &asks(act, "t"), Some("t")).unwrap();
            assert!(!msg.is_action(), "a page can send it by itself");
            assert_eq!(authorize(Capability::Web, &asks(act, "u"), Some("t")), Err(Denied::BadToken));
            for cap in [Capability::Chrome, Capability::Overlay, Capability::Settings, Capability::About] {
                assert!(authorize(cap, &asks(act, "t"), Some("t")).is_err(), "{act} from {cap:?}");
            }
        }
        assert!(authorize(Capability::Web, &asks("accept", "t"), Some("t")).is_err(), "the person says yes in our box");
        assert_ne!(store_name("t"), login_token("t"));
    }

    #[test]
    fn a_click_on_the_open_tab_is_only_for_the_top_bar() {
        let again = r#"{"cmd":"activateTab","id":1,"again":true}"#;
        assert_eq!(authorize(Capability::Chrome, again, None).unwrap(), IpcMessage::ActivateTab { id: 1, again: true });
        assert_eq!(
            authorize(Capability::Chrome, r#"{"cmd":"activateTab","id":1}"#, None).unwrap(),
            IpcMessage::ActivateTab { id: 1, again: false }
        );
        assert!(authorize(Capability::Web, again, None).is_err());
        assert!(authorize(Capability::Settings, again, None).is_err());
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
            r#"{"cmd":"importFromBrowser","browserId":"chrome:Default","bookmarks":true,"history":true,"tabs":true}"#,
            r#"{"cmd":"exportBookmarksHtml"}"#,
            r#"{"cmd":"importBookmarksHtml","html":"<a href='https://a.com'>a</a>"}"#,
            r#"{"cmd":"exportPortableConfig"}"#,
            r##"{"cmd":"exportTheme","theme":{"baseColor":"#101010","surfaceColor":"#202020","accentColor":"#303030"}}"##,
            r#"{"cmd":"previewImport","json":"{}","whole":false}"#,
            r#"{"cmd":"answerImport","number":1,"accept":true}"#,
            r#"{"cmd":"exportCustomization"}"#,
            r#"{"cmd":"resetAppearance"}"#,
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
    fn websites_and_userscripts_cannot_use_any_beta2_command() {
        for body in [
            r#"{"cmd":"windowMinimize"}"#,
            r#"{"cmd":"windowToggleMaximize"}"#,
            r#"{"cmd":"windowClose"}"#,
            r#"{"cmd":"windowDrag"}"#,
            r#"{"cmd":"toggleSidebar"}"#,
            r#"{"cmd":"openSidebar","on":true}"#,
            r#"{"cmd":"capturePage"}"#,
            r#"{"cmd":"recordShortcut","on":true}"#,
            r#"{"cmd":"getNewTabSummary"}"#,
            r#"{"cmd":"setSearchEngine","engine":"brave"}"#,
            r#"{"cmd":"setSidebarWidth","width":240}"#,
            r#"{"cmd":"setTitlebarMetrics","dragHeight":40,"leftReserved":200,"rightReserved":140}"#,
            r#"{"cmd":"caretRests","on":true}"#,
            r#"{"cmd":"saveNewTabPrefs","prefs":{}}"#,
            r#"{"cmd":"saveNotes","text":"secret","known":"","edit":1}"#,
            r#"{"cmd":"saveDraft","id":1,"field":"omnibox","text":"x"}"#,
            r#"{"cmd":"newTabShown","id":1}"#,
            r#"{"cmd":"setNewTabWallpaper","dataUrl":"data:image/png;base64,AA=="}"#,
            r#"{"cmd":"clearNewTabWallpaper"}"#,
            r#"{"cmd":"reloadWithoutProtections"}"#,
            r#"{"cmd":"previewBrowser","browserId":"chrome:Default"}"#,
            r#"{"cmd":"getLatestImportBatch"}"#,
            r#"{"cmd":"undoImportBatch","batchId":"b1"}"#,
            r#"{"cmd":"updateAdblockLists"}"#,
            r#"{"cmd":"getDefaultBrowser"}"#,
            r#"{"cmd":"makeDefaultBrowser"}"#,
            r#"{"cmd":"getVideoPackages"}"#,
            r#"{"cmd":"copyVideoCommand"}"#,
            r#"{"cmd":"setShortcutIcons"}"#,
            r#"{"cmd":"completeOnboarding"}"#,
            r#"{"cmd":"getBookmarkFolders"}"#,
            r#"{"cmd":"createBookmarkFolder","name":"Work"}"#,
            r#"{"cmd":"renameBookmarkFolder","id":1,"name":"Home"}"#,
            r#"{"cmd":"deleteBookmarkFolder","id":1}"#,
            r#"{"cmd":"moveBookmarkToFolder","url":"https://a.com/","folderId":1}"#,
            r#"{"cmd":"placeBookmark","url":"https://a.com/","nextTo":"https://b.com/","after":true}"#,
        ] {
            assert_eq!(authorize(Capability::Web, body, Some("t")), Err(Denied::NotAllowed), "{body}");
            let with_token = body.replacen('}', r#","token":"t"}"#, 1);
            assert!(authorize(Capability::Web, &with_token, Some("t")).is_err(), "{with_token}");
        }
        assert!(authorize(Capability::Chrome, r#"{"cmd":"windowMinimize"}"#, None).is_ok());
        assert!(authorize(Capability::Chrome, r#"{"cmd":"saveDraft","id":1,"field":"search","text":null}"#, None).is_ok());
        assert!(authorize(Capability::Overlay, r#"{"cmd":"saveDraft","id":1,"field":"search","text":null}"#, None).is_err());
        assert!(authorize(Capability::Settings, r#"{"cmd":"windowClose"}"#, None).is_err());
        assert!(authorize(Capability::Welcome, r#"{"cmd":"completeOnboarding"}"#, None).is_ok());
        assert!(authorize(Capability::Welcome, r#"{"cmd":"factoryReset","confirm":"RESET"}"#, None).is_err());
        assert!(authorize(Capability::Bookmarks, r#"{"cmd":"createBookmarkFolder","name":"Work"}"#, None).is_ok());
        assert!(authorize(Capability::History, r#"{"cmd":"createBookmarkFolder","name":"Work"}"#, None).is_err());
        assert!(authorize(Capability::Overlay, r#"{"cmd":"reloadWithoutProtections"}"#, None).is_ok());
        assert!(authorize(Capability::Settings, r#"{"cmd":"updateAdblockLists"}"#, None).is_ok());
    }

    #[test]
    fn a_page_can_only_say_that_escape_was_pressed() {
        let ok = r#"{"cmd":"shortcut","action":"escape","token":"secret"}"#;
        assert!(matches!(
            authorize(Capability::Web, ok, Some("secret")),
            Ok(IpcMessage::Shortcut { action: Shortcut::Escape, .. })
        ));
        assert_eq!(authorize(Capability::Web, ok, Some("other")), Err(Denied::BadToken));
        assert_eq!(authorize(Capability::Web, ok, None), Err(Denied::BadToken));
        let missing = r#"{"cmd":"shortcut","action":"escape"}"#;
        assert_eq!(authorize(Capability::Web, missing, Some("secret")), Err(Denied::BadToken));
        let new_tab = r#"{"cmd":"shortcut","action":"new-tab","token":"secret"}"#;
        for cap in [Capability::Web, Capability::Settings, Capability::ErrorPage] {
            assert_eq!(authorize(cap, new_tab, Some("secret")), Err(Denied::NotAllowed));
        }
        assert!(authorize(Capability::Chrome, new_tab, None).is_ok());
    }

    #[test]
    fn a_page_of_a_tab_tells_about_itself_with_its_token() {
        // That it was drawn, that the person used it, and how they clicked on a link.
        for (cmd, is_action) in [("pageDrawn", false), ("pageUsed", false), ("pagePressed", false), ("linkClicked", true)] {
            let msg = &format!(r#"{{"cmd":"{cmd}","token":"secret"}}"#);
            assert!(authorize(Capability::Web, msg, Some("secret")).is_ok_and(|msg| msg.is_action() == is_action));
            assert_eq!(authorize(Capability::Web, msg, Some("other")), Err(Denied::BadToken));
            assert_eq!(authorize(Capability::Web, msg, None), Err(Denied::BadToken));
            let bare = format!(r#"{{"cmd":"{cmd}"}}"#);
            assert_eq!(authorize(Capability::Web, &bare, Some("secret")), Err(Denied::Malformed));
            assert!(authorize(Capability::Settings, msg, None).is_ok());
            assert_eq!(authorize(Capability::Chrome, msg, None), Err(Denied::NotAllowed));
            assert_eq!(authorize(Capability::Overlay, msg, None), Err(Denied::NotAllowed));
        }
    }

    /// Only a website tells of a video that failed, and the command to copy is never its own.
    #[test]
    fn a_video_that_failed_is_told_with_the_token() {
        let tells = r#"{"cmd":"videoFailed","token":"t"}"#;
        assert!(authorize(Capability::Web, tells, Some("t")).is_ok_and(|msg| !msg.is_action()));
        assert_eq!(authorize(Capability::Web, tells, Some("u")), Err(Denied::BadToken));
        for cap in [Capability::Settings, Capability::Welcome, Capability::Overlay, Capability::Chrome] {
            assert_eq!(authorize(cap, tells, None), Err(Denied::NotAllowed), "{cap:?}");
        }
        for cap in [Capability::Settings, Capability::Welcome, Capability::Overlay] {
            assert!(authorize(cap, r#"{"cmd":"copyVideoCommand"}"#, None).is_ok(), "{cap:?}");
        }
        assert!(authorize(Capability::Overlay, r#"{"cmd":"getVideoPackages"}"#, None).is_err());
    }

    /// Only a website asks to open the links of a kind, and only Settings sees and takes back what was decided.
    #[test]
    fn questions_and_answers_of_sites_go_one_way() {
        let asks = r#"{"cmd":"askHandler","scheme":"mailto","url":"https://a.com/?to=%s","token":"t"}"#;
        assert!(authorize(Capability::Web, asks, Some("t")).is_ok_and(|msg| !msg.is_action()));
        assert_eq!(authorize(Capability::Web, asks, Some("other")), Err(Denied::BadToken));
        let mine = [r#"{"cmd":"getSiteAnswers"}"#, r#"{"cmd":"forgetSiteAnswer","origin":"https://a.com","name":"camera"}"#];
        for cap in [Capability::Chrome, Capability::Overlay, Capability::About, Capability::Stats] {
            assert_eq!(authorize(cap, asks, Some("t")), Err(Denied::NotAllowed), "{cap:?}");
            for msg in mine {
                assert_eq!(authorize(cap, msg, None), Err(Denied::NotAllowed), "{cap:?}: {msg}");
            }
        }
        for msg in mine {
            assert_eq!(authorize(Capability::Web, msg, Some("t")), Err(Denied::NotAllowed), "{msg}");
            assert!(authorize(Capability::Settings, msg, None).is_ok_and(|msg| !msg.allowed_in_private()), "{msg}");
        }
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
        assert!(authorize(Capability::Settings, r#"{"cmd":"newTab"}"#, None).is_ok());
        assert_eq!(authorize(Capability::Web, r#"{"cmd":"newTab"}"#, Some("t")), Err(Denied::NotAllowed));
    }

    #[test]
    fn malformed_messages_are_rejected() {
        for body in
            ["", "null", "{}", r#"{"cmd":"rmRf"}"#, r#"{"cmd":"closeTab"}"#, r#"{"cmd":"closeTab","id":1,"extra":1}"#]
        {
            assert_eq!(authorize(Capability::Chrome, body, None), Err(Denied::Malformed), "{body}");
        }
        let huge = format!(r#"{{"cmd":"navigate","input":"{}"}}"#, "a".repeat(70_000));
        assert_eq!(authorize(Capability::Chrome, &huge, None), Err(Denied::TooLarge));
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
    fn websites_cannot_use_vault_groups_split_or_startup_commands() {
        for body in [
            r#"{"cmd":"vaultList"}"#,
            r#"{"cmd":"vaultExportPasswordsCsv"}"#,
            r#"{"cmd":"vaultImportPasswordsCsv","csv":"url,username,password"}"#,
            r#"{"cmd":"vaultClearPasswords","confirm":"DELETE"}"#,
            r#"{"cmd":"vaultWipeAll","confirm":"RESET"}"#,
            r#"{"cmd":"vaultSecret","kind":"password","id":1,"copy":true}"#,
            r#"{"cmd":"vaultSecret","kind":"payment","id":1}"#,
            r#"{"cmd":"setAutostart","enabled":true}"#,
            r#"{"cmd":"pickDownloadFolder"}"#,
            r#"{"cmd":"useOpenPagesForStartup"}"#,
            r#"{"cmd":"createTabGroup","tabId":1,"name":"Work"}"#,
            r#"{"cmd":"enterSplitView","primary":1,"secondary":2}"#,
            r#"{"cmd":"exitSplitView"}"#,
            r#"{"cmd":"searchTabs","query":"bank"}"#,
            r#"{"cmd":"checkUpdatesChannel","channel":"beta"}"#,
        ] {
            assert_eq!(authorize(Capability::Web, body, Some("t")), Err(Denied::NotAllowed), "{body}");
            assert_eq!(authorize(Capability::History, body, None), Err(Denied::NotAllowed), "{body}");
        }
        // Passwords page can access password vault commands, never autostart or FactoryReset.
        assert!(authorize(Capability::Passwords, r#"{"cmd":"vaultList"}"#, None).is_ok());
        assert_eq!(authorize(Capability::Passwords, r#"{"cmd":"setAutostart","enabled":true}"#, None), Err(Denied::NotAllowed));
        assert_eq!(authorize(Capability::Passwords, r#"{"cmd":"factoryReset","confirm":"RESET"}"#, None), Err(Denied::NotAllowed));
    }

    #[test]
    fn only_settings_installs_updates() {
        let install = r#"{"cmd":"installUpdate"}"#;
        assert_eq!(authorize(Capability::Settings, install, None), Ok(IpcMessage::InstallUpdate));
        for restart in [r#"{"cmd":"restartForUpdate"}"#, r#"{"cmd":"updateLater"}"#] {
            for cap in [Capability::Chrome, Capability::Settings] {
                assert!(authorize(cap, restart, None).is_ok_and(|msg| !msg.is_action()), "{restart}");
            }
            assert_eq!(authorize(Capability::Web, restart, Some("tok")), Err(Denied::NotAllowed));
        }
        // The top bar sends this when the notice of the update itself changes its width.
        let width = r#"{"cmd":"setTitlebarMetrics","dragHeight":40,"leftReserved":200,"rightReserved":575}"#;
        assert!(authorize(Capability::Chrome, width, None).is_ok_and(|msg| !msg.is_action()));
        for cap in [
            Capability::Web,
            Capability::Chrome,
            Capability::Overlay,
            Capability::About,
            Capability::Welcome,
            Capability::ErrorPage,
            Capability::Downloads,
        ] {
            assert_eq!(authorize(cap, install, Some("t")), Err(Denied::NotAllowed), "{cap:?}");
        }
        for body in [r#"{"cmd":"showUpdate"}"#, r#"{"cmd":"checkForUpdates"}"#, r#"{"cmd":"openUpdateRelease"}"#] {
            assert_eq!(authorize(Capability::Web, body, Some("t")), Err(Denied::NotAllowed), "{body}");
        }
    }

    #[test]
    fn about_capability_is_narrow_and_web_cannot_toggle_memory_saver() {
        assert_eq!(
            authorize(Capability::About, r#"{"cmd":"setMemorySaver","enabled":false}"#, None),
            Ok(IpcMessage::SetMemorySaver { enabled: false })
        );
        assert_eq!(
            authorize(Capability::About, r#"{"cmd":"checkForUpdates"}"#, None),
            Ok(IpcMessage::CheckForUpdates)
        );
        assert_eq!(
            authorize(Capability::About, r#"{"cmd":"showUpdate"}"#, None),
            Ok(IpcMessage::ShowUpdate)
        );
        for denied in [
            r#"{"cmd":"saveConfig","config":{}}"#,
            r#"{"cmd":"resetConfig"}"#,
            r#"{"cmd":"clearBrowsingData"}"#,
            r#"{"cmd":"vaultList"}"#,
            r#"{"cmd":"getHistory","query":""}"#,
            r#"{"cmd":"getBookmarks"}"#,
            r#"{"cmd":"factoryReset","confirm":"RESET"}"#,
        ] {
            assert_eq!(authorize(Capability::About, denied, None), Err(Denied::NotAllowed), "{denied}");
        }
        assert_eq!(
            authorize(Capability::Web, r#"{"cmd":"setMemorySaver","enabled":false}"#, Some("t")),
            Err(Denied::NotAllowed)
        );
        assert!(
            authorize(Capability::Web, r#"{"cmd":"setMemorySaver","enabled":false,"token":"t"}"#, Some("t")).is_err()
        );
    }

    #[test]
    fn tab_group_dnd_and_new_tab_commands_are_chrome_only() {
        let move_in = r#"{"cmd":"moveTabToGroup","id":3,"groupId":1,"index":2}"#;
        let move_out = r#"{"cmd":"moveTabToGroup","id":3}"#;
        let new_in = r#"{"cmd":"newTabInGroup","groupId":1}"#;

        assert_eq!(
            authorize(Capability::Chrome, move_in, None),
            Ok(IpcMessage::MoveTabToGroup { id: 3, group_id: Some(1), index: Some(2) })
        );
        assert_eq!(
            authorize(Capability::Chrome, move_out, None),
            Ok(IpcMessage::MoveTabToGroup { id: 3, group_id: None, index: None })
        );
        assert_eq!(
            authorize(Capability::Chrome, new_in, None),
            Ok(IpcMessage::NewTabInGroup { group_id: 1 })
        );

        for body in [move_in, move_out, new_in] {
            assert_eq!(authorize(Capability::Web, body, Some("t")), Err(Denied::NotAllowed), "{body}");
            assert_eq!(authorize(Capability::Settings, body, None), Err(Denied::NotAllowed), "{body}");
            assert_eq!(authorize(Capability::Overlay, body, None), Err(Denied::NotAllowed), "{body}");
            let with_token = body.replacen('}', r#","token":"t"}"#, 1);
            assert!(authorize(Capability::Web, &with_token, Some("t")).is_err(), "{with_token}");
        }
    }

    #[test]
    fn error_page_and_download_control_capabilities_are_strictly_scoped() {
        assert_eq!(Capability::of(Source::Tab(1), &internal("error")), Capability::ErrorPage);

        let err_action = r#"{"cmd":"errorPageAction","action":"retry"}"#;
        assert_eq!(
            authorize(Capability::ErrorPage, err_action, None),
            Ok(IpcMessage::ErrorPageAction { action: "retry".to_string() })
        );
        assert!(authorize(Capability::ErrorPage, r#"{"cmd":"ready"}"#, None).is_ok());
        assert!(authorize(Capability::ErrorPage, r#"{"cmd":"getState"}"#, None).is_ok());
        for denied_cap in [
            Capability::Web,
            Capability::Chrome,
            Capability::Overlay,
            Capability::Settings,
            Capability::Downloads,
            Capability::HttpsWarning,
            Capability::About,
        ] {
            assert_eq!(authorize(denied_cap, err_action, Some("t")), Err(Denied::NotAllowed), "{denied_cap:?}");
        }
        // ErrorPage cannot touch settings, vault, or downloads.
        for denied_msg in [
            r#"{"cmd":"saveConfig","config":{}}"#,
            r#"{"cmd":"vaultList"}"#,
            r#"{"cmd":"pauseDownload","id":"s1"}"#,
            r#"{"cmd":"newTab"}"#,
        ] {
            assert_eq!(authorize(Capability::ErrorPage, denied_msg, None), Err(Denied::NotAllowed), "{denied_msg}");
        }

        // Download management commands are allowed ONLY for Overlay and Downloads (never Web).
        for dl_msg in [
            r#"{"cmd":"pauseDownload","id":"s1"}"#,
            r#"{"cmd":"resumeDownload","id":"s1"}"#,
            r#"{"cmd":"cancelDownload","id":"s1"}"#,
            r#"{"cmd":"keepDownload","id":"s1"}"#,
            r#"{"cmd":"toggleOpenWhenDone","id":"s1"}"#,
            r#"{"cmd":"retryDownload","id":"s1"}"#,
            r#"{"cmd":"openDownloadsFolder"}"#,
            r#"{"cmd":"pauseAllDownloads"}"#,
            r#"{"cmd":"removeDownload","id":"s1"}"#,
            r#"{"cmd":"clearDownloads"}"#,
        ] {
            assert!(authorize(Capability::Overlay, dl_msg, None).is_ok(), "Overlay: {dl_msg}");
            assert!(authorize(Capability::Downloads, dl_msg, None).is_ok(), "Downloads: {dl_msg}");
            for denied_cap in [
                Capability::Web,
                Capability::Chrome,
                Capability::History,
                Capability::Bookmarks,
                Capability::About,
                Capability::ErrorPage,
            ] {
                assert_eq!(authorize(denied_cap, dl_msg, Some("t")), Err(Denied::NotAllowed), "{denied_cap:?}: {dl_msg}");
            }
            if dl_msg != r#"{"cmd":"clearDownloads"}"# {
                assert_eq!(authorize(Capability::Settings, dl_msg, None), Err(Denied::NotAllowed), "Settings: {dl_msg}");
            }
            let with_token = dl_msg.replacen('}', r#","token":"t"}"#, 1);
            assert!(authorize(Capability::Web, &with_token, Some("t")).is_err(), "{with_token}");
        }
    }

    #[test]
    fn wave3_context_menu_login_uninstall_and_stats_capabilities_are_strictly_scoped() {
        assert_eq!(Capability::of(Source::Tab(1), &internal("stats")), Capability::Stats);

        // Websites cannot invoke UninstallApp, GetStats, ResetStats, ContextMenuAction,
        // PasswordPromptAction, TabGroupContextMenu, or NewTabContextMenu (with or without token).
        for body in [
            r#"{"cmd":"uninstallApp","deleteData":false}"#,
            r#"{"cmd":"uninstallApp","deleteData":true}"#,
            r#"{"cmd":"getStats","range":"7d"}"#,
            r#"{"cmd":"resetStats","confirm":true}"#,
            r#"{"cmd":"contextMenuAction","action":"inspect"}"#,
            r#"{"cmd":"passwordPromptAction","action":"fill","origin":"https://example.com","entryId":1}"#,
            r#"{"cmd":"tabGroupContextMenu","groupId":1,"x":10,"y":20}"#,
            r#"{"cmd":"newTabContextMenu","x":10,"y":20}"#,
        ] {
            assert_eq!(authorize(Capability::Web, body, Some("tok")), Err(Denied::NotAllowed), "{body}");
            let with_token = body.replacen('}', r#","token":"tok"}"#, 1);
            assert!(authorize(Capability::Web, &with_token, Some("tok")).is_err(), "{with_token}");
        }

        // LoginEvent on Capability::Web requires the secret of the tab's login detector.
        let login = |token: &str| {
            format!(r#"{{"cmd":"loginEvent","token":"{token}","kind":"formDetected","origin":"https://example.com"}}"#)
        };
        let (own, shortcut) = (login_token("secret"), r#"{"cmd":"shortcut","action":"escape","token":"TOKEN"}"#);
        assert_eq!(authorize(Capability::Web, &login("secret"), Some("secret")), Err(Denied::BadToken));
        assert_eq!(authorize(Capability::Web, &shortcut.replace("TOKEN", &own), Some("secret")), Err(Denied::BadToken));
        let login = &*login(&own);
        assert!(matches!(
            authorize(Capability::Web, login, Some("secret")),
            Ok(IpcMessage::LoginEvent { kind, .. }) if kind == "formDetected"
        ));
        assert_eq!(authorize(Capability::Web, login, Some("wrong")), Err(Denied::BadToken));
        assert_eq!(authorize(Capability::Web, login, None), Err(Denied::BadToken));

        // UninstallApp is Settings ONLY.
        let uninstall = r#"{"cmd":"uninstallApp","deleteData":false}"#;
        assert!(authorize(Capability::Settings, uninstall, None).is_ok());
        for denied_cap in [
            Capability::Web,
            Capability::Chrome,
            Capability::Overlay,
            Capability::About,
            Capability::Stats,
            Capability::Passwords,
            Capability::History,
        ] {
            assert_eq!(authorize(denied_cap, uninstall, Some("t")), Err(Denied::NotAllowed), "{denied_cap:?}");
        }

        // GetStats, GetMemory & ResetStats are Stats ONLY; Stats cannot touch settings or vault.
        assert!(authorize(Capability::Stats, r#"{"cmd":"ready"}"#, None).is_ok());
        for stats_cmd in
            [r#"{"cmd":"getStats","range":"today"}"#, r#"{"cmd":"getMemory"}"#, r#"{"cmd":"resetStats","confirm":true}"#]
        {
            assert!(authorize(Capability::Stats, stats_cmd, None).is_ok(), "{stats_cmd}");
            for denied_cap in [
                Capability::Web,
                Capability::Chrome,
                Capability::Overlay,
                Capability::Settings,
                Capability::About,
                Capability::Passwords,
            ] {
                assert_eq!(authorize(denied_cap, stats_cmd, Some("t")), Err(Denied::NotAllowed), "{denied_cap:?}");
            }
        }
        for denied_for_stats in [
            r#"{"cmd":"saveConfig","config":{}}"#,
            r#"{"cmd":"vaultList"}"#,
            r#"{"cmd":"uninstallApp","deleteData":false}"#,
            r#"{"cmd":"contextMenuAction","action":"closeTab"}"#,
            r#"{"cmd":"passwordPromptAction","action":"save","origin":"https://a.com"}"#,
        ] {
            assert_eq!(authorize(Capability::Stats, denied_for_stats, None), Err(Denied::NotAllowed));
        }

        // ContextMenuAction, PasswordPromptAction and CloseWindowNow are Overlay ONLY.
        for ov_cmd in [
            r#"{"cmd":"contextMenuAction","action":"reload"}"#,
            r#"{"cmd":"closeWindowNow","askAgain":false}"#,
            r#"{"cmd":"passwordPromptAction","action":"notNow","origin":"https://a.com"}"#,
            r#"{"cmd":"promptAnswer","id":1,"yes":true,"remember":true}"#,
        ] {
            assert!(authorize(Capability::Overlay, ov_cmd, None).is_ok(), "{ov_cmd}");
            for denied_cap in [Capability::Web, Capability::Chrome, Capability::Settings, Capability::Stats] {
                assert_eq!(authorize(denied_cap, ov_cmd, Some("t")), Err(Denied::NotAllowed), "{denied_cap:?}");
            }
        }

        // TabGroupContextMenu, NewTabContextMenu, and ToolbarContextMenu are Chrome ONLY.
        for ch_cmd in [
            r#"{"cmd":"tabGroupContextMenu","groupId":1,"x":5,"y":5}"#,
            r#"{"cmd":"newTabContextMenu","x":5,"y":5}"#,
            r#"{"cmd":"toolbarContextMenu","button":"stats","x":5,"y":5}"#,
            r#"{"cmd":"toolbarContextMenu","button":null,"x":5,"y":5}"#,
            r#"{"cmd":"toolbarContextMenu","x":5,"y":5}"#,
            r#"{"cmd":"toolbarContextMenu","bookmark":"https://a.test/","x":5,"y":5}"#,
            r#"{"cmd":"bookmarksMenu","folder":1,"x":5,"y":5}"#,
            r#"{"cmd":"mainMenu","x":5,"y":5}"#,
            r#"{"cmd":"toggleDarkSites"}"#,
        ] {
            assert!(authorize(Capability::Chrome, ch_cmd, None).is_ok(), "{ch_cmd}");
            assert_eq!(authorize(Capability::Overlay, ch_cmd, None), Err(Denied::NotAllowed), "{ch_cmd}");
            assert_eq!(authorize(Capability::Settings, ch_cmd, None), Err(Denied::NotAllowed), "{ch_cmd}");
            assert_eq!(authorize(Capability::Stats, ch_cmd, None), Err(Denied::NotAllowed), "{ch_cmd}");
            assert_eq!(authorize(Capability::Web, ch_cmd, Some("tok")), Err(Denied::NotAllowed), "{ch_cmd}");
            let with_token = ch_cmd.replacen('}', r#","token":"tok"}"#, 1);
            assert!(authorize(Capability::Web, &with_token, Some("tok")).is_err(), "{with_token}");
        }
        assert_eq!(
            authorize(Capability::Chrome, r#"{"cmd":"toolbarContextMenu","button":"stats","x":12,"y":34}"#, None),
            Ok(IpcMessage::ToolbarContextMenu {
                button: Some("stats".to_string()),
                bookmark: None,
                more: Vec::new(),
                x: 12.0,
                y: 34.0
            })
        );
        assert_eq!(
            authorize(Capability::Chrome, r#"{"cmd":"toolbarContextMenu","x":12,"y":34}"#, None),
            Ok(IpcMessage::ToolbarContextMenu { button: None, bookmark: None, more: Vec::new(), x: 12.0, y: 34.0 })
        );
        // The buttons without room, in the order of the bar.
        let more = r#"{"cmd":"toolbarContextMenu","more":[{"extension":"abc"},{"button":"forward","off":true}],"x":1,"y":2}"#;
        let Ok(IpcMessage::ToolbarContextMenu { more, .. }) = authorize(Capability::Chrome, more, None) else {
            panic!("the menu of the buttons without room");
        };
        let forward = NoRoom::Button { button: "forward".to_string(), off: true };
        assert_eq!(more, [NoRoom::Extension { extension: "abc".to_string() }, forward]);
    }
}
