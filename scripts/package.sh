#!/usr/bin/env bash
# Package dist/Nesaia.app for download: DMG (drag to Applications) and zip.
# Usage: scripts/package.sh [version]   (default: CFBundleShortVersionString in Info.plist)
set -euo pipefail
cd "$(dirname "$0")/.."

APP=dist/Nesaia.app
[ -d "$APP" ] || scripts/bundle.sh
VERSION="${1:-$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' resources/Info.plist)}"
NAME="Nesaia-${VERSION}-macos-arm64"

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"

rm -f "dist/$NAME.dmg" "dist/$NAME.zip" "dist/SHA256SUMS.txt"
hdiutil create -quiet -volname "Nesaia" -srcfolder "$STAGE" -ov -format UDZO "dist/$NAME.dmg"
ditto -c -k --keepParent "$APP" "dist/$NAME.zip"
(cd dist && shasum -a 256 "$NAME.dmg" "$NAME.zip" > SHA256SUMS.txt)
echo "dist/$NAME.dmg"
echo "dist/$NAME.zip"
echo "dist/SHA256SUMS.txt"
