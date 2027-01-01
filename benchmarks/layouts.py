"""Where a page begins and ends in the window, in every layout and density, with larger text in the system.

    python benchmarks/layouts.py target/debug/gunwale [100,150,225]

The engines draw our bars larger with the text size of the system. When the page is placed without it, the page
lies over the address bar or the sidebar, or leaves an empty strip (issues #17 and #68). Each start opens a page of
one colour with a green field of 100 x 50 pixels in its corner: how large the field is on the screen is how
large the engine draws. The place of the page has to be that many times the size of our bars, and it has to
reach the other edges. Read from the screen, so nothing may lie over the window. On Windows the text size of the
person is changed for the time of the test and put back; on Linux it is set for the program only.
"""

import ctypes
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from pathlib import Path

WINDOWS = os.name == "nt"
PAGE = b"<!doctype html><title>place</title><style>html{overflow:hidden;background:#f0f}div{position:absolute;left:0;top:0;width:100px;height:50px;background:#0f0}</style><div></div>"
SIDEBAR = 224
# `Appearance::chrome_height`, without the bookmarks.
HEIGHTS = {"standard": {"compact": 70, "comfortable": 82, "spacious": 94}}
ROW = {"compact": 38, "comfortable": 44, "spacious": 50}


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        self.wfile.write(PAGE)

    def log_message(self, *_):
        pass


def look(process):
    """The box of the window and a function for the colour (r, g, b) at a place in it."""
    if WINDOWS:
        from first_paint import Screen, user32, window_of, wintypes

        window = window_of(process)
        if not window:
            return None
        # What is ours of the window: around it Windows keeps a border that nobody sees.
        inside, corner = wintypes.RECT(), wintypes.POINT()
        user32.GetClientRect(window, ctypes.byref(inside))
        user32.ClientToScreen(window, ctypes.byref(corner))
        left, top, width, height = corner.x, corner.y, inside.right, inside.bottom
        right, bottom = left + width, top + height
        bits = Screen(width, height).read((left, top, right, bottom))
        return width, height, lambda x, y: (bits[(y * width + x) * 4 + 2], bits[(y * width + x) * 4 + 1], bits[(y * width + x) * 4])
    size = subprocess.run(["xdotool", "getdisplaygeometry"], capture_output=True, text=True).stdout.split()
    width, height = map(int, size)
    bits = subprocess.run(["import", "-window", "root", "-depth", "8", "rgb:-"], capture_output=True).stdout
    return width, height, lambda x, y: tuple(bits[(y * width + x) * 3 : (y * width + x) * 3 + 3])


def runs(length, same):
    """The first and the last place where `same` is true, and how many are."""
    places = [i for i in range(length) if same(i)]
    return (places[0], places[-1] + 1, len(places)) if places else (0, 0, 0)


def measure(process):
    seen = look(process)
    if not seen:
        return None
    width, height, at = seen
    page = lambda x, y: at(x, y)[0] > 200 and at(x, y)[1] < 60 and at(x, y)[2] > 200
    field = lambda x, y: at(x, y)[0] < 60 and at(x, y)[1] > 200 and at(x, y)[2] < 60
    # From the lower right part of the window, which is of the page in every layout.
    x, y = width * 6 // 10, height * 8 // 10
    if not page(x, y):
        return None
    left, right, across = runs(width, lambda i: page(i, y))
    top, bottom, down = runs(height, lambda i: page(x, i))
    first, last, _ = runs(width, lambda i: field(i, top + 8))
    return {"left": left, "right": width - right, "top": top, "bottom": height - bottom, "whole": across == right - left and down == bottom - top,
            "scale": (last - first) / 100, "field": first - left}


