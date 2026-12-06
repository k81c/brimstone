//! Experimental JIT. All values remain in the interpreter's frame. Arithmetic-only
//! code is leaf-only; code calling helpers has registered x64 unwind data.
//! Generated code contains no movable GC pointers.

#[derive(Default, Clone, Copy, Debug)]
pub struct JitStats {
    pub native_entries: u64,
    pub native_instructions: u64,
    pub osr_entries: u64,
    pub guard_exits: u64,
    pub unsupported_exits: u64,
    pub budget_exits: u64,
    pub gc_safepoints: u64,
    pub direct_gc_calls: u64,
    pub compilations: u64,
    pub cache_invalidations: u64,
    pub rejected_compilations: u64,
}

/// Bounded, pointer-free diagnostic rows, retained across code-cache invalidation.
#[derive(Clone, Debug)]
pub struct JitExitProfile {
    pub code_id: u64,
    pub entry_pc: usize,
    /// Start of the instruction responsible for the exit, including its width prefix.
    pub instruction_pc: usize,
    pub exit_pc: usize,
    pub opcode: String,
    pub reason: u32,
    pub exits: u64,
    pub completed_bytecodes: u64,
    pub native_backedges: u64,
    pub native_backedges_to_entry: u64,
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
    pub native_get_named_property_hits: u64,
    pub native_get_named_property_misses: u64,
    pub native_array_length_hits: u64,
    pub native_dense_index_hits: u64,
    pub native_dense_index_misses: u64,
    pub native_string_own_hits: u64,
    pub native_string_own_misses: u64,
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
    pub method_call_completions: u64,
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
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct DecodedJitExit {
    pub kind: JitExitKind,
    pub offset: u32,
    pub remaining: u32,
    /// Allocation failure intentionally has no bytecode completion accounting.
    pub completed: Option<u32>,
    pub control: JitExitControl,
}

/// Decode the packed native result and apply bytecode accounting. The entry
/// budget is charged before each instruction: unexecuted exits subtract the
/// attempted instruction; successful operations and throws count it completed.
/// A throw is counted because the store operation already ran and must not be
/// replayed; this accounting choice is independent of its after-PC throw handoff.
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
        JitExitKind::Budget | JitExitKind::Completed | JitExitKind::Throw => Some(delta),
        JitExitKind::Alloc => None,
    };
    let control = match kind {
        JitExitKind::Throw => JitExitControl::ThrowAtOffset,
        JitExitKind::Alloc => JitExitControl::AllocTerminal,
        _ => JitExitControl::ResumeAtOffset,
    };
    DecodedJitExit { kind, offset, remaining, completed, control }
}

