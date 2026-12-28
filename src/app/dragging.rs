//! A tab that is dragged away from its strip, where the program can follow the pointer
//! (`platform::FOLLOWS_DRAGS`). The top bar gives it up, with a picture of it. From then on this file
//! finds the window whose strip is under the pointer, lets that strip make room, and says where the tab
//! goes when the button is let go. `main.rs` has the windows and moves the tab ([`super::moving`]).

use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use image::RgbImage;
use tao::dpi::PhysicalPosition;
use tao::window::WindowId;

use super::moving::{MoveTo, Point};
use super::{Browser, UserEvent};
use crate::config::MotionLevel;
use crate::drag_look::{DrawnLook, Look};
use crate::pictures;
use crate::platform::{self, DragStep, WindowEventSignal};
use crate::tabs::{TabGroupId, TabId};
use crate::webview::SidebarSide;

/// A strip that has the tab over it lets it go this many CSS pixels later than it takes it.
const HOLDS_FOR: f64 = 24.0;
/// A picture of a page that was made for a drag that never came.
const PAGE_KEPT_FOR: Duration = Duration::from_secs(10);
/// A strip says where the tab goes that was dropped on it in some milliseconds. After this its last word counts.
const ANSWERS_IN: Duration = Duration::from_millis(500);
/// No side of a picture is longer.
const LONGEST_SIDE: u32 = 2048;

/// The tab of a window that the pointer has.
#[derive(Debug, Clone, Copy)]
struct Dragged {
    tab: TabId,
    pinned: bool,
    /// How far the pointer is from its front edge, in CSS pixels.
    grab: f64,
    /// Its window goes along: where that was, and whether it filled the screen.
    alone: Option<(PhysicalPosition<i32>, bool)>,
}

/// Where the strip of a window made room for the tab that is over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DropPlace {
    /// Its place among all tabs. None: at the end of its group.
    pub index: Option<usize>,
    pub group: Option<TabGroupId>,
}

/// What a window knows of a dragged tab, its own or one that is over it.
#[derive(Default)]
pub(super) struct Drag {
    dragged: Option<Dragged>,
    place: Option<DropPlace>,
    /// `place` is where the tab was dropped, and not only where it was a moment before.
    is_final: bool,
    /// The page of a tab that is about to leave the strip.
    page: Option<(TabId, RgbImage, Instant)>,
}

impl Browser {
    /// The tab moves away from the strip: have the picture of its page by the time it leaves.
    pub(super) fn prepare_drag(&mut self, id: TabId, width: u32, height: u32) {
        if !platform::FOLLOWS_DRAGS || !self.is_normal() {
            return;
        }
        let Some(view) = self.views.view(id) else { return };
        let size = (width.clamp(1, LONGEST_SIDE), height.clamp(1, LONGEST_SIDE));
        if let Some(card) = self.tabs.get(id).and_then(|tab| self.cards.of(id, &tab.url)) {
            // Smaller, and there at once.
            self.drag.page = pictures::for_drag(card, size).map(|page| (id, page, Instant::now()));
        }
        let (proxy, window) = (self.proxy.clone(), self.window_id());
        let done = move |file: Option<Vec<u8>>| {
            let Some(file) = file else { return };
            // Reading it takes longer than the pointer needs to its next place.
            let read = std::thread::Builder::new().name("drag-picture".into()).spawn(move || {
                if let Some(picture) = pictures::for_drag(&file, size) {
                    let _ = proxy.send_event(UserEvent::DragPicture { window, tab: id, picture });
                }
            });
            if let Err(e) = read {
                tracing::warn!("a dragged tab has no picture of its page: {e}");
            }
        };
        platform::take_picture(view, false, Box::new(done));
    }

    pub(super) fn on_drag_picture(&mut self, tab: TabId, picture: RgbImage) {
        if self.drag.dragged.is_some_and(|dragged| dragged.tab == tab) {
            platform::show_dragged_page(&picture);
        } else {
            self.drag.page = Some((tab, picture, Instant::now()));
        }
    }

    /// Forget a picture that nobody needed. Returns when to look again.
    pub(super) fn tidy_drag(&mut self, now: Instant) -> Option<Instant> {
        let at = self.drag.page.as_ref()?.2 + PAGE_KEPT_FOR;
        if now < at {
            return Some(at);
        }
        self.drag.page = None;
        None
    }

