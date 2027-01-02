"""Menus that close again, on Windows, with the real mouse and keyboard.

    python benchmarks/menus.py target/debug/gunwale.exe

Opens each menu several times in a row and closes it with a click outside, with Esc and by choosing a row. The
screen says whether a menu is there. Between two rounds the panel that holds the menus has time to rest, as it
does for a person. It moves the pointer: leave the computer alone while it runs.
"""

import base64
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
import zlib
import struct
from ctypes import wintypes
from pathlib import Path

from devtools import Page, target

user32, gdi32 = ctypes.WinDLL("user32"), ctypes.WinDLL("gdi32")
user32.GetDC.restype = wintypes.HDC
user32.GetDC.argtypes = [wintypes.HWND]
user32.SetWindowPos.argtypes = [wintypes.HWND, wintypes.HWND] + [ctypes.c_int] * 4 + [wintypes.UINT]
user32.SetForegroundWindow.argtypes = [wintypes.HWND]
user32.SetProcessDPIAware()

CONTROL, ESCAPE = 0x11, 0x1B
PAGE = (b"<!doctype html><title>page</title><body style='margin:0;height:100vh;background:#2a2'>"
        b"<a href='/link' style='position:fixed;left:40px;top:60px;width:160px;height:40px;background:#fff'>a link</a>"
        b"<textarea style='position:fixed;left:40px;top:160px;width:160px;height:60px'>words</textarea>")
# Where a click closes a menu: on the page, far from every menu.
AWAY = (560, 620)
PORT = 9333

loads, failures = [0], []


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/":
            loads[0] += 1
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(PAGE)))
        self.end_headers()
        self.wfile.write(PAGE)

    def log_message(self, *_):
        pass


def check(what, right, seen=""):
    print(f"menus: {'ok' if right else 'FAILED'} - {what}{'' if right else f' ({seen})'}", flush=True)
    if not right:
        failures.append(what)


def key(*codes):
    for code in codes:
        user32.keybd_event(code, 0, 0, 0)
    for code in reversed(codes):
        user32.keybd_event(code, 0, 2, 0)


def move(x, y):
    user32.SetCursorPos(x, y)
    user32.mouse_event(1, 0, 0, 0, 0)


def click(point, right=False):
    move(*point)
    time.sleep(0.2)
    user32.mouse_event(8 if right else 2, 0, 0, 0, 0)
    time.sleep(0.05)
    user32.mouse_event(16 if right else 4, 0, 0, 0, 0)


class Header(ctypes.Structure):
    _fields_ = [("size", wintypes.DWORD), ("width", wintypes.LONG), ("height", wintypes.LONG), ("planes", wintypes.WORD),
                ("bits", wintypes.WORD), ("compression", wintypes.DWORD), ("image", wintypes.DWORD),
                ("x", wintypes.LONG), ("y", wintypes.LONG), ("used", wintypes.DWORD), ("important", wintypes.DWORD)]


gdi32.CreateCompatibleDC.restype = gdi32.CreateCompatibleBitmap.restype = gdi32.SelectObject.restype = wintypes.HANDLE
gdi32.CreateCompatibleDC.argtypes = [wintypes.HDC]
gdi32.CreateCompatibleBitmap.argtypes = [wintypes.HDC, ctypes.c_int, ctypes.c_int]
gdi32.SelectObject.argtypes = [wintypes.HANDLE, wintypes.HANDLE]
gdi32.DeleteObject.argtypes = gdi32.DeleteDC.argtypes = [wintypes.HANDLE]
gdi32.BitBlt.argtypes = [wintypes.HANDLE] + [ctypes.c_int] * 4 + [wintypes.HDC, ctypes.c_int, ctypes.c_int, wintypes.DWORD]
gdi32.GetDIBits.argtypes = [wintypes.HDC, wintypes.HANDLE, wintypes.UINT, wintypes.UINT, ctypes.c_void_p, ctypes.c_void_p,
                            wintypes.UINT]


