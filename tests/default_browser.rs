//! The default browser of a Linux desktop, with the real lists of the desktop in a folder of the test.
#![cfg(target_os = "linux")]

use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

use gunwale::default_browser::{Standing, Way};
use gunwale::{branding, platform};

const SOON: Duration = Duration::from_secs(20);

fn standing() -> Standing {
    let (tell, told) = mpsc::channel();
    platform::default_browser(move |standing| tell.send(standing).unwrap());
    told.recv_timeout(SOON).expect("an answer")
}

/// What stands in the lists now. GIO hears of a change by another program a moment later.
fn standing_until(wanted: impl Fn(&Standing) -> bool) -> Standing {
    let mut last = standing();
    for _ in 0..50 {
        if wanted(&last) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        last = standing();
    }
    last
}

fn make() -> bool {
    let (tell, told) = mpsc::channel();
    platform::make_default_browser(move |done| tell.send(done).unwrap());
    told.recv_timeout(SOON).expect("an answer")
}

// One test for each process: the folders of the desktop are read once in a process.
#[test]
fn the_desktop_decides_and_a_copy_without_a_package_can_be_chosen() {
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    let write = |file: &Path, text: &str| {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    let kinds = "MimeType=text/html;application/xhtml+xml;x-scheme-handler/http;x-scheme-handler/https;x-scheme-handler/mailto;";
    write(&at("system/applications/other.desktop"), &format!("[Desktop Entry]\nType=Application\nName=Other\nExec=/bin/true %U\n{kinds}\n"));
    let lists = at("config/mimeapps.list");
    write(&lists, "[Default Applications]\nx-scheme-handler/http=other.desktop\nx-scheme-handler/https=other.desktop\nx-scheme-handler/mailto=other.desktop\ntext/html=other.desktop\n");
    // SAFETY: the only test of this program, before anything reads the environment.
    unsafe {
        std::env::set_var("XDG_DATA_HOME", at("data"));
        std::env::set_var("XDG_CONFIG_HOME", at("config"));
        std::env::set_var("XDG_DATA_DIRS", at("system"));
        std::env::set_var("XDG_CONFIG_DIRS", at("none"));
        std::env::remove_var("XDG_CURRENT_DESKTOP");
    }
    assert_eq!(standing(), Standing { links: Some(false), files: Some(false), way: Way::Sets });
    let entry = at("data/applications").join(format!("{}.desktop", branding::APP_ID));
    assert!(!entry.exists(), "asking writes nothing");

    assert!(make());
    let ours = |standing: &Standing| standing.links == Some(true);
    assert_eq!(standing(), Standing { links: Some(true), files: Some(true), way: Way::Sets }, "known at once");
    let written = fs::read_to_string(&lists).unwrap();
    assert!(written.contains("x-scheme-handler/mailto=other.desktop"), "what is not ours stays: {written}");
    let program = std::env::current_exe().unwrap();
    assert!(fs::read_to_string(&entry).unwrap().contains(&format!("Exec={} %U", program.display())));

    // The file goes to another folder: the entry still names the old one.
    let good = fs::read_to_string(&entry).unwrap();
    write(&entry, &good.replace(&*program.to_string_lossy(), "/nowhere/Gunwale.AppImage"));
    let moved = standing_until(|standing| !ours(standing));
    assert_eq!(moved, Standing { links: Some(false), files: Some(false), way: Way::Repairs });
    assert!(make());
    assert_eq!(standing_until(ours).links, Some(true), "one click and links arrive again");

    // Another program takes it, outside.
    write(&lists, "[Default Applications]\nx-scheme-handler/http=other.desktop\nx-scheme-handler/https=other.desktop\n");
    assert_eq!(standing_until(|standing| !ours(standing)).links, Some(false));
}

/// XFCE has a list of its own, and its `xdg-open` reads only that one: a browser that only GIO knows is
/// not the one that opens there. The stand-in for `xdg-settings` does what the real one does on XFCE.
#[test]
fn xfce_has_to_choose_it_too() {
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    let tool = at("bin/xdg-settings");
    fs::create_dir_all(at("bin")).unwrap();
    fs::create_dir_all(at("config/xfce4")).unwrap();
    fs::write(at("config/xfce4/helpers.rc"), "WebBrowser=firefox\nMailReader=x\n").unwrap();
    let script = r#"#!/bin/sh
list="$XDG_CONFIG_HOME/xfce4/helpers.rc"
if [ "$1" = get ]; then sed -n 's/^WebBrowser=\(.*\)/\1.desktop/p' "$list"; exit; fi
grep -v '^WebBrowser=' "$list" > "$list.new"; echo "WebBrowser=${3%.desktop}" >> "$list.new"; mv "$list.new" "$list"
"#;
    fs::write(&tool, script).unwrap();
    fs::set_permissions(&tool, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // The other programs get what this process was started with, so it has to be another process.
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "in_xfce", "--ignored", "--nocapture"])
        .env("XDG_CURRENT_DESKTOP", "XFCE")
        .env("XDG_DATA_HOME", at("data"))
        .env("XDG_CONFIG_HOME", at("config"))
        .env("XDG_DATA_DIRS", at("system"))
        .env("XDG_CONFIG_DIRS", at("none"))
        .env("PATH", format!("{}:{}", at("bin").display(), std::env::var("PATH").unwrap()))
        .output()
        .unwrap();
    assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
}

#[test]
#[ignore = "started by xfce_has_to_choose_it_too"]
fn in_xfce() {
    let config = std::env::var("XDG_CONFIG_HOME").unwrap();
    let list = Path::new(&config).join("xfce4/helpers.rc");
    assert!(make());
    assert_eq!(standing().links, Some(true));
    assert!(fs::read_to_string(&list).unwrap().contains(&format!("WebBrowser={}", branding::APP_ID)));
    let helper = Path::new(&std::env::var("XDG_DATA_HOME").unwrap()).join("xfce4/helpers").join(format!("{}.desktop", branding::APP_ID));
    let command = format!("X-XFCE-CommandsWithParameter=\"{}\" \"%s\"", std::env::current_exe().unwrap().display());
    assert!(fs::read_to_string(helper).unwrap().contains(&command));
    // Chosen in the settings of XFCE: GIO still says that it is this one.
    fs::write(&list, "WebBrowser=firefox\n").unwrap();
    assert_eq!(standing().links, Some(false));
}
