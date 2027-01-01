//! Profiles: one person's work and home, or two people at one computer, kept apart. Each has everything
//! that the first one has (settings, session, history, bookmarks, passwords, extensions, cookies) in a
//! folder of its own, and a process of its own while one of its windows is open: `--profile=<id>`.
//!
//! That is all there is to it. Every file of the browser has its place in [`Paths`], so another folder is
//! another browser, with the lock and the channel that each folder has already ([`crate::launch`]). A
//! profile that is closed is only files. The main one stays where it always was and can't be deleted;
//! links of other programs, updates and the start with the system belong to it.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::{Config, Paths, each_known, known, load_json_or_default, save_json};
use crate::webapps::{WebApps, is_id};
use crate::workspaces::clean_name;
use crate::{launch, owner_only, platform, startup, vault};

/// What the command line says before the name or the id.
pub const ARGUMENT: &str = "--profile=";
/// Besides the main one. More than this and the list is no help any more.
pub const LIMIT: usize = 20;
/// Their folders, in the one of the main profile.
const FOLDER: &str = "profiles";
const LOCK_FILE: &str = "profiles.lock";
/// In the folder of a deleted profile until all of it is gone.
const ERASED: &str = "erased";
/// How often a file that is still in use is tried again. The rest goes with the next start.
const ERASE_TRIES: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Profile {
    #[serde(deserialize_with = "known")]
    pub id: String,
    #[serde(deserialize_with = "known")]
    pub name: String,
}

/// What `profiles.json` has. Without another profile there is no such file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Profiles {
    /// The name that the person gave to the main one.
    #[serde(deserialize_with = "known")]
    pub main: String,
    #[serde(deserialize_with = "each_known")]
    pub list: Vec<Profile>,
}

/// Why a profile is still there.
#[derive(Debug)]
pub enum NotDeleted {
    /// One of its windows is open.
    Open,
    Failed(io::Error),
}

static HERE: OnceLock<String> = OnceLock::new();

/// This process is the browser of the profile `id`. Said once, before anything of it is read.
pub fn enter(id: &str) {
    let _ = HERE.set(id.to_string());
}

/// The profile of this process. `None`: the main one.
pub fn here() -> Option<&'static str> {
    HERE.get().map(String::as_str)
}

/// The argument that leads back to this profile. Nothing for the main one.
pub fn argument() -> Option<String> {
    here().map(|id| format!("{ARGUMENT}{id}"))
}

impl Profiles {
    pub fn load(main: &Paths) -> Self {
        let mut all: Self = load_json_or_default(&file(main));
        all.list.retain(|p| is_id(&p.id));
        all
    }

    /// By its id, or by the name that a person writes on the command line.
    pub fn find(&self, text: &str) -> Option<&Profile> {
        let by_id = self.list.iter().find(|p| p.id == text);
        by_id.or_else(|| self.list.iter().find(|p| same(&p.name, text)))
    }

    /// `None`: only the main profile is there, and no window has to say which one it is. `unnamed` is
    /// what the main one is called until it gets a name.
    pub fn name<'a>(&'a self, id: Option<&str>, unnamed: &'a str) -> Option<&'a str> {
        match id {
            Some(id) => self.list.iter().find(|p| p.id == id).map(|p| p.name.as_str()),
            None if self.list.is_empty() => None,
            None if self.main.is_empty() => Some(unnamed),
            None => Some(&self.main),
        }
    }

    fn is_free(&self, name: &str) -> bool {
        !name.is_empty() && !same(&self.main, name) && !self.list.iter().any(|p| same(&p.name, name))
    }

    /// `seed`: a random number, which becomes the id. `None` when the name is empty or taken, or when
    /// there is no room.
    fn add(&mut self, name: &str, seed: u64) -> Option<String> {
        let (name, id) = (clean_name(name), format!("{seed:016x}"));
        if !self.is_free(&name) || self.list.len() >= LIMIT || self.list.iter().any(|p| p.id == id) {
            return None;
        }
        self.list.push(Profile { id: id.clone(), name });
        Some(id)
    }

