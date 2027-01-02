//! What an extension says about itself: its name, what it may do, and which of its files the browser
//! has to know. The copy that the engine gets says who it is and starts our part of it (`compat.js`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::package::MANIFEST;
use crate::workspaces::clean_name;
use crate::{favicons, owner_only};

/// Before it is parsed. The longest known ones have some 100 KB.
const MAX_MANIFEST: u64 = 1 << 20;
const MAX_MESSAGES: u64 = 4 << 20;
const MAX_ICON: u64 = 4 << 20;
/// How many names of one kind the person is shown. The rest is counted.
const SHOWN: usize = 12;

/// One thing that an extension may do, exactly as its manifest says it. Two of them are the same only
/// when every letter is: a right that is written in another way is a new one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Right {
    /// A part of the browser.
    Api(String),
    /// All that these sites can, from anywhere in the extension.
    Site(String),
    /// A script of the extension in the pages of these sites. The second text stands for what it
    /// leaves out, and is empty for nothing.
    Script(String, String),
}

/// These say nothing about the person or the pages, and Chrome doesn't mention them either.
const HARMLESS: [&str; 17] = [
    "activeTab",
    "alarms",
    "contextMenus",
    "declarativeContent",
    "fontSettings",
    "gcm",
    "idle",
    "menus",
    "offscreen",
    "power",
    "scripting",
    "sidePanel",
    "storage",
    "system.display",
    "tts",
    "unlimitedStorage",
    "wallpaper",
];

/// The sentence of `extensions.may.*` for a part of the browser.
fn sentence(api: &str) -> &'static str {
    // Some have parts, as `downloads.open`.
    match api.split('.').next().unwrap_or(api) {
        "tabs" | "webNavigation" | "topSites" | "sessions" | "history" => "history",
        "bookmarks" | "readingList" => "bookmarks",
        "clipboardRead" | "clipboardWrite" => "clipboard",
        "cookies" => "cookies",
        "downloads" => "downloads",
        "webRequest" | "webRequestBlocking" | "webRequestAuthProvider" | "declarativeNetRequest"
        | "declarativeNetRequestFeedback" | "declarativeNetRequestWithHostAccess" => "requests",
        "geolocation" => "location",
        "nativeMessaging" => "programs",
        "privacy" => "privacy",
        "contentSettings" => "siteSettings",
        "proxy" => "proxy",
        "management" => "extensions",
        "debugger" | "devtools" => "tools",
        "desktopCapture" | "tabCapture" | "pageCapture" => "capture",
        "notifications" => "notifications",
        "userScripts" => "userScripts",
        _ => "other",
    }
}

fn is_pattern(text: &str) -> bool {
    text == "<all_urls>" || text.contains("://")
}

/// Every website, in one of the ways to write it.
fn is_everywhere(pattern: &str) -> bool {
    matches!(pattern, "<all_urls>" | "*://*/*" | "https://*/*" | "http://*/*")
}

fn texts(value: &Value) -> impl Iterator<Item = &str> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str)
}

/// Everything that the extension may do from the moment it is installed, each once. What it can ask for
/// later (`optional_permissions`) is a question of its own then: [`may_ask`].
pub fn rights(manifest: &Value) -> Vec<Right> {
    let mut found = Vec::new();
    for permission in manifest["permissions"].as_array().into_iter().flatten() {
        // A few are objects. None of them is known to be harmless.
        let name = permission.as_str().map_or_else(|| permission.to_string(), str::to_string);
        // The small pictures of sites, in the way of old versions. No page of the browser opens with it.
        if name.starts_with("chrome://favicon") {
            continue;
        }
        if is_pattern(&name) {
            found.push(Right::Site(name));
        } else if !HARMLESS.contains(&name.as_str()) {
            found.push(Right::Api(name));
        }
    }
    found.extend(texts(&manifest["host_permissions"]).map(|site| Right::Site(site.into())));
    if manifest["devtools_page"].is_string() {
        found.push(Right::Api("devtools".into()));
    }
    for script in manifest["content_scripts"].as_array().into_iter().flatten() {
        let limits: Vec<&Value> =
            ["exclude_matches", "exclude_globs", "include_globs"].iter().map(|key| &script[*key]).collect();
        // Any change of what is left out counts, and many sites with long limits stay short.
        let limits = if limits.iter().all(|limit| limit.is_null()) {
            String::new()
        } else {
            BASE64.encode(&Sha256::digest(json!(limits).to_string())[..12])
        };
        found.extend(texts(&script["matches"]).map(|site| Right::Script(site.into(), limits.clone())));
    }
    let mut seen = HashSet::new();
    found.retain(|right| seen.insert(right.clone()));
    found
}

fn has_every_site<'a>(rights: impl Iterator<Item = &'a Right>) -> bool {
    let (mut secure, mut plain) = (false, false);
    for right in rights {
        if let Right::Site(site) = right {
            let both = matches!(site.as_str(), "<all_urls>" | "*://*/*");
            secure |= both || site == "https://*/*";
            plain |= both || site == "http://*/*";
        }
    }
    secure && plain
}

