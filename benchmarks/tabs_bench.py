#!/usr/bin/env python3
"""Memory of one or more builds with a New Tab, with N tabs, and once the tabs sleep (Linux, macOS).

usage: tabs_bench.py out.jsonl rounds tabs label=binary [label=binary...] [--lists FILE]

Standard library only. The builds take turns, each run has a profile of its own (MB_PROFILE_DIR) and
the pages come from a server on this computer. The tabs go to sleep by themselves after 5 minutes,
the shortest time in Settings, so a round takes about 7 minutes a build.

Memory is that of the program and all processes of its web engine: PSS on Linux
(/proc/<pid>/smaps_rollup), the physical footprint on macOS (footprint), which is what the Activity
Monitor shows. On macOS the engine's processes belong to the system, so nothing else that uses
WebKit may start during a run. Each number is the median of three readings, one second apart.

--lists: a file with the public ad-block lists of the Standard level, as the browser keeps them.
"""

import json
import os
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

PAGES = Path(__file__).resolve().parent / "pages"
MAC = sys.platform == "darwin"
CONFIG = {
    "onboardingCompleted": True,
    "updates": {"autoCheck": False, "autoInstall": False},
    "performance": {"memorySaver": True, "sleepAfter": "5m"},
    "adblock": {"enabled": True, "autoUpdateLists": False},
}


class Handler(BaseHTTPRequestHandler):
    seen = []

    def log_message(self, *a):
        pass

    def do_GET(self):
        name = self.path.split("?")[0].strip("/")
        file = PAGES / name
        body = file.read_bytes() if file.is_file() else b""
        if name.endswith(".html"):
            Handler.seen.append((time.monotonic(), self.path))
        kinds = {".html": "text/html; charset=utf-8", ".css": "text/css", ".js": "text/javascript"}
        self.send_response(200 if body else 404)
        self.send_header("Content-Type", kinds.get(file.suffix, "application/octet-stream"))
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def processes():
    """pid -> (parent, command)"""
    out = subprocess.run(["ps", "-axo", "pid=,ppid=,comm="], capture_output=True, text=True).stdout
    rows = (line.split(None, 2) for line in out.splitlines())
    return {int(r[0]): (int(r[1]), r[2]) for r in rows if len(r) == 3}


def engine_processes(procs):
    return {pid for pid, (_, name) in procs.items() if "com.apple.WebKit" in name}


def ours(root, before):
    procs = processes()
    if MAC:
        return {root} | (engine_processes(procs) - before)
    found = {root}
    while True:
        more = {pid for pid, (parent, _) in procs.items() if parent in found} - found
        if not more:
            return found
        found |= more


def footprint(pid):
    """MB of a process, or None when it has ended."""
    if MAC:
        out = subprocess.run(["sudo", "-n", "footprint", str(pid)], capture_output=True, text=True).stdout
        m = re.search(r"Footprint:\s*([\d.]+)\s*(KB|MB|GB)", out)
        return float(m[1]) * {"KB": 1 / 1024, "MB": 1, "GB": 1024}[m[2]] if m else None
    try:
        text = Path(f"/proc/{pid}/smaps_rollup").read_text()
    except OSError:
        return None
    m = re.search(r"^Pss:\s+(\d+) kB", text, re.M)
    return int(m[1]) / 1024 if m else None


def read(root, before):
    each = {pid: footprint(pid) for pid in ours(root, before)}
    each = {pid: mb for pid, mb in each.items() if mb is not None}
    return {"total": round(sum(each.values()), 1), "program": round(each.get(root, 0), 1), "processes": len(each)}


def memory(root, before):
    reads = []
    for i in range(3):
        time.sleep(1 if i else 0)
        reads.append(read(root, before))
    return sorted(reads, key=lambda r: r["total"])[1]


def run(binary, server, tabs, lists):
    profile = Path(tempfile.mkdtemp(prefix="gw-bench-"))
    (profile / "config").mkdir()
    (profile / "config" / "config.json").write_text(json.dumps(CONFIG))
    if lists:
        folder = profile / "data" / "content-filters"
        folder.mkdir(parents=True)
        shutil.copy(lists, folder / "adblock-standard.txt")
    env = {**os.environ, "MB_PROFILE_DIR": str(profile)}
    before = engine_processes(processes())
    quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL, "env": env}
    browser = subprocess.Popen([binary], **quiet)
    try:
        time.sleep(30)
        out = {"idle": memory(browser.pid, before)}
        for n in range(tabs):
            asked = f"/tab{n % 5 + 1}.html?{n}"
            subprocess.run([binary, f"http://127.0.0.1:{server.server_port}{asked}"], timeout=30, **quiet)
            end = time.monotonic() + 20
            while time.monotonic() < end and not any(path == asked for _, path in Handler.seen):
                time.sleep(0.05)
            time.sleep(1)
        out["opened"] = len({path for _, path in Handler.seen})
        time.sleep(25)
        out["awake"] = memory(browser.pid, before)
        # Five minutes, up to 30 s until the browser looks at the clock, and time for the engine.
        time.sleep(5 * 60 + 30 + 45)
        out["asleep"] = memory(browser.pid, before)
        return out
    finally:
        Handler.seen.clear()
        browser.terminate()
        try:
            browser.wait(15)
        except subprocess.TimeoutExpired:
            browser.kill()
        time.sleep(3)
        shutil.rmtree(profile, ignore_errors=True)


def main():
    args = sys.argv[1:]
    lists = None
    if "--lists" in args:
        at = args.index("--lists")
        lists = args[at + 1]
        del args[at:at + 2]
    out, rounds, tabs = args[0], int(args[1]), int(args[2])
    builds = [a.split("=", 1) for a in args[3:]]
    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    results = {}
    with open(out, "a", encoding="utf-8") as f:
        for r in range(rounds):
            for label, binary in builds:
                got = run(binary, server, tabs, lists)
                f.write(json.dumps({"round": r, "build": label, "tabs": tabs, "lists": bool(lists), **got}) + "\n")
                f.flush()
                print(r, label, json.dumps(got), flush=True)
                for state in ("idle", "awake", "asleep"):
                    results.setdefault((label, state), []).append(got[state])
    print(f"\n{'':10}{'state':>8}{'total MB':>10}{'program':>10}{'processes':>11}   all totals")
    for (label, state), reads in results.items():
        middle = [statistics.median(r[k] for r in reads) for k in ("total", "program", "processes")]
        print(f"{label:10}{state:>8}{middle[0]:>10.1f}{middle[1]:>10.1f}{middle[2]:>11g}   {[r['total'] for r in reads]}")


if __name__ == "__main__":
    main()
