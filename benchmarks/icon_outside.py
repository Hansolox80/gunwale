"""The icon of a chosen style outside of the browser, on Windows: a copy without shortcuts, and an installed one.

    python benchmarks/icon_outside.py target/debug/gunwale.exe <makensis.exe>
    python benchmarks/icon_outside.py --store <package family name>

Only for a computer that is thrown away afterwards (the CI): it installs the browser for this user with the
real installer, starts it from its Start menu shortcut and removes it again. The style is chosen with a click
in Settings, through the debugging port of WebView2 (debug builds). After each click it reads the icon of the
shortcuts and takes a picture of the taskbar; Alt+Tab, the desktop and the Start menu once. Pictures are
printed as "icon:<name>:<PNG in base64>", to be looked at.
"""

import base64
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from types import SimpleNamespace

import devtools
from first_paint import Screen, user32, window_of
from taskbar_icon import png, taskbar
from time_machine import press_ctrl, write

PORT = 9334
ROOT = Path(__file__).resolve().parent.parent
STYLES = ["outline", "poster", "minimal", "classic"]
failures = []


def check(what, right, found=""):
    print(f"icon outside: {'ok' if right else 'FAILED'} - {what}{'' if right else f' ({found})'}", flush=True)
    if not right:
        failures.append(what)


def until(right, seconds=60):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if found := right():
            return found
        time.sleep(0.5)
    return None


def powershell(script):
    done = subprocess.run(["powershell", "-NoProfile", "-Command", script], capture_output=True, text=True, timeout=60)
    return done.stdout.strip()


def icon_of(link):
    return powershell(f"(New-Object -ComObject WScript.Shell).CreateShortcut('{link}').IconLocation").lower()


def keys(*codes):
    for code in codes:
        user32.keybd_event(code, 0, 0, 0)
    for code in reversed(codes):
        user32.keybd_event(code, 0, 2, 0)


def differs(a, b):
    """Whether two pictures of the taskbar show other icons: strong changes only, the light under the one
    in use is a faint one."""
    strong = sum(1 for i in range(0, len(a), 4) if sum(abs(a[i + c] - b[i + c]) for c in range(3)) > 90)
    return strong > 80


