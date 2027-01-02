#!/usr/bin/env bash
# GUI smoke test: opens the packaged Gunwale.app the way a person would,
# proves a window exists, takes a screenshot and quits clean.
# Usage: smoke_test.sh <Gunwale.app> <output-dir>
set -u

APP="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
OUT="$2"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
BIN="$APP/Contents/MacOS/gunwale"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

fail() { echo "SMOKE FAIL: $*" | tee -a "$OUT/smoke.log"; exit 1; }
note() { echo "smoke: $*" | tee -a "$OUT/smoke.log"; }

[ -x "$BIN" ] || fail "binary not found or not executable: $BIN"
codesign --verify --deep --strict "$APP" >>"$OUT/smoke.log" 2>&1 \
  || fail "ad-hoc signature does not verify"
"$BIN" --version >>"$OUT/smoke.log" 2>&1 || fail "--version failed"

# Window list without Accessibility/Screen-Recording permission:
# owner name and bounds are public; only window titles need TCC.
cat > "$WORK/windows.swift" <<'SWIFT'
import CoreGraphics
import Foundation
let pid = Int32(CommandLine.arguments[1]) ?? -1
let opts = CGWindowListOption(arrayLiteral: .optionOnScreenOnly, .excludeDesktopElements)
guard let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] else { exit(2) }
for w in list {
    let ownerPid = (w[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value ?? -1
    guard ownerPid == pid else { continue }
    let layer = (w[kCGWindowLayer as String] as? NSNumber)?.intValue ?? -1
    let b = w[kCGWindowBounds as String] as? [String: Any] ?? [:]
    let width = (b["Width"] as? NSNumber)?.doubleValue ?? 0
    let height = (b["Height"] as? NSNumber)?.doubleValue ?? 0
    print("window layer=\(layer) \(Int(width))x\(Int(height))")
    if layer == 0 && width >= 400 && height >= 300 { exit(0) }
}
exit(1)
SWIFT
swiftc -O -o "$WORK/windows" "$WORK/windows.swift" 2>>"$OUT/smoke.log" \
  || fail "could not build the window-list helper"

# Takes the window by the empty part of the row of tabs, as a person does (#8). Without the right to move
# the mouse (Accessibility) it says so and changes nothing.
cat > "$WORK/drag.swift" <<'SWIFT'
import AppKit
import Foundation
let pid = Int32(CommandLine.arguments[1]) ?? -1
func place() -> CGRect? {
    let opts = CGWindowListOption(arrayLiteral: .optionOnScreenOnly, .excludeDesktopElements)
    let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] ?? []
    for w in list where (w[kCGWindowOwnerPID as String] as? NSNumber)?.int32Value == pid {
        guard let b = w[kCGWindowBounds as String] as? NSDictionary, let r = CGRect(dictionaryRepresentation: b) else { continue }
        if r.width >= 400 && r.height >= 300 { return r }
    }
    return nil
}
func mouse(_ type: CGEventType, _ at: CGPoint) {
    let event = CGEvent(mouseEventSource: nil, mouseType: type, mouseCursorPosition: at, mouseButton: .left)
    if type != .mouseMoved { event?.setIntegerValueField(.mouseEventClickState, value: 1) }
    event?.post(tap: .cghidEventTap)
    usleep(30_000)
}
guard CGPreflightPostEventAccess() else { print("not allowed to move the mouse"); exit(3) }
NSRunningApplication(processIdentifier: pid)?.activate(options: [])
sleep(1)
func windows() -> [(owner: String, at: CGRect)] {
    let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
    return list.compactMap { w in
        guard let b = w[kCGWindowBounds as String] as? NSDictionary, let at = CGRect(dictionaryRepresentation: b) else { return nil }
        return (w[kCGWindowOwnerName as String] as? String ?? "?", at)
    }
}
// Whose window is in front there. The Dock has an empty one over the whole screen.
func owner(at: CGPoint) -> String {
    windows().first { $0.owner != "Dock" && $0.at.contains(at) }?.owner ?? "nobody"
}
// Now and then macOS asks whether the app may look for devices in the local network, because of the name with
// `.local` in the page. The question lies over our window and takes the press, and that name waits for the answer.
// "Allow" is on the right, near the lower edge. Only on GitHub: on a Mac of somebody the answer is theirs.
func question() -> CGRect? { windows().first { $0.owner == "UserNotificationCenter" && $0.at.width >= 200 }?.at }
var answered = "no question of macOS"
if ProcessInfo.processInfo.environment["GITHUB_ACTIONS"] == "true", let asked = question() {
    answered = "a question of macOS stayed at \(asked)"
    for up in stride(from: CGFloat(8), to: 100, by: 8) {
        let allow = CGPoint(x: asked.midX + 59, y: asked.maxY - up)
        mouse(.mouseMoved, allow)
        mouse(.leftMouseDown, allow)
        mouse(.leftMouseUp, allow)
        usleep(500_000)
        if question() == nil { answered = "a question of macOS answered"; break }
    }
    NSRunningApplication(processIdentifier: pid)?.activate(options: [])
    sleep(1)
}
var pressed: [String] = []
// Takes it at a place given from its corner, and says how far it went.
func drag(from: CGPoint, by: CGPoint) -> CGPoint {
    guard let before = place() else { print("no window"); exit(2) }
    let start = CGPoint(x: before.minX + from.x, y: before.minY + from.y)
    pressed.append(owner(at: start))
    mouse(.mouseMoved, start)
    mouse(.leftMouseDown, start)
    for i in 1...20 {
        mouse(.leftMouseDragged, CGPoint(x: start.x + by.x * CGFloat(i) / 20, y: start.y + by.y * CGFloat(i) / 20))
    }
    mouse(.leftMouseUp, CGPoint(x: start.x + by.x, y: start.y + by.y))
    sleep(1)
    guard let after = place() else { print("no window after it"); exit(2) }
    return CGPoint(x: after.minX - before.minX, y: after.minY - before.minY)
}
// A new window fills the screen here, and macOS holds one back at the edges of the screen and at the Dock.
// So its corner makes it smaller, the first drag takes it away from the edges, and the next ones count.
guard let full = place() else { print("no window"); exit(2) }
_ = drag(from: CGPoint(x: full.width - 3, y: full.height - 3), by: CGPoint(x: -300, y: -200))
guard let small = place() else { print("no window"); exit(2) }
let free = drag(from: CGPoint(x: 500, y: 14), by: CGPoint(x: 120, y: 120))
let tabs = drag(from: CGPoint(x: 500, y: 14), by: CGPoint(x: 80, y: -60))
// Between "Reload" and the address, where the page asks for it a few moves later.
let bar = drag(from: CGPoint(x: 104, y: 60), by: CGPoint(x: -60, y: 50))
print("\(Int(small.width))x\(Int(small.height)) after its corner; by the row of tabs: asked for 120,120 and went "
    + "\(Int(free.x)),\(Int(free.y)); asked for 80,-60 and went \(Int(tabs.x)),\(Int(tabs.y)); "
    + "beside the address: asked for -60,50 and went \(Int(bar.x)),\(Int(bar.y)); pressed on: \(pressed.joined(separator: ", ")); \(answered)")
let follows = abs(tabs.x - 80) <= 10 && abs(tabs.y + 60) <= 10 && abs(bar.x + 60) <= 10 && abs(bar.y - 50) <= 10
exit(follows ? 0 : 1)
SWIFT
swiftc -O -o "$WORK/drag" "$WORK/drag.swift" 2>>"$OUT/smoke.log" \
  || fail "could not build the helper that drags the window"

# Hundredths of a second that a process has used of the processor.
used() { ps -o time= -p "$1" | awk -F: '{ t = 0; for (i = 1; i <= NF; i++) t = t * 60 + $i; printf "%d", t * 100 }'; }

# Clean quit: the same path as Cmd+Q, no Automation (TCC) prompt.
cat > "$WORK/quit.swift" <<'SWIFT'
import AppKit
import Foundation
let pid = Int32(CommandLine.arguments[1]) ?? -1
guard let app = NSRunningApplication(processIdentifier: pid) else { exit(2) }
exit(app.terminate() ? 0 : 1)
SWIFT
swiftc -O -o "$WORK/quit" "$WORK/quit.swift" 2>>"$OUT/smoke.log" \
  || fail "could not build the quit helper"

# The programs that macOS offers for a website, and the one that opens it now.
cat > "$WORK/opens.swift" <<'SWIFT'
import AppKit
let app = URL(fileURLWithPath: CommandLine.arguments[1]).standardizedFileURL.path
let site = URL(string: "https://example.com/")!
let offered = NSWorkspace.shared.urlsForApplications(toOpen: site).map { $0.standardizedFileURL.path }
print("offered: \(offered); now: \(NSWorkspace.shared.urlForApplication(toOpen: site)?.path ?? "none")")
exit(offered.contains(app) ? 0 : 1)
SWIFT
swiftc -O -o "$WORK/opens" "$WORK/opens.swift" 2>>"$OUT/smoke.log" \
  || fail "could not build the helper that asks for the programs of a website"

# A local page with colour, so a blank render cannot pass as a new tab.
cat > "$WORK/smoke.html" <<'HTML'
<!doctype html><title>Gunwale smoke</title>
<body style="margin:0;font:48px sans-serif">
<div style="background:#c0392b;color:#fff;padding:40px">Gunwale smoke test</div>
<div style="background:#2471a3;height:300px"></div>
<div style="background:#229954;height:300px"></div>
HTML

# Plain http (#45). The page asks this computer for a picture under several names: macOS has to let the
# ones of a network of one's own through, and nothing else. The names go to the hosts file, so only on GitHub.
NAMES=(smoke smoke.lan smoke.home.arpa smoke.internal smoke.local smoke.localhost)
STOPPED=smoke.example
if [ "${GITHUB_ACTIONS:-}" = true ]; then
  echo "127.0.0.1 ${NAMES[*]} ${STOPPED}" | sudo -n tee -a /etc/hosts >/dev/null || fail "no names in the hosts file"
  python3 - "$WORK/port" >"$OUT/http.log" 2>&1 <<'PY' &
import http.server, sys
class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(204)
        self.end_headers()
    def log_message(self, form, *args):
        print("asked", self.headers.get("Host").rsplit(":", 1)[0], flush=True)
        if self.path.startswith("/link"):
            print("link", self.path, flush=True)
server = http.server.ThreadingHTTPServer(("", 0), Handler)
open(sys.argv[1], "w").write(str(server.server_port))
server.serve_forever()
PY
  HTTP_PID=$!
  trap 'kill "$HTTP_PID"; rm -rf "$WORK"' EXIT
  while [ ! -s "$WORK/port" ]; do sleep 0.2; done
  ADDRESS="$(ipconfig getifaddr en0 || ipconfig getifaddr en1)"
  for name in "${NAMES[@]}" 127.0.0.1 ${ADDRESS} "${STOPPED}"; do
    echo "<img src='http://${name}:$(cat "$WORK/port")/x.png'>" >>"$WORK/smoke.html"
  done
fi

attempt() {
  local n="$1"
  local profile="$WORK/profile-$n"
  mkdir -p "$profile/config"
  # Skip the welcome wizard and the update check: no network in a smoke test.
  cat > "$profile/config/config.json" <<'JSON'
{"onboardingCompleted": true, "updates": {"autoCheck": false, "autoInstall": false}}
JSON
  note "attempt $n: launching with a clean profile"
  MB_PROFILE_DIR="$profile" "$BIN" "file://$WORK/smoke.html" \
    >"$OUT/app-attempt-$n.log" 2>&1 &
  local pid=$!
  echo "$pid" > "$OUT/app.pid"

  local waited=0
  while [ "$waited" -lt 60 ]; do
    if ! kill -0 "$pid" 2>/dev/null; then
      wait "$pid"; note "attempt $n: process exited early (status $?)"
      return 1
    fi
    if "$WORK/windows" "$pid" >>"$OUT/smoke.log" 2>&1; then
      note "attempt $n: window up after ${waited}s"
      break
    fi
    sleep 2; waited=$((waited + 2))
  done
  [ "$waited" -lt 60 ] || { note "attempt $n: no window in 60s"; kill -9 "$pid" 2>/dev/null; return 1; }

  # Let it settle, then prove it is still alive and not a zombie.
  sleep 10
  kill -0 "$pid" 2>/dev/null || { note "attempt $n: died after showing a window"; return 1; }
  ps -o pid,stat,%cpu,rss,etime,comm -p "$pid" >>"$OUT/smoke.log" 2>&1

  /usr/sbin/screencapture -x "$OUT/screenshot-attempt-$n.png" 2>>"$OUT/smoke.log" \
    || note "attempt $n: screencapture failed (evidence only, window check already passed)"

  # Nobody uses it, so it has to come to rest: the lists of the blocker take some seconds in a debug build.
  local before after
  waited=0
  while before="$(used "$pid")"; sleep 5; after="$(used "$pid")"; [ $((after - before)) -gt 25 ]; do
    waited=$((waited + 5))
    [ "$waited" -lt 40 ] || break
  done
  note "rest: 0.$(printf %02d $((after - before))) s of processor time in 5 s, ${waited} s later"
  if [ $((after - before)) -gt 25 ]; then
    sample "$pid" 2 -file "$OUT/busy.txt" >/dev/null 2>&1
    grep -m1 -A60 "^Call graph" "$OUT/busy.txt" | cut -c1-200
  fi

  local moved
  moved="$("$WORK/drag" "$pid" 2>>"$OUT/smoke.log")"
  case $? in
    1) kill -9 "$pid"; fail "the window does not follow the mouse: $moved" ;;
    *) note "drag: $moved" ;;
  esac

  "$WORK/quit" "$pid" >>"$OUT/smoke.log" 2>&1
  waited=0
  while kill -0 "$pid" 2>/dev/null && [ "$waited" -lt 15 ]; do
    sleep 1; waited=$((waited + 1))
  done
  if kill -0 "$pid" 2>/dev/null; then
    note "attempt $n: did not quit in 15s, killing"
    kill -9 "$pid" 2>/dev/null
    return 1
  fi
  wait "$pid" 2>/dev/null
  note "attempt $n: quit clean"
  return 0
}

