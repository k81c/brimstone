//! Baseline entry policy for one invocation of the interpreter dispatch loop.

use super::{
    VM,
    jit_bridge::{JitDispatchOutcome, JitEntryOrigin},
};
use crate::runtime::{
    EvalResult, HeapPtr,
    bytecode::{
        function::{BytecodeFunction, FunctionFeedback},
        jit::JitExitKind,
    },
    gc::{GcType, Heap},
};

/// Record function entries in the feedback vector and return
/// the updated feedback. Callers sample: hot call paths record
/// one entry in sixteen with `amount` 16, so the per-call cost
/// is a local counter increment, not a heap read-modify-write.
/// Signature fields (argc, argument representation classes,
/// receiver shape) update on sampled entries.
#[inline(always)]
fn record_feedback(vm: &VM, function: HeapPtr<BytecodeFunction>, amount: u32) -> FunctionFeedback {
    let feedback = function.feedback();
    let calls = feedback.calls();
    let sample = amount > 1 || calls < 4 || calls & 15 == 15;
    let (argc, arg_reps, receiver_shape) = if sample {
        let frame = vm.stack_frame();
        let args = frame.args();
        let mut reps = [FunctionFeedback::REP_UNKNOWN; 4];
        for (index, arg) in args.iter().take(4).enumerate() {
            reps[index] = if arg.is_smi() {
                FunctionFeedback::REP_SMI
            } else if arg.is_number() {
                FunctionFeedback::REP_NUMBER
            } else {
                FunctionFeedback::REP_OTHER
            };
        }
        let receiver = frame.receiver();
        let shape = if receiver.is_object() {
            receiver.as_object().shape_ptr().as_ptr().addr()
        } else {
            0
        };
        (args.len(), reps, shape)
    } else {
        (0, [0; 4], 0)
    };
    let updated = feedback.record_call(sample, argc, arg_reps, receiver_shape, amount);
    let mut function = function;
    function.set_feedback(updated);
    updated
}

pub(super) enum Next {
    Continue(*const u8),
    Return,
}

enum Candidate {
    /// Origin, hot-link flag, and the admission verdict when on_call
    /// already checked it (function entries only): ready, after-cooldown.
    Enter(JitEntryOrigin, bool, Option<(bool, bool)>),
    SuppressedReturnCooldown,
    /// `enter_native` was here before.
    Left(EvalResult<JitDispatchOutcome>),
}

/// Keep the candidate off the VM so reentrant dispatch cannot consume it.
pub(super) struct Dispatch {
    candidate: Option<Candidate>,
    allow_calls: bool,
    enabled: bool,
    /// Last callee closures and their stable admission verdicts (-1
    /// suppress, 1 ready, -2 cooling down with the remaining count, 0
    /// none), direct-mapped by closure address so polymorphic call
    /// sites rotating through several callees hit instead of paying
    /// the admission table and threshold policy per call. Counting
    /// verdicts are not cached because they must advance per call,
    /// while a cooldown countdown is cached and advanced locally. A
    /// stale verdict after GC or address reuse can only delay or
    /// hasten compilation, never admit wrongly: try_jit revalidates
    /// the body.
    last_callee: [(usize, i8, u64, u32); 8],
    /// Last OSR loop head cooling down: (base, offset, epoch, remaining).
    /// The countdown advances locally and syncs back to the admission
    /// mirror every 32 suppressions, so dropping this dispatch mid-
    /// countdown delays recovery by at most 31 attempts.
    last_branch: (usize, u32, u64, u32),
    /// Last closure and its bytecode base/length, so backedges do not
    /// chase closure -> function -> bytecode every iteration. Validated
    /// by admission epoch, which bumps on GC and compilation.
    last_closure: (usize, usize, usize, u64),
    /// Jump counter for sampled branch feedback (1 in 64).
    branch_samples: u32,
    /// Call counter for sampled feedback recording (1 in 16).
    call_samples: u32,
}

