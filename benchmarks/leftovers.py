"""Which processes stay when something of the browser closes, on Windows and Linux.

    python benchmarks/leftovers.py target/debug/gunwale.exe

Starts the program with a clean profile and pages of a small server on this computer. Closes a tab, a private
window beside the normal one, a page that never ends and the last window, and then ends the program by force
in the middle of its work. After each it waits for the processes of the engine to go, and says how long that
took. Linux needs xdotool and a screen (Xvfb is enough).
"""

import http.server
import json
import os
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

WINDOWS = os.name == "nt"
LONGEST = 20
PAGE = b"<!doctype html><title>%s</title><p>%s</p><input>"
BUSY = b"<!doctype html><title>busy</title><p>busy</p><script>setTimeout(() => { for (;;); }, 1500)</script>"

failures, seen = [], []


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        name = self.path.strip("/").encode()
        seen.append(name)
        body = BUSY if name == b"busy" else PAGE % (name, name)
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


if WINDOWS:
    import ctypes
    from ctypes import wintypes

    from everyday import command_line

    user32, kernel32 = ctypes.WinDLL("user32"), ctypes.WinDLL("kernel32")
    kernel32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
    kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
    user32.PostMessageW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM]

    class Entry(ctypes.Structure):
        _fields_ = [("size", wintypes.DWORD), ("usage", wintypes.DWORD), ("id", wintypes.DWORD), ("heap", ctypes.c_size_t),
                    ("module", wintypes.DWORD), ("threads", wintypes.DWORD), ("parent", wintypes.DWORD),
                    ("priority", ctypes.c_long), ("flags", wintypes.DWORD), ("name", ctypes.c_wchar * 260)]

    kernel32.Process32FirstW.argtypes = kernel32.Process32NextW.argtypes = [wintypes.HANDLE, ctypes.POINTER(Entry)]

    def engine():
        """The processes of the engine on this computer, with their parents."""
        found, entry = {}, Entry(size=ctypes.sizeof(Entry))
        all_ = kernel32.CreateToolhelp32Snapshot(2, 0)
        more = kernel32.Process32FirstW(all_, ctypes.byref(entry))
        while more:
            if entry.name.lower() == "msedgewebview2.exe":
                found[entry.id] = entry.parent
            more = kernel32.Process32NextW(all_, ctypes.byref(entry))
        kernel32.CloseHandle(all_)
        return found

    def windows(process, wider_than=400):
        found = []

        @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
        def look(window, _):
            owner, box = wintypes.DWORD(), wintypes.RECT()
            user32.GetWindowThreadProcessId(window, ctypes.byref(owner))
            user32.GetWindowRect(window, ctypes.byref(box))
            if owner.value == process and user32.IsWindowVisible(window) and box.right - box.left > wider_than:
                found.append(window)
            return True

        user32.EnumWindows(look, 0)
        return found

    def close(window):
        user32.PostMessageW(window, 0x10, 0, 0)

    def close_tab():
        for code, how in [(0x11, 0), (0x57, 0), (0x57, 2), (0x11, 2)]:
            user32.keybd_event(code, 0, how, 0)
else:
    import ctypes

    command_line = lambda _: ""

    class Message(ctypes.Structure):
        _fields_ = [("type", ctypes.c_int), ("serial", ctypes.c_ulong), ("sent", ctypes.c_int), ("display", ctypes.c_void_p),
                    ("window", ctypes.c_ulong), ("message", ctypes.c_ulong), ("format", ctypes.c_int), ("data", ctypes.c_long * 5),
                    ("rest", ctypes.c_long * 24)]

    def engine():
        found = {}
        for folder in Path("/proc").iterdir():
            try:
                name, rest = (folder / "stat").read_text().split("(", 1)[1].rsplit(")", 1)
                state, parent = rest.split()[:2]
            except (OSError, IndexError, ValueError):
                continue
            if name.startswith("WebKit") and state != "Z":
                found[int(folder.name)] = int(parent)
        return found

    def xdotool(*args):
        return subprocess.run(["xdotool", *map(str, args)], capture_output=True, text=True).stdout.split()

    def windows(process):
        return [int(window) for window in xdotool("search", "--all", "--onlyvisible", "--pid", process, "--name", ".")]

    def close(window):
        """What a window manager sends for the ×. Not every xdotool has it."""
        x11 = ctypes.CDLL("libX11.so.6")
        x11.XOpenDisplay.restype, x11.XInternAtom.restype = ctypes.c_void_p, ctypes.c_ulong
        x11.XSendEvent.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_long, ctypes.c_void_p]
        x11.XInternAtom.argtypes, x11.XCloseDisplay.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int], [ctypes.c_void_p]
        display = x11.XOpenDisplay(None)
        atom = lambda name: x11.XInternAtom(display, name, 0)
        message = Message(type=33, window=window, message=atom(b"WM_PROTOCOLS"), format=32)
        message.data[0] = atom(b"WM_DELETE_WINDOW")
        x11.XSendEvent(display, window, 0, 0, ctypes.byref(message))
        x11.XCloseDisplay(display)

    def close_tab():
        xdotool("key", "ctrl+w")


