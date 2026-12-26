//! The picture behind the New Tab page: a copy as large as a screen needs, and a softened one next to
//! it when the person asks for blur. Both are files of the profile. The views read them from the
//! disk while the page is there, so the browser keeps nothing of them in memory.

use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};

use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::{ImageFormat, RgbImage};

use crate::config::write_atomic;
use crate::favicons::decode_data_url;

const FILE: &str = "ntp-wallpaper";
/// Large enough to cover a screen, and never more than this many pixels: a page keeps four bytes for
/// each while it shows the picture. `picture` in `ui/shared/newtab.js` has the same limits.
const SCREEN: (f64, f64) = (1920.0, 1080.0);
const MOST_PIXELS: f64 = 2_500_000.0;
/// What a page may send.
const LARGEST_FILE: usize = 8 * 1024 * 1024;
const QUALITY: u8 = 82;
/// Soft areas are drawn larger than they are: a lower quality would show squares in them.
const SOFT_QUALITY: u8 = 94;

/// The files of one profile.
pub struct Wallpaper {
    folder: PathBuf,
}

impl Wallpaper {
    pub fn in_folder(folder: &Path) -> Self {
        Self { folder: folder.to_path_buf() }
    }

    /// The file to show with this much blur, there or not. 0 is the picture itself.
    pub fn file(&self, blur: u8) -> PathBuf {
        self.folder.join(if blur == 0 { FILE.to_string() } else { format!("{FILE}-soft{blur}") })
    }

    pub fn exists(&self) -> bool {
        self.file(0).is_file()
    }

    /// Take the place of the picture that was there. `picture` comes from `from_data_url`.
    pub fn save(&self, picture: &[u8]) -> io::Result<()> {
        write_atomic(&self.file(0), picture)?;
        self.keep_only(0);
        Ok(())
    }

    pub fn remove(&self) {
        let _ = fs::remove_file(self.file(0));
        self.keep_only(0);
    }

    /// Delete the softened copies for any other amount of blur.
    pub fn keep_only(&self, blur: u8) {
        let Ok(entries) = fs::read_dir(&self.folder) else { return };
        let kept = self.file(blur);
        for path in entries.flatten().map(|e| e.path()) {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if name.strip_prefix(FILE).is_some_and(|rest| rest.starts_with("-soft")) && path != kept {
                let _ = fs::remove_file(&path);
            }
        }
    }

    /// The picture with this much blur (JPEG). Takes a moment: not for the thread of the windows.
    pub fn softened(&self, blur: u8) -> Option<Vec<u8>> {
        soften(&fs::read(self.file(0)).ok()?, blur)
    }
}

/// The picture that a page sends, ready to be kept (JPEG).
pub fn from_data_url(url: &str) -> Option<Vec<u8>> {
    let (_, file) = decode_data_url(url).filter(|(kind, file)| kind.starts_with("image/") && file.len() <= LARGEST_FILE)?;
    let picture = image::load_from_memory(&file).ok()?.into_rgb8();
    match kept_size(picture.dimensions()) {
        Some((width, height)) => jpeg(&imageops::resize(&picture, width, height, FilterType::Triangle), QUALITY),
        // As the page made it: a second pass would only take from it.
        None if image::guess_format(&file).ok()? == ImageFormat::Jpeg => Some(file),
        None => jpeg(&picture, QUALITY),
    }
}

/// None when the picture stays as it is.
fn kept_size((width, height): (u32, u32)) -> Option<(u32, u32)> {
    let (w, h) = (f64::from(width), f64::from(height));
    let scale = f64::max(SCREEN.0 / w, SCREEN.1 / h).min((MOST_PIXELS / (w * h)).sqrt());
    let side = |length: f64| (length * scale).round().max(1.0) as u32;
    // The page rounds too.
    (scale < 0.99).then(|| (side(w), side(h)))
}

