//! One authenticated snapshot per device. The user's folder provider handles transport.
use crate::{
    config::{self, Paths},
    vault,
};
use aes_gcm::aead::{OsRng, rand_core::RngCore};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
};

static RUN: Mutex<()> = Mutex::new(());
const LIMIT: u64 = 8 * 1024 * 1024;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[derive(Serialize, Deserialize)]
struct Device {
    folder: PathBuf,
    key: [u8; 32],
    id: String,
}

#[derive(Default, Serialize, Deserialize, PartialEq)]
struct Snapshot {
    links: BTreeMap<String, String>,
    // Remember local removals without sending a deletion command to other devices.
    removed: BTreeSet<String>,
}

pub fn file(paths: &Paths) -> PathBuf {
    paths.config_dir.join("bookmark-sync.json")
}
pub fn extensions(paths: &Paths) -> PathBuf {
    paths.config_dir.join("extensions.enabled")
}

#[cfg(windows)]
pub fn extension_runtime(paths: &Paths) -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| extensions(paths).is_file())
}

fn valid(address: &str, title: &str) -> bool {
    address.len() <= 8192
        && title.len() <= 4096
        && url::Url::parse(address).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.host().is_some()
                && u.username().is_empty()
                && u.password().is_none()
        })
}

fn read(path: &Path, key: &[u8; 32]) -> Result<Snapshot> {
    let mut encoded = String::new();
    fs::File::open(path)?.take(LIMIT + 1).read_to_string(&mut encoded)?;
    if encoded.len() as u64 > LIMIT {
        return Err("size".into());
    }
    Ok(serde_json::from_slice(&vault::decrypt_blob(key, &encoded)?)?)
}

pub fn disconnect(paths: &Paths) -> bool {
    let Ok(_lock) = RUN.try_lock() else { return false };
    !file(paths).exists() || fs::remove_file(file(paths)).is_ok()
}

pub fn run(paths: &Paths, pair: Option<(PathBuf, String)>) -> Result<usize> {
    let _lock = RUN.try_lock().map_err(|_| "busy")?;
    let pairing = pair.is_some();
    let device: Device = if let Some((folder, code)) = pair {
        let folder = folder.canonicalize()?;
        if file(paths).exists()
            || paths.config_dir.canonicalize().unwrap_or_else(|_| paths.config_dir.clone()).starts_with(&folder)
            || paths.data_dir.canonicalize()?.starts_with(&folder)
        {
            return Err("folder".into());
        }
        let mut id = [0; 16];
        OsRng.fill_bytes(&mut id);
        Device {
            folder,
            key: B64.decode(code.trim()).map_err(|_| "key")?.try_into().map_err(|_| "key")?,
            id: B64.encode(id),
        }
    } else {
        serde_json::from_slice(&fs::read(file(paths))?)?
    };
    let own = device.folder.join(format!("gunwale-{}.gws", device.id));
    let mut previous = Snapshot::default();
    let mut remote = BTreeMap::new();
    let mut size = 0;
    for entry in fs::read_dir(&device.folder)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("gunwale-") || !name.ends_with(".gws") {
            continue;
        }
        if !entry.file_type()?.is_file() {
            return Err("file".into());
        }
        size += entry.metadata()?.len();
        if size > LIMIT * 8 {
            return Err("size".into());
        }
        let snap = read(&path, &device.key)?;
        if path == own {
            previous = snap
        } else {
            for (url, title) in snap.links {
                if !valid(&url, &title) {
                    return Err("bookmark".into());
                }
                remote
                    .entry(url)
                    .and_modify(|old: &mut String| {
                        if title < *old {
                            *old = title.clone()
                        }
                    })
                    .or_insert(title);
            }
        }
    }
    let mut db = Connection::open_with_flags(paths.storage_file(), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut links = BTreeMap::new();
    {
        let mut stmt = tx.prepare("SELECT url,title FROM bookmarks")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let (url, title): (String, String) = (row.get(0)?, row.get(1)?);
            if valid(&url, &title) {
                links.insert(url, title);
            }
        }
    }
    let hash = |url: &str| B64.encode(Sha256::digest(url.as_bytes()));
    let mut removed = previous.removed.clone();
    for url in previous.links.keys() {
        if !links.contains_key(url) {
            removed.insert(hash(url));
        }
    }
    for url in links.keys() {
        removed.remove(&hash(url));
    }
    let mut position: i64 = tx.query_row("SELECT COALESCE(MAX(position),0) FROM bookmarks", [], |r| r.get(0))?;
    let mut added = 0;
    for (url, title) in remote {
        if links.contains_key(&url) || removed.contains(&hash(&url)) {
            continue;
        }
        position += 1;
        added += tx.execute(
            "INSERT OR IGNORE INTO bookmarks(url,title,added_at,position) VALUES(?,?,?,?)",
            params![url, title, crate::storage::unix_now(), position],
        )?;
        links.insert(url, title);
    }
    let next = Snapshot { links, removed };
    let encoded = if next != previous || !own.exists() {
        let data = vault::encrypt_blob(&device.key, &serde_json::to_vec(&next)?)?;
        if data.len() as u64 > LIMIT {
            return Err("size".into());
        }
        Some(data)
    } else {
        None
    };
    tx.commit()?;
    if let Some(data) = encoded {
        // Don't follow a predictable temporary filename in a shared folder.
        let temp = device.folder.join(format!(".gunwale-{}-{}.tmp", device.id, OsRng.next_u64()));
        use std::io::Write;
        let mut out = crate::owner_only::create_new_file(&temp)?;
        out.write_all(data.as_bytes())?;
        out.sync_all()?;
        drop(out);
        fs::rename(temp, own)?;
    }
    if pairing {
        config::save_json(&file(paths), &device)?;
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Store;
    #[test]
    fn two_profiles_sync_without_sharing_secrets() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("shared");
        fs::create_dir(&folder).unwrap();
        let profile = |name: &str| {
            let p = Paths::under(&root.path().join(name));
            let db = Store::open(&p.storage_file()).unwrap();
            (p, db)
        };
        let (a, first) = profile("a");
        let (b, second) = profile("b");
        let pair = || Some((folder.clone(), B64.encode([42; 32])));
        first.add_bookmark("https://example.org/", "A", 1).unwrap();
        first.add_bookmark("https://me:secret@example.com/", "secret", 1).unwrap();
        second.add_bookmark("https://example.net/", "B", 1).unwrap();
        run(&a, pair()).unwrap();
        let path = fs::read_dir(&folder).unwrap().next().unwrap().unwrap().path();
        assert!(!fs::read_to_string(&path).unwrap().contains("example"));
        assert!(run(&b, Some((folder.clone(), B64.encode([1; 32])))).is_err());
        assert!(!file(&b).exists());
        assert_eq!(run(&b, pair()).unwrap(), 1);
        assert_eq!(run(&a, None).unwrap(), 1);
        assert_eq!(run(&a, None).unwrap(), 0);
        second.remove_bookmark("https://example.org/").unwrap();
        assert_eq!(run(&b, None).unwrap(), 0);
        assert_eq!(second.bookmarks("").unwrap().len(), 1);
        fs::write(path, "corrupt").unwrap();
        assert!(run(&b, None).is_err());
        assert!(disconnect(&b));
    }
}
