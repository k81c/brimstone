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

## Integrated branch survey 2026-12-22

Premise change (jit/integrated, from jit/perf cc8b3fed): VM/interpreter
changes are now allowed if upstream-trackable, i.e. general mechanisms
an upstream maintainer could plausibly accept (no bench-shape hacks, no
semantics change, GC-stress/test262-clean), not only JIT-side files.
Still excluded: multi-level/optimizing tier (no SSA tier, no trace JIT),
anything outside k81c. This reopens NOTES "Proposals only" 1-10 and
MATRIX boundary row; most of the ranking below is those proposals
re-scored against current numbers, plus VM-side items never surveyed
because they were out of bounds (JSON, Map hash, closure/scope layout,
GC policy, elements kind).

Current weakest points (2026-12-22 measures above): bench TOTAL
jit 402 vs interp 1898 (4.72x); weakest ratios objectAlloc 1.20x,
fib 2.15x, arraySum 2.48x, doubleMath 2.78x; largest jit absolutes
doubleMath 54, objectAlloc 46, compareLoop 38. Realworld TOTAL
jit 1924 vs interp 5009 (2.60x); sub-parity callbackPipeline 0.63x
(162ms) and templateLiteral 0.82x (239ms, heap/GC state), then
jsonTransform 1.16x (163), regexMatch 1.22x (89), numberFormat 1.28x
(136), treeTraversal 1.67x (213), classInstances 1.88x (65); largest
absolutes mapSetOps 288, templateLiteral 239, sortObjects 217,
treeTraversal 213. Reading: remaining cost is allocation/GC, call
boundary for non-inlinable callees, and VM builtin/representation
cost shared with the interpreter -- exactly what the old boundary
fenced off. Pure JIT-codegen headroom (intLoop 27, propRead 20,
callLoop 13) is comparatively small.

