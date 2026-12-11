#!/usr/bin/env bash
# Build MCPrs.app (macOS). Ad-hoc signed by default; set
# CODESIGN_IDENTITY="Developer ID Application: Your Name (TEAMID)"
# plus NOTARY_PROFILE for notarized distribution (same pattern as FileMap).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

if [ "$(uname)" != "Darwin" ]; then
  echo "make_app.sh builds the macOS app bundle; on other platforms use cargo build --release." >&2
  exit 1
fi

VERSION="$(grep -m1 '^version' Cargo.toml | sed -E 's/.*"([^"]+)".*/\1/')"
SIGN_IDENTITY="${CODESIGN_IDENTITY:--}"
APP="dist/MCPrs.app"
CONTENTS="$APP/Contents"
MACOS="$CONTENTS/MacOS"

echo "Building MCPrs $VERSION (release)…"
cargo build --release

rm -rf "$APP"
mkdir -p "$MACOS" "$CONTENTS/Resources"
cp target/release/mcprs "$MACOS/mcprs"
chmod +x "$MACOS/mcprs"

cat > "$CONTENTS/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>MCPrs</string>
    <key>CFBundleDisplayName</key>
    <string>MCPrs</string>
    <key>CFBundleIdentifier</key>
    <string>com.mcprs.desktop</string>
    <key>CFBundleExecutable</key>
    <string>mcprs</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>LSMinimumSystemVersion</key>
    <string>12.0</string>
</dict>
</plist>
PLIST

echo "Signing with identity: $SIGN_IDENTITY"
codesign --force --deep --options runtime --timestamp --sign "$SIGN_IDENTITY" "$APP"
codesign --verify --strict "$APP"
echo "Built $APP"
plutil -lint "$CONTENTS/Info.plist"

if [ -n "${NOTARY_PROFILE:-}" ]; then
  echo "Notarizing with profile ${NOTARY_PROFILE}..."
  ditto -c -k --keepParent "$APP" "dist/MCPrs-$VERSION.zip"
  xcrun notarytool submit "dist/MCPrs-$VERSION.zip" --keychain-profile "$NOTARY_PROFILE" --wait
  xcrun stapler staple "$APP"
  spctl --assess --verbose "$APP"
  echo "Notarized + stapled."
fi

if [ "${1:-}" = "--zip" ]; then
  ZIP="dist/MCPrs-$VERSION.zip"
  ditto -c -k --keepParent "$APP" "$ZIP"
  echo "Created $ZIP"
fi