def capture(left, top, width, height):
    """The screen there, as rows of blue, green, red and one more byte. Point by point takes minutes."""
    screen = user32.GetDC(None)
    memory = gdi32.CreateCompatibleDC(screen)
    bitmap = gdi32.CreateCompatibleBitmap(screen, width, height)
    old = gdi32.SelectObject(memory, bitmap)
    # With the windows that are drawn in layers.
    gdi32.BitBlt(memory, 0, 0, width, height, screen, left, top, 0x00CC0020 | 0x40000000)
    gdi32.SelectObject(memory, old)
    header = Header(size=40, width=width, height=-height, planes=1, bits=32)
    pixels = ctypes.create_string_buffer(width * height * 4)
    gdi32.GetDIBits(screen, bitmap, 0, height, pixels, ctypes.byref(header), 0)
    gdi32.DeleteObject(bitmap)
    gdi32.DeleteDC(memory)
    return pixels.raw


class Area:
    """Points of the screen where a menu shows when it is open."""

    def __init__(self, left, top, right, bottom):
        self.box = (left, top, right - left, bottom - top)
        self.points = [(x - left, y - top) for x in range(left, right, 13) for y in range(top, bottom, 13)]

    def read(self):
        pixels, width = capture(*self.box), self.box[2]
        return [pixels[(y * width + x) * 4:(y * width + x) * 4 + 3] for x, y in self.points]

    def changed(self, before):
        return sum(a != b for a, b in zip(before, self.read())) / len(self.points)


def picture(name):
    """The window as it is on the screen, half as large, into the log."""
    width, height = 1000, 700
    pixels = capture(0, 0, width, height)
    rgb = bytearray()
    for y in range(0, height, 2):
        rgb.append(0)
        for x in range(0, width, 2):
            at = (y * width + x) * 4
            rgb += pixels[at:at + 3][::-1]

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    head = struct.pack(">IIBBBBB", width // 2, height // 2, 8, 2, 0, 0, 0)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(bytes(rgb), 9)) + chunk(b"IEND", b"")
    print(f"menus:png:{name}:{base64.b64encode(png).decode()}", flush=True)


class Browser:
    def __init__(self, program, address, debug=False, **appearance):
        self.profile = Path(tempfile.gettempdir()) / f"gunwale-menus-{uuid.uuid4().hex}"
        (self.profile / "config").mkdir(parents=True)
        settings = {"version": 2, "onboardingCompleted": True, "language": "en", "updates": {"autoCheck": False},
                    "appearance": appearance, "performance": {"memorySaver": False}, "adblock": {"enabled": False}}
        (self.profile / "config" / "config.json").write_text(json.dumps(settings))
        environment = os.environ | {"MB_PROFILE_DIR": str(self.profile)}
        if debug:
            environment["MB_DEBUG_PORT"] = str(PORT)
        self.process = subprocess.Popen([program, address], env=environment)
        for _ in range(60):
            time.sleep(1)
            if self.process.poll() is not None:
                raise SystemExit(f"the browser ended with code {self.process.returncode}")
            if loads[0] and self.window():
                break
        else:
            raise SystemExit("no page after a minute")
        window = self.window()
        user32.SetWindowPos(window, None, 0, 0, 1000, 700, 0x0004)
        user32.SetForegroundWindow(window)
        time.sleep(3)
        origin, client = wintypes.POINT(), wintypes.RECT()
        user32.ClientToScreen(window, ctypes.byref(origin))
        user32.GetClientRect(window, ctypes.byref(client))
        self.left, self.top, self.width, self.height = origin.x, origin.y, client.right, client.bottom
        print(f"menus: the window begins at {origin.x}, {origin.y} and is {client.right} x {client.bottom}", flush=True)
        click(AWAY)
        time.sleep(1)

    def window(self):
        found = []

        @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
        def look(window, _):
            owner, box = wintypes.DWORD(), wintypes.RECT()
            user32.GetWindowThreadProcessId(window, ctypes.byref(owner))
            user32.GetWindowRect(window, ctypes.byref(box))
            if owner.value == self.process.pid and user32.IsWindowVisible(window) and box.right - box.left > 400:
                found.append(window)
            return True

        user32.EnumWindows(look, 0)
        return found[0] if found else None

    def end(self):
        check("the browser is still there", self.process.poll() is None, self.process.poll())
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(self.process.pid)], capture_output=True)
        loads[0] = 0
        time.sleep(2)


