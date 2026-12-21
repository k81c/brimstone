#!/usr/bin/env python3
"""Run bench.js under bs variants, print per-case ms (best of process runs)."""
import os, subprocess, sys, json

from pathlib import Path
_HERE = Path(__file__).resolve().parent
BS = os.environ.get("BS", str(_HERE.parent / "target" / "release" / "bs"))
BENCH = str(_HERE / "bench.js")

VARIANTS = {
    "interp": ([], {}),
    "jit": (["--jit"], {}),
    "jit-link": (["--jit"], {"BRIMSTONE_JIT_DIRECT_LINK": "1"}),
    "jit-auto": (["--jit"], {"BRIMSTONE_JIT_DIRECT_LINK": "auto"}),
    "jit-wide": (["--jit"], {"BRIMSTONE_JIT_DIRECT_LINK": "wide"}),
    "jit-nofn": (["--jit"], {"BRIMSTONE_JIT_FUNCTION_THRESHOLD": "0"}),
    "jit-store": (["--jit", "--jit-set-named-property-resume",
                   "--jit-set-named-property-combined"], {}),
    "jit-full": (["--jit", "--jit-set-named-property-resume",
                  "--jit-set-named-property-combined",
                  "--jit-adaptive-backoff"],
                 {"BRIMSTONE_JIT_DIRECT_LINK": "auto"}),
}

def run_once(args, env_extra, extra_args=()):
    env = dict(os.environ)
    env.update(env_extra)
    p = subprocess.run([BS, *args, *extra_args, BENCH],
                       capture_output=True, text=True, env=env, timeout=600)
    if p.returncode != 0:
        print("FAILED", args, env_extra, p.returncode)
        print(p.stdout[-2000:]); print(p.stderr[-4000:])
        sys.exit(1)
    out = {}
    for line in p.stdout.splitlines():
        parts = line.split()
        if len(parts) >= 2:
            out[parts[0]] = (float(parts[1]), parts[2] if len(parts) > 2 else "")
    return out, p.stderr

def main():
    names = sys.argv[1:] or ["interp", "jit"]
    runs = int(os.environ.get("RUNS", "2"))
    # Interleave variants so CPU throttling episodes hit all of them.
    results = {name: None for name in names}
    for _ in range(runs):
        for name in names:
            args, env = VARIANTS[name]
            out, _ = run_once(args, env)
            best = results[name]
            if best is None:
                results[name] = out
            else:
                for k, (ms, res) in out.items():
                    if ms < best[k][0]:
                        best[k] = (ms, res)
                    assert best[k][1] == res, (name, k, best[k], res)
    cases = [c for c in results[names[0]] if c != "TOTAL"]
    for name in names:
        results[name]["TOTAL"] = (sum(results[name][c][0] for c in cases), "")
    cases.append("TOTAL")
    print(f"{'case':<14}" + "".join(f"{n:>12}" for n in names))
    for c in cases:
        print(f"{c:<14}" + "".join(f"{results[n][c][0]:>12.0f}" for n in names))
    if len(names) > 1:
        base = names[0]
        for n in names[1:]:
            t = results[base]["TOTAL"][0] / max(results[n]["TOTAL"][0], 1)
            print(f"{n} vs {base}: {t:.2f}x total")

if __name__ == "__main__":
    main()
