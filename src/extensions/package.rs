//! What an extension comes in: the `.crx` of a store, a `.zip` or a folder. All of them end as files in
//! a folder of ours, and that copy is what the person is asked about and what the engine runs.
//!
//! Nothing of a package is trusted: every size is checked before memory is taken for it, and a name that
//! leads out of the folder, or that Windows reads as something else, refuses the whole package.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::owner_only;

pub const MANIFEST: &str = "manifest.json";
/// Of the package as it comes. The largest known ones of the stores have some 140 MB (Keeper,
/// Read&Write), and unpacked some 360 MB (AdBlock). A package stays on the disk while it is read:
/// only one of its files is in memory at a time.
pub const MAX_PACKAGE: u64 = 384 << 20;
const MAX_UNPACKED: u64 = 1 << 30;
const MAX_FILE: u64 = 128 << 20;
const MAX_FILES: usize = 20_000;
/// A packed file is a little larger than its content when that doesn't shrink.
const MAX_PACKED: u64 = MAX_FILE + MAX_FILE / 100;
/// The list of files at the end of an archive, and the header of a package of a store.
const MAX_LIST: u64 = 16 << 20;
const MAX_HEADER: u64 = 1 << 20;
/// Files of the stores about the package itself. The engine refuses a folder that has them.
const ABOUT_THE_PACKAGE: &str = "_metadata";

#[derive(Debug)]
pub enum PackageError {
    /// It is no package, or a broken one.
    Broken,
    TooLarge,
    Io(io::Error),
}

impl From<io::Error> for PackageError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// A package that is read a piece at a time: a file, or bytes that are in memory already.
pub trait ReadAt {
    fn size(&self) -> io::Result<u64>;

    /// Only after the length was compared with the size: it can come from the package.
    fn fill(&self, at: u64, into: &mut [u8]) -> io::Result<()>;

    /// `length` bytes from `at` on. A package that says more than it has is broken.
    fn piece(&self, at: u64, length: u64) -> Result<Vec<u8>, PackageError> {
        if at.checked_add(length).is_none_or(|end| self.size().map_or(true, |size| end > size)) {
            return Err(PackageError::Broken);
        }
        let mut piece = vec![0; usize::try_from(length).map_err(|_| PackageError::TooLarge)?];
        self.fill(at, &mut piece)?;
        Ok(piece)
    }

    /// Gives the SHA-256 everything from `at` on.
    fn digest_from(&self, mut at: u64, mut sha: Sha256) -> io::Result<[u8; 32]> {
        let end = self.size()?;
        let mut buffer = vec![0; 64 << 10];
        while at < end {
            let length = buffer.len().min(usize::try_from(end - at).unwrap_or(usize::MAX));
            self.fill(at, &mut buffer[..length])?;
            sha.update(&buffer[..length]);
            at += length as u64;
        }
        Ok(sha.finalize().into())
    }
}

impl ReadAt for [u8] {
    fn size(&self) -> io::Result<u64> {
        Ok(self.len() as u64)
    }

    fn fill(&self, at: u64, into: &mut [u8]) -> io::Result<()> {
        let from = usize::try_from(at).ok().and_then(|at| self.get(at..)?.get(..into.len()));
        into.copy_from_slice(from.ok_or(io::ErrorKind::UnexpectedEof)?);
        Ok(())
    }
}

impl ReadAt for File {
    fn size(&self) -> io::Result<u64> {
        Ok(self.metadata()?.len())
    }

    fn fill(&self, at: u64, into: &mut [u8]) -> io::Result<()> {
        let mut file = self;
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(into)
    }
}

/// What comes after the header of a signed package: its ZIP archive.
pub struct Archive<'a, P: ReadAt + ?Sized> {
    package: &'a P,
    start: u64,
}

impl<P: ReadAt + ?Sized> ReadAt for Archive<'_, P> {
    fn size(&self) -> io::Result<u64> {
        Ok(self.package.size()?.saturating_sub(self.start))
    }

    fn fill(&self, at: u64, into: &mut [u8]) -> io::Result<()> {
        self.package.fill(self.start.saturating_add(at), into)
    }
}

