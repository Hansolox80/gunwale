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
        LoadId { seq: self.clone(), number: self.0.fetch_add(1, Ordering::Relaxed) + 1 }
    }
}

/// One load of a [`LoadSeq`].
#[derive(Debug, Clone)]
pub struct LoadId {
    seq: LoadSeq,
    number: u64,
}

impl LoadId {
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
}

#[derive(Debug)]
struct Load {
    engine_id: u64,
    url: String,
    id: LoadId,
    error_page: bool,
}

impl LoadTracker {
    pub fn new(seq: LoadSeq) -> Self {
        Self { seq, current: None }
    }

    /// A load started, or was redirected (the engine keeps the id then).
    pub fn started(&mut self, engine_id: u64, url: &str) {
        match &mut self.current {
            Some(load) if load.engine_id == engine_id => load.url = url.to_string(),
            current => {
                *current =
                    Some(Load { engine_id, url: url.to_string(), id: self.seq.begin(), error_page: false });
            }
        }
    }

    /// The engine shows its own error page for this load.
    pub fn error_page(&mut self, engine_id: u64) {
        if let Some(load) = self.current.as_mut().filter(|l| l.engine_id == engine_id) {
            load.error_page = true;
        }
    }

    /// The address and the number of a load that really failed, or `None` when there is nothing
    /// to tell the user: it worked, was stopped, or is not the current one any more.
    pub fn finished(&mut self, engine_id: u64, end: LoadEnd) -> Option<(String, LoadId)> {
        let load = self.current.take_if(|l| l.engine_id == engine_id)?;
        let failed = match end {
            LoadEnd::Done | LoadEnd::Cancelled => false,
            LoadEnd::Aborted => load.error_page,
            LoadEnd::Failed => true,
        };
        (failed && load.id.is_current()).then_some((load.url, load.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "https://example.com/";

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
        t.started(7, PAGE);
        assert_eq!(t.finished(7, LoadEnd::Failed).unwrap().0, PAGE);
        assert!(t.finished(8, LoadEnd::Failed).is_none(), "a load nobody started");
    }
}
