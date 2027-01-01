<p align="center">
  <img src="assets/icons/gunwale-128.png" width="88" height="88" alt="Gunwale" />
</p>
<h1 align="center">Gunwale</h1>
<p align="center">
  A calm, lightweight desktop browser built in Rust on your OS web engine.
</p>
<p align="center">
  1.0-b9 &bull; Keel (Open Sea) &middot; MIT &middot; <a href="https://apps.microsoft.com/detail/9ncj4p9cd14q">Microsoft Store</a> &middot; <a href="https://github.com/Hansolox80/gunwale/releases">Releases</a> &middot; <a href="VERSIONING.md">Versioning</a> &middot; <a href="design.md">Design</a>
</p>

Gunwale is an open-source desktop browser written in Rust (`tao` + `wry`, edition 2024). Instead of bundling Chromium, it uses the web engine already installed on your system (WebView2 on Windows, WebKitGTK 4.1 on Linux, WKWebView on macOS) behind a frameless interface made of plain embedded HTML, CSS, and JavaScript. The Windows release binary is about **7 MB** (`lto = "fat"`, stripped, no executable packer) with no Electron, Node.js, React, bundler, telemetry, or background update daemon.

![Gunwale New Tab](docs/screenshots/newtab.png)

## Highlights

- **Multi-part accelerated Rust downloader (`src/downloader.rs`):** the first answer of the server already brings the file, and byte-range downloads are then split into parallel workers (up to 16 connections, fixed 64 KiB buffer per worker) with dynamic work-stealing, manual redirect resilience (up to 10 hops) for CDNs, same-origin cookie isolation, transparent single-stream fallback, and zero-CPU `Condvar` pause/resume. Includes a native 368 px Downloads popover with open folder, inline search, retry, pause all, clear and double-click **Open when done**.
- **Open-canvas native error page (`gunwale://error`):** replaces engine built-in error pages completely (zero Edge branding) with a plain explanation, tips you can act on, the engine's error code, real on-demand Rust network diagnostics (internet reachability, DNS resolution, TCP connect latency), and smart ad/tracker click-redirect clean target extraction.
- **Address bar that completes addresses (`src/autocomplete.rs`):** the first letters of a site you visit often are completed in place from your history and bookmarks, on this computer only. Enter accepts, Backspace gives up, and accents, input methods and pasted text are never interrupted.
- **Time Machine (`gunwale://timemachine`, `src/timemachine/`):** keeps copies of the pages you visit, only on this computer, so that you can see what changed (text line by line, appearance side by side or under a divider, links and images), read a page offline without its scripts, recover its texts, images and links, and bring back the tabs of another day. It is off until you turn it on in Settings: while it is off it saves nothing and does no work, and what was saved before stays until you delete it. It reads a page once, after it settled, and never writes to it: no observers, no hooks. What is typed in forms, sign-in and payment pages, and private windows are never saved. Each part is kept once (SHA-256), compressed, under a limit that you choose (100 MB to 2 GB, 250 MB at first). Three modes: smart, only watched sites, only when you ask.
- **Local statistics (`gunwale://stats`):** 100% local SQLite dashboard (schema v6) (`Today`, `7d`, `30d`, `All`) with zero chart libraries, zero telemetry, live Rust RAM readout, blocked/visited domain breakdowns, daily activity, time-of-day distribution, and download stats. Private Browsing is never recorded.
- **Native styled context menus:** rendered in the shared `overlay` view (zero extra WebViews) across tabs, tab groups, web pages, New Tab, and toolbar icons — right-click optional toolbar icons (Downloads, Private Window, Statistics, etc.) to hide or restore them directly from the bar or Settings.
- **Public AdBlock lists (`src/filter_lists.rs`, `src/adblock.rs`):** Peter Lowe's Ad and Tracking Server List, EasyList, EasyPrivacy, uBlock Origin Filters, EasyList Cookie, and Fanboy's Annoyances in 3 selectable sizes (**Compact**, **Balanced**, **Full**). Lazy-loaded binary snapshots keep idle RAM at zero, read in the background and paired with a strict same-site first-party guard, cosmetic CSS, weekly `ETag`/`304` updates for each list by itself, custom rules, and per-site exceptions. A list that didn't come is named in Settings and in the shield, with the reason, and asked for again minutes later. Ads inside YouTube videos are taken out too (`src/video_ads.rs`). On Linux and macOS, where WebKit takes at most 150,000 rules per list, larger sets are split into several native lists, so none is ignored; on Windows the built-in engine checks each request and has no such limit.
- **Clean New Tab & deep customization:** three complete New Tab pages to start from (Zen, Classic, Dashboard), a blank page or a site of yours, with patterns, a blurred photo, clock and notes, a **live New Tab preview** inside `Settings → New Tab page`, 18 curated pure-CSS themes (one for light and one for dark, following the system) plus **Custom Theme Studio** (live WCAG contrast check & JSON import/export), an accent colour for any theme, 3 densities, a **Vertical Sidebar** (`Ctrl+B`) that can stay as icons and open over the page under the pointer, **Tab Groups** with drag-and-drop, **Split View** (`Ctrl+Alt+S`), **Workspaces** (the tabs and groups of a window under a name, asleep until you click them), **sites as apps** (Windows: a window of its own and a shortcut, nothing runs while it is closed), **Tab Search** (`Ctrl+Shift+A`), **tab cards** with a picture and the memory of the page, **Energy Saver**, opt-in **Page Preloading** (off by default), and live `en` / `pt-BR` / `fr` / `ru` / `tr` / `hi` switching (**2,095 keys**, exact parity tested).
- **Shortcuts, search engines & one file for all of it (`src/keys.rs`, `src/customization.rs`):** 50 commands with keys you can change and a check for conflicts, search engines of your own with a keyword in the address bar (`yt rust`, `gh gunwale`), and export/import of the whole customization as one JSON file without passwords, history or privacy choices.
- **Links behind the page & their address in a corner:** middle click, `Ctrl`+click and *Open link in new tab* load in the background on the three systems (`Shift` brings the tab to the front), and the address of the link under the pointer shows in a corner, with the host never cut.
- **Profiles (`src/profiles.rs`):** *Profiles…* in the menu of a tab keeps work and home apart, or two people at one computer: each profile has its own sign-ins, history, bookmarks, passwords, extensions and settings, in a folder and a process of its own. The window says which one it is. A closed profile is only files; an open one costs more than a second window (35 MB of private memory instead of 16 on Linux), because nothing that could mix them is shared.
- **Workspaces and sites as apps (`src/workspaces.rs`, `src/webapps.rs`):** save the tabs and groups of a window under a name and open them later, asleep until you click them; and on Windows, *Install site as app…* gives a site a window of its own with shortcuts on the desktop and in the Start menu. Nothing runs while they are closed.
- **Encrypted local vault & smart login popup (`src/vault.rs`, `src/autofill.rs`):** lazy AES-256-GCM vault (key sealed with DPAPI on Windows, kept in the system keyring on Linux, or in a `0600` file on macOS and where there is no keyring) for passwords, payment methods (never stores CVV), addresses, and documents, paired with a top-right save/update and 1-click autofill popup reusing the shared `overlay` view. Strict origin matching never downgrades HTTPS to HTTP; disabled in Private Browsing; CSV import/export and dedicated `gunwale://passwords`.
- **In-app uninstaller (`src/uninstaller.rs`):** remove Gunwale right from Settings with an explicit choice between **Keep my data** and **Delete all personal data** (Windows NSIS `/REMOVE_DATA=0|1` or detached cleanup helper for portable/Unix). A copy in your own folder installs, updates and uninstalls on Windows without administrator rights.

## Table of contents

