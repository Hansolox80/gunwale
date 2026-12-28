# Design guide

How to keep the browser's look and feel consistent as it changes. Everything here describes the current code. When you change the design, change the code and this file together.

Sources of truth: `VERSIONING.md` (channels **Harbor** / **Open Sea**, codenames — current **1.0-b8 — Keel**), `ui/shared/tokens.css` (tokens & 18 themes + custom), `ui/chrome/styles.css` (top bar), `ui/chrome/ntp.js` (New Tab page), `ui/pages/pages.css` (shared by every internal page) plus one page-only sheet each for `settings.css`, `stats.css`, `welcome.css` and `error.css`, `ui/pages/lists.js` (list pages & modals), `ui/overlay/overlay.css` (popovers, Downloads popover, native context menus, login popups, find bar, suggestions), `ui/locales/en.json`, `pt-BR.json`, `fr.json` and `ru.json` (all text, 1,753 keys, 100% key parity), `src/config.rs` (`Appearance`, `Theme`).

## 1. Principles

1. **Calm and precise.** Minimal, dark, uncluttered. Think Linear, Arc, Zen. If a screen feels crowded, remove something instead of shrinking it.
2. **Cheap to draw.** Memory is the product's first goal. No `backdrop-filter` blur, no heavy shadows, no web fonts, no animated gradients, no images when CSS or inline SVG will do.
3. **Tokens, not values.** Never write a color, radius, or font size by hand. Use a token. If none fits, add a token.
4. **Familiar words.** Use common browser terms. No engineering jargon in the UI (no "IPC", "heap", "WebView", engine flags, allocator names).
5. **Customizable by design.** Accent, corner style, layout and density must keep working on every new surface.
6. **No filler.** Nothing decorates without informing. No glow behind a page, no pill around plain text, no icon in a tinted square, no card inside a card, no uppercase captions, no arrows in button labels, no "Tip"/"New" badges, no status text that repeats what a control already shows. Hierarchy comes from size, weight and space.

## 2. Design tokens (`ui/shared/tokens.css`)

All tokens live on `:root` (`default-dark` default) and are overridden per theme on `:root[data-theme="..."]` (`default-dark`, `oled-black`, `graphite`, `midnight`, `nord-dark`, `clean-light`, `catppuccin-mocha`, `tokyo-night`, `rose-pine`, `warm-charcoal`, `gruvbox-dark`, `everforest-dark`, `dracula`, `high-contrast-dark`, `catppuccin-latte`, `rose-pine-dawn`, `solarized-light`, `high-contrast-light`, `custom`) with zero extra memory cost. Private Browsing windows add `data-private="true"` and use `--private-chrome`, `--private-tint`, `--private-bg`, and `--private-border`. Modals use `--scrim` (solid alpha scrim, never `backdrop-filter`).

### Color

| Token | Value | Use |
|-------|-------|-----|
| `--bg-chrome` | `#0e1116` | Top bar background |
| `--bg-page` | `#0b0e13` | Internal page viewport background |
| `--bg-sidebar` | `#101318` | Settings sidebar background |
| `--bg-surface` | `#13171f` | Cards, modals, Quick Link tiles |
| `--bg-input` | `#141820` | Omnibox, search pill, text fields |
| `--bg-card-inset` | `#10141b` | Segmented tracks, notice boxes |
| `--bg-elevated` | `#1b2029` | Active tab, active sidebar item, badges |
| `--bg-hover` | `#1c222d` | Hover state |
| `--bg-active` | `#242b38` | Pressed state, switch track |
| `--shadow-panel` / `--shadow-card` | hairline + one tight shadow | Toast and menus / dialogs and the New Tab drawer. Nothing else casts a shadow |
| `--border-subtle` | `rgba(255,255,255,.07)` | Default hairline borders and dividers |
| `--border-strong` | `rgba(255,255,255,.14)` | Hovered borders |
| `--text-primary` | `#eef1f6` | Main text |
| `--text-secondary` | `#99a1b0` | Hints, inactive labels, icons |
| `--text-tertiary` | `#828a98` | Placeholders, quiet metadata. Still at least 4.5:1 on every surface |
| `--accent` | `#5e8bff` | User-customizable highlight |
| `--accent-rgb` | `94, 139, 255` | For translucent tints: `rgba(var(--accent-rgb), .16)` |
| `--accent-soft` | accent at 16% | The one accent badge (download connections) |
| `--accent-text`, `--accent-fill`, `--accent-contrast` | derived from the accent | Accent as text, as a solid fill, and text on that fill. `common.js` derives them per theme so any accent keeps 4.5:1. Never use `--accent` itself for text or behind text |
| `--warning` / `--danger` / `--success`, `--danger-fill` | amber / red / green | Status only, never decoration. `--danger-fill` is the armed destructive button |
| `--sleep-opacity`, `--sleep-dot` | `.5`, secondary text | Sleeping tabs |

