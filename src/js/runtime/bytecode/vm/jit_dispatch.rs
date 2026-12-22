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

enum Candidate {
    /// Origin, hot-link flag, and the admission verdict when on_call
    /// already checked it (function entries only): ready, after-cooldown.
    Enter(JitEntryOrigin, bool, Option<(bool, bool)>),
    SuppressedReturnCooldown,
}

/// Keep the candidate off the VM so reentrant dispatch cannot consume it.
pub(super) struct Dispatch {
    candidate: Option<Candidate>,
    allow_calls: bool,
    enabled: bool,
    /// Last callee closures and their stable admission verdicts (-1
    /// suppress, 1 ready, -2 cooling down with the remaining count, 0
    /// none). Two ways: call loops and self-recursion hit one closure,
    /// mutual recursion alternates two. Counting verdicts are not
    /// cached because they must advance per call, while a cooldown
    /// countdown is cached and advanced locally. A stale verdict after
    /// GC or address reuse can only delay or hasten compilation, never
    /// admit wrongly: try_jit revalidates the body.
    last_callee: [(usize, i8, u64, u32); 2],
    /// Last OSR loop head cooling down: (base, offset, epoch, remaining).
    /// The countdown advances locally and syncs back to the admission
    /// mirror every 32 suppressions, so dropping this dispatch mid-
    /// countdown delays recovery by at most 31 attempts.
    last_branch: (usize, u32, u64, u32),
    /// Last closure and its bytecode base/length, so backedges do not
    /// chase closure -> function -> bytecode every iteration. Validated
    /// by admission epoch, which bumps on GC and compilation.
    last_closure: (usize, usize, usize, u64),
}

impl Dispatch {
    pub(super) fn new(vm: &VM) -> Self {
        // Call/return candidates stay gated on helper depth: a
        // nested dispatch (builtin invoking a JS callback from a JIT
        // helper) running on_call/on_return admission per bytecode
        // cost more than it saved on per-element callbacks and
        // getters. The entry candidate below shares that gate:
        // nominating nested callbacks measured slower on
        // forEach/getter micros (Dispatch::new work per element)
        // while the depth-zero cases it keeps -- Promise reactions
        // and other top-level builtin callbacks -- are where
        // function entry pays. Nested callbacks still reach native
        // code through OSR backedges and chain calls.
        let jit_enabled = vm.cx().options.jit && vm.cx().options.jit_read_tier.is_none();
        let allow_calls = jit_enabled
            && vm.jit.effectful_depth == 0
            && vm.jit.named_store_helper_depth == 0
            && vm.jit.method_call_depth == 0;
        // Builtin callback entry: the frame this dispatch was entered
        // for (call_from_rust / construct_from_rust) never passed an
        // on_call hook, so without an initial candidate it could only
        // JIT at a loop backedge. Nominate it as a function entry
        // when the published PC is the function start; generator and
        // async resumes publish a mid-function PC (and are excluded
        // by flag), and the top-level program function simply counts
        // once toward the warmup threshold. A generation-fresh
        // native entry admits immediately, mirroring on_call.
        let candidate = if allow_calls && vm.jit.function_threshold != 0 && !vm.fp().is_null() {
            let function = vm.stack_frame().closure().function_ptr();
            let base = function.bytecode().as_ptr();
            // Short callbacks (per-element Array callbacks, trivial
            // getters) cannot pay for a segment entry per invocation
            // and already reach native code through OSR or inline
            // plans when they contain a loop; only nominate bodies
            // large enough that function entry can win.
            if vm.published_pc() == base
                && function.bytecode().len() >= 40
                && !function.is_generator()
                && !function.is_async()
                && function.runtime_function_id().is_none()
            {
                let (target, generation) = function.native_entry();
                if target != 0 && generation == ((vm.jit.code_epoch + 1) & 0xffff) {
                    if vm.jit.stats_enabled {
                        vm.jit
                            .native_entry_hits_pending
                            .set(vm.jit.native_entry_hits_pending.get() + 1);
                    }
                    Some(Candidate::Enter(
                        JitEntryOrigin::Function,
                        false,
                        Some((true, false)),
                    ))
                } else {
                    if target != 0 {
                        let mut stale = function;
                        stale.clear_native_entry();
                    }
                    // Decide admission here, like on_call: counting,
                    // rejected and cooling-down callbacks never reach
                    // try_jit, so a short callback invoked per element
                    // costs one direct-mapped slot check, not a
                    // segment-entry attempt. The slot count reaching
                    // the threshold is what lets a builtin-only
                    // callback compile at all.
                    use super::jit_state::Admission;
                    match vm.jit.admission_check(
                        base.addr(),
                        u32::MAX,
                        vm.jit.function_threshold,
                        false,
                    ) {
                        Admission::Proceed(ready) => Some(Candidate::Enter(
                            JitEntryOrigin::Function,
                            false,
                            Some((ready, false)),
                        )),
                        Admission::ProceedAfterCooldown => Some(Candidate::Enter(
                            JitEntryOrigin::Function,
                            false,
                            Some((true, true)),
                        )),
                        Admission::Suppress
                        | Admission::SuppressCounting
                        | Admission::SuppressCooldown(_) => None,
                    }
                }
            } else {
                None
            }
        } else {
            None
        };
        Self { candidate, allow_calls, enabled: vm.cx().options.jit, last_callee: [(0, 0, 0, 0); 2], last_branch: (0, 0, 0, 0), last_closure: (0, 0, 0, 0) }
    }

