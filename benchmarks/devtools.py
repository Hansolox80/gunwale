"""The protocol of the debugging port of WebView2 (`MB_DEBUG_PORT`, debug builds): what the checks of the CI share."""

import base64
import json
import sys
import os
import socket
import struct
import urllib.request

# The console of Windows can't write every letter that a check names.
sys.stdout.reconfigure(encoding="utf-8", errors="replace")


def open_pages(port):
    """The pages that the debugging port names, or why it names none."""
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{port}/json", timeout=2) as answer:
            return json.load(answer)
    except OSError as error:
        return str(error)


def target(port, fits):
    """The first page or worker of the port that `fits`."""
    pages = open_pages(port)
    return None if isinstance(pages, str) else next((p for p in pages if fits(p)), None)


class Page:
    """The protocol of the debugging port, over a WebSocket written by hand: nothing to install."""

    def __init__(self, address):
        host, path = address.removeprefix("ws://").split("/", 1)
        name, port = host.split(":")
        self.socket = socket.create_connection((name, int(port)), 30)
        key = base64.b64encode(os.urandom(16)).decode()
        self.socket.sendall(f"GET /{path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                            f"Sec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n".encode())
        answer = b""
        while b"\r\n\r\n" not in answer:
            answer += self.read(1)
        assert b" 101 " in answer.split(b"\r\n")[0], answer
        self.asked = 0

    def read(self, count):
        data = b""
        while len(data) < count:
            piece = self.socket.recv(count - len(data))
            if not piece:
                raise OSError("the debugging port closed")
            data += piece
        return data

    def message(self):
        text = b""
        while True:
            first, second = self.read(2)
            length = second & 127
            if length > 125:
                length = struct.unpack(">H" if length == 126 else ">Q", self.read(2 if length == 126 else 8))[0]
            payload = self.read(length)
            if first & 15 in (0, 1):
                text += payload
                if first & 128:
                    return json.loads(text)

    def ask(self, method, **params):
        self.asked += 1
        body = json.dumps({"id": self.asked, "method": method, "params": params}).encode()
        size = len(body)
        head = b"\x81" + (bytes([128 | size]) if size < 126 else b"\xfe" + struct.pack(">H", size) if size < 65536
                          else b"\xff" + struct.pack(">Q", size))
        mask = os.urandom(4)
        self.socket.sendall(head + mask + bytes(byte ^ mask[i % 4] for i, byte in enumerate(body)))
        while True:
            answer = self.message()
            if answer.get("id") == self.asked:
                return answer.get("result", {})

    def run(self, script, **more):
        answer = self.ask("Runtime.evaluate", expression=script, returnByValue=True, **more)
        if "exceptionDetails" in answer:
            details = answer["exceptionDetails"]
            return "error: " + details.get("exception", {}).get("description", details.get("text", ""))[:300]
        return answer.get("result", {}).get("value")

    def shown(self, selector):
        """What the engine says that the field shows."""
        root = self.ask("DOM.getDocument")["root"]["nodeId"]
        node = self.ask("DOM.querySelector", nodeId=root, selector=selector)["nodeId"]
        nodes = self.ask("Accessibility.getPartialAXTree", nodeId=node, fetchRelatives=False)["nodes"]
        return nodes[0].get("value", {}).get("value")
