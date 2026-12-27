#!/usr/bin/env python3
"""Compare JIT cache modes. Pass additional fixed-output JavaScript files as arguments."""
import os
from pathlib import Path
import statistics
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
DEFAULT_BS = HERE.parent / "target" / "release" / ("bs.exe" if os.name == "nt" else "bs")
BS = os.environ.get("BS", str(DEFAULT_BS))
BASE_ENV = {k: v for k, v in os.environ.items() if not k.upper().startswith("BRIMSTONE_JIT_")}


def run(script, cache=None, diagnostic=False):
    env = BASE_ENV.copy()
    if cache is not None:
        env["BRIMSTONE_JIT_CACHE_DIR"] = str(cache)
    if diagnostic:
        env["BRIMSTONE_JIT_TIMING"] = "1"
    start = time.perf_counter()
    p = subprocess.run([BS, "--jit", str(script)], env=env, capture_output=True, timeout=120)
    elapsed = (time.perf_counter() - start) * 1000
    return elapsed, p


def cache_size(path):
    return sum(p.stat().st_size for p in path.rglob("*") if p.is_file())


def compare(script, runs):
    expected = None

    def checked(cache=None, diagnostic=False):
        nonlocal expected
        ms, p = run(script, cache, diagnostic)
        result = (p.returncode, p.stdout)
        if p.returncode != 0:
            raise RuntimeError(f"{script}: exit {p.returncode}: {p.stderr.decode(errors='replace')}")
        if expected is None:
            expected = result
        elif result != expected:
            raise RuntimeError(f"{script}: output or exit code differs: {result!r} != {expected!r}")
        return ms, p.stderr.decode(errors="replace")

    samples = {mode: [] for mode in ("disabled", "first", "reuse")}
    sizes = []
    for i in range(runs):
        with tempfile.TemporaryDirectory(prefix="brim-jit-") as tmp:
            cache = Path(tmp)
            if i % 2 == 0:
                samples["disabled"].append(checked()[0])
            samples["first"].append(checked(cache)[0])
            samples["reuse"].append(checked(cache)[0])
            sizes.append(cache_size(cache))
            if i % 2:
                samples["disabled"].append(checked()[0])

    print(f"{script}: " + "  ".join(
        f"{mode}={statistics.median(times):.2f} ms" for mode, times in samples.items()
    ) + f"  cache={statistics.median(sizes):.0f} bytes")
    # Diagnostics use a separate cache and never contribute to the timings above.
    with tempfile.TemporaryDirectory(prefix="brim-jit-diag-") as tmp:
        for mode, cache in (("disabled", None), ("first", Path(tmp)), ("reuse", Path(tmp))):
            _, stderr = checked(cache, diagnostic=True)
            lines = stderr.splitlines()
            print(f"  {mode}: jit-timing={sum(line.startswith('jit-timing ') for line in lines)}"
                  f" jit-cache-hit={sum(line.startswith('jit-cache-hit ') for line in lines)}")


def verify():
    """Use distinct processes so a hit cannot come from the VM code cache."""
    with tempfile.TemporaryDirectory(prefix="brim-jit-check-") as tmp:
        cache = Path(tmp) / "cache"
        script = Path(tmp) / "test.js"

        def check(literal, expected, hit):
            script.write_text(
                "function f(){let s=0;for(let i=0;i<10000;i++)s+="
                + literal + ";return s} console.log(f());", encoding="utf-8"
            )
            _, p = run(script, cache, diagnostic=True)
            reused = b"jit-cache-hit " in p.stderr
            if p.returncode or p.stdout.strip() != expected or reused != hit:
                raise RuntimeError((literal, hit, p.returncode, p.stdout, p.stderr))

        check("1.25", b"12500", False)
        check("1.25", b"12500", True)
        # Identical bytecode, different constant table.
        check("2.25", b"22500", False)
        check("2.25", b"22500", True)
        path = cache / "container.jitcache"
        # A partial tail leaves earlier records readable. A miss must fall
        # back to compilation without appending past the damaged record.
        data = path.read_bytes()[:-1]
        path.write_bytes(data)
        check("1.25", b"12500", True)
        check("2.25", b"22500", False)
        if path.read_bytes() != data:
            raise RuntimeError("appended to a truncated container")
        print("cache reuse, constant separation and partial-tail fallback passed")


def main():
    if sys.argv[1:] == ["--verify"]:
        verify()
        return
    runs = int(os.environ.get("RUNS", "5"))
    if runs < 1:
        raise ValueError("RUNS must be positive")
    scripts = [HERE / "micro" / name for name in ("compile_many.js", "manycold.js")]
    scripts.extend(Path(arg).resolve() for arg in sys.argv[1:])
    for script in scripts:
        compare(script, runs)


if __name__ == "__main__":
    main()
