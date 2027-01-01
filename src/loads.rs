//! Which load of a tab is the current one, and which failures deserve an error page.
//!
//! Engines report the end of a load that something newer replaced (reload, back,
//! forward, another link) as a failure, often after the new load began. Showing
//! an error page then would destroy a page that is loading well. So every load
//! gets a number that only grows, and a failure counts only while its number is
//! the last one.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// The loads of one web view. Clones count together.
#[derive(Debug, Clone, Default)]
pub struct LoadSeq(Arc<AtomicU64>);

impl LoadSeq {
    /// A new load: all earlier ones are over.
    pub fn begin(&self) -> LoadId {
        LoadId { seq: self.clone(), number: self.0.fetch_add(1, Ordering::Relaxed) + 1, settled: true }
    }

    /// The last load asked for, which the engine has not started.
    fn unsettled(&self) -> LoadId {
        LoadId { seq: self.clone(), number: self.0.load(Ordering::Relaxed), settled: false }
    }
}

/// One load of a [`LoadSeq`].
#[derive(Debug, Clone)]
pub struct LoadId {
    seq: LoadSeq,
    number: u64,
    settled: bool,
}

impl LoadId {
    /// `false` when a newer load was asked for and may still start: look at
    /// [`is_current`](Self::is_current) a moment later.
    pub fn is_settled(&self) -> bool {
        self.settled
    }

    /// `false` once something newer began, or the view is gone.
    pub fn is_current(&self) -> bool {
        self.seq.0.load(Ordering::Relaxed) == self.number
    }
}

impl PartialEq for LoadId {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.seq.0, &other.seq.0) && self.number == other.number
    }
}

/// How the engine says that a load ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadEnd {
    Done,
    /// Stopped on purpose, by the user or by another load.
    Cancelled,
    /// The server wants a password. The engine loads the address again after the answer, whatever that is.
    SignIn,
    /// Either stopped on purpose or cut by the network: the engine uses one word for both.
    /// Only the second one brings up the engine's error page (see [`LoadTracker::error_page`]).
    Aborted,
    Failed,
}

/// Follows the main-frame loads of one web view by the engine's own ids.
#[derive(Debug, Default)]
pub struct LoadTracker {
    seq: LoadSeq,
    current: Option<Load>,
    /// The last load, when it failed and the browser was told.
    failed: Option<(String, LoadId)>,
}

#[derive(Debug)]
struct Load {
    engine_id: u64,
    url: String,
    id: LoadId,
    redirects: u32,
    error_page: bool,
}

impl LoadTracker {
    pub fn new(seq: LoadSeq) -> Self {
        Self { seq, current: None, failed: None }
    }

    /// The engine is about to load the address of its error page again although nobody asked:
    /// Chromium does that by itself 1 s after the page appears. Refuse it. As a newer load it
    /// would hide the failure, and when it fails too the engine says so without an error page.
    pub fn is_own_retry(&self, engine_id: u64, url: &str) -> bool {
        let shown = match &self.current {
            Some(l) => (l.error_page && l.engine_id != engine_id).then_some((&l.url, &l.id)),
            None => self.failed.as_ref().map(|(url, id)| (url, id)),
        };
        shown.is_some_and(|(failed, id)| failed == url && id.is_settled() && id.is_current())
    }

    /// A load started (its number), or was redirected (the engine keeps the id then).
    pub fn started(&mut self, engine_id: u64, url: &str) -> Option<LoadId> {
        match &mut self.current {
            Some(load) if load.engine_id == engine_id => {
                load.url = url.to_string();
                load.redirects += 1;
                None
            }
            current => {
                let id = self.seq.begin();
                self.failed = None;
                *current = Some(Load { engine_id, url: url.to_string(), id: id.clone(), redirects: 0, error_page: false });
                Some(id)
            }
        }
    }

    /// How often the load was redirected so far.
    pub fn redirects(&self, engine_id: u64) -> u32 {
        self.current.as_ref().filter(|l| l.engine_id == engine_id).map_or(0, |l| l.redirects)
    }

    /// The load still under way when the one of `engine_id` ended.
    pub fn next_after(&self, engine_id: u64) -> Option<LoadId> {
        self.current.as_ref().filter(|l| l.engine_id != engine_id).map(|l| l.id.clone())
    }

    /// The engine shows its own error page for this load.
    pub fn error_page(&mut self, engine_id: u64) {
        if let Some(load) = self.current.as_mut().filter(|l| l.engine_id == engine_id) {
            load.error_page = true;
        }
    }

    /// The engine's page for the last load is a warning that stays on screen. Its way on to the site
    /// loads the same address again, and that is no retry of the engine.
    pub fn warning_stays(&mut self) {
        self.failed = None;
    }

