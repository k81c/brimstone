//! Native code for compiled RegExp bytecode.
//!
//! One function per pattern and string width runs the bytecode from a given
//! start position, as `MatchEngine::execute_full_match` does, or from the first
//! position at or after it that matches. Generated code embeds no heap address, so it
//! survives a moving GC.
//!
//! The backtrack stack holds 16 byte entries: a payload and the address of the
//! code that handles it. To backtrack is to pop an entry and jump there.
//!
//! Generated code never reports an error. If it runs out of steps or stack, or
//! a stop was requested, it bails out and the caller runs the interpreter from
//! the start, which then reports the error. Steps are never undercounted, so
//! the step budget holds. The code pushes fewer entries than the interpreter,
//! so a match on a very long string can succeed where the interpreter's
//! backtrack stack would overflow.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};

use dynasmrt::{DynamicLabel, DynasmApi, DynasmLabelApi, dynasm, x64::X64Relocation};
// Keys are positions in trusted bytecode.
use rustc_hash::FxHashMap as HashMap;

use super::{Code, Prologue, VecAssembler, publish_with_frame};
use crate::runtime::{
    HeapPtr,
    regexp::{
        compiled_regexp::CompiledRegExp,
        instruction::{
            AssertWordBoundaryInstruction, BackreferenceInstruction, BranchInstruction,
            ClearCaptureInstruction, CodePointLiteralInstruction, CodePointSetInstruction,
            GreedyLoopInstruction, Instruction, JumpInstruction, LookaroundInstruction,
            LoopInstruction, MarkCapturePointInstruction, OneByteStringLiteralInstruction, OpCode,
            ProgressInstruction, SetProgressInstruction, TwoByteStringLiteralInstruction,
        },
    },
};

/// State shared with generated code.
#[repr(C)]
pub struct RegExpContext {
    /// First code unit of the string and its length in code units.
    pub input: *const u8,
    pub len: usize,
    /// Capture points, then progress points, loop registers and the saved
    /// stack positions of lookarounds.
    pub registers: *mut u32,
    pub stack: *mut u64,
    /// Entries may be pushed below this address.
    pub stack_limit: *mut u64,
    /// Bytecodes left until the next call of `refuel`.
    pub fuel: i64,
    /// Nonzero to also try the later positions. Needs `can_search`.
    pub search: u64,
    /// Returns 0 to bail out. Otherwise it has set `fuel`.
    pub refuel: unsafe extern "win64" fn(*mut RegExpContext) -> u32,
}

pub type RegExpEntry = unsafe extern "win64" fn(*mut RegExpContext, usize) -> u32;

pub const NO_MATCH: u32 = 0;
pub const MATCH: u32 = 1;
pub const BAIL: u32 = 2;

/// Capture points, progress points and other registers of one pattern.
pub struct RegExpCode {
    pub code: Code,
    pub num_registers: usize,
    /// Whether the code can look for the start of a match itself. It leaves
    /// that to the caller if few code units can start a match, since a vector
    /// search is then faster.
    pub can_search: bool,
}

const EMPTY: i32 = -1;
const MAX_INSTRUCTIONS: usize = 2000;
const MAX_STRING_LITERAL: usize = 256;
const MAX_WIDE_RANGES: usize = 16;

/// Sorted, disjoint, inclusive ranges of code units.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Set(Vec<(u32, u32)>);

impl Set {
    fn all(max: u32) -> Set {
        Set(vec![(0, max)])
    }

    fn normalized(mut ranges: Vec<(u32, u32)>, max: u32) -> Set {
        ranges.retain(|range| range.0 <= max);
        ranges.sort_unstable();
        let mut result: Vec<(u32, u32)> = vec![];
        for (lo, hi) in ranges {
            let hi = hi.min(max);
            match result.last_mut() {
                Some(last) if lo <= last.1.saturating_add(1) => last.1 = last.1.max(hi),
                _ => result.push((lo, hi)),
            }
        }
        Set(result)
    }

    fn inverted(&self, max: u32) -> Set {
        let mut result = vec![];
        let mut next = 0;
        for &(lo, hi) in &self.0 {
            if lo > next {
                result.push((next, lo - 1));
            }
            next = hi + 1;
        }
        if next <= max {
            result.push((next, max));
        }
        Set(result)
    }

    fn union(&self, other: &Set, max: u32) -> Set {
        if self.0.is_empty() || other.0.is_empty() {
            let set = if self.0.is_empty() { other } else { self };
            debug_assert!(set.0.last().is_none_or(|last| last.1 <= max));
            return set.clone();
        }
        Set::normalized(self.0.iter().chain(&other.0).copied().collect(), max)
    }

    fn is_disjoint(&self, other: &Set) -> bool {
        !self
            .0
            .iter()
            .any(|a| other.0.iter().any(|b| a.0 <= b.1 && b.0 <= a.1))
    }

    fn contains(&self, unit: u32) -> bool {
        self.0
            .iter()
            .any(|range| range.0 <= unit && unit <= range.1)
    }

    fn newlines(max: u32) -> Set {
        Set::normalized(vec![(0xa, 0xa), (0xd, 0xd), (0x2028, 0x2029)], max)
    }
}

/// What the code at some bytecode can start with. Both parts may claim too
/// much but never too little.
#[derive(Clone)]
struct First {
    /// Code units at the current position from which it can succeed.
    units: Set,
    /// Whether it can succeed with no code unit left in its direction.
    at_end: bool,
}

