"""What WebView2 gives an extension of the parts that the browser doesn't show: badges, commands, the side
panel and a New Tab page of its own. Run in the real program on Windows, with an extension written here.

    python benchmarks/extensions_engine.py target/debug/gunwale.exe

First it states what the engine does by itself, with a copy of the extension that doesn't run our own
script (`compat.js`). Then the same extension as the browser keeps it, with our script, to check what the
browser does for it: the number on the button, the keys, the side panel and the New Tab page. Last, what an
open side panel costs in memory.
"""

import base64
import ctypes
import http.server
import json
import os
import re
import subprocess
import sys
import tempfile
import threading
import time
from ctypes import wintypes
from pathlib import Path

import devtools
import leftovers
from leftovers import WINDOWS, windows

if WINDOWS:
    from first_paint import Screen
    from taskbar_icon import png

PORT = 9334
# A public key made for this check: the id of the extension comes from it.
KEY = ("MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAwC5sE27rIKIEbx6TJlSF/9IJdZ51PAoUBvfvdBGin8okL123diXKaqWydwMlhDOMerB0ipLu5oucToHo"
       "0lqeM1dE88oL/JsC6c66mi03inoOZRxrMZfLHW1xoBXyd1FH4Ib6FTiLoHt2ijnlY+sHIJt1EL08o90plWOekW+5XqLareC/9JMvLdGE3cOmJVaRsQrOP7pCKUy"
       "YhHwCnY3i2baQ0Ac7fq++7FYnMyNBSpU0Kjnj6MGCIJ1iOqxiCJ/AEiFVpYVLLVbrM94/6xNoHWFY/vzzArtX8Xj8AURVff/r1JVpmpQQKSqb6P2foNePWVXG7"
       "8A4PnsOpEOg1Vh9+wIDAQAB")
ID = "ngmiibfnbkpoegjjaghhfkkhnfajbdpb"
MARK = "0123456789abcdef0123456789abcdef"

MANIFEST = {
    "manifest_version": 3, "name": "Probe", "version": "1.0", "key": KEY,
    "permissions": ["sidePanel", "storage", "tabs"],
    "background": {"service_worker": "worker.js"},
    "action": {"default_popup": "popup.html"},
    "side_panel": {"default_path": "side.html"},
    "chrome_url_overrides": {"newtab": "newtab.html"},
    "commands": {"_execute_action": {"suggested_key": {"default": "Ctrl+Shift+Y"}},
                 "say": {"suggested_key": {"default": "Alt+Shift+K"}, "description": "say"}},
}

WORKER = """self.fired = []; self.seen = [];
if (chrome.commands) chrome.commands.onCommand.addListener(function (name) { self.fired.push(name); });
chrome.windows.onFocusChanged.addListener(function (id) { self.seen.push("window " + id); });
chrome.tabs.onActivated.addListener(function (at) { self.seen.push("tab " + at.tabId); });
"""

# Each line on its own: one that fails says why, and the others still answer.
QUESTIONS = """(async function () {
  var out = {};
  async function ask(name, work) {
    try { out[name] = await Promise.race([work(), new Promise(function (r) { setTimeout(r, 5000, "no answer in 5 s"); })]); }
    catch (e) { out[name] = "error: " + (e && e.message || e); }
  }
  async function front() { return (await chrome.tabs.query({ active: true, lastFocusedWindow: true }))[0]; }
  await ask("engine", async function () { return navigator.userAgent; });
  await ask("parts", async function () { return Object.keys(chrome).sort(); });
  await ask("action", async function () { return chrome.action && Object.keys(chrome.action).sort(); });
  await ask("commands", async function () { return chrome.commands && Object.keys(chrome.commands).sort(); });
  await ask("sidePanel", async function () { return chrome.sidePanel && Object.keys(chrome.sidePanel).sort(); });
  await ask("badge", async function () {
    await chrome.action.setBadgeText({ text: "7" });
    await chrome.action.setBadgeBackgroundColor({ color: "#ff0000" });
    return [await chrome.action.getBadgeText({}), await chrome.action.getBadgeBackgroundColor({})];
  });
  await ask("badge of one tab", async function () {
    var tab = await front();
    await chrome.action.setBadgeText({ text: "9", tabId: tab.id });
    return { tab: tab.id, window: tab.windowId, url: tab.url, text: await chrome.action.getBadgeText({ tabId: tab.id }) };
  });
  await ask("commands of the manifest", async function () { return await chrome.commands.getAll(); });
  await ask("a command can be told", async function () {
    chrome.commands.onCommand.dispatch("told");
    await new Promise(function (r) { setTimeout(r, 200); });
    return self.fired.indexOf("told") >= 0;
  });
  await ask("side panel options", async function () {
    await chrome.sidePanel.setOptions({ path: "side.html", enabled: true });
    return await chrome.sidePanel.getOptions({});
  });
  await ask("side panel on the button", async function () {
    await chrome.sidePanel.setPanelBehavior({ openPanelOnActionClick: true });
    return await chrome.sidePanel.getPanelBehavior();
  });
  return out;
})()"""

