//! What follows the pointer while a tab is away from its strip: the tab with its page under it, like a
//! small window, and over the strip of a window the tab alone. The top bar draws both with the fonts and
//! colours of the strip (`ui/chrome/drag.js`). Here the picture of the page comes into it, and one grows
//! out of the other. The system only has to show the pixels (`platform::windows_drag`).

use std::io::Cursor;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use image::{ImageFormat, ImageReader, Limits, RgbImage};
use serde::Deserialize;

/// One grows out of the other for this long.
pub const GROWS_FOR: Duration = Duration::from_millis(150);
/// The small window starts at this share of its size.
const SMALLEST: f32 = 0.62;
/// No picture of the top bar is larger, on any screen.
const LONGEST_SIDE: u32 = 2048;

/// Blue, green, red and opacity, with the opacity in the colours already: what Windows takes.
pub type Pixel = [u8; 4];

/// As the top bar sends it. All numbers but `grab` are pixels of the pictures.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawnLook {
    /// The tab alone (PNG), and where the pointer holds it.
    pub tab: String,
    pub tab_hot: [i32; 2],
    /// How far the pointer is from the front edge of the tab, in CSS pixels.
    pub grab: f64,
    /// The tab with nothing where its page goes.
    #[serde(default)]
    pub window: Option<String>,
    #[serde(default)]
    pub window_hot: [i32; 2],
    /// Where the page goes in it: x, y, width and height.
    #[serde(default)]
    pub page: [u32; 4],
    /// How round the lower corners of the page are.
    #[serde(default)]
    pub round: f32,
    /// The colour of the page until its picture is there: red, green and blue.
    #[serde(default)]
    pub paper: [u8; 3],
}

#[derive(Debug)]
struct Drawn {
    width: i32,
    height: i32,
    pixels: Vec<Pixel>,
    /// Where the pointer is in it.
    hot: (i32, i32),
}

impl Drawn {
    fn read(png: &str, [x, y]: [i32; 2]) -> Option<Self> {
        let file = STANDARD.decode(png).ok()?;
        let mut limits = Limits::default();
        (limits.max_image_width, limits.max_image_height) = (Some(LONGEST_SIDE), Some(LONGEST_SIDE));
        let mut reader = ImageReader::with_format(Cursor::new(file), ImageFormat::Png);
        reader.limits(limits);
        let picture = reader.decode().ok()?.into_rgba8();
        let (width, height) = picture.dimensions();
        if width == 0 || height == 0 {
            return None;
        }
        let (width, height) = (width as i32, height as i32);
        let pixels = picture.pixels().map(|p| {
            let [r, g, b, a] = p.0;
            [part(b, a), part(g, a), part(r, a), a]
        });
        let hot = (x.clamp(0, width - 1), y.clamp(0, height - 1));
        Some(Self { width, height, pixels: pixels.collect(), hot })
    }

    fn at(&self, x: i32, y: i32) -> Option<Pixel> {
        let is_in = (0..self.width).contains(&x) && (0..self.height).contains(&y);
        is_in.then(|| self.pixels[(y * self.width + x) as usize])
    }
}

/// `value` of 255 parts of `share`.
fn part(value: u8, share: u8) -> u8 {
    ((u32::from(value) * u32::from(share) + 127) / 255) as u8
}

/// `top` over `under`.
fn over(top: Pixel, under: Pixel) -> Pixel {
    let rest = 255 - top[3];
    std::array::from_fn(|i| top[i].saturating_add(part(under[i], rest)))
}

#[derive(Debug)]
pub struct Look {
    tab: Drawn,
    window: Option<Drawn>,
    page: [u32; 4],
    round: f32,
    /// What the top bar drew where the page goes: the line around it, and nothing.
    frame: Vec<Pixel>,
}

impl Look {
    pub fn read(drawn: &DrawnLook) -> Option<Self> {
        let window = drawn.window.as_deref().and_then(|png| Drawn::read(png, drawn.window_hot));
        let (tab, round) =
            (Drawn::read(&drawn.tab, drawn.tab_hot)?, if drawn.round.is_finite() { drawn.round } else { 0.0 });
        let mut look = Self { tab, window, page: drawn.page, round, frame: Vec::new() };
        if let (Some((width, height)), Some(window)) = (look.page_size(), &look.window) {
            let [left, top, ..] = look.page;
            let at = |y: u32| ((top + y) * window.width as u32 + left) as usize;
            look.frame =
                (0..height).flat_map(|y| window.pixels[at(y)..].iter().take(width as usize)).copied().collect();
            look.fill_page(|_, _| drawn.paper);
        }
        Some(look)
    }

