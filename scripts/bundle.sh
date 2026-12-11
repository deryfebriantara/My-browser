#!/usr/bin/env bash
# Membangun dist/Nesaia.app (release, ad-hoc codesign).
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f "$HOME/.cargo/env" ] && source "$HOME/.cargo/env"

cargo build --release -p nesaia
[ -d resources/blocklist ] || scripts/update-filters.sh

APP=dist/Nesaia.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/nesaia "$APP/Contents/MacOS/nesaia"
cp resources/Info.plist "$APP/Contents/Info.plist"
cp resources/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
mkdir -p "$APP/Contents/Resources/blocklist"
cp resources/blocklist/*.json "$APP/Contents/Resources/blocklist/"

codesign --force --deep -s - "$APP"
echo "Bundle siap: $APP"
