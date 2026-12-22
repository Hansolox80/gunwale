# CLAUDE.md

Guidance for anyone (human or AI) working on this repository.

## What this is

A lightweight, open-source (MIT) desktop web browser written in Rust named **Gunwale** (current line: **1.0-b2 — Keel**, `1.0.0-beta.2`, **Open Sea** channel; see `VERSIONING.md`). Goals, in priority order:

1. **Low memory use.** Drastically less RAM than Chrome/Edge/Brave. Every change
   must keep memory low: no background preloading, no speculative work, no
   per-tab duplication of engine resources.
2. **A refined, minimalist dark UI.** Calm, precise, uncluttered (think Linear / Arc / Zen).
3. **Simple to use, easy to customise.**

## Non-negotiable stack

- Rust (edition 2024), `tao` for the window and event loop, `wry` for web views.
- The OS's own web engine: WebView2 (Windows), WebKitGTK `webkit2gtk-4.1` (Linux),
  WKWebView (macOS). Never bundle Chromium.
- UI = vanilla HTML + CSS + JS embedded with `include_str!`. **No** Electron,
  Node.js, React, bundlers, build steps, telemetry or remote code.
- `muda` for native menus (the tab context menu).

## Architecture

```
src/
  main.rs          entry point: logging, config, orphan cleanup, multi-window tao event loop -> Browser
  lib.rs           module list (everything is testable as a library)
  autofill.rs      autofill preferences, strict origin matching (no HTTPS->HTTP downgrade), smart login/signup form detector
  branding.rs      ONLY place with product name / scheme / IDs / GitHub repo
  app/             Browser: central state + command dispatch
    mod.rs         IPC, events, zero-idle-CPU timers, tab/webview/split lifecycle, HTTPS-Only, error recovery, login popups, stats recorder
    overlay.rs     shared overlay panels (suggestions, find, bookmark, privacy shield, downloads, tab search, hover card, native context menus, login save/autofill popups — zero extra WebView)
    pages.rs       internal pages (settings, welcome, passwords, stats, error, history, bookmarks, downloads, about), vault, migration, uninstaller, updater
    render.rs      state snapshots sent to the top bar (tabs, groups, split, sidebar, NTP/Private NTP, energy/update pills, password key indicator, window controls)
  config.rs        config.json + session.json (serde, 10 themes + custom, ColorMode, WebFonts, ToolbarButtons.stats, clean NTP default hide_customize_trigger=true, energy/preload/autofill/startup/downloads accel prefs)
  downloader.rs    multi-part parallel HTTP Range download engine (work-stealing, manual CDN redirects, same-origin cookie isolation, fixed 64 KB buffers, pause/resume/cancel, transparent fallback)
  energy.rs        Energy Saver policy (battery vs desktop detection, sleep cap, UI motion suppression)
  preload.rs       opt-in privacy-respecting preconnect / single-slot prefetch (off by default, blocked in Private/Energy/AdBlock)
  startup.rs       startup URL sanitization & cross-platform OS autostart (Win32 Run + StartupApproved check, `--autostart`, Linux .desktop, macOS LaunchAgent)
  stats.rs         100% local SQLite v4 statistics engine (debounced recorder, zero Private Mode tracking, live Rust RAM reader)
  tabs.rs          tab model: order, pinning, sleeping, closed stack, unified history, Tab Groups + drag-and-drop, MRU Ctrl+Tab, Split View, Tab Search
  uninstaller.rs   in-app uninstaller (NSIS `/REMOVE_DATA=1|0` or detached portable/Unix cleanup helper)
  vault.rs         lazy AES-256-GCM local encrypted vault (Win32 DPAPI / Unix 0600 key, SQLite, CSV import/export, zero-disk Private guard)
  memory.rs        Memory Saver decisions (which tabs sleep, when; audio never sleeps)
  navigation.rs    omnibox: URL vs search, normalisation, security indicator
  webview.rs       frameless window (native icon + hooks) + web views (wry): layout, sidebar insets, white web canvas, MoveFocus, DevTools, live locale
  protocol.rs      internal scheme: embedded minified assets, CSP, immutable vector SVG & Quick Link assets, favicon/wallpaper routes, error/stats/welcome/https-warning
  ipc.rs           typed messages (camelCase) + capability-based authorisation (incl. ErrorPageAction, Stats, TabGroupContextMenu, NewTabContextMenu, ToolbarContextMenu, ContextMenuAction, ToggleOpenWhenDone, RetryDownload, OpenDownloadsFolder, PauseAllDownloads, LoginEvent, PasswordPrompt, UninstallApp)
  i18n.rs          partitioned locale loading (`en`, `pt-BR`), live locale metadata, 100% key-parity tests (1,074 keys), {app} placeholder
  adblock.rs       ContentFilter trait + `adblock` engine (public list tiers compact/standard/full: Peter Lowe, EasyList, EasyPrivacy, uBlock Filters, EasyList Cookie, Fanboy Annoyances; same-site guard, MBAB/MBAC snapshots, cosmetic CSS, ad-redirect clean target extractor, ETag updater)
  privacy.rs       lightweight privacy suite: presets, site exceptions, URL tracking stripper, HTTPS-Only, conditional JS shields
  private_mode.rs  ephemeral Private Browsing profiles, StoragePolicy guard, startup orphan cleanup
  migration.rs     multi-profile Chromium/Gecko detector (incl. Arc), preview counts, folder tree, Top Sites, Web Data, Undo batches, Netscape/JSON
  updater.rs       lightweight GitHub Releases SemVer checker (ETag/304, 24h throttle, 15s deferred check, no daemon)
  userscripts.rs   lightweight per-site Custom CSS & isolated JS manager (zero RAM when empty, zero IPC access)
  storage.rs       SQLite WAL (lean PRAGMAs, schema v4 stats_daily/stats_domains/stats_counters + bookmark_folders + import_batches/Undo, time-range clear)
  favicons.rs      async fetch, monogram fallback, LRU + disk TTL (14 days)
  downloads.rs     download model, speed/ETA/segments state, "name (1).ext" naming, Content-Disposition parsing
  zoom.rs          per-domain zoom levels
  page_scripts.rs  on-demand scripts (find, scroll, block probe) + reply parsers
  platform/        ALL OS-specific code (Windows WebView2 native errors/downloads/context menus/F6, Linux WebKitGTK, macOS WKWebView)
assets/icons/      pure vector UI ship mark (`ship-mark.svg`), immutable Quick Link SVGs (`quicklinks/`), and OS app icons (`.ico`, `.png`)
packaging/         Windows NSIS (`/REMOVE_DATA=1|0`) + portable zip, Linux .desktop/.deb/AppImage, macOS .app/.dmg
.github/workflows/ ci.yml (cross-OS check/clippy/test/locale parity) + release.yml (tag builds)
ui/
  locales/         en.json + pt-BR.json (100% key parity)
  shared/          tokens.css (10 themes + custom + group colors + CSS mask `.ship-mark` + custom sliders/switches), motion.css (compositor-only GPU motion), common.js, shortcuts.js
  chrome/          frameless top bar, vertical sidebar (`Ctrl+B`), redesigned Tab Groups with drag-and-drop, Split View, window controls (`− □ ×`), clean NTP + hover-reveal drawer
  overlay/         shared child view for popovers (368px Downloads popover w/ caret, search, more menu & double-click open-when-done), native styled context menus (tabs/groups/web/NTP/toolbar), and top-right login save/autofill popups (0 extra WebViews)
  pages/           settings (11 sections + sticky 2-col Live NTP Mini-Preview + in-app uninstaller modal) / stats / error (open-canvas + error.css + diagnostics) / passwords / welcome / about / notfound / https_warning / history / bookmarks / downloads
```

