//! Local-only browsing, privacy, and performance statistics engine.
//!
//! All data stays 100% on-device in SQLite (`stats_daily`, `stats_domains`,
//! `stats_counters` — schema v4) and is **strictly disabled** in Private Mode:
//! when [`StatsRecorder::new(true)`] is created, every `record_*` method is a
//! guaranteed no-op.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use url::Url;

/// Time range selector for the `gunwale://stats` dashboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum StatsRange {
    #[serde(rename = "today")]
    Today,
    #[default]
    #[serde(rename = "7d")]
    Days7,
    #[serde(rename = "30d")]
    Days30,
    #[serde(rename = "all")]
    All,
}

impl StatsRange {
    /// Parse a range query parameter (`"today"`, `"7d"`, `"30d"`, `"all"`).
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "today" | "1d" => Self::Today,
            "7d" | "week" => Self::Days7,
            "30d" | "month" => Self::Days30,
            "all" | "alltime" | "all_time" | "all-time" => Self::All,
            _ => Self::Days7,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::All => "all",
        }
    }

    /// Number of calendar days covered by fixed ranges (`None` for [`Self::All`]).
    pub fn fixed_days(self) -> Option<u64> {
        match self {
            Self::Today => Some(1),
            Self::Days7 => Some(7),
            Self::Days30 => Some(30),
            Self::All => None,
        }
    }
}

/// Coarse file category for download statistics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DownloadCategory {
    Installers,
    Docs,
    Images,
    Archives,
    Media,
    Other,
}

impl DownloadCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Installers => "installers",
            Self::Docs => "docs",
            Self::Images => "images",
            Self::Archives => "archives",
            Self::Media => "media",
            Self::Other => "other",
        }
    }
}

/// Classify a downloaded file name into a [`DownloadCategory`] by extension.
pub fn categorize_filename(name: &str) -> DownloadCategory {
    let trimmed = name.trim();
    let without_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let base = without_query.rsplit(['/', '\\']).next().unwrap_or(without_query);
    let Some((_, ext)) = base.rsplit_once('.') else {
        return DownloadCategory::Other;
    };
    match ext.to_ascii_lowercase().as_str() {
        "exe" | "msi" | "dmg" | "pkg" | "deb" | "rpm" | "appimage" | "msix" => DownloadCategory::Installers,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "csv" | "odt" | "epub" => {
            DownloadCategory::Docs
        }
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" | "avif" => DownloadCategory::Images,
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" => DownloadCategory::Archives,
        "mp4" | "mkv" | "webm" | "mov" | "avi" | "mp3" | "wav" | "flac" | "ogg" | "m4a" => DownloadCategory::Media,
        _ => DownloadCategory::Other,
    }
}

/// Batched statistics delta flushed periodically from [`StatsRecorder`] to SQLite.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsDelta {
    /// `YYYY-MM-DD` date key.
    pub day_key: String,
    /// Quarter-day bucket: `0` = 00-05, `1` = 06-11, `2` = 12-17, `3` = 18-23.
    pub hour_bucket: u8,
    pub ads_blocked: u64,
    pub trackers_blocked: u64,
    pub cosmetic_hidden: u64,
    pub params_stripped: u64,
    pub https_upgrades: u64,
    pub page_visits: u64,
    pub searches: u64,
    pub tabs_opened: u64,
    pub tabs_slept: u64,
    pub memory_saved_kb: u64,
    pub peak_tabs: u64,
    pub energy_saver_secs: u64,
    pub preload_hits: u64,
    pub downloads_completed: u64,
    pub downloads_bytes: u64,
    pub downloads_accelerated: u64,
    pub download_speed_sum_bps: u64,
    pub download_speed_samples: u64,
    pub download_peak_speed_bps: u64,
    pub visited_domains: Vec<(String, u64)>,
    pub blocked_domains: Vec<(String, u64)>,
    pub search_engines: Vec<(String, u64)>,
    pub download_categories: Vec<(String, u64)>,
}

/// Aggregated domain ranking entry with optional cached favicon key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomainStat {
    pub domain: String,
    pub count: u64,
    pub favicon: Option<String>,
}

/// Single day's summary point for time-series charts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DailyPoint {
    pub day: String,
    pub visits: u64,
    pub blocked: u64,
    pub searches: u64,
}

