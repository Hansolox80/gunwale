# Design guide

How to keep the browser's look and feel consistent as it changes. Everything here describes the current code. When you change the design, change the code and this file together.

Sources of truth: `VERSIONING.md` (channels **Harbor** / **Open Sea**, codenames — current **1.0-b2 — Keel**), `ui/shared/tokens.css` (tokens & 10 themes + custom), `ui/chrome/styles.css` (top bar), `ui/chrome/ntp.js` (New Tab page), `ui/pages/pages.css`, `ui/pages/error.css` (open-canvas native error page), and `ui/pages/lists.js` (internal pages & modals), `ui/overlay/overlay.css` (popovers, Downloads popover, native context menus, login popups, find bar, suggestions), `ui/locales/en.json` + `ui/locales/pt-BR.json` (all text, 1,074 keys, 100% key parity), `src/config.rs` (`Appearance`, `Theme`).

## 1. Principles

1. **Calm and precise.** Minimal, dark, uncluttered. Think Linear, Arc, Zen. If a screen feels crowded, remove something instead of shrinking it.
2. **Cheap to draw.** Memory is the product's first goal. No `backdrop-filter` blur, no heavy shadows, no web fonts, no animated gradients, no images when CSS or inline SVG will do.
3. **Tokens, not values.** Never write a color, radius, or font size by hand. Use a token. If none fits, add a token.
4. **Familiar words.** Use common browser terms. No engineering jargon in the UI (no "IPC", "heap", "WebView", engine flags, allocator names).
5. **Customizable by design.** Accent, corner style, layout and density must keep working on every new surface.

## 2. Design tokens (`ui/shared/tokens.css`)

All tokens live on `:root` (`default-dark` default) and are overridden per theme on `:root[data-theme="..."]` (`default-dark`, `oled-black`, `graphite`, `midnight`, `nord-dark`, `clean-light`, `catppuccin-mocha`, `tokyo-night`, `rose-pine`, `warm-charcoal`, `custom`) with zero extra memory cost. Private Browsing windows add `data-private="true"` and use `--private-chrome`, `--private-tint`, `--private-bg`, and `--private-border`. Modals use `--scrim` (solid alpha scrim, never `backdrop-filter`).

### Color

| Token | Value | Use |
|-------|-------|-----|
| `--bg-chrome` | `#0e1116` | Top bar background |
| `--bg-page` | `#0b0e13` | Internal page viewport background |
| `--bg-sidebar` | `#101318` | Settings sidebar background |
| `--bg-surface` | `#13171f` | Cards, modals, Quick Link tiles |
| `--bg-input` | `#141820` | Omnibox, search pill, text fields |
| `--bg-card-inset` | `#10141b` | Inner metrics sub-card (About) and segmented tracks |
| `--bg-elevated` | `#1b2029` | Active tab, active sidebar item, badges |
| `--bg-hover` | `#1c222d` | Hover state |
| `--bg-active` | `#242b38` | Pressed state, switch track |
| `--bg-ambient-glow` | static radial gradient | Subtle atmospheric viewport backdrop (`newtab`, `welcome`, `about`; 0% idle GPU) |
| `--border-subtle` | `rgba(255,255,255,.07)` | Default hairline borders and dividers |
| `--border-strong` | `rgba(255,255,255,.14)` | Hovered borders |
| `--text-primary` | `#eef1f6` | Main text |
| `--text-secondary` | `#8b94a5` | Hints, inactive labels, icons |
| `--text-tertiary` | `#60697a` | Placeholders, section captions |
| `--accent` | `#5e8bff` | User-customizable highlight |
| `--accent-rgb` | `94, 139, 255` | For translucent tints: `rgba(var(--accent-rgb), .16)` |
| `--accent-soft` | accent at 16% | Icon backgrounds for internal pages |
| `--accent-contrast` | black or white | Text on top of the accent (computed for legibility) |
| `--warning` / `--danger` / `--success` | amber / red / green | Status only, never decoration |
| `--sleep-opacity`, `--sleep-dot` | `.5`, secondary text | Sleeping tabs |

