"""The edges of the window and the bar between two pages on Linux, with the real mouse.

    xvfb-run -a -s "-screen 0 1600x1000x24" python benchmarks/window_edges.py target/debug/gunwale openbox [look]

The window has no frame of the system, so its own edges have to show the arrows and follow the mouse. In the page
the pointer has to be the page's again, and a window that fills the screen has no edges to take. Over the bar of
Split View the pointer has to stay the one for moving it. `look` is a part of the setting `appearance` as JSON.
Needs xdotool, wmctrl and xwininfo.
"""

import ctypes
import http.server
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

PAGE = b"""<!doctype html><title>edges</title><style>body{margin:0;height:3000px}a{display:block;height:300px;
background:#ccc}</style><a href=/x></a>"""
failures = []


class Picture(ctypes.Structure):
    _fields_ = [(name, ctypes.c_short) for name in ("x", "y", "width", "height", "xhot", "yhot")]
    _fields_ += [("serial", ctypes.c_ulong), ("pixels", ctypes.c_void_p), ("atom", ctypes.c_ulong), ("name", ctypes.c_char_p)]


fixes, x11 = ctypes.CDLL("libXfixes.so.3"), ctypes.CDLL("libX11.so.6")
x11.XOpenDisplay.restype = ctypes.c_void_p
fixes.XFixesGetCursorImage.restype = ctypes.POINTER(Picture)
fixes.XFixesGetCursorImage.argtypes = [ctypes.c_void_p]
display = ctypes.c_void_p(x11.XOpenDisplay(None))
numbers = [ctypes.c_int(n) for n in (0, 0, 4, 0)]
fixes.XFixesQueryExtension(display, ctypes.byref(numbers[0]), ctypes.byref(numbers[1]))
fixes.XFixesQueryVersion(display, ctypes.byref(numbers[2]), ctypes.byref(numbers[3]))


def pointer():
    """The name of what the pointer looks like now."""
    return (fixes.XFixesGetCursorImage(display).contents.name or b"").decode()


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(PAGE)))
        self.end_headers()
        self.wfile.write(PAGE)

    def log_message(self, *_):
        pass


def out(*command):
    return subprocess.run([str(c) for c in command], capture_output=True, text=True).stdout


def window(pid):
    found = []
    for number in out("xdotool", "search", "--onlyvisible", "--pid", pid).split():
        told = out("xwininfo", "-id", number)
        size = [re.search(rf"{name}:\s+(-?\d+)", told) for name in ("Absolute upper-left X", "Absolute upper-left Y", "Width", "Height")]
        if all(size):
            found.append((*(int(m.group(1)) for m in size), number))
    return max(found, key=lambda w: w[2] * w[3], default=None)


def check(what, seen, ok):
    print(f"edges: {'ok' if ok else 'FAILED'} - {what}: {seen}")
    if not ok:
        failures.append(what)


def point(x, y):
    """Goes there in two steps, as a hand does, and says what the pointer looks like."""
    out("xdotool", "mousemove", x, y)
    time.sleep(0.2)
    out("xdotool", "mousemove_relative", "--", 1, 0)
    out("xdotool", "mousemove_relative", "--", -1, 0)
    time.sleep(0.4)
    return pointer()


