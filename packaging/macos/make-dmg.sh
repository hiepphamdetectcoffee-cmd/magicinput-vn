#!/usr/bin/env bash
# Tạo MagicInput VN.app (universal) và tệp .dmg. Chạy trên macOS sau khi build cả hai kiến trúc.
set -euo pipefail
cd "$(dirname "$0")/../.."
VERSION="${VERSION:-$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)}"
APP="dist/MagicInput VN.app"
rm -rf dist && mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create -output "$APP/Contents/MacOS/magicinput-vn" \
  target/aarch64-apple-darwin/release/magicinput-vn \
  target/x86_64-apple-darwin/release/magicinput-vn
sed "s/__VERSION__/$VERSION/g" packaging/macos/Info.plist > "$APP/Contents/Info.plist"
codesign --force --deep --sign - "$APP"
lipo -info "$APP/Contents/MacOS/magicinput-vn"
STAGE=$(mktemp -d)
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "MagicInput VN" -srcfolder "$STAGE" -ov -format UDZO "dist/MagicInputVN-$VERSION-macos-universal.dmg"
(cd dist && zip -qry "MagicInputVN-$VERSION-macos-universal.zip" "MagicInput VN.app")
ls -la dist
