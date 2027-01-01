#!/bin/sh
# Stage a single application bundle. Publication and installation are manual.
set -eu
cd "$(dirname "$0")/.."
version=$(cat VERSION)
core_version=$(cat XRAY_VERSION)
if ! printf '%s\n' "$version" | awk '/^[0-9]+\.[0-9]+\.[0-9]+$/ {valid=1} END {exit !valid}'; then
  echo "Packaging requires a stable major.minor.patch VERSION." >&2
  exit 1
fi
if [ "$(uname -s)" != Darwin ] || [ "$(uname -m)" != arm64 ]; then
  echo "Homebrew archives currently support macOS arm64 only." >&2
  exit 1
fi
app=dist/Brewhale.app
core=${BREWHALE_BUILD_CORE:-.tools/xray}
cargo=${CARGO:-"$HOME/.cargo/bin/cargo"}
command -v go >/dev/null # Packaging only: collects licenses of Xray dependencies.
command -v "$cargo" >/dev/null
test "$(dist/brewhale --version)" = "brewhale $version"
test "$(dist/brewhale-helper --version)" = "brewhale-helper $version"
test "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$app/Contents/Info.plist")" = "$version"
test "$(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' "$app/Contents/Info.plist")" = 13.0
test "$("$app/Contents/Helpers/brewhale" --version)" = "brewhale $version"
test "$("$app/Contents/MacOS/brewhale-helper" --version)" = "brewhale-helper $version"
test "$("$app/Contents/MacOS/Brewhale" --version)" = "brewhale-gui $version"
codesign --verify --deep --strict "$app"
for binary in dist/brewhale dist/brewhale-helper "$app/Contents/Helpers/brewhale" \
  "$app/Contents/MacOS/brewhale-helper" "$app/Contents/MacOS/Brewhale" "$app/Contents/MacOS/xray"; do
  test "$(lipo -archs "$binary")" = arm64
done
expected_sha=$(awk '$2 == "arm64" {print $1}' XRAY_SHA256)
test -n "$expected_sha"
test "$(shasum -a 256 "$core" | awk '{print $1}')" = "$expected_sha"

name="Brewhale-$version-macos-arm64"
staging=$(mktemp -d "$PWD/dist/.package.XXXXXX")
trap 'rm -rf "$staging"' EXIT HUP INT TERM
# Deep app signing replaces the engine's linker signature. Reproduce that
# transformation on the checksum-verified original and compare the whole file.
cp -p "$core" "$staging/xray"
codesign --force --sign - "$staging/xray"
cmp "$staging/xray" "$app/Contents/MacOS/xray"
case "$("$app/Contents/MacOS/xray" version)" in
  "Xray $core_version "*) ;;
  *) echo "Unexpected bundled Xray version." >&2; exit 1 ;;
esac
bundle="$staging/Brewhale.app"
ditto --noextattr "$app" "$bundle"
package="$bundle/Contents/Resources"
mkdir -p "$package/completions" "$package/licenses/xray"
cp completions/_brewhale completions/brewhale.bash completions/brewhale.fish "$package/completions/"
cp README.md "$package/"
curl --fail --location --silent --show-error --connect-timeout 10 --max-time 60 \
  --proto '=https' --proto-redir '=https' \
  "https://raw.githubusercontent.com/XTLS/Xray-core/v$core_version/LICENSE" \
  --output "$package/licenses/xray/LICENSE"
test "$core_version" = 26.9.9
test "$(shasum -a 256 "$package/licenses/xray/LICENSE" | awk '{print $1}')" = 1f256ecad192880510e84ad60474eab7589218784b9a50bc7ceee34c2b91f1d5
"$cargo" metadata --locked --offline --features gui --format-version 1 --filter-platform aarch64-apple-darwin > "$staging/cargo-metadata.json"

rustc=${RUSTC:-"$(dirname "$(command -v "$cargo")")/rustc"}
rust_sysroot=$("$rustc" --print sysroot)
"$cargo" run --quiet --locked --offline \
  --manifest-path tools/package-notices/Cargo.toml --target-dir target/package-tools -- \
  "$package" "$staging/cargo-metadata.json" "$version" "$core_version" "$rust_sysroot"

# Sign inside out after all resources have been added. Never substitute an
# ad-hoc signature if a requested Developer ID signature fails.
if [ -n "${BREWHALE_SIGN_IDENTITY:-}" ]; then
  for item in "$bundle/Contents/Helpers/brewhale" "$bundle/Contents/MacOS/brewhale-helper" "$bundle/Contents/MacOS/xray" "$bundle"; do
    codesign --force --options runtime --timestamp --sign "$BREWHALE_SIGN_IDENTITY" "$item"
  done
else
  codesign --force --sign - "$bundle"
fi
codesign --verify --deep --strict "$bundle"
ditto -c -k --norsrc --keepParent "$bundle" "$staging/$name.zip"
mv "$staging/$name.zip" "dist/$name.zip"
(cd dist && shasum -a 256 "$name.zip" > "$name.zip.sha256")
cat "dist/$name.zip.sha256"
