#!/usr/bin/env python3
"""Rebuild the PanBan icon assets.

Sources of truth:

  assets/icon.svg         app icon master, 1024x1024 canvas
  assets/icon-small.svg   bold variant for the 16px/20px Windows frames
  assets/menubar.svg      macOS menu bar template (18x18pt grid)

The two SVGs are rasterised by hand into ``assets/icon.png`` and
``assets/icon-small.png`` (see the header of ``scripts/make-icons.sh``); this
script consumes those PNGs plus ``menubar.svg`` and regenerates:

  assets/icon.icns        macOS app icon, the ten slots iconutil expects
  assets/icon.ico         Windows icon, 16..256px with per-size artwork
  assets/menubar.pdf      macOS menu bar template, vector, transparent

Only macOS tools (sips, iconutil) and the Python standard library are used, so
it runs on a stock developer machine.
"""

from __future__ import annotations

import re
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"

# iconutil slot name -> pixel size. 32/256/512 appear twice because each size
# is also the @2x rendition of the previous one.
ICNS_SLOTS = [
    ("icon_16x16", 16),
    ("icon_16x16@2x", 32),
    ("icon_32x32", 32),
    ("icon_32x32@2x", 64),
    ("icon_128x128", 128),
    ("icon_128x128@2x", 256),
    ("icon_256x256", 256),
    ("icon_256x256@2x", 512),
    ("icon_512x512", 512),
    ("icon_512x512@2x", 1024),
]

# Windows frames. 16 and 20 use the bold master: they are what the notification
# area and small shell views draw, and the regular artwork turns to mush there.
ICO_FRAMES = [
    (16, "icon-small.png"),
    (20, "icon-small.png"),
    (24, "icon.png"),
    (32, "icon.png"),
    (40, "icon.png"),
    (48, "icon.png"),
    (64, "icon.png"),
    (128, "icon.png"),
    (256, "icon.png"),
]

KAPPA = 0.5522847498


def run(cmd: list[str]) -> None:
    result = subprocess.run(cmd, capture_output=True, text=True)
    if result.returncode != 0:
        sys.exit(f"failed: {' '.join(cmd)}\n{result.stderr.strip()}")


def resize(master: Path, size: int, out: Path) -> Path:
    run(["sips", "-z", str(size), str(size), str(master), "--out", str(out)])
    return out


def build_icns(work: Path) -> Path:
    iconset = work / "icon.iconset"
    iconset.mkdir()
    master = ASSETS / "icon.png"
    for name, size in ICNS_SLOTS:
        resize(master, size, iconset / f"{name}.png")
    out = ASSETS / "icon.icns"
    run(["iconutil", "-c", "icns", str(iconset), "-o", str(out)])
    return out


def build_ico(work: Path) -> Path:
    """Write a Vista+ ICO whose frames are PNG compressed.

    Windows 10/11 (the supported targets) read PNG frames at every size, which
    lets each frame carry its own artwork instead of one downscaled bitmap.
    """
    frames: list[tuple[int, bytes]] = []
    for size, master_name in ICO_FRAMES:
        png = resize(ASSETS / master_name, size, work / f"ico-{size}.png")
        data = png.read_bytes()
        if data[:8] != b"\x89PNG\r\n\x1a\n":
            sys.exit(f"sips did not produce a PNG for {size}px")
        frames.append((size, data))

    header = struct.pack("<HHH", 0, 1, len(frames))
    offset = 6 + 16 * len(frames)
    entries = bytearray()
    payload = bytearray()
    for size, data in frames:
        dimension = 0 if size >= 256 else size
        entries += struct.pack(
            "<BBBBHHII", dimension, dimension, 0, 0, 1, 32, len(data), offset
        )
        payload += data
        offset += len(data)

    out = ASSETS / "icon.ico"
    out.write_bytes(header + bytes(entries) + bytes(payload))
    return out


def parse_rects(svg: Path) -> tuple[float, float, list[dict[str, float]]]:
    text = svg.read_text()
    view = re.search(r'viewBox="([\d.\s-]+)"', text)
    if not view:
        sys.exit(f"{svg}: no viewBox")
    _, _, width, height = (float(v) for v in view.group(1).split())
    rects = []
    for match in re.finditer(r"<rect\b([^>]*)/?>", text):
        attrs = dict(re.findall(r'([\w-]+)="([^"]*)"', match.group(1)))
        if attrs.get("fill", "#000").lower() == "none":
            continue
        rects.append(
            {
                "x": float(attrs.get("x", 0)),
                "y": float(attrs.get("y", 0)),
                "w": float(attrs.get("width", 0)),
                "h": float(attrs.get("height", 0)),
                "r": float(attrs.get("rx", 0)),
            }
        )
    if not rects:
        sys.exit(f"{svg}: no filled <rect> elements")
    return width, height, rects


