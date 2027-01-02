"""In which language a new profile begins, on a system that speaks each of several languages.

    python3 benchmarks/first_language.py target/debug/gunwale

Each time a clean profile, and the real program asked for its help: that text is in the language that the
setup opens in, and both read the same settings. Linux gets the language by the environment and macOS as
an argument that the system itself reads; on Windows it is the setting of the person, put back at the end.
Windows only speaks languages that are installed (`Install-Language pt-BR`): the others are left out there.
"""

import contextlib
import ctypes
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
# What the system says, and the language of the browser.
SYSTEMS = [("pt-BR", "pt-BR"), ("en-US", "en"), ("fr-FR", "fr"), ("ru-RU", "ru"), ("tr-TR", "tr"), ("hi-IN", "hi"), ("de-DE", "en")]
LINUX = ("LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG")


@contextlib.contextmanager
def windows_speaks(language):
    import winreg

    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, r"Control Panel\Desktop", 0, winreg.KEY_ALL_ACCESS) as key:
        try:
            before = winreg.QueryValueEx(key, "PreferredUILanguages")
        except FileNotFoundError:
            before = None
        winreg.SetValueEx(key, "PreferredUILanguages", 0, winreg.REG_MULTI_SZ, [language])
        try:
            yield
        finally:
            if before:
                winreg.SetValueEx(key, "PreferredUILanguages", 0, before[1], before[0])
            else:
                winreg.DeleteValue(key, "PreferredUILanguages")


def windows_language():
    """The language that Windows gives to this program, asked as the browser asks it."""
    ask = ctypes.windll.kernel32.GetUserPreferredUILanguages
    names, count, length = 8, ctypes.c_ulong(), ctypes.c_ulong()
    ask(names, ctypes.byref(count), None, ctypes.byref(length))
    text = ctypes.create_unicode_buffer(length.value)
    ask(names, ctypes.byref(count), text, ctypes.byref(length))
    return text[:].split("\0")[0]


def windows_has(language):
    """A program of its own asks: one that runs keeps the answer that it got first."""
    command = [sys.executable, __file__, "--windows-language"]
    return subprocess.run(command, capture_output=True, timeout=60, check=True, text=True).stdout.strip() == language


def first_help(program, system):
    with tempfile.TemporaryDirectory(prefix="gunwale-first-") as folder:
        env = {name: value for name, value in os.environ.items() if name not in LINUX} | {"MB_PROFILE_DIR": folder}
        command, speaks = [program, "--help"], contextlib.nullcontext()
        if sys.platform == "win32":
            speaks = windows_speaks(system)
        elif sys.platform == "darwin":
            command += ["-AppleLanguages", f"({system})"]
        else:
            env["LANG"] = system.replace("-", "_") + ".UTF-8"
        with speaks:
            if sys.platform == "win32" and not windows_has(system):
                return None
            return subprocess.run(command, env=env, capture_output=True, timeout=60, check=True).stdout.decode("utf-8")


def main():
    texts = {path.stem: json.loads(path.read_text(encoding="utf-8"))["cli"] for path in (ROOT / "ui/locales").glob("*.json")}
    failed = 0
    for system, language in SYSTEMS:
        said = first_help(str(Path(sys.argv[1]).resolve()), system)
        if said is None:
            print(f"first language: left out - {system} is not installed in this Windows")
            continue
        found = [name for name, text in texts.items() if text["private"] in said]
        right = found == [language]
        failed += not right
        print(f"first language: {'ok' if right else 'FAILED'} - a system in {system} gets {', '.join(found) or said[:200]!r}")
    print(f"first language: {failed} failed")
    sys.exit(bool(failed))


if __name__ == "__main__":
    print(windows_language()) if sys.argv[1] == "--windows-language" else main()