The high contrast mode of Windows replaces them all: the block `@media (forced-colors: active)` maps every color token to a color of the system. A new color token goes there too (a test checks it).

Rules:
- Keep internal UI brand marks using the pure vector SVG ship mark `/assets/ship-mark.svg` (~1.6 KB, rendered via CSS `mask` on `.ship-mark` with `background-color: currentColor`) served immutably via `protocol.rs` for infinite HiDPI sharpness and automatic light/dark theme contrast (zero blue square box inside the UI; OS executable/taskbar/installers retain `gunwale.ico` / `gunwale-*.png`).
- The top bar and its New Tab page draw the ship and the icons of the default links with `<svg><use href="#ship-mark"/></svg>` (symbols that `build.rs` puts in the page): an SVG file loaded by an `<img>` or a CSS mask costs about 0.5 MB there while it is shown.
- At 24px or less add `.small`: it switches to `/assets/ship-mark-small.svg`, the same silhouette without inner lines. The full drawing turns into a smudge at that size.
- Default Quick Links (`Wikipedia`, `GitHub`, `YouTube`, `Hacker News`) use embedded immutable SVG icons (`/assets/ql/*.svg`, < 800 B each, 0 KB dynamic RAM, zero network). User-added Quick Links never fetch in the background; they display a monogram until the site is visited, then automatically resolve from the local SQLite favicon cache (`www.`-tolerant origin lookup).
- Text on `--bg-surface` or darker uses `--text-primary` or `--text-secondary`. Keep body text at 4.5:1 contrast or better.
- The accent marks **one thing at a time**: focus, the selected control, the loading bar, the primary button. Do not use it for large fills or for icons that are only labels.
- For a tint of the accent use `--accent-rgb`, never a hard-coded hex, so a user's custom color flows through.
- Warning color is for the "not secure" lock. Danger is for destructive actions (clear data, reset).

### Shape

Radii are tokens that change with *Corner style* (`data-corners` on `<html>`):

| Token | Sharp | Subtle | Balanced (default) | Rounded |
|-------|-------|--------|--------------------|---------|
| `--radius-xs` | 0 | 2px | 3px | 5px |
| `--radius-sm` | 0 | 3px | 6px | 9px |
| `--radius` | 0 | 4px | 8px | 12px |
| `--radius-lg` | 0 | 6px | 11px | 15px |
| `--radius-xl` | 0 | 8px | 14px | 20px |
| `--radius-pill` | 0 | 999px | 999px | 999px |

Usage: tabs, buttons, inputs and the address bar use `--radius`. Cards use `--radius-lg`. The Welcome surface and dialogs use `--radius-xl`. Small badges use `--radius-xs`. The overlay view is an opaque rectangle, so its panels have square corners. Never hard-code `border-radius`, or Sharp and Rounded will look broken on that element.

### Typography

- Font stack (`--font-sans`): `"Segoe UI Variable Text", system-ui, -apple-system, "Segoe UI", Inter, sans-serif`. Monospace (`--font-mono`) only for code.
- Sizes: `--text-xs` 11px (badges), `--text-sm` 12px (tab titles, hints), `--text-md` 13px (default), `--text-lg` 15px (group headings, New Tab search), `--text-2xl` 22px (page titles, main figures). Headings are weight 600 with `letter-spacing: -0.01em`. The New Tab clock (56px) is the only larger text.
- Section headings are 15px, weight 600, sentence case, `--text-primary`, with an optional one-line note under them. No uppercase, no letter-spacing.
- Numbers that change (counts, versions) use `font-variant-numeric: tabular-nums`.

### Motion (`ui/shared/motion.css`)

- Compositor-only motion: animate **exclusively `transform` and `opacity`** (plus lightweight color/border transitions). **Never** animate `width`, `height`, `top`, `left`, `margin`, `padding`, `box-shadow`, or `backdrop-filter`.
- Zero idle cost: never set permanent `will-change` and never run infinite idle animations (`0%` GPU idle).
- Curves: `--ease-out-expo: cubic-bezier(0.16, 1, 0.3, 1)` (entrances for drawers, modals, popovers, section switches), `--ease-standard: cubic-bezier(0.2, 0, 0, 1)` (switches, tabs, pills), `--ease-exit: cubic-bezier(0.4, 0, 1, 1)` (fast exits).
- Durations scale with `data-motion`: **Smooth** (`140ms` / `190ms` / `110ms`), **Snappy** (`75ms` / `105ms` / `65ms`), **Reduced** (colors fade, nothing moves), **Off** (`0ms`). Both `prefers-reduced-motion: reduce` and active **Energy Saver** (`data-energy-saver="true"`) disable transitions/animations globally.
- Changing tabs is not animated: the bar and the page change together, in one frame (`data-switching`).
- Reusable classes: `.mb-pop-enter`, `.mb-modal-enter`, `.mb-fade-enter`, `.mb-section-enter`, `.mb-tab-enter`, plus tactile `scale(0.97)` on `:active` buttons. Never start entrances from `scale(0)`.

