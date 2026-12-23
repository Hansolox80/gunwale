#!/usr/bin/env python3
"""Reproducible memory / startup / page-load benchmark (Linux, X11).

Standard library only. Drives the real release binary under an isolated
profile, a local HTTP server and (when no display is available) Xvfb.

Everything measured here is the real thing:
  * memory = the browser process **plus every descendant process** (WebKit
    web/network processes, sandbox helpers), read from /proc/<pid>/smaps_rollup.
    PSS is the headline number because it is the only per-process figure that
    can be summed without counting shared libraries several times.
  * page timings come from the engine's own Navigation Timing API inside the
    page (domContentLoadedEventEnd / loadEventEnd), reported to the server.
  * cold start is measured from process spawn until the top bar (and the New
    Tab page) are actually painted on screen, by reading pixels from X.

See benchmarks/README.md for the protocol.
"""

import argparse
import ctypes
import ctypes.util
import json
import os
import random
import shutil
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
PAGES = HERE / "pages"

# Colours from ui/shared/tokens.css.
BG_SURFACE = (0x14, 0x18, 0x20)  # omnibox / New Tab search box fill


# ---------------------------------------------------------------------------
# Local HTTP server
# ---------------------------------------------------------------------------

class Server:
    def __init__(self):
        self.reports = []
        self.cond = threading.Condition()
        self.requests = 0
        server = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *a):
                pass

            def _send(self, code, ctype, body, cache=True):
                self.send_response(code)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(body)))
                if cache:
                    self.send_header("Cache-Control", "max-age=3600")
                self.end_headers()
                self.wfile.write(body)

            def do_POST(self):
                length = int(self.headers.get("Content-Length") or 0)
                data = self.rfile.read(length)
                if self.path == "/report":
                    try:
                        rep = json.loads(data)
                    except ValueError:
                        rep = None
                    if rep:
                        with server.cond:
                            server.reports.append(rep)
                            server.cond.notify_all()
                self._send(204, "text/plain", b"", cache=False)

            def do_GET(self):
                server.requests += 1
                path, _, query = self.path.partition("?")
                params = dict(p.split("=", 1) for p in query.split("&") if "=" in p)
                delay = int(params.get("delay", "0"))
                if delay:
                    time.sleep(delay / 1000)
                if path.startswith("/img/"):
                    w, h = int(params.get("w", "64")), int(params.get("h", "64"))
                    return self._send(200, "image/svg+xml", svg_image(path, w, h))
                if path.startswith("/pagead/") or path.startswith("/gtag/") or path == "/analytics.js":
                    return self._send(200, "text/javascript", AD_SCRIPT)
                if path.startswith("/ads/"):
                    return self._send(200, "text/html", AD_FRAME)
                if path.startswith("/track/"):
                    return self._send(200, "image/gif", PIXEL_GIF)
                name = path.lstrip("/") or "simple.html"
                file = (PAGES / name).resolve()
                if PAGES not in file.parents or not file.is_file():
                    return self._send(404, "text/plain", b"not found")
                body = file.read_bytes().replace(b"{PORT}", str(server.port).encode())
                ctype = {"html": "text/html; charset=utf-8", "css": "text/css", "js": "text/javascript"}.get(
                    file.suffix.lstrip("."), "application/octet-stream")
                self._send(200, ctype, body, cache=file.suffix != ".html")

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.httpd.daemon_threads = True
        # The browser is killed between runs; dropped keep-alive sockets are expected.
        self.httpd.handle_error = lambda *_: None
        self.port = self.httpd.server_address[1]
        threading.Thread(target=self.httpd.serve_forever, daemon=True).start()

    def url(self, page):
        return f"http://127.0.0.1:{self.port}/{page}"

    def wait_report(self, page, timeout):
        deadline = time.time() + timeout
        with self.cond:
            while True:
                for i, r in enumerate(self.reports):
                    if r.get("page") == "/" + page:
                        return self.reports.pop(i)
                left = deadline - time.time()
                if left <= 0:
                    return None
                self.cond.wait(left)

    def clear(self):
        with self.cond:
            self.reports.clear()


