//! Runs RegExps with native code. The matching itself is in
//! `jit/x64/regexp.rs`. This module decides when to compile, finds the start
//! positions to try, and falls back to the interpreter's matcher.

use std::{collections::HashMap, rc::Rc};

use rustc_hash::FxHashMap;

use super::super::super::jit::{
    BAIL, MATCH, RegExpCode, RegExpContext, RegExpEntry, compile_regexp,
};
use crate::{
    common::{string::StringWidth, unicode::is_newline},
    parser::lexer_stream::{HeapOneByteLexerStream, HeapTwoByteCodeUnitLexerStream},
    runtime::{
        Context, HeapPtr,
        execution_control::ExecutionControl,
        regexp::{
            compiled_regexp::CompiledRegExp,
            lexer_stream::RegExpLexerStream,
            match_start_filter::MatchStartKind,
            matcher::{Capture, Match, MatchSearch},
        },
        string_value::FlatString,
    },
};

/// Work, in matches plus input length / 64, before a pattern is compiled.
const COMPILE_THRESHOLD: u32 = 40;
/// Patterns remembered. All are dropped when there are more.
const MAX_PROGRAMS: usize = 128;
/// Same limit as the interpreter's backtrack stack, in bytes.
const STACK_BYTES: usize = 4 << 20;
/// Bytecodes between checks for a stop request, as in the interpreter.
const FUEL_SLICE: i64 = 1 << 16;

enum Tier {
    Counting(u32),
    Unsupported,
    Native(Rc<RegExpCode>),
}

struct Program {
    /// By string width.
    tiers: [Tier; 2],
}

#[derive(Default)]
pub(in crate::runtime::bytecode::vm) struct Programs {
    programs: Vec<Program>,
    /// Bytecode and constants to program index. Survives a GC.
    by_content: HashMap<Box<[u8]>, usize>,
    /// Address of a CompiledRegExp to program index. Cleared by a GC.
    by_address: FxHashMap<usize, usize>,
    last: Option<(usize, usize)>,
    registers: Vec<u32>,
    stack: Vec<u64>,
}

impl Programs {
    pub(in crate::runtime::bytecode::vm) fn forget_addresses(&mut self) {
        self.by_address.clear();
        self.last = None;
    }

    fn index_of(&mut self, regexp: HeapPtr<CompiledRegExp>) -> usize {
        let address = regexp.as_ptr().addr();
        if let Some((known, index)) = self.last
            && known == address
        {
            return index;
        }
        let index = match self.by_address.get(&address) {
            Some(&index) => index,
            None => self.index_by_content(regexp),
        };
        self.last = Some((address, index));
        index
    }

    fn index_by_content(&mut self, regexp: HeapPtr<CompiledRegExp>) -> usize {
        // Everything that the generated code depends on.
        let instructions = regexp.instructions_as_slice();
        let mut key = vec![
            u8::from(regexp.flags.has_any_unicode_flag()),
            u8::from(regexp.has_duplicate_named_capture_groups),
        ];
        for count in [
            instructions.len() as u32,
            regexp.num_capture_groups,
            regexp.num_progress_points,
            regexp.num_loop_registers,
        ] {
            key.extend(count.to_ne_bytes());
        }
        key.extend(instructions.iter().flat_map(|word| word.to_ne_bytes()));
        key.extend(regexp.constants_as_slice());
        if self.programs.len() >= MAX_PROGRAMS && !self.by_content.contains_key(key.as_slice()) {
            self.programs.clear();
            self.by_content.clear();
            self.by_address.clear();
        }
        let programs = &mut self.programs;
        let index = *self
            .by_content
            .entry(key.into_boxed_slice())
            .or_insert_with(|| {
                programs.push(Program { tiers: [Tier::Counting(0), Tier::Counting(0)] });
                programs.len() - 1
            });
        self.by_address.insert(regexp.as_ptr().addr(), index);
        index
    }

    /// Native code for the pattern, once it has done enough work.
    fn code(
        &mut self,
        regexp: HeapPtr<CompiledRegExp>,
        two_byte: bool,
        remaining: usize,
    ) -> Option<Rc<RegExpCode>> {
        let index = self.index_of(regexp);
        let tier = &mut self.programs[index].tiers[usize::from(two_byte)];
        if let Tier::Counting(work) = tier {
            *work = work.saturating_add(1 + (remaining / 64) as u32);
            if *work < COMPILE_THRESHOLD {
                return None;
            }
            *tier = match compile_regexp(regexp, two_byte) {
                Some(code) => Tier::Native(Rc::new(code)),
                None => Tier::Unsupported,
            };
        }
        match tier {
            Tier::Native(code) => Some(code.clone()),
            _ => None,
        }
    }
}

