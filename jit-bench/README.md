# JIT bench data and notes

Measurement scripts, micro benchmarks, and design/measurement notes for the
`jit/perf` branch. The Rust JIT tests also run `micro/predicate_correct.js`.
The timing scripts are standalone.

## Contents

- `bench.js` — 18-kernel pure-compute bench. Run via `run.py`
  (interleaved interp/jit, checksum-checked; `RUNS=5 python3 run.py`).
- `realworld.js` — 13-kernel app-shaped bench. Run via `run_realworld.py`
  (median of 3 interleaved).
- `micro/` — decomposition and correctness micros referenced by the notes.
- `NOTES.md` — chronological research, implementation, and measurement log.
- `REALWORLD.md` — realworld results and remaining gaps.
- `STRATEGY.md` — policy, current position and the order of work for both
  branches (read this first).
- `MATRIX.md` — technique classification matrix (2026-12-19 snapshot).
- `TECHNIQUE_SURVEY.md` — literature/implementation survey, feasibility under
  the jit/perf constraints, ranked candidates, and jit/integrated ideas.
- `ENGINE_ANALYSIS.md` — other JavaScript engines judged not applicable, with
  the reasons and the lessons kept from them.
- `APP_GAP.md` — why real libraries run slower with the JIT, measured by cause.
- `apps.py` — real libraries from npm, interpreter vs JIT (`--instr` counts
  instructions); `micro/app_shapes.js` isolates the causes.
- `TRIALS.md` — numbered log of what was tried and what came of it (append with
  `trial.py`).
- `CALL_BOUNDARY.md` — call-boundary candidates and inlining results.
- `CALLBACK_FUSION.md` — callback fusion design and phase status.
- `REPRESENTATION_PRIOR.md` — representation lattice / prior-seeding notes.

## Running

Build first (`cargo build --release`), then from this directory:

```sh
RUNS=5 python3 run.py
python3 run_realworld.py
../target/release/bs --jit micro/<name>.js
```

`run.py` / `run_realworld.py` resolve `bench.js` / `realworld.js`
relative to themselves and expect the binary at `../target/release/bs`
relative to this directory; set the `BS` environment variable to use a
binary built elsewhere. Absolute numbers drift with machine load —
compare interleaved medians and ratios, not absolutes across sessions.

## Persistent cache

The VM already shares compiled bodies in memory. Disk reuse is opt-in.
Set `BRIMSTONE_JIT_CACHE_DIR` to a private, trusted directory for repeated
launches of the same build and workload. The cache contains native code.
Anyone able to write there can supply executable instructions. Use a fresh
directory for a new build. Unset the variable to measure default startup.

From this directory, run `python cache_compare.py --verify` to check
cross-process hits, different number constants, and a truncated record.
Run `python cache_compare.py micro/shortloop.js` to compare disabled, first
write, and reuse wall times. Each pair uses a new temporary directory.
Extra scripts must have deterministic stdout. Diagnostics run separately
with `BRIMSTONE_JIT_TIMING=1`; `jit-cache-hit` reports successfully published
hits and `jit-timing` reports fresh generation.

Only plan-free bodies with known helper relocations are eligible. The key
depends on compilation order, bytecode, relevant constants, flags and the
executable's size and modification time. Older keys and per-function files
are ignored. Each process indexes the append-only container once. A partial
tail leaves complete records readable and disables further appends in that
process. The 64 MiB limit is checked against the process's local snapshot.
There is no cross-process eviction or compaction.

## Short predicates and polymorphic reads

Run `micro/predicate_cost.js` with `--jit`. The four phases measure an
integer flag check, repeated string coercion, a return to integers at the
same site, and a null check. Keep the phases in order to expose the cost
of dropping a specialization. Compare identical inputs across builds.
A faster predicate can still leave the caller slower than the interpreter
when a second call dominates the loop.

`micro/predicate_correct.js` checks method replacements, global changes,
exceptions and evaluation order. Run it with no flags, `--jit`, and
`--jit --jit-gc-stress`. With `BRIMSTONE_JIT_DUMP=1`, a `jit-inline` line
records emission of a plan at a source offset and call PC. Successful fast
path executions are not counted. `--jit-stats` disables inline recording.

`micro/read_shapes.js` uses fresh bytecode for each combination of one
or four read sites and one, two, four or five receiver shapes. It includes
loop and shape selection costs. Collect helper stats separately from
timings because helper counters omit direct machine-code hits.
