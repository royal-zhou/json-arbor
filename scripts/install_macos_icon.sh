#!/bin/bash
# Install AppIcon.icns into an existing JSON Arbor.app so Finder and Spotlight
# show the icon. Runtime Dock icon still comes from the embedded PNG.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="${1:-$HOME/Applications/JSON Arbor.app}"
PLIST="$APP/Contents/Info.plist"

if [[ ! -f "$PLIST" ]]; then
  echo "missing app bundle: $APP" >&2
  exit 1
fi
if [[ ! -f "$ROOT/assets/AppIcon.icns" ]]; then
  python3 "$ROOT/scripts/make_icon.py"
fi

mkdir -p "$APP/Contents/Resources"
cp "$ROOT/assets/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"
if ! /usr/libexec/PlistBuddy -c "Print :CFBundleIconFile" "$PLIST" >/dev/null 2>&1; then
  /usr/libexec/PlistBuddy -c "Add :CFBundleIconFile string AppIcon" "$PLIST"
else
  /usr/libexec/PlistBuddy -c "Set :CFBundleIconFile AppIcon" "$PLIST"
fi

codesign --force --sign - "$APP"
touch "$APP"
LSREGISTER="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
if [[ -x "$LSREGISTER" ]]; then
  "$LSREGISTER" -f "$APP"
fi
echo "installed icon into $APP"
