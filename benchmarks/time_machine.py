"""The switch of the Time Machine in the real program, on Windows and Linux: off, nothing is written.

    python benchmarks/time_machine.py target/debug/gunwale.exe

A clean profile and the pages of a small server on this computer. With the switch off, as a new profile has
it, pages are visited and no file of the Time Machine may appear. It is turned on with a click in Settings,
without a restart, and the next page has to be saved; turned off again, the file may not change any more,
also after the program was closed and started again. Linux needs xdotool and a screen (Xvfb is enough).
"""

import http.server
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

import leftovers
from leftovers import WINDOWS, close, windows

PAGE = "<!doctype html><title>%s</title><h1>%s</h1><p>A page of a test, with words enough to be kept.</p><script>fetch('/told?page=%s')</script>"

failures, told = [], set()


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        path, _, query = self.path.partition("?")
        if path == "/told":
            told.add(query.removeprefix("page="))
        name = path.strip("/")
        body = (PAGE % (name, name, name)).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def check(what, right, found=""):
    print(f"time machine: {'ok' if right else 'FAILED'} - {what}{'' if right else f' ({found})'}")
    if not right:
        failures.append(what)


def until(right, seconds=30):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if right():
            return True
        time.sleep(0.2)
    return False


class Program:
    def __init__(self, program, folder):
        self.program, self.folder, self.process = program, folder, None

    def start(self, *args):
        quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
        return subprocess.Popen([self.program, *args], env=os.environ | {"MB_PROFILE_DIR": str(self.folder)}, **quiet)

    def run(self, *args):
        self.process = self.start(*args)
        check("the window opens", until(lambda: windows(self.process.pid), 60))
        time.sleep(2)

    def visit(self, url, name):
        """A second start hands the address to the open one. Then long enough to be looked at."""
        self.start(url).wait(20)
        check(f"page {name} loads", until(lambda: name in told, 60))
        time.sleep(12)

    def quit(self):
        for window in windows(self.process.pid):
            close(window)
        try:
            self.process.wait(30)
        except subprocess.TimeoutExpired:
            check("the program ends when its window closes", False)
            self.process.kill()

    def files(self):
        return sorted(path for path in self.folder.glob("**/timemachine*"))

    def at_work(self):
        """Whether the thread of the Time Machine is there (Linux). It ends 20 s after the last thing asked of it."""
        names = []
        for task in Path(f"/proc/{self.process.pid}/task").glob("*/comm"):
            try:
                names.append(task.read_text().strip())
            except OSError:
                continue
        return "time-machine" in names

    def saved(self):
        """The addresses of the saved pages and the number of saved sessions. The file is in use: read a copy."""
        found = next(self.folder.glob("**/timemachine.sqlite3"), None)
        if not found:
            return set(), 0
        with tempfile.TemporaryDirectory() as place:
            for ending in ("", "-wal"):
                if Path(f"{found}{ending}").exists():
                    shutil.copy(f"{found}{ending}", f"{place}/copy{ending}")
            base = sqlite3.connect(f"{place}/copy")
            try:
                pages = {url.rsplit("/", 1)[-1] for (url,) in base.execute("SELECT url FROM pages")}
                sessions = base.execute("SELECT count(*) FROM sessions").fetchone()[0]
            except sqlite3.OperationalError:
                pages, sessions = set(), 0
            base.close()
        return pages, sessions

    def on(self):
        config = json.loads((self.folder / "config" / "config.json").read_text(encoding="utf-8"))
        return config.get("timeMachine", {}).get("enabled", False)

    def switch(self, to):
        """The row of the switch is the first of the section, and a click anywhere on it counts."""
        window = windows(self.process.pid)[-1]
        press_ctrl("l")
        write("gunwale://settings/#timemachine")
        time.sleep(3)
        for below in (205, 225, 185):
            click(window, 600, below)
            if until(lambda: self.on() == to, 5):
                break
        check(f"a click in Settings turns it {'on' if to else 'off'}", self.on() == to, self.on())
        time.sleep(1)


