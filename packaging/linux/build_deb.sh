#!/usr/bin/env bash
# Build a reproducible Debian (.deb) package for Gunwale.
#
# Usage:
#   packaging/linux/build_deb.sh [--binary PATH] [--version VER] [--arch ARCH] [--out-dir DIR]

set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/../.." && pwd)"

BINARY="${REPO_ROOT}/target/release/gunwale"
VERSION=""
ARCH=""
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

if [[ -z "${ARCH}" ]]; then
  if command -v dpkg >/dev/null 2>&1; then
    ARCH="$(dpkg --print-architecture)"
  else
    case "$(uname -m)" in
      x86_64)  ARCH="amd64" ;;
      aarch64) ARCH="arm64" ;;
      *)       ARCH="$(uname -m)" ;;
    esac
  fi
fi

command -v dpkg-deb >/dev/null 2>&1 || {
  echo "Error: dpkg-deb is required to build .deb packages" >&2
  exit 1
}

mkdir -p "${OUT_DIR}"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "${WORK_DIR}"' EXIT

PKG_DIR="${WORK_DIR}/gunwale_${VERSION}_${ARCH}"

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
  "${PKG_DIR}/DEBIAN" \
  "${PKG_DIR}/usr/bin" \
  "${PKG_DIR}/usr/share/applications" \
  "${PKG_DIR}/usr/share/doc/gunwale"

install -m 0755 "${BINARY}" "${PKG_DIR}/usr/bin/gunwale"
install -m 0644 "${SCRIPT_DIR}/gunwale.desktop" "${PKG_DIR}/usr/share/applications/gunwale.desktop"
install_hicolor_icons "${PKG_DIR}/usr/share/icons/hicolor"
install -m 0644 "${REPO_ROOT}/LICENSE" "${PKG_DIR}/usr/share/doc/gunwale/copyright"
install -m 0644 "${REPO_ROOT}/THIRD-PARTY-NOTICES.md" "${PKG_DIR}/usr/share/doc/gunwale/THIRD-PARTY-NOTICES.md"

INSTALLED_SIZE="$(du -sk "${PKG_DIR}/usr" | awk '{print $1}')"

cat > "${PKG_DIR}/DEBIAN/control" <<EOF
Package: gunwale
Version: ${VERSION}
Section: web
Priority: optional
Architecture: ${ARCH}
Maintainer: Gunwale Contributors <https://github.com/Hansolox80/gunwale>
Homepage: https://github.com/Hansolox80/gunwale
Depends: libwebkit2gtk-4.1-0, libgtk-3-0, libsoup-3.0-0, gstreamer1.0-libav
Provides: www-browser, x-www-browser
Installed-Size: ${INSTALLED_SIZE}
Description: Lightweight, minimalist desktop web browser
 Gunwale is a fast, low-memory desktop web browser written in Rust
 using the operating system's native WebKitGTK engine.
EOF
chmod 0644 "${PKG_DIR}/DEBIAN/control"

cat > "${PKG_DIR}/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
EOF
chmod 0755 "${PKG_DIR}/DEBIAN/postinst"

cat > "${PKG_DIR}/DEBIAN/postrm" <<'EOF'
#!/bin/sh
set -e
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database -q /usr/share/applications || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
  gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || true
fi
EOF
chmod 0755 "${PKG_DIR}/DEBIAN/postrm"

# Normalize timestamps when SOURCE_DATE_EPOCH is provided for reproducibility
if [[ -n "${SOURCE_DATE_EPOCH:-}" ]]; then
  find "${PKG_DIR}" -exec touch -h -d "@${SOURCE_DATE_EPOCH}" {} +
fi

OUT_FILE="${OUT_DIR}/gunwale_${VERSION}_${ARCH}.deb"
if dpkg-deb --help 2>&1 | grep -q -- '--root-owner-group'; then
  dpkg-deb --root-owner-group --build "${PKG_DIR}" "${OUT_FILE}"
else
  dpkg-deb --build "${PKG_DIR}" "${OUT_FILE}"
fi

echo "Created Debian package: ${OUT_FILE}"