/// `blur` counts pixels of the picture. A blurred picture has no detail left, so it is also made
/// smaller: up to an eighth of each side, a sixtieth of the memory while it shows.
fn soften(file: &[u8], blur: u8) -> Option<Vec<u8>> {
    let picture = image::load_from_memory(file).ok()?.into_rgb8();
    let (width, height) = picture.dimensions();
    let parts = u32::from(blur / 2).clamp(1, 8);
    let small = imageops::resize(&picture, (width / parts).max(1), (height / parts).max(1), FilterType::Triangle);
    drop(picture);
    jpeg(&imageops::fast_blur(&small, f32::from(blur) / parts as f32), SOFT_QUALITY)
}

fn jpeg(picture: &RgbImage, quality: u8) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    picture.write_with_encoder(JpegEncoder::new_with_quality(Cursor::new(&mut out), quality)).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use image::Rgb;

    use super::*;

    /// Black on the left, white on the right.
    fn picture(width: u32, height: u32) -> Vec<u8> {
        let half = RgbImage::from_fn(width, height, |x, _| Rgb([if x < width / 2 { 0 } else { 255 }; 3]));
        jpeg(&half, 95).unwrap()
    }

    fn data_url(file: &[u8]) -> String {
        const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut text = String::from("data:image/jpeg;base64,");
        for part in file.chunks(3) {
            let bits = part.iter().enumerate().fold(0u32, |sum, (i, b)| sum | u32::from(*b) << (16 - 8 * i));
            for i in 0..=part.len() {
                text.push(char::from(LETTERS[(bits >> (18 - 6 * i) & 63) as usize]));
            }
        }
        text
    }

    fn size(file: &[u8]) -> (u32, u32) {
        image::load_from_memory(file).unwrap().into_rgb8().dimensions()
    }

    #[test]
    fn a_picture_is_kept_as_large_as_a_screen_needs() {
        assert_eq!(size(&from_data_url(&data_url(&picture(2400, 1200))).unwrap()), (2160, 1080), "covers a screen");
        assert_eq!(kept_size((3000, 4000)), Some((1369, 1826)), "standing: few pixels rather than sharp");
        assert_eq!(kept_size((1920, 1280)), None);
        assert_eq!(kept_size((1370, 1826)), None, "what the page made is not made again");
        let small = picture(300, 200);
        assert_eq!(from_data_url(&data_url(&small)), Some(small), "the same file");
        for refused in ["", "data:image/png;base64,", "data:image/png;base64,AAAA", "data:text/html,<p>", "https://a.test/b.png"] {
            assert_eq!(from_data_url(refused), None, "{refused}");
        }
    }

    #[test]
    fn blur_mixes_the_colours_and_takes_less_memory() {
        let soft = soften(&picture(800, 400), 16).unwrap();
        assert_eq!(size(&soft), (100, 50));
        let soft = image::load_from_memory(&soft).unwrap().into_rgb8();
        let level = |x| soft.get_pixel(x, 25)[0];
        assert!(level(5) < 10 && level(94) > 245, "far from the border nothing changes: {} {}", level(5), level(94));
        assert!((90..170).contains(&level(50)), "at the border the two meet: {}", level(50));
        // Hardly soft: every pixel is still there.
        assert_eq!(size(&soften(&picture(80, 40), 2).unwrap()), (80, 40));
        assert_eq!(soften(b"no picture", 10), None);
    }

    #[test]
    fn one_picture_has_one_softened_copy() {
        let folder = tempfile::tempdir().unwrap();
        let here = Wallpaper::in_folder(folder.path());
        let names = || {
            let mut names: Vec<String> =
                fs::read_dir(folder.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        };
        fs::write(folder.path().join("storage.sqlite3"), "").unwrap();
        assert!(!here.exists());
        here.save(&picture(80, 40)).unwrap();
        for blur in [4, 12] {
            write_atomic(&here.file(blur), &here.softened(blur).unwrap()).unwrap();
        }
        here.keep_only(12);
        assert_eq!(names(), ["ntp-wallpaper", "ntp-wallpaper-soft12", "storage.sqlite3"]);

        // Another picture: the soft copy was of the one before.
        here.save(&picture(60, 60)).unwrap();
        assert_eq!(names(), ["ntp-wallpaper", "storage.sqlite3"]);
        assert!(here.exists());
        here.remove();
        assert_eq!(names(), ["storage.sqlite3"]);
    }
}
