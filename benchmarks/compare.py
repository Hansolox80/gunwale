#!/usr/bin/env python3
"""Print a side-by-side Markdown table from benchmark result files.

    python3 benchmarks/compare.py results/phase1-linux-hwaccel-on.json results/phase2-linux-hwaccel-on.json
"""

import json
import sys


def get(d, *path):
    for k in path:
        if not isinstance(d, dict) or k not in d:
            return None
        d = d[k]
    return d


ROWS = [
    ("Release binary (MB)", ("binary_mb",)),
    ("Window mapped (ms, median)", ("startup", "window_ms")),
    ("Cold start: top bar painted (ms)", ("startup", "top_bar_ms")),
    ("Cold start: New Tab painted (ms)", ("startup", "new_tab_ms")),
    ("New Tab idle: browser process PSS (MB)", ("startup", "browser_pss_mb")),
    ("New Tab idle: engine processes PSS (MB)", ("startup", "engine_pss_mb")),
    ("New Tab idle: **total PSS (MB)**", ("startup", "total_pss_mb")),
    ("New Tab idle: total RSS sum (MB)", ("startup", "total_rss_mb")),
    ("New Tab idle: total USS (MB)", ("startup", "total_uss_mb")),
    ("New Tab idle: browser private WS (MB)", ("startup", "browser_private_mb")),
    ("New Tab idle: engine private WS (MB)", ("startup", "engine_private_mb")),
    ("New Tab idle: **total private WS (MB)**", ("startup", "private_mb")),
    ("New Tab idle: total working set sum (MB)", ("startup", "working_set_mb")),
    ("New Tab idle: processes", ("startup", "processes")),
    ("5 tabs loaded: total PSS (MB)", ("tabs", "five_tabs", "total_pss_mb")),
    ("5 tabs loaded: processes", ("tabs", "five_tabs", "processes")),
    ("After Sleep Now: total PSS (MB)", ("tabs", "after_sleep_now", "total_pss_mb")),
    ("After Sleep Now: processes", ("tabs", "after_sleep_now", "processes")),
    ("Simple page: DOMContentLoaded (ms)", ("pageload", "simple.html", "dcl_ms")),
    ("Simple page: load (ms)", ("pageload", "simple.html", "load_ms")),
    ("Ad-heavy page: DOMContentLoaded (ms)", ("pageload", "heavy.html", "dcl_ms")),
    ("Ad-heavy page: load (ms)", ("pageload", "heavy.html", "load_ms")),
    ("Ad-heavy page: subresources loaded", ("pageload", "heavy.html", "resources")),
]


def main():
    files = sys.argv[1:]
    data = [json.load(open(f, encoding="utf-8-sig")) for f in files]
    heads = [f"{d['label']} (accel {d.get('hardware_acceleration', 'on')})" for d in data]
    print("| Metric | " + " | ".join(heads) + " |")
    print("|---|" + "---:|" * len(data))
    for name, path in ROWS:
        vals = [get(d, *path) for d in data]
        print(f"| {name} | " + " | ".join("n/a" if v is None else f"{v:g}" for v in vals) + " |")


if __name__ == "__main__":
    main()