Rules:
- Keep internal UI brand marks using the pure vector SVG ship mark `/assets/ship-mark.svg` (~1.6 KB, rendered via CSS `mask` on `.ship-mark` with `background-color: currentColor`) served immutably via `protocol.rs` for infinite HiDPI sharpness and automatic light/dark theme contrast (zero blue square box inside the UI; OS executable/taskbar/installers retain `gunwale.ico` / `gunwale-*.png`).
- Default Quick Links (`Wikipedia`, `GitHub`, `YouTube`, `Hacker News`) use embedded immutable SVG icons (`/assets/ql/*.svg`, < 800 B each, 0 KB dynamic RAM, zero network). User-added Quick Links never fetch in the background; they display a monogram until the site is visited, then automatically resolve from the local SQLite favicon cache (`www.`-tolerant origin lookup).
- Text on `--bg-surface` or darker uses `--text-primary` or `--text-secondary`. Keep body text at 4.5:1 contrast or better.
- The accent marks **one thing at a time**: focus, the selected control, the loading bar, an internal-page icon. Do not use it for large fills.
- For a tint of the accent use `--accent-rgb`, never a hard-coded hex, so a user's custom color flows through.
- Warning color is for the "not secure" lock. Danger is for destructive actions (clear data, reset).

### Shape

Radii are tokens that change with *Corner style* (`data-corners` on `<html>`):

| Token | Sharp | Balanced (default) | Rounded |
|-------|-------|--------------------|---------|
| `--radius-xs` | 1px | 3px | 5px |
| `--radius-sm` | 2px | 5px | 8px |
| `--radius` | 3px | 7px | 11px |
| `--radius-lg` | 4px | 10px | 14px |
| `--radius-xl` | 5px | 14px | 20px |
| `--radius-pill` | 4px | 999px | 999px |

Usage: tabs, buttons, inputs and the address bar use `--radius`. Cards use `--radius-lg`. The About card uses `--radius-xl`. Small badges inside tabs use `--radius-xs`. Never hard-code `border-radius`, or Sharp and Rounded will look broken on that element.

### Typography

- Font stack: `system-ui, -apple-system, "Segoe UI", Inter, sans-serif` (`--font-sans`). Monospace (`--font-mono`) only where it helps, such as code or addresses.
- Sizes: `--text-xs` 11px (captions, badges), `--text-sm` 12px (tab titles, hints), `--text-md` 13px (default), `--text-lg` 15px (new tab search). Page titles are 22px (settings, about) with weight 600 and `letter-spacing: -0.01em`.
- Section captions are 11px, weight 600, uppercase, `letter-spacing: .08em`, `--text-tertiary`.
- Numbers that change (counts, versions) use `font-variant-numeric: tabular-nums`.

### Motion (`ui/shared/motion.css`)

- Compositor-only motion: animate **exclusively `transform` and `opacity`** (plus lightweight color/border transitions). **Never** animate `width`, `height`, `top`, `left`, `margin`, `padding`, `box-shadow`, or `backdrop-filter`.
- Zero idle cost: never set permanent `will-change` and never run infinite idle animations (`0%` GPU idle).
- Curves: `--ease-out-expo: cubic-bezier(0.16, 1, 0.3, 1)` (entrances for drawers, modals, popovers, section switches), `--ease-standard: cubic-bezier(0.2, 0, 0, 1)` (switches, tabs, pills), `--ease-exit: cubic-bezier(0.4, 0, 1, 1)` (fast exits).
- Durations scale with `data-motion`: **Smooth** (`140ms` / `190ms` / `110ms`), **Snappy** (`75ms` / `105ms` / `65ms`), **Reduced** (`0ms`). Both `prefers-reduced-motion: reduce` and active **Energy Saver** (`data-energy-saver="true"`) disable transitions/animations globally.
- Reusable classes: `.mb-pop-enter`, `.mb-modal-enter`, `.mb-fade-enter`, `.mb-section-enter`, `.mb-tab-enter`, plus tactile `scale(0.97)` on `:active` buttons. Never start entrances from `scale(0)`.

### Focus

