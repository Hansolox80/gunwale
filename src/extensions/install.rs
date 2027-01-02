//! Where extensions come from: the two stores, a file or a folder. What is got here is unpacked and read,
//! and nothing more: the person is asked about it before the engine hears of it.
//!
//! A package of a store counts only with the signature of the key that its id is made from, and with the
//! SHA-256 that the store told over HTTPS: the store of Edge sends the files themselves without it.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};
use url::Url;

use super::manifest::{self, ManifestError};
use super::package::{self, Crx, PackageError, ReadAt};
use super::{Source, Version, version_of};
use crate::{outside, owner_only, platform};

/// The page of one extension in a store: which store, and the id.
pub fn store_page(address: &str) -> Option<(Source, String)> {
    let url = Url::parse(address).ok().filter(|url| url.scheme() == "https" && url.port().is_none())?;
    let (source, path) = match url.host_str()? {
        "chromewebstore.google.com" => (Source::Chrome, url.path().strip_prefix("/detail/")?),
        "chrome.google.com" => (Source::Chrome, url.path().strip_prefix("/webstore/detail/")?),
        "microsoftedge.microsoft.com" => (Source::Edge, url.path().strip_prefix("/addons/detail/")?),
        _ => return None,
    };
    let id = path.split('/').take(2).find(|part| package::is_id(part))?;
    Some((source, id.to_string()))
}

/// The first pages of the two stores.
pub const CHROME_STORE: &str = "https://chromewebstore.google.com/";
pub const EDGE_STORE: &str = "https://microsoftedge.microsoft.com/addons/";

/// The store that this page belongs to, whatever it shows.
pub fn store_of(address: &str) -> Option<Source> {
    let url = Url::parse(address).ok()?;
    match url.origin().ascii_serialization().as_str() {
        "https://chromewebstore.google.com" => Some(Source::Chrome),
        "https://microsoftedge.microsoft.com" => Some(Source::Edge),
        _ => None,
    }
}

/// The button of the Chrome Web Store makes the engine download from an address that doesn't exist.
pub fn is_store_button(download: &str) -> bool {
    Url::parse(download).is_ok_and(|url| url.host_str() == Some("permanently-removed.invalid"))
}

/// What the person chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    Store(Source, String),
    /// A `.crx` or a `.zip`.
    File(PathBuf),
    Folder(PathBuf),
}

/// Unpacked in its folder.
#[derive(Debug, Clone)]
pub struct Ready {
    pub id: String,
    pub source: Source,
    pub version: Version,
}

/// Why it was not got. The names are in `extensions.failed.*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Failure {
    Connection,
    /// The store has none with this id for this engine.
    NotInStore,
    /// The signature or the id is not the one that it has to be.
    NotGenuine,
    TooLarge,
    /// No package, or no extension in it.
    NoExtension,
    Disk,
}

impl From<PackageError> for Failure {
    fn from(e: PackageError) -> Self {
        tracing::warn!("a package was not unpacked: {e:?}");
        match e {
            PackageError::Broken => Self::NoExtension,
            PackageError::TooLarge => Self::TooLarge,
            PackageError::Io(_) => Self::Disk,
        }
    }
}

impl From<ManifestError> for Failure {
    fn from(e: ManifestError) -> Self {
        tracing::warn!("a manifest was not taken: {e:?}");
        match e {
            ManifestError::Unreadable | ManifestError::NoExtension => Self::NoExtension,
            ManifestError::Io(_) => Self::Disk,
        }
    }
}

/// What the files are unpacked for.
pub struct Place<'a> {
    /// The folder of all extensions.
    pub dir: &'a Path,
    pub language: &'a str,
    /// The version of the engine, which the stores ask for.
    pub engine: &'a str,
}

