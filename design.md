# Design guide

How to keep the browser's look and feel consistent as it changes. Everything here describes the current code. When you change the design, change the code and this file together.

Sources of truth: `VERSIONING.md` (channels **Harbor** / **Open Sea**, codenames — current **1.0-b9.1 — Keel**), `ui/shared/tokens.css` (tokens & 18 themes + custom), `ui/chrome/styles.css` (top bar), `ui/chrome/ntp.js` (New Tab page), `ui/pages/pages.css` (shared by every internal page) plus one page-only sheet each for `settings.css`, `stats.css`, `welcome.css` and `error.css`, `ui/pages/lists.js` (list pages & modals), `ui/overlay/overlay.css` (popovers, Downloads popover, native context menus, login popups, find bar, suggestions), `ui/locales/en.json`, `pt-BR.json`, `fr.json` and `ru.json` (all text, 2,077 keys, 100% key parity), `src/config.rs` (`Appearance`, `Theme`).

## 1. Principles

1. **Calm and precise.** Minimal, dark, uncluttered. Think Linear, Arc, Zen. If a screen feels crowded, remove something instead of shrinking it.
2. **Cheap to draw.** Memory is the product's first goal. No `backdrop-filter` blur, no heavy shadows, no web fonts, no animated gradients, no `conic-gradient` (the graphics process of Windows stood still for 200 ms to prepare one), no images when CSS or inline SVG will do.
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
- Keep internal UI brand marks using the ship of the detailed logo, `/assets/ship-mark.svg` (one path, under 10 KB, rendered via CSS `mask` on `.ship-mark` with `background-color: currentColor`) served immutably via `protocol.rs` for infinite HiDPI sharpness and automatic light/dark theme contrast (zero blue square box inside the UI; OS executable/taskbar/installers retain `gunwale.ico` / `gunwale-*.png`).
- The top bar and its New Tab page draw the ship and the icons of the default links with `<svg><use href="#ship-mark"/></svg>` (symbols that `build.rs` puts in the page): an SVG file loaded by an `<img>` or a CSS mask costs about 0.5 MB there while it is shown.
- One drawing for every size: its contours carry a thin line that keeps them whole at 16px, and there is no second, simpler ship. `.small` only picks the small picture of a chosen icon style.
- **Dark colors on every website (Settings > Appearance > Web pages).** Off by default. Light pages turn dark, photos and videos keep their colors, pages that are dark already stay as they are. The website that looks wrong is left out with *Darken this website* in the menu of the page, which is there only while this is on, and comes back from the list under the switch. That list shows only while the switch is on.
- **Icon styles (`assets/icons/styles`, Settings > Appearance).** 20 ways to draw one ship, that of the detailed logo, traced from it: the planked hull with its high bow to the right, the rail on balusters, the sail, the pennant and the waves. A style chooses the colours of its fields and the ground around it, never another ship. Each has a shape of its own (round, shield, arch, flower, octagon, ticket) so that it is known without its colours, a rim or a plate that shows on light and on dark, no text, and one drawing for every size: what turns into a smudge at 16 to 32 px, the sizes of a taskbar, is made thicker there, never drawn as another ship. The lines of the logo are made bolder in every style, and on a dark ground a light line goes around the ship. Minimal mono is its silhouette, with the gaps beside the sail and along the hull, in one colour; Outline is that silhouette in white with a dark line. Hollow lines of all the art of the logo were a smudge at 24px. The gallery has one 48px picture and the name in each cell (`.icon-card`, chosen with the accent ring and a check), and under it one preview of the chosen icon at 24px on `#f3f3f3` and on `#202020`, as a taskbar shows it. One click is all: no question, and Classic is the way back; the shortcuts of the system follow at once, and the row under the preview says what became of them (`.two-lines`): Windows shows the icon of the shortcut in the taskbar, not that of the window, so a style that stopped at the window was not seen there. Where they can't follow (Store package, macOS, another profile) the note of the group says so.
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
| `language` | `MB.setLocale(strings, meta)` + `/i18n.js` | Live UI translation (`en`, `pt-BR`, `fr`, `ru`, `tr`, `hi`) with no restart |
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

