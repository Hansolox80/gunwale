//! What `capture.js` read, as the parts of a snapshot: a page without scripts and without the
//! internet, its text in blocks, its links and its pictures.
//!
//! The page is written again from what is allowed. Nothing of the original HTML is copied, so what
//! nobody thought of here is left out, not let in.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::live::{self, LiveFile, Role};
use super::{address, css, images};

pub type Hash = [u8; 32];

pub fn hash_of(bytes: &[u8]) -> Hash {
    Sha256::digest(bytes).into()
}

pub fn hex(hash: &[u8]) -> String {
    hash.iter().fold(String::with_capacity(hash.len() * 2), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

/// How much one snapshot may add to the disk, before it is known what is there already.
const MOST_FILES: usize = 2 * 1024 * 1024 + 512 * 1024;
const MOST_IMAGES: usize = 60;
const MOST_FONTS: usize = 6;
const LARGEST_FONT: usize = 150 * 1024;
const LONGEST_LINE: usize = 20_000;

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Token {
    Text(String),
    Start(String, HashMap<String, Value>),
    End(#[allow(dead_code)] u8),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum Value {
    Text(String),
    Number(f64),
}

impl Value {
    fn text(&self) -> &str {
        match self {
            Self::Text(t) => t,
            Self::Number(_) => "",
        }
    }

    fn number(&self) -> Option<usize> {
        match self {
            Self::Number(n) if *n >= 0.0 => Some(*n as usize),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Sheet {
    /// The address of its file.
    #[serde(default)]
    u: Option<String>,
    /// Or its text.
    #[serde(default)]
    c: Option<String>,
    /// For which media.
    #[serde(default)]
    m: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct Shown {
    u: String,
    #[serde(default)]
    w: u32,
    #[serde(default)]
    h: u32,
    #[serde(default)]
    a: String,
    #[serde(default)]
    x: i64,
    #[serde(default)]
    y: i64,
    #[serde(default)]
    t: i64,
}

/// The answer of `capture.js`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Capture {
    kind: String,
    pub url: String,
    base: String,
    pub title: String,
    quirks: bool,
    dark: bool,
    pub width: f64,
    /// "password" or "card" when the page asks for one. Its text isn't here then.
    pub form: String,
    root: HashMap<String, Value>,
    frame: HashMap<String, Value>,
    body: Vec<Token>,
    order: Vec<usize>,
    sheets: Vec<Sheet>,
    images: Vec<Shown>,
    backgrounds: Vec<String>,
    fonts: Vec<String>,
    /// The page was longer than what is read of one.
    pub cut: bool,
    /// Only when it is saved with its scripts: where the page came from, and its scripts.
    document: String,
    scripts: Vec<String>,
    /// The page as it was then, for when the engine no longer has the one that came.
    rendered: String,
}

/// One line of the text of a page. `kind`: `1` to `6` (a heading), `p`, `l` (an item of a list), `r` (a
/// row of a table), `q` (a quote) or `c` (code).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub kind: char,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub text: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub url: String,
    pub alt: String,
    pub width: u32,
    pub height: u32,
    /// The saved file, when there is one.
    pub file: Option<Hash>,
}

/// A file of a snapshot, as it is kept.
pub struct File {
    pub hash: Hash,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// Everything of a snapshot but its place in time.
pub struct Page {
    pub html: String,
    pub blocks: Vec<Block>,
    pub links: Vec<Link>,
    pub images: Vec<Image>,
    pub files: Vec<File>,
}

impl Capture {
    /// `None` when it is no page that can be saved.
    pub fn parse(answer: &str) -> Option<Self> {
        #[derive(Deserialize)]
        struct Wrapped {
            result: Result,
        }
        #[derive(Deserialize)]
        struct Result {
            value: String,
        }
        // WebView2 puts the text into an answer of its own.
        if answer.starts_with("{\"result\"") {
            let wrapped: Wrapped = serde_json::from_str(answer).ok()?;
            return Self::parse(&wrapped.result.value);
        }
        let capture: Self = serde_json::from_str(answer).map_err(|e| tracing::warn!("no snapshot: {e}")).ok()?;
        (capture.kind == "page").then_some(capture)
    }

    /// The files that the engine is asked for. Their order says which ones matter most.
    pub fn wanted(&self) -> Vec<String> {
        let sheets = self.sheets.iter().filter_map(|s| s.u.clone());
        // One without a size wasn't loaded: it waits for the page to scroll there.
        let images = self.best_images().into_iter().map(|i| &self.images[i]).filter(|i| i.w > 0).map(|i| i.u.clone());
        let mut seen = HashSet::new();
        // Without these there is no page to run, so they come first.
        let live = std::iter::once(self.document.clone()).chain(self.scripts.iter().cloned());
        let all = live.chain(sheets).chain(images).chain(self.backgrounds.iter().cloned());
        all.filter(|url| url.starts_with("http") && seen.insert(url.clone())).collect()
    }

    /// Fonts are only known once their style sheets are there.
    pub fn wanted_fonts(&self, files: &HashMap<String, Vec<u8>>) -> Vec<String> {
        let mut found = Vec::new();
        for (text, base) in self.sheets.iter().filter_map(|s| self.text_of(s, files)) {
            found.extend(css::fonts(&text, &base, &self.fonts));
        }
        let mut seen = HashSet::new();
        found.retain(|url| seen.insert(url.clone()));
        found.truncate(MOST_FONTS);
        found
    }

    fn text_of(&self, sheet: &Sheet, files: &HashMap<String, Vec<u8>>) -> Option<(String, String)> {
        if let Some(text) = &sheet.c {
            return Some((text.clone(), self.base.clone()));
        }
        let url = sheet.u.as_ref()?;
        Some((String::from_utf8_lossy(files.get(url)?).into_owned(), url.clone()))
    }

    /// The pictures worth keeping: what the page shows large and near its top comes first. Tiny ones
    /// only count visits.
    fn best_images(&self) -> Vec<usize> {
        let seen = |i: &Shown| (i.x > 8 && i.y > 8) || (i.w > 32 && i.h > 32);
        let mut all: Vec<usize> = (0..self.images.len()).filter(|&i| seen(&self.images[i])).collect();
        all.sort_by_key(|&i| {
            let shown = &self.images[i];
            let area = (shown.x * shown.y).clamp(0, 4_000_000);
            (shown.t / 1500, -area)
        });
        all.truncate(MOST_IMAGES);
        all
    }

    /// Whether the page has the same content as another reading of it: its text, where its links lead
    /// and which pictures it shows.
    pub fn content(&self) -> Hash {
        let (blocks, links) = self.read();
        let mut all = Sha256::new();
        for block in &blocks {
            all.update(block.text.as_bytes());
            all.update(b"\n");
        }
        let mut targets: Vec<&str> = links.iter().map(|l| address::without_query(&l.url)).collect();
        targets.sort_unstable();
        targets.dedup();
        let mut pictures: Vec<&str> = self.best_images().iter().map(|&i| address::without_query(&self.images[i].u)).collect();
        pictures.sort_unstable();
        for url in targets.into_iter().chain(pictures) {
            all.update(url.as_bytes());
            all.update(b"\n");
        }
        all.finalize().into()
    }

    /// The files of the page as it came from its server, for [`live`]. Empty when the engine no longer had
    /// the page itself, or when it wasn't asked for.
    pub fn live(&self, found: &HashMap<String, Vec<u8>>) -> Vec<LiveFile> {
        let rendered = || (!self.rendered.is_empty()).then(|| self.rendered.clone().into_bytes());
        let Some(document) = found.get(&self.document).cloned().or_else(rendered) else { return Vec::new() };
        // The page asks for itself at the address that the list shows, so it has no keys in it.
        let mut files = vec![LiveFile::text(&address::clean(&self.document), Role::Document, document)];
        for url in &self.scripts {
            if let Some(script) = found.get(url) {
                files.push(LiveFile::text(url, Role::Script, script.clone()));
            }
        }
        for sheet in &self.sheets {
            if let (Some(url), Some((text, base))) = (&sheet.u, self.text_of(sheet, found)) {
                // The look it was saved in stays, and its addresses are whole.
                let text = css::clean(&text, &base, self.dark, &|url| Some(url.to_string()));
                files.push(LiveFile::text(url, Role::Style, text.into_bytes()));
            }
        }
        let mut left = live::MOST_TEXT;
        files.retain(|file| {
            let fits = file.bytes.len() <= left;
            left -= if fits { file.bytes.len() } else { 0 };
            fits
        });
        let Kept { files: kept, known, .. } = self.kept(found);
        let kept: HashMap<Hash, File> = kept.into_iter().map(|file| (file.hash, file)).collect();
        for (url, hash) in known {
            if let Some(file) = kept.get(&hash).filter(|_| url.starts_with("http")) {
                let role = if file.mime.starts_with("font/") { Role::Font } else { Role::Picture };
                files.push(LiveFile { url, role, mime: file.mime, bytes: file.bytes.clone() });
            }
        }
        let mut seen = HashSet::new();
        files.retain(|file| seen.insert(live::key_of(&file.url)));
        // The page itself was too large: its scripts alone are no page.
        if files.first().is_none_or(|file| file.role != Role::Document) {
            files.clear();
        }
        files
    }

    /// The pictures and fonts that are kept.
    fn kept(&self, found: &HashMap<String, Vec<u8>>) -> Kept {
        let mut kept = Kept { files: Vec::new(), known: HashMap::new(), bytes: 0 };
        for url in self.best_images().into_iter().map(|i| &self.images[i].u) {
            kept.image(url, found);
        }
        for url in &self.backgrounds {
            kept.image(url, found);
        }
        for url in self.wanted_fonts(found) {
            kept.font(&url, found);
        }
        kept
    }

    /// The parts of the snapshot. `found` are the files that the engine had.
    pub fn build(&self, found: &HashMap<String, Vec<u8>>) -> Page {
        let mut kept = self.kept(found);
        let sheets: Vec<Option<(String, String)>> = self
            .sheets
            .iter()
            .map(|sheet| {
                let (text, base) = self.text_of(sheet, found)?;
                let text = css::clean(&text, &base, self.dark, &|url| kept.address(url));
                let media = css::clean(sheet.m.as_deref().unwrap_or_default(), "", self.dark, &|_| None);
                Some((kept.sheet(text)?, media))
            })
            .collect();
        let (blocks, links) = self.read();
        let html = Writer { capture: self, kept: &kept, sheets: &sheets }.page();
        let images = self
            .best_images()
            .into_iter()
            .map(|i| {
                let shown = &self.images[i];
                let inline = shown.u.starts_with("data:");
                Image {
                    url: if inline { String::new() } else { address::clean(&shown.u) },
                    alt: one_line(&shown.a),
                    width: shown.w,
                    height: shown.h,
                    file: kept.known.get(&shown.u).copied(),
                }
            })
            .filter(|image| image.file.is_some() || !image.url.is_empty())
            .collect();
        Page { html, blocks, links, images, files: kept.files }
    }

    /// The text in blocks, and the links.
    pub fn read(&self) -> (Vec<Block>, Vec<Link>) {
        let mut reader = Reader::default();
        for token in &self.body {
            match token {
                Token::Text(text) => reader.text(text),
                Token::Start(name, at) => reader.start(name, at),
                Token::End(_) => reader.end(),
            }
        }
        reader.flush();
        (reader.blocks, reader.links)
    }
}

fn one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split(|c: char| c.is_whitespace() || c.is_control()).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// Elements that start a line of their own. Which ones a site has turned into something else is not
/// known here; this is how a reader without style sheets shows them.
const BLOCKS: &[&str] = &[
    "address", "article", "aside", "blockquote", "body", "button", "caption", "center", "dd", "details", "dialog", "div", "dl",
    "dt", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hgroup", "hr", "li",
    "main", "menu", "nav", "ol", "option", "p", "pre", "search", "section", "select", "summary", "table", "tbody", "tfoot",
    "thead", "tr", "ul", "#hole", "#shadow",
];

fn is_block(name: &str) -> bool {
    BLOCKS.binary_search_by(|probe| order_key(probe).cmp(&order_key(name))).is_ok()
}

/// The names of ours stand at the end of the list.
fn order_key(name: &str) -> (bool, &str) {
    (name.starts_with('#'), name)
}

#[derive(Default)]
struct Reader {
    blocks: Vec<Block>,
    links: Vec<Link>,
    known: HashSet<String>,
    line: String,
    /// The open elements, each with the kind of line that it makes.
    open: Vec<(String, char)>,
    /// The open links: where each starts in `links`.
    link: Vec<(usize, String)>,
}

impl Reader {
    fn kind(&self) -> char {
        self.open.last().map_or('p', |(_, kind)| *kind)
    }

    fn start(&mut self, name: &str, at: &HashMap<String, Value>) {
        let kind = match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => name.chars().nth(1).unwrap_or('p'),
            "li" | "dt" | "dd" => 'l',
            "tr" => 'r',
            "blockquote" => 'q',
            "pre" => 'c',
            _ => self.kind(),
        };
        if is_block(name) || name == "br" {
            self.flush();
        } else if matches!(name, "td" | "th") && !self.line.trim().is_empty() {
            self.line.push_str(" | ");
        } else if matches!(name, "a" | "img" | "input") && !self.line.is_empty() {
            // Menus are often links side by side with nothing but style between them.
            self.line.push('\u{1}');
        }
        if name == "a"
            && let Some(url) = at.get("href").map(|v| address::clean_link(v.text())).filter(|u| u.starts_with("http"))
        {
            self.link.push((self.open.len(), url));
            self.links.push(Link { text: String::new(), url: String::new() });
        }
        self.open.push((name.to_string(), kind));
    }

    fn end(&mut self) {
        let Some((name, _)) = self.open.last() else { return };
        if is_block(name) {
            self.flush();
        }
        self.open.pop();
        if self.link.last().is_some_and(|(at, _)| *at == self.open.len())
            && let (Some((_, url)), Some(link)) = (self.link.pop(), self.links.pop())
        {
            let text = one_line(&link.text);
            if self.known.insert(url.clone()) {
                self.links.insert(self.links.len() - self.link.len(), Link { text, url });
            } else if !text.is_empty()
                && let Some(known) = self.links.iter_mut().find(|l| l.url == url && l.text.is_empty())
            {
                known.text = text;
            }
        }
    }

    fn text(&mut self, text: &str) {
        if !self.link.is_empty()
            && let Some(link) = self.links.last_mut()
            && link.text.len() < 400
        {
            link.text.push_str(text);
        }
        if self.kind() != 'c' {
            return self.line.push_str(text);
        }
        let mut lines = text.split('\n');
        self.line.push_str(lines.next().unwrap_or_default());
        for line in lines {
            self.flush();
            self.line.push_str(line);
        }
    }

    fn flush(&mut self) {
        if self.line.is_empty() {
            return;
        }
        let kind = self.kind();
        let line = std::mem::take(&mut self.line);
        let text = if kind == 'c' {
            line.replace('\t', "    ").replace(char::is_control, "").trim_end().to_string()
        } else {
            one_line(&line)
        };
        let text = crate::tabs::cut(&text, LONGEST_LINE).trim_end_matches(" |").trim_start_matches("| ").to_string();
        if !text.trim().is_empty() && text != "|" {
            self.blocks.push(Block { kind, text });
        }
    }
}

/// The files of a snapshot while it is put together.
struct Kept {
    files: Vec<File>,
    known: HashMap<String, Hash>,
    bytes: usize,
}

impl Kept {
    fn image(&mut self, url: &str, found: &HashMap<String, Vec<u8>>) {
        if self.known.contains_key(url) {
            return;
        }
        let decoded;
        let bytes = match found.get(url) {
            Some(bytes) => bytes,
            None => match crate::favicons::decode_data_url(url) {
                Some((_, bytes)) => {
                    decoded = bytes;
                    &decoded
                }
                None => return,
            },
        };
        if let Some((mime, bytes)) = images::to_keep(bytes) {
            self.add(url, mime, bytes);
        }
    }

    fn font(&mut self, url: &str, found: &HashMap<String, Vec<u8>>) {
        let Some(bytes) = found.get(url).filter(|b| b.len() <= LARGEST_FONT) else { return };
        let mime = match bytes.get(..4) {
            Some(b"wOF2") => "font/woff2",
            Some(b"wOFF") => "font/woff",
            Some(b"OTTO") => "font/otf",
            Some([0, 1, 0, 0]) => "font/ttf",
            _ => return,
        };
        self.add(url, mime, bytes.clone());
    }

    fn sheet(&mut self, text: String) -> Option<String> {
        let hash = self.add("", "text/css", text.into_bytes())?;
        Some(format!("/blob/{}", hex(&hash)))
    }

    fn add(&mut self, url: &str, mime: &'static str, bytes: Vec<u8>) -> Option<Hash> {
        let hash = hash_of(&bytes);
        // Text becomes about a quarter of its size, pictures and fonts are packed already.
        let size = if mime == "text/css" { bytes.len() / 4 } else { bytes.len() };
        if !self.files.iter().any(|f| f.hash == hash) {
            if self.bytes + size > MOST_FILES {
                return None;
            }
            self.bytes += size;
            self.files.push(File { hash, mime, bytes });
        }
        if !url.is_empty() {
            self.known.insert(url.to_string(), hash);
        }
        Some(hash)
    }

    fn address(&self, url: &str) -> Option<String> {
        self.known.get(url).map(|hash| format!("/blob/{}", hex(hash)))
    }
}

const NAMES: &[&str] = &[
    "a", "abbr", "acronym", "address", "area", "article", "aside", "b", "bdi", "bdo", "big", "blockquote", "br", "button",
    "caption", "center", "cite", "code", "col", "colgroup", "data", "datalist", "dd", "del", "details", "dfn", "dialog", "dir", "div",
    "dl", "dt", "em", "fieldset", "figcaption", "figure", "font", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header",
    "hgroup", "hr", "i", "img", "input", "ins", "kbd", "label", "legend", "li", "main", "map", "mark", "menu", "meter", "nav", "nobr",
    "ol", "optgroup", "option", "output", "p", "picture", "pre", "progress", "q", "rp", "rt", "ruby", "s", "samp", "search",
    "section", "select", "slot", "small", "span", "strike", "strong", "sub", "summary", "sup", "table", "tbody", "td", "textarea",
    "tfoot", "th", "thead", "time", "tr", "tt", "u", "ul", "var", "wbr",
];
/// What a drawing (SVG) is made of. No `image`: it would load one.
const DRAWN: &[&str] = &[
    "circle", "clipPath", "defs", "desc", "ellipse", "feBlend", "feColorMatrix", "feComposite", "feFlood", "feGaussianBlur",
    "feMerge", "feMergeNode", "feOffset", "filter", "foreignObject", "g", "line", "linearGradient", "marker", "mask", "path",
    "pattern", "polygon", "polyline", "radialGradient", "rect", "stop", "svg", "symbol", "text", "textPath", "title", "tspan", "use",
];
/// Inside these the parser of a page is out of the drawing: other elements, with other attributes.
const HOLDS_HTML: &[&str] = &["foreignObject", "desc", "title"];
/// Elements without content and without an end.
const EMPTY: &[&str] = &["area", "br", "col", "hr", "img", "input", "wbr"];

struct Writer<'a> {
    capture: &'a Capture,
    kept: &'a Kept,
    sheets: &'a [Option<(String, String)>],
}

impl Writer<'_> {
    fn page(&self) -> String {
        let mut out = String::with_capacity(self.capture.body.len() * 48);
        if !self.capture.quirks {
            out.push_str("<!DOCTYPE html>");
        }
        out.push_str("<html");
        self.attributes(&mut out, &self.capture.root, false);
        out.push_str("><head><title>");
        escape(&mut out, &one_line(&self.capture.title));
        out.push_str("</title>");
        self.capture.order.iter().for_each(|&i| self.sheet(&mut out, i));
        out.push_str("</head><body");
        self.attributes(&mut out, &self.capture.frame, false);
        out.push('>');
        self.body(&mut out);
        out.push_str("</body></html>");
        out
    }

    fn sheet(&self, out: &mut String, i: usize) {
        let Some(Some((file, media))) = self.sheets.get(i) else { return };
        let _ = write!(out, "<link rel=\"stylesheet\" href=\"{file}\"");
        if !media.is_empty() {
            out.push_str(" media=\"");
            escape(out, media);
            out.push('"');
        }
        out.push('>');
    }

    fn body(&self, out: &mut String) {
        let split = self.paragraphs_with_blocks();
        // How each open element ends.
        let mut open: Vec<(&str, String)> = Vec::new();
        for (n, token) in self.capture.body.iter().enumerate() {
            match token {
                Token::Text(text) => escape(out, text),
                Token::End(_) => {
                    if let Some((_, end)) = open.pop() {
                        out.push_str(&end);
                    }
                }
                Token::Start(name, at) if name.starts_with('#') => {
                    let end = match name.as_str() {
                        "#shadow" => {
                            out.push_str("<template shadowrootmode=\"open\">");
                            "</template>"
                        }
                        "#css" => {
                            if let Some(i) = at.get("i").and_then(Value::number) {
                                self.sheet(out, i);
                            }
                            ""
                        }
                        "#hole" => {
                            self.hole(out, at);
                            ""
                        }
                        _ => "",
                    };
                    open.push((name, end.to_string()));
                }
                Token::Start(name, at) => {
                    let in_svg = open.iter().rev().map(|(n, _)| *n).take_while(|n| !HOLDS_HTML.contains(n)).any(|n| n == "svg");
                    let drawn = in_svg || name == "svg";
                    let known = if drawn { DRAWN.contains(&name.as_str()) } else { NAMES.contains(&name.as_str()) || is_own_name(name) };
                    // The parser of a page would take these apart: a link in a link ends the first one.
                    let nested = matches!(name.as_str(), "a" | "button") && open.iter().any(|(n, _)| n == name);
                    let written = match name.as_str() {
                        "p" if split.contains(&n) => "div",
                        _ if nested => "span",
                        _ if known => name,
                        _ if drawn => "g",
                        _ => "span",
                    };
                    let _ = write!(out, "<{written}");
                    self.attributes(out, at, drawn);
                    if name == "a" && !nested
                        && let Some(url) = at.get("href").map(|v| address::clean_link(v.text())).filter(|u| u.starts_with("http"))
                    {
                        // Looks like a link and leads nowhere. An exported file has the address again.
                        out.push_str(" href=\"#\" data-to=\"");
                        escape(out, &url);
                        out.push('"');
                    }
                    if name == "img"
                        && let Some(shown) = at.get("#i").and_then(Value::number).and_then(|i| self.capture.images.get(i))
                    {
                        if let Some(file) = self.kept.address(&shown.u) {
                            let _ = write!(out, " src=\"{file}\"");
                        } else if shown.x > 0 && shown.y > 0 && !at.contains_key("width") {
                            let _ = write!(out, " width=\"{}\" height=\"{}\"", shown.x, shown.y);
                        }
                    }
                    if drawn && name == "svg" {
                        out.push_str(" xmlns=\"http://www.w3.org/2000/svg\"");
                    }
                    out.push('>');
                    let end = if EMPTY.contains(&written) { String::new() } else { format!("</{written}>") };
                    open.push((name, end));
                }
            }
        }
        while let Some((_, end)) = open.pop() {
            out.push_str(&end);
        }
    }

    /// Scripts can put a block into a `p`. The parser of a page would end the `p` there.
    fn paragraphs_with_blocks(&self) -> HashSet<usize> {
        let mut open: Vec<(usize, bool)> = Vec::new();
        let mut found = HashSet::new();
        for (n, token) in self.capture.body.iter().enumerate() {
            match token {
                Token::Start(name, _) => {
                    if is_block(name) && !matches!(name.as_str(), "button" | "option" | "select" | "#shadow" | "#hole" | "caption" | "tr" | "tbody" | "thead" | "tfoot")
                        && let Some((p, _)) = open.iter().rev().find(|(_, is_p)| *is_p)
                    {
                        found.insert(*p);
                    }
                    open.push((n, name == "p"));
                }
                Token::End(_) => {
                    open.pop();
                }
                Token::Text(_) => {}
            }
        }
        found
    }

    fn hole(&self, out: &mut String, at: &HashMap<String, Value>) {
        let size = |key: &str| at.get(key).and_then(Value::number).unwrap_or(0).min(10_000);
        out.push_str("<div class=\"");
        escape(out, at.get("class").map_or("", Value::text));
        let _ = write!(out, "\" style=\"width:{}px;height:{}px;background:rgba(128,128,128,.14);overflow:hidden\">", size("w"), size("h"));
        let poster = at.get("i").and_then(Value::number).and_then(|i| self.capture.images.get(i));
        if let Some(file) = poster.and_then(|shown| self.kept.address(&shown.u)) {
            let _ = write!(out, "<img alt=\"\" src=\"{file}\" style=\"width:100%;height:100%;object-fit:cover\">");
        }
        out.push_str("</div>");
    }

    fn attributes(&self, out: &mut String, at: &HashMap<String, Value>, drawn: bool) {
        let mut names: Vec<&String> = at.keys().filter(|name| is_harmless(name, drawn)).collect();
        names.sort_unstable();
        for name in names {
            let Value::Text(value) = &at[name] else { continue };
            let styled;
            // Only places in the same drawing. The script says so too, but a page can make its names up.
            if drawn && name.eq_ignore_ascii_case("href") && !value.starts_with('#') {
                continue;
            }
            let value = if name.eq_ignore_ascii_case("style") {
                styled = css::clean(value, &self.capture.base, self.capture.dark, &|url| self.kept.address(url));
                &styled
            } else if drawn && value.contains('(') {
                styled = css::clean(value, "", self.capture.dark, &|_| None);
                &styled
            } else {
                value
            };
            let _ = write!(out, " {name}=\"");
            escape(out, value);
            out.push('"');
        }
    }
}

/// `my-element`: an element that a site made itself. Without scripts it is only a name for its style.
fn is_own_name(name: &str) -> bool {
    name.contains('-') && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Attributes that load nothing, run nothing and lead nowhere.
fn is_harmless(name: &str, drawn: bool) -> bool {
    let simple = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("on") || lower == "data-to" {
        return false;
    }
    if drawn {
        // `href` only for places in the same drawing: see `attributes`.
        return simple(name) && !matches!(lower.as_str(), "src" | "xmlns") || lower == "viewbox";
    }
    const REFUSED: &[&str] = &[
        "action", "archive", "autofocus", "background", "cite", "classid", "codebase", "content", "data", "download", "form", "formaction", "href",
        "http-equiv", "is", "longdesc", "manifest", "name", "nonce", "ping", "popovertarget", "poster", "profile", "shadowrootmode", "src",
        "srcdoc", "srcset", "target", "usemap", "xmlns",
    ];
    simple(name) && !REFUSED.contains(&lower.as_str())
}

fn escape(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' | '\t' => out.push(c),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn capture(body: serde_json::Value) -> Capture {
        let page = json!({ "kind": "page", "url": "https://a.example/x", "base": "https://a.example/x", "title": "T <b>", "dark": true, "body": body,
            "sheets": [{ "c": "p{color:red}/* x */" }, { "u": "https://a.example/m.css", "m": "(prefers-color-scheme: dark)" }], "order": [0, 1],
            "images": [{ "u": "https://a.example/i.svg?token=1", "w": 40, "h": 40, "x": 40, "y": 40, "t": 0, "a": "A \n boat" }] });
        Capture::parse(&page.to_string()).unwrap()
    }

    fn html(body: serde_json::Value) -> String {
        let html = capture(body).build(&HashMap::new()).html;
        html.split_once("<body>").unwrap().1.trim_end_matches("</body></html>").to_string()
    }

    fn lines(body: serde_json::Value) -> Vec<String> {
        capture(body).read().0.into_iter().map(|b| format!("{} {}", b.kind, b.text)).collect()
    }

    #[test]
    fn only_a_page_is_read() {
        assert!(Capture::parse("").is_none());
        assert!(Capture::parse("{\"kind\":\"none\"}").is_none());
        assert!(Capture::parse("null").is_none());
        let wrapped = json!({ "result": { "type": "string", "value": "{\"kind\":\"page\",\"title\":\"é\"}" } }).to_string();
        assert_eq!(Capture::parse(&wrapped).unwrap().title, "é");
        // Deeper than any parser of nested lists would go.
        let deep = (0..5000).map(|_| json!(["div", {}])).chain([json!("in")]).collect::<Vec<_>>();
        assert_eq!(lines(json!(deep)), ["p in"]);
    }

    #[test]
    fn nothing_that_runs_or_loads_is_written() {
        let body = json!([
            ["div", { "onclick": "alert(1)", "class": "a\"><script>", "style": "background:url(https://t.example/x)", "data-to": "x" }],
            "<script>alert(1)</script>", 0,
            ["script", {}], "alert(1)", 0,
            ["iframe", { "src": "https://t.example/", "srcdoc": "<script>" }], 0,
            ["form", { "action": "https://t.example/" }], ["input", { "type": "text", "value": "typed", "autofocus": "" }], 0, 0,
            ["img", { "src": "https://t.example/x.png", "srcset": "y 2x", "onerror": "x" }], 0,
            ["x:y", {}], 0, ["svg", { "onload": "x" }], ["script", {}], 0, ["use", { "href": "#a", "xlink:href": "#a" }], 0, ["image", { "href": "#x" }], 0, 0,
            ["a", { "href": "https://a.example/y?token=1&b=2", "ping": "https://t.example/", "target": "_top" }], "to", 0
        ]);
        let html = html(body);
        for bad in ["<script", "onclick", "onload", "onerror", "t.example", "<iframe", "srcdoc", "action", "srcset", "ping", "target", "xlink", "<image", "token", "autofocus"] {
            assert!(!html.contains(bad), "{bad} in {html}");
        }
        assert!(html.contains("<a href=\"#\" data-to=\"https://a.example/y?b=2\">to</a>"), "{html}");
        assert!(html.contains("class=\"a&quot;&gt;&lt;script&gt;\""), "{html}");
        assert!(html.starts_with("<div class="), "{html}");
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"), "{html}");
    }

    #[test]
    fn a_drawing_brings_no_address_either() {
        let body = json!([
            ["svg", { "STYLE": "fill:URL(https://t.example/a)", "fill": "URL(https://t.example/b)", "mask": "u\\72l(https://t.example/c)" }],
            ["use", { "href": "https://t.example/d.svg#x", "HREF": "//t.example/e.svg#x" }], 0, ["use", { "href": "#a" }], 0,
            ["desc", {}], ["img", { "srcset": "https://t.example/f 2x", "data": "https://t.example/g" }], 0, 0,
            ["title", {}], ["foreignObject", {}], ["p", { "background": "https://t.example/h" }], "in", 0, 0, 0, 0
        ]);
        let html = html(body);
        assert!(!html.contains("t.example") && html.contains("href=\"#a\"") && html.contains("in</p>"), "{html}");
    }

    #[test]
    fn what_a_parser_would_take_apart_stays_together() {
        assert_eq!(html(json!([["p", {}], "a", ["div", {}], "b", 0, 0])), "<div>a<div>b</div></div>");
        assert_eq!(html(json!([["p", {}], "a", ["b", {}], "b", 0, 0])), "<p>a<b>b</b></p>");
        let nested = html(json!([["a", { "href": "https://a.example/" }], ["a", { "href": "https://b.example/", "class": "c" }], "x", 0, 0]));
        assert_eq!(nested, "<a href=\"#\" data-to=\"https://a.example/\"><span class=\"c\">x</span></a>");
        assert_eq!(html(json!([["my-card", {}], ["#shadow", {}], ["#css", { "i": 0 }], 0, "in", 0, 0])).matches("shadowrootmode").count(), 1);
        assert_eq!(html(json!([["br", {}], 0, ["div", {}], "open"])), "<br><div>open</div>");
    }

    #[test]
    fn files_are_named_by_their_content() {
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec();
        let found = HashMap::from([
            ("https://a.example/m.css".to_string(), b"a{background:url(i.svg?token=1)}".to_vec()),
            ("https://a.example/i.svg?token=1".to_string(), svg.clone()),
        ]);
        let capture = capture(json!([["img", { "#i": 0, "alt": "x" }], 0]));
        assert_eq!(capture.wanted(), ["https://a.example/m.css", "https://a.example/i.svg?token=1"]);
        let page = capture.build(&found);
        let picture = format!("/blob/{}", hex(&hash_of(&svg)));
        assert!(page.html.contains(&format!("src=\"{picture}\"")), "{}", page.html);
        assert_eq!(page.files.len(), 3);
        assert_eq!(page.files[1].bytes, b"p{color:red}/**/");
        assert_eq!(String::from_utf8_lossy(&page.files[2].bytes), format!("a{{background:url(\"{picture}\")}}"));
        assert!(page.html.contains("media=\"(min-width:0)\""), "{}", page.html);
        assert!(page.html.contains("<title>T &lt;b&gt;</title>"), "{}", page.html);
        let image = &page.images[0];
        assert_eq!((image.url.as_str(), image.alt.as_str(), image.file), ("https://a.example/i.svg", "A boat", Some(hash_of(&svg))));
    }

    #[test]
    fn scripts_are_kept_only_when_asked() {
        let found: HashMap<String, Vec<u8>> = [
            ("https://a.example/x?1", "<script src=app.js></script>"),
            ("https://a.example/app.js", "run()"),
            ("https://a.example/m.css", "a{background:url(i.png)}"),
        ]
        .map(|(url, text)| (url.to_string(), text.as_bytes().to_vec()))
        .into();
        let mut capture = capture(json!([["p", {}], "x", 0]));
        assert!(capture.live(&found).is_empty(), "nobody asked");
        assert!(!capture.wanted().iter().any(|url| url.ends_with(".js")));
        capture.document = "https://a.example/x?1".into();
        capture.scripts = ["app.js", "app.js#again", "gone.js"].map(|name| format!("https://a.example/{name}")).to_vec();
        assert_eq!(capture.wanted()[..2], ["https://a.example/x?1", "https://a.example/app.js"], "the page itself first");
        let files = capture.live(&found);
        let shown: Vec<_> = files.iter().map(|f| (f.role, f.url.as_str(), f.mime)).collect();
        assert_eq!(
            shown,
            [
                (Role::Document, "https://a.example/x?1", "text/plain"),
                (Role::Script, "https://a.example/app.js", "text/plain"),
                (Role::Style, "https://a.example/m.css", "text/plain"),
            ]
        );
        assert!(String::from_utf8_lossy(&files[2].bytes).contains("https://a.example/i.png"));
        // The copy that is only looked at has no script in either case.
        assert!(!capture.build(&found).html.contains("<script"));
        assert!(capture.live(&HashMap::new()).is_empty(), "the engine has nothing");
        capture.rendered = "<p>now".into();
        assert_eq!(capture.live(&found)[0].bytes, found["https://a.example/x?1"], "what the server sent is better");
        let now = &capture.live(&HashMap::new())[0];
        assert_eq!((now.url.as_str(), now.bytes.as_slice()), ("https://a.example/x?1", b"<p>now".as_slice()));
        let large = HashMap::from([("https://a.example/x?1".to_string(), vec![b'x'; live::MOST_TEXT + 1]), ("https://a.example/app.js".to_string(), vec![b'x'])]);
        assert!(capture.live(&large).is_empty(), "too large, and its scripts alone are no page");
    }

    #[test]
    fn text_is_read_in_blocks() {
        let body = json!([
            ["h2", {}], "Hull ", ["span", {}], "and keel", 0, 0,
            ["div", {}], "One ", ["b", {}], "two", 0, ["p", {}], "Three", 0, "four", 0,
            ["ul", {}], ["li", {}], "A", ["ul", {}], ["li", {}], "B", 0, 0, 0, 0,
            ["table", {}], ["tr", {}], ["td", {}], "x", 0, ["td", {}], "y", 0, 0, ["tr", {}], ["td", {}], 0, ["td", {}], "z", 0, 0, 0,
            ["pre", {}], "a\n  b\n", 0, ["blockquote", {}], ["p", {}], "Q", 0, 0,
            ["nav", {}], ["a", { "href": "https://a.example/1" }], "Home", 0, ["a", { "href": "https://a.example/2" }], "News", 0, 0,
        ]);
        assert_eq!(
            lines(body),
            ["2 Hull and keel", "p One two", "p Three", "p four", "l A", "l B", "r x | y", "r z", "c a", "c   b", "q Q", "p Home News"]
        );
    }

    #[test]
    fn links_are_listed_once_with_their_text() {
        let body = json!([
            ["a", { "href": "https://a.example/1?utm_source=x" }], ["img", {}], 0, 0,
            ["a", { "href": "https://a.example/1" }], "One ", ["b", {}], "more", 0, 0,
            ["a", { "href": "https://b.example/2#part" }], "Two", 0, ["a", {}], "no address", 0
        ]);
        let links = capture(body).read().1;
        let shown: Vec<_> = links.iter().map(|l| (l.text.as_str(), l.url.as_str())).collect();
        assert_eq!(shown, [("One more", "https://a.example/1"), ("Two", "https://b.example/2#part")]);
    }

    #[test]
    fn the_same_content_has_the_same_hash() {
        let page = |id: &str, text: &str| capture(json!([["p", { "class": id }], text, 0, ["a", { "href": format!("https://a.example/1?r={id}") }], "x", 0])).content();
        assert_eq!(page("a", "text"), page("b", "text"), "classes and numbers behind a link change with every visit");
        assert_ne!(page("a", "text"), page("a", "other"));
    }

    #[test]
    fn the_list_of_blocks_is_in_order() {
        assert!(BLOCKS.windows(2).all(|w| order_key(w[0]) < order_key(w[1])));
        assert!(is_block("div") && is_block("#hole") && !is_block("span") && !is_block("td"));
    }
}