### Window model

- One window. A **top-bar web view** (`scheme://chrome`) at `y = 0`, height from
  `Appearance::chrome_height()` (Standard / Compact x Comfortable / Compact).
  `ui/chrome/styles.css` uses the exact same heights; keep them in sync.
- One **web view per awake tab** at `y = chrome_height`, filling the rest. Only
  the active tab is visible. Bounds are recomputed on resize, DPI change,
  layout change and fullscreen (`Views::relayout`).
- All web views share **one `WebContext`** (one profile directory) so the
  engine reuses its network process, cache and cookies.
- Linux hosts child views in a `gtk::Fixed` (inside a `ScrolledWindow` with
  `External` policy so the window can still shrink). Windows/macOS use
  `build_as_child`. Never put `#[cfg(target_os)]` code outside `src/platform/`
  except trivial URL-form differences in `protocol.rs`.

### Memory Saver

- `tabs.rs` holds the state machine (`Active` / `Background` / `Sleeping`);
  `memory.rs` decides which background tabs exceeded the user's limit.
- Sleeping = the tab's `WebView` is dropped (`Views::destroy_tab_view`), which
  destroys the engine's view/process for it. Only URL + title stay.
- Clicking a sleeping tab recreates the view and reloads the saved URL.
- The timer is the event loop itself (`ControlFlow::WaitUntil`), every 30 s. No threads.
- Restored sessions start with every tab sleeping except the active one.

