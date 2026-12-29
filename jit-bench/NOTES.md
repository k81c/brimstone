# Baseline (8daae92b + Linux port 29973c53), bench.js best-of-3 in-process, 1 process run
interp TOTAL 2720ms, jit 2474 (1.10x), jit-auto 2663, jit-full 2603.
Call-heavy cases are 2-4x SLOWER with JIT: fib 37->80, callLoop 112->361,
methodCall 94->223, closureLoop 104->262 (auto 401). Loop cases win:
intLoop 189->54, bitwise 160->52, nestedLoop 96->25, stringIndex 335->99.
fib: JIT never enters (rejected short function) yet 2x slower =>
per-call warmup/rejected hashmap lookups in try_jit.
callLoop wide: linked_calls=0 despite active callee + eligible successor;
entries pattern 8 admitted / 64 cooldown. Investigating resolve failure.

# Progress (jit/perf)
- 0074760d admission table + cooldown mirror + budget 8192: jit 1988 (1.30x)
- 4c43c774 cold stubs out of line + SMI slim + cooldown 512: jit 1923
- ddc2c441 inline double/Neg/LogNot/tag branch: jit 1845 (doubleMath 204->113)
- fd803853 linkable loop-tail continuations + resolve slim (auto still loses)
- 25174ff2 property IC + dense inline: jit 1364 (1.38x)
- a04f47d1 scope/constant inline: jit 1357 (1.43x)
- Rem SMI inline + length IC: jit 1111 (1.68x), compareLoop 43, stringOps 35
Remaining losses vs interp: callLoop, closureLoop, methodCall, fib
(function-entry + admission tax), arrayMap (callback never JITs),
objectAlloc (allocation helper per iteration).

# Proposals only (need interpreter-side paths/properties; NOT implemented)
1. Callee-saved register pinning (frame/VM/budget/tag in RBX/R12-R14):
   requires frame/bridge ABI change; biggest helper-call win.
2. Stable function/code identity across GC (id+generation or movement
   hook) so code cache/warmup/IC survive non-moving GC; rooting or
   weak refs for cached code and string units.
3. Native-entry pointer in closure object or call-site IC in the
   existing cache array (linked target+epoch): on_call becomes one load.
4. Warmup/rejected counters in BytecodeFunction maintained by hooks.
5. New entry hooks: straight-line OSR, exception-handler entry,
   generator/async resume, and builtin callback invocation
   (call_from_rust) so Array.prototype.map callbacks can JIT.
6. JIT-callable frame-push fast path skipping execute_generic_call;
   method calls beyond zero-arg call_from_rust; builtin fast paths
   beyond charCodeAt (push, etc.) for objectAlloc/arrayMap.
7. Shape/prototype validity epochs exposed to generated code for
   proto reads, transition stores, map-mode access; JIT-side
   string-unit allocation/interning hook.
8. VM layout: move JitState after hot fields; merge try_enter check
   into safepoint counter.
9. Speculative inlining of short callees at call sites with closure
   identity guard (needs frame/scope layout support for inlined body).
10. Allocation inline fast path (bump pointer + shape init in
    generated code) for objectAlloc; needs GC allocation protocol.

# Progress update 2026-12-19
- d7c8b6ef dispatch admission verdict cache: jit 1059 vs interp 1867 (1.76x)
- e53dc275 OSR/return admission in dispatch hooks: total unchanged in noise
- 940fbfe6 inline flat string index reads
- 4e9e8a3e inline PopScope, iterator check, global load IC: jit 1059 vs 1874
- 9f47564c inline charCodeAt through IC
- 08f7a218 inline typeof through IC: jit 1017 vs interp 1927 (1.89x)
- Uncommitted at this note: explicit TwoByte kind checks (concat strings
  must fall back in string-index and charCodeAt inline paths; targeted
  micro/concat.js interp/JIT outputs match), 16-byte loop-header
  alignment, and two-way named-property read IC. Release bench pending.
Remaining losses: callLoop, closureLoop, methodCall, objectAlloc;
arrayMap and fib near parity.

# Final 2026-12-19 (jit/perf, 29 commits on 8daae92b, not pushed)
- 52638ce2 two-way read IC + loop alignment + concat-string guard
- dc91b67a four-entry last-site cache
- 3d4fd109 short function activations (<=16 bytecodes) cool down
- 6dbba2e9 function cooldown countdown cached in dispatch
- 445134d5 suppressed entries accounted without candidate round-trip
- 90ea82a9 admission slots packed to 16 bytes
- 7a0095ef shape-transition stores + DefineNamedProperty inline:
  objectAlloc now wins
- 7b23a817 OSR cooldown countdown cached in dispatch: jit 916 vs 1867
- 2bdcc712 two-way store IC + closure base cache
- guard/completed/return short exits cool down: concat loop fixed
- d1ceb361 dense array IteratorNext inline: forOf 533 -> 72ms
- 41b5acf6 Array.prototype.push inline with spare capacity
- 187693a9 Math.floor/ceil/trunc/abs inline (math 67 -> 12ms); also
  fixed latent negative-integral-double SMI canonicalization bug
- four-way read IC (polyRead 48 -> 22ms) + four-way store IC
Final bench (RUNS=5 interleaved): interp TOTAL 1987ms, jit 928ms
(2.14x). Baseline was jit 2474 vs interp 2720 (1.10x).
Remaining losses: callLoop 91 vs 80, closureLoop 77 vs 69,
methodCall 71 vs 65 (interpreter call frame + hook tax; direct link
still loses overall and stays opt-in), fib/arrayMap at parity
(arrayMap callback needs a builtin-invocation entry hook: proposal 5).
Tests: 89/89 JIT integration, 22/22 core jit unit. Full
brimstone_tests: 111 passed, 2 snapshot failures (bytecode annex_b
assign_to_call, error snapshots) in areas untouched by this work;
likely stale snapshots on jit/baseline.
Windows build not cross-checked; extern "win64" is the native ABI
there and generated bytes are unchanged from the Windows original.

# Research round 2026-12-19: copy-and-patch + general JIT + startup
Boundary: nothing leaves k81c; no upstream PR/posting ever.
Startup measured: empty script 5.3ms with/without --jit (no penalty);
small compile generation ~14us vs publication (mmap+copy+mprotect)
~24us median; 201 compiles 3.5ms gen + 5.8ms publication.
Three parallel literature/implementation surveys (copy-and-patch:
Xu&Kjolstad, CPython, Deegen, TPDE; general JIT: Sparkplug, JSC,
SpiderMonkey CacheIR, YJIT LBBV, PHP, LuaJIT, HotSpot, .NET;
startup/publication: V8 batch compilation +44%/82%, dual mapping,
arena code caches in JSC/YJIT/PHP/HotSpot, snapshots, bytecode
caches) converged on the same priority list:
1. Code-cache arena / dual mapping (publication dominates compile).
2. Helper calls via RIP-relative constant pool (movabs 12B -> 6B).
3. Block-local register caching of slot values (no ABI change).
4. Known-type tracking / guard elimination (lightweight LBBV),
   merge points discard facts.
5. Supernode fusion of frequent bytecode sequences (measure first).
6. Budget check strip-mining (block-level charging, exact refunds).
7. Megamorphic shared cache beyond 4-way IC.
8. Threshold size-proportionality / startup suppression.
9. Wider stencil coverage (generation cost; build-time extraction
   tooling is the expensive part, after arena).
10. Shared slow-path stubs (CacheIR-style), code size + generation.
Excluded by constraints: multi-level/tiering, trace JIT, SSA
optimizing tier, background compilation (compile too small),
persistent native code cache (all engines avoid), AOT/closed-world,
quickening (interpreter change), register pinning/tag register
(ABI change, proposal), speculative inlining (proposal), inline
allocation (GC protocol, proposal).
Implementation exploration order: arena dual-mapping first
(startup/compile), then constant-pool helper calls, then
block-local value caching + guard elimination, measuring each.

Implemented 2026-12-19 (local commits on jit/perf, not pushed):
- 872c343e dual-mapped code arena (Linux memfd RW/RX): publication
  median 24.4us -> 0.22us; 201-compile workload 24.7 -> 19.8ms.
- 733cdfbd budget strip-mining over pure straight-line runs with
  exact refunds on guard/budget exits.
- 34cdee3c eight-way read IC + megamorphic own-property fill
  (interpreter cache fails after 4 shapes): 8-shape read loop
  ~300ms -> 57ms.
- bc9aa77f eight-way store IC + megamorphic own store fill:
  8-shape store loop ~520ms -> 46ms.
- 90402f17 env switches read once (OnceLock), not per compile.
Final: empty script 5.3ms with/without --jit; generation median
8.7us, publication 0.22us; bench TOTAL jit 1097 vs interp 2650
(2.42x, RUNS=5; VM load varies). Tests 89/89 JIT integration,
22/22 core JIT unit. Threshold sweep 0..128 insensitive.
Not done / proposals: helper-call constant pool (dynasm block
splitting at ~25 sites), block-local register caching and
known-type guard elimination (next steady-state candidates),
supernode fusion (needs sequence-frequency data), stencil
expansion (generation already ~9us), register pinning / inline
allocation / speculative inlining (ABI/interpreter proposals).

