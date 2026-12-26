# JIT bench data and notes

Measurement scripts, micro benchmarks, and design/measurement notes for the
`jit/perf` branch. This directory is not part of the build or test suite.

## Contents

- `bench.js` — 18-kernel pure-compute bench. Run via `run.py`
  (interleaved interp/jit, checksum-checked; `RUNS=5 python3 run.py`).
- `realworld.js` — 13-kernel app-shaped bench. Run via `run_realworld.py`
  (median of 3 interleaved).
- `micro/` — decomposition and correctness micros referenced by the notes.
- `NOTES.md` — chronological research, implementation, and measurement log.
- `REALWORLD.md` — realworld results and remaining gaps.
- `MATRIX.md` — technique classification matrix (2026-12-19 snapshot).
- `TECHNIQUE_SURVEY.md` — literature/implementation survey, feasibility under
  the jit/perf constraints, ranked candidates, and jit/integrated ideas.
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
