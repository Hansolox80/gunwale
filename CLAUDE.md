# CLAUDE.md

Guidance for anyone (human or AI) working on this repository.

## What this is

A lightweight, open-source (MIT) desktop web browser written in Rust named **Gunwale** (current line: **1.0-b8 — Keel**, `1.0.0-beta.8`, **Open Sea** channel; see `VERSIONING.md`). Goals, in priority order:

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
- `muda` for the menu bar of macOS. Every other menu is ours, in the overlay.

## Architecture

```
src/
  main.rs          entry point: logging, config, orphan cleanup, multi-window tao event loop -> Browser
  keys.rs          keyboard shortcuts: 47 commands, their usual keys on each system, the person's changes, what is refused
  launch.rs        command line (addresses, `--private`, `--help`, `--version`) and single instance per profile: lock file + hand-over to the running copy
  lib.rs           module list (everything is testable as a library)
  autofill.rs      autofill preferences, strict origin matching (no HTTPS->HTTP downgrade), smart login/signup form detector
  autocomplete.rs  pure inline completion of the address bar: which known address continues the typed text, ranked by visits and age
  assets.rs        embedded UI files: deflated by build.rs, inflated when served (nothing kept in memory)
  branding.rs      ONLY place with product name / scheme / IDs / GitHub repo
  app/             Browser: central state + command dispatch
    mod.rs         IPC, events, zero-idle-CPU timers, tab/webview/split lifecycle, HTTPS-Only, error recovery, login popups, stats recorder
    overlay.rs     shared overlay panels (suggestions, find, bookmark, privacy shield, downloads, tab search, hover card, native context menus, login save/autofill popups — zero extra WebView)
    lists.rs       when the window asks for the lists of the ad blocker, and what Settings and the shield say about them
    pages.rs       internal pages (settings, welcome, passwords, stats, error, history, bookmarks, downloads, about), vault, migration, uninstaller
    timemachine.rs when a page is read for the Time Machine, its page, panel, sessions, and what it answers
    windows.rs     the normal windows of one profile: what they share, and what they tell each other
    webapps.rs     installed sites: their panel, and what is different in their windows
    workspaces.rs  the panel of the workspaces
    updates.rs     the update a person sees: check, card state, automatic updates (when a restart may happen), "Update and restart", restart once every window is closed
    render.rs      state snapshots sent to the top bar (tabs, groups, split, sidebar, NTP/Private NTP, energy/update pills, password key indicator, window controls)
  config.rs        config.json + session.json (serde, 18 themes + custom, settings version 2, one unreadable value costs only itself, ColorMode, WebFonts, ToolbarButtons.stats, clean NTP default hide_customize_trigger=true, energy/preload/autofill/startup/downloads accel prefs)
  customization.rs the whole customization as one JSON file (`PARTS`), and back: never passwords, history or privacy choices
  dialogs.rs       pure rule for repeated page messages (alert, confirm, prompt): when to offer to stop them
  drawer.rs        the narrow sidebar that opens over the page: when, how far and how fast
  import_preview.rs what a file with settings would change, shown before the person accepts it
  timemachine/     copies of pages: `capture.js` (reads once), `page.rs` + `css.rs` (writes the page again), `store.rs` (its SQLite file), `diff.rs`, `report.rs`, `library.rs` (its thread), `address.rs` (what is never saved), `ask.rs` (what its page may ask)
  downloader.rs    multi-part parallel HTTP Range download engine (no probe: the first `GET` with `Range: bytes=0-` is worker 0, work-stealing, manual CDN redirects, same-origin cookie isolation, fixed 64 KB buffers, pause/resume/cancel, transparent fallback)
  energy.rs        Energy Saver policy (what each system says about battery and charger, the four modes, sleep cap, UI motion suppression)
  pictures.rs      picture of a page: the tab card and "save a picture"
  preload.rs       opt-in privacy-respecting preconnect / single-slot prefetch (off by default, blocked in Private/Energy/AdBlock)
  startup.rs       startup URL sanitization & cross-platform OS autostart (Win32 Run + StartupApproved check, `--autostart`, Linux .desktop, macOS LaunchAgent)
  stats.rs         100% local SQLite v4 statistics engine (local days and hours, debounced recorder, zero Private Mode tracking, live Rust RAM reader)
  tabs.rs          tab model: order, pinning, sleeping, closed stack, unified history, Tab Groups + drag-and-drop, MRU Ctrl+Tab, Split View, Tab Search
  uninstaller.rs   in-app uninstaller (NSIS `/REMOVE_DATA=1|0` or detached portable/Unix cleanup helper)
  vault.rs         lazy AES-256-GCM local encrypted vault (Win32 DPAPI / Linux Secret Service keyring, else 0600 key file, SQLite, CSV import/export, zero-disk Private guard)
  memory.rs        Memory Saver decisions (which tabs sleep, when; audio never sleeps), and when the browser gives memory back (`Cleanup`)
  navigation.rs    omnibox: URL vs search, normalisation, security indicator
  webview.rs       frameless window (native icon + hooks) + web views (wry): layout, sidebar insets, white web canvas, MoveFocus, DevTools, live locale
  public_suffix.rs registrable-domain lookup over a compact table built from filters/public_suffixes.txt
  protocol.rs      internal scheme: embedded minified assets, CSP, immutable vector SVG & Quick Link assets, favicon/wallpaper routes, error/stats/welcome/https-warning
  ipc.rs           typed messages (camelCase) + capability-based authorisation (incl. ErrorPageAction, Stats, TabGroupContextMenu, NewTabContextMenu, ToolbarContextMenu, ContextMenuAction, ToggleOpenWhenDone, RetryDownload, OpenDownloadsFolder, PauseAllDownloads, LoginEvent, PasswordPrompt, UninstallApp)
  i18n.rs          partitioned, compressed locale loading (`en`, `pt-BR`, `fr`, `ru`; only the language in use stays in memory), live locale metadata, 100% key-parity tests of every file (1,753 keys), {app} placeholder
  adblock.rs       ContentFilter trait + `adblock` engine (public list tiers compact/balanced/full, `balanced` is written `standard` in the settings: Peter Lowe, EasyList, EasyPrivacy, uBlock Filters, EasyList Cookie, Fanboy Annoyances; same-site guard, MBAB/MBAC snapshots, cosmetic CSS, ad-redirect clean target extractor)
  fullscreen.rs    full screen: who asked for it (the person or a page), and when it ends
  filter_lists.rs  the public lists: address, tag and copy of each one by itself, what counts as a list, when to ask again
  video_ads.rs     the script that takes the ads out of what YouTube tells its player
  privacy.rs       lightweight privacy suite: presets, site exceptions, URL tracking stripper, HTTPS-Only, conditional JS shields
  private_mode.rs  ephemeral Private Browsing profiles, StoragePolicy guard, startup orphan cleanup
  migration.rs     multi-profile Chromium/Gecko detector (incl. Arc), preview counts, folder tree, Top Sites, Web Data, Undo batches, Netscape/JSON
  updater.rs       lightweight GitHub Releases SemVer checker (ETag/304, one check per start with automatic updates, else 24h throttle, channels, no daemon)
  release_notes.rs release Markdown -> plain summary + at most 5 highlights
  update_install.rs installs an update: which file for this copy, SHA-256, staged for the next start, helper process, swap with rollback, failure report and `update.log`
  owner_only.rs    profile folders `0700` and files `0600` (new ones, and those of older versions at start)
  link_preview.rs  the address of the link under the pointer, and how a link was clicked
  loads.rs         load ids per tab: a failure of a load that was replaced or cancelled is dropped
  userscripts.rs   lightweight per-site Custom CSS & isolated JS manager (zero RAM when empty, zero IPC access)
  storage.rs       SQLite WAL (lean PRAGMAs, schema v5 stats_daily/stats_domains/stats_counters + bookmark_folders + import_batches/Undo, time-range clear)
  favicons.rs      async fetch, monogram fallback, LRU + disk TTL (14 days)
  downloads.rs     download model, speed/ETA/segments state, "name (1).ext" naming, Content-Disposition parsing
  wallpaper.rs     the picture of the New Tab page: turned upright, made small, blurred once
  webapps.rs       sites with a window of their own (`apps.json`, `--app=<id>`): what can be one, which address the window has to show
  workspaces.rs    named sets of tabs in `workspaces.json`: read when the panel opens, never kept in memory
  zoom.rs          per-domain zoom levels
  outside.rs       what the browser itself may ask from the network: the resolved address, and each redirect
  page_scripts.rs  on-demand scripts (find, scroll, block probe) + reply parsers
  platform/        ALL OS-specific code (Windows WebView2 native errors/downloads/context menus/F6, Linux WebKitGTK, macOS WKWebView, `instance.rs` Unix socket / named pipe, `keyring.rs` Linux Secret Service, `update.rs` what an update needs from the system, `elevation.rs` starts again without administrator rights on Windows, `package.rs` profile folder and start with Windows of the Store package, `linux_extension.c` WebKit extension: request headers, selected text, folder inputs, `linux_chooser.rs` file dialogs, `linux_engine_end.rs` waits for the engine at exit, `linux_egl.c`/`linux_egl.rs` loads Mesa only when a page draws with it, `linux_copy.rs` / `platform::copy_secret` copied passwords, `windows_edge.rs` line and shadow of the open sidebar, `windows_shortcuts.rs` the shortcuts of installed sites, `windows_downloads.rs` the downloads that WebView2 writes itself, `macos_menu.rs` menu bar, `macos_loads.rs` load failures and ends of downloads of WKWebView)
build.rs, build/   compile-time minifier (minify.rs), UI compression, public-suffix table (suffix_hash.rs), Windows icon
.cargo/config.toml LIBSQLITE3_FLAGS: SQLite without the features the app never uses
assets/icons/      pure vector UI ship mark (`ship-mark.svg`), immutable Quick Link SVGs (`quicklinks/`), and OS app icons (`.ico`, `.png`)
packaging/         `check_tag.sh` (a tag must be the version of Cargo.toml), `release_version.sh` (the version in the names of the files), Windows NSIS (runs as the person, `/REMOVE_DATA=1|0`, tested by `test_installer.py`) + portable zip + MSIX for the Microsoft Store (`make_msix.ps1`, `STORE.md`), Linux .desktop/.deb/AppImage (`AppRun` says what to install when the engine is missing, `try_appimage.sh` tries that on other systems), macOS .app/.dmg + `smoke_test.sh` (opens the packaged app: window, screenshot, clean quit)
.github/workflows/ ci.yml (Windows and Linux: check/clippy/test/locale parity) + macos.yml (the same steps on macOS, never cancelled by a push, and a GUI smoke test that opens `Gunwale.app`: it decides the build, so no tag without it) + release.yml (tag builds) + store.yml (MSIX for the Microsoft Store) + appimage.yml (the AppImage on Arch, CachyOS, Fedora, openSUSE, Debian and Ubuntu) + audit.yml (known vulnerabilities)
ui/
  locales/         en.json + pt-BR.json + fr.json + ru.json (100% key parity)
  shared/          tokens.css (18 themes + custom, high contrast + group colors + CSS mask `.ship-mark` + custom sliders/switches), motion.css (compositor-only GPU motion), common.js, newtab.js (what a New Tab shows, shared with the preview), link_preview.js
  chrome/          frameless top bar, vertical sidebar (`Ctrl+B`), redesigned Tab Groups with drag-and-drop, Split View, window controls (`− □ ×`), clean NTP + hover-reveal drawer
  overlay/         shared child view for popovers (368px Downloads popover w/ search, more menu & double-click open-when-done), native styled context menus (tabs/groups/web/NTP/toolbar), and top-right login save/autofill popups (0 extra WebViews)
  pages/           pages.css (shared) + settings.css / stats.css / welcome.css / error.css (page-only); settings (14 sections + search in `settings_search.js` + sticky 2-col Live NTP Mini-Preview + in-app uninstaller modal) / stats / error (open canvas + diagnostics) / passwords / welcome / about / notfound / https_warning / history / bookmarks / downloads / timemachine (`timemachine_compare.js`: what two snapshots have different)
```