    /// The top bar lets go of a tab at `x`, `y`, in its own CSS pixels.
    pub(super) fn start_drag(&mut self, id: TabId, (x, y): (f64, f64), alone: bool, look: &DrawnLook) {
        let started = self.follow_drag(id, (x, y), alone, look);
        if started.is_none() {
            self.end_drag();
            if alone {
                self.views.start_drag();
            }
        }
    }

    fn follow_drag(&mut self, id: TabId, place: (f64, f64), alone: bool, look: &DrawnLook) -> Option<()> {
        let pinned = self.tabs.get(id).filter(|_| self.is_normal())?.pinned;
        let drawn = Look::read(look)?;
        self.hide_overlay();
        let window = &self.views.window;
        let (scale, origin) = (window.scale_factor(), window.inner_position().ok()?);
        let on_screen = |x: f64, y: f64| (origin.x + (x * scale).round() as i32, origin.y + (y * scale).round() as i32);
        let at = on_screen(place.0, place.1);
        let grab = if look.grab.is_finite() { look.grab.clamp(0.0, 400.0) } else { 0.0 };
        let mut dragged = Dragged { tab: id, pinned, grab, alone: None };
        let was_large = alone && window.is_maximized();
        let grip = match alone {
            false => None,
            true if was_large => Some(super::moving::tab_in_window(grab, scale)),
            true => window.outer_position().ok().map(|home| (at.0 - home.x, at.1 - home.y)),
        };
        if alone && grip.is_none() {
            return None;
        }
        let still = self.energy_saver_active()
            || matches!(self.config.appearance.motion, MotionLevel::Reduced | MotionLevel::Off);
        let (proxy, from) = (self.proxy.clone(), self.window_id());
        let tell = move |signal: WindowEventSignal| {
            let _ = proxy.send_event(UserEvent::WindowSignal { window: from, signal });
        };
        platform::follow_pointer(window, drawn, at, grip, still, Rc::new(tell)).then_some(())?;
        if alone {
            // Not before: a window that can't go along stays as it is.
            if was_large {
                window.set_maximized(false);
            }
            // Where it goes back to, and where it is when it no longer fills the screen.
            let Ok(home) = window.outer_position() else {
                platform::let_go_of_pointer(false);
                window.set_maximized(was_large);
                return None;
            };
            dragged.alone = Some((home, was_large));
            platform::bring_dragged_window();
        }
        self.drag.dragged = Some(dragged);
        if let Some((_, page, _)) = self.drag.page.take().filter(|(tab, ..)| *tab == id) {
            platform::show_dragged_page(&page);
        }
        Some(())
    }

    /// The strip under the pointer made room there. `last`: the tab was dropped.
    pub(super) fn on_drop_place(&mut self, index: Option<usize>, group: Option<TabGroupId>, last: bool) {
        self.drag.place = Some(DropPlace { index, group });
        self.drag.is_final |= last;
    }

    /// The tab that the pointer has, as long as it is open.
    fn dragged(&self) -> Option<Dragged> {
        self.drag.dragged.filter(|dragged| self.tabs.get(dragged.tab).is_some())
    }

    fn is_dragged_alone(&self) -> bool {
        self.drag.dragged.is_some_and(|dragged| dragged.alone.is_some())
    }

    /// How far the pointer is from the front edge of the tab that this window lost.
    pub(super) fn grab(&self) -> Option<f64> {
        self.drag.dragged.map(|dragged| dragged.grab)
    }

    /// Whether the strip of this window is what a person sees at `at`. `holds`: it has the tab over it.
    fn has_strip_at(&self, at: Point, holds: bool, except: Option<&Self>) -> bool {
        let window = &self.views.window;
        if !self.is_normal() || self.full_screen.is_on() || window.is_minimized() {
            return false;
        }
        let (Some((x, y)), layout) = (self.in_window(at), self.layout()) else { return false };
        let size = window.inner_size().to_logical::<f64>(window.scale_factor());
        let more = if holds { HOLDS_FOR } else { 0.0 };
        let is_in = |at: f64, from: f64, to: f64| at >= from - more && at < to + more;
        let side = f64::from(layout.sidebar_width);
        let in_strip = match layout.sidebar_side {
            SidebarSide::None => is_in(x, 0.0, size.width) && is_in(y, 0.0, f64::from(self.look().drag_height())),
            SidebarSide::Left => is_in(x, 0.0, side) && is_in(y, 0.0, size.height),
            SidebarSide::Right => is_in(x, size.width - side, size.width) && is_in(y, 0.0, size.height),
        };
        in_strip && platform::is_seen_at(window, at, except.map(|b| &b.views.window))
    }

