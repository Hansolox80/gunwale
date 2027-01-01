//! What a page asks the person through WebView2, answered in our own panel: rights, messages, sign-ins
//! and addresses for other programs. The engine waits with a deferral until the answer is there.
//!
//! WebView2 has windows of its own for the rest and tells nobody: choosing a screen to share or a USB
//! device, and all that happens in a window that a site opened.

use std::cell::RefCell;
use std::rc::Rc;

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    BasicAuthenticationRequestedEventHandler, GetNonDefaultPermissionSettingsCompletedHandler,
    LaunchingExternalUriSchemeEventHandler, PermissionRequestedEventHandler, ScriptDialogOpeningEventHandler,
    SetPermissionStateCompletedHandler, take_pwstr,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{BOOL, HSTRING, Interface, PWSTR, w};
use wry::{WebView, WebViewExtWindows};

use super::windows::page_of;
use super::{TabHooks, TabSignal};
use crate::dialogs::MESSAGE_LIMIT;
use crate::prompts::{self, Ask, Question, Right, who_asks};
use crate::storage::SiteAnswer;
use crate::tabs::cut;

/// For every page and its frames. The engine asks by itself when a site wants to open the links of a kind,
/// or to know when nobody is at the computer, and tells the program nothing. The first is ours
/// (`HANDLER_SCRIPT` in `webview.rs`; a frame doesn't get it), and the second is not there, as in Firefox and
/// Safari.
pub const OWN_QUESTIONS: &str = r#"(function () {
  "use strict";
  try { delete window.IdleDetector; } catch (_) {}
  var nav = window.Navigator && window.Navigator.prototype;
  if (nav && nav.registerProtocolHandler && (window !== window.top || window.opener)) {
    nav.registerProtocolHandler = function registerProtocolHandler() {};
  }
})();"#;

/// None: the engine decides by itself, without a window.
fn right_of(kind: COREWEBVIEW2_PERMISSION_KIND) -> Option<Right> {
    Some(match kind {
        COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION => Right::Location,
        COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS => Right::Notifications,
        COREWEBVIEW2_PERMISSION_KIND_CAMERA => Right::Camera,
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE => Right::Microphone,
        COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ => Right::Clipboard,
        COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES => Right::Midi,
        COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT => Right::Screens,
        COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS => Right::Fonts,
        COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE => Right::Files,
        COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS => Right::Downloads,
        _ => return None,
    })
}

fn kind_of(name: &str) -> Option<COREWEBVIEW2_PERMISSION_KIND> {
    // The kinds are small numbers, one after the other.
    (0..64).map(COREWEBVIEW2_PERMISSION_KIND).find(|kind| right_of(*kind).is_some_and(|right| right.name() == name))
}

/// Text that the engine gives through `get`.
fn text(get: impl FnOnce(*mut PWSTR) -> windows::core::Result<()>) -> windows::core::Result<String> {
    let mut text = PWSTR::null();
    get(&mut text)?;
    Ok(take_pwstr(text))
}

fn answered(what: &str, result: windows::core::Result<()>) {
    // The page or its tab can be gone by then.
    if let Err(e) = result {
        tracing::debug!("the answer about {what} came too late: {e}");
    }
}