Interactive elements show `--focus-ring` (a 2px accent ring) with `:focus-visible`. Inputs use a 1px accent border plus a soft 3px halo. Never remove focus styling without replacing it.

## 3. Customization system

Settings change the UI by **setting CSS variables and data attributes on `<html>`**. This is done in one place, `MB.applyAppearance()` in `ui/shared/common.js`, and runs in the top bar and every internal page.

| Setting (config) | Applied as | Effect |
|------------------|------------|--------|
| `theme` | `data-theme="default-dark\|...\|warm-charcoal\|custom"` | Full color palette (10 curated presets + Custom Theme Studio) + native OS title bar (DWM/GTK/NSAppearance) |
| `customTheme` | inline `--bg-chrome`, `--bg-page`, `--bg-surface`, `--accent`, etc. | User-chosen base, surface, and accent colors with live contrast check + JSON import/export |
| `borderIntensity` | `data-borders="none\|subtle\|crisp"` | Adjusts border token contrast globally |
| `accentColor` | `--accent`, `--accent-rgb`, `--accent-contrast` | Highlights everywhere |
| `cornerStyle` | `data-corners="sharp\|balanced\|rounded"` | Radius tokens |
| `density` | `data-density="comfortable\|compact"` | Top bar sizes |
| `layout` | `data-layout="standard\|compact\|sidebar-left\|sidebar-right"` | Two-row bar, single-row bar, or collapsible/resizable vertical tab rail (`Ctrl+B`) |
| `tabStyle`, `tabWidth`, `closeButtonMode` | `data-tab-style`, `data-tab-width`, `data-close-mode` | Floating Pills / Classic / Minimal Underline; Dynamic / Compact / Wide; Always / Hover / Active |
| `omniboxStyle`, `omniboxAlign` | `data-omnibox-style`, `data-omnibox-align` | Full Width / Centered Compact; Left / Centered when unfocused |
| `uiFont`, `uiScale`, `motion` | `data-font`, `data-ui-scale`, `data-motion` | System/Sans/Geometric/Mono; 90–110%; Smooth (120ms) / Snappy (60ms) / Reduced (0ms) |
| `language` | `MB.setLocale(strings, meta)` + `/i18n.js` | Live UI translation (`en`, `pt-BR`) with no restart |
| `toolbarButtons`, `bookmarksBarMode`, `showMemoryIndicator` | Rust pushes state; JS toggles `hidden` | Modular toolbar buttons & bookmarks bar (`always` / `newTab` / `never`) |
| `newTab` (`NewTabPrefs`) | CSS vars + drawer toggles | Solid, 4 ambient CSS gradients, local wallpaper + dim, clock 12/24h, greeting, search, links 4/6/8 & shape, notes |

Rules for new UI:
- Style with tokens so every setting applies automatically.
- Need a new customization? Add the field to `Appearance` in `src/config.rs` (with `#[serde(default)]`), repair it in `Config::sanitize`, apply it in `MB.applyAppearance`, add a control in Settings, and add strings to `en.json`.
- Settings are saved immediately, with a short "Saved" toast. Do not add a Save button.

## 4. Layout

### Top bar (`ui/chrome/`)

The bar is its own web view at the top of the window. **Its height is decided in Rust** (`Appearance::chrome_height()`), and the CSS must match exactly:

| Layout | Density | Height | Rows |
|--------|---------|--------|------|
| Standard | Comfortable | 82px | tabs + `− □ ×` 40 + address 42 (includes 1px border) |
| Standard | Compact | 70px | 34 + 36 |
| Compact / Sidebar | Comfortable | 44px | one row (plus optional left/right vertical tab rail) |
| Compact / Sidebar | Compact | 38px | one row (plus optional left/right vertical tab rail) |

When the **bookmarks bar** is on, the bar grows by 30px (Comfortable) or 26px (Compact), from `Appearance::bookmarks_bar_height()`; the CSS variable `--bm-row-h` must match. If you change any number, change both `src/config.rs` and `ui/chrome/styles.css` (`--tab-row-h`, `--tool-row-h`, `--single-row-h`), and run the `chrome_heights_are_ordered` test. A mismatch causes a gap or clipped bar.

