//! Turns the Markdown of a GitHub release into what the update card shows: one short paragraph
//! and a few highlights, as plain text. The page adds them with `textContent`, so nothing in a
//! release can become markup.
//!
//! The text on GitHub is in English. A hidden comment that starts with a language (`<!-- pt-BR`)
//! holds the same news for the people who use the browser in it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::i18n;

const MAX_HIGHLIGHTS: usize = 5;
const SUMMARY_CHARS: usize = 280;
const HIGHLIGHT_CHARS: usize = 150;
/// A sentence longer than this is cut at a word: nobody reads a wall of text in a card.
const LONGEST_SENTENCE: usize = 340;

/// Sections that say how to download and check the files, not what changed.
const NOT_NEWS: [&str; 11] = [
    "download",
    "verify",
    "integrity",
    "checksum",
    "sha256",
    "known",
    "limitation",
    "install",
    "security notice",
    "full changelog",
    "new contributors",
];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Notes {
    pub summary: String,
    pub highlights: Vec<Highlight>,
    /// The same news by language, without translations of their own.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub translations: BTreeMap<String, Notes>,
}

impl Notes {
    /// The news in `language`, or as they were written.
    pub fn for_language(&self, language: &str) -> &Notes {
        self.translations.get(language).unwrap_or(self)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Highlight {
    pub title: String,
    pub text: String,
}

/// Reads the news of a release and their translations.
pub fn read(markdown: &str) -> Notes {
    Notes { translations: translations(markdown), ..news(markdown) }
}

fn translations(markdown: &str) -> BTreeMap<String, Notes> {
    let mut found = BTreeMap::new();
    let mut rest = markdown;
    while let Some((_, comment)) = rest.split_once("<!--") {
        let Some((text, after)) = comment.split_once("-->") else { break };
        rest = after;
        let (name, text) = text.split_once('\n').unwrap_or((text, ""));
        let language = i18n::available_languages().into_iter().find(|(code, _)| *code == name.trim());
        let notes = news(text);
        if let Some((code, _)) = language
            && !notes.summary.is_empty()
        {
            found.insert(code.to_string(), notes);
        }
    }
    found
}

/// Reads the first paragraph and the first item of each group of changes.
fn news(markdown: &str) -> Notes {
    let mut summary = String::new();
    // One list per heading, so the highlights cover the release instead of its first topic.
    let mut groups: Vec<Vec<String>> = vec![Vec::new()];
    let mut skipping = false;
    let mut skip_level = 0;
    let mut in_code = false;
    let mut in_comment = false;
    let mut seen_heading = false;
    let mut paragraph_open = false;
    let mut item_open = false;

    for raw in markdown.lines() {
        let line = raw.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_comment || line.starts_with("<!--") {
            in_comment = !line.contains("-->");
            continue;
        }
        if in_code {
            continue;
        }
        if line.is_empty() {
            paragraph_open = false;
            item_open = false;
            continue;
        }
        if line.starts_with('#') {
            let level = line.bytes().take_while(|&b| b == b'#').count();
            if !skipping || level <= skip_level {
                let title = line.trim_start_matches('#').to_lowercase();
                skipping = NOT_NEWS.iter().any(|word| title.contains(word));
                skip_level = level;
            }
            // The title of the page itself ("Gunwale 1.0") does not start the news.
            seen_heading |= level > 1 && !summary.is_empty();
            groups.push(Vec::new());
            paragraph_open = false;
            item_open = false;
            continue;
        }
        let noise =
            line.starts_with(['>', '|', '<', '!']) || line.bytes().all(|b| matches!(b, b'-' | b'*' | b'_' | b'='));
        if skipping || noise {
            paragraph_open = false;
            item_open = false;
            continue;
        }
        let item = ["- ", "* ", "+ "].iter().find_map(|mark| line.strip_prefix(mark));
        if let Some(item) = item {
            // An item inside another one is a detail.
            item_open = raw.len() - raw.trim_start().len() < 2;
            if item_open && let Some(group) = groups.last_mut() {
                group.push(item.to_string());
            }
        } else if item_open {
            if let Some(item) = groups.last_mut().and_then(|g| g.last_mut()) {
                item.push(' ');
                item.push_str(line);
            }
        } else if !seen_heading && (summary.is_empty() || paragraph_open) {
            if !summary.is_empty() {
                summary.push(' ');
            }
            summary.push_str(line);
            paragraph_open = true;
        }
    }

    groups.retain(|g| !g.is_empty());
    let mut highlights = Vec::new();
    let deepest = groups.iter().map(Vec::len).max().unwrap_or(0);
    for row in 0..deepest {
        for group in &groups {
            if let Some(item) = group.get(row)
                && highlights.len() < MAX_HIGHLIGHTS
                && let Some(h) = highlight(item)
            {
                highlights.push(h);
            }
        }
    }
    Notes { summary: sentences(&plain(&summary), SUMMARY_CHARS), highlights, translations: BTreeMap::new() }
}

/// `**Title:** text` becomes a title and the first sentence of its text.
fn highlight(item: &str) -> Option<Highlight> {
    let item = item.strip_prefix("[ ] ").or_else(|| item.strip_prefix("[x] ")).unwrap_or(item);
    let bold = ["**", "__"].iter().find_map(|mark| {
        let (title, rest) = item.strip_prefix(mark)?.split_once(mark)?;
        Some((plain(title), plain(rest)))
    });
    let (title, text) = bold.unwrap_or_else(|| (String::new(), plain(item)));
    let title = title.trim_end_matches([':', ',', ' ']).to_string();
    let text = sentences(text.trim_start_matches([':', '-', '—', ',', ' ']), HIGHLIGHT_CHARS);
    (!title.is_empty() || !text.is_empty()).then_some(Highlight { title, text })
}

/// Whole sentences up to `limit` characters, and always the first one.
fn sentences(text: &str, limit: usize) -> String {
    let mut end = 0;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (i, &(at, c)) in chars.iter().enumerate() {
        let next = chars.get(i + 1).map(|&(_, c)| c);
        // "1.0", "e.g. x" and "app.exe" do not end a sentence.
        let starts_new = chars.get(i + 2).is_none_or(|&(_, c)| !c.is_lowercase());
        // "।" is the full stop of Hindi.
        if matches!(c, '.' | '!' | '?' | '।') && next.is_none_or(char::is_whitespace) && starts_new {
            if end > 0 && i + 1 > limit {
                break;
            }
            end = at + c.len_utf8();
        }
    }
    let whole = if end == 0 { text } else { &text[..end] };
    if whole.chars().count() <= LONGEST_SENTENCE {
        return whole.trim().to_string();
    }
    let cut: String = whole.chars().take(limit).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(before, _)| before);
    format!("{}…", cut.trim_end_matches([',', ';', ':', ' ', '(', '—', '-']))
}

/// Text without Markdown: links keep their words, images and tags go away.
fn plain(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut rest = markdown;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        match c {
            '\\' if after.starts_with(|c: char| c.is_ascii_punctuation()) => {
                let escaped = after.chars().next().unwrap_or_default();
                out.push(escaped);
                rest = &after[escaped.len_utf8()..];
                continue;
            }
            '!' if after.starts_with('[') => {
                if let Some((_, tail)) = link(after) {
                    rest = tail;
                    continue;
                }
                out.push(c);
            }
            '[' => {
                if let Some((words, tail)) = link(rest) {
                    out.push_str(&plain(words));
                    rest = tail;
                    continue;
                }
                out.push(c);
            }
            '<' if after.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/') && after.contains('>') => {
                rest = after.split_once('>').map_or("", |(_, tail)| tail);
                continue;
            }
            '`' | '*' => {}
            // `snake_case` keeps its underscores; _emphasis_ loses them.
            '_' => {
                let inside = out.ends_with(char::is_alphanumeric) && after.starts_with(char::is_alphanumeric);
                if inside {
                    out.push(c);
                }
            }
            '~' if after.starts_with('~') => {
                rest = &after[1..];
                continue;
            }
            c if c.is_whitespace() || c.is_control() => {
                if !out.is_empty() && !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            c => out.push(c),
        }
        rest = after;
    }
    out.trim().to_string()
}

