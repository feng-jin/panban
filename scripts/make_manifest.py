#!/usr/bin/env python3
"""Builds updates.json from the archives in a directory.

Usage: make_manifest.py <version> <notes> <assets-dir> <slug> [output-dir]
"""
import hashlib
import json
import pathlib
import sys

PLATFORMS = {
    "PanBan-macos-arm64.zip": "macos-arm64",
    "PanBan-macos-x64.zip": "macos-x64",
    "PanBan-windows-x64.zip": "windows-x64",
}

def main() -> int:
    version, notes, assets_dir, slug = sys.argv[1:5]
    out_dir = pathlib.Path(sys.argv[5] if len(sys.argv) > 5 else assets_dir)
    assets_dir = pathlib.Path(assets_dir)
    assets = {}
    for archive in sorted(assets_dir.glob("PanBan-*.zip")):
        platform = PLATFORMS.get(archive.name)
        if platform is None:
            continue
        data = archive.read_bytes()
        assets[platform] = {
            "url": f"https://github.com/{slug}/releases/download/v{version}/{archive.name}",
            "sha256": hashlib.sha256(data).hexdigest(),
            "size": len(data),
        }
    if not assets:
        print("no platform archive found", file=sys.stderr)
        return 1
    manifest = {"version": version, "notes": notes, "assets": assets}
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "updates.json").write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2) + "\n"
    )
    print(f"wrote {out_dir / 'updates.json'} with {len(assets)} assets")
    return 0

if __name__ == "__main__":
    sys.exit(main())