    #[inline(always)]
    fn closure_base(&mut self, vm: &VM) -> (usize, usize) {
        let closure = vm.stack_frame().closure();
        if self.last_closure.0 == closure.as_ptr().addr()
            && self.last_closure.3 == vm.jit.admission_epoch
        {
            return (self.last_closure.1, self.last_closure.2);
        }
        let function = closure.function_ptr();
        let bytes = function.bytecode();
        let base = bytes.as_ptr() as usize;
        self.last_closure = (closure.as_ptr().addr(), base, bytes.len(), vm.jit.admission_epoch);
        (base, bytes.len())
    }

    #[inline(always)]
    pub(super) fn on_branch(&mut self, vm: &VM, from: *const u8, to: *const u8) {
        if !self.enabled || to.addr() >= from.addr() {
            return;
        }
        // Decide OSR admission here like on_call: counting, rejected and
        // cooling-down loop heads never reach try_jit.
        use super::jit_state::Admission;
        let (base, len) = self.closure_base(vm);
        let Some(offset) = to.addr().checked_sub(base) else {
            return;
        };
        if offset >= len {
            return;
        }
        if self.last_branch.0 == base
            && self.last_branch.1 == offset as u32
            && self.last_branch.2 == vm.jit.admission_epoch
        {
            if self.last_branch.3 > 0 {
                self.last_branch.3 -= 1;
                if self.last_branch.3 % 32 == 0 {
                    vm.jit.admission_record(
                        base,
                        offset as u32,
                        super::jit_state::ADMISSION_COOLDOWN,
                        self.last_branch.3,
                    );
                }
                vm.jit
                    .suppressed_pending
                    .set(vm.jit.suppressed_pending.get() + 1);
                return;
            }
            // Local countdown expired; sync the mirror and retry entry.
            self.last_branch = (0, 0, 0, 0);
            vm.jit.admission_record(
                base,
                offset as u32,
                super::jit_state::ADMISSION_READY,
                0,
            );
            self.candidate = Some(Candidate::Enter(
                JitEntryOrigin::Osr,
                false,
                Some((true, true)),
            ));
            return;
        }
        self.candidate = match vm.jit.admission_check(base, offset as u32, 32, false) {
            Admission::Proceed(ready) => {
                Some(Candidate::Enter(JitEntryOrigin::Osr, false, Some((ready, false))))
            }
            Admission::ProceedAfterCooldown => {
                Some(Candidate::Enter(JitEntryOrigin::Osr, false, Some((true, true))))
            }
            Admission::Suppress | Admission::SuppressCounting => None,
            Admission::SuppressCooldown(remaining) => {
                self.last_branch = (base, offset as u32, vm.jit.admission_epoch, remaining);
                vm.jit
                    .suppressed_pending
                    .set(vm.jit.suppressed_pending.get() + 1);
                None
            }
        };
    }