OPEN_PANEL = """(async function () {
  try {
    var tab = (await chrome.tabs.query({ active: true, lastFocusedWindow: true }))[0];
    var done = chrome.sidePanel.open({ tabId: tab.id }).then(function () { return "open() answered"; });
    return await Promise.race([done, new Promise(function (r) { setTimeout(r, 5000, "no answer in 5 s"); })]);
  } catch (e) { return "error: " + (e && e.message || e); }
})()"""

TABS = """chrome.tabs.query({}).then(function (tabs) {
  return { tabs: tabs.map(function (t) { return [t.id, t.windowId, t.active, t.url]; }), seen: self.seen };
})"""

failures = []


def found(what, value):
    print(f"extensions engine: {what} = {json.dumps(value)}")


def check(what, right, seen=""):
    print(f"extensions engine: {'ok' if right else 'FAILED'} - {what}{'' if right else f' ({seen})'}")
    if not right:
        failures.append(what)
    return right


def until(right, seconds=30):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        answer = right()
        if answer:
            return answer
        time.sleep(0.3)
    return None


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = f"<!DOCTYPE html><title>{self.path[1:]}</title><p style='font:40px sans-serif'>{self.path[1:]}".encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


COMMANDS = [{"name": "say", "description": "say", "keys": "Alt+Shift+K"},
            {"name": "_execute_action", "description": "", "keys": "Ctrl+Shift+Y"}]


def profile(folder, ours=False):
    """A profile with the extension in it: as it is written, or `ours`, as the browser keeps it."""
    (folder / "config").mkdir()
    settings = {"version": 2, "onboardingCompleted": True, "language": "en", "updates": {"autoCheck": False}}
    (folder / "config" / "config.json").write_text(json.dumps(settings))
    version = {"mark": MARK, "version": "1.0", "name": "Probe", "popup": "popup.html", "bytes": 1}
    listed = {"id": ID, "source": "own", "enabled": True, "pinned": True, "now": version}
    manifest = MANIFEST
    if ours:
        version |= {"newTab": "newtab.html", "side": True, "commands": COMMANDS}
        listed |= {"newTab": True, "side": True}
        manifest = MANIFEST | {"background": {"service_worker": f"{MARK}-worker.js"}}
    (folder / "config" / "extensions.json").write_text(json.dumps({"list": [listed]}))
    files = folder / "data" / "extensions" / MARK
    files.mkdir(parents=True)
    (files / "manifest.json").write_text(json.dumps(manifest))
    if ours:
        # As the browser writes them when an extension is added, byte for byte.
        script = (Path(__file__).parent.parent / "src" / "extensions" / "compat.js").read_bytes()
        (files / f"{MARK}.js").write_bytes(script.replace(b"{mark}", MARK.encode()))
        (files / f"{MARK}.html").write_text(f'<!DOCTYPE html><script src="/{MARK}.js"></script>')
        (files / f"{MARK}-worker.js").write_text(f'importScripts("/{MARK}.js", "/worker.js");\n')
    (files / "worker.js").write_text(WORKER)
    for name in ("popup", "side", "newtab"):
        (files / f"{name}.html").write_text(f"<!DOCTYPE html><title>{name}</title><body style='width:200px'>{name}")


