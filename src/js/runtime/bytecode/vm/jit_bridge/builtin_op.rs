//! Direct implementations of common Math, String and Array builtins.
//!
//! Each operation accepts only arguments whose conversion runs no user code
//! and returns None before any side effect for everything else, so the generic
//! call keeps coercion order, exceptions and overrides.

use std::sync::OnceLock;

use memchr::memmem;
use rand::Rng;

use super::super::jit_state;
use super::*;
use crate::{
    common::{math::f64_to_wrapping_u32, string::StringWidth},
    runtime::{
        intrinsics::rust_runtime::{RuntimeFunction, is_builtin_function},
        string_value::FlatString,
    },
};

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(u8)]
pub(super) enum BuiltinOp {
    MathSqrt,
    MathRound,
    MathSign,
    MathClz32,
    MathImul,
    MathMax,
    MathMin,
    MathRandom,
    StringFromCharCode,
    StringCharAt,
    StringIndexOf,
    StringIncludes,
    StringStartsWith,
    StringEndsWith,
    StringSlice,
    StringSubstring,
    ArrayIsArray,
    ArrayIndexOf,
    ArrayIncludes,
    ArraySlice,
}

use BuiltinOp::*;

/// Runtime function, operation, and the argument counts the operation takes.
const OPS: &[(RuntimeFunction, BuiltinOp, std::ops::RangeInclusive<usize>)] = &[
    (RuntimeFunction::MathObject_sqrt, MathSqrt, 1..=1),
    (RuntimeFunction::MathObject_round, MathRound, 1..=1),
    (RuntimeFunction::MathObject_sign, MathSign, 1..=1),
    (RuntimeFunction::MathObject_clz32, MathClz32, 1..=1),
    (RuntimeFunction::MathObject_imul, MathImul, 2..=2),
    (RuntimeFunction::MathObject_max, MathMax, 1..=2),
    (RuntimeFunction::MathObject_min, MathMin, 1..=2),
    (RuntimeFunction::MathObject_random, MathRandom, 0..=0),
    (RuntimeFunction::StringConstructor_from_char_code, StringFromCharCode, 1..=1),
    (RuntimeFunction::StringPrototype_char_at, StringCharAt, 0..=1),
    (RuntimeFunction::StringPrototype_index_of, StringIndexOf, 1..=2),
    (RuntimeFunction::StringPrototype_includes, StringIncludes, 1..=2),
    (RuntimeFunction::StringPrototype_starts_with, StringStartsWith, 1..=2),
    (RuntimeFunction::StringPrototype_ends_with, StringEndsWith, 1..=2),
    (RuntimeFunction::StringPrototype_slice, StringSlice, 0..=2),
    (RuntimeFunction::StringPrototype_substring, StringSubstring, 0..=2),
    (RuntimeFunction::ArrayConstructor_is_array, ArrayIsArray, 1..=1),
    (RuntimeFunction::ArrayPrototype_index_of, ArrayIndexOf, 1..=2),
    (RuntimeFunction::ArrayPrototype_includes, ArrayIncludes, 1..=2),
    (RuntimeFunction::ArrayPrototype_slice, ArraySlice, 0..=2),
];

/// Index into OPS by runtime function ID. IDs past the end have no entry.
pub(super) fn op_index(id: RuntimeFunctionId) -> Option<usize> {
    static TABLE: OnceLock<Box<[u8]>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let len = OPS
            .iter()
            .map(|(function, ..)| function.to_id())
            .max()
            .unwrap() as usize
            + 1;
        let mut table = vec![u8::MAX; len].into_boxed_slice();
        for (index, (function, ..)) in OPS.iter().enumerate() {
            table[usize::from(function.to_id())] = index as u8;
        }
        table
    });
    let index = *table.get(usize::from(id))?;
    (index != u8::MAX).then_some(usize::from(index))
}