/// A signed package. The id of an extension is made from the key that signs it, so with the signature
/// checked nobody else can use that id.
pub struct Crx {
    pub id: String,
    pub key: Vec<u8>,
    pub signature: Vec<u8>,
    signed: Vec<u8>,
    /// Where the archive begins.
    start: u64,
}

/// The id that the engine makes from a key.
pub fn id_of_key(key: &[u8]) -> String {
    id_of(&Sha256::digest(key)[..16])
}

fn id_of(bytes: &[u8]) -> String {
    bytes.iter().flat_map(|b| [b >> 4, b & 15]).map(|half| (b'a' + half) as char).collect()
}

pub fn is_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'a'..=b'p'))
}

/// The fields of a Protocol Buffers message that hold bytes: number and content.
fn fields(mut rest: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    fn number(rest: &mut &[u8]) -> Option<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let (&byte, after) = rest.split_first()?;
            *rest = after;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return Some(value);
            }
        }
        None
    }
    let mut found = Vec::new();
    while !rest.is_empty() {
        let tag = number(&mut rest)?;
        match tag & 7 {
            0 => drop(number(&mut rest)?),
            2 => {
                let length = number(&mut rest)?;
                let (content, after) = rest.split_at_checked(length.try_into().ok()?)?;
                rest = after;
                found.push((tag >> 3, content));
            }
            _ => return None,
        }
    }
    Some(found)
}

impl Crx {
    /// `None` for anything but a package of version 3 with the signature of its own key.
    pub fn read(file: &(impl ReadAt + ?Sized)) -> Option<Self> {
        const RSA: u64 = 2;
        const SIGNED_DATA: u64 = 10_000;
        let head = file.piece(0, 12).ok()?;
        let length = head.strip_prefix(b"Cr24")?.strip_prefix(&3u32.to_le_bytes())?;
        let length = u64::from(u32::from_le_bytes(length.try_into().ok()?));
        if length > MAX_HEADER {
            return None;
        }
        let header = file.piece(12, length).ok()?;
        let header = fields(&header)?;
        let signed = header.iter().find(|(n, _)| *n == SIGNED_DATA)?.1;
        let id = id_of(fields(signed)?.iter().find(|(n, id)| *n == 1 && id.len() == 16)?.1);
        // Stores sign it with keys of their own too.
        header.iter().filter(|(n, _)| *n == RSA).find_map(|(_, proof)| {
            let proof = fields(proof)?;
            let part = |n| proof.iter().find(|(m, _)| *m == n).map(|(_, bytes)| *bytes);
            let (key, signature) = (part(1)?, part(2)?);
            (id_of_key(key) == id).then(|| Self {
                id: id.clone(),
                key: key.to_vec(),
                signature: signature.to_vec(),
                signed: signed.to_vec(),
                start: 12 + length,
            })
        })
    }

    pub fn archive<'a, P: ReadAt + ?Sized>(&self, file: &'a P) -> Archive<'a, P> {
        Archive { package: file, start: self.start }
    }

    /// What was signed.
    pub fn digest(&self, file: &(impl ReadAt + ?Sized)) -> io::Result<[u8; 32]> {
        let sha = Sha256::new()
            .chain_update(b"CRX3 SignedData\0")
            .chain_update((self.signed.len() as u32).to_le_bytes())
            .chain_update(&self.signed);
        file.digest_from(self.start, sha)
    }
}

/// Where a file goes inside of the folder.
fn place(name: &str) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for part in name.split('/') {
        let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
        let port = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
        let is_device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || port.is_some_and(|n| matches!(n, "¹" | "²" | "³") || n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
        let is_odd = |c: char| c.is_control() || matches!(c, '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*');
        if part.is_empty() || part.ends_with(['.', ' ']) || is_device || part.contains(is_odd) {
            return None;
        }
        path.push(part);
    }
    Some(path)
}