/// What `new` has that `old` does not give already. Never more work than there are rights.
pub fn added<'a>(old: &[Right], new: &'a [Right]) -> Vec<&'a Right> {
    let old: HashSet<&Right> = old.iter().collect();
    // Access to every website is all that a site or a script can be, and no script is that access.
    let every_site = has_every_site(old.iter().copied());
    let is_given = |right: &Right| {
        old.contains(right)
            || match right {
                Right::Api(_) => false,
                Right::Site(site) | Right::Script(site, _) => {
                    every_site && ["*://", "http://", "https://"].iter().any(|scheme| site.starts_with(scheme))
                }
            }
    };
    new.iter().filter(|right| !is_given(right)).collect()
}

/// One line of the question to the person: a sentence, and the names that belong to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Line {
    /// Of `extensions.may.*`.
    pub text: &'static str,
    pub names: Vec<String>,
    /// Names that are not shown.
    pub more: usize,
}

/// The rights in sentences, the widest first.
pub fn explain<'a>(rights: impl IntoIterator<Item = &'a Right>) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut places = HashMap::new();
    let mut seen = HashSet::new();
    let mut everywhere = false;
    for right in rights {
        let (text, name) = match right {
            Right::Site(site) | Right::Script(site, _) if is_everywhere(site) => {
                everywhere = true;
                continue;
            }
            Right::Site(site) | Right::Script(site, _) => ("sites", site.as_str()),
            Right::Api(api) => (sentence(api), api.as_str()),
        };
        let at = *places.entry(text).or_insert(lines.len());
        if at == lines.len() {
            lines.push(Line { text, names: Vec::new(), more: 0 });
        }
        if matches!(text, "sites" | "other") && seen.insert((text, name)) {
            let line = &mut lines[at];
            if line.names.len() < SHOWN {
                line.names.push(clean_name(name));
            } else {
                line.more += 1;
            }
        }
    }
    if everywhere {
        lines.insert(0, Line { text: "everywhere", names: Vec::new(), more: 0 });
    }
    lines.sort_by_key(|line| match line.text {
        "everywhere" => 0,
        "sites" => 1,
        "other" => 3,
        _ => 2,
    });
    lines
}

/// A command of a manifest that keys can give.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Command {
    pub name: String,
    pub description: String,
    /// The keys that it asks for, as Chrome writes them, or none.
    pub keys: String,
}

/// The one for its button. The versions of Chrome before the third manifest call it otherwise.
pub const BUTTON: &str = "_execute_action";

const MOST_COMMANDS: usize = 20;

fn commands(folder: &Path, manifest: &Value, language: &str) -> Vec<Command> {
    let text = |value: &Value| value.as_str().and_then(|text| text_of(folder, manifest, text, language));
    let listed = manifest["commands"].as_object().into_iter().flatten().filter(|(name, _)| name.len() <= 100);
    let command = |(name, value): (&String, &Value)| {
        let keys = &value["suggested_key"];
        let button = matches!(name.as_str(), "_execute_browser_action" | "_execute_page_action");
        Command {
            name: if button { BUTTON.to_string() } else { name.clone() },
            description: text(&value["description"]).map(|d| clean_name(&d)).unwrap_or_default(),
            keys: keys["windows"].as_str().or(keys["default"].as_str()).filter(|k| k.len() <= 40).unwrap_or_default().into(),
        }
    };
    listed.take(MOST_COMMANDS).map(command).collect()
}

/// What the browser keeps of a manifest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    pub name: String,
    pub version: String,
    pub rights: Vec<Right>,
    /// The page that its button opens. Without one the button only tells the extension.
    pub popup: String,
    pub options: String,
    /// A picture as `data:` address, or empty.
    pub icon: String,
    /// It may only work on the page where its button is used, and not on every one.
    pub asks_site: bool,
    /// Its page for new tabs. The engine never opens it by itself: the person chooses that in Settings.
    pub new_tab: String,
    /// Its commands for keys. The engine runs none of them by itself.
    pub commands: Vec<Command>,
    /// It has a side panel. The engine draws none: ours does, once the person turns it on.
    pub side: bool,
    /// What WebView2 can't do for it ([`lacks`]).
    pub lacks: Vec<String>,
}

/// What this extension wants to do and WebView2 159 has no way for, so that nobody finds out afterwards.
fn lacks(manifest: &Value) -> Vec<String> {
    let asks = |right: &str| {
        ["permissions", "optional_permissions"].iter().any(|list| texts(&manifest[*list]).any(|p| p == right))
    };
    let missing = [("scripts", asks("userScripts"))];
    missing.into_iter().filter(|(_, is)| *is).map(|(name, _)| name.to_string()).collect()
}

/// By the right or by a page of its own for it.
fn has_side_panel(manifest: &Value) -> bool {
    let right = ["permissions", "optional_permissions"].iter().any(|list| texts(&manifest[*list]).any(|p| p == "sidePanel"));
    right || manifest["side_panel"].is_object()
}

