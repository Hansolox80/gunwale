//! A page that was saved with its scripts, so that it can be used and edited later.
//!
//! What runs here is code of a website, and nobody may trust it:
//!
//! * it is saved only when the person asks ([`Keep::Scripts`]), and runs only after a click;
//! * it has a host of its own (`protocol::SAVED_HOST`), and a sandbox takes even that origin away, so it
//!   can't reach our page around it, another saved page or a message of ours;
//! * its policy (`protocol::saved_run_csp`) lets it load nothing but the files that were saved with it;
//! * scripts are kept as plain text: at any other address of ours they can't run.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::string_slice,
        clippy::cast_possible_truncation,
        clippy::wildcard_enum_match_arm
    )
)]

use serde::{Deserialize, Serialize};
use url::Url;

use super::css;
use super::page::{Hash, hash_of, hex};
use super::store::from_hex;

/// The most that all texts of one page may take together, in bytes.
pub const MOST_TEXT: usize = 10 * 1024 * 1024;
/// The largest file that can be edited, in bytes.
pub const MOST_EDITED: usize = 2 * 1024 * 1024;

/// What the person wants to keep of a page.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Keep {
    /// How it looks: text, style and pictures. Nothing in it runs.
    #[default]
    Look,
    /// Also the page as its server sent it, with its scripts.
    Scripts,
}

/// What a file is for its page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Role {
    Document,
    Script,
    Style,
    Picture,
    Font,
}

impl Role {
    pub const ALL: [Self; 5] = [Self::Document, Self::Script, Self::Style, Self::Picture, Self::Font];

    /// Its number in the file. It never changes.
    pub const fn number(self) -> i64 {
        match self {
            Self::Document => 0,
            Self::Script => 1,
            Self::Style => 2,
            Self::Picture => 3,
            Self::Font => 4,
        }
    }

    pub fn of(number: i64) -> Option<Self> {
        Self::ALL.into_iter().find(|role| role.number() == number)
    }

    /// Whether it is a text that the person can edit.
    pub const fn is_text(self) -> bool {
        match self {
            Self::Document | Self::Script | Self::Style => true,
            Self::Picture | Self::Font => false,
        }
    }

    /// The type that the page gets it as. `kept`: the one in the store, where a script is plain text.
    pub fn served_as(self, kept: &str) -> &str {
        match self {
            Self::Document => "text/html; charset=utf-8",
            Self::Script => "text/javascript; charset=utf-8",
            Self::Style => "text/css; charset=utf-8",
            Self::Picture | Self::Font => kept,
        }
    }
}

/// One file of a page that was saved with its scripts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveFile {
    pub url: String,
    pub role: Role,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

impl LiveFile {
    pub fn text(url: &str, role: Role, bytes: Vec<u8>) -> Self {
        Self { url: url.to_string(), role, mime: "text/plain", bytes }
    }
}

/// A file as the page of the Time Machine lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub n: i64,
    /// Clean: without the keys that an address can hold.
    pub url: String,
    pub role: Role,
    pub size: i64,
    pub edited: bool,
}

/// A file as the running page gets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Served {
    pub role: Role,
    pub mime: String,
    pub bytes: Vec<u8>,
}

/// Where a file of a saved page is: `/<hash of the snapshot>/https/<host>/<path>?<query>`. The address
/// on the internet is in it whole, so an address without a host leads to the right file by itself.
///
/// The hash and not the number of the snapshot: there is chance in it, so a page can't guess the ones of
/// other pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub snapshot: Hash,
    pub url: String,
}

impl Place {
    pub fn new(snapshot: Hash, url: &str) -> Option<Self> {
        let mut url = Url::parse(url).ok().filter(|url| matches!(url.scheme(), "http" | "https"))?;
        url.set_fragment(None);
        // A login in an address is no part of the place.
        url.set_username("").ok()?;
        url.set_password(None).ok()?;
        Some(Self { snapshot, url: url.into() })
    }

    /// `path` as the engine asks for it, with its query.
    pub fn parse(path: &str) -> Option<Self> {
        let (snapshot, rest) = path.strip_prefix('/')?.split_once('/')?;
        let (scheme, rest) = rest.split_once('/')?;
        if !matches!(scheme, "http" | "https") || rest.is_empty() || rest.starts_with('/') {
            return None;
        }
        Self::new(from_hex(snapshot)?, &format!("{scheme}://{rest}"))
    }