/// Where `Accept` goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Accept {
    Match,
    Lookaround(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Mode {
    forward: bool,
    accept: Accept,
}

struct Lookaround {
    pc: u32,
    /// Registers that the body writes.
    writes: BTreeSet<u32>,
}

enum Handler {
    /// Continue at a bytecode from the position in the payload.
    Resume(u32),
    RestoreRegister(u32),
    /// Restore two adjacent registers.
    RestorePair(u32),
    /// Give back one iteration of the greedy loop at a bytecode.
    GreedyLoop(u32),
    LookaroundFailed(usize),
}

struct Compiler<'a> {
    ops: VecAssembler<X64Relocation>,
    words: &'a [u32],
    constants: *const u8,
    two_byte: bool,
    max_unit: u32,
    modes: BTreeMap<u32, Mode>,
    labels: HashMap<u32, DynamicLabel>,
    lookarounds: Vec<Lookaround>,
    handlers: Vec<(Handler, DynamicLabel)>,
    register_handlers: HashMap<u32, DynamicLabel>,
    tables: Vec<(Set, DynamicLabel)>,
    backtrack: DynamicLabel,
    refuel: DynamicLabel,
    bail: DynamicLabel,
    matched: DynamicLabel,
    first_progress: u32,
    first_loop: u32,
    first_lookaround: u32,
    /// The sets of bytecodes, which the search for first code units asks for often.
    sets: RefCell<HashMap<u32, Rc<Set>>>,
}

/// Compile a pattern for strings of one width. None if it uses something
/// that only the interpreter supports.
pub fn compile_regexp(regexp: HeapPtr<CompiledRegExp>, two_byte: bool) -> Option<RegExpCode> {
    let words = regexp.instructions_as_slice();
    // Two byte strings are matched by code point with the u and v flags.
    if words.len() > MAX_INSTRUCTIONS
        || (two_byte && regexp.flags.has_any_unicode_flag())
        || regexp.has_duplicate_named_capture_groups
    {
        return None;
    }
    let first_progress = (regexp.num_capture_groups + 1) * 2;
    let first_loop = first_progress + regexp.num_progress_points;
    let first_lookaround = first_loop + regexp.num_loop_registers;
    let mut ops = VecAssembler::<X64Relocation>::with_capacity(1024 + words.len() * 64);
    let mut compiler = Compiler {
        backtrack: ops.new_dynamic_label(),
        refuel: ops.new_dynamic_label(),
        bail: ops.new_dynamic_label(),
        matched: ops.new_dynamic_label(),
        ops,
        words,
        constants: regexp.constants_as_ptr(),
        two_byte,
        max_unit: if two_byte { 0xffff } else { 0xff },
        modes: BTreeMap::new(),
        labels: HashMap::default(),
        lookarounds: vec![],
        handlers: vec![],
        register_handlers: HashMap::default(),
        sets: Default::default(),
        tables: vec![],
        first_progress,
        first_loop,
        first_lookaround,
    };
    compiler.analyze(0, Mode { forward: true, accept: Accept::Match })?;
    let start = compiler.first(0, true);
    let num_start_units: u32 = start
        .units
        .0
        .iter()
        .map(|range| range.1 - range.0 + 1)
        .sum();
    let can_search = num_start_units > 3;
    compiler.emit(can_search.then_some(&start))?;
    let num_registers = first_lookaround as usize + compiler.lookarounds.len();
    let code = compiler.ops.finalize().ok()?;
    let code = publish_with_frame(code, Prologue::Alloc(104), 0, 0)?;
    Some(RegExpCode { code, num_registers, can_search })
}

