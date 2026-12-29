//! The thread of the Time Machine. It starts with the first question and ends when nothing was asked
//! for a while, so a browser whose Time Machine rests keeps nothing of it in memory.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use rusqlite::ErrorCode;

use super::address::{self, Refusal};
use super::files::PageFiles;
use super::live::Keep;
use super::page::{Capture, Hash};
use super::store::{Commit, Kind, Saved, Snapshot, Store};

/// How long the file stays open after the last question.
const IDLE: Duration = Duration::from_secs(20);

type Work = Box<dyn FnOnce(&mut Library) + Send>;

/// Asks the thread. Every window has one of the same Time Machine.
#[derive(Clone)]
pub struct Handle {
    shared: Arc<Shared>,
}

struct Shared {
    path: PathBuf,
    worker: Mutex<Option<Worker>>,
}

struct Worker {
    tx: Sender<Work>,
    thread: JoinHandle<()>,
}

impl Handle {
    /// Nothing is opened or created yet.
    pub fn new(path: PathBuf) -> Self {
        Self { shared: Arc::new(Shared { path, worker: Mutex::new(None) }) }
    }

    pub fn run(&self, work: impl FnOnce(&mut Library) + Send + 'static) {
        let mut work: Work = Box::new(work);
        let mut worker = self.shared.lock();
        if let Some(open) = worker.as_ref() {
            match open.tx.send(work) {
                Ok(()) => return,
                Err(back) => work = back.0,
            }
        }
        let (tx, rx) = mpsc::channel::<Work>();
        let _ = tx.send(work);
        let shared = Arc::clone(&self.shared);
        let started = std::thread::Builder::new().name("time-machine".into()).spawn(move || shared.serve(&rx));
        match started {
            Ok(thread) => *worker = Some(Worker { tx, thread }),
            Err(e) => tracing::error!("the Time Machine can't start: {e}"),
        }
    }

