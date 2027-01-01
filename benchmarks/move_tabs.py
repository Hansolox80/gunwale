"""New windows and tabs that change their window, on Windows, with the real mouse and keyboard.

    python benchmarks/move_tabs.py target/debug/gunwale.exe

Starts the program with a clean profile and pages of a small server on this computer, presses Ctrl+N and drags
tabs: out of the window, into another one, with Esc on the way, pinned, in a group, in a Split View, with a video
that plays, and in the sidebar. The pages tell the server all the time who they are, so a page that was loaded
again shows. It moves the pointer: leave the computer alone for the two minutes that it takes.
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
from ctypes import wintypes
from pathlib import Path
from urllib.parse import parse_qsl, urlsplit

PAGE = """<!doctype html><title>NAME</title><body style="margin:0;height:4000px;background:#cfc">
<textarea id=text></textarea><canvas id=canvas width=64 height=64></canvas><video id=video muted></video><script>
const id = Math.random().toString(36).slice(2), name = document.title;
let told = 0, keys = 0, pauses = 0;
text.value = 'typed ' + id;
if (name === 'video') {
  const paint = canvas.getContext('2d');
  setInterval(() => { paint.fillStyle = `hsl(${Date.now() / 10 % 360} 90% 50%)`; paint.fillRect(0, 0, 64, 64); }, 40);
  video.srcObject = canvas.captureStream(25);
  video.onpause = () => pauses++;
  video.play();
}
// A site that wants the key for itself.
addEventListener('keydown', e => { if (e.ctrlKey && e.key.toLowerCase() === 'n') { keys++; e.preventDefault(); } }, true);
setTimeout(() => scrollTo(0, 700), 800);
setInterval(() => fetch('/tell', { method: 'POST', body: new URLSearchParams({ id, name, told: ++told, keys, pauses,
  text: text.value === 'typed ' + id, scroll: scrollY, time: video.currentTime, paused: video.paused,
  shown: document.visibilityState, size: innerWidth + 'x' + innerHeight }) }), 250);
