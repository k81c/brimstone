//! Generated code for calls between compiled functions. `jit_bridge/chain.rs`
//! describes the protocol and owns the table of callees.

use dynasmrt::{DynamicLabel, DynasmApi, DynasmLabelApi, dynasm, x64::X64Relocation};

use super::{JitHelperResult, assembler::VecAssembler};
use crate::runtime::{
    HeapItemKind, Value,
    bytecode::{
        function::{
            BytecodeFunction, CLOSURE_FUNCTION_OFFSET, CLOSURE_SCOPE_OFFSET,
            FUNCTION_CACHES_OFFSET, FUNCTION_CONSTANT_TABLE_OFFSET, FUNCTION_NUM_REGISTERS_OFFSET,
        },
        vm::jit_bridge::{
            self,
            chain::{
                self, CHAIN_APPLY, CHAIN_CALL, CHAIN_INLINABLE, CHAIN_SLOTS, CHAIN_STRICT,
                ChainEntry, NO_SLOT,
            },
        },
    },
};

type Assembler = VecAssembler<X64Relocation>;

/// Set in the packed argument count if the site no longer needs to record calls
/// for an inline plan.
pub(super) const SETTLED: i32 = 1 << 16;

/// Set there by the shared code while the arguments are the elements of an array,
/// which unlike registers are in ascending order.
const ASCENDING: i32 = 1 << 17;

/// Set there if the site reads a getter. Its helper records it.
pub(super) const GETTER: i32 = 1 << 18;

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
    /// Offset in the bytecode of the instruction after the call.
    pub successor_pc: usize,
    pub successor: DynamicLabel,
}

/// Bytes of the jump to the successor. The code for a miss follows it.
const SUCCESS_JUMP: i32 = 5;

/// Call the function in a register if it is compiled, and go on at the successor
/// when it has returned. Falls through with nothing changed otherwise. `jump`
/// emits a jump to the shared routine. Returns the offset of the packed argument
/// count, for `SETTLED` to be set later.
pub(super) fn emit_call(
    ops: &mut Assembler,
    site: &Site,
    jump: impl FnOnce(&mut Assembler),
) -> usize {
    let Site { dest, function, argv, .. } = *site;
    let undefined = Value::undefined().as_raw_bits() as i64;
    let return_pc = (BytecodeFunction::BYTECODE_DATA_OFFSET + site.successor_pc) as i32;
    let packed = site.argc | if site.settled { SETTLED } else { 0 };
    dynasm!(ops ; .arch x64 ; mov r10, QWORD [rcx+function]);
    match site.receiver {
        Some(receiver) => dynasm!(ops ; mov r11, QWORD [rcx+receiver]),
        None => dynasm!(ops ; mov r11, QWORD undefined),
    }
    dynasm!(ops
        ; lea r8, [rcx+argv]
        ; mov DWORD [r13+chain::argc_offset()], packed);
    let packed_offset = ops.offset().0 - 4;
    dynasm!(ops
        ; mov DWORD [r13+chain::dest_offset()], dest
        ; mov DWORD [r13+chain::return_pc_offset()], return_pc
        ; lea rax, [>returned]);
    jump(ops);
    let start = ops.offset().0;
    let successor = site.successor;
    dynasm!(ops ; returned: ; jmp =>successor);
    assert_eq!(ops.offset().0 - start, SUCCESS_JUMP as usize);
    packed_offset
}

