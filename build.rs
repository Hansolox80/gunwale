//! Build script for embedding the Windows application icon and `VS_VERSION_INFO`
//! metadata into the `gunwale` binary.
//!
//! Designed to work cleanly across Windows, Linux, macOS, and cross-compile
//! targets without requiring external crates or failing when `rc.exe` is absent.

fn main() {
    println!("cargo:rerun-if-changed=assets/icons/gunwale.ico");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build");

    name_the_build();
    asset_minify::build_all();
    suffix_table::build();
    icons::build();
    web_process_libraries::build();
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // The libraries that Windows loads before `main` come from System32 only, not from the folder of the
        // program (LOAD_LIBRARY_SEARCH_SYSTEM32). `platform::search_only_the_system` does it for the others.
        println!("cargo:rustc-link-arg-bin=gunwale=/DEPENDENTLOADFLAG:0x800");
    }

    #[cfg(windows)]
    windows_rc::embed_resources();
}

/// `GW_BUILD`: the commit that is built. Two builds between two releases have the same version, and this
/// tells them apart. Source without its history (an archive) has none.
fn name_the_build() {
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git").args(args).output().ok().filter(|out| out.status.success())?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string()).filter(|text| !text.is_empty())
    };
    // Never the repository of a folder further up.
    if !std::path::Path::new(".git").exists() {
        return;
    }
    let Some(commit) = git(&["rev-parse", "--short=7", "HEAD"]) else { return };
    println!("cargo:rustc-env=GW_BUILD={commit}");
    let branch = git(&["symbolic-ref", "-q", "HEAD"]);
    for name in [Some("HEAD".to_string()), branch].into_iter().flatten() {
        if let Some(path) = git(&["rev-parse", "--git-path", &name]).filter(|path| std::path::Path::new(path).exists()) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}

#[path = "build/icons.rs"]
mod icons;
#[path = "build/minify.rs"]
mod minify;
#[path = "build/suffix_hash.rs"]
mod suffix_hash;

/// The libraries that go into the web processes of WebKitGTK (Linux only). Compiled with the C
/// compiler that Rust already links with; WebKit's headers come with its development package.
mod web_process_libraries {
    use std::env;
    use std::path::Path;
    use std::process::Command;

    const EXTENSION: &str = "src/platform/linux_extension.c";
    const EGL: &str = "src/platform/linux_egl.c";

    pub fn build() {
        println!("cargo:rerun-if-changed={EXTENSION}");
        println!("cargo:rerun-if-changed={EGL}");
        println!("cargo:rerun-if-env-changed=CC");
        if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
            return;
        }
        let flags = Command::new("pkg-config")
            .args(["--cflags", "webkit2gtk-web-extension-4.1"])
            .output()
            .unwrap_or_else(|e| panic!("could not run pkg-config: {e}"));
        assert!(flags.status.success(), "{}", String::from_utf8_lossy(&flags.stderr));
        compile(EXTENSION, "web_extension.so", &String::from_utf8_lossy(&flags.stdout));

        // Needs no development package. The file says why only these; an empty library is never used.
        if matches!(env::var("CARGO_CFG_TARGET_ARCH").as_deref(), Ok("x86_64" | "aarch64")) {
            compile(EGL, "egl.so", "-ldl -lpthread");
        } else {
            std::fs::write(out("egl.so"), "").expect("the output folder is writable");
        }
    }

    fn out(name: &str) -> std::path::PathBuf {
        Path::new(&env::var("OUT_DIR").unwrap_or_default()).join(name)
    }

    fn compile(source: &str, library: &str, flags: &str) {
        let compiler = env::var("CC").unwrap_or_else(|_| "cc".into());
        let mut words = compiler.split_whitespace();
        let status = Command::new(words.next().unwrap_or("cc"))
            .args(words)
            .args(["-shared", "-fPIC", "-Os", "-s", "-Wall"])
            // They run in the processes that read websites.
            .args(["-fstack-protector-strong", "-U_FORTIFY_SOURCE", "-D_FORTIFY_SOURCE=2", "-Wl,-z,relro,-z,now"])
            .args([source, "-o"])
            .arg(out(library))
            .args(flags.split_whitespace())
            .status()
            .unwrap_or_else(|e| panic!("could not run {compiler}: {e}"));
        assert!(status.success(), "could not compile {source}");
    }
}

/// Compact lookup table for `src/public_suffix.rs` (layout documented there).
mod suffix_table {
    use std::env;
    use std::fs;
    use std::path::Path;

    use super::suffix_hash::{Rule, SuffixHash};

    const RULES: &str = "filters/public_suffixes.txt";

