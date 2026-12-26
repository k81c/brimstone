use super::super::jit_state;
use super::*;

/// Split/join operations handled by the builtin inline cache
/// (bit 28, op in the guard field): String.prototype.split with a
/// primitive string (or undefined) separator and Array.prototype.join
/// over a fast dense array of primitives. The generic split pays the
/// call boundary plus a handle vector and iterator-based find per
/// piece; the generic join builds two concat nodes and a property
/// key per element. Here split scans the flat text directly into
/// pre-sized dense storage and join builds the result in one
/// allocation. Anything not provably equivalent (object separator
/// with @@split, coercions, holes, object/bigint/symbol elements,
/// array-like receivers) returns None before any side effect, so
/// the generic call runs with full semantics. Flattening a concat
/// receiver/separator/element is the only mutation and is not
/// observable. op: 0 split argc 1, 1 split argc 2, 2 join argc 1.
fn jit_split_scan<T: Copy + PartialEq>(
    text: &[T],
    sep: &[T],
    limit: u32,
    pieces: &mut Vec<(u32, u32)>,
) {
    let text_len = text.len() as u32;
    let sep_len = sep.len() as u32;
    let mut from: u32 = 0;
    loop {
        if pieces.len() as u64 + 1 >= u64::from(limit) {
            // Last permitted piece ends at the next separator.
            let end = super::regexp::jit_literal_find(text, sep, from as usize)
                .map_or(text_len, |found| found as u32);
            pieces.push((from, end));
            break;
        }
        match super::regexp::jit_literal_find(text, sep, from as usize) {
            Some(found) => {
                pieces.push((from, found as u32));
                from = found as u32 + sep_len;
                if from > text_len {
                    break;
                }
            }
            None => {
                pieces.push((from, text_len));
                break;
            }
        }
    }
}

pub(super) fn jit_split_op(
    vm: &mut VM,
    receiver: Value,
    separator: Value,
    limit_arg: Value,
    has_limit: bool,
) -> Option<Value> {
    use crate::common::string::StringWidth;
    use crate::runtime::string_value::FlatString;
    let cx = vm.cx();
    handle_scope_guard!(cx);
    if !receiver.is_string() {
        return None;
    }
    if !separator.is_undefined() && !separator.is_string() {
        // Object separators may carry @@split; other primitives
        // need ToString coercion. Both stay generic.
        return None;
    }
    // Limit: ToUint32 for numeric primitives, exactly; anything
    // else (string/bool/null/object coercion) stays generic.
    let limit: u32 = if !has_limit || limit_arg.is_undefined() {
        u32::MAX
    } else if limit_arg.is_smi() {
        limit_arg.as_smi() as u32
    } else if limit_arg.is_number() {
        let number = limit_arg.as_number();
        if !number.is_finite() {
            0
        } else {
            (number.trunc().rem_euclid(4294967296.0)) as u32
        }
    } else {
        return None;
    };
    if limit == 0 {
        let array = array_create(cx, 0, None).ok()?;
        return Some(*array.as_object().as_value());
    }
    if separator.is_undefined() {
        // Handle roots the receiver across the array allocation,
        // which may GC and move it.
        let receiver_handle = receiver.to_handle(cx);
        let array = array_create(cx, 1, None).ok()?;
        let mut dense = array.as_object().array_properties().as_dense_opt()?;
        dense.set_unchecked(0, *receiver_handle.as_string().as_value());
        return Some(*array.as_object().as_value());
    }
    // One handle for the text: substring allocations may GC and
    // move it. Root the separator before flattening the text: that
    // allocation may GC and move the separator string.
    let separator_handle = separator.to_handle(cx);
    let text = receiver
        .to_handle(cx)
        .as_string()
        .flatten_to_handle()
        .ok()?;
    let text_len = text.len();
    let sep_flat = separator_handle.as_string().flatten_to_handle().ok()?;
    let sep_len = sep_flat.len();
    // Piece ranges (start, end) in code units, capped by limit.
    let mut pieces: Vec<(u32, u32)> = Vec::with_capacity(16);
    if sep_len == 0 {
        // Each code unit individually; empty text yields [].
        let count = limit.min(text_len);
        pieces.reserve(count as usize);
        for i in 0..count {
            pieces.push((i, i + 1));
        }
    } else if text_len == 0 {
        pieces.push((0, 0));
    } else if text.width() == StringWidth::OneByte {
        if sep_flat.width() == StringWidth::OneByte {
            jit_split_scan(
                text.as_one_byte_slice(),
                sep_flat.as_one_byte_slice(),
                limit,
                &mut pieces,
            );
        } else {
            let sep_units: Vec<u16> = (0..sep_len).map(|i| sep_flat.code_unit_at(i)).collect();
            if sep_units.iter().any(|&unit| unit > 0xFF) {
                // Separator can never occur in one-byte text.
                pieces.push((0, text_len));
            } else {
                let sep_bytes: Vec<u8> = sep_units.iter().map(|&unit| unit as u8).collect();
                jit_split_scan(text.as_one_byte_slice(), &sep_bytes, limit, &mut pieces);
            }
        }
    } else {
        let sep_units: Vec<u16> = (0..sep_len).map(|i| sep_flat.code_unit_at(i)).collect();
        jit_split_scan(text.as_two_byte_slice(), &sep_units, limit, &mut pieces);
    }
    let array = array_create(cx, pieces.len() as u64, None).ok()?;
    for (index, &(start, end)) in pieces.iter().enumerate() {
        let value = if start == end {
            *cx.names.empty_string().as_string().as_value()
        } else if start == 0 && end == text_len {
            *text.as_value()
        } else if text.width() == StringWidth::OneByte {
            // Re-derive the slice each iteration: the previous
            // substring allocation may have moved the text.
            let slice = &text.as_one_byte_slice()[start as usize..end as usize];
            let substring = FlatString::from_one_byte_slice(cx, slice).ok()?;
            Value::from(substring.as_string())
        } else {
            let substring = text.substring(cx, start, end).ok()?;
            *substring.as_value()
        };
        // Substring allocation may GC; re-fetch dense storage
        // through the rooted array handle each iteration.
        let mut dense = array.as_object().array_properties().as_dense_opt()?;
        dense.set_unchecked(index as u32, value);
    }
    Some(*array.as_object().as_value())
}

