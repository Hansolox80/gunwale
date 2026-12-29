//! The narrow sidebar opens over the page while the pointer rests on it, like a drawer. The page keeps
//! its place and its size, so nothing in it is laid out again: the top bar has drawn the whole sidebar
//! under it, and the part of the page that covers it is left out, a little more with each picture.

use std::time::{Duration, Instant};

use crate::config::MotionLevel;

/// How long it opens or closes. The style sheet of the top bar has the same times for the New Tab page.
fn lasts(motion: MotionLevel, saves_energy: bool, opens: bool) -> Duration {
    let ms = match motion {
        _ if saves_energy => 0,
        MotionLevel::Smooth => [150, 185][usize::from(opens)],
        MotionLevel::Snappy => [95, 115][usize::from(opens)],
        // Its text fades in, nothing moves.
        MotionLevel::Reduced | MotionLevel::Off => 0,
    };
    Duration::from_millis(ms)
}

/// `cubic-bezier(0.22, 1, 0.36, 1)`: quick at first, and a long soft end.
fn ease(x: f64) -> f64 {
    let bezier = |a: f64, b: f64, t: f64| {
        let u = 1.0 - t;
        3.0 * u * u * t * a + 3.0 * u * t * t * b + t * t * t
    };
    if x <= 0.0 || x >= 1.0 {
        return x.clamp(0.0, 1.0);
    }
    // `x` grows with `t`, so halving finds it. 20 steps are finer than a pixel.
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..20 {
        let middle = (low + high) / 2.0;
        if bezier(0.22, 0.36, middle) < x { low = middle } else { high = middle }
    }
    bezier(1.0, 1.0, (low + high) / 2.0)
}

/// Manual toggles use a slightly longer slide than a hover preview. The page is
/// clipped during the slide and resized only once, at the expanded endpoint.
#[derive(Debug, Clone, Copy)]
pub struct ToggleSlide {
    start: Instant,
    pub duration: Duration,
    from: f64,
    to: f64,
}

impl ToggleSlide {
    pub fn new(previous: Option<Self>, opening: bool, motion: MotionLevel, now: Instant) -> Option<Self> {
        let ms = match motion {
            MotionLevel::Smooth => if opening { 310 } else { 240 },
            MotionLevel::Snappy => if opening { 165 } else { 130 },
            MotionLevel::Reduced | MotionLevel::Off => return None,
        };
        let to = f64::from(u8::from(opening));
        let from = previous.map_or(1.0 - to, |s| s.at(now));
        Some(Self { start: now, duration: Duration::from_millis(ms), from, to })
    }

    pub fn end(self) -> Instant { self.start + self.duration }

    pub fn at(self, now: Instant) -> f64 {
        let x = now.saturating_duration_since(self.start).as_secs_f64() / self.duration.as_secs_f64();
        self.from + (self.to - self.from) * ease(x)
    }
}

/// How far the sidebar is open: 0 is the narrow one, 1 the whole one.
#[derive(Debug, Default)]
pub struct Drawer {
    from: f64,
    open: bool,
    moves: Option<(Instant, Duration)>,
}

impl Drawer {
    /// Open or close it from where it is. Returns for how long it moves, or `None` when nothing changes.
    pub fn set(&mut self, open: bool, motion: MotionLevel, saves_energy: bool, now: Instant) -> Option<Duration> {
        if self.open == open {
            return None;
        }
        self.from = self.at(now);
        self.open = open;
        let lasts = lasts(motion, saves_energy, open);
        self.moves = (!lasts.is_zero()).then_some((now, lasts));
        Some(lasts)
    }

    pub fn at(&self, now: Instant) -> f64 {
        let end = f64::from(u8::from(self.open));
        match self.moves {
            Some((start, lasts)) => {
                let passed = now.saturating_duration_since(start).as_secs_f64() / lasts.as_secs_f64();
                self.from + (end - self.from) * ease(passed)
            }
            None => end,
        }
    }

}

/// How much of a view that starts at `x` and is `width` wide lies under the drawer, on its left and on its
/// right side. The drawer covers from `from` to `to`; all in physical pixels.
pub fn covered(x: i32, width: u32, (from, to): (i32, i32)) -> (u32, u32) {
    let end = x + width as i32;
    if from >= to || to <= x || from >= end {
        return (0, 0);
    }
    if from <= x { (((to - x) as u32).min(width), 0) } else { (0, (end - from) as u32) }
}

/// How far the shadow of the open sidebar falls on the page, in logical pixels.
pub const SHADE: f64 = 18.0;

/// How dark the shadow is at this distance from the sidebar.
pub fn shade(distance: f64) -> f64 {
    let left = (1.0 - distance / SHADE).clamp(0.0, 1.0);
    0.26 * left * left
}

/// The line and the shadow at the edge of the open sidebar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeLook {
    /// The sidebar is on the left, so its shadow falls to the right.
    pub left: bool,
    pub height: u32,
    pub scale: f64,
    pub line: (u8, u8, u8),
}