### Security model (critical)

- IPC messages carry a `Source` assigned **by Rust** when the view is created
  (top bar vs. tab id), never by the page.
- `ipc::Capability::of(source, url)` gives:
  `Chrome` (top bar only), `Settings`, `NewTab`, `About` (our internal pages
  in tabs), or `Web` (every website).
- `ipc::is_allowed` is the capability table. **Websites can only send
  keyboard shortcuts**, and only with the tab's secret token. The token lives
  inside the tab's initialization-script closure; that script captures the
  native message function at document start and ignores untrusted
  (synthetic) key events.
- Tabs can never load the top-bar page (navigation handler) and can never get
  `Chrome` capability. Internal pages are served with a strict CSP
  (`script-src 'self'`, `frame-ancestors 'none'`): **no inline scripts**.
- Replies to internal pages re-check the tab still shows that page.
- When adding a command: add it to `IpcMessage`, add it to the narrowest
  capability in `is_allowed`, add a test in `ipc.rs`.

## Conventions

- **Branding:** never write the product name or the scheme literally. Use
  `branding::*` in Rust, `{app}` in locale files and `MB.meta` in JS. Tests in
  `protocol.rs` and `i18n.rs` fail if the name leaks into UI files.
- **Language:** the UI supports `en` and `pt-BR` via `ui/locales/en.json` and
  `ui/locales/pt-BR.json` (100% key parity verified by `cargo test`), with live
  switching via `MB.setLocale()` without restarting. Never hard-code
  user-visible text in HTML/JS/Rust; add a key to all locales instead.
- **Tone:** clear, familiar browser terms (Hardware Acceleration, Memory Saver,
  Sleep Inactive Tabs, Ad & Tracker Blocker, Default Search Engine, Compact
  Mode, Clear Cache & Cookies). No engineering jargon in the UI (no allocator
  names, engine flags, "IPC", "heap", unexplained acronyms).
- **Design:** use the tokens in `ui/shared/tokens.css`. Transitions are short
  (`120ms ease`) and only on `opacity`, `background-color`, `border-color`
  (plus `transform` for the progress bar/switch knob). No `backdrop-filter`
  blur, no heavy shadows, no web fonts.
- **Errors:** `Result` + `tracing` logs. No `.unwrap()`/`.expect()` on runtime
  paths that can fail (I/O, IPC, engine calls). `expect` is acceptable only for
  embedded, compile-time-known data.
- **Persistence:** always through `config::save_json` (atomic). Unknown fields
  must deserialize (`#[serde(default)]`); repair values in `Config::sanitize`.
- **Keep logic pure.** Decision logic (tabs, memory, navigation, ipc, protocol,
  config) must not depend on `wry` types so it stays unit-testable.

## Commands

```sh
cargo run                       # debug build (devtools enabled)
cargo check
cargo clippy --all-targets      # must be warning-free
cargo test                      # must pass
RUST_LOG=debug cargo run        # verbose logs
```

Cross-checks from Linux (catch `cfg` mistakes):

```sh
rustup target add x86_64-pc-windows-msvc x86_64-apple-darwin
cargo clippy --all-targets --target x86_64-pc-windows-msvc
CC_x86_64_apple_darwin=clang CFLAGS_x86_64_apple_darwin=--target=x86_64-apple-darwin \
  cargo clippy --all-targets --target x86_64-apple-darwin
```

System dependencies: Windows needs the WebView2 Runtime (preinstalled on
Windows 11). Linux: `libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev`.

## Phase 2 notes

- **Lazy New Tab.** A New Tab has no content web view: the top bar draws it
  (`ui/chrome/ntp.js`) in an expanded full-window chrome view. A content view
  is only created on the first real navigation.
- **Overlay view.** Popovers live in one extra child web view (`ui/overlay`)
  with its own `Capability::Overlay`. On Linux web views cannot be raised
  (`platform::CAN_RAISE = false`), so the overlay is recreated when covered.
