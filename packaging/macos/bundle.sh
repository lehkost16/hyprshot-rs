#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BIN="${1:-$ROOT/target/release/hyshot}"
OUT_DIR="${2:-$ROOT/target/macos}"
VERSION="${VERSION:-$(awk -F'"' '/^version =/{print $2; exit}' "$ROOT/Cargo.toml")}"
ARCH="$(uname -m)"
APP_DIR="$OUT_DIR/Hyshot.app"
DMG_PATH="$OUT_DIR/Hyshot-${VERSION}-${ARCH}.dmg"

if [[ ! -x "$BIN" ]]; then
  echo "Binary not found or not executable: $BIN" >&2
  exit 1
fi

rm -rf "$APP_DIR" "$DMG_PATH"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$BIN" "$APP_DIR/Contents/MacOS/hyshot"
chmod 755 "$APP_DIR/Contents/MacOS/hyshot"

sed "s|<string>0\.1\.9</string>|<string>${VERSION}</string>|g" \
  "$ROOT/packaging/macos/Info.plist" > "$APP_DIR/Contents/Info.plist"

if [[ -f "$ROOT/resources/hyshot.icns" ]]; then
  cp "$ROOT/resources/hyshot.icns" "$APP_DIR/Contents/Resources/AppIcon.icns"
elif command -v rsvg-convert >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
  ICONSET="$OUT_DIR/AppIcon.iconset"
  rm -rf "$ICONSET"
  mkdir -p "$ICONSET"
  for sz in 16 32 128 256 512; do
    rsvg-convert -w "$sz" -h "$sz" "$ROOT/resources/hyshot.svg" -o "$ICONSET/icon_${sz}x${sz}.png"
    sz2=$((sz * 2))
    rsvg-convert -w "$sz2" -h "$sz2" "$ROOT/resources/hyshot.svg" -o "$ICONSET/icon_${sz}x${sz}@2x.png"
  done
  iconutil -c icns "$ICONSET" -o "$APP_DIR/Contents/Resources/AppIcon.icns"
  rm -rf "$ICONSET"
fi

plutil -lint "$APP_DIR/Contents/Info.plist"
codesign --force --deep -s - "$APP_DIR"
codesign --verify --deep --strict "$APP_DIR"

STAGING="$OUT_DIR/dmg-staging"
rm -rf "$STAGING"
mkdir -p "$STAGING"
cp -R "$APP_DIR" "$STAGING/"
ln -s /Applications "$STAGING/Applications"
hdiutil create -volname "Hyshot ${VERSION}" -srcfolder "$STAGING" -ov -format UDZO "$DMG_PATH"
rm -rf "$STAGING"

echo "Built $APP_DIR and $DMG_PATH"
