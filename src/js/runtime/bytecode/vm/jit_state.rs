use super::OpCode;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
use super::{Handle, HeapPtr, VM, Value};
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
use crate::runtime::bytecode::cache::CachedPropertyLocation;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
use crate::runtime::gc::{AnyHeapItem, HeapVisitor};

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
const OSR_THRESHOLD: u32 = 32;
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

/// Call sites tracked for inline plans, and separately for callback fusion.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const PLAN_SITE_LIMIT: usize = 1024;

/// Changes of target after which an immature site is given up as polymorphic.
/// Every change analyses the new target again.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const PLAN_TARGET_CHANGES: u8 = 16;

/// Bodies recompiled to install or drop a plan, until the VM ends.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const PLAN_RECOMPILE_LIMIT: u32 = 512;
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

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
type RegExpFlagGetters = (usize, Vec<(CachedPropertyLocation, u64, usize)>);

/// Whether code survives collections, for comparisons.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
static KEEP_CODE: std::sync::LazyLock<bool> =
    std::sync::LazyLock::new(|| std::env::var("BRIMSTONE_JIT_KEEP_CODE").as_deref() != Ok("0"));

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
const HEAP_BLOCK: u64 = crate::common::constants::MAX_HEAP_SIZE as u64;

/// Entries counted by each warmup map before it is cleared.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const WARMUP_LIMIT: usize = 4096;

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
/// shape/proto/guard addresses, so the table is cleared on every GC
/// along with the code cache; stale entries from evicted bodies are
/// harmless because code ids are never reused.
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

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) fn ic_slot(code_id: u64, pc: usize) -> usize {
    let mixed = code_id.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (pc as u64).wrapping_mul(0x85eb_ca6b);
    (mixed ^ (mixed >> 29)) as usize & (IC_SLOTS - 1)
}

/// Way of one IC group that `entry` should occupy: the way that already holds
/// its key and shape, then a free way, then the last way. Taking the first way
/// owned by another site instead would make two sites that share a group evict
/// each other on every fill, even with free ways left.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) fn ic_way(group: &[IcEntry], entry: &IcEntry) -> usize {
    group
        .iter()
        .position(|way| way.key == entry.key && way.shape == entry.shape)
        .or_else(|| group.iter().position(|way| way.key == 0))
        .unwrap_or(group.len() - 1)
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

/// Speculative small-callee inline plan state for one call site,
/// keyed by (caller bytecode base, call pc). `plan: None` records
/// a rejected callee so analysis is not repeated per call. Plans
/// embed closure addresses and are cleared on GC along with the
/// code cache.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) struct InlineSite {
    pub(super) closure: usize,
    pub(super) count: u32,
    pub(super) plan: Option<std::rc::Rc<super::super::jit::InlinePlan>>,
    pub(super) mature: bool,
    /// Cumulative helper visits after a recursive or SMI equality plan
    /// matures. Native hits do not enter the helper or reset this count.
    pub(super) guard_misses: u32,
    pub(super) target_changes: u8,
    /// Calls that missed the guards of the plan since it was compiled in. The first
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
    pub(super) target_changes: u8,
}