impl Right {
    /// As the manifest writes it.
    pub fn name(&self) -> &str {
        match self {
            Self::Api(name) | Self::Site(name) | Self::Script(name, _) => name,
        }
    }

    /// Whether all sites of `other` belong to this one.
    pub fn covers(&self, other: &Self) -> bool {
        matches!((self, other), (Self::Site(wide), Self::Site(narrow)) if covers(wide, narrow))
    }

    /// Whether the person has to hear of it at all.
    pub fn is_harmless(&self) -> bool {
        matches!(self, Self::Api(name) if HARMLESS.contains(&name.as_str()))
    }
}

/// What an extension asks for while it runs: `{"permissions": […], "origins": […]}`.
pub fn asked_for(request: &Value) -> Vec<Right> {
    let of = |name: &str| if is_pattern(name) { Right::Site(name.into()) } else { Right::Api(name.into()) };
    let mut all: Vec<Right> = texts(&request["permissions"]).map(of).collect();
    all.extend(texts(&request["origins"]).map(|site| Right::Site(site.into())));
    let mut seen = HashSet::new();
    all.retain(|right| seen.insert(right.clone()));
    all
}

/// `*://*.a.test/*` as scheme, host and path.
fn parts_of(pattern: &str) -> Option<(&str, &str, &str)> {
    if pattern == "<all_urls>" {
        return Some(("*", "*", "/*"));
    }
    let (scheme, rest) = pattern.split_once("://")?;
    let at = rest.find('/')?;
    Some((scheme, &rest[..at], &rest[at..]))
}

/// Whether every page of the pattern `narrow` is one of `wide`. In doubt it is not.
fn covers(wide: &str, narrow: &str) -> bool {
    let (Some((scheme, host, path)), Some((its_scheme, its_host, its_path))) = (parts_of(wide), parts_of(narrow)) else {
        return false;
    };
    let same_scheme = scheme == its_scheme || scheme == "*" && matches!(its_scheme, "http" | "https");
    let same_host = host == "*"
        || host == its_host
        || host.strip_prefix("*.").is_some_and(|base| {
            its_host == base || its_host.strip_suffix(base).is_some_and(|before| before.ends_with('.'))
        });
    same_scheme && same_host && (path == "/*" || path == its_path)
}

/// Whether the manifest says that the extension may ask for this later.
fn is_optional(manifest: &Value, right: &Right) -> bool {
    let mut names = texts(&manifest["optional_permissions"]).chain(texts(&manifest["optional_host_permissions"]));
    match right {
        Right::Api(name) => names.any(|optional| optional == name),
        Right::Site(site) => names.any(|optional| is_pattern(optional) && covers(optional, site)),
        Right::Script(..) => false,
    }
}

/// The manifest as [`prepare`] wrote it, before the person allowed more. The engine reads the other one.
fn before_grants(folder: &Path, mark: &str) -> io::Result<Value> {
    let first = folder.join(format!("{mark}.json"));
    if !first.exists() {
        // From a version of the browser that did not keep it.
        let text = fs::read(folder.join(MANIFEST))?;
        io::Write::write_all(&mut owner_only::create_file(&first)?, &text)?;
    }
    read_json(&first, 2 * MAX_MANIFEST).ok_or_else(|| io::ErrorKind::InvalidData.into())
}

/// Whether the version in `folder` may ask for all of these.
pub fn may_ask(folder: &Path, mark: &str, wanted: &[Right]) -> bool {
    before_grants(folder, mark).is_ok_and(|manifest| wanted.iter().all(|right| is_optional(&manifest, right)))
}

/// Make the copy of the engine ready: with what the person allowed later (`granted`) as rights that it has
/// from the start, so that the engine has nothing to ask, and with our part of this version of the browser.
pub fn renew(folder: &Path, mark: &str, granted: &[Right]) -> io::Result<()> {
    let mut manifest = before_grants(folder, mark)?;
    let sites = if manifest["manifest_version"] == 2 { "permissions" } else { "host_permissions" };
    let given: Vec<&Right> = granted.iter().filter(|right| is_optional(&manifest, right)).collect();
    if let Some(manifest) = manifest.as_object_mut() {
        for right in given {
            let list = if matches!(right, Right::Api(_)) { "permissions" } else { sites };
            if let Value::Array(all) = manifest.entry(list).or_insert_with(|| json!([]))
                && !all.iter().any(|there| there == right.name())
            {
                all.push(right.name().into());
            }
        }
    }
    write_into(folder, &format!("{mark}.js"), &super::compat(mark))?;
    write_into(folder, MANIFEST, &manifest.to_string())
}

/// Whether our part of the copy is that of this version of the browser.
pub fn is_current(folder: &Path, mark: &str) -> bool {
    fs::read(folder.join(format!("{mark}.js"))).is_ok_and(|there| there == super::compat(mark).as_bytes())
}

fn write_into(folder: &Path, name: &str, text: &str) -> io::Result<()> {
    io::Write::write_all(&mut owner_only::create_file(&folder.join(name))?, text.as_bytes())
}