def past_first_run():
    """A runner of Windows 11 starts under the questions of a first sign-in, which cover the desktop."""
    for name in ("WWAHost.exe", "UserOOBEBroker.exe", "CloudExperienceHostBroker.exe"):
        subprocess.run(["taskkill", "/F", "/IM", name], capture_output=True)
    key(ESCAPE)
    time.sleep(3)


PANEL = [None]
STATE = ("JSON.stringify([document.hasFocus(), document.visibilityState, (window.__log || []).splice(0), "
         "document.querySelector('#panel') && !document.querySelector('#panel').hidden])")
WATCH = ("window.__log || (window.__log = [], ['focus', 'blur'].forEach(kind => addEventListener(kind, "
         "e => e.target === window && __log.push(kind + ' ' + Date.now() % 100000)))); 1")


def in_front():
    window = user32.GetForegroundWindow()
    title = ctypes.create_unicode_buffer(200)
    user32.GetWindowTextW(window, title, 200)
    return title.value


def panel_state():
    try:
        if PANEL[0] is None:
            found = target(PORT, lambda p: "overlay" in p.get("url", ""))
            if not found:
                return "no panel page"
            PANEL[0] = Page(found["webSocketDebuggerUrl"])
        PANEL[0].run(WATCH)
        return PANEL[0].run(STATE)
    except Exception as e:
        PANEL[0] = None
        return f"no answer: {e}"


def rounds(name, at, area, how="click", button="right", row=None, count=4, wait=3.0, again=None, away=AWAY):
    """Open the menu at `at` and close it, `count` times. `wait` is the time between two rounds."""
    seen = []
    for number in range(1, count + 1):
        subprocess.run(["taskkill", "/F", "/IM", "wsl.exe"], capture_output=True)
        move(*AWAY)
        time.sleep(wait)
        was_front = in_front()
        before = area.read()
        click(at, right=button == "right")
        if again:
            # The right button once more, with the menu open: it comes to the new place.
            time.sleep(1.0)
            click(again, right=True)
        time.sleep(1.5)
        if number == 2:
            picture(f"{name.replace(' ', '-')}-{how}")
        opened = area.changed(before)
        loaded = loads[0]
        state = panel_state()
        front = in_front()
        if how == "click":
            click(away)
        elif how == "esc":
            key(ESCAPE)
        else:
            click((at[0] + row[0], at[1] + row[1]))
        time.sleep(1.5)
        move(*AWAY)
        time.sleep(0.5)
        left_open = area.changed(before)
        right = opened > 0.3 and left_open < 0.15
        if how == "row":
            right = opened > 0.3 and loads[0] == loaded + 1 and left_open < 0.15
        seen.append((round(opened, 2), round(left_open, 2), right))
        if not right:
            print(f"menus: {name}, round {number}: in front before {was_front!r}, open {front!r} {state}; "
                  f"after {in_front()!r} {panel_state()}", flush=True)
        if not right and left_open >= 0.15:
            # Leave nothing open for the next round, and say whether Esc still does it.
            key(ESCAPE)
            time.sleep(1.0)
            print(f"menus: {name}, round {number}: Esc afterwards leaves {area.changed(before):.2f}", flush=True)
    way = {"click": "a click outside", "esc": "Esc", "row": "choosing a row"}[how]
    check(f"{name}: {way} closes it {count} times in a row", all(s[2] for s in seen), f"(open, left, right) {seen}")


