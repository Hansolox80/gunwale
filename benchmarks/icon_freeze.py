"""How long the click that gives the shortcuts another icon holds the windows, on Windows.

    python benchmarks/icon_freeze.py <gunwale.exe> <label>

Only for a computer that is thrown away (the CI). Shortcuts that open this program are made on the desktop, in
the Start menu and in the folder of the taskbar's pins, among others that open something else. The style is
chosen in Settings (and in builds that have it, the button that gives it to the shortcuts is pressed). While
that happens a message that asks for nothing goes every 10 ms to the window of the browser, to the taskbar and
to the desktop: how long each takes to answer is how long that window stands still.
"""

import ctypes
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
from ctypes import wintypes
from pathlib import Path

import devtools
from first_paint import user32, window_of
from time_machine import press_ctrl, write

PORT = 9336
user32.FindWindowW.restype = wintypes.HWND
user32.FindWindowW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR]
user32.SendMessageTimeoutW.argtypes = [wintypes.HWND, wintypes.UINT, wintypes.WPARAM, wintypes.LPARAM, wintypes.UINT,
                                       wintypes.UINT, ctypes.POINTER(ctypes.c_size_t)]


def say(text):
    print(f"freeze: {text}", flush=True)


def powershell(script):
    done = subprocess.run(["powershell", "-NoProfile", "-Command", script], capture_output=True, text=True, timeout=120)
    return done.stdout.strip()


class Watch(threading.Thread):
    """The longest that each window took to answer since the last `take`."""

    def __init__(self, windows):
        super().__init__(daemon=True)
        self.windows, self.worst, self.lock = windows, {}, threading.Lock()

    def run(self):
        while True:
            for name, window in self.windows.items():
                result = ctypes.c_size_t()
                began = time.perf_counter()
                # SMTO_BLOCK, and no giving up: the time is what is measured.
                user32.SendMessageTimeoutW(window, 0, 0, 0, 1, 30000, ctypes.byref(result))
                took = (time.perf_counter() - began) * 1000
                with self.lock:
                    self.worst[name] = max(self.worst.get(name, 0), took)
            began = time.perf_counter()
            time.sleep(0.01)
            # A sleep of 10 ms that takes long says that the whole computer has no time.
            drift = (time.perf_counter() - began) * 1000 - 10
            with self.lock:
                self.worst["a sleep of 10 ms, too long by"] = max(self.worst.get("a sleep of 10 ms, too long by", 0), drift)

    def take(self):
        with self.lock:
            worst, self.worst = self.worst, {}
        return ", ".join(f"{name} {took:.0f} ms" for name, took in worst.items())


def shortcuts(program):
    appdata = Path(os.environ["APPDATA"])
    start = appdata / r"Microsoft\Windows\Start Menu\Programs"
    desktop = Path(powershell("[Environment]::GetFolderPath('Desktop')"))
    pins = appdata / r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"
    for folder in (start / "Gunwale", pins):
        folder.mkdir(parents=True, exist_ok=True)
    ours = [start / "Gunwale" / "Gunwale.lnk", desktop / "Gunwale.lnk", pins / "Gunwale.lnk"]
    script = "$s = New-Object -ComObject WScript.Shell\n"
    for link in ours:
        script += f"$l = $s.CreateShortcut('{link}'); $l.TargetPath = '{program}'; $l.Save()\n"
    # Others, as a computer in use has them.
    for number in range(40):
        for folder in (start, desktop):
            script += (f"$l = $s.CreateShortcut('{folder / f'other {number}.lnk'}'); "
                       "$l.TargetPath = \"$env:SystemRoot\\notepad.exe\"; $l.Save()\n")
    powershell(script)
    say(f"shortcuts made, ours: {[link.exists() for link in ours]}")


def cpu_of():
    text = powershell("Get-Process explorer, MsMpEng, SearchIndexer, gunwale, msedgewebview2, ShellExperienceHost, "
                      "StartMenuExperienceHost -ErrorAction SilentlyContinue | Group-Object Name | ForEach-Object "
                      "{ '{0}={1}' -f $_.Name, ($_.Group | Measure-Object CPU -Sum).Sum }")
    return {name: float(value.replace(",", ".")) for name, value in (line.split("=") for line in text.splitlines() if "=" in line)}


