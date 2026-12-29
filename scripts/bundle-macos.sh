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

# The app declares macOS 13 in Info.plist; pin the binaries to the same floor
# instead of inheriting whatever the SDK defaults to.
export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-13.0}"

# Optional cross build: PANBAN_TARGET=aarch64-apple-darwin ./scripts/bundle-macos.sh
TARGET="${PANBAN_TARGET:-}"
BIN="target/release/panban-desktop"
TERMINAL_BIN="target/release/panban"
BUILD=(--release --bin panban-desktop --locked)
TERMINAL_BUILD=(--release -p panban-terminal --bin panban --locked)
if [ -n "$TARGET" ]; then
    BUILD+=(--target "$TARGET")
    TERMINAL_BUILD+=(--target "$TARGET")
    BIN="target/$TARGET/release/panban-desktop"
    TERMINAL_BIN="target/$TARGET/release/panban"
fi

cargo build "${BUILD[@]}"
cargo build "${TERMINAL_BUILD[@]}"

APP="$ROOT/dist/PanBan.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp "$BIN" "$APP/Contents/MacOS/panban-desktop"
cp "$TERMINAL_BIN" "$APP/Contents/MacOS/panban"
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
    # Never hide a signing failure: the release workflow verifies the bundle
    # afterwards and a missing signature is not a successful build.
    codesign --force --deep --sign - "$APP" >/dev/null
fi

echo "built $APP"