#[derive(Debug)]
pub enum ManifestError {
    /// Not the manifest of an extension.
    Unreadable,
    /// A theme or an old app: nothing that the engine runs as an extension.
    NoExtension,
    Io(io::Error),
}

impl From<io::Error> for ManifestError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn read_json(file: &Path, limit: u64) -> Option<Value> {
    if fs::metadata(file).ok()?.len() > limit {
        return None;
    }
    let text = fs::read_to_string(file).ok()?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()
}

/// A file inside of the folder that the manifest names.
fn file_of(value: &Value) -> Option<&str> {
    let name = value.as_str()?.trim_start_matches('/');
    let is_inside = !name.is_empty() && !name.split(['/', '\\']).any(|part| part == "..") && !name.contains(':');
    is_inside.then_some(name)
}

/// A text of the manifest, which can stand for one in `_locales`.
fn text_of(folder: &Path, manifest: &Value, text: &str, language: &str) -> Option<String> {
    let Some(name) = text.strip_prefix("__MSG_").and_then(|rest| rest.strip_suffix("__")) else {
        return Some(text.to_string());
    };
    let language = language.replace('-', "_");
    let short = language.split('_').next().unwrap_or_default();
    [language.as_str(), short, manifest["default_locale"].as_str().unwrap_or("en")].iter().find_map(|language| {
        if !language.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return None;
        }
        let messages = read_json(&folder.join("_locales").join(language).join("messages.json"), MAX_MESSAGES)?;
        let (_, message) = messages.as_object()?.iter().find(|(key, _)| key.eq_ignore_ascii_case(name))?;
        message["message"].as_str().map(str::to_string)
    })
}

/// Its picture, small, for our own pages: they can't load anything of an extension.
fn icon_of(folder: &Path, manifest: &Value, action: &Value) -> Option<String> {
    let sized = |icons: &Value| -> Option<String> {
        if let Some(icon) = file_of(icons) {
            return Some(icon.to_string());
        }
        let mut icons: Vec<(u32, &str)> =
            icons.as_object()?.iter().filter_map(|(size, icon)| Some((size.parse().ok()?, file_of(icon)?))).collect();
        icons.sort();
        icons.iter().find(|(size, _)| *size >= 32).or(icons.last()).map(|(_, icon)| icon.to_string())
    };
    let file = folder.join(sized(&manifest["icons"]).or_else(|| sized(&action["default_icon"]))?);
    if fs::metadata(&file).ok()?.len() > MAX_ICON {
        return None;
    }
    let picture = favicons::normalize_raster(&fs::read(file).ok()?)?;
    Some(format!("data:image/png;base64,{}", BASE64.encode(picture)))
}

/// `1.2.3` as numbers. The engine takes one to four of them.
pub fn version_of(text: &str) -> Option<Vec<u32>> {
    let mut parts = text.split('.').map(|part| part.parse().ok()).collect::<Option<Vec<u32>>>().filter(|v| v.len() <= 4)?;
    parts.resize(4, 0);
    Some(parts)
}

/// Read the extension in `folder`, and make it ready for the engine: `key` decides its id, whatever the
/// package said, and `mark` is a name that nobody else can guess (see `compat.js`).
pub fn prepare(folder: &Path, key: &[u8], mark: &str, language: &str) -> Result<Details, ManifestError> {
    let file = folder.join(MANIFEST);
    let mut manifest = read_json(&file, MAX_MANIFEST).filter(Value::is_object).ok_or(ManifestError::Unreadable)?;
    if !matches!(manifest["manifest_version"].as_u64(), Some(2 | 3)) {
        return Err(ManifestError::Unreadable);
    }
    if manifest.get("theme").is_some() || manifest.get("app").is_some() {
        return Err(ManifestError::NoExtension);
    }
    let version = manifest["version"].as_str().filter(|v| version_of(v).is_some()).ok_or(ManifestError::Unreadable)?;
    let action = ["action", "browser_action", "page_action"].iter().map(|key| &manifest[*key]).find(|a| a.is_object());
    let action = action.unwrap_or(&Value::Null);
    let name = manifest["name"].as_str().ok_or(ManifestError::Unreadable)?;
    let page = |value: &Value| file_of(value).unwrap_or_default().to_string();
    let rights = rights(&manifest);
    let asks_site = texts(&manifest["permissions"]).any(|p| p == "activeTab") && !has_every_site(rights.iter());
    let details = Details {
        name: clean_name(&text_of(folder, &manifest, name, language).unwrap_or_else(|| name.to_string())),
        version: version.to_string(),
        rights,
        popup: page(&action["default_popup"]),
        options: page(manifest["options_ui"].get("page").unwrap_or(&manifest["options_page"])),
        icon: icon_of(folder, &manifest, action).unwrap_or_default(),
        asks_site,
        new_tab: page(&manifest["chrome_url_overrides"]["newtab"]),
        commands: commands(folder, &manifest, language),
        side: has_side_panel(&manifest),
        lacks: lacks(&manifest),
    };
    if details.name.is_empty() {
        return Err(ManifestError::Unreadable);
    }
    let write = |name: &str, text: &str| write_into(folder, name, text);
    let ours = format!("{mark}.js");
    write(&ours, &super::compat(mark))?;
    write(&format!("{mark}.html"), &format!("<!DOCTYPE html><script src=\"/{ours}\"></script>"))?;
    if let Some(background) = manifest.get_mut("background").and_then(Value::as_object_mut) {
        start_with_ours(folder, background, mark, &write)?;
    }
    if let Some(manifest) = manifest.as_object_mut() {
        manifest.insert("key".into(), BASE64.encode(key).into());
        // The browser looks for updates itself, and asks first when one may do more.
        manifest.remove("update_url");
        if asks_site {
            // So that the person can allow it the site where its button is used.
            let list = if manifest["manifest_version"] == 2 { "optional_permissions" } else { "optional_host_permissions" };
            match manifest.entry(list).or_insert_with(|| json!([])) {
                Value::Array(sites) => sites.push("*://*/*".into()),
                other => *other = json!(["*://*/*"]),
            }
        }
    }
    let text = manifest.to_string();
    write(&format!("{mark}.json"), &text)?;
    write(MANIFEST, &text)?;
    Ok(details)
}