def svg_image(path, w, h):
    hue = sum(path.encode()) % 360
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}">'
            f'<rect width="100%" height="100%" fill="hsl({hue},40%,70%)"/></svg>').encode()


# A simulated ad/tracker script: a bit of CPU work plus a beacon, like real ad tags.
AD_SCRIPT = b"""(function(){var t=Date.now();while(Date.now()-t<25){}
var i=new Image();i.src='/track/beacon.gif?delay=200&r='+Math.random();})();"""
AD_FRAME = b"<!doctype html><body style='margin:0;background:#fc0'><script src='/pagead/frame.js?delay=300'></script>Ad</body>"
PIXEL_GIF = bytes.fromhex("47494638396101000100800000ffffff00000021f90401000000002c00000000010001000002024401003b")


# ---------------------------------------------------------------------------
# X11 helpers (ctypes, no external modules)
# ---------------------------------------------------------------------------

class XImage(ctypes.Structure):
    _fields_ = [
        ("width", ctypes.c_int), ("height", ctypes.c_int), ("xoffset", ctypes.c_int),
        ("format", ctypes.c_int), ("data", ctypes.POINTER(ctypes.c_ubyte)),
        ("byte_order", ctypes.c_int), ("bitmap_unit", ctypes.c_int), ("bitmap_bit_order", ctypes.c_int),
        ("bitmap_pad", ctypes.c_int), ("depth", ctypes.c_int), ("bytes_per_line", ctypes.c_int),
        ("bits_per_pixel", ctypes.c_int),
    ]


class X11:
    def __init__(self, display):
        lib = ctypes.util.find_library("X11")
        if not lib:
            raise SystemExit("libX11 not found")
        self.x = ctypes.CDLL(lib)
        self.x.XOpenDisplay.restype = ctypes.c_void_p
        self.x.XOpenDisplay.argtypes = [ctypes.c_char_p]
        self.x.XDefaultRootWindow.restype = ctypes.c_ulong
        self.x.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
        self.x.XGetImage.restype = ctypes.POINTER(XImage)
        self.x.XGetImage.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_int,
                                     ctypes.c_uint, ctypes.c_uint, ctypes.c_ulong, ctypes.c_int]
        self.x.XFree.argtypes = [ctypes.c_void_p]
        self.dpy = self.x.XOpenDisplay(display.encode())
        if not self.dpy:
            raise SystemExit(f"cannot open display {display}")
        self.root = self.x.XDefaultRootWindow(self.dpy)

    def region(self, x, y, w, h):
        """Returns rows of (r, g, b) tuples, or None if the grab failed."""
        img = self.x.XGetImage(self.dpy, self.root, x, y, w, h, 0xFFFFFFFF, 2)  # ZPixmap
        if not img:
            return None
        im = img.contents
        bpp = im.bits_per_pixel // 8
        rows = []
        for yy in range(im.height):
            row = []
            base = yy * im.bytes_per_line
            for xx in range(im.width):
                o = base + xx * bpp
                row.append((im.data[o + 2], im.data[o + 1], im.data[o]))
            rows.append(row)
        self.x.XFree(im.data)
        self.x.XFree(img)
        return rows


def close(c, ref, tol=3):
    return all(abs(a - b) <= tol for a, b in zip(c, ref))


# ---------------------------------------------------------------------------
# Process / memory helpers
# ---------------------------------------------------------------------------

def descendants(root_pid):
    children = {}
    for d in os.listdir("/proc"):
        if not d.isdigit():
            continue
        try:
            with open(f"/proc/{d}/stat") as f:
                stat = f.read()
            ppid = int(stat[stat.rfind(")") + 2:].split()[1])
        except (OSError, ValueError, IndexError):
            continue
        children.setdefault(ppid, []).append(int(d))
    out, stack = [], [root_pid]
    while stack:
        pid = stack.pop()
        out.append(pid)
        stack.extend(children.get(pid, []))
    return out


