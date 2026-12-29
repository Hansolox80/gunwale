//! Sites that the person installed: each has a window of its own, without tabs and address bar, and
//! shortcuts that open it (`--app=<id>`).
//!
//! It is a page of this browser and nothing more: the same process, engine, profile and protections.
//! Nothing runs while its window is closed. The file is read when somebody asks for a site, and nothing
//! of it stays in memory.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use url::{Position, Url};

use crate::config::{Paths, each_known, known, load_json_or_default};
use crate::ipc::Shortcut;
use crate::navigation;
use crate::workspaces::clean_name;

/// More than this and the list is no help any more.
pub const LIMIT: usize = 100;
/// What a shortcut says on the command line, before the id.
pub const ARGUMENT: &str = "--app=";
const ID_LENGTH: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct WebApp {
    #[serde(deserialize_with = "known")]
    pub id: String,
    #[serde(deserialize_with = "known")]
    pub name: String,
    /// Where it starts.
    #[serde(deserialize_with = "known")]
    pub url: String,
    /// The files that open it, to remove them with it.
    #[serde(deserialize_with = "each_known")]
    pub shortcuts: Vec<PathBuf>,
    /// The colour that the site's manifest chose for its bar (`#rrggbb`).
    #[serde(deserialize_with = "known", skip_serializing_if = "Option::is_none")]
    pub theme_color: Option<String>,
    /// The colour behind the site before it draws (`#rrggbb`), from its manifest.
    #[serde(deserialize_with = "known", skip_serializing_if = "Option::is_none")]
    pub background_color: Option<String>,
}

/// What `apps.json` has, in the order they were installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct WebApps {
    #[serde(deserialize_with = "each_known")]
    pub list: Vec<WebApp>,
}

/// An id comes from the command line and names a file: letters of a number, and nothing else.
pub fn is_id(text: &str) -> bool {
    text.len() == ID_LENGTH && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Only what a secure connection brought, or this computer: the window shows no padlock.
pub fn can_install(url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| match url.scheme() {
        "https" => url.host().is_some(),
        "http" => crate::outside::is_local(&url),
        _ => false,
    })
}

impl WebApp {
    /// The colour of the bar of its window: the one that the manifest chose for the bar, or the
    /// one behind the page when there is none. Only `#rrggbb`, also in a file written by hand.
    pub fn bar_color(&self) -> Option<&str> {
        [self.theme_color.as_deref(), self.background_color.as_deref()]
            .into_iter()
            .flatten()
            .find(|colour| crate::config::parse_hex_rgb(colour).is_some())
    }

    /// The address that the window has to show: the page is not of the site that was installed, or did
    /// not come over a secure connection. The bar has no other sign of it.
    pub fn stranger(&self, url: &str) -> Option<String> {
        let site = |url: &str| {
            let url = Url::parse(url).ok()?;
            let host = url.host_str()?;
            let host = host.strip_prefix("www.").unwrap_or(host).to_string();
            Some((url.scheme().to_string(), host, url.port_or_known_default()))
        };
        if site(url).is_some_and(|s| Some(s) == site(&self.url)) {
            return None;
        }
        let url = Url::parse(url).ok()?;
        // One of our own pages has no host of this kind, and says itself what it is.
        url.host_str().filter(|_| matches!(url.scheme(), "http" | "https"))?;
        let host = &url[Position::BeforeHost..Position::AfterPort];
        Some(if url.scheme() == "https" { host.to_string() } else { format!("http://{host}") })
    }

    /// Removes its shortcuts, and only files of that kind.
    pub fn remove_shortcuts(&self) {
        for file in self.shortcuts.iter().filter(|f| f.is_absolute() && f.extension().is_some_and(|e| e == "lnk")) {
            if let Err(e) = std::fs::remove_file(file)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!("a shortcut was not removed: {e}");
            }
        }
    }
}

impl WebApps {
    pub fn load(paths: &Paths) -> Self {
        let mut apps: Self = load_json_or_default(&paths.apps_file());
        apps.list.retain(|a| is_id(&a.id));
        apps
    }