def addresses():
    pages = devtools.open_pages(PORT)
    return pages if isinstance(pages, str) else [f"{p.get('type')} {p.get('url')}" for p in pages]


def keys(*codes):
    for code in codes:
        leftovers.user32.keybd_event(code, 0, 0, 0)
    for code in reversed(codes):
        leftovers.user32.keybd_event(code, 0, 2, 0)
    time.sleep(2)


def page_of(end):
    """A view of the debugging port whose address ends so."""
    return devtools.target(PORT, lambda p: p.get("type") != "service_worker" and p.get("url", "").endswith(end))


def top_bar():
    return devtools.target(PORT, lambda p: p.get("url", "").startswith("https://gunwale.chrome"))


def picture(window, name):
    """One line with the window as a PNG, to be looked at."""
    box = wintypes.RECT()
    leftovers.user32.GetWindowRect(window, ctypes.byref(box))
    width, height = box.right - box.left, box.bottom - box.top
    seen = Screen(width, height).read((box.left, box.top, box.right, box.bottom))
    print(f"extensions-picture:{name}:{base64.b64encode(png(width, height, seen)).decode()}", flush=True)


POPUP = """chrome.windows.create({ url: chrome.runtime.getURL("popup.html?alone"), type: "popup", width: 380, height: 630 })
  .then(function (made) { self.made = made; return [made.type, !!made.id]; }, function (e) { return "error: " + e.message; })"""


# As Bitwarden does at its start, with all that could move the page.
MOVED = """chrome.windows.update(self.made.id, { width: 500, height: 300 })
  .then(function () { return chrome.windows.update(self.made.id, { left: 40, top: 50 }); })
  .then(function () { return chrome.windows.update(self.made.id, { state: "fullscreen" }); })
  .then(function () { return "done"; }, function (e) { return "error: " + e.message; })"""


def pages_in(window):
    """Where each view is, and where the engine has its page. They are the same, or the page is out of sight."""
    found = {"WRY_WEBVIEW": [], "Chrome_WidgetWin_1": []}

    @ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, wintypes.LPARAM)
    def look(child, _):
        name, box = ctypes.create_unicode_buffer(64), wintypes.RECT()
        leftovers.user32.GetClassNameW(child, name, 64)
        leftovers.user32.GetWindowRect(child, ctypes.byref(box))
        if name.value in found:
            found[name.value].append((box.left, box.top, box.right, box.bottom))
        return True

    leftovers.user32.EnumChildWindows(window, look, 0)
    return [sorted(boxes) for boxes in found.values()]


def small_window(browser, worker):
    """Bitwarden asks for a passkey in a window of its own, and closes it. In 1.0-b9 it was a tab, and
    `windows.remove` ended the browser."""
    before = windows(browser.pid, 300)
    for how in ("chrome.windows.remove(self.made.id)", "chrome.tabs.remove(self.made.tabs[0].id)"):
        answer = worker.run(POPUP, awaitPromise=True)
        check("a popup of the extension is made", answer == ["popup", True], answer)
        new = until(lambda: [w for w in windows(browser.pid, 300) if w not in before], 10)
        page = until(lambda: page_of("/popup.html?alone"), 10)
        if not check("it is a window of its own", new and page, addresses()):
            return
        inside = devtools.Page(page["webSocketDebuggerUrl"])
        wide = until(lambda: inside.run("innerWidth") == 380, 10)
        check("as wide as it was asked for", wide, inside.run("[innerWidth, innerHeight]"))
        if leftovers.user32.GetForegroundWindow() == new[0]:
            typing = until(lambda: inside.run("document.hasFocus()"), 5)
            check("what is typed goes to its page, not to the bar", typing, inside.run("document.hasFocus()"))
        check("it can ask for another size", (moved := worker.run(MOVED, awaitPromise=True)) == "done", moved)
        time.sleep(0.5)
        views, pages = pages_in(new[0])
        check("and its page stays where it is seen", len(views) == 2 and views == pages, (views, pages))
        picture(new[0], "popup")
        worker.run(how, awaitPromise=True)
        closed = until(lambda: windows(browser.pid, 300) == before and not page_of("/popup.html?alone"), 10)
        check(f"{how} closes it and nothing else", closed and browser.poll() is None, addresses())