/// One dynamic string-key property cache entry: own data property
/// location for (receiver shape, key string content). The key is
/// usually a fresh concat string, so identity cannot key the cache;
/// instead the entry stores the interned name address and hits are
/// validated by comparing the key's code units against the name's.
/// `location` uses the IC encoding (byte offset, bit 16 external).
/// Raw shape/name addresses: cleared on every GC.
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
/// cleared on every GC.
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
/// for equal content is exact. Weak raw pointer: cleared on GC.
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
unsafe impl ZeroDefault for StrKeyEntry {}
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe impl ZeroDefault for ShortStringEntry {}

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
    /// Snapshot of the options that gate direct linking and adaptive
    /// backoff, so resolve/finish paths do not chase context options.
    pub(super) link_eligible: bool,
    pub(super) adaptive_backoff: bool,
    pub(super) read_tier: Option<crate::common::options::JitReadTier>,
    pub(super) gc_stress: bool,
    pub(super) direct_gc_stress: bool,
    pub(super) stats: super::super::jit::JitStats,
    pub(super) backoff_stats: super::super::jit::JitBackoffStats,
    /// Suppressed-entry count accumulated through shared references in
    /// dispatch hooks; folded into backoff_stats by the accessor so a
    /// cooling-down loop need not round-trip a candidate to try_enter
    /// just to account the statistic.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) suppressed_pending: std::cell::Cell<u64>,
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
    /// of indices/ages); weak like string_units, cleared on GC.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) smi_strings: [Option<HeapPtr<crate::runtime::string_value::FlatString>>; 256],
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) code: super::super::code_cache::CodeCache,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) hot: rustc_hash::FxHashMap<(usize, usize), u32>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) function_hot: rustc_hash::FxHashMap<usize, FunctionWarmup>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) function_threshold: u32,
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
    pub(super) chain_enabled: bool,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) chain: super::jit_bridge::chain::ChainState,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    admission: Box<[std::cell::Cell<AdmissionSlot>]>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) ic_table: Box<[IcEntry]>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) regexp_programs: super::jit_bridge::regexp_native::Programs,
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
    /// maturation. Cleared on GC with the sites themselves,
    /// since the raw addresses may be reused afterwards.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) last_planless_inline_site: Option<(usize, usize, usize)>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fusion_sites: rustc_hash::FxHashMap<(usize, usize), FusionSite>,
    /// Bodies evicted so that they recompile with a changed plan; capped so
    /// plan churn cannot thrash the cache.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) inline_invalidations: u32,
    /// Times a function, by its bytecode, was compiled again to install or drop a plan.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) plan_recompiles: rustc_hash::FxHashMap<usize, u32>,
    /// Exits of functions, by their bytecode, at blocks that their code leaves out, and
    /// how often that led to another version.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) unused_exits: rustc_hash::FxHashMap<usize, UnusedExits>,
    /// Code IDs of the bodies counted above. A segment still running one of
    /// them must leave at its next helper instead of resuming, or a long loop
    /// would never pick up the plan. All other bodies stay valid, so the code
    /// epoch does not change. Cleared when the epoch does.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) plan_invalidated: rustc_hash::FxHashSet<u64>,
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
            bytes(&self.strkey_table),
            bytes(&self.short_strings),
            self.chain.table_bytes(),
        ]);
    }

    pub(super) fn new(options: &crate::common::options::Options) -> Self {
        let stats_enabled = options.jit_stats;
        #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
        let link = std::env::var("BRIMSTONE_JIT_DIRECT_LINK").unwrap_or_default();
        #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
        let direct_link = matches!(link.as_str(), "1" | "wide" | "auto");
        // Only the JIT uses the tables, and filling them is a measurable part of
        // creating a VM.
        #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
        let slots = |count| if options.jit { count } else { 0 };
        Self {
            stats_enabled,
            link_eligible: options.jit_read_tier.is_none()
                && !options.jit_gc_stress
                && !options.jit_direct_gc_stress,
            adaptive_backoff: options.jit_adaptive_backoff,
            read_tier: options.jit_read_tier,
            gc_stress: options.jit_gc_stress,
            direct_gc_stress: options.jit_direct_gc_stress,
            stats: super::super::jit::JitStats::default(),
            backoff_stats: Default::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            suppressed_pending: std::cell::Cell::new(0),
            opcode_stats: stats_enabled.then(|| Box::new([Default::default(); OpCode::ALL.len()])),
            exit_profiles: Vec::new(),
            activation_exit_profiles: Vec::new(),
            method_call_profiles: Vec::new(),
            next_code_id: 0,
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
                .unwrap_or(64)
                .min(u32::MAX - 1),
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
            chain_enabled: std::env::var("BRIMSTONE_JIT_CHAIN").as_deref() != Ok("0"),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            chain: super::jit_bridge::chain::ChainState::new(options.jit),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            admission: zeroed_table(slots(ADMISSION_SLOTS)),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            ic_table: zeroed_table(slots(IC_SLOTS)),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            regexp_programs: Default::default(),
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
            plan_recompiles: Default::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            unused_exits: Default::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            plan_invalidated: rustc_hash::FxHashSet::default(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            strkey_table: zeroed_table(slots(STRKEY_SLOTS)),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            plan_builtin_cache: [PlanBuiltinCacheEntry::default(); 32],
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            regexp_flag_getters: None,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            short_strings: zeroed_table(slots(SHORT_STRING_SLOTS)),
        }
    }

    // A stream of short-lived functions can compile a whole body for
    // just a few iterations. Delay new OSR sites during such a burst.
    // Ready entries and function admission are independent of this count.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    #[inline]
    pub(super) fn osr_threshold(&self) -> u32 {
        if self.short_osr_streak >= 8 {
            4 * OSR_THRESHOLD
        } else {
            OSR_THRESHOLD
        }
    }

    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn observe_osr_start(&mut self, short_return: bool) {
        self.short_osr_streak = if short_return {
            self.short_osr_streak.saturating_add(1)
        } else {
            0
        };
    }

    // Remember rejections until GC or the bounded warmup table is cleared.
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
        let cell = &self.admission[Self::admission_slot(base, offset)];
        let mut slot = cell.get();
        if slot.base != base || slot.offset() != offset {
            return Admission::Proceed(false);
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
                slot.set_count(slot.count().saturating_add(1));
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

    /// Whether the call site at `pc` in the function at `base` no longer waits for
    /// an inline plan.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn plan_site_settled(&self, base: usize, pc: usize) -> bool {
        let site = self.inline_sites.get(&(base, pc));
        if let Some(site) = site
            && site.mature
        {
            // Only the helper that records calls fills the guards in.
            return site.plan.as_ref().is_none_or(|plan| {
                plan.this_prop_names.is_empty() && plan.arg_prop_names.is_empty()
            });
        }
        if self.inline_invalidations >= PLAN_RECOMPILE_LIMIT {
            return true;
        }
        match site {
            Some(site) => site.plan.is_none() || site.target_changes >= PLAN_TARGET_CHANGES,
            None => self.inline_sites.len() >= PLAN_SITE_LIMIT,
        }
    }

    /// Clear all state tied to published code, including admission and link caches.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    #[inline]
    fn invalidate_code(&mut self) {
        self.code.clear(&mut self.stats, self.chain.is_active());
        self.chain.clear();
        self.invalidate_code_state();
    }

    /// Everything derived from the code or keyed by addresses.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    fn invalidate_code_state(&mut self) {
        self.hot.clear();
        self.function_hot.clear();
        for slot in self.admission.iter() {
            slot.set(AdmissionSlot::default());
        }
        self.ic_table.fill(IcEntry::default());
        self.link_call_cache = None;
        self.link_return_cache = None;
        self.link_recorded_entry = None;
        self.link_recorded_return = None;
        self.plan_invalidated.clear();
        self.code_epoch = self.code_epoch.wrapping_add(1);
        self.admission_epoch = self.admission_epoch.wrapping_add(1);
    }

    /// A plan changed at a call site of the function at `base`. Evict only that
    /// body, and let its next entry recompile it.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn evict_caller_for_plan(&mut self, base: usize) {
        // Other plans of the body come along, to not compile it again for each.
        for ((site_base, _), site) in &mut self.inline_sites {
            if *site_base == base && site.plan.is_some() && site.count >= PLAN_CALLS_TOGETHER {
                site.mature = true;
            }
            if *site_base == base {
                site.plan_misses = 0;
            }
        }
        for ((site_base, _), site) in &mut self.fusion_sites {
            if *site_base == base && site.plan.is_some() && site.count >= PLAN_CALLS_TOGETHER {
                site.mature = true;
            }
        }
        self.evict_to_recompile(base);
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

    /// Discard the body of the function at `base`, and let its next entry compile it.
    /// The VM may have rejected it as an entry of its own because it is only worth
    /// calling from native code.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn evict_to_recompile(&mut self, base: usize) {
        self.chain.forget(base);
        if let Some(id) = self.code.evict(base) {
            self.plan_invalidated.insert(id);
        }
        if let Some(FunctionWarmup::Rejected) = self.function_hot.get(&base) {
            self.function_hot.remove(&base);
            self.admission_record(base, u32::MAX, ADMISSION_READY, 0);
            self.admission_epoch = self.admission_epoch.wrapping_add(1);
        }
        self.link_call_cache = None;
        self.link_return_cache = None;
        self.link_recorded_entry = None;
        self.link_recorded_return = None;
    }

    /// Called at the start of a collection. Code in use moves along with the objects
    /// it refers to, and keeps them alive. The rest is discarded, like all other state
    /// with addresses.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn visit_roots(&mut self, visitor: &mut impl HeapVisitor) {
        self.chain.stop_segments();
        let is_movable = self.chain_enabled
            && !self.stats_enabled
            && !self.direct_link
            && self.read_tier.is_none()
            && self.chain.bytecode_offset() != 0;
        if !is_movable || !*KEEP_CODE {
            self.invalidate_for_gc();
            return;
        }
        let bytecode_offset = self.chain.bytecode_offset();
        // The heap is aligned to its maximum size.
        let in_block = |address: u64, block: u64| address / HEAP_BLOCK == block;
        let mut kept = vec![];
        if let Some(function) = self.code.any_key() {
            let block = (function - bytecode_offset) as u64 / HEAP_BLOCK;
            let chain = &self.chain;
            kept = self.code.take_movable(
                &mut self.stats,
                chain.is_active(),
                |bits| in_block(bits, block),
                |base| chain.was_called(base - bytecode_offset),
            );
        }
        let mut visit = |address: usize| {
            // The code has the addresses of heap items, not of parts of them.
            let mut item = HeapPtr::<AnyHeapItem>::from_ptr(address as *mut AnyHeapItem);
            visitor.visit(&mut item);
            item.as_ptr().addr()
        };
        let mut moved = rustc_hash::FxHashMap::default();
        for (base, body) in &kept {
            let function = base - bytecode_offset;
            let new_function = visit(function);
            body.code()
                .relocate(new_function.wrapping_sub(function) as isize, &mut visit);
            moved.insert(function, new_function);
        }
        self.chain.relocate(&moved, &mut visit);
        self.invalidate_for_gc_except_code();
        for (base, body) in kept {
            let base = moved[&(base - bytecode_offset)] + bytecode_offset;
            // Entries that were warm stay so. Functions that are only worth calling
            // from native code stay rejected for the interpreter.
            if body.code().entry_target(0, true).is_some() {
                self.admission_record(base, u32::MAX, ADMISSION_READY, 0);
            } else {
                self.admission_record(base, u32::MAX, ADMISSION_REJECTED, 0);
                self.function_hot.insert(base, FunctionWarmup::Rejected);
            }
            for pc in body.code().active_loops() {
                self.admission_record(base, pc as u32, ADMISSION_READY, 0);
            }
            self.code.restore(base, body);
        }
    }

    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    #[inline(always)]
    pub(super) fn invalidate_for_gc(&mut self) {
        self.invalidate_code();
        self.invalidate_for_gc_except_code();
    }

    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    fn invalidate_for_gc_except_code(&mut self) {
        self.invalidate_code_state();
        self.short_osr_streak = 0;
        self.regexp_programs.forget_addresses();
        self.string_units.fill(None);
        self.smi_strings.fill(None);
        self.inline_sites.clear();
        self.plan_recompiles.clear();
        self.unused_exits.clear();
        self.last_planless_inline_site = None;
        self.fusion_sites.clear();
        self.strkey_table.fill(StrKeyEntry::default());
        self.regexp_flag_getters = None;
        self.plan_builtin_cache
            .fill(PlanBuiltinCacheEntry::default());
        self.short_strings.fill(ShortStringEntry::default());
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
impl VM {
    // These pointers are weak: root visitation clears the table before moving GC.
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

#[cfg(all(test, any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
mod tests {
    use super::{IcEntry, ic_way};

    fn entry(key: u64, shape: usize) -> IcEntry {
        IcEntry { key, shape, ..IcEntry::default() }
    }

    #[test]
    fn ic_way_keeps_other_sites_while_ways_are_free() {
        let mut group = [IcEntry::default(); 8];
        // Eight sites that share a group must all fit.
        for key in 1..=8 {
            let new = entry(key, 100);
            group[ic_way(&group, &new)] = new;
        }
        for key in 1..=8 {
            assert!(group.iter().any(|way| way.key == key), "site {key} was evicted");
        }
        // A refill reuses its own way, and a full group replaces the last.
        assert_eq!(ic_way(&group, &entry(3, 100)), 2);
        assert_eq!(ic_way(&group, &entry(3, 200)), 7);
        assert_eq!(ic_way(&group, &entry(9, 100)), 7);
        // An existing entry wins over an earlier free way.
        group[0] = IcEntry::default();
        assert_eq!(ic_way(&group, &entry(3, 100)), 2);
        assert_eq!(ic_way(&group, &entry(9, 100)), 0);
    }
}
