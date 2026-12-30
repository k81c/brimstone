use super::OpCode;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
use super::{Handle, HeapPtr, VM, Value};
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
use crate::runtime::bytecode::cache::CachedPropertyLocation;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
type RegExpFlagGetters = (usize, Vec<(CachedPropertyLocation, u64, usize)>);

/// Direct-mapped fast path in front of the warmup/rejection hash maps.
///
/// Every call and backedge nominates a JIT entry, so the common cases --
/// still counting toward the threshold, or permanently rejected -- must not
/// pay two hash-map lookups per event. A slot is only a cache of the hash
/// maps' state: on collision the caller falls through to the maps and
/// re-syncs the slot, so eviction can only cause recounting, never a wrong
/// admission. Keys are bytecode addresses, valid until the next moving GC,
/// which clears the table along with the maps.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy, Default)]
struct AdmissionSlot {
    base: usize,
    /// Packed: bytecode offset (32 bits; u32::MAX for function entries,
    /// offset | 1<<31 for return continuations), state (8 bits), and
    /// count (24 bits; cooldowns and thresholds fit easily). Packing
    /// keeps the slot at 16 bytes so the per-backedge Cell copy is two
    /// registers.
    packed: u64,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
impl AdmissionSlot {
    fn new(base: usize, offset: u32, state: u8, count: u32) -> Self {
        Self {
            base,
            packed: u64::from(offset)
                | (u64::from(state) << 32)
                | (u64::from(count.min(0xff_ffff)) << 40),
        }
    }
    fn offset(self) -> u32 {
        self.packed as u32
    }
    fn state(self) -> u8 {
        (self.packed >> 32) as u8
    }
    fn count(self) -> u32 {
        (self.packed >> 40) as u32
    }
    fn set_state(&mut self, state: u8) {
        self.packed = (self.packed & !(0xff << 32)) | (u64::from(state) << 32);
    }
    fn set_count(&mut self, count: u32) {
        self.packed = (self.packed & ((1 << 40) - 1)) | (u64::from(count.min(0xff_ffff)) << 40);
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const ADMISSION_COUNTING: u8 = 1;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const ADMISSION_REJECTED: u8 = 2;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const ADMISSION_READY: u8 = 3;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const ADMISSION_AWAITING_LINK: u8 = 4;
/// Mirror of an entry/return site cooldown: `count` suppressed attempts
/// remain. The site itself is only consulted again once this reaches zero,
/// so a cooling-down loop does not pay a hash-map lookup per backedge.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const ADMISSION_COOLDOWN: u8 = 5;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
const ADMISSION_SLOTS: usize = 8192;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) enum Admission {
    Suppress,
    /// Still counting toward the threshold; must be rechecked per call.
    SuppressCounting,
    /// Remaining suppressed attempts after this one.
    SuppressCooldown(u32),
    Proceed(bool),
    /// The mirrored cooldown just expired. The site's own countdown was
    /// not decremented while the mirror ran, so entry must trust the
    /// mirror and clear the site instead of asking it again.
    ProceedAfterCooldown,
}

/// One JIT inline-cache entry for a GetNamedProperty site, keyed by
/// (code id, bytecode pc) packed into `key`. Generated code reads this
/// layout directly; keep field offsets stable. `proto`/`guard` are zero
/// for own properties. `location` is the cached byte offset with bit 16
/// set for external (named-properties array) storage. Entries hold raw
/// shape/proto/guard addresses (or value bits / small op codes,
/// decoded by location bits), repaired against forwarding pointers
/// on every moving GC and cleared when a target died; stale entries
/// from evicted bodies are harmless because code ids are never reused.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub(super) struct IcEntry {
    pub(super) key: u64,
    pub(super) shape: usize,
    pub(super) proto: usize,
    pub(super) guard: usize,
    pub(super) location: u32,
    pub(super) _pad: u32,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const IC_SLOTS: usize = 8192;

/// One JIT inline-allocation cache entry for an allocation site
/// (NewObject/NewArray/NewClosure/PushLexicalScope/...), keyed by
/// (code id, bytecode pc) packed into `key` like `IcEntry`. Generated
/// code reads this layout directly; keep field offsets stable.
/// `shape` is the shape written into the fresh object's header,
/// `guard` is the executing BytecodeFunction address (same function
/// means same realm, same constants, same operand meaning, so the
/// cached shape/extra are exact for the site), and `extra` is a
/// kind-specific second heap pointer (closure function constant, dense
/// array properties shape, scope names) or zero. `meta` packs the
/// allocation kind in the low byte and the total bump size in bytes
/// above it. Raw addresses: repaired against forwarding pointers on
/// every moving GC, cleared when a target died.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy, Default)]
#[repr(C)]
pub(super) struct AllocEntry {
    pub(super) key: u64,
    pub(super) shape: usize,
    pub(super) guard: usize,
    pub(super) extra: usize,
    pub(super) meta: u32,
    pub(super) _pad: u32,
}

/// `AllocEntry::meta` low-byte allocation kinds.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const ALLOC_KIND_OBJECT: u32 = 1;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const ALLOC_KIND_CLOSURE: u32 = 2;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const ALLOC_KIND_ARRAY: u32 = 3;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const ALLOC_KIND_SCOPE: u32 = 4;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const ALLOC_KIND_DUP_SCOPE: u32 = 5;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const ALLOC_SLOTS: usize = 4096;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) fn alloc_slot(code_id: u64, pc: usize) -> usize {
    let mixed = code_id.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (pc as u64).wrapping_mul(0x85eb_ca6b);
    (mixed ^ (mixed >> 29)) as usize & (ALLOC_SLOTS - 1)
}

/// Chained-call cache for one Construct site, keyed
/// by (caller code id, bytecode pc) packed into `key` like
/// `IcEntry`. Generated code reads the entry directly at a
/// 96-byte stride; keep field offsets stable. On a hit (key,
/// code epoch, closure
/// kind, and callee function identity all match) generated code
/// pushes the callee frame inline -- arguments, receiver, scope,
/// constants, caches -- and jumps to `target`, the callee body's
/// function-entry label, with a hardware return address at the
/// caller's successor. `receiver_bits` is the receiver for a plain
/// Call (undefined when strict, the callee realm's global object
/// when sloppy) and the sloppy-nullish replacement for
/// CallWithReceiver. `meta` packs the callee code id (low 32
/// bits, restored into the helper result so helper fills key to
/// the executing body), num_registers (bits 32..45),
/// num_parameters (bits 45..58), the strict flag (bit 58), and
/// the 2-way group way index (bit 59; sites hash to an even
/// group slot and may fill group+1 for a second callee).
/// `code` pins the callee body: a chained body has no segment
/// owner, so the table holds the Rc, and any overwrite/clear
/// while a segment is active moves it to the graveyard until the
/// outermost segment exits. Raw heap addresses are guarded by
/// `epoch`: every eviction/GC-repair path bumps the code epoch,
/// and repair/invalidate clear the table outright.
///
/// The table is used at Construct sites only; other calls find
/// their callee by function, see `jit_bridge/chain.rs`.
/// Generated code additionally guards new.target identity
/// with the constructor closure, the closure shape
/// (`ctor_shape`), and the prototype value at the cached location
/// (`proto_bits`), then bump-allocates the receiver with
/// `receiver_shape` inline before pushing the frame exactly like
/// a chain call. `construct_meta` packs the receiver byte size
/// (bits 0..16), inline property capacity (bits 16..24), the
/// prototype-location external flag (bit 25), the prototype byte
/// offset (bits 32..48), and the new.target local register index
/// plus one (bits 48..64; zero means the callee never reads
/// new.target).
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[repr(C)]
#[derive(Default)]
pub(super) struct CallEntry {
    pub(super) key: u64,
    pub(super) function: usize,
    pub(super) target: usize,
    pub(super) receiver_bits: u64,
    pub(super) epoch: u64,
    pub(super) bytecode_base: usize,
    pub(super) meta: u64,
    pub(super) code: Option<std::rc::Rc<super::super::jit::Code>>,
    pub(super) receiver_shape: usize,
    pub(super) proto_bits: u64,
    pub(super) ctor_shape: usize,
    pub(super) construct_meta: u64,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const CALL_SLOTS: usize = 4096;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) fn call_slot(code_id: u64, pc: usize) -> usize {
    let mixed = code_id.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (pc as u64).wrapping_mul(0x85eb_ca6b);
    (mixed ^ (mixed >> 29)) as usize & (CALL_SLOTS - 1)
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
/// IcEntry location of a cached builtin operation: function value bits in
/// proto, operation and argument count in guard. Generated code tests bit 23,
/// and bit 22 tells GC repair these apart from IteratorNext entries.
pub(super) const BUILTIN_OP_LOCATION: u32 = 1 << 23 | 1 << 22;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) fn ic_slot(code_id: u64, pc: usize) -> usize {
    let mixed = code_id.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (pc as u64).wrapping_mul(0x85eb_ca6b);
    (mixed ^ (mixed >> 29)) as usize & (IC_SLOTS - 1)
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) enum FunctionWarmup {
    Counting(u32),
    AwaitingLink,
    Rejected,
}

/// One validated linked transition (continuation-linked call IC):
/// call side keyed by (caller code id, call pc, callee bytecode
/// base), return side by (caller bytecode base, return pc, callee
/// code id), both with the code epoch. A repeat transition skips
/// the code-cache hash lookups and LRU touches; every other
/// validation in the resolver still runs. Cleared on GC.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) struct LinkTransition {
    pub(super) key: (u64, u64, usize, u64),
    pub(super) code: std::rc::Rc<super::super::jit::Code>,
    pub(super) target: *const u8,
    pub(super) retry: bool,
    pub(super) generation: u64,
}

