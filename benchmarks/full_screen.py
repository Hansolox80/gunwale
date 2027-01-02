"""Full screen on Linux with a real window manager: in, out, and the window as it was.

    xvfb-run -a -s "-screen 0 1600x1000x24" python benchmarks/full_screen.py target/debug/gunwale xfwm4 [look]

A page asks for full screen after a real click (a box and a film), then F11 asks for the window. Each time the
window and the page have to fill the whole screen, and after the way out (Escape, the page's own button, F11)
both have to be exactly as before, and the page has to take clicks again. Once from a normal window and once
from a maximized one. `look` is a part of the setting `appearance` as JSON, as {"layout":"sidebarLeft"}. Needs
xdotool, wmctrl and xwininfo. With "-" for the window manager the one that runs is used.
"""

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
import urllib.parse

PAGE = """<!doctype html><title>full</title><style>body{margin:0;background:#fff}#box{width:300px;height:200px;background:#06c}
video{position:absolute;left:320px;top:0;width:300px;height:200px;background:#c60}#box:fullscreen{width:100%;height:100%}</style>
<div id=box></div><video id=film></video><script>
function tell(){fetch('/told?'+new URLSearchParams({w:innerWidth,h:innerHeight,full:(document.fullscreenElement||{id:''}).id,n:performance.now()|0}))}
for(const id of['box','film'])document.getElementById(id).onclick=function(){document.fullscreenElement?document.exitFullscreen():this.requestFullscreen().catch(e=>fetch('/refused?'+e))};
addEventListener('resize',tell);document.addEventListener('fullscreenchange',tell);setInterval(tell,250)</script>"""

failures, now = [], {}


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        path, _, query = self.path.partition("?")
        if path == "/told":
            now.update(urllib.parse.parse_qsl(query, keep_blank_values=True))
        elif path == "/refused":
            print("full screen: note - refused:", urllib.parse.unquote(query))
        body = PAGE.encode() if path == "/" else b""
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def out(*command):
    return subprocess.run(command, capture_output=True, text=True).stdout


def window(pid):
    """The largest visible window of the program: (id, x, y, width, height)."""
    found = []
    for number in out("xdotool", "search", "--onlyvisible", "--pid", str(pid)).split():
        told = out("xwininfo", "-id", number)
        size = [re.search(rf"{name}:\s+(-?\d+)", told) for name in ("Absolute upper-left X", "Absolute upper-left Y", "Width", "Height")]
        if all(size):
            found.append((number, *(int(m.group(1)) for m in size)))
    return max(found, key=lambda w: w[3] * w[4], default=None)


def state(pid):
    w = window(pid)
    return (w[1:] if w else None, (int(now.get("w", 0)), int(now.get("h", 0))), now.get("full", ""))


def settled(pid, right, seconds=6):
    """The state once `right` holds and nothing moved for a second, or what is there at the end."""
    end, last, since = time.monotonic() + seconds, None, time.monotonic()
    while time.monotonic() < end:
        seen = state(pid)
        if seen != last:
            last, since = seen, time.monotonic()
        elif right(seen) and time.monotonic() - since > 1:
            return seen
        time.sleep(0.1)
    return last


def check(what, right, found=""):
    print(f"full screen: {'ok' if right else 'FAILED'} - {what}{'' if right else f' ({found})'}", flush=True)
    if not right:
        failures.append(what)


def key(name):
    # By its name, xdotool presses Alt with F11 on Ubuntu 26.04. 95 is the key itself.
    subprocess.run(["xdotool", "key", {"F11": "95"}.get(name, name)])


def main(program, manager, look):
    screen = tuple(map(int, out("xdotool", "getdisplaygeometry").split()))
    others = [subprocess.Popen([manager], stderr=subprocess.DEVNULL)] if manager != "-" else []
    time.sleep(2)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    folder = tempfile.mkdtemp(prefix="full-screen-")
    os.makedirs(f"{folder}/config")
    with open(f"{folder}/config/config.json", "w") as file:
        json.dump({"version": 2, "onboardingCompleted": True, "appearance": look}, file)
    log = open(f"{folder}/log", "w")
    browser = subprocess.Popen([program, f"http://127.0.0.1:{server.server_port}/"], env=os.environ | {"MB_PROFILE_DIR": folder}, stdout=log, stderr=log)
    others.append(browser)
    pid = browser.pid
    try:
        end = time.monotonic() + 40
        while not now and time.monotonic() < end:
            time.sleep(0.2)
        check("the page opens", bool(now))
        for kind in ("normal", "maximized"):
            if kind == "maximized":
                subprocess.run(["wmctrl", "-i", "-r", hex(int(window(pid)[0])), "-b", "add,maximized_vert,maximized_horz"])
                time.sleep(2)
            before = settled(pid, lambda _: True)
            print("full screen: note -", kind, before, flush=True)
            whole = ((0, 0, *screen), screen)
            for name, x in (("a box", 100), ("a film", 400)):
                for way_out in ("Escape", "the button of the page", "F11"):
                    (_, left, top, width, height), page = window(pid), now
                    subprocess.run(["xdotool", "mousemove", str(left + x + (0 if look.get("layout") == "sidebarRight" else width - int(page["w"]))), str(top + height - int(page["h"]) + 100), "click", "1"])
                    full = settled(pid, lambda s: s[:2] == whole and s[2])
                    check(f"{kind}: {name} fills the screen", full[:2] == whole and full[2], full)
                    if way_out.startswith("the"):
                        subprocess.run(["xdotool", "mousemove", "500", "500", "click", "1"])
                    else:
                        key(way_out)
                    after = settled(pid, lambda s: s == before)
                    check(f"{kind}: {name}, {way_out}: the window is as before", after == before, f"{after}, not {before}")
            for way_out in ("F11", "Escape"):
                key("F11")
                full = settled(pid, lambda s: s[:2] == whole)
                check(f"{kind}: F11 fills the screen", full[:2] == whole, full)
                key(way_out)
                after = settled(pid, lambda s: s == before)
                check(f"{kind}: F11, {way_out}: the window is as before", after == before, f"{after}, not {before}")
        check("the browser still runs", browser.poll() is None)
    finally:
        for process in reversed(others):
            process.terminate()
            try:
                process.wait(10)
            except subprocess.TimeoutExpired:
                process.kill()
        shutil.rmtree(folder, ignore_errors=True)
    print(f"full screen: {len(failures)} failed")
    return bool(failures)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1], sys.argv[2], json.loads((sys.argv + ["{}"])[3])))