    pub fn build() {
        println!("cargo:rerun-if-changed={RULES}");
        let (Ok(manifest), Ok(out_dir)) = (env::var("CARGO_MANIFEST_DIR"), env::var("OUT_DIR")) else { return };
        let path = Path::new(&manifest).join(RULES);
        let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let mut keys: Vec<u64> = text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//"))
            .map(|line| {
                let (rule, name) = match (line.strip_prefix('!'), line.strip_prefix("*.")) {
                    (Some(name), _) => (Rule::Exception, name),
                    (_, Some(name)) => (Rule::Wildcard, name),
                    _ => (Rule::Exact, line),
                };
                name.bytes().rev().fold(SuffixHash::new(), SuffixHash::push).key(rule)
            })
            .collect();
        keys.sort_unstable();
        keys.dedup();

        let mut table = Vec::with_capacity(257 * 2 + keys.len() * 4);
        for bucket in 0..=256u64 {
            let start = keys.partition_point(|key| key >> 32 < bucket);
            let start = u16::try_from(start).expect("the table holds at most 65,535 rules");
            table.extend_from_slice(&start.to_le_bytes());
        }
        for key in keys {
            table.extend_from_slice(&(key as u32).to_le_bytes());
        }
        fs::write(Path::new(&out_dir).join("public_suffixes.bin"), table)
            .unwrap_or_else(|e| panic!("failed to write the public suffix table: {e}"));
    }
}

mod asset_minify {
    use std::env;
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::minify;

    const CSS_FILES: &[&str] = &[
        "ui/shared/tokens.css",
        "ui/shared/motion.css",
        "ui/chrome/styles.css",
        "ui/pages/pages.css",
        "ui/pages/settings.css",
        "ui/pages/stats.css",
        "ui/pages/timemachine.css",
        "ui/pages/welcome.css",
        "ui/pages/error.css",
        "ui/overlay/overlay.css",
    ];

    const JS_FILES: &[&str] = &[
        "ui/shared/common.js",
        "ui/shared/newtab.js",
        "ui/shared/question.js",
        "ui/shared/link_preview.js",
        "ui/chrome/app.js",
        "ui/chrome/ntp.js",
        "ui/chrome/reorder.js",
        "ui/overlay/overlay.js",
        "ui/pages/lists.js",
        "ui/pages/history.js",
        "ui/pages/bookmarks.js",
        "ui/pages/downloads.js",
        "ui/pages/settings.js",
        "ui/pages/settings_search.js",
        "ui/pages/default_browser.js",
        "ui/pages/about.js",
        "ui/pages/notfound.js",
        "ui/pages/https_warning.js",
        "ui/pages/welcome.js",
        "ui/pages/passwords.js",
        "ui/pages/error.js",
        "ui/pages/stats.js",
        "ui/pages/timemachine.js",
        "ui/pages/timemachine_compare.js",
    ];

    const HTML_FILES: &[&str] = &[
        "ui/chrome/index.html",
        "ui/overlay/index.html",
        "ui/pages/history.html",
        "ui/pages/bookmarks.html",
        "ui/pages/downloads.html",
        "ui/pages/settings.html",
        "ui/pages/about.html",
        "ui/pages/notfound.html",
        "ui/pages/https_warning.html",
        "ui/pages/welcome.html",
        "ui/pages/timemachine.html",
        "ui/pages/passwords.html",
        "ui/pages/error.html",
        "ui/pages/stats.html",
    ];

    const JSON_FILES: &[&str] = &[
        "ui/locales/en.json",
        "ui/locales/pt-BR.json",
        "ui/locales/fr.json",
        "ui/locales/ru.json",
        "ui/locales/tr.json",
        "ui/locales/hi.json",
    ];

    pub fn build_all() {
        let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") else { return };
        let Ok(out_dir) = env::var("OUT_DIR") else { return };
        let manifest = PathBuf::from(manifest_dir);
        let min_root = PathBuf::from(out_dir).join("min");

        for rel in CSS_FILES {
            process(&manifest, &min_root, rel, minify::css);
        }
        for rel in JS_FILES {
            process(&manifest, &min_root, rel, minify::js);
        }
        for rel in HTML_FILES {
            process(&manifest, &min_root, rel, minify::html);
        }
        for rel in JSON_FILES {
            process(&manifest, &min_root, rel, minify::json);
        }
    }