/// Calls at a site before its caller is compiled again with the plan of the site.
/// That takes time in proportion to the length of the caller, which more calls have
/// to repay, and meanwhile other sites get plans to include.
/// Four times as many after each time, so that a caller with many sites is not
/// compiled again for every one.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) fn plan_calls(caller_len: usize, recompiles: u32) -> u32 {
    let calls = (caller_len / 8).clamp(PLAN_CALLS_TOGETHER as usize, 512) as u32;
    calls << (2 * recompiles).min(16)
}
/// Misses of a compiled plan that may fill in its guards. Then the site calls the
/// function like any other.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const PLAN_GUARD_FILLS: u32 = 8;
/// Versions of a function that leave out what has not run, after the first one.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const UNUSED_RECOMPILES: u32 = 2;
/// Calls at another site of the same caller before its plan is included.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const PLAN_CALLS_TOGETHER: u32 = 8;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Default)]
pub(super) struct UnusedExits {
    /// Since the last version.
    pub(super) exits: u32,
    pub(super) last_pc: Option<usize>,
    pub(super) recompiles: u32,
}

/// Speculative small-callee inline plan state for one call site,
/// keyed by (caller bytecode base, call pc). `plan: None` records
/// a rejected callee so analysis is not repeated per call. Caller
/// base, callee function address and the plan itself are repaired
/// across a moving GC; if repair fails the plan is dropped and
/// `stale_plan` asks recording to re-analyze (maturity is kept, so
/// no re-warmup either way).
/// One callee function recorded at an inline site. Sites keep
/// up to four entries (polymorphic plans); a fifth distinct
/// callee marks the site megamorphic and recording stops.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) struct InlineEntry {
    pub(super) closure: usize,
    pub(super) count: u32,
    pub(super) plan: Option<std::rc::Rc<super::super::jit::InlinePlan>>,
    /// Helper calls at a mature recursive-plan entry: the plan
    /// missed (e.g. mutual recursion identity guard). Too
    /// many and the plan is dropped for good.
    pub(super) miss_streak: u32,
    /// Plan could not be repaired across GC; re-analyze at the
    /// next recording of this callee.
    pub(super) stale_plan: bool,
    /// This entry's plan is in the currently compiled caller
    /// body (set when an eviction recompiles with it). A mature
    /// site evicts again when a recorded entry not yet compiled
    /// in reaches the admission count.
    pub(super) compiled_in: bool,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) struct InlineSite {
    pub(super) entries: Vec<InlineEntry>,
    pub(super) mature: bool,
    pub(super) megamorphic: bool,
    /// Calls that missed the guards of the plans since they were compiled in. The first
    /// ones fill the guards in.
    pub(super) plan_misses: u32,
}

/// Callback fusion site state, keyed like InlineSite. `plan: None`
/// records a rejected callback so analysis is not repeated.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) struct FusionSite {
    pub(super) method: super::super::jit::FusionMethod,
    pub(super) callback: usize,
    pub(super) count: u32,
    pub(super) plan: Option<std::rc::Rc<super::super::jit::FusionPlan>>,
    pub(super) mature: bool,
    pub(super) stale_plan: bool,
}

