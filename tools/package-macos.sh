#!/bin/sh
# Packs a release build into MisterHUB.app, zipped, for Apple silicon Macs.
#   tools/package-macos.sh <version> <folder with MisterHUB and misterhub-cli> <output folder>
# The app is signed only ad hoc (no Apple developer account): the first time, open it with
# right-click > Open, or allow it under System Settings > Privacy & Security.
set -eu

version="$1"
bin="$2"
out="$3"
here="$(cd "$(dirname "$0")" && pwd)"

app="$out/MisterHUB.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin/MisterHUB" "$bin/misterhub-cli" "$app/Contents/MacOS/"
# The app icon, drawn by MisterHUB itself (the tray icon's tile).
"$bin/MisterHUB" --write-iconset "$out/MisterHUB.iconset"
iconutil -c icns -o "$app/Contents/Resources/MisterHUB.icns" "$out/MisterHUB.iconset"
rm -rf "$out/MisterHUB.iconset"
# The licences of MisterHUB and of everything built into it.
cp "$bin/THIRD-PARTY-NOTICES.txt" "$here/../LICENSE-MIT" "$here/../LICENSE-APACHE" "$app/Contents/Resources/"

# LSUIElement: MisterHUB lives in the menu bar, with no Dock icon.
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>io.github.anglhuntr.misterhub</string>
  <key>CFBundleName</key><string>MisterHUB</string>
  <key>CFBundleDisplayName</key><string>MisterHUB</string>
  <key>CFBundleExecutable</key><string>MisterHUB</string>
  <key>CFBundleIconFile</key><string>MisterHUB</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppTransportSecurity</key><dict><key>NSAllowsLocalNetworking</key><true/></dict>
</dict>
</plist>
EOF

codesign --force --sign - "$app/Contents/MacOS/misterhub-cli"
codesign --force --sign - "$app"
codesign --verify --strict "$app"

ditto -c -k --keepParent "$app" "$out/MisterHUB-$version-macos-arm64.zip"
rm -rf "$app"
echo "$out/MisterHUB-$version-macos-arm64.zip"