    fn rename(&mut self, id: Option<&str>, name: &str) -> bool {
        let name = clean_name(name);
        let old = match id {
            Some(id) => self.list.iter_mut().find(|p| p.id == id).map(|p| &mut p.name),
            None => Some(&mut self.main),
        };
        let Some(old) = old.map(std::mem::take) else { return false };
        let free = self.is_free(&name);
        let new = if free { name } else { old };
        match id {
            Some(id) => self.list.iter_mut().filter(|p| p.id == id).for_each(|p| p.name.clone_from(&new)),
            None => self.main = new,
        }
        free
    }
}

/// Two names that only differ in capital letters are the same one.
fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn file(main: &Paths) -> std::path::PathBuf {
    main.config_dir.join("profiles.json")
}

/// Changes the list, which every open profile can do at the same time.
fn change<T>(main: &Paths, change: impl FnOnce(&mut Profiles) -> Option<T>) -> io::Result<Option<T>> {
    owner_only::create_dir(&main.config_dir)?;
    let lock = File::options().create(true).truncate(false).write(true).open(main.config_dir.join(LOCK_FILE))?;
    // A file system without locks: the list is still written in one step.
    let _ = lock.lock();
    let mut all = Profiles::load(main);
    let done = change(&mut all);
    if done.is_some() {
        save_json(&file(main), &all)?;
    }
    Ok(done)
}

/// A new profile and its folder. It starts with the language and the look of `like`, and with nothing
/// else of it. Returns the id, or `None` as [`Profiles::add`] does.
pub fn create(main: &Paths, name: &str, seed: u64, like: &Config) -> io::Result<Option<String>> {
    let mut all = Profiles::load(main);
    let Some(id) = all.add(name, seed) else { return Ok(None) };
    let paths = main.of_profile(&id);
    // First its folder: one that is in the list can be opened.
    owner_only::create_dir(&paths.config_dir)?;
    let settings = Config {
        language: like.language.clone(),
        appearance: like.appearance.clone(),
        onboarding_completed: true,
        ..Config::default()
    };
    save_json(&paths.config_file(), &settings)?;
    change(main, |all| all.add(name, seed))
}

/// An `id` of `None` is the main profile. False: the name is empty or another one has it.
pub fn rename(main: &Paths, id: Option<&str>, name: &str) -> io::Result<bool> {
    change(main, |all| all.rename(id, name).then_some(())).map(|done| done.is_some())
}

pub fn is_open(main: &Paths, id: Option<&str>) -> bool {
    let paths = id.map_or_else(|| main.clone(), |id| main.of_profile(id));
    here() == id || launch::is_open(&paths.data_dir)
}

/// Takes the profile out of the list and erases everything of it, except the files that the person
/// downloaded. The key of its passwords goes first and the large folders last, on a thread of their own.
pub fn delete(main: &Paths, id: &str) -> Result<(), NotDeleted> {
    if !is_id(id) || !Profiles::load(main).list.iter().any(|p| p.id == id) {
        return Err(NotDeleted::Failed(io::ErrorKind::NotFound.into()));
    }
    if is_open(main, Some(id)) {
        return Err(NotDeleted::Open);
    }
    let paths = main.of_profile(id);
    // From here on it can't be opened any more.
    change(main, |all| {
        all.list.retain(|p| p.id != id);
        Some(())
    })
    .map_err(NotDeleted::Failed)?;
    WebApps::load(&paths).list.iter().for_each(crate::webapps::WebApp::remove_shortcuts);
    if let Err(e) = vault::Vault::erase(&paths.data_dir) {
        tracing::warn!("the passwords of the deleted profile go with its folder: {e}");
    }
    let folder = main.data_dir.join(FOLDER).join(id);
    owner_only::create_file(&folder.join(ERASED)).map_err(NotDeleted::Failed)?;
    platform::forget_engine_store(id);
    let _ = std::thread::Builder::new().name("erase-profile".into()).spawn(move || erase(&folder));
    Ok(())
}

/// The mark stays until nothing else is left, so that a start after this one can go on with it.
fn erase(folder: &Path) {
    for n in 0..ERASE_TRIES {
        if n > 0 {
            // The engine of a window that has just closed still holds some files.
            std::thread::sleep(Duration::from_millis(500));
        }
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        let mut left = false;
        for entry in entries.filter(|e| e.file_name() != ERASED) {
            let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            let gone = if is_folder { fs::remove_dir_all(entry.path()) } else { fs::remove_file(entry.path()) };
            left |= gone.is_err();
        }
        if !left && fs::remove_dir_all(folder).is_ok() {
            return;
        }
    }
    tracing::warn!("files of a deleted profile are still in use: they go with the next start");
}

