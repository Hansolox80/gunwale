//! A tab that the pointer holds, from one window to the next. The strip that it comes from sees every
//! move, also outside of its window: the system gives all of them to where the button went down. So
//! nothing here asks for the pointer by itself, and nothing of it is there between two drags.

use tao::dpi::{LogicalPosition, PhysicalPosition};
use tao::event_loop::EventLoopWindowTarget;
use tao::window::{Window, WindowId};

use super::{Browser, UserEvent};
use crate::platform::{self, Plate};
use crate::tabs::TabId;

/// Where the tab goes when the button is let go now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lands {
    /// Where it is. The strip takes care of its order by itself.
    Stays,
    OwnWindow,
    Into(WindowId),
    /// Not there: private tabs keep to their window, and other tabs don't go to a private one.
    Refused,
}

/// What is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Under {
    /// Another program, or nothing.
    Elsewhere,
    TheSame,
    /// Another window of ours, and whether it takes tabs.
    Ours(WindowId, bool),
}

/// `outside`: the pointer has left the strip by a clear distance. `leaves`: the tab may leave its window.
/// `alone`: nothing else is in that window.
pub fn lands(under: Under, outside: bool, leaves: bool, alone: bool) -> Lands {
    match under {
        Under::Ours(..) | Under::Elsewhere if !leaves => if outside { Lands::Refused } else { Lands::Stays },
        Under::Ours(id, true) => Lands::Into(id),
        Under::Ours(_, false) => Lands::Refused,
        _ if !outside => Lands::Stays,
        Under::TheSame if !leaves => Lands::Refused,
        Under::TheSame if alone => Lands::Stays,
        _ => Lands::OwnWindow,
    }
}

impl Lands {
    /// The name that the strip knows it by.
    pub fn name(self) -> &'static str {
        match self {
            Self::Stays => "stays",
            Self::OwnWindow => "own",
            Self::Into(_) => "into",
            Self::Refused => "refused",
        }
    }
}

/// The drag that goes on.
pub struct TabDrag {
    pub from: WindowId,
    pub tab: TabId,
    /// From the corner of a new window to the pointer, so that its tab is under it. In logical pixels.
    pub grab: (f64, f64),
    pub lands: Lands,
    /// The button was let go over this window: it says where in its strip.
    pub asked: Option<WindowId>,
    /// A small plate beside the pointer, while the tab would leave its window.
    plate: Option<Plate>,
}

/// How far the plate is from the pointer, which has to see what is under it.
const BESIDE: f64 = 14.0;

impl TabDrag {
    pub fn new(from: WindowId, tab: TabId, grab: (f64, f64)) -> Self {
        Self { from, tab, grab, lands: Lands::Stays, asked: None, plate: None }
    }

    /// Show the plate where the pointer is, or take it away.
    pub fn show_plate(&mut self, target: &EventLoopWindowTarget<UserEvent>, from: &Browser, at: PhysicalPosition<f64>) {
        if !matches!(self.lands, Lands::OwnWindow | Lands::Into(_)) {
            self.plate = None;
            return;
        }
        let beside = BESIDE * platform::scale_of(&from.views.window);
        let at = PhysicalPosition::new(at.x + beside, at.y + beside);
        if self.plate.is_none() {
            let title = from.tabs.get(self.tab).map(|t| t.title.clone()).filter(|title| !title.is_empty());
            let title = title.unwrap_or_else(|| crate::i18n::t(&from.config.language, "chrome.untitled"));
            // Without one, the cursor and the strips still say where the tab goes.
            self.plate = Plate::new(target, &from.views.window, &title, from.theme_colors());
        }
        if let Some(plate) = &self.plate {
            plate.show_at(at);
        }
    }

    pub fn hide_plate(&mut self) {
        self.plate = None;
    }

    /// Where a window goes that has the tab under the pointer.
    pub fn place(&self, from: &Browser, pointer: PhysicalPosition<f64>) -> PhysicalPosition<i32> {
        let scale = platform::scale_of(&from.views.window);
        let (x, y) = (pointer.x - self.grab.0 * scale, pointer.y - self.grab.1 * scale);
        PhysicalPosition::new(x.round() as i32, y.round() as i32)
    }
}

impl Browser {
    pub fn pointer(&self) -> Option<PhysicalPosition<f64>> {
        self.views.window.cursor_position().ok()
    }

    pub fn window(&self) -> &Window {
        &self.views.window
    }

    /// Tell the strip where its tab would land.
    pub fn show_drag(&self, lands: Lands) {
        self.views.eval_chrome(&format!("window.mb && window.mb.tabLands('{}');", lands.name()));
    }

    /// Show in the strip where a tab of another window would go. With `drop` the strip answers
    /// (`IpcMessage::TabDropHere`).
    pub fn show_drop(&self, pointer: PhysicalPosition<f64>, pinned: bool, drop: bool) {
        let corner = self.views.window.inner_position().unwrap_or_default().cast::<f64>();
        let inside = PhysicalPosition::new(pointer.x - corner.x, pointer.y - corner.y);
        let at: LogicalPosition<f64> = inside.to_logical(platform::scale_of(&self.views.window));
        let script = format!("window.mb && window.mb.tabOver({:.1}, {:.1}, {pinned}, {drop});", at.x, at.y);
        self.views.eval_chrome(&script);
    }

    pub fn hide_drop(&self) {
        self.views.eval_chrome("window.mb && window.mb.tabOver(null);");
    }

    pub fn is_pinned(&self, id: TabId) -> bool {
        self.tabs.get(id).is_some_and(|t| t.pinned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_lands_where_the_pointer_is() {
        // SAFETY: only compared with each other, never given to a window.
        let other = unsafe { WindowId::dummy() };
        let normal = |under, outside| lands(under, outside, true, false);
        assert_eq!(normal(Under::TheSame, false), Lands::Stays);
        assert_eq!(normal(Under::TheSame, true), Lands::OwnWindow, "over its own page");
        assert_eq!(normal(Under::Elsewhere, true), Lands::OwnWindow);
        assert_eq!(normal(Under::Elsewhere, false), Lands::Stays);
        // The other window can lie over the strip of the first.
        assert_eq!(normal(Under::Ours(other, true), false), Lands::Into(other));
        assert_eq!(normal(Under::Ours(other, false), true), Lands::Refused, "a private window, or one of a site");

        // The only tab of a window: the window itself goes, and not onto itself.
        assert_eq!(lands(Under::TheSame, true, true, true), Lands::Stays);
        assert_eq!(lands(Under::Elsewhere, true, true, true), Lands::OwnWindow);
        assert_eq!(lands(Under::Ours(other, true), true, true, true), Lands::Into(other));
    }

    #[test]
    fn a_private_tab_never_leaves_its_window() {
        // SAFETY: as above.
        let other = unsafe { WindowId::dummy() };
        for under in [Under::Elsewhere, Under::TheSame, Under::Ours(other, true), Under::Ours(other, false)] {
            for alone in [false, true] {
                assert_eq!(lands(under, true, false, alone), Lands::Refused);
                assert_eq!(lands(under, false, false, alone), Lands::Stays, "it can still change its place");
            }
        }
    }
}
