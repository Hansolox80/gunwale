//! The system's file dialogs, for `<input type="file">` in pages and for the browser itself.
//!
//! WebKit has a dialog for pages, but it can't choose a folder and never offers "All files". And
//! when GTK leaves the dialog to a desktop portal that has none, nobody hears about it: the input
//! stays dead, and [`pick`] would wait forever.

use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib};
use webkit2gtk::{FileChooserRequest, FileChooserRequestExt, LoadEvent, UserMessageExt, WebViewExt};
use wry::{WebView, WebViewExtUnix};

/// The portal answers at once, but may have to start first. After this long GTK's dialog takes over.
const PORTAL_WAIT_MS: i32 = 2000;

/// The rule of GTK for leaving a dialog to the desktop portal (`gtk_should_use_portal`).
fn wants_portal(runtime_dir: &Path, variable: Option<&OsStr>) -> bool {
    runtime_dir.join("flatpak-info").exists() || variable.is_some_and(|v| v.as_encoded_bytes().starts_with(b"1"))
}

fn portal_wanted() -> bool {
    wants_portal(&glib::user_runtime_dir(), std::env::var_os("GTK_USE_PORTAL").as_deref())
}

/// Whether the portal can choose files. Many can't: the part of the desktop that does it is optional.
fn portal_answers() -> bool {
    let question = ("org.freedesktop.portal.FileChooser", "version").to_variant();
    let answer = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).and_then(|bus| {
        bus.call_sync(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&question),
            None,
            gio::DBusCallFlags::NONE,
            PORTAL_WAIT_MS,
            gio::Cancellable::NONE,
        )
    });
    answer.inspect_err(|e| tracing::debug!("the desktop portal can't choose files: {e}")).is_ok()
}

/// Leaves the screen when it is dropped.
enum Dialog {
    /// Of GTK or, through it, of the portal.
    Native(gtk::FileChooserNative),
    /// Of GTK, whatever the user prefers.
    Gtk(gtk::FileChooserDialog),
}

impl Dialog {
    /// GTK names the buttons, in the language of the system.
    fn new(title: Option<&str>, parent: Option<&gtk::Window>, action: gtk::FileChooserAction) -> Self {
        if !portal_wanted() || portal_answers() {
            let dialog = gtk::FileChooserNative::new(title, parent, action, None, None);
            dialog.set_modal(true);
            return Self::Native(dialog);
        }
        let accept = if action == gtk::FileChooserAction::Save { "_Save" } else { "_Open" };
        let [cancel, accept] = ["_Cancel", accept].map(|label| glib::dgettext(Some("gtk30"), label));
        let buttons = [(cancel.as_str(), gtk::ResponseType::Cancel), (accept.as_str(), gtk::ResponseType::Accept)];
        let dialog = gtk::FileChooserDialog::with_buttons(title, parent, action, &buttons);
        dialog.set_default_response(gtk::ResponseType::Accept);
        dialog.set_modal(true);
        Self::Gtk(dialog)
    }

    fn chooser(&self) -> &gtk::FileChooser {
        match self {
            Self::Native(dialog) => dialog.upcast_ref(),
            Self::Gtk(dialog) => dialog.upcast_ref(),
        }
    }

    fn show(&self, answered: impl Fn(gtk::ResponseType) + 'static) {
        match self {
            Self::Native(dialog) => {
                dialog.connect_response(move |_, response| answered(response));
                dialog.show();
            }
            Self::Gtk(dialog) => {
                dialog.connect_response(move |_, response| answered(response));
                dialog.show();
            }
        }
    }

    fn run(&self) -> gtk::ResponseType {
        match self {
            Self::Native(dialog) => dialog.run(),
            Self::Gtk(dialog) => dialog.run(),
        }
    }
}

impl Drop for Dialog {
    fn drop(&mut self) {
        match self {
            Self::Native(dialog) => dialog.destroy(),
            // SAFETY: nobody else has the dialog.
            Self::Gtk(dialog) => unsafe { dialog.destroy() },
        }
    }
}

/// Ask for a folder, or where to save a file, and wait for the answer.
pub(super) fn pick(
    parent: Option<&gtk::Window>,
    action: gtk::FileChooserAction,
    dir: Option<&Path>,
    suggested_name: &str,
) -> Option<PathBuf> {
    let dialog = Dialog::new(None, parent, action);
    let chooser = dialog.chooser();
    chooser.set_do_overwrite_confirmation(true);
    if let Some(dir) = dir.filter(|p| p.exists()) {
        chooser.set_current_folder(dir);
    }
    if !suggested_name.is_empty() {
        chooser.set_current_name(suggested_name);
    }
    if dialog.run() == gtk::ResponseType::Accept { chooser.filename() } else { None }
}