/// Writes files into a folder that nobody else uses, and counts them.
struct Folder<'a> {
    path: &'a Path,
    files: usize,
    bytes: u64,
}

impl Folder<'_> {
    /// Before the content is in memory.
    fn announce(&mut self, size: u64) -> Result<(), PackageError> {
        self.files += 1;
        self.bytes = self.bytes.saturating_add(size);
        let fits = self.files <= MAX_FILES && size <= MAX_FILE && self.bytes <= MAX_UNPACKED;
        if fits { Ok(()) } else { Err(PackageError::TooLarge) }
    }

    /// Never over another one: two files that are one for Windows are no package.
    fn write(&self, name: &Path, content: &[u8]) -> Result<(), PackageError> {
        let file = self.path.join(name);
        if let Some(folder) = file.parent() {
            owner_only::create_dir(folder)?;
        }
        Ok(owner_only::create_new_file(&file)?.write_all(content)?)
    }
}

/// A file as the list at the end of a ZIP archive tells it.
struct Entry<'a> {
    name: &'a str,
    deflated: bool,
    packed: u64,
    size: u64,
    at: u64,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(bytes.get(at..)?.get(..2)?.try_into().ok()?).into())
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u32::from_le_bytes(bytes.get(at..)?.get(..4)?.try_into().ok()?).into())
}

/// The list of the files of an archive, as it is at its end.
fn list(zip: &(impl ReadAt + ?Sized)) -> Result<(Vec<u8>, usize), PackageError> {
    const END: usize = 22;
    let size = zip.size()?;
    let from = size.saturating_sub((END + 0xffff) as u64);
    let tail = zip.piece(from, size - from)?;
    let found = || {
        let last = tail.len().checked_sub(END)?;
        let end = (0..=last).rev().find(|&at| tail[at..].starts_with(b"PK\x05\x06"))?;
        Some((u16_at(&tail, end + 10)?, u32_at(&tail, end + 12)?, u32_at(&tail, end + 16)?))
    };
    let (count, length, at) = found().ok_or(PackageError::Broken)?;
    if length > MAX_LIST {
        return Err(PackageError::TooLarge);
    }
    Ok((zip.piece(at, length)?, count))
}

fn entries(list: &[u8], count: usize) -> Option<Vec<Entry<'_>>> {
    let (mut found, mut at) = (Vec::new(), 0);
    for _ in 0..count {
        let head = list.get(at..)?.strip_prefix(b"PK\x01\x02")?;
        let (name, extra, comment) = (u16_at(head, 24)?, u16_at(head, 26)?, u16_at(head, 28)?);
        // Encrypted, or packed in a way that no extension uses.
        let method = u16_at(head, 6)?;
        if u16_at(head, 4)? & 1 != 0 || !matches!(method, 0 | 8) {
            return None;
        }
        found.push(Entry {
            name: std::str::from_utf8(head.get(42..)?.get(..name)?).ok()?,
            deflated: method == 8,
            packed: u32_at(head, 16)?,
            size: u32_at(head, 20)?,
            at: u32_at(head, 38)?,
        });
        at += 46 + name + extra + comment;
    }
    Some(found)
}

impl Entry<'_> {
    fn content(&self, zip: &(impl ReadAt + ?Sized)) -> Result<Vec<u8>, PackageError> {
        if self.packed > MAX_PACKED {
            return Err(PackageError::TooLarge);
        }
        let head = zip.piece(self.at, 30)?;
        let lengths = head.strip_prefix(b"PK\x03\x04").and_then(|_| Some(u16_at(&head, 26)? + u16_at(&head, 28)?));
        let start = self.at + 30 + lengths.ok_or(PackageError::Broken)? as u64;
        let packed = zip.piece(start, self.packed)?;
        let content = if self.deflated {
            miniz_oxide::inflate::decompress_to_vec_with_limit(&packed, self.size as usize)
                .map_err(|_| PackageError::Broken)?
        } else {
            packed
        };
        if content.len() as u64 == self.size { Ok(content) } else { Err(PackageError::Broken) }
    }
}

