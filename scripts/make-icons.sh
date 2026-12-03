#!/usr/bin/env bash
# Rebuild assets/icon.icns, assets/icon.ico and assets/menubar.pdf from the
# checked-in masters.
#
# Editing the artwork:
#   1. edit assets/icon.svg        (app icon, 1024x1024 canvas)
#      or   assets/icon-small.svg (bold variant for the 16/20px Windows frames)
#      or   assets/menubar.svg    (macOS menu bar template, 18x18pt grid)
#   2. re-export the two app icons to assets/icon.png and assets/icon-small.png
#      at 1024x1024 with a transparent background, e.g.
#        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
#          --headless=new --default-background-color=00000000 \
#          --window-size=1024,1024 --screenshot=assets/icon.png \
#          "file://$PWD/assets/icon.svg"
#   3. run ./scripts/make-icons.sh
#
# menubar.svg is turned into a vector PDF directly, so it needs no export step.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

exec python3 scripts/icons.py "$@"