Controls: icon buttons are 30px (26px in compact density), with `--radius`, transparent until hover. Tabs are 200px wide and shrink to 96px (compact width: 140 to 72, wide: 260 to 120); the active tab never goes below 144px so its title stays readable. Pinned tabs are an icon only. The address bar is in the middle of the window, not of what is left over: both sides are as wide as the fuller one. At most 10 buttons stand on a side, fewer in a narrow window. The rest is in the menu of `»` before Settings, with name, picture and pin: the last pinned extension goes first, then Statistics, Private window and the others; Back, Reload, Settings and a running download never go. A button that the person hid is not in that menu. In Compact the tabs share the row, so the bar isn't in the middle there, with the same limit and menu.

Tab states, in order of visual weight:
1. **Active:** `--bg-elevated` fill, subtle border, primary text.
2. **Inactive:** transparent, secondary text; hover uses `--bg-hover`.
3. **Playing sound:** a small speaker button (`.tab-audio`) appears; click to mute (`.muted`). Tabs that play sound never go to sleep.
4. **Dragging:** 5px in any direction begin it. The dragged tab (`.dragging`) follows the pointer, and the others make room (`#tabs.reordering`): each moves aside with `transform` and `--ease` as soon as the dragged one covers half of it, so the free place is where it will land. There is no line, which the dragged tab used to cover. It keeps its place in the free one wherever the pointer is let go, also past the last tab. The name of a group moves aside only when the pointer is past it; on its middle the group is filled and the tab goes into it. At the end of a group, a quarter of the tab further leaves it. Held at an end of a strip that scrolls, the strip scrolls. 48px away from the strip it leaves: the tab goes back to its place at 45 % opacity, a small plate with its title (190 x 32, one step lighter than the bar, without a web view) goes with the pointer, and the window under it shows a 2px accent line in the middle of the gap, or the filled group, where the tab would land. Where it can't go (out of a private window or into one) the pointer says so and there is no plate. `Esc` ends it with nothing changed.
5. **Sleeping:** title in `--text-tertiary` (still readable), icon at `--sleep-opacity`, plus a 10px moon in `--sleep-dot` on the icon, the one of the Memory Saver button (a dot looked like news from the site). The person can choose a ring instead, or no mark. Never hide a sleeping tab or change its width.
6. **Loading:** icon becomes a 12px accent spinner. On Linux it turns in 8 steps: each step is drawn anew by the processor.

The progress bar is 2px, accent, at the bottom edge of the top bar, scaled with `transform`.

**Split View** leaves a 6px bar between the two pages (`split_gap` in `src/webview.rs`). Dragging it resizes them (25 to 75%), in every layout; the cursor changes over it.

The two tabs belong together until the person ends Split View, puts one of them to sleep, closes one, or joins other tabs. Any other tab has the window alone, and either of the two brings both back, also after a restart. While one of them shows the New Tab page it has the window alone too, because the top bar draws that page. Both keep the accent border in the strip meanwhile. The button is off, and says why, when there are no two pages.

Tab icons show the site's **favicon**; the colored monogram is the fallback while it loads or when a site has none.

A click on the tab that is already open takes its page to the top. The next click does nothing, in case it was one too many, and the third goes back to where the page was. It waits for the time of a double click (300 ms), jumps without an animation, and dragging, the × and the click that opens a tab never do it.

The bookmarks bar shows the folders first (their icon, a click opens a menu with what is in them), then the bookmarks without a folder; a bar that came from another browser is spread out on it. What has no room goes to the menu of a last button, `»`, so every bookmark can be reached from the bar. A folder inside a menu takes the place of the list, with its name and a back arrow on top: no menus beside menus. A bookmark is dragged to another place, or onto a folder (a 2px accent line, or a filled folder, says where it goes); the rows of the Bookmarks page are dragged the same way. Without a name it shows its picture only, and lists say its address.