/// Unpack an archive into `into`, which is empty. Returns the size of the files.
pub fn unzip(zip: &(impl ReadAt + ?Sized), into: &Path) -> Result<u64, PackageError> {
    let (list, count) = list(zip)?;
    let entries = entries(&list, count).ok_or(PackageError::Broken)?;
    // Some projects publish the folder and not what is in it.
    let root = entries
        .iter()
        .filter_map(|e| e.name.strip_suffix(MANIFEST))
        .filter(|root| root.is_empty() || root.find('/') == Some(root.len() - 1))
        .min_by_key(|root| root.len())
        .ok_or(PackageError::Broken)?;
    let mut folder = Folder { path: into, files: 0, bytes: 0 };
    for entry in &entries {
        let Some(name) = entry.name.strip_prefix(root).filter(|name| !name.is_empty() && !name.ends_with('/')) else {
            continue;
        };
        let name = place(name).ok_or(PackageError::Broken)?;
        if name.starts_with(ABOUT_THE_PACKAGE) {
            continue;
        }
        folder.announce(entry.size)?;
        folder.write(&name, &entry.content(zip)?)?;
    }
    Ok(folder.bytes)
}

/// Copy the folder of an extension into `into`, which is empty. Links, and what tools of developers
/// hide in it (`.git`), stay out. Returns the size of the files.
pub fn copy(from: &Path, into: &Path) -> Result<u64, PackageError> {
    let mut folder = Folder { path: into, files: 0, bytes: 0 };
    let mut left = vec![PathBuf::new()];
    while let Some(dir) = left.pop() {
        for entry in from.join(&dir).read_dir()? {
            let entry = entry?;
            let name = entry.file_name().into_string().map_err(|_| PackageError::Broken)?;
            let kind = entry.file_type()?;
            if name.starts_with('.') || kind.is_symlink() {
                continue;
            }
            let path = dir.join(place(&name).ok_or(PackageError::Broken)?);
            if path.starts_with(ABOUT_THE_PACKAGE) {
                continue;
            }
            if kind.is_dir() {
                left.push(path);
                continue;
            }
            folder.announce(entry.metadata()?.len())?;
            folder.write(&path, &std::fs::read(entry.path())?)?;
        }
    }
    Ok(folder.bytes)
}

