//! Calls between compiled functions that never leave native code.
//!
//! The generated stub (see `jit/x64/chain.rs`) looks the callee up in a table
//! indexed by its function, pushes an ordinary VM frame and jumps to the
//! callee's body. The frame is complete before the callee runs, so the
//! collector, exceptions, stack traces and a later exit to the interpreter see
//! the same stack as after an interpreted call.

use super::*;

pub(in crate::runtime::bytecode) const CHAIN_SLOTS: usize = 4096;

/// Nested chained calls in all native segments of the VM together. Each takes 80
/// bytes of native stack.
const MAX_CHAIN_DEPTH: u32 = 1024;

/// A chained callee that leaves native code this often, and in more than one of
/// `CALLS_PER_EXIT` calls, is no longer entered: each exit abandons every caller
/// in the chain.
const MIN_CHAIN_EXITS: u32 = 64;
const CALLS_PER_EXIT: u32 = 16;

/// The receiver is passed on without conversion.
pub(in crate::runtime::bytecode) const CHAIN_STRICT: u16 = 1;
/// The callee is small enough to inline. A site that has not settled whether to
/// do so must miss, because only the call helper records inline plans.
pub(in crate::runtime::bytecode) const CHAIN_INLINABLE: u16 = 2;
/// `Function.prototype.call`, whose receiver is the function to enter. Only the
/// function and the flags of such an entry are set.
pub(in crate::runtime::bytecode) const CHAIN_CALL: u16 = 4;
/// The same for `Function.prototype.apply`.
pub(in crate::runtime::bytecode) const CHAIN_APPLY: u16 = 8;

/// What the generated stub needs to know to call a compiled function. All
/// addresses are raw, so the table is cleared along with the code cache before
/// every collection.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(in crate::runtime::bytecode) struct ChainEntry {
    pub(in crate::runtime::bytecode) function: usize,
    pub(in crate::runtime::bytecode) target: usize,
    pub(in crate::runtime::bytecode) bytecode: usize,
    pub(in crate::runtime::bytecode) constant_table: usize,
    pub(in crate::runtime::bytecode) caches: usize,
    /// Receiver of a sloppy function that is called with a nullish one.
    pub(in crate::runtime::bytecode) global_object: u64,
    pub(in crate::runtime::bytecode) code_id: u32,
    pub(in crate::runtime::bytecode) num_registers: u32,
    pub(in crate::runtime::bytecode) num_parameters: u16,
    pub(in crate::runtime::bytecode) flags: u16,
    pub(in crate::runtime::bytecode) calls: u32,
}

const _: () = assert!(std::mem::size_of::<ChainEntry>() == 64);

pub(in crate::runtime::bytecode) struct ChainState {
    /// Empty unless the JIT is enabled.
    table: Box<[ChainEntry]>,
    /// Lowest address of a VM stack slot that a call may use.
    stack_limit: usize,
    /// Calls of functions that are no longer in the table.
    past_calls: u64,
    /// Exits per function while it was running as a chained callee. None if the
    /// function must not be entered again.
    exits: rustc_hash::FxHashMap<usize, Option<u32>>,
    /// Distance from a function to its inline bytecode, once one is published.
    bytecode_offset: usize,
    /// The innermost native segment, or null. It lives in a frame of `try_jit`.
    segment: *mut JitHelperResult,
}

macro_rules! offsets {
    ($($name:ident: $first:ident $(. $rest:ident)*;)*) => {
        $(pub(in crate::runtime::bytecode) fn $name() -> i32 {
            std::mem::offset_of!(VM, $first $(. $rest)*) as i32
        })*
    };
}
offsets! {
    fp_offset: fp;
    sp_offset: sp;
    published_pc_offset: published_pc;
    table_offset: jit.chain.table;
    stack_limit_offset: jit.chain.stack_limit;
}

pub(in crate::runtime::bytecode) fn depth_offset() -> i32 {
    std::mem::offset_of!(JitHelperResult, chain_depth) as i32
}

pub(in crate::runtime::bytecode) fn limit_offset() -> i32 {
    std::mem::offset_of!(JitHelperResult, chain_limit) as i32
}

pub(in crate::runtime::bytecode) fn code_id_offset() -> i32 {
    std::mem::offset_of!(JitHelperResult, code_id) as i32
}

// All fields are integers.
unsafe impl super::super::jit_state::ZeroDefault for ChainEntry {}

impl ChainState {
    pub(in crate::runtime::bytecode) fn new(enabled: bool) -> Self {
        Self {
            table: super::super::jit_state::zeroed_table(if enabled { CHAIN_SLOTS } else { 0 }),
            stack_limit: 0,
            past_calls: 0,
            exits: Default::default(),
            bytecode_offset: 0,
            segment: std::ptr::null_mut(),
        }
    }

    #[cfg(target_os = "linux")]
    pub(in crate::runtime::bytecode) fn table_bytes(&self) -> &[u8] {
        let size = std::mem::size_of_val(&*self.table);
        unsafe { std::slice::from_raw_parts(self.table.as_ptr().cast(), size) }
    }