def drag(x, y, dx, dy):
    shape = point(x, y)
    out("xdotool", "mousedown", 1)
    for _ in range(5):
        time.sleep(0.1)
        out("xdotool", "mousemove_relative", "--", dx // 5, dy // 5)
    time.sleep(0.2)
    out("xdotool", "mouseup", 1)
    time.sleep(0.8)
    return shape


def edges(pid):
    for name, place, by, grows, shape in (
        ("right", lambda w, h: (w - 2, h // 2), (-100, 0), (0, 0, -100, 0), "e-resize"),
        ("bottom", lambda w, h: (w // 2, h - 2), (0, -100), (0, 0, 0, -100), "s-resize"),
        ("left", lambda w, h: (1, h // 2), (100, 0), (100, 0, -100, 0), "w-resize"),
        ("top", lambda w, h: (w // 2, 1), (0, 100), (0, 100, 0, -100), "n-resize"),
        ("corner", lambda w, h: (w - 2, h - 2), (50, 50), (0, 0, 50, 50), "se-resize"),
    ):
        x, y, w, h, _ = window(pid)
        seen = drag(x + place(w, h)[0], y + place(w, h)[1], *by)
        after = window(pid)[:4]
        went = tuple(a - b for a, b in zip(after, (x, y, w, h)))
        check(f"the {name} edge shows its arrow and follows the mouse", (seen, went), seen == shape and went == grows)
        x, y, w, h, _ = window(pid)
        seen = point(x + w - 2, y + h // 2), point(x + w // 2, y + h - 150), point(x + w - 2, y + h // 2), point(x + w // 2, y + 200)
        check("the page has its own pointer again", seen, seen == ("e-resize", "default", "e-resize", "pointer"))


def filled(pid, what, size):
    w = window(pid)
    seen = [point(x, y) for x, y in ((1, h // 2) if x is None else (x, y) for x, y, h in
            ((size[0] - 2, size[1] // 2, 0), (None, 0, size[1]), (size[0] // 2, size[1] - 2, 0)))]
    check(f"no arrows at the edges of a window {what}", (w[:4], seen), w[2:4] == size and not any("resize" in s for s in seen))


def main():
    program, manager = sys.argv[1:3]
    look = json.loads(sys.argv[3]) if len(sys.argv) > 3 else {}
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    site = f"http://127.0.0.1:{server.server_port}/"
    profile = tempfile.mkdtemp(prefix="gw-edges-")
    os.makedirs(f"{profile}/config")
    with open(f"{profile}/config/config.json", "w", encoding="utf-8") as f:
        json.dump({"onboardingCompleted": True, "appearance": look, "updates": {"autoCheck": False, "autoInstall": False}}, f)
    quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
    env = {**os.environ, "MB_PROFILE_DIR": profile}
    started = [] if manager == "-" else [subprocess.Popen([manager], **quiet)]
    time.sleep(1)
    browser = subprocess.Popen([program, site], env=env, **quiet)
    started.append(browser)
    try:
        end = time.monotonic() + 60
        while not window(browser.pid) and time.monotonic() < end:
            time.sleep(0.5)
        time.sleep(5)
        edges(browser.pid)
        screen = tuple(int(n) for n in re.search(r"-geometry (\d+)x(\d+)", out("xwininfo", "-root")).groups())
        number = window(browser.pid)[4]
        out("wmctrl", "-i", "-r", number, "-b", "add,maximized_vert,maximized_horz")
        time.sleep(1.5)
        filled(browser.pid, "that is maximized", screen)
        out("wmctrl", "-i", "-r", number, "-b", "remove,maximized_vert,maximized_horz")
        time.sleep(1.5)
        x, y, w, h, _ = window(browser.pid)
        seen = point(x + w - 2, y + h // 2)
        check("the edges are there again after it", seen, seen == "e-resize")

        out("xdotool", "mousemove", x + w // 2, y + h - 150, "click", 1)
        subprocess.run([program, f"{site}second"], env=env, timeout=30, **quiet)
        time.sleep(4)
        out("xdotool", "mousemove", x + w // 2, y + h - 150, "click", 1)
        time.sleep(0.5)
        out("xdotool", "key", "ctrl+alt+s")
        time.sleep(3)
        side = int(look.get("sidebarWidth", 240)) if "sidebar" in look.get("layout", "").lower() else 0
        middle = x + w // 2 + (side // 2 if look.get("layout") == "sidebarLeft" else -(side // 2))
        bar = next((at for at in range(middle - 12, middle + 13, 2) if point(at, y + h // 2) == "col-resize"), middle)
        seen = []
        for step in range(8):
            out("xdotool", "mousemove", bar + step % 2, y + h // 2 + 9 * step)
            time.sleep(0.25)
            seen.append(pointer())
        check("the pointer over the bar between two pages stays", seen, set(seen) == {"col-resize"})
        drag(bar, y + h // 2, 100, 0)
        seen = point(bar + 100, y + h // 2), point(bar, y + h // 2)
        check("and the bar goes along", seen, seen[0] == "col-resize" != seen[1])
    finally:
        for one in reversed(started):
            one.terminate()
            try:
                one.wait(15)
            except subprocess.TimeoutExpired:
                one.kill()
        shutil.rmtree(profile, ignore_errors=True)
    print(f"edges: {len(failures)} failed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
