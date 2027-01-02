"""The buttons of the two stores in Settings, clicked on Windows: each opens its store in a new tab.

    python benchmarks/store_buttons.py target/debug/gunwale.exe

It goes to the stores on the internet. The click is an input event of the engine, and the debugging port says
which pages there are afterwards. `tests/store_buttons.rs` holds the command behind each button.
"""

import json
import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import devtools
import leftovers
from leftovers import WINDOWS, windows

PORT = 9333
STORES = {"chrome-store": "https://chromewebstore.google.com/", "edge-store": "https://microsoftedge.microsoft.com/addons/"}
failures = []


def check(what, right, seen=""):
    print(f"store buttons: {'ok' if right else 'FAILED'} - {what}{'' if right else f' ({seen})'}", flush=True)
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
        time.sleep(0.5)
    return None


def view(part):
    found = devtools.target(PORT, lambda p: part in p.get("url", "") and p.get("type") == "page")
    return devtools.Page(found["webSocketDebuggerUrl"]) if found else None


def addresses():
    pages = devtools.open_pages(PORT)
    return pages if isinstance(pages, str) else [p.get("url", "") for p in pages]


def click(page, element):
    """A click of the left button in the middle of the element of that id, once it is on the screen."""
    box = until(lambda: page.run(
        f"(() => {{ const e = document.getElementById('{element}'); if (!e || !e.offsetWidth) return null; "
        "e.scrollIntoView({block: 'center'}); const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()"))
    if not box:
        return False
    for kind in ("mousePressed", "mouseReleased"):
        page.ask("Input.dispatchMouseEvent", type=kind, x=box[0], y=box[1], button="left", clickCount=1)
    return True


def open_settings():
    """The part of Settings about extensions, asked for as the top bar asks."""
    top = until(lambda: view(".chrome"), 60)
    top.run("window.MB.send({cmd: 'openPage', page: 'settings', section: 'extensions'})")
    return until(lambda: view(".settings"), 60)


def main(program):
    if not WINDOWS:
        print("store buttons: extensions are of Windows only")
        return
    folder = Path(tempfile.mkdtemp(prefix="gunwale-stores-"))
    (folder / "config").mkdir()
    settings = {"version": 2, "onboardingCompleted": True, "language": "en", "updates": {"autoCheck": False}}
    (folder / "config" / "config.json").write_text(json.dumps(settings))
    env = os.environ | {"MB_PROFILE_DIR": str(folder), "MB_DEBUG_PORT": str(PORT)}
    browser = subprocess.Popen([program], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        check("the window opens", until(lambda: windows(browser.pid), 60))
        time.sleep(3)
        for button, store in STORES.items():
            page = open_settings()
            if not check(f"{button}: Settings shows the button", page and click(page, button), addresses()):
                continue
            opened = until(lambda: next((a for a in addresses() if a.startswith(store)), None), 30)
            check(f"{button}: a tab is at {store}", opened, addresses())
            check(f"{button}: Settings is still there", view(".settings"), addresses())
    finally:
        for window in windows(browser.pid):
            leftovers.close(window)
        try:
            browser.wait(30)
        except subprocess.TimeoutExpired:
            browser.kill()


if __name__ == "__main__":
    main(str(Path(sys.argv[1]).resolve()))
    sys.exit(1 if failures else 0)
