#!/usr/bin/env bash
# Builds OpenRar.app (universal: Apple Silicon + Intel) and a .dmg with an Applications shortcut.
# Run on macOS from the project folder:  installer/macos/make-dmg.sh 1.0.0
set -euo pipefail

VERSION="${1:-1.0.0}"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null
export MACOSX_DEPLOYMENT_TARGET=11.0
cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin

OUT="$ROOT/dist"
STAGE="$ROOT/target/dmg"
APP="$STAGE/OpenRar.app"
rm -rf "$STAGE"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$OUT"

lipo -create \
  target/aarch64-apple-darwin/release/openrar \
  target/x86_64-apple-darwin/release/openrar \
  -output "$APP/Contents/MacOS/openrar"
chmod +x "$APP/Contents/MacOS/openrar"

sed "s/@VERSION@/$VERSION/g" installer/macos/Info.plist > "$APP/Contents/Info.plist"
cp LICENSE "$APP/Contents/Resources/"

# Icon (.icns) from the 512 px PNG
ICONSET="$STAGE/OpenRar.iconset"
mkdir -p "$ICONSET"
for s in 16 32 128 256 512; do
  sips -z $s $s assets/icon.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2))
  if [ $d -le 512 ]; then
    sips -z $d $d assets/icon.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
  fi
done
cp assets/icon.png "$ICONSET/icon_256x256@2x.png"
cp assets/icon.png "$ICONSET/icon_512x512.png"
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/OpenRar.icns"
rm -rf "$ICONSET"

# Ad-hoc signature so Apple Silicon Macs accept the binary.
codesign --force --deep --sign - "$APP"

ln -s /Applications "$STAGE/Applications"
DMG="$OUT/OpenRar-$VERSION-macos-universal.dmg"
rm -f "$DMG"
hdiutil create -volname "OpenRar $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
echo "Created $DMG"
