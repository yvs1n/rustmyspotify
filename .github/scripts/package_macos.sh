#!/usr/bin/env bash
set -euo pipefail

TARGET="${1:?target triple required (e.g. aarch64-apple-darwin)}"
PLATFORM="${2:?platform label required (e.g. macos-arm64)}"
RAW_VERSION="${3:-0.3.5}"
VERSION_TAG="${RAW_VERSION#v}"
if [ -z "$VERSION_TAG" ]; then
  VERSION_TAG="0.3.5"
fi

mkdir -p dist/RustMySpotify.app/Contents/MacOS dist/RustMySpotify.app/Contents/Resources
cp LICENSE THIRD_PARTY_NOTICES.md dist/RustMySpotify.app/Contents/Resources/
cp "target/${TARGET}/release/rustmyspotify" "dist/rustmyspotify-${PLATFORM}"
cp "target/${TARGET}/release/rustmyspotify" "dist/RustMySpotify.app/Contents/MacOS/rustmyspotify"
chmod +x "dist/rustmyspotify-${PLATFORM}" "dist/RustMySpotify.app/Contents/MacOS/rustmyspotify"

ICON_LINE=""
if [ -f "docs/assets/logo-rusted.png" ] && command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
  rm -rf icon.iconset
  mkdir -p icon.iconset
  if (
    for sz in 16 32 128 256 512; do
      sips -z "$sz" "$sz" docs/assets/logo-rusted.png --out "icon.iconset/icon_${sz}x${sz}.png" >/dev/null
      dbl=$((sz * 2))
      sips -z "$dbl" "$dbl" docs/assets/logo-rusted.png --out "icon.iconset/icon_${sz}x${sz}@2x.png" >/dev/null
    done
    iconutil -c icns icon.iconset -o dist/RustMySpotify.app/Contents/Resources/AppIcon.icns
  ); then
    ICON_LINE="  <key>CFBundleIconFile</key><string>AppIcon</string>"
  else
    rm -f dist/RustMySpotify.app/Contents/Resources/AppIcon.icns
  fi
  rm -rf icon.iconset
fi

{
  printf '%s\n' \
    '<?xml version="1.0" encoding="UTF-8"?>' \
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">' \
    '<plist version="1.0">' \
    '<dict>' \
    '  <key>CFBundleName</key><string>RustMySpotify</string>' \
    '  <key>CFBundleDisplayName</key><string>RustMySpotify</string>' \
    '  <key>CFBundleIdentifier</key><string>com.yvs1n.rustmyspotify</string>' \
    "  <key>CFBundleVersion</key><string>${VERSION_TAG}</string>" \
    "  <key>CFBundleShortVersionString</key><string>${VERSION_TAG}</string>" \
    '  <key>CFBundleExecutable</key><string>rustmyspotify</string>'
  if [ -n "$ICON_LINE" ]; then
    printf '%s\n' "$ICON_LINE"
  fi
  printf '%s\n' \
    '  <key>CFBundlePackageType</key><string>APPL</string>' \
    '  <key>LSMinimumSystemVersion</key><string>12.0</string>' \
    '  <key>NSHighResolutionCapable</key><true/>' \
    '</dict>' \
    '</plist>'
} > dist/RustMySpotify.app/Contents/Info.plist

plutil -lint dist/RustMySpotify.app/Contents/Info.plist
codesign --force --sign - "dist/rustmyspotify-${PLATFORM}"
codesign --force --sign - "dist/RustMySpotify.app/Contents/MacOS/rustmyspotify"
codesign --force --sign - dist/RustMySpotify.app
codesign --verify --verbose=2 dist/RustMySpotify.app
tar -czf "dist/RustMySpotify-${PLATFORM}.tar.gz" -C dist RustMySpotify.app
rm -rf dist/RustMySpotify.app
