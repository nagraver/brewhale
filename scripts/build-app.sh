#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
version=$(cat VERSION)
app_version=${version%%-*}
arch=$(uname -m)
core=${BREWHALE_BUILD_CORE:-.tools/xray}
gui=target/release/brewhale-gui
expected_core=$(cat XRAY_VERSION)
expected_sha=${BREWHALE_BUILD_CORE_SHA256:-$(awk -v arch="$arch" '$2 == arch {print $1}' XRAY_SHA256)}
if [ -z "$expected_sha" ]; then
  echo "No reviewed engine checksum for $arch. Set BREWHALE_BUILD_CORE_SHA256 after verifying the engine." >&2
  exit 1
fi
actual_sha=$(shasum -a 256 "$core" | awk '{print $1}')
if [ "$actual_sha" != "$expected_sha" ]; then
  echo "Bundled engine checksum does not match the reviewed build." >&2
  exit 1
fi
actual_core=$("$core" version)
case "$actual_core" in
  "Xray $expected_core "*) ;;
  *) echo "Expected Xray $expected_core; configure BREWHALE_BUILD_CORE." >&2; exit 1 ;;
esac
case "$(./dist/brewhale --version)" in
  "brewhale $version") ;;
  *) echo "Cargo.toml and VERSION must match." >&2; exit 1 ;;
esac
case "$(./dist/brewhale-helper --version)" in
  "brewhale-helper $version") ;;
  *) echo "Build the matching helper with make build." >&2; exit 1 ;;
esac
case "$("$gui" --version)" in
  "brewhale-gui $version") ;;
  *) echo "Build the matching GPUI interface with make app." >&2; exit 1 ;;
esac
previous_build=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "dist/Brewhale.app/Contents/Info.plist" 2>/dev/null || true)
case "$previous_build" in ''|*[!0-9]*) previous_build=0 ;; esac
build_number=$((previous_build + 1))
mkdir -p dist
staging=$(mktemp -d "$PWD/dist/.app.XXXXXX")
trap 'rm -rf "$staging"' EXIT HUP INT TERM
app="$staging/Brewhale.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$app/Contents/Helpers"
cp "$gui" "$app/Contents/MacOS/Brewhale"
cp dist/brewhale-helper "$app/Contents/MacOS/"
cp dist/brewhale "$app/Contents/Helpers/brewhale"
cp "$core" "$app/Contents/MacOS/xray"
sh scripts/build-icon.sh
cp dist/Brewhale.icns "$app/Contents/Resources/AppIcon.icns"
chmod 755 "$app/Contents/MacOS/"*
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>io.github.nagraver.brewhale</string>
<key>CFBundleName</key><string>Brewhale</string>
<key>CFBundleDisplayName</key><string>Brewhale</string>
<key>CFBundleExecutable</key><string>Brewhale</string>
<key>CFBundleIconFile</key><string>AppIcon.icns</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$app_version</string>
<key>CFBundleVersion</key><string>$build_number</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
PLIST
codesign --force --deep --sign - "$app"
# Replace the previous output only after the clean bundle has been signed.
rm -rf dist/Brewhale.app
mv "$app" dist/Brewhale.app
