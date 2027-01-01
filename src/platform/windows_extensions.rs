//! What WebView2 does for the extensions of the person ([`crate::extensions`]): take one, let one go, and
//! say which it has. It has two of its own, which stay as they are.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Value, json};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    BrowserExtensionEnableCompletedHandler, BrowserExtensionRemoveCompletedHandler,
    CallDevToolsProtocolMethodCompletedHandler, FocusChangedEventHandler, GetProcessExtendedInfosCompletedHandler,
    ProfileAddBrowserExtensionCompletedHandler, ProfileGetBrowserExtensionsCompletedHandler,
    WindowCloseRequestedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Security::Cryptography::{
    BCRYPT_KEY_HANDLE, BCRYPT_PAD_PKCS1, BCRYPT_PKCS1_PADDING_INFO, BCRYPT_SHA256_ALGORITHM, BCryptDestroyKey,
    BCryptVerifySignature, CERT_PUBLIC_KEY_INFO, CRYPT_DECODE_ALLOC_FLAG, CRYPT_IMPORT_PUBLIC_KEY_FLAGS, CryptDecodeObjectEx,
    CryptImportPublicKeyInfoEx2, X509_ASN_ENCODING, X509_PUBLIC_KEY_INFO,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::core::{BOOL, HSTRING, Interface, PWSTR, Result};
use wry::{WebView, WebViewExtWindows};

use super::windows::{devtools, json_of, private_mb};
use crate::consumption::Kind;
use crate::extensions::{Step, id_of_address};

/// Whether the engine runs extensions.
pub const EXTENSIONS: bool = true;

/// Whether `signature` was made for a text with this SHA-256 by the owner of the RSA key `key`.
pub fn is_signed_by(key: &[u8], sha256: &[u8; 32], signature: &[u8]) -> bool {
    let (mut info, mut length) = (std::ptr::null_mut::<CERT_PUBLIC_KEY_INFO>(), 0);
    let mut handle = BCRYPT_KEY_HANDLE::default();
    let padding = BCRYPT_PKCS1_PADDING_INFO { pszAlgId: BCRYPT_SHA256_ALGORITHM };
    // SAFETY: Windows allocates `info` for this key, and it and the handle are given back below. The
    // padding outlives the call that reads it.
    unsafe {
        let read = CryptDecodeObjectEx(
            X509_ASN_ENCODING,
            X509_PUBLIC_KEY_INFO,
            key,
            CRYPT_DECODE_ALLOC_FLAG,
            None,
            Some((&raw mut info).cast()),
            &mut length,
        );
        if read.is_err() || info.is_null() {
            return false;
        }
        let taken = CryptImportPublicKeyInfoEx2(X509_ASN_ENCODING, info, CRYPT_IMPORT_PUBLIC_KEY_FLAGS(0), None, &mut handle);
        let _ = windows::Win32::Foundation::LocalFree(Some(windows::Win32::Foundation::HLOCAL(info.cast())));
        if taken.is_err() {
            return false;
        }
        let answer = BCryptVerifySignature(handle, Some((&raw const padding).cast()), sha256, signature, BCRYPT_PAD_PKCS1);
        let _ = BCryptDestroyKey(handle);
        answer.is_ok()
    }
}

fn profile(view: &WebView) -> Result<ICoreWebView2Profile7> {
    // SAFETY: live COM objects of the view, on the UI thread, here and in the functions below.
    unsafe { view.webview().cast::<ICoreWebView2_13>()?.Profile()?.cast() }
}

type Answer<T> = Box<dyn FnOnce(T)>;

/// Who waits for an answer of the engine. Without one they get the empty answer: the engine refused the
/// question, or the view closed and its handlers went with it.
struct Waiting<T: Default>(Cell<Option<Answer<T>>>);

impl<T: Default> Waiting<T> {
    fn new(done: impl FnOnce(T) + 'static) -> Self {
        Self(Cell::new(Some(Box::new(done))))
    }

    fn tell(&self, answer: T) {
        if let Some(done) = self.0.take() {
            done(answer);
        }
    }
}

impl<T: Default> Drop for Waiting<T> {
    fn drop(&mut self) {
        self.tell(T::default());
    }
}

/// The empty answer of [`Waiting`] says nothing about the extension.
fn log(what: &str, result: &Result<()>) {
    if let Err(e) = result {
        tracing::warn!("extensions, {what}: {e}");
    }
}

fn each(view: &WebView, found: impl FnOnce(Option<Vec<(String, bool, ICoreWebView2BrowserExtension)>>) + 'static) {
    let answer = Waiting::new(found);
    let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |result, list| {
        let read = || unsafe {
            let list = list.as_ref()?;
            let mut count = 0;
            list.Count(&mut count).ok()?;
            let mut all = Vec::new();
            for i in 0..count {
                let extension = list.GetValueAtIndex(i).ok()?;
                let (mut id, mut on) = (PWSTR::null(), BOOL(0));
                extension.Id(&mut id).ok()?;
                extension.IsEnabled(&mut on).ok()?;
                all.push((take_pwstr(id), on.as_bool(), extension));
            }
            Some(all)
        };
        answer.tell(result.ok().and_then(|()| read()));
        Ok(())
    }));
    log("list", &profile(view).and_then(|p| unsafe { p.GetBrowserExtensions(&handler) }));
}

