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
use crate::drag_look::DrawnLook;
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
    CapturePage,
    OpenStats,
    OpenPasswords,
    OpenTimeMachine,
    OpenWorkspaces,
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
    /// Launch the native uninstaller (Settings only).
    UninstallApp {
        delete_data: bool,
    },
    /// Query local statistics for a time range (`today`, `7d`, `30d`, `all`).
    GetStats {
        range: String,
    },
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
    SleepInactiveTabs,
    /// Escape in the address bar: give focus back to the page.
    FocusPage,
    /// Drag-and-drop reorder in the tab strip (index in the final order).
    MoveTab {
        id: TabId,
        index: usize,
    },
    /// A tab was dropped away from the strip, at this place in CSS pixels of the top bar: it goes to
    /// the window there, or to a new one.
    DropTab {
        id: TabId,
        x: f64,
        y: f64,
    },
    /// A dragged tab moves away from the strip. The picture of its page gets this size.
    PrepareTabDrag {
        id: TabId,
        width: u32,
        height: u32,
    },
    /// The pointer took a tab out of the strip, and is at this place in CSS pixels of the top bar. From now
    /// on Rust follows it (`platform::FOLLOWS_DRAGS`). `alone`: the only tab of its window.
    TabDragOut {
        id: TabId,
        x: f64,
        y: f64,
        alone: bool,
        look: Box<DrawnLook>,
    },
    /// The strip made room for the tab over it: its place among all tabs, or none at the end of `group`.
    /// `last`: the tab was dropped, and this is the place that counts.
    TabPlace {
        index: Option<usize>,
        group: Option<TabGroupId>,
        #[serde(default)]
        last: bool,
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
    /// Save New Tab preferences directly from the live New Tab drawer.
    SaveNewTabPrefs {
        prefs: NewTabPrefs,
    },
    /// Save local New Tab quick notes (plain text, capped).
    SaveNotes {
        text: String,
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
    /// The panel of the installed sites. To install, `site` is the address that the panel showed; else
    /// it is the id of one.
    WebApp {
        act: WebAppAct,
        site: String,
        #[serde(default)]
        name: String,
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
        duplicate_policy: DuplicatePolicy,
    },
    GetLatestImportBatch,
    UndoImportBatch {
        batch_id: String,
    },
    UpdateAdblockLists,
    OpenDefaultApps,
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
        #[serde(default)]
        is_toolbar: bool,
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
                | Self::PageTyped { .. }
                | Self::NewTabShown { .. }
                | Self::TabHover { .. }
                | Self::TabHoverEnd
                | Self::OpenSidebar { .. }
                | Self::DetectBrowsers
                | Self::VaultList
                | Self::SetTitlebarMetrics { .. }
                | Self::PrepareOverlay
                | Self::OverlayReady
                | Self::OverlaySize { .. }
                | Self::OpenPanel { panel: Panel::HoverCard, .. }
                | Self::GetState
                | Self::GetStats { .. }
                | Self::GetPowerStatus
                | Self::GetUserscripts
                | Self::GetHistory { .. }
                | Self::GetBookmarks { .. }
                | Self::GetBookmarkFolders
                | Self::GetLatestImportBatch
                | Self::GetDownloads
                | Self::GetNewTabSummary
                | Self::RestartForUpdate
                | Self::UpdateLater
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
            | Self::WebApp { .. }
            | Self::RenameBookmark { .. }
            | Self::CreateBookmarkFolder { .. }
            | Self::RenameBookmarkFolder { .. }
            | Self::DeleteBookmarkFolder { .. }
            | Self::MoveBookmarkToFolder { .. }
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
            // Neither saves nor shows anything there.
            | Self::TimeMachine { .. } => false,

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
            | Self::DropTab { .. }
            | Self::PrepareTabDrag { .. }
            | Self::TabDragOut { .. }
            | Self::TabPlace { .. }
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
            | Self::ContextMenuAction { .. }
            | Self::NewPrivateWindow
            | Self::WindowMinimize
            | Self::WindowToggleMaximize
            | Self::WindowClose
            | Self::CloseWindowNow { .. }
            | Self::WindowDrag
            | Self::SetTitlebarMetrics { .. }
            | Self::OpenPanel { .. }
            | Self::PrepareOverlay
            | Self::OverlayReady
            | Self::OverlaySize { .. }
            | Self::CloseOverlay { .. }
            | Self::Shortcut { .. }
            | Self::PageDrawn { .. }
            | Self::PageUsed { .. }
            | Self::PageTyped { .. }
            | Self::NewTabShown { .. }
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
            | Self::OpenDefaultApps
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

/// The two pictures of a dragged tab. They grow with the scale of the screen: 210 KB at 500 %.
const DRAG_LIMIT: usize = 2 * 1024 * 1024;

/// Whether the message carries a whole file.
pub fn is_import(body: &str) -> bool {
    is_one_of(body, &["importBookmarksHtml", "previewImport", "vaultImportPasswordsCsv"])
}

/// Whether the top bar gives up a tab with it (`TabDragOut`).
pub fn is_drag(body: &str) -> bool {
    is_one_of(body, &["\"tabDragOut\""])
}

/// Whether the message is one of `commands`. The command is always its first field.
fn is_one_of(body: &str, commands: &[&str]) -> bool {
    let start = &body.as_bytes()[..body.len().min(48)];
    commands.iter().any(|cmd| start.windows(cmd.len()).any(|part| part == cmd.as_bytes()))
}

/// Parse and authorise a raw message. `tab_token` is the secret of the
/// sending tab (if the sender is a tab).
pub fn authorize(cap: Capability, body: &str, tab_token: Option<&str>) -> Result<IpcMessage, Denied> {
    // Settings/Welcome may import Netscape HTML, portable config JSON, or a local wallpaper image;
    // Chrome stays bounded at 64 KB except for `setNewTabWallpaper` and the pictures of `tabDragOut`.
    let limit = match cap {
        // Quotes and line ends take two bytes each in a message.
        Capability::Settings | Capability::Passwords if is_import(body) => 2 * IMPORT_LIMIT,
        Capability::Settings | Capability::Welcome | Capability::Passwords => 4 * 1024 * 1024,
        // A block of text to copy.
        Capability::TimeMachine => 1024 * 1024,
        // The New Tab page takes pictures of up to 8 MB, a third more as text.
        Capability::Chrome if body.contains("\"setNewTabWallpaper\"") => 12 * 1024 * 1024,
        Capability::Chrome if is_drag(body) => DRAG_LIMIT,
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
            | IpcMessage::PageTyped { token }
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
    if matches!(msg, M::PageDrawn { .. } | M::PageUsed { .. } | M::PageTyped { .. } | M::LinkClicked { .. }) {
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
                | M::DropTab { .. }
                | M::PrepareTabDrag { .. }
                | M::TabDragOut { .. }
                | M::TabPlace { .. }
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
                | M::WindowMinimize
                | M::WindowToggleMaximize
                | M::WindowClose
                | M::WindowDrag
                | M::ToggleSidebar
                | M::OpenSidebar { .. }
                | M::CapturePage
                | M::SetSidebarWidth { .. }
                | M::SetTitlebarMetrics { .. }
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
                | M::SetSitePaused { .. }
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
                | M::CloseWindowNow { .. }
        ),
        Capability::Settings => matches!(
            msg,
            M::GetState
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
                | M::OpenDefaultApps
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
                | M::OpenDefaultApps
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
                M::Ready | M::GetState | M::GetStats { .. } | M::ResetStats { .. } | M::OpenPage { .. }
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
            r#"{"cmd":"webApp","act":"open","site":"x"}"#,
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
            r#"{"cmd":"webApp","act":"install","site":"https://a.test/","name":"x"}"#,
        ] {
            assert!(!authorize(Capability::Overlay, body, None).unwrap().allowed_in_private());
            assert_eq!(authorize(Capability::Settings, body, None), Err(Denied::NotAllowed));
        }
        // Pages cannot pause the blocker or reorder tabs.
        let pause = r#"{"cmd":"setSitePaused","paused":true}"#;
        assert_eq!(authorize(Capability::Settings, pause, None), Err(Denied::NotAllowed));
        assert!(authorize(Capability::Overlay, pause, None).is_ok());
        let mv = r#"{"cmd":"moveTab","id":2,"index":0}"#;
        assert!(authorize(Capability::Chrome, mv, None).is_ok());
        assert_eq!(authorize(Capability::Bookmarks, mv, None), Err(Denied::NotAllowed));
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
            r#"{"cmd":"dropTab","id":1,"x":10,"y":400}"#,
            r#"{"cmd":"prepareTabDrag","id":1,"width":298,"height":187}"#,
            r#"{"cmd":"tabDragOut","id":1,"x":10,"y":90,"alone":false,"look":{"tab":"","tabHot":[1,2],"grab":3.5}}"#,
            r#"{"cmd":"tabPlace","index":2,"group":null}"#,
            r#"{"cmd":"tabPlace","index":null,"group":7,"last":true}"#,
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
            r#"{"cmd":"saveNewTabPrefs","prefs":{}}"#,
            r#"{"cmd":"saveNotes","text":"secret"}"#,
            r#"{"cmd":"saveDraft","id":1,"field":"omnibox","text":"x"}"#,
            r#"{"cmd":"newTabShown","id":1}"#,
            r#"{"cmd":"setNewTabWallpaper","dataUrl":"data:image/png;base64,AA=="}"#,
            r#"{"cmd":"clearNewTabWallpaper"}"#,
            r#"{"cmd":"reloadWithoutProtections"}"#,
            r#"{"cmd":"previewBrowser","browserId":"chrome:Default"}"#,
            r#"{"cmd":"getLatestImportBatch"}"#,
            r#"{"cmd":"undoImportBatch","batchId":"b1"}"#,
            r#"{"cmd":"updateAdblockLists"}"#,
            r#"{"cmd":"openDefaultApps"}"#,
            r#"{"cmd":"completeOnboarding"}"#,
            r#"{"cmd":"getBookmarkFolders"}"#,
            r#"{"cmd":"createBookmarkFolder","name":"Work"}"#,
            r#"{"cmd":"renameBookmarkFolder","id":1,"name":"Home"}"#,
            r#"{"cmd":"deleteBookmarkFolder","id":1}"#,
            r#"{"cmd":"moveBookmarkToFolder","url":"https://a.com/","folderId":1}"#,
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
        for (cmd, is_action) in [("pageDrawn", false), ("pageUsed", false), ("linkClicked", true)] {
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
    fn a_dragged_tab_brings_its_pictures_on_every_screen() {
        let message = |cmd: &str, size: usize| {
            let look = format!(r#"{{"tab":"{}","tabHot":[1,2],"grab":3.5}}"#, "a".repeat(size));
            format!(r#"{{"cmd":"{cmd}","id":1,"x":10,"y":90,"alone":false,"look":{look}}}"#)
        };
        for size in [12_800, 70_000, 210_000, 1_500_000] {
            assert!(authorize(Capability::Chrome, &message("tabDragOut", size), None).is_ok(), "{size}");
        }
        let large = message("tabDragOut", DRAG_LIMIT);
        assert_eq!(authorize(Capability::Chrome, &large, None), Err(Denied::TooLarge));
        assert!(is_drag(&large), "so the strip gets its tab back");
        for cap in [Capability::Web, Capability::Settings, Capability::Overlay] {
            assert!(authorize(cap, &message("tabDragOut", 70_000), Some("t")).is_err(), "{cap:?}");
        }
        // Only the command counts, and not what a person typed.
        let typed = format!(r#"{{"cmd":"navigate","input":"{}\"tabDragOut\""}}"#, "a".repeat(70_000));
        assert_eq!(authorize(Capability::Chrome, &typed, None), Err(Denied::TooLarge));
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

        // GetStats & ResetStats are Stats ONLY; Stats cannot touch settings or vault.
        assert!(authorize(Capability::Stats, r#"{"cmd":"ready"}"#, None).is_ok());
        for stats_cmd in [r#"{"cmd":"getStats","range":"today"}"#, r#"{"cmd":"resetStats","confirm":true}"#] {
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
            Ok(IpcMessage::ToolbarContextMenu { button: Some("stats".to_string()), bookmark: None, x: 12.0, y: 34.0 })
        );
        assert_eq!(
            authorize(Capability::Chrome, r#"{"cmd":"toolbarContextMenu","x":12,"y":34}"#, None),
            Ok(IpcMessage::ToolbarContextMenu { button: None, bookmark: None, x: 12.0, y: 34.0 })
        );
    }
}
