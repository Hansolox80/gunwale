//! What the workflows on GitHub may do. Whoever changes a tag of an action, or fills a cache, would
//! otherwise write part of the program that people get.

use std::path::Path;

fn workflows() -> Vec<(String, String)> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/workflows");
    let files = std::fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path());
    files.map(|path| (path.file_name().unwrap().to_string_lossy().into(), std::fs::read_to_string(&path).unwrap())).collect()
}

#[test]
fn actions_are_pinned_by_commit() {
    let mut seen = 0;
    for (file, text) in workflows() {
        for line in text.lines() {
            let Some((_, action)) = line.split_once("uses: ") else { continue };
            let commit = action.split_once('@').map_or("", |(_, commit)| commit.split(' ').next().unwrap());
            assert!(commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()), "{file}: {action}");
            assert!(action.contains(" # "), "{file}: {action} doesn't say which version it is");
            seen += 1;
        }
    }
    assert!(seen > 20, "{seen}");
}

#[test]
fn files_for_people_are_built_without_a_cache() {
    for (file, text) in workflows().iter().filter(|(file, _)| ["release.yml", "store.yml"].contains(&&**file)) {
        assert!(!text.contains("rust-cache") && !text.contains("actions/cache"), "{file}");
        assert!(text.contains("cargo build --locked --release") && !text.contains("cargo build --release"), "{file}");
    }
}

/// `${{ }}` in a command is pasted into it before the shell reads it: what a person or a tag says there
/// is run. Through `env` it stays a text. What `matrix` holds is written in the same file.
#[test]
fn commands_never_hold_what_someone_typed() {
    for (file, text) in workflows() {
        let mut command = None;
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let indent = line.len() - line.trim_start().len();
            if command.is_some_and(|start| indent <= start) {
                command = None;
            }
            if line.trim_start().trim_start_matches("- ").starts_with("run:") {
                command = Some(indent);
            }
            let pasted = line.replace("${{ matrix.", "").contains("${{");
            assert!(command.is_none() || !pasted, "{file}: {line}");
        }
        assert!(!text.contains("GITHUB_ENV"), "{file}: one step would set the environment of the next");
    }
}

/// A release publishes only files that were opened first: Windows, then Linux, then macOS.
#[test]
fn nothing_is_published_before_every_file_was_opened() {
    let (_, text) = workflows().into_iter().find(|(file, _)| file == "release.yml").unwrap();
    // Git checks the file out with CRLF on Windows.
    let text = text.replace("\r\n", "\n");
    let needs = |job: &str| {
        let body = text.split_once(&format!("\n  {job}:\n")).unwrap_or_else(|| panic!("no job {job}")).1;
        body.lines().find_map(|line| line.trim().strip_prefix("needs: ")).unwrap_or_default()
    };
    assert!(needs("test-windows").contains("sums"), "{}", needs("test-windows"));
    assert!(needs("test-linux").contains("test-windows"), "{}", needs("test-linux"));
    assert!(needs("test-macos").contains("test-linux"), "{}", needs("test-macos"));
    assert!(needs("release").contains("test-macos"), "{}", needs("release"));
}
