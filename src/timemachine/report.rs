//! What the page of the Time Machine shows and gives away: two snapshots side by side, and a saved
//! page as a file. Runs on the thread of [`super::library`].

use std::collections::HashMap;
use std::fmt::Write as _;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde_json::{Value, json};

use super::address;
use super::diff::{self, Change};
use super::page::{Block, Image, Link, hex};
use super::store::{Snapshot, Store, compare_images, compare_links, from_hex};

/// Lines around a change that stay the same.
const CONTEXT: usize = 3;
/// The page draws no more rows than this.
const MOST_ROWS: usize = 6000;

type Answer<T> = rusqlite::Result<T>;

/// Snapshot `a` (before) against `b` (after). `all` keeps the lines that are the same.
pub fn compare(store: &Store, a: i64, b: i64, all: bool) -> Answer<Value> {
    let (before, after) = (store.snapshot(a)?, store.snapshot(b)?);
    let (old, new) = (store.blocks(a)?, store.blocks(b)?);
    let runs = diff::runs(&texts(&old), &texts(&new));
    let (added, removed) = diff::count(&runs);
    let (rows, cut) = rows(&old, &new, &runs, all);
    let (links, link_counts) = links(&store.links(a)?, &store.links(b)?);
    let (images, image_counts) = images(&store.images(a)?, &store.images(b)?);
    Ok(json!({
        "a": before,
        "b": after,
        "added": added,
        "removed": removed,
        "rows": rows,
        "cut": cut,
        "links": links,
        "linkCounts": link_counts,
        "images": images,
        "imageCounts": image_counts,
    }))
}

fn texts(blocks: &[Block]) -> Vec<&str> {
    blocks.iter().map(|b| b.text.as_str()).collect()
}

/// `[0, a, b, kind, text]` is in both, `[1, count]` stands for lines that are left out,
/// `[2, a, kind, text]` was removed, `[3, b, kind, text]` was added and
/// `[4, a, b, kind, [[words, same]…], [[words, same]…]]` is one line that changed.
fn rows(old: &[Block], new: &[Block], runs: &[diff::Run], all: bool) -> (Vec<Value>, bool) {
    let mut out = Vec::new();
    let same = |out: &mut Vec<Value>, i: usize, j: usize| {
        out.push(json!([0, i + 1, j + 1, old[i].kind, old[i].text]));
    };
    let mut at = 0;
    while at < runs.len() && out.len() < MOST_ROWS {
        let run = &runs[at];
        match run.change {
            Change::Same => {
                let count = run.old.len();
                let head = if at == 0 { 0 } else { CONTEXT };
                let tail = if at + 1 == runs.len() { 0 } else { CONTEXT };
                if all || count <= head + tail + 1 {
                    let left = MOST_ROWS - out.len();
                    (0..count.min(left)).for_each(|n| same(&mut out, run.old.start + n, run.new.start + n));
                } else {
                    (0..head).for_each(|n| same(&mut out, run.old.start + n, run.new.start + n));
                    out.push(json!([1, count - head - tail]));
                    (count - tail..count).for_each(|n| same(&mut out, run.old.start + n, run.new.start + n));
                }
            }
            // What was removed and what came for it stand together.
            Change::Removed | Change::Added => {
                let next = runs.get(at + 1).filter(|next| run.change == Change::Removed && next.change == Change::Added);
                let added = next.map_or(run.new.clone(), |next| next.new.clone());
                pair(&old[run.old.clone()], &new[added.clone()], run.old.start, added.start, &mut out);
                at += usize::from(next.is_some());
            }
        }
        at += 1;
    }
    let cut = out.len() >= MOST_ROWS;
    out.truncate(MOST_ROWS);
    (out, cut)
}