def rounded_rect(rect: dict[str, float], page_h: float) -> str:
    x, y, w, h = rect["x"], rect["y"], rect["w"], rect["h"]
    # PDF puts the origin at the bottom left; the SVG grid starts at the top.
    top, bottom = page_h - y, page_h - y - h
    r = min(rect["r"], w / 2, h / 2)
    k = KAPPA * r
    left, right = x, x + w
    f = lambda v: f"{v:.4f}"
    return " ".join(
        [
            f"{f(left + r)} {f(bottom)} m",
            f"{f(right - r)} {f(bottom)} l",
            f"{f(right - r + k)} {f(bottom)} {f(right)} {f(bottom + r - k)} {f(right)} {f(bottom + r)} c",
            f"{f(right)} {f(top - r)} l",
            f"{f(right)} {f(top - r + k)} {f(right - r + k)} {f(top)} {f(right - r)} {f(top)} c",
            f"{f(left + r)} {f(top)} l",
            f"{f(left + r - k)} {f(top)} {f(left)} {f(top - r + k)} {f(left)} {f(top - r)} c",
            f"{f(left)} {f(bottom + r)} l",
            f"{f(left)} {f(bottom + r - k)} {f(left + r - k)} {f(bottom)} {f(left + r)} {f(bottom)} c",
            "h",
        ]
    )


def write_pdf(path: Path, width: float, height: float, ops: list[str]) -> None:
    stream = "\n".join(ops).encode("ascii")
    objects = [
        b"<< /Type /Catalog /Pages 2 0 R >>",
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        (
            f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width:g} {height:g}] "
            f"/Contents 4 0 R /Resources << >> >>"
        ).encode("ascii"),
        b"<< /Length "
        + str(len(stream)).encode("ascii")
        + b" >>\nstream\n"
        + stream
        + b"\nendstream",
    ]
    out = bytearray(b"%PDF-1.4\n")
    offsets = []
    for number, body in enumerate(objects, start=1):
        offsets.append(len(out))
        out += f"{number} 0 obj\n".encode("ascii") + body + b"\nendobj\n"
    xref = len(out)
    out += f"xref\n0 {len(objects) + 1}\n".encode("ascii")
    out += b"0000000000 65535 f \n"
    for offset in offsets:
        out += f"{offset:010d} 00000 n \n".encode("ascii")
    out += (
        f"trailer\n<< /Size {len(objects) + 1} /Root 1 0 R >>\n"
        f"startxref\n{xref}\n%%EOF\n"
    ).encode("ascii")
    path.write_bytes(out)


def build_menubar_pdf() -> Path:
    width, height, rects = parse_rects(ASSETS / "menubar.svg")
    ops = ["0 0 0 rg"]
    for rect in rects:
        ops.append(rounded_rect(rect, height) + " f")
    out = ASSETS / "menubar.pdf"
    write_pdf(out, width, height, ops)
    return out


def warn_stale_svg() -> None:
    for svg, png in [("icon.svg", "icon.png"), ("icon-small.svg", "icon-small.png")]:
        svg_path, png_path = ASSETS / svg, ASSETS / png
        if svg_path.stat().st_mtime > png_path.stat().st_mtime:
            print(
                f"warning: {svg} is newer than {png}; re-export the PNG first "
                f"or the icons are stale",
                file=sys.stderr,
            )


def main() -> None:
    for required in ["icon.png", "icon-small.png", "menubar.svg"]:
        if not (ASSETS / required).exists():
            sys.exit(f"missing assets/{required}")
    warn_stale_svg()

    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        icns = build_icns(work)
        ico = build_ico(work)
    pdf = build_menubar_pdf()

    print(f"{icns.relative_to(ROOT)}  {len(ICNS_SLOTS)} slots, {icns.stat().st_size} bytes")
    print(f"{ico.relative_to(ROOT)}   {len(ICO_FRAMES)} frames, {ico.stat().st_size} bytes")
    print(f"{pdf.relative_to(ROOT)}   {pdf.stat().st_size} bytes")


if __name__ == "__main__":
    main()