//! Generated code that all functions share. One copy stays in the instruction cache,
//! whichever function runs, so a site only has what depends on it.
//!
//! The routines run in the frame of the function that calls them: RBX and RCX are its
//! frame, R12 the VM, R13 the result of the segment and EDX the budget. All these are
//! as before when a routine returns. R14 and the volatile registers are not. The
//! native stack above the return address belongs to the caller, or to chained calls.

use dynasmrt::{DynasmApi, DynasmLabelApi, dynasm, x64::X64Relocation};

use super::{
    JitHelperResult, JitNamedStoreResume, Prologue, assembler::VecAssembler, chain,
    emit_numeric_inline, inline_alloc_enabled, jit_bridge, jit_truthiness, publish_with_frame,
};
use crate::runtime::{
    HeapItemKind, Value, array_object, bytecode::vm::jit_bridge::chain as chain_table, string_value,
};

type Assembler = VecAssembler<X64Relocation>;

/// Addresses of the routines.
#[derive(Clone, Copy)]
pub(super) struct SharedCode {
    pub chain_call: i64,
    /// Jump here to return to a caller in native code.
    pub chain_return: i64,
    pub get_named: i64,
    pub set_named: i64,
    pub define_named: i64,
    /// See `emit_effect_call`.
    pub effect: i64,
    pub effect_resume: i64,
    /// By argument count.
    pub builtin_calls: [i64; 3],
    pub loose_compare: i64,
    pub strict_compare: i64,
    pub truthiness: i64,
    pub string_add: i64,
    pub string_add_chain: i64,
    /// By operation, from `NUMERIC_OPS`.
    numeric: [i64; NUMERIC_OPS.end - NUMERIC_OPS.start],
}

/// Operation codes of `emit_numeric_inline` from addition to comparisons.
const NUMERIC_OPS: std::ops::Range<usize> = 3..10;

/// Stack for a helper: its home area, and a slot that keeps the stack aligned. The
/// unwind information describes this frame, so all routines that call use it.
const FRAME: i8 = 40;

impl SharedCode {
    pub fn numeric(&self, op: i32) -> Option<i64> {
        let index = (op as usize).checked_sub(NUMERIC_OPS.start)?;
        self.numeric.get(index).copied()
    }

    /// All addresses, in a fixed order.
    pub fn addresses(&self) -> impl Iterator<Item = i64> {
        [
            self.chain_call,
            self.chain_return,
            self.get_named,
            self.set_named,
            self.define_named,
            self.effect,
            self.effect_resume,
            self.loose_compare,
            self.strict_compare,
            self.truthiness,
            self.string_add,
            self.string_add_chain,
        ]
        .into_iter()
        .chain(self.builtin_calls)
        .chain(self.numeric)
    }

    /// The routines for the process, or none if there is no memory for them.
    pub fn get() -> Option<&'static Self> {
        static SHARED: std::sync::OnceLock<Option<SharedCode>> = std::sync::OnceLock::new();
        SHARED.get_or_init(Self::compile).as_ref()
    }

    fn compile() -> Option<Self> {
        let mut ops = Assembler::with_capacity(1 << 14);
        let mut offsets = vec![];
        let mut add = |emit: &dyn Fn(&mut Assembler)| {
            dynasm!(ops ; .arch x64 ; .align 16);
            offsets.push(ops.offset().0);
            emit(&mut ops);
        };
        add(&chain::emit_call_routine);
        add(&chain::emit_return_routine);
        add(&emit_get_named);
        for is_set in [true, false] {
            add(&|ops| emit_set_named(ops, is_set));
        }
        for can_resume in [false, true] {
            add(&|ops| emit_effect_call(ops, can_resume));
        }
        for argc in 0..3 {
            add(&|ops| emit_builtin_call(ops, argc));
        }
        for helper in [
            jit_bridge::jit_loose_compare::<false> as *const () as i64,
            jit_bridge::jit_strict_compare as *const () as i64,
        ] {
            add(&|ops| emit_compare(ops, helper));
        }
        add(&emit_truthiness);
        for is_chain in [false, true] {
            add(&|ops| emit_string_add(ops, is_chain));
        }
        for op in NUMERIC_OPS {
            add(&|ops| emit_numeric(ops, op as i32));
        }
        let code = publish_with_frame(ops.finalize().ok()?, Prologue::Alloc(FRAME as u8), 0, 0)?;
        let mut addresses = offsets
            .iter()
            .map(|&offset| Some(code.target_at_offset(offset)?.addr() as i64));
        let mut next = || addresses.next().flatten();
        // In the order above.
        let shared = Self {
            chain_call: next()?,
            chain_return: next()?,
            get_named: next()?,
            set_named: next()?,
            define_named: next()?,
            effect: next()?,
            effect_resume: next()?,
            builtin_calls: [next()?, next()?, next()?],
            loose_compare: next()?,
            strict_compare: next()?,
            truthiness: next()?,
            string_add: next()?,
            string_add_chain: next()?,
            numeric: [
                next()?,
                next()?,
                next()?,
                next()?,
                next()?,
                next()?,
                next()?,
            ],
        };
        // Functions of all threads refer to it.
        std::mem::forget(code);
        Some(shared)
    }
}