## Research round 2 + implementation (2026-12-19, local, unpushed)
Research: persistent cache (Wasm/.NET R2R/ART/Wasmtime; JS tiers don't cache native code due to feedback dependence, but this baseline is feedback-independent), rare techniques (Deegen, TPDE, LBBV, CacheIR, JSC watchpoints, Windows section dual-view, macOS MAP_JIT), novel combinations (continuation-linked call IC, profile-driven supernode stencil, IC-seeded block versioning, loop-header register contract, method-call supernode, closure scope IC, code+profile bundle, shared exit stubs). Assembled model: "Continuation-linked, IC-seeded supernode baseline".
Implemented locally on jit/perf (5 commits cc301aa4..d09352fd, NOT pushed):
- helper constant pool + relocations (call [rip+disp32], 12->6 bytes)
- Windows dual-mapped arena (CreateFileMapping + RW/RX views, shared abstraction; Windows build NOT cross-checked, no target installed)
- opt-in persistent cache JIT-side only (BRIMSTONE_JIT_CACHE[_DIR]); key includes code id; measured ~parity/slight win on 201-compile workload, per-function I/O eats saving; batched container = next step
- block-local known-type facts (SMI/bool, LBBV-lite; cleared at merges/helpers)
- known-immediate compare (pair frequency measured: LoadImmediate+LessThan top)
Bench RUNS=3: interp 1868 vs jit 884 (2.11x). Tests 89/89 + 22/22.
Not yet: continuation-linked call IC, IC-seeded versioning, loop register contract, method-call fusion, shared exit stubs.
- Continuation-linked call IC (418914d3, local): fast linked finish + resolver transition cache + repeat record skip. closureLoop linked 143->118ms bench (plain 82), link gap halved, still opt-in. Per-call helper frame push/return dominates; next step is JIT-callable frame push or short-callee inlining (proposals).

## IC-seeded versioning + supernode combinations (2026-12-19, local commits, not pushed)
- 9575a517 IC-seeded versioning: seed JIT IC from interpreter caches at compile (own/proto read, own/transition store, polymorphic). First native iterations hit; recompiled bodies start warm. Generated code revalidates; table cleared on GC.
- 13b81a8f compare-branch fusion (relational+JumpTrue/False branches on flags; bool still materialized via lea to preserve flags -- `or` clobbered flags and hung loops, found by test), known-immediate Add/Sub/Mul stencils, 8-way IC shape-first + key hoist. Bench TOTAL 1175->1155, intLoop 30->26, compareLoop 49->45, polyRead 26->23 (RUNS=3, noisy).
- 8317af44 known-immediate Bitwise/Compare + constant-folding facts (checked; overflow = no fact). No regression (TOTAL 1056 vs interp 2513, VM speed drifting).
- Rejected: budget slice 8192->65536 (breaks budget-exit tests + safepoint responsiveness; not pros-only).
- Tests 89/89 JIT integration throughout.
- Pushed 2026-12-19 at user's request: 418914d3..8317af44, remote HEAD 8317af44 ls-remote verified.

## garuby Optcarrot analogues (2026-12-19, local, not pushed)
User supplied garuby optimization list; mapped to JIT. Implemented in order, pros only:
- 1254c1eb dense array store inline (opt_aset): SetProperty mirrors execute_set_property_fast; miss via effectful helper+resume. Array-write 3M: jit 26.2 vs interp 90.5ms.
- 8948ed06 jump threading (opt-5): Jump->Jump chains + branch copy at jump site. Logical loop jit 111.9 vs interp 774.6; bench TOTAL 869.
- d0d175aa property-read CSE (ivar-2): most-recent read only, helper/store/call invalidates. o.x+o.x+o.y+o.y 5M: jit 115.4 vs interp 583.7.
- dead pure-write elimination (comp-1/opt-6): strict scan, no facts set. Bench TOTAL 861 vs interp 1879 (2.18x).
Tests 89/89 + 22/22 throughout.
- Pushed 2026-12-19 at user's request: 8317af44..d884fef8, remote HEAD d884fef8 ls-remote verified.

## Boundary candidates revisited (2026-12-19 afternoon)
- method-call fusion: challenged, rejected. Caller segment is
  5 instr/entry, 15392 entries, 984k suppressed; frame handoff
  dominates, fusion saves only slot store/load + builtin IC
  check. Direct link also loses (72.5 vs 69.8ms).
- adjacent dest forwarding: implemented, rejected. propRead
  84.9 vs 72.7ms baseline (out-of-line Add variant/layout).
- loop register contract: kept (c48d0b9e). Limited form:
  helper-free loop, single Inc slot used only by
  Inc/Relational/AddSub, payload in R11, slot stored back on
  Inc. bitwise5m 51.2 vs 52.3ms.
- shared exit stubs + arena coalescing: kept (c48d0b9e).
  Cold stubs load pc into EAX, shared per-kind stub adds kind
  bits (~5B/stub saved). Arena free list coalesces adjacent.
- persistent cache batched container: kept (3bda6c7b).
  Append-only container.jitcache, header scan index once per
  process, legacy per-file fallback, 64MiB cap, torn tail
  ignored. compile_many warm 19.4 vs no-cache 25.4ms.
- Bench RUNS=3: jit 1073 vs interp 2646 (2.47x, VM slow).
  Tests 89/89 + 22/22.

## Shadow techniques (2026-12-19)
Dual-mapped arena RW alias enables in-place repatching of
published code without mprotect. Implemented: GetNamedProperty
own-inline guard immediate + load disp patched on first IC
fill; guard-only path (miss -> slow helper) is -10% mono
(propread5m 64.8 vs 71.8) but catastrophic poly (238 vs 44.7),
so shadow flip: polymorphic/proto/external fill patches the
miss jumps to the 8-way IC walk (poly8 47.5). Bench TOTAL 862,
propRead 20, protoRead 20, polyRead 20. Tests 89/89.
Note: [rax+0] encodes disp8; placeholder must force disp32.
Other shadow candidates: patchable budget charge, shadow
version flip (speculative/safe copies), stencil re-selection
by jump repatch, code aging by jump patching, shadow
constant pool per site, deopt metadata in padding.
- Store guard repatching kept: propWrite bench 18->15ms.
- Global property pointer repatching kept: bench TOTAL 855.
- Length repatching / patchable budget / shadow version flip /
  stencil re-selection / code aging: evaluated, no headroom
  (arraySum already 4x, budget entries ~610 per 5M loop,
  frame push dominates call sites).

## 空白セルチャレンジ (2026-12-19 16:11-)
- proto/external read repatching: prelude v2 実装・動作確認 (proto 55.0ms/external 50.4ms, checksum OK) だが単相 propRead 20->25ms, protoRead 19->25ms と prelude 拡張が単相を遅くしたため却下。own-only prelude + flip を維持。注意: mov r10d,imm32 はゼロ拡張、負 disp は neg r10d が必要。
- SetArrayProperty append inline: 採用 (commit 済)。dense・index==len<cap で直接 store+len inc、miss は effectful helper resume。arrlit 163.5ms、bench 無回帰、tests 89/89。
- double compare-branch prelude: 実装したが doubleMath 64->63ms のみで SMI ループに overhead (intLoop 26->29) のため却下。注意: SMI tag 0x8001 は 0x8002 未満なので double 判定で明示除外が必要。
- length/dense-index・scope/builtin identity repatching: 評価のみ。arraySum 29ms/stringOps 17ms と既に速く、stub 化の headroom 小。未実装。
- RemImm: 既に SMI inline 済み (NumberBinary)。

## Delayed double canonicalization to exit, incl. loop-carried (2026-12-19)
double_known facts + const-double operand facts; numeric results with a
proven-double operand store non-canonical double encoding (integral
values not converted to SMI), canonicalizing at escape points: helper
calls, heap stores (property/array/scope/global), return/raise/suspend,
segment exits (cold Packed/Budget canonicalize the global may-be-
noncanonical slot set), equality/key ops, branch condition. NaN is
stored canonical immediately (raw NaN tag collides with SMI/bool);
-0 keeps sign in double encoding. Helper-free loops with numeric-only
writes to carried slots get an entry guard (SMI converts to double
encoding, non-number falls back, cold exit canonicalizes back) and
backedges skip the guard, so facts survive iterations and merges.
doubleMath 64-67 -> 54-58ms, bench TOTAL ~686-693 -> ~670-681,
checksums match. Tests 92/92 + 22/22 incl. new
delayed_double_canonicalization (-0/Object.is, NaN compare/propagation,
integral double to Map/Set key, property, array index, String()).
Realworld bench added (realworld.js/REALWORLD.md): interp 5121 vs
jit 4870 (1.05x); gaps are builtin-callback (sort/Map/filter-map),
string builtins/allocation, plus closureHandlers 0.74x and
callbackPipeline 0.88x regressions on polymorphic/dynamic calls.

## Numeric miss resume (2026-12-19, closureHandlers regression fix)
Diagnosis: closureHandlers 0.74x; guard_exits 48035 all from Add
("ev"+i string concat), ~9 completed instr/entry. Fix: non-numeric
operands of Add/Sub/Mul/Div/Rem/Exp/Relational (incl. Imm forms and
the double-proven path) now execute the single bytecode via
jit_effectful_bytecode (new arms in jit_execute_effectful) and resume
natively at the successor (ColdBlock::NumericMiss, StoreMiss shape),
instead of guard-exiting. Delayed-double slots canonicalized before
the helper; strip-mined tail refund added back on any exit but kept
charged on resume (tail executes at zero charge), helper_remaining
includes the refund so safepoint accounting stays exact; PreflightMiss
retries at the op pc. Excluded inside SMI loop contract / double loop
(helper JS + non-number result would break carried facts) and in
stats mode / read tiers (guard exit kept, exit profiles comparable).
Measurements (median of 5 interleaved, checksums match):
micro closure_handlers jit 300 -> 275ms (interp ~258-305, noisy);
realworld closureHandlers jit 357 -> 331 (interp 249), stringProcess
507 -> 500, templateLiteral 199 -> 224 (segment now stays resident;
other JIT paths in that loop are not faster than interp), realworld
TOTAL jit 4841 -> 4885 (noise range); bench TOTAL jit 672 -> 667,
intLoop 27 -> 26, doubleMath 54 -> 55. Remaining closureHandlers gap
is string-key Get/SetProperty + segment residency, not concat:
prekey variant jit 137 vs interp 130, concat-only jit 53 vs interp 65,
call-only jit 24 vs interp 80. Tests 93/93 + 22/22 (new
numeric_miss_resumes_after_non_numeric_operands: string key loop,
mixed numeric/string, valueOf coercion + throwing valueOf, BigInt,
string relational, Exp/Rem string operands; OSR guard-exit test moved
to stats mode where the guard exit remains).

## String-key Get/SetProperty (2026-12-19)
Profile: GetProperty string key went dense-inline miss -> helper
(interned-strings hash lookup + shape scan per access, key is a
fresh concat string) and helper miss exited the segment
(PropertyCacheMiss). SetProperty went DenseStore miss -> generic
effectful set. Fix: content-keyed own-property cache in JitState
(1024 direct-mapped, keyed by shape+content hash, hit validated
against interned name code units, cleared on GC) used by the get
chain helper and a new own-existing set helper called from the
DenseStore miss trampoline; get helper miss now effectful-resumes
(NumericMiss cold block) instead of exiting. Transitions/setters/
proto/map-mode/coercion stay generic. Measurements (median of 3
interleaved, checksums match; VM slow period): realworld
closureHandlers jit 331 -> 291 (interp 261), TOTAL jit 4834;
bench TOTAL jit 673, propRead 21, propWrite 15 (no regression);
micro strkey_get_prekey jit 439 -> 205, strkey_get jit 1033 -> 897
(interp 953). Tests 94/94 + 22/22 (new dynamic_string_key_get_set:
shape change, proto getter/data+shadow, accessor, symbol/numeric
keys, coercion + throwing toString, frozen/read-only, array string
index/length, absent). GC stress micro ok. Remaining gap:
transition stores (handlers creation) still generic, segment
residency.

## String-key transition store (2026-12-19)
Profile: transition-heavy micro (fresh object + 20 dynamic props,
100k) jit slower than interp; helper counter showed the content-key
cache never filled because dynamic concat keys are never interned
(lookup-only name resolution). Fix: set/get helpers intern the key
like generic property-key conversion (re-reading frame slots after
possible GC), and the cache gains transition entries (old shape +
key content -> new shape + location + prototype validity guard).
Fill validates proto chain (ordinary kinds, first found must be
writable data), checks external capacity before mutating, defines
via shape.define_own_property, stores, caches; hit installs shape
+ stores with guard check, no allocation. Get ignores transition
entries. Measurements (median of 3, A/B vs baseline build):
realworld closureHandlers jit 277 -> 221-223 (interp 264),
strkey_transition jit 1094 -> 1023-1040, prekey ~379 both,
wide ~1018 vs ~1031 (noise), bench TOTAL 663 vs 667,
propWrite 15, objectAlloc 44 both. Tests 95/95 + 22/22 (new
dynamic_string_key_transition_store: build 20/60, proto setter /
non-writable / writable shadow, late proto setter guard
invalidation, frozen/sealed/non-extensible, divergent shapes);
GC stress closure_handlers + strkey_transition ok. Remaining:
concat allocation and segment residency dominate transition
micro; external growth transitions still generic.

## Callback fusion Phase 0+1 (2026-12-20, local commits, not pushed)
- Phase 0 `8a78bd52`: InlinePlan double/Rem/Div arithmetic (SMI fast + double
  path, fprem Rem, canonical store; Neg SMI 0 -> -0 fix), later plan-local
  known-double delayed representation with canonicalize at Ret/heap escape.
- Phase 1: map fusion. FusionSite recording (8 same callback -> mature,
  code-cache invalidation), identity guard + generated loop driver in caller
  segment, prepare/resume helpers, state in driver stack slots (result/
  length/index), species default check reproduced JIT-side in prepare
  (proto ptr_eq, no own constructor, Array.prototype.constructor identity,
  Symbol.species ReturnThis getter) rechecked per entry. Hole/mutation/
  budget/plan-miss -> resume helper continues in Rust (has/get/call/
  create-data), no re-execution. Scope-store and this-prop callbacks
  excluded; uses_this+sloppy requires object thisArg.
- Numbers (median interleaved): bench arrayMap 262 -> 113ms, TOTAL ~650;
  realworld arrayPipeline 533 -> 453, TOTAL ~4686-4773 (was ~4834);
  callLoop 13, closureLoop 9, doubleMath 55 (no Phase 0 regression).
  Large arrays still resume after budget (~8192/charge iters), so 5000x200
  map is only parity-ish; budget refill safepoint is the Phase 2 lever.
- Tests 96/96 + 22/22; micro/fusion_correct.js ok interp/jit/GC-stress.

## Callback fusion Phase 2 (2026-12-20, local, unpushed)
Descriptors for filter/forEach/reduce/reduceRight/some/every/find/
findIndex on the Phase 1 skeleton: generalized emit_fusion driver
(args at rsp+56, truthiness fast-bool + jit_truthiness helper,
early-exit finish, reverse index for reduceRight, find visits holes
as undefined), common fusion_prepare/fusion_resume with per-method
wrappers. Species rechecked in prepare (map/filter); reduce
no-initial only fuses when first visited element is present (empty/
all-hole TypeError stays generic); scope-store/this-prop callbacks
still excluded. InlinePlan gained StrictEqual/StrictNotEqual
(raw-bit + numeric cross-repr, NaN handled, string/BigInt content
misses to helper). Bug found+fixed: plan Rem SMI path idiv clobbered
EDX (budget), so Rem callbacks resumed after one element; save/restore
EDX in R8D (ordinary inline Rem leaf 268 -> 27ms).
Measure (VM slow period, interleaved medians, checksums OK):
fusion_methods micros parity -> ~2.1x (filter 286/132, forEach
232/107, reduce 232/108, some 229/132, every 233/127, find 211/116,
findIndex 215/114 interp/jit); bench arrayMap ratio 2.3x (no
regression), TOTAL jit ~812 vs interp ~2761; realworld arrayPipeline
jit median 312 vs interp 672 (2.15x, was 1.29x), TOTAL jit ~6093 vs
interp ~6453 in same slow period. Tests 97/97 + 22/22, GC-stress
micro all ok. Remaining: budget refill safepoint (large arrays resume
to Rust), scope-store callbacks (forEach accumulator shape), sort
stub Phase 3.

## Fusion budget refill safepoint (2026-12-20, local, unpushed)
Loop-head budget check now refills instead of resuming: when EDX <
charge+16 (the +16 keeps the callback plan's own edx>=16 guard from
missing to resume first — that was the real large-array exit), call
jit_fusion_refill. It accounts completed work exactly (grows
segment.budget by the grant so completed = budget - remaining stays
exact), polls ExecutionControl::safepoint when requires_poll (grant
capped at interval-1=2047 then, else BUDGET=8192), returns new
remaining / 0 = resume fallback / negative = terminated exit kind.
No JS runs and nothing allocates in refill, so driver state, callback
identity guard and embedded pointers stay valid; under GC stress it
roots result/acc + thisArg stack state, collects, and falls back to
resume (epoch invalidated). Frame slots were canonicalized at the
call escape point, acc/result/thisArg are canonical, so no
delayed-double leak. Stats: fusion_budget_refills counter (fusion is
not emitted in stats mode).
Also fixed pre-existing debug abort: fusion_site_operands sliced the
bytecode tail into InstructionIterator, misaligning wide/extra-wide
operands (alignment is relative to bytecode start); now manual
unaligned decode. Reproduced on baseline dabe1388 debug build.
Measure (interleaved medians, checksums OK): fusion_large 5kx200
map 242/93, filter 273/105, reduce 198/74, forEach 205/78
interp/jit (~2.6x, was parity); map100k parity 2450/2478
(allocation/GC dominated; --min-heap-size 256MB jit 1942 vs interp
2617), reduce100k 2013/1439 (1.40x). Repeated small fusion calls
also stay native now (segment budget no longer drains across calls):
bench arrayMap jit 13 (was ~106), TOTAL 530 vs interp 1935;
realworld arrayPipeline jit 61 vs interp 573 (was 312), TOTAL jit
4458 vs interp 4942. Tests 98/98 + 22/22 (new
callback_fusion_budget_refill_large_array: refills>100 asserted,
type-change/hole past refill boundary, GC-stress variant).

## 2026-12-20 Phase 3 sort comparator stub
See CALLBACK_FUSION.md Phase 3 section. Key lesson: fusion
recording only happens at native call sites, so segment
residency of the caller loop gates everything; the LCG
BitAndImm double guard exit kept sortObjects' sort call in the
interpreter. Bitwise ToInt32 double conversion fixed residency
and sortObjects went 1421 -> 398ms. Also JumpToBooleanTrue was
the missing analyze opcode for `||` tiebreak comparators.

## Map/Set builtin IC (2026-12-20)
Profile: mapSetOps loss was Map get/set + Set add call boundary
(decomp: mapGetSet jit 489 vs interp 372, setAdd 107 vs 85; iteration
already won). Added builtin identity IC bit 26 (op in guard) for
Map get/has/delete/set and Set has/delete/add: generated identity
guard + jit_map_set_call helper performing the op directly on
collection data (SameValueZero via ValueCollectionKey), first call
via jit_try_map_set fills IC; wrong receiver/override/argc mismatch
miss to generic (TypeError preserved). Two-arg sites only take this
path. Results: mapGetSet 489->337 (interp 338), setAdd 107->63
(interp 86), realworld mapSetOps 698/590 = 1.18x, TOTAL 4999/3924
1.27x, bench TOTAL jit 553 vs interp 2059. Tests 100/100 + 22/22
(new map_set_builtin_inline_cache), GC stress ok.

## Map/Set string-key hash investigation (2026-12-20)
Profile: FlatString.hash_code is already lazily cached per string
object (SipHash over code units, computed once); table probe then
hashes that u32 with SipHasher13. Fresh "k"+i keys are ConcatStrings
(verified by instrumentation: flat=false), so each get/set pays
flatten (Vec + heap alloc) + hash_code compute, same as interpreter;
there is no JIT-side concat code-unit accessor to content-hash
without flattening. The actual JIT-only gap was handle accumulation:
jit_map_set_op created 2-3 handles per call with no handle scope, so
they piled into the caller's scope (512-handle blocks, all scanned
by every GC). Prekey micro (hash already cached) jit 359 vs interp
212 proved it was not hashing.
Fix: no-handle fast path in jit_map_set_op for flat/non-string keys
(stack-fixed handle for ValueCollectionKey, direct table probe,
insert_without_growing when room, get_mut overwrite when full,
Set add-present short-circuit; set_data_ptr avoids set_data()'s
handle). Concat keys / table growth take the old path under
handle_scope_guard. Wrong-kind receivers miss to generic.
Canonical-string content cache (probe with equal flat string to
reuse cached hash_code) was implemented and dropped: concat keys
bypass it, prekey paid the lookup (117->136-147ms), flat-fresh
slice keys were ~neutral (437 vs 436ms).
Results (interleaved median, VM slow/noisy): mapGetSetPrekey jit
359->118 (interp 204, 1.73x), mapGetSet 453->367 (interp 465,
1.27x), setAdd 92->77 (interp 122), decomp full 1231->706 (interp
910, 1.29x), realworld mapSetOps 901/684 1.32x (was 1.18x),
closureHandlers 329/276 1.19x, bench TOTAL jit 716 vs interp 2938
(4.10x, slow period absolutes). Tests 101/101 + 22/22 (new
map_set_string_key_fast_path: key identity, growth/delete-reinsert,
long/two-byte keys, GC stress variant), mapset_correct GC stress
ok, Windows msvc type-check passes.
Remaining: concat-key flatten+hash per op (needs concat accessor or
interpreter-side change = proposal), SipHasher13 probe hash.