/// Removed and added lines: the ones that are the same line with other words are shown as one.
fn pair(old: &[Block], new: &[Block], at_a: usize, at_b: usize, out: &mut Vec<Value>) {
    // Lines that were moved apart are found again a little further down.
    const LOOK: usize = 4;
    let mut j = 0;
    for (i, line) in old.iter().enumerate() {
        let found = (j..new.len().min(j + LOOK)).find_map(|n| {
            let words = diff::words(&line.text, &new[n].text).filter(|_| line.kind == new[n].kind)?;
            Some((n, words))
        });
        match found {
            Some((n, (before, after))) => {
                (j..n).for_each(|n| out.push(json!([3, at_b + n + 1, new[n].kind, new[n].text])));
                out.push(json!([4, at_a + i + 1, at_b + n + 1, line.kind, before, after]));
                j = n + 1;
            }
            None => out.push(json!([2, at_a + i + 1, line.kind, line.text])),
        }
    }
    (j..new.len()).for_each(|n| out.push(json!([3, at_b + n + 1, new[n].kind, new[n].text])));
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize)]
struct Counts {
    added: usize,
    removed: usize,
    changed: usize,
}

/// What came, went or changed. A link that kept its words or its address is the same link.
fn links(old: &[Link], new: &[Link]) -> (Vec<Value>, Counts) {
    let changes = compare_links(old, new);
    let gone: Vec<usize> = changes.iter().filter(|c| c.0 == Change::Removed).map(|c| c.1).collect();
    let came: Vec<usize> = changes.iter().filter(|c| c.0 == Change::Added).map(|c| c.1).collect();
    let mut by_text: HashMap<&str, Vec<usize>> = HashMap::new();
    for &i in &gone {
        by_text.entry(old[i].text.as_str()).or_default().push(i);
    }
    let mut counts = Counts::default();
    let mut out = Vec::new();
    let mut moved = Vec::new();
    let mut fresh = Vec::new();
    for i in came {
        let link = &new[i];
        match by_text.get_mut(link.text.as_str()).filter(|_| !link.text.is_empty()).and_then(Vec::pop) {
            Some(before) => {
                moved.push(before);
                out.push(json!({ "is": "changed", "text": link.text, "url": link.url, "wasUrl": old[before].url }));
            }
            None => fresh.push(json!({ "is": "added", "text": link.text, "url": link.url })),
        }
    }
    let names: HashMap<&str, &str> = old.iter().map(|l| (l.url.as_str(), l.text.as_str())).collect();
    for link in new {
        if let Some(before) = names.get(link.url.as_str()).filter(|before| **before != link.text) {
            out.push(json!({ "is": "changed", "text": link.text, "url": link.url, "wasText": before }));
        }
    }
    counts.changed = out.len();
    counts.added = fresh.len();
    out.extend(fresh);
    for i in gone.into_iter().filter(|i| !moved.contains(i)) {
        counts.removed += 1;
        out.push(json!({ "is": "removed", "text": old[i].text, "url": old[i].url }));
    }
    (out, counts)
}

fn picture(image: &Image) -> Value {
    json!({ "url": image.url, "alt": image.alt, "width": image.width, "height": image.height, "file": image.file.map(|f| hex(&f)) })
}

/// The text of a snapshot for the page: `[[kind, text]…]`.
pub fn text(store: &Store, id: i64) -> Answer<Value> {
    Ok(store.blocks(id)?.iter().map(|b| json!([b.kind, b.text])).collect())
}

/// Its links. `outside`: to another website.
pub fn all_links(store: &Store, id: i64) -> Answer<Value> {
    let own = [store.snapshot(id)?.domain];
    let outside = |url: &str| address::domain_of(url).is_some_and(|d| !address::is_listed(&d, &own));
    let links = store.links(id)?;
    Ok(links.iter().map(|l| json!({ "text": l.text, "url": l.url, "outside": outside(&l.url) })).collect())
}

/// Its pictures. `bytes`: what the saved file takes.
pub fn all_images(store: &Store, id: i64) -> Answer<Value> {
    let shown = |image: &Image| {
        let mut shown = picture(image);
        if let Some(file) = &image.file {
            shown["bytes"] = store.file_size(file)?.into();
        }
        Ok(shown)
    };
    store.images(id)?.iter().map(shown).collect()
}

