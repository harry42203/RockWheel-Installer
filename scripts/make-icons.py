#!/usr/bin/env python3
"""Makes the app's icons in app/icons/ from their SVG sources there:

- icon-source.svg: the 1024 px master on macOS's icon grid (a rounded-square
  plate with its margin and shadow);
- icon-source-windows.svg: the same, the plate filling the square, no shadow;
- icon-source-16.svg, icon-source-32.svg: the 16 and 32 px icons drawn on
  their own pixel grid, for both systems.

It writes icon.icns (16 to 1024, with @2x), icon.ico (16, 24, 32, 48, 64,
128, 256, PNG-compressed), 32x32.png, 128x128.png, 128x128@2x.png and
icon.png (512). Needs rsvg-convert (librsvg) and, for the .icns, macOS's
iconutil.   scripts/make-icons.py
"""
import os
import shutil
import struct
import subprocess
import sys
import tempfile

ICONS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "app", "icons")


def render(source, size, out):
    subprocess.run(["rsvg-convert", "-w", str(size), "-h", str(size), "-o", out, os.path.join(ICONS, source)], check=True)


def mac_source(size):
    return {16: "icon-source-16.svg", 32: "icon-source-32.svg"}.get(size, "icon-source.svg")


def win_source(size):
    return {16: "icon-source-16.svg", 32: "icon-source-32.svg"}.get(size, "icon-source-windows.svg")


def ico(pngs, out):
    """An ICO of PNG entries (Windows Vista and later read these at any size)"""
    data = [open(p, "rb").read() for _, p in pngs]
    head = struct.pack("<HHH", 0, 1, len(pngs))
    offset = 6 + 16 * len(pngs)
    entries = b""
    for (size, _), d in zip(pngs, data):
        side = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", side, side, 0, 0, 1, 32, len(d), offset)
        offset += len(d)
    with open(out, "wb") as f:
        f.write(head + entries + b"".join(data))


def main():
    tmp = tempfile.mkdtemp()
    try:
        # macOS: an .iconset for iconutil
        iconset = os.path.join(tmp, "icon.iconset")
        os.mkdir(iconset)
        for base in (16, 32, 128, 256, 512):
            for scale in (1, 2):
                px = base * scale
                name = f"icon_{base}x{base}{'@2x' if scale == 2 else ''}.png"
                render(mac_source(px), px, os.path.join(iconset, name))
        if sys.platform == "darwin":
            subprocess.run(["iconutil", "-c", "icns", "-o", os.path.join(ICONS, "icon.icns"), iconset], check=True)
        else:
            print("not on a Mac: icon.icns left as it is", file=sys.stderr)
        # Windows
        pngs = []
        for size in (16, 24, 32, 48, 64, 128, 256):
            p = os.path.join(tmp, f"win-{size}.png")
            render(win_source(size), size, p)
            pngs.append((size, p))
        ico(pngs, os.path.join(ICONS, "icon.ico"))
        # Tauri's PNGs
        render("icon-source-32.svg", 32, os.path.join(ICONS, "32x32.png"))
        render("icon-source.svg", 128, os.path.join(ICONS, "128x128.png"))
        render("icon-source.svg", 256, os.path.join(ICONS, "128x128@2x.png"))
        render("icon-source.svg", 512, os.path.join(ICONS, "icon.png"))
    finally:
        shutil.rmtree(tmp)


if __name__ == "__main__":
    main()