/// The extensions that the engine has, and whether each runs.
pub fn extensions_there(view: &WebView, done: impl FnOnce(Option<HashMap<String, bool>>) + 'static) {
    each(view, |all| done(all.map(|all| all.into_iter().map(|(id, on, _)| (id, on)).collect())));
}

/// Do one step. `dir`: the folder of all extensions. `done` learns whether it worked, or `None` when
/// nobody knows.
pub fn change_extensions(view: &WebView, step: &Step, dir: &Path, done: impl FnOnce(Option<bool>) + 'static) {
    let answer = Waiting::new(done);
    if let Step::Add { id, mark } = step {
        let id = id.clone();
        let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |result, added| {
            let is_it = || unsafe {
                let mut there = PWSTR::null();
                added.as_ref()?.Id(&mut there).ok()?;
                Some(take_pwstr(there) == id)
            };
            log("add", &result);
            answer.tell(Some(result.is_ok() && is_it() == Some(true)));
            Ok(())
        }));
        let folder = HSTRING::from(dir.join(mark).as_os_str());
        return log("add", &profile(view).and_then(|p| unsafe { p.AddBrowserExtension(&folder, &handler) }));
    }
    let step = step.clone();
    each(view, move |all| {
        let Some((_, _, extension)) = all.into_iter().flatten().find(|(id, ..)| id == step.id()) else {
            return answer.tell(Some(matches!(step, Step::Remove { .. })));
        };
        let told = move |result: Result<()>| {
            log("change", &result);
            answer.tell(Some(result.is_ok()));
            Ok(())
        };
        log("change", &unsafe {
            match step {
                Step::Enable { on, .. } => extension.Enable(on, &BrowserExtensionEnableCompletedHandler::create(Box::new(told))),
                _ => extension.Remove(&BrowserExtensionRemoveCompletedHandler::create(Box::new(told))),
            }
        });
    });
}

/// The panel of an extension is done: its page says so, or the keyboard went elsewhere (`false`).
pub fn watch_panel(view: &WebView, over: Rc<dyn Fn(bool)>) {
    let by_page = Rc::clone(&over);
    let mut token = 0;
    let watched = unsafe {
        view.webview()
            .add_WindowCloseRequested(
                &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                    by_page(true);
                    Ok(())
                })),
                &mut token,
            )
            .and_then(|()| {
                view.controller().add_LostFocus(
                    &FocusChangedEventHandler::create(Box::new(move |_, _| {
                        over(false);
                        Ok(())
                    })),
                    &mut token,
                )
            })
    };
    log("panel", &watched);
}

/// What the extensions take in MB: the scripts that work in the background, by id, and all of their
/// processes together. Asks once, and keeps nothing.
pub fn extensions_memory(view: &WebView, done: impl FnOnce(HashMap<String, f32>, Option<f32>) + 'static) {
    let engine = view.webview();
    let processes = processes_of(view);
    devtools(&engine.clone(), "Target.getTargets", &json!({}), move |answer| {
        let answer = json_of(answer);
        let targets: Vec<(String, Value)> = answer["targetInfos"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|target| matches!(target["type"].as_str(), Some("service_worker" | "background_page")))
            .filter_map(|target| Some((id_of_address(target["url"].as_str()?)?.to_string(), target["targetId"].clone())))
            .collect();
        // The last one that lets go of it tells.
        struct Sum(RefCell<HashMap<String, f32>>, Waiting<HashMap<String, f32>>);
        impl Drop for Sum {
            fn drop(&mut self) {
                self.1.tell(self.0.take());
            }
        }
        let finish = Waiting::new(move |scripts| processes(Box::new(move |total| done(scripts, total))));
        let sum = Rc::new(Sum(RefCell::default(), finish));
        for (id, target) in targets {
            let (sum, session_of) = (Rc::clone(&sum), engine.clone());
            devtools(&engine, "Target.attachToTarget", &json!({ "targetId": target, "flatten": true }), move |answer| {
                let Some(session) = json_of(answer)["sessionId"].as_str().map(str::to_string) else { return };
                heap_of(&session_of, &session, move |mb| {
                    if let Some(mb) = mb {
                        *sum.0.borrow_mut().entry(id).or_default() += mb;
                    }
                });
            });
        }
    });
}

