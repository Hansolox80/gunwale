//! Whatever text comes from outside (addresses, headers, imported files, lists, damaged files of the
//! profile), nothing panics: release builds end the program when something does. The texts are made
//! at random from pieces that mean something to one of the readers, always the same ones.

use std::collections::{BTreeMap, HashSet};

use gunwale::adblock::{self, ContentFilter, ResourceType, RuleEngine};
use gunwale::config::{Config, KeywordEngine, Search, Session, read_config};
use gunwale::ipc::{self, Capability};
use gunwale::vault::{PasswordEntry, Vault};
use gunwale::{
    autocomplete, autofill, downloads, favicons, migration, navigation, page_scripts, privacy, protocol,
    release_notes, startup, tabs, updater, userscripts, vault,
};

/// Numbers that look random and are the same in every run (xorshift).
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn of<'a, T: ?Sized>(&mut self, list: &[&'a T]) -> &'a T {
        list[self.below(list.len())]
    }

    fn text(&mut self, longest: usize) -> String {
        let mut text = String::new();
        for _ in 0..self.below(longest) {
            match self.below(12) {
                0 => text.push(char::from_u32(self.below(0x3000) as u32).unwrap_or('\u{fffd}')),
                1 => text.push_str(&self.of(PIECES).repeat(self.below(5))),
                2 => text.push_str(&self.below(100_000).to_string()),
                _ => text.push_str(self.of(PIECES)),
            }
        }
        text
    }

    /// The same bytes with some of them changed, taken away or repeated.
    fn damage(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut bytes = bytes.to_vec();
        for _ in 0..1 + self.below(6) {
            if bytes.is_empty() {
                break;
            }
            let at = self.below(bytes.len());
            match self.below(4) {
                0 => bytes.truncate(at),
                1 => drop(bytes.drain(at..(at + self.below(40)).min(bytes.len()))),
                2 => bytes[at] = self.next() as u8,
                _ => bytes[at] ^= 1 << self.below(8),
            }
        }
        bytes
    }
}

const PIECES: &[&str] = &[
    "https://", "http://", "HTTPS://", "wss://", "ftp://", "file:///", "data:", "javascript:", "gunwale://", "://", ":", "/", "//", "\\",
    "?", "#", "@", "&", "=", "%", "%2", "%C3", "%C3%A9", "%00", "%zz", "+", ".", "..", "-", "_", "~", "*", "|", "||", "^", "$", "!", "@@", "##",
    "#@#", "$third-party", "$domain=", "a", "b", "example.com", "www.", "co.uk", "com.br", "xn--", "xn--p1ai", "localhost", "127.0.0.1", "[::1]",
    "[", "]", "(", ")", "{", "}", "<", ">", "\"", "'", "`", ",", ";", " ", "\t", "\r", "\n", "\r\n", "\0", "\u{1b}", "é", "ã", "ß", "İ", "漢", "字", "🚢",
    "👩‍👩‍👧", "e\u{301}", "\u{202e}", "\u{200f}", "\u{feff}", "\u{fffd}", "<DT>", "<DL><p>", "</DL><p>", "<H3 ADD_DATE=\"", "<H3>", "</H3>", "<A HREF=\"",
    "\">", "</A>", "&amp;", "&#", "&#x", "&#x1F6A2;", "&lt", "attachment; ", "filename=", "filename*=", "UTF-8''", "ISO-8859-1''", "=?UTF-8?B?",
    ".tar.gz", ".exe", "con", "NUL", "[ZoneTransfer]", "- ", "# ", "## ", "**", "<!-- pt-BR", "-->", "url,username,password\n", "=1+1", "utm_source=",
    "fbclid=", "url=", "q=", "%s", "null", "true", "-1", "1e999", "0", "settings", "history", "error", "newtab", "image/svg+xml", ";base64,", "<svg",
    "<script>", " onload=", "</svg>", "rel=\"icon\"", "v1.0.0-beta.8", "1.0.0", ".git", "?key=", "\u{2028}", "ＡＢＣ", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
];

fn many(seed: u64, times: usize, mut check: impl FnMut(&mut Random)) {
    let mut random = Random(seed);
    for _ in 0..times {
        check(&mut random);
    }
}

