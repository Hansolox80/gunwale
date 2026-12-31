//! What a page asks the person through WebKitGTK. A page in a tab is answered in our own panel. A window that
//! a site opened has no panel: its questions are boxes of the desktop.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gtk::prelude::*;
use gtk::glib;
use gtk::glib::translate::ToGlibPtrMut;
use webkit2gtk::{
    AuthenticationRequest, AuthenticationRequestExt, AuthenticationScheme, Credential, CredentialPersistence, LoadEvent,
    PermissionRequest, PermissionRequestExt, ScriptDialogType, UserMediaPermissionRequestExt, WebViewExt, ffi as wk,
};

use super::linux::{keys_pressed, modifier_released};
use super::{TabHooks, TabSignal};
use crate::dialogs::{Dialog, DialogGuard, MESSAGE_LIMIT};
use crate::prompts::{self, Ask, Question, Right, who_asks};
use crate::tabs::cut;

/// None: the engine decides. The pointer lock of games works, the others are refused.
fn rights_of(request: &PermissionRequest) -> Option<Vec<Right>> {
    if request.is::<webkit2gtk::GeolocationPermissionRequest>() {
        return Some(vec![Right::Location]);
    }
    if request.is::<webkit2gtk::NotificationPermissionRequest>() {
        return Some(vec![Right::Notifications]);
    }
    // Newer than our bindings.
    if request.type_().name() == "WebKitClipboardPermissionRequest" {
        return Some(vec![Right::Clipboard]);
    }
    let media = request.downcast_ref::<webkit2gtk::UserMediaPermissionRequest>()?;
    let camera = media.is_for_video_device().then_some(Right::Camera);
    let rights: Vec<_> = camera.into_iter().chain(media.is_for_audio_device().then_some(Right::Microphone)).collect();
    (!rights.is_empty()).then_some(rights)
}

fn answer_permission(request: &PermissionRequest, allow: bool) {
    if allow {
        request.allow();
    } else {
        request.deny();
    }
}

/// For the page in a tab.
pub(super) fn attach(wv: &webkit2gtk::WebView, hooks: &TabHooks) {
    let signal = Rc::clone(&hooks.signal);
    let ask = move |id: u64, address: String, ask: Ask| signal(TabSignal::Asks(Question { id, address, ask }));
    let page = |wv: &webkit2gtk::WebView| wv.uri().unwrap_or_default().to_string();

    let (policy, asks) = (Rc::clone(&hooks.privacy_policy), ask.clone());
    wv.connect_permission_request(move |wv, request| {
        let Some(rights) = rights_of(request) else { return false };
        if policy().clipboard_permissions_guard {
            request.deny();
            return true;
        }
        let request = request.clone();
        asks(prompts::hold(move |reply| answer_permission(&request, reply.yes)), page(wv), Ask::Rights(rights));
        true
    });

    // The messages of a page, and "leave this page?".
    let asks = ask.clone();
    wv.connect_script_dialog(move |wv, dialog| {
        let kind = dialog.dialog_type();
        let message = cut(&dialog.message().unwrap_or_default(), MESSAGE_LIMIT).to_string();
        let what = match kind {
            ScriptDialogType::Alert => Ask::Message(message),
            ScriptDialogType::Confirm => Ask::Confirm(message),
            ScriptDialogType::Prompt => {
                Ask::Input { message, text: dialog.prompt_get_default_text().unwrap_or_default().to_string() }
            }
            ScriptDialogType::BeforeUnloadConfirm => Ask::Leave,
            _ => return false,
        };
        let dialog = dialog.clone();
        let id = prompts::hold(move |reply| {
            match kind {
                ScriptDialogType::Prompt if reply.yes => dialog.prompt_set_text(&reply.text),
                ScriptDialogType::Confirm | ScriptDialogType::BeforeUnloadConfirm => dialog.confirm_set_confirmed(reply.yes),
                _ => {}
            }
            // The page waits until then.
            dialog.close();
        });
        asks(id, page(wv), what);
        true
    });

    // A server that wants a name and a password. The rest (certificates of the person) is for the engine.
    wv.connect_authenticate(move |_, request| {
        use AuthenticationScheme as Scheme;
        if !matches!(request.scheme(), Scheme::Default | Scheme::HttpBasic | Scheme::HttpDigest | Scheme::Ntlm) {
            return false;
        }
        let Some(origin) = request.security_origin() else { return false };
        let realm = request.realm().unwrap_or_default().to_string();
        let request = request.clone();
        let id = prompts::hold(move |reply| {
            if reply.yes {
                sign_in(&request, &reply.text, &reply.password);
            } else {
                request.cancel();
            }
        });
        ask(id, origin.to_str().to_string(), Ask::SignIn { realm });
        true
    });
}