impl Compiler<'_> {
    fn instruction(&self, pc: u32) -> &'static Instruction {
        // The bytecode outlives the compilation, which does not allocate.
        unsafe { &*(&raw const self.words[pc as usize]).cast::<Instruction>() }
    }

    fn next_pc(&self, pc: u32) -> u32 {
        pc + self.instruction(pc).size() as u32
    }

    /// Successors within the same execution, not into lookaround bodies.
    fn successors(&self, pc: u32) -> Vec<u32> {
        let instr = self.instruction(pc);
        match instr.opcode() {
            OpCode::Accept | OpCode::Fail => vec![],
            OpCode::Jump => vec![instr.cast::<JumpInstruction>().target()],
            OpCode::Branch => {
                let instr = instr.cast::<BranchInstruction>();
                vec![instr.first_branch(), instr.second_branch()]
            }
            OpCode::Loop => {
                vec![
                    self.next_pc(pc),
                    instr.cast::<LoopInstruction>().end_branch(),
                ]
            }
            _ => vec![self.next_pc(pc)],
        }
    }

    /// Find the direction and the meaning of Accept for all code reachable
    /// from `start`. Returns the registers that it writes.
    fn analyze(&mut self, start: u32, mode: Mode) -> Option<BTreeSet<u32>> {
        let mut writes = BTreeSet::new();
        let mut worklist = vec![start];
        while let Some(pc) = worklist.pop() {
            match self.modes.get(&pc) {
                Some(&known) if known == mode => continue,
                // Shared between executions. The compiler does not do this.
                Some(_) => return None,
                None => {}
            }
            self.modes.insert(pc, mode);
            let instr = self.instruction(pc);
            match instr.opcode() {
                OpCode::MarkCapturePoint => {
                    let index = instr
                        .cast::<MarkCapturePointInstruction>()
                        .capture_point_index();
                    writes.insert(index);
                }
                OpCode::ClearCapture => {
                    let group = instr
                        .cast::<ClearCaptureInstruction>()
                        .capture_group_index();
                    writes.extend([group * 2, group * 2 + 1]);
                }
                OpCode::Progress => {
                    let index = instr.cast::<ProgressInstruction>().progress_index();
                    writes.insert(self.first_progress + index);
                }
                OpCode::SetProgress => {
                    let index = instr.cast::<SetProgressInstruction>().progress_index();
                    writes.insert(self.first_progress + index);
                }
                OpCode::Loop => {
                    let index = instr.cast::<LoopInstruction>().loop_register_index();
                    writes.insert(self.first_loop + index);
                }
                OpCode::Backreference
                    if instr
                        .cast::<BackreferenceInstruction>()
                        .is_case_insensitive() =>
                {
                    return None;
                }
                OpCode::Lookaround => {
                    let instr = instr.cast::<LookaroundInstruction>();
                    let index = self.lookarounds.len();
                    self.lookarounds
                        .push(Lookaround { pc, writes: BTreeSet::new() });
                    let mode =
                        Mode { forward: instr.is_ahead(), accept: Accept::Lookaround(index) };
                    let body_writes = self.analyze(instr.body_branch(), mode)?;
                    writes.extend(&body_writes);
                    self.lookarounds[index].writes = body_writes;
                }
                _ => {}
            }
            worklist.extend(self.successors(pc));
        }
        Some(writes)
    }

    /// Decode an encoded set, which has a Latin1 bitset and, if flagged, a
    /// counted list of range boundaries.
    fn set_at(&self, base: *const u32, has_two_byte_ranges: bool, inverted: bool) -> Set {
        // Runs of set bits, which are sorted. A run may go on in the next word.
        let mut ranges: Vec<(u32, u32)> = vec![];
        for index in 0..8 {
            let mut word = unsafe { *base.add(index as usize) };
            let mut unit = index * 32;
            while word != 0 {
                let skipped = word.trailing_zeros();
                word >>= skipped;
                unit += skipped;
                let length = word.trailing_ones();
                match ranges.last_mut() {
                    Some(last) if last.1 + 1 == unit => last.1 += length,
                    _ => ranges.push((unit, unit + length - 1)),
                }
                word = word.checked_shr(length).unwrap_or(0);
                unit += length;
            }
        }
        if has_two_byte_ranges {
            let boundaries = unsafe {
                let count = *base.add(8) as usize;
                std::slice::from_raw_parts(base.add(9), count)
            };
            ranges.extend(boundaries.chunks(2).map(|range| (range[0], range[1] - 1)));
        }
        let set = Set::normalized(ranges, self.max_unit);
        if inverted {
            set.inverted(self.max_unit)
        } else {
            set
        }
    }

    /// The set of a single code unit bytecode, or None for other bytecodes.
    fn unit_set(&self, pc: u32) -> Option<Rc<Set>> {
        let instr = self.instruction(pc);
        if !matches!(
            instr.opcode(),
            OpCode::CodePointLiteral
                | OpCode::CodePointSet
                | OpCode::Wildcard
                | OpCode::WildcardNoNewline
        ) {
            return None;
        }
        if let Some(set) = self.sets.borrow().get(&pc) {
            return Some(set.clone());
        }
        let set = Rc::new(match instr.opcode() {
            OpCode::CodePointLiteral => {
                let unit = instr.cast::<CodePointLiteralInstruction>().code_point();
                Set::normalized(vec![(unit, unit)], self.max_unit)
            }
            OpCode::CodePointSet => {
                let set = instr
                    .cast::<CodePointSetInstruction>()
                    .set_data(self.constants);
                self.set_at(
                    set.encoded_base,
                    set.flags.has_two_byte_ranges(),
                    set.flags.is_inverted(),
                )
            }
            OpCode::Wildcard => Set::all(self.max_unit),
            _ => Set::newlines(self.max_unit).inverted(self.max_unit),
        });
        self.sets.borrow_mut().insert(pc, set.clone());
        Some(set)
    }

    fn greedy_set(&self, pc: u32) -> Rc<Set> {
        if let Some(set) = self.sets.borrow().get(&pc) {
            return set.clone();
        }
        let instr = self.instruction(pc).cast::<GreedyLoopInstruction>();
        let set = instr.set_data(self.constants);
        let set = Rc::new(self.set_at(
            set.encoded_base,
            set.flags.has_two_byte_ranges(),
            set.flags.is_inverted(),
        ));
        self.sets.borrow_mut().insert(pc, set.clone());
        set
    }

    /// Code units of a string literal, or None if it cannot occur.
    fn literal_units(&self, pc: u32) -> Option<Vec<u32>> {
        let instr = self.instruction(pc);
        match instr.opcode() {
            OpCode::OneByteStringLiteral => {
                let data = instr
                    .cast::<OneByteStringLiteralInstruction>()
                    .string_data(self.constants);
                Some(data.iter().map(|&unit| u32::from(unit)).collect())
            }
            _ if !self.two_byte => None,
            _ => {
                let data = instr
                    .cast::<TwoByteStringLiteralInstruction>()
                    .string_data(self.constants);
                Some(data.iter().map(|&unit| u32::from(unit)).collect())
            }
        }
    }

    fn first(&self, pc: u32, forward: bool) -> First {
        self.first_within(pc, forward, &mut 64)
    }

    /// `budget` limits the number of bytecodes visited.
    fn first_within(&self, pc: u32, forward: bool, budget: &mut u32) -> First {
        let anything = First { units: Set::all(self.max_unit), at_end: true };
        let nothing = Set(vec![]);
        if *budget == 0 {
            return anything;
        }
        *budget -= 1;
        if let Some(units) = self.unit_set(pc) {
            return First { units: (*units).clone(), at_end: false };
        }
        let instr = self.instruction(pc);
        let union = |a: First, b: First| First {
            units: a.units.union(&b.units, self.max_unit),
            at_end: a.at_end || b.at_end,
        };
        match instr.opcode() {
            OpCode::OneByteStringLiteral | OpCode::TwoByteStringLiteral => {
                let units = match self.literal_units(pc) {
                    None => nothing,
                    Some(units) if units.is_empty() => return anything,
                    Some(units) => {
                        let unit = if forward {
                            units[0]
                        } else {
                            units[units.len() - 1]
                        };
                        Set(vec![(unit, unit)])
                    }
                };
                First { units, at_end: false }
            }
            OpCode::GreedyLoop => {
                let rest = self.first_within(self.next_pc(pc), forward, budget);
                union(First { units: (*self.greedy_set(pc)).clone(), at_end: false }, rest)
            }
            OpCode::Fail => First { units: nothing, at_end: false },
            OpCode::AssertEnd if forward => First { units: nothing, at_end: true },
            OpCode::AssertStart if !forward => First { units: nothing, at_end: true },
            OpCode::AssertEndOrNewline if forward => {
                First { units: Set::newlines(self.max_unit), at_end: true }
            }
            OpCode::AssertStartOrNewline if !forward => {
                First { units: Set::newlines(self.max_unit), at_end: true }
            }
            OpCode::Accept | OpCode::Backreference => anything,
            // The rest consumes nothing.
            _ => self
                .successors(pc)
                .into_iter()
                .map(|pc| self.first_within(pc, forward, budget))
                .reduce(union)
                .unwrap_or(anything),
        }
    }

    fn new_handler(&mut self, handler: Handler) -> DynamicLabel {
        let label = self.ops.new_dynamic_label();
        self.handlers.push((handler, label));
        label
    }

    /// Handler that restores one register, shared by all its writes.
    fn register_handler(&mut self, register: u32) -> DynamicLabel {
        if let Some(&label) = self.register_handlers.get(&register) {
            return label;
        }
        let label = self.new_handler(Handler::RestoreRegister(register));
        self.register_handlers.insert(register, label);
        label
    }

    // Registers: RBX context, RSI input, RDI position, R12 length, R13 top of
    // the backtrack stack, R14 its limit, R15 registers, RBP fuel. Handlers
    // get the payload in R8.

    /// Push an entry with the payload in R8. Clobbers RAX.
    fn push(&mut self, handler: DynamicLabel) {
        let bail = self.bail;
        dynasm!(self.ops
            ; cmp r13, r14 ; jae =>bail
            ; lea rax, [=>handler]
            ; mov QWORD [r13], r8
            ; mov QWORD [r13+8], rax
            ; add r13, 16);
    }

    fn save_register(&mut self, register: u32) {
        let offset = register as i32 * 4;
        let handler = self.register_handler(register);
        dynasm!(self.ops ; mov r8d, DWORD [r15+offset]);
        self.push(handler);
    }

    /// Load the code unit at the position plus `delta` into EAX.
    fn load_unit(&mut self, delta: i32) {
        if self.two_byte {
            let delta = delta * 2;
            dynasm!(self.ops ; movzx eax, WORD [rsi+rdi*2+delta]);
        } else {
            dynasm!(self.ops ; movzx eax, BYTE [rsi+rdi+delta]);
        }
    }

    /// Load the current code unit, or jump if there is none.
    fn load_current(&mut self, forward: bool, at_end: DynamicLabel) {
        if forward {
            dynasm!(self.ops ; cmp rdi, r12 ; jae =>at_end);
            self.load_unit(0);
        } else {
            dynasm!(self.ops ; test rdi, rdi ; jz =>at_end);
            self.load_unit(-1);
        }
    }

    fn step(&mut self, forward: bool) {
        if forward {
            dynasm!(self.ops ; inc rdi);
        } else {
            dynasm!(self.ops ; dec rdi);
        }
    }

    /// Jump to `target` if the unit in EAX is in the set or, with `inside`
    /// false, if it is not. Clobbers RCX and R9.
    fn test_set(&mut self, set: &Set, inside: bool, target: DynamicLabel) -> Option<()> {
        let inverted = set.inverted(self.max_unit);
        // Both sets have the same edges. Test the one with fewer ranges.
        let (set, inside) = if inverted.0.len() < set.0.len() {
            (&inverted, !inside)
        } else {
            (set, inside)
        };
        match set.0.as_slice() {
            [] => {
                if !inside {
                    dynasm!(self.ops ; jmp =>target);
                }
            }
            &[(lo, hi)] if lo == hi => {
                dynasm!(self.ops ; cmp eax, lo as i32);
                if inside {
                    dynasm!(self.ops ; je =>target);
                } else {
                    dynasm!(self.ops ; jne =>target);
                }
            }
            &[(lo, hi)] => {
                dynasm!(self.ops ; lea ecx, [rax-(lo as i32)] ; cmp ecx, (hi - lo) as i32);
                if inside {
                    dynasm!(self.ops ; jbe =>target);
                } else {
                    dynasm!(self.ops ; ja =>target);
                }
            }
            ranges => {
                let done = self.ops.new_dynamic_label();
                let (yes, no) = if inside {
                    (target, done)
                } else {
                    (done, target)
                };
                if self.two_byte {
                    let wide: Vec<_> = ranges.iter().filter(|range| range.1 >= 256).collect();
                    if wide.len() > MAX_WIDE_RANGES {
                        return None;
                    }
                    let latin1 = self.ops.new_dynamic_label();
                    dynasm!(self.ops ; cmp eax, 256 ; jb =>latin1);
                    for &(lo, hi) in wide {
                        let lo = lo.max(256);
                        dynasm!(self.ops
                            ; lea ecx, [rax-(lo as i32)] ; cmp ecx, (hi - lo) as i32
                            ; jbe =>yes);
                    }
                    dynasm!(self.ops ; jmp =>no ; =>latin1);
                }
                let table = self.table(set);
                dynasm!(self.ops ; lea r9, [=>table] ; cmp BYTE [r9+rax], 0);
                if inside {
                    dynasm!(self.ops ; jne =>target);
                } else {
                    dynasm!(self.ops ; je =>target);
                }
                dynasm!(self.ops ; =>done);
            }
        }
        Some(())
    }

    /// Table with one byte for each Latin1 code unit.
    fn table(&mut self, set: &Set) -> DynamicLabel {
        if let Some((_, label)) = self.tables.iter().find(|(known, _)| known == set) {
            return *label;
        }
        let label = self.ops.new_dynamic_label();
        self.tables.push((set.clone(), label));
        label
    }

    /// Continue at a bytecode that may be earlier than the current one.
    fn jump(&mut self, from: u32, to: u32) {
        if to <= from {
            // Every cycle passes here or through `backtrack`.
            let ready = self.ops.new_dynamic_label();
            let refuel = self.refuel;
            dynasm!(self.ops ; test rbp, rbp ; jns =>ready ; call =>refuel ; =>ready);
        }
        let label = self.labels[&to];
        dynasm!(self.ops ; jmp =>label);
    }

    /// `search_for` is what a match can start with, to emit a search for it.
    fn emit(&mut self, search_for: Option<&First>) -> Option<()> {
        let pcs: Vec<u32> = self.modes.keys().copied().collect();
        let mut block_starts: BTreeSet<u32> = BTreeSet::new();
        for &pc in &pcs {
            let label = self.ops.new_dynamic_label();
            self.labels.insert(pc, label);
            let next = self.next_pc(pc);
            block_starts.extend(self.successors(pc).into_iter().filter(|&to| to != next));
            if matches!(
                self.instruction(pc).opcode(),
                OpCode::Lookaround | OpCode::Branch | OpCode::Loop | OpCode::GreedyLoop
            ) {
                block_starts.insert(next);
            }
        }
        block_starts.insert(0);
        block_starts.extend(self.lookarounds.iter().map(|lookaround| {
            self.instruction(lookaround.pc)
                .cast::<LookaroundInstruction>()
                .body_branch()
        }));

        let (backtrack, refuel) = (self.backtrack, self.refuel);
        let (bail, matched) = (self.bail, self.matched);
        let no_match = self.ops.new_dynamic_label();
        let exit = self.ops.new_dynamic_label();
        let input = std::mem::offset_of!(RegExpContext, input) as i32;
        let len = std::mem::offset_of!(RegExpContext, len) as i32;
        let registers = std::mem::offset_of!(RegExpContext, registers) as i32;
        let stack = std::mem::offset_of!(RegExpContext, stack) as i32;
        let stack_limit = std::mem::offset_of!(RegExpContext, stack_limit) as i32;
        let fuel = std::mem::offset_of!(RegExpContext, fuel) as i32;
        let refuel_fn = std::mem::offset_of!(RegExpContext, refuel) as i32;
        dynasm!(self.ops
            ; sub rsp, 104
            ; mov QWORD [rsp+32], rbx ; mov QWORD [rsp+40], rsi
            ; mov QWORD [rsp+48], rdi ; mov QWORD [rsp+56], rbp
            ; mov QWORD [rsp+64], r12 ; mov QWORD [rsp+72], r13
            ; mov QWORD [rsp+80], r14 ; mov QWORD [rsp+88], r15
            ; mov rbx, rcx
            ; mov rdi, rdx
            ; mov rsi, QWORD [rbx+input]
            ; mov r12, QWORD [rbx+len]
            ; mov r15, QWORD [rbx+registers]
            ; mov r13, QWORD [rbx+stack]
            ; mov r14, QWORD [rbx+stack_limit]
            ; mov rbp, QWORD [rbx+fuel]);
        // The start position doubles as capture point 0.
        let failed_here = self.ops.new_dynamic_label();
        let try_here = self.ops.new_dynamic_label();
        if let Some(first) = search_for {
            let search = std::mem::offset_of!(RegExpContext, search) as i32;
            let scan = self.ops.new_dynamic_label();
            let next = self.ops.new_dynamic_label();
            dynasm!(self.ops
                ; cmp QWORD [rbx+search], 0 ; je =>try_here
                ; jmp =>scan
                ; =>failed_here
                ; cmp QWORD [rbx+search], 0 ; je =>no_match
                ; mov edi, DWORD [r15]
                ; cmp rdi, r12 ; jae =>no_match
                ; =>next
                ; inc rdi
                ; =>scan);
            let at_end = if first.at_end { try_here } else { no_match };
            self.load_current(true, at_end);
            self.test_set(&first.units, false, next)?;
        } else {
            dynasm!(self.ops ; jmp =>try_here ; =>failed_here ; jmp =>no_match);
        }
        dynasm!(self.ops ; =>try_here ; mov DWORD [r15], edi);
        self.push(failed_here);

        for (index, &pc) in pcs.iter().enumerate() {
            let label = self.labels[&pc];
            dynasm!(self.ops ; =>label);
            if block_starts.contains(&pc) {
                // Charge the block up front. This can count too much, never
                // too little.
                let count = pcs[index + 1..]
                    .iter()
                    .take_while(|pc| !block_starts.contains(*pc))
                    .count() as i32
                    + 1;
                dynasm!(self.ops ; sub rbp, count);
            }
            self.emit_instruction(pc)?;
            // Execution continues at the next bytecode, which is emitted next
            // unless it is unreachable.
            if self.successors(pc) == [self.next_pc(pc)] {
                debug_assert_eq!(pcs.get(index + 1), Some(&self.next_pc(pc)));
            }
            if self.ops.offset().0 > (1 << 18) {
                return None;
            }
        }

        let ready = self.ops.new_dynamic_label();
        dynasm!(self.ops
            ; .align 16
            ; =>backtrack
            ; test rbp, rbp ; jns =>ready ; call =>refuel
            ; =>ready
            ; sub r13, 16
            ; mov r8, QWORD [r13]
            ; jmp QWORD [r13+8]
            // Called with RSP a multiple of 16.
            ; =>refuel
            ; sub rsp, 40
            ; mov QWORD [rbx+fuel], rbp
            ; mov rcx, rbx
            ; call QWORD [rbx+refuel_fn]
            ; mov rbp, QWORD [rbx+fuel]
            ; add rsp, 40
            ; test eax, eax ; jz >stopped
            ; ret
            ; stopped:
            ; add rsp, 8
            ; =>bail
            ; mov eax, BAIL as i32 ; jmp =>exit
            ; =>no_match
            ; mov eax, NO_MATCH as i32 ; jmp =>exit
            ; =>matched
            ; mov DWORD [r15+4], edi
            ; mov eax, MATCH as i32
            ; =>exit
            ; mov QWORD [rbx+fuel], rbp
            ; mov rbx, QWORD [rsp+32] ; mov rsi, QWORD [rsp+40]
            ; mov rdi, QWORD [rsp+48] ; mov rbp, QWORD [rsp+56]
            ; mov r12, QWORD [rsp+64] ; mov r13, QWORD [rsp+72]
            ; mov r14, QWORD [rsp+80] ; mov r15, QWORD [rsp+88]
            ; add rsp, 104
            ; ret);
        while let Some((handler, label)) = self.handlers.pop() {
            dynasm!(self.ops ; =>label);
            self.emit_handler(handler)?;
        }
        for (set, label) in std::mem::take(&mut self.tables) {
            dynasm!(self.ops ; =>label);
            let bytes: Vec<u8> = (0..256).map(|unit| u8::from(set.contains(unit))).collect();
            self.ops.extend(&bytes);
        }
        Some(())
    }

    fn emit_handler(&mut self, handler: Handler) -> Option<()> {
        let backtrack = self.backtrack;
        match handler {
            Handler::Resume(pc) => {
                let label = self.labels[&pc];
                dynasm!(self.ops ; mov edi, r8d ; jmp =>label);
            }
            Handler::RestoreRegister(register) => {
                let offset = register as i32 * 4;
                dynasm!(self.ops ; mov DWORD [r15+offset], r8d ; jmp =>backtrack);
            }
            Handler::RestorePair(register) => {
                let offset = register as i32 * 4;
                dynasm!(self.ops ; mov QWORD [r15+offset], r8 ; jmp =>backtrack);
            }
            Handler::GreedyLoop(pc) => {
                // Payload: position in the low half, start in the high half.
                let forward = self.modes[&pc].forward;
                let next = self.next_pc(pc);
                let first = self.first(next, forward);
                let retry = self.ops.new_dynamic_label();
                let resume = self.labels[&next];
                dynasm!(self.ops
                    ; mov edi, r8d
                    ; shr r8, 32
                    ; =>retry
                    ; cmp edi, r8d ; je =>backtrack);
                self.step(!forward);
                // Skip positions from which the rest cannot match. There is a
                // code unit here, the one just given back.
                if first.units != Set::all(self.max_unit) {
                    self.load_unit(if forward { 0 } else { -1 });
                    self.test_set(&first.units, false, retry)?;
                }
                dynasm!(self.ops
                    ; cmp edi, r8d ; je =>resume
                    // The entry is still in place above the top.
                    ; mov DWORD [r13], edi
                    ; add r13, 16
                    ; jmp =>resume);
            }
            Handler::LookaroundFailed(index) => {
                let pc = self.lookarounds[index].pc;
                if self
                    .instruction(pc)
                    .cast::<LookaroundInstruction>()
                    .is_positive()
                {
                    dynasm!(self.ops ; jmp =>backtrack);
                } else {
                    let next = self.labels[&self.next_pc(pc)];
                    dynasm!(self.ops ; mov edi, r8d ; jmp =>next);
                }
            }
        }
        Some(())
    }

    fn emit_instruction(&mut self, pc: u32) -> Option<()> {
        let instr = self.instruction(pc);
        let mode = self.modes[&pc];
        let forward = mode.forward;
        let backtrack = self.backtrack;
        if let Some(set) = self.unit_set(pc) {
            self.load_current(forward, backtrack);
            self.test_set(&set, false, backtrack)?;
            self.step(forward);
            return Some(());
        }
        match instr.opcode() {
            OpCode::Accept => match mode.accept {
                Accept::Match => {
                    let matched = self.matched;
                    dynasm!(self.ops ; jmp =>matched);
                }
                Accept::Lookaround(index) => {
                    // Drop what the body pushed. Its register writes stay, and
                    // the entries below undo them if needed.
                    let offset = (self.first_lookaround as i32 + index as i32) * 4;
                    let pc = self.lookarounds[index].pc;
                    dynasm!(self.ops
                        ; mov eax, r13d ; sub eax, DWORD [r15+offset] ; sub r13, rax);
                    if self
                        .instruction(pc)
                        .cast::<LookaroundInstruction>()
                        .is_positive()
                    {
                        let next = self.labels[&self.next_pc(pc)];
                        dynasm!(self.ops
                            ; sub r13, 16 ; mov edi, DWORD [r13] ; jmp =>next);
                    } else {
                        dynasm!(self.ops ; sub r13, 16 ; jmp =>backtrack);
                    }
                }
            },
            OpCode::Fail => dynasm!(self.ops ; jmp =>backtrack),
            OpCode::OneByteStringLiteral | OpCode::TwoByteStringLiteral => {
                match self.literal_units(pc) {
                    None => dynasm!(self.ops ; jmp =>backtrack),
                    Some(units) if units.len() > MAX_STRING_LITERAL => return None,
                    Some(units) => self.emit_literal(&units, forward),
                }
            }
            OpCode::GreedyLoop => {
                let set = self.greedy_set(pc);
                let next = self.first(self.next_pc(pc), forward);
                // Giving back an iteration leaves a code unit of the set as the
                // current one, so the rest cannot match if it needs another.
                let can_give_back = !set.is_disjoint(&next.units);
                let head = self.ops.new_dynamic_label();
                let done = self.ops.new_dynamic_label();
                dynasm!(self.ops ; mov r10d, edi);
                if *set == Set::all(self.max_unit) {
                    if forward {
                        dynasm!(self.ops ; mov rdi, r12);
                    } else {
                        dynasm!(self.ops ; xor edi, edi);
                    }
                } else {
                    dynasm!(self.ops ; =>head);
                    self.load_current(forward, done);
                    self.test_set(&set, false, done)?;
                    self.step(forward);
                    dynasm!(self.ops ; jmp =>head ; =>done);
                }
                if can_give_back {
                    let handler = self.new_handler(Handler::GreedyLoop(pc));
                    let skip = self.ops.new_dynamic_label();
                    dynasm!(self.ops
                        ; cmp edi, r10d ; je =>skip
                        ; mov r8, r10 ; shl r8, 32 ; or r8, rdi);
                    self.push(handler);
                    dynasm!(self.ops ; =>skip);
                }
            }
            OpCode::Jump => self.jump(pc, instr.cast::<JumpInstruction>().target()),
            OpCode::Branch => {
                let instr = instr.cast::<BranchInstruction>();
                let (first_pc, second_pc) = (instr.first_branch(), instr.second_branch());
                let first = self.first(first_pc, forward);
                let second = self.first(second_pc, forward);
                let all = Set::all(self.max_unit);
                // Decide from the current code unit where possible: an
                // alternative that cannot start here needs no entry.
                if first.units != all || second.units != all {
                    let only_first = self.ops.new_dynamic_label();
                    let only_second = self.ops.new_dynamic_label();
                    let both = self.ops.new_dynamic_label();
                    let at_end = match (first.at_end, second.at_end) {
                        (true, true) => both,
                        (true, false) => only_first,
                        (false, true) => only_second,
                        (false, false) => backtrack,
                    };
                    self.load_current(forward, at_end);
                    if first.units != all {
                        self.test_set(&first.units, false, only_second)?;
                    }
                    if second.units != all {
                        self.test_set(&second.units, false, only_first)?;
                    }
                    dynasm!(self.ops ; jmp =>both ; =>only_first);
                    self.jump(pc, first_pc);
                    dynasm!(self.ops ; =>only_second);
                    self.jump(pc, second_pc);
                    dynasm!(self.ops ; =>both);
                }
                let handler = self.new_handler(Handler::Resume(second_pc));
                dynasm!(self.ops ; mov r8d, edi);
                self.push(handler);
                self.jump(pc, first_pc);
            }
            OpCode::MarkCapturePoint => {
                let index = instr
                    .cast::<MarkCapturePointInstruction>()
                    .capture_point_index();
                let offset = index as i32 * 4;
                self.save_register(index);
                dynasm!(self.ops ; mov DWORD [r15+offset], edi);
            }
            OpCode::ClearCapture => {
                let group = instr
                    .cast::<ClearCaptureInstruction>()
                    .capture_group_index();
                let offset = group as i32 * 8;
                let handler = self.new_handler(Handler::RestorePair(group * 2));
                dynasm!(self.ops ; mov r8, QWORD [r15+offset]);
                self.push(handler);
                dynasm!(self.ops ; mov QWORD [r15+offset], EMPTY);
            }
            OpCode::Progress => {
                let index = instr.cast::<ProgressInstruction>().progress_index();
                let register = self.first_progress + index;
                let offset = register as i32 * 4;
                dynasm!(self.ops ; cmp DWORD [r15+offset], edi ; je =>backtrack);
                self.save_register(register);
                dynasm!(self.ops ; mov DWORD [r15+offset], edi);
            }
            OpCode::SetProgress => {
                let index = instr.cast::<SetProgressInstruction>().progress_index();
                let register = self.first_progress + index;
                let offset = register as i32 * 4;
                self.save_register(register);
                dynasm!(self.ops ; mov DWORD [r15+offset], edi);
            }
            OpCode::Loop => {
                let instr = instr.cast::<LoopInstruction>();
                let register = self.first_loop + instr.loop_register_index();
                let offset = register as i32 * 4;
                let max = instr.loop_max_value() as i32;
                let finished = self.ops.new_dynamic_label();
                self.save_register(register);
                let next = self.labels[&self.next_pc(pc)];
                dynasm!(self.ops
                    ; cmp r8d, max ; jae =>finished
                    ; inc r8d ; mov DWORD [r15+offset], r8d
                    ; jmp =>next
                    ; =>finished
                    ; mov DWORD [r15+offset], 0);
                self.jump(pc, instr.end_branch());
            }
            OpCode::AssertStart => dynasm!(self.ops ; test rdi, rdi ; jnz =>backtrack),
            OpCode::AssertEnd => dynasm!(self.ops ; cmp rdi, r12 ; jne =>backtrack),
            OpCode::AssertStartOrNewline => {
                let done = self.ops.new_dynamic_label();
                self.load_current(false, done);
                self.test_set(&Set::newlines(self.max_unit), false, backtrack)?;
                dynasm!(self.ops ; =>done);
            }
            OpCode::AssertEndOrNewline => {
                let done = self.ops.new_dynamic_label();
                self.load_current(true, done);
                self.test_set(&Set::newlines(self.max_unit), false, backtrack)?;
                dynasm!(self.ops ; =>done);
            }
            OpCode::AssertWordBoundary => {
                let instr = instr.cast::<AssertWordBoundaryInstruction>();
                let data = instr.set_data(self.constants);
                let set = self.set_at(data.encoded_base, data.flags.has_two_byte_ranges(), false);
                dynasm!(self.ops ; xor r10d, r10d ; xor r11d, r11d);
                for forward in [false, true] {
                    let not_word = self.ops.new_dynamic_label();
                    self.load_current(forward, not_word);
                    self.test_set(&set, false, not_word)?;
                    if forward {
                        dynasm!(self.ops ; inc r11d);
                    } else {
                        dynasm!(self.ops ; inc r10d);
                    }
                    dynasm!(self.ops ; =>not_word);
                }
                dynasm!(self.ops ; cmp r10d, r11d);
                if instr.is_negated() {
                    dynasm!(self.ops ; jne =>backtrack);
                } else {
                    dynasm!(self.ops ; je =>backtrack);
                }
            }
            OpCode::Backreference => {
                let group = instr
                    .cast::<BackreferenceInstruction>()
                    .capture_group_index();
                self.emit_backreference(group, forward);
            }
            OpCode::Lookaround => {
                let index = self
                    .lookarounds
                    .iter()
                    .position(|lookaround| lookaround.pc == pc)
                    .expect("analyzed");
                for register in self.lookarounds[index].writes.clone() {
                    self.save_register(register);
                }
                let handler = self.new_handler(Handler::LookaroundFailed(index));
                let offset = (self.first_lookaround as i32 + index as i32) * 4;
                dynasm!(self.ops ; mov r8d, edi);
                self.push(handler);
                dynasm!(self.ops ; mov DWORD [r15+offset], r13d);
                self.jump(pc, instr.cast::<LookaroundInstruction>().body_branch());
            }
            OpCode::CodePointLiteral
            | OpCode::CodePointSet
            | OpCode::Wildcard
            | OpCode::WildcardNoNewline => unreachable!("handled as a set"),
        }
        Some(())
    }

    fn emit_literal(&mut self, units: &[u32], forward: bool) {
        let backtrack = self.backtrack;
        let count = units.len() as i32;
        if forward {
            dynasm!(self.ops ; lea rax, [rdi+count] ; cmp rax, r12 ; ja =>backtrack);
        } else {
            dynasm!(self.ops ; cmp rdi, count ; jb =>backtrack ; sub rdi, count);
        }
        let bytes: Vec<u8> = if self.two_byte {
            units
                .iter()
                .flat_map(|&unit| (unit as u16).to_le_bytes())
                .collect()
        } else {
            units.iter().map(|&unit| unit as u8).collect()
        };
        if self.two_byte {
            dynasm!(self.ops ; lea r9, [rsi+rdi*2]);
        } else {
            dynasm!(self.ops ; lea r9, [rsi+rdi]);
        }
        let mut offset = 0;
        while offset < bytes.len() {
            let rest = &bytes[offset..];
            let at = offset as i32;
            offset += match *rest {
                [a, b, c, d, ..] => {
                    dynasm!(self.ops ; cmp DWORD [r9+at], i32::from_le_bytes([a, b, c, d]));
                    4
                }
                [a, b, ..] => {
                    dynasm!(self.ops ; cmp WORD [r9+at], i16::from_le_bytes([a, b]));
                    2
                }
                _ => {
                    dynasm!(self.ops ; cmp BYTE [r9+at], rest[0] as i8);
                    1
                }
            };
            dynasm!(self.ops ; jne =>backtrack);
        }
        if forward {
            dynasm!(self.ops ; add rdi, count);
        }
    }

    /// Match the text of a group. A group without a match matches nothing.
    fn emit_backreference(&mut self, group: u32, forward: bool) {
        let backtrack = self.backtrack;
        let offset = group as i32 * 8;
        dynasm!(self.ops
            ; mov r8d, DWORD [r15+offset] ; mov r9d, DWORD [r15+offset+4]
            ; cmp r8d, EMPTY ; je >done
            ; cmp r9d, EMPTY ; je >done
            // Length in R9, both starts in R8 and R10.
            ; sub r9, r8 ; jbe >done);
        if forward {
            dynasm!(self.ops
                ; mov r10, rdi
                ; lea rax, [rdi+r9] ; cmp rax, r12 ; ja =>backtrack
                ; mov rdi, rax);
        } else {
            dynasm!(self.ops
                ; cmp rdi, r9 ; jb =>backtrack
                ; sub rdi, r9
                ; mov r10, rdi);
        }
        dynasm!(self.ops ; next:);
        if self.two_byte {
            dynasm!(self.ops
                ; movzx eax, WORD [rsi+r8*2] ; cmp ax, WORD [rsi+r10*2]);
        } else {
            dynasm!(self.ops
                ; movzx eax, BYTE [rsi+r8] ; cmp al, BYTE [rsi+r10]);
        }
        dynasm!(self.ops
            ; jne =>backtrack
            ; inc r8 ; inc r10 ; dec r9 ; jnz <next
            ; done:);
    }
}