### Scrollbars

Internal pages use a designed 8px scrollbar through `::-webkit-scrollbar` in `tokens.css`. Do not set the standard `scrollbar-width` or `scrollbar-color`: they switch the designed one off, and the engine's own bar can cover controls at the edge.

Websites get the slim bar of the system over the page (Fluent on Windows, set in `platform::configure_builder`), never a fixed column, and keep their own `::-webkit-scrollbar` or `scrollbar-color`.

### Focus

Interactive elements show `--focus-ring` (a 2px accent ring) with `:focus-visible`. Text fields show focus by turning their own 1px border accent, with no second ring. Rows that touch the edge of a popover draw the ring inside. Never remove focus styling without replacing it.

## 3. Customization system

Settings change the UI by **setting CSS variables and data attributes on `<html>`**. This is done in one place, `MB.applyAppearance()` in `ui/shared/common.js`, and runs in the top bar and every internal page.

| Setting (config) | Applied as | Effect |
|------------------|------------|--------|
| `theme` | `data-theme="default-dark\|...\|high-contrast-light\|custom"` | Full color palette (18 curated presets, one for dark and one for light (`lightTheme`) + Custom Theme Studio) + native OS title bar (DWM/GTK/NSAppearance) |
| `customTheme` | inline `--bg-chrome`, `--bg-page`, `--bg-surface`, `--accent`, etc. | User-chosen base, surface, and accent colors with live contrast check + JSON import/export |
| `borderIntensity` | `data-borders="none\|subtle\|crisp\|strong"` | Adjusts border token contrast globally |
| `accentColor` | `--accent`, `--accent-rgb`, `--accent-contrast` | Highlights everywhere |
| `cornerStyle` | `data-corners="sharp\|subtle\|balanced\|rounded"` | Radius tokens |
| `density` | `data-density="comfortable\|compact\|spacious"` (Standard, Compact and Comfortable in Settings) | Top bar sizes |
| `layout` | `data-layout="standard\|compact\|sidebar-left\|sidebar-right"` | Two-row bar, single-row bar, or collapsible/resizable vertical tab rail (`Ctrl+B`) |
| `tabStyle`, `tabWidth`, `closeButtonMode` | `data-tab-style`, `data-tab-width`, `data-close-mode` | Floating Pills / Classic / Minimal Underline; Dynamic / Compact / Wide; Always / Hover / Active |
| `omniboxStyle`, `omniboxAlign` | `data-omnibox-style`, `data-omnibox-align` | Full Width / Centered Compact; Left / Centered when unfocused |
| `uiFont`, `uiScale`, `motion` | `data-font`, `data-ui-scale`, `data-motion` | System/Sans/Geometric/Mono; 90–120%; Smooth / Snappy / Reduced / Off |
| `language` | `MB.setLocale(strings, meta)` + `/i18n.js` | Live UI translation (`en`, `pt-BR`, `fr`, `ru`) with no restart |
| `toolbarButtons`, `bookmarksBarMode`, `showMemoryIndicator` | Rust pushes state; JS toggles `hidden` | Modular toolbar buttons & bookmarks bar (`always` / `newTab` / `never`) |
| `newTab` (`NewTabPrefs`) | CSS vars + drawer toggles | Solid, 4 CSS gradients, 4 patterns, local wallpaper + dim, blur and position, clock 12/24h, seconds and date, greeting, search, summary, links 4/5/6/8 with shape, size and color, notes; or a blank page or any address |
| `shortcuts`, `search` | `MB.meta.keys`, `data-keys` | Keyboard shortcuts in every tooltip and menu, search engines with a keyword |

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
| Standard | Spacious | 94px | 46 + 48 |
| Compact / Sidebar | Spacious | 50px | one row (plus optional left/right vertical tab rail) |
| Compact / Sidebar | Comfortable | 44px | one row (plus optional left/right vertical tab rail) |
| Compact / Sidebar | Compact | 38px | one row (plus optional left/right vertical tab rail) |

When the **bookmarks bar** is on, the bar grows by 34px (Spacious), 30px (Comfortable) or 26px (Compact), from `Appearance::bookmarks_bar_height()`; the CSS variable `--bm-row-h` must match. If you change any number, change both `src/config.rs` and `ui/chrome/styles.css` (`--tab-row-h`, `--tool-row-h`, `--single-row-h`), and run the `chrome_heights_are_ordered` test. A mismatch causes a gap or clipped bar.