Controls: icon buttons are 30px (26px in compact density), with `--radius`, transparent until hover. Tabs are 200px wide by default and shrink to a 72px minimum; pinned tabs are an icon only.

Tab states, in order of visual weight:
1. **Active:** `--bg-surface` fill, subtle border, primary text.
2. **Inactive:** transparent, secondary text; hover uses `--bg-hover`.
3. **Playing sound:** a small speaker button (`.tab-audio`) appears; click to mute (`.muted`). Tabs that play sound never go to sleep.
4. **Dragging:** the dragged tab (`.dragging`) follows the pointer while the others stay put (`#tabs.reordering`). Only `transform` and `opacity` may animate.
5. **Sleeping:** title and icon at `--sleep-opacity`, plus a 6px `--sleep-dot` badge on the icon. Never hide a sleeping tab or change its width.
6. **Loading:** icon becomes a 12px accent spinner.

The progress bar is 2px, accent, at the bottom edge of the top bar, scaled with `transform`.

Tab icons show the site's **favicon**; the colored monogram is the fallback while it loads or when a site has none.

Address bar: `--bg-surface` field with a security icon on the left. On the right, small buttons appear only when relevant: **zoom badge** (when not 100%), **shield** (Ad & Tracker Blocker: `.active`, `.active.blocking` with the blocked count, `.paused` for a paused site) and the **star** (bookmark). Lock is secondary text, the "not secure" icon is `--warning`, and internal pages use the accent diamond. The New Tab page shows an empty address bar with the placeholder.

### Internal pages (`ui/pages/`)

- **New Tab:** centered calm column (`max-width: 640px`), static `--bg-ambient-glow` backdrop, transparent white ship mark + uppercase `GUNWALE` + dynamic version pill (`MB.meta.displayVersion`), full-pill `46px` search bar with `Ctrl+K`/`⌘K` keycap + live clear button (zero fake buttons), and `QUICK LINKS` grid (4/6/8 columns, rounded/square/circle shapes + dashed `Add shortcut` card). The default configuration keeps the corners completely clean (`hideCustomizeTrigger: true`); customization lives in `Settings → New Tab page` (or New Tab right-click menu). Hidden subtrees (customize drawer, notes, shortcut form, private info, context menu) are lazily mounted on first demand in `ui/chrome/ntp.js` to minimize cold-start DOM and V8 memory.
- **Welcome (`gunwale://welcome`):** unified `600px` elevated card with internal header (5 step pills + `Skip setup →`), 44×44 dark ship-mark tile, inline SVG language flags (`en`/`pt-BR`) with accent checkmark, and hairline footer (`Back` + `Next →`).
- **Settings:** fixed `220px` `--bg-sidebar` with flat ship mark + `Settings`, `720px` content column, unified grouped `.card` rows, and 3-column `.theme-grid` displaying pure-CSS miniature browser bar previews (`.tp-tabs`/`.tp-nav`) for all 10 curated themes + `Custom`.
  - **2-column sticky Live New Tab Mini-Preview (`Settings → New Tab page`):** `#newtab.section` expands to `max-width: 1080px` using `.ntp-settings-grid` (`minmax(420px, 1fr) minmax(320px, 410px)`, `24px` gap). The right `.ntp-settings-preview-col` sticks at `top: 24px` with a framed `16:10` `.ntp-preview-stage` that updates live with background mode (solid / 4 gradients / wallpaper + dim), clock, greeting, search bar, link columns & shape, and notes card, finished by a footer `Open New Tab` button.
