//! Pictures of pages: the one a person saves with the button in the top bar, and the small ones in
//! the card of a tab. The engine draws them (`platform::take_picture`). Here are their names, their
//! size, and the few small ones that are kept, in memory only.

use std::collections::VecDeque;
use std::io::Cursor;
use std::time::{Duration, Instant};

use image::RgbImage;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};

use crate::config::PictureFormat;
use crate::downloads;
use crate::navigation;
use crate::stats;
use crate::tabs::TabId;

/// The card of a tab is 260 px wide: enough for a sharp picture on most screens.
pub const CARD: (u32, u32) = (320, 180);
const CARD_QUALITY: u8 = 70;
/// Of a picture that is saved: small text stays readable.
const FILE_QUALITY: u8 = 90;
/// How many small pictures there are, and what they may take together. The ones that nobody looked at
/// for the longest time go first.
const CARDS: usize = 24;
const CARDS_LIMIT: usize = 1024 * 1024;
/// A page on the screen gets a new picture only when its last one is older than this.
const RECENT: Duration = Duration::from_secs(4);

/// The top of a page, as small as the card of its tab shows it (JPEG).
pub fn for_card(picture: &[u8]) -> Option<Vec<u8>> {
    jpeg(&small(image::load_from_memory(picture).ok()?.into_rgb8()), CARD_QUALITY)
}

/// The picture that a person saves, in the format they chose. The engines give a PNG.
pub fn for_file(picture: Vec<u8>, format: PictureFormat) -> Option<Vec<u8>> {
    match format {
        PictureFormat::Png => Some(picture),
        PictureFormat::Jpg => jpeg(&image::load_from_memory(&picture).ok()?.into_rgb8(), FILE_QUALITY),
    }
}

fn jpeg(picture: &RgbImage, quality: u8) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    picture.write_with_encoder(JpegEncoder::new_with_quality(Cursor::new(&mut out), quality)).ok()?;
    Some(out)
}

/// The part that the card shows, at its size.
pub fn small(page: RgbImage) -> RgbImage {
    let (width, height) = page.dimensions();
    let wanted = (u64::from(width) * u64::from(CARD.1) / u64::from(CARD.0)).clamp(1, u64::from(height)) as u32;
    let top = imageops::crop_imm(&page, 0, 0, width, wanted).to_image();
    if width <= CARD.0 {
        return top;
    }
    let small_height = (u64::from(wanted) * u64::from(CARD.0) / u64::from(width)).max(1) as u32;
    imageops::resize(&top, CARD.0, small_height, FilterType::Triangle)
}

/// The name of the file: what the page is, and when.
pub fn file_name(title: &str, url: &str, local_seconds: i64, format: PictureFormat) -> String {
    let page = match title.trim() {
        "" => navigation::host_of(url).unwrap_or_default(),
        title => title.to_string(),
    };
    let time = local_seconds.rem_euclid(86_400);
    let stamp = format!(
        "{} {:02}.{:02}.{:02}",
        stats::day_key_from_unix(local_seconds),
        time / 3600,
        time % 3600 / 60,
        time % 60
    );
    // The date stays whole when a long title is cut.
    let short: String = page.chars().take(80).collect();
    downloads::sanitize_file_name(format!("{} {stamp}.{}", short.trim(), format.extension()).trim())
}

struct Card {
    tab: TabId,
    /// The address that was drawn.
    url: String,
    at: Instant,
    picture: Vec<u8>,
}

/// The small pictures of tabs. In memory only, also for normal windows.
#[derive(Default)]
pub struct Cards {
    /// The one that was used last at the end.
    kept: VecDeque<Card>,
    asked: Option<(TabId, Instant)>,
}

/// A page that only moved to another place in itself looks the same.
fn page_of(url: &str) -> &str {
    url.split_once('#').map_or(url, |(page, _)| page)
}

impl Cards {
    pub fn keep(&mut self, tab: TabId, url: &str, picture: Vec<u8>, now: Instant) {
        self.forget(tab);
        self.kept.push_back(Card { tab, url: url.to_string(), at: now, picture });
        while self.kept.len() > CARDS || self.bytes() > CARDS_LIMIT {
            self.kept.pop_front();
        }
    }

    /// None when the tab went to another address since.
    pub fn of(&self, tab: TabId, url: &str) -> Option<&[u8]> {
        self.find(tab, url).map(|card| card.picture.as_slice())
    }

    fn find(&self, tab: TabId, url: &str) -> Option<&Card> {
        self.kept.iter().find(|card| card.tab == tab && page_of(&card.url) == page_of(url))
    }

    /// Somebody looks at the card of `tab`: its picture goes last.
    pub fn used(&mut self, tab: TabId) {
        if let Some(card) = self.kept.iter().position(|card| card.tab == tab).and_then(|at| self.kept.remove(at)) {
            self.kept.push_back(card);
        }
    }

