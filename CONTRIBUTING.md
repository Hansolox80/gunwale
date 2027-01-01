# Contributing to Gunwale

Thank you for helping. Small, focused changes are the easiest to review: one bug or one feature
for each pull request. For a large change, open an
[issue](https://github.com/Hansolox80/gunwale/issues/new/choose) first, so that nobody writes something that
can't go in.

Security problems never go in an issue or a pull request: see [SECURITY.md](SECURITY.md).

## What every change keeps

1. **Low memory.** This comes before every other feature. Nothing loads ahead of time, nothing runs on a
   timer while the browser is idle, and no tab gets its own copy of something the engine can share. If
   a change touches start-up, tabs, pages or the web views, measure it (see [Memory](#memory)).
2. **No telemetry.** Gunwale connects only to what the person opened, to the lists and updates they
   allowed, and to nothing else. Numbers stay on the computer.
3. **A calm interface.** Plain HTML, CSS and JavaScript, built into the program. No Electron, Node.js,
   React, bundler, UI library or web font. Colours, spacing and motion come from
   `ui/shared/tokens.css` and follow [design.md](design.md).
4. **Six languages in step.** Every text of the interface exists in `en`, `pt-BR`, `fr`, `ru`, `tr` and `hi`.
5. **Few dependencies.** Look first at what is already in `Cargo.toml`, and at what the system offers. Say in
   the pull request why a new crate is worth its size.

[CLAUDE.md](CLAUDE.md) explains the architecture, the security model and the decisions behind both, for
people as much as for tools. Read the part about the area that you change.

## Set up

You need [Rust](https://rustup.rs) 1.89 or newer with `clippy` (`rustup component add clippy`), and:

| System | What else |
|--------|-----------|
| Windows 10 or 11 | The *Desktop development with C++* tools of [Visual Studio Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) and the [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/), which Windows 11 already has |
| Debian, Ubuntu | `sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev` |
| Fedora | `sudo dnf install gcc pkgconf-pkg-config webkit2gtk4.1-devel gtk3-devel libsoup3-devel` |
| macOS 12 or newer | `xcode-select --install` |

```sh
git clone https://github.com/Hansolox80/gunwale.git
cd gunwale
cargo run
```

The debug build has DevTools and uses the same profile as an installed copy. **Give it its own**, so that a
bug can't reach your bookmarks and passwords:

```sh
MB_PROFILE_DIR=/tmp/gunwale-dev cargo run                      # Linux, macOS
```

```powershell
$env:MB_PROFILE_DIR = "$env:TEMP\gunwale-dev"; cargo run       # Windows
```

`RUST_LOG=debug` prints more.

## Before you open a pull request

CI runs these on Windows, Linux and macOS, and all of them have to pass:

```sh
cargo clippy --all-targets -- -D warnings
cargo test
```

On Windows, the build for the Microsoft Store too. It has no updater and no uninstaller of its own, so
code behind one `cfg` can break the other:

```sh
cargo clippy --all-targets --features store -- -D warnings
cargo test --features store
```

If you changed web views, the clipboard, scroll bars, the page menu or windows that sites open, there is a test with
the real engine. It opens a window for a moment:

```sh
MB_ENGINE_TESTS=1 cargo test --test engine
```

There is no formatter in CI. Follow the style of the file that you edit, with lines of up to 120 characters
(`rustfmt.toml`), and don't reformat code that you didn't change.

### Rust

- No `unwrap()` or `expect()` where something can fail at run time: files, messages from pages, calls to the
  engine. The release build ends the whole browser on a panic.
- Never cut a text by bytes (`&text[..n]`). An address or a title can have a letter of several bytes there: use
  `char_indices`, `get(..n)` or `floor_char_boundary`.
- Code of one system lives in `src/platform/`. Decisions stay in plain functions that a test can call without a
  window.
- A new command for a page goes into `IpcMessage`, into the narrowest group of `is_allowed`, and into a test
  that shows that websites can't use it.

### Texts

Never write a text of the interface in HTML, JavaScript or Rust. Add a key to **all** files in `ui/locales/`:

- the same keys everywhere, and the same `{placeholders}` in each translation;
- `{app}` instead of the name of the browser;
- sentence case and familiar words: "Sleep inactive tabs", not "Suspend renderer processes".

`cargo test` fails when a key is missing, left over or has another placeholder. If you don't speak one of the
languages, translate as well as you can and say so in the pull request: that is fine, and better than an
English text in the middle of the page.

## Memory

Say in the pull request what the change costs, also when the answer is nothing. To measure:

1. Build both versions with `cargo build --release`: the one before your change and yours.
2. Use an empty profile for each run (`MB_PROFILE_DIR`), the same pages, and take turns between the two.
3. Wait until the numbers stand still, 15 seconds or more, and add up the browser **and all processes of
   the engine**.
4. Write down the computer, the system, the version of the engine and how many runs there were.

[benchmarks/README.md](benchmarks/README.md) has scripts for this. Numbers without a method can't be used.

## Commits and pull requests

- Say in the title what changes for the person who uses the browser: "Keep the address while a page loads", not
  "Fix bug in render.rs".
- In the text, say why, what you tried on which systems, and what you couldn't try.
- Keep credit where it is due: use `Co-authored-by:` for the people who worked on it.
- Contributions are under the [MIT license](LICENSE), like the rest of the project.

Versions, tags and releases are made by the maintainer ([VERSIONING.md](VERSIONING.md)): please don't change the
version number.
