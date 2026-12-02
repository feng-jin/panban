#!/usr/bin/env bash
# Builds the release artifacts, writes updates.json and (when the private key is
# available) its detached signature. Upload the three files to a GitHub Release
# tagged v<version>; the app reads releases/latest/download/updates.json.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

VERSION="$(python3 - <<'PY'
import re
text = open("Cargo.toml").read()
m = re.search(r'^version = "([^"]+)"', text, re.M)
print(m.group(1))
PY
)"
NOTES="${1:-PanBan $VERSION}"

OUT="$ROOT/dist/release"
rm -rf "$OUT"
mkdir -p "$OUT"

cargo build --release --bin panban

if [[ "$(uname -s)" == "Darwin" ]]; then
    ARCH="$(uname -m)"
    [[ "$ARCH" == "arm64" ]] && PLATFORM="macos-arm64" || PLATFORM="macos-x64"
    ./scripts/bundle-macos.sh
    ditto -c -k --sequesterRsrc --keepParent dist/PanBan.app "$OUT/PanBan-$PLATFORM.zip"
elif [[ "$(uname -s)" == "MINGW"* || "$(uname -s)" == "MSYS"* ]]; then
    PLATFORM="windows-x64"
    cp target/release/panban.exe "$OUT/PanBan-windows.exe"
    7z a "$OUT/PanBan-windows-x64.zip" "$OUT/PanBan-windows.exe" >/dev/null
    rm -f "$OUT/PanBan-windows.exe"
else
    echo "unsupported host: $(uname -s)" >&2
    exit 1
fi

VERSION="$VERSION" NOTES="$NOTES" PLATFORM="$PLATFORM" OUT="$OUT" python3 - <<'PY'
import hashlib, json, os, pathlib

out = pathlib.Path(os.environ["OUT"])
platform = os.environ["PLATFORM"]
version = os.environ["VERSION"]
notes = os.environ["NOTES"]

archive = next(out.glob("PanBan-*.zip"))
data = archive.read_bytes()
manifest = {
    "version": version,
    "notes": notes,
    "assets": {
        platform: {
            "url": f"https://github.com/feng-jin/panban/releases/download/v{version}/{archive.name}",
            "sha256": hashlib.sha256(data).hexdigest(),
            "size": len(data),
        }
    },
}
(out / "updates.json").write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n")
print(f"wrote {out/'updates.json'} ({archive.name}, {len(data)} bytes)")
PY

KEY="${PANBAN_UPDATE_KEY:-$ROOT/panban-update-key.pem}"
if [[ -f "$KEY" ]]; then
    openssl pkeyutl -sign -inkey "$KEY" -rawin -in "$OUT/updates.json" -out "$OUT/updates.json.sig.bin"
    base64 -i "$OUT/updates.json.sig.bin" -o "$OUT/updates.json.sig"
    rm -f "$OUT/updates.json.sig.bin"
    echo "signed with $KEY"
else
    echo "no private key at $KEY — skipping signature (set PANBAN_UPDATE_KEY)" >&2
fi

echo
echo "Upload to GitHub Release v$VERSION:"
ls -1 "$OUT"