def smaps(pid):
    vals = {}
    try:
        with open(f"/proc/{pid}/smaps_rollup") as f:
            for line in f:
                parts = line.split()
                if len(parts) >= 2 and parts[0].endswith(":") and parts[1].isdigit():
                    vals[parts[0][:-1]] = int(parts[1])
        with open(f"/proc/{pid}/comm") as f:
            name = f.read().strip()
    except OSError:
        return None
    return {
        "pid": pid,
        "name": name,
        "rss_kb": vals.get("Rss", 0),
        "pss_kb": vals.get("Pss", 0),
        "uss_kb": vals.get("Private_Clean", 0) + vals.get("Private_Dirty", 0),
    }


def memory_snapshot(root_pid):
    procs = [p for p in (smaps(pid) for pid in descendants(root_pid)) if p and p["rss_kb"] > 0]
    total = lambda k: round(sum(p[k] for p in procs) / 1024, 1)
    browser = next((p for p in procs if p["pid"] == root_pid), None)
    engine = [p for p in procs if p["pid"] != root_pid]
    return {
        "processes": len(procs),
        "browser_pss_mb": round(browser["pss_kb"] / 1024, 1) if browser else 0,
        "browser_rss_mb": round(browser["rss_kb"] / 1024, 1) if browser else 0,
        "engine_pss_mb": round(sum(p["pss_kb"] for p in engine) / 1024, 1),
        "engine_rss_mb": round(sum(p["rss_kb"] for p in engine) / 1024, 1),
        "total_pss_mb": total("pss_kb"),
        "total_rss_mb": total("rss_kb"),
        "total_uss_mb": total("uss_kb"),
        "detail": [{**p, "pss_mb": round(p["pss_kb"] / 1024, 1)} for p in procs],
    }


