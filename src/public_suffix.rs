//! Registrable domains (`news.example.co.uk` -> `example.co.uk`) for the Ad &
//! Tracker Blocker.
//!
//! The matcher needs the Public Suffix List to tell first-party requests from
//! third-party ones. The usual crate compiles the list into about 650 KB of
//! code; here `build.rs` turns `filters/public_suffixes.txt` into a sorted
//! table of 40-bit hashes (about 37 KB) that is read in place: no parsing, no
//! heap, no start-up work.
//!
//! Table layout, little-endian: 257 `u16` offsets, one bucket per top byte of
//! the key, then the remaining 4 bytes of every key, sorted within its bucket.

use adblock::url_parser::ResolvesDomain;

#[path = "../build/suffix_hash.rs"]
mod suffix_hash;

use suffix_hash::{Rule, SuffixHash};

static TABLE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/public_suffixes.bin"));

const OFFSETS_LEN: usize = 257 * 2;
const ENTRY_LEN: usize = 4;

fn offset(bucket: usize) -> usize {
    usize::from(u16::from_le_bytes([TABLE[bucket * 2], TABLE[bucket * 2 + 1]]))
}

fn contains(hash: SuffixHash, rule: Rule) -> bool {
    let key = hash.key(rule);
    let bucket = (key >> 32) as usize;
    let wanted = key as u32;
    let (mut low, mut high) = (offset(bucket), offset(bucket + 1));
    while low < high {
        let mid = (low + high) / 2;
        let at = OFFSETS_LEN + mid * ENTRY_LEN;
        let entry = u32::from_le_bytes([TABLE[at], TABLE[at + 1], TABLE[at + 2], TABLE[at + 3]]);
        match entry.cmp(&wanted) {
            std::cmp::Ordering::Equal => return true,
            std::cmp::Ordering::Less => low = mid + 1,
            std::cmp::Ordering::Greater => high = mid,
        }
    }
    false
}

/// Start of the public suffix and of the registrable domain in `host`. The
/// second is `None` when `host` is itself a suffix.
fn split(host: &str) -> (usize, Option<usize>) {
    let bytes = host.as_bytes();
    let end = bytes.len() - usize::from(bytes.ends_with(b"."));
    let mut hash = SuffixHash::new();
    let mut suffix = None;
    let mut wildcard_parent = false;
    // Start of the label to the right of the one being read.
    let mut previous = end;
    let mut i = end;
    loop {
        while i > 0 && bytes[i - 1] != b'.' {
            i -= 1;
            hash = hash.push(bytes[i]);
        }
        match suffix {
            // An unknown top-level domain is a suffix by default.
            None => suffix = Some(i),
            Some(_) if wildcard_parent && contains(hash, Rule::Exception) => suffix = Some(previous),
            Some(_) if wildcard_parent || contains(hash, Rule::Exact) => suffix = Some(i),
            Some(_) => {}
        }
        if i == 0 {
            break;
        }
        wildcard_parent = contains(hash, Rule::Wildcard);
        previous = i;
        i -= 1;
        hash = hash.push(b'.');
    }
    let suffix = suffix.unwrap_or(0);
    let root = (suffix > 0).then(|| host[..suffix - 1].rfind('.').map_or(0, |dot| dot + 1));
    (suffix, root)
}

/// Whether `host` is a syntactically valid domain name (IP addresses are not).
fn is_domain_name(host: &str) -> bool {
    let bytes = host.strip_suffix('.').unwrap_or(host).as_bytes();
    if bytes.len() > 253 {
        return false;
    }
    // One pass: this runs twice for every request a page makes.
    let mut label_len = 0;
    let mut only_digits = true;
    let mut last = b'-';
    for &b in bytes {
        if b == b'.' {
            // An empty label still has the initial `last`.
            if last == b'-' || label_len > 63 {
                return false;
            }
            (label_len, only_digits, last) = (0, true, b'-');
            continue;
        }
        if b == b'-' && label_len == 0 || b != b'-' && b.is_ascii() && !b.is_ascii_alphanumeric() {
            return false;
        }
        only_digits &= b.is_ascii_digit();
        label_len += 1;
        last = b;
    }
    last != b'-' && label_len <= 63 && !only_digits
}

struct Resolver;