    /// Wait until everything that was asked is done (at exit).
    pub fn finish(&self) {
        let worker = self.shared.lock().take();
        if let Some(Worker { tx, thread }) = worker {
            drop(tx);
            let _ = thread.join();
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Option<Worker>> {
        self.worker.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn serve(&self, rx: &Receiver<Work>) {
        crate::platform::give_way();
        let mut library = Library::new(&self.path);
        loop {
            match rx.recv_timeout(IDLE) {
                Ok(work) => work(&mut library),
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    // With the lock nobody can ask between the last look and the end.
                    let mut worker = self.lock();
                    match rx.try_recv() {
                        Ok(work) => {
                            drop(worker);
                            work(&mut library);
                        }
                        Err(_) => {
                            *worker = None;
                            return;
                        }
                    }
                }
            }
        }
    }
}

/// What a page that was read becomes.
pub enum Step {
    Refused(Refusal),
    /// It is as it was: this is its newest snapshot.
    Same(Box<Snapshot>),
    /// It is new or it changed. These files of it are needed, then [`Library::finish`].
    Wanted { ticket: u64, files: Vec<String> },
    Failed,
}

/// The page that a snapshot is made of, as the browser asked for it.
pub struct Request {
    /// The address of the tab, clean.
    pub url: String,
    pub kind: Kind,
    pub keep: Keep,
    pub never: Vec<String>,
}

struct Pending {
    capture: Capture,
    request: Request,
    content: Hash,
    files: HashMap<String, Vec<u8>>,
}

/// The file, and the snapshots that wait for their pictures.
pub struct Library {
    path: PathBuf,
    store: Option<Store>,
    pending: HashMap<u64, Pending>,
    tickets: u64,
}

impl Library {
    fn new(path: &Path) -> Self {
        Self { path: path.to_path_buf(), store: None, pending: HashMap::new(), tickets: 0 }
    }

    /// The open file. `None` when it can't be opened.
    pub fn store(&mut self) -> Option<&mut Store> {
        if self.store.is_none() {
            self.store = open(&self.path).map_err(|e| tracing::error!("no Time Machine: {e}")).ok();
        }
        self.store.as_mut()
    }

    /// Whether anything was ever saved: looking must not create the file.
    pub fn exists(&self) -> bool {
        self.store.is_some() || self.path.is_file()
    }

    /// An answer of the file, or `T::default()` with a line in the log.
    pub fn ask<T: Default>(&mut self, question: impl FnOnce(&mut Store) -> rusqlite::Result<T>) -> T {
        if !self.exists() {
            return T::default();
        }
        let answer = self.store().map(question);
        match answer {
            Some(Ok(answer)) => answer,
            Some(Err(e)) => {
                tracing::warn!("the Time Machine did not answer: {e}");
                T::default()
            }
            None => T::default(),
        }
    }

    /// Whether this page may be looked at again: not before `wait` seconds have passed.
    pub fn is_due(&mut self, url: &str, wait: i64, now: i64) -> bool {
        self.ask(|store| store.last_seen(url)).is_none_or(|seen| now - seen >= wait || seen > now)
    }

    /// The first half of a snapshot: what `capture.js` answered.
    pub fn consider(&mut self, answer: &str, request: Request, now: i64) -> Step {
        let Some(capture) = Capture::parse(answer) else { return Step::Failed };
        // The page can have moved on while it was asked.
        if address::clean(&capture.url) != request.url {
            return Step::Failed;
        }
        let refused = address::refusal(&capture.url, &request.never);
        if let Some(refusal) = refused.or((!capture.form.is_empty()).then_some(Refusal::Sensitive)) {
            return Step::Refused(refusal);
        }
        let content = capture.content();
        // The same page without its scripts isn't what was asked for.
        let enough = |same: &Snapshot| request.keep == Keep::Look || same.live;
        match self.ask(|store| store.unchanged(&request.url, &content, now)).filter(enough) {
            Some(same) => Step::Same(Box::new(same)),
            None => {
                self.tickets += 1;
                let files = capture.wanted();
                self.pending.insert(self.tickets, Pending { capture, request, content, files: HashMap::new() });
                Step::Wanted { ticket: self.tickets, files }
            }
        }
    }

    /// The files are there. Returns the fonts that their style sheets need.
    pub fn take_files(&mut self, ticket: u64, files: PageFiles, asked: &[String]) -> Vec<String> {
        let Some(pending) = self.pending.get_mut(&ticket) else { return Vec::new() };
        pending.files.extend(files.read(asked));
        let fonts = pending.capture.wanted_fonts(&pending.files);
        fonts.into_iter().filter(|url| !pending.files.contains_key(url)).collect()
    }

    /// The second half: write the snapshot with the files that came.
    pub fn finish(&mut self, ticket: u64, limit: i64, now: i64) -> Option<Saved> {
        let Pending { capture, request, content, files } = self.pending.remove(&ticket)?;
        let page = capture.build(&files);
        let live = if request.keep == Keep::Scripts { capture.live(&files) } else { Vec::new() };
        drop(files);
        let title: String = capture.title.split_whitespace().collect::<Vec<_>>().join(" ");
        let domain = address::domain_of(&request.url)?;
        let store = self.store()?;
        let commit = Commit {
            url: &request.url,
            domain: &domain,
            title: crate::tabs::cut(&title, crate::tabs::TITLE_LIMIT),
            kind: request.kind,
            now,
            content,
            width: capture.width.clamp(0.0, 20_000.0) as i64,
            page: &page,
            scripts: !live.is_empty(),
        };
        let mut saved = store.save(&commit).map_err(|e| tracing::warn!("no snapshot: {e}")).ok()?;
        let grew = matches!(saved, Saved::New(_));
        let (Saved::New(snapshot) | Saved::Same(snapshot)) = &mut saved;
        if !live.is_empty() {
            match store.keep_live(snapshot.id, &live) {
                Ok(with_scripts) => *snapshot = with_scripts,
                Err(e) => tracing::warn!("a page was saved without its scripts: {e}"),
            }
        }
        if grew
            && let Err(e) = store.keep_under(limit, Some(snapshot.id))
        {
            tracing::warn!("the Time Machine could not make room: {e}");
        }
        Some(saved)
    }

    pub fn abandon(&mut self, ticket: u64) {
        self.pending.remove(&ticket);
    }

    /// Delete everything, and the file with it. False when something stayed.
    pub fn erase(&mut self) -> bool {
        self.pending.clear();
        // Written over first: the space of a deleted file can be read for a long time.
        if self.exists()
            && let Some(store) = self.store()
            && let Err(e) = store.delete_since(i64::MIN)
        {
            tracing::warn!("could not empty the Time Machine: {e}");
        }
        self.store = None;
        let files = ["", "-wal", "-shm"].map(|ending| beside(&self.path, ending));
        for file in &files {
            if let Err(e) = std::fs::remove_file(file)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!("could not delete {}: {e}", file.display());
            }
        }
        let _ = std::fs::remove_file(crate::config::set_aside(&self.path));
        !files.iter().any(|file| file.exists())
    }
}

fn beside(path: &Path, ending: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(ending);
    name.into()
}

/// Open the file. One that is damaged is moved aside, or nothing could be saved ever again.
fn open(path: &Path) -> rusqlite::Result<Store> {
    let error = match Store::open(path) {
        Err(e) if matches!(e.sqlite_error_code(), Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)) => e,
        other => return other,
    };
    tracing::error!("{} is damaged ({error}) and was moved aside", path.display());
    if std::fs::rename(path, crate::config::set_aside(path)).is_err() {
        return Err(error);
    }
    for ending in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(beside(path, ending));
    }
    Store::open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn answer(url: &str, text: &str, form: &str) -> String {
        json!({ "kind": "page", "url": url, "base": url, "title": " A  page ", "width": 1200, "form": form, "body": [["p", {}], text, 0],
            "sheets": [{ "u": "https://a.example/x.css" }], "order": [0], "fonts": ["Inter"] })
        .to_string()
    }

    fn request(url: &str) -> Request {
        Request { url: address::clean(url), kind: Kind::Auto, keep: Keep::Look, never: vec!["bank.example".into()] }
    }

    #[test]
    fn a_page_goes_through_both_halves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data").join("timemachine.sqlite3");
        let mut library = Library::new(&path);
        let url = "https://a.example/x?token=1#part";
        assert!(library.is_due("https://a.example/x", 3600, 100));
        assert!(!path.exists(), "a question creates nothing");
        let Step::Wanted { ticket, files } = library.consider(&answer(url, "one", ""), request(url), 100) else { panic!() };
        assert_eq!(files, ["https://a.example/x.css"]);
        let sheet = r#"{"base64Encoded":false,"content":"@font-face{font-family:Inter;src:url(i.woff2)}"}"#.to_string();
        let fonts = library.take_files(ticket, PageFiles::Answers(vec![(files[0].clone(), sheet)]), &files);
        assert_eq!(fonts, ["https://a.example/i.woff2"]);
        let Some(Saved::New(saved)) = library.finish(ticket, 1 << 30, 100) else { panic!() };
        assert_eq!((saved.title.as_str(), saved.url.as_str(), saved.domain.as_str()), ("A page", "https://a.example/x", "a.example"));
        assert!(library.finish(ticket, 1 << 30, 100).is_none(), "once");
        assert!(!library.is_due("https://a.example/x", 3600, 200));
        assert!(library.is_due("https://a.example/x", 3600, 100 + 3600));
        assert!(library.is_due("https://a.example/x", 3600, 5), "the clock of the computer was set back");
        assert!(matches!(library.consider(&answer(url, "one", ""), request(url), 9000), Step::Same(s) if s.id == saved.id));
        assert!(matches!(library.consider(&answer(url, "two", ""), request(url), 9000), Step::Wanted { .. }));
    }

    #[test]
    fn scripts_make_a_snapshot_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let mut library = Library::new(&dir.path().join("t.sqlite3"));
        let url = "https://a.example/x";
        let read = |scripts: bool| {
            let mut page: serde_json::Value = serde_json::from_str(&answer(url, "one", "")).unwrap();
            if scripts {
                page["document"] = url.into();
                page["scripts"] = json!(["https://a.example/app.js"]);
            }
            page.to_string()
        };
        let scripts = || Request { keep: Keep::Scripts, ..request(url) };
        let Step::Wanted { ticket, .. } = library.consider(&read(false), request(url), 1) else { panic!() };
        let Some(Saved::New(first)) = library.finish(ticket, 1 << 30, 1) else { panic!() };
        assert!(!first.live);

        // The engine no longer has the page: nothing is lost, and nothing pretends to be there.
        let Step::Wanted { ticket, .. } = library.consider(&read(true), scripts(), 2) else { panic!("only a look is there") };
        assert!(matches!(library.finish(ticket, 1 << 30, 2), Some(Saved::Same(s)) if s.id == first.id && !s.live));

        let Step::Wanted { ticket, files } = library.consider(&read(true), scripts(), 3) else { panic!() };
        assert_eq!(files[..2], [url, "https://a.example/app.js"]);
        let sent = files[..2].iter().map(|u| (u.clone(), json!({ "base64Encoded": false, "content": "run()" }).to_string())).collect();
        library.take_files(ticket, PageFiles::Answers(sent), &files);
        let Some(Saved::New(live)) = library.finish(ticket, 1 << 30, 3) else { panic!() };
        assert!(live.live && live.id != first.id && live.taken_at == 3);
        assert!(matches!(library.consider(&read(true), scripts(), 4), Step::Same(s) if s.live));

        // Clearing what came after the first one takes the scripts too, and leaves the first one alone.
        library.ask(|store| store.delete_since(2));
        assert_eq!(library.ask(|store| store.of_page(url, 9)).1.iter().map(|s| (s.id, s.live)).collect::<Vec<_>>(), [(first.id, false)]);
        assert!(library.ask(|store| store.live_files(live.id)).is_empty());
    }

    #[test]
    fn what_is_never_saved() {
        let dir = tempfile::tempdir().unwrap();
        let mut library = Library::new(&dir.path().join("t.sqlite3"));
        for (url, form, why) in [
            ("https://bank.example/", "", Refusal::Never),
            ("https://a.example/x", "password", Refusal::Sensitive),
            ("https://a.example/x", "card", Refusal::Sensitive),
            ("https://a.example/login", "", Refusal::Sensitive),
        ] {
            assert!(matches!(library.consider(&answer(url, "x", form), request(url), 1), Step::Refused(r) if r == why), "{url}");
        }
        assert!(matches!(library.consider(&answer("https://a.example/other", "x", ""), request("https://a.example/x"), 1), Step::Failed));
        assert!(matches!(library.consider("{}", request("https://a.example/x"), 1), Step::Failed));
        assert!(library.pending.is_empty() && !library.exists());
    }

    #[test]
    fn erasing_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("timemachine.sqlite3");
        std::fs::write(&path, b"this is no database, but it is long enough to be taken for one by its name").unwrap();
        let mut library = Library::new(&path);
        assert!(library.store().is_some(), "a damaged file is moved aside");
        assert!(library.erase());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(library.erase(), "also when there is nothing");
    }

    #[test]
    fn everything_asked_is_done_before_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let handle = Handle::new(dir.path().join("t.sqlite3"));
        let (tx, rx) = mpsc::channel();
        for n in 0..5 {
            let tx = tx.clone();
            handle.run(move |_| {
                std::thread::sleep(Duration::from_millis(5));
                let _ = tx.send(n);
            });
        }
        handle.finish();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [0, 1, 2, 3, 4]);
        handle.run(move |_| {
            let _ = tx.send(9);
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(9), "and it starts again");
        handle.finish();
        handle.finish();
    }
}