def ours(program, at):
    """What the browser does for an extension where the engine does nothing."""
    folder = Path(tempfile.mkdtemp(prefix="gunwale-extensions-"))
    profile(folder, ours=True)
    env = os.environ | {"MB_PROFILE_DIR": str(folder), "MB_DEBUG_PORT": str(PORT)}
    quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
    browser = subprocess.Popen([program, at + "first"], env=env, **quiet)
    try:
        worker = until(lambda: devtools.target(
            PORT, lambda p: p.get("type") == "service_worker" and ID in p.get("url", "")), 90)
        if not check("the engine runs our copy", worker, addresses()):
            return
        time.sleep(5)
        worker = devtools.Page(worker["webSocketDebuggerUrl"])
        window = windows(browser.pid)[0]
        leftovers.user32.SetForegroundWindow(window)
        bar = devtools.Page(top_bar()["webSocketDebuggerUrl"])

        small_window(browser, worker)
        leftovers.user32.SetForegroundWindow(window)
        worker.run('chrome.action.setBadgeText({ text: "7" })', awaitPromise=True)
        badge = "(document.querySelector('.extension-btn .badge') || {}).textContent || ''"
        check("the number is on the button", until(lambda: bar.run(badge) == "7", 20), bar.run(badge))

        keys(0x12, 0x10, ord("K"))  # Alt+Shift+K
        fired = until(lambda: "say" in (worker.run("self.fired") or []), 10)
        check("the keys of a command reach the extension", fired, worker.run("self.fired"))

        keys(0x11, 0x10, ord("Y"))  # Ctrl+Shift+Y
        popup = until(lambda: page_of("/popup.html"), 15)
        if check("the keys of the button open its panel", popup, addresses()):
            popup = devtools.Page(popup["webSocketDebuggerUrl"])
            time.sleep(1)
            opened = popup.run('chrome.sidePanel.open({ windowId: 1 }).then(function () { return "ok"; }, '
                               'function (e) { return "error: " + e.message; })', awaitPromise=True, userGesture=True)
            found("sidePanel.open in the panel of the button", opened)
        side = until(lambda: page_of("/side.html"), 20)
        if check("the side panel opens", side, addresses()):
            side = devtools.Page(side["webSocketDebuggerUrl"])
            head = "[document.getElementById('side-panel').hidden, document.getElementById('side-name').textContent]"
            check("the top bar draws its head", until(lambda: bar.run(head) == [False, "Probe"], 10), bar.run(head))
            keys(0x1B)
            front = ('chrome.tabs.query({ active: true, currentWindow: true })'
                     '.then(function (t) { return t[0] && t[0].title; })')

            def names(title):
                return until(lambda: side.run(front, awaitPromise=True) == title, 10)

            check("it knows the page in front", names("first"), side.run(front, awaitPromise=True))
            subprocess.Popen([program, at + "second"], env=env, **quiet).wait(20)
            time.sleep(3)
            check("it follows to another tab", names("second"), side.run(front, awaitPromise=True))
            keys(0x11, ord("1"))
            check("and back", names("first"), side.run(front, awaitPromise=True))
            found("size of the side panel and of the page", [side.run("[innerWidth, innerHeight]"), worker.run(
                "chrome.tabs.query({}).then(function (t) { return t.map(function (x) { return [x.title, x.width, x.height]; }); })",
                awaitPromise=True)])
            picture(window, "side")
            bar.run("document.getElementById('side-close').click()")
            check("its close button closes it", until(lambda: not page_of("/side.html"), 10), addresses())

        keys(0x11, ord("T"))  # Ctrl+T
        new = until(lambda: page_of("/newtab.html"), 20)
        check("a new tab shows the page of the extension", new, addresses())
        written = "document.getElementById('address').value"
        check("and the address bar is empty", bar.run(written) == "", bar.run(written))
        picture(window, "newtab")
    finally:
        for window in windows(browser.pid):
            leftovers.close(window)
        try:
            browser.wait(30)
        except subprocess.TimeoutExpired:
            browser.kill()