- **About (`gunwale://about`):** centered `496px` elevated card with standalone vector `.ship-mark`, dynamic version/codename pill (`Version 1.0-b2 · Keel`), `--bg-card-inset` metrics sub-card with `1.5px` stroke icons, numeric pills, functional interactive `Memory Saver` toggle pill (`setMemorySaver`), MIT notice, and compact action pills (`Source code ↗`, `Settings`, `Statistics`, `Check for updates`).
- **Error (`gunwale://error`, `ui/pages/error.css`):** **open-canvas** layout directly on `--bg-page` with `--bg-ambient-glow` (no card box, zero Edge branding). Left-aligned column (`max-width: 520px`, `margin: min(17vh, 148px) auto 48px`, `padding: 0 24px`) containing:
  1. `64×64px` `1.5px`-stroke vector icon (broken-chain warning badge by default, plus `offline`, `cert` in `--warning`, `ad_redirect` in `--accent`, and `timeout`).
  2. `24px` semibold title (`-0.015em`) and `14px` `--text-secondary` subtitle with **bold `--text-primary` host** (`overflow-wrap: anywhere`).
  3. Actionable tips list (`error-tips-list`) with an inline accent link button expanding a `--bg-surface` proxy/DNS hint panel (`1px --border-subtle`, `10px` radius) and system network settings action.
  4. For ad/tracker click-redirects: an accent-left-ruled `.error-clean-block` showing the clean target host in `--font-mono` with primary *"Go straight to `{host}`"* + ghost one-time original-link bypass.
  5. Split action row (`.error-actions`, `justify-content: space-between`): `Retry` (`primary`, plus optional `Go back`) on the left, `Run diagnostics` (`outline`) on the right.
  6. Plain `11.5px` muted error code (`.error-code-plain`, no pill/border/box) beneath the actions, plus an on-demand `--bg-surface` `.error-diag-box` displaying real network reachability, DNS resolution, and TCP connect latency rows (`--success` / `--danger` icons).
- **Statistics (`gunwale://stats`):** 100% local dashboard (`Today | 7d | 30d | All`) rendered with zero chart libraries (pure lightweight SVG/CSS bars and proportional breakdowns, `tabular-nums`, 0% idle GPU): 4 Hero KPI cards, Privacy & Top 10 blocked domains, Daily activity + Time-of-day + Top 10 visited sites (with cached favicons) + Search engines, Performance & live Rust RAM, and Downloads speed/categories.
- **Native Context Menus & Login Popups (`ui/overlay/`):** Tab, Tab Group, Web Page (`ContextMenuRequested`), and New Tab right-click menus render in the shared `overlay` view (`0` extra WebViews) with `15px` `1.5px`-stroke vector icons, aligned shortcuts, cascading submenus, keyboard nav, and `120ms --ease-out-expo` entrance. Top-right Login Save/Update and 1-click Autofill cards reuse the same overlay with `180ms --ease-out-expo` entrance and explicit-click security.
- **History, Bookmarks, Downloads:** list pages sharing the Settings tab strip. Structure: `.list-page` > `.list-header` (title, `.list-search`, a `.btn.ghost` such as "Clear browsing data...") > `.list-group` with a `.list-group-title` (day) > `.list-card` of `.list-row`s (min height 46px, favicon, title, quiet detail, time on the right). Rows have hover actions, inline editing (`.editing`) and an empty state. Build new lists with the helpers in `ui/pages/lists.js`, not from scratch.

Spacing uses a 4px rhythm: 4, 6, 8, 10, 12, 14, 16, 18, 24, 26, 28, 40, 48. Prefer these values. Settings rows are `16px 18px` padded. Cards have a 1px `--border-subtle` and `--bg-surface`; do not nest cards inside cards.

## 5. Components

Reuse these classes from `pages.css` instead of making new ones.

| Component | Class | Notes |
|-----------|-------|-------|
| Button | `.btn` | 32px tall. Variants: `.primary` (accent fill), `.danger` (red text), `.ghost` (no border), `.confirm` (armed state) |
| Text field / select | `.field` | 34px tall, `--bg-surface`, accent border on focus. `.invalid` for errors |
| Toggle | `input.switch` | A checkbox styled as a 36x20 switch. Use for on/off settings |
| Segmented control | `.segmented` with radios | For 2 to 3 exclusive choices (Layout, Corners, Density) |
| Dropdown | `select.field` | For 4 or more choices |
| Setting row | `.setting` (+ `.text`, `.label`, `.hint`) | Label left, control right. `.hint` is secondary text; `.warn` and `.error` for status |
| Card | `.card` | Groups rows. Rows are separated by 1px dividers |
| Group caption | `.group-title` | Uppercase, tertiary |
| Swatch | `.swatch` | 24px accent preset |
| Theme swatch card | `.theme-grid`, `.theme-card` | Curated color-theme selector previewing the palette |
| Double-confirm modal | `.modal-backdrop`, `.modal` | 2-step confirmation for destructive actions (acknowledgement checkbox or typed confirmation word; solid `--scrim`, zero blur) |
| Code editor field | `textarea.field.code-field` | Monospace CSS/JS editor for per-site rules |
| Toast | `.toast` | Short confirmation, `visibility: hidden` when idle (0 GPU layers) |