    /// The strip makes room, and answers with the place. `last`: the tab is dropped there, and the answer
    /// decides ([`Drag::is_final`]).
    fn tab_over(&self, dragged: Dragged, at: Point, last: bool) {
        let Some((x, y)) = self.in_window(at) else { return };
        let tab = serde_json::json!({
            "id": dragged.tab, "x": x, "y": y, "grab": dragged.grab, "pinned": dragged.pinned, "last": last,
        });
        self.views.eval_chrome(&format!("window.mb && window.mb.tabOver({tab});"));
    }

    fn tab_left(&mut self) {
        (self.drag.place, self.drag.is_final) = (None, false);
        self.views.eval_chrome("window.mb && window.mb.tabLeft();");
    }

    /// The tab was dropped on the strip, and the next state has it there.
    pub(super) fn tab_dropped(&self) {
        self.views.eval_chrome("window.mb && window.mb.tabDropped();");
    }

    /// The tab is in the strip again, where it was or where it was dropped.
    pub(super) fn end_drag(&mut self) {
        (self.drag.dragged, self.drag.page) = (None, None);
        self.views.eval_chrome("window.mb && window.mb.tabDragEnded();");
    }

    /// A window that went along with its only tab goes back to where it was.
    fn return_home(&self) {
        if let Some((home, was_large)) = self.drag.dragged.and_then(|dragged| dragged.alone) {
            self.views.window.set_outer_position(home);
            self.views.window.set_maximized(was_large);
        }
    }

    /// Dropped on the strip from where it came.
    fn put_back(&mut self, tab: TabId, place: DropPlace) {
        self.tab_dropped();
        let group = self.tabs.get(tab).and_then(|t| t.group_id);
        match place {
            DropPlace { index: Some(index), group: to } if to == group => {
                self.tabs.move_tab(tab, index);
            }
            DropPlace { index, group: to } => {
                self.tabs.move_tab_to_group(tab, to, index);
            }
        }
        self.mark_changed();
        self.flush();
    }
}

/// A dragged tab between the windows.
#[derive(Default)]
pub struct Drags {
    /// The window from where it comes, and the one whose strip has it.
    from: Option<WindowId>,
    over: Option<WindowId>,
    /// The picture of the tab stays until this window shows it.
    waits_for: Option<WindowId>,
    /// The button is up, and the strip under it has to say where the tab goes.
    asked: Option<Asked>,
    /// Tabs that go to another window now.
    dropped: Vec<Dropped>,
}

/// A tab of `from` was dropped at `at`, on the strip of [`Drags::over`]. Its answer comes until then.
struct Asked {
    from: WindowId,
    at: Point,
    until: Instant,
}

/// A tab that goes to another window.
pub struct Dropped {
    pub from: WindowId,
    pub tab: TabId,
    pub to: MoveTo,
    pub at: Point,
    pub place: Option<DropPlace>,
}

impl Drags {
    /// The pointer that has a tab of `from` is at `at`.
    pub fn step(&mut self, windows: &mut HashMap<WindowId, Browser>, from: WindowId, step: DragStep, at: (i32, i32)) {
        if let Some(asked) = self.asked.take() {
            // The next drag is here already.
            self.settle(windows, asked.from, asked.at);
        }
        self.from = Some(from);
        let at = (f64::from(at.0), f64::from(at.1));
        let Some(source) = windows.get(&from) else { return };
        let Some(dragged) = source.dragged().filter(|_| step != DragStep::Cancel) else {
            return self.give_up(windows, from);
        };
        // A window that goes along covers the others, and has no strip for its own tab.
        let along = source.is_dragged_alone().then_some(source);
        let is_there = |(id, b): &(&WindowId, &Browser)| {
            (**id != from || along.is_none()) && b.has_strip_at(at, self.over == Some(**id), along)
        };
        let there = windows.iter().find(is_there).map(|(id, _)| *id);
        if there != self.over {
            self.leave(windows, there);
            platform::drag_is_over(there.is_some());
        }
        let is_dropped = step == DragStep::Drop;
        match there.and_then(|id| windows.get_mut(&id)) {
            Some(over) => {
                over.drag.is_final = false;
                over.tab_over(dragged, at, is_dropped);
                if is_dropped {
                    // What it said until now is about where the pointer was before.
                    self.asked = Some(Asked { from, at, until: Instant::now() + ANSWERS_IN });
                }
            }
            None if is_dropped => self.settle(windows, from, at),
            None => {}
        }
    }