### Window model

- Usually one window (a session of the Time Machine can open in another: `app/windows.rs`). A **top-bar web view** (`scheme://chrome`) at `y = 0`, height from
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
- Hidden tabs also share a limit (`hidden_limit`, a tenth of the computer's memory, 1 to 4 GB; setting `limitHidden`). A tab is asked for its memory once, a minute after it was left; for half of a split view that is when it left the screen (`left_screen`). Over the limit, those left the longest sleep first, never within 2 minutes, and with the same questions to the page as any other sleep.
- `typed_at`: after Back, Forward and a reload the engine puts the text back in a form, and the page doesn't tell that it is there. Without it the tab could sleep and lose the text. It goes by the address: a page that goes back by itself is no move of ours, and an address that the person opens is in the tab before the page is.

### Security model (critical)

- IPC messages carry a `Source` assigned **by Rust** when the view is created
  (top bar vs. tab id), never by the page.
- `ipc::Capability::of(source, url)` gives:
  `Chrome` (top bar only), `Settings`, `NewTab`, `About` (our internal pages
  in tabs), or `Web` (every website).
- `ipc::is_allowed` is the capability table. **Websites can only say
  that Escape was pressed** (and a few signals about themselves), and only with the tab's secret token. Shortcuts are read natively, before a page sees the key. The token lives
  inside the tab's initialization-script closure; that script captures the
  native message function at document start and ignores untrusted
  (synthetic) key events.
- Tabs can never load the top-bar page (navigation handler) and can never get
  `Chrome` capability. Internal pages are served with a strict CSP
  (`script-src 'self'`, `frame-ancestors 'none'`): **no inline scripts**.
- Replies to internal pages re-check the tab still shows that page.
- When adding a command: add it to `IpcMessage`, add it to the narrowest
  capability in `is_allowed`, choose a side in `allowed_in_private`, add a test in `ipc.rs`.

## Conventions

- **Branding:** never write the product name or the scheme literally. Use
  `branding::*` in Rust, `{app}` in locale files and `MB.meta` in JS. Tests in
  `protocol.rs` and `i18n.rs` fail if the name leaks into UI files.
- **Language:** the UI supports `en`, `pt-BR`, `fr` and `ru` via `ui/locales/*.json`
  (100% key parity verified by `cargo test` and `ci.yml`), with live
  switching via `MB.setLocale()` without restarting. Never hard-code
  user-visible text in HTML/JS/Rust; add a key to all locales instead.
- **Tone:** clear, familiar browser terms (Hardware Acceleration, Memory Saver,
  Sleep inactive tabs, Ad and tracker blocker, Default search engine, Compact
  mode, Clear browsing data). Sentence case; only feature names keep capitals. No engineering jargon in the UI (no allocator
  names, engine flags, "IPC", "heap", unexplained acronyms).
- **Design:** follow `design.md` (update it with the code). Use the tokens in `ui/shared/tokens.css`. Transitions are short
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

## Git, commits and releases (standing rule from the maintainer)

- Work on `main`. Never create a separate branch and never open a pull request.
- `git commit`, `git push`, tags and releases happen **only after the maintainer
  authorises them explicitly**. Finish, test, report, then wait.
- Never `git add -A`. Add files by name, and never touch or include `website/`,
  `benchmarks/capture_ui.ps1`, `benchmarks/capture_v10b2.ps1`, downloads used in
  tests, logs or scratch files.
- After authorisation: push to `main`, wait for `ci.yml` (Windows, Linux) and
  `macos.yml` to be green on that commit (stop there if one fails; a macOS run that
  got no machine is started again until it has run), create the annotated SemVer tag, wait for
  `release.yml`, check every file, and give the release the same title and
  description format as the previous ones (pre-release for Open Sea).

## Commands

```sh
cargo run                       # debug build (devtools enabled)
cargo check
cargo clippy --all-targets      # must be warning-free
cargo test                      # must pass
MB_ENGINE_TESTS=1 cargo test --test engine   # real engine: scroll bars, theme, clipboard, page menu, windows of sites (opens a window; MB_KEEP_CLIPBOARD=1 spares the clipboard)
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
  page resources against the Rust matcher). macOS: `WKContentRuleListStore`.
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

- **Zero-idle-CPU event loop & aggressive performance.** `Browser::tick()` returns `Option<Instant>`: when no background awake tabs, pending sleeps, idle overlays, dirty sessions, or scheduled checks exist, `main.rs` sleeps in `ControlFlow::Wait` (0 wakeups, 0.0% Rust CPU). SQLite uses `temp_store=FILE`, `cache_size=-256`, `mmap_size=0`, `PRAGMA shrink_memory`, v4 schema (`stats_daily`, `stats_domains`, `stats_counters`), v2 indexes (`downloads_state`, `favicons_fetched_at`), and batched favicon lookups (no N+1). Chrome/Overlay JS memoizes appearance updates, caches per-tab DOM refs, and patches Shield/Downloads popovers in place.
- **Background tab throttling.** Hidden non-audio tabs drop to `MemoryUsageLevel::Low` + `ICoreWebView2_3::TrySuspend` on Windows after a few seconds (and `Resume()` on focus; see "Warm tabs" in the beta.5 notes).
- **Linux cold-start fix & macOS content blocking.** Linux defers `UserContentFilterStore` loading until the first web tab with adblock enabled, offloads `content_blocker_json` conversion to a disposable background thread, and uses `HardwareAccelerationPolicy::OnDemand` (no compositing at all without a graphics card: software OpenGL costs about 100 MB per tab). macOS now wires native `WKContentRuleListStore` + `WKUserContentController` via `objc2-web-kit` (`CONTENT_BLOCKING = true`).
- **Lightweight Privacy Suite (`src/privacy.rs`).** Profiles (`Standard`, `Strict`, `Custom`), per-site exceptions in the Shield popover, URL tracking-parameter stripping, HTTPS-Only Mode with `gunwale://https-warning` interstitial, native GPC/DNT/strict-Referer headers and permission guard (Windows/Linux), and dynamically compiled JS protection scripts (Canvas/Audio/Hardware/WebGL/WebGPU/WebRTC/Sensors/Beacons/Clipboard) injecting **zero bytes** when disabled.
- **Isolated Private Browsing (`src/private_mode.rs`).** `Ctrl+Shift+N`, toolbar button, or `--private` launches an in-process Private Window with an ephemeral `PrivateProfile` directory + `.with_incognito(true)`, `StorageHandle::disconnected()`, `StoragePolicy::Ephemeral` (zero writes to `storage.sqlite3` or `session.json`), hardened privacy defaults, async cleanup after `WebContext` drop, and startup orphan cleanup.
- **Migration, Double-Confirmed Deletion, Updater & Userscripts.** Multi-browser auto-detect (Chrome, Edge, Brave, Opera/GX, Vivaldi, Chromium, Firefox, LibreWolf, Waterfox, Zen) with safe temp-copy read-only SQLite reads; Netscape HTML & portable JSON import/export; 2-step confirmation modals for Clear Browsing Data (with time range), Delete All Bookmarks (`DELETE`), Reset Settings (`RESET`), and Factory Reset (`RESET`); ETag/`304` 24h-throttled GitHub Releases update checker (15s deferred, no daemon); zero-overhead per-site Custom CSS & isolated JS manager (`src/userscripts.rs`) with zero IPC access.
- **Themes, i18n, Icons, Packaging & CI.** 10 curated themes + Custom Theme Studio syncing native OS window chrome (DWM/GTK/NSAppearance); full `pt-BR` translation with live switching (1,154 keys, 100% parity); minimalist dark icons in `assets/icons/` embedded via `build.rs` + `tao::window::Icon`; Windows MUI2 NSIS (EN/PT-BR, CurrentUser/AllUsers, safe uninstaller) + portable zip, Linux `.desktop`/`.deb`/AppImage (MIME + hicolor icons), macOS `.app`/`.dmg` recipes in `packaging/`; CI & release workflows in `.github/workflows/`.

## v1.0.0-beta.2 notes

- **Frameless custom titlebar & window controls.** Tabs and `− □ ×` controls render inside `gunwale://chrome` (zero extra process). Windows uses native `WM_NCCALCSIZE`, `WM_NCHITTEST` (6–8 px resize borders + empty drag strip + exclusion zones), `WM_GETMINMAXINFO` (taskbar-aware maximize), `DwmExtendFrameIntoClientArea`, and `DWMWCP_ROUND` so Aero Snap and Snap Layouts keep working. Linux uses undecorated windowing with drag/resize hooks; macOS uses transparent titlebar + full-size content view with traffic-light left padding.
- **Focus restoration & mouse navigation.** `WM_ACTIVATE` / `WindowEvent::Focused(true)` immediately restores keyboard focus via `MoveFocus(PROGRAMMATIC)` (Windows) / `grab_focus` (GTK) / `makeFirstResponder` (macOS), paired with WebView2 `AcceleratorKeyPressed` (`SetHandled(true)`) so shortcuts work right after `Alt+Tab`. `tabs.rs` keeps a unified bounded (`100`) `back_stack`/`forward_stack` across lazy New Tab, internal pages, and external sites; `WM_XBUTTONDOWN`, `WM_APPCOMMAND`, `VK_BROWSER_BACK`/`FORWARD`, and Linux buttons 8/9 are 80 ms-deduplicated so mouse side buttons work everywhere without double-firing.
- **AdBlock v2 & white external canvas.** `adblock.rs` enforces strict `same_site` first-party guards (tracking `current_doc_url` on `NavigationStarting`), splits categorized rules (`filters/builtin.txt`, `filters/annoyances.txt`), persists `MBAB`/`MBAC` binary snapshots (lazy-loaded on first web tab), injects sanitized domain-only cosmetic CSS (capped at 200 selectors), and supports weekly `ETag`/`304` updates plus custom rules & allowed sites. `ViewKind::Web` uses `#FFFFFF` default background so sites without explicit `background-color` stay readable.
- **Deep customization & clean New Tab.** 10 curated palettes + Custom Theme Studio (WCAG contrast indicator, import/export/reset JSON), border intensity, `standard`/`compact`/`sidebarLeft`/`sidebarRight` (`Ctrl+B`, collapsible, resizable, zero extra WebView), tab style/width/close-button modes, omnibox style/align, bookmarks bar modes (`always`/`newTab`/`never`), modular toolbar toggles, UI font/scale/default zoom/motion, tab/startup behaviors, and a clean New Tab (Memory Saver pill removed) with a live customization drawer (solid, 4 ambient gradients, downscaled local wallpaper + dim, clock 12/24h, greeting, search toggle, links 4/6/8 + shape + drag-reorder, local notes in `notes.txt`).
- **Onboarding & Migration v3 (`storage.rs` schema v3).** First launch opens the 5-step `gunwale://welcome` wizard (`onboardingCompleted: false`). `storage.rs` v3 adds `bookmark_folders`, `import_batches`, `folder_id`, and `import_batch_id` (lossless v2→v3 migration) powering full folder hierarchies in `gunwale://bookmarks` and one-click Undo. `migration.rs` detects multi-profile Chromium (`Local State`/`Preferences`, including Arc on Windows) and Gecko (`profiles.ini`), scans preview counts, imports folders, filtered history (`days30`/`days90`/`all`), `Top Sites`, and `Web Data` search engines with `Skip`/`Merge`, progress updates, favicon pre-warming, and drag-and-drop Netscape HTML/JSON.
- **UI/UX Polish, Motion System, Updater Fix & Full Settings Expansion.** Added compositor-only `ui/shared/motion.css` (`transform`/`opacity`, `0%` GPU idle, auto-disabled under Reduced Motion & Energy Saver), unified sans-serif typography, precision custom sliders/switches, wallpaper vignette contrast, hover-reveal New Tab customize trigger + context menu + 332px drawer with Quick Presets; fixed GitHub Releases updater `404` on pre-release-only repos via `/releases?per_page=10` fallback + Stable/Beta channel selector + human error classification; added `energy.rs` (OS battery/AC detection), `preload.rs` (opt-in off-by-default preconnect / single-slot prefetch), `startup.rs` (OS autostart), `vault.rs` + `autofill.rs` (lazy AES-256-GCM local vault with DPAPI/0600 key & CSV import/export + `gunwale://passwords`), Tab Groups, MRU `Ctrl+Tab`, Split View (reusing existing WebViews), Tab Search (`Ctrl+Shift+A`), Tab Hover Card, 11-section Settings, and 100% `en`/`pt-BR` locale key parity.
- **Visual Precision & Deep Optimization Pass.** Upgraded Default Dark surfaces (`#0e1116` chrome, `#0b0e13` page, `#13171f` cards, `#1b2029` elevated), transparent white ship mark (`/assets/ship-mark.svg` via CSS mask `.ship-mark`, auto-inverted in light themes), preloaded default Quick Link SVGs (`/assets/ql/*.svg`) + zero-network cached favicon lookup for user shortcuts, inline SVG language flags in Welcome, pure-CSS mini-browser theme previews in Settings, interactive `Memory Saver` toggle + update check in About; partitioned `/i18n.js` by `InternalPage` (`OnceLock` cached, Chrome payload < 7 KB), lazy-mounted hidden New Tab DOM subtrees, added compile-time CSS/HTML/JSON minification in `build.rs`, zero-allocation `AdBlock` hot path (`http_host_slice` + stack `same_site` + fast-path first-party skip), periodic `shrink_to_fit` on per-tab collections, SQLite `cache_size=-256` + clean-shutdown WAL checkpoint/optimize, background orphan profile cleanup, and `lto = "fat"` release builds (`opt-level`: see the finish pass below).
- **`1.0-b2` Final UI & IPC Invariants.**
  - **Open-canvas native error page (`ui/pages/error.css`, `gunwale://error`):** no card box; line icon, title, one sentence with the host in bold, tips with the proxy/DNS steps, `Try again` + `Check the connection` side by side, plain error code, and on-demand Rust network/DNS/TCP diagnostics (`DiagnosticsReady` / `runDiagnostics`).
  - **Native Downloads popover (`368px`, `src/app/overlay.rs`):** accent mark aligned with its button via `--caret-right`, active toolbar button highlight, vector `.ship-mark.dl-logo` + 4 header icons, inline search/more menu, double-click `"Open when done"` with a check line on the row, IPC commands `ToggleOpenWhenDone`, `RetryDownload`, `OpenDownloadsFolder`, and `PauseAllDownloads` (`Capability::Overlay` and `Capability::Downloads`).
  - **Toolbar right-click hide/restore & `ToolbarButtons.stats`:** `ToolbarContextMenu` is `Capability::Chrome`-only (`button: Option<String>`, `x`, `y`); optional icons including `stats` can be toggled right from the toolbar or Settings.
  - **Clean default New Tab & 2-column Live Mini-Preview:** `NewTabPrefs::default()` sets `hide_customize_trigger: true`; `Settings → New Tab page` hosts the sticky `16:10` live preview (`.ntp-settings-grid` / `.ntp-preview-stage`).
  - **Keyboard shortcuts (`src/keys.rs` since beta.8):** Split View is `Ctrl+Alt+S` (`Cmd+Alt+S` on macOS); `F6` and `Ctrl+L` focus the address bar; `Ctrl+K` focuses the New Tab search box.
- **Finish and size pass (`1.0-b2`).**
  - **UI:** every screen was rewritten to `design.md` (flat surfaces, sentence case, no pills, glows, nested cards or caption labels). A full-window radial gradient costs about 10 MB in WebView2's GPU process, so page backgrounds stay flat; gradients are only the New Tab ones people pick.
  - **Binary:** UI files and locales are minified and deflated at build time (`src/assets.rs`, `i18n::Packed`), the `adblock` crate is built without its embedded resolver (we use `public_suffix.rs`), SQLite is trimmed, and the release profile is `opt-level = "z"` with the matcher crates at `"s"`. Our own code on the ad-block hot path (`http_host_slice`, `same_site_hosts`, `public_suffix.rs`) must therefore be written as single passes over bytes: iterator chains are not inlined at `"z"` and cost 20% per request on Windows. Check with `cargo test --release --test adblock_bench -- --ignored --nocapture`. No packers.
  - **Downloads on Linux:** WebKit downloads by default (one connection, no pause); our own engine runs on retry and "ask where to save". `wry` installs its own `decide-destination` handler, which writes to the current directory: `platform::linux` disconnects it. A `progress` callback that returns `false` cancels the engine's download. Offer Pause only when `can_pause` is set.
  - **Load errors:** `tab_errors` has an entry exactly while the tab's view shows `gunwale://error`; `create_view` clears it. The destroyed view can still deliver events (with the failed address, the previous page's or none), so `on_page_load` ignores everything but the error page meanwhile. On Linux, cancelled loads and loads turned into downloads are not errors.
  - **Private windows:** WebKit's network process can recreate the profile folder after the window closes, so `private_mode::cleanup_async` checks again for 5 s and `private_mode::Ending` does before exit.
  - **Split View:** the 6px bar between the pages is draggable in every layout (window events in Rust; `app.js` when the sidebar covers it).
  - **Block counters:** the shield counts elements the cosmetic rules really matched (`page_scripts::cosmetic_hide`), never the number of rules; a failed load counts nothing and is not a visit.
  - **Measuring:** wait at least 15 s after "Sleep now" before reading memory; the engine releases it slowly.

