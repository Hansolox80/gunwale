//! Files and folders that only the person who owns the profile may read.
//!
//! The folders of the profile are `0700` and what is inside gives nothing to the group or to
//! others, also in profiles made by older versions. Windows needs none of this: a new file there
//! takes the access list of the profile folder, which is already the person's alone.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io;
use std::path::Path;

use crate::config::Paths;

/// Create `dir` and its missing parents.
pub fn create_dir(dir: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Create or empty a file.
pub fn create_file(path: &Path) -> io::Result<File> {
    open(path, true)
}

/// Create a file that is not there yet, not even as a link.
pub fn create_new_file(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Make sure that a file exists before a library opens it: SQLite would create it readable by the
/// group, and gives its `-wal` and `-shm` files the access of the database.
pub fn prepare_file(path: &Path) -> io::Result<()> {
    open(path, false).map(drop)
}

fn open(path: &Path, truncate: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(truncate);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    // The mode above is for new files only.
    close_to_others(path);
    Ok(file)
}

/// Create the folders of the profile, or take them back from the group and from others. After
/// this nobody else reaches what is inside, whatever its own permissions say.
pub fn protect_profile(paths: &Paths) {
    let root = std::env::var_os(Paths::PROFILE_DIR_ENV).filter(|dir| !dir.is_empty());
    let folders = [paths.config_dir.as_path(), paths.data_dir.as_path(), paths.web_data_dir.as_path()];
    for dir in root.as_deref().map(Path::new).into_iter().chain(folders) {
        if let Err(e) = create_dir(dir) {
            tracing::warn!("could not create {}: {e}", dir.display());
        }
    }
    // The folder that somebody chose for a profile can hold other things: it stays as it is.
    folders.into_iter().for_each(close_to_others);
    for name in crate::platform::ENGINE_DATABASES {
        let _ = prepare_file(&paths.web_data_dir.join(name));
    }
}

/// The files of a profile made by an older version: settings, session, databases, cookies and
/// what sites stored. Not the engine's cache, which can hold thousands.
pub fn protect_files(paths: &Paths) {
    let folders = [&paths.config_dir, &paths.data_dir, &paths.web_data_dir, &paths.web_data_dir.join("localstorage")];
    for dir in folders {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            // Never through a link: it may lead out of the profile.
            if entry.file_type().is_ok_and(|kind| !kind.is_symlink()) {
                close_to_others(&entry.path());
            }
        }
    }
}

#[cfg(unix)]
fn close_to_others(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(mode) = fs::metadata(path).map(|m| m.permissions().mode()) else { return };
    if mode & 0o077 != 0
        && let Err(e) = fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o700))
    {
        tracing::warn!("could not protect {}: {e}", path.display());
    }
}

#[cfg(not(unix))]
fn close_to_others(_path: &Path) {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn open_to_all(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[test]
    fn a_new_profile_is_closed_from_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(&dir.path().join("profile"));
        protect_profile(&paths);
        assert_eq!([mode(&paths.config_dir), mode(&paths.data_dir), mode(&paths.web_data_dir)], [0o700; 3]);

        crate::config::save_json(&paths.config_file(), &crate::config::Config::default()).unwrap();
        assert_eq!(mode(&paths.config_file()), 0o600);
        let store = crate::storage::Store::open(&paths.storage_file()).unwrap();
        for file in fs::read_dir(&paths.data_dir).unwrap().flatten().filter(|f| f.path().is_file()) {
            assert_eq!(mode(&file.path()), 0o600, "{}", file.path().display());
        }
        drop(store);
        let vault = dir.path().join("vault.sqlite3");
        crate::vault::Vault::open_with_key(&vault, [7; 32]).unwrap();
        assert_eq!(mode(&vault), 0o600);
    }

    #[test]
    fn an_older_profile_is_repaired_and_links_are_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        open_to_all(dir.path(), 0o755);
        let paths = Paths::under(dir.path());
        let stored = paths.web_data_dir.join("localstorage");
        fs::create_dir_all(&stored).unwrap();
        fs::create_dir_all(&paths.config_dir).unwrap();
        let files = [
            paths.config_file(),
            paths.data_dir.join("storage.sqlite3"),
            paths.web_data_dir.join("cookies"),
            stored.join("https_a.test_0.localstorage"),
        ];
        for file in &files {
            fs::write(file, "x").unwrap();
            open_to_all(file, 0o664);
        }
        for folder in [&paths.config_dir, &paths.data_dir, &paths.web_data_dir, &stored] {
            open_to_all(folder, 0o775);
        }
        let outside = dir.path().join("outside.txt");
        fs::write(&outside, "x").unwrap();
        open_to_all(&outside, 0o644);
        symlink(&outside, paths.data_dir.join("link")).unwrap();

        protect_profile(&paths);
        protect_files(&paths);
        for file in &files {
            assert_eq!(mode(file), 0o600, "{}", file.display());
            assert_eq!(fs::read_to_string(file).unwrap(), "x");
        }
        assert_eq!([mode(&paths.config_dir), mode(&paths.data_dir), mode(&stored)], [0o700; 3]);
        assert_eq!([mode(&outside), mode(dir.path())], [0o644, 0o755], "what is not of the profile");
    }
}
