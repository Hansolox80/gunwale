//! Whether the links of other programs open here, as the system says at the moment that it is asked, and
//! what a person can do about it from this copy. Nothing of it is kept: Settings asks when it is opened
//! and each time that the person comes back to it, and nobody watches meanwhile.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// What the system answers. `None`: it didn't say.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Standing {
    /// `http` and `https` addresses open here.
    pub links: Option<bool>,
    /// HTML files of this computer do.
    pub files: Option<bool>,
    pub way: Way,
}

/// How this copy can become the default browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Way {
    /// The person chooses in the settings of the system, which open at the right place.
    Settings,
    /// The system asks the person itself.
    Asks,
    /// The desktop has a list for it that belongs to the person.
    Sets,
    /// Links are sent to a copy that isn't there any more: an AppImage that was moved.
    Repairs,
    /// Not from here: the system only offers programs that were installed.
    Installed,
}

/// The program of a command line of the system, as `"C:\a b\x.exe" -- "%1"` or `/usr/bin/x %U`.
pub fn program_of(command: &str) -> Option<&str> {
    let command = command.trim_start();
    let program = match command.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next(),
        None => command.split_whitespace().next(),
    };
    program.filter(|program| !program.is_empty())
}

/// The same for the `Exec` line of a desktop entry, whose quoted texts have signs of their own.
pub fn program_of_entry(exec: &str) -> Option<PathBuf> {
    let exec = exec.trim_start();
    let mut program = String::new();
    match exec.strip_prefix('"') {
        Some(quoted) => {
            let mut letters = quoted.chars();
            loop {
                match letters.next()? {
                    '"' => break,
                    '\\' => program.push(letters.next()?),
                    letter => program.push(letter),
                }
            }
        }
        None => program.push_str(exec.split_whitespace().next()?),
    }
    // Alone it stands for the links that are opened.
    (!program.is_empty()).then(|| program.replace("%%", "%").into())
}

/// The entry that a copy without an installer writes for the desktop: the one of the packages, with the
/// place of this file in it.
pub fn desktop_entry(program: &Path, icon: Option<&Path>) -> String {
    const PACKAGED: &str = include_str!("../packaging/linux/gunwale.desktop");
    let program = program.to_string_lossy();
    // Quotes only where they are needed: `xdg-mime` takes them for a part of the name, and passes over the entry.
    let is_plain = program.chars().all(|c| c.is_alphanumeric() || "/._-+".contains(c));
    let exec = if is_plain { program.into_owned() } else { crate::startup::escape_desktop_exec_arg(&program) };
    let mut entry = String::with_capacity(PACKAGED.len() + 256);
    for line in PACKAGED.lines() {
        match (line.strip_prefix("Exec="), icon) {
            (Some(command), _) => {
                let arguments = command.split_once(' ').map(|(_, arguments)| arguments);
                entry.push_str("Exec=");
                entry.push_str(&exec);
                if let Some(arguments) = arguments {
                    entry.push(' ');
                    entry.push_str(arguments);
                }
            }
            (None, Some(icon)) if line.starts_with("Icon=") => {
                entry.push_str("Icon=");
                entry.push_str(&icon.to_string_lossy().replace('\\', "\\\\"));
            }
            _ => entry.push_str(line),
        }
        entry.push('\n');
    }
    entry
}

