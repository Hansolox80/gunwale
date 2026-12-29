//! Windows: the downloads that the engine writes itself.
//!
//! WebView2 announces a download once it has the answer of the server. That answer is worth keeping:
//! many sites give a file only once, only to the request that the page sent (a form), or only to who
//! goes through the proxy of the computer. So the announcement stays open (an [`Offer`]) until it is
//! known who writes the file: the engine ([`take_offer`]) or our own downloader, which asks for the
//! file again to get it in parts and lets the offer go once its answer is the same file
//! ([`drop_offer`]).
//!
//! The engine writes `<name>.gwpart`, and the file gets its name when it is whole. Of a program it
//! never tells the end: it waits until the person says "Keep" in its own window of downloads, which
//! we don't show. With SmartScreen off there is nothing to wait for, so [`check_downloads`] looks
//! whether the file is whole and finishes it. With SmartScreen on the person is asked in our list.
//!
//! The events of a download end with the view that it came from, and what it says about itself stays
//! as it was: a view with a download has to live until that one is over ([`has_downloads`]).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{BytesReceivedChangedEventHandler, StateChangedEventHandler, take_pwstr};
use windows::core::{BOOL, HSTRING, IUnknown, Interface, PWSTR};
use wry::{WebView, WebViewExtWindows};

use super::DownloadHooks;
use crate::downloader::{self, part_path_for, save_once};

/// How often the running downloads are looked at.
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// Without a size, a file that hasn't grown for this long may be whole.
const QUIET: Duration = Duration::from_secs(2);
/// A file that the engine closed, and that hasn't grown for this long, will never be whole.
const DEAD: Duration = Duration::from_secs(60);
/// SmartScreen answers in well under a second, and later on a slow line. After this the person decides, and
/// its answer still counts until then: a "Keep" ends the wait for it.
const ASK_AFTER: Duration = Duration::from_secs(10);
/// The engine tries a lost connection again at once, five times. We try after these times more, for
/// a network that is back only then.
const TRY_AGAIN_AFTER: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(5)];
/// How often a whole file waits for the one that it replaces, when another program has that open: ten
/// seconds. After them it gets the next free name.
const NAME_TRIES: u8 = 20;
/// How often a whole file that another program holds is tried again: two minutes.
const ALL_TRIES: u8 = 240;

/// A download that the engine announced, and that nobody took yet.
struct Offer {
    args: ICoreWebView2DownloadStartingEventArgs,
    op: ICoreWebView2DownloadOperation,
    deferral: ICoreWebView2Deferral,
    view: usize,
    checked: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// The engine writes, or waits.
    Runs,
    /// The connection was lost: the engine goes on at this moment.
    Again(Instant),
    /// The file is whole, and the person has to say whether to keep it.
    Asks,
    /// The file is whole and needs its name. The engine told the end itself, or we stop it after.
    Whole { told: bool },
}

struct Running {
    op: ICoreWebView2DownloadOperation,
    /// What stood for this download until its connection was lost. The engine tells the new one
    /// nothing any more when these go.
    before: Vec<ICoreWebView2DownloadOperation>,
    view: usize,
    part: PathBuf,
    dest: PathBuf,
    /// The person chose a file that is already there.
    replaces: bool,
    /// Of the window that has it in its list.
    hooks: DownloadHooks,
    /// SmartScreen looks at the file.
    checked: bool,
    phase: Phase,
    paused: bool,
    /// The bytes of the last look, and since when there are no more of them.
    seen: (u64, Instant),
    /// Whether the last look found the file whole.
    whole_before: bool,
    /// Whether a look found the file: the engine begins under a name of its own.
    there: bool,
    tries: u8,
}