def check(what, right, seen=""):
    print(f"leftovers: {'ok' if right else 'FAILED'} - {what} ({seen})")
    if not right:
        failures.append(what)


class Browser:
    def __init__(self, program, *addresses):
        self.program, self.others = program, set(engine())
        self.profile = Path(tempfile.mkdtemp(prefix="gunwale-leftovers-"))
        (self.profile / "config").mkdir()
        settings = {"version": 2, "onboardingCompleted": True, "updates": {"autoCheck": False}, "performance": {"memorySaver": False}}
        (self.profile / "config" / "config.json").write_text(json.dumps(settings))
        self.ours = set()
        self.process = self.start(*addresses)

    def start(self, *args):
        seen.clear()
        quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
        process = subprocess.Popen([self.program, *args], env=os.environ | {"MB_PROFILE_DIR": str(self.profile)}, **quiet)
        wanted = {address.rsplit("/", 1)[-1].encode() for address in args if address.startswith("http")}
        end = time.monotonic() + 90
        while time.monotonic() < end and not wanted <= set(seen):
            time.sleep(0.2)
        time.sleep(4)
        return process

    def prepared(self):
        """Waits for the lists of the blocker: a process of its own, which ends by itself (37 to 42 s on a slow computer)."""
        end = time.monotonic() + 90
        while time.monotonic() < end and any("--prepare-lists" in command_line(process) for process in self.tree()):
            time.sleep(0.1)

    def tree(self):
        """The engine's processes that hang under this browser, or did before their parent ended."""
        now = {process: parent for process, parent in engine().items() if process not in self.others}
        # Where programs run as administrator, as on GitHub, WebView2 hangs under the Explorer.
        folders = [self.profile.name, f"gunwale-private-{self.process.pid}-"]
        self.ours |= {process for process in set(now) - self.ours if any(f in command_line(process) for f in folders)}
        for _ in now:
            self.ours |= {process for process, parent in now.items() if parent == self.process.pid or parent in self.ours}
        return self.ours & set(now)

    def fewer(self, what, most):
        """Waits until no more than `most` of the engine's processes are there."""
        start = time.monotonic()
        while len(self.tree()) > most and time.monotonic() - start < LONGEST:
            time.sleep(0.1)
        left = self.tree()
        check(what, len(left) <= most, f"{len(left)} left, {time.monotonic() - start:.1f} s")
        return left

    def end(self, what):
        self.tree()
        for window in windows(self.process.pid):
            close(window)
        self.fewer(what, 0)
        self.forget()

    def forget(self):
        try:
            self.process.wait(10)
        except subprocess.TimeoutExpired:
            check("the program ended", False, "still there")
            self.process.kill()
        time.sleep(1)
        shutil.rmtree(self.profile, ignore_errors=True)


def main():
    program = str(Path(sys.argv[1]).resolve())
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    at = f"http://127.0.0.1:{server.server_port}/"

    browser = Browser(program, at + "a", at + "b", at + "c")
    browser.prepared()
    with_three = len(browser.tree())
    check("three pages have processes", with_three >= 3, f"{with_three} processes")
    close_tab()
    with_two = len(browser.fewer("a closed tab takes its process with it", with_three - 1))

    before = windows(browser.process.pid)
    browser.start("--private", at + "p")
    beside, end = [], time.monotonic() + LONGEST
    while not beside and time.monotonic() < end:
        time.sleep(0.5)
        beside = [window for window in windows(browser.process.pid) if window not in before]
    browser.prepared()
    more = len(browser.tree())
    check("a private window has processes of its own", len(beside) == 1 and more > with_two, f"{more} processes, {len(before)} and {len(beside)} windows")
    for window in beside:
        close(window)
    browser.fewer("a closed private window takes its processes with it", with_two)
    browser.end("nothing stays after the last window")

    browser = Browser(program, at + "a", at + "busy")
    browser.end("nothing stays after a page that never ends")

    browser = Browser(program, at + "a", at + "b")
    browser.start("--private", at + "p")
    browser.tree()
    browser.process.kill()
    browser.fewer("nothing stays when the program is ended by force", 0)
    browser.forget()

    print(f"{len(failures)} failed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(line_buffering=True)
    sys.exit(main())