/// An index argument that needs no conversion. None for undefined, Err for
/// anything the generic call has to convert.
fn index_arg(value: Value) -> Result<Option<i64>, ()> {
    if value.is_undefined() {
        Ok(None)
    } else if value.is_smi() {
        Ok(Some(i64::from(value.as_smi())))
    } else {
        Err(())
    }
}

/// Position argument clamped to 0..=len.
fn clamped(value: Value, default: u32, len: u32) -> Option<u32> {
    let index = index_arg(value).ok()?;
    Some(index.map_or(default, |index| index.clamp(0, i64::from(len)) as u32))
}

/// Relative index argument, where a negative one counts from the end.
fn relative(value: Value, default: u32, len: u32) -> Option<u32> {
    let index = index_arg(value).ok()?;
    Some(index.map_or(default, |index| {
        let index = if index < 0 {
            index + i64::from(len)
        } else {
            index
        };
        index.clamp(0, i64::from(len)) as u32
    }))
}

fn flat(value: Value) -> Option<HeapPtr<FlatString>> {
    value
        .is_string()
        .then(|| value.as_string())?
        .as_flat_if_available()
}

/// Substring search for a non-empty needle. Preparing a memmem search costs
/// more than most short searches, so check a few first-byte candidates before.
fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    let mut start = 0;
    for _ in 0..16 {
        start += memchr::memchr(needle[0], &haystack[start..])?;
        if haystack[start..].starts_with(needle) {
            return Some(start);
        }
        start += 1;
    }
    memmem::find(&haystack[start..], needle).map(|index| index + start)
}

/// Index of the first occurrence of `pattern` at or after `from`.
fn find(text: HeapPtr<FlatString>, pattern: HeapPtr<FlatString>, from: u32) -> Option<Option<u32>> {
    let start = from as usize;
    if pattern.len() == 0 {
        return Some(Some(from));
    }
    let found = match (text.width(), pattern.width()) {
        (StringWidth::OneByte, StringWidth::OneByte) => {
            let haystack = &text.as_one_byte_slice()[start..];
            find_bytes(haystack, pattern.as_one_byte_slice()).map(|index| index + start)
        }
        (StringWidth::TwoByte, StringWidth::TwoByte) => super::regexp::jit_literal_find(
            text.as_two_byte_slice(),
            pattern.as_two_byte_slice(),
            start,
        ),
        (StringWidth::TwoByte, StringWidth::OneByte) => {
            let needle: Vec<u16> = pattern
                .as_one_byte_slice()
                .iter()
                .map(|unit| u16::from(*unit))
                .collect();
            super::regexp::jit_literal_find(text.as_two_byte_slice(), &needle, start)
        }
        (StringWidth::OneByte, StringWidth::TwoByte) => return None,
    };
    Some(found.map(|index| index as u32))
}

/// Whether `pattern` occurs in `text` at `start`. The range must be in bounds.
fn matches_at(text: HeapPtr<FlatString>, pattern: HeapPtr<FlatString>, start: u32) -> bool {
    let start = start as usize;
    let end = start + pattern.len() as usize;
    match (text.width(), pattern.width()) {
        (StringWidth::OneByte, StringWidth::OneByte) => {
            text.as_one_byte_slice()[start..end] == *pattern.as_one_byte_slice()
        }
        (StringWidth::TwoByte, StringWidth::TwoByte) => {
            text.as_two_byte_slice()[start..end] == *pattern.as_two_byte_slice()
        }
        _ => (0..pattern.len())
            .all(|i| text.code_unit_at(start as u32 + i) == pattern.code_unit_at(i)),
    }
}

/// String of one code unit, reusing the VM's cached unit strings.
fn unit_string(vm: &mut VM, unit: u16) -> Option<Value> {
    if let Some(Some(cached)) = vm.jit.string_units.get(usize::from(unit)) {
        return Some(cached.as_string().into());
    }
    let cx = vm.cx();
    handle_scope_guard!(cx);
    let string = FlatString::from_code_unit(cx, unit).ok()?;
    if let Some(slot) = vm.jit.string_units.get_mut(usize::from(unit)) {
        *slot = Some(*string);
    }
    Some((*string.as_string()).into())
}

