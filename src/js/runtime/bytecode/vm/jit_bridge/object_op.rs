//! Private element access and `instanceof` for native code. Nothing here
//! allocates or runs user code. A helper that returns 0 has done nothing, and
//! the bytecode then runs in the interpreter's implementation.

use super::*;
use crate::runtime::{
    accessor::Accessor, bound_function_object::BoundFunctionObject, property::PropertyFlags,
};

/// `IcEntry::location` of a private `in` site: the answer in the low bit.
pub(in crate::runtime::bytecode) const PRIVATE_IN_ABSENT: u32 = 0;
pub(in crate::runtime::bytecode) const PRIVATE_IN_PRESENT: u32 = 1;

/// Ways of a private element site.
pub(in crate::runtime::bytecode) const PRIVATE_WAYS: usize = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::runtime::bytecode) enum PrivateOp {
    Get,
    Set,
    In,
}

unsafe fn register(fp: *mut u8, offset: i32) -> *mut Value {
    unsafe { fp.offset(offset as isize) as *mut Value }
}

/// Run a private element access on an own property that is not an accessor and
/// cache where it lives. The generated check compares the receiver's shape and
/// the private name, since one site sees a new name for each evaluation of the
/// class.
///
/// `registers` holds the object offset in the low half and the key offset in
/// the high half. `value` is the destination, or the source of a write.
/// `site` is `code id << 32 | operation << 28 | pc`.
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_private_op(
    vm: *mut VM,
    registers: u64,
    value: i32,
    site: u64,
) -> u32 {
    let vm = unsafe { &mut *vm };
    let fp = vm.fp() as *mut u8;
    let object = unsafe { *register(fp, registers as u32 as i32) };
    let key = unsafe { *register(fp, (registers >> 32) as i32) };
    let op = (site >> 28) & 0xf;
    if !object.is_object() || !key.is_symbol() || !key.as_symbol().is_private() {
        return 0;
    }
    let object = object.as_object();
    let shape = object.shape_ptr();
    // Map mode moves properties without a new shape, and shapes of prototype
    // objects change in place. Lazy properties of a closure have no value yet.
    if shape.is_map_mode() || shape.is_prototype_object() || shape.has_lazy_properties() {
        return 0;
    }
    let def = shape.lookup_own_property(PropertyKey::from_raw_value(key));
    let location = if op == PrivateOp::In as u64 {
        let present = def.is_some();
        unsafe { *register(fp, value) = Value::bool(present) };
        if present {
            PRIVATE_IN_PRESENT
        } else {
            PRIVATE_IN_ABSENT
        }
    } else {
        let Some(def) = def else { return 0 };
        let is_set = op == PrivateOp::Set as u64;
        if op == PrivateOp::Get as u64 && def.attributes.is_accessor() {
            record_private_getter(
                vm,
                object,
                key,
                ObjectValue::cached_location(def.location),
                site,
            );
            return 0;
        }
        if def.attributes.is_accessor()
            || (is_set && !def.attributes.contains(PropertyFlags::IS_PRIVATE_FIELD))
        {
            return 0;
        }
        let location = ObjectValue::cached_location(def.location);
        let (base, byte_offset, bits) = match location {
            CachedPropertyLocation::Inline { byte_offset } => {
                (object.as_ptr() as *mut u8, byte_offset, u32::from(byte_offset))
            }
            CachedPropertyLocation::External { byte_offset } => (
                object.named_properties_array().as_ptr() as *mut u8,
                byte_offset,
                u32::from(byte_offset) | (1 << 16),
            ),
        };
        unsafe {
            let slot = base.add(usize::from(byte_offset)) as *mut Value;
            if is_set {
                *slot = *register(fp, value);
            } else {
                *register(fp, value) = *slot;
            }
        }
        bits
    };
    let code_id = site >> 32;
    let pc = site & 0xfff_ffff;
    let entry = super::jit_state::IcEntry {
        key: (code_id << 32) | pc,
        shape: shape.as_ptr().addr(),
        proto: key.as_raw_bits() as usize,
        guard: 0,
        location,
        _pad: 0,
    };
    // The most recent miss goes first, the previous entry moves back.
    let base = super::jit_state::ic_slot(code_id, pc as usize) & !(PRIVATE_WAYS - 1);
    let ways = &mut vm.jit.ic_table[base..base + PRIVATE_WAYS];
    ways.rotate_right(1);
    ways[0] = entry;
    1
}