    fn process(manifest: &Path, min_root: &Path, rel: &str, minifier: fn(&str) -> String) {
        println!("cargo:rerun-if-changed={rel}");
        let src_path = manifest.join(rel);
        let raw = fs::read_to_string(&src_path)
            .unwrap_or_else(|e| panic!("failed to read asset {}: {e}", src_path.display()));
        let minified = minifier(&draw_marks(manifest, raw));
        let mut packed = u32::try_from(minified.len()).expect("UI files are small").to_le_bytes().to_vec();
        packed.extend(miniz_oxide::deflate::compress_to_vec(minified.as_bytes(), 10));
        write(&min_root.join(rel), minified.as_bytes());
        write(&min_root.join(format!("{rel}.z")), &packed);
    }

    /// Pictures that the top bar draws itself. The engine opens a hidden page for each SVG file
    /// that an `<img>` or a CSS mask loads, about 0.5 MB each for as long as it is shown.
    const MARKS: &[(&str, &str)] = &[
        ("ship-mark", "assets/icons/ship-mark.svg"),
        ("ql-wikipedia", "assets/icons/quicklinks/wikipedia.svg"),
        ("ql-github", "assets/icons/quicklinks/github.svg"),
        ("ql-youtube", "assets/icons/quicklinks/youtube.svg"),
        ("ql-hackernews", "assets/icons/quicklinks/hackernews.svg"),
    ];

    /// Put the files of [`MARKS`] in place of the comment `<!-- marks -->`, as symbols for `<use>`.
    fn draw_marks(manifest: &Path, page: String) -> String {
        const PLACE: &str = "<!-- marks -->";
        if !page.contains(PLACE) {
            return page;
        }
        let symbols: String = MARKS
            .iter()
            .map(|(id, rel)| {
                println!("cargo:rerun-if-changed={rel}");
                let svg = fs::read_to_string(manifest.join(rel)).unwrap_or_else(|e| panic!("failed to read {rel}: {e}"));
                let svg = svg.trim().strip_prefix("<svg xmlns=\"http://www.w3.org/2000/svg\"").and_then(|s| s.strip_suffix("</svg>"));
                let body = svg.unwrap_or_else(|| panic!("{rel} is not a plain SVG file"));
                // The ship takes the colour of the text around it.
                format!("<symbol id=\"{id}\"{}</symbol>", body.replace("#eef1f6", "currentColor"))
            })
            .collect();
        page.replace(PLACE, &symbols)
    }

    fn write(dst_path: &Path, bytes: &[u8]) {
        if let Some(parent) = dst_path.parent() {
            fs::create_dir_all(parent)
                .unwrap_or_else(|e| panic!("failed to create {}: {e}", parent.display()));
        }
        if fs::read(dst_path).ok().as_deref() != Some(bytes) {
            fs::write(dst_path, bytes)
                .unwrap_or_else(|e| panic!("failed to write {}: {e}", dst_path.display()));
        }
    }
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

        let icon_path = manifest_dir.join("assets").join("icons").join("gunwale.ico");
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

        let rc_path = out_dir.join("gunwale.rc");
        let res_path = out_dir.join("gunwale.res");

        let manifest = manifest_dir.join("packaging").join("windows").join("gunwale.manifest");
        println!("cargo:rerun-if-changed={}", manifest.display());
        let rc_contents = generate_rc(&icon_path, &manifest);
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
                println!("cargo:rustc-link-arg-bin=gunwale={}", res_path.display());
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

    fn generate_rc(icon_path: &Path, manifest: &Path) -> String {
        let escaped_icon = escape_rc_string(&icon_path.to_string_lossy());
        let escaped_manifest = escape_rc_string(&manifest.to_string_lossy());
        let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".to_string());
        let escaped_version = escape_rc_string(&version);
        let major = parse_u16_env("CARGO_PKG_VERSION_MAJOR");
        let minor = parse_u16_env("CARGO_PKG_VERSION_MINOR");
        let patch = parse_u16_env("CARGO_PKG_VERSION_PATCH");

        format!(
            concat!(
                "#pragma code_page(65001)\r\n",
                "1 ICON \"{icon}\"\r\n",
                "1 24 \"{manifest}\"\r\n",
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
                "            VALUE \"CompanyName\", \"Gunwale Project\"\r\n",
                "            VALUE \"FileDescription\", \"Gunwale\"\r\n",
                "            VALUE \"FileVersion\", \"{version}\"\r\n",
                "            VALUE \"InternalName\", \"gunwale\"\r\n",
                "            VALUE \"LegalCopyright\", \"Copyright (c) 2026 The Gunwale Contributors\"\r\n",
                "            VALUE \"OriginalFilename\", \"gunwale.exe\"\r\n",
                "            VALUE \"ProductName\", \"Gunwale\"\r\n",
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
            manifest = escaped_manifest,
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
