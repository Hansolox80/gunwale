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
  main.rs        entry point: logging, config, tao event loop -> Browser
  lib.rs         module list (everything is testable as a library)
  branding.rs    ONLY place with the product name / scheme / IDs
  app/           Browser: central state + command dispatch
    mod.rs       IPC, events, timers, tab/webview lifecycle, script replies
    overlay.rs   overlay panels (suggestions, find, bookmark, shield, downloads)
    pages.rs     data for internal pages (history, bookmarks, downloads, settings)
    render.rs    state snapshots sent to the top bar (tabs, NTP quick links)
  config.rs      config.json + session.json (serde, defaults, atomic writes)
  tabs.rs        tab model: order, pinning, activation, sleeping, closed stack, scroll
  memory.rs      Memory Saver decisions (which tabs sleep, when; audio never sleeps)
  navigation.rs  omnibox: URL vs search, normalisation, security indicator
  webview.rs     window + web views (wry): creation, layout, visibility
  protocol.rs    internal scheme: embedded assets, CSP, favicon route, URL forms
  ipc.rs         typed messages + capability-based authorisation
  i18n.rs        locale loading (ui/locales/*.json), {app} placeholder
  adblock.rs     ContentFilter trait + `adblock` crate engine (EasyList-style rules)
  storage.rs     SQLite (history, bookmarks, zoom, favicons, downloads)
  favicons.rs    async fetch, monogram fallback, LRU + disk TTL (14 days)
  downloads.rs   download model, "name (1).ext" naming, Content-Disposition parsing
  zoom.rs        per-domain zoom levels
  page_scripts.rs  injected scripts (find, scroll, block probe) + reply parsers
  platform/      ALL OS-specific code (mod.rs = shared API)
ui/
  locales/en.json   every UI string
  shared/           tokens.css (design tokens), common.js, shortcuts.js
  chrome/           top bar: tabs + address bar + controls + the New Tab page
                    (drawn inside the chrome view, no content view is created)
  overlay/          transparent child view for popovers (suggestions, find, ...)
  pages/            settings / about / notfound / history / bookmarks / downloads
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
- **Language:** the UI is 100% English today, served from
  `ui/locales/en.json`. Never hard-code user-visible text in HTML/JS/Rust; add a
  key instead (`data-i18n`, `MB.t()`, `i18n::t()`). Adding a language = new JSON
  file + one line in `i18n::LOCALES`.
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

## Roadmap notes (Phase 3)

- pt-BR locale, installers, themes.
- macOS content-rule blocker; run and verify Windows/macOS builds live.
- Keep `window.opener` for plain `window.open` (needs related views).
- Don't sleep tabs with unsaved form input.
