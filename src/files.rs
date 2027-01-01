//! What a file is, by its first bytes, and what becomes of one that the engine doesn't show. What the
//! server calls it comes second and its name last: both can be wrong.

use std::io::Read;
use std::path::{Path, PathBuf};

/// What tells one kind from another is in here, also in the longest signature.
const HEAD: usize = 4096;
/// As much of a text as our own page shows. An editor is better for more.
pub const MOST_TEXT: u64 = 2 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    /// A picture that can only be looked at.
    Picture,
    Audio,
    Video,
    Text,
    /// A document that can hold scripts: HTML, SVG, XML.
    Active,
    Office,
    Archive,
    /// It runs when it is opened.
    Program,
    Unknown,
}

impl Kind {
    /// For the page that says what the file is.
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Program => "program",
            Self::Office => "office",
            Self::Archive => "archive",
            Self::Audio | Self::Video => "media",
            _ => "other",
        }
    }
}

/// `head`: the first bytes of the file, some 4 KB when it has them.
pub fn kind_of(head: &[u8], name: &str) -> Kind {
    let at = |from: usize, mark: &[u8]| head.get(from..).is_some_and(|rest| rest.starts_with(mark));
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending).to_ascii_lowercase();
    let is = |endings: &[&str]| endings.contains(&ending.as_str());
    // A script is a text too. What its name does with it when it is opened counts first.
    if crate::downloads::runs(name) || at(0, b"MZ") || at(0, b"\x7fELF") || at(0, b"\xcf\xfa\xed\xfe") || at(0, b"\xca\xfe\xba\xbe")
    {
        return Kind::Program;
    }
    // Readers of PDF look for the mark in the first kilobyte.
    if head[..head.len().min(1024)].windows(5).any(|part| part == b"%PDF-") {
        return Kind::Pdf;
    }
    if at(4, b"ftyp") {
        let brand = head.get(8..12).unwrap_or_default();
        return match brand {
            b"avif" | b"avis" | b"heic" | b"heix" | b"mif1" => Kind::Picture,
            b"M4A " | b"M4B " => Kind::Audio,
            _ => Kind::Video,
        };
    }
    if at(0, b"\x89PNG\r\n\x1a\n") || at(0, b"\xff\xd8\xff") || at(0, b"GIF87a") || at(0, b"GIF89a") || (at(0, b"RIFF") && at(8, b"WEBP")) {
        return Kind::Picture;
    }
    if at(0, b"\x1a\x45\xdf\xa3") || (at(0, b"RIFF") && at(8, b"AVI ")) {
        return Kind::Video;
    }
    let sound = at(0, b"ID3") || at(0, b"fLaC") || at(0, b"OggS") || (at(0, b"RIFF") && at(8, b"WAVE"));
    // A frame of MP3 or AAC has only 11 bits to know it by: the name has to agree.
    if sound || (is(&["mp3", "aac"]) && head.len() > 1 && head[0] == 0xff && head[1] & 0xe0 == 0xe0) {
        return if at(0, b"OggS") && is(&["ogv", "ogm"]) { Kind::Video } else { Kind::Audio };
    }
    const OFFICE: [&str; 15] =
        ["doc", "docm", "docx", "epub", "odp", "ods", "odt", "pages", "ppt", "pptm", "pptx", "rtf", "xls", "xlsm", "xlsx"];
    // The older files of Office are all of one container, the newer ones are ZIP.
    if at(0, b"\xd0\xcf\x11\xe0") || at(0, b"{\\rtf") || (at(0, b"PK\x03\x04") && is(&OFFICE)) {
        return Kind::Office;
    }
    if at(0, b"PK\x03\x04") || at(0, b"PK\x05\x06") || at(0, b"\x1f\x8b") || at(0, b"7z\xbc\xaf\x27\x1c") || at(0, b"Rar!\x1a\x07")
        || at(0, b"BZh") || at(0, b"\xfd7zXZ\0") || at(0, b"\x28\xb5\x2f\xfd") || at(257, b"ustar")
    {
        return Kind::Archive;
    }
    let Some(text) = text_start(head) else { return Kind::Unknown };
    let first = text.trim_start().get(..64.min(text.trim_start().len())).unwrap_or(text.trim_start()).to_ascii_lowercase();
    let active = ["<!doctype", "<html", "<svg", "<?xml", "<script", "<head", "<body"];
    if active.iter().any(|mark| first.starts_with(mark)) || is(&["htm", "html", "mht", "mhtml", "svg", "xht", "xhtml", "xml", "xsl"]) {
        return Kind::Active;
    }
    Kind::Text
}