Which control to use:
- On or off: **switch**.
- 2 to 3 mutually exclusive options that are easy to compare: **segmented**.
- 4 or more options or long labels: **select** (or `.theme-grid` for visual palettes).
- A destructive action (clear browsing data, delete bookmarks, reset settings, factory reset): a `.btn.danger` that opens a **2-step double-confirmation modal** (`.modal-backdrop` + `.modal` requiring explicit acknowledgement checkbox or typed confirmation word). Never use `alert`, `confirm` or `prompt`.
- A mode that depends on another setting: keep it visible but dim it with `data-requires` (`.disabled`), instead of hiding it.

Icons: inline SVG, 16x16 viewBox, `stroke: currentColor`, `1.5` stroke, round caps and joins, no fill (class `.icon`). Do not mix filled and outlined icons. Tab icons for ordinary sites are a colored monogram (first letter) with a stable hue from the host name; internal pages use the vector Gunwale ship mark (`/assets/ship-mark.svg` via `.ship-mark`).

Custom range sliders (`input[type="range"]` in `tokens.css`, synced via `MB.syncRange`) and refined switches (`34x19px`) replace all raw browser form controls across Chrome, Settings, Overlay, and Welcome.

### Popovers and the overlay (`ui/overlay/`)

Address-bar suggestions, find in page, the bookmark editor, the blocker shield and the downloads list are **panels of one shared overlay view**, not DOM inside the top bar or the page (a popover inside the top bar would be clipped by its height).

- Panel `--bg-surface`, 1px `--border-strong`. Widths are set from Rust (`src/app/overlay.rs`): bookmark `320px`, shield `340px`, downloads `368px`, find `380px`, tab search `380px`, hover card `280px`, context menu `248px`, password save/autofill popup `330px`, suggestions as wide as the address bar. Height is measured by the page and reported back.
- **Downloads popover (`368px`):** anchored below the toolbar Downloads icon with active toolbar highlight and a `10px` rotated top caret aligned to `--caret-right` (`12px` card radius, `160ms --ease-out-expo` entrance). Header pairs a `22px` theme-aware pure-vector ship mark (`.ship-mark.dl-logo`, white on dark themes) + `16px` title with 4 `30px` icon buttons (**Open folder**, **Search** toggling inline search bar, **More** opening dropdown for See all / Clear finished / Pause all / Settings, and **Close**). Rows (`max-height: 288px` scroll list) pair a `30px` file icon + circular state badge (`completed`, `cancelled`, `failed`, `inProgress`, `paused`) with a `14px` semibold filename, optional accent accel badge, `tabular-nums` status line, `3px` `transform`-scaled progress bar, hover/row action icons, and inline action links. Double-clicking an active filename toggles **Open when done**, surfacing a `2.6s` subtle accent toast (`.dl-toast`) and an inline pill (`.dl-open-when-done`). Finished with a full-width `38px` `See all downloads` footer button.
- **Toolbar right-click hide/restore menu:** uses the shared `248px` native `overlay` context menu (`ToolbarContextMenu`), letting users hide or restore optional toolbar icons (Downloads, Private Window, Statistics, etc.) directly from the bar without opening Settings.
- Content padding 14px with 12px gaps for popovers (4px for the suggestion list, a single 5px/6px row for find). A popover has a head (icon + `.panel-title`), body text, then `.panel-actions` (primary action on the right, quiet action on the left).
- Reuse `.btn`, `.field`, `.icon-btn`, `.suggestion`, `.shield-stat`, `.dl` from `overlay.css`. They mirror the `pages.css` look; keep both in step when a component changes.
- Escape closes a panel and returns focus to the page; opening another panel replaces the current one. Never add a panel that needs a drop shadow to read as raised: the border does that job.
- A new panel needs: a `PanelKind` variant and width in `src/app/overlay.rs`, a render function in `overlay.js`, strings in `en.json`, and any new command in the capability table (`Capability::Overlay`).