    /// The address and the number of a load that really failed, or `None` when there is nothing
    /// to tell the user: it worked, was stopped, or is not the current one any more.
    ///
    /// The browser may have asked for another load that the engine has not started. When the
    /// engine shows the error page of this one, the number is that of the load to come: it stays
    /// the last one if the engine ignored the request (see [`LoadId::is_settled`]).
    pub fn finished(&mut self, engine_id: u64, end: LoadEnd) -> Option<(String, LoadId)> {
        let load = self.current.take_if(|l| l.engine_id == engine_id)?;
        let failed = match end {
            LoadEnd::Done | LoadEnd::Cancelled | LoadEnd::SignIn => false,
            LoadEnd::Aborted => load.error_page,
            LoadEnd::Failed => true,
        };
        self.failed = if failed && load.error_page && !load.id.is_current() {
            Some((load.url, self.seq.unsettled()))
        } else {
            (failed && load.id.is_current()).then_some((load.url, load.id))
        };
        self.failed.clone()
    }
}

/// The code shown when the process of a page ended by itself in WebKitGTK. Only the engine's own word
/// for it makes it a matter of memory: a graphics driver that fails ends the process just the same.
pub fn webkitgtk_end_code(over_memory_limit: bool, answered: bool, plays_sound: bool) -> &'static str {
    match (over_memory_limit, answered) {
        (true, _) => "ERR_OUT_OF_MEMORY",
        (false, _) if !plays_sound => "ERR_NO_SOUND_PLUGINS",
        // WebKit also ends it when a site redirects to a file, and says no more than this: before
        // the first answer was shown that is by far the likely reason.
        (false, false) => "ERR_BLOCKED_BY_RESPONSE",
        (false, true) => "ERR_PAGE_CRASHED",
    }
}