/// The part of a call that does not depend on the site, in the code that all functions
/// share.
///
/// In: RCX frame, EDX budget, R10 callee, R11 receiver, R8 address of the first
/// argument (the others are below it), RAX where the callee returns to, and the
/// scratch fields of the helper result in R13. Jumps `SUCCESS_JUMP` bytes behind RAX
/// if the call has to go through the helper. RBX is a copy of RCX between
/// instructions, and R14 is free.
pub(super) fn emit_call_routine(ops: &mut Assembler) {
    let closure_kind = HeapItemKind::ClosureObject as i8;
    let shape_kind = HeapItemKind::Shape as i8;
    let undefined = Value::undefined().as_raw_bits() as i64;
    let null = Value::null().as_raw_bits() as i64;
    let empty = Value::empty().as_raw_bits() as i64;
    let array_kind = HeapItemKind::ArrayObject as i8;
    let dense_kind = HeapItemKind::DenseArrayProperties as i8;
    let mask = CHAIN_SLOTS as i32 - 1;
    let function_offset = CLOSURE_FUNCTION_OFFSET as i32;
    let scope_offset = CLOSURE_SCOPE_OFFSET as i32;
    let constants_offset = FUNCTION_CONSTANT_TABLE_OFFSET as i32;
    let caches_offset = FUNCTION_CACHES_OFFSET as i32;
    let bytecode_offset = BytecodeFunction::BYTECODE_DATA_OFFSET as i32;
    let sp_offset = jit_bridge::vm_sp_offset();
    dynasm!(ops
        ; .arch x64
        ; ->chain_call:
        ; mov r14d, edx
        ; look_up:
        ; mov r9, r10 ; shr r9, BYTE 48 ; test r9d, r9d ; jnz >miss
        ; mov r9, QWORD [r10]
        ; cmp BYTE [r9+16], closure_kind ; jne >miss
        ; mov r9, QWORD [r10+function_offset]
        ; mov rdx, r9 ; shr rdx, BYTE 4 ; and edx, mask ; shl edx, BYTE 6
        ; mov rbx, QWORD [r12+chain::table_offset()]
        ; cmp QWORD [rbx+rdx+entry!(function)], r9 ; je >found
        // Its other place.
        ; xor edx, BYTE 64
        ; cmp QWORD [rbx+rdx+entry!(function)], r9 ; jne >miss
        ; found:
        ; add rdx, rbx
        ; mov ebx, DWORD [r13+chain::depth_offset()]
        ; cmp ebx, DWORD [r13+chain::limit_offset()] ; jae >miss
        ; movzx ebx, WORD [rdx+entry!(flags)]
        ; test bl, BYTE (CHAIN_CALL | CHAIN_APPLY) as i8 ; jnz >reflective
        ; test bl, BYTE CHAIN_INLINABLE as i8 ; jz >settled
        ; test DWORD [r13+chain::argc_offset()], SETTLED ; jz >unsettled
        ; settled:
        // A sloppy function needs an object receiver.
        ; test bl, BYTE CHAIN_STRICT as i8 ; jnz >receiver
        ; mov rbx, r11 ; shr rbx, BYTE 48 ; test ebx, ebx ; jnz >not_pointer
        ; mov rbx, QWORD [r11]
        ; cmp BYTE [rbx+16], shape_kind ; jb >receiver
        ; miss:
        ; mov rbx, rcx
        ; mov edx, r14d
        ; add rax, BYTE SUCCESS_JUMP as i8
        ; jmp rax
        ; not_pointer:
        ; mov rbx, QWORD undefined ; cmp r11, rbx ; je >global
        ; mov rbx, QWORD null ; cmp r11, rbx ; jne <miss
        ; global:
        ; mov r11, QWORD [rdx+entry!(global_object)]
        ; receiver:
        // Reserve the frame.
        ; movzx ebx, WORD [r13+chain::argc_offset()]
        ; movzx r9d, WORD [rdx+entry!(num_parameters)]
        ; cmp ebx, r9d ; cmovb ebx, r9d
        ; mov r9d, DWORD [rdx+entry!(num_registers)]
        ; lea rbx, [rbx+r9+9]
        ; neg rbx
        ; mov r9, QWORD [r12+sp_offset]
        ; lea r9, [r9+rbx*8]
        ; cmp r9, QWORD [r12+jit_bridge::vm_stack_limit_offset()] ; jb <miss
        // Nothing can fail from here on. R9 is the new stack pointer.
        ; mov QWORD [r12+sp_offset], r9
        ; inc DWORD [rdx+entry!(calls)]
        // What the return restores: the code of the caller and its slot.
        ; mov ebx, DWORD [r13+chain::last_slot_offset()]
        ; shl rbx, BYTE 32
        ; or rbx, QWORD [r13+chain::code_id_offset()]
        ; push rbx
        ; push rax
        ; inc DWORD [r13+chain::depth_offset()]
        ; mov DWORD [r13+chain::last_slot_offset()], NO_SLOT as i32
        ; mov ebx, DWORD [rdx+entry!(num_registers)]
        ; lea rax, [r9+rbx*8]
        ; mov rbx, QWORD undefined
        ; movq xmm0, rbx
        ; punpcklqdq xmm0, xmm0
        // An odd count also writes the saved frame pointer, which comes next.
        ; cmp r9, rax ; jae >registers_done
        ; registers:
        ; movups [r9], xmm0
        ; add r9, BYTE 16
        ; cmp r9, rax ; jb <registers
        ; registers_done:
        ; mov QWORD [rax], rcx
        ; mov rbx, QWORD [rcx+48]
        ; mov rbx, QWORD [rbx+function_offset]
        ; movsxd r9, DWORD [r13+chain::return_pc_offset()] ; add rbx, r9
        ; mov QWORD [rax+8], rbx
        ; movsxd rbx, DWORD [r13+chain::dest_offset()] ; add rbx, rcx
        ; mov QWORD [rax+16], rbx
        ; mov rbx, QWORD [r10+scope_offset] ; mov QWORD [rax+24], rbx
        ; mov rbx, QWORD [r10+function_offset]
        ; mov r9, QWORD [rbx+constants_offset] ; mov QWORD [rax+32], r9
        ; mov r9, QWORD [rbx+caches_offset] ; mov QWORD [rax+40], r9
        ; mov QWORD [rax+48], r10
        ; add rbx, bytecode_offset
        ; mov QWORD [r12+jit_bridge::vm_published_pc_offset()], rbx
        ; movzx ebx, WORD [r13+chain::argc_offset()] ; mov QWORD [rax+56], rbx
        ; mov QWORD [rax+64], r11
        ; movzx r11d, WORD [rdx+entry!(num_parameters)]
        ; sub r11d, ebx
        ; lea r9, [rax+72]
        ; test ebx, ebx ; jz >arguments_done
        ; test DWORD [r13+chain::argc_offset()], ASCENDING ; jnz >elements
        ; arguments:
        ; mov r10, QWORD [r8] ; mov QWORD [r9], r10
        ; sub r8, BYTE 8 ; add r9, BYTE 8
        ; dec ebx ; jnz <arguments
        ; arguments_done:
        ; test r11d, r11d ; jle >missing_done
        ; missing:
        ; movq QWORD [r9], xmm0
        ; add r9, BYTE 8
        ; dec r11d ; jnz <missing
        ; missing_done:
        // Enter it.
        ; mov QWORD [r12+jit_bridge::vm_fp_offset()], rax
        ; mov ebx, DWORD [rdx+entry!(code_id)]
        ; mov QWORD [r13+chain::code_id_offset()], rbx
        ; mov rcx, rax
        ; mov rbx, rax
        ; mov rax, QWORD [rdx+entry!(target)]
        ; mov edx, r14d
        ; jmp rax
        // The site may still get an inline plan. Record the call, then go on, unless
        // the plan is due: then the caller has to be compiled again.
        ; unsettled:
        ; test DWORD [r13+chain::argc_offset()], GETTER ; jnz <miss
        ; sub rsp, BYTE 80
        ; mov QWORD [rsp+32], rcx
        ; mov QWORD [rsp+40], r8
        ; mov QWORD [rsp+48], r10
        ; mov QWORD [rsp+56], r11
        ; mov QWORD [rsp+64], rax
        ; mov QWORD [rsp+72], rdx
        ; mov rcx, r12
        ; mov edx, DWORD [r13+chain::return_pc_offset()]
        ; mov r8, r13
        ; mov rax, QWORD jit_bridge::jit_record_chained_call as *const () as i64
        ; call rax
        ; mov r9d, eax
        ; mov rcx, QWORD [rsp+32]
        ; mov r8, QWORD [rsp+40]
        ; mov r10, QWORD [rsp+48]
        ; mov r11, QWORD [rsp+56]
        ; mov rax, QWORD [rsp+64]
        ; mov rdx, QWORD [rsp+72]
        ; add rsp, BYTE 80
        ; test r9d, r9d ; jz <miss
        ; movzx ebx, WORD [rdx+entry!(flags)]
        ; jmp <settled
        ; elements:
        ; mov r10, QWORD [r8] ; mov QWORD [r9], r10
        ; add r8, BYTE 8 ; add r9, BYTE 8
        ; dec ebx ; jnz <elements
        ; jmp <arguments_done
        // The function is `call` or `apply`: go on with its receiver as the function
        // and its first argument as the receiver.
        ; reflective:
        ; test DWORD [r13+chain::argc_offset()], ASCENDING ; jnz <miss
        ; movzx edx, WORD [r13+chain::argc_offset()]
        ; test edx, edx ; jz <miss
        ; mov r10, r11
        ; mov r11, QWORD [r8]
        ; dec edx
        ; mov WORD [r13+chain::argc_offset()], dx
        ; jz <look_up
        ; sub r8, BYTE 8
        ; test bl, BYTE CHAIN_APPLY as i8 ; jz <look_up
        // The arguments are the elements of a dense array without holes.
        ; mov r8, QWORD [r8]
        ; mov r9, r8 ; shr r9, BYTE 48 ; jnz <miss
        ; mov r9, QWORD [r8]
        ; cmp BYTE [r9+16], array_kind ; jne <miss
        ; mov r8, QWORD [r8+16]
        ; mov r9, QWORD [r8]
        ; cmp BYTE [r9+16], dense_kind ; jne <miss
        ; mov edx, DWORD [r8+8]
        ; cmp edx, 255 ; ja <miss
        ; add r8, BYTE 24
        ; mov WORD [r13+chain::argc_offset()], dx
        ; or DWORD [r13+chain::argc_offset()], ASCENDING
        ; mov r9, QWORD empty
        ; hole:
        ; dec edx ; js <look_up
        ; cmp QWORD [r8+rdx*8], r9 ; jne <hole
        ; jmp <miss);
}