thread_local! {
    static OFFERS: RefCell<HashMap<u64, Offer>> = RefCell::default();
    static RUNNING: RefCell<HashMap<u64, Running>> = RefCell::default();
    static NEXT_OFFER: Cell<u64> = const { Cell::new(1) };
    static NEXT_LOOK: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// Which view it is, whatever interface of it is at hand.
fn identity(view: &ICoreWebView2) -> usize {
    view.cast::<IUnknown>().map_or(0, |view| view.as_raw() as usize)
}

/// The engine writes the first bytes before anybody told it where to. It does that in the folder of
/// the downloads then, and not in the one of the system, which can be on another disk.
pub(super) fn begin_near(view: &WebView, folder: &Path) {
    // It would ask the person for another one.
    if !folder.is_dir() {
        return;
    }
    // SAFETY: a live COM object, on the thread that made it.
    let set = unsafe {
        view.webview()
            .cast::<ICoreWebView2_13>()
            .and_then(|view| view.Profile())
            .and_then(|profile| profile.SetDefaultDownloadFolderPath(&HSTRING::from(folder.as_os_str())))
    };
    if let Err(e) = set {
        tracing::debug!("the engine keeps its own folder for new downloads: {e}");
    }
}

/// Keep the announcement of a download open until somebody takes it. `checked`: SmartScreen is on.
pub(super) fn hold(
    args: &ICoreWebView2DownloadStartingEventArgs,
    op: &ICoreWebView2DownloadOperation,
    view: &ICoreWebView2,
    checked: bool,
) -> windows::core::Result<u64> {
    // SAFETY: live COM objects, inside their event.
    let deferral = unsafe { args.GetDeferral()? };
    let token = NEXT_OFFER.replace(NEXT_OFFER.get() + 1);
    let offer = Offer {
        args: args.clone(),
        op: op.clone(),
        deferral,
        view: identity(view),
        checked,
    };
    OFFERS.with_borrow_mut(|offers| offers.insert(token, offer));
    Ok(token)
}

/// What the engine announces.
#[derive(PartialEq)]
pub(super) enum Arrival {
    New,
    /// The server refused the file, so the engine has nothing to offer.
    Dead,
    /// One of the running downloads goes on, or nobody wants it any more.
    Known,
}

/// After a lost connection the engine goes on by itself, some times. It announces that as another
/// download with another place, but it is still ours and keeps the file that it has.
pub(super) fn arrival(
    args: &ICoreWebView2DownloadStartingEventArgs,
    op: &ICoreWebView2DownloadOperation,
    view: &ICoreWebView2,
) -> Arrival {
    let new = ask_engine(op);
    if new.reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE {
        return Arrival::New;
    }
    let (view, uri) = (identity(view), address(op));
    let before = RUNNING.with_borrow(|all| {
        all.iter().filter(|(_, r)| r.view == view).map(|(&id, r)| (id, r.op.clone())).collect::<Vec<_>>()
    });
    let same = before
        .iter()
        .filter(|(_, old)| address(old) == uri)
        .min_by_key(|(_, old)| ask_engine(old).received.abs_diff(new.received));
    let held = || OFFERS.with_borrow(|all| all.values().any(|offer| offer.view == view && address(&offer.op) == uri));
    if same.is_none() && new.received == 0 && !held() {
        return Arrival::Dead;
    }
    let part = same.and_then(|&(id, _)| {
        of(id, |r| {
            r.before.push(std::mem::replace(&mut r.op, op.clone()));
            r.phase = Phase::Runs;
            r.part.clone()
        })
    });
    // SAFETY: live COM objects, inside their event.
    let kept = unsafe {
        match &part {
            Some(part) => args.SetResultFilePath(&HSTRING::from(part.as_os_str())),
            // Given up meanwhile.
            None => args.SetCancel(true),
        }
    };
    if let (Some(&(id, _)), Some(_)) = (same, part)
        && let Err(e) = kept.and_then(|()| listen(op, id))
    {
        tracing::warn!("a download could not go on: {e}");
        fail(id, &reason(new.reason));
    }
    Arrival::Known
}

fn address(op: &ICoreWebView2DownloadOperation) -> String {
    let mut uri = PWSTR::null();
    // SAFETY: a live COM object, on the thread that made it; `take_pwstr` frees the text.
    unsafe { op.Uri(&mut uri) }.map(|()| take_pwstr(uri)).unwrap_or_default()
}

/// How much the engine has of a file that it offers. It reads on while nobody takes it.
pub fn offered_bytes(token: u64) -> u64 {
    let op = OFFERS.with_borrow(|offers| offers.get(&token).map(|offer| offer.op.clone()));
    op.map_or(0, |op| ask_engine(&op).received)
}

/// Nobody wants what the engine offered: our own downloader has the file, or the person said no.
pub fn drop_offer(token: u64) {
    if let Some(offer) = OFFERS.with_borrow_mut(|offers| offers.remove(&token)) {
        refuse(&offer);
    }
}

fn refuse(offer: &Offer) {
    // SAFETY: live COM objects, on the thread that made them.
    unsafe {
        let _ = offer.args.SetCancel(true);
        let _ = offer.deferral.Complete();
        // That answer is lost when the view closes in the same moment, as the tab of a file does. The
        // engine went on then, and its copy stayed in the folder: for good from a private window.
        let _ = offer.op.Cancel();
    }
}

/// Let the engine write the file it offered, as the download `id` of the window with these `hooks`. That one
/// takes it: the page can have gone to another window since the offer. `false`: the offer is gone.
pub fn take_offer(token: u64, id: u64, dest: &Path, replaces: bool, hooks: &DownloadHooks) -> bool {
    let Some(offer) = OFFERS.with_borrow_mut(|offers| offers.remove(&token)) else { return false };
    let part = part_path_for(dest);
    if let Some(folder) = dest.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    // One left by a download that was killed, or a link that somebody put there.
    let _ = std::fs::remove_file(&part);
    // SAFETY: live COM objects, on the thread that made them.
    let placed = unsafe { offer.args.SetResultFilePath(&HSTRING::from(part.as_os_str())) };
    if let Err(e) = placed.and_then(|()| listen(&offer.op, id)) {
        tracing::warn!("the engine could not take a download: {e}");
        refuse(&offer);
        return false;
    }
    let running = Running {
        op: offer.op,
        before: Vec::new(),
        view: offer.view,
        part,
        dest: dest.to_path_buf(),
        replaces,
        hooks: hooks.clone(),
        checked: offer.checked,
        phase: Phase::Runs,
        paused: false,
        seen: (0, Instant::now()),
        whole_before: false,
        there: false,
        tries: 0,
    };
    RUNNING.with_borrow_mut(|all| all.insert(id, running));
    // SAFETY: as above.
    let _ = unsafe { offer.deferral.Complete() };
    true
}

fn listen(op: &ICoreWebView2DownloadOperation, id: u64) -> windows::core::Result<()> {
    let last_report = Cell::new(Instant::now());
    let mut token = 0;
    // SAFETY: a live COM object, on the thread that made it. The handlers only know the id.
    unsafe {
        op.add_BytesReceivedChanged(
            &BytesReceivedChangedEventHandler::create(Box::new(move |_, _| {
                if last_report.get().elapsed() >= Duration::from_millis(150) {
                    last_report.set(Instant::now());
                    report(id);
                }
                Ok(())
            })),
            &mut token,
        )?;
        op.add_StateChanged(
            &StateChangedEventHandler::create(Box::new(move |_, _| {
                follow(id);
                Ok(())
            })),
            &mut token,
        )
    }
}

/// What the engine says about a download right now.
struct Said {
    state: COREWEBVIEW2_DOWNLOAD_STATE,
    reason: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON,
    received: u64,
    total: Option<u64>,
}

fn ask_engine(op: &ICoreWebView2DownloadOperation) -> Said {
    let mut said = Said {
        state: COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS,
        reason: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE,
        received: 0,
        total: None,
    };
    let (mut received, mut total) = (0, 0);
    // SAFETY: a live COM object, on the thread that made it.
    unsafe {
        let _ = op.State(&mut said.state);
        let _ = op.InterruptReason(&mut said.reason);
        let _ = op.BytesReceived(&mut received);
        let _ = op.TotalBytesToReceive(&mut total);
    }
    said.received = u64::try_from(received).unwrap_or_default();
    said.total = u64::try_from(total).ok().filter(|&total| total > 0);
    said
}

/// Something of a running download, without keeping the list borrowed: the engine and the hooks can
/// come back here at once.
fn of<T>(id: u64, read: impl FnOnce(&mut Running) -> T) -> Option<T> {
    RUNNING.with_borrow_mut(|all| all.get_mut(&id).map(read))
}

/// Tell the list how far a download is.
fn report(id: u64) {
    let Some((op, hooks)) = of(id, |r| (r.op.clone(), r.hooks.clone())) else { return };
    let said = ask_engine(&op);
    if !(hooks.progress)(id, said.received, said.total) {
        cancel(id);
    }
}

/// The engine changed the state of a download.
fn follow(id: u64) {
    let Some(op) = of(id, |r| r.op.clone()) else { return };
    let said = ask_engine(&op);
    if said.state == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED {
        // The engine may have taken another name than the one it was given.
        let mut path = PWSTR::null();
        // SAFETY: a live COM object; `take_pwstr` frees the text.
        let path = unsafe { op.ResultFilePath(&mut path) }.map(|()| take_pwstr(path)).unwrap_or_default();
        of(id, |r| {
            r.phase = Phase::Whole { told: true };
            if !path.is_empty() {
                r.part = PathBuf::from(path);
            }
        });
        report(id);
        name(id);
    } else if said.state == COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED
        && said.reason != COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED
    {
        let mut may_go_on = BOOL::default();
        // SAFETY: a live COM object, on the thread that made it.
        let _ = unsafe { op.CanResume(&mut may_go_on) };
        let again = of(id, |r| {
            let after = TRY_AGAIN_AFTER.get(usize::from(r.tries)).filter(|_| may_go_on.as_bool() && is_connection(said.reason));
            if let Some(&after) = after {
                r.tries += 1;
                r.phase = Phase::Again(Instant::now() + after);
            }
            after.is_some()
        });
        if again == Some(false) {
            fail(id, &reason(said.reason));
        }
    }
}

/// The file is whole: give it its name. Another program may hold it for a moment, a virus scanner
/// for one: then the next look tries again.
fn name(id: u64) {
    let Some(tries) = of(id, |r| {
        r.tries = r.tries.saturating_add(1);
        r.tries
    }) else {
        return;
    };
    match try_name(id, tries < NAME_TRIES) {
        Err(e) if !downloader::is_in_use(&e) || tries >= ALL_TRIES => fail(id, &downloader::save_error(&e)),
        _ => {}
    }
}

/// `replace`: whether it may still get the name of a file that is there already.
fn try_name(id: u64, replace: bool) -> std::io::Result<()> {
    let Some((part, dest, replaces)) = of(id, |r| (r.part.clone(), r.dest.clone(), r.replaces)) else { return Ok(()) };
    let path = save_once(&part, &dest, replaces && replace)?;
    let Some(r) = RUNNING.with_borrow_mut(|all| all.remove(&id)) else { return Ok(()) };
    if r.phase != (Phase::Whole { told: true }) {
        // The engine would wait for ever. The file has another name by now, so it stays.
        // SAFETY: a live COM object, on the thread that made it.
        let _ = unsafe { r.op.Cancel() };
    }
    (r.hooks.finish)(id, true, Some(path));
    Ok(())
}

/// A download is over without a file. One that came whole stays where it is: only its name is missing.
fn fail(id: u64, error: &str) {
    let Some(r) = RUNNING.with_borrow_mut(|all| all.remove(&id)) else { return };
    tracing::warn!("download {id} failed: {error}");
    if !matches!(r.phase, Phase::Whole { .. }) {
        discard(&r);
    }
    (r.hooks.failed)(id, error.to_string());
    (r.hooks.finish)(id, false, None);
}

fn discard(r: &Running) {
    // SAFETY: a live COM object, on the thread that made it.
    let _ = unsafe { r.op.Cancel() };
    let _ = std::fs::remove_file(&r.part);
}

/// Stop a download. The list knows already.
pub(super) fn cancel(id: u64) {
    // Out of the list first: the engine tells the end from inside of the call.
    if let Some(r) = RUNNING.with_borrow_mut(|all| all.remove(&id)) {
        discard(&r);
    }
}

/// Pause a download of the engine, or let it go on. `false`: it does what it did before.
pub fn pause_download(id: u64, paused: bool) -> bool {
    let Some((op, waits)) = of(id, |r| {
        let waits = matches!(r.phase, Phase::Again(_));
        if waits && !paused {
            r.phase = Phase::Runs;
        }
        (r.op.clone(), waits)
    }) else {
        return false;
    };
    // Between two tries nothing runs that could stop: `look` holds the next one back.
    // SAFETY: a live COM object, on the thread that made it.
    let done = if paused && waits { Ok(()) } else { unsafe { if paused { op.Pause() } else { op.Resume() } } };
    if let Err(e) = &done {
        tracing::warn!("a download could not be paused or go on: {e}");
    }
    // One that can't go on any more is over, and `look` says so: a button that does nothing helps nobody.
    let done = done.is_ok() || !paused;
    of(id, |r| {
        r.seen.1 = Instant::now();
        if done {
            r.paused = paused;
        }
    });
    done
}

/// The person keeps the file that SmartScreen said nothing about.
pub fn keep_download(id: u64) {
    let asked = of(id, |r| {
        let asked = r.phase == Phase::Asks;
        if asked {
            (r.phase, r.tries) = (Phase::Whole { told: false }, 0);
        }
        asked
    });
    if asked == Some(true) {
        name(id);
    }
}

/// Look at the running downloads. Returns when to look again: one that waits for the person is told
/// by the engine or by the person when it goes on.
pub fn check_downloads(now: Instant) -> Option<Instant> {
    let moves = |r: &Running| matches!(r.phase, Phase::Whole { .. }) || !(r.paused || r.phase == Phase::Asks);
    let ids: Vec<u64> = RUNNING.with_borrow(|all| all.iter().filter(|(_, r)| moves(r)).map(|(&id, _)| id).collect());
    if ids.is_empty() {
        NEXT_LOOK.set(None);
        return None;
    }
    // The windows share the list, and each of them asks.
    if let Some(next) = NEXT_LOOK.get().filter(|&next| now < next) {
        return Some(next);
    }
    NEXT_LOOK.set(Some(now + LOOK_EVERY));
    for id in ids {
        look(id, now);
    }
    NEXT_LOOK.get()
}

fn look(id: u64, now: Instant) {
    let Some((op, hooks, phase, paused)) = of(id, |r| (r.op.clone(), r.hooks.clone(), r.phase, r.paused)) else {
        return;
    };
    match phase {
        Phase::Whole { .. } => return name(id),
        Phase::Again(at) if now < at || paused => return,
        Phase::Again(_) => {
            of(id, |r| (r.phase, r.seen.1) = (Phase::Runs, now));
            let said = ask_engine(&op);
            // SAFETY: a live COM object, on the thread that made it.
            if said.state == COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED && unsafe { op.Resume() }.is_err() {
                fail(id, &reason(said.reason));
            }
            return;
        }
        Phase::Runs | Phase::Asks => {}
    }
    let said = ask_engine(&op);
    if said.state != COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS {
        // The event of an end may still be on its way. One that never comes leaves a download that
        // stands still and doesn't say why.
        if of(id, |r| now.duration_since(r.seen.1) >= QUIET) == Some(true) {
            match said.reason {
                COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => {
                    fail(id, &reason(COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED));
                }
                _ => follow(id),
            }
        }
        return;
    }
    let Some((part, quiet, before)) = of(id, |r| {
        if r.seen.0 != said.received {
            (r.seen, r.tries) = ((said.received, now), 0);
        }
        (r.part.clone(), now.duration_since(r.seen.1), r.whole_before)
    }) else {
        return;
    };
    if phase == Phase::Runs && !(hooks.progress)(id, said.received, said.total) {
        return cancel(id);
    }
    let there = of(id, |r| {
        r.there |= part.exists();
        r.there
    });
    if is_gone(&part, said.received, there == Some(true), quiet) {
        return fail(id, &format!("{}the file is gone", downloader::TAKEN));
    }
    let whole = is_whole(&part, &said, quiet);
    if !whole && quiet >= DEAD && nobody_has(&part) {
        return fail(id, &reason(COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED));
    }
    // Twice in a row: the engine tells the end of most files itself, a moment later.
    match of(id, |r| {
        r.whole_before = whole;
        match () {
            () if !(whole && before) || r.phase == Phase::Asks => None,
            () if !r.checked => Some(Phase::Whole { told: false }),
            () if quiet >= ASK_AFTER => Some(Phase::Asks),
            () => None,
        }
        .inspect(|&next| (r.phase, r.tries) = (next, 0))
    }) {
        Some(Some(Phase::Asks)) => (hooks.unsure)(id),
        Some(Some(_)) => name(id),
        _ => {}
    }
}

/// Whether all of the file is on the disk, although the engine doesn't call the download done.
/// `quiet`: how long no byte came.
fn is_whole(part: &Path, said: &Said, quiet: Duration) -> bool {
    // An empty file has no bytes to wait for, but neither has one that didn't begin.
    let Some(size) = std::fs::metadata(part).ok().map(|file| file.len()).filter(|&size| size > 0) else {
        return false;
    };
    // To ask for the file alone is refused while the engine has it, and does no harm then: not at
    // once, because between two steps of its own the engine would find the file taken.
    let closed = || quiet >= QUIET && nobody_has(part);
    match said.total {
        // Never "at least": an answer can come packed, with the size of the package.
        Some(total) => size == total && (size == said.received || closed()),
        // The server gave no size. The engine closes the file after the last byte, but also when the
        // connection is lost.
        None => size == said.received && said.reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE && closed(),
    }
}

/// Whether the file went away although its bytes came: an antivirus takes one that it doesn't trust, and
/// the engine says nothing. `there`: an earlier look found it. `quiet`: how long no byte came.
fn is_gone(part: &Path, received: u64, there: bool, quiet: Duration) -> bool {
    received > 0
        && quiet >= if there { QUIET } else { DEAD }
        && std::fs::metadata(part).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

fn nobody_has(file: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).share_mode(0).open(file).is_ok()
}

/// Whether the view has to live on for a download.
pub fn has_downloads(view: &WebView) -> bool {
    let view = identity(&view.webview());
    OFFERS.with_borrow(|offers| offers.values().any(|o| o.view == view))
        || RUNNING.with_borrow(|all| all.values().any(|r| r.view == view))
}

/// What the engine writes for the list of one window (`from`) goes to another (`to`), which hears of it from
/// now on: with the page `view`, or all of it when the window closes. Returns which downloads that are.
///
/// One that another window has in its list stays there, wherever its page goes: that window has its place in
/// the list, and nobody else can say whether it is still wanted.
pub fn move_downloads(view: Option<&WebView>, from: &DownloadHooks, to: &DownloadHooks) -> Vec<u64> {
    let view = view.map(|view| identity(&view.webview()));
    RUNNING.with_borrow_mut(|all| {
        let its = all.iter_mut().filter(|(_, r)| is_same(&r.hooks, from) && view.is_none_or(|view| r.view == view));
        its.map(|(&id, r)| {
            r.hooks = to.clone();
            id
        })
        .collect()
    })
}

/// Whether both are of the same window.
fn is_same(a: &DownloadHooks, b: &DownloadHooks) -> bool {
    Rc::ptr_eq(&a.finish, &b.finish)
}

/// The window with these `views` and `hooks` closes: what runs in it ends, and unfinished files go.
pub fn end_downloads(views: &[&WebView], hooks: &DownloadHooks) {
    let views: Vec<usize> = views.iter().map(|view| identity(&view.webview())).collect();
    let offers: Vec<Offer> = OFFERS.with_borrow_mut(|all| {
        all.extract_if(|_, offer| views.contains(&offer.view)).map(|(_, offer)| offer).collect()
    });
    offers.iter().for_each(refuse);
    let ends = |r: &Running| views.contains(&r.view) || is_same(&r.hooks, hooks);
    let ids: Vec<u64> = RUNNING.with_borrow(|all| all.iter().filter(|(_, r)| ends(r)).map(|(&id, _)| id).collect());
    for id in ids {
        let Some((op, part, checked, phase)) = of(id, |r| (r.op.clone(), r.part.clone(), r.checked, r.phase)) else { continue };
        let named = matches!(phase, Phase::Whole { .. });
        // One that is whole needs no second look any more.
        if !named && (checked || !is_whole(&part, &ask_engine(&op), Duration::ZERO)) {
            if of(id, |r| is_same(&r.hooks, hooks)) == Some(true) {
                cancel(id);
            } else {
                // Another window has it in its list, but the page that it comes from could not go there.
                fail(id, &reason(COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED));
            }
            continue;
        }
        if !named {
            of(id, |r| r.phase = Phase::Whole { told: false });
        }
        // Nobody tries again later: wait here for another program, for a second at most. The list has to
        // hear of it: the next start takes away what belongs to a download that never ended.
        if let Err(e) = crate::config::patiently(|| try_name(id, true)).or_else(|_| try_name(id, false)) {
            fail(id, &downloader::save_error(&e));
        }
    }
}

/// Whether a download stopped because of the connection, and may go on from there.
fn is_connection(reason: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON) -> bool {
    matches!(
        reason,
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_TIMEOUT
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_DISCONNECTED
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_SERVER_DOWN
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CONTENT_LENGTH_MISMATCH
            | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TRANSIENT_ERROR
    )
}

/// Why a download ended, as [`downloader::reason_text`] reads it.
fn reason(reason: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON) -> String {
    let n = reason.0;
    match reason {
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_MALICIOUS
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_BLOCKED_BY_POLICY
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_SECURITY_CHECK_FAILED => format!("{}{n}", downloader::BLOCKED),
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_FAILED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_ACCESS_DENIED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NAME_TOO_LONG
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TOO_LARGE
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TRANSIENT_ERROR
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TOO_SHORT
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_HASH_MISMATCH => format!("disk write failed: {n}"),
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNAUTHORIZED => "HTTP status 401".to_string(),
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FORBIDDEN => "HTTP status 403".to_string(),
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FAILED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_BAD_CONTENT
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNEXPECTED_RESPONSE
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CROSS_ORIGIN_REDIRECT
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CERTIFICATE_PROBLEM
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_INVALID_REQUEST => format!("{}{n}", downloader::NOT_GIVEN),
        _ => format!("network error: {n}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_an_antivirus_took_ends_the_download() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("a.exe.gwpart");
        assert!(is_gone(&part, 5, true, QUIET));
        assert!(!is_gone(&part, 5, true, Duration::ZERO), "bytes still come: the engine may begin again");
        assert!(!is_gone(&part, 5, false, QUIET), "the engine may have it under a name of its own");
        assert!(is_gone(&part, 5, false, DEAD));
        assert!(!is_gone(&part, 0, true, DEAD), "the server said nothing yet");
        std::fs::write(&part, "12345").unwrap();
        assert!(!is_gone(&part, 5, true, DEAD), "it is there");
        // What a person reads names the antivirus, and not the folder, whatever Windows answers.
        std::fs::remove_file(&part).unwrap();
        let missing = std::fs::rename(&part, dir.path().join("a.exe")).unwrap_err();
        let taken = crate::i18n::t("en", "downloads.reasonTaken");
        for e in [missing, std::io::Error::from_raw_os_error(225), std::io::Error::from_raw_os_error(32)] {
            assert_eq!(downloader::reason_text("en", &downloader::save_error(&e)), taken, "{e}");
        }
        let full = std::io::Error::from_raw_os_error(112);
        assert_ne!(downloader::reason_text("en", &downloader::save_error(&full)), taken);
    }

    #[test]
    fn a_file_is_whole_only_when_nobody_writes_it() {
        use std::io::Write;
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("a.exe.gwpart");
        let long = QUIET + Duration::from_millis(1);
        let whole = |received, total, quiet| {
            let (state, reason) = (COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS, COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE);
            is_whole(&part, &Said { state, reason, received, total }, quiet)
        };
        assert!(!whole(0, None, long), "it is not there yet");
        let mut file = std::fs::File::create(&part).unwrap();
        assert!(!whole(0, None, long), "nothing came yet");
        file.write_all(b"12345").unwrap();
        assert!(whole(5, Some(5), Duration::ZERO), "all that the server announced");
        assert!(!whole(5, Some(9), long), "the server announced more");
        assert!(!whole(4, Some(4), long), "the disk has more than the engine says");
        assert!(!whole(5, None, long), "without a size, as long as the engine has the file open");
        assert!(!whole(3, Some(5), long), "the engine still writes");
        drop(file);
        assert!(whole(3, Some(5), long), "the engine closed the file, and didn't say how far it came");
        assert!(!whole(5, Some(9), long), "closed, because the connection was lost");
        assert!(!whole(5, None, Duration::from_millis(900)), "not at once");
        assert!(whole(5, None, long));
        let lost = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED;
        let said = Said { state: COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS, reason: lost, received: 5, total: None };
        assert!(!is_whole(&part, &said, long), "nobody knows how much is missing");
    }

    #[test]
    fn each_reason_has_its_text() {
        let text = |r| downloader::reason_text("en", &reason(r));
        let same = |r, key| assert_eq!(text(r), crate::i18n::t("en", key));
        same(COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_MALICIOUS, "downloads.reasonBlocked");
        same(COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE, "downloads.reasonDisk");
        same(COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_BAD_CONTENT, "downloads.reasonNotGiven");
        same(COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_DISCONNECTED, "downloads.reasonConnection");
        assert!(text(COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FORBIDDEN).contains("403"));
    }
}
