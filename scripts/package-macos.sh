#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_NAME="Outlook Desktop"
BUNDLE_ID="com.thuongtin.outlook-desktop"
SIGN_IDENTITY="${SIGN_IDENTITY:?Set SIGN_IDENTITY to your Developer ID Application certificate identity}"
DIST_DIR="${ROOT_DIR}/dist"
APP_BUNDLE="${DIST_DIR}/${APP_NAME}.app"
BIN_PATH="${ROOT_DIR}/target/release/outlook-desktop"
ICON_SRC="${ROOT_DIR}/assets/icons/AppIcon.icns"
MCP_DIR="${ROOT_DIR}/mcp"
MCP_BIN="${APP_BUNDLE}/Contents/Helpers/outlook-mcp"

cd "${ROOT_DIR}"

# The workspace version in Cargo.toml is the release version. CFBundleVersion goes up by one per release.
VERSION="$(sed -n '/^\[workspace\.package\]/,/^\[workspace\.dependencies\]/s/^version = "\(.*\)"/\1/p' Cargo.toml)"
BUILD_NUMBER=4
if [ -z "${VERSION}" ]; then
  echo "ERROR: no workspace version found in Cargo.toml" >&2
  exit 1
fi

if [ ! -f "${ICON_SRC}" ]; then
  echo "ERROR: Required macOS app icon missing at ${ICON_SRC}" >&2
  exit 1
fi

echo "Building release binary (CARGO_BUILD_JOBS=4, nice -n 15)..."
CARGO_BUILD_JOBS=4 nice -n 15 cargo build --release -p outlook-app

echo "Installing MCP sidecar dependencies..."
(cd "${MCP_DIR}" && UV_THREADPOOL_SIZE=4 nice -n 15 npm ci --ignore-scripts --no-audit --no-fund)

echo "Assembling macOS app bundle at ${APP_BUNDLE}..."
rm -rf "${APP_BUNDLE}"
mkdir -p "${APP_BUNDLE}/Contents/MacOS" "${APP_BUNDLE}/Contents/Resources"
cp "${BIN_PATH}" "${APP_BUNDLE}/Contents/MacOS/outlook-desktop"
chmod +x "${APP_BUNDLE}/Contents/MacOS/outlook-desktop"
cp "${ICON_SRC}" "${APP_BUNDLE}/Contents/Resources/AppIcon.icns"

# Needs Node.js and Bun 1.3.9 (set BUN to use another installation of that version).
echo "Building MCP sidecar..."
mkdir -p "${APP_BUNDLE}/Contents/Helpers"
(cd "${MCP_DIR}" && nice -n 15 node build.mjs --compile --outfile "${MCP_BIN}")
cp "${MCP_DIR}/dist/THIRD_PARTY_NOTICES.txt" "${APP_BUNDLE}/Contents/Resources/MCP-THIRD-PARTY-NOTICES.txt"

cat > "${APP_BUNDLE}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleExecutable</key>
  <string>outlook-desktop</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundleIdentifier</key>
  <string>${BUNDLE_ID}</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundleName</key>
  <string>${APP_NAME}</string>
  <key>CFBundleDisplayName</key>
  <string>${APP_NAME}</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${BUILD_NUMBER}</string>
  <key>LSMinimumSystemVersion</key>
  <string>14.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
EOF

echo "Verifying app icon inside bundle..."
if [ ! -s "${APP_BUNDLE}/Contents/Resources/AppIcon.icns" ]; then
  echo "ERROR: AppIcon.icns is missing or empty inside ${APP_BUNDLE}/Contents/Resources/" >&2
  exit 1
fi
if ! grep -q "<key>CFBundleIconFile</key>" "${APP_BUNDLE}/Contents/Info.plist"; then
  echo "ERROR: CFBundleIconFile is missing from ${APP_BUNDLE}/Contents/Info.plist" >&2
  exit 1
fi

# Inside out, without --deep: the sidecar gets its own identifier and none of the app entitlements.
echo "Signing with: ${SIGN_IDENTITY}"
codesign --force --options runtime --timestamp \
  --identifier "${BUNDLE_ID}.mcp" \
  --sign "${SIGN_IDENTITY}" \
  "${MCP_BIN}"
codesign --force --options runtime --timestamp \
  --entitlements "${ROOT_DIR}/scripts/entitlements.plist" \
  --sign "${SIGN_IDENTITY}" \
  "${APP_BUNDLE}"

echo "Verifying signature..."
codesign --verify --deep --strict --verbose=2 "${APP_BUNDLE}"

echo "Running signed MCP sidecar self-test..."
MCP_REPLY="$(printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"package","version":"1"}}}' | "${MCP_BIN}" 2>/dev/null)"
if [[ "${MCP_REPLY}" != *'"serverInfo"'* ]]; then
  echo "ERROR: the signed MCP sidecar does not answer initialize" >&2
  exit 1
fi

if [ "${SKIP_KEYCHAIN_SELFTEST:-0}" != "1" ]; then
  echo "Running signed Keychain self-test..."
  "${APP_BUNDLE}/Contents/MacOS/outlook-desktop" --self-test-keychain
fi

echo "Done. Signed bundle ready at: ${APP_BUNDLE}"
echo "Note: Not installed to /Applications. Copy manually when ready."