#[test]
fn addresses() {
    many(1, 6_000, |r| {
        let (a, b) = (r.text(9), r.text(9));
        let keyword = a.split_whitespace().next().unwrap_or_default().to_lowercase();
        let search = Search {
            engine: navigation::SearchEngine::Custom,
            custom_url: b.clone(),
            engines: vec![KeywordEngine { keyword, url: b.clone(), ..Default::default() }],
        };
        for text in [a.as_str(), b.as_str()] {
            if let Some(navigation::OmniboxTarget::Url(url)) = navigation::resolve_input(text, &search) {
                assert!(navigation::resolve_input(&url, &search).is_some(), "{url:?}");
            }
            let bare = navigation::without_credentials(text);
            assert_eq!(navigation::without_credentials(&bare), bare, "{text:?}");
            let shown = protocol::to_display_url(text);
            assert_eq!(protocol::to_display_url(&shown), shown, "{text:?}");
            // A page of ours that can't exist loads as another one that doesn't.
            let back = protocol::to_display_url(&protocol::to_load_url(&shown));
            assert!(back == shown || protocol::is_internal(&back), "{text:?}: {shown:?}, then {back:?}");
            let stripped = privacy::strip_tracking_params(text);
            assert_eq!(privacy::strip_tracking_params(&stripped), stripped, "{text:?}");
            assert_eq!(navigation::host_of(&stripped), navigation::host_of(text), "{text:?}");

            navigation::lower_host(text);
            navigation::can_open(text);
            navigation::is_blocked_port(text);
            navigation::webkit_refuses(text);
            navigation::security_of(text);
            navigation::is_valid_custom_template(text);
            navigation::search_url(&search, text);
            navigation::whole_address(text, &a);
            navigation::is_local_host(text);
            protocol::page_of(text);
            protocol::favicon_key_of(text);
            protocol::loads_in_internal_view(text);
            adblock::is_ad_click_url(text);
            adblock::extract_clean_redirect_target(text);
            adblock::AdBlocker::site_key(text);
            ResourceType::guess_from_url(text);
            privacy::normalize_host(text);
            privacy::https_upgrade_target(text, true, &HashSet::new(), &BTreeMap::new());
            autofill::normalize_origin(text);
            favicons::default_quicklink_icon(text);
            favicons::collect_lookup_origins(text, &mut HashSet::new());
            autocomplete::Typed::parse(text);
            startup::sanitize_startup_pages(&[text.to_string()]);
        }
        navigation::is_within_site(&a, &b);
        navigation::is_same_page(&a, &b);
        adblock::same_site(&a, &b);
        privacy::referrer_for_navigation(&a, &b, true);
        autofill::origin_matches(&a, &b);
        userscripts::pattern_matches(&a, &b);
    });
}

/// A website is never taken for a page of ours, whatever its address looks like.
#[test]
fn websites_stay_websites() {
    many(2, 4_000, |r| {
        let site = format!("https://{}.{}/{}", r.of(&["gunwale", "a", "settings", "gunwale.settings"]), r.of(&["com", "netlify.app", "invalid.com"]), r.text(5));
        if url::Url::parse(&site).is_ok() {
            assert!(!protocol::is_internal(&site), "{site:?}");
            assert_eq!(Capability::of(ipc::Source::Tab(1), &site), Capability::Web, "{site:?}");
        }
    });
}

#[test]
fn names_of_files() {
    many(3, 6_000, |r| {
        let (header, url) = (r.text(12), r.text(8));
        for name in [
            downloads::sanitize_file_name(&header),
            downloads::file_name_from_url(&url),
            downloads::file_name_for_response(&header, &url),
        ] {
            let bad = |c: char| c.is_control() || downloads::is_direction_mark(c) || "/\\<>:\"|?*".contains(c);
            assert!(name.len() <= 200 && !name.contains(bad), "{header:?} {url:?}: {name:?}");
            assert!(!name.ends_with(['.', ' ']) && !name.starts_with('.'), "{header:?} {url:?}: {name:?}");
            // Empty: the header has no name, and the caller asks further.
            assert!(name.is_empty() || downloads::sanitize_file_name(&name) == name, "{header:?} {url:?}");
        }
        assert!(!downloads::file_name_from_url(&url).is_empty());
        downloads::file_name_from_disposition(&header);
        downloads::lost_letters(&header);
        downloads::download_dir(&header);
    });
}

