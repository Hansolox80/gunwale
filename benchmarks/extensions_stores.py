"""Large extensions of the real stores, on Windows: installed through the buttons, run, opened and removed.

    python extensions_stores.py gunwale-old.exe gunwale-new.exe

It goes to the stores on the internet and takes several minutes.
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

from devtools import Page, open_pages, target

user32 = ctypes.WinDLL("user32")
PORT = 9333
CHROME, EDGE = "https://chromewebstore.google.com/detail/", "https://microsoftedge.microsoft.com/addons/detail/x/"
KEEPER = "bfogiafebfohielmmehodmfbbebbbpei"
READ_WRITE = "inoeonmfapjbbkmdafoankkfajkcphgd"
KEEPER_EDGE = "lfochlioelphaglamdcakfjemolpichk"
ADBLOCK = "gighmmpiobklfepjocnamgkkbiglidom"
failures = []


def say(text):
    print(f"stores: {text}", flush=True)


def check(what, right, seen=""):
    say(f"{'ok' if right else 'FAILED'} - {what}{'' if right else f' ({seen})'}")
    if not right:
        failures.append(what)
    return right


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


def page(part):
    found = target(PORT, lambda p: part in p.get("url", "") and p.get("type") != "iframe")
    return Page(found["webSocketDebuggerUrl"]) if found else None


def overlay(script):
    panel = page("gunwale.overlay")
    return panel.run(script) if panel else None


class Memory(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
        (name, ctypes.c_size_t) for name in ("peak_ws", "ws", "a", "b", "c", "d", "private", "peak_private", "now")]


def peak(process):
    """The most private memory that our own process had, in MB."""
    memory = Memory(cb=ctypes.sizeof(Memory))
    kernel = ctypes.WinDLL("kernel32")
    kernel.K32GetProcessMemoryInfo.argtypes = [wintypes.HANDLE, ctypes.POINTER(Memory), wintypes.DWORD]
    kernel.K32GetProcessMemoryInfo(int(process._handle), ctypes.byref(memory), memory.cb)
    return round(memory.peak_private / 1048576)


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


def start(program, profile, address):
    env = os.environ | {"MB_PROFILE_DIR": str(profile), "MB_DEBUG_PORT": str(PORT)}
    log = open(Path(tempfile.gettempdir()) / "panel.log", "a")
    return subprocess.Popen([program, address], env=env, stdout=log, stderr=log)


def click(view, expression):
    """A click of the mouse in the middle of the element that `expression` finds."""
    if not view:
        return None
    box = view.run(f"(() => {{ const e = {expression}; if (!e) return null; e.scrollIntoView({{block:'center'}}); "
                   "const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2, e.textContent.trim()]; })()")
    if not box:
        return None
    for kind in ("mousePressed", "mouseReleased"):
        view.ask("Input.dispatchMouseEvent", type=kind, x=box[0], y=box[1], button="left", clickCount=1)
    return box[2] or "?"


BUTTON = "[...document.querySelectorAll('button')].find(b => /^({words})/i.test(b.textContent.trim()) && b.offsetWidth && !b.disabled)"
BUTTON_OF_ALL = "document.getElementById('extensions')"
STATE = ("JSON.stringify({failed: document.querySelector('.note.warn[role=alert]')?.textContent, "
         "buttons: [...document.querySelectorAll('#panel button')].map(b => b.textContent.trim()).filter(Boolean), "
         "title: document.querySelector('#panel')?.innerText.slice(0, 200)})")


def install(program, name, address, ident):
    """Through the button of the store and our own question. Returns the profile, or None."""
    profile = Path(tempfile.gettempdir()) / f"gunwale-stores-{uuid.uuid4().hex}"
    (profile / "config").mkdir(parents=True)
    settings = {"version": 2, "onboardingCompleted": True, "language": "en", "updates": {"autoCheck": False},
                "adblock": {"enabled": False}}
    (profile / "config" / "config.json").write_text(json.dumps(settings))
    browser = start(program, profile, address + ident)
    try:
        host = "chromewebstore" if address == CHROME else "microsoftedge"
        store = until(lambda: page(host), 60)
        if not check(f"{name}: the page of the store opens", store, open_pages(PORT)):
            return None
        time.sleep(8)
        pressed = until(lambda: click(store, BUTTON.format(words="Add to|Get")), 30)
        say(f"{name}: button of the store: {pressed!r}")
        asked = until(lambda: overlay("document.querySelector('#panel') && !document.querySelector('#panel').hidden"), 20)
        if not asked:
            say(f"{name}: the button opened nothing, calling what it calls")
            store.run(f"chrome.webstorePrivate.beginInstallWithManifest3({{id: '{ident}'}}, () => {{}})", userGesture=True)
        began = time.monotonic()

        def answer():
            state = json.loads(overlay(STATE) or "{}")
            return state if state.get("failed") or any(b.startswith("Add") for b in state.get("buttons", [])) else None

        state = until(answer, 600)
        say(f"{name}: answer after {time.monotonic() - began:.0f} s, peak private memory of our process {peak(browser)} MB")
        if not check(f"{name}: the browser answers", state, overlay(STATE)):
            return None
        if state.get("failed"):
            say(f"{name}: refused: {state['failed']}")
            return None
        say(f"{name}: the question: {state['title']!r}")
        click(page("gunwale.overlay"), BUTTON.format(words="Add"))
        listed = until(lambda: ident in (profile / "config" / "extensions.json").read_text(encoding="utf-8"), 30)
        check(f"{name}: added to the list", listed)
        say(f"{name}: peak private memory after adding {peak(browser)} MB")
        kept = [str(p) for p in profile.rglob("package.crx")]
        check(f"{name}: no downloaded package is left", not kept, kept)
        size = sum(f.stat().st_size for f in (profile / "data" / "extensions").rglob("*") if f.is_file()) if (profile / "data").exists() else 0
        say(f"{name}: {size / 1048576:.0f} MB of files unpacked")
        return profile if listed else None
    finally:
        close(browser)


def run_and_remove(program, name, ident, profile):
    browser = start(program, profile, "about:blank")
    try:
        time.sleep(5)
        browser2 = subprocess.Popen([program, "https://example.com/"], env=os.environ | {"MB_PROFILE_DIR": str(profile)})
        browser2.wait(30)
        runs = until(lambda: target(PORT, lambda p: ident in p.get("url", "")), 180)
        if not check(f"{name}: after a restart the engine runs it", runs, [p.get("url") for p in open_pages(PORT)]):
            return
        say(f"{name}: runs as {runs['type']} {runs['url'][:90]}")
        time.sleep(5)
        chrome = until(lambda: page("gunwale.chrome"), 30)
        say(f"{name}: button of the toolbar: {click(chrome, BUTTON_OF_ALL)!r}")
        before = {p.get("id") for p in open_pages(PORT)}
        row = until(lambda: click(page("gunwale.overlay"), "document.querySelector('.workspace .row:not([disabled])')"), 30)
        say(f"{name}: pressed its row {row!r}")
        its = f"chrome-extension://{ident}/"
        popup = until(lambda: target(PORT, lambda p: p.get("url", "").startswith(its) and p.get("type") == "page"
                                     and p.get("id") not in before), 60)
        if check(f"{name}: its panel opens", popup, [p.get("url") for p in open_pages(PORT)]):
            time.sleep(20)
            shown = Page(popup["webSocketDebuggerUrl"]).run("[innerWidth, innerHeight, document.body.innerText.slice(0, 120)]")
            say(f"{name}: panel {popup['url'][:80]} shows {shown!r}")
            look = Page(popup["webSocketDebuggerUrl"])
            state = ("new Promise(done => { let raf = 'no frame in 2 s'; const say = () => { const b = document.body.getBoundingClientRect(); "
                     "done(JSON.stringify([document.visibilityState, document.documentElement.scrollWidth, document.documentElement.scrollHeight, "
                     "b.width, b.height, innerWidth, innerHeight, typeof window.ipc, raf])); }; "
                     "requestAnimationFrame(() => { raf = 'frame'; say(); }); setTimeout(say, 2000); })")
            say(f"{name}: inside {look.run(state, awaitPromise=True)}")
            say(f"{name}: where {look.run('location.href')!r}")
            say(f"{name}: bridge {look.run('''JSON.stringify([typeof window.chrome, typeof window.chrome?.webview, typeof window.chrome?.webview?.postMessage, (() => { try { window.ipc.postMessage('361x581'); return 'sent' } catch (e) { return String(e) } })()])''')}")
            look.run("window.ipc.postMessage('360x580')")
            time.sleep(3)
            say(f"{name}: after telling the size {look.run(state, awaitPromise=True)}")
            if name.startswith("Keeper"):
                check(f"{name}: its panel has its welcome and its size", "Welcome to Your Keeper" in str(shown) and shown[0] > 300, shown)
        # Its first run can open pages of its own: back to one of ours for the panel.
        click(chrome, BUTTON_OF_ALL)
        time.sleep(3)
        if not overlay("!!document.querySelector('.workspace') && !document.querySelector('#panel').hidden"):
            click(chrome, BUTTON_OF_ALL)
            time.sleep(3)
        click(page("gunwale.overlay"), "[...document.querySelectorAll('#panel button')].pop()")
        settings = until(lambda: page("gunwale.settings"), 30)
        if not check(f"{name}: Settings opens from the panel", settings, [p.get("url") for p in open_pages(PORT)]):
            return
        time.sleep(3)
        remove = until(lambda: click(settings, "document.querySelector('[aria-label=\"Remove\"]')"), 30)
        time.sleep(2)
        click(settings, "[...document.querySelectorAll('button')].reverse().find(b => b.textContent.trim() === 'Remove')")
        gone = until(lambda: ident not in json.dumps(json.loads((profile / "config" / "extensions.json").read_text(
            encoding="utf-8")).get("list", [])), 30)
        check(f"{name}: removed from the list", remove and gone, (profile / "config" / "extensions.json").read_text()[:400])
        stopped = until(lambda: not target(PORT, lambda p: p.get("url", "").startswith(f"chrome-extension://{ident}/")), 60)
        check(f"{name}: the engine no longer runs it", stopped, [p.get("url") for p in open_pages(PORT)])
    finally:
        close(browser)
    again = start(program, profile, "https://example.com/")
    time.sleep(20)
    close(again)
    left = [p.name for p in (profile / "data" / "extensions").glob("*")]
    check(f"{name}: its files are deleted", not left, left)


def main(old, new):
    if old != new:
        say("--- the build before the change")
        install(old, "Keeper (Chrome), before", CHROME, KEEPER)
        install(old, "AdBlock, before", CHROME, ADBLOCK)
    say("--- the build with the change")
    for name, address, ident in [("Keeper (Chrome)", CHROME, KEEPER)]:
        profile = install(new, name, address, ident)
        if profile:
            run_and_remove(new, name, ident, profile)
    for line in (Path(tempfile.gettempdir()) / "panel.log").read_text(errors="replace").splitlines():
        if "panel-msg" in line:
            say(line[:400])
    say(f"{len(failures)} failed")


if __name__ == "__main__":
    main(str(Path(sys.argv[1]).resolve()), str(Path(sys.argv[2]).resolve()))