if ! attempt 1; then
  note "first attempt failed, one retry with a fresh profile"
  attempt 2 || fail "app did not open and quit clean in two attempts"
fi

# A screenshot of a single colour is a blank/black render, not a browser. One that can't be
# converted or read says nothing about the app: the window check has passed already.
SHOT="$(ls "$OUT"/screenshot-attempt-*.png 2>/dev/null | tail -1)"
if [ -n "${SHOT:-}" ]; then
  if sips -s format bmp "$SHOT" --out "$WORK/shot.bmp" >>"$OUT/smoke.log" 2>&1 && [ -s "$WORK/shot.bmp" ]; then
    python3 - "$WORK/shot.bmp" <<'PY' >>"$OUT/smoke.log" 2>&1
import struct, sys
data = open(sys.argv[1], "rb").read()
off = struct.unpack_from("<I", data, 10)[0]
bpp = struct.unpack_from("<H", data, 28)[0] // 8
if data[:2] != b"BM" or bpp < 3:
    sys.exit(f"not a BMP with whole colours: {data[:2]!r}, {bpp} bytes per pixel")
px = data[off:]
step = max(bpp, len(px) // 30000 // bpp * bpp)
samples = [px[i:i+3] for i in range(0, len(px) - bpp + 1, step)]
unique = len(set(samples))
print(f"screenshot: {bpp} bytes per pixel, {len(samples)} samples, {unique} distinct colours")
sys.exit(0 if unique >= 16 else 3)
PY
    case $? in
      0) ;;
      3) fail "screenshot is a single colour (blank render)" ;;
      *) note "the screenshot could not be read (evidence only, window check already passed)" ;;
    esac
  else
    note "sips could not convert the screenshot (evidence only, window check already passed)"
  fi