/// The part that works in the background runs our script before its own.
fn start_with_ours(
    folder: &Path,
    background: &mut Map<String, Value>,
    mark: &str,
    write: &impl Fn(&str, &str) -> io::Result<()>,
) -> io::Result<()> {
    let ours = format!("{mark}.js");
    if let Some(worker) = background.get("service_worker").and_then(file_of) {
        // Its name stays: extensions look at the one that they run under, and end under another (Keeper).
        let file = folder.join(worker);
        let script = fs::read(&file)?;
        let head = if background.get("type").is_some_and(|kind| kind == "module") {
            format!("import \"/{ours}\";\n")
        } else {
            // A page can load the same file, and has no `importScripts`.
            let strict = if is_strict(&script) { "\"use strict\";\n" } else { "" };
            format!("{strict}if (self.importScripts) importScripts(\"/{ours}\");\n")
        };
        io::Write::write_all(&mut owner_only::create_file(&file)?, &[head.as_bytes(), &script].concat())?;
    } else if let Some(page) = background.get("page").and_then(file_of) {
        let page = page.to_string();
        let html = fs::read_to_string(folder.join(&page))?;
        write(&page, &format!("<!DOCTYPE html><script src=\"/{ours}\"></script>{html}"))?;
    } else if let Some(scripts) = background.get_mut("scripts").and_then(Value::as_array_mut) {
        scripts.insert(0, ours.into());
    }
    Ok(())
}