/// `doc_url`: the address of the page in the tab. The caller has checked the thread.
pub(super) fn attach(webview: &ICoreWebView2, hooks: &TabHooks, doc_url: &Rc<RefCell<String>>) -> windows::core::Result<()> {
    let mut token = 0i64;
    let signal = Rc::clone(&hooks.signal);
    let ask = move |id: u64, address: String, ask: Ask| signal(TabSignal::Asks(Question { id, address, ask }));

    // SAFETY: calls on live COM objects of this web view, on the thread that made it. What waits for the
    // answer holds them, and it is only called on this thread.
    unsafe {
        let (policy, asks) = (Rc::clone(&hooks.privacy_policy), ask.clone());
        webview.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                args.PermissionKind(&mut kind)?;
                let save = |args: &ICoreWebView2PermissionRequestedEventArgs, save: bool| {
                    args.cast::<ICoreWebView2PermissionRequestedEventArgs3>().and_then(|args| args.SetSavesInProfile(save))
                };
                if policy().clipboard_permissions_guard {
                    let _ = save(&args, false);
                    // Sound that plays by itself and a second download tell a site nothing: the engine
                    // goes on answering for them. Everything else is refused, also what is new.
                    if !matches!(
                        kind,
                        COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY
                            | COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS
                    ) {
                        args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                        if let Ok(args2) = args.cast::<ICoreWebView2PermissionRequestedEventArgs2>() {
                            let _ = args2.SetHandled(true);
                        }
                    }
                    return Ok(());
                }
                let Some(right) = right_of(kind) else { return Ok(()) };
                // `wry` allows every clipboard read. Without an answer it is a "no".
                args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                let address = text(|to| args.Uri(to))?;
                let deferral = args.GetDeferral()?;
                let id = prompts::hold(move |reply| {
                    let state =
                        if reply.yes { COREWEBVIEW2_PERMISSION_STATE_ALLOW } else { COREWEBVIEW2_PERMISSION_STATE_DENY };
                    let told = args.SetState(state).and_then(|()| save(&args, reply.remember));
                    answered("a permission", told.and(deferral.Complete()));
                });
                asks(id, address, Ask::Rights(vec![right]));
                Ok(())
            })),
            &mut token,
        )?;

        // The messages of a page, and "leave this page?".
        webview.Settings()?.SetAreDefaultScriptDialogsEnabled(false)?;
        let asks = ask.clone();
        webview.add_ScriptDialogOpening(
            &ScriptDialogOpeningEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_SCRIPT_DIALOG_KIND::default();
                args.Kind(&mut kind)?;
                let message = cut(&text(|to| args.Message(to))?, MESSAGE_LIMIT).to_string();
                let what = match kind {
                    COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD => Ask::Leave,
                    COREWEBVIEW2_SCRIPT_DIALOG_KIND_PROMPT => Ask::Input { message, text: text(|to| args.DefaultText(to))? },
                    COREWEBVIEW2_SCRIPT_DIALOG_KIND_CONFIRM => Ask::Confirm(message),
                    _ => Ask::Message(message),
                };
                let address = text(|to| args.Uri(to))?;
                let deferral = args.GetDeferral()?;
                let is_input = kind == COREWEBVIEW2_SCRIPT_DIALOG_KIND_PROMPT;
                let id = prompts::hold(move |reply| {
                    if reply.yes {
                        let written = if is_input { args.SetResultText(&HSTRING::from(reply.text)) } else { Ok(()) };
                        answered("a message", written.and_then(|()| args.Accept()));
                    }
                    answered("a message", deferral.Complete());
                });
                asks(id, address, what);
                Ok(())
            })),
            &mut token,
        )?;

        // A server that wants a name and a password.
        if let Ok(w10) = webview.cast::<ICoreWebView2_10>() {
            let asks = ask.clone();
            w10.add_BasicAuthenticationRequested(
                &BasicAuthenticationRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else { return Ok(()) };
                    let address = text(|to| args.Uri(to))?;
                    let realm = realm_of(&text(|to| args.Challenge(to))?);
                    let deferral = args.GetDeferral()?;
                    let id = prompts::hold(move |reply| {
                        let told = if reply.yes {
                            args.Response().and_then(|to| {
                                to.SetUserName(&HSTRING::from(reply.text))?;
                                to.SetPassword(&HSTRING::from(reply.password))
                            })
                        } else {
                            args.SetCancel(true)
                        };
                        answered("a sign-in", told.and(deferral.Complete()));
                    });
                    asks(id, address, Ask::SignIn { realm });
                    Ok(())
                })),
                &mut token,
            )?;
        }

        // An address for another program: we ask, and open it ourselves.
        if let Ok(w18) = webview.cast::<ICoreWebView2_18>() {
            let doc_url = Rc::clone(doc_url);
            w18.add_LaunchingExternalUriScheme(
                &LaunchingExternalUriSchemeEventHandler::create(Box::new(move |sender, args| {
                    let (Some(sender), Some(args)) = (sender, args) else { return Ok(()) };
                    args.SetCancel(true)?;
                    let url = text(|to| args.Uri(to))?;
                    let mut clicked = BOOL::default();
                    args.IsUserInitiated(&mut clicked)?;
                    // Empty for a page without a site.
                    let from = text(|to| args.InitiatingOrigin(to))?;
                    let address = if who_asks(&from).is_some() { from } else { page_of(&sender, &doc_url) };
                    ask(prompts::hold(|_| {}), address, Ask::Outside { url, clicked: clicked.as_bool() });
                    Ok(())
                })),
                &mut token,
            )?;
        }
    }
    Ok(())
}

