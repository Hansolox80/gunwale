//! Downloads: where files go, safe file names, never overwriting existing
//! files (`report.pdf` -> `report (1).pdf`), and the list of this session's
//! downloads with their progress.
//!
//! This module is pure: the platform layer reports engine events
//! (start / progress / finish) and the app keeps a [`Downloads`] model that
//! the top bar popover and the Downloads page render. Finished downloads are
//! also stored in SQLite (`storage.rs`) for the Downloads page history.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::storage::DownloadState;

/// Session downloads kept in memory for the popover.
pub const MAX_SESSION_ITEMS: usize = 50;

/// Windows reserves these device names in every folder.
const RESERVED: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8", "com9", "lpt1", "lpt2",
    "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Make a suggested name safe on every OS: no folders, no control or
/// reserved characters, no reserved device names, bounded length.
pub fn sanitize_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut out: String = last
        .chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') { '_' } else { c })
        .collect();
    out = out.trim().trim_end_matches(['.', ' ']).trim_start_matches('.').to_string();
    let stem = out.split('.').next().unwrap_or("").to_ascii_lowercase();
    if RESERVED.contains(&stem.as_str()) {
        out = format!("_{out}");
    }
    if out.chars().count() > 200 {
        let (base, ext) = split_ext(&out);
        let keep = 200usize.saturating_sub(ext.chars().count());
        out = base.chars().take(keep).collect::<String>() + ext;
    }
    if out.is_empty() { "download".to_string() } else { out }
}

/// Split `archive.tar.gz` into (`archive`, `.tar.gz`), `a.pdf` into (`a`, `.pdf`).
fn split_ext(name: &str) -> (&str, &str) {
    let lower = name.to_ascii_lowercase();
    for double in [".tar.gz", ".tar.bz2", ".tar.xz", ".tar.zst"] {
        if lower.ends_with(double) && lower.len() > double.len() {
            let at = name.len() - double.len();
            return (&name[..at], &name[at..]);
        }
    }
    match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// File name for a URL when the server suggests none.
pub fn file_name_from_url(url: &str) -> String {
    let name = url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.path_segments()
                .and_then(|mut s| s.next_back().map(str::to_string))
                .filter(|s| !s.is_empty())
                .map(|s| percent_encoding::percent_decode_str(&s).decode_utf8_lossy().into_owned())
        })
        .unwrap_or_default();
    sanitize_file_name(&name)
}

/// File name offered by a `Content-Disposition` header (`filename*=` wins
/// over `filename=`), sanitized; empty when the header has none.
pub fn file_name_from_disposition(header: &str) -> String {
    let mut plain = None;
    let mut extended = None;
    for part in header.split(';').skip(1) {
        let Some((key, value)) = part.split_once('=') else { continue };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "filename*" => {
                // RFC 5987: charset'language'percent-encoded
                let encoded = value.splitn(3, '\'').nth(2).unwrap_or(value);
                extended = Some(percent_encoding::percent_decode_str(encoded).decode_utf8_lossy().into_owned());
            }
            "filename" => plain = Some(value.trim_matches('"').to_string()),
            _ => {}
        }
    }
    match extended.or(plain) {
        Some(name) if !name.trim().is_empty() => sanitize_file_name(&name),
        _ => String::new(),
    }
}

