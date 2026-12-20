#!/usr/bin/env python3
"""Print a side-by-side Markdown table from benchmark result files.

Pass one or more result files written by bench.py (Linux) or run_bench.ps1
(Windows). Files of both kinds can be mixed.

    python3 benchmarks/compare.py results/phase1-linux-hwaccel-on.json results/phase2-linux-hwaccel-on.json
    python benchmarks\\compare.py benchmarks\\results\\phase2-windows-hwaccel-on.json

Nothing is estimated: a value the file does not contain is shown as
"not in file" (scenario skipped or missing) or "not measured on Windows"
(metric the Windows script does not collect), never as an empty cell.
Exit status: 0 on success, 2 on bad usage or an unreadable file.
"""

import json
import os
import sys

USAGE = (
    "usage: compare.py RESULT.json [RESULT.json ...]\n"
    "  Result files are written by bench.py (Linux) or run_bench.ps1 (Windows)\n"
    "  into benchmarks/results/. Run a benchmark first, for example on Windows:\n"
    "    powershell -ExecutionPolicy Bypass -File benchmarks\\run_bench.ps1 "
    "-Binary target\\release\\mbrowser.exe -Label phase2\n"
    "    python benchmarks\\compare.py benchmarks\\results\\phase2-windows-hwaccel-on.json"
)

NOT_ON_WINDOWS = object()

# (row name, path in a bench.py file, path in a run_bench.ps1 file or NOT_ON_WINDOWS)
ROWS = [
    ("Release binary (MB)", ("binary_mb",), ("binary_mb",)),
    ("Window mapped (ms, median)", ("startup", "window_ms"), NOT_ON_WINDOWS),
    ("Cold start: top bar painted (ms)", ("startup", "top_bar_ms"), ("startup", "painted_ms")),
    ("Cold start: New Tab painted (ms)", ("startup", "new_tab_ms"), NOT_ON_WINDOWS),
    ("New Tab idle: browser process PSS (MB)", ("startup", "browser_pss_mb"), NOT_ON_WINDOWS),
    ("New Tab idle: engine processes PSS (MB)", ("startup", "engine_pss_mb"), NOT_ON_WINDOWS),
    ("New Tab idle: **total PSS (MB)** (Windows: sum of private working sets)",
     ("startup", "total_pss_mb"), ("startup", "private_mb")),
    ("New Tab idle: total RSS sum (MB) (Windows: sum of working sets)",
     ("startup", "total_rss_mb"), ("startup", "working_set_mb")),
    ("New Tab idle: total USS (MB)", ("startup", "total_uss_mb"), NOT_ON_WINDOWS),
    ("New Tab idle: processes", ("startup", "processes"), ("startup", "processes")),
    ("5 tabs loaded: total PSS (MB)", ("tabs", "five_tabs", "total_pss_mb"), NOT_ON_WINDOWS),
    ("5 tabs loaded: processes", ("tabs", "five_tabs", "processes"), NOT_ON_WINDOWS),
    ("After Sleep Now: total PSS (MB)", ("tabs", "after_sleep_now", "total_pss_mb"), NOT_ON_WINDOWS),
    ("After Sleep Now: processes", ("tabs", "after_sleep_now", "processes"), NOT_ON_WINDOWS),
    ("Simple page: DOMContentLoaded (ms)", ("pageload", "simple.html", "dcl_ms"), NOT_ON_WINDOWS),
    ("Simple page: load (ms)", ("pageload", "simple.html", "load_ms"), NOT_ON_WINDOWS),
    ("Ad-heavy page: DOMContentLoaded (ms)", ("pageload", "heavy.html", "dcl_ms"), NOT_ON_WINDOWS),
    ("Ad-heavy page: load (ms)", ("pageload", "heavy.html", "load_ms"), NOT_ON_WINDOWS),
    ("Ad-heavy page: subresources loaded", ("pageload", "heavy.html", "resources"), NOT_ON_WINDOWS),
]


def get(d, *path):
    for k in path:
        if not isinstance(d, dict) or k not in d:
            return None
        d = d[k]
    return d


def fail(msg):
    print(f"compare.py: {msg}", file=sys.stderr)
    sys.exit(2)


def load(path):
    try:
        with open(path, encoding="utf-8-sig") as f:  # utf-8-sig: PowerShell writes a BOM
            data = json.load(f)
    except FileNotFoundError:
        fail(f"file not found: {path}")
    except (OSError, ValueError) as e:
        fail(f"cannot read {path}: {e}")
    if not isinstance(data, dict) or "label" not in data:
        fail(f"{path} is not a benchmark result file (no 'label' field)")
    return data


def cell(d, windows_path_or_marker, linux_path):
    is_windows = d.get("platform") == "windows"
    path = windows_path_or_marker if is_windows else linux_path
    if path is NOT_ON_WINDOWS:
        return "not measured on Windows"
    v = get(d, *path)
    if v is None:
        return "not in file"
    return f"{v:g}" if isinstance(v, (int, float)) else str(v)


def main():
    files = sys.argv[1:]
    if not files or files[0] in ("-h", "--help"):
        print(USAGE, file=sys.stderr if not files else sys.stdout)
        sys.exit(2 if not files else 0)
    data = [load(f) for f in files]
    heads = []
    for d in data:
        plat = d.get("platform", "linux")
        heads.append(f"{d['label']} ({plat}, accel {d.get('hardware_acceleration', 'on')})")
    print("| Metric | " + " | ".join(heads) + " |")
    print("|---|" + "---:|" * len(data))
    for name, linux_path, win_path in ROWS:
        cells = [cell(d, win_path, linux_path) for d in data]
        if all(c in ("not measured on Windows", "not in file") for c in cells):
            continue  # nothing to show in any column
        print(f"| {name} | " + " | ".join(cells) + " |")
    if any(d.get("platform") == "windows" for d in data):
        print(
            "\nWindows has no PSS. Its memory rows show the sum of private working "
            "sets of the browser and every descendant process (and, in the next row, "
            "the plain working-set sum). They are comparable between Windows runs, "
            "not with Linux PSS.",
            file=sys.stderr,
        )


if __name__ == "__main__":
    main()
