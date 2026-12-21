//! Build script for embedding the Windows application icon and `VS_VERSION_INFO`
//! metadata into the `mbrowser` binary.
//!
//! Designed to work cleanly across Windows, Linux, macOS, and cross-compile
//! targets without requiring external crates or failing when `rc.exe` is absent.

fn main() {
    println!("cargo:rerun-if-changed=assets/icons/mbrowser.ico");
    println!("cargo:rerun-if-changed=build.rs");

    #[cfg(windows)]
    windows_rc::embed_resources();
}

#[cfg(windows)]
mod windows_rc {
    use std::env;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    pub fn embed_resources() {
        if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
            return;
        }
        if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
            println!(
                "cargo:warning=Skipping Windows .rc resource embedding for non-MSVC target environment"
            );
            return;
        }

        let manifest_dir = match env::var("CARGO_MANIFEST_DIR") {
            Ok(dir) => PathBuf::from(dir),
            Err(_) => return,
        };
        let out_dir = match env::var("OUT_DIR") {
            Ok(dir) => PathBuf::from(dir),
            Err(_) => return,
        };

        let icon_path = manifest_dir.join("assets").join("icons").join("mbrowser.ico");
        if !icon_path.is_file() {
            println!(
                "cargo:warning=Windows icon not found at {}; skipping resource embedding",
                icon_path.display()
            );
            return;
        }

        let Some(rc_exe) = find_rc_exe() else {
            println!(
                "cargo:warning=Windows SDK rc.exe not found; building without embedded icon and version metadata"
            );
            return;
        };

        let rc_path = out_dir.join("mbrowser.rc");
        let res_path = out_dir.join("mbrowser.res");

        let rc_contents = generate_rc(&icon_path);
        if let Err(err) = fs::write(&rc_path, rc_contents) {
            println!("cargo:warning=Failed to write {}: {err}", rc_path.display());
            return;
        }

        let status = Command::new(&rc_exe)
            .arg("/nologo")
            .arg("/fo")
            .arg(&res_path)
            .arg(&rc_path)
            .status();

        match status {
            Ok(s) if s.success() && res_path.is_file() => {
                println!("cargo:rustc-link-arg-bin=mbrowser={}", res_path.display());
            }
            Ok(s) => {
                println!(
                    "cargo:warning=rc.exe ({}) exited with status {s}; building without embedded resources",
                    rc_exe.display()
                );
            }
            Err(err) => {
                println!(
                    "cargo:warning=Failed to invoke rc.exe ({}): {err}; building without embedded resources",
                    rc_exe.display()
                );
            }
        }
    }

    fn generate_rc(icon_path: &Path) -> String {
        let escaped_icon = escape_rc_string(&icon_path.to_string_lossy());
        let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());
        let escaped_version = escape_rc_string(&version);
        let major = parse_u16_env("CARGO_PKG_VERSION_MAJOR");
        let minor = parse_u16_env("CARGO_PKG_VERSION_MINOR");
        let patch = parse_u16_env("CARGO_PKG_VERSION_PATCH");

        format!(
            concat!(
                "#pragma code_page(65001)\r\n",
                "1 ICON \"{icon}\"\r\n",
                "\r\n",
                "1 VERSIONINFO\r\n",
                "FILEVERSION {major},{minor},{patch},0\r\n",
                "PRODUCTVERSION {major},{minor},{patch},0\r\n",
                "FILEFLAGSMASK 0x3fL\r\n",
                "FILEFLAGS 0x0L\r\n",
                "FILEOS 0x40004L\r\n",
                "FILETYPE 0x1L\r\n",
                "FILESUBTYPE 0x0L\r\n",
                "BEGIN\r\n",
                "    BLOCK \"StringFileInfo\"\r\n",
                "    BEGIN\r\n",
                "        BLOCK \"040904b0\"\r\n",
                "        BEGIN\r\n",
                "            VALUE \"CompanyName\", \"mBrowser Project\"\r\n",
                "            VALUE \"FileDescription\", \"mBrowser\"\r\n",
                "            VALUE \"FileVersion\", \"{version}\"\r\n",
                "            VALUE \"InternalName\", \"mbrowser\"\r\n",
                "            VALUE \"LegalCopyright\", \"Copyright (c) 2026 The mBrowser Contributors\"\r\n",
                "            VALUE \"OriginalFilename\", \"mbrowser.exe\"\r\n",
                "            VALUE \"ProductName\", \"mBrowser\"\r\n",
                "            VALUE \"ProductVersion\", \"{version}\"\r\n",
                "        END\r\n",
                "    END\r\n",
                "    BLOCK \"VarFileInfo\"\r\n",
                "    BEGIN\r\n",
                "        VALUE \"Translation\", 0x0409, 1200\r\n",
                "    END\r\n",
                "END\r\n",
            ),
            icon = escaped_icon,
            major = major,
            minor = minor,
            patch = patch,
            version = escaped_version,
        )
    }

    fn parse_u16_env(key: &str) -> u16 {
        env::var(key).ok().and_then(|v| v.parse::<u16>().ok()).unwrap_or(0)
    }

    fn escape_rc_string(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        for ch in input.chars() {
            match ch {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\"\""),
                _ => out.push(ch),
            }
        }
        out
    }

    fn find_rc_exe() -> Option<PathBuf> {
        // 1. Check PATH first.
        if let Some(paths) = env::var_os("PATH") {
            for dir in env::split_paths(&paths) {
                let candidate = dir.join("rc.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }

        // 2. Search Windows 10/11 SDK kits, newest version first.
        let program_files_x86 = env::var_os("ProgramFiles(x86)")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Program Files (x86)"));
        let kits_bin = program_files_x86.join("Windows Kits").join("10").join("bin");

        let preferred_arches: &[&str] = match env::consts::ARCH {
            "aarch64" => &["arm64", "x64", "x86"],
            "x86" => &["x86", "x64"],
            _ => &["x64", "arm64", "x86"],
        };

        let mut versioned: Vec<(Vec<u32>, PathBuf)> = Vec::new();
        if let Ok(entries) = fs::read_dir(&kits_bin) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if let Some(ver) = parse_sdk_version(&name_str) {
                    versioned.push((ver, path));
                }
            }
        }
        versioned.sort_by(|a, b| b.0.cmp(&a.0));

        for (_ver, ver_dir) in versioned {
            for arch in preferred_arches {
                let candidate = ver_dir.join(arch).join("rc.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }

        // 3. Fallback for unversioned Windows Kits bin\<arch>\rc.exe layouts.
        for arch in preferred_arches {
            let candidate = kits_bin.join(arch).join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }

        None
    }

    fn parse_sdk_version(name: &str) -> Option<Vec<u32>> {
        let parts: Option<Vec<u32>> = name.split('.').map(|s| s.parse::<u32>().ok()).collect();
        parts.filter(|p| !p.is_empty())
    }
}