/// First free path for `file_name` in `dir`: `name.ext`, `name (1).ext`, ...
/// `taken` covers files on disk; `reserved` covers downloads still running.
pub fn unique_path(dir: &Path, file_name: &str, taken: impl Fn(&Path) -> bool, reserved: &HashSet<PathBuf>) -> PathBuf {
    let name = sanitize_file_name(file_name);
    let (base, ext) = split_ext(&name);
    let mut candidate = dir.join(&name);
    let mut n = 1;
    while taken(&candidate) || reserved.contains(&candidate) {
        candidate = dir.join(format!("{base} ({n}){ext}"));
        n += 1;
        if n > 10_000 {
            break;
        }
    }
    candidate
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadItem {
    /// Session id (also used by the UI).
    pub id: u64,
    /// Row id in SQLite once stored.
    #[serde(skip)]
    pub db_id: Option<i64>,
    pub url: String,
    pub file_name: String,
    pub path: PathBuf,
    pub received: u64,
    pub total: Option<u64>,
    pub state: DownloadState,
}

/// This session's downloads.
#[derive(Debug, Default)]
pub struct Downloads {
    items: Vec<DownloadItem>,
    next_id: u64,
    reserved: HashSet<PathBuf>,
}

impl Downloads {
    pub fn new() -> Self {
        Self { items: Vec::new(), next_id: 1, reserved: HashSet::new() }
    }

    /// Register a new download and choose where it is saved.
    pub fn start(&mut self, url: &str, dir: &Path, suggested: &str, taken: impl Fn(&Path) -> bool) -> (u64, PathBuf) {
        let name = if suggested.trim().is_empty() { file_name_from_url(url) } else { sanitize_file_name(suggested) };
        let path = unique_path(dir, &name, taken, &self.reserved);
        self.reserved.insert(path.clone());
        let id = self.next_id;
        self.next_id += 1;
        let file_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(name);
        self.items.insert(
            0,
            DownloadItem {
                id,
                db_id: None,
                url: url.to_string(),
                file_name,
                path: path.clone(),
                received: 0,
                total: None,
                state: DownloadState::InProgress,
            },
        );
        self.items.truncate(MAX_SESSION_ITEMS);
        (id, path)
    }

    pub fn get(&self, id: u64) -> Option<&DownloadItem> {
        self.items.iter().find(|d| d.id == id)
    }

    pub fn set_db_id(&mut self, id: u64, db_id: i64) {
        if let Some(d) = self.items.iter_mut().find(|d| d.id == id) {
            d.db_id = Some(db_id);
        }
    }

    pub fn progress(&mut self, id: u64, received: u64, total: Option<u64>) {
        if let Some(d) = self.items.iter_mut().find(|d| d.id == id && d.state == DownloadState::InProgress) {
            d.received = received;
            d.total = total.filter(|t| *t > 0);
        }
    }

    /// Mark a download as done. Returns the finished item.
    pub fn finish(&mut self, id: u64, success: bool, final_path: Option<PathBuf>) -> Option<&DownloadItem> {
        let item = self.items.iter_mut().find(|d| d.id == id)?;
        self.reserved.remove(&item.path);
        item.state = if success { DownloadState::Completed } else { DownloadState::Failed };
        if let Some(p) = final_path {
            item.file_name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            item.path = p;
        }
        if success {
            // Small files finish before any progress report: the size on
            // disk is the truth.
            if let Ok(meta) = std::fs::metadata(&item.path) {
                item.received = item.received.max(meta.len());
            }
            if let Some(t) = item.total {
                item.received = item.received.max(t);
            }
            item.total = Some(item.received);
        }
        Some(item)
    }

    /// Find the running download for a URL (engines that only report URLs).
    pub fn running_for_url(&self, url: &str) -> Option<u64> {
        self.items.iter().find(|d| d.url == url && d.state == DownloadState::InProgress).map(|d| d.id)
    }

    pub fn remove(&mut self, id: u64) {
        self.items.retain(|d| d.id != id || d.state == DownloadState::InProgress);
    }

    pub fn clear_finished(&mut self) {
        self.items.retain(|d| d.state == DownloadState::InProgress);
    }

    pub fn active_count(&self) -> usize {
        self.items.iter().filter(|d| d.state == DownloadState::InProgress).count()
    }

    pub fn items(&self) -> &[DownloadItem] {
        &self.items
    }
}

/// The user's Downloads folder (configured, or the OS default).
pub fn download_dir(configured: &str) -> PathBuf {
    if !configured.is_empty() {
        return PathBuf::from(configured);
    }
    directories::UserDirs::new()
        .and_then(|u| u.download_dir().map(Path::to_path_buf))
        .or_else(|| directories::UserDirs::new().map(|u| u.home_dir().join("Downloads")))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disposition_file_names() {
        assert_eq!(file_name_from_disposition(r#"attachment; filename="report final.pdf""#), "report final.pdf");
        assert_eq!(file_name_from_disposition("attachment; filename=a.zip"), "a.zip");
        assert_eq!(
            file_name_from_disposition(
                r#"attachment; filename="fallback.txt"; filename*=UTF-8''na%C3%AFve%20caf%C3%A9.txt"#
            ),
            "naïve café.txt"
        );
        assert_eq!(file_name_from_disposition(r#"attachment; filename="../../etc/passwd""#), "passwd");
        assert_eq!(file_name_from_disposition("inline"), "");
        assert_eq!(file_name_from_disposition(""), "");
    }

    #[test]
    fn file_names_are_sanitized() {
        assert_eq!(sanitize_file_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_file_name("C:\\Windows\\evil.exe"), "evil.exe");
        assert_eq!(sanitize_file_name("re:port?.pdf"), "re_port_.pdf");
        assert_eq!(sanitize_file_name("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_file_name("  .hidden. "), "hidden");
        assert_eq!(sanitize_file_name(""), "download");
        assert_eq!(sanitize_file_name("a\u{0}b"), "a_b");
        let long = format!("{}.zip", "x".repeat(400));
        let s = sanitize_file_name(&long);
        assert!(s.ends_with(".zip") && s.chars().count() == 200);
    }

    #[test]
    fn names_from_urls() {
        assert_eq!(file_name_from_url("https://a.com/files/report%202024.pdf?x=1"), "report 2024.pdf");
        assert_eq!(file_name_from_url("https://a.com/"), "download");
    }

    #[test]
    fn never_overwrites_existing_files() {
        let dir = Path::new("/dl");
        let on_disk: HashSet<PathBuf> =
            ["/dl/report.pdf", "/dl/report (1).pdf", "/dl/a.tar.gz"].iter().map(PathBuf::from).collect();
        let taken = |p: &Path| on_disk.contains(p);
        let none = HashSet::new();
        assert_eq!(unique_path(dir, "report.pdf", taken, &none), PathBuf::from("/dl/report (2).pdf"));
        assert_eq!(unique_path(dir, "a.tar.gz", taken, &none), PathBuf::from("/dl/a (1).tar.gz"));
        assert_eq!(unique_path(dir, "new.txt", taken, &none), PathBuf::from("/dl/new.txt"));
        assert_eq!(unique_path(dir, "README", taken, &none), PathBuf::from("/dl/README"));
    }

    #[test]
    fn concurrent_downloads_get_distinct_names() {
        let mut d = Downloads::new();
        let dir = Path::new("/dl");
        let (a, pa) = d.start("https://x.com/f.zip", dir, "f.zip", |_| false);
        let (b, pb) = d.start("https://x.com/f.zip", dir, "f.zip", |_| false);
        assert_ne!(a, b);
        assert_eq!(pa, PathBuf::from("/dl/f.zip"));
        assert_eq!(pb, PathBuf::from("/dl/f (1).zip"));
        assert_eq!(d.active_count(), 2);
        assert_eq!(d.running_for_url("https://x.com/f.zip"), Some(b), "newest first");
    }

    #[test]
    fn progress_and_completion() {
        let mut d = Downloads::new();
        let (id, _) = d.start("https://x.com/big.iso", Path::new("/dl"), "", |_| false);
        assert_eq!(d.get(id).unwrap().file_name, "big.iso");
        d.progress(id, 512, Some(1024));
        assert_eq!(d.get(id).unwrap().received, 512);
        assert_eq!(d.get(id).unwrap().total, Some(1024));
        let done = d.finish(id, true, None).unwrap();
        assert_eq!(done.state, DownloadState::Completed);
        assert_eq!(done.received, 1024);
        d.progress(id, 1, Some(2));
        assert_eq!(d.get(id).unwrap().received, 1024, "finished downloads ignore late progress");
        // The name is free again once the download is done.
        let (_, again) = d.start("https://x.com/big.iso", Path::new("/dl"), "big.iso", |_| false);
        assert_eq!(again, PathBuf::from("/dl/big.iso"));
        let (failed, _) = d.start("https://x.com/x", Path::new("/dl"), "x", |_| false);
        assert_eq!(d.finish(failed, false, None).unwrap().state, DownloadState::Failed);
        d.clear_finished();
        assert_eq!(d.items().len(), 1);
    }

    #[test]
    fn session_list_is_bounded() {
        let mut d = Downloads::new();
        for i in 0..(MAX_SESSION_ITEMS + 5) {
            let (id, _) = d.start(&format!("https://x.com/{i}"), Path::new("/dl"), "", |_| false);
            d.finish(id, true, None);
        }
        assert_eq!(d.items().len(), MAX_SESSION_ITEMS);
    }
}
