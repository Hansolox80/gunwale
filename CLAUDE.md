# CLAUDE.md

Guidance for anyone (human or AI) working on this repository.

## What this is

A lightweight, open-source (MIT) desktop web browser written in Rust. The
provisional name is **mBrowser**, and it **will change**. Goals, in priority order:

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
  branding.rs      ONLY place with product name / scheme / IDs / GitHub repo
  app/             Browser: central state + command dispatch
    mod.rs         IPC, events, zero-idle-CPU timers, tab/webview lifecycle, HTTPS-Only, script replies
    overlay.rs     overlay panels (suggestions, find, bookmark, privacy shield, downloads)
    pages.rs       internal pages, storage replies, migration, userscripts, updater, double-confirmed clear
    render.rs      state snapshots sent to the top bar (tabs, NTP/Private NTP, update pill)
  config.rs        config.json + session.json (serde, 6 themes, defaults, atomic writes, BOM-tolerant)
  tabs.rs          tab model: order, pinning, activation, sleeping, closed stack, scroll
  memory.rs        Memory Saver decisions (which tabs sleep, when; audio never sleeps)
  navigation.rs    omnibox: URL vs search, normalisation, security indicator
  webview.rs       window (with native icon) + web views (wry): creation, layout, visibility, live locale
  protocol.rs      internal scheme: embedded assets, CSP, favicon route, https-warning, URL forms
  ipc.rs           typed messages (camelCase) + capability-based authorisation
  i18n.rs          locale loading (`en`, `pt-BR`), live locale metadata, key-parity tests, {app} placeholder
  adblock.rs       ContentFilter trait + `adblock` crate engine (EasyList-style rules)
  privacy.rs       lightweight privacy suite: presets, site exceptions, URL tracking stripper, HTTPS-Only, conditional JS shields
  private_mode.rs  ephemeral Private Browsing profiles, StoragePolicy guard, startup orphan cleanup
  migration.rs     multi-browser auto-detect (Chromium/Gecko), safe temp-copy SQLite reader, Netscape HTML & portable JSON
  updater.rs       lightweight GitHub Releases SemVer checker (ETag/304, 24h throttle, 15s deferred check, no daemon)
  userscripts.rs   lightweight per-site Custom CSS & isolated JS manager (zero RAM when empty, zero IPC access)
  storage.rs       SQLite WAL (lean PRAGMAs, v2 indexes, batch favicon/import, time-range clear)
  favicons.rs      async fetch, monogram fallback, LRU + disk TTL (14 days)
  downloads.rs     download model, "name (1).ext" naming, Content-Disposition parsing
  zoom.rs          per-domain zoom levels
  page_scripts.rs  on-demand scripts (find, scroll, block probe) + reply parsers
  platform/        ALL OS-specific code (Windows WebView2, Linux WebKitGTK, macOS WKWebView)
assets/icons/      minimalist dark app icons (.svg, .png, .ico embedded in .exe via build.rs)
packaging/         Windows NSIS + portable zip, Linux .desktop/.deb/AppImage, macOS .app/.dmg
.github/workflows/ ci.yml (cross-OS check/clippy/test/locale parity) + release.yml (tag builds)
ui/
  locales/         en.json + pt-BR.json (100% key parity)
  shared/          tokens.css (6 themes + private tokens), common.js (memoized appearance, live i18n), shortcuts.js
  chrome/          top bar: tabs + address bar + private badge + update pill + lazy New Tab / Private NTP
  overlay/         transparent child view for popovers (suggestions, find, bookmark, privacy shield, downloads)
  pages/           settings / about / notfound / https_warning / history / bookmarks / downloads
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

- **Zero-idle-CPU event loop & aggressive performance.** `Browser::tick()` returns `Option<Instant>`: when no background awake tabs, pending sleeps, idle overlays, dirty sessions, or scheduled checks exist, `main.rs` sleeps in `ControlFlow::Wait` (0 wakeups, 0.0% Rust CPU). SQLite uses `temp_store=FILE`, `cache_size=-512`, `mmap_size=0`, `PRAGMA shrink_memory`, v2 indexes (`downloads_state`, `favicons_fetched_at`), and batched favicon lookups (no N+1). Chrome/Overlay JS memoizes appearance updates, caches per-tab DOM refs, batches title-fade layout reads before writes, debounces omnibox suggestions, and patches Shield/Downloads popovers in place.
- **Background tab throttling.** Hidden non-audio tabs immediately drop to `MemoryUsageLevel::Low` + `ICoreWebView2_3::TrySuspend` on Windows (and `Resume()` instantaneously on focus).
- **Linux cold-start fix & macOS content blocking.** Linux defers `UserContentFilterStore` loading until the first web tab with adblock enabled, offloads `content_blocker_json` conversion to a disposable background thread, and uses `HardwareAccelerationPolicy::OnDemand`. macOS now wires native `WKContentRuleListStore` + `WKUserContentController` via `objc2-web-kit` (`CONTENT_BLOCKING = true`).
- **Lightweight Privacy Suite (`src/privacy.rs`).** Profiles (`Standard`, `Strict`, `Custom`), per-site exceptions in the Shield popover, URL tracking-parameter stripping, HTTPS-Only Mode with `mbrowser://https-warning` interstitial, native GPC/DNT/strict-Referer headers and permission guard (Windows/Linux), and dynamically compiled JS protection scripts (Canvas/Audio/Hardware/WebGL/WebGPU/WebRTC/Sensors/Beacons/Clipboard) injecting **zero bytes** when disabled.
- **Isolated Private Browsing (`src/private_mode.rs`).** `Ctrl+Shift+N`, toolbar button, or `--private` launches an in-process Private Window with an ephemeral `PrivateProfile` directory + `.with_incognito(true)`, `StorageHandle::disconnected()`, `StoragePolicy::Ephemeral` (zero writes to `storage.sqlite3` or `session.json`), hardened privacy defaults, async cleanup after `WebContext` drop, and startup orphan cleanup.
- **Migration, Double-Confirmed Deletion, Updater & Userscripts.** Multi-browser auto-detect (Chrome, Edge, Brave, Opera/GX, Vivaldi, Chromium, Firefox, LibreWolf, Waterfox, Zen) with safe temp-copy read-only SQLite reads; Netscape HTML & portable JSON import/export; 2-step confirmation modals for Clear Browsing Data (with time range), Delete All Bookmarks (`DELETE`), Reset Settings (`RESET`), and Factory Reset (`RESET`); ETag/`304` 24h-throttled GitHub Releases update checker (15s deferred, no daemon); zero-overhead per-site Custom CSS & isolated JS manager (`src/userscripts.rs`) with zero IPC access.
- **Themes, i18n, Icons, Packaging & CI.** 6 pure-CSS themes (`default-dark`, `oled-black`, `graphite`, `midnight`, `nord-dark`, `clean-light`) syncing native OS window chrome (DWM/GTK/NSAppearance); full `pt-BR` translation with live switching; minimalist dark icons in `assets/icons/` embedded via `build.rs` + `tao::window::Icon`; Windows NSIS/portable, Linux `.desktop`/`.deb`/AppImage, macOS `.app`/`.dmg` recipes in `packaging/`; CI & release workflows in `.github/workflows/`.
