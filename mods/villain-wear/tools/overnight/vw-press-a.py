#!/usr/bin/env python3
"""Taps A on a virtual pad when a VODKA title menu is ready, for the unattended VODKA smoke (vw-vodka-smoke.sh).

The pad comes from ~/larp-test/tools/press-a-when-ready.py (make_pad, tap_a), loaded by path and not changed. Ready
is either host's "pipelines are made" line: VODKA 0.5.x-0.7.x "every queued one is made, the title gets its input",
VODKA 0.8.1 "pipelines: startup queue drained" (12-19: the older script waits forever on 0.8.1). Then A is tapped
at +1, +3 and +5 s, as PengVIn's own scripted menu keys (dev.keys.menu=1:Enter,3:Enter,5:Enter).

usage: vw-press-a.py PLAY_LOG [--timeout 900]
"""
import argparse, importlib.util, os, re, sys, time

READY = ("every queued one is made, the title gets its input", "pipelines: startup queue drained")
ANSI = re.compile(r"\x1b\[[0-9;]*m")


def pad_module():
    path = os.path.expanduser("~/larp-test/tools/press-a-when-ready.py")
    spec = importlib.util.spec_from_file_location("press_a_when_ready", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("log")
    ap.add_argument("--timeout", type=float, default=900.0)
    a = ap.parse_args()
    pa = pad_module()
    pad = pa.make_pad()
    made = time.time()
    print(f"vw-press-a: pad ready, waiting for {a.log} (timeout {a.timeout:.0f} s)", flush=True)
    end = time.time() + a.timeout
    pos = 0
    while time.time() < end:
        try:
            with open(a.log, "r", errors="replace") as f:
                f.seek(pos)
                chunk = f.read()
                pos = f.tell()
        except FileNotFoundError:
            chunk = ""
        if any(r in ANSI.sub("", chunk) for r in READY):
            # a pad made just now needs a moment before the title's input layer lists it
            t0 = max(time.time(), made + 3.0)
            for at in (1.0, 3.0, 5.0):
                time.sleep(max(0.0, t0 + at - time.time()))
                pa.tap_a(pad)
                print(f"vw-press-a: A at +{at:.0f} s", flush=True)
            # keep the pad plugged in: a pad that vanishes can pause the title (the smoke script stops this process)
            while time.time() < end:
                time.sleep(5)
            return 0
        time.sleep(0.5)
    print("vw-press-a: timeout, no ready line", flush=True)
    return 1


if __name__ == "__main__":
    sys.exit(main())