def press_ctrl(letter):
    if WINDOWS:
        code = ord(letter.upper())
        for key, how in [(0x11, 0), (code, 0), (code, 2), (0x11, 2)]:
            leftovers.user32.keybd_event(key, 0, how, 0)
    else:
        leftovers.xdotool("key", f"ctrl+{letter}")
    time.sleep(1)


def write(text):
    """Into the field that has the keyboard, then Enter."""
    if WINDOWS:
        import ctypes
        for letter in text:
            key = leftovers.user32.VkKeyScanW(ctypes.c_wchar(letter))  # the key, and whether Shift goes with it
            shift = [0x10] if key & 0x100 else []
            for code, how in [(c, 0) for c in shift + [key & 0xFF]] + [(c, 2) for c in [key & 0xFF] + shift]:
                leftovers.user32.keybd_event(code, 0, how, 0)
            time.sleep(0.02)
        time.sleep(0.5)
        for how in (0, 2):
            leftovers.user32.keybd_event(0x0D, 0, how, 0)
    else:
        leftovers.xdotool("type", "--delay", "20", text)
        time.sleep(0.5)
        leftovers.xdotool("key", "Return")


def click(window, across, down):
    """At a place of the window, in pixels from its top left corner."""
    if WINDOWS:
        import ctypes
        from ctypes import wintypes
        corner = wintypes.POINT(0, 0)
        leftovers.user32.ClientToScreen(window, ctypes.byref(corner))
        leftovers.user32.SetCursorPos(corner.x + across, corner.y + down)
        for how in (2, 4):
            leftovers.user32.mouse_event(how, 0, 0, 0, 0)
    else:
        leftovers.xdotool("mousemove", "--window", window, across, down)
        time.sleep(0.2)
        leftovers.xdotool("click", "1")


def main():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    at = f"http://127.0.0.1:{server.server_port}/"
    folder = Path(tempfile.mkdtemp(prefix="gunwale-time-machine-"))
    (folder / "config").mkdir()
    settings = {"version": 2, "onboardingCompleted": True, "language": "en", "updates": {"autoCheck": False}}
    (folder / "config" / "config.json").write_text(json.dumps(settings))
    browser = Program(str(Path(sys.argv[1]).resolve()), folder)

    # A new profile.
    browser.run(at + "first")
    check("page first loads", until(lambda: "first" in told, 60))
    time.sleep(12)
    browser.visit(at + "second", "second")
    check("off, visits write no file of the Time Machine", not browser.files(), browser.files())
    if not WINDOWS:
        check("off, its thread never started", not browser.at_work())

    # On, in the same run.
    browser.switch(True)
    browser.visit(at + "third", "third")
    if not WINDOWS:
        check("on, its thread is there after a page", browser.at_work())
    check("on, the next page is saved", until(lambda: "third" in browser.saved()[0]), browser.saved())
    pages = browser.saved()[0]
    check("what was visited before stays unsaved", not pages & {"first", "second"}, pages)

    # Off, in the same run.
    browser.switch(False)
    before = browser.saved()
    browser.visit(at + "fourth", "fourth")
    check("off again, nothing more is saved", browser.saved() == before, (before, browser.saved()))
    browser.quit()
    check("closing saves no session", browser.saved() == before, (before, browser.saved()))

    # The next run.
    stamps = [(path, path.stat().st_size, path.stat().st_mtime_ns) for path in browser.files()]
    browser.run(at + "fifth")
    time.sleep(12)
    browser.visit(at + "sixth", "sixth")
    check("off after a new start, as it was left", not browser.on())
    now = [(path, path.stat().st_size, path.stat().st_mtime_ns) for path in browser.files()]
    check("the file of the Time Machine is not touched", now == stamps, (stamps, now))
    check("the copy from before is still there", "third" in browser.saved()[0], browser.saved())
    browser.quit()

    server.shutdown()
    shutil.rmtree(folder, ignore_errors=True)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
