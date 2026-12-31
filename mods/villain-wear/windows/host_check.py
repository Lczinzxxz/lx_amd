#!/usr/bin/env python3
"""Offline check that a Windows host folder will load this build, without running anything.

    python3 host_check.py [--dll cac_menu.dll] [--title game_scarlett_master.exe] HOST_FOLDER...

For each host folder (where the runtime's .exe files are):
  - every winmm.dll function an .exe imports is exported by the built proxy (otherwise the host fails to start);
  - with vise_core.dll present, the proxy exports vw_vise_attach (VISE's attach entry);
  - a winmm.dll already in the folder or its parent is reported: ours (it exports VILLAIN_WEAR_ATTRIBUTION) or another;
  - each .exe is searched for the renderer callback chain src/face_refresh.rs follows (a NOTE when absent: face mesh
    sliders then write the head but the renderer never re-uploads it).
With --title, the title's PE header (machine, timestamp, size of image) is compared with src/ident.rs.
Exit status 1 when any check fails.
"""

import argparse
import re
import struct
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEFAULT_DLL = HERE / "target/x86_64-pc-windows-msvc/release/cac_menu.dll"
IDENT = HERE.parent / "src/ident.rs"
FACE_REFRESH = HERE / "src/face_refresh.rs"


class Pe:
    def __init__(self, path):
        self.d = Path(path).read_bytes()
        d = self.d
        if d[:2] != b"MZ":
            raise ValueError(f"{path}: not a PE file")
        self.pe = struct.unpack_from("<I", d, 0x3C)[0]
        if d[self.pe:self.pe + 4] != b"PE\0\0":
            raise ValueError(f"{path}: not a PE file")
        count, opt_size = struct.unpack_from("<H", d, self.pe + 6)[0], struct.unpack_from("<H", d, self.pe + 20)[0]
        opt = self.pe + 24
        self.dirs = opt + (112 if struct.unpack_from("<H", d, opt)[0] == 0x20B else 96)
        self.sections = [struct.unpack_from("<IIII", d, opt + opt_size + i * 40 + 8) for i in range(count)]

    def off(self, rva):
        for vsize, va, rsize, raw in self.sections:
            if va <= rva < va + max(vsize, rsize):
                return rva - va + raw
        raise ValueError(f"rva {rva:#x} is in no section")

    def cstr(self, o):
        return self.d[o:self.d.index(b"\0", o)].decode("ascii", "replace")

    def dir(self, i):
        return struct.unpack_from("<II", self.d, self.dirs + 8 * i)

    def imports(self, dll):
        rva, _ = self.dir(1)
        names, o = [], self.off(rva) if rva else None
        while o is not None:
            ilt, _, _, name, iat = struct.unpack_from("<IIIII", self.d, o)
            if not name:
                break
            if self.cstr(self.off(name)).lower() == dll:
                t = self.off(ilt or iat)
                while v := struct.unpack_from("<Q", self.d, t)[0]:
                    names.append(f"#{v & 0xFFFF}" if v >> 63 else self.cstr(self.off(v & 0x7FFFFFFF) + 2))
                    t += 8
            o += 20
        return names

    def exports(self):
        rva, _ = self.dir(0)
        if not rva:
            return set()
        o = self.off(rva)
        count, table = struct.unpack_from("<I", self.d, o + 24)[0], self.off(struct.unpack_from("<I", self.d, o + 32)[0])
        return {self.cstr(self.off(struct.unpack_from("<I", self.d, table + 4 * i)[0])) for i in range(count)}


def ident_header():
    text = IDENT.read_text()
    get = lambda name: int(re.search(rf"pub const {name}: u\d+ = (0x[0-9A-Fa-f_]+);", text).group(1).replace("_", ""), 16)
    return get("GAME_MACHINE"), get("GAME_TIMESTAMP"), get("GAME_SIZE_OF_IMAGE")


def face_patterns():
    """The byte patterns of src/face_refresh.rs (ANY = any byte), so the check never drifts from the DLL."""
    text = FACE_REFRESH.read_text()
    return {m.group(1): [None if t == "ANY" else int(t, 16) for t in re.findall(r"ANY|0x[0-9A-Fa-f]+", m.group(2))]
            for m in re.finditer(r"const (\w+): \[u16; \d+\] = \[([^\]]*)\];", text)}