def main(program, label):
    if not os.environ.get("CI"):
        sys.exit("only for a computer that is thrown away")
    for name in ("WWAHost.exe", "UserOOBEBroker.exe", "CloudExperienceHostBroker.exe"):
        subprocess.run(["taskkill", "/F", "/IM", name], capture_output=True)
    program = str(Path(program).resolve())
    shortcuts(program)
    profile = Path(tempfile.mkdtemp(prefix="gunwale-freeze-"))
    (profile / "config").mkdir()
    (profile / "config" / "config.json").write_text(json.dumps(
        {"version": 2, "onboardingCompleted": True, "language": "en", "updates": {"autoCheck": False}}))
    log = Path(tempfile.gettempdir()) / f"freeze-{label}.log"
    browser = subprocess.Popen([program], env=os.environ | {"MB_PROFILE_DIR": str(profile), "MB_DEBUG_PORT": str(PORT)},
                               stdout=log.open("w"), stderr=subprocess.STDOUT)
    time.sleep(15)
    window = window_of(browser)
    user32.keybd_event(0x12, 0, 0, 0)
    user32.keybd_event(0x12, 0, 2, 0)
    user32.SetForegroundWindow(window)
    time.sleep(1)
    press_ctrl("l")
    write("gunwale://settings/#appearance")
    time.sleep(6)
    found = devtools.target(PORT, lambda p: "settings" in p.get("url", ""))
    if not found:
        raise SystemExit(f"no Settings page: {devtools.open_pages(PORT)}")
    page = devtools.Page(found["webSocketDebuggerUrl"])
    watch = Watch({"the browser": window, "the taskbar": user32.FindWindowW("Shell_TrayWnd", None),
                   "the desktop": user32.FindWindowW("Progman", None)})
    watch.start()
    time.sleep(10)
    say(f"{label}: at rest for 10 s: {watch.take()}")
    button = page.run("!!document.getElementById('icon-shortcuts')")
    say(f"{label}: the build has a button for the shortcuts: {button}")

    def choose(style):
        page.run(f"document.querySelector('.icon-card[data-icon=\"{style}\"]').click()")

    def press():
        page.run("document.getElementById('icon-shortcuts').click()")

    for turn, style in enumerate(["outline", "poster", "minimal", "classic", "outline"], 1):
        if button:
            choose(style)
            time.sleep(4)
            say(f"{label}: choosing {style}, before the button: {watch.take()}")
        else:
            watch.take()
        before = cpu_of()
        watch.take()
        began = time.perf_counter()
        press() if button else choose(style)
        # The page answers again once the program has done its part.
        page.run("new Promise(done => setTimeout(done, 0))", awaitPromise=True)
        answered = (time.perf_counter() - began) * 1000
        time.sleep(6)
        seen = watch.take()
        after = cpu_of()
        used = {name: round(value - before.get(name, 0), 2) for name, value in after.items()}
        hint = page.run("(document.getElementById('icon-shortcuts-hint')||{}).textContent||''")
        say(f"{label}: turn {turn}, {style}: click answered in {answered:.0f} ms; worst answers: {seen}; "
            f"processor seconds: {used}; Settings says {hint!r}")
    # Several clicks in a row.
    watch.take()
    for style in ["poster", "minimal", "classic", "outline", "poster", "minimal"]:
        press() if button else choose(style)
        time.sleep(0.15)
    time.sleep(10)
    say(f"{label}: six clicks in a row: {watch.take()}")
    appdata = Path(os.environ["APPDATA"])
    ours = [appdata / r"Microsoft\Windows\Start Menu\Programs\Gunwale\Gunwale.lnk",
            Path(powershell("[Environment]::GetFolderPath('Desktop')")) / "Gunwale.lnk",
            appdata / r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\Gunwale.lnk"]
    script = "$s = New-Object -ComObject WScript.Shell\n"
    script += "".join(f"if (Test-Path '{link}') {{ $s.CreateShortcut('{link}').IconLocation }} else {{ 'MISSING' }}\n" for link in ours)
    say(f"{label}: after the six, icons: {powershell(script).split()}")
    subprocess.run(["taskkill", "/T", "/F", "/PID", str(browser.pid)], capture_output=True)
    for line in log.read_text(errors="replace").splitlines():
        if "icon-time" in line:
            say(f"{label}: {line[-200:]}")


main(sys.argv[1], sys.argv[2])