/// What the routines for named properties need to know about a site. It is stored in
/// the code after the call, where they read it by these offsets.
pub(super) struct NamedSite {
    /// Frame offsets, 0 and 4: destination and object of a read, object and value of a
    /// store. Together the `slots` argument of the helpers for megamorphic sites.
    pub first: i32,
    pub second: i32,
    /// Offset of the first way in the inline cache table, 8.
    pub entry: i32,
    /// Offset of the name in the constant table, 12.
    pub name: i32,
    /// Inline cache key, 16.
    pub key: u64,
    /// Cache index, PC and code ID, 24.
    pub packed: u64,
    /// The `site` argument of the helpers for megamorphic sites, 32.
    pub mega: u64,
}

/// Location bit of an inline cache entry whose property has a getter.
const ACCESSOR: i32 = jit_bridge::ACCESSOR_LOCATION as i32;

impl NamedSite {
    pub const SIZE: i32 = 40;

    /// Distance from the return address of the call. After a read: `cmp al, imm8`, two
    /// conditional jumps and a jump, all with four bytes of offset. A getter returns
    /// behind that, to a jump like in `chain::emit_call`. Another one is for a getter
    /// that is not compiled.
    pub const GET_OFFSET: i32 = Self::GETTER_RETURN + 5 + 5;
    pub const GETTER_RETURN: i32 = 2 + 6 + 6 + 5;
    /// After a store: `test eax, eax`, a conditional jump and a jump.
    pub const SET_OFFSET: i32 = 2 + 6 + 5;

    pub fn emit(&self, ops: &mut Assembler) {
        for field in [self.first, self.second, self.entry, self.name] {
            ops.push_i32(field);
        }
        for field in [self.key, self.packed, self.mega] {
            ops.push_i64(field as i64);
        }
    }
}

/// Call a helper and return its status in EAX. `arguments` sets up the registers other
/// than RCX, which is the VM. RCX is still the frame there, and R14D holds the budget.
fn emit_helper_call(ops: &mut Assembler, helper: i64, arguments: impl FnOnce(&mut Assembler)) {
    dynasm!(ops ; .arch x64 ; sub rsp, BYTE FRAME ; mov r14d, edx);
    arguments(ops);
    dynasm!(ops
        ; mov rcx, r12
        ; mov rax, QWORD helper
        ; call rax
        ; mov rcx, rbx ; mov edx, r14d
        ; add rsp, BYTE FRAME
        ; ret);
}

/// Call the effectful helper in RAX. R8 has the PC of the instruction above the PC
/// after it, and keeps them. The zero flag tells whether to go on with the next
/// instruction, and otherwise EAX is the kind of the exit.
fn emit_effect_call(ops: &mut Assembler, can_resume: bool) {
    let remaining = std::mem::offset_of!(JitHelperResult, helper_remaining) as i32;
    let code_id = std::mem::offset_of!(JitHelperResult, code_id) as i32;
    dynasm!(ops
        ; .arch x64
        ; sub rsp, BYTE FRAME
        ; mov QWORD [rsp+32], r8
        ; mov r14d, edx);
    if can_resume {
        dynasm!(ops
            ; mov r9d, JitNamedStoreResume::Eligible as i32
            ; mov ecx, JitNamedStoreResume::BudgetExhausted as i32
            ; test edx, edx ; cmovz r9d, ecx);
    } else {
        dynasm!(ops ; mov r9d, JitNamedStoreResume::Ineligible as i32);
    }
    dynasm!(ops
        ; mov DWORD [r13+remaining], edx
        // The helper for allocations also takes the code ID.
        ; shr r8, BYTE 32
        ; mov rdx, QWORD [r13+code_id] ; shl rdx, BYTE 32 ; or rdx, r8
        ; mov rcx, r12
        ; mov r8, r13
        ; call rax
        ; mov rcx, rbx ; mov edx, r14d
        ; mov r8, QWORD [rsp+32]
        ; add rsp, BYTE FRAME
        ; cmp eax, super::super::JIT_RESUME_NATIVE as i32
        ; ret);
}