## Helper handle-scope audit (2026-12-20, local)
Diagnosis: treeTraversal alone 0.95-0.99x but 0.52-0.67x in the
full realworld suite, worsening with sortObjects repetitions --
not VM drift. jit_fusion_sort gathered per-element handles
(~300/call, ~604k over sortObjects(2000)) with no handle scope,
so they accumulated in the dispatch loop's scope, scanned and
retained by every GC. Same bug class as the Map/Set fix above,
present in every allocating/JS-entering helper.
Fix: JitHelperHandleScope in jit_bridge.rs -- enters a handle
scope per helper invocation, pops on drop, re-handles only a
thrown value stored in JitHelperResult::error into the parent
scope. Results are raw values in frame slots / driver state /
heap before return, so no other handle needs to escape (fusion
result/acc state is rooted at refill/resume; dest slot on
completion). Applied to: jit_fusion_sort, fusion_prepare,
fusion_resume, jit_fusion_refill, jit_effectful_bytecode,
jit_call_bytecode, jit_call_with_receiver,
jit_set_named_property_miss, jit_set_string_property, and the
allocating chain walk in jit_get_index_or_string (null result,
no throw). finish_segment terminal raise/suspend wrapped in
handle_scope! escaping EvalResult<Option<Value>>.
Audited, no guard needed (no allocation / no JS entry / no
handles): mega get/set, jit_set_named_property (transition
no-grow), jit_get_named_property, load/store scope/module,
pop_scope, check_iterator, type_or_super, numeric,
load_constant/global, dense_index, strict/null compare,
combined store (delegates to guarded miss), try_iterator_next,
try_array_push/math/char_code_at (allocation-free subsets),
map_set (already guarded), return_bytecode, direct_link
resolver, compile/seed/record paths (no GC handles), pure-bits
helpers in jit.rs (log_not/truthiness/number_binary).
Results (median of 3 interleaved A/B vs pre-fix binary, checksums
match): realworld treeTraversal jit 623->337 (interp 308, 0.91x),
sortObjects 315->211 (5.91x), arrayPipeline 195->64 (9.83x),
mapSetOps 545->553 (1.26x, noise), TOTAL jit 3691->3155 vs
interp 4919 (1.56x). sort_then_tree micro: tree rounds stable
~370-393 after vs 320-452 before, sort ~216-234 vs 240-330.
bench TOTAL jit 552->556 (noise), checksums match.
Tests 102/102 + 22/22 (new helper_handle_scope_no_accumulation:
sort/tree/fusion/strkey interleave, thrown-sentinel identity via
sort comparator, fusion resume, getter; GC stress variant).
sort_correct/fusion_correct/mapset_correct GC stress ok.
Windows msvc type-check passes.

## stringProcess 2026-12-20 (local, unpushed)
Decomposition: split ~25, join ~29, replaceRegex ~135 (parity),
mapUpper 137 parity, splitFilter 135 parity. Cause: fusion
callbacks w=>w.toUpperCase() and w=>w.length>3 had no plan
(CallWithReceiver / length on string arg), so every element
resumed to the Rust loop + call_object.
Fix: InlinePlan GetArgLength (string/dense-array arg length in
generated code) and StringMethod (toUpperCase/toLowerCase/
trim/trimStart/trimEnd fused from GetNamedProperty+
CallWithReceiver argc0, helper transform). StringMethod plans
are fusion-only: prepare validates String.prototype identity
per fusion call (no user code between prepare and driver), at
most one per plan, driver state rooted across allocation,
epoch change during allocation misses to resume. Ordinary
inline and sort comparator plans reject string_methods.
Micros (200k iters, loop-in-function): mapUpper 712->214,
filterLen 578->94, mapLen 524->86 interp/jit.
realworld stringProcess 491/313 = 1.57x (was 0.96x jit 514),
TOTAL 4810/2893 = 1.66x. bench TOTAL jit 534 vs interp 1860.
Tests 103/103 + 22/22 (new
callback_fusion_string_method_and_arg_length: unicode
sharp-s/ligature/dotted-I, override, deleted trim, mixed
non-string length, array length, number receiver throw,
GC-stress variant). Remaining: replace regex literal fast
path (~135 parity), split/join parity.

## regex literal fast path 2026-12-20 (local, unpushed)
Profile: replace(/O/g,"0") on 96-char text ~3.5us/call parity;
literal creation cheap (compiled regexp in constant), cost is
@@replace loop: exec per match + substring/concat_all allocations.
replaceAll string ~1.7-2.4us same shape. regexMatch kernel
patterns are non-literal ([\w.]+@, \d+, captures) so untouched.
Fix: builtin identity IC bit 27 (op in guard) for
String.prototype.replace/replaceAll/search + RegExp.prototype.test
with literal pattern (string arg, or RegExp whose escaped source
has no metacharacters; "(?:)" = empty). Helper scans code units
and builds result in one allocation. Validation: common shape,
builtin exec (FastRegExpProtoGuard), proto is realm
RegExp.prototype with builtin Symbol.replace/search, flag getters
builtin for replace (@@replace reads flags). Miss before side
effects: $-substitution, function replacement, non-literal,
coercion, subclass/override, replaceAll non-global (throws
generically). lastIndex: global replace resets 0, sticky reads
integral lastIndex and sets match end / 0 on miss, non-global
non-sticky untouched, search untouched (reset+restore net).
Write deferred until after result allocation. Case-insensitive
only ASCII pattern over one-byte text (unicode also all-ASCII
text); empty pattern advance by code point with u/v.
Micros 200k iters interp/jit: replaceLiteral 674->126,
replaceHoisted 645->103, replaceAllStr 359->91,
replaceStrFirst 65->41, testHoisted 50->23.
realworld stringProcess 495/192 = 2.58x (was 1.57x jit 313),
TOTAL 4812/2862 = 1.68x. bench TOTAL jit 539 vs interp 1917.
Tests 104/104 + 22/22 (new
literal_string_regexp_replace_search_test: g/y lastIndex, empty,
i folding incl Kelvin, $-patterns, unicode, override
Symbol.replace/exec/flags, subclass, coercion, GC-stress
variant). regex_literal_correct.js interp/jit/GC-stress all ok.
Windows msvc type-check passes. Remaining: split/join parity,
non-literal regex (exec/match object allocation), templateLiteral.

