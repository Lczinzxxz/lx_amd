#!/usr/bin/env python3
"""Reads fur_capture dumps (fur-capture/*.bin, VWFURCAP1 + FC chunks) of genital layers and prints, per vertex block,
the stream table, the bind-space bounds and the UV0 range of the vertices nearest the body's centre line in the
crotch, so NSFWear's lip recolour (shaders.rs recolour_vulva) can paint each shape's own lip texels.

Usage: python3 -I uv_regions.py <fur-capture dir or .bin files>

Vertex block layout (mesh_patch_logic vb_count): u32 0x4042 at +0; stream table u32 slots at +4..+0x5C, each
(offset >> 8) * 2 = byte offset of a stream, low byte = format; positions are 8-byte quantised words from +0x80 with
offset/rot/scale at +0x60..+0x80 (the meshpatch payload header). Which slot holds UV0 is not pinned down: every
stream whose stride is 4 bytes is tried as two half-floats, and those whose values all fall in [-0.05, 1.05] are
reported as UV candidates.
"""
import struct
import sys
from pathlib import Path


def chunks(b):
    i = b.find(b"FC")
    while i >= 0 and i + 3 <= len(b) and b[i:i + 2] == b"FC":
        tl = b[i + 2]
        h = i + 3 + tl
        if h + 12 > len(b):
            return
        tag = b[i + 3:h].decode("utf-8", "replace")
        at, ln = struct.unpack_from("<QI", b, h)
        if h + 12 + ln > len(b):
            return
        yield tag, at, b[h + 12:h + 12 + ln]
        i = h + 12 + ln


def positions(vb, n):
    off = struct.unpack_from("<3f", vb, 0x60)
    rot = struct.unpack_from("<I", vb, 0x6C)[0]
    sc = struct.unpack_from("<3f", vb, 0x70)
    out = []
    for k in range(n):
        o = 0x80 + k * 8
        if o + 8 > len(vb):
            break
        w0, w1, w2, w3 = struct.unpack_from("<4H", vb, o)
        c = [(w1 << 8) | (w0 >> 8), (w2 << 8) | (w0 & 255), w3]
        s = [c[j] * sc[j] + off[j] for j in range(3)]
        out.append([-s[2], s[1], s[0]] if rot == 0 else [s[1], s[2], s[0]] if rot == 1 else s)
    return out


def streams(vb):
    t = []
    for s in range(1, 23):
        v = struct.unpack_from("<I", vb, s * 4)[0]
        if v and s * 4 < 0x5C:
            t.append((s, (v >> 8) * 2, v & 0xFF))
    return sorted(t, key=lambda x: x[1])


def half(b, o):
    return struct.unpack_from("<e", b, o)[0]


def report(name, tag, vb):
    if len(vb) < 0x80 or struct.unpack_from("<I", vb, 0)[0] != 0x4042:
        return
    st = streams(vb)
    first = min((o for _, o, _ in st if o > 0x80), default=None)
    if first is None:
        return
    n = (first - 0x80) // 8
    pos = positions(vb, n)
    print(f"\n{name} {tag} verts {n}")
    print("  streams " + " ".join(f"s{s}@{o:#x}/f{f:02x}" for s, o, f in st))
    xs, ys, zs = zip(*pos)
    print(f"  bind X {min(xs):.3f}..{max(xs):.3f} Y {min(ys):.3f}..{max(ys):.3f} Z {min(zs):.3f}..{max(zs):.3f}")
    offs = [o for _, o, _ in st] + [len(vb)]
    for (s, o, f), nxt in zip(st, offs[1:]):
        stride = (nxt - o) // n if n else 0
        if stride != 4 or o + 4 * n > len(vb):
            continue
        uv = [(half(vb, o + 4 * k), half(vb, o + 4 * k + 2)) for k in range(n)]
        if not all(-0.05 <= u <= 1.05 and -0.05 <= v <= 1.05 for u, v in uv):
            continue
        # lip area: the centre-line band of the mesh's lowest, front-most part
        zlo = min(zs)
        lip = [uv[k] for k, p in enumerate(pos) if abs(p[0]) < 0.02 and p[2] < zlo + 0.06]
        us, vs = zip(*uv)
        print(f"  UV candidate s{s} f{f:02x}: all U {min(us):.4f}..{max(us):.4f} V {min(vs):.4f}..{max(vs):.4f}")
        if lip:
            lu, lv = zip(*lip)
            print(f"    centre-line lip verts {len(lip)}: U {min(lu):.4f}..{max(lu):.4f} V {min(lv):.4f}..{max(lv):.4f}")


def main(args):
    files = []
    for a in args or ["."]:
        p = Path(a)
        files += sorted(p.glob("*.bin")) if p.is_dir() else [p]
    for f in files:
        b = f.read_bytes()
        if not b.startswith(b"VWFURCAP1"):
            continue
        for tag, _, data in chunks(b):
            if tag.startswith("vb:"):
                report(f.name, tag, data)


if __name__ == "__main__":
    main(sys.argv[1:])