    /// Both ordinary Call paths reach here only after the VM has pushed a JS
    /// frame and initialized the receiver, arguments and local registers.
    #[inline(always)]
    fn cache_callee(&mut self, addr: usize, verdict: i8, epoch: u64, remaining: u32) {
        if self.last_callee[0].0 == addr {
            self.last_callee[0] = (addr, verdict, epoch, remaining);
        } else if self.last_callee[1].0 == addr {
            self.last_callee[1] = (addr, verdict, epoch, remaining);
        } else {
            self.last_callee[1] = self.last_callee[0];
            self.last_callee[0] = (addr, verdict, epoch, remaining);
        }
    }

    #[inline(always)]
    pub(super) fn on_call(&mut self, vm: &VM) {
        self.on_call_with_link(vm, false);
    }

    #[inline(always)]
    fn on_call_with_link(&mut self, vm: &VM, hot_link: bool) {
        if !self.allow_calls || vm.jit.function_threshold == 0 {
            return;
        }
        let closure = vm.stack_frame().closure();
        // Native-entry fast path: a resident compiled body for this
        // closure's function, installed in the current code epoch.
        // One load replaces the last-callee and admission-table checks
        // (and works for any number of alternating callees). try_jit
        // still revalidates through the code cache, so a stale entry
        // can only waste one lookup; a cooldown verdict there clears
        // the entry so suppression returns to the admission mirror.
        // A generation mismatch means the body was evicted or a GC
        // repair ran since install: clear and fall through to
        // ordinary admission.
        if !hot_link {
            let (target, generation) = closure.function_ptr().native_entry();
            if target != 0 {
                if generation == ((vm.jit.code_epoch + 1) & 0xffff) {
                    if vm.jit.stats_enabled {
                        vm.jit
                            .native_entry_hits_pending
                            .set(vm.jit.native_entry_hits_pending.get() + 1);
                    }
                    self.candidate = Some(Candidate::Enter(
                        JitEntryOrigin::Function,
                        hot_link,
                        Some((true, false)),
                    ));
                    return;
                }
                let mut stale = closure.function_ptr();
                stale.clear_native_entry();
            }
        }
        let slot = if self.last_callee[0].0 == closure.as_ptr().addr() {
            0
        } else {
            1
        };
        if self.last_callee[slot].0 == closure.as_ptr().addr()
            && self.last_callee[slot].2 == vm.jit.admission_epoch
            && !hot_link
        {
            match self.last_callee[slot].1 {
                -1 => return,
                -2 => {
                    if self.last_callee[slot].3 > 0 {
                        self.last_callee[slot].3 -= 1;
                        vm.jit
                            .suppressed_pending
                            .set(vm.jit.suppressed_pending.get() + 1);
                        return;
                    }
                    // Local countdown expired; sync the mirror and retry.
                    let base = closure.function_ptr().bytecode().as_ptr() as usize;
                    vm.jit.admission_record(
                        base,
                        u32::MAX,
                        super::jit_state::ADMISSION_READY,
                        0,
                    );
                    self.last_callee[slot].1 = 1;
                    self.candidate = Some(Candidate::Enter(
                        JitEntryOrigin::Function,
                        hot_link,
                        Some((true, true)),
                    ));
                    return;
                }
                1 => {
                    self.candidate = Some(Candidate::Enter(
                        JitEntryOrigin::Function,
                        hot_link,
                        Some((true, false)),
                    ));
                    return;
                }
                _ => {}
            }
        }
        let function = closure.function_ptr();
        if function.is_generator() || function.is_async() {
            return;
        }
        let base = function.bytecode().as_ptr() as usize;
        if vm.jit.function_cached_only && !vm.jit.code.may_enter_function(base) {
            return;
        }
        // Decide admission here, where the callee is already in hand:
        // counting and rejected callees never reach try_jit, so a hot
        // interpreted call costs one direct-mapped slot check.
        use super::jit_state::Admission;
        let auto_short = vm.jit.auto_link && hot_link;
        self.candidate = match vm.jit.admission_check(
            base,
            u32::MAX,
            vm.jit.function_threshold,
            auto_short,
        ) {
            Admission::Proceed(ready) => {
                if ready {
                    self.cache_callee(closure.as_ptr().addr(), 1, vm.jit.admission_epoch, 0);
                }
                Some(Candidate::Enter(
                    JitEntryOrigin::Function,
                    hot_link,
                    Some((ready, false)),
                ))
            }
            Admission::ProceedAfterCooldown => Some(Candidate::Enter(
                JitEntryOrigin::Function,
                hot_link,
                Some((true, true)),
            )),
            Admission::SuppressCounting => None,
            Admission::Suppress => {
                if !vm.jit.auto_link {
                    self.cache_callee(closure.as_ptr().addr(), -1, vm.jit.admission_epoch, 0);
                }
                None
            }
            Admission::SuppressCooldown(remaining) => {
                self.cache_callee(closure.as_ptr().addr(), -2, vm.jit.admission_epoch, remaining);
                vm.jit
                    .suppressed_pending
                    .set(vm.jit.suppressed_pending.get() + 1);
                None
            }
        };
    }

