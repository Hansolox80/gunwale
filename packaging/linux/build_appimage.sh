#!/usr/bin/env bash
# Build a reproducible Linux AppImage for Gunwale.
#
# Usage:
#   packaging/linux/build_appimage.sh [--binary PATH] [--version VER] [--arch ARCH] [--out-dir DIR]

set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/../.." && pwd)"

BINARY="${REPO_ROOT}/target/release/gunwale"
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

APPDIR="${WORK_DIR}/Gunwale.AppDir"
install_hicolor_icons() {
  local icon_root="$1"
  local src_256="${REPO_ROOT}/assets/icons/gunwale-256.png"
  local src_128="${REPO_ROOT}/assets/icons/gunwale-128.png"
  local src_48="${REPO_ROOT}/assets/icons/gunwale-48.png"
  local src_32="${REPO_ROOT}/assets/icons/logo-32.png"

  install -d -m 0755 \
    "${icon_root}/32x32/apps" \
    "${icon_root}/48x48/apps" \
    "${icon_root}/128x128/apps" \
    "${icon_root}/256x256/apps"

  install -m 0644 "${src_32}" "${icon_root}/32x32/apps/gunwale.png"
  install -m 0644 "${src_48}" "${icon_root}/48x48/apps/gunwale.png"
  install -m 0644 "${src_128}" "${icon_root}/128x128/apps/gunwale.png"
  install -m 0644 "${src_256}" "${icon_root}/256x256/apps/gunwale.png"

  local dest_dir dest
  dest_dir="${icon_root}/16x16/apps"
  dest="${dest_dir}/gunwale.png"
  if command -v python3 >/dev/null 2>&1 && python3 -c "import PIL" >/dev/null 2>&1; then
    install -d -m 0755 "${dest_dir}"
    if python3 - "${src_256}" "${dest}" 16 <<'PYEOF'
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
      rmdir "${dest_dir}" "${icon_root}/16x16" 2>/dev/null || true
    fi
  elif command -v magick >/dev/null 2>&1; then
    install -d -m 0755 "${dest_dir}"
    if magick "${src_256}" -resize 16x16 "${dest}"; then
      chmod 0644 "${dest}"
    else
      rm -f "${dest}"
      rmdir "${dest_dir}" "${icon_root}/16x16" 2>/dev/null || true
    fi
  elif command -v convert >/dev/null 2>&1; then
    install -d -m 0755 "${dest_dir}"
    if convert "${src_256}" -resize 16x16 "${dest}"; then
      chmod 0644 "${dest}"
    else
      rm -f "${dest}"
      rmdir "${dest_dir}" "${icon_root}/16x16" 2>/dev/null || true
    fi
  fi
}

install -d -m 0755 \
  "${APPDIR}/usr/bin" \
  "${APPDIR}/usr/share/applications" \
  "${APPDIR}/usr/share/licenses/gunwale"

install -m 0755 "${BINARY}" "${APPDIR}/usr/bin/gunwale"
install -m 0644 "${SCRIPT_DIR}/gunwale.desktop" "${APPDIR}/usr/share/applications/gunwale.desktop"
install_hicolor_icons "${APPDIR}/usr/share/icons/hicolor"
install -m 0644 "${REPO_ROOT}/LICENSE" "${APPDIR}/usr/share/licenses/gunwale/LICENSE"
install -m 0644 "${REPO_ROOT}/THIRD-PARTY-NOTICES.md" "${APPDIR}/usr/share/licenses/gunwale/THIRD-PARTY-NOTICES.md"

# Required top-level AppDir entry points
install -m 0644 "${SCRIPT_DIR}/gunwale.desktop" "${APPDIR}/gunwale.desktop"
install -m 0644 "${REPO_ROOT}/assets/icons/gunwale-256.png" "${APPDIR}/gunwale.png"
ln -sf "gunwale.png" "${APPDIR}/.DirIcon"

cat > "${APPDIR}/AppRun" <<'EOF'
#!/usr/bin/env sh
set -eu
HERE="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
export PATH="${HERE}/usr/bin:${PATH}"
export XDG_DATA_DIRS="${HERE}/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
exec "${HERE}/usr/bin/gunwale" "$@"
EOF
chmod 0755 "${APPDIR}/AppRun"

# Pin both AppImage components and verify their published SHA-256 digests before use.
# appimagetool 1.9.1: https://github.com/AppImage/appimagetool/releases/tag/1.9.1
# type2-runtime 20251108: https://github.com/AppImage/type2-runtime/releases/tag/20251108
APPIMAGETOOL_VERSION="1.9.1"
RUNTIME_VERSION="20251108"
case "${ARCH}" in
  x86_64)
    TOOL_SHA256="ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0"
    RUNTIME_SHA256="2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d"
    ;;
  aarch64)
    TOOL_SHA256="f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158"
    RUNTIME_SHA256="00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444"
    ;;
  *)
    echo "Error: unsupported AppImage architecture: ${ARCH}" >&2
    exit 1
    ;;
esac

command -v sha256sum >/dev/null 2>&1 || {
  echo "Error: sha256sum is required to verify AppImage build tools" >&2
  exit 1
}

download_verified() {
  local url="$1" output="$2" expected_sha256="$3"
  echo "Downloading ${url}..."
  if command -v curl >/dev/null 2>&1; then
    curl --fail --location --silent --show-error \
      --retry 3 --retry-all-errors --connect-timeout 20 --max-time 180 \
      --output "${output}" "${url}"
  elif command -v wget >/dev/null 2>&1; then
    wget --quiet --tries=4 --timeout=30 --output-document="${output}" "${url}"
  else
    echo "Error: curl or wget is required to download AppImage build tools" >&2
    return 1
  fi
  if ! printf '%s  %s\n' "${expected_sha256}" "${output}" | sha256sum --check --status; then
    echo "Error: SHA-256 verification failed for ${url}" >&2
    rm -f "${output}"
    return 1
  fi
}

APPIMAGETOOL="${WORK_DIR}/appimagetool-${APPIMAGETOOL_VERSION}-${ARCH}.AppImage"
RUNTIME_FILE="${WORK_DIR}/runtime-${RUNTIME_VERSION}-${ARCH}"
TOOL_URL="https://github.com/AppImage/appimagetool/releases/download/${APPIMAGETOOL_VERSION}/appimagetool-${ARCH}.AppImage"
RUNTIME_URL="https://github.com/AppImage/type2-runtime/releases/download/${RUNTIME_VERSION}/runtime-${ARCH}"

download_verified "${TOOL_URL}" "${APPIMAGETOOL}" "${TOOL_SHA256}"
chmod 0755 "${APPIMAGETOOL}"
download_verified "${RUNTIME_URL}" "${RUNTIME_FILE}" "${RUNTIME_SHA256}"

OUT_FILE="${OUT_DIR}/Gunwale-v${VERSION}-linux-${ARCH}.AppImage"

# Supply the pinned runtime explicitly so appimagetool never fetches a moving runtime.
# APPIMAGE_EXTRACT_AND_RUN=1 avoids requiring FUSE2 inside CI containers/runners.
ARCH="${ARCH}" APPIMAGE_EXTRACT_AND_RUN=1 "${APPIMAGETOOL}" \
  --no-appstream --runtime-file "${RUNTIME_FILE}" "${APPDIR}" "${OUT_FILE}"
chmod +x "${OUT_FILE}"

echo "Created AppImage: ${OUT_FILE}"
