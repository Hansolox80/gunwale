<div align="center">

# mBrowser

**A calm, lightweight desktop browser that respects your memory.**

Rust · your OS's own web engine · plain HTML/CSS/JS · no Electron, no telemetry

[![License: MIT](https://img.shields.io/badge/license-MIT-5e8bff.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-2024_edition-orange.svg)
![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS-lightgrey.svg)
![Status](https://img.shields.io/badge/status-Phase%202-5e8bff.svg)
![Binary](https://img.shields.io/badge/binary-8.7%20MB-3ddc97.svg)

<img src="docs/screenshots/newtab.png" alt="mBrowser New Tab" width="860">

</div>

> **mBrowser is a provisional name.** It lives in a single file (`src/branding.rs`), so renaming the project is a one-file change.

mBrowser is an open-source browser written in Rust. Instead of bundling a private copy of Chromium, it uses the web engine already on your computer (WebView2 on Windows, WebKitGTK on Linux, WebKit on macOS) and wraps it in a minimalist dark interface built with plain web technology. The release binary is about **8.7 MB**.

## At a glance

| | |
|---|---|
| 🛡️ **Ad & Tracker Blocker** | Blocks ads and trackers before they load, with a shield per site and a live counter. |
| 😴 **Memory Saver** | Inactive tabs are *destroyed*, not hidden. Tabs playing audio never sleep. |
| ⚡ **Lazy New Tab** | A New Tab has no web page behind it until you go somewhere. |
| ⭐ **Bookmarks, history, downloads** | Fast SQLite storage, searchable pages, suggestions in the address bar. |
| 🔎 **Find, zoom, favicons** | Find in page, zoom remembered per site, real site icons. |
| 🔒 **Strict isolation** | Websites can send exactly one thing to the browser: keyboard shortcuts. |

## A quick look

<table>
<tr>
<td width="50%"><img src="docs/screenshots/shield.png" alt="Ad & Tracker Blocker popover"><br><sub><b>Shield.</b> Four ads and trackers blocked on this page; pause per site.</sub></td>
<td width="50%"><img src="docs/screenshots/find.png" alt="Find in page"><br><sub><b>Find in page.</b> Highlights, match count, Enter and Shift+Enter.</sub></td>
</tr>
<tr>
<td width="50%"><img src="docs/screenshots/history.png" alt="History page"><br><sub><b>History.</b> Search, grouped by day, Clear browsing data.</sub></td>
<td width="50%"><img src="docs/screenshots/settings.png" alt="Settings page"><br><sub><b>Settings.</b> Appearance, Memory Saver, privacy, downloads.</sub></td>
</tr>
</table>

## Benchmarks

Real numbers, measured with the scripts in [`benchmarks/`](benchmarks/README.md). Memory is the **sum of PSS of the browser process and every helper process it started** (the only honest way to add processes that share libraries).

**Environment:** cloud container, 4 vCPUs, Xvfb display with software rendering (`llvmpipe`, no GPU), Linux 6.18, WebKitGTK 2.52.6, Google Chrome for Testing 158.0.8127.88, Chromium build 1243 (Playwright). Every browser runs as a normal **windowed** GUI app (not headless). Each run checks that the browser has a visible window before it is counted. Fresh profile every run, 6 s settle, 3 samples, median of 3 runs. Chrome and Chromium were started with `--disable-gpu` for the "off" columns; mBrowser's "off" column uses the Hardware Acceleration setting.

| Median total PSS | mBrowser | Chrome 158 | Chromium 1243 |
|---|---|---|---|
| Idle, acceleration **off** | **200 MB** | 385 MB | 384 MB |
| Idle, acceleration **on** | **338 MB** | 438 MB | 439 MB |
| 5 tabs, acceleration **off** | **366 MB** | 469 MB | 471 MB |
| 5 tabs, acceleration **on** | 1049 MB | **524 MB** | **524 MB** |

<p align="center">
<img src="docs/bench-idle-off.svg" width="48%"> <img src="docs/bench-idle-on.svg" width="48%"><br>
<img src="docs/bench-5tabs-off.svg" width="48%"> <img src="docs/bench-5tabs-on.svg" width="48%">
</p>

**Read this before quoting the table:**

- mBrowser is clearly lighter when idle and, without GPU acceleration, with 5 tabs. **With acceleration on and several tabs it is heavier than Chrome**: WebKitGTK starts one web process per tab and, on this GPU-less machine, each costs about 130 MB more. A machine with a real GPU may behave differently; we have not measured one.
- The 5 tabs are 5 small local pages from one server (`benchmarks/pages/tab1-5.html`), opened the same way in every browser. Real sites will differ.
- The idle state is each browser's own start page: mBrowser's New Tab, Chrome and Chromium's `about:blank`.
- **Not measured:** Firefox, Edge and Brave are not installed in this environment and could not be downloaded, so they are not in the table. Edge and Brave are Chromium-based and would likely land close to the Chrome column, but that is a guess, not a measurement.
- Windows and macOS were not measured at all.
- Cold start on Linux with acceleration on is slower than before (about 1.25 s vs 0.72 s in our setup) and is a known open issue.
- Ad blocking: on a synthetic ad-heavy page, page load went from 2.2 s to 0.24 s (49 to 13 requests). That page is built from classic ad patterns and says nothing about any specific real site.

Reproduce:

```sh
benchmarks/run_bench.sh phase2                       # mBrowser, acceleration on + off
python3 benchmarks/compare_browsers.py chrome /usr/bin/google-chrome --gpu off --runs 3   # any Chromium-based browser
```

On Windows (not yet verified by us, see [`benchmarks/README.md`](benchmarks/README.md#windows)):

```powershell
cargo build --release
powershell -ExecutionPolicy Bypass -File benchmarks\run_bench.ps1 -Binary target\release\mbrowser.exe -Label phase2 -HardwareAcceleration on
python benchmarks\compare.py benchmarks\results\phase2-windows-hwaccel-on.json
```

Raw results: [`benchmarks/results/`](benchmarks/results/).

## Table of contents

- [Why mBrowser](#why-mbrowser)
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
| **Far less memory** | One shared engine profile; inactive tabs are *destroyed*; the New Tab page costs no extra web view. |
| **A refined interface** | Minimalist dark design with a small set of design tokens, short transitions, no blur effects. |
| **No bloat** | No Electron, no Node.js, no React, no bundler, no telemetry, no background preloading. |
| **Yours to customize** | Accent color, corner style, layout and density, all from Settings. |

## Features

### Tabs
- New, close, switch, and **reopen closed tab** (a stack of the last 25).
- **Pin / Unpin** tabs (compact, always on the left).
- Live title, address and loading state, with a 2 px accent progress bar.
- `target="_blank"` and `window.open` links open as tabs inside the browser, never as stray windows.
- Right-click menu: Duplicate Tab, Pin / Unpin Tab, Put Tab to Sleep, Close Tab, Close Other Tabs.
- Middle-click closes a tab; double-click empty tab-bar space opens one.

### Memory Saver
- Background tabs that stay inactive longer than your limit (5, 10, 15, 30 minutes, 1 hour, or never) **have their web view destroyed**, freeing the engine's memory for them.
- Sleeping tabs keep their title and address, are dimmed, and show a small moon badge.
- Click a sleeping tab and it wakes and reloads transparently.
- Pinned tabs can stay awake (on by default). **Sleep Inactive Tabs Now** is available from Settings and from the moon indicator in the tab bar.
- With *Restore previous tabs on startup*, the whole session reopens **asleep** except the active tab, so startup is instant and nearly free.

### Address bar
- Recognizes `example.com`, `localhost:3000`, `127.0.0.1:8080`, `192.168.x.x`, `[::1]:8080`, full `https://` URLs and internal `mbrowser://` pages.
- Adds `https://` when the scheme is missing, and `http://` for `localhost` and private network addresses.
- Anything else is searched with your default engine: DuckDuckGo, Google, Brave Search, Startpage, or a custom address.
- A discreet indicator shows a lock for HTTPS and a neutral warning for HTTP.

### Internal pages
- `mbrowser://newtab`: centered search box, editable Quick Links, and an optional Memory Saver badge.
- `mbrowser://settings`: Appearance, Performance & Memory, Search & Privacy, About.
- `mbrowser://about`: version, license, and a plain summary of open, awake and sleeping tabs.

### Appearance
- **Standard** layout (tabs row plus address row) or **Compact** (everything on one row).
- Accent color presets plus a free color picker.
- Corner style: Sharp, Balanced, Rounded. Density: Comfortable or Compact.
- Show or hide the Home button and the Memory Saver indicator.
- Native dark title bar on Windows (DWM), so no white frame breaks the theme.

### Privacy
- Built-in **Ad & Tracker Blocker** (first version: blocks navigations to known ad and tracking domains).
- **Clear Cache & Cookies** from Settings.
- No telemetry of any kind.

### Phase 2 additions
- **Ad & Tracker Blocker** for subresources (EasyList-style rules), with a shield icon per site: pause for one site and see how many requests were blocked.
- **Favicons**, bookmarks (star, optional bookmarks bar), history with search, suggestions in the address bar.
- **Find in page**, per-site zoom, tab drag-and-drop reordering.
- **Downloads** with a progress indicator, popover and page; folder is configurable.
- Tabs playing audio never sleep and show a sound indicator with mute; sleeping tabs restore their scroll position.
- A lazy New Tab: no web view is created until you navigate.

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
| Web profile (cookies, cache) | engine data folder | `~/.local/share/mbrowser/web-data` |

On Windows the files are under `%APPDATA%`, on macOS under `~/Library/Application Support`. Both JSON files are written **atomically** (temp file, sync, rename), so a crash can't corrupt them. A file that cannot be read is moved aside as `*.json.corrupt` instead of being overwritten. If you turn off *Restore previous tabs*, no list of open sites is kept on disk.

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
  pages/           new tab, settings, about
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

- Windows and macOS builds compile and pass lint, but have not been run yet.
- Ad & Tracker Blocking of subresources works on Windows (code) and Linux (verified); macOS is not wired yet.
- A plain `window.open(url)` opens a tab and loses `window.opener`; popups with size features keep it.
- Linux cold start with hardware acceleration on is slower than Phase 1 (about 1.2 s vs 0.7 s in our software-rendered test setup). See `benchmarks/README.md`.
- 5-tab memory is unchanged from Phase 1; the engine's per-process floor dominates.

## Roadmap

- **Phase 3:** pt-BR and other languages, installers, themes, macOS blocking rules, live verification on Windows and macOS.
- **Later:** extensions, sync.

## Contributing

Issues and pull requests are welcome. Before opening a PR, run `cargo clippy --all-targets` and `cargo test`, keep the UI in English via `ui/locales/en.json`, and keep memory use low: no background preloading and no per-tab duplication of engine resources.

## License

Released under the [MIT License](LICENSE).
