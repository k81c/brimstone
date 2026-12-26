use super::super::jit_state;
use super::*;

/// Literal-pattern string/regexp operations handled by the builtin
/// inline cache (bit 27, op in the guard field): String.prototype
/// replace/replaceAll/search and RegExp.prototype.test where the
/// pattern is a literal string or a RegExp whose escaped source is
/// a plain literal (no metacharacters, or "(?:)" for empty). The
/// result is built in one allocation instead of the generic
/// @@replace loop of substring/concat allocations. Anything not
/// provably equivalent returns None before any side effect (the
/// lastIndex write is deferred until after the result allocation),
/// so the generic call runs with full coercion/override semantics.
pub(super) fn jit_literal_find<T: Copy + PartialEq>(
    text: &[T],
    pat: &[T],
    from: usize,
) -> Option<usize> {
    if pat.is_empty() || from > text.len() || pat.len() > text.len() - from {
        return None;
    }
    let last = text.len() - pat.len();
    let mut i = from;
    while i <= last {
        // Skip to the next candidate first unit.
        match text[i..=last].iter().position(|&unit| unit == pat[0]) {
            Some(offset) => i += offset,
            None => return None,
        }
        if &text[i..i + pat.len()] == pat {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn jit_literal_find_ascii_ci(text: &[u8], pat_lower: &[u8], from: usize) -> Option<usize> {
    if pat_lower.is_empty() || from > text.len() || pat_lower.len() > text.len() - from {
        return None;
    }
    let last = text.len() - pat_lower.len();
    let mut i = from;
    while i <= last {
        match text[i..=last]
            .iter()
            .position(|&byte| byte.to_ascii_lowercase() == pat_lower[0])
        {
            Some(offset) => i += offset,
            None => return None,
        }
        if text[i..i + pat_lower.len()]
            .iter()
            .zip(pat_lower)
            .all(|(&byte, &pat)| byte.to_ascii_lowercase() == pat)
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Validate a RegExp argument/receiver for the literal fast path:
/// common shape (only own property is lastIndex, prototype is the
/// realm RegExp.prototype), builtin exec, and the named Symbol
/// method still the realm builtin on RegExp.prototype. With
/// `check_flag_getters`, also require the flag getters to be the
/// builtins (@@replace reads flags through them). Returns the raw
/// flags and the literal pattern code units.
fn jit_literal_regexp(
    cx: Context,
    object: Handle<ObjectValue>,
    symbol: Option<(
        Handle<crate::runtime::PropertyKey>,
        crate::runtime::intrinsics::rust_runtime::RuntimeFunction,
    )>,
    check_flag_getters: bool,
) -> Option<(crate::parser::regexp::RegExpFlags, Vec<u16>, Handle<ObjectValue>)> {
    use crate::runtime::{
        intrinsics::{regexp_object::RegExpObject, rust_runtime::is_builtin_function},
        regexp::fast_proto_guard::FastRegExpProtoGuard,
    };
    // Common-shape guarantee first: only then is the object known
    // to be a RegExpObject whose compiled regexp can be read.
    if !FastRegExpProtoGuard::has_fast_builtin_exec(cx, object).ok()? {
        return None;
    }
    let flags = if check_flag_getters {
        FastRegExpProtoGuard::try_get_fast_flags(cx, object).ok()??
    } else {
        object.cast::<RegExpObject>().flags()
    };
    let prototype = cx.get_intrinsic_ptr(Intrinsic::RegExpPrototype);
    if !object
        .prototype()
        .is_some_and(|proto| proto.ptr_eq(&prototype))
    {
        return None;
    }
    if let Some((symbol, symbol_builtin)) = symbol {
        let property = prototype.get_property(cx, symbol)?;
        if !is_builtin_function(*property.value(), symbol_builtin, Some(cx.current_realm_ptr())) {
            return None;
        }
    }
    let source = object
        .cast::<RegExpObject>()
        .escaped_pattern_source()
        .flatten_to_handle()
        .ok()?;
    let units: Vec<u16> = (0..source.len()).map(|i| source.code_unit_at(i)).collect();
    Some((flags, jit_literal_pattern_units(units)?, object))
}

/// Escaped regexp source units to literal pattern units: "(?:)"
/// is the empty pattern; a source with no metacharacters (and
/// no backslash escapes) is exactly the literal pattern text.
fn jit_literal_pattern_units(units: Vec<u16>) -> Option<Vec<u16>> {
    if units == [b'(' as u16, b'?' as u16, b':' as u16, b')' as u16] {
        return Some(Vec::new());
    }
    const METACHARS: &[u16] = &[
        b'^' as u16,
        b'$' as u16,
        b'\\' as u16,
        b'.' as u16,
        b'*' as u16,
        b'+' as u16,
        b'?' as u16,
        b'(' as u16,
        b')' as u16,
        b'[' as u16,
        b']' as u16,
        b'{' as u16,
        b'}' as u16,
        b'|' as u16,
    ];
    if units.iter().any(|unit| METACHARS.contains(unit)) {
        return None;
    }
    Some(units)
}

/// Read lastIndex for a sticky/global exec: only an integral
/// non-negative number (SMI in practice) is handled; anything else
/// misses so generic ToLength coercion runs.
fn jit_regexp_last_index(cx: Context, object: Handle<ObjectValue>) -> Option<usize> {
    let key = cx.names.last_index();
    let shape = object.shape_ptr();
    let def = shape.lookup_own_property(*key)?;
    if def.attributes.is_accessor() {
        return None;
    }
    let location = ObjectValue::cached_location(def.location);
    let value = object.lookup_cached_location_unchecked(location);
    if value.is_smi() {
        let index = value.as_smi();
        return (index >= 0).then_some(index as usize);
    }
    if value.is_number() {
        let number = value.as_number();
        if number >= 0.0 && number.fract() == 0.0 && number <= (1u64 << 53) as f64 {
            return Some(number as usize);
        }
    }
    None
}

fn jit_regexp_set_last_index(cx: Context, mut object: Handle<ObjectValue>, index: usize) {
    let key = cx.names.last_index();
    let shape = object.shape_ptr();
    if let Some(def) = shape.lookup_own_property(*key)
        && !def.attributes.is_accessor()
        && def.attributes.is_writable()
    {
        let location = ObjectValue::cached_location(def.location);
        let value = if index <= i32::MAX as usize {
            Value::smi(index as i32)
        } else {
            Value::number(index as f64)
        };
        object.set_cached_location_unchecked(location, value);
    }
}

/// Core literal operation. op: 0 replace, 1 replaceAll, 2 search,
/// 3 test. For test the receiver is the RegExp and arg0 the string;
/// otherwise the receiver is the string and arg0 the pattern.
pub(super) fn jit_string_literal_op(
    vm: &mut VM,
    receiver: Value,
    arg0: Value,
    arg1: Value,
    op: usize,
) -> Option<Value> {
    use crate::runtime::intrinsics::rust_runtime::RuntimeFunction;
    let cx = vm.cx();
    handle_scope_guard!(cx);
    // Root every operand before pattern resolution allocates
    // (flattening a concat pattern/regexp source may GC and move
    // the text and replacement strings).
    let receiver_handle = receiver.to_handle(cx);
    let arg0_handle = arg0.to_handle(cx);
    let arg1_handle = arg1.to_handle(cx);
    let receiver = *receiver_handle;
    let arg0 = *arg0_handle;
    // Resolve text, pattern, and flags. `regexp` is Some when the
    // pattern came from a RegExp (lastIndex semantics apply).
    let (text_value, pattern, flags, regexp) = if op == 3 {
        if !receiver.is_object() || !arg0.is_string() {
            return None;
        }
        // test() only needs builtin exec (validated inside); no
        // Symbol method or flag getter is read by the generic path.
        let (flags, pattern, object) =
            jit_literal_regexp(cx, receiver.as_object().to_handle(), None, false)?;
        (*arg0_handle, pattern, Some(flags), Some(object))
    } else {
        if !receiver.is_string() {
            return None;
        }
        if arg0.is_string() {
            if op == 2 {
                // search() converts a string argument to a RegExp;
                // the pattern is not literal text.
                return None;
            }
            let flat = arg0_handle.as_string().flatten_to_handle().ok()?;
            let pattern: Vec<u16> = (0..flat.len()).map(|i| flat.code_unit_at(i)).collect();
            (*receiver_handle, pattern, None, None)
        } else if arg0.is_object() {
            let (symbol, check_flags) = if op == 2 {
                (Some((cx.symbols.search(), RuntimeFunction::RegExpPrototype_search)), false)
            } else {
                (Some((cx.symbols.replace(), RuntimeFunction::RegExpPrototype_replace)), true)
            };
            let (flags, pattern, object) =
                jit_literal_regexp(cx, arg0.as_object().to_handle(), symbol, check_flags)?;
            (*receiver_handle, pattern, Some(flags), Some(object))
        } else {
            return None;
        }
    };
    jit_string_literal_execute(vm, text_value, pattern, flags, regexp, *arg1_handle, op, false)
}

/// Literal operation with a regexp-literal pattern that is never
/// materialized: the CompiledRegExp constant supplies pattern
/// and flags, lastIndex starts at 0 on a fresh unobservable
/// object, so sticky/global forms are exact and idempotent
/// under epoch-miss re-execution. Symbol.replace/search and
/// flag getters are not read by this path; the caller validated
/// the String.prototype / RegExp.prototype method identity, and
/// a fresh literal's prototype chain is the realm one. Any
/// non-literal pattern or non-string replacement misses before
/// side effects and the generic call materializes the RegExp.
pub(super) fn jit_string_literal_compiled_op(
    vm: &mut VM,
    text_value: Value,
    compiled_bits: u64,
    arg1: Value,
    op: usize,
) -> Option<Value> {
    use crate::runtime::regexp::compiled_regexp::CompiledRegExp;
    let cx = vm.cx();
    handle_scope_guard!(cx);
    if !text_value.is_string() {
        return None;
    }
    // Root text/replacement before source flattening allocates.
    let text_handle = text_value.to_handle(cx);
    let arg1_handle = arg1.to_handle(cx);
    let compiled = Value::from_raw_bits(compiled_bits)
        .to_handle(cx)
        .cast::<CompiledRegExp>();
    let flags = compiled.flags;
    let source = compiled.escaped_pattern_source().flatten_to_handle().ok()?;
    let units: Vec<u16> = (0..source.len()).map(|i| source.code_unit_at(i)).collect();
    let pattern = jit_literal_pattern_units(units)?;
    jit_string_literal_execute(vm, *text_handle, pattern, Some(flags), None, *arg1_handle, op, true)
}

#[allow(clippy::too_many_arguments)]
fn jit_string_literal_execute(
    vm: &mut VM,
    text_value: Value,
    pattern: Vec<u16>,
    flags: Option<crate::parser::regexp::RegExpFlags>,
    regexp: Option<Handle<ObjectValue>>,
    arg1: Value,
    op: usize,
    fresh_compiled: bool,
) -> Option<Value> {
    use crate::common::string::StringWidth;
    use crate::runtime::string_value::FlatString;
    let cx = vm.cx();
    handle_scope_guard!(cx);
    let is_global = flags.is_some_and(|flags| flags.is_global());
    let is_sticky = flags.is_some_and(|flags| flags.is_sticky());
    let ignore_case = flags.is_some_and(|flags| flags.is_case_insensitive());
    let unicode = flags.is_some_and(|flags| flags.has_any_unicode_flag());
    if op == 1 && (regexp.is_some() || fresh_compiled) && !is_global {
        // replaceAll with a non-global RegExp throws; generic path.
        return None;
    }
    // Root text and replacement before either flattening
    // allocation can move the other; flat results stay behind
    // handles for the same reason.
    let text_handle = text_value.to_handle(cx);
    let arg1_handle = arg1.to_handle(cx);
    // Replacement: string primitive without $-substitution patterns.
    let replacement_flat = if op <= 1 {
        if !arg1.is_string() {
            return None;
        }
        let flat = arg1_handle.as_string().flatten_to_handle().ok()?;
        if (0..flat.len()).any(|i| flat.code_unit_at(i) == b'$' as u16) {
            return None;
        }
        Some(flat)
    } else {
        None
    };
    let text_flat = text_handle.as_string().flatten_to_handle().ok()?;
    let text_len = text_flat.len() as usize;
    // Case-insensitive matching is only handled for an ASCII
    // pattern over one-byte text, where ASCII folding is exact:
    // non-unicode Canonicalize maps no Latin1 character to an ASCII
    // letter, and unicode folding additionally needs all-ASCII text
    // (e.g. U+212A folds to k, U+017F is two-byte and excluded).
    if ignore_case {
        if text_flat.width() != StringWidth::OneByte
            || pattern.iter().any(|&unit| unit >= 0x80)
            || (unicode
                && text_flat
                    .as_one_byte_slice()
                    .iter()
                    .any(|&byte| byte >= 0x80))
        {
            return None;
        }
    }
    // Starting position and repetition from op/flags.
    // search resets lastIndex to 0 and restores it, so it is
    // unobservable; sticky search anchors at 0.
    let (start, repeat) = if fresh_compiled {
        (0, op == 1 || (op == 0 && is_global))
    } else {
        match op {
            0 => {
                if is_global {
                    (0, true)
                } else if is_sticky {
                    (jit_regexp_last_index(cx, regexp?)?, false)
                } else {
                    (0, false)
                }
            }
            1 => (0, true),
            2 => (0, false),
            _ => {
                if is_global || is_sticky {
                    (jit_regexp_last_index(cx, regexp?)?, false)
                } else {
                    (0, false)
                }
            }
        }
    };
    let anchored = is_sticky;
    // Find match positions (code-unit indices).
    let pat_len = pattern.len();
    let mut positions: Vec<usize> = Vec::new();
    if pat_len == 0 {
        // Empty pattern matches at the start position; global /
        // replaceAll then advance (by code point with unicode).
        let mut pos = start;
        loop {
            if pos > text_len {
                break;
            }
            positions.push(pos);
            if !repeat || pos == text_len {
                break;
            }
            pos += if unicode
                && pos + 1 < text_len
                && (0xD800..0xDC00).contains(&text_flat.code_unit_at(pos as u32))
                && (0xDC00..0xE000).contains(&text_flat.code_unit_at(pos as u32 + 1))
            {
                2
            } else {
                1
            };
        }
    } else {
        let find = |from: usize| -> Option<usize> {
            if ignore_case {
                let pat_lower: Vec<u8> = pattern
                    .iter()
                    .map(|&unit| (unit as u8).to_ascii_lowercase())
                    .collect();
                jit_literal_find_ascii_ci(text_flat.as_one_byte_slice(), &pat_lower, from)
            } else if text_flat.width() == StringWidth::OneByte {
                if pattern.iter().any(|&unit| unit > 0xFF) {
                    return None;
                }
                let pat_bytes: Vec<u8> = pattern.iter().map(|&unit| unit as u8).collect();
                jit_literal_find(text_flat.as_one_byte_slice(), &pat_bytes, from)
            } else {
                jit_literal_find(text_flat.as_two_byte_slice(), &pattern, from)
            }
        };
        let mut from = start;
        loop {
            let Some(found) = find(from) else { break };
            if anchored && found != from {
                break;
            }
            positions.push(found);
            if !repeat {
                break;
            }
            from = found + pat_len;
            if from > text_len {
                break;
            }
        }
    }
    // lastIndex end state for RegExp patterns, applied after any
    // result allocation succeeds.
    let last_index_after: Option<usize> = if regexp.is_none() || op == 2 {
        None
    } else if is_global {
        // Global replace/test: the final failing exec resets to 0.
        // (test is never repeat; global test sets to match end.)
        if op == 3 {
            Some(positions.first().map_or(0, |&pos| pos + pat_len))
        } else {
            Some(0)
        }
    } else if is_sticky {
        Some(positions.first().map_or(0, |&pos| pos + pat_len))
    } else {
        None
    };
    let result = match op {
        2 => {
            let index = positions.first().map_or(-1, |&pos| pos as i32);
            Value::smi(index)
        }
        3 => Value::bool(!positions.is_empty()),
        _ => {
            let replacement_flat = replacement_flat?;
            if positions.is_empty() {
                // No match: the target string itself.
                *text_flat.as_value()
            } else if text_flat.width() == StringWidth::OneByte
                && replacement_flat.width() == StringWidth::OneByte
            {
                let text = text_flat.as_one_byte_slice();
                let replacement = replacement_flat.as_one_byte_slice();
                let mut buf: Vec<u8> =
                    Vec::with_capacity(text_len + positions.len() * replacement.len());
                let mut last = 0;
                for &pos in &positions {
                    buf.extend_from_slice(&text[last..pos]);
                    buf.extend_from_slice(replacement);
                    last = pos + pat_len;
                }
                buf.extend_from_slice(&text[last..]);
                FlatString::from_one_byte_slice(cx, &buf)
                    .ok()
                    .map(|flat| Value::from(flat.as_string()))?
            } else {
                let replacement: Vec<u16> = (0..replacement_flat.len())
                    .map(|i| replacement_flat.code_unit_at(i))
                    .collect();
                let mut buf: Vec<u16> =
                    Vec::with_capacity(text_len + positions.len() * replacement.len());
                let mut last = 0;
                for &pos in &positions {
                    buf.extend((last..pos).map(|i| text_flat.code_unit_at(i as u32)));
                    buf.extend_from_slice(&replacement);
                    last = pos + pat_len;
                }
                buf.extend((last..text_len).map(|i| text_flat.code_unit_at(i as u32)));
                let code_points: Vec<u32> = buf.iter().map(|&unit| unit as u32).collect();
                FlatString::from_code_points(cx, &code_points)
                    .ok()
                    .map(|flat| *flat.as_value())?
            }
        }
    };
    if let (Some(object), Some(index)) = (regexp, last_index_after) {
        jit_regexp_set_last_index(cx, object, index);
    }
    Some(result)
}

/// Generated-code entry for the literal string/regexp inline cache
/// (bit 27). offsets1 packs dest|receiver, offsets2 packs argv and
/// the op. Returns 0 for the generic call, else
/// jit_done_status.
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_string_literal_call(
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
    match jit_string_literal_op(vm, receiver, arg0, arg1, op) {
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

/// First-call path for literal string/regexp methods: identify the
/// builtin, perform the operation, and fill the inline cache
/// (bit 27) so later calls take the generated identity guard +
/// helper path.
pub(super) fn jit_try_string_literal<W: Width>(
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
    let (op, want_argc) =
        if is_builtin_function(function, RuntimeFunction::StringPrototype_replace, realm) {
            (0, 2)
        } else if is_builtin_function(function, RuntimeFunction::StringPrototype_replace_all, realm)
        {
            (1, 2)
        } else if is_builtin_function(function, RuntimeFunction::StringPrototype_search, realm) {
            (2, 1)
        } else if is_builtin_function(function, RuntimeFunction::RegExpPrototype_test, realm) {
            (3, 1)
        } else {
            return false;
        };
    if argc != want_argc {
        return false;
    }
    let receiver = vm.read_register(instr.receiver());
    let arg0 = vm.read_register(instr.argv());
    let arg1 = if argc == 2 {
        let argv_offset = instr.argv().value().to_isize() * 8;
        unsafe { *((vm.fp() as *mut u8).offset(argv_offset - 8) as *const Value) }
    } else {
        Value::undefined()
    };
    let Some(result) = jit_string_literal_op(vm, receiver, arg0, arg1, op) else {
        return false;
    };
    if code_id < 0xff_ffff {
        let slot = jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = jit_state::IcEntry {
            key: (code_id << 32) | u64::from(pc),
            shape: 0,
            proto: vm.read_register(instr.function()).as_raw_bits() as usize,
            guard: op,
            location: 1 << 27,
            _pad: 0,
        };
    }
    vm.write_register(instr.dest(), result);
    true
}

/// General (non-literal) RegExp operations handled by the builtin
/// inline cache (bit 29, op in the guard field) and by InlinePlan
/// BuiltinCall: String.prototype.match/replace/replaceAll/search
/// with a RegExp argument and RegExp.prototype.exec/test. The
/// generic path pays the method frame plus the Symbol protocol
/// frame plus one exec frame per match; here the matcher runs
/// directly in the helper and the result is built in place.
/// Validation mirrors the generic dispatch exactly for the shapes
/// handled: common-shape RegExp (prototype is RegExp.prototype,
/// only own property is lastIndex), builtin exec, the named
/// Symbol method still the realm builtin, and builtin flag
/// getters where the generic path reads flags through them.
/// Anything else returns None before any observable effect:
/// lastIndex is only written once, with its final value, on
/// success, so a miss re-executes generically from the entry
/// state. op: 0 match, 1 exec, 2 replace, 3 replaceAll,
/// 4 search, 5 test.
pub(super) fn jit_regexp_op(
    vm: &mut VM,
    receiver: Value,
    arg0: Value,
    arg1: Value,
    op: usize,
) -> Option<Value> {
    use crate::runtime::{
        intrinsics::{regexp_object::RegExpObject, rust_runtime::RuntimeFunction},
        regexp::fast_proto_guard::FastRegExpProtoGuard,
    };
    let cx = vm.cx();
    handle_scope_guard!(cx);
    let (text_value, regexp_value) = match op {
        1 | 5 => (arg0, receiver),
        _ => (receiver, arg0),
    };
    if !text_value.is_string() || !regexp_value.is_object() {
        return None;
    }
    // Root text/replacement before any flattening allocation.
    let text_handle = text_value.to_handle(cx);
    let arg1_handle = arg1.to_handle(cx);
    let regexp_object = regexp_value.as_object().to_handle();
    if !FastRegExpProtoGuard::has_fast_builtin_exec(cx, regexp_object).ok()? {
        return None;
    }
    // Symbol protocol identity for the String.prototype forms.
    let symbol = match op {
        0 => Some((cx.symbols.match_(), RuntimeFunction::RegExpPrototype_match_)),
        2 | 3 => Some((cx.symbols.replace(), RuntimeFunction::RegExpPrototype_replace)),
        4 => Some((cx.symbols.search(), RuntimeFunction::RegExpPrototype_search)),
        _ => None,
    };
    if let Some((symbol, builtin)) = symbol
        && !plan_proto_method_intact(vm, cx, Intrinsic::RegExpPrototype, symbol, builtin)
    {
        return None;
    }
    let regexp = regexp_object.cast::<RegExpObject>();
    // @@match/@@replace/@@search read flags through the getters;
    // builtin exec/test read the raw flags.
    let flags = if symbol.is_some() {
        FastRegExpProtoGuard::try_get_fast_flags(cx, regexp_object).ok()??
    } else {
        regexp.flags()
    };
    // Entry lastIndex; only integral values are handled (generic
    // ToLength coercion otherwise).
    let entry_last_index = jit_regexp_last_index(cx, regexp_object);
    jit_regexp_op_inner(
        vm,
        text_handle,
        arg1_handle,
        op,
        Some(regexp_object),
        regexp.compiled_regexp(),
        flags,
        regexp.flags(),
        entry_last_index,
    )
}

/// Shared matcher/result construction for jit_regexp_op and the
/// compiled-literal path. `regexp_object` is None for a fresh
/// unobservable literal: entry lastIndex is 0 and no lastIndex
/// write occurs. All operands arrive rooted behind handles.
#[allow(clippy::too_many_arguments)]
fn jit_regexp_op_inner(
    vm: &mut VM,
    text_handle: Handle<Value>,
    arg1_handle: Handle<Value>,
    op: usize,
    regexp_object: Option<Handle<ObjectValue>>,
    compiled: Handle<crate::runtime::regexp::compiled_regexp::CompiledRegExp>,
    flags: crate::parser::regexp::RegExpFlags,
    raw_flags: crate::parser::regexp::RegExpFlags,
    entry_last_index: Option<usize>,
) -> Option<Value> {
    use crate::runtime::regexp::matcher::{Match, MatchSearch};
    let cx = vm.cx();
    handle_scope_guard!(cx);
    let arg1 = *arg1_handle;
    let is_global = flags.is_global();
    let is_sticky = flags.is_sticky();
    let is_unicode = flags.has_any_unicode_flag();
    if op == 3 && !is_global {
        // replaceAll with a non-global RegExp throws; generic.
        return None;
    }
    // Replacement: string primitive without $-substitution.
    let replacement = if op == 2 || op == 3 {
        if !arg1.is_string() {
            return None;
        }
        let flat = arg1_handle.as_string().flatten_to_handle().ok()?;
        if (0..flat.len()).any(|i| flat.code_unit_at(i) == b'$' as u16) {
            return None;
        }
        Some(flat)
    } else {
        None
    };
    let text = text_handle.as_string();
    // Handle, not raw HeapPtr: matcher/substring allocations
    // below may GC and move the flat text.
    let text_flat = text.flatten_to_handle().ok()?;
    let text_len = text_flat.len();
    // Irrelevant unless global or sticky, except that global
    // match/replace reset it to 0.
    if (is_global || is_sticky) && entry_last_index.is_none() {
        return None;
    }
    // One builtin-exec step from `pos`: Ok(None) is no match,
    // None is a miss (matcher error; generic re-runs and throws).
    let exec_at = |pos: u32| -> Option<Option<Match>> {
        if pos > text_len {
            return Some(None);
        }
        let start = if is_unicode && pos > 0 && pos < text_len {
            let unit = text_flat.code_unit_at(pos);
            if (0xDC00..0xE000).contains(&unit)
                && (0xD800..0xDC00).contains(&text_flat.code_unit_at(pos - 1))
            {
                pos - 1
            } else {
                pos
            }
        } else {
            pos
        };
        let search = if is_sticky {
            MatchSearch::StartOnly
        } else {
            MatchSearch::Leftmost
        };
        regexp_native::run_matcher(cx, compiled, text, start, search).ok()
    };
    let advance = |pos: u32| -> u32 {
        if is_unicode
            && pos + 1 < text_len
            && (0xD800..0xDC00).contains(&text_flat.code_unit_at(pos))
            && (0xDC00..0xE000).contains(&text_flat.code_unit_at(pos + 1))
        {
            pos + 2
        } else {
            pos + 1
        }
    };
    let set_last_index = |index: usize| {
        if let Some(object) = regexp_object {
            jit_regexp_set_last_index(cx, object, index);
        }
    };
    match op {
        // exec / test / search / non-global match: single step.
        1 | 5 | 4 | 0 if !(op == 0 && is_global) => {
            let start = if op == 4 {
                0
            } else if is_global || is_sticky {
                entry_last_index? as u32
            } else {
                0
            };
            let matched = exec_at(start)?;
            if op != 4 && (is_global || is_sticky) {
                set_last_index(
                    matched
                        .as_ref()
                        .map_or(0, |match_| match_.full_capture().end as usize),
                );
            }
            match op {
                5 => Some(Value::bool(matched.is_some())),
                4 => Some(Value::smi(
                    matched.map_or(-1, |match_| match_.full_capture().start as i32),
                )),
                _ => match matched {
                    None => Some(Value::null()),
                    Some(match_) => {
                        jit_build_match_object(cx, compiled, raw_flags, text, text_flat, &match_)
                    }
                },
            }
        }
        // Global match: collect full-match ranges first (no
        // allocation per match), then build the exact-size dense
        // result and fill it with flat substrings. Empty matches
        // share the empty-string singleton.
        0 => {
            let mut ranges: Vec<(u32, u32)> = Vec::new();
            let mut pos = 0u32;
            loop {
                let Some(match_) = exec_at(pos)? else {
                    break;
                };
                let capture = match_.full_capture();
                ranges.push((capture.start, capture.end));
                pos = if capture.is_empty() {
                    advance(capture.end)
                } else {
                    capture.end
                };
                if pos > text_len {
                    break;
                }
            }
            set_last_index(0);
            if ranges.is_empty() {
                return Some(Value::null());
            }
            let array =
                crate::runtime::array_object::array_create(cx, ranges.len() as u64, None).ok()?;
            // Root the result across substring allocations; the
            // dense storage is re-fetched per element because a
            // substring allocation may GC and move it.
            let array = array.as_object();
            for (index, &(start, end)) in ranges.iter().enumerate() {
                let piece: Value = if start == end {
                    *cx.names.empty_string().as_string().as_value()
                } else {
                    // text_flat is behind a handle, so it stays
                    // valid across the substring allocation.
                    *text_flat.substring(cx, start, end).ok()?.as_value()
                };
                let mut dense = array.array_properties().as_dense_opt()?;
                dense.set_unchecked(index as u32, piece);
            }
            Some(*array.as_value())
        }
        // replace / replaceAll with a $-free string replacement.
        _ => {
            let replacement = replacement?;
            let mut matches: Vec<(u32, u32)> = Vec::new();
            if is_global {
                let mut pos = 0u32;
                loop {
                    let Some(match_) = exec_at(pos)? else {
                        break;
                    };
                    let capture = match_.full_capture();
                    matches.push((capture.start, capture.end));
                    pos = if capture.is_empty() {
                        advance(capture.end)
                    } else {
                        capture.end
                    };
                    if pos > text_len {
                        break;
                    }
                }
            } else {
                let start = if is_sticky {
                    entry_last_index? as u32
                } else {
                    0
                };
                if let Some(match_) = exec_at(start)? {
                    let capture = match_.full_capture();
                    matches.push((capture.start, capture.end));
                }
            }
            // Oversized result: miss before the lastIndex write
            // so the generic path re-runs from the entry state
            // (and produces the length-limit RangeError when
            // applicable).
            let matched_len: usize = matches
                .iter()
                .map(|&(start, end)| (end - start) as usize)
                .sum();
            if text_len as usize - matched_len + matches.len() * replacement.len() as usize
                > 16 * 1024 * 1024
            {
                return None;
            }
            if is_global {
                set_last_index(0);
            } else if is_sticky {
                set_last_index(matches.first().map_or(0, |&(_, end)| end as usize));
            }
            if matches.is_empty() {
                return Some(*text_handle);
            }
            // Build the result in one flat allocation from the
            // flat text/replacement code units: no per-part
            // substring strings and no concat rope nodes. Both
            // flats are behind handles; the byte/unit buffer is
            // fully copied before the single allocation, so no
            // raw pointer crosses it.
            use crate::common::string::StringWidth;
            use crate::runtime::string_value::FlatString;
            let result_len =
                text_len as usize - matched_len + matches.len() * replacement.len() as usize;
            if text_flat.width() == StringWidth::OneByte
                && replacement.width() == StringWidth::OneByte
            {
                let text_units = text_flat.as_one_byte_slice();
                let replacement_units = replacement.as_one_byte_slice();
                let mut buf: Vec<u8> = Vec::with_capacity(result_len);
                let mut last = 0usize;
                for &(start, end) in &matches {
                    buf.extend_from_slice(&text_units[last..start as usize]);
                    buf.extend_from_slice(replacement_units);
                    last = end as usize;
                }
                buf.extend_from_slice(&text_units[last..]);
                let result = FlatString::from_one_byte_slice(cx, &buf).ok()?;
                Some(Value::from(result.as_string()))
            } else {
                let mut buf: Vec<u16> = Vec::with_capacity(result_len);
                let mut last = 0u32;
                for &(start, end) in &matches {
                    buf.extend((last..start).map(|i| text_flat.code_unit_at(i)));
                    buf.extend((0..replacement.len()).map(|i| replacement.code_unit_at(i)));
                    last = end;
                }
                buf.extend((last..text_len).map(|i| text_flat.code_unit_at(i)));
                let code_points: Vec<u32> = buf.iter().map(|&unit| unit as u32).collect();
                let result = FlatString::from_code_points(cx, &code_points).ok()?;
                Some(*result.as_value())
            }
        }
    }
}

/// Build a RegExp match result object (index/input/groups plus
/// capture strings, and indices with the d flag), mirroring
/// RegExpBuiltinExec's result construction.
fn jit_build_match_object(
    cx: Context,
    compiled: Handle<crate::runtime::regexp::compiled_regexp::CompiledRegExp>,
    flags: crate::parser::regexp::RegExpFlags,
    text: Handle<crate::runtime::string_value::StringValue>,
    text_flat: Handle<crate::runtime::string_value::FlatString>,
    match_: &crate::runtime::regexp::matcher::Match,
) -> Option<Value> {
    use crate::runtime::{
        abstract_operations::create_data_property_or_throw,
        array_object::{
            ArrayCreateShape, array_create, array_create_in_realm, create_array_from_list,
            create_dense_data_property,
        },
        common_shapes::CommonShape,
        ordinary_object::ordinary_object_create_without_proto,
    };
    handle_scope_guard!(cx);
    let capture_groups = &match_.capture_groups;
    let full_capture = match_.full_capture();
    let has_indices = flags.has_indices();
    let realm = cx.current_realm();
    let mut result_array = array_create_in_realm(
        cx,
        realm,
        capture_groups.len() as u64,
        ArrayCreateShape::Common(CommonShape::RegExpMatch),
    )
    .ok()?
    .as_object();
    let index_value = cx.number(full_capture.start);
    let named_groups_object = if compiled.has_named_capture_groups {
        ordinary_object_create_without_proto(cx).ok()?.into()
    } else {
        cx.undefined()
    };
    result_array.init_inline_properties(&[index_value, text.into(), named_groups_object]);
    // Only allocated when named groups exist.
    let mut matched_group_names = compiled
        .has_named_capture_groups
        .then(std::collections::HashSet::new);
    let indices_result = if has_indices {
        let indices_array = array_create(cx, capture_groups.len() as u64, None)
            .ok()?
            .as_object();
        let named_groups_object = if compiled.has_named_capture_groups {
            ordinary_object_create_without_proto(cx).ok()?.into()
        } else {
            cx.undefined()
        };
        create_data_property_or_throw(cx, indices_array, cx.names.groups(), named_groups_object)
            .ok()?;
        Some((indices_array, named_groups_object))
    } else {
        None
    };
    for (i, capture) in capture_groups.iter().enumerate() {
        let captured_value: Handle<Value> = if let Some(capture) = capture {
            if capture.start == capture.end {
                cx.names.empty_string().as_string().into()
            } else {
                // text_flat is behind a handle, so it stays valid
                // across the substring allocation.
                text_flat
                    .substring(cx, capture.start, capture.end)
                    .ok()?
                    .as_string()
                    .into()
            }
        } else {
            cx.undefined()
        };
        create_dense_data_property(cx, result_array, i as u64, captured_value).ok()?;
        let match_index_pair = if let Some((indices_array, indices_groups)) = indices_result {
            let match_index_pair: Handle<Value> = if let Some(capture) = capture {
                let start_index = cx.number(capture.start);
                let end_index = cx.number(capture.end);
                create_array_from_list(cx, &[start_index, end_index])
                    .ok()?
                    .into()
            } else {
                cx.undefined()
            };
            create_dense_data_property(cx, indices_array, i as u64, match_index_pair).ok()?;
            Some((match_index_pair, indices_groups))
        } else {
            None
        };
        if i != 0
            && let Some(group_name) = compiled.capture_groups_as_slice()[i - 1]
        {
            let group_name = group_name.to_handle();
            let group_name_key =
                crate::runtime::PropertyKey::string_handle(cx, group_name.as_string()).ok()?;
            let groups = named_groups_object.as_object();
            if !matched_group_names
                .as_ref()
                .is_some_and(|names| names.contains(&group_name))
            {
                create_data_property_or_throw(cx, groups, group_name_key, captured_value).ok()?;
                if let Some((match_index_pair, indices_groups)) = match_index_pair {
                    let groups = indices_groups.as_object();
                    create_data_property_or_throw(cx, groups, group_name_key, match_index_pair)
                        .ok()?;
                }
            }
            if !captured_value.is_undefined()
                && let Some(names) = matched_group_names.as_mut()
            {
                names.insert(group_name);
            }
        }
    }
    if let Some((indices_array, _)) = indices_result {
        create_data_property_or_throw(cx, result_array, cx.names.indices(), indices_array.into())
            .ok()?;
    }
    Some(*result_array.as_value())
}

/// General RegExp operation on a compiled-regexp literal: the
/// fresh RegExp object is unobservable (lastIndex 0), so the
/// shared inner operation runs directly on the CompiledRegExp
/// constant without materializing the object or re-validating
/// the prototype chain. `text` is the string operand; op is the
/// jit_regexp_op op code. The caller validated the
/// String.prototype / RegExp.prototype method identity; Symbol
/// protocol and flag getters are not read, matching a fresh
/// literal whose prototype chain is the realm one.
pub(super) fn jit_regexp_compiled_op(
    vm: &mut VM,
    text: Value,
    compiled_bits: u64,
    arg1: Value,
    op: usize,
) -> Option<Value> {
    use crate::runtime::regexp::compiled_regexp::CompiledRegExp;
    let cx = vm.cx();
    handle_scope_guard!(cx);
    if !text.is_string() {
        return None;
    }
    // Root text/replacement before any flattening allocation.
    let text_handle = text.to_handle(cx);
    let arg1_handle = arg1.to_handle(cx);
    let compiled = Value::from_raw_bits(compiled_bits)
        .to_handle(cx)
        .cast::<CompiledRegExp>();
    let flags = compiled.flags;
    jit_regexp_op_inner(vm, text_handle, arg1_handle, op, None, compiled, flags, flags, Some(0))
}

/// Generated-code entry for the general RegExp inline cache
/// (bit 29). offsets1 packs dest|receiver, offsets2 packs argv
/// and the op. Returns 0 for the generic call, else
/// jit_done_status.
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_regexp_call(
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
    match jit_regexp_op(vm, receiver, arg0, arg1, op) {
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

/// First-call path for general RegExp methods: identify the
/// builtin, perform the operation, and fill the inline cache
/// (bit 29) so later calls take the generated identity guard +
/// helper path. Runs after the literal path, so literal patterns
/// keep bit 27; this covers non-literal patterns (and any shape
/// the literal path declined).
pub(super) fn jit_try_regexp<W: Width>(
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
    let (op, want_argc) =
        if is_builtin_function(function, RuntimeFunction::StringPrototype_match_, realm) {
            (0, 1)
        } else if is_builtin_function(function, RuntimeFunction::RegExpPrototype_exec, realm) {
            (1, 1)
        } else if is_builtin_function(function, RuntimeFunction::StringPrototype_replace, realm) {
            (2, 2)
        } else if is_builtin_function(function, RuntimeFunction::StringPrototype_replace_all, realm)
        {
            (3, 2)
        } else if is_builtin_function(function, RuntimeFunction::StringPrototype_search, realm) {
            (4, 1)
        } else if is_builtin_function(function, RuntimeFunction::RegExpPrototype_test, realm) {
            (5, 1)
        } else {
            return false;
        };
    if argc != want_argc {
        return false;
    }
    let receiver = vm.read_register(instr.receiver());
    let arg0 = vm.read_register(instr.argv());
    let arg1 = if argc == 2 {
        let argv_offset = instr.argv().value().to_isize() * 8;
        unsafe { *((vm.fp() as *mut u8).offset(argv_offset - 8) as *const Value) }
    } else {
        Value::undefined()
    };
    let Some(result) = jit_regexp_op(vm, receiver, arg0, arg1, op) else {
        return false;
    };
    if code_id < 0xff_ffff {
        let slot = jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = jit_state::IcEntry {
            key: (code_id << 32) | u64::from(pc),
            shape: 0,
            proto: vm.read_register(instr.function()).as_raw_bits() as usize,
            guard: op,
            location: 1 << 29,
            _pad: 0,
        };
    }
    vm.write_register(instr.dest(), result);
    true
}