/// The context passed to generated code, followed by what `refuel` needs.
#[repr(C)]
struct Execution {
    context: RegExpContext,
    /// Bytecodes allowed after the current slice.
    remaining: i64,
    control: *const ExecutionControl,
}

unsafe extern "win64" fn refuel(context: *mut RegExpContext) -> u32 {
    let execution = unsafe { &mut *context.cast::<Execution>() };
    if unsafe { &*execution.control }.check(0).is_err() {
        return 0;
    }
    let slice = execution.remaining.min(FUEL_SLICE);
    execution.remaining -= slice;
    execution.context.fuel += slice;
    u32::from(execution.context.fuel >= 0)
}

enum Outcome {
    Match,
    NoMatch,
    /// Run the interpreter's matcher instead.
    Bail,
}

struct Searcher<T> {
    lexer: T,
    regexp: HeapPtr<CompiledRegExp>,
    execution: Execution,
    entry: RegExpEntry,
    can_search: bool,
}

impl<T: RegExpLexerStream> Searcher<T> {
    /// Try the current position, and with `search` set the later ones. None is
    /// no match.
    fn try_here(&mut self) -> Option<Outcome> {
        let status = unsafe { (self.entry)(&mut self.execution.context, self.lexer.pos()) };
        // Checks are at jumps, so the last few bytecodes may be over budget.
        if status == BAIL || self.execution.context.fuel + self.execution.remaining < 0 {
            Some(Outcome::Bail)
        } else if status == MATCH {
            Some(Outcome::Match)
        } else {
            None
        }
    }

    /// `MatchEngine::run`, with native code for the match at one position.
    /// Failing at a position leaves all registers as they were.
    fn run(&mut self, search: MatchSearch) -> Outcome {
        let regexp = self.regexp;
        let filter = regexp.match_start_filter();
        let literal = regexp.required_literal_filter();
        let kind = filter.kind();

        if search == MatchSearch::Leftmost
            && matches!(kind, MatchStartKind::CodePoints | MatchStartKind::Unknown)
            && !literal.is_empty()
            && literal.has_bounded_offset()
            && let Some(mut searcher) = self.lexer.required_literal_searcher(literal)
        {
            while self.lexer.has_current() {
                let pos = self.lexer.pos();
                let Some(literal_pos) = self
                    .lexer
                    .find_required_literal(&mut searcher, pos + literal.min_offset())
                else {
                    return Outcome::NoMatch;
                };
                if literal_pos > pos + literal.max_offset() {
                    self.lexer
                        .advance_n(literal_pos - literal.max_offset() - pos);
                    continue;
                }
                if kind == MatchStartKind::CodePoints {
                    if !self.lexer.scan_to_code_point_in_filter(filter) {
                        return Outcome::NoMatch;
                    }
                    if self.lexer.pos() != pos {
                        continue;
                    }
                }
                if let Some(outcome) = self.try_here() {
                    return outcome;
                }
                self.lexer.advance_code_point();
            }
            return Outcome::NoMatch;
        }

        let only_here = search == MatchSearch::StartOnly || kind == MatchStartKind::InputStart;
        let may_match = if only_here {
            self.lexer
                .may_match_required_literal_at_current_pos(literal)
        } else {
            self.lexer.matches_required_literal_anywhere(literal)
        };
        if !may_match {
            return Outcome::NoMatch;
        }
        if only_here {
            return self.try_here().unwrap_or(Outcome::NoMatch);
        }
        if self.can_search && kind != MatchStartKind::Line {
            self.execution.context.search = 1;
            return self.try_here().unwrap_or(Outcome::NoMatch);
        }
        match kind {
            MatchStartKind::CodePoints => {
                while self.lexer.scan_to_code_point_in_filter(filter) {
                    if let Some(outcome) = self.try_here() {
                        return outcome;
                    }
                    self.lexer.advance_code_point();
                }
            }
            MatchStartKind::Line => {
                let at_line_start =
                    self.lexer.is_start() || is_newline(self.lexer.peek_prev_code_point());
                if !at_line_start && !self.lexer.scan_past_line_terminator() {
                    return Outcome::NoMatch;
                }
                loop {
                    if let Some(outcome) = self.try_here() {
                        return outcome;
                    }
                    if !self.lexer.scan_past_line_terminator() {
                        break;
                    }
                }
            }
            MatchStartKind::Unknown | MatchStartKind::InputStart => loop {
                if let Some(outcome) = self.try_here() {
                    return outcome;
                }
                if !self.lexer.has_current() {
                    break;
                }
                self.lexer.advance_code_point();
            },
        }
        Outcome::NoMatch
    }
}