/// A named property read that missed the shape in the code of its site. Returns the
/// status of the helpers in EAX: 0 for a miss, 1 when done, 2 when done after a
/// collection. The call is followed by code of fixed size and a `NamedSite`. After that
/// is what the call of a getter needs: the offset of the next instruction from the
/// function, or zero if generated code cannot go on there, the packed argument count of
/// `chain::emit_call`, and what the budget was charged for instructions after this one.
fn emit_get_named(ops: &mut Assembler) {
    let read_helper =
        jit_bridge::jit_get_named_property::<false, true, true, true> as *const () as i64;
    let mega_helper = jit_bridge::jit_get_named_property_mega as *const () as i64;
    let table = jit_bridge::ic_table_offset();
    let getter = std::mem::offset_of!(crate::runtime::accessor::Accessor, get) as i32;
    let smi_bits = Value::raw_smi(0).as_raw_bits() as i64;
    let dense_kind = HeapItemKind::DenseArrayProperties as i8;
    dynasm!(ops
        ; .arch x64
        ; mov r11, QWORD [rsp] ; add r11, BYTE NamedSite::GET_OFFSET as i8
        ; movsxd rax, DWORD [r11+4]
        ; mov rax, QWORD [rcx+rax]
        ; mov r9, QWORD [r12+table]
        ; mov r10d, DWORD [r11+8] ; add r9, r10
        ; lea r10, [r9+8*40]
        ; mov r8, rax ; shr r8, BYTE 48 ; jnz >tagged
        // A pointer. Its shape has to match an entry of this site, and entries for a
        // prototype also have a guard cell. `IcEntry` is in jit_state, and objects have
        // the shape at 0 and external properties at 8.
        ; mov r8, QWORD [rax]
        ; way:
        ; cmp QWORD [r9+8], r8 ; je >same_shape
        ; next_way:
        ; add r9, BYTE 40 ; cmp r9, r10 ; jb <way
        ; jmp >helper
        ; same_shape:
        ; mov r8, QWORD [r9] ; cmp r8, QWORD [r11+16] ; jne >other_key
        // An entry for a primitive has the shape of the prototype, which may be the
        // receiver itself.
        ; cmp DWORD [r9+32], BYTE 0 ; jl >other_key
        ; mov r10d, DWORD [r9+32]
        ; mov r8, QWORD [r9+24]
        ; test r8, r8 ; jz >holder
        ; cmp BYTE [r8+8], BYTE 0 ; je >helper
        ; mov rax, QWORD [r9+16]
        ; holder:
        ; test r10d, 0x30000 | ACCESSOR ; jnz >not_inline
        ; inline_slot:
        ; movzx r10d, r10w
        ; mov rax, QWORD [rax+r10]
        ; found:
        ; movsxd r8, DWORD [r11]
        ; mov QWORD [rcx+r8], rax
        ; mov eax, 1
        ; ret
        ; other_key:
        ; mov r8, QWORD [r9+8]
        ; jmp <next_way
        ; not_inline:
        ; test r10d, ACCESSOR ; jnz >accessor
        ; test r10d, 0x20000 ; jnz >length
        ; mov rax, QWORD [rax+8]
        ; jmp <inline_slot
        ; length:
        ; test r10d, 0x40000 ; jnz >array_length
        ; mov eax, DWORD [rax+8]
        ; test eax, eax ; js >helper
        ; jmp >smi
        ; array_length:
        ; mov rax, QWORD [rax+16]
        ; mov r8, QWORD [rax]
        ; cmp BYTE [r8+16], dense_kind ; jne >helper
        ; mov eax, DWORD [rax+8]
        ; smi:
        ; mov r10, QWORD smi_bits ; or rax, r10 ; jmp <found
        // Call the getter like any other function, returning to code behind that for the
        // other results. RAX is the object with the property.
        ; accessor:
        ; mov r8d, DWORD [r11+NamedSite::SIZE]
        ; test r8d, r8d ; jz >accessor_miss
        ; test r10d, 0x10000 ; jz >inline_accessor
        ; mov rax, QWORD [rax+8]
        ; inline_accessor:
        ; movzx r10d, r10w
        ; mov rax, QWORD [rax+r10]
        ; mov r10, QWORD [rax+getter]
        ; test r10, r10 ; jz >accessor_miss
        ; mov DWORD [r13+chain_table::return_pc_offset()], r8d
        ; mov r8d, DWORD [r11+NamedSite::SIZE+4]
        ; mov DWORD [r13+chain_table::argc_offset()], r8d
        ; mov r8d, DWORD [r11]
        ; mov DWORD [r13+chain_table::dest_offset()], r8d
        ; movsxd r8, DWORD [r11+4]
        ; mov r11, QWORD [rcx+r8]
        ; pop rax
        ; add edx, DWORD [rax+NamedSite::GET_OFFSET+NamedSite::SIZE+8]
        ; add rax, BYTE NamedSite::GETTER_RETURN as i8
        ; jmp ->chain_call
        ; accessor_miss:
        ; xor eax, eax
        ; ret
        // A method of a number or a boolean (location bit 30): the entry has the
        // method itself and the guard of the prototype.
        ; tagged:
        ; xor eax, eax
        ; cmp r8d, 0x8003 ; jb >number ; ja >not_bool
        ; mov eax, 0x40000000 ; jmp >number
        ; not_bool:
        ; cmp r8d, 0x8006 ; jbe >helper
        ; number:
        ; or eax, i32::MIN
        ; primitive_way:
        ; mov r8, QWORD [r9]
        ; cmp r8, QWORD [r11+16] ; jne >next_primitive
        ; mov r8d, DWORD [r9+32] ; and r8d, 0xc0000000u32 as i32
        ; cmp r8d, eax ; jne >next_primitive
        ; mov r8, QWORD [r9+24]
        ; test r8, r8 ; jz >helper
        ; cmp BYTE [r8+8], BYTE 0 ; je >helper
        ; mov rax, QWORD [r9+16]
        ; jmp <found
        ; next_primitive:
        ; add r9, BYTE 40 ; cmp r9, r10 ; jb <primitive_way
        ; helper:
        ; sub rsp, BYTE FRAME
        ; mov QWORD [rsp+32], r11
        ; mov r14d, edx
        ; mov rcx, r12
        ; mov edx, DWORD [r11] ; mov r8d, DWORD [r11+4]
        ; mov r9, QWORD [r11+24]
        ; mov rax, QWORD read_helper
        ; call rax
        ; test eax, eax ; jnz >helped
        ; mov r11, QWORD [rsp+32]
        ; mov rax, QWORD [rbx+32] ; movsxd r8, DWORD [r11+12]
        ; mov r8, QWORD [rax+r8]
        ; mov rcx, r12
        ; mov rdx, QWORD [r11+32] ; mov r9, QWORD [r11]
        ; mov rax, QWORD mega_helper
        ; call rax
        ; helped:
        ; mov rcx, rbx ; mov edx, r14d
        ; add rsp, BYTE FRAME
        ; ret);
}