def settled_memory(pid, settle, samples=3):
    """Wait `settle` seconds, then take `samples` snapshots 1 s apart and keep
    the one with the median total PSS (avoids catching a transient spike)."""
    time.sleep(settle)
    snaps = []
    for _ in range(samples):
        snaps.append(memory_snapshot(pid))
        time.sleep(1)
    snaps.sort(key=lambda s: s["total_pss_mb"])
    return snaps[len(snaps) // 2]


# ---------------------------------------------------------------------------
# Browser control
# ---------------------------------------------------------------------------

class Browser:
    def __init__(self, binary, env, session=None, config=None):
        self.home = Path(tempfile.mkdtemp(prefix="mb-bench-"))
        e = dict(env)
        e.update({
            "HOME": str(self.home),
            "XDG_CONFIG_HOME": str(self.home / "config"),
            "XDG_DATA_HOME": str(self.home / "data"),
            "XDG_CACHE_HOME": str(self.home / "cache"),
            "XDG_STATE_HOME": str(self.home / "state"),
            "RUST_LOG": "warn",
        })
        cfg_dir = self.home / "config" / "gunwale"
        cfg_dir.mkdir(parents=True)
        if session is not None:
            (cfg_dir / "session.json").write_text(json.dumps(session))
        if config is not None:
            (cfg_dir / "config.json").write_text(json.dumps(config))
        self.t0 = time.perf_counter()
        self.proc = subprocess.Popen([binary], env=e, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
                                     start_new_session=True)
        threading.Thread(target=self._drain, daemon=True).start()
        self.window = None

    def _drain(self):
        for _ in self.proc.stderr:
            pass

    def elapsed_ms(self):
        return round((time.perf_counter() - self.t0) * 1000, 1)

    def find_window(self, timeout=20):
        deadline = time.time() + timeout
        while time.time() < deadline:
            out = subprocess.run(["xdotool", "search", "--pid", str(self.proc.pid)],
                                 capture_output=True, text=True).stdout.split()
            for wid in out:
                geo = subprocess.run(["xdotool", "getwindowgeometry", "--shell", wid],
                                     capture_output=True, text=True).stdout
                g = dict(line.split("=", 1) for line in geo.split() if "=" in line)
                if int(g.get("WIDTH", 0)) > 400:
                    self.window = (wid, int(g["X"]), int(g["Y"]), int(g["WIDTH"]), int(g["HEIGHT"]))
                    return self.window
            time.sleep(0.005)
        return None

    def key(self, keys):
        # Real (XTEST) key events: engines ignore synthetic XSendEvent input.
        subprocess.run(["xdotool", "windowfocus", self.window[0]], stderr=subprocess.DEVNULL)
        subprocess.run(["xdotool", "key", "--clearmodifiers", keys], stderr=subprocess.DEVNULL)

    def click(self, x, y):
        _, wx, wy, _, _ = self.window
        subprocess.run(["xdotool", "mousemove", str(wx + x), str(wy + y), "click", "1"])

    def stop(self):
        try:
            os.killpg(self.proc.pid, signal.SIGTERM)
            self.proc.wait(timeout=5)
        except (ProcessLookupError, subprocess.TimeoutExpired):
            try:
                os.killpg(self.proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        # Engine helpers may have left the process group; kill stragglers.
        time.sleep(0.3)
        shutil.rmtree(self.home, ignore_errors=True)


def wait_painted(x11, br, timeout=20):
    """Returns (top_bar_ms, new_tab_ms): the moment a pixel of the omnibox fill
    shows up in the top bar, and the moment the New Tab search box shows up
    in the content area (both read from the screen)."""
    _, wx, wy, w, h = br.window
    cx = wx + w // 2
    bar_ms = page_ms = None
    deadline = time.time() + timeout
    while time.time() < deadline and (bar_ms is None or page_ms is None):
        col = x11.region(cx, wy, 1, h)
        if col:
            ys = [i for i, row in enumerate(col) if close(row[0], BG_SURFACE)]
            if bar_ms is None and any(y < 100 for y in ys):
                bar_ms = br.elapsed_ms()
            if page_ms is None and any(y > 120 for y in ys):
                page_ms = br.elapsed_ms()
        time.sleep(0.002)
    return bar_ms, page_ms


def find_sleep_pill(x11, br):
    """The Memory Saver pill of the tab row: from the right, the first shape whose top edge is a
    straight line. The window buttons next to it are thin glyphs, never wider than 12 pixels."""
    _, wx, wy, w, _ = br.window
    rows = x11.region(wx, wy, w, 24) or []
    # Bare tab row: what fills most of the end of each line, where no tab reaches.
    bare = [statistics.mode(row[-200:]) for row in rows]
    for x_end in range(w - 1, w // 2, -1):
        for y, row in enumerate(rows):
            line, base = row[x_end], bare[y]
            if close(line, base, 6):
                continue
            start = x_end
            while start > 0 and close(row[start - 1], line, 2):
                start -= 1
            # Wider than a button and narrower than a tab.
            if 14 <= x_end - start <= 80:
                return ((start + x_end) // 2, y + 12)
    raise RuntimeError("the Memory Saver pill is not on the tab row")


# ---------------------------------------------------------------------------
# Scenarios
# ---------------------------------------------------------------------------

def scenario_startup(binary, env, x11, runs, settle, config):
    results = []
    for i in range(runs + 1):
        br = Browser(binary, env, config=config)
        try:
            if not br.find_window():
                raise RuntimeError("window never appeared")
            win_ms = br.elapsed_ms()
            bar_ms, page_ms = wait_painted(x11, br)
            mem = settled_memory(br.proc.pid, settle) if i > 0 else None
        finally:
            br.stop()
        if i == 0:
            print(f"  warm-up run discarded (window {win_ms} ms)", flush=True)
            continue
        print(f"  run {i}: window {win_ms} ms, top bar {bar_ms} ms, new tab {page_ms} ms, "
              f"total PSS {mem['total_pss_mb']} MB ({mem['processes']} processes)", flush=True)
        results.append({"window_ms": win_ms, "top_bar_ms": bar_ms, "new_tab_ms": page_ms, "memory": mem})
    return results


def scenario_tabs(binary, env, x11, server, settle, config):
    session = {"tabs": [{"url": server.url(f"tab{n}.html"), "title": f"Tab {n}", "pinned": False}
                        for n in range(1, 6)], "activeIndex": 0}
    br = Browser(binary, env, session=session, config=config)
    try:
        if not br.find_window():
            raise RuntimeError("window never appeared")
        wait_painted(x11, br, timeout=8)
        time.sleep(2)
        # Restored tabs start asleep; visit each one so all five are loaded.
        for n in range(2, 6):
            br.key(f"ctrl+{n}")
            time.sleep(2.5)
        br.key("ctrl+1")
        five = settled_memory(br.proc.pid, settle)
        print(f"  5 tabs loaded: total PSS {five['total_pss_mb']} MB ({five['processes']} processes)", flush=True)
        x, y = find_sleep_pill(x11, br)
        br.click(x, y)
        slept = settled_memory(br.proc.pid, settle)
        if not 0 < slept["processes"] < five["processes"]:
            raise RuntimeError("no tab went to sleep: the click missed the Memory Saver pill")
        print(f"  after Sleep Now: total PSS {slept['total_pss_mb']} MB ({slept['processes']} processes)", flush=True)
    finally:
        br.stop()
    return {"five_tabs": five, "after_sleep_now": slept}


def scenario_pageload(binary, env, server, page, runs, config):
    rounds = []
    for i in range(runs):
        server.clear()
        session = {"tabs": [{"url": server.url(page), "title": "", "pinned": False}], "activeIndex": 0}
        br = Browser(binary, env, session=session, config=config)
        try:
            rep = server.wait_report(page, timeout=40)
        finally:
            br.stop()
        if not rep:
            print(f"  {page} run {i + 1}: no report (timeout)", flush=True)
            continue
        print(f"  {page} run {i + 1}: DOMContentLoaded {rep['dcl']:.0f} ms, load {rep['load']:.0f} ms, "
              f"{rep['resources']} subresources", flush=True)
        rounds.append(rep)
    med = lambda k: round(statistics.median(r[k] for r in rounds), 1) if rounds else None
    return {"runs": rounds, "dcl_ms": med("dcl"), "load_ms": med("load"), "resources": med("resources")}


def median_of(results, path):
    vals = []
    for r in results:
        v = r
        for k in path:
            v = v.get(k) if isinstance(v, dict) else None
        if v is not None:
            vals.append(v)
    return round(statistics.median(vals), 1) if vals else None


def start_display(args):
    if os.environ.get("DISPLAY") and not args.xvfb:
        return os.environ["DISPLAY"], None
    for n in range(99, 120):
        if not os.path.exists(f"/tmp/.X11-unix/X{n}"):
            break
    disp = f":{n}"
    xvfb = subprocess.Popen(["Xvfb", disp, "-screen", "0", "1920x1080x24", "-nolisten", "tcp"],
                            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for _ in range(100):
        if os.path.exists(f"/tmp/.X11-unix/X{n}"):
            break
        time.sleep(0.05)
    return disp, xvfb


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--bin", required=True, help="path to the release binary")
    ap.add_argument("--label", required=True, help="name for this result set, e.g. phase1")
    ap.add_argument("--out", required=True, help="JSON file to write")
    ap.add_argument("--runs", type=int, default=5)
    ap.add_argument("--settle", type=float, default=6.0, help="seconds to wait before sampling memory")
    ap.add_argument("--xvfb", action="store_true", help="always use a private Xvfb display")
    ap.add_argument("--skip", default="", help="comma list: startup,tabs,pageload")
    ap.add_argument("--hwaccel", choices=["on", "off"], default="on",
                    help="Hardware Acceleration setting written to config.json (default: on, the app default)")
    ap.add_argument("--adblock", choices=["on", "off"], default="on",
                    help="Ad & Tracker Blocker setting (Phase 2+; ignored by Phase 1 builds). Default: on, the app default")
    args = ap.parse_args()

    binary = str(Path(args.bin).resolve())
    skip = set(filter(None, args.skip.split(",")))
    disp, xvfb = start_display(args)
    os.environ["DISPLAY"] = disp  # also used by xdotool
    env = dict(os.environ)
    dbus = None
    if shutil.which("dbus-daemon") and "DBUS_SESSION_BUS_ADDRESS" not in os.environ:
        dbus = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--print-address"],
                                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        env["DBUS_SESSION_BUS_ADDRESS"] = dbus.stdout.readline().strip()
    x11 = X11(disp)
    server = Server()
    # The settings under test. Besides them: the first-run assistant would open in place of the
    # saved tabs, and a check for updates would add network noise. Everything else stays default.
    config = {"onboardingCompleted": True,
              "updates": {"autoCheck": False},
              "performance": {"hardwareAcceleration": args.hwaccel == "on"},
              "privacy": {"adBlocker": args.adblock == "on"}}

    result = {
        "label": args.label,
        "binary": binary,
        "hardware_acceleration": args.hwaccel,
        "ad_blocker": args.adblock,
        "binary_mb": round(os.path.getsize(binary) / (1024 * 1024), 2),
        "date": time.strftime("%Y-%m-%d %H:%M:%S"),
        "host": {
            "kernel": os.uname().release,
            "cpus": os.cpu_count(),
            "display": "Xvfb" if xvfb else disp,
            "webkitgtk": subprocess.run(["pkg-config", "--modversion", "webkit2gtk-4.1"],
                                        capture_output=True, text=True).stdout.strip(),
        },
    }
    print(f"[{args.label}] binary {result['binary_mb']} MB", flush=True)
    try:
        if "startup" not in skip:
            print("Cold start + idle New Tab memory", flush=True)
            runs = scenario_startup(binary, env, x11, args.runs, args.settle, config)
            result["startup"] = {
                "runs": runs,
                "window_ms": median_of(runs, ["window_ms"]),
                "top_bar_ms": median_of(runs, ["top_bar_ms"]),
                "new_tab_ms": median_of(runs, ["new_tab_ms"]),
                "total_pss_mb": median_of(runs, ["memory", "total_pss_mb"]),
                "total_rss_mb": median_of(runs, ["memory", "total_rss_mb"]),
                "total_uss_mb": median_of(runs, ["memory", "total_uss_mb"]),
                "browser_pss_mb": median_of(runs, ["memory", "browser_pss_mb"]),
                "engine_pss_mb": median_of(runs, ["memory", "engine_pss_mb"]),
                "processes": median_of(runs, ["memory", "processes"]),
            }
        if "tabs" not in skip:
            print("Five tabs, then Sleep Now", flush=True)
            result["tabs"] = scenario_tabs(binary, env, x11, server, args.settle, config)
        if "pageload" not in skip:
            print("Page load timing (local server)", flush=True)
            result["pageload"] = {p: scenario_pageload(binary, env, server, p, args.runs, config)
                                  for p in ("simple.html", "heavy.html")}
    finally:
        server.httpd.shutdown()
        if dbus:
            dbus.terminate()
        if xvfb:
            xvfb.terminate()
    Path(args.out).parent.mkdir(parents=True, exist_ok=True)
    Path(args.out).write_text(json.dumps(result, indent=2))
    print(f"wrote {args.out}")


if __name__ == "__main__":
    main()
