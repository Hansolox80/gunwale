"""The icon of a chosen style in the taskbar of Windows, as a picture.

    python benchmarks/taskbar_icon.py target/debug/gunwale.exe

For each style it starts the program with a clean profile, waits for its window and reads the taskbar from
the screen. The picture is printed as one line, "taskbar:<style>:<PNG in base64>", to be looked at.
"""

import base64
import ctypes
import json
import os
import struct
import subprocess
import sys
import tempfile
import time
import uuid
import zlib
from ctypes import wintypes
from pathlib import Path

from first_paint import Screen, user32, window_of

STYLES = (
    "classic arctic blueprint carbon copper desert duotone forest glass midnight "
    "minimal neon outline paper pixel poster royal sakura storm sunset"
).split()


def png(width, height, bits):
    """A PNG of a picture of the screen, which comes as blue, green, red and one byte more."""
    rgb = bytearray(width * height * 3)
    for colour in range(3):
        rgb[colour::3] = bits[2 - colour :: 4]
    rows = b"".join(b"\0" + rgb[y * width * 3 : (y + 1) * width * 3] for y in range(height))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    head = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")


def taskbar():
    user32.FindWindowW.restype = wintypes.HWND
    bar = user32.FindWindowW("Shell_TrayWnd", None)
    box = wintypes.RECT()
    if not bar or not user32.GetWindowRect(bar, ctypes.byref(box)):
        return None
    width, height = box.right - box.left, box.bottom - box.top
    return width, height, Screen(width, height).read((box.left, box.top, box.right, box.bottom))


def main(program):
    for style in STYLES:
        profile = Path(tempfile.gettempdir()) / f"taskbar-{uuid.uuid4().hex}"
        (profile / "config").mkdir(parents=True)
        config = {"onboardingCompleted": True, "updates": {"autoCheck": False}, "appearance": {"icon": style}}
        (profile / "config" / "config.json").write_text(json.dumps(config))
        process = subprocess.Popen([program], env=os.environ | {"MB_PROFILE_DIR": str(profile)})
        try:
            for _ in range(60):
                if window_of(process):
                    break
                time.sleep(0.5)
            else:
                print(f"taskbar: {style}: no window")
                continue
            time.sleep(6)
            seen = taskbar()
            if not seen:
                print(f"taskbar: {style}: no taskbar on this computer")
                continue
            print(f"taskbar:{style}:{base64.b64encode(png(*seen)).decode()}", flush=True)
        finally:
            subprocess.run(["taskkill", "/T", "/F", "/PID", str(process.pid)], capture_output=True)
            process.wait(timeout=30)
            time.sleep(3)


if __name__ == "__main__":
    main(sys.argv[1])