/// Record a private getter as an inline candidate. The read itself goes to the
/// interpreter.
fn record_private_getter(
    vm: &mut VM,
    object: HeapPtr<ObjectValue>,
    key: Value,
    location: CachedPropertyLocation,
    site: u64,
) {
    let accessor = object.lookup_cached_location_unchecked(location);
    let Some(getter) = accessor.as_pointer().cast::<Accessor>().get else {
        return;
    };
    let location = match location {
        CachedPropertyLocation::Inline { byte_offset } => u32::from(byte_offset),
        CachedPropertyLocation::External { byte_offset } => u32::from(byte_offset) | (1 << 16),
    };
    let name = key.as_raw_bits() as usize;
    let shape = object.shape_ptr();
    let pc = site & 0xfff_ffff;
    record_getter_at(vm, site >> 32, pc, object.into(), getter, shape, 0, name, location);
}

/// The checks of `ordinary_instance_of` that depend only on the shape of the
/// constructor. Returns where its `prototype` property is.
fn constructor_prototype_location(
    cx: Context,
    constructor: HeapPtr<ObjectValue>,
) -> Option<CachedPropertyLocation> {
    let shape = constructor.shape_ptr();
    if shape.kind() != HeapItemKind::ClosureObject
        || shape.is_map_mode()
        || shape.has_lazy_properties()
        || constructor.has_named_property(cx.symbols.has_instance())
        || BoundFunctionObject::is_bound_function(cx, constructor)
    {
        return None;
    }
    let def = shape.lookup_own_property(*cx.names.prototype())?;
    if def.attributes.is_accessor() {
        return None;
    }
    Some(ObjectValue::cached_location(def.location))
}

/// `object instanceof constructor` where the constructor is a function that
/// inherits the default Symbol.hasInstance. `site` keys the cache entry that
/// holds the result of `constructor_prototype_location`.
#[inline(always)]
fn ordinary_instance_of(vm: &mut VM, object: Value, constructor: Value, site: u64) -> Option<bool> {
    if !constructor.is_object() {
        return None;
    }
    let cx = vm.cx();
    let constructor = constructor.as_object();
    let shape = constructor.shape_ptr();
    let slot = super::jit_state::ic_slot(site >> 32, site as u32 as usize);
    let entry = &mut vm.jit.ic_table[slot];
    let location = if entry.key == site && entry.shape == shape.as_ptr().addr() {
        entry.location
    } else {
        let location = match constructor_prototype_location(cx, constructor)? {
            CachedPropertyLocation::Inline { byte_offset } => u32::from(byte_offset),
            CachedPropertyLocation::External { byte_offset } => u32::from(byte_offset) | (1 << 16),
        };
        // Shapes of prototype objects, such as a class with subclasses,
        // change in place.
        if !shape.is_prototype_object() {
            *entry = super::jit_state::IcEntry {
                key: site,
                shape: shape.as_ptr().addr(),
                proto: 0,
                guard: 0,
                location,
                _pad: 0,
            };
        }
        location
    };
    // Function.prototype[Symbol.hasInstance] cannot be changed, so it is
    // enough that no function on the way there defines another one.
    let function_prototype = cx.get_intrinsic_ptr(Intrinsic::FunctionPrototype);
    let mut link = shape.prototype_ptr()?;
    while !link.ptr_eq(&function_prototype) {
        if link.shape_ptr().kind() != HeapItemKind::ClosureObject
            || link.has_named_property(cx.symbols.has_instance())
        {
            return None;
        }
        link = link.shape_ptr().prototype_ptr()?;
    }
    if !object.is_object() {
        return Some(false);
    }
    let target = constructor.lookup_cached_location_unchecked(if location & (1 << 16) == 0 {
        CachedPropertyLocation::Inline { byte_offset: location as u16 }
    } else {
        CachedPropertyLocation::External { byte_offset: location as u16 }
    });
    if !target.is_object() {
        return None;
    }
    let target = target.as_object();
    let mut shape = object.as_object().shape_ptr();
    loop {
        if shape.kind() == HeapItemKind::ProxyObject {
            return None;
        }
        match shape.prototype_ptr() {
            None => return Some(false),
            Some(prototype) if prototype.ptr_eq(&target) => return Some(true),
            Some(prototype) => shape = prototype.shape_ptr(),
        }
    }
}

/// `registers` holds the object offset in the low half and the constructor
/// offset in the high half. `site` is `code id << 32 | pc`.
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_instance_of(
    vm: *mut VM,
    dest: i32,
    registers: u64,
    site: u64,
) -> u32 {
    let vm = unsafe { &mut *vm };
    let fp = vm.fp() as *mut u8;
    let object = unsafe { *register(fp, registers as u32 as i32) };
    let constructor = unsafe { *register(fp, (registers >> 32) as i32) };
    match ordinary_instance_of(vm, object, constructor, site) {
        Some(result) => {
            unsafe { *register(fp, dest) = Value::bool(result) };
            1
        }
        None => 0,
    }
}