    /// Where the entry of a function is looked up first. Its other place differs in
    /// the lowest bit.
    fn slot(function: usize) -> usize {
        (function >> 4) & (CHAIN_SLOTS - 1)
    }

    fn find(&mut self, function: usize) -> Option<&mut ChainEntry> {
        let slot = Self::slot(function);
        let slot = [slot, slot ^ 1].into_iter().find(|&slot| {
            self.table
                .get(slot)
                .is_some_and(|entry| entry.function == function)
        })?;
        self.table.get_mut(slot)
    }

    /// Add the entry of a function that has none, in place of the less used one.
    fn insert(&mut self, entry: ChainEntry) {
        let first = Self::slot(entry.function);
        let is_free = |slot: usize| self.table[slot].function == 0;
        let slot = if is_free(first)
            || !is_free(first ^ 1) && self.table[first].calls <= self.table[first ^ 1].calls
        {
            first
        } else {
            first ^ 1
        };
        self.past_calls += u64::from(self.table[slot].calls);
        self.table[slot] = entry;
    }

    pub(in crate::runtime::bytecode) fn clear(&mut self) {
        self.past_calls = self.calls();
        self.table.fill(ChainEntry::default());
        self.exits.clear();
    }

    pub(in crate::runtime::bytecode) fn bytecode_offset(&self) -> usize {
        self.bytecode_offset
    }

    pub(in crate::runtime::bytecode) fn was_called(&self, function: usize) -> bool {
        let slot = Self::slot(function);
        [slot, slot ^ 1].into_iter().any(|slot| {
            self.table
                .get(slot)
                .is_some_and(|entry| entry.function == function && entry.calls > 0)
        })
    }

    /// Keep the entries of the functions in `moved`, which maps their addresses to
    /// the new ones. `visit` does so for any heap item.
    pub(in crate::runtime::bytecode) fn relocate(
        &mut self,
        moved: &rustc_hash::FxHashMap<usize, usize>,
        mut visit: impl FnMut(usize) -> usize,
    ) {
        let entries: Vec<_> = self
            .table
            .iter()
            .filter(|entry| {
                entry.function != 0
                    && (entry.flags & (CHAIN_CALL | CHAIN_APPLY) != 0
                        || moved.contains_key(&entry.function))
            })
            .copied()
            .collect();
        self.clear();
        for mut entry in entries {
            entry.calls = 0;
            entry.function = visit(entry.function);
            if entry.target != 0 {
                entry.bytecode = entry.function + self.bytecode_offset;
                entry.global_object = visit(entry.global_object as usize) as u64;
                for table in [&mut entry.constant_table, &mut entry.caches] {
                    if *table != 0 {
                        *table = visit(*table);
                    }
                }
            }
            self.insert(entry);
        }
    }

    /// Forget the function whose bytecode is at `base`, because its code is no
    /// longer resident. A chained activation may still run that code.
    pub(in crate::runtime::bytecode) fn forget(&mut self, base: usize) {
        let function = base - self.bytecode_offset;
        if let Some(entry) = self.find(function) {
            let calls = std::mem::take(entry).calls;
            self.past_calls += u64::from(calls);
        }
    }

    /// Calls made without leaving native code.
    pub(in crate::runtime::bytecode) fn calls(&self) -> u64 {
        let current: u64 = self.table.iter().map(|entry| u64::from(entry.calls)).sum();
        self.past_calls + current
    }

    /// Start a segment inside the current one, and return the latter for
    /// `leave_segment`. The new one gets the native stack that is left.
    pub(super) fn enter_segment(&mut self, segment: &mut JitHelperResult) -> *mut JitHelperResult {
        segment.chain_room = if self.segment.is_null() {
            MAX_CHAIN_DEPTH
        } else {
            // Generated code changes the depth.
            unsafe {
                (&raw const (*self.segment).chain_room).read_volatile()
                    - (&raw const (*self.segment).chain_depth).read_volatile()
            }
        };
        segment.chain_limit = segment.chain_room;
        segment.outer = self.segment;
        std::mem::replace(&mut self.segment, segment)
    }

    /// Let the running segments make no more calls, because a collection has made
    /// their code out of date. They leave it soon, but an inlined builtin that
    /// collected first leaves its call to the ordinary path.
    pub(in crate::runtime::bytecode) fn stop_segments(&mut self) {
        let mut segment = self.segment;
        while !segment.is_null() {
            unsafe {
                // Only generated code reads the limit.
                (&raw mut (*segment).chain_limit).write_volatile(0);
                segment = (&raw const (*segment).outer).read_volatile();
            }
        }
    }

    pub(super) fn leave_segment(&mut self, outer: *mut JitHelperResult) {
        self.segment = outer;
    }

    /// Whether native code may be running or waiting for a helper to return.
    pub(in crate::runtime::bytecode) fn is_active(&self) -> bool {
        !self.segment.is_null()
    }
}

