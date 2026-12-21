//! A tail transfer between two bodies with the same Win64 frame layout.
//! The VM stack itself is the continuation stack.

use super::*;
use crate::runtime::bytecode::jit::JitExitKind;

/// Called from the shared exit stub with all JS values in VM slots. Null means
/// the original packed exit still needs to be handled by the outer dispatcher.
/// A non-null FP commits the exit and installs a new internal body label.
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_direct_link(
    vm: *mut VM,
    result: *mut JitHelperResult,
    packed: u64,
) -> *mut u8 {
    let vm = unsafe { &mut *vm };
    let result = unsafe { &mut *result };
    let Some(next) = resolve(vm, result, packed) else {
        return std::ptr::null_mut();
    };
    // No allocation in the managed heap, JS dispatch or code eviction between
    // resolution and the jump. The unchanged cache owns the outgoing body
    // until execution has left its stub. The new segment pins the destination.
    let pc = vm.finish_linked_segment(result, packed);
    assert_eq!(pc.addr(), next.segment.base + next.entry_pc);
    if next.segment.origin == JitEntryOrigin::Function {
        vm.jit.backoff_stats.linked_calls += 1;
    } else {
        vm.jit.backoff_stats.linked_returns += 1;
    }
    *result = next;
    vm.fp().cast()
}

fn resolve(vm: &mut VM, result: &mut JitHelperResult, packed: u64) -> Option<JitHelperResult> {
    let budget = (packed >> 40) as u32;
    if budget == 0
        // Account for both outgoing work that has not yet been charged and
        // the budget that the next segment would inherit.
        || (vm.instructions_since_safepoint
            + u64::from(result.segment.budget - result.accounted)
            >= DEFAULT_SAFEPOINT_INTERVAL
            && vm.control.requires_poll())
        || result.error.is_some()
        || vm.jit.code_epoch != result.code_epoch
        || !vm.jit.link_eligible
        || vm.jit.effectful_depth != 0
        || vm.jit.named_store_helper_depth != 0
        || vm.jit.method_call_depth != 0
    {
        return None;
    }
    let frame = vm.stack_frame();
    if frame.is_rust_caller() {
        return None;
    }
    let current = &result.segment;
    let kind = ((packed >> 32) & 0xff) as u32;
    if kind == JitExitKind::FrameHandoff as u32 {
        // The Call helper has already installed the new JS frame and
        // published its entry PC. A miss must resume that frame at its
        // entry, never replay the call.
        let base = vm.published_pc().addr();
        let function = frame.closure().function_ptr();
        if !matches!(result.instruction_opcode,
            Some(OpCode::Call | OpCode::CallWithReceiver | OpCode::CallVarargs))
            || function.bytecode().as_ptr().addr() != base
            || function.is_async()
            || function.is_generator()
            || vm.jit.function_threshold == 0
            // The outgoing entry's backoff is recorded after resolution.
            // Don't pre-admit that same entry during direct recursion.
            || (base == current.base && current.origin == JitEntryOrigin::Function)
        {
            return None;
        }
        let call_pc = result.instruction_offset?;
        let call_key = (result.code_id, u64::from(call_pc), base, result.code_epoch);
        let cached = vm
            .jit
            .link_call_cache
            .as_ref()
            .filter(|entry| entry.key == call_key)
            .map(|entry| {
                (
                    entry.code.clone(),
                    entry.retry,
                    entry.generation,
                    entry.target,
                    true,
                )
            });
        let Some((code, retry, generation, target, hit)) = cached.or_else(|| {
            let resolved = vm
                .jit
                .code
                .link_function_cached(result.code_id, call_pc, base, result.code_epoch);
            if let Some((code, retry, generation, target, _)) = &resolved {
                vm.jit.link_call_cache = Some(super::super::jit_state::LinkTransition {
                    key: call_key,
                    code: code.clone(),
                    target: *target,
                    retry: *retry,
                    generation: *generation,
                });
            }
            resolved
        }) else {
            // Only a fully validated Call can nominate a short function.
            // The dispatcher does any compilation after unwinding this stub.
            if vm.jit.auto_link
                && let Some(caller) = frame.previous_frame()
            {
                let caller_function = caller.closure().function_ptr();
                let caller_bytes = caller_function.bytecode();
                let caller_base = caller_bytes.as_ptr().addr();
                if caller_base == current.base
                    && let Some(return_pc) =
                        frame.return_address().addr().checked_sub(caller_base)
                    && return_pc < caller_bytes.len()
                {
                    result.hot_link = vm.jit.code.observe_link_opportunity(
                        caller_base,
                        result.code_id,
                        return_pc,
                        base,
                    );
                }
            }
            return None;
        };
        vm.jit.backoff_stats.link_call_cache_hits += u64::from(hit);
        vm.jit.backoff_stats.retries += u64::from(retry);
        // Refresh the callee function's native-entry cache so a later
        // ordinary (unlinked) call is admitted by one load. Generation
        // is the code epoch the link validated under.
        let mut callee = frame.closure().function_ptr();
        callee.set_native_entry(target.addr(), result.code_epoch);
        if vm.jit.stats_enabled {
            vm.jit.backoff_stats.native_entry_installs += 1;
        }
        Some(
            NativeSegment {
                code,
                base,
                retry,
                generation,
                budget,
                origin: JitEntryOrigin::Function,
            }
            .start(0, target, result.code_epoch),
        )
    } else if kind == JitExitKind::Return as u32
        && current.base == frame.closure().function_ptr().bytecode().as_ptr().addr()
    {
        let caller = frame.previous_frame()?;
        let caller_function = caller.closure().function_ptr();
        let caller_bytes = caller_function.bytecode();
        let caller_base = caller_bytes.as_ptr().addr();
        let return_pc = frame.return_address().addr().checked_sub(caller_base)?;
        if return_pc >= caller_bytes.len() {
            return None;
        }
        // A recursive return to this very site must charge its short exit
        // before testing the site's cooldown in ordinary dispatch.
        if current.origin == JitEntryOrigin::JitReturn
            && caller_base == current.base
            && return_pc == result.entry_pc
        {
            return None;
        }
        // Inspect the saved PC before popping. Cache eviction or moving GC
        // invalidates the entire chain via code_epoch. Also check the live
        // owner, code ID, approved return site and its independent cooldown.
        let return_key = (
            caller_base as u64,
            return_pc as u64,
            current.base,
            result.code_epoch,
        );
        let (code, target) = match vm
            .jit
            .link_return_cache
            .as_ref()
            .filter(|entry| entry.key == return_key)
        {
            Some(entry) => (entry.code.clone(), entry.target),
            None => {
                let (code, target) = vm.jit.code.link_return(caller_base, return_pc)?;
                vm.jit.link_return_cache = Some(super::super::jit_state::LinkTransition {
                    key: return_key,
                    code: code.clone(),
                    target,
                    retry: false,
                    generation: 0,
                });
                (code, target)
            }
        };
        Some(
            NativeSegment {
                code,
                base: caller_base,
                retry: false,
                generation: 0,
                budget,
                origin: JitEntryOrigin::JitReturn,
            }
            .start(return_pc, target, result.code_epoch),
        )
    } else {
        None
    }
}
