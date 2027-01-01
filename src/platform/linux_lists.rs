//! Prepares the lists of the blocker for WebKit in a process of its own, which ends with that.
//!
//! WebKit does it in the process that asks. It reads the whole list on the thread of the window, so that
//! nothing moves for 0.3 s in the middle of the first page, and works for some 4 s with memory that the
//! browser then keeps. It happens at the first website of a profile, and when a list is new.

use std::ffi::{CString, OsString, c_char};
use std::io::{Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use gtk::{gio, glib};
use webkit2gtk::ffi as wk;

const OPTION: &str = "--prepare-lists";
/// Of WebKit's kind, so that it is ended, and counted, with the processes of the engine.
pub(super) const NAME: &str = "WebKitLists";
/// Nobody writes one for so long.
const UNFINISHED: Duration = Duration::from_secs(300);
const NAME_IN_THE_SYSTEM: &std::ffi::CStr = c"WebKitLists";

/// Runs `make` for the lists of this name, unless it has just made them. A window that opens meanwhile, a
/// private one too, needs the same ones and waits for them: two processes for one folder took 100 to 190 MB
/// each, the second ended without its lists, and then the browser made them a third time by itself.
pub fn once(name: &str, make: impl FnOnce() -> bool) -> bool {
    static LAST: Mutex<Option<String>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if last.as_deref() == Some(name) {
        return true;
    }
    *last = make().then(|| name.to_owned());
    last.is_some()
}

/// `lists`: their names and texts, in the order in which they are written. Waits until all of them are in
/// `folder`, or one is not.
pub fn prepare(folder: &Path, mut lists: impl Iterator<Item = (String, String)>) -> std::io::Result<bool> {
    // This very program, also when its file was replaced by an update.
    let mut command = Command::new("/proc/self/exe");
    let mut child = command.arg(OPTION).arg(folder).stdin(Stdio::piped()).stdout(Stdio::null()).spawn()?;
    let written = child.stdin.take().map_or(Ok(()), |mut to| {
        lists.try_for_each(|(name, text)| {
            [name, text].iter().try_for_each(|part| {
                to.write_all(&(part.len() as u64).to_le_bytes())?;
                to.write_all(part.as_bytes())
            })
        })
    });
    Ok(child.wait()?.success() && written.is_ok())
}

/// Whether this process was started by [`prepare`]. Then its work is done, and it has to end with this code.
pub fn run(mut args: impl Iterator<Item = OsString>) -> Option<i32> {
    if args.next()? != OPTION {
        return None;
    }
    let folder = CString::new(args.next()?.into_vec()).ok()?;
    // SAFETY: plain system calls. It ends with the browser, and pages come first.
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
        libc::prctl(libc::PR_SET_NAME, NAME_IN_THE_SYSTEM.as_ptr());
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
    forget_unfinished(Path::new(std::ffi::OsStr::from_bytes(folder.as_bytes())));
    // SAFETY: a new object, which this process keeps until it ends.
    let store = unsafe { wk::webkit_user_content_filter_store_new(folder.as_ptr()) };
    let mut from = std::io::stdin().lock();
    while let Some(name) = part(&mut from) {
        let (Ok(name), Some(text)) = (CString::new(name), part(&mut from)) else { return Some(1) };
        if store.is_null() || !save(store, &name, text) {
            return Some(1);
        }
    }
    Some(0)
}

/// WebKit writes a list under a name with six letters of chance first. One that was ended meanwhile, with the
/// browser, left 25 MB there for good.
fn forget_unfinished(folder: &Path) {
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let old = file.metadata().and_then(|about| about.modified()).is_ok_and(|at| at.elapsed().is_ok_and(|age| age > UNFINISHED));
        if old && file.file_name().to_str().is_some_and(is_unfinished) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

fn is_unfinished(name: &str) -> bool {
    name.strip_prefix("ContentRuleList-").is_some_and(|rest| rest.len() == 6 && rest.bytes().all(|b| b.is_ascii_alphanumeric()))
}

fn part(from: &mut impl Read) -> Option<Vec<u8>> {
    let mut length = [0; 8];
    from.read_exact(&mut length).ok()?;
    let length = u64::from_le_bytes(length);
    let mut text = Vec::new();
    (from.take(length).read_to_end(&mut text).ok()? as u64 == length).then_some(text)
}

fn save(store: *mut wk::WebKitUserContentFilterStore, name: &CString, text: Vec<u8>) -> bool {
    unsafe extern "C" fn done(
        store: *mut glib::gobject_ffi::GObject,
        result: *mut gio::ffi::GAsyncResult,
        answer: glib::ffi::gpointer,
    ) {
        // SAFETY: the store calls it once, with a result of its own. `answer` waits in `save`.
        unsafe {
            let filter = wk::webkit_user_content_filter_store_save_finish(store.cast(), result, std::ptr::null_mut());
            *answer.cast::<Option<bool>>() = Some(!filter.is_null());
        }
    }
    use glib::translate::ToGlibPtr;
    let (bytes, mut answer) = (glib::Bytes::from_owned(text), None::<bool>);
    let answer_at = &raw mut answer;
    // SAFETY: the name and the place of the answer stay until `done` ran; WebKit takes its own reference
    // of the text.
    unsafe {
        let name: *const c_char = name.as_ptr();
        let bytes: *mut glib::ffi::GBytes = bytes.to_glib_none().0;
        wk::webkit_user_content_filter_store_save(store, name, bytes, std::ptr::null_mut(), Some(done), answer_at.cast());
    }
    drop(bytes);
    loop {
        // SAFETY: only `done` writes it, on this thread.
        if let Some(saved) = unsafe { answer_at.read() } {
            return saved;
        }
        glib::MainContext::default().iteration(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_its_own_option_makes_it_work() {
        let args = |list: &[&str]| run(list.iter().map(OsString::from).collect::<Vec<_>>().into_iter());
        assert_eq!(args(&[]), None);
        assert_eq!(args(&["https://a.example/", OPTION]), None);
        assert_eq!(args(&[OPTION]), None);
    }

    #[test]
    fn windows_that_open_together_make_the_lists_once() {
        let made = std::sync::atomic::AtomicUsize::new(0);
        let make = |well: bool| {
            made.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(50));
            well
        };
        std::thread::scope(|all| {
            for window in [(); 3].map(|()| all.spawn(|| once("a-0", || make(true)))) {
                assert!(window.join().unwrap());
            }
        });
        assert_eq!(made.load(std::sync::atomic::Ordering::Relaxed), 1);
        // Other lists are made, and what failed is tried again.
        assert!(!once("b-0", || make(false)) && !once("b-0", || make(false)) && once("a-0", || make(true)));
        assert_eq!(made.load(std::sync::atomic::Ordering::Relaxed), 4);
    }

    #[test]
    fn only_what_was_never_finished_goes() {
        assert!(is_unfinished("ContentRuleList-Z5LlNc"));
        for name in ["ContentRuleList-mb-34462138208d134d-0", "adblock-standard.txt", "ContentRuleList-mb-1-0", "ContentRuleList-"] {
            assert!(!is_unfinished(name), "{name}");
        }
    }

    #[test]
    fn a_text_that_is_cut_is_no_text() {
        let whole = [3u64.to_le_bytes().as_slice(), b"abcrest"].concat();
        assert_eq!(part(&mut whole.as_slice()).as_deref(), Some(b"abc".as_slice()));
        assert_eq!(part(&mut &whole[..10]), None);
        assert_eq!(part(&mut &whole[..5]), None);
    }
}