fi

if [ -n "${HTTP_PID:-}" ]; then
  sort -u "$OUT/http.log"
  for name in "${NAMES[@]}" 127.0.0.1 ${ADDRESS}; do
    grep -qx "asked ${name}" "$OUT/http.log" && note "http://${name} opens" || LOST="${LOST:-} ${name}"
  done
  [ -z "${LOST:-}" ] || fail "macOS stopped http for:${LOST}"
  ! grep -qx "asked ${STOPPED}" "$OUT/http.log" || fail "http://${STOPPED} opens too, and it is no name of a local network"

  # A link of another program while the browser is closed: it comes whole, and in the only tab.
  OFFERED="$("$WORK/opens" "$APP")" || fail "macOS does not offer the app for websites: $OFFERED"
  note "$OFFERED"
  LINK='/link?a=1&b=2%20c&d=(x)*;%2F'
  mkdir -p "$WORK/profile-link/config"
  cp "$WORK"/profile-1/config/config.json "$WORK/profile-link/config/"
  open -n -a "$APP" --env "MB_PROFILE_DIR=$WORK/profile-link" "http://smoke.lan:$(cat "$WORK/port")${LINK}#part"
  for _ in $(seq 30); do grep -qFx "link ${LINK}" "$OUT/http.log" && break; sleep 1; done
  LINKED="$(pgrep -nf "$BIN")"
  grep -qFx "link ${LINK}" "$OUT/http.log" || { kill -9 "$LINKED"; fail "a link of another program did not come whole: $(grep '^link' "$OUT/http.log")"; }
  sleep 3
  "$WORK/quit" "$LINKED" >>"$OUT/smoke.log" 2>&1
  for _ in $(seq 15); do kill -0 "$LINKED" 2>/dev/null || break; sleep 1; done
  TABS="$(python3 -c 'import json, sys; print(*(t["url"] for t in json.load(open(sys.argv[1]))["tabs"]))' "$WORK/profile-link/config/session.json")"
  note "tabs after a link of another program: ${TABS}"
  [ "$TABS" = "http://smoke.lan:$(cat "$WORK/port")${LINK}#part" ] || fail "a link of another program left other tabs"
fi

# Crash reports from this run are a failure even if a retry passed.
CRASHES="$(find "$HOME/Library/Logs/DiagnosticReports" -iname 'gunwale*' -newer "$WORK/smoke.html" 2>/dev/null)"
if [ -n "$CRASHES" ]; then
  echo "$CRASHES" | while read -r f; do cp "$f" "$OUT/" 2>/dev/null; done
  fail "crash report written during the smoke test (see artifact)"
fi

note "PASS: Gunwale.app opened, showed a window, rendered and quit clean"
