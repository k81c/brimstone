use super::super::jit_state;
use super::*;

/// Fast path for IteratorNext over intrinsic Map/Set iterators:
/// advance the iterator state directly (same GcSafeEntriesIter the
/// builtin uses, so mutation/tombstone semantics match) and write
/// value/is_done to the frame, avoiding the result-object
/// allocation and the builtin call frame per step. The entry pair
/// for KeyAndValue still allocates fresh per spec. Field offsets
/// mirror the repr(C) extend_object layout (shape/named/array/
/// hash_code header, then map|set ptr, next index, kind, done);
/// kind/done bytes are range-checked and the next method identity
/// is validated, anything else returns 0 for the generic path.
fn jit_map_set_iterator_next(
    vm: &mut VM,
    iterator_value: Value,
    next_method: Value,
    dest_offsets: u64,
) -> u32 {
    use crate::runtime::{
        HeapItemKind,
        array_object::create_array_from_list,
        collections::{HashDosResistantHasher, index_map::GcSafeEntriesIter},
        intrinsics::{
            map_iterator_object::{
                MAP_ITERATOR_DATA_OFFSET, MAP_ITERATOR_DONE_OFFSET, MAP_ITERATOR_INDEX_OFFSET,
                MAP_ITERATOR_KIND_OFFSET, MapIteratorKind,
            },
            map_object::ValueIndexMap,
            rust_runtime::{RuntimeFunction, is_builtin_function},
            set_iterator_object::{
                SET_ITERATOR_DATA_OFFSET, SET_ITERATOR_DONE_OFFSET, SET_ITERATOR_INDEX_OFFSET,
                SET_ITERATOR_KIND_OFFSET, SetIteratorKind,
            },
            set_object::ValueIndexSet,
        },
        value::ValueCollectionKey,
    };
    const DATA_OFFSET: usize = MAP_ITERATOR_DATA_OFFSET;
    const INDEX_OFFSET: usize = MAP_ITERATOR_INDEX_OFFSET;
    const KIND_OFFSET: usize = MAP_ITERATOR_KIND_OFFSET;
    const DONE_OFFSET: usize = MAP_ITERATOR_DONE_OFFSET;
    const _: () = {
        assert!(DATA_OFFSET == SET_ITERATOR_DATA_OFFSET);
        assert!(INDEX_OFFSET == SET_ITERATOR_INDEX_OFFSET);
        assert!(KIND_OFFSET == SET_ITERATOR_KIND_OFFSET);
        assert!(DONE_OFFSET == SET_ITERATOR_DONE_OFFSET);
        assert!(MapIteratorKind::Key as u8 == 0);
        assert!(MapIteratorKind::Value as u8 == 1);
        assert!(MapIteratorKind::KeyAndValue as u8 == 2);
        assert!(SetIteratorKind::Value as u8 == 0);
        assert!(SetIteratorKind::KeyAndValue as u8 == 1);
    };
    let iterator = iterator_value.as_object();
    let is_map = match iterator.shape_ptr().kind() {
        HeapItemKind::MapIteratorObject => true,
        HeapItemKind::SetIteratorObject => false,
        _ => return 0,
    };
    let runtime = if is_map {
        RuntimeFunction::MapIteratorPrototype_next
    } else {
        RuntimeFunction::SetIteratorPrototype_next
    };
    if !is_builtin_function(next_method, runtime, Some(vm.closure().realm_ptr())) {
        return 0;
    }
    let base = iterator.as_ptr() as *mut u8;
    let kind = unsafe { *base.add(KIND_OFFSET) };
    let done_byte = unsafe { *base.add(DONE_OFFSET) };
    let pair_kind = if is_map {
        MapIteratorKind::KeyAndValue as u8
    } else {
        SetIteratorKind::KeyAndValue as u8
    };
    if done_byte > 1 || kind > pair_kind {
        return 0;
    }
    let cx = vm.cx();
    let _scope = JitHelperHandleScope::new(cx, std::ptr::null_mut());
    let epoch = current_epoch(vm);
    let iterator_handle = iterator_value.to_handle(cx);
    let write_result = |vm: &mut VM, value: Value, done: bool| {
        let fp = vm.fp() as *mut u8;
        unsafe {
            *(fp.offset(dest_offsets as u32 as i32 as isize) as *mut Value) = value;
            *(fp.offset((dest_offsets >> 32) as u32 as i32 as isize) as *mut Value) =
                Value::bool(done);
        }
    };
    if done_byte != 0 {
        write_result(vm, Value::undefined(), true);
        return 1;
    }
    let index = unsafe { *(base.add(INDEX_OFFSET) as *const usize) };
    // Advance via the same iterator the builtin uses. Handles root
    // the data table and (for the pair allocation) key/value across
    // any GC; raw iterator fields are re-read through the handle
    // after allocation, never held across it.
    let (key_value, value_value, new_data, new_index) = if is_map {
        let data = unsafe { *(base.add(DATA_OFFSET) as *const HeapPtr<ValueIndexMap>) };
        let mut iter =
            GcSafeEntriesIter::<ValueCollectionKey, Value, HashDosResistantHasher>::from_parts(
                data.to_handle().cast(),
                index,
            );
        let item = iter.next();
        let (map_handle, new_index) = iter.to_parts();
        match item {
            None => (None, None, map_handle.as_ptr().addr(), new_index),
            Some((key, value)) => {
                (Some(Value::from(key)), Some(value), map_handle.as_ptr().addr(), new_index)
            }
        }
    } else {
        let data = unsafe { *(base.add(DATA_OFFSET) as *const HeapPtr<ValueIndexSet>) };
        let mut iter =
            GcSafeEntriesIter::<ValueCollectionKey, (), HashDosResistantHasher>::from_parts(
                data.to_handle().cast(),
                index,
            );
        let item = iter.next();
        let (set_handle, new_index) = iter.to_parts();
        match item {
            None => (None, None, set_handle.as_ptr().addr(), new_index),
            Some((key, ())) => {
                (Some(Value::from(key)), None, set_handle.as_ptr().addr(), new_index)
            }
        }
    };
    let Some(key_value) = key_value else {
        // Exhausted: mark done like the builtin, store followed
        // tombstone state, and report done.
        let base = iterator_handle.as_object().as_ptr() as *mut u8;
        unsafe {
            *(base.add(DATA_OFFSET) as *mut usize) = new_data;
            *(base.add(INDEX_OFFSET) as *mut usize) = new_index;
            *base.add(DONE_OFFSET) = 1;
        }
        write_result(vm, Value::undefined(), true);
        return 1;
    };
    // Root key/value, then store advanced state BEFORE the pair
    // allocation: the allocation may GC-move the table, and the
    // iterator field (a GC root) is updated in place, whereas a
    // raw new_data held across it would go stale. This matches
    // the builtin, which stores the iterator before allocating
    // the pair and result object.
    let key_handle = key_value.to_handle(cx);
    let second_value = if is_map {
        value_value.unwrap()
    } else {
        key_value
    };
    let second_handle = second_value.to_handle(cx);
    let base = iterator_handle.as_object().as_ptr() as *mut u8;
    unsafe {
        *(base.add(DATA_OFFSET) as *mut usize) = new_data;
        *(base.add(INDEX_OFFSET) as *mut usize) = new_index;
    }
    let result = if kind == pair_kind {
        match create_array_from_list(cx, &[key_handle, second_handle]) {
            Ok(pair) => *pair.as_value(),
            Err(_) => return 0,
        }
    } else if is_map && kind == MapIteratorKind::Value as u8 {
        *second_handle
    } else {
        *key_handle
    };
    write_result(vm, result, false);
    // Only the pair allocation can collect.
    jit_done_status(vm, epoch)
}

