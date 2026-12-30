//! Generated code for calls between compiled functions. `jit_bridge/chain.rs`
//! describes the protocol and owns the table of callees.
//!
//! Every body has the same 72-byte native frame, and a chained callee gets one
//! of its own below its caller's. An exit from a callee therefore only has to
//! drop 80 bytes for each level before it leaves like any other exit.

use dynasmrt::{DynamicLabel, DynasmApi, DynasmLabelApi, dynasm, x64::X64Relocation};

use crate::runtime::{
    HeapItemKind, Value,
    bytecode::vm::jit_bridge::{
        self,
        chain::{
            self, CHAIN_APPLY, CHAIN_CALL, CHAIN_INLINABLE, CHAIN_SLOTS, CHAIN_STRICT, ChainEntry,
        },
    },
};

type Assembler = super::assembler::VecAssembler<X64Relocation>;

/// Bytes of native stack per chained call: the frame and the return address.
const LEVEL: i32 = 80;

/// Set in the packed argument count if the site no longer needs to record calls
/// for an inline plan.
pub(super) const SETTLED: i32 = 1 << 16;

/// Set there by the shared code while the arguments are the elements of an array,
/// which unlike registers are in ascending order.
const ASCENDING: i32 = 1 << 17;

/// Set there if the site reads a getter. Its helper records it.
const GETTER: i32 = 1 << 18;

macro_rules! entry {
    ($field:ident) => {
        std::mem::offset_of!(ChainEntry, $field) as i32
    };
}

pub(super) struct Site {
    pub dest: i32,
    pub function: i32,
    pub receiver: Option<i32>,
    pub argv: i32,
    pub argc: i32,
    pub settled: bool,
    /// Address of the bytecode instruction after the call. A collection updates it
    /// or discards this code.
    pub return_pc: usize,
    pub successor: DynamicLabel,
}

/// Set up a call of `emit_stub`, which has to follow. Returns the offset of the
/// packed argument count, for `SETTLED` to be set later.
pub(super) fn emit_call(ops: &mut Assembler, site: &Site) -> usize {
    let Site { dest, function, argv, .. } = *site;
    let undefined = Value::undefined().as_raw_bits() as i64;
    let packed = site.argc | if site.settled { SETTLED } else { 0 };
    dynasm!(ops ; .arch x64 ; mov r10, QWORD [rcx+function]);
    match site.receiver {
        Some(receiver) => dynasm!(ops ; mov r11, QWORD [rcx+receiver]),
        None => dynasm!(ops ; mov r11, QWORD undefined),
    }
    dynasm!(ops
        ; lea r8, [rcx+argv]);
    emit_site(ops, packed, dest, site.return_pc)
}

/// Set up a call of the function in R10 on the receiver in R11, without arguments.
/// The same as `emit_call` otherwise.
pub(super) fn emit_getter_call(
    ops: &mut Assembler,
    dest: i32,
    settled: bool,
    return_pc: usize,
) -> usize {
    emit_site(ops, GETTER | if settled { SETTLED } else { 0 }, dest, return_pc)
}

fn emit_site(ops: &mut Assembler, packed: i32, dest: i32, return_pc: usize) -> usize {
    // The shadow space of this frame is free between helper calls.
    dynasm!(ops ; .arch x64 ; mov DWORD [rsp+8], packed);
    let packed_offset = ops.offset().0 - 4;
    dynasm!(ops
        ; mov DWORD [rsp+16], dest
        ; mov rax, QWORD return_pc as i64);
    packed_offset
}

/// Continue at the successor of the call if the callee ran. Falls through with
/// nothing changed otherwise.
pub(super) fn emit_after_call(
    ops: &mut Assembler,
    successor: DynamicLabel,
    id: u64,
    num_registers: u32,
) {
    let miss = ops.new_dynamic_label();
    let registers = num_registers as i32 * -8;
    dynasm!(ops
        ; .arch x64
        ; test eax, eax ; jz =>miss
        // The callee returned. It restored the frame pointer and the PC.
        ; mov r8, QWORD [rsp+32]
        ; lea rax, [rcx+registers]
        ; mov QWORD [r8+chain::sp_offset()], rax
        ; mov r8, QWORD [rsp+56]
        ; mov QWORD [r8+chain::code_id_offset()], id as i32
        ; jmp =>successor
        ; =>miss);
}

