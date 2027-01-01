#!/usr/bin/env python3
"""Opens a built program the way a person would, sees that a page of this computer is drawn, and closes it.

release.yml runs this on every file before anything is published.
"""

import argparse
import glob
import http.server
import json
import os
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

PAGE = b"""<!doctype html><title>Release check</title><body style="background:#2471a3"><h1>Release check</h1>
<script>requestAnimationFrame(() => requestAnimationFrame(() => fetch('/drawn')))</script>"""
drawn = threading.Event()


class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path == "/drawn":
            drawn.set()
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(PAGE)))
        self.end_headers()
        self.wfile.write(PAGE)

    def log_message(self, form, *args):
        pass


def browsers(session):
    """The processes of the browser itself among those that this script started (Linux)."""
    found = []
    for folder in glob.glob("/proc/[0-9]*"):
        pid = int(os.path.basename(folder))
        try:
            if os.getsid(pid) == session and Path(folder, "comm").read_text().startswith("gunwale"):
                found.append(pid)
        except OSError:
            pass
    return found


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", help="what --version has to say")
    parser.add_argument("--commit", default="", help="the commit that --version has to name")
    parser.add_argument("--profile", help="a profile folder to use again")
    parser.add_argument("--path", default="/page", help="the path of the page that is opened")
    parser.add_argument("--kept", help="a path that the history of the profile has to hold already")
    parser.add_argument("--kill", action="store_true", help="macOS: no signal closes it cleanly")
    parser.add_argument("program", nargs="+")
    args = parser.parse_args()

    said = subprocess.run(args.program + ["--version"], capture_output=True, text=True, timeout=120).stdout.strip()
    print(said)
    expected = f"Gunwale {args.version}" + (f" ({args.commit[:7]})" if args.commit else "")
    if not said.startswith(expected):
        sys.exit(f"FAILED: --version said {said!r}, not {expected!r}")

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()

    profile = Path(args.profile or tempfile.mkdtemp())
    config = profile / "config" / "config.json"
    if not config.exists():
        config.parent.mkdir(parents=True, exist_ok=True)
        settings = {"onboardingCompleted": True, "language": "en",
                    "updates": {"autoCheck": False, "autoInstall": False}}
        config.write_text(json.dumps(settings))

    log = Path(tempfile.mkdtemp(), "browser.log")
    windows = os.name == "nt"
    with log.open("w") as out:
        process = subprocess.Popen(
            args.program + [f"http://127.0.0.1:{server.server_port}{args.path}"],
            env=os.environ | {"MB_PROFILE_DIR": str(profile), "RUST_LOG": "gunwale=info"},
            stdout=out, stderr=out, start_new_session=not windows)

    def fail(why):
        print(log.read_text(errors="replace")[-6000:])
        if windows:
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(process.pid)], capture_output=True)
        elif process.poll() is None:
            os.killpg(process.pid, signal.SIGKILL)
        sys.exit(f"FAILED: {why}")

    deadline = time.monotonic() + 120
    while not drawn.wait(1):
        if process.poll() is not None:
            fail(f"the program ended with {process.returncode} before it drew the page")
        if time.monotonic() > deadline:
            fail("no page was drawn in 120 s")
    print("the page is drawn")
    time.sleep(5)
    if process.poll() is not None:
        fail(f"the program ended by itself with {process.returncode}")

    # Closed as a person closes it, so that what it keeps is written.
    if args.kill:
        process.kill()
    elif windows:
        subprocess.run(["taskkill", "/PID", str(process.pid)], check=True)
    else:
        for pid in browsers(process.pid) or [process.pid]:
            os.kill(pid, signal.SIGTERM)
    try:
        code = process.wait(timeout=40)
    except subprocess.TimeoutExpired:
        fail("it did not close in 40 s")
    if "panicked" in log.read_text(errors="replace"):
        fail("the log holds a panic")
    if not args.kill:
        if code != 0:
            fail(f"it closed with {code}")
        history = []
        for path in glob.glob(str(profile / "**" / "storage.sqlite3"), recursive=True):
            database = sqlite3.connect(path)
            history += [row[0] for row in database.execute("SELECT url FROM history")]
            database.close()
        for wanted in filter(None, [args.path, args.kept]):
            if not any(url.endswith(wanted) for url in history):
                fail(f"the history lost {wanted}: {history}")
        print("closed cleanly, history kept")
    print("ok")


if __name__ == "__main__":
    main()
