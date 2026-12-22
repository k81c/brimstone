# Realworld-like bench (2026-12-19)

`realworld.js`: application-shaped kernels, deterministic checksums
(all match interp vs jit), median of 3 interleaved runs.
Total interp 5121ms / jit 4870ms (1.05x) — unlike bench.js
(2.9x), realworld shapes are mostly builtin/allocation bound.

| kernel | interp | jit | ratio | likely bound |
|---|---:|---:|---:|---|
| jsonTransform | 189 | 187 | 1.01x | filter/map builtin callbacks, allocation, string concat |
| stringProcess | 501 | 501 | 1.00x | split/map/join/replace builtins, allocation |
| arrayPipeline | 630 | 533 | 1.18x | filter/map/reduce builtin callbacks; Phase 2 fusion 2026-12-20: jit median 312 vs interp 672 (2.15x); budget refill safepoint same day: jit 61 vs interp 573, TOTAL jit 4458 vs interp 4942 |
| classInstances | 137 | 138 | 0.99x | allocation, history push, method call |
| mapSetOps | 721 | 635 | 1.14x | Map/Set builtins, string keys, iterator protocol |
| sortObjects | 1333 | 1323 | 1.01x | builtin sort + comparator call boundary |
| treeTraversal | 379 | 378 | 1.00x | allocation, recursion call boundary |
| destructuringSpread | 402 | 215 | 1.87x | object/array literal + property access (JIT helps) |
| closureHandlers | 264 | 221 | 1.19x | transition store + key interning 2026-12-19: jit 277 -> 221 (A/B median); remaining = concat allocation + segment residency |
| regexMatch | 109 | 116 | 0.94x | regex builtin |
| numberFormat | 178 | 183 | 0.97x | toFixed/parseFloat/parseInt builtins, string concat |
| templateLiteral | 197 | 199 | 0.99x | string concat / ToString builtin |
| callbackPipeline | 104 | 118 | 0.88x | short closure call boundary; JIT regresses |

## Ranked gaps (absolute jit ms, and regressions)

1. **sortObjects 1323ms** — biggest absolute item. Builtin sort
   dominates; comparator is a short closure called O(n log n)
   times across the call boundary. Inlining cannot reach inside
   the builtin. A G-style fusion (guarded sort with inlined
   comparator) is the only JIT-side lever, and it is a large
   pattern-specific surface.
2. **mapSetOps 635ms** — Map/Set builtin + string key hashing +
   iterator protocol per entry. JIT helps the surrounding loop
   only (1.14x).
3. **arrayPipeline 533ms / jsonTransform 187ms** — filter/map/
   reduce builtin callback fusion (candidate G) is the lever;
   same family as bench arrayMap 267ms.
4. **stringProcess 501ms** — split/join/replace/toUpperCase
   builtins and intermediate array/string allocation. No JIT
   lever short of builtin-specific work.
5. **closureHandlers 360ms, 0.74x regression** — dynamic
   `handlers["ev"+i]` string-key property lookup plus a
   polymorphic call site (20 closures). JIT segment entry/exit
   and IC misses cost more than interpretation. Worth a look:
   admission/backoff should ideally suppress segments that keep
   missing; check whether the caller segment is repeatedly
   entered and guard-exiting.
6. **callbackPipeline 118ms, 0.88x regression** — very short
   closure (`v = x*2-1`) called through a helper function;
   inlining plan may not mature because the callee identity
   changes per outer iteration (new closure each time, same
   bytecode — plan is keyed by bytecode, so it should mature;
   the remaining cost is segment entry per call).
7. **treeTraversal / classInstances / templateLiteral /
   numberFormat / regexMatch ~parity** — allocation and builtin
   bound; JIT neither helps nor hurts materially.

## Takeaway

The remaining realworld cost is concentrated in (a) builtin
algorithms with callbacks (sort, map/filter/reduce, Map/Set
iteration), (b) string builtins and allocation, and (c) two
small JIT regressions on polymorphic/dynamic call shapes where
admission/backoff tuning might recover parity. Pure compute
loops (bench.js) are already 2.9x; application shapes are 1.05x.