#[test]
fn imported_files() {
    many(4, 2_000, |r| {
        let text = r.text(60);
        for bookmark in migration::import_netscape_html(&text) {
            assert!(!bookmark.url.is_empty(), "{text:?}");
        }
        migration::import_netscape_html_tree(&text);
        let _ = migration::parse_chromium_bookmarks_json(&text);
        let _ = migration::import_portable_json(&text);
        vault::parse_passwords_csv(&text);
        vault::derive_last4(&text);
        vault::detect_card_brand(&text);
        release_notes::read(&text);
        updater::is_newer("1.0.0", &text);
        updater::parse_github_release(&text, "1.0.0", None);
        let release = serde_json::json!([{ "tag_name": r.text(3), "body": text, "html_url": r.text(4), "prerelease": true, "assets": [] }]);
        updater::parse_github_releases_list(&release.to_string(), "1.0.0-beta.7", updater::UpdateChannel::default(), None);
    });
}

/// What the vault writes as CSV comes back the same, also what a spreadsheet would take for a formula.
#[test]
fn passwords_survive_a_csv() {
    let dir = tempfile::tempdir().unwrap();
    many(5, 12, |r| {
        let path = dir.path().join(format!("{}.sqlite3", r.next()));
        let other = dir.path().join(format!("{}.sqlite3", r.next()));
        let (from, to) = (Vault::open_with_key(&path, [7; 32]).unwrap(), Vault::open_with_key(&other, [8; 32]).unwrap());
        let mut given = Vec::new();
        for n in 0..6 {
            // A CSV has no way to tell one line end from another.
            let mut field = || r.text(9).replace(['\0', '\r'], "").trim().to_string();
            let entry = PasswordEntry {
                origin: format!("https://site{n}.example"),
                username: field(),
                password: format!("{}x", field()),
                note: field(),
                ..Default::default()
            };
            from.save_password(&entry).unwrap();
            given.push((entry.origin, entry.username, entry.password, entry.note));
        }
        let csv = from.export_passwords_csv().unwrap();
        to.import_passwords_csv(&csv).unwrap().expect("a file of ours");
        let mut got: Vec<_> =
            to.list_passwords().unwrap().into_iter().map(|e| (e.origin, e.username, e.password, e.note)).collect();
        got.sort();
        assert_eq!(got, given, "{csv}");
    });
}

#[test]
fn pictures_of_sites() {
    let mut png = Vec::new();
    image::RgbaImage::new(24, 24).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><path d="M0 0h8v8z" fill="#fff"/></svg>"##;
    many(6, 600, |r| {
        for good in [png.as_slice(), svg] {
            let bytes = r.damage(good);
            for kind in ["image/png", "image/svg+xml", "image/x-icon", "", "text/html"] {
                favicons::process(kind, &bytes);
            }
        }
        let text = r.text(10);
        favicons::decode_data_url(&format!("data:{text}"));
        favicons::choose_icon_url(&r.text(5), &text);
        if let Some(clean) = favicons::sanitize_svg(format!("<svg>{text}</svg>").as_bytes()) {
            let clean = String::from_utf8_lossy(&clean).to_ascii_lowercase();
            assert!(!clean.contains("<script") && !clean.contains(" onload="), "{text:?}: {clean}");
        }
    });
}