/// The same for pictures: one with another content under the same address has changed.
fn images(old: &[Image], new: &[Image]) -> (Vec<Value>, Counts) {
    let changes = compare_images(old, new);
    let place = |image: &Image| address::without_query(&image.url).to_string();
    let mut gone: Vec<usize> = changes.iter().filter(|c| c.0 == Change::Removed).map(|c| c.1).collect();
    let mut counts = Counts::default();
    let (mut out, mut fresh) = (Vec::new(), Vec::new());
    for i in changes.iter().filter(|c| c.0 == Change::Added).map(|c| c.1) {
        let image = &new[i];
        let before = gone.iter().position(|&g| !image.url.is_empty() && place(&old[g]) == place(image));
        let mut shown = picture(image);
        match before {
            Some(at) => {
                shown["is"] = "changed".into();
                shown["was"] = picture(&old[gone.remove(at)]);
                out.push(shown);
            }
            None => {
                shown["is"] = "added".into();
                fresh.push(shown);
            }
        }
    }
    (counts.changed, counts.added, counts.removed) = (out.len(), fresh.len(), gone.len());
    out.extend(fresh);
    out.extend(gone.into_iter().map(|i| {
        let mut shown = picture(&old[i]);
        shown["is"] = "removed".into();
        shown
    }));
    (out, counts)
}

/// The text of a snapshot as Markdown, with where it comes from at the top.
pub fn markdown(snapshot: &Snapshot, blocks: &[Block], saved: &str) -> String {
    let title = if snapshot.title.is_empty() { &snapshot.url } else { &snapshot.title };
    let mut out = format!("---\ntitle: {}\nurl: {}\nsaved: {saved}\nsha256: {}\n---\n", json!(title), snapshot.url, snapshot.hash);
    let mut before = ' ';
    for block in blocks {
        let text = &block.text;
        // Lines of a list, a table or a program belong together.
        if !(matches!(block.kind, 'l' | 'c') && before == block.kind || is_table(before) && is_table(block.kind)) {
            if before == 'c' {
                out.push_str("```\n");
            }
            out.push('\n');
            if block.kind == 'c' {
                out.push_str("```\n");
            }
        }
        let _ = match block.kind {
            kind @ '1'..='6' => writeln!(out, "{} {text}", "#".repeat(kind.to_digit(10).unwrap_or(1) as usize)),
            'l' => writeln!(out, "- {text}"),
            'q' => writeln!(out, "> {text}"),
            'r' => {
                let head = if is_table(before) { "" } else { &format!("\n|{}", " --- |".repeat(text.split(" | ").count())) };
                writeln!(out, "| {text} |{head}")
            }
            _ => writeln!(out, "{text}"),
        };
        before = block.kind;
    }
    if before == 'c' {
        out.push_str("```\n");
    }
    out
}

fn is_table(kind: char) -> bool {
    kind == 'r'
}

/// Only the words, a line for each block and an empty one before a heading.
pub fn plain(blocks: &[Block]) -> String {
    blocks.iter().fold(String::new(), |mut out, block| {
        if block.kind.is_ascii_digit() && !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&block.text);
        out.push('\n');
        out
    })
}

pub fn link_list(links: &[Link]) -> String {
    links.iter().fold(String::new(), |mut out, link| {
        let text = if link.text.is_empty() { &link.url } else { &link.text };
        let _ = writeln!(out, "- [{}](<{}>)", text.replace(['[', ']'], ""), link.url);
        out
    })
}

/// What the file of a saved page may load: nothing but itself.
const FILE_POLICY: &str = "default-src 'none'; img-src data:; style-src 'unsafe-inline' data:; font-src data:; base-uri 'none'; form-action 'none'";

/// The saved page as one file that opens anywhere. Its links lead to the internet again; it still has
/// no script and asks for nothing when it opens.
pub fn html(store: &Store, id: i64) -> Answer<String> {
    let page = store.html(id)?;
    let policy = format!("<meta http-equiv=\"Content-Security-Policy\" content=\"{FILE_POLICY}\">");
    let page = page.replacen("<head>", &format!("<head><meta charset=\"utf-8\">{policy}"), 1).replace("href=\"#\" data-to=\"", "href=\"");
    Ok(with_files(store, id, &page, 0))
}