def all_menus(program, address):
    page = Area(320, 315, 440, 450)
    PANEL[0] = None
    browser = Browser(program, address, debug=True)
    rounds("page menu", (300, 300), page)
    rounds("page menu without a pause", (300, 300), page, wait=0.1)
    rounds("page menu", (300, 300), page, how="esc")
    # The third row is "Reload".
    rounds("page menu", (300, 300), page, how="row", row=(60, 92))
    rounds("tab menu", (100, 22), Area(120, 110, 240, 230))
    rounds("tab menu", (100, 22), Area(120, 110, 240, 230), how="esc")
    rounds("toolbar menu", (135, 60), Area(150, 110, 270, 200))
    # The right button again while the menu is open.
    rounds("page menu, right button twice", (300, 300), Area(720, 215, 840, 350), again=(700, 200))
    rounds("page menu, right button on it again", (300, 300), page, again=(300, 300))
    rounds("link menu", (100, 165), Area(120, 180, 240, 320))
    rounds("field menu", (100, 265), Area(120, 280, 240, 420))
    right = browser.left + browser.width
    rounds("main menu", (right - 18, 60), Area(right - 220, 110, right - 40, 260), button="left")
    key(CONTROL, ord("T"))
    time.sleep(2)
    rounds("New Tab page menu", (300, 400), Area(320, 415, 440, 500))
    browser.end()


def bar_menus(program, address):
    """The menus of the bookmarks bar, from their second opening on. The debugging port says where they are."""
    PANEL[0] = None
    browser = Browser(program, address, debug=True, bookmarksBarMode="always")
    # The page has the keyboard: it becomes a bookmark.
    key(CONTROL, ord("D"))
    time.sleep(2)
    key(ESCAPE)
    time.sleep(1)
    found = target(PORT, lambda p: "chrome" in p.get("url", "") and "overlay" not in p.get("url", ""))
    if not found:
        check("the top bar answers the debugging port", False, "no page")
        browser.end()
        return
    top = Page(found["webSocketDebuggerUrl"])
    rects = json.loads(top.run("JSON.stringify(['#bookmarks-bar', '#bookmarks-bar .bm[data-url]'].map(s => { "
                               "const e = document.querySelector(s); if (!e) return null; "
                               "const r = e.getBoundingClientRect(); return [r.left, r.top, r.width, r.height, devicePixelRatio]; }))"))
    print(f"menus: the bar and its bookmark are at {rects}", flush=True)
    if not all(rects):
        check("there is a bookmark on the bar", False, rects)
        browser.end()
        return
    (x, y, width, height, scale), (bx, by, bw, bh, _) = rects
    mark = (int(browser.left + (bx + bw / 2) * scale), int(browser.top + (by + bh / 2) * scale))
    empty = (int(browser.left + (x + width - 120) * scale), int(browser.top + (y + height / 2) * scale))
    below = int(browser.top + (y + height) * scale)
    under_mark = Area(mark[0] - 20, below + 20, mark[0] + 150, below + 150)
    under_empty = Area(empty[0] - 250, below + 10, empty[0] - 20, below + 90)
    rounds("bookmark menu of the bar", mark, under_mark)
    rounds("bookmark menu of the bar, without a pause", mark, under_mark, wait=0.1)
    rounds("bookmark menu of the bar", mark, under_mark, how="esc")
    rounds("bookmark menu of the bar, click on the bar", mark, under_mark, away=(empty[0] - 300, empty[1]))
    rounds("menu of the bar itself", empty, under_empty)
    # Longer than the panel is kept.
    rounds("bookmark menu of the bar, a minute apart", mark, under_mark, count=3, wait=65.0)
    rounds("page menu, a minute apart", (300, 300), Area(320, 315, 440, 450), count=3, wait=65.0)
    browser.end()


