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

cd "${ROOT_DIR}"

if [ ! -f "${ICON_SRC}" ]; then
  echo "ERROR: Required macOS app icon missing at ${ICON_SRC}" >&2
  exit 1
fi

echo "Building release binary (CARGO_BUILD_JOBS=4, nice -n 15)..."
CARGO_BUILD_JOBS=4 nice -n 15 cargo build --release -p outlook-app

echo "Assembling macOS app bundle at ${APP_BUNDLE}..."
rm -rf "${APP_BUNDLE}"
mkdir -p "${APP_BUNDLE}/Contents/MacOS" "${APP_BUNDLE}/Contents/Resources"
cp "${BIN_PATH}" "${APP_BUNDLE}/Contents/MacOS/outlook-desktop"
chmod +x "${APP_BUNDLE}/Contents/MacOS/outlook-desktop"
cp "${ICON_SRC}" "${APP_BUNDLE}/Contents/Resources/AppIcon.icns"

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
  <string>0.2.0</string>
  <key>CFBundleVersion</key>
  <string>2</string>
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

echo "Signing bundle with: ${SIGN_IDENTITY}"
codesign --force --deep --options runtime --timestamp \
  --entitlements "${ROOT_DIR}/scripts/entitlements.plist" \
  --sign "${SIGN_IDENTITY}" \
  "${APP_BUNDLE}"

echo "Verifying signature..."
codesign --verify --deep --strict --verbose=2 "${APP_BUNDLE}"

if [ "${SKIP_KEYCHAIN_SELFTEST:-0}" != "1" ]; then
  echo "Running signed Keychain self-test..."
  "${APP_BUNDLE}/Contents/MacOS/outlook-desktop" --self-test-keychain
fi

echo "Done. Signed bundle ready at: ${APP_BUNDLE}"
echo "Note: Not installed to /Applications. Copy manually when ready."
