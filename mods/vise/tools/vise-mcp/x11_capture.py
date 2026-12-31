#!/usr/bin/env python3
"""X11/XWayland window capture helper for VISE DevBridge.

Runs on the host (not inside the game process) so Xlib is never loaded into the title.
Uses XComposite to capture the game window pixmap when possible, falling back to the root.
"""

from __future__ import annotations

import argparse
import ctypes
import ctypes.util
import json
import os
import pathlib
import sys
from typing import Any, Optional

import capture_image


class XImage(ctypes.Structure):
    _fields_ = [
        ("width", ctypes.c_int),
        ("height", ctypes.c_int),
        ("xoffset", ctypes.c_int),
        ("format", ctypes.c_int),
        ("data", ctypes.POINTER(ctypes.c_ubyte)),
        ("byte_order", ctypes.c_int),
        ("bitmap_unit", ctypes.c_int),
        ("bitmap_bit_order", ctypes.c_int),
        ("bitmap_pad", ctypes.c_int),
        ("depth", ctypes.c_int),
        ("bytes_per_line", ctypes.c_int),
        ("bits_per_pixel", ctypes.c_int),
        ("red_mask", ctypes.c_ulong),
        ("green_mask", ctypes.c_ulong),
        ("blue_mask", ctypes.c_ulong),
        ("f", ctypes.c_void_p),
        ("obdata", ctypes.c_void_p),
    ]


class X11:
    def __init__(self) -> None:
        self.x11 = ctypes.CDLL(ctypes.util.find_library("X11") or "libX11.so.6")
        try:
            self.comp = ctypes.CDLL(ctypes.util.find_library("Xcomposite") or "libXcomposite.so.1")
        except OSError:
            self.comp = None
        self.x11.XOpenDisplay.argtypes = [ctypes.c_char_p]
        self.x11.XOpenDisplay.restype = ctypes.c_void_p
        self.x11.XCloseDisplay.argtypes = [ctypes.c_void_p]
        self.x11.XDefaultRootWindow.argtypes = [ctypes.c_void_p]
        self.x11.XDefaultRootWindow.restype = ctypes.c_ulong
        self.x11.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
        self.x11.XInternAtom.restype = ctypes.c_ulong
        self.x11.XQueryTree.argtypes = [
            ctypes.c_void_p,
            ctypes.c_ulong,
            ctypes.POINTER(ctypes.c_ulong),
            ctypes.POINTER(ctypes.c_ulong),
            ctypes.POINTER(ctypes.POINTER(ctypes.c_ulong)),
            ctypes.POINTER(ctypes.c_uint),
        ]
        self.x11.XQueryTree.restype = ctypes.c_int
        self.x11.XGetWindowProperty.argtypes = [
            ctypes.c_void_p,
            ctypes.c_ulong,
            ctypes.c_ulong,
            ctypes.c_long,
            ctypes.c_long,
            ctypes.c_int,
            ctypes.c_ulong,
            ctypes.POINTER(ctypes.c_ulong),
            ctypes.POINTER(ctypes.c_int),
            ctypes.POINTER(ctypes.c_ulong),
            ctypes.POINTER(ctypes.c_ulong),
            ctypes.POINTER(ctypes.POINTER(ctypes.c_ubyte)),
        ]
        self.x11.XGetWindowProperty.restype = ctypes.c_int
        self.x11.XFree.argtypes = [ctypes.c_void_p]
        self.x11.XFree.restype = ctypes.c_int
        self.x11.XGetGeometry.argtypes = [
            ctypes.c_void_p,
            ctypes.c_ulong,
            ctypes.POINTER(ctypes.c_ulong),
            ctypes.POINTER(ctypes.c_int),
            ctypes.POINTER(ctypes.c_int),
            ctypes.POINTER(ctypes.c_uint),
            ctypes.POINTER(ctypes.c_uint),
            ctypes.POINTER(ctypes.c_uint),
            ctypes.POINTER(ctypes.c_uint),
        ]
        self.x11.XGetGeometry.restype = ctypes.c_int
        self.x11.XGetImage.argtypes = [
            ctypes.c_void_p,
            ctypes.c_ulong,
            ctypes.c_int,
            ctypes.c_int,
            ctypes.c_uint,
            ctypes.c_uint,
            ctypes.c_ulong,
            ctypes.c_int,
        ]
        self.x11.XGetImage.restype = ctypes.POINTER(XImage)
        self.x11.XDestroyImage.argtypes = [ctypes.POINTER(XImage)]
        self.x11.XDestroyImage.restype = ctypes.c_int
        self.x11.XFreePixmap.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
        self.x11.XFreePixmap.restype = ctypes.c_int
        # Python callbacks are safe here; suppress Xlib's default fatal error handler for
        # expected compositor conflicts (e.g. BadAccess on an already-redirected window).
        self.last_error: Optional[int] = None
        self._error_cb_type = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_void_p, ctypes.c_void_p)
        self._error_cb = self._error_cb_type(self._on_x_error)
        self.x11.XSetErrorHandler.argtypes = [self._error_cb_type]
        self.x11.XSetErrorHandler.restype = ctypes.c_void_p
        self.x11.XSetErrorHandler(self._error_cb)
        self.x11.XSync.argtypes = [ctypes.c_void_p, ctypes.c_int]
        self.x11.XSync.restype = ctypes.c_int
        if self.comp is not None:
            self.comp.XCompositeRedirectWindow.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int]
            self.comp.XCompositeNameWindowPixmap.argtypes = [ctypes.c_void_p, ctypes.c_ulong]
            self.comp.XCompositeNameWindowPixmap.restype = ctypes.c_ulong

    def _on_x_error(self, _display, _event) -> int:
        self.last_error = 1
        return 0


