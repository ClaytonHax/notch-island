#!/bin/bash
# Builds "Dynamic Island.app" into ~/Applications from this project.
set -e
cd "$(dirname "$0")"
export PATH=/opt/homebrew/bin:$PATH
cargo build --release

APP="$HOME/Applications/Dynamic Island.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/notch-island "$APP/Contents/MacOS/notch-island"

# icon
if [ -f icon.png ]; then
  ICONSET="$(mktemp -d)/AppIcon.iconset"; mkdir -p "$ICONSET"
  for s in 16 32 128 256 512; do
    sips -z $s $s icon.png --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
    sips -z $((s*2)) $((s*2)) icon.png --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
fi

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Dynamic Island</string>
  <key>CFBundleDisplayName</key><string>Dynamic Island</string>
  <key>CFBundleIdentifier</key><string>com.clayton.dynamicisland</string>
  <key>CFBundleExecutable</key><string>notch-island</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.4.0</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>LSUIElement</key><true/>
  <key>NSAppleEventsUsageDescription</key><string>Dynamic Island shows and controls what's playing in Apple Music.</string>
  <key>NSCalendarsFullAccessUsageDescription</key><string>Dynamic Island shows your next event in the notch.</string>
  <key>NSRemindersFullAccessUsageDescription</key><string>Dynamic Island shows today's reminders in the notch.</string>
</dict>
</plist>
PLIST

# Sign with the fixed local identity so macOS keeps permissions across rebuilds
if security find-certificate -c "Dynamic Island Dev" >/dev/null 2>&1; then
  codesign --force --deep --sign "Dynamic Island Dev" --identifier com.clayton.dynamicisland "$APP"
else
  codesign --force --deep --sign - "$APP" 2>/dev/null || true
fi
echo "Built: $APP"
