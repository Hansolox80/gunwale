#!/usr/bin/env bash
# Opens an AppImage as a person would, on a fresh system (in a container, as root).
#
# Usage: try_appimage.sh FILE.AppImage OUT_DIR
#
# Without the web engine it has to say what to install, in the language of the person. That command is
# run here, and then the program has to start. On Arch and its relatives a page is opened too: the page
# itself asks for /drawn once it is on the screen.

set -uo pipefail

FILE="$1"
OUT="$2"
TRY="$(mktemp -d)"
FAILED=0
chmod 755 "${TRY}"
say() { printf '\n=== %s\n' "$*"; }
# check NAME COMMAND...
check() {
  local name="$1"
  shift
  if "$@"; then echo "ok - ${name}"; else echo "FAILED - ${name}"; FAILED=1; fi
}

grep PRETTY_NAME /etc/os-release
ldd --version 2>&1 | head -n 1
useradd -m person 2>/dev/null
install -m 0755 "${FILE}" "${TRY}/Gunwale.AppImage"
(cd "${TRY}" && ./Gunwale.AppImage --appimage-extract >/dev/null 2>&1)
chmod -R a+rX "${TRY}"
RUN="${TRY}/squashfs-root/AppRun"

# On Arch, where the rest of the test runs.
install_packages() {
  pacman -Syu --noconfirm --needed "$@" >>"${OUT}/packages.log" 2>&1 || { tail -n 20 "${OUT}/packages.log"; return 1; }
}

say "Without the engine"
"${RUN}" --version >"${OUT}/bare.log" 2>&1
CODE=$?
cat "${OUT}/bare.log"
check "it ends at once, as a program that can't start (${CODE})" test "${CODE}" = 127
ldd "${TRY}/squashfs-root/usr/bin/gunwale" 2>&1 | grep 'version'
if grep -q GLIBC_ "${OUT}/bare.log"; then
  echo "result: this system is too old for the file"
  exit "${FAILED}"
fi
for language in en_US pt_BR fr_FR ru_RU tr_TR hi_IN; do LANG="${language}.UTF-8" "${RUN}" 2>&1 | head -n 1; done | tee "${OUT}/languages.log"
check "in six languages" test "$(sort -u "${OUT}/languages.log" | wc -l)" = 6
COMMAND="$(sed -n 's/^    sudo //p' "${OUT}/bare.log")"
check "it says what to run" test -n "${COMMAND}"

if command -v pacman >/dev/null; then
  install_packages xorg-server-xvfb xorg-xmessage imagemagick dbus python ttf-dejavu
  Xvfb :99 -screen 0 1280x860x24 >/dev/null 2>&1 &
  sleep 2
  export DISPLAY=:99

  # window TOOL DESKTOP: what a person sees who opens the file with a click.
  window() {
    runuser -u person -- env HOME=/home/person XDG_RUNTIME_DIR="${TRY}" XDG_CURRENT_DESKTOP="$2" \
      dbus-run-session -- sh -c '"$0"; sleep 9' "${RUN}" >"${OUT}/window-$1.log" 2>&1 &
    sleep 7
    import -window root "${OUT}/window-$1.png"
    check "a window says it ($1)" pgrep -x "$1"
    pkill -x "$1"
    wait $!
  }
  say "Without the engine, opened with a click"
  chown person "${TRY}"
  window xmessage none
  if grep -q cachyos /etc/os-release; then
    install_packages kdialog && window kdialog KDE
  else
    install_packages zenity && window zenity GNOME
  fi
fi

say "With what the message says: ${COMMAND}"
case "${COMMAND}" in
  pacman*) TRIED="pacman -Sy >/dev/null; ${COMMAND} --noconfirm" ;;
  zypper*) TRIED="zypper --non-interactive ${COMMAND#zypper }" ;;
  apt*) TRIED="apt-get update; DEBIAN_FRONTEND=noninteractive ${COMMAND} -y" ;;
  *) TRIED="${COMMAND} -y" ;;
esac
check "the command works" sh -c "{ ${TRIED}; } >>'${OUT}/packages.log' 2>&1 || { tail -n 15 '${OUT}/packages.log'; false; }"
"${RUN}" --version 2>&1 | tee "${OUT}/version.log"
check "the program starts" grep -qE '^Gunwale [0-9]+\.[0-9]+\.[0-9]+' "${OUT}/version.log"
echo "The look at the libraries takes:"
time (LC_ALL=C ldd "${TRY}/squashfs-root/usr/bin/gunwale" >/dev/null)
if ! command -v pacman >/dev/null; then exit "${FAILED}"; fi