# The processes of the browser of one profile, as `idle.ps1` finds them, with the two numbers of each.
TREE = """$all = @(Get-CimInstance Win32_Process | Where-Object { 'conhost.exe', 'powershell.exe', 'pwsh.exe' -notcontains $_.Name })
$ids = @(ROOT) + @($all | Where-Object { $_.CommandLine -like '*MARK*' } | ForEach-Object { $_.ProcessId })
do { $more = @($all | Where-Object { $ids -contains $_.ParentProcessId -and $ids -notcontains $_.ProcessId })
     $ids += @($more | ForEach-Object { $_.ProcessId }) } while ($more.Count -gt 0)
$sets = @{}; Get-CimInstance Win32_PerfFormattedData_PerfProc_Process | ForEach-Object { $sets[[int]$_.IDProcess] = $_ }
ConvertTo-Json -Compress @($all | Where-Object { $ids -contains $_.ProcessId } | ForEach-Object {
  [pscustomobject]@{ id = $_.ProcessId; line = "$($_.CommandLine)"; ram = $sets[[int]$_.ProcessId].WorkingSetPrivate; bytes = $sets[[int]$_.ProcessId].PrivateBytes } })"""


def memory(root, mark):
    """RAM that is shared with nobody and private bytes, in MB, of every process by its kind."""
    script = TREE.replace("ROOT", str(root)).replace("MARK", mark)
    encoded = base64.b64encode(("$ProgressPreference = 'SilentlyContinue'\n" + script).encode("utf-16-le")).decode()
    run = subprocess.run(["powershell", "-NoProfile", "-EncodedCommand", encoded], capture_output=True, text=True, timeout=60)
    kinds = {}
    for process in json.loads(run.stdout):
        kind = re.search(r"--utility-sub-type=([\w.]+)", process["line"]) or re.search(r"--type=([\w-]+)", process["line"])
        kind = "own" if process["id"] == root else kind.group(1) if kind else "browser"
        kind += " (extension)" if "--extension-process" in process["line"] else ""
        had = kinds.get(kind, (0, 0, 0))
        kinds[kind] = (had[0] + (process["ram"] or 0) / 2**20, had[1] + (process["bytes"] or 0) / 2**20, had[2] + 1)
    return kinds