/// Named counter pair (used for search engines and download categories).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedCount {
    pub name: String,
    pub count: u64,
}

/// Complete statistics payload returned to `gunwale://stats`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsSnapshot {
    pub range: StatsRange,
    pub days_in_range: u64,
    pub ads_blocked: u64,
    pub trackers_blocked: u64,
    pub total_blocked: u64,
    pub cosmetic_hidden: u64,
    pub params_stripped: u64,
    pub https_upgrades: u64,
    pub estimated_data_saved_bytes: u64,
    pub estimated_time_saved_ms: u64,
    pub tabs_slept: u64,
    pub memory_saved_bytes: u64,
    pub peak_tabs: u64,
    pub tabs_opened: u64,
    pub energy_saver_secs: u64,
    pub preload_hits: u64,
    pub page_visits: u64,
    pub searches: u64,
    pub downloads_completed: u64,
    pub downloads_bytes: u64,
    pub downloads_accelerated: u64,
    pub avg_download_speed_bps: u64,
    pub peak_download_speed_bps: u64,
    /// Activity across 4 quarter-day buckets: `[night, morning, afternoon, evening]`.
    pub time_of_day: [u64; 4],
    pub daily: Vec<DailyPoint>,
    pub top_blocked_domains: Vec<DomainStat>,
    pub top_visited_domains: Vec<DomainStat>,
    pub search_engines: Vec<NamedCount>,
    pub download_categories: Vec<NamedCount>,
    pub live_rust_ram_bytes: u64,
    pub live_awake_tabs: usize,
    pub live_sleeping_tabs: usize,
}

/// Conservative estimate of bandwidth saved by blocking ads, trackers, and cosmetic elements.
pub fn estimate_data_saved_bytes(ads_blocked: u64, trackers_blocked: u64, cosmetic_hidden: u64) -> u64 {
    ads_blocked
        .saturating_mul(38_000)
        .saturating_add(trackers_blocked.saturating_mul(12_000))
        .saturating_add(cosmetic_hidden.saturating_mul(4_000))
}

/// Conservative estimate of page-load time saved in milliseconds.
pub fn estimate_time_saved_ms(total_blocked: u64, preload_hits: u64) -> u64 {
    total_blocked.saturating_mul(50).saturating_add(preload_hits.saturating_mul(180))
}

/// Convert a Unix timestamp (seconds) into a `YYYY-MM-DD` UTC date string.
///
/// Uses Howard Hinnant's exact civil-from-days conversion (no external date crate).
pub fn day_key_from_unix(unix_secs: i64) -> String {
    let days = unix_secs.div_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Compute a `YYYY-MM-DD` UTC date key offset by `days_delta` days from `unix_secs`.
pub fn day_key_offset(unix_secs: i64, days_delta: i64) -> String {
    let days = unix_secs.div_euclid(86_400).saturating_add(days_delta);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Quarter-day bucket (`0` = 00-05, `1` = 06-11, `2` = 12-17, `3` = 18-23).
pub fn hour_bucket_from_unix(unix_secs: i64) -> u8 {
    let hour = (unix_secs.rem_euclid(86_400) / 3600) as u8;
    (hour / 6).min(3)
}

/// Seconds to add to UTC to get the device's wall clock. Refreshed by the
/// storage thread, so days and times of day match what the user's clock shows.
static LOCAL_OFFSET_SECS: AtomicI64 = AtomicI64::new(0);

/// Store the device's current UTC offset. Values no real time zone has are ignored.
pub fn set_local_offset(secs: i64) {
    if (-14 * 3600..=15 * 3600).contains(&secs) {
        LOCAL_OFFSET_SECS.store(secs, Ordering::Relaxed);
    }
}

/// Unix time shifted to the device's wall clock.
pub fn local_now_secs() -> i64 {
    unix_now_secs().saturating_add(LOCAL_OFFSET_SECS.load(Ordering::Relaxed))
}

/// Current local `YYYY-MM-DD` day key.
pub fn current_day_key() -> String {
    day_key_from_unix(local_now_secs())
}

/// Current local quarter-day bucket (`0..=3`).
pub fn current_hour_bucket() -> u8 {
    hour_bucket_from_unix(local_now_secs())
}

fn unix_now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Exact Gregorian calendar conversion from days since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32; // [1, 12]
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d)
}

