//! Experimental JIT. All values remain in the interpreter's frame. Bodies with
//! any helper call, including numeric slow paths, have registered x64 unwind data.
//! Generated code contains no movable GC pointers.

#[derive(Default, Clone, Copy, Debug)]
pub struct JitStats {
    pub native_entries: u64,
    pub native_instructions: u64,
    pub osr_entries: u64,
    pub function_entries: u64,
    pub function_compilations: u64,
    pub rejected_functions: u64,
    /// Calls from one compiled function to another without leaving native code.
    pub chain_calls: u64,
    /// OSR activations using a body first compiled for a different entry.
    pub shared_osr_entries: u64,
    pub guard_exits: u64,
    pub unsupported_exits: u64,
    pub budget_exits: u64,
    pub gc_safepoints: u64,
    pub direct_gc_calls: u64,
    /// Callback-fusion loop budget refills (safepoint helper grants).
    pub fusion_budget_refills: u64,
    pub compilations: u64,
    pub cache_invalidations: u64,
    pub rejected_compilations: u64,
    pub cache_evictions: u64,
    pub cache_peak_entries: usize,
    /// Bytes in resident executable buffers, excluding page rounding and retired active code.
    pub cache_peak_code_bytes: usize,
}

/// Aggregate native activation exits. Rows contain no GC-managed pointers.
#[derive(Clone, Debug)]
pub struct JitActivationExitProfile {
    pub origin: &'static str,
    origin_key: u8,
    reason_key: u8,
    opcode_key: usize,
    pub reason: String,
    pub opcode: String,
    pub exits: u64,
    pub completed: u64,
    pub short: u64,
    pub unknown_completed: u64,
}

impl JitActivationExitProfile {
    pub(super) fn record(
        rows: &mut Vec<Self>,
        origin: &'static str,
        origin_key: u8,
        reason_key: u8,
        opcode_key: usize,
        completed: Option<u32>,
        labels: impl FnOnce() -> (String, String),
    ) {
        let index = rows
            .iter()
            .position(|row| {
                row.origin_key == origin_key
                    && row.reason_key == reason_key
                    && row.opcode_key == opcode_key
            })
            .unwrap_or_else(|| {
                let (reason, opcode) = labels();
                rows.push(Self {
                    origin,
                    origin_key,
                    reason_key,
                    opcode_key,
                    reason,
                    opcode,
                    exits: 0,
                    completed: 0,
                    short: 0,
                    unknown_completed: 0,
                });
                rows.len() - 1
            });
        let row = &mut rows[index];
        row.exits += 1;
        if let Some(completed) = completed {
            row.completed += u64::from(completed);
            row.short += u64::from(completed <= 8);
        } else {
            row.unknown_completed += 1;
        }
    }
}

#[cfg(test)]
mod activation_exit_profile_tests {
    use super::JitActivationExitProfile;

    #[test]
    fn aggregates_all_rows_and_unknown_progress() {
        let mut rows = Vec::new();
        for i in 0..300 {
            JitActivationExitProfile::record(&mut rows, "function", 0, 1, i, Some(8), || {
                ("Guard".into(), format!("op{i}"))
            });
        }
        JitActivationExitProfile::record(&mut rows, "function", 0, 1, 0, Some(9), || {
            panic!("labels must not be allocated for existing rows")
        });
        JitActivationExitProfile::record(&mut rows, "function", 0, 1, 0, None, || {
            panic!("labels must not be allocated for existing rows")
        });
        assert_eq!(rows.len(), 300);
        assert_eq!(
            (rows[0].exits, rows[0].completed, rows[0].short, rows[0].unknown_completed),
            (3, 17, 1, 1)
        );
        assert_eq!(rows.iter().map(|row| row.exits).sum::<u64>(), 302);
    }
}

/// Bounded, pointer-free diagnostic rows, retained across code-cache invalidation.
#[derive(Clone, Debug)]
pub struct JitExitProfile {
    pub code_id: u64,
    /// Actual activation PC. A return continuation can start after the OSR header.
    pub entry_pc: usize,
    /// Start of the instruction responsible for the exit, including its width prefix.
    pub instruction_pc: usize,
    pub exit_pc: usize,
    pub opcode: String,
    pub reason: u32,
    pub exits: u64,
    pub completed_bytecodes: u64,
    pub native_backedges: u64,
    /// Branches to the actual activation PC, including on return entry.
    pub native_backedges_to_entry: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct JitOpcodeStats {
    pub guard_exits: u64,
    pub unsupported_exits: u64,
    /// Any compile rejection, attributed to the attempted entry opcode.
    pub rejected_compilations: u64,
    /// Successful effectful bytecodes, including those that continue in native code.
    pub effect_completions: u64,
    pub effect_resumes: u64,
}

/// Successful native method calls, identified without retaining managed pointers.
#[derive(Clone, Debug)]
pub struct JitMethodCallProfile {
    pub code_id: u64,
    pub instruction_pc: u32,
    pub completions: u64,
}

#[derive(Default, Clone, Copy, Debug)]
pub struct JitBackoffStats {
    pub physical_entries: u64,
    pub linked_calls: u64,
    pub link_call_cache_hits: u64,
    pub linked_returns: u64,
    pub native_get_named_property_hits: u64,
    pub native_get_named_property_misses: u64,
    /// Successful reads from polymorphic caches, including prototype entries.
    pub native_polymorphic_read_hits: u64,
    /// Successful reads from Proto entries, including polymorphic caches.
    pub native_proto_read_hits: u64,
    pub native_array_length_hits: u64,
    pub native_string_length_hits: u64,
    pub native_string_proto_hits: u64,
    pub native_string_index_hits: u64,
    pub native_string_index_misses: u64,
    pub native_string_index_nonflat_misses: u64,
    pub native_string_index_uncached_misses: u64,
    pub native_char_code_at_hits: u64,
    pub native_dense_index_hits: u64,
    pub native_dense_index_misses: u64,
    pub native_string_own_hits: u64,
    /// Final string-key lookup fallbacks, after the prototype walk.
    pub native_string_own_misses: u64,
    /// Original own-only probe classifications, recorded where reached. These
    /// can include cases subsequently resolved by the prototype walk and do not
    /// partition final misses (digit-leading keys fall back before lookup).
    pub native_string_key_nonflat_misses: u64,
    pub native_string_key_nonobject_misses: u64,
    pub native_string_key_nonordinary_misses: u64,
    pub native_string_key_map_misses: u64,
    pub native_string_key_not_interned_misses: u64,
    pub native_string_key_absent_own_misses: u64,
    pub native_string_key_accessor_misses: u64,
    pub native_string_lookup_absent_hits: u64,
    pub native_string_lookup_proto_hits: u64,
    pub native_string_lookup_map_own_hits: u64,
    pub native_null_compare_hits: u64,
    pub native_null_compare_misses: u64,
    pub native_backedges: u64,
    pub suppressed_entries: u64,
    pub retries: u64,
    pub property_cache_misses: u64,
    pub native_set_named_property_hits: u64,
    pub set_named_property_vm_fast_hits: u64,
    pub set_named_property_generic_calls: u64,
    pub set_named_property_vm_fast_poly_own_hits: u64,
    pub set_named_property_vm_fast_poly_own_eligible_hits: u64,
    pub set_named_property_vm_fast_transition_hits: u64,
    pub native_polymorphic_own_store_hits: u64,
    pub set_named_property_slow_calls: u64,
    pub set_named_property_reentrant_calls: u64,
    pub set_named_property_throws: u64,
    pub set_named_property_alloc_exits: u64,
    pub set_named_property_post_throw_gc: u64,
    pub set_named_property_resumes: u64,
    pub set_named_property_resume_invalidations: u64,
    pub set_named_property_resume_budget_exits: u64,
    pub return_vm_entries: u64,
    pub return_jit_entries: u64,
    /// Normal native Ret to JS, classified before per-site cooldown.
    pub return_jit_uncached_callers: u64,
    pub return_jit_ineligible_pcs: u64,
    pub return_native_instructions: u64,
    pub return_short_exits: u64,
    pub return_suppressed: u64,
    pub return_vm_call_suppressed: u64,
    /// VM-return ordinary call handoffs, stratified by completed bytecodes.
    pub return_vm_call_completed_le_8: u64,
    pub return_vm_call_completed_9_16: u64,
    pub return_vm_call_completed_17_24: u64,
    pub return_vm_call_completed_25_32: u64,
    pub return_vm_call_completed_gt_32: u64,
    pub method_call_completions: u64,
    /// Successful ordinary calls that pushed a new JS frame.
    pub call_frames: u64,
    pub call_callee_resident_entry: u64,
    pub call_callee_active: u64,
    pub call_active_with_successor: u64,
    pub call_callee_resident_ineligible: u64,
    pub call_callee_absent: u64,
    pub call_caller_successor_eligible: u64,
    pub call_code_epoch_unchanged: u64,
    pub call_callee_ret: u64,
    pub call_callee_load_ret: u64,
    pub call_callee_get_named_ret: u64,
    pub call_callee_other_short_leaf: u64,
    pub call_callee_other: u64,
    pub method_call_resumes: u64,
    pub method_call_resume_invalidations: u64,
    pub method_call_resume_budget_exits: u64,
    pub method_call_throws: u64,
    pub method_call_unexecuted: u64,
    pub profile_exits_dropped: u64,
    pub method_call_profiles_dropped: u64,
}

/// Exit status stored in bits 32..40 of the native result word.
///
/// Effectful-helper outcomes distinguish completed stores, throws, and
/// allocation failures from exits that leave the current bytecode unexecuted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(super) enum JitExitKind {
    Guard = 1,
    Budget = 2,
    Unsupported = 3,
    PropertyCacheMiss = 4,
    PreflightMiss = 5,
    Completed = 6,
    Throw = 7,
    Alloc = 8,
    FrameHandoff = 9,
    DispatchReturn = 10,
    Return = 11,
    Raise = 12,
    Suspend = 13,
    Terminated = 14,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum JitExitControl {
    /// Resume interpretation at the packed offset. Producers use current PC
    /// for an unexecuted operation and after-PC for a completed operation.
    ResumeAtOffset,
    /// Hand the thrown value to outer dispatch at the packed after-PC.
    ThrowAtOffset,
    /// Propagate allocation failure without resuming bytecode execution.
    AllocTerminal,
    Terminated,
    /// A new VM frame owns execution; the packed offset is diagnostic only.
    FrameHandoff,
    /// Return to outer dispatch; the packed offset is diagnostic only.
    DispatchReturn,
    /// Complete the pending Ret after leaving native code; offset identifies Ret.
    Return,
    /// Execute the pending exception instruction in the interpreter's dispatch.
    Raise,
    /// Let the VM execute the pending generator or async suspension instruction.
    Suspend,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct DecodedJitExit {
    pub kind: JitExitKind,
    pub offset: u32,
    pub remaining: u32,
    /// An uncatchable error has no bytecode completion profile.
    pub completed: Option<u32>,
    pub control: JitExitControl,
}

/// Decode the packed native result and apply bytecode accounting. The entry
/// budget is charged before each instruction: unexecuted exits subtract the
/// attempted instruction; successful operations and throws count it completed.
/// Terminal requests charge their instruction here and complete in the VM.
pub(super) fn decode_jit_exit(result: u64, entry_budget: u32) -> DecodedJitExit {
    assert!(entry_budget > 0, "JIT entry budget must be nonzero");
    let offset = result as u32;
    let raw_kind = ((result >> 32) & 0xff) as u8;
    let remaining = (result >> 40) as u32;
    assert!(remaining <= entry_budget, "JIT returned excess budget");
    let kind = match raw_kind {
        1 => JitExitKind::Guard,
        2 => JitExitKind::Budget,
        3 => JitExitKind::Unsupported,
        4 => JitExitKind::PropertyCacheMiss,
        5 => JitExitKind::PreflightMiss,
        6 => JitExitKind::Completed,
        7 => JitExitKind::Throw,
        8 => JitExitKind::Alloc,
        9 => JitExitKind::FrameHandoff,
        10 => JitExitKind::DispatchReturn,
        11 => JitExitKind::Return,
        12 => JitExitKind::Raise,
        13 => JitExitKind::Suspend,
        14 => JitExitKind::Terminated,
        _ => panic!("JIT returned invalid exit kind {raw_kind}"),
    };
    assert!(
        kind == JitExitKind::Budget || remaining < entry_budget,
        "non-budget JIT exit did not charge an instruction"
    );

    let delta = entry_budget - remaining;
    let completed = match kind {
        JitExitKind::Guard
        | JitExitKind::Unsupported
        | JitExitKind::PropertyCacheMiss
        | JitExitKind::PreflightMiss => Some(delta - 1),
        JitExitKind::Budget
        | JitExitKind::Completed
        | JitExitKind::Throw
        | JitExitKind::FrameHandoff
        | JitExitKind::DispatchReturn
        | JitExitKind::Return
        | JitExitKind::Raise
        | JitExitKind::Suspend => Some(delta),
        JitExitKind::Alloc | JitExitKind::Terminated => None,
    };
    let control = match kind {
        JitExitKind::Throw => JitExitControl::ThrowAtOffset,
        JitExitKind::Alloc => JitExitControl::AllocTerminal,
        JitExitKind::Terminated => JitExitControl::Terminated,
        JitExitKind::FrameHandoff => JitExitControl::FrameHandoff,
        JitExitKind::DispatchReturn => JitExitControl::DispatchReturn,
        JitExitKind::Return => JitExitControl::Return,
        JitExitKind::Raise => JitExitControl::Raise,
        JitExitKind::Suspend => JitExitControl::Suspend,
        _ => JitExitControl::ResumeAtOffset,
    };
    DecodedJitExit { kind, offset, remaining, completed, control }
}

#[cfg(test)]
#[path = "jit_exit_contract_tests.rs"]
mod exit_contract_tests;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Default)]
struct Backoff {
    last: Option<(usize, u32)>,
    streak: u8,
    cooldown: u16,
    delay: u16,
    probe: bool,
    generation: u64,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
impl Backoff {
    fn enter(&mut self) -> (bool, bool) {
        if self.cooldown != 0 {
            self.cooldown -= 1;
            return (false, false);
        }
        let retry = std::mem::take(&mut self.probe);
        (true, retry)
    }
    fn exit(
        &mut self,
        pc: usize,
        reason: u32,
        completed: u32,
        adaptive: bool,
        retry: bool,
        generation: u64,
        short_limit: u32,
    ) {
        // An effectful helper can reenter this same code. Its newer observation
        // takes precedence over the suspended activation, including cooldown.
        if adaptive {
            if generation != self.generation {
                return;
            }
            self.generation = self.generation.wrapping_add(1);
        }
        let boundary = reason == JitExitKind::FrameHandoff as u32
            || reason == JitExitKind::DispatchReturn as u32;
        let progress = if boundary {
            completed.saturating_sub(1)
        } else {
            completed
        };
        // Guard, Completed and Return exits are penalized too: a segment
        // that repeatedly guards out (e.g. string Add) or returns after
        // a few bytecodes costs more in entry/exit than it saves, and
        // the probe after cooldown recovers if types stabilize.
        if (matches!(reason, 1 | 3 | 4 | 5 | 6 | 11) || boundary) && progress <= short_limit {
            let key = (pc, reason);
            let same = self.last == Some(key);
            if adaptive && retry && same {
                self.delay = self.delay.saturating_mul(2).clamp(1024, 8192);
                self.cooldown = self.delay;
                self.probe = true;
                return;
            }
            if !same {
                self.delay = 0;
            }
            // Any short exit counts toward the streak, not only
            // repeats of the same (pc, reason): recursive
            // activations alternate FrameHandoff/Return keys
            // (tree build shape) and previously never cooled
            // down despite every activation being short. The
            // key is still recorded for adaptive retry matching.
            self.streak = self.streak.saturating_add(1);
            self.last = Some(key);
            if self.streak >= 8 {
                self.delay = 512;
                self.cooldown = self.delay;
                self.probe = true;
                self.streak = 0;
            }
        } else {
            self.last = None;
            self.streak = 0;
            self.delay = 0;
        }
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
/// Bytecodes per native slice. Entry/exit through the bridge costs far
/// more than a bytecode, so slices are large; a host execution control
/// that requires polling caps the slice at the safepoint interval instead
/// (see try_jit), preserving termination responsiveness.
pub(super) const BUDGET: u32 = 8192;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy)]
#[repr(u32)]
pub(super) enum JitNumericOp {
    ToNumeric,
    ToNumber,
    Negate,
}

/// Helper-only success status. Generated code consumes it before packing a native exit.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
// Helper-only status, kept outside the byte-sized packed exit kind range.
pub(super) const JIT_RESUME_NATIVE: u32 = 1 << u8::BITS;

// Combined helper site layout: cache index (32 bits), bytecode PC (16 bits),
// and resume state in the remaining high bits.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const NAMED_STORE_PC_SHIFT: u32 = 32;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const NAMED_STORE_PC_BITS: u32 = 16;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) const NAMED_STORE_RESUME_SHIFT: u32 = NAMED_STORE_PC_SHIFT + NAMED_STORE_PC_BITS;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub(super) enum JitNamedStoreResume {
    Ineligible = 0,
    Eligible = 1,
    BudgetExhausted = 2,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
mod x64 {
    // Keys are offsets and slots of trusted bytecode.
    use assembler::VecAssembler;
    use dynasmrt::{DynasmApi, DynasmLabelApi, dynasm};
    use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
    include!(concat!(env!("OUT_DIR"), "/jit_stencils.rs"));

    #[derive(Clone, Copy, PartialEq)]
    enum Codegen {
        A,
        B,
        C,
    }

    // Copies a build-time template and applies little-endian immediate patches.
    fn stencil(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        bytes: &[u8],
        patches: &[(usize, &[u8])],
    ) {
        let mut copy = [0u8; 128];
        let copy = &mut copy[..bytes.len()];
        copy.copy_from_slice(bytes);
        for &(offset, value) in patches {
            copy[offset..offset + value.len()].copy_from_slice(value);
        }
        ops.extend(copy.iter().copied());
    }

    use pcs::{PcMap, PcSet};

    use super::super::vm::jit_bridge::object_op::{PRIVATE_WAYS, PrivateOp};
    use super::super::{
        cache::{Cache, CachedPropertyLocation, GetNamedPropertyCache, SetNamedPropertyCache},
        function::BytecodeFunction,
        instruction::{Instruction, InstructionIterator, OpCode, get_jump_offset},
        vm::{
            VM,
            jit_bridge::{self, JitHelperResult},
        },
    };
    use super::{
        JitExitKind, JitNamedStoreResume, JitNumericOp, NAMED_STORE_PC_BITS, NAMED_STORE_PC_SHIFT,
        NAMED_STORE_RESUME_SHIFT,
    };
    use crate::runtime::HeapPtr;
    use crate::runtime::transitions::PropertyLocation;
    use crate::runtime::{type_utilities::to_boolean, value::Value};

    unsafe extern "win64" fn jit_log_not(bits: u64) -> u64 {
        Value::bool(!to_boolean(Value::from_raw_bits(bits))).as_raw_bits()
    }

    unsafe extern "win64" fn jit_truthiness(bits: u64) -> u32 {
        to_boolean(Value::from_raw_bits(bits)) as u32
    }

    unsafe extern "win64" fn jit_number_binary(left: u64, right: u64, op: u32) -> u64 {
        let left = Value::from_raw_bits(left);
        let right = Value::from_raw_bits(right);
        if !left.is_number() || !right.is_number() {
            return Value::empty().as_raw_bits();
        }
        let (left, right) = (left.as_number(), right.as_number());
        if op >= 6 {
            let result = match op {
                6 => left < right,
                7 => left <= right,
                8 => left > right,
                9 => left >= right,
                _ => unreachable!(),
            };
            return Value::bool(result).as_raw_bits();
        }
        let result = match op {
            0 => left / right,
            1 => left % right,
            2 => crate::runtime::numeric_operations::number_exponentiate(left, right),
            3 => left + right,
            4 => left - right,
            5 => left * right,
            _ => unreachable!(),
        };
        Value::number(result).as_raw_bits()
    }

    fn dense_index(tier: Option<crate::common::options::JitReadTier>) -> bool {
        use crate::common::options::JitReadTier::*;
        tier.is_none()
            || matches!(
                tier,
                Some(
                    DenseIndex
                        | DenseMul
                        | DenseMulNot
                        | StringOwn
                        | StringOwnMulImm
                        | MethodNull
                        | MethodProto
                        | MethodCall
                        | MethodBitAnd
                        | MethodSmiCompare
                )
            )
    }

    fn dense_mul(tier: Option<crate::common::options::JitReadTier>) -> bool {
        use crate::common::options::JitReadTier::*;
        tier.is_none()
            || matches!(
                tier,
                Some(
                    DenseMul
                        | DenseMulNot
                        | StringOwn
                        | StringOwnMulImm
                        | MethodNull
                        | MethodProto
                        | MethodCall
                        | MethodBitAnd
                        | MethodSmiCompare
                )
            )
    }

    mod assembler;
    mod publication;
    #[cfg(target_os = "windows")]
    use publication::RuntimeFunction;
    #[cfg(test)]
    use publication::publish;
    #[cfg(target_os = "linux")]
    pub use publication::use_huge_pages;
    use publication::{CodeBuffer, publish_with_frame};

    pub(in crate::runtime::bytecode) struct EntrySite {
        pc: usize,
        is_function: bool,
        offset: usize,
        backoff: std::cell::RefCell<super::Backoff>,
        active: std::cell::Cell<bool>,
    }

    impl EntrySite {
        pub fn active(&self) -> bool {
            self.active.get()
        }

        /// Err carries the cooldown attempts remaining after this one, so
        /// dispatch can mirror the countdown and skip this lookup entirely
        /// until it expires.
        pub fn enter(&self) -> Result<(bool, u64), u16> {
            self.enter_impl(false)
        }

        /// Enter after a mirrored cooldown expired in dispatch; the mirror
        /// counted the suppressed attempts, so clear the site countdown.
        pub fn enter_after_cooldown(&self) -> (bool, u64) {
            let mut backoff = self.backoff.borrow_mut();
            backoff.cooldown = 0;
            let (enter, retry) = backoff.enter();
            debug_assert!(enter);
            self.active.set(true);
            (retry, backoff.generation)
        }

        // A failed direct link must leave cooldown for ordinary dispatch.
        pub fn enter_link(&self) -> Option<(bool, u64)> {
            self.enter_impl(true).ok()
        }

        fn enter_impl(&self, link: bool) -> Result<(bool, u64), u16> {
            if link && !self.active() {
                return Err(0);
            }
            let mut backoff = self.backoff.borrow_mut();
            if link && backoff.cooldown != 0 {
                return Err(backoff.cooldown);
            }
            let (enter, retry) = backoff.enter();
            if !enter {
                return Err(backoff.cooldown);
            }
            self.active.set(true);
            Ok((retry, backoff.generation))
        }

        fn new(pc: usize, is_function: bool, offset: usize) -> Self {
            Self {
                pc,
                is_function,
                offset,
                backoff: Default::default(),
                active: Default::default(),
            }
        }
    }

    pub struct Code {
        buffer: CodeBuffer,
        continuations: Vec<(usize, usize)>,
        direct_continuations: Vec<(usize, usize)>,
        entries: Vec<EntrySite>,
        #[cfg(target_os = "windows")]
        table: Option<Box<RuntimeFunction>>,
        pub id: u64,
        pub entry: usize,
        pub entry_is_function: bool,
        // Options can change while a VM still owns earlier compilations.
        // Only bodies emitted for the common 72-byte ABI accept a tail jump.
        pub accepts_links: bool,
        // Absolute helper addresses in the code (pool entries and
        // stencil immediates), for persistent-cache relocation.
        relocations: Vec<(u32, i64)>,
        /// Named-property sites (pc, cache index, is_store) whose
        /// JIT inline cache can be seeded from the interpreter's
        /// cache at compile time (IC-seeded versioning).
        pub seeds: Vec<(usize, usize, bool)>,
        /// Offset of the entry for calls from other compiled functions.
        chain_entry: Option<usize>,
        /// Call sites (pc, offset of the packed argument count) that miss while
        /// the callee may still be inlined.
        chain_sites: Vec<(usize, usize)>,
        /// Whether blocks that had not run yet are left out.
        pub skips_unused: bool,
        /// In-place repatchable guard sites (pc, shape imm64
        /// offset, value disp32 offset) for GetNamedProperty
        /// own-inline reads. The dual-mapped arena's RW alias
        /// lets the bridge patch the shape immediate and load
        /// displacement after the first IC fill, so the hot
        /// path is one compare against an immediate instead of
        /// an IC table walk. The collector updates or discards the
        /// code, so a patched shape address can never outlive its shape.
        pub patch_sites: Vec<(usize, u32, u32, u32, u32, u32)>,
        /// Offsets of the pointers to heap items in the code.
        heap_refs: Vec<u32>,
        /// Offsets of the addresses in the bytecode of the function.
        bytecode_refs: Vec<u32>,
        /// Call sites and property reads with an inline plan.
        planned: Vec<usize>,
        /// Whether the code can follow objects that the collector moves. Unknown until
        /// the first collection, and never if it has pointers to anything else that a
        /// collection discards.
        movable: std::cell::Cell<Option<bool>>,
        /// Whether the function can be inlined into its callers, once that is known.
        pub inlinable: std::cell::OnceCell<bool>,
    }

    /// Entries of `patch_sites` with these keys mark a 64-bit immediate during
    /// compilation: a pointer to a heap item, and an address in the bytecode.
    const HEAP_REF: usize = usize::MAX;
    const BYTECODE_REF: usize = usize::MAX - 1;

    /// Mark the 64-bit immediate that ends the code so far.
    fn mark_ref(
        ops: &VecAssembler<dynasmrt::x64::X64Relocation>,
        patch_sites: &mut Vec<(usize, u32, u32, u32, u32, u32)>,
        kind: usize,
    ) {
        patch_sites.push((kind, ops.offset().0 as u32 - 8, 0, 0, 0, 0));
    }

    /// The same for the bits of a value, which may be a pointer.
    fn mark_value(
        ops: &VecAssembler<dynasmrt::x64::X64Relocation>,
        patch_sites: &mut Vec<(usize, u32, u32, u32, u32, u32)>,
        bits: u64,
    ) {
        if bits != 0 && Value::from_raw_bits(bits).is_pointer() {
            mark_ref(ops, patch_sites, HEAP_REF);
        }
    }

    impl Code {
        pub fn has_plan(&self, pc: usize) -> bool {
            self.planned.contains(&pc)
        }

        /// PCs of the loops that have been entered.
        pub fn active_loops(&self) -> impl Iterator<Item = usize> {
            self.entries
                .iter()
                .filter(|site| !site.is_function && site.active())
                .map(|site| site.pc)
        }

        /// Whether `relocate` can update all pointers in the code. `is_heap` tells
        /// whether bits may be an address in the heap. An unknown one, wherever it
        /// comes from, means that the code has to go.
        pub fn is_movable(&self, is_heap: impl Fn(u64) -> bool) -> bool {
            if let Some(movable) = self.movable.get() {
                return movable;
            }
            let movable = self.has_only_known_refs(is_heap);
            self.movable.set(Some(movable));
            movable
        }

        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        fn has_only_known_refs(&self, _is_heap: impl Fn(u64) -> bool) -> bool {
            false
        }

        #[cfg(any(target_os = "linux", target_os = "windows"))]
        fn has_only_known_refs(&self, is_heap: impl Fn(u64) -> bool) -> bool {
            let CodeBuffer::Arena { .. } = &self.buffer else {
                return false;
            };
            let code = unsafe { std::slice::from_raw_parts(self.buffer.as_ptr(), self.size()) };
            let mut known: Vec<u32> = self
                .heap_refs
                .iter()
                .chain(&self.bytecode_refs)
                .copied()
                .chain(self.patch_sites.iter().map(|site| site.1))
                // Helpers and shared code, which may be mapped near the heap.
                .chain(self.relocations.iter().map(|&(at, _)| at))
                .collect();
            known.sort_unstable();
            code.windows(8).enumerate().all(|(offset, bytes)| {
                !is_heap(u64::from_le_bytes(bytes.try_into().unwrap()))
                    || known.binary_search(&(offset as u32)).is_ok()
            })
        }

        /// Update the pointers in movable code, whose function moves by
        /// `bytecode_delta`. `visit` maps the address of a heap item to the new one.
        pub fn relocate(&self, bytecode_delta: isize, mut visit: impl FnMut(usize) -> usize) {
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            if let CodeBuffer::Arena { chunk, offset, .. } = &self.buffer {
                let update = |at: u32, map: &mut dyn FnMut(usize) -> usize| unsafe {
                    let immediate = chunk.rw.add(offset + at as usize).cast::<usize>();
                    let old = immediate.read_unaligned();
                    let new = map(old);
                    if new != old {
                        immediate.write_unaligned(new);
                    }
                };
                for &at in &self.heap_refs {
                    update(at, &mut visit);
                }
                // The guards start as null, and offset 0 stands for none.
                for &(_, at, ..) in self.patch_sites.iter().filter(|site| site.1 != 0) {
                    update(at, &mut |old| if old == 0 { 0 } else { visit(old) });
                }
                for &at in &self.bytecode_refs {
                    update(at, &mut |old| old.wrapping_add_signed(bytecode_delta));
                }
            }
            let _ = (bytecode_delta, &mut visit);
        }

        /// Entry address of a comparator stub body (offset 0).
        pub fn stub_entry(&self) -> *const u8 {
            self.buffer.ptr(dynasmrt::AssemblyOffset(0))
        }

        pub fn patch_guard(&self, pc: usize, shape: usize, disp: i32) {
            self.patch_guard_key(pc, shape, disp);
        }

        /// The instruction of the chained call that returns to `return_pc`. It is the
        /// last one before it.
        pub fn chain_site_before(&self, return_pc: usize) -> Option<usize> {
            let next = self.chain_sites.partition_point(|site| site.0 < return_pc);
            Some(self.chain_sites.get(next.checked_sub(1)?)?.0)
        }

        /// The call at `pc` will not be inlined: let it enter compiled functions.
        pub fn settle_chain_site(&self, pc: usize) {
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            if let CodeBuffer::Arena { chunk, offset, .. } = &self.buffer
                && let Ok(index) = self.chain_sites.binary_search_by_key(&pc, |site| site.0)
            {
                let packed = offset + self.chain_sites[index].1;
                unsafe {
                    let packed = chunk.rw.add(packed).cast::<i32>();
                    packed.write_unaligned(packed.read_unaligned() | chain::SETTLED);
                }
            }
            let _ = pc;
        }

        /// Patch every guard site recorded under `key` (arg-prop
        /// sites encode the property index above the call pc, and
        /// one name may be read at several plan instructions).
        pub fn patch_guard_key(&self, key: usize, shape: usize, disp: i32) {
            for &(_, shape_off, disp_off, _, _, _) in self
                .patch_sites
                .iter()
                .filter(|&&(site_pc, ..)| site_pc == key)
            {
                self.patch_guard_offsets(shape_off, disp_off, shape, disp);
            }
        }

        fn patch_guard_offsets(&self, shape_off: u32, disp_off: u32, shape: usize, disp: i32) {
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            if let CodeBuffer::Arena { chunk, offset, .. } = &self.buffer {
                unsafe {
                    let base = chunk.rw.add(*offset);
                    // Disp first, shape last: a concurrent reader
                    // (none today; single-threaded VM) would see
                    // either the old guard or the new pair.
                    if disp_off != 0 {
                        base.add(disp_off as usize)
                            .cast::<i32>()
                            .write_unaligned(disp);
                    }
                    // shape_off == 0 marks a disp-only site (the
                    // shape guard lives at a separate entry site,
                    // e.g. multi-this-prop plans); disp_off == 0
                    // marks a shape-only site.
                    if shape_off != 0 {
                        base.add(shape_off as usize)
                            .cast::<u64>()
                            .write_unaligned(shape as u64);
                    }
                }
            }
            let _ = (shape_off, disp_off);
        }

        /// Shadow flip: redirect the guard-miss jumps from the
        /// slow helper to the eight-way IC walk once the site
        /// turns polymorphic. Monomorphic sites keep the short
        /// guard-only path; polymorphic sites pay one helper
        /// fill, then walk the IC like before.
        pub fn flip_guard_to_ic(&self, pc: usize) {
            let Some(&(_, _, _, jne1, jne2, ic_entry)) = self
                .patch_sites
                .iter()
                .find(|&&(site_pc, ..)| site_pc == pc)
            else {
                return;
            };
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            if let CodeBuffer::Arena { chunk, offset, .. } = &self.buffer {
                unsafe {
                    let base = chunk.rw.add(*offset);
                    for jne in [jne1, jne2] {
                        let rel = ic_entry as i32 - (jne as i32 + 4);
                        let target = base.add(jne as usize).cast::<i32>();
                        if target.read_unaligned() != rel {
                            target.write_unaligned(rel);
                        }
                    }
                }
            }
            let _ = (jne1, jne2, ic_entry);
        }
    }
    impl Code {
        pub fn size(&self) -> usize {
            self.buffer.len()
        }

        pub fn continuations(&self) -> &[(usize, usize)] {
            &self.continuations
        }

        pub fn continuation_target(&self, pc: usize) -> Option<*const u8> {
            let index = self
                .continuations
                .binary_search_by_key(&pc, |&(pc, _)| pc)
                .ok()?;
            let offset = self.continuations[index].1;
            self.target_at_offset(offset)
        }

        pub fn direct_continuation_target(&self, pc: usize) -> Option<*const u8> {
            let index = self
                .direct_continuations
                .binary_search_by_key(&pc, |&(pc, _)| pc)
                .ok()?;
            self.target_at_offset(self.direct_continuations[index].1)
        }

        pub fn chain_target(&self) -> Option<*const u8> {
            self.target_at_offset(self.chain_entry?)
        }

        pub fn target_at_offset(&self, offset: usize) -> Option<*const u8> {
            (offset < self.buffer.len()).then(|| self.buffer.ptr(dynasmrt::AssemblyOffset(offset)))
        }

        fn entry_site(&self, pc: usize, is_function: bool) -> Option<&EntrySite> {
            // The hot function entry is normally first, except when PC 0
            // is also a loop header. Both admission and exit accounting use it.
            if is_function && pc == 0 {
                return self
                    .entries
                    .iter()
                    .take(2)
                    .find(|site| site.pc == 0 && site.is_function);
            }
            let index = self
                .entries
                .binary_search_by_key(&(pc, is_function), |site| (site.pc, site.is_function))
                .ok()?;
            Some(&self.entries[index])
        }

        pub fn entry_target(
            &self,
            pc: usize,
            is_function: bool,
        ) -> Option<(&EntrySite, *const u8)> {
            let site = self.entry_site(pc, is_function)?;
            (site.offset < self.buffer.len())
                .then(|| (site, self.buffer.ptr(dynasmrt::AssemblyOffset(site.offset))))
        }

        /// entry_target plus the site index, for callers that cache the
        /// lookup and revalidate by identity instead of searching again.
        pub fn entry_target_indexed(
            &self,
            pc: usize,
            is_function: bool,
        ) -> Option<(usize, &EntrySite, *const u8)> {
            let index = if is_function && pc == 0 {
                self.entries
                    .iter()
                    .take(2)
                    .position(|site| site.pc == 0 && site.is_function)?
            } else {
                self.entries
                    .binary_search_by_key(&(pc, is_function), |site| (site.pc, site.is_function))
                    .ok()?
            };
            let site = &self.entries[index];
            (site.offset < self.buffer.len())
                .then(|| (index, site, self.buffer.ptr(dynasmrt::AssemblyOffset(site.offset))))
        }

        pub fn site_at(&self, index: usize) -> &EntrySite {
            &self.entries[index]
        }
        // Successful links keep the physical activation running. Break the
        // short-exit streak without changing the logical instruction counts.
        pub fn record_link(&self, pc: usize, is_function: bool, adaptive: bool, generation: u64) {
            let mut state = self
                .entry_site(pc, is_function)
                .expect("invalid linked entry")
                .backoff
                .borrow_mut();
            if adaptive {
                if state.generation != generation {
                    return;
                }
                state.generation = state.generation.wrapping_add(1);
            }
            state.last = None;
            state.streak = 0;
            state.delay = 0;
        }

        pub fn record_exit(
            &self,
            entry_pc: usize,
            is_function: bool,
            pc: usize,
            reason: u32,
            completed: u32,
            adaptive: bool,
            retry: bool,
            generation: u64,
        ) {
            self.entry_site(entry_pc, is_function)
                .expect("invalid JIT entry site")
                .backoff
                .borrow_mut()
                .exit(
                    pc,
                    reason,
                    completed,
                    adaptive,
                    retry,
                    generation,
                    // A straight-line function activation completing this few
                    // bytecodes cannot pay for native entry/exit; loop (OSR)
                    // segments keep the tighter limit because the same entry
                    // can run many iterations before exiting.
                    if is_function { 16 } else { 8 },
                );
        }
        /// The active segment must own this code before invocation and until
        /// exit or tail transfer. The result's resume_target is an internal
        /// entry or continuation from this exact Code.
        pub fn entrypoint(
            &self,
        ) -> unsafe extern "win64" fn(*mut u8, u32, *mut VM, *mut JitHelperResult) -> u64 {
            unsafe { std::mem::transmute(self.buffer.ptr(dynasmrt::AssemblyOffset(0))) }
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Route {
        SlotAccess,
        ScopeOp,
        CheckEmpty,
        Compare,
        StrictCompare,
        Call,
        GeneralCall,
        Return,
        Raise,
        Suspend,
        Store,
        DenseStore,
        Effectful,
        Mov,
        Immediate,
        Literal,
        Numeric,
        NumberBinary,
        BitNot,
        Bitwise,
        IncDec,
        AddSub,
        Mul,
        LogNot,
        Relational,
        Jump,
        Branch,
        TruthinessBranch,
        Vm,
    }

    impl Route {
        fn falls_through(self) -> bool {
            !matches!(self, Self::Vm | Self::Jump | Self::Return | Self::Raise | Self::Suspend)
        }

        fn uses_helper(self) -> bool {
            match self {
                Self::SlotAccess
                | Self::ScopeOp
                | Self::Compare
                | Self::StrictCompare
                | Self::Call
                | Self::GeneralCall
                | Self::Store
                | Self::Effectful
                | Self::Numeric
                | Self::NumberBinary
                | Self::TruthinessBranch
                | Self::LogNot
                | Self::AddSub
                | Self::Mul
                | Self::Relational => true,
                Self::Mov
                | Self::Immediate
                | Self::Literal
                | Self::CheckEmpty
                | Self::BitNot
                | Self::Bitwise
                | Self::IncDec
                | Self::Jump
                | Self::Return
                | Self::Raise
                | Self::Suspend
                | Self::Branch
                | Self::DenseStore
                | Self::Vm => false,
            }
        }
    }

    // This exhaustive classification is the single admission policy for emission,
    // resumption and helper-frame selection.
    fn route(
        instr: &dyn Instruction,
        tier: Option<crate::common::options::JitReadTier>,
        pc: usize,
        allowed_call_pc: Option<usize>,
    ) -> Route {
        use OpCode::*;

        use crate::common::options::JitReadTier::*;
        let opcode = instr.opcode();
        match opcode {
            GetNamedProperty => Route::SlotAccess,
            GetProperty => {
                if dense_index(tier) {
                    Route::SlotAccess
                } else {
                    Route::Vm
                }
            }
            LoadFromScope | StoreToScope | LoadConstant | LoadGlobal | LoadGlobalOrUnresolved => {
                Route::SlotAccess
            }
            LoadFromModule
            | StoreToModule
            | PopScope
            | CheckIteratorResultObject
            | TypeOf
            | GetSuperConstructor => Route::ScopeOp,
            CheckTdz | CheckThisInitialized | CheckSuperAlreadyCalled => Route::CheckEmpty,
            ToNumber | ToNumeric | Neg => Route::Numeric,
            BitNot => Route::BitNot,
            LooseEqual | LooseNotEqual => {
                if tier.is_none()
                    || matches!(
                        tier,
                        Some(
                            OwnNull
                                | MethodNull
                                | MethodProto
                                | MethodCall
                                | MethodBitAnd
                                | MethodSmiCompare
                        )
                    )
                {
                    Route::Compare
                } else {
                    Route::Vm
                }
            }
            CallWithReceiver => {
                if tier == Some(MethodProto)
                    || (tier.is_some() && allowed_call_pc.is_some_and(|allowed| pc != allowed))
                {
                    Route::Vm
                } else if matches!(tier, Some(MethodCall | MethodBitAnd | MethodSmiCompare))
                    && instr.get_raw_operand_unsigned(4) == 0
                {
                    Route::Call
                } else {
                    Route::GeneralCall
                }
            }
            Call | CallVarargs | CallMaybeEval | CallMaybeEvalVarargs | Construct
            | ConstructVarargs | DefaultSuperCall => Route::GeneralCall,
            Ret => Route::Return,
            Throw | Rethrow | ErrorConst | ThrowNewError => Route::Raise,
            GeneratorStart | Yield | Await => Route::Suspend,
            SetNamedProperty | DefineNamedProperty => Route::Store,
            SetProperty if tier.is_none() => Route::DenseStore,
            SetArrayProperty if tier.is_none() => Route::DenseStore,
            SetArrayProperty => Route::Effectful,
            SetProperty => Route::Effectful,
            ToString
            | ToPropertyKey
            | ToObject
            | NewObject
            | NewArray
            | NewRegExp
            | NewClosure
            | NewAsyncClosure
            | DefineProperty
            | DeleteProperty
            | CopyDataProperties
            | NewForInIterator
            | ForInNext
            | GetIterator
            | IteratorNext
            | IteratorUnpackResult
            | IteratorClose
            | In
            | InstanceOf
            | GetMethod
            | SetPrototypeOf
            | GetSuperProperty
            | GetNamedSuperProperty
            | SetSuperProperty
            | GetPrivateProperty
            | SetPrivateProperty
            | DefinePrivateProperty
            | StoreGlobal
            | LoadDynamic
            | LoadDynamicOrUnresolved
            | StoreDynamic
            | DeleteBinding
            | PushLexicalScope
            | PushFunctionScope
            | PushWithScope
            | DupScope
            | NewMappedArguments
            | NewUnmappedArguments
            | RestParameter
            | NewClass
            | NewAccessor
            | NewPrivateSymbol
            | ImportMeta
            | DynamicImport
            | NewGenerator
            | NewAsyncGenerator
            | GetAsyncIterator
            | AsyncIteratorCloseStart
            | AsyncIteratorCloseFinish
            | NewPromise
            | ResolvePromise
            | RejectPromise => Route::Effectful,
            Mov => Route::Mov,
            LoadImmediate => Route::Immediate,
            LoadTrue | LoadFalse | LoadUndefined | LoadNull | LoadEmpty => Route::Literal,
            BitAnd
            | BitAndImm
            | BitOr
            | BitOrImm
            | BitXor
            | BitXorImm
            | ShiftLeft
            | ShiftLeftImm
            | ShiftRightArithmetic
            | ShiftRightArithmeticImm
            | ShiftRightLogical
            | ShiftRightLogicalImm => {
                if tier.is_none() || matches!(tier, Some(MethodBitAnd | MethodSmiCompare)) {
                    Route::Bitwise
                } else {
                    Route::Vm
                }
            }
            Inc | Dec => Route::IncDec,
            Add | Sub | AddImm | SubImm => Route::AddSub,
            Div | DivImm | Rem | RemImm | Exp => Route::NumberBinary,
            Mul => {
                if dense_mul(tier) {
                    Route::Mul
                } else {
                    Route::Vm
                }
            }
            MulImm => {
                if dense_mul(tier)
                    && (tier.is_none()
                        || matches!(
                            tier,
                            Some(
                                StringOwnMulImm
                                    | MethodNull
                                    | MethodProto
                                    | MethodCall
                                    | MethodBitAnd
                                    | MethodSmiCompare
                            )
                        ))
                {
                    Route::Mul
                } else {
                    Route::Vm
                }
            }
            LogNot => {
                if tier.is_none()
                    || matches!(
                        tier,
                        Some(
                            DenseMulNot
                                | StringOwn
                                | StringOwnMulImm
                                | MethodNull
                                | MethodProto
                                | MethodCall
                                | MethodBitAnd
                                | MethodSmiCompare
                        )
                    )
                {
                    Route::LogNot
                } else {
                    Route::Vm
                }
            }
            LessThan | LessThanOrEqual | GreaterThan | GreaterThanOrEqual => Route::Relational,
            StrictEqual | StrictNotEqual => Route::StrictCompare,
            Jump | JumpConstant => Route::Jump,
            JumpTrue
            | JumpFalse
            | JumpTrueConstant
            | JumpFalseConstant
            | JumpNotUndefined
            | JumpNotUndefinedConstant
            | JumpNullish
            | JumpNullishConstant
            | JumpNotNullish
            | JumpNotNullishConstant => Route::Branch,
            JumpToBooleanTrue
            | JumpToBooleanFalse
            | JumpToBooleanTrueConstant
            | JumpToBooleanFalseConstant => Route::TruthinessBranch,
            WidePrefix | ExtraWidePrefix => Route::Vm,
        }
    }

    /// Inline double arithmetic for the numeric slow path and Div.
    ///
    /// Value encoding: SMI tag 0x8001, canonical NaN tag 0x8007, other
    /// non-number tags are 0 (pointer) and 0x8002..=0x8006 (bool/null/
    /// empty/undefined and unused NaN variants, which stored values never
    /// carry because Value::number canonicalizes NaN). Everything else is
    /// a double stored bitwise-negated, on either side of 0x8001 (the
    /// sign bit flips with the negation). Non-numbers branch to `fallback`
    /// (the guard exit), exactly where the helper's empty result went.
    /// Results are re-canonicalized like Value::number: integral results
    /// in i32 range store as SMI (except -0), NaN stores canonical.
    /// RCX (frame) and EDX (budget) are preserved; no allocation occurs.
    #[allow(clippy::too_many_arguments)]
    fn emit_numeric_inline(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        dest: i32,
        lhs: i32,
        rhs: Result<i64, i32>,
        op: i32,
        fallback: dynasmrt::DynamicLabel,
        after: Option<dynasmrt::DynamicLabel>,
        trap: dynasmrt::DynamicLabel,
    ) {
        let fallthrough = after.is_none();
        let after = after.unwrap_or_else(|| ops.new_dynamic_label());
        let _ = trap;
        let lhs_smi = ops.new_dynamic_label();
        let lhs_nan = ops.new_dynamic_label();
        let lhs_double = ops.new_dynamic_label();
        let lhs_done = ops.new_dynamic_label();
        dynasm!(ops
            ; mov rax, QWORD [rcx+lhs]
            ; mov r8, rax ; shr r8, BYTE 48
            ; cmp r8d, 0x8001 ; je =>lhs_smi
            ; cmp r8d, 0x8007 ; je =>lhs_nan
            ; test r8d, r8d ; jz =>fallback
            ; cmp r8d, 0x8002 ; jb =>lhs_double
            ; cmp r8d, 0x8006 ; jbe =>fallback
            ; =>lhs_double ; movq xmm0, rax ; pcmpeqd xmm1, xmm1 ; xorpd xmm0, xmm1
            ; jmp =>lhs_done
            ; =>lhs_nan ; mov rax, QWORD f64::NAN.to_bits() as i64 ; movq xmm0, rax
            ; jmp =>lhs_done
            ; =>lhs_smi ; movsxd rax, eax ; cvtsi2sd xmm0, rax
            ; =>lhs_done);
        match rhs {
            Ok(bits) if (bits as u64) >> 48 == 0x8001 => {
                let payload = bits as i32;
                dynasm!(ops ; mov r10d, payload ; movsxd r10, r10d ; cvtsi2sd xmm1, r10);
            }
            Ok(bits) => {
                dynasm!(ops ; mov r10, QWORD bits ; movq xmm1, r10
                    ; pcmpeqd xmm2, xmm2 ; xorpd xmm1, xmm2);
            }
            Err(r) => {
                let rhs_smi = ops.new_dynamic_label();
                let rhs_nan = ops.new_dynamic_label();
                let rhs_double = ops.new_dynamic_label();
                let rhs_done = ops.new_dynamic_label();
                dynasm!(ops
                    ; mov r10, QWORD [rcx+r]
                    ; mov r8, r10 ; shr r8, BYTE 48
                    ; cmp r8d, 0x8001 ; je =>rhs_smi
                    ; cmp r8d, 0x8007 ; je =>rhs_nan
                    ; test r8d, r8d ; jz =>fallback
                    ; cmp r8d, 0x8002 ; jb =>rhs_double
                    ; cmp r8d, 0x8006 ; jbe =>fallback
                    ; =>rhs_double ; movq xmm1, r10 ; pcmpeqd xmm2, xmm2 ; xorpd xmm1, xmm2
                    ; jmp =>rhs_done
                    ; =>rhs_nan ; mov r10, QWORD f64::NAN.to_bits() as i64 ; movq xmm1, r10
                    ; jmp =>rhs_done
                    ; =>rhs_smi ; movsxd r10, r10d ; cvtsi2sd xmm1, r10
                    ; =>rhs_done);
            }
        }
        if op >= 6 {
            let store_false = ops.new_dynamic_label();
            dynasm!(ops ; ucomisd xmm0, xmm1 ; jp =>store_false);
            match op {
                6 => dynasm!(ops ; setb r9b),
                7 => dynasm!(ops ; setbe r9b),
                8 => dynasm!(ops ; seta r9b),
                _ => dynasm!(ops ; setae r9b),
            }
            let false_bits = Value::bool(false).as_raw_bits() as i64;
            dynasm!(ops ; movzx r9d, r9b ; mov rax, QWORD false_bits
                ; or rax, r9 ; mov QWORD [rcx+dest], rax ; jmp =>after
                ; =>store_false ; mov rax, QWORD false_bits
                ; mov QWORD [rcx+dest], rax ; jmp =>after);
            if fallthrough {
                dynasm!(ops ; =>after);
            }
            return;
        }
        match op {
            0 => dynasm!(ops ; divsd xmm0, xmm1),
            3 => dynasm!(ops ; addsd xmm0, xmm1),
            4 => dynasm!(ops ; subsd xmm0, xmm1),
            5 => dynasm!(ops ; mulsd xmm0, xmm1),
            _ => unreachable!("rem/exp stay on the helper"),
        }
        let canonical_nan = ops.new_dynamic_label();
        let double_store = ops.new_dynamic_label();
        let smi_store = ops.new_dynamic_label();
        let tag = Value::raw_smi(0).as_raw_bits() as i64;
        let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
        dynasm!(ops
            ; ucomisd xmm0, xmm0 ; jp =>canonical_nan
            ; cvttsd2si r9, xmm0
            ; cmp r9, 2147483647 ; jg =>double_store
            ; cmp r9, -2147483648 ; jl =>double_store
            ; cvtsi2sd xmm1, r9 ; ucomisd xmm0, xmm1 ; jne =>double_store
            ; test r9, r9 ; jnz =>smi_store
            ; movq rax, xmm0 ; test rax, rax ; js =>double_store
            ; =>smi_store ; mov r9d, r9d ; mov rax, QWORD tag ; or rax, r9
            ; mov QWORD [rcx+dest], rax ; jmp =>after
            ; =>canonical_nan ; mov rax, QWORD nan_bits
            ; mov QWORD [rcx+dest], rax ; jmp =>after
            ; =>double_store ; movq rax, xmm0 ; not rax
            ; mov QWORD [rcx+dest], rax ; jmp =>after);
        if fallthrough {
            dynasm!(ops ; =>after);
        }
    }

    /// Shared entry of the typed array subroutines.
    ///
    /// In: RAX receiver, R8 its shape, R9 key value. Out: R8D kind minus the
    /// first typed array kind, R9 index, R11 address of element zero. Jumps to
    /// `miss` unless the receiver is a fixed-length typed array and the index
    /// is in bounds of a live buffer. Clobbers RAX.
    fn emit_typed_array_address(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        miss: dynasmrt::DynamicLabel,
    ) {
        use jit_bridge::typed_array as layout;

        use crate::runtime::HeapItemKind;
        let first = HeapItemKind::Int8ArrayObject as i32;
        let last = HeapItemKind::Float64ArrayObject as i32 - first;
        let buffer = layout::BUFFER_OFFSET as i32;
        let byte_length = layout::BYTE_LENGTH_VALUE_OFFSET as i32;
        let length_tag = layout::ARRAY_LENGTH_TAG_OFFSET as i32;
        let length = layout::ARRAY_LENGTH_VALUE_OFFSET as i32;
        let byte_offset = layout::BYTE_OFFSET_OFFSET as i32;
        let buffer_length = layout::BUFFER_BYTE_LENGTH_OFFSET as i32;
        let buffer_data = layout::BUFFER_DATA_OFFSET as i32;
        let bytes = layout::BYTE_ARRAY_DATA_OFFSET as i32;
        dynasm!(ops
            ; movzx r8d, BYTE [r8+16]
            ; sub r8d, first ; cmp r8d, last ; ja =>miss
            ; mov r11, r9 ; shr r11, BYTE 48
            ; cmp r11d, 0x8001 ; jne =>miss
            // A negative index becomes a large unsigned one.
            ; mov r9d, r9d
            ; cmp QWORD [rax+length_tag], BYTE 0 ; je =>miss
            ; cmp r9, QWORD [rax+length] ; jae =>miss
            ; mov r11, QWORD [rax+buffer]
            // A resizable buffer may have shrunk below the array's end,
            // which makes every index invalid.
            ; mov r11, QWORD [r11+buffer_length]
            ; sub r11, QWORD [rax+byte_offset] ; jb =>miss
            ; cmp r11, QWORD [rax+byte_length] ; jb =>miss
            ; mov r11, QWORD [rax+buffer]
            ; mov r11, QWORD [r11+buffer_data]
            ; test r11, r11 ; jz =>miss
            ; add r11, QWORD [rax+byte_offset]
            ; add r11, bytes);
    }

    /// Kind relative to the first typed array kind, as left in R8D.
    fn typed_array_kind(kind: crate::runtime::HeapItemKind) -> i8 {
        kind as i8 - crate::runtime::HeapItemKind::Int8ArrayObject as i8
    }

    /// Subroutine: read a typed array element.
    ///
    /// In: RAX receiver, R8 its shape, R9 key value. Out: RAX the canonical
    /// value with carry clear, or carry set to take the helper. BigInt
    /// elements allocate and Float16 is rare, so both take the helper.
    /// Preserves RCX (frame) and EDX (budget).
    fn emit_typed_array_get(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        entry: dynasmrt::DynamicLabel,
    ) {
        use crate::runtime::HeapItemKind::*;
        let kind = typed_array_kind;
        let miss = ops.new_dynamic_label();
        let tag = Value::raw_smi(0).as_raw_bits() as i64;
        let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
        dynasm!(ops ; =>entry);
        emit_typed_array_address(ops, miss);
        dynasm!(ops
            ; cmp r8b, kind(Float64ArrayObject) ; je >f64
            ; cmp r8b, kind(UInt8ArrayObject) ; je >u8
            ; cmp r8b, kind(Int32ArrayObject) ; je >i32
            ; cmp r8b, kind(Float32ArrayObject) ; je >f32
            ; cmp r8b, kind(UInt32ArrayObject) ; je >u32
            ; cmp r8b, kind(UInt16ArrayObject) ; je >u16
            ; cmp r8b, kind(UInt8ClampedArrayObject) ; je >u8
            ; cmp r8b, kind(Int16ArrayObject) ; je >i16
            ; cmp r8b, kind(Int8ArrayObject) ; je >i8
            ; =>miss ; stc ; ret
            ; i8: ; movsx eax, BYTE [r11+r9] ; jmp >smi
            ; i16: ; movsx eax, WORD [r11+r9*2] ; jmp >smi
            ; u16: ; movzx eax, WORD [r11+r9*2] ; jmp >smi
            ; u32: ; mov eax, DWORD [r11+r9*4] ; test eax, eax ; jns >smi
            ; xorps xmm0, xmm0 ; cvtsi2sd xmm0, rax ; jmp >double
            ; i32: ; mov eax, DWORD [r11+r9*4] ; jmp >smi
            ; u8: ; movzx eax, BYTE [r11+r9]
            ; smi: ; mov r8, QWORD tag ; or rax, r8 ; clc ; ret
            ; f32: ; xorps xmm0, xmm0 ; cvtss2sd xmm0, DWORD [r11+r9*4] ; jmp >number
            ; f64: ; movsd xmm0, QWORD [r11+r9*8]
            // Canonicalize like Value::number: NaN has one encoding and
            // integral i32 values except -0 are SMIs.
            ; number:
            ; ucomisd xmm0, xmm0 ; jp >nan
            ; cvttsd2si eax, xmm0
            ; xorps xmm1, xmm1 ; cvtsi2sd xmm1, eax
            ; ucomisd xmm0, xmm1 ; jne >double
            ; test eax, eax ; jnz <smi
            ; movq r8, xmm0 ; test r8, r8 ; jns <smi
            ; double: ; movq rax, xmm0 ; not rax ; clc ; ret
            ; nan: ; mov rax, QWORD nan_bits ; clc ; ret);
    }

    /// Subroutine: store a number to a typed array element.
    ///
    /// In: RAX receiver, R8 its shape, R9 key value, R10 value. Carry clear if
    /// stored, set to take the helper. The helper handles everything that is
    /// not a plain in bounds number store, including clamping a double and
    /// doubles outside the i64 range. Preserves RCX (frame) and EDX (budget).
    fn emit_typed_array_set(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        entry: dynasmrt::DynamicLabel,
    ) {
        use crate::runtime::HeapItemKind::*;
        let kind = typed_array_kind;
        let miss = ops.new_dynamic_label();
        dynasm!(ops ; =>entry);
        emit_typed_array_address(ops, miss);
        dynasm!(ops
            ; mov rax, r10 ; shr rax, BYTE 48
            ; cmp eax, 0x8001 ; je >smi
            // Pointers, bool, null, empty and undefined are not numbers.
            // NaN (0x8007) decodes like any double.
            ; test eax, eax ; jz =>miss
            ; cmp eax, 0x8002 ; jb >decode
            ; cmp eax, 0x8006 ; jbe =>miss
            ; decode:
            ; not r10 ; movq xmm0, r10
            ; cmp r8b, kind(Float64ArrayObject) ; je >f64
            ; cmp r8b, kind(Float32ArrayObject) ; je >f32
            ; cmp r8b, kind(UInt8ClampedArrayObject) ; je =>miss
            // Modular conversion keeps the low bits of the truncated value.
            // Out of range and NaN give i64::MIN.
            ; cvttsd2si r10, xmm0
            ; mov rax, QWORD i64::MIN ; cmp r10, rax ; je =>miss
            ; jmp >integer
            ; smi:
            ; cmp r8b, kind(Float64ArrayObject) ; je >smi_float
            ; cmp r8b, kind(Float32ArrayObject) ; je >smi_float
            ; cmp r8b, kind(UInt8ClampedArrayObject) ; jne >integer
            ; xor eax, eax
            ; test r10d, r10d ; cmovs r10d, eax
            ; mov eax, 255
            ; cmp r10d, eax ; cmovg r10d, eax
            ; jmp >store8
            ; smi_float:
            ; xorps xmm0, xmm0 ; cvtsi2sd xmm0, r10d
            ; cmp r8b, kind(Float32ArrayObject) ; je >f32
            ; f64: ; movsd QWORD [r11+r9*8], xmm0 ; clc ; ret
            ; f32: ; cvtsd2ss xmm0, xmm0 ; movss DWORD [r11+r9*4], xmm0 ; clc ; ret
            ; integer:
            ; cmp r8b, kind(UInt8ArrayObject) ; je >store8
            ; cmp r8b, kind(Int8ArrayObject) ; je >store8
            ; cmp r8b, kind(Int32ArrayObject) ; je >store32
            ; cmp r8b, kind(UInt32ArrayObject) ; je >store32
            ; cmp r8b, kind(UInt16ArrayObject) ; je >store16
            ; cmp r8b, kind(Int16ArrayObject) ; je >store16
            ; =>miss ; stc ; ret
            ; store8: ; mov BYTE [r11+r9], r10b ; clc ; ret
            ; store16: ; mov WORD [r11+r9*2], r10w ; clc ; ret
            ; store32: ; mov DWORD [r11+r9*4], r10d ; clc ; ret);
    }

    /// Canonicalize frame slots that may hold a non-canonical double
    /// (integral value in double encoding, from delayed
    /// canonicalization). Safe on any slot contents: pointers, SMI,
    /// bool/null/empty/undefined, canonical NaN, -0, non-integral and
    /// out-of-i32-range doubles are left untouched; an integral
    /// in-range double becomes SMI, exactly Value::number. Raw NaN
    /// encodings are never stored (their tag would collide with
    /// SMI/bool tags), so NaN here is always canonical. Preserves
    /// RCX (frame) and EDX (budget); scratch RAX/R8/R9/XMM0/XMM1.
    fn emit_canonicalize_slots(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        slots: &[i32],
    ) {
        let tag = Value::raw_smi(0).as_raw_bits() as i64;
        for &slot in slots {
            let done = ops.new_dynamic_label();
            let smi_store = ops.new_dynamic_label();
            dynasm!(ops
                ; mov rax, QWORD [rcx+slot]
                ; mov r8, rax ; shr r8, BYTE 48
                ; test r8d, r8d ; jz =>done
                ; cmp r8d, 0x8001 ; jb >is_double
                ; cmp r8d, 0x8007 ; jbe =>done
                ; is_double:
                ; movq xmm0, rax ; pcmpeqd xmm1, xmm1 ; xorpd xmm0, xmm1
                ; cvttsd2si r9, xmm0
                ; cmp r9, 2147483647 ; jg =>done
                ; cmp r9, -2147483648 ; jl =>done
                ; cvtsi2sd xmm1, r9 ; ucomisd xmm0, xmm1 ; jne =>done
                ; test r9, r9 ; jnz =>smi_store
                ; movq rax, xmm0 ; test rax, rax ; js =>done
                ; =>smi_store ; mov r9d, r9d ; mov rax, QWORD tag ; or rax, r9
                ; mov QWORD [rcx+slot], rax
                ; =>done);
        }
    }

    /// Load a proven-double slot into an XMM register. The slot holds
    /// either a double encoding or canonical NaN; bitwise negation
    /// decodes both (canonical NaN negates to the canonical NaN f64).
    macro_rules! load_double {
        ($ops:expr, $slot:expr, $xmm:ident) => {{
            let slot = $slot;
            dynasm!($ops ; mov rax, QWORD [rcx+slot] ; movq $xmm, rax
                ; pcmpeqd xmm2, xmm2 ; xorpd $xmm, xmm2);
        }};
    }

    /// Store XMM0 to a slot as a (possibly non-canonical) double:
    /// canonicalization is delayed until an escape point, except NaN
    /// which is stored canonical immediately because a raw NaN
    /// encoding's tag collides with SMI/bool tags. -0 keeps its sign
    /// in the double encoding, as Value::number requires.
    fn emit_store_double_delayed(ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>, dest: i32) {
        let nan_store = ops.new_dynamic_label();
        let done = ops.new_dynamic_label();
        let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
        dynasm!(ops
            ; ucomisd xmm0, xmm0 ; jp =>nan_store
            ; movq rax, xmm0 ; not rax
            ; mov QWORD [rcx+dest], rax ; jmp =>done
            ; =>nan_store ; mov rax, QWORD nan_bits
            ; mov QWORD [rcx+dest], rax
            ; =>done);
    }

    #[derive(Clone, Copy)]
    enum DoubleOperand {
        /// Slot proven to hold a double encoding or canonical NaN.
        Proven(i32),
        /// Slot of unknown type: classify, non-number falls back.
        Unknown(i32),
        /// Immediate integer value.
        Imm(i32),
        /// Known double constant bits (LoadConstant producer).
        ConstDouble(i64),
    }

    /// Double arithmetic/comparison with at least one proven-double
    /// operand. Result canonicalization is delayed (see
    /// emit_store_double_delayed); relational results are canonical
    /// bools. Op codes match emit_numeric_inline: 0 div, 3 add,
    /// 4 sub, 5 mul, 6..9 relational.
    fn emit_double_binary(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        dest: i32,
        lhs: DoubleOperand,
        rhs: DoubleOperand,
        op: i32,
        fallback: dynasmrt::DynamicLabel,
        fused: Option<(dynasmrt::DynamicLabel, dynasmrt::DynamicLabel, bool)>,
    ) {
        for (operand, is_lhs) in [(lhs, true), (rhs, false)] {
            match operand {
                DoubleOperand::Proven(slot) => {
                    if is_lhs {
                        load_double!(ops, slot, xmm0);
                    } else {
                        load_double!(ops, slot, xmm1);
                    }
                }
                DoubleOperand::Imm(value) => {
                    let bits = f64::from(value).to_bits() as i64;
                    if is_lhs {
                        dynasm!(ops ; mov rax, QWORD bits ; movq xmm0, rax);
                    } else {
                        dynasm!(ops ; mov rax, QWORD bits ; movq xmm1, rax);
                    }
                }
                DoubleOperand::ConstDouble(bits) => {
                    if is_lhs {
                        dynasm!(ops ; mov rax, QWORD bits ; movq xmm0, rax);
                    } else {
                        dynasm!(ops ; mov rax, QWORD bits ; movq xmm1, rax);
                    }
                }
                DoubleOperand::Unknown(slot) => {
                    let smi = ops.new_dynamic_label();
                    let done = ops.new_dynamic_label();
                    dynasm!(ops
                        ; mov rax, QWORD [rcx+slot]
                        ; mov r8, rax ; shr r8, BYTE 48
                        ; cmp r8d, 0x8001 ; je =>smi
                        ; test r8d, r8d ; jz =>fallback
                        ; cmp r8d, 0x8002 ; jb >is_double
                        ; cmp r8d, 0x8006 ; jbe =>fallback
                        ; is_double:);
                    if is_lhs {
                        dynasm!(ops ; movq xmm0, rax ; pcmpeqd xmm2, xmm2
                            ; xorpd xmm0, xmm2 ; jmp =>done);
                    } else {
                        dynasm!(ops ; movq xmm1, rax ; pcmpeqd xmm2, xmm2
                            ; xorpd xmm1, xmm2 ; jmp =>done);
                    }
                    dynasm!(ops ; =>smi ; movsxd rax, eax);
                    if is_lhs {
                        dynasm!(ops ; cvtsi2sd xmm0, rax);
                    } else {
                        dynasm!(ops ; cvtsi2sd xmm1, rax);
                    }
                    dynasm!(ops ; =>done);
                }
            }
        }
        if op >= 6 {
            let false_store = ops.new_dynamic_label();
            let done = ops.new_dynamic_label();
            let false_bits = Value::bool(false).as_raw_bits() as i64;
            dynasm!(ops ; ucomisd xmm0, xmm1 ; jp =>false_store);
            match op {
                6 => dynasm!(ops ; setb r9b),
                7 => dynasm!(ops ; setbe r9b),
                8 => dynasm!(ops ; seta r9b),
                _ => dynasm!(ops ; setae r9b),
            }
            // lea/mov preserve the ucomisd flags for the fused jump.
            dynasm!(ops ; movzx r9d, r9b ; mov rax, QWORD false_bits
                ; lea rax, [rax+r9] ; mov QWORD [rcx+dest], rax);
            if let Some((target, next, jump_on_true)) = fused {
                let (taken, other) = if jump_on_true {
                    (target, next)
                } else {
                    (next, target)
                };
                match op {
                    6 => dynasm!(ops ; jb =>taken),
                    7 => dynasm!(ops ; jbe =>taken),
                    8 => dynasm!(ops ; ja =>taken),
                    _ => dynasm!(ops ; jae =>taken),
                }
                dynasm!(ops ; jmp =>other
                    ; =>false_store ; mov rax, QWORD false_bits
                    ; mov QWORD [rcx+dest], rax ; jmp =>other);
            } else {
                dynasm!(ops ; jmp =>done
                    ; =>false_store ; mov rax, QWORD false_bits
                    ; mov QWORD [rcx+dest], rax
                    ; =>done);
            }
            return;
        }
        match op {
            0 => dynasm!(ops ; divsd xmm0, xmm1),
            3 => dynasm!(ops ; addsd xmm0, xmm1),
            4 => dynasm!(ops ; subsd xmm0, xmm1),
            5 => dynasm!(ops ; mulsd xmm0, xmm1),
            _ => unreachable!("double binary op"),
        }
        emit_store_double_delayed(ops, dest);
    }

    // The helper returns its status in EAX. Its caller has restored EDX from
    // the saved budget. Only a preflight miss can replay the bytecode.
    fn emit_effect_exit(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        successor: Option<dynasmrt::DynamicLabel>,
        retry_pc: Option<u32>,
        after_pc: i32,
        handoff_pc: Option<i32>,
        direct_link_stub: Option<dynasmrt::DynamicLabel>,
    ) {
        let Some(stub) = direct_link_stub else {
            // Every helper call ends like this, so the rest is shared.
            if let Some(successor) = successor {
                dynasm!(ops ; mov rcx, QWORD [rsp+40]
                    ; cmp eax, super::JIT_RESUME_NATIVE as i32 ; je =>successor);
            }
            let retry_pc = retry_pc.unwrap_or(after_pc as u32);
            debug_assert!(handoff_pc.is_none_or(|pc| pc as u32 == retry_pc));
            let pcs = (u64::from(retry_pc) << 32) | u64::from(after_pc as u32);
            dynasm!(ops ; mov r8, QWORD pcs as i64 ; jmp ->effect_exit);
            return;
        };
        if let Some(successor) = successor {
            dynasm!(ops ; cmp eax, super::JIT_RESUME_NATIVE as i32
                ; jne >effect_exit ; mov rcx, QWORD [rsp+40] ; jmp =>successor
                ; effect_exit:);
        }
        if let Some(pc) = retry_pc {
            let retry = ((JitExitKind::PreflightMiss as u64) << 32 | u64::from(pc)) as i64;
            dynasm!(ops ; cmp eax, JitExitKind::PreflightMiss as i32 ; jne >committed
                ; mov rax, QWORD retry ; jmp >exit ; committed:);
        }
        if let Some(pc) = handoff_pc {
            dynasm!(ops ; cmp eax, JitExitKind::FrameHandoff as i32 ; jne >ordinary_exit
                ; shl rax, BYTE 32 ; or rax, pc);
            dynasm!(ops ; jmp =>stub);
            dynasm!(ops ; ordinary_exit:);
        }
        dynasm!(ops ; shl rax, BYTE 32 ; or rax, after_pc ; jmp >exit);
    }

    /// What the interpreter saw at a named property read, as far as generated code
    /// can test for it. The collector discards the code, and so the pointers in it.
    fn known_reads(
        function: HeapPtr<BytecodeFunction>,
        cache_index: usize,
    ) -> Vec<GetNamedPropertyCache> {
        let Some(caches) = function
            .caches_ptr()
            .filter(|caches| cache_index < caches.len())
        else {
            return vec![];
        };
        let cache = caches.get(cache_index);
        let entries = match &cache {
            Cache::Polymorphic(caches) => caches.as_slice(),
            cache => std::slice::from_ref(cache),
        };
        let read = |entry: &Cache| match entry {
            Cache::GetNamedProperty(
                read @ (GetNamedPropertyCache::Proto { is_accessor: false, .. }
                | GetNamedPropertyCache::Own { is_accessor: false, .. }
                | GetNamedPropertyCache::ArrayLength
                | GetNamedPropertyCache::StringLength),
            ) => Some(*read),
            _ => None,
        };
        entries.iter().filter_map(read).collect()
    }

    /// The same for a store.
    fn known_writes(
        function: HeapPtr<BytecodeFunction>,
        cache_index: usize,
    ) -> Vec<SetNamedPropertyCache> {
        let Some(caches) = function
            .caches_ptr()
            .filter(|caches| cache_index < caches.len())
        else {
            return vec![];
        };
        let cache = caches.get(cache_index);
        let entries = match &cache {
            Cache::Polymorphic(caches) => caches.as_slice(),
            cache => std::slice::from_ref(cache),
        };
        let write = |entry: &Cache| match entry {
            Cache::SetNamedProperty(
                write @ (SetNamedPropertyCache::Own { is_accessor: false, .. }
                | SetNamedPropertyCache::TransitionStore { .. }),
            ) => Some(*write),
            _ => None,
        };
        entries.iter().filter_map(write).collect()
    }

    /// Store the value at a frame offset. RAX is the receiver, a pointer.
    fn emit_known_write(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        write: SetNamedPropertyCache,
        value: i32,
        slow: dynasmrt::DynamicLabel,
        patch_sites: &mut Vec<(usize, u32, u32, u32, u32, u32)>,
    ) {
        let mut check_shape = |ops: &mut VecAssembler<_>, shape: usize| {
            dynasm!(ops ; mov r10, QWORD shape as i64);
            mark_ref(ops, patch_sites, HEAP_REF);
            dynasm!(ops ; cmp QWORD [rax], r10 ; jne =>slow);
        };
        match write {
            SetNamedPropertyCache::Own { shape, location, .. } => {
                check_shape(ops, shape.as_ptr().addr());
                dynasm!(ops ; mov r11, QWORD [rcx+value]);
                match location {
                    CachedPropertyLocation::Inline { byte_offset } => {
                        dynasm!(ops ; mov QWORD [rax+i32::from(byte_offset)], r11);
                    }
                    CachedPropertyLocation::External { byte_offset } => {
                        dynasm!(ops ; mov rax, QWORD [rax+8]
                            ; mov QWORD [rax+i32::from(byte_offset)], r11);
                    }
                }
            }
            SetNamedPropertyCache::TransitionStore { shape, guard, new_shape, location } => {
                check_shape(ops, shape.as_ptr().addr());
                if let Some(guard) = guard {
                    // The guard cell has a boolean at 8, whose payload is the low byte.
                    dynasm!(ops ; mov r8, QWORD guard.inner_ptr() as i64);
                    mark_ref(ops, patch_sites, HEAP_REF);
                    dynasm!(ops
                        ; cmp BYTE [r8+8], BYTE 0 ; je =>slow);
                }
                match location {
                    PropertyLocation::Inline { byte_offset } => {
                        dynasm!(ops
                            ; mov r11, QWORD [rcx+value]
                            ; mov QWORD [rax+byte_offset as i32], r11);
                    }
                    PropertyLocation::ExternalArray { index } => {
                        let index = index as i32;
                        // Length at 8, capacity at 16, elements at 24.
                        dynasm!(ops
                            ; mov r8, QWORD [rax+8]
                            ; cmp QWORD [r8+8], index ; jne =>slow
                            ; cmp QWORD [r8+16], index ; jbe =>slow
                            ; mov r11, QWORD [rcx+value]
                            ; mov QWORD [r8+index*8+24], r11
                            ; inc QWORD [r8+8]);
                    }
                }
                dynasm!(ops ; mov r10, QWORD new_shape.as_ptr().addr() as i64);
                mark_ref(ops, patch_sites, HEAP_REF);
                dynasm!(ops ; mov QWORD [rax], r10);
            }
            SetNamedPropertyCache::ProtoAccessor { .. } => {
                unreachable!("excluded by known_writes")
            }
        }
    }

    /// The accessors among the properties the interpreter saw.
    fn known_getters(
        function: HeapPtr<BytecodeFunction>,
        cache_index: usize,
    ) -> Vec<GetNamedPropertyCache> {
        let Some(caches) = function
            .caches_ptr()
            .filter(|caches| cache_index < caches.len())
        else {
            return vec![];
        };
        let cache = caches.get(cache_index);
        let entries = match &cache {
            Cache::Polymorphic(caches) => caches.as_slice(),
            cache => std::slice::from_ref(cache),
        };
        let getter = |entry: &Cache| match entry {
            Cache::GetNamedProperty(
                read @ (GetNamedPropertyCache::Proto { is_accessor: true, .. }
                | GetNamedPropertyCache::Own { is_accessor: true, .. }),
            ) => Some(*read),
            _ => None,
        };
        entries.iter().filter_map(getter).collect()
    }

    /// RAX is the receiver, a pointer, and stays that until nothing can miss any
    /// more. Leaves the value in RAX.
    fn emit_known_read(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        read: GetNamedPropertyCache,
        slow: dynasmrt::DynamicLabel,
        patch_sites: &mut Vec<(usize, u32, u32, u32, u32, u32)>,
    ) {
        use crate::runtime::HeapItemKind;
        let smi_bits = Value::raw_smi(0).as_raw_bits() as i64;
        let (shape, location) = match read {
            GetNamedPropertyCache::Own { shape, location, .. }
            | GetNamedPropertyCache::Proto { shape, location, .. } => (shape, location),
            GetNamedPropertyCache::ArrayLength => {
                dynasm!(ops
                    ; mov r8, QWORD [rax]
                    ; cmp BYTE [r8+16], HeapItemKind::ArrayObject as i8 ; jne =>slow
                    ; mov r9, QWORD [rax+16]
                    ; mov r8, QWORD [r9]
                    ; cmp BYTE [r8+16], HeapItemKind::DenseArrayProperties as i8 ; jne =>slow
                    ; mov eax, DWORD [r9+8]
                    ; mov r8, QWORD smi_bits ; or rax, r8);
                return;
            }
            GetNamedPropertyCache::StringLength => {
                dynasm!(ops
                    ; mov r8, QWORD [rax]
                    ; cmp BYTE [r8+16], HeapItemKind::StringValue as i8 ; jne =>slow
                    ; mov r9d, DWORD [rax+8]
                    ; test r9d, r9d ; js =>slow
                    ; mov eax, r9d
                    ; mov r8, QWORD smi_bits ; or rax, r8);
                return;
            }
            GetNamedPropertyCache::NotFound { .. } => unreachable!("excluded by the callers"),
        };
        dynasm!(ops ; mov r10, QWORD shape.as_ptr().addr() as i64);
        mark_ref(ops, patch_sites, HEAP_REF);
        dynasm!(ops ; cmp QWORD [rax], r10 ; jne =>slow);
        if let GetNamedPropertyCache::Proto { guard, proto, .. } = read {
            // The guard cell has a boolean at 8, whose payload is the low byte.
            dynasm!(ops ; mov r8, QWORD guard.inner_ptr() as i64);
            mark_ref(ops, patch_sites, HEAP_REF);
            dynasm!(ops
                ; cmp BYTE [r8+8], BYTE 0 ; je =>slow
                ; mov rax, QWORD proto.as_ptr().addr() as i64);
            mark_ref(ops, patch_sites, HEAP_REF);
        }
        match location {
            CachedPropertyLocation::Inline { byte_offset } => {
                dynasm!(ops ; mov rax, QWORD [rax+i32::from(byte_offset)]);
            }
            CachedPropertyLocation::External { byte_offset } => {
                dynasm!(ops ; mov rax, QWORD [rax+8]
                    ; mov rax, QWORD [rax+i32::from(byte_offset)]);
            }
        }
    }

    /// What the shared part of a named property read or store needs to know about the site.
    /// It is stored in the code, where generated code reads it by these offsets.
    struct NamedSite {
        /// Frame offsets, 0 and 4: destination and object of a read, object and value of
        /// a store. Together the `slots` argument of the helpers for megamorphic sites.
        first: i32,
        second: i32,
        /// Offset of the first way in the inline cache table, 8.
        entry: i32,
        /// Offset of the name in the constant table, 12.
        name: i32,
        /// Inline cache key, 16.
        key: u64,
        /// Cache index, PC and code ID, 24. The code ID keys the inline cache.
        packed: u64,
        /// The `site` argument of the helper for megamorphic sites, 32.
        mega: u64,
    }

    /// Distance from the return address of the call to the site.
    const GET_NAMED_SITE_OFFSET: i32 = 22;
    const SET_NAMED_SITE_OFFSET: i32 = 13;

    impl NamedSite {
        const SIZE: usize = 40;

        fn encode(&self) -> [u8; Self::SIZE] {
            let mut bytes = [0; Self::SIZE];
            let mut put = |offset: usize, field: &[u8]| {
                bytes[offset..offset + field.len()].copy_from_slice(field);
            };
            put(0, &self.first.to_le_bytes());
            put(4, &self.second.to_le_bytes());
            put(8, &self.entry.to_le_bytes());
            put(12, &self.name.to_le_bytes());
            put(16, &self.key.to_le_bytes());
            put(24, &self.packed.to_le_bytes());
            put(32, &self.mega.to_le_bytes());
            bytes
        }
    }

    /// The end of every `emit_effect_exit`. EAX is the status, and R8 the PC of the
    /// instruction above the PC after it. A miss and a handoff report the former.
    fn emit_shared_effect_exit(ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>) {
        dynasm!(ops
            ; ->effect_exit:
            ; mov r9d, r8d ; shr r8, BYTE 32
            ; cmp eax, JitExitKind::PreflightMiss as i32 ; je >at_instruction
            ; cmp eax, JitExitKind::FrameHandoff as i32 ; je >at_instruction
            ; mov r8d, r9d
            ; at_instruction:
            ; shl rax, BYTE 32 ; or rax, r8 ; jmp >exit);
    }

    // Result: bits 0..32 contain the continuation offset for ordinary exits,
    // or the source instruction offset for frame handoff and terminal requests;
    // 32..40 contain JitExitKind and 40..64 the remaining instruction budget.
    // Non-budget exits charge the
    // current instruction, whether or not the operation completed.
    // Only trusted, internally generated bytecode may be compiled. Compilation
    // may not run the managed collector.
    // Stitch contract: generated code keeps the frame pointer in RCX and the
    // remaining bytecode budget in EDX; helper tiers reserve a 72-byte Win64
    // frame (shadow space plus saved arguments) so RSP is 16-byte aligned at
    // calls and described by the registered unwind record. Leaf tiers do not
    // adjust RSP. Emitter branches must preserve this contract across exits.

    mod chain;
    mod pcs;
    mod persistent_cache;
    mod regexp;
    pub use regexp::{BAIL, MATCH, RegExpCode, RegExpContext, RegExpEntry, compile_regexp};

    // ---- Speculative small-callee inlining (call boundary A+B+C) ----
    //
    // A plan is built by the bridge after the same closure is seen
    // repeatedly at one call site. The caller is then recompiled with
    // the callee body expanded behind a closure-identity guard; any
    // guard miss (identity, receiver shape, SMI checks, TDZ) jumps to
    // the ordinary call helper, so no deopt machinery is needed.
    // Analysis guarantees every miss-capable operation precedes the
    // first side effect (property/scope store), so a miss can safely
    // re-execute the whole call through the helper. Partial plans
    // (C) contain a Bail on the complex path and no side effects at
    // all; trivial plans (A) are the Mov/Const/GetThis subset.
    // Plans and the code containing them are cleared on GC, so the
    // embedded closure address can never outlive the closure.
    #[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
    pub enum InlineLoc {
        Spill(u32),
        Arg(u32),
        This,
        Func,
        Const(i64),
    }

    #[derive(Clone, Copy, PartialEq, Debug)]
    pub enum InlineBinOp {
        Add,
        Sub,
        Mul,
        Div,
        Rem,
        And,
        Or,
        Xor,
    }

    #[derive(Clone, Copy, PartialEq, Debug)]
    pub enum InlineRelOp {
        Lt,
        Le,
        Gt,
        Ge,
    }

    #[derive(Clone, Copy, Debug)]
    pub enum InlineInstr {
        Mov {
            dest: InlineLoc,
            src: InlineLoc,
        },
        Bin {
            op: InlineBinOp,
            dest: InlineLoc,
            l: InlineLoc,
            r: InlineLoc,
        },
        BinImm {
            op: InlineBinOp,
            dest: InlineLoc,
            l: InlineLoc,
            imm: i32,
        },
        Rel {
            op: InlineRelOp,
            dest: InlineLoc,
            l: InlineLoc,
            r: InlineLoc,
        },
        StrictEq {
            dest: InlineLoc,
            l: InlineLoc,
            r: InlineLoc,
            negate: bool,
        },
        SmiEq {
            dest: InlineLoc,
            l: InlineLoc,
            r: InlineLoc,
            negate: bool,
        },
        IncDec {
            loc: InlineLoc,
            delta: i32,
        },
        Neg {
            dest: InlineLoc,
            src: InlineLoc,
        },
        BitNot {
            dest: InlineLoc,
            src: InlineLoc,
        },
        Jump {
            target: usize,
        },
        JumpCond {
            src: InlineLoc,
            target: usize,
            if_true: bool,
        },
        /// Own data property read on `this` (`prop` indexes
        /// InlinePlan::this_prop_names); the entry shape guard
        /// plus a patched displacement per property.
        GetThis {
            dest: InlineLoc,
            prop: u32,
        },
        /// Own data property store on `this`. In straight-line
        /// plans the store is deferred: the value is snapshotted
        /// into a spill slot and written to the heap only at
        /// Ret, so a miss anywhere before Ret (arithmetic,
        /// builtin validation) re-executes the whole call with
        /// the heap untouched. Reads of a deferred property are
        /// rewritten to the snapshot by analysis.
        SetThis {
            src: InlineLoc,
            prop: u32,
            deferred: bool,
        },
        /// Own data property read on an argument object, guarded
        /// by a patched shape/disp pair per distinct property
        /// name (`prop` indexes InlinePlan::arg_prop_names).
        GetArgProp {
            dest: InlineLoc,
            arg: u32,
            prop: u32,
        },
        /// `arg.length` for string / dense-array arguments
        /// (filter predicate shape); anything else misses.
        GetArgLength {
            dest: InlineLoc,
            arg: u32,
        },
        /// `arg.toUpperCase()`-family no-arg string method,
        /// fused from GetNamedProperty + CallWithReceiver.
        /// Only valid in callback fusion plans: prepare
        /// validates the String.prototype method identity once
        /// per fusion call, and no user code runs between
        /// prepare and the driver loop, so the identity cannot
        /// change mid-loop. Receiver must be a string
        /// primitive; anything else misses (callback not yet
        /// observably run, resume re-executes it generically).
        StringMethod {
            dest: InlineLoc,
            arg: u32,
            op: u32,
        },
        /// `receiver.method(args)` where the method name matches
        /// a known builtin (join/split/replace/Map/Set/push/
        /// charCodeAt/test family; op is PLAN_BUILTIN_*). The
        /// helper revalidates method identity on the receiver's
        /// prototype (and absence of an own property) plus the
        /// receiver kind on every execution, then runs the same
        /// fast path as the builtin inline cache; any doubt
        /// misses before side effects, so the whole wrapper
        /// re-executes generically. Pure ops are idempotent
        /// under the epoch-miss re-execution (lastIndex-affecting
        /// sticky/global-test forms miss in the helper);
        /// set/add are idempotent; delete/push are restricted
        /// to no-allocation cases and no miss-capable op may
        /// follow them in the plan.
        BuiltinCall {
            dest: InlineLoc,
            op: u32,
            receiver: InlineLoc,
            arg0: InlineLoc,
            arg1: InlineLoc,
        },
        LoadScope {
            dest: InlineLoc,
            index: u32,
            depth: u32,
        },
        /// Scope load of a private name. Misses if the closure belongs to
        /// another evaluation of the class than the analyzed one, whose name
        /// has these value bits.
        LoadPrivateName {
            dest: InlineLoc,
            index: u32,
            depth: u32,
            bits: u64,
        },
        /// Global property load through the callee function's
        /// own cache (helper-validated; miss re-executes).
        LoadGlobal {
            dest: InlineLoc,
            cache_index: u32,
        },
        /// Self-recursive call: the callee value (loaded from
        /// scope/global/Func) is identity-guarded against the
        /// plan function and the plan body re-enters natively
        /// with a fresh spill frame. Only in side-effect-free
        /// plans: any miss (identity, type, depth, budget
        /// refill GC/epoch) unwinds to the outermost plan,
        /// whose miss re-executes the whole call generically.
        RecursiveCall {
            dest: InlineLoc,
            callee: InlineLoc,
            arg0: InlineLoc,
            arg1: InlineLoc,
            argc: u32,
        },
        StoreScope {
            src: InlineLoc,
            index: u32,
            depth: u32,
        },
        CheckTdz {
            src: InlineLoc,
        },
        Ret {
            src: InlineLoc,
        },
        Bail,
    }

    // BuiltinCall op codes, shared with the bridge helper.
    pub const PLAN_BUILTIN_JOIN: u32 = 0;
    pub const PLAN_BUILTIN_JOIN_NOARG: u32 = 1;
    pub const PLAN_BUILTIN_SPLIT: u32 = 2;
    pub const PLAN_BUILTIN_SPLIT_LIMIT: u32 = 3;
    pub const PLAN_BUILTIN_SPLIT_NOARG: u32 = 4;
    pub const PLAN_BUILTIN_REPLACE: u32 = 5;
    pub const PLAN_BUILTIN_REPLACE_ALL: u32 = 6;
    pub const PLAN_BUILTIN_SEARCH: u32 = 7;
    pub const PLAN_BUILTIN_TEST: u32 = 8;
    pub const PLAN_BUILTIN_MAP_GET: u32 = 9;
    pub const PLAN_BUILTIN_HAS: u32 = 10;
    pub const PLAN_BUILTIN_DELETE: u32 = 11;
    pub const PLAN_BUILTIN_MAP_SET: u32 = 12;
    pub const PLAN_BUILTIN_SET_ADD: u32 = 13;
    pub const PLAN_BUILTIN_PUSH: u32 = 14;
    pub const PLAN_BUILTIN_CHAR_CODE_AT: u32 = 15;
    /// arg0 is a CompiledRegExp constant (regexp literal not
    /// materialized; fresh lastIndex 0, object unobservable
    /// because the fast path requires a string replacement).
    pub const PLAN_BUILTIN_REPLACE_COMPILED: u32 = 16;
    pub const PLAN_BUILTIN_REPLACE_ALL_COMPILED: u32 = 17;
    pub const PLAN_BUILTIN_SEARCH_COMPILED: u32 = 18;
    /// receiver is a CompiledRegExp constant.
    pub const PLAN_BUILTIN_TEST_COMPILED: u32 = 19;
    pub const PLAN_BUILTIN_MATCH: u32 = 20;
    pub const PLAN_BUILTIN_EXEC: u32 = 21;
    /// arg0 is a CompiledRegExp constant.
    pub const PLAN_BUILTIN_MATCH_COMPILED: u32 = 22;
    /// receiver is a CompiledRegExp constant.
    pub const PLAN_BUILTIN_EXEC_COMPILED: u32 = 23;
    pub const PLAN_BUILTIN_TO_FIXED: u32 = 24;
    pub const PLAN_BUILTIN_TO_FIXED_NOARG: u32 = 25;
    pub const PLAN_BUILTIN_TO_STRING: u32 = 26;
    pub const PLAN_BUILTIN_TO_STRING_NOARG: u32 = 27;
    pub const PLAN_BUILTIN_POP: u32 = 28;

    /// How a site reaches the function its plan expands.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum PlanVia {
        /// The site calls the function.
        Direct,
        /// `f.call(this, ...args)`. Holds the value bits of
        /// Function.prototype.call.
        Call(u64),
        /// `f.apply(this, array)` with a dense array of `len` elements. Holds
        /// the value bits of Function.prototype.apply.
        Apply { apply: u64, len: u32 },
        /// A named property read that finds the function as a getter.
        Getter,
    }

    /// Longest array that `f.apply(this, array)` expands.
    pub const MAX_APPLY_ARGS: usize = 4;

    /// Marks patch keys of a getter plan, whose site also has a guard of its
    /// own under the plain pc.
    pub const GETTER_PATCH_KEY: usize = 1 << 56;
    /// Marks the cache entry of a getter, so that the property read walk of
    /// the same site cannot take it for a data property.
    pub const GETTER_IC_KEY: u64 = 1 << 63;

    pub struct InlinePlan {
        pub via: PlanVia,
        /// BytecodeFunction address guard: distinct closures of the
        /// same function (e.g. recreated per outer call) all inline;
        /// scope is loaded from the actual closure at runtime.
        pub function: usize,
        pub instrs: Vec<InlineInstr>,
        pub num_spill: u32,
        pub num_locals: u32,
        /// Arguments at the site.
        pub argc: u32,
        /// Bit per argument that the body writes, which lives in the spill
        /// slot num_locals + index.
        pub written_args: u32,
        /// Distinct property-name constant bits accessed on
        /// `this`, in first-use order (cap 4); the bridge patches
        /// the entry receiver-shape guard plus one displacement
        /// per property on miss.
        pub this_prop_names: Vec<u64>,
        /// Bitmask of this_prop_names indices stored by the body
        /// (writability is only required for these).
        pub this_prop_set_mask: u32,
        /// Distinct property-name constant bits read from
        /// argument objects (GetArgProp), in first-use order.
        pub arg_prop_names: Vec<u64>,
        pub uses_scope: bool,
        pub partial: bool,
        /// Callback fusion restrictions / this handling.
        pub has_scope_store: bool,
        /// Bitmask of StringMethod ops used (bit = op). Nonzero
        /// plans are fusion-only (see StringMethod).
        pub string_methods: u32,
        /// Plan contains a BuiltinCall (excluded from sort
        /// comparator stubs, which have no VM pointer).
        pub has_builtin_call: bool,
        /// Plan contains a RecursiveCall (pure body; excluded
        /// from fusion/stub drivers, which have no segment
        /// budget/refill contract).
        pub has_recursive_call: bool,
        /// A loose comparison is specialized for small integers only.
        pub has_smi_eq: bool,
        pub uses_this: bool,
        pub is_strict: bool,
    }

    /// Callback fusion (Phase 1: map; Phase 2: filter/forEach/
    /// reduce/reduceRight/some/every/find/findIndex). A mature
    /// fusion site expands a generated loop driver at the call
    /// site: identity guards, prepare/resume helpers, and the
    /// callback InlinePlan per element. The descriptor is the
    /// per-method difference table below.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum FusionMethod {
        Map,
        Filter,
        ForEach,
        Reduce,
        ReduceRight,
        Some,
        Every,
        Find,
        FindIndex,
        /// Phase 3: comparator stub + Rust merge driver in the
        /// helper; no generated loop driver.
        Sort,
        /// Map/Set forEach: callback stub + Rust iteration
        /// driver in the helper (like Sort). Scope-store
        /// callbacks are allowed here: the driver state lives
        /// in Rust locals/handles, not driver stack slots, and
        /// analysis keeps miss-capable ops before the first
        /// scope store, so a stub miss re-executes that one
        /// callback generically.
        MapForEach,
        SetForEach,
    }

    impl FusionMethod {
        /// Callback arity: reduce passes (acc, value, index, array).
        pub fn callback_argc(self) -> usize {
            match self {
                Self::Reduce | Self::ReduceRight => 4,
                Self::Sort => 2,
                _ => 3,
            }
        }
        pub fn is_reduce(self) -> bool {
            matches!(self, Self::Reduce | Self::ReduceRight)
        }
        pub fn is_reverse(self) -> bool {
            matches!(self, Self::ReduceRight)
        }
        /// map/filter allocate a species result array in prepare.
        pub fn needs_species(self) -> bool {
            matches!(self, Self::Map | Self::Filter)
        }
        /// find/findIndex visit holes as undefined (get, no has);
        /// every other method skips holes.
        pub fn visits_holes(self) -> bool {
            matches!(self, Self::Find | Self::FindIndex)
        }
        /// Result is decided by callback truthiness per element.
        /// Stub + Rust driver methods (no generated loop).
        pub fn is_stub_driver(self) -> bool {
            matches!(self, Self::Sort | Self::MapForEach | Self::SetForEach)
        }
        pub fn truthiness_result(self) -> bool {
            matches!(self, Self::Filter | Self::Some | Self::Every | Self::Find | Self::FindIndex)
        }
    }

    pub struct FusionPlan {
        pub method: FusionMethod,
        /// BytecodeFunction address of the builtin method closure
        /// seen at recording time (identity guard).
        pub method_function: usize,
        pub callback: std::rc::Rc<InlinePlan>,
        /// Compiled comparator stub (Sort only). Kept alive by
        /// the fusion site; GC clears sites and code together,
        /// so patched shape guards cannot outlive their shapes.
        pub stub: Option<std::rc::Rc<Code>>,
    }

    /// Compile a comparator InlinePlan as a standalone native
    /// stub: win64 fn(closure, a, b, out) -> u32 (1 = result in
    /// *out, 0 = guard miss, comparator not observably run).
    /// The plan body is pure (scope-store / this-prop excluded
    /// at recording), so a miss can fall back to call_object for
    /// that one comparison. A fake frame on the stack supplies
    /// the plan's closure/argv/receiver/dest slots.
    pub fn compile_comparator_stub(plan: &InlinePlan) -> Option<Code> {
        let mut ops = VecAssembler::<dynasmrt::x64::X64Relocation>::with_capacity(4096);
        let mut patch_sites: Vec<(usize, u32, u32, u32, u32, u32)> = Vec::new();
        let success = ops.new_dynamic_label();
        let undefined_bits = Value::undefined().as_raw_bits() as i64;
        // Frame layout from RCX: +0 closure, +8 b, +16 a (argv
        // base; Arg(i) is base - i*8), +24 receiver (undefined),
        // +32 dest, +40 saved out ptr. 48 bytes, 16-aligned with
        // the return address for the plan's spill frame.
        dynasm!(ops
            ; sub rsp, 56
            ; mov QWORD [rsp], rcx
            ; mov QWORD [rsp+16], rdx
            ; mov QWORD [rsp+8], r8
            ; mov QWORD [rsp+40], r9
            ; mov rax, QWORD undefined_bits
            ; mov QWORD [rsp+24], rax
            ; mov rcx, rsp
            ; mov edx, 100);
        emit_inline_plan(
            &mut ops,
            plan,
            0,
            InlineAddr::Frame(32),
            InlineAddr::Frame(0),
            Some(InlineAddr::Frame(24)),
            InlineAddr::Frame(16),
            success,
            &mut patch_sites,
            None,
            None,
        );
        dynasm!(ops
            ; xor eax, eax
            ; add rsp, 56
            ; ret
            ; =>success
            ; mov rax, QWORD [rsp+32]
            ; mov r9, QWORD [rsp+40]
            ; mov QWORD [r9], rax
            ; mov eax, 1
            ; add rsp, 56
            ; ret);
        let code = ops.finalize().ok()?;
        let mut code = publish_with_frame(code, Some(56), 0, 0)?;
        code.patch_sites = patch_sites;
        Some(code)
    }

    /// Compile a Map/Set forEach callback InlinePlan as a
    /// standalone native stub: win64 fn(closure, args, receiver,
    /// out) -> u32, where args points to [value, key, collection]
    /// (1 = result in *out, 0 = guard miss before any observable
    /// side effect; the driver falls back to call_object for
    /// that one entry). Scope load/store plans are allowed: R11
    /// is loaded from the actual closure at plan entry.
    pub fn compile_for_each_stub(plan: &InlinePlan) -> Option<Code> {
        let mut ops = VecAssembler::<dynasmrt::x64::X64Relocation>::with_capacity(4096);
        let mut patch_sites: Vec<(usize, u32, u32, u32, u32, u32)> = Vec::new();
        let success = ops.new_dynamic_label();
        // Frame layout from RCX: +0 closure, +8 arg2, +16 arg1,
        // +24 arg0 (argv base; Arg(i) is base - i*8), +32
        // receiver (thisArg), +40 dest, +48 saved out ptr.
        dynasm!(ops
            ; sub rsp, 64
            ; mov QWORD [rsp], rcx
            ; mov rax, QWORD [rdx]
            ; mov QWORD [rsp+24], rax
            ; mov rax, QWORD [rdx+8]
            ; mov QWORD [rsp+16], rax
            ; mov rax, QWORD [rdx+16]
            ; mov QWORD [rsp+8], rax
            ; mov QWORD [rsp+32], r8
            ; mov QWORD [rsp+48], r9
            ; mov rcx, rsp
            ; mov edx, 100);
        emit_inline_plan(
            &mut ops,
            plan,
            0,
            InlineAddr::Frame(40),
            InlineAddr::Frame(0),
            Some(InlineAddr::Frame(32)),
            InlineAddr::Frame(24),
            success,
            &mut patch_sites,
            None,
            None,
        );
        dynasm!(ops
            ; xor eax, eax
            ; add rsp, 64
            ; ret
            ; =>success
            ; mov rax, QWORD [rsp+40]
            ; mov r9, QWORD [rsp+48]
            ; mov QWORD [r9], rax
            ; mov eax, 1
            ; add rsp, 64
            ; ret);
        let code = ops.finalize().ok()?;
        let mut code = publish_with_frame(code, Some(64), 0, 0)?;
        code.patch_sites = patch_sites;
        Some(code)
    }

    /// Where an inline plan's dest / receiver / argv live: caller
    /// frame slots for ordinary inlining, driver stack slots
    /// (offset from RSP after the plan spill) for fusion.
    #[derive(Clone, Copy)]
    pub enum InlineAddr {
        Frame(i32),
        Stack(i32),
    }

    /// Analyze a callee for inlining at a call site with `argc`
    /// arguments. `with_receiver` is true for CallWithReceiver.
    /// Returns None when the body is outside the safe subset.
    pub fn analyze_inline(
        closure: HeapPtr<super::super::function::ClosureObject>,
        argc: usize,
        with_receiver: bool,
    ) -> Option<InlinePlan> {
        let function = closure.function_ptr();
        // Ordinary functions are constructors too; only class
        // constructors cannot be called as plain functions.
        if function.is_class_constructor()
            || function.is_async()
            || function.is_generator()
            || function.runtime_function_id().is_some()
            || function.new_target_index().is_some()
            || function.exception_handlers_ptr().is_some()
            || function.num_parameters() > 8
            || function.num_registers() > 8
            || argc > 8
        {
            return None;
        }
        let bytes = function.bytecode();
        if bytes.len() > 512 {
            return None;
        }
        let raw: Vec<_> = InstructionIterator::new(bytes).collect();
        if raw.is_empty() || raw.len() > 24 {
            return None;
        }
        let pc_to_index: HashMap<usize, usize> = raw
            .iter()
            .enumerate()
            .map(|(i, (_, pc))| (*pc, i))
            .collect();
        let num_locals = function.num_registers();
        // Arguments that the body writes. They are copied to spill slots
        // (num_locals + index) on entry, so that writes do not reach the
        // caller's registers: a later miss runs the whole call again, and the
        // caller may still use them. Operand 0 is a read in some instructions,
        // which only makes an unnecessary copy.
        let written_args: u32 = raw
            .iter()
            .filter(|(instr, _)| instr.num_operands() > 0)
            .map(|(instr, _)| instr.get_raw_operand_signed(0))
            .filter(|signed| (9..17).contains(signed))
            .fold(0, |mask, signed| mask | 1 << (signed - 9));
        let loc = |signed: isize, write: bool| -> Option<InlineLoc> {
            if signed < 0 {
                let index = (-1 - signed) as u32;
                (index < num_locals).then_some(InlineLoc::Spill(index))
            } else if signed >= 9 {
                let index = (signed - 9) as u32;
                if index >= 8 {
                    None
                } else if written_args & (1 << index) != 0 {
                    Some(InlineLoc::Spill(num_locals + index))
                } else if write {
                    None
                } else if (index as usize) < argc {
                    Some(InlineLoc::Arg(index))
                } else {
                    Some(InlineLoc::Const(Value::undefined().as_raw_bits() as i64))
                }
            } else if signed == 8 {
                // `this` is only meaningful with an explicit receiver;
                // plain calls would need sloppy-mode boxing.
                with_receiver.then_some(InlineLoc::This)
            } else if signed == 6 && !write {
                Some(InlineLoc::Func)
            } else {
                None
            }
        };
        let mut instrs: Vec<InlineInstr> = Vec::new();
        let mut this_prop_names: Vec<u64> = Vec::new();
        let mut this_prop_set_mask: u32 = 0;
        // Straight-line bodies defer this-stores to Ret (see
        // SetThis); with jumps a store could be skipped on some
        // path, so those plans keep immediate stores and the
        // old miss-before-side-effect rule.
        let defer_this_stores = !raw.iter().any(|(instr, _)| {
            matches!(
                instr.opcode(),
                OpCode::Jump
                    | OpCode::JumpTrue
                    | OpCode::JumpFalse
                    | OpCode::JumpToBooleanTrue
                    | OpCode::JumpToBooleanFalse
            )
        });
        // This-properties with a deferred snapshot already taken;
        // later reads rewrite to the snapshot spill slot
        // (num_locals + 9 + prop; num_locals + 8 holds the
        // receiver for multi-this-prop plans).
        let mut deferred_snapshot = [false; 4];
        let mut arg_prop_names: Vec<u64> = Vec::new();
        let mut uses_scope = false;
        let mut has_scope_store = false;
        let mut partial = false;
        let mut seen_side_effect = false;
        let mut seen_conditional = false;
        let mut seen_ret = false;
        // Scope slots stored earlier in the body: a later TDZ check
        // on a value loaded from one cannot fail.
        let mut stored_scope: Vec<(u32, u32)> = Vec::new();
        let mut last_scope_load: HashMap<(u8, u32), (u32, u32)> = HashMap::default();
        // Registers holding a private name, with its value bits.
        let mut private_names: HashMap<isize, u64> = HashMap::default();
        let mut has_smi_eq = false;
        let mut string_methods: u32 = 0;
        let mut has_builtin_call = false;
        // A delete/push BuiltinCall already executed in the
        // plan: a later miss would re-execute it, so no
        // miss-capable op may follow.
        let mut seen_nonidempotent = false;
        // Registers holding a callee loaded from scope/global/
        // Func: candidates for a self-recursive call (the
        // identity guard at emission decides). Cleared when
        // the register is rewritten by anything else.
        let mut callee_regs: HashMap<isize, Option<u64>> = Default::default();
        let mut seen_recursive = false;
        // Pending builtin method fetch: GetNamedProperty seen,
        // matching CallWithReceiver ahead at `call_index`.
        struct PendingBuiltin {
            call_index: usize,
            method_signed: isize,
            receiver_signed: isize,
            name_op: u32,
        }
        let mut pending_builtin: Option<PendingBuiltin> = None;
        // Registers holding a CompiledRegExp constant from
        // NewRegExp, usable only as a replace/search/test
        // operand (never materialized as a JS value).
        let mut compiled_regs: HashMap<isize, i64> = HashMap::default();
        // CallWithReceiver indices fused into a preceding
        // StringMethod; emitted as no-ops to keep jump-target
        // indices aligned.
        let mut consumed: HashSet<usize> = Default::default();
        let jump_target_indices: HashSet<usize> = raw
            .iter()
            .filter_map(|(instr, pc)| {
                if matches!(
                    instr.opcode(),
                    OpCode::Jump
                        | OpCode::JumpTrue
                        | OpCode::JumpFalse
                        | OpCode::JumpToBooleanTrue
                        | OpCode::JumpToBooleanFalse
                ) {
                    let delta = get_jump_offset(function, *instr)?;
                    let target_pc = pc.checked_add_signed(delta)?;
                    pc_to_index.get(&target_pc).copied()
                } else {
                    None
                }
            })
            .collect();
        for (index, (instr, pc)) in raw.iter().enumerate() {
            let op = instr.opcode();
            let reg = |n: usize, write: bool| loc(instr.get_raw_operand_signed(n), write);
            // Miss-capable operations must precede any side effect,
            // so the helper can re-execute the whole call.
            if jump_target_indices.contains(&index) {
                private_names.clear();
            }
            let private_name = match op {
                OpCode::GetPrivateProperty => {
                    private_names.get(&instr.get_raw_operand_signed(2)).copied()
                }
                OpCode::SetPrivateProperty => {
                    private_names.get(&instr.get_raw_operand_signed(1)).copied()
                }
                _ => None,
            };
            if instr.num_operands() > 0 {
                private_names.remove(&instr.get_raw_operand_signed(0));
            }
            let miss_capable = matches!(
                op,
                OpCode::Add
                    | OpCode::Sub
                    | OpCode::Mul
                    | OpCode::Div
                    | OpCode::Rem
                    | OpCode::BitAnd
                    | OpCode::BitOr
                    | OpCode::BitXor
                    | OpCode::AddImm
                    | OpCode::SubImm
                    | OpCode::MulImm
                    | OpCode::DivImm
                    | OpCode::RemImm
                    | OpCode::BitAndImm
                    | OpCode::BitOrImm
                    | OpCode::BitXorImm
                    | OpCode::LessThan
                    | OpCode::LessThanOrEqual
                    | OpCode::GreaterThan
                    | OpCode::GreaterThanOrEqual
                    | OpCode::StrictEqual
                    | OpCode::StrictNotEqual
                    | OpCode::LooseEqual
                    | OpCode::LooseNotEqual
                    | OpCode::Inc
                    | OpCode::Dec
                    | OpCode::Neg
                    | OpCode::BitNot
                    | OpCode::ToNumeric
            );
            if miss_capable && seen_side_effect {
                return None;
            }
            // So can a branch on a pointer, a property guard on anything but the
            // receiver, a global load and a call.
            if seen_side_effect
                && (matches!(
                    op,
                    OpCode::JumpTrue
                        | OpCode::JumpFalse
                        | OpCode::JumpToBooleanTrue
                        | OpCode::JumpToBooleanFalse
                        | OpCode::LoadGlobal
                        | OpCode::LoadGlobalOrUnresolved
                        | OpCode::Call
                        | OpCode::CallWithReceiver
                ) || (op == OpCode::GetNamedProperty && instr.get_raw_operand_signed(1) != 8))
            {
                return None;
            }
            // After a non-idempotent builtin (push/delete) only
            // miss-free operations may follow: this-prop access
            // is miss-free once the entry shape guard passed
            // (nothing in the plan can change the receiver
            // shape; builtin helpers run no JS), so it is
            // exempt from the GetNamedProperty ban.
            let this_access = matches!(op, OpCode::GetNamedProperty | OpCode::SetNamedProperty)
                && instr.get_raw_operand_signed(if op == OpCode::GetNamedProperty { 1 } else { 0 })
                    == 8;
            if seen_nonidempotent
                && (miss_capable
                    || (!this_access
                        && matches!(
                            op,
                            OpCode::GetNamedProperty
                                | OpCode::JumpTrue
                                | OpCode::JumpFalse
                                | OpCode::JumpToBooleanTrue
                                | OpCode::JumpToBooleanFalse
                                | OpCode::CallWithReceiver
                        )))
            {
                return None;
            }
            // A write to a register holding a compiled-regexp
            // constant invalidates that tracking (NewRegExp
            // re-establishes it in its own arm). The pending
            // builtin call itself reads the tracked receiver/arg
            // register before writing its dest (often the same
            // register, e.g. /ell/.test(s) with dest == receiver),
            // so its tracking survives until the call arm has
            // converted it; the call arm removes it afterwards.
            if op != OpCode::NewRegExp
                && !(op == OpCode::CallWithReceiver
                    && pending_builtin
                        .as_ref()
                        .is_some_and(|pending| pending.call_index == index))
                && instr.num_operands() > 0
                && !matches!(
                    op,
                    OpCode::CheckTdz
                        | OpCode::StoreToScope
                        | OpCode::Jump
                        | OpCode::JumpTrue
                        | OpCode::JumpFalse
                        | OpCode::JumpToBooleanTrue
                        | OpCode::JumpToBooleanFalse
                        | OpCode::Ret
                        | OpCode::SetNamedProperty
                )
            {
                compiled_regs.remove(&instr.get_raw_operand_signed(0));
            }
            if consumed.contains(&index) {
                instrs
                    .push(InlineInstr::Mov { dest: InlineLoc::Spill(0), src: InlineLoc::Spill(0) });
                continue;
            }
            // Callee provenance: only scope/global/Func loads
            // (and moves of them) keep a register eligible as
            // a recursive-call callee.
            match op {
                OpCode::LoadFromScope => {
                    callee_regs.insert(instr.get_raw_operand_signed(0), None);
                }
                OpCode::LoadGlobal | OpCode::LoadGlobalOrUnresolved => {
                    // Global callee name bits: a recursive
                    // candidate only when it matches the
                    // function name (mutual recursion through
                    // globals stays partial).
                    let name_bits = function.constant_table_ptr().map(|table| {
                        table
                            .get_constant(instr.get_raw_operand_unsigned(1))
                            .as_raw_bits()
                    });
                    callee_regs.insert(instr.get_raw_operand_signed(0), name_bits);
                }
                OpCode::Mov => {
                    let dest_signed = instr.get_raw_operand_signed(0);
                    let src_signed = instr.get_raw_operand_signed(1);
                    if src_signed == 6 {
                        callee_regs.insert(dest_signed, None);
                    } else if let Some(name) = callee_regs.get(&src_signed).copied() {
                        callee_regs.insert(dest_signed, name);
                    } else {
                        callee_regs.remove(&dest_signed);
                    }
                }
                OpCode::CheckTdz
                | OpCode::Jump
                | OpCode::JumpTrue
                | OpCode::JumpFalse
                | OpCode::JumpToBooleanTrue
                | OpCode::JumpToBooleanFalse
                | OpCode::Ret
                | OpCode::SetNamedProperty
                | OpCode::StoreToScope
                | OpCode::Call
                | OpCode::CallWithReceiver => {}
                _ => {
                    if instr.num_operands() > 0 {
                        callee_regs.remove(&instr.get_raw_operand_signed(0));
                    }
                }
            }
            match op {
                OpCode::Mov => {
                    instrs.push(InlineInstr::Mov { dest: reg(0, true)?, src: reg(1, false)? })
                }
                OpCode::LoadImmediate => instrs.push(InlineInstr::Mov {
                    dest: reg(0, true)?,
                    src: InlineLoc::Const(
                        Value::raw_smi(instr.get_raw_operand_signed(1) as i32).as_raw_bits() as i64,
                    ),
                }),
                OpCode::LoadUndefined | OpCode::LoadNull | OpCode::LoadTrue | OpCode::LoadFalse => {
                    let value = match op {
                        OpCode::LoadUndefined => Value::undefined(),
                        OpCode::LoadNull => Value::null(),
                        OpCode::LoadTrue => Value::bool(true),
                        _ => Value::bool(false),
                    };
                    let dest = reg(0, true)?;
                    instrs.push(InlineInstr::Mov {
                        dest,
                        src: InlineLoc::Const(value.as_raw_bits() as i64),
                    });
                }
                OpCode::LoadConstant => {
                    let table = function.constant_table_ptr()?;
                    let value = table.get_constant(instr.get_raw_operand_unsigned(1));
                    // String constants embed their bits; plans and
                    // code are cleared on GC, so the bits cannot
                    // outlive a moving collection, and an epoch
                    // miss re-executes through the constant table.
                    if value.is_pointer() && !value.is_string() {
                        return None;
                    }
                    instrs.push(InlineInstr::Mov {
                        dest: reg(0, true)?,
                        src: InlineLoc::Const(value.as_raw_bits() as i64),
                    });
                }
                OpCode::Add
                | OpCode::Sub
                | OpCode::Mul
                | OpCode::Div
                | OpCode::Rem
                | OpCode::BitAnd
                | OpCode::BitOr
                | OpCode::BitXor => {
                    let bin = match op {
                        OpCode::Add => InlineBinOp::Add,
                        OpCode::Sub => InlineBinOp::Sub,
                        OpCode::Mul => InlineBinOp::Mul,
                        OpCode::Div => InlineBinOp::Div,
                        OpCode::Rem => InlineBinOp::Rem,
                        OpCode::BitAnd => InlineBinOp::And,
                        OpCode::BitOr => InlineBinOp::Or,
                        _ => InlineBinOp::Xor,
                    };
                    instrs.push(InlineInstr::Bin {
                        op: bin,
                        dest: reg(0, true)?,
                        l: reg(1, false)?,
                        r: reg(2, false)?,
                    });
                }
                OpCode::AddImm
                | OpCode::SubImm
                | OpCode::MulImm
                | OpCode::DivImm
                | OpCode::RemImm
                | OpCode::BitAndImm
                | OpCode::BitOrImm
                | OpCode::BitXorImm => {
                    let bin = match op {
                        OpCode::AddImm => InlineBinOp::Add,
                        OpCode::SubImm => InlineBinOp::Sub,
                        OpCode::MulImm => InlineBinOp::Mul,
                        OpCode::DivImm => InlineBinOp::Div,
                        OpCode::RemImm => InlineBinOp::Rem,
                        OpCode::BitAndImm => InlineBinOp::And,
                        OpCode::BitOrImm => InlineBinOp::Or,
                        _ => InlineBinOp::Xor,
                    };
                    instrs.push(InlineInstr::BinImm {
                        op: bin,
                        dest: reg(0, true)?,
                        l: reg(1, false)?,
                        imm: instr.get_raw_operand_signed(2) as i32,
                    });
                }
                OpCode::LessThan
                | OpCode::LessThanOrEqual
                | OpCode::GreaterThan
                | OpCode::GreaterThanOrEqual => {
                    let rel = match op {
                        OpCode::LessThan => InlineRelOp::Lt,
                        OpCode::LessThanOrEqual => InlineRelOp::Le,
                        OpCode::GreaterThan => InlineRelOp::Gt,
                        _ => InlineRelOp::Ge,
                    };
                    let dest = reg(0, true)?;
                    instrs.push(InlineInstr::Rel {
                        op: rel,
                        dest,
                        l: reg(1, false)?,
                        r: reg(2, false)?,
                    });
                }
                // Short receiver predicates often compare a flag or mask with
                // zero. Coercions must stay on the ordinary call path.
                OpCode::LooseEqual | OpCode::LooseNotEqual
                    if with_receiver && !this_prop_names.is_empty() =>
                {
                    has_smi_eq = true;
                    instrs.push(InlineInstr::SmiEq {
                        dest: reg(0, true)?,
                        l: reg(1, false)?,
                        r: reg(2, false)?,
                        negate: op == OpCode::LooseNotEqual,
                    });
                }
                OpCode::StrictEqual | OpCode::StrictNotEqual => {
                    let dest = reg(0, true)?;
                    instrs.push(InlineInstr::StrictEq {
                        dest,
                        l: reg(1, false)?,
                        r: reg(2, false)?,
                        negate: op == OpCode::StrictNotEqual,
                    });
                }
                OpCode::Inc | OpCode::Dec => instrs.push(InlineInstr::IncDec {
                    loc: reg(0, true)?,
                    delta: if op == OpCode::Inc { 1 } else { -1 },
                }),
                OpCode::Neg => {
                    instrs.push(InlineInstr::Neg { dest: reg(0, true)?, src: reg(1, false)? })
                }
                OpCode::BitNot => {
                    instrs.push(InlineInstr::BitNot { dest: reg(0, true)?, src: reg(1, false)? })
                }
                OpCode::Jump
                | OpCode::JumpTrue
                | OpCode::JumpFalse
                | OpCode::JumpToBooleanTrue
                | OpCode::JumpToBooleanFalse => {
                    let delta = get_jump_offset(function, *instr)?;
                    let target_pc = pc.checked_add_signed(delta)?;
                    let target = *pc_to_index.get(&target_pc)?;
                    if target <= index {
                        // No backward jumps: execution stays bounded
                        // and budget accounting stays trivial.
                        return None;
                    }
                    if op == OpCode::Jump {
                        instrs.push(InlineInstr::Jump { target });
                    } else {
                        seen_conditional = true;
                        let src = reg(0, false)?;
                        instrs.push(InlineInstr::JumpCond {
                            src,
                            target,
                            if_true: matches!(op, OpCode::JumpTrue | OpCode::JumpToBooleanTrue),
                        });
                    }
                }
                OpCode::ToNumeric => instrs.push(InlineInstr::BinImm {
                    // Returns numbers as they are and misses on the rest.
                    op: InlineBinOp::Sub,
                    dest: reg(0, true)?,
                    l: reg(1, false)?,
                    imm: 0,
                }),
                OpCode::GetPrivateProperty | OpCode::SetPrivateProperty => {
                    // A private name is unique, so it works like the name of
                    // an own property behind the same shape guards.
                    let bits = private_name?;
                    let is_get = op == OpCode::GetPrivateProperty;
                    let object = instr.get_raw_operand_signed(if is_get { 1 } else { 0 });
                    if object == 8 && with_receiver {
                        let prop = match this_prop_names.iter().position(|&n| n == bits) {
                            Some(position) => position,
                            None if this_prop_names.len() < 4 => {
                                this_prop_names.push(bits);
                                this_prop_names.len() - 1
                            }
                            None => return None,
                        };
                        if !is_get {
                            this_prop_set_mask |= 1 << prop;
                            deferred_snapshot[prop] |= defer_this_stores;
                            seen_side_effect |= !defer_this_stores;
                            instrs.push(InlineInstr::SetThis {
                                src: reg(2, false)?,
                                prop: prop as u32,
                                deferred: defer_this_stores,
                            });
                        } else if deferred_snapshot[prop] {
                            instrs.push(InlineInstr::Mov {
                                dest: reg(0, true)?,
                                src: InlineLoc::Spill(num_locals + 9 + prop as u32),
                            });
                        } else {
                            instrs.push(InlineInstr::GetThis {
                                dest: reg(0, true)?,
                                prop: prop as u32,
                            });
                        }
                    } else if is_get
                        && object >= 9
                        && ((object - 9) as usize) < argc
                        && !seen_side_effect
                        && !seen_nonidempotent
                    {
                        let prop = match arg_prop_names.iter().position(|&n| n == bits) {
                            Some(position) => position,
                            None if arg_prop_names.len() < 4 => {
                                arg_prop_names.push(bits);
                                arg_prop_names.len() - 1
                            }
                            None => return None,
                        };
                        instrs.push(InlineInstr::GetArgProp {
                            dest: reg(0, true)?,
                            arg: (object - 9) as u32,
                            prop: prop as u32,
                        });
                    } else {
                        return None;
                    }
                }
                OpCode::GetNamedProperty | OpCode::SetNamedProperty => {
                    let object = if op == OpCode::GetNamedProperty { 1 } else { 0 };
                    let object_signed = instr.get_raw_operand_signed(object);
                    let table = function.constant_table_ptr()?;
                    let name = table.get_constant(instr.get_raw_operand_unsigned(
                        if op == OpCode::GetNamedProperty { 2 } else { 1 },
                    ));
                    if !name.is_string() {
                        return None;
                    }
                    let bits = name.as_raw_bits();
                    // Builtin method fetch candidate: name matches
                    // a known builtin and a matching
                    // CallWithReceiver follows within a few
                    // argument-setup instructions that neither
                    // write the method/receiver registers nor read
                    // the method register, with no jump target in
                    // between. The call arm emits the BuiltinCall.
                    let builtin_candidate: Option<(u32, usize)> = if op == OpCode::GetNamedProperty
                        && pending_builtin.is_none()
                    {
                        let name_op = name.as_string().as_flat_if_available().and_then(|flat| {
                            [
                                ("join", PLAN_BUILTIN_JOIN),
                                ("split", PLAN_BUILTIN_SPLIT),
                                ("replace", PLAN_BUILTIN_REPLACE),
                                ("replaceAll", PLAN_BUILTIN_REPLACE_ALL),
                                ("search", PLAN_BUILTIN_SEARCH),
                                ("test", PLAN_BUILTIN_TEST),
                                ("get", PLAN_BUILTIN_MAP_GET),
                                ("has", PLAN_BUILTIN_HAS),
                                ("delete", PLAN_BUILTIN_DELETE),
                                ("set", PLAN_BUILTIN_MAP_SET),
                                ("add", PLAN_BUILTIN_SET_ADD),
                                // push only for this-derived
                                // receivers in deferred-store
                                // plans (checked below): the
                                // fresh-array wrapper shape
                                // measured as a regression,
                                // and a push miss after an
                                // immediate this-store would
                                // re-execute the store.
                                ("push", PLAN_BUILTIN_PUSH),
                                ("pop", PLAN_BUILTIN_POP),
                                ("charCodeAt", PLAN_BUILTIN_CHAR_CODE_AT),
                                ("match", PLAN_BUILTIN_MATCH),
                                ("exec", PLAN_BUILTIN_EXEC),
                                ("toFixed", PLAN_BUILTIN_TO_FIXED),
                                ("toString", PLAN_BUILTIN_TO_STRING),
                            ]
                            .into_iter()
                            .find(|(method, _)| flat.eq_str(method))
                            .map(|(_, name_op)| name_op)
                        });
                        let receiver_ok = (object_signed < 0
                            && (-1 - object_signed) < num_locals as isize)
                            || (object_signed >= 9 && (object_signed - 9) < argc as isize)
                            || (object_signed == 8 && with_receiver);
                        let method_signed = instr.get_raw_operand_signed(0);
                        // Push provenance: receiver is `this` or
                        // a loc last written by GetThis / a
                        // deferred snapshot move (the
                        // this.history.push shape).
                        let push_ok = defer_this_stores
                            && (object_signed == 8
                                || loc(object_signed, false).is_some_and(|receiver_loc| {
                                    let mut target = receiver_loc;
                                    for _ in 0..4 {
                                        let writer =
                                            instrs.iter().rev().find(|instr| match instr {
                                                InlineInstr::Mov { dest, .. }
                                                | InlineInstr::Bin { dest, .. }
                                                | InlineInstr::BinImm { dest, .. }
                                                | InlineInstr::Rel { dest, .. }
                                                | InlineInstr::StrictEq { dest, .. }
                                                | InlineInstr::SmiEq { dest, .. }
                                                | InlineInstr::Neg { dest, .. }
                                                | InlineInstr::BitNot { dest, .. }
                                                | InlineInstr::GetThis { dest, .. }
                                                | InlineInstr::GetArgProp { dest, .. }
                                                | InlineInstr::GetArgLength { dest, .. }
                                                | InlineInstr::StringMethod { dest, .. }
                                                | InlineInstr::BuiltinCall { dest, .. }
                                                | InlineInstr::LoadPrivateName { dest, .. }
                                                | InlineInstr::LoadScope { dest, .. } => {
                                                    *dest == target
                                                }
                                                InlineInstr::IncDec { loc, .. } => *loc == target,
                                                _ => false,
                                            });
                                        match writer {
                                            Some(InlineInstr::GetThis { .. }) => {
                                                return true;
                                            }
                                            Some(InlineInstr::Mov { src, .. }) => {
                                                if let InlineLoc::Spill(slot) = src
                                                    && *slot >= num_locals + 9
                                                    && *slot < num_locals + 13
                                                {
                                                    return true;
                                                }
                                                target = *src;
                                            }
                                            _ => return false,
                                        }
                                    }
                                    false
                                }));
                        match name_op {
                            Some(name_op)
                                if receiver_ok
                                    && method_signed != object_signed
                                    && (name_op != PLAN_BUILTIN_PUSH || push_ok)
                                    && (matches!(
                                        name_op,
                                        PLAN_BUILTIN_TEST | PLAN_BUILTIN_EXEC
                                    ) || !compiled_regs.contains_key(&object_signed)) =>
                            {
                                let mut found = None;
                                for (j, (next, _)) in
                                    raw.iter().enumerate().take(index + 9).skip(index + 1)
                                {
                                    if jump_target_indices.contains(&j) {
                                        break;
                                    }
                                    if next.opcode() == OpCode::CallWithReceiver {
                                        let call_argc = next.get_raw_operand_unsigned(4);
                                        let argc_ok = match name_op {
                                            PLAN_BUILTIN_JOIN
                                            | PLAN_BUILTIN_TO_FIXED
                                            | PLAN_BUILTIN_TO_STRING => call_argc <= 1,
                                            PLAN_BUILTIN_SPLIT => call_argc <= 2,
                                            PLAN_BUILTIN_REPLACE
                                            | PLAN_BUILTIN_REPLACE_ALL
                                            | PLAN_BUILTIN_MAP_SET => call_argc == 2,
                                            PLAN_BUILTIN_POP => call_argc == 0,
                                            _ => call_argc == 1,
                                        };
                                        if argc_ok
                                            && next.get_raw_operand_signed(1) == method_signed
                                            && next.get_raw_operand_signed(2) == object_signed
                                        {
                                            found = Some((name_op, j));
                                        }
                                        break;
                                    }
                                    // Argument setup only: no side
                                    // effects, no method/receiver
                                    // writes, no method reads.
                                    // This-prop access is allowed
                                    // (push argument shape:
                                    // this.history.push(this.value));
                                    // a deferred this-store in the
                                    // setup is snapshot-only, and
                                    // an immediate one is rejected
                                    // later by the side-effect rule
                                    // if the call can miss.
                                    let this_setup = matches!(
                                        next.opcode(),
                                        OpCode::GetNamedProperty | OpCode::SetNamedProperty
                                    ) && next.get_raw_operand_signed(
                                        if next.opcode() == OpCode::GetNamedProperty {
                                            1
                                        } else {
                                            0
                                        },
                                    ) == 8;
                                    let allowed = this_setup
                                        || matches!(
                                            next.opcode(),
                                            OpCode::Mov
                                                | OpCode::LoadImmediate
                                                | OpCode::LoadConstant
                                                | OpCode::LoadUndefined
                                                | OpCode::LoadNull
                                                | OpCode::LoadTrue
                                                | OpCode::LoadFalse
                                                | OpCode::LoadFromScope
                                                | OpCode::CheckTdz
                                                | OpCode::NewRegExp
                                                | OpCode::Add
                                                | OpCode::Sub
                                                | OpCode::Mul
                                                | OpCode::Div
                                                | OpCode::Rem
                                                | OpCode::BitAnd
                                                | OpCode::BitOr
                                                | OpCode::BitXor
                                                | OpCode::AddImm
                                                | OpCode::SubImm
                                                | OpCode::MulImm
                                                | OpCode::DivImm
                                                | OpCode::RemImm
                                                | OpCode::BitAndImm
                                                | OpCode::BitOrImm
                                                | OpCode::BitXorImm
                                                | OpCode::Inc
                                                | OpCode::Dec
                                                | OpCode::Neg
                                                | OpCode::BitNot
                                        );
                                    if !allowed {
                                        break;
                                    }
                                    if next.opcode() != OpCode::CheckTdz {
                                        let dest_signed = next.get_raw_operand_signed(0);
                                        if dest_signed == method_signed
                                            || dest_signed == object_signed
                                        {
                                            break;
                                        }
                                    }
                                    let reads_method = match next.opcode() {
                                        OpCode::Mov
                                        | OpCode::AddImm
                                        | OpCode::SubImm
                                        | OpCode::MulImm
                                        | OpCode::DivImm
                                        | OpCode::RemImm
                                        | OpCode::BitAndImm
                                        | OpCode::BitOrImm
                                        | OpCode::BitXorImm
                                        | OpCode::Neg
                                        | OpCode::BitNot
                                        | OpCode::CheckTdz => {
                                            next.get_raw_operand_signed(1) == method_signed
                                                || (next.opcode() == OpCode::CheckTdz
                                                    && next.get_raw_operand_signed(0)
                                                        == method_signed)
                                        }
                                        OpCode::Add
                                        | OpCode::Sub
                                        | OpCode::Mul
                                        | OpCode::Div
                                        | OpCode::Rem
                                        | OpCode::BitAnd
                                        | OpCode::BitOr
                                        | OpCode::BitXor => {
                                            next.get_raw_operand_signed(1) == method_signed
                                                || next.get_raw_operand_signed(2) == method_signed
                                        }
                                        OpCode::SetNamedProperty => {
                                            next.get_raw_operand_signed(2) == method_signed
                                        }
                                        _ => false,
                                    };
                                    if reads_method {
                                        break;
                                    }
                                }
                                found
                            }
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let Some((name_op, call_index)) = builtin_candidate {
                        pending_builtin = Some(PendingBuiltin {
                            call_index,
                            method_signed: instr.get_raw_operand_signed(0),
                            receiver_signed: object_signed,
                            name_op,
                        });
                        instrs.push(InlineInstr::Mov {
                            dest: InlineLoc::Spill(0),
                            src: InlineLoc::Spill(0),
                        });
                    } else if object_signed == 8 {
                        if !with_receiver {
                            return None;
                        }
                        let prop = match this_prop_names.iter().position(|&n| n == bits) {
                            Some(position) => position as u32,
                            None => {
                                if this_prop_names.len() >= 4 {
                                    return None;
                                }
                                this_prop_names.push(bits);
                                (this_prop_names.len() - 1) as u32
                            }
                        };
                        if op == OpCode::GetNamedProperty {
                            if deferred_snapshot[prop as usize] {
                                instrs.push(InlineInstr::Mov {
                                    dest: reg(0, true)?,
                                    src: InlineLoc::Spill(num_locals + 9 + prop),
                                });
                            } else {
                                instrs.push(InlineInstr::GetThis { dest: reg(0, true)?, prop });
                            }
                        } else {
                            this_prop_set_mask |= 1 << prop;
                            if defer_this_stores {
                                deferred_snapshot[prop as usize] = true;
                            } else {
                                seen_side_effect = true;
                            }
                            instrs.push(InlineInstr::SetThis {
                                src: reg(2, false)?,
                                prop,
                                deferred: defer_this_stores,
                            });
                        }
                    } else if op == OpCode::GetNamedProperty
                        && object_signed >= 9
                        && !seen_side_effect
                        && name
                            .as_string()
                            .as_flat_if_available()
                            .is_some_and(|flat| flat.eq_str("length"))
                    {
                        let arg = (object_signed - 9) as u32;
                        if arg as usize >= argc {
                            return None;
                        }
                        instrs.push(InlineInstr::GetArgLength { dest: reg(0, true)?, arg });
                    } else if op == OpCode::GetNamedProperty
                        && object_signed >= 9
                        && !seen_side_effect
                        && raw.get(index + 1).is_some_and(|(next, _)| {
                            next.opcode() == OpCode::CallWithReceiver
                                && next.get_raw_operand_signed(1) == instr.get_raw_operand_signed(0)
                                && next.get_raw_operand_signed(2) == object_signed
                                && next.get_raw_operand_unsigned(4) == 0
                        })
                        && string_methods == 0
                        && !jump_target_indices.contains(&(index + 1))
                        && name
                            .as_string()
                            .as_flat_if_available()
                            .and_then(|flat| {
                                ["toUpperCase", "toLowerCase", "trim", "trimStart", "trimEnd"]
                                    .iter()
                                    .position(|method| flat.eq_str(method))
                            })
                            .is_some()
                    {
                        let arg = (object_signed - 9) as u32;
                        if arg as usize >= argc {
                            return None;
                        }
                        let flat = name.as_string().as_flat_if_available().unwrap();
                        let method_op =
                            ["toUpperCase", "toLowerCase", "trim", "trimStart", "trimEnd"]
                                .iter()
                                .position(|method| flat.eq_str(method))
                                .unwrap() as u32;
                        string_methods |= 1 << method_op;
                        consumed.insert(index + 1);
                        let (next, _) = &raw[index + 1];
                        instrs.push(InlineInstr::StringMethod {
                            dest: loc(next.get_raw_operand_signed(0), true)?,
                            arg,
                            op: method_op,
                        });
                    } else if op == OpCode::GetNamedProperty && object_signed >= 9 {
                        // Own-property read on an argument object
                        // (sort comparator shape: a.v - b.v). The
                        // shape/disp guard is patched per distinct
                        // name; any miss re-executes through the
                        // helper, so getters/proto/accessors stay
                        // correct by never hitting the guard.
                        let arg = (object_signed - 9) as u32;
                        if arg as usize >= argc {
                            return None;
                        }
                        let prop = match arg_prop_names.iter().position(|&n| n == bits) {
                            Some(position) => position as u32,
                            None => {
                                if arg_prop_names.len() >= 4 {
                                    return None;
                                }
                                arg_prop_names.push(bits);
                                (arg_prop_names.len() - 1) as u32
                            }
                        };
                        instrs.push(InlineInstr::GetArgProp { dest: reg(0, true)?, arg, prop });
                    } else {
                        return None;
                    }
                }
                OpCode::LoadFromScope => {
                    uses_scope = true;
                    let dest = reg(0, true)?;
                    let scope_index = u32::try_from(instr.get_raw_operand_unsigned(1)).ok()?;
                    let depth = u32::try_from(instr.get_raw_operand_unsigned(2)).ok()?;
                    if depth > 4 || scope_index > 256 {
                        return None;
                    }
                    if let InlineLoc::Spill(slot) = dest {
                        last_scope_load.insert((0, slot), (scope_index, depth));
                    }
                    let mut scope = closure.scope_ptr();
                    for _ in 0..depth {
                        scope = scope.parent_ptr();
                    }
                    let value = scope.get_slot(scope_index as usize);
                    if value.is_symbol() && value.as_symbol().is_private() {
                        if seen_side_effect || seen_nonidempotent {
                            return None;
                        }
                        let bits = value.as_raw_bits();
                        private_names.insert(instr.get_raw_operand_signed(0), bits);
                        instrs.push(InlineInstr::LoadPrivateName {
                            dest,
                            index: scope_index,
                            depth,
                            bits,
                        });
                    } else {
                        instrs.push(InlineInstr::LoadScope { dest, index: scope_index, depth });
                    }
                }
                OpCode::StoreToScope => {
                    uses_scope = true;
                    has_scope_store = true;
                    seen_side_effect = true;
                    let scope_index = u32::try_from(instr.get_raw_operand_unsigned(1)).ok()?;
                    let depth = u32::try_from(instr.get_raw_operand_unsigned(2)).ok()?;
                    if depth > 4 || scope_index > 256 {
                        return None;
                    }
                    stored_scope.push((scope_index, depth));
                    instrs.push(InlineInstr::StoreScope {
                        src: reg(0, false)?,
                        index: scope_index,
                        depth,
                    });
                }
                OpCode::CheckTdz => {
                    let src = reg(0, false)?;
                    let proven = match src {
                        InlineLoc::Spill(slot) => last_scope_load
                            .get(&(0, slot))
                            .is_some_and(|slot_ref| stored_scope.contains(slot_ref)),
                        _ => false,
                    };
                    if !proven {
                        if seen_side_effect {
                            return None;
                        }
                        instrs.push(InlineInstr::CheckTdz { src });
                    } else {
                        // Keep instruction indices aligned with jump
                        // targets by emitting a no-op move to itself
                        // through a spill slot.
                        instrs.push(InlineInstr::Mov { dest: src, src });
                    }
                }
                OpCode::NewRegExp => {
                    // Only as a replace/search/test operand of a
                    // pending builtin call: the compiled constant
                    // is tracked by register and converted to a
                    // Const operand at the call, never exposed as
                    // a JS value in the plan.
                    let table = function.constant_table_ptr()?;
                    let value = table.get_constant(instr.get_raw_operand_unsigned(1));
                    if !value.is_pointer() {
                        return None;
                    }
                    compiled_regs
                        .insert(instr.get_raw_operand_signed(0), value.as_raw_bits() as i64);
                    instrs.push(InlineInstr::Mov {
                        dest: InlineLoc::Spill(0),
                        src: InlineLoc::Spill(0),
                    });
                }
                OpCode::CallWithReceiver => {
                    let pending = pending_builtin.take()?;
                    if pending.call_index != index
                        || instr.get_raw_operand_signed(1) != pending.method_signed
                        || instr.get_raw_operand_signed(2) != pending.receiver_signed
                    {
                        return None;
                    }
                    let call_argc = instr.get_raw_operand_unsigned(4);
                    let argv_signed = instr.get_raw_operand_signed(3);
                    let arg_loc = |i: usize| -> Option<InlineLoc> {
                        if i >= call_argc {
                            return Some(InlineLoc::Const(Value::undefined().as_raw_bits() as i64));
                        }
                        let signed = argv_signed - i as isize;
                        if signed < 0 {
                            ((-1 - signed) < num_locals as isize)
                                .then_some(InlineLoc::Spill((-1 - signed) as u32))
                        } else if signed >= 9 {
                            ((signed - 9) < argc as isize)
                                .then(|| loc(signed, false))
                                .flatten()
                        } else {
                            None
                        }
                    };
                    let dest = reg(0, true)?;
                    if !matches!(dest, InlineLoc::Spill(_)) {
                        return None;
                    }
                    let receiver = loc(pending.receiver_signed, false)?;
                    let mut arg0 = arg_loc(0)?;
                    let arg1 = arg_loc(1)?;
                    let mut builtin_op = match (pending.name_op, call_argc) {
                        (PLAN_BUILTIN_JOIN, 0) => PLAN_BUILTIN_JOIN_NOARG,
                        (PLAN_BUILTIN_TO_FIXED, 0) => PLAN_BUILTIN_TO_FIXED_NOARG,
                        (PLAN_BUILTIN_TO_STRING, 0) => PLAN_BUILTIN_TO_STRING_NOARG,
                        (PLAN_BUILTIN_SPLIT, 0) => PLAN_BUILTIN_SPLIT_NOARG,
                        (PLAN_BUILTIN_SPLIT, 2) => PLAN_BUILTIN_SPLIT_LIMIT,
                        (name_op, _) => name_op,
                    };
                    // Compiled-regexp literal operand conversion.
                    let arg0_signed = argv_signed;
                    if call_argc >= 1
                        && let Some(&compiled) = compiled_regs.get(&arg0_signed)
                    {
                        builtin_op = match builtin_op {
                            PLAN_BUILTIN_REPLACE => PLAN_BUILTIN_REPLACE_COMPILED,
                            PLAN_BUILTIN_REPLACE_ALL => PLAN_BUILTIN_REPLACE_ALL_COMPILED,
                            PLAN_BUILTIN_SEARCH => PLAN_BUILTIN_SEARCH_COMPILED,
                            PLAN_BUILTIN_MATCH => PLAN_BUILTIN_MATCH_COMPILED,
                            _ => return None,
                        };
                        arg0 = InlineLoc::Const(compiled);
                    }
                    let receiver =
                        if let Some(&compiled) = compiled_regs.get(&pending.receiver_signed) {
                            builtin_op = match builtin_op {
                                PLAN_BUILTIN_TEST => PLAN_BUILTIN_TEST_COMPILED,
                                PLAN_BUILTIN_EXEC => PLAN_BUILTIN_EXEC_COMPILED,
                                _ => return None,
                            };
                            InlineLoc::Const(compiled)
                        } else {
                            receiver
                        };
                    has_builtin_call = true;
                    match builtin_op {
                        PLAN_BUILTIN_DELETE | PLAN_BUILTIN_PUSH | PLAN_BUILTIN_POP => {
                            seen_side_effect = true;
                            seen_nonidempotent = true;
                        }
                        PLAN_BUILTIN_MAP_SET | PLAN_BUILTIN_SET_ADD => {
                            seen_side_effect = true;
                        }
                        _ => {}
                    }
                    compiled_regs.remove(&instr.get_raw_operand_signed(0));
                    instrs.push(InlineInstr::BuiltinCall {
                        dest,
                        op: builtin_op,
                        receiver,
                        arg0,
                        arg1,
                    });
                }
                OpCode::LoadGlobal | OpCode::LoadGlobalOrUnresolved => {
                    let cache_index = u32::try_from(instr.get_raw_operand_unsigned(2)).ok()?;
                    instrs.push(InlineInstr::LoadGlobal { dest: reg(0, true)?, cache_index });
                }
                OpCode::Call => {
                    // Self-recursive call candidate: plain call,
                    // same argc as the plan site (so Arg locs
                    // line up in the inner frame), callee loaded
                    // from scope/global/Func, no side effect or
                    // non-idempotent op before it. The emission
                    // identity guard misses to the helper when
                    // the callee is not this function.
                    let call_argc = instr.get_raw_operand_unsigned(3);
                    let callee_signed = instr.get_raw_operand_signed(1);
                    if pending_builtin.is_some()
                        || with_receiver
                        || seen_side_effect
                        || seen_nonidempotent
                        || call_argc != argc
                        || call_argc > 2
                        || !(callee_signed == 6
                            || callee_regs
                                .get(&callee_signed)
                                .is_some_and(|name| match name {
                                    None => true,
                                    Some(bits) => {
                                        let name = Value::from_raw_bits(*bits);
                                        name.is_string()
                                            && function.name().is_some_and(|fname| {
                                                fname
                                                    .as_flat_if_available()
                                                    .zip(name.as_string().as_flat_if_available())
                                                    .is_some_and(|(a, b)| {
                                                        a.len() == b.len()
                                                            && (0..a.len()).all(|i| {
                                                                a.code_unit_at(i)
                                                                    == b.code_unit_at(i)
                                                            })
                                                    })
                                            })
                                    }
                                }))
                    {
                        // Not a recursive candidate: partial
                        // inlining bails here, as before.
                        if seen_side_effect || !seen_conditional {
                            return None;
                        }
                        partial = true;
                        instrs.push(InlineInstr::Bail);
                        continue;
                    }
                    let argv_signed = instr.get_raw_operand_signed(2);
                    let arg_loc = |i: usize| -> Option<InlineLoc> {
                        if i >= call_argc {
                            return Some(InlineLoc::Const(Value::undefined().as_raw_bits() as i64));
                        }
                        let signed = argv_signed - i as isize;
                        if signed < 0 {
                            ((-1 - signed) < num_locals as isize)
                                .then_some(InlineLoc::Spill((-1 - signed) as u32))
                        } else if signed >= 9 {
                            ((signed - 9) < argc as isize)
                                .then(|| loc(signed, false))
                                .flatten()
                        } else {
                            None
                        }
                    };
                    let dest = reg(0, true);
                    let callee = loc(callee_signed, false);
                    let (arg0, arg1) = (arg_loc(0), arg_loc(1));
                    let (Some(dest), Some(callee), Some(arg0), Some(arg1)) =
                        (dest, callee, arg0, arg1)
                    else {
                        if seen_side_effect || !seen_conditional {
                            return None;
                        }
                        partial = true;
                        instrs.push(InlineInstr::Bail);
                        continue;
                    };
                    if !matches!(dest, InlineLoc::Spill(_)) {
                        return None;
                    }
                    seen_recursive = true;
                    instrs.push(InlineInstr::RecursiveCall {
                        dest,
                        callee,
                        arg0,
                        arg1,
                        argc: call_argc as u32,
                    });
                }
                OpCode::Ret => {
                    if pending_builtin.is_some() {
                        return None;
                    }
                    seen_ret = true;
                    instrs.push(InlineInstr::Ret { src: reg(0, false)? });
                }
                OpCode::WidePrefix | OpCode::ExtraWidePrefix => {
                    instrs.push(InlineInstr::Mov {
                        dest: InlineLoc::Spill(0),
                        src: InlineLoc::Spill(0),
                    });
                }
                _ => {
                    // Partial inlining: the complex path bails to the
                    // helper. Only sound with no side effects anywhere
                    // and a conditional guarding the bail (fib shape).
                    if seen_side_effect || !seen_conditional {
                        return None;
                    }
                    partial = true;
                    instrs.push(InlineInstr::Bail);
                }
            }
        }
        if !seen_ret || (partial && seen_side_effect) || pending_builtin.is_some() {
            return None;
        }
        // Keep speculative loose comparisons confined to read-only methods.
        // A non-SMI operand must be able to restart the entire call.
        if has_smi_eq
            && (seen_side_effect
                || this_prop_set_mask != 0
                || has_builtin_call
                || string_methods != 0
                || partial
                || has_scope_store)
        {
            return None;
        }
        // Recursive plans re-execute the whole call on any
        // miss, so the body must be observably pure: no
        // stores, builtin/string-method calls, this-props, or
        // partial bail. Arg-prop reads and scope loads are
        // pure behind their guards.
        if seen_recursive
            && (partial
                || seen_side_effect
                || has_scope_store
                || has_builtin_call
                || string_methods != 0
                || !this_prop_names.is_empty()
                || with_receiver)
        {
            return None;
        }
        // A builtin call on `this` itself could observe a
        // deferred this-store through a property the helper
        // reads directly (array length); keep those plans out.
        if deferred_snapshot.iter().any(|&taken| taken)
            && instrs.iter().any(|instr| {
                matches!(
                    instr,
                    InlineInstr::BuiltinCall { receiver, .. }
                        if *receiver == InlineLoc::This
                )
            })
        {
            return None;
        }
        let uses_this = instrs.iter().any(|instr| match instr {
            InlineInstr::GetThis { .. } | InlineInstr::SetThis { .. } => true,
            InlineInstr::Mov { src, .. } => *src == InlineLoc::This,
            InlineInstr::Bin { l, r, .. }
            | InlineInstr::Rel { l, r, .. }
            | InlineInstr::StrictEq { l, r, .. }
            | InlineInstr::SmiEq { l, r, .. } => *l == InlineLoc::This || *r == InlineLoc::This,
            InlineInstr::BinImm { l, .. } => *l == InlineLoc::This,
            InlineInstr::Neg { src, .. } | InlineInstr::BitNot { src, .. } => {
                *src == InlineLoc::This
            }
            InlineInstr::JumpCond { src, .. } | InlineInstr::CheckTdz { src } => {
                *src == InlineLoc::This
            }
            InlineInstr::Ret { src } => *src == InlineLoc::This,
            InlineInstr::StoreScope { src, .. } => *src == InlineLoc::This,
            InlineInstr::BuiltinCall { receiver, arg0, arg1, .. } => {
                *receiver == InlineLoc::This || *arg0 == InlineLoc::This || *arg1 == InlineLoc::This
            }
            _ => false,
        });
        Some(InlinePlan {
            via: PlanVia::Direct,
            function: closure.function_ptr().as_ptr().addr(),
            instrs,
            // Spill layout: locals, missing-arg writes
            // (num_locals..+8), receiver (num_locals+8),
            // deferred this-store snapshots (num_locals+9..+13).
            num_spill: num_locals + 13 + if seen_recursive { 3 } else { 0 },
            num_locals,
            argc: argc as u32,
            written_args,
            this_prop_names,
            this_prop_set_mask,
            arg_prop_names,
            uses_scope,
            partial,
            has_scope_store,
            string_methods,
            has_builtin_call,
            has_recursive_call: seen_recursive,
            has_smi_eq,
            uses_this,
            is_strict: function.is_strict(),
        })
    }

    /// Emit an inline plan at a call site. Falls through to the
    /// ordinary call emission on any guard miss (the miss label is
    /// at the end, with the spill frame already released); on
    /// success jumps to `successor`. R11 holds the receiver or
    /// scope base, R8 the patched property displacement; body
    /// scratch is RAX/R9/R10 only.
    #[allow(clippy::too_many_arguments)]
    fn emit_inline_plan(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        plan: &InlinePlan,
        pc: usize,
        dest_off: InlineAddr,
        function_off: InlineAddr,
        receiver_off: Option<InlineAddr>,
        argv_off: InlineAddr,
        successor: dynasmrt::DynamicLabel,
        patch_sites: &mut Vec<(usize, u32, u32, u32, u32, u32)>,
        // Offset from RSP at plan entry (before the spill
        // frame) to the VM pointer slot, for StringMethod
        // helper calls. None in the sort comparator stub,
        // where string-method plans are rejected at recording.
        vm_off: Option<i32>,
        // Offset from RSP at plan entry to the fusion driver
        // state (result/acc at +0, thisArg at +56), rooted by
        // the StringMethod helper across its allocation.
        state_off: Option<i32>,
    ) {
        let tag = Value::raw_smi(0).as_raw_bits() as i64;
        let smi_tag = (Value::raw_smi(0).as_raw_bits() >> 48) as i32;
        let bool_tag = Value::bool(false).as_raw_bits() as i64;
        let empty_tag = (Value::empty().as_raw_bits() >> 48) as i32;
        let spill = ((plan.num_spill * 8).div_ceil(16) * 16) as i32;
        let miss = ops.new_dynamic_label();
        let labels: Vec<_> = plan
            .instrs
            .iter()
            .map(|_| ops.new_dynamic_label())
            .collect();
        // Recursive plans re-enter this emission natively. The
        // outermost entry pushes a zero marker (plus padding,
        // keeping helper-call alignment); a recursive call
        // pushes its return address in the marker slot. Ret
        // and miss pop the marker: zero means outermost
        // (successor / fall through to the ordinary call),
        // nonzero is the return address, with miss writing an
        // empty sentinel to the inner dest slot first. Extra
        // spill slots (last three) hold VM ptr, result ptr,
        // and recursion depth for the budget refill helper.
        let recursive = plan.has_recursive_call;
        let entry_label = ops.new_dynamic_label();
        let after_label = ops.new_dynamic_label();
        let (frame_lo, frame_hi) = if recursive {
            match (dest_off, argv_off, function_off) {
                (
                    InlineAddr::Frame(dest),
                    InlineAddr::Frame(argv),
                    InlineAddr::Frame(function_off),
                ) => {
                    let lo = function_off.min(argv - 8).min(dest);
                    let hi = (function_off + 8).max(argv + 8).max(dest + 8);
                    (lo, hi)
                }
                _ => (0, 0),
            }
        } else {
            (0, 0)
        };
        if recursive
            && (vm_off.is_none()
                || matches!(dest_off, InlineAddr::Stack(_))
                || matches!(argv_off, InlineAddr::Stack(_))
                || matches!(function_off, InlineAddr::Stack(_)))
        {
            // No segment budget/refill contract (stub/fusion
            // drivers exclude recursive plans at recording;
            // this is the defensive path).
            dynasm!(ops ; jmp =>after_label);
        }
        if recursive {
            dynasm!(ops
                ; sub rsp, 16
                ; mov QWORD [rsp], BYTE 0
                ; =>entry_label);
        }
        dynasm!(ops ; sub rsp, spill ; cmp edx, BYTE 16 ; jl =>miss);
        // Function identity guard. ClosureObject layout:
        // shape/named/array/hash (32), function (32), scope (40).
        // The function slot must hold a pointer; a non-pointer
        // would fault on the load, so tag-check first.
        let function = plan.function as i64;
        match function_off {
            InlineAddr::Frame(off) => dynasm!(ops ; mov rax, QWORD [rcx+off]),
            InlineAddr::Stack(off) => dynasm!(ops ; mov rax, QWORD [rsp+off]),
        }
        dynasm!(ops
            ; mov r9, rax ; shr r9, BYTE 48 ; test r9d, r9d ; jnz =>miss
            ; mov r9, QWORD [rax+32]
            ; mov r10, QWORD function);
        mark_ref(ops, patch_sites, HEAP_REF);
        dynasm!(ops ; cmp r9, r10 ; jne =>miss);
        // A sloppy function sees a primitive receiver converted to an object
        // and a nullish one replaced, which only the ordinary call does. Plans
        // with this-props check the shape of an object below.
        if plan.uses_this
            && !plan.is_strict
            && plan.this_prop_names.is_empty()
            && let Some(receiver_off) = receiver_off
        {
            let shape_kind = crate::runtime::HeapItemKind::Shape as i8;
            match receiver_off {
                InlineAddr::Frame(off) => dynasm!(ops ; mov r9, QWORD [rcx+off]),
                InlineAddr::Stack(off) => dynasm!(ops ; mov r9, QWORD [rsp+off]),
            }
            dynasm!(ops
                ; mov r10, r9 ; shr r10, BYTE 48 ; test r10d, r10d ; jnz =>miss
                ; mov r9, QWORD [r9]
                ; cmp BYTE [r9+16], shape_kind ; jae =>miss);
        }
        if plan.uses_scope {
            dynasm!(ops ; mov r11, QWORD [rax+40]);
        }
        for index in (0..8).filter(|index| plan.written_args & (1 << index) != 0) {
            let shadow = ((plan.num_locals + index) * 8) as i32;
            if index >= plan.argc {
                let undefined_bits = Value::undefined().as_raw_bits() as i64;
                dynasm!(ops ; mov rax, QWORD undefined_bits);
            } else {
                match argv_off {
                    InlineAddr::Frame(base) => {
                        let off = base - (index * 8) as i32;
                        dynasm!(ops ; mov rax, QWORD [rcx+off]);
                    }
                    InlineAddr::Stack(base) => {
                        let off = base + (index * 8) as i32;
                        dynasm!(ops ; mov rax, QWORD [rsp+off]);
                    }
                }
            }
            dynasm!(ops ; mov QWORD [rsp+shadow], rax);
        }
        let vm_slot = ((plan.num_spill - 3) * 8) as i32;
        let result_slot = ((plan.num_spill - 2) * 8) as i32;
        let depth_slot = ((plan.num_spill - 1) * 8) as i32;
        if recursive {
            let vm_off = vm_off.expect("recursive plan needs vm_off");
            let inner = ops.new_dynamic_label();
            let done = ops.new_dynamic_label();
            dynasm!(ops
                ; cmp QWORD [rsp+spill], BYTE 0
                ; jne =>inner
                ; mov rax, QWORD [rsp+spill+16+vm_off]
                ; mov QWORD [rsp+vm_slot], rax
                ; mov rax, QWORD [rsp+spill+16+vm_off+24]
                ; mov QWORD [rsp+result_slot], rax
                ; mov QWORD [rsp+depth_slot], BYTE 0
                ; jmp =>done
                ; =>inner
                ; mov rax, QWORD [rcx+frame_hi]
                ; mov QWORD [rsp+vm_slot], rax
                ; mov rax, QWORD [rcx+frame_hi+8]
                ; mov QWORD [rsp+result_slot], rax
                ; mov rax, QWORD [rcx+frame_hi+16]
                ; mov QWORD [rsp+depth_slot], rax
                ; =>done);
        }
        // Receiver spill slot / deferred snapshot slots (see
        // analyze_inline spill layout).
        let receiver_slot = ((plan.num_spill - if recursive { 8 } else { 5 }) * 8) as i32;
        if !plan.this_prop_names.is_empty() {
            // One entry shape guard covers every this-prop
            // access: nothing in a plan can change the receiver
            // shape (no JS runs; builtin helpers validate and
            // miss before side effects, and a collection epoch
            // miss exits before Ret). Per-property
            // displacements are patched at each access site.
            let receiver_off = receiver_off.expect("this-prop plan needs receiver");
            match receiver_off {
                InlineAddr::Frame(off) => dynasm!(ops ; mov rax, QWORD [rcx+off]),
                InlineAddr::Stack(off) => dynasm!(ops ; mov rax, QWORD [rsp+off]),
            }
            dynasm!(ops
                ; mov r9, rax ; shr r9, BYTE 48 ; test r9d, r9d ; jnz =>miss
                ; mov r9, QWORD [rax]
                ; mov r10, QWORD 0);
            let shape_off = (ops.offset().0 - 8) as u32;
            dynasm!(ops ; cmp r9, r10 ; jne =>miss
                ; mov QWORD [rsp+receiver_slot], rax);
            patch_sites.push((pc, shape_off, 0, 0, 0, 0));
        }
        macro_rules! load_loc {
            ($loc:expr, $reg:ident) => {
                match $loc {
                    InlineLoc::Spill(slot) => {
                        let off = (slot * 8) as i32;
                        dynasm!(ops ; mov $reg, QWORD [rsp+off]);
                    }
                    InlineLoc::Arg(index) if plan.written_args & (1 << index) != 0 => {
                        let off = ((plan.num_locals + index) * 8) as i32;
                        dynasm!(ops ; mov $reg, QWORD [rsp+off]);
                    }
                    InlineLoc::Arg(index) => match argv_off {
                        InlineAddr::Frame(base) => {
                            let off = base - (index * 8) as i32;
                            dynasm!(ops ; mov $reg, QWORD [rcx+off]);
                        }
                        InlineAddr::Stack(base) => {
                            let off = base + (index * 8) as i32;
                            dynasm!(ops ; mov $reg, QWORD [rsp+off]);
                        }
                    },
                    InlineLoc::This => {
                        match receiver_off.expect("this loc needs receiver") {
                            InlineAddr::Frame(off) => {
                                dynasm!(ops ; mov $reg, QWORD [rcx+off])
                            }
                            InlineAddr::Stack(off) => {
                                dynasm!(ops ; mov $reg, QWORD [rsp+off])
                            }
                        }
                    }
                    InlineLoc::Func => match function_off {
                        InlineAddr::Frame(off) => dynasm!(ops ; mov $reg, QWORD [rcx+off]),
                        InlineAddr::Stack(off) => dynasm!(ops ; mov $reg, QWORD [rsp+off]),
                    },
                    InlineLoc::Const(bits) => {
                        dynasm!(ops ; mov $reg, QWORD bits);
                        mark_value(ops, patch_sites, bits as u64);
                    }
                }
            };
        }
        macro_rules! store_loc {
            ($loc:expr, $reg:ident) => {
                match $loc {
                    InlineLoc::Spill(slot) => {
                        let off = (slot * 8) as i32;
                        dynasm!(ops ; mov QWORD [rsp+off], $reg);
                    }
                    _ => unreachable!("inline dest must be a spill slot"),
                }
            };
        }
        macro_rules! load_smi_loc {
            ($loc:expr, $reg:ident) => {{
                load_loc!($loc, $reg);
                dynasm!(ops ; mov rax, $reg ; shr rax, BYTE 48
                    ; cmp eax, smi_tag ; jne =>miss);
            }};
        }
        macro_rules! store_smi_result {
            ($dest:expr) => {{
                dynasm!(ops ; mov r9d, r9d ; mov rax, QWORD tag ; or rax, r9);
                store_loc!($dest, rax);
            }};
        }

        // Phase 0: double-capable plan arithmetic. Load a loc as a
        // number into an XMM register, mirroring emit_numeric_inline
        // classification (SMI / canonical NaN / negated double);
        // non-numbers miss to the helper. Scratch RAX/R8/XMM2; R11
        // (scope/this base) and RCX/EDX are preserved.
        macro_rules! load_num_loc {
            ($loc:expr, $xmm:ident) => {{
                let smi = ops.new_dynamic_label();
                let nan = ops.new_dynamic_label();
                let dbl = ops.new_dynamic_label();
                let done = ops.new_dynamic_label();
                load_loc!($loc, rax);
                dynasm!(ops
                    ; mov r8, rax ; shr r8, BYTE 48
                    ; cmp r8d, 0x8001 ; je =>smi
                    ; cmp r8d, 0x8007 ; je =>nan
                    ; test r8d, r8d ; jz =>miss
                    ; cmp r8d, 0x8002 ; jb =>dbl
                    ; cmp r8d, 0x8006 ; jbe =>miss
                    ; =>dbl ; movq $xmm, rax
                    ; pcmpeqd xmm2, xmm2 ; xorpd $xmm, xmm2
                    ; jmp =>done
                    ; =>nan ; mov rax, QWORD f64::NAN.to_bits() as i64
                    ; movq $xmm, rax ; jmp =>done
                    ; =>smi ; movsxd rax, eax ; cvtsi2sd $xmm, rax
                    ; =>done);
            }};
        }
        // Store XMM0 to a loc canonicalized like Value::number:
        // integral in-range -> SMI (except -0), NaN -> canonical.
        // Plan results escape to caller slots/heap, so no delayed
        // (non-canonical) representation may leak from here.
        macro_rules! store_canonical {
            ($dest:expr) => {{
                let nan_store = ops.new_dynamic_label();
                let double_store = ops.new_dynamic_label();
                let smi_store = ops.new_dynamic_label();
                let done = ops.new_dynamic_label();
                let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
                dynasm!(ops
                    ; ucomisd xmm0, xmm0 ; jp =>nan_store
                    ; cvttsd2si r9, xmm0
                    ; cmp r9, 2147483647 ; jg =>double_store
                    ; cmp r9, -2147483648 ; jl =>double_store
                    ; cvtsi2sd xmm1, r9 ; ucomisd xmm0, xmm1
                    ; jne =>double_store
                    ; test r9, r9 ; jnz =>smi_store
                    ; movq rax, xmm0 ; test rax, rax ; js =>double_store
                    ; =>smi_store ; mov r9d, r9d
                    ; mov rax, QWORD tag ; or rax, r9
                    ; jmp =>done
                    ; =>nan_store ; mov rax, QWORD nan_bits
                    ; jmp =>done
                    ; =>double_store ; movq rax, xmm0 ; not rax
                    ; =>done);
                store_loc!($dest, rax);
            }};
        }
        // Store XMM0 delayed (non-canonical integral double ok);
        // only for spill/arg locs tracked as known-double, and
        // canonicalized at Ret / heap-store escape points.
        macro_rules! store_delayed {
            ($dest:expr) => {{
                let nan_store = ops.new_dynamic_label();
                let done = ops.new_dynamic_label();
                let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
                dynasm!(ops
                    ; ucomisd xmm0, xmm0 ; jp =>nan_store
                    ; movq rax, xmm0 ; not rax ; jmp =>done
                    ; =>nan_store ; mov rax, QWORD nan_bits
                    ; =>done);
                store_loc!($dest, rax);
            }};
        }
        macro_rules! load_known_double {
            ($loc:expr, $xmm:ident) => {{
                load_loc!($loc, rax);
                dynasm!(ops ; movq $xmm, rax
                    ; pcmpeqd xmm2, xmm2 ; xorpd $xmm, xmm2);
            }};
        }
        // XMM0 = XMM0 % XMM1 with JS (fmod) semantics via x87
        // fprem, which is exact. NaN/zero-divisor/inf-dividend
        // cases produce NaN through fprem itself; the result
        // sign follows the dividend, as JS requires.
        macro_rules! rem_xmm {
            () => {{
                dynasm!(ops
                    ; sub rsp, 16
                    ; movq QWORD [rsp], xmm0
                    ; movq QWORD [rsp+8], xmm1
                    ; fld QWORD [rsp+8]
                    ; fld QWORD [rsp]
                    // Each step reduces the exponent by at most 63. C2 is
                    // set until the remainder is complete.
                    ; rem_step:
                    ; fprem
                    ; fnstsw ax
                    ; test eax, 0x400 ; jnz <rem_step
                    ; fstp QWORD [rsp]
                    ; fstp QWORD [rsp+8]
                    ; movq xmm0, QWORD [rsp]
                    ; add rsp, 16);
            }};
        }
        // Locs proven to hold a (possibly non-canonical) double
        // by a preceding numeric op in this straight-line stretch.
        let mut known_double: HashSet<InlineLoc> = Default::default();
        // Deferred this-store properties snapshotted so far in
        // emission order; written back at Ret.
        let mut deferred_props: Vec<u32> = Vec::new();
        let jump_targets: HashSet<usize> = plan
            .instrs
            .iter()
            .filter_map(|instr| match instr {
                InlineInstr::Jump { target } | InlineInstr::JumpCond { target, .. } => {
                    Some(*target)
                }
                _ => None,
            })
            .collect();
        for (index, instr) in plan.instrs.iter().enumerate() {
            if jump_targets.contains(&index) {
                known_double.clear();
            }
            // Any write clears the fact unless the arm re-proves it
            // (delayed numeric result) or propagates it (Mov).
            match *instr {
                InlineInstr::Bin { dest, .. }
                | InlineInstr::BinImm { dest, .. }
                | InlineInstr::Rel { dest, .. }
                | InlineInstr::StrictEq { dest, .. }
                | InlineInstr::SmiEq { dest, .. }
                | InlineInstr::Neg { dest, .. }
                | InlineInstr::BitNot { dest, .. }
                | InlineInstr::GetThis { dest, .. }
                | InlineInstr::GetArgProp { dest, .. }
                | InlineInstr::GetArgLength { dest, .. }
                | InlineInstr::StringMethod { dest, .. }
                | InlineInstr::BuiltinCall { dest, .. }
                | InlineInstr::LoadGlobal { dest, .. }
                | InlineInstr::RecursiveCall { dest, .. }
                | InlineInstr::LoadPrivateName { dest, .. }
                | InlineInstr::LoadScope { dest, .. } => {
                    // Operand facts are read before this in arms
                    // that need them via l_known/r_known snapshots;
                    // dest==operand keeps its fact for that read.
                    let operand_known = match *instr {
                        InlineInstr::Bin { l, r, .. } => {
                            (l == dest && known_double.contains(&l))
                                || (r == dest && known_double.contains(&r))
                        }
                        InlineInstr::BinImm { l, .. } => l == dest && known_double.contains(&l),
                        _ => false,
                    };
                    if !operand_known {
                        known_double.remove(&dest);
                    }
                }
                InlineInstr::IncDec { loc, .. } => {
                    known_double.remove(&loc);
                }
                _ => {}
            }
            dynasm!(ops ; =>labels[index]);
            match *instr {
                InlineInstr::Mov { dest, src } => {
                    if known_double.contains(&src) {
                        known_double.insert(dest);
                    } else {
                        known_double.remove(&dest);
                    }
                    if dest != src {
                        load_loc!(src, rax);
                        store_loc!(dest, rax);
                    }
                }
                InlineInstr::Bin { op, dest, l, r } => {
                    let l_known = known_double.contains(&l);
                    let r_known = known_double.contains(&r);
                    if matches!(
                        op,
                        InlineBinOp::Add | InlineBinOp::Sub | InlineBinOp::Mul | InlineBinOp::Rem
                    ) && (l_known || r_known)
                    {
                        if l_known {
                            load_known_double!(l, xmm0);
                        } else {
                            load_num_loc!(l, xmm0);
                        }
                        if r_known {
                            load_known_double!(r, xmm1);
                        } else {
                            load_num_loc!(r, xmm1);
                        }
                        match op {
                            InlineBinOp::Add => dynasm!(ops ; addsd xmm0, xmm1),
                            InlineBinOp::Sub => dynasm!(ops ; subsd xmm0, xmm1),
                            InlineBinOp::Mul => dynasm!(ops ; mulsd xmm0, xmm1),
                            InlineBinOp::Rem => rem_xmm!(),
                            _ => unreachable!(),
                        }
                        store_delayed!(dest);
                        known_double.insert(dest);
                    } else {
                        match op {
                            InlineBinOp::And | InlineBinOp::Or | InlineBinOp::Xor => {
                                load_smi_loc!(l, r9);
                                load_smi_loc!(r, r10);
                                match op {
                                    InlineBinOp::And => dynasm!(ops ; and r9d, r10d),
                                    InlineBinOp::Or => dynasm!(ops ; or r9d, r10d),
                                    _ => dynasm!(ops ; xor r9d, r10d),
                                }
                                store_smi_result!(dest);
                            }
                            InlineBinOp::Div => {
                                if l_known {
                                    load_known_double!(l, xmm0);
                                } else {
                                    load_num_loc!(l, xmm0);
                                }
                                if r_known {
                                    load_known_double!(r, xmm1);
                                } else {
                                    load_num_loc!(r, xmm1);
                                }
                                dynasm!(ops ; divsd xmm0, xmm1);
                                store_delayed!(dest);
                                known_double.insert(dest);
                            }
                            _ => {
                                // SMI fast path; overflow / non-SMI falls
                                // into the double path, which re-reads the
                                // operands (dest not yet stored).
                                let dbl = ops.new_dynamic_label();
                                let done = ops.new_dynamic_label();
                                load_loc!(l, r9);
                                dynasm!(ops ; mov rax, r9 ; shr rax, BYTE 48
                                ; cmp eax, smi_tag ; jne =>dbl);
                                load_loc!(r, r10);
                                dynasm!(ops ; mov rax, r10 ; shr rax, BYTE 48
                                ; cmp eax, smi_tag ; jne =>dbl);
                                match op {
                                    InlineBinOp::Add => {
                                        dynasm!(ops ; add r9d, r10d ; jo =>dbl)
                                    }
                                    InlineBinOp::Sub => {
                                        dynasm!(ops ; sub r9d, r10d ; jo =>dbl)
                                    }
                                    InlineBinOp::Mul => {
                                        // A zero product with a negative factor is -0.
                                        dynasm!(ops
                                        ; mov eax, r9d ; imul r9d, r10d ; jo =>dbl
                                        ; test r9d, r9d ; jnz >mul_sign_ok
                                        ; or eax, r10d ; js =>dbl
                                        ; mul_sign_ok:)
                                    }
                                    InlineBinOp::Rem => {
                                        dynasm!(ops ; test r10d, r10d ; jz =>dbl
                                        ; cmp r10d, -1 ; jne >rem_ok
                                        ; cmp r9d, -2147483648 ; je =>dbl
                                        ; rem_ok:
                                        ; mov r8d, edx
                                        ; mov eax, r9d ; cdq ; idiv r10d
                                        ; mov r9d, edx ; mov edx, r8d
                                        // A zero remainder of a negative dividend is -0.
                                        ; test r9d, r9d ; jnz >rem_sign_ok
                                        ; test eax, eax ; jz >rem_sign_ok
                                        ; xor eax, r10d ; js =>dbl
                                        ; rem_sign_ok:);
                                    }
                                    _ => unreachable!(),
                                }
                                store_smi_result!(dest);
                                dynasm!(ops ; jmp =>done ; =>dbl);
                                load_num_loc!(l, xmm0);
                                load_num_loc!(r, xmm1);
                                match op {
                                    InlineBinOp::Add => dynasm!(ops ; addsd xmm0, xmm1),
                                    InlineBinOp::Sub => dynasm!(ops ; subsd xmm0, xmm1),
                                    InlineBinOp::Mul => dynasm!(ops ; mulsd xmm0, xmm1),
                                    InlineBinOp::Rem => rem_xmm!(),
                                    _ => unreachable!(),
                                }
                                store_canonical!(dest);
                                dynasm!(ops ; =>done);
                                known_double.remove(&dest);
                            }
                        }
                    }
                }
                InlineInstr::BinImm { op, dest, l, imm } => {
                    let l_known = known_double.contains(&l);
                    if matches!(
                        op,
                        InlineBinOp::Add | InlineBinOp::Sub | InlineBinOp::Mul | InlineBinOp::Rem
                    ) && l_known
                    {
                        load_known_double!(l, xmm0);
                        dynasm!(ops ; mov r10d, imm ; movsxd r10, r10d
                            ; cvtsi2sd xmm1, r10);
                        match op {
                            InlineBinOp::Add => dynasm!(ops ; addsd xmm0, xmm1),
                            InlineBinOp::Sub => dynasm!(ops ; subsd xmm0, xmm1),
                            InlineBinOp::Mul => dynasm!(ops ; mulsd xmm0, xmm1),
                            InlineBinOp::Rem => rem_xmm!(),
                            _ => unreachable!(),
                        }
                        store_delayed!(dest);
                        known_double.insert(dest);
                    } else {
                        match op {
                            InlineBinOp::And | InlineBinOp::Or | InlineBinOp::Xor => {
                                load_smi_loc!(l, r9);
                                match op {
                                    InlineBinOp::And => dynasm!(ops ; and r9d, imm),
                                    InlineBinOp::Or => dynasm!(ops ; or r9d, imm),
                                    _ => dynasm!(ops ; xor r9d, imm),
                                }
                                store_smi_result!(dest);
                            }
                            InlineBinOp::Div => {
                                if l_known {
                                    load_known_double!(l, xmm0);
                                } else {
                                    load_num_loc!(l, xmm0);
                                }
                                dynasm!(ops ; mov r10d, imm ; movsxd r10, r10d
                                ; cvtsi2sd xmm1, r10 ; divsd xmm0, xmm1);
                                store_delayed!(dest);
                                known_double.insert(dest);
                            }
                            _ => {
                                let dbl = ops.new_dynamic_label();
                                let done = ops.new_dynamic_label();
                                load_loc!(l, r9);
                                dynasm!(ops ; mov rax, r9 ; shr rax, BYTE 48
                                ; cmp eax, smi_tag ; jne =>dbl);
                                match op {
                                    InlineBinOp::Add => {
                                        dynasm!(ops ; add r9d, imm ; jo =>dbl)
                                    }
                                    InlineBinOp::Sub => {
                                        dynasm!(ops ; sub r9d, imm ; jo =>dbl)
                                    }
                                    InlineBinOp::Mul => {
                                        dynasm!(ops
                                        ; mov eax, r9d ; imul r9d, r9d, imm ; jo =>dbl
                                        ; test r9d, r9d ; jnz >mul_sign_ok
                                        ; or eax, imm ; js =>dbl
                                        ; mul_sign_ok:)
                                    }
                                    InlineBinOp::Rem => {
                                        if imm == 0 {
                                            dynasm!(ops ; jmp =>dbl);
                                        } else {
                                            dynasm!(ops ; mov r10d, imm
                                            ; cmp r10d, -1 ; jne >rem_ok
                                            ; cmp r9d, -2147483648 ; je =>dbl
                                            ; rem_ok:
                                            ; mov r8d, edx
                                            ; mov eax, r9d ; cdq ; idiv r10d
                                            ; mov r9d, edx ; mov edx, r8d
                                            // A zero remainder of a negative dividend is -0.
                                            ; test r9d, r9d ; jnz >rem_sign_ok
                                            ; test eax, eax ; jz >rem_sign_ok
                                            ; xor eax, r10d ; js =>dbl
                                            ; rem_sign_ok:);
                                        }
                                    }
                                    _ => unreachable!(),
                                }
                                store_smi_result!(dest);
                                dynasm!(ops ; jmp =>done ; =>dbl);
                                load_num_loc!(l, xmm0);
                                dynasm!(ops ; mov r10d, imm ; movsxd r10, r10d
                                ; cvtsi2sd xmm1, r10);
                                match op {
                                    InlineBinOp::Add => dynasm!(ops ; addsd xmm0, xmm1),
                                    InlineBinOp::Sub => dynasm!(ops ; subsd xmm0, xmm1),
                                    InlineBinOp::Mul => dynasm!(ops ; mulsd xmm0, xmm1),
                                    InlineBinOp::Rem => rem_xmm!(),
                                    _ => unreachable!(),
                                }
                                store_canonical!(dest);
                                dynasm!(ops ; =>done);
                                known_double.remove(&dest);
                            }
                        }
                    }
                }
                InlineInstr::Rel { op, dest, l, r } => {
                    let dbl = ops.new_dynamic_label();
                    let done = ops.new_dynamic_label();
                    let false_store = ops.new_dynamic_label();
                    load_loc!(l, r9);
                    dynasm!(ops ; mov rax, r9 ; shr rax, BYTE 48
                        ; cmp eax, smi_tag ; jne =>dbl);
                    load_loc!(r, r10);
                    dynasm!(ops ; mov rax, r10 ; shr rax, BYTE 48
                        ; cmp eax, smi_tag ; jne =>dbl
                        ; cmp r9d, r10d);
                    match op {
                        InlineRelOp::Lt => dynasm!(ops ; setl al),
                        InlineRelOp::Le => dynasm!(ops ; setle al),
                        InlineRelOp::Gt => dynasm!(ops ; setg al),
                        InlineRelOp::Ge => dynasm!(ops ; setge al),
                    }
                    dynasm!(ops ; movzx eax, al
                        ; mov r10, QWORD bool_tag ; or rax, r10);
                    store_loc!(dest, rax);
                    dynasm!(ops ; jmp =>done ; =>dbl);
                    if known_double.contains(&l) {
                        load_known_double!(l, xmm0);
                    } else {
                        load_num_loc!(l, xmm0);
                    }
                    if known_double.contains(&r) {
                        load_known_double!(r, xmm1);
                    } else {
                        load_num_loc!(r, xmm1);
                    }
                    dynasm!(ops ; ucomisd xmm0, xmm1 ; jp =>false_store);
                    match op {
                        InlineRelOp::Lt => dynasm!(ops ; setb al),
                        InlineRelOp::Le => dynasm!(ops ; setbe al),
                        InlineRelOp::Gt => dynasm!(ops ; seta al),
                        InlineRelOp::Ge => dynasm!(ops ; setae al),
                    }
                    dynasm!(ops ; movzx eax, al
                        ; mov r10, QWORD bool_tag ; or rax, r10);
                    store_loc!(dest, rax);
                    dynasm!(ops ; jmp =>done ; =>false_store
                        ; mov rax, QWORD bool_tag);
                    store_loc!(dest, rax);
                    dynasm!(ops ; =>done);
                }
                InlineInstr::SmiEq { dest, l, r, negate } => {
                    load_smi_loc!(l, r9);
                    load_smi_loc!(r, r10);
                    dynasm!(ops ; cmp r9d, r10d);
                    if negate {
                        dynasm!(ops ; setne al);
                    } else {
                        dynasm!(ops ; sete al);
                    }
                    dynasm!(ops ; movzx eax, al ; mov r10, QWORD bool_tag ; or rax, r10);
                    store_loc!(dest, rax);
                }
                InlineInstr::StrictEq { dest, l, r, negate } => {
                    // Raw-bit equality decides same object / bool /
                    // null / undefined / interned string / SMI, except
                    // canonical NaN (equal bits, unequal value).
                    // Unequal bits may still be cross-representation
                    // numbers: try the numeric path, which misses on
                    // non-numbers (string/BigInt content equality
                    // then re-executes through the helper).
                    let raw_equal = ops.new_dynamic_label();
                    let numeric = ops.new_dynamic_label();
                    let store = ops.new_dynamic_label();
                    load_loc!(l, r9);
                    load_loc!(r, r10);
                    dynasm!(ops ; cmp r9, r10 ; je =>raw_equal ; jmp =>numeric
                        ; =>raw_equal
                        ; mov rax, r9 ; shr rax, BYTE 48
                        ; cmp eax, 0x8007 ; je >eq_false
                        ; mov eax, BYTE 1 ; jmp =>store
                        ; eq_false: ; xor eax, eax ; jmp =>store
                        ; =>numeric);
                    if known_double.contains(&l) {
                        load_known_double!(l, xmm0);
                    } else {
                        load_num_loc!(l, xmm0);
                    }
                    if known_double.contains(&r) {
                        load_known_double!(r, xmm1);
                    } else {
                        load_num_loc!(r, xmm1);
                    }
                    dynasm!(ops ; ucomisd xmm0, xmm1 ; jp >eq_false2
                        ; sete al ; movzx eax, al ; jmp =>store
                        ; eq_false2: ; xor eax, eax
                        ; =>store);
                    if negate {
                        dynasm!(ops ; xor eax, BYTE 1);
                    }
                    dynasm!(ops ; mov r10, QWORD bool_tag ; or rax, r10);
                    store_loc!(dest, rax);
                }
                InlineInstr::IncDec { loc, delta } => {
                    let dbl = ops.new_dynamic_label();
                    let done = ops.new_dynamic_label();
                    load_loc!(loc, r9);
                    dynasm!(ops ; mov rax, r9 ; shr rax, BYTE 48
                        ; cmp eax, smi_tag ; jne =>dbl
                        ; add r9d, delta ; jo =>dbl);
                    store_smi_result!(loc);
                    dynasm!(ops ; jmp =>done ; =>dbl);
                    load_num_loc!(loc, xmm0);
                    dynasm!(ops ; mov r10d, delta ; movsxd r10, r10d
                        ; cvtsi2sd xmm1, r10 ; addsd xmm0, xmm1);
                    store_canonical!(loc);
                    dynasm!(ops ; =>done);
                }
                InlineInstr::Neg { dest, src } => {
                    let dbl = ops.new_dynamic_label();
                    let done = ops.new_dynamic_label();
                    load_loc!(src, r9);
                    dynasm!(ops ; mov rax, r9 ; shr rax, BYTE 48
                        ; cmp eax, smi_tag ; jne =>dbl
                        ; test r9d, r9d ; jz =>dbl
                        ; neg r9d ; jo =>dbl);
                    store_smi_result!(dest);
                    dynasm!(ops ; jmp =>done ; =>dbl);
                    load_num_loc!(src, xmm0);
                    dynasm!(ops ; mov rax, QWORD i64::MIN
                        ; movq xmm1, rax ; xorpd xmm0, xmm1);
                    store_canonical!(dest);
                    dynasm!(ops ; =>done);
                }
                InlineInstr::BitNot { dest, src } => {
                    load_smi_loc!(src, r9);
                    dynasm!(ops ; not r9d);
                    store_smi_result!(dest);
                }
                InlineInstr::Jump { target } => {
                    dynasm!(ops ; jmp =>labels[target]);
                }
                InlineInstr::JumpCond { src, target, if_true } => {
                    // Only a fallthrough from the comparison proves a boolean.
                    // Another edge into the branch can carry any JS value.
                    if index > 0
                        && !jump_targets.contains(&index)
                        && matches!(
                            plan.instrs[index - 1],
                            InlineInstr::SmiEq { dest, .. }
                                | InlineInstr::StrictEq { dest, .. }
                                | InlineInstr::Rel { dest, .. } if dest == src
                        )
                    {
                        load_loc!(src, rax);
                        dynasm!(ops ; test eax, eax);
                        if if_true {
                            dynasm!(ops ; jnz =>labels[target]);
                        } else {
                            dynasm!(ops ; jz =>labels[target]);
                        }
                        continue;
                    }
                    // General truthiness for primitive values
                    // (logical-operator shape: (a-b) || (c-d));
                    // pointers miss to the helper (empty string
                    // is falsy, objects truthy, neither decided
                    // here).
                    let truthy = ops.new_dynamic_label();
                    let falsy = ops.new_dynamic_label();
                    let dbl = ops.new_dynamic_label();
                    let done = ops.new_dynamic_label();
                    load_loc!(src, rax);
                    dynasm!(ops
                        ; mov r9, rax ; shr r9, BYTE 48
                        ; cmp r9d, 0x8001 ; je >payload
                        ; cmp r9d, 0x8003 ; je >payload
                        ; cmp r9d, 0x8004 ; je =>falsy
                        ; cmp r9d, 0x8006 ; je =>falsy
                        ; cmp r9d, 0x8007 ; je =>falsy
                        ; test r9d, r9d ; jz =>miss
                        ; cmp r9d, 0x8002 ; jb =>dbl
                        ; cmp r9d, 0x8006 ; jbe =>miss
                        ; =>dbl
                        ; movq xmm0, rax
                        ; pcmpeqd xmm2, xmm2 ; xorpd xmm0, xmm2
                        ; xorpd xmm1, xmm1
                        ; ucomisd xmm0, xmm1 ; jp =>falsy ; je =>falsy
                        ; jmp =>truthy
                        ; payload:
                        ; test eax, eax ; jnz =>truthy
                        ; jmp =>falsy
                        ; =>truthy);
                    if if_true {
                        dynasm!(ops ; jmp =>labels[target] ; =>falsy ; =>done);
                    } else {
                        dynasm!(ops ; jmp =>done ; =>falsy
                            ; jmp =>labels[target] ; =>done);
                    }
                }
                InlineInstr::GetThis { dest, prop } => {
                    dynasm!(ops
                        ; mov rax, QWORD [rsp+receiver_slot]
                        ; mov rax, QWORD [rax+256]);
                    let disp_off = (ops.offset().0 - 4) as u32;
                    patch_sites.push((pc + ((prop as usize + 1) << 40), 0, disp_off, 0, 0, 0));
                    store_loc!(dest, rax);
                }
                InlineInstr::GetArgProp { dest, arg, prop } => {
                    // Shape/disp guard patched per distinct name;
                    // patch-site key encodes the property index
                    // above the call-site pc.
                    load_loc!(InlineLoc::Arg(arg), rax);
                    dynasm!(ops
                        ; mov r9, rax ; shr r9, BYTE 48
                        ; test r9d, r9d ; jnz =>miss
                        ; mov r9, QWORD [rax]
                        ; mov r10, QWORD 0);
                    let shape_off = (ops.offset().0 - 8) as u32;
                    // Disp hole: inline byte offset (>= 0), or
                    // external named-properties offset encoded
                    // as -8-byte_offset (patched by the bridge).
                    let external = ops.new_dynamic_label();
                    let done = ops.new_dynamic_label();
                    dynasm!(ops ; cmp r9, r10 ; jne =>miss
                        ; mov r10d, 256);
                    let disp_off = (ops.offset().0 - 4) as u32;
                    dynasm!(ops
                        ; test r10d, r10d ; js =>external
                        ; mov rax, QWORD [rax+r10]
                        ; jmp =>done
                        ; =>external
                        ; neg r10d ; sub r10d, 8
                        ; mov rax, QWORD [rax+8]
                        ; mov rax, QWORD [rax+r10]
                        ; =>done);
                    patch_sites.push((
                        pc + ((prop as usize + 1) << 32),
                        shape_off,
                        disp_off,
                        0,
                        0,
                        0,
                    ));
                    store_loc!(dest, rax);
                }
                InlineInstr::GetArgLength { dest, arg } => {
                    let len_off = crate::runtime::string_value::STRING_LEN_OFFSET as i32;
                    let string_kind = crate::runtime::HeapItemKind::StringValue as i8;
                    let array_kind = crate::runtime::HeapItemKind::ArrayObject as i8;
                    let dense_kind = crate::runtime::HeapItemKind::DenseArrayProperties as i8;
                    let array_path = ops.new_dynamic_label();
                    let done = ops.new_dynamic_label();
                    load_loc!(InlineLoc::Arg(arg), rax);
                    dynasm!(ops
                        ; mov r9, rax ; shr r9, BYTE 48
                        ; test r9d, r9d ; jnz =>miss
                        ; mov r9, QWORD [rax]
                        ; cmp BYTE [r9+16], string_kind ; jne =>array_path
                        ; mov eax, DWORD [rax+len_off]
                        ; jmp =>done
                        ; =>array_path
                        ; cmp BYTE [r9+16], array_kind ; jne =>miss
                        ; mov r10, QWORD [rax+16]
                        ; mov r9, QWORD [r10]
                        ; cmp BYTE [r9+16], dense_kind ; jne =>miss
                        ; mov eax, DWORD [r10+8]
                        ; =>done
                        ; mov r9d, eax
                        ; mov rax, QWORD tag ; or rax, r9);
                    store_loc!(dest, rax);
                }
                InlineInstr::StringMethod { dest, arg, op } => {
                    let Some(vm_off) = vm_off else {
                        dynasm!(ops ; jmp =>miss);
                        continue;
                    };
                    let helper = jit_bridge::jit_plan_string_method as *const () as i64;
                    let vm_slot = vm_off + spill + 64;
                    let state_slot = state_off.map(|off| off + spill + 64).unwrap_or(0);
                    // Receiver via R10: EDX still holds the
                    // segment budget until it is saved below.
                    load_loc!(InlineLoc::Arg(arg), r10);
                    dynasm!(ops
                        ; sub rsp, 64
                        ; mov QWORD [rsp+32], rcx
                        ; mov DWORD [rsp+40], edx
                        ; mov QWORD [rsp+48], r11
                        ; mov rdx, r10
                        ; mov rcx, QWORD [rsp+vm_slot]
                        ; mov r8d, op as i32);
                    if state_off.is_some() {
                        dynasm!(ops ; lea r9, [rsp+state_slot]);
                    } else {
                        dynasm!(ops ; xor r9d, r9d);
                    }
                    dynasm!(ops
                        ; mov rax, QWORD helper
                        ; call rax
                        ; mov rcx, QWORD [rsp+32]
                        ; mov edx, DWORD [rsp+40]
                        ; mov r11, QWORD [rsp+48]
                        ; add rsp, 64
                        ; test rax, rax ; jz =>miss
                        ; cmp rax, BYTE -1 ; je =>miss);
                    store_loc!(dest, rax);
                }
                InlineInstr::BuiltinCall { dest, op, receiver, arg0, arg1 } => {
                    let Some(vm_off) = vm_off else {
                        dynasm!(ops ; jmp =>miss);
                        continue;
                    };
                    let helper = jit_bridge::jit_plan_builtin_call as *const () as i64;
                    let vm_slot = vm_off + spill + 80;
                    let state_slot = state_off.map(|off| off + spill + 80).unwrap_or(0);
                    // Operands in R10/R9/RAX before the helper
                    // frame; EDX still holds the segment budget.
                    load_loc!(receiver, r10);
                    load_loc!(arg0, r9);
                    load_loc!(arg1, rax);
                    // Delayed-double operands escape to the
                    // helper (and possibly the heap): canonicalize.
                    macro_rules! canonicalize_reg {
                        ($reg:ident) => {{
                            let nan_store = ops.new_dynamic_label();
                            let double_store = ops.new_dynamic_label();
                            let smi_store = ops.new_dynamic_label();
                            let done = ops.new_dynamic_label();
                            let nan_bits =
                                Value::number(f64::NAN).as_raw_bits() as i64;
                            dynasm!(ops
                                ; movq xmm0, $reg
                                ; pcmpeqd xmm2, xmm2 ; xorpd xmm0, xmm2
                                ; ucomisd xmm0, xmm0 ; jp =>nan_store
                                ; cvttsd2si r8, xmm0
                                ; cmp r8, 2147483647 ; jg =>double_store
                                ; cmp r8, -2147483648 ; jl =>double_store
                                ; cvtsi2sd xmm1, r8 ; ucomisd xmm0, xmm1
                                ; jne =>double_store
                                ; test r8, r8 ; jnz =>smi_store
                                ; movq $reg, xmm0 ; test $reg, $reg
                                ; js =>double_store
                                ; =>smi_store ; mov r8d, r8d
                                ; mov $reg, QWORD tag ; or $reg, r8
                                ; jmp =>done
                                ; =>nan_store ; mov $reg, QWORD nan_bits
                                ; jmp =>done
                                ; =>double_store ; movq $reg, xmm0
                                ; not $reg
                                ; =>done);
                        }};
                    }
                    if known_double.contains(&receiver) {
                        canonicalize_reg!(r10);
                    }
                    if known_double.contains(&arg0) {
                        canonicalize_reg!(r9);
                    }
                    if known_double.contains(&arg1) {
                        canonicalize_reg!(rax);
                    }
                    dynasm!(ops
                        ; sub rsp, 80
                        ; mov QWORD [rsp+32], rax
                        ; mov QWORD [rsp+48], rcx
                        ; mov DWORD [rsp+56], edx
                        ; mov QWORD [rsp+64], r11
                        ; mov rcx, QWORD [rsp+vm_slot]
                        ; mov edx, op as i32
                        ; mov r8, r10);
                    if state_off.is_some() {
                        dynasm!(ops ; lea rax, [rsp+state_slot]
                            ; mov QWORD [rsp+40], rax);
                    } else {
                        dynasm!(ops ; mov QWORD [rsp+40], BYTE 0);
                    }
                    dynasm!(ops
                        ; mov rax, QWORD helper
                        ; call rax
                        ; mov rcx, QWORD [rsp+48]
                        ; mov edx, DWORD [rsp+56]
                        ; mov r11, QWORD [rsp+64]
                        ; add rsp, 80
                        ; test rax, rax ; jz =>miss
                        ; cmp rax, BYTE -1 ; je =>miss);
                    store_loc!(dest, rax);
                }
                InlineInstr::SetThis { src, prop, deferred } => {
                    load_loc!(src, rax);
                    if known_double.contains(&src) {
                        // Escape: canonicalize delayed double in rax.
                        let nan_store = ops.new_dynamic_label();
                        let double_store = ops.new_dynamic_label();
                        let smi_store = ops.new_dynamic_label();
                        let done = ops.new_dynamic_label();
                        let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
                        dynasm!(ops
                            ; movq xmm0, rax
                            ; pcmpeqd xmm2, xmm2 ; xorpd xmm0, xmm2
                            ; ucomisd xmm0, xmm0 ; jp =>nan_store
                            ; cvttsd2si r9, xmm0
                            ; cmp r9, 2147483647 ; jg =>double_store
                            ; cmp r9, -2147483648 ; jl =>double_store
                            ; cvtsi2sd xmm1, r9 ; ucomisd xmm0, xmm1
                            ; jne =>double_store
                            ; test r9, r9 ; jnz =>smi_store
                            ; movq rax, xmm0 ; test rax, rax ; js =>double_store
                            ; =>smi_store ; mov r9d, r9d
                            ; mov rax, QWORD tag ; or rax, r9 ; jmp =>done
                            ; =>nan_store ; mov rax, QWORD nan_bits ; jmp =>done
                            ; =>double_store ; movq rax, xmm0 ; not rax
                            ; =>done);
                    }
                    if deferred {
                        // Snapshot only; the heap store is
                        // emitted at Ret.
                        if !deferred_props.contains(&prop) {
                            deferred_props.push(prop);
                        }
                        let snapshot =
                            ((plan.num_spill - if recursive { 7 } else { 4 } + prop) * 8) as i32;
                        dynasm!(ops ; mov QWORD [rsp+snapshot], rax);
                    } else {
                        dynasm!(ops
                            ; mov r10, QWORD [rsp+receiver_slot]
                            ; mov QWORD [r10+256], rax);
                        let disp_off = (ops.offset().0 - 4) as u32;
                        patch_sites.push((pc + ((prop as usize + 1) << 40), 0, disp_off, 0, 0, 0));
                    }
                }
                InlineInstr::LoadScope { dest, index, depth } => {
                    let parent_off = crate::runtime::scope::SCOPE_PARENT_OFFSET as i32;
                    let slot_off =
                        crate::runtime::scope::SCOPE_SLOTS_DATA_OFFSET as i32 + (index * 8) as i32;
                    dynasm!(ops ; mov rax, r11);
                    for _ in 0..depth {
                        dynasm!(ops ; mov rax, QWORD [rax+parent_off]);
                    }
                    dynasm!(ops ; mov rax, QWORD [rax+slot_off]);
                    store_loc!(dest, rax);
                }
                InlineInstr::LoadPrivateName { dest, index, depth, bits } => {
                    let parent_off = crate::runtime::scope::SCOPE_PARENT_OFFSET as i32;
                    let slot_off =
                        crate::runtime::scope::SCOPE_SLOTS_DATA_OFFSET as i32 + (index * 8) as i32;
                    dynasm!(ops ; mov rax, r11);
                    for _ in 0..depth {
                        dynasm!(ops ; mov rax, QWORD [rax+parent_off]);
                    }
                    dynasm!(ops ; mov rax, QWORD [rax+slot_off]
                        ; mov r9, QWORD bits as i64);
                    mark_value(ops, patch_sites, bits);
                    dynasm!(ops ; cmp rax, r9 ; jne =>miss);
                    store_loc!(dest, rax);
                }
                InlineInstr::StoreScope { src, index, depth } => {
                    let parent_off = crate::runtime::scope::SCOPE_PARENT_OFFSET as i32;
                    let slot_off =
                        crate::runtime::scope::SCOPE_SLOTS_DATA_OFFSET as i32 + (index * 8) as i32;
                    load_loc!(src, rax);
                    if known_double.contains(&src) {
                        // Escape: canonicalize delayed double in rax.
                        let nan_store = ops.new_dynamic_label();
                        let double_store = ops.new_dynamic_label();
                        let smi_store = ops.new_dynamic_label();
                        let done = ops.new_dynamic_label();
                        let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
                        dynasm!(ops
                            ; movq xmm0, rax
                            ; pcmpeqd xmm2, xmm2 ; xorpd xmm0, xmm2
                            ; ucomisd xmm0, xmm0 ; jp =>nan_store
                            ; cvttsd2si r9, xmm0
                            ; cmp r9, 2147483647 ; jg =>double_store
                            ; cmp r9, -2147483648 ; jl =>double_store
                            ; cvtsi2sd xmm1, r9 ; ucomisd xmm0, xmm1
                            ; jne =>double_store
                            ; test r9, r9 ; jnz =>smi_store
                            ; movq rax, xmm0 ; test rax, rax ; js =>double_store
                            ; =>smi_store ; mov r9d, r9d
                            ; mov rax, QWORD tag ; or rax, r9 ; jmp =>done
                            ; =>nan_store ; mov rax, QWORD nan_bits ; jmp =>done
                            ; =>double_store ; movq rax, xmm0 ; not rax
                            ; =>done);
                    }
                    dynasm!(ops ; mov r9, rax ; mov rax, r11);
                    for _ in 0..depth {
                        dynasm!(ops ; mov rax, QWORD [rax+parent_off]);
                    }
                    dynasm!(ops ; mov QWORD [rax+slot_off], r9);
                }
                InlineInstr::CheckTdz { src } => {
                    load_loc!(src, rax);
                    dynasm!(ops ; shr rax, BYTE 48 ; cmp eax, empty_tag ; je =>miss);
                }
                InlineInstr::Ret { src } => {
                    // Write back deferred this-stores. The entry
                    // shape guard already passed and nothing in
                    // the plan can change the shape, so these
                    // stores cannot miss.
                    for &prop in &deferred_props.clone() {
                        let snapshot =
                            ((plan.num_spill - if recursive { 7 } else { 4 } + prop) * 8) as i32;
                        dynasm!(ops
                            ; mov r10, QWORD [rsp+receiver_slot]
                            ; mov rax, QWORD [rsp+snapshot]
                            ; mov QWORD [r10+256], rax);
                        let disp_off = (ops.offset().0 - 4) as u32;
                        patch_sites.push((pc + ((prop as usize + 1) << 40), 0, disp_off, 0, 0, 0));
                    }
                    load_loc!(src, rax);
                    if known_double.contains(&src) {
                        // Escape: canonicalize delayed double in rax.
                        let nan_store = ops.new_dynamic_label();
                        let double_store = ops.new_dynamic_label();
                        let smi_store = ops.new_dynamic_label();
                        let done = ops.new_dynamic_label();
                        let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
                        dynasm!(ops
                            ; movq xmm0, rax
                            ; pcmpeqd xmm2, xmm2 ; xorpd xmm0, xmm2
                            ; ucomisd xmm0, xmm0 ; jp =>nan_store
                            ; cvttsd2si r9, xmm0
                            ; cmp r9, 2147483647 ; jg =>double_store
                            ; cmp r9, -2147483648 ; jl =>double_store
                            ; cvtsi2sd xmm1, r9 ; ucomisd xmm0, xmm1
                            ; jne =>double_store
                            ; test r9, r9 ; jnz =>smi_store
                            ; movq rax, xmm0 ; test rax, rax ; js =>double_store
                            ; =>smi_store ; mov r9d, r9d
                            ; mov rax, QWORD tag ; or rax, r9 ; jmp =>done
                            ; =>nan_store ; mov rax, QWORD nan_bits ; jmp =>done
                            ; =>double_store ; movq rax, xmm0 ; not rax
                            ; =>done);
                    }

                    match dest_off {
                        InlineAddr::Frame(off) => {
                            dynasm!(ops ; mov QWORD [rcx+off], rax)
                        }
                        InlineAddr::Stack(off) => {
                            dynasm!(ops ; mov QWORD [rsp+off], rax)
                        }
                    }
                    if recursive {
                        dynasm!(ops
                            ; add rsp, spill
                            ; pop rax
                            ; add rsp, 8
                            ; test rax, rax
                            ; jz =>successor
                            ; jmp rax);
                    } else {
                        dynasm!(ops ; add rsp, spill ; jmp =>successor);
                    }
                }
                InlineInstr::LoadGlobal { dest, cache_index } => {
                    let helper = jit_bridge::jit_plan_load_global as *const () as i64;
                    let function = plan.function as i64;
                    dynasm!(ops
                        ; sub rsp, 64
                        ; mov QWORD [rsp+32], rcx
                        ; mov DWORD [rsp+40], edx
                        ; mov QWORD [rsp+48], r11);
                    if recursive {
                        dynasm!(ops ; mov rcx, QWORD [rsp+64+vm_slot]);
                    } else if let Some(vm_off) = vm_off {
                        let slot = vm_off + spill + 64;
                        dynasm!(ops ; mov rcx, QWORD [rsp+slot]);
                    } else {
                        dynasm!(ops ; add rsp, 64 ; jmp =>miss);
                        continue;
                    }
                    dynasm!(ops ; mov rdx, QWORD function);
                    mark_ref(ops, patch_sites, HEAP_REF);
                    dynasm!(ops
                        ; mov r8d, cache_index as i32
                        ; mov rax, QWORD helper
                        ; call rax
                        ; mov rcx, QWORD [rsp+32]
                        ; mov edx, DWORD [rsp+40]
                        ; mov r11, QWORD [rsp+48]
                        ; add rsp, 64
                        ; test rax, rax ; jz =>miss);
                    store_loc!(dest, rax);
                }
                InlineInstr::RecursiveCall { dest, callee, arg0, arg1, argc } => {
                    let charge = (plan.instrs.len().max(8)) as i32;
                    let call_start = ops.new_dynamic_label();
                    let refill = ops.new_dynamic_label();
                    let empty_bits = Value::empty().as_raw_bits() as i64;
                    let buf_size = (frame_hi - frame_lo + 40 + 15) / 16 * 16;
                    // Canonicalize delayed-double args before they
                    // escape into the inner frame (scratch rax/r8;
                    // callee is parked in the receiver spill slot,
                    // unused by pure recursive plans).
                    macro_rules! canonicalize_reg {
                        ($reg:ident) => {{
                            let nan_store = ops.new_dynamic_label();
                            let double_store = ops.new_dynamic_label();
                            let smi_store = ops.new_dynamic_label();
                            let done = ops.new_dynamic_label();
                            let nan_bits =
                                Value::number(f64::NAN).as_raw_bits() as i64;
                            dynasm!(ops
                                ; movq xmm0, $reg
                                ; pcmpeqd xmm2, xmm2 ; xorpd xmm0, xmm2
                                ; ucomisd xmm0, xmm0 ; jp =>nan_store
                                ; cvttsd2si r8, xmm0
                                ; cmp r8, 2147483647 ; jg =>double_store
                                ; cmp r8, -2147483648 ; jl =>double_store
                                ; cvtsi2sd xmm1, r8 ; ucomisd xmm0, xmm1
                                ; jne =>double_store
                                ; test r8, r8 ; jnz =>smi_store
                                ; movq $reg, xmm0 ; test $reg, $reg
                                ; js =>double_store
                                ; =>smi_store ; mov r8d, r8d
                                ; mov $reg, QWORD tag ; or $reg, r8
                                ; jmp =>done
                                ; =>nan_store ; mov $reg, QWORD nan_bits
                                ; jmp =>done
                                ; =>double_store ; movq $reg, xmm0
                                ; not $reg
                                ; =>done);
                        }};
                    }
                    dynasm!(ops ; =>call_start
                        ; cmp edx, charge + 16 ; jl =>refill
                        ; mov rax, QWORD [rsp+depth_slot]
                        ; cmp rax, 1024 ; jae =>miss);
                    load_loc!(callee, rax);
                    dynasm!(ops
                        ; mov r9, rax ; shr r9, BYTE 48
                        ; test r9d, r9d ; jnz =>miss
                        ; mov r9, QWORD [rax+32]
                        ; mov r10, QWORD function);
                    mark_ref(ops, patch_sites, HEAP_REF);
                    dynasm!(ops
                        ; cmp r9, r10 ; jne =>miss
                        ; mov QWORD [rsp+receiver_slot], rax);
                    load_loc!(arg0, r9);
                    if known_double.contains(&arg0) {
                        canonicalize_reg!(r9);
                    }
                    load_loc!(arg1, r10);
                    if known_double.contains(&arg1) {
                        canonicalize_reg!(r10);
                    }
                    let fn_buf = match function_off {
                        InlineAddr::Frame(off) => off - frame_lo,
                        InlineAddr::Stack(_) => 0,
                    };
                    let argv_buf = match argv_off {
                        InlineAddr::Frame(base) => base - frame_lo,
                        InlineAddr::Stack(_) => 0,
                    };
                    let dest_buf = match dest_off {
                        InlineAddr::Frame(off) => off - frame_lo,
                        InlineAddr::Stack(_) => 0,
                    };
                    dynasm!(ops
                        ; sub rsp, buf_size
                        ; mov rax, QWORD [rsp+buf_size+receiver_slot]
                        ; mov QWORD [rsp+fn_buf], rax
                        ; mov QWORD [rsp+argv_buf], r9
                        ; mov QWORD [rsp+argv_buf-8], r10
                        ; mov rax, QWORD [rsp+buf_size+vm_slot]
                        ; mov QWORD [rsp+frame_hi-frame_lo], rax
                        ; mov rax, QWORD [rsp+buf_size+result_slot]
                        ; mov QWORD [rsp+frame_hi-frame_lo+8], rax
                        ; mov rax, QWORD [rsp+buf_size+depth_slot]
                        ; inc rax
                        ; mov QWORD [rsp+frame_hi-frame_lo+16], rax
                        ; mov QWORD [rsp+frame_hi-frame_lo+24], rcx
                        ; mov QWORD [rsp+frame_hi-frame_lo+32], r11
                        ; lea rcx, [rsp-frame_lo]
                        ; sub edx, charge
                        ; sub rsp, 8
                        ; call =>entry_label
                        ; mov rcx, QWORD [rsp+frame_hi-frame_lo+24]
                        ; mov r11, QWORD [rsp+frame_hi-frame_lo+32]
                        ; mov rax, QWORD [rsp+dest_buf]
                        ; mov r9, QWORD empty_bits
                        ; cmp rax, r9
                        ; je >rec_miss
                        ; add rsp, buf_size);
                    store_loc!(dest, rax);
                    let after = ops.new_dynamic_label();
                    dynasm!(ops ; jmp =>after
                        ; rec_miss:
                        ; add rsp, buf_size
                        ; jmp =>miss
                        ; =>refill);
                    let refill_helper = jit_bridge::jit_recursive_refill as *const () as i64;
                    let helper_remaining = jit_bridge::helper_remaining_offset();
                    dynasm!(ops
                        ; sub rsp, 64
                        ; mov QWORD [rsp+32], rcx
                        ; mov DWORD [rsp+40], edx
                        ; mov QWORD [rsp+48], r11
                        ; mov eax, edx
                        ; test eax, eax ; jns >refill_rem
                        ; xor eax, eax
                        ; refill_rem:
                        ; mov rcx, QWORD [rsp+64+vm_slot]
                        ; mov edx, pc as i32
                        ; mov r8, QWORD [rsp+64+result_slot]
                        ; mov DWORD [r8+helper_remaining], eax
                        ; mov r9d, eax
                        ; mov rax, QWORD refill_helper
                        ; call rax
                        ; mov rcx, QWORD [rsp+32]
                        ; mov edx, DWORD [rsp+40]
                        ; mov r11, QWORD [rsp+48]
                        ; add rsp, 64
                        ; test eax, eax ; jle =>miss
                        ; mov edx, eax
                        ; jmp =>call_start
                        ; =>after);
                    let _ = argc;
                }
                InlineInstr::Bail => {
                    dynasm!(ops ; jmp =>miss);
                }
            }
        }
        dynasm!(ops ; =>miss ; add rsp, spill);
        if recursive {
            let empty_bits = Value::empty().as_raw_bits() as i64;
            let dest = match dest_off {
                InlineAddr::Frame(off) => off,
                InlineAddr::Stack(_) => 0,
            };
            dynasm!(ops
                ; pop rax
                ; add rsp, 8
                ; test rax, rax
                ; jz =>after_label
                ; mov r9, QWORD empty_bits
                ; mov QWORD [rcx+dest], r9
                ; jmp rax);
        }
        dynasm!(ops ; =>after_label);
    }

    /// Bytes an inline plan reserves below its entry RSP. Stack addresses
    /// passed to `emit_inline_plan` are relative to the RSP after that.
    fn plan_spill_size(plan: &InlinePlan) -> i32 {
        ((plan.num_spill * 8).div_ceil(16) * 16) as i32
    }

    /// Emit the plan of a call site. A miss falls through to the ordinary
    /// call emission.
    #[allow(clippy::too_many_arguments)]
    fn emit_call_site_plan(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        plan: &InlinePlan,
        pc: usize,
        dest: i32,
        function: i32,
        receiver: Option<i32>,
        argv: i32,
        successor: dynasmrt::DynamicLabel,
        patch_sites: &mut Vec<(usize, u32, u32, u32, u32, u32)>,
    ) {
        let after = ops.new_dynamic_label();
        // Reflective calls: check the callee, then expand the function that
        // sits in the receiver slot. The first argument is its receiver.
        let guard_bits = match plan.via {
            PlanVia::Direct => None,
            PlanVia::Call(bits) | PlanVia::Apply { apply: bits, .. } => Some(bits as i64),
            // Getter plans belong to property reads.
            PlanVia::Getter => return,
        };
        if let Some(bits) = guard_bits {
            dynasm!(ops ; mov r10, QWORD bits);
            mark_value(ops, patch_sites, bits as u64);
            dynasm!(ops ; cmp QWORD [rcx+function], r10 ; jne =>after);
        }
        let frame = InlineAddr::Frame;
        match (plan.via, receiver) {
            (PlanVia::Call(_), Some(target)) => emit_inline_plan(
                ops,
                plan,
                pc,
                frame(dest),
                frame(target),
                Some(frame(argv)),
                frame(argv - 8),
                successor,
                patch_sites,
                Some(32),
                None,
            ),
            (PlanVia::Apply { len, .. }, Some(target)) => {
                // Copy the elements to the stack, where the plan reads them
                // as arguments. Holes read the prototype chain, so they miss.
                let array_kind = crate::runtime::HeapItemKind::ArrayObject as i8;
                let dense_kind = crate::runtime::HeapItemKind::DenseArrayProperties as i8;
                let empty_bits = Value::empty().as_raw_bits() as i64;
                let size = (len as i32 * 8 + 15) / 16 * 16;
                let copied = ops.new_dynamic_label();
                let release = ops.new_dynamic_label();
                dynasm!(ops
                    ; mov rax, QWORD [rcx+argv-8]
                    ; mov r8, rax ; shr r8, BYTE 48 ; test r8d, r8d ; jnz =>after
                    ; mov r8, QWORD [rax]
                    ; cmp BYTE [r8+16], array_kind ; jne =>after
                    ; mov r10, QWORD [rax+16]
                    ; mov r8, QWORD [r10]
                    ; cmp BYTE [r8+16], dense_kind ; jne =>after
                    ; cmp DWORD [r10+8], len as i32 ; jne =>after
                    ; mov r9, QWORD empty_bits
                    ; sub rsp, size);
                for index in 0..len as i32 {
                    dynasm!(ops
                        ; mov rax, QWORD [r10+index*8+24]
                        ; cmp rax, r9 ; je =>release
                        ; mov QWORD [rsp+index*8], rax);
                }
                emit_inline_plan(
                    ops,
                    plan,
                    pc,
                    frame(dest),
                    frame(target),
                    Some(frame(argv)),
                    InlineAddr::Stack(plan_spill_size(plan)),
                    copied,
                    patch_sites,
                    Some(32 + size),
                    None,
                );
                dynasm!(ops
                    ; =>release ; add rsp, size ; jmp =>after
                    ; =>copied ; add rsp, size ; jmp =>successor);
            }
            _ => emit_inline_plan(
                ops,
                plan,
                pc,
                frame(dest),
                frame(function),
                receiver.map(frame),
                frame(argv),
                successor,
                patch_sites,
                Some(32),
                None,
            ),
        }
        dynasm!(ops ; =>after);
    }

    /// Emit a getter plan at a named property read. The cache entry gives the
    /// place of the accessor for the receiver shape, and the getter is read
    /// from it on every use. A miss falls through to the ordinary read.
    #[allow(clippy::too_many_arguments)]
    fn emit_getter_plan(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        plan: &InlinePlan,
        id: u64,
        pc: usize,
        dest: i32,
        object: i32,
        // Register of the private name at a private read.
        private_name: Option<i32>,
        successor: dynasmrt::DynamicLabel,
        patch_sites: &mut Vec<(usize, u32, u32, u32, u32, u32)>,
    ) {
        let entry_off = jit_bridge::ic_slot(id, pc) as i32 * 40;
        let table_off = jit_bridge::ic_table_offset();
        let key = (GETTER_IC_KEY | (id << 32) | pc as u64) as i64;
        let true_bits = Value::bool(true).as_raw_bits() as i64;
        let get_off = std::mem::offset_of!(crate::runtime::accessor::Accessor, get) as i32;
        let after = ops.new_dynamic_label();
        let release = ops.new_dynamic_label();
        dynasm!(ops
            ; mov rax, QWORD [rcx+object]
            ; mov r8, rax ; shr r8, BYTE 48 ; test r8d, r8d ; jnz =>after
            ; mov r8, QWORD [rax]
            ; mov r9, QWORD [rsp+32] ; mov r9, QWORD [r9+table_off]
            ; lea r9, [r9+entry_off]
            ; mov r10, QWORD key
            ; cmp QWORD [r9], r10 ; jne =>after
            ; cmp QWORD [r9+8], r8 ; jne =>after
            ; mov r10, QWORD [r9+24]);
        if let Some(name) = private_name {
            dynasm!(ops ; cmp QWORD [rcx+name], r10 ; jne =>after);
        } else {
            dynasm!(ops
                ; test r10, r10 ; jz >own
                ; mov r11, QWORD true_bits
                ; cmp QWORD [r10+8], r11 ; jne =>after
                ; mov rax, QWORD [r9+16]
                ; own:);
        }
        dynasm!(ops
            ; mov r10d, DWORD [r9+32]
            ; test r10d, 0x10000 ; jz >inline_slot
            ; mov rax, QWORD [rax+8]
            ; inline_slot:
            ; movzx r10d, r10w
            ; mov rax, QWORD [rax+r10]
            ; mov rax, QWORD [rax+get_off]
            ; test rax, rax ; jz =>after
            ; sub rsp, 16 ; mov QWORD [rsp], rax);
        emit_inline_plan(
            ops,
            plan,
            pc | GETTER_PATCH_KEY,
            InlineAddr::Frame(dest),
            InlineAddr::Stack(plan_spill_size(plan)),
            Some(InlineAddr::Frame(object)),
            InlineAddr::Frame(object),
            release,
            patch_sites,
            Some(32 + 16),
            None,
        );
        dynasm!(ops
            ; add rsp, 16 ; jmp =>after
            ; =>release ; add rsp, 16 ; jmp =>successor
            ; =>after);
    }

    /// Emit a private element access: a check of the receiver's shape and the
    /// private name against the site's cache entries, then the helper that
    /// fills them. Falls through if the interpreter has to run the bytecode.
    #[allow(clippy::too_many_arguments)]
    fn emit_private_op(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        op: PrivateOp,
        id: u64,
        pc: usize,
        object: i32,
        key: i32,
        value: i32,
        successor: dynasmrt::DynamicLabel,
        // Emits a call through the literal pool.
        call_helper: impl FnOnce(&mut VecAssembler<dynasmrt::x64::X64Relocation>, i64),
    ) {
        let base = jit_bridge::ic_slot(id, pc) & !(PRIVATE_WAYS - 1);
        let table_off = jit_bridge::ic_table_offset();
        let site_key = ((id << 32) | pc as u64) as i64;
        let registers = ((object as u32 as u64) | ((key as u32 as u64) << 32)) as i64;
        let site = ((id << 32) | ((op as u64) << 28) | pc as u64) as i64;
        let after = ops.new_dynamic_label();
        dynasm!(ops
            ; mov rax, QWORD [rcx+object]
            ; mov r8, rax ; shr r8, BYTE 48 ; test r8d, r8d ; jnz =>after
            ; mov r8, QWORD [rax]
            ; mov r11, QWORD [rcx+key]);
        if op == PrivateOp::In {
            // The left side of `in` is mostly a string.
            let symbol_kind = crate::runtime::HeapItemKind::SymbolValue as i8;
            dynasm!(ops
                ; mov r9, r11 ; shr r9, BYTE 48 ; test r9d, r9d ; jnz =>after
                ; mov r9, QWORD [r11]
                ; cmp BYTE [r9+16], symbol_kind ; jne =>after);
        }
        dynasm!(ops
            ; mov r9, QWORD [rsp+32] ; mov r9, QWORD [r9+table_off]
            ; mov r10, QWORD site_key);
        for way in 0..PRIVATE_WAYS {
            let entry = ((base + way) * 40) as i32;
            let next = ops.new_dynamic_label();
            let external = ops.new_dynamic_label();
            dynasm!(ops
                ; cmp QWORD [r9+entry], r10 ; jne =>next
                ; cmp QWORD [r9+entry+8], r8 ; jne =>next
                ; cmp QWORD [r9+entry+16], r11 ; jne =>next
                ; mov r9d, DWORD [r9+entry+32]);
            if op == PrivateOp::In {
                let false_bits = Value::bool(false).as_raw_bits() as i64;
                dynasm!(ops
                    ; mov rax, QWORD false_bits ; or rax, r9
                    ; mov QWORD [rcx+value], rax
                    ; jmp =>successor
                    ; =>next);
                continue;
            }
            dynasm!(ops ; test r9d, 0x10000 ; jnz =>external);
            for is_external in [false, true] {
                if is_external {
                    dynasm!(ops ; =>external
                        ; movzx r9d, r9w ; mov rax, QWORD [rax+8]);
                }
                if op == PrivateOp::Set {
                    dynasm!(ops ; mov r8, QWORD [rcx+value] ; mov QWORD [rax+r9], r8);
                } else {
                    dynasm!(ops ; mov rax, QWORD [rax+r9] ; mov QWORD [rcx+value], rax);
                }
                dynasm!(ops ; jmp =>successor);
            }
            dynasm!(ops ; =>next);
        }
        dynasm!(ops
            ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
            ; mov rcx, QWORD [rsp+32]
            ; mov rdx, QWORD registers
            ; mov r8d, value
            ; mov r9, QWORD site);
        call_helper(ops, jit_bridge::object_op::jit_private_op as *const () as i64);
        dynasm!(ops
            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
            ; test eax, eax ; jnz =>successor
            ; =>after);
    }

    /// Emit the callback fusion loop driver at a call site.
    /// Guard/prepare miss falls through to the ordinary call
    /// emission; budget exhaustion goes to the refill safepoint
    /// helper, which polls execution control and grants a fresh
    /// slice so the native loop continues (falling back to resume
    /// when a GC-stress collection invalidates the epoch, and
    /// exiting terminated when the poll stops execution);
    /// other mid-loop miss (hole, sparse/shrunk source,
    /// callback plan miss) goes to the resume helper,
    /// which continues the method in Rust from the materialized
    /// state (result/accumulator, length, index, result_index in
    /// driver stack slots above the Win64 shadow space). The
    /// result array is unreachable from the callback, and
    /// scope-store / this-prop callbacks are excluded at
    /// recording time, so state slots cannot be aliased and the
    /// callback body is side-effect free: a plan miss means the
    /// callback has not observably run for this element.
    #[allow(clippy::too_many_arguments)]
    fn emit_fusion(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        fusion: &FusionPlan,
        pc: usize,
        dest_off: i32,
        function_off: i32,
        receiver_off: i32,
        argv_off: i32,
        argc: usize,
        successor: dynasmrt::DynamicLabel,
        after_pc: i32,
        patch_sites: &mut Vec<(usize, u32, u32, u32, u32, u32)>,
    ) {
        let method = fusion.method;
        if method.is_stub_driver() {
            // Sort: identity guard, then the Rust merge driver
            // helper runs the whole sort, invoking the compiled
            // comparator stub per comparison (miss -> call_object
            // for that comparison). Helper returns 0 on miss
            // (nothing observably done; fall through to the
            // ordinary call), JIT_RESUME_NATIVE on success (dest
            // written), or an effect-exit status.
            let miss = ops.new_dynamic_label();
            let method_function = fusion.method_function as i64;
            let expected = fusion.callback.function as i64;
            let helper = if method == FusionMethod::Sort {
                jit_bridge::jit_fusion_sort as *const () as i64
            } else {
                jit_bridge::jit_fusion_map_set_for_each as *const () as i64
            };
            dynasm!(ops
                ; mov rax, QWORD [rcx+function_off]
                ; mov r9, rax ; shr r9, BYTE 48 ; test r9d, r9d ; jnz =>miss
                ; mov r9, QWORD [rax+32]
                ; mov r10, QWORD method_function
                ; cmp r9, r10 ; jne =>miss
                ; sub rsp, 128
                ; mov QWORD [rsp+104], rcx
                ; mov DWORD [rsp+112], edx
                ; mov rax, QWORD expected
                ; mov QWORD [rsp+56], rax
                ; mov rcx, QWORD [rsp+160]
                ; mov edx, pc as i32
                ; mov r8, QWORD [rsp+184]
                ; lea r9, [rsp+32]
                ; mov eax, DWORD [rsp+112]
                ; test eax, eax ; jns >sort_budget
                ; xor eax, eax
                ; sort_budget:
                ; mov r10, QWORD [rsp+184]
                ; mov DWORD [r10+jit_bridge::helper_remaining_offset()], eax
                ; mov rax, QWORD helper
                ; call rax
                ; mov rcx, QWORD [rsp+104]
                ; mov QWORD [rsp+168], rcx
                ; mov edx, DWORD [rsp+112]
                ; test edx, edx ; jns >sort_edx
                ; xor edx, edx
                ; sort_edx:
                ; test eax, eax ; jz >sort_miss
                ; add rsp, 128);
            emit_effect_exit(ops, Some(successor), Some(pc as u32), after_pc, None, None);
            dynasm!(ops
                ; sort_miss:
                ; add rsp, 128
                ; =>miss);
            return;
        }
        // Driver stack layout (128 bytes; 0..32 is helper shadow):
        // 32 result/accumulator, 40 length snapshot, 48 index,
        // 56 expected callback fn (prepare) then arg0, 64 arg1,
        // 72 arg2, 80 arg3 (reduce), 88 thisArg, 96 flags
        // (prepare) then plan dest, 104 saved frame,
        // 112 saved budget, 120 result_index (filter).
        let plan = &fusion.callback;
        let spill = ((plan.num_spill * 8).div_ceil(16) * 16) as i32;
        let miss = ops.new_dynamic_label();
        let loop_head = ops.new_dynamic_label();
        let handle = ops.new_dynamic_label();
        let truthy = ops.new_dynamic_label();
        let falsy = ops.new_dynamic_label();
        let next = ops.new_dynamic_label();
        let done = ops.new_dynamic_label();
        let finish = ops.new_dynamic_label();
        let resume = ops.new_dynamic_label();
        let refill = ops.new_dynamic_label();
        let array_kind = crate::runtime::HeapItemKind::ArrayObject as i8;
        let dense_kind = crate::runtime::HeapItemKind::DenseArrayProperties as i8;
        let empty_tag = (Value::empty().as_raw_bits() >> 48) as i32;
        let undefined_bits = Value::undefined().as_raw_bits() as i64;
        let true_bits = Value::bool(true).as_raw_bits() as i64;
        let false_bits = Value::bool(false).as_raw_bits() as i64;
        let tag = Value::raw_smi(0).as_raw_bits() as i64;
        let charge = (plan.instrs.len() as i32).max(4);
        // Method identity guard (builtin closure function ptr).
        let method_function = fusion.method_function as i64;
        dynasm!(ops
            ; mov rax, QWORD [rcx+function_off]
            ; mov r9, rax ; shr r9, BYTE 48 ; test r9d, r9d ; jnz =>miss
            ; mov r9, QWORD [rax+32]
            ; mov r10, QWORD method_function
            ; cmp r9, r10 ; jne =>miss
            ; sub rsp, 128
            ; mov QWORD [rsp+104], rcx
            ; mov DWORD [rsp+112], edx
            ; mov QWORD [rsp+48], BYTE 0
            ; mov QWORD [rsp+120], BYTE 0
            // arg3 slot is only written for reduce; initialize
            // it so plan helpers can root every argv slot as a
            // Value (uninitialized stack bits are not a Value).
            ; mov rax, QWORD undefined_bits
            ; mov QWORD [rsp+80], rax);
        let expected = plan.function as i64;
        let flags = (u64::from(plan.uses_this)
            | (u64::from(plan.is_strict) << 1)
            | (u64::from(plan.string_methods) << 2)) as i64;
        dynasm!(ops
            ; mov rax, QWORD expected ; mov QWORD [rsp+56], rax
            ; mov rax, QWORD flags ; mov QWORD [rsp+96], rax);
        // thisArg slot: argv[1] for thisArg methods, else undefined
        // (reduce's argv[1] is the initial accumulator, handled in
        // prepare; its callback this is always undefined).
        if argc >= 2 && !method.is_reduce() {
            let this_off = argv_off - 8;
            dynasm!(ops ; mov rax, QWORD [rcx+this_off]
                ; mov QWORD [rsp+88], rax);
        } else {
            dynasm!(ops ; mov rax, QWORD undefined_bits
                ; mov QWORD [rsp+88], rax);
        }
        // prepare(vm, pc, result, state) -> eax 1 ok / 0 miss.
        // Original segment slots are at rsp+128: VM +160,
        // result ptr +184. helper_remaining = remaining budget.
        let prepare = match method {
            FusionMethod::Map => jit_bridge::jit_fusion_prepare_map as *const () as i64,
            FusionMethod::Filter => jit_bridge::jit_fusion_prepare_filter as *const () as i64,
            FusionMethod::ForEach => jit_bridge::jit_fusion_prepare_for_each as *const () as i64,
            FusionMethod::Reduce => jit_bridge::jit_fusion_prepare_reduce as *const () as i64,
            FusionMethod::ReduceRight => {
                jit_bridge::jit_fusion_prepare_reduce_right as *const () as i64
            }
            FusionMethod::Some => jit_bridge::jit_fusion_prepare_some as *const () as i64,
            FusionMethod::Every => jit_bridge::jit_fusion_prepare_every as *const () as i64,
            FusionMethod::Find => jit_bridge::jit_fusion_prepare_find as *const () as i64,
            FusionMethod::FindIndex => {
                jit_bridge::jit_fusion_prepare_find_index as *const () as i64
            }
            FusionMethod::Sort => jit_bridge::jit_fusion_sort as *const () as i64,
            FusionMethod::MapForEach | FusionMethod::SetForEach => {
                jit_bridge::jit_fusion_map_set_for_each as *const () as i64
            }
        };
        dynasm!(ops
            ; mov rcx, QWORD [rsp+160]
            ; mov edx, pc as i32
            ; mov r8, QWORD [rsp+184]
            ; lea r9, [rsp+32]
            ; mov eax, DWORD [rsp+112]
            ; test eax, eax ; jns >prep_budget
            ; xor eax, eax
            ; prep_budget:
            ; mov r10, QWORD [rsp+184]
            ; mov DWORD [r10+jit_bridge::helper_remaining_offset()], eax
            ; mov rax, QWORD prepare
            ; call rax
            ; mov rcx, QWORD [rsp+104]
            ; mov edx, DWORD [rsp+112]
            ; test eax, eax ; jz >miss_restore
            ; jmp =>loop_head
            ; miss_restore:
            ; add rsp, 128
            ; jmp =>miss);
        // Loop head: bounds, budget, source validation, element.
        dynasm!(ops ; =>loop_head ; mov rax, QWORD [rsp+48]);
        if method.is_reverse() {
            dynasm!(ops ; test rax, rax ; js =>done);
        } else {
            dynasm!(ops ; cmp rax, QWORD [rsp+40] ; jae =>done);
        }
        // Refill before the callback plan's own budget guard
        // (edx >= 16) can miss to resume: keep charge + 16 in hand.
        dynasm!(ops
            ; cmp edx, charge + 16 ; jl =>refill
            ; sub edx, charge
            ; cmp rax, 2147483647 ; ja =>resume
            ; mov r9, QWORD [rcx+receiver_off]
            ; mov r10, r9 ; shr r10, BYTE 48 ; test r10d, r10d
            ; jnz =>resume
            ; mov r10, QWORD [r9]
            ; cmp BYTE [r10+16], array_kind ; jne =>resume
            ; mov r10, QWORD [r9+16]
            ; mov r8, QWORD [r10]
            ; cmp BYTE [r8+16], dense_kind ; jne =>resume
            ; cmp eax, DWORD [r10+8] ; jae =>resume
            ; mov r8, QWORD [r10+rax*8+24]
            ; mov r9, r8 ; shr r9, BYTE 48
            ; cmp r9d, empty_tag);
        if method.visits_holes() {
            // find/findIndex get holes as undefined.
            dynasm!(ops ; jne >have_value
                ; mov r8, QWORD undefined_bits
                ; have_value:);
        } else {
            dynasm!(ops ; je =>resume);
        }
        // Callback arguments. Value in R8; index SMI; src last.
        if method.is_reduce() {
            dynasm!(ops
                ; mov rax, QWORD [rsp+32] ; mov QWORD [rsp+56], rax
                ; mov QWORD [rsp+64], r8
                ; mov rax, QWORD [rsp+48]
                ; mov r9, QWORD tag ; or rax, r9
                ; mov QWORD [rsp+72], rax
                ; mov rax, QWORD [rcx+receiver_off]
                ; mov QWORD [rsp+80], rax);
        } else {
            dynasm!(ops
                ; mov QWORD [rsp+56], r8
                ; mov rax, QWORD [rsp+48]
                ; mov r9, QWORD tag ; or rax, r9
                ; mov QWORD [rsp+64], rax
                ; mov rax, QWORD [rcx+receiver_off]
                ; mov QWORD [rsp+72], rax);
        }
        // Callback body; success -> handle, miss falls through to
        // resume (callback not yet observably run).
        emit_inline_plan(
            ops,
            plan,
            pc,
            InlineAddr::Stack(96 + spill),
            InlineAddr::Frame(argv_off),
            Some(InlineAddr::Stack(88 + spill)),
            InlineAddr::Stack(56 + spill),
            handle,
            patch_sites,
            Some(160),
            Some(32),
        );
        dynasm!(ops ; jmp =>resume ; =>handle);
        if method.truthiness_result() {
            // Fast bool path; other values via jit_truthiness
            // (shadow space is free, frame/budget saved/restored).
            let truthiness = jit_truthiness as *const () as i64;
            dynasm!(ops
                ; mov rax, QWORD [rsp+96]
                ; mov r9, QWORD true_bits ; cmp rax, r9 ; je =>truthy
                ; mov r9, QWORD false_bits ; cmp rax, r9 ; je =>falsy
                ; mov QWORD [rsp+104], rcx
                ; mov DWORD [rsp+112], edx
                ; mov rcx, rax
                ; mov rax, QWORD truthiness
                ; call rax
                ; mov rcx, QWORD [rsp+104]
                ; mov edx, DWORD [rsp+112]
                ; test eax, eax ; jnz =>truthy
                ; jmp =>falsy);
        }
        match method {
            FusionMethod::Map => {
                dynasm!(ops
                    ; mov rax, QWORD [rsp+32]
                    ; mov r10, QWORD [rax+16]
                    ; mov r9, QWORD [rsp+48]
                    ; mov rax, QWORD [rsp+96]
                    ; mov QWORD [r10+r9*8+24], rax
                    ; jmp =>next);
            }
            FusionMethod::Filter => {
                dynasm!(ops
                    ; =>truthy
                    ; mov rax, QWORD [rsp+32]
                    ; mov r10, QWORD [rax+16]
                    ; mov r9, QWORD [rsp+120]
                    ; mov rax, QWORD [rsp+56]
                    ; mov QWORD [r10+r9*8+24], rax
                    ; inc DWORD [r10+8]
                    ; inc QWORD [rsp+120]
                    ; =>falsy
                    ; jmp =>next);
            }
            FusionMethod::ForEach
            | FusionMethod::Sort
            | FusionMethod::MapForEach
            | FusionMethod::SetForEach => {
                dynasm!(ops ; jmp =>next);
            }
            FusionMethod::Reduce | FusionMethod::ReduceRight => {
                dynasm!(ops
                    ; mov rax, QWORD [rsp+96]
                    ; mov QWORD [rsp+32], rax
                    ; jmp =>next);
            }
            FusionMethod::Some => {
                dynasm!(ops
                    ; =>truthy
                    ; mov rax, QWORD true_bits ; jmp =>finish
                    ; =>falsy
                    ; jmp =>next);
            }
            FusionMethod::Every => {
                dynasm!(ops
                    ; =>falsy
                    ; mov rax, QWORD false_bits ; jmp =>finish
                    ; =>truthy
                    ; jmp =>next);
            }
            FusionMethod::Find => {
                dynasm!(ops
                    ; =>truthy
                    ; mov rax, QWORD [rsp+56] ; jmp =>finish
                    ; =>falsy
                    ; jmp =>next);
            }
            FusionMethod::FindIndex => {
                dynasm!(ops
                    ; =>truthy
                    ; mov rax, QWORD [rsp+48]
                    ; mov r9, QWORD tag ; or rax, r9 ; jmp =>finish
                    ; =>falsy
                    ; jmp =>next);
            }
        }
        dynasm!(ops ; =>next);
        if method.is_reverse() {
            dynasm!(ops ; dec QWORD [rsp+48] ; jmp =>loop_head);
        } else {
            dynasm!(ops ; inc QWORD [rsp+48] ; jmp =>loop_head);
        }
        // Exhaustion result in RAX, then finish.
        dynasm!(ops ; =>done);
        match method {
            FusionMethod::Map
            | FusionMethod::Filter
            | FusionMethod::Reduce
            | FusionMethod::ReduceRight => {
                dynasm!(ops ; mov rax, QWORD [rsp+32]);
            }
            FusionMethod::ForEach
            | FusionMethod::Find
            | FusionMethod::Sort
            | FusionMethod::MapForEach
            | FusionMethod::SetForEach => {
                dynasm!(ops ; mov rax, QWORD undefined_bits);
            }
            FusionMethod::Some => {
                dynasm!(ops ; mov rax, QWORD false_bits);
            }
            FusionMethod::Every => {
                dynasm!(ops ; mov rax, QWORD true_bits);
            }
            FusionMethod::FindIndex => {
                dynasm!(ops
                    ; mov rax, QWORD tag
                    ; mov r9d, -1 ; or rax, r9);
            }
        }
        dynasm!(ops
            ; =>finish
            ; mov QWORD [rcx+dest_off], rax
            ; add rsp, 128
            ; jmp =>successor
            ; =>resume
            ; mov QWORD [rsp+168], rcx
            ; mov QWORD [rsp+104], rcx
            ; mov DWORD [rsp+112], edx);
        let resume_helper = match method {
            FusionMethod::Map => jit_bridge::jit_fusion_resume_map as *const () as i64,
            FusionMethod::Filter => jit_bridge::jit_fusion_resume_filter as *const () as i64,
            FusionMethod::ForEach => jit_bridge::jit_fusion_resume_for_each as *const () as i64,
            FusionMethod::Reduce => jit_bridge::jit_fusion_resume_reduce as *const () as i64,
            FusionMethod::ReduceRight => {
                jit_bridge::jit_fusion_resume_reduce_right as *const () as i64
            }
            FusionMethod::Some => jit_bridge::jit_fusion_resume_some as *const () as i64,
            FusionMethod::Every => jit_bridge::jit_fusion_resume_every as *const () as i64,
            FusionMethod::Find => jit_bridge::jit_fusion_resume_find as *const () as i64,
            FusionMethod::FindIndex => jit_bridge::jit_fusion_resume_find_index as *const () as i64,
            FusionMethod::Sort => jit_bridge::jit_fusion_sort as *const () as i64,
            FusionMethod::MapForEach | FusionMethod::SetForEach => {
                jit_bridge::jit_fusion_map_set_for_each as *const () as i64
            }
        };
        dynasm!(ops
            ; mov rcx, QWORD [rsp+160]
            ; mov edx, pc as i32
            ; mov r8, QWORD [rsp+184]
            ; lea r9, [rsp+32]
            ; mov eax, DWORD [rsp+112]
            ; test eax, eax ; jns >resume_budget
            ; xor eax, eax
            ; resume_budget:
            ; mov r10, QWORD [rsp+184]
            ; mov DWORD [r10+jit_bridge::helper_remaining_offset()], eax
            ; mov rax, QWORD resume_helper
            ; call rax
            ; mov edx, DWORD [rsp+112]
            ; test edx, edx ; jns >resume_edx
            ; xor edx, edx
            ; resume_edx:
            ; add rsp, 128);
        emit_effect_exit(ops, Some(successor), Some(pc as u32), after_pc, None, None);
        // Budget refill safepoint: EDX fell below charge + 16 at
        // the loop head, so EDX itself is the remaining budget
        // before this iteration's charge. The helper accounts the
        // work so far, polls execution control, and returns the
        // new remaining budget
        // in EAX (> 0: continue at loop_head, which re-charges;
        // 0: fall back to resume with the pre-charge remainder;
        // < 0: terminated, exit with kind -EAX at after_pc).
        let refill_helper = jit_bridge::jit_fusion_refill as *const () as i64;
        dynasm!(ops
            ; =>refill
            ; mov QWORD [rsp+104], rcx
            ; mov eax, edx
            ; test eax, eax ; jns >refill_rem
            ; xor eax, eax
            ; refill_rem:
            ; mov DWORD [rsp+112], eax
            ; mov rcx, QWORD [rsp+160]
            ; mov edx, pc as i32
            ; mov r8, QWORD [rsp+184]
            ; lea r9, [rsp+32]
            ; mov r10, QWORD [rsp+184]
            ; mov DWORD [r10+jit_bridge::helper_remaining_offset()], eax
            ; mov rax, QWORD refill_helper
            ; call rax
            ; test eax, eax ; jg >refill_ok ; jl >refill_exit
            ; mov rcx, QWORD [rsp+104]
            ; mov edx, DWORD [rsp+112]
            ; jmp =>resume
            ; refill_ok:
            ; mov rcx, QWORD [rsp+104]
            ; mov edx, eax
            ; jmp =>loop_head
            ; refill_exit:
            ; neg eax
            ; mov edx, DWORD [rsp+112]
            ; add rsp, 128);
        emit_effect_exit(ops, None, None, after_pc, None, None);
        dynasm!(ops ; =>miss);
    }

    /// Entry points of code that all bodies share. One copy stays in the
    /// instruction cache, whichever function runs. It runs in the frame of the body
    /// that calls it.
    struct SharedCode {
        chain_call: i64,
        chain_return: i64,
        get_named: i64,
        /// Call the effectful helper in RAX for the instruction whose PCs are in R8,
        /// see `emit_shared_effect_exit`. The zero flag tells whether to resume.
        effect: i64,
        effect_resume: i64,
        /// Builtin calls by argument count, see `emit_builtin_call`.
        builtin_calls: [i64; 3],
        set_named: i64,
        define_named: i64,
        loose_compare: i64,
        strict_compare: i64,
        truthiness: i64,
        string_add: i64,
        string_add_chain: i64,
        /// Arithmetic and comparisons, from `SHARED_NUMERIC_OPS`.
        numeric: [i64; 7],
    }

    /// Operation codes of `jit_number_binary` from addition to comparisons.
    const SHARED_NUMERIC_OPS: std::ops::Range<usize> = 3..10;

    fn shared_code() -> Option<&'static SharedCode> {
        static SHARED: std::sync::OnceLock<Option<SharedCode>> = std::sync::OnceLock::new();
        SHARED.get_or_init(compile_shared_code).as_ref()
    }

    fn compile_shared_code() -> Option<SharedCode> {
        type Assembler = VecAssembler<dynasmrt::x64::X64Relocation>;
        let mut ops = Assembler::with_capacity(1 << 16);
        let mut offsets = vec![];
        let mut add = |emit: &dyn Fn(&mut Assembler)| {
            dynasm!(ops ; .align 16);
            offsets.push(ops.offset().0);
            emit(&mut ops);
        };
        add(&chain::emit_stub);
        add(&chain::emit_shared_return);
        add(&emit_get_named);
        for can_resume in [false, true] {
            add(&|ops| emit_effect_call(ops, can_resume));
        }
        for argc in 0..3 {
            add(&|ops| emit_builtin_call(ops, argc));
        }
        for is_set in [true, false] {
            add(&|ops| emit_set_named(ops, is_set));
        }
        for helper in [
            jit_bridge::jit_loose_compare::<false> as *const () as i64,
            jit_bridge::jit_strict_compare as *const () as i64,
        ] {
            add(&|ops| emit_compare_call(ops, helper));
        }
        add(&emit_truthiness_call);
        for helper in [
            jit_bridge::jit_string_add as *const () as i64,
            jit_bridge::jit_string_add_chain as *const () as i64,
        ] {
            add(&|ops| emit_string_add_call(ops, helper));
        }
        for op in SHARED_NUMERIC_OPS {
            add(&|ops| emit_numeric_call(ops, op as i32));
        }
        let code = publish_with_frame(ops.finalize().ok()?, Some(72), 0, 0)?;
        let mut addresses = offsets
            .iter()
            .map(|&offset| Some(code.target_at_offset(offset)?.addr() as i64));
        let mut next = || addresses.next().flatten();
        // In the order above.
        let shared = SharedCode {
            chain_call: next()?,
            chain_return: next()?,
            get_named: next()?,
            effect: next()?,
            effect_resume: next()?,
            builtin_calls: [next()?, next()?, next()?],
            set_named: next()?,
            define_named: next()?,
            loose_compare: next()?,
            strict_compare: next()?,
            truthiness: next()?,
            string_add: next()?,
            string_add_chain: next()?,
            numeric: [
                next()?,
                next()?,
                next()?,
                next()?,
                next()?,
                next()?,
                next()?,
            ],
        };
        // It lives as long as the process.
        std::mem::forget(code);
        Some(shared)
    }

    /// Call a helper from shared code in the plain frame it expects, and return its
    /// status. `arguments` sets up registers other than R11, RCX still being the frame
    /// pointer unless it is an argument.
    fn emit_shared_helper_call(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        helper: i64,
        arguments: impl FnOnce(&mut VecAssembler<dynasmrt::x64::X64Relocation>),
    ) {
        dynasm!(ops
            ; pop r11
            ; mov QWORD [rsp+64], r11
            ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx);
        arguments(ops);
        dynasm!(ops
            ; mov rax, QWORD helper
            ; call rax
            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
            ; push QWORD [rsp+64]
            ; ret);
    }

    /// Compare the values at the frame offsets in the halves of R8, negate the result
    /// if R9 is 1, and store it at the offset in R10. Returns 0 for a miss.
    fn emit_compare_call(ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>, helper: i64) {
        let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
        let true_bits = Value::bool(true).as_raw_bits() as i64;
        // Identical bits are equal, except NaN.
        dynasm!(ops
            ; movsxd rax, r8d
            ; mov rax, QWORD [rcx+rax]
            ; mov r11, r8 ; sar r11, BYTE 32
            ; cmp rax, QWORD [rcx+r11] ; jne >helper
            ; mov r11, QWORD nan_bits
            ; cmp rax, r11 ; je >helper
            ; mov rax, QWORD true_bits
            ; xor rax, r9
            ; movsxd r10, r10d
            ; mov QWORD [rcx+r10], rax
            ; mov eax, 1
            ; ret
            ; helper:);
        emit_shared_helper_call(ops, helper, |ops| {
            dynasm!(ops ; mov edx, r10d ; mov rcx, QWORD [rsp+32]);
        });
    }

    /// Returns in EAX whether the value in RAX is truthy.
    fn emit_truthiness_call(ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>) {
        let shape_kind = crate::runtime::HeapItemKind::Shape as i8;
        dynasm!(ops
            ; mov r8, rax ; shr r8, BYTE 48 ; jz >pointer
            // An integer is its own truth.
            ; cmp r8d, 0x8001 ; je >done
            ; and r8d, 0xfffd ; cmp r8d, 0x8004 ; jne >helper
            ; xor eax, eax
            ; done:
            ; ret
            ; pointer:
            // Objects come before shapes.
            ; mov r8, QWORD [rax]
            ; cmp BYTE [r8+16], shape_kind ; jae >helper
            ; mov eax, 1
            ; ret
            ; helper:);
        emit_shared_helper_call(ops, jit_truthiness as *const () as i64, |ops| {
            dynasm!(ops ; mov rcx, rax);
        });
    }

    /// Concatenate if one of the operands at the frame offsets in R8 and R9 is a string
    /// and the other a string or a primitive that is not a pointer. R10 is the offset
    /// of the destination. Returns 0 for a miss, 1 when done, 2 when done after a
    /// collection. The helper checks the operands again before any side effect.
    fn emit_string_add_call(ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>, helper: i64) {
        let string_kind = crate::runtime::HeapItemKind::StringValue as i8;
        dynasm!(ops
            ; movsxd rax, r8d
            ; mov rax, QWORD [rcx+rax]
            ; mov r11, rax ; shr r11, BYTE 48 ; jnz >right
            ; mov r11, QWORD [rax]
            ; cmp BYTE [r11+16], string_kind ; je >concatenate
            ; jmp >miss
            ; right:
            ; movsxd rax, r9d
            ; mov rax, QWORD [rcx+rax]
            ; mov r11, rax ; shr r11, BYTE 48 ; jnz >miss
            ; mov r11, QWORD [rax]
            ; cmp BYTE [r11+16], string_kind ; je >concatenate
            ; miss:
            ; xor eax, eax
            ; ret
            ; concatenate:);
        emit_shared_helper_call(ops, helper, |ops| {
            dynasm!(ops ; mov edx, r10d ; mov rcx, QWORD [rsp+32]);
        });
    }

    /// Compute with the numbers in R8 and R9, and return the value in R8. EAX is 0 if
    /// one is not a number.
    fn emit_numeric_call(ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>, op: i32) {
        let done = ops.new_dynamic_label();
        let miss = ops.new_dynamic_label();
        // The home area of the frame serves as registers.
        dynasm!(ops
            ; mov QWORD [rsp+8], r8
            ; mov QWORD [rsp+16], r9
            ; mov QWORD [rsp+32], rcx
            ; lea rcx, [rsp+8]);
        emit_numeric_inline(ops, 16, 0, Err(8), op, miss, Some(done), done);
        dynasm!(ops
            ; =>miss
            ; mov rcx, QWORD [rsp+32]
            ; xor eax, eax
            ; ret
            ; =>done
            ; mov rcx, QWORD [rsp+32]
            ; mov r8, QWORD [rsp+24]
            ; mov eax, 1
            ; ret);
    }

    /// Store to a named property whose shape the code of its site does not know. R11
    /// points to the site, and RAX is the helper for the cache of the interpreter.
    /// Returns 0 for a miss.
    fn emit_set_named(ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>, is_set: bool) {
        let table = jit_bridge::ic_table_offset();
        dynasm!(ops
            ; mov QWORD [rsp+8], rax
            ; movsxd rax, DWORD [r11]
            ; mov rax, QWORD [rcx+rax]
            ; mov r9, QWORD [rsp+8+32] ; mov r9, QWORD [r9+table]
            ; mov r10d, DWORD [r11+8] ; add r9, r10
            ; lea r10, [r9+8*40]
            ; mov r8, rax ; shr r8, BYTE 48 ; jnz >helper
            ; mov r8, QWORD [rax]
            ; way:
            ; cmp QWORD [r9+8], r8 ; je >same_shape
            ; next_way:
            ; add r9, 40 ; cmp r9, r10 ; jb <way
            ; jmp >helper
            ; same_shape:
            ; mov r8, QWORD [r9]
            ; cmp r8, QWORD [r11+16] ; je >found
            ; mov r8, QWORD [r9+8]
            ; jmp <next_way
            ; found:
            ; mov r10d, DWORD [r9+32]
            ; test r10d, 0x400000 ; jnz >transition
            ; cmp QWORD [r9+24], BYTE 0 ; jne >helper
            ; test r10d, 0x10000 ; jz >inline_slot
            ; mov rax, QWORD [rax+8]
            ; inline_slot:
            ; movzx r10d, r10w
            ; movsxd r8, DWORD [r11+4]
            ; mov r8, QWORD [rcx+r8]
            ; mov QWORD [rax+r10], r8
            ; mov eax, 1
            ; ret
            // Add the property and install the new shape (in place of the holder).
            // External locations hold an index; the array of named properties has
            // its length at 8, its capacity at 16 and its elements at 24.
            ; transition:
            ; mov r8, QWORD [r9+24]
            ; test r8, r8 ; jz >valid
            ; cmp BYTE [r8+8], BYTE 0 ; je >helper
            ; valid:
            ; test r10d, 0x10000 ; jnz >external
            ; mov r8, QWORD [r9+16]
            ; mov QWORD [rax], r8
            ; jmp <inline_slot
            ; external:
            ; movzx r10d, r10w
            ; mov r8, QWORD [rax+8]
            ; cmp r10, QWORD [r8+8] ; jne >helper
            ; cmp r10, QWORD [r8+16] ; jae >helper
            ; mov r9, QWORD [r9+16]
            ; mov QWORD [rax], r9
            ; movsxd r9, DWORD [r11+4]
            ; mov r9, QWORD [rcx+r9]
            ; mov QWORD [r8+r10*8+24], r9
            ; inc QWORD [r8+8]
            ; mov eax, 1
            ; ret
            ; helper:
            // Helpers expect the plain frame.
            ; pop r10
            ; mov QWORD [rsp+64], r10
            ; mov rax, QWORD [rsp]
            ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
            ; mov rcx, QWORD [rsp+32]
            ; mov edx, DWORD [r11] ; mov r8d, DWORD [r11+4]
            ; mov r9, QWORD [r11+24]
            ; call rax);
        if is_set {
            let mega_helper = jit_bridge::jit_set_named_property_mega as *const () as i64;
            dynasm!(ops
                ; test eax, eax ; jnz >helped
                ; mov r11, QWORD [rsp+64]
                ; add r11, SET_NAMED_SITE_OFFSET
                ; mov rcx, QWORD [rsp+40]
                ; mov rax, QWORD [rcx+32] ; movsxd r8, DWORD [r11+12]
                ; mov r8, QWORD [rax+r8]
                ; mov rcx, QWORD [rsp+32]
                ; mov rdx, QWORD [r11+32] ; mov r9, QWORD [r11]
                ; mov rax, QWORD mega_helper
                ; call rax
                ; helped:);
        }
        dynasm!(ops
            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
            ; push QWORD [rsp+64]
            ; ret);
    }

    /// Call the builtin in the inline cache entry in R9, which has been checked for the
    /// site and the function. R10 holds the frame offsets of the destination and, above
    /// it, the receiver, and R8 that of the arguments. Returns the status of the
    /// helpers in EAX: 0 for a miss, 1 when done, 2 when done after a collection.
    ///
    /// The entry has a bit for the kind of builtin, and the operation in place of the
    /// guard: Map and Set (bit 26), string and regexp methods with literal arguments
    /// (27), split and join (28), regexp (29), number functions (30), other Math,
    /// String and Array methods (23), `push` and `pop` (24), and with one argument
    /// Math (25) and `charCodeAt` (20).
    fn emit_builtin_call(ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>, argc: usize) {
        use crate::runtime::{HeapItemKind, array_object, string_value};
        // The home area of the frame, below the return address.
        const ARGV: i32 = 8;
        const SLOTS: i32 = 16;
        let tag = Value::raw_smi(0).as_raw_bits() as i64;
        let smi_tag = (Value::raw_smi(0).as_raw_bits() >> 48) as i32;
        let empty_bits = Value::empty().as_raw_bits() as i64;
        let undefined_bits = Value::undefined().as_raw_bits() as i64;
        let array_kind = HeapItemKind::ArrayObject as i8;
        let dense_kind = HeapItemKind::DenseArrayProperties as i8;
        let writable_off = array_object::ARRAY_LENGTH_WRITABLE_OFFSET as i32;
        dynasm!(ops
            ; mov QWORD [rsp+ARGV], r8
            ; mov QWORD [rsp+SLOTS], r10
            ; mov r11d, DWORD [r9+32]
            ; test r11d, 0x1000000 ; jnz >array);
        if argc == 1 {
            dynasm!(ops
                ; test r11d, 0x100000 ; jnz >char_code
                ; test r11d, 0x2000000 ; jnz >math);
        }
        for (bit, helper) in [
            (26, jit_bridge::jit_map_set_call as *const () as i64),
            (27, jit_bridge::jit_string_literal_call as *const () as i64),
            (28, jit_bridge::jit_split_join_call as *const () as i64),
            (29, jit_bridge::jit_regexp_call as *const () as i64),
            (30, jit_bridge::jit_number_call as *const () as i64),
            (23, jit_bridge::jit_builtin_op_call as *const () as i64),
        ] {
            dynasm!(ops
                ; mov rax, QWORD helper
                ; test r11d, 1 << bit ; jnz >helper);
        }
        dynasm!(ops
            ; miss:
            ; xor eax, eax
            ; ret
            ; helper:
            // Helpers expect the plain frame.
            ; pop r11
            ; mov QWORD [rsp+64], r11
            ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
            ; mov r9, QWORD [r9+24] ; shl r9, BYTE 32 ; or r8, r9
            ; mov rdx, r10
            ; mov rcx, QWORD [rsp+32]
            ; call rax
            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
            ; push QWORD [rsp+64]
            ; ret
            ; array:
            ; sar r10, BYTE 32
            ; mov rax, QWORD [rcx+r10]
            ; mov r8, rax ; shr r8, BYTE 48 ; jnz <miss
            ; mov r8, QWORD [rax]
            ; cmp BYTE [r8+16], array_kind ; jne <miss
            ; test BYTE [r8+17], BYTE 4 ; jz <miss
            ; cmp BYTE [rax+writable_off], BYTE 0 ; je <miss
            ; mov r10, QWORD [rax+16]
            ; mov r8, QWORD [r10]
            ; cmp BYTE [r8+16], dense_kind ; jne <miss
            ; mov r11d, DWORD [r10+8]);
        match argc {
            0 => dynasm!(ops
                ; cmp QWORD [r9+24], BYTE 1 ; jne <miss
                ; mov rax, QWORD undefined_bits
                ; test r11d, r11d ; jz >done
                ; dec r11d
                ; mov rax, QWORD [r10+r11*8+24]
                ; mov r8, QWORD empty_bits
                ; cmp rax, r8 ; je <miss
                ; mov DWORD [r10+8], r11d
                ; mov QWORD [r10+r11*8+24], r8
                ; jmp >done),
            1 => dynasm!(ops
                ; cmp QWORD [r9+24], BYTE 0 ; jne <miss
                ; cmp r11, QWORD [r10+16] ; jae <miss
                ; movsxd rax, DWORD [rsp+ARGV]
                ; mov rax, QWORD [rcx+rax]
                ; mov QWORD [r10+r11*8+24], rax
                ; inc DWORD [r10+8]
                ; lea eax, [r11+1]
                ; jmp >smi),
            _ => dynasm!(ops ; jmp <miss),
        }
        if argc == 1 {
            let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
            let string_kind = HeapItemKind::StringValue as i8;
            let len_off = string_value::STRING_LEN_OFFSET as i32;
            let kind_off = string_value::STRING_KIND_OFFSET as i32;
            let data_off = string_value::FLAT_STRING_DATA_OFFSET as i32;
            let one_byte = string_value::STRING_KIND_ONE_BYTE as i8;
            let two_byte = string_value::STRING_KIND_TWO_BYTE as i8;
            dynasm!(ops
                ; char_code:
                ; sar r10, BYTE 32
                ; mov rax, QWORD [rcx+r10]
                ; movsxd r8, r8d
                ; mov r9, QWORD [rcx+r8]
                ; mov r8, rax ; shr r8, BYTE 48 ; jnz <miss
                ; mov r8, QWORD [rax]
                ; cmp BYTE [r8+16], string_kind ; jne <miss
                ; mov r11, r9 ; shr r11, BYTE 48
                ; cmp r11d, smi_tag ; jne <miss
                // A negative index is out of range as an unsigned one.
                ; mov r9d, r9d
                ; cmp r9d, DWORD [rax+len_off] ; jae <miss
                ; cmp BYTE [rax+kind_off], one_byte ; jne >two_byte
                ; movzx eax, BYTE [rax+r9+data_off]
                ; jmp >smi
                ; two_byte:
                ; cmp BYTE [rax+kind_off], two_byte ; jne <miss
                ; movzx eax, WORD [rax+r9*2+data_off]
                ; jmp >smi
                ; math:
                ; movsxd r8, r8d
                ; mov rax, QWORD [rcx+r8]
                ; mov r8, rax ; shr r8, BYTE 48 ; jz <miss
                ; cmp r8d, 0x8001 ; je >math_smi
                ; cmp r8d, 0x8007 ; je >done
                ; cmp r8d, 0x8002 ; jb >math_double
                ; cmp r8d, 0x8006 ; jbe <miss
                ; math_double:
                ; movq xmm0, rax ; pcmpeqd xmm1, xmm1 ; xorpd xmm0, xmm1
                ; mov r8d, DWORD [r9+24]
                ; cmp r8d, BYTE 1 ; jb >math_floor ; je >math_ceil
                ; cmp r8d, BYTE 3 ; jb >math_trunc ; jne <miss
                ; mov rax, QWORD 0x7fffffffffffffff_i64 ; movq xmm1, rax
                ; andpd xmm0, xmm1 ; jmp >math_number
                ; math_floor: ; roundsd xmm0, xmm0, BYTE 1 ; jmp >math_number
                ; math_ceil: ; roundsd xmm0, xmm0, BYTE 2 ; jmp >math_number
                ; math_trunc: ; roundsd xmm0, xmm0, BYTE 3
                ; math_number:
                ; mov rax, QWORD nan_bits
                ; ucomisd xmm0, xmm0 ; jp >done
                ; movq rax, xmm0 ; not rax
                ; cvttsd2si r11, xmm0
                ; cmp r11, 2147483647 ; jg >done
                ; cmp r11, -2147483648 ; jl >done
                ; cvtsi2sd xmm1, r11 ; ucomisd xmm0, xmm1 ; jne >done
                // Zero may be negative.
                ; test r11, r11 ; jnz >math_integer
                ; movq r8, xmm0 ; test r8, r8 ; js >done
                ; math_integer:
                ; mov eax, r11d
                ; jmp >smi
                ; math_smi:
                ; cmp DWORD [r9+24], BYTE 3 ; jne >done
                ; test eax, eax ; jns >done
                ; cmp eax, i32::MIN ; je <miss
                ; neg eax);
        }
        dynasm!(ops
            // EAX is an integer, whose upper half is zero.
            ; smi:
            ; mov r8, QWORD tag ; or rax, r8
            ; done:
            ; movsxd r8, DWORD [rsp+SLOTS]
            ; mov QWORD [rcx+r8], rax
            ; mov eax, 1
            ; ret);
    }

    fn emit_effect_call(ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>, can_resume: bool) {
        let remaining = std::mem::offset_of!(JitHelperResult, helper_remaining) as i32;
        let pcs = std::mem::offset_of!(JitHelperResult, pcs) as i32;
        // Helpers expect the plain frame, so keep the return address elsewhere.
        dynasm!(ops
            ; pop r10
            ; mov QWORD [rsp+64], r10
            ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx);
        if can_resume {
            dynasm!(ops
                ; mov r9d, JitNamedStoreResume::Eligible as i32
                ; mov ecx, JitNamedStoreResume::BudgetExhausted as i32
                ; test edx, edx ; cmovz r9d, ecx);
        } else {
            dynasm!(ops ; mov r9d, JitNamedStoreResume::Ineligible as i32);
        }
        dynasm!(ops
            ; mov r10, r8
            ; mov rcx, QWORD [rsp+32] ; mov r8, QWORD [rsp+56]
            ; mov QWORD [r8+pcs], r10
            ; mov DWORD [r8+remaining], edx
            ; mov rdx, r10 ; shr rdx, BYTE 32
            ; call rax
            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
            ; mov r8, QWORD [rsp+56] ; mov r8, QWORD [r8+pcs]
            ; cmp eax, super::JIT_RESUME_NATIVE as i32
            ; push QWORD [rsp+64]
            ; ret);
    }

    fn emit_get_named(ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>) {
        let read_helper =
            jit_bridge::jit_get_named_property::<false, true, true, true> as *const () as i64;
        // A read that missed the shape in the code of its site, which R11 points
        // to. Returns the status of the helpers in EAX: 0 for a miss, 1 when
        // done, 2 when done after a collection.
        let table = jit_bridge::ic_table_offset();
        let mega_helper = jit_bridge::jit_get_named_property_mega as *const () as i64;
        let smi_bits = Value::raw_smi(0).as_raw_bits() as i64;
        let dense_kind = crate::runtime::HeapItemKind::DenseArrayProperties as i8;
        dynasm!(ops
        ; movsxd rax, DWORD [r11+4]
        ; mov rax, QWORD [rcx+rax]
        // The return address is on top of the frame.
        ; mov r9, QWORD [rsp+8+32] ; mov r9, QWORD [r9+table]
        ; mov r10d, DWORD [r11+8] ; add r9, r10
        ; lea r10, [r9+8*40]
        ; mov r8, rax ; shr r8, BYTE 48 ; jnz >tagged
        // A pointer. Its shape has to match an entry of this site; entries
        // for a prototype also have a guard cell. IcEntry is in jit_state,
        // and objects have the shape at 0 and other properties at 8.
        ; mov r8, QWORD [rax]
        ; way:
        ; cmp QWORD [r9+8], r8 ; je >same_shape
        ; next_way:
        ; add r9, 40 ; cmp r9, r10 ; jb <way
        ; jmp >helper
        ; same_shape:
        ; mov r8, QWORD [r9]
        ; cmp r8, QWORD [r11+16] ; jne >other_key
        // Entries for primitive receivers (location bit 31) have the shape
        // of the intrinsic prototype, which that prototype itself matches,
        // but a value in place of the holder.
        ; cmp DWORD [r9+32], BYTE 0 ; jl >other_key
        ; mov r10d, DWORD [r9+32]
        ; mov r8, QWORD [r9+24]
        ; test r8, r8 ; jz >holder
        ; cmp BYTE [r8+8], BYTE 0 ; je >helper
        ; mov rax, QWORD [r9+16]
        ; holder:
        ; test r10d, 0x30000 ; jnz >not_inline
        ; inline_slot:
        ; movzx r10d, r10w
        ; mov rax, QWORD [rax+r10]
        ; found:
        ; movsxd r8, DWORD [r11]
        ; mov QWORD [rcx+r8], rax
        ; mov eax, 1
        ; ret
        ; other_key:
        ; mov r8, QWORD [r9+8]
        ; jmp <next_way
        ; not_inline:
        ; test r10d, 0x20000 ; jnz >length
        ; mov rax, QWORD [rax+8]
        ; jmp <inline_slot
        ; length:
        ; test r10d, 0x40000 ; jnz >array_length
        ; mov eax, DWORD [rax+8]
        ; test eax, eax ; js >helper
        ; jmp >smi
        ; array_length:
        ; mov rax, QWORD [rax+16]
        ; mov r8, QWORD [rax]
        ; cmp BYTE [r8+16], dense_kind ; jne >helper
        ; mov eax, DWORD [rax+8]
        ; smi:
        ; mov r10, QWORD smi_bits ; or rax, r10 ; jmp <found
        // Method fetch on a number or boolean (location bit 30): the entry
        // has the method itself and the guard of the prototype.
        ; tagged:
        ; xor eax, eax
        ; cmp r8d, 0x8003 ; jb >number ; ja >not_bool
        ; mov eax, 0x40000000 ; jmp >number
        ; not_bool:
        ; cmp r8d, 0x8006 ; jbe >helper
        ; number:
        ; or eax, i32::MIN
        ; primitive_way:
        ; mov r8, QWORD [r9]
        ; cmp r8, QWORD [r11+16] ; jne >next_primitive
        ; mov r8d, DWORD [r9+32] ; and r8d, 0xc0000000u32 as i32
        ; cmp r8d, eax ; jne >next_primitive
        ; mov r8, QWORD [r9+24]
        ; test r8, r8 ; jz >helper
        ; cmp BYTE [r8+8], BYTE 0 ; je >helper
        ; mov rax, QWORD [r9+16]
        ; jmp <found
        ; next_primitive:
        ; add r9, 40 ; cmp r9, r10 ; jb <primitive_way
        ; helper:
        // Helpers expect the plain frame.
        ; pop rax
        ; mov QWORD [rsp+64], rax
        ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
        ; mov rcx, QWORD [rsp+32]
        ; mov edx, DWORD [r11] ; mov r8d, DWORD [r11+4]
        ; mov r9, QWORD [r11+24]);
        dynasm!(ops ; mov rax, QWORD read_helper ; call rax);
        dynasm!(ops
        ; test eax, eax ; jnz >helped
        ; mov r11, QWORD [rsp+64]
        ; add r11, GET_NAMED_SITE_OFFSET
        ; mov rcx, QWORD [rsp+40]
        ; mov rax, QWORD [rcx+32] ; movsxd r8, DWORD [r11+12]
        ; mov r8, QWORD [rax+r8]
        ; mov rcx, QWORD [rsp+32]
        ; mov rdx, QWORD [r11+32] ; mov r9, QWORD [r11]);
        dynasm!(ops ; mov rax, QWORD mega_helper ; call rax);
        dynasm!(ops
        ; helped:
        ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
        ; push QWORD [rsp+64]
        ; ret);
    }

    /// Whether an instruction that caches what it finds has not run yet. A few never
    /// cache anything.
    fn never_ran(function: HeapPtr<BytecodeFunction>, instr: &dyn Instruction) -> bool {
        let operand = match instr.opcode() {
            OpCode::GetNamedProperty | OpCode::SetNamedProperty | OpCode::DefineNamedProperty => 3,
            OpCode::LoadGlobal | OpCode::LoadGlobalOrUnresolved | OpCode::StoreGlobal => 2,
            _ => return false,
        };
        let is_length = instr.opcode() == OpCode::GetNamedProperty
            && function.constant_table_ptr().is_some_and(|table| {
                let name = table.get_constant(instr.get_raw_operand_unsigned(2));
                name.is_string()
                    && name
                        .as_string()
                        .as_flat_if_available()
                        .is_some_and(|flat| flat.eq_str("length"))
            });
        if is_length {
            // That of arrays is not cached.
            return false;
        }
        let index = instr.get_raw_operand_unsigned(operand);
        function.caches_ptr().is_some_and(|caches| {
            index < caches.len() && matches!(caches.get(index), Cache::Uninitialized)
        })
    }

    /// Whether the block at `pc` still looks as if it never ran.
    pub fn block_never_ran(function: HeapPtr<BytecodeFunction>, pc: usize) -> bool {
        InstructionIterator::new(function.bytecode())
            .skip_while(|&(_, at)| at < pc)
            .scan(false, |ended, (instr, _)| {
                let last = get_jump_offset(function, instr).is_some()
                    || matches!(instr.opcode(), OpCode::Ret | OpCode::Throw);
                (!std::mem::replace(ended, last)).then_some(instr)
            })
            .any(|instr| never_ran(function, instr))
    }

    /// Reduce `instructions` to the blocks that have run, as far as the caches tell. An
    /// exit to the interpreter takes the place of the others that these can reach.
    /// Returns whether there are any.
    fn leave_out_unused(
        function: HeapPtr<BytecodeFunction>,
        instructions: &mut Vec<(&dyn Instruction, usize, Route)>,
        entry: usize,
    ) -> bool {
        let len = instructions.len();
        let target = |index: usize| {
            let (instr, pc, _) = instructions[index];
            let target = pc.checked_add_signed(get_jump_offset(function, instr)?)?;
            instructions
                .binary_search_by_key(&target, |(_, pc, _)| *pc)
                .ok()
        };
        let mut starts = vec![false; len + 1];
        let mut targets = vec![None; len];
        starts[0] = true;
        for index in 0..len {
            targets[index] = target(index);
            if let Some(target) = targets[index] {
                starts[target] = true;
                starts[index + 1] = true;
            }
            if !instructions[index].2.falls_through() {
                starts[index + 1] = true;
            }
        }
        // By the first instruction of a block.
        let end_of = |start: usize| (start + 1..len).find(|&i| starts[i]).unwrap_or(len);
        let mut unused = vec![false; len];
        let mut start = 0;
        while start < len {
            let end = end_of(start);
            unused[start] = instructions[start..end]
                .iter()
                .any(|(instr, _, _)| never_ran(function, *instr));
            start = end;
        }
        let Ok(entry) = instructions.binary_search_by_key(&entry, |(_, pc, _)| *pc) else {
            return false;
        };
        if unused[0] || unused[entry] || !starts[entry] {
            return false;
        }
        let mut reached = vec![false; len];
        let mut work = vec![0, entry];
        while let Some(start) = work.pop() {
            if std::mem::replace(&mut reached[start], true) {
                continue;
            }
            // The instruction in place of an unused block can be a jump itself.
            let last = if unused[start] {
                start
            } else {
                end_of(start) - 1
            };
            work.extend(targets[last]);
            if !unused[start] && instructions[last].2.falls_through() && last + 1 < len {
                work.push(last + 1);
            }
        }
        let mut kept = Vec::with_capacity(len);
        let mut start = 0;
        while start < len {
            let end = end_of(start);
            if reached[start] {
                if unused[start] {
                    let (instr, pc, _) = instructions[start];
                    kept.push((instr, pc, Route::Vm));
                } else {
                    kept.extend_from_slice(&instructions[start..end]);
                }
            }
            start = end;
        }
        let skips = kept.len() < len;
        if skips {
            *instructions = kept;
        }
        skips
    }

    pub fn compile(
        function: HeapPtr<BytecodeFunction>,
        entry: usize,
        is_function: bool,
        tier: Option<crate::common::options::JitReadTier>,
        call_site: Option<(usize, usize)>,
        collect_stats: bool,
        read_helper: unsafe extern "win64" fn(*mut VM, i32, i32, u64) -> u32,
        index_helper: unsafe extern "win64" fn(*mut VM, i32, i32, i32) -> u32,
        scope_helper: unsafe extern "win64" fn(*mut VM, i32, u32, u32) -> u32,
        store_scope_helper: unsafe extern "win64" fn(*mut VM, i32, u32, u32) -> u32,
        numeric_helper: unsafe extern "win64" fn(*mut VM, i32, i32, JitNumericOp) -> u32,
        constant_helper: unsafe extern "win64" fn(*mut VM, i32, u32, u32) -> u32,
        global_helper: unsafe extern "win64" fn(*mut VM, i32, u64, u32) -> u32,
        compare_helper: unsafe extern "win64" fn(*mut VM, i32, u64, u32) -> u32,
        strict_compare_helper: unsafe extern "win64" fn(*mut VM, i32, u64, u32) -> u32,
        direct_gc: bool,
        resume_named_store: bool,
        combined_named_store: bool,
        gc_helper: unsafe extern "win64" fn(*mut VM, u32),
        property_helper: unsafe extern "win64" fn(*mut VM, i32, i32, u64) -> u32,
        effectful_helper: unsafe extern "win64" fn(
            *mut VM,
            u32,
            *mut JitHelperResult,
            JitNamedStoreResume,
        ) -> u32,
        combined_helper: unsafe extern "win64" fn(*mut VM, u64, u64, *mut JitHelperResult) -> u32,
        call_helper: unsafe extern "win64" fn(
            *mut VM,
            u32,
            *mut JitHelperResult,
            JitNamedStoreResume,
        ) -> u32,
        id: u64,
        direct_link: bool,
        link_short_functions: bool,
        inline_plans: &[(usize, std::rc::Rc<InlinePlan>)],
        fusion_plans: &[(usize, std::rc::Rc<FusionPlan>)],
        // Whether the call site at a PC has decided for or against inlining.
        // None disables calls between compiled functions.
        chain_settled: Option<&dyn Fn(usize) -> bool>,
        // Leave out the blocks that have not run yet.
        skip_unused: bool,
    ) -> Option<Code> {
        // Environment switches are read once; checking them per
        // compile would tax the startup path they measure.
        static TIMING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        static CODEGEN: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
        static DUMP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let timing = (*TIMING.get_or_init(|| std::env::var_os("BRIMSTONE_JIT_TIMING").is_some()))
            .then(std::time::Instant::now);
        let codegen = match CODEGEN
            .get_or_init(|| std::env::var("BRIMSTONE_JIT_CODEGEN").ok())
            .as_deref()
        {
            Some("b") => Codegen::B,
            Some("c") => Codegen::C,
            Some("a") => Codegen::A,
            _ => Codegen::C,
        };
        let mut stencil_count = 0usize;
        // The generated increments address the per-activation diagnostic field.
        let backedges_offset =
            i32::try_from(std::mem::offset_of!(JitHelperResult, native_backedges)).ok()?;
        let activation_pc_offset =
            i32::try_from(std::mem::offset_of!(JitHelperResult, entry_pc)).ok()?;
        let entry_backedges_offset =
            i32::try_from(std::mem::offset_of!(JitHelperResult, native_backedges_to_entry)).ok()?;
        let helper_remaining_offset =
            i32::try_from(std::mem::offset_of!(JitHelperResult, helper_remaining)).ok()?;
        // A selector applies only to the named source offset; all other functions
        // reject method calls. None preserves the original unrestricted behavior.
        let allowed_call_pc = call_site.map(|(start, pc)| {
            if function
                .source_range()
                .is_some_and(|range| range.start == start)
            {
                pc
            } else {
                usize::MAX
            }
        });
        let bytes = function.bytecode();
        // Bound compilation work and executable memory in this experimental tier.
        if bytes.len() > 16 * 1024 || bytes.len() > (1usize << NAMED_STORE_PC_BITS) {
            return None;
        }
        let mut instructions = Vec::with_capacity(bytes.len() / 3 + 1);
        instructions.extend(
            InstructionIterator::new(bytes)
                .take(4097)
                .map(|(instr, pc)| (instr, pc, route(instr, tier, pc, allowed_call_pc))),
        );
        if instructions.len() > 4096 {
            return None;
        }
        let all_instructions = instructions;
        let mut instructions = all_instructions.clone();
        let skips_unused = skip_unused
            && tier.is_none()
            && !collect_stats
            && !direct_link
            && !persistent_cache::enabled()
            && leave_out_unused(function, &mut instructions, entry);
        let entry_index = instructions
            .binary_search_by_key(&entry, |(_, pc, _)| *pc)
            .ok()?;
        if instructions[entry_index].2 == Route::Vm {
            return None;
        }
        // Supported operations other than an unconditional jump can fall through.
        // A well-formed function ends with a control transfer. Reject any
        // stream that could fall off the generated code.
        if instructions
            .last()
            .is_none_or(|(_, _, route)| route.falls_through())
        {
            return None;
        }
        // The PCs of the jumps that remain, and of their targets.
        let jumps: Vec<(usize, usize)> = instructions
            .iter()
            .filter_map(|(instr, pc, _)| {
                Some((*pc, pc.checked_add_signed(get_jump_offset(function, *instr)?)?))
            })
            .collect();
        let loops: Vec<_> = jumps
            .iter()
            .filter(|(pc, target)| target < pc)
            .map(|&(pc, target)| target..=pc)
            .collect();
        // Only backward jump targets with supported first instructions are OSR entries.
        let mut osr_entries: Vec<usize> = loops
            .iter()
            .map(|range| *range.start())
            .filter(|target| {
                instructions
                    .binary_search_by_key(target, |(_, p, _)| *p)
                    .is_ok_and(|i| instructions[i].2 != Route::Vm)
            })
            .collect();
        osr_entries.sort_unstable();
        osr_entries.dedup();
        // Whether other code can get to an instruction than the one before it.
        let is_entered = PcSet::new(
            bytes.len(),
            jumps
                .iter()
                .map(|(_, target)| *target)
                .chain(osr_entries.iter().copied()),
        );
        // Short wrappers pay off when the boundary is another direct transfer.
        // Keep them out of the ordinary VM return-site filter.
        #[derive(PartialEq)]
        enum Prefix {
            Long,
            Linkable,
            Reject,
        }
        let ordinary_call = |index: usize| {
            all_instructions[index].2 == Route::GeneralCall
                && matches!(
                    all_instructions[index].0.opcode(),
                    OpCode::Call | OpCode::CallWithReceiver | OpCode::CallVarargs
                )
        };
        let prefix = |index: usize| {
            for i in index..index + 8 {
                let Some((instr, pc, route)) = all_instructions.get(i) else {
                    return Prefix::Reject;
                };
                match route {
                    Route::Return => return Prefix::Linkable,
                    Route::GeneralCall if ordinary_call(i) => return Prefix::Linkable,
                    // A short prefix ending in a jump back into this body
                    // (the usual loop tail after a call) is linkable: the
                    // continuation segment runs to the jump and stays
                    // native, instead of returning to the interpreter for
                    // the rest of the iteration.
                    Route::Jump => {
                        return if get_jump_offset(function, *instr)
                            .and_then(|delta| pc.checked_add_signed(delta))
                            .is_some_and(|target| {
                                all_instructions
                                    .binary_search_by_key(&target, |(_, p, _)| *p)
                                    .is_ok()
                            }) {
                            Prefix::Linkable
                        } else {
                            Prefix::Reject
                        };
                    }
                    Route::Vm
                    | Route::Raise
                    | Route::Suspend
                    | Route::Call
                    | Route::GeneralCall => return Prefix::Reject,
                    _ => {}
                }
            }
            Prefix::Long
        };
        // Short conditional+call bodies (recursive shape: fib,
        // tree sum, tail) compile even without direct linking:
        // the segment is short and mostly backoff-suppressed,
        // but its call sites record inline plans, and a
        // self-recursive plan then executes the whole call
        // tree natively from the matured site. Plain short
        // wrappers stay rejected (segment entry cannot pay).
        let recursive_shape = all_instructions.iter().any(|(instr, _, _)| {
            matches!(
                instr.opcode(),
                OpCode::JumpTrue
                    | OpCode::JumpFalse
                    | OpCode::JumpToBooleanTrue
                    | OpCode::JumpToBooleanFalse
            )
        }) && (0..all_instructions.len()).any(&ordinary_call);
        let function_entry = tier.is_none()
            && instructions.first().is_some_and(|(_, pc, _)| *pc == 0)
            && match prefix(0) {
                Prefix::Long => true,
                Prefix::Linkable => (direct_link && link_short_functions) || recursive_shape,
                Prefix::Reject => false,
            };
        // A cached body must not contain addresses of this process.
        let chain_settled = chain_settled
            .filter(|_| tier.is_none() && !collect_stats && !direct_link)
            .filter(|_| !persistent_cache::enabled());
        // Too short to enter from the VM can still be worth calling.
        let chain_entry = chain_settled.is_some()
            && instructions
                .first()
                .is_some_and(|(_, pc, route)| *pc == 0 && *route != Route::Vm);
        let eligible = if is_function {
            entry == 0 && (function_entry || chain_entry)
        } else {
            osr_entries.binary_search(&entry).is_ok()
        };
        if !eligible {
            return None;
        }
        let seeds: Vec<(usize, usize, bool)> = instructions
            .iter()
            .filter_map(|(instr, pc, _)| match instr.opcode() {
                OpCode::GetNamedProperty => Some((*pc, instr.get_raw_operand_unsigned(3), false)),
                OpCode::SetNamedProperty | OpCode::DefineNamedProperty => {
                    Some((*pc, instr.get_raw_operand_unsigned(3), true))
                }
                _ => None,
            })
            .collect();
        // All label relocations below are PC-relative jumps within this buffer;
        // no relocation depends on the eventual mapped address. This permits
        // resolving into a Vec at base zero before allocating executable memory.
        let has_helper = instructions.iter().any(|(_, _, route)| route.uses_helper());
        let nonleaf = direct_gc || has_helper || collect_stats || direct_link || chain_entry;
        // No key construction or executable metadata lookup on the default path.
        // Inline and fusion plans embed process-local addresses.
        let cache_key = if inline_plans.is_empty()
            && fusion_plans.is_empty()
            && call_site.is_none()
            && persistent_cache::enabled()
        {
            let flags = [
                entry as u64,
                u64::from(is_function),
                tier.map_or(0, |tier| tier as u64 + 1),
                u64::from(collect_stats),
                u64::from(direct_gc),
                u64::from(resume_named_store),
                u64::from(combined_named_store),
                id,
                u64::from(direct_link),
                u64::from(link_short_functions),
                codegen as u64,
            ];
            persistent_cache::key(function, &instructions, &flags)
        } else {
            None
        };
        let shared = shared_code()?;
        // Helper identities are indices into this list on both store and load.
        let helper_identities = || {
            [
                read_helper as *const () as i64,
                index_helper as *const () as i64,
                scope_helper as *const () as i64,
                store_scope_helper as *const () as i64,
                numeric_helper as *const () as i64,
                constant_helper as *const () as i64,
                global_helper as *const () as i64,
                compare_helper as *const () as i64,
                strict_compare_helper as *const () as i64,
                gc_helper as *const () as i64,
                property_helper as *const () as i64,
                effectful_helper as *const () as i64,
                combined_helper as *const () as i64,
                call_helper as *const () as i64,
                shared.get_named,
                shared.effect,
                shared.effect_resume,
                shared.builtin_calls[0],
                shared.builtin_calls[1],
                shared.builtin_calls[2],
                shared.set_named,
                shared.define_named,
                shared.loose_compare,
                shared.strict_compare,
                shared.truthiness,
                shared.string_add,
                shared.string_add_chain,
                shared.numeric[0],
                shared.numeric[1],
                shared.numeric[2],
                shared.numeric[3],
                shared.numeric[4],
                shared.numeric[5],
                shared.numeric[6],
                jit_bridge::jit_set_named_property_mega as *const () as i64,
                jit_log_not as *const () as i64,
                jit_truthiness as *const () as i64,
                jit_number_binary as *const () as i64,
                jit_bridge::jit_direct_link as *const () as i64,
                jit_bridge::jit_effectful_bytecode as *const () as i64,
                jit_bridge::jit_set_element as *const () as i64,
                jit_bridge::jit_map_set_call as *const () as i64,
                jit_bridge::jit_string_literal_call as *const () as i64,
                jit_bridge::jit_split_join_call as *const () as i64,
                jit_bridge::jit_regexp_call as *const () as i64,
                jit_bridge::jit_number_call as *const () as i64,
                jit_bridge::jit_to_string_fast as *const () as i64,
                jit_bridge::jit_string_add as *const () as i64,
                jit_bridge::jit_string_add_chain as *const () as i64,
            ]
        };
        if let Some(key) = cache_key
            && let Some(mut cached) = persistent_cache::load(key)
        {
            let helper_identities = helper_identities();
            let mut relocatable = true;
            for &(offset, identity) in &cached.relocations {
                match helper_identities.get(identity as usize) {
                    Some(addr) => {
                        cached.code[offset as usize..offset as usize + 8]
                            .copy_from_slice(&addr.to_le_bytes());
                    }
                    None => relocatable = false,
                }
            }
            if relocatable {
                return publish_with_frame(
                    cached.code,
                    if nonleaf { Some(72) } else { None },
                    id,
                    entry,
                )
                .map(|mut code| {
                    code.continuations = cached.continuations;
                    code.direct_continuations = cached.direct_continuations;
                    code.entries = cached.entries;
                    code.entry_is_function = cached.entry_is_function;
                    code.accepts_links = cached.accepts_links;
                    code.seeds = seeds;
                    code.patch_sites = cached.patch_sites;
                    if timing.is_some() {
                        eprintln!("jit-cache-hit id={id}");
                    }
                    code
                });
            }
        }
        let mut ops =
            VecAssembler::<dynasmrt::x64::X64Relocation>::with_capacity(4096 + bytes.len() * 48);
        // Helper calls go through a constant pool appended after the
        // code: `call QWORD [rip+disp32]` (6 bytes) instead of
        // `movabs rax, addr; call rax` (12). Pool entries are also
        // the relocation records for the persistent code cache: each
        // entry is rewritten with the current process's helper
        // address when cached code is loaded.
        let mut pool: Vec<i64> = Vec::new();
        let mut patch_sites: Vec<(usize, u32, u32, u32, u32, u32)> =
            Vec::with_capacity(instructions.len() * 2);
        let mut pool_patches: Vec<(usize, usize)> = Vec::with_capacity(instructions.len());
        // Absolute helper addresses embedded by read stencils
        // (offset of the imm64, helper address).
        let mut relocations: Vec<(u32, i64)> = Vec::new();
        macro_rules! pool_index {
            ($addr:expr) => {{
                let addr = $addr;
                match pool.iter().position(|&entry| entry == addr) {
                    Some(index) => index,
                    None => {
                        pool.push(addr);
                        pool.len() - 1
                    }
                }
            }};
        }
        macro_rules! call_helper {
            ($addr:expr) => {{
                let index = pool_index!($addr);
                pool_patches.push((ops.offset().0 + 2, index));
                ops.extend([0xff, 0x15, 0, 0, 0, 0]);
            }};
        }
        // The helper call of `emit_effect_exit`, for the instruction at `$pc`.
        macro_rules! effect_call {
            ($helper:expr, $pc:expr, $after_pc:expr, $can_resume:expr) => {{
                let pcs = (($pc as u64) << 32) | $after_pc as u32 as u64;
                dynasm!(ops ; mov r8, QWORD pcs as i64 ; mov rax, QWORD $helper);
                relocations.push((ops.offset().0 as u32 - 8, $helper));
                call_helper!(if $can_resume {
                    shared.effect_resume
                } else {
                    shared.effect
                });
            }};
        }
        // The same, with the budget refunded during the helper, and where to go on.
        macro_rules! effect_call_refunded {
            ($helper:expr, $pc:expr, $after_pc:expr, $successor:expr, $refund:expr) => {{
                let successor: Option<dynasmrt::DynamicLabel> = $successor;
                if $refund > 0 {
                    dynasm!(ops ; add edx, $refund);
                }
                effect_call!($helper, $pc, $after_pc, successor.is_some());
                match successor {
                    Some(successor) if $refund > 0 => dynasm!(ops
                        ; jne ->effect_exit
                        ; sub edx, $refund
                        ; jmp =>successor),
                    Some(successor) => dynasm!(ops ; je =>successor ; jmp ->effect_exit),
                    None => dynasm!(ops ; jmp ->effect_exit),
                }
            }};
        }
        let direct_link_stub = ops.new_dynamic_label();
        let mut has_chain_sites = false;
        let mut chain_sites = Vec::new();
        let labels = PcMap::new(
            bytes.len(),
            instructions
                .iter()
                .map(|(_, p, _)| (*p, ops.new_dynamic_label())),
        );
        let can_resume_at = |instr: &dyn Instruction, pc: usize, route: Route| {
            route.falls_through()
                || route == Route::Suspend
                // The return may go to a caller in native code.
                || (route == Route::Return && chain_entry)
                || (route == Route::Jump
                    && get_jump_offset(function, instr)
                        .and_then(|delta| pc.checked_add_signed(delta))
                        .is_some_and(|target| labels.contains_key(&target)))
        };
        // Only long prefixes are visible to ordinary return dispatch.
        let mut continuations = Vec::new();
        let mut direct_continuations = Vec::new();
        let mut entries = Vec::new();
        // Cold blocks are collected during emission and written after the
        // hot code, so the fallthrough path contains no jumps over exit
        // stubs and stays dense in the instruction cache. Every cold block
        // is entered with RCX/EDX in contract state, exactly as the inline
        // stubs were, and exits through the one shared exit sequence.
        enum ColdBlock {
            SetNamed {
                slow: dynasmrt::DynamicLabel,
                others: Vec<SetNamedPropertyCache>,
                table: dynasmrt::DynamicLabel,
                miss: dynasmrt::DynamicLabel,
                done: dynasmrt::DynamicLabel,
                patch: Option<(usize, u32, u32, u32, u32)>,
                routine: i64,
                helper: i64,
                site: NamedSite,
            },
            GetNamed {
                slow: dynasmrt::DynamicLabel,
                others: Vec<GetNamedPropertyCache>,
                /// With what a call needs: whether the site is settled, the address of
                /// the next instruction, and its code.
                getters: Vec<(GetNamedPropertyCache, bool, usize, dynasmrt::DynamicLabel)>,
                /// What to refund while a getter runs.
                refund: i32,
                table: dynasmrt::DynamicLabel,
                miss: dynasmrt::DynamicLabel,
                collected: dynasmrt::DynamicLabel,
                done: dynasmrt::DynamicLabel,
                patch: Option<(usize, u32, u32, u32, u32)>,
                site: NamedSite,
            },
            Numeric {
                /// Keep the operation out of line but not shared.
                in_loop: bool,
                label: dynasmrt::DynamicLabel,
                fallback: dynasmrt::DynamicLabel,
                dest: i32,
                lhs: i32,
                rhs: Result<i64, i32>,
                op: i32,
                after: Option<dynasmrt::DynamicLabel>,
                // Add with a string operand takes the dedicated
                // concat helper before the numeric slow path. Holds
                // the exit for a concat that collected.
                string_add: Option<dynasmrt::DynamicLabel>,
                // Result feeds the next Add (template chain):
                // rope instead of short flat copy.
                string_chain: bool,
            },
            NumberHelper {
                label: dynasmrt::DynamicLabel,
                fallback: dynasmrt::DynamicLabel,
                dest: i32,
                lhs: i32,
                rhs: Result<i64, i32>,
                op: i32,
                after: Option<dynasmrt::DynamicLabel>,
            },
            CompareSlow {
                label: dynasmrt::DynamicLabel,
                fallback: dynasmrt::DynamicLabel,
                dest: i32,
                lhs: i32,
                rhs: i32,
                operands: i64,
                negate: i32,
                helper: i64,
                after: Option<dynasmrt::DynamicLabel>,
            },
            HelperRead {
                label: dynasmrt::DynamicLabel,
                fallback: dynasmrt::DynamicLabel,
                dest: i32,
                arg1: i32,
                arg2: i32,
                helper: i64,
                after: Option<dynasmrt::DynamicLabel>,
            },
            LogNot {
                label: dynasmrt::DynamicLabel,
                dest: i32,
                source: i32,
                helper: i64,
                after: Option<dynasmrt::DynamicLabel>,
            },
            ShrDouble {
                label: dynasmrt::DynamicLabel,
                dest: i32,
                after: Option<dynasmrt::DynamicLabel>,
            },
            Truthiness {
                label: dynasmrt::DynamicLabel,
                slot: i32,
                false_value: dynasmrt::DynamicLabel,
                truthy: dynasmrt::DynamicLabel,
            },
            StoreMiss {
                label: dynasmrt::DynamicLabel,
                combined: bool,
                successor: Option<dynasmrt::DynamicLabel>,
                after_pc: i32,
                pc: usize,
                effectful: i64,
                /// See `NumericMiss`.
                refund: i32,
            },
            /// Non-numeric operand of a numeric binary op: execute
            /// the single bytecode via the effectful helper and
            /// resume at the successor, instead of guard-exiting
            /// the segment (string concat in a loop otherwise
            /// exits and re-enters every iteration). `refund` is
            /// the strip-mined tail charge: it is added back to
            /// the remaining budget on any exit, but kept charged
            /// on native resume because the tail instructions
            /// execute with zero charge of their own.
            NumericMiss {
                label: dynasmrt::DynamicLabel,
                pc: usize,
                refund: i32,
                successor: dynasmrt::DynamicLabel,
                after_pc: i32,
            },
        }
        let mut cold: Vec<ColdBlock> = Vec::with_capacity(instructions.len());
        /// Leaves the segment before the instruction at `pc`. The kind is that of
        /// the packed exit, or `BUDGET`.
        struct Exit {
            label: dynasmrt::DynamicLabel,
            kind: usize,
            pc: usize,
            refund: i32,
        }
        /// The head check charged EDX below zero.
        const BUDGET: usize = 0;
        let mut exits: Vec<Exit> = Vec::with_capacity(instructions.len() * 2);
        // Subroutines for typed array elements, emitted once per body when a
        // dynamic read or store needs them.
        let mut typed_get: Option<dynasmrt::DynamicLabel> = None;
        let mut typed_set: Option<dynasmrt::DynamicLabel> = None;
        let trap = ops.new_dynamic_label();
        if nonleaf {
            // Every activation shares this prologue, including return continuations.
            dynasm!(ops ; .arch x64 ; sub rsp, BYTE 72 ; mov QWORD [rsp+32], r8 ; mov QWORD [rsp+56], r9);
        }
        let target = i32::try_from(std::mem::offset_of!(JitHelperResult, resume_target)).ok()?;
        dynasm!(ops ; .arch x64 ; mov rax, QWORD [r9+target] ; jmp rax);
        // Backward jump targets are loop headers; align them to 16 bytes
        // so the hot loop does not straddle fetch windows.
        let mut in_loop = vec![false; instructions.len()];
        for (index, (instr, pc, _)) in instructions.iter().enumerate() {
            if let Some(delta) = get_jump_offset(function, *instr)
                && delta < 0
                && let Some(head) = pc.checked_add_signed(delta)
                && let Ok(head) = instructions.binary_search_by_key(&head, |(_, pc, _)| *pc)
            {
                in_loop[head..=index].fill(true);
            }
        }
        // Budget strip-mining: a straight-line run of pure inline
        // instructions (no helper call, branch, or entry into the
        // middle) charges its whole length once at the head instead
        // of dec/js per instruction. Guard exits refund the unexecuted
        // tail so completed accounting stays exact; a budget exit at
        // the head refunds the whole run. Run length is capped well
        // below the minimum entry budget (64), so re-entry progresses.
        let pure = |route: Route| {
            matches!(
                route,
                Route::Mov
                    | Route::Immediate
                    | Route::Literal
                    | Route::Bitwise
                    | Route::IncDec
                    | Route::AddSub
                    | Route::Mul
                    | Route::LogNot
                    | Route::Relational
                    | Route::CheckEmpty
            )
        };
        // Also instructions with a helper can have the next ones charged along with them: their
        // cold code refunds these before it leaves or lets a helper account for the work, and
        // a getter is entered with the budget refunded. Not calls: generated code may be
        // entered after them, which has to charge what follows. Nor expanded getters, whose
        // code accounts for its own work.
        let refunds = tier.is_none() && !direct_link && !combined_named_store;
        let charges_on = |&(instr, pc, route): &(&dyn Instruction, usize, Route)| {
            let helper = match route {
                Route::SlotAccess
                | Route::ScopeOp
                | Route::Compare
                | Route::StrictCompare
                | Route::NumberBinary
                | Route::Numeric
                | Route::BitNot
                | Route::Store
                | Route::DenseStore => true,
                Route::Effectful => !matches!(
                    instr.opcode(),
                    OpCode::Construct | OpCode::ConstructVarargs | OpCode::DefaultSuperCall
                ),
                _ => false,
            };
            let expands_getter = || {
                inline_plans
                    .iter()
                    .any(|(plan_pc, plan)| *plan_pc == pc && plan.via == PlanVia::Getter)
            };
            pure(route) || refunds && helper && !expands_getter()
        };
        // Per instruction: (charge at head, refund on guard exit).
        let mut budget_plan: Vec<(i32, i32)> = vec![(1, 0); instructions.len()];
        {
            let mut index = 0;
            while index < instructions.len() {
                // These instructions and whichever comes after them. That one has nothing
                // left to refund, and what follows it starts a run, so any code can be
                // entered there.
                let mut end = index + 1;
                while end < instructions.len()
                    && end - index < 32
                    && charges_on(&instructions[end - 1])
                    && !is_entered.contains(&instructions[end].1)
                {
                    end += 1;
                }
                let run_len = (end - index) as i32;
                if run_len > 1 {
                    for (pos, slot) in budget_plan[index..end].iter_mut().enumerate() {
                        *slot = (if pos == 0 { run_len } else { 0 }, run_len - 1 - pos as i32);
                    }
                }
                index = end;
            }
        }
        // Compare-branch fusion (supernode): a relational directly
        // followed by JumpTrue/JumpFalse on its result branches on
        // the compare flags, skipping the bool load/test. The bool
        // slot is still materialized, and the branch instruction
        // remains as the entry for the numeric slow path. The
        // branch's budget charge moves to the relational (refund
        // adjusted) so accounting stays exact on the fast path.
        let mut fused_branch: HashMap<usize, (usize, bool)> = Default::default();
        if !collect_stats {
            for index in 0..instructions.len().saturating_sub(2) {
                let (instr, _, route) = instructions[index];
                let (branch, branch_pc, branch_route) = instructions[index + 1];
                if route != Route::Relational
                    || branch_route != Route::Branch
                    || !matches!(branch.opcode(), OpCode::JumpTrue | OpCode::JumpFalse)
                    || instr.get_raw_operand_signed(0) != branch.get_raw_operand_signed(0)
                    || is_entered.contains(&branch_pc)
                {
                    continue;
                }
                let Some(delta) = get_jump_offset(function, branch) else {
                    continue;
                };
                let Some(target_pc) = branch_pc.checked_add_signed(delta) else {
                    continue;
                };
                if !labels.contains_key(&target_pc) {
                    continue;
                }
                fused_branch.insert(index, (target_pc, branch.opcode() == OpCode::JumpTrue));
                if budget_plan[index + 1].0 != 0 {
                    budget_plan[index].0 += 1;
                    budget_plan[index].1 += 1;
                    budget_plan[index + 1].0 = 0;
                }
            }
        }
        // Dead pure-write elimination (garuby comp-1/opt-6
        // analogue): an Immediate/Literal/Mov whose destination
        // is overwritten before any read, with no merge point,
        // helper, call, store, or branch in between, emits
        // nothing. Frame slots are observable on any exit, so
        // anything less strict would be wrong. Operand values
        // that merely coincide with the register number count
        // as reads (conservative).
        let mut dead_writes: HashSet<usize> = Default::default();
        if !collect_stats {
            for index in 0..instructions.len() {
                let (instr, _, route) = instructions[index];
                if !matches!(route, Route::Immediate | Route::Literal | Route::Mov)
                    || instr.num_operands() == 0
                {
                    continue;
                }
                let dest = instr.get_raw_operand_signed(0);
                let mut dead = false;
                // Bound compile time on long runs of independent writes.
                // If no overwrite is proved within the window, emit the write.
                for (next, next_pc, next_route) in instructions[index + 1..].iter().take(16) {
                    if is_entered.contains(next_pc)
                        || next_route.uses_helper()
                        // An exception handler can read the slot.
                        || function.exception_handlers_ptr().is_some()
                            && !matches!(
                                next_route,
                                Route::Immediate | Route::Literal | Route::Mov
                            )
                        || matches!(
                            next_route,
                            Route::Call
                                | Route::GeneralCall
                                | Route::Effectful
                                | Route::Store
                                | Route::DenseStore
                                | Route::Branch
                                | Route::TruthinessBranch
                                | Route::Jump
                                | Route::Return
                                | Route::Raise
                                | Route::Suspend
                                | Route::Vm
                        )
                    {
                        break;
                    }
                    let reads_dest =
                        (1..next.num_operands()).any(|op| next.get_raw_operand_signed(op) == dest);
                    if reads_dest {
                        break;
                    }
                    // Only routes whose operand 0 is write-only
                    // count as overwriting (Inc/Dec and CheckEmpty
                    // read operand 0).
                    if next.num_operands() > 0
                        && next.get_raw_operand_signed(0) == dest
                        && matches!(
                            next_route,
                            Route::Immediate
                                | Route::Literal
                                | Route::Mov
                                | Route::Bitwise
                                | Route::BitNot
                                | Route::AddSub
                                | Route::Mul
                                | Route::Relational
                        )
                    {
                        dead = true;
                        break;
                    }
                    if matches!(next_route, Route::IncDec | Route::CheckEmpty)
                        && next.num_operands() > 0
                        && next.get_raw_operand_signed(0) == dest
                    {
                        break;
                    }
                }
                if dead {
                    dead_writes.insert(index);
                }
            }
        }
        // Loop register contract (limited form): a helper-free
        // loop with a single Inc induction slot used only by
        // Inc/Relational/AddSub keeps the SMI payload in R11.
        // The slot is stored back on every Inc, so it stays
        // authoritative for exits, slow paths, and the
        // interpreter; only loads are saved. Nothing in the body may
        // change R11, so comparisons that can call a helper are out,
        // and the body does not use the stencils, some of which do.
        let mut loop_contract: Option<(usize, usize, i32, usize)> = None;
        if !collect_stats && tier.is_none() {
            'outer: for backedge in 0..instructions.len() {
                let (jump_instr, jump_pc, jump_route) = instructions[backedge];
                if jump_route != Route::Jump {
                    continue;
                }
                let Some(head_pc) = get_jump_offset(function, jump_instr)
                    .and_then(|delta| jump_pc.checked_add_signed(delta))
                else {
                    continue;
                };
                if head_pc >= jump_pc {
                    continue;
                }
                let Ok(head) = instructions.binary_search_by_key(&head_pc, |(_, p, _)| *p) else {
                    continue;
                };
                let body = &instructions[head..=backedge];
                if body.len() > 64
                    || body.iter().any(|(_, _, route)| {
                        !matches!(
                            route,
                            Route::Mov
                                | Route::Immediate
                                | Route::Literal
                                | Route::Bitwise
                                | Route::BitNot
                                | Route::IncDec
                                | Route::AddSub
                                | Route::Mul
                                | Route::Relational
                                | Route::Branch
                                | Route::Jump
                        )
                    })
                {
                    continue;
                }
                // R11 is loaded at the head, so nothing else may enter the
                // loop: no OSR entry (the head of an inner loop is one) and
                // no jump from outside.
                if osr_entries.iter().any(|pc| *pc > head_pc && *pc <= jump_pc)
                    || instructions
                        .iter()
                        .enumerate()
                        .any(|(index, (instr, pc, _))| {
                            !(head..=backedge).contains(&index)
                                && get_jump_offset(function, *instr)
                                    .and_then(|delta| pc.checked_add_signed(delta))
                                    .is_some_and(|target| target > head_pc && target <= jump_pc)
                        })
                {
                    continue;
                }
                let incs: Vec<_> = body
                    .iter()
                    .filter(|(instr, _, route)| {
                        *route == Route::IncDec && instr.opcode() == OpCode::Inc
                    })
                    .collect();
                if incs.len() != 1
                    || body.iter().any(|(instr, _, route)| {
                        *route == Route::IncDec && instr.opcode() == OpCode::Dec
                    })
                {
                    continue;
                }
                let induction = incs[0].0.get_raw_operand_signed(0);
                // Head destination (e.g. loop bound immediate) must
                // not be rewritten in the body: backedges skip it.
                let head_dest = if body[0].0.num_operands() > 0 {
                    Some(body[0].0.get_raw_operand_signed(0))
                } else {
                    None
                };
                for (offset, (instr, _, route)) in body.iter().enumerate() {
                    for op in 0..instr.num_operands() {
                        if instr.get_raw_operand_signed(op) != induction {
                            continue;
                        }
                        let allowed = match route {
                            Route::IncDec => op == 0,
                            Route::Relational | Route::AddSub => op == 1 || op == 2,
                            _ => false,
                        };
                        if !allowed {
                            continue 'outer;
                        }
                    }
                    if offset > 0
                        && instr.num_operands() > 0
                        && head_dest == Some(instr.get_raw_operand_signed(0))
                        && matches!(
                            route,
                            Route::Mov
                                | Route::Immediate
                                | Route::Literal
                                | Route::Bitwise
                                | Route::BitNot
                                | Route::IncDec
                                | Route::AddSub
                                | Route::Mul
                                | Route::Relational
                        )
                    {
                        continue 'outer;
                    }
                }
                loop_contract = Some((head, backedge, (induction * 8) as i32, head_pc));
                break;
            }
        }
        // Fused compare-branch backedges skip the loop head, so
        // move the head charge onto the relational.
        if let Some((head, backedge, _, head_pc)) = loop_contract {
            for index in head..=backedge {
                if let Some(&(target_pc, _)) = fused_branch.get(&index)
                    && target_pc == head_pc
                {
                    let head_charge = budget_plan[head].0;
                    budget_plan[index].0 += head_charge;
                    budget_plan[index].1 += head_charge;
                }
            }
        }
        // Delayed double canonicalization: slots proven double keep
        // integral results in double encoding inside the proven
        // region, canonicalizing at escape points (helper calls,
        // heap stores, return, segment exits, equality/key ops).
        // A helper-free loop whose carried slots are only written
        // by numeric ops gets an entry guard converting SMI to
        // double encoding, so the fact survives the backedge.
        let double_delay = tier.is_none() && !collect_stats;
        let slot_of = |instr: &dyn Instruction, op: usize| -> Option<i32> {
            if op >= instr.num_operands() {
                return None;
            }
            i32::try_from(instr.get_raw_operand_signed(op).checked_mul(8)?).ok()
        };
        let is_double_constant = |instr: &dyn Instruction| -> bool {
            instr.opcode() == OpCode::LoadConstant
                && function.constant_table_ptr().is_some_and(|table| {
                    table
                        .get_constant(instr.get_raw_operand_unsigned(1))
                        .is_double()
                })
        };
        // (head index, backedge index, head pc, candidate slots)
        let mut double_loop: Option<(usize, usize, usize, Vec<i32>)> = None;
        if double_delay {
            'double_outer: for backedge in 0..instructions.len() {
                let (jump_instr, jump_pc, jump_route) = instructions[backedge];
                if jump_route != Route::Jump {
                    continue;
                }
                let Some(head_pc) = get_jump_offset(function, jump_instr)
                    .and_then(|delta| jump_pc.checked_add_signed(delta))
                else {
                    continue;
                };
                if head_pc >= jump_pc {
                    continue;
                }
                let Ok(head) = instructions.binary_search_by_key(&head_pc, |(_, p, _)| *p) else {
                    continue;
                };
                let body = &instructions[head..=backedge];
                if body.len() > 64
                    || body.iter().any(|(instr, _, route)| {
                        !matches!(
                            route,
                            Route::Mov
                                | Route::Immediate
                                | Route::Literal
                                | Route::Bitwise
                                | Route::BitNot
                                | Route::IncDec
                                | Route::AddSub
                                | Route::Mul
                                | Route::Relational
                                | Route::Branch
                                | Route::Jump
                                | Route::CheckEmpty
                        ) && !(matches!(route, Route::NumberBinary)
                            && matches!(instr.opcode(), OpCode::Div | OpCode::DivImm))
                            && !(matches!(route, Route::SlotAccess)
                                && instr.opcode() == OpCode::LoadConstant)
                    })
                {
                    continue;
                }
                // No entry into the body except the head guard:
                // no OSR inside, no jump into the body from
                // outside, no second edge to the head.
                if osr_entries.iter().any(|pc| *pc > head_pc && *pc <= jump_pc) {
                    continue;
                }
                for (index, (instr, pc, _)) in instructions.iter().enumerate() {
                    let Some(target) = get_jump_offset(function, *instr)
                        .and_then(|delta| pc.checked_add_signed(delta))
                    else {
                        continue;
                    };
                    if index == backedge {
                        continue;
                    }
                    if target == head_pc
                        || (target > head_pc
                            && target <= jump_pc
                            && !(head..=backedge).contains(&index))
                    {
                        continue 'double_outer;
                    }
                }
                // Candidate carried slots: read before written in
                // the body, written only by numeric ops (or a Mov
                // from a numeric/double-constant slot, or a double
                // constant load), read by a numeric/relational op.
                let mut numeric_dests: HashSet<i32> = Default::default();
                let mut const_dests: HashSet<i32> = Default::default();
                for (instr, _, route) in body {
                    if matches!(route, Route::AddSub | Route::Mul)
                        || (matches!(route, Route::NumberBinary)
                            && matches!(instr.opcode(), OpCode::Div | OpCode::DivImm))
                    {
                        if let Some(dest) = slot_of(*instr, 0) {
                            numeric_dests.insert(dest);
                        }
                    }
                    if is_double_constant(*instr)
                        && let Some(dest) = slot_of(*instr, 0)
                    {
                        const_dests.insert(dest);
                    }
                }
                let mut candidates: Vec<i32> = Vec::new();
                for &slot in &numeric_dests {
                    if loop_contract.is_some_and(|(_, _, induction, _)| induction == slot) {
                        continue;
                    }
                    let mut first_is_read = false;
                    let mut seen = false;
                    let mut numeric_read = false;
                    let mut numeric_write = false;
                    let mut writes_ok = true;
                    for (instr, _, route) in body {
                        let dest = slot_of(*instr, 0);
                        let is_write = dest == Some(slot)
                            && !matches!(
                                route,
                                Route::Branch | Route::Jump | Route::Relational | Route::CheckEmpty
                            );
                        if !seen {
                            // First occurrence decides carried vs temp.
                            let read_ops: &[usize] = match route {
                                Route::AddSub
                                | Route::Mul
                                | Route::Relational
                                | Route::NumberBinary => &[1, 2],
                                Route::Mov => &[1],
                                _ => &[],
                            };
                            if read_ops.iter().any(|&op| slot_of(*instr, op) == Some(slot)) {
                                first_is_read = true;
                                seen = true;
                            } else if is_write {
                                seen = true;
                            }
                        }
                        if matches!(route, Route::AddSub | Route::Mul | Route::Relational)
                            && [1, 2].iter().any(|&op| slot_of(*instr, op) == Some(slot))
                        {
                            numeric_read = true;
                        }
                        if is_write {
                            match route {
                                Route::AddSub | Route::Mul => numeric_write = true,
                                Route::NumberBinary
                                    if matches!(instr.opcode(), OpCode::Div | OpCode::DivImm) =>
                                {
                                    numeric_write = true;
                                }
                                Route::Mov => {
                                    let source = slot_of(*instr, 1);
                                    if !source.is_some_and(|source| {
                                        numeric_dests.contains(&source)
                                            || const_dests.contains(&source)
                                            || source == slot
                                    }) {
                                        writes_ok = false;
                                    }
                                }
                                Route::SlotAccess if is_double_constant(*instr) => {}
                                _ => writes_ok = false,
                            }
                        }
                    }
                    if first_is_read && numeric_read && numeric_write && writes_ok {
                        candidates.push(slot);
                    }
                }
                candidates.sort_unstable();
                if candidates.is_empty() || candidates.len() > 4 {
                    continue;
                }
                double_loop = Some((head, backedge, head_pc, candidates));
                break;
            }
        }
        // Slots that may hold a non-canonical double anywhere in
        // this function (fixpoint over producers, control flow
        // ignored). Cold exits canonicalize all of them; the
        // routine is safe on any slot contents.
        let mut noncanonical_global: Vec<i32> = Vec::new();
        if double_delay {
            let mut may_double: HashSet<i32> = Default::default();
            if let Some((_, _, _, candidates)) = &double_loop {
                may_double.extend(candidates.iter().copied());
            }
            loop {
                let mut changed = false;
                for (instr, _, route) in &instructions {
                    let dest = slot_of(*instr, 0);
                    let Some(dest) = dest else { continue };
                    let produces = is_double_constant(*instr)
                        || (matches!(route, Route::Mov)
                            && slot_of(*instr, 1)
                                .is_some_and(|source| may_double.contains(&source)))
                        || (matches!(route, Route::AddSub | Route::Mul)
                            && [1, 2].iter().any(|&op| {
                                slot_of(*instr, op).is_some_and(|s| may_double.contains(&s))
                            }))
                        || (matches!(route, Route::NumberBinary)
                            && matches!(instr.opcode(), OpCode::Div | OpCode::DivImm)
                            && slot_of(*instr, 1).is_some_and(|s| may_double.contains(&s)))
                        || (matches!(route, Route::IncDec) && may_double.contains(&dest));
                    if produces && may_double.insert(dest) {
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
            let mut set: HashSet<i32> = Default::default();
            if let Some((_, _, _, candidates)) = &double_loop {
                set.extend(candidates.iter().copied());
            }
            for (instr, _, route) in &instructions {
                let Some(dest) = slot_of(*instr, 0) else {
                    continue;
                };
                let delayed = (matches!(route, Route::AddSub | Route::Mul)
                    && [1, 2]
                        .iter()
                        .any(|&op| slot_of(*instr, op).is_some_and(|s| may_double.contains(&s))))
                    || (matches!(route, Route::NumberBinary)
                        && matches!(instr.opcode(), OpCode::Div | OpCode::DivImm)
                        && slot_of(*instr, 1).is_some_and(|s| may_double.contains(&s)))
                    || (matches!(route, Route::Mov)
                        && slot_of(*instr, 1).is_some_and(|s| may_double.contains(&s)))
                    || (matches!(route, Route::IncDec) && may_double.contains(&dest));
                if delayed {
                    set.insert(dest);
                }
            }
            noncanonical_global = set.into_iter().collect();
            noncanonical_global.sort_unstable();
        }
        let has_backward_jump = !loops.is_empty();
        let mut contract_body_label: Option<dynasmrt::DynamicLabel> = None;
        let mut double_body_label: Option<dynasmrt::DynamicLabel> = None;
        // Block-local known-type facts (lightweight LBBV): slots
        // proven SMI/bool by the immediately preceding straight-line
        // code skip their tag check. Facts are discarded at every
        // jump target and OSR entry (merge points), and a slot's
        // fact is dropped when an instruction writes it with an
        // unproven type. Frame slots stay authoritative, so a wrong
        // fact would be a miscompile -- producers below are only
        // operations whose result type is unconditional.
        let mut smi_known: HashSet<i32> = Default::default();
        let mut bool_known: HashSet<i32> = Default::default();
        // Slots holding a known immediate (LoadImmediate + LessThan
        // is the most frequent pair in compiled code): consumers
        // compare/operate against the immediate directly, the
        // supernode effect without a fused stencil.
        let mut imm_known: HashMap<i32, i32> = Default::default();
        // Same-block property-read CSE (garuby ivar-2 analogue):
        // (object slot, cache index) -> slot holding the value.
        // Only the most recent read is kept, because a miss helper
        // (getter) could mutate other properties; any helper,
        // store, or call clears it.
        let mut cse_reads: HashMap<(i32, usize), i32> = Default::default();
        let getter_plan = |pc: usize| {
            inline_plans
                .iter()
                .find(|(plan_pc, plan)| *plan_pc == pc && plan.via == PlanVia::Getter)
                .map(|(_, plan)| plan)
                .filter(|_| tier.is_none() && !collect_stats && id < 0xff_ffff)
        };
        // Slots proven to hold a double encoding (or canonical
        // NaN), possibly non-canonical; and slots currently holding
        // a delayed-canonicalization result in emission order.
        let mut double_known: HashSet<i32> = Default::default();
        // Slots holding a known double constant (bits), so numeric
        // consumers load the constant into XMM directly.
        let mut const_double_known: HashMap<i32, i64> = Default::default();
        let mut noncanonical: HashSet<i32> = Default::default();
        // Index of the instruction among all those of the function.
        let mut place = 0;
        for (index, &(instr, pc, route)) in instructions.iter().enumerate() {
            while all_instructions[place].1 < pc {
                place += 1;
            }
            let label = labels[&pc];
            if index == 0 || is_entered.contains(&pc) {
                smi_known.clear();
                bool_known.clear();
                imm_known.clear();
                cse_reads.clear();
                const_double_known.clear();
                // Inside a double loop the carried slots stay
                // double at every merge (entry guard + writes are
                // numeric-only by construction).
                double_known = match &double_loop {
                    Some((head, backedge, _, candidates))
                        if (*head..=*backedge).contains(&index) =>
                    {
                        candidates.iter().copied().collect()
                    }
                    _ => Default::default(),
                };
            }
            if !loops.is_empty() && osr_entries.binary_search(&pc).is_ok() {
                entries.push(EntrySite::new(pc, false, ops.offset().0));
            }
            if pc == 0 && function_entry {
                entries.push(EntrySite::new(pc, true, ops.offset().0));
            }
            let budget = ops.new_dynamic_label();
            let fallback = ops.new_dynamic_label();
            let unsupported = ops.new_dynamic_label();
            if index > 0
                && tier.is_none()
                && instructions[index - 1].1 == all_instructions[place - 1].1
                && ordinary_call(place - 1)
                && route != Route::Vm
            {
                match prefix(place) {
                    Prefix::Long => continuations.push((pc, ops.offset().0)),
                    Prefix::Linkable if direct_link => {
                        direct_continuations.push((pc, ops.offset().0))
                    }
                    _ => {}
                }
            }
            // Loop headers are aligned, so that the hot loop does not straddle fetch
            // windows.
            if loops.iter().any(|range| *range.start() == pc) {
                let pad = (16 - (ops.offset().0 % 16)) % 16;
                if pad > 0 {
                    ops.extend(std::iter::repeat_n(0x90, pad));
                }
            }
            let (charge, refund) = budget_plan[index];
            match charge {
                0 => dynasm!(ops ; =>label),
                1 => dynasm!(ops ; =>label ; dec edx ; js =>budget),
                n => dynasm!(ops ; =>label ; sub edx, n ; js =>budget),
            }
            let reg = |n: usize| -> Option<i32> {
                i32::try_from(instr.get_raw_operand_signed(n).checked_mul(8)?).ok()
            };
            let contract_slot = match loop_contract {
                Some((head, backedge, slot, _)) if (head..=backedge).contains(&index) => Some(slot),
                _ => None,
            };
            let codegen = if contract_slot.is_some() {
                Codegen::A
            } else {
                codegen
            };
            if let Some((head, _, slot, _)) = loop_contract
                && index == head
            {
                let body_label = ops.new_dynamic_label();
                contract_body_label = Some(body_label);
                let smi_tag = (Value::raw_smi(0).as_raw_bits() >> 48) as i32;
                dynasm!(ops ; mov r11, QWORD [rcx+slot] ; mov rax, r11
                    ; shr rax, BYTE 48 ; cmp eax, smi_tag ; jne =>fallback
                    ; =>body_label);
            }
            if let Some((head, _, _, candidates)) = &double_loop
                && index == *head
            {
                // Entry guard: carried slots must be numbers; SMI
                // converts to double encoding in place (the cold
                // exit canonicalizes back if a later slot fails).
                // Backedges jump to the body label, skipping this.
                let body_label = ops.new_dynamic_label();
                double_body_label = Some(body_label);
                for &slot in candidates {
                    let convert = ops.new_dynamic_label();
                    let next = ops.new_dynamic_label();
                    dynasm!(ops
                        ; mov rax, QWORD [rcx+slot]
                        ; mov r8, rax ; shr r8, BYTE 48
                        ; cmp r8d, 0x8001 ; je =>convert
                        ; test r8d, r8d ; jz =>fallback
                        ; cmp r8d, 0x8002 ; jb =>next
                        ; cmp r8d, 0x8006 ; jbe =>fallback
                        ; jmp =>next
                        ; =>convert ; movsxd rax, eax ; cvtsi2sd xmm0, rax
                        ; movq rax, xmm0 ; not rax
                        ; mov QWORD [rcx+slot], rax
                        ; =>next);
                }
                dynasm!(ops ; =>body_label);
            }
            let tag = Value::raw_smi(0).as_raw_bits() as i64;
            let smi_tag = (Value::raw_smi(0).as_raw_bits() >> 48) as i32;
            // Load a SMI into $reg (payload in its low 32 bits), branching
            // to $miss for non-SMI. RAX is the tag-check scratch.
            macro_rules! load_smi {
                ($offset:expr, $reg:ident) => { load_smi!($offset, $reg, fallback); };
                ($offset:expr, $reg:ident, $miss:ident) => {{
                    let offset = $offset;
                    if smi_known.contains(&offset) {
                        dynasm!(ops ; mov $reg, QWORD [rcx + offset]);
                    } else {
                        dynasm!(ops
                        ; mov $reg, QWORD [rcx + offset]
                        ; mov rax, $reg
                        ; shr rax, BYTE 48
                        ; cmp eax, smi_tag
                        ; jne =>$miss
                        );
                    }
                }}; }
            let numeric_slow = if matches!(route, Route::AddSub | Route::Mul | Route::Relational) {
                ops.new_dynamic_label()
            } else {
                fallback
            };
            // Numeric miss resume (see ColdBlock::NumericMiss).
            // Excluded inside the SMI loop contract and the double
            // loop: the helper can run JS (valueOf) and store a
            // non-number result, which would break the register /
            // double facts those contracts carry across the
            // backedge. Stats mode keeps the guard exit so exit
            // profiles stay comparable.
            let numeric_miss = if tier.is_none()
                && !collect_stats
                && matches!(
                    route,
                    Route::AddSub
                        | Route::Mul
                        | Route::Relational
                        | Route::NumberBinary
                        | Route::Compare
                        | Route::StrictCompare
                )
                && !loop_contract
                    .is_some_and(|(head, backedge, _, _)| (head..=backedge).contains(&index))
                && !double_loop
                    .as_ref()
                    .is_some_and(|(head, backedge, _, _)| (*head..=*backedge).contains(&index))
                && instructions
                    .get(index + 1)
                    .is_some_and(|(instr, pc, route)| can_resume_at(*instr, *pc, *route))
            {
                Some(ops.new_dynamic_label())
            } else {
                None
            };
            let miss_target = numeric_miss.unwrap_or(fallback);
            // Exit after a helper that finished this instruction but
            // collected (status 2, see jit_bridge::jit_done_status).
            // Created by the paths that call such a helper.
            let mut collected: Option<dynasmrt::DynamicLabel> = None;
            macro_rules! collected {
                () => {
                    *collected.get_or_insert_with(|| ops.new_dynamic_label())
                };
            }
            // Slots that every merge of the loop takes for doubles. A write has to
            // store a double even if its operands are not known to be doubles.
            let must_double = |slot: i32| {
                double_delay
                    && double_loop
                        .as_ref()
                        .is_some_and(|(head, backedge, _, slots)| {
                            (*head..=*backedge).contains(&index) && slots.contains(&slot)
                        })
            };
            // Delayed-canonicalization escape points: anything that
            // can run a helper/JS, store to the heap, compare for
            // equality, or leave the segment sees canonical slots.
            // With a backward jump, a slot made non-canonical later
            // in emission order can reach an earlier escape on the
            // next iteration, so canonicalize the global set.
            if double_delay && !noncanonical_global.is_empty() {
                let escape = match route {
                    Route::Call
                    | Route::GeneralCall
                    | Route::Effectful
                    | Route::Store
                    | Route::DenseStore
                    | Route::Compare
                    | Route::StrictCompare
                    | Route::LogNot
                    | Route::Numeric
                    | Route::Return
                    | Route::Raise
                    | Route::Suspend
                    | Route::Vm => true,
                    Route::SlotAccess => {
                        !matches!(instr.opcode(), OpCode::LoadConstant | OpCode::LoadFromScope)
                    }
                    Route::ScopeOp => instr.opcode() != OpCode::PopScope,
                    Route::NumberBinary => !matches!(instr.opcode(), OpCode::Div | OpCode::DivImm),
                    _ => false,
                };
                if escape {
                    if has_backward_jump {
                        emit_canonicalize_slots(&mut ops, &noncanonical_global);
                    } else {
                        let mut slots: Vec<i32> = noncanonical.iter().copied().collect();
                        slots.sort_unstable();
                        emit_canonicalize_slots(&mut ops, &slots);
                    }
                    noncanonical.clear();
                } else if matches!(route, Route::Branch | Route::TruthinessBranch)
                    && let Some(condition) = reg(0)
                    && noncanonical_global.contains(&condition)
                    // The loop relies on its double slots staying doubles, which
                    // these branches (on nullish and booleans) can read as is.
                    && !(route == Route::Branch && must_double(condition))
                {
                    // Truthiness of NaN/+-0 needs the canonical form.
                    emit_canonicalize_slots(&mut ops, &[condition]);
                    noncanonical.remove(&condition);
                    double_known.remove(&condition);
                }
            }
            match route {
                Route::CheckEmpty => {
                    let slot = reg(0)?;
                    dynasm!(ops ; mov rax, QWORD [rcx+slot] ; shr rax, BYTE 48
                        ; cmp eax, 0x8005);
                    if instr.opcode() == OpCode::CheckSuperAlreadyCalled {
                        dynasm!(ops ; jne =>fallback);
                    } else {
                        dynasm!(ops ; je =>fallback);
                    }
                }
                Route::ScopeOp => {
                    if instr.opcode() == OpCode::PopScope && tier.is_none() {
                        let parent_off = crate::runtime::scope::SCOPE_PARENT_OFFSET as i32;
                        dynasm!(ops ; mov rax, QWORD [rcx+24]
                            ; mov rax, QWORD [rax+parent_off]
                            ; mov QWORD [rcx+24], rax);
                    } else if instr.opcode() == OpCode::TypeOf && tier.is_none() {
                        let dest = reg(0)?;
                        let source = reg(1)?;
                        let helper = jit_bridge::jit_type_or_super as *const () as i64;
                        let ic_id = if id < 0xff_ffff { id } else { 0xff_ffff };
                        let packed = (((ic_id + 1) << 21) | ((pc as u64) << 1)) as i64;
                        if !collect_stats && ic_id != 0xff_ffff {
                            let slow = ops.new_dynamic_label();
                            let done = ops.new_dynamic_label();
                            let pointer = ops.new_dynamic_label();
                            let class_done = ops.new_dynamic_label();
                            let slot = jit_bridge::ic_slot(id, pc) as i32;
                            let entry_off = slot * 40;
                            let table_off = jit_bridge::ic_table_offset();
                            let key = ((id << 32) | pc as u64) as i64;
                            dynasm!(ops
                            ; mov rax, QWORD [rcx+source]
                            ; mov r8, rax ; shr r8, BYTE 48
                            ; test r8d, r8d ; jz =>pointer
                            ; cmp r8d, 0x8001 ; je >class_smi
                            ; cmp r8d, 0x8003 ; je >class_bool
                            ; cmp r8d, 0x8004 ; je >class_null
                            ; cmp r8d, 0x8006 ; je >class_undefined
                            ; mov r8d, 5 ; jmp =>class_done
                            ; class_smi: ; mov r8d, 1 ; jmp =>class_done
                            ; class_bool: ; mov r8d, 2 ; jmp =>class_done
                            ; class_null: ; mov r8d, 3 ; jmp =>class_done
                            ; class_undefined: ; mov r8d, 4 ; jmp =>class_done
                            ; =>pointer ; mov r8, QWORD [rax]
                            ; movzx r8d, BYTE [r8+16] ; add r8d, 16
                            ; =>class_done
                            ; mov r9, QWORD [rsp+32] ; mov r9, QWORD [r9+table_off]
                            ; mov r10, QWORD key
                            ; cmp QWORD [r9+entry_off], r10 ; jne =>slow
                            ; test DWORD [r9+entry_off+32], 0x200000 ; jz =>slow
                            ; cmp QWORD [r9+entry_off+8], r8 ; jne =>slow
                            ; mov rax, QWORD [r9+entry_off+16]
                            ; mov QWORD [rcx+dest], rax ; jmp =>done
                            ; =>slow
                            ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                            ; mov rcx, QWORD [rsp+32] ; mov edx, dest
                            ; mov r8d, source ; mov r9, QWORD packed
                            );
                            call_helper!(helper);
                            dynasm!(ops
                                ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                                ; test eax, eax ; jz =>fallback
                                ; =>done);
                        } else {
                            dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                            ; mov rcx, QWORD [rsp+32] ; mov edx, dest
                            ; mov r8d, source ; mov r9, QWORD packed
                            );
                            call_helper!(helper);
                            dynasm!(ops
                                ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                                ; test eax, eax ; jz =>fallback);
                        }
                    } else if instr.opcode() == OpCode::CheckIteratorResultObject && tier.is_none()
                    {
                        // is_object: pointer tag and IS_OBJECT shape flag
                        // (Shape flags byte at +17, bit 0).
                        let source = reg(0)?;
                        dynasm!(ops ; mov rax, QWORD [rcx+source]
                            ; mov r8, rax ; shr r8, BYTE 48
                            ; test r8d, r8d ; jnz =>fallback
                            ; mov r8, QWORD [rax]
                            ; test BYTE [r8+17], BYTE 1 ; jz =>fallback);
                    } else {
                        let (a, b, c, helper) = match instr.opcode() {
                            OpCode::LoadFromModule | OpCode::StoreToModule => (
                                reg(0)?,
                                u32::try_from(instr.get_raw_operand_unsigned(1)).ok()? as i32,
                                u32::try_from(instr.get_raw_operand_unsigned(2)).ok()? as i32,
                                if instr.opcode() == OpCode::LoadFromModule {
                                    jit_bridge::jit_load_module as *const () as i64
                                } else {
                                    jit_bridge::jit_store_module as *const () as i64
                                },
                            ),
                            OpCode::PopScope => {
                                (0, 0, 0, jit_bridge::jit_pop_scope as *const () as i64)
                            }
                            OpCode::TypeOf => (
                                reg(0)?,
                                reg(1)?,
                                // operation=0, code-id field zero (fill disabled)
                                0,
                                jit_bridge::jit_type_or_super as *const () as i64,
                            ),
                            OpCode::GetSuperConstructor => (
                                reg(0)?,
                                reg(1)?,
                                // operation=1, code-id field zero (fill disabled)
                                1,
                                jit_bridge::jit_type_or_super as *const () as i64,
                            ),
                            OpCode::CheckIteratorResultObject => (
                                reg(0)?,
                                0,
                                0,
                                jit_bridge::jit_check_iterator_object as *const () as i64,
                            ),
                            _ => unreachable!(),
                        };
                        if codegen == Codegen::C {
                            stencil_count += 1;
                            relocations.push((ops.offset().0 as u32 + 33, helper));
                            c_read(&mut ops, a, b, c, helper, fallback);
                        } else {
                            dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                            ; mov rcx, QWORD [rsp+32] ; mov edx, a ; mov r8d, b ; mov r9d, c
                            );
                            call_helper!(helper);
                            dynasm!(ops
                            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                            ; test eax, eax ; jz =>fallback);
                        }
                    }
                }
                Route::SlotAccess => {
                    let dest = reg(0)?;
                    let cse_source = if instr.opcode() == OpCode::GetNamedProperty
                        && tier.is_none()
                        && !collect_stats
                    {
                        reg(1).and_then(|object| {
                            cse_reads
                                .get(&(object, instr.get_raw_operand_unsigned(3)))
                                .copied()
                        })
                    } else {
                        None
                    };
                    if let Some(source) = cse_source {
                        if source != dest {
                            dynasm!(ops ; mov rax, QWORD [rcx+source]
                                ; mov QWORD [rcx+dest], rax);
                        }
                    } else if instr.opcode() == OpCode::GetNamedProperty {
                        let object = reg(1)?;
                        if let Some(plan) = getter_plan(pc)
                            && let Some((_, successor_pc, _)) = instructions.get(index + 1)
                            && let Some(successor) = labels.get(successor_pc)
                        {
                            emit_getter_plan(
                                &mut ops,
                                plan,
                                id,
                                pc,
                                dest,
                                object,
                                None,
                                *successor,
                                &mut patch_sites,
                            );
                        }
                        let cache_index = instr.get_raw_operand_unsigned(3);
                        let helper = read_helper as *const () as i64;
                        let read_miss = ops.new_dynamic_label();
                        // Packed helper argument: cache index | pc | code id.
                        // The code id keys the inline cache; 0xffffff
                        // disables filling when it cannot be represented.
                        let ic_id = if id < 0xff_ffff && cache_index < (1 << 20) {
                            id
                        } else {
                            0xff_ffff
                        };
                        let packed = (cache_index as u64) | ((pc as u64) << 20) | (ic_id << 40);
                        let packed = packed as i64;
                        if tier.is_none() && !collect_stats && ic_id != 0xff_ffff {
                            // Only the shape seen first is checked here, others the
                            // interpreter knows in a cold block, and the rest in code
                            // shared by all sites. If it knows none, the shape immediate and load displacement
                            // start zeroed (always miss) and are patched through the
                            // arena RW alias on the first own-inline IC fill.
                            let slow = ops.new_dynamic_label();
                            let done = ops.new_dynamic_label();
                            let collected = collected!();
                            dynasm!(ops
                                ; mov rax, QWORD [rcx+object]
                                ; mov r8, rax ; shr r8, BYTE 48);
                            let table = ops.new_dynamic_label();
                            let mut known = if persistent_cache::enabled() {
                                vec![]
                            } else {
                                known_reads(function, cache_index)
                            }
                            .into_iter();
                            let patch = if let Some(first) = known.next() {
                                dynasm!(ops ; jnz =>table);
                                emit_known_read(&mut ops, first, slow, &mut patch_sites);
                                None
                            } else {
                                let jne1 = ops.offset().0 as u32 + 2;
                                dynasm!(ops
                                    ; jnz =>slow
                                    ; mov r10, QWORD 0);
                                let shape_off = (ops.offset().0 - 8) as u32;
                                dynasm!(ops ; cmp QWORD [rax], r10);
                                let jne2 = ops.offset().0 as u32 + 2;
                                dynasm!(ops
                                    ; jne =>slow
                                    ; mov rax, QWORD [rax+256]);
                                let disp_off = (ops.offset().0 - 4) as u32;
                                Some((pc, shape_off, disp_off, jne1, jne2))
                            };
                            dynasm!(ops
                                ; mov QWORD [rcx+dest], rax
                                ; =>done);
                            let name_index = instr.get_raw_operand_unsigned(2) as i32;
                            let data_off =
                                crate::runtime::bytecode::constant_table::CONSTANT_TABLE_DATA_OFFSET
                                    as i32;
                            // Eight-way cache: aligned slot group.
                            let slot = (jit_bridge::ic_slot(id, pc) & !7) as i32;
                            cold.push(ColdBlock::GetNamed {
                                slow,
                                others: known.collect(),
                                getters: match (chain_settled, instructions.get(index + 1)) {
                                    (Some(settled), Some((_, successor_pc, _)))
                                        if !persistent_cache::enabled() =>
                                    {
                                        has_chain_sites = true;
                                        known_getters(function, cache_index)
                                            .into_iter()
                                            .map(|read| {
                                                (
                                                    read,
                                                    settled(pc),
                                                    bytes.as_ptr().addr() + successor_pc,
                                                    labels[successor_pc],
                                                )
                                            })
                                            .collect()
                                    }
                                    _ => vec![],
                                },
                                refund,
                                table,
                                miss: read_miss,
                                collected,
                                done,
                                patch,
                                site: NamedSite {
                                    first: dest,
                                    second: object,
                                    entry: slot * 40,
                                    name: name_index * 8 + data_off,
                                    key: (id << 32) | pc as u64,
                                    packed: packed as u64,
                                    mega: (pc as u64) | (id << 20),
                                },
                            });
                        } else {
                            dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                            ; mov rcx, QWORD [rsp+32] ; mov edx, dest ; mov r8d, object
                            ; mov r9, QWORD packed
                            );
                            call_helper!(helper);
                            dynasm!(ops
                                ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                                ; test eax, eax ; jz =>read_miss);
                        }
                        // Accessors and the like. Leaving here would interpret the rest of
                        // the function as well.
                        match instructions.get(index + 1) {
                            Some((successor, successor_pc, successor_route))
                                if tier.is_none()
                                    && !collect_stats
                                    && can_resume_at(
                                        *successor,
                                        *successor_pc,
                                        *successor_route,
                                    ) =>
                            {
                                cold.push(ColdBlock::NumericMiss {
                                    label: read_miss,
                                    pc,
                                    refund,
                                    successor: labels[successor_pc],
                                    after_pc: i32::try_from(*successor_pc).ok()?,
                                });
                            }
                            _ => exits.push(Exit { label: read_miss, kind: 4, pc, refund }),
                        }
                    } else if matches!(
                        instr.opcode(),
                        OpCode::LoadGlobal | OpCode::LoadGlobalOrUnresolved
                    ) && tier.is_none()
                    {
                        let cache_index = instr.get_raw_operand_unsigned(2);
                        let helper = global_helper as *const () as i64;
                        let read_miss = ops.new_dynamic_label();
                        let ic_id = if id < 0xff_ffff && cache_index < (1 << 20) {
                            id
                        } else {
                            0xff_ffff
                        };
                        let packed =
                            ((cache_index as u64) | ((pc as u64) << 20) | (ic_id << 40)) as i64;
                        if !collect_stats && ic_id != 0xff_ffff {
                            let slow = ops.new_dynamic_label();
                            let done = ops.new_dynamic_label();
                            let slot = jit_bridge::ic_slot(id, pc) as i32;
                            let entry_off = slot * 40;
                            let table_off = jit_bridge::ic_table_offset();
                            let key = ((id << 32) | pc as u64) as i64;
                            let value_off =
                                crate::runtime::global_object::GLOBAL_PROPERTY_VALUE_OFFSET as i32;
                            let flags_off =
                                crate::runtime::global_object::GLOBAL_PROPERTY_FLAGS_OFFSET as i32;
                            let valid_off =
                                crate::runtime::global_object::GLOBAL_PROPERTY_VALID_OFFSET as i32;
                            // Global property pointer repatching:
                            // imm64 starts null (miss), patched to
                            // the GlobalProperty address on fill.
                            {
                                let patched_miss = ops.new_dynamic_label();
                                dynasm!(ops ; mov rax, QWORD 0);
                                let shape_off = (ops.offset().0 - 8) as u32;
                                dynasm!(ops ; test rax, rax);
                                let jne1 = ops.offset().0 as u32 + 2;
                                dynasm!(ops
                                    ; jz =>slow
                                    ; cmp BYTE [rax+valid_off], BYTE 0);
                                let jne2 = ops.offset().0 as u32 + 2;
                                dynasm!(ops
                                    ; je =>slow
                                    ; test BYTE [rax+flags_off], BYTE 8
                                    ; jnz =>patched_miss
                                    ; mov rax, QWORD [rax+value_off]
                                    ; mov QWORD [rcx+dest], rax ; jmp =>done
                                    ; =>patched_miss);
                                let ic_entry = ops.offset().0 as u32;
                                patch_sites.push((pc, shape_off, 0, jne1, jne2, ic_entry));
                            }
                            dynasm!(ops
                            ; mov r9, QWORD [rsp+32] ; mov r9, QWORD [r9+table_off]
                            ; mov r10, QWORD key
                            ; cmp QWORD [r9+entry_off], r10 ; jne =>slow
                            ; test DWORD [r9+entry_off+32], 0x80000 ; jz =>slow
                            ; mov rax, QWORD [r9+entry_off+16]
                            ; cmp BYTE [rax+valid_off], BYTE 0 ; je =>slow
                            ; test BYTE [rax+flags_off], BYTE 8 ; jnz =>slow
                            ; mov rax, QWORD [rax+value_off]
                            ; mov QWORD [rcx+dest], rax ; jmp =>done
                            ; =>slow
                            ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                            ; mov rcx, QWORD [rsp+32] ; mov edx, dest
                            ; mov r8, QWORD packed ; xor r9d, r9d
                            );
                            call_helper!(helper);
                            dynasm!(ops
                                ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                                ; test eax, eax ; jz =>read_miss
                                ; =>done);
                        } else {
                            dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                            ; mov rcx, QWORD [rsp+32] ; mov edx, dest
                            ; mov r8, QWORD packed ; xor r9d, r9d
                            );
                            call_helper!(helper);
                            dynasm!(ops
                                ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                                ; test eax, eax ; jz =>read_miss);
                        }
                        exits.push(Exit { label: read_miss, kind: 4, pc, refund });
                    } else if matches!(
                        instr.opcode(),
                        OpCode::LoadFromScope | OpCode::StoreToScope | OpCode::LoadConstant
                    ) && tier.is_none()
                    {
                        // Inline scope/constant access. Frame layout:
                        // scope at +24, constant table at +32. Scope slot
                        // data and constant data offsets are exported by
                        // their defining modules.
                        match instr.opcode() {
                            OpCode::LoadConstant => {
                                let index = instr.get_raw_operand_unsigned(1) as i32;
                                let data_off =
                                    crate::runtime::bytecode::constant_table::CONSTANT_TABLE_DATA_OFFSET
                                        as i32;
                                dynasm!(ops ; mov rax, QWORD [rcx+32]
                                    ; mov rax, QWORD [rax+index*8+data_off]
                                    ; mov QWORD [rcx+dest], rax);
                            }
                            OpCode::LoadFromScope => {
                                let index = instr.get_raw_operand_unsigned(1) as i32;
                                let depth = instr.get_raw_operand_unsigned(2);
                                let parent_off = crate::runtime::scope::SCOPE_PARENT_OFFSET as i32;
                                let data_off =
                                    crate::runtime::scope::SCOPE_SLOTS_DATA_OFFSET as i32;
                                dynasm!(ops ; mov rax, QWORD [rcx+24]);
                                for _ in 0..depth {
                                    dynasm!(ops ; mov rax, QWORD [rax+parent_off]);
                                }
                                dynasm!(ops ; mov rax, QWORD [rax+index*8+data_off]
                                    ; mov QWORD [rcx+dest], rax);
                            }
                            _ => {
                                // StoreToScope: dest operand is the source
                                // register in this route's encoding.
                                let index = instr.get_raw_operand_unsigned(1) as i32;
                                let depth = instr.get_raw_operand_unsigned(2);
                                let parent_off = crate::runtime::scope::SCOPE_PARENT_OFFSET as i32;
                                let data_off =
                                    crate::runtime::scope::SCOPE_SLOTS_DATA_OFFSET as i32;
                                dynasm!(ops ; mov rax, QWORD [rcx+24]);
                                for _ in 0..depth {
                                    dynasm!(ops ; mov rax, QWORD [rax+parent_off]);
                                }
                                dynasm!(ops ; mov r8, QWORD [rcx+dest]
                                    ; mov QWORD [rax+index*8+data_off], r8);
                            }
                        }
                    } else if instr.opcode() == OpCode::GetProperty
                        && tier.is_none()
                        && !collect_stats
                    {
                        // Inline dense array element read. Layouts:
                        // ObjectValue shape@0, array_properties@16;
                        // Shape kind@16 (repr(C), HeapItemKind u8);
                        // DenseArrayProperties shape@0, len@8, data@24
                        // (InlineArray len@16). Holes (empty) and every
                        // other case take the helper.
                        let object = reg(1)?;
                        let key = reg(2)?;
                        let helper = index_helper as *const () as i64;
                        let read_miss = ops.new_dynamic_label();
                        let slow = ops.new_dynamic_label();
                        let done = ops.new_dynamic_label();
                        let array_kind = crate::runtime::HeapItemKind::ArrayObject as i8;
                        let dense_kind = crate::runtime::HeapItemKind::DenseArrayProperties as i8;
                        let string_kind = crate::runtime::HeapItemKind::StringValue as i8;
                        let empty_bits = Value::empty().as_raw_bits() as i64;
                        let string_path = ops.new_dynamic_label();
                        let two_byte = ops.new_dynamic_label();
                        let len_off = crate::runtime::string_value::STRING_LEN_OFFSET as i32;
                        let kind_off = crate::runtime::string_value::STRING_KIND_OFFSET as i32;
                        let data_off = crate::runtime::string_value::FLAT_STRING_DATA_OFFSET as i32;
                        let one_byte = crate::runtime::string_value::STRING_KIND_ONE_BYTE as i8;
                        let two_byte_kind =
                            crate::runtime::string_value::STRING_KIND_TWO_BYTE as i8;
                        let units_off = jit_bridge::string_units_offset();
                        let not_array = ops.new_dynamic_label();
                        let typed = *typed_get.get_or_insert_with(|| ops.new_dynamic_label());
                        dynasm!(ops
                        ; mov rax, QWORD [rcx+object]
                        ; mov r8, rax ; shr r8, BYTE 48
                        ; test r8d, r8d ; jnz =>slow
                        ; mov r8, QWORD [rax]
                        ; cmp BYTE [r8+16], string_kind ; je =>string_path
                        ; cmp BYTE [r8+16], array_kind ; jne =>not_array
                        ; mov r9, QWORD [rcx+key]
                        ; mov r11, r9 ; shr r11, BYTE 48
                        ; cmp r11d, smi_tag ; jne =>slow
                        ; test r9d, r9d ; js =>slow
                        ; mov r9d, r9d
                        ; mov r10, QWORD [rax+16]
                        ; mov r11, QWORD [r10]
                        ; cmp BYTE [r11+16], dense_kind ; jne =>slow
                        ; cmp r9d, DWORD [r10+8] ; jae =>slow
                        ; mov rax, QWORD [r10+r9*8+24]
                        ; mov r11, QWORD empty_bits
                        ; cmp rax, r11 ; je =>slow
                        ; mov QWORD [rcx+dest], rax ; jmp =>done
                        ; =>not_array
                        ; mov r9, QWORD [rcx+key]
                        ; call =>typed ; jc =>slow
                        ; mov QWORD [rcx+dest], rax ; jmp =>done
                        ; =>string_path
                        ; mov r9, QWORD [rcx+key]
                        ; mov r11, r9 ; shr r11, BYTE 48
                        ; cmp r11d, smi_tag ; jne =>slow
                        ; test r9d, r9d ; js =>slow
                        ; mov r9d, r9d
                        ; cmp r9d, DWORD [rax+len_off] ; jae =>slow
                        ; cmp BYTE [rax+kind_off], one_byte ; jne =>two_byte
                        ; movzx eax, BYTE [rax+r9+data_off]
                        ; jmp >unit_done
                        ; =>two_byte
                        ; cmp BYTE [rax+kind_off], two_byte_kind ; jne =>slow
                        ; movzx eax, WORD [rax+r9*2+data_off]
                        ; unit_done:
                        ; cmp eax, 256 ; jae =>slow
                        ; mov r9, QWORD [rsp+32]
                        ; mov rax, QWORD [r9+rax*8+units_off]
                        ; test rax, rax ; jz =>slow
                        ; mov QWORD [rcx+dest], rax ; jmp =>done
                        ; =>slow
                        ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                        ; mov rcx, QWORD [rsp+32] ; mov edx, dest
                        ; mov r8d, object ; mov r9d, key
                        );
                        call_helper!(helper);
                        let collected = collected!();
                        dynasm!(ops
                            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                            ; cmp eax, BYTE 1 ; jb =>read_miss ; ja =>collected
                            ; =>done);
                        // Helper miss (getter, proto accessor, coercion,
                        // ...): execute the single bytecode via the
                        // effectful helper and resume, instead of
                        // exiting the segment every iteration. Same
                        // exclusions as numeric miss resume.
                        if !loop_contract.is_some_and(|(head, backedge, _, _)| {
                            (head..=backedge).contains(&index)
                        }) && !double_loop.as_ref().is_some_and(|(head, backedge, _, _)| {
                            (*head..=*backedge).contains(&index)
                        }) && instructions
                            .get(index + 1)
                            .is_some_and(|(instr, pc, route)| can_resume_at(*instr, *pc, *route))
                        {
                            let successor_pc = instructions[index + 1].1;
                            cold.push(ColdBlock::NumericMiss {
                                label: read_miss,
                                pc,
                                refund,
                                successor: labels[&successor_pc],
                                after_pc: i32::try_from(successor_pc).ok()?,
                            });
                        } else {
                            exits.push(Exit { label: read_miss, kind: 4, pc, refund });
                        }
                    } else {
                        let (object, key, helper) = match instr.opcode() {
                            OpCode::GetProperty => {
                                (reg(1)?, reg(2)?, index_helper as *const () as i64)
                            }
                            OpCode::LoadFromScope => (
                                u32::try_from(instr.get_raw_operand_unsigned(1)).ok()? as i32,
                                u32::try_from(instr.get_raw_operand_unsigned(2)).ok()? as i32,
                                scope_helper as *const () as i64,
                            ),
                            OpCode::StoreToScope => (
                                u32::try_from(instr.get_raw_operand_unsigned(1)).ok()? as i32,
                                u32::try_from(instr.get_raw_operand_unsigned(2)).ok()? as i32,
                                store_scope_helper as *const () as i64,
                            ),
                            OpCode::LoadConstant => (
                                u32::try_from(instr.get_raw_operand_unsigned(1)).ok()? as i32,
                                0,
                                constant_helper as *const () as i64,
                            ),
                            OpCode::LoadGlobal | OpCode::LoadGlobalOrUnresolved => (
                                u32::try_from(instr.get_raw_operand_unsigned(2)).ok()? as i32,
                                0,
                                global_helper as *const () as i64,
                            ),
                            _ => unreachable!(),
                        };
                        let read_miss = ops.new_dynamic_label();
                        match codegen {
                            Codegen::A => {
                                dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                                ; mov rcx, QWORD [rsp+32] ; mov edx, dest ; mov r8d, object ; mov r9d, key
                                );
                                call_helper!(helper);
                                dynasm!(ops
                                ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48] ; test eax, eax)
                            }
                            Codegen::B => {
                                stencil_count += 1;
                                relocations.push((ops.offset().0 as u32 + 33, helper));
                                stencil(
                                    &mut ops,
                                    B_READ_CALL,
                                    &[
                                        (15, &dest.to_le_bytes()),
                                        (21, &object.to_le_bytes()),
                                        (27, &key.to_le_bytes()),
                                        (33, &helper.to_le_bytes()),
                                    ],
                                );
                            }
                            Codegen::C => {
                                stencil_count += 1;
                                relocations.push((ops.offset().0 as u32 + 33, helper));
                                c_read(&mut ops, dest, object, key, helper, read_miss);
                            }
                        }
                        if codegen != Codegen::C {
                            dynasm!(ops ; jz =>read_miss);
                        }
                        if instr.opcode() == OpCode::GetProperty {
                            let collected = collected!();
                            dynasm!(ops ; cmp eax, BYTE 1 ; ja =>collected);
                        }
                        exits.push(Exit { label: read_miss, kind: 4, pc, refund });
                    }
                }
                Route::Compare | Route::StrictCompare => {
                    let dest = reg(0)?;
                    let operands = ((reg(2)? as u32 as u64) << 32 | reg(1)? as u32 as u64) as i64;
                    let negate = i32::from(matches!(
                        instr.opcode(),
                        OpCode::LooseNotEqual | OpCode::StrictNotEqual
                    ));
                    let helper = if route == Route::StrictCompare {
                        strict_compare_helper
                    } else {
                        compare_helper
                    } as *const () as i64;
                    if route == Route::StrictCompare
                        || tier.is_none()
                        || tier == Some(crate::common::options::JitReadTier::MethodSmiCompare)
                    {
                        let slow = ops.new_dynamic_label();
                        let l = reg(1)?;
                        let r = reg(2)?;
                        if let Some(&imm) = imm_known.get(&r) {
                            load_smi!(l, r9, slow);
                            dynasm!(ops ; cmp r9d, imm);
                        } else if codegen == Codegen::C {
                            stencil_count += 1;
                            c_compare_load(&mut ops, l, r, smi_tag, slow);
                            dynasm!(ops ; cmp r9d, r10d);
                        } else {
                            load_smi!(l, r9, slow);
                            load_smi!(r, r10, slow);
                            dynasm!(ops ; cmp r9d, r10d);
                        }
                        if negate == 0 {
                            dynasm!(ops ; sete r9b);
                        } else {
                            dynasm!(ops ; setne r9b);
                        }
                        let false_bits = Value::bool(false).as_raw_bits() as i64;
                        dynasm!(ops ; movzx r9d, r9b ; mov rax, QWORD false_bits
                            ; or rax, r9 ; mov QWORD [rcx+dest], rax);
                        cold.push(ColdBlock::CompareSlow {
                            label: slow,
                            fallback: miss_target,
                            dest,
                            lhs: reg(1)?,
                            rhs: reg(2)?,
                            operands,
                            negate,
                            helper,
                            after: instructions
                                .get(index + 1)
                                .map(|(_, next_pc, _)| labels[next_pc]),
                        });
                    } else {
                        dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                        ; mov rcx, QWORD [rsp+32] ; mov edx, dest ; mov r8, QWORD operands ; mov r9d, negate
                        );
                        call_helper!(helper);
                        dynasm!(ops
                            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                            ; test eax, eax ; jz =>fallback);
                    }
                }
                Route::Return | Route::Raise | Route::Suspend => {
                    let kind = match route {
                        Route::Return => JitExitKind::Return,
                        Route::Raise => JitExitKind::Raise,
                        Route::Suspend => JitExitKind::Suspend,
                        _ => unreachable!(),
                    };
                    if route == Route::Return && chain_entry {
                        let unchained = ops.new_dynamic_label();
                        chain::emit_return(&mut ops, reg(0)?, unchained);
                        pool_patches.push((ops.offset().0 + 2, pool_index!(shared.chain_return)));
                        ops.extend([0xff, 0x25, 0, 0, 0, 0]);
                        dynasm!(ops ; =>unchained);
                    }
                    let result = ((kind as u64) << 32 | pc as u64) as i64;
                    dynasm!(ops ; mov rax, QWORD result);
                    if direct_link && route == Route::Return {
                        dynasm!(ops ; jmp =>direct_link_stub);
                    } else {
                        dynasm!(ops ; jmp >exit);
                    }
                }
                Route::Call | Route::GeneralCall | Route::Effectful => {
                    if instr.opcode() == OpCode::CallWithReceiver
                        && tier.is_none()
                        && !collect_stats
                        && let Some((_, fusion)) =
                            fusion_plans.iter().find(|(plan_pc, _)| *plan_pc == pc)
                        && let Some((_, successor_pc, _)) = instructions.get(index + 1)
                        && let Some(successor) = labels.get(successor_pc)
                    {
                        // Callback fusion driver; miss falls through
                        // to the ordinary call emission below.
                        emit_fusion(
                            &mut ops,
                            fusion,
                            pc,
                            reg(0)?,
                            reg(1)?,
                            reg(2)?,
                            reg(3)?,
                            instr.get_raw_operand_unsigned(4),
                            *successor,
                            i32::try_from(*successor_pc).ok()?,
                            &mut patch_sites,
                        );
                    }
                    if matches!(instr.opcode(), OpCode::Call | OpCode::CallWithReceiver)
                        && tier.is_none()
                        && !collect_stats
                        && let Some((_, plan)) =
                            inline_plans.iter().find(|(plan_pc, _)| *plan_pc == pc)
                        && let Some((_, successor_pc, _)) = instructions.get(index + 1)
                        && let Some(successor) = labels.get(successor_pc)
                    {
                        if *DUMP.get_or_init(|| std::env::var_os("BRIMSTONE_JIT_DUMP").is_some()) {
                            let start = function.source_range().map(|range| range.start);
                            eprintln!(
                                "jit-inline id={id} start={start:?} pc={pc} smi_eq={}",
                                plan.has_smi_eq
                            );
                        }
                        // Speculative small-callee inlining: expanded
                        // body behind identity/shape/SMI guards, miss
                        // falls through to the ordinary call below.
                        let with_receiver = instr.opcode() == OpCode::CallWithReceiver;
                        emit_call_site_plan(
                            &mut ops,
                            plan,
                            pc,
                            reg(0)?,
                            reg(1)?,
                            if with_receiver { Some(reg(2)?) } else { None },
                            reg(if with_receiver { 3 } else { 2 })?,
                            *successor,
                            &mut patch_sites,
                        );
                    }
                    let private_op = match instr.opcode() {
                        OpCode::GetPrivateProperty => {
                            Some((PrivateOp::Get, reg(1)?, reg(2)?, reg(0)?))
                        }
                        OpCode::SetPrivateProperty => {
                            Some((PrivateOp::Set, reg(0)?, reg(1)?, reg(2)?))
                        }
                        OpCode::In => Some((PrivateOp::In, reg(1)?, reg(2)?, reg(0)?)),
                        _ => None,
                    };
                    if let Some((op, object, key, value)) = private_op
                        && tier.is_none()
                        && !collect_stats
                        && id < 0xff_ffff
                        && pc < (1 << 28)
                        && let Some((_, successor_pc, _)) = instructions.get(index + 1)
                        && let Some(successor) = labels.get(successor_pc)
                    {
                        if op == PrivateOp::Get
                            && let Some(plan) = getter_plan(pc)
                        {
                            emit_getter_plan(
                                &mut ops,
                                plan,
                                id,
                                pc,
                                value,
                                object,
                                Some(key),
                                *successor,
                                &mut patch_sites,
                            );
                        }
                        emit_private_op(
                            &mut ops,
                            op,
                            id,
                            pc,
                            object,
                            key,
                            value,
                            *successor,
                            |ops, addr| {
                                let index = match pool.iter().position(|&entry| entry == addr) {
                                    Some(index) => index,
                                    None => {
                                        pool.push(addr);
                                        pool.len() - 1
                                    }
                                };
                                pool_patches.push((ops.offset().0 + 2, index));
                                ops.extend([0xff, 0x15, 0, 0, 0, 0]);
                            },
                        );
                    }
                    if instr.opcode() == OpCode::InstanceOf
                        && tier.is_none()
                        && !collect_stats
                        && id < 0xff_ffff
                        && let Some((_, successor_pc, _)) = instructions.get(index + 1)
                        && let Some(successor) = labels.get(successor_pc)
                    {
                        let (dest, object, constructor) = (reg(0)?, reg(1)?, reg(2)?);
                        let registers =
                            ((object as u32 as u64) | ((constructor as u32 as u64) << 32)) as i64;
                        let site = ((id << 32) | pc as u64) as i64;
                        let helper = jit_bridge::object_op::jit_instance_of as *const () as i64;
                        dynasm!(ops
                            ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                            ; mov rcx, QWORD [rsp+32] ; mov edx, dest
                            ; mov r8, QWORD registers ; mov r9, QWORD site);
                        call_helper!(helper);
                        dynasm!(ops
                            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                            ; test eax, eax ; jnz =>*successor);
                    }
                    if instr.opcode() == OpCode::IteratorNext
                        && tier.is_none()
                        && !collect_stats
                        && id < 0xff_ffff
                        && instructions.get(index + 1).is_some()
                    {
                        // Array iterator inline cache: iterator shape
                        // plus next-method identity, filled by the
                        // helper after validating the intrinsic next.
                        // Generated code revalidates kind, array kind,
                        // denseness, bounds and holes per step.
                        use crate::runtime::intrinsics::array_iterator_object::{
                            ARRAY_ITERATOR_ARRAY_OFFSET, ARRAY_ITERATOR_DONE_OFFSET,
                            ARRAY_ITERATOR_INDEX_OFFSET, ARRAY_ITERATOR_KIND_OFFSET,
                        };
                        let value = reg(0)?;
                        let is_done = reg(1)?;
                        let iterator = reg(2)?;
                        let next_method = reg(3)?;
                        let successor_pc = instructions[index + 1].1;
                        let slow = ops.new_dynamic_label();
                        let done_path = ops.new_dynamic_label();
                        let done_set = ops.new_dynamic_label();
                        let slot = jit_bridge::ic_slot(id, pc) as i32;
                        let entry_off = slot * 40;
                        let table_off = jit_bridge::ic_table_offset();
                        let key = ((id << 32) | pc as u64) as i64;
                        let array_kind = crate::runtime::HeapItemKind::ArrayObject as i8;
                        let dense_kind = crate::runtime::HeapItemKind::DenseArrayProperties as i8;
                        let empty_bits = Value::empty().as_raw_bits() as i64;
                        let undefined_bits = Value::undefined().as_raw_bits() as i64;
                        let true_bits = Value::bool(true).as_raw_bits() as i64;
                        let false_bits = Value::bool(false).as_raw_bits() as i64;
                        let array_off = ARRAY_ITERATOR_ARRAY_OFFSET as i32;
                        let kind_off = ARRAY_ITERATOR_KIND_OFFSET as i32;
                        let done_off = ARRAY_ITERATOR_DONE_OFFSET as i32;
                        let index_off = ARRAY_ITERATOR_INDEX_OFFSET as i32;
                        dynasm!(ops
                            ; mov rax, QWORD [rcx+iterator]
                            ; mov r8, rax ; shr r8, BYTE 48
                            ; test r8d, r8d ; jnz =>slow
                            ; mov r8, QWORD [rax]
                            ; mov r9, QWORD [rsp+32] ; mov r9, QWORD [r9+table_off]
                            ; lea r9, [r9+entry_off]
                            ; mov r10, QWORD key
                            ; cmp QWORD [r9], r10 ; jne =>slow
                            ; cmp QWORD [r9+8], r8 ; jne =>slow
                            ; test DWORD [r9+32], 0x800000 ; jz =>slow
                            ; mov r10, QWORD [rcx+next_method]
                            ; cmp QWORD [r9+16], r10 ; jne =>slow
                            ; cmp BYTE [rax+kind_off], BYTE 1 ; jne =>slow
                            ; cmp BYTE [rax+done_off], BYTE 0 ; jne =>done_path
                            ; mov r10, QWORD [rax+array_off]
                            ; mov r8, QWORD [r10]
                            ; cmp BYTE [r8+16], array_kind ; jne =>slow
                            ; mov r9, QWORD [rax+index_off]
                            ; mov r10, QWORD [r10+16]
                            ; mov r8, QWORD [r10]
                            ; cmp BYTE [r8+16], dense_kind ; jne =>slow
                            ; mov r8d, DWORD [r10+8]
                            ; cmp r9, r8 ; jae =>done_set
                            ; mov r11, QWORD [r10+r9*8+24]
                            ; mov r8, QWORD empty_bits
                            ; cmp r11, r8 ; je =>slow
                            ; inc QWORD [rax+index_off]
                            ; mov QWORD [rcx+value], r11
                            ; mov rax, QWORD false_bits
                            ; mov QWORD [rcx+is_done], rax
                            ; jmp =>labels[&successor_pc]
                            ; =>done_set
                            ; mov BYTE [rax+done_off], BYTE 1
                            ; =>done_path
                            ; mov rax, QWORD undefined_bits
                            ; mov QWORD [rcx+value], rax
                            ; mov rax, QWORD true_bits
                            ; mov QWORD [rcx+is_done], rax
                            ; jmp =>labels[&successor_pc]
                            ; =>slow);
                        let helper = jit_bridge::jit_try_iterator_next as *const () as i64;
                        let dest_offsets =
                            ((is_done as u32 as u64) << 32 | value as u32 as u64) as i64;
                        let source_offsets =
                            ((next_method as u32 as u64) << 32 | iterator as u32 as u64) as i64;
                        let site = ((id << 32) | pc as u64) as i64;
                        dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                        ; mov rcx, QWORD [rsp+32]
                        ; mov rdx, QWORD dest_offsets
                        ; mov r8, QWORD source_offsets
                        ; mov r9, QWORD site
                        );
                        call_helper!(helper);
                        let collected = collected!();
                        dynasm!(ops
                            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                            ; cmp eax, BYTE 1
                            ; je =>labels[&successor_pc] ; ja =>collected);
                    }
                    let builtin_operands = match instr.opcode() {
                        OpCode::CallWithReceiver => Some((reg(2)?, reg(3)?, 4)),
                        // Only number functions such as parseInt, which ignore the
                        // receiver.
                        OpCode::Call if instr.get_raw_operand_unsigned(3) > 0 => {
                            Some((reg(2)?, reg(2)?, 3))
                        }
                        _ => None,
                    };
                    if let Some((receiver, argv, argc)) = builtin_operands
                        && let argc @ 0..=2 = instr.get_raw_operand_unsigned(argc)
                        && tier.is_none()
                        && !collect_stats
                        && id < 0xff_ffff
                        && let Some((_, successor_pc, _)) = instructions.get(index + 1)
                    {
                        // The helpers for builtins remember the method they served at
                        // this site. Most sites call JS functions and have no entry.
                        let slow = ops.new_dynamic_label();
                        let entry_off = jit_bridge::ic_slot(id, pc) as i32 * 40;
                        let table_off = jit_bridge::ic_table_offset();
                        let key = ((id << 32) | pc as u64) as i64;
                        let slots = reg(0)? as u32 as u64 | (receiver as u32 as u64) << 32;
                        let function = reg(1)?;
                        let collected = collected!();
                        dynasm!(ops
                            ; mov r9, QWORD [rsp+32] ; mov r9, QWORD [r9+table_off]
                            ; add r9, entry_off
                            ; mov r10, QWORD key
                            ; cmp QWORD [r9], r10 ; jne =>slow
                            ; mov rax, QWORD [rcx+function]
                            ; cmp QWORD [r9+16], rax ; jne =>slow
                            ; mov r10, QWORD slots as i64
                            ; mov r8d, argv);
                        call_helper!(shared.builtin_calls[argc]);
                        dynasm!(ops
                            ; cmp eax, BYTE 1
                            ; je =>labels[successor_pc] ; ja =>collected
                            ; =>slow);
                    }
                    if instr.opcode() == OpCode::ToString
                        && tier.is_none()
                        && !collect_stats
                        && let Some((_, successor_pc, _)) = instructions.get(index + 1)
                    {
                        // Template interpolation ToString: a string
                        // operand copies in generated code, other
                        // primitives convert in the dedicated
                        // helper; objects/Symbols fall through to
                        // the generic effectful path below.
                        let dest = reg(0)?;
                        let source = reg(1)?;
                        let successor_pc = *successor_pc;
                        let slow = ops.new_dynamic_label();
                        let helper_path = ops.new_dynamic_label();
                        let string_kind = crate::runtime::HeapItemKind::StringValue as i8;
                        dynasm!(ops
                        ; mov rax, QWORD [rcx+source]
                        ; mov r8, rax ; shr r8, BYTE 48
                        ; test r8d, r8d ; jnz =>helper_path
                        ; mov r8, QWORD [rax]
                        ; cmp BYTE [r8+16], string_kind ; jne =>slow
                        ; mov QWORD [rcx+dest], rax
                        ; jmp =>labels[&successor_pc]
                        ; =>helper_path
                        ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                        ; mov rcx, QWORD [rsp+32] ; mov edx, dest
                        ; mov r8d, source ; xor r9d, r9d
                        );
                        let helper = jit_bridge::jit_to_string_fast as *const () as i64;
                        call_helper!(helper);
                        let collected = collected!();
                        dynasm!(ops
                            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                            ; cmp eax, BYTE 1
                            ; je =>labels[&successor_pc] ; ja =>collected
                            ; =>slow);
                    }
                    if instr.opcode() == OpCode::ToObject
                        && tier.is_none()
                        && !collect_stats
                        && let Some((_, successor_pc, _)) = instructions.get(index + 1)
                    {
                        // Object rest destructuring emits ToObject
                        // before CopyDataProperties; an object
                        // operand (kind byte below Shape) copies
                        // directly, everything else (nullish throw,
                        // primitive wrappers) takes the generic
                        // effectful path below.
                        let dest = reg(0)?;
                        let source = reg(1)?;
                        let successor_pc = *successor_pc;
                        let slow = ops.new_dynamic_label();
                        let shape_kind = crate::runtime::HeapItemKind::Shape as i8;
                        dynasm!(ops
                            ; mov rax, QWORD [rcx+source]
                            ; mov r8, rax ; shr r8, BYTE 48
                            ; test r8d, r8d ; jnz =>slow
                            ; mov r8, QWORD [rax]
                            ; cmp BYTE [r8+16], shape_kind ; jae =>slow
                            ; mov QWORD [rcx+dest], rax
                            ; jmp =>labels[&successor_pc]
                            ; =>slow);
                    }
                    let successor = instructions.get(index + 1).copied();
                    let can_resume =
                        successor.is_some_and(|(instr, pc, route)| can_resume_at(instr, pc, route));
                    let successor_pc = successor.map_or(pc, |(_, pc, _)| pc);
                    let after_pc = i32::try_from(successor_pc).ok()?;
                    let call = match route {
                        Route::Call => call_helper as *const () as i64,
                        Route::GeneralCall => jit_bridge::jit_call_bytecode as *const () as i64,
                        _ => jit_bridge::jit_effectful_bytecode as *const () as i64,
                    };
                    if let Some(settled) = chain_settled
                        && successor.is_some()
                        && let OpCode::Call | OpCode::CallWithReceiver = instr.opcode()
                    {
                        // Operands: dest, function, receiver if any, argv, argc.
                        let with_receiver = instr.opcode() == OpCode::CallWithReceiver;
                        let argv = 2 + usize::from(with_receiver);
                        let argc = instr.get_raw_operand_unsigned(argv + 1);
                        if argc <= 255 {
                            let site = chain::Site {
                                dest: reg(0)?,
                                function: reg(1)?,
                                receiver: if with_receiver { Some(reg(2)?) } else { None },
                                argv: reg(argv)?,
                                argc: argc as i32,
                                settled: settled(pc),
                                return_pc: bytes.as_ptr().addr() + successor_pc,
                                successor: labels[&successor_pc],
                            };
                            has_chain_sites = true;
                            let packed = chain::emit_call(&mut ops, &site);
                            mark_ref(&ops, &mut patch_sites, BYTECODE_REF);
                            call_helper!(shared.chain_call);
                            chain::emit_after_call(
                                &mut ops,
                                site.successor,
                                id,
                                function.num_registers(),
                            );
                            chain_sites.push((pc, packed));
                        }
                    }
                    if direct_link {
                        dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx);
                        if can_resume {
                            dynasm!(ops ; mov r9d, JitNamedStoreResume::Eligible as i32
                                ; mov eax, JitNamedStoreResume::BudgetExhausted as i32
                                ; test edx, edx ; cmovz r9d, eax);
                        } else {
                            dynasm!(ops ; mov r9d, JitNamedStoreResume::Ineligible as i32);
                        }
                        dynasm!(ops ; mov rcx, QWORD [rsp+32] ; mov r8, QWORD [rsp+56]
                        ; mov DWORD [r8+helper_remaining_offset], edx ; mov edx, pc as i32
                        );
                        call_helper!(call);
                        dynasm!(ops
                            ; mov edx, DWORD [rsp+48]);
                        emit_effect_exit(
                            &mut ops,
                            can_resume.then(|| labels[&successor_pc]),
                            Some(pc as u32),
                            after_pc,
                            (route == Route::GeneralCall).then_some(pc as i32),
                            (direct_link && route == Route::GeneralCall)
                                .then_some(direct_link_stub),
                        );
                    } else {
                        let successor = can_resume.then(|| labels[&successor_pc]);
                        effect_call_refunded!(call, pc, after_pc, successor, refund);
                    }
                }
                Route::DenseStore => {
                    // Dense array element store, mirroring the
                    // interpreter's execute_set_property_fast exactly:
                    // pointer receiver, SMI key >= 0, ArrayObject,
                    // dense properties, index in bounds, existing
                    // element not a hole. Misses take the effectful
                    // helper with native resume, preserving effect
                    // stats and setter/coercion semantics.
                    let object = reg(0)?;
                    let key = reg(1)?;
                    let value = reg(2)?;
                    let (successor, successor_pc, successor_route) =
                        *instructions.get(index + 1)?;
                    let can_resume = can_resume_at(successor, successor_pc, successor_route);
                    let miss = ops.new_dynamic_label();
                    let miss_save = ops.new_dynamic_label();
                    let array_kind = crate::runtime::HeapItemKind::ArrayObject as i8;
                    let dense_kind = crate::runtime::HeapItemKind::DenseArrayProperties as i8;
                    let empty_bits = Value::empty().as_raw_bits() as i64;
                    let is_append = instr.opcode() == OpCode::SetArrayProperty;
                    // Stats mode keeps counting typed array stores as
                    // effectful helper calls.
                    let typed_store = (!is_append && !collect_stats).then(|| {
                        (
                            ops.new_dynamic_label(),
                            *typed_set.get_or_insert_with(|| ops.new_dynamic_label()),
                        )
                    });
                    let not_array = typed_store.map_or(miss_save, |(label, _)| label);
                    dynasm!(ops
                        ; mov rax, QWORD [rcx+object]
                        ; mov r8, rax ; shr r8, BYTE 48
                        ; test r8d, r8d ; jnz =>miss_save
                        ; mov r8, QWORD [rax]
                        ; cmp BYTE [r8+16], array_kind ; jne =>not_array
                        ; mov r9, QWORD [rcx+key]
                        ; mov r11, r9 ; shr r11, BYTE 48
                        ; cmp r11d, smi_tag ; jne =>miss_save
                        ; test r9d, r9d ; js =>miss_save
                        ; mov r9d, r9d
                        ; mov r10, QWORD [rax+16]
                        ; mov r11, QWORD [r10]
                        ; cmp BYTE [r11+16], dense_kind ; jne =>miss_save);
                    if is_append {
                        // Array literal append: index == len < cap.
                        dynasm!(ops
                            ; cmp r9d, DWORD [r10+8] ; jne =>miss_save
                            ; cmp r9, QWORD [r10+16] ; jae =>miss_save
                            ; mov rax, QWORD [rcx+value]
                            ; mov QWORD [r10+r9*8+24], rax
                            ; inc DWORD [r10+8]
                            ; jmp =>labels[&successor_pc]);
                    } else {
                        dynasm!(ops
                            ; cmp r9d, DWORD [r10+8] ; jae =>miss_save
                            ; mov rax, QWORD [r10+r9*8+24]
                            ; mov r11, QWORD empty_bits
                            ; cmp rax, r11 ; je =>miss_save
                            ; mov rax, QWORD [rcx+value]
                            ; mov QWORD [r10+r9*8+24], rax
                            ; jmp =>labels[&successor_pc]);
                    }
                    if let Some((label, typed)) = typed_store {
                        dynasm!(ops
                            ; =>label
                            ; mov r9, QWORD [rcx+key]
                            ; mov r10, QWORD [rcx+value]
                            ; call =>typed ; jnc =>labels[&successor_pc]);
                    }
                    dynasm!(ops
                        ; =>miss_save
                        ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx);
                    if !is_append && !collect_stats {
                        // Remaining typed array stores and string-key
                        // own-existing stores, before the generic
                        // effectful helper.
                        let set_helper = jit_bridge::jit_set_element as *const () as i64;
                        dynasm!(ops
                        ; mov rcx, QWORD [rsp+32] ; mov edx, object
                        ; mov r8d, key ; mov r9d, value
                        );
                        call_helper!(set_helper);
                        let collected = collected!();
                        dynasm!(ops
                            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                            ; cmp eax, BYTE 1
                            ; je =>labels[&successor_pc] ; ja =>collected);
                    }
                    dynasm!(ops ; jmp =>miss);
                    cold.push(ColdBlock::StoreMiss {
                        label: miss,
                        combined: false,
                        successor: can_resume.then(|| labels[&successor_pc]),
                        after_pc: i32::try_from(successor_pc).ok()?,
                        pc,
                        effectful: jit_bridge::jit_effectful_bytecode as *const () as i64,
                        refund,
                    });
                }
                Route::Store => {
                    let object = reg(0)?;
                    let value = reg(2)?;
                    let cache = i32::try_from(instr.get_raw_operand_unsigned(3)).ok()?;
                    let helper = property_helper as *const () as i64;
                    // The named-store miss helper asserts SetNamedProperty;
                    // DefineNamedProperty misses take the generic effectful
                    // path (reachable when compiling before any warmup
                    // feedback exists, so no transition IC is seeded).
                    let effectful = if instr.opcode() == OpCode::SetNamedProperty {
                        effectful_helper as *const () as i64
                    } else {
                        jit_bridge::jit_effectful_bytecode as *const () as i64
                    };
                    let (successor, successor_pc, successor_route) =
                        *instructions.get(index + 1)?;
                    let combined_named_store =
                        combined_named_store && instr.opcode() == OpCode::SetNamedProperty;
                    let can_resume = resume_named_store
                        && can_resume_at(successor, successor_pc, successor_route);
                    let after_pc = i32::try_from(successor_pc).ok()?;
                    let miss = ops.new_dynamic_label();
                    let cache_index = instr.get_raw_operand_unsigned(3);
                    let ic_id = if id < 0xff_ffff && cache_index < (1 << 20) {
                        id
                    } else {
                        0xff_ffff
                    };
                    let packed =
                        ((cache_index as u64) | ((pc as u64) << 20) | (ic_id << 40)) as i64;
                    if !combined_named_store
                        && tier.is_none()
                        && !collect_stats
                        && ic_id != 0xff_ffff
                    {
                        // As for reads, the shape seen first is checked here, others
                        // the interpreter knows in a cold block, and the rest in
                        // shared code.
                        let slow = ops.new_dynamic_label();
                        let table = ops.new_dynamic_label();
                        let done = ops.new_dynamic_label();
                        let mut known = if persistent_cache::enabled() {
                            vec![]
                        } else {
                            known_writes(function, cache_index)
                        }
                        .into_iter();
                        let is_set = instr.opcode() == OpCode::SetNamedProperty;
                        let mut patch = None;
                        if let Some(first) = known.next() {
                            dynasm!(ops
                                ; mov rax, QWORD [rcx+object]
                                ; mov r8, rax ; shr r8, BYTE 48 ; jnz =>table);
                            emit_known_write(&mut ops, first, value, slow, &mut patch_sites);
                        } else if is_set {
                            dynasm!(ops
                                ; mov rax, QWORD [rcx+object]
                                ; mov r8, rax ; shr r8, BYTE 48);
                            let jne1 = ops.offset().0 as u32 + 2;
                            dynasm!(ops
                                ; jnz =>table
                                ; mov r10, QWORD 0);
                            let shape_off = (ops.offset().0 - 8) as u32;
                            dynasm!(ops ; cmp QWORD [rax], r10);
                            let jne2 = ops.offset().0 as u32 + 2;
                            dynasm!(ops
                                ; jne =>table
                                ; mov r11, QWORD [rcx+value]
                                ; mov QWORD [rax+256], r11);
                            let disp_off = (ops.offset().0 - 4) as u32;
                            patch = Some((pc, shape_off, disp_off, jne1, jne2));
                        } else {
                            dynasm!(ops ; jmp =>table);
                        }
                        dynasm!(ops ; =>done);
                        let name_index = instr.get_raw_operand_unsigned(1) as i32;
                        let data_off =
                            crate::runtime::bytecode::constant_table::CONSTANT_TABLE_DATA_OFFSET
                                as i32;
                        cold.push(ColdBlock::SetNamed {
                            slow,
                            others: known.collect(),
                            table,
                            miss,
                            done,
                            patch,
                            routine: if is_set {
                                shared.set_named
                            } else {
                                shared.define_named
                            },
                            helper,
                            site: NamedSite {
                                first: object,
                                second: value,
                                entry: (jit_bridge::ic_slot(id, pc) & !7) as i32 * 40,
                                name: name_index * 8 + data_off,
                                key: (id << 32) | pc as u64,
                                packed: packed as u64,
                                mega: (pc as u64) | (id << 20),
                            },
                        });
                    } else if combined_named_store {
                        // Bytecode is bounded to 16 KiB above; cache occupies the low 32 bits,
                        // followed by a 16-bit PC and the two-bit resume state.
                        let offsets = ((value as u32 as u64) << 32 | object as u32 as u64) as i64;
                        let site =
                            ((pc as u64) << NAMED_STORE_PC_SHIFT | cache as u32 as u64) as i64;
                        let combined = combined_helper as *const () as i64;
                        dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                            ; mov rcx, QWORD [rsp+32] ; mov rdx, QWORD offsets
                            ; mov r8, QWORD site ; mov r9, QWORD [rsp+56]);
                        if can_resume {
                            let eligible = ((JitNamedStoreResume::Eligible as u64)
                                << NAMED_STORE_RESUME_SHIFT)
                                as i64;
                            let exhausted = ((JitNamedStoreResume::BudgetExhausted as u64)
                                << NAMED_STORE_RESUME_SHIFT)
                                as i64;
                            dynasm!(ops ; mov rax, QWORD eligible ; mov r10, QWORD exhausted
                                ; cmp DWORD [rsp+48], BYTE 0 ; cmovz rax, r10 ; or r8, rax);
                        }
                        dynasm!(ops ; mov eax, DWORD [rsp+48] ; mov DWORD [r9+helper_remaining_offset], eax
                        );
                        call_helper!(combined);
                        dynasm!(ops
                            ; mov edx, DWORD [rsp+48]
                            ; test eax, eax ; jnz =>miss
                            ; mov rcx, QWORD [rsp+40]);
                    } else {
                        dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                        ; mov rcx, QWORD [rsp+32] ; mov edx, object ; mov r8d, value
                        ; mov r9, QWORD packed
                        );
                        call_helper!(helper);
                        dynasm!(ops
                            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                            ; test eax, eax ; jz =>miss);
                    }
                    cold.push(ColdBlock::StoreMiss {
                        label: miss,
                        combined: combined_named_store,
                        successor: can_resume.then(|| labels[&successor_pc]),
                        after_pc,
                        pc,
                        effectful,
                        refund,
                    });
                }
                Route::Mov => {
                    if !dead_writes.contains(&index) {
                        let d = reg(0)?;
                        let s = reg(1)?;
                        if must_double(d) && !must_double(s) && !const_double_known.contains_key(&s)
                        {
                            // Convert a SMI. Adding -0 changes no number.
                            emit_double_binary(
                                &mut ops,
                                d,
                                DoubleOperand::Unknown(s),
                                DoubleOperand::ConstDouble((-0.0f64).to_bits() as i64),
                                3,
                                fallback,
                                None,
                            );
                        } else {
                            dynasm!(ops ; mov rax, QWORD [rcx+s] ; mov QWORD [rcx+d], rax);
                        }
                    }
                }
                Route::Immediate => {
                    if !dead_writes.contains(&index) {
                        let d = reg(0)?;
                        let v = Value::raw_smi(instr.get_raw_operand_signed(1) as i32).as_raw_bits()
                            as i64;
                        dynasm!(ops ; mov rax, QWORD v ; mov QWORD [rcx+d], rax);
                    }
                }
                Route::Literal => {
                    if !dead_writes.contains(&index) {
                        let d = reg(0)?;
                        let v = match instr.opcode() {
                            OpCode::LoadTrue => Value::bool(true),
                            OpCode::LoadFalse => Value::bool(false),
                            OpCode::LoadNull => Value::null(),
                            OpCode::LoadEmpty => Value::empty(),
                            _ => Value::undefined(),
                        }
                        .as_raw_bits() as i64;
                        dynasm!(ops ; mov rax, QWORD v ; mov QWORD [rcx+d], rax);
                    }
                }
                Route::Numeric => {
                    let d = reg(0)?;
                    let s = reg(1)?;
                    let operation = match instr.opcode() {
                        OpCode::ToNumeric => JitNumericOp::ToNumeric,
                        OpCode::ToNumber => JitNumericOp::ToNumber,
                        OpCode::Neg => JitNumericOp::Negate,
                        _ => unreachable!(),
                    };
                    let operation = operation as i32;
                    let helper = numeric_helper as *const () as i64;
                    if operation == JitNumericOp::Negate as i32 {
                        // SMI fast path; INT_MIN and 0 (which negates to
                        // -0.0) and non-SMI take the helper in the cold
                        // section.
                        let slow = ops.new_dynamic_label();
                        load_smi!(s, r9, slow);
                        dynasm!(ops ; neg r9d ; jo =>slow ; test r9d, r9d ; jz =>slow
                            ; mov rax, QWORD tag ; or rax, r9 ; mov QWORD [rcx+d], rax);
                        cold.push(ColdBlock::HelperRead {
                            label: slow,
                            fallback,
                            dest: d,
                            arg1: s,
                            arg2: operation,
                            helper,
                            after: instructions
                                .get(index + 1)
                                .map(|(_, next_pc, _)| labels[next_pc]),
                        });
                    } else {
                        let slow = ops.new_dynamic_label();
                        load_smi!(s, r9, slow);
                        if d != s {
                            dynasm!(ops ; mov QWORD [rcx+d], r9);
                        }
                        cold.push(ColdBlock::HelperRead {
                            label: slow,
                            fallback,
                            dest: d,
                            arg1: s,
                            arg2: operation,
                            helper,
                            after: instructions
                                .get(index + 1)
                                .map(|(_, next_pc, _)| labels[next_pc]),
                        });
                    }
                }
                Route::NumberBinary => {
                    let d = reg(0)?;
                    let l = reg(1)?;
                    let immediate = matches!(instr.opcode(), OpCode::DivImm | OpCode::RemImm);
                    let op = match instr.opcode() {
                        OpCode::Div | OpCode::DivImm => 0,
                        OpCode::Rem | OpCode::RemImm => 1,
                        OpCode::Exp => 2,
                        _ => unreachable!(),
                    };
                    if op == 0
                        && double_delay
                        && (must_double(d)
                            || double_known.contains(&l)
                            || (!immediate && double_known.contains(&reg(2)?)))
                    {
                        let lhs = if let Some(&bits) = const_double_known.get(&l) {
                            DoubleOperand::ConstDouble(bits)
                        } else if double_known.contains(&l) {
                            DoubleOperand::Proven(l)
                        } else if let Some(&imm) = imm_known.get(&l) {
                            DoubleOperand::Imm(imm)
                        } else {
                            DoubleOperand::Unknown(l)
                        };
                        let rhs = if immediate {
                            DoubleOperand::Imm(instr.get_raw_operand_signed(2) as i32)
                        } else {
                            let r = reg(2)?;
                            if let Some(&bits) = const_double_known.get(&r) {
                                DoubleOperand::ConstDouble(bits)
                            } else if double_known.contains(&r) {
                                DoubleOperand::Proven(r)
                            } else if let Some(&imm) = imm_known.get(&r) {
                                DoubleOperand::Imm(imm)
                            } else {
                                DoubleOperand::Unknown(r)
                            }
                        };
                        emit_double_binary(&mut ops, d, lhs, rhs, 0, miss_target, None);
                    } else if op == 0 {
                        // Division inlines like the numeric slow path;
                        // non-numbers take the guard exit.
                        let rhs = if immediate {
                            Ok(Value::number(instr.get_raw_operand_signed(2) as i32).as_raw_bits()
                                as i64)
                        } else {
                            Err(reg(2)?)
                        };
                        emit_numeric_inline(&mut ops, d, l, rhs, op, miss_target, None, trap);
                    } else if op == 1 {
                        // SMI remainder inlines with idiv; zero divisor,
                        // INT_MIN % -1 (idiv traps, JS gives 0), and
                        // non-SMI operands take the helper in the cold
                        // section. EDX (budget) is saved around idiv.
                        let slow = ops.new_dynamic_label();
                        load_smi!(l, r9, slow);
                        if immediate {
                            let v = instr.get_raw_operand_signed(2) as i32;
                            dynasm!(ops ; mov r10d, v);
                        } else {
                            let r = reg(2)?;
                            load_smi!(r, r10, slow);
                        }
                        dynasm!(ops ; test r10d, r10d ; jz =>slow
                            ; cmp r10d, BYTE -1 ; jne >rem_go
                            ; cmp r9d, -2147483648 ; je =>slow
                            ; rem_go:
                            ; mov r11d, edx ; mov eax, r9d ; cdq ; idiv r10d
                            ; mov r9d, edx ; mov edx, r11d
                            // A zero remainder of a negative dividend is -0.
                            ; test r9d, r9d ; jnz >rem_sign_ok
                            ; test eax, eax ; jz >rem_sign_ok
                            ; xor eax, r10d ; js =>slow
                            ; rem_sign_ok:
                            ; mov rax, QWORD tag ; or rax, r9
                            ; mov QWORD [rcx+d], rax);
                        cold.push(ColdBlock::NumberHelper {
                            label: slow,
                            fallback: miss_target,
                            dest: d,
                            lhs: l,
                            rhs: if immediate {
                                Ok(Value::number(instr.get_raw_operand_signed(2) as i32)
                                    .as_raw_bits() as i64)
                            } else {
                                Err(reg(2)?)
                            },
                            op,
                            after: instructions
                                .get(index + 1)
                                .map(|(_, next_pc, _)| labels[next_pc]),
                        });
                    } else {
                        // Exp stays on the helper.
                        let helper = jit_number_binary as *const () as i64;
                        dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                            ; mov rax, QWORD [rcx+l]);
                        if immediate {
                            let bits = Value::number(instr.get_raw_operand_signed(2) as i32)
                                .as_raw_bits() as i64;
                            dynasm!(ops ; mov rdx, QWORD bits);
                        } else {
                            let r = reg(2)?;
                            dynasm!(ops ; mov rdx, QWORD [rcx+r]);
                        }
                        let empty = Value::empty().as_raw_bits() as i64;
                        dynasm!(ops ; mov rcx, rax ; mov r8d, op );
                        call_helper!(helper);
                        dynasm!(ops
                            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                            ; mov r8, QWORD empty ; cmp rax, r8 ; je =>miss_target
                            ; mov QWORD [rcx+d], rax);
                    }
                }
                Route::BitNot => {
                    let d = reg(0)?;
                    let s = reg(1)?;
                    load_smi!(s, r9);
                    dynasm!(ops ; not r9d ; mov rax, QWORD tag ; or rax, r9 ; mov QWORD [rcx+d], rax);
                }
                Route::Bitwise => {
                    let d = reg(0)?;
                    let l = reg(1)?;
                    let immediate = matches!(
                        instr.opcode(),
                        OpCode::BitAndImm
                            | OpCode::BitOrImm
                            | OpCode::BitXorImm
                            | OpCode::ShiftLeftImm
                            | OpCode::ShiftRightArithmeticImm
                            | OpCode::ShiftRightLogicalImm
                    );
                    let r = if immediate {
                        instr.get_raw_operand_signed(2) as i32
                    } else {
                        reg(2)?
                    };
                    let shr_slow = ops.new_dynamic_label();
                    let is_shr = matches!(
                        instr.opcode(),
                        OpCode::ShiftRightLogical | OpCode::ShiftRightLogicalImm
                    );
                    // Stencils only handle SMI operands; when an
                    // operand is not proven SMI (LCG shape:
                    // (seed * 1103515245 + 12345) & 0x7fffffff,
                    // where the product is a double), the manual
                    // path below converts doubles via ToInt32
                    // instead of guard-exiting every iteration.
                    let operands_proven_smi = smi_known.contains(&l)
                        && (immediate || imm_known.contains_key(&r) || smi_known.contains(&r));
                    if codegen == Codegen::C && operands_proven_smi {
                        stencil_count += 1;
                        // Known-immediate supernode for bitwise ops.
                        let (emit, r) = if !immediate && imm_known.contains_key(&r) {
                            let imm = imm_known[&r];
                            let emit = match instr.opcode() {
                                OpCode::BitAnd => c_and_imm,
                                OpCode::BitOr => c_or_imm,
                                OpCode::BitXor => c_xor_imm,
                                OpCode::ShiftLeft => c_shl_imm,
                                OpCode::ShiftRightArithmetic => c_sar_imm,
                                OpCode::ShiftRightLogical => c_shr_imm,
                                _ => unreachable!(),
                            };
                            (emit, imm)
                        } else {
                            let emit = match instr.opcode() {
                                OpCode::BitAnd => c_and_reg,
                                OpCode::BitAndImm => c_and_imm,
                                OpCode::BitOr => c_or_reg,
                                OpCode::BitOrImm => c_or_imm,
                                OpCode::BitXor => c_xor_reg,
                                OpCode::BitXorImm => c_xor_imm,
                                OpCode::ShiftLeft => c_shl_reg,
                                OpCode::ShiftLeftImm => c_shl_imm,
                                OpCode::ShiftRightArithmetic => c_sar_reg,
                                OpCode::ShiftRightArithmeticImm => c_sar_imm,
                                OpCode::ShiftRightLogical => c_shr_reg,
                                OpCode::ShiftRightLogicalImm => c_shr_imm,
                                _ => unreachable!(),
                            };
                            (emit, r)
                        };
                        emit(&mut ops, d, l, r, smi_tag, tag, fallback, shr_slow);
                    } else {
                        // Load ToInt32(operand) into $reg: SMI
                        // payload directly, double via truncation
                        // (low 32 bits of the int64 truncation are
                        // the modulo-2^32 result for |x| < 2^63),
                        // canonical NaN as 0; anything else guard
                        // exits (objects/strings/bools need full
                        // ToNumber coercion, huge doubles need
                        // the interpreter's modulo path).
                        macro_rules! load_int32 {
                            ($offset:expr, $reg:ident) => {{
                                let done = ops.new_dynamic_label();
                                let zero = ops.new_dynamic_label();
                                let dbl = ops.new_dynamic_label();
                                let limit = (9223372036854775808.0f64).to_bits() as i64;
                                let abs_mask = 0x7fff_ffff_ffff_ffffi64;
                                dynasm!(ops
                                    ; mov $reg, QWORD [rcx + $offset]
                                    ; mov rax, $reg ; shr rax, BYTE 48
                                    ; cmp eax, smi_tag ; je =>done
                                    ; cmp eax, 0x8007 ; je =>zero
                                    ; test eax, eax ; jz =>fallback
                                    ; cmp eax, 0x8002 ; jb =>dbl
                                    ; cmp eax, 0x8006 ; jbe =>fallback
                                    ; =>dbl
                                    ; movq xmm0, $reg
                                    ; pcmpeqd xmm2, xmm2 ; xorpd xmm0, xmm2
                                    ; mov rax, QWORD abs_mask
                                    ; movq xmm1, rax ; andpd xmm1, xmm0
                                    ; mov rax, QWORD limit
                                    ; movq xmm2, rax
                                    ; ucomisd xmm1, xmm2 ; jp =>fallback
                                    ; jae =>fallback
                                    ; cvttsd2si $reg, xmm0
                                    ; jmp =>done
                                    ; =>zero
                                    ; xor $reg, $reg
                                    ; =>done);
                            }};
                        }
                        load_int32!(l, r9);
                        if immediate {
                            dynasm!(ops ; mov r10d, r);
                        } else if let Some(&imm) = imm_known.get(&r) {
                            dynasm!(ops ; mov r10d, imm);
                        } else {
                            load_int32!(r, r10);
                        }
                        match instr.opcode() {
                            OpCode::BitAnd | OpCode::BitAndImm => dynasm!(ops ; and r9d, r10d),
                            OpCode::BitOr | OpCode::BitOrImm => dynasm!(ops ; or r9d, r10d),
                            OpCode::BitXor | OpCode::BitXorImm => dynasm!(ops ; xor r9d, r10d),
                            opcode => {
                                dynasm!(ops ; mov r8, rcx ; mov ecx, r10d);
                                match opcode {
                                    OpCode::ShiftLeft | OpCode::ShiftLeftImm => {
                                        dynasm!(ops ; shl r9d, cl)
                                    }
                                    OpCode::ShiftRightArithmetic
                                    | OpCode::ShiftRightArithmeticImm => dynasm!(ops ; sar r9d, cl),
                                    _ => dynasm!(ops ; shr r9d, cl),
                                }
                                dynasm!(ops ; mov rcx, r8);
                                if matches!(
                                    opcode,
                                    OpCode::ShiftRightLogical | OpCode::ShiftRightLogicalImm
                                ) {
                                    dynasm!(ops ; test r9d, r9d ; js =>shr_slow);
                                }
                            }
                        }
                        dynasm!(ops ; mov rax, QWORD tag ; or rax, r9 ; mov QWORD [rcx+d], rax);
                    }
                    if is_shr {
                        cold.push(ColdBlock::ShrDouble {
                            label: shr_slow,
                            dest: d,
                            after: instructions
                                .get(index + 1)
                                .map(|(_, next_pc, _)| labels[next_pc]),
                        });
                    }
                }
                Route::IncDec => {
                    let d = reg(0)?;
                    if double_delay && double_known.contains(&d) {
                        load_double!(ops, d, xmm0);
                        let one = 1.0f64.to_bits() as i64;
                        dynasm!(ops ; mov rax, QWORD one ; movq xmm1, rax);
                        if instr.opcode() == OpCode::Inc {
                            dynasm!(ops ; addsd xmm0, xmm1);
                        } else {
                            dynasm!(ops ; subsd xmm0, xmm1);
                        }
                        emit_store_double_delayed(&mut ops, d);
                    } else if contract_slot == Some(d) && instr.opcode() == OpCode::Inc {
                        dynasm!(ops ; inc r11d ; jo =>fallback
                            ; mov rax, QWORD tag ; or rax, r11
                            ; mov QWORD [rcx+d], rax);
                    } else if codegen == Codegen::C {
                        stencil_count += 1;
                        if instr.opcode() == OpCode::Inc {
                            c_add_imm(&mut ops, d, d, 1, smi_tag, tag, fallback, fallback);
                        } else {
                            c_sub_imm(&mut ops, d, d, 1, smi_tag, tag, fallback, fallback);
                        }
                    } else {
                        load_smi!(d, r9);
                        if instr.opcode() == OpCode::Inc {
                            dynasm!(ops ; add r9d, BYTE 1);
                        } else {
                            dynasm!(ops ; sub r9d, BYTE 1);
                        }
                        dynasm!(ops ; jo =>fallback ; mov rax, QWORD tag ; or rax, r9 ; mov QWORD [rcx+d], rax);
                    }
                }
                Route::AddSub => {
                    let d = reg(0)?;
                    let l = reg(1)?;
                    let double_path = double_delay
                        && contract_slot != Some(d)
                        && (must_double(d)
                            || double_known.contains(&l)
                            || (matches!(instr.opcode(), OpCode::Add | OpCode::Sub)
                                && double_known.contains(&reg(2)?)));
                    if double_path {
                        let lhs = if let Some(&bits) = const_double_known.get(&l) {
                            DoubleOperand::ConstDouble(bits)
                        } else if double_known.contains(&l) {
                            DoubleOperand::Proven(l)
                        } else if let Some(&imm) = imm_known.get(&l) {
                            DoubleOperand::Imm(imm)
                        } else {
                            DoubleOperand::Unknown(l)
                        };
                        let rhs = if matches!(instr.opcode(), OpCode::AddImm | OpCode::SubImm) {
                            DoubleOperand::Imm(instr.get_raw_operand_signed(2) as i32)
                        } else {
                            let r = reg(2)?;
                            if let Some(&bits) = const_double_known.get(&r) {
                                DoubleOperand::ConstDouble(bits)
                            } else if double_known.contains(&r) {
                                DoubleOperand::Proven(r)
                            } else if let Some(&imm) = imm_known.get(&r) {
                                DoubleOperand::Imm(imm)
                            } else {
                                DoubleOperand::Unknown(r)
                            }
                        };
                        let op = if matches!(instr.opcode(), OpCode::Add | OpCode::AddImm) {
                            3
                        } else {
                            4
                        };
                        emit_double_binary(&mut ops, d, lhs, rhs, op, miss_target, None);
                    } else if contract_slot.is_some()
                        && matches!(instr.opcode(), OpCode::Add | OpCode::Sub)
                        && (contract_slot == Some(l) || contract_slot == Some(reg(2)?))
                    {
                        let r = reg(2)?;
                        if contract_slot == Some(l) {
                            dynasm!(ops ; mov r9d, r11d);
                            if contract_slot == Some(r) {
                                dynasm!(ops ; mov r10d, r11d);
                            } else {
                                load_smi!(r, r10, numeric_slow);
                            }
                        } else {
                            load_smi!(l, r9, numeric_slow);
                            dynasm!(ops ; mov r10d, r11d);
                        }
                        if instr.opcode() == OpCode::Add {
                            dynasm!(ops ; add r9d, r10d);
                        } else {
                            dynasm!(ops ; sub r9d, r10d);
                        }
                        dynasm!(ops ; jo =>numeric_slow ; mov rax, QWORD tag
                            ; or rax, r9 ; mov QWORD [rcx+d], rax);
                    } else if codegen == Codegen::C {
                        stencil_count += 1;
                        let immediate = matches!(instr.opcode(), OpCode::AddImm | OpCode::SubImm);
                        let r = if immediate {
                            instr.get_raw_operand_signed(2) as i32
                        } else {
                            reg(2)?
                        };
                        match instr.opcode() {
                            // Known-immediate supernode: LoadImmediate
                            // + Add/Sub uses the immediate stencil,
                            // skipping the rhs slot load/tag check.
                            OpCode::Add if imm_known.contains_key(&r) => c_add_imm(
                                &mut ops,
                                d,
                                l,
                                imm_known[&r],
                                smi_tag,
                                tag,
                                numeric_slow,
                                numeric_slow,
                            ),
                            OpCode::Sub if imm_known.contains_key(&r) => c_sub_imm(
                                &mut ops,
                                d,
                                l,
                                imm_known[&r],
                                smi_tag,
                                tag,
                                numeric_slow,
                                numeric_slow,
                            ),
                            OpCode::Add => c_add_reg(
                                &mut ops,
                                d,
                                l,
                                r,
                                smi_tag,
                                tag,
                                numeric_slow,
                                numeric_slow,
                            ),
                            OpCode::Sub => c_sub_reg(
                                &mut ops,
                                d,
                                l,
                                r,
                                smi_tag,
                                tag,
                                numeric_slow,
                                numeric_slow,
                            ),
                            OpCode::AddImm => c_add_imm(
                                &mut ops,
                                d,
                                l,
                                r,
                                smi_tag,
                                tag,
                                numeric_slow,
                                numeric_slow,
                            ),
                            _ => c_sub_imm(
                                &mut ops,
                                d,
                                l,
                                r,
                                smi_tag,
                                tag,
                                numeric_slow,
                                numeric_slow,
                            ),
                        }
                    } else if codegen == Codegen::B {
                        stencil_count += 1;
                        let immediate = matches!(instr.opcode(), OpCode::AddImm | OpCode::SubImm);
                        let template = match instr.opcode() {
                            OpCode::Add => B_BINARY_ADD_REG,
                            OpCode::Sub => B_BINARY_SUB_REG,
                            OpCode::AddImm => B_BINARY_ADD_IMM,
                            _ => B_BINARY_SUB_IMM,
                        };
                        let mut scratch = [0u8; 128];
                        let bytes = &mut scratch[..template.len()];
                        bytes.copy_from_slice(template);
                        let mut patch = |at: usize, value: &[u8]| {
                            bytes[at..at + value.len()].copy_from_slice(value)
                        };
                        patch(3, &l.to_le_bytes());
                        patch(17, &smi_tag.to_le_bytes());
                        if immediate {
                            patch(32, &(instr.get_raw_operand_signed(2) as i32).to_le_bytes());
                        } else {
                            patch(33, &reg(2)?.to_le_bytes());
                            patch(47, &smi_tag.to_le_bytes());
                        }
                        let overflow = if immediate { 39 } else { 63 };
                        let store = overflow + 6;
                        patch(store + 2, &tag.to_le_bytes());
                        patch(store + 16, &d.to_le_bytes());
                        ops.extend(bytes[..21].iter().copied());
                        dynasm!(ops ; jne =>numeric_slow);
                        if immediate {
                            ops.extend(bytes[27..overflow].iter().copied());
                        } else {
                            ops.extend(bytes[27..51].iter().copied());
                            dynasm!(ops ; jne =>numeric_slow);
                            ops.extend(bytes[57..overflow].iter().copied());
                        }
                        dynasm!(ops ; jo =>numeric_slow);
                        ops.extend(bytes[store..].iter().copied());
                    } else {
                        load_smi!(l, r9, numeric_slow);
                        if matches!(instr.opcode(), OpCode::Add | OpCode::Sub) {
                            let r = reg(2)?;
                            load_smi!(r, r10, numeric_slow);
                        } else {
                            let v = instr.get_raw_operand_signed(2) as i32;
                            dynasm!(ops ; mov r10d, v);
                        }
                        if matches!(instr.opcode(), OpCode::Add | OpCode::AddImm) {
                            dynasm!(ops ; add r9d, r10d);
                        } else {
                            dynasm!(ops ; sub r9d, r10d);
                        }
                        dynasm!(ops ; jo =>numeric_slow ; mov rax, QWORD tag ; or rax, r9 ; mov QWORD [rcx+d], rax);
                    }
                }
                Route::Mul => {
                    let d = reg(0)?;
                    let l = reg(1)?;
                    let double_path = double_delay
                        && contract_slot != Some(d)
                        && (must_double(d)
                            || double_known.contains(&l)
                            || (instr.opcode() == OpCode::Mul && double_known.contains(&reg(2)?)));
                    if double_path {
                        let lhs = if let Some(&bits) = const_double_known.get(&l) {
                            DoubleOperand::ConstDouble(bits)
                        } else if double_known.contains(&l) {
                            DoubleOperand::Proven(l)
                        } else if let Some(&imm) = imm_known.get(&l) {
                            DoubleOperand::Imm(imm)
                        } else {
                            DoubleOperand::Unknown(l)
                        };
                        let rhs = if instr.opcode() == OpCode::MulImm {
                            DoubleOperand::Imm(instr.get_raw_operand_signed(2) as i32)
                        } else {
                            let r = reg(2)?;
                            if let Some(&bits) = const_double_known.get(&r) {
                                DoubleOperand::ConstDouble(bits)
                            } else if double_known.contains(&r) {
                                DoubleOperand::Proven(r)
                            } else if let Some(&imm) = imm_known.get(&r) {
                                DoubleOperand::Imm(imm)
                            } else {
                                DoubleOperand::Unknown(r)
                            }
                        };
                        emit_double_binary(&mut ops, d, lhs, rhs, 5, miss_target, None);
                    } else if codegen == Codegen::C {
                        stencil_count += 1;
                        if instr.opcode() == OpCode::Mul && imm_known.contains_key(&reg(2)?) {
                            c_mul_imm(
                                &mut ops,
                                d,
                                l,
                                imm_known[&reg(2)?],
                                smi_tag,
                                tag,
                                numeric_slow,
                            );
                        } else if instr.opcode() == OpCode::Mul {
                            c_mul_reg(&mut ops, d, l, reg(2)?, smi_tag, tag, numeric_slow);
                        } else {
                            c_mul_imm(
                                &mut ops,
                                d,
                                l,
                                instr.get_raw_operand_signed(2) as i32,
                                smi_tag,
                                tag,
                                numeric_slow,
                            );
                        }
                    } else {
                        load_smi!(l, r9, numeric_slow);
                        if instr.opcode() == OpCode::Mul {
                            let r = reg(2)?;
                            load_smi!(r, r10, numeric_slow);
                        } else {
                            let v = instr.get_raw_operand_signed(2) as i32;
                            dynasm!(ops ; mov r10d, v);
                        }
                        // A zero product with opposite signs is negative zero in JS.
                        let nonzero = ops.new_dynamic_label();
                        dynasm!(ops ; mov r8d, r9d ; xor r8d, r10d
                        ; imul r9d, r10d ; jo =>numeric_slow
                        ; test r9d, r9d ; jnz =>nonzero
                        ; test r8d, r8d ; js =>numeric_slow
                        ; =>nonzero ; mov rax, QWORD tag ; or rax, r9
                        ; mov QWORD [rcx+d], rax);
                    }
                }
                Route::LogNot => {
                    let d = reg(0)?;
                    let source = reg(1)?;
                    let helper = jit_log_not as *const () as i64;
                    let slow = ops.new_dynamic_label();
                    let bool_path = ops.new_dynamic_label();
                    let smi_path = ops.new_dynamic_label();
                    let nullish_path = ops.new_dynamic_label();
                    let done = ops.new_dynamic_label();
                    let true_bits = Value::bool(true).as_raw_bits() as i64;
                    let false_bits = Value::bool(false).as_raw_bits() as i64;
                    dynasm!(ops ; mov rax, QWORD [rcx+source] ; mov r8, rax
                        ; shr r8, BYTE 48
                        ; cmp r8d, 0x8003 ; je =>bool_path
                        ; cmp r8d, 0x8001 ; je =>smi_path
                        ; and r8d, 0xfffd ; cmp r8d, 0x8004 ; je =>nullish_path
                        ; jmp =>slow
                        ; =>bool_path ; cmp eax, BYTE 1 ; ja =>slow
                        ; xor rax, BYTE 1 ; mov QWORD [rcx+d], rax ; jmp =>done
                        ; =>smi_path ; test eax, eax ; sete r9b ; movzx r9d, r9b
                        ; mov rax, QWORD false_bits ; or rax, r9
                        ; mov QWORD [rcx+d], rax ; jmp =>done
                        ; =>nullish_path ; mov rax, QWORD true_bits
                        ; mov QWORD [rcx+d], rax
                        ; =>done);
                    cold.push(ColdBlock::LogNot {
                        label: slow,
                        dest: d,
                        source,
                        helper,
                        after: instructions
                            .get(index + 1)
                            .map(|(_, next_pc, _)| labels[next_pc]),
                    });
                }
                Route::Relational => {
                    let d = reg(0)?;
                    let l = reg(1)?;
                    let r = reg(2)?;
                    // Double compare: bool materializes and a fused
                    // branch simply falls through to the branch
                    // instruction (budget charge already moved).
                    let double_path =
                        double_delay && (double_known.contains(&l) || double_known.contains(&r));
                    if double_path {
                        let lhs = if let Some(&bits) = const_double_known.get(&l) {
                            DoubleOperand::ConstDouble(bits)
                        } else if double_known.contains(&l) {
                            DoubleOperand::Proven(l)
                        } else if let Some(&imm) = imm_known.get(&l) {
                            DoubleOperand::Imm(imm)
                        } else {
                            DoubleOperand::Unknown(l)
                        };
                        let rhs = if let Some(&bits) = const_double_known.get(&r) {
                            DoubleOperand::ConstDouble(bits)
                        } else if double_known.contains(&r) {
                            DoubleOperand::Proven(r)
                        } else if let Some(&imm) = imm_known.get(&r) {
                            DoubleOperand::Imm(imm)
                        } else {
                            DoubleOperand::Unknown(r)
                        };
                        let op = match instr.opcode() {
                            OpCode::LessThan => 6,
                            OpCode::LessThanOrEqual => 7,
                            OpCode::GreaterThan => 8,
                            _ => 9,
                        };
                        let fused = fused_branch.get(&index).map(|&(target_pc, jump_on_true)| {
                            let target = match (loop_contract, contract_body_label) {
                                (Some((_, _, _, head_pc)), Some(body_label))
                                    if head_pc == target_pc && contract_slot.is_some() =>
                                {
                                    body_label
                                }
                                _ => labels[&target_pc],
                            };
                            (target, labels[&instructions[index + 2].1], jump_on_true)
                        });
                        emit_double_binary(&mut ops, d, lhs, rhs, op, miss_target, fused);
                    } else if let Some(&imm) = imm_known.get(&r) {
                        if contract_slot == Some(l) {
                            dynasm!(ops ; cmp r11d, imm);
                        } else {
                            load_smi!(l, r9, numeric_slow);
                            dynasm!(ops ; cmp r9d, imm);
                        }
                        match instr.opcode() {
                            OpCode::LessThan => dynasm!(ops ; setl r9b),
                            OpCode::LessThanOrEqual => dynasm!(ops ; setle r9b),
                            OpCode::GreaterThan => dynasm!(ops ; setg r9b),
                            OpCode::GreaterThanOrEqual => dynasm!(ops ; setge r9b),
                            _ => unreachable!(),
                        }
                        let false_bits = Value::bool(false).as_raw_bits() as i64;
                        dynasm!(ops ; movzx r9d, r9b ; mov rax, QWORD false_bits ; lea rax, [rax+r9] ; mov QWORD [rcx+d], rax);
                        if let Some(&(target_pc, jump_on_true)) = fused_branch.get(&index) {
                            let target = match (loop_contract, contract_body_label) {
                                (Some((_, _, _, head_pc)), Some(body_label))
                                    if head_pc == target_pc && contract_slot.is_some() =>
                                {
                                    body_label
                                }
                                _ => labels[&target_pc],
                            };
                            let next = labels[&instructions[index + 2].1];
                            let (taken, other) = if jump_on_true {
                                (target, next)
                            } else {
                                (next, target)
                            };
                            match instr.opcode() {
                                OpCode::LessThan => dynasm!(ops ; jl =>taken),
                                OpCode::LessThanOrEqual => dynasm!(ops ; jle =>taken),
                                OpCode::GreaterThan => dynasm!(ops ; jg =>taken),
                                OpCode::GreaterThanOrEqual => dynasm!(ops ; jge =>taken),
                                _ => unreachable!(),
                            }
                            dynasm!(ops ; jmp =>other);
                        }
                    } else if codegen == Codegen::A {
                        load_smi!(l, r9, numeric_slow);
                        load_smi!(r, r10, numeric_slow);
                    } else if codegen == Codegen::C {
                        stencil_count += 1;
                        c_compare_load(&mut ops, l, r, smi_tag, numeric_slow);
                    } else {
                        stencil_count += 1;
                        let (load, left, right) = (B_LOAD, B_LEFT, B_RIGHT);
                        stencil(
                            &mut ops,
                            load,
                            &[(3, &l.to_le_bytes()), (17, &smi_tag.to_le_bytes())],
                        );
                        dynasm!(ops ; jne =>numeric_slow);
                        stencil(&mut ops, left, &[]);
                        stencil(
                            &mut ops,
                            load,
                            &[(3, &r.to_le_bytes()), (17, &smi_tag.to_le_bytes())],
                        );
                        dynasm!(ops ; jne =>numeric_slow);
                        stencil(&mut ops, right, &[]);
                    }
                    if !double_path && !imm_known.contains_key(&r) {
                        dynasm!(ops ; cmp r9d, r10d);
                        match instr.opcode() {
                            OpCode::LessThan => dynasm!(ops ; setl r9b),
                            OpCode::LessThanOrEqual => dynasm!(ops ; setle r9b),
                            OpCode::GreaterThan => dynasm!(ops ; setg r9b),
                            OpCode::GreaterThanOrEqual => dynasm!(ops ; setge r9b),
                            _ => unreachable!(),
                        }
                        let false_bits = Value::bool(false).as_raw_bits() as i64;
                        dynasm!(ops ; movzx r9d, r9b ; mov rax, QWORD false_bits ; lea rax, [rax+r9] ; mov QWORD [rcx+d], rax);
                    }
                    if !double_path
                        && !imm_known.contains_key(&r)
                        && let Some(&(target_pc, jump_on_true)) = fused_branch.get(&index)
                    {
                        let target = match (loop_contract, contract_body_label) {
                            (Some((_, _, _, head_pc)), Some(body_label))
                                if head_pc == target_pc && contract_slot.is_some() =>
                            {
                                body_label
                            }
                            _ => labels[&target_pc],
                        };
                        let next = labels[&instructions[index + 2].1];
                        let (taken, other) = if jump_on_true {
                            (target, next)
                        } else {
                            (next, target)
                        };
                        match instr.opcode() {
                            OpCode::LessThan => dynasm!(ops ; jl =>taken),
                            OpCode::LessThanOrEqual => dynasm!(ops ; jle =>taken),
                            OpCode::GreaterThan => dynasm!(ops ; jg =>taken),
                            OpCode::GreaterThanOrEqual => dynasm!(ops ; jge =>taken),
                            _ => unreachable!(),
                        }
                        dynasm!(ops ; jmp =>other);
                    }
                }
                Route::Jump => {
                    let mut target = pc.checked_add_signed(get_jump_offset(function, instr)?)?;
                    // Jump threading: follow Jump->Jump chains, and
                    // when the final target is a JumpTrue/JumpFalse,
                    // emit a copy of the branch test here instead of
                    // jumping to it (garuby opt-5 analogue). The
                    // branch instruction remains for other entries.
                    let mut threaded_branch = None;
                    let loop_ranges = [
                        loop_contract.map(|(head, backedge, _, _)| (head, backedge)),
                        double_loop
                            .as_ref()
                            .map(|(head, backedge, _, _)| (*head, *backedge)),
                    ];
                    let loop_ranges: Vec<_> = loop_ranges.into_iter().flatten().collect();
                    if !collect_stats {
                        for _ in 0..8 {
                            let Ok(idx) =
                                instructions.binary_search_by_key(&target, |(_, p, _)| *p)
                            else {
                                break;
                            };
                            let (target_instr, target_pc, target_route) = instructions[idx];
                            if target_route == Route::Jump {
                                let Some(next) = get_jump_offset(function, target_instr)
                                    .and_then(|delta| target_pc.checked_add_signed(delta))
                                else {
                                    break;
                                };
                                if next == target {
                                    break;
                                }
                                target = next;
                                continue;
                            }
                            if target_route == Route::Branch
                                && matches!(
                                    target_instr.opcode(),
                                    OpCode::JumpTrue | OpCode::JumpFalse
                                )
                                && instructions.get(idx + 1).is_some()
                                && let Some(delta) =
                                    get_jump_offset(function, target_instr)
                                && let Some(branch_target) =
                                    target_pc.checked_add_signed(delta)
                                && labels.contains_key(&branch_target)
                                // A loop head has setup that a jump from
                                // outside must not skip.
                                && !loop_ranges.iter().any(|&(head, backedge)| {
                                    head == idx && !(head..=backedge).contains(&index)
                                })
                            {
                                threaded_branch = Some((idx, target_pc, branch_target));
                            }
                            break;
                        }
                    }
                    if let Some((branch_idx, branch_pc, branch_target)) = threaded_branch {
                        let branch_instr = instructions[branch_idx].0;
                        let c =
                            i32::try_from(branch_instr.get_raw_operand_signed(0).checked_mul(8)?)
                                .ok()?;
                        let budget_label = ops.new_dynamic_label();
                        exits.push(Exit {
                            kind: BUDGET,
                            label: budget_label,
                            pc: branch_pc,
                            refund: 0,
                        });
                        let taken = labels[&branch_target];
                        let fallthrough = labels[&instructions[branch_idx + 1].1];
                        let (on_true, on_false) = if branch_instr.opcode() == OpCode::JumpTrue {
                            (taken, fallthrough)
                        } else {
                            (fallthrough, taken)
                        };
                        dynasm!(ops ; dec edx ; js =>budget_label);
                        if bool_known.contains(&c) {
                            dynasm!(ops ; mov eax, DWORD [rcx+c] ; test eax, eax
                                ; je =>on_false ; jmp =>on_true);
                        } else {
                            let branch_label = labels[&branch_pc];
                            dynasm!(ops ; mov rax, QWORD [rcx+c] ; mov r8, rax
                                ; shr r8, BYTE 48 ; cmp r8d, 0x8003
                                ; jne =>branch_label
                                ; test eax, eax ; je =>on_false ; jmp =>on_true);
                        }
                    } else if let Some((head, backedge, head_pc, body_label)) =
                        match (&double_loop, double_body_label) {
                            (Some((head, backedge, head_pc, _)), Some(body_label))
                                if index == *backedge && target == *head_pc =>
                            {
                                Some((*head, *backedge, *head_pc, body_label))
                            }
                            _ => match (loop_contract, contract_body_label) {
                                (Some((head, backedge, _, head_pc)), Some(body_label))
                                    if index == backedge && target == head_pc =>
                                {
                                    Some((head, backedge, head_pc, body_label))
                                }
                                _ => None,
                            },
                        }
                    {
                        let _ = backedge;
                        let (head_charge, _) = budget_plan[head];
                        let budget_label = ops.new_dynamic_label();
                        exits.push(Exit {
                            kind: BUDGET,
                            label: budget_label,
                            pc: head_pc,
                            refund: if head_charge > 1 { head_charge } else { 0 },
                        });
                        match head_charge {
                            0 => {}
                            1 => dynasm!(ops ; dec edx ; js =>budget_label),
                            n => dynasm!(ops ; sub edx, n ; js =>budget_label),
                        }
                        dynasm!(ops ; jmp =>body_label);
                    } else if let Some(target_label) = labels.get(&target) {
                        if collect_stats && target < pc {
                            dynasm!(ops ; mov r8, QWORD [rsp+56] ; inc QWORD [r8 + backedges_offset]);
                            let skip = ops.new_dynamic_label();
                            let target_pc = target as i32;
                            dynasm!(ops ; cmp QWORD [r8 + activation_pc_offset], target_pc ; jne =>skip
                                ; inc QWORD [r8 + entry_backedges_offset] ; =>skip);
                        }
                        dynasm!(ops ; jmp =>*target_label);
                    } else {
                        dynasm!(ops ; jmp =>fallback);
                    }
                }
                Route::Branch | Route::TruthinessBranch => {
                    let c = reg(0)?;
                    let target = pc.checked_add_signed(get_jump_offset(function, instr)?)?;
                    let backwards = target < pc;
                    let target_pc = target as i32;
                    let target = *labels.get(&target)?;
                    let fallthrough = ops.new_dynamic_label();
                    let false_value = ops.new_dynamic_label();
                    let false_bits = Value::bool(false).as_raw_bits() as i64;
                    let true_bits = Value::bool(true).as_raw_bits() as i64;
                    let nullish_branch = matches!(
                        instr.opcode(),
                        OpCode::JumpNotUndefined
                            | OpCode::JumpNotUndefinedConstant
                            | OpCode::JumpNullish
                            | OpCode::JumpNullishConstant
                            | OpCode::JumpNotNullish
                            | OpCode::JumpNotNullishConstant
                    );
                    let jump_on_true = matches!(
                        instr.opcode(),
                        OpCode::JumpTrue
                            | OpCode::JumpToBooleanTrue
                            | OpCode::JumpTrueConstant
                            | OpCode::JumpToBooleanTrueConstant
                            | OpCode::JumpNotUndefined
                            | OpCode::JumpNotUndefinedConstant
                            | OpCode::JumpNullish
                            | OpCode::JumpNullishConstant
                            | OpCode::JumpNotNullish
                            | OpCode::JumpNotNullishConstant
                    );
                    if !nullish_branch && bool_known.contains(&c) {
                        dynasm!(ops ; mov eax, DWORD [rcx+c] ; test eax, eax
                            ; je =>false_value);
                    } else if nullish_branch {
                        // Tag checks: undefined 0x8006; nullish tags mask
                        // (0xfffd) to null's 0x8004. See Value encoding.
                        if codegen == Codegen::C {
                            stencil_count += 1;
                            match instr.opcode() {
                                OpCode::JumpNotUndefined | OpCode::JumpNotUndefinedConstant => {
                                    c_not_undefined(&mut ops, c, 0x8006, false_value)
                                }
                                OpCode::JumpNullish | OpCode::JumpNullishConstant => {
                                    c_nullish(&mut ops, c, 0x8004, false_value)
                                }
                                _ => c_not_nullish(&mut ops, c, 0x8004, false_value),
                            }
                        } else {
                            dynasm!(ops ; mov rax, QWORD [rcx+c] ; mov r8, rax
                                ; shr r8, BYTE 48);
                            match instr.opcode() {
                                OpCode::JumpNotUndefined | OpCode::JumpNotUndefinedConstant => {
                                    dynasm!(ops ; cmp r8d, 0x8006 ; je =>false_value);
                                }
                                OpCode::JumpNullish | OpCode::JumpNullishConstant => {
                                    dynasm!(ops ; and r8d, 0xfffd ; cmp r8d, 0x8004
                                        ; jne =>false_value);
                                }
                                _ => {
                                    dynasm!(ops ; and r8d, 0xfffd ; cmp r8d, 0x8004
                                        ; je =>false_value);
                                }
                            }
                        }
                    } else if route == Route::TruthinessBranch {
                        let truthy = ops.new_dynamic_label();
                        let slow = ops.new_dynamic_label();
                        dynasm!(ops ; mov rax, QWORD [rcx+c] ; mov r8, QWORD false_bits
                            ; cmp rax, r8 ; je =>false_value ; mov r8, QWORD true_bits
                            ; cmp rax, r8 ; jne =>slow ; =>truthy);
                        cold.push(ColdBlock::Truthiness {
                            label: slow,
                            slot: c,
                            false_value,
                            truthy,
                        });
                    } else if codegen == Codegen::A {
                        dynasm!(ops ; mov rax, QWORD [rcx+c] ; mov r8, rax ; shr r8, BYTE 48
                            ; cmp r8d, 0x8003 ; jne =>fallback
                            ; test eax, eax ; je =>false_value
                            ; cmp eax, BYTE 1 ; jne =>fallback);
                    } else if codegen == Codegen::C {
                        stencil_count += 1;
                        c_branch(&mut ops, c, 0x8003, false_value, fallback);
                    } else {
                        stencil_count += 1;
                        let template = B_BRANCH;
                        let mut scratch = [0u8; 128];
                        let bytes = &mut scratch[..template.len()];
                        bytes.copy_from_slice(template);
                        bytes[3..7].copy_from_slice(&c.to_le_bytes());
                        bytes[9..17].copy_from_slice(&false_bits.to_le_bytes());
                        bytes[28..36].copy_from_slice(&true_bits.to_le_bytes());
                        ops.extend(bytes[..20].iter().copied());
                        dynasm!(ops ; je =>false_value);
                        ops.extend(bytes[26..39].iter().copied());
                        dynasm!(ops ; jne =>fallback);
                    }
                    if jump_on_true {
                        if collect_stats && backwards {
                            dynasm!(ops ; mov r8, QWORD [rsp+56] ; inc QWORD [r8 + backedges_offset]);
                            let skip = ops.new_dynamic_label();
                            dynasm!(ops ; cmp QWORD [r8 + activation_pc_offset], target_pc ; jne =>skip
                                ; inc QWORD [r8 + entry_backedges_offset] ; =>skip);
                        }
                        dynasm!(ops ; jmp =>target);
                    } else {
                        dynasm!(ops ; jmp =>fallthrough);
                    }
                    dynasm!(ops ; =>false_value);
                    if !jump_on_true {
                        if collect_stats && backwards {
                            dynasm!(ops ; mov r8, QWORD [rsp+56] ; inc QWORD [r8 + backedges_offset]);
                            let skip = ops.new_dynamic_label();
                            dynasm!(ops ; cmp QWORD [r8 + activation_pc_offset], target_pc ; jne =>skip
                                ; inc QWORD [r8 + entry_backedges_offset] ; =>skip);
                        }
                        dynasm!(ops ; jmp =>target);
                    }
                    dynasm!(ops ; =>fallthrough);
                }
                Route::Vm => {
                    dynasm!(ops ; jmp =>unsupported);
                }
            }
            // Cold exits for this instruction are emitted after the hot
            // code; the fallthrough path is just the next instruction.
            if matches!(route, Route::AddSub | Route::Mul | Route::Relational) {
                let immediate = matches!(
                    instr.opcode(),
                    OpCode::DivImm
                        | OpCode::RemImm
                        | OpCode::AddImm
                        | OpCode::SubImm
                        | OpCode::MulImm
                );
                let op = match instr.opcode() {
                    OpCode::Div | OpCode::DivImm => 0,
                    OpCode::Rem | OpCode::RemImm => 1,
                    OpCode::Exp => 2,
                    OpCode::Add | OpCode::AddImm => 3,
                    OpCode::Sub | OpCode::SubImm => 4,
                    OpCode::Mul | OpCode::MulImm => 5,
                    OpCode::LessThan => 6,
                    OpCode::LessThanOrEqual => 7,
                    OpCode::GreaterThan => 8,
                    OpCode::GreaterThanOrEqual => 9,
                    _ => unreachable!(),
                };
                cold.push(ColdBlock::Numeric {
                    label: numeric_slow,
                    fallback: miss_target,
                    dest: reg(0)?,
                    lhs: reg(1)?,
                    string_add: (op == 3 && !immediate && numeric_miss.is_some())
                        .then(|| collected!()),
                    in_loop: in_loop[index],
                    string_chain: op == 3
                        && instructions.get(index + 1).is_some_and(|(next, _, _)| {
                            next.opcode() == OpCode::Add
                                && next.get_raw_operand_signed(1) == instr.get_raw_operand_signed(0)
                        }),
                    rhs: if immediate {
                        Ok(Value::number(instr.get_raw_operand_signed(2) as i32).as_raw_bits()
                            as i64)
                    } else {
                        Err(reg(2)?)
                    },
                    op,
                    after: instructions
                        .get(index + 1)
                        .map(|(_, next_pc, _)| labels[next_pc]),
                });
            }
            if let Some(label) = numeric_miss {
                let successor_pc = instructions[index + 1].1;
                cold.push(ColdBlock::NumericMiss {
                    label,
                    pc,
                    refund,
                    successor: labels[&successor_pc],
                    after_pc: i32::try_from(successor_pc).ok()?,
                });
            }
            {
                // CSE maintenance (see cse_reads declaration).
                if route == Route::SlotAccess && instr.opcode() == OpCode::GetNamedProperty {
                    cse_reads.clear();
                    // A getter runs on every read.
                    if let (Some(dest), Some(object)) = (reg(0), reg(1))
                        && dest != object
                        && getter_plan(pc).is_none()
                    {
                        cse_reads.insert((object, instr.get_raw_operand_unsigned(3)), dest);
                    }
                } else if route.uses_helper()
                    || matches!(
                        route,
                        Route::Call
                            | Route::GeneralCall
                            | Route::Effectful
                            | Route::Store
                            | Route::DenseStore
                    )
                {
                    cse_reads.clear();
                } else if instr.num_operands() > 0
                    && let Some(written) = reg(0)
                    && !matches!(
                        route,
                        Route::Branch
                            | Route::TruthinessBranch
                            | Route::Jump
                            | Route::Return
                            | Route::Raise
                            | Route::Suspend
                            | Route::CheckEmpty
                            | Route::Vm
                    )
                {
                    cse_reads.retain(|(object, _), value| *object != written && *value != written);
                }
                // Fact update: unconditional producers set a fact,
                // any other write to a slot drops it. Store/Branch/
                // Jump/Return/Raise/Suspend/CheckEmpty write no slot.
                let dest = match route {
                    Route::Store
                    | Route::DenseStore
                    | Route::Branch
                    | Route::TruthinessBranch
                    | Route::Jump
                    | Route::Return
                    | Route::Raise
                    | Route::Suspend
                    | Route::CheckEmpty
                    | Route::Vm => None,
                    Route::ScopeOp
                        if matches!(instr.opcode(), OpCode::StoreToScope | OpCode::PopScope) =>
                    {
                        None
                    }
                    _ if instr.num_operands() > 0 => reg(0),
                    _ => None,
                };
                if route.uses_helper()
                    || matches!(
                        route,
                        Route::Call
                            | Route::GeneralCall
                            | Route::Effectful
                            | Route::Store
                            | Route::DenseStore
                    )
                {
                    // Helper/JS execution can mutate aliased slots
                    // (arguments, with-scope, captured variables via
                    // setters), and the successor may be entered
                    // directly as a return/resume continuation
                    // without executing the preceding instructions.
                    smi_known.clear();
                    bool_known.clear();
                    imm_known.clear();
                    double_known.clear();
                    const_double_known.clear();
                    noncanonical.clear();
                } else if dead_writes.contains(&index) {
                    if let Some(dest) = dest {
                        smi_known.remove(&dest);
                        bool_known.remove(&dest);
                        imm_known.remove(&dest);
                        double_known.remove(&dest);
                        const_double_known.remove(&dest);
                        noncanonical.remove(&dest);
                    }
                } else if let Some(dest) = dest {
                    // Constant-folding facts: both operands known
                    // immediates => result immediate known, so a
                    // later consumer can use the immediate form.
                    let lhs_imm = if instr.num_operands() > 1 {
                        reg(1).and_then(|slot| imm_known.get(&slot).copied())
                    } else {
                        None
                    };
                    let rhs_imm = if instr.num_operands() > 2 {
                        reg(2).and_then(|slot| imm_known.get(&slot).copied())
                    } else {
                        None
                    };
                    let dest_imm = imm_known.get(&dest).copied();
                    let lhs_double = double_delay
                        && instr.num_operands() > 1
                        && reg(1).is_some_and(|slot| double_known.contains(&slot));
                    let rhs_double = double_delay
                        && matches!(
                            instr.opcode(),
                            OpCode::Add | OpCode::Sub | OpCode::Mul | OpCode::Div
                        )
                        && reg(2).is_some_and(|slot| double_known.contains(&slot));
                    let dest_double = double_delay && double_known.contains(&dest);
                    let source_double = double_delay
                        && matches!(route, Route::Mov)
                        && instr.num_operands() > 1
                        && reg(1).is_some_and(|slot| double_known.contains(&slot));
                    let source_noncanonical = matches!(route, Route::Mov)
                        && instr.num_operands() > 1
                        && reg(1).is_some_and(|slot| noncanonical.contains(&slot));
                    smi_known.remove(&dest);
                    bool_known.remove(&dest);
                    imm_known.remove(&dest);
                    let source_const_double =
                        if matches!(route, Route::Mov) && instr.num_operands() > 1 {
                            reg(1).and_then(|slot| const_double_known.get(&slot).copied())
                        } else {
                            None
                        };
                    double_known.remove(&dest);
                    const_double_known.remove(&dest);
                    noncanonical.remove(&dest);
                    match route {
                        Route::Immediate => {
                            smi_known.insert(dest);
                            imm_known.insert(dest, instr.get_raw_operand_signed(1) as i32);
                        }
                        Route::BitNot => {
                            smi_known.insert(dest);
                        }
                        Route::Bitwise
                            if !matches!(
                                instr.opcode(),
                                OpCode::ShiftRightLogical | OpCode::ShiftRightLogicalImm
                            ) =>
                        {
                            smi_known.insert(dest);
                        }
                        Route::Mov => {
                            if instr.num_operands() > 1
                                && let Some(source) = reg(1)
                            {
                                if smi_known.contains(&source) {
                                    smi_known.insert(dest);
                                }
                                if bool_known.contains(&source) {
                                    bool_known.insert(dest);
                                }
                                if let Some(&value) = imm_known.get(&source) {
                                    imm_known.insert(dest, value);
                                }
                            }
                            if source_double || must_double(dest) {
                                double_known.insert(dest);
                            }
                            if source_noncanonical || must_double(dest) {
                                noncanonical.insert(dest);
                            }
                            if let Some(bits) = source_const_double {
                                const_double_known.insert(dest, bits);
                            }
                        }
                        Route::SlotAccess if is_double_constant(instr) => {
                            if double_delay {
                                double_known.insert(dest);
                                if let Some(table) = function.constant_table_ptr() {
                                    let value =
                                        table.get_constant(instr.get_raw_operand_unsigned(1));
                                    const_double_known
                                        .insert(dest, value.as_number().to_bits() as i64);
                                }
                            }
                        }
                        Route::Literal
                            if matches!(instr.opcode(), OpCode::LoadTrue | OpCode::LoadFalse) =>
                        {
                            bool_known.insert(dest);
                        }
                        Route::Relational
                        | Route::Compare
                        | Route::StrictCompare
                        | Route::LogNot => {
                            bool_known.insert(dest);
                        }
                        Route::IncDec => {
                            if dest_double {
                                double_known.insert(dest);
                                noncanonical.insert(dest);
                            } else {
                                smi_known.insert(dest);
                            }
                            if let Some(value) = dest_imm {
                                let folded = if instr.opcode() == OpCode::Inc {
                                    value.checked_add(1)
                                } else {
                                    value.checked_sub(1)
                                };
                                if let Some(folded) = folded {
                                    imm_known.insert(dest, folded);
                                }
                            }
                        }
                        Route::AddSub | Route::Mul | Route::Bitwise => {
                            if (lhs_double || rhs_double || must_double(dest))
                                && matches!(route, Route::AddSub | Route::Mul)
                            {
                                double_known.insert(dest);
                                noncanonical.insert(dest);
                            } else if let (Some(lhs), Some(rhs)) = (lhs_imm, rhs_imm) {
                                let folded = match instr.opcode() {
                                    OpCode::Add => lhs.checked_add(rhs),
                                    OpCode::Sub => lhs.checked_sub(rhs),
                                    OpCode::Mul => lhs.checked_mul(rhs),
                                    OpCode::BitAnd => Some(lhs & rhs),
                                    OpCode::BitOr => Some(lhs | rhs),
                                    OpCode::BitXor => Some(lhs ^ rhs),
                                    OpCode::ShiftLeft => Some(lhs << (rhs & 31)),
                                    OpCode::ShiftRightArithmetic => Some(lhs >> (rhs & 31)),
                                    _ => None,
                                };
                                if let Some(folded) = folded {
                                    smi_known.insert(dest);
                                    imm_known.insert(dest, folded);
                                }
                            }
                        }
                        Route::NumberBinary
                            if matches!(instr.opcode(), OpCode::Div | OpCode::DivImm)
                                && (lhs_double || rhs_double || must_double(dest)) =>
                        {
                            double_known.insert(dest);
                            noncanonical.insert(dest);
                        }
                        _ => {}
                    }
                }
            }
            if let Some(label) = collected {
                // The instruction is done, so leave between instructions
                // like a budget exit does.
                let successor_pc = instructions[index + 1].1;
                exits.push(Exit { label, kind: 2, pc: successor_pc, refund });
            }
            // Most of these branch to blocks of their own when they miss. Guards of
            // specialized loops are emitted at the head, whatever its route.
            let has_fallback = !matches!(
                route,
                Route::SlotAccess
                    | Route::Immediate
                    | Route::Literal
                    | Route::Jump
                    | Route::Call
                    | Route::GeneralCall
                    | Route::Effectful
                    | Route::Store
                    | Route::Return
                    | Route::Raise
                    | Route::Suspend
                    | Route::Vm
            ) || loop_contract
                .as_ref()
                .is_some_and(|(head, _, _, _)| index == *head)
                || double_loop
                    .as_ref()
                    .is_some_and(|(head, _, _, _)| index == *head);
            if has_fallback {
                exits.push(Exit { label: fallback, kind: 1, pc, refund });
            }
            if route == Route::Vm {
                exits.push(Exit { label: unsupported, kind: 3, pc, refund });
            }
            if charge > 0 {
                exits.push(Exit {
                    kind: BUDGET,
                    label: budget,
                    pc,
                    refund: if charge > 1 { charge } else { 0 },
                });
            }
        }
        // The final instruction cannot fall through, as checked above. Trap if
        // this invariant is ever broken instead of retrying a completed opcode.
        dynasm!(ops ; =>trap ; ud2);
        if let Some(entry) = typed_get {
            emit_typed_array_get(&mut ops, entry);
        }
        if let Some(entry) = typed_set {
            emit_typed_array_set(&mut ops, entry);
        }
        for block in cold {
            match block {
                ColdBlock::SetNamed {
                    slow,
                    others,
                    table,
                    miss,
                    done,
                    patch,
                    routine,
                    helper,
                    site,
                } => {
                    dynasm!(ops ; =>slow);
                    for write in others {
                        let next = ops.new_dynamic_label();
                        emit_known_write(&mut ops, write, site.second, next, &mut patch_sites);
                        dynasm!(ops ; jmp =>done ; =>next);
                    }
                    if let Some((pc, shape_off, disp_off, jne1, jne2)) = patch {
                        let ic_entry = ops.offset().0 as u32;
                        patch_sites.push((pc, shape_off, disp_off, jne1, jne2, ic_entry));
                    }
                    dynasm!(ops ; =>table ; lea r11, [>site] ; mov rax, QWORD helper);
                    relocations.push((ops.offset().0 as u32 - 8, helper));
                    call_helper!(routine);
                    let returned = ops.offset().0;
                    dynasm!(ops
                        ; test eax, eax ; jnz =>done ; jmp =>miss
                        ; site:);
                    assert_eq!(ops.offset().0 - returned, SET_NAMED_SITE_OFFSET as usize);
                    ops.extend(site.encode());
                }
                ColdBlock::GetNamed {
                    slow,
                    others,
                    getters,
                    refund,
                    table,
                    miss,
                    collected,
                    done,
                    patch,
                    site,
                } => {
                    if let Some((pc, shape_off, disp_off, jne1, jne2)) = patch {
                        let ic_entry = ops.offset().0 as u32;
                        patch_sites.push((pc, shape_off, disp_off, jne1, jne2, ic_entry));
                    }
                    let patch_pc = (site.mega & 0xf_ffff) as usize;
                    dynasm!(ops ; =>slow);
                    for read in others {
                        let next = ops.new_dynamic_label();
                        emit_known_read(&mut ops, read, next, &mut patch_sites);
                        dynasm!(ops ; mov QWORD [rcx+site.first], rax ; jmp =>done ; =>next);
                    }
                    for (read, settled, return_pc, successor) in getters {
                        // Call the getter like any other function. The first register
                        // is dead now, or the receiver, which R11 keeps.
                        let next = ops.new_dynamic_label();
                        let getter = std::mem::offset_of!(crate::runtime::accessor::Accessor, get);
                        dynasm!(ops ; mov r11, rax);
                        emit_known_read(&mut ops, read, next, &mut patch_sites);
                        dynasm!(ops
                            ; mov r10, QWORD [rax+getter as i32]
                            ; test r10, r10 ; jz =>miss);
                        let on_return = if refund > 0 {
                            dynasm!(ops ; add edx, refund);
                            ops.new_dynamic_label()
                        } else {
                            successor
                        };
                        let packed =
                            chain::emit_getter_call(&mut ops, site.first, settled, return_pc);
                        mark_ref(&ops, &mut patch_sites, BYTECODE_REF);
                        call_helper!(shared.chain_call);
                        chain::emit_after_call(&mut ops, on_return, id, function.num_registers());
                        chain_sites.push((patch_pc, packed));
                        if refund > 0 {
                            // The getter may have left less than the instructions to come
                            // need.
                            let budget = ops.new_dynamic_label();
                            dynasm!(ops
                                ; sub edx, refund
                                ; jmp =>miss
                                ; =>on_return
                                ; sub edx, refund
                                ; jns =>successor
                                ; jmp =>budget
                                ; =>next);
                            exits.push(Exit {
                                label: budget,
                                kind: 2,
                                pc: return_pc - bytes.as_ptr().addr(),
                                refund,
                            });
                        } else {
                            dynasm!(ops ; jmp =>miss ; =>next);
                        }
                    }
                    dynasm!(ops ; =>table ; lea r11, [>site]);
                    call_helper!(shared.get_named);
                    let returned = ops.offset().0;
                    dynasm!(ops
                        ; cmp eax, BYTE 1 ; je =>done ; ja =>collected ; jmp =>miss
                        ; site:);
                    assert_eq!(ops.offset().0 - returned, GET_NAMED_SITE_OFFSET as usize);
                    ops.extend(site.encode());
                }
                ColdBlock::Numeric {
                    label,
                    fallback,
                    dest,
                    lhs,
                    rhs,
                    op,
                    after,
                    string_add,
                    string_chain,
                    in_loop,
                } => {
                    dynasm!(ops ; =>label);
                    let after = after.unwrap_or(trap);
                    if let Some(collected) = string_add
                        && let Err(rhs_slot) = rhs
                    {
                        dynasm!(ops
                            ; mov r8d, lhs ; mov r9d, rhs_slot ; mov r10d, dest);
                        call_helper!(if string_chain {
                            shared.string_add_chain
                        } else {
                            shared.string_add
                        });
                        dynasm!(ops
                            ; cmp eax, BYTE 1 ; je =>after ; ja =>collected);
                    }
                    if in_loop {
                        emit_numeric_inline(
                            &mut ops,
                            dest,
                            lhs,
                            rhs,
                            op,
                            fallback,
                            Some(after),
                            trap,
                        );
                    } else {
                        dynasm!(ops ; mov r8, QWORD [rcx+lhs]);
                        match rhs {
                            Ok(bits) => dynasm!(ops ; mov r9, QWORD bits),
                            Err(rhs) => dynasm!(ops ; mov r9, QWORD [rcx+rhs]),
                        }
                        call_helper!(shared.numeric[op as usize - SHARED_NUMERIC_OPS.start]);
                        dynasm!(ops
                            ; test eax, eax ; jz =>fallback
                            ; mov QWORD [rcx+dest], r8 ; jmp =>after);
                    }
                }
                ColdBlock::NumberHelper { label, fallback, dest, lhs, rhs, op, after } => {
                    let helper = jit_number_binary as *const () as i64;
                    let empty = Value::empty().as_raw_bits() as i64;
                    dynasm!(ops ; =>label ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                        ; mov rax, QWORD [rcx+lhs]);
                    match rhs {
                        Ok(bits) => dynasm!(ops ; mov rdx, QWORD bits),
                        Err(r) => dynasm!(ops ; mov rdx, QWORD [rcx+r]),
                    }
                    dynasm!(ops ; mov rcx, rax ; mov r8d, op );
                    call_helper!(helper);
                    dynasm!(ops
                        ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                        ; mov r8, QWORD empty ; cmp rax, r8 ; je =>fallback
                        ; mov QWORD [rcx+dest], rax);
                    match after {
                        Some(after) => dynasm!(ops ; jmp =>after),
                        None => dynasm!(ops ; jmp =>trap),
                    }
                }
                ColdBlock::CompareSlow {
                    label,
                    fallback,
                    dest,
                    lhs,
                    rhs,
                    operands,
                    negate,
                    helper,
                    after,
                } => {
                    if tier.is_none() && !collect_stats {
                        dynasm!(ops ; =>label
                            ; mov r8, QWORD operands ; mov r9d, negate ; mov r10d, dest);
                        call_helper!(if helper == strict_compare_helper as *const () as i64 {
                            shared.strict_compare
                        } else {
                            shared.loose_compare
                        });
                        dynasm!(ops ; test eax, eax ; jz =>fallback);
                        match after {
                            Some(after) => dynasm!(ops ; jmp =>after),
                            None => dynasm!(ops ; jmp =>trap),
                        }
                        continue;
                    }
                    // Identical bits are equal for both loose and strict
                    // comparison, except canonical NaN. This catches
                    // pointer/bool/null identity without the helper.
                    let helper_path = ops.new_dynamic_label();
                    let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
                    let result_bits = Value::bool(negate == 0).as_raw_bits() as i64;
                    dynasm!(ops ; =>label ; mov rax, QWORD [rcx+lhs]
                        ; cmp rax, QWORD [rcx+rhs] ; jne =>helper_path
                        ; mov r8, QWORD nan_bits ; cmp rax, r8 ; je =>helper_path
                        ; mov rax, QWORD result_bits ; mov QWORD [rcx+dest], rax);
                    match after {
                        Some(after) => dynasm!(ops ; jmp =>after),
                        None => dynasm!(ops ; jmp =>trap),
                    }
                    dynasm!(ops ; =>helper_path ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                    ; mov rcx, QWORD [rsp+32] ; mov edx, dest ; mov r8, QWORD operands ; mov r9d, negate
                    );
                    call_helper!(helper);
                    dynasm!(ops
                        ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                        ; test eax, eax ; jz =>fallback);
                    match after {
                        Some(after) => dynasm!(ops ; jmp =>after),
                        None => dynasm!(ops ; jmp =>trap),
                    }
                }
                ColdBlock::HelperRead { label, fallback, dest, arg1, arg2, helper, after } => {
                    dynasm!(ops ; =>label ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                    ; mov rcx, QWORD [rsp+32] ; mov edx, dest ; mov r8d, arg1 ; mov r9d, arg2
                    );
                    call_helper!(helper);
                    dynasm!(ops
                        ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                        ; test eax, eax ; jz =>fallback);
                    match after {
                        Some(after) => dynasm!(ops ; jmp =>after),
                        None => dynasm!(ops ; jmp =>trap),
                    }
                }
                ColdBlock::LogNot { label, dest, source, helper, after } => {
                    dynasm!(ops ; =>label ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                        ; mov rcx, QWORD [rcx+source] );
                    call_helper!(helper);
                    dynasm!(ops
                        ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                        ; mov QWORD [rcx+dest], rax);
                    match after {
                        Some(after) => dynasm!(ops ; jmp =>after),
                        None => dynasm!(ops ; jmp =>trap),
                    }
                }
                ColdBlock::ShrDouble { label, dest, after } => {
                    // >>> result with the sign bit set: the u32 value in
                    // R9D is exact as a double; store it negated-bits.
                    dynasm!(ops ; =>label ; mov eax, r9d ; cvtsi2sd xmm0, rax
                        ; movq rax, xmm0 ; not rax ; mov QWORD [rcx+dest], rax);
                    match after {
                        Some(after) => dynasm!(ops ; jmp =>after),
                        None => dynasm!(ops ; jmp =>trap),
                    }
                }
                ColdBlock::Truthiness { label, slot, false_value, truthy } => {
                    dynasm!(ops ; =>label ; mov rax, QWORD [rcx+slot]);
                    call_helper!(shared.truthiness);
                    dynasm!(ops ; test eax, eax ; jz =>false_value ; jmp =>truthy);
                }
                ColdBlock::StoreMiss {
                    label,
                    combined,
                    successor,
                    after_pc,
                    pc,
                    effectful,
                    refund,
                } => {
                    dynasm!(ops ; =>label);
                    // The effectful helper returns PreflightMiss
                    // without executing the store when this segment
                    // runs inside a nested dispatch (effectful_depth
                    // != 0, e.g. a constructor reached through a
                    // call helper). Retry at the store pc so the
                    // interpreter re-executes it; without the retry
                    // pc the exit carried after_pc and the store was
                    // silently dropped.
                    if combined {
                        emit_effect_exit(
                            &mut ops,
                            successor,
                            Some(pc as u32),
                            after_pc,
                            None,
                            None,
                        );
                    } else {
                        effect_call_refunded!(effectful, pc, after_pc, successor, refund);
                    }
                }
                ColdBlock::NumericMiss { label, pc, refund, successor, after_pc } => {
                    let helper = jit_bridge::jit_effectful_bytecode as *const () as i64;
                    dynasm!(ops ; =>label);
                    // Escape point: delayed-canonicalization slots
                    // must be canonical before JS can observe them.
                    emit_canonicalize_slots(&mut ops, &noncanonical_global);
                    effect_call_refunded!(helper, pc, after_pc, Some(successor), refund);
                }
            }
        }
        // Shared exit stubs per kind: each exit loads only its pc into EAX and
        // jumps here to add the kind bits, instead of materializing a 64-bit
        // packed immediate. Many instructions turn out not to need theirs.
        let shared_exits: [_; 5] = std::array::from_fn(|_| ops.new_dynamic_label());
        for Exit { label, kind, pc, refund } in exits {
            if !ops.is_wanted(label) {
                continue;
            }
            dynasm!(ops ; =>label);
            // Segment exit: delayed canonicalization ends.
            emit_canonicalize_slots(&mut ops, &noncanonical_global);
            if kind == BUDGET && direct_gc {
                let helper = gc_helper as *const () as i64;
                dynasm!(ops ; mov rcx, QWORD [rsp+32] ; mov edx, pc as i32);
                call_helper!(helper);
                dynasm!(ops
                    ; mov rax, QWORD ((2u64 << 32) | pc as u64) as i64
                    ; xor edx, edx ; jmp >exit);
                continue;
            }
            // For the budget exit, refund a strip-mined run so the packed
            // remaining budget is what it was before the run. A
            // single-instruction charge leaves exactly zero.
            if refund > 0 {
                dynasm!(ops ; add edx, refund);
            } else if kind == BUDGET {
                dynasm!(ops ; xor edx, edx);
            }
            let shared = shared_exits[if kind == BUDGET { 2 } else { kind }];
            dynasm!(ops ; mov eax, pc as i32 ; jmp =>shared);
        }
        if has_helper {
            emit_shared_effect_exit(&mut ops);
        }
        for (kind, shared) in shared_exits.into_iter().enumerate() {
            if !ops.is_wanted(shared) {
                continue;
            }
            let kind_bits = (kind << 32) as i64;
            dynasm!(ops ; =>shared ; mov r8, QWORD kind_bits ; or rax, r8 ; jmp >exit);
        }
        // The one shared exit sequence: pack the remaining budget above
        // the kind/offset in RAX and return to the bridge.
        dynasm!(ops ; exit: ; shl rdx, BYTE 40 ; or rax, rdx);
        if chain_entry || has_chain_sites {
            chain::emit_unwind(&mut ops);
        }
        if nonleaf {
            dynasm!(ops ; add rsp, BYTE 72);
        }
        dynasm!(ops ; ret);
        if direct_link {
            let helper = jit_bridge::jit_direct_link as *const () as i64;
            // Preserve the packed exit across the helper; on success the helper
            // publishes a validated body address in this activation's result.
            dynasm!(ops ; =>direct_link_stub
            ; shl rdx, BYTE 40 ; or rax, rdx
            ; mov QWORD [rsp+64], rax
            ; test rdx, rdx ; jz >direct_link_exit
            ; mov r8, rax ; mov rcx, QWORD [rsp+32] ; mov rdx, QWORD [rsp+56]
            );
            call_helper!(helper);
            dynasm!(ops
                ; test rax, rax ; jz >direct_link_exit
                ; mov rcx, rax ; mov rdx, QWORD [rsp+64] ; shr rdx, BYTE 40
                ; mov r9, QWORD [rsp+56] ; jmp QWORD [r9+target]
                ; direct_link_exit: ; mov rax, QWORD [rsp+64] ; add rsp, BYTE 72 ; ret);
        }
        let chain_entry = chain_entry.then(|| chain::emit_entry(&mut ops, labels[&0]));
        let code = ops.finalize();
        debug_assert!(code.is_ok(), "JIT code refers to a missing label: {code:?}");
        let mut code = code.ok()?;
        if !pool.is_empty() {
            while !code.len().is_multiple_of(8) {
                code.push(0xcc);
            }
            let pool_base = code.len();
            for (disp_offset, index) in &pool_patches {
                let disp = (pool_base + index * 8) as i64 - (*disp_offset as i64 + 4);
                code[*disp_offset..*disp_offset + 4].copy_from_slice(&(disp as i32).to_le_bytes());
            }
            for (index, addr) in pool.iter().enumerate() {
                relocations.push(((pool_base + index * 8) as u32, *addr));
                code.extend_from_slice(&addr.to_le_bytes());
            }
        }
        static DUMPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        if *DUMP.get_or_init(|| std::env::var_os("BRIMSTONE_JIT_DUMP").is_some())
            && DUMPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 8
        {
            eprintln!(
                "jit-code id={id} entry={entry} codegen={} stencils={stencil_count} bytes={:02x?}",
                match codegen {
                    Codegen::A => "a",
                    Codegen::B => "b",
                    Codegen::C => "c",
                },
                code
            );
        }
        let mut heap_refs = vec![];
        let mut bytecode_refs = vec![];
        patch_sites.retain(|&(kind, at, ..)| {
            match kind {
                HEAP_REF => heap_refs.push(at),
                BYTECODE_REF => bytecode_refs.push(at),
                _ => return true,
            }
            false
        });
        // Store for the persistent cache before publishing consumes
        // the code bytes. Unknown helper addresses skip the store.
        let cache_store = if cache_key.is_some() {
            let helper_identities = helper_identities();
            let mut mapped: Vec<(u32, u32)> = Vec::with_capacity(relocations.len());
            let mut known = true;
            for &(offset, addr) in &relocations {
                match helper_identities.iter().position(|&entry| entry == addr) {
                    Some(identity) => mapped.push((offset, identity as u32)),
                    None => known = false,
                }
            }
            known.then(|| persistent_cache::Cached {
                code: code.clone(),
                relocations: mapped,
                continuations: continuations.clone(),
                direct_continuations: direct_continuations.clone(),
                entries: entries
                    .iter()
                    .map(|entry| EntrySite::new(entry.pc, entry.is_function, entry.offset))
                    .collect(),
                entry_is_function: is_function,
                accepts_links: direct_link,
                patch_sites: patch_sites.clone(),
            })
        } else {
            None
        };
        let generated = timing.map(|start| start.elapsed());
        let published = timing.map(|_| std::time::Instant::now());
        let result = publish_with_frame(code, if nonleaf { Some(72) } else { None }, id, entry)
            .map(|mut code| {
                code.continuations = continuations;
                code.direct_continuations = direct_continuations;
                code.entries = entries;
                code.entry_is_function = is_function;
                code.accepts_links = direct_link;
                code.relocations = relocations;
                code.seeds = seeds;
                code.patch_sites = patch_sites;
                code.heap_refs = heap_refs;
                code.bytecode_refs = bytecode_refs;
                code.planned = inline_plans.iter().map(|(pc, _)| *pc).collect();
                // These refer to other code or data that a collection discards.
                if !fusion_plans.is_empty()
                    || inline_plans
                        .iter()
                        .any(|(_, plan)| plan.has_builtin_call || plan.string_methods != 0)
                {
                    code.movable.set(Some(false));
                }
                code.chain_entry = chain_entry;
                // Those of getters are in cold code.
                chain_sites.sort_unstable();
                code.chain_sites = chain_sites;
                code.skips_unused = skips_unused;
                code
            });
        if result.is_some()
            && let (Some(key), Some(cached)) = (cache_key, &cache_store)
        {
            persistent_cache::store(key, cached);
        }
        if let (Some(generated), Some(published)) = (generated, published) {
            eprintln!(
                "jit-timing id={id} generation_ns={} publication_ns={} stencils={stencil_count}",
                generated.as_nanos(),
                published.elapsed().as_nanos()
            );
        }
        result
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn cache_evicts_one_cold_entry_and_keeps_active_code_alive() {
            use crate::runtime::bytecode::{code_cache::CodeCache, jit::JitStats};

            let mut cache = CodeCache::with_limit(3);
            let mut stats = JitStats::default();
            let make = |id| {
                let mut code = publish(vec![0xc3], false, id, 0).unwrap();
                code.entries.push(EntrySite::new(0, false, 0));
                code
            };
            let hot = 1;
            let oldest_cold = 2;
            let newest_cold = 3;
            assert!(cache.insert(hot, make(1), &mut stats).is_empty());
            cache.enter(hot, 0, false).unwrap();
            cache.enter(hot, 0, false).unwrap();
            cache.insert(oldest_cold, make(2), &mut stats);
            let (active, _, _) = cache.enter(oldest_cold, 0, false).unwrap();
            cache.insert(newest_cold, make(3), &mut stats);
            cache.enter(newest_cold, 0, false).unwrap();
            assert_eq!(cache.insert(4, make(4), &mut stats), [oldest_cold]);
            assert!(cache.contains_key(&hot));
            assert!(cache.contains_key(&newest_cold));
            assert!(!cache.contains_key(&oldest_cold));
            cache.drop_retired();
            assert_eq!(std::rc::Rc::strong_count(&active), 1);
            assert_eq!(active.id, 2);
            assert_eq!(stats.cache_peak_entries, 3);
            assert_eq!(stats.cache_peak_code_bytes, 3);
            assert_eq!(stats.cache_evictions, 1);
            assert_eq!(stats.cache_invalidations, 0);
            cache.clear(&mut stats, false);
            cache.clear(&mut stats, false);
            assert!(!cache.contains_key(&hot));
            assert_eq!(stats.cache_invalidations, 1);
        }

        #[test]
        fn cache_byte_budget_evicts_below_the_entry_limit() {
            use crate::runtime::bytecode::{code_cache::CodeCache, jit::JitStats};

            let mut cache = CodeCache::with_limits(100, 4);
            let mut stats = JitStats::default();
            let make = |id, len| publish(vec![0xc3; len], false, id, 0).unwrap();
            let size = make(0, 1).size();
            assert_eq!(size, 1);
            for id in 1..=4 {
                assert!(
                    cache
                        .insert(id as usize, make(id, 1), &mut stats)
                        .is_empty()
                );
            }
            // One large body can push out several.
            assert_eq!(cache.insert(5, make(5, 3), &mut stats), [1, 2, 3]);
            assert!(cache.contains_key(&4) && cache.contains_key(&5));
            // A body over the whole budget is still admitted, alone.
            assert_eq!(cache.insert(6, make(6, 9), &mut stats), [4, 5]);
            assert!(cache.contains_key(&6));
            assert_eq!(stats.cache_evictions, 5);
        }

        #[test]
        fn cache_eviction_skips_bodies_that_were_already_removed() {
            use crate::runtime::bytecode::{code_cache::CodeCache, jit::JitStats};

            let mut cache = CodeCache::with_limit(2);
            let mut stats = JitStats::default();
            let make = |id| {
                let mut code = publish(vec![0xc3], false, id, 0).unwrap();
                code.entries.push(EntrySite::new(0, false, 0));
                code
            };
            cache.insert(1, make(1), &mut stats);
            // Recompile the same key many times, as plan changes do.
            for id in 2..50 {
                assert_eq!(cache.evict(1), Some(id - 1));
                assert_eq!(cache.evict(1), None);
                assert!(cache.insert(1, make(id), &mut stats).is_empty());
            }
            cache.insert(2, make(50), &mut stats);
            assert_eq!(stats.cache_evictions, 0);
            // If every body is hot, the oldest one still has to go.
            for key in [1, 2, 1, 2] {
                cache.enter(key, 0, false).unwrap();
            }
            assert_eq!(cache.insert(3, make(51), &mut stats), [1]);
            assert!(cache.contains_key(&2) && cache.contains_key(&3));
        }

        fn return_code(id: u64, pc: usize) -> Code {
            let mut code = publish_with_frame(
                vec![0x48, 0x83, 0xec, 72, 0x48, 0x83, 0xc4, 72, 0xc3],
                Some(72),
                id,
                0,
            )
            .unwrap();
            code.continuations = vec![(pc, 4)];
            code.accepts_links = true;
            code
        }

        #[test]
        fn direct_only_return_does_not_admit_ordinary_dispatch() {
            use crate::runtime::bytecode::{code_cache::CodeCache, jit::JitStats};
            let mut cache = CodeCache::with_limit(1);
            let mut stats = JitStats::default();
            let mut code = return_code(1, 7);
            code.continuations.clear();
            code.direct_continuations.push((7, 4));
            cache.insert(0x1000, code, &mut stats);
            assert!(!cache.may_resume_at(0x1007));
            assert!(cache.enter_return(0x1000, 7).is_none());
            assert!(cache.link_return(0x1000, 7).is_some());
            assert!(cache.link_return(0x1000, 8).is_none());
            cache.insert(0x2000, return_code(2, 7), &mut stats);
            assert!(cache.link_return(0x1000, 7).is_none());
        }

        #[test]
        fn direct_links_reject_an_active_incompatible_cached_body() {
            use crate::runtime::bytecode::{code_cache::CodeCache, jit::JitStats};

            let mut cache = CodeCache::with_limit(1);
            let mut stats = JitStats::default();
            let mut leaf = publish(vec![0xc3, 0xc3], false, 1, 0).unwrap();
            leaf.entries.push(EntrySite::new(0, true, 0));
            leaf.continuations.push((7, 1));
            cache.insert(0x1000, leaf, &mut stats);
            assert!(cache.enter(0x1000, 0, true).is_some());
            assert!(cache.active_function_entry(0x1000));
            assert!(cache.enter_return(0x1000, 7).is_some());
            assert!(cache.link_function(0x1000).is_none());
            assert!(cache.link_return(0x1000, 7).is_none());
        }

        #[test]
        fn direct_call_link_preserves_cooldown_for_dispatch() {
            use crate::runtime::bytecode::{code_cache::CodeCache, jit::JitStats};

            let mut cache = CodeCache::with_limit(1);
            let mut stats = JitStats::default();
            let mut code = return_code(1, 7);
            code.entries.push(EntrySite::new(0, true, 0));
            cache.insert(0x1000, code, &mut stats);
            assert!(cache.link_function(0x1000).is_none());
            for _ in 0..8 {
                let (code, retry, generation) = cache.enter(0x1000, 0, true).unwrap();
                code.record_exit(0, true, 9, 3, 0, false, retry, generation);
            }
            for _ in 0..512 {
                assert!(cache.link_function(0x1000).is_none());
                assert!(cache.enter(0x1000, 0, true).is_none());
            }
            assert!(cache.link_function(0x1000).is_some());
        }

        #[test]
        fn direct_return_link_checks_offset_bounds_and_replacement() {
            use crate::runtime::bytecode::{code_cache::CodeCache, jit::JitStats};

            let mut cache = CodeCache::with_limit(1);
            let mut stats = JitStats::default();
            let mut invalid = return_code(1, 7);
            invalid.continuations[0].1 = invalid.buffer.len();
            cache.insert(0x1000, invalid, &mut stats);
            assert!(cache.link_return(0x1000, 7).is_none());
            cache.insert(0x2000, return_code(2, 7), &mut stats);
            cache.insert(0x1000, return_code(3, 7), &mut stats);
            let (code, target) = cache.link_return(0x1000, 7).unwrap();
            assert_eq!(code.id, 3);
            assert_eq!(Some(target), code.continuation_target(7));
        }

        #[test]
        fn return_cache_requires_exact_owner_and_survives_only_while_cached() {
            use crate::runtime::bytecode::{code_cache::CodeCache, jit::JitStats};

            let mut cache = CodeCache::with_limit(1);
            let mut stats = JitStats::default();
            let (base, pc) = (0x1000, 7);
            cache.insert(base, return_code(1, pc), &mut stats);
            assert!(cache.may_resume_at(base + pc));
            let code = cache.enter_return(base, pc).unwrap();
            assert_eq!(
                code.continuation_target(pc),
                Some(code.buffer.ptr(dynasmrt::AssemblyOffset(4)))
            );
            assert!(code.continuation_target(pc + 1).is_none());
            let (linked, target) = cache.link_return(base, pc).unwrap();
            assert_eq!(target, code.continuation_target(pc).unwrap());
            assert_eq!(linked.id, code.id);
            drop(linked);
            assert!(cache.link_return(base + 1, pc - 1).is_none());
            assert!(cache.link_return(base, pc + 1).is_none());
            assert!(cache.enter_return(base + 1, pc - 1).is_none());
            // The filter repeats every 8192 addresses; a collision is only a hint.
            assert!(cache.may_resume_at(base + pc + 8192));
            assert!(cache.enter_return(base + 8192, pc).is_none());
            assert!(cache.link_return(base + 8192, pc).is_none());
            for _ in 0..8 {
                cache.record_return(base, pc, 999, Some(0), false, false);
            }
            assert!(cache.enter_return(base, pc).is_some());
            for _ in 0..8 {
                cache.record_return(base, pc, 1, Some(0), false, false);
            }
            for _ in 0..512 {
                assert!(cache.link_return(base, pc).is_none());
                assert!(cache.enter_return(base, pc).is_none());
            }
            assert!(cache.link_return(base, pc).is_some());
            assert_eq!(cache.insert(0x4000, return_code(2, pc), &mut stats), [base]);
            assert!(cache.enter_return(base, pc).is_none());
            assert!(cache.link_return(base, pc).is_none());
            cache.drop_retired();
            assert_eq!(std::rc::Rc::strong_count(&code), 1);
            assert_eq!(code.id, 1);
            assert!(cache.link_return(0x4000, pc).is_some());
            cache.clear(&mut stats, false);
            assert!(cache.link_return(0x4000, pc).is_none());
            assert!(!cache.may_resume_at(0x4000 + pc));
            assert!(cache.enter_return(0x4000, pc).is_none());
        }

        #[test]
        fn entry_selection_and_backoff_are_independent() {
            let mut code = publish(vec![0xc3, 0xc3, 0xc3], false, 1, 3).unwrap();
            code.entries = vec![
                EntrySite::new(0, true, 0),
                EntrySite::new(3, false, 1),
                EntrySite::new(7, false, 2),
            ];
            assert_eq!(code.entry_target(0, true).unwrap().1, code.buffer.as_ptr());
            let first = code.entry_target(3, false).unwrap().0;
            assert!(!first.active());
            assert!(code.entry_target(0, false).is_none());
            assert!(code.entry_target(3, true).is_none());
            assert!(code.entry_target(4, false).is_none());
            for _ in 0..8 {
                let (retry, generation) = first.enter().unwrap();
                code.record_exit(3, false, 9, 3, 0, true, retry, generation);
            }
            assert!(first.enter().is_err());
            assert!(first.active());
            let other = code.entry_target(7, false).unwrap().0;
            assert!(!other.active());
            assert!(other.enter().is_ok());
            assert!(code.entry_target(0, true).unwrap().0.enter().is_ok());
            code.entries.insert(0, EntrySite::new(0, false, 1));
            assert!(code.entry_target(0, true).unwrap().0.active());
            assert!(!code.entry_target(0, false).unwrap().0.active());
        }

        #[test]
        fn backoff_only_retries_repeated_short_exits() {
            let mut state = super::super::Backoff::default();
            for _ in 0..8 {
                assert_eq!(state.enter(), (true, false));
                state.exit(10, 3, 3, false, false, state.generation, 8);
            }
            for _ in 0..512 {
                assert_eq!(state.enter(), (false, false));
            }
            assert_eq!(state.enter(), (true, true));
            for _ in 0..20 {
                state.exit(10, 2, 1024, false, false, state.generation, 8);
                assert_eq!(state.enter(), (true, false));
            }
            // Repeated short guard exits cool down like unsupported
            // exits; the probe after the cooldown recovers.
            for _ in 0..8 {
                state.exit(10, 1, 0, false, false, state.generation, 8);
                if state.enter() == (false, false) {
                    break;
                }
            }
            for _ in 0..511 {
                assert_eq!(state.enter(), (false, false));
            }
            assert_eq!(state.enter(), (true, true));
            for _ in 0..20 {
                state.exit(10, 3, 9, false, false, state.generation, 8);
                assert_eq!(state.enter(), (true, false));
            }
            // Alternating short-exit keys (recursive FrameHandoff /
            // Return shape) also cool down: every activation is
            // short even though no single key repeats 8 times.
            for i in 0..8 {
                state.exit(10 + i % 2, 4, 0, false, false, state.generation, 8);
                if i < 7 {
                    assert_eq!(state.enter(), (true, false));
                }
            }
            for _ in 0..512 {
                assert_eq!(state.enter(), (false, false));
            }
            assert_eq!(state.enter(), (true, true));
        }

        #[test]
        fn function_short_limit_cools_down_ten_bytecode_activations() {
            let mut state = super::super::Backoff::default();
            for _ in 0..8 {
                assert_eq!(state.enter(), (true, false));
                // Return boundary: progress is completed - 1 = 9, above the
                // OSR limit of 8 but within the function limit of 16.
                state.exit(10, 9, 10, false, false, state.generation, 16);
            }
            for _ in 0..512 {
                assert_eq!(state.enter(), (false, false));
            }
            assert_eq!(state.enter(), (true, true));
        }

        #[test]
        fn adaptive_backoff_doubles_only_matching_retries_and_resets() {
            let mut state = super::super::Backoff::default();
            for _ in 0..8 {
                assert_eq!(state.enter(), (true, false));
                state.exit(10, 3, 8, true, false, state.generation, 8);
            }
            for delay in [512, 1024, 2048, 4096, 8192, 8192] {
                for _ in 0..delay {
                    assert_eq!(state.enter(), (false, false));
                }
                assert_eq!(state.enter(), (true, true));
                state.exit(10, 3, 8, true, true, state.generation, 8);
            }
            for _ in 0..8192 {
                assert_eq!(state.enter(), (false, false));
            }
            assert_eq!(state.enter(), (true, true));
            state.exit(11, 3, 8, true, true, state.generation, 8);
            for _ in 0..7 {
                assert_eq!(state.enter(), (true, false));
                state.exit(11, 3, 8, true, false, state.generation, 8);
            }
            for _ in 0..512 {
                assert_eq!(state.enter(), (false, false));
            }
            assert_eq!(state.enter(), (true, true));
            state.exit(11, 3, 9, true, true, state.generation, 8);
            assert_eq!(state.enter(), (true, false));
            assert_eq!(state.delay, 0);
        }

        #[test]
        fn adaptive_backoff_keeps_newer_nested_observation() {
            let mut state = super::super::Backoff::default();
            for _ in 0..8 {
                assert_eq!(state.enter(), (true, false));
                state.exit(10, 3, 0, true, false, state.generation, 8);
            }
            for _ in 0..512 {
                assert_eq!(state.enter(), (false, false));
            }
            assert_eq!(state.enter(), (true, true));
            let outer_generation = state.generation;
            // A nested activation observes a different exit and establishes its
            // own cooldown before the older outer activation returns.
            for _ in 0..8 {
                assert_eq!(state.enter(), (true, false));
                state.exit(11, 4, 0, true, false, state.generation, 8);
            }
            state.exit(10, 3, 0, true, true, outer_generation, 8);
            assert_eq!(state.last, Some((11, 4)));
            assert_eq!(state.cooldown, 512);
            assert_eq!(state.delay, 512);
            for _ in 0..512 {
                assert_eq!(state.enter(), (false, false));
            }
            assert_eq!(state.enter(), (true, true));
            state.exit(11, 4, 0, true, true, state.generation, 8);
            assert_eq!(state.cooldown, 1024);
        }

        #[cfg(target_os = "windows")]
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn RtlLookupFunctionEntry(
                pc: u64,
                base: *mut u64,
                history: *mut std::ffi::c_void,
            ) -> *mut RuntimeFunction;
            fn RtlVirtualUnwind(
                handler_type: u32,
                image_base: u64,
                control_pc: u64,
                entry: *mut RuntimeFunction,
                context: *mut u8,
                handler_data: *mut *mut std::ffi::c_void,
                establisher: *mut u64,
                pointers: *mut std::ffi::c_void,
            ) -> *mut std::ffi::c_void;
        }

        #[cfg(target_os = "windows")]
        #[test]
        fn virtual_unwind_restores_caller_stack_and_pc() {
            // A NOP keeps control_pc in the body, away from the epilogue.
            let code = publish(
                vec![0x48, 0x83, 0xec, 0x38, 0x90, 0x48, 0x83, 0xc4, 0x38, 0xc3],
                true,
                0,
                0,
            )
            .unwrap();
            let base = code.buffer.as_ptr() as u64;
            let mut image_base = 0;
            let entry =
                unsafe { RtlLookupFunctionEntry(base + 4, &mut image_base, std::ptr::null_mut()) };
            assert!(!entry.is_null());
            // x64 CONTEXT: 16-byte aligned; Rsp and Rip at offsets 152 and 248.
            #[repr(align(16))]
            struct Context([u8; 1232]);
            let mut context = Context([0; 1232]);
            let mut stack = [0u64; 16];
            let return_pc = 0x1234_5678u64;
            stack[7] = return_pc;
            let rsp = stack.as_mut_ptr() as u64;
            unsafe {
                *(context.0.as_mut_ptr().add(152) as *mut u64) = rsp;
                *(context.0.as_mut_ptr().add(248) as *mut u64) = base + 4;
                let mut data = std::ptr::null_mut();
                let mut establisher = 0;
                RtlVirtualUnwind(
                    0,
                    image_base,
                    base + 4,
                    entry,
                    context.0.as_mut_ptr(),
                    &mut data,
                    &mut establisher,
                    std::ptr::null_mut(),
                );
                assert_eq!(*(context.0.as_ptr().add(152) as *const u64), rsp + 64);
                assert_eq!(*(context.0.as_ptr().add(248) as *const u64), return_pc);
            }
        }

        #[test]
        fn mock_four_argument_helper_restores_volatile_inputs_on_all_exits() {
            #[repr(C)]
            #[derive(Default)]
            struct Record {
                fp: usize,
                budget: u32,
                vm: usize,
                calls: u32,
                status: u32,
            }
            extern "win64" fn helper(
                fp: usize,
                budget: u32,
                vm: usize,
                record: *mut Record,
            ) -> u32 {
                let record = unsafe { &mut *record };
                record.fp = fp;
                record.budget = budget;
                record.vm = vm;
                record.calls += 1;
                let status = record.status;
                unsafe {
                    std::arch::asm!("xor ecx, ecx", "xor edx, edx", "xor r8d, r8d", "xor r9d, r9d", out("rcx") _, out("rdx") _, out("r8") _, out("r9") _, options(nostack));
                }
                status
            }
            let mut ops = dynasmrt::x64::Assembler::new().unwrap();
            let address = helper as *const () as i64;
            // Save volatile inputs before the helper and restore them on every exit.
            dynasm!(ops ; .arch x64
                ; sub rsp, BYTE 56
                ; mov QWORD [rsp+32], rcx
                ; mov DWORD [rsp+40], edx
                ; mov QWORD [rsp+48], r9
                ; mov rax, QWORD address
                ; call rax
                ; mov rcx, QWORD [rsp+32]
                ; mov edx, DWORD [rsp+40]
                ; mov r9, QWORD [rsp+48]
                // Expose restored arguments and helper status through the record.
                ; mov QWORD [r9], rcx
                ; mov DWORD [r9+8], edx
                ; add rsp, BYTE 56
                ; ret);
            let code = publish(ops.finalize().unwrap().to_vec(), true, 0, 0).unwrap();
            let f: extern "win64" fn(usize, u32, usize, *mut Record) -> u32 =
                unsafe { std::mem::transmute(code.buffer.as_ptr()) };
            for status in 0..5 {
                let mut record = Record { status, ..Default::default() };
                assert_eq!(f(0x1122, 0x3344, 0x5566, &mut record), status);
                assert_eq!(
                    (record.fp, record.budget, record.vm, record.calls),
                    (0x1122, 0x3344, 0x5566, 1)
                );
            }
        }

        #[test]
        fn candidate_72_byte_frame_mock_and_virtual_unwind() {
            #[repr(C)]
            struct Record {
                fp: u64,
                budget: u32,
                status: u32,
                vm: u64,
                calls: u32,
            }
            extern "win64" fn helper(fp: u64, budget: u32, vm: u64, record: *mut Record) -> u32 {
                let record = unsafe { &mut *record };
                record.fp = fp;
                record.budget = budget;
                record.vm = vm;
                record.calls += 1;
                let status = record.status;
                unsafe {
                    std::arch::asm!("xor ecx, ecx", "xor edx, edx", "xor r8d, r8d", "xor r9d, r9d", out("rcx") _, out("rdx") _, out("r8") _, out("r9") _, options(nostack));
                }
                status
            }
            let mut ops = dynasmrt::x64::Assembler::new().unwrap();
            let helper_address = helper as *const () as i64;
            dynasm!(ops ; .arch x64
                ; sub rsp, BYTE 72
                ; mov QWORD [rsp+32], r8
                ; mov QWORD [rsp+40], rcx
                ; mov DWORD [rsp+48], edx
                ; mov QWORD [rsp+56], r9
                ; mov rax, QWORD helper_address
                ; call rax
                ; mov rcx, QWORD [rsp+40]
                ; mov edx, DWORD [rsp+48]
                ; mov r8, QWORD [rsp+32]
                ; mov r9, QWORD [rsp+56]
                ; mov QWORD [r9], rcx
                ; mov DWORD [r9+8], edx
                ; mov QWORD [r9+16], r8
                ; add rsp, BYTE 72
                ; ret);
            let transfer_offset = ops.offset().0;
            let target =
                i32::try_from(std::mem::offset_of!(JitHelperResult, resume_target)).unwrap();
            dynasm!(ops ; jmp QWORD [r9+target]);
            let code =
                publish_with_frame(ops.finalize().unwrap().to_vec(), Some(72), 0, 0).unwrap();
            let f: extern "win64" fn(u64, u32, u64, *mut Record) -> u32 =
                unsafe { std::mem::transmute(code.buffer.as_ptr()) };
            for status in 0..5 {
                let mut record = Record { fp: 0, budget: 0, status, vm: 0, calls: 0 };
                assert_eq!(f(0x1122, 0x3344, 0x5566, &mut record), status);
                assert_eq!(
                    (record.fp, record.budget, record.vm, record.calls),
                    (0x1122, 0x3344, 0x5566, 1)
                );
            }
            #[cfg(target_os = "windows")]
            {
                let pc = code.buffer.as_ptr() as u64;
                let mut base = 0;
                let entry =
                    unsafe { RtlLookupFunctionEntry(pc + 4, &mut base, std::ptr::null_mut()) };
                assert!(!entry.is_null());
                assert_eq!(base, pc);
                #[repr(align(16))]
                struct Context([u8; 1232]);
                for control_pc in [pc + 4, pc + transfer_offset as u64] {
                    let mut context = Context([0; 1232]);
                    let mut stack = [0u64; 16];
                    stack[9] = 0x1234_5678;
                    let rsp = stack.as_mut_ptr() as u64;
                    unsafe {
                        let info = std::slice::from_raw_parts(
                            (base as *const u8).add((*entry).unwind_data as usize),
                            8,
                        );
                        assert_eq!(info, &[1, 4, 1, 0, 4, 0x82, 0, 0]);
                        *(context.0.as_mut_ptr().add(152) as *mut u64) = rsp;
                        *(context.0.as_mut_ptr().add(248) as *mut u64) = control_pc;
                        let mut data = std::ptr::null_mut();
                        let mut establisher = 0;
                        RtlVirtualUnwind(
                            0,
                            base,
                            control_pc,
                            entry,
                            context.0.as_mut_ptr(),
                            &mut data,
                            &mut establisher,
                            std::ptr::null_mut(),
                        );
                        assert_eq!(*(context.0.as_ptr().add(152) as *const u64), rsp + 80);
                        assert_eq!(*(context.0.as_ptr().add(248) as *const u64), 0x1234_5678);
                    }
                }
            }
        }

        #[test]
        fn leaf_publish_has_no_unwind_table() {
            let code = publish(vec![0xc3], false, 0, 0).unwrap();
            #[cfg(target_os = "windows")]
            assert!(code.table.is_none());
            let f: extern "win64" fn() = unsafe { std::mem::transmute(code.buffer.as_ptr()) };
            f();
            #[cfg(target_os = "windows")]
            {
                let mut base = 0;
                assert!(
                    unsafe {
                        RtlLookupFunctionEntry(
                            code.buffer.as_ptr() as u64,
                            &mut base,
                            std::ptr::null_mut(),
                        )
                    }
                    .is_null()
                );
            }
        }

        #[cfg(target_os = "windows")]
        #[test]
        fn direct_code_unwind_table_is_registered_and_removed() {
            // Same stack adjustment and conventional epilog as the JIT emits.
            let code =
                publish(vec![0x48, 0x83, 0xec, 0x38, 0x48, 0x83, 0xc4, 0x38, 0xc3], true, 0, 0)
                    .unwrap();
            let pc = code.buffer.as_ptr() as u64;
            let mut base = 0;
            let table = unsafe { RtlLookupFunctionEntry(pc + 4, &mut base, std::ptr::null_mut()) };
            assert!(!table.is_null());
            assert_eq!(base, pc);
            unsafe {
                assert_eq!((*table).end_address, 9);
                let info = std::slice::from_raw_parts(
                    (base as *const u8).add((*table).unwind_data as usize),
                    8,
                );
                assert_eq!(info, &[1, 4, 1, 0, 4, 0x62, 0, 0]);
            }
            drop(code);
            assert!(
                unsafe { RtlLookupFunctionEntry(pc + 4, &mut base, std::ptr::null_mut()) }
                    .is_null()
            );
        }
    }
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) use x64::use_huge_pages;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) use x64::{
    BAIL, Code, FusionMethod, FusionPlan, GETTER_IC_KEY, GETTER_PATCH_KEY, InlineInstr, InlinePlan,
    MATCH, MAX_APPLY_ARGS, PLAN_BUILTIN_CHAR_CODE_AT, PLAN_BUILTIN_DELETE, PLAN_BUILTIN_EXEC,
    PLAN_BUILTIN_EXEC_COMPILED, PLAN_BUILTIN_HAS, PLAN_BUILTIN_JOIN, PLAN_BUILTIN_JOIN_NOARG,
    PLAN_BUILTIN_MAP_GET, PLAN_BUILTIN_MAP_SET, PLAN_BUILTIN_MATCH, PLAN_BUILTIN_MATCH_COMPILED,
    PLAN_BUILTIN_POP, PLAN_BUILTIN_PUSH, PLAN_BUILTIN_REPLACE, PLAN_BUILTIN_REPLACE_ALL,
    PLAN_BUILTIN_REPLACE_ALL_COMPILED, PLAN_BUILTIN_REPLACE_COMPILED, PLAN_BUILTIN_SEARCH,
    PLAN_BUILTIN_SEARCH_COMPILED, PLAN_BUILTIN_SET_ADD, PLAN_BUILTIN_SPLIT,
    PLAN_BUILTIN_SPLIT_LIMIT, PLAN_BUILTIN_SPLIT_NOARG, PLAN_BUILTIN_TEST,
    PLAN_BUILTIN_TEST_COMPILED, PLAN_BUILTIN_TO_FIXED, PLAN_BUILTIN_TO_FIXED_NOARG,
    PLAN_BUILTIN_TO_STRING, PLAN_BUILTIN_TO_STRING_NOARG, PlanVia, RegExpCode, RegExpContext,
    RegExpEntry, analyze_inline, block_never_ran, compile, compile_comparator_stub,
    compile_for_each_stub, compile_regexp,
};
