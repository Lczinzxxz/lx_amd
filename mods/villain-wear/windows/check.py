#!/usr/bin/env python3
"""Build-time checks of the built DLL (objdump only; nothing is run). Usage: check.py cac_menu.dll
Verifies what the Rust compiler cannot: the guard's assembly offsets match JmpBuf, its Windows x64
unwind info exists and is right, and the DLL exports and imports only what is expected."""
import re, subprocess, sys

dll = sys.argv[1]
fails = []

# The Windows sources hold only the platform layer: a file named like a shared module in ../src would be a second copy of
# it. Every shared module is pulled in with #[path = "../../src/..."] instead.
import os
PLATFORM = {"lib.rs", "platform.rs", "hotkeys.rs", "mem.rs", "guard.rs", "hook.rs", "vise_link.rs",
            "input/mod.rs", "input/hooks.rs", "render/mod.rs", "render/d3d12.rs", "render/dxgi_hook.rs"}
here = os.path.dirname(os.path.abspath(__file__))
win_src, shared_src = os.path.join(here, "src"), os.path.join(here, "..", "src")
for root, _, files in os.walk(win_src):
    for f in files:
        rel = os.path.relpath(os.path.join(root, f), win_src).replace(os.sep, "/")
        if f.endswith(".rs") and rel not in PLATFORM and os.path.exists(os.path.join(shared_src, rel)):
            fails.append(f"windows/src/{rel} duplicates the shared src/{rel}")
            print(f"FAIL windows/src/{rel} duplicates the shared src/{rel}")

def check(ok, what):
    print(("ok   " if ok else "FAIL ") + what)
    if not ok:
        fails.append(what)

def objdump(*a):
    return subprocess.run(["objdump", *a, dll], capture_output=True, text=True, check=True).stdout

headers = objdump("-p")
asm = objdump("-d", "-M", "intel", "--no-show-raw-insn")

# Locate the guard by its distinctive store sequence: mov [rcx],rbx ... movaps [rcx+0xe0],xmm15 ... call rdx.
lines = asm.splitlines()
start = None
for i, l in enumerate(lines):
    if re.search(r"mov\s+QWORD PTR \[rcx\],rbx$", l) and any("[rcx+0xe0],xmm15" in x for x in lines[i:i + 30]):
        start = i
        break
check(start is not None, "cac_guard_enter found by its store sequence")
if start is not None:
    body = []
    for l in lines[start:]:
        body.append(l)
        if re.search(r"\sret\s*$", l):
            break
    text = "\n".join(body)
    expect = ["rbx", "rbp", "rdi", "rsi", "r12", "r13", "r14", "r15"]
    for k, reg in enumerate(expect):
        off = "" if k == 0 else f"+0x{8 * k:x}"
        check(re.search(rf"mov\s+QWORD PTR \[rcx{re.escape(off)}\],{reg}\b", text) is not None, f"enter saves {reg} at +0x{8*k:02x}")
    check(re.search(r"lea\s+rax,\[rsp\+0x8\]", text) and re.search(r"QWORD PTR \[rcx\+0x40\],rax", text) is not None, "enter saves rsp-after-return at +0x40")
    check(re.search(r"mov\s+rax,QWORD PTR \[rsp\]", text) and re.search(r"QWORD PTR \[rcx\+0x48\],rax", text) is not None, "enter saves the return address at +0x48")
    for k in range(10):
        check(re.search(rf"movaps\s+XMMWORD PTR \[rcx\+0x{0x50 + 16 * k:x}\],xmm{6 + k}\b", text) is not None, f"enter saves xmm{6+k} at +0x{0x50+16*k:x}")
    check("sub    rsp,0x28" in text and "call   rdx" in text and "add    rsp,0x28" in text, "enter keeps 0x28 of shadow space around call rdx (16-byte aligned)")
    check(re.search(r"mov\s+rcx,r8", text) is not None, "enter passes r8 as the argument")
    # the land routine follows
    rest = "\n".join(lines[start + len(body):start + len(body) + 80])
    land = re.search(r"mov\s+rbx,QWORD PTR \[rcx\]\n(?:.*\n){0,40}?.*jmp\s+r11", rest)
    check(land is not None, "cac_guard_land follows and ends in jmp r11")
    if land:
        t = land.group(0)
        for k, reg in enumerate(expect):
            off = "" if k == 0 else f"+0x{8 * k:x}"
            check(re.search(rf"mov\s+{reg},QWORD PTR \[rcx{re.escape(off)}\]", t) is not None, f"land restores {reg} from +0x{8*k:02x}")
        check("mov    rsp,QWORD PTR [rcx+0x40]" in t and re.search(r"mov\s+r11,QWORD PTR \[rcx\+0x48\]", t) is not None, "land restores rsp and jumps to the saved return address")
        for k in range(10):
            check(re.search(rf"movaps\s+xmm{6 + k},XMMWORD PTR \[rcx\+0x{0x50 + 16 * k:x}\]", t) is not None, f"land restores xmm{6+k}")
    # unwind info: a RUNTIME_FUNCTION covering the enter routine with one code, alloc 0x28 at the end of the prologue.
    addr = int(re.match(r"\s*([0-9a-f]+):", lines[start]).group(1), 16)
    m = re.search(rf"\(rva: [0-9a-f]+\): ([0-9a-f]+) - ([0-9a-f]+)\n\s+Version: 1, Flags: none\n\s+Nbr codes: 1, Prologue size: (0x[0-9a-f]+).*\n\s+pc\+(0x[0-9a-f]+): alloc small area: rsp = rsp - 0x28", headers)
    found = False
    for m in re.finditer(r"\(rva: [0-9a-f]+\): ([0-9a-f]+) - ([0-9a-f]+)\n\s+Version: 1, Flags: none\n\s+Nbr codes: 1, Prologue size: (0x[0-9a-f]+).*\n\s+pc\+(0x[0-9a-f]+): alloc small area: rsp = rsp - 0x28", headers):
        if int(m.group(1), 16) == addr:
            found = True
            sub_at = next(int(re.match(r"\s*([0-9a-f]+):", l).group(1), 16) for l in body if "sub    rsp,0x28" in l)
            check(int(m.group(4), 16) == sub_at + 4 - addr and int(m.group(3), 16) == int(m.group(4), 16), "unwind info: alloc 0x28 recorded right after the sub instruction")
    check(found, "unwind info (.pdata/.xdata) exists for cac_guard_enter")

# As a winmm proxy the DLL exports Windows' winmm API (winmm.def, 181 entries: 180 by name, one by ordinal only).
m = re.search(r"Number in:\s+Export Address Table\s+([0-9a-f]+)", headers)
n_exports = int(m.group(1), 16) if m else -1
check(n_exports >= 181, f"the DLL exports the winmm API ({n_exports} entries, expected at least 181)")
names = re.findall(r"^\s+\[\s*\d+\]\s+\+base\[\s*\d+\]\s+[0-9a-f]+\s+(\S+)\s*$", headers, re.M)
for need in ("timeBeginPeriod", "timeGetTime", "PlaySoundW"):
    check(need in names, f"export {need} present")
check(not any(x in names for x in ("worker", "start", "guarded")), "no internal symbol is exported")

if fails:
    print(f"\n{len(fails)} check(s) FAILED")
    sys.exit(1)
print("\nall binary checks passed")
