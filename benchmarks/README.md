# Benchmarks

Reproducible memory, start-up and page-load measurements. Nothing here is
estimated or adjusted: every number is read from the operating system or from
the web engine itself, and the raw per-run values are kept in the JSON files
under `results/`.

## What is measured

| Metric | How |
|---|---|
| **Memory** | The browser process **plus every descendant process** (web engine's web, network and GPU helpers). Linux: `/proc/<pid>/smaps_rollup`. Windows: working set / private bytes of the process tree. The headline number is **PSS** (proportional set size), the only per-process figure that can be summed without counting shared libraries several times. RSS and USS are reported next to it. |
| **Cold start** | From process spawn until pixels show up on screen: the omnibox fill in the top bar, and the New Tab search box. Read from the X server, not from a log line. The first run of every series is discarded (warm-up). |
| **Page load** | The engine's own Navigation Timing API inside the page (`domContentLoadedEventEnd`, `loadEventEnd`), reported to a local HTTP server. |
| **Subresources** | Count of resources the engine actually requested (`performance.getEntriesByType`). |

Memory is sampled `--settle` seconds (default 6) after the state is reached, three
samples, median.

What the window shows while a page opens (light flashes between dark pages, and pictures drawn while nobody
does anything) is a measurement of its own, on Windows: `first_paint.py`. It reads the window from the screen.
Tabs that are dragged from one window to another are tried by `move_tabs.py`, on Windows with the real mouse.
`leftovers.py` (Windows, Linux) closes tabs, windows and the program, and looks for processes that stay.
`layouts.py` (Windows, Linux with X11) says where a page begins in every layout and density, with larger text in the system.

## Scenarios

1. **Idle New Tab**: start, wait for the New Tab page, settle, sample (5 runs, median).
2. **Five tabs, then Sleep Now**: five local pages open and visited, sample; then
   *Sleep Inactive Tabs Now*, sample again.
3. **Simple page / ad-heavy page**: five cold starts each, timings from the page.
   The ad-heavy page requests 4 ad scripts (400 ms server delay each), ad frames,
   tracking pixels and analytics from a third-party host, with EasyList-style
   paths (`/pagead/`, `/ads/`, `/gtag/js`, `/analytics.js`, `/track/pixel`).
   **It shows what the blocker does on pages built from classic ad patterns.
   It says nothing about any particular real website.**

Every scenario runs twice, with **Hardware Acceleration on and off**, because
on a machine without a GPU (cloud container, `llvmpipe`) the accelerated path
costs ~130 MB extra per web process in WebKitGTK; on a real GPU the numbers
differ. Always read both columns.

## Running it

Linux (X11 or Xvfb), needs `python3`, `xdotool`, `Xvfb` (when `$DISPLAY` is not set),
a release build and, for WebKitGTK, `libwebkit2gtk-4.1-dev`:

```sh
benchmarks/run_bench.sh phase2          # builds, runs accel on + off, prints a table
SKIP_BUILD=1 benchmarks/run_bench.sh phase2 --runs 3
python3 benchmarks/compare.py benchmarks/results/phase1-linux-hwaccel-on.json \
                              benchmarks/results/phase2-linux-hwaccel-on.json
```

Useful switches of `bench.py`: `--hwaccel on|off`, `--adblock on|off`,
`--skip startup,tabs,pageload`, `--runs N`, `--settle SECONDS`.
`MB_PROFILE_DIR=<folder>` moves all browser data into one folder, for a clean profile per run.
`compare_browsers.py` (Linux) measures Chromium-based browsers with the same PSS method.
`MB_CACHE_MODEL=viewer|browser|document` selects the WebKitGTK cache model
(see CLAUDE.md, "Memory").

`tabs_bench.py OUT.jsonl ROUNDS TABS LABEL=BINARY [LABEL=BINARY...]` (Linux, macOS) compares two or
more builds in alternating rounds: idle, with tabs awake and with them asleep.

Windows: `benchmarks/run_bench.ps1` (see the header of the script for what it
measures and how it differs). `benchmarks/idle.ps1` lists the processes and their memory
with no tab open; the build on GitHub runs it too.

Each run uses a throw-away profile directory (`HOME`/`XDG_*` point to a temp
folder), so results never depend on cached data from earlier runs. The Windows
scripts set `MB_PROFILE_DIR`: they never touch the profile of whoever runs them.

## Reading the results honestly

- The idle New Tab figure is dominated by the engine. On WebKitGTK one web
  process costs about 60 MB even for an empty page and the browser process about
  60–90 MB, so "50 MB idle" is **not reachable on this engine**; the floor per
  process is documented in CLAUDE.md instead.
- Numbers from a container are not numbers from a laptop. Compare runs from the
  same machine only.
- A single run is noise. Use medians of several runs and look at the raw values
  in the JSON (`startup.runs`).

## Result files

`results/<label>-<platform>-hwaccel-<on|off>.json`, one per label and
acceleration mode. `phase1-*` is the Phase 1 build, `phase2-*` the Phase 2 build.

## Everyday use (`everyday.py`)

One script for Linux and Windows: start, the first letter, the settings, ten light tabs, changing tabs, the wheel,
a film, ten real sites, and memory at each step. The browsers take turns with clean profiles, and the median counts.

```sh
python benchmarks/everyday.py out.jsonl 3 gunwale=target/release/gunwale chrome=/opt/google/chrome/chrome
```

`everyday.yml` runs it on GitHub's computers, where Chrome is the same on both systems: what Gunwale loses there
from one system to the other, and Chrome doesn't, is ours or the engine's. They have no graphics card.
