#!/usr/bin/env python3
"""Small zero-dependency PNG/RGBA helpers for the host-side screenshot helpers."""

from __future__ import annotations

import struct
import zlib
from typing import Optional

PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"


def parse_png_dimensions(data: bytes) -> tuple[int, int]:
    if len(data) < 24 or data[:8] != PNG_SIGNATURE or data[12:16] != b"IHDR":
        return 0, 0
    width, height = struct.unpack(">II", data[16:24])
    return int(width), int(height)


def _paeth(a: int, b: int, c: int) -> int:
    p = a + b - c
    pa = abs(p - a)
    pb = abs(p - b)
    pc = abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    if pb <= pc:
        return b
    return c


def decode_png_rgba(data: bytes) -> tuple[int, int, bytes]:
    """Decode a non-interlaced 8-bit PNG (gray/RGB/gray+alpha/RGBA) into RGBA8."""
    if data[:8] != PNG_SIGNATURE:
        raise ValueError("not a PNG file")
    pos = 8
    width = height = 0
    bit_depth = color_type = interlace = 0
    idat = bytearray()
    saw_ihdr = False
    while pos + 8 <= len(data):
        length = struct.unpack(">I", data[pos : pos + 4])[0]
        kind = data[pos + 4 : pos + 8]
        payload = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            if len(payload) != 13:
                raise ValueError("invalid PNG IHDR")
            width, height, bit_depth, color_type, _comp, _filt, interlace = struct.unpack(
                ">IIBBBBB", payload
            )
            saw_ihdr = True
        elif kind == b"IDAT":
            idat.extend(payload)
        elif kind == b"IEND":
            break
    if not saw_ihdr or width <= 0 or height <= 0:
        raise ValueError("PNG has no valid IHDR")
    if bit_depth != 8 or interlace != 0:
        raise ValueError("unsupported PNG format (need 8-bit non-interlaced)")
    channels = {0: 1, 2: 3, 4: 2, 6: 4}.get(color_type)
    if channels is None:
        raise ValueError(f"unsupported PNG color type {color_type}")
    raw = zlib.decompress(bytes(idat))
    stride = width * channels
    expected = height * (1 + stride)
    if len(raw) < expected:
        raise ValueError("truncated PNG scanlines")
    bpp = channels
    prev = bytearray(stride)
    rgba = bytearray(width * height * 4)
    rp = 0
    for y in range(height):
        filt = raw[rp]
        rp += 1
        row = bytearray(raw[rp : rp + stride])
        rp += stride
        for x in range(stride):
            left = row[x - bpp] if x >= bpp else 0
            up = prev[x]
            up_left = prev[x - bpp] if x >= bpp else 0
            if filt == 1:
                row[x] = (row[x] + left) & 0xFF
            elif filt == 2:
                row[x] = (row[x] + up) & 0xFF
            elif filt == 3:
                row[x] = (row[x] + ((left + up) >> 1)) & 0xFF
            elif filt == 4:
                row[x] = (row[x] + _paeth(left, up, up_left)) & 0xFF
            elif filt != 0:
                raise ValueError(f"unsupported PNG filter {filt}")
        prev = row
        dst = y * width * 4
        if color_type == 6:
            rgba[dst : dst + width * 4] = row
        elif color_type == 2:
            for x in range(width):
                s = x * 3
                d = dst + x * 4
                rgba[d : d + 3] = row[s : s + 3]
                rgba[d + 3] = 255
        elif color_type == 0:
            for x in range(width):
                g = row[x]
                d = dst + x * 4
                rgba[d : d + 4] = bytes((g, g, g, 255))
        else:  # 4: gray + alpha
            for x in range(width):
                g, a = row[x * 2], row[x * 2 + 1]
                d = dst + x * 4
                rgba[d : d + 4] = bytes((g, g, g, a))
    return width, height, bytes(rgba)


def encode_png_rgba(width: int, height: int, rgba: bytes) -> bytes:
    """Encode opaque RGBA8 as a compact truecolor PNG (filters 0/1)."""
    def chunk(kind: bytes, payload: bytes) -> bytes:
        return (
            struct.pack(">I", len(payload))
            + kind
            + payload
            + struct.pack(">I", zlib.crc32(kind + payload) & 0xFFFFFFFF)
        )

    row_bytes = width * 3
    raw = bytearray()
    for y in range(height):
        base = y * width * 4
        row = bytearray(row_bytes)
        for x in range(width):
            src = base + x * 4
            dst = x * 3
            row[dst] = rgba[src]
            row[dst + 1] = rgba[src + 1]
            row[dst + 2] = rgba[src + 2]
        raw.append(0)
        raw.extend(row)
    return (
        PNG_SIGNATURE
        + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
        + chunk(b"IDAT", zlib.compress(bytes(raw), 6))
        + chunk(b"IEND", b"")
    )


def downscale_rgba8(
    rgba: bytes, width: int, height: int, max_width: int
) -> tuple[bytes, int, int]:
    """Box-filter downscale RGBA8 to at most max_width while keeping aspect ratio."""
    if max_width <= 0 or width <= max_width:
        return rgba, width, height
    dst_w = int(max_width)
    dst_h = max(1, int(round(height * dst_w / width)))
    out = bytearray(dst_w * dst_h * 4)
    for dy in range(dst_h):
        sy0 = (dy * height) // dst_h
        sy1 = max(sy0 + 1, ((dy + 1) * height) // dst_h)
        for dx in range(dst_w):
            sx0 = (dx * width) // dst_w
            sx1 = max(sx0 + 1, ((dx + 1) * width) // dst_w)
            sr = sg = sb = sa = count = 0
            for sy in range(sy0, min(sy1, height)):
                rowbase = sy * width * 4
                for sx in range(sx0, min(sx1, width)):
                    off = rowbase + sx * 4
                    sr += rgba[off]
                    sg += rgba[off + 1]
                    sb += rgba[off + 2]
                    sa += rgba[off + 3]
                    count += 1
            if count:
                half = count // 2
                d = (dy * dst_w + dx) * 4
                out[d] = (sr + half) // count
                out[d + 1] = (sg + half) // count
                out[d + 2] = (sb + half) // count
                out[d + 3] = (sa + half) // count
    return bytes(out), dst_w, dst_h


def maybe_downscale_png(data: bytes, max_width: int) -> tuple[bytes, int, int]:
    """Return PNG bytes/dimensions, downscaling when width exceeds max_width."""
    width, height = parse_png_dimensions(data)
    if max_width <= 0 or width <= max_width:
        return data, width, height
    width, height, rgba = decode_png_rgba(data)
    rgba, out_w, out_h = downscale_rgba8(rgba, width, height, max_width)
    return encode_png_rgba(out_w, out_h, rgba), out_w, out_h