</script>"""

user32 = ctypes.WinDLL("user32")
user32.SetWindowPos.argtypes = [wintypes.HWND, wintypes.HWND] + [ctypes.c_int] * 4 + [wintypes.UINT]
CONTROL, ESCAPE, F6 = 0x11, 0x1B, 0x75

loads, told, failures = {}, {}, []


class Site(http.server.BaseHTTPRequestHandler):
    def answer(self, body=b""):
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        name = urlsplit(self.path).path.strip("/")
        loads[name] = loads.get(name, 0) + 1
        self.answer(PAGE.replace("NAME", name).encode())

    def do_POST(self):
        news = dict(parse_qsl(self.rfile.read(int(self.headers["Content-Length"])).decode()))
        told[news["name"]] = news | {"at": time.monotonic()}
        self.answer()

    def log_message(self, *_):
        pass


def check(what, right, seen=""):
    print(f"tabs: {'ok' if right else 'FAILED'} - {what}{'' if right else f' ({seen})'}")
    if not right:
        failures.append(what)


def key(*codes):
    for code in codes:
        user32.keybd_event(code, 0, 0, 0)
    for code in reversed(codes):
        user32.keybd_event(code, 0, 2, 0)


def move(x, y):
    user32.SetCursorPos(x, y)
    # A move of nothing: the window under the pointer hears of it.
    user32.mouse_event(1, 0, 0, 0, 0)


def click(x, y):
    move(x, y)
    time.sleep(0.15)
    user32.mouse_event(2, 0, 0, 0, 0)
    user32.mouse_event(4, 0, 0, 0, 0)
    time.sleep(0.5)


def drag(start, end):
    move(*start)
    time.sleep(0.2)
    user32.mouse_event(2, 0, 0, 0, 0)
    time.sleep(0.1)
    for step in range(1, 16):
        move(*(a + (b - a) * step // 15 for a, b in zip(start, end)))
        time.sleep(0.03)
    time.sleep(0.5)


def drop(seconds=2.5):
    user32.mouse_event(4, 0, 0, 0, 0)
    time.sleep(seconds)


class Browser:
    def __init__(self, program, tabs, layout="standard", **session):
        loads.clear(), told.clear()
        self.profile = Path(tempfile.gettempdir()) / f"gunwale-tabs-{uuid.uuid4().hex}"
        (self.profile / "config").mkdir(parents=True)
        settings = {"version": 2, "onboardingCompleted": True, "language": "en", "updates": {"autoCheck": False},
                    "appearance": {"layout": layout}, "performance": {"memorySaver": False}}
        (self.profile / "config" / "config.json").write_text(json.dumps(settings))
        (self.profile / "config" / "session.json").write_text(json.dumps({"tabs": tabs, "activeIndex": len(tabs) - 1} | session))
        self.process = subprocess.Popen([program], env=os.environ | {"MB_PROFILE_DIR": str(self.profile)})
        for _ in range(60):
            time.sleep(1)
            if self.process.poll() is not None:
                raise SystemExit(f"the browser ended with code {self.process.returncode}")
            if told and self.windows():
                break
        else:
            raise SystemExit("no page after a minute")
        time.sleep(3)
        self.first = self.windows()[0]
        self.put(self.first, 0)

    def look(self):
        """Every window of the program on the screen, with its box."""
        found = []

        @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
        def look(window, _):
            owner, box = wintypes.DWORD(), wintypes.RECT()
            user32.GetWindowThreadProcessId(window, ctypes.byref(owner))
            user32.GetWindowRect(window, ctypes.byref(box))
            if owner.value == self.process.pid and user32.IsWindowVisible(window):
                found.append((window, (box.left, box.top, box.right - box.left, box.bottom - box.top)))
            return True

        user32.EnumWindows(look, 0)
        return found

    def windows(self):
        return [window for window, (_, _, width, height) in self.look() if width > 400 and height > 200]

    def plates(self):
        """The small picture of the tab that goes with the pointer."""
        return [box for _, box in self.look() if 100 < box[2] < 400 and 20 < box[3] < 100]

    def box(self, window):
        return dict(self.look())[window]

    def put(self, window, y):
        user32.SetWindowPos(window, None, 0, y, 1000, 370, 0x0004)
        time.sleep(1)

    def session(self):
        """The tabs of each window, as the browser keeps them for the next start."""
        kept = json.loads((self.profile / "config" / "session.json").read_text(encoding="utf-8"))
        return [([tab["url"].rsplit("/", 1)[-1] + ("*" if tab.get("pinned") else "") + ("+" if tab.get("group") is not None else "")
                  for tab in window["tabs"]], window.get("split") is not None) for window in [kept] + kept.get("windows", [])]

    def wait(self, tabs=None, windows=None):
        """The file of the session is written a little later, and a window ends with its engine."""
        for _ in range(50):
            if (tabs is None or sorted(self.session()) == sorted(tabs)) and (windows is None or self.windows() == windows):
                return True
            time.sleep(0.2)
        return False

    def end(self):
        code = self.process.poll()
        check("the browser is still there", code is None, f"code {code}")
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(self.process.pid)], capture_output=True)
        time.sleep(1)


def is_the_same(name, before):
    # A tab that is clicked while it is in front scrolls to the top: only drag it here.
    asked = time.monotonic()
    while told[name]["at"] < asked and time.monotonic() < asked + 5:
        time.sleep(0.1)
    now = told[name]
    check(f"the page \"{name}\" was not loaded again, and has its text and its place",
          loads[name] == 1 and now["id"] == before["id"] and now["text"] == "true" and now["scroll"] == "700" and now["at"] >= asked,
          f"{loads} {before} {now}")


def new_windows(program, tab):
    browser = Browser(program, [tab("a")])
    x, y = 300, 200
    for name, focus in [("the page", lambda: click(x, y)), ("the address bar", lambda: key(F6)), ("a New Tab page", None)]:
        before = browser.windows()
        if focus:
            click(x, y)
            focus()
            time.sleep(0.5)
        key(CONTROL, ord("N"))
        time.sleep(3)
        new = [window for window in browser.windows() if window not in before]
        check(f"Ctrl+N in {name} opens a window", len(new) == 1, f"{before} {browser.windows()}")
        if new and focus:
            # The next one starts from the New Tab page of the last window.
            if name == "the page":
                key(CONTROL, ord("W"))
                check("and the window goes with its only tab", browser.wait(windows=before), browser.windows())
    check("no page saw the key", told["a"]["keys"] == "0", told["a"])
    browser.end()


def tabs_in_a_row(program, tab):
    browser = Browser(program, [tab("pinned", pinned=True), tab("b"), tab("video")])
    before, video = browser.windows(), dict(told["video"])
    # The pinned tab is small, the others are 200 wide.
    at = {"pinned": (25, 25), "b": (140, 25), "video": (340, 25)}
    size = browser.box(browser.first)[2:]
    drag(at["video"], (500, 300))
    check("a small picture of the tab goes with the pointer", len(browser.plates()) == 1, browser.look())
    key(ESCAPE)
    time.sleep(0.5)
    check("Esc takes it away", not browser.plates(), browser.look())
    drop()
    check("and nothing was moved", browser.wait([(["pinned*", "b", "video"], False)], before),
          (browser.windows(), browser.session()))

    drag(at["video"], (500, 300))
    drop()
    second = [window for window in browser.windows() if window not in before]
    check("a tab that is dropped outside gets a window", len(second) == 1, browser.look())
    if not second:
        return browser.end()
    left, top, *its_size = browser.box(second[0])
    check("under the pointer", left < 500 < left + its_size[0] and top < 300 < top + 60, browser.box(second[0]))
    check("as large as the first", tuple(its_size) == size, (its_size, size))
    is_the_same("video", video)
    now = told["video"]
    check("the video went on", now["paused"] == "false" and now["pauses"] == "0" and float(now["time"]) > float(video["time"]) + 3, (video, now))
    check("each window has its tabs", browser.wait([(["pinned*", "b"], False), (["video"], False)]), browser.session())

    browser.put(second[0], 375)
    b = dict(told["b"])
    drag(at["b"], (20, 400))
    drop()
    is_the_same("b", b)
    check("a tab goes to the place in the other window", browser.wait([(["pinned*"], False), (["b", "video"], False)]), browser.session())
    pinned = dict(told["pinned"])
    drag(at["pinned"], (300, 400))
    drop()
    is_the_same("pinned", pinned)
    check("a pinned tab stays pinned, and the empty window closes",
          browser.wait([(["pinned*", "b", "video"], False)], second), (browser.windows(), browser.session()))
    now = told["video"]
    check("the video never stopped", now["paused"] == "false" and now["pauses"] == "0", now)
    browser.end()


def together(program, tab):
    group = {"name": "Group", "color": "blue", "collapsed": False, "pinnedToBookmarks": False}
    browser = Browser(program, [tab("left"), tab("right"), tab("c"), tab("grouped", group=0)], groups=[group], activeIndex=0,
                      split={"primary": 0, "secondary": 1, "ratio": 0.5, "orientation": "vertical"})
    before, halves = browser.windows(), [dict(told[name]) for name in ("left", "right")]
    drag((100, 25), (500, 300))
    drop()
    check("both tabs of a Split View go together, and stay so",
          browser.wait([(["c", "grouped+"], False), (["left", "right"], True)]), browser.session())
    for half in halves:
        is_the_same(half["name"], half)
    check("both are on the screen", all(told[half["name"]]["shown"] == "visible" for half in halves), told)
    for window in browser.windows():
        if window not in before:
            browser.put(window, 375)
    # Behind "c" and the name of the group.
    drag((380, 25), (600, 330))
    drop()
    check("a tab leaves its group with the window",
          browser.wait([(["c"], False), (["grouped"], False), (["left", "right"], True)]), browser.session())
    browser.end()


def sidebar(program, tab):
    browser = Browser(program, [tab("a"), tab("b"), tab("c")], layout="sidebarLeft")
    before, c = browser.windows(), dict(told["c"])
    # The tabs are under each other, each 34 px high.
    drag((100, 136), (600, 300))
    drop()
    check("a tab leaves the sidebar", len(browser.windows()) == 2 and browser.wait([(["a", "b"], False), (["c"], False)]),
          (browser.look(), browser.session()))
    is_the_same("c", c)
    browser.end()


def main():
    ctypes.WinDLL("shcore").SetProcessDpiAwareness(2)
    program = str(Path(sys.argv[1]).resolve())
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    def tab(name, **more):
        return {"url": f"http://127.0.0.1:{server.server_port}/{name}", "title": name, "pinned": False} | more

    parts = [new_windows, tabs_in_a_row, together, sidebar]
    for part in parts:
        if len(sys.argv) < 3 or part.__name__ in sys.argv[2:]:
            print(f"-- {part.__name__}")
            part(program, tab)
    print(f"{len(failures)} failed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(line_buffering=True)
    sys.exit(main())