External survey refresh (what is new or newly relevant):
- Deegen (OOPSLA'26/arXiv:2411.11469) generates interpreter+baseline
  JIT from bytecode semantics; its transferable ideas are register
  pinning, tag register, call/generic IC with inline slab, type-check
  removal, hot-cold splitting, OSR entry -- framework adoption is not
  plausible for a Rust VM, idea adoption is. https://arxiv.org/html/2411.11469v1
- Copy-and-patch (Xu&Kjolstad; CPython 3.13+, R VMIL'25): compile
  speed is its win. Ours is already ~8.7us generation + 0.22us arena
  publication, so stencil extraction buys little here; rejected again
  as a direction, except supernode stencils already done.
- TPDE (arXiv:2505.22610): single-pass instruction selection +
  register allocation over an SSA IR, 8-24x faster compile than
  LLVM -O0 at par runtime. SSA input conflicts with the no-multi-level
  rule; borrow only the single-pass register-allocation discipline
  for item 6. https://arxiv.org/abs/2505.22610
- YJIT 3.4: lazy frame pushing for specialized callees, locals and
  arguments in registers, trivial-method inlining (done here),
  invalidation-based type propagation. Directly items 2/6/9.
  https://railsatscale.com/2025-01-10-yjit-3-4-even-faster-and-more-memory-efficient/
- Liftoff/Winch: single pass, virtual operand stack with
  register/stack/constant slot kinds, lazy spill, spill-all at merges
  and calls; baseline within 1.1-1.5x of optimizing tier at 15-20x
  compile speed. Model for item 6 (we are register-bytecode, so the
  analogue is a slot->register cache, not an operand stack).
  https://raw.githubusercontent.com/bytecodealliance/rfcs/main/accepted/wasmtime-baseline-compilation.md
- JSC LLInt/Baseline: interpreter and JIT share frame/calling
  convention, callers relinked to JIT entry, watchpoints for
  speculation invalidation, IC state scraped as profile. Items 2/10/13.
- V8 Sparkplug/Maglev: baseline keeps interpreter frame (cheap OSR),
  feedback vectors drive speculation, elements-kind lattice
  PACKED_SMI->PACKED_DOUBLE->PACKED_ELEMENTS one-way, young-gen bump
  allocation. Items 8/11/13. Multi-tier itself stays excluded.
- SpiderMonkey CacheIR/Warp: ICs as structured guard+load recipes,
  transpiled by the next tier; trial inlining for context-sensitive
  call sites. Without a next tier, the transferable part is recording
  IC recipes as data (item 13) and polymorphic/context plans (item 9).
  https://bernsteinbear.com/assets/img/cacheir.pdf
- CPython PEP 659 quickening/specializing adaptive interpreter:
  per-instruction specialization + inline data caches, ~25% avg.
  Item 13. https://peps.pythondiscord.com/pep-0659/
- V8 JSON.stringify rework (side-effect-free iterative fast path,
  shape fast-iterable flag, SWAR/SIMD escape scan, Dragonbox):
  >2x in V8; our serializer is the generic recursive spec walk.
  Item 5.

Ranked plan (impact/feasibility/risk H/M/L; effects are rough
estimates from absolute-ms share, to be gated by A/B measurement,
pros-only as before):

| # | Item | I/F/R | Expected effect | VM change |
|---|---|---|---|---|
| 1 | Inline bump allocation in generated code (ordinary object, dense array+elements, closure, scope, flat string): expose heap current/end to JIT, header+shape init inline, slow path = existing alloc/GC helper | H/M/M | objectAlloc 46->~25, classInstances/tree/callback/template/json all allocation-bound; bench TOTAL -5..10%, realworld -5..12% | Heap alloc-region accessors; no write barrier needed (non-generational semispace) -- reserve a barrier hook point for item 11 |
| 2 | Native call protocol: callee-saved pinning (VM/fp/budget/alloc-ptr/tag), native-entry pointer on closure/BytecodeFunction, generated frame push, JIT entry from builtin callbacks (call_from_rust) and exception/generator resume | H/M/H | callbackPipeline 162->~105-120 (parity+), mutual/fib/general polymorphic calls, Promise/getter/Proxy callbacks become JIT-able; bench small (callLoop already 13), realworld -4..8% | Frame/ABI contract shared interp<->JIT (LLInt/Sparkplug shape); biggest single design risk, do in slices: pinning, then frame push, then callback entry |
| 3 | GC-surviving identity: stable function/shape/string ids+generation, weak code/IC/plan tables keyed by id, stop invalidate_for_gc clearing everything | H/M/M | kills recompile/re-warm after every GC; allocation-heavy in-suite kernels (template/callback) and any GC-frequent workload; also unblocks items 1/2/10 correctness margins | Id fields + weak-ref/registry in GC; upstream-trackable as general identity mechanism |
| 4 | Closure+scope single allocation; lazy length/name (materialize on first access via shape transition or accessor-free slot fill); small-capture slots inline in closure | M/H/M | callbackPipeline 500k closure+scope pairs halved allocs; closureHandlers/classInstances; realworld -2..5%, bench closureLoop already 9 | ClosureObject/Scope layout; spec-visible only via identity/GC, name/length semantics must stay exact |
| 5 | JSON + number-format VM fast paths: side-effect-free iterative stringify, shape fast-iterable flag, SWAR escape scan, parse with interned-key shape reuse, Dragonbox/Ryu double->string + fast parse | M/H/L | jsonTransform 163->~90-110 (1.16x->~1.7x), numberFormat 136->~85-100; interp improves equally (ratio may not move, absolutes do) | intrinsics/json_*.rs, number_to_string; pure VM, most upstream-friendly item on the list |
| 6 | Register-cache generalization: multi-slot loop-carried cache (SMI/double/pointer) + block-local value cache with writeback at merges/helpers/exits, dense length+elements pointer hoist under shape guard | H/M/M | doubleMath 54->~38-44, arraySum 29->~20, compareLoop/intLoop -15..25%; bench TOTAL -8..15% | None required; far easier after item 2 pinning. Liftoff/Winch/YJIT-locals analogue; not SSA |
| 7 | Map/Set: faster seeded hash (keep DoS resistance; SipHash13 is the measured double-probe cost), single-probe get-or-insert entry API + fused helper for get+set pattern, inline probe loop in JIT for SMI/short-string keys | M/H/M | mapSetOps 288->~225-250 (largest realworld absolute); setAdd/mapGetSet micros | collections/hash_map,index_map,hasher; hash change must keep hash-flooding resistance and iteration-order semantics |
| 8 | Elements-kind lattice: unboxed SMI (i32) and double dense arrays, one-way transitions, GC visit skips double/SMI elements | H/L/H | arraySum/arrayPipeline/sort-numeric/double-array loops -20..40% on those kernels; memory halved for numeric arrays | DenseArrayProperties representation + every array path in interp/JIT/builtins; biggest representation change, schedule after 1/6 prove array headroom |
| 9 | Inline-plan expansion: CallArg plans with return-continuation transform (step-callback shape), 2-4-way polymorphic plans, callee backedge loops, mutual recursion via globals | M/M/M | callbackPipeline second half (after 2/4), polymorphic closureHandlers, mutual 0.92x->>1.2x | None (JIT-side); continuation transform is the hard part, previously measured CallArg-via-call_object as a loss |
| 10 | Watchpoint/epoch words: VM-pinned validity epochs for proto chain, globals, builtin identities; proto/external/global repatching v2 without the rejected prelude tax; constant-fold guarded builtin/global loads | M/M/M | protoRead/classInstances/treeTraversal, method identity checks in fusion/plans; removes per-site guard-cell loads | Shape/global validity epoch fields; JSC watchpoint shape, simplified to epoch compare |
| 11 | Generational GC: nursery semispace + promotion + write barriers (interp and JIT stores), or first a cheap experiment: heap sizing/growth/GC-trigger policy sweep | H/L/H | template/callback/json/tree GC pauses; whole-heap copying currently recopies all live old objects every collection | gc/heap.rs + barrier at every pointer store; do sizing sweep first (days), nursery only if sweep shows pause-bound |
| 12 | String representation: segmented builder for concat/template chains, sliced strings (substring sharing), flattening policy/depth cap, inline flat alloc via item 1 | M/M/M | templateLiteral 239->~170-200 standalone-shape, stringProcess/regex substrings | string_value.rs layout + all string paths; sliced strings pin parent memory -- needs length threshold policy |
| 13 | Feedback vector + quickening: per-function feedback slots (call target, shape, type) in CacheArray, adaptive specialized bytecodes in interpreter, JIT seeds plans/ICs from feedback | M/M/M | warmup/cold and never-JIT code (json glue, polymorphic sites), better plan formation; bench ~0 (already hot), realworld cold fraction | BytecodeFunction/cache layout + interpreter dispatch; PEP 659/CacheIR-as-data shape; also the upstream-visible profile story |
| 14 | Limited escape analysis / scalar replacement: allocation-site-local proof in JIT/plans (temp object/array, iterator result, match result) dissolved into slots | M/L/H | objectAlloc/tree/json temp shapes; iterator-result alloc per step | None if JIT-local; soundness surface is the risk (alias sets -- cf. SpiderMonkey scalar-replacement CVEs); keep whitelist-shaped |
| 15 | Builtin kernel specialization: numeric sort fast path (radix/TimSort hybrid, comparator-less), regex general-path DFA/cache + substring sharing | M/M/L | sortObjects 217 abs, regexMatch 89 (1.22x); interp-shared gains | intrinsics only; lowest risk, fill-in work between big items |

Sequencing recommendation:
- Phase A (quick, low-risk, mostly VM): 5, 4, 7-hash experiment,
  11-sizing sweep. Each independently measurable, upstream-shaped.
- Phase B (enablers): 3 identity/epochs, then 2-pinning slice,
  10 epoch words. These de-risk everything after.
- Phase C (big JIT wins): 1 inline allocation, 2 frame-push +
  callback entry, 6 register cache, 9 plan expansion.
- Phase D (representation): 8 elements kind, 12 strings,
  11 nursery if justified. One at a time, full test262 + GC stress.
- Phase E (profile/cold): 13 feedback/quickening, 14 escape
  whitelist, 15 kernels as fill-in.

Explicitly not now, with reasons refreshed: copy-and-patch stencil
extraction and Deegen/TPDE adoption (compile already ~9us; TPDE
needs SSA), background compilation (compile too small to hide),
persistent native cache beyond current opt-in container, pointer
compression (Value tagging already compact; heap <4GiB assumption is
a product decision), concurrent/parallel GC (single-thread VM;
pause problem is generational first), SIMD array kernels (semantics
surface vs item 8 which makes them possible later), tiering/SSA/
trace (standing exclusion).

Measurement gates per item: bench + realworld median-of-3 interleaved
A/B vs parent commit, targeted micro, tests 119/119 + 22/22, GC-stress
variant for anything touching allocation/identity, Windows msvc
type-check; VM-side items additionally need interp-only A/B (they must
not regress --jit-off) and test262 spot areas. Keep/revert pros-only.

## Round A1 integrated: JSON + number-format VM fast paths (2026-12-22, local unpushed)

Profile first: jsonTransform/numberFormat kernels do not call JSON at
all (manual concat; toFixed/toString/parseFloat), so JSON gains are
absolute, not ratio. Direct micros (interp, 2000x 50-record array,
3.6KB text): stringify 145ms, parse 193ms; escape scan 200k x 63-char
plain string 175ms; stringify number 93ms/200k. Generic serializer
paid per-property get + toJSON proto lookup, enumerable-names Vec,
key materialization, code-point-at-a-time escape; parser paid
unit-at-a-time string building plus per-key string alloc + re-intern
on materialization. Number formatting already ryu-js (no Dragonbox
needed); toFixed already ryu format_to_fixed.

Implemented (VM changes, upstream-shaped, all bail-to-generic):
- JSON.stringify side-effect-free iterative fast path
  (json_serializer.rs try_fast_stringify), no-replacer/no-gap only,
  after spec-order replacer/space processing. Explicit frame stack,
  no JS-heap allocation and no user code during the walk (raw heap
  pointers stay valid; builder is Rust-side). Ordinary objects +
  dense arrays only; shape named-property validation cached per
  shape for the call (no own toJSON, no enumerable accessors);
  prototype-chain toJSON and hole index-property checks cached per
  prototype with a conservative kind whitelist (ordinary/array/
  Object.prototype/closure). Bails to generic from scratch on
  toJSON/getters/proxies/exotics (Date, wrappers, Map, typed
  arrays, rawJSON), sparse/map-mode, BigInt, cycles, polluted
  holes, depth beyond generic limit -- so getter/toJSON order and
  counts, cycle/BigInt TypeErrors, and depth RangeError are exactly
  generic. Key order indices-then-insertion, omission/null rules,
  shared references handled in the walk.
- QuoteJSONString writer shared by fast and generic paths: SWAR
  8-byte escape scan for one-byte strings (false positives
  rechecked scalarly), ASCII run copy, two-byte narrowing runs,
  concat-rope segment walk with pending-surrogate state (split
  pairs combine, lone surrogates escape), no flattening.
- Number formatting: format_number_to_string scratch-buffer API;
  integral |x| <= 2^53 via direct digit loop (above that the
  shortest round-trip decimal is not the exact integer, ryu-js
  keeps those plus 1e21/1e-7 thresholds, -0 -> "0"). Serializer
  and number_to_string no longer allocate a String per number;
  JIT SMI toString uses the same digit loop.
- JSON.parse: SWAR plain-ASCII run copy in parse_json_string
  (one-byte; scalar run for two-byte) via new StringLexer
  remaining-slice/advance_by; per-parse interned-key cache in
  materialization (hash + verify against interned key, no clone;
  starts after 16 keys so tiny docs pay nothing, cap 64 entries).
  AST/reviver structure unchanged.

Numbers (median of 3 interleaved A/B vs parent binary, checksums
match): stringify rows interp 145->67 (2.16x), jit 146->63;
parse rows interp 193->143 (1.35x), jit 192->146; escape string
175->64 (2.73x); stringify number 93->51; parse objs50 126->82
(1.54x), parse strs500 123->108, parse small obj parity 134/134,
parse nums parity. numberFormat kernel interp 180->181, jit
127->124 (noise; kernel is concat/toFixed-bound, already IC'd).
realworld TOTAL interp 4857->4794, jit 1853->1790; bench TOTAL
interp 1966->1928, jit 417->406 (both noise-level; jsonTransform
itself unchanged as it never calls JSON). --jit-off is the interp
column above (VM change improves it, no regression).
Tests: 119/119 JIT integration + 22/22 core JIT unit; 135-check
JSON semantics micro (toJSON/replacer/cycles/BigInt/getter
once+order/proto pollution/holes/key order/number edges/parse
grammar+dup keys) interp/jit/GC-stress/4MB-heap all pass; new
tests/integration/built-ins/JSON/stringify_fast_path.js.
Remaining: parse still AST + second materialization walk
(string-heavy parse only 1.14x; direct no-reviver materialization
is the next step, needs offset-based lexer for GC safety);
stringify bail shapes redo generic work (late getter/toJSON);
map-mode/sparse objects not fast-pathed.

## Round A2 integrated: lazy closure length/name/prototype (2026-12-22, local unpushed)

Profile correction first: callbackPipeline is not 500k closure+scope
pairs. The captured `v` scope is allocated once per outer call (5000),
the arrow closure 500k times, and `step`'s parameters are not captured
so it gets no per-call function scope. closureHandlers is the true
lexical-scope+closure pair shape (`const factor` per iteration);
classInstances creates method closures once at class definition, so
per-instance cost is not closure/scope. Ordinary allocation/handle
machinery dominates (~75ns/alloc over a loop); the length/name init
stores themselves are trivial. Value is in shrinking the closure
(64B -> 48B non-constructor), avoiding the constructor prototype
object allocation, and avoiding handles.

Combined closure+scope single allocation was rejected as unsafe: an
interior scope pointer into the closure object breaks copying-GC
forwarding, and scope sharing/mutation, child-scope parent pointers,
and frame scope pointers all assume an independently movable scope.
Narrower wins implemented instead (VM changes, upstream-shaped):

- Lazy length/name/prototype: common closure shapes declare them at
  external locations 0/1/2 with inline capacity 0 and a new shape flag
  HAS_LAZY_PROPERTIES, inherited by set-prototype/prevent-extensions
  transitions. Closure creation stores nothing and allocates no
  prototype object. Materialization fills the external slots in one
  named-array allocation, then transitions to the equivalent non-lazy
  shape (MaterializeLazyProperties transition; prototype-object shapes
  clear in place + invalidate, map mode clones). Slots already
  non-undefined are kept, since eagerly-defined builtins/class
  constructors can land on the same flagged shape.
- ClosureObject gets its own VirtualObject vtable. Mutations
  (define/create/set/delete) materialize first, so
  delete/redefine/configurability/non-writable semantics are exactly
  ordinary. Pure length/name reads synthesize from the
  BytecodeFunction (filled-slot aware) without allocating;
  has/own-keys answer from shape definitions; prototype reads
  materialize for identity. Raw ObjectValue set/enter-map-mode
  materialize first (private elements, computed-name inference,
  direct set_property callers).
- Cache/JIT guards so unfilled slots are never read or cached:
  is_cacheable_named_property_receiver and
  has_exotic_named_property_access refuse lazy shapes; a new
  ClosureLazy get cache synthesizes length/name mirroring
  StringLength/ArrayLength (anonymous name uncached); mega get/set
  miss on lazy shapes; arg-prop guard patching skips lazy shapes;
  construct-cache prototype lookup misses on lazy shapes. Two further
  holes found by audit: set/define cache fill must not key on the
  pre-store lazy old_shape (the store materialized the receiver, so
  its current shape looks cacheable), and jit_set_named_property must
  miss on lazy receivers.
- Raw allocation fast paths: the four execute_new_* unify into one
  allocation with no handles (function constant, frame scope, and
  realm are rooted and re-read after allocating); push
  lexical/function scope likewise; dup-scope is one allocation plus
  memcpy with the current scope re-read from the frame.

Bug found by the checksum gate, pre-existing and exposed by the heap
layout shift: stringProcess returned 3879915 instead of 3880000 (one
charCodeAt term zero; the string was flat, length 5, all zero units).
jit_split_op borrowed a slice of the text across the substring
allocation; that allocation can GC and move the text, leaving the
slice pointing into the old semispace. Fixed by going through the
rooted text handle's substring, like the two-byte path already did.
Eager-materialize experiments masked it by shifting GC timing, which
is why instrumentation of the string creation path was needed.

Numbers (median of 5 interleaved A/B vs parent faed0fdc, alternating
order, all checksums match including stringProcess 3880000):
standalone callback interp 110->80, jit 128->96; allocOnly500k
95->75 / 101->73; allocCall500k 132->121 / 105->71; scopeClosure40k
15->12 / 13->10; lenName500k 85->42 / 94->48; ctorAlloc500k 82->38 /
113->41; forLetClosure500k 129->151 / 113->90 (interp regression,
unexplained, array-push shaped). realworld TOTAL interp 5061->4960,
jit 1893->1845; callbackPipeline in-suite 119->74 / 159->123;
closureHandlers 257->254 / 53->47; classInstances 123->126 / 65->65.
bench TOTAL interp 2049->2069, jit 406->409 (noise); closureLoop
71->71 / 9->9. --jit-off is the interp column (improves overall).
Tests: 119/119 JIT integration + 22/22 core JIT unit; new
tests/integration/language/function/lazy_length_name_prototype.js
(descriptors/order/delete/redefine/freeze/seal/preventExtensions/
constructor prototype/generator/async/class/static-private/computed
name/bound/proto-chain/map-mode/builtins/repeated prototype
assignment) passes interp/jit/--jit-gc-stress/4MB-heap via an assert
shim (the integration harness needs a test262 index that is not
installed here); gc_stress_test feature build passes the lazy test
and the callback checksum; Windows msvc type-check passes
(link/runtime unverified).
Remaining: anonymous-name reads are uncached; touching
length/name/prototype on every fresh closure pays materialization
(named-array allocation) instead of the old inline stores, so
closure-alloc-plus-prototype-read shapes can regress; private-element
closures materialize on first private set; combined closure+scope
allocation and small-capture inline slots remain open.

## Survey addendum 2026-12-22: quickjs-JIT + expo/ibex
quickjs-JIT (Longbridge, QuickJS-NG + Cranelift tiers): baseline+helper/reject
opcode policy (already have shape), feedback tables incl. call-signature/
conversion (sharpen item 13), prototype dependency tokens (item 10 finer
fallback), deopt/stack maps (N/A, guard-exit covers), background compile
(rejected), Cranelift SSA (rejected, multi-level exclusion), refcount GC
(rejected). NEW item 16: measured-profitability admission (funded trial,
native-vs-interp per function, demote/retry backoff) - JIT-side, Phase E
with item 13. Their tied scenarios (collections/JSON/Map/Set/closures)
confirm allocation/builtin ceiling.
expo/ibex (ibex3, Rust VM, JIT-less default, experimental JIT, AOT to C):
generational bump GC + inline alloc (items 11+1 confirmed), NaN-box/compressed
slots (rejected retrofit), C computed-goto dispatch kernel (possible item 13
extension, upstream-trackability doubtful), flat closures (item 4 adjacent),
AOT/static subset (rejected), host-seam pre-shaped records (NEW item 17,
only if embedding bulk data matters - flagged unscheduled), heap snapshot/
realm templates (NEW item 18, startup only - unscheduled), PGO release build
(NEW Phase A freebie, measure). No reordering of items 1-15.
Sources: crates.io/crates/quickjs-jit, docs.rs/quickjs-jit-runtime,
quickjs-ng.github.io internals, github.com/expo/ibex, ibex.expo.dev,
ibex llp/0000-ibex3.explainer.md.

## Round A3 integrated: Map/Set seeded hash + single-probe entry API (2026-12-22, local unpushed)

Profile first: the "HashDosResistantHasher" was `SipHasher13::new()` --
zero keys, so no hash-flooding resistance at all despite the name, while
costing a full SipHash compression per probe. String keys paid it twice
over: `FlatString::hash_code` is SipHash13 (DefaultHasher) fed one code
unit at a time, then the table SipHashes that u32 again; get+set probes
twice, JIT Set.add probed with `contains` then re-probed in the scoped
insert path for every new element, `getOrInsert` probed twice, and
insert-into-full-table grew+rehashed even when the key already existed
(maybe_grow before probe). Decomp (1.2M ops/row, jit): prekeyGetSet 154,
prekeyGet 69, prekeySetExist 69, numGetSet 148, setAddNum 128,
getOrInsert 257.

Implemented (VM changes, upstream-shaped):
- SeededHasher replaces SipHasher13 as HashDosResistantHasher (siphasher
  dep dropped): per-map secret 64-bit seed stored in the BsIndexMap /
  BsHashMap header (drawn from cx.rand at creation; deterministic during
  initial-heap setup so serialized snapshots stay reproducible and the
  seed travels with the map, entropy-seeded afterwards, so every user
  Map/Set gets an independent seed; unseeded FxHasher maps store zero and
  draw nothing). State = seed, each write xor+multiply, finish is a
  Stafford/splitmix xorshift-multiply-xorshift avalanche -- the dominant
  single-write keys (string/object/symbol u32 hash code, number raw u64,
  sparse index u32) hash in two multiplies. Security model documented in
  hasher.rs: not a PRF, but standard seeded flooding resistance (Go
  memhash shape) -- without the seed, bucket collisions cannot be
  precomputed and do not transfer between maps; strictly stronger than
  the previous unkeyed SipHash. Residual: initial-heap maps (module
  cache) keep deterministic seeds, and GlobalSymbolRegistry/interned
  strings remain on unseeded FxHasher (pre-existing, untouched).
- String hash_code: wyhash-style multiply-fold (mum) over code units
  packed 4-per-u64 in u16 lanes, length mixed in; one-byte and two-byte
  spellings hash identically, short strings are one 128-bit mul-fold.
  Deliberately unseeded (cached in heap, must agree across equal strings
  and the serialized heap); flooding resistance comes from the table
  seed re-mixing it. Avalanche quality + no cheap algebraic
  multicollisions, unlike polynomial/FNV.
- BsIndexMap::entry single-probe API (Occupied/Vacant, vacant links onto
  the probed chain tail directly, has_room/into_key for the grow case).
  Used by MapObject::insert/get_or_insert, SetObject::insert (existing
  key in a full table now overwrites in place instead of growing),
  Map.prototype.getOrInsert, and the JIT helper: Map set and Set add are
  single-probe entry ops, Set add inserts in the fast path when there is
  room instead of contains+scoped-insert. getOrInsertComputed still
  re-probes after the callback, as the spec requires. insert_without_
  growing is now implemented via entry. BsIndexSet::entry passthrough.
- Last-entry probe cache in the index-map header (entry index in the
  is_tombstone padding + full hash code): set-after-get (and repeated
  has/delete/set of the same key) rehashes with the cheap seeded mix,
  compares the hash, and validates the cached slot instead of loading
  the bucket and walking the chain. Self-validating (slot must still be
  occupied by an equal key), no pointer stored, so delete/clear/resize/
  GC/snapshot need no invalidation. First version validated by equality
  first and regressed alternating-key rows ~10% (doomed string eq with
  shape derefs per probe); hash-fingerprint-first fixed it.
- same_value_zero_non_allocating raw-bits fast path (identical bits are
  always SameValueZero-equal), speeding every chain eq compare.

Numbers (median of 5 interleaved A/B vs parent ad95febe, alternating
order, all checksums match): decomp jit prekeyGetSet 154->140,
freshGetSet 213->192, prekeyGet 69->56, prekeySetExist 69->55,
numGetSet 148->113, setAddNum 128->99, setAddStr 139->113,
freshUniqueInsert 381->376, prebuiltUniqueInsert 408->358,
getOrInsert 257->237, prekeyHas 68->49, construct parity; interp rows
-5..-19% (prekeyGetSet 316->272, setAddNum 188->168, getOrInsert
251->209), so --jit-off improves too. mapset_decomp jit mapGetSet
104->96, prekey 77->69, setAdd 64->50, full 299->268 (interp full
698->680); concat interp +20% is layout noise (jit flat 29), mapIter
jit 62->65. Adversarial-ish key micros (20k keys insert+lookup x20,
jit): seqInt 92->77, stridedInt (i*8192) 179->162, seqStr 437->405,
common-prefix 599->486, common-suffix 660->555, grid 759->697,
"Aa"-repeat flood classic 797->689 -- no distribution blowups; hasher
unit tests assert max chain <=8 / occupied >3000 for 4096 sequential,
strided, high-bit, and grid keys in 8192 buckets across seeds, and that
changing the seed rebuckets keys. realworld mapSetOps interp 692->669,
jit 285->263 (-7.7%; survey estimate was 288->225-250, not reached);
TOTAL interp 4895->4927, jit 1860->1869 (noise; numberFormat/template
in-suite heap effects dominate the delta). bench TOTAL interp
2013->1968, jit 403->403.
Tests: 119/119 JIT integration + 22/22 core JIT unit + 4/4 new hasher
unit tests; new tests/integration/built-ins/Map/
entry_api_and_seeded_hash.js (SameValueZero, order, full-table, cache
invalidation shapes, getOrInsertComputed, mutation/grow/clear during
iteration, adversarial keys) passes interp/jit/--jit-gc-stress/4MB-heap
via assert shim; mapcorrect micro (same areas + subclass/wrong
receiver/override) passes parent/new interp/jit, gc_stress_test feature
build, and 4MB heap; Windows msvc type-check passes (link/runtime
unverified).
Remaining: mapSetOps 263 -- entries destructuring pair + array-iterator
steps, fresh-key canonical-cache lookup, iterator result allocation;
inline probe loop in generated code (survey item 7 third leg) not done,
helper boundary remains; header grew 16B per index map (seed + cached
hash) and 8B per hash map.

## Round A4 integrated: heap sizing/GC policy sweep + PGO (2026-12-22, local unpushed)

Survey item 11 cheap experiment first. Finding: allocation-triggered GC
*always* grew the heap (doubling, 64MB default min -> 1GB max) whenever
heap_size < max, regardless of live set. Flag sweep (jit, median of 3
interleaved): realworld TOTAL default 1779 vs 64/64MB cap 1511 vs
128/128 1499 vs 32/32 2315 (closureHandlers 225 vs 45: GC frequency ->
JIT invalidation) vs 16/128 1552; templateLiteral 177 -> 100 and
callbackPipeline 108 -> 74 capped at 64MB; bench TOTAL 415 -> 396.
Peak RSS realworld 219MB default vs 76MB capped; empty-script startup
3.3ms at 16/64/128MB min (mmap untouched), so min size is not a startup
lever. Collection trigger is already "semispace full"; earlier triggers
only add copying + JIT invalidation, so trigger policy is unchanged.

Implemented (VM change, upstream-shaped): occupancy-based growth. The
collector records live bytes copied into the destination semispace;
the next allocation-triggered collection grows (x2, env-tunable factor)
only if live occupancy exceeded 25% of a semispace, otherwise it is a
same-size semispace swap. If an allocation still does not fit after a
collection (nearly-full live set or one huge allocation), it grows and
retries before OOM, preserving the old reach-the-max behavior for
genuinely large live sets. Threshold sweep 10/25/35/50/70/90/100%:
realworld/bench flat 25-100% (live set <10% of semispace there, heap
never grows), but a retaining-live-set micro (0.2M/0.6M/1.5M objects +
churn) degrades sharply >=50% (retain-phase copying) and at 10%
(final heap oversized, churn slow); 25% was best overall. Growth
factor 150% saved ~15% peak RSS on live-set micros at ~5% time, 125%
was clearly worse; kept 200% (power-of-two heap sizes preserved).
Trend-based early growth (live set +50% between collections) measured
no better and was removed. Shrink (halve when occupancy <=12%, floor
min heap) is implemented but opt-in only
(BRIMSTONE_GC_SHRINK_PCT, default 0): spike-then-churn churn time got
~10% worse and peak RSS is unchanged by construction; it only returns
memory after a transient spike, at a copying/page-fault cost.
Env tuning knobs (read once, clamped): BRIMSTONE_GC_GROW_PCT (25),
BRIMSTONE_GC_GROW_FACTOR_PCT (200), BRIMSTONE_GC_SHRINK_PCT (0).

Numbers (median of 5 interleaved A/B vs parent 73ea069d binary,
checksums match): realworld jit TOTAL 1800 -> 1537 (-15%),
templateLiteral 197 -> 105, callbackPipeline 126 -> 87; realworld
interp 4939 -> 4453 (-10%, --jit-off improves too); bench jit 406 ->
394, objectAlloc 47 -> 36; retaining-live micro total 2098 -> 1995
(retain 1.5M slower 666 -> 955, churn after retain 560 -> 181);
steady 600k-live churn 990 -> 943. Peak RSS realworld jit 219 ->
76MB, bench 75 -> 74MB; startup empty 3.18 -> 3.14ms jit. This is
the in-suite heap/GC effect behind template/callback sub-parity,
mostly removed without generational GC; item 11 nursery is not
justified by pause data yet (remaining GC cost is live-set copying
at high occupancy, where growth now triggers).

PGO (survey addendum freebie): jit-bench/pgo_build.sh does
profile-generate build, trains bench+realworld interp+jit x3 plus
empty-script startup, merges with llvm-profdata (must match rustc
LLVM major; here rustc LLVM 23.1.5 vs llvm-profdata-23), profile-use
rebuild. Profile data/target dirs stay under target/pgo, uncommitted.
A/B vs the non-PGO binary of the same tree (median of 5 interleaved
jit, 3 interp, checksums match): realworld jit 1531 -> 1269 (-17%),
templateLiteral 106 -> 89, callbackPipeline 79 -> 57; bench jit
392 -> 384; realworld interp 4413 -> 3374 (-24%); bench interp
1954 -> 1568 (-20%); untrained retaining-live micro 2235 -> 1777,
steady churn 970 -> 787 (generalizes, not just training shapes);
startup empty jit 3.25 -> 3.15ms; binary 11.3 -> 12.2MB. Caveat:
trained on the same bench/realworld suites used for the headline
numbers, so interp/jit suite gains are an upper bound; the untrained
micros suggest most of it is real (dispatch/branch layout). PGO is a
release-packaging choice, not a code change: no profile data in repo.

Tests: 119/119 JIT integration + 22/22 core JIT unit + 2/2 new heap
policy unit tests; gc_correct micro (retain 800k, 2M array, 5MB
string, drop + churn) interp/jit/shrink-opt-in/PGO/--jit-gc-stress
all ok, 4MB heap OOMs cleanly as before; mapset_fusion/template
correct micros under --jit-gc-stress ok.

## Round B1 integrated: GC-surviving identity (2026-12-22, local unpushed)

Survey item 3. Before: every moving GC cleared code cache,
admission/warmup, ICs, inline/fusion sites and weak string tables
(invalidate_for_gc from VM root visiting), so allocation-heavy
work paid 64-call function / 32-backedge OSR re-warmup plus
recompile plus 8-call plan re-recording after every collection.
Measured cost (parent 25f84ddc, stats): gc_churn at 8MB heap =
60 collections, 122 compilations, 1.18M suppressed entries;
gc_many (120 distinct hot functions + churn, 4MB) = 2419
compilations over 20 collections.

Design (weak-table repair, no steady-state cost, no id fields):
identity stays address-keyed, but every key/embedded address is
rewritten through the forwarding pointer in the same collection
that moved it, and entries whose target died are dropped, so no
stale address survives an epoch and address reuse cannot
false-hit. VM changes, upstream-shaped: GarbageCollector gains
resolve_weak_address (the existing resolve_weak, exposed) and
calls Context::fix_jit_weak_tables from the weak-processing
phase (after move_all_live_items, before semispace swap and the
GC-stress old-heap overwrite); BytecodeFunction exports
BYTECODE_DATA_OFFSET so a bytecode base recovers its item start.
JitState::repair_for_gc then repairs: code cache (rekey bodies,
return sites/cooldowns, last-entry cache; rebuild negative
filters; drop link hints/opportunities), admission/hot/
function_hot, IC table (decoded by location bits: named
shape/proto/new-shape/guard addresses, builtin/typeof/iterator
value bits, global property address, primitive shape+bits+guard;
unknown encodings cleared), strkey/plan-builtin/short-string/
string-unit/SMI-string tables, inline/fusion sites (caller
rekey, callee identity, plan repair). Planless bodies survive:
their only heap addresses are recorded patch-site guard
immediates, repaired in place through the arena RW alias (zeroed
when the shape/property died). Plan-bearing bodies embed heap
addresses at unrecorded immediate sites, so they are evicted
(Code::has_plans) and recompile on next entry from the repaired
plan with admission READY -- no re-warmup, no re-recording.
InlinePlan/FusionPlan repair is exhaustive over InlineInstr
(function, name bits, Const locations; fusion method identity;
stub recompiled from the repaired callback plan); a plan that
cannot be repaired is dropped with maturity kept (stale_plan)
and re-analyzed at next recording. Code/admission epochs still
bump, so in-flight segments never resume on pre-GC assumptions
and dispatch verdict caches revalidate. Plan maturation now
evicts only the caller body (CodeCache::evict) instead of
clearing the whole cache. BRIMSTONE_JIT_GC_SURVIVE=0 restores
clear-everything for A/B. Repair is a no-op when --jit is off.
New stats: gc_repairs/gc_bodies_survived/gc_bodies_evicted/
gc_plans_repaired.

Numbers (median of 5-7 interleaved vs parent binary, non-PGO
both, checksums match): gc_plans 4MB jit 143 -> 110ms (-23%),
8MB 126 -> 116; gc_many 4MB 204 -> 178 (-13%), compilations
2419 -> 122; gc_churn 4MB 349 -> 342, 8MB flat, compilations
122 -> 3; closureHandlers flat 54 -> 53; bench TOTAL jit flat
394 vs 394 (interp 1902); realworld TOTAL jit 1554 -> 1487
(-4.3%, treeTraversal 240 -> 194, closureHandlers 46 -> 45,
templateLiteral 106 -> 105, callbackPipeline 79 -> 77; interp
4367); interp-only realworld TOTAL flat 4344 -> 4343 and
gc_churn interp flat, so --jit-off pays nothing. New micros:
micro/gc_churn.js, gc_many.js, gc_plans.js,
gc_survive_correct.js (all IC kinds, proto/global mutation,
dead-function address reuse).

Tests: 120/120 JIT integration (119 + new
gc_surviving_identity_keeps_plans_admission_and_bodies; 12
old-semantics assertions updated from cache_invalidations/
re-warmup to repair/survival) + 22/22 core JIT unit; all 22
*_correct micros ok under --jit, --jit-gc-stress and 4MB heap;
bench/realworld checksums ok under --jit-gc-stress,
--jit-direct-gc-stress and 4MB heap; Windows msvc type-check
passes (link/runtime unverified).

## Round B2 integrated slice 1: callee-saved register pinning (2026-12-22, local unpushed)

Survey item 2, first slice. Before: RCX=frame, EDX=budget, VM and
helper-result spilled to [rsp+32]/[rsp+56]; every helper call saved
frame+budget to stack, loaded VM from stack, and restored both from
stack (5 memory ops), and IC walks loaded the VM pointer first.

Design: helper-tier bodies pin frame in RBX, VM in R12, result in
R13, and budget across helper calls in R14D -- callee-saved under
both Win64 and SysV, so win64 helpers preserve them and the caller
(SysV on Linux, Win64 on Windows) sees them restored. RCX/EDX stay
the working frame/budget registers, so slot addressing and budget
arithmetic are unchanged. Frame stays 72 bytes: push RBX/R12/R13/
R14 (saved at +64/+56/+48/+40) plus sub rsp,40 (shadow space +
scratch at +32, now the direct-link packed-exit slot); RSP stays
16-byte aligned at helper calls. Leaf bodies are untouched (no
frame, no callee-saved use) and still cannot accept direct links.
A direct-link tail jump reuses the frame and pinned VM/result,
updating only RCX/RBX and EDX. Helper sites become register moves
(mov r14d,edx / mov rcx,r12 / ... / mov rcx,rbx / mov edx,r14d);
IC-table loads go through [r12+table_off] directly. Inline plans
keep their stack saves (RCX may be an inner recursive frame) but
take VM/result from R12/R13; fusion drivers likewise. The read
helper stencil (build.rs, codegen B and C) shrinks 60->49 bytes
with the pinned sequence; persistent-cache key gains ABI version 2
so pre-pinning bodies never load. Windows unwind: publish takes a
Prologue enum (Leaf/Alloc/Pinned); Pinned emits UNWIND_INFO v1,
11-byte prologue, UWOP_ALLOC_SMALL(40) + UWOP_PUSH_NONVOL for
R14/R13/R12/RBX in descending offset order. New unit test pins
sentinels in RBX/R12-R14 across a helper call and (Windows)
virtual-unwinds the frame checking restored registers.

Numbers (median of 5 interleaved vs parent 828ed0e3 binary,
non-PGO, checksums match): bench TOTAL jit 390 -> 392 (+0.5%,
1ms-resolution noise; fib 14->13, callLoop/methodCall/closureLoop
flat 13/10/9), realworld TOTAL 1472 -> 1462 (-0.7%;
closureHandlers 45->43, regexMatch 81->78, stringProcess 118->114,
jsonTransform 166->161, callbackPipeline 75->76). With
BRIMSTONE_JIT_DIRECT_LINK=auto: bench 395 -> 390 (-1.3%),
realworld 1497 -> 1492 (-0.3%, callbackPipeline 101->95, mutual
micro ~420 -> ~410). Pinning alone is roughly neutral on
already-inlined kernels and mildly positive where helpers are
frequent; its value is as the enabler for the frame-push slice.

Tests: 120/120 JIT integration + 23/23 core JIT unit (22 + new
pinned-frame test); all *_correct micros ok under --jit-gc-stress;
bench/realworld checksums ok under --jit-gc-stress and
--jit-direct-gc-stress; codegen a/b/c smoke ok; persistent cache
store+load ok; Windows msvc type-check passes incl. tests
(link/runtime unverified).

### B2 slice 2: function native-entry cache (2026-12-22)

BytecodeFunction gains a packed u64 native_entry: low 48 bits the
compiled body's function-entry target, high 16 bits (code epoch+1)
at install (biased so a zeroed function never looks installed in
epoch 0). It is not a GC pointer: every eviction/GC-repair path
bumps the code epoch (B1 weak-table repair, invalidate_for_gc,
cache-victim insert, evict_caller_for_plan), so stale entries
self-invalidate by generation mismatch and are cleared when next
observed; try_jit revalidates through the code cache before
executing, so the entry is an admission hint, never a bare jump
target, and generation wrap/arena reuse cannot admit wrongly.
Installed on function-entry segments in try_jit (ordinary functions
only; generator/async excluded so they can never be admitted at
PC 0) and on successful direct-link resolution. OSR segments
deliberately do not install: function-entry admission (warmup
counting, cached-only policy) runs first and the entry caches its
outcome (installing from OSR broke two admission-policy tests).
Consumed in Dispatch::on_call_with_link when not hot-linked: a
generation-fresh entry admits immediately, replacing the last-callee
and admission-table checks for any number of alternating callees. A
cooldown verdict in try_jit clears the entry, so suppression
returns to the admission mirror/last-callee countdown instead of
re-entering try_jit per call (without this, short recursive callees
regressed: tree 194->224, mutual 81->115).

Placement deviation from the slice brief (closure field): the entry
lives on the shared BytecodeFunction template, as the survey item
allowed (closure/BytecodeFunction). Growing ClosureObject 48->56
bytes regressed arrayMap in-suite 13->17-19ms consistently even
with consumption or install disabled in controlled experiments
(closure-size/heap-layout cost), and callbackPipeline +2ms even
interp-only; the template placement keeps closures at 48 bytes and
one entry serves every closure instance (fresh closures hit
immediately). Proof the path runs: --jit-stats on an 8-way
alternating resident-callee micro shows installs 1, hits 419936;
bench stats installs/hits are nonzero with linked_calls 0.

Numbers (median of 7 interleaved, non-PGO, checksums match):
vs slice-1 pinned binary bench TOTAL 392 -> 393 (+0.3%, noise;
callLoop 14->13, arrayMap 13->14), realworld TOTAL 1472 -> 1451
(-1.4%; callbackPipeline 77->75, treeTraversal 193->188,
numberFormat 116->110). Combined B2 vs parent 828ed0e3: bench
392 -> 393 (+0.3%), realworld 1478 -> 1450 (-1.9%;
callbackPipeline 75->73, fib/callLoop/methodCall/closureLoop flat
within 1ms, mutual micro flat ~81). Direct-link auto vs pinned:
bench +0.5%, realworld -1.8%, callbackPipeline flat 97.

Tests: 120/120 JIT integration + 23/23 core JIT unit; new
jit-bench/micro/native_entry_correct.js (8 alternating callees, 64
closure instances, GC churn/reinstall, cooldown recovery,
constructor/generator/async/method/bound) ok on parent and current
binaries, under --jit-gc-stress, direct-link auto + gc-stress, and
4MB heap; all *_correct micros ok under --jit-gc-stress;
bench/realworld checksums match under --jit-gc-stress and
--jit-direct-gc-stress; Windows msvc type-check passes incl. tests
(link/runtime unverified).

### B3: watchpoint/epoch words + repatching v2 (2026-12-22)

Survey item 10. Design: exact-granularity epoch words instead of
per-realm counters, so unrelated mutations never over-invalidate.
Shape gains a u32 validity_epoch in former padding (size
unchanged), bumped in invalidate_own_guard -- i.e. for every
registered descendant shape in the existing invalidation DFS, on
prototype define/delete/setPrototypeOf/preventExtensions/
map-mode conversion/materialize and map-mode named mutation.
GlobalProperty gains a u32 epoch in former padding, bumped on
delete, lexical shadowing, and data<->accessor conversion only;
a plain value store (incl. generic globalThis stores) does not
bump, since cached loads re-read the value slot. Builtin
override is covered by the intrinsic prototype shape's epoch
(method on prototype) plus fresh value load + identity check
(global builtin). Non-prototype shape transitions still change
shape identity, which the receiver-shape compare already covers.
Epoch capture is only sound where the boxed guard was requested
(chain registered); seeded entries with an invalid guard get no
epoch and miss through the IC guard check as before.

Repatching v2: each GetNamedProperty site reserves a 102-byte
prelude region (initial own-inline form + NOP padding after its
done jump, so mono own reads execute exactly the old sequence)
and the bridge rewrites the whole region on IC fill to the
own-inline / own-external / proto-inline / proto-external /
primitive-number / primitive-bool form for the filled entry.
Proto/primitive forms compare the guard shape's epoch word
against the captured epoch instead of walking the 8-way IC and
chasing the boxed guard cell; primitive forms constant-fold the
method bits under the intrinsic prototype epoch (builtin
identity cheapening), and string/symbol/bigint proto reads use
the intrinsic prototype as guard shape. LoadGlobal preludes
rewrite to property-pointer + epoch compare, replacing the
valid/accessor byte tests. Polymorphic sites flip miss jumps
to the IC walk as before (prelude still hits for the last
filled shape). Length/store-transition entries keep the IC
walk. GC repair (B1): address immediates in the region are
repaired through forwarding pointers; epoch immediates need no
repair because the word travels with the shape/property; if any
immediate's target died the region becomes an unconditional
jump to its miss path and the next fill re-specializes.
Persistent cache serializes epoch sites; ABI version 3.
Hand-encoded templates are unit-tested (a mov r8,rax direction
bug was caught by measurement: every read helper-missed).

Numbers (median of 7 interleaved vs parent 8dbc63aa binary,
non-PGO, checksums match): protoread5m 58.6 -> 49.9ms (-15%),
external5m 55.2 -> 48.3 (-13%), global5m 42.0 -> 39.4 (-6%),
propread5m flat 66.2, poly8 48.5 -> 45.7; bench TOTAL jit
400 -> 386 (-3.5%; protoRead 20 -> 16, arrayMap 17 -> 14,
stringIndex 17 -> 15, stringOps/methodCall -1, polyRead flat
20, propRead 21 -> 20); realworld TOTAL jit 1493 -> 1479
(-0.9%; stringProcess 115 -> 112, classInstances 55 -> 52,
jsonTransform 173 -> 164, treeTraversal +3/templateLiteral +3
noise); interp realworld TOTAL flat (4367 -> 4387, noise), so
--jit-off pays only the epoch bump inside the existing
invalidation DFS. String method-fetch micro -10%.

Tests: 121/121 JIT integration (120 + new
epoch_read_preludes_mutation_and_override, non-stats and
GC-stress variants) + 24/24 core JIT unit (23 + template
encoding test); micro/epoch_correct.js ok interp/jit/
gc-stress/direct-gc-stress/4MB heap; all 24 *_correct micros
ok under --jit-gc-stress; bench/realworld checksums ok under
gc-stress and direct-gc-stress; persistent cache store+load
ok; Windows msvc type-check passes incl. tests
(link/runtime unverified).

## Round C1 integrated: inline bump allocation (2026-12-22, local unpushed)

Survey item 1. Design: the VM gains alloc_current/alloc_limit/
alloc_epoch fields (plus cached header defaults and the singleton
string shape), reached through the pinned R12 VM register. The
allocation region is a 64KiB slice of the current semispace carved
by Heap::reserve_alloc_region: the heap top advances past the whole
region at carve time, so ordinary Rust allocation can never overlap
it and no sync is needed at helper calls. ContextCell::gc_epoch is
bumped by every collection; generated code compares it against
alloc_epoch before every bump, so a region left pointing into the
old semispace (or a replaced heap after resize) is never used. The
unused tail is released back to the heap on segment exit when the
heap top is still exactly the region limit; otherwise it is bounded
dead space until the next collection. Region re-carve happens in
the alloc slow helper, on segment entry after a collection, and in
the string-concat helper when nearly full. Sizes are the exact
object sizes (8-byte aligned, no size classes beyond the layouts
themselves); partially initialized objects are never observable
because the header/shape is written first and initialization
completes before the next safepoint. No write barrier is needed in
the non-generational semispace; the barrier hook point for survey
item 11 is documented at each publication store (stores into the
fresh young object itself stay barrier-free under a nursery).

Per-site state is an alloc cache table (512 entries, keyed by code
id+pc like the IC table, repaired through forwarding pointers on
GC, cleared when a target dies): shape, guard BytecodeFunction
(same function = same realm/constants, so the cached layout is
exact), kind-specific extra pointer, packed kind+size meta. The
slow helper jit_alloc_bytecode executes the bytecode exactly like
the effectful helper, then fills the entry from the
interpreter-created object after validating the layout generated
code will reproduce, and re-carves the region. Kill switch
BRIMSTONE_JIT_INLINE_ALLOC=0; disabled in gc_stress_test builds so
every allocation still collects there; region size tunable via
BRIMSTONE_JIT_ALLOC_REGION_KB. Persistent-cache ABI version 4.

Slices (each committed, pros-only):
- NewObject (<=16 inline props): header + undefined inline slots.
  objectAlloc 33->9ms, objLit micro 135->35.
- Closures (NewClosure/async/generator): lazy layout, function
  constant from entry extra, scope from frame. closureAlloc
  80->21, scopeClosure 85->17 (with scope slice).
- Dense array literal (capacity <=32): array object + dense
  properties block bumped contiguously (array object is 32B, the
  writable byte sits in header padding; dense header 24B; elements
  uninitialized as in DenseArrayProperties::new, GC visits only
  length). arrLit 231->54, arrLit8 141->50.
- PushLexicalScope/PushFunctionScope (slot count from the
  scope-names constant at compile time, <=32) and DupScope
  (slot-count validated against entry meta, wholesale copy).
- Flat string: short (<=32) one-byte flat+flat and flat+SMI concat
  in the numeric cold block, SMI digits generated into a stack
  buffer, rep-movsb copy; chain adds keep the rope helper.
  strConcat 128->34. (First version missed always: no alloc site
  had carved a region in concat-only loops; fixed by segment-entry
  and concat-helper re-carve.)

Numbers (median of 5 interleaved A/B vs parent 9caa503c binary,
non-PGO, checksums match): bench TOTAL jit 386->360 (-6.7%;
objectAlloc 33->9, arrayMap 14->12, closureLoop flat 9); realworld
TOTAL jit 1501->1377 (-8.3%; closureHandlers 46->31,
destructuringSpread 83->58, sortObjects 184->152, stringProcess
122->103, jsonTransform 167->149, templateLiteral 106->100,
callbackPipeline flat 79, classInstances 53->56 noise, treeTraversal
flat). Alloc micro TOTAL 1306->495 (-62%; classAlloc flat, construct
is not inline). Interp bench/realworld flat within noise
(--jit-off pays only the gc_epoch increment per collection).
Direct-link auto: bench TOTAL 370, realworld 1345 (single runs).

Tests: 121/121 JIT integration + 24/24 core JIT unit, plus new
inline_bump_allocation_shapes_and_gc (stats-off, GC-stress, 4MB
heap variants; 122nd integration test) and
micro/inline_alloc_correct.js. All 25 *_correct micros ok under
--jit-gc-stress, --jit-direct-gc-stress and 4MB heap;
bench/realworld checksums ok under gc-stress; BRIMSTONE_JIT_GC_
SURVIVE=0 + 4MB heap ok; Windows msvc type-check passes incl.
tests (link/runtime unverified).

Remaining: construct (`new C()`) allocation is not inline
(classAlloc/classInstances unchanged; needs constructor-identity +
prototype-shape guarding); callbackPipeline flat (arrow creation
is not in a JIT-compiled allocation loop there); alloc sites inside
inline plans/fusion still take helpers; two-byte/long concat and
template chains keep helpers; region tail can strand up to 64KiB
when Rust allocation interleaves; canonical short-string cache is
bypassed by inline concat (identity unobservable, but repeated
identical concats re-allocate instead of hitting the cache).

## Round C2 integrated: native call protocol slice 2 (2026-12-22)

Generated-code frame push (chain calls) + builtin callback entry.
Survey item 2 remainder; persistent-cache ABI version 5; kill
switch BRIMSTONE_JIT_CHAIN=0 (disabled in stats mode, read tier,
direct-link mode, and gc_stress_test builds).

Design:
- Call table: 512 direct-mapped entries keyed (caller code id, pc)
  like the IC/alloc tables. Entry holds callee function identity,
  native function-entry target, receiver bits, code epoch,
  bytecode base, packed meta (callee code id, num_registers,
  num_parameters, strict flag), and an Rc pinning the callee body
  (a chained body has no segment owner). Overwrite/clear while a
  segment is active moves the Rc to a graveyard dropped when the
  outermost segment exits, so eviction/arena reuse cannot free
  executing or return-target code. GC repair/invalidate and
  plan-maturity eviction clear the table; the epoch guard covers
  every other eviction.
- Fill: jit_call_bytecode, after the helper pushes a JS frame for
  Call/CallWithReceiver (argc <= 8, ordinary closure function, not
  generator/async/class-constructor/runtime, regs/params <= 4096),
  pins the resident callee body if its function-entry site is not
  in short-exit cooldown. A fresh entry for a different callee
  function at the same site tombstones the entry until the next
  epoch bump: chaining one polymorphic callee made the caller
  segment complete enough bytecodes to avoid short-exit cooldown,
  so it re-entered natively every iteration only to exit at the
  next polymorphic miss (polyCall 47 -> 323ms; tombstone restores
  46ms).
- Generated chain sequence (after fusion/inline-plan/builtin-IC
  attempts, before the helper call): key/epoch/closure-kind/
  function-identity guards, receiver coercion (Call uses the
  filled receiver; sloppy CallWithReceiver passes objects through,
  replaces nullish with the realm global, and misses on other
  primitives so boxing stays in the helper), chain-depth cap 512,
  stack-overflow check against the VM stack_limit (miss throws the
  RangeError in the helper, no partial frame). On hit it writes
  the full frame inline -- saved fp, return PC, destination
  address, scope, constant table, caches, closure, argc, receiver,
  arguments unrolled, missing parameters and locals undefined --
  updates vm.fp/sp/published_pc, saves caller code id + chain slot
  on the native stack (16B/level with the hardware return address,
  preserving helper-call alignment), and calls the callee entry
  label. Budget is shared across the chain; the successor charges
  its own instruction on return. The frame is fully materialized
  and chained into the VM frame list, so GC rooting, exception
  unwinding, arguments/rest, and stack traces are exact. Lazy
  frame materialization was not implemented: the materialized
  push is already helper-free, and a shadow frame would need GC
  rooting plus materialize-on-exception/scope-capture paths.
  Tail-call frame reuse was not implemented either; chain
  call+return is already boundary-free and reuse would complicate
  scope/trace preservation.
- Chained Ret: writes the return value to the destination slot,
  pops the frame (vm.fp/sp/published_pc and helper-result code id
  restored), jumps to the hardware return address. Segment exits
  from a chained callee (guard/budget/throw/completed) abandon
  chain_depth*16 native stack bytes in the shared exit stub; the
  direct-GC budget cold block now exits through that stub too
  (it previously popped the epilogue directly and segfaulted
  under --jit-direct-gc-stress with an open chain). Guard/
  unsupported exits clear the chain entry and record the exit on
  the callee function-entry site so repeated short exits cool it
  down and fill refuses it while cooling.
- Short Linkable bodies (call/return within eight instructions)
  are function entries generally now: chain entry removes the
  segment-entry cost that justified rejecting plain short
  wrappers. Ordinary dispatch admission still thresholds them and
  short-exit cooldown plus native-entry clearing protect the
  segment path. Function-entry bodies are never leaf bodies (the
  chained return needs the pinned registers).
- Builtin callback entry: Dispatch::new nominates the entered
  frame as a function entry when the published PC is the function
  start, the body is at least 40 bytecode bytes, and it is not
  generator/async/runtime. Admission is decided in Dispatch::new
  (native-entry fast path, else the admission slot), so counting/
  rejected/cooling callbacks never reach try_jit. The candidate
  shares the helper-depth gate with on_call/on_return: nominating
  nested callbacks (per-element Array callbacks, getters invoked
  from JIT helpers) measured slower, while depth-zero callbacks
  (Promise reactions, top-level builtin callbacks) are where
  function entry pays. on_return also skips return-site lookup
  for Rust-caller frames. Array methods remain fusion-first;
  sort comparator remains the stub.

Numbers (interleaved A/B vs parent 7e870228 binary, non-PGO,
checksums match on bench/realworld/micros): callbackPipeline
micro 74 -> 16ms, callWork 38 -> 17, methodWork 34 -> 14, mutual
78 -> 63, fib flat 13, polyCall 47 -> 46 (tombstone), promiseThen
heavy 62 -> 60; forEachCb 87 -> 91 and getter 70 -> 76 regress
(short Linkable admission / callback-entry bookkeeping on
per-element paths; not isolated further). Bench TOTAL jit
355 -> 351-355 flat (callLoop/methodCall already plan-inlined,
fib 14 -> 13). Realworld TOTAL jit 1344-1365 -> 1166-1193
(-13%): callbackPipeline 76 -> 23, treeTraversal 189 -> 77,
classInstances 52 -> 40, rest within noise.

Tests: 124/124 JIT integration (122 + chain_call and
promise_then_handler tests; two direct_link tests updated for
short-Linkable admission and program callback entry, exact link
counts relaxed where admission-slot collisions make them vary) +
24/24 core JIT unit. micro/chain_correct.js (chain basics,
mutual, arguments/rest, strict/sloppy/boxed this, method this,
exception+finally through chained frames, stack-overflow
RangeError, polymorphic site, closure identity change,
generator/class/bound/proxy callee misses, -0/NaN return,
getter, Promise then) ok under --jit, --jit-gc-stress,
--jit-direct-gc-stress, and 4MB heap; all 26 *_correct micros ok
in all four modes. Windows msvc type-check passes incl. tests
(link/runtime unverified; generated chain bytes follow the same
win64 contract, hardware return addresses are not described by
unwind info, as with existing generated code).

Remaining: lazy frame materialization, tail-call frame reuse,
construct chaining, multi-entry polymorphic chain slots (today
tombstoned), nested (helper-depth) callback entry, exception/
generator resume entry, getter/forEach micro regression.

## Round C3 integrated: register cache generalization (2026-12-22, local unpushed)

Survey item 6 implemented. One loop per body (innermost qualifying
backedge, body 2..=64 instructions, no entry/OSR/outside jump into
the interior) keeps loop-carried slots in registers behind an entry
guard at the head that backedges and internal continue edges skip
(head budget charge moved onto the fused relational / plain jump /
branch charge stub): SMI payloads and read-only pointers in
RSI/RDI/RBP/R15/R11, doubles in XMM3/XMM4 (further double
candidates stay slot-based behind the same guard), and a dense
length+elements hoist (both sites on one read-only object slot;
guard checks array kind, dense props kind, length <= i32::MAX;
element site bounds/hole-checks and exits the segment on miss).
Frame slots stay authoritative: cached writes write through, so
exits, helpers, GC rooting, and the interpreter always see exact
values; cold helper resumes inside the body reload and revalidate
every cache register from its slot (helper JS mutation, mapped
arguments, array grow/shrink/hole/map-mode change, GC movement),
exiting at the successor on failure. Delayed double
canonicalization escapes are unchanged (hoist sites are not
escapes: no helper/JS, no slot observation); numeric miss resume
stays excluded inside the loop. Body whitelist is the
helper-free-hot-path routes (Mov/Immediate/Literal/bitwise/IncDec/
AddSub/Mul/Relational/Compare/StrictCompare/LogNot/Branch/Jump/
CheckEmpty/Div/Rem/LoadConstant/dense length+element); calls,
stores, and generic property access disqualify. Emission inside
the body is manual (Codegen::A) so stencils cannot clobber R11.
The pinned prologue now also saves RBP/RSI/RDI/R15 (104-byte
frame, unwind info and persistent-cache ABI version 6 updated;
BRIMSTONE_JIT_REGCACHE=0 kill switch, in the cache key).
Classification: SMI candidates need SMI-only writes and no
double-operand numeric write; double candidates need every
numeric write to take the double path in emission (simulated
double/number/const facts, incl. the new number_known temp fact
and fact-preserving LoadConstant/LoadFromScope); ambiguous
accumulators prefer SMI only with integer-domain evidence
(bitwise/rem/strict-compare/length/element operand, IncDec),
else double. Block-local facts: dense length register, element
bits in R8 for the immediate consumer, Rem payload in R9D, and
literal bits for strict/loose literal compares. Guard failure
exits the segment at the head (previous SMI-contract/double-loop
precedent): an accumulator crossing SMI->double, a double-entry
accumulator with integer evidence, or a non-dense array therefore
degrades to interpreter execution of that loop, correct but slow;
this is the main known risk.

Numbers (interleaved A/B vs parent 581c6f28 binary, non-PGO,
5 rounds, checksums match): bench TOTAL jit best 356 -> 276,
median 359 -> 278 (-22%); arraySum 31 -> 11, doubleMath 53 -> 30,
intLoop 27 -> 21, compareLoop 37 -> 21, bitwise 25 -> 15,
nestedLoop 13 -> 8; fib 12-13 -> 14 and propRead 20 -> 21
(+1ms, wider prologue), rest flat. Realworld TOTAL noisy:
best 1164 -> 1175 / median 1582 -> 1413 in the same session
(earlier 3-round run best 1178 -> 1155); treeTraversal,
numberFormat, callbackPipeline improve, mapSetOps +3% best,
rest within noise. Prologue-only change measured bench TOTAL
flat (352) before the cache landed.

Tests: 124/124 JIT integration + 24/24 core JIT unit.
micro/regcache_correct.js (multi-slot SMI, SMI->double crossing,
induction near i32 max, guard-fail bounds, string accumulator,
double/-0/NaN, dense holes/double elements/getter, valueOf
length mutation and growth during cold resume, arguments
aliasing, pointer strict-compare, compareLoop shape, bitwise,
nested, continue/break, GC churn) ok interp/jit/GC-stress/
direct-GC-stress/4MB heap/kill-switch; all 27 *_correct micros
ok under --jit, --jit-gc-stress, --jit-direct-gc-stress.
Windows msvc type-check passes incl. tests (link/runtime
unverified).

Remaining: length-only/element-only hoist, block-local cache
beyond the current facts, call/store loops, guard-fail
degradation for type-crossing accumulators (recompile without
the cache on repeated guard exits), second cache loop per body,
fib/propRead prologue cost.

## Round C4 integrated: inline plan expansion (2026-12-22, local unpushed)

Survey item 9, all five shapes. Non-PGO interleaved A/B vs
parent 67f24caf, checksums match everywhere.

Design:
- Polymorphic plans: a call site records up to four callee
  functions, each with its own plan; emission tries them in
  frequency order behind identity guards (patch-site keys
  carry the entry index, so this/arg-prop guards patch per
  plan). Site matures at eight recordings of one entry;
  later entries join after four helper misses via caller
  eviction; a fifth distinct callee marks the site
  megamorphic. Previously one plan + chain tombstone meant
  every non-first callee paid a segment exit per call
  (poly4 micro 1513ms vs interp ~296).
- Scope-store fusion callbacks: array fusion drivers now
  accept accumulator callbacks (forEach/map/filter/...);
  driver state is native-stack/Rust state and the result
  array is unreachable, so a scope store cannot alias it.
  Analysis keeps every miss-capable op before the first
  store or proven miss-free after it (new proven
  number/SMI/boolean/TDZ facts: acc += x; return x + 1
  fuses). Sort comparators stay scope-store-free (no exact
  resume point). The same miss-after-side-effect rule now
  covers conditional jumps, arg-prop reads, TDZ checks,
  global loads, and builtin calls in ordinary plans too
  (previously only arithmetic was checked; a pointer
  truthiness miss after a scope store would have
  re-executed the store).
- CallArg return-continuation plans: step(v, cb) { cb(v+1); }
  inlines step with the callback body attached as a sub-plan
  analyzed from the actual argument closure at recording
  time (identity-guarded at runtime; sub-plan misses before
  its first side effect; outer continuation is miss-free
  after the call, so the outer Ret need not return the
  callback result). No frame push for either call.
- Callee-internal loops: backward jumps in pure plans
  (40-instruction cap), per-backedge budget charge with
  safepoint refill like RecursiveCall; a guard/refill miss
  re-executes the pure call generically. Flat at ordinary
  sites (chain call + C3 register cache already covers
  them; plan loops are spill-based) but large inside fusion
  callbacks, where no chain entry exists.
- Mutual recursion plans: when the plain plan is missing or
  partial, callee and caller are analyzed as a pair; a call
  to the partner global name (or a scope-loaded callee)
  becomes a target-1 RecursiveCall entering the partner
  body behind the same marker/identity/depth/budget
  protocol. Both directions must analyze pure with a
  partner call; wrong pairings only miss.
- Written arguments are shadowed in spill slots
  (initialized from argv, undefined for missing arguments):
  plan writes no longer mutate caller argv slots (a loop
  plan decrementing its parameter corrupted the argument a
  GC-stress refill miss re-executed with; found by the new
  correctness micro) or fusion driver arg slots. Missing-
  argument writes are read back correctly now too.

Numbers (interleaved medians of 5): poly4var 1513 -> 44,
poly4arr 1540 -> 37, mono flat 26; forEachAcc 494 -> 25,
mapAcc 566 -> 37; callback micro 56 -> 33, realworld
callbackPipeline 23 -> 11; mutual 77 -> 60; loopCallee
58 -> 56 flat, mapLoop (fusion callback loop) 993 -> 368.
Bench TOTAL jit median 281 -> 284 (flat, noise; best
278 -> 277), realworld TOTAL median 1158 -> 1139.

Tests: 125/125 JIT integration (124 + inline_plan_expansion)
+ 24/24 core JIT unit. micro/plan_expansion_correct.js
(poly4/5, arg/this-prop poly, scope-store fusion + throw
identity, CallArg return/TypeError/throw, loop callees,
arg-write shadow, mutual global/scope/reassignment/deep
RangeError, proven-arithmetic type change) and all 28
*_correct micros ok under --jit, --jit-gc-stress, and
--jit-direct-gc-stress. Windows msvc type-check passes
incl. tests (link/runtime unverified).

Remaining: loop plans with side effects (needs committed
refill), CallArg with helper/builtin/arg-prop sub-plans or
multiple callback calls, mutual plans with arg-props,
megamorphic (>4) plan sets, register-cached plan loops.

## Round D1 integrated: elements-kind lattice (2026-12-22, local unpushed)

Survey item 8. Dense arrays carry an elements kind in the former
padding word at +12 of DenseArrayProperties (header size unchanged):
Smi (0) -> Double (1) -> Elements (2), one-way only. Empty arrays
adopt the first stored value's kind; fusion map/filter results and
slice/splice results adopt the source kind; split/regex-match/
object-own-op results adopt Elements. GC visit_pointers skips
Smi/Double slots entirely.

Encoding decision (measured, deviates from the survey sketch):
slots are eight bytes in every kind and keep the Value encoding
(tagged SMI payload in the low 32 bits; double = negated f64 bits;
hole = empty in all kinds). The kind is a guarantee about element
types, not a different slot format. Two alternatives were built
and measured interleaved vs parent 06d20a8f first:
- Raw payload slots (sign-extended i32 / raw f64 bits, sentinel
  holes): every generated-code load needed kind dispatch + decode.
  Numeric kernels regressed 10-39% (smiMap 1.22x, dblMap 1.39x,
  dblLiteral 1.33x, smiStore 1.10x); bench TOTAL 1.03x, realworld
  1.01-1.04x. Rejected.
- Value-encoded slots with strict double kind (SMI stores convert
  to double encoding): loads back to parent speed, but store-side
  kind dispatch still taxed dblMap 1.43x, dblStore 1.18x.
Final form relaxes Double to "all numbers, SMI slots allowed", so
a SMI store fits every kind and generated-code stores validate
value-first (SMI: tag check only; double: classification + kind;
other: kind == Elements), bumping the kind field inline before the
store instead of taking an effectful miss. A transition is only
that field write: it never allocates and never rewrites slots, and
nothing runs between the bump and the store, so no helper call is
needed on any store path (push, append, existing-element store,
fusion map/filter result store). Result arrays created by
array_create adopt their kind with a direct field write
(set_fresh_kind); only species results (slice/splice) pay the
has_non_hole scan (adopt_fresh_kind). An earlier form scanned and
refilled holes on every fusion/split result, which taxed arrayMap
1.46x and stringProcess 1.23x; removing it brought both to ~1.00x. Memory is NOT halved for SMI arrays (no 4-byte
packing; that would make transitions reallocating and every store
path, including fusion result store, would need GC-rooted realloc
handling). ValueCollectionKey hashing now canonicalizes numbers so
an integral double element equals the SMI Map/Set key (incl. -0).

Store tax that remains (baseline JIT store was one mov; final
interleaved best-of-3 vs parent 06d20a8f, checksums equal):
smiStore 1.05x, dblStore 1.10x, smiMap 1.03x, dblMap 1.04x,
smiLiteral 1.17x, dblLiteral 1.24x; loads flat (arraySum 1.00x,
smiSum 1.02x, forOf ~1.01-1.04x), smiPushPop 0.98x. Bench TOTAL
jit 276 -> 276 (1.000x), arrayMap 12 -> 13; realworld TOTAL
1126 -> 1156 (1.027x) in that window but 1153 -> 1148 (0.996x)
on a best-of-5 rerun (stringProcess is bimodal/noisy: parent
105-124ms across runs; best-of-5 parent 105, new 107);
arrayPipeline 39 -> 40, sortObjects 146 -> 149-150. Interp bench
TOTAL 1962 -> 1932 (0.985x, no regression). Explicit GC over a
live 1M-element SMI array (gc.run() x100): 106 -> 50ms (0.47x)
from the visit skip.

Kernel fast paths the kind guarantee enables (VM builtins, interp
+ JIT, fast-dense + length-snapshot guarded; frozen/sealed/species
fall back to generic): default sort/toSorted for numeric kinds
(precompute number strings once, stable sort by bytes, holes to
tail / undefined tail), reverse/toReversed raw slot copy,
indexOf/includes/lastIndexOf raw scan (NaN/-0/hole rules per
SameValueZero vs strict; string/object search stays generic),
join for numeric kinds with flat one-byte separator, fill and
copyWithin raw. Micro vs parent: smiSortDefault 1659 -> 126
(0.076x), dblSortDefault 2854 -> 210, smiReverse 475 -> 17,
smiIndexOf 636 -> 40, dblIncludes 392 -> 47, smiFill 1265 -> 8,
smiCopyWithin 960 -> 5; sort-with-comparator kernels also gain
via their reverse() setup (0.54x). Join flat under JIT (the JIT
join op was already fast); the builtin path helps interp.

Tests: 126/126 JIT integration (125 + elements_kind_lattice) +
24/24 core JIT unit. An extra strict-mode edge script (non-writable
and accessor elements vs fill/reverse/sort/copyWithin, sealed
holes, non-writable length, proto-filled search/join/reverse,
-0/+0 sort stability, subclass toSorted/toReversed, search-value
types, separator/fromIndex mutation, species with preinstalled
elements, frozen reads) matches Node exactly under interp, --jit,
and --jit-gc-stress. Caution learned: dynasm local labels are
forward-only; a backward `jmp >label` silently fails assembly and
the function falls back to interp with correct results -- always
sanity-check bench TOTAL after emission-layout changes. micro/elements_kind_correct.js (transitions,
extremes, -0/NaN/Infinity, holes in every kind, length grow/
shrink, sort/iterator/spread/varargs/fusion, Map/Set numeric keys,
frozen/sealed/defineProperty, species, proto hole fill, kernel
fast paths incl. frozen sort throw) ok under interp, --jit,
--jit-gc-stress, --jit-direct-gc-stress; all *_correct micros ok
under --jit and --jit-gc-stress. Windows msvc type-check passes
incl. tests (link/runtime unverified).

Remaining: 4-byte packed SMI slots (needs reallocating
transitions), kind-specialized fusion driver loops / proven-number
result fact to remove the store classification, flat() raw copy,
comparator sort gather/writeback already dense-aware via
get_unchecked/set_unchecked.

## Round D2 integrated: string representation (2026-12-22, local unpushed)

Segmented builder, sliced strings, flatten policy, and concat
accessor. Resumed from a partial tree after a restart; audited,
completed (native sliced paths + flatten-on-access policy below),
and measured non-PGO interleaved vs parent 8193eec7 worktree
binary, checksums equal everywhere.

Design:
- Segmented builder: `concat_all` builds one flat string in a
  single allocation, copying each segment's pieces in place
  (rope/sliced segments read in place, never flattened; result
  allocated first, segment handles re-derived after, copy loop
  allocates nothing on the GC heap). Lone/empty segment returns
  as-is. Callers collecting segments in spec order with a
  running-length check so the max-length RangeError timing is
  unchanged: Array.prototype.join (generic), String.prototype
  .concat, String.raw, replace/replaceAll parts. JIT join /
  literal-replace / regexp-replace fill the result in place via
  `FlatString::build_one_byte/build_two_byte` (no temporary Vec);
  JIT join accepts any representation for separator/elements and
  formats numbers once. JSON stringify walks pieces, combining
  surrogate pairs split across pieces via the pending high
  surrogate. Repeat fills by prefix doubling; trim computes the
  surviving range and substrings; one-byte case conversion is
  in place.
- Sliced strings: new `Sliced` kind (parent flat + offset +
  width + cached hash). Substring policy: share storage when
  len >= 16 and len >= parent/4 (bounded pinning), else copy
  flat; nested slices reference the ultimate parent. Applied by
  substring/slice/trim/split pieces/regexp captures and replace
  parts. Flattening leaves forwarding (offset = u32::MAX),
  mirroring concat. GC visits shape+parent; hash is over the
  slice range with the same algorithm, so representation never
  affects hashing. Property-key/Map/Set paths still flatten +
  intern as before.
- Concat accessor: `StringPieces` (inline stack, Vec only for
  deep ropes), `string_code_unit_at`, piecewise equals/compare/
  substring_equals. charCodeAt/codePointAt (incl. surrogate pair
  split across segments), startsWith/endsWith/includes,
  strict/SameValueZero equality, and `<` compare read ropes and
  slices in place without flattening or GC-heap allocation.
- Flatten policy (the measured compromise): results/accesses
  up to 1024 code units materialize -- `concat_all` past 1024
  stays a left-leaning rope (length-only/further-concat uses
  win; later flatten copies once), and a small concat rope
  flattens on first code_unit_at/code_point_at so repeated
  access and the JIT native charCodeAt/index paths hit flat
  storage through forwarding (without this,
  flattened_concat_reuses_string_fast_paths regressed to
  permanent native misses). Sliced strings never flatten on
  access: generated charCodeAt and string-index code read the
  parent at offset (forwarded slices read the materialized
  parent), and the bridge helpers qualify sliced receivers for
  the IC / unit cache. A flat template accumulator past the
  existing 32 bound was measured (limit 48/128) to regress
  templateLiteral in-suite; chain adds keep the rope helper.

Numbers (interleaved medians of 5, new/parent; best in parens):
bench TOTAL jit 289 -> 284 (0.983x; best 281 -> 278), bench
interp TOTAL 1957 -> 1947 (0.995x). Realworld TOTAL jit
1147 -> 1145 (0.998x), interp 4424 -> 4337 (0.980x).
stringProcess jit 107 -> 102 (0.953x), interp 434 -> 417
(0.961x); closureHandlers interp 224 -> 196 (0.875x), jit
31 -> 30; templateLiteral jit 95 -> 97 in-suite (1.021x) but
flat isolated (94-97 both, in-suite heap/GC effect), interp
175 -> 172. stringOps/stringIndex interp flat after inlining
the flat code_unit_at fast path (an accessor-only form was
1.18x/1.10x). arrayMap jit 13 -> 15 in-suite, flat isolated
(13 both). No interp regression in TOTAL.

Tests: 127/127 JIT integration (126 +
string_representation_segmented_sliced_concat_accessor) +
24/24 core JIT unit. micro/string_repr_correct.js (sliced/
nested/two-byte/astral/lone-surrogate, rope equals/compare/
startsWith/endsWith/includes, aliasing, join/concat/replace/
String.raw incl. getter mutation and separator-conversion
order, split/trim/repeat/case, template chains, Map/Set/
property keys, big >1024 join/concat, hot sliced scan incl.
forwarded, GC churn) matches Node and is ok under interp,
--jit, --jit-gc-stress, --jit-direct-gc-stress; all 30
*_correct micros ok under --jit, --jit-gc-stress, and
--jit-direct-gc-stress. An extra adversarial script (join/
concat/raw coercion order, $-patterns + named captures, JSON
lone surrogates across pieces, pad/repeat/trim, sigma case,
normalize, String object, split/matchAll, numeric sliced keys)
matches Node exactly under interp, --jit, and --jit-gc-stress.
Windows msvc type-check passes incl. tests (link/runtime
unverified).

Remaining: sliced/concat-aware property-key and Map/Set lookup
without flatten+intern (hash is already representation-free),
generated-code rope charCodeAt for large ropes (accessor in
helper instead), substring of a rope without flattening first
(piecewise slice), interned-string table keyed by pieces.

## Round E1 integrated: feedback vector + measured-profitability admission (2026-12-22, local unpushed)

Survey items 13+16. Design:

- Feedback vector: one packed u64 in BytecodeFunction (after
  native_entry; persistent-cache ABI version 6 -> 7): saturating
  warmup calls, last argc + argc-varying, argument representation
  classes for the first four args (unknown/SMI/number/other --
  widening past SMI/number is the conversion signal), receiver
  shape fingerprint + varying/seen, sampled branch taken/not-taken,
  compile count + log2 calls at last compile. Hint-only; no
  generated code reads it. Recording is sampled: on_call records
  1-in-16 calls with amount 16 (per-call RMW measured +25% on
  callLoop/methodCall/closureLoop), builtin-boundary entries
  record exactly until 4096 calls then 1-in-16, forward jumps
  sample branch feedback 1-in-64. Admission slots seed from the
  feedback count, so warmup survives slot collisions and
  builtin-only entries.
- Work-weighted admission: function threshold denominated in
  estimated executed bytecodes (1024 work budget, body bytes/5
  per call, clamp 16..64 calls; stable signature halves the
  budget, varying argc/non-numeric args/varying receiver doubles
  it, mixed sampled branches x1.5). OSR the same with loop-body
  size, clamp 16..32 backedges. Larger budgets (8192/512) were
  measured better on cold workloads but starved entry in
  GC-epoch-reset and short-loop cases (41 integration failures);
  the shipped caps keep parent-like entry latency and let the
  compile-credit bucket do the cold deferral. Compile credit:
  48 initial, -1 per compilation attempt, +1 per 1M native
  bytecodes (cap 96, floor 0); a drained bucket doubles the
  threshold after the cap. Recompiles after eviction re-earn
  funding past calls-at-compile (doubling per compile); a
  resident body that survived GC skips re-earn. Fixed-threshold
  env override semantics preserved (0 disables).
- Profitability trial: per entry site, periodic sampled windows
  (64 admitted segments, first after 128 entries, interval x8
  per clear win to 1M). Only the native segment run is timed
  (_rdtsc) plus a fixed 1200-tick segment overhead charge,
  divided by completed bytecodes, priced against a calibrated
  interpreter model (safepoint-sampled ticks/instruction, EMA,
  clamp 8..40, default 32; the clamp is load-bearing because
  helper/native time inflates samples to 60-121). Demote on
  work/entry < 2, native > model x1.25, or a short site without
  a clear win (native x10 >= model x9); clear win lifts short
  suppression for a profitable stretch; middle zone re-trials.
  Demotion cooldown 4096 entries quadrupling to 262144, expiry
  is a fresh trial probe. Short-exit streaks enter the same
  machinery after the first 512 cooldown. Entry-to-entry A/B
  windows were tried first and rejected: coupled sites
  misattribute work (megamorphic caller/leaves regressed 2.14x).
  Linked entries neither count toward trials nor are demoted;
  chain fill refuses cooling sites. Legacy adaptive backoff
  disables trials. Debug builds never demote/lift (timing not
  representative; unit tests still exercise decisions).
  BRIMSTONE_JIT_TRIAL_DEBUG=1 prints trial decisions.
  trial_windows/demotions/lifts in JitBackoffStats (resident
  bodies only; evicted bodies lose counters).
- Getter/short-callback nomination: hot short bodies (feedback
  calls >= 4096) earn a trial even nested; demoted callbacks
  suppress through eight direct-mapped countdowns instead of
  the admission table per element. Return-continuation short
  cooldown doubles per re-trigger (512 -> 4096 cap).
- Plan formation: inline/fusion plans mature on first recording
  when callee feedback shows >= 64 calls and body <= 160 bytes
  (once the callee body is resident the chain fill succeeds and
  the site would never record again -- the caller/callee
  admission race), at 3 recordings for hot stable callees,
  else 8. Dispatch last-callee verdict cache widened 2 -> 8
  entries (polymorphic rotating callees).

Numbers (non-PGO, interleaved vs parent 7ed406c3, medians;
machine noisy/shared, treat small deltas as flat): bench TOTAL
jit 283 -> 283 (RUNS=5), interp ~1930 -> ~1960; realworld TOTAL
jit 1188/1204 -> 1160/1158, interp 4392/4490 -> 4420/4383.
Targeted: megamorphic string leaves jit 766 -> 352 (0.46x),
megamorphic leaves 628 -> 569 (0.91x), getter/setter
981 -> 1002 (1.02x), short-callback mix 1782 -> 1849 (1.04x),
builtin-loop/getter 763 -> 787 (1.03x); cold 2000-function
workloads: 20 calls each jit 52 -> 61, 100 calls 96 -> 99,
15-iteration loops x3 37 -> 36 (interp 48/75/37 -> 49/76/35);
tiny startup ~3.2ms both modes both binaries. Earlier
large-budget variants measured cold100 208 -> 118 and
coldloop 117 -> 52 but failed entry-latency tests; the shipped
credit deferral keeps only part of that win. Checksums matched
in every A/B.

Tests: 128/128 JIT integration (127 +
jit_feedback_vector_profitability_admission; one assertion
relaxed from exact warmup entries to >= 1 under work-weighted
admission) + 24/24 core JIT unit + feedback packing unit.
micro/feedback_profitability_correct.js ok under interp,
--jit, --jit --jit-gc-stress, --jit --jit-direct-gc-stress;
all 31 *_correct micros ok under the three JIT modes. Windows
msvc type-check passes incl. tests (link/runtime unverified).

Remaining: interp cost model still biased by helper time
(clamp/margins compensate); sampled feedback aliasing on
rotating callees; feedback word grows every BytecodeFunction
by 8 bytes; trial stats lost on eviction; cold compile
deferral is weaker than the rejected large-budget form.

## Round E2 integrated: remaining survey items (2026-12-22, local unpushed)

Survey items 11, 14, 15 plus the round-C1 construct remainder.
Parent-binary A/B was not available this round (parent worktree
binary could not be built); numbers are same-binary toggles
(BRIMSTONE_JIT_CHAIN=0), before/after on targeted micros, and
the E1 recorded totals. Machine noisy/shared; small deltas flat.

(a) Construct inline allocation -- implemented (eda3dfe8).
Chain construct reuses the chain-call table/frame-push machinery
at Construct sites for base constructors whose new.target is the
closure itself: generated code guards closure shape, prototype
value at its cached location, alloc-region epoch/space, then
bump-allocates the receiver inline from the cached receiver
shape and pushes the constructor frame. Non-object returns
yield the receiver in the chained Ret and, via a return-address
bit-0 tag, in the VM return path for segment exits. Derived,
bound, proxy and builtin constructors keep the helper path;
polymorphic sites tombstone like chain calls. The first version
measured slower than chain-off (two-field construct ~246ms/1M
vs 185 chain-off) despite ~98% chain hits; sampling showed the
time in fill_ic. Root cause was a pre-existing fill_ic way
selection bug: it picked the first way owned by a different
site, so two sites sharing an IC group -- exactly the two
transition stores of a two-field constructor -- evicted each
other on every fill and missed to the helper forever. Fixed to
prefer same key+shape, then a free way, then the last way.
After: two-field construct 246 -> 35ms/1M (chain-off 185),
empty/one-field 25/30, classAlloc/fnAlloc 36/37 (interp
~190), realworld classInstances 58 chain-off -> 40-41,
treeTraversal 197 chain-off -> 69-70 (chain calls generally).
micro/construct_chain_correct.js ok under interp, --jit,
--jit-gc-stress, --jit-direct-gc-stress.

(b) Builtin kernels -- implemented (24dbd3fa, 1b9e00c0).
Numeric default sort: sorted_numeric_slots allocated a String
per element; now formats once into stack buffers and packs the
<=24-byte nonzero-ASCII text into a 32-byte big-endian key
(zero padding reproduces lexicographic order incl. prefix
rule), original index as tie-break preserving stability for
-0/0 and SMI/double equal strings under sort_unstable. The
numeric dense join fast path uses the same stack formatter.
sortNum300 jit 134 -> 123, sortNumNeg300 139 -> 126,
sortDbl300 191 -> 155 (interp 527 -> 508, 587 -> 558);
sortNum30 and comparator sort flat. Comparator numeric
specialization ((x,y)=>x-y) rejected: NaN/inconsistent-
comparator and coercion semantics make equivalence delicate,
and the fusion comparator stub already covers sortObjects.
Regex general path: decomposition showed construction
dominating dynamic use (constructOnly 1214ms/200k, ~6us per
new RegExp; execDyn 1567 vs execPre 267). Added a bounded
(64, oldest-first eviction) compiled-regexp cache in
ContextCell keyed by pattern string identity + exact flags;
strings are immutable so identity implies content, distinct
equal strings miss, syntax errors never insert, entries are
GC roots and cleared before heap serialization.
constructOnly jit 1214 -> 79, interp 1204 -> 73; execDyn
1567 -> 328, replaceDyn 1506 -> 334 (interp 1539 -> 376,
1566 -> 419); precompiled paths flat. Regex exec/replace
machinery itself (execPre 267, replacePre 280 per 200k) is
the remaining general-path cost; no further kernel taken.

(c) Escape analysis / scalar replacement -- rejected with
measurements. Pure temp-object loop is already 37ms/2M jit
(18.5ns/iter) vs 8ms scalar; bench objectAlloc is 8ms of a
~272 TOTAL, so even perfect dissolution of the whitelist
shape is ~2% of bench. Realworld temp shapes mostly escape
(rows/active arrays, tree nodes, template user object read
across calls), and iterator-result already has direct
value/done paths. The soundness surface (alias/liveness
proof across register reuse, getters, prototype mutation,
exceptions) is the highest-risk item on the survey; the
measured headroom does not justify it this round. Revisit
only if a temp-object-heavy kernel shows up in realworld.

(d) Generational nursery -- rejected with measurements.
Heap-size sweep (min=max, median of 3): bench jit TOTAL
290/284/290/301 at 4/16/64/256MB, realworld jit
1232/1190/1244/1741; interp likewise flat-to-worse at
256MB. Larger heaps do not help -- collection frequency is
not the cost; copying/page-fault footprint is. A
retaining-live-set churn micro (600k live objects + 4M temp
allocs) runs jit 358ms at the default policy (64MB min,
occupancy growth to 1GB max) vs 578ms fixed 256MB, so the
round-A4 occupancy growth already handles the high-occupancy
case a nursery would target. Nursery + write barriers at
every interp/JIT pointer store remains unjustified; revisit
only with pause-bound evidence (live occupancy high AND
larger heap helping), which current data contradicts.

Numbers (non-PGO): bench TOTAL jit 272, interp 1974 (E1:
283, ~1930-1960); realworld TOTAL jit 1161, interp 4396
(E1: 1158-1160, 4383-4420). Checksums matched in every A/B.
Tests: 128/128 JIT integration + 24/24 core JIT unit; all 32
*_correct micros ok under --jit, --jit-gc-stress and
--jit-direct-gc-stress; sort/regex correctness micros ok
interp/jit/GC-stress. Windows msvc type-check passes incl.
tests (cargo check --target x86_64-pc-windows-msvc
--all-targets; link/runtime unverified).

Remaining: regex exec/replace machinery; scalar replacement
and nursery rejected above with revisit conditions;
construct chain admits argc <= 8, base constructors only.

## Final round integrated: for-in enum cache + TypedArray raw sort (2026-12-22, local unpushed)

The last two identified kernels, both implemented (Pros) and
committed per slice: d47d90ae (for-in), 84d96781 (TypedArray sort).
Parent for A/B is e177f174; non-PGO, interleaved, checksums matched
in every run. Machine noisy/shared; small TOTAL deltas are flat.

(a) Shape-keyed for-in enumeration cache (d47d90ae). The legacy
iterator materialized every key up front (own_property_keys +
HashSet visited + get_own_property per key, walking the whole chain)
and re-checked has_property on every next(). Now a bounded cache in
ContextCell (64 entries, oldest-first eviction, GC roots, cleared
before heap serialization, like the regexp compile cache) keyed by
receiver shape identity stores, in a shared ValueVec, the prototype
level objects and the named enumerable string keys of each level
already shadow-filtered against earlier levels' named keys (incl.
non-enumerable and Array `length`). Validation is the B3 epoch
machinery: at fill the chain is registered via
request_*_validity_guard, so any named define/delete/setPrototypeOf/
preventExtensions/map-mode conversion on a prototype or ancestor
bumps the immediate prototype shape's validity_epoch (and the
receiver's own epoch when the receiver is a prototype object);
receiver shape identity fixes its own named definitions and, for
non-prototype receivers, its prototype object. Indexed keys are not
cached (per-object, not per-shape): they are scanned lazily per
level from the live array properties (dense hole scan; sparse
smallest-enumerable scan), with earlier-level presence shadowing,
which also gives spec-like per-level addition/deletion behavior.
Deletion fast path: while shape + epochs still match at next(), no
cached named key can have been deleted or made non-enumerable, so
keys are yielded with no has_property check; once a mutation is
detected the iterator sticks to the legacy per-key has_property
check for the remaining named keys. Bail to the legacy iterator if
any chain level is proxy, map-mode, lazy-property, or an exotic kind
whose OwnPropertyKeys is not the ordinary one (function, string,
typed array, arguments, global, module namespace, ...); ordinary
kinds plus ArrayObject (length shadowing handled) take the fast
path. Indexed mutations do not bump epochs but cannot affect the
named list (index/named keys are disjoint) and are observed live.

Numbers (micro/forin_enum.js, best-of-5 in-process, 3 interleaved
rounds, parent interp -> new interp / new jit): forinNamed8
622-654 -> 172-178 / 145-148, forinProto 584-601 -> 162-163 /
123-125, forinArray100 1068-1085 -> 343-350 / 401-408 (indexed key
string allocation per key remains, as in legacy), forinMixed
485-496 -> 88-90 / 105, forinNamed40 514-538 -> 210-217 / 149-151,
forinFresh (same shape, fresh objects) 453-462 -> 103-106 / 91-92.
Roughly 3-5.5x. micro/forin_enum_correct.js (order, shadowing,
non-enumerable/symbol, array length/holes/sparse, deletion of
own/proto/indexed during iteration, addition during iteration,
proto/own/setPrototypeOf mutation between iterations, proxy traps,
map-mode, class, getter, frozen/sealed, null-proto, nested, GC
churn, exotic receivers) matches Node and is ok under interp,
--jit, --jit-gc-stress, --jit-direct-gc-stress.

(b) TypedArray sort/toSorted raw slice (84d96781). Default-comparator
sort previously materialized every element as a Value handle,
merge-sorted with a per-comparison callback, and wrote back through
generic set. Now, with no comparator (no user code), elements sort
directly in the backing buffer: 8-bit kinds counting sort in place;
16-bit integers counting sort for n >= 16384 else 2-pass LSD radix
on sign-flipped keys; 32/64-bit integer and BigInt kinds LSD radix
(8-bit digits), sort_unstable for n <= 128; float kinds total-order
key transform (sign flip, all NaNs mapped to the maximum key)
sorting (key, original bits) pairs with stable radix/insertion so
NaN payloads and their relative order are preserved exactly, -0
before +0, NaN after +Infinity. toSorted copies source bytes into
the fresh destination and sorts it in place. Bail to legacy on
comparator present, detached buffer, resizable/growable buffer or
AUTO length, or a viewed buffer that is not a plain ArrayBuffer
(SharedArrayBuffer guard; none exists in-tree yet). No JS-heap
allocation and no user code, so detach/resize cannot interleave.
Note the legacy compare_typed_array_elements has a pre-existing
-0/-0 quirk (returns Less); the raw path implements the spec total
order, indistinguishable for equal bit patterns.

Numbers (micro/typedarray_sort.js, slice()+sort() unless noted,
2 interleaved rounds, parent -> new, interp; jit parent was flat vs
interp): taSortU8_1k 252 -> 11-12, taSortI32_1k 266-268 -> 35,
taSortF64_1k 265 -> 69-70, taSortF64_100 236-243 -> 194-197
(slice-dominated), taSortI32_100k 1460 -> 77, taSortU8_100k
826-839 -> 14, taSortBig64_1k 1007-1039 -> 24, taToSortedF64_1k
249-251 -> 67, comparator sort flat within noise (559-565 ->
587-589, path unchanged). micro/typedarray_sort_correct.js (all
kinds incl. Float16 when present, sizes 0..50000, sorted/reversed/
equal, float specials, NaN payload stability via DataView,
subarray byte offsets, comparator incl. NaN result and type error,
resizable/length-tracking/resized buffers, detached throws) matches
Node and is ok under interp, --jit, --jit-gc-stress,
--jit-direct-gc-stress.

Bench/realworld (interleaved medians of 3, two A/B runs with
alternating order, checksums matched): bench TOTAL interp
2004/1985 -> 1905/1906, jit 278/280 -> 286/283; realworld TOTAL
interp 4337/4345 -> 4338/4456, jit 1174/1157 -> 1140/1178. Neither
suite exercises for-in or TypedArray sort materially; TOTALs are
flat within the machine noise (the two runs disagree in sign) and
there is no attributable interp regression -- both changes only
touch for-in iterator creation/next and default-comparator
TypedArray sort/toSorted.

Tests: 128/128 JIT integration + 24/24 core JIT unit; all 34
*_correct micros ok under --jit, --jit-gc-stress and
--jit-direct-gc-stress. Windows msvc type-check passes incl. tests
(cargo check --target x86_64-pc-windows-msvc --all-targets;
link/runtime unverified).

Final search conclusion. The integrated survey (rounds A-E2 plus
this round) has now applied or measured-and-rejected every
technique it identified within the branch constraints (single
baseline tier, no multi-level optimization): inline caches and
repatching with B3 epochs, elements-kind lattice, inline bump
allocation, generated-code frame push / chain calls and construct,
builtin callback entry, inline-plan expansion, loop register cache,
segmented/sliced strings, feedback vector + profitability
admission, packed-key numeric sort / allocation-free join,
compiled-regexp cache, for-in enumeration cache, and TypedArray
raw sort. Scalar replacement and generational nursery were rejected
with measurements and explicit revisit conditions (E2). A final
re-search this round (baseline-JIT/enumeration-cache and
TypedArray-sort literature, incl. JSC's enumerator structure cache
and SpiderMonkey/V8 radix/raw sort fast paths) surfaced no
technique outside what is implemented, rejected, or excluded by
the mandate (multi-tier optimizing JIT, SSA/trace). Per the
stopping rule -- polish until survey techniques are exhausted and
repeated searching finds no new ones -- the campaign stops here.

Remaining (known, deliberately not taken): regex exec/replace
machinery proper; sliced/concat-aware property-key and Map/Set
lookup without flatten+intern; generated-code rope charCodeAt and
piecewise rope substring; construct chain argc <= 8 / base
constructors only; for-in indexed key strings still allocate per
key and sparse indexed scan is O(capacity) per key; comparator
TypedArray sort still uses the Value merge sort; scalar
replacement / nursery revisit conditions as recorded in E2.

## PGO re-measure 2026-12-22 (jit/integrated fb7b135a)
Recipe jit-bench/pgo_build.sh: profile-generate build, train bench.js +
realworld.js (interp + --jit, 3 rounds) + 20 empty-script runs, merge
with llvm-profdata-23 (rustc LLVM 23.1.5), profile-use rebuild.
Build wall time 19m36s on this VM. Binary size non-PGO 11,799,016 B,
PGO 12,220,760 B (+3.6%).
Median of 5 interleaved, checksums match across all four variants
(non-PGO/PGO x interp/jit):
- bench TOTAL: non-PGO interp 1897 / jit 283 (6.70x);
  PGO interp 1545 (-18.6%) / jit 276 (-2.5%, 5.60x).
  JIT kernels mostly flat (generated code dominates); gains in
  doubleMath 34->30, propWrite 15->14, stringIndex/protoRead 16->15,
  compareLoop 22->21; objectAlloc 8->9 (noise scale).
- realworld TOTAL: non-PGO interp 4345 / jit 1150 (3.78x);
  PGO interp 3400 (-21.7%) / jit 1007 (-12.4%, 3.38x).
  Per-kernel PGO jit vs non-PGO jit: jsonTransform 145->146,
  stringProcess 100->88, arrayPipeline 40->36, classInstances 42->31,
  mapSetOps 224->188, sortObjects 150->139, treeTraversal 70->68,
  destructuringSpread 57->49, closureHandlers 31->27,
  regexMatch 81->65, numberFormat 100->81, templateLiteral 98->78,
  callbackPipeline 12->11.
PGO helps interpreter/helper-heavy paths most; pure generated-code
kernels are unaffected, as expected.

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

Root cause (lebab, fixed 2026-12-25): the chain-construct flag
(bit 63 of the pushed chain word) leaked into the restored
`chain_last_slot` on the chained return: the return extracted
bits 32..64 of the popped word as the caller's slot, flag
included. The next chain call in the same segment pushed that
word again, so its chained return substituted the receiver for
a non-object result -- in strict code, undefined instead of the
callee's boolean. In estraverse's traverse, `isNode(candidate)`
read falsy right after a chained `new Element(...)`, so child
nodes stopped being pushed; lebab's hoist traverse then never
registered the variables (findFunctionScoped false), and
transforms were silently dropped even on passing runs (output
length varied per run; the earlier "passing" lebab scores were
partially untransformed). Disabling either chain calls or chain
constructs hid it, which is why it looked nondeterministic: it
needed a resident constructor body plus a following chain call
in one segment, gated by short-function compile timing. Fix:
clear bit 63 (`btr rax, 63`) before restoring the slot in
emit_chain_return; regression test
chain_construct_flag_does_not_leak_into_next_chain_call (strict
predicate after a chained construct; pre-fix total 209752 vs
2475000). Chain construct is integrated-only (round E2), so
jit/perf is unaffected. After fix: lebab single-workload
minSamples=20 completes 6/6 (0.53-0.74 runs/s under heavy
machine throttling; standalone all-transform output total
matches Node/interpreter exactly), source-map minSamples=1
completes 3/3 (0.94-0.98 runs/s; the earlier one-off Invalid
mapping failure is consistent with the same dropped-effect
class, not separately reproduced). Tests: 131/131 JIT
integration, 24/24 core unit.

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

## Code-cache thrash fixes 1+2 (2026-12-25, jit/integrated, local only)

Diagnosis (web-tooling-results/PROFILE.md): 256-body code cache
thrashed against thousands of warm functions; typescript
compiled 60,774 bodies (5.17s generation, ~95% of JIT-vs-interp
gap), geomean 0.68 vs main-interp 0.90.

Fix 1 (509b97f7): evicted bodies re-earn admission at 16x the
ordinary threshold after first eviction, doubling per further
compile (persisted in feedback compiles/calls_at_compile);
residency checked exactly -- the bloom filter saturates in
large programs and silently skipped re-earn; drained compile
credit defers first compiles 8x instead of 2x. Regression test
evicted_bodies_do_not_thrash_recompile (48 warm functions,
8-entry cache: evictions happen, compilations <= 96, exact sum).
Typescript single-workload (minSamples=1) compiles fell
46,249 -> 1,772, generation ~0.22s.

Fix 2 (ee48e22e): default cache 256 -> 4096 bodies, 48MiB code
byte budget (BRIMSTONE_JIT_CACHE_BYTES, entry override to
16384); eviction amortized O(1) clock order with second chance
for recently hot bodies (was O(n) priority scan per insert);
guard patching by code-id index (was full scan per IC fill);
exact usage touches; GC repair rebuilds id index + clock queue
from survivors. Byte-budget unit test added; the nested-store
eviction test now pins capacity via env in a child process.
Audit notes: OSR admission has no re-earn (OSR compiles were
~0.2% of typescript compilations; revisit if loop-heavy large
programs thrash); plan-maturation/GC evictions keep admission
READY by design (recompile with plans, not thrash); admission
slots (1024) and IC table (1024) / call table (512) are now
smaller than the body cache and are the next scaling suspects.

Results (release non-PGO, throttling present, interleaved):
- Single workload minSamples=1, 2 rounds, new/old/interp:
  typescript 0.88-0.90 / 0.37-0.41 / 1.36-1.55;
  terser 1.41-1.42 / 0.93-1.04 / 1.54-1.59;
  prepack 0.78-0.80 / 0.58 / 0.88;
  buble 0.91-0.92 / 0.90-0.93 / 1.09-1.29;
  source-map 1.01-1.03 / 0.99-1.00 / 1.03-1.18.
  (Wall times are near interp parity; benchmark.js period
  scores still trail interp -- native quality, fix 5 in
  PROFILE.md, is the remaining gap.)
- Full Web Tooling Benchmark, 1 run (first attempt killed by a
  service restart at 9/18; rerun complete): 18/18, wall 1228s,
  geomean 0.78 runs/s vs 0.68 before (median of 3, wall ~1345s)
  and main-interp 0.90 (1 run). typescript 0.51 -> 1.16,
  terser 1.09 -> 1.47, prepack 0.70 -> 1.04,
  babel-minify 0.72 -> 1.04, coffeescript 0.63 -> 0.79;
  jshint unchanged 0.11 (not a JIT problem). RSS peaked
  ~1.57GB during the run (larger retained cache + heap).
- Internal suites A/B old vs new binary: bench jit TOTAL
  283 -> 282ms (RUNS=3 best), realworld jit TOTAL
  1141 -> 1157ms (+1.4%, interp drifted similarly; noise).
  No clear regression.
- Tests: core unit 25/25 (24 + byte-budget), Windows msvc
  type-check pass (link/runtime unverified). JIT integration:
  first full run 132 passed / 1 failed -- the failure was the
  nested-store eviction test assuming <=768 cache capacity,
  fixed by pinning capacity via env; full rerun 133/133.

## Deep profile + table/admission scaling (2026-12-25/26, local only)

Profile2 (~/workspace/web-tooling-results/profile2/PROFILE2.md, 117 runs):
after thrash fixes, compile is small (ts 966 compiles, 0.183s generation),
evictions 0, IC miss <0.3%, GC repairs 4-5. Bottlenecks: (1) function-entry
admission too eager for bundle shapes (16-64 call threshold; OSR-only
typescript score 1.09 vs base 0.70, terser 1.21 vs 0.86; ~90% trial
demotions, suppressed entries 4-28M, vm_return entries dominate);
(2) direct-mapped table collisions (admission/IC 1024, alloc/call 512
vs 4096-body cache; big-tables A/B terser +40%, ts +9%, babel +6%,
source-map +5%, prepack +3%); (3) inline/fusion caps 128 sites +
32 plan maturations, each maturation clearing the whole call table;
(4) entry/exit+suppression cost, budget quantum 8192; (5) ts store
helper path, terser Add/LooseEqual guard exits. jshint remains
interp/builtin throughput, JIT-neutral. Synthetics: 600 distinct small
callees interp 389ms / jit 686 / OSR-only 341; 400 prop sites
1056/1304/878.

Kept (local commits, no push):
- 6b968e0e admission/IC 1024->8192, alloc/call 512->4096.
- 18ef3595 admission priced 8x past 128-compilation watermark
  (work 1024->8192 bytecodes, cap 64->512 calls; small programs eager).
  A/B ts .81/.73 -> .97/1.01, terser .79/1.10 -> 1.22/1.18.
  Unconditional 8x discarded (internal bench 306->323, realworld
  1367->1439; watermark bench 306, realworld 1415).
- 8c718d09 strkey/short-string 1024->4096, warmup maps clear at 4096
  not 256. Synthetics 402/786 -> 383/718ms.
- fe60a14e tables heap-allocated Box<[T]> (Box::new array literal
  ~1MB stack overflowed debug test threads).

Discarded: inline/fusion caps 128->4096 + invalidations 32->1024
(workloads neutral-negative, synthetics 450/845 -> 530/924ms;
maturation eviction cost dominates); trial overhead 1200->3000 ticks
+ demote-first 4096->16384 (neutral).

Final A/B base 76d407f9 vs fe60a14e, interleaved 2 rounds, median
score: typescript 1.04->1.25, terser 1.39->1.37, babel 0.83->0.86,
prepack 0.79->0.79, source-map 1.04->0.97 (noise; machine speed
drifted between phases, ratios within phase only). Internal:
bench jit TOTAL 291->285, realworld jit 1197->1170. Tests: JIT
integration 133/133 (individually; parallel debug run appeared to
hang under throttling and was killed), core unit 25/25, Windows msvc
type-check pass (link/runtime unverified). Release adaptive_backoff
failure is pre-existing timing-sensitive.

Remaining candidates (research, ranked): per-function feedback
vector (V8 Sparkplug/Maglev), profitability score with helper
density, direct chain-call completion, feedback-specialized stencil
variants (Maglev-lite), trial inlining, register pinning/TOS cache,
helper ABI/fast-path inlining, entry/exit resume, validity-cell
epoch replacement, interpreter dispatch/quickening, string/regexp
builtin fast paths (jshint), Maglev-class SSA tier long-term.

## Remaining candidates round (2026-12-26, local unpushed)

Kept (on e908e003):
- 66695780 plan-maturation invalidation localized: evict_caller_for_plan
  no longer clears the whole call table or bumps code/admission epochs;
  only chain entries targeting the evicted body are retired. Inline/
  fusion site caps 128 -> 1024, maturation cap 32 -> 512.
- 2f69ca0e validity-cell resume: plan-evicted code ids are recorded in
  plan_invalidated; can_resume refuses native resume for those bodies
  only. Without this the in-flight segment kept resuming into the old
  body and fusion plans never installed (callback_fusion_budget_refill
  refills 0; with it the caller recompiles, refills restored). Other
  epoch-keyed state (chain/native entries, admission verdicts) survives
  a maturation now.
- 1bb2ba60 admission_epoch no longer bumped per compilation (dispatch
  verdict caches stay valid; GC/invalidate still bump), and large-program
  admission priced 16x (work 16384, cap 1024 calls). 32x measured neutral.
- 7185794d helper-density profitability gate: past 128 compilations, a
  function with >1/3 call/property-boundary instructions (and >=16
  instructions) is rejected for function entry; OSR still compiles.

A/B interleaved 2 rounds, median score base e908e003 -> HEAD:
typescript 1.225 -> 1.265, terser 1.36 -> 1.46, babel 0.83 -> 0.825
(wall 11.75 -> 11.02), prepack 0.835 -> 0.835 (wall 5.21 -> 5.05),
source-map 1.005 -> 0.915 (the one regression; density gate or
admission pricing likely). Internal: bench jit TOTAL 286 -> 278,
realworld jit 1217 -> 1160 (interp drifted too). Machine throttling
large; ratios within phase only.

Discarded: dispatch verdict caches 8 -> 64 slots (neutral on
typescript/terser/babel/prepack); budget quantum 8192 -> 16384
(neutral-positive within noise, safepoint cost not worth it);
admission 32x (neutral on top of 16x).

Tests: JIT integration 132/133 in debug parallel run, the one failure
(callback_fusion_budget_refill_large_array) was the missing validity
check above and passes after 2f69ca0e (release single-test ok, incl.
its GC-stress variant); core unit 25/25; Windows msvc type-check pass
(link/runtime unverified). Full debug suite not re-run after the fix.

Remaining: per-function feedback vector, direct chain-call native
completion, feedback-specialized stencil variants (Maglev-lite),
trial inlining, register pinning/TOS cache, helper ABI reduction,
interpreter dispatch/quickening, string/regexp builtin fast paths
(jshint), source-map regression attribution, Maglev-class SSA tier.

## Source-map attribution + 2-way chain slots (2026-12-26, local unpushed)

Attribution: base e908e003 vs 76ab1f5d source-map, 6 interleaved
rounds total: base median score 0.98, head 0.935 (regression
real, ~5%). Toggle A/B (2 rounds, median score): head
source-map 0.82 / typescript 1.245 / terser 1.45; density gate
off 1.03 / 1.335 / 1.51; admission 16x->8x 0.945 / 1.23 /
1.465. The helper-density gate (7185794d) was the cause: its
>1/3-boundary bar in >=16-instruction bodies permanently
rejected profitable functions. Plan localization/caps and
validity resume not implicated. Fix b814a4c8 tightens the bar
to >1/2 boundaries in >=32-instruction bodies: source-map
1.035, babel 0.89 (head 0.955/0.805), typescript 1.27, terser
1.435, prepack 0.825 -- source-map/babel recovered, ts/terser
gains kept within noise.

2-way chain slots 0fbcb53d: chain call/construct sites hash
to an even group slot and fill group+1 for a second
callee/constructor instead of tombstoning; third callee (or
second callee with the other way taken by a colliding site)
still tombstones. Meta bit 59 records the way so
chain_last_slot restores the exact slot; construct flag
(bit 63 of pushed chain word) interaction covered by
regression test chain_call_two_way_polymorphic_site (2
callees, 3rd-callee tombstone + GC churn, 2 constructors,
plain call after chained construct; exact totals).
A/B vs density tuning alone, interleaved 2 rounds, median
score: source-map 1.005 -> 1.26 (both rounds 1.26), prepack
0.765 -> 0.84, terser 1.43 -> 1.445, babel 0.86 -> 0.86,
typescript 1.255 -> 1.185 (one slow round, wall neutral).
Synthetic 2-callee loop neutral (inline plans already cover
it; median 274 -> 282ms, same checksum). Internal: bench jit
TOTAL 286, realworld jit TOTAL 1148 (3.80x), checksums ok.
Core unit 25/25, Windows msvc type-check pass (link/runtime
unverified). Release chain tests 5/5 (incl. wide-argc below).
Debug full JIT suite rerun complete: 134/134 passed
(1026s at 4 threads under throttling; that binary predates
the wide-argc test, whose release run passes).

Remaining candidates, re-ranked after code survey (much of
the old list already landed in integrated rounds):
feedback-seeded entry-fact stencil variant (arg_rep consumer
in codegen, gated signature_stable), interpreter-recorded
inline sites (narrow feedback-vector slice), regcache
guard-fail recompile-without-cache / second cache loop,
trial-inlining cap raise for proven-hot callees (needs
planless-site rejection counters first), jshint interp/builtin density (lexer per-token generic
call/builtin/allocation; JIT-neutral), helper ABI (small,
budget-accounting risk), quickening/full feedback vector /
Maglev SSA (multi-session).

Wide chain argc (same round): chain call/construct emission
and fill caps raised argc 8 -> 64 with a loop argument copy
(argv descending, parameter slots ascending, XMM temp, EDX
budget untouched). Synthetic 12-arg hot call: 70-77ms ->
20-25ms, same checksum. Regression test
chain_call_wide_arguments (12-arg call + 10-arg construct,
exact totals, chain counters asserted). Note the emission
gate in compile() also capped argc at 8; raising only the
fill caps left chain_calls at 0, caught by the counter
assertion.

# jshint round (from a6f3a56a, local commits, no push)
Candidates in order, each measured interleaved on line-based
ablation micros (peek/charAt/keyword/exec/identifier/bind/
add-eq/arraylit/computed-const/indexof/token), kept Pros only:
1. 24e66cf1 charAt single-char cache + protocol bypass
   (interp charAt/charCodeAt/at fast subset, JIT bit-20 IC
   guard 1 = charAt via string_units, plan builtin charAt).
   charat interp/jit 164/280 -> 105/111ms, peek 345/607 ->
   214/285. NOTE: this commit accidentally renamed a holder
   load to r14 in the GetNamedProperty IC walk (stale r10
   deref, segfault on jshint --jit); fixed in e6c8270a.
2. a9debac7 lightweight bind/bound call (empty bound args as
   undefined, dense bound-arg read, VM bound-call dispatch,
   bind length/name direct). bind 531/533 -> 266/314,
   identifier 1273/1489 -> 845/1043.
3. 7e0dd38f sliced flatten avoidance (contiguous_range;
   regexp matcher + string iterators + find/rfind read sliced
   storage in place). exec interp 385 -> 248.
4. 10d9e77e interp string Add (flat <= 4, else rope; larger
   flat thresholds regressed identifier building) +
   StrictEqual fast path. add-eq interp 221/225 -> 162/163.
5. b96da806 computed string literal key -> named access
   (read/write/update/reference/super read).
   computed-const interp 589/613 -> 207/209, jit 525/489 ->
   328/262.
6. 1c4da271 protocol bypass exec/slice/indexOf
   (try_fast_builtin_call returns EvalResult so errors are
   not retried generically). indexof interp 198/225 ->
   152/147, peek 191/196 -> 160/175.
7. 97173e3a NewArrayFromTemplate clone for >=8 primitive-
   constant array literals (template in constant table,
   generator realm, never exposed; clone in current realm).
   keyword interp 695/722 -> 511/490, jit 808/943 -> 573/630.
After 1-7 jshint was still 0.11-0.12 runs/s (wall ~21s):
gprofng showed Array.prototype.shift at ~75% inclusive --
the parser lookahead queue shifts per token through the
generic get/has/set/delete protocol.
8. 92045847 dense fast path for Array.prototype.shift
   (memmove dense slots, mirroring pop). jshint --jit
   0.11/0.12 -> 1.33/1.44 runs/s (wall 21 -> 4.7/5.0s),
   interp 1.57 runs/s. Node reference 12.85.
Representative bundles base -> head (1 round, score):
typescript 1.28 -> 1.31, terser 1.42 -> 1.49, source-map
1.27 -> 1.46, babel 0.86 -> 0.88, prepack 0.82 -> 0.79
(wall down, noise). RSS jshint ~783MB both (heap A/B flat).
Internal: bench interp 1828 jit 282 (base 1890/281);
realworld interp 4309 jit 1135 (3.80x). Checksums ok.
Tests: JIT integration release 132 passed / 3 failed (the
3 pre-existing timing-sensitive stats failures: adaptive
backoff x2, string_key prototype lookup map-own counter);
core unit 37/37; correctness script (charAt/bind/exec/Add/
computed-key/array-template/shift areas) interp/jit/
gc-stress/direct-gc-stress all match Node; Windows msvc
type-check pass (link/runtime unverified).
Remaining: jshint still ~9x behind Node; profile now diffuse
(dispatch/helper density, parser). Candidates: shift-style
dense fast paths for unshift/splice, peek/lexer call density
(inline small method calls), string index IC use in lexer.

# P1 gate-passing round (from e17bfd56, local commits, no push)
P1 evidence (web-tooling-results/p1/REPORT.md): planless dyn 70%
builtin callees; instr-cap 25-40 238 sites/29.7k dyn,
registers>8 181/25.8k, LogNot 112/9.5k, GetProperty 155/9.6k;
interrupted chains prepack 41% / ts 22% / jshint 16%, throws ~0;
density>0.33 & instr>=32 pool 271 demoted : 32 promoted, static
separability ~baseline; jshint interp top-3 opcodes 36%, JIT mode
still dispatches 63.6M. Feedback vector/P2 FAIL (structural
rejects, site caps never bind) -- skipped explicitly.

Kept:
1. 209c0503 trial inlining narrow: caps 24->40 straight-line,
   40->64 loop, registers 8->16; LogNot (primitive truthiness,
   pointers miss), GetComputed (dense-array SMI-key read, else
   miss), shift Bin/BinImm (SMI only, Shr canonicalized).
   GetComputed ordinary-plan only: in loop/recursive/CallArg
   plans and fusion/sub-plans typescript intermittently hangs
   (bisected; mechanism not yet understood). Plan scratch is
   RAX/R9/R10 only -- R8 may hold a caller loop-cached element
   (first GetComputed/shift emission used R8 and corrupted it).
   Delayed-double operands miss outright (bits can alias the
   SMI tag). A/B 2 rounds median: ts 1.21->1.245, terser
   1.46->1.465, source-map 1.40->1.45, prepack 0.81->0.81,
   buble 0.93->0.94, jshint 1.31->1.33; bench TOTAL 288->282,
   realworld 1199->1168; plan_ok ts 185->217, prepack 18->27.
   One jshint P1 segfault seen once in ~26 runs, not reproduced.
2. 0ce8f593 profitability pricing: density>1/3 & >=32 instr
   defers via admission cooldown until feedback calls reach
   4096 (>1/2: 16384) instead of hard reject; native entry
   cleared on defer. Old hard reject churned 6656 density
   rejects on prepack (admission slot collision re-entry),
   now 30. A/B vs (1): ts 1.245->1.245, terser 1.36->1.41,
   source-map 1.33->1.40, prepack 0.80->0.805, buble
   0.865->0.93, jshint 1.36->1.395; bench 292->286,
   realworld 1150->1154.
3. 4540acb9 arg_rep eligibility counter + e2ee7ffd plan-ops
   regression test. Eligible compilations (function entry,
   signature_stable, SMI/number arg class): ts 52/629, terser
   4/248, source-map 10/187, prepack 6/368, buble 6/285,
   jshint 2/248, bench 5/28, realworld 4/50 -- single-digit
   percent on bundles, entry-fact seeding deferred.

Discarded:
- P3 bridge-side chain completion (stash at finish_segment
  chain_depth>0, validate caller_fp/successor/epoch/resident
  pin/plan_invalidated on return, carry remaining budget,
  clear on throw): broad form (Guard/Budget/Unsupported/
  Completed/PropertyMiss/FrameHandoff) hit 21k ts / 19k
  prepack / 60k jshint resumes, 0 misses, but measured
  neutral-negative (ts 1.25->1.22, source-map 1.42->1.27,
  jshint 1.355->1.325, prepack 0.80->0.825; bench 289->295,
  realworld 1191->1147). Narrow form (Guard/Budget/
  Unsupported only, as designed) almost never fires: ts 1,
  prepack 859, jshint 0 stash pushes -- completed/property-
  miss/handoff already resume well via ordinary vm_return,
  and bypassing the short-exit cooldown for them loses.
  Reverted, not committed.
- Quickening narrow: deferred. Pool is dispatch overhead only
  on opcodes that already have caches/fast paths; append-only
  opcode + dequicken work not justified this round.
- arg_rep entry facts: deferred on counter evidence above.
- P2/feedback vector: gate FAIL, skipped.

Final A/B head vs e17bfd56 base, interleaved 2 rounds median:
typescript 1.185->1.24, terser 1.46->1.425, source-map
1.40->1.36, prepack 0.795->0.80, buble 0.885->0.91, jshint
1.30->1.365 (throttling noise large; per-item A/Bs above are
the cleaner signal). Internal bench jit TOTAL 286->288,
realworld jit 1231->1156. Output validation: correctness
script matches base/Node interp/jit/GC-stress/direct-GC-stress.
Tests: JIT integration release 133 passed / 3 failed (the 3
pre-existing timing-sensitive: adaptive_backoff x2, string_key
prototype lookup), core unit 37/37, Windows msvc type-check
pass (link/runtime unverified).

# Unresolved risks resolved (2026-12-27, local commits, no push)
1. GetComputed hang (51f6a2e5): root cause was not GetComputed.
   analyze_inline_mutual loc() routed only reads after the first
   write of an arg through the shadow spill; loop plans read stale
   caller argv on later iterations, so a written-arg loop condition
   never changed and budget refill hung. GetComputed only made
   while(i<n){s+=a[i];i++} loop-plan-formable. Restriction was
   unnecessary (recursive/CallArg/fusion-no-loop re-create argv)
   and insufficient (fusion callback while(i<3){i++} hangs on
   d55d30c6 without GetComputed, timeout 124, interp correct).
   Fix: pre-scan written_args, all reads via shadow; GetComputed
   restrictions removed (miss-before-side-effect audited).
   Typescript fixed 6/6 complete; synthetic shapes interp/Node/
   GC-stress match; release JIT 134 pass / 3 pre-existing
   timing-sensitive fail.
2. jshint P1 segfault (acbd9e7d): reproduced (~3/110 P1, ~3/68
   plain; CACHE_LIMIT=64 5-10%/run). Root cause: stale
   instruction-operand read across moving GC in
   execute_generic_call -- instr.dest() re-read after allocating
   try_fast_builtin_call (slice/exec/charAt, 24e66cf1/1c4da271);
   dest decoded as slot 0 (saved-FP), frame corrupted, later
   segfault. P1 not required. Fix: write via return_value_address
   captured pre-call. Post-fix small-cache 124/124 clean, plain/
   P1/GC variants 20/20 each; base a6f3a56a clean. ASAN not run.
   Suspects noted: plan-prototype cache loc 16-bit truncation,
   indexOf len as i32 >2GB, stale closure_ptr on alloc-then-miss,
   call-table meta registers/params >=8192 cap.
3. hotpath-rs evaluated throwaway only (web-tooling-results/
   hotpath/REPORT.md): generated code is blind spot, alloc
   conflicts jemalloc, P1/TIMING/perf already cover; do not commit
   dependency. Revisit if Rust builtin/GC attribution unresolved.
4. Remote jit/integrated 3f289317 (user fixes): hang NOT fixed
   there, 51f6a2e5 still needed and applies clean to merged tree;
   segfault class also matches 2cabca53 collection-exit (helper
   collects -> leave running body) as candidate, but acbd9e7d is
   a distinct proven cause in local-only code. Trial merge
   conflicts: NOTES append-append + jit_bridge charAt dispatch
   (local native IC vs remote BuiltinFastPath; A/B before choosing).
   Recommended: merge 3f289317 whole, then these fixes, full
   integration + jshint soak; perf 4006ab16 private-elements port
   after. Merge NOT done pending user decision.
## Builtin calls without a dedicated helper (2026-12-26, ported from jit/perf c230b4c)

Calls to runtime functions without a JIT helper (Math.sqrt, Array.isArray,
String.prototype.indexOf, ...) compared the callee with twelve fusion
methods and tried up to nine helpers before the generic call, so they ran
slower than the interpreter. BuiltinFastPath now selects the one helper to
try from the runtime function ID. Helpers still check identity and realm;
host function IDs fall outside the table.

Instructions per iteration (callgrind), interp / before / after:
sqrt 723/1373/935, max 823/1372/1000, isArray 744/1287/875,
fromCharCode 886/1500/1062, indexOf 1065/1703/1295. Wall time is about
interpreter parity (micro/builtin_gap.js). record_inline_site still decodes
the call a second time here; jit/perf reuses the decoded operands (7590902),
which explains most of the remaining difference to its 743-1160.

valgrind needs --smc-check=all: guards are patched through the RW alias, and
without it stale translations show IC misses that do not happen.

Tests: core 38/38. Integration 155 passed, 5 failed, the same five without
the change (three release-only stats tests that pass in debug, two snapshot
tests). Correctness micros match the interpreter under --jit and
--jit-gc-stress. Windows msvc type-check passes (runtime unverified).

## Typed arrays and builtin operations (2026-12-26, ported from jit/perf 596e4b2 and 1c9c5ef)

Same design as on jit/perf (see its NOTES): one read and one store
subroutine per body for typed array elements, length without leaving the
segment, and a cached helper for twenty Math, String and Array builtins.
Differences here:
- String operations read sliced strings in place (parent and offset), since
  slices of 16 or more units share storage on this branch. SlicedString
  gained two accessors; nothing else outside the JIT files changed.
- Array slice copies the source elements kind.
- The IC location of builtin operations has bit 22 set as well as bit 23, so
  GC repair does not take it for an IteratorNext entry.
- The loop register cache assumes a dense array when a loop reads both
  a.length and a[i]. A typed array failed that guard at every loop entry, so
  the loop ran in the interpreter. The first such exit now evicts the body
  and records the function, which then compiles without the assumption. A
  function that sees both kinds loses the dense hoist. Bodies loaded from
  the persistent cache do not carry the loop record and keep the old
  behavior until recompiled.
- Generated-code ABI version 9.

Numbers (1M operations, best of 4, one run, ms; interp / before / after; the
machine alternates between two speeds, so ratios are approximate):
  read_Uint8Array 18/25/6
  write_Uint8Array 16/28/6
  read_Float64Array 20/28/9
  write_Float64Array 16/29/6
  rmw_f64 30/58/13
  len_loop 78/92/15
  sqrt 90/93/13
  round 79/79/17
  sign 40/68/12
  clz32 34/64/10
  imul 39/65/11
  max 50/94/11
  min_dbl 51/106/16
  random 47/89/14
  fromCharCode 57/113/13
  charAt 95/98/28
  indexOf 87/93/17
  includes 75/73/17
  startsWith 104/88/26
  endsWith 113/97/26
  slice 68/61/32
  substring 96/60/29
  isArray 62/37/10
  arrIndexOf 87/49/15
  arrIncludes 62/48/14
  arrSlice 109/114/73
Instruction counts: realworld.js +0.06%. bench.js varies between runs under
valgrind because profitability trials are timed, and shows no increase.
Tests: core 40/40; integration 158 passed with the same five failures as
before (three release-only stats tests, two snapshot tests); correctness
micros match the interpreter under --jit, --jit-gc-stress and
--jit-direct-gc-stress. Windows msvc type-check passes (runtime unverified).

## f.call, f.apply and getters, ported from jit/perf (2026-12-26)
Same design as on jit/perf (see its NOTES). Differences here:
- Plans survive a moving GC, so repair_for_gc also moves the address of
  Function.prototype.call/apply that a plan holds. A site can hold up to four
  targets, getters included; each plan has its own patch keys.
- cache.rs: a closure whose length/name/prototype are not created yet could
  not cache any property read. `f.call` therefore missed on every use, left
  generated code, and never reached the call helper. Names the closure does
  not own are now cached on the prototype chain as for other objects. Own
  lazy properties are handled as before.

Bug fixed: a sloppy function that used `this` was inlined without converting
a primitive receiver ((5).method() saw a number, not a Number object).

Numbers (micro/reflective_getter.js, 500k operations, best of 4, one run,
ms; interp / before / after; the machine alternates between two speeds):
call 94/105/4, call with this 77/106/4, apply 87/115/4, apply with an array
literal 150/149/13, getter 92/67/3, double getter 95/67/6, own getter
88/63/3. A target without a plan: call_scope 74/95/76.
Instruction counts: realworld.js +0.01%. bench.js wall time is within noise.
Tests: core 40/40; integration 160 passed with the same five failures as
before. All correctness micros match the interpreter under --jit and
--jit-gc-stress. Windows msvc type-check passes (runtime unverified).

## Running bodies after a collection (2026-12-26)
Port of the jit/perf fix (a5ef608). A helper that allocates can collect
while its segment runs. Bodies without plans are repaired in place, but
bodies with plans, and all bodies under BRIMSTONE_JIT_GC_SURVIVE=0, are
dropped while they still run. Nothing updates the addresses patched into them
any more. After one collection a patched global property pointer leads into
the old semispace. After two, a patched shape can match another shape.
- Helpers that finish an operation which may allocate return
  jit_done_status, 1 or 2 (2 = collected). Generated code leaves at the
  successor on 2, also from a chained callee. Covered: string literal,
  regexp, split/join, number and Map/Set calls, Map/Set iterator pairs,
  string Add, ToString, element read and write with a string key, and method
  fetch on a primitive receiver. Fusion prepare misses instead.
- The exit is taken for repaired bodies too. The epoch does not tell them
  apart, and effectful helpers already do the same.
- current_epoch reads the epoch volatile. The collector writes it behind the
  helper's `&mut VM`, and on jit/perf a release build folded a plain
  before/after comparison to "unchanged".
- f.call, f.apply and getter plans need nothing extra: a plan helper that
  collects misses, and the ordinary call or read then leaves the body.
Results with a 4MB heap, gc_exit_correct.js split into one file per path:
9 of 23 crash at 028f898, none now. With BRIMSTONE_JIT_GC_SURVIVE=0, 17 of
23 crash there and gc_swapped_shapes_correct.js reads wrong slots, none now.
By default that last script also passes at 028f898, since its body has no
plans and is repaired.
Tests: core 40/40, integration 168 passed. Correctness micros match the
interpreter under --jit, --jit-gc-stress, --jit-direct-gc-stress and a 16MB
heap. Instruction counts: bench.js unchanged (57.874G in most runs, up to
60.4G in single runs of either build, so repeat it), realworld.js +0.18%.

## Private elements, instanceof and native RegExp, ported from jit/perf (2026-12-26)
Same design and limits as on jit/perf (see its NOTES). Differences here:
- An inline plan holds the value bits of a private name, so repair_for_gc
  moves them. Private element and instanceof cache entries use the encoding
  of named reads, which the GC already repairs.
- Closures whose length/name/prototype are not created yet take the previous
  path for private elements and instanceof.
- RegExp code embeds no heap address and needs no repair. Only the table from
  address to pattern is cleared by a GC.
- regexp/matcher.rs::run_matcher has the same hook as on jit/perf.

Numbers (500k operations, best of 4, one run, ms; interp / before / after;
the machine alternates between two speeds): private read 9/14/2, write
11/17/1, in 10/12/2, method call 18/29/3, getter 53/89/4, method reading
this.#x 16/36/2, instanceof 57/98/10 (base class), 55/68/9 (Array).
RegExp (micro/regexp_native.js with 4 times the iterations, best of 3): email
132/100/20, ip 47/33/15, test_date 34/24/11, exec_date 74/46/31, match_words
57/33/23, replace_ws 106/37/20, look 26/19/8. micro/regexp_generic.js:
matchAll 44/30/25, replace with $ patterns 35/21/12.
Instruction counts: realworld.js -2.0%.
Tests: core 40/40; integration 166 passed with the same five failures as
before. All correctness micros match the interpreter under --jit and
--jit-gc-stress. 24,000 random patterns gave the same results as Node 22.
Windows msvc type-check passes (runtime unverified).

## Merge of remote b1bdbdf0 into local 461fdefb (2026-12-27)

Remote jit/integrated b1bdbdf0 (builtin fast paths, typed-array
native, f.call/apply/getter inline, collection-exit 2cabca53,
private elements/instanceof/native RegExp port) merged into the
local jshint/P1/risk-fix stack. Conflicts (3): jit.rs miss-capable
match union (LogNot/GetProperty/shift + ToNumeric), NOTES
append-append (both kept), jit_bridge charAt dispatch.
charAt A/B on a hot charAt+charCodeAt scan micro (interleaved,
median ms): remote dispatch (charAt via builtin_op helper IC)
462, local native bit-20 IC routing 369, pre-merge local 358.
Kept native IC first with builtin_op fallback for shapes the IC
cannot take (out of bounds, ropes): BuiltinFastPath::CharAtOrCode
covers char_at+char_code_at, dispatch tries
jit_try_char_at_or_code then jit_try_builtin_op.
Merge interaction found by workload re-measure: native RegExp
(b1bdbdf0) received the parent flat string from run_matcher
without the slice offset/length that the local sliced-string
matcher (7e0dd38f) had introduced, so sliced inputs matched
over the whole parent (VirtualFS init ENOENT on every workload
bundle; minimal repro /^[^/]+$/ on a slice, bad 404/500 after
the native compile threshold). Fixed by threading offset/len
through try_native_regexp into regexp_native::try_run, which
slices the units before lexing; captures stay slice-relative.
Regression case appended to micro/regexp_native_correct.js.
Post-merge verification (77665c85 + d9f3ae02): release JIT
integration 146 passed / 3 failed (same pre-existing
timing-sensitive stats tests), core unit 40/40, Windows msvc
type-check pass (link/runtime unverified), all *_correct.js
micros pass under --jit. Internal: bench jit TOTAL 283,
realworld jit 1131 (3.86x), checksums ok. Web Tooling single
workloads interleaved pre-merge -> merged (2 rounds):
typescript 1.13/1.26 -> 1.31/1.29, terser 1.49/1.45 -> 1.49/1.45,
source-map 1.31/1.41 -> 1.48/1.39, prepack 0.81/0.81 ->
0.82/0.85, buble 0.94/0.95 -> 1.02/0.94, jshint 1.35 ->
1.50/1.38/1.38 plus 5x small-cache (LIMIT=64) soak clean.

## Perf unported candidates ported (2026-12-27)

From jit/perf d9541940, into local jit/integrated (no push):
- 1b57d05a dead-write lookahead cap: cherry-picked clean.
- d6bf804d survey docs: taken, then refreshed to the perf-tip
  version with an import note; ic_group_collision micro runs
  22-26ms --jit vs 88-111ms interp.
- 987c2ced OSR burst defer + iterator layouts: adapted. The
  burst factor (4x after 8 short OSR bodies) folds into
  osr_admission_threshold instead of perf's flat osr_threshold;
  iterator offsets are compile-time asserted. New test
  short_osr_burst_defers_new_bodies_and_recovers passes.
- 75909023: semantic bits only. -0 Map/Set key canonicalization
  was missing here and reproduced (Set iteration exposed -0);
  fixed in jit_map_set_op with perf's regression test. Decoded
  call operands are reused for record_inline_site; plan driver
  roots move Vec -> stack array. File-split code motion not
  taken (integrated layout diverged; builtin dispatch already
  gated by BuiltinFastPath; single-probe Map/Set entry already
  supersedes spare-capacity insert).
- 9f53a6e2 disk cache: adapted into the inline module. Append
  handle reuse, torn tail disables appends, bounded container
  read, no cache preparation when disabled/plan/call-site, and
  a constant/jump-aware key. The key part fixes a real bug:
  bodies differing only in a double constant (1.25 vs 2.25)
  shared a key and the second process reused the first
  constant. cache_compare.py --verify passes; compile_many
  reuse 33.77ms vs disabled 44.92ms, shortloop ~noise.
- 2b8b1efb SmiEq predicates: manual port. Integrated fact
  system kept (bool_locs), purity gate plus CallArg exclusion,
  known-double emission miss. predicate_cost vs base:
  numeric 48 -> 13ms, coercing 83 -> 77, restored 40 -> 53
  (plan dropped after coercion miss streak, by design),
  nullable 46 -> 44.
- 8e6950f8 (pop opcode guard) and ef9d319a (native RegExp every
  match): already present via earlier ports; ef9 cherry-pick
  would endanger the slice offset/len fix d9f3ae02. Skipped.

Verification: release JIT integration 149 passed / 3 failed
(same pre-existing timing-sensitive stats tests), core jit
unit 28/28, Windows msvc type-check pass (link/runtime
unverified), 43 *_correct.js micros pass --jit. Internal
interleaved vs base d20d4f4c: bench jit TOTAL 283/284 ->
282/281, realworld jit 1112/1113 -> 1118/1102 (noise).
Workloads single-run: jshint 1.50 -> 1.47, typescript
1.28/1.33/1.31 -> 0.97/1.28/1.22 (drift; compiles 632 -> 630),
source-map 1.27 -> 1.47, terser 1.44 -> 1.48. jshint
small-cache (LIMIT=64) soak 5x clean 1.32-1.42 runs/s.

## Review of the 32 merged commits, and fixes (2026-12-27)
Regressions of the merged commits:
- bind on a Proxy target skipped the get trap and used the descriptor.
- The interpreter's exec bypass created results and errors in the caller's
  realm. It now runs only if the builtin belongs to that realm.
- A bound class constructor could be called without new (undefined, or a
  segfault for a derived class).
- charAt/at of code units above 255 leaked a handle per call, and a failed
  allocation fell back with stale values.
- An inline plan kept facts about an operand that was also the destination
  (y = y >>> 0), and about the register of a fused builtin call, so a later
  miss ran a side effect twice.
- P1 diagnostics formatted bytecode on every compilation when off.
- charAt() without an argument read an unrelated register in the inline cache.
Older bugs found by the same review:
- Dense element reads in a cached loop could index with a tagged SMI (crash).
- The loop register cache read a SMI as a double (NaN) if a slot's operands
  were cached as SMIs, or if an instruction in the loop put slots in canonical
  form. Slots that a loop takes for doubles are now always written as doubles
  and classified on reads where they may be canonical.
- % and, in inline plans, * lost -0. % of operands with very different
  exponents stopped after one fprem step (1e300 % 3 was 4.4e288).
- The persistent cache key did not tell a read of `length` from other names.
- A jump from an outside loop is no longer threaded past a loop head's setup
  (found by reading, not reproduced).
- Non-x86-64 targets did not compile (missing cfg attributes).
The Rem payload fact was removed: its slow path can now be taken.

Known and not changed: Array.prototype.sort treats a comparator result of
undefined, or an object or string that converts to NaN, as greater instead of
equal (is_nan is tested before to_number; shared with upstream).
Tests: core 40/40, integration 173 passed with the same five failures as
before. micro/plan_and_loop_correct.js and micro/builtin_bypass_correct.js are
new. About 2,000 random programs match Node 22. Windows msvc and aarch64
type-checks pass (runtime unverified). Best-of-5 wall time against the merged
state: bench.js 1063 -> 1066 ms, realworld.js 1000 -> 974 ms (noise).

## Failing tests (2026-12-27)
The "same failures as before" in the notes above were partly an artifact of
running `cargo test -p brimstone_core -p brimstone_tests`: that leaves out the
default features annex_b and alloc_error, so the two snapshot tests fail and
the allocation failure tests are not compiled. Run `cargo test` for the whole
workspace, as CI does. It passes now in debug and release builds.
- jit_set_named_property_alloc_exit_... had failed since the eight-way store
  IC (bc9aa77): the megamorphic helper handled the store that should promote
  the interpreter cache. The test now adds a property instead.
- Three JIT tests count native entries, but the profitability trials can stop
  native code depending on the machine. They turn the trials off with
  jit_profitability_trials(false), an option without a command line flag.
- The bytecode snapshots were recorded again for obj["name"], which compiles to
  named access since b96da80.
- The interpreter's exec bypass has no frame, so errors lacked the line
  "at exec (<native>)". It now runs the call again with a frame if a value was
  thrown, and is only used if lastIndex is a SMI (no user code runs twice).
- A JIT helper that creates an error and drops it can see a PC of another
  function. The stack trace subtracted it (a panic in debug builds that aborts
  in native code) and now uses offset 0.
- Adding the lengths of two strings overflowed in debug builds.
Tests: core 45/45, integration 179/179.

## Regexp literals in inlined functions (2026-12-29, from jit/perf 2083a88)
fresh_regexp_is_ordinary checks exec, the symbol method and the flag getters of
RegExp.prototype before a plan uses a regexp literal without its object. They used
to be ignored, so overrides had no effect. What it found is dropped at every
collection, on both paths (relocating and BRIMSTONE_JIT_GC_SURVIVE=0).
analyze_inline also expects instructions without operands now.
Tests: core 45/45, integration 181/181 in debug and release; regex_override_correct.js
is new; test262 with the JIT on fails the same tests as before.

## Code IDs start at 1 (2026-12-29)
Inline cache keys combine the code ID with a PC, and the repair after a collection
skips entries with key 0 as free. The first body had ID 0, so an instruction at its
start (typeof) had key 0 and kept the address of a string in the old heap: a crash
once the heap grew. typedarray_sort_correct.js with --min-heap-size 2MB showed it.
Tests: core 45/45, integration 182/182 in debug and release, all micros in all
modes, test262 with the JIT on unchanged.

## Cheaper compilation (2026-12-29)
Port of jit/perf 1754ef0 (APP_GAP.md section 12, whose timings are those of jit/perf).
- jit/x64/assembler.rs replaces dynasm's VecAssembler. It keeps its buffers per
  thread, resolves backward references at once and supports only relative
  references of 1 and 4 bytes. A test compares it with dynasm's.
- Exits are emitted only if something refers to them (is_wanted), after all cold
  blocks and reload stubs. Code that refers to an exit must come before that.
- Tables of the JIT state use zeroed_table: types there need a default value of
  all zero bytes (ZeroDefault). A VM without the JIT no longer pays for them.
- Single runs of the six libraries take 2-10% less time. They are still 2-67%
  slower than in this branch's interpreter; marked is the worst (43 against 71ms).
The crash after a collection that jit/perf fixed in acceeeb does not happen here;
its test is included.
Tests: core 47/47, integration 183/183 in debug and release, all micros in all modes
at thresholds 2, 8 and the default, test262 with the JIT on unchanged.

## Slices are matched in place (2026-12-29)
Substrings can be slices of a longer string here. The JIT helpers for RegExps, literal
search and replace, and split flattened their input first, which copies a slice.
marked matches at the start of what is left of its input, so each step copied the rest:
65MB instead of 15MB, and a collection. TextUnits reads the storage at an offset, and
results come from StringValue::substring, like in the interpreter. Helpers that take a
string must not call flatten on it unless it is a rope (jit_ascii_flat still does, for
number parsing). slice_match_correct.js compares slices with copies.
Also: FxHash for all maps in the code generator, and local labels without scans.
marked against the interpreter: single run +62% to +18%, ten runs +18% to -17%. What is
left is mostly compile time (39M instructions for 50 bodies, 30M for 80 RegExps).
Tests: core 47/47, integration 184/184 in debug and release, all micros in all modes
at thresholds 2, 8 and the default, test262 with the JIT on unchanged.

## Why real programs stay slower than the interpreter (2026-12-29)
Measured with uglify and TypeScript, single runs. No code change came out of it.
- Compiled functions are hardly used: of 0.77M interpreted calls in uglify, 0.7M are
  refused because the profitability trial demoted the callee (112 of 125 trials).
- Lifting that and the gate on nested dispatch runs 6 times as many bytecodes in
  native code and saves 16% (uglify) and 20% (esprima) of the instructions, but hardly
  any time, and acorn and prettier get slower. The trials are right.
- The cause is the work per native entry: 541 instructions in uglify, 1,045 in
  esprima and 826 in TypeScript, against 3,353, 12,685 and 3,751 on jit/perf. In
  uglify 76% of the exits are returns from the function that was entered, so
  most functions are entered one by one. L1 instruction misses eat the savings.
- Chained calls need an entry per call site here (call_table), filled by a helper
  after the callee is resident. On jit/perf any site finds any compiled function by its
  address (chain.rs), callees too short to enter from the interpreter are still
  compiled for callers, and guards that miss stay in native code.
- Pricing admission only on every eighth call saved 2% in TypeScript, but made acorn
  slower.

## Direct calls (2026-12-29)
Port of the direct calls of jit/perf (APP_GAP.md sections 7 and 13).
- vm/jit_bridge/chain.rs has the table, indexed by the address of the function, and
  jit/x64/chain.rs the code of a call site and of the routine that all sites share.
  Constructors still use call_table, by site (emit_chain_construct).
- A site whose callee is small enough to inline misses until it has settled
  (plan_site_settled), because only the call helper records inline plans.
- With chains, nested dispatch enters native code too, the profitability trials are off,
  and the admission threshold is fixed: 64 calls, and 256 after 128 compilations.
  BRIMSTONE_JIT_CHAIN=0 restores the old policy.
- Bodies with inline plans survive collections. mark_heap_ref records each heap address in
  the code; a body with one that is not recorded is evicted (Code::is_movable).
- A property site takes at most 8 new shapes. Writing to running code is very slow.
- Fixed: a collection in the loop of a callback that is inlined into an array builtin
  left the builtin with the old address of its result. Only the stress modes collect there.
Six libraries against the interpreter, ten runs: -18% to -36%, except prettier (+15%).
There the code is larger than the instruction cache can hold: 7.5% fewer instructions,
but 1.7 times the misses.
Tests: core 47/47, integration 185/185 in debug and release, all micros in all modes
at thresholds 2, 8 and the default, and with the chains, the survival of collections or most
of the cache off. test262 with the JIT on has no new failures at thresholds 1, 64 and the
default.

## Smaller code (2026-12-29)
See APP_GAP.md section 14 for sizes and timings.
- jit/x64/shared.rs has the code that all functions share. A routine runs in the frame of
  its caller, and allocates its own home area: the stack above the return address may
  belong to chained calls. A new routine must be in SharedCode::addresses, for the
  persistent cache.
- Data of a named property site (NamedSite) follows the call. The code between the return
  address and the data has a fixed size, which is asserted.
- Reads and stores have one inline cache in the code (EpochSite), with forms for lengths
  and for new inline properties too. It is patched after the code is inserted, and a miss
  goes to the shared walk. Flipping its jumps is gone, and so are the jump fields of
  patch_sites. epoch_imm_offsets must list each address in a form.
- What a call does after a miss is in a cold block. Arithmetic in a loop keeps its own
  slow path.
- realworld.js is 3% slower (mapSetOps and templateLiteral).
Tests: core 48/48, integration 185/185 in debug and release, all micros in all modes at
thresholds 2, 8 and the default, the persistent cache, test262 with the JIT on without new
failures at thresholds 1, 64 and the default. shared_code_correct.js is new.

## Calls that left native code (2026-12-29)
See APP_GAP.md section 15 for the effect.
- An inline cache entry with ACCESSOR_LOCATION has a getter. The shared walk for reads
  jumps to the call routine with it, and the getter returns to code behind the call of
  the walk (NamedSite::GETTER_RETURN). A site cannot do so where it cannot resume.
- The call routine sees through Function.prototype.call and apply (CHAIN_CALL,
  CHAIN_APPLY). Stack traces then lack their lines, as on jit/perf and in V8.
  BRIMSTONE_JIT_CHAIN_CALL=0 keeps them.
- Reads that see too many shapes use GetNamedPropertyCache::read_data_property, which
  neither allocates nor runs code. It returns inherited and missing properties too.
- With chains, every function can be compiled, however short, also when it is only
  called from Rust.
- The interpreter creates arrays for rest parameters with the same new function.
- Fixed: the analysis for inlining read an operand of PopScope, which has none. This
  needed a script that is compiled at once, so it takes a threshold of 1.
Tests: core 48/48, integration 186/186 in debug and release, all micros in all modes at
thresholds 2, 8 and the default, the persistent cache, test262 with the JIT on without new
failures at thresholds 1, 64 and the default. call_through_correct.js is new.