Controls: icon buttons are 30px (26px in compact density), with `--radius`, transparent until hover. Tabs are 200px wide and shrink to 96px (compact width: 140 to 72, wide: 260 to 120); the active tab never goes below 144px so its title stays readable. Pinned tabs are an icon only. In windows too narrow for everything, secondary toolbar buttons hide first and the address bar keeps its space.

**What answers a click** is larger than what is drawn: a tab, the name of a group and the button for a new tab take the whole height of their row and half of the gap to the next one (`.tab::after`), the first tab also the space up to the edge of the window. In a maximized window a person pushes the pointer to the upper edge without looking. 40 px beside the tabs stay free to take the window by.

Tab states, in order of visual weight:
1. **Active:** `--bg-elevated` fill, subtle border, primary text.
2. **Inactive:** transparent, secondary text; hover uses `--bg-hover`.
3. **Playing sound:** a small speaker button (`.tab-audio`) appears; click to mute (`.muted`). Tabs that play sound never go to sleep.
4. **Dragging:** the dragged tab (`.dragging`) follows the pointer on `--bg-elevated`, in every style of tabs, and the others glide aside (`--dur-med`). An item gives way when the front edge of the tab has passed its middle. The tab wears the line of the group that it would be in; over the name of a closed group it is see-through (`.joins`) and the name lights up. Let go, it glides into its place (`.settling`). Only `transform` and `opacity` may animate. More than 28 px away from the strip the tab leaves it and the others close the gap. On Windows a card follows the pointer from then on: 300 px wide, the title above the top of the page, a line in `--border-strong` and the one soft shadow that the browser has, because it floats over other programs. Over the strip of any window it shrinks to the tab alone (150 ms) and that strip makes room. Elsewhere the tab fades (`.leaving`, 45%). `Escape` puts everything back. A window with one tab goes along itself.
5. **Sleeping:** title in `--text-tertiary` (still readable), icon at `--sleep-opacity`, plus a 6px `--sleep-dot` badge on the icon. The person can choose a ring instead, or no mark. Never hide a sleeping tab or change its width.
6. **Loading:** icon becomes a 12px accent spinner.

The progress bar is 2px, accent, at the bottom edge of the top bar, scaled with `transform`.

**Split View** leaves a 6px bar between the two pages (`split_gap` in `src/webview.rs`). Dragging it resizes them (25 to 75%), in every layout; the cursor changes over it.

Tab icons show the site's **favicon**; the colored monogram is the fallback while it loads or when a site has none.

A click on the tab that is already open takes its page to the top. The next click does nothing, in case it was one too many, and the third goes back to where the page was. It waits for the time of a double click (300 ms), jumps without an animation, and dragging, the × and the click that opens a tab never do it.