/// The time now, for a log: `2026-12-24T20:06:29Z`.
pub fn utc_stamp() -> String {
    let now = unix_now_secs();
    let (year, month, day) = civil_from_days(now.div_euclid(86_400));
    let secs = now.rem_euclid(86_400);
    format!("{year}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", secs / 3600, secs / 60 % 60, secs % 60)
}

/// Normalize a domain from a full HTTP(S) URL or bare host string.
fn normalize_domain(raw: &str, require_http_url: bool) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let host_owned = if let Ok(parsed) = Url::parse(trimmed) {
        if !matches!(parsed.scheme(), "http" | "https") {
            return None;
        }
        parsed.host_str()?.to_ascii_lowercase()
    } else if require_http_url {
        return None;
    } else {
        // Bare domain or host[:port]
        let no_path = trimmed.split(['/', '?', '#']).next().unwrap_or(trimmed);
        let host = no_path.split(':').next().unwrap_or(no_path);
        if host.is_empty() || host.contains(char::is_whitespace) {
            return None;
        }
        host.to_ascii_lowercase()
    };

    let host = host_owned.trim_end_matches('.');
    let bare = host.strip_prefix("www.").filter(|s| !s.is_empty()).unwrap_or(host);
    if bare.is_empty() || bare.len() > 253 {
        return None;
    }
    Some(bare.to_string())
}

/// In-memory accumulator that batches statistics before flushing to SQLite.
///
/// When constructed with `private = true`, every `record_*` method is a strict
/// no-op and [`Self::take_delta`] always returns `None`.
#[derive(Debug, Clone)]
pub struct StatsRecorder {
    private: bool,
    dirty: bool,
    delta: StatsDelta,
    visited_domains: HashMap<String, u64>,
    blocked_domains: HashMap<String, u64>,
    search_engines: HashMap<String, u64>,
    download_categories: HashMap<String, u64>,
}

impl StatsRecorder {
    pub fn new(private: bool) -> Self {
        Self {
            private,
            dirty: false,
            delta: StatsDelta::default(),
            visited_domains: HashMap::new(),
            blocked_domains: HashMap::new(),
            search_engines: HashMap::new(),
            download_categories: HashMap::new(),
        }
    }

    pub fn is_private(&self) -> bool {
        self.private
    }

    fn touch(&mut self) {
        if self.delta.day_key.is_empty() {
            self.delta.day_key = current_day_key();
        }
        self.delta.hour_bucket = current_hour_bucket();
        self.dirty = true;
    }

    pub fn record_ad_blocked(&mut self, domain: Option<&str>, is_tracker: bool) {
        if self.private {
            return;
        }
        self.touch();
        if is_tracker {
            self.delta.trackers_blocked = self.delta.trackers_blocked.saturating_add(1);
        } else {
            self.delta.ads_blocked = self.delta.ads_blocked.saturating_add(1);
        }
        if let Some(dom) = domain.and_then(|d| normalize_domain(d, false)) {
            *self.blocked_domains.entry(dom).or_insert(0) += 1;
        }
    }

    pub fn record_cosmetic_hidden(&mut self, count: u64) {
        if self.private || count == 0 {
            return;
        }
        self.touch();
        self.delta.cosmetic_hidden = self.delta.cosmetic_hidden.saturating_add(count);
    }

    pub fn record_params_stripped(&mut self, count: u64) {
        if self.private || count == 0 {
            return;
        }
        self.touch();
        self.delta.params_stripped = self.delta.params_stripped.saturating_add(count);
    }

    pub fn record_https_upgrade(&mut self) {
        if self.private {
            return;
        }
        self.touch();
        self.delta.https_upgrades = self.delta.https_upgrades.saturating_add(1);
    }

    pub fn record_page_visit(&mut self, url: &str) {
        if self.private {
            return;
        }
        let Some(domain) = normalize_domain(url, true) else {
            return;
        };
        self.touch();
        self.delta.page_visits = self.delta.page_visits.saturating_add(1);
        *self.visited_domains.entry(domain).or_insert(0) += 1;
    }

    pub fn record_search(&mut self, engine_name: &str) {
        if self.private {
            return;
        }
        let name = engine_name.trim();
        self.touch();
        self.delta.searches = self.delta.searches.saturating_add(1);
        if !name.is_empty() {
            *self.search_engines.entry(name.to_string()).or_insert(0) += 1;
        }
    }