/// `[words](address)` or `[words][ref]` at the start of `text`: the words and what follows.
fn link(text: &str) -> Option<(&str, &str)> {
    let (words, tail) = text.strip_prefix('[')?.split_once(']')?;
    if let Some(address) = tail.strip_prefix('(') {
        return Some((words, address.split_once(')')?.1));
    }
    Some((words, tail.strip_prefix('[')?.split_once(']')?.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const B3: &str = "**App 1.0-b3** is the third beta of the [calm](https://x.test) browser. It fixes `1.0-b2`.\n\n\
        > **Channel:** **Open Sea** (`Pre-release`) · **Technical SemVer:** `1.0.0-beta.3`.\n\n---\n\n## Highlights\n\n\
        ### Address Bar & Tabs\n- **Huge pastes no longer freeze the browser:** 1 MB took `1.4 s` and now takes `40 ms`. More.\n\
        - **Drafts for each tab:** text stays.\n\n### Linux\n- **Less memory:** a New Tab\n  went down.\n\n### Fixes\n- Plain item\n\n\
        ## Downloads\n\n### Windows\n- **Installer** of the thing\n\n| File | What |\n|---|---|\n| `app.exe` | x |\n\n\
        ## Verify Integrity (SHA256)\n```sh\nsha256sum -c\n```\n## Known Beta Limitations\n- **unsigned**\n";

    fn assert_clean(notes: &Notes) {
        let mut all = vec![notes.summary.as_str()];
        for h in &notes.highlights {
            all.extend([h.title.as_str(), h.text.as_str()]);
        }
        for text in all {
            assert!(!text.contains(['*', '`', '>', '#', '|', '<', '[', ']']), "{text:?}");
            assert!(!text.contains("SemVer") && !text.contains("SHA"), "{text:?}");
        }
    }

    #[test]
    fn a_release_becomes_a_paragraph_and_highlights() {
        let notes = read(B3);
        assert_eq!(notes.summary, "App 1.0-b3 is the third beta of the calm browser. It fixes 1.0-b2.");
        let titles: Vec<&str> = notes.highlights.iter().map(|h| h.title.as_str()).collect();
        // The first of each topic, then the others.
        assert_eq!(titles, ["Huge pastes no longer freeze the browser", "Less memory", "", "Drafts for each tab"]);
        assert_eq!(notes.highlights[0].text, "1 MB took 1.4 s and now takes 40 ms. More.");
        assert_eq!(notes.highlights[1].text, "a New Tab went down.");
        assert_eq!(notes.highlights[2].text, "Plain item");
        assert_clean(&notes);
    }

    #[test]
    fn the_automatic_text_has_nothing_to_show_but_its_sentence() {
        let notes = read(
            "## App v1.0.0\n\nA lightweight browser.\n\n### Downloads\n\n| Platform | File |\n| --- | --- |\n\n\
             ### Verify Checksums (SHA256)\n\nDownload things.\n\n**Linux:**\n```bash\nx\n```\n",
        );
        assert_eq!(notes, Notes { summary: "A lightweight browser.".into(), ..Notes::default() });
        assert_eq!(read(""), Notes::default());
        assert_eq!(read("<!-- hidden\nstill hidden -->\n---\n```\ncode"), Notes::default());
    }

    #[test]
    fn a_hidden_translation_is_read_for_its_language() {
        let notes = read(
            "Intro.\n\n- **One:** first.\n\n<!-- pt-BR\nIntrodução.\n\n- **Um:** primeiro.\n-->\n\n\
             <!-- a remark -->\n<!--\nanother\n-->\n- **Two:** second.\n",
        );
        assert_eq!((notes.summary.as_str(), notes.highlights.len()), ("Intro.", 2));
        let pt = notes.for_language("pt-BR");
        assert_eq!((pt.summary.as_str(), pt.highlights[0].title.as_str()), ("Introdução.", "Um"));
        assert_eq!(notes.for_language("en"), &notes);
        assert_eq!(notes.translations.len(), 1);
        // Without a text for the language, the original is better than nothing.
        assert_eq!(read("Intro.").for_language("pt-BR").summary, "Intro.");
        assert_eq!(read("Intro.\n<!-- pt-BR\n-->").for_language("pt-BR").summary, "Intro.");
        assert!(read("<!-- pt-BR\nnever closed").translations.is_empty());
    }

    #[test]
    fn long_text_ends_at_a_sentence_or_a_word() {
        let two = format!("{} one. {} two.", "a".repeat(200), "B".repeat(200));
        assert_eq!(read(&two).summary, format!("{} one.", "a".repeat(200)));
        let endless = "word ".repeat(200);
        let cut = read(&endless).summary;
        assert!(cut.ends_with("word…") && cut.chars().count() <= SUMMARY_CHARS + 1, "{cut}");
        assert_eq!(sentences("Version 1.0 opens app.exe, e.g. yours.", 5), "Version 1.0 opens app.exe, e.g. yours.");
        assert_eq!(sentences("संस्करण 1.0 आ गया है। इसमें और भी बहुत कुछ है।", 5), "संस्करण 1.0 आ गया है।");
    }

    #[test]
    fn markup_and_scripts_become_text() {
        assert_eq!(
            plain("<script>alert(1)</script> \\*kept\\* __bold__ snake_case ~~gone~~ 2 < 3"),
            "alert(1) *kept* bold snake_case gone 2 < 3"
        );
        assert_eq!(plain("![logo](x.png)see [the **docs**][1]"), "see the docs");
        assert_eq!(plain("[not a link] (really"), "[not a link] (really");
    }

    #[test]
    fn at_most_five_highlights() {
        let list: String = (0..20).map(|i| format!("- **Item {i}:** text\n")).collect();
        let notes = read(&format!("Intro.\n\n## Highlights\n{list}"));
        assert_eq!(notes.highlights.len(), MAX_HIGHLIGHTS);
        assert_eq!(notes.highlights[4].title, "Item 4");
    }

    /// The text of the release being prepared, as `release.yml` publishes it.
    #[test]
    fn the_next_release_reads_well_in_the_card() {
        use crate::branding;
        let (title, text) = include_str!("../packaging/release-notes.md").split_once('\n').expect("a title and a text");
        let name = format!("{} {}", branding::APP_NAME, branding::display_version());
        // Git checks the file out with CRLF on Windows.
        assert_eq!(title.trim_end(), format!("# {name} — {} ({})", branding::CODENAME, branding::channel_name()));
        assert!(
            text.contains(&format!("{}-windows-x64-setup.exe", branding::APP_VERSION)),
            "the files are of another version"
        );

        // A section pasted twice went unseen when the version changed.
        let headings: Vec<&str> = text.lines().filter(|line| line.starts_with("## ")).collect();
        for (at, heading) in headings.iter().enumerate() {
            assert!(!headings[..at].contains(heading), "twice: {heading}");
        }

        let all = read(text);
        for (language, _) in i18n::available_languages() {
            let notes = all.for_language(language);
            assert!(language == "en" || !std::ptr::eq(notes, &all), "no text in {language}");
            assert!(notes.summary.starts_with(&name) && notes.summary.ends_with(['.', '।']), "{}", notes.summary);
            assert!((3..=MAX_HIGHLIGHTS).contains(&notes.highlights.len()));
            for h in &notes.highlights {
                assert!(!h.title.is_empty() && !h.text.is_empty() && !h.text.ends_with('…'), "{h:?}");
            }
            assert_clean(notes);
        }
    }
}
