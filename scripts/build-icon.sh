#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
mkdir -p dist
iconset=$(mktemp -d "$PWD/dist/.icon.XXXXXX")/Brewhale.iconset
trap 'rm -rf "${iconset%/Brewhale.iconset}"' EXIT HUP INT TERM
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" assets/app-icon.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" assets/app-icon.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o dist/Brewhale.icns
