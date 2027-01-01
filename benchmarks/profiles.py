"""Two profiles and two windows at the same time, on Windows and Linux: what is of one never shows in the other.

    python benchmarks/profiles.py target/debug/gunwale.exe

Starts the program with a clean main profile and a second one ("Work"), and pages of a small server on this
computer. Signs in on one of them and looks whether the site knows the other, visits and bookmarks pages, gives
the main one an extension (Windows), starts the program again while it is open, ends both by force and starts
them again. Linux needs xdotool and a screen (Xvfb is enough).
"""

import base64
import hashlib
import http.server
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

import everyday
import leftovers
from leftovers import WINDOWS, close, windows

WORK = "00000000000000ab"
PAGE = """<!doctype html><title>%s</title><p>%s</p><script>
const stored = localStorage.who || '';
const who = new URLSearchParams(location.search).get('who');
if (who) localStorage.who = who;
fetch('/told?page=%s&stored=' + stored);
</script>"""

failures, seen = [], []


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        address = urlsplit(self.path)
        page, asked = address.path.strip("/"), parse_qs(address.query)
        cookie = self.headers.get("Cookie", "")
        seen.append((page, asked.get("page", [""])[0], cookie, asked.get("stored", [""])[0]))
        body = (PAGE % (page, page, page)).encode()
        self.send_response(200)
        if "who" in asked:
            self.send_header("Set-Cookie", f"who={asked['who'][0]}; Max-Age=86400; Path=/")
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


def check(what, right, found=""):
    print(f"profiles: {'ok' if right else 'FAILED'} - {what}{'' if right else f' ({found})'}")
    if not right:
        failures.append(what)


def until(right, seconds=30):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        if right():
            return True
        time.sleep(0.2)
    return False


def told(page):
    """What the page said about itself since the last look: its cookie and what it had stored."""
    until(lambda: any(kind == "told" and of == page for kind, of, *_ in seen), 60)
    found = [rest for kind, of, *rest in seen if kind == "told" and of == page]
    return tuple(found[-1]) if found else None


def press(letter):
    if WINDOWS:
        code = ord(letter.upper())
        for key, how in [(0x11, 0), (code, 0), (code, 2), (0x11, 2)]:
            leftovers.user32.keybd_event(key, 0, how, 0)
    else:
        leftovers.xdotool("key", f"ctrl+{letter}")
    time.sleep(1.5)


class Program:
    def __init__(self, program, folder):
        self.program, self.main = program, folder

    def start(self, *args):
        quiet = {"stdout": subprocess.DEVNULL, "stderr": subprocess.DEVNULL}
        return subprocess.Popen([self.program, *args], env=os.environ | {"MB_PROFILE_DIR": str(self.main)}, **quiet)

    def hands_over(self, *args):
        """A start that finds the profile open ends by itself, without an error."""
        try:
            return self.start(*args).wait(20)
        except subprocess.TimeoutExpired:
            return "still there"


def settings(folder):
    (folder / "config").mkdir(parents=True)
    all_ = {"version": 2, "onboardingCompleted": True, "language": "en", "updates": {"autoCheck": False},
            "performance": {"memorySaver": False}, "shortcuts": {"open-profiles": "Mod+Alt+Z"}}
    (folder / "config" / "config.json").write_text(json.dumps(all_))


def stored(folder, table):
    """The addresses that a profile has. Its file is in use: read a copy."""
    found = next(folder.glob("**/storage.sqlite3"), None)
    if not found or (WORK in str(found)) != (WORK in str(folder)):
        return None
    with tempfile.TemporaryDirectory() as place:
        for ending in ("", "-wal"):
            if Path(f"{found}{ending}").exists():
                shutil.copy(f"{found}{ending}", f"{place}/copy{ending}")
        base = sqlite3.connect(f"{place}/copy")
        rows = {urlsplit(url).path.strip("/") for (url,) in base.execute(f"SELECT url FROM {table}")}
        base.close()
    return rows


def extension(folder):
    """One that tells the server of each page where it works, as if it had been added from a folder."""
    mark, key = "0123456789abcdef" * 2, b"an extension for a test"
    name = "".join(chr(ord("a") + int(n, 16)) for n in hashlib.sha256(key).hexdigest()[:32])
    place = next(folder.glob("**/storage.sqlite3")).parent / "extensions" / mark
    place.mkdir(parents=True)
    works = [{"matches": ["http://127.0.0.1/*"], "js": ["tell.js"]}]
    (place / "manifest.json").write_text(json.dumps({
        "manifest_version": 3, "name": "Tells", "version": "1", "key": base64.b64encode(key).decode(), "content_scripts": works}))
    (place / "tell.js").write_text("fetch('/extension?page=' + document.title);")
    there = {"id": name, "enabled": True, "now": {"mark": mark, "version": "1", "name": "Tells", "rights": []}}
    (folder / "config" / "extensions.json").write_text(json.dumps({"list": [there]}))


def names(folder):
    return {one["name"]: one["id"] for one in json.loads((folder / "config" / "profiles.json").read_text())["list"]}


def running(profile):
    """The process that was started for the profile with this id."""
    for process in everyday.parents():
        try:
            line = everyday.command_line(process) if WINDOWS else Path(f"/proc/{process}/cmdline").read_text()
        except OSError:
            continue
        if f"--profile={profile}" in line and "webview2" not in line.lower():
            return process
    return None