/// The bytes as a text, when they are one. A letter that the end cuts in half doesn't count.
fn text_start(head: &[u8]) -> Option<std::borrow::Cow<'_, str>> {
    if head.starts_with(b"\xff\xfe") || head.starts_with(b"\xfe\xff") {
        return Some(decode(head).into());
    }
    let strange = |byte: &u8| *byte < 0x20 && !matches!(byte, b'\t' | b'\n' | b'\r' | 0x0c | 0x1b);
    if head.iter().any(strange) {
        return None;
    }
    let text = String::from_utf8_lossy(head);
    Some(text)
}

/// UTF-8, UTF-16 with its mark, else Latin-1: it has a letter for every byte.
pub fn decode(bytes: &[u8]) -> String {
    let wide = |from: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..].as_chunks::<2>().0.iter().map(|&pair| from(pair)).collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => {
            let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
            match std::str::from_utf8(bytes) {
                Ok(text) => text.to_string(),
                // Only the last letter is cut in half.
                Err(e) if e.error_len().is_none() => String::from_utf8_lossy(&bytes[..e.valid_up_to()]).into_owned(),
                Err(_) => bytes.iter().map(|&byte| char::from(byte)).collect(),
            }
        }
    }
}

/// Whether a file that came as a download, because the server called it something else, is for a tab after
/// all: the person clicked a link and didn't ask to save it. `declared`: the type that the server named.
/// Documents with scripts stay out, and so does what the engine already refused by its right name.
pub fn is_for_a_tab(kind: Kind, declared: &str) -> bool {
    let declared = declared.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    match kind {
        Kind::Text => true,
        Kind::Pdf => declared != "application/pdf",
        Kind::Picture => !declared.starts_with("image/"),
        Kind::Audio | Kind::Video => !declared.starts_with("audio/") && !declared.starts_with("video/"),
        _ => false,
    }
}

/// The file on this computer that an address names. One on another (`file://server/…`) is none.
pub fn local_path(url: &str) -> Option<PathBuf> {
    let url = url::Url::parse(url).ok().filter(|url| url.scheme() == "file" && url.host_str().is_none_or(str::is_empty))?;
    url.to_file_path().ok()
}

/// What a file is. `None` when it can't be read.
pub fn look_at(path: &Path) -> Option<Kind> {
    let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    Some(kind_of(&read_start(path, HEAD as u64)?, &name))
}

/// The start of a text, and whether there is more.
pub fn read_text(path: &Path) -> Option<(String, bool)> {
    let bytes = read_start(path, MOST_TEXT + 1)?;
    let more = bytes.len() as u64 > MOST_TEXT;
    Some((decode(&bytes[..bytes.len().min(MOST_TEXT as usize)]), more))
}