## v1.0.0-beta.4 notes

- **Load failures.** Every load of a tab has a `LoadId` (`src/loads.rs`). A new load (address, reload, back, forward, restore) starts a new id, and a failure is shown only when it is of the current load, of the main frame and not a cancellation. Never open `gunwale://error` from an engine event without asking the tracker. WebView2 reports a replaced load as `CONNECTION_ABORTED`, not only as `OPERATION_CANCELED`.
- **Energy Saver.** `PowerStatus` says "on battery" only when the system says so; anything unknown counts as plugged in. The charger decides before the percentage. Changes arrive as events (`WM_POWERBROADCAST`, UPower on D-Bus, IOKit run loop source), and `PowerWatch` exists only while a mode follows the battery. A Linux battery can still say `Discharging` right after the charger goes in: trust the charger.
- **Updates.** `updater.rs` finds a version, `release_notes.rs` makes the card's text, `update_install.rs` does the work, `app/updates.rs` ties it to the UI.
  - The check is a deadline of the event loop (`next_auto_check`), planned again after each check, not once at start. `Config::sanitize` puts a pre-release on Open Sea until the person picks a channel.
  - The page only sends "install": Rust picks the file, takes `SHA256SUMS.txt` from the same release and deletes a file that doesn't match. `InstallUpdate` is `Capability::Settings` only.
  - A copy of the program (from beta.6 on Windows the program itself) waits with the plan **before** the windows close. It continues when the browser has exited (session, SQLite and vault flushed), checks the hash again, renames the old file to `.old`, swaps, starts the new version and watches it for 8 s; if it dies, `.old` returns and `failure.json` tells the next start why. Copy the helper before a package manager runs: it replaces the program the copy is made from.
  - The Windows installer gets `/S /UPDATE` plus the mode it was installed with; `/UPDATE` leaves shortcuts and the default browser alone. The `.deb` goes through `pkexec apt-get install`, because `dpkg -i` leaves the package broken when a dependency is new.
  - Try it without GitHub: debug builds read `MB_UPDATE_SERVER` (a local server with the release JSON and the files).