/// Store to a named property whose shape the code of its site does not know. RAX is the
/// helper for the cache of the interpreter. Returns 0 for a miss. The call is followed
/// by code of fixed size and a `NamedSite`.
fn emit_set_named(ops: &mut Assembler, is_set: bool) {
    let mega_helper = jit_bridge::jit_set_named_property_mega as *const () as i64;
    let table = jit_bridge::ic_table_offset();
    dynasm!(ops
        ; .arch x64
        ; mov r11, QWORD [rsp] ; add r11, BYTE NamedSite::SET_OFFSET as i8
        ; mov r14, rax
        ; movsxd rax, DWORD [r11]
        ; mov rax, QWORD [rcx+rax]
        ; mov r9, QWORD [r12+table]
        ; mov r10d, DWORD [r11+8] ; add r9, r10
        ; lea r10, [r9+8*40]
        ; mov r8, rax ; shr r8, BYTE 48 ; jnz >helper
        ; mov r8, QWORD [rax]
        ; way:
        ; cmp QWORD [r9+8], r8 ; je >same_shape
        ; next_way:
        ; add r9, BYTE 40 ; cmp r9, r10 ; jb <way
        ; jmp >helper
        ; same_shape:
        ; mov r8, QWORD [r9] ; cmp r8, QWORD [r11+16] ; je >found
        ; mov r8, QWORD [r9+8]
        ; jmp <next_way
        ; found:
        ; mov r10d, DWORD [r9+32]
        ; test r10d, 0x400000 ; jnz >transition
        ; cmp QWORD [r9+24], BYTE 0 ; jne >helper
        ; test r10d, 0x10000 ; jz >inline_slot
        ; mov rax, QWORD [rax+8]
        ; inline_slot:
        ; movzx r10d, r10w
        ; movsxd r8, DWORD [r11+4]
        ; mov r8, QWORD [rcx+r8]
        ; mov QWORD [rax+r10], r8
        ; mov eax, 1
        ; ret
        // Add the property and install the new shape, which is in place of the holder.
        // An external location holds an index. The array of named properties has its
        // length at 8, its capacity at 16 and its elements at 24.
        ; transition:
        ; mov r8, QWORD [r9+24]
        ; test r8, r8 ; jz >valid
        ; cmp BYTE [r8+8], BYTE 0 ; je >helper
        ; valid:
        ; test r10d, 0x10000 ; jnz >external
        ; mov r8, QWORD [r9+16]
        ; mov QWORD [rax], r8
        ; jmp <inline_slot
        ; external:
        ; movzx r10d, r10w
        ; mov r8, QWORD [rax+8]
        ; cmp r10, QWORD [r8+8] ; jne >helper
        ; cmp r10, QWORD [r8+16] ; jae >helper
        ; mov r9, QWORD [r9+16]
        ; mov QWORD [rax], r9
        ; movsxd r9, DWORD [r11+4]
        ; mov r9, QWORD [rcx+r9]
        ; mov QWORD [r8+r10*8+24], r9
        ; inc QWORD [r8+8]
        ; mov eax, 1
        ; ret
        ; helper:
        ; sub rsp, BYTE FRAME
        ; mov QWORD [rsp+32], r11
        ; mov rax, r14
        ; mov r14d, edx
        ; mov rcx, r12
        ; mov edx, DWORD [r11] ; mov r8d, DWORD [r11+4]
        ; mov r9, QWORD [r11+24]
        ; call rax);
    if is_set {
        dynasm!(ops
            ; test eax, eax ; jnz >helped
            ; mov r11, QWORD [rsp+32]
            ; mov rax, QWORD [rbx+32] ; movsxd r8, DWORD [r11+12]
            ; mov r8, QWORD [rax+r8]
            ; mov rcx, r12
            ; mov rdx, QWORD [r11+32] ; mov r9, QWORD [r11]
            ; mov rax, QWORD mega_helper
            ; call rax
            ; helped:);
    }
    dynasm!(ops
        ; mov rcx, rbx ; mov edx, r14d
        ; add rsp, BYTE FRAME
        ; ret);
}

/// Compare the values at the frame offsets in the halves of R8, negate the result if
/// R9 is 1, and store it at the offset in R10. Returns 0 for a miss.
fn emit_compare(ops: &mut Assembler, helper: i64) {
    let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
    let true_bits = Value::bool(true).as_raw_bits() as i64;
    // Identical bits are equal, except NaN.
    dynasm!(ops
        ; .arch x64
        ; movsxd rax, r8d
        ; mov rax, QWORD [rcx+rax]
        ; mov r11, r8 ; sar r11, BYTE 32
        ; cmp rax, QWORD [rcx+r11] ; jne >helper
        ; mov r11, QWORD nan_bits
        ; cmp rax, r11 ; je >helper
        ; mov rax, QWORD true_bits
        ; xor rax, r9
        ; movsxd r10, r10d
        ; mov QWORD [rcx+r10], rax
        ; mov eax, 1
        ; ret
        ; helper:);
    emit_helper_call(ops, helper, |ops| dynasm!(ops ; mov edx, r10d));
}