cat >"${TRY}/server.py" <<'PY'
import http.server, io, wave
PAGE = b"""<!doctype html><title>Sail</title><body style="margin:0;background:#ff00ff"><h1>Sail</h1>
<script>requestAnimationFrame(() => requestAnimationFrame(() => fetch('/drawn')))</script>"""
SOUND = io.BytesIO()
with wave.open(SOUND, "wb") as wav:
    wav.setparams((1, 2, 8000, 0, "NONE", "")); wav.writeframes(bytes(16000))
class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        kind, body = {"/sound": ("text/html", b'<title>Bell</title><audio src="/bell.wav" autoplay></audio>'),
                      "/bell.wav": ("audio/wav", SOUND.getvalue())}.get(self.path, ("text/html", PAGE))
        self.send_response(200); self.send_header("Content-Type", kind); self.send_header("Content-Length", str(len(body)))
        self.end_headers(); self.wfile.write(body)
    def log_message(self, form, *args): print(self.path, self.headers.get("User-Agent"), flush=True)
http.server.ThreadingHTTPServer(("127.0.0.1", 8000), Handler).serve_forever()
PY
python3 "${TRY}/server.py" >>"${OUT}/server.log" 2>&1 &

# open_page NAME ADDRESS COMMAND...
open_page() {
  local name="$1" address="$2"
  shift 2
  local profile="${TRY}/profile-${name}"
  mkdir -p "${profile}/config"
  echo '{"onboardingCompleted":true,"language":"en","updates":{"autoCheck":false}}' >"${profile}/config/config.json"
  chown -R person "${profile}"
  : >"${OUT}/server.log"
  (sleep 25; import -window root "${OUT}/${name}.png") &
  runuser -u person -- env HOME=/home/person XDG_RUNTIME_DIR="${TRY}" DISPLAY="${DISPLAY}" MB_PROFILE_DIR="${profile}" \
    RUST_LOG=gunwale=info "$@" timeout --kill-after=5 32 "${TRY}/Gunwale.AppImage" "${address}" >"${OUT}/${name}.log" 2>&1
  wait $! 2>/dev/null
  tail -n 12 "${OUT}/${name}.log" | cut -c1-300
  python3 - "${profile}" <<'PY'
import glob, sqlite3, sys
for path in glob.glob(sys.argv[1] + "/**/storage.sqlite3", recursive=True):
    print("history:", sqlite3.connect(path).execute("SELECT url, title FROM history").fetchall())
PY
}
drawn() { grep -q '^/drawn' "${OUT}/server.log"; }

say "A page of this computer, mounted (as a double click does)"
if ! command -v fusermount3 >/dev/null && ! command -v fusermount >/dev/null; then
  echo "Without fusermount:"
  open_page mounted-without-fuse http://127.0.0.1:8000/page
  install_packages fuse3
  echo "With fuse3:"
fi
open_page mounted http://127.0.0.1:8000/page
check "the page is drawn" drawn
say "The same, extracted"
open_page extracted http://127.0.0.1:8000/page APPIMAGE_EXTRACT_AND_RUN=1
check "the page is drawn" drawn
say "Again and again: the first picture of a page must not get lost"
for round in 1 2 3 4 5 6 7 8; do
  profile="${TRY}/profile-again-${round}"
  cp -r "${TRY}/profile-extracted" "${profile}" && chown -R person "${profile}"
  : >"${OUT}/server.log"
  runuser -u person -- env HOME=/home/person XDG_RUNTIME_DIR="${TRY}" DISPLAY="${DISPLAY}" MB_PROFILE_DIR="${profile}" \
    timeout --kill-after=3 5 "${RUN}" http://127.0.0.1:8000/page >"${OUT}/again-${round}.log" 2>&1
  check "the page is drawn (${round})" drawn
done
say "A page with HTTPS"
open_page https https://example.com/ APPIMAGE_EXTRACT_AND_RUN=1 | tee "${OUT}/https.txt"
check "it is in the history with its title" grep -q "Example Domain" "${OUT}/https.txt"
page_stays() { grep -q "starting" "$1" && ! grep -q "the process of a page ended" "$1"; }
say "A page with sound"
open_page sound http://127.0.0.1:8000/sound APPIMAGE_EXTRACT_AND_RUN=1
check "the page stays open" page_stays "${OUT}/sound.log"
say "Sites that ask a lot of the engine"
for site in www.youtube.com en.wikipedia.org; do
  open_page "${site}" "https://${site}/" APPIMAGE_EXTRACT_AND_RUN=1
  check "the page stays open (${site})" page_stays "${OUT}/${site}.log"
done
say "What the engine calls the way around a broken graphics driver"
grep -aoh 'WEBKIT_[A-Z_]*DMABUF[A-Z_]*' /usr/lib/libwebkit2gtk-4.1.so.0 | sort -u
exit "${FAILED}"
