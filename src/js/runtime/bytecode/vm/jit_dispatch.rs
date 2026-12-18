//! Baseline entry policy for one invocation of the interpreter dispatch loop.

use super::{
    VM,
    jit_bridge::{JitDispatchOutcome, JitEntryOrigin},
};
use crate::runtime::{
    EvalResult,
    bytecode::jit::JitExitKind,
    gc::{GcType, Heap},
};

pub(super) enum Next {
    Continue(*const u8),
    Return,
}

/// Keep the candidate off the VM so reentrant dispatch cannot consume it.
pub(super) struct Dispatch {
    candidate: Option<(JitEntryOrigin, bool)>,
    allow_calls: bool,
}

impl Dispatch {
    pub(super) fn new(vm: &VM) -> Self {
        let allow_calls = vm.cx().options.jit
            && vm.cx().options.jit_read_tier.is_none()
            && vm.jit.effectful_depth == 0
            && vm.jit.named_store_helper_depth == 0
            && vm.jit.method_call_depth == 0;
        Self { candidate: None, allow_calls }
    }

    #[inline(always)]
    pub(super) fn on_branch(&mut self, from: *const u8, to: *const u8) {
        self.candidate = (to.addr() < from.addr()).then_some((JitEntryOrigin::Osr, false));
    }

    /// Both ordinary Call paths reach here only after the VM has pushed a JS
    /// frame and initialized the receiver, arguments and local registers.
    #[inline(always)]
    pub(super) fn on_call(&mut self, vm: &VM) {
        self.on_call_with_link(vm, false);
    }

    #[inline(always)]
    fn on_call_with_link(&mut self, vm: &VM, hot_link: bool) {
        if !self.allow_calls || vm.jit.function_threshold == 0 {
            return;
        }
        let function = vm.stack_frame().closure().function_ptr();
        if !function.is_generator()
            && !function.is_async()
            && (!vm.jit.function_cached_only
                || vm
                    .jit
                    .code
                    .may_enter_function(function.bytecode().as_ptr() as usize))
        {
            self.candidate = Some((JitEntryOrigin::Function, hot_link));
        }
    }

    #[inline(always)]
    pub(super) fn on_return(&mut self, vm: &VM, pc: *const u8) {
        if self.allow_calls && vm.jit.code.may_resume_at(pc.addr()) {
            self.candidate = Some((JitEntryOrigin::VmReturn, false));
        }
    }

    /// None leaves the next instruction to the interpreter. Consume the candidate
    /// before executing any code that might throw or reenter the VM.
    #[inline(always)]
    pub(super) fn try_enter(&mut self, vm: &mut VM, pc: *const u8) -> Option<EvalResult<Next>> {
        let (origin, hot_link) = self.candidate.take()?;
        if !vm.cx().options.jit {
            return None;
        }
        let result = vm.try_jit(pc, origin, hot_link)?;
        Some(result.map(|outcome| self.after_exit(vm, outcome)))
    }

    fn after_exit(&mut self, vm: &mut VM, outcome: JitDispatchOutcome) -> Next {
        let JitDispatchOutcome::Continue { mut pc, reason, normal_call, normal_return, hot_link } =
            outcome
        else {
            return Next::Return;
        };

        if normal_call {
            self.on_call_with_link(vm, hot_link);
        }
        // Only normal JS returns can borrow a live continuation. No warmup here.
        if normal_return && self.allow_calls {
            if vm.cx().options.jit_stats {
                let caller = vm.stack_frame().closure().function_ptr();
                let base = caller.bytecode().as_ptr() as usize;
                if !vm.jit.code.has_function(base) {
                    vm.jit.backoff_stats.return_jit_uncached_callers += 1;
                } else if !vm.jit.code.has_return(base, pc.addr()) {
                    vm.jit.backoff_stats.return_jit_ineligible_pcs += 1;
                }
            }
            if vm.jit.code.may_resume_at(pc.addr()) {
                self.candidate = Some((JitEntryOrigin::JitReturn, false));
            }
        }
        if reason == JitExitKind::Budget as u32 {
            self.candidate = Some((JitEntryOrigin::Osr, false));
            if vm.cx().options.jit_gc_stress {
                vm.publish_pc(pc);
                Heap::run_gc(vm.cx(), GcType::Normal);
                vm.jit.stats.gc_safepoints += 1;
                pc = vm.published_pc();
            }
        }
        Next::Continue(pc)
    }
}