/// Returns in EAX whether the value in RAX is truthy.
fn emit_truthiness(ops: &mut Assembler) {
    let shape_kind = HeapItemKind::Shape as i8;
    let helper = jit_truthiness as *const () as i64;
    dynasm!(ops
        ; .arch x64
        ; mov r8, rax ; shr r8, BYTE 48 ; jz >pointer
        // An integer or boolean.
        ; cmp r8d, 0x8001 ; je >payload
        ; cmp r8d, 0x8003 ; je >payload
        // Null and undefined.
        ; and r8d, 0xfffd ; cmp r8d, 0x8004 ; jne >helper
        ; xor eax, eax
        ; ret
        ; payload:
        ; test eax, eax ; setnz al ; movzx eax, al
        ; ret
        ; pointer:
        // Objects come before shapes.
        ; mov r8, QWORD [rax]
        ; cmp BYTE [r8+16], shape_kind ; jae >helper
        ; mov eax, 1
        ; ret
        ; helper:
        ; sub rsp, BYTE FRAME
        ; mov r14d, edx
        ; mov rcx, rax
        ; mov rax, QWORD helper
        ; call rax
        ; mov rcx, rbx ; mov edx, r14d
        ; add rsp, BYTE FRAME
        ; ret);
}

/// Compute with the numbers in R8 and R9, and return the value in R8. EAX is 0 if one
/// is not a number.
fn emit_numeric(ops: &mut Assembler, op: i32) {
    let done = ops.new_dynamic_label();
    let miss = ops.new_dynamic_label();
    // The stack serves as the frame.
    dynasm!(ops
        ; .arch x64
        ; sub rsp, BYTE FRAME
        ; mov QWORD [rsp], r8
        ; mov QWORD [rsp+8], r9
        ; mov rcx, rsp);
    emit_numeric_inline(ops, 16, 0, Err(8), op, miss, Some(done), done);
    dynasm!(ops
        ; =>miss
        ; mov rcx, rbx
        ; add rsp, BYTE FRAME
        ; xor eax, eax
        ; ret
        ; =>done
        ; mov rcx, rbx
        ; mov r8, QWORD [rsp+16]
        ; add rsp, BYTE FRAME
        ; mov eax, 1
        ; ret);
}

/// Concatenate if one of the operands at the frame offsets in R8 and R9 is a string and
/// the other a string or a primitive that is not a pointer. R10 is the offset of the
/// destination. Returns 0 for a miss, 1 when done, 2 when done after a collection. The
/// helper checks the operands again before any side effect.
///
/// `is_chain` means that the result is an operand of the next addition. The helper
/// then makes a rope.
fn emit_string_add(ops: &mut Assembler, is_chain: bool) {
    let string_kind = HeapItemKind::StringValue as i8;
    dynasm!(ops
        ; .arch x64
        ; movsxd rax, r8d
        ; mov rax, QWORD [rcx+rax]
        ; mov r11, rax ; shr r11, BYTE 48 ; jnz >right
        ; mov r11, QWORD [rax]
        ; cmp BYTE [r11+16], string_kind ; je >concatenate
        ; jmp >miss
        ; right:
        ; movsxd rax, r9d
        ; mov rax, QWORD [rcx+rax]
        ; mov r11, rax ; shr r11, BYTE 48 ; jnz >miss
        ; mov r11, QWORD [rax]
        ; cmp BYTE [r11+16], string_kind ; je >concatenate
        ; miss:
        ; xor eax, eax
        ; ret
        ; concatenate:);
    // A flat result for the next addition would be garbage at once, and larger than
    // a rope.
    if !is_chain && inline_alloc_enabled() {
        emit_flat_concat(ops);
    }
    let helper = if is_chain {
        jit_bridge::jit_string_add_chain as *const () as i64
    } else {
        jit_bridge::jit_string_add as *const () as i64
    };
    emit_helper_call(ops, helper, |ops| dynasm!(ops ; mov edx, r10d));
}