/// The password stays in the memory of the engine until the browser closes.
fn sign_in(request: &AuthenticationRequest, name: &str, password: &str) {
    let mut credential = Credential::new(name, password, CredentialPersistence::ForSession);
    // SAFETY: two live objects on the GTK thread; the engine copies the credential. The bindings leave this
    // function out.
    unsafe { wk::webkit_authentication_request_authenticate(request.as_ptr(), credential.to_glib_none_mut().0) }
}

// ----------------------------------------------------------------------
// Windows that a site opened
// ----------------------------------------------------------------------

/// What the person answered to `(origin, question)` since the window opened.
pub(super) type PermissionAnswers = Rc<RefCell<HashMap<(String, &'static str), bool>>>;

/// For a window that a site opened.
pub(super) fn attach_window(popup: &webkit2gtk::WebView, hooks: &TabHooks, answers: &PermissionAnswers) {
    guard_permissions(popup, hooks, answers);
    limit_dialogs(popup, hooks);
}

fn guard_permissions(wv: &webkit2gtk::WebView, hooks: &TabHooks, answers: &PermissionAnswers) {
    let (policy, text, answers) = (Rc::clone(&hooks.privacy_policy), Rc::clone(&hooks.text), Rc::clone(answers));
    wv.connect_permission_request(move |wv, request| {
        let Some(rights) = rights_of(request) else { return false };
        if (policy)().clipboard_permissions_guard {
            request.deny();
        } else {
            ask_permission(wv, request, prompts::name_of(&rights), &text, &answers);
        }
        true
    });
}

/// The engine shows the messages of a page, one after the other for as long as the page wants.
/// From the third in a row on they are ours, with the choice of refusing the rest.
fn limit_dialogs(wv: &webkit2gtk::WebView, hooks: &TabHooks) {
    let guard = Rc::new(RefCell::new(DialogGuard::default()));
    let page = Rc::clone(&guard);
    wv.connect_load_changed(move |_, event| {
        if event == LoadEvent::Committed {
            page.borrow_mut().new_page();
        }
    });
    let text = Rc::clone(&hooks.text);
    wv.connect_script_dialog(move |wv, dialog| {
        if !matches!(dialog.dialog_type(), ScriptDialogType::Alert | ScriptDialogType::Confirm | ScriptDialogType::Prompt) {
            return false;
        }
        let answer = guard.borrow_mut().opens(Instant::now());
        match answer {
            Dialog::Plain => return false,
            Dialog::WithChoice => show_dialog(wv, dialog, &guard, &text),
            // Closed without an answer: the same as "Cancel".
            Dialog::Refused => {}
        }
        true
    });
}

/// A message of the page with "stop showing more". The rest of the window keeps working meanwhile,
/// so the tab can be closed or left.
fn show_dialog(
    view: &webkit2gtk::WebView,
    page_dialog: &webkit2gtk::ScriptDialog,
    guard: &Rc<RefCell<DialogGuard>>,
    text: &Rc<dyn Fn(&str) -> String>,
) {
    let kind = page_dialog.dialog_type();
    let site = view.uri().and_then(|uri| crate::navigation::host_of(&uri)).unwrap_or_default();
    let window = view.toplevel().and_then(|w| w.downcast::<gtk::Window>().ok());
    let dialog = gtk::MessageDialog::new(
        window.as_ref(),
        gtk::DialogFlags::DESTROY_WITH_PARENT,
        gtk::MessageType::Other,
        gtk::ButtonsType::None,
        &text("dialogs.from").replace("{site}", &site),
    );
    let message = page_dialog.message().unwrap_or_default();
    dialog.set_secondary_text(Some(cut(&message, MESSAGE_LIMIT)));
    if kind != ScriptDialogType::Alert {
        dialog.add_button(&text("dialogs.cancel"), gtk::ResponseType::Cancel);
    }
    dialog.add_button(&text("dialogs.ok"), gtk::ResponseType::Ok);
    dialog.set_default_response(gtk::ResponseType::Ok);
    let area = dialog.content_area();
    let answer = (kind == ScriptDialogType::Prompt).then(|| {
        let entry = gtk::Entry::new();
        entry.set_text(&page_dialog.prompt_get_default_text().unwrap_or_default());
        entry.set_activates_default(true);
        area.add(&entry);
        entry
    });
    let stop = gtk::CheckButton::with_label(&text("dialogs.stop"));
    area.add(&stop);
    area.show_all();

    // Only on screen with its tab, and gone with it. The page waits until the message is closed.
    let (hidden, shown, gone) = (dialog.downgrade(), dialog.downgrade(), dialog.downgrade());
    let handlers = Cell::new(Some([
        view.connect_unmap(move |_| hidden.upgrade().iter().for_each(|d| d.hide())),
        view.connect_map(move |_| shown.upgrade().iter().for_each(|d| d.show())),
        view.connect_destroy(move |_| gone.upgrade().iter().for_each(|d| d.response(gtk::ResponseType::DeleteEvent))),
    ]));
    // The shortcuts work from here too: the window gets the keys again.
    let release_window = window.clone();
    dialog.connect_key_press_event(move |_, event| match (&window, keys_pressed(event)) {
        (Some(window), Some(_)) => {
            window.event(event);
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    });
    dialog.connect_key_release_event(move |_, event| {
        if let Some(window) = &release_window
            && modifier_released(event)
        {
            window.event(event);
        }
        glib::Propagation::Proceed
    });
    let (guard, view, page_dialog) = (Rc::clone(guard), view.downgrade(), page_dialog.clone());
    dialog.connect_response(move |dialog, response| {
        let Some(handlers) = handlers.take() else { return };
        if let Some(view) = view.upgrade() {
            for handler in handlers {
                view.disconnect(handler);
            }
        }
        guard.borrow_mut().closed(Instant::now(), stop.is_active());
        if response == gtk::ResponseType::Ok {
            match (&answer, kind) {
                (Some(entry), _) => page_dialog.prompt_set_text(&entry.text()),
                (None, ScriptDialogType::Confirm) => page_dialog.confirm_set_confirmed(true),
                _ => {}
            }
        }
        page_dialog.close();
        // SAFETY: the dialog is not used after this, its last event.
        unsafe { dialog.destroy() };
    });
    dialog.show();
}

fn ask_permission(
    view: &webkit2gtk::WebView,
    request: &PermissionRequest,
    question: &'static str,
    text: &Rc<dyn Fn(&str) -> String>,
    answers: &PermissionAnswers,
) {
    let Some((origin, site)) = view.uri().and_then(|uri| who_asks(&uri)) else {
        return answer_permission(request, false);
    };
    let known = origin.map(|origin| (origin, question));
    if let Some(allow) = known.as_ref().and_then(|known| answers.borrow().get(known).copied()) {
        answer_permission(request, allow);
        return;
    }
    let window = view.toplevel().and_then(|w| w.downcast::<gtk::Window>().ok());
    let dialog = gtk::MessageDialog::new(
        window.as_ref(),
        gtk::DialogFlags::MODAL | gtk::DialogFlags::DESTROY_WITH_PARENT,
        gtk::MessageType::Question,
        gtk::ButtonsType::None,
        &text(&format!("permissions.{question}")).replace("{site}", &site),
    );
    dialog.add_button(&text("permissions.block"), gtk::ResponseType::Reject);
    dialog.add_button(&text("permissions.allow"), gtk::ResponseType::Accept);
    dialog.set_default_response(gtk::ResponseType::Reject);
    let (request, answers) = (request.clone(), Rc::clone(answers));
    dialog.connect_response(move |dialog, response| {
        let allow = response == gtk::ResponseType::Accept;
        // Closing the question answers it only this time.
        if let Some(known) = known.clone().filter(|_| allow || response == gtk::ResponseType::Reject) {
            answers.borrow_mut().insert(known, allow);
        }
        answer_permission(&request, allow);
        // SAFETY: the dialog is not used after this, its last event.
        unsafe { dialog.destroy() };
    });
    dialog.show();
}