def face_chain(pe, pats):
    """Mirror of face_refresh::check_callback, statically: copy-callback hit, its window globals laid out in a row,
    and a range update of a known layout. Returns a description of the chain, or None."""
    d = pe.d
    rx = lambda pat: re.compile(b"".join(b"." if v is None else re.escape(bytes([v])) for v in pat), re.S)
    fits = lambda o, pat: o is not None and o + len(pat) <= len(d) and all(v is None or d[o + i] == v for i, v in enumerate(pat))

    def rva(off):
        for vsize, va, rsize, raw in pe.sections:
            if raw <= off < raw + rsize:
                return off - raw + va

    def off(r):
        try:
            return pe.off(r)
        except ValueError:
            return None

    target = lambda o, k: rva(o) + k + 4 + struct.unpack_from("<i", d, o + k)[0]
    for name, first, fill in (("VERTEX_COPY", 0x56, 0x82), ("SPLIT_COPY", 0x54, 0x96)):
        for hit in rx(pats[name]).finditer(d):
            o = hit.start()
            win = target(o, first)
            if target(o, first + 10) != win + 8 or target(o, first + 20) != win + 16:
                continue
            upd = off(target(o, fill))
            if name == "VERTEX_COPY":
                for u in ("UPDATE", "UPDATE_RBX", "UPDATE_R15", "UPDATE_077", "UPDATE_081"):
                    if fits(upd, pats[u]):
                        return f"copy callback rva {rva(o):#x}, range update {u} rva {target(o, fill):#x}"
            elif fits(off(target(o, 0x8A)), pats["NOTE_WINDOWS"]) and fits(upd, pats["UPDATE_PIECES"]):
                return f"split copy callback rva {rva(o):#x}, piece update rva {target(o, fill):#x}"
    return None


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--dll", default=DEFAULT_DLL, type=Path)
    ap.add_argument("--title", type=Path)
    ap.add_argument("hosts", nargs="*", type=Path)
    a = ap.parse_args()
    failed = False

    def say(ok, text):
        nonlocal failed
        failed |= ok is False
        print({True: "[OK]  ", False: "[FAIL]", None: "[NOTE]"}[ok], text)

    exports = Pe(a.dll).exports()
    pats = face_patterns()
    print(f"proxy {a.dll} ({len(exports)} exports)")
    if a.title:
        pe = Pe(a.title)
        got = (struct.unpack_from("<H", pe.d, pe.pe + 4)[0], struct.unpack_from("<I", pe.d, pe.pe + 8)[0],
               struct.unpack_from("<I", pe.d, pe.pe + 24 + 56)[0])
        want = ident_header()
        say(got == want, f"title {a.title.name}: machine/timestamp/size {tuple(map(hex, got))}, this build wants {tuple(map(hex, want))}")
    for host in a.hosts:
        exes = sorted(host.glob("*.exe"))
        if not exes:
            say(False, f"{host}: no .exe")
        for exe in exes:
            try:
                wanted = Pe(exe).imports("winmm.dll")
            except ValueError as e:
                say(None, str(e))
                continue
            missing = [n for n in wanted if n not in exports]
            if not wanted:
                say(None, f"{exe.name}: does not import winmm.dll, so the proxy does not load beside it")
            else:
                say(not missing, f"{exe.name}: imports {', '.join(wanted)} from winmm.dll" + (f"; MISSING {', '.join(missing)}" if missing else ""))
                chain = face_chain(Pe(exe), pats)
                say(True if chain else None, f"{exe.name}: face refresh " + (chain or "chain not found, face mesh sliders will not show"))
        if (host / "vise_core.dll").exists():
            say("vw_vise_attach" in exports, "vise_core.dll present: proxy exports vw_vise_attach")
        for folder in (host, host.parent):
            proxy = folder / "winmm.dll"
            if proxy.exists():
                ours = "VILLAIN_WEAR_ATTRIBUTION" in Pe(proxy).exports()
                say(None, f"{proxy}: {'a Villain Wear build' if ours else 'ANOTHER winmm.dll, which ours would replace'}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