/// The code shown for a load that failed in WKWebView, or `None` when the page did not fail: the load
/// was stopped or replaced, had nothing to show (204), or became a download or a media player.
pub fn wkwebview_error_code(domain: &str, code: isize) -> Option<&'static str> {
    Some(match (domain, code) {
        ("NSURLErrorDomain", -999) | ("WebKitErrorDomain", 102 | 204) => return None,
        ("NSURLErrorDomain", -1001) => "ERR_CONNECTION_TIMED_OUT",
        ("NSURLErrorDomain", -1003 | -1006) => "ERR_NAME_NOT_RESOLVED",
        ("NSURLErrorDomain", -1004) => "ERR_CONNECTION_REFUSED",
        ("NSURLErrorDomain", -1005) => "ERR_CONNECTION_RESET",
        ("NSURLErrorDomain", -1007) => "ERR_TOO_MANY_REDIRECTS",
        ("NSURLErrorDomain", -1009) => "ERR_INTERNET_DISCONNECTED",
        // Never sent: macOS lets the app open http only in a network of one's own (Info.plist).
        ("NSURLErrorDomain", -1022) => "ERR_HTTP_BLOCKED_BY_SYSTEM",
        ("NSURLErrorDomain", -1200) => "ERR_SSL_PROTOCOL_ERROR",
        ("NSURLErrorDomain", -1201 | -1204) => "ERR_CERT_DATE_INVALID",
        ("NSURLErrorDomain", -1202 | -1203) => "ERR_CERT_AUTHORITY_INVALID",
        ("NSURLErrorDomain", -1205 | -1206) => "ERR_BAD_SSL_CLIENT_AUTH_CERT",
        ("WebKitErrorDomain", 103) => "ERR_ADDRESS_INVALID",
        _ => "ERR_FAILED",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "https://example.com/";

    #[test]
    fn a_page_that_crashed_is_not_said_to_have_used_too_much_memory() {
        assert_eq!(webkitgtk_end_code(false, true, true), "ERR_PAGE_CRASHED");
        assert_eq!(webkitgtk_end_code(true, true, true), "ERR_OUT_OF_MEMORY");
        assert_eq!(webkitgtk_end_code(true, false, false), "ERR_OUT_OF_MEMORY");
        assert_eq!(webkitgtk_end_code(false, false, true), "ERR_BLOCKED_BY_RESPONSE");
        // Arch installs the engine without what plays sound, and any page with a video ends so.
        assert_eq!(webkitgtk_end_code(false, true, false), "ERR_NO_SOUND_PLUGINS");
    }

    #[test]
    fn a_real_failure_is_reported_once() {
        let mut t = LoadTracker::default();
        t.started(1, PAGE);
        let (url, id) = t.finished(1, LoadEnd::Failed).expect("the only load failed");
        assert_eq!(url, PAGE);
        assert!(id.is_current());
        assert!(t.finished(1, LoadEnd::Failed).is_none());
    }

    #[test]
    fn five_quick_reloads_show_no_error() {
        for end in [LoadEnd::Cancelled, LoadEnd::Aborted, LoadEnd::Failed] {
            // The old load ends after the new one began...
            let mut t = LoadTracker::default();
            t.started(1, PAGE);
            for id in 2..=6 {
                t.started(id, PAGE);
                assert!(t.finished(id - 1, end).is_none(), "{end:?}: load {} was replaced", id - 1);
            }
            assert!(t.finished(6, LoadEnd::Done).is_none());
        }
        for end in [LoadEnd::Cancelled, LoadEnd::Aborted] {
            // ...or before.
            let mut t = LoadTracker::default();
            for id in 1..=5 {
                t.started(id, PAGE);
                assert!(t.finished(id, end).is_none());
            }
        }
    }

    #[test]
    fn quick_back_and_forward_show_no_error() {
        let seq = LoadSeq::default();
        let mut t = LoadTracker::new(seq.clone());
        for (id, url) in (1..=20).zip([PAGE, "https://example.org/"].into_iter().cycle()) {
            t.started(id, url);
            // The browser goes back or forward: from now on the old load does not count,
            // although the engine has not started the new one yet.
            seq.begin();
            assert!(t.finished(id, LoadEnd::Failed).is_none());
        }
        // The last one fails for real.
        t.started(21, PAGE);
        assert!(t.finished(21, LoadEnd::Failed).is_some());
    }

    /// F5 while the first page of a tab loads: the engine may keep the load that it has.
    #[test]
    fn a_failure_counts_when_the_engine_ignored_the_reload() {
        let seq = LoadSeq::default();
        let mut t = LoadTracker::new(seq.clone());
        t.started(1, PAGE);
        seq.begin();
        t.error_page(1);
        let (url, id) = t.finished(1, LoadEnd::Aborted).expect("its error page is on screen");
        assert_eq!(url, PAGE);
        assert!(id.is_current() && !id.is_settled(), "the reload can still start");
        t.started(2, PAGE);
        assert!(!id.is_current(), "and now it did");
        t.error_page(2);
        assert!(t.finished(2, LoadEnd::Failed).unwrap().1.is_settled());
    }

    #[test]
    fn the_way_on_from_a_security_warning_is_not_refused() {
        let mut t = LoadTracker::default();
        t.started(1, PAGE);
        t.error_page(1);
        assert!(t.finished(1, LoadEnd::Aborted).is_some());
        assert!(t.is_own_retry(2, PAGE));
        t.warning_stays();
        assert!(!t.is_own_retry(2, PAGE), "the person chose to go on");
    }

    /// Chromium loads a page that failed again by itself, on a slow computer even before it says
    /// that the load failed.
    #[test]
    fn a_retry_of_the_engine_does_not_hide_the_failure() {
        let seq = LoadSeq::default();
        let mut t = LoadTracker::new(seq.clone());
        assert!(!t.is_own_retry(1, PAGE));
        t.started(1, PAGE);
        assert!(!t.is_own_retry(2, PAGE), "the page itself reloads while it loads");
        t.error_page(1);
        assert!(!t.is_own_retry(1, PAGE), "redirected");
        assert!(!t.is_own_retry(2, "https://example.org/"));
        assert!(t.is_own_retry(2, PAGE), "before the end is told");
        let (_, id) = t.finished(1, LoadEnd::Failed).expect("nothing newer began");
        assert!(t.is_own_retry(2, PAGE), "while the report waits in the queue");
        assert!(id.is_current());
        // F5 is a load like any other, also when the engine starts it late.
        seq.begin();
        assert!(!t.is_own_retry(3, PAGE));
        t.started(3, PAGE);
        seq.begin();
        t.error_page(3);
        assert!(!t.is_own_retry(4, PAGE));
        assert!(!t.finished(3, LoadEnd::Failed).unwrap().1.is_settled());
        assert!(!t.is_own_retry(4, PAGE));
        // A page that worked can load itself again.
        t.started(4, PAGE);
        t.finished(4, LoadEnd::Done);
        assert!(!t.is_own_retry(5, PAGE));
    }

    /// The engine shows an empty page of its own under the question and loads the address again after it.
    /// Refused as a retry of its own, the right password brought no page.
    #[test]
    fn the_load_after_a_password_is_not_refused() {
        let mut t = LoadTracker::default();
        t.started(1, PAGE);
        t.error_page(1);
        assert!(t.finished(1, LoadEnd::SignIn).is_none(), "nothing failed yet");
        assert!(!t.is_own_retry(2, PAGE));
        t.started(2, PAGE);
        t.error_page(2);
        assert!(t.finished(2, LoadEnd::Failed).is_some(), "refused, and the server has nothing to show");
    }

    #[test]
    fn only_a_new_load_is_told() {
        let mut t = LoadTracker::default();
        let first = t.started(1, PAGE).expect("new");
        assert!(t.started(1, PAGE).is_none(), "redirected");
        assert!(first.is_current());
        assert!(t.next_after(1).is_none());
        // The page that was left ends after the next one started.
        let second = t.started(2, PAGE);
        assert_eq!(t.next_after(1), second);
        assert!(t.finished(1, LoadEnd::Cancelled).is_none());
        t.finished(2, LoadEnd::Done);
        assert!(t.next_after(1).is_none());
    }

    /// The report waits in the event queue while the user already asks for another page.
    #[test]
    fn a_report_grows_old_in_the_queue() {
        let seq = LoadSeq::default();
        let mut t = LoadTracker::new(seq.clone());
        t.started(1, PAGE);
        let (_, id) = t.finished(1, LoadEnd::Failed).unwrap();
        assert!(id.is_current());
        seq.begin();
        assert!(!id.is_current());
    }

    #[test]
    fn an_abort_is_a_failure_only_with_the_error_page_of_the_engine() {
        let mut t = LoadTracker::default();
        t.started(1, PAGE);
        t.error_page(1);
        assert!(t.finished(1, LoadEnd::Aborted).is_some());
        // The error page of another load says nothing about this one.
        t.started(2, PAGE);
        t.error_page(1);
        assert!(t.finished(2, LoadEnd::Aborted).is_none());
    }

    #[test]
    fn redirects_keep_the_load_and_change_the_address() {
        let mut t = LoadTracker::default();
        t.started(7, "http://example.com/");
        assert_eq!(t.redirects(7), 0);
        t.started(7, PAGE);
        assert_eq!((t.redirects(7), t.redirects(8)), (1, 0));
        assert_eq!(t.finished(7, LoadEnd::Failed).unwrap().0, PAGE);
        assert!(t.finished(8, LoadEnd::Failed).is_none(), "a load nobody started");
    }

    #[test]
    fn wkwebview_errors_become_the_codes_of_the_error_page() {
        let url = |code| wkwebview_error_code("NSURLErrorDomain", code);
        assert_eq!(url(-1004), Some("ERR_CONNECTION_REFUSED"));
        assert_eq!(url(-1005), Some("ERR_CONNECTION_RESET"));
        assert_eq!(url(-1001), Some("ERR_CONNECTION_TIMED_OUT"));
        assert_eq!(url(-1003), Some("ERR_NAME_NOT_RESOLVED"));
        assert_eq!(url(-1006), Some("ERR_NAME_NOT_RESOLVED"));
        assert_eq!(url(-1007), Some("ERR_TOO_MANY_REDIRECTS"));
        assert_eq!(url(-1009), Some("ERR_INTERNET_DISCONNECTED"));
        assert_eq!(url(-1022), Some("ERR_HTTP_BLOCKED_BY_SYSTEM"), "the server was never asked");
        assert_eq!(url(-1201), Some("ERR_CERT_DATE_INVALID"));
        assert_eq!(url(-1200), Some("ERR_SSL_PROTOCOL_ERROR"), "also a server without TLS");
        assert_eq!([-1202, -1203].map(url), [Some("ERR_CERT_AUTHORITY_INVALID"); 2]);
        assert_eq!([-1205, -1206].map(url), [Some("ERR_BAD_SSL_CLIENT_AUTH_CERT"); 2]);
        assert_eq!(url(-1), Some("ERR_FAILED"));
        let webkit = |code| wkwebview_error_code("WebKitErrorDomain", code);
        assert_eq!(webkit(103), Some("ERR_ADDRESS_INVALID"), "a port or an address that WebKit refuses");
        assert_eq!(webkit(101), Some("ERR_FAILED"));
        assert_eq!(wkwebview_error_code("SomeOtherDomain", -999), Some("ERR_FAILED"));
    }

    #[test]
    fn a_page_that_was_left_did_not_fail_in_wkwebview() {
        assert_eq!(wkwebview_error_code("NSURLErrorDomain", -999), None, "stopped, reloaded or replaced");
        assert_eq!(wkwebview_error_code("WebKitErrorDomain", 102), None, "a download, or nothing to show");
        assert_eq!(wkwebview_error_code("WebKitErrorDomain", 204), None, "a media player took it");
    }
}