/// Every `/blob/<hash>` becomes the file itself. Style sheets name files too. A page can write such an
/// address into its text: only files of its own snapshot go in.
fn with_files(store: &Store, id: i64, text: &str, depth: u8) -> String {
    const ROUTE: &str = "/blob/";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(ROUTE) {
        out.push_str(&rest[..at]);
        let digits = rest.get(at + ROUTE.len()..at + ROUTE.len() + 64);
        let file = digits.and_then(from_hex).and_then(|hash| store.file_of(id, &hash).ok().flatten());
        let Some((mime, bytes)) = file else {
            out.push_str(ROUTE);
            rest = &rest[at + ROUTE.len()..];
            continue;
        };
        let bytes = match std::str::from_utf8(&bytes) {
            Ok(sheet) if mime == "text/css" && depth == 0 => with_files(store, id, sheet, 1).into_bytes(),
            _ => bytes,
        };
        let _ = write!(out, "data:{mime};base64,{}", BASE64.encode(bytes));
        rest = &rest[at + ROUTE.len() + 64..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::timemachine::page::Capture;
    use crate::timemachine::store::{Commit, Kind, Saved};

    fn blocks(text: &str) -> Vec<Block> {
        text.lines().map(|l| Block { kind: l.chars().next().unwrap(), text: l[1..].to_string() }).collect()
    }

    fn rows_of(old: &str, new: &str, all: bool) -> Vec<Value> {
        let (old, new) = (blocks(old), blocks(new));
        rows(&old, &new, &diff::runs(&texts(&old), &texts(&new)), all).0
    }

    #[test]
    fn a_line_with_other_words_is_one_row() {
        assert_eq!(
            rows_of("1News\npThe price is 10 euros\npOld line", "1News\npThe price is 12 euros\npSomething new here", false),
            [
                json!([0, 1, 1, '1', "News"]),
                json!([4, 2, 2, 'p', [["The price is ", true], ["10", false], [" euros", true]], [["The price is ", true], ["12", false], [" euros", true]]]),
                json!([2, 3, 'p', "Old line"]),
                json!([3, 3, 'p', "Something new here"]),
            ]
        );
        // A line that was put between two that changed is still a line of its own.
        let rows = rows_of("pAlpha beta gamma\npDelta epsilon zeta", "pBrand new\npAlpha beta gemma\npDelta epsilon zeta!", false);
        assert_eq!(rows.iter().map(|r| r[0].as_i64().unwrap()).collect::<Vec<_>>(), [3, 4, 4]);
    }

    #[test]
    fn unchanged_lines_are_left_out() {
        let old: Vec<String> = (0..40).map(|n| format!("pLine {n}")).collect();
        let mut new = old.clone();
        new[20] = "pNothing alike".into();
        let short = rows_of(&old.join("\n"), &new.join("\n"), false);
        let kinds: Vec<i64> = short.iter().map(|r| r[0].as_i64().unwrap()).collect();
        assert_eq!(kinds, [1, 0, 0, 0, 2, 3, 0, 0, 0, 1]);
        assert_eq!((&short[0], &short[9]), (&json!([1, 17]), &json!([1, 16])));
        assert_eq!(rows_of(&old.join("\n"), &new.join("\n"), true).len(), 41);
        assert_eq!(rows_of("pa\npb", "pa\npb", false), [json!([1, 2])], "nothing changed");
        assert!(rows_of("", "", true).is_empty());
    }

    #[test]
    fn links_and_pictures_that_changed() {
        let link = |text: &str, url: &str| Link { text: text.into(), url: url.into() };
        let old = [link("Home", "https://a/"), link("Shop", "https://a/shop"), link("Old", "https://a/old"), link("Name", "https://a/n")];
        let new = [link("Home", "https://a/"), link("Shop", "https://a/store"), link("New", "https://a/new"), link("Names", "https://a/n")];
        let (rows, counts) = links(&old, &new);
        assert_eq!(counts, Counts { added: 1, removed: 1, changed: 2 });
        let seen: Vec<_> = rows.iter().map(|r| (r["is"].as_str().unwrap(), r["url"].as_str().unwrap())).collect();
        assert_eq!(seen, [("changed", "https://a/store"), ("changed", "https://a/n"), ("added", "https://a/new"), ("removed", "https://a/old")]);
        assert_eq!((&rows[0]["wasUrl"], &rows[1]["wasText"]), (&json!("https://a/shop"), &json!("Name")));

        let image = |url: &str, file: u8| Image { url: url.into(), alt: String::new(), width: 1, height: 1, file: Some([file; 32]) };
        let (rows, counts) = images(&[image("https://a/1.png?v=1", 1), image("https://a/2.png", 2)], &[image("https://a/1.png?v=2", 3), image("https://a/3.png", 4)]);
        assert_eq!(counts, Counts { added: 1, removed: 1, changed: 1 });
        assert_eq!(rows[0]["was"]["file"], hex(&[1; 32]));
    }

    #[test]
    fn a_saved_page_as_files() {
        let mut store = Store::open_in_memory().unwrap();
        let capture = Capture::parse(
            &json!({ "kind": "page", "url": "https://a.example/", "base": "https://a.example/", "title": "T", "width": 800,
                "body": [["h1", {}], "Hi", 0, ["ul", {}], ["li", {}], "one", 0, ["li", {}], "two", 0, 0,
                    ["table", {}], ["tr", {}], ["td", {}], "a", 0, ["td", {}], "b", 0, 0, ["tr", {}], ["td", {}], "c", 0, ["td", {}], "d", 0, 0, 0,
                    ["a", { "href": "https://a.example/next?x=1&y=2" }], "Next", 0, ["pre", {}], "x\n y", 0],
                "sheets": [{ "c": "h1{background:url(https://a.example/p.png)}" }], "order": [0],
                "backgrounds": ["https://a.example/p.png"] })
            .to_string(),
        )
        .unwrap();
        let mut png = Vec::new();
        image::RgbImage::new(2, 2).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let page = capture.build(&HashMap::from([("https://a.example/p.png".to_string(), png)]));
        let commit = Commit { url: "https://a.example/", domain: "a.example", title: "T", kind: Kind::Auto, now: 1, content: capture.content(), width: 800, page: &page, scripts: false };
        let Saved::New(snapshot) = store.save(&commit).unwrap() else { panic!() };

        let file = html(&store, snapshot.id).unwrap();
        assert!(!file.contains("/blob/") && !file.contains("data-to"), "{file}");
        assert!(file.contains("href=\"https://a.example/next?x=1&amp;y=2\"") && file.contains("Content-Security-Policy"), "{file}");
        let sheet = file.split("data:text/css;base64,").nth(1).unwrap().split('"').next().unwrap();
        let sheet = String::from_utf8(BASE64.decode(sheet).unwrap()).unwrap();
        assert!(sheet.contains("url(\"data:image/png;base64,"), "{sheet}");

        let blocks = store.blocks(snapshot.id).unwrap();
        let text = markdown(&snapshot, &blocks, "2026-12-27");
        assert!(text.ends_with("---\n\n# Hi\n\n- one\n- two\n\n| a | b |\n| --- | --- |\n| c | d |\n\nNext\n\n```\nx\n y\n```\n"), "{text}");
        assert_eq!(plain(&blocks), "Hi\none\ntwo\na | b\nc | d\nNext\nx\n y\n");
        assert_eq!(link_list(&store.links(snapshot.id).unwrap()), "- [Next](<https://a.example/next?x=1&y=2>)\n");
        let same = compare(&store, snapshot.id, snapshot.id, false).unwrap();
        assert_eq!((&same["added"], &same["removed"], &same["links"]), (&json!(0), &json!(0), &json!([])));
        assert!(compare(&store, 1, 99, false).is_err());
    }
}
