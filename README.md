<div align="center">

<img src="assets/icons/gunwale-128.png" alt="Gunwale" width="84" height="84" decoding="async" />

# Gunwale

**A calm, lightweight desktop browser that respects your memory.**

[![License: MIT](https://img.shields.io/badge/license-MIT-5e8bff.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-2024_edition-orange.svg)
![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS-lightgrey.svg)
![Status](https://img.shields.io/badge/status-1.0_b2_Keel_(Open_Sea)-5e8bff.svg)

</div>

Gunwale is an open-source web browser written in Rust. Instead of bundling its own copy of Chromium, it uses the web engine already installed on your system (WebView2 on Windows, WebKitGTK on Linux, WebKit on macOS) and wraps it in a calm, minimalist **frameless** interface built with plain HTML, CSS and JavaScript. The release binary is **9.84 MB** on Windows (including optimized embedded icons, 10 themes + Custom Theme Studio, compositor-only motion system, vertical sidebar, Tab Groups, Split View, Tab Search, Hover Cards, Energy Saver, opt-in Page Preloading, lazy AES-256-GCM local Vault, categorized AdBlock v2, multi-profile migration with folder trees & Undo, first-launch onboarding, and English & Portuguese locales).

> **Versioning & Channels:** Current line is **Gunwale 1.0 b2 — Keel** (`1.0.0-beta.2`, **Open Sea** channel). Releases use **Harbor** (Stable / *Latest*), **Open Sea** (Beta & RC / *Pre-release*), and future **Storm** (Nightly), backed strictly by SemVer 2.0.0. See [`VERSIONING.md`](VERSIONING.md).

![New Tab](docs/screenshots/newtab.png)

## Table of contents

- [Why Gunwale](#why-gunwale)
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

## Why Gunwale

| Goal | How |
|------|-----|
| **Far less memory** | One shared engine profile for all tabs; background tabs are throttled/suspended immediately, and inactive tabs are *destroyed* by Memory Saver. |
| **Near-zero idle CPU & GPU** | Event-driven Rust loop (`ControlFlow::Wait`), zero polling timers, zero CSS blur/animations in idle UI (`0.04%` CPU and `0%` GPU idle). |
| **Lightweight privacy built in** | Ad & Tracker Blocker, Resist Fingerprinting, granular API blocks, HTTPS-Only mode, tracking-parameter stripping, and truly isolated Private Browsing — injecting 0 bytes of JS for disabled protections. |
| **No bloat** | No Electron, no Node.js, no React, no bundler, no telemetry, no background update daemon. |
| **Yours to customize** | Frameless custom titlebar, 10 pure-CSS themes + Custom Theme Studio, optional vertical sidebar (`Ctrl+B`), customizable New Tab drawer, modular toolbar buttons, lightweight per-site CSS/JS, and live language switching (`en` / `pt-BR`). |

## Benchmarks (Windows)

### `v1.0.0-beta.2` vs. Polish & Full Settings Expansion (`benchmarks/phase3_bench.ps1`)

Measured on the same Windows machine with clean isolated profiles, identical local test pages (`benchmarks/pages/tab1..5.html`), an 8 s settle window, and 10 s CPU/GPU sampling windows (`updates.autoCheck = false`). Values are summed across each browser's full process tree.

| Metric | `v1.0.0-beta.2` (`9.12 MB`) | Polish & Expansion (`9.81 MB`) | Delta / Note |
|---|---:|---:|---|
| **Release binary** | `9.12 MB` | **`9.81 MB`** | `+0.69 MB` (motion system, AES-256-GCM vault, 11-section Settings, Tab Groups, Split View, Tab Search, Energy/Preload/Startup) |
| **Cold start — window mapped (`window_ms`)** | `98 ms` | **`90 ms`** | **−8 ms faster** (median of 3 runs after 1 warm-up) |
| **Cold start — top bar painted (`top_bar_ms`)** | `1068 ms` | **`1029 ms`** | **−39 ms faster** |
| **0 tabs idle — Rust process Private WS** | `6.00 MB` | **`6.01 MB`** | Strictly within `≤ 6–7 MB` target (Vault, AdBlock & Preload stay lazy) |
| **0 tabs idle — Total Private WS / Working Set** | `144.46 MB` / `353.46 MB` (`7` procs) | **`147.46 MB` / `358.79 MB`** (`7` procs) | `+3.00 MB` total (`+0.01 MB` Rust) |
| **0 tabs idle — CPU / GPU (10 s avg)** | `0.12%` (`0.02%` Rust) / `0.0%` GPU | **`0.08%` (`0.05%` Rust) / `0.0%` GPU** | **Lower idle CPU** & confirmed **`0%` GPU / `0 MB` VRAM** with motion system |
| **5 active tabs — Total Private WS / WS** | `366.83 MB` / `542.61 MB` (`12` procs, `5/5`) | **`367.79 MB` / `547.13 MB`** (`12` procs, `5/5`) | `+0.96 MB` total; Rust process `6.63 MB` |
| **5 active tabs — Idle CPU / GPU (10 s)** | `0.12%` / `0.0%` | **`0.20%` / `0.0%`** | `0.05%` Rust CPU, `0%` GPU |
| **5 active tabs — Tab switching CPU / GPU (10 s)** | `0.20%` / `0.0%` | **`0.16%` / `0.0%`** | **Lower switching CPU**, `0.03%` Rust CPU, `0 MB` VRAM |
| **5 active tabs — Continuous scroll CPU / GPU (10 s)** | `0.03%` (`0.00%` Rust) / `0.0%` | **`0.14%` (`0.01%` Rust) / `0.0%`** | `0.01%` Rust CPU, `0%` GPU |
| **10 active tabs — Private WS / WS (`17` procs, `6/10`)** | `504.31 MB` / `619.95 MB` | **`507.18 MB` / `623.41 MB`** | Rust process `8.47 MB` |
| **10 tabs after *Sleep Now* — Private WS / WS** | `219.58 MB` / `454.11 MB` (`8` procs) | **`221.29 MB` / `456.11 MB`** (`8` procs) | **−285.89 MB (−56.4%)** and `17 → 8` procs instantly |
| **50-tab open/close churn — Rust Private WS** | `5.63 → 7.36 MB` (`+1.73 MB`) | **`6.04 → 7.93 MB` (`+1.89 MB`)** | Bounded, no runaway leak |

Raw JSON files: [`benchmarks/results/beta2-final-windows.json`](benchmarks/results/beta2-final-windows.json) and [`benchmarks/results/polish-final-windows.json`](benchmarks/results/polish-final-windows.json) (earlier baselines: [`phase3-final-windows.json`](benchmarks/results/phase3-final-windows.json), [`phase2-baseline-windows.json`](benchmarks/results/phase2-baseline-windows.json)).

### Cross-browser RAM comparison (Phase 2 reference, `benchmarks/pages/simple.html`)

Measured on Windows (`DisplayVersion 25H2`, build `26200.9711`, WebView2 Runtime `159.0.4402.72`) with clean isolated profiles and all tabs actively loaded (Memory Saver disabled):

| Browser | Version | 0 tabs Private WS | 5 tabs Private WS | 10 tabs Private WS | 10 tabs Total WS |
|---|---|---:|---:|---:|---:|
| **Gunwale** (formerly mBrowser) | `0.1.0` (WebView2 `159.0.4402.72`) | **89.4 MB** (`7` procs) | **148.7 MB** (`12` procs) | **202.1 MB** (`17` procs) | **725.8 MB** |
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
- **Tab Groups, Split View, Tab Search & Hover Cards:** organize tabs into collapsible colored groups (optionally pinned on the bookmarks bar), view two tabs side by side in **Split View** reusing the two existing WebViews (zero extra WebView), jump across open and recently closed tabs with **Tab Search** (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>A</kbd>), toggle MRU <kbd>Ctrl</kbd>+<kbd>Tab</kbd>, and inspect tab status via calm **Tab Hover Cards**.
- **Energy Saver & Opt-in Page Preloading (`src/energy.rs`, `src/preload.rs`):** OS battery/AC detection (laptops get *Off*, *Below 20%*, *Unplugged*, *Always*; desktops see *Off* / *Always*) that trims background work, shortens sleep thresholds, and disables animations when active. Page Preloading is **off by default** and offers direct-from-device lightweight `preconnect` or single-slot `prefetch` with zero third-party proxy servers (automatically disabled in Private Browsing, Energy Saver, and blocked domains).
- **Lazy Local Encrypted Vault (`src/vault.rs`, `src/autofill.rs`):** 100% local AES-256-GCM encrypted password, payment (never stores CVV), contact, and document vault protected by OS DPAPI (Windows) or `0600` key file (Unix), opened only on demand (`0 MB` RAM when unused), disabled in Private Browsing, with standard CSV import/export and dedicated `gunwale://passwords` tab.

### Frameless Titlebar, Vertical Sidebar & Mouse Navigation
- **Custom frameless chrome:** tabs and window controls (`− □ ×`) render inside `gunwale://chrome` with zero extra process. Windows keeps native Aero Snap, Snap Layouts, resize borders, subtle DWM shadow, and taskbar-aware maximize via `WM_NCCALCSIZE` / `WM_NCHITTEST` / `WM_GETMINMAXINFO` / `DwmExtendFrameIntoClientArea`. Linux uses undecorated drag/resize hooks; macOS uses a transparent titlebar with traffic-light left padding.
- **Unified navigation & focus restore:** a unified per-tab back/forward stack seamlessly crosses lazy New Tab, internal pages (`gunwale://settings`, etc.), and external websites. Mouse side buttons (`XButton1`/`XButton2`, `WM_APPCOMMAND`, Linux buttons 8/9) are 80 ms-deduplicated so they work everywhere without double-firing. Returning to the window (`WM_ACTIVATE` / `WindowEvent::Focused(true)`) restores keyboard focus immediately via `MoveFocus` / `grab_focus` / `makeFirstResponder`, paired with `AcceleratorKeyPressed` shortcut handling.

![Vertical Sidebar](docs/screenshots/sidebar.png)

### Lightweight Privacy Suite (`src/privacy.rs`) & AdBlock v2 (`src/adblock.rs`)
Configured via **Quick Profiles** (**Standard**, **Strict**, **Custom**) in `gunwale://settings`, individual toggles, and **per-site exceptions** in the address-bar Shield popover:
- **Smart Ad & Tracker Blocker (`adblock.rs` v2):** categorized rules (**Ads**, **Trackers**, **Annoyances/Cookie banners**), strict same-site first-party guard (`source_url` tracked on `NavigationStarting` so direct visits never lose first-party CSS/images), `MBAB`/`MBAC` binary snapshot caching (lazy-loaded on first web tab), sanitized domain-only cosmetic CSS element hiding, weekly `ETag`/`304` list updates, custom filter rules, allowed sites, Shield network + cosmetic counts, and one-click *"Reload without protections"*. External web views default to a standard white (`#FFFFFF`) canvas.
- **Resist Fingerprinting:** deterministic per-session noise on Canvas (`toDataURL`, `toBlob`, `getImageData`) and AudioContext (`getChannelData`, `AnalyserNode`), hardware/system normalization (`hardwareConcurrency`, `deviceMemory`, `screen.colorDepth`), `performance.now()` precision reduction, WebGL vendor/renderer masking, and empty `navigator.plugins` / `mimeTypes`.
- **Granular API Blocks:** individual toggles for **Block WebGL**, **Block WebGPU**, **WebRTC IP Leak Protection**, **Block Hardware & Sensor APIs** (Battery, Gamepad, DeviceOrientation/Motion, WebUSB, WebBluetooth, WebSerial, WebHID, Idle Detection), **Block Hyperlink Auditing & Beacons** (`<a ping>`, tracker `sendBeacon`), and **Clipboard & Permissions Guard** (blocks silent clipboard reads and denies intrusive permission prompts by default).
- **Network & Safe Browsing:** **HTTPS-Only Mode** (upgrades `http://` to `https://` except `localhost`/LAN, falling back to a clean `gunwale://https-warning` interstitial with *Go Back*, *Continue once*, or *Always allow HTTP for this site*), **Strip URL Tracking Parameters** (`utm_*`, `fbclid`, `gclid`, `msclkid`, `mc_cid`, `igshid`, `si`, etc. stripped in Rust before navigation), **Strict Referrer Policy**, **Global Privacy Control (`Sec-GPC: 1`)**, **Do Not Track**, and native **Third-Party Cookie Blocking**.
- **Zero-overhead rule:** the injected protection script is built dynamically containing **only enabled blocks** — disabled toggles add 0 bytes to pages.

### Isolated Private Browsing (`src/private_mode.rs`)
Open with <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>N</kbd>, the toolbar icon, or `gunwale --private`:
- **100% isolated profile:** each private window gets a dedicated ephemeral engine context (`WebsiteDataManager::new_ephemeral` on Linux, `.with_incognito(true)` + unique temporary directory on Windows/macOS) with automatic cleanup on close and defensive orphan cleanup on startup.
- **Zero persistent writes:** private windows never write history, favicons, zoom preferences, downloads history, or `session.json` to `storage.sqlite3` or `config/`.
- **Hardened by default:** automatically enables Ad & Tracker Blocker, Resist Fingerprinting, URL tracking parameter stripping, Strict Referrer, HTTPS-Only, WebRTC IP protection, and third-party cookie blocking without touching your normal profile settings.
- **Calm visual cue:** subtle Private pill + tinted chrome + dedicated Private New Tab explaining what Private Browsing protects (and what your ISP/network can still see).

### Multi-Profile Migration, Folders & Undo (`src/migration.rs`)
- **Multi-profile auto-detection** across Windows, Linux, and macOS reading friendly names from `Local State`/`Preferences` and `profiles.ini`:
  - *Chromium family:* Google Chrome, Microsoft Edge, Brave, Opera / Opera GX, Vivaldi, Chromium, Arc (Windows).
  - *Gecko family:* Mozilla Firefox, LibreWolf, Waterfox, Zen Browser.
- **3-step wizard with preview & Undo:** scans real counts before import, preserves full **nested bookmark folder hierarchies** (`bookmark_folders`, SQLite schema v3), imports history with range filter (`days30` / `days90` / `all`), **Top Sites / Quick Links**, and default/custom **Search Engines** (`Web Data`). Always reads from a **safe temporary read-only copy** (never locks or alters source browsers), supports `Skip`/`Merge`, progress updates, async favicon pre-warming, and **one-click Undo** (`import_batch_id`).
- **Universal import/export:** drag-and-drop Netscape HTML Bookmarks (`.html`) and portable JSON configuration + themes + userscripts backup (`.json`).
- **Double confirmation on destructive actions:** granular **Clear Browsing Data** (time range `1h` / `24h` / `7d` / `all` + 6 categories) requires a 2-step modal with explicit acknowledgement; **Delete All Bookmarks**, **Reset All Settings**, and **Factory Reset** require typing `DELETE` or `RESET` in step 2.

![Migration Wizard](docs/screenshots/migration.png)

### Lightweight Update Checker (`src/updater.rs`)
- No background daemon and no forced downloads.
- Checks GitHub Releases at most **once every 24 hours** (~15 s after startup so cold start is unaffected), sending `If-None-Match` with cached `ETag` (`304 Not Modified` = 0 response bytes).
- Can be turned off in **Settings → About**, triggered manually (*Check for updates now*), or dismissed per release (*Skip this version*) from the discreet top-bar pill.

### Site Scripts & Styles (`src/userscripts.rs`)
- Lightweight per-domain **Custom CSS** and **Custom JS** rules (`*.youtube.com`, `github.com`, `*`) managed in **Settings → Site Scripts & Styles**.
- Zero RAM cost when empty or disabled; scripts execute strictly inside the isolated web page context with **zero access to browser IPC or tokens**.

### Deep Customization, Themes & i18n (`en` + `pt-BR`)
- **10 curated pure-CSS themes + Custom Theme Studio** (0 MB extra RAM, no blur effects): **Default Dark**, **OLED Pure Black**, **Graphite**, **Midnight**, **Nord Dark**, **Clean Light**, **Catppuccin Mocha**, **Tokyo Night**, **Rosé Pine**, and **Warm Charcoal**, plus a live **Custom Theme** editor with WCAG contrast checking and JSON import/export/reset — synced with native OS chrome (DWM/GTK/`NSAppearance`).
- **Layouts, bars & typography:** **Top Tabs**, **Compact Single-Row**, or collapsible/resizable **Vertical Sidebar** (`sidebarLeft` / `sidebarRight`, <kbd>Ctrl</kbd>+<kbd>B</kbd>); tab style/width/close button modes; omnibox style/alignment; bookmarks bar modes (`always` / `newTab` / `never`); 8 modular toolbar toggles; UI font/scale (`90–110%`), default web zoom (`75–150%`), and motion level (`smooth` / `snappy` / `reduced`).
- **Clean New Tab & live customization drawer:** removes the old Memory Saver badge from New Tab and adds a quiet corner button opening a live drawer for solid/gradient/local-wallpaper backgrounds (+ dim), clock (`12h`/`24h`), greeting, search toggle, Quick Links (`4`/`6`/`8` columns, shape, drag-reorder), and local notes.
- **5-step first-launch onboarding (`gunwale://welcome`):** language, live theme & layout preview, privacy & Memory Saver preset, direct browser migration, and Default Browser shortcut — skippable from step 1.
- **Full `en` & `pt-BR` localization** with instant live switching without restarting, enforced by an automated unit test verifying 100% key parity across both locale files (**815 keys**).

![Welcome Onboarding](docs/screenshots/welcome.png)

### Address bar & Internal pages
- Smart omnibox with history/bookmark suggestions, find in page, security badge, zoom indicator, shield popover, and bookmark star.
- Internal pages: `gunwale://newtab`, `gunwale://welcome`, `gunwale://settings`, `gunwale://passwords`, `gunwale://bookmarks` (with folder tree), `gunwale://history`, `gunwale://downloads`, `gunwale://about`, and `gunwale://https-warning`.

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
git clone https://github.com/Hansolox80/gunwale.git
cd gunwale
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
| <kbd>Ctrl</kbd>+<kbd>B</kbd> | Toggle vertical sidebar (collapse/expand) |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>A</kbd> | Open Tab Search (open & recently closed tabs) |
| <kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> | Toggle Split View |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>E</kbd> | Toggle Side Panel |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> | Open Settings |
| <kbd>F11</kbd> | Toggle fullscreen |

## Settings

| Section | Options |
|---------|---------|
| **Appearance** | Color mode (`Dark` / `Light` / `Follow system`), 10 curated themes + Custom Theme Studio, Accent, Corners, Borders, UI font/scale/motion, Default zoom (`50–200%`), Web Page Typography (sizes & font families for websites only), Language (`en` / `pt-BR`) |
| **Toolbar & Tabs** | Layout (`Standard` / `Compact` / `Sidebar Left` / `Sidebar Right`), Hover-expand sidebar, Side panel position, Density, Tab style/width/overflow/close mode, Tab Groups, MRU `Ctrl+Tab`, Tab Hover Card, Drag-to-Split, Omnibox style/align/full URL, Bookmarks bar mode, Modular toolbar buttons, Tab behavior |
| **New Tab page** | Quick Presets (`Minimal` / `Focus` / `Full panel`), Solid / 4 ambient gradients / local wallpaper + dim, Clock (`12h`/`24h`), Greeting, Search toggle, Quick Links columns/shape, Local notes, Hide corner trigger |
| **On Startup** | Open New Tab / Restore previous session / Specific pages (*Use currently open pages*), Launch automatically with OS (`start_with_os`, off by default) |
| **Performance & Memory** | Memory Saver, Sleep inactive tabs after, Keep pinned tabs awake, Sleep Inactive Tabs Now, Energy Saver (battery-aware), Page Preloading (off by default: lightweight preconnect / single-slot prefetch), Hardware Acceleration |
| **Privacy & Security** | Default Search Engine, Privacy level (`Standard` / `Strict` / `Custom`), AdBlock v2 (Ads / Trackers / Annoyances / Cosmetic hiding / Custom rules / Weekly updates / Allowed sites), Resist Fingerprinting, WebGL/WebGPU/WebRTC/Sensors/Beacons/Clipboard blocks, HTTPS-Only, Strip URL tracking params, Strict Referrer, GPC, DNT, Block 3rd-party cookies, Clear Browsing Data (2-step), Delete All Bookmarks / Factory Reset (2-step) |
| **Autofill & Vault** | Lazy AES-256-GCM local vault (Passwords, Payment methods [no CVV], Addresses & contact, Documents & travel), CSV import/export, fill-only-on-click guard, timed clipboard clear, dedicated `gunwale://passwords` tab |
| **Downloads** | Native download folder picker, Ask where to save each file, Show downloads panel on completion, Full downloads history & clear |
| **Import & Export** | 3-step multi-profile Chromium/Gecko wizard with preview counts, nested folders, history range, Top Sites, Search Engines & Undo; drag-and-drop Netscape HTML / JSON backup |
| **Site Scripts & Styles** | Per-domain Custom CSS & isolated JS rules |
| **About** | Version, license, repository, Update channel (`Stable` / `Beta`), Automatic update checks + *Check now* (with pre-release fallback), Reset all settings (2-step) |

![Settings](docs/screenshots/settings.png)

![Search & Privacy](docs/screenshots/privacy.png)

![Private Browsing](docs/screenshots/private.png)

## Where your data lives

| What | File | Example (Linux) |
|------|------|-----------------|
| Preferences | `config.json` | `~/.config/gunwale/config.json` |
| Last session | `session.json` | `~/.config/gunwale/session.json` |
| Site scripts & styles (created only if used) | `userscripts.json` | `~/.config/gunwale/userscripts.json` |
| History, bookmarks, downloads, zoom, favicons | `storage.sqlite3` | `~/.local/share/gunwale/storage.sqlite3` |
| Web profile (cookies, cache) | engine data folder | `~/.local/share/gunwale/web-data` |

On Windows the files live under `%APPDATA%\Gunwale Project\Gunwale\config\` and `%LOCALAPPDATA%\Gunwale Project\Gunwale\data\`. On macOS they live under `~/Library/Application Support`. If an older `mBrowser` profile exists and no `Gunwale` directory exists yet, it is migrated automatically on first launch. All JSON files are written **atomically** (temp file, sync, rename) and tolerate UTF-8 BOMs. Private windows use an ephemeral temp profile that is deleted on close and never touch any of the files above.

## How it works

```
┌───────────────────────── window (tao) ─────────────────────────┐
│  Top bar web view   gunwale://chrome   y = 0                   │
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
- **Linux:** freedesktop `.desktop` entry (`packaging/linux/gunwale.desktop`), `.deb` package builder (`packaging/linux/build_deb.sh`), and `AppImage` builder (`packaging/linux/build_appimage.sh`).
- **macOS:** `.app` bundle & `.dmg` script (`packaging/macos/build_app.sh`).
- **CI/CD:** `.github/workflows/ci.yml` runs `cargo check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, and locale parity on Windows, Linux, and macOS; `.github/workflows/release.yml` builds and publishes release artifacts automatically on `v*` tags.

## Project layout

```
assets/icons/          Optimized PNG and Windows .ico app icons (embedded via build.rs)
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
  locales/             en.json and pt-BR.json (815 keys, exact parity tested)
  shared/              10-theme + custom + group tokens, motion.css, common helpers, shortcuts table
  chrome/              frameless top bar, vertical sidebar, Tab Groups, Split View, window controls, clean NTP + hover-reveal drawer
  overlay/             suggestions, bookmark, shield, downloads, find, Tab Search, Tab Hover Card
  pages/               settings (11 sections), passwords (local vault), welcome, about, history, bookmarks (folders), downloads, https_warning, notfound
```

See [`CLAUDE.md`](CLAUDE.md) and [`design.md`](design.md) for architecture and visual conventions.

## Development

```sh
cargo check
cargo clippy --all-targets -- -D warnings   # 0 warnings on Windows, Linux & macOS
cargo test                                  # 211 unit tests (+ live GitHub updater check)
```

## Known limitations

- macOS builds and `WKContentRuleListStore` integration pass `cargo clippy --all-targets --target x86_64-apple-darwin -- -D warnings`, but have not been interactively benchmarked on physical macOS hardware yet.
- Linux cold-start lazy content-filter compilation and `HardwareAccelerationPolicy::OnDemand` pass `cargo clippy --all-targets --target x86_64-unknown-linux-gnu -- -D warnings`; live Linux cold-start timing should be re-measured on Linux hardware/CI.
- A plain `window.open(url)` opens a tab and loses `window.opener`; sized popups keep it.
- WebView2's baseline multi-process floor (~140 MB private on modern Windows) dominates total idle RAM even while the Rust browser process stays at `5.56 MB`.

## Roadmap

- **Version & Channels (`VERSIONING.md`):** See [`VERSIONING.md`](VERSIONING.md) for the **Harbor** (Stable), **Open Sea** (Beta/RC), and **Storm** (future Nightly) channels, nautical codenames (**Keel**, **Bowline**, **Starboard**, **Compass**, **Galleon**), and SemVer 2.0.0 mapping.
- **v1.0.0-beta.2 — Keel (Open Sea, Current):** Rebranded to **Gunwale** with optimized custom icon (`gunwale.ico` 12.26 KB, `logo-32.png` 0.55 KB, `logo-64.png` 1.44 KB), frameless custom titlebar (`− □ ×`), unified tab history & mouse back/forward, `Alt+Tab` focus restoration, AdBlock v2 (same-site guard, categories, binary snapshots, cosmetic CSS, `ETag` updates), clean New Tab + live drawer, 10 themes + Custom Theme Studio, Vertical Sidebar (`Ctrl+B`), 5-step onboarding (`gunwale://welcome`), Migration v3 (multi-profile, folders, preview, Undo), MUI2 NSIS / updated Linux packages.
- **Later:** Additional languages, tab groups, end-to-end encrypted optional sync, live macOS/Linux benchmark verification, and signed installers.

## Contributing

Issues and pull requests are welcome. Before opening a PR, run `cargo clippy --all-targets -- -D warnings` and `cargo test`, keep all UI strings in `ui/locales/en.json` and `ui/locales/pt-BR.json` in exact parity, follow [`design.md`](design.md), and keep memory/CPU overhead near zero.

## License

Released under the [MIT License](LICENSE).
