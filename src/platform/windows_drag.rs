//! A tab that is dragged away from its strip. From then on its window has the pointer, wherever that is on
//! the screen, and a small window that nobody can touch shows the tab under it. It is moved right where the
//! system tells of the pointer, so it never lags behind. A window with one tab goes along itself.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use image::RgbImage;
use tao::platform::windows::WindowExtWindows;
use tao::window::Window;
use windows::Win32::Foundation::{COLORREF, FALSE, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, TRUE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAK, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, ClientToScreen, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC, PtInRect, SelectObject,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, GetThreadDesktop, GetUserObjectInformationW,
    OpenInputDesktop, UOI_NAME,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, VIRTUAL_KEY, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, EnumWindows, GWL_EXSTYLE, GetCursorPos, GetWindowLongW, GetWindowRect, IsChild,
    IsIconic, IsWindowVisible, KillTimer, SW_HIDE, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetTimer, SetWindowPos, ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WM_CANCELMODE,
    WM_CAPTURECHANGED, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCDESTROY, WM_TIMER, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{BOOL, w};

use super::{DragStep, WindowEventSignal};
use crate::drag_look::{GROWS_FOR, Look, Pixel, eased};

/// The number of our timer among those of the window.
const TIMER: usize = 0x6477;
const TICK_MS: u32 = 10;
/// The top bars under the pointer are told where it is this often.
const TELL_EVERY: Duration = Duration::from_millis(12);
/// The button is up and nobody said so.
const LOST_BUTTON: Duration = Duration::from_millis(150);
const FADES_FOR: Duration = Duration::from_millis(130);
/// The picture never stays longer than this where the tab was dropped.
const LONGEST_WAIT: Duration = Duration::from_secs(3);

/// What the pointer does goes to the window from where the tab comes.
type Tell = Rc<dyn Fn(WindowEventSignal)>;

/// The small window: its pixels, and the place of the pointer in it.
struct Card {
    window: HWND,
    canvas: HDC,
    bitmap: HBITMAP,
    pixels: *mut Pixel,
    size: SIZE,
    hot: (i32, i32),
}

impl Card {
    fn new(look: &Look) -> Option<Self> {
        let ((width, height), hot) = (look.size(), look.hot());
        // SAFETY: plain calls. What was made is given back by `Drop`, also when a later step fails.
        unsafe {
            let style = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
            let window =
                CreateWindowExW(style, w!("STATIC"), None, WS_POPUP, 0, 0, width, height, None, None, None, None)
                    .inspect_err(|e| tracing::warn!("a dragged tab has no picture: {e}"))
                    .ok()?;
            let canvas = CreateCompatibleDC(None);
            let mut card = Self {
                window,
                canvas,
                bitmap: HBITMAP::default(),
                pixels: std::ptr::null_mut(),
                size: SIZE { cx: width, cy: height },
                hot,
            };
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            card.bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            card.pixels = bits.cast();
            SelectObject(canvas, card.bitmap.into());
            (!card.pixels.is_null()).then_some(card)
        }
    }

    fn paint(&mut self, look: &Look, grown: f32) {
        // SAFETY: the bitmap has exactly this many pixels, and nothing else uses them now.
        let pixels = unsafe { std::slice::from_raw_parts_mut(self.pixels, (self.size.cx * self.size.cy) as usize) };
        look.draw(grown, pixels);
    }

    /// Show what was painted at `at`, with `share` of 255 of its opacity.
    fn show(&self, at: POINT, share: u8) {
        let place = POINT { x: at.x - self.hot.0, y: at.y - self.hot.1 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            SourceConstantAlpha: share,
            AlphaFormat: AC_SRC_ALPHA as u8,
            ..Default::default()
        };
        // SAFETY: our own live window, canvas and values for the time of the call.
        unsafe {
            let _ = UpdateLayeredWindow(
                self.window,
                None,
                Some(&place),
                Some(&self.size),
                Some(self.canvas),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
        self.put(at);
    }

    fn put(&self, at: POINT) {
        let (x, y) = (at.x - self.hot.0, at.y - self.hot.1);
        // SAFETY: our own live window.
        unsafe {
            let _ = SetWindowPos(
                self.window,
                None,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    fn hide(&self) {
        // SAFETY: our own live window.
        unsafe {
            let _ = ShowWindow(self.window, SW_HIDE);
        }
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        // SAFETY: all of them are ours, on the thread that made them.
        unsafe {
            let _ = DestroyWindow(self.window);
            let _ = DeleteDC(self.canvas);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

struct Drag {
    /// The window from where the tab comes.
    owner: HWND,
    tell: Tell,
    look: Look,
    card: Card,
    /// Where the pointer is on the screen.
    at: POINT,
    /// The window goes along, held at this place: it has only this tab.
    grip: Option<(i32, i32)>,
    /// Over the strip of a window: the tab alone.
    over: bool,
    /// From how much to how much it grows, and since when.
    grows: (f32, f32, Instant),
    painted: f32,
    /// Whether the pointer can be asked for, see [`sees_input`].
    polls: bool,
    /// Nobody else has the pointer, but the window lost it: the next tick takes it again.
    lost_pointer: bool,
    button_up: Option<Instant>,
    told: Instant,
    untold: bool,
    /// It was dropped, and stays where it is until then.
    dropped: Option<Instant>,
    fades: Option<Instant>,
}

thread_local! {
    /// There is one pointer.
    static DRAG: RefCell<Option<Drag>> = const { RefCell::new(None) };
}

fn hwnd_of(window: &Window) -> HWND {
    HWND(window.hwnd() as _)
}

/// Whether the desktop of this thread is the one on the screen. Elsewhere (the lock screen, a test that
/// nobody should see) the pointer and its button say nothing about our windows.
fn sees_input() -> bool {
    fn name(desktop: HANDLE) -> Option<[u16; 64]> {
        let mut name = [0u16; 64];
        // SAFETY: a live handle and a buffer of the size that is said.
        unsafe {
            GetUserObjectInformationW(
                desktop,
                UOI_NAME,
                Some(name.as_mut_ptr().cast()),
                size_of_val(&name) as u32,
                None,
            )
            .ok()?;
        }
        Some(name)
    }
    // SAFETY: plain queries. The handle of the thread needs no end, the other one gets it.
    unsafe {
        let Ok(input) = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS) else { return false };
        let shown = name(HANDLE(input.0));
        let _ = CloseDesktop(input);
        let ours = GetThreadDesktop(GetCurrentThreadId()).ok().and_then(|desktop| name(HANDLE(desktop.0)));
        shown.is_some() && shown == ours
    }
}

fn is_down(key: VIRTUAL_KEY) -> bool {
    // SAFETY: only reads the state of the keyboard and the mouse.
    unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
}

/// Take over the pointer for a tab of `window`, which is at `at` on the screen. `grip`: it is the only tab, so
/// the window goes along, held at this place: from the first move on, or from [`bring_dragged_window`].
/// `still`: nothing grows. False when that isn't possible, and then nothing changed.
pub fn follow_pointer(
    window: &Window,
    look: Look,
    at: (i32, i32),
    grip: Option<(i32, i32)>,
    still: bool,
    tell: Rc<dyn Fn(WindowEventSignal)>,
) -> bool {
    // The picture of the last one can still be there, with the timer of its window.
    let_go_of_pointer(false);
    let (owner, at) = (hwnd_of(window), POINT { x: at.0, y: at.1 });
    let Some(mut card) = Card::new(&look) else { return false };
    // SAFETY: our live top-level window on the UI thread.
    unsafe {
        let _ = ReleaseCapture();
        SetCapture(owner);
        SetTimer(Some(owner), TIMER, TICK_MS, None);
    }
    let now = Instant::now();
    let started = if still { now.checked_sub(GROWS_FOR).unwrap_or(now) } else { now };
    if grip.is_none() {
        card.paint(&look, if still { 1.0 } else { 0.0 });
        card.show(at, 255);
    }
    let drag = Drag {
        owner,
        tell,
        look,
        card,
        at,
        grip,
        over: false,
        grows: (0.0, 1.0, started),
        painted: if still { 1.0 } else { 0.0 },
        polls: sees_input(),
        lost_pointer: false,
        button_up: None,
        told: now,
        untold: true,
        dropped: None,
        fades: None,
    };
    DRAG.with_borrow_mut(|slot| *slot = Some(drag));
    true
}

/// A window that goes along comes under the pointer now.
pub fn bring_dragged_window() {
    let window = DRAG.with_borrow(|slot| {
        let drag = slot.as_ref().filter(|drag| !drag.over)?;
        Some((drag.owner, drag.at, drag.grip?))
    });
    if let Some((owner, at, grip)) = window {
        put_window(owner, at, grip);
    }
}

/// The picture of the page came.
pub fn show_dragged_page(page: &RgbImage) {
    DRAG.with_borrow_mut(|slot| {
        if let Some(drag) = slot {
            drag.look.show_page(page);
            drag.painted = -1.0;
        }
    });
}

/// The tab came over the strip of a window, or left it.
pub fn drag_is_over(over: bool) {
    let moved = DRAG.with_borrow_mut(|slot| {
        let drag = slot.as_mut().filter(|drag| drag.over != over)?;
        drag.over = over;
        let now = Instant::now();
        drag.grows = (drag.grown(now), if over { 0.0 } else { 1.0 }, now);
        drag.grip.map(|grip| (drag.owner, drag.at, grip, over))
    });
    // Without the borrow: the system answers these with messages to the window.
    if let Some((owner, at, grip, over)) = moved {
        if !over {
            put_window(owner, at, grip);
        }
        cloak(owner, over);
        DRAG.with_borrow_mut(|slot| {
            if let Some(drag) = slot {
                if over {
                    drag.card.paint(&drag.look, 0.0);
                    drag.card.show(drag.at, 255);
                } else {
                    drag.card.hide();
                }
            }
        });
    }
}

/// It is over. `waits`: the picture stays where the tab was dropped, until [`fade_dragged`].
pub fn let_go_of_pointer(waits: bool) {
    let ended = DRAG.with_borrow_mut(|slot| {
        let drag = slot.as_mut()?;
        let owner = drag.owner;
        let alone = drag.grip.is_some();
        if waits && !alone {
            drag.dropped.get_or_insert_with(Instant::now);
            return Some((owner, false, None));
        }
        Some((owner, alone, slot.take()))
    });
    let Some((owner, alone, drag)) = ended else { return };
    // SAFETY: our live window; the capture is only given back while it is ours.
    unsafe {
        if GetCapture() == owner {
            let _ = ReleaseCapture();
        }
        if drag.is_some() {
            let _ = KillTimer(Some(owner), TIMER);
        }
    }
    drop(drag);
    if alone {
        cloak(owner, false);
    }
}

/// The window that the tab got is there: the picture makes room for it.
pub fn fade_dragged() {
    DRAG.with_borrow_mut(|slot| {
        if let Some(drag) = slot.as_mut().filter(|drag| drag.dropped.is_some()) {
            drag.fades.get_or_insert_with(Instant::now);
        }
    });
}

/// Out of sight and still there: a hidden window would lose the pointer.
fn cloak(window: HWND, on: bool) {
    let on = BOOL::from(on);
    // SAFETY: a window of ours, and a value that lives as long as the call.
    let done =
        unsafe { DwmSetWindowAttribute(window, DWMWA_CLOAK, std::ptr::from_ref(&on).cast(), size_of::<BOOL>() as u32) };
    if let Err(e) = done {
        tracing::debug!("a dragged window stays in sight: {e}");
    }
}

fn put_window(window: HWND, at: POINT, grip: (i32, i32)) {
    let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
    // SAFETY: a live window of ours.
    unsafe {
        let _ = SetWindowPos(window, None, at.x - grip.0, at.y - grip.1, 0, 0, flags);
    }
}

impl Drag {
    fn grown(&self, now: Instant) -> f32 {
        let (from, to, since) = self.grows;
        from + (to - from) * eased(now.saturating_duration_since(since))
    }

    /// The picture as it has to be now.
    fn refresh(&mut self, now: Instant) {
        if self.grip.is_some() {
            return; // the window itself, or the tab as it was painted
        }
        let grown = self.grown(now);
        let share = self.fades.map_or(255, |since| {
            let left = 1.0 - now.saturating_duration_since(since).as_secs_f32() / FADES_FOR.as_secs_f32();
            (left.clamp(0.0, 1.0) * 255.0) as u8
        });
        if (grown - self.painted).abs() > f32::EPSILON {
            self.card.paint(&self.look, grown);
            self.painted = grown;
            self.card.show(self.at, share);
        } else if self.fades.is_some() {
            self.card.show(self.at, share);
        }
    }
}

/// What to do once nothing is borrowed any more: a window that moves gets messages itself.
enum Then {
    Nothing,
    Move(HWND, POINT, (i32, i32)),
    Tell(Tell, DragStep, POINT),
    End(HWND),
}

/// The pointer is at `at`.
fn pointer_at(at: POINT) {
    let now = Instant::now();
    let (moves, tells) = DRAG.with_borrow_mut(|slot| {
        let Some(drag) = slot.as_mut().filter(|drag| drag.dropped.is_none()) else {
            return (Then::Nothing, Then::Nothing);
        };
        let moved = drag.at != at;
        drag.at = at;
        drag.untold |= moved;
        let moves = match drag.grip {
            Some(grip) if !drag.over && moved => Then::Move(drag.owner, at, grip),
            _ => {
                if moved {
                    drag.card.put(at);
                }
                Then::Nothing
            }
        };
        if !drag.untold || now.saturating_duration_since(drag.told) < TELL_EVERY {
            return (moves, Then::Nothing);
        }
        (drag.told, drag.untold) = (now, false);
        (moves, Then::Tell(Rc::clone(&drag.tell), DragStep::Move, at))
    });
    run(moves);
    run(tells);
}

fn run(then: Then) {
    match then {
        Then::Nothing => {}
        Then::Move(window, at, grip) => put_window(window, at, grip),
        Then::Tell(tell, step, at) => tell(WindowEventSignal::Dragged(step, (at.x, at.y))),
        Then::End(owner) => {
            // SAFETY: our own timer.
            unsafe {
                let _ = KillTimer(Some(owner), TIMER);
            }
            let drag = DRAG.with_borrow_mut(Option::take);
            if drag.is_some_and(|drag| drag.grip.is_some()) {
                cloak(owner, false);
            }
        }
    }
}

/// The button was let go, or the person thought better of it. The answer is [`let_go_of_pointer`].
fn finish(step: DragStep, at: Option<POINT>) {
    let then = DRAG.with_borrow_mut(|slot| {
        let Some(drag) = slot.as_mut().filter(|drag| drag.dropped.is_none()) else { return Then::Nothing };
        drag.at = at.unwrap_or(drag.at);
        drag.dropped = Some(Instant::now());
        Then::Tell(Rc::clone(&drag.tell), step, drag.at)
    });
    run(then);
}

/// `owner` lost the pointer to the window `to`, or to none. The views of the top bar and of the pages are in
/// other processes, and one of them can let it go for all of the window.
fn lost_pointer(owner: HWND, to: HWND) {
    // SAFETY: a plain query. A window that ended meanwhile is no child.
    let is_ours = to.is_invalid() || unsafe { IsChild(owner, to) }.as_bool();
    if to == owner {
        return;
    }
    if !is_ours {
        return finish(DragStep::Cancel, None);
    }
    DRAG.with_borrow_mut(|slot| {
        if let Some(drag) = slot.as_mut().filter(|drag| drag.dropped.is_none()) {
            drag.lost_pointer = true;
        }
    });
}

fn tick() {
    let now = Instant::now();
    let again = DRAG.with_borrow_mut(|slot| {
        let drag = slot.as_mut().filter(|drag| drag.dropped.is_none())?;
        std::mem::take(&mut drag.lost_pointer).then_some(drag.owner)
    });
    if let Some(owner) = again {
        // SAFETY: our live window. Windows wants this to be done after the message that told of it.
        unsafe {
            SetCapture(owner);
        }
    }
    let (polls, then) = DRAG.with_borrow_mut(|slot| {
        let Some(drag) = slot else { return (false, Then::Nothing) };
        let is_over =
            |since: Option<Instant>, limit: Duration| since.is_some_and(|at| now.saturating_duration_since(at) > limit);
        if is_over(drag.fades, FADES_FOR) || is_over(drag.dropped, LONGEST_WAIT) {
            return (false, Then::End(drag.owner));
        }
        drag.refresh(now);
        (drag.polls && drag.dropped.is_none(), Then::Nothing)
    });
    run(then);
    if !polls {
        // A move that came too soon after the last one.
        if let Some(at) = DRAG.with_borrow(|slot| slot.as_ref().filter(|drag| drag.untold).map(|drag| drag.at)) {
            pointer_at(at);
        }
        return;
    }
    let mut at = POINT::default();
    // SAFETY: a plain query.
    if unsafe { GetCursorPos(&mut at) }.is_ok() {
        pointer_at(at);
    }
    // Which of the two it is depends on the hand of the person.
    let held = is_down(VK_LBUTTON) || is_down(VK_RBUTTON);
    let lost = DRAG.with_borrow_mut(|slot| {
        slot.as_mut().is_some_and(|drag| {
            drag.button_up = if held { None } else { drag.button_up.or(Some(now)) };
            drag.button_up.is_some_and(|since| now.saturating_duration_since(since) > LOST_BUTTON)
        })
    });
    if is_down(VK_ESCAPE) {
        finish(DragStep::Cancel, None);
    } else if lost {
        // On the lock screen no button is down either: nobody dropped the tab there.
        finish(if sees_input() { DragStep::Drop } else { DragStep::Cancel }, None);
    }
}

/// Messages of `window` while a tab of it is dragged. None: they are not for us.
pub(super) fn on_message(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let is_ours =
        DRAG.with(|slot| slot.try_borrow().is_ok_and(|slot| slot.as_ref().is_some_and(|drag| drag.owner == window)));
    if !is_ours {
        return None;
    }
    let place = || {
        let mut at =
            POINT { x: (lparam.0 & 0xffff) as u16 as i16 as i32, y: ((lparam.0 >> 16) & 0xffff) as u16 as i16 as i32 };
        // SAFETY: a live window of ours.
        unsafe {
            let _ = ClientToScreen(window, &mut at);
        }
        at
    };
    match msg {
        WM_MOUSEMOVE => pointer_at(place()),
        WM_LBUTTONUP => finish(DragStep::Drop, Some(place())),
        WM_KEYDOWN if wparam.0 == usize::from(VK_ESCAPE.0) => finish(DragStep::Cancel, None),
        // Another window took over, or the screen was locked.
        WM_CANCELMODE => finish(DragStep::Cancel, None),
        WM_CAPTURECHANGED => {
            lost_pointer(window, HWND(lparam.0 as _));
            return None;
        }
        WM_TIMER if wparam.0 == TIMER => tick(),
        WM_NCDESTROY => {
            drop(DRAG.with_borrow_mut(Option::take));
            return None;
        }
        _ => return None,
    }
    Some(LRESULT(0))
}

/// Whether `window` is what a person sees at this place on the screen, in physical pixels. `except`: a window
/// that goes along with the pointer.
pub fn is_seen_at(window: &Window, (x, y): (f64, f64), except: Option<&Window>) -> bool {
    let at = POINT { x: x as i32, y: y as i32 };
    let mut search = Search { wanted: hwnd_of(window), except: except.map(hwnd_of), at, found: false };
    // SAFETY: `look_at` gets the value that lives here, only during this call. The system goes from the front
    // to the back through a list of its own, so windows that come and go meanwhile change nothing. It says
    // "failed" when `look_at` ended it.
    unsafe {
        let _ = EnumWindows(Some(look_at), LPARAM(std::ptr::from_mut(&mut search) as isize));
    }
    search.found
}

struct Search {
    wanted: HWND,
    except: Option<HWND>,
    at: POINT,
    found: bool,
}

/// Goes on until the first window that a person sees there.
unsafe extern "system" fn look_at(candidate: HWND, search: LPARAM) -> BOOL {
    // SAFETY: from `is_seen_at`, which waits for us.
    let search = unsafe { &mut *(search.0 as *mut Search) };
    if Some(candidate) == search.except || !is_shown_at(candidate, search.at) {
        return TRUE;
    }
    search.found = candidate == search.wanted;
    FALSE
}

fn is_shown_at(window: HWND, at: POINT) -> bool {
    // SAFETY: plain queries. A window that ended meanwhile gives errors.
    unsafe {
        let through = GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT.0 != 0;
        if through || !IsWindowVisible(window).as_bool() || IsIconic(window).as_bool() {
            return false;
        }
        // Without the edges that nobody sees.
        let mut area = RECT::default();
        let place = std::ptr::from_mut(&mut area).cast();
        let seen = DwmGetWindowAttribute(window, DWMWA_EXTENDED_FRAME_BOUNDS, place, size_of::<RECT>() as u32);
        if seen.is_err() && GetWindowRect(window, &mut area).is_err() || !PtInRect(&area, at).as_bool() {
            return false;
        }
        let mut cloaked = 0u32;
        let place = std::ptr::from_mut(&mut cloaked).cast();
        let asked = DwmGetWindowAttribute(window, DWMWA_CLOAKED, place, size_of::<u32>() as u32);
        asked.is_err() || cloaked == 0
    }
}