A bookmark on the bar has its own menu (right click, or the menu key on the focused bookmark), under it. **Edit bookmark** opens the popover of the star in the same place. The star and `Ctrl+D` never remove a bookmark: on a saved page they open that popover, and removing takes an explicit **Remove** (popover, this menu, or the × of the Bookmarks page). Unlike other browsers, and on purpose ([#14](https://github.com/Hansolox80/gunwale/issues/14)).

Address bar: `--bg-input` field with a security icon on the left. On the right, small buttons appear only when relevant: **zoom badge** (when not 100%), **shield** (Ad & Tracker Blocker: the icon plus the blocked count in secondary text, `.paused` for a paused site; it is information, not an alert, so it never turns accent) and the **star** (bookmark). Lock is secondary text, the "not secure" icon is `--warning`, and internal pages use the same lock. The New Tab page shows an empty address bar with the placeholder. While typing, the rest of a known address appears in the field as selected text (the system's own selection, no second colour or label): Enter, End, Right or a click take it, any other key types over it, and Backspace or Delete remove only that part and stop completing until the next letter.

### Internal pages (`ui/pages/`)

- **New Tab:** one centered column (600px; 696/880px with 6 or 8 links per row) on flat `--bg-page`. Ship mark + the product name in 22px sentence case + the version as quiet 11px text (no pill), a `46px` pill search bar with the `Ctrl+K`/`⌘K` hint and a clear button, then Quick links (4/5/6/8 per row, three sizes, rounded/square/circle). "Add shortcut" is a tile like the others with a `+`. Backgrounds are opt-in: solid (default), 4 gradients, 4 patterns drawn by CSS, or the user's image with a dim, a blur (made once, in a small copy) and a vignette; over an image the tokens switch to light text on dark surfaces in every theme. The default keeps the corners clean (`hideCustomizeTrigger: true`); customization lives in `Settings → New Tab page` or the right-click menu. Hidden subtrees (drawer, notes, shortcut form, private info) are mounted on first use in `ui/chrome/ntp.js`.
- **Welcome (`gunwale://welcome`):** one `680px` surface with a fixed height, so the buttons never move between steps; only the middle scrolls when space is short. Thin step bars (24px targets) and `Skip setup` on top, `Back` / `Next` at the bottom. Choices are plain selectable rows; the selected one has an accent border and a check.
- **Settings:** `236px` sidebar on `--bg-sidebar` and a `760px` column. Each section is a 22px title, then groups: a 15px heading (optional one-line note) and one `.card` of rows. Exclusive choices with explanations are radio rows (`.choice`) inside the card, never a grid of cards. From 1400px the heading moves to the left of its card. The theme picker is a 4-column grid of pure-CSS browser previews for the 18 themes + `Custom`, with the name below each.
  - **Search:** one field at the top of the sidebar (the same `.list-search` height and border as the lists, no shadow). While it has text, the section list gives way to at most 30 results: the name of the setting and, under it in secondary text, the section and group. Up and Down move, Enter opens, Esc clears. The setting that opens is scrolled to the middle and carries an accent outline that fades after 2 seconds; without motion it just appears and goes. No result is one quiet sentence.
  - **Rows of one system:** a row with `data-os` exists only on that system. One with `data-store` exists only in a copy from the Microsoft Store (`yes`) or in every other (`no`). A setting that needs a restart says so under its own row (`data-restart`), and only after it changed.
  - **Live New Tab preview (`Settings → New Tab page`):** controls on the left, a sticky framed `16:10` stage on the right that updates live with background, clock, greeting, search bar, links and notes, with `Open New Tab` under it. The stage has no caption and no second frame.
  - **Updates (`Settings → About`, first group):** the card opens with the available version, only when there is one: its name with the channel in secondary text, one short paragraph, at most five highlights (bold title, one line) and `View full notes on GitHub`. The text is built with `textContent`: release Markdown is never shown. Then one primary button, `Update and restart`, and two quiet ones, `View on GitHub` and `Skip this version`. While it works, a thin progress bar and one line (`Downloading… 39%`, `Checking the file…`, `Restarting…`) replace the buttons. An error is one sentence, and the primary button becomes `Try again`. Under it, two switches: `Check for updates automatically` and, off with it, `Automatically update Gunwale on launch`. Outside this card a new version shows only as the quiet pill in the top bar. When a version is ready to go in, the pill becomes a notice in the same shape: `1.0-b8 is ready`, the seconds left if the browser is about to restart, and two text buttons, `Restart now` (accent) and `Apply on close`. No dialog, no motion.
- **About (`gunwale://about`):** left-aligned column directly on the page: ship mark, title, one line, then plain label/value rows (`.facts`: version, engine, tabs, blocked, Memory Saver switch), `Check for updates`, text links and the license line. No card.
- **Error (`gunwale://error`, `ui/pages/error.css`) and the other full-page messages:** `.open-page`, a left-aligned `560px` column on flat `--bg-page`, top padding `min(16vh, 136px)`, no card. In order: a 40px line icon in secondary text (`--warning` only for certificates), a 22px title, one sentence with the host in bold, a short "You can try" list (the proxy item expands in place), then the actions side by side: the primary one first (`Try again`), the secondary next to it (`Check the connection`). An address that browsers block has no list and no check: `Try again` and `Go back`. For ad redirects the sentence says where the link really leads and the primary action is `Go straight there`. The engine code sits last in 12px tertiary text. Diagnostics (network, DNS, TCP latency) open below as plain rows with a green or red icon.
- **Statistics (`gunwale://stats`):** a report, not a dashboard: `960px` column on the page, period switch (`Today | 7 days | 30 days | All time`), four main figures in one ruled row, two bar charts with axes (visits in accent, blocked in gray), then ranked lists and label/value rows in two columns. No chart library, no cards, no icons in tiles. Days and hours are local time. A period without data shows one empty message. Private windows are never counted.
- **Installed sites (`Install site as app…` in the menu of a tab, Windows):** a popover at the top right (340px), built like the one of the workspaces: the name (the title of the page to begin with) and `Install`, one line on what happens, then the installed ones with their host and a bin. Its window has one row: back, forward when there is something ahead, reload, the name, and the downloads while one runs. The name is never the title of the page. When the page is of another site, its address follows the name.
- **Workspaces (`Workspaces…` in the menu of a tab and of the New Tab page, or a key of the person's choice):** a popover at the top right (340px). A name and one button, which says `Save`, or `Update` when a workspace already has that name; one sentence about what is saved; then the list, a row for each with its number of tabs, or `This window` for the one that the window belongs to. A click opens it in this window when only New Tabs are open, else in a new one. The bin turns into `Delete`, and that second click deletes. Nothing is saved without a click, and private windows have none.
- **Context menus & login popups (`ui/overlay/`):** tab, tab group, web page, New Tab and toolbar menus render in the shared `overlay` view (no extra web view): 32px rows with a line icon, label and shortcut. A submenu unfolds in place under its row, because the view cannot draw outside its rectangle. On Linux the page menu is the engine's own. The login save/update and autofill popups reuse the overlay, top right, and act only on a click.
- **Time Machine (`gunwale://timemachine`, `timemachine.css`):** fills the window; the page itself never scrolls. A bar (title, `Pages | Sessions`, search, used space in monospace over a 2px line, the three modes, settings), a `248px` rail with the sites, the head of the site, a line of time (`132px` a snapshot: time and short hash, lines added and removed, path; the oldest on the left), the head of the snapshot with its icon actions, four tabs and the stage, which scrolls alone. Times, hashes, sizes and compared text are monospace. Added is `--success`, removed is `--danger`, over a 12% tint of the line and a stronger one of the changed words; a `+` or `−` always stands next to the colour. A saved page shows in a frame at its own width, scaled down to fit. Sessions are a `960px` column with the same line of time, now vertical.
- **History, Bookmarks, Downloads, Passwords:** `.list-page` (`880px`) > `.list-header` (page links, title and its action, then `.list-search`) > `.list-group` with a day heading > `.list-card` of `.list-row`s (48px, icon, title, quiet detail, time on the right). Row actions appear on hover and on keyboard focus. Rows support inline editing (`.editing`) and every list has an empty state. Build new lists with the helpers in `ui/pages/lists.js`, not from scratch.

Spacing uses a 4px rhythm: 4, 6, 8, 10, 12, 14, 16, 18, 24, 26, 28, 40, 48. Prefer these values. Settings rows are at least 52px tall with `10px 16px` padding. Cards have a 1px `--border-subtle` and `--bg-surface`; do not nest cards inside cards.

## 5. Components

Reuse these classes from `pages.css` instead of making new ones.

| Component | Class | Notes |
|-----------|-------|-------|
| Button | `.btn` | 32px tall. Variants: `.primary` (accent fill), `.danger` (red text), `.ghost` (no border), `.confirm` (armed state) |
| Text field / select | `.field` | 32px tall, `--bg-input`, accent border on focus. `.invalid` for errors |
| Toggle | `input.switch` | A checkbox styled as a 36x20 switch. Use for on/off settings |
| Segmented control | `.segmented` with radios | For 2 to 3 exclusive choices (Layout, Corners, Density) |
| Dropdown | `select.field` | For 4 or more choices |
| Setting row | `.setting` (+ `.text`, `.label`, `.hint`) | Label left, control right. `.hint` is secondary text; `.warn` and `.error` for status |
| Card | `.card` | Groups rows. Rows are separated by 1px dividers |
| Group heading | `.group-head`, `.group-title`, `.group-note` | 15px sentence case, optional note |
| Radio row | `.choice` | Exclusive options that need an explanation |
| Label/value rows | `.facts` | Figures and facts, separated by hairlines |
| Swatch | `.swatch` | 22px accent preset |
| Theme swatch card | `.theme-grid`, `.theme-card` | Curated color-theme selector previewing the palette |
| Double-confirm modal | `.modal-backdrop`, `.modal` | 2-step confirmation for destructive actions (acknowledgement checkbox or typed confirmation word; solid `--scrim`, zero blur) |
| Code editor field | `textarea.field.code-field` | Monospace CSS/JS editor for per-site rules |
| Toast | `.toast` | Short confirmation, `visibility: hidden` when idle (0 GPU layers) |

Which control to use:
- On or off: **switch**.
- 2 to 3 mutually exclusive options that are easy to compare: **segmented**.
- 4 or more options or long labels: **select** (or `.theme-grid` for visual palettes).
- 2 to 4 options that each need a sentence: **radio rows** (`.choice`).
- Show a control only when it works. Pause appears on a download only when it can be paused (`canPause`).
- A destructive action (clear browsing data, delete bookmarks, reset settings, factory reset): a `.btn.danger` that opens a **2-step double-confirmation modal** (`.modal-backdrop` + `.modal` requiring explicit acknowledgement checkbox or typed confirmation word). Never use `alert`, `confirm` or `prompt`.
- A mode that depends on another setting: keep it visible but dim it with `data-requires` (`.disabled`), instead of hiding it.

Icons: inline SVG, 16x16 viewBox, `stroke: currentColor`, `1.5` stroke, round caps and joins, no fill (class `.icon`). Do not mix filled and outlined icons. Tab icons for ordinary sites are a colored monogram (first letter) with a stable hue from the host name; internal pages use the vector Gunwale ship mark (`/assets/ship-mark.svg` via `.ship-mark`).

Custom range sliders (`input[type="range"]` in `tokens.css`, synced via `MB.syncRange`) and refined switches (`34x19px`) replace all raw browser form controls across Chrome, Settings, Overlay, and Welcome.

### Popovers and the overlay (`ui/overlay/`)

Address-bar suggestions, find in page, the bookmark editor, the blocker shield and the downloads list are **panels of one shared overlay view**, not DOM inside the top bar or the page (a popover inside the top bar would be clipped by its height).

- The view is an opaque rectangle over the page. A panel fills it edge to edge: one `--bg-surface`, one hairline, square corners, no inner margin, no shadow. Widths are set from Rust (`src/app/overlay.rs`): bookmark `320px`, shield `340px`, downloads `368px`, find `380px`, tab search `380px`, hover card `280px`, context menu `280px`, password save/autofill popup `330px`, Time Machine `320px`, suggestions as wide as the address bar. Height is measured by the page and reported back.
- **Downloads popover (`368px`):** opens under its toolbar button; a short accent mark on the top edge lines up with the button (`--caret-right`). Header: small ship mark, title, and 4 icon buttons (open folder, search, more, close); search and the "more" actions open as a strip that pushes the list down. Rows: file icon, 13px name, connection badge when more than one is used, one line of facts across the full width, a 3px progress bar scaled with `transform`, and only the actions that apply. Double-clicking an active file name (or using the row's action) turns on **Open when done**, shown as a check line on the row; a program is shown in its folder instead of being started, and a click on it does the same where the system would ask nothing. The confirmation briefly takes the footer's place so the list never moves. A download that waits for the person says why in the line of facts and has the two answers under it (`Keep`, `Discard`); one that failed has the reason and `Try again`; one that waits says for what (`Waiting for the server…`, or `Checking the file…` while something like a virus scanner has it), and never shows `0 B` alone. One that runs in another window says so (`Downloading in another window`) and has no buttons here. Footer: `See all downloads`.
- **Blocker shield (`340px`):** state in one sentence, the count of the page as the headline, three quiet count rows, then the actions. Under them come only the lines that apply: filter lists that are missing (`.note.warn`, `Settings` names them), and a window that the site tried to open by itself, with its host and one text button, `Open it`. The number in the address bar counts that window too, also with the blocker off. A protection that is left out on a site (`accounts.google.com` and the device details) is not listed there and has no switch.
- **Toolbar right-click hide/restore menu:** uses the shared `overlay` context menu (`ToolbarContextMenu`), letting users hide or restore optional toolbar icons (Downloads, Private Window, Statistics, etc.) directly from the bar without opening Settings.
- Content starts 15px from the edge with 12px gaps (4px around lists). A popover has a `.head` (icon + `.title`), a `.body`, optional `.section`s split by hairlines, then `.actions` (primary on the right, quiet one on the left).
- Reuse `.btn` (28px here), `.field`, `.icon-btn`, `.row`, `.count-row`, `.switch-row`, `.dl-item`, `.foot` from `overlay.css`. They mirror the `pages.css` look; keep both in step when a component changes.
- The view exists only while it is used. A pointer that rests 40 ms on a panel's button prepares it, so the panel shows with the click; one that nobody opens goes away after 8 s.
- Escape closes a panel and returns focus to the page; opening another panel replaces the current one. Never add a panel that needs a drop shadow to read as raised: the border does that job.
- A new panel needs: a `PanelKind` variant and width in `src/app/overlay.rs`, a render function in `overlay.js`, strings in `en.json`, and any new command in the capability table (`Capability::Overlay`).

## 6. Writing (copy)

- All user-visible text lives in `ui/locales/` (`en`, `pt-BR`, `fr`, `ru`; 100% key parity enforced by `cargo test` and the CI). Use `data-i18n`, `data-i18n-placeholder`, `data-i18n-title` in HTML, `MB.t()` in JS and `i18n::t()` in Rust. Never type text directly in HTML, JS or Rust.
- Use `{app}` instead of the product name (see `src/branding.rs`).
- Plurals use `...One` and `...Other` keys with `MB.plural()`. French uses the first for 0 too. Russian has more than two forms, so its `...Other` text must read well with any number ("Загрузок: 3").
- French and Russian run up to 40% longer than English: a label must wrap or its row must stack, never be cut.
- Style: sentence case everywhere: titles, headings, buttons, menu items ("Performance & memory", "Close tab"). Only product feature names keep capitals (Memory Saver, Energy Saver, New Tab).
- Hints are one short sentence in plain language. Explain the benefit, not the mechanism ("Uses your graphics card to draw pages faster", not "enables GPU compositing").
- Buttons are verbs that name the result: "Sleep now", "Clear data", "Reset statistics". The confirmation button repeats the verb of the action, never "OK" or "Yes".
- No arrows, exclamation marks, em dashes or middle dots as separators in labels.
- Error text says what to do ("Enter a web address that starts with https://").
- Adding a language means one new `ui/locales/<lang>.json` plus one line in `i18n::LOCALES`. Because of that, never build a sentence by joining translated pieces; use a key with `{placeholders}`.

## 7. Accessibility

- Every icon-only button needs a translated `title` and `aria-label` (`data-i18n-title` sets both).
- Keep tab semantics: `role="tablist"`, `role="tab"`, `aria-selected`.
- Keep keyboard parity: anything a click does must have a shortcut or Tab-key path.
- Text keeps 4.5:1 contrast in all 18 themes and with any accent.
- Do not rely on color alone: sleeping tabs also have a dot and a tooltip, and "not secure" has an icon.
- Respect `prefers-reduced-motion`.

## 8. Rules that protect memory and security

- Internal pages are served with a strict CSP: **no inline `<script>`**, no inline event handlers, no remote assets. Scripts are separate files loaded with `src`. Inline `style` attributes are tolerated by the CSP but should be avoided; prefer classes.
- Do not add libraries, frameworks, web fonts or icon packs.
- Keep the top bar cheap: update DOM nodes in place (as `ui/chrome/app.js` does) instead of re-rendering the whole tab strip, and push state from Rust at most once per event-loop iteration.
- New UI must work with zero network access.
- A page that needs a new privileged action must go through the capability table in `src/ipc.rs` (see `CLAUDE.md`).

### Signed updates (planned, not in the code yet)

Today an update is as safe as the account that publishes it: `SHA256SUMS.txt` comes from the same release as the file, so it finds a broken download and not a false release. What is there already: HTTPS only, the files and the page of this repository only, a newer version only, and a program that has to be ours before the helper replaces it.

The next step is a signature that no server can make:

- **Key.** One Ed25519 pair, made by the maintainer on a computer of theirs. The secret half never goes to GitHub, a workflow or a cloud machine. The program holds two public keys in `branding.rs`: the one in use and a spare, whose secret half is kept offline somewhere else, so that a lost key doesn't end the updates.
- **What is signed.** `SHA256SUMS.txt`, with the version and the channel in its first line. Without them an old release with a known hole could be offered again under a new name.
- **When.** After `release.yml` has built the files the release stays a draft. The maintainer downloads the sums, compares them with the attestations of the build, signs them and uploads `SHA256SUMS.txt.sig`. Only then is it published.
- **Check.** `update_install.rs` reads the signature before it downloads the program, and the helper reads it again before the swap. No signature, a wrong one or another version means no update, with a text of its own in the card. There is no switch to turn it off.
- **Start.** The first version that knows the key still arrives without a check. From that one on, a release without a signature reaches nobody, so the first signed release has to be tried from it before the next one goes out.
- **Cost.** Only the check goes into the program. Its size has to be measured before a crate is chosen (none in `Cargo.lock` does Ed25519 today). Idle memory doesn't change: the code runs during an update only.

## 9. Checklist for a design change

1. Uses tokens only (no raw colors, radii, sizes, durations).
2. Looks right in **all** combinations: accent (try the presets and a custom color), corners (Sharp, Subtle, Balanced, Rounded), layout (Standard, Compact, sidebars), density (Comfortable, Compact, Spacious), and the high contrast mode of Windows.
3. All text comes from `en.json`; no product name written out.
4. New states covered: hover, active, focus-visible, disabled, empty, loading, error.
5. Motion limited to the allowed properties and `120ms ease`.
6. Icon-only controls have labels; contrast is sufficient.
7. Top bar heights still match between Rust and CSS.
8. `cargo clippy --all-targets` and `cargo test` pass (tests fail if the product name or scheme leaks into UI files, or if inline scripts appear).
9. Take a screenshot of the New Tab, Settings, the top bar in both layouts (with and without the bookmarks bar) and any new popover, and compare with `docs/screenshots/`.
10. Update this file if a token, component or rule changed.

## 10. Known gaps

- More languages than `en`, `pt-BR`, `fr` and `ru` can be added by dropping a new `ui/locales/<lang>.json` and adding one entry to `i18n::LOCALES`.
- `overlay.css` repeats some component styles from `pages.css` because the overlay is a separate view with tighter sizes. A shared stylesheet would remove the duplication.
- Settings has no designs yet for per-site permissions or a full list of paused blocker sites beyond the chips in Privacy. Reuse `.card`, `.setting` and the list rows above.
