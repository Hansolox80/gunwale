//! The default browser of macOS. The system asks the person itself, and says when it was answered.

use std::cell::Cell;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use block2::RcBlock;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSBundle, NSError, NSString, NSURL};

use crate::default_browser::{Standing, Way};

/// Whether addresses of `scheme` open here. The system knows a program by the name of its bundle, wherever it is.
fn opens_here(scheme: &str) -> Option<bool> {
    let own = NSBundle::mainBundle().bundleIdentifier();
    let address = NSURL::URLWithString(&NSString::from_str(&format!("{scheme}://example.com/")))?;
    let Some(chosen) = NSWorkspace::sharedWorkspace().URLForApplicationToOpenURL(&address) else { return Some(false) };
    let chosen = NSBundle::bundleWithURL(&chosen).and_then(|bundle| bundle.bundleIdentifier());
    Some(own.is_some() && own == chosen)
}

/// The `.app` that this program runs from.
fn own_app() -> Option<PathBuf> {
    let path = PathBuf::from(NSBundle::mainBundle().bundlePath().to_string());
    path.extension().is_some_and(|ending| ending == "app").then_some(path)
}

/// Opened from the disk image, or from the hidden place where macOS runs a download that was never
/// moved: both are gone later, and links would open nothing.
fn will_be_gone(app: &Path) -> bool {
    let Ok(path) = CString::new(app.as_os_str().as_bytes()) else { return true };
    // SAFETY: zeros are a valid `statfs`, and the call only fills it.
    unsafe {
        let mut disk: libc::statfs = std::mem::zeroed();
        libc::statfs(path.as_ptr(), &mut disk) != 0 || disk.f_flags & libc::MNT_RDONLY as u32 != 0
    }
}

pub fn default_browser(done: impl FnOnce(Standing) + Send + 'static) {
    let links = opens_here("http").zip(opens_here("https")).map(|(plain, secure)| plain && secure);
    let way = if own_app().is_some_and(|app| !will_be_gone(&app)) { Way::Asks } else { Way::Installed };
    // The choice of the system is one for web pages: files go with it.
    done(Standing { links, files: None, way });
}

/// Asks for one kind after the other: most systems change `https` with `http` and ask only once.
pub fn make_default_browser(done: impl FnOnce(bool) + Send + 'static) {
    ask_for(&["http", "https"], Box::new(done));
}

fn ask_for(kinds: &'static [&'static str], done: Box<dyn FnOnce(bool) + Send>) {
    let Some((kind, rest)) = kinds.split_first() else { return done(true) };
    if opens_here(kind) == Some(true) {
        return ask_for(rest, done);
    }
    let Some(app) = own_app() else { return done(false) };
    let done = Cell::new(Some(done));
    let answered = RcBlock::new(move |error: *mut NSError| {
        let Some(done) = done.take() else { return };
        // SAFETY: null, or an error that lives through the call.
        match unsafe { error.as_ref() } {
            None => ask_for(rest, done),
            Some(error) => {
                // The person who keeps the other browser ends here too.
                tracing::info!("macOS did not change what opens {kind}: {}", error.localizedDescription());
                done(false);
            }
        }
    });
    NSWorkspace::sharedWorkspace().setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(
        &NSURL::fileURLWithPath(&NSString::from_str(&app.to_string_lossy())),
        &NSString::from_str(kind),
        Some(&answered),
    );
}