/// Fast path for IteratorNext over a dense array with the intrinsic
/// %ArrayIteratorPrototype%.next: writes value/is_done directly,
/// avoiding the result-object allocation and the builtin call.
/// Packed arguments carry frame byte offsets and the site identity;
/// on success the inline cache is filled for generated code. Any
/// other shape of iterator returns 0 and the effectful helper
/// executes the original instruction.
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_try_iterator_next(
    vm: *mut VM,
    dest_offsets: u64,
    source_offsets: u64,
    site: u64,
) -> u32 {
    use crate::runtime::{
        HeapItemKind,
        intrinsics::{
            array_iterator_object::{
                ARRAY_ITERATOR_ARRAY_OFFSET, ARRAY_ITERATOR_DONE_OFFSET,
                ARRAY_ITERATOR_INDEX_OFFSET, ARRAY_ITERATOR_KIND_OFFSET, ArrayIteratorKind,
            },
            rust_runtime::{RuntimeFunction, is_builtin_function},
        },
    };
    let vm = unsafe { &mut *vm };
    let fp = vm.fp() as *mut u8;
    let read = |offset: u64| unsafe { *(fp.offset(offset as u32 as i32 as isize) as *const Value) };
    let iterator = read(source_offsets);
    let next_method = read(source_offsets >> 32);
    if !iterator.is_object() {
        return 0;
    }
    let iterator_object = iterator.as_object();
    if iterator_object.shape_ptr().kind() != HeapItemKind::ArrayIteratorObject {
        return jit_map_set_iterator_next(vm, iterator, next_method, dest_offsets);
    }
    let iterator = iterator_object;
    if !is_builtin_function(
        next_method,
        RuntimeFunction::ArrayIteratorPrototype_next,
        Some(vm.closure().realm_ptr()),
    ) {
        return 0;
    }
    let base = iterator.as_ptr() as *mut u8;
    let kind = unsafe { *base.add(ARRAY_ITERATOR_KIND_OFFSET) };
    if kind != ArrayIteratorKind::Value as u8 {
        return 0;
    }
    let is_done = unsafe { &mut *base.add(ARRAY_ITERATOR_DONE_OFFSET) };
    let index = unsafe { &mut *(base.add(ARRAY_ITERATOR_INDEX_OFFSET) as *mut usize) };
    let (value, done) = if *is_done != 0 {
        (Value::undefined(), true)
    } else {
        let array =
            unsafe { *(base.add(ARRAY_ITERATOR_ARRAY_OFFSET) as *const HeapPtr<ObjectValue>) };
        if array.shape_ptr().kind() != HeapItemKind::ArrayObject {
            return 0;
        }
        let Some(dense) = array.array_properties().as_dense_opt() else {
            return 0;
        };
        if *index >= dense.len() as usize {
            *is_done = 1;
            (Value::undefined(), true)
        } else {
            let element = dense.get_unchecked(*index as u32);
            if element.is_empty() {
                return 0;
            }
            *index += 1;
            (element, false)
        }
    };
    // Fill the inline cache for generated code.
    let code_id = site >> 32;
    if code_id < 0xff_ffff {
        let pc = site as u32 as usize;
        let slot = jit_state::ic_slot(code_id, pc);
        vm.jit.ic_table[slot] = jit_state::IcEntry {
            key: (code_id << 32) | pc as u64,
            shape: iterator.shape_ptr().as_ptr().addr(),
            proto: next_method.as_raw_bits() as usize,
            guard: 0,
            location: 1 << 23,
            _pad: 0,
        };
    }
    unsafe {
        *(fp.offset(dest_offsets as u32 as i32 as isize) as *mut Value) = value;
        *(fp.offset((dest_offsets >> 32) as u32 as i32 as isize) as *mut Value) = Value::bool(done);
    }
    1
}