fn read_start(path: &Path, most: u64) -> Option<Vec<u8>> {
    // A pipe or a device would never end.
    if !path.is_file() {
        return None;
    }
    let mut head = Vec::new();
    std::fs::File::open(path).ok()?.take(most).read_to_end(&mut head).ok()?;
    Some(head)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_what_its_bytes_say() {
        let zip = b"PK\x03\x04rest";
        for (head, name, kind) in [
            (&b"%PDF-1.7\n"[..], "download", Kind::Pdf),
            (b"\n\n%PDF-1.4", "a.txt", Kind::Pdf),
            (b"\x89PNG\r\n\x1a\n....", "a.pdf", Kind::Picture),
            (b"\xff\xd8\xff\xe0", "x", Kind::Picture),
            (b"RIFF....WEBPVP8 ", "x", Kind::Picture),
            (b"\0\0\0\x20ftypavif", "x", Kind::Picture),
            (b"\0\0\0\x20ftypisom", "x.txt", Kind::Video),
            (b"\0\0\0\x20ftypM4A ", "x", Kind::Audio),
            (b"\x1a\x45\xdf\xa3", "x.webm", Kind::Video),
            (b"ID3\x04", "x", Kind::Audio),
            (b"\xff\xfb\x90\x00", "song.mp3", Kind::Audio),
            (b"\xff\xfb\x90\x00", "song", Kind::Unknown),
            (zip, "a.docx", Kind::Office),
            (zip, "a.zip", Kind::Archive),
            (zip, "a.pdf", Kind::Archive),
            (b"\xd0\xcf\x11\xe0\xa1\xb1", "a.xls", Kind::Office),
            (b"MZ\x90\0", "photo.jpg", Kind::Program),
            (b"\x7fELF", "tool", Kind::Program),
            (b"echo oi", "a.sh", Kind::Program),
            (b"name;value\nA\xc3\xa7\xc3\xa3o;1", "a.csv", Kind::Text),
            ("a: 1\né".as_bytes(), "a.yaml", Kind::Text),
            (b"caf\xe9", "old.txt", Kind::Text),
            (b"\xff\xfea\0b\0", "a.txt", Kind::Text),
            (b"", "empty.txt", Kind::Text),
            (b"\x01\x02\x03\x00", "a.txt", Kind::Unknown),
            (b"<svg xmlns=''>", "a", Kind::Active),
            (b"  <!DOCTYPE html>", "a.txt", Kind::Active),
            (b"plain", "a.html", Kind::Active),
        ] {
            assert_eq!(kind_of(head, name), kind, "{name} {head:?}");
        }
    }

    #[test]
    fn any_bytes_and_any_name_have_a_kind() {
        for length in 0..40 {
            for byte in [0, 0x20, 0x41, 0xc3, 0xef, 0xfe, 0xff] {
                let bytes = vec![byte; length];
                kind_of(&bytes, "é.é");
                decode(&bytes);
            }
        }
        // A letter of three bytes over the place where the start is looked at.
        kind_of("ação — 日本語 ".repeat(20).as_bytes(), "a");
    }

    #[test]
    fn texts_of_every_kind_can_be_read() {
        assert_eq!(decode("\u{feff}ação".as_bytes()), "ação");
        assert_eq!(decode(b"a\xc3"), "a", "cut in the middle of a letter");
        assert_eq!(decode(b"caf\xe9!"), "café!");
        assert_eq!(decode(b"\xff\xfee\x01"), "\u{165}");
        assert_eq!(decode(b"\xfe\xff\0a\0"), "a");
        let dir = tempfile::tempdir().unwrap();
        let (big, small) = (dir.path().join("big"), dir.path().join("small"));
        std::fs::write(&big, vec![b'a'; MOST_TEXT as usize + 5]).unwrap();
        std::fs::write(&small, "x").unwrap();
        assert!(read_text(&big).is_some_and(|(text, more)| more && text.len() as u64 == MOST_TEXT));
        assert_eq!(read_text(&small), Some(("x".into(), false)));
        assert_eq!((read_text(dir.path()), look_at(&dir.path().join("none"))), (None, None));
    }

    #[test]
    fn a_wrong_name_of_the_server_does_not_hide_a_file() {
        let generic = "application/octet-stream";
        for kind in [Kind::Pdf, Kind::Picture, Kind::Audio, Kind::Video, Kind::Text] {
            assert!(is_for_a_tab(kind, generic) && is_for_a_tab(kind, ""), "{kind:?}");
        }
        for kind in [Kind::Active, Kind::Office, Kind::Archive, Kind::Program, Kind::Unknown] {
            assert!(!is_for_a_tab(kind, generic), "{kind:?}");
        }
        assert!(is_for_a_tab(Kind::Text, "text/csv; charset=utf-8"));
        assert!(!is_for_a_tab(Kind::Picture, "Image/AVIF"), "the engine can't read it");
        assert!(!is_for_a_tab(Kind::Video, "video/mp4"));
        assert!(!is_for_a_tab(Kind::Pdf, "application/pdf"));
    }

    #[test]
    fn only_files_of_this_computer_have_a_path() {
        let path = if cfg!(windows) { "file:///C:/a%20b.txt" } else { "file:///tmp/a%20b.txt" };
        assert!(local_path(path).is_some_and(|path| path.ends_with("a b.txt")));
        for url in ["file://server/share/a", "https://a.com/a", "", "a.txt"] {
            assert_eq!(local_path(url), None, "{url}");
        }
    }
}
