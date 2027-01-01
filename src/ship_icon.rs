//! The pictures of the program's icon that a person can choose. `build/icons.rs` draws them from
//! `assets/icons/styles`; only the bytes of the files are here, and nothing is decoded until something
//! shows it.

use serde::{Deserialize, Serialize};

macro_rules! styles {
    ($($style:ident $id:literal),* $(,)?) => {
        /// The style of the ship, in the browser and in the system.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
        #[serde(rename_all = "camelCase", from = "String")]
        pub enum ShipIcon {
            #[default]
            Classic,
            $($style),*
        }

        impl ShipIcon {
            /// In the order of the gallery.
            pub const ALL: &[Self] = &[Self::Classic, $(Self::$style),*];

            pub const fn id(self) -> &'static str {
                match self {
                    Self::Classic => "classic",
                    $(Self::$style => $id),*
                }
            }

            /// The file for Windows, with PNG pictures of 16 to 256 px.
            pub const fn ico(self) -> &'static [u8] {
                match self {
                    Self::Classic => include_bytes!("../assets/icons/gunwale.ico"),
                    $(Self::$style => include_bytes!(concat!(env!("OUT_DIR"), "/icons/", $id, ".ico"))),*
                }
            }
        }
    };
}

styles! {
    Midnight "midnight",
    Storm "storm",
    Paper "paper",
    Blueprint "blueprint",
    Neon "neon",
    Sunset "sunset",
    Arctic "arctic",
    Forest "forest",
    Desert "desert",
    Sakura "sakura",
    Royal "royal",
    Carbon "carbon",
    Copper "copper",
    Glass "glass",
    Pixel "pixel",
    Outline "outline",
    Duotone "duotone",
    Poster "poster",
    Minimal "minimal",
}

/// A style that this version doesn't know is the classic one: a customization can come from a newer one.
impl From<String> for ShipIcon {
    fn from(id: String) -> Self {
        Self::of_id(&id).unwrap_or_default()
    }
}

/// One picture of a style, as straight RGBA.
pub struct Picture {
    pub rgba: Vec<u8>,
    pub side: u32,
}

impl ShipIcon {
    pub fn of_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|style| style.id() == id)
    }

    /// The PNG with this many pixels on a side.
    pub fn png(self, side: u32) -> Option<&'static [u8]> {
        self.pictures().find(|(own, _)| *own == side).map(|(_, png)| png)
    }

    /// The smallest picture that is at least this large, or the largest one.
    pub fn picture(self, side: u32) -> Option<Picture> {
        let (_, png) = self.pictures().find(|(own, _)| *own >= side).or_else(|| self.pictures().last())?;
        let image = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?.to_rgba8();
        Some(Picture { side: image.width(), rgba: image.into_raw() })
    }

    /// Side and PNG of each picture in the file, the small ones first.
    pub fn pictures(self) -> impl Iterator<Item = (u32, &'static [u8])> {
        let file = self.ico();
        let count = usize::from(file[4]);
        (0..count).filter_map(move |i| {
            let entry = file.get(6 + 16 * i..22 + 16 * i)?;
            let number = |at: usize| Some(u32::from_le_bytes(entry.get(at..at + 4)?.try_into().ok()?) as usize);
            let (length, from) = (number(8)?, number(12)?);
            Some((if entry[0] == 0 { 256 } else { u32::from(entry[0]) }, file.get(from..from + length)?))
        })
    }
}