def why_twice(program, address):
    """The right button twice, with what the page of the panel knows."""
    browser = Browser(program, address, debug=True)
    area = Area(720, 215, 840, 350)
    panel = None
    for number in range(1, 4):
        move(*AWAY)
        time.sleep(3.0)
        before = area.read()
        click((300, 300), right=True)
        time.sleep(1.0)
        if panel is None:
            found = target(PORT, lambda p: "overlay" in p.get("url", ""))
            if not found:
                print("menus: no debugging port for the panel")
                break
            panel = Page(found["webSocketDebuggerUrl"])
            panel.run("window.__log = []; for (const kind of ['focus', 'blur']) "
                      "addEventListener(kind, e => e.target === window && __log.push(kind + ' ' + Date.now() % 100000)); 1")
        click((700, 200), right=True)
        time.sleep(1.5)
        state = panel.run("JSON.stringify([document.hasFocus(), document.visibilityState, window.__log.splice(0)])")
        opened = area.changed(before)
        click(AWAY)
        time.sleep(1.0)
        after = panel.run("JSON.stringify([document.hasFocus(), document.visibilityState, window.__log.splice(0)])")
        print(f"menus: why twice, round {number}: open {opened:.2f} {state}; after the click {area.changed(before):.2f} {after}",
              flush=True)
        key(ESCAPE)
        time.sleep(0.5)
    browser.end()


def why(program, address):
    """The same page menu with the debugging port: what the page of the panel knows about the keyboard."""
    browser = Browser(program, address, debug=True)
    area = Area(320, 315, 440, 450)
    panel = None
    for number in range(1, 5):
        move(*AWAY)
        time.sleep(3.0)
        before = area.read()
        click((300, 300), right=True)
        time.sleep(1.5)
        if panel is None:
            found = target(PORT, lambda p: "overlay" in p.get("url", ""))
            if not found:
                print("menus: no debugging port for the panel")
                break
            panel = Page(found["webSocketDebuggerUrl"])
            panel.run("window.__log = []; for (const kind of ['focus', 'blur']) "
                      "addEventListener(kind, e => e.target === window && __log.push(kind + ' ' + Date.now() % 100000)); 1")
        state = panel.run("JSON.stringify([document.hasFocus(), document.visibilityState, window.__log.splice(0)])")
        opened = area.changed(before)
        click(AWAY)
        time.sleep(1.0)
        after = panel.run("JSON.stringify([document.hasFocus(), document.visibilityState, window.__log.splice(0)])")
        print(f"menus: why, round {number}: open {opened:.2f} {state}; after the click {area.changed(before):.2f} {after}",
              flush=True)
        key(ESCAPE)
        time.sleep(0.5)
    browser.end()


class Gui(ctypes.Structure):
    _fields_ = [("size", wintypes.DWORD), ("flags", wintypes.DWORD), ("active", wintypes.HWND), ("focus", wintypes.HWND),
                ("capture", wintypes.HWND), ("menu", wintypes.HWND), ("move", wintypes.HWND), ("caret", wintypes.HWND),
                ("box", wintypes.RECT)]


user32.GetGUIThreadInfo.argtypes = [wintypes.DWORD, ctypes.POINTER(Gui)]
user32.SetFocus.argtypes = [wintypes.HWND]
user32.AttachThreadInput.argtypes = [wintypes.DWORD, wintypes.DWORD, wintypes.BOOL]
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]


def focused():
    info = Gui(size=ctypes.sizeof(Gui))
    user32.GetGUIThreadInfo(0, ctypes.byref(info))
    return info.focus


def give_focus(window):
    """The keyboard goes to `window` of the browser, as when something takes it from a menu that just opened."""
    mine = ctypes.windll.kernel32.GetCurrentThreadId()
    theirs = user32.GetWindowThreadProcessId(window, None)
    user32.AttachThreadInput(mine, theirs, True)
    user32.SetFocus(window)
    user32.AttachThreadInput(mine, theirs, False)