/// The name of the protected place in `Basic realm="Files"`.
fn realm_of(challenge: &str) -> String {
    let at = challenge.to_ascii_lowercase().find("realm=").map(|at| at + "realm=".len());
    let Some(rest) = at.and_then(|at| challenge.get(at..)) else { return String::new() };
    match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().unwrap_or_default().to_string(),
        None => rest.split([',', ' ']).next().unwrap_or_default().to_string(),
    }
}

/// `address` is from [`crate::prompts::outside_address`].
pub fn open_in_program(address: &str) -> bool {
    // SAFETY: valid UTF-16 strings that live through the call.
    let done = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(address), None, None, SW_SHOWNORMAL) };
    // Up to 32 it is the reason of a failure.
    done.0 as usize > 32
}

fn profile_of(view: &WebView) -> windows::core::Result<ICoreWebView2Profile4> {
    // SAFETY: a live web view, on its thread.
    view.webview().cast::<ICoreWebView2_13>().and_then(|w| unsafe { w.Profile() })?.cast()
}

/// What the engine keeps for each site: the answers from before we asked, and those that we gave it.
pub fn engine_answers(view: &WebView, tell: impl FnOnce(Vec<SiteAnswer>) + 'static) {
    let mut tell = Some(tell);
    let handler = GetNonDefaultPermissionSettingsCompletedHandler::create(Box::new(move |_, list| {
        let mut many = 0;
        // SAFETY: the list lives as long as this call, and so do its parts.
        let answers = unsafe {
            if let Some(list) = &list {
                list.Count(&mut many)?;
            }
            let one = |i| -> windows::core::Result<Option<SiteAnswer>> {
                let Some(list) = &list else { return Ok(None) };
                let setting = list.GetValueAtIndex(i)?;
                let (mut kind, mut state) = Default::default();
                setting.PermissionKind(&mut kind)?;
                setting.PermissionState(&mut state)?;
                let origin = who_asks(&text(|to| setting.PermissionOrigin(to))?).and_then(|(origin, _)| origin);
                let allow = state == COREWEBVIEW2_PERMISSION_STATE_ALLOW;
                Ok(right_of(kind).zip(origin).map(|(right, origin)| SiteAnswer { origin, name: right.name().into(), allow }))
            };
            (0..many).filter_map(|i| one(i).ok().flatten()).collect()
        };
        if let Some(tell) = tell.take() {
            tell(answers);
        }
        Ok(())
    }));
    // SAFETY: a live profile, on its thread.
    if let Err(e) = profile_of(view).and_then(|profile| unsafe { profile.GetNonDefaultPermissionSettings(&handler) }) {
        tracing::warn!("the answers given to sites could not be read: {e}");
    }
}

/// Take back one answer. The next time the site asks again.
pub fn forget_answer(view: &WebView, origin: &str, name: &str) {
    let Some(kind) = kind_of(name) else { return };
    let done = SetPermissionStateCompletedHandler::create(Box::new(|_| Ok(())));
    // SAFETY: a live profile, on its thread.
    let asked = profile_of(view).and_then(|profile| unsafe {
        profile.SetPermissionState(kind, &HSTRING::from(origin), COREWEBVIEW2_PERMISSION_STATE_DEFAULT, &done)
    });
    if let Err(e) = asked {
        tracing::warn!("an answer given to a site was not taken back: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_right_has_its_kind() {
        for right in Right::ALL {
            assert_eq!(kind_of(right.name()).and_then(right_of), Some(right));
        }
        assert_eq!(kind_of("handler:mailto"), None);
        assert_eq!(right_of(COREWEBVIEW2_PERMISSION_KIND_UNKNOWN_PERMISSION), None);
    }

    #[test]
    fn the_name_of_the_protected_place() {
        assert_eq!(realm_of("Basic realm=\"Secret place\", charset=\"UTF-8\""), "Secret place");
        assert_eq!(realm_of("basic REALM=nas"), "nas");
        assert_eq!(realm_of("Basic"), "");
        assert_eq!(realm_of("Basic realm=\""), "");
    }
}