#[cfg(test)]
#[path = "jit_exit_contract_tests.rs"]
mod exit_contract_tests;

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
#[derive(Default)]
struct Backoff {
    last: Option<(usize, u32)>,
    streak: u8,
    cooldown: u16,
    delay: u16,
    probe: bool,
    generation: u64,
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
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
    ) {
        // An effectful helper can reenter this same code. Its newer observation
        // takes precedence over the suspended activation, including cooldown.
        if adaptive {
            if generation != self.generation {
                return;
            }
            self.generation = self.generation.wrapping_add(1);
        }
        if (reason == 3 || reason == 4 || reason == 5) && completed <= 8 {
            let key = (pc, reason);
            let same = self.last == Some(key);
            if adaptive && retry && same {
                self.delay = self.delay.saturating_mul(2).clamp(128, 1024);
                self.cooldown = self.delay;
                self.probe = true;
                return;
            }
            if !same {
                self.delay = 0;
            }
            self.streak = if same {
                self.streak.saturating_add(1)
            } else {
                1
            };
            self.last = Some(key);
            if self.streak >= 8 {
                self.delay = 64;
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

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) const BUDGET: u32 = 1024;

/// Helper-only success status. Generated code consumes it before packing a native exit.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) const JIT_RESUME_NAMED_STORE: u32 = 9;

// Combined helper site layout: cache index (32 bits), bytecode PC (16 bits),
// and resume state in the remaining high bits.
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) const NAMED_STORE_PC_SHIFT: u32 = 32;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) const NAMED_STORE_PC_BITS: u32 = 16;
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) const NAMED_STORE_RESUME_SHIFT: u32 = NAMED_STORE_PC_SHIFT + NAMED_STORE_PC_BITS;

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub(super) enum JitNamedStoreResume {
    Ineligible = 0,
    Eligible = 1,
    BudgetExhausted = 2,
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod windows {
    use std::collections::HashMap;

    use dynasmrt::{
        DynasmApi, DynasmLabelApi, ExecutableBuffer, VecAssembler, dynasm, mmap::MutableBuffer,
    };

    use super::super::{
        function::BytecodeFunction,
        instruction::{Instruction, InstructionIterator, OpCode, get_jump_offset},
        vm::{JitHelperResult, VM},
    };
    use super::{
        JitExitKind, JitNamedStoreResume, NAMED_STORE_PC_BITS, NAMED_STORE_PC_SHIFT,
        NAMED_STORE_RESUME_SHIFT,
    };
    use crate::runtime::HeapPtr;
    use crate::runtime::{type_utilities::to_boolean, value::Value};

    unsafe extern "C" fn jit_log_not(bits: u64) -> u64 {
        Value::bool(!to_boolean(Value::from_raw_bits(bits))).as_raw_bits()
    }

    fn dense_index(tier: Option<crate::common::options::JitReadTier>) -> bool {
        use crate::common::options::JitReadTier::*;
        matches!(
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
        matches!(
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

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut std::ffi::c_void;
        fn FlushInstructionCache(
            process: *mut std::ffi::c_void,
            base: *const std::ffi::c_void,
            size: usize,
        ) -> i32;
        fn RtlAddFunctionTable(table: *mut RuntimeFunction, count: u32, base: u64) -> u8;
        fn RtlDeleteFunctionTable(table: *mut RuntimeFunction) -> u8;
    }

    #[repr(C)]
    struct RuntimeFunction {
        begin_address: u32,
        end_address: u32,
        unwind_data: u32,
    }

    pub struct Code {
        buffer: ExecutableBuffer,
        table: Option<Box<RuntimeFunction>>,
        backoff: std::cell::RefCell<super::Backoff>,
        pub id: u64,
        pub entry: usize,
    }
    impl Drop for Code {
        fn drop(&mut self) {
            if let Some(table) = &mut self.table {
                // The OS may retain the table until deletion succeeds; never
                // release its storage or code while the registration remains.
                if unsafe { RtlDeleteFunctionTable(&mut **table) } == 0 {
                    std::process::abort();
                }
            }
        }
    }
    impl Code {
        pub fn enter(&self) -> (bool, bool, u64) {
            let mut backoff = self.backoff.borrow_mut();
            let (enter, retry) = backoff.enter();
            (enter, retry, backoff.generation)
        }
        pub fn record_exit(
            &self,
            pc: usize,
            reason: u32,
            completed: u32,
            adaptive: bool,
            retry: bool,
            generation: u64,
        ) {
            self.backoff
                .borrow_mut()
                .exit(pc, reason, completed, adaptive, retry, generation);
        }
        /// Caller owns the code across the call and makes all roots visible.
        /// An effectful property helper can collect and reenter the VM; result
        /// belongs exclusively to this native activation.
        pub unsafe fn run(
            &self,
            fp: *mut u8,
            budget: u32,
            vm: *mut VM,
            result: *mut JitHelperResult,
        ) -> u64 {
            let f: unsafe extern "C" fn(*mut u8, u32, *mut VM, *mut JitHelperResult) -> u64 =
                unsafe { std::mem::transmute(self.buffer.ptr(dynasmrt::AssemblyOffset(0))) };
            unsafe { f(fp, budget, vm, result) }
        }
    }

    fn supports_fallthrough(
        instr: &dyn Instruction,
        tier: Option<crate::common::options::JitReadTier>,
        pc: usize,
        allowed_call_pc: Option<usize>,
    ) -> bool {
        use crate::common::options::JitReadTier;
        let opcode = instr.opcode();
        if opcode == OpCode::CallWithReceiver {
            return matches!(
                tier,
                Some(
                    JitReadTier::MethodCall
                        | JitReadTier::MethodBitAnd
                        | JitReadTier::MethodSmiCompare
                )
            ) && allowed_call_pc.is_none_or(|allowed| pc == allowed)
                && instr.get_raw_operand_unsigned(4) == 0;
        }
        if opcode == OpCode::GetNamedProperty {
            return tier.is_some();
        }
        if opcode == OpCode::GetProperty {
            return dense_index(tier);
        }
        if matches!(opcode, OpCode::LooseEqual | OpCode::LooseNotEqual) {
            return matches!(
                tier,
                Some(
                    JitReadTier::OwnNull
                        | JitReadTier::MethodNull
                        | JitReadTier::MethodProto
                        | JitReadTier::MethodCall
                        | JitReadTier::MethodBitAnd
                        | JitReadTier::MethodSmiCompare
                )
            );
        }
        if opcode == OpCode::BitAnd {
            return matches!(tier, Some(JitReadTier::MethodBitAnd | JitReadTier::MethodSmiCompare));
        }
        if opcode == OpCode::Mul {
            return dense_mul(tier);
        }
        if opcode == OpCode::MulImm {
            return matches!(
                tier,
                Some(
                    JitReadTier::StringOwnMulImm
                        | JitReadTier::MethodNull
                        | JitReadTier::MethodProto
                        | JitReadTier::MethodCall
                        | JitReadTier::MethodBitAnd
                        | JitReadTier::MethodSmiCompare
                )
            );
        }
        if opcode == OpCode::LogNot {
            return matches!(
                tier,
                Some(
                    JitReadTier::DenseMulNot
                        | JitReadTier::StringOwn
                        | JitReadTier::StringOwnMulImm
                        | JitReadTier::MethodNull
                        | JitReadTier::MethodProto
                        | JitReadTier::MethodCall
                        | JitReadTier::MethodBitAnd
                        | JitReadTier::MethodSmiCompare
                )
            );
        }
        matches!(
            opcode,
            OpCode::Mov
                | OpCode::SetNamedProperty
                | OpCode::LoadImmediate
                | OpCode::LoadTrue
                | OpCode::LoadFalse
                | OpCode::LoadUndefined
                | OpCode::LoadNull
                | OpCode::Inc
                | OpCode::Dec
                | OpCode::Add
                | OpCode::Sub
                | OpCode::AddImm
                | OpCode::SubImm
                | OpCode::LessThan
                | OpCode::LessThanOrEqual
                | OpCode::GreaterThan
                | OpCode::GreaterThanOrEqual
                | OpCode::JumpTrue
                | OpCode::JumpFalse
                | OpCode::JumpToBooleanTrue
                | OpCode::JumpToBooleanFalse
                | OpCode::JumpTrueConstant
                | OpCode::JumpFalseConstant
                | OpCode::JumpToBooleanTrueConstant
                | OpCode::JumpToBooleanFalseConstant
        )
    }

    // Return: bits 0..32 = next bytecode offset, 32..40 = exit kind
    // (1 guard, 2 budget, 3 unsupported, 4 property cache miss,
    // 6 completed, 7 throw, 8 allocation failure),
    // 40..64 = remaining instruction budget. Non-budget exits charge the
    // current instruction, whether or not the operation completed.
    // Only trusted, internally generated bytecode may be compiled. Compilation
    // may not run the managed collector.
    pub fn compile(
        function: HeapPtr<BytecodeFunction>,
        entry: usize,
        tier: Option<crate::common::options::JitReadTier>,
        call_site: Option<(usize, usize)>,
        collect_stats: bool,
        read_helper: unsafe extern "C" fn(*mut VM, i32, i32, u32) -> u32,
        index_helper: unsafe extern "C" fn(*mut VM, i32, i32, i32) -> u32,
        compare_helper: unsafe extern "C" fn(*mut VM, i32, u64, u32) -> u32,
        direct_gc: bool,
        resume_named_store: bool,
        combined_named_store: bool,
        gc_helper: unsafe extern "C" fn(*mut VM, u32),
        property_helper: unsafe extern "C" fn(*mut VM, i32, i32, u32) -> u32,
        effectful_helper: unsafe extern "C" fn(
            *mut VM,
            u32,
            *mut JitHelperResult,
            JitNamedStoreResume,
        ) -> u32,
        combined_helper: unsafe extern "C" fn(*mut VM, u64, u64, *mut JitHelperResult) -> u32,
        call_helper: unsafe extern "C" fn(
            *mut VM,
            u32,
            *mut JitHelperResult,
            JitNamedStoreResume,
        ) -> u32,
        id: u64,
    ) -> Option<Code> {
        // The generated increments address the per-activation diagnostic field.
        let backedges_offset =
            i32::try_from(std::mem::offset_of!(JitHelperResult, native_backedges)).ok()?;
        let entry_backedges_offset =
            i32::try_from(std::mem::offset_of!(JitHelperResult, native_backedges_to_entry)).ok()?;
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
        let instructions: Vec<_> = InstructionIterator::new(bytes).collect();
        if instructions.len() > 4096 {
            return None;
        }
        // Supported operations other than an unconditional jump can fall through.
        // A well-formed function ends in a return/throw (unsupported here), or a
        // jump. Reject any stream that could fall off the generated code.
        if instructions
            .last()
            .is_none_or(|(instr, pc)| supports_fallthrough(*instr, tier, *pc, allowed_call_pc))
        {
            return None;
        }
        // Limit tier-up to loop headers targeted by a backwards bytecode jump.
        if !instructions.iter().any(|(instr, pc)| {
            get_jump_offset(function, *instr)
                .is_some_and(|delta| delta < 0 && pc.checked_add_signed(delta) == Some(entry))
        }) {
            return None;
        }
        // All label relocations below are PC-relative jumps within this buffer;
        // no relocation depends on the eventual mapped address. This permits
        // resolving into a Vec at base zero before allocating executable memory.
        let has_helper = instructions.iter().any(|(instr, pc)| match instr.opcode() {
            OpCode::SetNamedProperty => true,
            OpCode::CallWithReceiver => supports_fallthrough(*instr, tier, *pc, allowed_call_pc),
            OpCode::GetNamedProperty => tier.is_some(),
            OpCode::GetProperty => dense_index(tier),
            OpCode::LogNot => matches!(
                tier,
                Some(
                    crate::common::options::JitReadTier::DenseMulNot
                        | crate::common::options::JitReadTier::StringOwn
                        | crate::common::options::JitReadTier::StringOwnMulImm
                        | crate::common::options::JitReadTier::MethodNull
                        | crate::common::options::JitReadTier::MethodProto
                        | crate::common::options::JitReadTier::MethodCall
                        | crate::common::options::JitReadTier::MethodBitAnd
                        | crate::common::options::JitReadTier::MethodSmiCompare
                )
            ),
            OpCode::LooseEqual | OpCode::LooseNotEqual => {
                matches!(
                    tier,
                    Some(
                        crate::common::options::JitReadTier::OwnNull
                            | crate::common::options::JitReadTier::MethodNull
                            | crate::common::options::JitReadTier::MethodProto
                            | crate::common::options::JitReadTier::MethodCall
                            | crate::common::options::JitReadTier::MethodBitAnd
                            | crate::common::options::JitReadTier::MethodSmiCompare
                    )
                )
            }
            _ => false,
        });
        let nonleaf = direct_gc || has_helper || collect_stats;
        let mut ops = VecAssembler::<dynasmrt::x64::X64Relocation>::new(0);
        let labels: HashMap<usize, _> = instructions
            .iter()
            .map(|(_, p)| (*p, ops.new_dynamic_label()))
            .collect();
        let entry_label = *labels.get(&entry)?;
        if nonleaf {
            // Win64: shadow space + local slots, with 16-byte alignment at call.
            // The four-byte stack adjustment is the sole unwind operation.
            dynasm!(ops ; .arch x64 ; sub rsp, BYTE 72 ; mov QWORD [rsp+32], r8 ; mov QWORD [rsp+56], r9 ; jmp =>entry_label);
        } else {
            dynasm!(ops ; .arch x64 ; jmp =>entry_label);
        }
        for (index, &(instr, pc)) in instructions.iter().enumerate() {
            let label = labels[&pc];
            let budget = ops.new_dynamic_label();
            let fallback = ops.new_dynamic_label();
            let unsupported = ops.new_dynamic_label();
            dynasm!(ops ; =>label ; test edx, edx ; jz =>budget ; dec edx);
            let reg = |n: usize| -> Option<i32> {
                i32::try_from(instr.get_raw_operand_signed(n).checked_mul(8)?).ok()
            };
            let tag = Value::raw_smi(0).as_raw_bits() as i64;
            let smi_tag = (Value::raw_smi(0).as_raw_bits() >> 48) as i32;
            macro_rules! load_smi { ($offset:expr, $reg:ident) => { dynasm!(ops
                ; mov rax, QWORD [rcx + $offset]
                ; mov r8, rax
                ; shr r8, BYTE 48
                ; cmp r8d, smi_tag
                ; jne =>fallback
                ; mov $reg, eax
            ); }; }
            match instr.opcode() {
                OpCode::GetProperty if dense_index(tier) => {
                    let dest = reg(0)?;
                    let object = reg(1)?;
                    let key = reg(2)?;
                    let helper = index_helper as *const () as i64;
                    let read_miss = ops.new_dynamic_label();
                    dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                        ; mov rcx, QWORD [rsp+32] ; mov edx, dest ; mov r8d, object ; mov r9d, key
                        ; mov rax, QWORD helper ; call rax
                        ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                        ; test eax, eax ; jz =>read_miss ; jmp >index_done
                        ; =>read_miss ; mov rax, QWORD ((4u64 << 32) | pc as u64) as i64 ; jmp >exit
                        ; index_done:);
                }
                OpCode::GetNamedProperty if tier.is_some() => {
                    let dest = reg(0)?;
                    let object = reg(1)?;
                    let cache = i32::try_from(instr.get_raw_operand_unsigned(3)).ok()?;
                    let helper = read_helper as *const () as i64;
                    let read_miss = ops.new_dynamic_label();
                    dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                        ; mov rcx, QWORD [rsp+32] ; mov edx, dest ; mov r8d, object ; mov r9d, cache
                        ; mov rax, QWORD helper ; call rax
                        ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                        ; test eax, eax ; jz =>read_miss ; jmp >read_done
                        ; =>read_miss ; mov rax, QWORD ((4u64 << 32) | pc as u64) as i64 ; jmp >exit
                        ; read_done:);
                }
                OpCode::LooseEqual | OpCode::LooseNotEqual
                    if matches!(
                        tier,
                        Some(
                            crate::common::options::JitReadTier::OwnNull
                                | crate::common::options::JitReadTier::MethodNull
                                | crate::common::options::JitReadTier::MethodProto
                                | crate::common::options::JitReadTier::MethodCall
                                | crate::common::options::JitReadTier::MethodBitAnd
                                | crate::common::options::JitReadTier::MethodSmiCompare
                        )
                    ) =>
                {
                    let dest = reg(0)?;
                    let operands = ((reg(2)? as u32 as u64) << 32 | reg(1)? as u32 as u64) as i64;
                    let negate = i32::from(instr.opcode() == OpCode::LooseNotEqual);
                    let helper = compare_helper as *const () as i64;
                    let compare_done = ops.new_dynamic_label();
                    if tier == Some(crate::common::options::JitReadTier::MethodSmiCompare) {
                        let slow = ops.new_dynamic_label();
                        let l = reg(1)?;
                        let r = reg(2)?;
                        dynasm!(ops ; mov rax, QWORD [rcx+l] ; mov r8, rax
                            ; shr r8, BYTE 48 ; cmp r8d, smi_tag ; jne =>slow
                            ; mov r9d, eax ; mov rax, QWORD [rcx+r] ; mov r8, rax
                            ; shr r8, BYTE 48 ; cmp r8d, smi_tag ; jne =>slow
                            ; cmp r9d, eax);
                        if negate == 0 {
                            dynasm!(ops ; sete r9b);
                        } else {
                            dynasm!(ops ; setne r9b);
                        }
                        let false_bits = Value::bool(false).as_raw_bits() as i64;
                        dynasm!(ops ; movzx r9d, r9b ; mov rax, QWORD false_bits
                            ; or rax, r9 ; mov QWORD [rcx+dest], rax ; jmp =>compare_done
                            ; =>slow);
                    }
                    dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                        ; mov rcx, QWORD [rsp+32] ; mov edx, dest ; mov r8, QWORD operands ; mov r9d, negate
                        ; mov rax, QWORD helper ; call rax
                        ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                        ; test eax, eax ; jz =>fallback ; =>compare_done);
                }
                OpCode::CallWithReceiver
                    if supports_fallthrough(instr, tier, pc, allowed_call_pc) =>
                {
                    let (successor, successor_pc) = *instructions.get(index + 1)?;
                    let can_resume =
                        supports_fallthrough(successor, tier, successor_pc, allowed_call_pc)
                            || (matches!(successor.opcode(), OpCode::Jump | OpCode::JumpConstant)
                                && get_jump_offset(function, successor)
                                    .and_then(|delta| successor_pc.checked_add_signed(delta))
                                    .is_some_and(|target| labels.contains_key(&target)));
                    let after_pc = i32::try_from(successor_pc).ok()?;
                    let call = call_helper as *const () as i64;
                    dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx);
                    if can_resume {
                        dynasm!(ops ; mov r9d, JitNamedStoreResume::Eligible as i32
                            ; mov eax, JitNamedStoreResume::BudgetExhausted as i32
                            ; test edx, edx ; cmovz r9d, eax);
                    } else {
                        dynasm!(ops ; mov r9d, JitNamedStoreResume::Ineligible as i32);
                    }
                    dynasm!(ops ; mov rcx, QWORD [rsp+32] ; mov edx, pc as i32
                        ; mov r8, QWORD [rsp+56] ; mov rax, QWORD call ; call rax
                        ; mov edx, DWORD [rsp+48]);
                    if can_resume {
                        let successor_label = labels[&successor_pc];
                        dynasm!(ops ; cmp eax, super::JIT_RESUME_NAMED_STORE as i32
                            ; jne >call_exit ; mov rcx, QWORD [rsp+40] ; jmp =>successor_label
                            ; call_exit:);
                    }
                    dynasm!(ops ; cmp eax, JitExitKind::PreflightMiss as i32 ; jne >call_completed
                        ; mov rax, QWORD ((JitExitKind::PreflightMiss as u64) << 32 | pc as u64) as i64
                        ; jmp >exit ; call_completed:
                        ; shl rax, BYTE 32 ; or rax, after_pc ; jmp >exit);
                }
                OpCode::SetNamedProperty => {
                    let object = reg(0)?;
                    let value = reg(2)?;
                    let cache = i32::try_from(instr.get_raw_operand_unsigned(3)).ok()?;
                    let helper = property_helper as *const () as i64;
                    let effectful = effectful_helper as *const () as i64;
                    let (successor, successor_pc) = *instructions.get(index + 1)?;
                    let can_resume = resume_named_store
                        && (supports_fallthrough(successor, tier, successor_pc, allowed_call_pc)
                            || (matches!(successor.opcode(), OpCode::Jump | OpCode::JumpConstant)
                                && get_jump_offset(function, successor)
                                    .and_then(|delta| successor_pc.checked_add_signed(delta))
                                    .is_some_and(|target| labels.contains_key(&target))));
                    let after_pc = i32::try_from(successor_pc).ok()?;
                    let miss = ops.new_dynamic_label();
                    let done = ops.new_dynamic_label();
                    if combined_named_store {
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
                        dynasm!(ops ; mov rax, QWORD combined ; call rax
                            ; mov edx, DWORD [rsp+48]
                            ; test eax, eax ; jz =>done);
                    } else {
                        dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                            ; mov rcx, QWORD [rsp+32] ; mov edx, object ; mov r8d, value ; mov r9d, cache
                            ; mov rax, QWORD helper ; call rax
                            ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                            ; test eax, eax ; jz =>miss ; jmp =>done
                            ; =>miss);
                        if can_resume {
                            let eligible = JitNamedStoreResume::Eligible as i32;
                            let exhausted = JitNamedStoreResume::BudgetExhausted as i32;
                            dynasm!(ops ; mov r9d, eligible ; mov eax, exhausted
                            ; test edx, edx ; cmovz r9d, eax);
                        } else {
                            dynasm!(ops ; mov r9d, JitNamedStoreResume::Ineligible as i32);
                        }
                        dynasm!(ops
                        ; mov rcx, QWORD [rsp+32] ; mov edx, pc as i32 ; mov r8, QWORD [rsp+56]
                        ; mov rax, QWORD effectful ; call rax
                        ; mov edx, DWORD [rsp+48]);
                    }
                    if can_resume {
                        let successor_label = labels[&successor_pc];
                        let exit = ops.new_dynamic_label();
                        dynasm!(ops
                            ; cmp eax, super::JIT_RESUME_NAMED_STORE as i32 ; jne =>exit
                            ; mov rcx, QWORD [rsp+40] ; jmp =>successor_label
                            ; =>exit);
                    }
                    dynasm!(ops ; shl rax, BYTE 32 ; or rax, after_pc ; jmp >exit ; =>done);
                    if combined_named_store {
                        dynasm!(ops ; mov rcx, QWORD [rsp+40]);
                    }
                }
                OpCode::Mov => {
                    let d = reg(0)?;
                    let s = reg(1)?;
                    dynasm!(ops ; mov rax, QWORD [rcx+s] ; mov QWORD [rcx+d], rax);
                }
                OpCode::LoadImmediate => {
                    let d = reg(0)?;
                    let v =
                        Value::raw_smi(instr.get_raw_operand_signed(1) as i32).as_raw_bits() as i64;
                    dynasm!(ops ; mov rax, QWORD v ; mov QWORD [rcx+d], rax);
                }
                OpCode::LoadTrue | OpCode::LoadFalse | OpCode::LoadUndefined | OpCode::LoadNull => {
                    let d = reg(0)?;
                    let v = match instr.opcode() {
                        OpCode::LoadTrue => Value::bool(true),
                        OpCode::LoadFalse => Value::bool(false),
                        OpCode::LoadNull => Value::null(),
                        _ => Value::undefined(),
                    }
                    .as_raw_bits() as i64;
                    dynasm!(ops ; mov rax, QWORD v ; mov QWORD [rcx+d], rax);
                }
                OpCode::BitAnd
                    if matches!(
                        tier,
                        Some(
                            crate::common::options::JitReadTier::MethodBitAnd
                                | crate::common::options::JitReadTier::MethodSmiCompare
                        )
                    ) =>
                {
                    let d = reg(0)?;
                    let l = reg(1)?;
                    let r = reg(2)?;
                    load_smi!(l, r9d);
                    load_smi!(r, r10d);
                    dynasm!(ops ; and r9d, r10d ; mov rax, QWORD tag ; or rax, r9 ; mov QWORD [rcx+d], rax);
                }
                OpCode::Inc | OpCode::Dec => {
                    let d = reg(0)?;
                    load_smi!(d, r9d);
                    if instr.opcode() == OpCode::Inc {
                        dynasm!(ops ; add r9d, BYTE 1);
                    } else {
                        dynasm!(ops ; sub r9d, BYTE 1);
                    }
                    dynasm!(ops ; jo =>fallback ; mov rax, QWORD tag ; or rax, r9 ; mov QWORD [rcx+d], rax);
                }
                OpCode::Add | OpCode::Sub | OpCode::AddImm | OpCode::SubImm => {
                    let d = reg(0)?;
                    let l = reg(1)?;
                    load_smi!(l, r9d);
                    if matches!(instr.opcode(), OpCode::Add | OpCode::Sub) {
                        let r = reg(2)?;
                        load_smi!(r, r10d);
                    } else {
                        let v = instr.get_raw_operand_signed(2) as i32;
                        dynasm!(ops ; mov r10d, v);
                    }
                    if matches!(instr.opcode(), OpCode::Add | OpCode::AddImm) {
                        dynasm!(ops ; add r9d, r10d);
                    } else {
                        dynasm!(ops ; sub r9d, r10d);
                    }
                    dynasm!(ops ; jo =>fallback ; mov rax, QWORD tag ; or rax, r9 ; mov QWORD [rcx+d], rax);
                }
                OpCode::Mul | OpCode::MulImm
                    if dense_mul(tier)
                        && (instr.opcode() == OpCode::Mul
                            || matches!(
                                tier,
                                Some(
                                    crate::common::options::JitReadTier::StringOwnMulImm
                                        | crate::common::options::JitReadTier::MethodNull
                                        | crate::common::options::JitReadTier::MethodProto
                                        | crate::common::options::JitReadTier::MethodCall
                                        | crate::common::options::JitReadTier::MethodBitAnd
                                        | crate::common::options::JitReadTier::MethodSmiCompare
                                )
                            )) =>
                {
                    let d = reg(0)?;
                    let l = reg(1)?;
                    load_smi!(l, r9d);
                    if instr.opcode() == OpCode::Mul {
                        let r = reg(2)?;
                        load_smi!(r, r10d);
                    } else {
                        let v = instr.get_raw_operand_signed(2) as i32;
                        dynasm!(ops ; mov r10d, v);
                    }
                    // A zero product with opposite signs is negative zero in JS.
                    let nonzero = ops.new_dynamic_label();
                    dynasm!(ops ; mov r11d, r9d ; xor r11d, r10d
                        ; imul r9d, r10d ; jo =>fallback
                        ; test r9d, r9d ; jnz =>nonzero
                        ; test r11d, r11d ; js =>fallback
                        ; =>nonzero ; mov rax, QWORD tag ; or rax, r9
                        ; mov QWORD [rcx+d], rax);
                }
                OpCode::LogNot
                    if matches!(
                        tier,
                        Some(
                            crate::common::options::JitReadTier::DenseMulNot
                                | crate::common::options::JitReadTier::StringOwn
                                | crate::common::options::JitReadTier::StringOwnMulImm
                                | crate::common::options::JitReadTier::MethodNull
                                | crate::common::options::JitReadTier::MethodProto
                                | crate::common::options::JitReadTier::MethodCall
                                | crate::common::options::JitReadTier::MethodBitAnd
                                | crate::common::options::JitReadTier::MethodSmiCompare
                        )
                    ) =>
                {
                    let d = reg(0)?;
                    let source = reg(1)?;
                    let helper = jit_log_not as *const () as i64;
                    dynasm!(ops ; mov QWORD [rsp+40], rcx ; mov DWORD [rsp+48], edx
                        ; mov rcx, QWORD [rcx+source] ; mov rax, QWORD helper ; call rax
                        ; mov rcx, QWORD [rsp+40] ; mov edx, DWORD [rsp+48]
                        ; mov QWORD [rcx+d], rax);
                }
                OpCode::LessThan
                | OpCode::LessThanOrEqual
                | OpCode::GreaterThan
                | OpCode::GreaterThanOrEqual => {
                    let d = reg(0)?;
                    let l = reg(1)?;
                    let r = reg(2)?;
                    load_smi!(l, r9d);
                    load_smi!(r, r10d);
                    dynasm!(ops ; cmp r9d, r10d);
                    match instr.opcode() {
                        OpCode::LessThan => dynasm!(ops ; setl r9b),
                        OpCode::LessThanOrEqual => dynasm!(ops ; setle r9b),
                        OpCode::GreaterThan => dynasm!(ops ; setg r9b),
                        _ => dynasm!(ops ; setge r9b),
                    }
                    let false_bits = Value::bool(false).as_raw_bits() as i64;
                    dynasm!(ops ; movzx r9d, r9b ; mov rax, QWORD false_bits ; or rax, r9 ; mov QWORD [rcx+d], rax);
                }
                OpCode::Jump | OpCode::JumpConstant => {
                    let target = pc.checked_add_signed(get_jump_offset(function, instr)?)?;
                    if let Some(target_label) = labels.get(&target) {
                        if collect_stats && target < pc {
                            dynasm!(ops ; mov r8, QWORD [rsp+56] ; inc QWORD [r8 + backedges_offset]);
                            if target == entry {
                                dynasm!(ops ; inc QWORD [r8 + entry_backedges_offset]);
                            }
                        }
                        dynasm!(ops ; jmp =>*target_label);
                    } else {
                        dynasm!(ops ; jmp =>fallback);
                    }
                }
                OpCode::JumpTrue
                | OpCode::JumpFalse
                | OpCode::JumpToBooleanTrue
                | OpCode::JumpToBooleanFalse
                | OpCode::JumpTrueConstant
                | OpCode::JumpFalseConstant
                | OpCode::JumpToBooleanTrueConstant
                | OpCode::JumpToBooleanFalseConstant => {
                    let c = reg(0)?;
                    let target = pc.checked_add_signed(get_jump_offset(function, instr)?)?;
                    let backwards = target < pc;
                    let to_entry = target == entry;
                    let target = *labels.get(&target)?;
                    let fallthrough = ops.new_dynamic_label();
                    let false_bits = Value::bool(false).as_raw_bits() as i64;
                    let true_bits = Value::bool(true).as_raw_bits() as i64;
                    dynasm!(ops ; mov rax, QWORD [rcx+c] ; mov r8, QWORD false_bits ; cmp rax, r8 ; je >false_value ; mov r8, QWORD true_bits ; cmp rax, r8 ; jne =>fallback);
                    let jump_on_true = matches!(
                        instr.opcode(),
                        OpCode::JumpTrue
                            | OpCode::JumpToBooleanTrue
                            | OpCode::JumpTrueConstant
                            | OpCode::JumpToBooleanTrueConstant
                    );
                    if jump_on_true {
                        if collect_stats && backwards {
                            dynasm!(ops ; mov r8, QWORD [rsp+56] ; inc QWORD [r8 + backedges_offset]);
                            if to_entry {
                                dynasm!(ops ; inc QWORD [r8 + entry_backedges_offset]);
                            }
                        }
                        dynasm!(ops ; jmp =>target);
                    } else {
                        dynasm!(ops ; jmp =>fallthrough);
                    }
                    dynasm!(ops ; false_value:);
                    if !jump_on_true {
                        if collect_stats && backwards {
                            dynasm!(ops ; mov r8, QWORD [rsp+56] ; inc QWORD [r8 + backedges_offset]);
                            if to_entry {
                                dynasm!(ops ; inc QWORD [r8 + entry_backedges_offset]);
                            }
                        }
                        dynasm!(ops ; jmp =>target);
                    }
                    dynasm!(ops ; =>fallthrough);
                }
                _ => {
                    // Use the emitter's own opcode dispatch as the support check.
                    if pc == entry {
                        return None;
                    }
                    dynasm!(ops ; jmp =>unsupported);
                }
            }
            // Every basic block falls through to the next generated instruction.
            // Put cold exits out of the fallthrough path.
            let after = ops.new_dynamic_label();
            dynasm!(ops ; jmp =>after
                ; =>fallback ; mov rax, QWORD ((1u64 << 32) | pc as u64) as i64 ; jmp >exit
                ; =>unsupported ; mov rax, QWORD ((3u64 << 32) | pc as u64) as i64 ; jmp >exit
                ; =>budget);
            if direct_gc {
                let helper = gc_helper as *const () as i64;
                dynasm!(ops ; mov rcx, QWORD [rsp+32] ; mov edx, pc as i32
                    ; mov rax, QWORD helper ; call rax
                    ; mov rax, QWORD ((2u64 << 32) | pc as u64) as i64
                    ; add rsp, BYTE 72 ; ret);
            } else {
                dynasm!(ops ; mov rax, QWORD ((2u64 << 32) | pc as u64) as i64 ; jmp >exit);
            }
            dynasm!(ops ; exit: ; shl rdx, BYTE 40 ; or rax, rdx);
            if nonleaf {
                dynasm!(ops ; add rsp, BYTE 72);
            }
            dynasm!(ops ; ret ; =>after);
        }
        // The final instruction cannot fall through, as checked above. Trap if
        // this invariant is ever broken instead of retrying a completed opcode.
        dynasm!(ops ; ud2);
        publish_with_frame(ops.finalize().ok()?, if nonleaf { Some(72) } else { None }, id, entry)
    }

    /// Finish the buffer and register unwind data before it becomes callable.
    #[cfg(test)]
    fn publish(code: Vec<u8>, nonleaf: bool, id: u64, entry: usize) -> Option<Code> {
        publish_with_frame(code, if nonleaf { Some(56) } else { None }, id, entry)
    }

    fn publish_with_frame(
        mut code: Vec<u8>,
        frame_size: Option<u8>,
        id: u64,
        entry: usize,
    ) -> Option<Code> {
        let code_end = u32::try_from(code.len()).ok()?;
        let unwind_offset = if let Some(frame_size) = frame_size {
            if !(8..=128).contains(&frame_size) || frame_size % 8 != 0 {
                return None;
            }
            while code.len() % 4 != 0 {
                code.push(0);
            }
            let offset = u32::try_from(code.len()).ok()?;
            // UNWIND_INFO v1, four-byte prologue, one UWOP_ALLOC_SMALL.
            let alloc_small = ((frame_size / 8 - 1) << 4) | 2;
            code.extend_from_slice(&[1, 4, 1, 0, 4, alloc_small, 0, 0]);
            Some(offset)
        } else {
            None
        };
        u32::try_from(code.len()).ok()?;
        let mut writable = MutableBuffer::new(code.len()).ok()?;
        writable.set_len(code.len());
        writable.copy_from_slice(&code);
        let buffer = writable.make_exec().ok()?;
        // Windows requires instruction-cache synchronization after publishing
        // code. Discard the buffer on failure and continue interpreting.
        let flushed = unsafe {
            FlushInstructionCache(GetCurrentProcess(), buffer.as_ptr().cast(), buffer.len())
        };
        if flushed == 0 {
            return None;
        }
        let mut table = unwind_offset.map(|offset| {
            Box::new(RuntimeFunction {
                begin_address: 0,
                end_address: code_end,
                unwind_data: offset,
            })
        });
        if let Some(table) = &mut table {
            if unsafe { RtlAddFunctionTable(&mut **table, 1, buffer.as_ptr() as u64) } == 0 {
                return None;
            }
        }
        Some(Code { buffer, table, backoff: Default::default(), id, entry })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn backoff_only_retries_repeated_short_exits() {
            let mut state = super::super::Backoff::default();
            for _ in 0..8 {
                assert_eq!(state.enter(), (true, false));
                state.exit(10, 3, 3, false, false, state.generation);
            }
            for _ in 0..64 {
                assert_eq!(state.enter(), (false, false));
            }
            assert_eq!(state.enter(), (true, true));
            for _ in 0..20 {
                state.exit(10, 2, 1024, false, false, state.generation);
                assert_eq!(state.enter(), (true, false));
            }
            for _ in 0..20 {
                state.exit(10, 1, 0, false, false, state.generation);
                assert_eq!(state.enter(), (true, false));
            }
            for _ in 0..20 {
                state.exit(10, 3, 9, false, false, state.generation);
                assert_eq!(state.enter(), (true, false));
            }
            for i in 0..20 {
                state.exit(10 + i % 2, 4, 0, false, false, state.generation);
                assert_eq!(state.enter(), (true, false));
            }
        }

        #[test]
        fn adaptive_backoff_doubles_only_matching_retries_and_resets() {
            let mut state = super::super::Backoff::default();
            for _ in 0..8 {
                assert_eq!(state.enter(), (true, false));
                state.exit(10, 3, 8, true, false, state.generation);
            }
            for delay in [64, 128, 256, 512, 1024, 1024] {
                for _ in 0..delay {
                    assert_eq!(state.enter(), (false, false));
                }
                assert_eq!(state.enter(), (true, true));
                state.exit(10, 3, 8, true, true, state.generation);
            }
            for _ in 0..1024 {
                assert_eq!(state.enter(), (false, false));
            }
            assert_eq!(state.enter(), (true, true));
            state.exit(11, 3, 8, true, true, state.generation);
            for _ in 0..7 {
                assert_eq!(state.enter(), (true, false));
                state.exit(11, 3, 8, true, false, state.generation);
            }
            for _ in 0..64 {
                assert_eq!(state.enter(), (false, false));
            }
            assert_eq!(state.enter(), (true, true));
            state.exit(11, 3, 9, true, true, state.generation);
            assert_eq!(state.enter(), (true, false));
            assert_eq!(state.delay, 0);
        }

        #[test]
        fn adaptive_backoff_keeps_newer_nested_observation() {
            let mut state = super::super::Backoff::default();
            for _ in 0..8 {
                assert_eq!(state.enter(), (true, false));
                state.exit(10, 3, 0, true, false, state.generation);
            }
            for _ in 0..64 {
                assert_eq!(state.enter(), (false, false));
            }
            assert_eq!(state.enter(), (true, true));
            let outer_generation = state.generation;
            // A nested activation observes a different exit and establishes its
            // own cooldown before the older outer activation returns.
            for _ in 0..8 {
                assert_eq!(state.enter(), (true, false));
                state.exit(11, 4, 0, true, false, state.generation);
            }
            state.exit(10, 3, 0, true, true, outer_generation);
            assert_eq!(state.last, Some((11, 4)));
            assert_eq!(state.cooldown, 64);
            assert_eq!(state.delay, 64);
            for _ in 0..64 {
                assert_eq!(state.enter(), (false, false));
            }
            assert_eq!(state.enter(), (true, true));
            state.exit(11, 4, 0, true, true, state.generation);
            assert_eq!(state.cooldown, 128);
        }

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
            extern "C" fn helper(fp: usize, budget: u32, vm: usize, record: *mut Record) -> u32 {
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
            let f: extern "C" fn(usize, u32, usize, *mut Record) -> u32 =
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
            extern "C" fn helper(fp: u64, budget: u32, vm: u64, record: *mut Record) -> u32 {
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
            let code =
                publish_with_frame(ops.finalize().unwrap().to_vec(), Some(72), 0, 0).unwrap();
            let f: extern "C" fn(u64, u32, u64, *mut Record) -> u32 =
                unsafe { std::mem::transmute(code.buffer.as_ptr()) };
            for status in 0..5 {
                let mut record = Record { fp: 0, budget: 0, status, vm: 0, calls: 0 };
                assert_eq!(f(0x1122, 0x3344, 0x5566, &mut record), status);
                assert_eq!(
                    (record.fp, record.budget, record.vm, record.calls),
                    (0x1122, 0x3344, 0x5566, 1)
                );
            }
            let pc = code.buffer.as_ptr() as u64;
            let mut base = 0;
            let entry = unsafe { RtlLookupFunctionEntry(pc + 4, &mut base, std::ptr::null_mut()) };
            assert!(!entry.is_null());
            assert_eq!(base, pc);
            #[repr(align(16))]
            struct Context([u8; 1232]);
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
                *(context.0.as_mut_ptr().add(248) as *mut u64) = pc + 4;
                let mut data = std::ptr::null_mut();
                let mut establisher = 0;
                RtlVirtualUnwind(
                    0,
                    base,
                    pc + 4,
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

        #[test]
        fn leaf_publish_has_no_unwind_table() {
            let code = publish(vec![0xc3], false, 0, 0).unwrap();
            assert!(code.table.is_none());
            let f: extern "C" fn() = unsafe { std::mem::transmute(code.buffer.as_ptr()) };
            f();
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

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
pub(super) use windows::{Code, compile};