## Re-measure 2026-12-20 (HEAD d5690296, median of 3 interleaved, VM slow period)
jsonTransform 249/263 0.95x; stringProcess 647/642 1.01x; arrayPipeline
648/97 6.68x; classInstances 156/192 0.81x; mapSetOps 887/968 0.92x;
sortObjects 1381/1415 0.98x; treeTraversal 431/491 0.88x;
destructuringSpread 475/260 1.83x; closureHandlers 319/358 0.89x;
regexMatch 132/137 0.96x; numberFormat 254/232 1.09x;
templateLiteral 317/354 0.90x; callbackPipeline 198/162 1.22x;
TOTAL 6158/5569 1.11x (interp/jit ms).
Next targets by absolute jit ms: sortObjects 1415 (Phase 3 comparator
stub), mapSetOps 968, stringProcess 642, treeTraversal 491.

## 2026-12-20 Phase 3 sort (local, unpushed)
sortObjects interp 1421 / jit 398 (3.57x, was parity 1415).
TOTAL interp 6196 / jit 5480 (1.13x). Other kernels drifted in
VM slow period (treeTraversal 0.51x, stringProcess 0.68x this
run vs 0.88/1.01 before; treat as noise until re-measured).

## mapSetOps update 2026-12-20 (Map/Set builtin IC, unpushed)
mapSetOps interp 698 jit 590 (1.18x, was 0.92x); realworld TOTAL
4999/3924 1.27x in same run (median of 3 interleaved).

## mapSetOps update 2026-12-20 (no-handle Map/Set helper, unpushed)
mapSetOps interp 901 jit 684 (1.32x, was 1.18x); closureHandlers
329/276 1.19x; TOTAL 6246/5201 1.20x (median of 3 interleaved, VM
slow/noisy period; treeTraversal 0.46x this run is drift).

## Helper handle-scope fix 2026-12-20 (local, unpushed)
Correction: treeTraversal 0.46-0.52x in-suite was not drift; it was
handle accumulation from sort/fusion helpers (see NOTES.md).
Median of 3 interleaved A/B vs pre-fix binary: treeTraversal jit
623->337 (interp 308, 0.91x), sortObjects 315->211 (5.91x),
arrayPipeline 195->64 (9.83x), mapSetOps 553 (1.26x),
classInstances 135 (0.98x), stringProcess 514 (0.96x),
jsonTransform 202 (0.94x), templateLiteral 251 (0.80x),
regexMatch 141 (0.78x), callbackPipeline 120 (0.86x),
TOTAL interp 4919 / jit 3155 (1.56x).

## stringProcess update 2026-12-20 (fusion string method + arg length, unpushed)
stringProcess interp 491 jit 313 (1.57x, was 0.96x); TOTAL
4810/2893 1.66x (median of 3 interleaved). Remaining in kernel:
replace(/O/g) regex ~135 parity, split/join parity.

## stringProcess update 2026-12-20 (regex literal fast path, unpushed)
stringProcess interp 495 jit 192 (2.58x, was 1.57x jit 313);
TOTAL 4812/2862 1.68x (median of 3 interleaved). regexMatch
111/151 0.74x (non-literal patterns, untouched).

## stringProcess update 2026-12-20 (split/join IC, unpushed)
stringProcess jit 281->206 A/B vs pre-change binary (interp 633,
3.07x, was 2.58x); TOTAL 4052->4018 noise (median of 3
interleaved, VM slow period).

## InlinePlan BuiltinCall (2026-12-20, median of 3 interleaved, VM slow)
stringProcess 631/211 2.99x; mapSetOps 947/716 1.32x;
arrayPipeline 722/99 7.29x; TOTAL 6424/4068 1.58x
(interp/jit ms). Wrapper micros in NOTES.md.

