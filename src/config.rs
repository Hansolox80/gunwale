//! User preferences (`config.json`) and the saved session (`session.json`).
//!
//! Both files live in the OS-standard config directory and are written
//! atomically (temp file + fsync + rename) so a crash or power loss mid-write
//! never leaves a corrupted file behind. Unknown or missing fields fall back to
//! safe defaults, so older and newer config files load without errors.

use std::borrow::Cow;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;

use crate::dark_sites::DarkSites;
use crate::adblock::AdBlockConfig;
use crate::autofill::AutofillPrefs;
use crate::branding;
use crate::energy::EnergySaverConfig;
use crate::keys;
use crate::memory::{MAX_AWAKE_LIMIT, SleepAfter};
use crate::navigation::{self, SearchEngine};
use crate::platform::{EngineSwitches, LinkClick};
use crate::preload::PreloadConfig;
use crate::privacy::PrivacySettings;
use crate::ship_icon::ShipIcon;
use crate::tabs::{SplitOrientation, TabGroupColor};
use crate::timemachine::TimeMachinePrefs;
use crate::updater::UpdatePrefs;

pub const CONFIG_FILE: &str = "config.json";
pub const SESSION_FILE: &str = "session.json";
pub const STORAGE_FILE: &str = "storage.sqlite3";
const TIME_MACHINE_FILE: &str = "timemachine.sqlite3";
pub const CONFIG_VERSION: u32 = 2;

/// Upper bound on quick links kept in the config.
pub const MAX_QUICK_LINKS: usize = 12;

pub const DEFAULT_ACCENT: &str = "#5e8bff";

/// Themes of their own that a person can keep.
pub const MAX_SAVED_THEMES: usize = 30;

/// Search engines with a keyword.
pub const MAX_KEYWORD_ENGINES: usize = 50;

/// Upper bound on sites where the Ad & Tracker Blocker is paused.
pub const MAX_PAUSED_SITES: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum CornerStyle {
    Sharp,
    Subtle,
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
    /// The standard one.
    #[default]
    Comfortable,
    Compact,
    Spacious,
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
    GruvboxDark,
    EverforestDark,
    Dracula,
    HighContrastDark,
    CatppuccinLatte,
    RosePineDawn,
    SolarizedLight,
    HighContrastLight,
    Custom,
}

/// How far the surfaces of a theme of one's own stand out from each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum SurfaceContrast {
    Low,
    #[default]
    Normal,
    High,
}

/// The colour that tells a private window apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum PrivateTint {
    #[default]
    Violet,
    Slate,
    Indigo,
    Amber,
    /// The accent of the theme, on its own surfaces.
    Theme,
}

/// How a tab shows that it sleeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum SleepingTabStyle {
    #[default]
    Dimmed,
    Ring,
    None,
}

/// What sites are told about light and dark (`prefers-color-scheme`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum SiteColors {
    #[default]
    Theme,
    Dark,
    Light,
    System,
}