    fn both(&self) -> impl Iterator<Item = &Drawn> {
        std::iter::once(&self.tab).chain(&self.window)
    }

    /// Where the pointer is in the picture, which has room for both.
    pub fn hot(&self) -> (i32, i32) {
        self.both().fold((0, 0), |(x, y), d| (x.max(d.hot.0), y.max(d.hot.1)))
    }

    pub fn size(&self) -> (i32, i32) {
        let (x, y) = self.hot();
        self.both().fold((0, 0), |(w, h), d| (w.max(x + d.width - d.hot.0), h.max(y + d.height - d.hot.1)))
    }

    /// The size of the page in the small window. None: there is no place for one.
    pub fn page_size(&self) -> Option<(u32, u32)> {
        let [x, y, width, height] = self.page;
        let window = self.window.as_ref()?;
        let is_in =
            |from: u32, long: u32, of: i32| long > 0 && from.checked_add(long).is_some_and(|end| end <= of as u32);
        (is_in(x, width, window.width) && is_in(y, height, window.height)).then_some((width, height))
    }

    /// Put a picture of the page into the small window, also in the place of the one before.
    pub fn show_page(&mut self, page: &RgbImage) {
        if self.page_size() == Some(page.dimensions()) {
            self.fill_page(|x, y| page.get_pixel(x, y).0);
        }
    }

    /// The page goes under what the top bar drew there, and its lower corners are round.
    fn fill_page(&mut self, colour: impl Fn(u32, u32) -> [u8; 3]) {
        let Some((width, height)) = self.page_size() else { return };
        let ([left, top, ..], round) = (self.page, self.round.clamp(0.0, width.min(height) as f32 / 2.0));
        let Some(window) = &mut self.window else { return };
        for (i, frame) in self.frame.iter().enumerate() {
            let (x, y) = (i as u32 % width, i as u32 / width);
            let (from_side, from_below) = (x.min(width - 1 - x) as f32 + 0.5, (height - 1 - y) as f32 + 0.5);
            let inside = if from_side < round && from_below < round {
                round - (round - from_side).hypot(round - from_below) + 0.5
            } else {
                1.0
            };
            let share = ((inside.clamp(0.0, 1.0) * 255.0).round() as u8).min(255 - frame[3]);
            let [r, g, b] = colour(x, y);
            let page = [part(b, share), part(g, share), part(r, share), share];
            let at = ((top + y) * window.width as u32 + left + x) as usize;
            window.pixels[at] = std::array::from_fn(|i| frame[i].saturating_add(page[i]));
        }
    }

    /// Draw it into `canvas`, which has the size of [`size`](Self::size). `grown`: 0 is the tab alone, 1 the
    /// small window.
    pub fn draw(&self, grown: f32, canvas: &mut [Pixel]) {
        canvas.fill([0; 4]);
        let ((width, height), (hot_x, hot_y)) = (self.size(), self.hot());
        if canvas.len() != (width * height) as usize {
            return;
        }
        let grown = if self.window.is_some() { grown.clamp(0.0, 1.0) } else { 0.0 };
        let share = (grown * 255.0).round() as u8;
        // The tab goes last: until the window has nearly its size, two titles would lie over each other.
        let tab_share = 255 - (grown.powi(3) * 255.0).round() as u8;
        let mut put = |x: i32, y: i32, pixel: Pixel, share: u8| {
            if pixel[3] > 0 && (0..width).contains(&x) && (0..height).contains(&y) {
                let under = &mut canvas[(y * width + x) as usize];
                *under = over(if share == 255 { pixel } else { pixel.map(|value| part(value, share)) }, *under);
            }
        };
        if let Some(window) = self.window.as_ref().filter(|_| share > 0) {
            let scale = SMALLEST + (1.0 - SMALLEST) * grown;
            let (left, top) = window.hot;
            let end = |from: i32, long: i32| ((long - from) as f32 * scale).ceil() as i32;
            let start = |from: i32| -((from as f32 * scale).ceil() as i32);
            for y in start(top)..end(top, window.height) {
                for x in start(left)..end(left, window.width) {
                    let of = |at: i32, from: i32| (at as f32 / scale).round() as i32 + from;
                    if let Some(pixel) = window.at(of(x, left), of(y, top)) {
                        put(hot_x + x, hot_y + y, pixel, share);
                    }
                }
            }
        }
        if tab_share > 0 {
            for (i, pixel) in self.tab.pixels.iter().enumerate() {
                let (x, y) = (i as i32 % self.tab.width, i as i32 / self.tab.width);
                put(hot_x + x - self.tab.hot.0, hot_y + y - self.tab.hot.1, *pixel, tab_share);
            }
        }
    }
}