/// One dynamic string-key property cache entry: own data property
/// location for (receiver shape, key string content). The key is
/// usually a fresh concat string, so identity cannot key the cache;
/// instead the entry stores the interned name address and hits are
/// validated by comparing the key's code units against the name's.
/// `location` uses the IC encoding (byte offset, bit 16 external).
/// Raw shape/name addresses: repaired on every moving GC,
/// cleared when a target died.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy, Default)]
pub(super) struct StrKeyEntry {
    pub(super) shape: usize,
    pub(super) name: usize,
    pub(super) location: u32,
    pub(super) writable: bool,
    /// Transition entries: adding the property moves the receiver
    /// from `shape` to `new_shape`, storing at `location` (external
    /// form holds the array index). `guard` is the prototype-chain
    /// validity guard's boxed flag address, or 0 for no prototype.
    /// Get paths must ignore transition entries (the property is
    /// absent on `shape`).
    pub(super) new_shape: usize,
    pub(super) guard: usize,
    pub(super) transition: bool,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const STRKEY_SLOTS: usize = 4096;

/// Cached prototype-method location for InlinePlan BuiltinCall
/// identity validation: shape lookup on a prototype is a linear
/// scan, so the helper caches (prototype, shape, location,
/// method bits) per builtin slot and revalidates by shape
/// address plus the current value bits at the location (an
/// override at the same location mismatches the bits; a
/// delete/accessor change changes the shape). Raw addresses:
/// repaired on every moving GC, cleared when a target died.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy, Default)]
pub(super) struct PlanBuiltinCacheEntry {
    pub(super) proto: usize,
    pub(super) shape: usize,
    /// IC location encoding: byte offset, bit 16 external.
    pub(super) location: u32,
    pub(super) method_bits: u64,
    pub(super) runtime_id: u32,
}

/// Canonical short one-byte string cache entry: content bytes plus
/// the flat string built for them. Fresh concat keys (`"k" + i`)
/// otherwise allocate and recompute hash_code on every iteration;
/// string identity is unobservable, so returning the cached object
/// for equal content is exact. Weak raw pointer: repaired on
/// moving GC, cleared when the string died.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy, Default)]
pub(super) struct ShortStringEntry {
    pub(super) flat: Option<HeapPtr<crate::runtime::string_value::FlatString>>,
    pub(super) len: u8,
    pub(super) bytes: [u8; 16],
}
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const SHORT_STRING_SLOTS: usize = 4096;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
/// Types whose default value is all zero bytes.
///
/// # Safety
/// Zero bytes must be a valid value that equals the default.
pub(super) unsafe trait ZeroDefault {}
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe impl ZeroDefault for std::cell::Cell<AdmissionSlot> {}
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe impl ZeroDefault for IcEntry {}
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe impl ZeroDefault for AllocEntry {}
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe impl ZeroDefault for StrKeyEntry {}
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe impl ZeroDefault for ShortStringEntry {}
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
// None is zero for an Rc, which is never null.
unsafe impl ZeroDefault for CallEntry {}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
/// A table of default entries that takes no memory until it is written to. Most
/// programs only use a small part of these tables, and few of the pages.
pub(super) fn zeroed_table<T: ZeroDefault>(len: usize) -> Box<[T]> {
    unsafe { Box::new_zeroed_slice(len).assume_init() }
}

pub(super) struct JitState {
    /// Snapshot of options.jit_stats at VM creation (the opcode-stats
    /// allocation already depends on it); kept here so entry/exit paths
    /// do not chase through the context options per segment.
    pub(super) stats_enabled: bool,
    /// Snapshot of options.jit; weak-table repair is a no-op when
    /// the JIT never ran, so interpreter-only GCs pay nothing.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) enabled: bool,
    /// Snapshot of the options that gate direct linking and adaptive
    /// backoff, so resolve/finish paths do not chase context options.
    pub(super) link_eligible: bool,
    pub(super) adaptive_backoff: bool,
    pub(super) read_tier: Option<crate::common::options::JitReadTier>,
    pub(super) gc_stress: bool,
    pub(super) direct_gc_stress: bool,
    /// Repair weak JIT tables across moving GCs (default) instead
    /// of clearing everything. BRIMSTONE_JIT_GC_SURVIVE=0 restores
    /// the old clear-everything behavior for A/B measurement.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) gc_survive: bool,
    pub(super) stats: super::super::jit::JitStats,
    pub(super) backoff_stats: super::super::jit::JitBackoffStats,
    /// Suppressed-entry count accumulated through shared references in
    /// dispatch hooks; folded into backoff_stats by the accessor so a
    /// cooling-down loop need not round-trip a candidate to try_enter
    /// just to account the statistic.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) suppressed_pending: std::cell::Cell<u64>,
    /// Function native-entry fast-path hits, accumulated through shared
    /// references in dispatch; folded into backoff_stats by the accessor.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) native_entry_hits_pending: std::cell::Cell<u64>,
    /// Builtin-boundary functions (getters/callbacks) suppressed
    /// by a trial demotion or cooldown: eight direct-mapped
    /// (function address, remaining suppressed entries,
    /// admission epoch) countdowns. Dispatch is recreated per
    /// builtin entry, so the countdowns live here; without them
    /// every getter access would pay the admission table and
    /// threshold policy while demoted, and a single entry
    /// thrashes when two short callbacks alternate per element
    /// (map/filter pipelines).
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) suppressed_callbacks: [std::cell::Cell<(usize, u32, u64)>; 8],
    /// Builtin-boundary entry counter for sampled feedback
    /// recording once a callback/getter is proven hot.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) callback_samples: std::cell::Cell<u32>,
    pub(super) opcode_stats: Option<Box<[super::super::jit::JitOpcodeStats; OpCode::ALL.len()]>>,
    pub(super) exit_profiles: Vec<super::super::jit::JitExitProfile>,
    pub(super) activation_exit_profiles: Vec<super::super::jit::JitActivationExitProfile>,
    pub(super) method_call_profiles: Vec<super::super::jit::JitMethodCallProfile>,
    pub(super) next_code_id: u64,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) named_store_helper_depth: usize,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) method_call_depth: usize,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) effectful_depth: usize,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) code_epoch: u64,
    /// Bumped whenever a body is compiled or the cache is cleared, so
    /// dispatch-level admission verdict caches can revalidate cheaply.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) admission_epoch: u64,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) string_units: [Option<HeapPtr<crate::runtime::string_value::FlatString>>; 256],
    /// Cached decimal strings for SMI 0..256 (template interpolation
    /// of indices/ages); weak like string_units, repaired on GC.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) smi_strings: [Option<HeapPtr<crate::runtime::string_value::FlatString>>; 256],
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) code: super::super::code_cache::CodeCache,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) hot: rustc_hash::FxHashMap<(usize, usize), u32>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) function_hot: rustc_hash::FxHashMap<usize, FunctionWarmup>,
    /// BRIMSTONE_JIT_FUNCTION_THRESHOLD override: 0 disables
    /// function entry, any other value is a fixed call threshold,
    /// and u32::MAX (the default, unset) selects the feedback
    /// work-weighted policy in `function_admission_threshold`.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) function_threshold: u32,
    /// Compile funding (survey item 16): a token bucket spent by
    /// every compilation attempt and refilled by native work, so
    /// a cold phase compiling many distinct bodies raises the
    /// admission bar instead of paying full compile cost for
    /// bodies that may never run enough to recover it.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) compile_credit: i32,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) native_work_since_credit: u64,
    /// Calibrated interpreter cost model for profitability
    /// trials: EMA of TSC ticks per dispatched instruction,
    /// sampled at dispatch safepoints (clamped, since elapsed
    /// time there also charges helpers and native segments).
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) interp_ticks_per_instr: u32,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) interp_tick_last: u64,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    short_osr_streak: u8,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) function_cached_only: bool,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) direct_link: bool,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) link_short_functions: bool,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) auto_link: bool,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    admission: Box<[std::cell::Cell<AdmissionSlot>]>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) ic_table: Box<[IcEntry]>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) regexp_programs: super::jit_bridge::regexp_native::Programs,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) alloc_table: Box<[AllocEntry]>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) call_table: Box<[CallEntry]>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) chain: super::jit_bridge::chain::ChainState,
    /// Callee bodies unpinned from the call table while a segment
    /// was active: a chained activation may still be executing (or
    /// returning into) one, so the Rc is only dropped when the
    /// outermost segment exits.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) call_graveyard: Vec<std::rc::Rc<super::super::jit::Code>>,
    /// Native segments currently executing (try_jit nesting).
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) active_segments: u32,
    /// Chain calls taken, incremented by generated code; folded
    /// into backoff_stats by the accessor.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) chain_calls: u64,
    /// P1: native chained returns (generated-code increment,
    /// emitted only when BRIMSTONE_JIT_P1 is set).
    pub(super) chain_returns: u64,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) link_call_cache: Option<LinkTransition>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) link_return_cache: Option<LinkTransition>,
    /// Last linked segment whose backoff bookkeeping was recorded,
    /// per class (entry / return continuation): recording the same
    /// segment again is idempotent for record_link and only feeds
    /// a short-exit cooldown for record_return, which a validated
    /// linked transition should not accrue.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) link_recorded_entry: Option<(u64, usize, u64)>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) link_recorded_return: Option<(u64, usize, u64)>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) inline_sites: rustc_hash::FxHashMap<(usize, usize), InlineSite>,
    /// Last call site recorded with no inline plan
    /// (caller bytecode base, pc, callee function): repeat
    /// calls there skip the site hashmap lookup in
    /// record_inline_site. Planless is stable for a given
    /// callee/argc, and the count it skips only feeds plan
    /// maturation. Repaired on GC like the sites themselves.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) last_planless_inline_site: Option<(usize, usize, usize)>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fusion_sites: rustc_hash::FxHashMap<(usize, usize), FusionSite>,
    /// Whole-cache invalidations performed to install matured
    /// inline plans; capped so plan churn cannot thrash the cache.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) inline_invalidations: u32,
    /// Counts what `may_fill_ic` was asked.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    ic_fills: u32,
    /// How native code ended that `VM::enter_native` ran, for the dispatch loop that it
    /// starts next.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) left_native:
        Option<crate::runtime::EvalResult<super::jit_bridge::JitDispatchOutcome>>,
    /// Times a function, by its bytecode, was compiled again to install or drop a plan.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) plan_recompiles: rustc_hash::FxHashMap<usize, u32>,
    /// Exits of functions, by their bytecode, at blocks that their code leaves out, and
    /// how often that led to another version.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) unused_exits: rustc_hash::FxHashMap<usize, UnusedExits>,
    /// Code ids evicted for plan maturation: in-flight segments
    /// of these bodies must not resume natively after a helper
    /// (they would finish in the old body and the plan would
    /// never install), but every other body's epoch-keyed state
    /// stays valid. Bounded by the maturation cap; cleared on
    /// GC repair/invalidate with the epoch bump.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) plan_invalidated: rustc_hash::FxHashSet<u64>,
    /// Functions (by bytecode base) with a loop over a typed array. They are
    /// compiled without the dense array assumption of the loop cache.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) typed_array_loops: rustc_hash::FxHashSet<usize>,
    /// Functions compiled without keeping slots of a loop in registers, because their
    /// types there change.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) uncached_loops: rustc_hash::FxHashSet<usize>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) strkey_table: Box<[StrKeyEntry]>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) plan_builtin_cache: [PlanBuiltinCacheEntry; 32],
    /// Shape of RegExp.prototype when it had the builtin flag getters, with the
    /// location, accessor and function of each. Cleared on GC.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) regexp_flag_getters: Option<RegExpFlagGetters>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) short_strings: Box<[ShortStringEntry]>,
}