/// A page waits for files. It always gets an answer, or its file inputs stay dead: the files, or
/// "cancelled" when there are none by the time this is dropped.
struct Pending {
    request: FileChooserRequest,
    dialog: Dialog,
    files: Vec<String>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.files.is_empty() {
            self.request.cancel();
        } else {
            self.request.select_files(&self.files.iter().map(String::as_str).collect::<Vec<_>>());
        }
    }
}

/// WebKit takes the paths for addresses: "a%20b.txt" would become "a b.txt", another file.
fn as_webkit_reads(path: &str) -> String {
    path.replace('%', "%25")
}

/// The one question a view can have open. WebKit doesn't send another before the answer.
type Slot = Rc<RefCell<Option<Pending>>>;

/// Give the file inputs of a view a dialog of the system. `text`: interface text by locale key.
pub fn attach_file_inputs(view: &WebView, text: Rc<dyn Fn(&str) -> String>) {
    attach(&view.webview(), text);
}

pub(super) fn attach(view: &webkit2gtk::WebView, text: Rc<dyn Fn(&str) -> String>) {
    let slot = Slot::default();
    let wants_folder = Rc::new(Cell::new(false));

    // From `linux_extension.c`, before the click it is about opens the chooser.
    let clicked = Rc::clone(&wants_folder);
    view.connect_user_message_received(move |_, message| {
        let folder = message.name().is_some_and(|name| name == "folder-input");
        if folder {
            clicked.set(message.parameters().and_then(|p| p.get()).unwrap_or(false));
        }
        folder
    });

    let asked = Rc::clone(&slot);
    view.connect_run_file_chooser(move |view, request| {
        let dialog = page_dialog(view, request, wants_folder.take(), &*text);
        let answered = Rc::downgrade(&asked);
        dialog.show(move |response| {
            let Some(mut pending) = answered.upgrade().and_then(|slot| slot.take()) else { return };
            if response == gtk::ResponseType::Accept {
                let files = pending.dialog.chooser().filenames();
                let files = files.into_iter().filter_map(|f| f.into_os_string().into_string().ok());
                pending.files = files.map(|f| as_webkit_reads(&f)).collect();
            }
        });
        asked.replace(Some(Pending { request: request.clone(), dialog, files: Vec::new() }));
        true
    });

    // Without the page that asked, the dialog has no use. When the view goes, the slot does too.
    let crashed = Rc::clone(&slot);
    view.connect_web_process_terminated(move |_, _| drop(crashed.take()));
    view.connect_load_changed(move |_, event| {
        if event == LoadEvent::Committed {
            drop(slot.take());
        }
    });
}

fn page_dialog(
    view: &webkit2gtk::WebView,
    request: &FileChooserRequest,
    folder: bool,
    text: &dyn Fn(&str) -> String,
) -> Dialog {
    let parent = view.toplevel().and_then(|w| w.downcast::<gtk::Window>().ok());
    let several = request.selects_multiple();
    if folder {
        let title = text("fileChooser.folder");
        let dialog = Dialog::new(Some(&title), parent.as_ref(), gtk::FileChooserAction::SelectFolder);
        dialog.chooser().set_select_multiple(several);
        return dialog;
    }
    // The title of WebKit's own dialog, in the language of the system like the buttons.
    let title = glib::dgettext(Some("WebKitGTK-4.1"), if several { "Select Files" } else { "Select File" });
    let dialog = Dialog::new(Some(&title), parent.as_ref(), gtk::FileChooserAction::Open);
    let chooser = dialog.chooser();
    chooser.set_select_multiple(several);
    // WebKit only passes on the types in `accept`, not the endings (".txt"): never the only choice.
    if let Some(accepted) = request.mime_types_filter() {
        accepted.set_name(Some(&text("fileChooser.accepted")));
        let all = gtk::FileFilter::new();
        all.set_name(Some(&text("fileChooser.all")));
        all.add_pattern("*");
        chooser.add_filter(accepted.clone());
        chooser.add_filter(all);
        chooser.set_filter(&accepted);
    }
    if let Some(file) = request.selected_files().first() {
        chooser.set_filename(file);
    }
    dialog
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_portal_is_used_when_gtk_uses_it() {
        let dir = tempfile::tempdir().unwrap();
        let wants = |variable: Option<&str>| wants_portal(dir.path(), variable.map(OsStr::new));
        assert_eq!([None, Some(""), Some("0"), Some("1")].map(wants), [false, false, false, true]);
        std::fs::write(dir.path().join("flatpak-info"), "").unwrap();
        assert!(wants(None), "inside a sandbox");
    }

    #[test]
    fn a_path_survives_the_decoding_of_webkit() {
        for path in ["/tmp/a%20b.txt", "/tmp/100% ação.txt", "/tmp/%2525"] {
            let given = as_webkit_reads(path);
            assert_eq!(percent_encoding::percent_decode_str(&given).decode_utf8().unwrap(), path);
        }
    }
}
