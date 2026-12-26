//! Pictures of pages: the one a person saves with the button in the top bar, and the small ones in
//! the card of a tab. The engine draws them (`platform::take_picture`). Here are their names, their
//! size, and the few small ones that are kept, in memory only.

use std::collections::VecDeque;
use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};

use crate::downloads;
use crate::navigation;
use crate::stats;
use crate::tabs::TabId;

/// The card of a tab is 260 px wide: enough for a sharp picture on most screens.
const CARD: (u32, u32) = (360, 216);
const CARD_QUALITY: u8 = 72;
/// What all small pictures together may take. The oldest go first.
const CARDS_LIMIT: usize = 4 * 1024 * 1024;

/// The top of a page, as small as the card of its tab shows it (JPEG).
pub fn for_card(picture: &[u8]) -> Option<Vec<u8>> {
    let page = image::load_from_memory(picture).ok()?.into_rgb8();
    let (width, height) = page.dimensions();
    let wanted = (u64::from(width) * u64::from(CARD.1) / u64::from(CARD.0)).clamp(1, u64::from(height)) as u32;
    let top = imageops::crop_imm(&page, 0, 0, width, wanted).to_image();
    let small = if width > CARD.0 {
        let small_height = (u64::from(wanted) * u64::from(CARD.0) / u64::from(width)).max(1) as u32;
        imageops::resize(&top, CARD.0, small_height, FilterType::Triangle)
    } else {
        top
    };
    let mut out = Vec::new();
    small.write_with_encoder(JpegEncoder::new_with_quality(Cursor::new(&mut out), CARD_QUALITY)).ok()?;
    Some(out)
}

/// The name of the file: what the page is, and when.
pub fn file_name(title: &str, url: &str, local_seconds: i64) -> String {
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
    downloads::sanitize_file_name(format!("{} {stamp}.png", short.trim()).trim())
}

/// The small pictures of tabs that are not on screen.
#[derive(Default)]
pub struct Cards {
    /// The tab, the address that was drawn, and the picture; the newest at the end.
    kept: VecDeque<(TabId, String, Vec<u8>)>,
}

impl Cards {
    pub fn keep(&mut self, tab: TabId, url: &str, picture: Vec<u8>) {
        self.forget(tab);
        self.kept.push_back((tab, url.to_string(), picture));
        while self.bytes() > CARDS_LIMIT {
            self.kept.pop_front();
        }
    }

    /// None when the tab went to another address since.
    pub fn of(&self, tab: TabId, url: &str) -> Option<&[u8]> {
        self.kept.iter().find(|(t, u, _)| *t == tab && u == url).map(|(_, _, picture)| picture.as_slice())
    }

    pub fn forget(&mut self, tab: TabId) {
        self.kept.retain(|(t, ..)| *t != tab);
        if self.kept.is_empty() {
            self.kept = VecDeque::new();
        }
    }

    pub fn clear(&mut self) {
        self.kept = VecDeque::new();
    }

    fn bytes(&self) -> usize {
        self.kept.iter().map(|(.., picture)| picture.len()).sum()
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
        let noon = 1_700_000_000 / 86_400 * 86_400 + 12 * 3600 + 5 * 60 + 9;
        assert_eq!(file_name("Rust: a language", "https://rust-lang.org/", noon), "Rust_ a language 2023-11-14 12.05.09.png");
        assert_eq!(file_name("  ", "https://example.com/a?b", noon), "example.com 2023-11-14 12.05.09.png");
        assert_eq!(file_name("", "", noon), "2023-11-14 12.05.09.png");
        let long = file_name(&"é".repeat(400), "https://example.com/", noon);
        assert!(long.ends_with("é 2023-11-14 12.05.09.png") && long.chars().count() < 110, "{long}");
    }

    #[test]
    fn few_small_pictures_are_kept() {
        let mut cards = Cards::default();
        cards.keep(1, "https://a/", vec![1; 10]);
        cards.keep(1, "https://b/", vec![2; 10]);
        assert!(cards.of(1, "https://a/").is_none(), "another address");
        assert_eq!(cards.of(1, "https://b/"), Some([2; 10].as_slice()));
        for tab in 2..8 {
            cards.keep(tab, "https://c/", vec![0; 1024 * 1024]);
        }
        assert!(cards.bytes() <= CARDS_LIMIT);
        assert!(cards.of(1, "https://b/").is_none() && cards.of(7, "https://c/").is_some(), "the oldest go");
        cards.forget(7);
        assert!(cards.of(7, "https://c/").is_none());
        cards.clear();
        assert_eq!(cards.bytes(), 0);
    }
}
