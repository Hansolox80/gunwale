//! The end of the engine's processes. They close in steps that need the GTK loop of this process,
//! and WebKit's network process writes into its folder until then, even after it was removed.

use std::fs;
use std::time::Duration;

use gtk::glib;

/// They end within 150 ms, but not a page in an endless loop, and a service worker takes 10 s.
const PAGES_END_WITHIN: Duration = Duration::from_millis(600);
/// The network process ends once no page is left, unless it downloads something. It writes the cookies
/// and what sites keep, so it gets more time.
const ALL_END_WITHIN: Duration = Duration::from_secs(2);

/// Run the GTK loop for a moment and say whether every engine process has ended, or `None` when
/// the system can't tell. Those that take too long are killed; `waited` is the time since the
/// last window closed.
pub fn engine_ended(waited: Duration) -> Option<bool> {
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    const SIGKILL: i32 = 9;

    let events = glib::MainContext::default();
    // No more than that: an event can bring the next one.
    for _ in 0..1_000 {
        if !events.iteration(false) {
            break;
        }
    }
    let left = engine_processes()?;
    for (pid, name) in &left {
        // The lists are prepared again at the next start.
        if name == super::linux_lists::NAME || waited >= ALL_END_WITHIN || waited >= PAGES_END_WITHIN && name.starts_with("WebKitWeb") {
            // SAFETY: a system call on plain numbers. The process was our child a moment ago, and
            // its number is not used again before GLib has collected it.
            unsafe { kill(*pid, SIGKILL) };
        }
    }
    Some(left.is_empty())
}

/// The engine's processes among our children. (With WebKit's sandbox, which is off, they would be
/// children of `bwrap`.) `/proc/<pid>/task/<tid>/children` can miss one while another ends.
fn engine_processes() -> Option<Vec<(i32, String)>> {
    let us = std::process::id() as i32;
    let (mut found, mut sees_us) = (Vec::new(), false);
    for entry in fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse().ok()) else { continue };
        sees_us |= pid == us;
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else { continue };
        if let Some((name, parent)) = name_and_parent(&stat)
            && parent == us
            && name.starts_with("WebKit")
        {
            found.push((pid, name.to_string()));
        }
    }
    sees_us.then_some(found)
}

/// From `/proc/<pid>/stat`: `7 (name) S 1 ...`. The name can have brackets and spaces of its own.
pub(super) fn name_and_parent(stat: &str) -> Option<(&str, i32)> {
    let (start, end) = stat.rsplit_once(')')?;
    let (_, name) = start.split_once('(')?;
    Some((name, end.split_whitespace().nth(1)?.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_is_found_among_the_processes() {
        assert_eq!(name_and_parent("71 (WebKitNetworkPr) S 42 71 42 0 -1"), Some(("WebKitNetworkPr", 42)));
        assert_eq!(name_and_parent("72 (a) S 1 (WebKit) R 42 0"), Some(("a) S 1 (WebKit", 42)));
        assert_eq!(name_and_parent("73 (WebKitWebProces) Z"), None);
        assert_eq!(name_and_parent(""), None);
        assert_eq!(engine_processes(), Some(Vec::new()), "a test starts no engine");
    }
}
