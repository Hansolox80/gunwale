//! Build script for embedding the Windows application icon and `VS_VERSION_INFO`
//! metadata into the `gunwale` binary.
//!
//! Designed to work cleanly across Windows, Linux, macOS, and cross-compile
//! targets without requiring external crates or failing when `rc.exe` is absent.

fn main() {
    println!("cargo:rerun-if-changed=assets/icons/gunwale.ico");
    println!("cargo:rerun-if-changed=assets/icons/ship-mark.svg");
    println!("cargo:rerun-if-changed=build.rs");

    asset_minify::build_all();

    #[cfg(windows)]
    windows_rc::embed_resources();
}

mod asset_minify {
    use std::env;
    use std::fs;
    use std::path::{Path, PathBuf};

    const CSS_FILES: &[&str] = &[
        "ui/shared/tokens.css",
        "ui/shared/motion.css",
        "ui/chrome/styles.css",
        "ui/pages/pages.css",
        "ui/pages/error.css",
        "ui/overlay/overlay.css",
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
        "ui/pages/passwords.html",
        "ui/pages/error.html",
        "ui/pages/stats.html",
    ];

    const JSON_FILES: &[&str] = &[
        "ui/locales/en.json",
        "ui/locales/pt-BR.json",
    ];

    pub fn build_all() {
        let Ok(manifest_dir) = env::var("CARGO_MANIFEST_DIR") else { return };
        let Ok(out_dir) = env::var("OUT_DIR") else { return };
        let manifest = PathBuf::from(manifest_dir);
        let min_root = PathBuf::from(out_dir).join("min");

        for rel in CSS_FILES {
            process(&manifest, &min_root, rel, minify_css);
        }
        for rel in HTML_FILES {
            process(&manifest, &min_root, rel, minify_html);
        }
        for rel in JSON_FILES {
            process(&manifest, &min_root, rel, minify_json);
        }
    }

    fn process(manifest: &Path, min_root: &Path, rel: &str, minifier: fn(&str) -> String) {
        println!("cargo:rerun-if-changed={rel}");
        let src_path = manifest.join(rel);
        let raw = fs::read_to_string(&src_path)
            .unwrap_or_else(|e| panic!("failed to read asset {}: {e}", src_path.display()));
        let minified = minifier(&raw);
        let dst_path = min_root.join(rel);
        if let Some(parent) = dst_path.parent() {
            fs::create_dir_all(parent)
                .unwrap_or_else(|e| panic!("failed to create {}: {e}", parent.display()));
        }
        if fs::read(&dst_path).ok().as_deref() != Some(minified.as_bytes()) {
            fs::write(&dst_path, minified.as_bytes())
                .unwrap_or_else(|e| panic!("failed to write {}: {e}", dst_path.display()));
        }
    }

    /// Strip `/* ... */` comments outside string literals, trim each line, and
    /// drop empty lines. Never alters spaces inside `calc(...)`, selectors, or values.
    fn minify_css(src: &str) -> String {
        let src = src.strip_prefix('\u{feff}').unwrap_or(src);
        let bytes = src.as_bytes();
        let mut stripped = String::with_capacity(src.len());
        let mut i = 0;
        let mut seg_start = 0;
        let mut quote: Option<u8> = None;
        let mut escaped = false;

        while i < bytes.len() {
            let b = bytes[i];
            if let Some(q) = quote {
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == q {
                    quote = None;
                }
                i += 1;
                continue;
            }
            if b == b'"' || b == b'\'' {
                quote = Some(b);
                i += 1;
                continue;
            }
            if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
                stripped.push_str(&src[seg_start..i]);
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = if i + 1 < bytes.len() { i + 2 } else { bytes.len() };
                seg_start = i;
                continue;
            }
            i += 1;
        }
        stripped.push_str(&src[seg_start..]);