- [Why Gunwale](#why-gunwale)
- [Installation](#installation)
- [Security scans](#security-scans)
- [Screenshots](#screenshots)
- [Benchmarks (Windows)](#benchmarks-windows)
- [Benchmarks (Linux)](#benchmarks-linux)
- [More features](#more-features)
- [Common questions](#common-questions)
- [Build from source](#build-from-source)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Where your data lives](#where-your-data-lives)
- [Security model](#security-model)
- [Project layout](#project-layout)
- [Development](#development)
- [Known limitations](#known-limitations)
- [Versioning & roadmap](#versioning--roadmap)
- [Contributing](#contributing)
- [Support](#support)
- [License](#license)

## Why Gunwale

| Goal | Approach |
|------|----------|
| **Low memory** | One shared engine profile across normal tabs; hidden tabs that play nothing drop to low priority and stop (Windows); inactive tabs are destroyed by Memory Saver, sooner when the computer is short of memory; 20 s after the last use the browser gives back to Windows the RAM that it doesn't need at that moment; an optional limit of awake tabs. |
| **Near-zero idle CPU & GPU** | Event-driven Rust loop (`ControlFlow::Wait`), zero idle polling timers, compositor-only transitions (`transform`/`opacity`), zero `backdrop-filter` blur (`0.04%` Rust CPU, `0%` GPU idle). |
| **Privacy without bloat** | Ad & Tracker Blocker, Resist Fingerprinting, granular API blocks, HTTPS-Only mode, tracking-parameter stripping, and ephemeral Private Browsing — injecting 0 bytes of JS for disabled protections. |
| **No runtime baggage** | Plain HTML/CSS/JS embedded at compile time; lazy-loaded SQLite, vault, adblock, and updater modules. |
| **Calm customization** | Frameless custom titlebar, 18 themes + Custom Theme Studio, 20 styles of the icon, editable keyboard shortcuts, Vertical Sidebar, modular hide/restore toolbar icons, live New Tab preview, per-site CSS/JS, and `en` / `pt-BR` / `fr` / `ru` / `tr` / `hi`. |

## Installation

### Microsoft Store (Windows)

**[Get Gunwale from the Microsoft Store](https://apps.microsoft.com/detail/9ncj4p9cd14q).** That copy is signed by Microsoft, and the Store keeps it up to date, so it doesn't look for updates by itself. A new version arrives there after Microsoft has certified it, which can be later than here. It starts with a profile of its own and doesn't take over the data of a copy installed from GitHub.

### Downloads from GitHub

The installer and the other files below stay for who prefers them.

Pre-built binaries for `v1.0.0-beta.9` (**Gunwale 1.0-b9 — Keel**, Open Sea channel) are in [GitHub Releases](https://github.com/Hansolox80/gunwale/releases):

| OS | Format | File |
|----|--------|------|
| Windows (x64) | NSIS Installer (per-user or all-users) | `gunwale-v1.0.0-beta.9-windows-x64-setup.exe` |
| Windows (x64) | Portable archive | `gunwale-v1.0.0-beta.9-windows-x64-portable.zip` |
| Linux (x86_64) | Debian / Ubuntu (`.deb`) | `gunwale_1.0.0-beta.9_amd64.deb` |
| Linux (x86_64) | AppImage | `Gunwale-v1.0.0-beta.9-linux-x86_64.AppImage` |
| Linux (x86_64) | Tarball (`.tar.gz`) | `gunwale-v1.0.0-beta.9-linux-x86_64.tar.gz` |
| Linux (ARM64) | `.deb`, AppImage, tarball | `gunwale_1.0.0-beta.9_arm64.deb`, `Gunwale-v1.0.0-beta.9-linux-aarch64.AppImage`, `gunwale-v1.0.0-beta.9-linux-aarch64.tar.gz` |
| macOS (Apple Silicon) | Disk Image (`.dmg`) / App Bundle (`.zip`) | `Gunwale-v1.0.0-beta.9-macos-arm64.dmg` / `.zip` |
| macOS (Intel) | Disk Image (`.dmg`) / App Bundle (`.zip`) | `Gunwale-v1.0.0-beta.9-macos-x86_64.dmg` / `.zip` |
| All | SHA-256 Checksums | `SHA256SUMS.txt` |

### What Linux needs

Gunwale shows websites with the web engine of your system, **WebKitGTK 4.1**, and uses **OpenSSL 3**. The `.deb` installs both. The AppImage and the tarball take them from your system, so install them once:

| System | Command |
|---|---|
| Arch, CachyOS, Manjaro | `sudo pacman -S --needed webkit2gtk-4.1 gst-plugins-good openssl-3` |
| Debian 12+, Ubuntu 22.04+ | `sudo apt install libwebkit2gtk-4.1-0 libssl3` |
| Fedora | `sudo dnf install webkit2gtk4.1 openssl3-libs` |
| openSUSE | `sudo zypper install libwebkit2gtk-4_1-0 gstreamer-plugins-good libopenssl3` |

If something is missing, the AppImage says what, with the command for your system, in the terminal or in a window. An automatic test runs that command and starts the program on eight systems: Arch, CachyOS, Fedora, openSUSE Tumbleweed, Debian 12 and 13, Ubuntu 22.04 and 24.04. On Arch and CachyOS it opens a page too.

- **The AppImage says that it can't mount itself:** install `fuse3`, or start it with `--appimage-extract-and-run`.
- **MP4 video (H.264/AAC)** needs a codec package: `gst-libav` (Arch), `gstreamer1.0-libav` (Debian, Ubuntu; the `.deb` installs it) or `gstreamer1-plugin-libav` (Fedora). Without it, an MP4 address is downloaded instead of played.
- **An empty window or a flickering page** comes from some graphics drivers: start Gunwale with `WEBKIT_DISABLE_DMABUF_RENDERER=1` in front of its name.

### Check your download

The files on GitHub have **no commercial signature**, so your system can't tell who made them. Two checks can. (The copy from the [Microsoft Store](#microsoft-store-windows) is signed by Microsoft.)

**1. Where it was built.** From `1.0-b4` on, every file of a release, `SHA256SUMS.txt` included, carries a signed [attestation](https://docs.github.com/en/actions/concepts/security/artifact-attestations): proof that the [release workflow](.github/workflows/release.yml) of this repository built it from public code. With the [GitHub CLI](https://cli.github.com), signed in:

```sh
gh attestation verify gunwale-v1.0.0-beta.9-windows-x64-setup.exe --repo Hansolox80/gunwale
```

**2. That it arrived whole.** Put `SHA256SUMS.txt` next to the file:

```sh
# Linux
sha256sum -c SHA256SUMS.txt --ignore-missing
# macOS
shasum -a 256 -c SHA256SUMS.txt --ignore-missing
```

```powershell
# Windows (PowerShell): compare with the line of the file in SHA256SUMS.txt
Get-FileHash .\gunwale-v1.0.0-beta.9-windows-x64-setup.exe -Algorithm SHA256
```

The built-in updater makes the second check by itself and refuses a file that doesn't match.

### First run

- **Windows:** SmartScreen may say *Windows protected your PC*. Choose **More info → Run anyway** (*Mais informações → Executar assim mesmo*).
- **macOS:** Gatekeeper may refuse to open the app. Move it to Applications and run `xattr -cr /Applications/Gunwale.app` once.

An antivirus can also mistake a new, unsigned program for a threat. Make the two checks above before you allow it.

### Updates

Gunwale looks for a new version a few seconds after it opens, on the channel you chose in `Settings → About`, and installs it: right away if you have not started to use the window, after a notice of 5 seconds if you have, or at the next start. It never closes a page with text in a form, a sign-in window, a download or a private window. Turn off *Download and install by itself* to decide yourself: then it looks at most once a day and **Update and restart** does the work. Turn off *Automatic updates* and it never looks on its own: **Check now** in the same place still does. Either way it downloads the right file for your system, checks it against `SHA256SUMS.txt`, swaps it and opens your tabs again. If the new version doesn't start, the previous one comes back. Your profile folder is never touched.

## Security scans

Each link below is the [VirusTotal](https://www.virustotal.com) analysis of one file of the `1.0-b9` release, checked on 2027-01-01; the count is how many engines flagged it. Twelve of the sixteen files have no detections, including every Windows and macOS file. The four loose Linux files, the single binary and the AppImage on both architectures, have one detection each, always from the same engine (Microsoft, `Trojan:Script/Wacatac`), the heuristic false positive unsigned programs often get; the same contents packed in the `.deb` and `.tar.gz` files have none. The files on GitHub have no commercial code signature; the copy in the [Microsoft Store](#microsoft-store-windows) is signed by Microsoft. See [Check your download](#check-your-download).

| File | Detections | Report |
|------|-----------:|--------|
| `gunwale-v1.0.0-beta.9-windows-x64-setup.exe` | 0/70 | [VirusTotal](https://www.virustotal.com/gui/file/a3fab89a8e678f8fcd7901b05c6a6057e891bd11995680c5f608a805f8028b1d/detection) |
| `gunwale-v1.0.0-beta.9-windows-x64-portable.zip` | 0/67 | [VirusTotal](https://www.virustotal.com/gui/file/79917fa470525c8b7e5276bd55174932298bec88806cc4ec92db81a74bdf26d1/detection) |
| `gunwale-v1.0.0-beta.9-windows-x64.exe` | 0/68 | [VirusTotal](https://www.virustotal.com/gui/file/8076231d375ff176b83c45faff5596458006b3922a31847d17f020ed8fe7aef9/detection) |
| `gunwale_1.0.0-beta.9_amd64.deb` | 0/62 | [VirusTotal](https://www.virustotal.com/gui/file/e0e756cebfc169e24a8e44b02234c0c6ec48f4f951f5cb5755c7216c7c454ad6/detection) |
| `Gunwale-v1.0.0-beta.9-linux-x86_64.AppImage` | 1/65 | [VirusTotal](https://www.virustotal.com/gui/file/8545cc98aa4e285530cd472bb2a5a393bbcbcb7ac27be4e4061093059b5d020c/detection) |
| `gunwale-v1.0.0-beta.9-linux-x86_64.tar.gz` | 0/62 | [VirusTotal](https://www.virustotal.com/gui/file/4a9415c0062910a600d9d88ea2e33090b82ca8aa79d18309512c5775c554a24d/detection) |
| `gunwale-v1.0.0-beta.9-linux-x86_64` | 1/64 | [VirusTotal](https://www.virustotal.com/gui/file/9b73197a18350df8dd7c7efb3cdd49b50d24adaaf8cade2907f21778c5aa40cd/detection) |
| `gunwale_1.0.0-beta.9_arm64.deb` | 0/62 | [VirusTotal](https://www.virustotal.com/gui/file/c9a4335f6c524bb44ea7662f4e4ac235dfecfbf39bf11ba140cbe100fee28bbe/detection) |
| `Gunwale-v1.0.0-beta.9-linux-aarch64.AppImage` | 1/65 | [VirusTotal](https://www.virustotal.com/gui/file/a33d09859188c7829d1d4d814d5fa3faa990d2cf3b379546dc0549618bd3ede3/detection) |
| `gunwale-v1.0.0-beta.9-linux-aarch64.tar.gz` | 0/63 | [VirusTotal](https://www.virustotal.com/gui/file/6e5e13a82b9859f4db98709e6c724178b57799bcd1959ebaea5afe785da782a1/detection) |
| `gunwale-v1.0.0-beta.9-linux-aarch64` | 1/65 | [VirusTotal](https://www.virustotal.com/gui/file/082175f10a3ed37900c93f3ec4b1dded7ade82154be30a2e0f0bbdb863d28dd8/detection) |
| `Gunwale-v1.0.0-beta.9-macos-arm64.dmg` | 0/62 | [VirusTotal](https://www.virustotal.com/gui/file/237f9a4901da53b3859b44d8200551b8c2b5b79ea192059add7ccc9912eaf775/detection) |
| `Gunwale-v1.0.0-beta.9-macos-arm64.zip` | 0/66 | [VirusTotal](https://www.virustotal.com/gui/file/b9688001ce69a5a15740da6456b35b2cd59f4bbac4fcc01e1f40ba238fe2b52f/detection) |
| `Gunwale-v1.0.0-beta.9-macos-x86_64.dmg` | 0/62 | [VirusTotal](https://www.virustotal.com/gui/file/c8df3ed95436ad4860642035fe6100f0ce854d9c55cf06c99825de9858edca38/detection) |
| `Gunwale-v1.0.0-beta.9-macos-x86_64.zip` | 0/67 | [VirusTotal](https://www.virustotal.com/gui/file/1166d43fa581e2cccc40744cff230b7d044d99cb9a10b6c1147ea00e613515b5/detection) |
| `SHA256SUMS.txt` | 0/61 | [VirusTotal](https://www.virustotal.com/gui/file/0e6e2b2dd9b3ed5db94564c4d7c76b66433614c753850400e8f587eb00a882c0/detection) |

## Screenshots

| Onboarding (`gunwale://welcome`) | Settings (`gunwale://settings`) |
| :---: | :---: |
| ![Welcome Onboarding](docs/screenshots/welcome.png) | ![Settings](docs/screenshots/settings.png) |

| Statistics (`gunwale://stats`) | About (`gunwale://about`) |
| :---: | :---: |
| ![Statistics](docs/screenshots/stats.png) | ![About Gunwale](docs/screenshots/about.png) |

| Vertical Sidebar | Tab Groups |
| :---: | :---: |
| ![Vertical Sidebar](docs/screenshots/sidebar.png) | ![Tab Groups](docs/screenshots/tab-groups.png) |

| Shield Popover | Native Error Page (Ad-Redirect Recovery) |
| :---: | :---: |
| ![Shield Popover](docs/screenshots/shield-popover.png) | ![Native Error Page](docs/screenshots/error-adblock.png) |

| Tab Context Menu | Web Context Menu |
| :---: | :---: |
| ![Tab Context Menu](docs/screenshots/context-menu-tab.png) | ![Web Context Menu](docs/screenshots/context-menu-web.png) |

| Login Popup | In-App Uninstall Modal |
| :---: | :---: |
| ![Login Popup](docs/screenshots/login-popup.png) | ![Uninstall Modal](docs/screenshots/uninstall-modal.png) |

| Native Downloads Popover | Open Error Page & Diagnostics (`gunwale://error`) |
| :---: | :---: |
| ![Downloads Popover](docs/screenshots/downloads-popover.png) | ![Open Error Page](docs/screenshots/error-dns.png) |

| Settings Live New Tab Preview | Toolbar Context Menu |
| :---: | :---: |
| ![Settings Live New Tab Preview](docs/screenshots/settings-newtab-preview.png) | ![Toolbar Context Menu](docs/screenshots/toolbar-context-menu.png) |

| Clean Light (`pt-BR`) | Stats Reset Modal |
| :---: | :---: |
| ![Clean Light pt-BR](docs/screenshots/clean-light-ptbr.png) | ![Stats Reset Modal](docs/screenshots/stats-reset-modal.png) |

## Benchmarks (Windows)

### `1.0-b8` against `1.0-b7.1`

Laptop with an i7-11800H and 16 GB, Windows 11 build 26300, WebView2 `159.0.4402.78`, release builds measured in turns with a clean profile, medians of 3 rounds and 5 for the start (2026-12-27). The tabs are light pages of a server on the same computer, one site each. Two kinds of memory, for the whole process tree:

- **RAM** is the private working set: what the browser holds in RAM and shares with nobody. The Task Manager of Windows shows this one.
- **Private bytes** also count what Windows may have moved to the disk.

| State | RAM, `1.0-b7.1` | RAM, `1.0-b8` | Change | Private bytes, `1.0-b7.1` → `1.0-b8` |
|---|---:|---:|---:|---:|
| **New Tab, at rest (30 s after opening)** | `95.5 MB` | **`23.2 MB`** | `−76%` | `155 → 156 MB` |
| **New Tab, minimized for 45 s** | `92.6 MB` | **`21.3 MB`** | `−77%` | `151 → 153 MB` |
| **10 tabs** | `234 MB` | **`83 MB`** | `−65%` | `549 → 567 MB` |
| **10 tabs, minimized for 45 s** | `265 MB` | **`120 MB`** | `−55%` | `537 → 555 MB` |
| **10 tabs, 25 s after *Sleep now*** | `138 MB` | **`16 MB`** | `−89%` | `216 → 225 MB` |
| **30 tabs** | `740 MB` | **`423 MB`** | `−43%` | `1,318 → 1,346 MB` |
| **30 tabs, minimized for 45 s** | `527 MB` | **`208 MB`** | `−61%` | `1,304 → 1,329 MB` |
| **30 tabs, 25 s after *Sleep now*** | `183 MB` | **`30 MB`** | `−84%` | `253 → 262 MB` |
| **50 tabs** | `1,197 MB` | **`727 MB`** | `−39%` | `2,103 → 2,145 MB` |
| **50 tabs, minimized for 45 s** | `739 MB` | **`277 MB`** | `−63%` | `2,088 → 2,125 MB` |
| **50 tabs, 25 s after *Sleep now*** | `230 MB` | **`22 MB`** | `−91%` | `301 → 299 MB` |
| **10 real websites** | `384 MB` | **`136 MB`** | `−65%` | `903 → 931 MB` |
| **10 real websites, minimized for 45 s** | `348 MB` | **`71 MB`** | `−80%` | `887 → 902 MB` |
| **10 real websites, 25 s after *Sleep now*** | `256 MB` | **`28 MB`** | `−89%` | `328 → 339 MB` |

**These are numbers of a browser at rest.** 20 s after the last use, Gunwale gives back to Windows what it, the shared processes of the engine and the top bar hold in RAM and don't need at that moment. The websites' own processes are left alone, and nothing is given back while a page loads or plays. What is needed again comes back with use, so the private bytes stay the same or grow by up to 5%: `1.0-b8` does more than `1.0-b7.1`, and doesn't ask Windows for less.

How long it lasts, with both versions open at the same time (medians of 2 rounds):

| State | RAM, `1.0-b7.1` | RAM, `1.0-b8` |
|---|---:|---:|
| New Tab, after 30 s | `96 MB` | `22 MB` |
| New Tab, after 5 minutes at rest | `86 MB` | `32 MB` |
| Four real websites, 60 s after the last one | `263 MB` | `142 MB` |
| Four real websites, after 5 minutes at rest (both rounds: Windows takes memory back by itself too) | `283`, `119 MB` | `158`, `122 MB` |
| **While you go through the four again and scroll** | `557 MB` | **`390 MB`** |
| 60 s after that | `224 MB` | `93 MB` |

**Putting tabs to sleep** frees memory of both kinds: with 50 light tabs open, *Sleep now* takes the private bytes of `1.0-b8` from `2,145` to `299 MB` (`−86%`).

**Start:** the window shows after `83 ms` (`82` in `1.0-b7.1`) and the New Tab page is drawn after `959 ms` (`1,051`). The rounds overlap, so that is no clear difference. A sleeping tab loads again in `366 ms` (`358`). The processor stays below 1% of one core with a New Tab at rest, and the graphics card at 0%. The pictures of the New Tab page are opt-in: a gradient or a pattern costs 2 to 3 MB, a photo about 29 MB.

**Processes with no tab open:** seven on Windows, Gunwale and six of WebView2: its main process, the one that reports crashes, graphics, network, storage, and one page, which draws the top bar and the New Tab page. A program with nothing but one empty WebView2 window has the same six (WebView2 `159`, in Wine). Panels, the sidebar and the card of a tab are in the process of the top bar, and what is turned off has none. The first page that plays a sound adds one for sound, which the engine keeps until it ends. The build counts and measures them on a machine of GitHub each time (`benchmarks/idle.ps1`; Windows Server without a graphics card, debug build, clean profile). For all seven, 8 s after the start (one round): `66 MB` of RAM and `103 MB` of private bytes. The working sets of the same processes add up to `326 MB`, because each one counts the parts of the engine that they share: a program that shows several hundred MB for an empty Gunwale does that sum.

**Disk at rest** (2026-12-27, samples of 30 s, the Time Machine on): the whole process tree reads and writes less than 0.01 MB/s each with the New Tab page, and 0.02 at most with five real websites open (two runs); minimized, less than 0.004. Loading those five sites took 1.0 to 1.2 MB/s read and 1.3 to 1.5 written. A site can still save files of its own: the first visit to YouTube in a profile stores 47 MB for offline use, in Edge too.

### Four real websites, in four browsers

Same laptop (2026-12-27). Four tabs: a search on YouTube, BBC News, a long article on Wikipedia and a project on GitHub, opened 8 s apart and read 60 s after the last one. Clean profiles that had been opened once, a window of 1280 × 820, medians of 3 rounds. Each has the settings it comes with, but for one: *Sleep sooner when memory runs low* was off in Gunwale, so that all four tabs stayed awake. The two versions of Gunwale were measured in turns; Chrome and Edge earlier on the same day, with the same script.

| What is counted | `1.0-b8` | `1.0-b7.1` | Chrome 159 | Edge 159 |
|---|---:|---:|---:|---:|
| **RAM that only this browser holds** (private working set) | **`156 MB`** | `288 MB` | `955 MB` | `1,661 MB` |
| The same, and what Windows may have moved to the disk (private bytes) | `723 MB` | `688 MB` | `1,254 MB` | `2,017 MB` |
| The RAM of each process added up, so that shared parts count many times | `297 MB` | `793 MB` | `2,317 MB` | `3,300 MB` |
| Processes | `12` | `12` | `30` | `33` |
| RAM with only a New Tab, just opened | `104 MB` | `102 MB` | `169 MB` | `401 MB` |

All three sums are true, and the Task Manager of Windows shows the first one. That is how one program can say 150 MB and another 700 for the same four tabs: compare only numbers of the same kind. By private bytes, Gunwale takes 42% less than Chrome and 64% less than Edge.

Gunwale comes with its ad blocker on, and the other two come without one. The difference isn't from there: in an earlier build of `1.0-b8`, the blocker on or off changed the RAM by 5 MB.

**A longer session** (one run of that earlier build, from before it gave memory back at rest): about 60 more pages in those four tabs took 22 minutes, and the browser held between `411` and `705 MB`. The highest number came while a YouTube video went on playing in another tab. While you browse and watch, expect numbers of that kind and not those at rest.

**Several tabs of one site** (also that earlier build): four tabs of YouTube held `395 MB`, and four of GitHub `276 MB`. With *Share memory between tabs of the same site* on it was `599` and `316 MB`, because a tab in the same process as the one you see can't rest. The private bytes go the other way, from `1,113` to `874 MB` and from `676` to `525`. So that option stays off until you turn it on.

**To use less,** open `Settings → Performance & memory`: a shorter time in *Sleep after*, or a limit in *Most tabs awake at once*. A tab that plays a video or music always stays awake.

### `1.0-b5` against `1.0-b4`

Same laptop, WebView2 `159.0.4402.78`, both builds measured in turns with a clean profile, medians. Times go from the input to the picture on the screen; for downloads, from the first request to the first byte on the disk.

| What you wait for | `1.0-b4` | `1.0-b5` |
|---|---:|---:|
| **Downloads popover, first time** | `287 ms` | **`84 ms`** |
| **First suggestions of the address bar** | `90 ms` | **`25 ms`** |
| **Page to page (dark)** | `102 ms` | **`57 ms`** |
| **New Tab** | `93 ms` | **`64 ms`** |
| **Closing a tab** | `60 ms` | **`42 ms`** |
| **First byte of a 1 GB download** | `2,224 ms` | **`351 ms`** |
| **First byte of a 2 MB download** | `573 ms` | **`372 ms`** |

Eight rounds each, five for the downloads (local server). In 2 of 14 rounds `1.0-b5` had single waits of 0.5 to 1.2 s without a known cause; `1.0-b4` also reached about 1 s now and then.

With a clean profile and a New Tab, `1.0-b5` rests at about `93 MB` of private working set after 30 s, against `96 MB` for `1.0-b4` (median of 5; one of the five readings was 112 MB, without a known cause). With a full profile both stay near `143 MB`.

### `1.0-b2` finish pass

Same Windows laptop (i7-11800H, WebView2 `159.0.4402.72`), before and after builds measured in turns, medians. Memory is the private working set of the whole process tree. After the Windows run, a few fixes went in that change the binary by about 3 KB.

| Metric | Before | After | Change |
|---|---:|---:|---|
| **Release binary (Windows)** | `7.70 MB` | **`5.31 MB`** | `−31%` |
| **Release binary (Linux)** | `8.43 MB` | **`6.18 MB`** | `−27%` |
| **0 tabs, after 6 s / 30 s** | `116.5 / 109.5 MB` | **`109.2 / 98.4 MB`** | `−7 / −11 MB` |
| **5 tabs** | `239.7 MB` | **`237.4 MB`** | `−2 MB` |
| **10 tabs** | `355.1 MB` | **`354.0 MB`** | no real change |
| **10 tabs, 15 s after *Sleep now*** | `148.9 MB` | **`149.3 MB`** | no change |
| **30 s after opening and closing 50 tabs** | `127.7 MB` | **`117.9 MB`** | `−10 MB` |
| **Cold start (window / top bar)** | `230 / 1296 ms` | **`234 / 1284 ms`** | no real change |
| **Ad-block check, Linux (engine / blocker)** | `1.43 / 1.34 µs` | **`1.32 / 1.25 µs`** | `−8% / −7%` |

With pages open, almost all the memory belongs to WebView2 and the pages themselves, so the interface can only save so much. Raw data: [`unslop-opt-before.json`](benchmarks/results/unslop-opt-before.json), [`unslop-opt-after.json`](benchmarks/results/unslop-opt-after.json).

### Earlier `1.0-b2` build (`benchmarks/deep_bench.ps1`)

Measured on the same Windows host with clean isolated profiles, identical local pages (`benchmarks/pages/simple.html`, `heavy.html`, `tab1..5.html`), 5 cold-start runs after 1 warm-up (`top_bar_ms` = median), and `updates.autoCheck = false`. Memory values are summed across the full process tree (Rust browser + all WebView2 child processes). Idle CPU/GPU sampling windows were `21.88 s` (baseline) and `23.98 s` (`1.0-b2` final).

| Metric | Baseline (`deep-opt-before`) | **Earlier `1.0-b2` build (`deep-opt-v10b2-after`)** | Change |
|---|---:|---:|---|
| **Release binary** | `9.84 MB` | **`7.57 MB`** | `−2.27 MB` (`−23.1%`) |
| **Cold start — window / top bar** | `246 / 1515 ms` | **`272 / 1422 ms`** | `−93 ms` to painted bar |
| **Local nav — `simple.html` (DCL / load)** | `180.2 / 180.7 ms` | **`150.5 / 151.0 ms`** | `−29.7 ms` load (`−16.4%`) |
| **Local nav — `heavy.html` (DCL / load)** | `197.3 / 658.1 ms` | **`169.4 / 602.5 ms`** | `−55.6 ms` load |
| **0 tabs idle — Rust / Engine / Total Private WS (`7` procs)** | `4.10 / 83.49 / 87.59 MB` | **`4.30 / 102.45 / 106.75 MB`** | Engine floor dominates; 0 extra WebViews |
| **0 tabs idle — Working Set** | `342.43 MB` | **`362.01 MB`** | `+19.58 MB` (WebView2 baseline drift across runs) |
| **0 tabs idle — CPU / GPU** | `0.08%` (`0.03%` Rust) / `0%` GPU | **`0.09%` (`0.04%` Rust) / `0%` GPU** | `0 MB` dedicated VRAM |
| **5 active tabs — Private WS / WS (`12` procs)** | `239.90 / 559.18 MB` | **`237.14 / 540.82 MB`** | `−18.36 MB` WS; `0.14%` idle CPU, `0.05%` scroll CPU, `0%` GPU |
| **10 active tabs — Private WS / WS (`17` procs)** | `351.88 / 698.10 MB` | **`352.26 / 700.09 MB`** | Rust process `5.37 MB` |
| **10 tabs after *Sleep Now* — Private WS / WS (`8` procs)** | `192.79 / 488.79 MB` | **`179.88 / 468.27 MB`** | `−12.91 MB` Private WS (`−48.9%` vs 10 active) |
| **50-tab open/close churn — Rust Private WS** | `3.82 → 4.17 MB` (`+0.35 MB`) | **`4.16 → 4.41 MB` (`+0.25 MB`)** | `−28.6%` lower retention |
| **AdBlock microbench (`100,000` reqs, engine / blocker)**\* | `8.531 / 8.640 µs` | `3.971 / 3.707 µs`\* | `−53.5% / −57.1%` faster |

\*The AdBlock microbench was recorded in `deep-opt-after.json` (`7.19 MB` intermediate build) and was not re-run inside `deep-opt-v10b2-after.json`. Raw JSON files: [`deep-opt-before.json`](benchmarks/results/deep-opt-before.json), [`deep-opt-after.json`](benchmarks/results/deep-opt-after.json), and [`deep-opt-v10b2-after.json`](benchmarks/results/deep-opt-v10b2-after.json).

### Cross-browser RAM reference (Phase 2, `benchmarks/pages/simple.html`)

Measured on Windows `25H2` (build `26200.9711`, WebView2 Runtime `159.0.4402.72`) with clean isolated profiles and all tabs actively loaded (Memory Saver disabled):

| Browser | Version | 0 tabs Private WS | 5 tabs Private WS | 10 tabs Private WS | 10 tabs Total WS |
|---|---|---:|---:|---:|---:|
| **Gunwale** (then mBrowser) | `0.1.0` (WebView2 `159.0.4402.72`) | **89.4 MB** (`7` procs) | **148.7 MB** (`12` procs) | **202.1 MB** (`17` procs) | **725.8 MB** |
| **Google Chrome** | `159.0.8154.113` | 178.9 MB (`11` procs) | 246.3 MB (`15` procs) | 316.4 MB (`20` procs) | 1074.6 MB |
| **Microsoft Edge** | `159.0.4402.72` | 233.7 MB (`15` procs) | 305.4 MB (`19` procs) | 357.1 MB (`21` procs) | 1121.8 MB |
| **Mozilla Firefox** | `162.0.1` | 531.4 MB (`10` procs) | 586.4 MB (`13` procs) | 623.9 MB (`13` procs) | 1159.7 MB |

Raw JSON: [`benchmarks/results/browser-comparison-windows.json`](benchmarks/results/browser-comparison-windows.json). Because WebView2 updates and baseline overhead shift between releases, cross-browser figures are labeled by version and test date (`2026-12-20`) rather than mixed with `1.0-b2` runs.

## Benchmarks (Linux)

On a virtual machine of GitHub (Ubuntu, no graphics card, memory shared out between processes (PSS), 3 rounds in turns) `1.0-b8` takes about the same as `1.0-b7.1`: idle `157` and `158 MB`, 50 tabs `940` and `958 MB`, 50 tabs asleep `229` and `234 MB`.

Ubuntu 24.04 with WebKitGTK `2.52.6`, on a virtual machine **without a graphics card**. One run each, one browser at a time. Memory is the PSS of the browser and all the engine processes, so it can't be compared with the Windows tables, which use the private working set. The ten tabs are `benchmarks/pages/tab1..5.html`, each opened twice.

| Metric | `1.0-b2` | `1.0-b3` |
|---|---:|---:|
| **New Tab, idle** | `358 MB` | **`187 MB`** |
| **10 tabs** | `1,775 MB` | **`512 MB`** |
| **10 tabs, 15 s after *Sleep now*** | `629 MB` | **`220 MB`** |

`1.0-b2` had the processor do the graphics card's work in every tab, which cost about 100 MB each. With a graphics card nothing changed, and it has not been measured yet: expect more than the right column. Each tab has its own WebKit process, about 37 MB for a simple page here.

`1.0-b3` and `1.0-b4`, both measured again on one machine of the same kind with `benchmarks/bench.py` (idle: median of 3 runs; the rest: one run each):

| Metric | `1.0-b3` | `1.0-b4` |
|---|---:|---:|
| **New Tab, idle** | `210 MB` | **`163 MB`** |
| **5 tabs** | `376 MB` | **`336 MB`** |
| **5 tabs, 6 s after *Sleep now*** | `248 MB` | **`202 MB`** |
| **10 tabs** | `524 MB` | **`488 MB`** |
| **10 tabs, 15 s after *Sleep now*** | `248 MB` | **`209 MB`** |
| **Added by 48 page changes in one tab** | `186 MB` | **`18 MB`** |

Raw values: [`b3`](benchmarks/results/b3-linux-hwaccel-on.json), [`b4`](benchmarks/results/b4-linux-hwaccel-on.json) (idle and 5 tabs).

`1.0-b4` and `1.0-b5`, measured in turns on another virtual machine without a graphics card (median of 2 runs):

| Metric | `1.0-b4` | `1.0-b5` |
|---|---:|---:|
| **New Tab, idle** | `167 MB` | **`144 MB`** |
| **5 tabs** | `335 MB` | **`253 MB`** |
| **5 tabs, 6 s after *Sleep now*** | `207 MB` | **`171 MB`** |
| **Cold start until the New Tab page is drawn** | `840 ms` | **`327 ms`** |
| **Downloads popover, first time** | `71 ms` | **`55 ms`** |
| **First suggestions of the address bar** | `74 ms` | **`31 ms`** |

The memory comes from the graphics driver, which now loads only for pages that draw with it. With a graphics card nothing changes there. With a set of 165,015 ad-block rules, `1.0-b4` left out 25,207 and `1.0-b5` uses all of them.

## More features

- **Tabs & Memory Saver:** pin, drag-reorder, duplicate, mute audio, favicons, per-site zoom, reopen closed tab stack (25), background throttling (`MemoryUsageLevel::Low` + `TrySuspend` on Windows), configurable sleep thresholds (5 / 10 / 15 / 30 min, 1 hr, never), an optional limit of awake tabs, text typed in a page that keeps its tab awake, and one-click **Sleep Inactive Tabs Now**.
- **Frameless titlebar & navigation:** custom tabs and window controls (`− □ ×`) inside `gunwale://chrome` with native Windows Aero Snap / Snap Layouts / DWM shadow, unified per-tab back/forward history across internal and external pages, 80 ms-deduplicated mouse side buttons, and immediate focus restore on `Alt+Tab`.
- **Privacy Suite (`src/privacy.rs`):** **Standard**, **Strict**, and **Custom** profiles with per-site exceptions, Resist Fingerprinting (Canvas, Audio, hardware/system normalization, WebGL vendor masking), individual blocks for WebGL, WebGPU, Hardware/Sensor APIs, Hyperlink Auditing/Beacons, and Clipboard/Permissions, HTTPS-Only mode (`gunwale://https-warning`), URL tracking-parameter stripping, Strict Referrer, GPC (`Sec-GPC: 1`), DNT, and third-party cookie blocking.
- **Voice and video calls (WebRTC):** the default settings let them connect on Windows and macOS (tried with a real connection on Windows only), and sites don't learn the address of the computer in the local network. An option in `Settings → Privacy & security` also hides the public IP address: calls then go only through the relay of the service, and don't connect where it has none. *Strict* and private windows start with it on. On Linux, where the web engine still treats WebRTC as experimental, calls are blocked until the switch there is turned off.
- **Isolated Private Browsing (`src/private_mode.rs`):** ephemeral profile per private window (`Ctrl+Shift+N` or `--private`), zero writes to `storage.sqlite3`, `session.json`, or `config/`, hardened privacy defaults, automatic cleanup on close, and defensive orphan cleanup on startup.
- **Multi-profile Migration v3 (`src/migration.rs`):** auto-detects profiles from Chrome, Edge, Brave, Opera/GX, Vivaldi, Chromium, Arc (Windows), Firefox, LibreWolf, Waterfox, and Zen; scans preview counts; reads temporary read-only copies; preserves nested bookmark folders (`bookmark_folders`), history range (`days30`/`days90`/`all`), Top Sites, search engines (`Web Data`) and the open tabs (as a workspace, asleep until you open it) with one-click Undo (`import_batch_id`), plus Netscape HTML and JSON backup/restore.
- **Picture in picture (Windows):** a video goes to a small window on top of everything else from its menu, with `Alt+P`, or by itself when you leave a tab where it plays with sound, and comes back with the tab. An option does the same when the window is minimized.
- **Site Scripts & Styles (`src/userscripts.rs`):** per-domain Custom CSS and isolated JS rules with zero access to browser IPC or tokens and zero RAM cost when empty. It is not Tampermonkey: the `==UserScript==` header (`@match`, `@require`, `@grant`) and the `GM_*` functions are not read, so a script from a script site works only if it doesn't need them.
- **Extensions of Chrome and Edge (Windows, `src/extensions/`):** from both stores, a file or a folder. The signature of the package and the sum that the store names are checked, what it may do is shown in plain words first, and a newer version that wants more waits for your answer while the old one goes on. Without extensions the engine starts without them, as before.
- **Automatic and one-click updates (`src/updater.rs`, `src/update_install.rs`):** checks GitHub Releases at each start (at most once a day with automatic updates off) using `ETag`/`304`, on the Harbor (Stable) or Open Sea (Beta) channel. **Update and restart** downloads the file for your system, checks its SHA-256, swaps it with a way back and restores tabs, groups and drafts. It works with the Windows installer and portable versions, the Linux AppImage, `.deb` and single binary, and the macOS app. No daemon, no scheduled task.
- **Internal pages:** `gunwale://newtab`, `gunwale://welcome`, `gunwale://settings` (14 sections, 15 on Windows), `gunwale://passwords`, `gunwale://stats`, `gunwale://bookmarks`, `gunwale://history`, `gunwale://downloads`, `gunwale://timemachine`, `gunwale://about`, `gunwale://error`, and `gunwale://https-warning`.

## Common questions

**Google or YouTube says "This browser or app may not be secure".**
Up to `1.0-b7.1` that came in every private window and with the *Strict* privacy profile: they hide details of the computer, and Google refuses a browser that does. `1.0-b8` leaves Google's sign-in page out of that protection. With an older version, sign in from a normal window with the *Standard* profile. Google still decides by itself: its policy [doesn't allow its sign-in](https://developers.googleblog.com/en/upcoming-security-changes-to-googles-oauth-20-authorization-endpoint-in-embedded-webviews/) in programs with an embedded web engine, and in 2021 the team of WebView2, the engine that Gunwale uses on Windows, [wrote that it isn't supported there](https://github.com/MicrosoftEdge/WebView2Feedback/issues/1647). If an account is refused in a normal window too, use another browser for that account. Gunwale doesn't pretend to be another browser to get around it.

**Do Netflix and other protected films play?**

| System | Protected films |
|---|---|
| Windows | Yes since `1.0-b8`, with Widevine. Older versions stop with `D7701-1003`. Tried with a public protected film, not with an account of each service. |
| Linux | No. The WebKitGTK of the distributions comes without Widevine, and a program can't add it. |
| macOS | The engine has Apple's FairPlay and no Widevine: a service plays only if it supports Safari's way. Not tried yet. |

**An ad shows in a YouTube video.**
The ad blocker takes them out since `1.0-b8` (tried on Windows), whatever the size of its lists, while *Ads* is on in `Settings → Privacy & security`. YouTube changes how it sends them now and then. New lists don't help with that, a new version of Gunwale does: if you have the newest one and the ads stay, [tell us](https://github.com/Hansolox80/gunwale/issues) the address of the video.

**Can I install extensions, such as an ad blocker?**
On Windows, yes, since `1.0-b9`. Open the page of the extension in the Chrome Web Store or in Edge Add-ons and choose **Add to Gunwale** in the address bar, or take a `.crx`, a `.zip` or a folder in `Settings → Extensions`. You read what it may do before it is added, and again when a newer version wants more. The first one needs a restart of the browser, because the engine is started without extensions while there are none. They never run in private windows.

Their keyboard shortcuts, the number on their button, a side panel and a New Tab page work too; the last two stay off until you turn them on, and an open side panel keeps about 20 MB of RAM in use, plus what its page needs. The engine (WebView2) doesn't know everything that Chrome does: scripts that you add to an extension, as with Tampermonkey, never run. Tried so far: Dark Reader, uBlock Origin Lite, Bitwarden, SponsorBlock and Vimium. Each one takes memory of its own: `Settings → Extensions` says how much.

On Linux and macOS, no: WebKit doesn't run them. The ad blocker is built in everywhere, and `Settings → Site scripts & styles` runs small scripts and styles of your own.

**A download asks *Keep* or *Discard*.**
That happens only with *Warn about dangerous sites and downloads* on: Microsoft SmartScreen doesn't know the file. Keep it if you trust where it comes from.

**Another program says that Gunwale uses 700 MB with a few tabs. The page here says less.**
There are two reasons, and both happen. Programs count memory in different ways: the same four tabs are `302`, `706` or `807 MB`. And real use needs more than a fresh start: in our longest session those tabs held up to `705 MB` of RAM, while a YouTube video played in another tab. See [four real websites](#four-real-websites-in-four-browsers) for the numbers and for what to do about it.

## Build from source

### Requirements

| OS | Requirement |
|----|-------------|
| Windows | Windows 10 or 11 with the [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) (preinstalled on Windows 11). |
| Linux | WebKitGTK 4.1. Debian/Ubuntu: `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev`. Fedora: `sudo dnf install webkit2gtk4.1-devel gtk3-devel libsoup3-devel`. |
| macOS | macOS 12 or newer (`WKWebView` is built in). |

Requires [Rust](https://rustup.rs) 1.89 or newer.

```sh
git clone https://github.com/Hansolox80/gunwale.git
cd gunwale
cargo run                 # debug build (DevTools enabled)
cargo run --release       # optimized build
cargo run -- --private    # launch straight into a Private window
cargo run -- example.com  # open an address (in the running window, if there is one)
```

Set `RUST_LOG=debug` for verbose logs.

## Keyboard shortcuts

All global shortcuts work even while a website has focus, and can be changed in `Settings → Search & shortcuts`. These are the usual ones. On macOS, use <kbd>Cmd</kbd> instead of <kbd>Ctrl</kbd>.

| Shortcut | Action |
|----------|--------|
| <kbd>Ctrl</kbd>+<kbd>T</kbd> | New tab |
| <kbd>Ctrl</kbd>+<kbd>W</kbd> | Close tab |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> | Reopen closed tab |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>N</kbd> | New Private window |
| <kbd>Ctrl</kbd>+<kbd>L</kbd> / <kbd>F6</kbd> | Focus and select the address bar |
| <kbd>Ctrl</kbd>+<kbd>K</kbd> | Focus search box (on New Tab) |
| <kbd>Ctrl</kbd>+<kbd>R</kbd> / <kbd>F5</kbd> | Reload |
| <kbd>Ctrl</kbd>+<kbd>F</kbd> / <kbd>F3</kbd> | Find in page |
| <kbd>Ctrl</kbd>+<kbd>+</kbd> / <kbd>Ctrl</kbd>+<kbd>-</kbd> / <kbd>Ctrl</kbd>+<kbd>0</kbd> | Zoom in / out / reset |
| <kbd>Ctrl</kbd>+<kbd>D</kbd> | Bookmark current page |
| <kbd>Ctrl</kbd>+<kbd>H</kbd> | Open History (<kbd>Cmd</kbd>+<kbd>Y</kbd> on macOS) |
| <kbd>Ctrl</kbd>+<kbd>J</kbd> | Open Downloads (<kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>J</kbd> on macOS) |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>O</kbd> | Open Bookmarks |
| <kbd>Ctrl</kbd>+<kbd>P</kbd> | Print |
| <kbd>Ctrl</kbd>+<kbd>Tab</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Tab</kbd> | Next / previous tab (also <kbd>Ctrl</kbd>+<kbd>PgDn</kbd> / <kbd>PgUp</kbd>) |
| <kbd>Ctrl</kbd>+<kbd>1</kbd> to <kbd>8</kbd> | Go to tab 1 to 8 |
| <kbd>Ctrl</kbd>+<kbd>9</kbd> | Go to the last tab |
| <kbd>Alt</kbd>+<kbd>←</kbd> / <kbd>Alt</kbd>+<kbd>→</kbd> | Back / forward (<kbd>Cmd</kbd>+<kbd>[</kbd> / <kbd>]</kbd> on macOS) |
| <kbd>Ctrl</kbd>+<kbd>B</kbd> | Show or hide the vertical sidebar |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> | Show or hide the bookmarks bar |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>A</kbd> | Open Tab Search (open & recently closed tabs) |
| <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>S</kbd> | Toggle Split View |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> | Open Settings |
| <kbd>Alt</kbd>+<kbd>P</kbd> | Show the video of the page in a small window, or bring it back (Windows) |
| <kbd>F11</kbd> | Full screen on and off (<kbd>Esc</kbd> ends it too) |
| <kbd>Esc</kbd> | Close open popover, menu, or find bar |

## Where your data lives

| What | File | Linux |
|------|------|-------|
| Preferences | `config.json` | `~/.config/gunwale/config.json` |
| Last session | `session.json` | `~/.config/gunwale/session.json` |
| Workspaces (created with the first one) | `workspaces.json` | `~/.config/gunwale/workspaces.json` |
| Profiles: their names (created with the first one) | `profiles.json` | `~/.config/gunwale/profiles.json` |
| Everything of another profile, in the same files as here | `profiles/<id>/` | `~/.local/share/gunwale/profiles/<id>/` |
| Installed sites (created with the first one) | `apps.json` | `~/.config/gunwale/apps.json` |
| Site scripts & styles (created only if used) | `userscripts.json` | `~/.config/gunwale/userscripts.json` |
| History, bookmarks, folders, downloads, zoom, favicons, local stats | `storage.sqlite3` | `~/.local/share/gunwale/storage.sqlite3` |
| Time Machine: saved pages and sessions (created with the first one) | `timemachine.sqlite3` | `~/.local/share/gunwale/timemachine.sqlite3` |
| Encrypted vault (created only when used) | `vault` table / key | OS DPAPI (Windows), system keyring (Linux), or `0600` key file (macOS, Linux without a keyring) |
| Web profile (cookies, cache) | engine data folder | `~/.local/share/gunwale/web-data` |

- **Windows, from the Microsoft Store:** `%LOCALAPPDATA%\Packages\AbstraktAgencia.Gunwale_…\LocalState\`, removed with the app
- **Windows:** `%APPDATA%\Gunwale Project\Gunwale\config\` and `%LOCALAPPDATA%\Gunwale Project\Gunwale\data\`
- **macOS:** `~/Library/Application Support/dev.gunwale.Gunwale/`

All JSON files are written atomically (temp file, sync, rename) and tolerate UTF-8 BOMs. On Linux and macOS only your user can open the profile folders (`0700`), and databases, settings, session and cookies are `0600`; profiles from older versions are corrected at start.

Private windows use a temporary folder and never touch the files above. It is deleted when the window closes and when the system ends the program (sign-out, `SIGTERM`). If the program is killed, the next start deletes it.

## Security model

- Privileged commands (tabs, navigation, privacy, downloader, migration, vault, stats, uninstaller, updater, private windows) are accepted only from the top bar, the shared overlay, or internal pages with narrow per-page capability grants (`src/ipc.rs`).
- Every IPC sender identity is assigned by Rust at view creation time — never claimed by the page.
- Websites and userscripts can never invoke privileged IPC commands; websites may only say that Escape was pressed (and send token-verified login events) through a closure-scoped per-tab secret token.
- Internal pages are served with a strict CSP (`script-src 'self'`, `frame-ancestors 'none'`).

## Project layout

```text
assets/icons/          Pure-vector ship mark, Quick Link SVGs, and OS app icons (embedded via build.rs)
packaging/             Windows NSIS (/REMOVE_DATA=1|0) & portable zip, Linux .desktop/.deb/AppImage, macOS .app/.dmg
.github/workflows/     ci.yml (check/clippy/test/locale parity on Windows and Linux), macos.yml (the same checks on macOS, and a test that opens the packaged app), release.yml, store.yml (Microsoft Store package) and audit.yml (known vulnerabilities)
src/
  main.rs              Entry point, orphan cleanup, multi-window tao event loop
  branding.rs          Single source of truth for product name, scheme, codename, and repo URLs
  app/                 State, command dispatch, overlay panels, internal pages, render snapshots
  config.rs            config.json (18 themes + custom, toolbar buttons, NTP prefs) & session.json
  customization.rs     The whole customization as one JSON file, and back
  keys.rs              Keyboard shortcuts: commands, usual keys and the person's changes
  autocomplete.rs      Which address completes what is typed in the address bar
  downloader.rs        Multi-part HTTP Range engine (work-stealing, redirects, same-origin cookies)
  adblock.rs           Request matcher, list tiers (compact/balanced/full), snapshots, cosmetic CSS, ad-redirect extractor
  filter_lists.rs      Where the public lists come from: each one checked, kept and asked for again by itself
  video_ads.rs         Takes the ads out of YouTube videos
  privacy.rs           Privacy profiles, tracking-parameter stripper, HTTPS-Only, conditional JS shields
  private_mode.rs      Ephemeral Private Browsing profiles & startup orphan cleanup
  timemachine/         Time Machine: reads a page once, writes it again without scripts, keeps and compares it
  drawer.rs            The narrow sidebar that opens over the page: when, how far, how fast
  ship_icon.rs         The 20 styles of the icon, for the browser, its windows and shortcuts
  import_preview.rs    What an imported customization changes, before it is accepted
  stats.rs             100% local SQLite statistics engine (no Private Mode tracking)
  vault.rs             Lazy AES-256-GCM local encrypted vault & CSV import/export
  autofill.rs          Origin-strict autofill & login/signup detector
  energy.rs            Battery/AC-aware Energy Saver policy
  preload.rs           Opt-in preconnect / single-slot prefetch (off by default)
  startup.rs           OS autostart & startup URL sanitization
  uninstaller.rs       In-app uninstaller (Keep data vs. Delete all data)
  migration.rs         Multi-profile Chromium/Gecko importer, folders, Netscape/JSON, Undo
  updater.rs           ETag/304 GitHub Releases checker
  release_notes.rs     Release text -> short summary and highlights for the update card
  update_install.rs    Installs an update: download, SHA-256, swap with rollback, restart
  owner_only.rs        Profile folders and files only the user can open (0700 / 0600)
  loads.rs             Which page load of a tab is current (failures of replaced loads are dropped)
  userscripts.rs       Per-domain Custom CSS & isolated JS rules
  extensions/          Extensions on Windows: packages, what they may do, the list and its steps
  storage.rs           SQLite WAL (schema v6, cache_size=-256, mmap_size=0)
  tabs.rs, memory.rs, navigation.rs, webview.rs, protocol.rs, ipc.rs, i18n.rs
  favicons.rs, downloads.rs, zoom.rs, page_scripts.rs, wallpaper.rs, pictures.rs
  platform/            Windows (WebView2/DWM), Linux (WebKitGTK), macOS (WKWebView)
ui/
  locales/             en, pt-BR, fr, ru, tr & hi (2,095 keys, exact parity tested)
  shared/              tokens.css, motion.css, common.js, newtab.js
  chrome/              Frameless top bar, vertical sidebar, Tab Groups, Split View, clean NTP
  overlay/             Shared overlay: popovers, 368px Downloads popover, native context menus, login popups
  pages/               settings, stats, error (error.css), passwords, welcome, about, bookmarks, history, downloads, timemachine, https_warning, notfound
```

See [`CLAUDE.md`](CLAUDE.md) and [`design.md`](design.md) for architecture and visual conventions.

## Development

```sh
cargo check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Known limitations

- **Beta status (`1.0-b9`):** Gunwale is actively polished on the **Open Sea** channel; installers have no commercial signature yet, so Windows SmartScreen or macOS Gatekeeper may show a warning (see [First run](#first-run)).
- **macOS & Linux verification:** macOS (`WKContentRuleListStore`) and Linux (`UserContentFilterStore`, `HardwareAccelerationPolicy::OnDemand`) builds pass cross-target `cargo clippy --all-targets -- -D warnings`, but interactive benchmarks and cold-start timings still need verification on physical macOS and Linux hardware (Linux was only measured on a virtual machine without a graphics card).
- **WebView2 baseline floor:** on modern Windows, WebView2's multi-process baseline (about `95 MB` of RAM with a New Tab while it is used, and about `155 MB` of private bytes at any time) dominates the total even while the Rust browser process stays at about `7 MB` idle (`8 MB` with 10 active tabs).
- **Passkeys and security keys:** not on macOS and Linux. Apple allows them only to browsers that it has approved, on request of an organization with a paid developer account, and WebKitGTK shows none to a page. Websites are told so, and can offer their other ways to sign in.
- **Plain `window.open(url)`:** opens in a new tab and drops `window.opener`; sized sign-in popups keep `window.opener`.

## Versioning & roadmap

Gunwale uses **Harbor** (Stable / *Latest*), **Open Sea** (Beta & RC / *Pre-release*), and future **Storm** (Nightly) channels with nautical codenames backed by SemVer 2.0.0. See [`VERSIONING.md`](VERSIONING.md).

- **Current — `1.0-b9` (Keel, `1.0.0-beta.9`, Open Sea):** extensions of Chrome and Edge on Windows, a main menu, dark colors on websites, Turkish and Hindi, profiles, tabs that move between windows, files opened by what they are, the Microsoft Store, and from `1.0-b8` the Time Machine (off until you turn it on), editable shortcuts, search keywords, 18 themes, New Tab layouts and one file for the whole customization, links behind the page, no administrator rights on Windows, less RAM at rest, full screen that fills the screen, workspaces, sites installed as apps (first phase, Windows), Linux files for ARM64, French and Russian, search in Settings, page videos in screen recordings and optional SmartScreen on Windows, automatic updates that can be turned off, addresses completed as you type, every ad-block rule on Linux, build attestations, frameless chrome, multi-part Rust downloader & native Downloads popover, open-canvas `gunwale://error` with on-demand diagnostics, local `gunwale://stats`, native context menus with toolbar hide/restore, public AdBlock list tiers, live 2-column New Tab Mini-Preview, encrypted local vault & smart login popup, in-app uninstaller, Migration v3 with Undo, Custom Theme Studio, Vertical Sidebar, Tab Groups, Split View, and `en` / `pt-BR` / `fr` / `ru` / `tr` / `hi`.
- **Next:** extensions on Linux and macOS, Spanish and more community languages, Firefox-style containers, a browser-only proxy with a quick toggle, community add-ons only once signing, review and revoking are in place, and clearer error messages when installing and opening.

## Contributing

Issues and pull requests are welcome. Before opening a PR, run `cargo clippy --all-targets -- -D warnings` and `cargo test`, keep every file of `ui/locales/` in exact key parity with `en.json`, follow [`design.md`](design.md), and keep idle CPU/RAM near zero.

### Contributors

- [@itsvoltre](https://github.com/itsvoltre): proposed and first wrote several of the changes in 1.0-b7, in [#5](https://github.com/Hansolox80/gunwale/pull/5) and [#6](https://github.com/Hansolox80/gunwale/pull/6): SmartScreen and the mark of the Internet on downloads, videos in screen recordings, search in Settings, French, and the fix for the black maximized window. Also the first version of the links in the background and their address in a corner, in 1.0-b8 ([#7](https://github.com/Hansolox80/gunwale/pull/7)).
- [@ItzKubass](https://github.com/ItzKubass): the pull requests [#55](https://github.com/Hansolox80/gunwale/pull/55) (View page source on Windows), [#63](https://github.com/Hansolox80/gunwale/pull/63) (the empty row in private New Tab pages) and [#66](https://github.com/Hansolox80/gunwale/pull/66) (playlists in background tabs), which 1.0-b9 corrects with code of its own.
- [@emreucar0402](https://github.com/emreucar0402): the Turkish translation ([#67](https://github.com/Hansolox80/gunwale/pull/67)), and first versions of extensions ([#34](https://github.com/Hansolox80/gunwale/pull/34)) and of tabs that move between windows ([#48](https://github.com/Hansolox80/gunwale/pull/48)).

## Support

Gunwale is free and open source, and it stays that way: no account, no telemetry, and no paid browser features. If it saved your machine from a heavy browser, you can support development on [Patreon](https://patreon.com/gunwale). Support covers development tools, the domain, and installer signing, and supporters get updates, an optional name on the supporters page, and printable 3D models of the Gunwale ship in the higher tiers.

## License

Released under the [MIT License](LICENSE). A few libraries and the public-suffix data are under the Mozilla Public License 2.0, and the driver interface of `linux_egl.c` comes from libglvnd: see [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md).