impl SiteColors {
    pub fn dark(self, theme_dark: bool, system_dark: bool) -> bool {
        match self {
            Self::Theme => theme_dark,
            Self::Dark => true,
            Self::Light => false,
            Self::System => system_dark,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum BorderIntensity {
    None,
    #[default]
    Subtle,
    Crisp,
    Strong,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CustomTheme {
    /// Empty until the person keeps it under a name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    pub base_color: String,
    pub surface_color: String,
    pub accent_color: String,
    pub border_intensity: BorderIntensity,
    pub contrast: SurfaceContrast,
}

impl CustomTheme {
    fn sanitize(&mut self) {
        let usual = Self::default();
        let colors = [
            (&mut self.base_color, usual.base_color),
            (&mut self.surface_color, usual.surface_color),
            (&mut self.accent_color, usual.accent_color),
        ];
        for (color, usual) in colors {
            if !is_hex_color(color) {
                *color = usual;
            }
            color.make_ascii_lowercase();
        }
        self.name = short_text(&self.name, 40);
    }
}

/// One line of text of a person, without control characters.
fn short_text(text: &str, letters: usize) -> String {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    text.trim().chars().take(letters).collect::<String>().trim_end().to_string()
}

impl Default for CustomTheme {
    fn default() -> Self {
        Self {
            base_color: "#0f1117".to_string(),
            surface_color: "#181c26".to_string(),
            name: String::new(),
            accent_color: DEFAULT_ACCENT.to_string(),
            border_intensity: BorderIntensity::Subtle,
            contrast: SurfaceContrast::Normal,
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
    pub const ALL: [Theme; 19] = [
        Self::DefaultDark,
        Self::OledBlack,
        Self::Graphite,
        Self::Midnight,
        Self::NordDark,
        Self::CatppuccinMocha,
        Self::TokyoNight,
        Self::RosePine,
        Self::WarmCharcoal,
        Self::GruvboxDark,
        Self::EverforestDark,
        Self::Dracula,
        Self::HighContrastDark,
        Self::CleanLight,
        Self::CatppuccinLatte,
        Self::RosePineDawn,
        Self::SolarizedLight,
        Self::HighContrastLight,
        Self::Custom,
    ];

    pub fn is_dark(self) -> bool {
        !matches!(
            self,
            Self::CleanLight
                | Self::CatppuccinLatte
                | Self::RosePineDawn
                | Self::SolarizedLight
                | Self::HighContrastLight
        )
    }

    /// The accent that comes with the theme: `--theme-accent` of `ui/shared/tokens.css`.
    pub fn accent(self) -> &'static str {
        match self {
            Self::NordDark => "#88c0d0",
            Self::CatppuccinMocha => "#cba6f7",
            Self::TokyoNight => "#7aa2f7",
            Self::RosePine => "#c4a7e7",
            Self::WarmCharcoal => "#e0a872",
            Self::GruvboxDark => "#fe8019",
            Self::EverforestDark => "#a7c080",
            Self::Dracula => "#bd93f9",
            Self::HighContrastDark => "#ffe600",
            Self::CatppuccinLatte => "#8839ef",
            Self::RosePineDawn => "#907aa9",
            Self::SolarizedLight => "#268bd2",
            Self::HighContrastLight => "#0037da",
            _ => DEFAULT_ACCENT,
        }
    }

    pub fn is_dark_with_custom(self, custom: &CustomTheme) -> bool {
        match self {
            Self::Custom => parse_hex_rgb(&custom.base_color).is_none_or(is_rgb_dark),
            other => other.is_dark(),
        }
    }

    /// Native window chrome colors `(bg_rgb, text_rgb, dark_mode)` matching `ui/shared/tokens.css`.
    /// `private`: the tint of a private window.
    pub fn window_colors_with_custom(
        self,
        private: Option<PrivateTint>,
        custom: &CustomTheme,
    ) -> ((u8, u8, u8), (u8, u8, u8), bool) {
        let dark = self.is_dark_with_custom(custom);
        let tinted = private.and_then(|tint| match (tint, dark) {
            (PrivateTint::Violet, true) => Some((0x13, 0x11, 0x1c)),
            (PrivateTint::Violet, false) => Some((0xef, 0xec, 0xf8)),
            (PrivateTint::Slate, true) => Some((0x12, 0x16, 0x1c)),
            (PrivateTint::Slate, false) => Some((0xe9, 0xed, 0xf2)),
            (PrivateTint::Indigo, true) => Some((0x10, 0x13, 0x22)),
            (PrivateTint::Indigo, false) => Some((0xea, 0xed, 0xfa)),
            (PrivateTint::Amber, true) => Some((0x1a, 0x15, 0x0d)),
            (PrivateTint::Amber, false) => Some((0xf8, 0xf0, 0xe2)),
            (PrivateTint::Theme, _) => None,
        });
        if let Some(bg) = tinted {
            return (bg, if dark { (0xee, 0xf1, 0xf6) } else { (0x14, 0x17, 0x1f) }, dark);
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
            Self::GruvboxDark => ((0x1d, 0x20, 0x21), (0xeb, 0xdb, 0xb2), true),
            Self::EverforestDark => ((0x23, 0x2a, 0x2e), (0xd3, 0xc6, 0xaa), true),
            Self::Dracula => ((0x21, 0x22, 0x2c), (0xf8, 0xf8, 0xf2), true),
            Self::HighContrastDark => ((0x00, 0x00, 0x00), (0xff, 0xff, 0xff), true),
            Self::CatppuccinLatte => ((0xe6, 0xe9, 0xef), (0x4c, 0x4f, 0x69), false),
            Self::RosePineDawn => ((0xf2, 0xe9, 0xe1), (0x57, 0x52, 0x79), false),
            Self::SolarizedLight => ((0xee, 0xe8, 0xd5), (0x07, 0x36, 0x42), false),
            Self::HighContrastLight => ((0xff, 0xff, 0xff), (0x00, 0x00, 0x00), false),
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
    /// Colours still fade, nothing moves.
    Reduced,
    Off,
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
    pub bookmarks: bool,
    pub split_view: bool,
    pub sidebar: bool,
    pub capture: bool,
    pub tab_count: bool,
    /// The zoom level in the address bar, while it isn't the usual one.
    pub zoom: bool,
    pub time_machine: bool,
    /// Turns darkening websites on and off. Only for who asks for it.
    pub dark_sites: bool,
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
            stats: false,
            bookmarks: false,
            split_view: false,
            sidebar: false,
            capture: false,
            tab_count: false,
            zoom: true,
            time_machine: true,
            dark_sites: false,
            order: default_toolbar_order(),
        }
    }
}

pub fn default_toolbar_order() -> Vec<String> {
    [
        "backForward",
        "reload",
        "home",
        "sidebar",
        "tabCount",
        "tabSearch",
        "bookmarks",
        "splitView",
        "capture",
        "timeMachine",
        "darkSites",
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
    /// The dark one, or a theme of one's own.
    pub theme: Theme,
    /// The one for light mode, and for the day when the system decides.
    pub light_theme: Theme,
    pub color_mode: ColorMode,
    pub custom_theme: CustomTheme,
    /// Themes of one's own, each under its name.
    pub saved_themes: Vec<CustomTheme>,
    pub accent_color: String,
    /// Each theme brings its own accent; `accent_color` waits for its turn.
    pub accent_from_theme: bool,
    /// The ship in our pages, of the window, and of the shortcuts when the person asks for it.
    pub icon: ShipIcon,
    pub private_tint: PrivateTint,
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
    pub sleeping_tabs: SleepingTabStyle,
    pub show_tab_groups_in_bookmarks: bool,
    pub auto_pin_tab_groups: bool,
    pub hover_card: HoverCardPrefs,
    pub allow_drag_split: bool,
    pub omnibox_style: OmniboxStyle,
    pub omnibox_align: OmniboxAlign,
    pub show_full_url: bool,
    /// The sign of the search engine in the address bar while a search is typed.
    pub show_engine_icon: bool,
    /// Complete a known address in the bar while it is typed.
    pub inline_completion: bool,
    pub toolbar_buttons: ToolbarButtons,
    pub bookmarks_bar_mode: BookmarksBarMode,
    pub ui_font: UiFont,
    /// Percentage: 90, 95, 100, 105, 110, 120.
    pub ui_scale: u32,
    pub motion: MotionLevel,
    pub web_font_size: WebFontSize,
    pub web_fonts: WebFonts,
    pub site_colors: SiteColors,
    /// Legacy fields kept in sync with `toolbar_buttons` & `bookmarks_bar_mode`.
    pub show_home_button: bool,
    pub show_memory_indicator: bool,
    pub show_bookmarks_bar: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            light_theme: Theme::CleanLight,
            color_mode: ColorMode::default(),
            custom_theme: CustomTheme::default(),
            saved_themes: Vec::new(),
            accent_color: DEFAULT_ACCENT.to_string(),
            accent_from_theme: true,
            icon: ShipIcon::default(),
            private_tint: PrivateTint::default(),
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
            sleeping_tabs: SleepingTabStyle::default(),
            show_tab_groups_in_bookmarks: true,
            auto_pin_tab_groups: false,
            hover_card: HoverCardPrefs::default(),
            allow_drag_split: true,
            omnibox_style: OmniboxStyle::default(),
            omnibox_align: OmniboxAlign::default(),
            show_full_url: false,
            show_engine_icon: true,
            inline_completion: true,
            toolbar_buttons: ToolbarButtons::default(),
            bookmarks_bar_mode: BookmarksBarMode::NewTab,
            ui_font: UiFont::default(),
            ui_scale: 100,
            motion: MotionLevel::default(),
            web_font_size: WebFontSize::default(),
            web_fonts: WebFonts::default(),
            site_colors: SiteColors::default(),
            show_home_button: false,
            show_memory_indicator: true,
            show_bookmarks_bar: false,
        }
    }
}

impl Appearance {
    /// The theme in use. A light and a dark one are chosen apart, so that the mode can change
    /// without either being lost.
    pub fn resolved_theme(&self, system_dark: bool) -> Theme {
        match self.color_mode {
            ColorMode::Light => self.light_theme,
            ColorMode::System if !system_dark => self.light_theme,
            _ => self.theme,
        }
    }

    /// Whether something here depends on the light or dark mode of the system.
    pub fn follows_system(&self) -> bool {
        self.color_mode == ColorMode::System || self.site_colors == SiteColors::System
    }

    fn sanitize(&mut self) {
        if !is_hex_color(&self.accent_color) {
            self.accent_color = DEFAULT_ACCENT.to_string();
        }
        self.accent_color.make_ascii_lowercase();
        // Each place takes a theme of its kind, or one of the person's own.
        if self.theme != Theme::Custom && !self.theme.is_dark() {
            self.theme = Theme::default();
        }
        if self.light_theme != Theme::Custom && self.light_theme.is_dark() {
            self.light_theme = Theme::CleanLight;
        }
        self.custom_theme.sanitize();
        self.saved_themes.iter_mut().for_each(CustomTheme::sanitize);
        let mut names = std::collections::HashSet::new();
        self.saved_themes.retain(|t| !t.name.is_empty() && names.insert(t.name.to_lowercase()));
        self.saved_themes.truncate(MAX_SAVED_THEMES);
        self.sidebar_width = self.sidebar_width.clamp(160, 360);
        if !self.layout.is_sidebar() {
            self.layout_before_sidebar = None;
        }
        self.ui_scale = match self.ui_scale {
            0..=92 => 90,
            93..=97 => 95,
            98..=102 => 100,
            103..=107 => 105,
            108..=114 => 110,
            _ => 120,
        };
        self.web_fonts.min_size = self.web_fonts.min_size.min(24);
        // Its button never opened anything, and is gone since 1.0.0-beta.4.
        self.toolbar_buttons.order.retain(|name| name != "sidePanel");
        // Buttons that came later take their usual place, after the one before them.
        for (i, name) in default_toolbar_order().into_iter().enumerate() {
            let order = &mut self.toolbar_buttons.order;
            if !order.contains(&name) {
                order.insert(i.min(order.len()), name);
            }
        }
        // Keep legacy booleans & new modular fields aligned.
        self.show_home_button = self.toolbar_buttons.home;
        self.show_memory_indicator = self.toolbar_buttons.sleep_indicator;
        self.show_bookmarks_bar = self.bookmarks_bar_mode == BookmarksBarMode::Always;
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
            (LayoutMode::Standard, Density::Spacious) => 94,
            (_, Density::Comfortable) => 44,
            (_, Density::Compact) => 38,
            (_, Density::Spacious) => 50,
        };
        bar + if self.bookmarks_bar_visible(on_new_tab) { self.bookmarks_bar_height() } else { 0 }
    }

    /// Height of the strip that moves the window: the tabs, or the only row.
    pub fn drag_height(&self) -> u32 {
        match (self.layout, self.density) {
            (LayoutMode::Standard, Density::Comfortable) => 40,
            (LayoutMode::Standard, Density::Compact) => 34,
            (LayoutMode::Standard, Density::Spacious) => 46,
            (_, Density::Comfortable) => 44,
            (_, Density::Compact) => 38,
            (_, Density::Spacious) => 50,
        }
    }

    /// The look of one window. A window with one site has a single row, whatever the other windows have,
    /// and neither it nor a private one shows the bookmarks: no room is left for them there.
    pub fn of_window(&self, one_site: bool, private: bool) -> Cow<'_, Self> {
        if !one_site && !private {
            return Cow::Borrowed(self);
        }
        let layout = if one_site { LayoutMode::Compact } else { self.layout };
        Cow::Owned(Self { layout, bookmarks_bar_mode: BookmarksBarMode::Never, ..self.clone() })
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
    /// What the shortcut does: the bar goes from every page, or comes to every page.
    pub fn toggle_bookmarks_bar(&mut self) {
        self.bookmarks_bar_mode = match self.bookmarks_bar_mode {
            BookmarksBarMode::Always => BookmarksBarMode::Never,
            BookmarksBarMode::NewTab | BookmarksBarMode::Never => BookmarksBarMode::Always,
        };
        self.show_bookmarks_bar = self.bookmarks_bar_mode == BookmarksBarMode::Always;
    }

    /// How much wider the narrow sidebar gets under the pointer.
    pub fn sidebar_peek_px(&self) -> u32 {
        if self.layout.is_sidebar() && self.sidebar_collapsed && self.hover_expand_sidebar {
            self.sidebar_width.clamp(160, 360) - self.sidebar_width_px()
        } else {
            0
        }
    }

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
            Density::Spacious => 34,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum NtpBackgroundMode {
    #[default]
    Solid,
    Gradient,
    Pattern,
    Image,
}

/// Lines and dots that the page draws itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum NtpPattern {
    #[default]
    Dots,
    Grid,
    Contours,
    Waves,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum NtpImageFit {
    #[default]
    Cover,
    Contain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum NtpLinkSize {
    Compact,
    #[default]
    Medium,
    Large,
}

/// What a new tab opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum NewTabPage {
    /// The page that these settings are about.
    #[default]
    Own,
    Blank,
    /// `custom_url`.
    Address,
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
    pub page: NewTabPage,
    pub custom_url: String,
    pub background_mode: NtpBackgroundMode,
    /// Ambient gradient preset index (0..=3).
    pub gradient_preset: u8,
    pub pattern: NtpPattern,
    /// Whether the profile holds a picture (`Paths::wallpaper`). A fact, not a choice: nobody else sets it.
    pub has_wallpaper: bool,
    /// Wallpaper dim overlay percentage (0..=85).
    pub image_dim: u8,
    /// Blur of the picture, in its own pixels (0..=40).
    pub image_blur: u8,
    pub image_fit: NtpImageFit,
    /// The part of a taller or wider picture that shows, from one end to the other (0..=100).
    pub image_position: u8,
    pub show_clock: bool,
    pub clock_24h: bool,
    pub clock_seconds: bool,
    pub show_date: bool,
    /// The ship and the name, while there is no clock and no greeting.
    pub show_brand: bool,
    pub show_greeting: bool,
    pub greeting_text: String,
    pub show_search: bool,
    pub show_links: bool,
    /// 4, 5, 6 or 8 columns.
    pub links_columns: u8,
    pub links_shape: NtpLinkShape,
    pub links_size: NtpLinkSize,
    /// What the blocker stopped and what sleeping tabs gave back.
    pub show_summary: bool,
    pub show_notes: bool,
    pub notes_collapsed: bool,
    /// Hide the hover-reveal customize button in the bottom-right corner of New Tab.
    pub hide_customize_trigger: bool,
}

impl Default for NewTabPrefs {
    fn default() -> Self {
        Self {
            page: NewTabPage::Own,
            custom_url: String::new(),
            background_mode: NtpBackgroundMode::Solid,
            gradient_preset: 0,
            pattern: NtpPattern::Dots,
            has_wallpaper: false,
            image_dim: 45,
            image_blur: 0,
            image_fit: NtpImageFit::Cover,
            image_position: 50,
            show_clock: false,
            clock_24h: true,
            clock_seconds: false,
            show_date: false,
            show_brand: true,
            show_greeting: false,
            greeting_text: String::new(),
            show_search: true,
            show_links: true,
            links_columns: 4,
            links_shape: NtpLinkShape::Rounded,
            links_size: NtpLinkSize::Medium,
            show_summary: false,
            show_notes: false,
            notes_collapsed: false,
            hide_customize_trigger: true,
        }
    }
}

impl NewTabPrefs {
    /// The address that a new tab opens, when it isn't our own page. The blank one is ours too: the
    /// top bar draws it, so it needs no view.
    pub fn address(&self) -> Option<&str> {
        (self.page == NewTabPage::Address).then_some(self.custom_url.as_str())
    }

    fn sanitize(&mut self) {
        self.gradient_preset = self.gradient_preset.min(3);
        self.image_dim = self.image_dim.min(85);
        self.image_blur = self.image_blur.min(40);
        self.image_position = self.image_position.min(100);
        self.greeting_text = short_text(&self.greeting_text, 60);
        self.links_columns = match self.links_columns {
            0..=4 => 4,
            5 => 5,
            6..=7 => 6,
            _ => 8,
        };
        self.custom_url = navigation::normalize_url(&self.custom_url)
            .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
            .unwrap_or_default();
        if self.page == NewTabPage::Address && self.custom_url.is_empty() {
            self.page = NewTabPage::Own;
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Search {
    pub engine: SearchEngine,
    /// Template for `SearchEngine::Custom`, e.g. `https://example.com/?q=%s`.
    pub custom_url: String,
    /// The person's own engines. With a keyword they answer from the address bar: `yt rust`.
    pub engines: Vec<KeywordEngine>,
}

impl Default for Search {
    fn default() -> Self {
        let engine = |name: &str, keyword: &str, url: &str| KeywordEngine {
            name: name.into(),
            keyword: keyword.into(),
            url: url.into(),
        };
        Self {
            engine: SearchEngine::default(),
            custom_url: String::new(),
            engines: vec![
                engine("YouTube", "yt", "https://www.youtube.com/results?search_query=%s"),
                engine("GitHub", "gh", "https://github.com/search?q=%s"),
            ],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct KeywordEngine {
    pub name: String,
    /// Empty: the engine can only be the one that answers everything.
    pub keyword: String,
    /// `%s` stands for the words.
    pub url: String,
}

impl Search {
    fn sanitize(&mut self) {
        self.custom_url = self.custom_url.trim().to_string();
        if self.engine == SearchEngine::Custom && !navigation::is_valid_custom_template(&self.custom_url) {
            self.engine = SearchEngine::default();
        }
        // Older versions kept only the address of the one in use.
        if self.engine == SearchEngine::Custom && !self.engines.iter().any(|e| e.url.trim() == self.custom_url) {
            self.engines.insert(0, KeywordEngine { url: self.custom_url.clone(), ..Default::default() });
        }
        for engine in &mut self.engines {
            engine.url = engine.url.trim().to_string();
            engine.keyword = short_text(&engine.keyword, 24).to_lowercase();
            engine.name = short_text(&engine.name, 40);
            if engine.name.is_empty() {
                engine.name = navigation::host_of(&engine.url).unwrap_or_default();
            }
        }
        let mut keywords = std::collections::HashSet::new();
        self.engines.retain(|e| {
            navigation::is_valid_custom_template(&e.url)
                && !e.keyword.contains(char::is_whitespace)
                && (e.keyword.is_empty() || keywords.insert(e.keyword.clone()))
        });
        self.engines.truncate(MAX_KEYWORD_ENGINES);
    }

    /// The name of the engine in use.
    pub fn engine_name(&self) -> Cow<'_, str> {
        if let Some((_, name)) = SearchEngine::BUILT_IN.iter().find(|(engine, _)| *engine == self.engine) {
            return Cow::Borrowed(name);
        }
        match self.engines.iter().find(|e| e.url == self.custom_url) {
            Some(engine) => Cow::Borrowed(&engine.name),
            None => Cow::Owned(navigation::host_of(&self.custom_url).unwrap_or_default()),
        }
    }

    /// The engine whose keyword comes first in `text`, and the words for it: `yt rust`.
    pub fn by_keyword<'a>(&self, text: &'a str) -> Option<(&KeywordEngine, &'a str)> {
        let (first, words) = text.trim_start().split_once(char::is_whitespace)?;
        let (first, words) = (first.to_lowercase(), words.trim_start());
        let engine = self.engines.iter().find(|e| e.keyword == first)?;
        (!words.is_empty()).then_some((engine, words))
    }

    /// The engines of another browser: the ones with a keyword, and the one it uses for everything.
    /// Returns how many are new here.
    pub fn take_over<'a>(&mut self, found: impl IntoIterator<Item = (&'a KeywordEngine, bool)>) -> usize {
        let before = (self.engine, self.custom_url.clone(), self.engines.len());
        for (engine, is_default) in found {
            let built_in = SearchEngine::BUILT_IN.iter().find(|(e, _)| e.template() == engine.url).map(|&(e, _)| e);
            if is_default {
                self.engine = built_in.unwrap_or(SearchEngine::Custom);
                self.custom_url = if built_in.is_some() { String::new() } else { engine.url.clone() };
            }
            if built_in.is_none() && !self.engines.iter().any(|e| e.url == engine.url) {
                self.engines.push(engine.clone());
            }
        }
        self.sanitize();
        let added = self.engines.len().saturating_sub(before.2);
        added.max(usize::from((self.engine, &self.custom_url) != (before.0, &before.1)))
    }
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
    /// The wheel over the tabs changes tabs, instead of scrolling them.
    pub wheel_switches: bool,
}

impl Default for TabsPrefs {
    fn default() -> Self {
        Self {
            close_window_with_last_tab: true,
            placement: NewTabPlacement::End,
            focus_new_tab: false,
            site_tabs_behind: false,
            link_preview: true,
            confirm_close_multiple: false,
            double_click: TabDoubleClick::None,
            mru_ctrl_tab: false,
            wheel_switches: false,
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

    /// Whether a window with `tabs` tabs asks before it closes. `asked_for`: how long the question
    /// has been on screen. Closing the window again is an answer too, but not the second click of a
    /// double one.
    pub fn asks_before_closing(&self, tabs: usize, asked_for: Option<Duration>) -> bool {
        self.confirm_close_multiple && tabs > 1 && asked_for.is_none_or(|shown| shown < Duration::from_millis(700))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuickLink {
    pub title: String,
    pub url: String,
    /// The colour of its letter, instead of the site's icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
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
    /// Linux: sites may keep IndexedDB databases, as they can on the other systems. On, because a
    /// site that needs them fails without saying why.
    pub site_databases: bool,
    pub dark_sites: DarkSites,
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
    pub time_machine: TimeMachinePrefs,
    pub quick_links: Vec<QuickLink>,
    /// The keyboard shortcuts that the person changed.
    pub shortcuts: keys::Changes,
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
            site_databases: true,
            dark_sites: DarkSites::default(),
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
            time_machine: TimeMachinePrefs::default(),
            quick_links: default_quick_links(),
            shortcuts: Default::default(),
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
    .map(|(t, u)| QuickLink { title: t.to_string(), url: u.to_string(), color: None })
    .collect()
}

/// `#rrggbb` (case-insensitive).
pub fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

impl Config {
    /// The button of the Time Machine is on the bar while it is on and the person hasn't hidden it.
    pub fn shows_time_machine_button(&self) -> bool {
        self.time_machine.enabled && self.appearance.toolbar_buttons.time_machine
    }

    /// What a new tab opens.
    pub fn new_tab_url(&self) -> String {
        self.new_tab.address().map_or_else(|| branding::internal_url("newtab"), str::to_string)
    }

    /// What the engine has to know when it starts. SmartScreen and the videos in recordings exist
    /// only on Windows.
    pub fn engine_switches(&self) -> EngineSwitches {
        EngineSwitches {
            hardware_acceleration: self.performance.hardware_acceleration,
            smart_screen: self.privacy.smart_screen,
            capture_videos: self.performance.capture_videos,
            share_sites: self.performance.share_sites,
            // Not a setting: the list of them says it.
            extensions: false,
        }
    }

    /// Every setting as it came. The language stays, and the welcome wizard, which asks for it, doesn't
    /// come again.
    pub fn as_it_came(&self) -> Self {
        Self { language: self.language.clone(), onboarding_completed: self.onboarding_completed, ..Self::default() }
    }

    /// What "Appearance" and "Layout & toolbar" show, as it came, and with it how the tabs look. The
    /// themes that the person made stay on their list.
    pub fn reset_appearance(&mut self) {
        let before = std::mem::take(&mut self.appearance);
        self.appearance.custom_theme = before.custom_theme;
        self.appearance.saved_themes = before.saved_themes;
        self.default_zoom = Self::default().default_zoom;
    }

    /// Repair values that came from disk or from the settings page so the rest
    /// of the app can trust them.
    pub fn sanitize(&mut self) {
        self.version = CONFIG_VERSION;
        self.updates.sanitize(branding::APP_VERSION);
        self.performance.awake_limit = self.performance.awake_limit.min(MAX_AWAKE_LIMIT);
        self.appearance.sanitize();
        self.new_tab.sanitize();
        self.time_machine.sanitize();
        self.dark_sites.sanitize();
        self.search.sanitize();
        // Keep legacy privacy.ad_blocker and adblock.enabled synchronized.
        self.privacy.ad_blocker = self.adblock.enabled;
        self.default_zoom = self.default_zoom.clamp(50, 200);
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
        self.home_page = navigation::home_address(&self.home_page).unwrap_or_else(|| branding::internal_url("newtab"));
        self.quick_links = sanitize_quick_links(std::mem::take(&mut self.quick_links));
        keys::tidy(&mut self.shortcuts);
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
            let color = l.color.filter(|c| is_hex_color(c)).map(|c| c.to_ascii_lowercase());
            Some(QuickLink { title, url, color })
        })
        .take(MAX_QUICK_LINKS)
        .collect()
}

/// A value of `session.json` that can't be read counts as not there. Another version wrote it, or
/// the file is damaged: the tabs must not go with it.
pub(crate) fn known<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(from: D) -> Result<T, D::Error> {
    Ok(T::deserialize(Value::deserialize(from)?).unwrap_or_default())
}

/// The same for each value of a list, which keeps its length: others name their place in it.
pub(crate) fn each_known<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(from: D) -> Result<Vec<T>, D::Error> {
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
    /// See [`crate::tabs::Tab::keep_awake`]. Not written without it.
    #[serde(deserialize_with = "known", skip_serializing_if = "std::ops::Not::not")]
    pub keep_awake: bool,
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

/// The two tabs of a Split View, by their place in [`Session::tabs`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct SessionSplit {
    pub primary: usize,
    pub secondary: usize,
    #[serde(deserialize_with = "known")]
    pub ratio: f32,
    #[serde(deserialize_with = "known")]
    pub orientation: SplitOrientation,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Session {
    /// Where the window was. Without it, the window opens at the place in `window.json`.
    #[serde(deserialize_with = "known", skip_serializing_if = "Option::is_none")]
    pub place: Option<WindowPlace>,
    #[serde(deserialize_with = "each_known")]
    pub tabs: Vec<SessionTab>,
    #[serde(deserialize_with = "known")]
    pub active_index: usize,
    #[serde(deserialize_with = "each_known", skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<SessionGroup>,
    #[serde(deserialize_with = "known", skip_serializing_if = "Option::is_none")]
    pub split: Option<SessionSplit>,
    /// The browser closed to install an update: the next start opens these tabs, even when the
    /// person starts with other pages.
    #[serde(deserialize_with = "known", skip_serializing_if = "std::ops::Not::not")]
    pub restart: bool,
    /// The window filled the screen when the browser closed for that update.
    #[serde(deserialize_with = "known", skip_serializing_if = "std::ops::Not::not")]
    pub maximized: bool,
    /// The name under which the person keeps these tabs ([`crate::workspaces`]).
    #[serde(deserialize_with = "known", skip_serializing_if = "Option::is_none")]
    pub workspace: Option<String>,
    /// The other windows that were open.
    #[serde(deserialize_with = "each_known", skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<Session>,
    /// The person asked for these tabs: they open whatever the start preference says.
    #[serde(skip)]
    pub wanted: bool,
}

/// Where the last window was, in pixels of the screen, and whether it filled it. The next one opens there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct WindowPlace {
    #[serde(deserialize_with = "known")]
    pub left: i32,
    #[serde(deserialize_with = "known")]
    pub top: i32,
    #[serde(deserialize_with = "known")]
    pub width: i32,
    #[serde(deserialize_with = "known")]
    pub height: i32,
    #[serde(deserialize_with = "known")]
    pub maximized: bool,
}

impl WindowPlace {
    /// Windows draws no edge there, but counts it: a window at the side of the screen begins outside of it.
    const EDGE: i32 = 16;

    pub fn read(path: &Path) -> Option<Self> {
        load_json_or_default::<Self>(path).usable()
    }

    /// Nothing for a place that was not written by us: no screen is that large, or that far away.
    pub fn usable(self) -> Option<Self> {
        let is_size = |side: i32| (100..=32_000).contains(&side);
        let is_near = |at: i32| (-100_000..=100_000).contains(&at);
        (is_size(self.width) && is_size(self.height) && is_near(self.left) && is_near(self.top)).then_some(self)
    }

    /// The same place on a screen with this room (left, top, right, bottom): it may be a smaller one now.
    pub fn within(self, [left, top, right, bottom]: [i32; 4]) -> Self {
        let width = self.width.min(right.saturating_sub(left).saturating_add(2 * Self::EDGE));
        let height = self.height.min(bottom.saturating_sub(top).saturating_add(Self::EDGE));
        Self {
            left: self.left.min(right + Self::EDGE - width).max(left - Self::EDGE),
            top: self.top.min(bottom + Self::EDGE - height).max(top),
            width,
            height,
            ..self
        }
    }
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

    /// The profile whose updates the helper installs. Whoever starts the helper also sets its variables,
    /// so only debug builds, which try updates in a profile of their own, look at [`Self::PROFILE_DIR_ENV`].
    pub fn of_the_updater() -> Option<Self> {
        if cfg!(debug_assertions) { Self::resolve() } else { Self::resolve_os() }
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

    pub fn time_machine_file(&self) -> PathBuf {
        self.data_dir.join(TIME_MACHINE_FILE)
    }

    pub fn session_file(&self) -> PathBuf {
        self.config_dir.join(SESSION_FILE)
    }

    /// See [`WindowPlace`].
    pub fn window_file(&self) -> PathBuf {
        self.config_dir.join("window.json")
    }

    pub fn userscripts_file(&self) -> PathBuf {
        self.config_dir.join(crate::userscripts::USERSCRIPTS_FILE)
    }

    pub fn workspaces_file(&self) -> PathBuf {
        self.config_dir.join("workspaces.json")
    }

    /// Exists once a video that couldn't play has led to the word about the missing package.
    pub fn codecs_told_file(&self) -> PathBuf {
        self.data_dir.join("codecs-told")
    }

    /// The sites that have a window of their own.
    pub fn apps_file(&self) -> PathBuf {
        self.config_dir.join("apps.json")
    }

    /// The pictures of their shortcuts.
    pub fn app_icons_dir(&self) -> PathBuf {
        self.data_dir.join("app-icons")
    }

    /// The extensions of the person.
    pub fn extensions_file(&self) -> PathBuf {
        self.config_dir.join("extensions.json")
    }

    /// Their files, a folder for each version.
    pub fn extensions_dir(&self) -> PathBuf {
        self.data_dir.join("extensions")
    }

    pub fn notes_file(&self) -> PathBuf {
        self.config_dir.join("notes.txt")
    }

    pub fn wallpaper(&self) -> crate::wallpaper::Wallpaper {
        crate::wallpaper::Wallpaper::in_folder(&self.data_dir)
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

/// Where a file goes that can't be read, so that a person can still repair it.
pub fn set_aside(path: &Path) -> PathBuf {
    path.with_extension("json.corrupt")
}

/// Files that another program kept from us. What the person had is in them.
static UNREAD: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// The first time that such a file is written, the old one is moved out of the way.
fn spare_unread(path: &Path) -> io::Result<()> {
    let mut unread = UNREAD.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(at) = unread.iter().position(|file| file == path) {
        match patiently(|| fs::rename(path, set_aside(path))) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => drop(unread.swap_remove(at)),
        }
    }
    Ok(())
}

/// Whether the file has just these bytes. Reading them back comes from the memory of the system; the
/// write that it saves goes to the disk, and waits for it.
fn holds(path: &Path, bytes: &[u8]) -> bool {
    fs::metadata(path).is_ok_and(|file| file.len() == bytes.len() as u64)
        && fs::read(path).is_ok_and(|there| there == bytes)
}

/// Write `bytes` to a file of the profile atomically, unless it has them already. Only the owner may
/// read it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    spare_unread(path)?;
    if holds(path, bytes) {
        return Ok(());
    }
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

/// Load JSON or fall back to defaults. A file that can't be read is moved aside, never overwritten:
/// see [`set_aside`].
pub fn load_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    let text = match patiently(|| fs::read_to_string(path)) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            tracing::warn!("could not read {}: {e}", path.display());
            if fs::rename(path, set_aside(path)).is_err() {
                UNREAD.lock().unwrap_or_else(PoisonError::into_inner).push(path.to_path_buf());
            }
            return T::default();
        }
    };
    let text = text.trim_start_matches('\u{feff}');
    match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            let backup = set_aside(path);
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

/// Whether an older version saved the settings, or left data without any.
pub fn is_from_older_version(path: &Path) -> bool {
    let json: Option<Value> = fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok());
    json.is_some_and(|json| version_of(&json) < u64::from(CONFIG_VERSION))
}

fn version_of(json: &Value) -> u64 {
    json.get("version").and_then(Value::as_u64).unwrap_or(1)
}

/// Settings saved by this version or another one, ready to use.
pub fn read_config(json: Value) -> Config {
    read_over(&Config::default(), json)
}

/// The same, with the values of `base` where one can't be read.
pub fn read_over(base: &Config, mut json: Value) -> Config {
    migrate(&mut json);
    let mut config = Config::deserialize(&json).unwrap_or_else(|e| {
        tracing::warn!("a setting can't be read ({e}); the others stay");
        keep_what_is_known(base, &json)
    });
    config.sanitize();
    config
}

/// Bring settings of an older version to the form of this one: nothing that a person chose may look
/// or work in another way after an update.
pub fn migrate(json: &mut Value) {
    // Calls through a relay only came with the protection against fingerprinting. They have a switch
    // now, and who had them keeps them: without this, *Strict* would turn into *Custom*.
    if let Some(privacy) = json.get_mut("privacy").and_then(Value::as_object_mut)
        && let Some(hidden) = privacy.get("resistFingerprinting").cloned()
    {
        privacy.entry("webrtcRelayOnly").or_insert(hidden);
    }
    // The Statistics button is off for new profiles. In a file from before it could be hidden, it was on.
    if let Some(buttons) = json.pointer_mut("/appearance/toolbarButtons").and_then(Value::as_object_mut) {
        buttons.entry("stats").or_insert(Value::Bool(true));
    }
    if version_of(json) >= 2 {
        return;
    }
    // One switch was for every new tab until 1.0-b7.1. Now it is for the links that a person opens in
    // a tab, off for everyone at first, and the tabs that sites open have their own.
    if let Some(tabs) = json.get_mut("tabs").and_then(Value::as_object_mut)
        && let Some(focus) = tabs.remove("focusNewTab").and_then(|v| v.as_bool())
    {
        tabs.insert("siteTabsBehind".into(), Value::Bool(!focus));
    }
    // Themes bring their own accent now. Where that would change what the person sees, it stays off.
    if let Some(look) = json.get_mut("appearance").and_then(Value::as_object_mut) {
        let theme = look.get("theme").and_then(|t| Theme::deserialize(t).ok()).unwrap_or_default();
        let accent = look.get("accentColor").and_then(Value::as_str).unwrap_or(DEFAULT_ACCENT);
        let same = accent.eq_ignore_ascii_case(theme.accent());
        look.entry("accentFromTheme").or_insert(Value::Bool(same));
    }
    // These switches did nothing and two of them were off. Now they show the tabs of the vault, which
    // everybody had.
    if let Some(autofill) = json.get_mut("autofill").and_then(Value::as_object_mut) {
        for tab in ["paymentsEnabled", "contactsEnabled", "documentsEnabled"] {
            autofill.remove(tab);
        }
    }
}

/// Of a list with an entry that can't be read, this many are looked at one by one.
const MOST_ENTRIES: usize = 5_000;

/// The settings one by one: a value from a newer version, such as a theme that this one doesn't
/// have, must not cost all the others.
fn keep_what_is_known(base: &Config, json: &Value) -> Config {
    let mut known = serde_json::to_value(base).unwrap_or_default();
    // Each entry of a list is tried in these, which don't grow.
    let mut trial = known.clone();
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
        let readable = value.as_array().filter(|_| before.is_array()).map(|entries| {
            let mut fits = |entry: &&Value| {
                let Some(slot) = trial.pointer_mut(&place) else { return false };
                *slot = Value::Array(vec![(*entry).clone()]);
                Config::deserialize(&trial).is_ok()
            };
            let readable = entries.iter().take(MOST_ENTRIES).filter(&mut fits).cloned().collect();
            if let Some(slot) = trial.pointer_mut(&place) {
                *slot = before.clone();
            }
            Value::Array(readable)
        });
        if let Some(slot) = known.pointer_mut(&place) {
            *slot = readable.unwrap_or(before);
        }
    }
    Config::deserialize(&known).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    /// The switch costs nothing to who didn't ask for it, and nothing while it is off: no page gets a
    /// script, whether its button is on the bar or not.
    #[test]
    fn the_switch_of_dark_sites_is_off_the_bar_and_adds_nothing_to_pages_while_off() {
        let mut config = Config::default();
        assert!(!config.appearance.toolbar_buttons.dark_sites, "only for who asks for it");
        assert!(config.dark_sites.script().is_empty());
        config.appearance.toolbar_buttons.dark_sites = true;
        config.sanitize();
        assert!(config.appearance.toolbar_buttons.dark_sites && config.dark_sites.script().is_empty());
        let kept = read_config(serde_json::to_value(&config).unwrap());
        assert!(kept.appearance.toolbar_buttons.dark_sites, "the choice stays for the next start");
    }

    #[test]
    fn the_time_machine_button_is_there_only_while_it_is_on_and_wanted() {
        let mut config = super::Config::default();
        assert!(!config.shows_time_machine_button(), "off, as a new profile has it");
        config.time_machine.enabled = true;
        assert!(config.shows_time_machine_button(), "there as soon as it is on");
        config.appearance.toolbar_buttons.time_machine = false;
        assert!(!config.shows_time_machine_button(), "the person hid it");
        config.time_machine.enabled = false;
        config.time_machine.enabled = true;
        assert!(!config.shows_time_machine_button(), "and it stays hidden through off and on");
        config.time_machine.enabled = false;
        config.appearance.toolbar_buttons.time_machine = true;
        assert!(!config.shows_time_machine_button());
        assert!(config.appearance.toolbar_buttons.time_machine, "turning it off changes no choice of the person");
    }

    #[test]
    fn settings_that_were_reset_keep_the_language_and_need_no_wizard() {
        let mut config =
            Config { language: "pt-BR".into(), onboarding_completed: true, start_with_os: true, ..Config::default() };
        config.home_page = "https://example.com/".into();
        config.performance.restore_tabs = !config.performance.restore_tabs;
        let expected = Config { language: "pt-BR".into(), onboarding_completed: true, ..Config::default() };
        assert_eq!(config.as_it_came(), expected);
    }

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
    fn restoring_the_appearance_leaves_the_rest() {
        let mut c = Config { default_zoom: 130, home_page: "https://a.test/".into(), ..Default::default() };
        c.appearance.theme = Theme::Dracula;
        c.appearance.layout = LayoutMode::SidebarRight;
        c.appearance.custom_theme.name = "Mine".into();
        c.appearance.saved_themes = vec![c.appearance.custom_theme.clone()];
        c.new_tab.show_clock = true;
        c.shortcuts.insert("new-tab".into(), "Mod+Shift+Y".into());
        let mut expected = c.clone();
        c.reset_appearance();
        expected.default_zoom = 100;
        expected.appearance = Appearance {
            custom_theme: c.appearance.custom_theme.clone(),
            saved_themes: c.appearance.saved_themes.clone(),
            ..Default::default()
        };
        assert_eq!(c, expected);
        assert_eq!(c.appearance.saved_themes[0].name, "Mine");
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
    fn a_window_asks_only_when_there_is_something_to_lose() {
        let asked = |ms| Some(Duration::from_millis(ms));
        let mut tabs = TabsPrefs::default();
        assert!(!tabs.asks_before_closing(9, None), "nobody asked for a question");
        tabs.confirm_close_multiple = true;
        assert!(tabs.asks_before_closing(2, None) && !tabs.asks_before_closing(1, None) && !tabs.asks_before_closing(0, None));
        assert!(tabs.asks_before_closing(2, asked(300)), "the second click of a double one");
        assert!(!tabs.asks_before_closing(2, asked(900)), "closing it again is a yes");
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

    /// The switches for the tabs of the vault did nothing before: they must not hide any now.
    #[test]
    fn an_update_hides_no_tab_of_the_vault() {
        let tabs = |version: u32| {
            let saved = serde_json::json!({ "paymentsEnabled": false, "contactsEnabled": false, "documentsEnabled": false, "offerSavePasswords": false });
            let autofill = read_config(serde_json::json!({ "version": version, "autofill": saved })).autofill;
            assert!(!autofill.offer_save_passwords, "the others keep their value");
            [autofill.payments_enabled, autofill.contacts_enabled, autofill.documents_enabled]
        };
        assert_eq!(tabs(1), [true; 3]);
        assert_eq!(tabs(2), [false; 3], "chosen in this version");
    }

    /// Themes bring their own accent now. What people saw before stays as it was.
    #[test]
    fn an_update_changes_nobodys_colours() {
        let look = |theme: &str, mode: &str, accent: &str| {
            let old = serde_json::json!({
                "version": 1,
                "appearance": { "theme": theme, "colorMode": mode, "accentColor": accent, "uiScale": 110 },
            });
            let a = read_config(old).appearance;
            let accent = |dark| {
                let theme = a.resolved_theme(dark);
                (theme, if a.accent_from_theme { theme.accent().to_string() } else { a.accent_color.clone() })
            };
            (accent(true), accent(false))
        };
        let blue = || DEFAULT_ACCENT.to_string();
        for (theme, mode, accent, dark, light) in [
            ("default-dark", "dark", DEFAULT_ACCENT, Theme::DefaultDark, Theme::DefaultDark),
            ("nord-dark", "dark", DEFAULT_ACCENT, Theme::NordDark, Theme::NordDark),
            ("nord-dark", "system", "#4CC38A", Theme::NordDark, Theme::CleanLight),
            ("nord-dark", "light", DEFAULT_ACCENT, Theme::CleanLight, Theme::CleanLight),
            // The light theme sat in the only place for a theme, and the mode decided.
            ("clean-light", "dark", DEFAULT_ACCENT, Theme::DefaultDark, Theme::DefaultDark),
            ("clean-light", "system", DEFAULT_ACCENT, Theme::DefaultDark, Theme::CleanLight),
        ] {
            let accent = accent.to_ascii_lowercase();
            assert_eq!(look(theme, mode, &accent), ((dark, accent.clone()), (light, accent.clone())), "{theme} {mode}");
        }
        assert_eq!(look("default-dark", "dark", DEFAULT_ACCENT).0.1, blue());
        // A new profile takes the accent of each theme.
        assert!(Config::default().appearance.accent_from_theme);
    }

    #[test]
    fn themes_stay_in_their_place_and_saved_ones_have_a_name_each() {
        let mut a = Appearance { theme: Theme::SolarizedLight, light_theme: Theme::Dracula, ..Default::default() };
        let mine = |name: &str, base: &str| CustomTheme { name: name.into(), base_color: base.into(), ..Default::default() };
        a.saved_themes = vec![mine(" Harbour\n", "#ABCDEF"), mine("harbour", "#111111"), mine("  ", "#222222"), mine("Sea", "blue")];
        a.sanitize();
        assert_eq!((a.theme, a.light_theme), (Theme::DefaultDark, Theme::CleanLight));
        let kept: Vec<_> = a.saved_themes.iter().map(|t| (&*t.name, &*t.base_color)).collect();
        assert_eq!(kept, [("Harbour", "#abcdef"), ("Sea", &*CustomTheme::default().base_color)]);
        // One of one's own fits both places.
        (a.theme, a.light_theme) = (Theme::Custom, Theme::Custom);
        a.sanitize();
        assert_eq!((a.theme, a.light_theme), (Theme::Custom, Theme::Custom));
        a.saved_themes = (0..90).map(|i| mine(&i.to_string(), "#000000")).collect();
        a.sanitize();
        assert_eq!(a.saved_themes.len(), MAX_SAVED_THEMES);
        assert_eq!(serde_json::from_str::<Appearance>(&serde_json::to_string(&a).unwrap()).unwrap(), a);
    }

    #[test]
    fn sites_can_have_other_colours_than_the_browser() {
        for (choice, answers) in [
            (SiteColors::Theme, [true, true, false, false]),
            (SiteColors::System, [true, false, true, false]),
            (SiteColors::Dark, [true; 4]),
            (SiteColors::Light, [false; 4]),
        ] {
            let told = [(true, true), (true, false), (false, true), (false, false)].map(|(t, s)| choice.dark(t, s));
            assert_eq!(told, answers, "{choice:?}");
        }
        let mut a = Appearance::default();
        assert!(!a.follows_system());
        a.site_colors = SiteColors::System;
        assert!(a.follows_system());
    }

    #[test]
    fn only_the_narrow_sidebar_opens_under_the_pointer() {
        let mut a = Appearance {
            layout: LayoutMode::SidebarLeft,
            sidebar_collapsed: true,
            hover_expand_sidebar: true,
            sidebar_width: 240,
            ..Default::default()
        };
        assert_eq!(a.sidebar_width_px() + a.sidebar_peek_px(), 240);
        a.sidebar_collapsed = false;
        assert_eq!((a.sidebar_width_px(), a.sidebar_peek_px()), (240, 0));
        a.sidebar_collapsed = true;
        a.hover_expand_sidebar = false;
        assert_eq!(a.sidebar_peek_px(), 0);
        a = Appearance { hover_expand_sidebar: true, sidebar_collapsed: true, ..Default::default() };
        assert_eq!(a.sidebar_peek_px(), 0, "tabs on top");
    }

    #[test]
    fn the_shortcut_of_the_bookmarks_bar_shows_or_hides_it_everywhere() {
        let mut a = Appearance { bookmarks_bar_mode: BookmarksBarMode::NewTab, ..Default::default() };
        a.toggle_bookmarks_bar();
        assert_eq!((a.bookmarks_bar_mode, a.show_bookmarks_bar), (BookmarksBarMode::Always, true));
        a.toggle_bookmarks_bar();
        assert_eq!((a.bookmarks_bar_mode, a.show_bookmarks_bar), (BookmarksBarMode::Never, false));
        a.toggle_bookmarks_bar();
        assert_eq!(a.bookmarks_bar_mode, BookmarksBarMode::Always);
    }

    /// Buttons that are newer than the settings file.
    #[test]
    fn new_buttons_take_their_usual_place_among_the_old_ones() {
        let old = ["home", "backForward", "reload", "tabSearch", "sidePanel", "downloads", "privateWindow", "stats"];
        let mut a = Appearance::default();
        a.toolbar_buttons.order = old.map(String::from).to_vec();
        a.sanitize();
        let order = &a.toolbar_buttons.order;
        let place = |name: &str| order.iter().position(|n| n == name).unwrap();
        assert!(order.len() == default_toolbar_order().len() && !order.contains(&"sidePanel".to_string()));
        assert!(place("home") < place("backForward") && place("backForward") < place("reload"), "{order:?}");
        assert!(place("reload") < place("capture") && place("capture") < place("stats"), "{order:?}");
        let before = a.clone();
        a.sanitize();
        assert_eq!(a, before);
    }

    #[test]
    fn the_new_tab_page_can_be_another_one() {
        let mut nt = NewTabPrefs { page: NewTabPage::Address, custom_url: "example.com/start".into(), ..Default::default() };
        nt.sanitize();
        assert_eq!(nt.address(), Some("https://example.com/start"));
        for bad in ["", "javascript:alert(1)", "file:///c:/x.html", "not a page"] {
            let mut nt = NewTabPrefs { page: NewTabPage::Address, custom_url: bad.into(), ..Default::default() };
            nt.sanitize();
            assert_eq!((nt.page, nt.address()), (NewTabPage::Own, None), "{bad}");
        }
        assert_eq!(NewTabPrefs { page: NewTabPage::Blank, ..Default::default() }.address(), None, "ours, without a view");
        // The empty page was a preset too. It wrote the same choice, so those profiles keep it.
        let old = serde_json::json!({ "version": 2, "newTab": { "page": "blank", "showLinks": false, "backgroundMode": "waves?" } });
        let old = read_config(old).new_tab;
        assert_eq!((old.page, old.show_links, old.background_mode), (NewTabPage::Blank, false, NtpBackgroundMode::Solid));
        let mut c = Config { home_page: "https://example.com/home".into(), ..Default::default() };
        assert_eq!(c.new_tab_url(), branding::internal_url("newtab"), "the Home button has its own page");
        c.new_tab = NewTabPrefs { page: NewTabPage::Address, custom_url: "https://example.org/".into(), ..Default::default() };
        assert_eq!(c.new_tab_url(), "https://example.org/");
        let mut nt = NewTabPrefs { links_columns: 7, image_blur: 99, image_position: 200, image_dim: 99, ..Default::default() };
        nt.sanitize();
        assert_eq!((nt.links_columns, nt.image_blur, nt.image_position, nt.image_dim), (6, 40, 100, 85));
    }

    #[test]
    fn search_engines_have_one_keyword_each() {
        let engine = |name: &str, keyword: &str, url: &str| KeywordEngine {
            name: name.into(),
            keyword: keyword.into(),
            url: url.into(),
        };
        let mut search = Search {
            engines: vec![
                engine("YouTube", " YT ", " https://www.youtube.com/results?search_query=%s "),
                engine("", "gh", "https://github.com/search?q=%s"),
                engine("Twice", "yt", "https://example.com/?q=%s"),
                engine("Two words", "a b", "https://example.com/?q=%s"),
                engine("Words at the end", "end", "https://example.com/?q="),
                engine("Script", "js", "javascript:alert(%s)"),
                engine("No keyword", "", "https://example.com/?q=%s"),
            ],
            ..Default::default()
        };
        search.sanitize();
        let kept: Vec<_> = search.engines.iter().map(|e| (&*e.name, &*e.keyword)).collect();
        assert_eq!(kept, [("YouTube", "yt"), ("github.com", "gh"), ("Words at the end", "end"), ("No keyword", "")]);
    }

    #[test]
    fn the_strict_level_of_an_older_version_stays_strict() {
        use crate::privacy::{PrivacyProfile, PrivacySettings};
        for (settings, relay) in [(PrivacySettings::strict(), true), (PrivacySettings::standard(), false)] {
            for version in [None, Some(2)] {
                let mut old = serde_json::json!({ "privacy": settings });
                if let Some(version) = version {
                    old["version"] = version.into();
                }
                old["privacy"].as_object_mut().unwrap().remove("webrtcRelayOnly");
                let read = read_config(old).privacy;
                assert_eq!((read.profile, read.webrtc_relay_only), (settings.profile, relay));
            }
        }
        // A choice that was made stays.
        let own = PrivacySettings { webrtc_relay_only: false, ..PrivacySettings::strict() };
        let read = read_config(serde_json::json!({ "privacy": own })).privacy;
        assert_eq!((read.profile, read.webrtc_relay_only), (PrivacyProfile::Custom, false));
    }

    #[test]
    fn the_address_of_an_older_version_becomes_one_of_the_engines() {
        let old = serde_json::json!({ "search": { "engine": "custom", "customUrl": "https://kagi.com/search?q=%s" } });
        let search = read_config(old).search;
        assert_eq!((search.engine, &*search.engine_name()), (SearchEngine::Custom, "kagi.com"));
        let names: Vec<_> = search.engines.iter().map(|e| &*e.name).collect();
        assert_eq!(names, ["kagi.com", "YouTube", "GitHub"]);
        // A person who deleted them all has none.
        assert!(read_config(serde_json::json!({ "search": { "engines": [] } })).search.engines.is_empty());
    }

    #[test]
    fn engines_of_another_browser_are_taken_over_once() {
        let engine = |name: &str, keyword: &str, url: &str| KeywordEngine {
            name: name.into(),
            keyword: keyword.into(),
            url: url.into(),
        };
        let kagi = engine("Kagi", "kagi", "https://kagi.com/search?q=%s");
        let google = engine("Google", "google.com", "https://www.google.com/search?q=%s");
        let tube = engine("Tube", "yt", "https://www.youtube.com/results?search_query=%s");
        let mut search = Search::default();
        assert_eq!(search.take_over([(&kagi, true), (&google, false), (&tube, false)]), 1);
        assert_eq!((search.engine, &*search.engine_name(), search.engines.len()), (SearchEngine::Custom, "Kagi", 3));
        assert_eq!(search.take_over([(&kagi, true), (&google, false)]), 0);
        // One that this browser has already is only chosen.
        assert_eq!(search.take_over([(&google, true)]), 1);
        assert_eq!((search.engine, search.engines.len()), (SearchEngine::Google, 3));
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
            QuickLink { title: " ".into(), url: "example.com".into(), color: None },
            QuickLink { title: "Bad".into(), url: "not a url".into(), color: None },
            QuickLink { title: "Internal".into(), url: branding::internal_url("settings"), color: None },
        ];
        c.sanitize();
        assert_eq!(c.appearance.accent_color, DEFAULT_ACCENT);
        assert_eq!(c.search.engine, SearchEngine::DuckDuckGo);
        assert_eq!(c.home_page, branding::internal_url("newtab"));
        assert_eq!(c.quick_links, vec![QuickLink { title: "example.com".into(), url: "https://example.com/".into(), color: None }]);
    }

    #[test]
    fn quick_links_are_capped() {
        let links = (0..30).map(|i| QuickLink { title: format!("{i}"), url: format!("site{i}.com"), color: None }).collect();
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

    /// #57: a private window left an empty row for a bar that it doesn't show.
    #[test]
    fn a_window_without_the_bookmarks_bar_leaves_no_room_for_it() {
        for layout in [LayoutMode::Standard, LayoutMode::Compact, LayoutMode::SidebarLeft, LayoutMode::SidebarRight] {
            for density in [Density::Comfortable, Density::Compact, Density::Spacious] {
                let look = |bookmarks_bar_mode| Appearance { layout, density, bookmarks_bar_mode, ..Default::default() };
                let (never, new_tab, always) =
                    (look(BookmarksBarMode::Never), look(BookmarksBarMode::NewTab), look(BookmarksBarMode::Always));
                let bare = never.chrome_height();
                for a in [&never, &new_tab, &always] {
                    for on_new_tab in [false, true] {
                        assert_eq!(a.of_window(false, true).chrome_height_for(on_new_tab), bare, "private: {layout:?}");
                        let bar = if a.bookmarks_bar_visible(on_new_tab) { a.bookmarks_bar_height() } else { 0 };
                        assert_eq!(a.of_window(false, false).chrome_height_for(on_new_tab), bare + bar, "{layout:?}");
                    }
                }
                assert_eq!(always.of_window(false, true).layout, layout, "only the bar is different");
                assert_eq!(always.of_window(true, false).layout, LayoutMode::Compact);
            }
        }
    }

    #[test]
    fn the_scale_of_the_interface_keeps_what_was_chosen() {
        for (saved, now) in [(90, 90), (95, 95), (100, 100), (105, 105), (110, 110), (112, 110), (120, 120), (300, 120), (0, 90)] {
            let mut a = Appearance { ui_scale: saved, ..Default::default() };
            a.sanitize();
            assert_eq!(a.ui_scale, now, "{saved}");
        }
    }

    #[test]
    fn chrome_heights_are_ordered() {
        let mut a = Appearance::default();
        let standard = a.chrome_height();
        a.layout = LayoutMode::Compact;
        let compact = a.chrome_height();
        a.density = Density::Compact;
        assert!(standard > compact && compact > a.chrome_height());
        for layout in [LayoutMode::Standard, LayoutMode::Compact, LayoutMode::SidebarLeft, LayoutMode::SidebarRight] {
            let height = |density| Appearance { layout, density, ..Default::default() }.chrome_height();
            assert!(height(Density::Compact) < height(Density::Comfortable));
            assert!(height(Density::Comfortable) < height(Density::Spacious), "{layout:?}");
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
    fn the_same_content_is_not_written_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        write_atomic(&path, b"one").unwrap();
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let set_back = || fs::File::options().write(true).open(&path).unwrap().set_modified(long_ago).unwrap();
        let written = || fs::metadata(&path).unwrap().modified().unwrap() > long_ago + std::time::Duration::from_secs(60);
        set_back();
        write_atomic(&path, b"one").unwrap();
        assert!(!written(), "nothing changed");
        write_atomic(&path, b"two").unwrap();
        assert!(written() && fs::read(&path).unwrap() == b"two", "the same length, other bytes");
        fs::remove_file(&path).unwrap();
        write_atomic(&path, b"two").unwrap();
        assert!(path.exists(), "a file that somebody removed comes back");
    }

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_config(&dir.path().join("nope.json")), Config::default());
    }

    #[test]
    fn the_first_start_after_an_update_is_known() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        assert!(!is_from_older_version(&path), "a new profile");
        for (saved, older) in [(r#"{"language":"fr"}"#, true), (r#"{"version":1}"#, true), ("{", false)] {
            fs::write(&path, saved).unwrap();
            assert_eq!(is_from_older_version(&path), older, "{saved}");
        }
        save_json(&path, &load_config(&path)).unwrap();
        assert!(!is_from_older_version(&path));
    }

    #[test]
    fn corrupt_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        fs::write(&path, "{ not json").unwrap();
        assert_eq!(load_config(&path), Config::default());
        assert!(!path.exists());
        assert!(set_aside(&path).exists());
    }

    #[test]
    fn a_file_in_another_encoding_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        // Saved by hand as "Unicode" in an old editor.
        let saved: Vec<u8> = "\u{feff}{\"language\":\"fr\"}".encode_utf16().flat_map(u16::to_le_bytes).collect();
        fs::write(&path, &saved).unwrap();
        assert_eq!(load_config(&path).language, Config::default().language);
        save_json(&path, &Config::default()).unwrap();
        assert_eq!(fs::read(set_aside(&path)).unwrap(), saved);
    }

    /// Another program holds the file for the whole start, and lets go before the first save.
    #[cfg(windows)]
    #[test]
    fn a_file_that_could_not_be_read_is_not_overwritten() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE);
        fs::write(&path, r#"{"language":"fr"}"#).unwrap();
        let held = fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap();
        assert_eq!(load_config(&path).language, Config::default().language);
        assert!(save_json(&path, &Config::default()).is_err(), "still held: nothing is written");
        drop(held);
        save_json(&path, &Config::default()).unwrap();
        assert_eq!(fs::read_to_string(set_aside(&path)).unwrap(), r#"{"language":"fr"}"#);
        assert_eq!(load_config(&path), Config::default());
        // Once: the next save has nothing to spare.
        fs::remove_file(set_aside(&path)).unwrap();
        save_json(&path, &Config::default()).unwrap();
        assert!(!set_aside(&path).exists());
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
        let path = dir.path().join(SESSION_FILE);
        let s = Session {
            place: Some(WindowPlace { left: -1450, top: 120, width: 1200, height: 800, maximized: true }),
            split: Some(SessionSplit { primary: 0, secondary: 1, ratio: 0.4, orientation: SplitOrientation::Vertical }),
            tabs: vec![
                SessionTab {
                    url: "https://a.com/".into(),
                    title: "A".into(),
                    pinned: true,
                    keep_awake: true,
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
            workspace: Some("Work".into()),
            windows: vec![Session { active_index: 2, ..Default::default() }],
            wanted: false,
        };
        save_json(&path, &s).unwrap();
        assert_eq!(load_json_or_default::<Session>(&path), s);
        // Only the marked tab says so in the file, and one saved by an older version has no mark.
        assert_eq!(std::fs::read_to_string(&path).unwrap().matches("keep_awake").count(), 1);
        let older: Session = serde_json::from_str(r#"{ "tabs": [{ "url": "https://a.com/" }] }"#).unwrap();
        assert!(!older.tabs[0].keep_awake);
    }

    #[test]
    fn toolbar_buttons_serde_and_legacy_stats_default() {
        let defaults = ToolbarButtons::default();
        assert!(!defaults.stats, "a new profile starts with fewer buttons");
        assert!(defaults.order.iter().any(|k| k == "stats"));

        let custom = ToolbarButtons {
            stats: true,
            downloads: false,
            ..Default::default()
        };
        let json = serde_json::to_string(&custom).unwrap();
        let back: ToolbarButtons = serde_json::from_str(&json).unwrap();
        assert_eq!(back, custom);

        // Who had the button before it could be hidden keeps it.
        let legacy = r#"{ "version": 2, "appearance": { "toolbarButtons": {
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
        }}}"#;
        let parsed = read_config(serde_json::from_str(legacy).unwrap()).appearance.toolbar_buttons;
        assert!(parsed.stats);
        assert!(!read_config(serde_json::json!({ "version": 2 })).appearance.toolbar_buttons.stats);
        assert!(!parsed.private_window);
    }

    #[test]
    fn a_window_comes_back_where_it_was_and_always_on_the_screen() {
        let screen = [0, 0, 1920, 1140];
        let at = |left, top, width, height| WindowPlace { left, top, width, height, maximized: false };
        for kept in [at(100, 80, 900, 700), at(-9, 0, 978, 1149), at(951, 0, 978, 1149)] {
            assert_eq!(kept.within(screen), kept, "also at the side of the screen");
        }
        assert_eq!(at(2500, 300, 900, 700).within(screen), at(1036, 300, 900, 700), "that screen is gone");
        assert_eq!(at(-3000, -900, 900, 700).within(screen), at(-16, 0, 900, 700));
        assert_eq!(at(0, 0, 3800, 2100).within(screen), at(-16, 0, 1952, 1156), "a smaller screen");
        assert_eq!(at(-1500, 50, 900, 700).within([-1920, -200, 0, 880]), at(-1500, 50, 900, 700));
        assert!(WindowPlace { maximized: true, ..at(1, 2, 900, 700) }.within(screen).maximized);

        let dir = tempfile::tempdir().unwrap();
        let file = Paths::under(dir.path()).window_file();
        assert_eq!(WindowPlace::read(&file), None);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let place = WindowPlace { maximized: true, ..at(-9, 40, 900, 700) };
        save_json(&file, &place).unwrap();
        assert_eq!(WindowPlace::read(&file), Some(place));
        for text in ["{}", r#"{"width":0,"height":700}"#, r#"{"width":900,"height":2000000000}"#, r#"{"left":2147483647,"width":900,"height":700}"#, r#"{"width":"wide","height":700}"#] {
            fs::write(&file, text).unwrap();
            assert_eq!(WindowPlace::read(&file), None, "{text}");
        }
    }
}