    pub fn path(&self) -> String {
        format!("/{}/{}", hex(&self.snapshot), self.url.replacen("://", "/", 1))
    }

    /// The store finds a file by this, so that it doesn't keep the keys in an address.
    pub fn key(&self) -> Hash {
        hash_of(self.url.as_bytes())
    }
}

/// The key of a file by its address alone.
pub fn key_of(url: &str) -> Option<Hash> {
    Place::new([0; 32], url).map(|place| place.key())
}

/// The style sheet with the addresses that its files have here. One that wasn't saved leads nowhere.
pub fn style(text: &str, place: &Place) -> String {
    css::clean(text, &place.url, false, &|url| {
        // The part of a drawing that is meant is no part of the place.
        let part = url.find('#').and_then(|at| url.get(at..)).unwrap_or_default();
        Some(Place::new(place.snapshot, url)?.path() + part)
    })
}

/// The page that puts the saved one together: `timemachine_run.js` reads the text and writes it again
/// with the addresses that its files have here. As JSON, and without a `<`, no text can end the element.
pub fn document(html: &str) -> String {
    let text = serde_json::Value::from(html).to_string().replace('<', "\\u003c");
    format!(
        "<!DOCTYPE html><meta charset=\"utf-8\"><script type=\"application/json\" id=\"saved\">{text}</script><script src=\"/run.js\"></script>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_goes_there_and_back() {
        for url in ["https://a.example/", "http://a.example:8080/x/y.js?v=1&w=a/b", "https://a.example/a%20b/%C3%A9.css"] {
            let place = Place::new([7; 32], url).unwrap();
            assert_eq!(place.url, url);
            assert_eq!(Place::parse(&place.path()), Some(place), "{url}");
        }
        let plain = Place::new([7; 32], "https://me:secret@a.example/x#part").unwrap();
        assert_eq!(plain.url, "https://a.example/x");
        assert_eq!(key_of("https://a.example/x#other"), Some(plain.key()));
        assert_ne!(key_of("https://a.example/x?2"), Some(plain.key()));
    }

    #[test]
    fn what_is_no_place() {
        let hash = "07".repeat(32);
        for bad in [
            String::new(),
            "/".into(),
            "/run.js".into(),
            "/12/https/a.example/".into(),
            format!("/{hash}"),
            format!("/{hash}/https"),
            format!("/{hash}/https/"),
            format!("/{hash}/https//a.example"),
            format!("/{hash}/file/c:/x"),
            format!("/{hash}/javascript/alert(1)"),
            format!("{hash}/https/a.example/"),
        ] {
            assert_eq!(Place::parse(&bad), None, "{bad}");
        }
        assert_eq!(Place::new([0; 32], "data:text/plain,x"), None);
    }

    #[test]
    fn every_role_has_its_number() {
        for role in Role::ALL {
            assert_eq!(Role::of(role.number()), Some(role));
        }
        assert_eq!((Role::of(5), Role::of(-1)), (None, None));
        // A file that a page asks for as a picture never comes as a script.
        assert_eq!(Role::Picture.served_as("image/png"), "image/png");
        assert_eq!(LiveFile::text("https://a.example/x.js", Role::Script, Vec::new()).mime, "text/plain");
    }

    #[test]
    fn a_text_can_not_leave_its_element() {
        let html = "<p>\"</script><script>alert(1)</script><!--\\";
        let page = document(html);
        assert_eq!(page.matches("<script").count(), 2, "only ours: {page}");
        let text = page.split("id=\"saved\">").nth(1).unwrap().split("</script>").next().unwrap();
        assert_eq!(serde_json::from_str::<String>(text).unwrap(), html);
    }

    #[test]
    fn a_style_asks_only_for_saved_files() {
        let place = Place::new([1; 32], "https://a.example/css/x.css").unwrap();
        let text = style("@import 'y.css';a{background:url(/i.png)}b{src:url(https://cdn.example/f.woff2?a=1)}i{mask:url(/s.svg#sail)}", &place);
        let root = format!("/{}/https", hex(&[1; 32]));
        assert!(text.contains(&format!("url(\"{root}/a.example/i.png\")")), "{text}");
        assert!(text.contains(&format!("url(\"{root}/cdn.example/f.woff2?a=1\")")), "{text}");
        assert!(text.contains(&format!("url(\"{root}/a.example/s.svg#sail\")")), "{text}");
        assert!(!text.contains("import") && !text.contains("://"), "{text}");
    }
}