/// What an earlier start could not erase. Only folders with the mark: a list that can't be read must
/// never cost a profile.
pub fn erase_leftovers(main: &Paths) {
    let folders = fs::read_dir(main.data_dir.join(FOLDER)).into_iter().flatten().flatten();
    for folder in folders.map(|e| e.path()).filter(|dir| dir.join(ERASED).is_file()) {
        erase(&folder);
    }
}

/// Opens a window of the profile. The one that runs already answers, as for any start of the program.
pub fn open(id: Option<&str>, urls: &[String]) -> io::Result<()> {
    let mut command = Command::new(startup::program()?);
    // Before the arguments: it takes the environment of this program back to what it was at its start.
    platform::update::as_launched(&mut command);
    if let Some(dir) = Paths::user_data_dir() {
        let mut arg = OsString::from(launch::USER_DATA_DIR_ARGUMENT);
        arg.push(dir.as_os_str());
        command.arg(arg);
    }
    command.args(id.map(|id| format!("{ARGUMENT}{id}")));
    if !urls.is_empty() {
        command.arg("--").args(urls);
    }
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    platform::update::start_apart(&mut command)
}

/// What the uninstaller doesn't find by itself: shortcuts of installed sites, and with `data` the keys
/// that the keyring of the system has.
pub fn forget_outside(main: &Paths, data: bool) {
    for profile in Profiles::load(main).list {
        let paths = main.of_profile(&profile.id);
        WebApps::load(&paths).list.iter().for_each(crate::webapps::WebApp::remove_shortcuts);
        if data && let Err(e) = vault::Vault::erase(&paths.data_dir) {
            tracing::warn!("the passwords of a profile go with its folder: {e}");
        }
    }
}

/// Whether a profile besides this one is open.
pub fn other_open(main: &Paths) -> bool {
    let ids = Profiles::load(main).list.into_iter().map(|p| Some(p.id)).chain([None]);
    ids.filter(|id| here() != id.as_deref()).any(|id| is_open(main, id.as_deref()))
}