def lost(name, at, area, away):
    """A menu that loses the keyboard in its first moments, then a press outside."""
    seen = []
    for number in range(1, 4):
        subprocess.run(["taskkill", "/F", "/IM", "wsl.exe"], capture_output=True)
        click(AWAY)
        move(*AWAY)
        time.sleep(3.0)
        page = focused()
        before = area.read()
        start = time.monotonic()
        click(at, right=True)
        while area.changed(before) < 0.3 and time.monotonic() - start < 3:
            time.sleep(0.01)
        give_focus(page)
        took = time.monotonic() - start
        time.sleep(1.5)
        opened, state, now = area.changed(before), panel_state(), focused()
        click(away)
        time.sleep(1.5)
        move(*AWAY)
        time.sleep(0.5)
        left = area.changed(before)
        seen.append((round(opened, 2), round(left, 2)))
        print(f"menus: {name}, round {number}: keyboard back to {page} after {took:.2f} s (now {now}), "
              f"open {opened:.2f} {state}, after the press {left:.2f}", flush=True)
        if number == 2:
            picture(f"{name.replace(' ', '-')}")
        if left >= 0.15:
            front = user32.GetForegroundWindow()
            title, owner = ctypes.create_unicode_buffer(200), wintypes.DWORD()
            user32.GetWindowTextW(front, title, 200)
            user32.GetWindowThreadProcessId(front, ctypes.byref(owner))
            names = subprocess.run(["tasklist", "/FI", f"PID eq {owner.value}", "/NH"], capture_output=True, text=True).stdout
            print(f"menus: {name}, round {number}: in front '{title.value}' {names.split()[:2]}", flush=True)
            picture(f"FAILED-{name.replace(' ', '-')}-{number}")
            key(ESCAPE)
            time.sleep(1.0)
            print(f"menus: {name}, round {number}: Esc afterwards leaves {area.changed(before):.2f}", flush=True)
    check(f"{name}: a press outside closes it 3 times", all(o > 0.3 and l < 0.15 for o, l in seen), f"(open, left) {seen}")


def lost_focus(program, address):
    PANEL[0] = None
    browser = Browser(program, address, debug=True, bookmarksBarMode="always")
    lost("page menu without the keyboard, press on the page", (300, 300), Area(320, 315, 440, 450), AWAY)
    lost("tab menu without the keyboard, press on the page", (100, 22), Area(120, 110, 240, 230), AWAY)
    click((300, 300))
    key(CONTROL, ord("D"))
    time.sleep(2)
    key(ESCAPE)
    time.sleep(1)
    found = target(PORT, lambda p: "chrome" in p.get("url", "") and "overlay" not in p.get("url", ""))
    top = Page(found["webSocketDebuggerUrl"])
    x, y, width, height, scale = json.loads(top.run(
        "(() => { const r = document.querySelector('#bookmarks-bar').getBoundingClientRect(); "
        "return JSON.stringify([r.left, r.top, r.width, r.height, devicePixelRatio]); })()"))
    bx, by, bw, bh = json.loads(top.run(
        "(() => { const r = document.querySelector('#bookmarks-bar .bm[data-url]').getBoundingClientRect(); "
        "return JSON.stringify([r.left, r.top, r.width, r.height]); })()"))
    mark = (int(browser.left + (bx + bw / 2) * scale), int(browser.top + (by + bh / 2) * scale))
    empty = (int(browser.left + (x + width - 120) * scale), int(browser.top + (y + height / 2) * scale))
    below = int(browser.top + (y + height) * scale)
    under = Area(mark[0] - 20, below + 20, mark[0] + 150, below + 150)
    lost("bookmark menu without the keyboard, press on the page", mark, under, AWAY)
    lost("bookmark menu without the keyboard, press on the bar", mark, under, empty)
    browser.end()


def main(program):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    address = f"http://127.0.0.1:{server.server_address[1]}/"
    past_first_run()
    if "--lost" in sys.argv:
        lost_focus(program, address)
        print(f"menus: {len(failures)} failed")
        sys.exit(1 if failures else 0)
    all_menus(program, address)
    bar_menus(program, address)
    why(program, address)
    why_twice(program, address)
    print(f"menus: {len(failures)} failed")
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main(sys.argv[1])
