//! User preferences (`config.json`) and the saved session (`session.json`).
//!
//! Both files live in the OS-standard config directory and are written
//! atomically (temp file + fsync + rename) so a crash or power loss mid-write
//! never leaves a corrupted file behind. Unknown or missing fields fall back to
//! safe defaults, so older and newer config files load without errors.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::branding;
use crate::memory::{SleepAfter, SleepPolicy};
use crate::navigation::{self, SearchEngine};
use crate::privacy::PrivacySettings;
use crate::updater::UpdatePrefs;

pub const CONFIG_FILE: &str = "config.json";
pub const SESSION_FILE: &str = "session.json";
pub const STORAGE_FILE: &str = "storage.sqlite3";
pub const CONFIG_VERSION: u32 = 1;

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
}

impl Theme {
    pub fn is_dark(self) -> bool {
        !matches!(self, Self::CleanLight)
    }

    /// Native window chrome colors `(bg_rgb, text_rgb, dark_mode)` matching `ui/shared/tokens.css`.
    pub fn window_colors(self, private: bool) -> ((u8, u8, u8), (u8, u8, u8), bool) {
        if private {
            return if self.is_dark() {
                ((0x13, 0x11, 0x1c), (0xee, 0xf1, 0xf6), true)
            } else {
                ((0xef, 0xec, 0xf8), (0x14, 0x17, 0x1f), false)
            };
        }
        match self {
            Self::DefaultDark => ((0x0d, 0x0f, 0x12), (0xee, 0xf1, 0xf6), true),
            Self::OledBlack => ((0x00, 0x00, 0x00), (0xf2, 0xf4, 0xf8), true),
            Self::Graphite => ((0x16, 0x17, 0x19), (0xf0, 0xf1, 0xf3), true),
            Self::Midnight => ((0x0a, 0x0f, 0x1a), (0xed, 0xf2, 0xfc), true),
            Self::NordDark => ((0x24, 0x29, 0x33), (0xec, 0xef, 0xf4), true),
            Self::CleanLight => ((0xf1, 0xf3, 0xf6), (0x14, 0x17, 0x1f), false),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Appearance {
    pub theme: Theme,
    pub accent_color: String,
    pub corner_style: CornerStyle,
    pub layout: LayoutMode,
    pub density: Density,
    pub show_home_button: bool,
    pub show_memory_indicator: bool,
    pub show_new_tab_badge: bool,
    pub show_bookmarks_bar: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            accent_color: DEFAULT_ACCENT.to_string(),
            corner_style: CornerStyle::default(),
            layout: LayoutMode::default(),
            density: Density::default(),
            show_home_button: false,
            show_memory_indicator: true,
            show_new_tab_badge: true,
            show_bookmarks_bar: false,
        }
    }
}

impl Appearance {
    /// Height in logical pixels of the top bar for the current layout,
    /// including the optional bookmarks bar. The chrome UI's CSS uses the
    /// exact same numbers (`ui/chrome/styles.css`).
    pub fn chrome_height(&self) -> u32 {
        let bar = match (self.layout, self.density) {
            (LayoutMode::Standard, Density::Comfortable) => 82,
            (LayoutMode::Standard, Density::Compact) => 70,
            (LayoutMode::Compact, Density::Comfortable) => 44,
            (LayoutMode::Compact, Density::Compact) => 38,
        };
        bar + if self.show_bookmarks_bar { self.bookmarks_bar_height() } else { 0 }
    }

    pub fn bookmarks_bar_height(&self) -> u32 {
        match self.density {
            Density::Comfortable => 30,
            Density::Compact => 26,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Performance {
    pub memory_saver: bool,
    pub sleep_after: SleepAfter,
    pub keep_pinned_awake: bool,
    pub hardware_acceleration: bool,
    pub restore_tabs: bool,
}

impl Default for Performance {
    fn default() -> Self {
        Self {
            memory_saver: true,
            sleep_after: SleepAfter::default(),
            keep_pinned_awake: true,
            hardware_acceleration: true,
            restore_tabs: true,
        }
    }
}

impl Performance {
    pub fn sleep_policy(&self) -> SleepPolicy {
        SleepPolicy { enabled: self.memory_saver, after: self.sleep_after, keep_pinned_awake: self.keep_pinned_awake }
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Downloads {
    /// Absolute folder for downloads. Empty = the system Downloads folder.
    pub folder: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct TabsPrefs {
    /// When closing the last tab: close the window (true) or open a fresh New Tab (false).
    pub close_window_with_last_tab: bool,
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
    pub appearance: Appearance,
    pub performance: Performance,
    pub search: Search,
    pub privacy: Privacy,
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
            appearance: Appearance::default(),
            performance: Performance::default(),
            search: Search::default(),
            privacy: Privacy::default(),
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
    /// Repair values that came from disk or from the settings page so the rest
    /// of the app can trust them.
    pub fn sanitize(&mut self) {
        self.version = CONFIG_VERSION;
        if !is_hex_color(&self.appearance.accent_color) {
            self.appearance.accent_color = DEFAULT_ACCENT.to_string();
        }
        self.appearance.accent_color.make_ascii_lowercase();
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

/// A tab as stored in `session.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionTab {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    /// Scroll position of a sleeping tab, restored when it wakes up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scroll: Option<[f64; 2]>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Session {
    pub tabs: Vec<SessionTab>,
    pub active_index: usize,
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
    pub fn resolve() -> Option<Self> {
        let dirs =
            directories::ProjectDirs::from(branding::QUALIFIER, branding::ORGANIZATION, branding::CONFIG_DIR_NAME)?;
        Some(Self {
            config_dir: dirs.config_dir().to_path_buf(),
            web_data_dir: dirs.data_local_dir().join("web-data"),
            data_dir: dirs.data_local_dir().to_path_buf(),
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
}

/// Write `bytes` to `path` atomically.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    fs::create_dir_all(dir)?;
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("data");
    let tmp = dir.join(format!(".{file_name}.tmp-{}", std::process::id()));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    if let Err(e) = fs::rename(&tmp, path) {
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
    let text = match fs::read_to_string(path) {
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
    let mut config: Config = load_json_or_default(path);
    config.sanitize();
    config
}

#[cfg(test)]
mod tests {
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
    fn session_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SESSION_FILE);
        let s = Session {
            tabs: vec![
                SessionTab {
                    url: "https://a.com/".into(),
                    title: "A".into(),
                    pinned: true,
                    scroll: Some([0.0, 840.5]),
                },
                SessionTab { url: branding::internal_url("newtab"), title: String::new(), pinned: false, scroll: None },
            ],
            active_index: 1,
        };
        save_json(&path, &s).unwrap();
        assert_eq!(load_json_or_default::<Session>(&path), s);
    }
}