/// Allocate the result of a short concatenation of flat one-byte strings, or of one and
/// an integer, in the region for inline allocations. Returns 1 from the routine, or
/// falls through with R8, R9 and R10 unchanged.
///
/// The string is complete before it is published, and there is no write barrier since
/// the heap has no generations.
fn emit_flat_concat(ops: &mut Assembler) {
    /// The longest result of the helper that is flat.
    const FLAT_LIMIT: i32 = 32;
    // The digits of an integer end at 16.
    const DIGITS_END: i32 = 16;
    const LENGTH: i32 = 16;
    const RIGHT_LENGTH: i32 = 20;
    const LEFT_SLOT: i32 = 24;
    const RIGHT_SLOT: i32 = 28;
    const DEST_SLOT: i32 = 32;
    const SAVED_RSI: i32 = 40;
    const SAVED_RDI: i32 = 48;
    const SPACE: i8 = 56;
    let string_kind = HeapItemKind::StringValue as i8;
    let length = string_value::STRING_LEN_OFFSET as i32;
    let kind = string_value::STRING_KIND_OFFSET as i32;
    let data = string_value::FLAT_STRING_DATA_OFFSET as i32;
    let hash = string_value::FLAT_STRING_HASH_OFFSET as i32;
    let one_byte = string_value::STRING_KIND_ONE_BYTE as i8;
    let current = jit_bridge::alloc_current_offset();
    let limit = jit_bridge::alloc_limit_offset();
    let epoch = jit_bridge::alloc_epoch_offset();
    let context = jit_bridge::cx_offset();
    let gc_epoch = jit_bridge::gc_epoch_offset();
    let shape = jit_bridge::alloc_string_shape_offset();
    // The left operand goes to RSI and its length to R9, the right one to R10 and
    // `RIGHT_LENGTH`.
    dynasm!(ops
        ; .arch x64
        ; sub rsp, BYTE SPACE
        ; mov DWORD [rsp+LEFT_SLOT], r8d ; mov DWORD [rsp+RIGHT_SLOT], r9d
        ; mov DWORD [rsp+DEST_SLOT], r10d
        ; mov QWORD [rsp+SAVED_RSI], rsi ; mov QWORD [rsp+SAVED_RDI], rdi
        ; mov r14d, edx
        ; movsxd rax, r8d ; mov rax, QWORD [rcx+rax]
        ; mov r8, rax ; shr r8, BYTE 48 ; jnz >left_integer
        ; mov r8, QWORD [rax]
        ; cmp BYTE [r8+16], string_kind ; jne >flat_miss
        ; cmp BYTE [rax+kind], one_byte ; jne >flat_miss
        ; mov r9d, DWORD [rax+length]
        ; lea rsi, [rax+data]
        ; jmp >left_done
        ; left_integer:
        ; cmp r8d, 0x8001 ; jne >flat_miss
        ; call >digits
        ; mov rsi, r10
        ; mov r9d, eax
        ; left_done:
        ; movsxd rax, DWORD [rsp+RIGHT_SLOT] ; mov rax, QWORD [rcx+rax]
        ; mov r8, rax ; shr r8, BYTE 48 ; jnz >right_integer
        ; mov r8, QWORD [rax]
        ; cmp BYTE [r8+16], string_kind ; jne >flat_miss
        ; cmp BYTE [rax+kind], one_byte ; jne >flat_miss
        ; lea r10, [rax+data]
        ; mov eax, DWORD [rax+length]
        ; jmp >right_done
        // The left operand is a string then, so the digits have the space.
        ; right_integer:
        ; cmp r8d, 0x8001 ; jne >flat_miss
        ; call >digits
        ; right_done:
        ; mov DWORD [rsp+RIGHT_LENGTH], eax
        ; add rax, r9
        ; cmp rax, FLAT_LIMIT ; ja >flat_miss
        ; test eax, eax ; jz >flat_miss
        ; mov DWORD [rsp+LENGTH], eax
        ; mov r8, QWORD [r12+context]
        ; mov r8, QWORD [r8+gc_epoch]
        ; cmp QWORD [r12+epoch], r8 ; jne >flat_miss
        ; mov r8, QWORD [r12+shape]
        ; test r8, r8 ; jz >flat_miss
        ; lea rax, [rax+data+7] ; and rax, BYTE -8
        ; mov r11, QWORD [r12+current]
        ; add rax, r11
        ; cmp rax, QWORD [r12+limit] ; ja >flat_miss
        ; mov QWORD [r12+current], rax
        ; mov QWORD [r11], r8
        ; mov eax, DWORD [rsp+LENGTH]
        ; mov QWORD [r11+8], rax
        ; mov BYTE [r11+kind], one_byte
        ; mov DWORD [r11+hash], 0
        ; lea rdi, [r11+data]
        ; mov ecx, r9d
        ; rep movsb
        ; mov rsi, r10
        ; mov ecx, DWORD [rsp+RIGHT_LENGTH]
        ; rep movsb
        ; mov rcx, rbx
        ; mov edx, r14d
        ; movsxd rax, DWORD [rsp+DEST_SLOT]
        ; mov QWORD [rcx+rax], r11
        ; mov rsi, QWORD [rsp+SAVED_RSI] ; mov rdi, QWORD [rsp+SAVED_RDI]
        ; add rsp, BYTE SPACE
        ; mov eax, 1
        ; ret
        // The decimal digits of EAX: their address in R10 and their number in RAX.
        ; digits:
        ; lea r10, [rsp+8+DIGITS_END]
        ; xor r8d, r8d
        ; test eax, eax ; jns >next_digit
        ; neg eax ; inc r8d
        ; next_digit:
        ; xor edx, edx ; mov r11d, 10 ; div r11d
        ; add dl, BYTE b'0' as i8
        ; dec r10 ; mov BYTE [r10], dl
        ; test eax, eax ; jnz <next_digit
        ; test r8d, r8d ; jz >no_sign
        ; dec r10 ; mov BYTE [r10], BYTE b'-' as i8
        ; no_sign:
        ; lea rax, [rsp+8+DIGITS_END] ; sub rax, r10
        ; ret
        ; flat_miss:
        ; mov rcx, rbx
        ; mov edx, r14d
        ; mov r8d, DWORD [rsp+LEFT_SLOT] ; mov r9d, DWORD [rsp+RIGHT_SLOT]
        ; mov r10d, DWORD [rsp+DEST_SLOT]
        ; mov rsi, QWORD [rsp+SAVED_RSI] ; mov rdi, QWORD [rsp+SAVED_RDI]
        ; add rsp, BYTE SPACE);
}