## split/join builtin IC 2026-12-20 (local, unpushed)
Bit 28 (op in guard): String.prototype.split with primitive
string/undefined separator + numeric limit (ToUint32 exact), and
Array.prototype.join over fast dense arrays of primitives
(string/number/bool/null/undefined). Split scans flat text
directly (jit_literal_find) into pre-sized dense storage, empty
pieces share the empty-string singleton; join builds one
allocation from borrowed flat element pointers (rooted via the
receiver array, no GC-heap allocation until the result; concat
elements/separator, holes, objects, bigint, symbol miss to
generic; results >8M code units stay lazy-concat). Object
separator (@@split), coercions, array-like/subclass-with-proto-
indexed receivers miss before side effects. Arities generated
code does not emit (split(), join(), extra args) are handled in
the first-call try path without filling the IC.
Profile: generic split = call boundary + handle Vec + iterator
find per piece; generic join = 2 concat nodes + PropertyKey per
element. Allocation still dominates split (one substring per
piece), so split gains less than join.
Numbers (2026-12-20, A/B vs pre-change binary, median of 5
interleaved, direct-loop micros micro/splitjoin3.js): splitSpace
440->339, joinDash 542->120, splitJoin 1011->472, joinNums
2030->495 (interp 404/520/1018/2022). realworld stringProcess
281->206 (interp 633, 3.07x; was 2.58x), TOTAL noise-level.
Arrow-wrapper micros (micro/splitjoin2.js) show no gain: short
leaf callees containing only a builtin CallWithReceiver are
never function-compiled (short-segment suppression), so the
try/IC path never runs and the generic builtin executes in the
interpreter. Same applies to literal replace/Map/Set leaf
wrappers. Next candidate: InlinePlan op for builtin-IC calls
(split/join/literal/mapset) so leaf inlining reaches the
helper, or admission relief for such segments.
Tests 105/105 + 22/22 (new split_join_builtin_inline_cache),
splitjoin_correct.js interp/jit/GC-stress all ok, Windows msvc
type-check passes (link/runtime unverified).

## InlinePlan BuiltinCall op (2026-12-20)
Arrow-wrapper short leaves now reach builtin fast paths via a
new InlineInstr::BuiltinCall: analyze_inline recognizes
GetNamedProperty(name in join/split/replace/replaceAll/search/
test/get/has/delete/set/add/charCodeAt) + arg setup +
CallWithReceiver, in ordinary inlining and fusion callbacks
(sort comparator excluded: no VM pointer in stub). Receiver/
arg locs are spill/arg/this/const; string constants embed bits
(plans/code cleared on GC); regexp literals are NOT
materialized - NewRegExp registers track the CompiledRegExp
constant and replace/search/test run on pattern+flags with
fresh lastIndex 0 (sticky/global exact, object unobservable
because fast path requires string replacement). Helper
jit_plan_builtin_call revalidates per execution: prototype
method identity (cached shape+location+method-bits in
JitState plan_builtin_cache, cleared on GC; override at same
location mismatches bits, delete/accessor changes shape),
receiver proto == intrinsic proto with no own shadowing
property (string/regexp receivers analogous), then runs the
existing IC fast-path helpers (join/split/literal/Map-Set).
Miss is before side effects; pure ops and Map set/Set add are
idempotent under epoch-miss re-execution (sticky non-global
replace and global/sticky test on materialized RegExp miss in
helper); delete is restricted to flat/non-string keys
(no allocation, epoch cannot change); no miss-capable op may
follow a delete in the plan. Fusion driver state
result/args/thisArg rooted across allocation and written
back. StringMethod plans also allowed in ordinary inlining
now (helper validates String.prototype identity when no
fusion state). Math.* excluded: receiver provenance is a
global load outside the plan subset. push excluded after
measurement: wrapper regression (jit ~145 vs interp ~96,
fresh-array push validation outweighs frame saving); direct
push keeps bit24 IC. Helper push arm remains for the op
encoding but analyze never emits it.
Numbers (2026-12-20, interleaved, micro/builtin_wrapper.js
200k iters, interp/jit): joinWrapper 259/70, joinCallback
1357/453, replaceWrapper 872/114, splitWrapper 220/145,
mapGetWrapper 40/22, mapSetWrapper 74/77 (parity),
setAddWrapper 66/67 (parity), upperWrapper 47/32,
charWrapper 31/8, replaceCallback 1687/413,
mapGetCallback 468/242. Checksums match. bench TOTAL jit
739 vs interp 2962 (VM slow period, propWrite/protoRead
noise), realworld TOTAL 6424/4068 = 1.58x, stringProcess
631/211 = 2.99x, mapSetOps 947/716 = 1.32x,
arrayPipeline 722/99 = 7.29x.
Tests 106/106 + 22/22 (new inline_plan_builtin_call_wrapper:
override after mature, own prop, subclass, wrong receiver,
getter once-per-call, exception identity, polymorphic
wrapper, global test lastIndex, GC-stress variant),
builtin_wrapper_correct.js interp/jit/GC-stress all ok,
Windows msvc type-check passes (link/runtime unverified).

## Multi-this-prop plans + deferred this-store (2026-12-20)
classInstances was 0.81-0.88x: inc/move/dist2 each touch two
own properties of `this`, so no InlinePlan formed (single
this-prop limit), the caller OSR segment FrameHandoffed on
every method call (~10.7 instr/entry, 12664 entries) and was
suppressed ~492k times. Fix, JIT-side only:
- InlinePlan this_prop_names (cap 4) with one entry receiver
  shape guard and a patched displacement per property
  (patch key pc+((prop+1)<<40), disp-only sites shape_off=0);
  receiver held in a spill slot, so scope plans no longer
  clash over R11. Bridge patches disps first, entry shape
  last; writability required only for stored props.
- Straight-line plans defer this-stores to Ret: snapshot spill
  slots, reads of a deferred prop rewrite to the snapshot.
  Arithmetic/builtin misses before Ret re-execute the whole
  call with the heap untouched, so miss-capable ops may now
  follow a (deferred) this-store (move shape). Jump plans
  keep immediate stores and the old rule. BuiltinCall on
  `this` itself is rejected with deferred stores (length
  observability).
- push BuiltinCall enabled for this-derived receivers in
  deferred plans (this.history.push(this.value)); argument
  setup may contain this-prop access. Push helper is
  try_append no-alloc, miss precedes any heap store.
  Fresh-array/arg push wrappers stay excluded (regression).
Numbers (median of 3 interleaved vs pre-change binary,
checksums match): classInstances standalone interp 172 /
jit 202->87; in-suite 168/86 = 1.95x (was 204); realworld
TOTAL jit 4109->3798 (interp 6567, 1.73x); bench TOTAL jit
754->732, methodCall 11->12 noise, objectAlloc 75->71.
Tests 107/107 + 22/22 (new
inline_plan_multi_this_prop_deferred_store: string/valueOf
coercion once, push override, proto mutation, subclass,
frozen, exception identity, polymorphic, double fields,
GC-stress variant), class_correct.js interp/jit/GC-stress
all ok, Windows msvc type-check passes (link/runtime
unverified).

## numberFormat/regexMatch (2026-12-20, unpushed)
Profile: numberFormat = toFixed/toString/parseFloat call
boundary + method fetch on number primitives (GetNamedProperty
helper-missed every iteration: receiver is not a pointer, so no
proto IC) + concat allocation. regexMatch = @@match/@@replace
protocol frames + one exec frame per match on non-literal
patterns. Also found a segfault: InlinePlan compiled-regexp
tracking was removed by the CallWithReceiver dest write before
conversion when dest == receiver register (/ell/.test(s)
wrapper, hot loop); fixed by keeping tracking until the call
arm converts it.
Fixes, JIT-side only:
- General RegExp builtin IC (bit 29): String.match/replace/
  replaceAll/search + RegExp.exec/test on common-shape RegExp
  with builtin exec, Symbol method identity, builtin flag
  getters where generic reads them; matcher runs in helper,
  match object built in place (groups/indices), lastIndex
  written once with final value on success, miss restores
  entry state by never writing. $-replacement/function/
  coercion/subclass/own-exec miss generic.
- InlinePlan match/exec ops + compiled-literal forms
  (fresh RegExp materialized in helper); replace/search/test
  plan ops fall back from literal to general. Sticky/global
  lastIndex-advancing forms miss in plans (epoch re-execution
  idempotency).
- Number/global builtin IC (bit 30): Number.toFixed/toString
  (radix 10) + plain-Call parseFloat/parseInt/Number/String on
  primitives; exact ryu_js toFixed, prefix parseFloat,
  u64 parseInt (overflow generic), full-string Number subset.
  Plan ops for toFixed/toString wrappers.
- Primitive receiver method-fetch IC (read location bit 31,
  bit 30 = bool): number/bool own-prototype data property,
  method bits in proto field, prototype validity guard checked
  in generated code at the slow label; 1-way fill at exact slot
  to avoid thrashing single-slot call ICs sharing the 8-way
  group base ((i*1.25).toString() shape).
Numbers (median of 5 interleaved standalone, checksums match):
regexMatch kernel interp 135 / jit 114 (was 0.79x in-suite);
numberFormat kernel interp 246 / jit 201 (was 0.72x in-suite).
Direct micros: toFixed 577-647 -> jit 249-275, toString
472-582 -> 197-211 (1M iters). In-suite first run still
~0.94-0.97x (warmup/heap), second run in same process
regexMatch 112, numberFormat 210 vs interp 162/329.
realworld TOTAL 6219/3655 = 1.70x (median of 3 interleaved,
VM noisy); bench TOTAL jit 696 vs interp 2690.
Tests 109/109 + 22/22 (new regexp_general_match_exec_replace,
number_format_parse_builtin_cache), regex_general_correct.js
and number_format_correct.js interp/jit/GC-stress all ok,
Windows msvc type-check passes (link/runtime unverified).
Remaining: concat allocation chain in numberFormat,
templateLiteral 0.64-0.69x, callbackPipeline 0.84x.

## templateLiteral string Add / ToString fast paths (2026-12-20, unpushed)
Profile: template compiles to ToString + Add chain; each fragment
paid the generic effectful helper (decode, activation capture,
ToPrimitive protocol) -- ~13 helper calls per inner iteration.
Fixes, JIT-side only:
- ToString: string operand copies in generated code; other
  primitives convert in jit_to_string_fast; object/Symbol fall
  through to generic effectful (coercion order/exceptions exact).
- Add: SMI stencil miss (cold path only, numeric code pays
  nothing) checks one operand string + other string/non-pointer
  primitive, then jit_string_add revalidates, converts primitive
  other operand, concat rope; empty operand returns the other
  string; object/Symbol/length-overflow return 0 before side
  effects to generic numeric miss.
- SMI 0..256 decimal string cache in JitState (weak, GC-cleared
  like string_units).
Numbers (median of 5 interleaved standalone micros, checksums
match): full kernel interp ~369 / jit 246 (was jit ~360, 0.64x
in-suite); string interp ~562 / jit 432; number interp ~687 /
jit 472; plain concat chain parity ~1048 both. realworld
in-suite templateLiteral 331/249 = 1.33x, TOTAL 6378/3211 =
1.99x (median of 3). bench TOTAL jit 712 vs interp 2815 (VM
slow period). Tests 110/110 + 22/22 (new
template_literal_string_add_fast_path), template_correct.js
interp/jit/GC-stress all ok, Windows msvc type-check passes
(link/runtime unverified).
Remaining sub-parity: treeTraversal 0.95x this run,
callbackPipeline ~1.01x.