/// What became of the shortcuts of the system that open this program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct Shortcuts {
    pub changed: u32,
    /// Those that only an administrator can change.
    pub refused: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIGHT: [f32; 3] = [243.0, 243.0, 243.0];
    const DARK: [f32; 3] = [32.0, 32.0, 32.0];

    fn over(picture: &Picture, ground: [f32; 3]) -> Vec<[f32; 3]> {
        let mix = |p: &[u8]| {
            let a = f32::from(p[3]) / 255.0;
            std::array::from_fn(|i| f32::from(p[i]) * a + ground[i] * (1.0 - a))
        };
        picture.rgba.as_chunks::<4>().0.iter().map(|p| mix(p)).collect()
    }

    fn light(color: [f32; 3]) -> f32 {
        let linear = |v: f32| {
            let v = v / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * linear(color[0]) + 0.7152 * linear(color[1]) + 0.0722 * linear(color[2])
    }

    fn contrast(a: [f32; 3], b: [f32; 3]) -> f32 {
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_style_has_all_sizes_and_an_id_that_stays() {
        assert_eq!(ShipIcon::ALL.len(), 20);
        for &style in ShipIcon::ALL {
            let sides: Vec<u32> = style.pictures().map(|(side, _)| side).collect();
            assert_eq!(sides, [16, 24, 32, 48, 64, 256], "{style:?}");
            for side in sides {
                let picture = style.picture(side).unwrap();
                assert_eq!((picture.side, picture.rgba.len()), (side, (side * side * 4) as usize), "{style:?}");
            }
            assert_eq!(serde_json::to_value(style).unwrap(), style.id());
            assert_eq!(serde_json::from_value::<ShipIcon>(style.id().into()).unwrap(), style);
        }
        assert_eq!(ShipIcon::Forest.picture(20).unwrap().side, 24);
        assert_eq!(ShipIcon::Forest.picture(900).unwrap().side, 256);
        assert_eq!(serde_json::from_value::<ShipIcon>("holographic".into()).unwrap(), ShipIcon::Classic);
    }

    /// The taskbar showed a second, simpler ship: every size has to be the same drawing made smaller.
    #[test]
    fn a_small_picture_is_the_large_one_made_smaller() {
        for &style in ShipIcon::ALL {
            let large = over(&style.picture(256).unwrap(), LIGHT);
            for side in [16usize, 32] {
                let small = over(&style.picture(side as u32).unwrap(), LIGHT);
                let block = 256 / side;
                let apart: f32 = small
                    .iter()
                    .enumerate()
                    .map(|(i, seen)| {
                        let (x, y) = (i % side * block, i / side * block);
                        let part = |k: usize| {
                            let all = (y..y + block).flat_map(|row| &large[row * 256 + x..row * 256 + x + block]);
                            all.map(|c| c[k]).sum::<f32>() / (block * block) as f32
                        };
                        (0..3).map(|k| (part(k) - seen[k]).abs()).sum::<f32>() / 3.0
                    })
                    .sum::<f32>()
                    / (side * side) as f32;
                // In steps of 255. The second drawings were 19 to 69 away, the sharp edges of one are under 12.
                assert!(apart < 15.0, "{style:?} at {side} px is another drawing: {apart}");
            }
        }
    }

    #[test]
    fn no_style_gets_lost_on_a_light_or_dark_ground() {
        for &style in ShipIcon::ALL {
            for side in [16, 32, 48] {
                let picture = style.picture(side).unwrap();
                for ground in [LIGHT, DARK] {
                    let seen = over(&picture, ground).into_iter().filter(|c| contrast(*c, ground) >= 3.0).count();
                    let part = seen as f32 / (side * side) as f32;
                    // The classic one is as it always was.
                    let least = if style == ShipIcon::Classic { 0.1 } else { 0.15 };
                    assert!(part >= least, "{style:?} at {side} px on {ground:?}: {part}");
                }
            }
        }
    }

    #[test]
    fn styles_differ_at_16_px_and_not_by_colour_alone() {
        let gray = |style: ShipIcon| -> Vec<f32> {
            let picture = style.picture(16).unwrap();
            [LIGHT, DARK].into_iter().flat_map(|ground| over(&picture, ground)).map(|c| light(c).powf(1.0 / 2.2)).collect()
        };
        let all: Vec<_> = ShipIcon::ALL.iter().map(|&style| (style, gray(style))).collect();
        for (i, (a, first)) in all.iter().enumerate() {
            for (b, second) in &all[i + 1..] {
                let apart = first.iter().zip(second).map(|(x, y)| (x - y).abs()).sum::<f32>() / first.len() as f32;
                assert!(apart > 0.05, "{a:?} and {b:?} look alike without colour: {apart}");
            }
        }
    }
}