def _png(width: int, height: int, rgba: bytes) -> bytes:
    return capture_image.encode_png_rgba(width, height, rgba)


def _image_rgba(img: "ctypes._Pointer[XImage]") -> Optional[tuple[int, int, bytes]]:
    im = img.contents
    w, h = int(im.width), int(im.height)
    if w <= 0 or h <= 0 or w * h > 64 * 1024 * 1024:
        return None
    bpp = int(im.bits_per_pixel)
    stride = int(im.bytes_per_line)
    if bpp not in (24, 32):
        return None
    bpx = bpp // 8
    if stride < w * bpx:
        return None
    data = ctypes.string_at(im.data, stride * h)
    rm, gm, bm = int(im.red_mask), int(im.green_mask), int(im.blue_mask)

    def shift(mask: int) -> int:
        s = 0
        while mask and not (mask & 1):
            mask >>= 1
            s += 1
        return s

    def width(mask: int) -> int:
        n = 0
        while mask:
            n += mask & 1
            mask >>= 1
        return n

    rs, gs, bs = shift(rm), shift(gm), shift(bm)
    rw, gw, bw = width(rm), width(gm), width(bm)
    lsb = int(im.byte_order) == 0  # LSBFirst
    out = bytearray(w * h * 4)

    def chan(px: int, mask: int, s: int, nbits: int) -> int:
        if not mask or not nbits:
            return 0
        v = (px & mask) >> s
        maxv = (1 << nbits) - 1
        return (v * 255 + maxv // 2) // maxv

    for y in range(h):
        row = data[y * stride : (y + 1) * stride]
        dst = y * w * 4
        for x in range(w):
            px = 0
            base = x * bpx
            if lsb:
                for b in range(bpx):
                    px |= row[base + b] << (8 * b)
            else:
                for b in range(bpx):
                    px = (px << 8) | row[base + b]
            out[dst + x * 4] = chan(px, rm, rs, rw)
            out[dst + x * 4 + 1] = chan(px, gm, gs, gw)
            out[dst + x * 4 + 2] = chan(px, bm, bs, bw)
            out[dst + x * 4 + 3] = 255
    return w, h, bytes(out)


def _pid_windows(x: X11, dpy, root: int, pid_atom: int, cur: int, target_pid: int, out: list[int], depth: int = 0) -> None:
    if depth > 8:
        return
    r = ctypes.c_ulong()
    parent = ctypes.c_ulong()
    children = ctypes.POINTER(ctypes.c_ulong)()
    count = ctypes.c_uint()
    if not x.x11.XQueryTree(dpy, cur, ctypes.byref(r), ctypes.byref(parent), ctypes.byref(children), ctypes.byref(count)):
        return
    try:
        for i in range(count.value):
            win = int(children[i])
            # Check _NET_WM_PID; keep reasonably sized windows.
            actual_type = ctypes.c_ulong()
            actual_format = ctypes.c_int()
            nitems = ctypes.c_ulong()
            bytes_after = ctypes.c_ulong()
            data = ctypes.POINTER(ctypes.c_ubyte)()
            if x.x11.XGetWindowProperty(
                dpy, win, pid_atom, 0, 1, 0, 0,
                ctypes.byref(actual_type), ctypes.byref(actual_format),
                ctypes.byref(nitems), ctypes.byref(bytes_after), ctypes.byref(data),
            ) == 0 and data:
                try:
                    if actual_format.value == 32 and nitems.value >= 1 and ctypes.addressof(data.contents):
                        pid_val = ctypes.cast(data, ctypes.POINTER(ctypes.c_ulong)).contents.value
                        if int(pid_val) == target_pid:
                            rr = ctypes.c_ulong(); px = ctypes.c_int(); py = ctypes.c_int()
                            ww = ctypes.c_uint(); hh = ctypes.c_uint(); bw = ctypes.c_uint(); dd = ctypes.c_uint()
                            if x.x11.XGetGeometry(dpy, win, ctypes.byref(rr), ctypes.byref(px), ctypes.byref(py),
                                                  ctypes.byref(ww), ctypes.byref(hh), ctypes.byref(bw), ctypes.byref(dd)):
                                if ww.value >= 64 and hh.value >= 64:
                                    out.append(win)
                finally:
                    x.x11.XFree(data)
            _pid_windows(x, dpy, root, pid_atom, win, target_pid, out, depth + 1)
    finally:
        if children:
            x.x11.XFree(children)


def _image_nonblack(w: int, h: int, rgba: bytes) -> bool:
    """Reject empty/black captures so we can try another window/compositor path."""
    step = max(4, (w * h // 4096) * 4)
    for i in range(0, len(rgba), step):
        if rgba[i] or rgba[i + 1] or rgba[i + 2]:
            return True
    return False


def _write_capture(x: X11, dpy, win: int, root: int, out_path: pathlib.Path, max_width: int = 0) -> Optional[dict[str, Any]]:
    geom_root = ctypes.c_ulong(); gx = ctypes.c_int(); gy = ctypes.c_int()
    gw = ctypes.c_uint(); gh = ctypes.c_uint(); gb = ctypes.c_uint(); gd = ctypes.c_uint()
    if not x.x11.XGetGeometry(dpy, win, ctypes.byref(geom_root), ctypes.byref(gx), ctypes.byref(gy),
                              ctypes.byref(gw), ctypes.byref(gh), ctypes.byref(gb), ctypes.byref(gd)):
        return None
    if gw.value == 0 or gh.value == 0:
        return None

    def try_image(drawable: int, crop: str) -> Optional[dict[str, Any]]:
        x.last_error = None
        img = x.x11.XGetImage(dpy, drawable, 0, 0, gw.value, gh.value, 0xFFFFFFFFFFFFFFFF, 2)
        x.x11.XSync(dpy, 0)
        try:
            if not img or x.last_error:
                return None
            parsed = _image_rgba(img)
            if not parsed:
                return None
            w, h, rgba = parsed
            if not _image_nonblack(w, h, rgba):
                return None
            if max_width > 0 and w > max_width:
                rgba, w, h = capture_image.downscale_rgba8(rgba, w, h, max_width)
            out_path.parent.mkdir(parents=True, exist_ok=True)
            out_path.write_bytes(_png(w, h, rgba))
            return {
                "ok": True,
                "backend": "x11",
                "scope": "composited",
                "crop": crop,
                "overlays_included": True,
                "width": w,
                "height": h,
                "path": str(out_path),
                "bytes": out_path.stat().st_size,
            }
        finally:
            if img:
                x.x11.XDestroyImage(img)

    # Prefer direct window capture: works on KWin/XWayland where KWin already owns the
    # Composite redirect (a second XCompositeRedirectWindow would return BadAccess).
    result = try_image(win, "root" if win == root else "window")
    if result is not None:
        return result

    # Fall back to XComposite for regular X11 compositors when the caller can own the redirect.
    pixmap = 0
    if x.comp is not None and win != root:
        x.last_error = None
        x.comp.XCompositeRedirectWindow(dpy, win, 1)  # Automatic
        x.x11.XSync(dpy, 0)
        redirect_error = x.last_error is not None
        x.last_error = None
        pixmap = int(x.comp.XCompositeNameWindowPixmap(dpy, win))
        x.x11.XSync(dpy, 0)
        if redirect_error or x.last_error or not pixmap:
            if pixmap:
                x.x11.XFreePixmap(dpy, pixmap)
            pixmap = 0
    if pixmap:
        try:
            result = try_image(pixmap, "window")
            if result is not None:
                return result
        finally:
            x.x11.XFreePixmap(dpy, pixmap)
    return None


def capture(pid: Optional[int], out_path: pathlib.Path, max_width: int = 0) -> dict[str, Any]:
    x = X11()
    dpy = x.x11.XOpenDisplay(None)
    if not dpy:
        raise RuntimeError("cannot open X11 DISPLAY")
    try:
        root = int(x.x11.XDefaultRootWindow(dpy))
        wins: list[int] = []
        if pid and pid > 0:
            atom = int(x.x11.XInternAtom(dpy, b"_NET_WM_PID", 1))
            if atom:
                _pid_windows(x, dpy, root, atom, root, pid, wins)
            if not wins:
                raise RuntimeError(
                    f"no X11/XWayland window found for PID {pid} (is the game running native Wayland? use the portal helper)"
                )
        else:
            wins = [root]
        for win in wins:
            result = _write_capture(x, dpy, win, root, out_path, max_width)
            if result is not None:
                return result
        raise RuntimeError("no X11 window captured")
    finally:
        x.x11.XCloseDisplay(dpy)


def main(argv: Optional[list[str]] = None) -> int:
    parser = argparse.ArgumentParser(description="X11/XWayland capture helper for VISE")
    sub = parser.add_subparsers(dest="cmd", required=True)
    cap = sub.add_parser("capture")
    cap.add_argument("out")
    cap.add_argument("--pid", type=int, default=None)
    cap.add_argument("--max-width", type=int, default=0)
    args = parser.parse_args(argv)
    try:
        max_width = max(64, min(7680, args.max_width)) if args.max_width and args.max_width > 0 else 0
        meta = capture(args.pid, pathlib.Path(args.out).expanduser(), max_width=max_width)
        print(json.dumps(meta))
        return 0
    except Exception as exc:
        print(f"x11_capture: {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