impl ResolvesDomain for Resolver {
    fn get_host_domain(&self, host: &str) -> (usize, usize) {
        if !is_domain_name(host) {
            return (0, host.len());
        }
        let (suffix, root) = split(host);
        (root.unwrap_or(suffix), host.len())
    }

    fn is_public_suffix(&self, domain: &str) -> bool {
        if is_domain_name(domain) { split(domain).1.is_none() } else { !domain.contains('.') }
    }
}

/// Give the matcher its domain resolver. Must run before any engine is built,
/// loaded or queried; calling it again does nothing.
pub fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let _ = adblock::url_parser::set_domain_resolver(Box::new(Resolver));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use addr::parser::DomainName;

    fn domain(host: &str) -> &str {
        let (start, end) = Resolver.get_host_domain(host);
        &host[start..end]
    }

    /// What the `psl` crate answers, through the same calls the matcher used.
    fn reference(host: &str) -> (usize, bool) {
        match addr::psl::List.parse_domain_name(host) {
            Ok(name) => {
                let root = name.root().unwrap_or_else(|| name.suffix());
                (host.len() - root.len(), name.root().is_none())
            }
            Err(_) => (0, !host.contains('.')),
        }
    }

    #[test]
    fn finds_the_registrable_domain() {
        assert_eq!(domain("news.example.com"), "example.com");
        assert_eq!(domain("a.b.loja.com.br"), "loja.com.br");
        assert_eq!(domain("www.bbc.co.uk"), "bbc.co.uk");
        assert_eq!(domain("rafael.github.io"), "rafael.github.io");
        assert_eq!(domain("co.uk"), "co.uk");
        assert_eq!(domain("localhost"), "localhost");
        assert_eq!(domain("192.168.0.1"), "192.168.0.1");
        assert_eq!(domain("a.b.shop.ck"), "b.shop.ck");
        assert_eq!(domain("a.www.ck"), "www.ck");
        assert!(Resolver.is_public_suffix("com.br"));
        assert!(!Resolver.is_public_suffix("globo.com.br"));
    }

    /// Every rule of the list, at every depth around it, against the crate.
    #[test]
    fn agrees_with_the_full_public_suffix_list() {
        // Windows checkouts may use CRLF line endings.
        let rules = include_str!("../filters/public_suffixes.txt").replace("\r\n", "\n");
        let mut checked = 0;
        for rule in rules.lines().filter(|l| !l.is_empty() && !l.starts_with("//")) {
            let base = rule.trim_start_matches('!').trim_start_matches("*.");
            // The crate lists international names in Unicode only.
            if base.contains("xn--") {
                assert_eq!(Resolver.is_public_suffix(base), !rule.starts_with('*'), "{base}");
                continue;
            }
            let (_, parent) = base.split_once('.').unwrap_or(("", base));
            for host in [
                base.to_string(),
                format!("x.{base}"),
                format!("a.x.{base}"),
                format!("w.a.x.{base}"),
                format!("zz-{base}"),
                format!("site.{parent}"),
            ] {
                let ours = (Resolver.get_host_domain(&host).0, Resolver.is_public_suffix(&host));
                if ours != reference(&host) {
                    // With `*.run.app` and `*.mtls.run.app`, the list makes `mtls.run.app` a
                    // suffix; the crate forgets the first wildcard at such names.
                    let covered = host.split_once('.').is_some_and(|(_, parent)| rules.contains(&format!("\n*.{parent}\n")));
                    assert!(covered && ours == (0, true), "{host}: {ours:?}, crate {:?}", reference(&host));
                }
                checked += 1;
            }
        }
        assert!(checked > 50_000, "{checked}");
    }

    #[test]
    fn odd_hosts_match_the_crate() {
        for host in [
            "com", "example.com.", "a_b.example.com", "-bad.example.com", "bad-.example.com", "a..b.com", ".com",
            "1.2.3.4", "300.1", "example.123", "foo.unknowntld", "a.foo.unknowntld", "xn--p1ai", "EXAMPLE.CO.UK",
            "*.example.com", "a b.com", "[::1]", "foo:80",
        ] {
            let ours = (Resolver.get_host_domain(host).0, Resolver.is_public_suffix(host));
            assert_eq!(ours, reference(host), "{host}");
        }
    }
}