pub(super) fn jit_join_op(
    vm: &mut VM,
    receiver: Value,
    separator: Value,
    has_separator: bool,
) -> Option<Value> {
    use crate::common::string::StringWidth;
    use crate::runtime::{string_value::FlatString, type_utilities::number_to_string};
    let cx = vm.cx();
    handle_scope_guard!(cx);
    if !receiver.is_object() {
        return None;
    }
    let object = receiver.as_object();
    if !crate::runtime::array_object::is_fast_dense_array(object) {
        return None;
    }
    // Flat separator only; a concat separator (rare) and coercions
    // stay generic. The comma name is interned flat.
    let separator = if !has_separator || separator.is_undefined() {
        cx.names.comma().as_string().as_flat_if_available()?
    } else if separator.is_string() {
        separator.as_string().as_flat_if_available()?
    } else {
        return None;
    };
    let dense = object.array_properties().as_dense_opt()?;
    let length = dense.len();
    if length == 0 {
        return Some(*cx.names.empty_string().as_string().as_value());
    }
    // Segments borrow flat element strings directly: elements are
    // rooted by the receiver array (itself rooted in the caller
    // frame) and nothing allocates on the GC heap until the final
    // result string, so the pointers cannot move. Concat elements
    // miss to the generic lazy concat chain.
    enum Segment {
        Flat(crate::runtime::HeapPtr<FlatString>),
        Owned(String),
        Static(&'static str),
        Empty,
    }
    let elements = &dense.as_slice()[..length as usize];
    let mut segments: Vec<Segment> = Vec::with_capacity(length as usize);
    let mut total: u64 = u64::from(separator.len()) * u64::from(length - 1);
    let mut two_byte = separator.width() == StringWidth::TwoByte;
    for &element in elements {
        let segment = if element.is_nullish() {
            Segment::Empty
        } else if element.is_string() {
            let flat = element.as_string().as_flat_if_available()?;
            two_byte |= flat.width() == StringWidth::TwoByte;
            total += u64::from(flat.len());
            Segment::Flat(flat)
        } else if element.is_bool() {
            let text = if element.as_bool() { "true" } else { "false" };
            total += text.len() as u64;
            Segment::Static(text)
        } else if element.is_smi() {
            let text = element.as_smi().to_string();
            total += text.len() as u64;
            Segment::Owned(text)
        } else if element.is_number() {
            let text = number_to_string(element.as_number());
            total += text.len() as u64;
            Segment::Owned(text)
        } else {
            // Holes (empty), objects (toString), bigint, symbol:
            // generic path observes them exactly.
            return None;
        };
        segments.push(segment);
        if total > (1 << 23) {
            // Very large results stay with the lazy concat chain
            // instead of one eager buffer.
            return None;
        }
    }
    if length == 1 {
        if let Segment::Flat(flat) = &segments[0] {
            return Some(Value::from(flat.as_string()));
        }
    }
    let result = if !two_byte {
        let mut buf: Vec<u8> = Vec::with_capacity(total as usize);
        for (index, segment) in segments.iter().enumerate() {
            if index > 0 {
                buf.extend_from_slice(separator.as_one_byte_slice());
            }
            match segment {
                Segment::Flat(flat) => buf.extend_from_slice(flat.as_one_byte_slice()),
                Segment::Owned(text) => buf.extend_from_slice(text.as_bytes()),
                Segment::Static(text) => buf.extend_from_slice(text.as_bytes()),
                Segment::Empty => {}
            }
        }
        let flat = FlatString::from_one_byte_slice(cx, &buf).ok()?;
        Value::from(flat.as_string())
    } else {
        let mut buf: Vec<u16> = Vec::with_capacity(total as usize);
        let push_flat = |buf: &mut Vec<u16>, flat: &crate::runtime::HeapPtr<FlatString>| {
            if flat.width() == StringWidth::OneByte {
                buf.extend(flat.as_one_byte_slice().iter().map(|&byte| u16::from(byte)));
            } else {
                buf.extend_from_slice(flat.as_two_byte_slice());
            }
        };
        for (index, segment) in segments.iter().enumerate() {
            if index > 0 {
                push_flat(&mut buf, &separator);
            }
            match segment {
                Segment::Flat(flat) => push_flat(&mut buf, flat),
                Segment::Owned(text) => {
                    buf.extend(text.bytes().map(u16::from));
                }
                Segment::Static(text) => {
                    buf.extend(text.bytes().map(u16::from));
                }
                Segment::Empty => {}
            }
        }
        let code_points: Vec<u32> = buf.iter().map(|&unit| u32::from(unit)).collect();
        let flat = FlatString::from_code_points(cx, &code_points).ok()?;
        *flat.as_value()
    };
    Some(result)
}

/// Object.values/keys/entries fast path (bit 28 ops 3/4/5):
/// own enumerable string-keyed data properties of an ordinary
/// array-mode object with no indexed properties, built directly
/// into dense storage. Symbol keys are skipped (the builtins
/// only report string keys); enumerable accessors, indexed
/// properties, map mode, exotic kinds, and non-object arguments
/// (ToObject coercion / TypeError) return None before any side
/// effect so the generic builtin runs.
fn jit_object_own_op(vm: &mut VM, arg: Value, op: usize) -> Option<Value> {
    let cx = vm.cx();
    handle_scope_guard!(cx);
    if !arg.is_object() {
        return None;
    }
    let object = arg.as_object();
    let props = jit_own_enumerable_data(object)?;
    let props: Vec<_> = props
        .into_iter()
        .filter(|(key, _)| key.is_string())
        .collect();
    // Root keys and values across the result allocation.
    let object_handle = object.to_handle();
    let mut entries: Vec<(Handle<Value>, Handle<Value>)> = Vec::with_capacity(props.len());
    for (key, location) in props {
        let value = object_handle.lookup_location_unchecked(location);
        entries.push((key.to_raw_value().to_handle(cx), value.to_handle(cx)));
    }
    let array = array_create(cx, entries.len() as u64, None).ok()?;
    for (index, (key, value)) in entries.into_iter().enumerate() {
        let element = match op {
            3 => *value,
            4 => *key,
            _ => {
                let pair = array_create(cx, 2, None).ok()?;
                let mut pair_dense = pair.as_object().array_properties().as_dense_opt()?;
                pair_dense.set_unchecked(0, *key);
                pair_dense.set_unchecked(1, *value);
                *pair.as_object().as_value()
            }
        };
        // Pair allocation may GC; re-fetch dense storage through
        // the rooted result handle each iteration.
        let mut dense = array.as_object().array_properties().as_dense_opt()?;
        dense.set_unchecked(index as u32, element);
    }
    Some(*array.as_object().as_value())
}

/// Generated-code entry for the split/join inline cache (bit 28).
/// offsets1 packs dest|receiver, offsets2 packs argv and the op.
/// Returns 0 for the generic call, else
/// jit_done_status.
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_split_join_call(
    vm: *mut VM,
    offsets1: u64,
    offsets2: u64,
) -> u32 {
    let vm = unsafe { &mut *vm };
    let epoch = current_epoch(vm);
    let fp = vm.fp() as *mut u8;
    let read = |offset: u64| unsafe { *(fp.offset(offset as u32 as i32 as isize) as *const Value) };
    let receiver = read(offsets1 >> 32);
    let argv = offsets2 as u32 as i32;
    let arg0 = read(offsets2);
    let arg1 = unsafe { *(fp.offset((argv - 8) as isize) as *const Value) };
    let op = (offsets2 >> 32) as usize;
    let result = match op {
        0 => jit_split_op(vm, receiver, arg0, Value::undefined(), false),
        1 => jit_split_op(vm, receiver, arg0, arg1, true),
        2 => jit_join_op(vm, receiver, arg0, true),
        _ => jit_object_own_op(vm, arg0, op),
    };
    match result {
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

/// First-call path for split/join: identify the builtin, perform
/// the operation, and fill the inline cache (bit 28) so later
/// calls take the generated identity guard + helper path. Arities
/// generated code does not emit (split(), join(), extra args) are
/// still handled here without filling.
pub(super) fn jit_try_split_join<W: Width>(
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
    let is_split = is_builtin_function(function, RuntimeFunction::StringPrototype_split, realm);
    let is_join =
        !is_split && is_builtin_function(function, RuntimeFunction::ArrayPrototype_join, realm);
    // Object.values/keys/entries share this cache (ops 3/4/5);
    // the receiver is ignored by those builtins, the object is
    // the first argument.
    let object_op = if is_split || is_join {
        None
    } else if is_builtin_function(function, RuntimeFunction::ObjectConstructor_values, realm) {
        Some(3)
    } else if is_builtin_function(function, RuntimeFunction::ObjectConstructor_keys, realm) {
        Some(4)
    } else if is_builtin_function(function, RuntimeFunction::ObjectConstructor_entries, realm) {
        Some(5)
    } else {
        None
    };
    if !is_split && !is_join && object_op.is_none() {
        return false;
    }
    let receiver = vm.read_register(instr.receiver());
    let arg0 = if argc >= 1 {
        vm.read_register(instr.argv())
    } else {
        Value::undefined()
    };
    let arg1 = if argc >= 2 {
        let argv_offset = instr.argv().value().to_isize() * 8;
        unsafe { *((vm.fp() as *mut u8).offset(argv_offset - 8) as *const Value) }
    } else {
        Value::undefined()
    };
    let result = if is_split {
        jit_split_op(vm, receiver, arg0, arg1, argc >= 2)
    } else if is_join {
        jit_join_op(vm, receiver, arg0, argc >= 1)
    } else if argc >= 1 {
        jit_object_own_op(vm, arg0, object_op.unwrap())
    } else {
        // Object.values() with no argument throws in ToObject;
        // leave it to the generic call.
        return false;
    };
    let Some(result) = result else {
        return false;
    };
    let op = if is_split && argc == 1 {
        Some(0)
    } else if is_split && argc == 2 {
        Some(1)
    } else if is_join && argc == 1 {
        Some(2)
    } else if object_op.is_some() && argc == 1 {
        object_op
    } else {
        None
    };
    if let Some(op) = op
        && code_id < 0xff_ffff
    {
        let slot = jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = jit_state::IcEntry {
            key: (code_id << 32) | u64::from(pc),
            shape: 0,
            proto: vm.read_register(instr.function()).as_raw_bits() as usize,
            guard: op,
            location: 1 << 28,
            _pad: 0,
        };
    }
    vm.write_register(instr.dest(), result);
    true
}
