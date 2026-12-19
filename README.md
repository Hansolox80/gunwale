# mBrowser

> Provisional name. A calm, lightweight desktop browser that respects your memory.

mBrowser is an open-source (MIT) web browser written in Rust. Instead of shipping
its own copy of Chromium, it uses the web engine already on your system
(WebView2 on Windows, WebKitGTK on Linux, WebKit on macOS) and wraps it in a
minimalist dark interface built with plain HTML, CSS and JavaScript.

## Highlights

- **Memory Saver.** Tabs you haven't used for a while (5 min to 1 h, or never) go to
  sleep: their page is unloaded and its memory released. Click a sleeping tab and
  it comes back instantly. Restored sessions open with every tab asleep.
- **One shared profile.** All tabs share the same engine profile, cache and cookies
  instead of multiplying memory per tab.
- **Clean dark UI.** Standard or Compact layout, accent color presets plus a free
  color picker, Sharp / Balanced / Rounded corners, Comfortable / Compact density.
- **Smart address bar.** Knows `example.com`, `localhost:3000`, `127.0.0.1:8080` and
  internal pages, and searches everything else with DuckDuckGo, Google, Brave
  Search, Startpage or your own search address.
- **Built-in Ad & Tracker Blocker** (first version: blocks known ad and tracking sites).
- **No telemetry, no background preloading, no Electron, no Node.js.**

## Running

```sh
cargo run            # debug build, developer tools enabled
cargo run --release  # optimised build
```

### System requirements

| OS      | What you need |
|---------|---------------|
| Windows | Windows 10/11 with the [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) (preinstalled on Windows 11). |
| Linux   | `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev` (Debian/Ubuntu) or the equivalent `webkit2gtk4.1-devel` packages on Fedora. |
| macOS   | macOS 11+ (WKWebView is built in). |

Rust 1.85 or newer (edition 2024).

## Keyboard shortcuts

These work everywhere, including while a website has focus (use <kbd>Cmd</kbd> instead of <kbd>Ctrl</kbd> on macOS).

| Shortcut | Action |
|----------|--------|
| <kbd>Ctrl</kbd>+<kbd>T</kbd> | New tab |
| <kbd>Ctrl</kbd>+<kbd>W</kbd> | Close tab |
| <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> | Reopen closed tab |
| <kbd>Ctrl</kbd>+<kbd>L</kbd> | Focus the address bar |
| <kbd>Ctrl</kbd>+<kbd>R</kbd> / <kbd>F5</kbd> | Reload |
| <kbd>Ctrl</kbd>+<kbd>Tab</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Tab</kbd> | Next / previous tab |
| <kbd>Ctrl</kbd>+<kbd>1</kbd> … <kbd>8</kbd> | Go to tab 1 … 8 |
| <kbd>Ctrl</kbd>+<kbd>9</kbd> | Go to the last tab |
| <kbd>Alt</kbd>+<kbd>←</kbd> / <kbd>Alt</kbd>+<kbd>→</kbd> | Back / forward |
| <kbd>Ctrl</kbd>+<kbd>,</kbd> | Settings |
| <kbd>F11</kbd> | Fullscreen |

Right-click a tab for Duplicate, Pin / Unpin, Put Tab to Sleep, Close and Close Other Tabs.
Middle-click closes a tab; double-click empty space in the tab bar opens one.

## Where your data lives

Preferences (`config.json`) and the last session (`session.json`) are stored in your
system's standard configuration folder (for example `~/.config/mbrowser` on Linux,
`%APPDATA%\mBrowser Project\mBrowser\config` on Windows). Both are written
atomically, so a crash can't corrupt them. The web profile (cookies, cache) lives in
the matching local data folder.

## Project layout

See [`CLAUDE.md`](CLAUDE.md) for the architecture, security model and conventions.

## Development

```sh
cargo check
cargo clippy --all-targets
cargo test
RUST_LOG=debug cargo run
```

## License

[MIT](LICENSE)