/// Whether the script asks for the strict rules: only its first statement can, after comments.
fn is_strict(script: &[u8]) -> bool {
    let mut rest = script.strip_prefix("\u{feff}".as_bytes()).unwrap_or(script);
    loop {
        rest = rest.trim_ascii_start();
        if let Some(line) = rest.strip_prefix(b"//") {
            rest = line.iter().position(|b| matches!(b, b'\n' | b'\r')).map_or(&[], |at| &line[at..]);
        } else if let Some(comment) = rest.strip_prefix(b"/*") {
            let Some(end) = comment.windows(2).position(|pair| pair == b"*/") else { return false };
            rest = &comment[end + 2..];
        } else {
            return rest.starts_with(b"\"use strict\"") || rest.starts_with(b"'use strict'");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MARK: &str = "0123456789abcdef0123456789abcdef";

    fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, content) in files {
            let file = dir.path().join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, content).unwrap();
        }
        dir
    }

    fn new_ones(old: Value, new: Value) -> Vec<Right> {
        let (old, new) = (rights(&old), rights(&new));
        added(&old, &new).into_iter().cloned().collect()
    }

    fn scripts(sites: &[&str]) -> Value {
        json!([{ "matches": sites, "js": ["a.js"] }])
    }

    #[test]
    fn whatever_is_wider_or_only_written_in_another_way_is_new() {
        let everywhere = json!({ "content_scripts": scripts(&["<all_urls>"]) });
        // Scripts in pages become access to the same sites: more than before.
        for sites in [json!(["<all_urls>"]), json!(["*://*/*"]), json!(["https://*/*", "http://*/*"])] {
            assert!(!new_ones(everywhere.clone(), json!({ "host_permissions": sites })).is_empty(), "{sites}");
            assert!(!new_ones(everywhere.clone(), json!({ "permissions": sites })).is_empty(), "{sites}, as in version 2");
        }
        let one = |site: &str| json!({ "host_permissions": [site] });
        for (old, new) in [
            ("https://a.test/*", "https://b.test/*"),
            ("https://a.test/*", "https://*.a.test/*"),
            ("https://a.test/*", "*://a.test/*"),
            ("https://a.test/x*", "https://a.test/*"),
            ("https://*/*", "*://*/*"),
            ("https://*/*", "http://a.test/*"),
            ("*://*/*", "<all_urls>"),
            ("<all_urls>", "chrome://favicon/*"),
            ("*://*/*", "file:///*"),
        ] {
            assert_eq!(new_ones(one(old), one(new)).len(), 1, "{old} -> {new}");
        }
        // The two that differ only after a long beginning.
        let long = "a".repeat(5000);
        let site = |end: &str| json!({ "host_permissions": [format!("https://{long}{end}/*")] });
        assert_eq!(new_ones(site("1"), site("2")).len(), 1);
        assert_eq!(new_ones(json!({}), json!({ "permissions": ["history", "storage"] })), [Right::Api("history".into())]);
        assert_eq!(new_ones(json!({}), json!({ "permissions": ["neverHeardOf"] })), [Right::Api("neverHeardOf".into())]);
        assert_eq!(new_ones(json!({}), json!({ "devtools_page": "d.html" })), [Right::Api("devtools".into())]);
    }

    #[test]
    fn what_is_written_as_a_right_of_another_kind_gives_nothing() {
        // An unknown name can be anything: also what a script right looks like in our file.
        let odd = json!({ "permissions": ["script:<all_urls>", { "script": ["<all_urls>", ""] }, "site <all_urls>"] });
        assert_eq!(new_ones(odd, json!({ "content_scripts": scripts(&["<all_urls>"]) })).len(), 1);
    }

    #[test]
    fn a_script_that_leaves_out_less_is_new() {
        let with = |key: &str, sites: Value| json!({ "content_scripts": [{ "matches": ["*://*/*"], key: sites }] });
        let all = json!({ "content_scripts": scripts(&["*://*/*"]) });
        assert_eq!(new_ones(with("exclude_matches", json!(["https://bank.test/*"])), all.clone()).len(), 1);
        assert_eq!(new_ones(with("include_globs", json!(["*news*"])), with("include_globs", json!(["*"]))).len(), 1);
        assert_eq!(new_ones(with("exclude_globs", json!(["*x*"])), with("exclude_globs", json!(["*xx*"]))).len(), 1);
        assert!(new_ones(all.clone(), all).is_empty());
    }

    #[test]
    fn an_update_that_may_do_no_more_asks_nothing() {
        let everything = json!({ "host_permissions": ["https://*/*", "http://*/*"], "permissions": ["tabs", "storage"] });
        for new in [
            everything.clone(),
            json!({}),
            json!({ "content_scripts": scripts(&["https://a.test/*", "*://*/*"]), "permissions": ["alarms", "scripting"] }),
            json!({ "host_permissions": ["*://a.test/*"], "optional_permissions": ["history"] }),
        ] {
            assert_eq!(new_ones(everything.clone(), new.clone()), [], "{new}");
        }
    }

    /// Some hundred thousand names that somebody made up to hold the browser.
    #[test]
    fn a_long_list_takes_no_longer_than_a_list() {
        let sites = |from: usize| (from..from + 200_000).map(|i| format!("https://{i}.test/*")).collect::<Vec<_>>();
        let (old, new) = (json!({ "host_permissions": sites(0) }), json!({ "content_scripts": [{ "matches": sites(1), "exclude_matches": sites(0) }] }));
        let start = std::time::Instant::now();
        let (old, new) = (rights(&old), rights(&new));
        assert_eq!(added(&old, &new).len(), 200_000);
        let lines = explain(&new);
        assert_eq!((lines.len(), lines[0].names.len(), lines[0].more), (1, SHOWN, 200_000 - SHOWN));
        assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    }

    #[test]
    fn the_person_reads_the_widest_first() {
        let all = rights(&json!({
            "permissions": ["mdns", "history", "tabs", "https://a.test/*", "storage"],
            "content_scripts": [{ "matches": ["http://*/*", "https://a.test/*", "https://b.test/*"] }],
        }));
        let line = |text, names: &[&str]| Line { text, names: names.iter().map(|n| n.to_string()).collect(), more: 0 };
        let expected =
            [line("everywhere", &[]), line("sites", &["https://a.test/*", "https://b.test/*"]), line("history", &[]), line("other", &["mdns"])];
        assert_eq!(explain(&all), expected);
        assert_eq!(explain(&[]), []);
    }

    #[test]
    fn a_manifest_is_made_ready() {
        let messages = r#"{ "NAME": { "message": "Leitor\u202e" } }"#;
        let manifest = r#"{ "manifest_version": 3, "name": "__MSG_name__", "version": "1.2.10", "default_locale": "en",
            "key": "of somebody else", "update_url": "https://evil.test/", "permissions": ["activeTab"],
            "background": { "service_worker": "bg/w#1.js", "type": "module" },
            "action": { "default_popup": "/ui/popup.html?x=1" }, "options_ui": { "page": "o.html" } }"#;
        let dir = folder(&[(MANIFEST, &format!("\u{feff}{manifest}")), ("_locales/pt/messages.json", messages), ("bg/w#1.js", "import x from \"./x.js\";\n")]);
        let details = prepare(dir.path(), b"key", MARK, "pt-BR").unwrap();
        assert_eq!((details.name.as_str(), details.version.as_str()), ("Leitor", "1.2.10"));
        assert_eq!((details.popup.as_str(), details.options.as_str(), details.asks_site), ("ui/popup.html?x=1", "o.html", true));
        assert_eq!((details.icon, details.rights), (String::new(), Vec::new()));
        let written = read_json(&dir.path().join(MANIFEST), MAX_MANIFEST).unwrap();
        assert_eq!(written["key"], BASE64.encode(b"key"));
        assert!(written["update_url"].is_null());
        assert_eq!(written["background"], json!({ "service_worker": "bg/w#1.js", "type": "module" }));
        assert_eq!(written["optional_host_permissions"], json!(["*://*/*"]));
        let worker = fs::read_to_string(dir.path().join("bg/w#1.js")).unwrap();
        assert_eq!(worker, format!("import \"/{MARK}.js\";\nimport x from \"./x.js\";\n"));
        assert!(fs::read_to_string(dir.path().join(format!("{MARK}.js"))).unwrap().contains(MARK));
        assert!(fs::read_to_string(dir.path().join(format!("{MARK}.html"))).unwrap().contains(MARK));
    }

    #[test]
    fn an_extension_may_ask_only_for_what_its_manifest_names() {
        let manifest = json!({
            "manifest_version": 3, "name": "x", "version": "1", "permissions": ["storage"],
            "optional_permissions": ["privacy", "https://old.test/*"],
            "optional_host_permissions": ["https://*.a.test/*", "http://b.test/x/*"],
        });
        let dir = folder(&[(MANIFEST, &manifest.to_string())]);
        prepare(dir.path(), b"key", MARK, "en").unwrap();
        let may = |request: Value| may_ask(dir.path(), MARK, &asked_for(&request));
        assert!(may(json!({ "permissions": ["privacy"] })));
        assert!(may(json!({ "origins": ["https://a.test/*", "https://b.a.test/page/*"], "permissions": ["privacy"] })));
        assert!(may(json!({ "origins": ["https://old.test/*", "http://b.test/x/*"] })));
        for more in [
            json!({ "permissions": ["privacy", "history"] }),
            json!({ "origins": ["https://a.test.evil.test/*"] }),
            json!({ "origins": ["https://evila.test/*"] }),
            json!({ "origins": ["http://a.test/*"] }),
            json!({ "origins": ["*://a.test/*"] }),
            json!({ "origins": ["<all_urls>"] }),
            json!({ "origins": ["https://*/*"] }),
            json!({ "origins": ["http://b.test/*"] }),
        ] {
            assert!(!may(more.clone()), "{more}");
        }
        for (wide, narrow, is) in [
            ("<all_urls>", "https://a.test/*", true),
            ("*://*/*", "http://a.test/*", true),
            ("*://*/*", "file:///*", false),
            ("https://*/*", "https://*.a.test/*", true),
            ("https://a.test/*", "https://*.a.test/*", false),
            ("https://a.test/*", "", false),
        ] {
            assert_eq!(covers(wide, narrow), is, "{wide} {narrow}");
        }
    }

    #[test]
    fn what_the_person_allowed_is_there_from_the_start_and_goes_again() {
        for (version, sites) in [(2, "permissions"), (3, "host_permissions")] {
            let manifest = json!({
                "manifest_version": version, "name": "x", "version": "1", "permissions": ["storage"],
                "optional_permissions": ["privacy", "bookmarks", "https://*/*"],
            });
            let dir = folder(&[(MANIFEST, &manifest.to_string())]);
            prepare(dir.path(), b"key", MARK, "en").unwrap();
            let there = || read_json(&dir.path().join(MANIFEST), MAX_MANIFEST).unwrap();
            let before = there();
            // The last one is of an older version, which named it.
            let granted = [Right::Api("privacy".into()), Right::Site("https://a.test/*".into()), Right::Api("history".into())];
            renew(dir.path(), MARK, &granted).unwrap();
            let has = |list: &str, name: &str| texts(&there()[list]).any(|there| there == name);
            assert!(has("permissions", "privacy") && has("permissions", "storage") && has(sites, "https://a.test/*"), "{}", there());
            assert!(!has("permissions", "history") && !has("permissions", "bookmarks"));
            renew(dir.path(), MARK, &[]).unwrap();
            assert_eq!(there(), before);
            // Our part comes from this version of the browser, also in a copy that an older one made.
            fs::write(dir.path().join(format!("{MARK}.js")), "old").unwrap();
            fs::remove_file(dir.path().join(format!("{MARK}.json"))).unwrap();
            assert!(!is_current(dir.path(), MARK));
            renew(dir.path(), MARK, &granted[..1]).unwrap();
            assert!(is_current(dir.path(), MARK) && has("permissions", "privacy"));
        }
    }

    #[test]
    fn the_pictures_of_sites_are_no_site() {
        assert_eq!(rights(&json!({ "permissions": ["chrome://favicon/", "chrome://favicon2/", "storage"] })), []);
        assert_eq!(rights(&json!({ "permissions": ["chrome://settings/"] })), [Right::Site("chrome://settings/".into())]);
    }

    #[test]
    fn what_the_engine_can_not_do_is_known_before() {
        assert_eq!(lacks(&json!({ "permissions": ["tabs", "storage"], "commands": {} })), Vec::<String>::new());
        let all = json!({
            "optional_permissions": ["userScripts"], "side_panel": { "default_path": "p.html" },
            "chrome_url_overrides": { "newtab": "n.html" }, "commands": { "open": {} },
        });
        assert_eq!(lacks(&all), ["scripts"]);
        assert!(has_side_panel(&all) && has_side_panel(&json!({ "permissions": ["sidePanel"] })));
        assert!(!has_side_panel(&json!({ "permissions": ["storage"] })));
        // A background that nobody asks for is no New Tab page.
        assert_eq!(lacks(&json!({ "chrome_url_overrides": { "history": "h.html" } })), Vec::<String>::new());
    }

    #[test]
    fn our_part_comes_first_in_every_kind_of_background() {
        let with = |background: Value| {
            let manifest = json!({ "manifest_version": 2, "name": "x", "version": "1", "background": background });
            let dir = folder(&[(MANIFEST, &manifest.to_string()), ("bg.html", "<script src=x.js></script>"), ("w.js", "")]);
            prepare(dir.path(), b"key", MARK, "en").unwrap();
            (read_json(&dir.path().join(MANIFEST), MAX_MANIFEST).unwrap()["background"].clone(), dir)
        };
        let (background, _) = with(json!({ "scripts": ["a.js", "b.js"], "persistent": true }));
        assert_eq!(background["scripts"], json!([format!("{MARK}.js"), "a.js", "b.js"]));
        let (background, dir) = with(json!({ "page": "bg.html" }));
        assert_eq!(background["page"], "bg.html");
        let page = fs::read_to_string(dir.path().join("bg.html")).unwrap();
        assert!(page.find(MARK).unwrap() < page.find("x.js").unwrap());
    }

    // Keeper looks at the name of the file that it runs in, and ends when it is another one: its panel was
    // empty. So the worker keeps its name, and our part is the first line of it.
    #[test]
    fn a_background_worker_keeps_its_name_and_starts_with_our_part() {
        let ours = format!("if (self.importScripts) importScripts(\"/{MARK}.js\");\n");
        for (original, expected) in [
            ("go();\n", format!("{ours}go();\n")),
            // Without its words in front the rest would no longer be strict.
            ("\u{feff} // Licence\n/* of\n it */\n'use strict';\ngo();", format!("\"use strict\";\n{ours}\u{feff} // Licence\n/* of\n it */\n'use strict';\ngo();")),
            ("go(\"use strict\");", format!("{ours}go(\"use strict\");")),
            ("/* never closed", format!("{ours}/* never closed")),
        ] {
            let manifest = json!({ "manifest_version": 3, "name": "x", "version": "1",
                "background": { "service_worker": "/javascript/BG.js" } });
            let dir = folder(&[(MANIFEST, &manifest.to_string()), ("javascript/BG.js", original)]);
            prepare(dir.path(), b"key", MARK, "en").unwrap();
            let written = read_json(&dir.path().join(MANIFEST), MAX_MANIFEST).unwrap();
            assert_eq!(written["background"]["service_worker"], "/javascript/BG.js");
            assert_eq!(fs::read_to_string(dir.path().join("javascript/BG.js")).unwrap(), expected);
        }
    }

    #[test]
    fn what_is_no_extension_is_refused() {
        for manifest in [
            "", "[]", "{", "{}", "null",
            r#"{ "manifest_version": 1, "name": "x", "version": "1" }"#,
            r#"{ "manifest_version": 3, "name": "x" }"#,
            r#"{ "manifest_version": 3, "name": "x", "version": "1.2.3.4.5" }"#,
            r#"{ "manifest_version": 3, "name": "x", "version": "1.b" }"#,
            r#"{ "manifest_version": 3, "name": "\u200b ", "version": "1" }"#,
            r#"{ "manifest_version": 3, "name": 5, "version": "1" }"#,
        ] {
            let dir = folder(&[(MANIFEST, manifest)]);
            assert!(matches!(prepare(dir.path(), b"k", MARK, "en"), Err(ManifestError::Unreadable)), "{manifest}");
        }
        let theme = r#"{ "manifest_version": 3, "name": "x", "version": "1", "theme": {} }"#;
        assert!(matches!(prepare(folder(&[(MANIFEST, theme)]).path(), b"k", MARK, "en"), Err(ManifestError::NoExtension)));
    }

    #[test]
    fn a_file_that_a_manifest_names_is_in_the_folder() {
        for (name, file) in [
            ("a.js", Some("a.js")), ("/a/b.js", Some("a/b.js")), ("../a.js", None), ("a/..\\..\\b", None),
            ("C:/a", None), ("https://a.test/", None), ("", None), ("/", None),
        ] {
            assert_eq!(file_of(&json!(name)), file, "{name}");
        }
        assert_eq!((version_of("1.10"), version_of("1.9.9.9")), (Some(vec![1, 10, 0, 0]), Some(vec![1, 9, 9, 9])));
        assert!(version_of("1.10") > version_of("1.9.9.9") && version_of("1") == version_of("1.0.0"));
    }
}