impl JitState {
    pub(super) fn new(options: &crate::common::options::Options) -> Self {
        let stats_enabled = options.jit_stats;
        #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
        let link = std::env::var("BRIMSTONE_JIT_DIRECT_LINK").unwrap_or_default();
        #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
        let direct_link = matches!(link.as_str(), "1" | "wide" | "auto");
        Self {
            stats_enabled,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            enabled: options.jit,
            link_eligible: options.jit_read_tier.is_none()
                && !options.jit_gc_stress
                && !options.jit_direct_gc_stress,
            adaptive_backoff: options.jit_adaptive_backoff,
            read_tier: options.jit_read_tier,
            gc_stress: options.jit_gc_stress,
            direct_gc_stress: options.jit_direct_gc_stress,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            gc_survive: std::env::var("BRIMSTONE_JIT_GC_SURVIVE")
                .map(|value| value != "0")
                .unwrap_or(true),
            stats: super::super::jit::JitStats::default(),
            backoff_stats: Default::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            suppressed_pending: std::cell::Cell::new(0),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            native_entry_hits_pending: std::cell::Cell::new(0),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            suppressed_callbacks: [const { std::cell::Cell::new((0, 0, 0)) }; 8],
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            callback_samples: std::cell::Cell::new(0),
            opcode_stats: stats_enabled.then(|| Box::new([Default::default(); OpCode::ALL.len()])),
            exit_profiles: Vec::new(),
            activation_exit_profiles: Vec::new(),
            method_call_profiles: Vec::new(),
            // Keys of inline caches combine this with a PC, and 0 means a free entry.
            next_code_id: 1,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            named_store_helper_depth: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            method_call_depth: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            effectful_depth: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            code_epoch: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            admission_epoch: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            string_units: [None; 256],
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            smi_strings: [None; 256],
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            code: super::super::code_cache::CodeCache::new(direct_link, link == "auto"),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            hot: rustc_hash::FxHashMap::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            function_hot: rustc_hash::FxHashMap::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            function_threshold: std::env::var("BRIMSTONE_JIT_FUNCTION_THRESHOLD")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(u32::MAX),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            compile_credit: 48,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            native_work_since_credit: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            // Zero means that trials are not judged, see Backoff::enter.
            // Chained calls make the cost of an entry depend on the state of the callees,
            // which are mostly not compiled yet when an entry is tried.
            interp_ticks_per_instr: if options.jit_profitability_trials
                && !super::super::jit::chain_enabled()
            {
                32
            } else {
                0
            },
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            interp_tick_last: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            short_osr_streak: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            function_cached_only: std::env::var("BRIMSTONE_JIT_FUNCTION_CACHED_ONLY")
                .is_ok_and(|value| value == "1"),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            direct_link,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            link_short_functions: link == "wide",
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            auto_link: link == "auto",
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            admission: zeroed_table(ADMISSION_SLOTS),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            ic_table: zeroed_table(IC_SLOTS),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            regexp_programs: Default::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            alloc_table: zeroed_table(ALLOC_SLOTS),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            call_table: zeroed_table(CALL_SLOTS),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            chain: super::jit_bridge::chain::ChainState::new(options.jit),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            call_graveyard: Vec::new(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            active_segments: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            chain_calls: 0,
            chain_returns: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            link_call_cache: None,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            link_return_cache: None,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            link_recorded_entry: None,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            link_recorded_return: None,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            inline_sites: rustc_hash::FxHashMap::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            last_planless_inline_site: None,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            fusion_sites: rustc_hash::FxHashMap::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            inline_invalidations: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            ic_fills: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            left_native: None,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            plan_recompiles: Default::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            unused_exits: Default::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            plan_invalidated: rustc_hash::FxHashSet::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            typed_array_loops: rustc_hash::FxHashSet::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            uncached_loops: rustc_hash::FxHashSet::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            strkey_table: zeroed_table(STRKEY_SLOTS),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            plan_builtin_cache: [PlanBuiltinCacheEntry::default(); 32],
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            regexp_flag_getters: None,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            short_strings: zeroed_table(SHORT_STRING_SLOTS),
        }
    }

    // A stream of short-lived functions can compile a whole body for
    // just a few iterations. Delay new OSR sites during such a burst.
    // Ready entries and function admission are independent of this count.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn observe_osr_start(&mut self, short_return: bool) {
        self.short_osr_streak = if short_return {
            self.short_osr_streak.saturating_add(1)
        } else {
            0
        };
    }