    #[inline(always)]
    pub(super) fn on_return(&mut self, vm: &VM, pc: *const u8) {
        // A return to the Rust runtime (builtin callback, getter)
        // has no JS continuation to resume natively; skip the
        // return-site lookup entirely on that hot path.
        if !self.allow_calls
            || vm.stack_frame().is_rust_caller()
            || !vm.jit.code.may_resume_at(pc.addr())
        {
            return;
        }
        use super::jit_state::Admission;
        let (base, len) = self.closure_base(vm);
        let Some(offset) = pc.addr().checked_sub(base) else {
            return;
        };
        if offset >= len {
            return;
        }
        self.candidate = match vm
            .jit
            .admission_check(base, (offset as u32) | (1 << 31), 0, false)
        {
            Admission::SuppressCooldown(_) => Some(Candidate::SuppressedReturnCooldown),
            Admission::ProceedAfterCooldown => Some(Candidate::Enter(
                JitEntryOrigin::VmReturn,
                false,
                Some((true, true)),
            )),
            _ => Some(Candidate::Enter(
                JitEntryOrigin::VmReturn,
                false,
                Some((true, false)),
            )),
        };
    }

    /// None leaves the next instruction to the interpreter. Consume the candidate
    /// before executing any code that might throw or reenter the VM.
    #[inline(always)]
    pub(super) fn try_enter(&mut self, vm: &mut VM, pc: *const u8) -> Option<EvalResult<Next>> {
        let (origin, hot_link, admission_ready) = match self.candidate.take()? {
            Candidate::Enter(origin, hot_link, ready) => (origin, hot_link, ready),
            Candidate::SuppressedReturnCooldown => {
                if vm.jit.stats_enabled {
                    vm.jit.backoff_stats.return_suppressed += 1;
                }
                return None;
            }
        };
        if !vm.cx().options.jit {
            return None;
        }
        let result = vm.try_jit(pc, origin, hot_link, admission_ready);
        if result.is_none() && origin == JitEntryOrigin::Function {
            // Suppressed (cooldown) or not compiled: do not keep serving
            // the cached ready verdict past the cooldown mirror.
            self.last_callee[0].1 = 0;
            self.last_callee[1].1 = 0;
        }
        Some(result?.map(|outcome| self.after_exit(vm, outcome)))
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
                self.candidate = Some(Candidate::Enter(JitEntryOrigin::JitReturn, false, None));
            }
        }
        if reason == JitExitKind::Budget as u32 {
            self.candidate = Some(Candidate::Enter(JitEntryOrigin::Osr, false, None));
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
