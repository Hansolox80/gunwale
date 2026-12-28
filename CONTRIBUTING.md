# Contributing to Gunwale

Thank you for helping. Small, focused changes are the easiest to review: one bug or one feature
for each pull request. For a large change, open an
[issue](https://github.com/Hansolox80/gunwale/issues/new/choose) first, so that nobody writes something that
can't go in.

Security problems never go in an issue or a pull request: see [SECURITY.md](SECURITY.md).

Your change will probably reach `main` as a commit with your name in it, and not through the merge button.
[What happens to your pull request](#what-happens-to-your-pull-request) says why, and what makes it quick.

## What every change keeps

1. **Low memory.** This comes before every other feature. Nothing loads ahead of time, nothing runs on a
   timer while the browser is idle, and no tab gets its own copy of something the engine can share. If
   a change touches start-up, tabs, pages or the web views, measure it (see [Memory](#memory)).
2. **No telemetry.** Gunwale connects only to what the person opened, to the lists and updates they
   allowed, and to nothing else. Numbers stay on the computer.
3. **A calm interface.** Plain HTML, CSS and JavaScript, built into the program. No Electron, Node.js,
   React, bundler, UI library or web font. Colours, spacing and motion come from
   `ui/shared/tokens.css` and follow [design.md](design.md).
4. **Four languages in step.** Every text of the interface exists in `en`, `pt-BR`, `fr` and `ru`.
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
MB_ENGINE_TESTS=1 cargo test --test engine                     # Linux, macOS
```

```powershell
$env:MB_ENGINE_TESTS = "1"; cargo test --test engine           # Windows
```

It also writes to the clipboard: `MB_KEEP_CLIPBOARD=1` leaves that part out.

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

On Windows, say which memory you read. 20 seconds after the last use the browser gives RAM back to the system, so
the number of the Task Manager falls by itself and says little about a change: compare the **private bytes**, or
the RAM just after use.

## Commits and pull requests

- Say in the title what changes for the person who uses the browser: "Keep the address while a page loads", not
  "Fix bug in render.rs".
- In the text, say why, what you tried on which systems, and what you couldn't try.
- Keep credit where it is due: use `Co-authored-by:` for the people who worked on it.
- Contributions are under the [MIT license](LICENSE), like the rest of the project.

## What happens to your pull request

Every change to Gunwale gets the same treatment, whoever wrote it:

1. **It is read line by line,** for security, memory and style.
2. **It is adapted.** Usually the idea and much of the code stay, and some of it is rewritten: to use something that
   the browser already has, to cost less memory, or to work the same on the three systems. A large pull request is
   taken in slices, so that each one can be tried and undone alone.
3. **It goes to `main` as a commit, with you as co-author.** The pull request is then closed instead of merged, also
   when all of it was used. GitHub shows it as *Closed*; your name is in the commit.
4. **You get an answer that says what was taken, what changed and why,** and what was left out. "Not now" comes with
   what is missing, such as a test on a computer that we don't have.

[#16](https://github.com/Hansolox80/gunwale/pull/16) and [#12](https://github.com/Hansolox80/gunwale/pull/12) show how
that looks. So don't worry about a perfect diff. What helps most is what only you have: the problem you saw, the
system where you tried it, your measurements, and what you are not sure about.

These go in fastest:

- one subject, with a few lines on why;
- no new crate, timer, thread or background work, or a reason for it;
- a number for memory, or one sentence on why it can't change;
- all four languages, even if one of them needs a correction.

Versions, tags and releases are made by the maintainer ([VERSIONING.md](VERSIONING.md)): please don't change the
version number.
