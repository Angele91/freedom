#!/usr/bin/env bash
# Build a release binary and wrap it in Freedom.app (macOS).
# Usage: scripts/bundle-macos.sh [--debug]
set -euo pipefail
cd "$(dirname "$0")/.."

profile=release
if [[ "${1:-}" == "--debug" ]]; then profile=debug; fi
if [[ $profile == release ]]; then cargo build --release; else cargo build; fi

app="target/$profile/Freedom.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "target/$profile/freedom" "$app/Contents/MacOS/freedom"

# App icon from assets/icon.png.
iconset="target/$profile/icon.iconset"
rm -rf "$iconset" && mkdir -p "$iconset"
for s in 16 32 128 256 512; do
  sips -z $s $s assets/icon.png --out "$iconset/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) assets/icon.png --out "$iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/icon.icns"

version=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Freedom</string>
  <key>CFBundleDisplayName</key><string>Freedom</string>
  <key>CFBundleIdentifier</key><string>dev.freedom.app</string>
  <key>CFBundleExecutable</key><string>freedom</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
# Sign the whole bundle (ad hoc unless FREEDOM_SIGN_IDENTITY names a
# certificate). macOS needs a signed bundle for notifications, and a stable
# certificate keeps Full Disk Access across rebuilds.
codesign --force --deep --sign "${FREEDOM_SIGN_IDENTITY:--}" --identifier dev.freedom.app "$app" >/dev/null
echo "$app"
