#!/usr/bin/env python3
"""Builds updates.json from the archives in a directory.

Usage: make_manifest.py <version> <notes> <assets-dir> <slug> [output-dir]
"""
import hashlib
import json
import pathlib
import sys
from datetime import datetime, timezone

PLATFORMS = {
    "PanBan-macos-arm64.zip": "macos-arm64",
    "PanBan-macos-x64.zip": "macos-x64",
}
REQUIRED_PLATFORMS = {"macos-arm64", "macos-x64", "windows-x64"}

# Windows ships one artifact: the Inno Setup installer. It is both the first
# install and the payload the in-app updater runs silently, so there is no
# separate portable exe to keep in sync.
WINDOWS_SETUP_SUFFIX = "-setup.exe"


def platform_for(name: str, version: str) -> str | None:
    if name in PLATFORMS:
        return PLATFORMS[name]
    if name == f"PanBan-{version}{WINDOWS_SETUP_SUFFIX}":
        return "windows-x64"
    return None

def main() -> int:
    version, notes, assets_dir, slug = sys.argv[1:5]
    out_dir = pathlib.Path(sys.argv[5] if len(sys.argv) > 5 else assets_dir)
    assets_dir = pathlib.Path(assets_dir)
    assets = {}
    for archive in sorted(assets_dir.iterdir()):
        if not archive.is_file():
            continue
        platform = platform_for(archive.name, version)
        if platform is None:
            continue
        if platform in assets:
            print(f"duplicate asset for {platform}: {archive.name}", file=sys.stderr)
            return 1
        data = archive.read_bytes()
        assets[platform] = {
            "url": f"https://github.com/{slug}/releases/download/v{version}/{archive.name}",
            "sha256": hashlib.sha256(data).hexdigest(),
            "size": len(data),
        }
    if not assets:
        print("no platform archive found", file=sys.stderr)
        return 1
    missing = sorted(REQUIRED_PLATFORMS - assets.keys())
    if missing:
        print(f"missing required platform archives: {', '.join(missing)}", file=sys.stderr)
        return 1
    manifest = {
        "version": version,
        "notes": notes,
        # ISO-8601 UTC; the app ignores it today but every updater manifest
        # carries one (Tauri's latest.json does).
        "pub_date": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "assets": assets,
    }
    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "updates.json").write_text(
        json.dumps(manifest, ensure_ascii=False, indent=2) + "\n"
    )
    print(f"wrote {out_dir / 'updates.json'} with {len(assets)} assets")
    return 0

if __name__ == "__main__":
    sys.exit(main())