/// Substring of a flat string. The range must be in bounds and ordered.
fn substring(vm: &mut VM, text: HeapPtr<FlatString>, start: u32, end: u32) -> Option<Value> {
    if start == end {
        return Some((*vm.cx().names.empty_string().as_string()).into());
    }
    if start == 0 && end == text.len() {
        return Some(text.as_string().into());
    }
    if end - start == 1 {
        return unit_string(vm, text.code_unit_at(start));
    }
    let cx = vm.cx();
    handle_scope_guard!(cx);
    let result = text.to_handle().substring(cx, start, end).ok()?;
    Some((*result.as_string()).into())
}

fn math_max_min(args: &[Value], max: bool) -> Option<Value> {
    let &[left, right] = args else {
        return args[0].is_number().then_some(args[0]);
    };
    if left.is_smi() && right.is_smi() {
        return Some(if (left.as_smi() < right.as_smi()) == max {
            right
        } else {
            left
        });
    }
    if !left.is_number() || !right.is_number() {
        return None;
    }
    let (a, b) = (left.as_number(), right.as_number());
    Some(if a.is_nan() || b.is_nan() {
        Value::number(f64::NAN)
    } else if a == b {
        // Only zeros are equal without being identical.
        if a.is_sign_negative() == max {
            right
        } else {
            left
        }
    } else if (a < b) == max {
        right
    } else {
        left
    })
}

/// Math.round rounds ties up, unlike f64::round.
fn math_round(n: f64) -> f64 {
    if n >= 0.0 || n.fract() != -0.5 {
        n.round()
    } else {
        n.ceil()
    }
}

/// Search the dense elements of an array for `needle`. `same_value_zero`
/// selects the comparison of includes, otherwise that of indexOf. None if the
/// result depends on the prototype chain or needs a comparison that allocates.
fn array_find(
    receiver: Value,
    needle: Value,
    from: Value,
    same_value_zero: bool,
) -> Option<Option<u32>> {
    let elements = dense_array(receiver)?;
    let len = elements.len();
    let from = relative(from, 0, len)?;
    let is_number = needle.is_number();
    let is_nan = is_number && needle.as_number().is_nan();
    let string = if needle.is_string() {
        Some(flat(needle)?)
    } else {
        None
    };
    if string.is_none() && needle.is_pointer() && !needle.is_object() && !needle.is_symbol() {
        // BigInts compare by value.
        return None;
    }
    for index in from..len {
        let element = elements.get_unchecked(index);
        if element.is_empty() {
            return None;
        }
        let found = if is_number {
            element.is_number()
                && if is_nan {
                    same_value_zero && element.as_number().is_nan()
                } else {
                    element.as_number() == needle.as_number()
                }
        } else if let Some(string) = string {
            element.is_string() && {
                let element = flat(element)?;
                element.len() == string.len() && matches_at(element, string, 0)
            }
        } else {
            element.as_raw_bits() == needle.as_raw_bits()
        };
        if found {
            return Some(Some(index));
        }
    }
    Some(None)
}

fn dense_array(
    value: Value,
) -> Option<HeapPtr<crate::runtime::array_properties::DenseArrayProperties>> {
    if !value.is_pointer() || value.as_pointer().shape().kind() != HeapItemKind::ArrayObject {
        return None;
    }
    value.as_object().array_properties().as_dense_opt()
}