    /// Whether to draw the page again: there is no recent picture of it, and none on its way.
    pub fn ask(&mut self, tab: TabId, url: &str, now: Instant) -> bool {
        let recent = |at: Instant| now.saturating_duration_since(at) < RECENT;
        if self.asked.is_some_and(|(t, at)| t == tab && recent(at)) || self.find(tab, url).is_some_and(|c| recent(c.at)) {
            return false;
        }
        self.asked = Some((tab, now));
        true
    }

    pub fn forget(&mut self, tab: TabId) {
        self.kept.retain(|card| card.tab != tab);
        self.asked.take_if(|(t, _)| *t == tab);
        if self.kept.is_empty() {
            self.kept = VecDeque::new();
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    fn bytes(&self) -> usize {
        self.kept.iter().map(|card| card.picture.len()).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let img = image::RgbImage::from_fn(width, height, |_, y| image::Rgb(if y < 100 { [200, 0, 0] } else { [0, 0, 200] }));
        img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[test]
    fn the_card_shows_the_top_of_the_page() {
        let small = image::load_from_memory(&for_card(&page(1280, 2000)).unwrap()).unwrap().into_rgb8();
        assert_eq!(small.dimensions(), CARD);
        assert!(small.get_pixel(10, 5).0[0] > 150, "the top is there");
        // A narrow or low window: nothing is made larger, nothing is missing.
        let narrow = image::load_from_memory(&for_card(&page(200, 40)).unwrap()).unwrap();
        assert_eq!((narrow.width(), narrow.height()), (200, 40));
        assert!(for_card(b"no picture").is_none());
    }

    #[test]
    fn a_picture_is_named_after_its_page() {
        let file_name = |title: &str, url: &str, at| file_name(title, url, at, PictureFormat::Png);
        let noon = 1_700_000_000 / 86_400 * 86_400 + 12 * 3600 + 5 * 60 + 9;
        assert_eq!(file_name("Rust: a language", "https://rust-lang.org/", noon), "Rust_ a language 2023-11-14 12.05.09.png");
        assert_eq!(file_name("  ", "https://example.com/a?b", noon), "example.com 2023-11-14 12.05.09.png");
        assert_eq!(file_name("", "", noon), "2023-11-14 12.05.09.png");
        let long = file_name(&"é".repeat(400), "https://example.com/", noon);
        assert!(long.ends_with("é 2023-11-14 12.05.09.png") && long.chars().count() < 110, "{long}");
    }

    #[test]
    fn a_picture_is_saved_in_the_format_that_was_chosen() {
        let png = page(1280, 2000);
        assert_eq!(for_file(png.clone(), PictureFormat::Png).as_ref(), Some(&png), "not written again");
        let jpg = for_file(png, PictureFormat::Jpg).unwrap();
        assert_eq!(image::guess_format(&jpg).unwrap(), image::ImageFormat::Jpeg);
        let drawn = image::load_from_memory(&jpg).unwrap().into_rgb8();
        assert_eq!(drawn.dimensions(), (1280, 2000), "all of it");
        assert!(drawn.get_pixel(600, 50).0[0] > 180 && drawn.get_pixel(600, 1900).0[2] > 180, "in its colours");
        assert!(for_file(b"no picture".to_vec(), PictureFormat::Jpg).is_none());
        assert!(file_name("A", "", 0, PictureFormat::Jpg).ends_with(" 00.00.00.jpg"));
    }

    #[test]
    fn few_small_pictures_are_kept() {
        let now = Instant::now();
        let mut cards = Cards::default();
        cards.keep(1, "https://a/", vec![1; 10], now);
        cards.keep(1, "https://b/#top", vec![2; 10], now);
        assert!(cards.of(1, "https://a/").is_none(), "another address");
        assert_eq!(cards.of(1, "https://b/#end"), Some([2; 10].as_slice()));
        for tab in 2..=CARDS as TabId {
            cards.keep(tab, "https://c/", vec![0; 10], now);
        }
        cards.used(1);
        cards.keep(99, "https://c/", vec![0; 10], now);
        assert_eq!(cards.kept.len(), CARDS);
        assert!(cards.of(1, "https://b/").is_some() && cards.of(2, "https://c/").is_none(), "the one nobody looked at goes");
        cards.keep(100, "https://c/", vec![0; CARDS_LIMIT - 100], now);
        assert!(cards.bytes() <= CARDS_LIMIT);
        cards.forget(100);
        assert!(cards.of(100, "https://c/").is_none());
        cards.clear();
        assert_eq!(cards.bytes(), 0);
    }

    #[test]
    fn a_page_is_not_drawn_many_times_a_second() {
        let start = Instant::now();
        let later = |ms: u64| start + Duration::from_millis(ms);
        let mut cards = Cards::default();
        assert!(cards.ask(1, "https://a/", start));
        assert!(!cards.ask(1, "https://a/", later(50)), "one is on its way");
        cards.keep(1, "https://a/", vec![1; 10], later(80));
        assert!(!cards.ask(1, "https://a/#b", later(900)));
        assert!(cards.ask(1, "https://b/", later(4900)), "another page");
        assert!(cards.ask(1, "https://a/", later(9000)), "it can look different by now");
    }
}