/// Call the builtin in the inline cache entry in R9, which has been checked for the site
/// and the function. R10 holds the frame offsets of the destination and, above it, the
/// receiver, and R8 that of the arguments. Returns the status of the helpers in EAX: 0
/// for a miss, 1 when done, 2 when done after a collection.
///
/// The entry has a bit for the kind of builtin, and the operation in place of the guard:
/// Map and Set (bit 26), string and regexp methods with literal arguments (27), split
/// and join (28), regexp (29), number functions (30), other Math, String and Array
/// methods (23), `push` and `pop` (24), and with one argument Math (25), `charCodeAt`
/// and `charAt` (20).
fn emit_builtin_call(ops: &mut Assembler, argc: usize) {
    let tag = Value::raw_smi(0).as_raw_bits() as i64;
    let empty_bits = Value::empty().as_raw_bits() as i64;
    let undefined_bits = Value::undefined().as_raw_bits() as i64;
    let array_kind = HeapItemKind::ArrayObject as i8;
    let dense_kind = HeapItemKind::DenseArrayProperties as i8;
    let writable = array_object::ARRAY_LENGTH_WRITABLE_OFFSET as i32;
    dynasm!(ops
        ; .arch x64
        ; mov r11d, DWORD [r9+32]
        ; mov r14, r10
        ; test r11d, 0x1000000 ; jnz >array);
    if argc == 1 {
        dynasm!(ops
            ; test r11d, 0x100000 ; jnz >char_code
            ; test r11d, 0x2000000 ; jnz >math);
    }
    for (bit, helper) in [
        (26, jit_bridge::jit_map_set_call as *const () as i64),
        (27, jit_bridge::jit_string_literal_call as *const () as i64),
        (28, jit_bridge::jit_split_join_call as *const () as i64),
        (29, jit_bridge::jit_regexp_call as *const () as i64),
        (30, jit_bridge::jit_number_call as *const () as i64),
        (23, jit_bridge::jit_builtin_op_call as *const () as i64),
    ] {
        dynasm!(ops
            ; mov rax, QWORD helper
            ; test r11d, 1 << bit ; jnz >helper);
    }
    dynasm!(ops
        ; miss:
        ; xor eax, eax
        ; ret
        ; helper:
        ; sub rsp, BYTE FRAME
        ; mov r14d, edx
        // The offset of the arguments is in the lower half.
        ; mov r8d, r8d
        ; mov r9, QWORD [r9+24] ; shl r9, BYTE 32 ; or r8, r9
        ; mov rdx, r10
        ; mov rcx, r12
        ; call rax
        ; mov rcx, rbx ; mov edx, r14d
        ; add rsp, BYTE FRAME
        ; ret
        ; array:
        ; sar r10, BYTE 32
        ; mov rax, QWORD [rcx+r10]
        ; mov r11, rax ; shr r11, BYTE 48 ; jnz <miss
        ; mov r11, QWORD [rax]
        ; cmp BYTE [r11+16], array_kind ; jne <miss
        ; test BYTE [r11+17], BYTE 4 ; jz <miss
        ; cmp BYTE [rax+writable], BYTE 0 ; je <miss
        ; mov r10, QWORD [rax+16]
        ; mov r11, QWORD [r10]
        ; cmp BYTE [r11+16], dense_kind ; jne <miss
        ; mov r11d, DWORD [r10+8]);
    match argc {
        0 => dynasm!(ops
            ; cmp QWORD [r9+24], BYTE 1 ; jne <miss
            ; mov rax, QWORD undefined_bits
            ; test r11d, r11d ; jz >done
            ; dec r11d
            ; mov rax, QWORD [r10+r11*8+24]
            ; mov r8, QWORD empty_bits
            ; cmp rax, r8 ; je <miss
            ; mov DWORD [r10+8], r11d
            ; mov QWORD [r10+r11*8+24], r8
            ; jmp >done),
        1 => dynasm!(ops
            ; cmp QWORD [r9+24], BYTE 0 ; jne <miss
            ; cmp r11, QWORD [r10+16] ; jae <miss
            ; movsxd r8, r8d
            ; mov rax, QWORD [rcx+r8]
            // Widen the kind of the elements (at 12) if the value needs it: 0 for
            // integers, 1 for numbers, 2 for anything.
            ; mov r8, rax ; shr r8, BYTE 48
            ; jz >push_any
            ; cmp r8d, 0x8001 ; je >push_store
            ; cmp r8d, 0x8002 ; jb >push_double
            ; cmp r8d, 0x8006 ; jbe >push_any
            ; push_double:
            ; cmp BYTE [r10+12], BYTE 0 ; jne >push_store
            ; mov DWORD [r10+12], 1
            ; jmp >push_store
            ; push_any:
            ; cmp BYTE [r10+12], BYTE 2 ; je >push_store
            ; mov DWORD [r10+12], 2
            ; push_store:
            ; mov QWORD [r10+r11*8+24], rax
            ; inc DWORD [r10+8]
            ; lea eax, [r11+1]
            ; jmp >smi),
        _ => dynasm!(ops ; jmp <miss),
    }
    if argc == 1 {
        let nan_bits = Value::number(f64::NAN).as_raw_bits() as i64;
        let string_kind = HeapItemKind::StringValue as i8;
        let length = string_value::STRING_LEN_OFFSET as i32;
        let kind = string_value::STRING_KIND_OFFSET as i32;
        let data = string_value::FLAT_STRING_DATA_OFFSET as i32;
        let one_byte = string_value::STRING_KIND_ONE_BYTE as i8;
        let two_byte = string_value::STRING_KIND_TWO_BYTE as i8;
        let sliced = string_value::STRING_KIND_SLICED as i8;
        let concat = string_value::STRING_KIND_CONCAT as i8;
        let concat_left = string_value::CONCAT_LEFT_OFFSET as i32;
        let concat_right = string_value::CONCAT_RIGHT_OFFSET as i32;
        let slice_offset = string_value::SLICED_OFFSET_OFFSET as i32;
        let slice_parent = string_value::SLICED_PARENT_OFFSET as i32;
        let units = jit_bridge::string_units_offset();
        dynasm!(ops
            ; char_code:
            ; sar r10, BYTE 32
            ; mov rax, QWORD [rcx+r10]
            ; mov r10, rax ; shr r10, BYTE 48 ; jnz <miss
            ; mov r10, QWORD [rax]
            ; cmp BYTE [r10+16], string_kind ; jne <miss
            ; movsxd r8, r8d
            ; mov r8, QWORD [rcx+r8]
            ; mov r11, r8 ; shr r11, BYTE 48
            ; cmp r11d, 0x8001 ; jne <miss
            // A negative index is out of range as an unsigned one.
            ; mov r8d, r8d
            ; cmp r8d, DWORD [rax+length] ; jae <miss
            ; cmp BYTE [rax+kind], one_byte ; je >flat
            ; cmp BYTE [rax+kind], concat ; je >concat
            ; cmp BYTE [rax+kind], sliced ; jne >flat
            // The offset is -1 if the slice is all of its parent.
            ; mov r10d, DWORD [rax+slice_offset]
            ; mov rax, QWORD [rax+slice_parent]
            ; cmp r10d, BYTE -1 ; je >flat
            ; add r8d, r10d
            ; jmp >flat
            ; concat:
            ; cmp QWORD [rax+concat_right], BYTE 0 ; jne <miss
            ; mov rax, QWORD [rax+concat_left]
            ; flat:
            ; cmp BYTE [rax+kind], one_byte ; jne >two_byte
            ; movzx eax, BYTE [rax+r8+data]
            ; jmp >unit
            ; two_byte:
            ; cmp BYTE [rax+kind], two_byte ; jne <miss
            ; movzx eax, WORD [rax+r8*2+data]
            ; unit:
            ; cmp QWORD [r9+24], BYTE 0 ; je >smi
            // `charAt`: there is a table of the strings of one Latin-1 character.
            ; cmp eax, 256 ; jae <miss
            ; mov rax, QWORD [r12+rax*8+units]
            ; test rax, rax ; jz <miss
            ; jmp >done
            ; math:
            ; movsxd r8, r8d
            ; mov rax, QWORD [rcx+r8]
            ; mov r8, rax ; shr r8, BYTE 48 ; jz <miss
            ; cmp r8d, 0x8001 ; je >math_smi
            ; cmp r8d, 0x8007 ; je >done
            ; cmp r8d, 0x8002 ; jb >math_double
            ; cmp r8d, 0x8006 ; jbe <miss
            ; math_double:
            ; movq xmm0, rax ; pcmpeqd xmm1, xmm1 ; xorpd xmm0, xmm1
            ; mov r8d, DWORD [r9+24]
            ; cmp r8d, BYTE 1 ; jb >math_floor ; je >math_ceil
            ; cmp r8d, BYTE 3 ; jb >math_trunc ; jne <miss
            ; mov rax, QWORD 0x7fffffffffffffff_i64 ; movq xmm1, rax
            ; andpd xmm0, xmm1 ; jmp >math_number
            ; math_floor: ; roundsd xmm0, xmm0, BYTE 1 ; jmp >math_number
            ; math_ceil: ; roundsd xmm0, xmm0, BYTE 2 ; jmp >math_number
            ; math_trunc: ; roundsd xmm0, xmm0, BYTE 3
            ; math_number:
            ; mov rax, QWORD nan_bits
            ; ucomisd xmm0, xmm0 ; jp >done
            ; movq rax, xmm0 ; not rax
            ; cvttsd2si r11, xmm0
            ; cmp r11, 2147483647 ; jg >done
            ; cmp r11, -2147483648 ; jl >done
            ; cvtsi2sd xmm1, r11 ; ucomisd xmm0, xmm1 ; jne >done
            // Zero may be negative.
            ; test r11, r11 ; jnz >math_integer
            ; movq r8, xmm0 ; test r8, r8 ; js >done
            ; math_integer:
            ; mov eax, r11d
            ; jmp >smi
            ; math_smi:
            ; cmp QWORD [r9+24], BYTE 3 ; jne >done
            ; test eax, eax ; jns >done
            ; cmp eax, i32::MIN ; je <miss
            ; neg eax);
    }
    dynasm!(ops
        // EAX is an integer, whose upper half is zero.
        ; smi:
        ; mov r8, QWORD tag ; or rax, r8
        ; done:
        ; movsxd r14, r14d
        ; mov QWORD [rcx+r14], rax
        ; mov eax, 1
        ; ret);
}
