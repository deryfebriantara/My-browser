#!/usr/bin/env bash
# Generate resources/AppIcon.icns from resources/icon/make-icon.swift.
# Re-run after updating the icon artwork, then commit AppIcon.icns.
set -euo pipefail
cd "$(dirname "$0")/.."

WORK="$(mktemp -d /tmp/mb-icon.XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
swift -module-cache-path /tmp/swift-cache resources/icon/make-icon.swift "$WORK/icon-1024.png" >/dev/null
SET="$WORK/AppIcon.iconset"
mkdir -p "$SET"
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$WORK/icon-1024.png" --out "$SET/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" "$WORK/icon-1024.png" --out "$SET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$SET" -o resources/AppIcon.icns
echo "resources/AppIcon.icns"