- **Session.** `session.json` holds tab groups after every restart. Drafts (address bar, New Tab search) are written only for an update restart, and those tabs come back whatever the start-up preference says.
- **Files of the profile.** Create them through `owner_only` (`create_dir`, `create_file`), never with `fs::create_dir_all` or `File::create`. What the engine writes inside `web-data` keeps its own modes, behind a `0700` folder. No process-wide `umask`: it would change downloads too.
- **Saving a file from an internal page.** The page sends a command and Rust writes to the downloads folder (`save_export` in `app/pages.rs`). `blob:` links and `<a download>` don't work from the internal scheme in WebKit.
- **Tooltips.** The system draws them above every view. While a panel other than the find bar is open, `quietTips` in `ui/chrome/app.js` moves every `title` to `data-tip`, and Linux also turns the widget's tooltip off, because GTK shows the last one it was given. Read a label with `tipOf`, not `el.title`.
- **Overlay data that arrives early.** Set `refresh_pending`; `take_refresh` keeps it until the overlay page is ready. Clearing it before made the Downloads popover open empty after a restart.
- **Private folders.** WebKit writes `origin` files while its processes end, so a removed folder can come back: `Ending` waits until it has stayed away. `on_quit_signal` closes the windows on `SIGTERM`, `SIGINT` and `SIGHUP`. A folder without a lock is an orphan unless this process made it, whatever its process number says (containers reuse numbers).
- **Back and forward on Linux.** `enable-back-forward-navigation-gestures` makes WebKit keep a picture of every page left in the browser process (3.7 MB each, up to 400 MB). `swipe_when_used` turns it on with the first sideways scroll and off again.
- **Ad-block rules in memory.** `AdBlocker::release` drops them when no site is open; the snapshot brings them back.
- **Profile in use on Windows.** WebView2 answers `0x800700AA` for a moment after the last window closed. `Views::new` tries again for up to 10 s.
- **Release text.** `packaging/release-notes.md` is what `release.yml` publishes: title on the first line. A test reads it as the update card does and fails when it is about another version. The comment `<!-- pt-BR` at its end is what the card shows in Portuguese; the test wants one for every language. The workflow gives write access and the attestation permissions only to the job that publishes.
- **Linux memory.** Without a graphics card the browser process no longer loads Mesa and LLVM (`keep_opengl_out`), and `malloc_trim` runs once things close (`tidy_memory`). Measured and rejected, no gain: WebGL, media, Web Audio, WebRTC or the page cache off in the UI views, `MALLOC_ARENA_MAX`, `LP_NUM_THREADS`. Rejected for what they cost: `GALLIUM_DRIVER=softpipe` and `JSC_useJIT=0` (slow pages). Hiding OpenGL from the web process stops it from starting. `WebKitMemoryPressureSettings` can't be set through `wry`.
- **Windows memory.** Idle stays near 100 MB of private working set (160 MB of private bytes), as in 1.0-b3: the GPU process alone takes 45 MB idle and 56 MB after use, our process 6 to 9 MB. Measured and rejected, no gain in three alternating pairs: `Memory.simulatePressureNotification`, with and without a JavaScript collection, `--force_low_power_gpu` (it already runs on the integrated card) and `--gpu-program-cache-size-kb`. `MemoryUsageTargetLevel::Low` on the top bar shows 18 MB while the private bytes stay at 196: the same trick as `EmptyWorkingSet`. Since beta.8 the browser does that itself when nobody uses it (`Cleanup`), so the RAM of an idle window says nothing about what a change costs: compare private bytes, or the RAM just after use. Measured for beta.5 at 30 s with a New Tab: the growth from b1 (88 MB) to b2 (99 MB) is the GPU process (+8) and the renderer (+4). Tried without a gain: `HeapSetInformation(HeapOptimizeResources)`, no `DwmExtendFrameIntoClientArea`, `--disable-skia-graphite`, no shader cache on disk, one raster thread (2 MB more). The icons were a real cost (see "Pictures in the top bar").

## v1.0.0-beta.5 notes

- **Changing tabs.** The page that leaves stays under the new one until the new one is drawn (`Leaving` in `app/mod.rs`), so there is no empty frame. The new page says so itself: `DRAWN_SCRIPT` sends `pageDrawn` two animation frames after it becomes visible (Windows, tab token required), and `LEAVING_LIMIT` (250 ms) covers pages without scripts. When it ends, `finish_leaving` brings the active view to the front **before** `retire`: the old tab stays drawn for a while (warm), and it was on top. Only Windows can put views over each other, so only a test there shows a mistake in this: compare pixels after a change to a tab hidden for more than 10 s, and to the New Tab page. The active tab in the strip changes before any view is created. A view is created invisible and shown under the old one.
- **Warm tabs.** The last `WARM_TABS` (2) tabs keep their memory level for `WARM_FOR` (10 s) before `Low` + `TrySuspend`: going back and forth between two tabs never waits for a resume. The timer is a deadline of the event loop. None is kept under the New Tab page: the top bar draws it, and a page under it showed for a frame or two when one New Tab replaced another.
- **Order of the views (Windows).** Change it in one step, from the top down (`Views::stack`, `platform::place_under`). Raising a view and then covering it again shows it for a frame now and then. The top bar stays where it is until its New Tab page is drawn; `finish_leaving` brings it to the front.
- **No repeated engine calls.** `Views` remembers the bounds and visibility of each view (`place`, `shown`) and skips a call that changes nothing. Each one crosses to the browser process on Windows. A new window size or scale clears what is remembered.
- **Overlay.** `prepareOverlay` (top bar only) creates it when the pointer rests on a panel's button or clicks the address bar. One that no panel used is dropped after `OVERLAY_UNUSED` (8 s), so idle memory stays the same. New data for an open panel goes through `overlay.data_changed(kind)`, which sets `refresh_pending`: without it `take_refresh` sends nothing (the frozen Downloads panel of 1.0-b4).
- **First suggestion list.** On Windows it waits for a break of 60 ms in the typing when there is no overlay yet (`first_list`), counted from the last letter: text that a program types at once (`SendInput`) arrived with swapped letters while the view was being made. A click on the address bar has made it already.
- **One engine object.** `platform::share_engine` gives every view the top bar's `CoreWebView2Environment`; `wry` makes a new one per view otherwise.
- **Address completion.** `autocomplete.rs` decides, `Store::complete` reads, `ui/chrome/app.js` shows it as selected text. An answer counts only when its query is still what the person typed. Drafts, `suggest` and `navigate` never carry the completed part unless it was accepted. No completion after a deletion, during a composition, in the middle of the text or after a paste.
- **Never run as administrator (Windows).** WebView2 drops administrator rights by starting its browser process again through the Explorer. The processes then hang under `explorer.exe`, the Task Manager doesn't group them, links from other programs can't reach the window, and a page's file field opens no dialog and gets `cancel` (all measured with 1.0-b4 on Windows 11). `platform::elevation` starts the program again with the shell's token before the profile is opened, and the installer's last page opens it through the Explorer. With UAC off or the built-in Administrator there is no other token: the program just runs.
- **Downloads.** There is no `HEAD` and no probe. The first request is the download (`Range: bytes=0-`): `206` splits the rest, `200` continues as one stream, and its body is used in both cases. The time limit is per read (`timeout_per_read`), never for the whole body: `ureq`'s `timeout_recv_body` cut every download over 60 s from servers without ranges. Files are marked as sparse on Windows (`platform::allow_holes`) before `set_len`, or NTFS writes zeros up to the first byte of the last part.
- **Ad-block rules load in the background.** `Rules::{None, Loading, Ready}`: the engine is built on its own thread and requests of the first page wait for it (Windows: deferral). Never read them on the UI thread.
- **Native lists (WebKit).** WebKit takes at most 150,000 rules per list and stops at the first one over it. `NativeFilter::to_lists` drops repeated and covered rules, then splits into lists of at most `MAX_LIST_RULES` (145,000). `ignore-previous-rules` acts only inside its own list, so **every list carries all the exceptions** and the first-party guard. `if-domain` is the domain of the page, not of the request: host rules can't be grouped with it. List 0 is saved last, so its presence means that the whole set is there. Raise `NATIVE_FILTER_VERSION` when the conversion changes.
- **File dialogs (Linux).** `linux_chooser.rs` answers `run-file-chooser` itself, always with files or `cancel`: a request without an answer blocks the field for good. `accept` becomes a filter, and "All files" is always there. A portal without a `FileChooser` backend shows nothing and reports nothing, so ask it (`FileChooser` version, 2 s limit) each time and use GTK's own dialog otherwise. WebKit doesn't tell the program about `webkitdirectory`: the extension does, on the click.
- **Blocked ports.** WebKit refuses some ports (`navigation::BLOCKED_PORTS`) with no event but the commit of an empty page. `webkit_refuses` recognises that commit and the tab gets the error page. From a link inside a page there is no event at all.
- **Reload.** Use `reload_view`, not the view's `reload`: a first load that never committed has nothing to reload, and its failure left a white page. WebView2 ignores that too while it asks for the same address (measured), so `platform::load_again` stops the load first. Should an engine still go on with the load it has, its failure comes with an unsettled `LoadId`: the error page waits 220 ms for the reload to start, and shows when it didn't. Chromium also loads a failed page again by itself 1 s after its error page appears, on a slow computer before it reports the failure, and a retry that fails too brings no error page: the tab stayed blank. `--disable-auto-reload` turns that off, and `LoadTracker::is_own_retry` refuses a retry that starts anyway.
- **Pictures in the top bar.** Chromium opens a hidden page for each SVG file that an `<img>` or a CSS mask shows. The ship, the tab's ship and the four default links cost 2.2 MB in the renderer (measured with Chromium on Linux: 21.7 to 19.4 MB; idle on Windows with a clean profile: 96.7 to 92.9 MB, median of 5). `build.rs` puts them in `ui/chrome/index.html` as symbols (`MARKS`, at `<!-- marks -->`) and the page draws them with `<use>`. The files in `assets/icons` stay the only source.
- **Loading.** A tab loads from the moment the engine asks for the page (`TabSignal::LoadStarted`, Windows and Linux), not from the first answer: Stop and the progress bar are there while a slow site thinks. The end of the page that was left comes after that start, so Windows tells `LoadStarted` again.
- **Last window on Linux.** `platform::engine_ended` runs the GTK loop until WebKit's processes are gone, and the private folders are removed after that; without the loop the network process writes them again some 20 ms after we end. Processes that don't end (a page in an endless loop) are killed after 0.6 to 1 s. `RunningDownloads` cancels the engine's downloads first, or their partial files stay.
- **Labels that change under the pointer.** Engines read `title` only when the pointer moves. `refreshSleepTip` makes them look again by scrolling an empty layer over the Memory Saver button; it also brings back a tooltip that a click had closed, so nothing else uses it. Keep that layer as small as the button: one under the whole page made Chromium draw the top bar into a second picture of the window (4 MB at 1280x800).
- **First frame on Linux.** `draw_when_ready` drops a wait of 500 ms in WebKit's first paint. Never swallow a composited frame there without a `queue_draw` after it: the window stays empty.
- **Mesa on demand (Linux without a graphics card).** Each web process loaded Mesa and LLVM (13 MB) to ask for an OpenGL display it doesn't use. `linux_egl.c` is a small driver for libglvnd that loads the real one at the first WebGL context. Any doubt (a graphics card, no glvnd, variables set by the person, a library that doesn't load) means the system's drivers: a web process without any driver ends at once. The variable is only for the engine, so start other programs through `platform::update::as_launched`.
- **Measured and left alone.** The top bar's process grows about 0.1 MB per typed address, also in WebKit's own MiniBrowser; page loads don't make it grow. b4 is not slower than b3 at start or when a tab wakes, also with cold libraries, a slow disk and little memory: compare builds only with the same cache state.

