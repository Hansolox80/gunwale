"""Installs and removes a test copy with the real installer, next to any copy that is already there.

    python packaging/windows/test_installer.py <makensis.exe> <gunwale.exe>

It has a name, registry keys and data folders of its own. Without administrator rights it checks that none
are needed, and that an installation for everyone is refused in silence. With them (on GitHub) it also
installs and removes a copy for everyone.
"""

import ctypes
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import winreg
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "installer.nsi"
NAME = "Gunwale Installer Test"
PROGID = "GunwaleInstallerTestHTML"
DATA = "Gunwale Installer Test Data"
UNINSTALL = r"Software\Microsoft\Windows\CurrentVersion\Uninstall"
RUN = r"Software\Microsoft\Windows\CurrentVersion\Run"
USER, MACHINE = winreg.HKEY_CURRENT_USER, winreg.HKEY_LOCAL_MACHINE
ROAMING, LOCAL = Path(os.environ["APPDATA"]), Path(os.environ["LOCALAPPDATA"])
IN_USE, NEEDS_ADMIN = 3, 740
failures = []


def check(ok, text):
    print(f"{'ok  ' if ok else 'FAIL'} {text}", flush=True)
    if not ok:
        failures.append(text)


def values(root, key):
    try:
        with winreg.OpenKey(root, key, 0, winreg.KEY_READ | winreg.KEY_WOW64_64KEY) as k:
            return dict(winreg.EnumValue(k, i)[:2] for i in range(winreg.QueryInfoKey(k)[1]))
    except OSError:
        return None


def shell_folder(csidl):
    path = ctypes.create_unicode_buffer(260)
    ctypes.windll.shell32.SHGetFolderPathW(None, csidl, None, 0, path)
    return Path(path.value)


def places(folder, everyone):
    """What the installer makes, and whether it is there."""
    root = MACHINE if everyone else USER
    desktop, menu = (0x19, 0x17) if everyone else (0x10, 0x02)
    return {
        "program": (folder / "gunwale.exe").exists(),
        "folder": folder.exists(),
        "desktop": (shell_folder(desktop) / f"{NAME}.lnk").exists(),
        "start menu": (shell_folder(menu) / NAME).exists(),
        "installed apps": values(root, rf"{UNINSTALL}\{NAME}") is not None,
        "default apps": NAME in (values(root, r"Software\RegisteredApplications") or {}),
        "browser": values(root, rf"Software\Clients\StartMenuInternet\{NAME}") is not None,
        "documents": values(root, rf"Software\Classes\{PROGID}") is not None,
        "open with": PROGID in (values(root, r"Software\Classes\.html\OpenWithProgids") or {}),
    }


def run(command, **how):
    """Never elevates: a program that asks for more rights than this one has gives error 740."""
    try:
        return subprocess.run(command, timeout=90, **how).returncode
    except OSError as e:
        return e.winerror


def wait_for(what, seconds=25):
    end = time.monotonic() + seconds
    while not (done := what()) and time.monotonic() < end:
        time.sleep(0.1)
    return done


def set_autostart(program):
    with winreg.CreateKeyEx(USER, RUN, 0, winreg.KEY_SET_VALUE) as k:
        if program:
            winreg.SetValueEx(k, NAME, 0, winreg.REG_SZ, f'"{program}" --autostart')
        else:
            winreg.DeleteValue(k, NAME)


def level(program):
    return re.findall(rb'requestedExecutionLevel level="(\w+)"', program.read_bytes())


