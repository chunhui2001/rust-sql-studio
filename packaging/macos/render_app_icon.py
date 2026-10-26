#!/usr/bin/env python3
"""Draw the database-cylinder glyph (same geometry as the tray icon) on a solid field."""

import struct
import sys
import zlib
from pathlib import Path

# Teal field, white glyph. macOS masks the square into the app-icon shape.
BG = (12, 92, 122)
FG = (255, 255, 255)


def glyph(x: float, y: float) -> bool:
    cx, rx = 44.0, 26.0
    top, bottom, ry = 24.0, 62.0, 11.0
    dx = (x - cx) / rx
    if top <= y <= bottom:
        inside = abs(dx) <= 1.0
    else:
        cy = top if y < top else bottom
        dy = (y - cy) / ry
        inside = dx * dx + dy * dy <= 1.0
    if not inside:
        return False
    lid_cy = top + 2.0
    dy = (y - lid_cy) / ry
    e = dx * dx + dy * dy
    return not (0.60 <= e <= 1.0 and y >= lid_cy)


def render(size: int) -> bytes:
    scale = 88.0 / size
    buf = bytearray(size * size * 4)
    for y in range(size):
        design_y = (y + 0.5) * scale
        row = y * size * 4
        for x in range(size):
            i = row + x * 4
            if glyph((x + 0.5) * scale, design_y):
                buf[i : i + 4] = bytes((*FG, 255))
            else:
                buf[i : i + 4] = bytes((*BG, 255))
    return bytes(buf)


def write_png(path: Path, size: int, rgba: bytes) -> None:
    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    raw = b"".join(b"\x00" + rgba[y * size * 4 : (y + 1) * size * 4] for y in range(size))
    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    png = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(raw, 9))
        + chunk(b"IEND", b"")
    )
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(png)


if __name__ == "__main__":
    write_png(Path(sys.argv[1]), 1024, render(1024))
