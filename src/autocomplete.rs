//! What the address bar completes in place while an address is typed: "git" shows "github.com" with
//! "hub.com" selected. The storage thread reads the pages of [`Typed::ranges`] and gives them to
//! [`Candidates`], which picks the best one.

use std::collections::HashMap;

/// Longer texts (bytes) are pasted, not typed: they are never completed.
const LIMIT: usize = 512;
const DAY: i64 = 24 * 60 * 60;
/// What a bookmark is worth, in the unit of [`frecency`]: three visits of this week.
const BOOKMARK: i64 = 300;

/// The best address that starts with what was typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    /// The typed text, exactly as it was typed, and the rest.
    pub text: String,
    /// The address to open.
    pub url: String,
    /// Title of that page, when it is known.
    pub title: String,
    pub bookmarked: bool,
}

/// An address that is being typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Typed<'a> {
    text: &'a str,
    /// Without it, any of the two will do.
    scheme: Option<&'static str>,
    /// In lower case, as addresses are stored.
    host: String,
    /// From the first `/`, `?` or `#`.
    rest: &'a str,
}

/// Position of the end of the host in an address without scheme.
fn host_end(text: &str) -> usize {
    text.find(['/', '?', '#']).unwrap_or(text.len())
}

impl<'a> Typed<'a> {
    /// `None` when `text` can't be the start of an address, such as a search with several words.
    pub fn parse(text: &'a str) -> Option<Self> {
        if text.len() > LIMIT || text.contains(|c: char| c.is_whitespace() || c.is_control()) {
            return None;
        }
        let (scheme, address) = ["https", "http"]
            .into_iter()
            .find_map(|scheme| {
                let (typed, address) = text.split_at_checked(scheme.len() + 3)?;
                // As bytes: the end of the scheme can be inside a letter of what was typed.
                let (name, separator) = typed.as_bytes().split_at(scheme.len());
                (name.eq_ignore_ascii_case(scheme.as_bytes()) && separator == b"://")
                    .then_some((Some(scheme), address))
            })
            .unwrap_or((None, text));
        let (host, rest) = address.split_at(host_end(address));
        let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b':' | b'[' | b']');
        if host.is_empty() || !host.bytes().all(plain) || rest.starts_with("//") {
            return None;
        }
        Some(Self { text, scheme, host: host.to_ascii_lowercase(), rest })
    }

    fn typed_www(&self) -> bool {
        self.host.starts_with("www.")
    }

    /// Addresses `>= .0` and `< .1` are the ones that start with the typed text.
    pub fn ranges(&self) -> Vec<(String, String)> {
        let schemes = self.scheme.map_or(vec!["https", "http"], |s| vec![s]);
        let www: &[&str] = if self.typed_www() { &[""] } else { &["", "www."] };
        schemes
            .iter()
            .flat_map(|scheme| www.iter().map(move |www| format!("{scheme}://{www}")))
            .map(|start| {
                let from = format!("{start}{}{}", self.host, self.rest);
                let to = format!("{from}{}", char::MAX);
                (from, to)
            })
            .collect()
    }
}

/// How much a page is used: visits count more when they are recent.
fn frecency(visits: i64, last_visit: i64, now: i64) -> i64 {
    let weight = match (now - last_visit) / DAY {
        ..=4 => 100,
        5..=14 => 70,
        15..=31 => 50,
        32..=90 => 30,
        _ => 10,
    };
    visits.clamp(0, 1000) * weight
}

/// One site or one page.
#[derive(Debug, Default)]
struct Candidate {
    score: i64,
    title: String,
    bookmarked: bool,
}

/// Collects the pages that match and picks one: a site while its name is typed, a page after that.
pub struct Candidates<'a> {
    typed: Typed<'a>,
    now: i64,
    /// By address: `https://www.site.example/` or the full address of a page.
    found: HashMap<String, Candidate>,
}

impl<'a> Candidates<'a> {
    pub fn new(typed: Typed<'a>, now: i64) -> Self {
        Self { typed, now, found: HashMap::new() }
    }