impl VM {
    /// Run the function of the current frame if it is compiled. Returns whether it
    /// returned to the Rust caller. Otherwise the next dispatch loop goes on from what
    /// is in `left_native`, if anything ran.
    pub(super) fn enter_native(&mut self) -> bool {
        if !super::super::jit::chain_enabled() || self.jit.stats_enabled {
            return false;
        }
        let function = self.stack_frame().closure().function_ptr();
        let (target, generation) = function.native_entry();
        let pc = self.published_pc();
        if target == 0
            || generation != ((self.jit.code_epoch + 1) & 0xffff)
            || pc != function.bytecode().as_ptr()
            || self.jit.function_threshold == 0
            || !self.cx().options.jit
            || self.cx().options.jit_read_tier.is_some()
        {
            return false;
        }
        match self.try_jit(pc, JitEntryOrigin::Function, false, Some((true, false))) {
            Some(Ok(JitDispatchOutcome::Return)) => true,
            left => {
                self.jit.left_native = left;
                false
            }
        }
    }
}

impl Dispatch {
    pub(super) fn new(vm: &mut VM) -> Self {
        if let Some(left) = vm.jit.left_native.take() {
            return Self {
                candidate: Some(Candidate::Left(left)),
                allow_calls: true,
                enabled: true,
                last_callee: [(0, 0, 0, 0); 8],
                last_branch: (0, 0, 0, 0),
                last_closure: (0, 0, 0, 0),
                branch_samples: 0,
                call_samples: 0,
            };
        }
        // Without chained calls, call/return candidates are gated on helper depth: a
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
            && (super::super::jit::chain_enabled()
                || (vm.jit.effectful_depth == 0
                    && vm.jit.named_store_helper_depth == 0
                    && vm.jit.method_call_depth == 0));
        // Builtin callback entry: the frame this dispatch was entered
        // for (call_from_rust / construct_from_rust) never passed an
        // on_call hook, so without an initial candidate it could only
        // JIT at a loop backedge. Nominate it as a function entry
        // when the published PC is the function start; generator and
        // async resumes publish a mid-function PC (and are excluded
        // by flag), and the top-level program function simply counts
        // once toward the warmup threshold. A generation-fresh
        // native entry admits immediately, mirroring on_call.
        let candidate = if jit_enabled && vm.jit.function_threshold != 0 && !vm.fp().is_null() {
            let function = vm.stack_frame().closure().function_ptr();
            let base = function.bytecode().as_ptr();
            if vm.published_pc() == base
                && !function.is_generator()
                && !function.is_async()
                && function.runtime_function_id().is_none()
            {
                // Every builtin-boundary entry feeds the feedback
                // vector, including nested getter/callback entries
                // that are never nominated: their warmup count is
                // what later earns a profitability trial.
                let feedback = if function.feedback().calls() < 4096 {
                    record_feedback(vm, function, 1)
                } else {
                    let samples = vm.jit.callback_samples.get().wrapping_add(1);
                    vm.jit.callback_samples.set(samples);
                    if samples & 15 == 0 {
                        record_feedback(vm, function, 16)
                    } else {
                        function.feedback()
                    }
                };
                // Short callbacks (per-element Array callbacks,
                // trivial getters) cannot pay for a segment entry
                // per invocation and already reach native code
                // through OSR or inline plans when they contain a
                // loop; only nominate bodies large enough that
                // function entry can win, or short bodies whose
                // feedback proves them hot enough that the
                // measured-profitability trial is worth running
                // (it demotes them with exponential backoff when
                // the segment entry does not pay). Nested entries
                // additionally require that hot proof, since
                // nominating per-element callbacks measured slower.
                if vm.jit.is_warming_up(feedback) && !vm.jit.stats_enabled {
                    return Self {
                        candidate: None,
                        allow_calls,
                        enabled: true,
                        last_callee: [(0, 0, 0, 0); 8],
                        last_branch: (0, 0, 0, 0),
                        last_closure: (0, 0, 0, 0),
                        branch_samples: 0,
                        call_samples: 0,
                    };
                }
                let hot_short = feedback.calls() >= 4096;
                // A chained call can enter whatever has been compiled.
                let long = function.bytecode().len() >= 40 || super::super::jit::chain_enabled();
                if (allow_calls && (long || hot_short)) || (!allow_calls && hot_short) {
                    let (target, generation) = function.native_entry();
                    if target != 0 && generation == ((vm.jit.code_epoch + 1) & 0xffff) {
                        if vm.jit.stats_enabled {
                            vm.jit
                                .native_entry_hits_pending
                                .set(vm.jit.native_entry_hits_pending.get() + 1);
                        }
                        Some(Candidate::Enter(JitEntryOrigin::Function, false, Some((true, false))))
                    } else {
                        if target != 0 {
                            let mut stale = function;
                            stale.clear_native_entry();
                        }
                        // Decide admission here, like on_call: counting,
                        // rejected and cooling-down callbacks never reach
                        // try_jit, so a short callback invoked per element
                        // costs one direct-mapped slot check, not a
                        // segment-entry attempt. The feedback-seeded slot
                        // count reaching the threshold is what lets a
                        // builtin-only callback compile at all.
                        use super::jit_state::Admission;
                        let suppressed_slot =
                            &vm.jit.suppressed_callbacks[(function.as_ptr().addr() >> 4) & 7];
                        let suppressed = suppressed_slot.get();
                        if suppressed.0 == function.as_ptr().addr()
                            && suppressed.2 == vm.jit.admission_epoch
                            && suppressed.1 > 0
                        {
                            suppressed_slot.set((suppressed.0, suppressed.1 - 1, suppressed.2));
                            vm.jit
                                .suppressed_pending
                                .set(vm.jit.suppressed_pending.get() + 1);
                            return Self {
                                candidate: None,
                                allow_calls,
                                enabled: vm.cx().options.jit,
                                last_callee: [(0, 0, 0, 0); 8],
                                last_branch: (0, 0, 0, 0),
                                last_closure: (0, 0, 0, 0),
                                branch_samples: 0,
                                call_samples: 0,
                            };
                        }
                        if suppressed.0 == function.as_ptr().addr()
                            && suppressed.0 != 0
                            && suppressed.2 == vm.jit.admission_epoch
                            && suppressed.1 == 0
                        {
                            // Local countdown expired; sync the
                            // mirror so admission probes the trial.
                            vm.jit.admission_record(
                                base.addr(),
                                u32::MAX,
                                super::jit_state::ADMISSION_COOLDOWN,
                                0,
                            );
                            suppressed_slot.set((0, 0, 0));
                        }
                        let threshold = vm.jit.function_admission_threshold(
                            feedback,
                            function.bytecode().len(),
                            vm.jit.body_resident(feedback, base.addr()),
                        );
                        match vm.jit.admission_check_seeded(
                            base.addr(),
                            u32::MAX,
                            threshold,
                            false,
                            feedback.calls(),
                        ) {
                            Admission::Proceed(ready) if allow_calls || ready => {
                                Some(Candidate::Enter(
                                    JitEntryOrigin::Function,
                                    false,
                                    Some((ready, false)),
                                ))
                            }
                            Admission::ProceedAfterCooldown => Some(Candidate::Enter(
                                JitEntryOrigin::Function,
                                false,
                                Some((true, true)),
                            )),
                            Admission::SuppressCooldown(remaining) => {
                                suppressed_slot.set((
                                    function.as_ptr().addr(),
                                    remaining,
                                    vm.jit.admission_epoch,
                                ));
                                None
                            }
                            _ => None,
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        Self {
            candidate,
            allow_calls,
            enabled: vm.cx().options.jit,
            last_callee: [(0, 0, 0, 0); 8],
            last_branch: (0, 0, 0, 0),
            last_closure: (0, 0, 0, 0),
            branch_samples: 0,
            call_samples: 0,
        }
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
    pub(super) fn on_branch(
        &mut self,
        vm: &VM,
        from: *const u8,
        to: *const u8,
        taken: Option<bool>,
    ) {
        if !self.enabled {
            return;
        }
        // Sampled branch feedback (1 in 64 jumps): the taken /
        // not-taken mix prices unpredictable branches into the
        // admission threshold. Forward jumps only feed feedback;
        // OSR admission below is for backedges.
        if let Some(taken) = taken.filter(|_| to.addr() > from.addr()) {
            self.branch_samples = self.branch_samples.wrapping_add(1);
            if self.branch_samples & 63 == 0 {
                let mut function = vm.stack_frame().closure().function_ptr();
                let feedback = function.feedback().record_branch(taken);
                function.set_feedback(feedback);
            }
        }
        if to.addr() >= from.addr() {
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
                if self.last_branch.3.is_multiple_of(32) {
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
            vm.jit
                .admission_record(base, offset as u32, super::jit_state::ADMISSION_READY, 0);
            self.candidate = Some(Candidate::Enter(JitEntryOrigin::Osr, false, Some((true, true))));
            return;
        }
        let threshold = vm.jit.osr_admission_threshold(from.addr() - to.addr());
        self.candidate = match vm
            .jit
            .admission_check(base, offset as u32, threshold, false)
        {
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
        self.last_callee[(addr >> 4) & 7] = (addr, verdict, epoch, remaining);
    }

    /// `on_call` for a function that was generated in its call. Not part of the interpreter
    /// loop, which is slower with more code in it.
    #[cold]
    #[inline(never)]
    pub(super) fn on_generated_call(&mut self, vm: &VM) {
        self.on_call(vm);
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
        if !hot_link && !vm.jit.stats_enabled {
            // Most functions never get past this.
            let mut function = closure.function_ptr();
            let feedback = function.feedback();
            if vm.jit.is_warming_up(feedback) {
                if feedback.calls() & 15 == 0 {
                    record_feedback(vm, function, 1);
                } else {
                    function.set_feedback(feedback.count_call());
                }
                return;
            }
        }
        self.call_samples = self.call_samples.wrapping_add(1);
        if self.call_samples & 15 == 0 {
            record_feedback(vm, closure.function_ptr(), 16);
        }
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
        let slot = (closure.as_ptr().addr() >> 4) & 7;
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
                    vm.jit
                        .admission_record(base, u32::MAX, super::jit_state::ADMISSION_READY, 0);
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
        let feedback = function.feedback();
        let threshold = vm.jit.function_admission_threshold(
            feedback,
            function.bytecode().len(),
            vm.jit.body_resident(feedback, base),
        );
        self.candidate = match vm.jit.admission_check_seeded(
            base,
            u32::MAX,
            threshold,
            auto_short,
            feedback.calls(),
        ) {
            Admission::Proceed(ready) => {
                if ready {
                    self.cache_callee(closure.as_ptr().addr(), 1, vm.jit.admission_epoch, 0);
                }
                Some(Candidate::Enter(JitEntryOrigin::Function, hot_link, Some((ready, false))))
            }
            Admission::ProceedAfterCooldown => {
                Some(Candidate::Enter(JitEntryOrigin::Function, hot_link, Some((true, true))))
            }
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
            Admission::ProceedAfterCooldown => {
                Some(Candidate::Enter(JitEntryOrigin::VmReturn, false, Some((true, true))))
            }
            _ => Some(Candidate::Enter(JitEntryOrigin::VmReturn, false, Some((true, false)))),
        };
    }

    /// None leaves the next instruction to the interpreter. Consume the candidate
    /// before executing any code that might throw or reenter the VM.
    #[inline(always)]
    pub(super) fn try_enter(&mut self, vm: &mut VM, pc: *const u8) -> Option<EvalResult<Next>> {
        let (origin, hot_link, admission_ready) = match self.candidate.take()? {
            Candidate::Enter(origin, hot_link, ready) => (origin, hot_link, ready),
            Candidate::Left(left) => return Some(left.map(|outcome| self.after_exit(vm, outcome))),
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
            for verdict in &mut self.last_callee {
                verdict.1 = 0;
            }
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
