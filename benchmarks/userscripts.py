"""Whether an extension with `userScripts` can run a script of the person in WebView2, and what allows it.

    python userscripts.py gunwale.exe
"""

import base64
import ctypes
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from ctypes import wintypes
from pathlib import Path

from devtools import Page, open_pages, target

KEY = b"probe of user scripts"
ID = "".join(chr(ord("a") + int(c, 16)) for c in hashlib.sha256(KEY).hexdigest()[:32])
MARK = "0123456789abcdef0123456789abcdef"
WORKER = """
let state = 'not asked';
async function go() {
  try {
    if (!chrome.userScripts) { state = 'chrome.userScripts is undefined'; return; }
    await chrome.userScripts.unregister();
    await chrome.userScripts.register([{ id: 'p', matches: ['http://127.0.0.1/*'], runAt: 'document_end',
      js: [{ code: "document.documentElement.dataset.userscript = 'ran'" }] }]);
    state = 'registered';
  } catch (e) { state = String(e); }
}
go();
"""


user32 = ctypes.WinDLL("user32")
PORT = 9333


def until(right, seconds=30):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        try:
            value = right()
        except (OSError, TypeError, KeyError, ValueError):
            value = None
        if value:
            return value
        time.sleep(1)
    return None


def close(browser):
    @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    def look(window, _):
        owner = wintypes.DWORD()
        user32.GetWindowThreadProcessId(window, ctypes.byref(owner))
        if owner.value == browser.pid and user32.IsWindowVisible(window):
            user32.PostMessageW(window, 0x0010, 0, 0)
        return True

    user32.EnumWindows(look, 0)
    try:
        browser.wait(40)
    except subprocess.TimeoutExpired:
        browser.kill()
    time.sleep(4)


def say(text):
    print(f"userscripts: {text}", flush=True)


def serve():
    folder = Path(tempfile.mkdtemp())
    (folder / "index.html").write_text("<!doctype html><title>probe</title><p>probe")
    handler = partial(SimpleHTTPRequestHandler, directory=str(folder))
    handler.log_message = lambda *a: None
    server = ThreadingHTTPServer(("127.0.0.1", 0), handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{server.server_address[1]}/"


def new_profile():
    profile = Path(tempfile.gettempdir()) / f"gunwale-us-{uuid.uuid4().hex}"
    (profile / "config").mkdir(parents=True)
    files = profile / "data" / "extensions" / MARK
    files.mkdir(parents=True)
    manifest = {"manifest_version": 3, "name": "probe", "version": "1", "key": base64.b64encode(KEY).decode(),
                "permissions": ["userScripts"], "host_permissions": ["<all_urls>"],
                "background": {"service_worker": "worker.js"}}
    (files / "manifest.json").write_text(json.dumps(manifest))
    (files / "worker.js").write_text(WORKER)
    settings = {"version": 2, "onboardingCompleted": True, "language": "en", "updates": {"autoCheck": False},
                "adblock": {"enabled": False}}
    (profile / "config" / "config.json").write_text(json.dumps(settings))
    extension = {"id": ID, "source": "own", "enabled": True, "pinned": False,
                 "now": {"mark": MARK, "version": "1", "name": "probe"}}
    (profile / "config" / "extensions.json").write_text(json.dumps({"list": [extension]}))
    return profile


def run(program, profile, address, label, flags=""):
    env = os.environ | {"MB_PROFILE_DIR": str(profile), "MB_DEBUG_PORT": str(PORT)}
    if flags:
        env["WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"] = flags
    browser = subprocess.Popen([program, address], env=env)
    try:
        time.sleep(8)
        subprocess.Popen([program, address + "?again"], env=env).wait(30)
        time.sleep(8)
        worker = until(lambda: target(PORT, lambda p: ID in p.get("url", "") and p.get("type") == "service_worker"), 40)
        state = Page(worker["webSocketDebuggerUrl"]).run("state") if worker else "no worker"
        ran = None
        found = target(PORT, lambda p: p.get("url", "").endswith("?again"))
        if found:
            shown = Page(found["webSocketDebuggerUrl"])
            shown.run("location.reload()")
            time.sleep(4)
            found = target(PORT, lambda p: p.get("url", "").endswith("?again"))
            ran = Page(found["webSocketDebuggerUrl"]).run("document.documentElement.dataset.userscript || 'no'")
        listed = json.loads((profile / "config" / "extensions.json").read_text(encoding="utf-8"))["list"][0]
        say(f"{label}: worker says {state!r}, the page {ran!r}, placed {listed.get('placed')!r}")
        if not worker:
            say(f"{label}: pages {[p.get('url') for p in open_pages(PORT)]}")
    finally:
        close(browser)


def entries(profile):
    for path in profile.rglob("*Preferences"):
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except ValueError:
            continue
        entry = data.get("extensions", {}).get("settings", {}).get(ID)
        protected = ID in json.dumps(data.get("protection", {}))
        yield path, data, entry, protected


def show(profile, label):
    for path, _, entry, protected in entries(profile):
        keys = sorted(entry) if entry else None
        say(f"{label}: {path.relative_to(profile)}: entry {keys}, user_scripts_enabled "
            f"{entry.get('user_scripts_enabled') if entry else None}, mac {protected}")


def allow(profile):
    for path, data, entry, protected in entries(profile):
        if entry:
            entry["user_scripts_enabled"] = True
            path.write_text(json.dumps(data), encoding="utf-8")
            say(f"allowed in {path.relative_to(profile)} (mac {protected})")


def developer_mode(profile):
    for path in profile.rglob("Preferences"):
        data = json.loads(path.read_text(encoding="utf-8"))
        data.setdefault("extensions", {}).setdefault("ui", {})["developer_mode"] = True
        path.write_text(json.dumps(data), encoding="utf-8")
        say(f"developer mode in {path.relative_to(profile)}")


def main(program):
    address = serve()
    profile = new_profile()
    run(program, profile, address, "as added")
    show(profile, "after the first run")
    allow(profile)
    run(program, profile, address, "with the preference")
    show(profile, "after the second run")
    run(program, profile, address, "one more start")

    other = new_profile()
    run(program, other, address, "second profile")
    developer_mode(other)
    run(program, other, address, "developer mode only")


if __name__ == "__main__":
    main(sys.argv[1])