def picture(name):
    """The taskbar, printed. What is returned is its buttons: without the clock and what is beside it, and
    without the marks under the programs that run."""
    user32.SetCursorPos(user32.GetSystemMetrics(0) // 2, user32.GetSystemMetrics(1) // 3)
    time.sleep(1)
    seen = taskbar()
    if not seen:
        print(f"icon outside: {name}: no taskbar on this computer")
        return None
    width, height, bits = seen
    print(f"icon:{name}:{base64.b64encode(png(width, height, bits)).decode()}", flush=True)
    return b"".join(bits[y * width * 4 : (y * width + width - 180) * 4] for y in range(6, height - 10))


def screen(name, part=2):
    """The whole screen, each side divided by `part`."""
    width, height = user32.GetSystemMetrics(0), user32.GetSystemMetrics(1)
    bits = Screen(width // part, height // part).read((0, 0, width, height))
    print(f"icon:{name}:{base64.b64encode(png(width // part, height // part, bits)).decode()}", flush=True)


def running():
    return "gunwale.exe" in subprocess.run(["tasklist", "/FI", "IMAGENAME eq gunwale.exe"], capture_output=True, text=True).stdout


def stop():
    subprocess.run(["taskkill", "/IM", "gunwale.exe"], capture_output=True)
    if not until(lambda: not running(), 30):
        subprocess.run(["taskkill", "/F", "/T", "/IM", "gunwale.exe"], capture_output=True)
    time.sleep(3)


def new_profile(style="classic"):
    folder = Path(tempfile.mkdtemp(prefix="gunwale-icon-"))
    (folder / "config").mkdir()
    settings = {"version": 2, "onboardingCompleted": True, "language": "en", "updates": {"autoCheck": False},
                "appearance": {"icon": style}}
    (folder / "config" / "config.json").write_text(json.dumps(settings))
    os.environ["MB_PROFILE_DIR"] = str(folder)
    os.environ["MB_DEBUG_PORT"] = str(PORT)
    return folder


def bring_forward():
    """The window of the browser gets the keyboard: after the pin, the console that runs this keeps it."""
    rows = subprocess.run(["tasklist", "/FI", "IMAGENAME eq gunwale.exe", "/FO", "CSV", "/NH"],
                          capture_output=True, text=True).stdout.splitlines()
    for row in rows:
        window = window_of(SimpleNamespace(pid=int(row.split('","')[1]))) if '","' in row else None
        if window:
            keys(0x12)  # Windows lets a program move the keyboard right after a key of its own.
            user32.SetForegroundWindow(window)
            time.sleep(1)
            return
    print("icon outside: no window of the browser was found", flush=True)


def tell(what):
    """What is in front, and which pages the engine has."""
    import ctypes, urllib.request
    window = user32.GetForegroundWindow()
    title = ctypes.create_unicode_buffer(200)
    user32.GetWindowTextW(window, title, 200)
    pid = ctypes.c_ulong()
    user32.GetWindowThreadProcessId(window, ctypes.byref(pid))
    who = subprocess.run(["tasklist", "/FI", f"PID eq {pid.value}", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout.strip()
    ours = subprocess.run(["tasklist", "/FI", "IMAGENAME eq gunwale.exe", "/FO", "CSV", "/NH"], capture_output=True, text=True).stdout.strip()
    try:
        pages = [(p.get("type"), p.get("url")) for p in json.load(urllib.request.urlopen(f"http://127.0.0.1:{PORT}/json", timeout=5))]
    except Exception as why:
        pages = repr(why)
    print(f"icon outside: {what}: in front {title.value!r} {who}; ours {ours!r}; pages {pages}", flush=True)
    screen(re.sub("[^a-z]+", "-", f"tell-{what}-{time.time():.0f}".translate(str.maketrans("0123456789", "abcdefghij"))), 1)


def settings_page():
    """Opens Settings > Appearance and answers with its page."""
    bring_forward()
    press_ctrl("l")
    write("gunwale://settings/#appearance")
    found = until(lambda: (devtools.target(PORT, lambda p: "settings" in p.get("url", "")) or {}).get("webSocketDebuggerUrl"), 20)
    if not found:
        tell("no settings")
        for turn in range(2):
            bring_forward()
            press_ctrl("l")
            time.sleep(1)
            tell(f"again {turn}: after ctrl+l")
            write("gunwale://settings/#appearance")
            time.sleep(5)
            tell(f"again {turn}: after the address")
            found = until(lambda: (devtools.target(PORT, lambda p: "settings" in p.get("url", "")) or {}).get("webSocketDebuggerUrl"), 5)
            print(f"icon outside: again {turn}: settings {'there' if found else 'not there'}", flush=True)
        return None
    page = devtools.Page(found)
    return page if until(lambda: page.run("!!document.querySelector('.icon-card')")) else None


def choose(page, style):
    page.run(f"document.querySelector('.icon-card[data-icon=\"{style}\"]').click()")
    time.sleep(6)
    said = page.run("(document.getElementById('icon-shortcuts-hint')||{}).textContent||''")
    print(f"icon outside: {style}: Settings says: {said!r}", flush=True)
    return said


def portable(program, work):
    """A copy that has no shortcut anywhere, as the build for a test by hand."""
    copy = work / "portable" / "gunwale.exe"
    copy.parent.mkdir()
    shutil.copy(program, copy)
    new_profile()
    subprocess.Popen([str(copy)])
    time.sleep(15)
    before = picture("portable-classic")
    page = settings_page()
    check("portable: Settings opens", page)
    if page:
        choose(page, "minimal")
        after = picture("portable-minimal")
        check("portable: the taskbar shows the chosen style", before and after and differs(before, after))
    stop()


def installed(program, makensis, work):
    setup, folder = work / "setup.exe", work / "Installed"
    subprocess.run([makensis, "/V2", "/DVERSION=0.0.1", "/DVI_VERSION=0.0.1.0", f"/DBINARY={program}",
                    f"/DOUTFILE={setup}", str(ROOT / "packaging" / "windows" / "installer.nsi")], check=True)
    install = lambda: subprocess.run(f'"{setup}" /S /CurrentUser /D={folder}', timeout=120).returncode
    check("the installer installs", install() == 0)
    appdata = Path(os.environ["APPDATA"])
    menu = appdata / r"Microsoft\Windows\Start Menu\Programs\Gunwale\Gunwale.lnk"
    desktop = Path(powershell("[Environment]::GetFolderPath('Desktop')")) / "Gunwale.lnk"
    pins = appdata / r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"
    pinned = pins / "Gunwale.lnk"
    links = {"start menu": menu, "desktop": desktop, "pinned": pinned}

    # Pinned by hand, as a person does it: in the search of the Start menu.
    new_profile()
    os.startfile(menu)
    time.sleep(8)
    keys(0x5B)
    time.sleep(3)
    write_slowly("gunwale")
    time.sleep(5)
    screen("start-menu-to-pin")
    width, height = user32.GetSystemMetrics(0), user32.GetSystemMetrics(1)
    # "Pin to taskbar" in the list at the right of the search, on a screen of 1024 x 768: Windows 11, which the
    # runner on Arm has, has the list higher than Windows Server.
    click(width // 2 + 50, height - (266 if platform.machine() == "ARM64" else 224))
    time.sleep(4)
    screen("start-menu-pinned")
    keys(0x1B)
    keys(0x1B)
    really = until(lambda: list(pins.glob("*unwale*.lnk")), 10)
    print(f"icon outside: the screen is {width}x{height}, pinned by the click: {really}", flush=True)
    stop()
    if really:
        pinned = links["pinned"] = really[0]
    else:
        # The file alone pins nothing, but it has to get the icon all the same.
        pins.mkdir(parents=True, exist_ok=True)
        shutil.copy(menu, pinned)
    closed = {"classic": picture("closed-classic")}

    def carry(what, style):
        name = "gunwale.ico" if style == "classic" else f"{style}.ico"
        for place, link in links.items():
            found = icon_of(link)
            check(f"{what}: the {place} shortcut has the icon of {style}", name in found, found)

    new_profile()
    os.startfile(menu)
    time.sleep(8)
    bring_forward()
    looks = {"classic": picture("installed-classic")}
    for turn in range(3):
        got = settings_page()
        print(f"icon outside: turn {turn}: settings {'open' if got else 'DID NOT OPEN'}", flush=True)
        stop()
        new_profile()
        os.startfile(menu)
        time.sleep(8)
        bring_forward()
    page = settings_page()
    check("installed: Settings opens", page)
    if page:
        shown = looks["classic"]
        for style in STYLES:
            said = choose(page, style)
            carry("click", style)
            check(f"click: Settings says that the shortcuts have {style}", "Shortcuts with this icon: 3" in said, said)
            now = picture(f"installed-{style}")
            if really:
                # Each one is another drawing than the one before it: a button that kept that one is caught.
                check(f"installed: the pinned button is drawn again for {style}", now and differs(now, shown))
                if style == "classic":
                    check("installed: back to classic", now and not differs(now, looks["classic"]))
            shown = now
        choose(page, "minimal")
        screen("settings-says")
        user32.keybd_event(0x12, 0, 0, 0)
        keys(0x09)
        time.sleep(1.5)
        screen("alt-tab-minimal")
        user32.keybd_event(0x12, 0, 2, 0)
        time.sleep(1)
        keys(0x5B, 0x44)
        time.sleep(3)
        screen("desktop-minimal")
        keys(0x5B, 0x44)
        time.sleep(2)
        keys(0x5B)
        time.sleep(3)
        write_slowly("gunwale")
        time.sleep(3)
        screen("start-menu-minimal")
        keys(0x1B)
        keys(0x1B)
    stop()
    closed["minimal"] = picture("closed-minimal")
    if really:
        check("pinned, closed: the taskbar shows the chosen style", differs(closed["minimal"], closed["classic"]))
    os.startfile(menu)
    time.sleep(8)
    looks_after = picture("installed-minimal-started-again")
    check("installed, started again: the taskbar still shows the style", looks_after and differs(looks_after, looks["classic"]))
    stop()
    if really:
        # The button is still there for a new Explorer, which reads the pins again.
        powershell("Stop-Process -Name explorer -Force; Start-Sleep 10")
        # On the runner of Windows 11 the questions of a first sign-in come back with it.
        past_first_run()
        again = picture("explorer-started-again")
        check("pinned: still there with the style after Explorer started again",
              pinned.exists() and again and differs(again, closed["classic"]))

    # Chosen in a version that left the shortcuts alone: the installer's icon is there when the browser starts.
    check("the installer installs again", install() == 0)
    new_profile("poster")
    os.startfile(menu)
    until(lambda: "poster.ico" in icon_of(menu), 30)
    carry("a start with a style chosen before", "poster")
    time.sleep(3)
    picture("installed-chosen-before")
    stop()

    # A picture that the person gave a shortcut stays.
    own = r"c:\windows\system32\shell32.dll,3"
    powershell(f"$l=(New-Object -ComObject WScript.Shell).CreateShortcut('{desktop}');$l.IconLocation='{own}';$l.Save()")
    new_profile()
    os.startfile(menu)
    time.sleep(8)
    page = settings_page()
    if not page:
        screen("own-picture")
    check("own picture: Settings opens", page)
    if page:
        said = choose(page, "outline")
        check("own picture: the shortcut keeps it", "shell32.dll" in icon_of(desktop), icon_of(desktop))
        check("own picture: Settings says that one was left", "Left as they were: 1." in said, said)
    stop()
    subprocess.run(f'"{folder}\\uninstall.exe" /S /CurrentUser _?={folder}', timeout=120)


def write_slowly(text):
    for letter in text:
        keys(user32.VkKeyScanW(ord(letter)) & 0xFF)
        time.sleep(0.15)


def click(x, y):
    user32.SetCursorPos(x, y)
    time.sleep(0.5)
    user32.mouse_event(2, 0, 0, 0, 0)
    user32.mouse_event(4, 0, 0, 0, 0)


def store(family):
    """The package of the Microsoft Store, registered from a folder: does its taskbar follow the window?"""
    config = Path(os.environ["LOCALAPPDATA"]) / "Packages" / family / "LocalState" / "config"
    config.mkdir(parents=True, exist_ok=True)
    looks = {}
    for style in ("classic", "minimal"):
        settings = {"version": 2, "onboardingCompleted": True, "updates": {"autoCheck": False}, "appearance": {"icon": style}}
        (config / "config.json").write_text(json.dumps(settings))
        subprocess.Popen(["explorer.exe", f"shell:AppsFolder\\{family}!App"])
        check(f"store, {style}: it starts", until(running))
        time.sleep(10)
        looks[style] = picture(f"store-{style}")
        screen(f"store-window-{style}")
        if style == "minimal":
            says()
        stop()
    check("store: the taskbar keeps the icon of the package, whatever the style", not differs(looks["classic"], looks["minimal"]))


def says():
    """What Settings of the package says about its icon: pictures of the part with the styles. A package gets no
    debugging port from here, so the page is made small and walked through."""
    bring_forward()
    press_ctrl("l")
    write("gunwale://settings/#appearance")
    time.sleep(4)
    for _ in range(4):
        keys(0x11, 0xBD)
        time.sleep(0.5)
    click(user32.GetSystemMetrics(0) - 30, user32.GetSystemMetrics(1) // 2)
    for step in range(5):
        time.sleep(1.5)
        screen(f"store-says-{step}", 1)
        keys(0x22)


def past_first_run():
    """A runner of Windows 11 starts under the questions of a first sign-in, which cover the desktop."""
    for name in ("WWAHost.exe", "UserOOBEBroker.exe", "CloudExperienceHostBroker.exe"):
        subprocess.run(["taskkill", "/F", "/IM", name], capture_output=True)
    keys(0x1B)
    # The console that asks to update its Linux parts takes the keyboard.
    subprocess.run(["taskkill", "/F", "/T", "/IM", "wsl.exe"], capture_output=True)
    time.sleep(5)
    screen("first-look")


def main():
    if not os.environ.get("CI"):
        sys.exit("only for a computer that is thrown away: it installs the browser and closes every copy of it")
    if sys.argv[1] == "--store":
        store(sys.argv[2])
    else:
        program, makensis = (Path(p).resolve() for p in sys.argv[1:3])
        work = Path(tempfile.mkdtemp(prefix="gunwale-outside-"))
        past_first_run()
        portable(program, work)
        installed(program, str(makensis), work)


main()
sys.exit(1 if failures else 0)