impl VM {
    /// Let native code see through `Function.prototype.call` or `apply`. Stack traces
    /// then lack the lines of these two, as in V8. `BRIMSTONE_JIT_CHAIN_CALL=0` keeps
    /// them.
    pub(super) fn publish_reflective_call(&mut self, builtin: Value, is_call: bool) {
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !*ENABLED.get_or_init(|| std::env::var("BRIMSTONE_JIT_CHAIN_CALL").as_deref() != Ok("0"))
        {
            return;
        }
        let address = builtin
            .as_object()
            .cast::<ClosureObject>()
            .function_ptr()
            .as_ptr()
            .addr();
        if self.jit.chain.table.is_empty() || self.jit.chain.find(address).is_some() {
            return;
        }
        self.jit.chain.insert(ChainEntry {
            function: address,
            flags: if is_call { CHAIN_CALL } else { CHAIN_APPLY },
            ..ChainEntry::default()
        });
    }

    /// Make a resident function callable from native code.
    pub(super) fn publish_chain_target(&mut self, closure: HeapPtr<ClosureObject>) {
        let function = closure.function_ptr();
        let address = function.as_ptr().addr();
        if self.jit.chain.table.is_empty() || self.jit.chain.find(address).is_some() {
            return;
        }
        let bytecode = function.bytecode().as_ptr().addr();
        let Some((code, target)) = self.jit.code.chain_target(bytecode) else {
            return;
        };
        // These need more than a new frame.
        if function.is_generator()
            || function.is_async()
            || function.is_class_constructor()
            || self
                .jit
                .chain
                .exits
                .get(&address)
                .is_some_and(|exits| exits.is_none())
        {
            return;
        }
        let (Ok(code_id), Ok(num_parameters)) =
            (u32::try_from(code.id), u16::try_from(function.num_parameters()))
        else {
            return;
        };
        let mut flags = 0;
        if function.is_strict() {
            flags |= CHAIN_STRICT;
        }
        // The arity does not decide whether a plan exists, so ask for the declared one.
        let argc = usize::from(num_parameters);
        if *code.inlinable.get_or_init(|| {
            [false, true].into_iter().any(|with_receiver| {
                super::super::super::jit::analyze_inline(closure, argc, with_receiver).is_some()
            })
        }) {
            flags |= CHAIN_INLINABLE;
        }
        self.jit.chain.bytecode_offset = bytecode - address;
        self.jit.chain.stack_limit =
            unsafe { self.stack_ptr_start().add(self.stack_reserve_slots()) }.addr();
        self.jit.chain.insert(ChainEntry {
            function: address,
            target: target.addr(),
            bytecode,
            constant_table: function
                .constant_table_ptr()
                .map_or(0, |table| table.as_ptr().addr()),
            caches: function
                .caches_ptr()
                .map_or(0, |caches| caches.as_ptr().addr()),
            global_object: function
                .realm_ptr()
                .global_object_ptr()
                .as_value()
                .as_raw_bits(),
            code_id,
            num_registers: function.num_registers(),
            num_parameters,
            flags,
            calls: 0,
        });
    }

    /// Native code left at a block that had not run when it was compiled. Compile the
    /// function again once that has cost about as much. Returns whether the block was
    /// left out for that reason.
    pub(super) fn record_unused_exit(&mut self, pc: usize) -> bool {
        let function = self.stack_frame().closure().function_ptr();
        let bytecode = function.bytecode();
        let base = bytecode.as_ptr().addr();
        if !self.jit.code.skips_unused(base) {
            return false;
        }
        let state = self.jit.unused_exits.entry(base).or_default();
        state.exits += 1;
        // After the first exit the block has run, unless it caches nothing. Then there
        // is no telling what else has.
        let is_uncached =
            state.last_pc == Some(pc) && super::super::super::jit::block_never_ran(function, pc);
        state.last_pc = Some(pc);
        if is_uncached {
            state.recompiles = super::super::jit_state::UNUSED_RECOMPILES;
        }
        if is_uncached || state.exits >= (bytecode.len() / 8).clamp(4, 256) as u32 {
            state.exits = 0;
            state.last_pc = None;
            state.recompiles += 1;
            self.jit.evict_to_recompile(base);
        }
        true
    }

    /// The segment ended inside a chained callee for a reason that will probably
    /// recur, such as a failed type guard.
    pub(super) fn record_chain_exit(&mut self) {
        let function = self.stack_frame().closure().function_ptr();
        let address = function.as_ptr().addr();
        let calls = self.jit.chain.find(address).map_or(0, |entry| entry.calls);
        let exits = self.jit.chain.exits.entry(address).or_insert(Some(0));
        let Some(count) = exits else { return };
        *count += 1;
        if *count >= MIN_CHAIN_EXITS && *count > calls / CALLS_PER_EXIT {
            *exits = None;
            self.jit.chain.forget(function.bytecode().as_ptr().addr());
        }
    }
}