    // Remember rejections until the function dies or the bounded
    // warmup table is cleared; admission survives moving GCs.
    // Rejecting one PC must not block a different entry into the same body.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn reject_entry(&mut self, bytes: &[u8], offset: usize, is_function: bool) {
        let base = bytes.as_ptr().addr();
        self.admission_record(
            base,
            if is_function { u32::MAX } else { offset as u32 },
            ADMISSION_REJECTED,
            0,
        );
        if is_function {
            self.function_hot.insert(base, FunctionWarmup::Rejected);
            self.stats.rejected_functions += 1;
        } else {
            self.hot.insert((base, offset), u32::MAX);
            self.stats.rejected_compilations += 1;
            if let Some(stats) = &mut self.opcode_stats {
                let opcode =
                    super::super::instruction::decode_width_and_opcode_at_index(bytes, offset)
                        .opcode;
                stats[opcode as usize].rejected_compilations += 1;
            }
        }
    }

    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    fn admission_slot(base: usize, offset: u32) -> usize {
        let mixed = (base >> 3) ^ (offset as usize).wrapping_mul(0x9e37_79b9);
        (mixed ^ (mixed >> 13)) & (ADMISSION_SLOTS - 1)
    }

    /// Fast admission check: suppress this entry without touching the hash
    /// maps, or proceed; `ready` means the threshold is already met and
    /// warmup counting can be skipped. Cooldown suppression is reported
    /// separately because backoff statistics count those attempts.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    #[inline]
    pub(super) fn admission_check(
        &self,
        base: usize,
        offset: u32,
        threshold: u32,
        auto_short: bool,
    ) -> Admission {
        self.admission_check_seeded(base, offset, threshold, auto_short, 0)
    }

    /// Like `admission_check`, but a slot that was evicted by a
    /// collision (or never created) starts counting from `seed`
    /// -- the function's feedback warmup count -- instead of
    /// zero, so admission progress survives slot collisions and
    /// entries that bypassed dispatch (builtin callbacks counted
    /// in feedback before they were ever nominated).
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    #[inline]
    pub(super) fn admission_check_seeded(
        &self,
        base: usize,
        offset: u32,
        threshold: u32,
        auto_short: bool,
        seed: u32,
    ) -> Admission {
        let cell = &self.admission[Self::admission_slot(base, offset)];
        let mut slot = cell.get();
        if slot.base != base || slot.offset() != offset {
            if seed == 0 {
                return Admission::Proceed(false);
            }
            slot = AdmissionSlot::new(
                base,
                offset,
                ADMISSION_COUNTING,
                seed.min(threshold.saturating_sub(1)),
            );
        }
        let verdict = match slot.state() {
            ADMISSION_REJECTED => Admission::Suppress,
            ADMISSION_AWAITING_LINK => {
                if auto_short {
                    slot.set_state(ADMISSION_READY);
                    Admission::Proceed(true)
                } else {
                    Admission::Suppress
                }
            }
            ADMISSION_READY => Admission::Proceed(true),
            ADMISSION_COOLDOWN => {
                if slot.count() == 0 {
                    slot.set_state(ADMISSION_READY);
                    Admission::ProceedAfterCooldown
                } else {
                    slot.set_count(slot.count() - 1);
                    Admission::SuppressCooldown(slot.count())
                }
            }
            ADMISSION_COUNTING => {
                // The feedback seed can run ahead of the slot when
                // entries bypassed dispatch; never count backwards.
                slot.set_count(slot.count().saturating_add(1).max(seed));
                if slot.count() < threshold {
                    Admission::SuppressCounting
                } else {
                    slot.set_state(ADMISSION_READY);
                    Admission::Proceed(true)
                }
            }
            _ => Admission::Proceed(false),
        };
        cell.set(slot);
        verdict
    }

    /// Work-weighted function admission (items 13+16). A compile
    /// costs tens of microseconds regardless of body size, while
    /// the saving per call scales with the work the body does, so
    /// the threshold is denominated in estimated executed
    /// bytecodes (calls x body size), not calls: a 20-bytecode
    /// body needs hundreds of calls to fund its compile, a
    /// 200-bytecode body tens. Feedback adjusts the price: a
    /// stable numeric signature halves it (guards will hold), a
    /// varying argc / non-numeric argument classes / varying
    /// receiver shape doubles it, an unpredictable sampled branch
    /// mix raises it by half. Recompiles after cache eviction
    /// must re-earn funding far past the call count at the last
    /// compile (16x the ordinary threshold after the first
    /// eviction, doubling per further compile): an evicted body
    /// proved the cache cannot hold the working set, so buying
    /// it back cheaply just evicts another body and thrashes
    /// (Web Tooling Benchmark typescript compiled 60k bodies
    /// into a 256-entry cache when re-earn cost only ~2-32x a
    /// 16-64 call threshold and the resident check trusted the
    /// saturating bloom filter). A drained compile credit
    /// bucket defers first compiles 8x; very hot functions still
    /// compile and their native work refills the bucket. The
    /// result is a call count compared against the feedback
    /// warmup counter. `resident` must be exact, not a bloom
    /// hint, or re-earn is silently skipped once the filter
    /// saturates.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn function_admission_threshold(
        &self,
        feedback: super::super::function::FunctionFeedback,
        bytecode_len: usize,
        resident: bool,
    ) -> u32 {
        if self.function_threshold != u32::MAX {
            return self.function_threshold;
        }
        let mut threshold = if super::super::jit::chain_enabled() {
            // With chained calls, any compiled function is worth more the more others
            // are, so only the cost of compiling counts. A large program has many
            // functions that are never called again.
            self.chained_threshold()
        } else {
            self.estimated_admission_threshold(feedback, bytecode_len)
        };
        // Re-earn funding only when the compiled body is gone
        // (evicted); a resident body that survived GC must not
        // re-warmup just because the admission slot was cleared.
        // With chained calls, a body that a collection evicted is
        // missed by all its callers, so only a full cache counts.
        if feedback.compiles() > 0
            && !resident
            && (self.stats.cache_evictions > 0 || !super::super::jit::chain_enabled())
        {
            let first = if super::super::jit::chain_enabled() {
                1
            } else {
                3
            };
            let shift = (feedback.compiles() + first).min(10);
            let reearn = feedback
                .calls_at_compile()
                .saturating_add(threshold << shift);
            threshold = threshold.max(reearn);
        }
        threshold
    }

    /// Calls after which the expected native work pays for compiling a function.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    fn estimated_admission_threshold(
        &self,
        feedback: super::super::function::FunctionFeedback,
        bytecode_len: usize,
    ) -> u32 {
        // Estimated instructions executed per call: bytecode is
        // roughly five bytes per instruction and a straight-line
        // body executes most of them; branches execute a subset,
        // which the branch adjustment below partly prices.
        let work_per_call = (bytecode_len / 5).clamp(4, 512) as u32;
        // Large-program watermark: once hundreds of bodies exist,
        // the program is bundle-shaped (many distinct functions,
        // few cycles each) and eager function entry loses to the
        // interpreter (entry/trial churn, ~90% trial demotions on
        // Web Tooling workloads); price admission 16x there while
        // small hot programs keep the eager threshold. 32x was
        // measured neutral on top of 16x.
        let large_program = self.stats.compilations >= 128;
        let mut work = if large_program { 16_384u32 } else { 1_024u32 };
        if feedback.signature_stable() {
            work /= 2;
        } else if feedback.argc_varying() || !feedback.args_numeric() || feedback.receiver_varying()
        {
            work *= 2;
        }
        let taken = feedback.branch_taken();
        let not_taken = feedback.branch_not_taken();
        if taken >= 8 && not_taken >= 8 {
            work = work * 3 / 2;
        }
        let mut threshold = (work / work_per_call).clamp(16, if large_program { 1024 } else { 64 });
        // The credit multiplier applies after the cap: a drained
        // bucket must actually defer cold compiles past the
        // ordinary threshold, not merely reach the same cap.
        // 8x (128-512 calls) still admits genuinely hot
        // functions, whose native work refills the bucket;
        // doubling alone let cold phases keep compiling.
        if self.compile_credit == 0 && feedback.compiles() == 0 {
            threshold *= 8;
        }
        threshold
    }

    /// Whether a function has not been called often enough to be compiled for the first
    /// time. Its other state does not matter until then.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn is_warming_up(&self, feedback: super::super::function::FunctionFeedback) -> bool {
        let threshold = if self.function_threshold == u32::MAX {
            self.chained_threshold()
        } else {
            self.function_threshold
        };
        threshold >= 64
            && super::super::jit::chain_enabled()
            && feedback.compiles() == 0
            && feedback.calls() < threshold
    }

    /// Whether to add an entry for a site that sees many shapes. Once its ways are
    /// taken, most of the entries would be replaced before they are used.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn may_fill_ic(&mut self, code_id: u64, pc: usize) -> bool {
        let base = ic_slot(code_id, pc) & !7;
        self.ic_fills = self.ic_fills.wrapping_add(1);
        self.ic_fills & 7 == 0 || self.ic_table[base..base + 8].iter().any(|way| way.key == 0)
    }

    /// Calls before a function is compiled for the first time.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    #[inline]
    fn chained_threshold(&self) -> u32 {
        if self.stats.compilations >= 128 {
            256
        } else {
            64
        }
    }

    /// Exact residency for re-earn pricing. The bloom filter is
    /// only a negative hint: in a large program it saturates and
    /// reports every evicted body as resident, which used to
    /// skip re-earn entirely. The hash lookup is paid only for
    /// previously compiled functions that reach admission
    /// pricing (resident hot bodies take the native-entry /
    /// last-callee fast paths before this).
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    #[inline]
    pub(super) fn body_resident(
        &self,
        feedback: super::super::function::FunctionFeedback,
        base: usize,
    ) -> bool {
        feedback.compiles() > 0
            && self.code.may_enter_function(base)
            && self.code.contains_key(&base)
    }

    /// Work-weighted OSR admission: the same funding argument
    /// with loop-body size as the per-backedge work estimate, so
    /// a large loop body compiles after a few backedges and a
    /// tiny loop at the 32-backedge cap, and a drained compile
    /// credit bucket defers cold loops well past it.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn osr_admission_threshold(&self, loop_body_bytes: usize) -> u32 {
        let work_per_backedge = (loop_body_bytes / 5).clamp(4, 512) as u32;
        let mut threshold = (1_024 / work_per_backedge).clamp(16, 32);
        if self.compile_credit == 0 {
            threshold *= 2;
        }
        // Burst of short OSR bodies (perf 987c2ced): defer new sites.
        if self.short_osr_streak >= 8 {
            threshold *= 4;
        }
        threshold
    }

    /// Generated code and its helpers go through these tables all the time, in no order.
    /// They need more small pages than the processor has entries for.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub(super) fn use_huge_pages(&self) {
        fn bytes<T>(table: &[T]) -> &[u8] {
            unsafe {
                std::slice::from_raw_parts(table.as_ptr().cast(), std::mem::size_of_val(table))
            }
        }
        super::super::jit::use_huge_pages(&[
            bytes(&self.admission),
            bytes(&self.ic_table),
            bytes(&self.alloc_table),
            bytes(&self.call_table),
            bytes(&self.strkey_table),
            bytes(&self.short_strings),
            self.chain.table_bytes(),
        ]);
    }

    /// Spend one compile credit; called on every compilation
    /// attempt, successful or rejected, since both pay the
    /// analysis cost the funding model prices.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn spend_compile_credit(&mut self) {
        self.compile_credit = self.compile_credit.saturating_sub(1).max(0);
    }

    /// Refill compile credit from executed native work: one
    /// credit per million native bytecodes, capped, so sustained
    /// hot execution funds further compiles while a cold phase
    /// that only compiles and barely runs drains the bucket.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn earn_compile_credit(&mut self, completed: u32) {
        self.native_work_since_credit += u64::from(completed);
        if self.native_work_since_credit >= 1_000_000 {
            let earned = (self.native_work_since_credit / 1_000_000) as i32;
            self.native_work_since_credit %= 1_000_000;
            self.compile_credit = (self.compile_credit + earned).min(96);
        }
    }

    /// Sample interpreter cost at a dispatch safepoint:
    /// `instructions` dispatched since the last sample. The
    /// elapsed ticks also charge helper, builtin, GC, and
    /// native-segment time between safepoints, so the sample is
    /// clamped and smoothed; it only has to separate clear
    /// native wins from clear losses.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn sample_interp_cost(&mut self, instructions: u64) {
        let now = unsafe { core::arch::x86_64::_rdtsc() };
        if self.interp_tick_last != 0 && instructions > 0 {
            let sample =
                (now.wrapping_sub(self.interp_tick_last) / instructions).clamp(8, 40) as u32;
            if self.interp_ticks_per_instr != 0 {
                self.interp_ticks_per_instr = (self.interp_ticks_per_instr * 7 + sample) / 8;
            }
        }
        self.interp_tick_last = now;
    }

    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    #[inline]
    pub(super) fn admission_record(&self, base: usize, offset: u32, state: u8, count: u32) {
        self.admission[Self::admission_slot(base, offset)]
            .set(AdmissionSlot::new(base, offset, state, count));
    }

    /// A cached body was evicted; its entries must warm up again. Rare, so
    /// scan the whole table instead of tracking every offset for the base.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn admission_clear_base(&mut self, base: usize) {
        for slot in self.admission.iter() {
            if slot.get().base == base {
                slot.set(AdmissionSlot::default());
            }
        }
    }

    /// A plan just matured (or was dropped) at a call site in the
    /// caller at `base`: evict only that body so its next entry
    /// recompiles with the plan expanded. Admission stays READY
    /// and every other body/IC/warmup state survives.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn evict_caller_for_plan(&mut self, base: usize) {
        // Other plans of the body come along, to not compile it again for each.
        for ((site_base, _), site) in &mut self.inline_sites {
            if *site_base != base {
                continue;
            }
            site.plan_misses = 0;
            let is_ready =
                |entry: &InlineEntry| entry.plan.is_some() && entry.count >= PLAN_CALLS_TOGETHER;
            if site.mature || site.entries.iter().any(is_ready) {
                site.mature = true;
                for entry in &mut site.entries {
                    entry.compiled_in = entry.plan.is_some();
                }
            }
        }
        self.evict_body(base);
        self.inline_invalidations += 1;
        *self.plan_recompiles.entry(base).or_default() += 1;
    }

    /// Whether to leave out what has not run when the function at `base` is compiled.
    /// Some instructions look as if they never ran, so this ends at some point.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn skips_unused(&self, base: usize) -> bool {
        self.unused_exits
            .get(&base)
            .is_none_or(|state| state.recompiles < UNUSED_RECOMPILES)
    }

    /// Whether the call site at `pc` in the function at `base` no longer waits for
    /// an inline plan.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn plan_site_settled(&self, base: usize, pc: usize) -> bool {
        let site = self.inline_sites.get(&(base, pc));
        if let Some(site) = site
            && site.mature
        {
            // Only the helper that records calls fills the guards in.
            return site.entries.iter().all(|entry| {
                entry.plan.as_ref().is_none_or(|plan| {
                    plan.this_prop_names.is_empty() && plan.arg_prop_names.is_empty()
                })
            });
        }
        if self.inline_invalidations >= 512 {
            return true;
        }
        match site {
            Some(site) => {
                site.megamorphic
                    || !site.entries.is_empty()
                        && site
                            .entries
                            .iter()
                            .all(|entry| entry.plan.is_none() && !entry.stale_plan)
            }
            None => self.inline_sites.len() >= 1024,
        }
    }

    /// Evict one body whose assumptions changed, so that its next entry
    /// recompiles.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn evict_body(&mut self, base: usize) {
        if let Some(id) = self.code.code_id_of(&base) {
            self.plan_invalidated.insert(id);
        }
        self.code.evict(base);
        self.chain.forget(base);
        // Localized invalidation (validity-cell style): no epoch
        // bump, no whole-table clear. An in-flight segment holds
        // its Rc<Code>, so finishing in the evicted body is
        // correct (plans are guarded optimizations); the next
        // entry recompiles with the plan. Only chain entries
        // targeting this body as callee are retired, or a
        // chain-called caller would keep executing the pinned
        // old body and never recompile. Native entries and
        // admission verdicts for other bodies stay valid. This
        // is what makes raising the inline/fusion site caps
        // (128 -> 1024, maturations 32 -> 512) affordable: the
        // previous whole-cache invalidation per maturation cost
        // more than the plans earned at bundle scale.
        for slot in 0..self.call_table.len() {
            if self.call_table[slot].bytecode_base == base {
                self.retire_call_entry(slot);
            }
        }
        self.link_call_cache = None;
        self.link_return_cache = None;
        self.link_recorded_entry = None;
        self.link_recorded_return = None;
    }

    /// Moving-GC weak-table repair, called by the collector after
    /// every live item has moved and forwarding pointers are still
    /// readable. `resolve` maps a heap-item start address to its
    /// current address, or `None` when collected.
    ///
    /// Identity model: tables stay keyed by address, but every key
    /// and embedded address is rewritten through the forwarding
    /// pointer in the same collection that moved it, and entries
    /// whose target died are dropped -- so no stale address can
    /// survive into the next epoch and address reuse cannot
    /// false-hit. Compiled bodies survive if all their heap
    /// addresses are recorded, and are repaired in place; others are
    /// evicted and recompile on next entry from repaired plans
    /// with admission intact, so neither re-warmup nor plan
    /// re-recording is paid after a GC. The code/admission epochs
    /// still bump: in-flight segments must not resume on pre-GC
    /// assumptions, and dispatch verdict caches revalidate.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn repair_for_gc(
        &mut self,
        resolve: &dyn Fn(usize) -> Option<usize>,
        is_heap: &dyn Fn(usize) -> bool,
    ) {
        if !self.enabled {
            return;
        }
        self.regexp_programs.forget_addresses();
        if !self.gc_survive {
            self.invalidate_for_gc();
            return;
        }
        self.stats.gc_repairs += 1;
        let base_offset = super::super::function::BytecodeFunction::BYTECODE_DATA_OFFSET;
        let resolve_base = |base: usize| {
            base.checked_sub(base_offset)
                .and_then(resolve)
                .map(|addr| addr + base_offset)
        };

        let (survived, evicted) = self.code.repair_for_gc(&resolve_base, resolve, is_heap);
        self.stats.gc_bodies_survived += survived;
        self.stats.gc_bodies_evicted += evicted;
        self.chain.stop_segments();
        self.chain
            .repair_for_gc(resolve, |base| self.code.contains_key(&base));

        // Warmup/admission: rekey by forwarded function, drop dead.
        self.hot = std::mem::take(&mut self.hot)
            .into_iter()
            .filter_map(|((base, offset), count)| {
                resolve_base(base).map(|base| ((base, offset), count))
            })
            .collect();
        self.function_hot = std::mem::take(&mut self.function_hot)
            .into_iter()
            .filter_map(|(base, warmup)| resolve_base(base).map(|base| (base, warmup)))
            .collect();
        self.plan_recompiles = std::mem::take(&mut self.plan_recompiles)
            .into_iter()
            .filter_map(|(base, count)| Some((resolve_base(base)?, count)))
            .collect();
        self.unused_exits = std::mem::take(&mut self.unused_exits)
            .into_iter()
            .filter_map(|(base, state)| Some((resolve_base(base)?, state)))
            .collect();
        self.uncached_loops = std::mem::take(&mut self.uncached_loops)
            .into_iter()
            .filter_map(resolve_base)
            .collect();
        self.typed_array_loops = std::mem::take(&mut self.typed_array_loops)
            .into_iter()
            .filter_map(resolve_base)
            .collect();
        for slot in self.admission.iter() {
            let mut entry = slot.get();
            if entry.base != 0 {
                match resolve_base(entry.base) {
                    Some(base) => entry.base = base,
                    None => entry = AdmissionSlot::default(),
                }
                slot.set(entry);
            }
        }

        // Inline caches, decoded by location bits (see IcEntry
        // fills in jit_bridge): builtin entries carry value bits
        // in `proto` and a small op code in `guard`; named entries
        // carry shape/proto-or-new-shape/guard addresses. Unknown
        // shapes are cleared rather than guessed at.
        for entry in self.ic_table.iter_mut() {
            if entry.key == 0 {
                continue;
            }
            if !repair_ic_entry(entry, resolve) {
                *entry = IcEntry::default();
            }
        }
        // Inline-allocation entries: shape, guard function, and the
        // kind-specific extra pointer all move with their targets.
        for entry in self.alloc_table.iter_mut() {
            if entry.key == 0 {
                continue;
            }
            let repaired = (|| {
                entry.shape = resolve(entry.shape)?;
                entry.guard = resolve(entry.guard)?;
                if entry.extra != 0 {
                    entry.extra = resolve(entry.extra)?;
                }
                Some(())
            })();
            if repaired.is_none() {
                *entry = AllocEntry::default();
            }
        }
        for entry in self.strkey_table.iter_mut() {
            if entry.shape == 0 {
                continue;
            }
            let repaired = (|| {
                entry.shape = resolve(entry.shape)?;
                entry.name = resolve(entry.name)?;
                if entry.new_shape != 0 {
                    entry.new_shape = resolve(entry.new_shape)?;
                }
                if entry.guard != 0 {
                    entry.guard = resolve(entry.guard)?;
                }
                Some(())
            })();
            if repaired.is_none() {
                *entry = StrKeyEntry::default();
            }
        }
        self.regexp_flag_getters = None;
        for entry in self.plan_builtin_cache.iter_mut() {
            if entry.proto == 0 {
                continue;
            }
            let repaired = (|| {
                entry.proto = resolve(entry.proto)?;
                entry.shape = resolve(entry.shape)?;
                entry.method_bits =
                    super::super::jit::repair_value_bits(entry.method_bits, resolve)?;
                Some(())
            })();
            if repaired.is_none() {
                *entry = PlanBuiltinCacheEntry::default();
            }
        }
        for entry in self.short_strings.iter_mut() {
            if let Some(flat) = entry.flat {
                entry.flat =
                    resolve(flat.as_ptr().addr()).map(|addr| HeapPtr::from_ptr(addr as *mut _));
                if entry.flat.is_none() {
                    *entry = ShortStringEntry::default();
                }
            }
        }
        for table in [&mut self.string_units, &mut self.smi_strings] {
            for slot in table.iter_mut() {
                if let Some(flat) = *slot {
                    *slot =
                        resolve(flat.as_ptr().addr()).map(|addr| HeapPtr::from_ptr(addr as *mut _));
                }
            }
        }

        // Inline/fusion sites: rekey caller, repair callee
        // identity and plan; a plan that cannot be repaired is
        // dropped with maturity kept and re-analyzed at the next
        // recording.
        self.inline_sites = std::mem::take(&mut self.inline_sites)
            .into_iter()
            .filter_map(|((base, pc), mut site)| {
                let base = resolve_base(base)?;
                for entry in &mut site.entries {
                    entry.closure = resolve(entry.closure)?;
                    if let Some(plan) = &mut entry.plan {
                        let repaired = std::rc::Rc::get_mut(plan)
                            .is_some_and(|plan| plan.repair_for_gc(resolve));
                        if repaired {
                            self.stats.gc_plans_repaired += 1;
                        } else {
                            entry.plan = None;
                            entry.stale_plan = true;
                            entry.compiled_in = false;
                        }
                    }
                }
                Some(((base, pc), site))
            })
            .collect();
        self.fusion_sites = std::mem::take(&mut self.fusion_sites)
            .into_iter()
            .filter_map(|((base, pc), mut site)| {
                let base = resolve_base(base)?;
                site.callback = resolve(site.callback)?;
                if let Some(plan) = &mut site.plan {
                    let repaired =
                        std::rc::Rc::get_mut(plan).is_some_and(|plan| plan.repair_for_gc(resolve));
                    if repaired {
                        self.stats.gc_plans_repaired += 1;
                    } else {
                        site.plan = None;
                        site.stale_plan = true;
                    }
                }
                Some(((base, pc), site))
            })
            .collect();
        self.last_planless_inline_site = self
            .last_planless_inline_site
            .and_then(|(base, pc, closure)| Some((resolve_base(base)?, pc, resolve(closure)?)));

        self.link_call_cache = None;
        self.link_return_cache = None;
        self.link_recorded_entry = None;
        self.link_recorded_return = None;
        // Chain entries hold raw function/receiver addresses and a
        // native target; the epoch bump alone would miss them, but
        // clearing also releases the pinned callee bodies.
        self.clear_call_table();
        self.plan_invalidated.clear();
        self.code_epoch = self.code_epoch.wrapping_add(1);
        self.admission_epoch = self.admission_epoch.wrapping_add(1);
    }

    /// Drop every chain-call entry, moving pinned callee bodies to
    /// the graveyard while a segment is active (a chained
    /// activation may still execute or return into one).
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn clear_call_table(&mut self) {
        for entry in self.call_table.iter_mut() {
            if entry.key != 0 {
                if self.active_segments > 0
                    && let Some(code) = entry.code.take()
                {
                    self.call_graveyard.push(code);
                }
                *entry = CallEntry::default();
            }
        }
    }

    /// Unpin one chain-call entry (fill overwrite, guard-exit
    /// clear), with the same graveyard rule as clear_call_table.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn retire_call_entry(&mut self, slot: usize) {
        let entry = &mut self.call_table[slot];
        if entry.key != 0 {
            if self.active_segments > 0
                && let Some(code) = entry.code.take()
            {
                self.call_graveyard.push(code);
            }
            *entry = CallEntry::default();
        }
    }

    /// Old clear-everything behavior, kept behind
    /// BRIMSTONE_JIT_GC_SURVIVE=0 for A/B measurement.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    fn invalidate_for_gc(&mut self) {
        self.short_osr_streak = 0;
        self.code.clear(&mut self.stats);
        self.chain.stop_segments();
        self.chain.clear();
        self.hot.clear();
        self.function_hot.clear();
        for slot in self.admission.iter() {
            slot.set(AdmissionSlot::default());
        }
        self.ic_table.fill(IcEntry::default());
        self.alloc_table.fill(AllocEntry::default());
        self.clear_call_table();
        self.link_call_cache = None;
        self.link_return_cache = None;
        self.link_recorded_entry = None;
        self.link_recorded_return = None;
        self.string_units.fill(None);
        self.smi_strings.fill(None);
        self.inline_sites.clear();
        self.last_planless_inline_site = None;
        self.fusion_sites.clear();
        self.typed_array_loops.clear();
        self.uncached_loops.clear();
        self.plan_recompiles.clear();
        self.unused_exits.clear();
        self.strkey_table.fill(StrKeyEntry::default());
        self.regexp_flag_getters = None;
        self.plan_builtin_cache
            .fill(PlanBuiltinCacheEntry::default());
        self.short_strings.fill(ShortStringEntry::default());
        self.plan_invalidated.clear();
        self.code_epoch = self.code_epoch.wrapping_add(1);
        self.admission_epoch = self.admission_epoch.wrapping_add(1);
    }
}

