//! The icon of the browser in the menu and the dock of a Linux desktop. An entry of a package names the icon,
//! and the desktop looks in the folder of the person before that of the system: so nothing of the package and
//! no entry is changed, and removing the files brings the icon of the package back.

use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use gtk::glib;

use super::linux_default::{PACKAGED, own_entry, write_whole};
use crate::branding;
use crate::ship_icon::{ShipIcon, Shortcuts};

/// The desktops of Linux let a program do this.
pub const ICON_SHORTCUTS: bool = true;

/// The name of the icon in the entry of a package.
const PACKAGED_ICON: &str = "gunwale";
/// Behind the picture, where no program looks: this file is ours and not one of the person.
const OURS: &[u8] = branding::APP_ID.as_bytes();

/// Gives the browser the icon `ship` in the menu of the desktop. `changed` counts the entries.
pub fn set_shortcut_icons(_data: &Path, ship: ShipIcon) -> io::Result<Shortcuts> {
    let own = glib::user_data_dir();
    let is_there = |dir: &PathBuf| dir.join("applications").join(PACKAGED).exists();
    let packaged = is_there(&own) || glib::system_data_dirs().iter().any(is_there);
    change(&own, packaged, ship)
}

fn change(data: &Path, packaged: bool, ship: ShipIcon) -> io::Result<Shortcuts> {
    let theme = data.join("icons/hicolor");
    let place = |side: u32, name: &str| theme.join(format!("{side}x{side}/apps/{name}.png"));
    let mut done = Shortcuts::default();
    if packaged {
        let pictures = all_sides(ship)?;
        let free = pictures.iter().all(|(side, _)| is_free(&place(*side, PACKAGED_ICON)));
        for (side, png) in pictures.into_iter().filter(|_| free) {
            let file = place(side, PACKAGED_ICON);
            if ship != ShipIcon::Classic {
                write_whole(&file, &[&png, OURS].concat())?;
            } else if file.exists() {
                fs::remove_file(file)?;
            }
        }
        *if free { &mut done.changed } else { &mut done.refused } += 1;
    }
    // The entry that this copy wrote for itself names its picture by the whole path.
    if data.join("applications").join(own_entry()).exists() {
        write_whole(&place(256, branding::APP_ID), ship.png(256).unwrap_or_default())?;
        done.changed += 1;
    }
    // Desktops read the theme again when its folder is newer than what they remember.
    if let Ok(folder) = fs::File::open(&theme) {
        let _ = folder.set_modified(SystemTime::now());
    }
    Ok(done)
}

/// Nothing is there, or something that this browser wrote.
fn is_free(file: &Path) -> bool {
    fs::read(file).map_or_else(|e| e.kind() == io::ErrorKind::NotFound, |bytes| bytes.ends_with(OURS))
}

/// The pictures of the file, and one of 128 px: the packages bring that size, and it would win.
fn all_sides(ship: ShipIcon) -> io::Result<Vec<(u32, Vec<u8>)>> {
    let mut all: Vec<_> = ship.pictures().map(|(side, png)| (side, png.to_vec())).collect();
    if let Some(large) = ship.picture(256).and_then(|p| image::RgbaImage::from_raw(p.side, p.side, p.rgba)) {
        let mut png = Vec::new();
        let small = image::imageops::resize(&large, 128, 128, image::imageops::FilterType::Triangle);
        small.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).map_err(io::Error::other)?;
        all.push((128, png));
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_gets_the_icon_and_gives_it_back() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let at = |side: u32, name: &str| data.join(format!("icons/hicolor/{side}x{side}/apps/{name}.png"));
        let one = Shortcuts { changed: 1, refused: 0 };

        assert_eq!(change(data, false, ShipIcon::Forest).unwrap(), Shortcuts::default(), "no entry, no file");
        assert!(!data.join("icons").exists());

        assert_eq!(change(data, true, ShipIcon::Forest).unwrap(), one);
        for side in [16, 24, 32, 48, 64, 128, 256] {
            let picture = image::load_from_memory(&fs::read(at(side, PACKAGED_ICON)).unwrap()).unwrap();
            assert_eq!(picture.width(), side);
        }
        assert_eq!(change(data, true, ShipIcon::Royal).unwrap(), one, "its own files are replaced");
        assert_eq!(change(data, true, ShipIcon::Classic).unwrap(), one);
        assert!(!at(48, PACKAGED_ICON).exists() && !at(128, PACKAGED_ICON).exists());

        // A picture that the person put there stays.
        fs::write(at(48, PACKAGED_ICON), b"mine").unwrap();
        assert_eq!(change(data, true, ShipIcon::Forest).unwrap(), Shortcuts { changed: 0, refused: 1 });
        assert_eq!(fs::read(at(48, PACKAGED_ICON)).unwrap(), b"mine");
        assert!(!at(32, PACKAGED_ICON).exists());

        // The entry of an AppImage.
        write_whole(&data.join("applications").join(own_entry()), b"").unwrap();
        assert_eq!(change(data, false, ShipIcon::Forest).unwrap(), one);
        assert_eq!(fs::read(at(256, branding::APP_ID)).unwrap(), ShipIcon::Forest.png(256).unwrap());
    }
}
