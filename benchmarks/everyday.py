#!/usr/bin/env python3
"""What a person feels and pays for in a day, for one or more browsers, the same way on Linux and Windows.

    python benchmarks/everyday.py out.jsonl ROUNDS label=program [label=program...] [--parts start,tabs,sites] [--no-gpu]

Standard library only. The browsers take turns, each with a clean profile. A program with "gunwale" in its name
gets its profile from MB_PROFILE_DIR, every other one is taken for a relative of Chromium (Brave, Chrome, Edge).
It uses the real keyboard and mouse: leave the computer alone. Linux needs an X11 screen (Xvfb is enough).

start   from the start of the program until the window has its last look (`first look`), a letter in the address
        bar until it shows (`letter`), the settings (`settings`), then 30 s of rest: memory, and work of all
        processes in 10 s
tabs    ten pages of this computer, one after the other: from the call of the program until the page says that it
        has loaded (`open`), from Ctrl+Tab until the other page has drawn two pictures (`switch`), 5 s of the wheel
        on a long page and 6 s of a film (pictures, the longest wait between two, work), memory with the ten open
sites   ten real sites: until the window has nearly its last look, at most 12 s (`open`), and memory 30 s after

many    100 pages of this computer: how many did not open, the first ten and the last ten, a letter and Ctrl+Tab with
        all of them awake, and ours again with half of them asleep, and how long one takes to wake

Memory is that of all processes: PSS on Linux, the private working set on Windows (what the Task Manager shows).
`private MB` beside it is what they hold for themselves alone: `Private_Dirty` on Linux, the private bytes on
Windows. There a program can hand RAM back that it still holds, as Gunwale does at rest, so quote both.
Work is in % of one core. `--parts sleep`, only for ours: memory with the ten sites, and after each was put to sleep.
"""

import ctypes
import http.server
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

WINDOWS = os.name == "nt"
PAGES = Path(__file__).resolve().parent / "pages"
SITES = ["https://www.wikipedia.org/", "https://en.wikipedia.org/wiki/Web_browser", "https://github.com/tauri-apps/wry",
         "https://www.bbc.com/news", "https://www.youtube.com/", "https://stackoverflow.com/questions", "https://www.reddit.com/",
         "https://www.theguardian.com/international", "https://news.ycombinator.com/", "https://developer.mozilla.org/en-US/"]
GRID = (64, 48)

TELL = """<script>
const name = location.search.slice(1), tell = (what, more) => fetch('/tell', { method: 'POST',
  body: JSON.stringify({ name, what, ...more }), keepalive: true });
const drawn = then => requestAnimationFrame(() => requestAnimationFrame(then));
addEventListener('load', () => drawn(() => tell('load')));
document.addEventListener('visibilitychange', () => { if (!document.hidden) drawn(() => tell('shown')); });
let looks = [], last = 0;
const look = now => { if (last) looks.push(now - last); last = now; if (counting) requestAnimationFrame(look); };
let counting = false;
const count = seconds => { counting = true; looks = []; last = 0; requestAnimationFrame(look);
  const v = document.querySelector('video'), from = [scrollY, v && v.currentTime];
  setTimeout(() => { counting = false; const q = v && v.getVideoPlaybackQuality();
    looks.sort((a, b) => a - b);
    tell('count', { pictures: looks.length / seconds, longest: looks[looks.length - 1], late: looks.filter(l => l > 34).length,
      far: scrollY - from[0], film: q && { dropped: q.droppedVideoFrames, played: v.currentTime - from[1] } }); }, seconds * 1000); };
</script>"""
WHEEL = TELL + "<script>addEventListener('load', () => setTimeout(() => count(5), 1500))</script>"
FILM = "<!doctype html><title>film</title><body style='margin:0;background:#000'><video src='/video.webm' muted loop autoplay style='width:100%'></video>" \
    + TELL + "<script>addEventListener('load', () => setTimeout(() => count(6), 2000))</script>"

told, news = [], threading.Condition()