## classInstances fix 2026-12-20 (multi-this-prop deferred store, unpushed)
classInstances interp 168 / jit 86 = 1.95x in-suite (was jit
204, 0.81-0.88x); standalone jit 202->87 vs interp 172.
TOTAL interp 6567 / jit 3798 = 1.73x (median of 3
interleaved vs pre-change binary). Remaining sub-parity:
regexMatch 0.79x, numberFormat 0.72x, templateLiteral 0.74x.

## numberFormat/regexMatch update 2026-12-20 (unpushed)
Standalone kernels median of 5 interleaved: regexMatch interp
135 / jit 114; numberFormat interp 246 / jit 201 (were 0.79x /
0.72x in-suite). In-suite first run regexMatch 132/140 0.94x,
numberFormat 232/240 0.97x; second run same process 162/112
and 329/210. TOTAL 6219/3655 = 1.70x (median of 3, VM noisy).
Remaining sub-parity: templateLiteral 0.64x, callbackPipeline
0.84x, jsonTransform 0.93x.

## templateLiteral update 2026-12-20 (unpushed)
templateLiteral interp 331 / jit 249 = 1.33x in-suite (was
0.64x); TOTAL 6378/3211 = 1.99x (median of 3 interleaved).
String Add concat helper + ToString fast path + SMI string
cache; see NOTES.md.

## Re-measure 2026-12-21 (HEAD 5f15685e, median of 3 interleaved)
jsonTransform 225/156 1.44x; stringProcess 488/130 3.75x;
arrayPipeline 569/64 8.89x; classInstances 116/62 1.87x;
mapSetOps 705/479 1.47x; sortObjects 1316/207 6.36x;
treeTraversal 360/365 0.99x; destructuringSpread 395/223 1.77x;
closureHandlers 252/218 1.16x; regexMatch 107/116 0.92x;
numberFormat 172/161 1.07x; templateLiteral 311/205 1.52x;
callbackPipeline 149/124 1.20x; TOTAL 5137/2506 2.05x (interp/jit ms).
Largest jit absolutes: mapSetOps 479, treeTraversal 365,
destructuringSpread 223, closureHandlers 218, sortObjects 207.
Sub-parity only treeTraversal/regexMatch (near parity, noise range).

## treeTraversal update 2026-12-21 (pop IC, unpushed)
treeTraversal interp 352 / jit 204 = 1.73x in-suite (was
360/365 0.99x); TOTAL 5080/2345 = 2.17x (median of 3
interleaved). Array.prototype.pop bit-24 IC + plan op;
see NOTES.md. Remaining near-parity: regexMatch 1.03x,
callbackPipeline 0.94x, templateLiteral 0.89x (noise range
in this run).

## mapSetOps update 2026-12-21 (flat concat + iterator fast paths + forEach fusion, unpushed)
mapSetOps interp 681 / jit 356 = 1.91x in-suite (was 705/479
1.47x); closureHandlers 261/59 = 4.42x (flat keys hit strkey
cache); TOTAL 4928/2052 = 2.40x (median of 3 interleaved).
See NOTES.md.

## destructuringSpread update 2026-12-21 (unpushed)
destructuringSpread interp 390 / jit 96 = 4.06x in-suite (was
395/223 1.77x); TOTAL 4995/2003 = 2.49x (median of 3
interleaved). CopyDataProperties fast path, Object.values/
keys/entries bit-28 ops, ToObject inline; see NOTES.md.

## Match result allocation 2026-12-21 (local, unpushed)
regexMatch jit 92 -> 86ms (interp ~110, 1.27x) via single-flat
replace, range-first global match, no compiled-literal RegExp
materialization. See NOTES.md.

## Recursion update 2026-12-21 (recursive inline plans, local unpushed)
treeTraversal interp 363 / jit 219 = 1.66x; TOTAL 5064/2180
= 2.32x (noisy period). Bench fib 31 -> 14. See NOTES.md.

