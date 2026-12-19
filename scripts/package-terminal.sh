#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
LABEL="${1:?usage: package-terminal.sh <macos-arm64|macos-x64|linux-x86_64|windows-x64> [rust-target]}"
TARGET="${2:-}"
BINARY="panban"
if [[ "$LABEL" == windows-* ]]; then BINARY="panban.exe"; fi
if [ -n "$TARGET" ]; then
    BIN_PATH="target/$TARGET/release/$BINARY"
else
    BIN_PATH="target/release/$BINARY"
fi
[ -x "$BIN_PATH" ] || { echo "missing terminal binary: $BIN_PATH" >&2; exit 1; }
STAGE_ROOT="target/packaging"
STAGE="$STAGE_ROOT/panban-cli-$LABEL"
rm -rf "$STAGE"
mkdir -p "$STAGE/panban-cli-$LABEL"
cp "$BIN_PATH" "$STAGE/panban-cli-$LABEL/$BINARY"
cp README.md LICENSE "$STAGE/panban-cli-$LABEL/"
cp -R packaging/completions "$STAGE/panban-cli-$LABEL/completions"
cp packaging/man/panban.1 "$STAGE/panban-cli-$LABEL/panban.1"
mkdir -p dist
if [[ "$LABEL" == windows-* ]]; then
    rm -f "dist/panban-cli-$LABEL.zip"
    powershell.exe -NoLogo -NoProfile -NonInteractive -Command \
        "Compress-Archive -LiteralPath '$STAGE/panban-cli-$LABEL' -DestinationPath 'dist/panban-cli-$LABEL.zip'"
else
    tar -C "$STAGE" -czf "dist/panban-cli-$LABEL.tar.gz" "panban-cli-$LABEL"
fi
echo "built terminal package for $LABEL"