class Site(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def answer(self, body=b"", kind="text/html; charset=utf-8", code=200):
        size, start = len(body), 0
        asked = self.headers.get("Range")
        if asked and code == 200:
            start, _, end = asked.removeprefix("bytes=").partition("-")
            start, end = int(start), min(int(end or size), size - 1)
            body, code = body[start:end + 1], 206
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Accept-Ranges", "bytes")
        if code == 206:
            self.send_header("Content-Range", f"bytes {start}-{start + len(body) - 1}/{size}")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        name = self.path.split("?")[0].strip("/")
        file = PAGES / name
        if name == "film":
            return self.answer(FILM.encode())
        if name == "wheel":
            pages = [(PAGES / f"tab{n}.html").read_text(encoding="utf-8") for n in range(1, 6)]
            return self.answer(("".join(pages) + WHEEL).encode())
        if not file.is_file():
            return self.answer(code=404)
        body = file.read_bytes()
        kinds = {".html": "text/html; charset=utf-8", ".css": "text/css", ".js": "text/javascript", ".webm": "video/webm"}
        self.answer(body + (TELL.encode() if file.suffix == ".html" else b""), kinds.get(file.suffix, "application/octet-stream"))

    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        self.answer()
        if self.path == "/tell":
            with news:
                told.append(json.loads(body) | {"when": time.perf_counter()})
                news.notify_all()

    def log_message(self, *_):
        pass


class Quiet(http.server.ThreadingHTTPServer):
    def handle_error(self, *_):
        pass  # A browser that ends leaves its connections.


def wait_for(what, name=None, since=0.0, longest=30):
    """What a page told after `since`, or nothing."""
    end = time.perf_counter() + longest
    with news:
        while True:
            for one in told:
                if one["what"] == what and one["when"] > since and name in (None, one["name"]):
                    return one
            if not news.wait(max(0.0, end - time.perf_counter())) and time.perf_counter() >= end:
                return None


# ---------------------------------------------------------------- the system

if WINDOWS:
    from ctypes import wintypes

    user32, gdi32, kernel32, psapi, ntdll = map(ctypes.WinDLL, ("user32", "gdi32", "kernel32", "psapi", "ntdll"))
    ctypes.WinDLL("shcore").SetProcessDpiAwareness(2)
    for library, name, result, arguments in [
        (user32, "GetDC", wintypes.HDC, [wintypes.HWND]),
        (user32, "SetWindowPos", wintypes.BOOL, [wintypes.HWND, wintypes.HWND] + [ctypes.c_int] * 4 + [wintypes.UINT]),
        (user32, "SetForegroundWindow", wintypes.BOOL, [wintypes.HWND]),
        (gdi32, "CreateCompatibleDC", wintypes.HDC, [wintypes.HDC]),
        (gdi32, "CreateDIBSection", wintypes.HBITMAP,
         [wintypes.HDC, ctypes.c_void_p, wintypes.UINT, ctypes.POINTER(ctypes.c_void_p), wintypes.HANDLE, wintypes.DWORD]),
        (gdi32, "SelectObject", wintypes.HGDIOBJ, [wintypes.HDC, wintypes.HGDIOBJ]),
        (gdi32, "SetStretchBltMode", ctypes.c_int, [wintypes.HDC, ctypes.c_int]),
        (gdi32, "StretchBlt", wintypes.BOOL,
         [wintypes.HDC] + [ctypes.c_int] * 4 + [wintypes.HDC] + [ctypes.c_int] * 4 + [wintypes.DWORD]),
        (kernel32, "CreateToolhelp32Snapshot", wintypes.HANDLE, [wintypes.DWORD, wintypes.DWORD]),
        (kernel32, "OpenProcess", wintypes.HANDLE, [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]),
        (kernel32, "CloseHandle", wintypes.BOOL, [wintypes.HANDLE]),
        (kernel32, "GetProcessTimes", wintypes.BOOL, [wintypes.HANDLE] + [ctypes.POINTER(ctypes.c_uint64)] * 4),
        (psapi, "GetProcessMemoryInfo", wintypes.BOOL, [wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD]),
    ]:
        function = getattr(library, name)
        function.restype, function.argtypes = result, arguments

    class Entry(ctypes.Structure):
        _fields_ = [("size", wintypes.DWORD), ("usage", wintypes.DWORD), ("id", wintypes.DWORD), ("heap", ctypes.c_size_t),
                    ("module", wintypes.DWORD), ("threads", wintypes.DWORD), ("parent", wintypes.DWORD),
                    ("priority", ctypes.c_long), ("flags", wintypes.DWORD), ("name", ctypes.c_wchar * 260)]

    def parents(profile=None):
        found, entry = {}, Entry(size=ctypes.sizeof(Entry))
        all_ = kernel32.CreateToolhelp32Snapshot(2, 0)
        more = kernel32.Process32FirstW(wintypes.HANDLE(all_), ctypes.byref(entry))
        while more:
            found[entry.id] = entry.parent
            # Where programs run as administrator, as on GitHub, WebView2 hangs under the Explorer.
            if entry.name == "msedgewebview2.exe" and profile and profile.name in command_line(entry.id):
                found[entry.id] = profile
            more = kernel32.Process32NextW(wintypes.HANDLE(all_), ctypes.byref(entry))
        kernel32.CloseHandle(all_)
        return found

    def command_line(process):
        handle, text = kernel32.OpenProcess(0x1000, False, process), ctypes.create_string_buffer(65536)
        # ProcessCommandLineInformation: a UNICODE_STRING, whose letters follow it.
        failed = not handle or ntdll.NtQueryInformationProcess(wintypes.HANDLE(handle), 60, text, 65536, None)
        kernel32.CloseHandle(handle)
        return "" if failed else text.raw[16:16 + int.from_bytes(text.raw[:2], "little")].decode("utf-16-le", "replace")

    def memory_and_work(process):
        """MB for itself, seconds that it has worked, and MB with what Windows moved out of the RAM."""
        handle = kernel32.OpenProcess(0x1000, False, process)
        if not handle:
            return 0, 0, 0
        # PROCESS_MEMORY_COUNTERS_EX2: the private bytes, the private working set and one more at the end.
        counters, times = (ctypes.c_uint64 * 12)(), [ctypes.c_uint64() for _ in range(4)]
        psapi.GetProcessMemoryInfo(handle, counters, 96)
        kernel32.GetProcessTimes(handle, *(ctypes.byref(one) for one in times))
        kernel32.CloseHandle(handle)
        return counters[10] / 2**20, (times[2].value + times[3].value) / 1e7, counters[9] / 2**20

    def born(process):
        handle, times = kernel32.OpenProcess(0x1000, False, process), [ctypes.c_uint64() for _ in range(4)]
        if handle:
            kernel32.GetProcessTimes(handle, *(ctypes.byref(one) for one in times))
            kernel32.CloseHandle(handle)
        return times[0].value

    def is_child(process, parent):
        """Windows goes on naming a parent that ended, and gives its number to a new process: one of the browser's
        got the children of a stranger that way, and `end` ended them, the runner of GitHub too."""
        return 0 < born(parent) <= born(process)

    class Screen:
        def __init__(self, grid=GRID):
            self.grid, header = grid, (ctypes.c_uint32 * 11)(40, grid[0], ctypes.c_uint32(-grid[1]).value, 1 | 32 << 16)
            self.screen, bits = user32.GetDC(None), ctypes.c_void_p()
            self.canvas = gdi32.CreateCompatibleDC(self.screen)
            gdi32.SelectObject(self.canvas, gdi32.CreateDIBSection(self.canvas, header, 0, ctypes.byref(bits), None, 0))
            gdi32.SetStretchBltMode(self.canvas, 3)
            self.bits = bits

        def read(self, box):
            left, top, width, height = box
            gdi32.StretchBlt(self.canvas, 0, 0, *self.grid, self.screen, left, top, width, height, 0x00CC0020)
            gdi32.GdiFlush()
            return ctypes.string_at(self.bits, self.grid[0] * self.grid[1] * 4)

    def window_of(process):
        found = []

        @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
        def look(window, _):
            owner, box = wintypes.DWORD(), wintypes.RECT()
            user32.GetWindowThreadProcessId(window, ctypes.byref(owner))
            user32.GetWindowRect(window, ctypes.byref(box))
            if owner.value == process and user32.IsWindowVisible(window) and box.right - box.left > 400:
                found.append((window, (max(box.left, 0) + 9, max(box.top, 0) + 2, box.right - box.left - 18, box.bottom - box.top - 11)))
            return True

        user32.EnumWindows(look, 0)
        return found[0] if found else None

    def take(window):
        user32.SetForegroundWindow(window)

    CODES = {"ctrl": 0x11, "alt": 0x12, "shift": 0x10, "tab": 9, "enter": 13, "esc": 27}

    def press(*names):
        codes = [CODES.get(name) or ord(name.upper()) for name in names]
        for code in codes:
            user32.keybd_event(code, 0, 0, 0)
        for code in reversed(codes):
            user32.keybd_event(code, 0, 2, 0)

    def write(text):
        for letter in text:
            key = user32.VkKeyScanW(ctypes.c_wchar(letter))
            press(*(["shift"] if key & 0x100 else []), chr(key & 0xFF))

    def point(x, y):
        user32.SetCursorPos(x, y)
        user32.mouse_event(1, 0, 0, 0, 0)

    def wheel():
        user32.mouse_event(0x800, 0, 0, ctypes.c_uint32(-120).value, 0)
else:
    class XImage(ctypes.Structure):
        _fields_ = [("width", ctypes.c_int), ("height", ctypes.c_int), ("offset", ctypes.c_int), ("format", ctypes.c_int),
                    ("data", ctypes.POINTER(ctypes.c_ubyte)), ("order", ctypes.c_int * 5), ("line", ctypes.c_int), ("bits", ctypes.c_int)]

    x11, xtst = ctypes.CDLL("libX11.so.6"), ctypes.CDLL("libXtst.so.6")
    P, L, I = ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int
    for library, name, result, arguments in [
        (x11, "XOpenDisplay", P, [ctypes.c_char_p]), (x11, "XDefaultRootWindow", L, [P]), (x11, "XFree", I, [P]),
        (x11, "XGetImage", ctypes.POINTER(XImage), [P, L, I, I, ctypes.c_uint, ctypes.c_uint, L, I]), (x11, "XFlush", I, [P]),
        (x11, "XStringToKeysym", L, [ctypes.c_char_p]), (x11, "XKeysymToKeycode", ctypes.c_ubyte, [P, L]),
        (x11, "XSetInputFocus", I, [P, L, I, L]), (xtst, "XTestFakeKeyEvent", I, [P, ctypes.c_uint, I, L]),
        (xtst, "XTestFakeButtonEvent", I, [P, ctypes.c_uint, I, L]), (xtst, "XTestFakeMotionEvent", I, [P, I, I, I, L]),
    ]:
        function = getattr(library, name)
        function.restype, function.argtypes = result, arguments
    display = x11.XOpenDisplay(None) or sys.exit("no X11 screen")
    root = x11.XDefaultRootWindow(display)

    def parents(_=None):
        found = {}
        for folder in Path("/proc").iterdir():
            if folder.name.isdigit():
                try:
                    found[int(folder.name)] = int((folder / "stat").read_text().rsplit(")", 1)[1].split()[1])
                except (OSError, IndexError):
                    pass
        return found

    def is_child(process, parent):
        return True

    def memory_and_work(process):
        try:
            lines = Path(f"/proc/{process}/smaps_rollup").read_text().splitlines()
            fields = Path(f"/proc/{process}/stat").read_text().rsplit(")", 1)[1].split()
        except OSError:
            return 0, 0, 0
        part = lambda name: next((int(line.split()[1]) for line in lines if line.startswith(name)), 0) / 1024
        return part("Pss:"), (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK"), part("Private_Dirty:")

    class Screen:
        def __init__(self, grid=GRID):
            self.grid = grid

        def read(self, box):
            (left, top, width, height), (across, down) = box, self.grid
            image = x11.XGetImage(display, root, left, top, width, height, 0xFFFFFFFF, 2)
            line, step = image.contents.line, image.contents.bits // 8
            whole = ctypes.string_at(image.contents.data, line * height)
            x11.XFree(image.contents.data)
            x11.XFree(image)
            if self.grid == box[2:]:
                return whole
            return b"".join(whole[start:start + 4] for y in range(down) for x in range(across)
                            for start in [y * height // down * line + x * width // across * step])

    def window_of(process):
        ask = lambda *args: subprocess.run(["xdotool", *args], capture_output=True, text=True).stdout.split()
        for window in ask("search", "--onlyvisible", "--pid", str(process)):
            box = dict(part.split("=") for part in ask("getwindowgeometry", "--shell", window) if "=" in part)
            if int(box.get("WIDTH", 0)) > 400:
                left, top = max(int(box["X"]), 0), max(int(box["Y"]), 0)
                return int(window), (left, top, int(box["WIDTH"]), int(box["HEIGHT"]))
        return None

    def take(window):
        x11.XSetInputFocus(display, window, 1, 0)
        x11.XFlush(display)

    NAMES = {"ctrl": "Control_L", "alt": "Alt_L", "tab": "Tab", "enter": "Return", "esc": "Escape", ".": "period", "/": "slash",
             ":": "colon", "shift": "Shift_L"}

    def press(*names):
        codes = [x11.XKeysymToKeycode(display, x11.XStringToKeysym(NAMES.get(name, name).encode())) for name in names]
        for down in (1, 0):
            for code in codes if down else reversed(codes):
                xtst.XTestFakeKeyEvent(display, code, down, 0)
        x11.XFlush(display)

    def write(text):
        for letter in text:
            press(*(["shift"] if letter == ":" else []), letter)

    def point(x, y):
        xtst.XTestFakeMotionEvent(display, -1, x, y, 0)
        x11.XFlush(display)

    def wheel():
        for down in (1, 0):
            xtst.XTestFakeButtonEvent(display, 5, down, 0)
        x11.XFlush(display)

# ---------------------------------------------------------------- the browser


class Browser:
    def __init__(self, program, gpu, *addresses):
        self.program, self.gpu = program, gpu
        self.strangers = set()
        self.ours = "gunwale" in Path(program).name.lower()
        self.profile = Path(tempfile.mkdtemp(prefix="everyday-"))
        self.env = dict(os.environ)
        if self.ours:
            self.env["MB_PROFILE_DIR"] = str(self.profile)
            (self.profile / "config").mkdir()
            settings = {"version": 2, "onboardingCompleted": True, "language": "en", "updates": {"autoCheck": False},
                        "performance": {"hardwareAcceleration": gpu}, "shortcuts": {"sleep-tab": "Mod+Alt+Z"}}
            (self.profile / "config" / "config.json").write_text(json.dumps(settings))
        self.before = time.perf_counter()
        self.process = self.call(*addresses)
        self.screen, self.window = Screen(), None

    def call(self, *addresses):
        """Starts the program. While it runs, that hands the addresses over to it."""
        extra = [] if self.ours else [f"--user-data-dir={self.profile}", "--no-first-run", "--no-default-browser-check",
                                      "--window-size=1280,820", "--window-position=0,0"] + ([] if self.gpu else ["--disable-gpu"])
        if not self.ours and not WINDOWS and os.geteuid() == 0:
            extra.append("--no-sandbox")
        quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
        return subprocess.Popen([self.program, *extra, *addresses], env=self.env, **quiet)

    def find(self, longest=30):
        end = time.perf_counter() + longest
        while not self.window and time.perf_counter() < end:
            self.window = window_of(self.process.pid)
            time.sleep(0.01)
        if not self.window:
            raise RuntimeError("no window")
        # The window manager can still move it by its title bar.
        time.sleep(0.05)
        self.window = window_of(self.process.pid) or self.window

    def settle(self, since, part=0.99, quiet=1.5, longest=12):
        """Seconds from `since` until the window had (nearly) the look that it kept."""
        looks, end = [], time.perf_counter() + longest
        while (now := time.perf_counter()) < end:
            picture = self.screen.read(self.window[1])
            if not looks or looks[-1][1] != picture:
                looks.append((now, picture))
            elif now - looks[-1][0] > quiet:
                break
            time.sleep(0.004)
        final, cells = looks[-1][1], range(0, len(looks[-1][1]), 4)
        alike = lambda one: sum(all(abs(one[c + i] - final[c + i]) <= 12 for i in range(3)) for c in cells) / len(cells)
        first = len(looks) - 1
        while first > 0 and alike(looks[first - 1][1]) >= part:
            first -= 1
        return looks[first][0] - since

    def tree(self):
        by_parent = {}
        for process, parent in parents(self.profile).items():
            by_parent.setdefault(parent, []).append(process)
        found, todo = [], [self.process.pid, *by_parent.get(self.profile, [])]
        while todo:
            process = todo.pop()
            if process not in found:
                found.append(process)
                for child in by_parent.get(process, []):
                    if is_child(child, process):
                        todo.append(child)
                    elif child not in self.strangers:
                        self.strangers.add(child)
                        print(f"left alone: process {child}, older than {process} of the browser", file=sys.stderr)
        return found

    def memory(self):
        reads = []
        for _ in range(3):
            each = [memory_and_work(process) for process in self.tree()]
            reads.append((round(sum(one[0] for one in each), 1), len([one for one in each if one[0]]),
                          round(sum(one[2] for one in each), 1)))
            time.sleep(1)
        return sorted(reads)[1]

    def work(self, doing):
        """% of a core while `doing` runs."""
        before, start = {p: memory_and_work(p)[1] for p in self.tree()}, time.perf_counter()
        result = doing()
        took = time.perf_counter() - start
        after = {p: memory_and_work(p)[1] for p in self.tree()}
        return result, round(sum(max(0, after[p] - before.get(p, 0)) for p in after) / took * 100, 1)

    def end(self):
        for process in [self.process.pid, *self.tree()[1:]]:
            try:
                os.kill(process, 9)
            except OSError:
                pass
        self.process.wait()
        time.sleep(1)
        shutil.rmtree(self.profile, ignore_errors=True)


def ms(seconds):
    return round(seconds * 1000)


def start(program, gpu, _):
    browser = Browser(program, gpu)
    out = {}
    try:
        browser.find()
        out["first look ms"] = ms(browser.settle(browser.before))
        take(browser.window[0])
        time.sleep(2)
        browser.find()
        (left, top, width, height) = browser.window[1]
        # Only the bar: the list of suggestions comes later, and is something else.
        bar, letters = (left + 100, top + 40, width - 400, 44), []
        # Every point of it: a letter is narrow.
        screen = Screen(bar[2:])
        press("ctrl", "l")
        time.sleep(1)
        for letter in "qzxqzxqzxq":
            old, asked = screen.read(bar), time.perf_counter()
            press(letter)
            while screen.read(bar) == old and time.perf_counter() < asked + 2:
                pass
            letters.append(time.perf_counter() - asked)
            time.sleep(0.35)
        out["letter ms"] = ms(statistics.median(letters))
        press("esc")
        press("esc")
        time.sleep(1)
        press("ctrl", "l")
        time.sleep(0.5)
        write(("gunwale" if browser.ours else "chrome") + "://settings")
        time.sleep(0.5)
        asked = time.perf_counter()
        press("enter")
        out["settings ms"] = ms(browser.settle(asked))
        press("ctrl", "t")
        time.sleep(1)
        press("ctrl", "shift", "tab")
        time.sleep(0.5)
        press("ctrl", "w")
    finally:
        browser.end()
    browser = Browser(program, gpu)
    try:
        browser.find()
        time.sleep(30)
        out["rest MB"], out["rest processes"], out["rest private MB"] = browser.memory()
        out["rest work %"] = browser.work(lambda: time.sleep(10))[1]
    finally:
        browser.end()
    return out


def tabs(program, gpu, at):
    browser = Browser(program, gpu)
    out = {}
    try:
        browser.find()
        time.sleep(4)
        opened = []
        for n in range(10):
            asked = time.perf_counter()
            browser.call(f"{at}tab{n % 5 + 1}.html?t{n}")
            one = wait_for("load", f"t{n}", asked)
            opened.append(one["when"] - asked if one else 30)
            time.sleep(0.7)
        out["open ms"] = ms(statistics.median(opened))
        browser.find()
        take(browser.window[0])
        point(browser.window[1][0] + 600, browser.window[1][1] + 500)
        time.sleep(1)
        switches = []
        for _ in range(8):
            asked = time.perf_counter()
            press("ctrl", "tab")
            one = wait_for("shown", None, asked, 5)
            switches.append(one["when"] - asked if one else 5)
            time.sleep(0.8)
        out["switch ms"] = ms(statistics.median(switches))
        time.sleep(15)
        out["ten light tabs MB"], out["ten light tabs processes"], out["ten light tabs private MB"] = browser.memory()

        asked = time.perf_counter()
        browser.call(f"{at}wheel?wheel")
        wait_for("load", "wheel", asked)

        def turn():
            while not any(one["what"] == "count" and one["when"] > asked for one in told) and time.perf_counter() < asked + 25:
                wheel()
                time.sleep(0.03)
            return wait_for("count", "wheel", asked, 5)
        count, work = browser.work(turn)
        out |= {"wheel pictures/s": round(count["pictures"], 1), "wheel px": round(count["far"]), "wheel longest ms": round(count["longest"]), "wheel work %": work}

        asked = time.perf_counter()
        browser.call(f"{at}film?film")
        wait_for("load", "film", asked)
        # WebKit counts no pictures when it draws without a graphics card: the screen tells.
        time.sleep(2.5)
        left, top, width, height = browser.window[1]
        box, looks = (left + width // 3, top + height // 3, width // 3, height // 3), []
        while (now := time.perf_counter()) < asked + 60 and (not looks or now - looks[0][0] < 4):
            picture = browser.screen.read(box)
            if not looks or looks[-1][1] != picture:
                looks.append((now, picture))
            time.sleep(0.002)
        gaps = [after[0] - before[0] for before, after in zip(looks, looks[1:])] or [4]
        browser.call(f"{at}film?again")
        wait_for("load", "again", asked)
        count, work = browser.work(lambda: wait_for("count", "again", asked, 25))
        film = count["film"]
        out |= {"film pictures/s": round(len(gaps) / 4, 1), "film longest ms": ms(max(gaps)), "film dropped": film["dropped"], "film played s": round(film["played"], 1),
                "film work %": work}
    finally:
        browser.end()
    return out


def many(program, gpu, at):
    """100 tabs, and then half of them asleep."""
    browser = Browser(program, gpu)
    out, opened = {}, []

    def letters():
        browser.find()
        left, top, width, _ = browser.window[1]
        bar, took = (left + 100, top + 40, width - 400, 44), []
        screen = Screen(bar[2:])
        press("ctrl", "l")
        time.sleep(1)
        for letter in "qzxqzxqzxq":
            old, asked = screen.read(bar), time.perf_counter()
            press(letter)
            while screen.read(bar) == old and time.perf_counter() < asked + 2:
                pass
            took.append(time.perf_counter() - asked)
            time.sleep(0.35)
        press("esc")
        press("esc")
        time.sleep(1)
        return ms(statistics.median(took))

    def after(keys, what):
        took = []
        for key in keys:
            asked = time.perf_counter()
            press(*key)
            one = wait_for(what, None, asked, 10)
            took.append(one["when"] - asked if one else 10)
            time.sleep(0.8)
        return ms(statistics.median(took))
    try:
        browser.find()
        time.sleep(4)
        for n in range(100):
            asked = time.perf_counter()
            browser.call(f"{at}tab{n % 5 + 1}.html?m{n}")
            one = wait_for("load", f"m{n}", asked)
            opened.append(one["when"] - asked if one else 30)
        out |= {"refused": len([took for took in opened if took == 30]), "open first ten ms": ms(statistics.median(opened[:10])),
                "open last ten ms": ms(statistics.median(opened[-10:]))}
        take(browser.window[0])
        time.sleep(15)
        out["awake MB"], out["awake processes"], out["awake private MB"] = browser.memory()
        out["awake switch ms"], out["awake letter ms"] = after([("ctrl", "tab")] * 6, "shown"), letters()
        if browser.ours:
            press("ctrl", "9")
            for _ in range(50):
                press("ctrl", "alt", "z")
                time.sleep(0.4)
            time.sleep(20)
            out["half asleep MB"], out["half asleep processes"], out["half asleep private MB"] = browser.memory()
            out["half asleep letter ms"] = letters()
            out["rest work %"] = browser.work(lambda: time.sleep(10))[1]
            # Some that sleep, and then between them. On Windows the last two tabs stay drawn for a while, so
            # going back to one of them is no news for its page: always to the one that was left longest ago.
            out["wake ms"] = after([("ctrl", str(n)) for n in (9, 1, 2, 3, 4)], "load")
            out["half asleep switch ms"] = after([("ctrl", str(n)) for n in (1, 2, 3, 4, 1, 2)], "shown")
            if os.environ.get("EVERYDAY_PICTURE"):
                time.sleep(2)
                subprocess.run(["import", "-window", "root", os.environ["EVERYDAY_PICTURE"]])
    finally:
        browser.end()
    return out


def sites(program, gpu, _, sleep=False):
    browser = Browser(program, gpu)
    out, opened = {}, []
    try:
        browser.find()
        time.sleep(4)
        for site in SITES:
            asked = time.perf_counter()
            browser.call(site)
            time.sleep(0.15)
            opened.append(ms(browser.settle(asked, 0.9, 3)))
        out["open ms"], out["open each"] = round(statistics.median(opened)), opened
        time.sleep(30)
        out["ten sites MB"], out["ten sites processes"], out["ten sites private MB"] = browser.memory()
        if sleep and browser.ours:
            take(browser.window[0])
            for _ in SITES:
                press("ctrl", "alt", "z")
                time.sleep(1)
            time.sleep(20)
            out["asleep MB"], out["asleep processes"], out["asleep private MB"] = browser.memory()
    finally:
        browser.end()
    return out


def main():
    args, gpu, parts = sys.argv[1:], True, ["start", "tabs", "sites"]
    if "--no-gpu" in args:
        args.remove("--no-gpu")
        gpu = False
    if "--parts" in args:
        at = args.index("--parts")
        parts = args[at + 1].split(",")
        del args[at:at + 2]
    server = Quiet(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    address = f"http://127.0.0.1:{server.server_port}/"
    kinds = {"start": start, "tabs": tabs, "sites": sites, "many": many, "sleep": lambda *all_: sites(*all_, sleep=True)}
    results = {}
    with open(args[0], "a", encoding="utf-8") as file:
        for round_ in range(int(args[1])):
            for label, program in (one.split("=", 1) for one in args[2:]):
                for part in parts:
                    try:
                        got = kinds[part](program, gpu, address)
                    except Exception as error:  # One browser that fails doesn't end the others.
                        got = {"error": repr(error)}
                    print(f"round {round_ + 1}  {label}  {part}  {json.dumps(got)}", flush=True)
                    file.write(json.dumps({"round": round_ + 1, "browser": label, "part": part, "gpu": gpu,
                                           "system": platform.platform(), **got}) + "\n")
                    for name, value in got.items():
                        if isinstance(value, (int, float)):
                            results.setdefault((part, name), {}).setdefault(label, []).append(value)
    labels = [one.split("=", 1)[0] for one in args[2:]]
    print(f"\n{'median':32}" + "".join(f"{label:>16}" for label in labels))
    for (part, name), by_label in results.items():
        cells = [f"{statistics.median(by_label[label]):g}" if label in by_label else "" for label in labels]
        print(f"{part + ': ' + name:32}" + "".join(f"{cell:>16}" for cell in cells))


if __name__ == "__main__":
    main()
