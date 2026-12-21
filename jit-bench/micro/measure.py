#!/usr/bin/env python3
"""Interleaved median measurement: measure.py <script> [runs] [keys...]
Runs interp and jit alternately, prints median ms per kernel + checksum check."""
import os, subprocess, sys, statistics
from pathlib import Path
_HERE=Path(__file__).resolve().parent
BS = os.environ.get("BS", str(_HERE.parent.parent / "target" / "release" / "bs"))
script = sys.argv[1]
runs = int(sys.argv[2]) if len(sys.argv) > 2 else 5
keys = sys.argv[3:]
data = {"interp": {}, "jit": {}}
checks = {}
for _ in range(runs):
    for name, args in [("interp", []), ("jit", ["--jit"])]:
        p = subprocess.run([BS, *args, script], capture_output=True, text=True, timeout=600)
        if p.returncode != 0:
            print("FAILED", name, p.stdout[-1000:], p.stderr[-2000:]); sys.exit(1)
        for line in p.stdout.splitlines():
            parts = line.split()
            if len(parts) >= 3:
                data[name].setdefault(parts[0], []).append(float(parts[1]))
                checks.setdefault(parts[0], set()).add(parts[2])
for k in (keys or data["jit"].keys()):
    if k not in data["jit"]: continue
    i = statistics.median(data["interp"][k]); j = statistics.median(data["jit"][k])
    ok = "OK" if len(checks[k]) == 1 else "CHECKSUM-DIFF " + str(checks[k])
    print(f"{k:16s} interp {i:8.0f} jit {j:8.0f} ratio {i/j if j else 0:.2f}x {ok}")
