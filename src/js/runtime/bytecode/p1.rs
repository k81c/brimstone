//! P1 decision counters (env-gated diagnostics, BRIMSTONE_JIT_P1=1).
//!
//! One-build measurement for five candidate gates: feedback-vector
//! slice, trial inlining, chain-call native completion,
//! profitability prior, and interpreter quickening. Everything is
//! off unless the env var is set: hooks check `enabled()` (a cached
//! bool) and generated code only emits the chain-return increment
//! when the process opted in at compile time. Dump goes to stderr
//! at exit from `main`, prefixed `p1 ` so it can be grepped out of
//! benchmark output.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

use super::function::BytecodeFunction;
use super::instruction::{InstructionIterator, OpCode, get_jump_offset};
use crate::runtime::HeapPtr;

pub fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("BRIMSTONE_JIT_P1").is_ok_and(|value| value != "0")
    })
}

// ----------------------------------------------------------------
// Helper-entry counts (generated code -> Rust helper families).
// ----------------------------------------------------------------

pub const HELPER_NAMES: &[&str] = &[
    "direct_gc",
    "get_named_mega",
    "set_named_mega",
    "set_named_property",
    "load_scope",
    "store_scope",
    "load_module",
    "store_module",
    "pop_scope",
    "check_iterator",
    "type_or_super",
    "numeric",
    "to_string_fast",
    "string_add",
    "string_add_chain",
    "load_constant",
    "load_global",
    "get_named_property",
    "get_index_or_string",
    "set_string_property",
    "get_dense_index",
    "strict_compare",
    "null_compare",
    "set_named_combined",
    "set_named_miss",
    "effectful_bytecode",
    "alloc_bytecode",
    "plan_string_method",
    "plan_builtin_call",
    "plan_load_global",
    "recursive_refill",
    "fusion_refill",
    "fusion_sort",
    "fusion_map_set_for_each",
    "call_bytecode",
    "try_iterator_next",
    "map_set_call",
    "string_literal_call",
    "regexp_call",
    "number_call",
    "split_join_call",
    "call_with_receiver",
];

static HELPERS: [AtomicU64; 64] = [const { AtomicU64::new(0) }; 64];

#[inline]
pub fn helper(index: usize) {
    if enabled() {
        HELPERS[index].fetch_add(1, Ordering::Relaxed);
    }
}

// ----------------------------------------------------------------
// Interpreter opcode histogram.
// ----------------------------------------------------------------

static OPCODES: [AtomicU64; 512] = [const { AtomicU64::new(0) }; 512];

#[inline]
pub fn opcode(op: OpCode) {
    OPCODES[op as usize].fetch_add(1, Ordering::Relaxed);
}

// ----------------------------------------------------------------
// Chain-call completion: segment exits that abandon chained frames.
// ----------------------------------------------------------------

static CHAIN_EXIT_KIND: [AtomicU64; 16] = [const { AtomicU64::new(0) }; 16];
static CHAIN_EXIT_DEPTH_SUM: AtomicU64 = AtomicU64::new(0);
static CHAIN_EXIT_SEGMENTS: AtomicU64 = AtomicU64::new(0);

pub fn chain_segment_exit(kind: u32, depth: u32) {
    if enabled() && depth > 0 {
        CHAIN_EXIT_KIND[(kind as usize) & 15].fetch_add(1, Ordering::Relaxed);
        CHAIN_EXIT_DEPTH_SUM.fetch_add(u64::from(depth), Ordering::Relaxed);
        CHAIN_EXIT_SEGMENTS.fetch_add(1, Ordering::Relaxed);
    }
}

// ----------------------------------------------------------------
// Thread-local state: plan rejections, trial rows, feature registry.
// ----------------------------------------------------------------

#[derive(Clone, Copy, Default)]
pub struct Features {
    pub instrs: u32,
    pub bytes: u32,
    pub boundary: u32,
    pub calls: u32,
    pub props: u32,
    pub globals: u32,
    pub scopes: u32,
    pub allocs: u32,
    pub loops: u32,
    pub params: u32,
    pub regs: u32,
    pub is_function: bool,
    pub plans: u32,
}