## treeTraversal update 2026-12-21 (pop IC + plan pop + backoff streak)
Profile: build/sum recursion parity, iterative stack walk jit
146 vs interp 108 — stack.pop() had no builtin IC (push bit24
existed), so every pop went through the effectful helper
(613k resumes). Added Array.prototype.pop to bit-24 IC
(guard 1, push guard 0; argc selects body at compile time,
guard double-checked): generated code validates array kind /
extensible / length-writable / dense, hole -> slow (proto may
supply), empty -> undefined, slot cleared to empty on pop.
Helper jit_try_array_pop fills IC; PLAN_BUILTIN_POP (28) for
wrappers, non-idempotent like push/delete (no miss-capable op
after). Also Backoff streak now counts any short exit, not
only same (pc,reason) repeats — recursive activations
alternate FrameHandoff/Return keys. Adaptive-backoff
default-on was tried and dropped: breaks existing count
assertions in adaptive/direct-link tests (kept opt-in).
Numbers (median, checksums match): iter micro jit 146->23
(interp 108), full tree micro 353->231 (interp ~311), build
~123 parity-ish (interp ~117), sum parity. Realworld
treeTraversal 352/204 = 1.73x in-suite (was 0.99x), TOTAL
5080/2345 = 2.17x. Bench TOTAL jit ~558 vs interp ~2033,
fib 31/callLoop 13 no regression. Tests 111/111 + 22/22
(new array_pop_inline_cache_and_plan), tree_correct.js
interp/jit/GC-stress all ok, Windows msvc type-check pass.

## mapSetOps round 3 (2026-12-21, unpushed)
Profile (decomp median of 5): mapGetSet jit 234 (prekey 77),
mapIter 127, setAdd 57, setForEach 48 parity, full 475.
Three JIT-side fixes:
- Short flat concat: jit_string_add builds one-byte results
  <= 32 units directly as FlatString instead of a concat rope.
  Fresh "k"+i keys previously paid flatten (Vec alloc + heap
  alloc + copy) at the first Map/Set probe; now the key is
  flat, hash_code caches on it for get+set, and dynamic
  string-key property access hits the strkey cache (it
  required is_flat). Accumulation chains stay ropes past the
  threshold. mapGetSet 234->141-147, closureHandlers in-suite
  218->59.
- GetIterator/IteratorClose fast paths in the effectful
  helper for intrinsic Array/Map/Set iterables/iterators:
  proto identity + no own @@iterator + @@iterator/next builtin
  identity revalidated, iterator object created directly;
  close is a no-op after validating no `return` anywhere on
  the chain. Overrides miss generic. mapIter 127->95-96
  (destructure was 1 GetIterator + 1 IteratorClose effectful
  resume per entry).
- Map/Set forEach callback fusion: FusionMethod::MapForEach/
  SetForEach stub-driver (like Sort) with scope-store plans
  allowed (driver state in Rust locals/handles; miss-capable
  ops after the first scope store and backward jumps over one
  are rejected at recording, so a stub miss re-executes that
  one entry via call_object). Driver mirrors the builtin
  GcSafeEntriesIter visitation (add visited, delete-before-
  visit skipped, tombstones followed); sloppy this-boxing,
  brand/callable errors miss generic. setForEach 48->6,
  mapForEach 32->4.
Numbers (median of 5 interleaved decomp, checksums match):
full interp 710 / jit 356 = 1.99x (was 475, 1.49x);
mapGetSet 324/147, mapIter 202/95, setAdd 82/57,
setForEach 48/6. Realworld in-suite mapSetOps 681/356 =
1.91x (was 705/479 1.47x), TOTAL 4928/2052 = 2.40x.
Bench TOTAL jit 528 vs interp 1941, no regression.
Tests 112/112 + 22/22 (new
map_set_for_each_fusion_and_iterator_fast_paths: forEach
mutation/thisArg/exception/subclass/override/wrong receiver,
@@iterator and iterator return overrides, flat concat keys,
GC-stress variant), mapset_fusion_correct.js interp/jit/
GC-stress all ok, Windows msvc type-check passes (link/
runtime unverified).
Remaining: mapGetSet vs prekey gap is concat alloc +
hash_code SipHash compute per fresh key; Map/Set iterator
next still effectful per entry (entry pair + result object
allocation in the builtin; field offsets are not exported
JIT-side); setAdd probe hash.

## destructuringSpread update 2026-12-21 (unpushed)
Profile (decomp 200k iters, jit): objDestrRest 180, spreadObj
143, objValues 108 (slower than interp 87), arrSpread ~100,
arrDestrRest 75. Segment resident; costs were helper bodies:
generic CopyDataProperties (own_property_keys alloc, per-key
get_own_property/get/create_data_property, excluded HashSet)
twice per iteration, generic Object.values protocol, ToObject
effectful resume.
Three JIT-side fixes:
- CopyDataProperties fast path in the effectful helper:
  ordinary array-mode source with no indexed properties and
  all own enumerable props data (enumerable accessor misses
  generic so getter order/count exact; private/non-enumerable
  skipped), ordinary extensible non-prototype dest, existing
  dest keys must be configurable data else miss before any
  mutation (generic reproduces partial copy + throw).
  Excluded keys compare raw bits like the generic hash set.
  Key/value handles collected before mutation (GC-safe, no JS
  runs); alloc failure returns false, generic re-copy is
  idempotent. Nullish source is a no-op.
- Object.values/keys/entries on the bit-28 cache (ops 3/4/5,
  receiver ignored, object is arg0): same own-enumerable-data
  collection, string keys only, dense result (pair arrays for
  entries). Non-object/indexed/accessor/map/exotic miss
  generic; argc 0 stays generic (TypeError).
- ToObject generated-code inline: pointer with kind byte below
  Shape copies directly; nullish/primitives take generic path.
Numbers (median of 3 interleaved decomp, checksums match):
spreadObj jit 143->92, objDestrRest 180->78, objValues
108->42, full 745->463 (interp ~1215). Realworld in-suite
destructuringSpread 390/96 = 4.06x (was 395/223 1.77x),
TOTAL 4995/2003 = 2.49x. Bench TOTAL jit 542 vs interp 1972
(noise, objectAlloc 50). Tests 113/113 + 22/22 (new
copy_data_properties_and_object_own_fast_paths: getter
order, Symbol keys, computed exclusion, integer keys, wide,
delete, proto, override, exception identity, GC-stress
variant), destr_correct.js interp/jit/GC-stress all ok,
Windows msvc type-check passes (link/runtime unverified).
Remaining: NewObject/NewArray allocation helpers (2+2 per
iteration), GetIterator helper + IteratorNext steps for
array spread/destructure, DefineNamedProperty transitions.