/// Repair one IC entry in place; false when a target died or the
/// location encoding is not a known shape (caller clears it).
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn repair_ic_entry(entry: &mut IcEntry, resolve: &dyn Fn(usize) -> Option<usize>) -> bool {
    fn addr(slot: &mut usize, resolve: &dyn Fn(usize) -> Option<usize>) -> bool {
        if *slot == 0 {
            return true;
        }
        match resolve(*slot) {
            Some(repaired) => {
                *slot = repaired;
                true
            }
            None => false,
        }
    }
    fn bits(slot: &mut usize, resolve: &dyn Fn(usize) -> Option<usize>) -> bool {
        match super::super::jit::repair_value_bits(*slot as u64, resolve) {
            Some(repaired) => {
                *slot = repaired as usize;
                true
            }
            None => false,
        }
    }
    let location = entry.location;
    if location & (1 << 31) != 0 {
        // Primitive-receiver method fetch: shape + method bits +
        // prototype validity guard.
        addr(&mut entry.shape, resolve)
            && bits(&mut entry.proto, resolve)
            && addr(&mut entry.guard, resolve)
    } else if matches!(
        location,
        0x10_0000
            | 0x100_0000
            | 0x200_0000
            | 0x400_0000
            | 0x800_0000
            | 0x1000_0000
            | 0x2000_0000
            | 0x4000_0000
            | BUILTIN_OP_LOCATION
    ) {
        // Builtin identity entries (charCodeAt, push/pop, Math,
        // Map/Set, literal replace, split/join, RegExp, Number,
        // builtin operations):
        // function value bits in proto, op code in guard.
        bits(&mut entry.proto, resolve)
    } else if location == 1 << 21 {
        // typeof: type class in shape, result string bits in proto.
        bits(&mut entry.proto, resolve)
    } else if location == 1 << 23 {
        // IteratorNext: iterator shape + next-method bits.
        addr(&mut entry.shape, resolve) && bits(&mut entry.proto, resolve)
    } else if location == 1 << 19 {
        // Global property: GlobalProperty address in proto.
        addr(&mut entry.proto, resolve)
    } else if matches!(
        location & !0xffff,
        0 | 0x1_0000 | 0x2_0000 | 0x6_0000 | 0x20_0000 | 0x21_0000 | 0x40_0000 | 0x41_0000
    ) {
        // Named read/store: own (proto/guard zero), proto read
        // (proto object + guard), transition store (new shape in
        // proto + guard), length forms (proto/guard zero). Low 16
        // bits are the byte offset; bits 16/17/18/22 are
        // external/length/array-length/transition.
        addr(&mut entry.shape, resolve)
            && addr(&mut entry.proto, resolve)
            && addr(&mut entry.guard, resolve)
    } else {
        false
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
impl VM {
    // These pointers are weak: repaired against forwarding
    // pointers after a moving GC, cleared when the string died.
    // Read handles after the potentially allocating property access.
    #[inline(always)]
    pub(super) fn capture_jit_string_unit(
        &mut self,
        receiver: Handle<Value>,
        key: Handle<Value>,
        result: Handle<Value>,
    ) {
        if self.cx().options.jit
            && self.jit.read_tier.is_none()
            && receiver.is_string()
            && key.is_smi()
            && key.as_smi() >= 0
            && (key.as_smi() as u32) < receiver.as_string().len()
            && result.is_string()
        {
            let string = (*result).as_string();
            if string.is_flat() && string.len() == 1 {
                let flat = string.as_flat();
                let unit = flat.code_unit_at(0) as usize;
                if unit < self.jit.string_units.len() {
                    self.jit.string_units[unit] = Some(flat);
                }
            }
        }
    }
}
