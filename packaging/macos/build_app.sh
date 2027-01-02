#!/usr/bin/env bash
# Build a macOS Gunwale.app bundle (plus zipped archive and optional .dmg).
#
# Usage:
#   packaging/macos/build_app.sh [--binary PATH] [--version VER] [--arch ARCH] [--out-dir DIR] [--dmg]

set -euo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd -- "${SCRIPT_DIR}/../.." && pwd)"

BINARY="${REPO_ROOT}/target/release/gunwale"
VERSION=""
ARCH="$(uname -m)"
OUT_DIR="${REPO_ROOT}/dist"
CREATE_DMG=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --binary)  BINARY="$2"; shift 2 ;;
    --version) VERSION="$2"; shift 2 ;;
    --arch)    ARCH="$2"; shift 2 ;;
    --out-dir) OUT_DIR="$2"; shift 2 ;;
    --dmg)     CREATE_DMG=1; shift ;;
    -h|--help)
      echo "Usage: $0 [--binary PATH] [--version VER] [--arch ARCH] [--out-dir DIR] [--dmg]"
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
OUT_DIR="$(cd -- "${OUT_DIR}" && pwd)"

WORK_DIR="$(mktemp -d)"
trap 'rm -rf "${WORK_DIR}"' EXIT

APP_NAME="Gunwale"
APP_BUNDLE="${WORK_DIR}/${APP_NAME}.app"
CONTENTS_DIR="${APP_BUNDLE}/Contents"
MACOS_DIR="${CONTENTS_DIR}/MacOS"
RESOURCES_DIR="${CONTENTS_DIR}/Resources"

mkdir -p "${MACOS_DIR}" "${RESOURCES_DIR}"

install -m 0755 "${BINARY}" "${MACOS_DIR}/gunwale"
install -m 0644 "${REPO_ROOT}/LICENSE" "${RESOURCES_DIR}/LICENSE"
install -m 0644 "${REPO_ROOT}/THIRD-PARTY-NOTICES.md" "${RESOURCES_DIR}/THIRD-PARTY-NOTICES.md"

# Generate .icns via iconutil + sips on macOS; fall back to PNG elsewhere
ICON_ENTRY="gunwale.png"
SRC_PNG="${REPO_ROOT}/assets/icons/gunwale-256.png"
SRC_PNG_128="${REPO_ROOT}/assets/icons/gunwale-128.png"
SRC_PNG_64="${REPO_ROOT}/assets/icons/logo-64.png"
SRC_PNG_32="${REPO_ROOT}/assets/icons/logo-32.png"

if command -v iconutil >/dev/null 2>&1 && command -v sips >/dev/null 2>&1; then
  ICONSET_DIR="${WORK_DIR}/gunwale.iconset"
  mkdir -p "${ICONSET_DIR}"

  sips -z 16 16     "${SRC_PNG}" --out "${ICONSET_DIR}/icon_16x16.png"      >/dev/null
  cp "${SRC_PNG_32}"                   "${ICONSET_DIR}/icon_16x16@2x.png"
  cp "${SRC_PNG_32}"                   "${ICONSET_DIR}/icon_32x32.png"
  cp "${SRC_PNG_64}"                   "${ICONSET_DIR}/icon_32x32@2x.png"
  cp "${SRC_PNG_128}"                  "${ICONSET_DIR}/icon_128x128.png"
  cp "${SRC_PNG}"                      "${ICONSET_DIR}/icon_128x128@2x.png"
  cp "${SRC_PNG}"                      "${ICONSET_DIR}/icon_256x256.png"
  sips -z 512 512   "${SRC_PNG}" --out "${ICONSET_DIR}/icon_256x256@2x.png" >/dev/null
  sips -z 512 512   "${SRC_PNG}" --out "${ICONSET_DIR}/icon_512x512.png"    >/dev/null
  sips -z 1024 1024 "${SRC_PNG}" --out "${ICONSET_DIR}/icon_512x512@2x.png" >/dev/null

  iconutil -c icns "${ICONSET_DIR}" -o "${RESOURCES_DIR}/gunwale.icns"
  ICON_ENTRY="gunwale.icns"
else
  install -m 0644 "${SRC_PNG}" "${RESOURCES_DIR}/gunwale.png"
fi

# macOS stops http:// in every program that doesn't say otherwise. It stays so for the internet; what is
# opened are the names that only exist in a network of one's own: those without a dot and .local (the
# first key), and the endings that nobody can register (not in https://data.iana.org/TLD).
LOCAL_NAMES=""
for name in corp home home.arpa internal intranet lan localdomain localhost private; do
  LOCAL_NAMES+="<key>${name}</key><dict><key>NSIncludesSubdomains</key><true/>"
  LOCAL_NAMES+="<key>NSExceptionAllowsInsecureHTTPLoads</key><true/></dict>"
done

