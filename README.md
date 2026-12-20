<div align="center">

# mBrowser

**A calm, lightweight desktop browser that respects your memory.**

[![License: MIT](https://img.shields.io/badge/license-MIT-5e8bff.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-2024_edition-orange.svg)
![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS-lightgrey.svg)
![Status](https://img.shields.io/badge/status-Phase%202-yellow.svg)

</div>

> **mBrowser is a provisional name.** It lives in a single file (`src/branding.rs`) so renaming the project is a one-file change.

mBrowser is an open-source web browser written in Rust. Instead of bundling its own copy of Chromium, it uses the web engine already installed on your system (WebView2 on Windows, WebKitGTK on Linux, WebKit on macOS) and wraps it in a minimalist dark interface built with plain HTML, CSS and JavaScript. The release binary is about 7.5 MB on Windows (about 8.7 MB on Linux).

![New Tab](docs/screenshots/newtab.png)

## Table of contents

- [Why mBrowser](#why-mbrowser)
- [Benchmarks (Windows)](#benchmarks-windows)
- [Features](#features)
- [Getting started](#getting-started)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Settings](#settings)
- [Where your data lives](#where-your-data-lives)
- [How it works](#how-it-works)
- [Security model](#security-model)
- [Project layout](#project-layout)
- [Development](#development)
- [Known limitations](#known-limitations)
- [Roadmap](#roadmap)
- [Contributing](#contributing)
- [License](#license)

## Why mBrowser

| Goal | How |
|------|-----|
| **Far less memory** | One shared engine profile for all tabs; inactive tabs are *destroyed*, not just hidden. |
| **A refined interface** | Minimalist dark design with a small set of design tokens, short transitions, no blur effects. |
| **No bloat** | No Electron, no Node.js, no React, no bundler, no telemetry, no background preloading. |
| **Yours to customize** | Accent color, corner style, layout and density, all from Settings. |

## Benchmarks (Windows)

Measured on Windows (`DisplayVersion 25H2`, build `26200.9711`, WebView2 Runtime `159.0.4402.72`) with the `mbrowser.exe` release binary (`7.52 MB`), clean isolated profiles, an 8 s settle window, and identical local pages (`benchmarks/pages/simple.html`). Values are summed across each browser's full process tree.

### RAM — `Working Set - Private` (MB)

| Browser | Version | 0 tabs (idle) | 5 tabs (active) | 10 tabs (active) |
|---|---|---:|---:|---:|
| **mBrowser** | `0.1.0` (WebView2 `159.0.4402.72`) | **89.4 MB** (7 procs) | **148.7 MB** (12 procs) | **202.1 MB** (17 procs) |
| **Google Chrome** | `159.0.8154.113` | 178.9 MB (11 procs) | 246.3 MB (15 procs) | 316.4 MB (20 procs) |
| **Microsoft Edge** | `159.0.4402.72` | 233.7 MB (15 procs) | 305.4 MB (19 procs) | 357.1 MB (21 procs) |
| **Mozilla Firefox** | `162.0.1` | 531.4 MB (10 procs) | 586.4 MB (13 procs) | 623.9 MB (13 procs) |

### RAM — `Working Set` sum (MB)

| Browser | 0 tabs (idle) | 5 tabs (active) | 10 tabs (active) |
|---|---:|---:|---:|
| **mBrowser** | **360.8 MB** | **549.9 MB** | **725.8 MB** |
| **Google Chrome** | 585.4 MB | 820.6 MB | 1074.6 MB |
| **Microsoft Edge** | 772.8 MB | 999.4 MB | 1121.8 MB |
| **Mozilla Firefox** | 934.2 MB | 1193.5 MB | 1159.7 MB |

> **Fairness note:** All 5 / 10 tabs were **actively loaded** in every browser (Memory Saver disabled and all restored tabs woken for mBrowser, verified as `5/5` and `10/10` hits on the local HTTP server). mBrowser ran with its built-in **Ad & Tracker Blocker ON** (app default); the local test pages contain no ads or trackers.

### Startup & idle breakdown (`mbrowser.exe`, median of 5 runs after 1 warm-up)

> **Why idle differs from the table above (`189.4 MB` / 8 procs vs. `89.4 MB` / 7 procs):** the comparison table above was measured in a separate `10 s` settle run with `memorySaver: false` and `7` WebView2 processes (`89.4 MB` private), whereas this earlier cold-start breakdown ran with a `6 s` settle window and default settings, where an extra engine process was active (`8` procs total, `189.4 MB` private). Both are kept verbatim rather than averaged or adjusted.

| Metric | `hwaccel on` | `hwaccel off` |
|---|---:|---:|
| Release binary | 7.52 MB | 7.52 MB |
| Window mapped (`window_ms`) | 67 ms | 69 ms |
| Top bar painted (`top_bar_ms`) | 801 ms | 757 ms |
| Browser private WS (`browser_private_mb`) | 5.6 MB | 5.6 MB |
| Engine private WS (`engine_private_mb`) | 183.7 MB | 186.8 MB |
| Total private WS (`private_mb`) | 189.4 MB | 192.3 MB |
| Total working set (`working_set_mb`) | 537.5 MB | 541.4 MB |
| Processes | 8 | 8 |

Raw JSON files: [`benchmarks/results/browser-comparison-windows.json`](benchmarks/results/browser-comparison-windows.json), [`benchmarks/results/phase2-windows-hwaccel-on.json`](benchmarks/results/phase2-windows-hwaccel-on.json) and [`benchmarks/results/phase2-windows-hwaccel-off.json`](benchmarks/results/phase2-windows-hwaccel-off.json).

## Features

### Tabs
- New, close, switch, and **reopen closed tab** (a stack of the last 25).
- **Pin / Unpin** tabs (compact, always on the left).
- Live title, address and loading state, with a 2 px accent progress bar.
- `target="_blank"` and `window.open` links open as tabs inside the browser, never as stray windows.
- Right-click menu: Duplicate Tab, Pin / Unpin Tab, Put Tab to Sleep, Close Tab, Close Other Tabs.
- Middle-click closes a tab; double-click empty tab-bar space opens one.
- Drag-and-drop tab reordering, **favicons**, and **per-site zoom**.
- Tabs playing audio never sleep and show a sound indicator with mute.

### Memory Saver
- Background tabs that stay inactive longer than your limit (5, 10, 15, 30 minutes, 1 hour, or never) **have their web view destroyed**, freeing the engine's memory for them.
- Sleeping tabs keep their title, address, and scroll position, are dimmed, and show a small moon badge.
- Click a sleeping tab and it wakes and reloads transparently.
- Pinned tabs can stay awake (on by default). **Sleep Inactive Tabs Now** is available from Settings and from the moon indicator in the tab bar.
- With *Restore previous tabs on startup*, the whole session reopens **asleep** except the active tab, so startup is instant and nearly free.
- Lazy New Tab: no web view is created until you navigate.

### Address bar
- Recognizes `example.com`, `localhost:3000`, `127.0.0.1:8080`, `192.168.x.x`, `[::1]:8080`, full `https://` URLs and internal `mbrowser://` pages.
- Adds `https://` when the scheme is missing, and `http://` for `localhost` and private network addresses.
- Anything else is searched with your default engine: DuckDuckGo, Google, Brave Search, Startpage, or a custom address.
- History and bookmark suggestions as you type, plus **find in page**.
- A discreet indicator shows a lock for HTTPS and a neutral warning for HTTP.

### Internal pages
- `mbrowser://newtab`: centered search box, editable Quick Links, and an optional Memory Saver badge.
- `mbrowser://settings`: Appearance, Performance & Memory, Search & Privacy, About.
- `mbrowser://bookmarks`: saved bookmarks (also available as an optional bookmarks bar).
- `mbrowser://history`: browsing history with search.
- `mbrowser://downloads`: downloads list and progress (folder is configurable; also accessible from the toolbar popover).
- `mbrowser://about`: version, license, and a plain summary of open, awake and sleeping tabs.

### Appearance
- **Standard** layout (tabs row plus address row) or **Compact** (everything on one row).
- Accent color presets plus a free color picker.
- Corner style: Sharp, Balanced, Rounded. Density: Comfortable or Compact.
- Show or hide the Home button and the Memory Saver indicator.
- Native dark title bar on Windows (DWM), so no white frame breaks the theme.

### Privacy
- Built-in **Ad & Tracker Blocker** powered by Brave's `adblock` engine with EasyList-style subresource rules, plus a per-site shield icon to pause blocking for one site and see how many requests were blocked.
- **Clear Cache & Cookies** from Settings.
- No telemetry of any kind.

## Getting started

### Requirements

| OS | Requirement |
|----|-------------|
| Windows | Windows 10 or 11 with the [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) (preinstalled on Windows 11). |
| Linux | WebKitGTK 4.1. Debian/Ubuntu: `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev`. Fedora: `sudo dnf install webkit2gtk4.1-devel gtk3-devel libsoup3-devel`. |
| macOS | macOS 11 or newer (WKWebView is built in). |

You also need [Rust](https://rustup.rs) 1.85 or newer.

### Build and run

```sh
git clone https://github.com/Hansolox80/mbrowser.git
cd mbrowser
cargo run              # debug build, developer tools enabled
cargo run --release    # optimized build
```

Set `RUST_LOG=debug` for verbose logs.

## Keyboard shortcuts

These work everywhere, **even while a website has focus**. On macOS use <kbd>Cmd</kbd> instead of <kbd>Ctrl</kbd>.

| Shortcut | Action |
|----------|--------|
| <kbd>Ctrl</kbd>+<kbd>T</kbd> | New tab |
| <kbd>Ctrl</kbd>+<kbd>W</kbd> | Close tab |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> | Reopen closed tab |
| <kbd>Ctrl</kbd>+<kbd>L</kbd> | Focus and select the address bar |
| <kbd>Ctrl</kbd>+<kbd>R</kbd> / <kbd>F5</kbd> | Reload |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> / <kbd>F3</kbd> | Find in page |
| <kbd>Ctrl</kbd>+<kbd>+</kbd> / <kbd>Ctrl</kbd>+<kbd>-</kbd> / <kbd>Ctrl</kbd>+<kbd>0</kbd> | Zoom in / out / reset |
| <kbd>Ctrl</kbd>+<kbd>D</kbd> | Bookmark current page |
| <kbd>Ctrl</kbd>+<kbd>H</kbd> | Open History (`Cmd+Y` on macOS) |
| <kbd>Ctrl</kbd>+<kbd>J</kbd> | Open Downloads (`Cmd+Shift+J` on macOS) |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>O</kbd> | Open Bookmarks |
| <kbd>Ctrl</kbd>+<kbd>P</kbd> | Print |
| <kbd>Ctrl</kbd>+<kbd>Tab</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Tab</kbd> | Next / previous tab |
| <kbd>Ctrl</kbd>+<kbd>1</kbd> to <kbd>8</kbd> | Go to tab 1 to 8 |
| <kbd>Ctrl</kbd>+<kbd>9</kbd> | Go to the last tab |
| <kbd>Alt</kbd>+<kbd>←</kbd> / <kbd>Alt</kbd>+<kbd>→</kbd> | Back / forward |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> | Open Settings |
| <kbd>F11</kbd> | Toggle fullscreen |

## Settings

| Section | Options |
|---------|---------|
| **Appearance** | Accent color, Corner style, Layout mode, Density, Show Home button, Show Memory Saver indicator, New Tab badge |
| **Performance & Memory** | Memory Saver, Sleep inactive tabs after, Keep pinned tabs awake, Sleep Inactive Tabs Now, Hardware Acceleration (needs a restart), Restore previous tabs, Close window with the last tab |
| **Search & Privacy** | Default Search Engine (and custom address), Built-in Ad & Tracker Blocker, Clear browsing data |
| **About** | Version, license, repository, language, reset all settings |

![Settings](docs/screenshots/settings.png)

## Where your data lives

| What | File | Example (Linux) |
|------|------|-----------------|
| Preferences | `config.json` | `~/.config/mbrowser/config.json` |
| Last session | `session.json` | `~/.config/mbrowser/session.json` |
| History, bookmarks, downloads, zoom, favicons | `storage.sqlite3` | `~/.local/share/mbrowser/storage.sqlite3` |
| Web profile (cookies, cache) | engine data folder | `~/.local/share/mbrowser/web-data` |

On Windows the files are under `%APPDATA%\mBrowser Project\mBrowser\config\` (`config.json`, `session.json`) and `%LOCALAPPDATA%\mBrowser Project\mBrowser\data\` (`storage.sqlite3`, `web-data`). On macOS they are under `~/Library/Application Support`. Both JSON files are written **atomically** (temp file, sync, rename), so a crash can't corrupt them. A file that cannot be read is moved aside as `*.json.corrupt` instead of being overwritten. If you turn off *Restore previous tabs*, no list of open sites is kept on disk.

## How it works

```
┌───────────────────────── window (tao) ─────────────────────────┐
│  Top bar web view   mbrowser://chrome   y = 0                  │
│  ───────────────────────────────────────────────────────────── │
│  Tab web view (only the active one is visible)  y = bar height │
│  Sleeping tabs have no web view at all                         │
└────────────────────────────────────────────────────────────────┘
        all web views share ONE WebContext (one profile)
```

- **Shared profile.** Every tab uses a single `WebContext`, so the engine reuses its network process, cache and cookie jar.
- **Top bar in plain web tech.** Tabs, address bar and controls are vanilla HTML/CSS/JS embedded in the binary with `include_str!` and served by a custom protocol.
- **Pure core.** Tab state, Memory Saver decisions, omnibox parsing, IPC authorization, config and protocol logic do not depend on the web engine, so they are unit-tested directly.
- **No threads for timers.** Memory Saver runs off the event loop's own wake-up time (every 30 seconds).
- **Layout.** Bounds are recomputed on resize, DPI change, layout switch and fullscreen.
- **Platform code** lives only in `src/platform/` (GTK container on Linux, child windows on Windows and macOS).
- **Translations.** All UI text comes from `ui/locales/en.json`. Adding a language is one new JSON file plus one line in `src/i18n.rs`.

## Security model

- Privileged commands (tabs, navigation, preferences) are accepted only from the top bar and from mBrowser's own internal pages.
- The sender of each message is assigned by Rust when the web view is created, never claimed by the page.
- **Websites can only send keyboard shortcuts**, and only with a secret per-tab token kept inside a closure of the injected script. Synthetic key events are ignored.
- A tab can never load the top-bar page. Internal pages are served with a strict Content Security Policy (no inline scripts, no framing).
- Every command is checked against a capability table (`src/ipc.rs`) with unit tests. A hostile test page that tried `newTab`, `saveConfig`, token guessing and fake key events was rejected in every case.

## Project layout

```
src/
  main.rs        entry point and event loop
  branding.rs    product name, scheme and IDs (rename here)
  app/           central state, command dispatch, overlay panels, pages
  config.rs      config.json and session.json
  tabs.rs        tab model and state machine
  memory.rs      Memory Saver logic
  navigation.rs  omnibox parser and search
  webview.rs     window and web view management
  protocol.rs    internal mbrowser:// protocol
  ipc.rs         typed messages and authorization
  i18n.rs        locale loading
  adblock.rs     ad and tracker filter
  storage.rs     SQLite: history, bookmarks, zoom, favicons, downloads
  favicons.rs, downloads.rs, zoom.rs, page_scripts.rs
  platform/      Windows, Linux, macOS specifics
ui/
  locales/en.json  every UI string
  shared/          design tokens and helpers
  chrome/          top bar
  pages/           settings, about, history, bookmarks, downloads, notfound
```

See [`CLAUDE.md`](CLAUDE.md) for the full architecture notes and conventions.

## Development

```sh
cargo check
cargo clippy --all-targets   # must be warning-free
cargo test                   # 117 unit tests
```

Cross-check other platforms from Linux:

```sh
rustup target add x86_64-pc-windows-msvc x86_64-apple-darwin
cargo clippy --all-targets --target x86_64-pc-windows-msvc
CC_x86_64_apple_darwin=clang CFLAGS_x86_64_apple_darwin=--target=x86_64-apple-darwin \
  cargo clippy --all-targets --target x86_64-apple-darwin
```

## Known limitations

- macOS builds compile and pass lint, but have not been run yet. (Windows has been built and benchmarked on build `26200.9711` with WebView2 `159.0.4402.72`.)
- Ad & Tracker Blocking of subresources works on Windows (code) and Linux (verified); macOS is not wired yet.
- A plain `window.open(url)` opens a tab and loses `window.opener`; popups with size features keep it.
- Linux cold start with hardware acceleration on is slower than Phase 1 (about 1.2 s vs 0.7 s in our software-rendered test setup). See `benchmarks/README.md`.
- 5-tab memory is unchanged from Phase 1; the engine's per-process floor dominates.

## Roadmap

- **Phase 3:** pt-BR and other languages, installers, themes, macOS blocking rules, live verification on macOS, further daily-use testing on Windows.
- **Later:** extensions, sync.

## Contributing

Issues and pull requests are welcome. Before opening a PR, run `cargo clippy --all-targets` and `cargo test`, keep the UI in English via `ui/locales/en.json`, and keep memory use low: no background preloading and no per-tab duplication of engine resources.

## License

Released under the [MIT License](LICENSE).