## v1.0.0-beta.6 notes

- **Never copy our own `.exe` (Windows).** b4 and b5 copied the program to `data/update/gunwale-updater.exe` to run it as the updater. Defender quarantined that copy two seconds later (`Bearfoos.A!ml`, seen in the event log), so the update stopped before the browser closed. Now the installed program is its own helper, and the swap (or the installer) renames the running `.exe` out of the way, which Windows allows. Linux still uses a copy.
- **Installer in an update.** `/UPDATE` renames the running program, `/ROLLBACK=<version>` brings it back, exit 3 and 4 say which step failed. Windows must list the version that is back (`DisplayVersion`): the installer writes it, or `uninstaller::list_version` where the helper renames the file itself. `InstallError` has one text for each cause and `Failure::short_code` goes to the card. Every step is in `update.log`, in the profile.
- **Automatic updates.** `app/updates.rs` decides, `next_step` is the pure rule. A downloaded version is always staged first (`next-start`): `main.rs` takes it before a window opens. A restart by itself needs all of this: 2 minutes or less after the start, the welcome wizard done, no full screen, sound, download, private window or popup, and nothing unsaved in a page (`unsaved_probe`; no answer counts as unsaved). `lastFailedAutoUpdateVersion` stops the loop; only a newer version or a click tries again. An automatic check never clears the message of a failure.
- **What counts as use.** WebKit and WebView2 take every script we run for a gesture of the person, so `navigator.userActivation` says nothing: with a site open, 1.0-b6 on Windows counted down and never restarted because of it. `platform::last_input` sees the clicks, keys and scrolling instead (`SEES_INPUT`). On Windows they go to the engine's process, so the pages made in the first 2 minutes tell (`used_script`, `pageUsed` with the tab's token). In the top bar, `IpcMessage::is_action` leaves out what pages send by themselves: **a new automatic message must go in that list**, or the browser never restarts alone (`setTitlebarMetrics` did that).
- **Trying it.** Debug builds read `MB_UPDATE_SERVER`. Build one with a higher version, serve `/releases?per_page=10`, `SHA256SUMS.txt` and the file, and set `onboardingCompleted` in `config/config.json`.
- **Text from outside is never cut by bytes.** `split_at_checked`, `get(..n)` or `char_indices`, never `&text[..n]`: release builds abort on a panic, and an address, a file of another browser or a site icon could close the browser.
- **Addresses.** `navigation::is_refused` keeps `javascript:`, `data:`, `about:` and unknown schemes away from the search engine and from the engine. A login in an address goes only to the engine (`login_addresses`, in memory): bar, history, statistics, errors and session get it without. Schema v5 cleaned the old ones once. A bookmark keeps the login that the person saved in it.
- **Limits on IPC.** 16 MiB for a file that a page imports, 12 MiB for a wallpaper, less for the rest. A message over the limit answers with a text, never in silence.
- **Downloads.** The length that the server announced decides whether a file is whole. Names lose BiDi and control characters and are cut by bytes at a letter. New files are created without following links.
- **A stuck page (Linux, macOS).** `Ctrl+Tab`, `Ctrl+W` and `Ctrl+PgUp/PgDn` are answered natively before the page sees them, also with a message open. A closed tab gets 1.5 s to answer, then its process ends (`let_go`): an endless loop went on using a whole core.
- **Page messages (Linux).** From the third in a row the message is ours, with a choice to stop more. WebView2's messages stay inside the tab and have no such choice (none up to the fourth, measured): `Ctrl+W` or the × of the tab ends the loop. An own one there needs `ScriptDialogOpening` with `AreDefaultScriptDialogsEnabled` off, which is read when a page loads: it replaces every message of every site, not only the repeated ones. Chrome dropped the choice too, for the same reason: closing the tab is enough. `wry` shows none on macOS.
- **Windows of sites.** `window.open` with a size gives a real window, and it has to end with the window it came from: it holds the engine and the (private) profile. On Windows it belongs to the engine's process and outlived the browser, so `Browser::shutdown` asks every visible window of that process to close (`platform::close_popups`). On Linux GTK does it (`set_destroy_with_parent`). The engine test covers both.
- **The end of the program** (`private_mode::Ending`) takes steps of the event loop and must not block it. With a window that a site had opened, WebView2 waits for our loop to end, so a private folder stayed until the next start. A launch that comes meanwhile gets no answer and tries again: tao on Windows still hands out events after `Exit`, and the window that opened for it closed with the program (tried in Wine with tao alone). Only when the system ends the loop does the cleanup block.
- **Refused redirects (Windows).** WebView2 has one status (`REDIRECT_FAILED`) for a redirect to `file:` or `data:` and for an endless one: `LoadTracker::redirects` tells them apart. Chromium drops a redirect to `javascript:` with nothing but a cancelled load, so the page that was open stays.
- **Failures without a name (Windows).** WebView2 159 gives status 0 (`UNKNOWN`) for a refused connection, for `https` to a server without TLS, for a blocked port and for an HTTP error with an empty body (measured with a probe without our hooks). `HttpStatusCode` tells the last one apart: 0 means that no answer came, and `HTTP ERROR 404` has its own text. The rest stays `ERR_FAILED`, so don't expect `ERR_CONNECTION_REFUSED` there. The way on over HTTP in HTTPS-Only Mode is decided in one place for the 3 systems, by the kind of error and not by the engine's code (`show_navigation_error`, `may_open_over_http`): the list of codes that each system had left out status 0, and Windows never offered it.
- **The end of a failed load (Windows).** `wry` sends `PageLoadEvent::Finished` for failed loads too, and before our `NavigationFailed`, because its handler comes first. `TabSignal::EngineErrorPage` (from `ContentLoading`) arrives before both. Without it `on_page_load` took every failed load for a visit: it went into the history and the statistics, and the HTTPS upgrade counted as done, so the way on over HTTP never showed. The engine test checks the order; the title of an error page never goes to the history either.
- **Second copy (Windows).** The pipe has no free end for a moment after each connection (error 231): `connect_instance` tries again. A program that connected and left before `ConnectNamedPipe` gives 232, which is no reason to stop listening. Tests on Linux see neither.
- **Private windows** can't change what belongs to the normal profile (scripts, wallpaper, import, erase): Rust refuses, and the page shows the buttons off.
- **Passwords as CSV.** A name, address, user or note that starts like a formula gets a `'` in front, and loses it when imported. The password itself is never changed: another browser would import a wrong one.

## v1.0.0-beta.7 notes