pub fn features_of(function: HeapPtr<BytecodeFunction>, is_function: bool, plans: u32) -> Features {
    let bytes = function.bytecode();
    let mut f = Features {
        bytes: bytes.len() as u32,
        params: function.num_parameters(),
        regs: function.num_registers(),
        is_function,
        plans,
        ..Default::default()
    };
    for (instr, pc) in InstructionIterator::new(bytes) {
        f.instrs += 1;
        match instr.opcode() {
            OpCode::Call
            | OpCode::CallWithReceiver
            | OpCode::CallVarargs
            | OpCode::Construct
            | OpCode::ConstructVarargs => {
                f.calls += 1;
                f.boundary += 1;
            }
            OpCode::GetNamedProperty
            | OpCode::SetNamedProperty
            | OpCode::GetProperty
            | OpCode::SetProperty
            | OpCode::DefineNamedProperty => {
                f.props += 1;
                f.boundary += 1;
            }
            OpCode::LoadGlobal
            | OpCode::LoadGlobalOrUnresolved
            | OpCode::StoreGlobal
            | OpCode::LoadDynamic
            | OpCode::LoadDynamicOrUnresolved
            | OpCode::StoreDynamic => f.globals += 1,
            OpCode::LoadFromScope | OpCode::StoreToScope => f.scopes += 1,
            OpCode::Jump
            | OpCode::JumpTrue
            | OpCode::JumpFalse
            | OpCode::JumpToBooleanTrue
            | OpCode::JumpToBooleanFalse => {
                if get_jump_offset(function, instr)
                    .is_some_and(|delta| delta < 0 && pc.checked_add_signed(delta).is_some())
                {
                    f.loops += 1;
                }
            }
            op => {
                let name = format!("{op:?}");
                if name.starts_with("New") || name.starts_with("Create") {
                    f.allocs += 1;
                }
            }
        }
    }
    f
}

struct TrialRow {
    code_id: u64,
    outcome: &'static str,
    native_per_bc: u64,
    model: u64,
    work_per_entry: u64,
    short: bool,
    features: Option<Features>,
}

#[derive(Default)]
struct State {
    /// reason -> (sites, dynamic helper visits)
    rejects: HashMap<String, (u64, u64)>,
    seen_sites: HashSet<(usize, usize, String)>,
    /// (caller base, pc, callee function) -> reason, for dyn visits
    entry_reason: HashMap<(usize, usize, usize), String>,
    plan_ok_sites: u64,
    plan_partial_sites: u64,
    fusion_ok_sites: u64,
    fusion_reject_sites: u64,
    density_gate_rejects: u64,
    compiles: u64,
    features: HashMap<u64, Features>,
    trials: Vec<TrialRow>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
    static CURRENT_CODE: Cell<u64> = const { Cell::new(0) };
}

pub fn set_current_code(id: u64) {
    if enabled() {
        CURRENT_CODE.set(id);
    }
}

pub fn record_compile(id: u64, features: Features) {
    if enabled() {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            state.compiles += 1;
            state.features.insert(id, features);
        });
    }
}

static ARG_REP_ELIGIBLE: AtomicU64 = AtomicU64::new(0);
static ARG_REP_TOTAL: AtomicU64 = AtomicU64::new(0);

pub fn arg_rep_compile(eligible: bool) {
    if enabled() {
        ARG_REP_TOTAL.fetch_add(1, Ordering::Relaxed);
        if eligible {
            ARG_REP_ELIGIBLE.fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub fn record_density_reject() {
    if enabled() {
        STATE.with(|state| state.borrow_mut().density_gate_rejects += 1);
    }
}

/// A plan-formation outcome at one inline entry. `reason` is None
/// for a full plan; partial plans pass Some("partial_bail").
pub fn record_plan_outcome(
    base: usize,
    pc: usize,
    callee: usize,
    reason: Option<String>,
    partial: bool,
) {
    if !enabled() {
        return;
    }
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        match reason {
            None => {
                state.plan_ok_sites += 1;
            }
            Some(reason) => {
                if partial {
                    state.plan_partial_sites += 1;
                }
                let row = state.rejects.entry(reason.clone()).or_default();
                row.0 += 1;
                row.1 += 1;
                state.entry_reason.insert((base, pc, callee), reason);
            }
        }
    });
}

/// A repeat helper visit at a planless entry (dynamic weight).
pub fn record_planless_visit(base: usize, pc: usize, callee: usize) {
    if !enabled() {
        return;
    }
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        if let Some(reason) = state.entry_reason.get(&(base, pc, callee)).cloned() {
            state.rejects.entry(reason).or_default().1 += 1;
        }
    });
}

/// Site-level rejection before an entry exists (argc cap, callee not
/// a closure, site caps, megamorphic). Sites deduped by (base, pc).
pub fn record_site_reject(base: usize, pc: usize, reason: &str) {
    if !enabled() {
        return;
    }
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let key = (base, pc, reason.to_string());
        let is_new = state.seen_sites.len() < 262_144 && state.seen_sites.insert(key);
        let row = state.rejects.entry(reason.to_string()).or_default();
        if is_new {
            row.0 += 1;
        }
        row.1 += 1;
    });
}

pub fn record_fusion_outcome(ok: bool) {
    if enabled() {
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            if ok {
                state.fusion_ok_sites += 1;
            } else {
                state.fusion_reject_sites += 1;
            }
        });
    }
}

