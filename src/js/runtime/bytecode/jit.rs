//! Experimental JIT. All values remain in the interpreter's frame. Bodies with
//! any helper call, including numeric slow paths, have registered x64 unwind data.
//! Planless generated code contains no movable GC pointers besides recorded
//! patch-site guard immediates; plan-bearing bodies are evicted on GC.

#[derive(Default, Clone, Copy, Debug)]
pub struct JitStats {
    pub native_entries: u64,
    pub native_instructions: u64,
    pub osr_entries: u64,
    pub function_entries: u64,
    pub function_compilations: u64,
    pub rejected_functions: u64,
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
    /// Moving-GC weak-table repairs performed, and how the resident
    /// bodies fared: planless bodies survive with repaired keys and
    /// guard immediates; plan-bearing bodies (embedded heap
    /// addresses) and dead functions are evicted.
    pub gc_repairs: u64,
    pub gc_bodies_survived: u64,
    pub gc_bodies_evicted: u64,
    pub gc_plans_repaired: u64,
    /// Inline bump allocation: slow-path site fills and allocation
    /// region reserves (generated-code fast-path hits are not counted,
    /// they would tax the path being measured).
    pub alloc_slow_fills: u64,
    pub alloc_region_reserves: u64,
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
    /// Function native-entry cache installs and on_call fast-path hits.
    pub native_entry_installs: u64,
    pub native_entry_hits: u64,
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
    /// Measured-profitability trials (item 16): A/B windows run,
    /// sites demoted to exponential re-trial backoff, and
    /// short-exit suppressions lifted by a measured win. Summed
    /// over resident bodies at stats read time.
    pub trial_windows: u64,
    pub trial_demotions: u64,
    pub trial_lifts: u64,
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
    /// Generated-code chain calls (inline frame push + native jump
    /// to the callee body), fills of the call table, and entries
    /// cleared after a guard/unsupported exit from a chained callee.
    pub chain_calls: u64,
    pub chain_fills: u64,
    pub chain_clears: u64,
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

/// Chain-call master switch (env kill switch for A/B; disabled in
/// gc_stress_test builds so every call still collects there).
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) fn chain_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        !cfg!(feature = "gc_stress_test")
            && std::env::var("BRIMSTONE_JIT_CHAIN")
                .map(|value| value != "0")
                .unwrap_or(true)
    })
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn trial_tick() -> u64 {
    // Ratio-only timing for profitability windows; the raw TSC
    // is a few cycles and needs no frequency calibration. Called
    // only at window boundaries, never per segment.
    unsafe { core::arch::x86_64::_rdtsc() }
}

/// Measured-profitability admission per entry site (survey item
/// 16), layered on the short-exit cooldown. A site periodically
/// runs a sampled trial: `TRIAL_WINDOW` admitted segments are
/// timed around the native run only, charged a fixed
/// segment-entry overhead each, and compared per completed
/// bytecode against a calibrated interpreter ticks-per-
/// instruction model (sampled at dispatch safepoints). Segment
/// timing excludes caller/callee work between entries, which
/// entry-to-entry A/B windows misattribute when sites couple
/// (a megamorphic caller and its leaves). A clear win keeps (or,
/// for a short-exit site, lifts) native admission for a stretch
/// that grows eightfold per profitable trial; a clear loss
/// demotes the site to a cooldown that quadruples per demotion,
/// with a fresh trial as the re-entry probe; the zone between
/// keeps admission and re-trials soon. Short-exit streaks enter
/// the same machinery: after the first 512-entry cooldown the
/// probe is a trial, and only a measured win lifts
/// short-function suppression. The legacy adaptive-backoff
/// option disables trials and keeps its doubling-delay
/// behavior exactly.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum TrialPhase {
    #[default]
    Normal,
    NativeWindow,
    Demoted,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Default)]
struct Backoff {
    last: Option<(usize, u32)>,
    streak: u8,
    cooldown: u32,
    /// Refusal window for chain/link fill only, imposed by
    /// short/guard-exit streaks. Trial demotion does not set it:
    /// demotion prices segment entry, which linked entries do
    /// not pay, so a demoted tiny callee (the construct shape)
    /// must stay chainable or the chain entry can never fill
    /// during the long demotion cooldown. Consumed one per
    /// fill attempt (see cooling()).
    link_cooldown: u32,
    delay: u32,
    probe: bool,
    generation: u64,
    phase: TrialPhase,
    trial_disabled: bool,
    entries_since_trial: u32,
    trial_interval: u32,
    window_left: u16,
    trial_completed: u64,
    trial_native_ticks: u64,
    trial_short: bool,
    trial_repeated: bool,
    demote_delay: u32,
    profitable_stretch: u32,
    trial_windows: u64,
    trial_demotions: u64,
    trial_lifts: u64,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
impl Backoff {
    const TRIAL_WINDOW: u32 = 64;
    /// Fixed per-segment entry/exit charge in TSC ticks, pricing
    /// the bridge round-trip and dispatch re-entry that segment
    /// timing alone does not see.
    const TRIAL_SEGMENT_OVERHEAD: u64 = 1200;
    const TRIAL_INITIAL_INTERVAL: u32 = 128;
    const TRIAL_MAX_INTERVAL: u32 = 1 << 20;
    const DEMOTE_FIRST: u32 = 4096;
    const DEMOTE_MAX: u32 = 262_144;

    fn interval(&self) -> u32 {
        if self.trial_interval == 0 {
            Self::TRIAL_INITIAL_INTERVAL
        } else {
            self.trial_interval
        }
    }

    /// Begin a sampled profitability trial over the next
    /// `TRIAL_WINDOW` admitted segments.
    fn start_trial(&mut self, short: bool, retry: bool) {
        self.phase = TrialPhase::NativeWindow;
        self.window_left = (Self::TRIAL_WINDOW - 1) as u16;
        self.trial_native_ticks = 0;
        self.trial_completed = 0;
        self.trial_short = short;
        self.trial_windows += 1;
        if retry {
            self.probe = true;
        }
    }

    /// Accumulate one timed segment sample from the bridge.
    fn record_trial_sample(&mut self, ticks: u64, completed: u32) {
        if self.phase == TrialPhase::NativeWindow {
            self.trial_native_ticks += ticks + Self::TRIAL_SEGMENT_OVERHEAD;
            self.trial_completed += u64::from(completed);
        }
    }

    fn trial_active(&self) -> bool {
        self.phase == TrialPhase::NativeWindow
    }

    fn lift(&mut self) {
        self.phase = TrialPhase::Normal;
        self.entries_since_trial = 0;
        self.trial_interval = self
            .interval()
            .saturating_mul(8)
            .min(Self::TRIAL_MAX_INTERVAL);
        self.demote_delay = 0;
        self.streak = 0;
        self.delay = 0;
        self.trial_repeated = false;
        if self.trial_short {
            // Proven-profitable short segments stay admitted for
            // half the stretch before the next trial; the streak
            // rule is suspended meanwhile.
            self.profitable_stretch = self.trial_interval / 2;
            self.trial_lifts += 1;
        }
    }

    fn demote(&mut self) {
        self.phase = TrialPhase::Demoted;
        self.demote_delay = if self.demote_delay == 0 {
            Self::DEMOTE_FIRST
        } else {
            self.demote_delay
                .saturating_mul(4)
                .min(Self::DEMOTE_MAX)
        };
        self.cooldown = self.demote_delay;
        self.probe = true;
        self.entries_since_trial = 0;
        self.trial_repeated = false;
        self.trial_demotions += 1;
    }

    fn enter(&mut self, interp_ticks_per_instr: u32) -> (bool, bool) {
        if self.cooldown != 0 {
            self.cooldown -= 1;
            return (false, false);
        }
        match self.phase {
            TrialPhase::Demoted => {
                self.start_trial(true, true);
                (true, std::mem::take(&mut self.probe))
            }
            TrialPhase::NativeWindow => {
                if self.window_left > 0 {
                    self.window_left -= 1;
                    return (true, std::mem::take(&mut self.probe));
                }
                // Trial window complete: price the sampled
                // segments against the interpreter model.
                let native_per_bytecode =
                    self.trial_native_ticks / self.trial_completed.max(1);
                let model = u64::from(interp_ticks_per_instr.max(1));
                let work_per_entry =
                    self.trial_completed / u64::from(Self::TRIAL_WINDOW);
                if std::env::var_os("BRIMSTONE_JIT_TRIAL_DEBUG").is_some() {
                    eprintln!(
                        "trial native/bc={} model={} work={} short={}",
                        native_per_bytecode, model, work_per_entry, self.trial_short
                    );
                }
                // Debug-build native code timing is not
                // representative of release segment cost, so
                // trials never demote (or lift) there; the
                // window still runs and re-trials.
                super::p1::record_trial_verdict(
                    if work_per_entry < 2
                        || native_per_bytecode > model.saturating_mul(5) / 4
                        || (self.trial_short
                            && native_per_bytecode.saturating_mul(10)
                                >= model.saturating_mul(9))
                    {
                        "demoted"
                    } else if native_per_bytecode.saturating_mul(10)
                        < model.saturating_mul(9)
                    {
                        "promoted"
                    } else {
                        "neutral"
                    },
                    native_per_bytecode,
                    model,
                    work_per_entry,
                    self.trial_short,
                );
                if cfg!(all(debug_assertions, not(test))) {
                    self.phase = TrialPhase::Normal;
                    self.entries_since_trial = 0;
                    self.trial_repeated = false;
                    (true, std::mem::take(&mut self.probe))
                } else if work_per_entry < 2
                    || native_per_bytecode > model.saturating_mul(5) / 4
                    || (self.trial_short
                        && native_per_bytecode.saturating_mul(10)
                            >= model.saturating_mul(9))
                {
                    // Clear loss, a segment that does almost no
                    // work, or a short segment without a clear
                    // win: demote to exponential re-trial.
                    self.demote();
                    (false, false)
                } else if native_per_bytecode.saturating_mul(10)
                    < model.saturating_mul(9)
                {
                    // Clear win: keep, or lift short suppression.
                    self.lift();
                    (true, std::mem::take(&mut self.probe))
                } else {
                    // Between: keep admission, re-trial at the
                    // current interval instead of growing it.
                    self.phase = TrialPhase::Normal;
                    self.entries_since_trial = 0;
                    self.trial_repeated = false;
                    (true, std::mem::take(&mut self.probe))
                }
            }
            TrialPhase::Normal => {
                if self.profitable_stretch > 0 {
                    self.profitable_stretch -= 1;
                }
                self.entries_since_trial = self.entries_since_trial.saturating_add(1);
                if !self.trial_disabled && self.entries_since_trial >= self.interval() {
                    self.start_trial(false, false);
                }
                (true, std::mem::take(&mut self.probe))
            }
        }
    }

    /// Linked (chain/direct) entries pay no segment-entry cost,
    /// so they neither count toward a trial window nor can be
    /// demoted by one; they only reset the trial cadence. Only
    /// the guard-exit link cooldown refuses links: trial
    /// demotion prices segment entry, which linked entries do
    /// not pay, so a demoted site may link while its re-trial
    /// probe remains pending for ordinary dispatch. Each
    /// refused attempt consumes one link-cooldown count.
    fn enter_link(&mut self) -> bool {
        if self.link_cooldown != 0 {
            self.link_cooldown -= 1;
            return false;
        }
        self.entries_since_trial = 0;
        true
    }

    /// Whether chain/link fill must refuse this site right now,
    /// consuming one link-cooldown count per refused attempt
    /// (matching enter_link).
    fn cooling(&mut self) -> bool {
        if self.link_cooldown != 0 {
            self.link_cooldown -= 1;
            return true;
        }
        false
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
            self.trial_disabled = true;
            if generation != self.generation {
                return;
            }
            self.generation = self.generation.wrapping_add(1);
        }
        // Short-exit streaks keep counting while demoted so a
        // linked activation that guard-exits imposes the link
        // cooldown; the streak branches below only ever raise
        // the main cooldown (max), never shorten a demotion.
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
                self.cooldown = self.cooldown.max(self.delay);
                self.link_cooldown = self.delay;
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
                self.streak = 0;
                if adaptive {
                    self.delay = 512;
                    self.cooldown = self.cooldown.max(self.delay);
                    self.link_cooldown = self.delay;
                    self.probe = true;
                } else if self.phase == TrialPhase::Normal && self.profitable_stretch == 0 {
                    // First suppression is plain cooldown; the
                    // probe after it runs the measured trial.
                    self.delay = 512;
                    self.cooldown = self.cooldown.max(self.delay);
                    self.link_cooldown = self.delay;
                    self.probe = true;
                    self.phase = TrialPhase::Demoted;
                    self.trial_short = true;
                } else if self.phase == TrialPhase::Demoted {
                    // A demoted site linked again (linked entries
                    // pay no segment cost) but keeps
                    // guard-exiting: impose the link cooldown so
                    // chain/link fill refuses it again instead of
                    // cycling fill -> chain -> guard exit. The
                    // main demotion cooldown is never shortened.
                    self.delay = 512;
                    self.cooldown = self.cooldown.max(self.delay);
                    self.link_cooldown = self.delay;
                    self.probe = true;
                }
                // Inside a native trial window or a proven
                // profitable stretch, short exits are recorded
                // but do not interrupt admission; the trial
                // decision prices them.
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
    use std::collections::HashMap;

    use dynasmrt::{
        DynasmApi, DynasmLabelApi, ExecutableBuffer, VecAssembler, dynasm, mmap::MutableBuffer,
    };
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

    use super::super::vm::jit_bridge::object_op::{PRIVATE_WAYS, PrivateOp};
    mod regexp;
    pub use regexp::{
        BAIL, MATCH, RegExpCode, RegExpContext, RegExpEntry, compile_regexp,
    };
    use super::super::{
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

    #[cfg(target_os = "windows")]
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

    #[cfg(target_os = "windows")]
    #[repr(C)]
    struct RuntimeFunction {
        begin_address: u32,
        end_address: u32,
        unwind_data: u32,
    }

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

        /// Whether chain/link fill must refuse this site,
        /// consuming one link-cooldown count per refused
        /// attempt. Trial demotion alone does not refuse:
        /// linked entries pay no segment-entry cost.
        pub fn cooling(&self) -> bool {
            self.backoff.borrow_mut().cooling()
        }

        /// Profitability trial counters for --jit-stats:
        /// (windows, demotions, short-suppression lifts).
        pub fn trial_active(&self) -> bool {
            self.backoff.borrow().trial_active()
        }

        pub fn record_trial_sample(&self, ticks: u64, completed: u32) {
            self.backoff.borrow_mut().record_trial_sample(ticks, completed);
        }

        pub fn trial_stats(&self) -> (u64, u64, u64) {
            let backoff = self.backoff.borrow();
            (
                backoff.trial_windows,
                backoff.trial_demotions,
                backoff.trial_lifts,
            )
        }

        /// Err carries the cooldown attempts remaining after this one, so
        /// dispatch can mirror the countdown and skip this lookup entirely
        /// until it expires.
        pub fn enter(&self, interp_ticks_per_instr: u32) -> Result<(bool, u64), u32> {
            self.enter_impl(false, interp_ticks_per_instr)
        }

        /// Enter after a mirrored cooldown expired in dispatch; the mirror
        /// counted the suppressed attempts, so clear the site countdown.
        /// Err when the profitability trial demotes the site at this
        /// point: the caller mirrors the new, longer cooldown.
        pub fn enter_after_cooldown(&self, interp_ticks_per_instr: u32) -> Result<(bool, u64), u32> {
            let mut backoff = self.backoff.borrow_mut();
            backoff.cooldown = 0;
            let (enter, retry) = backoff.enter(interp_ticks_per_instr);
            if !enter {
                return Err(backoff.cooldown);
            }
            self.active.set(true);
            Ok((retry, backoff.generation))
        }

        // A failed direct link must leave cooldown for ordinary dispatch.
        pub fn enter_link(&self) -> Option<(bool, u64)> {
            self.enter_impl(true, 0).ok()
        }

        fn enter_impl(&self, link: bool, interp_ticks_per_instr: u32) -> Result<(bool, u64), u32> {
            if link && !self.active() {
                return Err(0);
            }
            let mut backoff = self.backoff.borrow_mut();
            if link {
                if !backoff.enter_link() {
                    return Err(backoff.cooldown);
                }
                self.active.set(true);
                return Ok((false, backoff.generation));
            }
            let (enter, retry) = backoff.enter(interp_ticks_per_instr);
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


    /// Executable code storage. Code lives in a dual-mapped arena:
    /// the same pages are mapped twice, once RW (only ever written
    /// through by this module) and once RX (the address generated
    /// code executes from). Publishing a function is then a bump
    /// allocation plus memcpy, with no mapping syscalls per compile
    /// (measured ~24us of the ~38us small-function compile cost).
    /// The RW alias address is never exposed to generated code or JS.
    /// Freed blocks return to the chunk free list on drop; chunks are
    /// reference-counted by the code blocks inside them. Only chunk
    /// creation is platform-specific: memfd + two mmap views on
    /// Linux, a section object + two MapViewOfFile views on Windows.
    /// Arena failure falls back to a per-function executable buffer.
    enum CodeBuffer {
        Owned(ExecutableBuffer),
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        Arena {
            chunk: std::rc::Rc<ArenaChunk>,
            offset: usize,
            len: usize,
        },
    }

    impl CodeBuffer {
        fn len(&self) -> usize {
            match self {
                CodeBuffer::Owned(buffer) => buffer.len(),
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                CodeBuffer::Arena { len, .. } => *len,
            }
        }

        fn as_ptr(&self) -> *const u8 {
            match self {
                CodeBuffer::Owned(buffer) => buffer.as_ptr(),
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                CodeBuffer::Arena { chunk, offset, .. } => {
                    unsafe { chunk.rx.add(*offset) }
                }
            }
        }

        fn ptr(&self, offset: dynasmrt::AssemblyOffset) -> *const u8 {
            unsafe { self.as_ptr().add(offset.0) }
        }
    }

    impl Drop for CodeBuffer {
        fn drop(&mut self) {
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            if let CodeBuffer::Arena { chunk, offset, len } = self {
                // Coalesce with adjacent free blocks so repeated
                // eviction/recompilation does not fragment the
                // chunk into unusable slivers.
                let mut free = chunk.free.borrow_mut();
                let mut start = *offset;
                let mut end = *offset + len.next_multiple_of(16);
                free.retain(|&(free_offset, free_len)| {
                    if free_offset + free_len == start {
                        start = free_offset;
                        false
                    } else if end == free_offset {
                        end = free_offset + free_len;
                        false
                    } else {
                        true
                    }
                });
                free.push((start, end - start));
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    struct ArenaChunk {
        rw: *mut u8,
        rx: *mut u8,
        capacity: usize,
        #[cfg(target_os = "linux")]
        fd: i32,
        #[cfg(target_os = "windows")]
        section: isize,
        bump: std::cell::Cell<usize>,
        free: std::cell::RefCell<Vec<(usize, usize)>>,
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    impl Drop for ArenaChunk {
        fn drop(&mut self) {
            #[cfg(target_os = "linux")]
            unsafe {
                libc_munmap(self.rw.cast(), self.capacity);
                libc_munmap(self.rx.cast(), self.capacity);
                libc_close(self.fd);
            }
            #[cfg(target_os = "windows")]
            unsafe {
                win32_unmap_view_of_file(self.rw.cast());
                win32_unmap_view_of_file(self.rx.cast());
                win32_close_handle(self.section);
            }
        }
    }

    #[cfg(target_os = "linux")]
    unsafe extern "C" {
        #[link_name = "mmap"]
        fn libc_mmap(
            addr: *mut core::ffi::c_void,
            len: usize,
            prot: i32,
            flags: i32,
            fd: i32,
            offset: i64,
        ) -> *mut core::ffi::c_void;
        #[link_name = "munmap"]
        fn libc_munmap(addr: *mut core::ffi::c_void, len: usize) -> i32;
        #[link_name = "memfd_create"]
        fn libc_memfd_create(name: *const u8, flags: u32) -> i32;
        #[link_name = "ftruncate"]
        fn libc_ftruncate(fd: i32, len: i64) -> i32;
        #[link_name = "close"]
        fn libc_close(fd: i32) -> i32;
    }


    #[cfg(target_os = "windows")]
    unsafe extern "system" {
        #[link_name = "CreateFileMappingW"]
        fn win32_create_file_mapping_w(
            file: isize,
            attributes: *mut core::ffi::c_void,
            protect: u32,
            maximum_size_high: u32,
            maximum_size_low: u32,
            name: *const u16,
        ) -> isize;
        #[link_name = "MapViewOfFile"]
        fn win32_map_view_of_file(
            section: isize,
            desired_access: u32,
            offset_high: u32,
            offset_low: u32,
            bytes: usize,
        ) -> *mut core::ffi::c_void;
        #[link_name = "UnmapViewOfFile"]
        fn win32_unmap_view_of_file(base: *mut core::ffi::c_void) -> i32;
        #[link_name = "CloseHandle"]
        fn win32_close_handle(handle: isize) -> i32;
    }

    #[cfg(any(target_os = "linux", target_os = "windows"))]
    impl ArenaChunk {
        #[cfg(target_os = "linux")]
        fn new(min_capacity: usize) -> Option<std::rc::Rc<Self>> {
            const PROT_READ: i32 = 1;
            const PROT_WRITE: i32 = 2;
            const PROT_EXEC: i32 = 4;
            const MAP_SHARED: i32 = 1;
            let capacity = min_capacity
                .max(1 << 20)
                .next_multiple_of(4096);
            unsafe {
                let fd = libc_memfd_create(b"brimstone-jit\0".as_ptr(), 0);
                if fd < 0 || libc_ftruncate(fd, capacity as i64) != 0 {
                    if fd >= 0 {
                        libc_close(fd);
                    }
                    return None;
                }
                let rw = libc_mmap(
                    core::ptr::null_mut(),
                    capacity,
                    PROT_READ | PROT_WRITE,
                    MAP_SHARED,
                    fd,
                    0,
                );
                let rx = libc_mmap(
                    core::ptr::null_mut(),
                    capacity,
                    PROT_READ | PROT_EXEC,
                    MAP_SHARED,
                    fd,
                    0,
                );
                if rw as isize == -1 || rx as isize == -1 {
                    if rw as isize != -1 {
                        libc_munmap(rw, capacity);
                    }
                    if rx as isize != -1 {
                        libc_munmap(rx, capacity);
                    }
                    libc_close(fd);
                    return None;
                }
                Some(std::rc::Rc::new(Self {
                    rw: rw.cast(),
                    rx: rx.cast(),
                    capacity,
                    fd,
                    bump: std::cell::Cell::new(0),
                    free: std::cell::RefCell::new(Vec::new()),
                }))
            }
        }


        #[cfg(target_os = "windows")]
        fn new(min_capacity: usize) -> Option<std::rc::Rc<Self>> {
            // Section object with two views of the same pages: RW for
            // publishing, RX for execution, mirroring the Linux memfd
            // dual mapping. The section itself is created
            // PAGE_EXECUTE_READWRITE so both view types are permitted;
            // each view is restricted individually. Hardened
            // processes (ACG/CFG) may refuse executable views, in
            // which case publication falls back to a per-function
            // buffer.
            const PAGE_EXECUTE_READWRITE: u32 = 0x40;
            const FILE_MAP_READ: u32 = 0x0004;
            const FILE_MAP_WRITE: u32 = 0x0002;
            const FILE_MAP_EXECUTE: u32 = 0x0020;
            let capacity = min_capacity.max(1 << 20).next_multiple_of(4096);
            unsafe {
                let section = win32_create_file_mapping_w(
                    -1,
                    core::ptr::null_mut(),
                    PAGE_EXECUTE_READWRITE,
                    (capacity >> 32) as u32,
                    capacity as u32,
                    core::ptr::null(),
                );
                if section == 0 {
                    return None;
                }
                let rw = win32_map_view_of_file(
                    section,
                    FILE_MAP_READ | FILE_MAP_WRITE,
                    0,
                    0,
                    capacity,
                );
                let rx = win32_map_view_of_file(
                    section,
                    FILE_MAP_READ | FILE_MAP_EXECUTE,
                    0,
                    0,
                    capacity,
                );
                if rw.is_null() || rx.is_null() {
                    if !rw.is_null() {
                        win32_unmap_view_of_file(rw);
                    }
                    if !rx.is_null() {
                        win32_unmap_view_of_file(rx);
                    }
                    win32_close_handle(section);
                    return None;
                }
                Some(std::rc::Rc::new(Self {
                    rw: rw.cast(),
                    rx: rx.cast(),
                    capacity,
                    section,
                    bump: std::cell::Cell::new(0),
                    free: std::cell::RefCell::new(Vec::new()),
                }))
            }
        }

        fn allocate(self: &std::rc::Rc<Self>, len: usize) -> Option<CodeBuffer> {
            let aligned = len.next_multiple_of(16);
            {
                let mut free = self.free.borrow_mut();
                if let Some(index) = free
                    .iter()
                    .enumerate()
                    .filter(|(_, (_, size))| *size >= aligned)
                    .min_by_key(|(_, (_, size))| *size)
                    .map(|(index, _)| index)
                {
                    let (offset, size) = free.swap_remove(index);
                    if size > aligned {
                        free.push((offset + aligned, size - aligned));
                    }
                    return Some(CodeBuffer::Arena {
                        chunk: self.clone(),
                        offset,
                        len,
                    });
                }
            }
            let offset = self.bump.get();
            if offset + aligned > self.capacity {
                return None;
            }
            self.bump.set(offset + aligned);
            Some(CodeBuffer::Arena {
                chunk: self.clone(),
                offset,
                len,
            })
        }
    }

    /// Publish generated code, preferring the dual-mapped arena and
    /// falling back to a per-function executable buffer.
    fn publish_code(code: &[u8]) -> Option<CodeBuffer> {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        {
            thread_local! {
                static CHUNKS: std::cell::RefCell<Vec<std::rc::Rc<ArenaChunk>>> =
                    const { std::cell::RefCell::new(Vec::new()) };
            }
            let buffer = CHUNKS.with(|chunks| {
                let mut chunks = chunks.borrow_mut();
                for chunk in chunks.iter() {
                    if let Some(buffer) = chunk.allocate(code.len()) {
                        return Some(buffer);
                    }
                }
                let chunk = ArenaChunk::new(code.len())?;
                let buffer = chunk.allocate(code.len())?;
                chunks.push(chunk);
                Some(buffer)
            });
            if let Some(buffer) = buffer {
                if let CodeBuffer::Arena { chunk, offset, .. } = &buffer {
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            code.as_ptr(),
                            chunk.rw.add(*offset),
                            code.len(),
                        );
                    }
                }
                return Some(buffer);
            }
        }
        let mut writable = MutableBuffer::new(code.len()).ok()?;
        writable.set_len(code.len());
        writable.copy_from_slice(code);
        Some(CodeBuffer::Owned(writable.make_exec().ok()?))
    }

    /// One repatchable read prelude (GetNamedProperty or LoadGlobal)
    /// whose whole instruction sequence is rewritten in place through
    /// the arena RW alias when the site's inline cache fills
    /// (repatching v2). The region is reserved at the maximum
    /// variant size and padded with NOPs after the initial
    /// own-inline form's jump, so specializing a site to a
    /// prototype/external/primitive/global form never taxes the
    /// monomorphic own-inline form that was there before -- the
    /// failure mode of the earlier universal-prelude attempt.
    /// Prototype and primitive forms check the guard shape's
    /// validity epoch word (Shape::validity_epoch) instead of
    /// chasing the boxed validity guard through the IC table;
    /// the global form checks the GlobalProperty epoch instead of
    /// its valid/accessor bytes. Epoch immediates need no GC
    /// repair (the word travels with its heap item); address
    /// immediates are repaired like patch-site guards.
    #[derive(Clone)]
    pub struct EpochSite {
        pub pc: usize,
        pub region: u32,
        pub len: u32,
        pub obj: i32,
        pub dest: i32,
        pub slow: u32,
        pub done: u32,
        pub ic_entry: u32,
        /// Miss-jump rel32 offsets of the initially emitted form,
        /// for a flip that happens before any variant patch
        /// (length entries).
        pub initial_jne: [u32; 2],
        /// Current variant kind (EPOCH_KIND_*), Cell because Code
        /// is shared through Rc and patching is interior.
        pub kind: std::cell::Cell<u8>,
        /// Miss jumps have been redirected to the IC walk.
        pub flipped: std::cell::Cell<bool>,
    }

    pub const EPOCH_KIND_NONE: u8 = 0;
    pub const EPOCH_KIND_OWN_INLINE: u8 = 1;
    pub const EPOCH_KIND_OWN_EXTERNAL: u8 = 2;
    pub const EPOCH_KIND_PROTO_INLINE: u8 = 3;
    pub const EPOCH_KIND_PROTO_EXTERNAL: u8 = 4;
    pub const EPOCH_KIND_PRIM_NUMBER: u8 = 5;
    pub const EPOCH_KIND_PRIM_BOOL: u8 = 6;
    pub const EPOCH_KIND_GLOBAL: u8 = 7;

    /// Reserved read-prelude region size: the longest variant
    /// (prototype-external) is exactly this many bytes.
    pub const EPOCH_READ_REGION_LEN: u32 = 102;

    /// A specialized read-prelude form to patch into an EpochSite.
    #[derive(Clone, Copy)]
    pub enum EpochVariant {
        Own {
            shape: usize,
            disp: i32,
            external: bool,
        },
        Proto {
            shape: usize,
            guard_shape: usize,
            epoch: u32,
            proto: usize,
            disp: i32,
            external: bool,
        },
        Prim {
            is_bool: bool,
            guard_shape: usize,
            epoch: u32,
            method_bits: u64,
        },
        Global {
            property: usize,
            epoch: u32,
        },
    }

    impl EpochVariant {
        fn kind(&self) -> u8 {
            match self {
                EpochVariant::Own { external: false, .. } => EPOCH_KIND_OWN_INLINE,
                EpochVariant::Own { external: true, .. } => EPOCH_KIND_OWN_EXTERNAL,
                EpochVariant::Proto { external: false, .. } => EPOCH_KIND_PROTO_INLINE,
                EpochVariant::Proto { external: true, .. } => EPOCH_KIND_PROTO_EXTERNAL,
                EpochVariant::Prim { is_bool: false, .. } => EPOCH_KIND_PRIM_NUMBER,
                EpochVariant::Prim { is_bool: true, .. } => EPOCH_KIND_PRIM_BOOL,
                EpochVariant::Global { .. } => EPOCH_KIND_GLOBAL,
            }
        }
    }

    /// Miss-jump rel32 offsets (region-relative) per variant kind,
    /// for the shadow flip to the IC walk.
    fn epoch_miss_rel_offsets(kind: u8) -> &'static [u32] {
        match kind {
            EPOCH_KIND_OWN_INLINE | EPOCH_KIND_OWN_EXTERNAL => &[19, 41],
            EPOCH_KIND_PROTO_INLINE | EPOCH_KIND_PROTO_EXTERNAL => &[19, 41, 65],
            EPOCH_KIND_PRIM_NUMBER => &[19, 45, 69],
            EPOCH_KIND_PRIM_BOOL => &[23, 47],
            EPOCH_KIND_GLOBAL => &[15, 28],
            _ => &[],
        }
    }

    /// Address-immediate offsets (region-relative) per variant
    /// kind, for moving-GC repair.
    fn epoch_imm_offsets(kind: u8) -> &'static [u32] {
        match kind {
            EPOCH_KIND_OWN_INLINE | EPOCH_KIND_OWN_EXTERNAL => &[28],
            EPOCH_KIND_PROTO_INLINE | EPOCH_KIND_PROTO_EXTERNAL => &[28, 47, 71],
            EPOCH_KIND_PRIM_NUMBER => &[51, 75],
            EPOCH_KIND_PRIM_BOOL => &[29, 53],
            EPOCH_KIND_GLOBAL => &[2],
            _ => &[],
        }
    }

    /// Hand-encode one read-prelude variant into a region-sized
    /// buffer (NOP-padded). Encodings are the fixed sequences
    /// documented on EpochSite; miss jumps target `miss`, the
    /// final jump targets the site's done label. Frame is RCX,
    /// receiver slot `site.obj`, destination slot `site.dest`.
    fn epoch_template(site: &EpochSite, variant: EpochVariant, miss: u32) -> Vec<u8> {
        let shape_epoch_off =
            crate::runtime::shape::SHAPE_VALIDITY_EPOCH_OFFSET as u8;
        let mut buf: Vec<u8> = Vec::with_capacity(site.len as usize);
        let mut bytes = |buf: &mut Vec<u8>, b: &[u8]| buf.extend_from_slice(b);
        let mut imm32 = |buf: &mut Vec<u8>, v: i32| buf.extend_from_slice(&v.to_le_bytes());
        let mut imm64 = |buf: &mut Vec<u8>, v: u64| buf.extend_from_slice(&v.to_le_bytes());
        // Conditional jump (0F 8x rel32) to an absolute code offset.
        macro_rules! jcc {
            ($buf:expr, $cc:expr, $target:expr) => {{
                $buf.extend_from_slice(&[0x0f, $cc]);
                let rel = $target as i32 - (site.region as i32 + $buf.len() as i32 + 4);
                $buf.extend_from_slice(&rel.to_le_bytes());
            }};
        }
        macro_rules! jmp_done {
            ($buf:expr) => {{
                $buf.push(0xe9);
                let rel = site.done as i32 - (site.region as i32 + $buf.len() as i32 + 4);
                $buf.extend_from_slice(&rel.to_le_bytes());
            }};
        }
        macro_rules! store_dest {
            ($buf:expr) => {{
                bytes($buf, &[0x48, 0x89, 0x81]);
                imm32($buf, site.dest);
            }};
        }
        match variant {
            EpochVariant::Own { shape, disp, external }
            | EpochVariant::Proto { shape, disp, external, .. } => {
                bytes(&mut buf, &[0x48, 0x8b, 0x81]);
                imm32(&mut buf, site.obj); // mov rax, [rcx+obj]
                bytes(&mut buf, &[0x49, 0x89, 0xc0]); // mov r8, rax
                bytes(&mut buf, &[0x49, 0xc1, 0xe8, 0x30]); // shr r8, 48
                bytes(&mut buf, &[0x45, 0x85, 0xc0]); // test r8d, r8d
                jcc!(&mut buf, 0x85, miss); // jnz miss (non-pointer)
                bytes(&mut buf, &[0x4c, 0x8b, 0x00]); // mov r8, [rax] (shape)
                bytes(&mut buf, &[0x49, 0xba]);
                imm64(&mut buf, shape as u64); // mov r10, shape
                bytes(&mut buf, &[0x4d, 0x39, 0xd0]); // cmp r8, r10
                jcc!(&mut buf, 0x85, miss); // jne miss
                if let EpochVariant::Proto { guard_shape, epoch, proto, .. } = variant {
                    bytes(&mut buf, &[0x49, 0xba]);
                    imm64(&mut buf, guard_shape as u64); // mov r10, guard shape
                    bytes(&mut buf, &[0x41, 0x81, 0x7a, shape_epoch_off]);
                    imm32(&mut buf, epoch as i32); // cmp dword [r10+epoch], epoch
                    jcc!(&mut buf, 0x85, miss); // jne miss (chain mutated)
                    bytes(&mut buf, &[0x48, 0xb8]);
                    imm64(&mut buf, proto as u64); // mov rax, proto holder
                }
                if external {
                    bytes(&mut buf, &[0x48, 0x8b, 0x40, 0x08]); // mov rax, [rax+8]
                }
                bytes(&mut buf, &[0x48, 0x8b, 0x80]);
                imm32(&mut buf, disp); // mov rax, [rax+disp]
                store_dest!(&mut buf);
                jmp_done!(&mut buf);
            }
            EpochVariant::Prim { is_bool, guard_shape, epoch, method_bits } => {
                bytes(&mut buf, &[0x48, 0x8b, 0x81]);
                imm32(&mut buf, site.obj); // mov rax, [rcx+obj]
                bytes(&mut buf, &[0x49, 0x89, 0xc0]); // mov r8, rax
                bytes(&mut buf, &[0x49, 0xc1, 0xe8, 0x30]); // shr r8, 48
                if is_bool {
                    bytes(&mut buf, &[0x41, 0x81, 0xf8]);
                    imm32(&mut buf, 0x8003); // cmp r8d, bool tag
                    jcc!(&mut buf, 0x85, miss); // jne miss
                } else {
                    // Number: tag != 0 (pointer) and not in
                    // 0x8002..=0x8006 (bool/null/undefined/...);
                    // SMI 0x8001 and doubles (incl. NaN 0x8007)
                    // pass.
                    bytes(&mut buf, &[0x45, 0x85, 0xc0]); // test r8d, r8d
                    jcc!(&mut buf, 0x84, miss); // jz miss
                    bytes(&mut buf, &[0x41, 0x81, 0xf8]);
                    imm32(&mut buf, 0x8002); // cmp r8d, 0x8002
                    let ok = site.region + 49;
                    jcc!(&mut buf, 0x82, ok); // jb ok
                    bytes(&mut buf, &[0x41, 0x81, 0xf8]);
                    imm32(&mut buf, 0x8006); // cmp r8d, 0x8006
                    jcc!(&mut buf, 0x86, miss); // jbe miss
                    debug_assert_eq!(site.region as usize + buf.len(), ok as usize);
                }
                bytes(&mut buf, &[0x49, 0xba]);
                imm64(&mut buf, guard_shape as u64); // mov r10, intrinsic proto shape
                bytes(&mut buf, &[0x41, 0x81, 0x7a, shape_epoch_off]);
                imm32(&mut buf, epoch as i32); // cmp dword [r10+epoch], epoch
                jcc!(&mut buf, 0x85, miss); // jne miss (builtin overridden)
                bytes(&mut buf, &[0x48, 0xb8]);
                imm64(&mut buf, method_bits); // mov rax, method bits
                store_dest!(&mut buf);
                jmp_done!(&mut buf);
            }
            EpochVariant::Global { property, epoch } => {
                let epoch_off =
                    crate::runtime::global_object::GLOBAL_PROPERTY_EPOCH_OFFSET as u8;
                let value_off =
                    crate::runtime::global_object::GLOBAL_PROPERTY_VALUE_OFFSET as u8;
                bytes(&mut buf, &[0x48, 0xb8]);
                imm64(&mut buf, property as u64); // mov rax, property
                bytes(&mut buf, &[0x48, 0x85, 0xc0]); // test rax, rax
                jcc!(&mut buf, 0x84, miss); // jz miss
                bytes(&mut buf, &[0x81, 0x78, epoch_off]);
                imm32(&mut buf, epoch as i32); // cmp dword [rax+epoch], epoch
                jcc!(&mut buf, 0x85, miss); // jne miss (deleted/shadowed/accessor)
                bytes(&mut buf, &[0x48, 0x8b, 0x40, value_off]); // mov rax, [rax+value]
                store_dest!(&mut buf);
                jmp_done!(&mut buf);
            }
        }
        debug_assert!(buf.len() <= site.len as usize);
        buf.resize(site.len as usize, 0x90);
        buf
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
        // Only bodies emitted for the common pinned-frame ABI accept a tail jump.
        pub accepts_links: bool,
        // Absolute helper addresses in the code (pool entries and
        // stencil immediates), for persistent-cache relocation.
        relocations: Vec<(u32, i64)>,
        /// Named-property sites (pc, cache index, is_store) whose
        /// JIT inline cache can be seeded from the interpreter's
        /// cache at compile time (IC-seeded versioning).
        pub seeds: Vec<(usize, usize, bool)>,
        /// In-place repatchable guard sites (pc, shape imm64
        /// offset, value disp32 offset) for GetNamedProperty
        /// own-inline reads. The dual-mapped arena's RW alias
        /// lets the bridge patch the shape immediate and load
        /// displacement after the first IC fill, so the hot
        /// path is one compare against an immediate instead of
        /// an IC table walk. A moving GC repairs each patched
        /// immediate through the forwarding pointer (or zeroes
        /// it when the target died), so a patched shape address
        /// can never outlive its shape.
        pub patch_sites: Vec<(usize, u32, u32, u32, u32, u32)>,
        /// Repatchable read preludes (see EpochSite).
        pub epoch_sites: Vec<EpochSite>,
        /// Compiled with mature inline/fusion plans expanded.
        /// Plan emission embeds heap addresses (callee function,
        /// name/constant value bits, method identity) at
        /// unrecorded immediate sites, so such bodies cannot be
        /// repaired across a moving GC and are evicted instead;
        /// the plans themselves are repaired and the caller
        /// recompiles on next entry without re-warmup. Planless
        /// bodies contain no movable heap pointers besides the
        /// recorded patch-site immediates and survive.
        pub has_plans: bool,
        /// Head and array slot of a loop compiled for a dense array. The
        /// bridge recompiles without that assumption when the loop fails its
        /// guard on a typed array. Not kept in the persistent cache.
        pub dense_loop: Option<(usize, i32)>,
    }

    impl Code {
        /// Entry address of a comparator stub body (offset 0).
        pub fn stub_entry(&self) -> *const u8 {
            self.buffer.ptr(dynasmrt::AssemblyOffset(0))
        }

        pub fn patch_guard(&self, pc: usize, shape: usize, disp: i32) {
            self.patch_guard_key(pc, shape, disp);
        }

        /// Patch every guard site recorded under `key` (arg-prop
        /// sites encode the property index above the call pc, and
        /// one name may be read at several plan instructions).
        pub fn patch_guard_key(&self, key: usize, shape: usize, disp: i32) {
            for &(_, shape_off, disp_off, _, _, _) in
                self.patch_sites.iter().filter(|&&(site_pc, ..)| site_pc == key)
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

        /// Rewrite the read prelude at `pc` to the given variant
        /// through the arena RW alias. Returns false when this
        /// body has no epoch site at `pc` (store/builtin sites
        /// keep the patch-site path) or the buffer is not
        /// arena-backed (preludes then keep their initial
        /// always-miss form and the IC walk serves the site).
        pub fn patch_epoch_variant(&self, pc: usize, variant: EpochVariant) -> bool {
            let Some(site) = self.epoch_sites.iter().find(|site| site.pc == pc) else {
                return false;
            };
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            if let CodeBuffer::Arena { chunk, offset, .. } = &self.buffer {
                let miss = if site.flipped.get() {
                    site.ic_entry
                } else {
                    site.slow
                };
                let template = epoch_template(site, variant, miss);
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        template.as_ptr(),
                        chunk.rw.add(*offset + site.region as usize),
                        template.len(),
                    );
                }
                site.kind.set(variant.kind());
                return true;
            }
            let _ = variant;
            false
        }

        /// Shadow flip: redirect the guard-miss jumps from the
        /// slow helper to the eight-way IC walk once the site
        /// turns polymorphic. Monomorphic sites keep the short
        /// guard-only path; polymorphic sites pay one helper
        /// fill, then walk the IC like before.
        pub fn flip_guard_to_ic(&self, pc: usize) {
            if let Some(site) = self.epoch_sites.iter().find(|site| site.pc == pc) {
                #[cfg(any(target_os = "linux", target_os = "windows"))]
                if let CodeBuffer::Arena { chunk, offset, .. } = &self.buffer {
                    let kind = site.kind.get();
                    let rels: &[u32] = if kind == EPOCH_KIND_NONE {
                        &site.initial_jne
                    } else {
                        epoch_miss_rel_offsets(kind)
                    };
                    unsafe {
                        let base = chunk.rw.add(*offset);
                        for &rel_off in rels {
                            if rel_off == 0 {
                                continue;
                            }
                            let at = if kind == EPOCH_KIND_NONE {
                                rel_off
                            } else {
                                site.region + rel_off
                            };
                            let rel = site.ic_entry as i32 - (at as i32 + 4);
                            base.add(at as usize)
                                .cast::<i32>()
                                .write_unaligned(rel);
                        }
                    }
                    site.flipped.set(true);
                }
                return;
            }
            let Some(&(_, _, _, jne1, jne2, ic_entry)) =
                self.patch_sites.iter().find(|&&(site_pc, ..)| site_pc == pc)
            else {
                return;
            };
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            if let CodeBuffer::Arena { chunk, offset, .. } = &self.buffer {
                unsafe {
                    let base = chunk.rw.add(*offset);
                    for jne in [jne1, jne2] {
                        let rel = ic_entry as i32 - (jne as i32 + 4);
                        base.add(jne as usize)
                            .cast::<i32>()
                            .write_unaligned(rel);
                    }
                }
            }
            let _ = (jne1, jne2, ic_entry);
        }

        /// Moving-GC repair of patched guard immediates: each
        /// shape/global-property immediate is rewritten to the
        /// target's new address, or zeroed (always miss) when the
        /// target was collected. Disp-only sites carry no address
        /// and belong to plan bodies, which are evicted instead.
        /// Non-arena buffers were never patched (patch_guard is a
        /// no-op there), so their immediates are still zero.
        pub fn repair_patch_guards(&self, resolve: &dyn Fn(usize) -> Option<usize>) {
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            if let CodeBuffer::Arena { chunk, offset, .. } = &self.buffer {
                for &(_, shape_off, _, _, _, _) in &self.patch_sites {
                    if shape_off == 0 {
                        continue;
                    }
                    unsafe {
                        let slot = chunk
                            .rw
                            .add(*offset + shape_off as usize)
                            .cast::<u64>();
                        let current = slot.read_unaligned() as usize;
                        if current != 0 {
                            slot.write_unaligned(resolve(current).unwrap_or(0) as u64);
                        }
                    }
                }
                // Epoch preludes: address immediates move with
                // their targets; epoch immediates stay valid
                // because the epoch word travels with the shape /
                // global property. If any immediate's target died,
                // the whole prelude becomes an unconditional jump
                // to its miss path (a zeroed guard-shape immediate
                // would otherwise be dereferenced by the epoch
                // compare) and the next helper fill re-specializes
                // it.
                for site in &self.epoch_sites {
                    let kind = site.kind.get();
                    if kind == EPOCH_KIND_NONE {
                        continue;
                    }
                    let mut dead = false;
                    for &imm_off in epoch_imm_offsets(kind) {
                        unsafe {
                            let slot = chunk
                                .rw
                                .add(*offset + (site.region + imm_off) as usize)
                                .cast::<u64>();
                            let current = slot.read_unaligned() as usize;
                            if current != 0 {
                                match resolve(current) {
                                    Some(new) => slot.write_unaligned(new as u64),
                                    None => dead = true,
                                }
                            }
                        }
                    }
                    if dead {
                        let miss = if site.flipped.get() {
                            site.ic_entry
                        } else {
                            site.slow
                        };
                        let mut template = vec![0x90u8; site.len as usize];
                        template[0] = 0xe9;
                        let rel = miss as i32 - (site.region as i32 + 5);
                        template[1..5].copy_from_slice(&rel.to_le_bytes());
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                template.as_ptr(),
                                chunk.rw.add(*offset + site.region as usize),
                                template.len(),
                            );
                        }
                        site.kind.set(EPOCH_KIND_NONE);
                        // The jump-to-miss form has no miss jumps
                        // of its own to flip; mark flipped state
                        // through initial_jne being stale is
                        // harmless because flip only rewrites
                        // rel32s at those offsets, which are now
                        // NOP padding after the jump -- except a
                        // later variant patch re-encodes the whole
                        // region with the flipped miss target.
                    }
                }
            }
            let _ = resolve;
        }
    }
    #[cfg(target_os = "windows")]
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
            (site.offset < self.buffer.len()).then(|| {
                (index, site, self.buffer.ptr(dynasmrt::AssemblyOffset(site.offset)))
            })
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
            state.entries_since_trial = 0;
        }

        pub fn trial_active(&self, pc: usize, is_function: bool) -> bool {
            self.entry_site(pc, is_function)
                .is_some_and(|site| site.trial_active())
        }

        pub fn record_trial_sample(
            &self,
            pc: usize,
            is_function: bool,
            ticks: u64,
            completed: u32,
        ) {
            if let Some(site) = self.entry_site(pc, is_function) {
                site.record_trial_sample(ticks, completed);
            }
        }

        /// Profitability trial counters summed over entry sites.
        pub fn trial_stats(&self) -> (u64, u64, u64) {
            let mut total = (0u64, 0u64, 0u64);
            for site in &self.entries {
                let stats = site.trial_stats();
                total.0 += stats.0;
                total.1 += stats.1;
                total.2 += stats.2;
            }
            total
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
        use crate::common::options::JitReadTier::*;
        use OpCode::*;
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
            | NewArrayFromTemplate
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
        use crate::runtime::HeapItemKind;
        use jit_bridge::typed_array as layout;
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
    fn emit_store_double_delayed(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        dest: i32,
    ) {
        emit_store_double_delayed_xmm(ops, dest, 0);
    }

    /// emit_store_double_delayed from XMM0 or a loop-cache register
    /// (XMM3/XMM4). Clobbers RAX only.
    fn emit_store_double_delayed_xmm(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        dest: i32,
        xmm: u8,
    ) {
        let nan_store = ops.new_dynamic_label();
        let done = ops.new_dynamic_label();
        let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
        macro_rules! store_from {
            ($x:ident) => {
                dynasm!(ops
                    ; ucomisd $x, $x ; jp =>nan_store
                    ; movq rax, $x ; not rax
                    ; mov QWORD [rcx+dest], rax ; jmp =>done
                    ; =>nan_store ; mov rax, QWORD nan_bits
                    ; mov QWORD [rcx+dest], rax
                    ; =>done)
            };
        }
        match xmm {
            0 => store_from!(xmm0),
            3 => store_from!(xmm3),
            4 => store_from!(xmm4),
            _ => unreachable!("double cache xmm"),
        }
    }

    /// Load a proven-double slot into a loop-cache XMM register
    /// (XMM3/XMM4), decoding the negated-bits encoding. Clobbers
    /// RAX and XMM2.
    fn emit_load_double_cache(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        slot: i32,
        xmm: u8,
    ) {
        macro_rules! load_into {
            ($x:ident) => {
                dynasm!(ops ; mov rax, QWORD [rcx+slot] ; movq $x, rax
                    ; pcmpeqd xmm2, xmm2 ; xorpd $x, xmm2)
            };
        }
        match xmm {
            3 => load_into!(xmm3),
            4 => load_into!(xmm4),
            _ => unreachable!("double cache xmm"),
        }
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
        /// Loop-cache XMM register (3 or 4) holding the value.
        Cached(u8),
    }

    /// Double arithmetic/comparison with at least one proven-double
    /// operand. Result canonicalization is delayed (see
    /// emit_store_double_delayed); relational results are canonical
    /// bools. Op codes match emit_numeric_inline: 0 div, 3 add,
    /// 4 sub, 5 mul, 6..9 relational.
    #[allow(clippy::too_many_arguments)]
    fn emit_double_binary(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        dest: i32,
        lhs: DoubleOperand,
        rhs: DoubleOperand,
        op: i32,
        fallback: dynasmrt::DynamicLabel,
        fused: Option<(
            dynasmrt::DynamicLabel,
            dynasmrt::DynamicLabel,
            bool,
        )>,
        // Loop-cache XMM register for the destination slot, updated
        // from XMM0 after the delayed store (arithmetic ops only).
        dest_xmm: Option<u8>,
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
                DoubleOperand::Cached(xmm) => {
                    macro_rules! copy_from {
                        ($x:ident, $target:ident) => {
                            dynasm!(ops ; movaps $target, $x)
                        };
                    }
                    match (xmm, is_lhs) {
                        (3, true) => copy_from!(xmm3, xmm0),
                        (3, false) => copy_from!(xmm3, xmm1),
                        (4, true) => copy_from!(xmm4, xmm0),
                        (4, false) => copy_from!(xmm4, xmm1),
                        _ => unreachable!("double cache xmm"),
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
                let (taken, other) =
                    if jump_on_true { (target, next) } else { (next, target) };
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
        if let Some(xmm) = dest_xmm {
            match xmm {
                3 => dynasm!(ops ; movaps xmm3, xmm0),
                4 => dynasm!(ops ; movaps xmm4, xmm0),
                _ => unreachable!("double cache xmm"),
            }
        }
    }

    /// A general-purpose register usable as a loop-cache register.
    /// RBP/RSI/RDI/R15 are saved by the pinned prologue (RSI/RDI are
    /// callee-saved under Win64, the generated code's ABI, so helpers
    /// preserve them); R11 is volatile, so a cache value in R11 is
    /// only live across the manual (non-stencil) emission used inside
    /// a cache loop body, and is reloaded after every cold helper
    /// resume like the others. Frame slots stay authoritative:
    /// every cached write is written through to its slot, so exits,
    /// helpers, GC rooting, and the interpreter always see exact
    /// values and the cache only saves loads and tag checks.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum CacheReg {
        R11,
        Rsi,
        Rdi,
        Rbp,
        R15,
    }

    /// Guard/reload a SMI cache register from its slot: payload in
    /// the low 32 bits, zero-extended. Branches to `miss` when the
    /// slot is not a SMI. Clobbers RAX.
    fn emit_cache_load_smi(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        reg: CacheReg,
        slot: i32,
        miss: dynasmrt::DynamicLabel,
    ) {
        let smi_tag = (Value::raw_smi(0).as_raw_bits() >> 48) as i32;
        macro_rules! load {
            ($r:ident, $r32:ident) => {
                dynasm!(ops ; mov $r, QWORD [rcx+slot] ; mov rax, $r
                    ; shr rax, BYTE 48 ; cmp eax, smi_tag ; jne =>miss
                    ; mov $r32, $r32)
            };
        }
        match reg {
            CacheReg::R11 => load!(r11, r11d),
            CacheReg::Rsi => load!(rsi, esi),
            CacheReg::Rdi => load!(rdi, edi),
            CacheReg::Rbp => load!(rbp, ebp),
            CacheReg::R15 => load!(r15, r15d),
        }
    }

    /// Guard/reload a pointer cache register from its slot (raw
    /// bits). Branches to `miss` when the slot is not a pointer.
    /// Clobbers RAX.
    fn emit_cache_load_pointer(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        reg: CacheReg,
        slot: i32,
        miss: dynasmrt::DynamicLabel,
    ) {
        macro_rules! load {
            ($r:ident) => {
                dynasm!(ops ; mov $r, QWORD [rcx+slot] ; mov rax, $r
                    ; shr rax, BYTE 48 ; test eax, eax ; jnz =>miss)
            };
        }
        match reg {
            CacheReg::R11 => load!(r11),
            CacheReg::Rsi => load!(rsi),
            CacheReg::Rdi => load!(rdi),
            CacheReg::Rbp => load!(rbp),
            CacheReg::R15 => load!(r15),
        }
    }

    /// Write a SMI payload cache register through to its slot with
    /// the SMI tag. Clobbers RAX.
    fn emit_cache_store_tagged(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        reg: CacheReg,
        slot: i32,
    ) {
        let tag = Value::raw_smi(0).as_raw_bits() as i64;
        macro_rules! store {
            ($r:ident) => {
                dynasm!(ops ; mov rax, QWORD tag ; or rax, $r
                    ; mov QWORD [rcx+slot], rax)
            };
        }
        match reg {
            CacheReg::R11 => store!(r11),
            CacheReg::Rsi => store!(rsi),
            CacheReg::Rdi => store!(rdi),
            CacheReg::Rbp => store!(rbp),
            CacheReg::R15 => store!(r15),
        }
    }

    /// Move a cache register's low 32 bits into R9D (`to_r10` false)
    /// or R10D (true), or the reverse when `from_scratch` is set.
    fn emit_cache_mov_scratch(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        reg: CacheReg,
        to_r10: bool,
        from_scratch: bool,
    ) {
        macro_rules! mov_op {
            ($r32:ident) => {
                match (to_r10, from_scratch) {
                    (false, false) => dynasm!(ops ; mov r9d, $r32),
                    (true, false) => dynasm!(ops ; mov r10d, $r32),
                    (false, true) => dynasm!(ops ; mov $r32, r9d),
                    (true, true) => dynasm!(ops ; mov $r32, r10d),
                }
            };
        }
        match reg {
            CacheReg::R11 => mov_op!(r11d),
            CacheReg::Rsi => mov_op!(esi),
            CacheReg::Rdi => mov_op!(edi),
            CacheReg::Rbp => mov_op!(ebp),
            CacheReg::R15 => mov_op!(r15d),
        }
    }

    /// Move a cache register's full 64 bits into R9 (pointer
    /// cache identity compare).
    fn emit_cache_mov_r9(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        reg: CacheReg,
    ) {
        macro_rules! mov_op {
            ($r:ident) => {
                dynasm!(ops ; mov r9, $r)
            };
        }
        match reg {
            CacheReg::R11 => mov_op!(r11),
            CacheReg::Rsi => mov_op!(rsi),
            CacheReg::Rdi => mov_op!(rdi),
            CacheReg::Rbp => mov_op!(rbp),
            CacheReg::R15 => mov_op!(r15),
        }
    }

    /// Compare a SMI payload cache register against an immediate.
    fn emit_cache_cmp_imm(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        reg: CacheReg,
        imm: i32,
    ) {
        macro_rules! cmp_op {
            ($r32:ident) => {
                dynasm!(ops ; cmp $r32, imm)
            };
        }
        match reg {
            CacheReg::R11 => cmp_op!(r11d),
            CacheReg::Rsi => cmp_op!(esi),
            CacheReg::Rdi => cmp_op!(edi),
            CacheReg::Rbp => cmp_op!(ebp),
            CacheReg::R15 => cmp_op!(r15d),
        }
    }

    /// Test a SMI payload cache register against zero.
    fn emit_cache_test(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        reg: CacheReg,
    ) {
        macro_rules! test_op {
            ($r32:ident) => {
                dynasm!(ops ; test $r32, $r32)
            };
        }
        match reg {
            CacheReg::R11 => test_op!(r11d),
            CacheReg::Rsi => test_op!(esi),
            CacheReg::Rdi => test_op!(edi),
            CacheReg::Rbp => test_op!(ebp),
            CacheReg::R15 => test_op!(r15d),
        }
    }

    /// Inc/Dec a SMI cache register and write it through. Overflow
    /// branches to `miss` before the slot store, so the interpreter
    /// re-executes the Inc/Dec on the authoritative slot.
    fn emit_cache_inc_dec(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        reg: CacheReg,
        slot: i32,
        inc: bool,
        miss: dynasmrt::DynamicLabel,
    ) {
        macro_rules! inc_dec {
            ($r32:ident) => {
                if inc {
                    dynasm!(ops ; inc $r32 ; jo =>miss)
                } else {
                    dynasm!(ops ; dec $r32 ; jo =>miss)
                }
            };
        }
        match reg {
            CacheReg::R11 => inc_dec!(r11d),
            CacheReg::Rsi => inc_dec!(esi),
            CacheReg::Rdi => inc_dec!(edi),
            CacheReg::Rbp => inc_dec!(ebp),
            CacheReg::R15 => inc_dec!(r15d),
        }
        emit_cache_store_tagged(ops, reg, slot);
    }

    /// Set a SMI cache register to an immediate payload and write
    /// it through to its slot. Clobbers RAX.
    fn emit_cache_set_imm(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        reg: CacheReg,
        slot: i32,
        imm: i32,
    ) {
        macro_rules! set_op {
            ($r32:ident) => {
                dynasm!(ops ; mov $r32, imm)
            };
        }
        match reg {
            CacheReg::R11 => set_op!(r11d),
            CacheReg::Rsi => set_op!(esi),
            CacheReg::Rdi => set_op!(edi),
            CacheReg::Rbp => set_op!(ebp),
            CacheReg::R15 => set_op!(r15d),
        }
        emit_cache_store_tagged(ops, reg, slot);
    }

    /// Dense-array hoist guard/reload: the object slot must hold a
    /// dense array; loads the elements (DenseArrayProperties)
    /// pointer into `elem` and its length (u32, at most i32::MAX so
    /// it is a SMI payload) into `len`. Branches to `miss`
    /// otherwise. Layouts: ObjectValue shape@0,
    /// array_properties@16; Shape kind@16; DenseArrayProperties
    /// shape@0, len@8, data@24. Clobbers RAX and R8.
    fn emit_dense_hoist_guard(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        object: i32,
        elem: CacheReg,
        len: CacheReg,
        miss: dynasmrt::DynamicLabel,
    ) {
        let array_kind = crate::runtime::HeapItemKind::ArrayObject as i8;
        let dense_kind = crate::runtime::HeapItemKind::DenseArrayProperties as i8;
        dynasm!(ops
            ; mov rax, QWORD [rcx+object]
            ; mov r8, rax ; shr r8, BYTE 48 ; test r8d, r8d ; jnz =>miss
            ; mov r8, QWORD [rax] ; cmp BYTE [r8+16], array_kind ; jne =>miss);
        macro_rules! load_elem {
            ($e:ident) => {
                dynasm!(ops ; mov $e, QWORD [rax+16]
                    ; mov r8, QWORD [$e] ; cmp BYTE [r8+16], dense_kind
                    ; jne =>miss)
            };
        }
        match elem {
            CacheReg::R11 => load_elem!(r11),
            CacheReg::Rsi => load_elem!(rsi),
            CacheReg::Rdi => load_elem!(rdi),
            CacheReg::Rbp => load_elem!(rbp),
            CacheReg::R15 => load_elem!(r15),
        }
        macro_rules! load_len {
            ($e:ident, $l32:ident) => {
                dynasm!(ops ; mov $l32, DWORD [$e+8]
                    ; cmp $l32, 0x7fffffff ; ja =>miss)
            };
        }
        match (elem, len) {
            (CacheReg::R11, CacheReg::Rsi) => load_len!(r11, esi),
            (CacheReg::R11, CacheReg::Rdi) => load_len!(r11, edi),
            (CacheReg::R11, CacheReg::Rbp) => load_len!(r11, ebp),
            (CacheReg::R11, CacheReg::R15) => load_len!(r11, r15d),
            (CacheReg::Rsi, CacheReg::R11) => load_len!(rsi, r11d),
            (CacheReg::Rsi, CacheReg::Rdi) => load_len!(rsi, edi),
            (CacheReg::Rsi, CacheReg::Rbp) => load_len!(rsi, ebp),
            (CacheReg::Rsi, CacheReg::R15) => load_len!(rsi, r15d),
            (CacheReg::Rdi, CacheReg::R11) => load_len!(rdi, r11d),
            (CacheReg::Rdi, CacheReg::Rsi) => load_len!(rdi, esi),
            (CacheReg::Rdi, CacheReg::Rbp) => load_len!(rdi, ebp),
            (CacheReg::Rdi, CacheReg::R15) => load_len!(rdi, r15d),
            (CacheReg::Rbp, CacheReg::R11) => load_len!(rbp, r11d),
            (CacheReg::Rbp, CacheReg::Rsi) => load_len!(rbp, esi),
            (CacheReg::Rbp, CacheReg::Rdi) => load_len!(rbp, edi),
            (CacheReg::Rbp, CacheReg::R15) => load_len!(rbp, r15d),
            (CacheReg::R15, CacheReg::R11) => load_len!(r15, r11d),
            (CacheReg::R15, CacheReg::Rsi) => load_len!(r15, esi),
            (CacheReg::R15, CacheReg::Rdi) => load_len!(r15, edi),
            (CacheReg::R15, CacheReg::Rbp) => load_len!(r15, ebp),
            _ => unreachable!("dense hoist registers distinct"),
        }
    }

    /// Dense element load through the hoist: index payload in R9D
    /// (zero-extended by the caller when it came from a slot),
    /// bounds-checked unsigned against the hoisted length so
    /// negative indices miss. Result bits in RAX and R8 (the
    /// block-local element fact), stored to `dest`. Holes and
    /// out-of-bounds branch to `miss` before any store. Slots use
    /// the Value encoding in every elements kind, so the load needs
    /// no kind dispatch.
    fn emit_dense_hoist_elem(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        elem: CacheReg,
        len: CacheReg,
        dest: i32,
        miss: dynasmrt::DynamicLabel,
    ) {
        let empty_bits = Value::empty().as_raw_bits() as i64;
        macro_rules! bounds {
            ($l32:ident) => {
                dynasm!(ops ; cmp r9d, $l32 ; jae =>miss)
            };
        }
        match len {
            CacheReg::R11 => bounds!(r11d),
            CacheReg::Rsi => bounds!(esi),
            CacheReg::Rdi => bounds!(edi),
            CacheReg::Rbp => bounds!(ebp),
            CacheReg::R15 => bounds!(r15d),
        }
        macro_rules! load {
            ($e:ident) => {
                dynasm!(ops ; mov rax, QWORD [$e+r9*8+24]
                    ; mov r8, QWORD empty_bits ; cmp rax, r8 ; je =>miss
                    ; mov r8, rax ; mov QWORD [rcx+dest], rax)
            };
        }
        match elem {
            CacheReg::R11 => load!(r11),
            CacheReg::Rsi => load!(rsi),
            CacheReg::Rdi => load!(rdi),
            CacheReg::Rbp => load!(rbp),
            CacheReg::R15 => load!(r15),
        }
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
        if let Some(successor) = successor {
            dynasm!(ops ; cmp eax, super::JIT_RESUME_NATIVE as i32
                ; jne >effect_exit ; mov rcx, rbx ; jmp =>successor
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
            if let Some(stub) = direct_link_stub {
                dynasm!(ops ; jmp =>stub);
            } else {
                dynasm!(ops ; jmp >exit);
            }
            dynasm!(ops ; ordinary_exit:);
        }
        dynasm!(ops ; shl rax, BYTE 32 ; or rax, after_pc ; jmp >exit);
    }

    // Result: bits 0..32 contain the continuation offset for ordinary exits,
    // or the source instruction offset for frame handoff and terminal requests;
    // 32..40 contain JitExitKind and 40..64 the remaining instruction budget.
    // Non-budget exits charge the
    // current instruction, whether or not the operation completed.
    // Only trusted, internally generated bytecode may be compiled. Compilation
    // may not run the managed collector.
    // Stitch contract: generated code keeps the frame pointer in RCX and the
    // remaining bytecode budget in EDX. Helper tiers additionally pin the
    // frame in RBX, the VM in R12, the helper-result pointer in R13 and the
    // budget (across helper calls) in R14D -- callee-saved under both Win64
    // and SysV, so win64 helpers preserve them and the SysV/Win64 caller of
    // the entrypoint sees them restored by the epilogue. RBP/RSI/RDI/R15
    // are also saved: they are the loop register-cache registers (RSI/RDI
    // are callee-saved only under Win64, which is the generated code's ABI
    // on every platform, so win64 helpers preserve them too). The 104-byte
    // frame is eight pushes (RBX/RBP/RSI/RDI/R12/R13/R14/R15 at
    // +96/+88/+80/+72/+64/+56/+48/+40) plus a 40-byte
    // allocation (32-byte shadow space and one scratch slot at +32), so RSP
    // is 16-byte aligned at calls and the registered unwind record describes
    // every push. A direct-link tail jump reuses this frame and the pinned
    // registers, updating only RCX/RBX (frame) and EDX (budget). Leaf tiers
    // do not adjust RSP or touch callee-saved registers. Emitter branches
    // must preserve this contract across exits.

    /// Persistent code cache (opt-in via BRIMSTONE_JIT_CACHE=1 or
    /// BRIMSTONE_JIT_CACHE_DIR=<dir>). Generated code depends only on
    /// the bytecode and compile conditions -- shapes and guards live
    /// in the IC data table, constants are reached by index through
    /// the frame -- so it can be cached on disk without interpreter
    /// changes, unlike feedback-dependent optimizing code. The only
    /// absolute values in the code are helper addresses, recorded as
    /// relocations and rewritten for the current process on load.
    /// The code id is part of the key because IC keys/slots embed
    /// it; a different compile order simply misses and recompiles.
    /// Files live in a per-user directory (0700/0600 on Unix), are
    /// hash-checked and bounds-checked on load, and any failure
    /// falls back to ordinary compilation. This is a corruption
    /// check, not a signature: like Wasmtime's cache, write access
    /// to the directory is code execution, so it stays opt-in.
    mod persistent_cache {
        use super::{EntrySite, EpochSite};

        pub struct Cached {
            pub code: Vec<u8>,
            pub relocations: Vec<(u32, u32)>,
            pub continuations: Vec<(usize, usize)>,
            pub direct_continuations: Vec<(usize, usize)>,
            pub entries: Vec<EntrySite>,
            pub entry_is_function: bool,
            pub accepts_links: bool,
            pub patch_sites: Vec<(usize, u32, u32, u32, u32, u32)>,
            pub epoch_sites: Vec<EpochSite>,
        }

        fn fnv(bytes: &[u8], mut hash: u64) -> u64 {
            for &byte in bytes {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
            hash
        }

        pub fn hash_parts(parts: &[&[u8]]) -> u64 {
            let mut hash = 0xcbf2_9ce4_8422_2325u64;
            for part in parts {
                hash = fnv(&(part.len() as u64).to_le_bytes(), hash);
                hash = fnv(part, hash);
            }
            hash
        }

        fn dir() -> Option<std::path::PathBuf> {
            static DIR: std::sync::OnceLock<Option<std::path::PathBuf>> =
                std::sync::OnceLock::new();
            DIR.get_or_init(|| {
                if let Some(dir) = std::env::var_os("BRIMSTONE_JIT_CACHE_DIR") {
                    return Some(std::path::PathBuf::from(dir));
                }
                if std::env::var_os("BRIMSTONE_JIT_CACHE").is_some_and(|v| v != "0") {
                    let home = std::env::var_os("HOME")?;
                    return Some(
                        std::path::PathBuf::from(home).join(".cache/brimstone-jit"),
                    );
                }
                None
            })
            .clone()
        }

        pub fn enabled() -> bool {
            dir().is_some()
        }

        // Include all constant-table information consulted during
        // code generation (perf 9f53a6e2). Heap pointers are
        // excluded: ordinary object/string constants are loaded
        // from the live frame, while double bits and branch
        // offsets affect instructions/control flow directly.
        // Without this, `s += 1.25` and `s += 2.25` bodies share
        // a key and the second process reuses the first constant.
        pub fn key(
            function: super::HeapPtr<super::BytecodeFunction>,
            instructions: &[(&dyn super::Instruction, usize, super::Route)],
            flags: &[u64],
        ) -> Option<u64> {
            static EXE: std::sync::OnceLock<Option<(u64, u128)>> =
                std::sync::OnceLock::new();
            let (size, modified) = (*EXE.get_or_init(|| {
                let meta = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
                let mtime = meta
                    .modified()
                    .ok()?
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?;
                Some((meta.len(), mtime.as_nanos()))
            }))?;
            let mut hash = hash_parts(&[
                b"integrated-v2",
                env!("CARGO_PKG_VERSION").as_bytes(),
                &size.to_le_bytes(),
                &modified.to_le_bytes(),
                function.bytecode(),
            ]);
            for flag in flags {
                hash = fnv(&flag.to_le_bytes(), hash);
            }
            for &(instr, _, _) in instructions {
                if instr.opcode() == super::OpCode::LoadConstant {
                    let value = function
                        .constant_table_ptr()?
                        .get_constant(instr.get_raw_operand_unsigned(1));
                    hash = fnv(&[u8::from(value.is_double())], hash);
                    if value.is_double() {
                        hash = fnv(&value.as_raw_bits().to_le_bytes(), hash);
                    }
                } else if instr.opcode() == super::OpCode::GetNamedProperty {
                    // Reads of `length` are compiled differently.
                    let name = function
                        .constant_table_ptr()?
                        .get_constant(instr.get_raw_operand_unsigned(2));
                    let is_length = name.is_string()
                        && name
                            .as_string()
                            .as_flat_if_available()
                            .is_some_and(|flat| flat.eq_str("length"));
                    hash = fnv(&[u8::from(is_length)], hash);
                } else if let Some(delta) = super::get_jump_offset(function, instr) {
                    hash = fnv(&delta.to_le_bytes(), hash);
                }
            }
            Some(hash)
        }

        struct Writer(Vec<u8>);
        impl Writer {
            fn u32(&mut self, value: u32) {
                self.0.extend_from_slice(&value.to_le_bytes());
            }
            fn u64(&mut self, value: u64) {
                self.0.extend_from_slice(&value.to_le_bytes());
            }
            fn pairs(&mut self, pairs: &[(usize, usize)]) {
                self.u32(pairs.len() as u32);
                for &(a, b) in pairs {
                    self.u64(a as u64);
                    self.u64(b as u64);
                }
            }
        }

        struct Reader<'a> {
            bytes: &'a [u8],
            pos: usize,
        }
        impl Reader<'_> {
            fn take(&mut self, len: usize) -> Option<&[u8]> {
                let slice = self.bytes.get(self.pos..self.pos + len)?;
                self.pos += len;
                Some(slice)
            }
            fn u32(&mut self) -> Option<u32> {
                Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
            }
            fn u64(&mut self) -> Option<u64> {
                Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
            }
            fn pairs(&mut self) -> Option<Vec<(usize, usize)>> {
                let count = self.u32()? as usize;
                if count > 8192 {
                    return None;
                }
                let mut pairs = Vec::with_capacity(count);
                for _ in 0..count {
                    pairs.push((self.u64()? as usize, self.u64()? as usize));
                }
                Some(pairs)
            }
        }

        // Batched container: one append-only file of records in
        // the same format as the legacy per-function files. The
        // index is built by scanning headers once per process;
        // payloads are hash-checked on load exactly as before.
        // A torn or invalid tail (concurrent append, crash) ends
        // the scan and is ignored.
        const MAX_BYTES: usize = 64 << 20;

        struct Container {
            writer: Option<std::fs::File>,
            // A torn/invalid tail leaves complete records readable
            // but disables further appends in this process
            // (perf 9f53a6e2).
            writable: bool,
            bytes: Vec<u8>,
            index: std::collections::HashMap<u64, (usize, usize)>,
        }

        fn container() -> Option<&'static std::sync::Mutex<Container>> {
            static CONTAINER: std::sync::OnceLock<Option<std::sync::Mutex<Container>>> =
                std::sync::OnceLock::new();
            CONTAINER
                .get_or_init(|| {
                    let path = dir()?.join("container.jitcache");
                    use std::io::Read;
                    let mut bytes = Vec::new();
                    match std::fs::File::open(&path) {
                        Ok(file) => {
                            file.take(MAX_BYTES as u64 + 1)
                                .read_to_end(&mut bytes)
                                .ok()?;
                            if bytes.len() > MAX_BYTES {
                                return None;
                            }
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(_) => return None,
                    }
                    let mut index = std::collections::HashMap::new();
                    let mut pos = 0usize;
                    while pos + 32 <= bytes.len() {
                        if &bytes[pos..pos + 8] != b"BSJIT001" {
                            break;
                        }
                        let key = u64::from_le_bytes(
                            bytes[pos + 8..pos + 16].try_into().ok()?,
                        );
                        let payload_len = u64::from_le_bytes(
                            bytes[pos + 16..pos + 24].try_into().ok()?,
                        ) as usize;
                        if payload_len > 1 << 20
                            || pos + 32 + payload_len > bytes.len()
                        {
                            break;
                        }
                        index.insert(key, (pos, 32 + payload_len));
                        pos += 32 + payload_len;
                    }
                    Some(std::sync::Mutex::new(Container {
                        writable: pos == bytes.len(),
                        writer: None,
                        bytes,
                        index,
                    }))
                })
                .as_ref()
        }

        fn parse_record(bytes: &[u8], key: u64) -> Option<Cached> {
            if bytes.len() > (1 << 20) + 32 {
                return None;
            }
            let mut reader = Reader { bytes, pos: 0 };
            if reader.take(8)? != b"BSJIT001" || reader.u64()? != key {
                return None;
            }
            let payload_len = reader.u64()? as usize;
            let payload_hash = reader.u64()?;
            let payload = reader.take(payload_len)?.to_vec();
            if reader.pos != bytes.len() || hash_parts(&[&payload]) != payload_hash {
                return None;
            }
            let mut reader = Reader { bytes: &payload, pos: 0 };
            let code_len = reader.u32()? as usize;
            if code_len == 0 || code_len > 256 * 1024 {
                return None;
            }
            let code = reader.take(code_len)?.to_vec();
            let relocation_count = reader.u32()? as usize;
            if relocation_count > 4096 {
                return None;
            }
            let mut relocations = Vec::with_capacity(relocation_count);
            for _ in 0..relocation_count {
                let offset = reader.u32()?;
                let identity = reader.u32()?;
                if offset as usize + 8 > code_len {
                    return None;
                }
                relocations.push((offset, identity));
            }
            let continuations = reader.pairs()?;
            let direct_continuations = reader.pairs()?;
            let entry_count = reader.u32()? as usize;
            if entry_count > 8192 {
                return None;
            }
            let mut entries = Vec::with_capacity(entry_count);
            for _ in 0..entry_count {
                let pc = reader.u64()? as usize;
                let is_function = reader.u32()? != 0;
                let offset = reader.u64()? as usize;
                if offset >= code_len {
                    return None;
                }
                entries.push(EntrySite::new(pc, is_function, offset));
            }
            let entry_is_function = reader.u32()? != 0;
            let accepts_links = reader.u32()? != 0;
            // Optional trailing patch sites (older records lack them).
            let mut patch_sites = Vec::new();
            if reader.pos < payload.len() {
                let count = reader.u32()? as usize;
                if count > 8192 {
                    return None;
                }
                for _ in 0..count {
                    let site_pc = reader.u64()? as usize;
                    let shape_off = reader.u32()?;
                    let disp_off = reader.u32()?;
                    let jne1 = reader.u32()?;
                    let jne2 = reader.u32()?;
                    let ic_entry = reader.u32()?;
                    if shape_off as usize + 8 > code_len
                        || (disp_off != 0 && disp_off as usize + 4 > code_len)
                        || jne1 as usize + 4 > code_len
                        || jne2 as usize + 4 > code_len
                        || ic_entry as usize >= code_len
                    {
                        return None;
                    }
                    patch_sites.push((site_pc, shape_off, disp_off, jne1, jne2, ic_entry));
                }
            }
            // Optional trailing epoch sites (older records lack them).
            let mut epoch_sites = Vec::new();
            if reader.pos < payload.len() {
                let count = reader.u32()? as usize;
                if count > 8192 {
                    return None;
                }
                for _ in 0..count {
                    let site_pc = reader.u64()? as usize;
                    let region = reader.u32()?;
                    let len = reader.u32()?;
                    let obj = reader.u32()? as i32;
                    let dest = reader.u32()? as i32;
                    let slow = reader.u32()?;
                    let done = reader.u32()?;
                    let ic_entry = reader.u32()?;
                    let jne1 = reader.u32()?;
                    let jne2 = reader.u32()?;
                    if region as usize + len as usize > code_len
                        || slow as usize >= code_len
                        || done as usize >= code_len
                        || ic_entry as usize >= code_len
                    {
                        return None;
                    }
                    epoch_sites.push(EpochSite {
                        pc: site_pc,
                        region,
                        len,
                        obj,
                        dest,
                        slow,
                        done,
                        ic_entry,
                        initial_jne: [jne1, jne2],
                        kind: std::cell::Cell::new(0),
                        flipped: std::cell::Cell::new(false),
                    });
                }
            }
            if reader.pos != payload.len() {
                return None;
            }
            Some(Cached {
                code,
                relocations,
                continuations,
                direct_continuations,
                entries,
                entry_is_function,
                accepts_links,
                patch_sites,
                epoch_sites,
            })
        }

        pub fn load(key: u64) -> Option<Cached> {
            // Container only; legacy per-function files are
            // ignored (perf 9f53a6e2).
            let container = container()?.lock().ok()?;
            let &(offset, len) = container.index.get(&key)?;
            parse_record(container.bytes.get(offset..offset + len)?, key)
        }

        // Open lazily and keep the append handle; reopening once
        // per compilation dominates cold startup on Windows.
        // Never change an existing directory's mode.
        fn open_writer(dir: &std::path::Path) -> std::io::Result<std::fs::File> {
            let mut dirs = std::fs::DirBuilder::new();
            dirs.recursive(true);
            let mut options = std::fs::OpenOptions::new();
            options.create(true).append(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
                dirs.mode(0o700);
                options.mode(0o600);
            }
            dirs.create(dir)?;
            options.open(dir.join("container.jitcache"))
        }

        pub fn store(key: u64, cached: &Cached) {
            let Some(dir) = dir() else { return };
            let mut payload = Writer(Vec::new());
            payload.u32(cached.code.len() as u32);
            payload.0.extend_from_slice(&cached.code);
            payload.u32(cached.relocations.len() as u32);
            for &(offset, identity) in &cached.relocations {
                payload.u32(offset);
                payload.u32(identity);
            }
            payload.pairs(&cached.continuations);
            payload.pairs(&cached.direct_continuations);
            payload.u32(cached.entries.len() as u32);
            for entry in &cached.entries {
                payload.u64(entry.pc as u64);
                payload.u32(u32::from(entry.is_function));
                payload.u64(entry.offset as u64);
            }
            payload.u32(u32::from(cached.entry_is_function));
            payload.u32(u32::from(cached.accepts_links));
            payload.u32(cached.patch_sites.len() as u32);
            for &(site_pc, shape_off, disp_off, jne1, jne2, ic_entry) in
                &cached.patch_sites
            {
                payload.u64(site_pc as u64);
                payload.u32(shape_off);
                payload.u32(disp_off);
                payload.u32(jne1);
                payload.u32(jne2);
                payload.u32(ic_entry);
            }
            payload.u32(cached.epoch_sites.len() as u32);
            for site in &cached.epoch_sites {
                payload.u64(site.pc as u64);
                payload.u32(site.region);
                payload.u32(site.len);
                payload.u32(site.obj as u32);
                payload.u32(site.dest as u32);
                payload.u32(site.slow);
                payload.u32(site.done);
                payload.u32(site.ic_entry);
                payload.u32(site.initial_jne[0]);
                payload.u32(site.initial_jne[1]);
            }
            let mut out = Writer(Vec::new());
            out.0.extend_from_slice(b"BSJIT001");
            out.u64(key);
            out.u64(payload.0.len() as u64);
            out.u64(hash_parts(&[&payload.0]));
            out.0.extend_from_slice(&payload.0);
            let Some(container) = container() else { return };
            let Ok(mut container) = container.lock() else { return };
            if !container.writable
                || container.index.contains_key(&key)
                || container.bytes.len() + out.0.len() > MAX_BYTES
                || payload.0.len() > 1 << 20
            {
                return;
            }
            use std::io::Write;
            if container.writer.is_none() {
                container.writer = open_writer(&dir).ok();
            }
            if !container
                .writer
                .as_mut()
                .is_some_and(|file| file.write_all(&out.0).is_ok())
            {
                container.writable = false;
                return;
            }
            let offset = container.bytes.len();
            container.bytes.extend_from_slice(&out.0);
            container.index.insert(key, (offset, out.0.len()));
        }
    }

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
    // Plans are repaired across a moving GC and code containing
    // them is evicted, so embedded addresses can never outlive
    // their targets.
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
        Shl,
        Sar,
        Shr,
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
        Mov { dest: InlineLoc, src: InlineLoc },
        Bin { op: InlineBinOp, dest: InlineLoc, l: InlineLoc, r: InlineLoc },
        BinImm { op: InlineBinOp, dest: InlineLoc, l: InlineLoc, imm: i32 },
        Rel { op: InlineRelOp, dest: InlineLoc, l: InlineLoc, r: InlineLoc },
        StrictEq { dest: InlineLoc, l: InlineLoc, r: InlineLoc, negate: bool },
        /// Loose equality specialized for small integers only
        /// (perf 2b8b1efb): non-SMI operands miss before any
        /// side effect, re-executing the whole call generically
        /// so coercions stay correct.
        SmiEq { dest: InlineLoc, l: InlineLoc, r: InlineLoc, negate: bool },
        IncDec { loc: InlineLoc, delta: i32 },
        Neg { dest: InlineLoc, src: InlineLoc },
        BitNot { dest: InlineLoc, src: InlineLoc },
        /// Logical not: primitive truthiness decided inline
        /// (same classification as JumpCond); pointers miss.
        LogNot { dest: InlineLoc, src: InlineLoc },
        /// Computed read `object[key]`: dense-array element
        /// with SMI key inline; every other shape (string
        /// index, getter, hole, coercion) misses before any
        /// side effect, re-executing the whole call.
        GetComputed { dest: InlineLoc, object: InlineLoc, key: InlineLoc },
        Jump { target: usize },
        JumpCond { src: InlineLoc, target: usize, if_true: bool },
        /// Own data property read on `this` (`prop` indexes
        /// InlinePlan::this_prop_names); the entry shape guard
        /// plus a patched displacement per property.
        GetThis { dest: InlineLoc, prop: u32 },
        /// Own data property store on `this`. In straight-line
        /// plans the store is deferred: the value is snapshotted
        /// into a spill slot and written to the heap only at
        /// Ret, so a miss anywhere before Ret (arithmetic,
        /// builtin validation) re-executes the whole call with
        /// the heap untouched. Reads of a deferred property are
        /// rewritten to the snapshot by analysis.
        SetThis { src: InlineLoc, prop: u32, deferred: bool },
        /// Own data property read on an argument object, guarded
        /// by a patched shape/disp pair per distinct property
        /// name (`prop` indexes InlinePlan::arg_prop_names).
        GetArgProp { dest: InlineLoc, arg: u32, prop: u32 },
        /// `arg.length` for string / dense-array arguments
        /// (filter predicate shape); anything else misses.
        GetArgLength { dest: InlineLoc, arg: u32 },
        /// `arg.toUpperCase()`-family no-arg string method,
        /// fused from GetNamedProperty + CallWithReceiver.
        /// Only valid in callback fusion plans: prepare
        /// validates the String.prototype method identity once
        /// per fusion call, and no user code runs between
        /// prepare and the driver loop, so the identity cannot
        /// change mid-loop. Receiver must be a string
        /// primitive; anything else misses (callback not yet
        /// observably run, resume re-executes it generically).
        StringMethod { dest: InlineLoc, arg: u32, op: u32 },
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
        LoadScope { dest: InlineLoc, index: u32, depth: u32 },
        /// Scope load of a private name. Misses if the closure belongs to
        /// another evaluation of the class than the analyzed one, whose name
        /// has these value bits.
        LoadPrivateName { dest: InlineLoc, index: u32, depth: u32, bits: u64 },
        /// Global property load through the callee function's
        /// own cache (helper-validated; miss re-executes).
        LoadGlobal { dest: InlineLoc, cache_index: u32 },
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
            /// 0 = re-enter this plan, 1 = enter the mutual
            /// partner plan (InlinePlan::mutual). The identity
            /// guard checks the callee function against the
            /// target plan's function either way.
            target: u32,
        },
        StoreScope { src: InlineLoc, index: u32, depth: u32 },
        /// Call of a callback argument (`callee_arg` indexes the
        /// plan's own arguments) with the callback body inlined
        /// as InlinePlan::call_arg: the return-continuation
        /// transform. The outer plan continues after the call
        /// (its Ret need not return the callback result); every
        /// miss-capable op is before the call or proven
        /// miss-free after it, and the callback plan keeps its
        /// own misses before its first side effect, so any miss
        /// re-executes the whole outer call generically with
        /// the callback not observably run.
        CallArg {
            dest: InlineLoc,
            callee_arg: u32,
            arg0: InlineLoc,
            arg1: InlineLoc,
            argc: u32,
        },
        CheckTdz { src: InlineLoc },
        Ret { src: InlineLoc },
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
    pub const PLAN_BUILTIN_CHAR_AT: u32 = 29;
    pub const PLAN_BUILTIN_CHAR_AT_NOARG: u32 = 30;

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
        /// A loose comparison is specialized for small integers
        /// only; the plan is read-only (see purity gate).
        pub has_smi_eq: bool,
        pub uses_this: bool,
        pub is_strict: bool,
        /// Body contains a backward jump (callee-internal loop).
        /// Loop plans are observably pure (no stores, builtin
        /// calls, or partial bail): a budget-refill or guard
        /// miss re-executes the whole call generically. Each
        /// backedge charges the segment budget and refills at
        /// a safepoint, like RecursiveCall.
        pub has_loop: bool,
        /// Callback sub-plan for a CallArg instruction,
        /// attached by the bridge from the actual argument
        /// closure seen at recording time. Emission identity-
        /// guards the argument closure's function.
        pub call_arg: Option<std::rc::Rc<InlinePlan>>,
        /// (callee argument index, inner argc) when the body
        /// contains a CallArg awaiting its sub-plan.
        pub call_arg_pending: Option<(u32, u32)>,
        /// Mutual-recursion partner plan: this plan's
        /// RecursiveCall target 1 enters the partner body,
        /// whose target 1 re-enters this plan. Both bodies
        /// are observably pure; any miss unwinds to the
        /// outermost call, which re-executes generically.
        pub mutual: Option<std::rc::Rc<InlinePlan>>,
        /// Site argc the plan was analyzed for, callee local
        /// count, and the bitmask of argument indices the body
        /// writes. Written arguments live in spill shadow slots
        /// (initialized from argv, or undefined for missing
        /// arguments, at plan entry): the caller's argv slots
        /// must stay pristine so a miss can re-execute the
        /// whole call, and fusion driver arg slots must not be
        /// mutated by the callback body.
        pub argc: u32,
        pub num_locals: u32,
        pub arg_shadow_mask: u32,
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
            matches!(
                self,
                Self::Filter | Self::Some | Self::Every | Self::Find | Self::FindIndex
            )
        }
    }

    pub struct FusionPlan {
        pub method: FusionMethod,
        /// BytecodeFunction address of the builtin method closure
        /// seen at recording time (identity guard).
        pub method_function: usize,
        pub callback: std::rc::Rc<InlinePlan>,
        /// Compiled comparator stub (Sort only). Kept alive by
        /// the fusion site; a moving GC recompiles it from the
        /// repaired callback plan, so patched shape guards in
        /// the old stub cannot outlive their shapes.
        pub stub: Option<std::rc::Rc<Code>>,
    }

    /// Repair one raw value-bits word across a moving GC: pointer
    /// values follow their target, everything else is unchanged.
    /// `None` when the target was collected.
    pub fn repair_value_bits(
        bits: u64,
        resolve: &dyn Fn(usize) -> Option<usize>,
    ) -> Option<u64> {
        let value = Value::from_raw_bits(bits);
        if value.is_pointer() {
            resolve(value.as_pointer().as_ptr().addr()).map(|addr| addr as u64)
        } else {
            Some(bits)
        }
    }

    impl InlinePlan {
        /// Rewrite every heap address the plan embeds (callee
        /// function, property-name bits, constant value bits in
        /// instruction locations) to its post-GC location.
        /// Returns false when any target died; the caller then
        /// drops the plan and re-analyzes on next recording.
        /// Exhaustive over InlineInstr so a new variant cannot
        /// silently carry an unrepaired address.
        pub fn repair_for_gc(&mut self, resolve: &dyn Fn(usize) -> Option<usize>) -> bool {
            let Some(function) = resolve(self.function) else {
                return false;
            };
            self.function = function;
            match &mut self.via {
                PlanVia::Direct | PlanVia::Getter => {}
                PlanVia::Call(bits) | PlanVia::Apply { apply: bits, .. } => {
                    let Some(repaired) = repair_value_bits(*bits, resolve) else {
                        return false;
                    };
                    *bits = repaired;
                }
            }
            for name in self
                .this_prop_names
                .iter_mut()
                .chain(self.arg_prop_names.iter_mut())
            {
                let Some(bits) = repair_value_bits(*name, resolve) else {
                    return false;
                };
                *name = bits;
            }
            fn loc(
                loc: &mut InlineLoc,
                resolve: &dyn Fn(usize) -> Option<usize>,
            ) -> bool {
                if let InlineLoc::Const(bits) = loc {
                    match repair_value_bits(*bits as u64, resolve) {
                        Some(repaired) => *bits = repaired as i64,
                        None => return false,
                    }
                }
                true
            }
            for instr in &mut self.instrs {
                let ok = match instr {
                    InlineInstr::Mov { dest, src } => {
                        loc(dest, resolve) && loc(src, resolve)
                    }
                    InlineInstr::Bin { dest, l, r, .. }
                    | InlineInstr::Rel { dest, l, r, .. }
                    | InlineInstr::StrictEq { dest, l, r, .. }
                    | InlineInstr::SmiEq { dest, l, r, .. } => {
                        loc(dest, resolve) && loc(l, resolve) && loc(r, resolve)
                    }
                    InlineInstr::BinImm { dest, l, .. } => {
                        loc(dest, resolve) && loc(l, resolve)
                    }
                    InlineInstr::IncDec { loc: l, .. }
                    | InlineInstr::CheckTdz { src: l }
                    | InlineInstr::Ret { src: l } => loc(l, resolve),
                    InlineInstr::Neg { dest, src }
                    | InlineInstr::BitNot { dest, src }
                    | InlineInstr::LogNot { dest, src } => {
                        loc(dest, resolve) && loc(src, resolve)
                    }
                    InlineInstr::GetComputed { dest, object, key } => {
                        loc(dest, resolve)
                            && loc(object, resolve)
                            && loc(key, resolve)
                    }
                    InlineInstr::JumpCond { src, .. } => loc(src, resolve),
                    InlineInstr::GetThis { dest, .. }
                    | InlineInstr::GetArgProp { dest, .. }
                    | InlineInstr::GetArgLength { dest, .. }
                    | InlineInstr::StringMethod { dest, .. }
                    | InlineInstr::LoadScope { dest, .. }
                    | InlineInstr::LoadGlobal { dest, .. } => loc(dest, resolve),
                    InlineInstr::LoadPrivateName { dest, bits, .. } => {
                        match repair_value_bits(*bits, resolve) {
                            Some(repaired) => *bits = repaired,
                            None => return false,
                        }
                        loc(dest, resolve)
                    }
                    InlineInstr::SetThis { src, .. }
                    | InlineInstr::StoreScope { src, .. } => loc(src, resolve),
                    InlineInstr::BuiltinCall {
                        dest,
                        receiver,
                        arg0,
                        arg1,
                        ..
                    } => {
                        loc(dest, resolve)
                            && loc(receiver, resolve)
                            && loc(arg0, resolve)
                            && loc(arg1, resolve)
                    }
                    InlineInstr::RecursiveCall {
                        dest,
                        callee,
                        arg0,
                        arg1,
                        ..
                    } => {
                        loc(dest, resolve)
                            && loc(callee, resolve)
                            && loc(arg0, resolve)
                            && loc(arg1, resolve)
                    }
                    InlineInstr::CallArg { dest, arg0, arg1, .. } => {
                        loc(dest, resolve)
                            && loc(arg0, resolve)
                            && loc(arg1, resolve)
                    }
                    InlineInstr::Jump { .. } | InlineInstr::Bail => true,
                };
                if !ok {
                    return false;
                }
            }
            if let Some(partner) = &mut self.mutual {
                let repaired = std::rc::Rc::get_mut(partner)
                    .is_some_and(|partner| partner.repair_for_gc(resolve));
                if !repaired {
                    return false;
                }
            }
            if let Some(sub) = &mut self.call_arg {
                let repaired = std::rc::Rc::get_mut(sub)
                    .is_some_and(|sub| sub.repair_for_gc(resolve));
                if !repaired {
                    return false;
                }
            }
            true
        }
    }

    impl FusionPlan {
        /// Like InlinePlan::repair_for_gc, plus the method
        /// identity and a fresh stub compiled from the repaired
        /// callback plan (the old stub embeds pre-GC addresses).
        pub fn repair_for_gc(&mut self, resolve: &dyn Fn(usize) -> Option<usize>) -> bool {
            let Some(method_function) = resolve(self.method_function) else {
                return false;
            };
            self.method_function = method_function;
            let Some(callback) = std::rc::Rc::get_mut(&mut self.callback) else {
                return false;
            };
            if !callback.repair_for_gc(resolve) {
                return false;
            }
            if self.stub.is_some() {
                let stub = if self.method == FusionMethod::Sort {
                    compile_comparator_stub(callback)
                } else {
                    compile_for_each_stub(callback)
                };
                match stub {
                    Some(stub) => self.stub = Some(std::rc::Rc::new(stub)),
                    None => return false,
                }
            }
            true
        }
    }

    /// Compile a comparator InlinePlan as a standalone native
    /// stub: win64 fn(closure, a, b, out) -> u32 (1 = result in
    /// *out, 0 = guard miss, comparator not observably run).
    /// The plan body is pure (scope-store / this-prop excluded
    /// at recording), so a miss can fall back to call_object for
    /// that one comparison. A fake frame on the stack supplies
    /// the plan's closure/argv/receiver/dest slots.
    pub fn compile_comparator_stub(plan: &InlinePlan) -> Option<Code> {
        let mut ops = VecAssembler::<dynasmrt::x64::X64Relocation>::new(0);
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
            0,
            InlineAddr::Frame(32),
            InlineAddr::Frame(0),
            Some(InlineAddr::Frame(24)),
            InlineAddr::Frame(16),
            success,
            &mut patch_sites,
            false,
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
        let mut code = publish_with_frame(code, Prologue::Alloc(56), 0, 0)?;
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
        let mut ops = VecAssembler::<dynasmrt::x64::X64Relocation>::new(0);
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
            0,
            InlineAddr::Frame(40),
            InlineAddr::Frame(0),
            Some(InlineAddr::Frame(32)),
            InlineAddr::Frame(24),
            success,
            &mut patch_sites,
            false,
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
        let mut code = publish_with_frame(code, Prologue::Alloc(64), 0, 0)?;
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
        analyze_inline_mutual(closure, argc, with_receiver, None)
    }

    /// Like analyze_inline, but a plain call to the named
    /// global (name constant bits) or to a scope-loaded callee
    /// becomes a RecursiveCall to the mutual partner plan
    /// (target 1) instead of a partial bail. The bridge pairs
    /// two such plans (callee + caller) after checking both
    /// directions; emission identity-guards every level, so a
    /// wrong pairing only misses.
    pub fn analyze_inline_mutual(
        closure: HeapPtr<super::super::function::ClosureObject>,
        argc: usize,
        with_receiver: bool,
        mutual_name_bits: Option<u64>,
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
            || function.num_registers() > 16
            || argc > 8
        {
            return None;
        }
        let bytes = function.bytecode();
        if bytes.len() > 512 {
            return None;
        }
        let raw: Vec<_> = InstructionIterator::new(bytes).collect();
        // Callee-internal loops get a larger instruction budget.
        // P1 counters: the 25-40 straight-line bucket and
        // registers>8 were ~24% of non-builtin planless dyn;
        // caps raised 24->40 / 40->64 / registers 8->16 (the
        // spill layout is generic in num_locals).
        let has_backward_jump = raw.iter().any(|(instr, pc)| {
            matches!(
                instr.opcode(),
                OpCode::Jump
                    | OpCode::JumpTrue
                    | OpCode::JumpFalse
                    | OpCode::JumpToBooleanTrue
                    | OpCode::JumpToBooleanFalse
            ) && get_jump_offset(function, *instr)
                .is_some_and(|delta| delta < 0 && pc.checked_add_signed(delta).is_some())
        });
        if raw.is_empty() || raw.len() > if has_backward_jump { 64 } else { 40 } {
            return None;
        }
        let pc_to_index: HashMap<usize, usize> =
            raw.iter().enumerate().map(|(i, (_, pc))| (*pc, i)).collect();
        let num_locals = function.num_registers();
        // Argument indices written by the body: reads and
        // writes of those go to spill shadow slots (see
        // InlinePlan::arg_shadow_mask). Spill layout: locals,
        // missing-arg slots (num_locals..+8), arg shadows
        // (num_locals+8..+16), receiver (num_locals+16),
        // deferred snapshots (num_locals+17..+21), recursive
        // VM/result/depth (num_locals+21..+24).
        let written_args: std::cell::RefCell<std::collections::HashSet<u32>> =
            Default::default();
        // Pre-scan written arguments so that every read of an
        // argument the body writes anywhere goes through its
        // shadow slot, including reads scanned before the first
        // write. Such a read used to load the caller's argv
        // directly, which is stale on loop backedges (the write
        // went to the shadow): a loop-bearing plan (ordinary
        // loop plan or fusion callback with an internal loop)
        // whose progress depends on the argument then reads the
        // entry value forever and hangs, with budget refills
        // granting indefinitely. Straight-line plans were
        // unaffected, which is why this surfaced only when
        // GetComputed admitted loop plans over `a[i]` shapes
        // (the typescript hang behind its ordinary-plan
        // restriction). The write test mirrors the fact
        // maintenance below; marking a read-only operand-0
        // (e.g. StoreGlobal's source) is conservative only.
        for (instr, _) in &raw {
            let writes = !matches!(
                instr.opcode(),
                OpCode::CheckTdz
                    | OpCode::Jump
                    | OpCode::JumpTrue
                    | OpCode::JumpFalse
                    | OpCode::JumpToBooleanTrue
                    | OpCode::JumpToBooleanFalse
                    | OpCode::Ret
                    | OpCode::SetNamedProperty
                    | OpCode::StoreToScope
                    | OpCode::WidePrefix
                    | OpCode::ExtraWidePrefix
            );
            if writes && instr.num_operands() > 0 {
                let signed = instr.get_raw_operand_signed(0);
                if (9..17).contains(&signed) {
                    written_args.borrow_mut().insert((signed - 9) as u32);
                }
            }
        }
        let loc = |signed: isize, write: bool| -> Option<InlineLoc> {
            if signed < 0 {
                let index = (-1 - signed) as u32;
                (index < num_locals).then_some(InlineLoc::Spill(index))
            } else if signed >= 9 {
                let index = (signed - 9) as u32;
                if index >= 8 {
                    return None;
                }
                if write {
                    written_args.borrow_mut().insert(index);
                }
                if written_args.borrow().contains(&index) {
                    if (index as usize) < argc {
                        Some(InlineLoc::Spill(num_locals + 8 + index))
                    } else {
                        Some(InlineLoc::Spill(num_locals + index))
                    }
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
        // (num_locals + 17 + prop; num_locals + 16 holds the
        // receiver for multi-this-prop plans).
        // Registers holding a private name, with its value bits.
        let mut private_names: HashMap<isize, u64> = HashMap::new();
        let mut deferred_snapshot = [false; 4];
        let mut arg_prop_names: Vec<u64> = Vec::new();
        let mut uses_scope = false;
        let mut has_scope_store = false;
        let mut uses_this = false;
        let mut partial = false;
        let mut seen_side_effect = false;
        let mut seen_conditional = false;
        let mut seen_ret = false;
        // Scope slots stored earlier in the body: a later TDZ check
        // on a value loaded from one cannot fail.
        let mut stored_scope: Vec<(u32, u32)> = Vec::new();
        let mut last_scope_load: HashMap<(u8, u32), (u32, u32)> = HashMap::new();
        // Locations proven to hold a boolean / number / SMI by
        // an earlier instruction on every path to here (facts
        // clear at jump targets and on rewrite). A proven
        // operand makes the double-capable arithmetic, a
        // boolean conditional jump, and SMI bitwise ops
        // miss-free, so they may follow a side effect (the
        // accumulator-callback shape: acc += x; return x + 1).
        let mut bool_locs: std::collections::HashSet<InlineLoc> = Default::default();
        let mut number_locs: std::collections::HashSet<InlineLoc> = Default::default();
        let mut smi_locs: std::collections::HashSet<InlineLoc> = Default::default();
        let mut seen_loop = false;
        let mut seen_call_arg: Option<(u32, u32)> = None;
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
        let mut has_smi_eq = false;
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
        let mut compiled_regs: HashMap<isize, i64> = HashMap::new();
        // CallWithReceiver indices fused into a preceding
        // StringMethod; emitted as no-ops to keep jump-target
        // indices aligned.
        let mut consumed: std::collections::HashSet<usize> = Default::default();
        let jump_target_indices: std::collections::HashSet<usize> = raw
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
            if jump_target_indices.contains(&index) {
                // Facts are path-sensitive; a join may arrive
                // from a path where they were never proven.
                bool_locs.clear();
                number_locs.clear();
                smi_locs.clear();
            }
            // Proven-operand miss freedom (see fact state above).
            let operand_proven = |set: &std::collections::HashSet<InlineLoc>, n: usize| {
                reg(n, false).is_some_and(|operand| set.contains(&operand))
            };
            let proven_miss_free = match op {
                OpCode::Add
                | OpCode::Sub
                | OpCode::Mul
                | OpCode::Div
                | OpCode::Rem
                | OpCode::LessThan
                | OpCode::LessThanOrEqual
                | OpCode::GreaterThan
                | OpCode::GreaterThanOrEqual => {
                    operand_proven(&number_locs, 1) && operand_proven(&number_locs, 2)
                }
                OpCode::StrictEqual | OpCode::StrictNotEqual => {
                    (operand_proven(&number_locs, 1) && operand_proven(&number_locs, 2))
                        || instr.get_raw_operand_signed(1)
                            == instr.get_raw_operand_signed(2)
                }
                OpCode::AddImm
                | OpCode::SubImm
                | OpCode::MulImm
                | OpCode::DivImm
                | OpCode::RemImm
                | OpCode::Neg => operand_proven(&number_locs, 1),
                OpCode::Inc | OpCode::Dec => operand_proven(&number_locs, 0),
                OpCode::BitAnd | OpCode::BitOr | OpCode::BitXor => {
                    operand_proven(&smi_locs, 1) && operand_proven(&smi_locs, 2)
                }
                OpCode::BitAndImm | OpCode::BitOrImm | OpCode::BitXorImm
                | OpCode::BitNot
                | OpCode::ShiftLeftImm
                | OpCode::ShiftRightArithmeticImm
                | OpCode::ShiftRightLogicalImm => operand_proven(&smi_locs, 1),
                OpCode::ShiftLeft
                | OpCode::ShiftRightArithmetic
                | OpCode::ShiftRightLogical => {
                    operand_proven(&smi_locs, 1) && operand_proven(&smi_locs, 2)
                }
                OpCode::LooseEqual | OpCode::LooseNotEqual => {
                    operand_proven(&smi_locs, 1) && operand_proven(&smi_locs, 2)
                }
                OpCode::LogNot => operand_proven(&bool_locs, 1),
                OpCode::JumpTrue
                | OpCode::JumpFalse
                | OpCode::JumpToBooleanTrue
                | OpCode::JumpToBooleanFalse => operand_proven(&bool_locs, 0),
                // TDZ check on a value loaded from a scope slot
                // this body already stored cannot fail (the
                // CheckTdz arm emits a no-op for it).
                OpCode::CheckTdz => match reg(0, false) {
                    Some(InlineLoc::Spill(slot)) => last_scope_load
                        .get(&(0, slot))
                        .is_some_and(|slot_ref| stored_scope.contains(slot_ref)),
                    _ => false,
                },
                _ => false,
            };
            // Miss-capable operations must precede any side effect,
            // so the helper can re-execute the whole call.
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
                    | OpCode::LogNot
                    | OpCode::GetProperty
                    | OpCode::ShiftLeft
                    | OpCode::ShiftRightArithmetic
                    | OpCode::ShiftRightLogical
                    | OpCode::ShiftLeftImm
                    | OpCode::ShiftRightArithmeticImm
                    | OpCode::ShiftRightLogicalImm
                    | OpCode::ToNumeric
            );
            if miss_capable && seen_side_effect && !proven_miss_free {
                return None;
            }
            // Same rule for the non-arithmetic miss sources: a
            // conditional jump on a pointer, an arg-prop shape
            // guard, a TDZ check, a global load, or a builtin
            // call can all miss to the helper, which re-executes
            // the whole call -- unsound once a scope/this store
            // or a side-effecting builtin has run. (This-prop
            // access is exempt below: the entry shape guard
            // makes it miss-free.) Bail/partial paths already
            // require no side effect anywhere.
            if seen_side_effect
                && !proven_miss_free
                && matches!(
                    op,
                    OpCode::JumpTrue
                        | OpCode::JumpFalse
                        | OpCode::JumpToBooleanTrue
                        | OpCode::JumpToBooleanFalse
                        | OpCode::CheckTdz
                        | OpCode::LoadGlobal
                        | OpCode::LoadGlobalOrUnresolved
                        | OpCode::Call
                        | OpCode::CallWithReceiver
                )
            {
                return None;
            }
            if seen_side_effect
                && op == OpCode::GetNamedProperty
                && instr.get_raw_operand_signed(1) != 8
            {
                return None;
            }
            // After a non-idempotent builtin (push/delete) only
            // miss-free operations may follow: this-prop access
            // is miss-free once the entry shape guard passed
            // (nothing in the plan can change the receiver
            // shape; builtin helpers run no JS), so it is
            // exempt from the GetNamedProperty ban.
            let this_access = matches!(
                op,
                OpCode::GetNamedProperty | OpCode::SetNamedProperty
            ) && instr.get_raw_operand_signed(
                if op == OpCode::GetNamedProperty { 1 } else { 0 },
            ) == 8;
            if seen_nonidempotent
                && !proven_miss_free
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
                // The fused call wrote this register.
                if let Some(dest) = reg(0, true) {
                    bool_locs.remove(&dest);
                    number_locs.remove(&dest);
                    smi_locs.remove(&dest);
                }
                instrs.push(InlineInstr::Mov {
                    dest: InlineLoc::Spill(0),
                    src: InlineLoc::Spill(0),
                });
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
                    let name_bits = function
                        .constant_table_ptr()
                        .map(|table| {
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
                OpCode::CheckTdz | OpCode::Jump | OpCode::JumpTrue
                | OpCode::JumpFalse | OpCode::JumpToBooleanTrue
                | OpCode::JumpToBooleanFalse | OpCode::Ret
                | OpCode::SetNamedProperty | OpCode::StoreToScope
                | OpCode::Call | OpCode::CallWithReceiver => {}
                _ => {
                    if instr.num_operands() > 0 {
                        callee_regs.remove(&instr.get_raw_operand_signed(0));
                    }
                }
            }
            match op {
                OpCode::Mov => instrs.push(InlineInstr::Mov {
                    dest: reg(0, true)?,
                    src: reg(1, false)?,
                }),
                OpCode::LoadImmediate => instrs.push(InlineInstr::Mov {
                    dest: reg(0, true)?,
                    src: InlineLoc::Const(
                        Value::raw_smi(instr.get_raw_operand_signed(1) as i32).as_raw_bits()
                            as i64,
                    ),
                }),
                OpCode::LoadUndefined | OpCode::LoadNull | OpCode::LoadTrue
                | OpCode::LoadFalse => {
                    let value = match op {
                        OpCode::LoadUndefined => Value::undefined(),
                        OpCode::LoadNull => Value::null(),
                        OpCode::LoadTrue => Value::bool(true),
                        _ => Value::bool(false),
                    };
                    let dest = reg(0, true)?;
                    if matches!(op, OpCode::LoadTrue | OpCode::LoadFalse) {
                        bool_locs.insert(dest);
                    }
                    instrs.push(InlineInstr::Mov {
                        dest,
                        src: InlineLoc::Const(value.as_raw_bits() as i64),
                    });
                }
                OpCode::LoadConstant => {
                    let table = function.constant_table_ptr()?;
                    let value = table.get_constant(instr.get_raw_operand_unsigned(1));
                    // String constants embed their bits; plans are
                    // repaired across a moving GC and code
                    // containing them is evicted, so the bits
                    // cannot outlive a moving collection, and an
                    // epoch miss re-executes through the table.
                    if value.is_pointer() && !value.is_string() {
                        return None;
                    }
                    instrs.push(InlineInstr::Mov {
                        dest: reg(0, true)?,
                        src: InlineLoc::Const(value.as_raw_bits() as i64),
                    });
                }
                OpCode::Add | OpCode::Sub | OpCode::Mul | OpCode::Div | OpCode::Rem
                | OpCode::BitAnd | OpCode::BitOr | OpCode::BitXor
                | OpCode::ShiftLeft
                | OpCode::ShiftRightArithmetic
                | OpCode::ShiftRightLogical => {
                    let bin = match op {
                        OpCode::Add => InlineBinOp::Add,
                        OpCode::Sub => InlineBinOp::Sub,
                        OpCode::Mul => InlineBinOp::Mul,
                        OpCode::Div => InlineBinOp::Div,
                        OpCode::Rem => InlineBinOp::Rem,
                        OpCode::BitAnd => InlineBinOp::And,
                        OpCode::BitOr => InlineBinOp::Or,
                        OpCode::BitXor => InlineBinOp::Xor,
                        OpCode::ShiftLeft => InlineBinOp::Shl,
                        OpCode::ShiftRightArithmetic => InlineBinOp::Sar,
                        _ => InlineBinOp::Shr,
                    };
                    instrs.push(InlineInstr::Bin {
                        op: bin,
                        dest: reg(0, true)?,
                        l: reg(1, false)?,
                        r: reg(2, false)?,
                    });
                }
                OpCode::AddImm | OpCode::SubImm | OpCode::MulImm | OpCode::DivImm
                | OpCode::RemImm | OpCode::BitAndImm | OpCode::BitOrImm
                | OpCode::BitXorImm
                | OpCode::ShiftLeftImm
                | OpCode::ShiftRightArithmeticImm
                | OpCode::ShiftRightLogicalImm => {
                    let bin = match op {
                        OpCode::AddImm => InlineBinOp::Add,
                        OpCode::SubImm => InlineBinOp::Sub,
                        OpCode::MulImm => InlineBinOp::Mul,
                        OpCode::DivImm => InlineBinOp::Div,
                        OpCode::RemImm => InlineBinOp::Rem,
                        OpCode::BitAndImm => InlineBinOp::And,
                        OpCode::BitOrImm => InlineBinOp::Or,
                        OpCode::BitXorImm => InlineBinOp::Xor,
                        OpCode::ShiftLeftImm => InlineBinOp::Shl,
                        OpCode::ShiftRightArithmeticImm => InlineBinOp::Sar,
                        _ => InlineBinOp::Shr,
                    };
                    instrs.push(InlineInstr::BinImm {
                        op: bin,
                        dest: reg(0, true)?,
                        l: reg(1, false)?,
                        imm: instr.get_raw_operand_signed(2) as i32,
                    });
                }
                OpCode::LessThan | OpCode::LessThanOrEqual | OpCode::GreaterThan
                | OpCode::GreaterThanOrEqual => {
                    let rel = match op {
                        OpCode::LessThan => InlineRelOp::Lt,
                        OpCode::LessThanOrEqual => InlineRelOp::Le,
                        OpCode::GreaterThan => InlineRelOp::Gt,
                        _ => InlineRelOp::Ge,
                    };
                    let dest = reg(0, true)?;
                    bool_locs.insert(dest);
                    instrs.push(InlineInstr::Rel {
                        op: rel,
                        dest,
                        l: reg(1, false)?,
                        r: reg(2, false)?,
                    });
                }
                OpCode::StrictEqual | OpCode::StrictNotEqual => {
                    let dest = reg(0, true)?;
                    bool_locs.insert(dest);
                    instrs.push(InlineInstr::StrictEq {
                        dest,
                        l: reg(1, false)?,
                        r: reg(2, false)?,
                        negate: op == OpCode::StrictNotEqual,
                    });
                }
                // Short receiver predicates often compare a flag
                // or mask with zero (perf 2b8b1efb). Only after a
                // this-prop read; coercions stay on the ordinary
                // call path via the SMI guard miss.
                OpCode::LooseEqual | OpCode::LooseNotEqual
                    if with_receiver && !this_prop_names.is_empty() =>
                {
                    has_smi_eq = true;
                    let dest = reg(0, true)?;
                    bool_locs.insert(dest);
                    instrs.push(InlineInstr::SmiEq {
                        dest,
                        l: reg(1, false)?,
                        r: reg(2, false)?,
                        negate: op == OpCode::LooseNotEqual,
                    });
                }
                OpCode::Inc | OpCode::Dec => instrs.push(InlineInstr::IncDec {
                    loc: reg(0, true)?,
                    delta: if op == OpCode::Inc { 1 } else { -1 },
                }),
                OpCode::Neg => instrs.push(InlineInstr::Neg {
                    dest: reg(0, true)?,
                    src: reg(1, false)?,
                }),
                OpCode::BitNot => instrs.push(InlineInstr::BitNot {
                    dest: reg(0, true)?,
                    src: reg(1, false)?,
                }),
                OpCode::LogNot => instrs.push(InlineInstr::LogNot {
                    dest: reg(0, true)?,
                    src: reg(1, false)?,
                }),
                OpCode::GetProperty => instrs.push(InlineInstr::GetComputed {
                    dest: reg(0, true)?,
                    object: reg(1, false)?,
                    key: reg(2, false)?,
                }),
                OpCode::Jump
                | OpCode::JumpTrue
                | OpCode::JumpFalse
                | OpCode::JumpToBooleanTrue
                | OpCode::JumpToBooleanFalse => {
                    let delta = get_jump_offset(function, *instr)?;
                    let target_pc = pc.checked_add_signed(delta)?;
                    let target = *pc_to_index.get(&target_pc)?;
                    if target <= index {
                        // Callee-internal loop: emission charges
                        // the segment budget per backedge and
                        // refills at a safepoint; purity is
                        // enforced after the scan.
                        seen_loop = true;
                        seen_conditional = true;
                    }
                    if op == OpCode::Jump {
                        instrs.push(InlineInstr::Jump { target });
                    } else {
                        seen_conditional = true;
                        let src = reg(0, false)?;
                        instrs.push(InlineInstr::JumpCond {
                            src,
                            target,
                            if_true: matches!(
                                op,
                                OpCode::JumpTrue | OpCode::JumpToBooleanTrue
                            ),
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
                                src: InlineLoc::Spill(num_locals + 17 + prop as u32),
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
                    let builtin_candidate: Option<(u32, usize)> =
                        if op == OpCode::GetNamedProperty && pending_builtin.is_none() {
                            let name_op = name
                                .as_string()
                                .as_flat_if_available()
                                .and_then(|flat| {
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
                                        ("charAt", PLAN_BUILTIN_CHAR_AT),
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
                                || (object_signed >= 9
                                    && (object_signed - 9) < argc as isize)
                                || (object_signed == 8 && with_receiver);
                            let method_signed = instr.get_raw_operand_signed(0);
                            // Push provenance: receiver is `this` or
                            // a loc last written by GetThis / a
                            // deferred snapshot move (the
                            // this.history.push shape).
                            let push_ok = defer_this_stores
                                && (object_signed == 8
                                    || loc(object_signed, false).is_some_and(
                                        |receiver_loc| {
                                            let mut target = receiver_loc;
                                            for _ in 0..4 {
                                                let writer =
                                                    instrs.iter().rev().find(|instr| {
                                                        match instr {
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
                                                            InlineInstr::IncDec { loc, .. } => {
                                                                *loc == target
                                                            }
                                                            _ => false,
                                                        }
                                                    });
                                                match writer {
                                                    Some(InlineInstr::GetThis { .. }) => {
                                                        return true;
                                                    }
                                                    Some(InlineInstr::Mov { src, .. }) => {
                                                        if let InlineLoc::Spill(slot) = src
                                                            && *slot >= num_locals + 17
                                                            && *slot < num_locals + 21
                                                        {
                                                            return true;
                                                        }
                                                        target = *src;
                                                    }
                                                    _ => return false,
                                                }
                                            }
                                            false
                                        },
                                    ));
                            match name_op {
                                Some(name_op)
                                    if receiver_ok
                                        && method_signed != object_signed
                                        && (name_op != PLAN_BUILTIN_PUSH || push_ok)
                                        && (matches!(
                                            name_op,
                                            PLAN_BUILTIN_TEST | PLAN_BUILTIN_EXEC
                                        ) || !compiled_regs
                                            .contains_key(&object_signed)) =>
                                {
                                    let mut found = None;
                                    for j in index + 1
                                        ..usize::min(index + 9, raw.len())
                                    {
                                        if jump_target_indices.contains(&j) {
                                            break;
                                        }
                                        let (next, _) = &raw[j];
                                        if next.opcode()
                                            == OpCode::CallWithReceiver
                                        {
                                            let call_argc =
                                                next.get_raw_operand_unsigned(4);
                                            let argc_ok = match name_op {
                                                PLAN_BUILTIN_JOIN
                                                | PLAN_BUILTIN_CHAR_AT
                                                | PLAN_BUILTIN_TO_FIXED
                                                | PLAN_BUILTIN_TO_STRING => {
                                                    call_argc <= 1
                                                }
                                                PLAN_BUILTIN_SPLIT => {
                                                    call_argc <= 2
                                                }
                                                PLAN_BUILTIN_REPLACE
                                                | PLAN_BUILTIN_REPLACE_ALL
                                                | PLAN_BUILTIN_MAP_SET => {
                                                    call_argc == 2
                                                }
                                                PLAN_BUILTIN_POP => {
                                                    call_argc == 0
                                                }
                                                _ => call_argc == 1,
                                            };
                                            if argc_ok
                                                && next.get_raw_operand_signed(1)
                                                    == method_signed
                                                && next.get_raw_operand_signed(2)
                                                    == object_signed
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
                                            OpCode::GetNamedProperty
                                                | OpCode::SetNamedProperty
                                        ) && next.get_raw_operand_signed(
                                            if next.opcode()
                                                == OpCode::GetNamedProperty
                                            {
                                                1
                                            } else {
                                                0
                                            },
                                        ) == 8;
                                        let allowed = this_setup || matches!(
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
                                            let dest_signed =
                                                next.get_raw_operand_signed(0);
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
                                                next.get_raw_operand_signed(1)
                                                    == method_signed
                                                    || (next.opcode()
                                                        == OpCode::CheckTdz
                                                        && next
                                                            .get_raw_operand_signed(0)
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
                                                next.get_raw_operand_signed(1)
                                                    == method_signed
                                                    || next
                                                        .get_raw_operand_signed(2)
                                                        == method_signed
                                            }
                                            OpCode::SetNamedProperty => {
                                                next.get_raw_operand_signed(2)
                                                    == method_signed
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
                                    src: InlineLoc::Spill(num_locals + 17 + prop),
                                });
                            } else {
                                instrs.push(InlineInstr::GetThis {
                                    dest: reg(0, true)?,
                                    prop,
                                });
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
                        instrs.push(InlineInstr::GetArgLength {
                            dest: reg(0, true)?,
                            arg,
                        });
                    } else if op == OpCode::GetNamedProperty
                        && object_signed >= 9
                        && !seen_side_effect
                        && raw.get(index + 1).is_some_and(|(next, _)| {
                            next.opcode() == OpCode::CallWithReceiver
                                && next.get_raw_operand_signed(1)
                                    == instr.get_raw_operand_signed(0)
                                && next.get_raw_operand_signed(2) == object_signed
                                && next.get_raw_operand_unsigned(4) == 0
                        })
                        && string_methods == 0
                        && !jump_target_indices.contains(&(index + 1))
                        && name.as_string().as_flat_if_available().and_then(|flat| {
                            [
                                "toUpperCase",
                                "toLowerCase",
                                "trim",
                                "trimStart",
                                "trimEnd",
                            ]
                            .iter()
                            .position(|method| flat.eq_str(method))
                        }).is_some()
                    {
                        let arg = (object_signed - 9) as u32;
                        if arg as usize >= argc {
                            return None;
                        }
                        let flat = name.as_string().as_flat_if_available().unwrap();
                        let method_op = [
                            "toUpperCase",
                            "toLowerCase",
                            "trim",
                            "trimStart",
                            "trimEnd",
                        ]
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
                        instrs.push(InlineInstr::GetArgProp {
                            dest: reg(0, true)?,
                            arg,
                            prop,
                        });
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
                    let value =
                        table.get_constant(instr.get_raw_operand_unsigned(1));
                    if !value.is_pointer() {
                        return None;
                    }
                    compiled_regs.insert(
                        instr.get_raw_operand_signed(0),
                        value.as_raw_bits() as i64,
                    );
                    instrs.push(InlineInstr::Mov {
                        dest: InlineLoc::Spill(0),
                        src: InlineLoc::Spill(0),
                    });
                }
                OpCode::CallWithReceiver => {
                    let Some(pending) = pending_builtin.take() else {
                        return None;
                    };
                    if pending.call_index != index
                        || instr.get_raw_operand_signed(1) != pending.method_signed
                        || instr.get_raw_operand_signed(2)
                            != pending.receiver_signed
                    {
                        return None;
                    }
                    let call_argc = instr.get_raw_operand_unsigned(4);
                    let argv_signed = instr.get_raw_operand_signed(3);
                    let arg_loc = |i: usize| -> Option<InlineLoc> {
                        if i >= call_argc {
                            return Some(InlineLoc::Const(
                                Value::undefined().as_raw_bits() as i64,
                            ));
                        }
                        loc(argv_signed - i as isize, false)
                    };
                    let dest = reg(0, true)?;
                    if !matches!(dest, InlineLoc::Spill(_) | InlineLoc::Arg(_)) {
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
                        (PLAN_BUILTIN_CHAR_AT, 0) => PLAN_BUILTIN_CHAR_AT_NOARG,
                        (PLAN_BUILTIN_SPLIT, 2) => PLAN_BUILTIN_SPLIT_LIMIT,
                        (name_op, _) => name_op,
                    };
                    // Compiled-regexp literal operand conversion.
                    let arg0_signed = argv_signed;
                    if call_argc >= 1
                        && let Some(&compiled) = compiled_regs.get(&arg0_signed)
                    {
                        builtin_op = match builtin_op {
                            PLAN_BUILTIN_REPLACE => {
                                PLAN_BUILTIN_REPLACE_COMPILED
                            }
                            PLAN_BUILTIN_REPLACE_ALL => {
                                PLAN_BUILTIN_REPLACE_ALL_COMPILED
                            }
                            PLAN_BUILTIN_SEARCH => PLAN_BUILTIN_SEARCH_COMPILED,
                            PLAN_BUILTIN_MATCH => PLAN_BUILTIN_MATCH_COMPILED,
                            _ => return None,
                        };
                        arg0 = InlineLoc::Const(compiled);
                    }
                    let receiver = if let Some(&compiled) =
                        compiled_regs.get(&pending.receiver_signed)
                    {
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
                    let cache_index =
                        u32::try_from(instr.get_raw_operand_unsigned(2)).ok()?;
                    instrs.push(InlineInstr::LoadGlobal {
                        dest: reg(0, true)?,
                        cache_index,
                    });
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
                    // Callback-argument call candidate: the
                    // callee is one of this plan's arguments;
                    // the bridge attaches the callback body as
                    // a sub-plan (return-continuation transform).
                    // No side effect may precede it, and marking
                    // it as one makes the continuation miss-free
                    // under the usual rules.
                    if callee_signed >= 9
                        && (callee_signed - 9) < argc as isize
                        && call_argc <= 2
                        && pending_builtin.is_none()
                        && !seen_side_effect
                        && !seen_nonidempotent
                        && seen_call_arg.is_none()
                        && !seen_recursive
                    {
                        let argv_signed = instr.get_raw_operand_signed(2);
                        let arg_loc = |i: usize| -> Option<InlineLoc> {
                            if i >= call_argc {
                                return Some(InlineLoc::Const(
                                    Value::undefined().as_raw_bits() as i64,
                                ));
                            }
                            loc(argv_signed - i as isize, false)
                        };
                        let dest = reg(0, true);
                        let (arg0, arg1) = (arg_loc(0), arg_loc(1));
                        let (Some(dest), Some(arg0), Some(arg1)) = (dest, arg0, arg1)
                        else {
                            return None;
                        };
                        if !matches!(dest, InlineLoc::Spill(_) | InlineLoc::Arg(_)) {
                            return None;
                        }
                        bool_locs.remove(&dest);
                        number_locs.remove(&dest);
                        smi_locs.remove(&dest);
                        seen_call_arg =
                            Some(((callee_signed - 9) as u32, call_argc as u32));
                        seen_side_effect = true;
                        instrs.push(InlineInstr::CallArg {
                            dest,
                            callee_arg: (callee_signed - 9) as u32,
                            arg0,
                            arg1,
                            argc: call_argc as u32,
                        });
                        continue;
                    }
                    // Recursive target: 0 = this function
                    // (Func provenance, own global name, or a
                    // scope load outside mutual analysis),
                    // 1 = mutual partner (partner global name,
                    // or a scope load in mutual analysis -- the
                    // emission identity guard decides).
                    let name_eq = |bits: u64, other_bits: u64| -> bool {
                        let (a, b) = (
                            Value::from_raw_bits(bits),
                            Value::from_raw_bits(other_bits),
                        );
                        a.is_string()
                            && b.is_string()
                            && a.as_string()
                                .as_flat_if_available()
                                .zip(b.as_string().as_flat_if_available())
                                .is_some_and(|(a, b)| {
                                    a.len() == b.len()
                                        && (0..a.len())
                                            .all(|i| a.code_unit_at(i) == b.code_unit_at(i))
                                })
                    };
                    let recursive_target: Option<u32> = if callee_signed == 6 {
                        Some(0)
                    } else {
                        match callee_regs.get(&callee_signed) {
                            Some(None) => {
                                Some(if mutual_name_bits.is_some() { 1 } else { 0 })
                            }
                            Some(Some(bits)) => {
                                let own = function.name_ptr().is_some_and(|fname| {
                                    name_eq(*bits, fname.as_ptr().addr() as u64)
                                });
                                if own {
                                    Some(0)
                                } else if mutual_name_bits
                                    .is_some_and(|partner| name_eq(*bits, partner))
                                {
                                    Some(1)
                                } else {
                                    None
                                }
                            }
                            None => None,
                        }
                    };
                    if pending_builtin.is_some()
                        || with_receiver
                        || seen_side_effect
                        || seen_nonidempotent
                        || call_argc != argc
                        || call_argc > 2
                        || recursive_target.is_none()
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
                            return Some(InlineLoc::Const(
                                Value::undefined().as_raw_bits() as i64,
                            ));
                        }
                        loc(argv_signed - i as isize, false)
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
                    if !matches!(dest, InlineLoc::Spill(_) | InlineLoc::Arg(_)) {
                        return None;
                    }
                    seen_recursive = true;
                    instrs.push(InlineInstr::RecursiveCall {
                        dest,
                        callee,
                        arg0,
                        arg1,
                        argc: call_argc as u32,
                        target: recursive_target.unwrap(),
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
            // Fact maintenance: a successful arithmetic op
            // proves its operands and result numeric (the
            // double path misses on non-numbers, including
            // strings for Add); bitwise proves SMI; relational
            // proves boolean. Any other write clears the
            // destination's facts; Mov propagates them.
            {
                let writes = !matches!(
                    op,
                    OpCode::CheckTdz
                        | OpCode::Jump
                        | OpCode::JumpTrue
                        | OpCode::JumpFalse
                        | OpCode::JumpToBooleanTrue
                        | OpCode::JumpToBooleanFalse
                        | OpCode::Ret
                        | OpCode::SetNamedProperty
                        | OpCode::StoreToScope
                        | OpCode::WidePrefix
                        | OpCode::ExtraWidePrefix
                );
                if writes && let Some(dest) = reg(0, true) {
                    let (was_bool, was_number, was_smi) = if op == OpCode::Mov {
                        match reg(1, false) {
                            Some(src) => (
                                bool_locs.contains(&src),
                                number_locs.contains(&src),
                                smi_locs.contains(&src),
                            ),
                            None => (false, false, false),
                        }
                    } else {
                        (false, false, false)
                    };
                    bool_locs.remove(&dest);
                    number_locs.remove(&dest);
                    smi_locs.remove(&dest);
                    if was_bool {
                        bool_locs.insert(dest);
                    }
                    if was_number {
                        number_locs.insert(dest);
                    }
                    if was_smi {
                        smi_locs.insert(dest);
                    }
                    // An operand that is also the destination now holds the
                    // result, so what was proven about it no longer applies.
                    match op {
                        OpCode::Add
                        | OpCode::Sub
                        | OpCode::Mul
                        | OpCode::Div
                        | OpCode::Rem
                        | OpCode::LessThan
                        | OpCode::LessThanOrEqual
                        | OpCode::GreaterThan
                        | OpCode::GreaterThanOrEqual => {
                            for n in [1, 2] {
                                if let Some(operand) = reg(n, false)
                                    && operand != dest
                                {
                                    number_locs.insert(operand);
                                }
                            }
                            if matches!(
                                op,
                                OpCode::LessThan
                                    | OpCode::LessThanOrEqual
                                    | OpCode::GreaterThan
                                    | OpCode::GreaterThanOrEqual
                            ) {
                                bool_locs.insert(dest);
                            } else {
                                number_locs.insert(dest);
                            }
                        }
                        OpCode::AddImm
                        | OpCode::SubImm
                        | OpCode::MulImm
                        | OpCode::DivImm
                        | OpCode::RemImm
                        | OpCode::Neg => {
                            if let Some(operand) = reg(1, false)
                                && operand != dest
                            {
                                number_locs.insert(operand);
                            }
                            number_locs.insert(dest);
                        }
                        OpCode::Inc | OpCode::Dec => {
                            number_locs.insert(dest);
                        }
                        OpCode::ShiftLeft
                        | OpCode::ShiftRightArithmetic
                        | OpCode::ShiftRightLogical => {
                            for n in [1, 2] {
                                if let Some(operand) = reg(n, false)
                                    && operand != dest
                                {
                                    smi_locs.insert(operand);
                                    number_locs.insert(operand);
                                }
                            }
                            // Shr can exceed i32: number, not SMI.
                            if op != OpCode::ShiftRightLogical {
                                smi_locs.insert(dest);
                            }
                            number_locs.insert(dest);
                        }
                        OpCode::LogNot => {
                            bool_locs.insert(dest);
                        }
                        OpCode::BitAnd
                        | OpCode::BitOr
                        | OpCode::BitXor => {
                            for n in [1, 2] {
                                if let Some(operand) = reg(n, false)
                                    && operand != dest
                                {
                                    smi_locs.insert(operand);
                                    number_locs.insert(operand);
                                }
                            }
                            smi_locs.insert(dest);
                            number_locs.insert(dest);
                        }
                        OpCode::ShiftLeftImm
                        | OpCode::ShiftRightArithmeticImm
                        | OpCode::ShiftRightLogicalImm => {
                            if let Some(operand) = reg(1, false)
                                && operand != dest
                            {
                                smi_locs.insert(operand);
                                number_locs.insert(operand);
                            }
                            if op != OpCode::ShiftRightLogicalImm {
                                smi_locs.insert(dest);
                            }
                            number_locs.insert(dest);
                        }
                        OpCode::BitAndImm
                        | OpCode::BitOrImm
                        | OpCode::BitXorImm
                        | OpCode::BitNot => {
                            if let Some(operand) = reg(1, false)
                                && operand != dest
                            {
                                smi_locs.insert(operand);
                                number_locs.insert(operand);
                            }
                            smi_locs.insert(dest);
                            number_locs.insert(dest);
                        }
                        OpCode::StrictEqual
                        | OpCode::StrictNotEqual
                        | OpCode::LooseEqual
                        | OpCode::LooseNotEqual => {
                            bool_locs.insert(dest);
                        }
                        OpCode::LoadImmediate => {
                            smi_locs.insert(dest);
                            number_locs.insert(dest);
                        }
                        OpCode::LoadConstant => {
                            if let Some(table) = function.constant_table_ptr() {
                                let value =
                                    table.get_constant(instr.get_raw_operand_unsigned(1));
                                if value.is_number() {
                                    number_locs.insert(dest);
                                    if value.is_smi() {
                                        smi_locs.insert(dest);
                                    }
                                }
                            }
                        }
                        OpCode::GetNamedProperty => {
                            // arg.length result is a SMI.
                            if matches!(
                                instrs.last(),
                                Some(InlineInstr::GetArgLength { .. })
                            ) {
                                smi_locs.insert(dest);
                                number_locs.insert(dest);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        if !seen_ret || (partial && seen_side_effect) || pending_builtin.is_some() {
            return None;
        }
        // Speculative loose comparisons stay confined to
        // read-only methods: a non-SMI operand must be able to
        // restart the entire call (perf 2b8b1efb, plus the
        // integrated-only CallArg exclusion).
        if has_smi_eq
            && (seen_side_effect
                || this_prop_set_mask != 0
                || has_builtin_call
                || string_methods != 0
                || partial
                || has_scope_store
                || seen_call_arg.is_some())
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
        // Loop plans re-execute the whole call on any miss
        // (guard or budget-refill epoch), so the body must be
        // observably pure, like recursive plans. Scope loads
        // and arg-prop reads are pure behind their guards.
        if seen_loop
            && (partial
                || seen_side_effect
                || has_scope_store
                || has_builtin_call
                || string_methods != 0
                || !this_prop_names.is_empty()
                || seen_recursive
                || seen_call_arg.is_some())
        {
            return None;
        }
        // CallArg plans: the callback sub-plan is attached by
        // the bridge; without it the plan cannot emit. Partial
        // bail and recursion/loop combinations stay out (the
        // continuation must be miss-free after the call, which
        // the side-effect rules already enforce).
        if seen_call_arg.is_some()
            && (partial
                || seen_recursive
                || seen_loop
                || !this_prop_names.is_empty())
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
        let uses_this = uses_this
            || instrs.iter().any(|instr| match instr {
                InlineInstr::GetThis { .. } | InlineInstr::SetThis { .. } => true,
                InlineInstr::Mov { src, .. } => *src == InlineLoc::This,
                InlineInstr::Bin { l, r, .. }
                | InlineInstr::Rel { l, r, .. }
                | InlineInstr::StrictEq { l, r, .. }
                | InlineInstr::SmiEq { l, r, .. } => {
                    *l == InlineLoc::This || *r == InlineLoc::This
                }
                InlineInstr::BinImm { l, .. } => *l == InlineLoc::This,
                InlineInstr::Neg { src, .. }
                | InlineInstr::BitNot { src, .. }
                | InlineInstr::LogNot { src, .. } => *src == InlineLoc::This,
                InlineInstr::GetComputed { object, key, .. } => {
                    *object == InlineLoc::This || *key == InlineLoc::This
                }
                InlineInstr::JumpCond { src, .. } | InlineInstr::CheckTdz { src } => {
                    *src == InlineLoc::This
                }
                InlineInstr::Ret { src } => *src == InlineLoc::This,
                InlineInstr::StoreScope { src, .. } => *src == InlineLoc::This,
                InlineInstr::BuiltinCall { receiver, arg0, arg1, .. } => {
                    *receiver == InlineLoc::This
                        || *arg0 == InlineLoc::This
                        || *arg1 == InlineLoc::This
                }
                _ => false,
            });
        Some(InlinePlan {
            via: PlanVia::Direct,
            function: closure.function_ptr().as_ptr().addr(),
            instrs,
            num_spill: num_locals + 21 + if seen_recursive { 3 } else { 0 },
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
            has_loop: seen_loop,
            call_arg: None,
            call_arg_pending: seen_call_arg,
            mutual: None,
            argc: argc as u32,
            num_locals,
            arg_shadow_mask: written_args
                .borrow()
                .iter()
                .fold(0u32, |mask, index| mask | (1 << index)),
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
        patch_key: usize,
        dest_off: InlineAddr,
        function_off: InlineAddr,
        receiver_off: Option<InlineAddr>,
        argv_off: InlineAddr,
        successor: dynasmrt::DynamicLabel,
        patch_sites: &mut Vec<(usize, u32, u32, u32, u32, u32)>,
        pinned: bool,
        state_off: Option<i32>,
    ) {
        // Recursive plans re-enter natively through a marker
        // stack protocol (see emit_plan_body): the outermost
        // entry pushes a zero marker; each recursive/mutual
        // call pushes its return address there. Mutual plans
        // emit both bodies behind their own entry labels; the
        // partner body is reachable only through a target-1
        // RecursiveCall.
        let after_label = ops.new_dynamic_label();
        if plan.has_recursive_call
            && (!pinned
                || matches!(dest_off, InlineAddr::Stack(_))
                || matches!(argv_off, InlineAddr::Stack(_))
                || matches!(function_off, InlineAddr::Stack(_)))
        {
            // No segment budget/refill contract (stub/fusion
            // drivers exclude recursive plans at recording;
            // this is the defensive path).
            dynasm!(ops ; jmp =>after_label);
            dynasm!(ops ; =>after_label);
            return;
        }
        let entry_self = ops.new_dynamic_label();
        let entry_other = ops.new_dynamic_label();
        if plan.has_recursive_call {
            dynasm!(ops
                ; sub rsp, 16
                ; mov QWORD [rsp], BYTE 0
                ; =>entry_self);
        }
        emit_plan_body(
            ops,
            plan,
            pc,
            patch_key,
            dest_off,
            function_off,
            receiver_off,
            argv_off,
            successor,
            after_label,
            entry_self,
            entry_other,
            plan.mutual.as_ref().map(|partner| partner.function),
            plan.mutual.as_ref().map_or(0, |partner| partner.instrs.len()),
            patch_sites,
            pinned,
            state_off,
        );
        if let Some(partner) = &plan.mutual {
            dynasm!(ops ; jmp =>after_label ; =>entry_other);
            emit_plan_body(
                ops,
                partner,
                pc,
                patch_key,
                dest_off,
                function_off,
                receiver_off,
                argv_off,
                successor,
                after_label,
                entry_other,
                entry_self,
                Some(plan.function),
                plan.instrs.len(),
                patch_sites,
                pinned,
                state_off,
            );
        }
        dynasm!(ops ; =>after_label);
    }

    /// One plan body behind its entry label. `fallthrough` is
    /// where an outermost miss lands (ordinary call emission);
    /// `entry_other`/`other_function`/`other_len` describe the
    /// mutual partner for target-1 RecursiveCalls.
    #[allow(clippy::too_many_arguments)]
    fn emit_plan_body(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        plan: &InlinePlan,
        pc: usize,
        // Patch-site key base: pc plus (plan index << 48) at
        // polymorphic sites, so each plan's shape/disp guards
        // patch independently. Helper calls still use `pc`.
        patch_key: usize,
        dest_off: InlineAddr,
        function_off: InlineAddr,
        receiver_off: Option<InlineAddr>,
        argv_off: InlineAddr,
        successor: dynasmrt::DynamicLabel,
        fallthrough: dynasmrt::DynamicLabel,
        entry_self: dynasmrt::DynamicLabel,
        entry_other: dynasmrt::DynamicLabel,
        other_function: Option<usize>,
        other_len: usize,
        patch_sites: &mut Vec<(usize, u32, u32, u32, u32, u32)>,
        // Whether the pinned registers (RBX/R12/R13/R14) hold
        // this activation's frame/VM/result/budget, as in a
        // helper-tier body. False in the standalone stubs,
        // where string-method plans are rejected at recording
        // and helper-needing plan instructions miss.
        pinned: bool,
        // Offset from RSP at plan entry to the fusion driver
        // state (result/acc at +0, thisArg at +56), rooted by
        // the StringMethod helper across its allocation.
        state_off: Option<i32>,
    ) {
        let tag = Value::raw_smi(0).as_raw_bits() as i64;
        let smi_tag = (Value::raw_smi(0).as_raw_bits() >> 48) as i32;
        let bool_tag = Value::bool(false).as_raw_bits() as i64;
        let empty_tag = (Value::empty().as_raw_bits() >> 48) as i32;
        let spill = ((plan.num_spill * 8 + 15) / 16 * 16) as i32;
        let miss = ops.new_dynamic_label();
        let labels: Vec<_> = plan.instrs.iter().map(|_| ops.new_dynamic_label()).collect();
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
        let (frame_lo, frame_hi) = if recursive {
            match (dest_off, argv_off, function_off) {
                (
                    InlineAddr::Frame(dest),
                    InlineAddr::Frame(argv),
                    InlineAddr::Frame(function),
                ) => {
                    let lo = function.min(argv - 8).min(dest);
                    let hi = (function + 8).max(argv + 8).max(dest + 8);
                    (lo, hi)
                }
                _ => (0, 0),
            }
        } else {
            (0, 0)
        };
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
            ; mov r10, QWORD function
            ; cmp r9, r10 ; jne =>miss);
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
        // Initialize written-argument shadow slots from argv
        // (undefined for missing arguments) so body writes
        // never touch the caller's argv / driver arg slots.
        for index in 0..8u32 {
            if plan.arg_shadow_mask & (1 << index) == 0 {
                continue;
            }
            let shadow = ((plan.num_locals
                + if index < plan.argc { 8 } else { 0 }
                + index)
                * 8) as i32;
            if index < plan.argc {
                match argv_off {
                    InlineAddr::Frame(base) => {
                        let off = base - (index * 8) as i32;
                        dynasm!(ops ; mov rax, QWORD [rcx+off]
                            ; mov QWORD [rsp+shadow], rax);
                    }
                    InlineAddr::Stack(base) => {
                        let off = base + (index * 8) as i32;
                        dynasm!(ops ; mov rax, QWORD [rsp+off]
                            ; mov QWORD [rsp+shadow], rax);
                    }
                }
            } else {
                let undefined_bits = Value::undefined().as_raw_bits() as i64;
                dynasm!(ops ; mov rax, QWORD undefined_bits
                    ; mov QWORD [rsp+shadow], rax);
            }
        }
        let vm_slot = ((plan.num_spill - 3) * 8) as i32;
        let result_slot = ((plan.num_spill - 2) * 8) as i32;
        let depth_slot = ((plan.num_spill - 1) * 8) as i32;
        if recursive {
            let inner = ops.new_dynamic_label();
            let done = ops.new_dynamic_label();
            dynasm!(ops
                ; cmp QWORD [rsp+spill], BYTE 0
                ; jne =>inner
                ; mov QWORD [rsp+vm_slot], r12
                ; mov QWORD [rsp+result_slot], r13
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
        let receiver_slot =
            ((plan.num_spill - if recursive { 8 } else { 5 }) * 8) as i32;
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
            patch_sites.push((patch_key, shape_off, 0, 0, 0, 0));
        }
        macro_rules! load_loc {
            ($loc:expr, $reg:ident) => {
                match $loc {
                    InlineLoc::Spill(slot) => {
                        let off = (slot * 8) as i32;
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
                    InlineLoc::Func => {
                        match function_off {
                            InlineAddr::Frame(off) => {
                                dynasm!(ops ; mov $reg, QWORD [rcx+off])
                            }
                            InlineAddr::Stack(off) => {
                                dynasm!(ops ; mov $reg, QWORD [rsp+off])
                            }
                        }
                    }
                    InlineLoc::Const(bits) => {
                        dynasm!(ops ; mov $reg, QWORD bits);
                    }
                }
            };
        }
        // Load an argument by index, through its shadow slot
        // when the body writes that argument.
        macro_rules! load_arg {
            ($index:expr, $reg:ident) => {{
                if plan.arg_shadow_mask & (1 << $index) != 0 {
                    let off = ((plan.num_locals + 8 + $index) * 8) as i32;
                    dynasm!(ops ; mov $reg, QWORD [rsp+off]);
                } else {
                    load_loc!(InlineLoc::Arg($index), $reg);
                }
            }};
        }
        macro_rules! store_loc {
            ($loc:expr, $reg:ident) => {
                match $loc {
                    InlineLoc::Spill(slot) => {
                        let off = (slot * 8) as i32;
                        dynasm!(ops ; mov QWORD [rsp+off], $reg);
                    }
                    InlineLoc::Arg(index) => match argv_off {
                        InlineAddr::Frame(base) => {
                            let off = base - (index * 8) as i32;
                            dynasm!(ops ; mov QWORD [rcx+off], $reg);
                        }
                        InlineAddr::Stack(base) => {
                            let off = base + (index * 8) as i32;
                            dynasm!(ops ; mov QWORD [rsp+off], $reg);
                        }
                    },
                    _ => unreachable!("inline dest must be spill or arg"),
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
        let mut known_double: std::collections::HashSet<InlineLoc> = Default::default();
        // Deferred this-store properties snapshotted so far in
        // emission order; written back at Ret.
        let mut deferred_props: Vec<u32> = Vec::new();
        let jump_targets: std::collections::HashSet<usize> = plan
            .instrs
            .iter()
            .filter_map(|instr| match instr {
                InlineInstr::Jump { target } | InlineInstr::JumpCond { target, .. } => {
                    Some(*target)
                }
                _ => None,
            })
            .collect();
        // Backedge budget charge + safepoint refill for loop
        // plans, mirroring RecursiveCall: EDX is the segment
        // budget; exhaustion refills through the helper, whose
        // epoch/GC miss re-executes the pure call generically.
        macro_rules! backedge_charge {
            ($entry:expr, $target:expr, $index:expr) => {{
                let charge = (($index - $target + 1).max(4)) as i32;
                let check = ops.new_dynamic_label();
                let refill = ops.new_dynamic_label();
                dynasm!(ops ; =>$entry);
                if !pinned {
                    dynasm!(ops ; jmp =>miss);
                } else {
                    dynasm!(ops
                        ; =>check
                        ; cmp edx, charge + 16 ; jl =>refill
                        ; sub edx, charge
                        ; jmp =>labels[$target]
                        ; =>refill);
                    let refill_helper =
                        jit_bridge::jit_recursive_refill as *const () as i64;
                    let helper_remaining =
                        jit_bridge::helper_remaining_offset();
                    dynasm!(ops
                        ; sub rsp, 64
                        ; mov QWORD [rsp+32], rcx
                        ; mov DWORD [rsp+40], edx
                        ; mov QWORD [rsp+48], r11
                        ; mov eax, edx
                        ; test eax, eax ; jns >refill_rem
                        ; xor eax, eax
                        ; refill_rem:
                        ; mov rcx, r12
                        ; mov edx, pc as i32
                        ; mov r8, r13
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
                        ; jmp =>check);
                }
            }};
        }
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
                | InlineInstr::LogNot { dest, .. }
                | InlineInstr::GetComputed { dest, .. }
                | InlineInstr::GetThis { dest, .. }
                | InlineInstr::GetArgProp { dest, .. }
                | InlineInstr::GetArgLength { dest, .. }
                | InlineInstr::StringMethod { dest, .. }
                | InlineInstr::BuiltinCall { dest, .. }
                | InlineInstr::LoadGlobal { dest, .. }
                | InlineInstr::RecursiveCall { dest, .. }
                | InlineInstr::CallArg { dest, .. }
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
                        InlineInstr::BinImm { l, .. } => {
                            l == dest && known_double.contains(&l)
                        }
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
                    if matches!(op, InlineBinOp::Add | InlineBinOp::Sub | InlineBinOp::Mul | InlineBinOp::Rem)
                        && (l_known || r_known)
                    {
                        if l_known { load_known_double!(l, xmm0); } else { load_num_loc!(l, xmm0); }
                        if r_known { load_known_double!(r, xmm1); } else { load_num_loc!(r, xmm1); }
                        match op {
                            InlineBinOp::Add => dynasm!(ops ; addsd xmm0, xmm1),
                            InlineBinOp::Sub => dynasm!(ops ; subsd xmm0, xmm1),
                            InlineBinOp::Mul => dynasm!(ops ; mulsd xmm0, xmm1),
                            InlineBinOp::Rem => rem_xmm!(),
                            _ => unreachable!(),
                        }
                        store_delayed!(dest);
                        known_double.insert(dest);
                    } else { match op {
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
                        InlineBinOp::Shl | InlineBinOp::Sar | InlineBinOp::Shr => {
                            // SMI operands only (miss otherwise);
                            // count masked to 5 bits by hardware.
                            // RCX holds the frame: save/restore
                            // around the CL shift. Delayed-double
                            // bits can alias the SMI tag, so a
                            // known-double operand misses outright.
                            if known_double.contains(&l)
                                || known_double.contains(&r)
                            {
                                dynasm!(ops ; jmp =>miss);
                            }
                            load_smi_loc!(l, r9);
                            load_smi_loc!(r, r10);
                            dynasm!(ops ; push rcx ; mov ecx, r10d);
                            match op {
                                InlineBinOp::Shl => dynasm!(ops ; shl r9d, cl),
                                InlineBinOp::Sar => dynasm!(ops ; sar r9d, cl),
                                _ => dynasm!(ops ; shr r9d, cl),
                            }
                            dynasm!(ops ; pop rcx);
                            if op == InlineBinOp::Shr {
                                // Result is u32: canonicalize via
                                // double when it exceeds i32.
                                let done = ops.new_dynamic_label();
                                dynasm!(ops ; test r9d, r9d ; jns =>done
                                    ; mov r9d, r9d ; cvtsi2sd xmm0, r9);
                                store_canonical!(dest);
                                dynasm!(ops ; jmp >shr_done ; =>done);
                                store_smi_result!(dest);
                                dynasm!(ops ; shr_done:);
                            } else {
                                store_smi_result!(dest);
                            }
                        }
                        InlineBinOp::Div => {
                            if l_known { load_known_double!(l, xmm0); } else { load_num_loc!(l, xmm0); }
                            if r_known { load_known_double!(r, xmm1); } else { load_num_loc!(r, xmm1); }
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
                    } }
                }
                InlineInstr::BinImm { op, dest, l, imm } => {
                    let l_known = known_double.contains(&l);
                    if matches!(op, InlineBinOp::Add | InlineBinOp::Sub | InlineBinOp::Mul | InlineBinOp::Rem)
                        && l_known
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
                    } else { match op {
                        InlineBinOp::And | InlineBinOp::Or | InlineBinOp::Xor => {
                            load_smi_loc!(l, r9);
                            match op {
                                InlineBinOp::And => dynasm!(ops ; and r9d, imm),
                                InlineBinOp::Or => dynasm!(ops ; or r9d, imm),
                                _ => dynasm!(ops ; xor r9d, imm),
                            }
                            store_smi_result!(dest);
                        }
                        InlineBinOp::Shl | InlineBinOp::Sar | InlineBinOp::Shr => {
                            if known_double.contains(&l) {
                                dynasm!(ops ; jmp =>miss);
                            }
                            load_smi_loc!(l, r9);
                            let count = (imm & 31) as i8;
                            match op {
                                InlineBinOp::Shl => dynasm!(ops ; shl r9d, count),
                                InlineBinOp::Sar => dynasm!(ops ; sar r9d, count),
                                _ => dynasm!(ops ; shr r9d, count),
                            }
                            if op == InlineBinOp::Shr {
                                let done = ops.new_dynamic_label();
                                dynasm!(ops ; test r9d, r9d ; jns =>done
                                    ; mov r9d, r9d ; cvtsi2sd xmm0, r9);
                                store_canonical!(dest);
                                dynasm!(ops ; jmp >shr_done ; =>done);
                                store_smi_result!(dest);
                                dynasm!(ops ; shr_done:);
                            } else {
                                store_smi_result!(dest);
                            }
                        }
                        InlineBinOp::Div => {
                            if l_known { load_known_double!(l, xmm0); } else { load_num_loc!(l, xmm0); }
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
                    } }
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
                    if known_double.contains(&l) { load_known_double!(l, xmm0); } else { load_num_loc!(l, xmm0); }
                    if known_double.contains(&r) { load_known_double!(r, xmm1); } else { load_num_loc!(r, xmm1); }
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
                    if known_double.contains(&l) { load_known_double!(l, xmm0); } else { load_num_loc!(l, xmm0); }
                    if known_double.contains(&r) { load_known_double!(r, xmm1); } else { load_num_loc!(r, xmm1); }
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
                InlineInstr::SmiEq { dest, l, r, negate } => {
                    // Delayed-double bits can alias the SMI tag;
                    // miss rather than compare payload bits.
                    if known_double.contains(&l) || known_double.contains(&r) {
                        dynasm!(ops ; jmp =>miss);
                    } else {
                        load_smi_loc!(l, r9);
                        load_smi_loc!(r, r10);
                        dynasm!(ops ; cmp r9d, r10d);
                        if negate {
                            dynasm!(ops ; setne al);
                        } else {
                            dynasm!(ops ; sete al);
                        }
                        dynasm!(ops ; movzx eax, al
                            ; mov r10, QWORD bool_tag ; or rax, r10);
                        store_loc!(dest, rax);
                    }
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
                InlineInstr::LogNot { dest, src } => {
                    // Primitive truthiness, same classification
                    // as JumpCond; pointers miss (empty string
                    // falsy / objects truthy not decided here).
                    let truthy = ops.new_dynamic_label();
                    let falsy = ops.new_dynamic_label();
                    let dbl = ops.new_dynamic_label();
                    let done = ops.new_dynamic_label();
                    if known_double.contains(&src) {
                        // Delayed-double bits are not canonical;
                        // decide from the double directly.
                        load_known_double!(src, xmm0);
                        dynasm!(ops
                            ; xorpd xmm1, xmm1
                            ; ucomisd xmm0, xmm1 ; jp =>falsy ; je =>falsy
                            ; jmp =>truthy);
                    }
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
                        ; =>truthy
                        ; mov rax, QWORD bool_tag
                        ; jmp =>done
                        ; =>falsy
                        ; mov rax, QWORD bool_tag ; or rax, BYTE 1
                        ; =>done);
                    store_loc!(dest, rax);
                }
                InlineInstr::GetComputed { dest, object, key } => {
                    // Dense-array element read only (layout as
                    // in the main GetProperty inline path:
                    // shape@0 kind@16, array_properties@16,
                    // dense len@8 data@24). Holes and every
                    // other shape miss before side effects.
                    // Operands loaded before dest store, so
                    // dest may alias object/key. R11/RCX/EDX
                    // preserved.
                    let array_kind =
                        crate::runtime::HeapItemKind::ArrayObject as i8;
                    let dense_kind =
                        crate::runtime::HeapItemKind::DenseArrayProperties as i8;
                    let empty_bits = Value::empty().as_raw_bits() as i64;
                    if known_double.contains(&object)
                        || known_double.contains(&key)
                    {
                        // Delayed-double bits can alias the SMI
                        // tag (key) -- miss to re-execute.
                        dynasm!(ops ; jmp =>miss);
                    }
                    load_loc!(object, rax);
                    load_loc!(key, r9);
                    // Scratch is RAX/R9/R10 only: R8 may hold a
                    // caller loop-cached element across the plan.
                    dynasm!(ops
                        ; mov r10, rax ; shr r10, BYTE 48
                        ; test r10d, r10d ; jnz =>miss
                        ; mov r10, QWORD [rax]
                        ; cmp BYTE [r10+16], array_kind ; jne =>miss
                        ; mov r10, r9 ; shr r10, BYTE 48
                        ; cmp r10d, smi_tag ; jne =>miss
                        ; test r9d, r9d ; js =>miss
                        ; mov r9d, r9d
                        ; mov r10, QWORD [rax+16]
                        ; mov rax, QWORD [r10]
                        ; cmp BYTE [rax+16], dense_kind ; jne =>miss
                        ; cmp r9d, DWORD [r10+8] ; jae =>miss
                        ; mov rax, QWORD [r10+r9*8+24]
                        ; mov r10, QWORD empty_bits
                        ; cmp rax, r10 ; je =>miss);
                    store_loc!(dest, rax);
                }
                InlineInstr::Jump { target } => {
                    if target <= index {
                        let entry = ops.new_dynamic_label();
                        backedge_charge!(entry, target, index);
                    } else {
                        dynasm!(ops ; jmp =>labels[target]);
                    }
                }
                InlineInstr::JumpCond { src, target, if_true } => {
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
                    if target <= index {
                        let entry = ops.new_dynamic_label();
                        let after = ops.new_dynamic_label();
                        if if_true {
                            dynasm!(ops ; jmp =>entry ; =>falsy ; =>done
                                ; jmp =>after);
                        } else {
                            dynasm!(ops ; jmp =>done ; =>falsy
                                ; jmp =>entry ; =>done ; jmp =>after);
                        }
                        backedge_charge!(entry, target, index);
                        dynasm!(ops ; =>after);
                    } else if if_true {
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
                    patch_sites.push((
                        patch_key + ((prop as usize + 1) << 40),
                        0,
                        disp_off,
                        0,
                        0,
                        0,
                    ));
                    store_loc!(dest, rax);
                }
                InlineInstr::GetArgProp { dest, arg, prop } => {
                    // Shape/disp guard patched per distinct name;
                    // patch-site key encodes the property index
                    // above the call-site pc.
                    load_arg!(arg, rax);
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
                        patch_key + ((prop as usize + 1) << 32),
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
                    let dense_kind =
                        crate::runtime::HeapItemKind::DenseArrayProperties as i8;
                    let array_path = ops.new_dynamic_label();
                    let done = ops.new_dynamic_label();
                    load_arg!(arg, rax);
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
                    if !pinned {
                        dynasm!(ops ; jmp =>miss);
                        continue;
                    }
                    let helper = jit_bridge::jit_plan_string_method as *const () as i64;
                    let state_slot = state_off.map(|off| off + spill + 64).unwrap_or(0);
                    // Receiver via R10: EDX still holds the
                    // segment budget until it is saved below.
                    load_arg!(arg, r10);
                    dynasm!(ops
                        ; sub rsp, 64
                        ; mov QWORD [rsp+32], rcx
                        ; mov DWORD [rsp+40], edx
                        ; mov QWORD [rsp+48], r11
                        ; mov rdx, r10
                        ; mov rcx, r12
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
                    if !pinned {
                        dynasm!(ops ; jmp =>miss);
                        continue;
                    }
                    let helper =
                        jit_bridge::jit_plan_builtin_call as *const () as i64;
                    let state_slot =
                        state_off.map(|off| off + spill + 80).unwrap_or(0);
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
                        ; mov rcx, r12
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
                        let snapshot = ((plan.num_spill - if recursive { 7 } else { 4 } + prop) * 8) as i32;
                        dynasm!(ops ; mov QWORD [rsp+snapshot], rax);
                    } else {
                        dynasm!(ops
                            ; mov r10, QWORD [rsp+receiver_slot]
                            ; mov QWORD [r10+256], rax);
                        let disp_off = (ops.offset().0 - 4) as u32;
                        patch_sites.push((
                            patch_key + ((prop as usize + 1) << 40),
                            0,
                            disp_off,
                            0,
                            0,
                            0,
                        ));
                    }
                }
                InlineInstr::LoadScope { dest, index, depth } => {
                    let parent_off = crate::runtime::scope::SCOPE_PARENT_OFFSET as i32;
                    let slot_off = crate::runtime::scope::SCOPE_SLOTS_DATA_OFFSET as i32
                        + (index * 8) as i32;
                    dynasm!(ops ; mov rax, r11);
                    for _ in 0..depth {
                        dynasm!(ops ; mov rax, QWORD [rax+parent_off]);
                    }
                    dynasm!(ops ; mov rax, QWORD [rax+slot_off]);
                    store_loc!(dest, rax);
                }
                InlineInstr::LoadPrivateName { dest, index, depth, bits } => {
                    let parent_off = crate::runtime::scope::SCOPE_PARENT_OFFSET as i32;
                    let slot_off = crate::runtime::scope::SCOPE_SLOTS_DATA_OFFSET as i32
                        + (index * 8) as i32;
                    dynasm!(ops ; mov rax, r11);
                    for _ in 0..depth {
                        dynasm!(ops ; mov rax, QWORD [rax+parent_off]);
                    }
                    dynasm!(ops ; mov rax, QWORD [rax+slot_off]
                        ; mov r9, QWORD bits as i64
                        ; cmp rax, r9 ; jne =>miss);
                    store_loc!(dest, rax);
                }
                InlineInstr::StoreScope { src, index, depth } => {
                    let parent_off = crate::runtime::scope::SCOPE_PARENT_OFFSET as i32;
                    let slot_off = crate::runtime::scope::SCOPE_SLOTS_DATA_OFFSET as i32
                        + (index * 8) as i32;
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
                        let snapshot = ((plan.num_spill - if recursive { 7 } else { 4 } + prop) * 8) as i32;
                        dynasm!(ops
                            ; mov r10, QWORD [rsp+receiver_slot]
                            ; mov rax, QWORD [rsp+snapshot]
                            ; mov QWORD [r10+256], rax);
                        let disp_off = (ops.offset().0 - 4) as u32;
                        patch_sites.push((
                            patch_key + ((prop as usize + 1) << 40),
                            0,
                            disp_off,
                            0,
                            0,
                            0,
                        ));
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
                    if pinned {
                        dynasm!(ops ; mov rcx, r12);
                    } else {
                        dynasm!(ops ; add rsp, 64 ; jmp =>miss);
                        continue;
                    }
                    dynasm!(ops
                        ; mov rdx, QWORD function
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
                InlineInstr::RecursiveCall { dest, callee, arg0, arg1, argc, target } => {
                    let charge = (if target == 1 {
                        other_len
                    } else {
                        plan.instrs.len()
                    }
                    .max(8)) as i32;
                    let target_function = if target == 1 {
                        other_function.unwrap_or(plan.function) as i64
                    } else {
                        function
                    };
                    let target_entry = if target == 1 {
                        entry_other
                    } else {
                        entry_self
                    };
                    let call_start = ops.new_dynamic_label();
                    let refill = ops.new_dynamic_label();
                    let empty_bits = Value::empty().as_raw_bits() as i64;
                    let buf_size = ((frame_hi - frame_lo + 40 + 15) / 16 * 16) as i32;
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
                        ; mov r10, QWORD target_function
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
                        ; call =>target_entry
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
                    let refill_helper =
                        jit_bridge::jit_recursive_refill as *const () as i64;
                    let helper_remaining =
                        jit_bridge::helper_remaining_offset();
                    dynasm!(ops
                        ; sub rsp, 64
                        ; mov QWORD [rsp+32], rcx
                        ; mov DWORD [rsp+40], edx
                        ; mov QWORD [rsp+48], r11
                        ; mov eax, edx
                        ; test eax, eax ; jns >refill_rem
                        ; xor eax, eax
                        ; refill_rem:
                        ; mov rcx, r12
                        ; mov edx, pc as i32
                        ; mov r8, r13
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
                InlineInstr::CallArg { dest, callee_arg, arg0, arg1, argc } => {
                    // Nested callback plan emission. A 48-byte
                    // stack buffer holds the callee closure,
                    // inner argv (ascending), inner dest, and
                    // the saved scope base; the sub-plan's own
                    // spill sits below it, so its Stack offsets
                    // are spill + buffer offset. A sub-plan
                    // miss falls through here and re-executes
                    // the whole outer call through the helper
                    // (no side effect precedes the call, and
                    // the sub-plan misses before its own).
                    let Some(sub) = &plan.call_arg else {
                        dynasm!(ops ; jmp =>miss);
                        continue;
                    };
                    let continuation = ops.new_dynamic_label();
                    let sub_spill = ((sub.num_spill * 8 + 15) / 16 * 16) as i32;
                    // Canonicalize delayed-double arguments
                    // before they escape into the inner frame.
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
                    load_arg!(callee_arg, rax);
                    load_loc!(arg0, r9);
                    if known_double.contains(&arg0) {
                        canonicalize_reg!(r9);
                    }
                    load_loc!(arg1, r10);
                    if known_double.contains(&arg1) {
                        canonicalize_reg!(r10);
                    }
                    dynasm!(ops
                        ; sub rsp, 48
                        ; mov QWORD [rsp], rax
                        ; mov QWORD [rsp+8], r9
                        ; mov QWORD [rsp+16], r10
                        ; mov QWORD [rsp+32], r11);
                    emit_inline_plan(
                        ops,
                        sub,
                        pc,
                        patch_key,
                        InlineAddr::Stack(sub_spill + 24),
                        InlineAddr::Stack(sub_spill),
                        None,
                        InlineAddr::Stack(sub_spill + 8),
                        continuation,
                        patch_sites,
                        pinned,
                        None,
                    );
                    // Sub-plan miss: release the buffer and take
                    // the outer miss (outer spill still live).
                    dynasm!(ops
                        ; add rsp, 48
                        ; jmp =>miss
                        ; =>continuation
                        ; mov rax, QWORD [rsp+24]
                        ; mov r11, QWORD [rsp+32]
                        ; add rsp, 48);
                    store_loc!(dest, rax);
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
                ; jz =>fallthrough
                ; mov r9, QWORD empty_bits
                ; mov QWORD [rcx+dest], r9
                ; jmp rax);
        }
    }

    /// Bytes an inline plan reserves below its entry RSP. Stack addresses
    /// passed to `emit_inline_plan` are relative to the RSP after that.
    fn plan_spill_size(plan: &InlinePlan) -> i32 {
        ((plan.num_spill * 8 + 15) / 16 * 16) as i32
    }

    /// Emit the plan of a call site. A miss falls through to the ordinary
    /// call emission.
    #[allow(clippy::too_many_arguments)]
    fn emit_call_site_plan(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        plan: &InlinePlan,
        pc: usize,
        patch_key: usize,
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
            dynasm!(ops
                ; mov r10, QWORD bits
                ; cmp QWORD [rcx+function], r10 ; jne =>after);
        }
        let frame = InlineAddr::Frame;
        match (plan.via, receiver) {
            (PlanVia::Call(_), Some(target)) => emit_inline_plan(
                ops, plan, pc, patch_key, frame(dest), frame(target), Some(frame(argv)),
                frame(argv - 8), successor, patch_sites, true, None,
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
                    ops, plan, pc, patch_key, frame(dest), frame(target), Some(frame(argv)),
                    InlineAddr::Stack(plan_spill_size(plan)), copied, patch_sites,
                    true, None,
                );
                dynasm!(ops
                    ; =>release ; add rsp, size ; jmp =>after
                    ; =>copied ; add rsp, size ; jmp =>successor);
            }
            _ => emit_inline_plan(
                ops, plan, pc, patch_key, frame(dest), frame(function), receiver.map(frame),
                frame(argv), successor, patch_sites, true, None,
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
        patch_key: usize,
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
            ; mov r9, QWORD [r12+table_off]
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
            pc,
            patch_key | GETTER_PATCH_KEY,
            InlineAddr::Frame(dest),
            InlineAddr::Stack(plan_spill_size(plan)),
            Some(InlineAddr::Frame(object)),
            InlineAddr::Frame(object),
            release,
            patch_sites,
            true,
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
            ; mov r9, QWORD [r12+table_off]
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
            ; mov r14d, edx
            ; mov rcx, r12
            ; mov rdx, QWORD registers
            ; mov r8d, value
            ; mov r9, QWORD site);
        call_helper(ops, jit_bridge::object_op::jit_private_op as *const () as i64);
        dynasm!(ops
            ; mov rcx, rbx ; mov edx, r14d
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
    /// result array is unreachable from the callback and
    /// this-prop callbacks are excluded at recording time, so
    /// state slots cannot be aliased; scope-store callbacks
    /// keep every miss-capable op before the first store, so
    /// a plan miss means the callback has not observably run
    /// for this element.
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
                ; mov rcx, r12
                ; mov edx, pc as i32
                ; mov r8, r13
                ; lea r9, [rsp+32]
                ; mov eax, DWORD [rsp+112]
                ; test eax, eax ; jns >sort_budget
                ; xor eax, eax
                ; sort_budget:
                ; mov r10, r13
                ; mov DWORD [r10+jit_bridge::helper_remaining_offset()], eax
                ; mov rax, QWORD helper
                ; call rax
                ; mov rcx, QWORD [rsp+104]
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
        let spill = ((plan.num_spill * 8 + 15) / 16 * 16) as i32;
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
        let smi_tag = (Value::raw_smi(0).as_raw_bits() >> 48) as i32;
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
            FusionMethod::ReduceRight => jit_bridge::jit_fusion_prepare_reduce_right as *const () as i64,
            FusionMethod::Some => jit_bridge::jit_fusion_prepare_some as *const () as i64,
            FusionMethod::Every => jit_bridge::jit_fusion_prepare_every as *const () as i64,
            FusionMethod::Find => jit_bridge::jit_fusion_prepare_find as *const () as i64,
            FusionMethod::FindIndex => jit_bridge::jit_fusion_prepare_find_index as *const () as i64,
            FusionMethod::Sort => jit_bridge::jit_fusion_sort as *const () as i64,
            FusionMethod::MapForEach | FusionMethod::SetForEach => {
                jit_bridge::jit_fusion_map_set_for_each as *const () as i64
            }
        };
        dynasm!(ops
            ; mov rcx, r12
            ; mov edx, pc as i32
            ; mov r8, r13
            ; lea r9, [rsp+32]
            ; mov eax, DWORD [rsp+112]
            ; test eax, eax ; jns >prep_budget
            ; xor eax, eax
            ; prep_budget:
            ; mov r10, r13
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
            ; cmp r9d, empty_tag ; jne >have_value
            ; hole_elem:);
        if method.visits_holes() {
            // find/findIndex get holes as undefined.
            dynasm!(ops ; mov r8, QWORD undefined_bits
                ; have_value:);
        } else {
            dynasm!(ops ; jmp =>resume
                ; have_value:);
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
            pc,
            InlineAddr::Stack(96 + spill),
            InlineAddr::Frame(argv_off),
            Some(InlineAddr::Stack(88 + spill)),
            InlineAddr::Stack(56 + spill),
            handle,
            patch_sites,
            true,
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
                // Result store validates the value against the
                // result array's elements kind (a SMI fits every
                // kind; a double fits Double/Elements; anything
                // else fits only Elements), bumping the kind field
                // inline when the value widens it. A transition is
                // only that field write -- slots keep the Value
                // encoding in every kind and nothing allocates or
                // runs user code between the bump and the store --
                // so no helper call is needed even though the
                // callback already ran and resuming is impossible.
                dynasm!(ops
                    ; mov rax, QWORD [rsp+32]
                    ; mov r10, QWORD [rax+16]
                    ; mov r9, QWORD [rsp+48]
                    ; mov rax, QWORD [rsp+96]
                    ; mov r8, rax ; shr r8, BYTE 48
                    ; cmp r8d, smi_tag ; je >map_store
                    ; test r8d, r8d ; jz >map_nonnumber
                    ; cmp r8d, 0x8002 ; jb >map_double_val
                    ; cmp r8d, 0x8006 ; jbe >map_nonnumber
                    ; map_double_val:
                    ; cmp BYTE [r10+12], 0 ; jne >map_store
                    ; mov DWORD [r10+12], 1
                    ; jmp >map_store
                    ; map_nonnumber:
                    ; cmp BYTE [r10+12], 2 ; je >map_store
                    ; mov DWORD [r10+12], 2
                    ; map_store:
                    ; mov QWORD [r10+r9*8+24], rax
                    ; jmp =>next);
            }
            FusionMethod::Filter => {
                // Same elements-kind store validation as map; the
                // length increment happens after the store on every
                // path.
                dynasm!(ops
                    ; =>truthy
                    ; mov rax, QWORD [rsp+32]
                    ; mov r10, QWORD [rax+16]
                    ; mov r9, QWORD [rsp+120]
                    ; mov rax, QWORD [rsp+56]
                    ; mov r8, rax ; shr r8, BYTE 48
                    ; cmp r8d, smi_tag ; je >filter_store
                    ; test r8d, r8d ; jz >filter_nonnumber
                    ; cmp r8d, 0x8002 ; jb >filter_double_val
                    ; cmp r8d, 0x8006 ; jbe >filter_nonnumber
                    ; filter_double_val:
                    ; cmp BYTE [r10+12], 0 ; jne >filter_store
                    ; mov DWORD [r10+12], 1
                    ; jmp >filter_store
                    ; filter_nonnumber:
                    ; cmp BYTE [r10+12], 2 ; je >filter_store
                    ; mov DWORD [r10+12], 2
                    ; filter_store:
                    ; mov QWORD [r10+r9*8+24], rax
                    ; filter_stored:
                    ; inc DWORD [r10+8]
                    ; inc QWORD [rsp+120]
                    ; =>falsy
                    ; jmp =>next);
            }
            FusionMethod::ForEach | FusionMethod::Sort | FusionMethod::MapForEach | FusionMethod::SetForEach => {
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
            FusionMethod::Map | FusionMethod::Filter | FusionMethod::Reduce | FusionMethod::ReduceRight => {
                dynasm!(ops ; mov rax, QWORD [rsp+32]);
            }
            FusionMethod::ForEach | FusionMethod::Find | FusionMethod::Sort | FusionMethod::MapForEach | FusionMethod::SetForEach => {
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
            ; mov QWORD [rsp+104], rcx
            ; mov DWORD [rsp+112], edx);
        let resume_helper = match method {
            FusionMethod::Map => jit_bridge::jit_fusion_resume_map as *const () as i64,
            FusionMethod::Filter => jit_bridge::jit_fusion_resume_filter as *const () as i64,
            FusionMethod::ForEach => jit_bridge::jit_fusion_resume_for_each as *const () as i64,
            FusionMethod::Reduce => jit_bridge::jit_fusion_resume_reduce as *const () as i64,
            FusionMethod::ReduceRight => jit_bridge::jit_fusion_resume_reduce_right as *const () as i64,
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
            ; mov rcx, r12
            ; mov edx, pc as i32
            ; mov r8, r13
            ; lea r9, [rsp+32]
            ; mov eax, DWORD [rsp+112]
            ; test eax, eax ; jns >resume_budget
            ; xor eax, eax
            ; resume_budget:
            ; mov r10, r13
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
            ; mov rcx, r12
            ; mov edx, pc as i32
            ; mov r8, r13
            ; lea r9, [rsp+32]
            ; mov r10, r13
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

    /// Inline bump allocation master switch (env kill switch for
    /// A/B; disabled in gc_stress_test builds so every allocation
    /// still collects there).
    fn inline_alloc_enabled() -> bool {
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ENABLED.get_or_init(|| {
            !cfg!(feature = "gc_stress_test")
                && std::env::var("BRIMSTONE_JIT_INLINE_ALLOC")
                    .map(|value| value != "0")
                    .unwrap_or(true)
        })
    }

    /// Emit a chain call at a Call/CallWithReceiver site: on a
    /// call-table hit, push the callee frame inline (arguments,
    /// receiver, scope, constant table, caches, return address and
    /// destination) and jump to the callee body's function entry
    /// with a hardware return address at the successor, so the
    /// callee's chained Ret resumes the caller with no segment
    /// boundary. Every guard miss falls through to the ordinary
    /// helper call emission with no state changed: key/epoch,
    /// closure kind and function identity, receiver coercion
    /// (sloppy primitive boxing misses), chain depth, and the
    /// stack-overflow check (the helper throws the RangeError).
    /// The frame is fully materialized and chained into the VM
    /// frame list (vm.fp/sp/published_pc updated before the jump),
    /// so GC rooting, exception unwinding, arguments/rest, and
    /// stack traces see exact frames. Budget (EDX) is shared
    /// across the chain; the successor label charges its own
    /// instruction on return.
    ///
    /// With `construct_new_target_off` set this is a chain
    /// construct at a Construct site (round E2): the entry must be
    /// a construct entry (see CallEntry), new.target must be the
    /// constructor closure itself, the closure shape and its
    /// prototype value must match the entry, and the receiver is
    /// bump-allocated inline with the cached receiver shape
    /// (alloc-region epoch and space checked before any state
    /// changes, exactly like the inline-allocation sites) before
    /// the frame push. The pushed chain word carries a construct
    /// flag in bit 63 so the chained Ret substitutes the receiver
    /// when the constructor returns a non-object, mirroring
    /// execute_generic_construct for base constructors (the fill
    /// only admits base constructors). The new.target local, when
    /// the callee reads it, is written after the locals fill from
    /// a stash in R14 (budget spill, restored from EDX before the
    /// jump, so no miss path can observe the clobber).
    #[allow(clippy::too_many_arguments)]
    fn emit_chain_call(
        ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>,
        id: u64,
        pc: usize,
        dest_off: i32,
        function_off: i32,
        receiver_off: Option<i32>,
        construct_new_target_off: Option<i32>,
        argv_off: i32,
        argc: i32,
        successor: dynasmrt::DynamicLabel,
        successor_pc: usize,
    ) {
        use crate::runtime::bytecode::function::{
            BytecodeFunction, CLOSURE_FUNCTION_OFFSET, CLOSURE_SCOPE_OFFSET,
            FUNCTION_CACHES_OFFSET, FUNCTION_CONSTANT_TABLE_OFFSET,
        };
        let miss = ops.new_dynamic_label();
        // 2-way group: entries at group and group+1 (96 bytes
        // each); meta bit 59 records which way an entry occupies
        // so chain_last_slot restores the exact slot.
        let slot = jit_bridge::call_slot(id, pc) & !1;
        let entry_off = (slot * 96) as i32;
        let table_off = jit_bridge::call_table_offset();
        let epoch_off = jit_bridge::code_epoch_offset();
        let sp_off = jit_bridge::vm_sp_offset();
        let fp_off = jit_bridge::vm_fp_offset();
        let published_off = jit_bridge::vm_published_pc_offset();
        let limit_off = jit_bridge::vm_stack_limit_offset();
        let chain_calls_off = jit_bridge::chain_calls_offset();
        let depth_off = std::mem::offset_of!(JitHelperResult, chain_depth) as i32;
        let last_slot_off = std::mem::offset_of!(JitHelperResult, chain_last_slot) as i32;
        let code_id_off = std::mem::offset_of!(JitHelperResult, code_id) as i32;
        let key = ((id << 32) | pc as u64) as i64;
        let closure_kind = crate::runtime::HeapItemKind::ClosureObject as i8;
        let shape_kind = crate::runtime::HeapItemKind::Shape as i8;
        let closure_function_off = CLOSURE_FUNCTION_OFFSET as i32;
        let closure_scope_off = CLOSURE_SCOPE_OFFSET as i32;
        let const_off = FUNCTION_CONSTANT_TABLE_OFFSET as i32;
        let caches_off = FUNCTION_CACHES_OFFSET as i32;
        let return_pc_disp =
            (BytecodeFunction::BYTECODE_DATA_OFFSET + successor_pc) as i32;
        let undefined_bits = Value::undefined().as_raw_bits() as i64;
        let null_bits = Value::null().as_raw_bits() as i64;
        let way1 = ops.new_dynamic_label();
        let matched = ops.new_dynamic_label();
        dynasm!(ops
            ; cmp DWORD [r13+depth_off], 512 ; jae =>miss
            ; mov rax, QWORD [rcx+function_off]
            ; mov r8, rax ; shr r8, BYTE 48
            ; test r8d, r8d ; jnz =>miss
            ; mov r8, QWORD [rax]
            ; cmp BYTE [r8+16], closure_kind ; jne =>miss
            ; mov r8, QWORD [rax+closure_function_off]
            ; mov r9, QWORD [r12+table_off]
            ; lea r9, [r9+entry_off]
            ; mov rax, QWORD key
            ; cmp QWORD [r9], rax ; jne =>way1
            ; mov rax, QWORD [r12+epoch_off]
            ; cmp QWORD [r9+32], rax ; jne =>way1
            ; cmp QWORD [r9+8], r8 ; je =>matched
            ; =>way1
            ; lea r9, [r9+96]
            ; mov rax, QWORD key
            ; cmp QWORD [r9], rax ; jne =>miss
            ; mov rax, QWORD [r12+epoch_off]
            ; cmp QWORD [r9+32], rax ; jne =>miss
            ; cmp QWORD [r9+8], r8 ; jne =>miss
            ; =>matched);
        // Receiver into R11. A construct receiver is allocated
        // after the stack check below; here only its guards run.
        if let Some(new_target_off) = construct_new_target_off {
            let named_field =
                crate::runtime::object_value::OBJECT_NAMED_PROPERTIES_OFFSET as i32;
            let cx_off = jit_bridge::cx_offset();
            let gc_epoch_off = jit_bridge::gc_epoch_offset();
            let alloc_epoch_off = jit_bridge::alloc_epoch_offset();
            let proto_inline = ops.new_dynamic_label();
            let proto_loaded = ops.new_dynamic_label();
            dynasm!(ops
                ; cmp QWORD [r9+88], 0 ; je =>miss
                ; mov rax, QWORD [rcx+function_off]
                ; cmp rax, QWORD [rcx+new_target_off] ; jne =>miss
                ; mov r8, QWORD [rax]
                ; cmp QWORD [r9+80], r8 ; jne =>miss
                ; mov r8d, DWORD [r9+92] ; and r8d, 0xffff
                ; test BYTE [r9+91], BYTE 2 ; jz =>proto_inline
                ; mov rax, QWORD [rax+named_field]
                ; mov rax, QWORD [rax+r8]
                ; jmp =>proto_loaded
                ; =>proto_inline
                ; mov rax, QWORD [rax+r8]
                ; =>proto_loaded
                ; cmp QWORD [r9+72], rax ; jne =>miss
                ; mov rax, QWORD [r12+cx_off]
                ; mov rax, QWORD [rax+gc_epoch_off]
                ; cmp QWORD [r12+alloc_epoch_off], rax ; jne =>miss);
        } else {
            match receiver_off {
            None => {
                dynasm!(ops ; mov r11, QWORD [r9+24]);
            }
            Some(receiver_off) => {
                let receiver_ok = ops.new_dynamic_label();
                let receiver_global = ops.new_dynamic_label();
                let receiver_nullish = ops.new_dynamic_label();
                dynasm!(ops
                    ; mov r11, QWORD [rcx+receiver_off]
                    ; mov rax, QWORD [r9+48]
                    ; shr rax, BYTE 58
                    ; test eax, 1 ; jnz =>receiver_ok
                    ; mov rax, r11 ; shr rax, BYTE 48
                    ; test eax, eax ; jnz =>receiver_nullish
                    ; mov rax, QWORD [r11]
                    ; cmp BYTE [rax+16], shape_kind ; jb =>receiver_ok
                    ; jmp =>miss
                    ; =>receiver_nullish
                    ; mov rax, QWORD undefined_bits
                    ; cmp r11, rax ; je =>receiver_global
                    ; mov rax, QWORD null_bits
                    ; cmp r11, rax ; je =>receiver_global
                    ; jmp =>miss
                    ; =>receiver_global
                    ; mov r11, QWORD [r9+24]
                    ; =>receiver_ok);
            }
            }
        }
        // Frame size and stack-overflow check. R10 = new frame
        // pointer, R8 = new stack pointer; nothing is written
        // before this point, so a miss is exact.
        let have_slots = ops.new_dynamic_label();
        dynasm!(ops
            ; mov r10, QWORD [r9+48]
            ; mov rax, r10 ; shr rax, BYTE 45 ; and eax, 0x1fff
            ; cmp eax, argc ; jae =>have_slots
            ; mov eax, argc
            ; =>have_slots
            ; lea rax, [rax+9]
            ; mov r8, r10 ; shr r8, BYTE 32 ; and r8d, 0x1fff
            ; add rax, r8 ; shl rax, BYTE 3
            ; mov r8, QWORD [r12+sp_off]
            ; sub r8, rax
            ; cmp r8, QWORD [r12+limit_off] ; jb =>miss
            ; mov rax, r10 ; shr rax, BYTE 32 ; and eax, 0x1fff
            ; lea r10, [r8+rax*8]);
        if construct_new_target_off.is_some() {
            // Bump-allocate and initialize the receiver (shape
            // first, then header defaults and undefined inline
            // slots, exactly init_object_fields for the cached
            // array-mode shape). No safepoint runs before the
            // frame slot below roots it. R8 holds the new stack
            // pointer from the frame check and must survive; R14
            // is the slot counter, then stashes new.target (==
            // the constructor closure) across the locals fill,
            // which clobbers RCX.
            let cur_off = jit_bridge::alloc_current_offset();
            let limit_off = jit_bridge::alloc_limit_offset();
            let named_off = jit_bridge::alloc_default_named_offset();
            let array_off = jit_bridge::alloc_default_array_offset();
            let named_field =
                crate::runtime::object_value::OBJECT_NAMED_PROPERTIES_OFFSET as i32;
            let array_field =
                crate::runtime::object_value::OBJECT_ARRAY_PROPERTIES_OFFSET as i32;
            let hash_field =
                crate::runtime::object_value::OBJECT_HASH_CODE_OFFSET as i32;
            let inline_base =
                crate::runtime::object_value::OBJECT_INLINE_PROPERTIES_OFFSET as i32;
            let slots_done = ops.new_dynamic_label();
            let slots_loop = ops.new_dynamic_label();
            dynasm!(ops
                ; mov r11, QWORD [r12+cur_off]
                ; mov eax, DWORD [r9+88] ; and eax, 0xffff
                ; lea rax, [r11+rax]
                ; cmp rax, QWORD [r12+limit_off] ; ja =>miss
                ; mov QWORD [r12+cur_off], rax
                ; mov rax, QWORD [r9+64]
                ; mov QWORD [r11], rax
                ; mov rax, QWORD [r12+named_off]
                ; mov QWORD [r11+named_field], rax
                ; mov rax, QWORD [r12+array_off]
                ; mov QWORD [r11+array_field], rax
                ; mov QWORD [r11+hash_field], 0
                ; mov r14d, DWORD [r9+88] ; shr r14d, BYTE 16 ; and r14d, 0xff
                ; test r14d, r14d ; jz =>slots_done
                ; mov rax, QWORD undefined_bits
                ; =>slots_loop
                ; dec r14d
                ; mov QWORD [r11+r14*8+inline_base], rax
                ; jnz =>slots_loop
                ; =>slots_done
                ; mov r14, QWORD [rcx+function_off]);
        }
        // Commit: header slots, then arguments. Caller slots are
        // read before the destination slot is ever written (the
        // return value lands there in the chained Ret), so dest
        // may alias the function/receiver/argv slots. A construct
        // tags the return-value address with bit 0 (frame slots
        // are 8-aligned): if the constructor segment exits and
        // the VM executes the Ret, return_from_frame substitutes
        // the receiver for a non-object return exactly like the
        // chained Ret does.
        dynasm!(ops
            ; mov QWORD [r12+sp_off], r8
            ; mov QWORD [r10], rcx
            ; mov rax, QWORD [rcx+48]
            ; mov rax, QWORD [rax+closure_function_off]
            ; lea rax, [rax+return_pc_disp]
            ; mov QWORD [r10+8], rax
            ; lea rax, [rcx+dest_off]);
        if construct_new_target_off.is_some() {
            dynasm!(ops ; or rax, BYTE 1);
        }
        dynasm!(ops
            ; mov QWORD [r10+16], rax
            ; mov rax, QWORD [rcx+function_off]
            ; mov QWORD [r10+48], rax
            ; mov r8, QWORD [rax+closure_scope_off]
            ; mov QWORD [r10+24], r8
            ; mov r8, QWORD [rax+closure_function_off]
            ; mov rax, QWORD [r8+const_off]
            ; mov QWORD [r10+32], rax
            ; mov rax, QWORD [r8+caches_off]
            ; mov QWORD [r10+40], rax
            ; mov QWORD [r10+56], argc
            ; mov QWORD [r10+64], r11);
        if argc > 8 {
            // Loop copy for wide calls (fill admits argc <= 64):
            // argv slots descend from argv_off, parameter slots
            // ascend from frame+72. R11 (receiver, already stored)
            // is the destination cursor; EDX budget is untouched.
            let copy_loop = ops.new_dynamic_label();
            dynasm!(ops
                ; lea rax, [rcx+argv_off]
                ; lea r11, [r10+72]
                ; mov r8d, argc
                ; =>copy_loop
                ; movq xmm0, QWORD [rax]
                ; movq QWORD [r11], xmm0
                ; sub rax, BYTE 8
                ; add r11, BYTE 8
                ; dec r8d ; jnz =>copy_loop);
        } else {
            for i in 0..argc {
                let arg_off = argv_off - i * 8;
                let slot_off = 72 + i * 8;
                dynasm!(ops
                    ; mov rax, QWORD [rcx+arg_off]
                    ; mov QWORD [r10+slot_off], rax);
            }
        }
        // Missing parameters and locals are undefined, exactly as
        // push_stack_frame fills them.
        let missing_done = ops.new_dynamic_label();
        let missing_loop = ops.new_dynamic_label();
        let missing_base = 72 + argc * 8;
        dynasm!(ops
            ; mov rax, QWORD [r9+48]
            ; shr rax, BYTE 45 ; and eax, 0x1fff
            ; sub eax, argc ; jle =>missing_done
            ; mov ecx, eax
            ; lea r8, [r10+missing_base]
            ; mov rax, QWORD undefined_bits
            ; =>missing_loop
            ; mov QWORD [r8], rax
            ; add r8, BYTE 8
            ; dec ecx ; jnz =>missing_loop
            ; =>missing_done);
        let regs_done = ops.new_dynamic_label();
        let regs_loop = ops.new_dynamic_label();
        dynasm!(ops
            ; mov rax, QWORD [r9+48]
            ; shr rax, BYTE 32 ; and eax, 0x1fff
            ; test eax, eax ; jz =>regs_done
            ; mov ecx, eax
            ; mov r8, QWORD [r12+sp_off]
            ; mov rax, QWORD undefined_bits
            ; =>regs_loop
            ; mov QWORD [r8], rax
            ; add r8, BYTE 8
            ; dec ecx ; jnz =>regs_loop
            ; =>regs_done);
        if construct_new_target_off.is_some() {
            // Write the new.target local (index + 1 in the entry
            // meta, zero when unread) after the undefined fill.
            let no_new_target = ops.new_dynamic_label();
            dynasm!(ops
                ; mov rax, QWORD [r9+88] ; shr rax, BYTE 48
                ; test eax, eax ; jz =>no_new_target
                ; neg rax
                ; lea r8, [r10+rax*8]
                ; mov QWORD [r8], r14
                ; =>no_new_target);
        }
        // Publish the callee frame, save the caller's code id and
        // chain slot on the native stack (16 bytes per level with
        // the hardware return address, preserving helper-call
        // alignment), and enter the callee body.
        let slot_imm = slot as i32;
        dynasm!(ops
            ; mov QWORD [r12+fp_off], r10
            ; mov rax, QWORD [r9+40]
            ; mov QWORD [r12+published_off], rax
            ; mov eax, DWORD [r13+code_id_off]
            ; mov r8d, DWORD [r13+last_slot_off]
            ; shl r8, BYTE 32
            ; or rax, r8);
        if construct_new_target_off.is_some() {
            // Construct flag for the chained Ret (bit 63 of the
            // pushed chain word; code id and slot stay below it).
            dynasm!(ops ; bts rax, 63);
        }
        dynasm!(ops
            ; push rax
            ; inc DWORD [r13+depth_off]
            ; mov rax, QWORD [r9+48] ; shr rax, BYTE 59 ; and eax, 1
            ; or eax, slot_imm
            ; mov DWORD [r13+last_slot_off], eax
            ; mov eax, DWORD [r9+48]
            ; mov QWORD [r13+code_id_off], rax
            ; inc QWORD [r12+chain_calls_off]
            ; mov rcx, r10
            ; mov rbx, r10
            ; mov r14d, edx
            ; call QWORD [r9+16]
            ; jmp =>successor
            ; =>miss);
    }

    /// Emit the chained return at a Ret site: when this activation
    /// was entered by a chain call, write the return value to the
    /// caller's destination slot, pop the frame (restoring
    /// vm.fp/sp/published_pc and the helper result's code id), and
    /// jump to the hardware return address at the caller's
    /// successor. Falls through to the ordinary packed exit when
    /// the chain depth is zero. The construct flag is cleared
    /// from the popped chain word before restoring the caller's
    /// chain slot: leaking it into `chain_last_slot` would make
    /// the next chain call push it again, and that call's return
    /// would wrongly substitute its receiver for a non-object
    /// result. When the pushed chain word
    /// carries the construct flag (bit 63, below the hardware
    /// return address at [rsp+8]) and the return value is not an
    /// object, the receiver in the frame's this slot is the
    /// result instead -- base-constructor construct semantics.
    fn emit_chain_return(ops: &mut VecAssembler<dynasmrt::x64::X64Relocation>, ret_off: i32) {
        use crate::runtime::bytecode::function::{
            CLOSURE_FUNCTION_OFFSET, FUNCTION_NUM_REGISTERS_OFFSET,
        };
        let ordinary = ops.new_dynamic_label();
        // P1: count native chained returns (emitted only when the
        // process opted in; zero cost otherwise).
        let p1_returns_off = if crate::runtime::bytecode::p1::enabled() {
            Some(jit_bridge::chain_returns_offset())
        } else {
            None
        };
        let depth_off = std::mem::offset_of!(JitHelperResult, chain_depth) as i32;
        let last_slot_off = std::mem::offset_of!(JitHelperResult, chain_last_slot) as i32;
        let code_id_off = std::mem::offset_of!(JitHelperResult, code_id) as i32;
        let sp_off = jit_bridge::vm_sp_offset();
        let fp_off = jit_bridge::vm_fp_offset();
        let published_off = jit_bridge::vm_published_pc_offset();
        let closure_function_off = CLOSURE_FUNCTION_OFFSET as i32;
        let num_registers_off = FUNCTION_NUM_REGISTERS_OFFSET as i32;
        let shape_kind = crate::runtime::HeapItemKind::Shape as i8;
        let result_ready = ops.new_dynamic_label();
        let use_receiver = ops.new_dynamic_label();
        dynasm!(ops
            ; cmp DWORD [r13+depth_off], 0 ; je =>ordinary);
        if let Some(p1_returns_off) = p1_returns_off {
            dynasm!(ops ; inc QWORD [r12+p1_returns_off]);
        }
        dynasm!(ops
            ; mov rax, QWORD [rcx+ret_off]
            ; test BYTE [rsp+15], BYTE -128 ; jz =>result_ready
            ; mov r8, rax ; shr r8, BYTE 48
            ; test r8d, r8d ; jnz =>use_receiver
            ; mov r8, QWORD [rax]
            ; cmp BYTE [r8+16], shape_kind ; jb =>result_ready
            ; =>use_receiver
            ; mov rax, QWORD [rcx+64]
            ; =>result_ready
            ; mov r8, QWORD [rcx+16]
            ; and r8, BYTE -8
            ; mov QWORD [r8], rax
            ; mov r8, QWORD [rcx+8]
            ; mov QWORD [r12+published_off], r8
            ; mov r9, QWORD [rcx]
            ; mov rax, QWORD [r9+48]
            ; mov rax, QWORD [rax+closure_function_off]
            ; mov eax, DWORD [rax+num_registers_off]
            ; shl rax, BYTE 3
            ; mov r8, r9
            ; sub r8, rax
            ; mov QWORD [r12+sp_off], r8
            ; mov QWORD [r12+fp_off], r9
            ; dec DWORD [r13+depth_off]
            ; pop r10
            ; pop rax
            ; btr rax, 63
            ; mov r8, rax ; shr r8, BYTE 32
            ; mov DWORD [r13+last_slot_off], r8d
            ; mov eax, eax
            ; mov QWORD [r13+code_id_off], rax
            ; mov rcx, r9
            ; mov rbx, r9
            ; mov r14d, edx
            ; jmp r10
            ; =>ordinary);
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
        inline_plans: &[(usize, usize, std::rc::Rc<InlinePlan>)],
        fusion_plans: &[(usize, std::rc::Rc<FusionPlan>)],
        dense_loops: bool,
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
        let instructions: Vec<_> = InstructionIterator::new(bytes)
            .take(4097)
            .map(|(instr, pc)| (instr, pc, route(instr, tier, pc, allowed_call_pc)))
            .collect();
        if instructions.len() > 4096 {
            return None;
        }
        let seeds: Vec<(usize, usize, bool)> = instructions
            .iter()
            .filter_map(|(instr, pc, _)| match instr.opcode() {
                OpCode::GetNamedProperty => {
                    Some((*pc, instr.get_raw_operand_unsigned(3) as usize, false))
                }
                OpCode::SetNamedProperty | OpCode::DefineNamedProperty => {
                    Some((*pc, instr.get_raw_operand_unsigned(3) as usize, true))
                }
                _ => None,
            })
            .collect();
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
        // Only backward jump targets with supported first instructions are OSR entries.
        let mut osr_entries: Vec<usize> = instructions
            .iter()
            .filter_map(|(instr, pc, _)| {
                let delta = get_jump_offset(function, *instr)?;
                let target = pc.checked_add_signed(delta)?;
                (delta < 0
                    && instructions
                        .binary_search_by_key(&target, |(_, p, _)| *p)
                        .ok()
                        .is_some_and(|i| instructions[i].2 != Route::Vm))
                .then_some(target)
            })
            .collect();
        osr_entries.sort_unstable();
        osr_entries.dedup();
        // Short wrappers pay off when the boundary is another direct transfer.
        // Keep them out of the ordinary VM return-site filter.
        #[derive(PartialEq)]
        enum Prefix {
            Long,
            Linkable,
            Reject,
        }
        let ordinary_call = |index: usize| {
            instructions[index].2 == Route::GeneralCall
                && matches!(
                    instructions[index].0.opcode(),
                    OpCode::Call | OpCode::CallWithReceiver | OpCode::CallVarargs
                )
        };
        let prefix = |index: usize| {
            for i in index..index + 8 {
                let Some((instr, pc, route)) = instructions.get(i) else {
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
                                instructions
                                    .binary_search_by_key(&target, |(_, p, _)| *p)
                                    .is_ok()
                            })
                        {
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
        let recursive_shape = instructions.iter().any(|(instr, _, _)| {
            matches!(
                instr.opcode(),
                OpCode::JumpTrue
                    | OpCode::JumpFalse
                    | OpCode::JumpToBooleanTrue
                    | OpCode::JumpToBooleanFalse
            )
        }) && (0..instructions.len()).any(|i| ordinary_call(i));
        // Short Linkable bodies (a call or return within the first
        // eight instructions) are function entries too: a chain
        // call enters them without a segment boundary, so the
        // segment-entry cost that justified rejecting plain short
        // wrappers no longer applies to the hot path. Ordinary
        // dispatch admission still thresholds them, and short-exit
        // cooldown plus native-entry clearing protect the segment
        // path; chain fill refuses a cooling site.
        let _ = (direct_link, link_short_functions, recursive_shape);
        let function_entry = tier.is_none()
            && instructions.first().is_some_and(|(_, pc, _)| *pc == 0)
            && prefix(0) != Prefix::Reject;
        let eligible = if is_function {
            entry == 0 && function_entry
        } else {
            osr_entries.binary_search(&entry).is_ok()
        };
        if !eligible {
            return None;
        }
        // All label relocations below are PC-relative jumps within this buffer;
        // no relocation depends on the eventual mapped address. This permits
        // resolving into a Vec at base zero before allocating executable memory.
        let has_helper = instructions.iter().any(|(_, _, route)| route.uses_helper());
        // A function-entry body can be entered by a chain call,
        // which relies on the pinned registers (RBX/R12/R13) and
        // the chained-return sequence; it is never a leaf body.
        let nonleaf =
            direct_gc || has_helper || collect_stats || direct_link || function_entry;
        // Persistent cache: helper identity is the position in this
        // list, constructed identically on store and load.
        // Helper identities are indices into this list on both
        // store and load; build it only on cache paths.
        let helper_identities = || -> [i64; 31] { [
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
            jit_bridge::jit_get_named_property_mega as *const () as i64,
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
            jit_bridge::jit_alloc_bytecode as *const () as i64,
        ] };
        let regcache_enabled = {
            static ENABLED: std::sync::OnceLock<bool> =
                std::sync::OnceLock::new();
            *ENABLED.get_or_init(|| {
                std::env::var("BRIMSTONE_JIT_REGCACHE")
                    .map(|value| value != "0")
                    .unwrap_or(true)
            })
        };
        // Skip all cache preparation when the opt-in disk cache is
        // disabled or the body carries plans (perf 9f53a6e2).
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
                u64::from(regcache_enabled),
                u64::from(dense_loops),
                // Generated-code ABI version (see history): 10 =
                // helper status 2 (done, but a collection ran).
                10,
            ];
            persistent_cache::key(function, &instructions, &flags)
        } else {
            None
        };
        // Bodies with inline plans embed closure addresses; they
        // must never round-trip through the persistent cache.
        if let Some(cache_key) = cache_key
            && let Some(mut cached) = persistent_cache::load(cache_key)
        {
            let mut relocatable = true;
            for &(offset, identity) in &cached.relocations {
                match helper_identities().get(identity as usize) {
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
                    if nonleaf { Prologue::Pinned } else { Prologue::Leaf },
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
                    code.epoch_sites = cached.epoch_sites;
                    if timing.is_some() {
                        eprintln!("jit-cache-hit id={id}");
                    }
                    code
                });
            }
        }
        let mut ops = VecAssembler::<dynasmrt::x64::X64Relocation>::new(0);
        // Helper calls go through a constant pool appended after the
        // code: `call QWORD [rip+disp32]` (6 bytes) instead of
        // `movabs rax, addr; call rax` (12). Pool entries are also
        // the relocation records for the persistent code cache: each
        // entry is rewritten with the current process's helper
        // address when cached code is loaded.
        let mut pool: Vec<i64> = Vec::new();
        let mut patch_sites: Vec<(usize, u32, u32, u32, u32, u32)> = Vec::new();
        let mut epoch_sites: Vec<EpochSite> = Vec::new();
        let mut pool_patches: Vec<(usize, usize)> = Vec::new();
        // Absolute helper addresses embedded by read stencils
        // (offset of the imm64, helper address).
        let mut relocations: Vec<(u32, i64)> = Vec::new();
        macro_rules! call_helper {
            ($addr:expr) => {{
                let addr = $addr;
                let index = match pool.iter().position(|&entry| entry == addr) {
                    Some(index) => index,
                    None => {
                        pool.push(addr);
                        pool.len() - 1
                    }
                };
                pool_patches.push((ops.offset().0 + 2, index));
                ops.extend([0xff, 0x15, 0, 0, 0, 0]);
            }};
        }
        // Release the inline allocation region's unused tail back to
        // the heap on segment exit, when the region is still current
        // (epoch matches) and nothing allocated past it (heap top is
        // exactly the region limit). Clobbers R8-R10 only; RAX/RDX
        // carry the packed exit. A no-op when no region is carved.
        macro_rules! emit_alloc_release {
            () => {{
                let skip = ops.new_dynamic_label();
                let cx_off = jit_bridge::cx_offset();
                let gc_epoch_off = jit_bridge::gc_epoch_offset();
                let heap_current_off = jit_bridge::heap_current_offset();
                let cur_off = jit_bridge::alloc_current_offset();
                let limit_off = jit_bridge::alloc_limit_offset();
                let epoch_off = jit_bridge::alloc_epoch_offset();
                dynasm!(ops
                    ; mov r8, QWORD [r12+cx_off]
                    ; mov r9, QWORD [r8+gc_epoch_off]
                    ; cmp QWORD [r12+epoch_off], r9 ; jne =>skip
                    ; mov r9, QWORD [r12+limit_off]
                    ; cmp QWORD [r8+heap_current_off], r9 ; jne =>skip
                    ; mov r9, QWORD [r12+cur_off]
                    ; mov QWORD [r8+heap_current_off], r9
                    ; mov QWORD [r12+limit_off], r9
                    ; =>skip);
            }};
        }
        let direct_link_stub = ops.new_dynamic_label();
        let labels: HashMap<usize, _> = instructions
            .iter()
            .map(|(_, p, _)| (*p, ops.new_dynamic_label()))
            .collect();
        let can_resume_at = |instr: &dyn Instruction, pc: usize, route: Route| {
            route.falls_through()
                || route == Route::Suspend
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
            Packed { label: dynasmrt::DynamicLabel, kind: u64, pc: usize, refund: i32 },
            Budget { label: dynasmrt::DynamicLabel, pc: usize, refund: i32 },
            Numeric {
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
                helper: i64,
                false_value: dynasmrt::DynamicLabel,
                truthy: dynasmrt::DynamicLabel,
            },
            StoreMiss {
                label: dynasmrt::DynamicLabel,
                combined: bool,
                can_resume: bool,
                successor: Option<dynasmrt::DynamicLabel>,
                after_pc: i32,
                pc: usize,
                effectful: i64,
                after: Option<dynasmrt::DynamicLabel>,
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
        let mut cold: Vec<ColdBlock> = Vec::new();
        // Subroutines for typed array elements, emitted once per body when a
        // dynamic read or store needs them.
        let mut typed_get: Option<dynasmrt::DynamicLabel> = None;
        let mut typed_set: Option<dynasmrt::DynamicLabel> = None;
        let trap = ops.new_dynamic_label();
        if nonleaf {
            // Every activation shares this prologue, including return
            // continuations. Push order fixes the saved slots the unwind
            // record describes: RBX +96, RBP +88, RSI +80, RDI +72,
            // R12 +64, R13 +56, R14 +48, R15 +40.
            dynasm!(ops ; .arch x64
                ; push rbx ; push rbp ; push rsi ; push rdi ; push r12 ; push r13 ; push r14 ; push r15 ; sub rsp, BYTE 40
                ; mov rbx, rcx ; mov r12, r8 ; mov r13, r9);
        }
        let target = i32::try_from(std::mem::offset_of!(JitHelperResult, resume_target)).ok()?;
        dynasm!(ops ; .arch x64 ; mov rax, QWORD [r9+target] ; jmp rax);
        // Backward jump targets are loop headers; align them to 16 bytes
        // so the hot loop does not straddle fetch windows.
        let backward_targets: std::collections::HashSet<usize> = instructions
            .iter()
            .filter_map(|(instr, pc, _)| {
                let delta = get_jump_offset(function, *instr)?;
                (delta < 0).then(|| pc.checked_add_signed(delta)).flatten()
            })
            .collect();
        // Budget strip-mining: a straight-line run of pure inline
        // instructions (no helper call, branch, or entry into the
        // middle) charges its whole length once at the head instead
        // of dec/js per instruction. Guard exits refund the unexecuted
        // tail so completed accounting stays exact; a budget exit at
        // the head refunds the whole run. Run length is capped well
        // below the minimum entry budget (64), so re-entry progresses.
        let jump_targets: std::collections::HashSet<usize> = instructions
            .iter()
            .filter_map(|(instr, pc, _)| {
                let delta = get_jump_offset(function, *instr)?;
                pc.checked_add_signed(delta)
            })
            .collect();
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
        // Per instruction: (charge at head, refund on guard exit).
        let mut budget_plan: Vec<(i32, i32)> = vec![(1, 0); instructions.len()];
        {
            let mut index = 0;
            while index < instructions.len() {
                if !pure(instructions[index].2) {
                    index += 1;
                    continue;
                }
                let mut end = index + 1;
                while end < instructions.len()
                    && end - index < 32
                    && pure(instructions[end].2)
                    && !jump_targets.contains(&instructions[end].1)
                    && osr_entries.binary_search(&instructions[end].1).is_err()
                {
                    end += 1;
                }
                let run_len = (end - index) as i32;
                if run_len > 1 {
                    for (pos, slot) in budget_plan[index..end].iter_mut().enumerate() {
                        *slot = (
                            if pos == 0 { run_len } else { 0 },
                            run_len - 1 - pos as i32,
                        );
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
        let mut fused_branch: std::collections::HashMap<usize, (usize, bool)> =
            Default::default();
        if !collect_stats {
            for index in 0..instructions.len().saturating_sub(2) {
                let (instr, _, route) = instructions[index];
                let (branch, branch_pc, branch_route) = instructions[index + 1];
                if route != Route::Relational
                    || branch_route != Route::Branch
                    || !matches!(branch.opcode(), OpCode::JumpTrue | OpCode::JumpFalse)
                    || instr.get_raw_operand_signed(0) != branch.get_raw_operand_signed(0)
                    || jump_targets.contains(&branch_pc)
                    || osr_entries.binary_search(&branch_pc).is_ok()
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
                fused_branch.insert(
                    index,
                    (target_pc, branch.opcode() == OpCode::JumpTrue),
                );
                budget_plan[index].0 += 1;
                budget_plan[index].1 += 1;
                budget_plan[index + 1].0 = 0;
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
        let mut dead_writes: std::collections::HashSet<usize> = Default::default();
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
                    if jump_targets.contains(next_pc)
                        || osr_entries.binary_search(next_pc).is_ok()
                        || next_route.uses_helper()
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
                    let reads_dest = (1..next.num_operands())
                        .any(|op| next.get_raw_operand_signed(op) == dest);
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
                && function
                    .constant_table_ptr()
                    .is_some_and(|table| {
                        table
                            .get_constant(instr.get_raw_operand_unsigned(1))
                            .is_double()
                    })
        };
        let is_smi_constant = |instr: &dyn Instruction| -> bool {
            instr.opcode() == OpCode::LoadConstant
                && function
                    .constant_table_ptr()
                    .is_some_and(|table| {
                        table
                            .get_constant(instr.get_raw_operand_unsigned(1))
                            .is_smi()
                    })
        };
        let is_length_name = |instr: &dyn Instruction| -> bool {
            instr.opcode() == OpCode::GetNamedProperty
                && function.constant_table_ptr().is_some_and(|table| {
                    let name =
                        table.get_constant(instr.get_raw_operand_unsigned(2));
                    name.is_string()
                        && name
                            .as_string()
                            .as_flat_if_available()
                            .is_some_and(|flat| flat.eq_str("length"))
                })
        };
        // Loop register cache (generalized loop contract, survey
        // item 6): one loop per body keeps loop-carried slots in
        // registers across the loop body -- SMI payloads and dense
        // length/elements in R11/RSI/RDI/RBP/R15, doubles in
        // XMM3/XMM4, read-only pointers raw -- behind an entry
        // guard at the loop head that backedges and internal
        // continue edges skip. Frame slots stay authoritative:
        // cached writes write through, cold helper resumes reload
        // and revalidate every cache register (a helper can run
        // JS, mutate aliased slots, grow/shrink the dense array,
        // or move objects), and guard failure exits the segment
        // at the head exactly like the previous single-slot SMI
        // contract and the double loop guard. The body whitelist
        // is the routes whose hot path is helper-free and whose
        // helper paths are cold blocks that resume through the
        // reload stub; calls, stores, and generic property access
        // disqualify the loop. Dense length+elements hoist
        // requires both sites on one read-only object slot.
        struct DenseHoist {
            object: i32,
            elem: CacheReg,
            len: CacheReg,
            length_sites: Vec<usize>,
            elem_sites: Vec<usize>,
        }
        struct LoopCache {
            head: usize,
            backedge: usize,
            head_pc: usize,
            smi: Vec<(i32, CacheReg)>,
            double: Vec<(i32, u8)>,
            // All double candidates (xmm-cached or slot-based),
            // for the guard conversion and double_known facts.
            double_candidates: Vec<i32>,
            pointer: Vec<(i32, CacheReg)>,
            dense: Option<DenseHoist>,
        }
        impl LoopCache {
            fn contains(&self, index: usize) -> bool {
                (self.head..=self.backedge).contains(&index)
            }
            fn smi_reg(&self, slot: i32) -> Option<CacheReg> {
                self.smi
                    .iter()
                    .find(|(s, _)| *s == slot)
                    .map(|(_, reg)| *reg)
            }
            fn double_xmm(&self, slot: i32) -> Option<u8> {
                self.double
                    .iter()
                    .find(|(s, _)| *s == slot)
                    .map(|(_, xmm)| *xmm)
            }
            fn pointer_reg(&self, slot: i32) -> Option<CacheReg> {
                self.pointer
                    .iter()
                    .find(|(s, _)| *s == slot)
                    .map(|(_, reg)| *reg)
            }
            fn is_cached(&self, slot: i32) -> bool {
                self.smi_reg(slot).is_some()
                    || self.double_xmm(slot).is_some()
                    || self.pointer_reg(slot).is_some()
            }
        }
        let mut loop_cache: Option<LoopCache> = None;
        if double_delay && regcache_enabled {
            #[derive(Default)]
            struct SlotInfo {
                reads: u32,
                writes: u32,
                seen: bool,
                first_read: bool,
                numeric_reads: u32,
                object_reads: u32,
                smi_bad: bool,
                double_bad: bool,
                has_numeric_write: bool,
                integer_evidence: bool,
                mov_sources: Vec<i32>,
            }
            'cache_outer: for backedge in 0..instructions.len() {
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
                let Ok(head) =
                    instructions.binary_search_by_key(&head_pc, |(_, p, _)| *p)
                else {
                    continue;
                };
                let body = &instructions[head..=backedge];
                if body.len() < 2 || body.len() > 64 {
                    continue;
                }
                // No entry into the body interior: segment entry,
                // OSR entries, and jumps from outside may only
                // reach the head guard.
                if (head + 1..=backedge).contains(&entry_index)
                    || osr_entries
                        .iter()
                        .any(|pc| *pc > head_pc && *pc <= jump_pc)
                {
                    continue;
                }
                for (index, (instr, pc, _)) in instructions.iter().enumerate() {
                    if (head..=backedge).contains(&index) {
                        continue;
                    }
                    let Some(target) = get_jump_offset(function, *instr)
                        .and_then(|delta| pc.checked_add_signed(delta))
                    else {
                        continue;
                    };
                    if target > head_pc && target <= jump_pc {
                        continue 'cache_outer;
                    }
                }
                // Body whitelist and dense site collection.
                let mut length_sites: Vec<(usize, i32)> = Vec::new();
                let mut elem_sites: Vec<(usize, i32)> = Vec::new();
                let mut whitelist = true;
                for (offset, (instr, _, route)) in body.iter().enumerate() {
                    let ok = match route {
                        Route::Mov
                        | Route::Immediate
                        | Route::Literal
                        | Route::Bitwise
                        | Route::BitNot
                        | Route::IncDec
                        | Route::AddSub
                        | Route::Mul
                        | Route::Relational
                        | Route::Compare
                        | Route::StrictCompare
                        | Route::LogNot
                        | Route::Branch
                        | Route::Jump
                        | Route::CheckEmpty => true,
                        Route::NumberBinary => matches!(
                            instr.opcode(),
                            OpCode::Div
                                | OpCode::DivImm
                                | OpCode::Rem
                                | OpCode::RemImm
                        ),
                        Route::SlotAccess => match instr.opcode() {
                            OpCode::LoadConstant => true,
                            OpCode::GetNamedProperty if is_length_name(*instr) => {
                                if let Some(object) = slot_of(*instr, 1) {
                                    length_sites.push((head + offset, object));
                                }
                                true
                            }
                            OpCode::GetProperty => {
                                if let Some(object) = slot_of(*instr, 1) {
                                    elem_sites.push((head + offset, object));
                                }
                                true
                            }
                            _ => false,
                        },
                        _ => false,
                    };
                    if !ok {
                        whitelist = false;
                        break;
                    }
                }
                if !whitelist {
                    continue;
                }
                // Dense hoist needs the length+elements pair on one
                // object slot; a lone site keeps the generic path
                // and disqualifies the loop (its inline helper
                // resume would bypass the reload stub).
                let dense_object = if length_sites.is_empty()
                    && elem_sites.is_empty()
                {
                    None
                } else if dense_loops
                    && !length_sites.is_empty()
                    && !elem_sites.is_empty()
                    && length_sites
                        .iter()
                        .chain(elem_sites.iter())
                        .all(|(_, object)| *object == length_sites[0].1)
                {
                    Some(length_sites[0].1)
                } else {
                    continue;
                };
                let imm_form = |instr: &dyn Instruction| {
                    matches!(
                        instr.opcode(),
                        OpCode::AddImm
                            | OpCode::SubImm
                            | OpCode::MulImm
                            | OpCode::DivImm
                            | OpCode::RemImm
                            | OpCode::BitAndImm
                            | OpCode::BitOrImm
                            | OpCode::BitXorImm
                            | OpCode::ShiftLeftImm
                            | OpCode::ShiftRightArithmeticImm
                            | OpCode::ShiftRightLogicalImm
                    )
                };
                // Slots produced by integer-domain operations, for
                // SMI-vs-double preference evidence.
                let mut integer_produced: std::collections::HashSet<i32> =
                    Default::default();
                let mut imm_slots: std::collections::HashSet<i32> =
                    Default::default();
                let mut const_double_slots: std::collections::HashSet<i32> =
                    Default::default();
                for (instr, _, route) in body {
                    let Some(dest) = slot_of(*instr, 0) else {
                        continue;
                    };
                    match route {
                        Route::Bitwise | Route::BitNot => {
                            integer_produced.insert(dest);
                        }
                        Route::NumberBinary
                            if matches!(
                                instr.opcode(),
                                OpCode::Rem | OpCode::RemImm
                            ) =>
                        {
                            integer_produced.insert(dest);
                        }
                        Route::SlotAccess
                            if matches!(
                                instr.opcode(),
                                OpCode::GetNamedProperty | OpCode::GetProperty
                            ) =>
                        {
                            integer_produced.insert(dest);
                        }
                        Route::Immediate => {
                            imm_slots.insert(dest);
                        }
                        Route::SlotAccess if is_double_constant(*instr) => {
                            const_double_slots.insert(dest);
                        }
                        _ => {}
                    }
                }
                // A slot written by anything but LoadImmediate is
                // not an immediate slot.
                for (instr, _, route) in body {
                    if *route != Route::Immediate
                        && !matches!(
                            route,
                            Route::Branch
                                | Route::Jump
                                | Route::CheckEmpty
                        )
                        && let Some(dest) = slot_of(*instr, 0)
                    {
                        imm_slots.remove(&dest);
                    }
                }
                let mut infos: std::collections::HashMap<i32, SlotInfo> =
                    Default::default();
                for (instr, _, route) in body {
                    // (slot, is_numeric, is_object) reads.
                    let mut reads: Vec<(i32, bool, bool)> = Vec::new();
                    let mut push_read = |op: usize, numeric: bool, object: bool| {
                        if let Some(slot) = slot_of(*instr, op) {
                            reads.push((slot, numeric, object));
                        }
                    };
                    match route {
                        Route::Mov => push_read(1, false, false),
                        Route::BitNot | Route::LogNot | Route::IncDec => {
                            push_read(0, true, false)
                        }
                        Route::AddSub
                        | Route::Mul
                        | Route::Bitwise
                        | Route::NumberBinary => {
                            push_read(1, true, false);
                            if !imm_form(*instr) {
                                push_read(2, true, false);
                            }
                        }
                        Route::Relational
                        | Route::Compare
                        | Route::StrictCompare => {
                            push_read(1, true, false);
                            push_read(2, true, false);
                        }
                        Route::Branch | Route::CheckEmpty => {
                            push_read(0, false, false)
                        }
                        Route::SlotAccess => match instr.opcode() {
                            OpCode::GetNamedProperty => {
                                push_read(1, false, true)
                            }
                            OpCode::GetProperty => {
                                push_read(1, false, true);
                                push_read(2, true, false);
                            }
                            _ => {}
                        },
                        _ => {}
                    }
                    let dest = match route {
                        Route::Branch
                        | Route::Jump
                        | Route::CheckEmpty => None,
                        _ => slot_of(*instr, 0),
                    };
                    for (slot, numeric, object) in &reads {
                        let info = infos.entry(*slot).or_default();
                        if !info.seen {
                            info.seen = true;
                            info.first_read = true;
                        }
                        info.reads += 1;
                        if *numeric {
                            info.numeric_reads += 1;
                        }
                        if *object {
                            info.object_reads += 1;
                        }
                        if matches!(
                            route,
                            Route::Bitwise
                                | Route::StrictCompare
                                | Route::Compare
                        ) || (*route == Route::NumberBinary
                            && matches!(
                                instr.opcode(),
                                OpCode::Rem | OpCode::RemImm
                            ))
                        {
                            info.integer_evidence = true;
                        }
                    }
                    if let Some(dest) = dest {
                        let info = infos.entry(dest).or_default();
                        if !info.seen {
                            info.seen = true;
                            info.first_read = false;
                        }
                        info.writes += 1;
                        match route {
                            Route::IncDec => {
                                info.has_numeric_write = true;
                                info.integer_evidence = true;
                            }
                            Route::AddSub | Route::Mul => {
                                info.has_numeric_write = true;
                                for op in [1, 2] {
                                    if op == 2 && imm_form(*instr) {
                                        continue;
                                    }
                                    if let Some(operand) = slot_of(*instr, op)
                                        && integer_produced.contains(&operand)
                                    {
                                        info.integer_evidence = true;
                                    }
                                }
                            }
                            Route::NumberBinary => match instr.opcode() {
                                OpCode::Div | OpCode::DivImm => {
                                    info.has_numeric_write = true;
                                    info.smi_bad = true;
                                }
                                OpCode::RemImm
                                    if instr.get_raw_operand_signed(2) != 0 =>
                                {
                                    info.double_bad = true;
                                    info.integer_evidence = true;
                                }
                                _ => {
                                    info.smi_bad = true;
                                    info.double_bad = true;
                                }
                            },
                            Route::Bitwise => {
                                info.double_bad = true;
                                info.integer_evidence = true;
                                if matches!(
                                    instr.opcode(),
                                    OpCode::ShiftRightLogical
                                        | OpCode::ShiftRightLogicalImm
                                ) {
                                    info.smi_bad = true;
                                }
                            }
                            Route::BitNot => {
                                info.double_bad = true;
                                info.integer_evidence = true;
                            }
                            Route::Immediate => {
                                info.double_bad = true;
                            }
                            Route::Mov => {
                                if let Some(source) = slot_of(*instr, 1) {
                                    info.mov_sources.push(source);
                                } else {
                                    info.smi_bad = true;
                                    info.double_bad = true;
                                }
                            }
                            Route::SlotAccess => match instr.opcode() {
                                OpCode::LoadConstant
                                    if is_double_constant(*instr) =>
                                {
                                    info.smi_bad = true;
                                }
                                OpCode::LoadConstant
                                    if is_smi_constant(*instr) =>
                                {
                                    info.double_bad = true;
                                }
                                OpCode::GetNamedProperty => {
                                    // Dense length: SMI by guard.
                                    info.double_bad = true;
                                    info.integer_evidence = true;
                                }
                                _ => {
                                    info.smi_bad = true;
                                    info.double_bad = true;
                                }
                            },
                            _ => {
                                info.smi_bad = true;
                                info.double_bad = true;
                            }
                        }
                    }
                }
                if let Some(object) = dense_object
                    && infos.get(&object).is_some_and(|info| info.writes > 0)
                {
                    continue;
                }
                // Mov-source fixpoints (greatest fixpoint: start
                // optimistic, remove failures; the entry guard
                // checks every cached slot, so Mov cycles are
                // sound).
                let mut smi_ok: std::collections::HashMap<i32, bool> = infos
                    .iter()
                    .map(|(slot, info)| (*slot, !info.smi_bad))
                    .collect();
                let mut double_ok: std::collections::HashMap<i32, bool> =
                    infos
                        .iter()
                        .map(|(slot, info)| (*slot, !info.double_bad))
                        .collect();
                loop {
                    let mut changed = false;
                    for (slot, info) in &infos {
                        if smi_ok[slot]
                            && !info.mov_sources.iter().all(|source| {
                                smi_ok.get(source).copied().unwrap_or(false)
                                    || imm_slots.contains(source)
                            })
                        {
                            smi_ok.insert(*slot, false);
                            changed = true;
                        }
                        if double_ok[slot]
                            && !info.mov_sources.iter().all(|source| {
                                double_ok
                                    .get(source)
                                    .copied()
                                    .unwrap_or(false)
                                    || const_double_slots.contains(source)
                            })
                        {
                            double_ok.insert(*slot, false);
                            changed = true;
                        }
                    }
                    if !changed {
                        break;
                    }
                }
                let carried = |info: &SlotInfo| info.first_read && info.writes > 0;
                // Preliminary double candidates drive the
                // double-known simulation used to validate write
                // operands (emission takes the double path only
                // when an operand is double-known at that point).
                let mut double_candidates: Vec<i32> = infos
                    .iter()
                    .filter(|(slot, info)| {
                        carried(info)
                            && info.numeric_reads > 0
                            && info.has_numeric_write
                            && info.object_reads == 0
                            && double_ok[slot]
                            && Some(**slot) != dense_object
                    })
                    .map(|(slot, _)| *slot)
                    .collect();
                double_candidates.sort_unstable();
                // Simulate emission double_known facts over the
                // body: reset to candidates at merges, clear and
                // restore candidates after helper routes.
                let candidate_set: std::collections::HashSet<i32> =
                    double_candidates.iter().copied().collect();
                let mut sim: Vec<std::collections::HashSet<i32>> =
                    Vec::with_capacity(body.len());
                let mut sim_known = candidate_set.clone();
                // Slots holding a number (double path taken by the
                // producer; the slot may hold a canonical SMI after
                // a cold resume, so consumers classify) and slots
                // holding a known double constant, mirroring the
                // emission number_known / const_double_known facts.
                let mut sim_number: std::collections::HashSet<i32> =
                    Default::default();
                let mut sim_const: std::collections::HashSet<i32> =
                    Default::default();
                for (instr, pc, route) in body.iter() {
                    if jump_targets.contains(pc) {
                        sim_known = candidate_set.clone();
                        sim_number.clear();
                        sim_const.clear();
                    }
                    let snapshot: std::collections::HashSet<i32> = sim_known
                        .union(&sim_number)
                        .copied()
                        .chain(sim_const.iter().copied())
                        .collect();
                    sim.push(snapshot.clone());
                    let dest = slot_of(*instr, 0);
                    if route.uses_helper()
                        && !matches!(
                            instr.opcode(),
                            OpCode::LoadConstant | OpCode::LoadFromScope
                        )
                    {
                        // AddSub/Mul/Div with a known-number operand
                        // take the double path; their dest is a
                        // known number for the next instruction.
                        let numeric_double = matches!(
                            route,
                            Route::AddSub | Route::Mul
                        ) || (*route == Route::NumberBinary
                            && matches!(
                                instr.opcode(),
                                OpCode::Div | OpCode::DivImm
                            ));
                        let operand_known = [1, 2].iter().any(|&op| {
                            !(op == 2 && imm_form(*instr))
                                && slot_of(*instr, op).is_some_and(
                                    |operand| snapshot.contains(&operand),
                                )
                        });
                        sim_known = candidate_set.clone();
                        sim_number.clear();
                        sim_const.clear();
                        if numeric_double
                            && operand_known
                            && let Some(dest) = dest
                        {
                            sim_number.insert(dest);
                        }
                    } else if let Some(dest) = dest {
                        let produces = is_double_constant(*instr)
                            || (*route == Route::Mov
                                && slot_of(*instr, 1).is_some_and(|source| {
                                    sim_known.contains(&source)
                                }))
                            || (matches!(route, Route::IncDec)
                                && sim_known.contains(&dest));
                        if produces {
                            sim_known.insert(dest);
                        } else {
                            sim_known.remove(&dest);
                        }
                        let number_produces = *route == Route::Mov
                            && slot_of(*instr, 1).is_some_and(|source| {
                                snapshot.contains(&source)
                            });
                        if number_produces {
                            sim_number.insert(dest);
                        } else {
                            sim_number.remove(&dest);
                        }
                        if is_double_constant(*instr) {
                            sim_const.insert(dest);
                        } else {
                            sim_const.remove(&dest);
                        }
                    }
                }
                // Final double candidates: every numeric write must
                // take the double path in emission (an operand
                // double-known in the simulation), so the slot
                // always holds a double encoding or canonical NaN.
                double_candidates.retain(|slot| {
                    body.iter().enumerate().all(|(offset, (instr, _, route))| {
                        if slot_of(*instr, 0) != Some(*slot) {
                            return true;
                        }
                        match route {
                            Route::AddSub | Route::Mul => {
                                [1, 2].iter().any(|&op| {
                                    !(op == 2 && imm_form(*instr))
                                        && slot_of(*instr, op).is_some_and(
                                            |operand| {
                                                sim[offset].contains(&operand)
                                            },
                                        )
                                })
                            }
                            Route::NumberBinary => {
                                slot_of(*instr, 1).is_some_and(|operand| {
                                    sim[offset].contains(&operand)
                                }) || (!imm_form(*instr)
                                    && slot_of(*instr, 2).is_some_and(
                                        |operand| {
                                            sim[offset].contains(&operand)
                                        },
                                    ))
                            }
                            _ => true,
                        }
                    })
                });
                if double_candidates.len() > 6 {
                    double_candidates.sort_by_key(|slot| {
                        let info = &infos[slot];
                        std::cmp::Reverse(info.reads * 2 + info.writes)
                    });
                    double_candidates.truncate(6);
                    double_candidates.sort_unstable();
                }
                let double_set: std::collections::HashSet<i32> =
                    double_candidates.iter().copied().collect();
                // SMI candidates: carried or read-only, SMI writes,
                // no object reads, and no numeric write with a
                // double-known operand (that write would store a
                // double). Ambiguous accumulators (also double
                // candidates) prefer SMI only with integer-domain
                // evidence; otherwise the double guard's
                // SMI-to-double conversion is the safer contract,
                // matching the previous double loop behavior.
                let mut smi_candidates: Vec<i32> = infos
                    .iter()
                    .filter(|(slot, info)| {
                        (carried(info)
                            || (info.writes == 0 && info.numeric_reads > 0))
                            && info.reads > 0
                            && info.object_reads == 0
                            && smi_ok[slot]
                            && Some(**slot) != dense_object
                            && (!double_set.contains(slot)
                                || info.integer_evidence)
                            && body.iter().enumerate().all(
                                |(offset, (instr, _, route))| {
                                    slot_of(*instr, 0) != Some(**slot)
                                        || !matches!(
                                            route,
                                            Route::AddSub | Route::Mul
                                        )
                                        || [1, 2].iter().all(|&op| {
                                            (op == 2 && imm_form(*instr))
                                                || slot_of(*instr, op)
                                                    .is_none_or(|operand| {
                                                        operand == **slot
                                                            || !sim[offset]
                                                            .contains(&operand)
                                                    })
                                        })
                                },
                            )
                    })
                    .map(|(slot, _)| *slot)
                    .collect();
                // SMI-preferred slots leave the double set.
                double_candidates
                    .retain(|slot| !smi_candidates.contains(slot));
                let score = |slot: &i32| {
                    let info = &infos[slot];
                    info.reads * 2 + info.writes
                };
                smi_candidates
                    .sort_by_key(|slot| (std::cmp::Reverse(score(slot)), *slot));
                let mut double_sorted = double_candidates.clone();
                double_sorted
                    .sort_by_key(|slot| (std::cmp::Reverse(score(slot)), *slot));
                let mut pointer_candidates: Vec<i32> = infos
                    .iter()
                    .filter(|(slot, info)| {
                        info.writes == 0
                            && info.reads > 0
                            && !smi_candidates.contains(slot)
                            && Some(**slot) != dense_object
                            && body.iter().any(|(instr, _, route)| {
                                matches!(
                                    route,
                                    Route::StrictCompare
                                        | Route::Compare
                                        | Route::Mov
                                ) && [1, 2].iter().any(|&op| {
                                    slot_of(*instr, op) == Some(**slot)
                                })
                            })
                    })
                    .map(|(slot, _)| *slot)
                    .collect();
                pointer_candidates
                    .sort_by_key(|slot| (std::cmp::Reverse(score(slot)), *slot));
                // Register assignment: dense hoist first (its sites
                // cannot fall back to generic emission inside the
                // body), then SMI, then pointer; doubles take
                // XMM3/XMM4, the rest stay slot-based candidates.
                let mut pool = vec![
                    CacheReg::Rsi,
                    CacheReg::Rdi,
                    CacheReg::Rbp,
                    CacheReg::R15,
                    CacheReg::R11,
                ];
                let dense = dense_object.map(|object| DenseHoist {
                    object,
                    elem: pool.remove(0),
                    len: pool.remove(0),
                    length_sites: length_sites
                        .iter()
                        .map(|(index, _)| *index)
                        .collect(),
                    elem_sites: elem_sites
                        .iter()
                        .map(|(index, _)| *index)
                        .collect(),
                });
                let mut smi: Vec<(i32, CacheReg)> = Vec::new();
                for slot in &smi_candidates {
                    if pool.is_empty() {
                        break;
                    }
                    smi.push((*slot, pool.remove(0)));
                }
                let mut pointer: Vec<(i32, CacheReg)> = Vec::new();
                for slot in &pointer_candidates {
                    if pool.is_empty() {
                        break;
                    }
                    pointer.push((*slot, pool.remove(0)));
                }
                let double: Vec<(i32, u8)> = double_sorted
                    .iter()
                    .take(2)
                    .enumerate()
                    .map(|(index, slot)| (*slot, 3 + index as u8))
                    .collect();
                let benefit: u32 = smi.iter().map(|(slot, _)| score(slot)).sum::<u32>()
                    + pointer
                        .iter()
                        .map(|(slot, _)| score(slot))
                        .sum::<u32>()
                    + double.iter().map(|(slot, _)| score(slot)).sum::<u32>()
                    + dense.as_ref().map_or(0, |dense| {
                        (dense.length_sites.len() + dense.elem_sites.len())
                            as u32
                            * 4
                    });
                if benefit < 3
                    || (smi.is_empty() && double.is_empty() && dense.is_none())
                {
                    continue;
                }
                loop_cache = Some(LoopCache {
                    head,
                    backedge,
                    head_pc,
                    smi,
                    double,
                    double_candidates,
                    pointer,
                    dense,
                });
                break;
            }
        }
        // The cache registers are saved by the pinned prologue; a
        // leaf body has none, so it cannot carry a cache.
        if !nonleaf {
            loop_cache = None;
        }
        // A dead write to a cached slot would leave the register
        // stale; keep those writes.
        if let Some(cache) = &loop_cache {
            dead_writes.retain(|index| {
                slot_of(instructions[*index].0, 0)
                    .is_none_or(|slot| !cache.is_cached(slot))
            });
        }
        // Fused compare-branch backedges skip the loop head, so
        // move the head charge onto the relational.
        if let Some(cache) = &loop_cache {
            for index in cache.head..=cache.backedge {
                if let Some(&(target_pc, _)) = fused_branch.get(&index)
                    && target_pc == cache.head_pc
                {
                    let head_charge = budget_plan[cache.head].0;
                    budget_plan[index].0 += head_charge;
                    budget_plan[index].1 += head_charge;
                }
            }
        }
        // (head index, backedge index, head pc, candidate slots)
        // With a loop register cache, the double candidates are the
        // cache analysis's; otherwise the standalone double loop
        // analysis below runs as before.
        let mut double_loop: Option<(usize, usize, usize, Vec<i32>)> =
            loop_cache.as_ref().and_then(|cache| {
                (!cache.double_candidates.is_empty()).then(|| {
                    (
                        cache.head,
                        cache.backedge,
                        cache.head_pc,
                        cache.double_candidates.clone(),
                    )
                })
            });
        if double_delay && loop_cache.is_none() {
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
                let Ok(head) =
                    instructions.binary_search_by_key(&head_pc, |(_, p, _)| *p)
                else {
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
                if osr_entries
                    .iter()
                    .any(|pc| *pc > head_pc && *pc <= jump_pc)
                {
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
                let mut numeric_dests: std::collections::HashSet<i32> =
                    Default::default();
                let mut const_dests: std::collections::HashSet<i32> =
                    Default::default();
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
                                Route::Branch
                                    | Route::Jump
                                    | Route::Relational
                                    | Route::CheckEmpty
                            );
                        if !seen {
                            // First occurrence decides carried vs temp.
                            let read_ops: &[usize] = match route {
                                Route::AddSub | Route::Mul | Route::Relational
                                | Route::NumberBinary => &[1, 2],
                                Route::Mov => &[1],
                                _ => &[],
                            };
                            if read_ops
                                .iter()
                                .any(|&op| slot_of(*instr, op) == Some(slot))
                            {
                                first_is_read = true;
                                seen = true;
                            } else if is_write {
                                seen = true;
                            }
                        }
                        if matches!(
                            route,
                            Route::AddSub | Route::Mul | Route::Relational
                        ) && [1, 2]
                            .iter()
                            .any(|&op| slot_of(*instr, op) == Some(slot))
                        {
                            numeric_read = true;
                        }
                        if is_write {
                            match route {
                                Route::AddSub | Route::Mul => numeric_write = true,
                                Route::NumberBinary
                                    if matches!(
                                        instr.opcode(),
                                        OpCode::Div | OpCode::DivImm
                                    ) =>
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
            let mut may_double: std::collections::HashSet<i32> = Default::default();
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
                                slot_of(*instr, op)
                                    .is_some_and(|s| may_double.contains(&s))
                            }))
                        || (matches!(route, Route::NumberBinary)
                            && matches!(instr.opcode(), OpCode::Div | OpCode::DivImm)
                            && slot_of(*instr, 1)
                                .is_some_and(|s| may_double.contains(&s)))
                        || (matches!(route, Route::IncDec)
                            && may_double.contains(&dest));
                    if produces && may_double.insert(dest) {
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
            let mut set: std::collections::HashSet<i32> = Default::default();
            if let Some((_, _, _, candidates)) = &double_loop {
                set.extend(candidates.iter().copied());
            }
            for (instr, _, route) in &instructions {
                let Some(dest) = slot_of(*instr, 0) else {
                    continue;
                };
                let delayed = (matches!(route, Route::AddSub | Route::Mul)
                    && [1, 2].iter().any(|&op| {
                        slot_of(*instr, op).is_some_and(|s| may_double.contains(&s))
                    }))
                    || (matches!(route, Route::NumberBinary)
                        && matches!(instr.opcode(), OpCode::Div | OpCode::DivImm)
                        && slot_of(*instr, 1)
                            .is_some_and(|s| may_double.contains(&s)))
                    || (matches!(route, Route::Mov)
                        && slot_of(*instr, 1)
                            .is_some_and(|s| may_double.contains(&s)))
                    || (matches!(route, Route::IncDec) && may_double.contains(&dest));
                if delayed {
                    set.insert(dest);
                }
            }
            noncanonical_global = set.into_iter().collect();
            noncanonical_global.sort_unstable();
        }
        let has_backward_jump = instructions.iter().any(|(instr, pc, _)| {
            get_jump_offset(function, *instr)
                .and_then(|delta| pc.checked_add_signed(delta))
                .is_some_and(|target| target < *pc)
        });
        // Some instructions of a cache loop put all slots in canonical form
        // first. A double candidate with an integral value then holds a SMI, so
        // its slot is only known to hold a number. (The XMM registers and the
        // checks at the loop head and after a cold resume are not affected.)
        let cache_canonicalizes = loop_cache.as_ref().is_some_and(|cache| {
            instructions[cache.head..=cache.backedge].iter().any(|(instr, _, route)| {
                matches!(
                    route,
                    Route::Compare | Route::StrictCompare | Route::LogNot | Route::Numeric
                ) || matches!(instr.opcode(), OpCode::Rem | OpCode::RemImm | OpCode::Exp)
            })
        });
        let mut cache_body_label: Option<dynasmrt::DynamicLabel> = None;
        let mut double_body_label: Option<dynasmrt::DynamicLabel> = None;
        // Cold-resume reload stubs for the loop register cache:
        // (stub label, successor label, successor pc). Emitted
        // after the cold blocks.
        let mut reload_stubs: Vec<(
            dynasmrt::DynamicLabel,
            dynasmrt::DynamicLabel,
            usize,
        )> = Vec::new();
        // Block-local operand facts for the register cache:
        // slots holding a known literal (null/bool/undefined/
        // empty bits), the dense length destination (value in the
        // hoist length register), and the dense element destination
        // (bits in R8, immediate consumer only). All discarded at
        // merges; length/elem also die on helper routes and
        // canonicalization escapes, which clobber R8/R9.
        let mut literal_known: std::collections::HashMap<i32, i64> =
            Default::default();
        let mut length_fact: Option<(i32, CacheReg)> = None;
        let mut elem_fact: Option<(i32, usize)> = None;
        #[derive(Clone, Copy, PartialEq)]
        enum OperandSrc {
            Cached(CacheReg),
            Length(CacheReg),
            Elem,
            Imm(i32),
            Slot(i32),
        }
        // Block-local known-type facts (lightweight LBBV): slots
        // proven SMI/bool by the immediately preceding straight-line
        // code skip their tag check. Facts are discarded at every
        // jump target and OSR entry (merge points), and a slot's
        // fact is dropped when an instruction writes it with an
        // unproven type. Frame slots stay authoritative, so a wrong
        // fact would be a miscompile -- producers below are only
        // operations whose result type is unconditional.
        let mut smi_known: std::collections::HashSet<i32> = Default::default();
        let mut bool_known: std::collections::HashSet<i32> = Default::default();
        // Slots holding a known immediate (LoadImmediate + LessThan
        // is the most frequent pair in compiled code): consumers
        // compare/operate against the immediate directly, the
        // supernode effect without a fused stencil.
        let mut imm_known: std::collections::HashMap<i32, i32> = Default::default();
        // Same-block property-read CSE (garuby ivar-2 analogue):
        // (object slot, cache index) -> slot holding the value.
        // Only the most recent read is kept, because a miss helper
        // (getter) could mutate other properties; any helper,
        // store, or call clears it.
        let mut cse_reads: std::collections::HashMap<(i32, usize), i32> = Default::default();
        let getter_plans = |pc: usize| {
            inline_plans.iter().filter(move |(plan_pc, _, plan)| {
                *plan_pc == pc
                    && plan.via == PlanVia::Getter
                    && tier.is_none()
                    && !collect_stats
                    && id < 0xff_ffff
            })
        };
        // Slots proven to hold a double encoding (or canonical
        // NaN), possibly non-canonical; and slots currently holding
        // a delayed-canonicalization result in emission order.
        let mut double_known: std::collections::HashSet<i32> = Default::default();
        // Slots holding a known number whose encoding is not
        // proven (a double-path arithmetic temp; a cold resume may
        // have stored a canonical SMI). Consumers take the double
        // path and classify the operand.
        let mut number_known: std::collections::HashSet<i32> = Default::default();
        // Slots holding a known double constant (bits), so numeric
        // consumers load the constant into XMM directly.
        let mut const_double_known: std::collections::HashMap<i32, i64> =
            Default::default();
        let mut noncanonical: std::collections::HashSet<i32> = Default::default();
        for (index, &(instr, pc, route)) in instructions.iter().enumerate() {
            let label = labels[&pc];
            let in_cache = loop_cache
                .as_ref()
                .is_some_and(|cache| cache.contains(index));
            // Inside a cache loop body, emission is manual
            // (Codegen::A): stencils may clobber R11, a cache
            // register, and the manual paths are the ones wired
            // to consume cache registers.
            let codegen = if in_cache { Codegen::A } else { codegen };
            if index == 0
                || jump_targets.contains(&pc)
                || osr_entries.binary_search(&pc).is_ok()
            {
                // Inside a cache loop the SMI slots stay SMI at
                // every merge (entry guard + SMI-only writes +
                // reload revalidation after cold helpers).
                smi_known = match &loop_cache {
                    Some(cache) if cache.contains(index) => {
                        cache.smi.iter().map(|(slot, _)| *slot).collect()
                    }
                    _ => Default::default(),
                };
                bool_known.clear();
                imm_known.clear();
                cse_reads.clear();
                const_double_known.clear();
                number_known.clear();
                literal_known.clear();
                length_fact = None;
                elem_fact = None;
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
            if osr_entries.binary_search(&pc).is_ok() {
                entries.push(EntrySite::new(pc, false, ops.offset().0));
            }
            if pc == 0 && function_entry {
                entries.push(EntrySite::new(pc, true, ops.offset().0));
            }
            let budget = ops.new_dynamic_label();
            let fallback = ops.new_dynamic_label();
            let unsupported = ops.new_dynamic_label();
            if index > 0 && tier.is_none() && ordinary_call(index - 1) {
                match prefix(index) {
                    Prefix::Long => continuations.push((pc, ops.offset().0)),
                    Prefix::Linkable if direct_link => {
                        direct_continuations.push((pc, ops.offset().0))
                    }
                    _ => {}
                }
            }
            if backward_targets.contains(&pc) {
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
            if let Some(cache) = &loop_cache
                && index == cache.head
            {
                // Register-cache entry guard: double candidates
                // convert SMI to double encoding in place (the
                // cold exit canonicalizes back if a later check
                // fails), SMI/pointer slots load with a tag check,
                // the dense hoist validates shape/kind/length, and
                // XMM cache registers load from their slots.
                // Backedges and internal continue edges jump to
                // the body label, skipping this.
                let body_label = ops.new_dynamic_label();
                cache_body_label = Some(body_label);
                for &slot in &cache.double_candidates {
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
                for &(slot, reg) in &cache.smi {
                    emit_cache_load_smi(&mut ops, reg, slot, fallback);
                }
                for &(slot, reg) in &cache.pointer {
                    emit_cache_load_pointer(&mut ops, reg, slot, fallback);
                }
                if let Some(dense) = &cache.dense {
                    emit_dense_hoist_guard(
                        &mut ops,
                        dense.object,
                        dense.elem,
                        dense.len,
                        fallback,
                    );
                }
                for &(slot, xmm) in &cache.double {
                    emit_load_double_cache(&mut ops, slot, xmm);
                }
                dynasm!(ops ; =>body_label);
            }
            if loop_cache.is_none()
                && let Some((head, _, _, candidates)) = &double_loop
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
            // Register-cache operand sources: where a SMI operand
            // slot's payload can be read without a slot load/tag
            // check. Length/elem/payload are block-local facts;
            // cached slots are live across the whole loop body.
            let numeric_slow = if matches!(route, Route::AddSub | Route::Mul | Route::Relational) {
                ops.new_dynamic_label()
            } else {
                fallback
            };
            // Numeric miss resume (see ColdBlock::NumericMiss).
            // Excluded inside the register-cache loop and the
            // double loop: the helper can run JS (valueOf) and
            // store a non-number result, which would break the
            // register / double facts those contracts carry across
            // the backedge (cold numeric resumes reload instead).
            // Stats mode keeps the guard exit so exit profiles
            // stay comparable.
            let numeric_miss = if tier.is_none()
                && !collect_stats
                && matches!(
                    route,
                    Route::AddSub | Route::Mul | Route::Relational | Route::NumberBinary
                )
                && !in_cache
                && !double_loop
                    .as_ref()
                    .is_some_and(|(head, backedge, _, _)| (*head..=*backedge).contains(&index))
                && instructions.get(index + 1).is_some_and(|(instr, pc, route)| {
                    can_resume_at(*instr, *pc, *route)
                }) {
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
            // store a double even if its operands turned out to be SMIs,
            // for example because the register cache holds them as SMIs.
            let must_double = |slot: i32| {
                double_delay
                    && double_loop.as_ref().is_some_and(|(head, backedge, _, slots)| {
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
                        // Dense hoist sites run no helper/JS and
                        // observe no slot values.
                        let hoist_site = in_cache
                            && loop_cache.as_ref().is_some_and(|cache| {
                                cache.dense.as_ref().is_some_and(|dense| {
                                    dense.length_sites.contains(&index)
                                        || dense.elem_sites.contains(&index)
                                })
                            });
                        !hoist_site
                            && !matches!(
                                instr.opcode(),
                                OpCode::LoadConstant
                                    | OpCode::LoadFromScope
                            )
                    }
                    Route::ScopeOp => instr.opcode() != OpCode::PopScope,
                    Route::NumberBinary => {
                        !matches!(instr.opcode(), OpCode::Div | OpCode::DivImm)
                    }
                    _ => false,
                };
                if escape {
                    // Canonicalization clobbers R8/R9.
                    elem_fact = None;
                    if has_backward_jump {
                        emit_canonicalize_slots(&mut ops, &noncanonical_global);
                    } else {
                        let mut slots: Vec<i32> =
                            noncanonical.iter().copied().collect();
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
                    && !(in_cache
                        && loop_cache
                            .as_ref()
                            .is_some_and(|cache| cache.is_cached(condition)))
                {
                    // Truthiness of NaN/+-0 needs the canonical form.
                    emit_canonicalize_slots(&mut ops, &[condition]);
                    noncanonical.remove(&condition);
                    double_known.remove(&condition);
                }
            }
            let (length_fact_now, elem_fact_now) = (length_fact, elem_fact);
            let operand_src = |slot: i32| -> OperandSrc {
                if in_cache
                    && let Some(reg) =
                        loop_cache.as_ref().and_then(|cache| cache.smi_reg(slot))
                {
                    OperandSrc::Cached(reg)
                } else if elem_fact_now
                    .is_some_and(|(dest, producer)| {
                        dest == slot && producer + 1 == index
                    })
                {
                    OperandSrc::Elem
                } else if let Some((dest, reg)) = length_fact_now
                    && dest == slot
                {
                    OperandSrc::Length(reg)
                } else if let Some(&imm) = imm_known.get(&slot) {
                    OperandSrc::Imm(imm)
                } else {
                    OperandSrc::Slot(slot)
                }
            };
            let smi_cache_reg = |slot: i32| -> Option<CacheReg> {
                if in_cache {
                    loop_cache.as_ref().and_then(|cache| cache.smi_reg(slot))
                } else {
                    None
                }
            };
            let double_xmm_of = |slot: i32| -> Option<u8> {
                if in_cache {
                    loop_cache
                        .as_ref()
                        .and_then(|cache| cache.double_xmm(slot))
                } else {
                    None
                }
            };
            // Load an operand source payload into R9D (to_r10 false)
            // or R10D, branching to $miss for a non-SMI element/slot.
            macro_rules! load_src {
                ($src:expr, $to_r10:expr, $miss:ident) => {{
                    match $src {
                        OperandSrc::Cached(reg) | OperandSrc::Length(reg) => {
                            emit_cache_mov_scratch(
                                &mut ops,
                                reg,
                                $to_r10,
                                false,
                            );
                        }
                        OperandSrc::Elem => {
                            dynasm!(ops ; mov rax, r8 ; shr rax, BYTE 48
                                ; cmp eax, smi_tag ; jne =>$miss);
                            if $to_r10 {
                                dynasm!(ops ; mov r10d, r8d);
                            } else {
                                dynasm!(ops ; mov r9d, r8d);
                            }
                        }
                        OperandSrc::Imm(value) => {
                            if $to_r10 {
                                dynasm!(ops ; mov r10d, value);
                            } else {
                                dynasm!(ops ; mov r9d, value);
                            }
                        }
                        OperandSrc::Slot(slot) => {
                            if $to_r10 {
                                load_smi!(slot, r10, $miss);
                            } else {
                                load_smi!(slot, r9, $miss);
                            }
                        }
                    }
                }};
            }
            // Load lhs into R9D and rhs into R10D.
            macro_rules! load_operands {
                ($l:expr, $r:expr, $miss:ident) => {{
                    let lsrc = operand_src($l);
                    let rsrc = operand_src($r);
                    load_src!(lsrc, false, $miss);
                    load_src!(rsrc, true, $miss);
                }};
            }
            // Store an R9D SMI result to dest, updating its cache
            // register when it has one. Clobbers RAX.
            macro_rules! store_smi_dest {
                ($d:expr) => {{
                    let d = $d;
                    if let Some(reg) = smi_cache_reg(d) {
                        emit_cache_mov_scratch(&mut ops, reg, false, true);
                        emit_cache_store_tagged(&mut ops, reg, d);
                    } else {
                        dynasm!(ops ; mov rax, QWORD tag ; or rax, r9
                            ; mov QWORD [rcx+d], rax);
                    }
                }};
            }
            // Double slots that may hold a SMI, see `cache_canonicalizes`.
            let maybe_canonical = |slot: i32| cache_canonicalizes && must_double(slot);
            // Double operand classification, preferring the XMM
            // cache register over a slot load.
            macro_rules! double_operand {
                ($slot:expr) => {{
                    let slot = $slot;
                    if let Some(xmm) = double_xmm_of(slot) {
                        DoubleOperand::Cached(xmm)
                    } else if let Some(&bits) = const_double_known.get(&slot) {
                        DoubleOperand::ConstDouble(bits)
                    } else if double_known.contains(&slot) && !maybe_canonical(slot) {
                        DoubleOperand::Proven(slot)
                    } else if let Some(&imm) = imm_known.get(&slot) {
                        DoubleOperand::Imm(imm)
                    } else {
                        DoubleOperand::Unknown(slot)
                    }
                }};
            }
            // Cold-block resume target: inside a cache loop, resume
            // through a reload stub that revalidates every cache
            // register from its authoritative slot.
            macro_rules! resume_after {
                () => {{
                    instructions.get(index + 1).map(|(_, next_pc, _)| {
                        if in_cache {
                            let stub = ops.new_dynamic_label();
                            reload_stubs
                                .push((stub, labels[next_pc], *next_pc));
                            stub
                        } else {
                            labels[next_pc]
                        }
                    })
                }};
            }
            match route {
                Route::CheckEmpty => {
                    let slot = reg(0)?;
                    if in_cache
                        && loop_cache
                            .as_ref()
                            .is_some_and(|cache| cache.is_cached(slot))
                    {
                        // A cached SMI/double/pointer is never the
                        // empty sentinel.
                        if instr.opcode() == OpCode::CheckSuperAlreadyCalled {
                            dynasm!(ops ; jmp =>fallback);
                        }
                    } else {
                        dynasm!(ops ; mov rax, QWORD [rcx+slot] ; shr rax, BYTE 48
                            ; cmp eax, 0x8005);
                        if instr.opcode() == OpCode::CheckSuperAlreadyCalled {
                            dynasm!(ops ; jne =>fallback);
                        } else {
                            dynasm!(ops ; je =>fallback);
                        }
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
                                ; mov r9, QWORD [r12+table_off]
                                ; mov r10, QWORD key
                                ; cmp QWORD [r9+entry_off], r10 ; jne =>slow
                                ; test DWORD [r9+entry_off+32], 0x200000 ; jz =>slow
                                ; cmp QWORD [r9+entry_off+8], r8 ; jne =>slow
                                ; mov rax, QWORD [r9+entry_off+16]
                                ; mov QWORD [rcx+dest], rax ; jmp =>done
                                ; =>slow
                                ; mov r14d, edx
                                ; mov rcx, r12 ; mov edx, dest
                                ; mov r8d, source ; mov r9, QWORD packed
                                );
                                call_helper!(helper);
                                dynasm!(ops
                                ; mov rcx, rbx ; mov edx, r14d
                                ; test eax, eax ; jz =>fallback
                                ; =>done);
                        } else {
                            dynasm!(ops ; mov r14d, edx
                                ; mov rcx, r12 ; mov edx, dest
                                ; mov r8d, source ; mov r9, QWORD packed
                                );
                                call_helper!(helper);
                                dynasm!(ops
                                ; mov rcx, rbx ; mov edx, r14d
                                ; test eax, eax ; jz =>fallback);
                        }
                    } else if instr.opcode() == OpCode::CheckIteratorResultObject
                        && tier.is_none()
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
                        relocations.push((ops.offset().0 as u32 + 25, helper));
                        c_read(&mut ops, a, b, c, helper, fallback);
                    } else {
                        dynasm!(ops ; mov r14d, edx
                            ; mov rcx, r12 ; mov edx, a ; mov r8d, b ; mov r9d, c
                            );
                            call_helper!(helper);
                            dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
                            ; test eax, eax ; jz =>fallback);
                    }
                    }
                }
                Route::SlotAccess => {
                    let dest = reg(0)?;
                    // Dense hoist sites: length writes the hoisted
                    // length register through to the destination
                    // slot and records the length fact; element
                    // loads bounds-check against the hoisted length
                    // and read through the hoisted elements pointer,
                    // missing to the segment exit (holes, out of
                    // bounds, non-SMI key) so the interpreter and a
                    // fresh guard handle every other case.
                    let hoist = if in_cache {
                        loop_cache.as_ref().and_then(|cache| {
                            cache.dense.as_ref().and_then(|dense| {
                                if dense.length_sites.contains(&index) {
                                    Some((dense, true))
                                } else if dense.elem_sites.contains(&index) {
                                    Some((dense, false))
                                } else {
                                    None
                                }
                            })
                        })
                    } else {
                        None
                    };
                    if let Some((dense, is_length)) = hoist {
                        if is_length {
                            emit_cache_store_tagged(&mut ops, dense.len, dest);
                            if let Some(reg) = smi_cache_reg(dest) {
                                emit_cache_mov_scratch(
                                    &mut ops,
                                    dense.len,
                                    false,
                                    false,
                                );
                                emit_cache_mov_scratch(
                                    &mut ops,
                                    reg,
                                    false,
                                    true,
                                );
                            }
                            length_fact = Some((dest, dense.len));
                        } else {
                            let key = reg(2)?;
                            load_src!(operand_src(key), false, fallback);
                            // Drop the tag that a slot load leaves.
                            dynasm!(ops ; mov r9d, r9d);
                            emit_dense_hoist_elem(
                                &mut ops,
                                dense.elem,
                                dense.len,
                                dest,
                                fallback,
                            );
                            elem_fact = Some((dest, index));
                        }
                    } else if instr.opcode() == OpCode::LoadConstant
                        && (smi_cache_reg(dest).is_some()
                            || double_xmm_of(dest).is_some())
                    {
                        // Cached constant load: slot copy as usual,
                        // cache register from the constant value.
                        let const_index = instr.get_raw_operand_unsigned(1);
                        let data_off =
                            crate::runtime::bytecode::constant_table::CONSTANT_TABLE_DATA_OFFSET
                                as i32;
                        let const_index_i32 = const_index as i32;
                        dynasm!(ops ; mov rax, QWORD [rcx+32]
                            ; mov rax, QWORD [rax+const_index_i32*8+data_off]
                            ; mov QWORD [rcx+dest], rax);
                        if let Some(reg) = smi_cache_reg(dest) {
                            // SMI constant by classification: payload
                            // is the low 32 bits of the loaded value.
                            dynasm!(ops ; mov r9d, eax);
                            emit_cache_mov_scratch(
                                &mut ops,
                                reg,
                                false,
                                true,
                            );
                        }
                        if let Some(xmm) = double_xmm_of(dest) {
                            emit_load_double_cache(&mut ops, dest, xmm);
                        }
                    } else {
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
                        if let Some((_, successor_pc, _)) = instructions.get(index + 1)
                            && let Some(successor) = labels.get(successor_pc)
                        {
                            for (_, patch_key, plan) in getter_plans(pc) {
                                emit_getter_plan(
                                    &mut ops, plan, id, pc, *patch_key, dest, object, None,
                                    *successor, &mut patch_sites,
                                );
                            }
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
                        let packed = (cache_index as u64)
                            | ((pc as u64) << 20)
                            | (ic_id << 40);
                        let packed = packed as i64;
                        if tier.is_none() && !collect_stats && ic_id != 0xff_ffff {
                            // Inline-cache check: receiver must be a pointer
                            // whose shape matches the entry for this site;
                            // proto entries also validate the guard cell.
                            // Object layout: shape at +0, named properties
                            // at +8. Entry layout is IcEntry in jit_state.
                            let slow = ops.new_dynamic_label();
                            let done = ops.new_dynamic_label();
                            let external = ops.new_dynamic_label();
                            let length = ops.new_dynamic_label();
                            let array_length = ops.new_dynamic_label();
                            let own = ops.new_dynamic_label();
                            let check = ops.new_dynamic_label();
                            let second = ops.new_dynamic_label();
                            // Eight-way cache: aligned slot group,
                            // r11d counts the ways tried.
                            let slot = (jit_bridge::ic_slot(id, pc) & !7) as i32;
                            let entry_off = slot * 40;
                            let table_off = jit_bridge::ic_table_offset();
                            let key = ((id << 32) | pc as u64) as i64;
                            let true_bits = Value::bool(true).as_raw_bits() as i64;
                            let dense_kind =
                                crate::runtime::HeapItemKind::DenseArrayProperties as i8;
                            let done_restore = ops.new_dynamic_label();
                            let read_miss_restore = ops.new_dynamic_label();
                            let name_index = instr.get_raw_operand_unsigned(2) as i32;
                            let data_off =
                                crate::runtime::bytecode::constant_table::CONSTANT_TABLE_DATA_OFFSET
                                    as i32;
                            let mega_helper =
                                jit_bridge::jit_get_named_property_mega as *const () as i64;
                            let site = ((pc as u64) | (id << 20)) as i64;
                            let slots =
                                ((dest as u32 as u64) | ((object as u32 as u64) << 32)) as i64;
                            // Epoch read prelude (repatching v2):
                            // initially the own-inline guard form
                            // with zeroed shape immediate (always
                            // miss), in a region reserved at the
                            // longest variant size and NOP-padded
                            // after the done jump. On IC fill the
                            // bridge rewrites the whole region to
                            // the own/external/proto/primitive
                            // form for the filled entry; proto and
                            // primitive forms check the guard
                            // shape's validity epoch word instead
                            // of walking the IC and chasing the
                            // boxed guard cell.
                            let epoch_region = ops.offset().0 as u32;
                            {
                                let patched_miss = ops.new_dynamic_label();
                                dynasm!(ops
                                    ; mov rax, QWORD [rcx+object]
                                    ; mov r8, rax ; shr r8, BYTE 48
                                    ; test r8d, r8d);
                                let jne1 = ops.offset().0 as u32 + 2;
                                dynasm!(ops
                                    ; jnz =>slow
                                    ; mov r8, QWORD [rax]
                                    ; mov r10, QWORD 0);
                                dynasm!(ops ; cmp r8, r10);
                                let jne2 = ops.offset().0 as u32 + 2;
                                dynasm!(ops
                                    ; jne =>slow
                                    ; mov rax, QWORD [rax+256]
                                    ; mov QWORD [rcx+dest], rax ; jmp =>done);
                                let emitted = ops.offset().0 as u32 - epoch_region;
                                debug_assert!(emitted <= EPOCH_READ_REGION_LEN);
                                ops.extend(std::iter::repeat_n(
                                    0x90,
                                    (EPOCH_READ_REGION_LEN - emitted) as usize,
                                ));
                                dynasm!(ops ; =>patched_miss);
                                let ic_entry = ops.offset().0 as u32;
                                epoch_sites.push(EpochSite {
                                    pc,
                                    region: epoch_region,
                                    len: EPOCH_READ_REGION_LEN,
                                    obj: object,
                                    dest,
                                    slow: 0,
                                    done: 0,
                                    ic_entry,
                                    initial_jne: [jne1, jne2],
                                    kind: std::cell::Cell::new(EPOCH_KIND_NONE),
                                    flipped: std::cell::Cell::new(false),
                                });
                            }
                            dynasm!(ops
                                ; mov rax, QWORD [rcx+object]
                                ; mov r8, rax ; shr r8, BYTE 48
                                ; test r8d, r8d ; jnz =>slow
                                ; mov r8, QWORD [rax]
                                ; mov r9, QWORD [r12+table_off]
                                ; lea r9, [r9+entry_off]
                                ; xor r11d, r11d
                                ; mov r10, QWORD key
                                ; =>check
                                ; cmp QWORD [r9+8], r8 ; jne =>second
                                ; cmp QWORD [r9], r10 ; jne =>second
                                // Skip primitive-receiver entries
                                // (location bit 31): their shape is
                                // the intrinsic prototype's, so that
                                // prototype object itself matches
                                // shape+key here, but proto holds
                                // method value bits, not a holder
                                // object -- treating it as one
                                // returns the method's shape
                                // pointer bits as a Value.
                                ; cmp DWORD [r9+32], BYTE 0 ; jl =>second
                                ; cmp QWORD [r9+24], BYTE 0 ; je =>own
                                ; mov r10, QWORD [r9+24]
                                ; mov r11, QWORD true_bits
                                ; cmp QWORD [r10+8], r11 ; jne =>slow
                                ; mov rax, QWORD [r9+16]
                                ; =>own
                                ; mov r10d, DWORD [r9+32]
                                ; test r10d, 0x20000 ; jnz =>length
                                ; test r10d, 0x10000 ; jnz =>external
                                ; movzx r10d, r10w
                                ; mov rax, QWORD [rax+r10]
                                ; mov QWORD [rcx+dest], rax ; jmp =>done
                                ; =>external ; mov rax, QWORD [rax+8]
                                ; movzx r10d, r10w
                                ; mov rax, QWORD [rax+r10]
                                ; mov QWORD [rcx+dest], rax ; jmp =>done
                                ; =>length ; test r10d, 0x40000 ; jnz =>array_length
                                ; mov eax, DWORD [rax+8]
                                ; cmp eax, 0x7fffffff ; ja =>slow
                                ; mov r10d, eax ; mov rax, QWORD tag ; or rax, r10
                                ; mov QWORD [rcx+dest], rax ; jmp =>done
                                ; =>array_length ; mov rax, QWORD [rax+16]
                                ; mov r11, QWORD [rax]
                                ; cmp BYTE [r11+16], dense_kind ; jne =>slow
                                ; mov eax, DWORD [rax+8]
                                ; mov r10d, eax ; mov rax, QWORD tag ; or rax, r10
                                ; mov QWORD [rcx+dest], rax ; jmp =>done
                                ; =>second
                                ; inc r11d ; cmp r11d, BYTE 8 ; jae =>slow
                                ; add r9, BYTE 40 ; jmp =>check
                                ; =>slow);
                            if let Some(site) =
                                epoch_sites.iter_mut().rev().find(|site| site.pc == pc)
                            {
                                site.slow = ops.offset().0 as u32;
                            }
                            // Primitive receiver method fetch
                            // (v.toFixed, b.toString): scan the
                            // same eight ways for a primitive
                            // entry (location bit 31, bit 30 =
                            // bool) whose prototype validity
                            // guard still holds; the method
                            // value bits are in the proto field.
                            {
                                let prim_check = ops.new_dynamic_label();
                                let prim_second = ops.new_dynamic_label();
                                let prim_helper = ops.new_dynamic_label();
                                let prim_number = ops.new_dynamic_label();
                                dynasm!(ops
                                    ; mov rax, QWORD [rcx+object]
                                    ; mov r8, rax ; shr r8, BYTE 48
                                    ; cmp r8d, 0x8003 ; je >prim_bool
                                    ; test r8d, r8d ; jz =>prim_helper
                                    ; cmp r8d, 0x8003 ; jb =>prim_number
                                    ; cmp r8d, 0x8006 ; jbe =>prim_helper
                                    ; =>prim_number ; xor r10d, r10d ; jmp >prim_scan
                                    ; prim_bool: ; mov r10d, 0x40000000
                                    ; prim_scan:
                                    ; mov r9, QWORD [r12+table_off]
                                    ; lea r9, [r9+entry_off]
                                    ; xor r11d, r11d
                                    ; =>prim_check
                                    ; mov rax, QWORD key
                                    ; cmp QWORD [r9], rax ; jne =>prim_second
                                    ; mov eax, DWORD [r9+32]
                                    ; test eax, eax ; jns =>prim_second
                                    ; xor eax, r10d
                                    ; test eax, 0x40000000 ; jnz =>prim_second
                                    ; mov rax, QWORD [r9+24]
                                    ; test rax, rax ; jz =>prim_helper
                                    ; mov r8, QWORD true_bits
                                    ; cmp QWORD [rax+8], r8 ; jne =>prim_helper
                                    ; mov rax, QWORD [r9+16]
                                    ; mov QWORD [rcx+dest], rax ; jmp =>done
                                    ; =>prim_second
                                    ; inc r11d ; cmp r11d, BYTE 8 ; jae =>prim_helper
                                    ; add r9, BYTE 40 ; jmp =>prim_check
                                    ; =>prim_helper);
                            }
                            let collected = collected!();
                            dynasm!(ops ; mov r14d, edx
                                ; mov rcx, r12 ; mov edx, dest ; mov r8d, object
                                ; mov r9, QWORD packed
                                );
                                call_helper!(helper);
                                dynasm!(ops
                                ; test eax, eax ; jnz =>done_restore
                                ; mov rcx, rbx
                                ; mov rax, QWORD [rcx+32]
                                ; mov r8, QWORD [rax+name_index*8+data_off]
                                ; mov rcx, r12 ; mov rdx, QWORD site
                                ; mov r9, QWORD slots
                                );
                                call_helper!(mega_helper);
                                dynasm!(ops
                                ; test eax, eax ; jz =>read_miss_restore
                                ; =>done_restore
                                ; mov rcx, rbx ; mov edx, r14d
                                ; cmp eax, BYTE 1 ; ja =>collected
                                ; jmp =>done
                                ; =>read_miss_restore
                                ; mov rcx, rbx ; mov edx, r14d
                                ; jmp =>read_miss
                                ; =>done);
                            if let Some(site) =
                                epoch_sites.iter_mut().rev().find(|site| site.pc == pc)
                            {
                                site.done = ops.offset().0 as u32;
                            }
                        } else {
                            dynasm!(ops ; mov r14d, edx
                                ; mov rcx, r12 ; mov edx, dest ; mov r8d, object
                                ; mov r9, QWORD packed
                                );
                                call_helper!(helper);
                                dynasm!(ops
                                ; mov rcx, rbx ; mov edx, r14d
                                ; test eax, eax ; jz =>read_miss);
                        }
                        cold.push(ColdBlock::Packed { label: read_miss, kind: 4, pc, refund: 0 });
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
                        let packed = ((cache_index as u64)
                            | ((pc as u64) << 20)
                            | (ic_id << 40)) as i64;
                        if !collect_stats && ic_id != 0xff_ffff {
                            let slow = ops.new_dynamic_label();
                            let done = ops.new_dynamic_label();
                            let slot = jit_bridge::ic_slot(id, pc) as i32;
                            let entry_off = slot * 40;
                            let table_off = jit_bridge::ic_table_offset();
                            let key = ((id << 32) | pc as u64) as i64;
                            let value_off =
                                crate::runtime::global_object::GLOBAL_PROPERTY_VALUE_OFFSET
                                    as i32;
                            let flags_off =
                                crate::runtime::global_object::GLOBAL_PROPERTY_FLAGS_OFFSET
                                    as i32;
                            let valid_off =
                                crate::runtime::global_object::GLOBAL_PROPERTY_VALID_OFFSET
                                    as i32;
                            // Global epoch prelude: imm64 starts
                            // null (miss); on fill the bridge
                            // rewrites the region to the epoch
                            // form (property pointer + epoch word
                            // compare, replacing the valid/accessor
                            // byte tests below).
                            let epoch_region = ops.offset().0 as u32;
                            {
                                let patched_miss = ops.new_dynamic_label();
                                dynasm!(ops
                                    ; mov rax, QWORD 0
                                    ; test rax, rax
                                    ; jz =>slow
                                    ; cmp BYTE [rax+valid_off], BYTE 0
                                    ; je =>slow
                                    ; test BYTE [rax+flags_off], BYTE 8
                                    ; jnz =>patched_miss
                                    ; mov rax, QWORD [rax+value_off]
                                    ; mov QWORD [rcx+dest], rax ; jmp =>done
                                    ; =>patched_miss);
                                let ic_entry = ops.offset().0 as u32;
                                epoch_sites.push(EpochSite {
                                    pc,
                                    region: epoch_region,
                                    len: ic_entry - epoch_region,
                                    obj: 0,
                                    dest,
                                    slow: 0,
                                    done: 0,
                                    ic_entry,
                                    initial_jne: [0, 0],
                                    kind: std::cell::Cell::new(EPOCH_KIND_NONE),
                                    flipped: std::cell::Cell::new(false),
                                });
                            }
                            dynasm!(ops
                                ; mov r9, QWORD [r12+table_off]
                                ; mov r10, QWORD key
                                ; cmp QWORD [r9+entry_off], r10 ; jne =>slow
                                ; test DWORD [r9+entry_off+32], 0x80000 ; jz =>slow
                                ; mov rax, QWORD [r9+entry_off+16]
                                ; cmp BYTE [rax+valid_off], BYTE 0 ; je =>slow
                                ; test BYTE [rax+flags_off], BYTE 8 ; jnz =>slow
                                ; mov rax, QWORD [rax+value_off]
                                ; mov QWORD [rcx+dest], rax ; jmp =>done
                                ; =>slow);
                            if let Some(site) =
                                epoch_sites.iter_mut().rev().find(|site| site.pc == pc)
                            {
                                site.slow = ops.offset().0 as u32;
                            }
                            dynasm!(ops
                                ; mov r14d, edx
                                ; mov rcx, r12 ; mov edx, dest
                                ; mov r8, QWORD packed ; xor r9d, r9d
                                );
                                call_helper!(helper);
                                dynasm!(ops
                                ; mov rcx, rbx ; mov edx, r14d
                                ; test eax, eax ; jz =>read_miss
                                ; =>done);
                            if let Some(site) =
                                epoch_sites.iter_mut().rev().find(|site| site.pc == pc)
                            {
                                site.done = ops.offset().0 as u32;
                            }
                        } else {
                            dynasm!(ops ; mov r14d, edx
                                ; mov rcx, r12 ; mov edx, dest
                                ; mov r8, QWORD packed ; xor r9d, r9d
                                );
                                call_helper!(helper);
                                dynasm!(ops
                                ; mov rcx, rbx ; mov edx, r14d
                                ; test eax, eax ; jz =>read_miss);
                        }
                        cold.push(ColdBlock::Packed { label: read_miss, kind: 4, pc, refund: 0 });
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
                                let parent_off =
                                    crate::runtime::scope::SCOPE_PARENT_OFFSET as i32;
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
                                let parent_off =
                                    crate::runtime::scope::SCOPE_PARENT_OFFSET as i32;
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
                        let array_kind =
                            crate::runtime::HeapItemKind::ArrayObject as i8;
                        let dense_kind =
                            crate::runtime::HeapItemKind::DenseArrayProperties as i8;
                        let string_kind = crate::runtime::HeapItemKind::StringValue as i8;
                        let empty_bits = Value::empty().as_raw_bits() as i64;
                        let string_path = ops.new_dynamic_label();
                        let two_byte = ops.new_dynamic_label();
                        let sliced_path = ops.new_dynamic_label();
                        let len_off = crate::runtime::string_value::STRING_LEN_OFFSET as i32;
                        let kind_off = crate::runtime::string_value::STRING_KIND_OFFSET as i32;
                        let data_off =
                            crate::runtime::string_value::FLAT_STRING_DATA_OFFSET as i32;
                        let one_byte = crate::runtime::string_value::STRING_KIND_ONE_BYTE as i8;
                        let two_byte_kind =
                            crate::runtime::string_value::STRING_KIND_TWO_BYTE as i8;
                        let sliced_kind =
                            crate::runtime::string_value::STRING_KIND_SLICED as i8;
                        let slice_offset_off =
                            crate::runtime::string_value::SLICED_OFFSET_OFFSET as i32;
                        let slice_parent_off =
                            crate::runtime::string_value::SLICED_PARENT_OFFSET as i32;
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
                            ; cmp BYTE [rax+kind_off], sliced_kind ; je =>sliced_path
                            ; cmp BYTE [rax+kind_off], one_byte ; jne =>two_byte
                            ; movzx eax, BYTE [rax+r9+data_off]
                            ; jmp >unit_done
                            ; =>two_byte
                            ; cmp BYTE [rax+kind_off], two_byte_kind ; jne =>slow
                            ; movzx eax, WORD [rax+r9*2+data_off]
                            ; jmp >unit_done
                            ; =>sliced_path
                            // Sliced: index += offset (forwarded
                            // offset is -1, parent is the whole
                            // flat string), then read the parent
                            // flat storage by its kind.
                            ; mov r10d, DWORD [rax+slice_offset_off]
                            ; cmp r10d, BYTE -1 ; je >sliced_forwarded
                            ; add r9d, r10d
                            ; sliced_forwarded:
                            ; mov rax, QWORD [rax+slice_parent_off]
                            ; cmp BYTE [rax+kind_off], one_byte ; jne >sliced_two
                            ; movzx eax, BYTE [rax+r9+data_off]
                            ; jmp >unit_done
                            ; sliced_two:
                            ; movzx eax, WORD [rax+r9*2+data_off]
                            ; unit_done:
                            ; cmp eax, 256 ; jae =>slow
                            ; mov r9, r12
                            ; mov rax, QWORD [r9+rax*8+units_off]
                            ; test rax, rax ; jz =>slow
                            ; mov QWORD [rcx+dest], rax ; jmp =>done
                            ; =>slow
                            ; mov r14d, edx
                            ; mov rcx, r12 ; mov edx, dest
                            ; mov r8d, object ; mov r9d, key
                            );
                            call_helper!(helper);
                            let collected = collected!();
                            dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
                            ; cmp eax, BYTE 1 ; jb =>read_miss ; ja =>collected
                            ; =>done);
                        // Helper miss (getter, proto accessor, coercion,
                        // ...): execute the single bytecode via the
                        // effectful helper and resume, instead of
                        // exiting the segment every iteration. Same
                        // exclusions as numeric miss resume.
                        if !in_cache
                            && !double_loop.as_ref().is_some_and(|(head, backedge, _, _)| {
                                (*head..=*backedge).contains(&index)
                            })
                            && instructions.get(index + 1).is_some_and(|(instr, pc, route)| {
                                can_resume_at(*instr, *pc, *route)
                            })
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
                            cold.push(ColdBlock::Packed {
                                label: read_miss,
                                kind: 4,
                                pc,
                                refund: 0,
                            });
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
                                dynasm!(ops ; mov r14d, edx
                                ; mov rcx, r12 ; mov edx, dest ; mov r8d, object ; mov r9d, key
                                );
                                call_helper!(helper);
                                dynasm!(ops
                                ; mov rcx, rbx ; mov edx, r14d ; test eax, eax)
                            }
                            Codegen::B => {
                                stencil_count += 1;
                                relocations.push((ops.offset().0 as u32 + 25, helper));
                                stencil(
                                    &mut ops,
                                    B_READ_CALL,
                                    &[
                                        (7, &dest.to_le_bytes()),
                                        (13, &object.to_le_bytes()),
                                        (19, &key.to_le_bytes()),
                                        (25, &helper.to_le_bytes()),
                                    ],
                                );
                            }
                            Codegen::C => {
                                stencil_count += 1;
                                relocations.push((ops.offset().0 as u32 + 25, helper));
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
                        cold.push(ColdBlock::Packed { label: read_miss, kind: 4, pc, refund: 0 });
                    }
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
                        let false_bits = Value::bool(false).as_raw_bits() as i64;
                        let true_bits = Value::bool(true).as_raw_bits() as i64;
                        // Literal-operand compares: a known
                        // null/bool/undefined/empty literal is
                        // strict-equal only to identical bits (no
                        // stored double or SMI carries a literal
                        // tag), and loose-equal to a cached
                        // SMI/pointer only for null/undefined
                        // (never). This keeps `s === null` in a
                        // loop off the helper.
                        let literal = literal_known.get(&l).copied().map(|bits| (bits, r))
                            .or_else(|| literal_known.get(&r).copied().map(|bits| (bits, l)));
                        let mut constant_result: Option<bool> = None;
                        let mut raw_compare = false;
                        if let Some((bits, other)) = literal {
                            let other_literal = literal_known.get(&other).copied();
                            let other_cached = in_cache
                                && loop_cache
                                    .as_ref()
                                    .is_some_and(|cache| cache.is_cached(other));
                            let other_smi_src = !matches!(
                                operand_src(other),
                                OperandSrc::Slot(_) | OperandSrc::Elem
                            );
                            if route == Route::StrictCompare {
                                if let Some(other_bits) = other_literal {
                                    constant_result = Some(bits == other_bits);
                                } else if other_cached || other_smi_src {
                                    constant_result = Some(false);
                                } else if matches!(operand_src(other), OperandSrc::Elem) {
                                    dynasm!(ops ; mov rax, QWORD bits
                                        ; cmp r8, rax);
                                    raw_compare = true;
                                } else {
                                    dynasm!(ops ; mov rax, QWORD [rcx+other]
                                        ; mov r8, QWORD bits ; cmp rax, r8);
                                    raw_compare = true;
                                }
                            } else if (bits == Value::null().as_raw_bits() as i64
                                || bits == Value::undefined().as_raw_bits() as i64)
                                && (other_cached || other_smi_src)
                            {
                                constant_result = Some(false);
                            }
                        }
                        // Pointer identity: strict-equal iff the
                        // other slot holds identical bits.
                        let pointer_reg = if in_cache {
                            loop_cache
                                .as_ref()
                                .and_then(|cache| {
                                    cache
                                        .pointer_reg(l)
                                        .map(|reg| (reg, r))
                                        .or_else(|| {
                                            cache
                                                .pointer_reg(r)
                                                .map(|reg| (reg, l))
                                        })
                                })
                        } else {
                            None
                        };
                        if let Some(result) = constant_result {
                            let result = result != (negate != 0);
                            let bits = if result { true_bits } else { false_bits };
                            dynasm!(ops ; mov rax, QWORD bits
                                ; mov QWORD [rcx+dest], rax);
                        } else if raw_compare {
                            if negate == 0 {
                                dynasm!(ops ; sete r9b);
                            } else {
                                dynasm!(ops ; setne r9b);
                            }
                            dynasm!(ops ; movzx r9d, r9b ; mov rax, QWORD false_bits
                                ; or rax, r9 ; mov QWORD [rcx+dest], rax);
                        } else if route == Route::StrictCompare
                            && let Some((reg, other)) = pointer_reg
                        {
                            emit_cache_mov_r9(&mut ops, reg);
                            dynasm!(ops ; cmp r9, QWORD [rcx+other]);
                            if negate == 0 {
                                dynasm!(ops ; sete r9b);
                            } else {
                                dynasm!(ops ; setne r9b);
                            }
                            dynasm!(ops ; movzx r9d, r9b ; mov rax, QWORD false_bits
                                ; or rax, r9 ; mov QWORD [rcx+dest], rax);
                        } else {
                            if let Some(&imm) = imm_known.get(&r) {
                                match operand_src(l) {
                                    OperandSrc::Cached(reg)
                                    | OperandSrc::Length(reg) => {
                                        emit_cache_cmp_imm(&mut ops, reg, imm);
                                    }
                                    src => {
                                        load_src!(src, false, slow);
                                        dynasm!(ops ; cmp r9d, imm);
                                    }
                                }
                            } else if codegen == Codegen::C
                                && matches!(operand_src(l), OperandSrc::Slot(_))
                                && matches!(operand_src(r), OperandSrc::Slot(_))
                            {
                                stencil_count += 1;
                                c_compare_load(&mut ops, l, r, smi_tag, slow);
                                dynasm!(ops ; cmp r9d, r10d);
                            } else {
                                load_operands!(l, r, slow);
                                dynasm!(ops ; cmp r9d, r10d);
                            }
                            if negate == 0 {
                                dynasm!(ops ; sete r9b);
                            } else {
                                dynasm!(ops ; setne r9b);
                            }
                            dynasm!(ops ; movzx r9d, r9b ; mov rax, QWORD false_bits
                                ; or rax, r9 ; mov QWORD [rcx+dest], rax);
                        }
                        cold.push(ColdBlock::CompareSlow {
                            label: slow,
                            fallback,
                            dest,
                            lhs: reg(1)?,
                            rhs: reg(2)?,
                            operands,
                            negate,
                            helper,
                            after: resume_after!(),
                        });
                    } else {
                        dynasm!(ops ; mov r14d, edx
                            ; mov rcx, r12 ; mov edx, dest ; mov r8, QWORD operands ; mov r9d, negate
                            );
                            call_helper!(helper);
                            dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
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
                    if route == Route::Return
                        && nonleaf
                        && tier.is_none()
                        && !collect_stats
                        && !direct_link
                        && super::chain_enabled()
                    {
                        emit_chain_return(&mut ops, reg(0)?);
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
                        && let Some((_, successor_pc, _)) = instructions.get(index + 1)
                        && let Some(successor) = labels.get(successor_pc)
                    {
                        // Speculative small-callee inlining: expanded
                        // body behind identity/shape/SMI guards, miss
                        // falls through to the ordinary call below.
                        // Polymorphic sites emit up to four plans in
                        // frequency order; each identity-guard miss
                        // falls into the next plan, and the last miss
                        // reaches the ordinary call. A plan that
                        // misses after its identity guard matched
                        // (shape/type) also tries the remaining
                        // plans, whose identity guards then miss
                        // cheaply -- no side effect can have run
                        // before a miss (analysis invariant).
                        let with_receiver = instr.opcode() == OpCode::CallWithReceiver;
                        for (plan_pc, patch_key, plan) in inline_plans {
                            if *plan_pc != pc {
                                continue;
                            }
                            emit_call_site_plan(
                                &mut ops,
                                plan,
                                pc,
                                *patch_key,
                                reg(0)?,
                                reg(1)?,
                                if with_receiver { Some(reg(2)?) } else { None },
                                reg(if with_receiver { 3 } else { 2 })?,
                                *successor,
                                &mut patch_sites,
                            );
                        }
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
                        if op == PrivateOp::Get {
                            for (_, patch_key, plan) in getter_plans(pc) {
                                emit_getter_plan(
                                    &mut ops, plan, id, pc, *patch_key, value, object,
                                    Some(key), *successor, &mut patch_sites,
                                );
                            }
                        }
                        emit_private_op(
                            &mut ops, op, id, pc, object, key, value, *successor,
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
                            ; mov r14d, edx
                            ; mov rcx, r12 ; mov edx, dest
                            ; mov r8, QWORD registers ; mov r9, QWORD site);
                        call_helper!(helper);
                        dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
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
                        let array_kind =
                            crate::runtime::HeapItemKind::ArrayObject as i8;
                        let dense_kind =
                            crate::runtime::HeapItemKind::DenseArrayProperties as i8;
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
                            ; mov r9, QWORD [r12+table_off]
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
                            ; have_elem:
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
                        dynasm!(ops ; mov r14d, edx
                            ; mov rcx, r12
                            ; mov rdx, QWORD dest_offsets
                            ; mov r8, QWORD source_offsets
                            ; mov r9, QWORD site
                            );
                            call_helper!(helper);
                            let collected = collected!();
                            dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
                            ; cmp eax, BYTE 1
                            ; je =>labels[&successor_pc] ; ja =>collected);
                    }
                    if instr.opcode() == OpCode::CallWithReceiver
                        && matches!(instr.get_raw_operand_unsigned(4), 0 | 1 | 2)
                        && tier.is_none()
                        && !collect_stats
                        && id < 0xff_ffff
                        && instructions.get(index + 1).is_some()
                    {
                        // Builtin inline caches: charCodeAt (bit 20),
                        // Array.prototype.push (bit 24), Math (bit 25),
                        // Map/Set methods (bit 26, op in guard) and
                        // literal string/regexp methods (bit 27, op
                        // in guard) and split/join (bit 28, op in
                        // guard), keyed by method identity and
                        // filled by the helpers. Two-argument sites
                        // only take the Map/Set, literal, and
                        // split paths.
                        let dest = reg(0)?;
                        let function = reg(1)?;
                        let receiver = reg(2)?;
                        let argv = reg(3)?;
                        let successor_pc = instructions[index + 1].1;
                        let slow = ops.new_dynamic_label();
                        let two_byte = ops.new_dynamic_label();
                        let sliced_path = ops.new_dynamic_label();
                        let char_path = ops.new_dynamic_label();
                        let math_path = ops.new_dynamic_label();
                        let mapset_path = ops.new_dynamic_label();
                        let literal_path = ops.new_dynamic_label();
                        let splitjoin_path = ops.new_dynamic_label();
                        let regexp_path = ops.new_dynamic_label();
                        let number_path = ops.new_dynamic_label();
                        let array_path = ops.new_dynamic_label();
                        let builtin_op_path = ops.new_dynamic_label();
                        let collected = collected!();
                        let pop_empty = ops.new_dynamic_label();
                        let slot = jit_bridge::ic_slot(id, pc) as i32;
                        let entry_off = slot * 40;
                        let table_off = jit_bridge::ic_table_offset();
                        let key = ((id << 32) | pc as u64) as i64;
                        let len_off = crate::runtime::string_value::STRING_LEN_OFFSET as i32;
                        let kind_off = crate::runtime::string_value::STRING_KIND_OFFSET as i32;
                        let data_off =
                            crate::runtime::string_value::FLAT_STRING_DATA_OFFSET as i32;
                        let one_byte = crate::runtime::string_value::STRING_KIND_ONE_BYTE as i8;
                        let two_byte_kind =
                            crate::runtime::string_value::STRING_KIND_TWO_BYTE as i8;
                        let sliced_kind =
                            crate::runtime::string_value::STRING_KIND_SLICED as i8;
                        let slice_offset_off =
                            crate::runtime::string_value::SLICED_OFFSET_OFFSET as i32;
                        let slice_parent_off =
                            crate::runtime::string_value::SLICED_PARENT_OFFSET as i32;
                        let string_kind = crate::runtime::HeapItemKind::StringValue as i8;
                        let array_kind =
                            crate::runtime::HeapItemKind::ArrayObject as i8;
                        let dense_kind =
                            crate::runtime::HeapItemKind::DenseArrayProperties as i8;
                        let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
                        let writable_off =
                            crate::runtime::array_object::ARRAY_LENGTH_WRITABLE_OFFSET as i32;
                        let empty_bits = Value::empty().as_raw_bits() as i64;
                        let undefined_bits = Value::undefined().as_raw_bits() as i64;
                        let units_off = jit_bridge::string_units_offset();
                        dynasm!(ops
                            ; mov r9, QWORD [r12+table_off]
                            ; lea r9, [r9+entry_off]
                            ; mov r10, QWORD key
                            ; cmp QWORD [r9], r10 ; jne =>slow
                            ; test DWORD [r9+32], 0x4000000 ; jnz =>mapset_path
                            ; test DWORD [r9+32], 0x8000000 ; jnz =>literal_path
                            ; test DWORD [r9+32], 0x10000000 ; jnz =>splitjoin_path
                            ; test DWORD [r9+32], 0x20000000 ; jnz =>regexp_path
                            ; test DWORD [r9+32], 0x40000000 ; jnz =>number_path
                            ; test DWORD [r9+32], 0x1000000 ; jnz =>array_path);
                        if instr.get_raw_operand_unsigned(4) != 1 {
                            dynasm!(ops
                                ; test DWORD [r9+32], 0x800000 ; jnz =>builtin_op_path
                                ; jmp =>slow);
                        }
                        dynasm!(ops
                            ; test DWORD [r9+32], 0x2000000 ; jnz =>math_path
                            ; test DWORD [r9+32], 0x100000 ; jnz =>char_path
                            ; test DWORD [r9+32], 0x800000 ; jnz =>builtin_op_path
                            ; jmp =>slow
                            ; =>array_path
                            ; mov rax, QWORD [rcx+function]
                            ; cmp QWORD [r9+16], rax ; jne =>slow
                            ; mov rax, QWORD [rcx+receiver]
                            ; mov r8, rax ; shr r8, BYTE 48
                            ; test r8d, r8d ; jnz =>slow
                            ; mov r8, QWORD [rax]
                            ; cmp BYTE [r8+16], array_kind ; jne =>slow
                            ; test BYTE [r8+17], BYTE 4 ; jz =>slow
                            ; cmp BYTE [rax+writable_off], BYTE 0 ; je =>slow
                            ; mov r10, QWORD [rax+16]
                            ; mov r8, QWORD [r10]
                            ; cmp BYTE [r8+16], dense_kind ; jne =>slow
                            ; mov r11d, DWORD [r10+8]);
                        if instr.get_raw_operand_unsigned(4) == 1 {
                            dynasm!(ops
                            ; cmp QWORD [r9+24], BYTE 0 ; jne =>slow
                            ; cmp r11, QWORD [r10+16] ; jae =>slow
                            ; mov rax, QWORD [rcx+argv]
                            ; mov r8, rax ; shr r8, BYTE 48
                            ; cmp r8d, smi_tag ; je >push_store
                            ; test r8d, r8d ; jz >push_nonnumber
                            ; cmp r8d, 0x8002 ; jb >push_double_val
                            ; cmp r8d, 0x8006 ; jbe >push_nonnumber
                            ; push_double_val:
                            ; cmp BYTE [r10+12], 0 ; jne >push_store
                            ; mov DWORD [r10+12], 1
                            ; jmp >push_store
                            ; push_nonnumber:
                            ; cmp BYTE [r10+12], 2 ; je >push_store
                            ; mov DWORD [r10+12], 2
                            ; push_store:
                            ; mov QWORD [r10+r11*8+24], rax
                            ; push_stored:
                            ; inc DWORD [r10+8]
                            ; lea r11d, [r11+1]
                            ; mov rax, QWORD tag ; or rax, r11
                            ; mov QWORD [rcx+dest], rax
                            ; jmp =>labels[&successor_pc]);
                        } else if instr.get_raw_operand_unsigned(4) == 0 {
                            dynasm!(ops
                            ; cmp QWORD [r9+24], BYTE 1 ; jne =>slow
                            ; test r11d, r11d ; jz =>pop_empty
                            ; dec r11d
                            ; mov rax, QWORD [r10+r11*8+24]
                            ; mov r8, QWORD empty_bits
                            ; cmp rax, r8 ; je =>slow
                            ; pop_have:
                            ; mov DWORD [r10+8], r11d
                            ; mov QWORD [r10+r11*8+24], r8
                            ; mov QWORD [rcx+dest], rax
                            ; jmp =>labels[&successor_pc]
                            ; =>pop_empty
                            ; mov rax, QWORD undefined_bits
                            ; mov QWORD [rcx+dest], rax
                            ; jmp =>labels[&successor_pc]);
                        } else {
                            dynasm!(ops ; jmp =>slow);
                        }
                        dynasm!(ops
                            ; =>math_path
                            ; mov rax, QWORD [rcx+function]
                            ; cmp QWORD [r9+16], rax ; jne =>slow
                            ; mov rax, QWORD [rcx+argv]
                            ; mov r8, rax ; shr r8, BYTE 48
                            ; cmp r8d, 0x8001 ; je >math_smi
                            ; cmp r8d, 0x8007 ; je >math_identity
                            ; test r8d, r8d ; jz =>slow
                            ; cmp r8d, 0x8002 ; jb >math_double
                            ; cmp r8d, 0x8006 ; jbe =>slow
                            ; math_double:
                            ; movq xmm0, rax ; pcmpeqd xmm1, xmm1 ; xorpd xmm0, xmm1
                            ; cmp QWORD [r9+24], BYTE 0 ; je >math_floor
                            ; cmp QWORD [r9+24], BYTE 1 ; je >math_ceil
                            ; cmp QWORD [r9+24], BYTE 2 ; je >math_trunc
                            ; cmp QWORD [r9+24], BYTE 3 ; jne =>slow
                            ; mov rax, QWORD 0x7fffffffffffffff as i64 ; movq xmm1, rax
                            ; andpd xmm0, xmm1 ; jmp >math_store
                            ; math_floor: ; roundsd xmm0, xmm0, BYTE 1 ; jmp >math_store
                            ; math_ceil: ; roundsd xmm0, xmm0, BYTE 2 ; jmp >math_store
                            ; math_trunc: ; roundsd xmm0, xmm0, BYTE 3
                            ; math_store:
                            ; ucomisd xmm0, xmm0 ; jp >math_nan
                            ; cvttsd2si r11, xmm0
                            ; cmp r11, 2147483647 ; jg >math_double_store
                            ; cmp r11, -2147483648 ; jl >math_double_store
                            ; cvtsi2sd xmm1, r11 ; ucomisd xmm0, xmm1 ; jne >math_double_store
                            ; test r11, r11 ; jnz >math_smi_store
                            ; movq rax, xmm0 ; test rax, rax ; js >math_double_store
                            ; math_smi_store:
                            ; mov r11d, r11d ; mov rax, QWORD tag ; or rax, r11
                            ; mov QWORD [rcx+dest], rax ; jmp =>labels[&successor_pc]
                            ; math_nan:
                            ; mov rax, QWORD nan_bits
                            ; mov QWORD [rcx+dest], rax ; jmp =>labels[&successor_pc]
                            ; math_double_store:
                            ; movq rax, xmm0 ; not rax
                            ; mov QWORD [rcx+dest], rax ; jmp =>labels[&successor_pc]
                            ; math_smi:
                            ; cmp QWORD [r9+24], BYTE 3 ; jne >math_identity
                            ; test eax, eax ; jns >math_identity
                            ; cmp eax, -2147483648 ; je =>slow
                            ; neg eax
                            ; mov r11d, eax ; mov rax, QWORD tag ; or rax, r11
                            ; mov QWORD [rcx+dest], rax ; jmp =>labels[&successor_pc]
                            ; math_identity:
                            ; mov QWORD [rcx+dest], rax ; jmp =>labels[&successor_pc]
                            ; =>char_path
                            ; mov rax, QWORD [rcx+function]
                            ; cmp QWORD [r9+16], rax ; jne =>slow
                            ; mov r14, QWORD [r9+24]
                            ; mov rax, QWORD [rcx+receiver]
                            ; mov r8, rax ; shr r8, BYTE 48
                            ; test r8d, r8d ; jnz =>slow
                            ; mov r8, QWORD [rax]
                            ; cmp BYTE [r8+16], string_kind ; jne =>slow
                            );
                        if instr.get_raw_operand_unsigned(4) == 0 {
                            // The index defaults to zero, and argv does not
                            // name an argument.
                            dynasm!(ops ; xor r9d, r9d);
                        } else {
                            dynasm!(ops
                                ; mov r9, QWORD [rcx+argv]
                                ; mov r11, r9 ; shr r11, BYTE 48
                                ; cmp r11d, smi_tag ; jne =>slow
                                ; test r9d, r9d ; js =>slow
                                ; mov r9d, r9d);
                        }
                        dynasm!(ops
                            ; cmp r9d, DWORD [rax+len_off] ; jae =>slow
                            ; cmp BYTE [rax+kind_off], sliced_kind ; je =>sliced_path
                            ; cmp BYTE [rax+kind_off], one_byte ; jne =>two_byte
                            ; movzx eax, BYTE [rax+r9+data_off]
                            ; jmp >unit_done
                            ; =>two_byte
                            ; cmp BYTE [rax+kind_off], two_byte_kind ; jne =>slow
                            ; movzx eax, WORD [rax+r9*2+data_off]
                            ; jmp >unit_done
                            ; =>sliced_path
                            // Sliced: see string-index path.
                            ; mov r10d, DWORD [rax+slice_offset_off]
                            ; cmp r10d, BYTE -1 ; je >char_sliced_forwarded
                            ; add r9d, r10d
                            ; char_sliced_forwarded:
                            ; mov rax, QWORD [rax+slice_parent_off]
                            ; cmp BYTE [rax+kind_off], one_byte ; jne >char_sliced_two
                            ; movzx eax, BYTE [rax+r9+data_off]
                            ; jmp >unit_done
                            ; char_sliced_two:
                            ; movzx eax, WORD [rax+r9*2+data_off]
                            ; unit_done:
                            ; test r14, r14 ; jnz >char_at_result
                            ; mov r10d, eax ; mov rax, QWORD tag ; or rax, r10
                            ; mov QWORD [rcx+dest], rax
                            ; jmp =>labels[&successor_pc]
                            ; char_at_result:
                            ; cmp eax, 256 ; jae =>slow
                            ; mov r9, r12
                            ; mov rax, QWORD [r9+rax*8+units_off]
                            ; test rax, rax ; jz =>slow
                            ; mov QWORD [rcx+dest], rax
                            ; jmp =>labels[&successor_pc]
                            ; =>mapset_path
                            ; mov rax, QWORD [rcx+function]
                            ; cmp QWORD [r9+16], rax ; jne =>slow
                            ; mov r14d, edx
                            ; mov r8, QWORD [r9+24] ; shl r8, BYTE 32
                            ; mov eax, argv ; or r8, rax
                            ; mov edx, receiver ; shl rdx, BYTE 32
                            ; mov eax, dest ; or rdx, rax
                            ; mov rcx, r12);
                        let mapset_helper =
                            jit_bridge::jit_map_set_call as *const () as i64;
                        call_helper!(mapset_helper);
                        dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
                            ; cmp eax, BYTE 1
                            ; je =>labels[&successor_pc] ; ja =>collected
                            ; jmp =>slow
                            ; =>literal_path
                            ; mov rax, QWORD [rcx+function]
                            ; cmp QWORD [r9+16], rax ; jne =>slow
                            ; mov r14d, edx
                            ; mov r8, QWORD [r9+24] ; shl r8, BYTE 32
                            ; mov eax, argv ; or r8, rax
                            ; mov edx, receiver ; shl rdx, BYTE 32
                            ; mov eax, dest ; or rdx, rax
                            ; mov rcx, r12);
                        let literal_helper =
                            jit_bridge::jit_string_literal_call as *const () as i64;
                        call_helper!(literal_helper);
                        dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
                            ; cmp eax, BYTE 1
                            ; je =>labels[&successor_pc] ; ja =>collected
                            ; jmp =>slow
                            ; =>splitjoin_path
                            ; mov rax, QWORD [rcx+function]
                            ; cmp QWORD [r9+16], rax ; jne =>slow
                            ; mov r14d, edx
                            ; mov r8, QWORD [r9+24] ; shl r8, BYTE 32
                            ; mov eax, argv ; or r8, rax
                            ; mov edx, receiver ; shl rdx, BYTE 32
                            ; mov eax, dest ; or rdx, rax
                            ; mov rcx, r12);
                        let splitjoin_helper =
                            jit_bridge::jit_split_join_call as *const () as i64;
                        call_helper!(splitjoin_helper);
                        dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
                            ; cmp eax, BYTE 1
                            ; je =>labels[&successor_pc] ; ja =>collected
                            ; jmp =>slow
                            ; =>regexp_path
                            ; mov rax, QWORD [rcx+function]
                            ; cmp QWORD [r9+16], rax ; jne =>slow
                            ; mov r14d, edx
                            ; mov r8, QWORD [r9+24] ; shl r8, BYTE 32
                            ; mov eax, argv ; or r8, rax
                            ; mov edx, receiver ; shl rdx, BYTE 32
                            ; mov eax, dest ; or rdx, rax
                            ; mov rcx, r12);
                        let regexp_helper =
                            jit_bridge::jit_regexp_call as *const () as i64;
                        call_helper!(regexp_helper);
                        dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
                            ; cmp eax, BYTE 1
                            ; je =>labels[&successor_pc] ; ja =>collected
                            ; jmp =>slow
                            ; =>number_path
                            ; mov rax, QWORD [rcx+function]
                            ; cmp QWORD [r9+16], rax ; jne =>slow
                            ; mov r14d, edx
                            ; mov r8, QWORD [r9+24] ; shl r8, BYTE 32
                            ; mov eax, argv ; or r8, rax
                            ; mov edx, receiver ; shl rdx, BYTE 32
                            ; mov eax, dest ; or rdx, rax
                            ; mov rcx, r12);
                        let number_helper =
                            jit_bridge::jit_number_call as *const () as i64;
                        call_helper!(number_helper);
                        dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
                            ; cmp eax, BYTE 1
                            ; je =>labels[&successor_pc] ; ja =>collected
                            ; jmp =>slow
                            // Math, String and Array operations (bit 23,
                            // operation and argument count in guard).
                            ; =>builtin_op_path
                            ; mov rax, QWORD [rcx+function]
                            ; cmp QWORD [r9+16], rax ; jne =>slow
                            ; mov r14d, edx
                            ; mov r8, QWORD [r9+24] ; shl r8, BYTE 32
                            ; mov eax, argv ; or r8, rax
                            ; mov edx, receiver ; shl rdx, BYTE 32
                            ; mov eax, dest ; or rdx, rax
                            ; mov rcx, r12);
                        let builtin_op_helper =
                            jit_bridge::jit_builtin_op_call as *const () as i64;
                        call_helper!(builtin_op_helper);
                        dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
                            ; cmp eax, BYTE 1
                            ; je =>labels[&successor_pc] ; ja =>collected
                            ; =>slow);
                    }
                    if instr.opcode() == OpCode::Call
                        && matches!(instr.get_raw_operand_unsigned(3), 1 | 2)
                        && tier.is_none()
                        && !collect_stats
                        && id < 0xff_ffff
                        && instructions.get(index + 1).is_some()
                    {
                        // Global number functions (bit 30, op in
                        // guard): parseFloat/parseInt/Number/String
                        // keyed by function identity. Receiver slot
                        // is packed as argv (ignored by the helper).
                        let dest = reg(0)?;
                        let function = reg(1)?;
                        let argv = reg(2)?;
                        let successor_pc = instructions[index + 1].1;
                        let slow = ops.new_dynamic_label();
                        let slot = jit_bridge::ic_slot(id, pc) as i32;
                        let entry_off = slot * 40;
                        let table_off = jit_bridge::ic_table_offset();
                        let key = ((id << 32) | pc as u64) as i64;
                        dynasm!(ops
                            ; mov r9, QWORD [r12+table_off]
                            ; lea r9, [r9+entry_off]
                            ; mov r10, QWORD key
                            ; cmp QWORD [r9], r10 ; jne =>slow
                            ; test DWORD [r9+32], 0x40000000 ; jz =>slow
                            ; mov rax, QWORD [rcx+function]
                            ; cmp QWORD [r9+16], rax ; jne =>slow
                            ; mov r14d, edx
                            ; mov r8, QWORD [r9+24] ; shl r8, BYTE 32
                            ; mov eax, argv ; or r8, rax
                            ; mov edx, argv ; shl rdx, BYTE 32
                            ; mov eax, dest ; or rdx, rax
                            ; mov rcx, r12);
                        let number_helper =
                            jit_bridge::jit_number_call as *const () as i64;
                        call_helper!(number_helper);
                        let collected = collected!();
                        dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
                            ; cmp eax, BYTE 1
                            ; je =>labels[&successor_pc] ; ja =>collected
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
                        let string_kind =
                            crate::runtime::HeapItemKind::StringValue as i8;
                        dynasm!(ops
                            ; mov rax, QWORD [rcx+source]
                            ; mov r8, rax ; shr r8, BYTE 48
                            ; test r8d, r8d ; jnz =>helper_path
                            ; mov r8, QWORD [rax]
                            ; cmp BYTE [r8+16], string_kind ; jne =>slow
                            ; mov QWORD [rcx+dest], rax
                            ; jmp =>labels[&successor_pc]
                            ; =>helper_path
                            ; mov r14d, edx
                            ; mov rcx, r12 ; mov edx, dest
                            ; mov r8d, source ; xor r9d, r9d
                            );
                        let helper = jit_bridge::jit_to_string_fast as *const () as i64;
                        call_helper!(helper);
                        let collected = collected!();
                        dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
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
                        let shape_kind =
                            crate::runtime::HeapItemKind::Shape as i8;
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
                    // Inline bump allocation: allocation bytecodes
                    // whose result layout is fixed by the site
                    // (object literal, closure, dense array literal,
                    // scope) bump the VM's allocation region and
                    // initialize the header inline, instead of paying
                    // the effectful helper per allocation. The region
                    // is a slice of the current semispace carved by
                    // the slow helper (heap top already past its
                    // limit, so Rust allocation cannot overlap it);
                    // the GC epoch check rejects a region left over
                    // from before a collection. The alloc cache entry
                    // (shape + guard function + kind extra, filled by
                    // the slow helper from the interpreter-created
                    // object and repaired on GC) makes the cached
                    // layout exact for this site: same guard function
                    // means same realm and constants. The object is
                    // fully initialized before the next safepoint --
                    // shape first, then the remaining header fields
                    // and inline slots -- so GC tracing never sees a
                    // partially initialized object. No write barrier
                    // is needed in the non-generational semispace;
                    // when a nursery lands (survey item 11) the
                    // barrier hook point is the publication store to
                    // the destination slot below, and stores into the
                    // fresh (young) object itself stay barrier-free.
                    let inline_alloc = inline_alloc_enabled();
                    // Push-scope slot count is fixed by the scope-names
                    // constant, resolved at compile time.
                    let push_scope_slots = match instr.opcode() {
                        OpCode::PushLexicalScope | OpCode::PushFunctionScope => {
                            let index = instr.get_raw_operand_unsigned(0) as usize;
                            function.constant_table_ptr().and_then(|table| {
                                let value = table.get_constant(index);
                                value.is::<crate::runtime::scope_names::ScopeNames>().then(|| {
                                    value
                                        .as_pointer()
                                        .cast::<crate::runtime::scope_names::ScopeNames>()
                                        .len()
                                })
                            })
                        }
                        _ => None,
                    };
                    let alloc_site = inline_alloc
                        && tier.is_none()
                        && !collect_stats
                        && id < 0xff_ffff
                        && instructions.get(index + 1).is_some()
                        && match instr.opcode() {
                            OpCode::NewObject => instr.get_raw_operand_unsigned(1) <= 16,
                            OpCode::NewArray => instr.get_raw_operand_unsigned(1) <= 32,
                            OpCode::NewClosure
                            | OpCode::NewAsyncClosure
                            | OpCode::NewGenerator
                            | OpCode::NewAsyncGenerator => true,
                            OpCode::PushLexicalScope | OpCode::PushFunctionScope => {
                                push_scope_slots.is_some_and(|slots| slots <= 32)
                            }
                            OpCode::DupScope => true,
                            _ => false,
                        };
                    if alloc_site {
                        let is_scope = matches!(
                            instr.opcode(),
                            OpCode::PushLexicalScope | OpCode::PushFunctionScope
                        );
                        let is_dup_scope = instr.opcode() == OpCode::DupScope;
                        let scope_slot =
                            (crate::runtime::bytecode::stack_frame::SCOPE_SLOT_INDEX * 8) as i32;
                        let dest = if is_scope || is_dup_scope {
                            scope_slot
                        } else {
                            reg(0)?
                        };
                        let successor_pc = instructions[index + 1].1;
                        let slow = ops.new_dynamic_label();
                        let entry_off = (jit_bridge::alloc_slot(id, pc) * 40) as i32;
                        let key = ((id << 32) | pc as u64) as i64;
                        let table_off = jit_bridge::alloc_table_offset();
                        let cur_off = jit_bridge::alloc_current_offset();
                        let limit_off = jit_bridge::alloc_limit_offset();
                        let epoch_off = jit_bridge::alloc_epoch_offset();
                        let cx_off = jit_bridge::cx_offset();
                        let gc_epoch_off = jit_bridge::gc_epoch_offset();
                        let named_off = jit_bridge::alloc_default_named_offset();
                        let array_off = jit_bridge::alloc_default_array_offset();
                        let closure_slot = (crate::runtime::bytecode::stack_frame::CLOSURE_SLOT_INDEX
                            * 8) as i32;
                        let function_off =
                            crate::runtime::bytecode::function::CLOSURE_FUNCTION_OFFSET as i32;
                        let named_field =
                            crate::runtime::object_value::OBJECT_NAMED_PROPERTIES_OFFSET as i32;
                        let array_field =
                            crate::runtime::object_value::OBJECT_ARRAY_PROPERTIES_OFFSET as i32;
                        let hash_field =
                            crate::runtime::object_value::OBJECT_HASH_CODE_OFFSET as i32;
                        let inline_base =
                            crate::runtime::object_value::OBJECT_INLINE_PROPERTIES_OFFSET as i32;
                        let is_object = instr.opcode() == OpCode::NewObject;
                        let is_array = instr.opcode() == OpCode::NewArray;
                        let num_properties = if is_object {
                            instr.get_raw_operand_unsigned(1) as i32
                        } else {
                            0
                        };
                        let capacity = if is_array {
                            instr.get_raw_operand_unsigned(1) as i32
                        } else {
                            0
                        };
                        let scope_off =
                            crate::runtime::bytecode::function::CLOSURE_SCOPE_OFFSET as i32;
                        let array_object_size =
                            crate::runtime::array_object::ARRAY_OBJECT_SIZE as i32;
                        let dense_header =
                            crate::runtime::array_properties::DENSE_ARRAY_HEADER_SIZE as i32;
                        let scope_slots = push_scope_slots.unwrap_or(0) as i32;
                        let scope_data_off =
                            crate::runtime::scope::SCOPE_SLOTS_DATA_OFFSET as i32;
                        let size = if is_scope {
                            scope_data_off + scope_slots * 8
                        } else if is_object {
                            inline_base + num_properties * 8
                        } else if is_array {
                            if capacity == 0 {
                                array_object_size
                            } else {
                                array_object_size + dense_header + capacity * 8
                            }
                        } else {
                            scope_off + 8
                        };
                        let undefined_bits = Value::undefined().as_raw_bits() as i64;
                        dynasm!(ops
                            ; mov r10, QWORD [r12+table_off]
                            ; lea r10, [r10+entry_off]
                            ; mov rax, QWORD key
                            ; cmp QWORD [r10], rax ; jne =>slow
                            ; mov rax, QWORD [rcx+closure_slot]
                            ; mov rax, QWORD [rax+function_off]
                            ; cmp QWORD [r10+16], rax ; jne =>slow
                            ; mov rax, QWORD [r12+cx_off]
                            ; mov rax, QWORD [rax+gc_epoch_off]
                            ; cmp QWORD [r12+epoch_off], rax ; jne =>slow
                            ; mov r11, QWORD [r12+cur_off]);
                        if is_dup_scope {
                            // Size and slot count come from the entry
                            // meta; the source scope must match the
                            // cached slot count exactly.
                            let slots_len_off =
                                crate::runtime::scope::SCOPE_SLOTS_LEN_OFFSET as i32;
                            dynasm!(ops
                                ; mov r8, QWORD [rcx+scope_slot]
                                ; mov eax, DWORD [r10+32]
                                ; mov r9d, eax ; shr r9d, BYTE 24
                                ; cmp QWORD [r8+slots_len_off], r9 ; jne =>slow
                                ; shr eax, BYTE 8 ; and eax, 0xffff
                                ; lea rax, [r11+rax]
                                ; cmp rax, QWORD [r12+limit_off] ; ja =>slow
                                ; mov QWORD [r12+cur_off], rax);
                        } else {
                            dynasm!(ops
                                ; lea rax, [r11+size]
                                ; cmp rax, QWORD [r12+limit_off] ; ja =>slow
                                ; mov QWORD [r12+cur_off], rax);
                        }
                        if is_scope || is_dup_scope {
                            // Scope header: shape first, then kind,
                            // parent, scope names, object, slot count
                            // and undefined slots (dup-scope copies the
                            // source scope wholesale below instead).
                            let kind_off = crate::runtime::scope::SCOPE_KIND_OFFSET as i32;
                            let parent_off = crate::runtime::scope::SCOPE_PARENT_OFFSET as i32;
                            let names_off = crate::runtime::scope::SCOPE_NAMES_OFFSET as i32;
                            let object_off = crate::runtime::scope::SCOPE_OBJECT_OFFSET as i32;
                            let slots_len_off =
                                crate::runtime::scope::SCOPE_SLOTS_LEN_OFFSET as i32;
                            if is_dup_scope {
                                let copy_loop = ops.new_dynamic_label();
                                let copy_done = ops.new_dynamic_label();
                                dynasm!(ops
                                    ; mov r8, QWORD [rcx+scope_slot]
                                    ; mov eax, DWORD [r10+32]
                                    ; shr eax, BYTE 8 ; and eax, 0xffff
                                    ; xor r9d, r9d
                                    ; =>copy_loop
                                    ; cmp r9, rax ; jae =>copy_done
                                    ; mov r10, QWORD [r8+r9]
                                    ; mov QWORD [r11+r9], r10
                                    ; add r9, BYTE 8
                                    ; jmp =>copy_loop
                                    ; =>copy_done);
                            } else {
                                let kind_byte = match instr.opcode() {
                                    OpCode::PushLexicalScope => {
                                        crate::runtime::scope::ScopeKind::Lexical as i8
                                    }
                                    _ => crate::runtime::scope::ScopeKind::Function as i8,
                                };
                                dynasm!(ops
                                    ; mov rax, QWORD [r10+8]
                                    ; mov QWORD [r11], rax
                                    ; mov QWORD [r11+8], 0
                                    ; mov BYTE [r11+kind_off], kind_byte
                                    ; mov rax, QWORD [rcx+scope_slot]
                                    ; mov QWORD [r11+parent_off], rax
                                    ; mov rax, QWORD [r10+24]
                                    ; mov QWORD [r11+names_off], rax
                                    ; mov QWORD [r11+object_off], 0
                                    ; mov eax, scope_slots
                                    ; mov QWORD [r11+slots_len_off], rax);
                                if scope_slots > 0 {
                                    dynasm!(ops ; mov rax, QWORD undefined_bits);
                                    for slot in 0..scope_slots {
                                        let at = scope_data_off + slot * 8;
                                        dynasm!(ops ; mov QWORD [r11+at], rax);
                                    }
                                }
                            }
                        } else {
                        dynasm!(ops
                            ; mov rax, QWORD [r10+8]
                            ; mov QWORD [r11], rax
                            ; mov rax, QWORD [r12+named_off]
                            ; mov QWORD [r11+named_field], rax);
                        if is_array && capacity > 0 {
                            // Array properties block follows the array
                            // object in the same bump allocation.
                            dynasm!(ops
                                ; lea rax, [r11+array_object_size]
                                ; mov QWORD [r11+array_field], rax);
                        } else {
                            dynasm!(ops
                                ; mov rax, QWORD [r12+array_off]
                                ; mov QWORD [r11+array_field], rax);
                        }
                        dynasm!(ops ; mov QWORD [r11+hash_field], 0);
                        if num_properties > 0 {
                            dynasm!(ops ; mov rax, QWORD undefined_bits);
                            for slot in 0..num_properties {
                                let at = inline_base + slot * 8;
                                dynasm!(ops ; mov QWORD [r11+at], rax);
                            }
                        }
                        if is_array {
                            // is_length_writable byte plus padding, then
                            // the dense block: shape (entry extra),
                            // length 0, capacity. Elements stay
                            // uninitialized exactly as in
                            // DenseArrayProperties::new; GC visits only
                            // `length` of them.
                            let writable_off =
                                crate::runtime::array_object::ARRAY_LENGTH_WRITABLE_OFFSET
                                    as i32;
                            dynasm!(ops ; mov DWORD [r11+writable_off], 1);
                            if capacity > 0 {
                                let dense_len_off = array_object_size
                                    + crate::runtime::array_properties::DENSE_ARRAY_LEN_OFFSET
                                        as i32;
                                let dense_cap_off = array_object_size
                                    + crate::runtime::array_properties::DENSE_ARRAY_CAPACITY_OFFSET
                                        as i32;
                                dynasm!(ops
                                    ; mov rax, QWORD [r10+24]
                                    ; mov QWORD [r11+array_object_size], rax
                                    ; mov QWORD [r11+dense_len_off], 0
                                    ; mov eax, capacity
                                    ; mov QWORD [r11+dense_cap_off], rax);
                            }
                        } else if !is_object {
                            // Lazy closure: function constant from the
                            // alloc entry, current scope from the frame.
                            dynasm!(ops
                                ; mov rax, QWORD [r10+24]
                                ; mov QWORD [r11+function_off], rax
                                ; mov rax, QWORD [rcx+scope_slot]
                                ; mov QWORD [r11+scope_off], rax);
                        }
                        }
                        dynasm!(ops
                            ; mov QWORD [rcx+dest], r11
                            ; jmp =>labels[&successor_pc]
                            ; =>slow);
                    }
                    if route == Route::GeneralCall
                        && matches!(
                            instr.opcode(),
                            OpCode::Call | OpCode::CallWithReceiver | OpCode::Construct
                        )
                        && tier.is_none()
                        && !collect_stats
                        && !direct_link
                        && super::chain_enabled()
                        && (instr.opcode() != OpCode::Construct || inline_alloc_enabled())
                        && id < 0xff_ffff
                        && let Some((_, successor_pc, _)) = instructions.get(index + 1)
                        && let Some(successor) = labels.get(successor_pc)
                    {
                        // Chain call/construct: inline frame push +
                        // native jump to the resident callee body on
                        // a call-table hit; miss falls through to
                        // the helper call below, which fills the
                        // entry (for construct, after the nested
                        // dispatch completes). Construct operands:
                        // dest, function, new_target, argv, argc.
                        let with_receiver =
                            instr.opcode() == OpCode::CallWithReceiver;
                        let is_construct = instr.opcode() == OpCode::Construct;
                        let argc = instr.get_raw_operand_unsigned(
                            if with_receiver || is_construct { 4 } else { 3 },
                        );
                        if argc <= 64 {
                            emit_chain_call(
                                &mut ops,
                                id,
                                pc,
                                reg(0)?,
                                reg(1)?,
                                if with_receiver { Some(reg(2)?) } else { None },
                                if is_construct { Some(reg(2)?) } else { None },
                                reg(if with_receiver || is_construct { 3 } else { 2 })?,
                                argc as i32,
                                *successor,
                                *successor_pc,
                            );
                        }
                    }
                    let successor = instructions.get(index + 1).copied();
                    let can_resume =
                        successor.is_some_and(|(instr, pc, route)| can_resume_at(instr, pc, route));
                    let successor_pc = successor.map_or(pc, |(_, pc, _)| pc);
                    let after_pc = i32::try_from(successor_pc).ok()?;
                    let call = match route {
                        Route::Call => call_helper as *const () as i64,
                        Route::GeneralCall => jit_bridge::jit_call_bytecode as *const () as i64,
                        _ if alloc_site => jit_bridge::jit_alloc_bytecode as *const () as i64,
                        _ => jit_bridge::jit_effectful_bytecode as *const () as i64,
                    };
                    dynasm!(ops ; mov r14d, edx);
                    if can_resume {
                        dynasm!(ops ; mov r9d, JitNamedStoreResume::Eligible as i32
                            ; mov eax, JitNamedStoreResume::BudgetExhausted as i32
                            ; test edx, edx ; cmovz r9d, eax);
                    } else {
                        dynasm!(ops ; mov r9d, JitNamedStoreResume::Ineligible as i32);
                    }
                    dynasm!(ops ; mov rcx, r12 ; mov r8, r13
                        ; mov DWORD [r8+helper_remaining_offset], edx);
                    if alloc_site {
                        // Alloc slow helper takes the packed site key
                        // (code id << 32 | pc) instead of the bare pc.
                        let packed = ((id << 32) | pc as u64) as i64;
                        dynasm!(ops ; mov rdx, QWORD packed);
                    } else {
                        dynasm!(ops ; mov edx, pc as i32);
                    }
                        call_helper!(call);
                        dynasm!(ops
                        ; mov edx, r14d);
                    emit_effect_exit(
                        &mut ops,
                        can_resume.then(|| labels[&successor_pc]),
                        Some(pc as u32),
                        after_pc,
                        (route == Route::GeneralCall).then_some(pc as i32),
                        (direct_link && route == Route::GeneralCall).then_some(direct_link_stub),
                    );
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
                    let array_kind =
                        crate::runtime::HeapItemKind::ArrayObject as i8;
                    let dense_kind =
                        crate::runtime::HeapItemKind::DenseArrayProperties as i8;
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
                    // Elements-kind validation, value first: a SMI
                    // fits every kind, a double fits Double and
                    // Elements, anything else fits only Elements. A
                    // value that widens the kind bumps the kind
                    // field inline before the store (a transition is
                    // only that write; slots keep the Value encoding
                    // in every kind and nothing allocates in
                    // between), so type-changing stores never take
                    // an effectful bytecode miss. All other guards
                    // (receiver, key, denseness, bounds, hole) miss
                    // to the generic helper exactly as before.
                    if is_append {
                        // Array literal append: index == len < cap.
                        dynasm!(ops
                            ; cmp r9d, DWORD [r10+8] ; jne =>miss_save
                            ; cmp r9, QWORD [r10+16] ; jae =>miss_save
                            ; mov rax, QWORD [rcx+value]
                            ; mov r11, rax ; shr r11, BYTE 48
                            ; cmp r11d, smi_tag ; je >append_store
                            ; test r11d, r11d ; jz >append_nonnumber
                            ; cmp r11d, 0x8002 ; jb >append_double_val
                            ; cmp r11d, 0x8006 ; jbe >append_nonnumber
                            ; append_double_val:
                            ; cmp BYTE [r10+12], 0 ; jne >append_store
                            ; mov DWORD [r10+12], 1
                            ; jmp >append_store
                            ; append_nonnumber:
                            ; cmp BYTE [r10+12], 2 ; je >append_store
                            ; mov DWORD [r10+12], 2
                            ; append_store:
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
                            ; mov r11, rax ; shr r11, BYTE 48
                            ; cmp r11d, smi_tag ; je >store_store
                            ; test r11d, r11d ; jz >store_nonnumber
                            ; cmp r11d, 0x8002 ; jb >store_double_val
                            ; cmp r11d, 0x8006 ; jbe >store_nonnumber
                            ; store_double_val:
                            ; cmp BYTE [r10+12], 0 ; jne >store_store
                            ; mov DWORD [r10+12], 1
                            ; jmp >store_store
                            ; store_nonnumber:
                            ; cmp BYTE [r10+12], 2 ; je >store_store
                            ; mov DWORD [r10+12], 2
                            ; store_store:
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
                        ; mov r14d, edx);
                    if !is_append && !collect_stats {
                        // String-key own-existing store fast path
                        // before the generic effectful helper.
                        let set_helper =
                            jit_bridge::jit_set_element as *const () as i64;
                        dynasm!(ops
                            ; mov rcx, r12 ; mov edx, object
                            ; mov r8d, key ; mov r9d, value
                            );
                            call_helper!(set_helper);
                            let collected = collected!();
                            dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
                            ; cmp eax, BYTE 1
                            ; je =>labels[&successor_pc] ; ja =>collected);
                    }
                    dynasm!(ops ; jmp =>miss);
                    cold.push(ColdBlock::StoreMiss {
                        label: miss,
                        combined: false,
                        can_resume,
                        successor: can_resume.then(|| labels[&successor_pc]),
                        after_pc: i32::try_from(successor_pc).ok()?,
                        pc,
                        effectful: jit_bridge::jit_effectful_bytecode as *const () as i64,
                        after: Some(labels[&successor_pc]),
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
                    let combined_named_store = combined_named_store
                        && instr.opcode() == OpCode::SetNamedProperty;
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
                    let packed = ((cache_index as u64)
                        | ((pc as u64) << 20)
                        | (ic_id << 40)) as i64;
                    if !combined_named_store
                        && tier.is_none()
                        && !collect_stats
                        && ic_id != 0xff_ffff
                    {
                        // Eight-way inline-cache store check, mirroring
                        // the read IC: r9 walks the slot group, r11d
                        // counts ways until the value load.
                        let slow = ops.new_dynamic_label();
                        let after_helper = ops.new_dynamic_label();
                        let external = ops.new_dynamic_label();
                        let transition = ops.new_dynamic_label();
                        let transition_external = ops.new_dynamic_label();
                        let check_way = ops.new_dynamic_label();
                        let miss_way = ops.new_dynamic_label();
                        let slot = (jit_bridge::ic_slot(id, pc) & !7) as i32;
                        let entry_off = slot * 40;
                        let table_off = jit_bridge::ic_table_offset();
                        let key = ((id << 32) | pc as u64) as i64;
                        let true_bits = Value::bool(true).as_raw_bits() as i64;
                        let done_restore = ops.new_dynamic_label();
                        let miss_restore = ops.new_dynamic_label();
                        let name_index = instr.get_raw_operand_unsigned(1) as i32;
                        let data_off =
                            crate::runtime::bytecode::constant_table::CONSTANT_TABLE_DATA_OFFSET
                                as i32;
                        let mega_helper =
                            jit_bridge::jit_set_named_property_mega as *const () as i64;
                        let site = ((pc as u64) | (id << 20)) as i64;
                        let slots =
                            ((object as u32 as u64) | ((value as u32 as u64) << 32)) as i64;
                        let is_set = instr.opcode() == OpCode::SetNamedProperty;
                        if is_set {
                            // Store guard repatching, mirroring reads.
                            let patched_miss = ops.new_dynamic_label();
                            dynasm!(ops
                                ; mov rax, QWORD [rcx+object]
                                ; mov r8, rax ; shr r8, BYTE 48
                                ; test r8d, r8d);
                            let jne1 = ops.offset().0 as u32 + 2;
                            dynasm!(ops
                                ; jnz =>slow
                                ; mov r8, QWORD [rax]
                                ; mov r10, QWORD 0);
                            let shape_off = (ops.offset().0 - 8) as u32;
                            dynasm!(ops ; cmp r8, r10);
                            let jne2 = ops.offset().0 as u32 + 2;
                            dynasm!(ops
                                ; jne =>slow
                                ; mov r11, QWORD [rcx+value]
                                ; mov QWORD [rax+256], r11);
                            let disp_off = (ops.offset().0 - 4) as u32;
                            dynasm!(ops
                                ; jmp =>after_helper
                                ; =>patched_miss);
                            let ic_entry = ops.offset().0 as u32;
                            patch_sites.push((
                                pc, shape_off, disp_off, jne1, jne2, ic_entry,
                            ));
                        }
                        dynasm!(ops
                            ; mov rax, QWORD [rcx+object]
                            ; mov r8, rax ; shr r8, BYTE 48
                            ; test r8d, r8d ; jnz =>slow
                            ; mov r8, QWORD [rax]
                            ; mov r9, QWORD [r12+table_off]
                            ; lea r9, [r9+entry_off]
                            ; xor r11d, r11d
                            ; mov r10, QWORD key
                            ; =>check_way
                            ; cmp QWORD [r9+8], r8 ; jne =>miss_way
                            ; cmp QWORD [r9], r10 ; jne =>miss_way
                            ; mov r10d, DWORD [r9+32]
                            ; test r10d, 0x400000 ; jnz =>transition
                            ; cmp QWORD [r9+24], BYTE 0 ; jne =>slow
                            ; mov r11, QWORD [rcx+value]
                            ; test r10d, 0x10000 ; jnz =>external
                            ; movzx r10d, r10w
                            ; mov QWORD [rax+r10], r11 ; jmp =>after_helper
                            ; =>external ; mov rax, QWORD [rax+8]
                            ; movzx r10d, r10w
                            ; mov QWORD [rax+r10], r11 ; jmp =>after_helper
                            ; =>miss_way
                            ; inc r11d ; cmp r11d, BYTE 8 ; jae =>slow
                            ; add r9, BYTE 40 ; jmp =>check_way
                            // Shape transition: validate the guard, then
                            // store and install the new shape (proto field).
                            // External locations hold an index; the named
                            // properties vec is len@8, capacity@16, data@24.
                            ; =>transition
                            ; cmp QWORD [r9+24], BYTE 0 ; je >guard_ok
                            ; mov r11, QWORD [r9+24]
                            ; mov r8, QWORD true_bits
                            ; cmp QWORD [r11+8], r8 ; jne =>slow
                            ; guard_ok:
                            ; mov r11, QWORD [rcx+value]
                            ; test r10d, 0x10000 ; jnz =>transition_external
                            ; movzx r10d, r10w
                            ; mov QWORD [rax+r10], r11
                            ; mov r10, QWORD [r9+16]
                            ; mov QWORD [rax], r10 ; jmp =>after_helper
                            ; =>transition_external
                            ; movzx r10d, r10w
                            ; mov r8, QWORD [rax+8]
                            ; cmp r10, QWORD [r8+8] ; jne =>slow
                            ; cmp r10, QWORD [r8+16] ; jae =>slow
                            ; mov QWORD [r8+r10*8+24], r11
                            ; inc QWORD [r8+8]
                            ; mov r10, QWORD [r9+16]
                            ; mov QWORD [rax], r10 ; jmp =>after_helper
                            ; =>slow);
                        dynasm!(ops ; mov r14d, edx
                            ; mov rcx, r12 ; mov edx, object ; mov r8d, value
                            ; mov r9, QWORD packed
                            );
                            call_helper!(helper);
                            dynasm!(ops
                            ; test eax, eax ; jnz =>done_restore);
                        if is_set {
                            dynasm!(ops ; mov rcx, rbx
                                ; mov rax, QWORD [rcx+32]
                                ; mov r8, QWORD [rax+name_index*8+data_off]
                                ; mov rcx, r12 ; mov rdx, QWORD site
                                ; mov r9, QWORD slots
                                );
                                call_helper!(mega_helper);
                                dynasm!(ops
                                ; test eax, eax ; jz =>miss_restore);
                        } else {
                            dynasm!(ops ; jmp =>miss_restore);
                        }
                        dynasm!(ops ; =>done_restore
                            ; mov rcx, rbx ; mov edx, r14d
                            ; jmp =>after_helper
                            ; =>miss_restore
                            ; mov rcx, rbx ; mov edx, r14d
                            ; jmp =>miss
                            ; =>after_helper);
                    } else if combined_named_store {
                        // Bytecode is bounded to 16 KiB above; cache occupies the low 32 bits,
                        // followed by a 16-bit PC and the two-bit resume state.
                        let offsets = ((value as u32 as u64) << 32 | object as u32 as u64) as i64;
                        let site =
                            ((pc as u64) << NAMED_STORE_PC_SHIFT | cache as u32 as u64) as i64;
                        let combined = combined_helper as *const () as i64;
                        dynasm!(ops ; mov r14d, edx
                            ; mov rcx, r12 ; mov rdx, QWORD offsets
                            ; mov r8, QWORD site ; mov r9, r13);
                        if can_resume {
                            let eligible = ((JitNamedStoreResume::Eligible as u64)
                                << NAMED_STORE_RESUME_SHIFT)
                                as i64;
                            let exhausted = ((JitNamedStoreResume::BudgetExhausted as u64)
                                << NAMED_STORE_RESUME_SHIFT)
                                as i64;
                            dynasm!(ops ; mov rax, QWORD eligible ; mov r10, QWORD exhausted
                                ; cmp r14d, BYTE 0 ; cmovz rax, r10 ; or r8, rax);
                        }
                        dynasm!(ops ; mov eax, r14d ; mov DWORD [r9+helper_remaining_offset], eax
                            );
                            call_helper!(combined);
                            dynasm!(ops
                            ; mov edx, r14d
                            ; test eax, eax ; jnz =>miss
                            ; mov rcx, rbx);
                    } else {
                        dynasm!(ops ; mov r14d, edx
                            ; mov rcx, r12 ; mov edx, object ; mov r8d, value
                            ; mov r9, QWORD packed
                            );
                            call_helper!(helper);
                            dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
                            ; test eax, eax ; jz =>miss);
                    }
                    cold.push(ColdBlock::StoreMiss {
                        label: miss,
                        combined: combined_named_store,
                        can_resume,
                        successor: can_resume.then(|| labels[&successor_pc]),
                        after_pc,
                        pc,
                        effectful,
                        after: Some(labels[&successor_pc]),
                    });
                }
                Route::Mov => {
                    if !dead_writes.contains(&index) {
                        let d = reg(0)?;
                        let s = reg(1)?;
                        if must_double(d)
                            && (!must_double(s) || maybe_canonical(s))
                            && !const_double_known.contains_key(&s)
                        {
                            emit_double_binary(
                                &mut ops,
                                d,
                                double_operand!(s),
                                DoubleOperand::ConstDouble((-0.0f64).to_bits() as i64),
                                3,
                                fallback,
                                None,
                                double_xmm_of(d),
                            );
                        } else if let Some(reg) = smi_cache_reg(d) {
                            // Source is a SMI candidate or immediate
                            // slot by classification; load its
                            // payload with a tag check (the source
                            // slot is authoritative) and write
                            // through.
                            load_src!(operand_src(s), false, fallback);
                            emit_cache_mov_scratch(&mut ops, reg, false, true);
                            emit_cache_store_tagged(&mut ops, reg, d);
                        } else if let Some(xmm) = double_xmm_of(d) {
                            // Source is a double candidate or
                            // constant slot: copy bits, decode into
                            // the XMM cache register.
                            dynasm!(ops ; mov rax, QWORD [rcx+s]
                                ; mov QWORD [rcx+d], rax);
                            emit_load_double_cache(&mut ops, d, xmm);
                        } else {
                            dynasm!(ops ; mov rax, QWORD [rcx+s] ; mov QWORD [rcx+d], rax);
                        }
                    }
                }
                Route::Immediate => {
                    if !dead_writes.contains(&index) {
                        let d = reg(0)?;
                        let imm = instr.get_raw_operand_signed(1) as i32;
                        if let Some(reg) = smi_cache_reg(d) {
                            emit_cache_set_imm(&mut ops, reg, d, imm);
                        } else {
                            let v = Value::raw_smi(imm).as_raw_bits() as i64;
                            dynasm!(ops ; mov rax, QWORD v ; mov QWORD [rcx+d], rax);
                        }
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
                            after: resume_after!(),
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
                            after: resume_after!(),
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
                            || number_known.contains(&l)
                            || (!immediate
                                && (double_known.contains(&reg(2)?)
                                    || number_known.contains(&reg(2)?))))
                    {
                        let lhs = double_operand!(l);
                        let rhs = if immediate {
                            DoubleOperand::Imm(instr.get_raw_operand_signed(2) as i32)
                        } else {
                            double_operand!(reg(2)?)
                        };
                        emit_double_binary(
                            &mut ops,
                            d,
                            lhs,
                            rhs,
                            0,
                            miss_target,
                            None,
                            double_xmm_of(d),
                        );
                    } else if op == 0 {
                        // Division inlines like the numeric slow path;
                        // non-numbers take the guard exit.
                        let rhs = if immediate {
                            Ok(Value::number(instr.get_raw_operand_signed(2) as i32)
                                .as_raw_bits() as i64)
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
                        if immediate {
                            load_src!(operand_src(l), false, slow);
                            let v = instr.get_raw_operand_signed(2) as i32;
                            dynasm!(ops ; mov r10d, v);
                        } else {
                            load_operands!(l, reg(2)?, slow);
                        }
                        dynasm!(ops ; test r10d, r10d ; jz =>slow
                            ; cmp r10d, BYTE -1 ; jne >rem_go
                            ; cmp r9d, -2147483648 ; je =>slow
                            ; rem_go:
                            ; mov r8d, edx ; mov eax, r9d ; cdq ; idiv r10d
                            ; mov r9d, edx ; mov edx, r8d
                            // A zero remainder of a negative dividend is -0.
                            ; test r9d, r9d ; jnz >rem_sign_ok
                            ; test eax, eax ; jz >rem_sign_ok
                            ; xor eax, r10d ; js =>slow
                            ; rem_sign_ok:);
                        store_smi_dest!(d);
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
                            after: resume_after!(),
                        });
                    } else {
                        // Exp stays on the helper.
                        let helper = jit_number_binary as *const () as i64;
                        dynasm!(ops ; mov r14d, edx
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
                            ; mov rcx, rbx ; mov edx, r14d
                            ; mov r8, QWORD empty ; cmp rax, r8 ; je =>miss_target
                            ; mov QWORD [rcx+d], rax);
                    }
                }
                Route::BitNot => {
                    let d = reg(0)?;
                    let s = reg(1)?;
                    load_src!(operand_src(s), false, fallback);
                    dynasm!(ops ; not r9d);
                    store_smi_dest!(d);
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
                        && (immediate
                            || imm_known.contains_key(&r)
                            || smi_known.contains(&r));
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
                        // Operand sources that are already SMI
                        // payloads skip the ToInt32 classification;
                        // a dense element fact classifies from R8
                        // so double elements still convert inline.
                        macro_rules! load_int32_src {
                            ($slot:expr, $reg:ident, $to_r10:expr) => {{
                                match operand_src($slot) {
                                    OperandSrc::Slot(slot) => {
                                        if smi_known.contains(&slot) {
                                            dynasm!(ops ; mov $reg, QWORD [rcx+slot]);
                                        } else {
                                            load_int32!(slot, $reg);
                                        }
                                    }
                                    OperandSrc::Elem => {
                                        let done = ops.new_dynamic_label();
                                        let zero = ops.new_dynamic_label();
                                        let dbl = ops.new_dynamic_label();
                                        let limit = (9223372036854775808.0f64)
                                            .to_bits()
                                            as i64;
                                        let abs_mask =
                                            0x7fff_ffff_ffff_ffffi64;
                                        dynasm!(ops
                                            ; mov $reg, r8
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
                                    }
                                    src => {
                                        load_src!(src, $to_r10, fallback);
                                    }
                                }
                            }};
                        }
                        load_int32_src!(l, r9, false);
                        if immediate {
                            dynasm!(ops ; mov r10d, r);
                        } else if let Some(&imm) = imm_known.get(&r) {
                            dynasm!(ops ; mov r10d, imm);
                        } else {
                            load_int32_src!(r, r10, true);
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
                        store_smi_dest!(d);
                    }
                    if is_shr {
                        cold.push(ColdBlock::ShrDouble {
                            label: shr_slow,
                            dest: d,
                            after: resume_after!(),
                        });
                    }
                }
                Route::IncDec => {
                    let d = reg(0)?;
                    if let Some(xmm) = double_xmm_of(d) {
                        let one = 1.0f64.to_bits() as i64;
                        dynasm!(ops ; mov rax, QWORD one ; movq xmm1, rax);
                        match (xmm, instr.opcode() == OpCode::Inc) {
                            (3, true) => dynasm!(ops ; addsd xmm3, xmm1),
                            (3, false) => dynasm!(ops ; subsd xmm3, xmm1),
                            (4, true) => dynasm!(ops ; addsd xmm4, xmm1),
                            (4, false) => dynasm!(ops ; subsd xmm4, xmm1),
                            _ => unreachable!("double cache xmm"),
                        }
                        emit_store_double_delayed_xmm(&mut ops, d, xmm);
                    } else if maybe_canonical(d) {
                        let step = if instr.opcode() == OpCode::Inc { 1 } else { -1 };
                        emit_double_binary(
                            &mut ops,
                            d,
                            DoubleOperand::Unknown(d),
                            DoubleOperand::Imm(step),
                            3,
                            fallback,
                            None,
                            None,
                        );
                    } else if double_delay && double_known.contains(&d) {
                        load_double!(ops, d, xmm0);
                        let one = 1.0f64.to_bits() as i64;
                        dynasm!(ops ; mov rax, QWORD one ; movq xmm1, rax);
                        if instr.opcode() == OpCode::Inc {
                            dynasm!(ops ; addsd xmm0, xmm1);
                        } else {
                            dynasm!(ops ; subsd xmm0, xmm1);
                        }
                        emit_store_double_delayed(&mut ops, d);
                    } else if let Some(reg) = smi_cache_reg(d) {
                        emit_cache_inc_dec(
                            &mut ops,
                            reg,
                            d,
                            instr.opcode() == OpCode::Inc,
                            fallback,
                        );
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
                        && smi_cache_reg(d).is_none()
                        && (must_double(d)
                            || double_known.contains(&l)
                            || number_known.contains(&l)
                            || (matches!(instr.opcode(), OpCode::Add | OpCode::Sub)
                                && (double_known.contains(&reg(2)?)
                                    || number_known.contains(&reg(2)?))));
                    // Cache/fact operand sources take the manual
                    // path; stencils load from slots.
                    let manual_operands = !matches!(
                        operand_src(l),
                        OperandSrc::Slot(_)
                    ) || (matches!(instr.opcode(), OpCode::Add | OpCode::Sub)
                        && !matches!(
                            operand_src(reg(2)?),
                            OperandSrc::Slot(_)
                        ));
                    if double_path {
                        let lhs = double_operand!(l);
                        let rhs = if matches!(instr.opcode(), OpCode::AddImm | OpCode::SubImm)
                        {
                            DoubleOperand::Imm(instr.get_raw_operand_signed(2) as i32)
                        } else {
                            double_operand!(reg(2)?)
                        };
                        let op = if matches!(instr.opcode(), OpCode::Add | OpCode::AddImm) {
                            3
                        } else {
                            4
                        };
                        emit_double_binary(
                            &mut ops,
                            d,
                            lhs,
                            rhs,
                            op,
                            miss_target,
                            None,
                            double_xmm_of(d),
                        );
                    } else if codegen == Codegen::C && !manual_operands {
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
                            OpCode::Add if imm_known.contains_key(&r) => {
                                c_add_imm(&mut ops, d, l, imm_known[&r], smi_tag, tag, numeric_slow, numeric_slow)
                            }
                            OpCode::Sub if imm_known.contains_key(&r) => {
                                c_sub_imm(&mut ops, d, l, imm_known[&r], smi_tag, tag, numeric_slow, numeric_slow)
                            }
                            OpCode::Add => c_add_reg(&mut ops, d, l, r, smi_tag, tag, numeric_slow, numeric_slow),
                            OpCode::Sub => c_sub_reg(&mut ops, d, l, r, smi_tag, tag, numeric_slow, numeric_slow),
                            OpCode::AddImm => {
                                c_add_imm(&mut ops, d, l, r, smi_tag, tag, numeric_slow, numeric_slow)
                            }
                            _ => c_sub_imm(&mut ops, d, l, r, smi_tag, tag, numeric_slow, numeric_slow),
                        }
                    } else if codegen == Codegen::B && !manual_operands {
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
                        if matches!(instr.opcode(), OpCode::Add | OpCode::Sub) {
                            load_operands!(l, reg(2)?, numeric_slow);
                        } else {
                            load_src!(operand_src(l), false, numeric_slow);
                            let v = instr.get_raw_operand_signed(2) as i32;
                            dynasm!(ops ; mov r10d, v);
                        }
                        if matches!(instr.opcode(), OpCode::Add | OpCode::AddImm) {
                            dynasm!(ops ; add r9d, r10d);
                        } else {
                            dynasm!(ops ; sub r9d, r10d);
                        }
                        dynasm!(ops ; jo =>numeric_slow);
                        store_smi_dest!(d);
                    }
                }
                Route::Mul => {
                    let d = reg(0)?;
                    let l = reg(1)?;
                    let double_path = double_delay
                        && smi_cache_reg(d).is_none()
                        && (must_double(d)
                            || double_known.contains(&l)
                            || number_known.contains(&l)
                            || (instr.opcode() == OpCode::Mul
                                && (double_known.contains(&reg(2)?)
                                    || number_known.contains(&reg(2)?))));
                    let manual_operands = !matches!(
                        operand_src(l),
                        OperandSrc::Slot(_)
                    ) || (instr.opcode() == OpCode::Mul
                        && !matches!(
                            operand_src(reg(2)?),
                            OperandSrc::Slot(_)
                        ));
                    if double_path {
                        let lhs = double_operand!(l);
                        let rhs = if instr.opcode() == OpCode::MulImm {
                            DoubleOperand::Imm(instr.get_raw_operand_signed(2) as i32)
                        } else {
                            double_operand!(reg(2)?)
                        };
                        emit_double_binary(
                            &mut ops,
                            d,
                            lhs,
                            rhs,
                            5,
                            miss_target,
                            None,
                            double_xmm_of(d),
                        );
                    } else if codegen == Codegen::C && !manual_operands {
                        stencil_count += 1;
                        if instr.opcode() == OpCode::Mul
                            && imm_known.contains_key(&reg(2)?)
                        {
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
                        if instr.opcode() == OpCode::Mul {
                            load_operands!(l, reg(2)?, numeric_slow);
                        } else {
                            load_src!(operand_src(l), false, numeric_slow);
                            let v = instr.get_raw_operand_signed(2) as i32;
                            dynasm!(ops ; mov r10d, v);
                        }
                        // A zero product with opposite signs is negative zero in JS.
                        let nonzero = ops.new_dynamic_label();
                        dynasm!(ops ; mov r8d, r9d ; xor r8d, r10d
                        ; imul r9d, r10d ; jo =>numeric_slow
                        ; test r9d, r9d ; jnz =>nonzero
                        ; test r8d, r8d ; js =>numeric_slow
                        ; =>nonzero);
                        store_smi_dest!(d);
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
                    if let Some(reg) = smi_cache_reg(source) {
                        emit_cache_test(&mut ops, reg);
                        dynasm!(ops ; sete r9b ; movzx r9d, r9b
                            ; mov rax, QWORD false_bits ; or rax, r9
                            ; mov QWORD [rcx+d], rax ; jmp =>done);
                    }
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
                        after: resume_after!(),
                    });
                }
                Route::Relational => {
                    let d = reg(0)?;
                    let l = reg(1)?;
                    let r = reg(2)?;
                    // Double compare: bool materializes and a fused
                    // branch simply falls through to the branch
                    // instruction (budget charge already moved).
                    let double_path = double_delay
                        && (double_known.contains(&l)
                            || number_known.contains(&l)
                            || double_known.contains(&r)
                            || number_known.contains(&r));
                    if double_path {
                        let lhs = double_operand!(l);
                        let rhs = double_operand!(r);
                        let op = match instr.opcode() {
                            OpCode::LessThan => 6,
                            OpCode::LessThanOrEqual => 7,
                            OpCode::GreaterThan => 8,
                            _ => 9,
                        };
                        let fused = fused_branch.get(&index).map(
                            |&(target_pc, jump_on_true)| {
                                let target = match (&loop_cache, cache_body_label) {
                                    (Some(cache), Some(body_label))
                                        if cache.head_pc == target_pc
                                            && cache.contains(index) =>
                                    {
                                        body_label
                                    }
                                    _ => labels[&target_pc],
                                };
                                (target, labels[&instructions[index + 2].1], jump_on_true)
                            },
                        );
                        emit_double_binary(&mut ops, d, lhs, rhs, op, miss_target, fused, None);
                    } else if let Some(&imm) = imm_known.get(&r) {
                        match operand_src(l) {
                            OperandSrc::Cached(reg)
                            | OperandSrc::Length(reg) => {
                                emit_cache_cmp_imm(&mut ops, reg, imm);
                            }
                            src => {
                                load_src!(src, false, numeric_slow);
                                dynasm!(ops ; cmp r9d, imm);
                            }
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
                            let target = match (&loop_cache, cache_body_label) {
                                (Some(cache), Some(body_label))
                                    if cache.head_pc == target_pc
                                        && cache.contains(index) =>
                                {
                                    body_label
                                }
                                _ => labels[&target_pc],
                            };
                            let next = labels[&instructions[index + 2].1];
                            let (taken, other) =
                                if jump_on_true { (target, next) } else { (next, target) };
                            match instr.opcode() {
                                OpCode::LessThan => dynasm!(ops ; jl =>taken),
                                OpCode::LessThanOrEqual => dynasm!(ops ; jle =>taken),
                                OpCode::GreaterThan => dynasm!(ops ; jg =>taken),
                                OpCode::GreaterThanOrEqual => dynasm!(ops ; jge =>taken),
                                _ => unreachable!(),
                            }
                            dynasm!(ops ; jmp =>other);
                        }
                    } else if codegen == Codegen::A
                        || !matches!(operand_src(l), OperandSrc::Slot(_))
                        || !matches!(operand_src(r), OperandSrc::Slot(_))
                    {
                        load_operands!(l, r, numeric_slow);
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
                        let target = match (&loop_cache, cache_body_label) {
                            (Some(cache), Some(body_label))
                                if cache.head_pc == target_pc
                                    && cache.contains(index) =>
                            {
                                body_label
                            }
                            _ => labels[&target_pc],
                        };
                        let next = labels[&instructions[index + 2].1];
                        let (taken, other) =
                            if jump_on_true { (target, next) } else { (next, target) };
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
                        loop_cache.as_ref().map(|cache| (cache.head, cache.backedge)),
                        double_loop.as_ref().map(|(head, backedge, _, _)| (*head, *backedge)),
                    ];
                    let loop_ranges: Vec<_> = loop_ranges.into_iter().flatten().collect();
                    let cache_head_pc = if in_cache {
                        loop_cache.as_ref().map(|cache| cache.head_pc)
                    } else {
                        None
                    };
                    if !collect_stats && cache_head_pc != Some(target) {
                        for _ in 0..8 {
                            let Ok(idx) = instructions
                                .binary_search_by_key(&target, |(_, p, _)| *p)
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
                                if next == target || cache_head_pc == Some(next) {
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
                                && cache_head_pc != Some(branch_target)
                                && cache_head_pc
                                    != instructions
                                        .get(idx + 1)
                                        .map(|(_, next_pc, _)| *next_pc)
                            {
                                threaded_branch =
                                    Some((idx, target_pc, branch_target));
                            }
                            break;
                        }
                    }
                    if let Some((branch_idx, branch_pc, branch_target)) = threaded_branch {
                        let branch_instr = instructions[branch_idx].0;
                        let c = i32::try_from(
                            branch_instr.get_raw_operand_signed(0).checked_mul(8)?,
                        )
                        .ok()?;
                        let budget_label = ops.new_dynamic_label();
                        cold.push(ColdBlock::Budget {
                            label: budget_label,
                            pc: branch_pc,
                            refund: 0,
                        });
                        let taken = labels[&branch_target];
                        let fallthrough = labels[&instructions[branch_idx + 1].1];
                        let (on_true, on_false) =
                            if branch_instr.opcode() == OpCode::JumpTrue {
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
                        match (&loop_cache, cache_body_label) {
                            (Some(cache), Some(body_label))
                                if cache.contains(index)
                                    && target == cache.head_pc =>
                            {
                                Some((
                                    cache.head,
                                    cache.backedge,
                                    cache.head_pc,
                                    body_label,
                                ))
                            }
                            _ => match (&double_loop, double_body_label) {
                                (Some((head, backedge, head_pc, _)), Some(body_label))
                                    if index == *backedge && target == *head_pc =>
                                {
                                    Some((*head, *backedge, *head_pc, body_label))
                                }
                                _ => None,
                            },
                        }
                    {
                        let _ = backedge;
                        let (head_charge, _) = budget_plan[head];
                        let budget_label = ops.new_dynamic_label();
                        cold.push(ColdBlock::Budget {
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
                            dynasm!(ops ; mov r8, r13 ; inc QWORD [r8 + backedges_offset]);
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
                    // Continue edge to the cache head: jump to a
                    // stub that charges the head instruction and
                    // enters the body label, skipping the guard.
                    let head_stub = if in_cache
                        && loop_cache
                            .as_ref()
                            .is_some_and(|cache| cache.head_pc == target)
                    {
                        Some(ops.new_dynamic_label())
                    } else {
                        None
                    };
                    let target = match head_stub {
                        Some(stub) => stub,
                        None => *labels.get(&target)?,
                    };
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
                    if in_cache
                        && matches!(
                            instr.opcode(),
                            OpCode::JumpTrue
                                | OpCode::JumpFalse
                                | OpCode::JumpTrueConstant
                                | OpCode::JumpFalseConstant
                        )
                        && loop_cache
                            .as_ref()
                            .is_some_and(|cache| cache.is_cached(c))
                    {
                        // A cached SMI/double/pointer is neither
                        // the true nor the false bool: fall through.
                        dynasm!(ops ; jmp =>fallthrough);
                    } else if !nullish_branch && bool_known.contains(&c) {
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
                        let helper = jit_truthiness as *const () as i64;
                        dynasm!(ops ; mov rax, QWORD [rcx+c] ; mov r8, QWORD false_bits
                            ; cmp rax, r8 ; je =>false_value ; mov r8, QWORD true_bits
                            ; cmp rax, r8 ; jne =>slow ; =>truthy);
                        cold.push(ColdBlock::Truthiness {
                            label: slow,
                            slot: c,
                            helper,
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
                            dynasm!(ops ; mov r8, r13 ; inc QWORD [r8 + backedges_offset]);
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
                            dynasm!(ops ; mov r8, r13 ; inc QWORD [r8 + backedges_offset]);
                            let skip = ops.new_dynamic_label();
                            dynasm!(ops ; cmp QWORD [r8 + activation_pc_offset], target_pc ; jne =>skip
                                ; inc QWORD [r8 + entry_backedges_offset] ; =>skip);
                        }
                        dynasm!(ops ; jmp =>target);
                    }
                    if let Some(stub) = head_stub {
                        // Charge the head instruction, then enter
                        // the body past the guard. The fallthrough
                        // path jumps over the stub.
                        let after_stub = ops.new_dynamic_label();
                        let cache = loop_cache.as_ref().unwrap();
                        let (head_charge, _) = budget_plan[cache.head];
                        let budget_label = ops.new_dynamic_label();
                        cold.push(ColdBlock::Budget {
                            label: budget_label,
                            pc: cache.head_pc,
                            refund: if head_charge > 1 {
                                head_charge
                            } else {
                                0
                            },
                        });
                        dynasm!(ops ; =>fallthrough ; jmp =>after_stub
                            ; =>stub);
                        match head_charge {
                            0 => {}
                            1 => dynasm!(ops ; dec edx ; js =>budget_label),
                            n => dynasm!(ops ; sub edx, n ; js =>budget_label),
                        }
                        let body_label = cache_body_label.unwrap();
                        dynasm!(ops ; jmp =>body_label ; =>after_stub);
                    } else {
                        dynasm!(ops ; =>fallthrough);
                    }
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
                    OpCode::DivImm | OpCode::RemImm | OpCode::AddImm | OpCode::SubImm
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
                    string_add: (op == 3 && !immediate && numeric_miss.is_some()).then(|| collected!()),
                    string_chain: op == 3
                        && instructions.get(index + 1).is_some_and(
                            |(next, _, _)| {
                                next.opcode() == OpCode::Add
                                    && next.get_raw_operand_signed(1)
                                        == instr.get_raw_operand_signed(0)
                            },
                        ),
                    rhs: if immediate {
                        Ok(Value::number(instr.get_raw_operand_signed(2) as i32).as_raw_bits()
                            as i64)
                    } else {
                        Err(reg(2)?)
                    },
                    op,
                    after: resume_after!(),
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
                if route == Route::SlotAccess
                    && instr.opcode() == OpCode::GetNamedProperty
                {
                    cse_reads.clear();
                    let hoist_length = in_cache
                        && loop_cache.as_ref().is_some_and(|cache| {
                            cache.dense.as_ref().is_some_and(|dense| {
                                dense.length_sites.contains(&index)
                            })
                        });
                    if !hoist_length
                        // A getter runs on every read.
                        && getter_plans(pc).next().is_none()
                        && let (Some(dest), Some(object)) = (reg(0), reg(1))
                        && dest != object
                    {
                        cse_reads.insert(
                            (object, instr.get_raw_operand_unsigned(3)),
                            dest,
                        );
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
                    cse_reads.retain(|(object, _), value| {
                        *object != written && *value != written
                    });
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
                        if matches!(
                            instr.opcode(),
                            OpCode::StoreToScope | OpCode::PopScope
                        ) =>
                    {
                        None
                    }
                    _ if instr.num_operands() > 0 => reg(0),
                    _ => None,
                };
                // The elem fact only serves the immediate consumer.
                if elem_fact
                    .is_some_and(|(_, producer)| producer + 1 < index)
                {
                    elem_fact = None;
                }
                // LoadConstant/LoadFromScope execute inline (slot
                // copies), so they preserve block-local facts; this
                // keeps a double-path temp's number fact alive
                // across the constant load feeding its consumer.
                if (route.uses_helper()
                    && !matches!(
                        instr.opcode(),
                        OpCode::LoadConstant | OpCode::LoadFromScope
                    ))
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
                    // Inside a cache loop, the cached slots' facts
                    // survive: cold resumes reload and revalidate
                    // the registers, and the hot path writes
                    // through with the cached type.
                    // A double-path arithmetic dest is a known
                    // number for the next instruction (its encoding
                    // is not proven: a cold resume may store a
                    // canonical SMI), and may be non-canonical.
                    let numeric_double_dest = if double_delay
                        && dest.is_some_and(|d| {
                            !in_cache
                                || loop_cache
                                    .as_ref()
                                    .is_none_or(|cache| {
                                        cache.smi_reg(d).is_none()
                                    })
                        })
                        && (matches!(route, Route::AddSub | Route::Mul)
                            || (route == Route::NumberBinary
                                && matches!(
                                    instr.opcode(),
                                    OpCode::Div | OpCode::DivImm
                                )))
                        && [1, 2].iter().any(|&op| {
                            !(op == 2
                                && matches!(
                                    instr.opcode(),
                                    OpCode::AddImm
                                        | OpCode::SubImm
                                        | OpCode::MulImm
                                        | OpCode::DivImm
                                ))
                                && reg(op).is_some_and(|operand| {
                                    double_known.contains(&operand)
                                        || number_known.contains(&operand)
                                        || const_double_known
                                            .contains_key(&operand)
                                })
                        })
                    {
                        dest
                    } else {
                        None
                    };
                    if in_cache {
                        let cache = loop_cache.as_ref().unwrap();
                        smi_known =
                            cache.smi.iter().map(|(slot, _)| *slot).collect();
                        double_known = cache
                            .double_candidates
                            .iter()
                            .copied()
                            .collect();
                    } else {
                        smi_known.clear();
                        double_known.clear();
                    }
                    bool_known.clear();
                    imm_known.clear();
                    const_double_known.clear();
                    number_known.clear();
                    if let Some(dest) = numeric_double_dest {
                        number_known.insert(dest);
                        noncanonical.insert(dest);
                    } else {
                        noncanonical.clear();
                    }
                    literal_known.clear();
                    // Hoist facts produced by this instruction
                    // survive to their consumer; all others die.
                    // The length fact survives only its own
                    // producer; an element site writing the same
                    // temp slot must not keep it alive.
                    let length_producer = in_cache
                        && loop_cache.as_ref().is_some_and(|cache| {
                            cache.dense.as_ref().is_some_and(|dense| {
                                dense.length_sites.contains(&index)
                            })
                        });
                    if length_fact.is_some() && !length_producer {
                        length_fact = None;
                    }
                    if elem_fact
                        .is_some_and(|(_, producer)| producer != index)
                    {
                        elem_fact = None;
                    }
                } else if dead_writes.contains(&index) {
                    if let Some(dest) = dest {
                        smi_known.remove(&dest);
                        bool_known.remove(&dest);
                        imm_known.remove(&dest);
                        double_known.remove(&dest);
                        const_double_known.remove(&dest);
                        number_known.remove(&dest);
                        noncanonical.remove(&dest);
                        literal_known.remove(&dest);
                        if length_fact
                            .is_some_and(|(fact_dest, _)| fact_dest == dest)
                        {
                            length_fact = None;
                        }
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
                        && reg(1).is_some_and(|slot| {
                            double_known.contains(&slot) && !maybe_canonical(slot)
                        });
                    let source_noncanonical = matches!(route, Route::Mov)
                        && instr.num_operands() > 1
                        && reg(1).is_some_and(|slot| noncanonical.contains(&slot));
                    smi_known.remove(&dest);
                    bool_known.remove(&dest);
                    imm_known.remove(&dest);
                    let source_const_double = if matches!(route, Route::Mov)
                        && instr.num_operands() > 1
                    {
                        reg(1).and_then(|slot| const_double_known.get(&slot).copied())
                    } else {
                        None
                    };
                    let source_number = double_delay
                        && matches!(route, Route::Mov)
                        && instr.num_operands() > 1
                        && reg(1).is_some_and(|slot| {
                            number_known.contains(&slot)
                                || double_known.contains(&slot)
                                || const_double_known.contains_key(&slot)
                        });
                    double_known.remove(&dest);
                    const_double_known.remove(&dest);
                    number_known.remove(&dest);
                    // A register-cached SMI stays a SMI whatever it is copied from.
                    if source_number && smi_cache_reg(dest).is_none() {
                        number_known.insert(dest);
                    }
                    noncanonical.remove(&dest);
                    let source_literal = if matches!(route, Route::Mov)
                        && instr.num_operands() > 1
                    {
                        reg(1).and_then(|slot| literal_known.get(&slot).copied())
                    } else {
                        None
                    };
                    literal_known.remove(&dest);
                    if length_fact
                        .is_some_and(|(fact_dest, _)| fact_dest == dest)
                    {
                        length_fact = None;
                    }
                    match route {
                        Route::Immediate => {
                            smi_known.insert(dest);
                            imm_known.insert(
                                dest,
                                instr.get_raw_operand_signed(1) as i32,
                            );
                        }
                        Route::BitNot => {
                            smi_known.insert(dest);
                        }
                        Route::Bitwise
                            if !matches!(
                                instr.opcode(),
                                OpCode::ShiftRightLogical
                                    | OpCode::ShiftRightLogicalImm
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
                            if (source_double && smi_cache_reg(dest).is_none())
                                || must_double(dest)
                            {
                                double_known.insert(dest);
                            }
                            if source_noncanonical || must_double(dest) {
                                noncanonical.insert(dest);
                            }
                            if let Some(bits) = source_const_double {
                                const_double_known.insert(dest, bits);
                            }
                            if let Some(bits) = source_literal {
                                literal_known.insert(dest, bits);
                            }
                        }
                        Route::SlotAccess if is_smi_constant(instr) => {
                            smi_known.insert(dest);
                            if let Some(table) = function.constant_table_ptr() {
                                let value = table.get_constant(
                                    instr.get_raw_operand_unsigned(1),
                                );
                                imm_known.insert(dest, value.as_raw_bits() as i32);
                            }
                        }
                        Route::SlotAccess if is_double_constant(instr) => {
                            if double_delay {
                                double_known.insert(dest);
                                if let Some(table) = function.constant_table_ptr() {
                                    let value = table.get_constant(
                                        instr.get_raw_operand_unsigned(1),
                                    );
                                    const_double_known
                                        .insert(dest, value.as_number().to_bits() as i64);
                                }
                            }
                        }
                        Route::Literal => {
                            if matches!(
                                instr.opcode(),
                                OpCode::LoadTrue | OpCode::LoadFalse
                            ) {
                                bool_known.insert(dest);
                            }
                            if collect_stats || tier.is_some() {
                                // Keep stats/tier emission comparable.
                            } else {
                            let bits = match instr.opcode() {
                                OpCode::LoadTrue => Value::bool(true),
                                OpCode::LoadFalse => Value::bool(false),
                                OpCode::LoadNull => Value::null(),
                                OpCode::LoadEmpty => Value::empty(),
                                _ => Value::undefined(),
                            }
                            .as_raw_bits() as i64;
                            literal_known.insert(dest, bits);
                            }
                        }
                        Route::Relational | Route::Compare | Route::StrictCompare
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
                                    OpCode::ShiftLeft => {
                                        Some(lhs << (rhs & 31))
                                    }
                                    OpCode::ShiftRightArithmetic => {
                                        Some(lhs >> (rhs & 31))
                                    }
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
                cold.push(ColdBlock::Packed { label, kind: 2, pc: successor_pc, refund });
            }
            cold.push(ColdBlock::Packed { label: fallback, kind: 1, pc, refund });
            if route == Route::Vm {
                cold.push(ColdBlock::Packed { label: unsupported, kind: 3, pc, refund });
            }
            cold.push(ColdBlock::Budget {
                label: budget,
                pc,
                refund: if charge > 1 { charge } else { 0 },
            });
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
        // Shared exit stubs per kind: each cold block loads only
        // its pc into EAX and jumps here to add the kind bits,
        // instead of materializing a 64-bit packed immediate.
        let mut shared_exits: std::collections::HashMap<u64, dynasmrt::DynamicLabel> =
            Default::default();
        for block in cold {
            match block {
                ColdBlock::Packed { label, kind, pc, refund } => {
                    let shared = *shared_exits
                        .entry(kind)
                        .or_insert_with(|| ops.new_dynamic_label());
                    dynasm!(ops ; =>label);
                    // Segment exit: delayed canonicalization ends.
                    emit_canonicalize_slots(&mut ops, &noncanonical_global);
                    if refund > 0 {
                        dynasm!(ops ; add edx, refund);
                    }
                    dynasm!(ops ; mov eax, pc as i32 ; jmp =>shared);
                }
                ColdBlock::Budget { label, pc, refund } => {
                    if direct_gc {
                        let helper = gc_helper as *const () as i64;
                        dynasm!(ops ; =>label);
                        emit_canonicalize_slots(&mut ops, &noncanonical_global);
                        dynasm!(ops ; mov rcx, r12 ; mov edx, pc as i32
                            );
                            call_helper!(helper);
                            // Exit through the shared stub: a budget
                            // exit inside a chained callee must
                            // abandon the chain levels' native stack
                            // bytes, which only the shared exit does.
                            dynasm!(ops
                            ; mov rax, QWORD ((2u64 << 32) | pc as u64) as i64
                            ; xor edx, edx
                            ; jmp >exit);
                    } else {
                        // The head check charged EDX below zero. Refund
                        // a strip-mined run so the packed remaining
                        // budget is what it was before the run; a
                        // single-instruction charge leaves exactly zero.
                        let shared = *shared_exits
                            .entry(2)
                            .or_insert_with(|| ops.new_dynamic_label());
                        dynasm!(ops ; =>label);
                        emit_canonicalize_slots(&mut ops, &noncanonical_global);
                        if refund > 0 {
                            dynasm!(ops ; add edx, refund);
                        } else {
                            dynasm!(ops ; xor edx, edx);
                        }
                        dynasm!(ops ; mov eax, pc as i32 ; jmp =>shared);
                    }
                }
                ColdBlock::Numeric { label, fallback, dest, lhs, rhs, op, after, string_add, string_chain } => {
                    dynasm!(ops ; =>label);
                    if let Some(collected) = string_add
                        && let Err(rhs_slot) = rhs
                    {
                        // String concatenation (template chains,
                        // `s += ...`): the SMI stencil already
                        // missed, so this check costs numeric code
                        // nothing. One operand must be a string and
                        // the other a string or non-pointer
                        // primitive; the helper revalidates and
                        // returns 0 before any side effect for
                        // object/Symbol operands, falling through
                        // to the numeric slow path and generic miss.
                        let string_kind =
                            crate::runtime::HeapItemKind::StringValue as i8;
                        let concat = ops.new_dynamic_label();
                        let numeric_path = ops.new_dynamic_label();
                        let rhs_check = ops.new_dynamic_label();
                        dynasm!(ops
                            ; mov rax, QWORD [rcx+lhs]
                            ; mov r8, rax ; shr r8, BYTE 48
                            ; test r8d, r8d ; jnz =>rhs_check
                            ; mov r8, QWORD [rax]
                            ; cmp BYTE [r8+16], string_kind ; je =>concat
                            ; =>rhs_check
                            ; mov rax, QWORD [rcx+rhs_slot]
                            ; mov r8, rax ; shr r8, BYTE 48
                            ; test r8d, r8d ; jnz =>numeric_path
                            ; mov r8, QWORD [rax]
                            ; cmp BYTE [r8+16], string_kind ; jne =>numeric_path
                            ; mov rax, QWORD [rcx+lhs]
                            ; shr rax, BYTE 48
                            ; test eax, eax ; jz =>numeric_path
                            ; =>concat);
                        if !string_chain && inline_alloc_enabled() {
                            // Inline flat-string bump allocation for
                            // short one-byte concat: both operands
                            // flat one-byte strings, or one plus a
                            // SMI (decimal digits generated into a
                            // stack buffer). Total length <= 32, the
                            // helper's flat-copy bound; anything else
                            // misses to the helper before any side
                            // effect. Chain adds keep the rope helper:
                            // a flat template accumulator was measured
                            // (round D2, limit 48/128) to regress
                            // templateLiteral in-suite -- intermediate
                            // flat garbage exceeds rope-node garbage
                            // and taxes later kernels' GC.
                            // The fresh string is fully initialized
                            // (shape, length, kind, hash) before
                            // publication; no write barrier is needed
                            // in the non-generational semispace (hook
                            // point: the destination store below).
                            let miss = ops.new_dynamic_label();
                            let lhs_smi = ops.new_dynamic_label();
                            let rhs_classify = ops.new_dynamic_label();
                            let rhs_smi = ops.new_dynamic_label();
                            let concat_copy = ops.new_dynamic_label();
                            let len_off = crate::runtime::string_value::STRING_LEN_OFFSET as i32;
                            let kind_off =
                                crate::runtime::string_value::STRING_KIND_OFFSET as i32;
                            let data_off =
                                crate::runtime::string_value::FLAT_STRING_DATA_OFFSET as i32;
                            let hash_off =
                                crate::runtime::string_value::FLAT_STRING_HASH_OFFSET as i32;
                            let one_byte =
                                crate::runtime::string_value::STRING_KIND_ONE_BYTE as i8;
                            let smi_tag = (Value::raw_smi(0).as_raw_bits() >> 48) as i32;
                            // SMI payload in EAX -> decimal digits at
                            // [rsp..rsp+16], ptr in $ptr, length in RAX.
                            macro_rules! emit_digits {
                                ($ptr:ident) => {{
                                    let pos = ops.new_dynamic_label();
                                    let digit_loop = ops.new_dynamic_label();
                                    let done = ops.new_dynamic_label();
                                    dynasm!(ops
                                        ; lea $ptr, [rsp+16]
                                        ; xor r8d, r8d
                                        ; test eax, eax ; jns =>pos
                                        ; neg eax ; mov r8d, 1
                                        ; =>pos
                                        ; =>digit_loop
                                        ; xor edx, edx ; mov r11d, 10 ; div r11d
                                        ; add dl, BYTE 48
                                        ; dec $ptr ; mov BYTE [$ptr], dl
                                        ; test eax, eax ; jnz =>digit_loop
                                        ; test r8d, r8d ; jz =>done
                                        ; dec $ptr ; mov BYTE [$ptr], BYTE 45
                                        ; =>done
                                        ; lea rax, [rsp+16] ; sub rax, $ptr);
                                }};
                            }
                            dynasm!(ops
                                ; push rsi ; push rdi ; sub rsp, BYTE 24
                                ; mov r14d, edx
                                ; mov rax, QWORD [rcx+lhs]
                                ; mov r8, rax ; shr r8, BYTE 48
                                ; test r8d, r8d ; jnz =>lhs_smi
                                ; mov r8, QWORD [rax]
                                ; cmp BYTE [r8+16], string_kind ; jne =>miss
                                ; cmp BYTE [rax+kind_off], one_byte ; jne =>miss
                                ; mov r9d, DWORD [rax+len_off]
                                ; lea rsi, [rax+data_off]
                                ; jmp =>rhs_classify
                                ; =>lhs_smi
                                ; mov r8, rax ; shr r8, BYTE 48
                                ; cmp r8d, smi_tag ; jne =>miss);
                            emit_digits!(rsi);
                            dynasm!(ops
                                ; mov r9, rax
                                ; mov rax, QWORD [rcx+rhs_slot]
                                ; mov r8, rax ; shr r8, BYTE 48
                                ; test r8d, r8d ; jnz =>miss
                                ; mov r8, QWORD [rax]
                                ; cmp BYTE [r8+16], string_kind ; jne =>miss
                                ; cmp BYTE [rax+kind_off], one_byte ; jne =>miss
                                ; mov r10, rax
                                ; mov eax, DWORD [r10+len_off]
                                ; mov DWORD [rsp+20], eax
                                ; add r10, data_off
                                ; jmp =>concat_copy
                                ; =>rhs_classify
                                ; mov rax, QWORD [rcx+rhs_slot]
                                ; mov r8, rax ; shr r8, BYTE 48
                                ; test r8d, r8d ; jnz =>rhs_smi
                                ; mov r8, QWORD [rax]
                                ; cmp BYTE [r8+16], string_kind ; jne =>miss
                                ; cmp BYTE [rax+kind_off], one_byte ; jne =>miss
                                ; mov r10, rax
                                ; mov eax, DWORD [r10+len_off]
                                ; mov DWORD [rsp+20], eax
                                ; add r10, data_off
                                ; jmp =>concat_copy
                                ; =>rhs_smi
                                ; mov r8, rax ; shr r8, BYTE 48
                                ; cmp r8d, smi_tag ; jne =>miss);
                            emit_digits!(r10);
                            let cur_off = jit_bridge::alloc_current_offset();
                            let limit_off = jit_bridge::alloc_limit_offset();
                            let epoch_off = jit_bridge::alloc_epoch_offset();
                            let cx_off = jit_bridge::cx_offset();
                            let gc_epoch_off = jit_bridge::gc_epoch_offset();
                            let shape_off = jit_bridge::alloc_string_shape_offset();
                            let flat_limit: i32 = 32;
                            dynasm!(ops
                                ; mov DWORD [rsp+20], eax
                                ; =>concat_copy
                                ; mov eax, DWORD [rsp+20]
                                ; lea rax, [r9+rax]
                                ; cmp rax, flat_limit ; ja =>miss
                                ; test rax, rax ; jz =>miss
                                ; mov DWORD [rsp+16], eax
                                ; mov rax, QWORD [r12+cx_off]
                                ; mov rax, QWORD [rax+gc_epoch_off]
                                ; cmp QWORD [r12+epoch_off], rax ; jne =>miss
                                ; cmp QWORD [r12+shape_off], BYTE 0 ; je =>miss
                                ; mov eax, DWORD [rsp+16]
                                ; lea rax, [rax+data_off+7]
                                ; and rax, -8
                                ; mov r11, QWORD [r12+cur_off]
                                ; lea rax, [r11+rax]
                                ; cmp rax, QWORD [r12+limit_off] ; ja =>miss
                                ; mov QWORD [r12+cur_off], rax
                                ; mov rax, QWORD [r12+shape_off]
                                ; mov QWORD [r11], rax
                                ; mov eax, DWORD [rsp+16]
                                ; mov QWORD [r11+8], rax
                                ; mov BYTE [r11+kind_off], one_byte
                                ; mov DWORD [r11+hash_off], 0
                                ; lea rdi, [r11+data_off]
                                ; mov rcx, r9);
                            ops.extend([0xf3, 0xa4]); // rep movsb
                            dynasm!(ops
                                ; mov rsi, r10
                                ; mov ecx, DWORD [rsp+20]);
                            ops.extend([0xf3, 0xa4]); // rep movsb
                            dynasm!(ops
                                ; mov rcx, rbx
                                ; mov QWORD [rcx+dest], r11
                                ; add rsp, BYTE 24 ; pop rdi ; pop rsi
                                ; mov edx, r14d);
                            match after {
                                Some(after) => dynasm!(ops ; jmp =>after),
                                None => dynasm!(ops ; jmp =>trap),
                            }
                            dynasm!(ops
                                ; =>miss
                                ; add rsp, BYTE 24 ; pop rdi ; pop rsi
                                ; mov edx, r14d);
                        }
                        dynasm!(ops
                            ; mov r14d, edx
                            ; mov rcx, r12 ; mov edx, dest
                            ; mov r8d, lhs ; mov r9d, rhs_slot
                            );
                        let helper = if string_chain {
                            jit_bridge::jit_string_add_chain as *const () as i64
                        } else {
                            jit_bridge::jit_string_add as *const () as i64
                        };
                        call_helper!(helper);
                        dynasm!(ops
                            ; mov rcx, rbx ; mov edx, r14d
                            ; cmp eax, BYTE 1 ; jb =>numeric_path ; ja =>collected);
                        match after {
                            Some(after) => dynasm!(ops ; jmp =>after),
                            None => dynasm!(ops ; jmp =>trap),
                        }
                        dynasm!(ops ; =>numeric_path);
                    }
                    emit_numeric_inline(&mut ops, dest, lhs, rhs, op, fallback, after, trap);
                }
                ColdBlock::NumberHelper { label, fallback, dest, lhs, rhs, op, after } => {
                    let helper = jit_number_binary as *const () as i64;
                    let empty = Value::empty().as_raw_bits() as i64;
                    dynasm!(ops ; =>label ; mov r14d, edx
                        ; mov rax, QWORD [rcx+lhs]);
                    match rhs {
                        Ok(bits) => dynasm!(ops ; mov rdx, QWORD bits),
                        Err(r) => dynasm!(ops ; mov rdx, QWORD [rcx+r]),
                    }
                    dynasm!(ops ; mov rcx, rax ; mov r8d, op );
                            call_helper!(helper);
                            dynasm!(ops
                        ; mov rcx, rbx ; mov edx, r14d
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
                    dynasm!(ops ; =>helper_path ; mov r14d, edx
                        ; mov rcx, r12 ; mov edx, dest ; mov r8, QWORD operands ; mov r9d, negate
                        );
                        call_helper!(helper);
                        dynasm!(ops
                        ; mov rcx, rbx ; mov edx, r14d
                        ; test eax, eax ; jz =>fallback);
                    match after {
                        Some(after) => dynasm!(ops ; jmp =>after),
                        None => dynasm!(ops ; jmp =>trap),
                    }
                }
                ColdBlock::HelperRead { label, fallback, dest, arg1, arg2, helper, after } => {
                    dynasm!(ops ; =>label ; mov r14d, edx
                        ; mov rcx, r12 ; mov edx, dest ; mov r8d, arg1 ; mov r9d, arg2
                        );
                        call_helper!(helper);
                        dynasm!(ops
                        ; mov rcx, rbx ; mov edx, r14d
                        ; test eax, eax ; jz =>fallback);
                    match after {
                        Some(after) => dynasm!(ops ; jmp =>after),
                        None => dynasm!(ops ; jmp =>trap),
                    }
                }
                ColdBlock::LogNot { label, dest, source, helper, after } => {
                    dynasm!(ops ; =>label ; mov r14d, edx
                        ; mov rcx, QWORD [rcx+source] );
                            call_helper!(helper);
                            dynasm!(ops
                        ; mov rcx, rbx ; mov edx, r14d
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
                ColdBlock::Truthiness { label, slot, helper, false_value, truthy } => {
                    let smi_path = ops.new_dynamic_label();
                    dynasm!(ops ; =>label ; mov rax, QWORD [rcx+slot] ; mov r8, rax
                        ; shr r8, BYTE 48
                        ; cmp r8d, 0x8001 ; je =>smi_path
                        ; and r8d, 0xfffd ; cmp r8d, 0x8004 ; je =>false_value
                        ; mov r14d, edx
                        ; mov rcx, rax );
                            call_helper!(helper);
                            dynasm!(ops
                        ; mov rcx, rbx ; mov edx, r14d
                        ; test eax, eax ; jz =>false_value ; jmp =>truthy
                        ; =>smi_path ; test eax, eax ; jz =>false_value ; jmp =>truthy);
                }
                ColdBlock::StoreMiss {
                    label,
                    combined,
                    can_resume,
                    successor,
                    after_pc,
                    pc,
                    effectful,
                    after,
                } => {
                    dynasm!(ops ; =>label);
                    if !combined {
                        if can_resume {
                            let eligible = JitNamedStoreResume::Eligible as i32;
                            let exhausted = JitNamedStoreResume::BudgetExhausted as i32;
                            dynasm!(ops ; mov r9d, eligible ; mov eax, exhausted
                                ; test edx, edx ; cmovz r9d, eax);
                        } else {
                            dynasm!(ops ; mov r9d, JitNamedStoreResume::Ineligible as i32);
                        }
                        dynasm!(ops
                            ; mov rcx, r12 ; mov r8, r13
                            ; mov DWORD [r8+helper_remaining_offset], edx ; mov edx, pc as i32
                            );
                            call_helper!(effectful);
                            dynasm!(ops
                            ; mov edx, r14d);
                    }
                    // The effectful helper returns PreflightMiss
                    // without executing the store when this segment
                    // runs inside a nested dispatch (effectful_depth
                    // != 0, e.g. a constructor reached through a
                    // call helper). Retry at the store pc so the
                    // interpreter re-executes it; without the retry
                    // pc the exit carried after_pc and the store was
                    // silently dropped.
                    emit_effect_exit(
                        &mut ops,
                        successor,
                        Some(pc as u32),
                        after_pc,
                        None,
                        None,
                    );
                    // emit_effect_exit always exits or resumes at the
                    // successor; this point is unreachable.
                    match after {
                        Some(after) => dynasm!(ops ; jmp =>after),
                        None => dynasm!(ops ; jmp =>trap),
                    }
                }
                ColdBlock::NumericMiss { label, pc, refund, successor, after_pc } => {
                    let helper = jit_bridge::jit_effectful_bytecode as *const () as i64;
                    dynasm!(ops ; =>label);
                    // Escape point: delayed-canonicalization slots
                    // must be canonical before JS can observe them.
                    emit_canonicalize_slots(&mut ops, &noncanonical_global);
                    let eligible = JitNamedStoreResume::Eligible as i32;
                    let exhausted = JitNamedStoreResume::BudgetExhausted as i32;
                    dynasm!(ops
                        ; mov r14d, edx
                        ; lea r10d, [edx+refund]
                        ; mov r9d, eligible ; mov eax, exhausted
                        ; test r10d, r10d ; cmovz r9d, eax
                        ; mov rcx, r12 ; mov r8, r13
                        ; mov DWORD [r8+helper_remaining_offset], r10d
                        ; mov edx, pc as i32
                        );
                        call_helper!(helper);
                        dynasm!(ops
                        ; mov edx, r14d
                        ; cmp eax, super::JIT_RESUME_NATIVE as i32 ; je >numeric_resume
                        ; add edx, refund
                        ; numeric_resume:);
                    emit_effect_exit(
                        &mut ops,
                        Some(successor),
                        Some(pc as u32),
                        after_pc,
                        None,
                        None,
                    );
                    dynasm!(ops ; jmp =>trap);
                }
            }
        }
        // Register-cache reload stubs: a cold helper resume
        // revalidates every cache register from its authoritative
        // slot before continuing at the successor. The helper may
        // have run JS, mutated aliased slots or the dense array,
        // or moved objects; a failed check exits the segment at
        // the successor pc with canonical slots.
        if let Some(cache) = &loop_cache {
            for (stub, successor, successor_pc) in &reload_stubs {
                let exit = ops.new_dynamic_label();
                let shared = *shared_exits
                    .entry(1)
                    .or_insert_with(|| ops.new_dynamic_label());
                dynasm!(ops ; =>*stub);
                for &slot in &cache.double_candidates {
                    let convert = ops.new_dynamic_label();
                    let next = ops.new_dynamic_label();
                    dynasm!(ops
                        ; mov rax, QWORD [rcx+slot]
                        ; mov r8, rax ; shr r8, BYTE 48
                        ; cmp r8d, 0x8001 ; je =>convert
                        ; test r8d, r8d ; jz =>exit
                        ; cmp r8d, 0x8002 ; jb =>next
                        ; cmp r8d, 0x8006 ; jbe =>exit
                        ; jmp =>next
                        ; =>convert ; movsxd rax, eax ; cvtsi2sd xmm0, rax
                        ; movq rax, xmm0 ; not rax
                        ; mov QWORD [rcx+slot], rax
                        ; =>next);
                }
                for &(slot, reg) in &cache.smi {
                    emit_cache_load_smi(&mut ops, reg, slot, exit);
                }
                for &(slot, reg) in &cache.pointer {
                    emit_cache_load_pointer(&mut ops, reg, slot, exit);
                }
                if let Some(dense) = &cache.dense {
                    emit_dense_hoist_guard(
                        &mut ops,
                        dense.object,
                        dense.elem,
                        dense.len,
                        exit,
                    );
                }
                for &(slot, xmm) in &cache.double {
                    emit_load_double_cache(&mut ops, slot, xmm);
                }
                dynasm!(ops ; jmp =>*successor ; =>exit);
                emit_canonicalize_slots(&mut ops, &noncanonical_global);
                let successor_pc = *successor_pc as i32;
                dynasm!(ops ; mov eax, successor_pc ; jmp =>shared);
            }
        }
        for (kind, shared) in shared_exits {
            let kind_bits = (kind << 32) as i64;
            dynasm!(ops ; =>shared ; mov r8, QWORD kind_bits ; or rax, r8 ; jmp >exit);
        }
        // The one shared exit sequence: pack the remaining budget above
        // the kind/offset in RAX and return to the bridge.
        if nonleaf {
            emit_alloc_release!();
        }
        if nonleaf {
            // Abandon the native stack bytes of any chain levels
            // still open when a chained callee exits the segment
            // (guard/budget/throw/completed): 16 bytes per level
            // (saved code id/slot + hardware return address).
            let depth_off =
                std::mem::offset_of!(JitHelperResult, chain_depth) as i32;
            dynasm!(ops ; exit:
                ; mov r8d, DWORD [r13+depth_off]
                ; shl r8, BYTE 4
                ; add rsp, r8
                ; shl rdx, BYTE 40 ; or rax, rdx);
        } else {
            dynasm!(ops ; exit: ; shl rdx, BYTE 40 ; or rax, rdx);
        }
        if nonleaf {
            dynasm!(ops ; add rsp, BYTE 40 ; pop r15 ; pop r14 ; pop r13 ; pop r12 ; pop rdi ; pop rsi ; pop rbp ; pop rbx);
        }
        dynasm!(ops ; ret);
        if direct_link {
            let helper = jit_bridge::jit_direct_link as *const () as i64;
            // Preserve the packed exit across the helper; on success the helper
            // publishes a validated body address in this activation's result.
            // The packed exit rides in the frame's scratch slot (+32,
            // above the shadow space); the tail jump keeps this frame
            // and the pinned VM/result, updating frame and budget only.
            dynasm!(ops ; =>direct_link_stub
                ; shl rdx, BYTE 40 ; or rax, rdx
                ; mov QWORD [rsp+32], rax
                ; test rdx, rdx ; jz >direct_link_exit
                ; mov r8, rax ; mov rcx, r12 ; mov rdx, r13
                );
                call_helper!(helper);
                dynasm!(ops
                ; test rax, rax ; jz >direct_link_exit
                ; mov rcx, rax ; mov rbx, rax
                ; mov rdx, QWORD [rsp+32] ; shr rdx, BYTE 40
                ; jmp QWORD [r13+target]
                ; direct_link_exit: ; mov rax, QWORD [rsp+32]);
            emit_alloc_release!();
            dynasm!(ops
                ; add rsp, BYTE 40 ; pop r15 ; pop r14 ; pop r13 ; pop r12 ; pop rdi ; pop rsi ; pop rbp ; pop rbx ; ret);
        }
        let mut code = ops.finalize().ok()?;
        if !pool.is_empty() {
            while !code.len().is_multiple_of(8) {
                code.push(0xcc);
            }
            let pool_base = code.len();
            for (disp_offset, index) in &pool_patches {
                let disp = (pool_base + index * 8) as i64 - (*disp_offset as i64 + 4);
                code[*disp_offset..*disp_offset + 4]
                    .copy_from_slice(&(disp as i32).to_le_bytes());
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
        // Store for the persistent cache before publishing consumes
        // the code bytes. Unknown helper addresses skip the store.
        let cache_store = if cache_key.is_some() {
            let mut mapped: Vec<(u32, u32)> = Vec::with_capacity(relocations.len());
            let mut known = true;
            for &(offset, addr) in &relocations {
                match helper_identities().iter().position(|&entry| entry == addr) {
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
                epoch_sites: epoch_sites.clone(),
            })
        } else {
            None
        };
        let generated = timing.map(|start| start.elapsed());
        let published = timing.map(|_| std::time::Instant::now());
        let result = publish_with_frame(code, if nonleaf { Prologue::Pinned } else { Prologue::Leaf }, id, entry)
            .map(|mut code| {
                code.continuations = continuations;
                code.direct_continuations = direct_continuations;
                code.entries = entries;
                code.entry_is_function = is_function;
                code.accepts_links = direct_link;
                code.relocations = relocations;
                code.seeds = seeds;
                code.patch_sites = patch_sites;
                code.epoch_sites = epoch_sites;
                code.has_plans = !inline_plans.is_empty() || !fusion_plans.is_empty();
                code.dense_loop = loop_cache.as_ref().and_then(|cache| {
                    cache.dense.as_ref().map(|dense| (cache.head_pc, dense.object))
                });
                code
            });
        // Collecting the features walks and formats the bytecode.
        if result.is_some() && crate::runtime::bytecode::p1::enabled() {
            crate::runtime::bytecode::p1::record_compile(
                id,
                crate::runtime::bytecode::p1::features_of(
                    function,
                    is_function,
                    (inline_plans.len() + fusion_plans.len()) as u32,
                ),
            );
        }
        if result.is_some()
            && let Some(cache_key) = cache_key
            && let Some(cached) = &cache_store
        {
            persistent_cache::store(cache_key, cached);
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

    /// Finish the buffer and register unwind data before it becomes callable.
    #[cfg(test)]
    fn publish(code: Vec<u8>, nonleaf: bool, id: u64, entry: usize) -> Option<Code> {
        publish_with_frame(code, if nonleaf { Prologue::Alloc(56) } else { Prologue::Leaf }, id, entry)
    }

    /// The prologue a body was emitted with, for unwind registration.
    /// `Pinned` is the helper-tier contract: push RBX/R12/R13/R14, then
    /// allocate 40 bytes (shadow space plus scratch). `Alloc` is a plain
    /// stack allocation (standalone stubs and tests). `Leaf` adjusts
    /// nothing and needs no unwind table.
    #[derive(Clone, Copy)]
    enum Prologue {
        Leaf,
        Alloc(u8),
        Pinned,
    }

    fn publish_with_frame(
        #[cfg_attr(not(target_os = "windows"), allow(unused_mut))] mut code: Vec<u8>,
        prologue: Prologue,
        id: u64,
        entry: usize,
    ) -> Option<Code> {
        // Generated code speaks the Win64 ABI on every platform: on Linux the
        // helpers and entrypoint are `extern "win64"`, so the emitted bytes are
        // identical. Only code publication differs. Windows needs registered
        // unwind data and an instruction-cache flush; Linux x86-64 needs
        // neither (coherent icache, and helper panics abort at the ABI boundary
        // instead of unwinding through generated frames).
        #[cfg(target_os = "windows")]
        let code_end = u32::try_from(code.len()).ok()?;
        #[cfg(target_os = "windows")]
        let unwind_offset = match prologue {
            Prologue::Leaf => None,
            Prologue::Alloc(frame_size) => {
                if !(8..=128).contains(&frame_size) || frame_size % 8 != 0 {
                    return None;
                }
                while !code.len().is_multiple_of(4) {
                    code.push(0);
                }
                let offset = u32::try_from(code.len()).ok()?;
                // UNWIND_INFO v1, four-byte prologue, one UWOP_ALLOC_SMALL.
                let alloc_small = ((frame_size / 8 - 1) << 4) | 2;
                code.extend_from_slice(&[1, 4, 1, 0, 4, alloc_small, 0, 0]);
                Some(offset)
            }
            Prologue::Pinned => {
                while !code.len().is_multiple_of(4) {
                    code.push(0);
                }
                let offset = u32::try_from(code.len()).ok()?;
                // UNWIND_INFO v1, sixteen-byte prologue (push RBX, RBP,
                // RSI, RDI, R12, R13, R14, R15; sub rsp, 40), nine codes
                // in descending prologue-offset order plus one padding
                // slot: UWOP_ALLOC_SMALL(40), then UWOP_PUSH_NONVOL for
                // R15/R14/R13/R12/RDI/RSI/RBP/RBX (register numbers
                // 15/14/13/12/7/6/5/3), at the prologue offsets where
                // each push completes (12/10/8/6/4/3/2/1).
                code.extend_from_slice(&[
                    1, 16, 9, 0, //
                    16, 0x42, 12, 0xf0, 10, 0xe0, 8, 0xd0, 6, 0xc0, //
                    4, 0x70, 3, 0x60, 2, 0x50, 1, 0x30, 0, 0,
                ]);
                Some(offset)
            }
        };
        #[cfg(not(target_os = "windows"))]
        if let Prologue::Alloc(frame_size) = prologue
            && (!(8..=128).contains(&frame_size) || frame_size % 8 != 0)
        {
            return None;
        }
        u32::try_from(code.len()).ok()?;
        let buffer = publish_code(&code)?;
        #[cfg(target_os = "windows")]
        let mut table = {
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
            table
        };
        Some(Code {
            buffer,
            continuations: Vec::new(),
            direct_continuations: Vec::new(),
            entries: Vec::new(),
            #[cfg(target_os = "windows")]
            table,
            id,
            entry,
            entry_is_function: false,
            accepts_links: false,
            relocations: Vec::new(),
            seeds: Vec::new(),
            patch_sites: Vec::new(),
            epoch_sites: Vec::new(),
            has_plans: false,
            dense_loop: None,
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn epoch_template_encodings_and_lengths() {
            let site = EpochSite {
                pc: 0,
                region: 100,
                len: EPOCH_READ_REGION_LEN,
                obj: 16,
                dest: 24,
                slow: 500,
                done: 600,
                ic_entry: 202,
                initial_jne: [0, 0],
                kind: std::cell::Cell::new(0),
                flipped: std::cell::Cell::new(false),
            };
            let own = epoch_template(
                &site,
                EpochVariant::Own { shape: 0x1000, disp: 32, external: false },
                500,
            );
            assert_eq!(own.len(), EPOCH_READ_REGION_LEN as usize);
            // mov rax,[rcx+16]; mov r8,rax; shr r8,48; test r8d,r8d
            assert_eq!(
                &own[..17],
                &[
                    0x48, 0x8b, 0x81, 16, 0, 0, 0, 0x49, 0x89, 0xc0, 0x49, 0xc1, 0xe8, 0x30,
                    0x45, 0x85, 0xc0,
                ]
            );
            assert_eq!(&own[17..19], &[0x0f, 0x85]); // jnz miss
            assert_eq!(&own[28..36], &0x1000u64.to_le_bytes()); // shape imm
            assert_eq!(&own[45..52], &[0x48, 0x8b, 0x80, 32, 0, 0, 0]); // load disp
            assert!(own[64..].iter().all(|&b| b == 0x90));
            let proto = epoch_template(
                &site,
                EpochVariant::Proto {
                    shape: 0x1000,
                    guard_shape: 0x2000,
                    epoch: 7,
                    proto: 0x3000,
                    disp: 40,
                    external: true,
                },
                500,
            );
            assert_eq!(&proto[47..55], &0x2000u64.to_le_bytes()); // guard shape imm
            assert_eq!(&proto[71..79], &0x3000u64.to_le_bytes()); // proto imm
            assert_eq!(proto[97], 0xe9); // final jmp at region end - 5
            let prim = epoch_template(
                &site,
                EpochVariant::Prim {
                    is_bool: false,
                    guard_shape: 0x2000,
                    epoch: 3,
                    method_bits: 0x4000,
                },
                500,
            );
            assert_eq!(&prim[51..59], &0x2000u64.to_le_bytes());
            assert_eq!(&prim[75..83], &0x4000u64.to_le_bytes());
            let global_site = EpochSite { len: 55, ..site.clone() };
            let global = epoch_template(
                &global_site,
                EpochVariant::Global { property: 0x5000, epoch: 9 },
                500,
            );
            assert_eq!(&global[2..10], &0x5000u64.to_le_bytes());
            assert_eq!(global[43], 0xe9);
        }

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
            assert_eq!(cache.insert(4, make(4), &mut stats), vec![oldest_cold]);
            assert!(cache.contains_key(&hot));
            assert!(cache.contains_key(&newest_cold));
            assert!(!cache.contains_key(&oldest_cold));
            assert_eq!(std::rc::Rc::strong_count(&active), 1);
            assert_eq!(active.id, 2);
            assert_eq!(stats.cache_peak_entries, 3);
            assert_eq!(stats.cache_peak_code_bytes, 3);
            assert_eq!(stats.cache_evictions, 1);
            assert_eq!(stats.cache_invalidations, 0);
            cache.clear(&mut stats);
            cache.clear(&mut stats);
            assert!(!cache.contains_key(&hot));
            assert_eq!(stats.cache_invalidations, 1);
        }

        #[test]
        fn cache_byte_budget_evicts_below_entry_limit() {
            use crate::runtime::bytecode::{code_cache::CodeCache, jit::JitStats};

            // Entry limit is generous; the 2-byte budget is the
            // binding constraint for 1-byte bodies.
            let mut cache = CodeCache::with_limits(100, 2);
            let mut stats = JitStats::default();
            let make = |id| publish(vec![0xc3], false, id, 0).unwrap();
            assert!(cache.insert(1, make(1), &mut stats).is_empty());
            assert!(cache.insert(2, make(2), &mut stats).is_empty());
            assert_eq!(cache.insert(3, make(3), &mut stats), vec![1]);
            assert!(!cache.contains_key(&1));
            assert!(cache.contains_key(&2));
            assert!(cache.contains_key(&3));
            assert_eq!(stats.cache_evictions, 1);
            assert_eq!(stats.cache_peak_code_bytes, 2);
        }

        fn return_code(id: u64, pc: usize) -> Code {
            let mut code = publish_with_frame(
                vec![0x48, 0x83, 0xec, 72, 0x48, 0x83, 0xc4, 72, 0xc3],
                Prologue::Alloc(72),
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
            assert_eq!(cache.insert(0x4000, return_code(2, pc), &mut stats), vec![base]);
            assert!(cache.enter_return(base, pc).is_none());
            assert!(cache.link_return(base, pc).is_none());
            assert_eq!(std::rc::Rc::strong_count(&code), 1);
            assert_eq!(code.id, 1);
            assert!(cache.link_return(0x4000, pc).is_some());
            cache.clear(&mut stats);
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
                let (retry, generation) = first.enter(8).unwrap();
                code.record_exit(3, false, 9, 3, 0, true, retry, generation);
            }
            assert!(first.enter(8).is_err());
            assert!(first.active());
            let other = code.entry_target(7, false).unwrap().0;
            assert!(!other.active());
            assert!(other.enter(8).is_ok());
            assert!(code.entry_target(0, true).unwrap().0.enter(8).is_ok());
            code.entries.insert(0, EntrySite::new(0, false, 1));
            assert!(code.entry_target(0, true).unwrap().0.active());
            assert!(!code.entry_target(0, false).unwrap().0.active());
        }

        #[test]
        fn backoff_only_retries_repeated_short_exits() {
            let mut state = super::super::Backoff::default();
            for _ in 0..8 {
                assert_eq!(state.enter(8), (true, false));
                state.exit(10, 3, 3, false, false, state.generation, 8);
            }
            for _ in 0..512 {
                assert_eq!(state.enter(8), (false, false));
            }
            // The probe runs the sampled profitability trial,
            // and a high-work segment lifts short-exit
            // suppression.
            assert_eq!(state.enter(8), (true, true));
            let mut admitted = 1;
            let mut suppressed = 0;
            while state.phase != super::super::TrialPhase::Normal {
                state.record_trial_sample(100, 1024);
                state.exit(10, 2, 1024, false, false, state.generation, 8);
                if state.enter(8).0 {
                    admitted += 1;
                } else {
                    suppressed += 1;
                }
                assert!(admitted + suppressed < 1000);
            }
            assert_eq!(admitted, 65); // 64 trial entries + the lifting entry
            assert_eq!(suppressed, 0);
            assert_eq!(state.trial_lifts, 1);
            // A zero-work segment fails the trial and demotes to
            // exponential re-trial backoff instead of the old
            // fixed 512-entry cooldown.
            let mut state = super::super::Backoff::default();
            for _ in 0..8 {
                assert_eq!(state.enter(8), (true, false));
                state.exit(10, 3, 3, false, false, state.generation, 8);
            }
            for _ in 0..512 {
                assert_eq!(state.enter(8), (false, false));
            }
            assert_eq!(state.enter(8), (true, true));
            while state.phase != super::super::TrialPhase::Demoted {
                state.record_trial_sample(100_000, 0);
                state.exit(10, 3, 0, false, false, state.generation, 8);
                state.enter(8);
            }
            assert_eq!(state.trial_demotions, 1);
            assert_eq!(state.cooldown, 4096);
            // Alternating short-exit keys (recursive FrameHandoff /
            // Return shape) also cool down: every activation is
            // short even though no single key repeats 8 times.
            let mut state = super::super::Backoff::default();
            for i in 0..8 {
                state.exit(10 + i % 2, 4, 0, false, false, state.generation, 8);
                if i < 7 {
                    assert_eq!(state.enter(8), (true, false));
                }
            }
            for _ in 0..512 {
                assert_eq!(state.enter(8), (false, false));
            }
            assert_eq!(state.enter(8), (true, true));
        }

        #[test]
        fn function_short_limit_cools_down_ten_bytecode_activations() {
            let mut state = super::super::Backoff::default();
            for _ in 0..8 {
                assert_eq!(state.enter(8), (true, false));
                // Return boundary: progress is completed - 1 = 9, above the
                // OSR limit of 8 but within the function limit of 16.
                state.exit(10, 9, 10, false, false, state.generation, 16);
            }
            for _ in 0..512 {
                assert_eq!(state.enter(8), (false, false));
            }
            assert_eq!(state.enter(8), (true, true));
        }

        #[test]
        fn adaptive_backoff_doubles_only_matching_retries_and_resets() {
            let mut state = super::super::Backoff::default();
            for _ in 0..8 {
                assert_eq!(state.enter(8), (true, false));
                state.exit(10, 3, 8, true, false, state.generation, 8);
            }
            for delay in [512, 1024, 2048, 4096, 8192, 8192] {
                for _ in 0..delay {
                    assert_eq!(state.enter(8), (false, false));
                }
                assert_eq!(state.enter(8), (true, true));
                state.exit(10, 3, 8, true, true, state.generation, 8);
            }
            for _ in 0..8192 {
                assert_eq!(state.enter(8), (false, false));
            }
            assert_eq!(state.enter(8), (true, true));
            state.exit(11, 3, 8, true, true, state.generation, 8);
            for _ in 0..7 {
                assert_eq!(state.enter(8), (true, false));
                state.exit(11, 3, 8, true, false, state.generation, 8);
            }
            for _ in 0..512 {
                assert_eq!(state.enter(8), (false, false));
            }
            assert_eq!(state.enter(8), (true, true));
            state.exit(11, 3, 9, true, true, state.generation, 8);
            assert_eq!(state.enter(8), (true, false));
            assert_eq!(state.delay, 0);
        }

        #[test]
        fn adaptive_backoff_keeps_newer_nested_observation() {
            let mut state = super::super::Backoff::default();
            for _ in 0..8 {
                assert_eq!(state.enter(8), (true, false));
                state.exit(10, 3, 0, true, false, state.generation, 8);
            }
            for _ in 0..512 {
                assert_eq!(state.enter(8), (false, false));
            }
            assert_eq!(state.enter(8), (true, true));
            let outer_generation = state.generation;
            // A nested activation observes a different exit and establishes its
            // own cooldown before the older outer activation returns.
            for _ in 0..8 {
                assert_eq!(state.enter(8), (true, false));
                state.exit(11, 4, 0, true, false, state.generation, 8);
            }
            state.exit(10, 3, 0, true, true, outer_generation, 8);
            assert_eq!(state.last, Some((11, 4)));
            assert_eq!(state.cooldown, 512);
            assert_eq!(state.delay, 512);
            for _ in 0..512 {
                assert_eq!(state.enter(8), (false, false));
            }
            assert_eq!(state.enter(8), (true, true));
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
            extern "win64" fn helper(fp: usize, budget: u32, vm: usize, record: *mut Record) -> u32 {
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
                publish_with_frame(ops.finalize().unwrap().to_vec(), Prologue::Alloc(72), 0, 0).unwrap();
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
            let entry = unsafe { RtlLookupFunctionEntry(pc + 4, &mut base, std::ptr::null_mut()) };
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
        fn pinned_frame_preserves_callee_saved_and_virtual_unwind() {
            // The helper-tier prologue/epilogue contract: RBX/R12/R13/R14
            // are pinned across a helper call (frame/VM/result/budget) and
            // RBP/RSI/RDI/R15 are saved for the loop register cache; all
            // are restored for the caller and described by the unwind
            // record.
            #[repr(C)]
            struct Record {
                frame: u64,
                budget: u32,
                calls: u32,
                vm: u64,
                result: u64,
            }
            extern "win64" fn helper(vm: u64, dest: u32, object: u32, key: u32) -> u32 {
                let _ = (vm, dest, object, key);
                unsafe {
                    std::arch::asm!("xor ecx, ecx", "xor edx, edx", "xor r8d, r8d", "xor r9d, r9d", out("rcx") _, out("rdx") _, out("r8") _, out("r9") _, options(nostack));
                }
                1
            }
            let mut ops = dynasmrt::x64::Assembler::new().unwrap();
            let helper_address = helper as *const () as i64;
            dynasm!(ops ; .arch x64
                ; push rbx ; push rbp ; push rsi ; push rdi ; push r12 ; push r13 ; push r14 ; push r15 ; sub rsp, BYTE 40
                ; mov rbx, rcx ; mov r12, r8 ; mov r13, r9
                ; mov r14d, edx
                ; mov rcx, r12 ; mov edx, 7 ; mov r8d, 8 ; mov r9d, 9
                ; mov rax, QWORD helper_address
                ; call rax
                ; mov rcx, rbx ; mov edx, r14d
                ; mov QWORD [r13], rcx
                ; mov DWORD [r13+8], edx
                ; mov QWORD [r13+16], r12
                ; mov QWORD [r13+24], r13
                ; add rsp, BYTE 40 ; pop r15 ; pop r14 ; pop r13 ; pop r12 ; pop rdi ; pop rsi ; pop rbp ; pop rbx
                ; ret);
            let code =
                publish_with_frame(ops.finalize().unwrap().to_vec(), Prologue::Pinned, 0, 0)
                    .unwrap();
            // Caller wrapper: plant sentinels in the callee-saved
            // registers, call the body, and report which survived.
            let mut wrapper = dynasmrt::x64::Assembler::new().unwrap();
            let body = code.buffer.as_ptr() as i64;
            dynasm!(wrapper ; .arch x64
                ; push rbx ; push rbp ; push rsi ; push rdi ; push r12 ; push r13 ; push r14 ; push r15 ; sub rsp, BYTE 40
                ; mov rbx, QWORD 0x1111_1111_1111_1111i64
                ; mov rbp, QWORD 0x5555_5555_5555_5555i64
                ; mov rsi, QWORD 0x6666_6666_6666_6666i64
                ; mov rdi, QWORD 0x7777_7777_7777_7777i64
                ; mov r12, QWORD 0x2222_2222_2222_2222i64
                ; mov r13, QWORD 0x3333_3333_3333_3333i64
                ; mov r14, QWORD 0x4444_4444_4444_4444i64
                ; mov r15, QWORD -8608480567731124088i64
                ; mov rax, QWORD body
                ; call rax
                ; xor eax, eax
                ; mov rcx, QWORD 0x1111_1111_1111_1111i64 ; cmp rbx, rcx ; jne >done
                ; mov rcx, QWORD 0x5555_5555_5555_5555i64 ; cmp rbp, rcx ; jne >done
                ; mov rcx, QWORD 0x6666_6666_6666_6666i64 ; cmp rsi, rcx ; jne >done
                ; mov rcx, QWORD 0x7777_7777_7777_7777i64 ; cmp rdi, rcx ; jne >done
                ; mov rcx, QWORD 0x2222_2222_2222_2222i64 ; cmp r12, rcx ; jne >done
                ; mov rcx, QWORD 0x3333_3333_3333_3333i64 ; cmp r13, rcx ; jne >done
                ; mov rcx, QWORD 0x4444_4444_4444_4444i64 ; cmp r14, rcx ; jne >done
                ; mov rcx, QWORD -8608480567731124088i64 ; cmp r15, rcx ; jne >done
                ; mov eax, 1
                ; done:
                ; add rsp, BYTE 40 ; pop r15 ; pop r14 ; pop r13 ; pop r12 ; pop rdi ; pop rsi ; pop rbp ; pop rbx
                ; ret);
            let wrapper_code = publish_with_frame(
                wrapper.finalize().unwrap().to_vec(),
                Prologue::Pinned,
                0,
                0,
            )
            .unwrap();
            let f: extern "win64" fn(u64, u32, u64, *mut Record) -> u32 =
                unsafe { std::mem::transmute(wrapper_code.buffer.as_ptr()) };
            let mut record = Record { frame: 0, budget: 0, calls: 0, vm: 0, result: 0 };
            let record_ptr = &raw mut record;
            assert_eq!(f(0x1122, 0x3344, 0x5566, record_ptr), 1);
            assert_eq!(
                (record.frame, record.budget, record.vm, record.result),
                (0x1122, 0x3344, 0x5566, record_ptr as u64)
            );
            #[cfg(target_os = "windows")]
            {
                let pc = code.buffer.as_ptr() as u64;
                let mut base = 0;
                // Control PC inside the body, past the 16-byte prologue.
                let entry =
                    unsafe { RtlLookupFunctionEntry(pc + 20, &mut base, std::ptr::null_mut()) };
                assert!(!entry.is_null());
                assert_eq!(base, pc);
                #[repr(align(16))]
                struct Context([u8; 1232]);
                let mut context = Context([0; 1232]);
                // Frame layout from the body's RSP: scratch +32, saved
                // R15 +40, R14 +48, R13 +56, R12 +64, RDI +72, RSI +80,
                // RBP +88, RBX +96, return PC +104.
                let mut stack = [0u64; 16];
                stack[5] = 0x8888;
                stack[6] = 0x4444;
                stack[7] = 0x3333;
                stack[8] = 0x2222;
                stack[9] = 0x7777;
                stack[10] = 0x6666;
                stack[11] = 0x5555;
                stack[12] = 0x1111;
                stack[13] = 0x1234_5678;
                let rsp = stack.as_mut_ptr() as u64;
                unsafe {
                    let info = std::slice::from_raw_parts(
                        (base as *const u8).add((*entry).unwind_data as usize),
                        24,
                    );
                    assert_eq!(
                        info,
                        &[
                            1, 16, 9, 0, 16, 0x42, 12, 0xf0, 10, 0xe0, 8, 0xd0, 6, 0xc0, 4,
                            0x70, 3, 0x60, 2, 0x50, 1, 0x30, 0, 0
                        ]
                    );
                    *(context.0.as_mut_ptr().add(152) as *mut u64) = rsp;
                    *(context.0.as_mut_ptr().add(248) as *mut u64) = pc + 20;
                    let mut data = std::ptr::null_mut();
                    let mut establisher = 0;
                    RtlVirtualUnwind(
                        0,
                        base,
                        pc + 20,
                        entry,
                        context.0.as_mut_ptr(),
                        &mut data,
                        &mut establisher,
                        std::ptr::null_mut(),
                    );
                    // Rsp past the return address, Rip restored, and the
                    // callee-saved registers recovered from their slots
                    // (CONTEXT Rbx 144, R12 216, R13 224, R14 232).
                    assert_eq!(*(context.0.as_ptr().add(152) as *const u64), rsp + 112);
                    assert_eq!(*(context.0.as_ptr().add(248) as *const u64), 0x1234_5678);
                    assert_eq!(*(context.0.as_ptr().add(144) as *const u64), 0x1111);
                    assert_eq!(*(context.0.as_ptr().add(160) as *const u64), 0x5555);
                    assert_eq!(*(context.0.as_ptr().add(168) as *const u64), 0x6666);
                    assert_eq!(*(context.0.as_ptr().add(176) as *const u64), 0x7777);
                    assert_eq!(*(context.0.as_ptr().add(216) as *const u64), 0x2222);
                    assert_eq!(*(context.0.as_ptr().add(224) as *const u64), 0x3333);
                    assert_eq!(*(context.0.as_ptr().add(232) as *const u64), 0x4444);
                    assert_eq!(*(context.0.as_ptr().add(240) as *const u64), 0x8888);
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

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) use x64::{
    BAIL, MATCH, RegExpCode, RegExpContext, RegExpEntry, compile_regexp,
    GETTER_IC_KEY, GETTER_PATCH_KEY, MAX_APPLY_ARGS, PlanVia,
    Code, EpochVariant, FusionMethod, FusionPlan, InlineInstr, InlinePlan,
    PLAN_BUILTIN_CHAR_AT, PLAN_BUILTIN_CHAR_AT_NOARG, PLAN_BUILTIN_CHAR_CODE_AT,
    PLAN_BUILTIN_DELETE, PLAN_BUILTIN_HAS, PLAN_BUILTIN_JOIN, PLAN_BUILTIN_JOIN_NOARG,
    PLAN_BUILTIN_MAP_GET, PLAN_BUILTIN_MAP_SET, PLAN_BUILTIN_POP, PLAN_BUILTIN_PUSH,
    PLAN_BUILTIN_REPLACE, PLAN_BUILTIN_REPLACE_ALL, PLAN_BUILTIN_REPLACE_ALL_COMPILED,
    PLAN_BUILTIN_REPLACE_COMPILED, PLAN_BUILTIN_SEARCH, PLAN_BUILTIN_SEARCH_COMPILED,
    PLAN_BUILTIN_SET_ADD, PLAN_BUILTIN_SPLIT, PLAN_BUILTIN_SPLIT_LIMIT,
    PLAN_BUILTIN_SPLIT_NOARG, PLAN_BUILTIN_TEST, PLAN_BUILTIN_TEST_COMPILED,
    PLAN_BUILTIN_MATCH, PLAN_BUILTIN_EXEC, PLAN_BUILTIN_MATCH_COMPILED,
    PLAN_BUILTIN_EXEC_COMPILED, PLAN_BUILTIN_TO_FIXED,
    PLAN_BUILTIN_TO_FIXED_NOARG, PLAN_BUILTIN_TO_STRING,
    PLAN_BUILTIN_TO_STRING_NOARG,
    analyze_inline, analyze_inline_mutual, compile, compile_comparator_stub,
    compile_for_each_stub,
    repair_value_bits,
};