- **Mark of the Web (Windows).** `downloader::mark_from_internet` writes `Zone.Identifier` on the `.gwpart` file before the rename. `HostUrl` is always `about:internet`: a real address can hold a private token. A disk without streams (FAT32, exFAT, some shares) gives a warning in the log and never a failed download.
- **SmartScreen (Windows).** Off by default (`privacy.smartScreen`), never in private windows, and it needs a restart because it is a switch of the engine. Its warning has no status of its own: WebView2 says `UNKNOWN`, the same as for a refused connection. `may_be_a_warning` rules out everything with an HTTP answer or another status, and only with the setting on is the page asked whether it is Chromium's network error page (`IS_NETWORK_ERROR`). Without an answer the engine's page stays, so that a warning is never covered. Measured on Windows (private working set): 97.9 MB off and 99.2 on with a New Tab, 111.8 and 116.1 with a simple page, no extra process. A refused connection showed one white frame of about 50 ms before our page with the setting on; an empty 404 does that in beta.6 too.
- **Videos in recordings (Windows).** `performance.captureVideos` adds `--disable-direct-composition-video-overlays`: the video is drawn with the page instead of in a layer of its own that recorders don't see. Decoding stays on the graphics card, and protected films stay black. YouTube at 1080p with the setting on and off: 720 and 734 MB, GPU 19.8 and 20.7 %, CPU 121 and 120 % of a core, the same power. On that computer (hybrid graphics) the video was in the recording both ways: the black box itself was never reproduced.
- **Minimized windows (Windows).** A minimized window sits at `-32000`, so `MonitorFromWindow` may name another monitor: `WM_NCCALCSIZE` asks for the monitor of the rectangle it was given. `relayout` does nothing while minimized (views of 0 x 0 came back black) and `rest_while_minimized` hides the views from the engine instead, so that it stops drawing. Measured minimized: 96.7 MB (beta.6: 96.5), 0 % GPU, no dedicated memory. After the restore the page is there in the first frame, 50 to 124 ms sooner than in beta.6. The black window needs a second monitor to the left and was never reproduced: `maximized_area` and its tests cover the negative coordinates.
- **Two windows and the keyboard (Windows).** `WM_ACTIVATE` and `Focused(true)` reach `on_window_focused` late, through the event loop, and `MoveFocus` in a window that is no longer active activates it again. With a notice of each window in the queue they took the focus from each other without end: a private window opened by the accessibility interface (UI Automation, `Invoke`) stayed black and both stopped answering (1,530 of 1,535 calls were for the inactive window). `platform::is_active` asks first. Opening the window without focus did not help, and a delay only hides it. A click never showed it: use `Invoke` to test.
- **Search in Settings.** `settings_search.js` is pure and has its own test (`tests/settings_search.rs`). The index is read from the inert `<template>`s of the sections, exists only while the field has text, and never mounts a section. New rows are found without extra work; words that are not on the screen go in `data-search` (locale keys).
- **Names of downloads.** `name_in_disposition` reads bytes first (`text_of`: UTF-8, else Latin-1, and a letter cut in half only loses itself) and undoes `%C3%A9` in a plain `filename` **before** the name is cut: cutting first left halves of letters (`\u{fffd}`). libsoup replaces the letters of a raw Latin-1 header before WebKit tells us (seen in the bytes it hands over), so on Linux they are lost: each group becomes `_`, and a name with no letter left takes the one of the address. On Windows the engine's own name is used then.
- **Maximized after an update.** `Session::maximized` is written only for an update restart, as `restart` is, and `Views::new` applies it after the window hooks and before the first view. A normal start still opens at 1280 x 820.
- **Languages.** `i18n::locale` keeps one parsed language; English is unpacked for a missing key only. A new language needs its JSON, one line in `i18n::LOCALES` and `build.rs`, a flag in `welcome.js`, the names in `gunwale.desktop`, `usage_texts` in `build_app.sh` and a comment in `release-notes.md`. The parity checks read the folder, so they need no change. `MB.plural` and `MB.percent` in `common.js` know the forms of each language; every "…One" text carries `{count}`, because French uses it for zero too.
- **`Intl` costs memory.** Writing "80 %" through `toLocaleString` left 2 to 4 MB in the page's process on Linux, also after the tab closed (Settings, private memory, 4 pairs). Plain numbers and dates don't show such a cost. Don't call it with a `style` in the top bar or Settings.
- **Pasting a long text.** Measured from `Ctrl+V` until the text shows and the page answers. Nothing of ours is in that path: no page script follows what is written (a test in `webview.rs` keeps it so), the hiding rules are one style sheet put in once, and `Ctrl+V` goes straight to the engine. Real Gemini on Windows with a page of 1 MB of HTML: 1.9 s, 1.8 without our scripts, 2.4 in a bare WebView2, 2.5 in Edge; an article of 2 MB holds the tab for over 60 s in Edge too. What takes the time is the HTML that a copy from a site carries: as plain text the same article took about 0.2 s. On Linux the 292 `:has()` rules of Gemini's own style sheet add to it (300 KB of plain text: 3.6 s in Gunwale and in a bare WebKitGTK window, 0.5 s without those rules). A tab frozen for 12 s took 486 ms instead of 436 (100 KB copied from a page, real Gemini, two runs each, Chromium here; WebView2's `TrySuspend` was not measured, nor a signed-in account or a long chat). Address bar and `Ctrl+K`: 32 to 60 ms up to 1 MB, because the text is cut at 16,384 characters. Google serves two editors, Quill and a newer one that takes 0.33 s, so look at which one a measurement got.
- **Hiding rules are one CSS rule each.** All selectors were joined in one rule, and an engine drops a whole rule when it can't read one selector: with the Full lists, nothing was hidden on 9 of 15 known sites (YouTube, Google, Reddit, X) in beta.6 too. `format_cosmetic_css` writes a rule per selector, and `is_plain_css` first removes what only a script can apply (`:has-text()`, `:upward()`, `:style()`, `:remove()`) or what is not closed, before the limit of 200 is counted. Don't join them in one `:is()`: the engine would try it on every element. Linux, private memory with the Full lists and one page: 98.3 MB before, 98.1 after (median of 3).

## v1.0.0-beta.7.1 notes

- **Websites whose name starts like ours.** On Windows our pages load as `https://<scheme>.<host>`, so `<scheme>.netlify.app` or `<scheme>.com` was taken for an internal page. `protocol::split_internal` accepts that form only for `known_hosts()`, compared whole (a port or a user name makes it a website). A page that doesn't exist loads as `https://<scheme>.<host>.invalid`, a reserved ending: without it `<scheme>://app` would open a real website. `MB.isInternal` gets the same list in `MB.meta.hosts`.
- **The scheme is registered only in our own views.** wry asks WebView2 for every request to `https://<scheme>.*` and always answers it, so a correct `split_internal` alone still gave "not found". Don't register it in the views of websites. The navigation handler goes on refusing our known hosts there.

## v1.0.0-beta.8 notes

