<div align="center">

# mBrowser

**A calm, lightweight desktop browser that respects your memory.**

[![License: MIT](https://img.shields.io/badge/license-MIT-5e8bff.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-2024_edition-orange.svg)
![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS-lightgrey.svg)
![Status](https://img.shields.io/badge/status-Phase%203-5e8bff.svg)

</div>

> **mBrowser is a provisional name.** It lives in a single file (`src/branding.rs`) so renaming the project is a one-file change.

mBrowser is an open-source web browser written in Rust. Instead of bundling its own copy of Chromium, it uses the web engine already installed on your system (WebView2 on Windows, WebKitGTK on Linux, WebKit on macOS) and wraps it in a calm, minimalist interface built with plain HTML, CSS and JavaScript. The release binary is **8.31 MB** on Windows (including embedded icons, 6 themes, English & Portuguese locales, and the full Phase 3 privacy, migration, userscripts and update suite).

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
- [Packaging & releases](#packaging--releases)
- [Project layout](#project-layout)
- [Development](#development)
- [Known limitations](#known-limitations)
- [Roadmap](#roadmap)
- [Contributing](#contributing)
- [License](#license)

## Why mBrowser

| Goal | How |
|------|-----|
| **Far less memory** | One shared engine profile for all tabs; background tabs are throttled/suspended immediately, and inactive tabs are *destroyed* by Memory Saver. |
| **Near-zero idle CPU & GPU** | Event-driven Rust loop (`ControlFlow::Wait`), zero polling timers, zero CSS blur/animations in idle UI (`0.04%` CPU and `0%` GPU idle). |
| **Lightweight privacy built in** | Ad & Tracker Blocker, Resist Fingerprinting, granular API blocks, HTTPS-Only mode, tracking-parameter stripping, and truly isolated Private Browsing — injecting 0 bytes of JS for disabled protections. |
| **No bloat** | No Electron, no Node.js, no React, no bundler, no telemetry, no background update daemon. |
| **Yours to customize** | 6 pure-CSS themes (including OLED Pure Black and Clean Light), accent color, corner style, layout, density, lightweight per-site CSS/JS, and live language switching (`en` / `pt-BR`). |

## Benchmarks (Windows)

### Phase 2 vs. Phase 3 head-to-head (`benchmarks/phase3_bench.ps1`)

Measured back-to-back on the same Windows machine with clean isolated profiles, identical local test pages (`benchmarks/pages/tab1..5.html`), an 8 s settle window, and 10 s CPU/GPU sampling windows (`updates.autoCheck = false`). Values are summed across each browser's full process tree.

| Metric | Phase 2 (`7.52 MB`) | Phase 3 (`8.31 MB`) | Delta / Note |
|---|---:|---:|---|
| **Release binary** | `7.52 MB` | **`8.31 MB`** | `+0.79 MB` (icons, `pt-BR`, 6 themes, Privacy, Private Mode, Migration, Updater, Userscripts) |
| **Cold start — window mapped (`window_ms`)** | `72 ms` | **`76 ms`** | Median of 3 runs after 1 warm-up |
| **Cold start — top bar painted (`top_bar_ms`)** | `909 ms` | **`828 ms`** | **−81 ms (−8.9% faster)** |
| **0 tabs idle — Rust process Private WS** | `5.50 MB` | **`5.56 MB`** | Strictly within `≤ 5–6 MB` target |
| **0 tabs idle — Total Private WS / Working Set** | `142.75 MB` / `350.53 MB` (`7` procs) | **`146.09 MB` / `353.30 MB`** (`7` procs) | Engine baseline dominates (`140.53 MB` WebView2) |
| **0 tabs idle — CPU / GPU (10 s avg)** | `0.02%` (`0.00%` Rust) / `0.0%` GPU | **`0.04%` (`0.00%` Rust) / `0.0%` GPU** | Far below `< 0.5%` CPU and `~0%` GPU targets (`0 MB` VRAM) |
| **5 active tabs — Total Private WS / WS** | `343.98 MB` / `527.07 MB` (`12` procs, `5/5`) | **`361.96 MB` / `534.76 MB`** (`12` procs, `5/5`) | Rust process `6.15 MB`; Phase 3 runs Standard Privacy Suite active on all 5 tabs |
| **5 active tabs — Idle CPU / GPU (10 s)** | `0.05%` / `0.0%` | **`0.11%` / `0.0%`** | `0.01%` Rust CPU |
| **5 active tabs — Tab switching CPU / GPU (10 s)** | `0.23%` / `0.0%` | **`0.09%` / `0.0%`** | **2.5× lower CPU** (cached tab DOM refs + background suspend) |
| **5 active tabs — Continuous scroll CPU / GPU (10 s)** | `0.18%` (`0.00%` Rust) / `0.0%` | **`0.06%` (`0.00%` Rust) / `0.0%`** | **3× lower CPU**, `0%` Rust CPU |
| **10 active tabs — Private WS / WS (`17` procs)** | `476.51 MB` / `509.20 MB` | **`488.69 MB` / `594.12 MB`** | All 10 tab renderers active (`7 + 10 = 17` procs) |
| **10 tabs after *Sleep Now* — Private WS / WS** | `211.54 MB` / `444.49 MB` (`8` procs) | **`218.14 MB` / `452.08 MB`** (`8` procs) | **−270.55 MB (−55.4%)** and `17 → 8` procs instantly |
| **50-tab open/close churn — Rust Private WS** | `5.41 → 5.60 MB` (`+0.19 MB`) | **`5.71 → 5.91 MB` (`+0.20 MB`)** | Zero memory leak; stays `< 6 MB` after 50 cycles |

Raw JSON files: [`benchmarks/results/phase2-baseline-windows.json`](benchmarks/results/phase2-baseline-windows.json) and [`benchmarks/results/phase3-final-windows.json`](benchmarks/results/phase3-final-windows.json).

### Cross-browser RAM comparison (Phase 2 reference, `benchmarks/pages/simple.html`)

Measured on Windows (`DisplayVersion 25H2`, build `26200.9711`, WebView2 Runtime `159.0.4402.72`) with clean isolated profiles and all tabs actively loaded (Memory Saver disabled):

| Browser | Version | 0 tabs Private WS | 5 tabs Private WS | 10 tabs Private WS | 10 tabs Total WS |
|---|---|---:|---:|---:|---:|
| **mBrowser** | `0.1.0` (WebView2 `159.0.4402.72`) | **89.4 MB** (`7` procs) | **148.7 MB** (`12` procs) | **202.1 MB** (`17` procs) | **725.8 MB** |
| **Google Chrome** | `159.0.8154.113` | 178.9 MB (`11` procs) | 246.3 MB (`15` procs) | 316.4 MB (`20` procs) | 1074.6 MB |
| **Microsoft Edge** | `159.0.4402.72` | 233.7 MB (`15` procs) | 305.4 MB (`19` procs) | 357.1 MB (`21` procs) | 1121.8 MB |
| **Mozilla Firefox** | `162.0.1` | 531.4 MB (`10` procs) | 586.4 MB (`13` procs) | 623.9 MB (`13` procs) | 1159.7 MB |

Raw JSON: [`benchmarks/results/browser-comparison-windows.json`](benchmarks/results/browser-comparison-windows.json).

## Features

### Tabs & Memory Saver
- New, close, switch, pin/unpin, drag-and-drop reorder, duplicate, mute audio indicator, favicons, per-site zoom, and **reopen closed tab** (stack of 25).
- `target="_blank"` and plain `window.open` links open as tabs inside the browser; sized sign-in popups remain popups with `window.opener`.
- **Background tab throttling:** hidden non-audio tabs drop to low memory priority (`MemoryUsageLevel::Low`) and suspend (`TrySuspend`) as soon as page load completes on Windows, resuming instantly on focus.
- **Memory Saver:** inactive tabs past your threshold (5 / 10 / 15 / 30 min, 1 hour, or never) have their web view destroyed completely, preserving URL, title, and scroll position. **Sleep Inactive Tabs Now** is one click away from the moon pill in the tab bar or Settings.
- **Lazy New Tab & lazy startup:** restored sessions reopen asleep except for the active tab, and New Tab draws inside the top-bar view without spawning an extra web view.

### Lightweight Privacy Suite (`src/privacy.rs`)
Configured via **Quick Profiles** (**Standard**, **Strict**, **Custom**) in `mbrowser://settings`, individual toggles, and **per-site exceptions** in the address-bar Shield popover:
- **Ad & Tracker Blocker:** Brave's `adblock` engine with native subresource blocking on Windows (`WebResourceRequested`), Linux (`UserContentFilterStore`, compiled lazily off the UI thread), and macOS (`WKContentRuleListStore`).
- **Resist Fingerprinting:** deterministic per-session noise on Canvas (`toDataURL`, `toBlob`, `getImageData`) and AudioContext (`getChannelData`, `AnalyserNode`), hardware/system normalization (`hardwareConcurrency`, `deviceMemory`, `screen.colorDepth`), `performance.now()` precision reduction, WebGL vendor/renderer masking, and empty `navigator.plugins` / `mimeTypes`.
- **Granular API Blocks:** individual toggles for **Block WebGL**, **Block WebGPU**, **WebRTC IP Leak Protection**, **Block Hardware & Sensor APIs** (Battery, Gamepad, DeviceOrientation/Motion, WebUSB, WebBluetooth, WebSerial, WebHID, Idle Detection), **Block Hyperlink Auditing & Beacons** (`<a ping>`, tracker `sendBeacon`), and **Clipboard & Permissions Guard** (blocks silent clipboard reads and denies intrusive permission prompts by default).
- **Network & Safe Browsing:** **HTTPS-Only Mode** (upgrades `http://` to `https://` except `localhost`/LAN, falling back to a clean `mbrowser://https-warning` interstitial with *Go Back*, *Continue once*, or *Always allow HTTP for this site*), **Strip URL Tracking Parameters** (`utm_*`, `fbclid`, `gclid`, `msclkid`, `mc_cid`, `igshid`, `si`, etc. stripped in Rust before navigation), **Strict Referrer Policy**, **Global Privacy Control (`Sec-GPC: 1`)**, **Do Not Track**, and native **Third-Party Cookie Blocking**.
- **Zero-overhead rule:** the injected protection script is built dynamically containing **only enabled blocks** — disabled toggles add 0 bytes to pages.

### Isolated Private Browsing (`src/private_mode.rs`)
Open with <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>N</kbd>, the toolbar icon, or `mbrowser --private`:
- **100% isolated profile:** each private window gets a dedicated ephemeral engine context (`WebsiteDataManager::new_ephemeral` on Linux, `.with_incognito(true)` + unique temporary directory on Windows/macOS) with automatic cleanup on close and defensive orphan cleanup on startup.
- **Zero persistent writes:** private windows never write history, favicons, zoom preferences, downloads history, or `session.json` to `storage.sqlite3` or `config/`.
- **Hardened by default:** automatically enables Ad & Tracker Blocker, Resist Fingerprinting, URL tracking parameter stripping, Strict Referrer, HTTPS-Only, WebRTC IP protection, and third-party cookie blocking without touching your normal profile settings.
- **Calm visual cue:** subtle Private pill + tinted chrome + dedicated Private New Tab explaining what Private Browsing protects (and what your ISP/network can still see).

### Multi-Browser Migration & Safe Data Deletion (`src/migration.rs`)
- **Auto-detects installed browsers & profiles** across Windows, Linux, and macOS:
  - *Chromium family:* Google Chrome, Microsoft Edge, Brave, Opera / Opera GX, Vivaldi, Chromium.
  - *Gecko family:* Mozilla Firefox, LibreWolf, Waterfox, Zen Browser.
- **Selective import:** choose Bookmarks, Browsing History, and/or Quick Links. Always reads from a **safe temporary read-only copy** of the source SQLite database (including `-wal`/`-shm`), so it works even while the other browser is open and never touches source files.
- **Universal import/export:** Netscape HTML Bookmarks (`.html`) and portable JSON configuration + userscripts backup (`.json`).
- **Double confirmation on destructive actions:** granular **Clear Browsing Data** (time range `1h` / `24h` / `7d` / `all` + 6 categories) requires a 2-step modal with explicit acknowledgement; **Delete All Bookmarks**, **Reset All Settings**, and **Factory Reset** require typing `DELETE` or `RESET` in step 2.

### Lightweight Update Checker (`src/updater.rs`)
- No background daemon and no forced downloads.
- Checks GitHub Releases at most **once every 24 hours** (~15 s after startup so cold start is unaffected), sending `If-None-Match` with cached `ETag` (`304 Not Modified` = 0 response bytes).
- Can be turned off in **Settings → About**, triggered manually (*Check for updates now*), or dismissed per release (*Skip this version*) from the discreet top-bar pill.

### Site Scripts & Styles (`src/userscripts.rs`)
- Lightweight per-domain **Custom CSS** and **Custom JS** rules (`*.youtube.com`, `github.com`, `*`) managed in **Settings → Site Scripts & Styles**.
- Zero RAM cost when empty or disabled; scripts execute strictly inside the isolated web page context with **zero access to browser IPC or tokens**.

### Themes & Internationalization (`en` + `pt-BR`)
- **6 pure-CSS themes** (0 MB extra RAM, no blur effects): **Default Dark**, **OLED Pure Black** (`#000000`), **Graphite**, **Midnight**, **Nord Dark**, and **Clean Light** — all synced with accent color, corner style, density, and native window title bars (DWM on Windows, GTK dark preference on Linux, `NSAppearance` on macOS).
- **Full `en` & `pt-BR` localization** with instant live switching from Settings without restarting, enforced by an automated unit test verifying 100% key parity across both locale files (405 keys).

### Address bar & Internal pages
- Smart omnibox with history/bookmark suggestions, find in page, security badge, zoom indicator, shield popover, and bookmark star.
- Internal pages: `mbrowser://newtab`, `mbrowser://settings`, `mbrowser://bookmarks`, `mbrowser://history`, `mbrowser://downloads`, `mbrowser://about`, and `mbrowser://https-warning`.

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
cargo run                 # debug build, developer tools enabled
cargo run --release       # optimized build
cargo run -- --private    # launch directly into a Private window
```

Set `RUST_LOG=debug` for verbose logs.

## Keyboard shortcuts

These work everywhere, **even while a website has focus**. On macOS use <kbd>Cmd</kbd> instead of <kbd>Ctrl</kbd>.

| Shortcut | Action |
|----------|--------|
| <kbd>Ctrl</kbd>+<kbd>T</kbd> | New tab |
| <kbd>Ctrl</kbd>+<kbd>W</kbd> | Close tab |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> | Reopen closed tab |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>N</kbd> | New Private window |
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
| **Appearance** | Theme (6 palettes), Language (`English` / `Português (Brasil)`), Accent color, Corner style, Layout mode, Density, Bookmarks bar, Home button, Memory Saver indicator, New Tab badge |
| **Performance & Memory** | Memory Saver, Sleep inactive tabs after, Keep pinned tabs awake, Sleep Inactive Tabs Now, Hardware Acceleration (needs restart), Restore previous tabs, Close window with last tab |
| **Search & Privacy** | Default Search Engine, Privacy Profile (`Standard` / `Strict` / `Custom`), Ad & Tracker Blocker, Resist Fingerprinting, WebGL/WebGPU/WebRTC/Sensors/Beacons/Clipboard blocks, HTTPS-Only, Strip URL tracking params, Strict Referrer, GPC, DNT, Block 3rd-party cookies, Clear Browsing Data (2-step), Delete All Bookmarks / Factory Reset (2-step) |
| **Import & Export** | Auto-detect & import from Chromium/Gecko browsers, Netscape HTML Bookmarks import/export, Portable JSON config/userscripts backup |
| **Site Scripts & Styles** | Per-domain Custom CSS & isolated JS rules |
| **About** | Version, license, repository, Automatic update checks + *Check now*, Reset all settings (2-step) |

![Settings](docs/screenshots/settings.png)

![Search & Privacy](docs/screenshots/privacy.png)

![Private Browsing](docs/screenshots/private.png)

## Where your data lives

| What | File | Example (Linux) |
|------|------|-----------------|
| Preferences | `config.json` | `~/.config/mbrowser/config.json` |
| Last session | `session.json` | `~/.config/mbrowser/session.json` |
| Site scripts & styles (created only if used) | `userscripts.json` | `~/.config/mbrowser/userscripts.json` |
| History, bookmarks, downloads, zoom, favicons | `storage.sqlite3` | `~/.local/share/mbrowser/storage.sqlite3` |
| Web profile (cookies, cache) | engine data folder | `~/.local/share/mbrowser/web-data` |

On Windows the files live under `%APPDATA%\mBrowser Project\mBrowser\config\` and `%LOCALAPPDATA%\mBrowser Project\mBrowser\data\`. On macOS they live under `~/Library/Application Support`. All JSON files are written **atomically** (temp file, sync, rename) and tolerate UTF-8 BOMs. Private windows use an ephemeral temp profile that is deleted on close and never touch any of the files above.

## How it works

```
┌───────────────────────── window (tao) ─────────────────────────┐
│  Top bar web view   mbrowser://chrome   y = 0                  │
│  ───────────────────────────────────────────────────────────── │
│  Tab web view (only the active one is visible)  y = bar height │
│  Hidden tabs are throttled/suspended; sleeping tabs are gone   │
└────────────────────────────────────────────────────────────────┘
   Normal windows share ONE WebContext; each Private window gets
   its own isolated ephemeral WebContext destroyed on close.
```

- **Shared profile & lazy subsystems.** Normal tabs share one `WebContext`; `adblock`, `migration`, `updater`, and `userscripts` stay idle/unallocated until actually needed. SQLite runs with lean memory limits (`PRAGMA cache_size=-512`, `mmap_size=0`, `shrink_memory`).
- **Zero-idle event loop.** Uses `ControlFlow::Wait` when idle (only waking on user input, Memory Saver tick, or deferred update timer).
- **Pure core.** Privacy rules, Private Mode storage policy, migration parsers, updater semver/ETag logic, userscript matching, Memory Saver, omnibox, IPC authorization, config, and protocol logic are engine-free and directly unit-tested.
- **Translations.** All UI text comes from `ui/locales/{en,pt-BR}.json`. Adding a language is one JSON file plus one entry in `src/i18n.rs`.

## Security model

- Privileged commands (tabs, navigation, privacy, migration, userscripts, data deletion, updater, private windows) are accepted only from the top bar and from internal pages with narrow per-page capability grants (`src/ipc.rs`).
- The sender identity of every IPC message is assigned by Rust when the web view is created, never claimed by the page.
- **Websites and userscripts can never invoke privileged IPC commands.** Websites can only forward real keyboard shortcuts using a per-tab secret token locked inside a closure; synthetic events are ignored.
- Internal pages are served with a strict Content Security Policy (no inline scripts, no framing), verified by automated tests.

## Packaging & releases

Reproducible packaging recipes live in [`packaging/`](packaging/):
- **Windows:** NSIS installer (`packaging/windows/installer.nsi`) with per-user or per-machine install and optional `http`/`https` Default Browser registration, plus portable `.zip` (`packaging/windows/make_portable.ps1`).
- **Linux:** freedesktop `.desktop` entry (`packaging/linux/mbrowser.desktop`), `.deb` package builder (`packaging/linux/build_deb.sh`), and `AppImage` builder (`packaging/linux/build_appimage.sh`).
- **macOS:** `.app` bundle & `.dmg` script (`packaging/macos/build_app.sh`).
- **CI/CD:** `.github/workflows/ci.yml` runs `cargo check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and locale parity on Windows, Linux, and macOS; `.github/workflows/release.yml` builds and publishes release artifacts automatically on `v*` tags.

## Project layout

```
assets/icons/          SVG, PNG and Windows .ico app icons (embedded via build.rs)
packaging/             Windows NSIS/portable, Linux .desktop/.deb/AppImage, macOS .app
.github/workflows/     ci.yml and release.yml
src/
  main.rs              entry point, multi-window (Normal + Private) event loop
  branding.rs          product name, scheme, repo owner/name and IDs (rename here)
  app/                 central state, command dispatch, overlay panels, pages
  config.rs            config.json (themes, privacy, updates) and session.json
  privacy.rs           privacy presets, fingerprinting/API scripts, HTTPS-Only, tracking strip
  private_mode.rs      StoragePolicy, isolated ephemeral profiles, orphan cleanup
  migration.rs         multi-browser detector, temp-copy SQLite reader, Netscape/JSON I/O
  updater.rs           lightweight GitHub Releases ETag/304 checker
  userscripts.rs       per-domain CSS/JS matcher and isolated injector
  tabs.rs, memory.rs, navigation.rs, webview.rs, protocol.rs, ipc.rs
  i18n.rs, adblock.rs, storage.rs, favicons.rs, downloads.rs, zoom.rs, page_scripts.rs
  platform/            Windows (WebView2/DWM), Linux (WebKitGTK), macOS (WKWebView)
ui/
  locales/             en.json and pt-BR.json (405 keys, exact parity tested)
  shared/              6-theme design tokens, common helpers, shortcuts table
  chrome/              top bar and lazy New Tab (Normal + Private)
  overlay/             suggestions, bookmark, shield (per-site privacy), downloads, find
  pages/               settings, about, history, bookmarks, downloads, https_warning, notfound
```

See [`CLAUDE.md`](CLAUDE.md) and [`design.md`](design.md) for architecture and visual conventions.

## Development

```sh
cargo check
cargo clippy --all-targets -- -D warnings   # 0 warnings on Windows, Linux & macOS
cargo test                                  # 152 unit tests
```

## Known limitations

- macOS builds and `WKContentRuleListStore` integration pass `cargo clippy --all-targets --target x86_64-apple-darwin -- -D warnings`, but have not been interactively benchmarked on physical macOS hardware yet.
- Linux cold-start lazy content-filter compilation and `HardwareAccelerationPolicy::OnDemand` pass `cargo clippy --all-targets --target x86_64-unknown-linux-gnu -- -D warnings`; live Linux cold-start timing should be re-measured on Linux hardware/CI.
- A plain `window.open(url)` opens a tab and loses `window.opener`; sized popups keep it.
- WebView2's baseline multi-process floor (~140 MB private on modern Windows) dominates total idle RAM even while the Rust browser process stays at `5.56 MB`.

## Roadmap

- **Phase 3 (Complete):** Lightweight Privacy Suite, Isolated Private Browsing, Multi-Browser Migration + 2-step data deletion, Lightweight Updater, Userscripts/Custom CSS, 6 Themes, full `pt-BR` localization, macOS `WKContentRuleListStore`, native icons, packaging, and GitHub Actions CI/Release.
- **Later:** Additional languages, end-to-end encrypted optional sync, live macOS/Linux benchmark verification, and signed installers.

## Contributing

Issues and pull requests are welcome. Before opening a PR, run `cargo clippy --all-targets -- -D warnings` and `cargo test`, keep all UI strings in `ui/locales/en.json` and `ui/locales/pt-BR.json` in exact parity, follow [`design.md`](design.md), and keep memory/CPU overhead near zero.

## License

Released under the [MIT License](LICENSE).