impl EdgeLook {
    pub fn width(&self) -> usize {
        (SHADE * self.scale).round() as usize
    }

    /// One row of it, as blue, green, red and how much it covers, each multiplied by the last.
    pub fn pixels(&self) -> Vec<[u8; 4]> {
        let line = self.scale.round().max(1.0) as usize;
        let (r, g, b) = self.line;
        let mut row: Vec<_> = (0..self.width())
            .map(|x| {
                if x < line {
                    let part = |c: u8| (f64::from(c) * 0.22).round() as u8;
                    return [part(b), part(g), part(r), 140];
                }
                [0, 0, 0, (shade((x - line) as f64 / self.scale) * 255.0).round() as u8]
            })
            .collect();
        if !self.left {
            row.reverse();
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_slide_can_reverse_before_it_finishes() {
        let now = Instant::now();
        let open = ToggleSlide::new(None, true, MotionLevel::Smooth, now).unwrap();
        let mid = now + Duration::from_millis(50);
        assert_eq!(open.at(now), 0.0);
        assert_eq!(open.at(open.end()), 1.0);
        let close = ToggleSlide::new(Some(open), false, MotionLevel::Smooth, mid).unwrap();
        assert_eq!(close.at(mid), open.at(mid));
        assert_eq!(close.at(close.end()), 0.0);
        assert!(ToggleSlide::new(None, true, MotionLevel::Off, now).is_none());
        assert!(ToggleSlide::new(None, true, MotionLevel::Reduced, now).is_none());
    }

    #[test]
    fn it_opens_quickly_and_ends_softly() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut drawer = Drawer::default();
        assert_eq!(drawer.at(start), 0.0);
        assert_eq!(drawer.set(false, MotionLevel::Smooth, false, start), None, "it is closed");
        assert_eq!(drawer.set(true, MotionLevel::Smooth, false, start), Some(Duration::from_millis(185)));
        let way: Vec<f64> = (0..=18).map(|i| drawer.at(at(i * 10))).collect();
        assert!(way.windows(2).all(|w| w[0] < w[1]), "{way:?}");
        assert!(way[5] > 0.6 && way[9] > 0.9, "more than half of the way in the first quarter: {way:?}");
        assert!(way[18] - way[17] < 0.01, "and no stop that can be seen: {way:?}");
        assert_eq!((drawer.at(at(185)), drawer.at(at(900))), (1.0, 1.0));
    }

    #[test]
    fn it_turns_around_where_it_is() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut drawer = Drawer::default();
        drawer.set(true, MotionLevel::Smooth, false, start);
        let there = drawer.at(at(40));
        assert!(there > 0.2 && there < 0.9);
        drawer.set(false, MotionLevel::Smooth, false, at(40));
        assert!((drawer.at(at(40)) - there).abs() < 1e-9, "no jump");
        assert!(drawer.at(at(60)) < there);
        assert_eq!(drawer.at(at(190)), 0.0);
    }

    #[test]
    fn nothing_moves_for_who_wants_that() {
        let now = Instant::now();
        for (motion, saves_energy) in [(MotionLevel::Reduced, false), (MotionLevel::Off, false), (MotionLevel::Smooth, true)] {
            let mut drawer = Drawer::default();
            assert_eq!(drawer.set(true, motion, saves_energy, now), Some(Duration::ZERO));
            assert_eq!(drawer.at(now), 1.0);
        }
    }

    #[test]
    fn the_edge_is_a_line_and_a_shadow_that_ends() {
        let look = EdgeLook { left: true, height: 10, scale: 1.5, line: (238, 241, 246) };
        let row = look.pixels();
        assert_eq!(row.len(), 27);
        assert!(row[..2].iter().all(|p| p[2] > 40 && p[..3].iter().all(|c| *c <= p[3])), "{row:?}");
        assert!(row[2..].windows(2).all(|w| w[0][3] >= w[1][3]) && row[2][3] < 80 && row[26][3] < 2, "{row:?}");
        let mut other = EdgeLook { left: false, ..look }.pixels();
        other.reverse();
        assert_eq!(row, other);
    }

    #[test]
    fn only_what_is_under_the_drawer_is_left_out() {
        // On the left: the page starts where the narrow sidebar ends.
        assert_eq!(covered(48, 1000, (48, 224)), (176, 0));
        assert_eq!(covered(48, 1000, (48, 48)), (0, 0), "closed");
        // On the right.
        assert_eq!(covered(0, 1000, (824, 1000)), (0, 176));
        // Split View: the page on the other side stays whole, a narrow one is covered to its end.
        assert_eq!(covered(600, 400, (48, 224)), (0, 0));
        assert_eq!(covered(48, 100, (48, 224)), (100, 0));
        assert_eq!(covered(900, 100, (824, 1000)), (100, 0), "all of it");
    }
}
