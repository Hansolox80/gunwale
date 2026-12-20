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
`MB_PROFILE_DIR=<folder>` moves all browser data into one folder (used by the Windows script).
`MB_CACHE_MODEL=viewer|browser|document` selects the WebKitGTK cache model
(see CLAUDE.md, "Memory").

### Windows

`bench.py`, `run_bench.sh` and `compare_browsers.py` are **Linux only** (they need
X11, `xdotool` and `/proc`); on Windows `bench.py` stops with a message pointing
here. Use the PowerShell script, from the repository root, in Windows
PowerShell 5.1 or PowerShell 7 (Rust and the WebView2 Runtime installed):

```powershell
cargo build --release

powershell -ExecutionPolicy Bypass -File benchmarks\run_bench.ps1 -Binary target\release\mbrowser.exe -Label phase2 -HardwareAcceleration on
powershell -ExecutionPolicy Bypass -File benchmarks\run_bench.ps1 -Binary target\release\mbrowser.exe -Label phase2 -HardwareAcceleration off

python benchmarks\compare.py benchmarks\results\phase2-windows-hwaccel-on.json benchmarks\results\phase2-windows-hwaccel-off.json
```

Do not touch the mouse or keyboard and keep the screen on while it runs: cold
start is read from screen pixels. Each run uses a throw-away profile through
`MB_PROFILE_DIR`, so your real settings, tabs and history are not used.

What the Windows script measures: binary size, cold start until the window
shows the top bar, and idle New Tab memory (sum of **private working sets**
of the browser and every WebView2 helper process, plus the plain working-set
sum and the process count). Windows has no PSS, so these numbers are
comparable between Windows runs, not with the Linux PSS figures. Five-tab,
Sleep Now and page-load scenarios are Linux only for now; `compare.py` shows
them as "not measured on Windows".

**Status:** the script has not been run on Windows by its author (no Windows
machine was available). If it stops, it prints why and writes no file.
Please send the output of a failed run.

Add `-Runs N`, `-SettleSeconds N` or `-AdBlocker off` as needed. Results are
written to `benchmarks\results\<label>-windows-hwaccel-<on|off>.json`.

Each run uses a throw-away profile directory (`HOME`/`XDG_*` point to a temp
folder), so results never depend on cached data from earlier runs.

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