    /// The tab stays where it was.
    fn give_up(&mut self, windows: &mut HashMap<WindowId, Browser>, from: WindowId) {
        self.leave(windows, None);
        platform::let_go_of_pointer(false);
        if let Some(source) = windows.get_mut(&from) {
            source.return_home();
            source.end_drag();
        }
    }

    /// A tab of `from` was dropped at `at`, on the strip of `over` or where none is.
    fn settle(&mut self, windows: &mut HashMap<WindowId, Browser>, from: WindowId, at: Point) {
        let Some(dragged) = windows.get(&from).and_then(Browser::dragged) else {
            // The page closed its tab meanwhile, or the window did.
            return self.give_up(windows, from);
        };
        let there = self.over.take().filter(|id| windows.contains_key(id));
        let over = there.and_then(|id| windows.get(&id));
        let place = over.and_then(|b| b.drag.place);
        let to = over.map_or(MoveTo::NewWindow, |b| MoveTo::Window(b.number()));
        let Some(source) = windows.get_mut(&from) else { return };
        if there == Some(from) {
            platform::let_go_of_pointer(false);
            source.drag.place = None;
            if let Some(place) = place {
                source.put_back(dragged.tab, place);
            }
            source.end_drag();
        } else if there.is_none() && dragged.alone.is_some() {
            // The window is there already.
            platform::let_go_of_pointer(false);
            source.end_drag();
            if source.is_at_the_top(at) {
                source.views.window.set_maximized(true);
            }
            source.focus_active();
        } else {
            if to == MoveTo::NewWindow {
                platform::let_go_of_pointer(true);
            }
            self.dropped.push(Dropped { from, tab: dragged.tab, to, at, place });
        }
    }

    /// The next tab that goes to another window, once its strip has answered. [`landed`](Self::landed) comes
    /// after it.
    pub fn next(&mut self, windows: &mut HashMap<WindowId, Browser>) -> Option<Dropped> {
        let strip = self.over.and_then(|id| windows.get(&id));
        let is_answered = strip.is_none_or(|b| b.drag.is_final);
        if let Some(asked) = self.asked.take_if(|asked| is_answered || Instant::now() >= asked.until) {
            self.settle(windows, asked.from, asked.at);
        }
        self.dropped.pop()
    }

    /// When to come back for an answer that doesn't come.
    pub fn wake_at(&self) -> Option<Instant> {
        self.asked.as_ref().map(|asked| asked.until)
    }

    fn leave(&mut self, windows: &mut HashMap<WindowId, Browser>, to: Option<WindowId>) {
        if let Some(left) = std::mem::replace(&mut self.over, to).and_then(|id| windows.get_mut(&id)) {
            left.tab_left();
        }
    }

    /// The tab went to `there`, or nowhere when no window could open.
    pub fn landed(
        &mut self,
        windows: &mut HashMap<WindowId, Browser>,
        from: WindowId,
        to: MoveTo,
        there: Option<WindowId>,
    ) {
        let is_refused = there.is_none();
        self.waits_for = there.filter(|_| to == MoveTo::NewWindow);
        if let Some(there) = there.and_then(|id| windows.get_mut(&id)) {
            there.drag.place = None;
        } else if let Some(strip) = windows.values_mut().find(|b| to == MoveTo::Window(b.number())) {
            // It made room for nothing.
            strip.tab_left();
        }
        let source = windows.get_mut(&from);
        // A window that went along and closes now stays out of sight.
        let closes = source.as_ref().is_some_and(|b| b.exit_requested());
        if self.waits_for.is_none() && !closes {
            platform::let_go_of_pointer(false);
        }
        if let Some(source) = source {
            if is_refused {
                source.return_home();
            }
            source.end_drag();
        }
    }

    /// Called after each round of events.
    pub fn after_events(&mut self, windows: &mut HashMap<WindowId, Browser>) {
        if self.over.is_some() && self.from.is_some_and(|id| !windows.contains_key(&id)) {
            // It closed while its tab was over the strip of another one.
            self.asked = None;
            self.leave(windows, None);
        }
        if self.waits_for.is_some_and(|id| windows.get(&id).is_none_or(Browser::is_drawn)) {
            self.waits_for = None;
            platform::fade_dragged();
        }
    }
}