    pub fn find(&self, id: &str) -> Option<&WebApp> {
        self.list.iter().find(|a| a.id == id && is_id(id) && can_install(&a.url))
    }

    /// `seed`: a random number, which becomes the id. `None` when there is no name, no room, or the
    /// address can't be one.
    pub fn install(&mut self, name: &str, url: &str, seed: u64) -> Option<&mut WebApp> {
        let (name, id) = (clean_name(name), format!("{seed:016x}"));
        let url = navigation::without_credentials(url).into_owned();
        let taken = self.list.iter().any(|a| a.id == id);
        if name.is_empty() || !can_install(&url) || self.list.len() >= LIMIT || taken {
            return None;
        }
        self.list.push(WebApp { id, name, url, shortcuts: Vec::new(), ..Default::default() });
        self.list.last_mut()
    }

    pub fn remove(&mut self, id: &str) -> Option<WebApp> {
        let at = self.list.iter().position(|a| a.id == id)?;
        Some(self.list.remove(at))
    }
}

/// Where the picture of its shortcuts is. The desktop reads it as long as they exist.
pub fn icon_file(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.ico"))
}

/// The same picture as a PNG: the bar and the taskbar button of its window read it.
pub fn preview_file(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.png"))
}

/// The picture of an installed app as PNG: its preview, or the `.ico` of an older install turned
/// into one.
pub fn icon_png(dir: &Path, id: &str) -> Option<Vec<u8>> {
    if let Ok(png) = std::fs::read(preview_file(dir, id)) {
        return Some(png);
    }
    let bytes = std::fs::read(icon_file(dir, id)).ok()?;
    let picture = image::load_from_memory(&bytes).ok()?.into_rgba8();
    let mut out = Vec::new();
    picture.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

/// The commands that make sense in a window with one page and no address bar.
pub fn has_command(command: Shortcut) -> bool {
    use Shortcut as S;
    matches!(
        command,
        S::CloseTab
            | S::CloseWindow
            | S::Reload
            | S::Back
            | S::Forward
            | S::ToggleFullscreen
            | S::Find
            | S::ZoomIn
            | S::ZoomOut
            | S::ZoomReset
            | S::Print
            | S::MuteTab
            | S::CapturePage
            | S::Escape
            // These open in a normal window.
            | S::NewTab
            | S::NewPrivateWindow
            | S::OpenDownloads
            | S::OpenSettings
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(url: &str) -> WebApp {
        WebApp { url: url.into(), ..Default::default() }
    }

    #[test]
    fn only_a_secure_site_can_be_installed() {
        for url in ["https://mail.test/", "http://localhost:8080/", "http://127.0.0.1/"] {
            assert!(can_install(url), "{url}");
        }
        for url in
            ["http://mail.test/", "file:///etc/passwd", "javascript:alert(1)", "data:text/html,x", "", "https://"]
        {
            assert!(!can_install(url), "{url}");
        }
        assert!(!can_install(&crate::branding::internal_url("settings")));
    }

    #[test]
    fn an_id_is_a_number_and_never_a_path() {
        let mut apps = WebApps::default();
        let id = apps.install("  Mail\u{202e} ", "https://me:secret@mail.test/inbox", 0xab).unwrap().id.clone();
        assert_eq!(id, "00000000000000ab");
        let found = apps.find(&id).unwrap();
        assert_eq!((found.name.as_str(), found.url.as_str()), ("Mail", "https://mail.test/inbox"));
        for wrong in ["", "../../x", "00000000000000AB", "00000000000000ab ", "é00000000000000"] {
            assert!(!is_id(wrong) && apps.find(wrong).is_none(), "{wrong}");
        }
        assert!(apps.install("Mail", "https://mail.test/", 0xab).is_none(), "the id is taken");
        assert!(apps.install(" \u{200f} ", "https://mail.test/", 1).is_none(), "no name");
        assert!(apps.install("Mail", "http://mail.test/", 1).is_none(), "not secure");
        assert!(apps.remove("1").is_none());
        assert_eq!(apps.remove(&id).unwrap().id, id);
        assert!(apps.list.is_empty());
    }

    #[test]
    fn a_file_written_by_hand_opens_no_local_file() {
        let json = r#"{"list":[{"id":"00000000000000ab","name":"x","url":"file:///etc/passwd"},7,
            {"id":"00000000000000ac","name":"y","url":"https://y.test/","shortcuts":[3,"/a.lnk"]}]}"#;
        let apps: WebApps = serde_json::from_str(json).unwrap();
        assert!(apps.find("00000000000000ab").is_none());
        assert_eq!(apps.find("00000000000000ac").unwrap().shortcuts.last(), Some(&PathBuf::from("/a.lnk")));
    }

    #[test]
    fn colours_of_a_manifest_are_kept_and_old_files_still_open() {
        let json = r##"{"list":[
            {"id":"00000000000000ab","name":"x","url":"https://x.test/","themeColor":"#112233","backgroundColor":"#aabbcc"},
            {"id":"00000000000000ac","name":"y","url":"https://y.test/"}]}"##;
        let apps: WebApps = serde_json::from_str(json).unwrap();
        let x = apps.find("00000000000000ab").unwrap();
        assert_eq!((x.bar_color(), x.background_color.as_deref()), (Some("#112233"), Some("#aabbcc")));
        let y = apps.find("00000000000000ac").unwrap();
        assert_eq!((y.theme_color.as_deref(), y.background_color.as_deref(), y.bar_color()), (None, None, None));
        let written = serde_json::to_value(y).unwrap();
        assert!(written.get("themeColor").is_none() && written.get("backgroundColor").is_none());
        let fallback = WebApp { background_color: Some("#aabbcc".into()), ..Default::default() };
        assert_eq!(fallback.bar_color(), Some("#aabbcc"));
    }

    #[test]
    fn a_page_of_another_site_shows_its_address() {
        let mail = app("https://www.mail.test/inbox");
        assert_eq!(mail.stranger("https://mail.test/other?a=1"), None);
        assert_eq!(mail.stranger("https://login.test:444/a").as_deref(), Some("login.test:444"));
        assert_eq!(mail.stranger("https://mail.test.evil.test/").as_deref(), Some("mail.test.evil.test"));
        assert_eq!(mail.stranger("https://sub.mail.test/").as_deref(), Some("sub.mail.test"));
        assert_eq!(mail.stranger("http://mail.test/").as_deref(), Some("http://mail.test"));
        assert_eq!(mail.stranger("https://me:x@login.test/").as_deref(), Some("login.test"));
        assert_eq!(mail.stranger("about:blank"), None);
    }

    #[test]
    fn only_shortcuts_are_removed() {
        let dir = std::env::temp_dir().join(format!("apps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (link, other) = (dir.join("a.lnk"), dir.join("a.txt"));
        for file in [&link, &other] {
            std::fs::write(file, "x").unwrap();
        }
        WebApp { shortcuts: vec![link.clone(), other.clone(), "b.lnk".into()], ..Default::default() }
            .remove_shortcuts();
        assert!(!link.exists() && other.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn its_window_has_no_command_for_tabs() {
        assert!(has_command(Shortcut::Reload) && has_command(Shortcut::CloseTab));
        for command in [Shortcut::ToggleSidebar, Shortcut::FocusAddressBar, Shortcut::Home, Shortcut::ReopenClosedTab] {
            assert!(!has_command(command), "{command:?}");
        }
    }

    #[test]
    fn an_older_app_icon_is_still_its_picture() {
        let dir = std::env::temp_dir().join(format!("icons-{}", crate::favicons::new_key()));
        std::fs::create_dir_all(&dir).unwrap();
        let id = "00000000000000ab";
        let picture = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(picture)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        assert!(icon_png(&dir, id).is_none());
        std::fs::write(icon_file(&dir, id), crate::favicons::to_ico(&png).unwrap()).unwrap();
        let from_ico = icon_png(&dir, id).unwrap();
        assert_eq!(image::load_from_memory(&from_ico).unwrap().width(), 4);
        std::fs::write(preview_file(&dir, id), &png).unwrap();
        assert_eq!(icon_png(&dir, id).unwrap(), png);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