cat > "${CONTENTS_DIR}/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>Gunwale</string>
  <key>CFBundleExecutable</key>
  <string>gunwale</string>
  <key>CFBundleIconFile</key>
  <string>${ICON_ENTRY}</string>
  <key>CFBundleIdentifier</key>
  <string>dev.gunwale.Browser</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>Gunwale</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.productivity</string>
  <key>LSMinimumSystemVersion</key>
  <string>12.0</string>
  <key>NSAppTransportSecurity</key>
  <dict>
    <key>NSAllowsLocalNetworking</key>
    <true/>
    <key>NSExceptionDomains</key>
    <dict>${LOCAL_NAMES}</dict>
  </dict>
  <key>NSCameraUsageDescription</key>
  <string>Websites you allow can use the camera.</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSMicrophoneUsageDescription</key>
  <string>Websites you allow can use the microphone.</string>
  <key>NSRequiresAquaSystemAppearance</key>
  <false/>
  <key>NSSupportsAutomaticGraphicsSwitching</key>
  <true/>
  <key>CFBundleURLTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeRole</key>
      <string>Viewer</string>
      <key>CFBundleURLName</key>
      <string>Web site URL</string>
      <key>CFBundleURLSchemes</key>
      <array>
        <string>http</string>
        <string>https</string>
      </array>
    </dict>
    <dict>
      <key>CFBundleTypeRole</key>
      <string>Viewer</string>
      <key>CFBundleURLName</key>
      <string>dev.gunwale.Browser</string>
      <key>CFBundleURLSchemes</key>
      <array>
        <string>gunwale</string>
      </array>
    </dict>
  </array>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key>
      <string>HTML Document</string>
      <key>CFBundleTypeRole</key>
      <string>Viewer</string>
      <key>LSItemContentTypes</key>
      <array>
        <string>public.html</string>
        <string>public.xhtml</string>
      </array>
    </dict>
  </array>
</dict>
</plist>
EOF

# What macOS shows when it asks for the camera or the microphone, per language.
# Without these texts it refuses both, for every site.
usage_texts() {
  mkdir -p "${RESOURCES_DIR}/$1.lproj"
  cat > "${RESOURCES_DIR}/$1.lproj/InfoPlist.strings" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>NSCameraUsageDescription</key>
  <string>$2</string>
  <key>NSMicrophoneUsageDescription</key>
  <string>$3</string>
</dict>
</plist>
EOF
}
usage_texts en "Websites you allow can use the camera." "Websites you allow can use the microphone."
usage_texts pt-BR "Os sites que você permitir podem usar a câmera." "Os sites que você permitir podem usar o microfone."
usage_texts fr "Les sites que vous autorisez peuvent utiliser la caméra." "Les sites que vous autorisez peuvent utiliser le micro."
usage_texts ru "Сайты, которым вы разрешите, смогут использовать камеру." "Сайты, которым вы разрешите, смогут использовать микрофон."
usage_texts tr "İzin verdiğiniz web siteleri kamerayı kullanabilir." "İzin verdiğiniz web siteleri mikrofonu kullanabilir."
usage_texts hi "जिन वेबसाइटों को आप अनुमति दें वे कैमरा इस्तेमाल कर सकती हैं।" "जिन वेबसाइटों को आप अनुमति दें वे माइक्रोफ़ोन इस्तेमाल कर सकती हैं।"

# Ad-hoc sign on macOS so Apple Silicon binaries launch cleanly
if command -v codesign >/dev/null 2>&1; then
  codesign --force --deep --sign - "${APP_BUNDLE}"
fi

# Copy the .app bundle into OUT_DIR for local inspection/use
rm -rf "${OUT_DIR}/${APP_NAME}.app"
cp -R "${APP_BUNDLE}" "${OUT_DIR}/${APP_NAME}.app"

# Create zipped .app archive for GitHub Releases
ZIP_FILE="${OUT_DIR}/Gunwale-v${VERSION}-macos-${ARCH}.zip"
rm -f "${ZIP_FILE}"
if command -v ditto >/dev/null 2>&1; then
  ditto -c -k --sequesterRsrc --keepParent "${APP_BUNDLE}" "${ZIP_FILE}"
else
  (cd "${WORK_DIR}" && zip -r -y -q "${ZIP_FILE}" "${APP_NAME}.app")
fi
echo "Created macOS app archive: ${ZIP_FILE}"

# Optionally create a compressed .dmg image on macOS
if [[ "${CREATE_DMG}" -eq 1 ]]; then
  if ! command -v hdiutil >/dev/null 2>&1; then
    echo "Warning: hdiutil not available; skipping .dmg creation" >&2
  else
    DMG_STAGE="${WORK_DIR}/dmg-stage"
    DMG_FILE="${OUT_DIR}/Gunwale-v${VERSION}-macos-${ARCH}.dmg"
    mkdir -p "${DMG_STAGE}"
    cp -R "${APP_BUNDLE}" "${DMG_STAGE}/${APP_NAME}.app"
    ln -s /Applications "${DMG_STAGE}/Applications"
    rm -f "${DMG_FILE}"
    hdiutil create \
      -volname "${APP_NAME}" \
      -srcfolder "${DMG_STAGE}" \
      -ov \
      -format UDZO \
      "${DMG_FILE}"
    echo "Created macOS disk image: ${DMG_FILE}"
  fi
fi