/// How far something that takes `GROWS_FOR` is after `passed`: fast at first, and calm at its end.
pub fn eased(passed: Duration) -> f32 {
    let t = (passed.as_secs_f32() / GROWS_FOR.as_secs_f32()).clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, Rgba, RgbaImage};

    fn png(width: u32, height: u32, colour: impl Fn(u32, u32) -> [u8; 4]) -> String {
        let picture = RgbaImage::from_fn(width, height, |x, y| Rgba(colour(x, y)));
        let mut file = Vec::new();
        let encoder = image::codecs::png::PngEncoder::new(&mut file);
        encoder.write_image(&picture, width, height, image::ExtendedColorType::Rgba8).unwrap();
        STANDARD.encode(file)
    }

    /// A red tab of 10 x 4 held at (3, 2), and a green window of 20 x 16 held at (5, 3) with a black line
    /// around it and an empty page of 18 x 10 on blue paper.
    fn look() -> Look {
        let window = |x: u32, y: u32| match (x, y) {
            (0 | 19, _) | (_, 0 | 15) => [0, 0, 0, 255],
            (_, 5..) => [0; 4],
            _ => [0, 255, 0, 255],
        };
        let drawn = DrawnLook {
            tab: png(10, 4, |_, _| [255, 0, 0, 255]),
            tab_hot: [3, 2],
            grab: 3.0,
            window: Some(png(20, 16, window)),
            window_hot: [5, 3],
            page: [1, 5, 18, 10],
            round: 0.0,
            paper: [0, 0, 255],
        };
        Look::read(&drawn).unwrap()
    }

    fn drawn(look: &Look, grown: f32) -> Vec<Pixel> {
        let (width, height) = look.size();
        let mut canvas = vec![[9; 4]; (width * height) as usize];
        look.draw(grown, &mut canvas);
        canvas
    }

    #[test]
    fn the_pointer_stays_at_the_same_place_of_both() {
        let look = look();
        assert_eq!((look.hot(), look.size()), ((5, 3), (20, 16)));
        let at = |canvas: &[Pixel], x: i32, y: i32| canvas[(y * 20 + x) as usize];
        let tab = drawn(&look, 0.0);
        // Its corner is as far from the pointer as in the strip, and there is nothing around it.
        assert_eq!((at(&tab, 2, 1), at(&tab, 11, 4)), ([0, 0, 255, 255], [0, 0, 255, 255]));
        assert_eq!((at(&tab, 1, 1), at(&tab, 12, 4), at(&tab, 5, 5)), ([0; 4], [0; 4], [0; 4]));
        let window = drawn(&look, 1.0);
        assert_eq!((at(&window, 0, 0), at(&window, 5, 3)), ([0, 0, 0, 255], [0, 255, 0, 255]));
        assert!(window.iter().all(|p| p[3] == 255));
        // On the way from one to the other: both, and the window is smaller.
        let between = drawn(&look, 0.5);
        assert_eq!(at(&between, 19, 15), [0; 4]);
        let [_, green, red, _] = at(&between, 5, 3);
        assert!(green > 5 && red > 200, "{green} {red}");
    }

    #[test]
    fn the_page_takes_its_place_and_leaves_the_line_around_it() {
        let mut look = look();
        let count = |look: &Look, pixel: Pixel| drawn(look, 1.0).iter().filter(|p| **p == pixel).count();
        assert_eq!((look.page_size(), count(&look, [255, 0, 0, 255])), (Some((18, 10)), 180), "paper at first");
        look.show_page(&RgbImage::from_pixel(3, 3, image::Rgb([1, 2, 3])));
        assert_eq!(count(&look, [3, 2, 1, 255]), 0, "one of another size is not for it");
        // The second picture takes the whole place of the first, whatever was on that.
        look.show_page(&RgbImage::from_fn(18, 10, |x, _| image::Rgb([x as u8, 9, 9])));
        look.show_page(&RgbImage::from_pixel(18, 10, image::Rgb([1, 2, 3])));
        assert_eq!(count(&look, [3, 2, 1, 255]), 180);
        let window = drawn(&look, 1.0);
        assert_eq!((window[15 * 20 + 5], window[4 * 20 + 5]), ([0, 0, 0, 255], [0, 255, 0, 255]));
    }

    #[test]
    fn the_lower_corners_of_the_page_are_round_and_smooth() {
        let hole = |colour: [u8; 4]| DrawnLook {
            tab: png(4, 4, |_, _| [255; 4]),
            tab_hot: [0; 2],
            grab: 0.0,
            window: Some(png(40, 30, move |_, _| colour)),
            window_hot: [0; 2],
            page: [0, 0, 40, 30],
            round: 10.0,
            paper: [255; 3],
        };
        let look = Look::read(&hole([0; 4])).unwrap();
        let pixels = drawn(&look, 1.0);
        let at = |x: usize, y: usize| pixels[y * 40 + x];
        assert_eq!((at(0, 0), at(39, 0), at(20, 29), at(5, 20)), ([255; 4], [255; 4], [255; 4], [255; 4]));
        assert_eq!((at(0, 29), at(39, 29), at(1, 28)), ([0; 4], [0; 4], [0; 4]), "nothing beside the corner");
        // Between the two there are pixels with a part of the page, the same on both sides.
        let soft: Vec<usize> = (0..10).filter(|x| (1..255).contains(&at(*x, 27)[3])).collect();
        assert!(!soft.is_empty() && soft.iter().all(|&x| at(x, 27) == at(39 - x, 27) && at(x, 27)[0] == at(x, 27)[3]));
        // What was drawn there stays in front: the page only gets what that leaves.
        let half = drawn(&Look::read(&hole([255, 0, 0, 128])).unwrap(), 1.0);
        let [blue, green, red, all] = half[5 * 40 + 20];
        assert_eq!((blue, green, all), (127, 127, 255));
        assert!(red == 255, "{red}");
        for odd in [f32::NAN, f32::INFINITY, -5.0, 1e9] {
            assert!(Look::read(&DrawnLook { round: odd, ..hole([0; 4]) }).is_some());
        }
    }

    #[test]
    fn what_is_no_picture_is_refused() {
        let with = |tab: &str| {
            Look::read(&DrawnLook {
                tab: tab.into(),
                window: None,
                page: [0; 4],
                tab_hot: [0; 2],
                window_hot: [0; 2],
                grab: 0.0,
                round: 0.0,
                paper: [0; 3],
            })
        };
        assert!(with("").is_none() && with("%%%").is_none() && with("QUJD").is_none());
        assert!(with(&png(LONGEST_SIDE, 1, |_, _| [255; 4])).is_some());
        assert!(with(&png(LONGEST_SIDE + 1, 1, |_, _| [255; 4])).is_none());
        let alone = with(&png(4, 4, |_, _| [255; 4])).unwrap();
        assert_eq!((alone.page_size(), alone.size()), (None, (4, 4)));
        // Without a small window there is only the tab.
        assert!(drawn(&alone, 1.0).iter().all(|p| *p == [255; 4]));
        // A page can't be outside of its window, and the pointer not outside of the picture.
        let mut odd = look();
        for page in [[0, 0, 21, 1], [u32::MAX, 0, 2, 2], [19, 15, 2, 2], [0; 4]] {
            odd.page = page;
            assert_eq!(odd.page_size(), None);
            odd.show_page(&RgbImage::new(2, 2));
        }
        let far = DrawnLook {
            tab: png(4, 4, |_, _| [255; 4]),
            tab_hot: [-9, 900],
            grab: 0.0,
            window: None,
            window_hot: [0; 2],
            page: [0; 4],
            round: 0.0,
            paper: [0; 3],
        };
        assert_eq!(Look::read(&far).unwrap().hot(), (0, 3));
    }

    #[test]
    fn it_grows_fast_at_first() {
        assert_eq!((eased(Duration::ZERO), eased(GROWS_FOR), eased(GROWS_FOR * 9)), (0.0, 1.0, 1.0));
        assert!(eased(GROWS_FOR / 4) > 0.5);
    }
}