pub fn record_trial_verdict(
    outcome: &'static str,
    native_per_bc: u64,
    model: u64,
    work_per_entry: u64,
    short: bool,
) {
    if !enabled() {
        return;
    }
    let code_id = CURRENT_CODE.get();
    STATE.with(|state| {
        let mut state = state.borrow_mut();
        let features = state.features.get(&code_id).copied();
        if state.trials.len() < 1_000_000 {
            state.trials.push(TrialRow {
                code_id,
                outcome,
                native_per_bc,
                model,
                work_per_entry,
                short,
                features,
            });
        }
    });
}

// ----------------------------------------------------------------
// Inline-plan rejection classifier. Re-derives the first-order
// reason analyze_inline_mutual returned None, in the same gate
// order: header, size caps, then a scan for the first construct
// outside the supported subset. Finer ordering rules (miss after
// side effect etc.) land in the trailing buckets.
// ----------------------------------------------------------------

fn supported(op: OpCode) -> bool {
    matches!(
        op,
        OpCode::Mov
            | OpCode::LoadImmediate
            | OpCode::LoadUndefined
            | OpCode::LoadNull
            | OpCode::LoadTrue
            | OpCode::LoadFalse
            | OpCode::LoadConstant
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
            | OpCode::LessThan
            | OpCode::LessThanOrEqual
            | OpCode::GreaterThan
            | OpCode::GreaterThanOrEqual
            | OpCode::StrictEqual
            | OpCode::StrictNotEqual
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
            | OpCode::Jump
            | OpCode::JumpTrue
            | OpCode::JumpFalse
            | OpCode::JumpToBooleanTrue
            | OpCode::JumpToBooleanFalse
            | OpCode::GetNamedProperty
            | OpCode::SetNamedProperty
            | OpCode::LoadFromScope
            | OpCode::StoreToScope
            | OpCode::CheckTdz
            | OpCode::NewRegExp
            | OpCode::LoadGlobal
            | OpCode::LoadGlobalOrUnresolved
            | OpCode::Call
            | OpCode::CallWithReceiver
            | OpCode::Ret
            | OpCode::WidePrefix
            | OpCode::ExtraWidePrefix
    )
}