/// Return the value in RAX to the caller, whose frame and code address are on the native
/// stack: the address at RSP, and above it a word with the code ID and slot of the
/// caller. The top bit of the word marks a constructor call.
///
/// The callee's frame is popped before the caller goes on. The marks of the word must
/// not get into `chain_last_slot`, which the next call would push again.
pub(super) fn emit_return_routine(ops: &mut Assembler) {
    let function_offset = CLOSURE_FUNCTION_OFFSET as i32;
    let registers_offset = FUNCTION_NUM_REGISTERS_OFFSET as i32;
    let depth = std::mem::offset_of!(JitHelperResult, chain_depth) as i32;
    let shape_kind = HeapItemKind::Shape as i8;
    dynasm!(ops ; .arch x64);
    if crate::runtime::bytecode::p1::enabled() {
        dynasm!(ops ; inc QWORD [r12+jit_bridge::chain_returns_offset()]);
    }
    dynasm!(ops
        ; test BYTE [rsp+15], BYTE -128 ; jz >ready
        // A constructor returns its receiver unless the value is an object.
        ; mov r8, rax ; shr r8, BYTE 48 ; jnz >receiver
        ; mov r8, QWORD [rax]
        ; cmp BYTE [r8+16], shape_kind ; jb >ready
        ; receiver:
        ; mov rax, QWORD [rcx+64]
        ; ready:
        // The lowest bits of the address of the destination are flags.
        ; mov r8, QWORD [rcx+16]
        ; and r8, BYTE -8
        ; mov QWORD [r8], rax
        ; mov r8, QWORD [rcx+8]
        ; mov QWORD [r12+jit_bridge::vm_published_pc_offset()], r8
        ; mov rcx, QWORD [rcx]
        ; mov rax, QWORD [rcx+48]
        ; mov rax, QWORD [rax+function_offset]
        ; mov eax, DWORD [rax+registers_offset]
        ; shl rax, BYTE 3
        ; mov r8, rcx
        ; sub r8, rax
        ; mov QWORD [r12+jit_bridge::vm_sp_offset()], r8
        ; mov QWORD [r12+jit_bridge::vm_fp_offset()], rcx
        ; dec DWORD [r13+depth]
        ; pop r10
        ; pop rax
        ; btr rax, 63
        ; mov r8, rax ; shr r8, BYTE 32
        ; mov DWORD [r13+chain::last_slot_offset()], r8d
        ; mov eax, eax
        ; mov QWORD [r13+chain::code_id_offset()], rax
        ; mov rbx, rcx
        ; mov r14d, edx
        ; jmp r10);
}