        let mut out = String::with_capacity(stripped.len());
        for line in stripped.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(trimmed);
        }
        out
    }

    fn starts_with_ignore_ascii_case(haystack: &[u8], pos: usize, needle: &[u8]) -> bool {
        haystack
            .get(pos..pos + needle.len())
            .is_some_and(|slice| slice.eq_ignore_ascii_case(needle))
    }

    /// Strip `<!-- ... -->` comments outside tags and `<textarea>`/`<pre>`, trim
    /// line leading/trailing whitespace outside `<textarea>`/`<pre>`, and drop empty lines.
    fn minify_html(src: &str) -> String {
        let src = src.strip_prefix('\u{feff}').unwrap_or(src);
        let bytes = src.as_bytes();
        let mut stripped = String::with_capacity(src.len());
        let mut i = 0;
        let mut seg_start = 0;
        let mut in_tag = false;
        let mut attr_quote: Option<u8> = None;
        let mut raw_end: Option<&[u8]> = None;

        while i < bytes.len() {
            if let Some(end_tag) = raw_end {
                if starts_with_ignore_ascii_case(bytes, i, end_tag) {
                    raw_end = None;
                    i += end_tag.len();
                    continue;
                }
                i += 1;
                continue;
            }

            let b = bytes[i];
            if in_tag {
                if let Some(q) = attr_quote {
                    if b == q {
                        attr_quote = None;
                    }
                } else if b == b'"' || b == b'\'' {
                    attr_quote = Some(b);
                } else if b == b'>' {
                    in_tag = false;
                }
                i += 1;
                continue;
            }

            if b == b'<' {
                if starts_with_ignore_ascii_case(bytes, i, b"<!--") {
                    stripped.push_str(&src[seg_start..i]);
                    i += 4;
                    while i + 2 < bytes.len()
                        && !(bytes[i] == b'-' && bytes[i + 1] == b'-' && bytes[i + 2] == b'>')
                    {
                        i += 1;
                    }
                    i = if i + 2 < bytes.len() { i + 3 } else { bytes.len() };
                    seg_start = i;
                    continue;
                }
                if starts_with_ignore_ascii_case(bytes, i, b"<textarea")
                    && bytes
                        .get(i + 9)
                        .is_some_and(|&c| c == b'>' || c.is_ascii_whitespace())
                {
                    raw_end = Some(b"</textarea>");
                    i += 9;
                    continue;
                }
                if starts_with_ignore_ascii_case(bytes, i, b"<pre")
                    && bytes
                        .get(i + 4)
                        .is_some_and(|&c| c == b'>' || c.is_ascii_whitespace())
                {
                    raw_end = Some(b"</pre>");
                    i += 4;
                    continue;
                }
                in_tag = true;
            }
            i += 1;
        }
        stripped.push_str(&src[seg_start..]);

        let mut out = String::with_capacity(stripped.len());
        let mut preserve_tag: Option<&str> = None;
        for line in stripped.split('\n') {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let lower = line.to_ascii_lowercase();
            if let Some(end_marker) = preserve_tag {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(line);
                if lower.contains(end_marker) {
                    preserve_tag = None;
                }
                continue;
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(trimmed);
            if lower.contains("<textarea") && !lower.contains("</textarea>") {
                preserve_tag = Some("</textarea>");
            } else if (lower.contains("<pre>") || lower.contains("<pre ")) && !lower.contains("</pre>") {
                preserve_tag = Some("</pre>");
            }
        }
        out
    }

    /// Strip all ASCII whitespace outside JSON string literals, respecting `\"` escapes.
    fn minify_json(src: &str) -> String {
        let src = src.strip_prefix('\u{feff}').unwrap_or(src);
        let bytes = src.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut in_string = false;
        let mut escaped = false;

        for &b in bytes {
            if in_string {
                out.push(b);
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == b'"' {
                    in_string = false;
                }
            } else if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                continue;
            } else {
                if b == b'"' {
                    in_string = true;
                }
                out.push(b);
            }
        }
        String::from_utf8(out).unwrap_or_else(|_| src.to_string())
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