/// Map/Set prototype operations handled by the builtin inline cache
/// (bit 26, op in the guard field). The generated code guards method
/// identity; this helper validates the receiver kind and performs the
/// operation directly on the collection data, mirroring the builtin
/// implementations (SameValueZero via ValueCollectionKey). Anything
/// else returns None and the generic call runs (including the
/// TypeError for a wrong receiver).
pub(super) fn jit_map_set_op(
    vm: &mut VM,
    receiver: Value,
    arg0: Value,
    arg1: Value,
    op: usize,
) -> Option<Value> {
    use crate::runtime::{
        intrinsics::{map_object::MapObject, set_object::SetObject},
        value::ValueCollectionKey,
    };
    if !receiver.is_object() {
        return None;
    }
    // Map.set and Set.add store +0 even when the caller passes -0.
    // Normalize before either insertion path so iteration exposes the same key.
    let arg0 = if matches!(op, 3 | 6) && arg0.is_negative_zero() {
        Value::number(0)
    } else {
        arg0
    };
    // Fast path without handles. Handles created here would otherwise
    // accumulate in the caller's handle scope (one block per 512
    // handles, all scanned by every GC), which dominated this helper's
    // cost. The string hash_code is already cached on flat strings, so
    // the remaining per-call work is the table probe; only an
    // unflattened concat key (flattening may allocate) or a full table
    // (insertion may grow) needs the scoped path below. No allocation
    // happens on the fast path, so raw receiver/key/value stay valid.
    let key_value = if arg0.is_string() {
        arg0.as_string()
            .as_flat_if_available()
            .map(|flat| Value::from(flat.as_string()))
    } else {
        Some(arg0)
    };
    // Outer None means "take the scoped path"; Some(None) is a miss
    // for the generic call (wrong receiver kind).
    let fast: Option<Option<Value>> = key_value.and_then(|key_value| {
        // Stack-fixed handle: ValueCollectionKey::from only flattens,
        // which is a no-op for the already-flat key above.
        let key =
            ValueCollectionKey::from(Handle::<Value>::from_fixed_non_heap_ptr(&key_value)).ok()?;
        let object = receiver.as_object();
        match op {
            // Map get / has / delete / set
            0..=3 if object.shape_ptr().kind() == HeapItemKind::MapObject => {
                let map = object.cast::<MapObject>();
                let mut data = map.map_data();
                match op {
                    0 => Some(Some(data.get(&key).copied().unwrap_or_else(Value::undefined))),
                    1 => Some(Some(Value::bool(data.contains_key(&key)))),
                    2 => Some(Some(Value::bool(data.remove(&key)))),
                    _ if data.num_entries_used() < data.capacity() => {
                        data.insert_without_growing(key, arg1);
                        Some(Some(receiver))
                    }
                    _ => match data.get_mut(&key) {
                        Some(slot) => {
                            *slot = arg1;
                            Some(Some(receiver))
                        }
                        // Full table, new key: scoped path grows it.
                        None => None,
                    },
                }
            }
            // Set has / delete / add
            4..=6 if object.shape_ptr().kind() == HeapItemKind::SetObject => {
                let set = object.cast::<SetObject>();
                let mut data = set.set_data_ptr();
                match op {
                    4 => Some(Some(Value::bool(data.contains(&key)))),
                    5 => Some(Some(Value::bool(data.remove(&key)))),
                    _ if data.num_entries_used() < data.capacity() => {
                        data.insert_without_growing(key);
                        Some(Some(receiver))
                    }
                    // A full table only needs to grow for a new element.
                    _ if data.contains(&key) => Some(Some(receiver)),
                    _ => None,
                }
            }
            _ => Some(None),
        }
    });
    if let Some(result) = fast {
        return result;
    }
    // Scoped path: concat key flattening and/or table growth may
    // allocate. The guard pops every handle created below; the result
    // is a raw Value read after any allocation, so it stays valid.
    let cx = vm.cx();
    handle_scope_guard!(cx);
    let receiver_handle = receiver.to_handle(cx);
    let arg0_handle = arg0.to_handle(cx);
    // Root arg1 before key flattening allocation can move it.
    let arg1_handle = arg1.to_handle(cx);
    match op {
        // Map get / has / delete / set
        0..=3 => {
            let map = receiver_handle.as_opt::<MapObject>()?;
            let key = ValueCollectionKey::from(arg0_handle).ok()?;
            match op {
                0 => Some(
                    map.map_data()
                        .get(&key)
                        .copied()
                        .unwrap_or_else(Value::undefined),
                ),
                1 => Some(Value::bool(map.map_data().contains_key(&key))),
                2 => Some(Value::bool(map.map_data().remove(&key))),
                _ => {
                    map.insert(cx, arg0_handle, arg1_handle).ok()?;
                    Some(*receiver_handle)
                }
            }
        }
        // Set has / delete / add
        4..=6 => {
            let set = receiver_handle.as_opt::<SetObject>()?;
            match op {
                4 => {
                    let key = ValueCollectionKey::from(arg0_handle).ok()?;
                    Some(Value::bool(set.set_data().contains(&key)))
                }
                5 => {
                    let key = ValueCollectionKey::from(arg0_handle).ok()?;
                    Some(Value::bool(set.set_data().remove(&key)))
                }
                _ => {
                    set.insert(cx, arg0_handle).ok()?;
                    Some(*receiver_handle)
                }
            }
        }
        _ => None,
    }
}