    pub fn record_tab_opened(&mut self, concurrent_tabs: usize) {
        if self.private {
            return;
        }
        self.touch();
        self.delta.tabs_opened = self.delta.tabs_opened.saturating_add(1);
        self.delta.peak_tabs = self.delta.peak_tabs.max(concurrent_tabs as u64);
    }

    pub fn record_tab_slept(&mut self, estimated_mb: u64) {
        if self.private {
            return;
        }
        self.touch();
        self.delta.tabs_slept = self.delta.tabs_slept.saturating_add(1);
        self.delta.memory_saved_kb = self.delta.memory_saved_kb.saturating_add(estimated_mb.saturating_mul(1024));
    }

    pub fn record_energy_saver_secs(&mut self, secs: u64) {
        if self.private || secs == 0 {
            return;
        }
        self.touch();
        self.delta.energy_saver_secs = self.delta.energy_saver_secs.saturating_add(secs);
    }

    pub fn record_preload_hit(&mut self) {
        if self.private {
            return;
        }
        self.touch();
        self.delta.preload_hits = self.delta.preload_hits.saturating_add(1);
    }

    pub fn record_download_completed(
        &mut self,
        file_name: &str,
        bytes: u64,
        avg_speed_bps: u64,
        peak_speed_bps: u64,
        accelerated: bool,
    ) {
        if self.private {
            return;
        }
        self.touch();
        self.delta.downloads_completed = self.delta.downloads_completed.saturating_add(1);
        self.delta.downloads_bytes = self.delta.downloads_bytes.saturating_add(bytes);
        if accelerated {
            self.delta.downloads_accelerated = self.delta.downloads_accelerated.saturating_add(1);
        }
        if avg_speed_bps > 0 {
            self.delta.download_speed_sum_bps = self.delta.download_speed_sum_bps.saturating_add(avg_speed_bps);
            self.delta.download_speed_samples = self.delta.download_speed_samples.saturating_add(1);
        }
        self.delta.download_peak_speed_bps = self.delta.download_peak_speed_bps.max(peak_speed_bps).max(avg_speed_bps);
        let category = categorize_filename(file_name).as_str().to_string();
        *self.download_categories.entry(category).or_insert(0) += 1;
    }

    pub fn is_dirty(&self) -> bool {
        !self.private && self.dirty
    }

    /// Take and reset the accumulated delta for persistence. Returns `None`
    /// when nothing has been recorded or when Private Mode is active.
    pub fn take_delta(&mut self) -> Option<StatsDelta> {
        if self.private || !self.dirty {
            return None;
        }
        let mut out = std::mem::take(&mut self.delta);
        if out.day_key.is_empty() {
            out.day_key = current_day_key();
        }
        out.visited_domains = self.visited_domains.drain().collect();
        out.blocked_domains = self.blocked_domains.drain().collect();
        out.search_engines = self.search_engines.drain().collect();
        out.download_categories = self.download_categories.drain().collect();
        self.dirty = false;
        Some(out)
    }
}

/// Lightweight on-demand reader of the current Rust process working set / RSS in bytes.
#[cfg(target_os = "windows")]
pub fn current_process_ram_bytes() -> u64 {
    #[repr(C)]
    #[allow(non_snake_case)]
    struct ProcessMemoryCountersEx {
        cb: u32,
        PageFaultCount: u32,
        PeakWorkingSetSize: usize,
        WorkingSetSize: usize,
        QuotaPeakPagedPoolUsage: usize,
        QuotaPagedPoolUsage: usize,
        QuotaPeakNonPagedPoolUsage: usize,
        QuotaNonPagedPoolUsage: usize,
        PagefileUsage: usize,
        PeakPagefileUsage: usize,
        PrivateUsage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut core::ffi::c_void,
            ppsmem_counters: *mut ProcessMemoryCountersEx,
            cb: u32,
        ) -> i32;
    }

    let mut pmc = std::mem::MaybeUninit::<ProcessMemoryCountersEx>::zeroed();
    let cb = std::mem::size_of::<ProcessMemoryCountersEx>() as u32;
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle valid for the current process,
    // and `pmc` points to a valid writable `ProcessMemoryCountersEx` buffer of size `cb`.
    let ok = unsafe {
        (*pmc.as_mut_ptr()).cb = cb;
        K32GetProcessMemoryInfo(GetCurrentProcess(), pmc.as_mut_ptr(), cb)
    };
    if ok != 0 {
        // SAFETY: `K32GetProcessMemoryInfo` succeeded and initialized `pmc`.
        let info = unsafe { pmc.assume_init() };
        let bytes = if info.WorkingSetSize > 0 { info.WorkingSetSize } else { info.PrivateUsage };
        bytes as u64
    } else {
        0
    }
}

