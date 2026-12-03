#!/usr/bin/env bash
# Builds dist/PanBan.app so the app launches like a normal macOS application
# (its own name in the menu bar, dock icon instead of a terminal dot).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VERSION="$(python3 - <<'PYVER'
import re
text = open("Cargo.toml").read()
print(re.search(r'^version = "([^"]+)"', text, re.M).group(1))
PYVER
)"

cargo build --release --bin panban

APP="$ROOT/dist/PanBan.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp target/release/panban "$APP/Contents/MacOS/panban"
cp packaging/Info.plist "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $VERSION" "$APP/Contents/Info.plist"
if [ -f assets/icon.icns ]; then
    cp assets/icon.icns "$APP/Contents/Resources/icon.icns"
fi
if [ -f assets/menubar.pdf ]; then
    # Template image for the status item; the app falls back to a text title
    # when it is missing.
    cp assets/menubar.pdf "$APP/Contents/Resources/menubar.pdf"
fi

# Ad-hoc signature: enough for local use and for Gatekeeper to treat the bundle
# as a single identity. Distribution still needs a Developer ID.
if command -v codesign >/dev/null 2>&1; then
    codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || true
fi

echo "built $APP"