/// Generated-code entry for the Map/Set builtin inline cache.
/// offsets1 packs dest|receiver frame byte offsets, offsets2 packs
/// argv offset and the op. Returns 0 to fall through to the generic
/// call, else jit_done_status (result written to dest).
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_map_set_call(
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
    // Second argument sits one slot below argv (registers grow down).
    let arg1 = unsafe { *(fp.offset((argv - 8) as isize) as *const Value) };
    let op = (offsets2 >> 32) as usize;
    match jit_map_set_op(vm, receiver, arg0, arg1, op) {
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

/// First-call path for Map/Set prototype methods: identify the builtin,
/// perform the operation, and fill the inline cache (bit 26) so later
/// calls take the generated identity guard + helper path.
pub(super) fn jit_try_map_set<W: Width>(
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
    if argc != 1 && argc != 2 {
        return false;
    }
    let function = vm.read_register(instr.function());
    let realm = Some(vm.closure().realm_ptr());
    let (op, want_argc) = if is_builtin_function(function, RuntimeFunction::MapPrototype_get, realm)
    {
        (0, 1)
    } else if is_builtin_function(function, RuntimeFunction::MapPrototype_has, realm) {
        (1, 1)
    } else if is_builtin_function(function, RuntimeFunction::MapPrototype_delete, realm) {
        (2, 1)
    } else if is_builtin_function(function, RuntimeFunction::MapPrototype_set, realm) {
        (3, 2)
    } else if is_builtin_function(function, RuntimeFunction::SetPrototype_has, realm) {
        (4, 1)
    } else if is_builtin_function(function, RuntimeFunction::SetPrototype_delete, realm) {
        (5, 1)
    } else if is_builtin_function(function, RuntimeFunction::SetPrototype_add, realm) {
        (6, 1)
    } else {
        return false;
    };
    if argc != want_argc {
        return false;
    }
    let receiver = vm.read_register(instr.receiver());
    let arg0 = vm.read_register(instr.argv());
    let arg1 = if argc == 2 {
        // Argument registers are consecutive locals: the second sits one
        // slot below argv in the frame.
        let argv_offset = instr.argv().value().to_isize() * 8;
        unsafe { *((vm.fp() as *mut u8).offset(argv_offset - 8) as *const Value) }
    } else {
        Value::undefined()
    };
    let Some(result) = jit_map_set_op(vm, receiver, arg0, arg1, op) else {
        return false;
    };
    if code_id < 0xff_ffff {
        let slot = jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = jit_state::IcEntry {
            key: (code_id << 32) | u64::from(pc),
            shape: 0,
            proto: vm.read_register(instr.function()).as_raw_bits() as usize,
            guard: op,
            location: 1 << 26,
            _pad: 0,
        };
    }
    vm.write_register(instr.dest(), result);
    true
}