def try_mode(setup, work, everyone):
    mode, root = ("AllUsers", MACHINE) if everyone else ("CurrentUser", USER)
    there = lambda: places(folder, everyone)
    left = lambda: [name for name, is_there in there().items() if is_there]
    entry = lambda: values(root, rf"{UNINSTALL}\{NAME}") or {}
    folder = work / "Folder with a ção"
    print(f"-- {mode}")

    check(run(f'"{setup}" /S /{mode} /D={folder}') == 0, "installs")
    check(all(there().values()), f"everything is there: {there()}")
    check(entry().get("InstallLocation") == str(folder) and entry().get("InstallMode") == mode, "Windows lists it")
    check(level(folder / "uninstall.exe") == [b"asInvoker"], "its uninstaller asks for no rights by itself")
    if not everyone:
        check(not any(places(folder, True)[k] for k in ("installed apps", "default apps", "browser", "documents")),
              "nothing was written for the whole computer")

    (folder / "note of the person.txt").write_text("x")
    set_autostart(folder / "gunwale.exe")
    with open(folder / "gunwale.exe", "rb"):
        code = run(f'"{folder}\\uninstall.exe" /S /{mode} _?={folder}')
        check(code == IN_USE and all(there().values()), f"in use: nothing is removed (exit code {code})")
        # As the browser does it: it starts the uninstaller from its folder and then closes.
        subprocess.Popen(entry()["QuietUninstallString"], cwd=folder)
        time.sleep(2)
        check(all(there().values()), "it waits for the browser to close")
    check(wait_for(lambda: left() == ["folder"]), f"then everything goes: {left()}")
    check([p.name for p in folder.iterdir()] == ["note of the person.txt"], "a file of the person stays, with its folder")
    check(NAME not in values(USER, RUN), "it no longer opens with Windows")
    check((ROAMING / DATA / "file").exists() and (LOCAL / DATA / "file").exists(), "the data stays")
    shutil.rmtree(folder)

    check(run(f'"{setup}" /S /{mode} /D={folder}') == 0, "installs again")
    (shell_folder(0x19 if everyone else 0x10) / f"{NAME}.lnk").unlink()
    # As an older version left it when the person had not wanted it as the default browser.
    with winreg.OpenKey(root, r"Software\RegisteredApplications", 0, winreg.KEY_SET_VALUE | winreg.KEY_WOW64_64KEY) as k:
        winreg.DeleteValue(k, NAME)
    # As in a real update: the program that waits for the end of the browser runs from the old file.
    old = folder / "gunwale.exe.old"
    waiting = subprocess.Popen([folder / "gunwale.exe", "--apply-update", "nothing", folder / "gunwale.exe"], stdin=subprocess.PIPE, cwd=work)
    check(run(f'"{setup}" /S /UPDATE /{mode}') == 0, "updates itself")
    check([name for name, is_there in there().items() if not is_there] == ["desktop"],
          "in the same folder, without the shortcut that the person had removed, and Windows can choose it as the browser")
    check(old.exists(), "the program from before is there to go back to")
    check(run(f'"{setup}" /S /ROLLBACK=0.0.0 /{mode}') == 0 and not old.exists() and (folder / "gunwale.exe").exists()
          and entry().get("DisplayVersion") == "0.0.0", "and it goes back")
    try:
        waiting.communicate(b"", timeout=30)
    except subprocess.TimeoutExpired:
        waiting.kill()
    check(waiting.returncode == 0, "the program that waited ends without opening anything")
    set_autostart(r"C:\Another folder\gunwale.exe")
    # Any program of the person can put a junction in the data; an uninstaller with more rights must not follow it.
    elsewhere = work / "elsewhere"
    elsewhere.mkdir(exist_ok=True)
    (elsewhere / "file").write_text("x")
    subprocess.run(["cmd", "/c", "mklink", "/J", ROAMING / DATA / "junction", elsewhere], check=True)
    run(entry()["QuietUninstallString"] + " /REMOVE_DATA=1")
    check(wait_for(lambda: not left()), f"nothing is left: {left()}")
    check(wait_for(lambda: not (ROAMING / DATA).exists() and not (LOCAL / DATA).exists()), "the data goes when asked")
    # The uninstaller looks once more whether all is gone, and would take what comes next with it.
    time.sleep(3)
    check((elsewhere / "file").exists(), "what a junction in it leads to stays")
    check(NAME in values(USER, RUN), "the entry of another copy stays")
    set_autostart(None)

    if everyone:
        # As with administrator rights that Windows had to be asked for: no copy in the temporary folder.
        check(run(f'"{setup}" /S /{mode} /D={folder}') == 0, "installs once more")
        code = run(f'"{folder}\\uninstall.exe" /S /{mode} /REMOVE_DATA=0 /RAISED _?={folder}')
        check(code == 0 and wait_for(lambda: not left()), f"the uninstaller removes itself from its folder: exit code {code}, {left()}")


def main():
    makensis, program = (Path(p).resolve() for p in sys.argv[1:3])
    admin = bool(ctypes.windll.shell32.IsUserAnAdmin())
    work = Path(tempfile.mkdtemp(prefix="gunwale-installer-"))
    setup = work / "gunwale-installer-test.exe"
    subprocess.run([makensis, "/V2", "/DVERSION=0.0.1", "/DVI_VERSION=0.0.1.0", f"/DAPP_NAME={NAME}", f"/DPROGID={PROGID}",
                    f"/DDATA_FOLDER={DATA}", f"/DBINARY={program}", f"/DOUTFILE={setup}", SCRIPT], check=True)
    try:
        check(level(setup) == [b"asInvoker"], "the installer asks for no rights by itself")
        for everyone in (False, True) if admin else (False,):
            for base in (ROAMING, LOCAL):
                (base / DATA).mkdir(exist_ok=True)
                (base / DATA / "file").write_text("x")
            try_mode(setup, work, everyone)
        if not admin:
            code = run(f'"{setup}" /S /AllUsers')
            check(code == NEEDS_ADMIN and not any(places(work / "nowhere", True).values()),
                  f"for everyone, in silence and without rights: exit code {code}")
        script = SCRIPT.read_text(encoding="utf-8")
        check(re.findall(r'^\s*ExecShellWait "runas" "([^"]+)".*_\?=', script, re.M) == [r"$INSTDIR\uninstall.exe"],
              "only the installed uninstaller gets administrator rights")
    finally:
        shutil.rmtree(work, ignore_errors=True)
        for base in (ROAMING, LOCAL):
            shutil.rmtree(base / DATA, ignore_errors=True)
    sys.exit("\n".join(["", "failed:", *failures]) if failures else 0)


if __name__ == "__main__":
    main()