def cost(program, at):
    """What an open side panel takes: the whole browser with it closed and open, in turn. Nothing is attached
    to the panel or to the background part, which would keep them alive. The panel is all but empty, so
    this is the price of having one: what its page holds comes on top."""
    folder = Path(tempfile.mkdtemp(prefix="gunwale-side-cost-"))
    profile(folder, ours=True)
    env = os.environ | {"MB_PROFILE_DIR": str(folder), "MB_DEBUG_PORT": str(PORT)}
    quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
    browser = subprocess.Popen([program, at + "first"], env=env, **quiet)
    try:
        if not check("cost: the window opens", until(lambda: windows(browser.pid) and top_bar(), 90)):
            return
        time.sleep(40)
        window = windows(browser.pid)[0]
        bar = devtools.Page(top_bar()["webSocketDebuggerUrl"])
        rounds = []
        for number in range(1, 6):
            time.sleep(8)
            closed = memory(browser.pid, folder.name)
            leftovers.user32.SetForegroundWindow(window)
            keys(0x11, 0x10, ord("Y"))  # Ctrl+Shift+Y
            popup = until(lambda: page_of("/popup.html"), 15)
            if not check(f"cost: the panel of the button opens, round {number}", popup, addresses()):
                return
            devtools.Page(popup["webSocketDebuggerUrl"]).run(
                'chrome.sidePanel.open({ windowId: 1 })', awaitPromise=True, userGesture=True)
            if not check(f"cost: the side panel opens, round {number}", until(lambda: page_of("/side.html"), 20), addresses()):
                return
            time.sleep(8)
            opened = memory(browser.pid, folder.name)
            bar.run("document.getElementById('side-close').click()")
            until(lambda: not page_of("/side.html"), 10)
            total = lambda kinds, at_: sum(value[at_] for value in kinds.values())
            rounds.append((total(opened, 0) - total(closed, 0), total(opened, 1) - total(closed, 1)))
            for state, kinds in (("closed", closed), ("open", opened)):
                found(f"cost, round {number}, {state}: kind -> [RAM MB, private bytes MB, processes]",
                      {kind: [round(v[0], 1), round(v[1], 1), v[2]] for kind, v in sorted(kinds.items())})
                found(f"cost, round {number}, {state}: total [RAM MB, private bytes MB]",
                      [round(total(kinds, 0), 1), round(total(kinds, 1), 1)])
            found(f"cost, round {number}: open minus closed [RAM MB, private bytes MB]", [round(v, 1) for v in rounds[-1]])
        median = lambda values: round(sorted(values)[len(values) // 2], 1)
        found("cost of an open side panel, median of 5 [RAM MB, private bytes MB]",
              [median([r[0] for r in rounds]), median([r[1] for r in rounds])])
    finally:
        for window in windows(browser.pid):
            leftovers.close(window)
        try:
            browser.wait(30)
        except subprocess.TimeoutExpired:
            browser.kill()


def main():
    if not WINDOWS:
        print("extensions engine: only Windows has extensions")
        return
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    at = f"http://127.0.0.1:{server.server_port}/"
    folder = Path(tempfile.mkdtemp(prefix="gunwale-extensions-"))
    profile(folder)
    program = str(Path(sys.argv[1]).resolve())
    env = os.environ | {"MB_PROFILE_DIR": str(folder), "MB_DEBUG_PORT": str(PORT)}
    quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
    browser = subprocess.Popen([program, at + "first"], env=env, **quiet)
    try:
        check("the window opens", until(lambda: windows(browser.pid), 60))
        worker = until(lambda: devtools.target(
            PORT, lambda p: p.get("type") == "service_worker" and ID in p.get("url", "")), 90)
        if not check("the engine runs the extension", worker, addresses()):
            found("extensions.json", (folder / "config" / "extensions.json").read_text())
            return
        time.sleep(5)
        page = devtools.Page(worker["webSocketDebuggerUrl"])
        for what, value in (page.run(QUESTIONS, awaitPromise=True) or {}).items():
            found(what, value)

        window = windows(browser.pid)[0]
        leftovers.user32.SetForegroundWindow(window)
        keys(0x12, 0x10, ord("K"))  # Alt+Shift+K
        found("the engine runs Alt+Shift+K by itself", page.run("self.fired"))
        keys(0x11, 0x10, ord("Y"))  # Ctrl+Shift+Y
        found("pages after Ctrl+Shift+Y", addresses())
        keys(0x1B)

        found("chrome.sidePanel.open", page.run(OPEN_PANEL, awaitPromise=True, userGesture=True))
        time.sleep(3)
        found("pages after opening the side panel", addresses())

        subprocess.Popen([program, at + "second"], env=env, **quiet).wait(20)
        time.sleep(6)
        found("two tabs, the second in front", page.run(TABS, awaitPromise=True))
        page.run("self.seen = []")
        keys(0x11, ord("1"))
        time.sleep(2)
        found("back on the first tab", page.run(TABS, awaitPromise=True))
    finally:
        for window in windows(browser.pid):
            leftovers.close(window)
        try:
            browser.wait(30)
        except subprocess.TimeoutExpired:
            browser.kill()
    time.sleep(5)
    ours(program, at)
    time.sleep(5)
    cost(program, at)


main()
sys.exit(1 if failures else 0)