def cost(browser):
    """What a second window costs, and what another profile does, with New Tab pages."""
    def private(*started):
        children = {}
        for process, parent in everyday.parents(browser.main).items():
            children.setdefault(parent, []).append(process)
        ours, todo = set(), [process.pid for process in started] + children.get(browser.main, [])
        while todo:
            process = todo.pop()
            if process not in ours:
                ours.add(process)
                todo += children.get(process, [])
        return f"{sum(everyday.memory_and_work(process)[2] for process in ours):.0f} MB in {len(ours)} processes"

    (browser.main / "config" / "session.json").unlink(missing_ok=True)
    next(browser.main.glob("**/profiles")).joinpath(WORK, "config", "session.json").unlink(missing_ok=True)
    started, found = [browser.start()], []
    time.sleep(15)
    found.append(private(*started))
    press("n")
    time.sleep(15)
    found.append(private(*started))
    started.append(browser.start("--profile=work"))
    time.sleep(15)
    found.append(private(*started))
    print(f"profiles: private memory of one window {found[0]}, of two {found[1]}, and with one of another profile {found[2]}")
    for process in started:
        process.kill()
        process.wait(10)


def main():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    at = f"http://127.0.0.1:{server.server_port}/"
    main_ = Path(tempfile.mkdtemp(prefix="gunwale-profiles-"))
    settings(main_)
    browser = Program(str(Path(sys.argv[1]).resolve()), main_)

    # The main profile alone first: it makes its folders, and says where they are.
    first = browser.start(at + "login?who=main")
    check("the main profile signs in", told("login") is not None)
    time.sleep(3)
    of_main = next(main_.glob("**/storage.sqlite3")).parent
    if WINDOWS:
        for window in windows(first.pid):
            close(window)
        first.wait(30)
        extension(main_)
        seen.clear()
        first = browser.start(at + "again")
        told("again")
    of_work = of_main / "profiles" / WORK
    settings(of_work)
    (main_ / "config" / "profiles.json").write_text(json.dumps({"list": [{"id": WORK, "name": "Work"}]}))

    second = browser.start("--profile=work", at + "one")
    found = told("one")
    check("signed in in one profile, not in the other", found == ("", ""), found)
    check("both are open at the same time", first.poll() is None and second.poll() is None and windows(first.pid) and windows(second.pid))
    check("the second one is found by its id too", browser.hands_over(f"--profile={WORK}", at + "login2?who=work") == 0)
    told("login2")

    seen.clear()
    check("a second start of the main one ends well", browser.hands_over(at + "two") == 0)
    check("the main one is still signed in", told("two") == ("who=main", "main"), told("two"))
    check("a second start of the other one ends well", browser.hands_over("--profile=Work", at + "three") == 0)
    check("the other one has a sign-in of its own", told("three") == ("who=work", "work"), told("three"))
    if WINDOWS:
        works = until(lambda: any(kind == "extension" for kind, *_ in seen))
        pages = {of for kind, of, *_ in seen if kind == "extension"}
        check("an extension of one works there and not in the other", works and "two" in pages and "three" not in pages, pages)

    press("d")
    press("n")
    check("Ctrl+N opens a window of the same profile", until(lambda: len(windows(second.pid)) == 2) and len(windows(first.pid)) == 1,
          f"{len(windows(first.pid))} and {len(windows(second.pid))}")
    check("the new window takes a page", browser.hands_over("--profile=work", at + "four") == 0 and told("four") is not None)

    time.sleep(3)
    history = [stored(main_ if folder == of_main else folder, "history") for folder in (of_main, of_work)]
    history = [rows and rows - {""} for rows in history]
    check("each one has its own history", history[0] and history[1] and not history[0] & history[1], history)
    marks = [stored(main_, "bookmarks"), stored(of_work, "bookmarks")]
    check("a bookmark of one is not in the other", marks[1] == {"three"} and marks[0] == set(), marks)

    # Ended by force, both: the locks are free again, and nothing is lost.
    time.sleep(6)
    for process in (first, second):
        process.kill()
        process.wait(10)
    time.sleep(3)
    seen.clear()
    first, second = browser.start(), browser.start("--profile=work")
    back = until(lambda: {"three", "four"} <= {of for kind, of, *_ in seen if kind == "told"}, 60)
    check("after a sudden end both windows come back with their pages", back and len(windows(second.pid)) == 2,
          (sorted({of for kind, of, *_ in seen}), len(windows(second.pid))))
    check("and still signed in", told("three") == ("who=work", "work"), told("three"))

    for window in windows(second.pid)[:1]:
        close(window)
    time.sleep(3)
    check("one window closes and the other stays", second.poll() is None and len(windows(second.pid)) == 1, len(windows(second.pid)))

    for process in (first, second):
        for window in windows(process.pid):
            close(window)
        try:
            process.wait(20)
        except subprocess.TimeoutExpired:
            check("the program ends", False)
            process.kill()
    cost(browser)

    # A new one, by the panel: it opens by itself.
    first = browser.start()
    until(lambda: windows(first.pid))
    time.sleep(10)
    everyday.press("ctrl", "alt", "z")
    time.sleep(3)
    everyday.write("casa")
    everyday.press("enter")
    # Its files are there once its own process has started.
    made = until(lambda: "casa" in names(main_)) and of_main / "profiles" / names(main_)["casa"] / "data" / "storage.sqlite3"
    check("the panel makes a profile and opens its window", made and until(made.exists), names(main_))
    time.sleep(3)
    process = running(names(main_).get("casa", "?"))
    for one in filter(None, [process, first.pid]):
        os.kill(one, 9)
    first.wait(10)
    time.sleep(1)
    shutil.rmtree(main_, ignore_errors=True)
    print(f"{len(failures)} failed")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(line_buffering=True)
    sys.exit(main())