/// The part of a call that does not depend on the site, once per body.
///
/// In: RCX frame, EDX budget, R10 callee, R11 receiver, R8 address of the first
/// argument (the others are below it), RAX return PC, and the caller's scratch
/// slots. Returns 0 in EAX if the call has to go through the helper. Otherwise
/// jumps to the callee, which returns 1 to the site.
pub(super) fn emit_stub(ops: &mut Assembler) {
    // The return address is on top of the site's frame.
    const ARGC: i32 = 8 + 8;
    const DEST: i32 = 8 + 16;
    const RETURN_PC: i32 = 8 + 24;
    const VM: i32 = 8 + 32;
    const BUDGET: i32 = 8 + 48;
    const RESULT: i32 = 8 + 56;
    let closure_kind = HeapItemKind::ClosureObject as i8;
    let shape_kind = HeapItemKind::Shape as i8;
    let undefined = Value::undefined().as_raw_bits() as i64;
    let null = Value::null().as_raw_bits() as i64;
    let empty = Value::empty().as_raw_bits() as i64;
    let array_kind = HeapItemKind::ArrayObject as i8;
    let dense_kind = HeapItemKind::DenseArrayProperties as i8;
    let mask = CHAIN_SLOTS as i32 - 1;
    dynasm!(ops
        ; .arch x64
        ; mov QWORD [rsp+RETURN_PC], rax
        ; mov DWORD [rsp+BUDGET], edx
        ; look_up:
        ; mov rax, r10 ; shr rax, BYTE 48 ; test eax, eax ; jnz >miss
        ; mov rax, QWORD [r10]
        ; cmp BYTE [rax+16], closure_kind ; jne >miss
        ; mov rax, QWORD [r10+32]
        ; mov r9, rax ; shr r9, BYTE 4 ; and r9d, mask ; shl r9, BYTE 6
        ; mov rdx, QWORD [rsp+VM]
        ; mov rdx, QWORD [rdx+chain::table_offset()]
        ; cmp QWORD [r9+rdx+entry!(function)], rax ; je >found
        // Its other place.
        ; xor r9, BYTE 64
        ; cmp QWORD [r9+rdx+entry!(function)], rax ; jne >miss
        ; found:
        ; add r9, rdx
        ; movzx eax, WORD [r9+entry!(flags)]
        ; test al, (CHAIN_CALL | CHAIN_APPLY) as i8 ; jnz >reflective
        ; test al, BYTE CHAIN_INLINABLE as i8 ; jz >settled
        ; test DWORD [rsp+ARGC], SETTLED ; jz >unsettled
        ; settled:
        // A sloppy function needs an object receiver.
        ; test al, BYTE CHAIN_STRICT as i8 ; jnz >receiver
        ; mov rax, r11 ; shr rax, BYTE 48 ; test eax, eax ; jnz >not_pointer
        ; mov rax, QWORD [r11]
        ; cmp BYTE [rax+16], shape_kind ; jb >receiver
        ; miss:
        ; mov edx, DWORD [rsp+BUDGET]
        ; xor eax, eax
        ; ret
        ; not_pointer:
        ; mov rax, QWORD undefined ; cmp r11, rax ; je >global
        ; mov rax, QWORD null ; cmp r11, rax ; jne <miss
        ; global:
        ; mov r11, QWORD [r9+entry!(global_object)]
        ; receiver:
        // Reserve the frame.
        ; mov rdx, QWORD [rsp+RESULT]
        ; mov eax, DWORD [rdx+chain::depth_offset()]
        ; cmp eax, DWORD [rdx+chain::limit_offset()] ; jae <miss
        ; movzx eax, WORD [rsp+ARGC]
        ; movzx edx, WORD [r9+entry!(num_parameters)]
        ; cmp eax, edx ; cmovb eax, edx
        ; mov edx, DWORD [r9+entry!(num_registers)]
        ; lea rax, [rax+rdx+9]
        ; neg rax
        ; mov rdx, QWORD [rsp+VM]
        ; mov rdx, QWORD [rdx+chain::sp_offset()]
        ; lea rdx, [rdx+rax*8]
        ; mov rax, QWORD [rsp+VM]
        ; cmp rdx, QWORD [rax+chain::stack_limit_offset()] ; jb <miss
        // Nothing can fail from here on. RDX is the new stack pointer.
        ; mov QWORD [rax+chain::sp_offset()], rdx
        ; inc DWORD [r9+entry!(calls)]
        ; mov rax, QWORD [rsp+RESULT]
        ; inc DWORD [rax+chain::depth_offset()]
        ; mov eax, DWORD [r9+entry!(num_registers)]
        ; lea rax, [rdx+rax*8]
        ; movq xmm0, QWORD [>undefined]
        ; punpcklqdq xmm0, xmm0
        // An odd count also writes the saved frame pointer, which comes next.
        ; cmp rdx, rax ; jae >registers_done
        ; registers:
        ; movups [rdx], xmm0
        ; add rdx, BYTE 16
        ; cmp rdx, rax ; jb <registers
        ; registers_done:
        ; mov QWORD [rax], rcx
        ; mov rdx, QWORD [rsp+RETURN_PC] ; mov QWORD [rax+8], rdx
        ; movsxd rdx, DWORD [rsp+DEST] ; add rdx, rcx ; mov QWORD [rax+16], rdx
        ; mov rdx, QWORD [r10+40] ; mov QWORD [rax+24], rdx
        ; mov rdx, QWORD [r9+entry!(constant_table)] ; mov QWORD [rax+32], rdx
        ; mov rdx, QWORD [r9+entry!(caches)] ; mov QWORD [rax+40], rdx
        ; mov QWORD [rax+48], r10
        ; movzx edx, WORD [rsp+ARGC] ; mov QWORD [rax+56], rdx
        ; mov QWORD [rax+64], r11
        ; lea r10, [rax+72]
        ; test edx, edx ; jz >arguments_done
        ; test DWORD [rsp+ARGC], ASCENDING ; jnz >elements
        ; arguments:
        ; mov r11, QWORD [r8] ; mov QWORD [r10], r11
        ; sub r8, BYTE 8 ; add r10, BYTE 8
        ; dec edx ; jnz <arguments
        ; arguments_done:
        ; movzx r11d, WORD [rsp+ARGC]
        ; movzx edx, WORD [r9+entry!(num_parameters)]
        ; sub edx, r11d ; jle >missing_done
        ; missing:
        ; movq QWORD [r10], xmm0
        ; add r10, BYTE 8
        ; dec edx ; jnz <missing
        ; missing_done:
        // Enter it.
        ; mov r8, QWORD [rsp+VM]
        ; mov QWORD [r8+chain::fp_offset()], rax
        ; mov rcx, rax
        ; mov rdx, QWORD [r9+entry!(bytecode)]
        ; mov QWORD [r8+chain::published_pc_offset()], rdx
        ; mov r10, QWORD [rsp+RESULT]
        ; mov edx, DWORD [r9+entry!(code_id)]
        ; mov QWORD [r10+chain::code_id_offset()], rdx
        ; mov edx, DWORD [rsp+BUDGET]
        ; mov rax, QWORD [r9+entry!(target)]
        ; mov r9, r10
        ; jmp rax
        // The site may still get an inline plan. Record the call, then go on, unless
        // the plan is due: then the caller has to be compiled again.
        ; unsettled:
        ; test DWORD [rsp+ARGC], GETTER ; jnz <miss
        ; mov rdx, QWORD [rsp+RETURN_PC]
        ; mov rax, QWORD [rsp+VM]
        ; sub rsp, BYTE 72
        ; mov QWORD [rsp+32], rcx
        ; mov QWORD [rsp+40], r8
        ; mov QWORD [rsp+48], r9
        ; mov QWORD [rsp+56], r10
        ; mov QWORD [rsp+64], r11
        ; mov rcx, rax
        ; mov r8, QWORD [rsp+RESULT+72]
        ; mov rax, QWORD jit_bridge::jit_record_chained_call as *const () as i64
        ; call rax
        ; mov rcx, QWORD [rsp+32]
        ; mov r8, QWORD [rsp+40]
        ; mov r9, QWORD [rsp+48]
        ; mov r10, QWORD [rsp+56]
        ; mov r11, QWORD [rsp+64]
        ; add rsp, BYTE 72
        ; test eax, eax ; jz <miss
        ; movzx eax, WORD [r9+entry!(flags)]
        ; jmp <settled
        ; elements:
        ; mov r11, QWORD [r8] ; mov QWORD [r10], r11
        ; add r8, BYTE 8 ; add r10, BYTE 8
        ; dec edx ; jnz <elements
        ; jmp <arguments_done
        // The function is `call` or `apply`: go on with its receiver as the function
        // and its first argument as the receiver.
        ; reflective:
        ; test DWORD [rsp+ARGC], ASCENDING ; jnz <miss
        ; movzx edx, WORD [rsp+ARGC]
        ; test edx, edx ; jz <miss
        ; mov r10, r11
        ; mov r11, QWORD [r8]
        ; dec edx
        ; mov WORD [rsp+ARGC], dx
        ; jz <look_up
        ; sub r8, BYTE 8
        ; test al, BYTE CHAIN_APPLY as i8 ; jz <look_up
        // The arguments are the elements of a dense array without holes.
        ; mov r8, QWORD [r8]
        ; mov rax, r8 ; shr rax, BYTE 48 ; jnz <miss
        ; mov rax, QWORD [r8]
        ; cmp BYTE [rax+16], array_kind ; jne <miss
        ; mov r8, QWORD [r8+16]
        ; mov rax, QWORD [r8]
        ; cmp BYTE [rax+16], dense_kind ; jne <miss
        ; mov edx, DWORD [r8+8]
        ; cmp edx, 255 ; ja <miss
        ; add r8, BYTE 24
        ; mov WORD [rsp+ARGC], dx
        ; or DWORD [rsp+ARGC], ASCENDING
        ; mov rax, QWORD empty
        ; hole:
        ; dec edx ; js <look_up
        ; cmp QWORD [r8+rdx*8], rax ; jne <hole
        ; jmp <miss
        ; .align 8
        ; undefined:
        ; .i64 undefined);
}

