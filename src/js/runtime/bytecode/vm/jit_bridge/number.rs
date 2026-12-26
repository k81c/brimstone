use super::super::jit_state;
use super::*;

/// Number formatting/parsing operations handled by the builtin
/// inline cache (bit 30, op in the guard field) and by InlinePlan
/// BuiltinCall for the method forms: Number.prototype.toFixed and
/// toString (radix 10) on a number primitive, and the global
/// parseFloat/parseInt/Number/String functions on primitive
/// arguments. The generic path pays the builtin frame plus
/// coercion protocol per call; here the same formatting/parsing
/// runs directly in the helper. Anything needing coercion
/// (Number objects, valueOf, non-primitive arguments, radix
/// other than 10, overflow-precise parseInt) returns None before
/// any side effect, so the generic call runs with full
/// semantics. op: 0 toFixed(1), 1 toString(0), 2 toString(1),
/// 3 parseFloat, 4 parseInt(1), 5 parseInt(2), 6 Number,
/// 7 String, 8 toFixed(0).
pub(super) fn jit_number_to_string_value(mut cx: Context, value: Value) -> Option<Value> {
    if value.is_smi() {
        let text = value.as_smi().to_string();
        return cx.alloc_string(&text).ok().map(|s| *s.as_value());
    }
    let number = value.as_number();
    if number.is_nan() {
        return Some(*cx.names.nan().as_string().as_value());
    }
    if number == 0.0 {
        return Some(*cx.names.zero().as_string().as_value());
    }
    if number.is_infinite() {
        return Some(if number > 0.0 {
            *cx.names.infinity().as_string().as_value()
        } else {
            *cx.names.negative_infinity_literal().as_string().as_value()
        });
    }
    let text = crate::runtime::type_utilities::number_to_string(number);
    cx.alloc_string(&text).ok().map(|s| *s.as_value())
}

/// Borrow the units only during parsing. No GC may run between
/// flattening the string and consuming its bytes.
fn jit_ascii_flat(cx: Context, value: Value) -> Option<HeapPtr<FlatString>> {
    use crate::common::string::StringWidth;
    if !value.is_string() {
        return None;
    }
    let flat = value.to_handle(cx).as_string().flatten().ok()?;
    (flat.width() == StringWidth::OneByte && flat.as_one_byte_slice().is_ascii()).then_some(flat)
}

fn jit_skip_ascii_whitespace(units: &[u8], mut i: usize) -> usize {
    while i < units.len() && matches!(units[i], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
        i += 1;
    }
    i
}

