# Representation prior: V8 vs Brimstone JIT (2026-12-19)

Question thread: speculative shallow in/out lookahead -> preset most-common
type before inference -> V8 effectively hard-coding numeric/other types.

## V8: prior lives in the representation lattice
- Number: Smi (tagged int) vs HeapNumber; optimizing tiers add
  int32/uint32/float64 representation selection from feedback, deopt on
  overflow. -0/NaN/Infinity cannot be Smi by construction.
- Arrays: elements-kind lattice PACKED_SMI -> PACKED_DOUBLE ->
  PACKED_ELEMENTS (and HOLEY_*), one-way transitions. The prior
  "an array starts as packed small ints" is fixed in the representation,
  observation only picks the position on the lattice.
- Strings: one-byte/two-byte, internalized or not.
- Objects: Map (hidden class), bounded in-object properties, then
  dictionary mode.
- Feedback slots predefine the candidate classes per operation.

## Brimstone: same shape, coarser lattice
- Value: SMI i32 (tag 0x8001) / bool / null / undefined / canonical NaN /
  pointer / bitwise-negated double. Same "small int is the normal case"
  prior as V8 Smi.
- Objects: shape + named properties (inline vs external storage),
  map mode as the dictionary fallback.
- Strings: OneByte / TwoByte / Concat distinguished in JIT inline paths.
- Arrays: dense vs sparse only. DenseArrayProperties stores generic
  8-byte Values; there is NO SMI/double unboxed elements kind and no
  one-way elements-kind lattice. That is the biggest lattice gap vs V8,
  and it is interpreter representation, so proposal-only under the
  current boundary (JIT inline paths already assume dense+SMI first,
  which is the prior expressed as check ordering instead).

## Where the prior already lives in this JIT (check ordering)
- SMI tag check before double path in arithmetic/compare emission.
- Own-property guard-repatching prelude before the 8-way IC walk;
  proto/external prelude was rejected (2026-12-19) precisely because it
  taxed the monomorphic-own prior (propRead/protoRead 20 -> 25ms).
- Dense array load/store/append inline before effectful exit.
- Known-type facts are proof-based (no prior); IC seeding and guard
  repatching are observation-based (no prior). Only emission ordering
  encodes a prior today.

## Unexploited prior-shaped candidates, boundary-classified
1. Pre-seeded specialization (observation-free): emit the SMI/own/dense
   fast path with a shadow flip to generic on first miss, before any
   feedback exists. Structurally the in/out lookahead idea: prepare the
   most-common-type code, discard/flip if wrong. JIT-side only; the
   guard-repatching + shadow-flip machinery already exists. Warmup
   threshold (64) currently delays all of this; a prior-seeded first
   version could compile earlier. Risk: wasted compile on cold/wrong
   guesses; needs measurement on short-run workloads.
2. Elements-kind lattice (unboxed SMI/double dense arrays): real V8
   analogue, but interpreter representation change. Proposal only.
3. String width prior: one-byte-first ordering already implicit in
   string index inline; no measured headroom (stringIndex 15ms).

## Verification note
Windows msvc type-check re-run at pushed HEAD 790f2455 on 2026-12-19:
`cargo check --target x86_64-pc-windows-msvc -p brimstone_core
--all-targets` passes, 6 warnings (Windows-only unused mut at
jit.rs:5575). Link/runtime on Windows still unverified. No code changed.

## Prior-seeded early specialization: tried 2026-12-19, rejected
Lowering function warmup (BRIMSTONE_JIT_FUNCTION_THRESHOLD 64 -> 1) is the
direct form: compile on first call with SMI/own/dense ordering, flip on miss.
Measurements (median of 7, interleaved):
- priorseed.js (3000 distinct leaf fns x 20 calls): th1 290ms vs th64 131ms
  vs function-JIT-off 130ms. Compile cost dominates; leaf entry also loses.
- priorseed2.js (300 distinct x 200 calls): th1 61ms vs off 38ms.
- Loop-containing functions: OSR (32 backedges, per-bytecode) already
  compiles early; shortrun/shortprop insensitive to threshold.
- bench TOTAL th1 874-934 vs th64 872-875: no gain.
Verdict: rejected. Warmup 64 stays. The prior already lives in emission
ordering; compiling earlier only pays compile cost sooner.
Side effect: th1 exposed a latent crash - DefineNamedProperty store miss
routed to the SetNamedProperty-only miss helper (assert/abort) when no
transition IC was seeded. Fixed by routing Define misses to the generic
effectful helper; regression test added; tests 90/90 + 22/22.