/// The browser reads these at every start: a damaged one must not keep it from opening.
#[test]
fn damaged_files_of_the_profile() {
    let rules = "||ads.example^\n||track.example^$third-party\n@@||ok.example^\n##.ad\nsite.example##.promo\n/banner/*$image\n";
    let good = RuleEngine::from_rules(rules).to_bytes();
    let page = "https://site.example/";
    let mut read = 0;
    many(7, 800, |r| {
        if let Some(engine) = RuleEngine::from_bytes(&r.damage(&good)) {
            read += 1;
            for url in ["https://ads.example/a.js", "https://a.track.example/x?banner/1", "https://ok.example/"] {
                engine.should_block(url, page, ResourceType::Script);
            }
            engine.cosmetic_rules_for(page);
            engine.cosmetic_rules_for_elements(page, &["ad".into()], &["x".into()]);
        }
    });
    println!("{read} damaged snapshots were read");

    let config = serde_json::to_string(&Config::default()).unwrap();
    let session = r#"{"tabs":[{"url":"https://a.example/","title":"A","pinned":true}],"active":0,"groups":[]}"#;
    many(8, 1_000, |r| {
        let bytes = r.damage(config.as_bytes());
        if let Ok(json) = serde_json::from_slice(&bytes) {
            let read = serde_json::to_value(read_config(json)).unwrap();
            assert_eq!(serde_json::to_value(read_config(read.clone())).unwrap(), read, "read twice, it is the same");
        }
        let _ = serde_json::from_slice::<Session>(&r.damage(session.as_bytes()));
    });
}

/// Every setting with a value of another kind: the others stay, and the result is a valid one.
#[test]
fn settings_with_strange_values() {
    fn paths(value: &serde_json::Value, at: &str, out: &mut Vec<String>) {
        if let serde_json::Value::Object(map) = value {
            for (key, value) in map {
                let path = format!("{at}/{key}");
                paths(value, &path, out);
                out.push(path);
            }
        }
    }
    let good = serde_json::to_value(Config::default()).unwrap();
    let mut all = Vec::new();
    paths(&good, "", &mut all);
    assert!(all.len() > 100);
    let mut random = Random(9);
    for (n, path) in all.iter().enumerate() {
        let strange = match n % 6 {
            0 => serde_json::Value::Null,
            1 => serde_json::json!(-1),
            2 => serde_json::json!(1e300),
            3 => serde_json::json!(random.text(9)),
            4 => serde_json::json!([random.text(5), 7, null]),
            _ => serde_json::json!({ random.text(3): random.text(5) }),
        };
        let mut json = good.clone();
        *json.pointer_mut(path).unwrap() = strange.clone();
        let read = serde_json::to_value(read_config(json)).unwrap();
        assert_eq!(serde_json::to_value(read_config(read.clone())).unwrap(), read, "{path} = {strange}");
    }
}

#[test]
fn rules_that_people_write() {
    many(10, 300, |r| {
        let (rules, own) = (r.text(40), r.text(12));
        let engine = RuleEngine::from_rules_with_custom(&rules, &own, true);
        let (url, page) = (r.text(6), "https://site.example/a");
        engine.should_block(&url, page, ResourceType::Script);
        engine.should_block("https://example.com/a?b=c", &url, ResourceType::Image);
        if let Some((css, count)) = engine.cosmetic_rules_for(page) {
            assert_eq!(css.matches("{ display: none !important; }").count(), count, "{rules:?} {own:?}");
            assert_eq!(css.matches('{').count(), css.matches('}').count(), "{css}");
        }
        engine.cosmetic_rules_for_elements(page, &[r.text(3), "a".into()], &[r.text(3)]);
        for list in adblock::content_blocker_lists(&rules, &own, 1_000) {
            serde_json::from_str::<serde_json::Value>(&list).unwrap_or_else(|e| panic!("{e}: {list}"));
        }
    });
}

#[test]
fn answers_of_pages() {
    many(11, 3_000, |r| {
        let text = r.text(12);
        page_scripts::parse_find(&text);
        page_scripts::parse_hidden(&text);
        page_scripts::parse_block_probe(&text);
        page_scripts::parse_sleep_probe(&text);
        page_scripts::parse_string(&text);
        let quoted = page_scripts::js_string(&text);
        assert_eq!(serde_json::from_str::<String>(&quoted).unwrap(), text);
        assert!(!quoted.contains(['\r', '\n']), "{quoted}");
        for cap in [Capability::Chrome, Capability::Web, Capability::Settings, Capability::Overlay] {
            let _ = ipc::authorize(cap, &text, None);
            let _ = ipc::authorize(cap, &format!("{{\"cmd\":{quoted}}}"), Some("x"));
        }
        ipc::TabAction::parse_menu_id(&text);
        let max = r.below(40);
        let cut = tabs::cut(&text, max);
        assert!(cut.len() <= max && text.starts_with(cut));
    });
}