/// Lightweight on-demand reader of the current Rust process RSS in bytes (Linux).
#[cfg(target_os = "linux")]
pub fn current_process_ram_bytes() -> u64 {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:")
                && let Some(kb) = rest.split_whitespace().next().and_then(|v| v.parse::<u64>().ok())
            {
                return kb.saturating_mul(1024);
            }
        }
    }
    if let Ok(statm) = std::fs::read_to_string("/proc/self/statm")
        && let Some(pages) = statm.split_whitespace().nth(1).and_then(|v| v.parse::<u64>().ok())
    {
        return pages.saturating_mul(4096);
    }
    0
}

/// Fallback process RAM reader for platforms without a lightweight proc/PSAPI query.
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn current_process_ram_bytes() -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_range_parse_and_serde() {
        assert_eq!(StatsRange::parse("today"), StatsRange::Today);
        assert_eq!(StatsRange::parse("7d"), StatsRange::Days7);
        assert_eq!(StatsRange::parse("30d"), StatsRange::Days30);
        assert_eq!(StatsRange::parse("all"), StatsRange::All);
        assert_eq!(StatsRange::parse("  30D "), StatsRange::Days30);
        assert_eq!(StatsRange::parse("unknown"), StatsRange::Days7);

        assert_eq!(serde_json::to_string(&StatsRange::Today).unwrap(), "\"today\"");
        assert_eq!(serde_json::to_string(&StatsRange::Days7).unwrap(), "\"7d\"");
        assert_eq!(serde_json::to_string(&StatsRange::Days30).unwrap(), "\"30d\"");
        assert_eq!(serde_json::to_string(&StatsRange::All).unwrap(), "\"all\"");
        assert_eq!(serde_json::from_str::<StatsRange>("\"30d\"").unwrap(), StatsRange::Days30);
    }

    #[test]
    fn download_category_classification() {
        assert_eq!(categorize_filename("gunwale-setup.exe"), DownloadCategory::Installers);
        assert_eq!(categorize_filename("App.AppImage"), DownloadCategory::Installers);
        assert_eq!(categorize_filename("report.PDF"), DownloadCategory::Docs);
        assert_eq!(categorize_filename("notes.md"), DownloadCategory::Docs);
        assert_eq!(categorize_filename("photo.avif"), DownloadCategory::Images);
        assert_eq!(categorize_filename("backup.tar.zst"), DownloadCategory::Archives);
        assert_eq!(categorize_filename("clip.MKV"), DownloadCategory::Media);
        assert_eq!(categorize_filename("track.m4a"), DownloadCategory::Media);
        assert_eq!(categorize_filename("README"), DownloadCategory::Other);
        assert_eq!(categorize_filename("blob.bin"), DownloadCategory::Other);
        assert_eq!(DownloadCategory::Installers.as_str(), "installers");
        assert_eq!(DownloadCategory::Other.as_str(), "other");
    }

    #[test]
    fn date_and_hour_bucket_math() {
        // 1970-01-01 00:00:00 UTC -> bucket 0
        assert_eq!(day_key_from_unix(0), "1970-01-01");
        assert_eq!(hour_bucket_from_unix(0), 0);
        // 2024-02-29 14:30:00 UTC (leap day!) -> 1709217000
        assert_eq!(day_key_from_unix(1_709_217_000), "2024-02-29");
        assert_eq!(hour_bucket_from_unix(1_709_217_000), 2);
        // 2024-03-01 via offset +1
        assert_eq!(day_key_offset(1_709_217_000, 1), "2024-03-01");
        assert_eq!(day_key_offset(1_709_217_000, -1), "2024-02-28");
        // Hour buckets: 05:59 -> 0, 06:00 -> 1, 12:00 -> 2, 18:00 -> 3, 23:59 -> 3
        assert_eq!(hour_bucket_from_unix(5 * 3600 + 3599), 0);
        assert_eq!(hour_bucket_from_unix(6 * 3600), 1);
        assert_eq!(hour_bucket_from_unix(12 * 3600), 2);
        assert_eq!(hour_bucket_from_unix(18 * 3600), 3);
        assert_eq!(hour_bucket_from_unix(23 * 3600 + 3599), 3);
    }

    #[test]
    fn private_mode_recorder_is_strict_noop() {
        let mut rec = StatsRecorder::new(true);
        assert!(rec.is_private());
        rec.record_ad_blocked(Some("doubleclick.net"), false);
        rec.record_ad_blocked(Some("analytics.example.com"), true);
        rec.record_cosmetic_hidden(12);
        rec.record_params_stripped(4);
        rec.record_https_upgrade();
        rec.record_page_visit("https://example.com/path");
        rec.record_search("DuckDuckGo");
        rec.record_tab_opened(5);
        rec.record_tab_slept(80);
        rec.record_energy_saver_secs(60);
        rec.record_preload_hit();
        rec.record_download_completed("setup.exe", 10_000_000, 2_000_000, 3_000_000, true);

        assert!(!rec.is_dirty(), "private recorder must never become dirty");
        assert!(rec.take_delta().is_none(), "private recorder must never emit a delta");
    }

    #[test]
    fn recorder_accumulates_and_resets_on_take() {
        let mut rec = StatsRecorder::new(false);
        assert!(!rec.is_dirty());
        assert!(rec.take_delta().is_none());

        rec.record_ad_blocked(Some("https://www.doubleclick.net/ad.js"), false);
        rec.record_ad_blocked(Some("doubleclick.net"), true);
        rec.record_cosmetic_hidden(5);
        rec.record_params_stripped(2);
        rec.record_https_upgrade();
        rec.record_page_visit("https://www.Rust-Lang.org/learn");
        rec.record_page_visit("https://rust-lang.org/tools");
        rec.record_page_visit("gunwale://settings"); // ignored
        rec.record_search("Kagi");
        rec.record_tab_opened(4);
        rec.record_tab_opened(7);
        rec.record_tab_opened(3);
        rec.record_tab_slept(64);
        rec.record_energy_saver_secs(120);
        rec.record_preload_hit();
        rec.record_download_completed("archive.tar.gz", 4_000_000, 1_500_000, 2_200_000, true);

        assert!(rec.is_dirty());
        let delta = rec.take_delta().expect("delta must be present");
        assert!(!rec.is_dirty());
        assert!(rec.take_delta().is_none());

        assert_eq!(delta.ads_blocked, 1);
        assert_eq!(delta.trackers_blocked, 1);
        assert_eq!(delta.cosmetic_hidden, 5);
        assert_eq!(delta.params_stripped, 2);
        assert_eq!(delta.https_upgrades, 1);
        assert_eq!(delta.page_visits, 2);
        assert_eq!(delta.searches, 1);
        assert_eq!(delta.tabs_opened, 3);
        assert_eq!(delta.peak_tabs, 7);
        assert_eq!(delta.tabs_slept, 1);
        assert_eq!(delta.memory_saved_kb, 64 * 1024);
        assert_eq!(delta.energy_saver_secs, 120);
        assert_eq!(delta.preload_hits, 1);
        assert_eq!(delta.downloads_completed, 1);
        assert_eq!(delta.downloads_bytes, 4_000_000);
        assert_eq!(delta.downloads_accelerated, 1);
        assert_eq!(delta.download_speed_sum_bps, 1_500_000);
        assert_eq!(delta.download_speed_samples, 1);
        assert_eq!(delta.download_peak_speed_bps, 2_200_000);
        assert_eq!(delta.visited_domains, vec![("rust-lang.org".to_string(), 2)]);
        assert_eq!(delta.blocked_domains, vec![("doubleclick.net".to_string(), 2)]);
        assert_eq!(delta.search_engines, vec![("Kagi".to_string(), 1)]);
        assert_eq!(delta.download_categories, vec![("archives".to_string(), 1)]);
    }

    #[test]
    fn current_process_ram_bytes_succeeds() {
        let ram = current_process_ram_bytes();
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        assert!(ram > 0, "process RAM should be non-zero on Windows/Linux");
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        let _ = ram;
    }
}