/// The same for XFCE, which has a list of browsers of its own. `%s` is the address. `None` for a place with
/// a sign that XFCE can't read in a command (tried with 4.18: it opens nothing then).
pub fn xfce_helper(program: &Path, icon: Option<&Path>) -> Option<String> {
    let program = program.to_string_lossy();
    if program.contains(|c: char| c.is_control() || "\"`$\\;".contains(c)) {
        return None;
    }
    let name = crate::branding::APP_NAME;
    let icon = icon.map_or("web-browser".into(), |icon| icon.to_string_lossy());
    Some(format!(
        "[Desktop Entry]\nVersion=1.0\nType=X-XFCE-Helper\nName={name}\nIcon={icon}\nStartupNotify=true\n\
         X-XFCE-Category=WebBrowser\nX-XFCE-Commands=\"{program}\"\nX-XFCE-CommandsWithParameter=\"{program}\" \"%s\"\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_of_a_command_is_read_whole() {
        assert_eq!(program_of(r#""C:\Meus programas\Navegação\gunwale.exe" -- "%1""#), Some(r"C:\Meus programas\Navegação\gunwale.exe"));
        assert_eq!(program_of(r"C:\x\gunwale.exe %1"), Some(r"C:\x\gunwale.exe"));
        for nothing in ["", "   ", "\"\" %1", "\""] {
            assert_eq!(program_of(nothing), None, "{nothing:?}");
        }
    }

    #[test]
    fn a_copy_without_an_installer_names_its_own_file() {
        let entry = desktop_entry(Path::new("/home/a/Meus Programas/Gunwale 100%$.AppImage"), Some(Path::new("/home/a/i.png")));
        let lines: Vec<&str> = entry.lines().collect();
        let program = r#""/home/a/Meus Programas/Gunwale 100%%\\$.AppImage""#;
        assert!(lines.contains(&format!("Exec={program} %U").as_str()), "{entry}");
        assert!(lines.contains(&format!("Exec={program} --private").as_str()), "{entry}");
        assert!(lines.contains(&format!("Exec={program} --new-window").as_str()), "{entry}");
        assert!(lines.contains(&"Icon=/home/a/i.png"));
        assert!(entry.contains("x-scheme-handler/http;x-scheme-handler/https;"));
        assert!(!entry.contains("Exec=gunwale"));
        // As it is read back, once the file's own signs are gone.
        let read = |exec: &str| program_of_entry(&exec.replace(r"\\", r"\"));
        assert_eq!(read(&format!("{program} %U")), Some("/home/a/Meus Programas/Gunwale 100%$.AppImage".into()));
        assert_eq!(read("gunwale %U"), Some("gunwale".into()));
        let plain = desktop_entry(Path::new("/home/a/Aplicações/gunwale"), None);
        assert!(plain.lines().any(|line| line == "Exec=/home/a/Aplicações/gunwale %U"), "{plain}");
        for broken in ["", "\"", "\"/a", "\"\" %U"] {
            assert_eq!(read(broken), None, "{broken:?}");
        }
    }

    #[test]
    fn xfce_gets_the_place_of_this_copy_and_the_address() {
        let helper = xfce_helper(Path::new("/home/a/Meus Programas/Gunwale 100%.AppImage"), None).unwrap();
        let program = r#""/home/a/Meus Programas/Gunwale 100%.AppImage""#;
        assert!(helper.contains(&format!("\nX-XFCE-Commands={program}\n")), "{helper}");
        assert!(helper.contains(&format!("\nX-XFCE-CommandsWithParameter={program} \"%s\"\n")), "{helper}");
        for unreadable in ["/a/b$c", "/a/b;c", "/a/b\"c", "/a/b\nExec=c"] {
            assert_eq!(xfce_helper(Path::new(unreadable), None), None, "{unreadable:?}");
        }
    }

    #[test]
    fn what_the_packages_offer_is_what_is_asked_for() {
        let windows = include_str!("../packaging/windows/installer.nsi");
        for kind in ["\"http\"", "\"https\"", "\".htm\"", "\".html\""] {
            assert!(windows.contains(&format!("{kind} \"${{PROGID}}\"")), "{kind}");
        }
        // An address never becomes an option of the program.
        assert!(windows.contains(r#"'"$INSTDIR\${APP_EXE}" -- "%1"'"#));
        let mac = include_str!("../packaging/macos/build_app.sh");
        for kind in ["<string>http</string>", "<string>https</string>", "<string>public.html</string>"] {
            assert!(mac.contains(kind), "{kind}");
        }
    }
}