/// Run a script in every part of an extension: its pages, and what works in the background. `needed` is let
/// go of when that is over: the view has to last until then.
pub fn tell_extension(view: &WebView, id: &str, script: &str, needed: Arc<()>) {
    let engine = view.webview();
    let (id, what) = (id.to_string(), json!({ "expression": script }));
    devtools(&engine.clone(), "Target.getTargets", &json!({}), move |answer| {
        for target in json_of(answer)["targetInfos"].as_array().into_iter().flatten() {
            if target["url"].as_str().and_then(id_of_address) != Some(&id) {
                continue;
            }
            let (session_of, what, needed) = (engine.clone(), what.clone(), Arc::clone(&needed));
            devtools(&engine, "Target.attachToTarget", &json!({ "targetId": target["targetId"], "flatten": true }), move |answer| {
                if let Some(session) = json_of(answer)["sessionId"].as_str() {
                    in_session(&session_of, session, "Runtime.evaluate", &what, move |_| drop(needed));
                }
            });
        }
    });
}

/// Ask one target something, and let go of it.
fn in_session(engine: &ICoreWebView2, session: &str, method: &str, params: &Value, done: impl FnOnce(Value) + 'static) {
    let (again, name) = (engine.clone(), session.to_string());
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, answer| {
        done(json_of(result.is_ok().then_some(answer)));
        devtools(&again, "Target.detachFromTarget", &json!({ "sessionId": name }), |_| {});
        Ok(())
    }));
    let asked = engine.cast::<ICoreWebView2_11>().and_then(|engine| unsafe {
        engine.CallDevToolsProtocolMethodForSession(
            &HSTRING::from(session),
            &HSTRING::from(method),
            &HSTRING::from(params.to_string()),
            &handler,
        )
    });
    log(method, &asked);
}

/// The memory of the scripts of one target.
fn heap_of(engine: &ICoreWebView2, session: &str, done: impl FnOnce(Option<f32>) + 'static) {
    in_session(engine, session, "Runtime.getHeapUsage", &json!({}), move |usage| {
        let bytes = ["usedSize", "embedderHeapUsedSize", "backingStorageSize"].iter().filter_map(|part| usage[*part].as_f64());
        done(usage["usedSize"].is_number().then(|| (bytes.sum::<f64>() / 1_048_576.0) as f32));
    });
}

/// The private bytes of the processes where only extensions run.
fn processes_of(view: &WebView) -> impl FnOnce(Answer<Option<f32>>) + 'static {
    let environment = view.environment();
    move |done| {
        let answer = Waiting::new(done);
        let asked = environment.cast::<ICoreWebView2Environment13>().and_then(|engine| unsafe {
            engine.GetProcessExtendedInfos(&GetProcessExtendedInfosCompletedHandler::create(Box::new(move |result, all| {
                let mut total = None;
                let mut count = 0;
                if let Some(all) = result.ok().and(all) {
                    all.Count(&mut count)?;
                    for process in (0..count).filter_map(|i| all.GetValueAtIndex(i).ok()?.ProcessInfo().ok()) {
                        let mut id = 0;
                        process.ProcessId(&mut id)?;
                        if let Some(mb) = u32::try_from(id).ok().filter(|id| is_for_extensions(*id)).and_then(private_mb) {
                            total = Some(total.unwrap_or(0.0) + mb);
                        }
                    }
                }
                answer.tell(total);
                Ok(())
            })))
        });
        log("memory", &asked);
    }
}

/// The engine says it on the command line of the process.
fn is_for_extensions(process: u32) -> bool {
    // SAFETY: the handle lives until `CloseHandle`.
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) else { return false };
        let command = super::consumption::command_line(handle);
        let _ = CloseHandle(handle);
        command.is_some_and(|command| super::consumption::kind_of(&command) == Kind::Extensions)
    }
}