fn run_native(
    mut cx: Context,
    code: &RegExpCode,
    regexp: HeapPtr<CompiledRegExp>,
    mut lexer: impl RegExpLexerStream,
    input: *const u8,
    start: u32,
    search: MatchSearch,
) -> Option<Option<Match>> {
    lexer.advance_n(start as usize);
    let len = lexer.len();
    let max_steps = i64::try_from(cx.options.max_regex_steps).unwrap_or(i64::MAX / 2);
    let vm = cx.vm();
    let control: *const ExecutionControl = vm.control();
    let programs = &mut vm.jit.regexp_programs;
    let num_captures = (regexp.num_capture_groups as usize + 1) * 2;
    let first_loop = num_captures + regexp.num_progress_points as usize;
    programs.registers.clear();
    programs.registers.resize(first_loop, u32::MAX);
    programs.registers.resize(code.num_registers, 0);
    if programs.stack.capacity() == 0 {
        // Reserves address space. Pages are only used when written.
        programs.stack.reserve_exact(STACK_BYTES / 8);
    }
    let stack = programs.stack.as_mut_ptr();
    let slice = max_steps.min(FUEL_SLICE);
    let mut searcher = Searcher {
        lexer,
        regexp,
        execution: Execution {
            context: RegExpContext {
                input,
                len,
                registers: programs.registers.as_mut_ptr(),
                stack,
                // An entry is two words.
                stack_limit: unsafe { stack.add(STACK_BYTES / 8 - 2) },
                fuel: slice,
                search: 0,
                refuel,
            },
            remaining: max_steps - slice,
            control,
        },
        can_search: code.can_search,
        entry: unsafe { std::mem::transmute::<*const u8, RegExpEntry>(code.code.stub_entry()) },
    };
    match searcher.run(search) {
        Outcome::Bail => None,
        Outcome::NoMatch => Some(None),
        Outcome::Match => {
            let captures = &programs.registers[..num_captures];
            let capture_groups = captures
                .as_chunks::<2>()
                .0
                .iter()
                .map(|bounds| {
                    (bounds[0] != u32::MAX && bounds[1] != u32::MAX)
                        .then(|| Capture { start: bounds[0], end: bounds[1] })
                })
                .collect();
            Some(Some(Match { capture_groups }))
        }
    }
}

/// Match with native code where there is some. None is to use the
/// interpreter's matcher.
pub(super) fn try_run(
    cx: Context,
    regexp: HeapPtr<CompiledRegExp>,
    text: HeapPtr<FlatString>,
    offset: u32,
    len: u32,
    start: u32,
    search: MatchSearch,
) -> Option<Option<Match>> {
    // The input is the contiguous range [offset, offset + len) of
    // the parent storage: a sliced string matches over its slice,
    // not the whole parent. Captures stay relative to the slice.
    let two_byte = text.width() == StringWidth::TwoByte;
    let remaining = len.saturating_sub(start) as usize;
    let mut vm_cx = cx;
    let code = vm_cx
        .vm()
        .jit
        .regexp_programs
        .code(regexp, two_byte, remaining)?;
    let range = offset as usize..(offset + len) as usize;
    if two_byte {
        let units = &text.as_two_byte_slice()[range];
        let lexer = HeapTwoByteCodeUnitLexerStream::new(units, None);
        run_native(cx, &code, regexp, lexer, units.as_ptr().cast(), start, search)
    } else {
        let units = &text.as_one_byte_slice()[range];
        let lexer = HeapOneByteLexerStream::new(units);
        run_native(cx, &code, regexp, lexer, units.as_ptr(), start, search)
    }
}