impl Paths {
    /// Where the profile `id` has everything, when these are the places of the main one.
    pub fn of_profile(&self, id: &str) -> Self {
        Self::under(&self.data_dir.join(FOLDER).join(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main_paths() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(dir.path());
        (dir, paths)
    }

    #[test]
    fn a_name_belongs_to_one_profile() {
        let (_dir, main) = main_paths();
        let like = Config { language: "fr".into(), ..Config::default() };
        assert_eq!(Profiles::load(&main).name(None, "Main"), None, "one profile needs no name");
        let work = create(&main, "  Work\n\u{202e} ", 0xab, &like).unwrap().unwrap();
        assert_eq!(work, "00000000000000ab");
        assert_eq!(create(&main, "work", 1, &like).unwrap(), None, "taken");
        assert_eq!(create(&main, " \u{200b} ", 1, &like).unwrap(), None, "nothing that can be read");
        let all = Profiles::load(&main);
        assert_eq!(all.name(None, "Main"), Some("Main"));
        assert_eq!(all.name(Some(&work), "Main"), Some("Work"));
        assert_eq!(all.find("WORK"), all.find(&work));
        assert!(all.find("").is_none() && all.find("../..").is_none());

        assert!(rename(&main, None, "Home").unwrap());
        assert!(!rename(&main, Some(&work), "home").unwrap(), "the main one has it");
        assert!(rename(&main, Some(&work), "WORK").unwrap(), "its own name in capitals");
        assert!(!rename(&main, Some("0000000000000001"), "x").unwrap());
        let all = Profiles::load(&main);
        assert_eq!((all.name(None, "Main"), all.name(Some(&work), "Main")), (Some("Home"), Some("WORK")));
        for n in 0..LIMIT as u64 {
            let _ = create(&main, &format!("n {n}"), 0x100 + n, &like).unwrap();
        }
        assert_eq!(Profiles::load(&main).list.len(), LIMIT);
    }

    #[test]
    fn a_new_profile_has_the_look_and_nothing_else() {
        let (_dir, main) = main_paths();
        let mut like = Config { language: "ru".into(), home_page: "https://a.test/".into(), ..Config::default() };
        like.appearance.ui_scale = 110;
        like.updates.skipped_version = "9".into();
        let id = create(&main, "Work", 1, &like).unwrap().unwrap();
        let paths = main.of_profile(&id);
        let made = crate::config::load_config(&paths.config_file());
        assert_eq!((made.language.as_str(), made.appearance), ("ru", like.appearance));
        assert!(made.onboarding_completed);
        assert_eq!((made.home_page, made.updates), (Config::default().home_page, Config::default().updates));
    }

    #[test]
    fn no_two_profiles_have_a_file_in_common() {
        let (_dir, main) = main_paths();
        let (a, b) = (main.of_profile("00000000000000aa"), main.of_profile("00000000000000bb"));
        let places = |p: &Paths| {
            [
                p.config_file(),
                p.session_file(),
                p.storage_file(),
                p.time_machine_file(),
                p.userscripts_file(),
                p.workspaces_file(),
                p.apps_file(),
                p.app_icons_dir(),
                p.extensions_file(),
                p.extensions_dir(),
                p.filters_dir(),
                p.notes_file(),
                p.web_data_dir.clone(),
            ]
        };
        for (x, y) in [(&main, &a), (&main, &b), (&a, &b)] {
            for (x, y) in places(x).iter().zip(&places(y)) {
                assert!(!x.starts_with(y) && !y.starts_with(x), "{} and {}", x.display(), y.display());
            }
        }
    }

    #[test]
    fn deleting_one_leaves_the_others_and_waits_until_it_is_closed() {
        let (_dir, main) = main_paths();
        let like = Config::default();
        let [a, b] = [("a", 1), ("b", 2)].map(|(name, seed)| create(&main, name, seed, &like).unwrap().unwrap());
        for paths in [&main, &main.of_profile(&a), &main.of_profile(&b)] {
            fs::create_dir_all(&paths.web_data_dir).unwrap();
            fs::write(paths.web_data_dir.join("Cookies"), "x").unwrap();
        }
        let request = launch::LaunchRequest::default();
        let held = launch::start(&main.of_profile(&a).data_dir, &request);
        assert!(matches!(held, launch::Launch::First(_)));
        assert!(matches!(delete(&main, &a), Err(NotDeleted::Open)));
        assert!(Profiles::load(&main).find(&a).is_some());
        drop(held);

        delete(&main, &a).unwrap();
        let folder = main.data_dir.join(FOLDER);
        for _ in 0..100 {
            if !folder.join(&a).exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!folder.join(&a).exists());
        assert!(main.web_data_dir.join("Cookies").is_file());
        assert!(main.of_profile(&b).web_data_dir.join("Cookies").is_file());
        assert_eq!(Profiles::load(&main).list.len(), 1);
        for wrong in ["", "..", &a, "../../x"] {
            assert!(matches!(delete(&main, wrong), Err(NotDeleted::Failed(_))), "{wrong}");
        }
        assert!(main.config_dir.is_dir());
    }

    #[test]
    fn only_what_was_deleted_goes_at_the_next_start() {
        let (_dir, main) = main_paths();
        let id = create(&main, "a", 1, &Config::default()).unwrap().unwrap();
        // The list is lost, as after a disk error.
        fs::write(file(&main), "{").unwrap();
        erase_leftovers(&main);
        assert!(main.of_profile(&id).config_file().is_file());
        let folder = main.data_dir.join(FOLDER).join(&id);
        fs::write(folder.join(ERASED), "").unwrap();
        erase_leftovers(&main);
        assert!(!folder.exists());
    }

    #[test]
    fn a_list_written_by_hand_leads_nowhere() {
        let (_dir, main) = main_paths();
        fs::create_dir_all(&main.config_dir).unwrap();
        let text = r#"{"main":7,"list":[{"id":"../../x","name":"a"},3,{"id":"00000000000000ab","name":"b"}]}"#;
        fs::write(file(&main), text).unwrap();
        let all = Profiles::load(&main);
        assert_eq!(all.list.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["00000000000000ab"]);
    }
}
