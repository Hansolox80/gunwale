//! User preferences (`config.json`) and the saved session (`session.json`).
//!
//! Both files live in the OS-standard config directory and are written
//! atomically (temp file + fsync + rename) so a crash or power loss mid-write
//! never leaves a corrupted file behind. Unknown or missing fields fall back to
//! safe defaults, so older and newer config files load without errors.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::adblock::AdBlockConfig;
use crate::autofill::AutofillPrefs;
use crate::branding;
use crate::energy::EnergySaverConfig;
use crate::memory::{MAX_AWAKE_LIMIT, SleepAfter};
use crate::navigation::{self, SearchEngine};
use crate::platform::{EngineSwitches, LinkClick};
use crate::preload::PreloadConfig;
use crate::privacy::PrivacySettings;
use crate::tabs::TabGroupColor;
use crate::updater::UpdatePrefs;

pub const CONFIG_FILE: &str = "config.json";
pub const SESSION_FILE: &str = "session.json";
pub const STORAGE_FILE: &str = "storage.sqlite3";
pub const CONFIG_VERSION: u32 = 2;

/// Upper bound on quick links kept in the config.
pub const MAX_QUICK_LINKS: usize = 12;

pub const DEFAULT_ACCENT: &str = "#5e8bff";

/// Upper bound on sites where the Ad & Tracker Blocker is paused.
pub const MAX_PAUSED_SITES: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum CornerStyle {
    Sharp,
    #[default]
    Balanced,
    Rounded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum LayoutMode {
    #[default]
    Standard,
    Compact,
    SidebarLeft,
    SidebarRight,
}

impl LayoutMode {
    pub fn is_sidebar(self) -> bool {
        matches!(self, Self::SidebarLeft | Self::SidebarRight)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    #[default]
    DefaultDark,
    OledBlack,
    Graphite,
    Midnight,
    NordDark,
    CleanLight,
    CatppuccinMocha,
    TokyoNight,
    RosePine,
    WarmCharcoal,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum BorderIntensity {
    None,
    #[default]
    Subtle,
    Crisp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CustomTheme {
    pub base_color: String,
    pub surface_color: String,
    pub accent_color: String,
    pub border_intensity: BorderIntensity,
}

impl Default for CustomTheme {
    fn default() -> Self {
        Self {
            base_color: "#0f1117".to_string(),
            surface_color: "#181c26".to_string(),
            accent_color: DEFAULT_ACCENT.to_string(),
            border_intensity: BorderIntensity::Subtle,
        }
    }
}

pub fn parse_hex_rgb(s: &str) -> Option<(u8, u8, u8)> {
    if !is_hex_color(s) {
        return None;
    }
    let r = u8::from_str_radix(&s[1..3], 16).ok()?;
    let g = u8::from_str_radix(&s[3..5], 16).ok()?;
    let b = u8::from_str_radix(&s[5..7], 16).ok()?;
    Some((r, g, b))
}

fn is_rgb_dark((r, g, b): (u8, u8, u8)) -> bool {
    // Perceived luminance (Rec. 601).
    let lum = 0.299 * r as f64 + 0.587 * g as f64 + 0.114 * b as f64;
    lum < 140.0
}

impl Theme {
    pub const ALL: [Theme; 11] = [
        Self::DefaultDark,
        Self::OledBlack,
        Self::Graphite,
        Self::Midnight,
        Self::NordDark,
        Self::CleanLight,
        Self::CatppuccinMocha,
        Self::TokyoNight,
        Self::RosePine,
        Self::WarmCharcoal,
        Self::Custom,
    ];

    pub fn is_dark(self) -> bool {
        !matches!(self, Self::CleanLight)
    }

    pub fn is_dark_with_custom(self, custom: &CustomTheme) -> bool {
        match self {
            Self::Custom => parse_hex_rgb(&custom.base_color).is_none_or(is_rgb_dark),
            other => other.is_dark(),
        }
    }

    /// Native window chrome colors `(bg_rgb, text_rgb, dark_mode)` matching `ui/shared/tokens.css`.
    pub fn window_colors(self, private: bool) -> ((u8, u8, u8), (u8, u8, u8), bool) {
        self.window_colors_with_custom(private, &CustomTheme::default())
    }

    pub fn window_colors_with_custom(
        self,
        private: bool,
        custom: &CustomTheme,
    ) -> ((u8, u8, u8), (u8, u8, u8), bool) {
        if private {
            return if self.is_dark_with_custom(custom) {
                ((0x13, 0x11, 0x1c), (0xee, 0xf1, 0xf6), true)
            } else {
                ((0xef, 0xec, 0xf8), (0x14, 0x17, 0x1f), false)
            };
        }
        match self {
            Self::DefaultDark => ((0x0e, 0x11, 0x16), (0xee, 0xf1, 0xf6), true),
            Self::OledBlack => ((0x00, 0x00, 0x00), (0xf2, 0xf4, 0xf8), true),
            Self::Graphite => ((0x16, 0x17, 0x19), (0xf0, 0xf1, 0xf3), true),
            Self::Midnight => ((0x0a, 0x0f, 0x1a), (0xed, 0xf2, 0xfc), true),
            Self::NordDark => ((0x24, 0x29, 0x33), (0xec, 0xef, 0xf4), true),
            Self::CleanLight => ((0xf1, 0xf3, 0xf6), (0x14, 0x17, 0x1f), false),
            Self::CatppuccinMocha => ((0x18, 0x18, 0x25), (0xcd, 0xd6, 0xf4), true),
            Self::TokyoNight => ((0x16, 0x16, 0x1e), (0xc0, 0xca, 0xf5), true),
            Self::RosePine => ((0x19, 0x17, 0x24), (0xe0, 0xde, 0xf4), true),
            Self::WarmCharcoal => ((0x17, 0x15, 0x14), (0xf0, 0xea, 0xe2), true),
            Self::Custom => {
                let bg = parse_hex_rgb(&custom.base_color).unwrap_or((0x0f, 0x11, 0x17));
                let dark = is_rgb_dark(bg);
                let text = if dark { (0xee, 0xf1, 0xf6) } else { (0x14, 0x17, 0x1f) };
                (bg, text, dark)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TabStyle {
    #[default]
    Pills,
    Attached,
    Underline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TabWidth {
    #[default]
    Dynamic,
    Compact,
    Wide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum CloseButtonMode {
    #[default]
    Always,
    Hover,
    Active,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum OmniboxStyle {
    #[default]
    Full,
    Centered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum OmniboxAlign {
    #[default]
    Left,
    Center,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum BookmarksBarMode {
    Always,
    #[default]
    NewTab,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum ColorMode {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TabOverflow {
    #[default]
    Shrink,
    Scroll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum WebFontSize {
    VerySmall,
    Small,
    #[default]
    Medium,
    Large,
    VeryLarge,
}

impl WebFontSize {
    pub fn px(self) -> u32 {
        match self {
            Self::VerySmall => 12,
            Self::Small => 14,
            Self::Medium => 16,
            Self::Large => 18,
            Self::VeryLarge => 20,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WebFonts {
    pub standard: String,
    pub serif: String,
    pub sans: String,
    pub mono: String,
    pub min_size: u32,
}

impl WebFonts {
    pub fn is_customized(&self, size: WebFontSize) -> bool {
        size != WebFontSize::Medium
            || !self.standard.is_empty()
            || !self.serif.is_empty()
            || !self.sans.is_empty()
            || !self.mono.is_empty()
            || self.min_size > 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HoverCardPrefs {
    pub enabled: bool,
    pub show_memory: bool,
    pub show_preview: bool,
}

impl Default for HoverCardPrefs {
    fn default() -> Self {
        Self { enabled: true, show_memory: true, show_preview: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum UiFont {
    #[default]
    System,
    Sans,
    Geometric,
    Mono,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum MotionLevel {
    #[default]
    Smooth,
    Snappy,
    Reduced,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ToolbarButtons {
    pub back_forward: bool,
    pub reload: bool,
    pub home: bool,
    pub tab_search: bool,
    pub private_window: bool,
    pub shield: bool,
    pub star: bool,
    pub downloads: bool,
    pub sleep_indicator: bool,
    pub energy_indicator: bool,
    pub stats: bool,
    pub order: Vec<String>,
}

impl Default for ToolbarButtons {
    fn default() -> Self {
        Self {
            back_forward: true,
            reload: true,
            home: false,
            tab_search: true,
            private_window: true,
            shield: true,
            star: true,
            downloads: true,
            sleep_indicator: true,
            energy_indicator: true,
            stats: true,
            order: default_toolbar_order(),
        }
    }
}

pub fn default_toolbar_order() -> Vec<String> {
    [
        "backForward",
        "reload",
        "home",
        "tabSearch",
        "downloads",
        "privateWindow",
        "stats",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Appearance {
    pub theme: Theme,
    pub color_mode: ColorMode,
    pub custom_theme: CustomTheme,
    pub accent_color: String,
    pub corner_style: CornerStyle,
    pub border_intensity: BorderIntensity,
    pub layout: LayoutMode,
    /// The layout to go back to when the shortcut that showed the sidebar hides it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout_before_sidebar: Option<LayoutMode>,
    pub density: Density,
    pub sidebar_width: u32,
    pub sidebar_collapsed: bool,
    pub hover_expand_sidebar: bool,
    pub tab_style: TabStyle,
    pub tab_width: TabWidth,
    pub tab_overflow: TabOverflow,
    pub close_button_mode: CloseButtonMode,
    pub show_tab_groups_in_bookmarks: bool,
    pub auto_pin_tab_groups: bool,
    pub hover_card: HoverCardPrefs,
    pub allow_drag_split: bool,
    pub omnibox_style: OmniboxStyle,
    pub omnibox_align: OmniboxAlign,
    pub show_full_url: bool,
    pub toolbar_buttons: ToolbarButtons,
    pub bookmarks_bar_mode: BookmarksBarMode,
    pub ui_font: UiFont,
    /// Percentage: 90, 95, 100, 105, 110.
    pub ui_scale: u32,
    pub motion: MotionLevel,
    pub web_font_size: WebFontSize,
    pub web_fonts: WebFonts,
    /// Legacy fields kept in sync with `toolbar_buttons` & `bookmarks_bar_mode`.
    pub show_home_button: bool,
    pub show_memory_indicator: bool,
    pub show_bookmarks_bar: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            color_mode: ColorMode::default(),
            custom_theme: CustomTheme::default(),
            accent_color: DEFAULT_ACCENT.to_string(),
            corner_style: CornerStyle::default(),
            border_intensity: BorderIntensity::default(),
            layout: LayoutMode::default(),
            density: Density::default(),
            sidebar_width: 224,
            sidebar_collapsed: false,
            layout_before_sidebar: None,
            hover_expand_sidebar: false,
            tab_style: TabStyle::default(),
            tab_width: TabWidth::default(),
            tab_overflow: TabOverflow::default(),
            close_button_mode: CloseButtonMode::default(),
            show_tab_groups_in_bookmarks: true,
            auto_pin_tab_groups: false,
            hover_card: HoverCardPrefs::default(),
            allow_drag_split: true,
            omnibox_style: OmniboxStyle::default(),
            omnibox_align: OmniboxAlign::default(),
            show_full_url: false,
            toolbar_buttons: ToolbarButtons::default(),
            bookmarks_bar_mode: BookmarksBarMode::NewTab,
            ui_font: UiFont::default(),
            ui_scale: 100,
            motion: MotionLevel::default(),
            web_font_size: WebFontSize::default(),
            web_fonts: WebFonts::default(),
            show_home_button: false,
            show_memory_indicator: true,
            show_bookmarks_bar: false,
        }
    }
}

impl Appearance {
    /// Resolve the active theme taking `color_mode` (`Dark` / `Light` / `System`)
    /// into account without overwriting the user's chosen dark preset.
    pub fn resolved_theme(&self, system_dark: bool) -> Theme {
        match self.color_mode {
            ColorMode::Light => Theme::CleanLight,
            ColorMode::System if !system_dark => Theme::CleanLight,
            ColorMode::System if self.theme == Theme::CleanLight => Theme::DefaultDark,
            ColorMode::Dark if self.theme == Theme::CleanLight => Theme::DefaultDark,
            _ => self.theme,
        }
    }
    pub fn bookmarks_bar_visible(&self, on_new_tab: bool) -> bool {
        match self.bookmarks_bar_mode {
            BookmarksBarMode::Always => true,
            BookmarksBarMode::NewTab => on_new_tab,
            BookmarksBarMode::Never => false,
        }
    }

    /// Height in logical pixels of the top bar for the current layout,
    /// including the optional bookmarks bar. The chrome UI's CSS uses the
    /// exact same numbers (`ui/chrome/styles.css`).
    pub fn chrome_height(&self) -> u32 {
        self.chrome_height_for(false)
    }

    pub fn chrome_height_for(&self, on_new_tab: bool) -> u32 {
        let bar = match (self.layout, self.density) {
            (LayoutMode::Standard, Density::Comfortable) => 82,
            (LayoutMode::Standard, Density::Compact) => 70,
            (LayoutMode::Compact | LayoutMode::SidebarLeft | LayoutMode::SidebarRight, Density::Comfortable) => 44,
            (LayoutMode::Compact | LayoutMode::SidebarLeft | LayoutMode::SidebarRight, Density::Compact) => 38,
        };
        bar + if self.bookmarks_bar_visible(on_new_tab) { self.bookmarks_bar_height() } else { 0 }
    }

    /// What `Ctrl+B` does: show the tabs in a sidebar and go back to the layout
    /// before it. A sidebar chosen in the settings only collapses and expands.
    pub fn toggle_sidebar(&mut self) {
        if !self.layout.is_sidebar() {
            self.layout_before_sidebar = Some(self.layout);
            self.layout = LayoutMode::SidebarLeft;
            self.sidebar_collapsed = false;
        } else if let Some(previous) = self.layout_before_sidebar.take() {
            self.layout = previous;
        } else {
            self.sidebar_collapsed = !self.sidebar_collapsed;
        }
    }

    /// Logical width reserved by the vertical tab sidebar (0 when using horizontal tabs).
    pub fn sidebar_width_px(&self) -> u32 {
        if !self.layout.is_sidebar() {
            0
        } else if self.sidebar_collapsed {
            48
        } else {
            self.sidebar_width.clamp(160, 360)
        }
    }

    pub fn bookmarks_bar_height(&self) -> u32 {
        match self.density {
            Density::Comfortable => 30,
            Density::Compact => 26,
        }
    }

    pub fn dark_theme(&self) -> bool {
        self.theme.is_dark_with_custom(&self.custom_theme)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum NtpBackgroundMode {
    #[default]
    Solid,
    Gradient,
    Image,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum NtpLinkShape {
    #[default]
    Rounded,
    Square,
    Circle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NewTabPrefs {
    pub background_mode: NtpBackgroundMode,
    /// Ambient gradient preset index (0..=3).
    pub gradient_preset: u8,
    /// True when a custom wallpaper image file exists in `data_dir`.
    pub has_wallpaper: bool,
    /// Wallpaper dim overlay percentage (0..=85).
    pub image_dim: u8,
    pub show_clock: bool,
    pub clock_24h: bool,
    pub show_greeting: bool,
    pub greeting_text: String,
    pub show_search: bool,
    /// 4, 6 or 8 columns.
    pub links_columns: u8,
    pub links_shape: NtpLinkShape,
    pub show_notes: bool,
    /// Hide the hover-reveal customize button in the bottom-right corner of New Tab.
    pub hide_customize_trigger: bool,
}

impl Default for NewTabPrefs {
    fn default() -> Self {
        Self {
            background_mode: NtpBackgroundMode::Solid,
            gradient_preset: 0,
            has_wallpaper: false,
            image_dim: 45,
            show_clock: false,
            clock_24h: true,
            show_greeting: false,
            greeting_text: String::new(),
            show_search: true,
            links_columns: 4,
            links_shape: NtpLinkShape::Rounded,
            show_notes: false,
            hide_customize_trigger: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum NewTabPlacement {
    Next,
    #[default]
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum TabDoubleClick {
    #[default]
    None,
    Close,
    Pin,
    Duplicate,
    Sleep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum StartupBehavior {
    #[default]
    Restore,
    NewTab,
    Pages,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Performance {
    pub memory_saver: bool,
    pub sleep_after: SleepAfter,
    pub keep_pinned_awake: bool,
    /// Sleep sooner while the computer is short of memory.
    pub sleep_when_low: bool,
    /// Most tabs awake at the same time. 0: no limit.
    pub awake_limit: u32,
    /// The tabs of a site share one process. Read when the engine starts.
    pub share_sites: bool,
    pub hardware_acceleration: bool,
    /// Windows: keep videos visible in recordings and shared screens.
    pub capture_videos: bool,
    pub restore_tabs: bool,
    pub energy_saver: EnergySaverConfig,
    pub preload: PreloadConfig,
}

impl Default for Performance {
    fn default() -> Self {
        Self {
            memory_saver: true,
            sleep_after: SleepAfter::default(),
            keep_pinned_awake: true,
            sleep_when_low: true,
            awake_limit: 0,
            share_sites: false,
            hardware_acceleration: true,
            capture_videos: true,
            restore_tabs: true,
            energy_saver: EnergySaverConfig::default(),
            preload: PreloadConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Search {
    pub engine: SearchEngine,
    /// Template for `SearchEngine::Custom`, e.g. `https://example.com/?q=%s`.
    pub custom_url: String,
}

/// Privacy preferences (expanded in Phase 3, fully backward-compatible with Phase 2 JSON).
pub type Privacy = PrivacySettings;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum DownloadAccelConnections {
    #[default]
    Auto,
    Four,
    Eight,
    Sixteen,
}

impl DownloadAccelConnections {
    /// Resolve the number of parallel connections for a file of `total_bytes`.
    pub fn resolve(self, total_bytes: u64) -> usize {
        match self {
            Self::Auto => {
                if total_bytes >= 25 * 1024 * 1024 {
                    8
                } else {
                    4
                }
            }
            Self::Four => 4,
            Self::Eight => 8,
            Self::Sixteen => 16,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Downloads {
    /// Absolute folder for downloads. Empty = the system Downloads folder.
    pub folder: String,
    /// Ask where to save each file before starting a download (off by default).
    pub ask_before_download: bool,
    /// Open the downloads panel briefly when a download completes.
    pub show_panel_on_complete: bool,
    /// Enable multi-part parallel HTTP Range downloads for large files (on by default).
    pub accelerated: bool,
    /// Parallel segment count policy for accelerated downloads.
    pub accel_connections: DownloadAccelConnections,
}

impl Default for Downloads {
    fn default() -> Self {
        Self {
            folder: String::new(),
            ask_before_download: false,
            show_panel_on_complete: true,
            accelerated: true,
            accel_connections: DownloadAccelConnections::Auto,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TabsPrefs {
    /// When closing the last tab: close the window (true) or open a fresh New Tab (false).
    pub close_window_with_last_tab: bool,
    pub placement: NewTabPlacement,
    /// Go at once to a tab that the person opens from a link: middle button, Ctrl+click, page menu.
    pub focus_new_tab: bool,
    /// A tab that a site opens by itself, or for an ordinary click, stays behind.
    pub site_tabs_behind: bool,
    /// The address of the link under the pointer, in a corner of the page.
    pub link_preview: bool,
    pub confirm_close_multiple: bool,
    pub double_click: TabDoubleClick,
    /// Switch between the two most recently used tabs with Ctrl+Tab.
    pub mru_ctrl_tab: bool,
}

impl Default for TabsPrefs {
    fn default() -> Self {
        Self {
            close_window_with_last_tab: false,
            placement: NewTabPlacement::End,
            focus_new_tab: false,
            site_tabs_behind: false,
            link_preview: true,
            confirm_close_multiple: false,
            double_click: TabDoubleClick::None,
            mru_ctrl_tab: false,
        }
    }
}

impl TabsPrefs {
    /// Whether the tab of a link stays behind the one on screen. `click` is how the person clicked
    /// to get it in a tab of its own; without one the site chose the tab.
    pub fn opens_behind(&self, click: Option<LinkClick>) -> bool {
        match click {
            Some(click) => self.focus_new_tab == click.shift,
            None => self.site_tabs_behind,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickLink {
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Config {
    pub version: u32,
    pub language: String,
    pub home_page: String,
    pub onboarding_completed: bool,
    pub startup_behavior: StartupBehavior,
    pub startup_pages: Vec<String>,
    /// Launch browser automatically when signing in to the OS (off by default).
    pub start_with_os: bool,
    /// Default web page zoom percentage (50..=200).
    pub default_zoom: u32,
    pub appearance: Appearance,
    pub new_tab: NewTabPrefs,
    pub performance: Performance,
    pub search: Search,
    pub privacy: Privacy,
    pub adblock: AdBlockConfig,
    pub autofill: AutofillPrefs,
    pub tabs: TabsPrefs,
    pub downloads: Downloads,
    pub updates: UpdatePrefs,
    pub quick_links: Vec<QuickLink>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            language: "en".to_string(),
            home_page: branding::internal_url("newtab"),
            onboarding_completed: false,
            startup_behavior: StartupBehavior::Restore,
            startup_pages: Vec::new(),
            start_with_os: false,
            default_zoom: 100,
            appearance: Appearance::default(),
            new_tab: NewTabPrefs::default(),
            performance: Performance::default(),
            search: Search::default(),
            privacy: Privacy::default(),
            adblock: AdBlockConfig::default(),
            autofill: AutofillPrefs::default(),
            tabs: TabsPrefs::default(),
            downloads: Downloads::default(),
            updates: UpdatePrefs::default(),
            quick_links: default_quick_links(),
        }
    }
}

fn default_quick_links() -> Vec<QuickLink> {
    [
        ("Wikipedia", "https://www.wikipedia.org/"),
        ("GitHub", "https://github.com/"),
        ("YouTube", "https://www.youtube.com/"),
        ("Hacker News", "https://news.ycombinator.com/"),
    ]
    .into_iter()
    .map(|(t, u)| QuickLink { title: t.to_string(), url: u.to_string() })
    .collect()
}

/// `#rrggbb` (case-insensitive).
pub fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

impl Config {
    /// What the engine has to know when it starts. SmartScreen and the videos in recordings exist
    /// only on Windows.
    pub fn engine_switches(&self) -> EngineSwitches {
        EngineSwitches {
            hardware_acceleration: self.performance.hardware_acceleration,
            smart_screen: self.privacy.smart_screen,
            capture_videos: self.performance.capture_videos,
            share_sites: self.performance.share_sites,
        }
    }

    /// Repair values that came from disk or from the settings page so the rest
    /// of the app can trust them.
    pub fn sanitize(&mut self) {
        self.version = CONFIG_VERSION;
        self.updates.sanitize(branding::APP_VERSION);
        self.performance.awake_limit = self.performance.awake_limit.min(MAX_AWAKE_LIMIT);
        if !is_hex_color(&self.appearance.accent_color) {
            self.appearance.accent_color = DEFAULT_ACCENT.to_string();
        }
        self.appearance.accent_color.make_ascii_lowercase();
        if !is_hex_color(&self.appearance.custom_theme.base_color) {
            self.appearance.custom_theme.base_color = CustomTheme::default().base_color;
        }
        if !is_hex_color(&self.appearance.custom_theme.surface_color) {
            self.appearance.custom_theme.surface_color = CustomTheme::default().surface_color;
        }
        if !is_hex_color(&self.appearance.custom_theme.accent_color) {
            self.appearance.custom_theme.accent_color = DEFAULT_ACCENT.to_string();
        }
        self.appearance.custom_theme.base_color.make_ascii_lowercase();
        self.appearance.custom_theme.surface_color.make_ascii_lowercase();
        self.appearance.custom_theme.accent_color.make_ascii_lowercase();
        self.appearance.sidebar_width = self.appearance.sidebar_width.clamp(160, 360);
        if !self.appearance.layout.is_sidebar() {
            self.appearance.layout_before_sidebar = None;
        }
        self.appearance.ui_scale = match self.appearance.ui_scale {
            0..=92 => 90,
            93..=97 => 95,
            98..=102 => 100,
            103..=107 => 105,
            _ => 110,
        };
        // Keep legacy booleans & new modular fields aligned.
        self.appearance.show_home_button = self.appearance.toolbar_buttons.home;
        self.appearance.show_memory_indicator = self.appearance.toolbar_buttons.sleep_indicator;
        self.appearance.show_bookmarks_bar = self.appearance.bookmarks_bar_mode == BookmarksBarMode::Always;
        // Keep legacy privacy.ad_blocker and adblock.enabled synchronized.
        self.privacy.ad_blocker = self.adblock.enabled;
        // New Tab prefs bounds.
        self.new_tab.gradient_preset = self.new_tab.gradient_preset.min(3);
        self.new_tab.image_dim = self.new_tab.image_dim.min(85);
        self.new_tab.greeting_text = self.new_tab.greeting_text.trim().chars().take(60).collect();
        self.new_tab.links_columns = match self.new_tab.links_columns {
            0..=5 => 4,
            6..=7 => 6,
            _ => 8,
        };
        self.default_zoom = self.default_zoom.clamp(50, 200);
        self.appearance.web_fonts.min_size = self.appearance.web_fonts.min_size.min(24);
        if self.appearance.toolbar_buttons.order.is_empty() {
            self.appearance.toolbar_buttons.order = default_toolbar_order();
        }
        // Its button never opened anything, and is gone since 1.0.0-beta.4.
        self.appearance.toolbar_buttons.order.retain(|name| name != "sidePanel");
        self.autofill.sanitize();
        self.startup_pages = crate::startup::sanitize_startup_pages(&self.startup_pages);
        if self.startup_behavior == StartupBehavior::Pages && self.startup_pages.is_empty() {
            self.startup_behavior = StartupBehavior::NewTab;
        }
        if self.adblock.custom_rules.len() > crate::adblock::MAX_CUSTOM_RULES_BYTES {
            let mut end = crate::adblock::MAX_CUSTOM_RULES_BYTES;
            while !self.adblock.custom_rules.is_char_boundary(end) {
                end -= 1;
            }
            self.adblock.custom_rules.truncate(end);
        }
        self.language = crate::i18n::normalize_language(&self.language).to_string();
        if navigation::normalize_url(&self.home_page).is_none() {
            self.home_page = branding::internal_url("newtab");
        }
        self.search.custom_url = self.search.custom_url.trim().to_string();
        if self.search.engine == SearchEngine::Custom && !navigation::is_valid_custom_template(&self.search.custom_url)
        {
            self.search.engine = SearchEngine::default();
        }
        self.quick_links = sanitize_quick_links(std::mem::take(&mut self.quick_links));
        self.privacy.sanitize();
        self.downloads.folder = self.downloads.folder.trim().to_string();
        if !self.downloads.folder.is_empty() && !Path::new(&self.downloads.folder).is_absolute() {
            self.downloads.folder.clear();
        }
    }
}

/// Lowercase, deduplicate and validate host names; caps the list.
pub fn sanitize_hosts(hosts: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for h in hosts {
        let h = h.trim().trim_end_matches('.').to_ascii_lowercase();
        let valid = !h.is_empty()
            && h.len() <= 253
            && h.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'));
        if valid && !out.contains(&h) {
            out.push(h);
        }
        if out.len() >= MAX_PAUSED_SITES {
            break;
        }
    }
    out
}

/// Normalise URLs, drop invalid entries and cap the list.
pub fn sanitize_quick_links(links: Vec<QuickLink>) -> Vec<QuickLink> {
    links
        .into_iter()
        .filter_map(|l| {
            let url = navigation::normalize_url(&l.url)?;
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return None;
            }
            let title: String = l.title.trim().chars().take(40).collect();
            let title = if title.is_empty() { navigation::host_of(&url).unwrap_or_else(|| url.clone()) } else { title };
            Some(QuickLink { title, url })
        })
        .take(MAX_QUICK_LINKS)
        .collect()
}

/// A value of `session.json` that can't be read counts as not there. Another version wrote it, or
/// the file is damaged: the tabs must not go with it.
fn known<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(from: D) -> Result<T, D::Error> {
    Ok(T::deserialize(Value::deserialize(from)?).unwrap_or_default())
}

/// The same for each value of a list, which keeps its length: others name their place in it.
fn each_known<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(from: D) -> Result<Vec<T>, D::Error> {
    let list: Vec<Value> = known(from)?;
    Ok(list.iter().map(|value| T::deserialize(value).unwrap_or_default()).collect())
}

/// A tab as stored in `session.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SessionTab {
    pub url: String,
    #[serde(deserialize_with = "known")]
    pub title: String,
    #[serde(deserialize_with = "known")]
    pub pinned: bool,
    /// Scroll position of a sleeping tab, restored when it wakes up.
    #[serde(deserialize_with = "known", skip_serializing_if = "Option::is_none")]
    pub scroll: Option<[f64; 2]>,
    /// Position in [`Session::groups`].
    #[serde(deserialize_with = "known", skip_serializing_if = "Option::is_none")]
    pub group: Option<usize>,
    /// Typed in the address bar and not sent. Only written while the browser restarts.
    #[serde(deserialize_with = "known", skip_serializing_if = "Option::is_none")]
    pub omnibox_draft: Option<String>,
    /// The same for the New Tab search.
    #[serde(deserialize_with = "known", skip_serializing_if = "Option::is_none")]
    pub search_draft: Option<String>,
}

/// A tab group as it comes back after a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct SessionGroup {
    #[serde(deserialize_with = "known")]
    pub name: String,
    #[serde(deserialize_with = "known")]
    pub color: TabGroupColor,
    #[serde(deserialize_with = "known")]
    pub collapsed: bool,
    #[serde(deserialize_with = "known")]
    pub pinned_to_bookmarks: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Session {
    #[serde(deserialize_with = "each_known")]
    pub tabs: Vec<SessionTab>,
    #[serde(deserialize_with = "known")]
    pub active_index: usize,
    #[serde(deserialize_with = "each_known", skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<SessionGroup>,
    /// The browser closed to install an update: the next start opens these tabs, even when the
    /// person starts with other pages.
    #[serde(deserialize_with = "known", skip_serializing_if = "std::ops::Not::not")]
    pub restart: bool,
    /// The window filled the screen when the browser closed for that update.
    #[serde(deserialize_with = "known", skip_serializing_if = "std::ops::Not::not")]
    pub maximized: bool,
}

/// Resolved on-disk locations.
#[derive(Debug, Clone)]
pub struct Paths {
    pub config_dir: PathBuf,
    /// Web engine profile (cookies, cache, storage) shared by every tab.
    pub web_data_dir: PathBuf,
    /// Browser data: history/bookmarks database, compiled content filters.
    pub data_dir: PathBuf,
}

impl Paths {
    /// Environment variable that moves ALL browser data (config, session, web
    /// profile, database) into one folder. Meant for benchmarks and tests that
    /// need a clean profile; the OS folder APIs ignore `APPDATA`/`HOME` tricks
    /// on Windows, so an explicit switch is needed.
    pub const PROFILE_DIR_ENV: &'static str = "MB_PROFILE_DIR";

    pub fn resolve() -> Option<Self> {
        match std::env::var_os(Self::PROFILE_DIR_ENV) {
            Some(dir) if !dir.is_empty() => Some(Self::under(std::path::Path::new(&dir))),
            _ => Self::resolve_os(),
        }
    }

    /// All locations inside one root folder.
    pub fn under(root: &std::path::Path) -> Self {
        Self {
            config_dir: root.join("config"),
            web_data_dir: root.join("data").join("web-data"),
            data_dir: root.join("data"),
        }
    }

    fn resolve_os() -> Option<Self> {
        // Windows would keep only the new files of a packaged program apart from `AppData`: next to
        // the profile of a copy from GitHub, the database and its journal would end in two folders.
        #[cfg(all(target_os = "windows", feature = "store"))]
        if let Some(dir) = crate::platform::package::local_state() {
            return Some(Self::under(&dir));
        }
        let dirs =
            directories::ProjectDirs::from(branding::QUALIFIER, branding::ORGANIZATION, branding::CONFIG_DIR_NAME)?;
        let config_dir = dirs.config_dir().to_path_buf();
        let data_dir = dirs.data_local_dir().to_path_buf();

        // One-time lightweight migration from the former provisional product folder.
        if let Some(legacy) =
            directories::ProjectDirs::from(branding::QUALIFIER, "mBrowser Project", "mBrowser")
        {
            maybe_migrate_legacy_dir(&config_dir, legacy.config_dir());
            maybe_migrate_legacy_dir(&data_dir, legacy.data_local_dir());
        }

        Some(Self {
            web_data_dir: data_dir.join("web-data"),
            config_dir,
            data_dir,
        })
    }

    pub fn storage_file(&self) -> PathBuf {
        self.data_dir.join(STORAGE_FILE)
    }

    pub fn filters_dir(&self) -> PathBuf {
        self.data_dir.join("content-filters")
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join(CONFIG_FILE)
    }

    pub fn session_file(&self) -> PathBuf {
        self.config_dir.join(SESSION_FILE)
    }

    pub fn userscripts_file(&self) -> PathBuf {
        self.config_dir.join(crate::userscripts::USERSCRIPTS_FILE)
    }

    pub fn notes_file(&self) -> PathBuf {
        self.config_dir.join("notes.txt")
    }

    pub fn wallpaper_file(&self) -> PathBuf {
        self.data_dir.join("ntp-wallpaper")
    }

    pub fn adblock_cache_file(&self) -> PathBuf {
        self.filters_dir().join("engine.bin")
    }

    pub fn adblock_override_file(&self) -> PathBuf {
        self.filters_dir().join("override.txt")
    }
}

/// Atomically move a legacy profile directory to the new location on first launch
/// if the new directory does not exist yet. Instant on the same filesystem and
/// never blocks or crashes startup if the move cannot complete.
fn maybe_migrate_legacy_dir(new_dir: &Path, old_dir: &Path) {
    if new_dir.exists() || !old_dir.exists() {
        return;
    }
    if let Some(parent) = new_dir.parent()
        && let Err(e) = fs::create_dir_all(parent)
    {
        tracing::warn!("could not create parent dir {} for profile migration: {e}", parent.display());
        return;
    }
    match fs::rename(old_dir, new_dir) {
        Ok(()) => tracing::info!("migrated legacy profile {} -> {}", old_dir.display(), new_dir.display()),
        Err(e) => {
            tracing::warn!("could not migrate legacy profile {} -> {}: {e}", old_dir.display(), new_dir.display());
        }
    }
}

/// Write `bytes` to a file of the profile atomically. Only the owner may read it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    crate::owner_only::create_dir(dir)?;
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("data");
    let tmp = dir.join(format!(".{file_name}.tmp-{}", std::process::id()));
    {
        let mut f = crate::owner_only::create_file(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if let Err(e) = patiently(|| fs::rename(&tmp, path)) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

pub fn save_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    write_atomic(path, &bytes)
}

/// Load JSON or fall back to defaults. A corrupt file is moved aside (never
/// silently overwritten) so the user's data can still be recovered by hand.
pub fn load_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    let text = match patiently(|| fs::read_to_string(path)) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            tracing::warn!("could not read {}: {e}", path.display());
            return T::default();
        }
    };
    let text = text.trim_start_matches('\u{feff}');
    match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            let backup = path.with_extension("json.corrupt");
            tracing::warn!("{} is invalid ({e}); moving it to {}", path.display(), backup.display());
            let _ = fs::rename(path, &backup);
            T::default()
        }
    }
}

pub fn load_config(path: &Path) -> Config {
    let json: Value = load_json_or_default(path);
    if json.is_null() {
        let mut config = Config::default();
        config.sanitize();
        return config;
    }
    read_config(json)
}

/// Settings saved by this version or another one, ready to use.
pub fn read_config(mut json: Value) -> Config {
    migrate(&mut json);
    let mut config = Config::deserialize(&json).unwrap_or_else(|e| {
        tracing::warn!("a setting can't be read ({e}); the others stay");
        keep_what_is_known(&json)
    });
    config.sanitize();
    config
}

/// Bring settings of an older version to the form of this one.
fn migrate(json: &mut Value) {
    let version = json.get("version").and_then(Value::as_u64).unwrap_or(1);
    let Some(tabs) = json.get_mut("tabs").and_then(Value::as_object_mut) else { return };
    // One switch was for every new tab until 1.0-b7.1. Now it is for the links that a person opens in
    // a tab, off for everyone at first, and the tabs that sites open have their own.
    if version < 2
        && let Some(focus) = tabs.remove("focusNewTab").and_then(|v| v.as_bool())
    {
        tabs.insert("siteTabsBehind".into(), Value::Bool(!focus));
    }
}

/// The settings one by one: a value from a newer version, such as a theme that this one doesn't
/// have, must not cost all the others.
fn keep_what_is_known(json: &Value) -> Config {
    let mut known = serde_json::to_value(Config::default()).unwrap_or_default();
    let mut left = vec![(String::new(), json)];
    while let Some((place, value)) = left.pop() {
        let Some(slot) = known.pointer_mut(&place) else { continue };
        if let (Some(names), Some(fields)) = (slot.as_object().filter(|o| !o.is_empty()), value.as_object()) {
            let inside = fields.iter().filter(|(name, _)| names.contains_key(*name));
            left.extend(inside.map(|(name, value)| (format!("{place}/{name}"), value)));
            continue;
        }
        let before = std::mem::replace(slot, value.clone());
        if Config::deserialize(&known).is_ok() {
            continue;
        }
        // Of a list, the entries that can be read.
        if let Some(slot) = known.pointer_mut(&place) {
            *slot = before;
        }
        for entry in value.as_array().into_iter().flatten() {
            let Some(list) = known.pointer_mut(&place).and_then(Value::as_array_mut) else { break };
            list.push(entry.clone());
            if Config::deserialize(&known).is_err()
                && let Some(list) = known.pointer_mut(&place).and_then(Value::as_array_mut)
            {
                list.pop();
            }
        }
    }
    Config::deserialize(&known).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_sidebar_shortcut_always_does_something_and_can_be_undone() {
        let mut c = Config::default();
        c.appearance.layout = LayoutMode::Compact;
        c.appearance.sidebar_collapsed = true;
        c.appearance.toggle_sidebar();
        assert_eq!(c.appearance.sidebar_width_px(), c.appearance.sidebar_width);

        // It survives a restart, and a second press goes back.
        let mut c: Config = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        c.sanitize();
        c.appearance.toggle_sidebar();
        assert_eq!(c.appearance.layout, LayoutMode::Compact);

        // A sidebar chosen in the settings stays, collapsed or expanded.
        c.appearance.layout = LayoutMode::SidebarRight;
        c.appearance.sidebar_collapsed = false;
        c.appearance.toggle_sidebar();
        assert_eq!((c.appearance.layout, c.appearance.sidebar_collapsed), (LayoutMode::SidebarRight, true));
    }

    #[test]
    fn profile_dir_keeps_everything_under_one_root() {
        let root = std::path::Path::new("/tmp/mb-profile");
        let p = super::Paths::under(root);
        for path in [&p.config_dir, &p.web_data_dir, &p.data_dir, &p.storage_file(), &p.session_file()] {
            assert!(path.starts_with(root), "{path:?} escapes the profile root");
        }
    }

    use super::*;

    #[test]
    fn defaults_are_safe() {
        let c = Config::default();
        assert_eq!(c.appearance.accent_color, "#5e8bff");
        assert!(c.performance.memory_saver);
        assert_eq!(c.performance.sleep_after, SleepAfter::Minutes15);
        assert!(c.performance.keep_pinned_awake);
        assert!(c.privacy.ad_blocker);
        assert_eq!(c.search.engine, SearchEngine::DuckDuckGo);
        assert_eq!(c.home_page, branding::internal_url("newtab"));
        assert_eq!(c.language, "en");
        let mut s = c.clone();
        s.sanitize();
        assert_eq!(s, c, "defaults must survive sanitize unchanged");
    }

    #[test]
    fn round_trip() {
        let mut c = Config::default();
        c.appearance.layout = LayoutMode::Compact;
        c.performance.sleep_after = SleepAfter::Hour1;
        c.search.engine = SearchEngine::Brave;
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains("\"sleepAfter\":\"1h\""));
        assert!(json.contains("\"engine\":\"brave\""));
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn partial_and_unknown_fields_fall_back_to_defaults() {
        let json = r#"{ "appearance": { "layout": "compact" }, "someFutureField": 42 }"#;
        let c: Config = serde_json::from_str(json).unwrap();
        assert_eq!(c.appearance.layout, LayoutMode::Compact);
        assert_eq!(c.appearance.accent_color, DEFAULT_ACCENT);
        assert_eq!(c.performance, Performance::default());
    }

    #[test]
    fn a_link_opens_behind_unless_shift_or_the_setting_say_otherwise() {
        let click = |shift| Some(LinkClick { shift });
        let mut tabs = TabsPrefs::default();
        assert!(tabs.opens_behind(click(false)) && !tabs.opens_behind(click(true)));
        assert!(!tabs.opens_behind(None), "a site takes the person along, as in every browser");
        tabs.focus_new_tab = true;
        assert!(!tabs.opens_behind(click(false)) && tabs.opens_behind(click(true)));
        tabs.site_tabs_behind = true;
        assert!(tabs.opens_behind(None) && !tabs.opens_behind(click(false)));
    }

    #[test]
    fn settings_of_1_0_b7_1_keep_their_meaning() {
        let old = |focus: bool| {
            read_config(serde_json::json!({ "version": 1, "language": "fr", "tabs": { "focusNewTab": focus, "placement": "next" } }))
        };
        // Links in the background are new for everyone. Who kept the tabs of sites behind still does.
        assert!(!old(true).tabs.focus_new_tab && !old(true).tabs.site_tabs_behind);
        assert!(!old(false).tabs.focus_new_tab && old(false).tabs.site_tabs_behind);
        assert_eq!((old(true).tabs.placement, &*old(true).language), (NewTabPlacement::Next, "fr"));
        // Once only: the choice made since then stays.
        let mut now = old(false);
        now.tabs.focus_new_tab = true;
        let again = read_config(serde_json::to_value(&now).unwrap());
        assert!(again.tabs.focus_new_tab && again.tabs.site_tabs_behind && again == now);
    }

    /// Going back to an older version, or a file changed by hand.
    #[test]
    fn one_unknown_value_does_not_cost_the_other_settings() {
        let config = read_config(serde_json::json!({
            "version": 9,
            "language": "ru",
            "appearance": { "theme": "a-theme-of-2030", "density": "compact", "uiScale": "big" },
            "search": { "engine": "brave" },
            "quickLinks": [{ "title": "A", "url": "https://a.test/" }, { "title": 7 }],
            "startupPages": "none",
            "somethingNew": { "x": 1 },
        }));
        assert_eq!((&*config.language, config.search.engine), ("ru", SearchEngine::Brave));
        assert_eq!((config.appearance.theme, config.appearance.density), (Theme::default(), Density::Compact));
        assert_eq!(config.appearance.ui_scale, Config::default().appearance.ui_scale);
        assert!(config.quick_links.iter().any(|l| l.url == "https://a.test/"));
        assert!(config.startup_pages.is_empty());
        assert_eq!(read_config(serde_json::json!("nonsense")), read_config(serde_json::json!({})));
    }

    #[test]
    fn sanitize_repairs_bad_values() {
        let mut c = Config::default();
        c.appearance.accent_color = "red; background:url(x)".into();
        c.search.engine = SearchEngine::Custom;
        c.search.custom_url = "javascript:alert(1)".into();
        c.home_page = "   ".into();
        c.quick_links = vec![
            QuickLink { title: " ".into(), url: "example.com".into() },
            QuickLink { title: "Bad".into(), url: "not a url".into() },
            QuickLink { title: "Internal".into(), url: branding::internal_url("settings") },
        ];
        c.sanitize();
        assert_eq!(c.appearance.accent_color, DEFAULT_ACCENT);
        assert_eq!(c.search.engine, SearchEngine::DuckDuckGo);
        assert_eq!(c.home_page, branding::internal_url("newtab"));
        assert_eq!(c.quick_links, vec![QuickLink { title: "example.com".into(), url: "https://example.com/".into() }]);
    }

    #[test]
    fn quick_links_are_capped() {
        let links = (0..30).map(|i| QuickLink { title: format!("{i}"), url: format!("site{i}.com") }).collect();
        assert_eq!(sanitize_quick_links(links).len(), MAX_QUICK_LINKS);
    }

    #[test]
    fn hex_colors() {
        assert!(is_hex_color("#5E8bff"));
        assert!(!is_hex_color("5e8bff"));
        assert!(!is_hex_color("#5e8bf"));
        assert!(!is_hex_color("#gggggg"));
    }

    #[test]
    fn paused_sites_are_sanitized() {
        let mut c = Config::default();
        c.privacy.paused_sites =
            vec!["Example.COM.".into(), "example.com".into(), "bad host".into(), "".into(), "a.b".into()];
        c.downloads.folder = "relative/dir".into();
        c.sanitize();
        assert_eq!(c.privacy.paused_sites, vec!["example.com".to_string(), "a.b".to_string()]);
        assert!(c.downloads.folder.is_empty(), "relative folders are rejected");
    }

    #[test]
    fn bookmarks_bar_adds_height() {
        let mut a = Appearance::default();
        let without = a.chrome_height();
        a.bookmarks_bar_mode = BookmarksBarMode::Always;
        a.show_bookmarks_bar = true;
        assert_eq!(a.chrome_height(), without + a.bookmarks_bar_height());
    }

    #[test]
    fn chrome_heights_are_ordered() {
        let mut a = Appearance::default();
        let standard = a.chrome_height();
        a.layout = LayoutMode::Compact;
        let compact = a.chrome_height();
        a.density = Density::Compact;
        assert!(standard > compact && compact > a.chrome_height());
    }

    #[test]
    fn atomic_save_and_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join(CONFIG_FILE);
        let mut c = Config::default();
        c.appearance.accent_color = "#ff6b8b".into();
        save_json(&path, &c).unwrap();
        assert_eq!(load_config(&path), c);
        // No temp files left behind.
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap()).unwrap().collect();
        assert_eq!(leftovers.len(), 1);
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_config(&dir.path().join("nope.json")), Config::default());
    }

    #[test]
    fn corrupt_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        fs::write(&path, "{ not json").unwrap();
        assert_eq!(load_config(&path), Config::default());
        assert!(!path.exists());
        assert!(path.with_extension("json.corrupt").exists());
    }

    #[test]
    fn a_value_of_another_version_does_not_take_the_tabs_with_it() {
        let session: Session = serde_json::from_str(
            r#"{ "tabs": [
                { "url": "https://a.test/", "title": 7, "pinned": "yes", "scroll": [1], "group": 1, "new": {} },
                { "url": null }, 12,
                { "url": "https://b.test/", "title": "B", "group": -1 } ],
              "activeIndex": 3, "restart": "maybe",
              "groups": [ 5, { "name": "Work", "color": "ultraviolet", "collapsed": true } ] }"#,
        )
        .unwrap();
        let urls: Vec<_> = session.tabs.iter().map(|t| t.url.as_str()).collect();
        assert_eq!(urls, ["https://a.test/", "", "", "https://b.test/"], "each one stays in its place");
        assert_eq!((session.active_index, session.restart), (3, false));
        assert_eq!((session.tabs[0].group, session.tabs[3].group), (Some(1), None));
        assert_eq!(session.groups.len(), 2);
        assert_eq!((session.groups[1].name.as_str(), session.groups[1].collapsed), ("Work", true));
        assert_eq!(serde_json::from_str::<Session>(r#"{ "tabs": "none" }"#).unwrap(), Session::default());
    }

    #[test]
    fn session_round_trip() {
        let dir = tempfile::tempdir().unwrap();
/// Another program can have a file open for a moment, such as a virus scanner or a backup. Windows
/// lets nobody replace it meanwhile, or read it at all: try again for about a second.
pub fn patiently<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    const LOCK_VIOLATION: i32 = 33;
    let mut wait = 5;
    loop {
        match action() {
            Err(e)
                if cfg!(windows)
                    && wait < 700
                    && matches!(e.raw_os_error(), Some(ACCESS_DENIED | SHARING_VIOLATION | LOCK_VIOLATION)) =>
            {
                std::thread::sleep(std::time::Duration::from_millis(wait));
                wait *= 2;
            }
            result => return result,
        }
    }
}

        let path = dir.path().join(SESSION_FILE);
        let s = Session {
            tabs: vec![
                SessionTab {
                    url: "https://a.com/".into(),
                    title: "A".into(),
                    pinned: true,
                    scroll: Some([0.0, 840.5]),
                    group: Some(0),
                    omnibox_draft: Some("half typed".into()),
                    search_draft: None,
                },
                SessionTab { url: branding::internal_url("newtab"), ..Default::default() },
            ],
            active_index: 1,
            groups: vec![SessionGroup { name: "Work".into(), color: TabGroupColor::Teal, collapsed: true, ..Default::default() }],
            restart: true,
            maximized: true,
        };
        save_json(&path, &s).unwrap();
        assert_eq!(load_json_or_default::<Session>(&path), s);
    }

    #[test]
    fn toolbar_buttons_serde_and_legacy_stats_default() {
        let defaults = ToolbarButtons::default();
        assert!(defaults.stats);
        assert!(defaults.order.iter().any(|k| k == "stats"));

        let custom = ToolbarButtons {
            stats: false,
            downloads: false,
            ..Default::default()
        };
        let json = serde_json::to_string(&custom).unwrap();
        let back: ToolbarButtons = serde_json::from_str(&json).unwrap();
        assert_eq!(back, custom);

        // Legacy config JSON omitting `stats` must default it to `true`.
        let legacy = r#"{
            "backForward": true,
            "reload": true,
            "home": false,
            "tabSearch": true,
            "privateWindow": false,
            "shield": true,
            "star": true,
            "downloads": true,
            "sleepIndicator": true,
            "energyIndicator": true,
            "sidePanel": false
        }"#;
        let parsed: ToolbarButtons = serde_json::from_str(legacy).unwrap();
        assert!(parsed.stats);
        assert!(!parsed.private_window);
    }
}
    }

    /// A virus scanner or a backup reads the file just when a setting is saved.
    #[cfg(windows)]
    #[test]
    fn a_file_in_use_is_waited_for() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        save_json(&path, &Config::default()).unwrap();
        let in_use = |share: u32| {
            let file = fs::OpenOptions::new().read(true).share_mode(share).open(&path).unwrap();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(120));
                drop(file);
            })
        };
        let mut config = Config::default();
        config.appearance.density = Density::Compact;
        const FILE_SHARE_READ: u32 = 1;
        let reader = in_use(FILE_SHARE_READ);
        save_json(&path, &config).unwrap();
        reader.join().unwrap();
        // Nobody else may even read it: these settings would be taken for lost and written over.
        let reader = in_use(0);
        assert_eq!(load_config(&path).appearance.density, Density::Compact);
        reader.join().unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "no copy stays behind");