    /// The address as it is typed: without scheme, and without `www.` unless it was typed.
    fn shown<'u>(&self, url: &'u str) -> Option<&'u str> {
        let address = url.split_once("://")?.1;
        Some(if self.typed.typed_www() { address } else { address.strip_prefix("www.").unwrap_or(address) })
    }

    pub fn visited(&mut self, url: &str, title: &str, visits: i64, last_visit: i64) {
        self.add(url, title, frecency(visits, last_visit, self.now), false);
    }

    pub fn bookmarked(&mut self, url: &str, title: &str) {
        self.add(url, title, BOOKMARK, true);
    }

    fn add(&mut self, url: &str, title: &str, score: i64, bookmarked: bool) {
        // `ranges` also finds `www.` hosts for "w", but nobody types that to go to one.
        if url.len() > LIMIT || !self.shown(url).is_some_and(|shown| shown.starts_with(&self.typed.host)) {
            return;
        }
        let Some(start) = url.find("://").map(|at| at + 3) else { return };
        let end = start + host_end(&url[start..]);
        if url[start..end].contains('@') {
            return;
        }
        let site = self.typed.rest.is_empty();
        let whole_page = !site || matches!(&url[end..], "" | "/");
        let key = if site { &url[..end] } else { url };
        // Most pages are of a site that is already there: no copy of its address for them.
        if !self.found.contains_key(key) {
            self.found.insert(key.to_string(), Candidate::default());
        }
        let Some(candidate) = self.found.get_mut(key) else { return };
        candidate.score += score;
        if whole_page {
            candidate.bookmarked |= bookmarked;
            if candidate.title.is_empty() || bookmarked {
                candidate.title = title.to_string();
            }
        }
    }

    pub fn best(self) -> Option<Completion> {
        let typed_len = self.typed.host.len() + self.typed.rest.len();
        // `http` and `https`, with and without `www.`, are one site in the eyes of the person.
        let mut totals: HashMap<&str, i64> = HashMap::new();
        for (url, candidate) in &self.found {
            *totals.entry(self.shown(url)?).or_default() += candidate.score;
        }
        // The rest makes the choice independent of the order of the map.
        let (shown, _) =
            totals.into_iter().max_by(|a, b| a.1.cmp(&b.1).then(b.0.len().cmp(&a.0.len())).then(b.0.cmp(a.0)))?;
        let (url, candidate) = self
            .found
            .iter()
            .filter(|(url, _)| self.shown(url) == Some(shown))
            .max_by_key(|(url, c)| (c.score, url.starts_with("https:"), std::cmp::Reverse(url.len())))?;
        let tail = shown.get(typed_len..).filter(|tail| !tail.is_empty())?;
        Some(Completion {
            text: format!("{}{tail}", self.typed.text),
            url: if self.typed.rest.is_empty() { format!("{url}/") } else { url.clone() },
            title: candidate.title.clone(),
            bookmarked: candidate.bookmarked,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    /// Pages as (address, visits, days since the last one). `None` for the days: a bookmark.
    fn complete(typed: &str, pages: &[(&str, i64, Option<i64>)]) -> Option<(String, String)> {
        let typed = Typed::parse(typed)?;
        let ranges = typed.ranges();
        let mut found = Candidates::new(typed, NOW);
        for (url, visits, days) in pages {
            if !ranges.iter().any(|(from, to)| *url >= from.as_str() && *url < to.as_str()) {
                continue;
            }
            match days {
                Some(days) => found.visited(url, "", *visits, NOW - days * DAY),
                None => found.bookmarked(url, ""),
            }
        }
        found.best().map(|c| (c.text, c.url))
    }

    fn pair(text: &str, url: &str) -> Option<(String, String)> {
        Some((text.to_string(), url.to_string()))
    }

    #[test]
    fn a_host_is_completed_whatever_its_scheme_and_www() {
        let pages = [
            ("https://github.com/rust-lang/rust", 3, Some(1)),
            ("https://www.google.com/search?q=x", 9, Some(1)),
            ("http://localhost:3000/app", 2, Some(0)),
        ];
        assert_eq!(complete("git", &pages), pair("github.com", "https://github.com/"));
        assert_eq!(complete("goo", &pages), pair("google.com", "https://www.google.com/"), "opens the site as it is known");
        assert_eq!(complete("www.g", &pages), pair("www.google.com", "https://www.google.com/"));
        assert_eq!(complete("https://gi", &pages), pair("https://github.com", "https://github.com/"));
        assert_eq!(complete("http://gi", &pages), None, "another scheme was typed");
        assert_eq!(complete("localh", &pages), pair("localhost:3000", "http://localhost:3000/"));
        assert_eq!(complete("localhost:3", &pages), pair("localhost:3000", "http://localhost:3000/"));
        assert_eq!(complete("w", &pages), None, "nobody means www.google.com");
        assert_eq!(complete("hub", &pages), None, "only from the start");
    }

    #[test]
    fn typed_letters_stay_as_they_are() {
        let pages = [("https://github.com/Rust-Lang", 1, Some(0))];
        assert_eq!(complete("GitH", &pages), pair("GitHub.com", "https://github.com/"));
        assert_eq!(complete("HTTPS://G", &pages), pair("HTTPS://Github.com", "https://github.com/"));
        assert_eq!(complete("GitHub.com/R", &pages), pair("GitHub.com/Rust-Lang", "https://github.com/Rust-Lang"));
    }

    #[test]
    fn the_most_used_and_most_recent_site_wins() {
        let pages = [
            ("https://gitlab.com/a", 2, Some(1)),
            ("https://github.com/a", 1, Some(1)),
            ("https://github.com/b", 1, Some(1)),
            ("http://github.com/c", 1, Some(1)),
            ("https://gitea.example/", 9, Some(400)),
        ];
        assert_eq!(complete("git", &pages), pair("github.com", "https://github.com/"), "all pages of a site count");
        assert_eq!(complete("gite", &pages), pair("gitea.example", "https://gitea.example/"), "old but the only one");
        let mut saved = pages.to_vec();
        saved.push(("https://gitlab.com/", 0, None));
        assert_eq!(complete("git", &saved), pair("gitlab.com", "https://gitlab.com/"), "a bookmark counts");
        assert_eq!(complete("gi", &[("https://gimp.org/", 0, None)]), pair("gimp.org", "https://gimp.org/"));
    }

    #[test]
    fn a_page_is_completed_after_the_host() {
        let pages = [
            ("https://github.com/", 5, Some(0)),
            ("https://github.com/rust-lang/rust", 4, Some(0)),
            ("https://github.com/rust-lang/cargo", 1, Some(0)),
        ];
        assert_eq!(complete("github.com/r", &pages), pair("github.com/rust-lang/rust", "https://github.com/rust-lang/rust"));
        assert_eq!(complete("github.com/rust-lang/c", &pages).unwrap().1, "https://github.com/rust-lang/cargo");
        assert_eq!(complete("github.com", &pages), None, "complete");
        assert_eq!(complete("github.com/", &pages), None, "the page typed is the one used most");
    }

    #[test]
    fn searches_and_long_texts_are_left_alone() {
        for text in ["", "rust lang", " git", "git ", "https://", "https:/", "https:", "?git", "/home", "a@b", "é", "a//b", "\u{0}"] {
            assert!(complete(text, &[("https://github.com/", 1, Some(0))]).is_none(), "{text:?}");
        }
        // As long as `http` or `https` in bytes, and cut in the middle of a letter: this ended the program.
        for text in ["éé:/", "😀😀:", "abcé:/", "éé://", "httpé//", "日本:/", "\u{301}\u{301}:///"] {
            assert!(Typed::parse(text).is_none(), "{text:?}");
        }
        assert!(Typed::parse(&"a".repeat(LIMIT)).is_some());
        assert!(Typed::parse(&"a".repeat(LIMIT + 1)).is_none());
        let long = format!("https://a.example/{}", "x".repeat(LIMIT));
        assert_eq!(complete("a.example/x", &[(long.as_str(), 9, Some(0))]), None);
    }

    #[test]
    fn the_title_is_of_the_page_that_opens() {
        let mut found = Candidates::new(Typed::parse("git").unwrap(), NOW);
        found.visited("https://github.com/rust-lang/rust", "Rust", 9, NOW);
        assert_eq!(found.found.len(), 1);
        found.visited("https://github.com/", "GitHub", 1, NOW);
        found.bookmarked("https://github.com/rust-lang/rust", "My Rust");
        let best = found.best().unwrap();
        assert_eq!((best.title.as_str(), best.bookmarked), ("GitHub", false));
    }
}