/// A small archive, as other programs write them.
#[cfg(test)]
pub(super) fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut zip, mut list) = (Vec::new(), Vec::new());
    for (i, (name, content)) in files.iter().enumerate() {
        let deflated = i % 2 == 0;
        let data = if deflated { miniz_oxide::deflate::compress_to_vec(content, 6) } else { content.to_vec() };
        let method: [u8; 2] = if deflated { [8, 0] } else { [0, 0] };
        // The sizes of the first list stay empty, as in the packages of the stores.
        let mut head = vec![20, 0, 8, 8];
        head.extend(method);
        head.extend([0; 16]);
        let at = zip.len() as u32;
        zip.extend(b"PK\x03\x04");
        zip.extend(&head);
        zip.extend((name.len() as u16).to_le_bytes());
        zip.extend([0, 0]);
        zip.extend(name.as_bytes());
        zip.extend(&data);
        list.extend(b"PK\x01\x02\x14\x03\x14\x00\x08\x08");
        list.extend(method);
        list.extend([0; 8]);
        list.extend((data.len() as u32).to_le_bytes());
        list.extend((content.len() as u32).to_le_bytes());
        list.extend((name.len() as u16).to_le_bytes());
        list.extend([0; 12]);
        list.extend(at.to_le_bytes());
        list.extend(name.as_bytes());
    }
    let at = zip.len() as u32;
    zip.extend(&list);
    zip.extend(b"PK\x05\x06\0\0\0\0");
    zip.extend((files.len() as u16).to_le_bytes());
    zip.extend((files.len() as u16).to_le_bytes());
    zip.extend((list.len() as u32).to_le_bytes());
    zip.extend(at.to_le_bytes());
    zip.extend([0, 0]);
    zip
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unpacked(files: &[(&str, &[u8])]) -> Result<Vec<String>, PackageError> {
        let dir = tempfile::tempdir().unwrap();
        unzip(zip(files).as_slice(), dir.path())?;
        let mut names = Vec::new();
        let mut left = vec![dir.path().to_path_buf()];
        while let Some(folder) = left.pop() {
            for entry in folder.read_dir().unwrap().flatten() {
                if entry.path().is_dir() {
                    left.push(entry.path());
                } else {
                    names.push(entry.path().strip_prefix(dir.path()).unwrap().to_str().unwrap().replace('\\', "/"));
                }
            }
        }
        names.sort();
        Ok(names)
    }

    #[test]
    fn an_archive_is_unpacked_with_its_folders() {
        let dir = tempfile::tempdir().unwrap();
        let long = b"let a = 1;\n".repeat(500);
        let files = zip(&[(MANIFEST, b"{}"), ("js/", b""), ("js/a.js", &long), ("_metadata/x", b"1")]);
        let bytes = unzip(files.as_slice(), dir.path());
        assert_eq!(bytes.unwrap(), 2 + long.len() as u64);
        assert_eq!(std::fs::read(dir.path().join("js/a.js")).unwrap(), long);
        assert!(!dir.path().join("_metadata").exists());
        // The folder itself was packed: only what is in it counts.
        let files: &[(&str, &[u8])] = &[("x/manifest.json", b"{}"), ("x/a.js", b""), ("README", b"")];
        assert_eq!(unpacked(files).unwrap(), ["a.js", MANIFEST]);
        for none in [&[("a/b/manifest.json", &b""[..])][..], &[("no-manifest.json", b"")], &[]] {
            assert!(matches!(unpacked(none), Err(PackageError::Broken)), "{none:?}");
        }
    }

    #[test]
    fn a_name_that_leads_elsewhere_refuses_the_package() {
        for name in [
            "../a.js", "a/../../b", "/etc/passwd", "C:/a.js", "a\\b.js", "a.js:stream", "a/./b", "a//b", "nul", "NUL.txt",
            "com1.js", "lpt9", "COM¹.js", "a. ", "a.", "a/ /b", "a\u{0}b", "con .txt", "a?b",
        ] {
            let refused = unpacked(&[(MANIFEST, b"{}"), (name, b"1")]);
            assert!(matches!(refused, Err(PackageError::Broken)), "{name:?}: {refused:?}");
        }
        let fine: &[(&str, &[u8])] =
            &[(MANIFEST, b"{}"), ("comp.js", b""), ("component.js", b""), (".x", b""), ("á b/c#d%.js", b""), ("null", b"")];
        assert_eq!(unpacked(fine).unwrap().len(), 6);
        // Two files with one name: what was read and what runs could be different ones.
        assert!(unpacked(&[(MANIFEST, b"{}"), (MANIFEST, b"[]")]).is_err());
    }

    #[test]
    fn sizes_are_checked_before_memory_is_taken() {
        let mut package = zip(&[(MANIFEST, b"{}"), ("a", b"1")]);
        let place = package.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap() + 24;
        for (size, error) in [(u32::MAX, true), (MAX_FILE as u32 + 1, true), (2, false)] {
            package[place..place + 4].copy_from_slice(&size.to_le_bytes());
            let got = unzip(package.as_slice(), tempfile::tempdir().unwrap().path()).unwrap_err();
            assert_eq!(matches!(got, PackageError::TooLarge), error, "{size}: {got:?}");
        }
        // A small file that becomes a large one than it says stops there.
        let bomb = miniz_oxide::deflate::compress_to_vec(&vec![0; 1 << 20], 6);
        let entry = Entry { name: "a", deflated: true, packed: bomb.len() as u64, size: 10, at: 0 };
        let mut file = b"PK\x03\x04".to_vec();
        file.extend([0; 26]);
        file.extend(&bomb);
        assert!(entry.content(file.as_slice()).is_err());
    }

    /// Cut or changed anywhere, it gives an error or files, and never ends the browser.
    #[test]
    fn broken_packages_do_no_harm() {
        let whole = zip(&[(MANIFEST, b"{}"), ("a/b.js", b"12345"), ("c", b"1")]);
        for i in 0..whole.len() {
            let _ = unzip(&whole[..i], tempfile::tempdir().unwrap().path());
            for byte in [0, 0xff] {
                let mut changed = whole.clone();
                changed[i] = byte;
                let _ = unzip(changed.as_slice(), tempfile::tempdir().unwrap().path());
            }
        }
        let crx = crx(b"key", b"signature", "", &whole);
        for i in 0..crx.len() {
            let _ = Crx::read(&crx[..i]);
            let mut changed = crx.clone();
            changed[i] ^= 0xff;
            let _ = Crx::read(changed.as_slice());
        }
    }

    fn message(fields: &[(u8, &[u8])]) -> Vec<u8> {
        fields.iter().flat_map(|(n, bytes)| [&[n << 3 | 2, bytes.len() as u8][..], *bytes].concat()).collect()
    }

    /// `id`: of the package, or empty for the one of the key.
    fn crx(key: &[u8], signature: &[u8], id: &str, archive: &[u8]) -> Vec<u8> {
        let id = if id.is_empty() { id_of_key(key) } else { id.to_string() };
        let half = |c: u8| c - b'a';
        let id: Vec<u8> = id.as_bytes().chunks(2).map(|c| half(c[0]) << 4 | half(c[1])).collect();
        let signed = message(&[(1, &id)]);
        let store = message(&[(1, b"key of the store"), (2, b"other")]);
        let mut header = message(&[(2, &store), (2, &message(&[(1, key), (2, signature)]))]);
        header.extend([0x82, 0xf1, 0x04, signed.len() as u8]);
        header.extend(&signed);
        let mut file = b"Cr24\x03\0\0\0".to_vec();
        file.extend((header.len() as u32).to_le_bytes());
        file.extend(&header);
        file.extend(archive);
        file
    }

    #[test]
    fn a_signed_package_has_the_id_of_its_key() {
        let file = crx(b"key", b"signature", "", b"zip");
        let read = Crx::read(file.as_slice()).unwrap();
        let archive = read.archive(file.as_slice()).piece(0, 3).unwrap();
        assert_eq!((&read.key[..], &read.signature[..], &archive[..]), (&b"key"[..], &b"signature"[..], &b"zip"[..]));
        assert_eq!(read.id, id_of_key(b"key"));
        assert!(is_id(&read.id));
        // What was signed is the id and all of the archive.
        let other = crx(b"key", b"signature", "", b"zap");
        let read_other = Crx::read(other.as_slice()).unwrap();
        assert_ne!(read.digest(file.as_slice()).unwrap(), read_other.digest(other.as_slice()).unwrap());
        // It says that it is another extension.
        assert!(Crx::read(crx(b"key", b"signature", &"a".repeat(32), b"zip").as_slice()).is_none());
        assert!(Crx::read(&b"Cr24\x02\0\0\0\0\0\0\0"[..]).is_none(), "an old one, signed in a way that is no longer safe");
        // A header that says it is larger than any real one takes no memory.
        assert!(Crx::read(&b"Cr24\x03\0\0\0\xff\xff\xff\xff"[..]).is_none());
        assert!(!is_id("abc") && !is_id(&"q".repeat(32)));
    }

    #[test]
    fn a_folder_is_copied_without_what_hides_in_it() {
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let write = |name: &str| {
            let file = from.path().join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, name).unwrap();
        };
        ["manifest.json", "js/a.js", ".git/config", "_metadata/x"].into_iter().for_each(write);
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/passwd", from.path().join("link")).unwrap();
        assert_eq!(copy(from.path(), to.path()).unwrap(), 20);
        assert_eq!(std::fs::read_to_string(to.path().join("js/a.js")).unwrap(), "js/a.js");
        assert!([".git", "_metadata", "link"].iter().all(|name| to.path().join(name).symlink_metadata().is_err()));
    }
}
