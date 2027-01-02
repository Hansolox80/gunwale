"""From the buttons of Settings to an extension that runs, in both stores, on Windows.

    python stores_full.py gunwale.exe

Settings, the button of the store, the page of the extension, "Add to Gunwale" in the address bar, the
question, a restart, the panel of the extension and its removal. Pictures of the screen go to the log.
"""

import ctypes
import json
import os
import subprocess
import sys
import tempfile
import time
import uuid
from ctypes import wintypes
from pathlib import Path

import extensions_stores as stores
import menus
from devtools import open_pages
from extensions_stores import BUTTON, STATE, check, click, close, overlay, page, say, until

user32 = ctypes.windll.user32


def window_of(process):
    found = []

    @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    def look(window, _):
        owner, box = wintypes.DWORD(), wintypes.RECT()
        user32.GetWindowThreadProcessId(window, ctypes.byref(owner))
        user32.GetWindowRect(window, ctypes.byref(box))
        if owner.value == process.pid and user32.IsWindowVisible(window) and box.right - box.left > 400:
            found.append(window)
        return True

    user32.EnumWindows(look, 0)
    return found[0] if found else None


def place(process):
    window = until(lambda: window_of(process), 60)
    if window:
        user32.SetWindowPos(window, None, 0, 0, 1000, 700, 0x0004)
        user32.SetForegroundWindow(window)


def addresses():
    pages = open_pages(stores.PORT)
    return pages if isinstance(pages, str) else [p.get("url", "")[:100] for p in pages]


def new_profile():
    profile = Path(tempfile.gettempdir()) / f"gunwale-full-{uuid.uuid4().hex}"
    (profile / "config").mkdir(parents=True)
    settings = {"version": 2, "onboardingCompleted": True, "language": "en", "updates": {"autoCheck": False},
                "adblock": {"enabled": False}}
    (profile / "config" / "config.json").write_text(json.dumps(settings))
    return profile


def start(program, profile, *address):
    env = os.environ | {"MB_PROFILE_DIR": str(profile), "MB_DEBUG_PORT": str(stores.PORT)}
    browser = subprocess.Popen([program, *address], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    place(browser)
    return browser


def from_settings(button):
    """The button of a store in Settings, clicked."""
    top = until(lambda: page("gunwale.chrome"), 60)
    top.run("window.MB.send({cmd: 'openPage', page: 'settings', section: 'extensions'})")
    settings = until(lambda: page("gunwale.settings"), 60)
    time.sleep(3)
    menus.picture(f"settings-before-{button}")
    return until(lambda: click(settings, f"document.getElementById('{button}')"), 30)


def whole(program, name, button, store, detail, ident):
    profile = new_profile()
    browser = start(program, profile)
    try:
        pressed = from_settings(button)
        say(f"{name}: button of Settings: {pressed!r}")
        opened = until(lambda: next((a for a in addresses() if a.startswith(store)), None), 40)
        if not check(f"{name}: the button of Settings opens the store", opened, addresses()):
            return
        time.sleep(10)
        menus.picture(f"{button}-opened")
        # The page of the extension, asked for as the address bar asks.
        page("gunwale.chrome").run(f"window.MB.send({{cmd: 'navigate', input: '{detail}'}})")
        shown = until(lambda: page("gunwale.chrome").run("!document.getElementById('add-extension').hidden"), 60)
        time.sleep(8)
        menus.picture(f"{button}-extension-page")
        if not check(f"{name}: the address bar offers Add to Gunwale", shown, addresses()):
            return
        click(page("gunwale.chrome"), "document.getElementById('add-extension')")

        def answer():
            state = json.loads(overlay(STATE) or "{}")
            return state if state.get("failed") or any(b.startswith("Add") for b in state.get("buttons", [])) else None

        state = until(answer, 600)
        time.sleep(1)
        menus.picture(f"{button}-question")
        if not check(f"{name}: the question comes", state and not state.get("failed"), state or overlay(STATE)):
            return
        say(f"{name}: the question: {state['title']!r} {state['buttons']}")
        click(page("gunwale.overlay"), BUTTON.format(words="Add"))
        listed = until(lambda: ident in (profile / "config" / "extensions.json").read_text(encoding="utf-8"), 40)
        if not check(f"{name}: added to the list", listed):
            return
        time.sleep(3)
        menus.picture(f"{button}-added")
    finally:
        close(browser)
    stores.run_and_remove(program, name, ident, profile)


def offline(program):
    """A store that can't be reached: the tab has to say so."""
    hosts = Path(os.environ["SystemRoot"]) / "System32" / "drivers" / "etc" / "hosts"
    before = hosts.read_text()
    hosts.write_text(before + "\n127.0.0.1 chromewebstore.google.com\n")
    subprocess.run(["ipconfig", "/flushdns"], capture_output=True)
    browser = start(program, new_profile())
    try:
        say(f"offline: button of Settings: {from_settings('chrome-store')!r}")
        time.sleep(8)
        menus.picture("chrome-store-unreachable")
        say(f"offline: pages {addresses()}")
        check("offline: the tab says what happened", page("gunwale.error"), addresses())
    finally:
        close(browser)
        hosts.write_text(before)
        subprocess.run(["ipconfig", "/flushdns"], capture_output=True)


def main(program):
    offline(program)
    whole(program, "Keeper (Chrome)", "chrome-store", "https://chromewebstore.google.com/",
          stores.CHROME + stores.KEEPER, stores.KEEPER)
    whole(program, "Keeper (Edge)", "edge-store", "https://microsoftedge.microsoft.com/addons/",
          stores.EDGE + stores.KEEPER_EDGE, stores.KEEPER_EDGE)
    say(f"{len(stores.failures)} failed")
    sys.exit(1 if stores.failures else 0)


main(str(Path(sys.argv[1]).resolve()))