## 6. Writing (copy)

- All user-visible text lives in `ui/locales/en.json` and `ui/locales/pt-BR.json` (100% key parity enforced by `cargo test`). Use `data-i18n`, `data-i18n-placeholder`, `data-i18n-title` in HTML, `MB.t()` in JS and `i18n::t()` in Rust. Never type text directly in HTML, JS or Rust.
- Use `{app}` instead of the product name (see `src/branding.rs`).
- Plurals use `...One` and `...Other` keys with `MB.plural()`.
- Style: sentence-case labels ("Show Home button"), but established browser terms keep their capitals (Memory Saver, Hardware Acceleration, Default Search Engine, Clear Cache & Cookies). Titles of settings sections use Title Case ("Performance & Memory").
- Hints are one short sentence in plain language. Explain the benefit, not the mechanism ("Uses your graphics card to draw pages faster", not "enables GPU compositing").
- Buttons are verbs: "Sleep Now", "Clear Cache & Cookies", "Reset".
- Error text says what to do ("Enter a web address that starts with https://").
- Adding a language means one new `ui/locales/<lang>.json` plus one line in `i18n::LOCALES`. Because of that, never build a sentence by joining translated pieces; use a key with `{placeholders}`.

## 7. Accessibility

- Every icon-only button needs a translated `title` and `aria-label` (`data-i18n-title` sets both).
- Keep tab semantics: `role="tablist"`, `role="tab"`, `aria-selected`.
- Keep keyboard parity: anything a click does must have a shortcut or Tab-key path.
- Do not rely on color alone: sleeping tabs also have a dot and a tooltip, and "not secure" has an icon.
- Respect `prefers-reduced-motion`.

## 8. Rules that protect memory and security

- Internal pages are served with a strict CSP: **no inline `<script>`**, no inline event handlers, no remote assets. Scripts are separate files loaded with `src`. Inline `style` attributes are tolerated by the CSP but should be avoided; prefer classes.
- Do not add libraries, frameworks, web fonts or icon packs.
- Keep the top bar cheap: update DOM nodes in place (as `ui/chrome/app.js` does) instead of re-rendering the whole tab strip, and push state from Rust at most once per event-loop iteration.
- New UI must work with zero network access.
- A page that needs a new privileged action must go through the capability table in `src/ipc.rs` (see `CLAUDE.md`).

## 9. Checklist for a design change

1. Uses tokens only (no raw colors, radii, sizes, durations).
2. Looks right in **all** combinations: accent (try the presets and a custom color), corners (Sharp, Balanced, Rounded), layout (Standard, Compact), density (Comfortable, Compact).
3. All text comes from `en.json`; no product name written out.
4. New states covered: hover, active, focus-visible, disabled, empty, loading, error.
5. Motion limited to the allowed properties and `120ms ease`.
6. Icon-only controls have labels; contrast is sufficient.
7. Top bar heights still match between Rust and CSS.
8. `cargo clippy --all-targets` and `cargo test` pass (tests fail if the product name or scheme leaks into UI files, or if inline scripts appear).
9. Take a screenshot of the New Tab, Settings, the top bar in both layouts (with and without the bookmarks bar) and any new popover, and compare with `docs/screenshots/`.
10. Update this file if a token, component or rule changed.

## 10. Known gaps

- Additional community locales beyond `en` and `pt-BR` can be added by dropping a new `ui/locales/<lang>.json` and adding one entry to `i18n::LOCALES`.
- `overlay.css` repeats some component styles from `pages.css` because the overlay is a separate view. A shared stylesheet would remove the duplication.
- Settings has no designs yet for per-site permissions or a full list of paused blocker sites beyond the chips in Privacy. Reuse `.card`, `.setting` and the list rows above.