pub fn classify_reject(
    function: HeapPtr<BytecodeFunction>,
    argc: usize,
    with_receiver: bool,
) -> String {
    if function.is_class_constructor() {
        return "header_class_ctor".into();
    }
    if function.is_async() || function.is_generator() {
        return "header_async_generator".into();
    }
    if function.runtime_function_id().is_some() {
        return "header_builtin".into();
    }
    if function.new_target_index().is_some() {
        return "header_new_target".into();
    }
    if function.exception_handlers_ptr().is_some() {
        return "header_exception_handlers".into();
    }
    if function.num_parameters() > 8 {
        return "header_params_gt8".into();
    }
    if function.num_registers() > 16 {
        return "header_registers_gt16".into();
    }
    if argc > 8 {
        return "argc_gt8".into();
    }
    let bytes = function.bytecode();
    if bytes.len() > 512 {
        return format!(
            "bytecode_gt512_{}",
            match bytes.len() {
                513..=1024 => "513_1k",
                1025..=4096 => "1k_4k",
                _ => "gt4k",
            }
        );
    }
    let raw: Vec<_> = InstructionIterator::new(bytes).collect();
    let has_backward = raw.iter().any(|(instr, pc)| {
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
    let cap = if has_backward { 64 } else { 40 };
    if raw.len() > cap {
        return format!(
            "instr_gt{cap}_{}",
            match raw.len() {
                25..=40 => "25_40",
                41..=80 => "41_80",
                81..=160 => "81_160",
                _ => "gt160",
            }
        );
    }
    // Within size caps: find the first construct outside the subset.
    let mut this_props = 0u32;
    let mut has_scope_store = false;
    let mut has_call = false;
    let mut has_method_call = false;
    let mut seen_side_effect = false;
    let mut side_effect_then_miss = false;
    for (instr, _) in &raw {
        let op = instr.opcode();
        if !supported(op) {
            return format!("unsupported_opcode:{op:?}");
        }
        match op {
            OpCode::StoreToScope => {
                has_scope_store = true;
                seen_side_effect = true;
            }
            OpCode::SetNamedProperty => {
                if instr.get_raw_operand_signed(0) == 8 {
                    this_props += 1;
                }
                seen_side_effect = true;
            }
            OpCode::GetNamedProperty => {
                if instr.get_raw_operand_signed(1) == 8 {
                    this_props += 1;
                } else if seen_side_effect {
                    side_effect_then_miss = true;
                }
            }
            OpCode::Call => {
                has_call = true;
                if seen_side_effect {
                    side_effect_then_miss = true;
                }
            }
            OpCode::CallWithReceiver => {
                has_method_call = true;
                if seen_side_effect {
                    side_effect_then_miss = true;
                }
            }
            OpCode::Add
            | OpCode::Sub
            | OpCode::Mul
            | OpCode::Div
            | OpCode::Rem
            | OpCode::LoadGlobal
            | OpCode::LoadGlobalOrUnresolved
            | OpCode::CheckTdz
                if seen_side_effect =>
            {
                side_effect_then_miss = true;
            }
            _ => {}
        }
    }
    if this_props > 4 {
        return "this_prop_cap".into();
    }
    if has_backward && (has_scope_store || this_props > 0 || has_call || has_method_call) {
        return "loop_purity".into();
    }
    if side_effect_then_miss {
        return "side_effect_order".into();
    }
    if has_call {
        return "nested_call".into();
    }
    if has_method_call {
        return "method_call_not_builtin".into();
    }
    if has_scope_store {
        return "scope_store".into();
    }
    let _ = with_receiver;
    "other_shape_rule".into()
}

// ----------------------------------------------------------------
// Dump.
// ----------------------------------------------------------------

pub fn dump(chain_calls: u64, chain_returns: u64, return_vm: u64, return_jit: u64) {
    if !enabled() {
        return;
    }
    eprintln!("p1 begin");
    eprintln!(
        "p1 arg_rep_eligible_compiles={} arg_rep_total_compiles={}",
        ARG_REP_ELIGIBLE.load(Ordering::Relaxed),
        ARG_REP_TOTAL.load(Ordering::Relaxed)
    );
    STATE.with(|state| {
        let state = state.borrow();
        eprintln!(
            "p1 compiles={} density_gate_rejects={} plan_ok_sites={} plan_partial_sites={} fusion_ok_sites={} fusion_reject_sites={}",
            state.compiles,
            state.density_gate_rejects,
            state.plan_ok_sites,
            state.plan_partial_sites,
            state.fusion_ok_sites,
            state.fusion_reject_sites,
        );
        let mut rejects: Vec<_> = state.rejects.iter().collect();
        rejects.sort_by_key(|(_, (_, dyn_count))| std::cmp::Reverse(*dyn_count));
        for (reason, (sites, dyn_count)) in rejects {
            eprintln!("p1 reject reason={reason} sites={sites} dyn={dyn_count}");
        }
        // Trial rows as CSV for separability analysis.
        eprintln!("p1 trial_csv code_id,outcome,native_per_bc,model,work_per_entry,short,instrs,bytes,boundary,calls,props,globals,scopes,allocs,loops,params,regs,is_function,plans");
        for row in &state.trials {
            let f = row.features.unwrap_or_default();
            eprintln!(
                "p1 trial {},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
                row.code_id,
                row.outcome,
                row.native_per_bc,
                row.model,
                row.work_per_entry,
                u8::from(row.short),
                f.instrs,
                f.bytes,
                f.boundary,
                f.calls,
                f.props,
                f.globals,
                f.scopes,
                f.allocs,
                f.loops,
                f.params,
                f.regs,
                u8::from(f.is_function),
                f.plans,
            );
        }
    });
    for (index, name) in HELPER_NAMES.iter().enumerate() {
        let count = HELPERS[index].load(Ordering::Relaxed);
        if count > 0 {
            eprintln!("p1 helper name={name} entries={count}");
        }
    }
    eprintln!(
        "p1 chain calls={chain_calls} native_returns={chain_returns} exit_segments={} exit_depth_sum={} return_vm_entries={return_vm} return_jit_entries={return_jit}",
        CHAIN_EXIT_SEGMENTS.load(Ordering::Relaxed),
        CHAIN_EXIT_DEPTH_SUM.load(Ordering::Relaxed),
    );
    let kind_names = [
        "none",
        "guard",
        "budget",
        "unsupported",
        "property_cache_miss",
        "preflight_miss",
        "completed",
        "throw",
        "alloc",
        "frame_handoff",
        "dispatch_return",
        "return",
        "raise",
        "suspend",
        "terminated",
        "other",
    ];
    for (kind, name) in kind_names.iter().enumerate() {
        let count = CHAIN_EXIT_KIND[kind].load(Ordering::Relaxed);
        if count > 0 {
            eprintln!("p1 chain_exit kind={name} segments={count}");
        }
    }
    let mut opcodes: Vec<(OpCode, u64)> = OpCode::ALL
        .iter()
        .map(|op| (*op, OPCODES[*op as usize].load(Ordering::Relaxed)))
        .filter(|(_, count)| *count > 0)
        .collect();
    opcodes.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let total: u64 = opcodes.iter().map(|(_, count)| count).sum();
    eprintln!("p1 interp_opcodes_total={total}");
    for (op, count) in opcodes {
        eprintln!("p1 opcode name={op:?} count={count}");
    }
    eprintln!("p1 end");
}