/// Get an extension and unpack it. Not on the thread of the window: it can take minutes.
pub fn get(from: &Origin, place: &Place) -> Result<Ready, Failure> {
    match from {
        Origin::Store(source, id) => {
            let found = ask(*source, id, "0.0.0.0", place.engine)?.ok_or(Failure::NotInStore)?;
            from_store(*source, id, &found, place)
        }
        Origin::File(path) => {
            let file = File::open(path).map_err(|_| Failure::Disk)?;
            if file.size().map_err(|_| Failure::Disk)? > package::MAX_PACKAGE {
                return Err(Failure::TooLarge);
            }
            if file.piece(0, 4).is_ok_and(|start| start == b"Cr24") {
                let crx = genuine(&file)?;
                return unpack(crx.id.clone(), Source::Own, &crx.key, place, |to| package::unzip(&crx.archive(&file), to));
            }
            own(path, place, |to| package::unzip(&file, to))
        }
        Origin::Folder(path) => own(path, place, |to| package::copy(path, to)),
    }
}

/// Nobody signed it, so it can't be one that somebody did: its id is made from where it lies.
fn own(path: &Path, place: &Place, files: impl FnOnce(&Path) -> Result<u64, PackageError>) -> Result<Ready, Failure> {
    let path = path.canonicalize().map_err(|_| Failure::Disk)?;
    let key = Sha256::new().chain_update(b"not signed\0").chain_update(path.to_string_lossy().as_bytes()).finalize();
    unpack(package::id_of_key(&key), Source::Own, &key, place, files)
}

fn genuine(file: &(impl ReadAt + ?Sized)) -> Result<Crx, Failure> {
    let crx = Crx::read(file).ok_or(Failure::NoExtension)?;
    let digest = crx.digest(file).map_err(|_| Failure::Disk)?;
    if platform::is_signed_by(&crx.key, &digest, &crx.signature) { Ok(crx) } else { Err(Failure::NotGenuine) }
}

fn unpack(
    id: String,
    source: Source,
    key: &[u8],
    place: &Place,
    files: impl FnOnce(&Path) -> Result<u64, PackageError>,
) -> Result<Ready, Failure> {
    let mark = crate::webview::new_token();
    let folder = place.dir.join(&mark);
    owner_only::create_dir(&folder).map_err(|_| Failure::Disk)?;
    let unpacked = files(&folder).map_err(Failure::from).and_then(|bytes| {
        Ok(Version::new(mark.clone(), bytes, manifest::prepare(&folder, key, &mark, place.language)?))
    });
    match unpacked {
        Ok(version) => Ok(Ready { id, source, version }),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&folder);
            Err(e)
        }
    }
}

/// What a store has.
#[derive(Debug, PartialEq, Eq)]
struct Found {
    version: String,
    url: String,
    sha256: String,
}

/// Look for a version that is newer than `after`.
pub fn update(source: Source, id: &str, after: &str, wants: impl Fn(&str) -> bool, place: &Place) -> Result<Option<Ready>, Failure> {
    match ask(source, id, after, place.engine)? {
        Some(found) if wants(&found.version) => from_store(source, id, &found, place).map(Some),
        _ => Ok(None),
    }
}

/// Ask a store for a version after `after`. `None`: it has none.
fn ask(source: Source, id: &str, after: &str, engine: &str) -> Result<Option<Found>, Failure> {
    let store = match source {
        Source::Chrome => "https://clients2.google.com/service/update2/crx?response=updatecheck&acceptformat=crx3",
        Source::Edge => "https://edge.microsoft.com/extensionwebstorebase/v1/crx?response=updatecheck&prod=chromiumcrx",
        Source::Own => return Ok(None),
    };
    let mut url = Url::parse(store).map_err(|_| Failure::NotInStore)?;
    url.query_pairs_mut().append_pair("prodversion", engine).append_pair("x", &format!("id={id}&v={after}&uc"));
    let answer = fetch(url, 1 << 20)?;
    Ok(found_in(&String::from_utf8_lossy(&answer), id))
}

/// The answer is XML of one kind, and only a few of its values count.
fn found_in(answer: &str, id: &str) -> Option<Found> {
    let app = answer.split("<app ").skip(1).find(|app| value(app, "appid") == Some(id.into()))?;
    let check = app.split_once("<updatecheck ")?.1.split_once('>')?.0;
    let sha256 = value(check, "hash_sha256")?.to_ascii_lowercase();
    let found = Found { version: value(check, "version")?, url: value(check, "codebase")?, sha256 };
    (value(check, "status")? == "ok" && found.sha256.len() == 64).then_some(found)
}