A bookmark on the bar has its own menu (right click, or the menu key on the focused bookmark), under it. In a menu it unfolds under the row, as submenus do, and the list stays open. A right click on a folder, on the bar or in a menu, does the same with what can be done with it: open all in new tabs, a new folder inside, **Rename folder** (on the Bookmarks page) and **Delete folder**, which takes a second click. **Move to folder** is in that menu, also before there is a folder: its last row is **New folder**. A right click on the bar itself, and the menus of `»` and of every folder, have `New folder here…`. It opens the Bookmarks page with the field for the name, inside the folder that it was asked for; the button and the field there name that folder (`New folder in “Work”`). **Edit bookmark** opens the popover of the star in the same place. The star and `Ctrl+D` never remove a bookmark: on a saved page they open that popover, and removing takes an explicit **Remove** (popover, this menu, or the × of the Bookmarks page). Unlike other browsers, and on purpose ([#14](https://github.com/Hansolox80/gunwale/issues/14)).

Address bar: `--bg-input` field with a security icon on the left. On the right, small buttons appear only when relevant: **zoom badge** (when not 100%), **shield** (Ad & Tracker Blocker: the icon plus the blocked count in secondary text, `.paused` for a paused site, `.off` with the shield filled with grey while the blocker is off for every site, and the tooltip says which of the two it is; it is information, not an alert, so it never turns accent) and the **star** (bookmark). Lock is secondary text, the "not secure" icon is `--warning`, and internal pages use the same lock. The New Tab page shows an empty address bar with the placeholder. While typing, the rest of a known address appears in the field as selected text (the system's own selection, no second colour or label): Enter, End, Right or a click take it, any other key types over it, and Backspace or Delete remove only that part and stop completing until the next letter.

### Internal pages (`ui/pages/`)

- **New Tab:** one centered column (600px; 696/880px with 6 or 8 links per row) on flat `--bg-page`. Ship mark + the product name in 22px sentence case + the version as quiet 11px text (no pill), a `46px` pill search bar with the `Ctrl+K`/`⌘K` hint and a clear button, then Quick links (4/5/6/8 per row, three sizes, rounded/square/circle). "Add shortcut" is a tile like the others with a `+`. Backgrounds are opt-in: solid (default), 4 gradients, 4 patterns drawn by CSS, or the user's image with a dim, a blur (made once, in a small copy) and a vignette; over an image the tokens switch to light text on dark surfaces in every theme. The default keeps the corners clean (`hideCustomizeTrigger: true`); customization lives in `Settings → New Tab page` or the right-click menu. Hidden subtrees (drawer, notes, shortcut form, private info) are mounted on first use in `ui/chrome/ntp.js`.
- **Waiting for an answer:** no text shows for less than a second. A row that asks the computer or the network keeps the size of its last state (`.one-line`, `.two-lines`), stays as it is for the first 400 ms, then says one calm thing (`Importing…`), and changes once more when the answer is final (`MB.steady`). A second click during a wait asks nothing. Rows are there before their numbers.
- **Default browser (`Settings → Startup`, last step of the setup):** one line that the system has confirmed (`Gunwale is your default browser.`, or that it isn't) with one short sentence about what comes next, and one button that says what it does there: `Open Windows Settings`, `Make default`, or `Fix` for a file that was moved. No button where the system offers none: the sentence says what to do first. Never a success that the system didn't confirm, and never a question at a later start.
- **Welcome (`gunwale://welcome`):** one `680px` surface with a fixed height, so the buttons never move between steps; only the middle scrolls when space is short. Thin step bars (24px targets) and `Skip setup` on top, `Back` / `Next` at the bottom. Choices are plain selectable rows; the selected one has an accent border and a check. In the import step the strong button is `Import` while a browser is chosen, and the way on says `Continue without importing`; after the import it is `Next` again. On Linux, when the system lacks a package for videos, there is a sixth and last step, after every choice: what is missing, that it is nobody’s fault, the command in monospace with `Copy command` (the strong button then), and `Continue anyway` where `Start browsing` would be. With nothing missing there is no trace of it.
- **Settings:** `236px` sidebar on `--bg-sidebar` and a `760px` column. Each section is a 22px title, then groups: a 15px heading (optional one-line note) and one `.card` of rows. Exclusive choices with explanations are radio rows (`.choice`) inside the card, never a grid of cards. From 1400px the heading moves to the left of its card. The theme picker is a 4-column grid of pure-CSS browser previews for the 18 themes + `Custom`, with the name below each.
  - **Search:** one field at the top of the sidebar (the same `.list-search` height and border as the lists, no shadow). While it has text, the section list gives way to at most 30 results: the name of the setting and, under it in secondary text, the section and group. Up and Down move, Enter opens, Esc clears. The setting that opens is scrolled to the middle and carries an accent outline that fades after 2 seconds; without motion it just appears and goes. No result is one quiet sentence.
  - **Rows of one system:** a row with `data-os` exists only on that system. One with `data-store` exists only in a copy from the Microsoft Store (`yes`) or in every other (`no`). A setting that needs a restart says so under its own row (`data-restart`), and only after it changed.
  - **Live New Tab preview (`Settings → New Tab page`):** controls on the left, a sticky framed `16:10` stage on the right that updates live with background, clock, greeting, search bar, links and notes, with `Open New Tab` under it. The stage has no caption and no second frame.
  - **Updates (`Settings → About`, first group):** the card opens with the available version, only when there is one: its name with the channel in secondary text, one short paragraph, at most five highlights (bold title, one line) and `View full notes on GitHub`. The text is built with `textContent`: release Markdown is never shown. Then one primary button, `Update and restart`, and two quiet ones, `View on GitHub` and `Skip this version`. While it works, a thin progress bar and one line (`Downloading… 39%`, `Checking the file…`, `Restarting…`) replace the buttons. An error is one sentence, and the primary button becomes `Try again`. Under it, two switches: `Automatic updates` and, off with it, `Download and install by itself`. The first is the whole of it: off, nothing is looked for, fetched or installed unless the person presses `Check now`, and nothing on the screen asks to turn it on again. Outside this card a new version shows only as the quiet pill in the top bar. When a version is ready to go in, the pill becomes a notice in the same shape: `1.0-b8 is ready`, the seconds left if the browser is about to restart, and two text buttons, `Restart now` (accent) and `Apply on close`. No dialog, no motion.
  - **Support us (`Settings → About`, after *This browser*):** a group of one row: what the browser costs (nothing), who keeps it (one person, never named), that money is optional, from US$ 3 a month on Patreon, and that it unlocks no feature. One ordinary button, `Support on Patreon`, which opens the page in the same tab. Nowhere else: no popup, banner, note at start or reminder.
- **About (`gunwale://about`):** left-aligned column directly on the page: ship mark, title, one line, then plain label/value rows (`.facts`: version, engine, tabs, blocked, Memory Saver switch), `Check for updates`, text links and the license line. No card.
- **Error (`gunwale://error`, `ui/pages/error.css`) and the other full-page messages:** `.open-page`, a left-aligned `560px` column on flat `--bg-page`, top padding `min(16vh, 136px)`, no card. In order: a 40px line icon in secondary text (`--warning` only for certificates), a 22px title, one sentence with the host in bold, a short "You can try" list (the proxy item expands in place), then the actions side by side: the primary one first (`Try again`), the secondary next to it (`Check the connection`). An address that browsers block has no list and no check: `Try again` and `Go back`. For ad redirects the sentence says where the link really leads and the primary action is `Go straight there`. A file of this computer that the engine can’t show uses the same page with a sheet of paper as its icon: one sentence says what it is, `Open` hands it to the program of the system, `Show in folder` stands beside it, and a program has only the second. It has no code and no `Try again`. A text is shown there whole, in monospace, with the lines ending at the window (`Wrap long lines` in its menu). The engine code sits last in 12px tertiary text. Diagnostics (network, DNS, TCP latency) open below as plain rows with a green or red icon.
- **Statistics (`gunwale://stats`):** a report, not a dashboard: `960px` column on the page, period switch (`Today | 7 days | 30 days | All time`), then "Memory now" (the sum of all processes, two sentences on what they are and how it is counted, a row for each kind, and a button that measures again; nothing is measured by itself), four main figures in one ruled row, two bar charts with axes (visits in accent, blocked in gray), then ranked lists and label/value rows in two columns. No chart library, no cards, no icons in tiles. Days and hours are local time. A period without data shows one empty message. Private windows are never counted.
- **Installed sites (`Install site as app…` in the menu of a tab, Windows):** a popover at the top right (340px), built like the one of the workspaces: the name (the title of the page to begin with) and `Install`, one line on what happens, then the installed ones with their host and a bin. Its window has one row: back, forward when there is something ahead, reload, the name, and the downloads while one runs. The name is never the title of the page. When the page is of another site, its address follows the name.
- **Workspaces (`Workspaces…` in the menu of a tab and of the New Tab page, or a key of the person's choice):** a popover at the top right (340px). A name and one button, which says `Save`, or `Update` when a workspace already has that name; one sentence about what is saved; then the list, a row for each with its number of tabs, or `This window` for the one that the window belongs to. A click opens it in this window when only New Tabs are open, else in a new one. The bin turns into `Delete`, and that second click deletes. Nothing is saved without a click, and private windows have none.
- **Profiles (`Profiles…` in the menu of a tab and of the New Tab page, Settings > Startup, or a key of the person's choice):** a popover like the one of the workspaces: the name of a new one and `Create`, one sentence on what is kept apart, then the list with `This window` or `Open`, a pencil and a bin. The bin asks in the place of the row, and names all that is erased and what stays. With more than one profile each window has a pill beside the Memory Saver with a person and the name, never a colour alone; it opens the popover.
- **Main menu (the button with three lines, `Alt+F`, `src/app/main_menu.rs`):** a context menu of 280px under the button, its right edge on the button's. On top, three actions side by side with an icon over the name: New tab, New window, Private window. Then Bookmarks (which takes the menu's place with the bookmarks and their folders, with a way back), History, Downloads, Extensions (Windows), Time Machine while it is on, Passwords and Settings, each with its keys as the person has them. Then one row for the zoom (−, the percentage, +, full screen), Print, Find in page, Save page as, Save a picture, and what else exists: Workspaces, Profiles, Install site as app, Statistics, About. A row that can do nothing now is dimmed; a private window has no row for what it does not keep. Up and Down go line by line, Left and Right between the buttons of one line, Tab through all of them; Esc closes it and the keyboard goes back to where it was. Built when it opens, dropped with the panel.
- **Context menus & login popups (`ui/overlay/`):** tab, tab group, web page, New Tab and toolbar menus render in the shared `overlay` view (no extra web view): 32px rows with a line icon, label and shortcut. A submenu unfolds in place under its row, because the view cannot draw outside its rectangle. On Linux the page menu is the engine's own. The login save/update and autofill popups reuse the overlay, top right, and act only on a click.
- **Time Machine (`gunwale://timemachine`, `timemachine.css`):** fills the window; the page itself never scrolls. A bar (title, `Pages | Sessions`, search, used space in monospace over a 2px line, the three modes, settings), a `248px` rail with the sites, the head of the site, a line of time (`132px` a snapshot: time and short hash, lines added and removed, path; the oldest on the left), the head of the snapshot with its icon actions, four tabs and the stage, which scrolls alone. Times, hashes, sizes and compared text are monospace. Added is `--success`, removed is `--danger`, over a 12% tint of the line and a stronger one of the changed words; a `+` or `−` always stands next to the colour. A saved page shows in a frame at its own width, scaled down to fit. Sessions are a `960px` column with the same line of time, now vertical. Turned off, as a new profile has it, the toolbar has no button for it (Settings and its shortcut still lead to what was saved, and the row of the button in Settings > Layout is dimmed), a line under the bar says that nothing new is saved, with the button to Settings; the modes, the form for a session and the comparison with the page of today are not there, and everything that was saved can still be read and deleted. The panel of the toolbar button says the same in place of "Save now", and the menu of a page has no "Save snapshot". In Settings the switch is the first card of the section and dims what only matters while it is on.
- **History, Bookmarks, Downloads, Passwords:** `.list-page` (`880px`) > `.list-header` (page links, title and its action, then `.list-search`) > `.list-group` with a day heading > `.list-card` of `.list-row`s (48px, icon, title, quiet detail, time on the right). Row actions appear on hover and on keyboard focus. Rows support inline editing (`.editing`) and every list has an empty state. Build new lists with the helpers in `ui/pages/lists.js`, not from scratch.

Spacing uses a 4px rhythm: 4, 6, 8, 10, 12, 14, 16, 18, 24, 26, 28, 40, 48. Prefer these values. Settings rows are at least 52px tall with `10px 16px` padding. Cards have a 1px `--border-subtle` and `--bg-surface`; do not nest cards inside cards.

## 5. Components

Reuse these classes from `pages.css` instead of making new ones.

| Component | Class | Notes |
|-----------|-------|-------|
| Button | `.btn` | 32px tall. Variants: `.primary` (accent fill), `.danger` (red text), `.ghost` (no border), `.confirm` (armed state) |
| Text field / select | `.field` | 32px tall, `--bg-input`, accent border on focus. `.invalid` for errors |
| Toggle | `input.switch` | A checkbox styled as a 36x20 switch. Use for on/off settings |
| Segmented control | `.segmented` with radios | For 2 to 3 exclusive choices (Layout, Corners, Density). A choice that the layout has no use for stays in its place, off (`data-requires`), with a hint that says for which layout it is; what was chosen is kept |
| Dropdown | `select.field` | For 4 or more choices |
| Setting row | `.setting` (+ `.text`, `.label`, `.hint`) | Label left, control right. `.hint` is secondary text; `.warn` and `.error` for status |
| Card | `.card` | Groups rows. Rows are separated by 1px dividers |
| Group heading | `.group-head`, `.group-title`, `.group-note` | 15px sentence case, optional note |
| Radio row | `.choice` | Exclusive options that need an explanation |
| Label/value rows | `.facts` | Figures and facts, separated by hairlines |
| Swatch | `.swatch` | 22px accent preset |
| Theme swatch card | `.theme-grid`, `.theme-card` | Curated color-theme selector previewing the palette |
| Question | `MB.dialog` (our pages), `Prompt` panel (overlay) | One component, `MB.question` in `ui/shared/question.js`: title, one line on what follows, answers. Destructive actions add an acknowledgement checkbox or a typed word (solid `--scrim`, zero blur) |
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

Icons: inline SVG, 16x16 viewBox, `stroke: currentColor`, `1.5` stroke, round caps and joins, no fill (class `.icon`). Do not mix filled and outlined icons: a filled one means that it is on (star, pin, the half of Split View), always with `aria-pressed` or a label that says so. Tab icons for ordinary sites are a colored monogram (first letter) with a stable hue from the host name; internal pages use the vector Gunwale ship mark (`/assets/ship-mark.svg` via `.ship-mark`).

Custom range sliders (`input[type="range"]` in `tokens.css`, synced via `MB.syncRange`) and refined switches (`34x19px`) replace all raw browser form controls across Chrome, Settings, Overlay, and Welcome.

### Popovers and the overlay (`ui/overlay/`)

Address-bar suggestions, find in page, the bookmark editor, the blocker shield and the downloads list are **panels of one shared overlay view**, not DOM inside the top bar or the page (a popover inside the top bar would be clipped by its height).

- The view is an opaque rectangle over the page. A panel fills it edge to edge: one `--bg-surface`, one hairline, square corners, no inner margin, no shadow. Widths are set from Rust (`src/app/overlay.rs`): bookmark `320px`, shield `340px`, downloads `368px`, find `380px`, question `380px`, tab search `380px`, hover card `280px`, context menu `280px`, password save/autofill popup `330px`, Time Machine `320px`, extensions `340px`, suggestions as wide as the address bar. Height is measured by the page and reported back.
- **Downloads popover (`368px`):** opens under its toolbar button; a short accent mark on the top edge lines up with the button (`--caret-right`). Header: small ship mark, title, and 4 icon buttons (open folder, search, more, close); search and the "more" actions open as a strip that pushes the list down. Rows: file icon, 13px name, connection badge when more than one is used, one line of facts across the full width, a 3px progress bar scaled with `transform`, and only the actions that apply. Double-clicking an active file name (or using the row's action) turns on **Open when done**, shown as a check line on the row; a program is shown in its folder instead of being started, and a click on it does the same where the system would ask nothing. The confirmation briefly takes the footer's place so the list never moves. A download that waits for the person says why in the line of facts and has the two answers under it (`Keep`, `Discard`); one that failed has the reason and `Try again`; one that waits says for what (`Waiting for the server…`, or `Checking the file…` while something like a virus scanner has it), and never shows `0 B` alone. One that runs in another window says so (`Downloading in another window`) and has no buttons here. Footer: `See all downloads`.
- **Blocker shield (`340px`):** state in one sentence, the count of the page as the headline, three quiet count rows, then the actions about this site (a button, *Pause on this site*). Every site has a section of its own at the end, titled *All sites* (in a private window it says that it counts there only), with a switch: a title and another kind of control keep the two apart. Off, the panel keeps the state, that switch and the link to Settings. Under the actions come only the lines that apply: filter lists that are missing (`.note.warn`, `Settings` names them), and a window that the site tried to open by itself, with its host and one text button, `Open it`. The number in the address bar counts that window too, also with the blocker off. A protection that is left out on a site (`accounts.google.com` and the device details) is not listed there and has no switch.
- **Question of a page (`380px`):** in the middle of the page that asks, its top edge 10px over the top bar, where no page can draw. Title: who and what (`mail.google.com wants to open email links`), the site always first and in full, never cut. One line says what the site can do after a yes. Then the reach: `The answer counts until you leave the site`, or the switch `Remember for this site`, which changes the buttons to `Always allow` and `Always block`. The safe answer (`Block`, `Stay`) is the primary button, on the right, and has the focus: `Enter` and `Escape` both refuse. `Allow this time` is a plain button. Messages of a page (`mail.google.com says`) have their text in a bordered `.said` box, so that a site's words never pass for ours, and the focus on `OK`; a sign-in has it on the name, and says when the connection isn't protected. The panel takes no answer in its first 500 ms, and there is never more than one.
- **A question of an extension (Windows)** is the same box as that of a site: `Name asks for more access`, where it came from, what it will be able to do as in the panel, and that it starts again. The keyboard is on `Deny`, `Escape` is a no, a click beside the box says nothing, and the picture is the one of the extension. One that an extension asks for its own removal has `Remove`. What was allowed stands in Settings, with `Take back`.
- **Extensions (`340px`, Windows):** one row for each (picture, name, pin), and what waits for the person in place of the pin's neighbour: `Asks for more`, or `Off`. Before one is added the same panel becomes the question: its picture and `Add …?` as the title, a warning line only when it comes from no store, what it will be able to do as a plain list, the broadest first, with the addresses under a line in `--text-secondary`, and `Cancel` and `Add`. A newer version shows only what is new in it, with `Keep the version I have` and `Allow`. The pin says how it stands: filled in `--accent-text` for one in the toolbar, an outline for one that isn't, with `aria-pressed` and a label that names the state (`Pinned to the toolbar`) and not what a click does; it changes under the pointer, and the row stays where it is. No icon, colour or score says that an extension is safe: nobody here knows. The puzzle in the toolbar exists only while there is an extension; pinned ones stand before it. On the page of an extension in a store the address bar has `Add to …` as text in `--accent-text` (only the puzzle under 800px). The panel of an extension itself is its own page, on white, as large as it says (25 to 800 x 600), without a border of ours. What won't work here is said under what it may do, in the same plain list (`This part of it doesn't work in …`), before the person decides. The store's own button opens this same question and waits for its answer: `Cancel` gives the button back as it was.
- **What an extension has besides its panel (Windows):** a number on its pinned button, bottom right, 9px on the colour that the extension chose. A side panel of 360px at the right of the pages (half the room at most), under a head of 32px with its picture, name and ×, after one hairline; hidden in full screen, and the New Tab page makes room for it. When it opens, the panel of the button closes and the page gets the keyboard. A side panel and a New Tab page of an extension are switches in its row in Settings, off, each with what it costs beside it (a side panel: about 20 MB of RAM plus its page, as measured). The first time an extension asks for its side panel while the switch is off, the `340px` panel says so, with `Later` and `Turn it on`. Its keys are listed with ours in Settings > Shortcuts, under `Extensions`.
- **Dark sites switch (`#dark-sites`, off the toolbar until asked for):** a circle cut in half. Off, only its outline and the cut; on, one half filled and the icon in `--accent`, with `aria-pressed` and a label that says the state. Not a moon: that one is the Memory Saver. One click is the switch of Settings for every website, and both follow each other; "Darken this site" in the menu of a page stays the exception for one site and does not change the button.
- **Toolbar right-click hide/restore menu:** uses the shared `overlay` context menu (`ToolbarContextMenu`), letting users hide or restore optional toolbar icons (Downloads, Private Window, Statistics, etc.) directly from the bar without opening Settings.
- Content starts 15px from the edge with 12px gaps (4px around lists). A popover has a `.head` (icon + `.title`), a `.body`, optional `.section`s split by hairlines, then `.actions` (primary on the right, quiet one on the left).
- Reuse `.btn` (28px here), `.field`, `.icon-btn`, `.row`, `.count-row`, `.switch-row`, `.dl-item`, `.foot` from `overlay.css`. They mirror the `pages.css` look; keep both in step when a component changes.
- The view exists only while it is used. A pointer that rests 40 ms on a panel's button prepares it, so the panel shows with the click; one that nobody opens goes away after 8 s.
- Escape closes a panel and returns focus to the page; opening another panel replaces the current one. Never add a panel that needs a drop shadow to read as raised: the border does that job.
- A new panel needs: a `PanelKind` variant and width in `src/app/overlay.rs`, a render function in `overlay.js`, strings in `en.json`, and any new command in the capability table (`Capability::Overlay`).

## 6. Writing (copy)

- All user-visible text lives in `ui/locales/` (`en`, `pt-BR`, `fr`, `ru`, `tr`, `hi`; 100% key parity enforced by `cargo test` and the CI). Use `data-i18n`, `data-i18n-placeholder`, `data-i18n-title` in HTML, `MB.t()` in JS and `i18n::t()` in Rust. Never type text directly in HTML, JS or Rust.
- Use `{app}` instead of the product name (see `src/branding.rs`).
- Plurals use `...One` and `...Other` keys with `MB.plural()`. French and Hindi use the first for 0 too. Russian has more than two forms, so its `...Other` text must read well with any number ("Загрузок: 3").
- French and Russian run up to 40% longer than English: a label must wrap or its row must stack, never be cut.
- Hindi is written in Devanagari, which the fonts of the list don't have: the engine takes the font of the system for it (Nirmala UI on Windows, Kohinoor on macOS, Noto or Lohit on Linux). Its vowel signs reach above and below the letters, so a fixed height needs room, and `letter-spacing` other than 0 breaks the line that joins the letters.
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
- Do not rely on color alone: sleeping tabs also have a moon and a tooltip, and "not secure" has an icon.
- Respect `prefers-reduced-motion`.

## 8. Rules that protect memory and security

- Internal pages are served with a strict CSP: **no inline `<script>`**, no inline event handlers, no remote assets. Scripts are separate files loaded with `src`. Inline `style` attributes are tolerated by the CSP but should be avoided; prefer classes.
- Do not add libraries, frameworks, web fonts or icon packs.
- A tab answers in the whole height of its row, up to the edge of the screen, and the first one in the corner too (`.tab::after`). The empty part of the row moves the window.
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

- More languages than `en`, `pt-BR`, `fr`, `ru`, `tr` and `hi` can be added by dropping a new `ui/locales/<lang>.json` and adding one entry to `i18n::LOCALES`.
- `overlay.css` repeats some component styles from `pages.css` because the overlay is a separate view with tighter sizes. A shared stylesheet would remove the duplication.
- Settings has no design yet for a full list of paused blocker sites beyond the chips in Privacy. Reuse `.card`, `.setting` and the list rows above. Answers to sites are in Privacy > Site permissions: one row for each site and right, with the answer in words and a remove button.
