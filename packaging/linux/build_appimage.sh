#!/usr/bin/env bash
# Build a reproducible Linux AppImage for mBrowser.
#
# Usage:
#   packaging/linux/build_appimage.sh [--binary PATH] [--version VER] [--arch ARCH] [--out-dir DIR]

set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/../.." && pwd)"

BINARY="${REPO_ROOT}/target/release/mbrowser"
VERSION=""
ARCH="$(uname -m)"
OUT_DIR="${REPO_ROOT}/dist"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary)  BINARY="$2"; shift 2 ;;
    --version) VERSION="$2"; shift 2 ;;
    --arch)    ARCH="$2"; shift 2 ;;
    --out-dir) OUT_DIR="$2"; shift 2 ;;
    -h|--help)
      echo "Usage: $0 [--binary PATH] [--version VER] [--arch ARCH] [--out-dir DIR]"
      exit 0
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 1
      ;;
  esac
done

if [[ ! -f "${BINARY}" ]]; then
  echo "Error: release binary not found at ${BINARY}" >&2
  exit 1
fi

if [[ -z "${VERSION}" ]]; then
  VERSION="$(sed -nE 's/^[[:space:]]*version[[:space:]]*=[[:space:]]*"([^"]+)".*/\1/p' "${REPO_ROOT}/Cargo.toml" | head -n 1)"
fi
VERSION="${VERSION#v}"
if [[ -z "${VERSION}" ]]; then
  echo "Error: could not determine package version" >&2
  exit 1
fi

mkdir -p "${OUT_DIR}"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "${WORK_DIR}"' EXIT

APPDIR="${WORK_DIR}/mBrowser.AppDir"
install_hicolor_icons() {
  local icon_root="$1"
  local src_256="${REPO_ROOT}/assets/icons/mbrowser.png"
  local src_32="${REPO_ROOT}/assets/icons/mbrowser-32.png"
  local src_svg="${REPO_ROOT}/assets/icons/mbrowser.svg"

  install -d -m 0755 \
    "${icon_root}/32x32/apps" \
    "${icon_root}/256x256/apps" \
    "${icon_root}/scalable/apps"

  install -m 0644 "${src_32}" "${icon_root}/32x32/apps/mbrowser.png"
  install -m 0644 "${src_256}" "${icon_root}/256x256/apps/mbrowser.png"
  install -m 0644 "${src_svg}" "${icon_root}/scalable/apps/mbrowser.svg"

  local size dest_dir dest
  for size in 16 48 128; do
    dest_dir="${icon_root}/${size}x${size}/apps"
    dest="${dest_dir}/mbrowser.png"
    if command -v python3 >/dev/null 2>&1 && python3 -c "import PIL" >/dev/null 2>&1; then
      install -d -m 0755 "${dest_dir}"
      if python3 - "${src_256}" "${dest}" "${size}" <<'PYEOF'
import sys
from PIL import Image
src, dst, size = sys.argv[1], sys.argv[2], int(sys.argv[3])
with Image.open(src) as img:
    resample = getattr(Image, "Resampling", Image).LANCZOS
    img.convert("RGBA").resize((size, size), resample).save(dst, format="PNG")
PYEOF
      then
        chmod 0644 "${dest}"
      else
        rm -f "${dest}"
        rmdir "${dest_dir}" "${icon_root}/${size}x${size}" 2>/dev/null || true
      fi
    elif command -v magick >/dev/null 2>&1; then
      install -d -m 0755 "${dest_dir}"
      if magick "${src_256}" -resize "${size}x${size}" "${dest}"; then
        chmod 0644 "${dest}"
      else
        rm -f "${dest}"
        rmdir "${dest_dir}" "${icon_root}/${size}x${size}" 2>/dev/null || true
      fi
    elif command -v convert >/dev/null 2>&1; then
      install -d -m 0755 "${dest_dir}"
      if convert "${src_256}" -resize "${size}x${size}" "${dest}"; then
        chmod 0644 "${dest}"
      else
        rm -f "${dest}"
        rmdir "${dest_dir}" "${icon_root}/${size}x${size}" 2>/dev/null || true
      fi
    fi
  done
}

install -d -m 0755 \
  "${APPDIR}/usr/bin" \
  "${APPDIR}/usr/share/applications" \
  "${APPDIR}/usr/share/licenses/mbrowser"

install -m 0755 "${BINARY}" "${APPDIR}/usr/bin/mbrowser"
install -m 0644 "${SCRIPT_DIR}/mbrowser.desktop" "${APPDIR}/usr/share/applications/mbrowser.desktop"
install_hicolor_icons "${APPDIR}/usr/share/icons/hicolor"
install -m 0644 "${REPO_ROOT}/LICENSE" "${APPDIR}/usr/share/licenses/mbrowser/LICENSE"

# Required top-level AppDir entry points
install -m 0644 "${SCRIPT_DIR}/mbrowser.desktop" "${APPDIR}/mbrowser.desktop"
install -m 0644 "${REPO_ROOT}/assets/icons/mbrowser.png" "${APPDIR}/mbrowser.png"
ln -sf "mbrowser.png" "${APPDIR}/.DirIcon"

cat > "${APPDIR}/AppRun" <<'EOF'
#!/usr/bin/env sh
set -eu
HERE="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
export PATH="${HERE}/usr/bin:${PATH}"
export XDG_DATA_DIRS="${HERE}/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec "${HERE}/usr/bin/mbrowser" "$@"
EOF
chmod 0755 "${APPDIR}/AppRun"

# Locate or download appimagetool
APPIMAGETOOL=""
if command -v appimagetool >/dev/null 2>&1; then
  APPIMAGETOOL="$(command -v appimagetool)"
else
  TOOL_URL="https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-${ARCH}.AppImage"
  APPIMAGETOOL="${WORK_DIR}/appimagetool-${ARCH}.AppImage"
  echo "Downloading appimagetool from ${TOOL_URL}..."
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL -o "${APPIMAGETOOL}" "${TOOL_URL}"
  elif command -v wget >/dev/null 2>&1; then
    wget -q -O "${APPIMAGETOOL}" "${TOOL_URL}"
  else
    echo "Error: appimagetool not installed and neither curl nor wget is available" >&2
    exit 1
  fi
  chmod +x "${APPIMAGETOOL}"
fi

OUT_FILE="${OUT_DIR}/mBrowser-v${VERSION}-linux-${ARCH}.AppImage"

# APPIMAGE_EXTRACT_AND_RUN=1 avoids requiring FUSE2 inside CI containers/runners
ARCH="${ARCH}" APPIMAGE_EXTRACT_AND_RUN=1 "${APPIMAGETOOL}" --no-appstream "${APPDIR}" "${OUT_FILE}"
chmod +x "${OUT_FILE}"

echo "Created AppImage: ${OUT_FILE}"