fn value(tag: &str, name: &str) -> Option<String> {
    let tag = tag.split_once('>').map_or(tag, |(tag, _)| tag);
    let (_, rest) = tag.split_once(&format!("{name}=\""))?;
    Some(rest.split_once('"')?.0.replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"))
}

/// A package on its way: in a folder of its own, which goes whatever happens. Should the browser end
/// meanwhile, the next start deletes it as it does an old version.
struct Download(PathBuf);

impl Download {
    fn new(dir: &Path) -> Result<Self, Failure> {
        let folder = dir.join(crate::webview::new_token());
        owner_only::create_dir(&folder).map_err(|_| Failure::Disk)?;
        Ok(Self(folder))
    }
}

impl Drop for Download {
    fn drop(&mut self) {
        if let Err(e) = std::fs::remove_dir_all(&self.0) {
            tracing::warn!("a downloaded package was not deleted: {e}");
        }
    }
}

fn from_store(source: Source, id: &str, found: &Found, place: &Place) -> Result<Ready, Failure> {
    let url = Url::parse(&found.url).map_err(|_| Failure::NotInStore)?;
    let download = Download::new(place.dir)?;
    let path = download.0.join("package.crx");
    let mut file = owner_only::create_new_file(&path).map_err(|_| Failure::Disk)?;
    fetch_into(url, package::MAX_PACKAGE, &mut file)?;
    drop(file);
    let file = File::open(&path).map_err(|_| Failure::Disk)?;
    taken(source, id, found, &file, place)
}

fn taken(source: Source, id: &str, found: &Found, file: &(impl ReadAt + ?Sized), place: &Place) -> Result<Ready, Failure> {
    let sha256 = file.digest_from(0, Sha256::new()).map_err(|_| Failure::Disk)?;
    let sha256: String = sha256.iter().map(|b| format!("{b:02x}")).collect();
    let crx = genuine(file)?;
    if sha256 != found.sha256 || crx.id != id {
        return Err(Failure::NotGenuine);
    }
    let ready = unpack(crx.id.clone(), source, &crx.key, place, |to| package::unzip(&crx.archive(file), to))?;
    // The store of Edge writes 5.5.1.0 for a manifest with 5.5.1.
    let (is, named) = (version_of(&ready.version.version), version_of(&found.version));
    if is.is_none() || is != named {
        let _ = std::fs::remove_dir_all(place.dir.join(&ready.version.mark));
        return Err(Failure::NotGenuine);
    }
    Ok(ready)
}

/// A short answer, in memory.
fn fetch(url: Url, limit: u64) -> Result<Vec<u8>, Failure> {
    let mut bytes = Vec::new();
    fetch_into(url, limit, &mut bytes)?;
    Ok(bytes)
}

/// Nothing goes along that says who asks. At most `limit` bytes are written.
fn fetch_into(url: Url, limit: u64, to: &mut impl Write) -> Result<(), Failure> {
    let config = ureq::Agent::config_builder()
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                .build(),
        )
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_recv_body(Some(Duration::from_secs(30 * 60)))
        .build();
    let agent = outside::Guard::new(url.as_str()).agent(config);
    let failed = |e: &dyn std::fmt::Display| {
        tracing::warn!("a store of extensions did not answer: {e}");
        Failure::Connection
    };
    let mut url = url;
    for _ in 0..5 {
        let mut answer = agent.get(url.as_str()).call().map_err(|e| failed(&e))?;
        let status = answer.status();
        if status.is_redirection() {
            let to = answer.headers().get("location").and_then(|to| to.to_str().ok()).unwrap_or_default();
            url = outside::redirect(&url, to).ok_or_else(|| failed(&"an unsafe redirect"))?;
            continue;
        }
        if matches!(status.as_u16(), 204 | 404) {
            return Err(Failure::NotInStore);
        }
        if status != 200 {
            return Err(failed(&status));
        }
        // Said before it is sent: nothing of a package that is too large is downloaded.
        if answer.body().content_length().is_some_and(|length| length > limit) {
            return Err(Failure::TooLarge);
        }
        let mut body = answer.body_mut().as_reader().take(limit + 1);
        let (mut buffer, mut got) = (vec![0; 64 << 10], 0);
        loop {
            let length = match body.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(length) => length,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(failed(&e)),
            };
            got += length as u64;
            if got > limit {
                return Err(Failure::TooLarge);
            }
            to.write_all(&buffer[..length]).map_err(|_| Failure::Disk)?;
        }
    }
    Err(failed(&"too many redirects"))
}