- **Ad blocker.** WebView2: `WebResourceRequested` + `adblock` engine.
  WebKitGTK: `UserContentFilterStore` (WebKit compiles the rules; blocked loads
  are NOT reported, so the per-tab counter comes from `BLOCK_PROBE` scanning
  page resources against the Rust matcher). macOS: not wired yet.
- **Downloads (WebKitGTK).** WebKit shows a blank page for non-displayable
  responses, so `platform::linux` answers `decide-policy` itself and calls
  `decision.download()`; the destination is set in `download-started` and
  re-set on `notify::destination` because WebKit overwrites it.
- **Popups.** `target=_blank` and plain `window.open(url)` become tabs (the
  opener is lost). `window.open` with size features opens an auxiliary window
  that keeps `window.opener`.
- **Storage schema** (`storage.rs`, SQLite, created with `IF NOT EXISTS`):
  `history(url UNIQUE, title, visit_count, last_visit)`, `bookmarks(url UNIQUE,
  title, added_at, position)`, `zoom(host, level)`, `favicons(origin, key, mime,
  data, fetched_at)`, `downloads(url, path, file_name, state, received, total,
  started_at, ...)`. All access is off the UI-critical path; never block the
  event loop on I/O.
- **Benchmarks.** `benchmarks/README.md` is the protocol: sum PSS of the browser
  plus every engine descendant; always report hardware acceleration on AND off;
  cold start measured from screen pixels. Cache model is configurable via
  `MB_CACHE_MODEL`; no measurable memory difference was found, default kept.
- **Cross-check trick.** Cross clippy needs a C compiler per target; a stub
  (`CC_<target>`/`AR_<target>`) is enough for `cargo clippy`.

## Phase 3 notes

- **Zero-idle-CPU event loop & aggressive performance.** `Browser::tick()` returns `Option<Instant>`: when no background awake tabs, pending sleeps, idle overlays, dirty sessions, or scheduled checks exist, `main.rs` sleeps in `ControlFlow::Wait` (0 wakeups, 0.0% Rust CPU). SQLite uses `temp_store=FILE`, `cache_size=-256`, `mmap_size=0`, `PRAGMA shrink_memory`, v4 schema (`stats_daily`, `stats_domains`, `stats_counters`), v2 indexes (`downloads_state`, `favicons_fetched_at`), and batched favicon lookups (no N+1). Chrome/Overlay JS memoizes appearance updates, caches per-tab DOM refs, batches title-fade layout reads before writes, debounces omnibox suggestions, and patches Shield/Downloads popovers in place.
- **Background tab throttling.** Hidden non-audio tabs immediately drop to `MemoryUsageLevel::Low` + `ICoreWebView2_3::TrySuspend` on Windows (and `Resume()` instantaneously on focus).
- **Linux cold-start fix & macOS content blocking.** Linux defers `UserContentFilterStore` loading until the first web tab with adblock enabled, offloads `content_blocker_json` conversion to a disposable background thread, and uses `HardwareAccelerationPolicy::OnDemand`. macOS now wires native `WKContentRuleListStore` + `WKUserContentController` via `objc2-web-kit` (`CONTENT_BLOCKING = true`).
- **Lightweight Privacy Suite (`src/privacy.rs`).** Profiles (`Standard`, `Strict`, `Custom`), per-site exceptions in the Shield popover, URL tracking-parameter stripping, HTTPS-Only Mode with `gunwale://https-warning` interstitial, native GPC/DNT/strict-Referer headers and permission guard (Windows/Linux), and dynamically compiled JS protection scripts (Canvas/Audio/Hardware/WebGL/WebGPU/WebRTC/Sensors/Beacons/Clipboard) injecting **zero bytes** when disabled.
- **Isolated Private Browsing (`src/private_mode.rs`).** `Ctrl+Shift+N`, toolbar button, or `--private` launches an in-process Private Window with an ephemeral `PrivateProfile` directory + `.with_incognito(true)`, `StorageHandle::disconnected()`, `StoragePolicy::Ephemeral` (zero writes to `storage.sqlite3` or `session.json`), hardened privacy defaults, async cleanup after `WebContext` drop, and startup orphan cleanup.
- **Migration, Double-Confirmed Deletion, Updater & Userscripts.** Multi-browser auto-detect (Chrome, Edge, Brave, Opera/GX, Vivaldi, Chromium, Firefox, LibreWolf, Waterfox, Zen) with safe temp-copy read-only SQLite reads; Netscape HTML & portable JSON import/export; 2-step confirmation modals for Clear Browsing Data (with time range), Delete All Bookmarks (`DELETE`), Reset Settings (`RESET`), and Factory Reset (`RESET`); ETag/`304` 24h-throttled GitHub Releases update checker (15s deferred, no daemon); zero-overhead per-site Custom CSS & isolated JS manager (`src/userscripts.rs`) with zero IPC access.
- **Themes, i18n, Icons, Packaging & CI.** 10 curated themes + Custom Theme Studio syncing native OS window chrome (DWM/GTK/NSAppearance); full `pt-BR` translation with live switching (1,074 keys, 100% parity); minimalist dark icons in `assets/icons/` embedded via `build.rs` + `tao::window::Icon`; Windows MUI2 NSIS (EN/PT-BR, CurrentUser/AllUsers, safe uninstaller) + portable zip, Linux `.desktop`/`.deb`/AppImage (MIME + hicolor icons), macOS `.app`/`.dmg` recipes in `packaging/`; CI & release workflows in `.github/workflows/`.

