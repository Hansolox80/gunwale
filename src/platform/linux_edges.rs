//! The edges of our window, which has no frame: there the mouse makes it larger or smaller.
//!
//! `tao` does that for the window itself, but the pages reach the edges, and WebKit keeps every press over a
//! page: nothing of it came to the window, which could not be resized with the mouse at all. So four strips lie
//! over the edges, as GTK has them for its own windows. They take the mouse and draw nothing, and what they get
//! is the window's.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::gdk;
use gtk::prelude::*;

/// How wide they are. `tao` looks for an edge in 5 pixels, and the scroll bar of a page needs the rest.
const WIDE: i32 = 4;

/// Left, right, top and bottom in a window of this size.
fn strips(width: i32, height: i32) -> [(i32, i32, i32, i32); 4] {
    let (w, h) = (width.max(WIDE), height.max(WIDE));
    [(0, 0, WIDE, h), (w - WIDE, 0, WIDE, h), (0, 0, w, WIDE), (0, h - WIDE, w, WIDE)]
}

/// A window that fills the screen has no edges to take: there they would only be in the way.
fn has_edges(state: gdk::WindowState) -> bool {
    !state.intersects(gdk::WindowState::MAXIMIZED | gdk::WindowState::FULLSCREEN)
}

pub fn take_the_mouse(window: &gtk::ApplicationWindow) {
    let all: Rc<RefCell<Vec<gdk::Window>>> = Rc::default();
    let make = {
        let all = Rc::clone(&all);
        move |window: &gtk::ApplicationWindow| {
            let Some(parent) = window.window() else { return };
            for (x, y, width, height) in strips(window.allocated_width(), window.allocated_height()) {
                let strip = gdk::Window::new(
                    Some(&parent),
                    &gdk::WindowAttr {
                        event_mask: gdk::EventMask::POINTER_MOTION_MASK | gdk::EventMask::BUTTON_PRESS_MASK | gdk::EventMask::TOUCH_MASK,
                        x: Some(x),
                        y: Some(y),
                        width,
                        height,
                        wclass: gdk::WindowWindowClass::InputOnly,
                        window_type: gdk::WindowType::Child,
                        ..Default::default()
                    },
                );
                window.register_window(&strip);
                all.borrow_mut().push(strip);
            }
            show(&all.borrow(), has_edges(parent.state()));
        }
    };
    if window.is_realized() {
        make(window);
    } else {
        window.connect_realize(make);
    }
    let of_size = Rc::clone(&all);
    window.connect_size_allocate(move |_, size| {
        for (strip, (x, y, width, height)) in of_size.borrow().iter().zip(strips(size.width(), size.height())) {
            strip.move_resize(x, y, width, height);
        }
    });
    let of_state = Rc::clone(&all);
    window.connect_window_state_event(move |_, event| {
        show(&of_state.borrow(), has_edges(event.new_window_state()));
        gtk::glib::Propagation::Proceed
    });
    window.connect_unrealize(move |window| {
        for strip in all.take() {
            window.unregister_window(&strip);
            strip.destroy();
            // That gave the only reference back, which `gtk` doesn't know: with a second time the program ends.
            std::mem::forget(strip);
        }
    });
}

fn show(strips: &[gdk::Window], on: bool) {
    for strip in strips {
        if on { strip.show() } else { strip.hide() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strips_are_around_the_window_and_leave_the_page_alone() {
        let all = strips(1280, 820);
        let inside = |x: i32, y: i32| all.iter().any(|(l, t, w, h)| (*l..l + w).contains(&x) && (*t..t + h).contains(&y));
        for (x, y) in [(0, 0), (3, 400), (1276, 400), (1279, 819), (600, 0), (600, 816)] {
            assert!(inside(x, y), "{x},{y}");
        }
        for (x, y) in [(4, 4), (1275, 815), (600, 400)] {
            assert!(!inside(x, y), "{x},{y}");
        }
        assert!(strips(0, 0).iter().all(|(x, y, w, h)| *x >= 0 && *y >= 0 && *w > 0 && *h > 0));
        assert!(has_edges(gdk::WindowState::FOCUSED));
        assert!(!has_edges(gdk::WindowState::MAXIMIZED | gdk::WindowState::FOCUSED) && !has_edges(gdk::WindowState::FULLSCREEN));
    }
}