def start(program, address, layout, density, size):
    profile = Path(tempfile.gettempdir()) / f"gunwale-place-{uuid.uuid4().hex}"
    (profile / "config").mkdir(parents=True)
    (profile / "config" / "config.json").write_text(json.dumps({
        "version": 2, "onboardingCompleted": True, "language": "en", "updates": {"autoCheck": False},
        "appearance": {"layout": layout, "density": density}}))
    environment = os.environ | {"MB_PROFILE_DIR": str(profile)}
    if not WINDOWS:
        environment["GDK_DPI_SCALE"] = str(size / 100)
    process = subprocess.Popen([program, address], env=environment, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        found, until, placed = None, time.monotonic() + 40, False
        while time.monotonic() < until:
            time.sleep(0.5)
            if not placed:
                placed = place(process)
                continue
            now = measure(process)
            if now and now == found:
                break
            found = now
        return found
    finally:
        if WINDOWS:
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(process.pid)], capture_output=True)
        else:
            process.terminate()
        process.wait()
        time.sleep(0.5)


def place(process):
    """The window in the corner of the screen, whole on it."""
    if WINDOWS:
        from first_paint import user32, window_of, wintypes

        window = window_of(process)
        return bool(window and user32.SetWindowPos(window, wintypes.HWND(-1), 0, 0, 1000, 700, 0x0010))
    found = subprocess.run(["xdotool", "search", "--onlyvisible", "--pid", str(process.pid)], capture_output=True, text=True).stdout.split()
    size = subprocess.run(["xdotool", "getdisplaygeometry"], capture_output=True, text=True).stdout.split()
    for window in found:
        subprocess.run(["xdotool", "windowmove", window, "0", "0", "windowsize", window, *size], capture_output=True)
    return bool(found)


def check(program, address, size):
    wrong = 0
    for layout in ("standard", "compact", "sidebarLeft", "sidebarRight"):
        for density in ("compact", "comfortable", "spacious"):
            got = start(program, address, layout, density, size)
            name = f"text {size} %, {layout}, {density}"
            if not got:
                print(f"layouts: FAILED - {name}: the page never showed")
                wrong += 1
                continue
            scale = got["scale"]
            want = {"top": HEIGHTS.get(layout, ROW)[density] * scale, "bottom": 0,
                    "left": SIDEBAR * scale if layout == "sidebarLeft" else 0,
                    "right": SIDEBAR * scale if layout == "sidebarRight" else 0}
            # A line around the window or the page is no mistake.
            off = {side: round(got[side] - at, 1) for side, at in want.items() if abs(got[side] - at) > 3}
            ok = not off and got["whole"] and got["field"] == 0
            wrong += not ok
            print(f"layouts: {'ok' if ok else 'FAILED'} - {name}: drawn at {scale:.2f}, the page begins at {got['left']}, {got['top']}"
                  + ("" if ok else f", off by {off}, whole {got['whole']}, field {got['field']}"))
    return wrong


def with_text_size(size, run):
    if not WINDOWS:
        return run()
    import winreg

    with winreg.CreateKeyEx(winreg.HKEY_CURRENT_USER, r"Software\Microsoft\Accessibility", 0, winreg.KEY_ALL_ACCESS) as key:
        try:
            before = winreg.QueryValueEx(key, "TextScaleFactor")
        except FileNotFoundError:
            before = None
        winreg.SetValueEx(key, "TextScaleFactor", 0, winreg.REG_DWORD, size)
        try:
            return run()
        finally:
            if before:
                winreg.SetValueEx(key, "TextScaleFactor", 0, before[1], before[0])
            else:
                winreg.DeleteValue(key, "TextScaleFactor")


def main():
    if WINDOWS:
        sys.path.insert(0, str(Path(__file__).parent))
        ctypes.WinDLL("shcore").SetProcessDpiAwareness(2)
    program = str(Path(sys.argv[1]).resolve())
    sizes = [int(size) for size in (sys.argv[2] if len(sys.argv) > 2 else "100,150").split(",")]
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    address = f"http://127.0.0.1:{server.server_port}/"
    wrong = sum(with_text_size(size, lambda: check(program, address, size)) for size in sizes)
    print(f"layouts: {wrong} wrong of {12 * len(sizes)}")
    return min(wrong, 1)


if __name__ == "__main__":
    sys.stdout.reconfigure(line_buffering=True)
    sys.exit(main())