## v1.0.0-beta.2 notes

- **Frameless custom titlebar & window controls.** Tabs and `− □ ×` controls render inside `gunwale://chrome` (zero extra process). Windows uses native `WM_NCCALCSIZE`, `WM_NCHITTEST` (6–8 px resize borders + empty drag strip + exclusion zones), `WM_GETMINMAXINFO` (taskbar-aware maximize), `DwmExtendFrameIntoClientArea`, and `DWMWCP_ROUND` so Aero Snap and Snap Layouts keep working. Linux uses undecorated windowing with drag/resize hooks; macOS uses transparent titlebar + full-size content view with traffic-light left padding.
- **Focus restoration & mouse navigation.** `WM_ACTIVATE` / `WindowEvent::Focused(true)` immediately restores keyboard focus via `MoveFocus(PROGRAMMATIC)` (Windows) / `grab_focus` (GTK) / `makeFirstResponder` (macOS), paired with WebView2 `AcceleratorKeyPressed` (`SetHandled(true)`) so shortcuts work right after `Alt+Tab`. `tabs.rs` keeps a unified bounded (`100`) `back_stack`/`forward_stack` across lazy New Tab, internal pages, and external sites; `WM_XBUTTONDOWN`, `WM_APPCOMMAND`, `VK_BROWSER_BACK`/`FORWARD`, and Linux buttons 8/9 are 80 ms-deduplicated so mouse side buttons work everywhere without double-firing.
- **AdBlock v2 & white external canvas.** `adblock.rs` enforces strict `same_site` first-party guards (tracking `current_doc_url` on `NavigationStarting`), splits categorized rules (`filters/builtin.txt`, `filters/annoyances.txt`), persists `MBAB`/`MBAC` binary snapshots (lazy-loaded on first web tab), injects sanitized domain-only cosmetic CSS (capped at 200 selectors), and supports weekly `ETag`/`304` updates plus custom rules & allowed sites. `ViewKind::Web` uses `#FFFFFF` default background so sites without explicit `background-color` stay readable.
- **Deep customization & clean New Tab.** 10 curated palettes + Custom Theme Studio (WCAG contrast indicator, import/export/reset JSON), border intensity, `standard`/`compact`/`sidebarLeft`/`sidebarRight` (`Ctrl+B`, collapsible, resizable, zero extra WebView), tab style/width/close-button modes, omnibox style/align, bookmarks bar modes (`always`/`newTab`/`never`), modular toolbar toggles, UI font/scale/default zoom/motion, tab/startup behaviors, and a clean New Tab (Memory Saver pill removed) with a live customization drawer (solid, 4 ambient gradients, downscaled local wallpaper + dim, clock 12/24h, greeting, search toggle, links 4/6/8 + shape + drag-reorder, local notes in `notes.txt`).
- **Onboarding & Migration v3 (`storage.rs` schema v3).** First launch opens the 5-step `gunwale://welcome` wizard (`onboardingCompleted: false`). `storage.rs` v3 adds `bookmark_folders`, `import_batches`, `folder_id`, and `import_batch_id` (lossless v2→v3 migration) powering full folder hierarchies in `gunwale://bookmarks` and one-click Undo. `migration.rs` detects multi-profile Chromium (`Local State`/`Preferences`, including Arc on Windows) and Gecko (`profiles.ini`), scans preview counts, imports folders, filtered history (`days30`/`days90`/`all`), `Top Sites`, and `Web Data` search engines with `Skip`/`Merge`, progress updates, favicon pre-warming, and drag-and-drop Netscape HTML/JSON.
- **UI/UX Polish, Motion System, Updater Fix & Full Settings Expansion.** Added compositor-only `ui/shared/motion.css` (`transform`/`opacity`, `0%` GPU idle, auto-disabled under Reduced Motion & Energy Saver), unified sans-serif typography, precision custom sliders/switches, wallpaper vignette contrast, hover-reveal New Tab customize trigger + context menu + 332px drawer with Quick Presets; fixed GitHub Releases updater `404` on pre-release-only repos via `/releases?per_page=10` fallback + Stable/Beta channel selector + human error classification; added `energy.rs` (OS battery/AC detection), `preload.rs` (opt-in off-by-default preconnect / single-slot prefetch), `startup.rs` (OS autostart), `vault.rs` + `autofill.rs` (lazy AES-256-GCM local vault with DPAPI/0600 key & CSV import/export + `gunwale://passwords`), Tab Groups, MRU `Ctrl+Tab`, Split View (reusing existing WebViews), Tab Search (`Ctrl+Shift+A`), Tab Hover Card, 11-section Settings, and 100% `en`/`pt-BR` locale key parity.
- **Visual Precision & Deep Optimization Pass.** Upgraded Default Dark surfaces (`#0e1116` chrome, `#0b0e13` page + static `--bg-ambient-glow`, `#13171f` cards, `#1b2029` elevated), transparent white ship mark (`/assets/ship-mark.svg` via CSS mask `.ship-mark`, auto-inverted in light themes), preloaded default Quick Link SVGs (`/assets/ql/*.svg`) + zero-network cached favicon lookup for user shortcuts, inline SVG language flags in Welcome, pure-CSS mini-browser theme previews in Settings, interactive `Memory Saver` toggle + update check in About; partitioned `/i18n.js` by `InternalPage` (`OnceLock` cached, Chrome payload < 7 KB), lazy-mounted hidden New Tab DOM subtrees, added compile-time CSS/HTML/JSON minification in `build.rs`, zero-allocation `AdBlock` hot path (`http_host_slice` + stack `same_site` + fast-path first-party skip), periodic `shrink_to_fit` on per-tab collections, SQLite `cache_size=-256` + clean-shutdown WAL checkpoint/optimize, background orphan profile cleanup, and `opt-level = "s"` + `lto = "fat"` release builds.
- **`1.0-b2` Final UI & IPC Invariants.**
  - **Open-canvas native error page (`ui/pages/error.css`, `gunwale://error`):** no card box; `64px` vector icon, bold host subtitle, tips + expandable proxy/DNS panel, split `Retry` / `Run diagnostics` row, plain `11.5px` error code, and on-demand Rust network/DNS/TCP diagnostics (`DiagnosticsReady` / `runDiagnostics`).
  - **Native Downloads popover (`368px`, `src/app/overlay.rs`):** caret aligned via `--caret-right`, active toolbar button highlight, vector `.ship-mark.dl-logo` + 4 header icons, inline search/more menu, double-click `"Open when done"` toast + inline pill, IPC commands `ToggleOpenWhenDone`, `RetryDownload`, `OpenDownloadsFolder`, and `PauseAllDownloads` (`Capability::Overlay` and `Capability::Downloads`).
  - **Toolbar right-click hide/restore & `ToolbarButtons.stats`:** `ToolbarContextMenu` is `Capability::Chrome`-only (`button: Option<String>`, `x`, `y`); optional icons including `stats` can be toggled right from the toolbar or Settings.
  - **Clean default New Tab & 2-column Live Mini-Preview:** `NewTabPrefs::default()` sets `hide_customize_trigger: true`; `Settings → New Tab page` hosts the sticky `16:10` live preview (`.ntp-settings-grid` / `.ntp-preview-stage`).
  - **Keyboard shortcuts (`ui/shared/shortcuts.js`):** Split View is `Ctrl+Alt+S` (`Cmd+Alt+S` on macOS); `F6` and `Ctrl+L` focus the address bar; `Ctrl+K` focuses the New Tab search box.