#[cfg(test)]
mod tests {
    use super::super::manifest::Right;
    use super::*;

    const ID: &str = "lggomiemabhlbjcdihgljbolmfeccgfn";
    /// Version 1.0 of an extension that does nothing, signed with a key that nobody has any more.
    const SIGNED: &[u8] = include_bytes!("../../tests/signed.crx");

    fn place(dir: &Path) -> Place<'_> {
        Place { dir, language: "en", engine: "159.0.0.0" }
    }

    fn is_empty(dir: &Path) -> bool {
        dir.read_dir().unwrap().next().is_none()
    }

    #[test]
    fn the_buttons_of_settings_open_the_stores() {
        assert_eq!(store_of(CHROME_STORE), Some(Source::Chrome));
        assert_eq!(store_of(EDGE_STORE), Some(Source::Edge));
    }

    #[test]
    fn the_page_of_an_extension_in_a_store() {
        let page = |address: &str| store_page(&address.replace("ID", ID)).map(|(source, id)| (source, id == ID));
        for address in [
            "https://chromewebstore.google.com/detail/ublock-origin-lite/ID",
            "https://chromewebstore.google.com/detail/ID?hl=pt-BR",
            "https://chromewebstore.google.com/detail/x/ID/reviews",
            "https://chrome.google.com/webstore/detail/x/ID",
        ] {
            assert_eq!(page(address), Some((Source::Chrome, true)), "{address}");
        }
        assert_eq!(page("https://microsoftedge.microsoft.com/addons/detail/x/ID"), Some((Source::Edge, true)));
        for address in [
            "https://chromewebstore.google.com/", "https://chromewebstore.google.com/category/extensions/ID",
            "http://chromewebstore.google.com/detail/ID", "https://chromewebstore.google.com:8443/detail/ID",
            "https://chromewebstore.google.com.a.test/detail/ID", "https://a.test/detail/x/ID",
            "https://chromewebstore.google.com/detail/x/y/ID", "https://chrome.google.com/detail/ID", "ID",
        ] {
            assert_eq!(page(address), None, "{address}");
        }
        assert!(is_store_button("https://permanently-removed.invalid/?response=redirect&os=win&x=id%3DID"));
        assert!(!is_store_button("https://a.test/permanently-removed.invalid/x.crx"));
    }

    #[test]
    fn only_the_two_stores_are_stores() {
        assert_eq!(store_of("https://microsoftedge.microsoft.com/addons/search/x"), Some(Source::Edge));
        assert_eq!(store_of("https://chromewebstore.google.com/"), Some(Source::Chrome));
        for other in ["http://microsoftedge.microsoft.com/", "https://microsoftedge.microsoft.com:8443/", "https://www.microsoft.com/",
            "https://microsoftedge.microsoft.com.example/", "https://example.com/?https://chromewebstore.google.com/", ""] {
            assert_eq!(store_of(other), None, "{other}");
        }
    }

    #[test]
    fn the_answer_of_a_store_is_read() {
        let sum = "AB".repeat(32);
        let app = |id: &str, check: &str| format!("<app appid=\"{id}\" status=\"ok\"><updatecheck {check}/></app>");
        let ok = |sum: &str| format!("codebase=\"https://a.test/x.crx?a=1&amp;b=2\" hash_sha256=\"{sum}\" status=\"ok\" version=\"1.2\"");
        let answer = |apps: &str| format!("<?xml version=\"1.0\"?><gupdate xmlns=\"x\" protocol=\"2.0\">{apps}</gupdate>");
        let found = Found { version: "1.2".into(), url: "https://a.test/x.crx?a=1&b=2".into(), sha256: "ab".repeat(32) };
        let other = app(&"a".repeat(32), &ok(&sum).replace("1.2", "6.6"));
        assert_eq!(found_in(&answer(&(other.clone() + &app(ID, &ok(&sum)))), ID), Some(found));
        // Without a sum nobody can say that the file is the right one.
        for apps in [
            other.clone(),
            app(ID, "status=\"noupdate\"") + &other,
            app(ID, &ok("")),
            app(ID, &ok(&sum).replace("\"ok\"", "\"noupdate\"")),
            String::new(),
        ] {
            assert_eq!(found_in(&answer(&apps), ID), None, "{apps}");
        }
    }

    #[test]
    fn a_package_that_nobody_signed_has_an_id_of_its_own() {
        let (dir, files) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        // It says that it is one of a store.
        let manifest = br#"{ "manifest_version": 3, "name": "x", "version": "1", "key": "AAAA" }"#;
        let zip = files.path().join("x.zip");
        std::fs::write(&zip, package::zip(&[(package::MANIFEST, manifest)])).unwrap();
        let unpacked = files.path().join("x");
        std::fs::create_dir(&unpacked).unwrap();
        std::fs::write(unpacked.join(package::MANIFEST), manifest).unwrap();
        let ids: Vec<String> = [Origin::File(zip.clone()), Origin::Folder(unpacked), Origin::File(zip)]
            .iter()
            .map(|from| {
                let ready = get(from, &place(dir.path())).unwrap();
                assert!(dir.path().join(&ready.version.mark).join(package::MANIFEST).exists());
                assert_eq!(ready.source, Source::Own);
                ready.id
            })
            .collect();
        assert_eq!(ids[0], ids[2], "the same file again is a newer version of the same extension");
        assert_ne!(ids[0], ids[1]);
        assert_ne!(ids[0], package::id_of_key(&[0, 0, 0]));
    }

    #[test]
    fn what_was_not_taken_leaves_nothing_behind() {
        let (dir, files) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for (i, content) in [&b"no package"[..], b"Cr24", &package::zip(&[(package::MANIFEST, b"{}")])].iter().enumerate() {
            let file = files.path().join(i.to_string());
            std::fs::write(&file, content).unwrap();
            assert_eq!(get(&Origin::File(file), &place(dir.path())).unwrap_err(), Failure::NoExtension, "{i}");
        }
        assert_eq!(get(&Origin::File(files.path().join("none")), &place(dir.path())).unwrap_err(), Failure::Disk);
        assert_eq!(get(&Origin::Folder(files.path().into()), &place(dir.path())).unwrap_err(), Failure::NoExtension);
        assert!(is_empty(dir.path()));
    }

    /// The largest packages of the stores have some 140 MB (Keeper, Read&Write): up to 1.0-b9 every one
    /// over 128 MB was refused as too large.
    #[test]
    fn a_package_as_large_as_the_largest_of_the_stores_is_taken() {
        let (dir, files) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        // The list of a ZIP archive says where its files are: the room before them is not read.
        let mut zip = package::zip(&[(package::MANIFEST, br#"{ "manifest_version": 3, "name": "x", "version": "1" }"#)]);
        let large = files.path().join("large.zip");
        let mut file = std::fs::File::create(&large).unwrap();
        let room: u32 = 140 << 20;
        file.set_len(room.into()).unwrap();
        std::io::Seek::seek(&mut file, std::io::SeekFrom::End(0)).unwrap();
        let list = zip.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
        let header = zip[list + 42..list + 46].try_into().unwrap();
        zip[list + 42..list + 46].copy_from_slice(&(u32::from_le_bytes(header) + room).to_le_bytes());
        let end = zip.len() - 22;
        zip[end + 16..end + 20].copy_from_slice(&(list as u32 + room).to_le_bytes());
        file.write_all(&zip).unwrap();
        drop(file);
        let ready = get(&Origin::File(large.clone()), &place(dir.path())).unwrap();
        assert_eq!(ready.version.version, "1");
        // One that is too large is not read at all.
        std::fs::OpenOptions::new().write(true).open(&large).unwrap().set_len(package::MAX_PACKAGE + 1).unwrap();
        assert_eq!(get(&Origin::File(large), &place(dir.path())).unwrap_err(), Failure::TooLarge);
    }

    #[test]
    fn the_person_is_told_the_limit_in_every_language() {
        let locales = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/locales");
        for file in locales.read_dir().unwrap().flatten() {
            let text = std::fs::read_to_string(file.path()).unwrap();
            let line = text.lines().find(|line| line.trim_start().starts_with("\"tooLarge\"")).unwrap();
            assert!(line.contains(&format!("{} M", package::MAX_PACKAGE >> 20)) || line.contains(&format!("{} МБ", package::MAX_PACKAGE >> 20)), "{line}");
        }
    }

    /// A download that fails leaves no piece of the package behind.
    #[test]
    fn a_download_that_fails_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let found = Found { version: "1".into(), url: "https://127.0.0.1:1/x.crx".into(), sha256: "0".repeat(64) };
        assert_eq!(from_store(Source::Chrome, ID, &found, &place(dir.path())).unwrap_err(), Failure::Connection);
        assert!(is_empty(dir.path()));
    }

    /// Only Windows checks signatures here: no other engine runs extensions.
    #[test]
    fn a_package_of_a_store_is_the_one_that_the_store_named() {
        let dir = tempfile::tempdir().unwrap();
        let found = |version: &str, file: &[u8]| Found {
            version: version.into(),
            url: String::new(),
            sha256: Sha256::digest(file).iter().map(|b| format!("{b:02x}")).collect(),
        };
        let take = |id: &str, found: &Found, file: &[u8]| taken(Source::Chrome, id, found, file, &place(dir.path()));
        let mut changed = SIGNED.to_vec();
        *changed.last_mut().unwrap() ^= 1;
        let refused = [
            ("its files are others", take(ID, &found("1.0", &changed), &changed)),
            ("the file is not the one that was named", take(ID, &found("1.0", b"another"), SIGNED)),
            ("it is another extension", take(&"a".repeat(32), &found("1.0", SIGNED), SIGNED)),
            ("it is an older version", take(ID, &found("2.0", SIGNED), SIGNED)),
        ];
        for (why, answer) in refused {
            assert_eq!(answer.unwrap_err(), Failure::NotGenuine, "{why}");
        }
        assert!(is_empty(dir.path()));
        if platform::EXTENSIONS {
            for same in ["1", "1.0.0.0"] {
                assert_eq!(take(ID, &found(same, SIGNED), SIGNED).unwrap().version.version, "1.0", "{same}");
            }
            let ready = take(ID, &found("1.0", SIGNED), SIGNED).unwrap();
            assert_eq!((ready.id.as_str(), ready.source, ready.version.name.as_str()), (ID, Source::Chrome, "Signed"));
            assert_eq!(ready.version.rights, [Right::Script("https://a.test/*".into(), String::new())]);
        }
    }

    /// Real packages, when there are some: `MB_PACKAGES` is a folder of them.
    #[test]
    fn real_packages_are_taken() {
        let Some(from) = std::env::var_os("MB_PACKAGES") else { return };
        let dir = tempfile::tempdir().unwrap();
        for file in Path::new(&from).read_dir().unwrap().flatten() {
            let start = std::time::Instant::now();
            let Ready { id, version, .. } = get(&Origin::File(file.path()), &place(dir.path())).unwrap();
            println!("{:?}: {id} {} {} {} bytes, {:?}", file.file_name(), version.name, version.version, version.bytes, start.elapsed());
            println!("  popup {} options {} asks {}", version.popup, version.options, version.asks_site);
            println!("  {}", serde_json::to_string(&manifest::explain(&version.rights)).unwrap());
        }
    }
}