## Raw Value across allocation audit + segfault fix (2026-12-21)
Repro: kernel order treeTraversal->destructuringSpread->
closureHandlers->regexMatch->numberFormat->templateLiteral
(--jit, short path) segfaulted deterministically; introduced
8a6796c8 short flat concat. Root cause: jit_string_add passed
raw left_string/right_string to jit_short_flat_concat after
right-side conversion allocation could GC-move the left string;
handles existed but were unused on that path. Fix passes
handle-derived values.
Full audit of jit_bridge.rs/jit.rs/jit_state.rs/direct_link.rs/
code_cache.rs for raw Value/HeapPtr held across allocation/GC/
JS entry. Frame slots are GC roots updated in place and the VM
stack Vec buffer does not move on GC, so fp retention is safe;
IC/strkey/plan_builtin/string_units/smi_strings/inline+fusion
sites/code cache all clear on GC (invalidate_for_gc).
BUGs found and fixed (all "root before first allocation /
re-derive from handle" shape):
- jit_string_add flat concat raw operands (known segfault).
- jit_get_named_property_mega primitive: value/shape raw across
  request_own_validity_guard allocation; re-derive from rooted
  prototype after guard.
- strkey_transition_fill: key/name/shape raw across guard and
  define allocations; rooted, fp re-read after define. Also
  jit_set_string_property fp re-read after intern.
- jit_map_set_op scoped Map set: arg1 raw across key flatten;
  rooted before conversion.
- jit_string_literal_op / _compiled_op: text/arg1 raw across
  pattern/source flatten; rooted at entry. _execute:
  replacement_flat raw HeapPtr across text flatten; both flats
  now flatten_to_handle, text/arg1 rooted first.
- jit_regexp_op: text/arg1 raw across guard/replacement
  flatten, arg1 re-handled after flatten, no-match returned
  raw text_value, text_flat raw across matcher/substring
  allocations; all rooted/handle-derived. _compiled_op:
  text/arg1 raw across RegExp materialization; rooted.
- jit_split_op: separator raw across receiver flatten; rooted
  first, sep via flatten_to_handle.
- jit_plan_builtin_call: receiver/arg0/arg1 raw across a
  first op attempt that allocates and misses, then reused by
  the fallback attempt; rooted, op calls re-derive.
- try_* IC fills: function bits raw across op allocation
  (stale identity bits in IC; address reuse could false-match);
  re-read from frame slot after op. IC *_call entries re-read
  fp before result write.
- fusion_prepare: driver state[7] thisArg stale if result
  allocation GCs (was only saved by callback guard miss);
  rooted and written back.
SAFE verified: short_flat_concat (stack copy before alloc),
toString/primitive conversion, mega own/set/transition (no
alloc), string-key chain walk (receiver handle across intern),
effectful/call/finish (activation identity + epoch/fp/pc
validation), CopyDataProperties + Object.values/keys/entries
(key/value handles, dense re-fetch), GetIterator/IteratorClose
(handle before alloc), record_inline_site/fusion species
(Rust-only alloc), plan_string_method (state root/writeback),
fusion resume/refill/sort/Map-Set forEach (handles + epoch),
iterator_next, Map/Set fast path (no alloc), literal_regexp +
build_match_object (handles), number/push/pop/math/charCodeAt
(primitive/no alloc), join (segments copied to buf before
final alloc), inline-plan spill/const bits (epoch miss on GC),
fusion driver + IC generated code (frame-slot re-read, tables
GC-cleared), jit_state/direct_link/code_cache raw-address
tables (all GC-cleared or epoch-validated).
Regression test raw_value_across_allocation_regression: rope
operands through string add, literal/general regexp, split/
join, Map set, primitive method fetch, strkey transition,
fusion thisArg, with churn; jit + GC-stress variants.

## Match result allocation (2026-12-21, unpushed)
Profile (direct-loop micro regex_direct.js, 200k iters): matchG
interp ~660 / old jit ~550, replaceDigits 300/224, execGroups
147/141, test 91/90. Arrow-wrapper decomp is parity (polymorphic
call site, plan does not form); kernel shape is direct. Groups
object already skipped when unnamed, indices only with d, match
object already common-shape + inline props.
Implemented in jit_regexp_op_inner (shared core split out):
- general replace: one flat allocation from flat text/replacement
  units (was per-part substrings + concat_all rope nodes);
  >16M-unit result misses before lastIndex write.
- global match: collect ranges first, exact-size dense array,
  substrings from text_flat handle, empty matches share the
  empty singleton (was Vec<Handle> pieces + flatten per substring).
- match object: captures via text_flat, empty singleton,
  matched-name HashSet only when named groups exist.
- compiled-literal plan ops: no RegExp materialization, inner
  runs on CompiledRegExp directly (fresh lastIndex 0, no write).
Numbers (A/B old/new binary, median-ish interleaved): replaceD
224 -> 179, matchG 550 -> 536, exec/test noise; realworld
regexMatch jit 92 -> 86 (interp ~110, 1.27x), TOTAL noise;
bench TOTAL jit 538 vs interp 1938. Remaining cost is matcher
scan + unavoidable result strings/array (shared with interp).
Tests 115/115 + 22/22 (new regexp_match_result_allocation:
descriptors/order, mutation, named+d, empty, two-byte/surrogate,
compiled wrappers all ops, GC-stress variant); regex correct
micros GC-stress ok; Windows msvc type-check pass.

## Recursive inline plans (2026-12-21, local unpushed)
Profile: fib/tail/sum short recursive functions never
function-compiled (Prefix::Linkable rejected unless direct-link
wide), so internal call sites never recorded plans; bench fib
parity, tree build/sum parity-to-worse, mutual worse, direct
link catastrophic on mutual (~410 vs interp ~81). Compiling
short recursive functions alone loses (segment entry + helper
frame push per node); disabling short backoff much worse.
Implemented (JIT-side only):
- InlinePlan LoadGlobal + RecursiveCall ops. Pure bodies only
  (no side effect/builtin/scope-store/this-prop/partial),
  argc <= 2 matching site, callee = Func reg or scope/global
  provenance (global name must match function name; mutual via
  globals stays partial). Native re-entry: marker/return-address
  stack protocol, inner frame buffer mimicking JS frame offsets,
  identity guard per level, depth cap 1024, budget charge
  max(instrs,8)/call with refill safepoint (GC-stress/epoch
  change miss-unwinds; pure body re-executes whole call
  generically, preserving RangeError/exception/identity
  semantics). Fusion/stub recording excludes recursive plans.
- Function-entry acceptance for recursive shape (conditional
  jump + ordinary call) so internal sites record/mature;
  plain short wrappers still rejected.
- Mature recursive-plan site miss streak >= 512 drops plan
  (mutual scope recursion identity guard always misses).
- GetArgProp external-property displacement patching
  (negative disp encoding; previously never patched).
- 2-way last_callee admission cache (mutual alternation).
- Rejected: backoff cooldown escalation (propWrite/protoRead
  bench regression in A/B; reverted). propWrite ~70/protoRead
  ~85 bench jit slowness is pre-existing at bcd534c4 (A/B stash
  build), not this change.
- Bug found by new test under GC stress: refill miss path did
  not restore EDX (helper-clobbered), corrupting
  helper_remaining accounting; fixed restore before grant test.
Numbers (interleaved medians, checksums match): fib 20xfib24
interp 153.5 / jit 73.7 (2.08x); tail 91.9/57.3 (1.60x);
ack 20xack(3,7) 679.2/355.1 (1.91x); mutual 80.7/88.1
(0.92x, was ~99-102 jit); tree build+sum 194.8/206.4 (0.94x,
allocation + arg-prop guard per node remains). Bench fib
31 -> 14, TOTAL jit 541 vs interp 2060. Realworld
treeTraversal 363/219 = 1.66x, TOTAL 5064/2180 = 2.32x
(noisy period; templateLiteral/callbackPipeline sub-parity
in this run, unrelated shapes).
Tests 116/116 + 22/22 (new recursive_inline_plan: fib/tree
sum/tail/mutual, global reassignment observed, deep recursion
RangeError, getter throw identity, GC-stress variant);
recursion_correct micro jit + GC-stress all ok; Windows msvc
type-check pass (link/runtime unverified).
Remaining: sum/build per-node arg-prop shape guards + object
allocation; mutual admission/segment cadence.

## propWrite/protoRead regression fix (2026-12-21)
Mechanism: d5b4f2da (fusion Phase 1) changed the store mega-miss
jump from `jz =>miss_restore` (dynamic label) to
`jz >miss_restore` (dynasm local label). The only local
`miss_restore:` definition is in the fusion driver, so any
function containing SetNamedProperty without a fusion driver
failed ops.finalize() and silently never compiled outside stats
mode (stats bypasses the store IC route). propWrite/protoRead
ran interpreted; own-read-only functions were unaffected. If a
function had both, the store mega-miss would have jumped into
the fusion driver's miss_restore (wrong stack adjustment).
Fix: restore `=>miss_restore`. Regression test observes
compilation via BRIMSTONE_JIT_DUMP in a child process (stats
mode cannot see this route).
Exposed latent bug: fusion driver arg3 state slot (rsp+80) is
only written for reduce, but jit_plan_builtin_call roots state
[0,3,4,5,6,7] as Values; uninitialized stack bits (zero in
practice) hit Value::from_raw_bits(0) UB under debug GC-stress
(fusion replace callback). Previously masked because scripts
containing a named store never compiled. Fix: driver
initializes arg3 to undefined; bridge skips zero slots.
Numbers: propWrite standalone jit 82 -> 19ms, protoRead -> 23;
bench propWrite 14, protoRead 20, TOTAL jit 416 vs interp 2043;
arrayMap 13 intact. Tests 117/117 + 22/22.

## callbackPipeline/templateLiteral in-suite sub-parity (2026-12-21)
Mechanism: heap/GC state, not code-cache eviction (peak 10 entries,
0 evictions, 8 compilations, 4 cache invalidations whole suite)
and not handle accumulation. Standalone template jit ~153 vs
interp ~197 and callback jit ~118 vs interp ~102; in-suite
template ~154-268 and callback ~142-160. Forcing gc.run() twice
before the two kernels (after all prior kernels) drops jit
template 236->92 and callback 142->101 (interp also improves
194->149 / 98->82); --min-heap-size 256MB in-suite gives jit
template ~134 / callback ~118 while interp gets slower
(225/152). The last two kernels are allocation-heavy
(template concat garbage; 500k closure+scope pairs) and pay
collections triggered by prior kernels' garbage filling the
semispace; JIT paths allocate at least as much (short flat
concat copies in template chains) plus call-boundary helper
work in callbackPipeline (step has no inline plan: its body
calls the callback argument; 500k helper frame pushes).
Fix kept: (1) template-chain Add (result feeds next Add) uses
rope concat instead of short flat copy (jit_string_add_chain);
single-Add key shape keeps flat. In-suite template median
154->139, standalone ~154->148, mapSetOps/closureHandlers
unchanged. Disabling flat entirely was measured and rejected
(mapSetOps 360->464, closureHandlers 56->180).
(2) last-planless-inline-site cache skips the site hashmap
lookup on repeat calls to a planless site (callback-neutral
in measurement, kept as it removes per-call recording work
with no semantic change; cleared on GC).
Rejected: CallArg inline plan (step inlined, callback via
call_object helper with committed throw exit): correctness
passed (throw identity, TypeError, GC stress) but standalone
callback 121->183 -- nested dispatch in call_from_rust costs
more than the interpreter frame push it replaces. A
frame-push variant needs a return-continuation transform
for the plan Ret (kernel step returns undefined, not the
callback result), so it stays a proposal.
Remaining callback gap is GC pauses over closure/scope
allocation plus two frame pushes per iteration, shared with
the interpreter except for the helper boundary.

## mapSetOps further (2026-12-22, local unpushed)
Profile (median5): concat 95/36, mapGetSet 336/149 (prekey
165/77), setAdd 86/56, mapIter 204/98, setForEach 49/6,
construct parity, full 713/362 interp/jit. Iter decomp:
entriesDestr 201/97, entries 62/60, values 39/37, keys 36/38,
setForOf 66/57 -- IteratorNext effectful protocol (result
object + builtin frame per step) dominated iteration; fresh
keys paid alloc + hash_code recompute per iteration.
Implemented (JIT-side only):
- Canonical short-string cache (1024 direct-mapped, <=16
  one-byte, content-validated, weak/cleared on GC) in
  jit_short_flat_concat: repeated fresh "k"+i keys return the
  same flat string, skipping allocation and hash_code
  recomputation. String identity unobservable.
- Map/Set IteratorNext helper fast path: validate iterator
  kind + next builtin identity, advance via the same
  GcSafeEntriesIter (mutation/tombstone semantics exact),
  write value/is_done directly; KeyAndValue pair still fresh
  per spec, state stored before pair allocation (GC root
  updates field in place), key/value rooted across it.
  Field offsets mirror repr(C) extend_object layout,
  kind/done range-checked; no IC fill (generated inline
  stays array-only).
Numbers: mapGetSet jit 149->106 (cache alone), mapIter
98->65, values 37->6, keys 38->7, setForOf 57->8,
entries 60->25, full 362->292; realworld mapSetOps
678/288 = 2.35x in-suite (was 689/360 1.91x), TOTAL
4951/1802 = 2.75x; bench TOTAL jit 403 vs interp 1925.
Tests 119/119 + 22/22 (new
map_set_iterator_next_and_canonical_short_strings: mutation,
resize, exhausted, pair freshness, next override, subclass,
GC-stress variant); mapset_iter_correct micro interp/jit/
GC-stress all ok; Windows msvc type-check pass.
Remaining: get+set double SipHash probe (prekey 76),
setAdd probe, entries destructuring pair + array-iterator
steps (81), fresh-key cache lookup itself.

## Bench re-measure 2026-12-22 (HEAD dc9a4bd1, RUNS=5)
interp/jit ms: intLoop 108/27, fib 28/13, callLoop 74/13,
propRead 92/20, propWrite 55/14, methodCall 62/10, arraySum 72/29,
arrayMap 263/18, doubleMath 150/54, stringOps 97/18,
stringIndex 233/16, closureLoop 66/9, polyRead 60/19,
protoRead 72/19, bitwise 90/26, nestedLoop 57/13,
objectAlloc 55/46, compareLoop 264/38. TOTAL 1898/402 = 4.72x.
Weakest ratios: objectAlloc 1.20x, fib 2.15x, arraySum 2.48x,
doubleMath 2.78x. Largest jit absolutes: doubleMath 54,
objectAlloc 46, compareLoop 38.

## Web Tooling Benchmark semantic bugs 2026-12-24 (jit/integrated aae0ae1b)
V8 Web Tooling Benchmark v0.5.3: integrated --jit aborted at prepack
(TypeError: undefined has no properties, binding.descriptor.value)
in 2/3 runs and lebab (TypeError: expected a function,
blockVar.isDeclared) in 1/3; main interpreter completes 18/18
(geomean 0.90 runs/s, 1 run, 17m52s; Node 9.75 median of 3).

Root cause (prepack, fixed): ColdBlock::StoreMiss passed
retry_pc=None to emit_effect_exit. When a dynamic string-key
store miss reached jit_effectful_bytecode from a segment running
inside a nested dispatch (effectful_depth != 0, e.g. a
constructor reached through a call helper from an OSR-compiled
caller loop), the helper returned PreflightMiss without
executing, and the exit resumed at after_pc, silently dropping
the store. Minimal repro: class constructor calling a method
that stores this[p+"_binding"] for 8 names in a loop; iterations
32..63 lost e..h (sum 670 vs 800). Also reproduces on jit/perf
2b8b1efb (528), so pre-existing in the JIT, not integrated-only;
main has no JIT and is unaffected. Fix: pass Some(pc) as
retry_pc, mirroring NumericMiss; regression test
dynamic_store_miss_inside_nested_dispatch_is_not_dropped.
After fix prepack completes single-workload minSamples=20
(0.67 runs/s); prettier/terser/typescript/uglify-js complete
minSamples=1 (0.55/1.01/0.34/0.38).

Remaining nondeterministic JIT bug: lebab still fails ~1/6
single-workload minSamples=20 runs (findFunctionScoped returns
false for a hoisted var/param: ns/options/preact observed;
register read-back check never fired, so the loss is in hoist
traverse/register call/scope chain, not the store itself), and
source-map failed once minSamples=1 (Invalid mapping,
generated.column null) then passed. Both pass on interpreter
(integrated interp and main). Not yet minimized; profitability
trial timing is the suspected nondeterminism source.
(Cherry-picked to jit/perf 2026-12-25; the lebab bug above was
later fixed on jit/integrated only -- chain construct is
integrated-only, jit/perf unaffected.)

## IC kind-bit audit (2026-12-25): primitive entry matched prototype object

Same-class audit after the prepack (exit resume) and lebab
(flag-bit leak) fixes found a third bug. The GetNamedProperty
object IC walk matched entries on shape+key without checking
location bit 31 (primitive-receiver entry). A primitive entry's
shape is the intrinsic prototype's shape and its proto field
holds method value bits, so once a site was polymorphic,
Number.prototype / Boolean.prototype as receiver matched the
primitive entry and the walk returned the method function
object's shape pointer bits as a Value -- silent wrong result,
potential type confusion. Deterministic repro (number, plain
objects, Number.prototype, bool, Boolean.prototype through one
site): interp bad 0, --jit bad 51/20000 (first at i=12,
recurring after GC cleared/refilled the IC). Fix: object walk
skips bit-31 entries (`cmp DWORD [r9+32], 0; jl second`).
Regression test
`primitive_ic_entry_does_not_match_prototype_object_receiver`
with GC-stress variant. Pre-existing: same walk on jit/perf,
fix applied there too.

Sibling walks audited and found safe, with reasons:
- Primitive scan (same site): requires bit 31 set and bit 30
  matching receiver kind; object receivers never reach it
  (tag check routes them to the object walk / helper).
- Epoch preludes: Prim form checks the receiver tag (bool tag
  exact / number tag range excluding pointer) before returning
  method bits; Own/Proto forms compare shape immediate only
  and are only patched from non-primitive entries
  (fill_ic variant selection branches on bit 31 first).
- Store 8-way walk: key is the store pc; primitive entries are
  only filled under a GetNamedProperty pc, so no same-key
  primitive entry can exist; other sites' entries in the group
  fail the key compare.
- Single-slot walks (typeof bit 21, global bit 19,
  IteratorNext bit 23, builtin-call bits 20/24-30, global
  number-call bit 30): each checks key plus its own kind bit;
  a primitive entry (bit 31, optionally bit 30 for bool) can
  only share the key if the same pc filled it, which only
  GetNamedProperty does. The bool primitive entry's bit 30
  therefore cannot alias the number-call walk (different pc,
  key mismatch).
- Effect-exit / PreflightMiss sites: re-audited 2026-12-25,
  all resume with retry at the operation pc; no remaining
  drop-on-preflight site.
Tests after fix (debug profile, standard): 132/132 JIT
integration (131 + new regression), 24/24 core unit. Release
profile shows 3 pre-existing failures at c1ff6090 without this
change (adaptive_backoff_recovers, repeated_short_unsupported,
string_key_prototype_lookup -- profitability-timing sensitive
stats assertions); not introduced by the IC fix.

## Typed array elements and length (2026-12-26)
Before: every element access took the generic helper (stores the
effectful one), at or below interpreter speed, and `a.length`, an
accessor on %TypedArray%.prototype, left the segment on each read.
Now, JIT-side files only:
- One read and one store subroutine per body (emitted only when a
  dynamic read or store exists) handle all kinds except Float16 and
  BigInt. Call sites reach them after the ArrayObject kind check fails,
  so dense arrays execute the same instructions as before. Carry set
  means take the helper.
- They require a fixed-length view, an index in bounds, and a live
  buffer that still covers the view (resizable buffers can shrink).
- The helpers then try the interpreter's typed_array_fast_get/set:
  Float16, length-tracking views, out of bounds, detached, clamping a
  double, doubles outside i64. BigInt and non-number values stay
  generic, so coercion order and exceptions are unchanged.
- The named-read helper computes `length` when lookup finds the
  intrinsic getter and the receiver is a fixed-length view. Lookup runs
  on every read, so overrides are seen. Length-tracking views still
  leave the segment.
- Field offsets are private upstream. They are derived from the repr(C)
  layout, guarded by size assertions, and checked against the accessors
  in typed_array_layout_matches_accessors.
Numbers (micro/typed_array.js, 1M accesses, best of 4, ms; interp /
before / after): Uint8 read 28/42/6, write 24/47/6; Int32 38/26/6,
31/31/6; Float64 41/21/7, 31/22/5; Float64 += 60/44/15; `i < a.length`
loop 144/95/17. The machine alternates between two speeds, so treat
ratios as approximate. Instruction counts: bench.js +0.0005%,
realworld.js +0.05%, checksums equal.
Tests: core 30/30, integration 148 passed with the same two snapshot
failures as before. micro/typed_array_correct.js compares conversions
with DataView; a separate differential run without Float16 matched Node
22. Windows msvc type-check passes (runtime unverified).
Not done: typed array ops inside inline plans and fusion, and port to
jit/integrated.

## Math, String and Array builtin operations (2026-12-26)
Twenty builtins that had no cache now run in a dedicated helper behind
the per-site identity guard (IC bit 23, OPS index and argument count in
guard; vm/jit_bridge/builtin_op.rs): Math sqrt/round/sign/clz32/imul/
max/min/random, String.fromCharCode, String.prototype charAt/indexOf/
includes/startsWith/endsWith/slice/substring, Array.isArray and
Array.prototype indexOf/includes/slice. JIT-side files only.
- Only arguments that need no user-visible conversion are accepted
  (numbers for Math, flat strings, SMI or undefined positions, dense
  arrays). Everything else returns before any side effect, so coercion
  order, exceptions, holes, species and overrides stay generic.
- Single-unit results reuse the VM's unit strings. Short searches check
  first-byte candidates before preparing a memmem search.
- An operation that allocates can collect, which clears the code cache
  while the body still runs. The helper reports that and the segment
  leaves after the call.
Numbers (micro/builtin_op.js, 1M calls, best of 4, one run, ms; interp /
before / after; ratios vary with the machine's two speeds): sqrt
73/83/17, max 51/49/17, imul 44/41/14, fromCharCode 60/57/17, charAt
92/80/24, indexOf 70/149/19, includes 75/122/17, slice 75/121/29,
isArray 48/71/13, Array indexOf 140/206/16, Array slice 129/161/93.
Array slice still spends about a third of its time on species lookups
and the rest mostly on allocation.
Instruction counts: bench.js and realworld.js +0.29%. The hot kernels
are unchanged; the difference is rustc no longer inlining a hash map
lookup into ShapeRegistry::get_root_object_shape.
Tests: core 31/31, integration 149 passed with the same two snapshot
failures as before. micro/builtin_op_correct.js compares every hot call
with Reflect.apply (also passes on Node 22). Windows msvc type-check
passes (runtime unverified).

## f.call, f.apply and getters (2026-12-26)
These ran the target through a nested dispatch loop from Rust, at
interpreter speed or below. Sites now record the target like an ordinary
call and expand its inline plan. JIT-side files only.
- f.call(this, ...args): guard on Function.prototype.call, then the plan of
  f with its arguments one slot further.
- f.apply(this, array): dense array of the recorded length (at most 4)
  without holes. Elements are copied to the native stack, so writes to
  parameters do not reach the array.
- Getters: a cache entry (its key has bit 63 set, so the data property walk
  cannot match it) gives the accessor's place for the receiver shape. The
  prototype guard is checked and the getter read from the accessor on every
  use. A read with a getter plan does not feed common subexpression
  elimination, because the getter must run each time.
- Everything the plan does not cover takes the previous path: larger or
  recursive targets, bound and builtin functions, proxies, the arguments
  object, array-likes, call without arguments, setters.

Bug fixed on the way: a sloppy function that used `this` was inlined without
converting a primitive receiver, so (5).method() saw a number instead of a
Number object, and null would not have become the global object. Plans of
sloppy functions that use `this` now require an object receiver. The bug was
also present on jit/integrated and is fixed there in 028f898.

Numbers (micro/reflective_getter.js, 500k operations, best of 4, one run,
ms; interp / before / after; the machine alternates between two speeds):
call 83/74/4, call with this 81/74/4, apply 87/82/4, apply with an array
literal 146/127/36, getter 68/58/3, double getter 67/56/5, own getter
63/53/3. A target without a plan is unchanged (call_scope 75/74/66).
Instruction counts: bench.js -0.1%, realworld.js -0.3%.
Tests: core 31/31, integration 150 passed with the same two snapshot
failures as before. micro/reflective_getter_correct.js also passes on Node
22. Windows msvc type-check passes (runtime unverified).

## Private elements and instanceof (2026-12-26)
Both ran the interpreter's allocating path through the effectful helper. JIT
side files only (vm/jit_bridge/object_op.rs is new).
- obj.#x, obj.#x = v, obj.#m and #x in obj: two cache entries per site, keyed
  by receiver shape and private name. The name is part of the key because each
  evaluation of a class makes a new one. A failed brand check, a map mode
  object and an object used as a prototype take the previous path.
- Inline plans accept this.#x reads and writes and arg.#x reads. The scope
  load of the name checks that it is the analyzed one. Private getters use the
  getter plan. Plans also accept ToNumeric, so methods with a postfix
  increment (return this.n++) can be inlined.
- instanceof: a helper that does not allocate. It covers functions that
  inherit the default Symbol.hasInstance, checks parent constructors on every
  use and walks the live prototype chain. Checks that depend only on the
  constructor's shape are cached per site. Proxies, bound functions and custom
  hasInstance take the previous path.
Not covered: private setters, and defining private fields in a constructor.

Numbers (micro/private_instanceof.js, 500k operations, best of 4, one run, ms;
interp / before / after; the machine alternates between two speeds):
private read 15/14/2, write 16/19/2, += 26/33/2, in 15/15/2, method call
29/28/3, getter 72/71/3, method reading this.#x 24/24/3, method with this.#x++
38/36/4, instanceof 60/60/8 (base class), 62/63/9 (two classes up), 54/60/8
(false), 63/59/7 (Array).
Instruction counts: bench.js +0.01%, realworld.js +0.02%.
Tests: core 31/31, integration 151 passed with the same two snapshot failures
as before. micro/private_instanceof_correct.js also passes on Node 22. Windows
msvc type-check passes (runtime unverified).

## Native RegExp matching (2026-12-26)
The matcher was about 70% of the instructions of a RegExp workload
(micro/regexp_native.js), so it now has native code. JIT side files only:
jit/x64/regexp.rs compiles the RegExp bytecode, and
vm/jit_bridge/regexp_native.rs decides when, runs it and falls back.
- One function per pattern and string width, after work of 40 (matches plus
  input length / 64). A compilation takes about 100k instructions. Code
  embeds no heap address. It is found again by content after a GC. 128
  patterns are kept, then all are dropped.
- The backtrack stack holds a payload and a code address per entry.
- An alternative that cannot start with the current code unit is skipped
  without an entry. A greedy loop whose characters cannot start what follows
  (\d+- or \d+$) pushes nothing.
- The search for the start position is native unless at most 3 code units can
  start a match, or a required literal narrows the search.
- Not compiled: case-insensitive back references, duplicate group names, u and
  v flags on two byte strings, sets with more than 16 wide ranges, very large
  patterns. The interpreter's matcher runs those.
- Steps are counted per block, never too few, and a stop request is checked
  every 64k. When either ends the match, the interpreter's matcher runs from
  the start and reports it. So the step budget and Terminated are unchanged.
  One difference: native code needs less backtrack stack, so some matches on
  very long strings now finish where they threw a RangeError.
- The backtrack stack reserves 4 MB of address space on first use and keeps
  the pages it touched.

Coverage: every match, through a hook in regexp/matcher.rs::run_matcher (one
if statement and a `mut`, the only upstream file changed; it does nothing
without --jit). split, matchAll, replace with a function or $ patterns, and
interpreted callers use it too.

Numbers (micro/regexp_native.js with 4 times the iterations, best of 9, ms;
interp / before / after / Node 22): test_date 27/29/14/5, exec_date
57/53/45/13, email 109/106/19/27, ip 41/36/12/3, match_words 47/34/21/10,
match_dates 21/16/9/5, replace_ws 85/41/23/13, tokenize 19/20/15/3, sticky
15/15/9/2, look 23/24/8/6. With the hook (micro/regexp_generic.js, best of 9):
split(/;\s*/) 8/6/5/3, split(/\s+/) 36/37/24/10, matchAll 30/32/21/6, replace
with a function 17/17/15/6, with $ patterns 24/27/17/4. Building the results is now most of what is left in exec_date.
Instruction counts: micro/regexp_native.js -50%, bench.js -0.2%, realworld.js
-2.6%. The hook build shows +0.5% and +0.8% against the build before it, but
that is in unrelated collection code that the compiler inlined differently;
the RegExp functions account for 0.02%.
Tests: core 31/31, integration 153 passed with the same two snapshot failures
as before. 48,000 random patterns, and 24,000 more with split, matchAll and
replace with a function, gave the same results as Node 22.
micro/regexp_native_correct.js compares cold and hot runs. Windows msvc
type-check passes (runtime unverified).

## Running bodies after a collection (2026-12-26)
Confirmed: the older allocating helpers resumed the running body after a
collection. A moving GC clears the code cache and the IC table, but the
running segment keeps its code, and nothing updates the addresses patched
into it any more. Two failures, both on default options with a 4MB heap:
- One collection is enough when the loop reads a global. The patched
  GlobalProperty pointer is dereferenced, not only compared, so the next
  read returns an object in the old semispace. Usually a segfault.
- Two collections in one segment give silent wrong reads, the case
  suspected before. The semispaces alternate and shapes are copied in
  register order, so swapping two locals puts the second shape at the
  address patched for the first. Builtin calls do not get this far: their
  IC entry is gone after the first collection, and the generic call exits.
  String Add of a large BigInt does.
Rule now: a helper that finishes its operation returns jit_done_status, 1
or 2 (2 = collected), and generated code leaves at the successor on 2. A
helper that returns 0 needs no check, because each such path ends in an exit
or in an effectful helper that compares the epoch of the whole segment.

Reading the epoch: `vm.jit.code_epoch == epoch` around an allocation is not
reliable. The collector writes the field through Context while the helper
holds `&mut VM`, so LLVM may fold the comparison to true. It did in
jit_try_iterator_next in the release build only. Use current_epoch, which
reads volatile. All comparisons in the bridge use it now, including those
in the plan, fusion, sort and forEach helpers.

Paths:
- Exit added: string literal, regexp, split/join/Object.keys, number,
  Map/Set call, Map/Set iterator pair, string Add and its chain form,
  ToString, element read and write with a string key (interning, transition
  fill).
- Exit added, not suspected before: method fetch on a primitive receiver
  (jit_get_named_property_mega allocates a validity guard; no test hits a
  collection exactly there), and fusion prepare for map/filter, which now
  misses to the generic call. With elements the callback address guard
  already caught the latter; an empty array went straight to the successor.
- Already safe: effectful and call helpers, inline plan helpers, fusion
  resume/refill, sort and Map/Set forEach, builtin operations, direct link.
- Cannot allocate: named read and store (cached and megamorphic with an
  object receiver), global, scope, module and constant access, comparisons,
  numeric helpers, typeof, dense and typed array elements, array iterator.
Tests: micro/gc_exit_correct.js has one loop per path, and
micro/gc_swapped_shapes_correct.js holds the wrong read. Run them with
--min-heap-size 4MB --max-heap-size 4MB, also on a release build because of
the folding above. Split into one file per path, every exit listed as added
fails on the previous build except the primitive method fetch and non-empty
map/filter.
Instruction counts: bench.js -0.29%, realworld.js +0.11%. A separate
non-allocating entry for Map/Set calls was tried to save the epoch reads and
cost +0.8% on realworld.js through worse inlining.
Tests: core 31/31, integration 154 passed, 0 failed (the two snapshot tests
that failed in earlier rounds pass in this environment). All *_correct.js
micros match the interpreter under --jit, --jit-gc-stress,
--jit-direct-gc-stress and a 4MB heap (builtin_op_correct.js needs 8MB, also
in the interpreter).
The fix also landed on jit/integrated (3f28931).
After the merge with f7358c5: call, apply, getter, private element,
instanceof and native RegExp code needs no new exit. jit_private_op and
jit_instance_of do not allocate, a plan helper that collects misses to a path
that exits, and native RegExp code runs below jit_regexp_call and holds no heap
address. At f7358c5 17 of the 24 per-path files crash with a 4MB heap, none
after the merge. Core 31/31, integration 158 passed, all 29 correctness micros
match. Instruction counts against f7358c5: bench.js unchanged, realworld.js
+0.51% (one run).

## Wrong results in loops and inline plans (2026-12-27)
Found while reviewing jit/integrated; all of them were older:
- The induction variable of a loop lives in R11, but the multiply and shift
  code (stencils included) and helper calls of comparisons changed R11. A loop
  such as for (...) c = c << a hung, and c = c * 3 stopped early. The body no
  longer uses the stencils, multiply and shift use R8, and loops with
  ===, == or ! do not keep the variable in a register.
  R11 is loaded at the loop head only, so loops with another way in (an inner
  loop head, a fused branch of an outer loop with the same head) are kept out
  or go through the head.
- An inlined function that wrote its arguments wrote the caller's registers.
  A later miss then ran the call again with the new values
  (function f(a, b) { a = a + 1; return a * b; }). Written arguments now live
  in spill slots.
- A plan could miss after a side effect, at a branch, global load, call or
  property read, and run the effect twice.
- A slot that a loop takes for a double could be written as a SMI (NaN).
- % and, in inline plans, * lost -0. % of operands with very different
  exponents stopped after one fprem step (1e300 % 3 was 4.4e288).
- Non-x86-64 targets did not compile (missing cfg attributes).
Known and not changed: Array.prototype.sort treats a comparator result of
undefined, or an object or string that converts to NaN, as greater instead of
equal (is_nan is tested before to_number; shared with upstream).
Tests: core 31/31, integration 157 passed with the same two snapshot failures
as before. micro/plan_and_loop_correct.js is new. About 2,000 random programs
match Node 22. Windows msvc and aarch64 type-checks pass (runtime unverified).
Best-of-5 wall time in two runs: bench.js 1563 -> 1611 and 1559 -> 1582 ms
(+1.5 to 3%), realworld.js 1414 -> 1390 and 1387 -> 1435 ms (noise).

## Failing tests (2026-12-27)
The "same failures as before" in the notes above were partly an artifact of
running `cargo test -p brimstone_core -p brimstone_tests`: that leaves out the
default features annex_b and alloc_error, so the two snapshot tests fail and
the allocation failure tests are not compiled. Run `cargo test` for the whole
workspace, as CI does. It passes now in debug and release builds.
- jit_set_named_property_alloc_exit_... had failed since the eight-way store
  IC (bc9aa77): the megamorphic helper handled the store that should promote
  the interpreter cache. The test now adds a property instead.
Tests: core 36/36, integration 160/160.

## Code cache for large programs (2026-12-28)
Ported from jit/integrated (ee48e22, 6b968e0, fe60a14, 6669578, 2f69ca0 and the
table part of 8c718d0), in JIT files only.
- 4096 bodies and 48 MiB of code instead of 256 bodies, with clock eviction and
  an index by code ID. BRIMSTONE_JIT_CACHE_LIMIT (1..16384) and
  BRIMSTONE_JIT_CACHE_BYTES override them.
- Admission and IC tables 1024 -> 8192 slots, string tables and warmup maps to
  4096. They are only allocated with the JIT on: otherwise they added 0.2ms to
  every VM.
- A matured plan evicts only its caller (plan_invalidated stops a running
  segment from resuming), so 1024 call sites and 512 recompiles are allowed.
Not ported: the re-admission price after an eviction (509b97f), which needs its
feedback words, and the higher threshold for large programs (18ef359, 1bb2ba6).
typescript.js transpile x6: 2280 -> 1711 ms (interpreter 1234), evictions
6811 -> 0. Instructions: typescript -12%, acorn -13%, prettier -10%, uglify
-8%, marked -3%. bench.js and realworld.js unchanged. Startup with the JIT on
is about 0.1-0.2ms longer.
Tests: core 38/38, integration 161/161 in debug and release. test262 with the
JIT on and a function threshold of 1 has the same failures as before.

## Calls between compiled functions (2026-12-28)
See APP_GAP.md section 7 for the design and results. No line outside the JIT
files changed. BRIMSTONE_JIT_CHAIN=0 turns it off; it is also off with
--jit-stats, read tiers, direct links and the persistent cache.
- jit_bridge/chain.rs owns a table with one entry per compiled function, and
  jit/x64/chain.rs emits the call, the frame push and the return.
- Removed bodies are kept until no native code runs (CodeCache::retired),
  because the segment only pins the body it started in.
- A call site that waits for an inline plan misses until the plan is ruled out;
  settle_chain_site then patches the site.
- record_inline_site analysed the callee again on every call at a site with
  changing targets (manyTargets 325ms, interpreter 29ms). It gives up after 16
  changes.
- Found while testing: the depth limit was per segment, so natives such as
  Function.prototype.call multiplied it and overflowed a 1000KB native stack.
  All segments share one limit now.
Tests: core 38/38, integration 163/163 in debug and release; chain_correct.js
and all other *_correct micros under GC stress, tiny caches, threshold 1 and a
2MB heap. test262 with the JIT on (thresholds 1 and 64) fails the same tests as
before.

## Smaller generated code (2026-12-28)
See APP_GAP.md section 8 for results and TRIALS.md for what did not work.
- SharedCode (jit.rs) holds one process-wide copy of the chained call, the chained
  return, the inline cache walk (get_named) and the code around effectful
  helpers. It runs in the 72-byte frame of its caller; before a helper call it
  moves its return address to [rsp+64], which direct links also use, so bodies
  with direct links keep their own helper calls.
- A GetNamedProperty site has a 40-byte descriptor in its cold code. The offset
  from the return address to it is asserted at compile time.
- known_reads embeds shapes from the interpreter's cache. It is off with the
  persistent cache. The collector discards the code with the pointers in it.
- fill_ic only patches a guard while its site has seen one shape.
- Compare, StrictCompare and GetNamedProperty misses use ColdBlock::NumericMiss.
  Statistics mode keeps the old guard exits, which the read tier tests rely on.
Tests: core 38/38, integration 164/164 in debug and release; exits_correct.js is
new. test262 with the JIT on (thresholds 1 and 64) fails the same tests as before.

## Compile cost (2026-12-28)
See APP_GAP.md section 9 for results.
- SharedCode also holds builtin calls, named stores, comparisons, truthiness,
  string concatenation and arithmetic. compile_shared_code names the helpers
  itself: it used to take the read helper of whichever body compiled first, so a
  VM with statistics could have passed its helper on to others in the process.
- known_writes embeds the stores the interpreter has cached, including shape
  transitions.
- plan_calls scales the calls before a plan is installed with the length of the
  caller, and evict_caller_for_plan takes along the other plans of the body. A
  fixed threshold of 32 made methodCall three times slower.
Tests: as before (38/38, 164/164, test262 unchanged at thresholds 1 and 64).
exits_correct.js also covers stores, arithmetic and builtin calls.

## Direct getter calls, call and apply (2026-12-28)
See APP_GAP.md section 10.
- known_getters gives the accessors in the cache of a read; its cold code loads the
  getter and uses the chained call with no arguments. The frames are the same as
  the interpreter's.
- Dispatch::new checks admission for functions that natives call. It is off with
  statistics and direct links, whose tests count entries.
- Function.prototype.call and apply are in the chain table too (CHAIN_CALL,
  CHAIN_APPLY). Traces lose their lines once warm, which the user accepted;
  BRIMSTONE_JIT_CHAIN_CALL=0 keeps them.
- analyze_inline read operand 0 of instructions without operands (PopScope at
  the end of a script) and panicked. test262 at threshold 1 found it once whole
  scripts could be compiled.
Tests: core 38/38, integration 167/167 in debug and release, test262 unchanged at
thresholds 1 and 64, micros in all modes, each with and without CHAIN_CALL.

## Code survives collections (2026-12-28)
See APP_GAP.md section 11. BRIMSTONE_JIT_KEEP_CODE=0 turns it off.
- Whoever emits a 64-bit immediate with a heap address must call mark_ref (or
  mark_value for constants) right behind it. An address without a mark is found by
  Code::is_movable, and the body is dropped at every collection, which is safe but
  slow. Pointers to Rust data are not found: pin such bodies (see `movable`).
- JitState::visit_roots moves the bodies, the chain table and the admission state.
  Everything else keyed by addresses is cleared, including inline plans. has_plan
  keeps a site whose code still has its plan from recording a new one.
- The epoch still changes, so running segments leave at their next helper.
- It is off with statistics, direct links, read tiers and BRIMSTONE_JIT_CHAIN=0.
- The chain table has two places per function, and Code::inlinable caches the
  analysis that publish_chain_target needs.
- fresh_regexp_is_ordinary: inlined regexp literals ignored overrides on
  RegExp.prototype, at default settings and since before this series.
Tests: core 38/38, integration 171/171 in debug and release; gc_keep_correct.js and
regex_override_correct.js are new; test262 unchanged at thresholds 1 and 64. With
KEEP_CODE=0 the test that counts compilations fails, as intended.

## Cheaper compilation (2026-12-29)
See APP_GAP.md section 12.
- jit/x64/assembler.rs replaces dynasm's VecAssembler. It keeps its buffers per
  thread, resolves backward references at once and supports only relative
  references of 1 and 4 bytes. A test compares it with dynasm's.
- Exits are emitted only if something refers to them (is_wanted), and after all
  other cold blocks. Labels taken for another purpose must be referred to before.
- Tables of the JIT state use zeroed_table: types there need a default value of
  all zero bytes (ZeroDefault).
- Do not make the first code chunk smaller: splitting the code cost esprima 2-3%.

## Chained calls after a collection (2026-12-29)
A miss in an inline plan falls through to a chained call before any helper compares
the code epoch. If the miss was due to a collection, the running body is out of date.
ChainState::stop_segments sets chain_limit to 0 for all running segments, so the stub
misses. chain_room keeps the real limit for segments started later inside them.
gc_plan_then_call_correct.js crashed at default settings before.
Tests: core 40/40, integration 172/172 in debug and release; all micros in all modes
at thresholds 2, 4, 8 and the default; test262 unchanged at thresholds 1 and 64.