/// Entry of a body for chained calls. R8 is the VM and R9 the helper result, as
/// in an ordinary entry.
pub(super) fn emit_entry(ops: &mut Assembler, body: DynamicLabel) -> usize {
    dynasm!(ops ; .arch x64 ; .align 16);
    let offset = ops.offset().0;
    dynasm!(ops
        ; sub rsp, BYTE 72
        ; mov QWORD [rsp+32], r8
        ; mov QWORD [rsp+56], r9
        ; jmp =>body);
    offset
}

/// Return the value in a register to a caller in native code. Goes on at
/// `unchained` if there is none, and otherwise ends with a jump to the shared part.
pub(super) fn emit_return(ops: &mut Assembler, value: i32, unchained: DynamicLabel) {
    dynasm!(ops
        ; .arch x64
        ; mov r9, QWORD [rsp+56]
        ; cmp DWORD [r9+chain::depth_offset()], BYTE 0 ; je =>unchained
        ; mov rax, QWORD [rcx+value]);
}

/// RAX is the value, and R9 the result of the segment.
pub(super) fn emit_shared_return(ops: &mut Assembler) {
    dynasm!(ops
        ; .arch x64
        ; dec DWORD [r9+chain::depth_offset()]
        ; mov r8, QWORD [rcx+16] ; mov QWORD [r8], rax
        ; mov r8, QWORD [rsp+32]
        ; mov rax, QWORD [rcx+8] ; mov QWORD [r8+chain::published_pc_offset()], rax
        ; mov rcx, QWORD [rcx] ; mov QWORD [r8+chain::fp_offset()], rcx
        ; mov eax, 1
        ; add rsp, BYTE 72
        ; ret);
}

/// Drop the native frames of all chained calls before leaving the segment.
pub(super) fn emit_unwind(ops: &mut Assembler) {
    dynasm!(ops
        ; .arch x64
        ; mov r8, QWORD [rsp+56]
        ; imul r8d, DWORD [r8+chain::depth_offset()], LEVEL
        ; add rsp, r8);
}