fn array_slice(vm: &mut VM, receiver: Value, start: Value, end: Value) -> Option<Value> {
    let elements = dense_array(receiver)?;
    let len = elements.len();
    let start = relative(start, 0, len)?;
    let count = relative(end, len, len)?.saturating_sub(start);
    if (start..start + count).any(|index| elements.get_unchecked(index).is_empty()) {
        return None;
    }
    let cx = vm.cx();
    handle_scope_guard!(cx);
    let source = receiver.as_object().to_handle();
    if !fusion_default_species(cx, *source) {
        return None;
    }
    // Allocates, so read the elements again through the handle.
    let result = array_create(cx, u64::from(count), None).ok()?;
    if count != 0 {
        let elements = source.array_properties().as_dense_opt()?;
        let mut copy = result.as_object().array_properties().as_dense_opt()?;
        for index in 0..count {
            copy.set_unchecked(index, elements.get_unchecked(start + index));
        }
    }
    Some(*result.as_object().as_value())
}

fn execute(vm: &mut VM, op: BuiltinOp, receiver: Value, args: &[Value]) -> Option<Value> {
    let arg = |index: usize| args.get(index).copied().unwrap_or(Value::undefined());
    let number = |index: usize| {
        let value = arg(index);
        value.is_number().then(|| value.as_number())
    };
    Some(match op {
        MathSqrt => Value::number(number(0)?.sqrt()),
        MathRound if arg(0).is_smi() => arg(0),
        MathRound => Value::number(math_round(number(0)?)),
        MathSign => {
            let n = number(0)?;
            Value::number(if n == 0.0 || n.is_nan() {
                n
            } else {
                n.signum()
            })
        }
        MathClz32 => Value::smi(f64_to_wrapping_u32(number(0)?).leading_zeros() as i32),
        MathImul => Value::smi(
            f64_to_wrapping_u32(number(0)?).wrapping_mul(f64_to_wrapping_u32(number(1)?)) as i32,
        ),
        MathMax => math_max_min(args, true)?,
        MathMin => math_max_min(args, false)?,
        MathRandom => Value::number(vm.cx().rand.r#gen::<f64>()),
        StringFromCharCode => {
            let unit = f64_to_wrapping_u32(number(0)?) as u16;
            unit_string(vm, unit)?
        }
        StringCharAt => {
            let text = flat(receiver)?;
            let index = index_arg(arg(0)).ok()?.unwrap_or(0);
            if (0..i64::from(text.len())).contains(&index) {
                unit_string(vm, text.code_unit_at(index as u32))?
            } else {
                (*vm.cx().names.empty_string().as_string()).into()
            }
        }
        StringIndexOf | StringIncludes => {
            let (text, pattern) = (flat(receiver)?, flat(arg(0))?);
            let from = clamped(arg(1), 0, text.len())?;
            let found = find(text, pattern, from)?;
            if op == StringIncludes {
                Value::bool(found.is_some())
            } else {
                found.map_or(Value::smi(-1), |index| Value::number(f64::from(index)))
            }
        }
        StringStartsWith => {
            let (text, pattern) = (flat(receiver)?, flat(arg(0))?);
            let start = clamped(arg(1), 0, text.len())?;
            Value::bool(pattern.len() <= text.len() - start && matches_at(text, pattern, start))
        }
        StringEndsWith => {
            let (text, pattern) = (flat(receiver)?, flat(arg(0))?);
            let end = clamped(arg(1), text.len(), text.len())?;
            Value::bool(pattern.len() <= end && matches_at(text, pattern, end - pattern.len()))
        }
        StringSlice => {
            let text = flat(receiver)?;
            let start = relative(arg(0), 0, text.len())?;
            let end = relative(arg(1), text.len(), text.len())?;
            substring(vm, text, start.min(end), end)?
        }
        StringSubstring => {
            let text = flat(receiver)?;
            let start = clamped(arg(0), 0, text.len())?;
            let end = clamped(arg(1), text.len(), text.len())?;
            substring(vm, text, start.min(end), start.max(end))?
        }
        ArrayIsArray => {
            let value = arg(0);
            if value.is_object() && value.as_pointer().shape().kind() == HeapItemKind::ProxyObject {
                return None;
            }
            Value::bool(
                value.is_object() && value.as_pointer().shape().kind() == HeapItemKind::ArrayObject,
            )
        }
        ArrayIndexOf => array_find(receiver, arg(0), arg(1), false)?
            .map_or(Value::smi(-1), |index| Value::number(f64::from(index))),
        ArrayIncludes => Value::bool(array_find(receiver, arg(0), arg(1), true)?.is_some()),
        ArraySlice => array_slice(vm, receiver, arg(0), arg(1))?,
    })
}

/// Read up to two arguments. Argument registers are consecutive locals, so
/// the second one sits a slot below `argv`.
unsafe fn read_args(fp: *const u8, argv: isize, argc: usize) -> [Value; 2] {
    let read = |index: usize| {
        if index < argc {
            unsafe { *(fp.offset(argv - 8 * index as isize) as *const Value) }
        } else {
            Value::undefined()
        }
    };
    [read(0), read(1)]
}

/// Generated-code entry for the builtin operation cache (bit 23).
///
/// `offsets1` packs dest|receiver, `offsets2` packs argv and the cached word
/// (OPS index | argument count << 8). Returns 0 for the generic call, else
/// jit_done_status.
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_builtin_op_call(
    vm: *mut VM,
    offsets1: u64,
    offsets2: u64,
) -> u32 {
    let vm = unsafe { &mut *vm };
    let epoch = current_epoch(vm);
    let fp = vm.fp() as *mut u8;
    let receiver = unsafe { *(fp.offset((offsets1 >> 32) as u32 as i32 as isize) as *const Value) };
    let cached = (offsets2 >> 32) as usize;
    let argc = cached >> 8;
    let args = unsafe { read_args(fp, offsets2 as u32 as i32 as isize, argc) };
    let (_, op, _) = &OPS[cached & 0xff];
    let Some(result) = execute(vm, *op, receiver, &args[..argc]) else {
        return 0;
    };
    // Collections update frame slots in place without moving the frame.
    let fp = vm.fp() as *mut u8;
    unsafe { *(fp.offset(offsets1 as u32 as i32 as isize) as *mut Value) = result };
    jit_done_status(vm, epoch)
}

/// First-call path: run the operation and fill the cache for later calls.
pub(super) fn jit_try_builtin_op<W: Width>(
    vm: &mut VM,
    instr: &CallWithReceiverInstruction<W>,
    code_id: u64,
    pc: u32,
) -> bool {
    if vm.cx().options.jit_read_tier.is_some() {
        return false;
    }
    let function = vm.read_register(instr.function());
    let Some(index) = function
        .as_opt::<ClosureObject>()
        .and_then(|closure| closure.function_ptr().runtime_function_id())
        .and_then(op_index)
    else {
        return false;
    };
    let (runtime_function, op, arg_counts) = &OPS[index];
    let argc = instr.argc().value().to_usize();
    if !arg_counts.contains(&argc)
        || !is_builtin_function(function, *runtime_function, Some(vm.closure().realm_ptr()))
    {
        return false;
    }
    let receiver = vm.read_register(instr.receiver());
    let args =
        unsafe { read_args(vm.fp() as *const u8, instr.argv().value().to_isize() * 8, argc) };
    let Some(result) = execute(vm, *op, receiver, &args[..argc]) else {
        return false;
    };
    if code_id < 0xff_ffff {
        let slot = jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = jit_state::IcEntry {
            key: (code_id << 32) | u64::from(pc),
            shape: 0,
            // Read again: the operation may have moved the function.
            proto: vm.read_register(instr.function()).as_raw_bits() as usize,
            guard: index | argc << 8,
            location: 1 << 23,
            _pad: 0,
        };
    }
    vm.write_register(instr.dest(), result);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_operation_is_found_by_its_runtime_function() {
        for (index, (function, ..)) in OPS.iter().enumerate() {
            assert_eq!(op_index(function.to_id()), Some(index));
        }
        assert_eq!(op_index(RuntimeFunction::MathObject_atan2.to_id()), None);
        // Host functions are registered past the builtin IDs.
        assert_eq!(op_index(RuntimeFunctionId::MAX), None);
    }
}