- **Uninstall without administrator rights.** The installer and the uninstaller run as the person (`asInvoker`); only an installation for everyone asks. `MULTIUSER_EXECUTIONLEVEL Highest` made Windows ask every administrator, and `CreateProcess` from the browser failed with 740. Settings > Uninstall removes only the copy that is running. Test with `python packaging/windows/test_installer.py <makensis> <exe>`: it uses an identity of its own.
- **Private windows.** `IpcMessage::allowed_in_private` is one exhaustive match: a new command has to choose a side. A refused one answers `privateRefused`, and rows that can't work there carry `data-private="no"`.
- **Links.** `decide_navigation` answers for links with the middle button, `Ctrl` and `Shift` on the 3 systems. A link opens behind the page (`focusNewTab` off); tabs that sites open keep their own setting.
- **Keys.** The engine shows each key to `keys::command` before the page (`watch_keys`). Keys that edit text, AltGr and keys of the system are refused (`refusal`). Letters go by the physical key when the layout has no Latin ones. Text with a shortcut uses `{ctrl}` or `data-keys`, never a key written by hand. `AcceleratorKeyPressed` doesn't fire for keys sent through DevTools: test with real ones.
- **Settings.** `Config` reads each value by itself (`read_over`): an unknown one is left out alone. **Beta.7.1 and older lose every setting when they meet a value they don't know**, so an existing choice never changes its name in JSON. A file that can't be read is moved aside (`set_aside`), never overwritten. The page sends `edit` with each save (`MB.saver`), and an answer to an older edit changes nothing.
- **A page left for another kind of page** stays on the screen until the next is drawn (`leave_page`, `show_over`, `Views::hand_over`, `Layout::covered`). The error page is the exception: it replaces the failed view at once.
- **What was typed.** The page says once that something was typed, never what. The tab then sleeps only when `unsaved_probe` says that nothing would be lost; no answer in 400 ms counts as unsaved.
- **Memory.** A window minimized for 30 s: `rest_deeply`. An optional limit of awake tabs and shorter waits under memory pressure (`memory.rs`, asked in the check that ran every 30 s anyway). Our copy of the blocker's rules leaves memory after a minute on WebKit. `--process-per-site` is a choice (`share_sites`). The private bytes don't change with `rest_deeply`: say so when you quote the working set.
- **Measured and rejected for memory (Windows).** `--disable-direct-composition` (32 MB less, but the processor draws), low-end device mode, simulated memory pressure (1 to 3 MB), views of 1 x 1 for hidden tabs, `HeapCompact`, the features that drop hidden frames: no gain or a cost for the eye.
- **Hooks of other programs (Windows).** `platform::keep_hooks_out` refuses their DLLs (`ProcessExtensionPointDisablePolicy`), as Chromium does: one of them (Nahimic, from sound software) ended 1 start in 180 with a stack overflow. It has to run before the first window.
- **The window of the event loop (Windows).** `tao` gets its events through a window that nobody sees. A program that asks *every* window to close destroyed it, and the browser stayed in memory with none: `keep_event_window` refuses that message there.
- **A timer while the handler works (Windows).** `tao` 0.38 calls `poll()` for its timer without asking whether our handler is at work, and WebView2 lets messages through while it waits: a panic at `runner.rs:246`, seen in daily use with beta.7.1. `Handling` marks the time of the handler, and the hook of `keep_event_window` keeps the message until it is over. Look at this again when `tao` changes.
- **Measure each state in the order of the older measurements.** Tabs put to sleep after 45 s minimized looked 20% lighter: it was `rest_deeply`, not the sleep. With real websites this version takes 3 to 5% more, about 3 MB of private bytes a page, all of it from the hiding rules by name (equal with the blocker off). Reading the classes with `getAttribute` instead of `classList` changed nothing.
- **A cursor that blinks is work.** Two pictures of the bar a second kept the graphics card awake in an idle window: `blinkAgain` stops the blinking after 5 s (`caret-animation: manual`). Look at `gpu_pct` of an idle New Tab after a change to the bar: it is 0.00.
- **A smooth animation is drawn as often as the screen can.** At 240 Hz the spinner and the 2 px bar took a quarter of a core while a page loaded (225 ms a second, now 75). They move in 30 steps a second: `steps()`, and `linear()` for the bar (`LOADING_CURVE`). Windows counts CPU time in ticks of 15.6 ms and gave anything from 0 to 350 for the same thing: measure short work with `QueryProcessCycleTime`.
- **No back/forward cache (Windows).** `--enable-features=BackForwardCache` makes Back take 3 ms instead of 60 to 1,100, but WebView2 159 delivers no `postMessage` of a page that comes from memory: no Escape, no word about typed text, no logins, no `pageDrawn`.
- **The engine keeps what is typed in our pages (Windows).** WebView2 takes them for websites and writes to `Web Data`, whatever `autocomplete="off"` says. `one-time-code` is what it never stores: `keepToOurselves` puts it on every field. `forget_own_pages` removes the old rows once, before the engine starts.
- **Clearing data.** `ClearKinds` goes to the engine too. Permission answers aren't browsing data for WebView2: they are reset one by one. `secure_delete` and `VACUUM` on our side. A question that the database can't answer comes back as `Answer::Failed`, never as silence.
- **Hiding rules by name.** Rules for a class or an id go only to pages that have it (at most 3,000), through a constructed style sheet (`page_scripts::style`): a site's CSP stops a `<style>` element. The names are asked later when the blocker isn't ready: never wait on the window's thread.
- **Calls.** With the default settings calls connect, and `webrtcIpProtection` only takes the local addresses out of what a page learns. `webrtcRelayOnly` (off; on in *Strict* and in private windows) sends them through a relay only (`iceTransportPolicy`), which stops calls on most services: never tie it to another switch again. On Linux `webrtcIpProtection` turns WebRTC off in the engine, and Settings says so in a row of its own.
- **Protections of an open page.** A view keeps the scripts it was made with. After a change of a protection the tab is in `old_protections`, and the next reload or address gives it a new view (`renew_view`).
- **Downloads.** `Part` files are named by `name_key` (case doesn't count on Windows and macOS). A file that appeared under the name meanwhile is never replaced. A pause can come while the download waits for the server: a server that hung up then means a new start, not an error.
- **Copied passwords.** `platform::copy_secret` marks them so that clipboard histories leave them out. They go when the browser closes, too.
- **macOS.** Without an Edit menu `Cmd+C` and `Cmd+V` do nothing in a `wry` view: `macos_menu.rs` makes it. Nobody has tried it by hand yet, only the engine test on GitHub.
- **Double clicks.** A button in a row that acts goes through `MB.single` or `L.removeButton`: the second click landed on the next row.
- **Releases.** `check_tag.sh` stops a tag that isn't the version, and `release_version.sh` a version that isn't one: the jobs that build only see its answer. Actions are pinned by commit (Dependabot raises them), and what goes to people is built without a cache; `tests/workflows.rs` checks both. The tools of the AppImage are fixed by version and SHA-256.
- **Tests.** `any_text.rs` feeds odd text to every parser, `ui_texts.rs` finds texts that are asked for and don't exist, `themes.rs` checks contrast, `link_preview.rs` the address in the corner. `benchmarks/tabs_bench.py` measures tabs on Linux and macOS.

### Second half of beta.8

- **Disk.** What looked like 18 to 20 MB/s is YouTube saving 47 MB for offline use (Service Worker) at the first visit of a profile; Edge writes the same. Windows counts the pipe between a page and the graphics process as I/O of a process too: 2 to 5 MB/s with a busy page, and no disk. Look at `EBWebView` file by file before blaming the browser. What was ours: a page that changes its title wrote SQLite 188 times a second, `session.json` was written without a change, statistics every 15 s (now 60).
- **The open sidebar** (`drawer.rs`). The page keeps its size: the top bar has drawn the whole sidebar under it and the part of the page over it is cut away (`SetWindowRgn`), a little more with each picture. A layered child window needs the `supportedOS` line of the manifest.
- **The card of a tab.** The memory is the private bytes of the process of the page, `shared` when it has more than one tab. Pictures are 320 x 180, at most 1 MB for all of them, and only in memory.
- **New Tab presets and themes.** `newtab.js` compares the settings with each preset, so a card is marked by itself. `data-shown-for` hides what doesn't apply. `MB.THEME_PREVIEW` draws the small browsers of Settings and of the welcome page.
- **Windows of sites.** `window.open` only takes websites and `about:blank`; the title starts with the host. Rights are of the view and not of the address. A port or a user name makes an address a website.
- **An imported file** changes nothing until the person has seen `import_preview` and says yes. Scripts come in turned off.
- **Passwords as CSV, since beta.8:** a password that starts like a formula gets the `'` too, with a notice in the page, and loses it when imported here.
- **A wrong certificate** never offers the way on over HTTP. Addresses go to the log through `navigation::redact_url_for_log`.
- **Lists of the engine (Windows).** An iterator doesn't hold the list it came from: keep the list until the end (`memory_of_page`). WebView2 158 read memory that was gone and ended the browser, 159 only had luck. The engine test on GitHub found it: read its log, it doesn't decide the build.
- **The helper of an update** takes `--apply-update <plan> <program>` and reads only the plan of this profile. Without the third word the browser just opens: `test_installer.py` waited for it for an hour. A step of the CI that starts a program needs a limit of time.
- **Several normal windows.** They share `WebContext`, the engine object and the storage. `session.json` has the first window as before and the others in `windows`, so an older version still reads it. What one changes goes to the others as `News`. Only the one that `leads()` looks for updates. A window that closes while others stay doesn't come back; the last one does, and so do all of them after an update or a sudden end. Tags of the storage start at `number << 32`, or a window would take the answers of another. A download is shown by the window that runs it; in the others its stored row says `elsewhere` and has no buttons, and `News::Downloads` makes them read the list again. `end_downloads` stores the end of what a closing window cut off: without it the others showed "Waiting for the server…" for good. On Linux the engine goes on with a file after its window closed, while another is open (`DOWNLOADS_GO_ON`): its end goes from the engine's hook to the stored list (`gone`).

### Installed sites (`webapps.rs`)

- **A window and nothing more.** `--app=<id>` reaches the running copy like any launch, and `open_app` in `main.rs` makes a `Browser` with `app` set: one page, the engine and the profile of the others. Nothing runs while it is closed. It is not in `session.json`, never `leads()`, and `is_normal()` is false for it: ask that, not `!is_private()`, when something belongs to a window with tabs.
- **Its bar shows the name that the person gave**, never the title of the page, and the address as soon as the page is of another origin (`WebApp::stranger`). A page could write any address into its title.
- **Everything else opens in a normal window:** `open_tab` and `open_behind` go through `open_outside`.
- **Sleep.** Minimized, its tab counts as one in the background (`rest_app`), so the Memory Saver has no second set of rules.
- **Only Windows makes shortcuts yet** (`platform::SITE_SHORTCUTS`); the window itself works on the three systems. Not there yet: the manifest of the site (name, start address, icons), `beforeinstallprompt`, a button of its own in the taskbar. Removing the browser from the settings of Windows leaves the shortcuts behind; the one in Settings takes them with it.

### Time Machine

- **It only reads.** `capture.js` runs once, in a world of its own that the page can't see, 4 s after the page settled and when nobody writes or scrolls (at most 20 s later). No observer, no hook, no script at the start of a page. 12 to 70 ms on 8 real sites.
- **Files** come from the engine (`page_files`): `Page.getResourceContent` on Windows, MHTML on Linux, a web archive on macOS. Chromium holds them back for a page that isn't on the screen, without an answer or an error: `Page.setWebLifecycleState` first. It also forgets some pictures that it still shows: they stay out. Loading them again (`Network.loadNetworkResource`) let a page make us ask any address, also of this computer. After 8 s the snapshot is written with what came.
- **What the page looked like.** `checkVisibility()` is false for `display: contents`, although its children show (all pictures of the BBC). Rules of linked sheets name attributes that the script can't know: `typeof`, `rel`, `data-*` and `aria-*` stay. Pictures can be named in a variable of the `style` attribute (g1).
- **Never saved:** private windows, pages with a visible password or card field, addresses of sign-in and payment pages, the person's list, and values of fields. Keys in addresses go (`address::clean`).
- **The saved page** is served from `/view/<id>` with its own CSP (`sandbox allow-same-origin`, no scripts, nothing from the network) in a frame. Links there have `data-to`: the page opens them.
- **One file, one thread.** `timemachine.sqlite3` doesn't exist before the first snapshot. All of it runs on the thread of `library.rs`, which gives way to the others (`platform::give_way`) and ends when nothing is asked. A part (SHA-256) is kept once. `secure_delete` is on, and clearing removes the file.
- **Comparing with the page now** always loads it again in a muted tab behind, which closes by itself: an open tab can be hours old.

### Corrections from people's reports

- **Protected films (Windows).** Never pass `--disable-component-update`: with it the engine doesn't register the Widevine that Windows already has in the engine's folder, and Netflix answers `D7701-1003`. `--component-updater=initial-delay=31536000,disable-pings` stops the downloads and the reports, and keeps Widevine. WebKitGTK of the distributions has no protected playback at all, and WebKit on macOS has FairPlay and no Widevine.
- **Downloads of the engine (Windows, `windows_downloads.rs`).** The announcement stays open (`Offer`) until it is known who writes the file: many links work once, or only for the request that the page sent. WebView2 never tells the end of a program (`.exe`, `.msi`) with SmartScreen off: it waits for the "Keep" of its own window. The file is whole once it can be opened for us alone. An antivirus can take the file away right then, and the engine goes on saying that it runs: `is_gone` ends such a download (after a minute when no look had seen the file, because the engine begins under a name of its own), and `save_error` names another program as the cause. To try it, hold or remove the `.gwpart` of a harmless file: a made-up program with random bytes behind it sets Defender off. The getters of a download freeze when its view ends though the file goes on, so a view with a download is parked and not dropped. A lost connection is tried again up to 5 times by the engine and comes through `DownloadStarting` once more; dropping the old operation object cuts the new one off. One `DownloadStarting` handler for each view: two held the file. An announcement that comes interrupted, with 0 bytes and known to nobody (`Arrival::Dead`), is a file that the server refused: ours asks for it again, to say why. A file that is whole is never deleted, whatever goes wrong after it: it gets the next free name, or stays a `.gwpart`. The names of running downloads belong to all windows (`RESERVED_NAMES`), and a `.gwpart` takes its name too: a normal and a private window wrote to the same file. `Downloads::start_at` has the last word on the path, also after the save dialog: use the one it returns. A private window that is killed leaves its unfinished file behind. A list of them in its folder, for the next start to remove, was tried and taken out: that file can be whole and only wait for its name, and in the temporary folder of Linux somebody else can write such a list. The list of a session forgets only downloads that are over: with 64 at once the first 14 were cancelled without a word. `refuse` cancels the operation as well: `SetCancel` alone is lost when the view closes in the same moment (a tab that was only opened for a file), and the engine writes its copy to the end (`<guid>.tmp`).
- **Frames of ads (Windows).** WebView2 calls the page of a frame `DOCUMENT`, as the page of the tab, so the blocker let every frame of an ad through. Only `FrameNavigationStarting` tells them apart; it comes first, for nested frames and redirects too. `SetCancel` there doesn't stop the request, so `WebResourceRequested` answers 403 for it as well. A cancelled frame has no process and no `load` event of its own; the `load` of the page still comes.
- **Windows that a site opens by itself (Windows).** The blocker of pop-ups of Chromium is off in WebView2: `IsUserInitiated` is left to the program. `ExecuteScript` gives the page a gesture for 5 s, so a script of ours at the load made every window look asked for: `Gestures` compares it with the clicks and keys that the page tells of (`pageUsed`, now for as long as the page lives). A page isn't told of a click in one of its frames, nor of the pointer over a frame of another site, and Google's sign-in button is one: that the frame gets the focus counts (`left`). A script can give it the focus too, but then no microtask runs between two listeners, as one does after a real click (measured in both kinds of frames). What still gets through is a frame of another site that takes the focus itself. The other way round, a click in a frame that the page itself had given the focus isn't told, because nothing moves then: a window that the page opens after it can be refused, and the shield offers it. The parts of the page script share one closure (`page_script`), and so their names: one that two of them used made every click in a frame go unnoticed. Whether a window needs a click has nothing to do with the blocker (`opens_windows`). WebKitGTK refuses them itself, and on macOS a preference makes WebKit do it.
- **Google's sign-in.** "This browser or app may not be secure" came from our protection against fingerprints (*Strict*, and every private window), not from the user agent. With an address that doesn't exist Google refused 4 of 4 with it and 0 of 5 without it. `SIGN_IN_OF_GOOGLE` leaves that page out while it is the page of the tab or window (a frame of it in another site is not), and the script itself looks where it is: a view keeps its scripts from site to site. `navigator.plugins` is never emptied: every browser with a PDF viewer gives the same five names, and an empty list is what sites look for in a program without a person. The engine itself says "Google Chrome" to `accounts.google.com` and `youtube.com`, in Edge and in a bare WebView2 too: never touch the user agent or the client hints. After some 15 tries in half an hour Google asks for a captcha, and then no answer means anything: leave minutes between them. An account can still be refused, because Google doesn't support its sign-in in WebView2.
- **Signing in with a window.** A sized `window.open` keeps `window.opener`, `postMessage` and the cookies, as in Edge (tried with two sites of our own, in *Strict* and in private windows too). Without a size it is a tab here and the site gets `null`, so a site that waits for an answer from it never gets one.
- **Filter lists (`filter_lists.rs`).** The address of uBlock's list has to be the whole one: the first gave 1 part of 11. A list that fails keeps its last copy, is named with its reason and asked for again after 5 minutes, 10, up to a day. `MB_LIST_SERVER` in debug builds serves them from another address. An answer that doesn't look like a list never replaces one.
- **Ads in YouTube videos (`video_ads.rs`).** They come from the servers of the videos: no list can stop them. The script changes `JSON.parse` and `Response.json` only on YouTube and in its players, and leaves alone what only looks alike (`{"adPlacements":true}`): YouTube tests for that and then holds the video back. A change of the blocker is told to the open views, because a new view has no pages to go back to.
- **What was blocked leaves no box.** Pictures and frames are hidden by the address in their `src` (`page_scripts::hide_boxes`), 300 ms after the last one, never by their place.
- **Full screen (`fullscreen.rs`).** WebView2 only *says* that an element fills the page (`ContainsFullScreenElementChanged`): the window is ours to change, and nobody listened, so a video stayed under the tabs. `TabSignal::FullScreen` tells it now (WebKitGTK takes the window itself and leaves our bars; WKWebView does all of it in a window of its own). F11 was another mistake: `relayout` reads the size right after `set_fullscreen`, and Windows had just asked `WM_NCCALCSIZE` with the old `metrics.fullscreen`, so the page got 1920 x 1032 and, on the way back, 16 px too much. No second `Resized` comes when the frame is right. So always go through `platform::set_full_screen`, which tells the hooks first. A page's full screen ends with its tab, its address and any other tab in front; in a split it has the window alone (`Layout::alone`), and the split comes back. Chromium refuses it to a page without the keyboard ("not granted"). Measured on Windows with one monitor at 100 %; not tried by hand with several monitors, on Linux or on macOS.
- **Memory with few tabs (Windows).** Four real sites (YouTube, BBC, Wikipedia, GitHub) hold 156 MB of private working set 60 s after the last one opened (302 before `Cleanup`), 288 in beta.7.1, 955 in Chrome and 1,661 in Edge (README has the method). A program that says 700 or 800 MB for the same tabs counts private bytes or adds up the working sets: ask which one before looking for a leak. Our own process doesn't grow: 300 pages in a row leave it at 22 MB of private bytes, 120 snapshots of the Time Machine at 21 to 25. With every tab closed after 40 minutes of use some 225 MB stay, more than half of them in the engine's graphics process. `share_sites` stays off: a hidden tab in the process of the visible one can't rest, so the RAM goes up (four tabs of YouTube: 395 MB, 599 with it) although the private bytes go down (1,113 and 874).
- **AppImage.** The engine and OpenSSL 3 come from the system. Without them the loader ends before `main`, so only `AppRun` can say anything. Fedora 45 and Arch have OpenSSL 4 as usual: the package of version 3 has to be named.
- **Memory given back (Windows).** 20 s after the last use, `Cleanup` empties the working set of our process, of the engine's browser, GPU and utility processes and of the top bar's (`give_memory_back`); never of a website's. Once for each time of use, at most once a minute, not while a page loads or plays, and with no timer left behind. All windows decide together (`Open::cleanup`), because the engine is one for all of them: else a window in the background could empty it under a video in another. It is the number of the Task Manager that falls. The private bytes stay the same: say so whenever you quote it.
- **A panel's page rests** 1 s after it was hidden (13 to 8 MB) and is dropped after 60 s, as before: dropped after 20 s, the next panel took 240 to 290 ms instead of 30. Wake it before it is shown or told something (`Overlay::wake`), and never let it rest while a panel is on its way: it says how tall it is before it is visible.
- **Rules that only name a host** (`||host^`, 100,000 of 159,000) are a sorted table of hashes (`HostTable`) and not rules of the matcher: 7.3 MB became 3.9. Exceptions still go through the matcher. `real_lists_block_as_in_the_matcher` compares every answer with the whole matcher: run it after a change there. The text of the lists is dropped before the matcher is built, so that compiling them peaks at some 12 MB of RAM and not at 40.
- **Measured and rejected for memory, second time (Windows).** `mimalloc` (62 MB of private bytes after the lists were compiled, 11 with the heap of Windows). The network service inside the browser process: 4 to 8 MB of private bytes less, and no RAM beyond the noise of 3 to 6 MB. The switches for the crash handler and the storage service changed nothing.
- **Comparing two builds.** A copied profile compiles its lists again (the key has the path of the file in it) and shows 40 MB for a second. Settle a profile for each build in a fixed folder and measure from the second start on.
- **Search in Settings.** Whole words come before parts of words: `ram` led to `enquadramento`. The words that people know and we don't use ("adblock", "antivirus", "tampermonkey") are in `settings.words`, and a test reads the rows from the page.
- **A green tick says nothing about the engine test.** Its step doesn't decide the build (`continue-on-error`), and a failure on macOS went unseen for four runs that way. Read its lines after every push, on the 3 systems: `gh run view <run> --job <job> --log | grep "engine:"`. That one was the test's own server: WebKit opens a connection ahead of the request, and a server that takes one at a time waited for it (a thread for each connection now). Let a check say what it saw, or the first explanation is a guess.

### Security round (audit of 2026-12-27)

- **Scripts of the person** go only into views of websites (`ViewKind::Web`), never by the address alone. Tokens of the page scripts are written by hand into the message: `JSON.stringify` on an object of ours calls a `toJSON` that the page can put on `Object.prototype`.
- **An update** comes only from the release pages of this repository (`is_release_page`) and over HTTPS. If the repository is renamed, old copies refuse the new address. `--apply-update` never starts the program that its command line names when the plan is refused. The file stays open (`update_install::hold`) between the check of its SHA-256 and its use. A signature made offline is still missing: the design is in `design.md`.
- **Programs of the system by their whole path** (`explorer.exe`, `pkexec`, `dpkg-query`, `/usr/bin/open`); `xdg-open` stays by name. On Windows DLLs come only from System32: `platform::search_only_the_system` is the first line of `main`, and `/DEPENDENTLOADFLAG` covers what is loaded before it (`tests/windows_program.rs` reads it from the file). In NSIS `RMDir /r` follows junctions and `rd /s /q` doesn't.
- **Requests of the browser itself** go through `outside.rs`, which checks the address after DNS and each redirect. Don't call `ureq` for an address from a page in any other way.
- **Permissions** are kept for one whole origin (scheme, host and port), not for a host. WebKitGTK doesn't say which frame asks, and refuses the frames of other sites by itself. Private windows refuse them all.
- **Downloads.** A program is shown in its folder, not opened (`downloads::runs`; on Linux always), and one that the engine refused as dangerous is never fetched by our own engine.
- **Vault.** A new key goes to an open keyring first and never through the disk. Without one it stays in the `0600` file, and the page of the passwords says so (always on macOS: without a paid signature the Keychain would ask at each update). A page of ours gets a password only when the person asks for that one, and the vault closes after 5 minutes (`VAULT_REST`). Factory reset erases it also when it was never opened.
- **A copied password** goes at the end of the program too: on Linux the last step waits up to 300 ms for the clipboard to be ours again.
- **Private windows on Linux** keep the profile in memory. The empty file `WebKitCache` is there so that the engine can't make its folder.
- **The warning about HTTP** takes "Continue" only for the address that the browser itself showed (`https_warnings`): any page can open our page with another one.
- **Text from outside has limits** before it is parsed: lists of an imported file, sides of a wallpaper, attributes and files of a snapshot (`MOST_REST`, `MOST_OF_A_PAGE`), the selected text.
- **Left open, on purpose.** Windows that a site opens on Windows are the engine's own: our blocker and our answers to permissions don't reach them, the engine asks the person itself. Making our own needs a try on a real Windows with sign-ins. The system's password before showing a saved one (Windows Hello, Touch ID) waits for the same.

## Microsoft Store package

- **One feature, `store`.** `branding::FROM_STORE` turns off the updates (check, helper, staged version, card), the in-app uninstaller (the registry could lead it to a copy from GitHub) and the start without administrator rights. The pages read `MB.meta.fromStore`; rows with `data-store="yes|no"` are removed before the search index sees them. Only `make_msix.ps1` and `store.yml` compile with it: a copy without a package would never update.
- **Profile in `LocalState`.** Windows redirects only *new* files of a packaged program under `AppData` and changes the existing ones in place. Next to the profile of a copy from GitHub, the SQLite file and its journal would end in two folders. So a Store copy starts with its own empty profile, and removing the package deletes it.
- **Start with Windows** is the `StartupTask` of the manifest (`platform/package.rs`), because the `Run` key of a package is private to it.
- **Package version.** Four numbers, the last always 0, each higher than the one before: beta.N.M is `300 + 10 N + M`: beta.7.1 is `1.0.371.0`, beta.8 `1.0.380.0`, rc.1 `1.0.610.0`, 1.0.0 `1.0.900.0`, 1.0.1 `1.0.1900.0`. beta.7 went out as `1.0.307.0`.
- **Pictures.** `packaging/windows/Assets`: the tiles are `ship-mark.svg` on the blue of the manifest, `targetsize-*` are the pictures of `gunwale.ico`. `tests/store_package.rs` checks sizes, names and identity.

## Git, Commits & PRs
- Never include "Generated by Claude Code", "Co-Authored-By: Claude", or any other AI attribution/footer in commit messages, pull request descriptions, or GitHub issue/PR comments.