/// parseFloat subset: leading ASCII whitespace, optional sign,
/// Infinity or a decimal literal prefix. The maximal valid
/// prefix is exactly what parseFloat consumes; conversion of
/// that prefix through Rust's parser is correctly rounded,
/// matching the generic lexer. No valid prefix is NaN.
fn jit_parse_float_units(units: &[u8]) -> Option<f64> {
    let mut i = jit_skip_ascii_whitespace(units, 0);
    let start = i;
    if i < units.len() && (units[i] == b'+' || units[i] == b'-') {
        i += 1;
    }
    if units[i..].starts_with(b"Infinity") {
        return Some(if units[start] == b'-' {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    let mut digits = 0usize;
    while i < units.len() && units[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < units.len() && units[i] == b'.' {
        i += 1;
        while i < units.len() && units[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return Some(f64::NAN);
    }
    if i < units.len() && (units[i] == b'e' || units[i] == b'E') {
        let mut j = i + 1;
        if j < units.len() && (units[j] == b'+' || units[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < units.len() && units[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            i = j;
        }
    }
    std::str::from_utf8(&units[start..i])
        .ok()?
        .parse::<f64>()
        .ok()
}

/// Number(string) subset: trimmed empty/Infinity/decimal, plus
/// unsigned 0x/0o/0b integer literals. Full consumption is
/// required; anything else is NaN in the generic path too, but
/// only the shapes validated here are answered directly.
fn jit_number_from_string_units(units: &[u8]) -> Option<f64> {
    let start = jit_skip_ascii_whitespace(units, 0);
    let mut end = units.len();
    while end > start && matches!(units[end - 1], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
        end -= 1;
    }
    let units = &units[start..end];
    if units.is_empty() {
        return Some(0.0);
    }
    // Non-decimal integer literals take no sign.
    if units.len() > 2
        && units[0] == b'0'
        && matches!(units[1], b'x' | b'X' | b'o' | b'O' | b'b' | b'B')
    {
        let radix = match units[1] {
            b'x' | b'X' => 16u64,
            b'o' | b'O' => 8,
            _ => 2,
        };
        let mut value: u64 = 0;
        for &byte in &units[2..] {
            let digit = (byte as char).to_digit(radix as u32)? as u64;
            value = value.checked_mul(radix)?.checked_add(digit)?;
        }
        return Some(value as f64);
    }
    let mut i = 0usize;
    if units[i] == b'+' || units[i] == b'-' {
        i += 1;
    }
    if &units[i..] == b"Infinity" {
        return Some(if units[0] == b'-' {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }
    let mut digits = 0usize;
    while i < units.len() && units[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < units.len() && units[i] == b'.' {
        i += 1;
        while i < units.len() && units[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return Some(f64::NAN);
    }
    if i < units.len() && (units[i] == b'e' || units[i] == b'E') {
        i += 1;
        if i < units.len() && (units[i] == b'+' || units[i] == b'-') {
            i += 1;
        }
        let exp_start = i;
        while i < units.len() && units[i].is_ascii_digit() {
            i += 1;
        }
        if i == exp_start {
            return Some(f64::NAN);
        }
    }
    if i != units.len() {
        return Some(f64::NAN);
    }
    std::str::from_utf8(units).ok()?.parse::<f64>().ok()
}

pub(super) fn jit_number_op(
    vm: &mut VM,
    receiver: Value,
    arg0: Value,
    arg1: Value,
    op: usize,
) -> Option<Value> {
    let mut cx = vm.cx();
    handle_scope_guard!(cx);
    match op {
        // toFixed: number primitive, SMI/undefined digits.
        0 | 8 => {
            if !receiver.is_number() {
                return None;
            }
            let digits = if op == 8 || arg0.is_undefined() {
                0u8
            } else if arg0.is_smi() && (0..=100).contains(&arg0.as_smi()) {
                arg0.as_smi() as u8
            } else {
                return None;
            };
            let number = receiver.as_number();
            if !number.is_finite() || number.abs() >= 1e21 {
                return jit_number_to_string_value(cx, receiver);
            }
            let mut buf = ryu_js::Buffer::new();
            let text = buf.format_to_fixed(number.abs(), digits);
            // -0 formats as zero, but a negative value rounded to zero keeps its sign.
            if number < 0.0 {
                cx.alloc_string(&format!("-{text}"))
                    .ok()
                    .map(|s| *s.as_value())
            } else {
                cx.alloc_string(text).ok().map(|s| *s.as_value())
            }
        }
        // toString: number primitive, radix undefined/10 only.
        1 | 2 => {
            if !receiver.is_number() {
                return None;
            }
            if op == 2 && !arg0.is_undefined() && !(arg0.is_smi() && arg0.as_smi() == 10) {
                return None;
            }
            jit_number_to_string_value(cx, receiver)
        }
        3 => {
            let flat = jit_ascii_flat(cx, arg0)?;
            let units = flat.as_one_byte_slice();
            jit_parse_float_units(units).map(Value::number)
        }
        4 | 5 => {
            let mut radix = if op == 4 || arg1.is_undefined() {
                0i32
            } else if arg1.is_smi() {
                arg1.as_smi()
            } else {
                return None;
            };
            let flat = jit_ascii_flat(cx, arg0)?;
            let units = flat.as_one_byte_slice();
            let mut i = jit_skip_ascii_whitespace(units, 0);
            let mut is_negative = false;
            if i < units.len() && (units[i] == b'-' || units[i] == b'+') {
                is_negative = units[i] == b'-';
                i += 1;
            }
            let mut strip_prefix = true;
            if radix != 0 {
                if !(2..=36).contains(&radix) {
                    return Some(Value::number(f64::NAN));
                }
                if radix != 16 {
                    strip_prefix = false;
                }
            } else {
                radix = 10;
            }
            if strip_prefix
                && i + 1 < units.len()
                && units[i] == b'0'
                && matches!(units[i + 1], b'x' | b'X')
            {
                i += 2;
                radix = 16;
            }
            let mut value: u64 = 0;
            let mut has_digits = false;
            while i < units.len() {
                let Some(digit) = (units[i] as char).to_digit(radix as u32) else {
                    break;
                };
                // Overflow needs the generic precise parser.
                value = value
                    .checked_mul(radix as u64)?
                    .checked_add(u64::from(digit))?;
                has_digits = true;
                i += 1;
            }
            if !has_digits {
                return Some(Value::number(f64::NAN));
            }
            let value = value as f64;
            Some(Value::number(if is_negative { -value } else { value }))
        }
        6 => {
            if arg0.is_number() {
                Some(arg0)
            } else if arg0.is_string() {
                let flat = jit_ascii_flat(cx, arg0)?;
                let units = flat.as_one_byte_slice();
                jit_number_from_string_units(units).map(Value::number)
            } else if arg0.is_bool() {
                Some(Value::smi(i32::from(arg0.as_bool())))
            } else if arg0.is_null() {
                Some(Value::smi(0))
            } else if arg0.is_undefined() {
                Some(Value::number(f64::NAN))
            } else {
                None
            }
        }
        7 => {
            if arg0.is_string() {
                Some(arg0)
            } else if arg0.is_number() {
                jit_number_to_string_value(cx, arg0)
            } else if arg0.is_bool() || arg0.is_null() || arg0.is_undefined() {
                let text = if arg0.is_bool() {
                    if arg0.as_bool() { "true" } else { "false" }
                } else if arg0.is_null() {
                    "null"
                } else {
                    "undefined"
                };
                cx.alloc_string(text).ok().map(|s| *s.as_value())
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Generated-code entry for the number/global inline cache
/// (bit 30). offsets1 packs dest|receiver, offsets2 packs argv
/// and the op. Returns 0 for the generic call, else
/// jit_done_status.
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_number_call(
    vm: *mut VM,
    offsets1: u64,
    offsets2: u64,
) -> u32 {
    let _scope = JitHelperHandleScope::new(unsafe { &*vm }.cx(), std::ptr::null_mut());
    let vm = unsafe { &mut *vm };
    let epoch = current_epoch(vm);
    let fp = vm.fp() as *mut u8;
    let read = |offset: u64| unsafe { *(fp.offset(offset as u32 as i32 as isize) as *const Value) };
    let receiver = read(offsets1 >> 32);
    let argv = offsets2 as u32 as i32;
    let arg0 = read(offsets2);
    let arg1 = unsafe { *(fp.offset((argv - 8) as isize) as *const Value) };
    let op = (offsets2 >> 32) as usize;
    match jit_number_op(vm, receiver, arg0, arg1, op) {
        Some(result) => {
            // Fresh fp: allocation in the op may have moved it.
            let fp = vm.fp() as *mut u8;
            unsafe {
                *(fp.offset(offsets1 as u32 as i32 as isize) as *mut Value) = result;
            }
            jit_done_status(vm, epoch)
        }
        None => 0,
    }
}

fn jit_fill_number_ic(vm: &mut VM, code_id: u64, pc: u32, function: Value, op: usize) {
    if code_id < 0xff_ffff {
        let slot = jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = jit_state::IcEntry {
            key: (code_id << 32) | u64::from(pc),
            shape: 0,
            proto: function.as_raw_bits() as usize,
            guard: op,
            location: 1 << 30,
            _pad: 0,
        };
    }
}

/// First-call path for Number.prototype.toFixed/toString.
pub(super) fn jit_try_number_method<W: Width>(
    vm: &mut VM,
    instr: &CallWithReceiverInstruction<W>,
    code_id: u64,
    pc: u32,
) -> bool {
    use crate::runtime::intrinsics::rust_runtime::{RuntimeFunction, is_builtin_function};
    if vm.cx().options.jit_read_tier.is_some() {
        return false;
    }
    let argc = instr.argc().value().to_usize();
    let function = vm.read_register(instr.function());
    let realm = Some(vm.closure().realm_ptr());
    let op = if is_builtin_function(function, RuntimeFunction::NumberPrototype_to_fixed, realm) {
        match argc {
            0 => 8,
            1 => 0,
            _ => return false,
        }
    } else if is_builtin_function(function, RuntimeFunction::NumberPrototype_to_string, realm) {
        match argc {
            0 => 1,
            1 => 2,
            _ => return false,
        }
    } else {
        return false;
    };
    let receiver = vm.read_register(instr.receiver());
    let arg0 = if argc >= 1 {
        vm.read_register(instr.argv())
    } else {
        Value::undefined()
    };
    let Some(result) = jit_number_op(vm, receiver, arg0, Value::undefined(), op) else {
        return false;
    };
    jit_fill_number_ic(vm, code_id, pc, vm.read_register(instr.function()), op);
    vm.write_register(instr.dest(), result);
    true
}

/// First-call path for the global parseFloat/parseInt/Number/
/// String functions at a plain Call site.
pub(super) fn jit_try_number_global<W: Width>(
    vm: &mut VM,
    instr: &CallInstruction<W>,
    code_id: u64,
    pc: u32,
) -> bool {
    use crate::runtime::intrinsics::rust_runtime::{RuntimeFunction, is_builtin_function};
    if vm.cx().options.jit_read_tier.is_some() {
        return false;
    }
    let argc = instr.argc().value().to_usize();
    let function = vm.read_register(instr.function());
    let realm = Some(vm.closure().realm_ptr());
    let op = if is_builtin_function(function, RuntimeFunction::global_object_parse_float, realm) {
        if argc != 1 {
            return false;
        }
        3
    } else if is_builtin_function(function, RuntimeFunction::global_object_parse_int, realm) {
        match argc {
            1 => 4,
            2 => 5,
            _ => return false,
        }
    } else if is_builtin_function(function, RuntimeFunction::NumberConstructor_construct, realm) {
        if argc != 1 {
            return false;
        }
        6
    } else if is_builtin_function(function, RuntimeFunction::StringConstructor_construct, realm) {
        if argc != 1 {
            return false;
        }
        7
    } else {
        return false;
    };
    let arg0 = vm.read_register(instr.argv());
    let arg1 = if argc >= 2 {
        let argv_offset = instr.argv().value().to_isize() * 8;
        unsafe { *((vm.fp() as *mut u8).offset(argv_offset - 8) as *const Value) }
    } else {
        Value::undefined()
    };
    let Some(result) = jit_number_op(vm, Value::undefined(), arg0, arg1, op) else {
        return false;
    };
    jit_fill_number_ic(vm, code_id, pc, vm.read_register(instr.function()), op);
    vm.write_register(instr.dest(), result);
    true
}