## Re-measure 2026-12-21 (HEAD 0e870ff3, median of 3 interleaved)
jsonTransform 188/173 1.09x; stringProcess 496/139 3.57x;
arrayPipeline 613/67 9.15x; classInstances 137/72 1.90x;
mapSetOps 689/360 1.91x; sortObjects 1320/218 6.06x;
treeTraversal 368/214 1.72x; destructuringSpread 407/97 4.20x;
closureHandlers 270/80 3.38x; regexMatch 112/105 1.07x;
numberFormat 178/180 0.99x; templateLiteral 199/268 0.74x;
callbackPipeline 102/160 0.64x; TOTAL 5078/2140 2.37x (interp/jit ms).
Largest jit absolutes: mapSetOps 360, templateLiteral 268,
sortObjects 218, treeTraversal 214. Sub-parity: callbackPipeline
0.64x, templateLiteral 0.74x (both repeatedly sub-parity in-suite
while standalone template was 1.33x - cross-kernel/heap effect?),
numberFormat parity.

## callback/template investigation 2026-12-21
In-suite sub-parity is heap/GC state (forced GC before the
kernels: jit template 236->92, callback 142->101; 256MB heap:
134/118), not code-cache eviction or handle accumulation.
Template-chain rope concat kept (in-suite median 154->139);
CallArg plan via call_object measured worse (121->183
standalone) and dropped. Final median-of-3: templateLiteral
200/178 1.12x (noisy; A/B median 139), callbackPipeline
107/148 0.72x, TOTAL 4980/1930 2.58x.

## mapSetOps update 2026-12-22 (canonical short strings + Map/Set IteratorNext helper, unpushed)
mapSetOps interp 678 / jit 288 = 2.35x in-suite (was 689/360
1.91x); closureHandlers 257/51 = 5.04x; TOTAL 4951/1802 =
2.75x (median of 3 interleaved). See NOTES.md.

## Re-measure 2026-12-22 (HEAD dc9a4bd1 pushed, median of 3 interleaved)
jsonTransform 189/163 1.16x; stringProcess 493/135 3.65x;
arrayPipeline 570/67 8.51x; classInstances 122/65 1.88x;
mapSetOps 677/288 2.35x; sortObjects 1295/217 5.97x;
treeTraversal 356/213 1.67x; destructuringSpread 399/99 4.03x;
closureHandlers 257/51 5.04x; regexMatch 109/89 1.22x;
numberFormat 174/136 1.28x; templateLiteral 196/239 0.82x;
callbackPipeline 102/162 0.63x; TOTAL 5009/1924 2.60x (interp/jit ms).
Largest jit absolutes: mapSetOps 288, templateLiteral 239,
sortObjects 217, treeTraversal 213. Sub-parity in-suite:
callbackPipeline/templateLiteral (heap/GC state, see NOTES).

## PGO re-measure 2026-12-22 (jit/integrated fb7b135a, median of 5 interleaved)
Non-PGO interp/jit -> PGO interp/jit (ms), checksums match:
jsonTransform 198/145 -> 173/146; stringProcess 420/100 -> 304/88;
arrayPipeline 566/40 -> 428/36; classInstances 114/42 -> 99/31;
mapSetOps 513/224 -> 394/188; sortObjects 1332/150 -> 1119/139;
treeTraversal 266/70 -> 209/68; destructuringSpread 258/57 -> 201/49;
closureHandlers 194/31 -> 135/27; regexMatch 104/81 -> 78/65;
numberFormat 152/100 -> 113/81; templateLiteral 167/98 -> 95/78;
callbackPipeline 61/12 -> 52/11.
TOTAL non-PGO 4345/1150 (3.78x) -> PGO 3400/1007 (3.38x);
PGO jit -12.4%, PGO interp -21.7% vs non-PGO.
Bench TOTAL non-PGO 1897/283 -> PGO 1545/276 (jit -2.5%).
Recipe jit-bench/pgo_build.sh, build 19m36s, binary +3.6% size.
