//! Native helpers and VM operations used by the baseline JIT.
//! This child module can reuse private interpreter operations without exposing them.

use super::*;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
mod builtin_op;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) mod chain;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
mod direct_link;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) mod object_op;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) mod regexp_native;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) mod typed_array;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) use direct_link::jit_direct_link;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) use self::builtin_op::jit_builtin_op_call;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
use self::builtin_op::{jit_try_builtin_op, op_index};
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
use super::super::jit::PlanVia;
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
use crate::runtime::intrinsics::rust_runtime::RuntimeFunction;

/// Handle scope for one generated-code helper invocation.
///
/// Helpers run inside the dispatch loop's handle scope, so handles
/// they create (directly or inside runtime calls: interning, shape
/// definition, call_object, nested dispatch escaping its result,
/// ...) would otherwise accumulate there until the whole dispatch
/// returns -- scanned and retained by every GC in between. The
/// interpreter guards each instruction the same way. Results a
/// helper produces are raw values written to frame slots, driver
/// state, or the heap before it returns, so they stay rooted
/// without the handles; the one escaping handle is a thrown value
/// stored in `JitHelperResult::error`, which is re-handled into
/// the parent scope on drop. Pass a null result for helpers that
/// cannot throw.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
struct JitHelperHandleScope {
    scope: Option<crate::runtime::gc::HandleScope>,
    cx: Context,
    result: *mut JitHelperResult,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
impl JitHelperHandleScope {
    fn new(cx: Context, result: *mut JitHelperResult) -> Self {
        Self {
            scope: Some(crate::runtime::gc::HandleScope::enter(cx)),
            cx,
            result,
        }
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
impl Drop for JitHelperHandleScope {
    fn drop(&mut self) {
        let scope = self.scope.take().expect("scope present until drop");
        if !self.result.is_null()
            && let Some(error) = unsafe { &mut *self.result }.error.take()
        {
            let error = scope.escape(self.cx, error);
            unsafe { &mut *self.result }.error = Some(error);
        } else {
            scope.exit();
        }
    }
}

/// Status of a helper that finished an operation which may have allocated:
/// 1 when done, 2 when done but a collection cleared the code cache since
/// `epoch` was read. The running body is orphaned then. Its patched shape and
/// global property addresses are never updated again and point into the old
/// semispace, so generated code must leave at the next instruction.
/// A helper that returns 0 needs no check: every such path ends in an exit or
/// in an effectful helper, which compares the epoch of the whole segment.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[inline(always)]
fn jit_done_status(vm: &VM, epoch: u64) -> u32 {
    if current_epoch(vm) == epoch { 1 } else { 2 }
}

/// Read the code epoch for a comparison across an allocation or a call.
/// The collector reaches the VM through the context and bumps the epoch while
/// the helper holds `&mut VM`. The compiler may assume that no such write
/// happens and fold a plain before/after comparison to "unchanged" (it did in
/// `jit_try_iterator_next`), so both reads must be volatile.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[inline(always)]
fn current_epoch(vm: &VM) -> u64 {
    unsafe { std::ptr::read_volatile(&raw const vm.jit.code_epoch) }
}

/// Slot of a GetNamedProperty site in the JIT inline-cache table.
/// Generated code embeds the slot; the helper fills the same slot.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn ic_slot(code_id: u64, pc: usize) -> usize {
    super::jit_state::ic_slot(code_id, pc)
}

/// Slot of an allocation site in the JIT alloc cache table.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn alloc_slot(code_id: u64, pc: usize) -> usize {
    super::jit_state::alloc_slot(code_id, pc)
}

/// Byte offset of the inline-cache table pointer from the VM pointer,
/// for generated code (which holds the VM pinned in R12).
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn ic_table_offset() -> i32 {
    (std::mem::offset_of!(VM, jit) + std::mem::offset_of!(super::jit_state::JitState, ic_table))
        as i32
}

/// Byte offsets for generated-code inline bump allocation. The VM
/// pointer is pinned in R12; the context pointer is loaded from the VM
/// to reach the GC epoch and the heap allocation pointer (segment-exit
/// region release). See the `alloc_*` fields on `VM`.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn alloc_table_offset() -> i32 {
    (std::mem::offset_of!(VM, jit) + std::mem::offset_of!(super::jit_state::JitState, alloc_table))
        as i32
}

/// Slot of a call site in the JIT chain-call table.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn call_slot(code_id: u64, pc: usize) -> usize {
    super::jit_state::call_slot(code_id, pc)
}

/// Byte offsets for generated-code chain calls: the call table and
/// code epoch inside JitState, the chain-call counter, and the VM
/// frame/stack fields the inline frame push maintains.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn call_table_offset() -> i32 {
    (std::mem::offset_of!(VM, jit) + std::mem::offset_of!(super::jit_state::JitState, call_table))
        as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn code_epoch_offset() -> i32 {
    (std::mem::offset_of!(VM, jit) + std::mem::offset_of!(super::jit_state::JitState, code_epoch))
        as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn chain_returns_offset() -> i32 {
    (std::mem::offset_of!(VM, jit)
        + std::mem::offset_of!(super::jit_state::JitState, chain_returns)) as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn chain_calls_offset() -> i32 {
    (std::mem::offset_of!(VM, jit) + std::mem::offset_of!(super::jit_state::JitState, chain_calls))
        as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn vm_fp_offset() -> i32 {
    std::mem::offset_of!(VM, fp) as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn vm_sp_offset() -> i32 {
    std::mem::offset_of!(VM, sp) as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn vm_published_pc_offset() -> i32 {
    std::mem::offset_of!(VM, published_pc) as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn vm_stack_limit_offset() -> i32 {
    std::mem::offset_of!(VM, stack_limit) as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn alloc_current_offset() -> i32 {
    std::mem::offset_of!(VM, alloc_current) as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn alloc_limit_offset() -> i32 {
    std::mem::offset_of!(VM, alloc_limit) as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn alloc_epoch_offset() -> i32 {
    std::mem::offset_of!(VM, alloc_epoch) as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn alloc_default_named_offset() -> i32 {
    std::mem::offset_of!(VM, alloc_default_named) as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn alloc_default_array_offset() -> i32 {
    std::mem::offset_of!(VM, alloc_default_array) as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn alloc_string_shape_offset() -> i32 {
    std::mem::offset_of!(VM, alloc_string_shape) as i32
}

/// Offset of the context pointer within the VM, and of the GC epoch /
/// heap allocation pointer within the context cell it points to.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn cx_offset() -> i32 {
    std::mem::offset_of!(VM, cx) as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn gc_epoch_offset() -> i32 {
    std::mem::offset_of!(crate::runtime::context::ContextCell, gc_epoch) as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn heap_current_offset() -> i32 {
    (std::mem::offset_of!(crate::runtime::context::ContextCell, heap)
        + crate::runtime::gc::Heap::current_field_offset()) as i32
}

/// Byte offset of the string-unit cache array from the VM pointer.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn helper_remaining_offset() -> i32 {
    std::mem::offset_of!(JitHelperResult, helper_remaining) as i32
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) fn string_units_offset() -> i32 {
    (std::mem::offset_of!(VM, jit) + std::mem::offset_of!(super::jit_state::JitState, string_units))
        as i32
}

/// Direct JIT safepoint: generated code has already spilled all live values to
/// the VM frame. This is GC-only and must never call JS or reenter the VM.
/// The C ABI does not permit Rust unwinding across the generated frame; a panic
/// in this helper therefore aborts rather than propagating through native code.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe extern "win64" fn jit_direct_gc(vm: *mut VM, next_offset: u32) {
    super::super::p1::helper(0);
    let cx = unsafe {
        let vm = &mut *vm;
        let function = vm.stack_frame().closure().function_ptr();
        let bytes = function.bytecode();
        assert!((next_offset as usize) < bytes.len());
        vm.publish_pc(bytes.as_ptr().add(next_offset as usize));
        vm.cx()
    };
    // No VM borrow, bytecode reference or movable pointer is live here. The
    // collector visits the published PC and boxed frame roots in place.
    crate::runtime::gc::Heap::run_gc(cx, crate::runtime::gc::GcType::Normal);
    unsafe {
        (*vm).jit.stats.gc_safepoints += 1;
        (*vm).jit.stats.direct_gc_calls += 1;
    }
}

/// The cache is read on every call; this path neither allocates nor enters JS.
/// The generated caller supplies trusted, aligned boxed-frame byte offsets and
/// an index belonging to the current frame's live bytecode cache array. The
/// polymorphic specialization stops at the first same-shape entry as the VM does.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
/// Fill one way of a multi-way inline cache for a site: keep an
/// existing entry for this shape, fill a free way next, and otherwise
/// replace the last way so earlier ways stay hot. The ways are the
/// aligned slot group.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn fill_ic(
    vm: &mut VM,
    code_id: u64,
    pc: usize,
    ways: usize,
    entry: super::jit_state::IcEntry,
    // Guard shape (address, validity epoch) for prototype /
    // primitive entries: the shape whose epoch the prelude
    // checks. Its chain is registered for invalidation because
    // the fill requested the boxed validity guard, so any
    // mutation in the chain bumps this epoch.
    guard_epoch: Option<(usize, u32)>,
) {
    let base = super::jit_state::ic_slot(code_id, pc) & !(ways - 1);
    // Prefer the existing way for this key+shape, then a free
    // way, and only then replace the last way. Picking the
    // first way owned by a different site (the previous rule)
    // made two sites sharing a group evict each other on every
    // fill -- the two transition stores of a two-field
    // constructor hash to one group, so each store missed to
    // the helper and refilled forever (~200ns per construct
    // instead of ~35ns).
    let mut slot = base + ways - 1;
    let mut free = None;
    for way in 0..ways {
        let candidate = &vm.jit.ic_table[base + way];
        if candidate.key == entry.key && candidate.shape == entry.shape {
            slot = base + way;
            free = None;
            break;
        }
        if candidate.key == 0 && free.is_none() {
            free = Some(base + way);
        }
    }
    if let Some(free) = free {
        slot = free;
    }
    let polymorphic = vm.jit.ic_table[base..base + ways]
        .iter()
        .any(|candidate| candidate.key == entry.key && candidate.shape != entry.shape);
    vm.jit.ic_table[slot] = entry;
    // Rewrite the inline cache in the code to the form for this entry. New external
    // properties have none and keep the IC walk.
    use super::super::jit::EpochVariant;
    let variant = if entry.location >> 31 != 0 {
        // Primitive receiver method fetch: proto field holds
        // the method value bits, guard shape is the intrinsic
        // prototype's shape.
        guard_epoch.map(|(guard_shape, epoch)| EpochVariant::Prim {
            is_bool: entry.location & (1 << 30) != 0,
            guard_shape,
            epoch,
            method_bits: entry.proto as u64,
        })
    } else if entry.location >> 16 == 1 << 6 {
        // A store to a new inline property.
        Some(EpochVariant::Transition {
            shape: entry.shape,
            guard: entry.guard,
            new_shape: entry.proto,
            disp: (entry.location & 0xffff) as i32,
        })
    } else if matches!(entry.location >> 17, 1 | 3) {
        Some(EpochVariant::Length { shape: entry.shape, is_array: entry.location >> 17 == 3 })
    } else if entry.location >> 17 != 0 {
        None
    } else if entry.guard != 0 && entry.proto != 0 {
        guard_epoch.map(|(guard_shape, epoch)| EpochVariant::Proto {
            shape: entry.shape,
            guard_shape,
            epoch,
            proto: entry.proto,
            disp: (entry.location & 0xffff) as i32,
            external: entry.location & (1 << 16) != 0,
        })
    } else if entry.proto == 0 && entry.guard == 0 {
        Some(EpochVariant::Own {
            shape: entry.shape,
            disp: (entry.location & 0xffff) as i32,
            external: entry.location & (1 << 16) != 0,
        })
    } else {
        None
    };
    if let Some(variant) = variant {
        vm.jit
            .code
            .patch_epoch_variant(code_id, pc, variant, polymorphic);
    }
}

/// Guard shape + epoch for a prototype entry with receiver
/// `shape`: the immediate prototype's shape, whose validity
/// epoch the prelude checks. Primitive receivers (string /
/// symbol / bigint) cache against their singleton shape, which
/// has no prototype pointer; their guard is the intrinsic
/// prototype's, matching fill_primitive's guard request on the
/// coerced wrapper.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn guard_epoch_for_shape(
    vm: &VM,
    shape: HeapPtr<crate::runtime::shape::Shape>,
) -> Option<(usize, u32)> {
    let guard_shape = if let Some(prototype) = shape.prototype_ptr() {
        prototype.shape_ptr()
    } else {
        let intrinsic = match shape.kind() {
            HeapItemKind::StringValue => Intrinsic::StringPrototype,
            HeapItemKind::SymbolValue => Intrinsic::SymbolPrototype,
            HeapItemKind::BigIntValue => Intrinsic::BigIntPrototype,
            _ => return None,
        };
        vm.cx().get_intrinsic(intrinsic).shape_ptr()
    };
    Some((guard_shape.as_ptr().addr(), guard_shape.validity_epoch()))
}

/// IC-seeded versioning: at compile time the interpreter cache
/// already knows each named-property site's shape(s) from warmup
/// execution. Seed the JIT inline cache from it so the first
/// native iterations hit instead of paying helper fills, and a
/// recompiled body (eviction, GC) starts warm. Entries mirror
/// exactly what the read/store helpers fill; generated code
/// revalidates shape and guard per use, and the table is cleared
/// on GC, so a stale seed can only miss.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn seed_ic_from_caches(
    vm: &mut VM,
    function: HeapPtr<BytecodeFunction>,
    code_id: u64,
    seeds: &[(usize, usize, bool)],
) {
    if code_id >= 0xff_ffff {
        return;
    }
    let Some(caches) = function.caches_ptr() else {
        return;
    };
    fn location_bits(location: CachedPropertyLocation) -> u32 {
        match location {
            CachedPropertyLocation::Inline { byte_offset } => u32::from(byte_offset),
            CachedPropertyLocation::External { byte_offset } => u32::from(byte_offset) | (1 << 16),
        }
    }
    for &(pc, cache_index, is_store) in seeds {
        if cache_index >= caches.len() {
            continue;
        }
        let mut entries = [Cache::Uninitialized; 4];
        let count = match caches.get(cache_index) {
            Cache::Polymorphic(poly) => {
                let slice = poly.as_slice();
                entries[..slice.len()].copy_from_slice(slice);
                slice.len()
            }
            single => {
                entries[0] = single;
                1
            }
        };
        for entry in &entries[..count] {
            let seeded = if is_store {
                match entry {
                    Cache::SetNamedProperty(SetNamedPropertyCache::Own {
                        shape,
                        location,
                        is_accessor: false,
                    }) => Some((shape.as_ptr().addr(), 0, 0, location_bits(*location), None)),
                    Cache::SetNamedProperty(SetNamedPropertyCache::TransitionStore {
                        shape,
                        guard,
                        new_shape,
                        location,
                    }) if guard.is_none_or(|guard| guard.is_valid()) => {
                        let bits = match location {
                            crate::runtime::transitions::PropertyLocation::Inline {
                                byte_offset,
                            } => u32::from(*byte_offset) | (1 << 22),
                            crate::runtime::transitions::PropertyLocation::ExternalArray {
                                index,
                            } => u32::from(*index) | (1 << 16) | (1 << 22),
                        };
                        Some((
                            shape.as_ptr().addr(),
                            new_shape.as_ptr().addr(),
                            guard.map_or(0, |guard| guard.inner_ptr()),
                            bits,
                            None,
                        ))
                    }
                    _ => None,
                }
            } else {
                match entry {
                    Cache::GetNamedProperty(GetNamedPropertyCache::Own {
                        shape,
                        location,
                        is_accessor: false,
                    }) => Some((shape.as_ptr().addr(), 0, 0, location_bits(*location), None)),
                    Cache::GetNamedProperty(GetNamedPropertyCache::Proto {
                        shape,
                        guard,
                        proto,
                        location,
                        is_accessor: false,
                    }) => Some((
                        shape.as_ptr().addr(),
                        proto.as_ptr().addr(),
                        guard.inner_ptr(),
                        location_bits(*location),
                        // Epoch prelude only when the guard is
                        // still valid; a stale seed must miss
                        // through the IC guard check to the
                        // helper instead of hitting on a fresh
                        // epoch captured after the mutation.
                        if guard.is_valid() {
                            guard_epoch_for_shape(vm, *shape)
                        } else {
                            None
                        },
                    )),
                    _ => None,
                }
            };
            if let Some((shape, proto, guard, location, guard_epoch)) = seeded {
                fill_ic(
                    vm,
                    code_id,
                    pc,
                    8,
                    super::jit_state::IcEntry {
                        key: (code_id << 32) | pc as u64,
                        shape,
                        proto,
                        guard,
                        location,
                        _pad: 0,
                    },
                    guard_epoch,
                );
            }
        }
    }
}

/// Megamorphic own-property read: the interpreter cache gives up
/// after four shapes (Cache::Failed), so a site seeing more shapes
/// would exit to the interpreter forever. This helper derives the
/// own data-property location directly from the receiver shape,
/// fills the eight-way JIT inline cache, and serves the value.
/// No JS entry; anything else returns 0 and the interpreter
/// executes the original instruction. Only the primitive receiver
/// path allocates (its validity guard), and it returns 2 if that
/// collected (see jit_done_status).
/// site = pc | code_id << 20; slots = dest | object << 32 (i32s);
/// name_bits is the property-key constant value.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_get_named_property_mega(
    vm: *mut VM,
    site: u64,
    name_bits: u64,
    slots: u64,
) -> u32 {
    super::super::p1::helper(1);
    let vm = unsafe { &mut *vm };
    let fp = vm.fp() as *mut u8;
    let dest = slots as u32 as i32;
    let object = (slots >> 32) as u32 as i32;
    let receiver = unsafe { *(fp.offset(object as isize) as *const Value) };
    let key = PropertyKey::from_raw_value(Value::from_raw_bits(name_bits));
    if !receiver.is_object() {
        // Primitive receiver (number/bool): method fetch such as
        // v.toFixed resolves on the intrinsic prototype. Fill a
        // primitive entry (location bit 31, bit 30 = bool) with
        // the method value bits, validated per use by the
        // prototype's own validity guard; generated code scans
        // for it at the slow label. Only own data properties of
        // the intrinsic prototype qualify (chain lookups such as
        // hasOwnProperty stay generic).
        let (intrinsic, kind_bit) = if receiver.is_number() {
            (Intrinsic::NumberPrototype, 0u32)
        } else if receiver.is_bool() {
            (Intrinsic::BooleanPrototype, 1u32 << 30)
        } else {
            return read_uncached(vm, dest, receiver, key);
        };
        let cx = vm.cx();
        let mut prototype = cx.get_intrinsic(intrinsic);
        let shape = prototype.shape_ptr();
        if shape.is_map_mode() {
            return 0;
        }
        let Some(def) = shape.lookup_own_property(key) else {
            return 0;
        };
        if def.attributes.is_accessor() {
            return 0;
        }
        let location = ObjectValue::cached_location(def.location);
        let epoch = current_epoch(vm);
        let Ok(guard) = prototype.request_own_validity_guard(cx) else {
            return 0;
        };
        // Guard allocation may GC: re-derive shape/value from the
        // rooted prototype instead of stale raw copies.
        let shape = prototype.shape_ptr();
        let value = prototype.lookup_cached_location_unchecked(location);
        let code_id = site >> 20;
        let pc = (site & 0xf_ffff) as usize;
        // One way: the entry lives at the site's exact slot
        // (still inside the eight-way group generated code
        // scans), so it cannot thrash with a single-slot
        // builtin-call entry that happens to share the group
        // base, as (i*1.25).toString() otherwise does.
        fill_ic(
            vm,
            code_id,
            pc,
            1,
            super::jit_state::IcEntry {
                key: (code_id << 32) | pc as u64,
                shape: shape.as_ptr().addr(),
                proto: value.as_raw_bits() as usize,
                guard: guard.inner_ptr(),
                location: (1 << 31) | kind_bit,
                _pad: 0,
            },
            Some((shape.as_ptr().addr(), shape.validity_epoch())),
        );
        unsafe { *(fp.offset(dest as isize) as *mut Value) = value };
        return jit_done_status(vm, epoch);
    }
    let receiver = receiver.as_object();
    let shape = receiver.shape_ptr();
    // Lazy closure slots are unfilled; miss to the generic path, which
    // materializes before reading.
    if shape.is_map_mode() || shape.is_prototype_object() || shape.has_lazy_properties() {
        return read_uncached(vm, dest, receiver.into(), key);
    }
    let Some(def) = shape.lookup_own_property(key) else {
        return read_uncached(vm, dest, receiver.into(), key);
    };
    if def.attributes.is_accessor() {
        return 0;
    }
    let location = ObjectValue::cached_location(def.location);
    let value = receiver.lookup_cached_location_unchecked(location);
    let code_id = site >> 20;
    let pc = (site & 0xf_ffff) as usize;
    let location = match location {
        CachedPropertyLocation::Inline { byte_offset } => u32::from(byte_offset),
        CachedPropertyLocation::External { byte_offset } => u32::from(byte_offset) | (1 << 16),
    };
    if vm.jit.may_fill_ic(code_id, pc) {
        fill_ic(
            vm,
            code_id,
            pc,
            8,
            super::jit_state::IcEntry {
                key: (code_id << 32) | pc as u64,
                shape: shape.as_ptr().addr(),
                proto: 0,
                guard: 0,
                location,
                _pad: 0,
            },
            None,
        );
    }
    unsafe { *(fp.offset(dest as isize) as *mut Value) = value };
    1
}

/// Read a property that is inherited or missing, at a site with many shapes. Such an
/// entry of the inline cache would need a guard for each shape.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn read_uncached(vm: &mut VM, dest: i32, receiver: Value, key: PropertyKey) -> u32 {
    match GetNamedPropertyCache::read_data_property(vm.cx(), receiver, key) {
        Some(value) => {
            unsafe { *(vm.fp() as *mut u8).offset(dest as isize).cast::<Value>() = value };
            1
        }
        None => 0,
    }
}

/// Megamorphic own-property store, mirroring the read helper: derive
/// the own writable data-property location from the receiver shape,
/// fill the eight-way store inline cache, and perform the store.
/// site = pc | code_id << 20; slots = object | value << 32 (i32s).
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_set_named_property_mega(
    vm: *mut VM,
    site: u64,
    name_bits: u64,
    slots: u64,
) -> u32 {
    super::super::p1::helper(2);
    let vm = unsafe { &mut *vm };
    let fp = vm.fp() as *mut u8;
    let object = slots as u32 as i32;
    let value_slot = (slots >> 32) as u32 as i32;
    let receiver = unsafe { *(fp.offset(object as isize) as *const Value) };
    if !receiver.is_object() {
        return 0;
    }
    let mut receiver = receiver.as_object();
    let shape = receiver.shape_ptr();
    if shape.is_map_mode() || shape.is_prototype_object() || shape.has_lazy_properties() {
        return 0;
    }
    let key = PropertyKey::from_raw_value(Value::from_raw_bits(name_bits));
    let Some(def) = shape.lookup_own_property(key) else {
        return 0;
    };
    if def.attributes.is_accessor() || !def.attributes.is_writable() {
        return 0;
    }
    let location = ObjectValue::cached_location(def.location);
    let value = unsafe { *(fp.offset(value_slot as isize) as *const Value) };
    receiver.set_cached_location_unchecked(location, value);
    let code_id = site >> 20;
    let pc = (site & 0xf_ffff) as usize;
    let location = match location {
        CachedPropertyLocation::Inline { byte_offset } => u32::from(byte_offset),
        CachedPropertyLocation::External { byte_offset } => u32::from(byte_offset) | (1 << 16),
    };
    fill_ic(
        vm,
        code_id,
        pc,
        8,
        super::jit_state::IcEntry {
            key: (code_id << 32) | pc as u64,
            shape: shape.as_ptr().addr(),
            proto: 0,
            guard: 0,
            location,
            _pad: 0,
        },
        None,
    );
    1
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe extern "win64" fn jit_set_named_property<const POLYMORPHIC: bool>(
    vm: *mut VM,
    object: i32,
    value: i32,
    // cache index (20 bits) | bytecode pc (20 bits) | code id (24 bits)
    packed: u64,
) -> u32 {
    super::super::p1::helper(3);
    let cache_index = (packed & 0xf_ffff) as usize;
    let vm = unsafe { &mut *vm };
    let fp = vm.fp() as *mut u8;
    let receiver = unsafe { *(fp.offset(object as isize) as *const Value) };
    if !receiver.is_object() {
        return 0;
    }
    let mut receiver = receiver.as_object();
    let shape = receiver.shape_ptr();
    if shape.is_map_mode() || shape.is_prototype_object() || shape.has_lazy_properties() {
        return 0;
    }
    // Own store, or a shape transition that needs no allocation. The
    // transition form also serves DefineNamedProperty, whose operand
    // layout and cache are the same; misses execute the original
    // instruction through the effectful helper.
    enum Store {
        Own(CachedPropertyLocation),
        Transition {
            new_shape: HeapPtr<Shape>,
            guard: Option<crate::runtime::shape::ValidityGuard>,
            location: PropertyLocation,
        },
    }
    let cache = vm.caches().get(cache_index);
    let (store, poly) = match cache {
        Cache::SetNamedProperty(SetNamedPropertyCache::Own {
            shape: cached_shape,
            location,
            is_accessor: false,
        }) if cached_shape.ptr_eq(&shape) => (Store::Own(location), false),
        Cache::SetNamedProperty(SetNamedPropertyCache::TransitionStore {
            shape: cached_shape,
            guard,
            new_shape,
            location,
        }) if cached_shape.ptr_eq(&shape) => {
            (Store::Transition { new_shape, guard, location }, false)
        }
        Cache::Polymorphic(entries) if POLYMORPHIC => {
            let mut found = None;
            for entry in entries.as_slice() {
                let Cache::SetNamedProperty(entry) = entry else {
                    break;
                };
                let entry_shape = match entry {
                    SetNamedPropertyCache::Own { shape, .. }
                    | SetNamedPropertyCache::ProtoAccessor { shape, .. }
                    | SetNamedPropertyCache::TransitionStore { shape, .. } => shape,
                };
                if entry_shape.ptr_eq(&shape) {
                    found = match entry {
                        SetNamedPropertyCache::Own { location, is_accessor: false, .. } => {
                            Some(Store::Own(*location))
                        }
                        SetNamedPropertyCache::TransitionStore {
                            guard,
                            new_shape,
                            location,
                            ..
                        } => Some(Store::Transition {
                            new_shape: *new_shape,
                            guard: *guard,
                            location: *location,
                        }),
                        _ => None,
                    };
                    break;
                }
            }
            let Some(store) = found else {
                return 0;
            };
            (store, true)
        }
        _ => return 0,
    };
    let value = unsafe { *(fp.offset(value as isize) as *const Value) };
    // Validate and perform before filling the inline cache, so a
    // transition that must grow (or whose guard is invalid) leaves no
    // entry behind and takes the effectful path.
    let (proto, guard, location_bits) = match store {
        Store::Own(location) => {
            receiver.set_cached_location_unchecked(location, value);
            let location_bits = match location {
                CachedPropertyLocation::Inline { byte_offset } => u32::from(byte_offset),
                CachedPropertyLocation::External { byte_offset } => {
                    u32::from(byte_offset) | (1 << 16)
                }
            };
            (0, 0, location_bits)
        }
        Store::Transition { new_shape, guard, location } => {
            if let Some(guard) = guard
                && !guard.is_valid()
            {
                return 0;
            }
            let location_bits = match location {
                PropertyLocation::Inline { byte_offset } => {
                    receiver.set_shape(new_shape);
                    receiver.set_inline_property_unchecked(byte_offset as usize, value);
                    u32::from(byte_offset) | (1 << 22)
                }
                PropertyLocation::ExternalArray { index } => {
                    if receiver.named_properties_map_opt().is_some() {
                        return 0;
                    }
                    let mut array = receiver.named_properties_array();
                    if array.is_full() || array.len() != index as usize {
                        return 0;
                    }
                    receiver.set_shape(new_shape);
                    array.push_without_growing(value);
                    u32::from(index) | (1 << 16) | (1 << 22)
                }
            };
            (
                new_shape.as_ptr().addr(),
                guard.map_or(0, |guard| guard.inner_ptr()),
                location_bits,
            )
        }
    };
    // Fill the JIT inline cache for this store site.
    let code_id = packed >> 40;
    if code_id != 0xff_ffff {
        let pc = ((packed >> 20) & 0xf_ffff) as usize;
        fill_ic(
            vm,
            code_id,
            pc,
            8,
            super::jit_state::IcEntry {
                key: (code_id << 32) | pc as u64,
                shape: shape.as_ptr().addr(),
                proto,
                guard,
                location: location_bits,
                _pad: 0,
            },
            None,
        );
    }
    if poly {
        vm.jit.backoff_stats.native_polymorphic_own_store_hits += 1;
    } else {
        vm.jit.backoff_stats.native_set_named_property_hits += 1;
    }
    1
}

// These helpers use live frame state and neither allocate nor call JavaScript.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe extern "win64" fn jit_load_scope(vm: *mut VM, dest: i32, index: u32, depth: u32) -> u32 {
    super::super::p1::helper(4);
    let vm = unsafe { &mut *vm };
    let value = vm.load_from_scope_at_depth(index as usize, depth as usize);
    unsafe { *(vm.fp().cast::<u8>().offset(dest as isize) as *mut Value) = value };
    1
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe extern "win64" fn jit_store_scope(vm: *mut VM, source: i32, index: u32, depth: u32) -> u32 {
    super::super::p1::helper(5);
    let vm = unsafe { &mut *vm };
    let value = unsafe { *(vm.fp().cast::<u8>().offset(source as isize) as *const Value) };
    vm.store_to_scope_at_depth(index as usize, depth as usize, value);
    1
}

// These operations use the active frame and do not allocate or reenter JS.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_load_module(
    vm: *mut VM,
    dest: i32,
    index: u32,
    depth: u32,
) -> u32 {
    super::super::p1::helper(6);
    let vm = unsafe { &mut *vm };
    let value = vm
        .load_from_module_scope_at_depth(index as usize, depth as usize)
        .get();
    if value.is_empty() {
        return 0;
    }
    unsafe { *(vm.fp().cast::<u8>().offset(dest as isize) as *mut Value) = value };
    1
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_store_module(
    vm: *mut VM,
    source: i32,
    index: u32,
    depth: u32,
) -> u32 {
    super::super::p1::helper(7);
    let vm = unsafe { &mut *vm };
    let value = unsafe { *(vm.fp().cast::<u8>().offset(source as isize) as *const Value) };
    vm.load_from_module_scope_at_depth(index as usize, depth as usize)
        .set(value);
    1
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_pop_scope(
    vm: *mut VM,
    _: i32,
    _: u32,
    _: u32,
) -> u32 {
    super::super::p1::helper(8);
    let vm = unsafe { &mut *vm };
    let parent = vm.scope().parent_ptr();
    *vm.stack_frame().scope_mut() = parent;
    1
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_check_iterator_object(
    vm: *mut VM,
    source: i32,
    _: u32,
    _: u32,
) -> u32 {
    super::super::p1::helper(9);
    let vm = unsafe { &mut *vm };
    let value = unsafe { *(vm.fp().cast::<u8>().offset(source as isize) as *const Value) };
    u32::from(value.is_object())
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_type_or_super(
    vm: *mut VM,
    dest: i32,
    source: i32,
    // operation (1 bit) | pc (20 bits) << 1 | (code id + 1) << 21;
    // a zero code-id field disables inline-cache filling.
    packed: u64,
) -> u32 {
    super::super::p1::helper(10);
    let vm = unsafe { &mut *vm };
    let operation = (packed & 1) as u32;
    let value = unsafe { *(vm.fp().cast::<u8>().offset(source as isize) as *const Value) };
    let result = if operation == 0 {
        let result = *eval_typeof(vm.cx(), value).as_value();
        let code_id = (packed >> 21).wrapping_sub(1);
        if packed >> 21 != 0 {
            let pc = ((packed >> 1) & 0xf_ffff) as usize;
            let slot = super::jit_state::ic_slot(code_id, pc);
            // Type class key, matching the generated classification:
            // SMI 1, bool 2, null 3, undefined 4, double 5, pointer
            // 16 + heap item kind.
            let class = if value.is_smi() {
                1
            } else if value.is_bool() {
                2
            } else if value.is_null() {
                3
            } else if value.is_undefined() {
                4
            } else if value.is_pointer() {
                16 + value.as_pointer().shape().kind() as usize
            } else {
                5
            };
            vm.jit.ic_table[slot] = super::jit_state::IcEntry {
                key: (code_id << 32) | pc as u64,
                shape: class,
                proto: result.as_raw_bits() as usize,
                guard: 0,
                location: 1 << 21,
                _pad: 0,
            };
        }
        result
    } else {
        if !value.is::<ClosureObject>() {
            return 0;
        }
        value
            .as_object()
            .prototype()
            .map(|o| o.as_value())
            .unwrap_or(Value::null())
    };
    unsafe { *(vm.fp().cast::<u8>().offset(dest as isize) as *mut Value) = result };
    1
}

// No allocation or observable conversion occurs on this path. A miss leaves
// the destination untouched so the interpreter can execute the original PC.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe extern "win64" fn jit_numeric(
    vm: *mut VM,
    dest: i32,
    source: i32,
    operation: super::super::jit::JitNumericOp,
) -> u32 {
    super::super::p1::helper(11);
    use super::super::jit::JitNumericOp;
    let vm = unsafe { &mut *vm };
    let fp = vm.fp().cast::<u8>();
    let value = unsafe { *(fp.offset(source as isize) as *const Value) };
    let result = if matches!(operation, JitNumericOp::Negate) {
        if !value.is_number() {
            return 0;
        }
        Value::number(-value.as_number())
    } else if value.is_number()
        || (matches!(operation, JitNumericOp::ToNumeric) && value.is_bigint())
    {
        value
    } else if value.is_bool() {
        Value::smi(i32::from(value.as_bool()))
    } else if value.is_null() {
        Value::smi(0)
    } else if value.is_undefined() {
        Value::number(f64::NAN)
    } else {
        return 0;
    };
    unsafe { *(fp.offset(dest as isize) as *mut Value) = result };
    1
}

/// Primitive ToString for the ToString instruction (template
/// interpolations): strings are handled in generated code, numbers
/// format directly, bool/null/undefined/BigInt convert without JS.
/// Objects (ToPrimitive may run user code) and Symbols (TypeError)
/// return 0 with the destination untouched, so the generic
/// effectful path executes the instruction with full semantics.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_primitive_to_string_value(vm: &mut VM, value: Value) -> Option<Value> {
    let mut cx = vm.cx();
    if value.is_string() {
        Some(value)
    } else if value.is_smi() && (0..256).contains(&value.as_smi()) {
        let index = value.as_smi() as usize;
        if let Some(cached) = vm.jit.smi_strings[index] {
            return Some(Value::from(cached.as_string()));
        }
        let result = jit_number_to_string_value(cx, value)?;
        let string = result.as_string();
        if string.is_flat() {
            vm.jit.smi_strings[index] = Some(string.as_flat());
        }
        Some(result)
    } else if value.is_number() {
        jit_number_to_string_value(cx, value)
    } else if value.is_bool() {
        let text = if value.as_bool() { "true" } else { "false" };
        cx.alloc_string(text).ok().map(|s| *s.as_value())
    } else if value.is_null() {
        cx.alloc_string("null").ok().map(|s| *s.as_value())
    } else if value.is_undefined() {
        cx.alloc_string("undefined").ok().map(|s| *s.as_value())
    } else if value.is_bigint() {
        let text = value.as_bigint().bigint().to_string();
        cx.alloc_string(&text).ok().map(|s| *s.as_value())
    } else {
        None
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_to_string_fast(
    vm: *mut VM,
    dest: i32,
    source: i32,
    _: i32,
) -> u32 {
    super::super::p1::helper(12);
    let vm = unsafe { &mut *vm };
    let _scope = JitHelperHandleScope::new(vm.cx(), std::ptr::null_mut());
    let epoch = current_epoch(vm);
    let fp = vm.fp().cast::<u8>();
    let value = unsafe { *(fp.offset(source as isize) as *const Value) };
    let Some(result) = jit_primitive_to_string_value(vm, value) else {
        return 0;
    };
    // Allocation may have moved the frame; re-read fp before writing.
    let fp = vm.fp().cast::<u8>();
    unsafe { *(fp.offset(dest as isize) as *mut Value) = result };
    jit_done_status(vm, epoch)
}

/// Short one-byte concatenation built directly as a flat string
/// instead of a concat rope. Rope operands pay flattening (a Vec
/// allocation, a second heap allocation, and a copy) at the first
/// content access -- Map/Set keys (`"k" + i`), dynamic property
/// keys, and hash probes all flatten immediately, so for short
/// results the rope only adds work. The threshold bounds the copy
/// cost of accumulation chains (`s += ...` stays a rope once the
/// result grows past it). String identity/representation is
/// unobservable, so this matches concat semantics exactly.
/// Returns None (caller builds a rope) for non-flat, two-byte, or
/// long operands, and on allocation failure.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_short_flat_concat(vm: &mut VM, left: Value, right: Value) -> Option<Value> {
    let cx = vm.cx();
    use crate::common::string::StringWidth;
    const MAX_FLAT_CONCAT_LEN: usize = 32;
    let left_flat = left.as_string().as_flat_if_available()?;
    let right_flat = right.as_string().as_flat_if_available()?;
    if left_flat.width() != StringWidth::OneByte || right_flat.width() != StringWidth::OneByte {
        return None;
    }
    let total = left_flat.len() as usize + right_flat.len() as usize;
    if total > MAX_FLAT_CONCAT_LEN {
        return None;
    }
    // Copy into a stack buffer before allocating: the allocation
    // may GC and move both operands.
    let mut buf = [0u8; MAX_FLAT_CONCAT_LEN];
    for i in 0..left_flat.len() {
        buf[i as usize] = left_flat.code_unit_at(i) as u8;
    }
    for i in 0..right_flat.len() {
        buf[left_flat.len() as usize + i as usize] = right_flat.code_unit_at(i) as u8;
    }
    // Canonical cache for short results: repeated fresh keys
    // (`"k" + i` in a loop) return the same flat string, skipping
    // both the allocation and the hash_code recomputation at the
    // first Map/Set/property probe. Content-validated, weak
    // (repaired on GC); string identity is unobservable.
    let slot = if total <= 16 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325 ^ total as u64;
        for &byte in &buf[..total] {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        let slot = (hash ^ (hash >> 32)) as usize & (super::jit_state::SHORT_STRING_SLOTS - 1);
        let entry = vm.jit.short_strings[slot];
        if entry.len as usize == total
            && entry.bytes[..total] == buf[..total]
            && let Some(flat) = entry.flat
        {
            return Some(Value::from(flat.as_string()));
        }
        Some(slot)
    } else {
        None
    };
    let flat =
        crate::runtime::string_value::FlatString::from_one_byte_slice(cx, &buf[..total]).ok()?;
    if let Some(slot) = slot {
        let mut bytes = [0u8; 16];
        bytes[..total].copy_from_slice(&buf[..total]);
        vm.jit.short_strings[slot] =
            super::jit_state::ShortStringEntry { flat: Some(flat), len: total as u8, bytes };
    }
    Some(Value::from(flat.as_string()))
}

/// String concatenation for Add when generated code proved one
/// operand is a string and the other is a string or a non-pointer
/// primitive (template literal chains and `s += ...` otherwise pay
/// the generic effectful helper -- decode, activation capture,
/// ToPrimitive protocol -- per fragment). The helper revalidates
/// both operands: an object/Symbol other operand, or a length
/// overflow, returns 0 before any side effect so the numeric-miss
/// generic path runs (and throws) with full semantics. An empty
/// operand returns the other string without allocating; string
/// identity is unobservable, so this matches concat semantics.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_string_add(
    vm: *mut VM,
    dest: i32,
    lhs: i32,
    rhs: i32,
) -> u32 {
    super::super::p1::helper(13);
    unsafe { jit_string_add_inner(vm, dest, lhs, rhs, false) }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
/// Add whose result feeds the next Add (template-literal
/// chains): prefer a rope node over a short flat copy. The
/// flat copy is allocation + memcpy garbage that the next
/// concat immediately discards, and under heap pressure from
/// prior work that garbage is what triggers collections
/// inside the chain; a rope node is the interpreter's shape.
/// The single-Add key shape (`"k" + i`) keeps the flat path,
/// where flattening would otherwise be paid at first probe.
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_string_add_chain(
    vm: *mut VM,
    dest: i32,
    lhs: i32,
    rhs: i32,
) -> u32 {
    super::super::p1::helper(14);
    unsafe { jit_string_add_inner(vm, dest, lhs, rhs, true) }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe fn jit_string_add_inner(
    vm: *mut VM,
    dest: i32,
    lhs: i32,
    rhs: i32,
    prefer_rope: bool,
) -> u32 {
    let vm = unsafe { &mut *vm };
    let cx = vm.cx();
    let _scope = JitHelperHandleScope::new(cx, std::ptr::null_mut());
    let epoch = current_epoch(vm);
    let fp = vm.fp().cast::<u8>();
    let left = unsafe { *(fp.offset(lhs as isize) as *const Value) };
    let right = unsafe { *(fp.offset(rhs as isize) as *const Value) };
    if !left.is_string() && !right.is_string() {
        return 0;
    }
    // Root both operands before any conversion allocation can move
    // them; converted results are rooted before the next allocation.
    let left_root = left.to_handle(cx);
    let right_root = right.to_handle(cx);
    let Some(left_string) = jit_primitive_to_string_value(vm, *left_root) else {
        return 0;
    };
    let left_handle = left_string.to_handle(cx).as_string();
    let Some(right_string) = jit_primitive_to_string_value(vm, *right_root) else {
        return 0;
    };
    let right_handle = right_string.to_handle(cx).as_string();
    let result = if left_handle.is_empty() {
        *right_handle.as_value()
    } else if right_handle.is_empty() {
        *left_handle.as_value()
    } else if !prefer_rope
        && let Some(flat) =
            jit_short_flat_concat(vm, *left_handle.as_value(), *right_handle.as_value())
    {
        flat
    } else {
        match crate::runtime::string_value::StringValue::concat(cx, left_handle, right_handle) {
            Ok(concat) => *concat.as_value(),
            Err(_) => return 0,
        }
    };
    let fp = vm.fp().cast::<u8>();
    unsafe { *(fp.offset(dest as isize) as *mut Value) = result };
    if !prefer_rope {
        jit_maybe_reserve_alloc_region(vm, 256);
    }
    jit_done_status(vm, epoch)
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe extern "win64" fn jit_load_constant(vm: *mut VM, dest: i32, index: u32, _: u32) -> u32 {
    super::super::p1::helper(15);
    let vm = unsafe { &mut *vm };
    let value = vm.constant_table().get_constant(index as usize);
    unsafe { *(vm.fp().cast::<u8>().offset(dest as isize) as *mut Value) = value };
    1
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe extern "win64" fn jit_load_global(vm: *mut VM, dest: i32, packed: u64, _: u32) -> u32 {
    super::super::p1::helper(16);
    let vm = unsafe { &mut *vm };
    let index = (packed & 0xf_ffff) as usize;
    if let Cache::GlobalProperty(cache) = vm.caches().get(index) {
        if let GlobalPropertyCacheResult::Data(property) = cache.try_match_load() {
            let code_id = packed >> 40;
            if code_id != 0xff_ffff {
                let pc = ((packed >> 20) & 0xf_ffff) as usize;
                let slot = super::jit_state::ic_slot(code_id, pc);
                vm.jit.ic_table[slot] = super::jit_state::IcEntry {
                    key: (code_id << 32) | pc as u64,
                    shape: 0,
                    proto: property.as_ptr().addr(),
                    guard: 0,
                    location: 1 << 19,
                    _pad: 0,
                };
                // try_match_load just validated data form, so the
                // property's current epoch is the valid epoch.
                vm.jit.code.patch_epoch_variant(
                    code_id,
                    pc,
                    super::super::jit::EpochVariant::Global {
                        property: property.as_ptr().addr(),
                        epoch: property.validity_epoch(),
                    },
                    false,
                );
            }
            unsafe {
                *(vm.fp().cast::<u8>().offset(dest as isize) as *mut Value) = property.value()
            };
            return 1;
        }
    }
    0
}

/// Record a getter found by a named read as an inline candidate, and cache
/// where its accessor lives for the generated guard. The read itself still
/// goes to the interpreter.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn record_getter(
    vm: &mut VM,
    packed: u64,
    receiver: Value,
    getter: HeapPtr<ObjectValue>,
    entry: Option<GetNamedPropertyCache>,
) {
    let code_id = packed >> 40;
    let pc = (packed >> 20) & 0xf_ffff;
    let Some((shape, proto, guard, location)) = entry.and_then(getter_location) else {
        return;
    };
    record_getter_at(vm, code_id, pc, receiver, getter, shape, proto, guard, location);
}

/// Create the array for a rest parameter. Returns 0 to leave it to the interpreter, 1
/// when done, 2 when done after a collection.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_rest_parameter(
    vm: *mut VM,
    dest: i32,
) -> u32 {
    let vm = unsafe { &mut *vm };
    let epoch = current_epoch(vm);
    crate::handle_scope!(vm.cx(), {
        match vm.create_rest_array() {
            Ok(array) => {
                let dest = unsafe { (vm.fp() as *mut u8).offset(dest as isize) };
                unsafe { *dest.cast::<Value>() = *array.as_value() };
                jit_done_status(vm, epoch)
            }
            Err(_) => 0,
        }
    })
}

/// Location bit of an inline cache entry whose property has a getter. The entry for the
/// `typeof` of a value has only this bit.
pub(in crate::runtime::bytecode) const ACCESSOR_LOCATION: u32 = 1 << 21;

/// Let the shared code for reads find a getter, and call it if it is compiled.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn cache_getter(
    vm: &mut VM,
    packed: u64,
    getter: HeapPtr<ObjectValue>,
    entry: Option<GetNamedPropertyCache>,
) {
    let code_id = packed >> 40;
    if code_id == 0xff_ffff || !super::super::jit::chain_enabled() {
        return;
    }
    let Some(getter) = getter.as_opt::<ClosureObject>() else {
        return;
    };
    let Some((shape, proto, guard, location)) = entry.and_then(getter_location) else {
        return;
    };
    let pc = ((packed >> 20) & 0xf_ffff) as usize;
    let entry = super::jit_state::IcEntry {
        key: (code_id << 32) | pc as u64,
        shape: shape.as_ptr().addr(),
        proto,
        guard,
        location: location | ACCESSOR_LOCATION,
        _pad: 0,
    };
    fill_ic(vm, code_id, pc, 8, entry, None);
    vm.publish_chain_target(getter);
}

/// Shape, holder, guard and location of a getter in the cache of the interpreter, as in
/// `IcEntry`.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn getter_location(entry: GetNamedPropertyCache) -> Option<(HeapPtr<Shape>, usize, usize, u32)> {
    let (shape, proto, guard, location) = match entry {
        GetNamedPropertyCache::Own { shape, location, is_accessor: true } => {
            (shape, 0, 0, location)
        }
        GetNamedPropertyCache::Proto { shape, guard, proto, location, is_accessor: true } => {
            (shape, proto.as_ptr().addr(), guard.inner_ptr(), location)
        }
        _ => return None,
    };
    let location = match location {
        CachedPropertyLocation::Inline { byte_offset } => u32::from(byte_offset),
        CachedPropertyLocation::External { byte_offset } => u32::from(byte_offset) | (1 << 16),
    };
    Some((shape, proto, guard, location))
}

/// `guard` is the validity guard of the prototype chain, or the private name
/// at a private read.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[allow(clippy::too_many_arguments)]
fn record_getter_at(
    vm: &mut VM,
    code_id: u64,
    pc: u64,
    receiver: Value,
    getter: HeapPtr<ObjectValue>,
    shape: HeapPtr<Shape>,
    proto: usize,
    guard: usize,
    location: u32,
) {
    if code_id == 0xff_ffff || vm.cx().options.jit_read_tier.is_some() || !receiver.is_object() {
        return;
    }
    let Some(getter) = getter
        .as_opt::<ClosureObject>()
        .filter(|getter| getter.function_ptr().runtime_function_id().is_none())
    else {
        return;
    };
    record_inline_target(vm, pc as u32, code_id, getter, Some(receiver), &[], PlanVia::Getter);
    // Only a site with a plan reads the entry.
    let base = vm
        .stack_frame()
        .closure()
        .function_ptr()
        .bytecode()
        .as_ptr()
        .addr();
    if vm
        .jit
        .inline_sites
        .get(&(base, pc as usize))
        .is_some_and(|site| site.entries.iter().any(|entry| entry.plan.is_some()))
    {
        let slot = super::jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = super::jit_state::IcEntry {
            key: super::super::jit::GETTER_IC_KEY | (code_id << 32) | pc,
            shape: shape.as_ptr().addr(),
            proto,
            guard,
            location,
            _pad: 0,
        };
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_get_named_property<
    const STATS: bool,
    const ARRAY_LENGTH: bool,
    const PROTO: bool,
    const DEFAULT_READ: bool,
>(
    vm: *mut VM,
    dest: i32,
    object: i32,
    // cache index (20 bits) | bytecode pc (20 bits) | code id (24 bits);
    // code id 0xffffff disables inline-cache filling for this site.
    packed: u64,
) -> u32 {
    super::super::p1::helper(17);
    let vm = unsafe { &mut *vm };
    let fp = vm.fp() as *mut u8;
    let receiver = unsafe { *(fp.offset(object as isize) as *const Value) };
    let cache_index = (packed & 0xf_ffff) as usize;
    let value = if DEFAULT_READ && receiver.is_pointer() {
        let cache = vm.caches().get(cache_index);
        let result = VM::try_match_get_named_property_with_entry(cache, receiver);
        if let Some((GetNamedPropertyCacheResult::Data(value), entry)) = result {
            // Fill the JIT inline cache so generated code can serve this
            // site without a helper call. Only data properties with a
            // stable location qualify.
            let code_id = packed >> 40;
            if code_id != 0xff_ffff {
                let pc = ((packed >> 20) & 0xf_ffff) as usize;
                let filled = match entry {
                    Some(GetNamedPropertyCache::Own { shape, location, is_accessor: false }) => {
                        Some((shape.as_ptr().addr(), 0, 0, location, None))
                    }
                    Some(GetNamedPropertyCache::Proto {
                        shape,
                        guard,
                        proto,
                        location,
                        is_accessor: false,
                    }) => Some((
                        shape.as_ptr().addr(),
                        proto.as_ptr().addr(),
                        guard.inner_ptr(),
                        location,
                        // try_match just validated the guard, so
                        // the guard shape's current epoch is the
                        // valid-chain epoch.
                        guard_epoch_for_shape(vm, shape),
                    )),
                    Some(GetNamedPropertyCache::ArrayLength) => Some((
                        receiver.as_pointer().shape().as_ptr().addr(),
                        0,
                        0,
                        CachedPropertyLocation::Inline { byte_offset: 0 },
                        None,
                    )),
                    Some(GetNamedPropertyCache::StringLength) => Some((
                        receiver.as_pointer().shape().as_ptr().addr(),
                        0,
                        0,
                        CachedPropertyLocation::Inline { byte_offset: 0 },
                        None,
                    )),
                    _ => None,
                };
                if let Some((shape, proto, guard, location, guard_epoch)) = filled {
                    let location = match entry {
                        Some(GetNamedPropertyCache::ArrayLength) => (1 << 17) | (1 << 18),
                        Some(GetNamedPropertyCache::StringLength) => 1 << 17,
                        _ => match location {
                            CachedPropertyLocation::Inline { byte_offset } => {
                                u32::from(byte_offset)
                            }
                            CachedPropertyLocation::External { byte_offset } => {
                                u32::from(byte_offset) | (1 << 16)
                            }
                        },
                    };
                    fill_ic(
                        vm,
                        code_id,
                        pc,
                        8,
                        super::jit_state::IcEntry {
                            key: (code_id << 32) | pc as u64,
                            shape,
                            proto,
                            guard,
                            location,
                            _pad: 0,
                        },
                        guard_epoch,
                    );
                }
            }
            if STATS {
                if matches!(cache, Cache::Polymorphic(_)) {
                    vm.jit.backoff_stats.native_polymorphic_read_hits += 1;
                }
                match entry {
                    Some(GetNamedPropertyCache::Proto { .. }) => {
                        vm.jit.backoff_stats.native_proto_read_hits += 1;
                        if receiver.is_string() {
                            vm.jit.backoff_stats.native_string_proto_hits += 1;
                        }
                    }
                    Some(GetNamedPropertyCache::StringLength) => {
                        vm.jit.backoff_stats.native_string_length_hits += 1;
                    }
                    Some(GetNamedPropertyCache::ArrayLength) => {
                        vm.jit.backoff_stats.native_array_length_hits += 1;
                    }
                    _ => {}
                }
            }
            Some(value)
        } else if !STATS
            && let Some((GetNamedPropertyCacheResult::Accessor(getter), entry)) = result
        {
            let length = typed_array::try_length_getter(receiver, getter);
            if length.is_none() {
                record_getter(vm, packed, receiver, getter, entry);
                cache_getter(vm, packed, getter, entry);
            }
            length
        } else {
            None
        }
    } else if receiver.is_object() {
        let object = receiver.as_object();
        let shape = object.shape_ptr();
        match vm.caches().get(cache_index) {
            Cache::GetNamedProperty(GetNamedPropertyCache::Own {
                shape: cached,
                location,
                is_accessor: false,
            }) if cached.ptr_eq(&shape) && !shape.is_map_mode() => {
                Some(object.lookup_cached_location_unchecked(location))
            }
            Cache::GetNamedProperty(
                cache @ GetNamedPropertyCache::Proto { is_accessor: false, .. },
            ) if PROTO && shape.kind() == HeapItemKind::OrdinaryObject && !shape.is_map_mode() => {
                // The VM cache checks the receiver shape and live prototype validity guard;
                // its fill rejects exotic chains. Read the current slot, not a cached value.
                match cache.try_match(receiver) {
                    GetNamedPropertyCacheResult::Data(value) => Some(value),
                    _ => None,
                }
            }
            Cache::GetNamedProperty(cache @ GetNamedPropertyCache::ArrayLength)
                if ARRAY_LENGTH && shape.kind() == HeapItemKind::ArrayObject =>
            {
                if STATS {
                    vm.jit.backoff_stats.native_array_length_hits += 1;
                }
                match cache.try_match(receiver) {
                    GetNamedPropertyCacheResult::Data(value) => Some(value),
                    _ => None,
                }
            }
            _ => None,
        }
    } else {
        None
    };
    if STATS {
        if value.is_some() {
            vm.jit.backoff_stats.native_get_named_property_hits += 1;
        } else {
            vm.jit.backoff_stats.native_get_named_property_misses += 1;
        }
    }
    if let Some(value) = value {
        unsafe {
            *(fp.offset(dest as isize) as *mut Value) = value;
        }
        1
    } else {
        0
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe extern "win64" fn jit_get_index_or_string<const STATS: bool, const STRING_INDEX: bool>(
    vm: *mut VM,
    dest: i32,
    object: i32,
    key: i32,
) -> u32 {
    super::super::p1::helper(18);
    let state = unsafe { &mut *vm };
    let fp = state.fp() as *mut u8;
    let receiver = unsafe { *(fp.offset(object as isize) as *const Value) };
    let key_value = unsafe { *(fp.offset(key as isize) as *const Value) };
    if STRING_INDEX && receiver.is_string() && key_value.is_smi() {
        let string = receiver.as_string();
        let index = key_value.as_smi();
        if index >= 0 && (index as u32) < string.len() {
            // Flat and sliced strings read in O(1); concat ropes
            // miss (small ropes flatten on charCodeAt access and
            // then qualify through forwarding).
            let unit = if let Some(flat) = string.as_flat_if_available() {
                Some(flat.code_unit_at(index as u32))
            } else if string.as_sliced_opt().is_some() {
                Some(crate::runtime::string_value::string_code_unit_at(string, index as u32))
            } else {
                None
            };
            if let Some(unit) = unit {
                let value = if string.len() == 1 {
                    Some(receiver)
                } else {
                    state
                        .jit
                        .string_units
                        .get(unit as usize)
                        .and_then(|slot| *slot)
                        .map(|cached| Value::from(cached.as_string()))
                };
                if let Some(value) = value {
                    if STATS {
                        state.jit.backoff_stats.native_string_index_hits += 1;
                    }
                    unsafe { *(fp.offset(dest as isize) as *mut Value) = value };
                    return 1;
                }
                if STATS {
                    state.jit.backoff_stats.native_string_index_uncached_misses += 1;
                }
            } else if STATS {
                state.jit.backoff_stats.native_string_index_nonflat_misses += 1;
            }
        }
        if STATS {
            state.jit.backoff_stats.native_string_index_misses += 1;
        }
        return 0;
    }
    if !key_value.is_string() {
        if !STATS
            && state.jit.read_tier.is_none()
            && let Some(value) = typed_array::try_get_element(receiver, key_value)
        {
            unsafe { *(fp.offset(dest as isize) as *mut Value) = value };
            return 1;
        }
        return unsafe { jit_get_dense_index::<STATS>(vm, dest, object, key) };
    }
    // Interning inside the chain walk allocates and creates handles;
    // the returned raw value is written to the dest slot immediately.
    let epoch = current_epoch(state);
    let value = {
        let _scope = JitHelperHandleScope::new(state.cx(), std::ptr::null_mut());
        try_get_string_property_chain::<STATS>(state, receiver, key_value.as_string())
    };
    if let Some(value) = value {
        unsafe { *(fp.offset(dest as isize) as *mut Value) = value };
        jit_done_status(state, epoch)
    } else {
        if STATS {
            state.jit.backoff_stats.native_string_own_misses += 1;
        }
        0
    }
}

/// Dynamic string-key cache: the key is usually a fresh concat
/// string, so entries are keyed by (shape, content hash) and hits
/// validate the key's code units against the interned name. This
/// skips the interned-strings hash lookup and the shape property
/// scan on every access. Own data properties only; anything else
/// falls through to the chain walk / generic machinery.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn strkey_slot(shape: usize, flat: HeapPtr<crate::runtime::string_value::FlatString>) -> usize {
    let mut hash = 0xcbf2_9ce4_8422_2325u64 ^ (shape as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    for i in 0..flat.len() {
        hash ^= u64::from(flat.code_unit_at(i));
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (hash ^ (hash >> 29)) as usize & (super::jit_state::STRKEY_SLOTS - 1)
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn strkey_lookup(
    state: &VM,
    shape: usize,
    flat: HeapPtr<crate::runtime::string_value::FlatString>,
) -> Option<super::jit_state::StrKeyEntry> {
    let entry = state.jit.strkey_table[strkey_slot(shape, flat)];
    if entry.shape != shape || entry.name == 0 {
        return None;
    }
    // The name address is dereferenced only in the epoch it was
    // filled or repaired into (weak-table repair on GC).
    let name = HeapPtr::from_ptr(entry.name as *mut crate::runtime::string_value::FlatString);
    if name.len() != flat.len() {
        return None;
    }
    for i in 0..flat.len() {
        if name.code_unit_at(i) != flat.code_unit_at(i) {
            return None;
        }
    }
    Some(entry)
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn strkey_fill(
    state: &mut VM,
    shape: usize,
    name: HeapPtr<crate::runtime::string_value::FlatString>,
    location: u32,
    writable: bool,
) {
    let slot = strkey_slot(shape, name);
    state.jit.strkey_table[slot] = super::jit_state::StrKeyEntry {
        shape,
        name: name.as_ptr().addr(),
        location,
        writable,
        new_shape: 0,
        guard: 0,
        transition: false,
    };
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn strkey_location_bits(location: CachedPropertyLocation) -> u32 {
    match location {
        CachedPropertyLocation::Inline { byte_offset } => u32::from(byte_offset),
        CachedPropertyLocation::External { byte_offset } => u32::from(byte_offset) | (1 << 16),
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn strkey_cached_location(bits: u32) -> CachedPropertyLocation {
    if bits & (1 << 16) != 0 {
        CachedPropertyLocation::External { byte_offset: (bits & 0xffff) as u16 }
    } else {
        CachedPropertyLocation::Inline { byte_offset: bits as u16 }
    }
}

/// String-key store fast path, called from the DenseStore miss
/// trampoline before the generic effectful helper. Own-existing
/// cache hits store directly; transition hits install the cached
/// new shape and store at the cached location after validating the
/// prototype guard. Misses derive own location or perform the
/// transition (validating the prototype chain first) and fill.
/// Setters, non-writable proto properties, map mode, coercion and
/// anything exotic return 0 before any side effect and take the
/// generic path, which also handles strict-mode errors.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_set_element(
    vm: *mut VM,
    object: i32,
    key: i32,
    value: i32,
) -> u32 {
    super::super::p1::helper(19);
    let _scope = JitHelperHandleScope::new(unsafe { &*vm }.cx(), std::ptr::null_mut());
    let state = unsafe { &mut *vm };
    let fp = state.fp() as *mut u8;
    let receiver = unsafe { *(fp.offset(object as isize) as *const Value) };
    let key_value = unsafe { *(fp.offset(key as isize) as *const Value) };
    if !receiver.is_object() {
        return 0;
    }
    if !key_value.is_string() {
        let value = unsafe { *(fp.offset(value as isize) as *const Value) };
        return u32::from(typed_array::try_set_element(receiver, key_value, value));
    }
    let string = key_value.as_string();
    if !string.is_flat() {
        return 0;
    }
    let flat = string.as_flat();
    if flat.len() != 0 && (b'0' as u16..=b'9' as u16).contains(&flat.code_unit_at(0)) {
        return 0;
    }
    let mut receiver = receiver.as_object();
    let shape = receiver.shape_ptr();
    if shape.kind() != HeapItemKind::OrdinaryObject || shape.is_map_mode() {
        return 0;
    }
    let value_slot = value;
    let value = unsafe { *(fp.offset(value as isize) as *const Value) };
    if let Some(entry) = strkey_lookup(state, shape.as_ptr().addr(), flat) {
        if entry.transition {
            return strkey_transition_store(state, receiver, entry, value);
        }
        if !entry.writable {
            return 0;
        }
        receiver.set_cached_location_unchecked(strkey_cached_location(entry.location), value);
        return 1;
    }
    // Intern the key like the generic property-key conversion
    // does: dynamic keys (fresh concat strings) are otherwise
    // never interned and the cache could never fill. Interning
    // may allocate/GC, so re-read receiver and value from frame
    // slots afterwards (moving GC updates the slots in place).
    let epoch = current_epoch(state);
    let name = match crate::runtime::interned_strings::InternedStrings::get(state.cx(), flat) {
        Ok(name) => name,
        Err(_) => return 0,
    };
    let fp = state.fp() as *mut u8;
    let receiver_value = unsafe { *(fp.offset(object as isize) as *const Value) };
    if !receiver_value.is_object() {
        return 0;
    }
    receiver = receiver_value.as_object();
    let shape = receiver.shape_ptr();
    if shape.kind() != HeapItemKind::OrdinaryObject || shape.is_map_mode() {
        return 0;
    }
    let value = unsafe { *(fp.offset(value_slot as isize) as *const Value) };
    let key = PropertyKey::from_raw_value(name.as_string().into());
    let Some(def) = shape.lookup_own_property(key) else {
        return strkey_transition_fill(
            state, receiver, shape, name, key, object, value_slot, epoch,
        );
    };
    if def.attributes.is_accessor() || !def.attributes.is_writable() {
        return 0;
    }
    let location = ObjectValue::cached_location(def.location);
    receiver.set_cached_location_unchecked(location, value);
    strkey_fill(state, shape.as_ptr().addr(), name, strkey_location_bits(location), true);
    jit_done_status(state, epoch)
}

/// Perform a cached transition store. No allocation: the external
/// form only appends when capacity already exists, mirroring the
/// named transition store. Any doubt returns 0 before side effects.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn strkey_transition_store(
    _state: &mut VM,
    mut receiver: HeapPtr<ObjectValue>,
    entry: super::jit_state::StrKeyEntry,
    value: Value,
) -> u32 {
    if entry.guard != 0 {
        // BoxedValue validity flag at offset 8; dereferenced only
        // in the epoch it was filled or repaired into.
        let flag = unsafe { *((entry.guard + 8) as *const Value) };
        if !flag.is_true() {
            return 0;
        }
    }
    let new_shape = HeapPtr::from_ptr(entry.new_shape as *mut crate::runtime::shape::Shape);
    if entry.location & (1 << 16) != 0 {
        let index = (entry.location & 0xffff) as usize;
        if receiver.named_properties_map_opt().is_some() {
            return 0;
        }
        let mut array = receiver.named_properties_array();
        if array.is_full() || array.len() != index {
            return 0;
        }
        receiver.set_shape(new_shape);
        array.push_without_growing(value);
    } else {
        receiver.set_shape(new_shape);
        receiver.set_inline_property_unchecked((entry.location & 0xffff) as usize, value);
    }
    1
}

/// Transition fill: property absent on the receiver. Validate the
/// prototype chain (ordinary kinds only; first found property must
/// be writable data, i.e. shadow creation), obtain the prototype
/// validity guard, then define the property on the shape exactly
/// like the interpreter's array-mode set_named_property, store the
/// value, and cache the transition. All fallible/allocation steps
/// happen before the receiver is mutated; on failure return 0 and
/// the generic path re-executes the store.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn strkey_transition_fill(
    state: &mut VM,
    receiver: HeapPtr<ObjectValue>,
    shape: HeapPtr<crate::runtime::shape::Shape>,
    name: HeapPtr<crate::runtime::string_value::FlatString>,
    key: PropertyKey,
    object_slot: i32,
    value_slot: i32,
    epoch: u64,
) -> u32 {
    use crate::runtime::shape::DefinePropertyLocation;

    if shape.is_prototype_object() || !shape.is_extensible() {
        return 0;
    }
    // Prototype chain validation, mirroring ordinary_set: walk until
    // the first object holding the property; accessor or
    // non-writable data there means the generic path decides.
    let mut next = shape.prototype_ptr();
    let mut resolved = next.is_none();
    for _ in 0..16 {
        let Some(proto) = next else {
            resolved = true;
            break;
        };
        let proto_shape = proto.shape_ptr();
        if !matches!(
            proto_shape.kind(),
            HeapItemKind::OrdinaryObject | HeapItemKind::ObjectPrototypeObject
        ) {
            return 0;
        }
        let found = if proto_shape.is_map_mode() {
            match proto.map_mode_cached_location(key) {
                MapModeCachedLocation::Found(_, flags) => Some(flags),
                MapModeCachedLocation::NotFound => None,
                MapModeCachedLocation::Uncacheable => return 0,
            }
        } else {
            proto_shape
                .lookup_own_property(key)
                .map(|def| def.attributes)
        };
        if let Some(flags) = found {
            if flags.is_accessor() || !flags.is_writable() {
                return 0;
            }
            resolved = true;
            break;
        }
        next = proto_shape.prototype_ptr();
        if next.is_none() {
            resolved = true;
            break;
        }
    }
    if !resolved {
        // Chain longer than the walk bound without finding the
        // property: an exotic or accessor link could hide below.
        return 0;
    }
    // External storage must already have capacity: growing is left
    // to the generic path so no allocation happens after the shape
    // transition is installed on the receiver.
    let num_properties = usize::from(shape.num_properties());
    let inline_capacity = usize::from(shape.inline_properties_capacity());
    if num_properties >= inline_capacity {
        if receiver.named_properties_map_opt().is_some() {
            return 0;
        }
        let array = receiver.named_properties_array();
        if array.is_full() || array.len() != num_properties - inline_capacity {
            return 0;
        }
    }
    let cx = state.cx();
    // Root shape/name/key before guard/define allocations.
    let shape_handle = shape.to_handle();
    let name_handle = name.to_handle();
    let key_handle = key.to_handle(cx);
    let mut receiver_handle = receiver.to_handle();
    let guard = match receiver_handle.request_prototype_validity_guard(cx) {
        Ok(guard) => guard.map_or(0, |guard| guard.inner_ptr()),
        Err(_) => return 0,
    };
    // Allocation above may have run GC (clearing this cache and the
    // code cache); frame slots remain the source of truth.
    let fp = state.fp() as *mut u8;
    let receiver_value = unsafe { *(fp.offset(object_slot as isize) as *const Value) };
    if !receiver_value.is_object() {
        return 0;
    }
    let mut receiver = receiver_value.as_object();
    if !receiver.shape_ptr().ptr_eq(&*shape_handle) {
        return 0;
    }
    let mut shape_handle = shape_handle;
    let (new_shape, location) = match shape_handle.define_own_property(
        cx,
        key_handle,
        crate::runtime::property::DEFAULT_DATA_PROPERTY_FLAGS,
    ) {
        Ok(result) => result,
        Err(_) => return 0,
    };
    let (location_bits, external_index) = match location {
        DefinePropertyLocation::EnterMapMode => return 0,
        DefinePropertyLocation::Location(PropertyLocation::Inline { byte_offset }) => {
            (u32::from(byte_offset), None)
        }
        DefinePropertyLocation::Location(PropertyLocation::ExternalArray { index }) => {
            (u32::from(index) | (1 << 16), Some(usize::from(index)))
        }
        DefinePropertyLocation::NewArrayProperty => {
            let index = num_properties - inline_capacity;
            ((index as u32) | (1 << 16), Some(index))
        }
    };
    // Re-read receiver/value after possible allocation in define.
    let fp = state.fp() as *mut u8;
    let receiver_value = unsafe { *(fp.offset(object_slot as isize) as *const Value) };
    if !receiver_value.is_object() {
        return 0;
    }
    receiver = receiver_value.as_object();
    if !receiver.shape_ptr().ptr_eq(&*shape_handle) {
        return 0;
    }
    let value = unsafe { *(fp.offset(value_slot as isize) as *const Value) };
    if let Some(index) = external_index {
        if receiver.named_properties_map_opt().is_some() {
            return 0;
        }
        let mut array = receiver.named_properties_array();
        if array.is_full() || array.len() != index {
            return 0;
        }
        receiver.set_shape(new_shape);
        array.push_without_growing(value);
    } else {
        receiver.set_shape(new_shape);
        receiver.set_inline_property_unchecked((location_bits & 0xffff) as usize, value);
    }
    let slot = strkey_slot(shape_handle.as_ptr().addr(), *name_handle);
    state.jit.strkey_table[slot] = super::jit_state::StrKeyEntry {
        shape: shape_handle.as_ptr().addr(),
        name: name_handle.as_ptr().addr(),
        location: location_bits,
        writable: true,
        new_shape: new_shape.as_ptr().addr(),
        guard,
        transition: true,
    };
    jit_done_status(state, epoch)
}

// Walk only ordinary objects, without calling JS (key interning may allocate). Digit-leading
// strings fall back because canonical array indices use separate storage.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn try_get_string_property_chain<const STATS: bool>(
    state: &mut VM,
    receiver: Value,
    string: HeapPtr<crate::runtime::string_value::StringValue>,
) -> Option<Value> {
    if !string.is_flat() {
        if STATS {
            state.jit.backoff_stats.native_string_key_nonflat_misses += 1;
        }
        return None;
    }
    if !receiver.is_object() {
        if STATS {
            state.jit.backoff_stats.native_string_key_nonobject_misses += 1;
        }
        return None;
    }
    let first_shape = receiver.as_object().shape_ptr();
    if first_shape.kind() != HeapItemKind::OrdinaryObject {
        if STATS {
            state.jit.backoff_stats.native_string_key_nonordinary_misses += 1;
        }
        return None;
    }
    if STATS && first_shape.is_map_mode() {
        state.jit.backoff_stats.native_string_key_map_misses += 1;
    }
    let flat = string.as_flat();
    if flat.len() != 0 && (b'0' as u16..=b'9' as u16).contains(&flat.code_unit_at(0)) {
        return None;
    }
    if !first_shape.is_map_mode()
        && let Some(entry) = strkey_lookup(state, first_shape.as_ptr().addr(), flat)
        && !entry.transition
    {
        return Some(
            receiver
                .as_object()
                .lookup_cached_location_unchecked(strkey_cached_location(entry.location)),
        );
    }
    // Intern like the generic property-key conversion (dynamic
    // concat keys are otherwise never interned and the cache
    // could never fill). May allocate/GC: hold the receiver
    // behind a handle across it.
    let receiver_handle = receiver.as_object().to_handle();
    let name = match crate::runtime::interned_strings::InternedStrings::get(state.cx(), flat) {
        Ok(name) => name,
        Err(_) => return None,
    };
    let receiver = Value::from(*receiver_handle);
    let key = PropertyKey::from_raw_value(name.as_string().into());
    let mut next = Some(receiver.as_object());
    for depth in 0..8 {
        let Some(object) = next else {
            if STATS {
                state.jit.backoff_stats.native_string_lookup_absent_hits += 1;
            }
            return Some(Value::undefined());
        };
        let shape = object.shape_ptr();
        // Object.prototype has an immutable prototype, but ordinary named
        // reads. Its properties can change, so inspect its live slots too.
        if !matches!(
            shape.kind(),
            HeapItemKind::OrdinaryObject | HeapItemKind::ObjectPrototypeObject
        ) {
            return None;
        }
        let value = if shape.is_map_mode() {
            match object.map_mode_cached_location(key) {
                MapModeCachedLocation::Found(location, flags) if !flags.is_accessor() => {
                    Some(object.lookup_cached_location_unchecked(location))
                }
                MapModeCachedLocation::NotFound => None,
                _ => return None,
            }
        } else if let Some(def) = shape.lookup_own_property(key) {
            if def.attributes.is_accessor() {
                if STATS && depth == 0 {
                    state.jit.backoff_stats.native_string_key_accessor_misses += 1;
                }
                return None;
            }
            if depth == 0 {
                let location = ObjectValue::cached_location(def.location);
                strkey_fill(
                    state,
                    shape.as_ptr().addr(),
                    name,
                    strkey_location_bits(location),
                    def.attributes.is_writable(),
                );
            }
            Some(object.lookup_location_unchecked(def.location))
        } else {
            if STATS && depth == 0 {
                state.jit.backoff_stats.native_string_key_absent_own_misses += 1;
            }
            None
        };
        if let Some(value) = value {
            if STATS {
                if depth == 0 {
                    state.jit.backoff_stats.native_string_own_hits += 1;
                    if shape.is_map_mode() {
                        state.jit.backoff_stats.native_string_lookup_map_own_hits += 1;
                    }
                } else {
                    state.jit.backoff_stats.native_string_lookup_proto_hits += 1;
                }
            }
            return Some(value);
        }
        next = shape.prototype_ptr();
    }
    if next.is_none() {
        if STATS {
            state.jit.backoff_stats.native_string_lookup_absent_hits += 1;
        }
        Some(Value::undefined())
    } else {
        None
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe extern "win64" fn jit_get_dense_index<const STATS: bool>(
    vm: *mut VM,
    dest: i32,
    object: i32,
    key: i32,
) -> u32 {
    super::super::p1::helper(20);
    let vm = unsafe { &mut *vm };
    let fp = vm.fp() as *mut u8;
    let object = unsafe { *(fp.offset(object as isize) as *const Value) };
    let key = unsafe { *(fp.offset(key as isize) as *const Value) };
    let value = if object.is_pointer()
        && key.is_smi()
        && object.as_pointer().shape().kind() == HeapItemKind::ArrayObject
    {
        object
            .as_object()
            .array_properties()
            .as_dense_opt()
            .and_then(|properties| {
                let index = key.as_smi();
                if index >= 0 && (index as u32) < properties.len() {
                    let value = properties.get_unchecked(index as u32);
                    (!value.is_empty()).then_some(value)
                } else {
                    None
                }
            })
    } else {
        None
    };
    if STATS {
        if value.is_some() {
            vm.jit.backoff_stats.native_dense_index_hits += 1;
        } else {
            vm.jit.backoff_stats.native_dense_index_misses += 1;
        }
    }
    if let Some(value) = value {
        unsafe {
            *(fp.offset(dest as isize) as *mut Value) = value;
        }
        1
    } else {
        0
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_strict_compare(
    vm: *mut VM,
    dest: i32,
    operands: u64,
    negate: u32,
) -> u32 {
    super::super::p1::helper(21);
    let vm = unsafe { &mut *vm };
    let fp = vm.fp() as *mut u8;
    let left = unsafe { *(fp.offset(operands as u32 as i32 as isize) as *const Value) };
    let right = unsafe { *(fp.offset((operands >> 32) as u32 as i32 as isize) as *const Value) };
    let equal = if left.is_number() {
        right.is_number() && left.as_number() == right.as_number()
    } else if right.is_number() {
        false
    } else {
        if left.as_raw_bits() != right.as_raw_bits() {
            // Comparing distinct BigInts through the shared routine
            // copies their digits. Strings compare through the
            // concat/sliced accessor without flattening.
            if left.is_bigint() && right.is_bigint() {
                return 0;
            }
        }
        crate::runtime::type_utilities::same_value_non_numeric_non_allocating(left, right)
    };
    unsafe { *(fp.offset(dest as isize) as *mut Value) = Value::bool(equal ^ (negate != 0)) };
    1
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_loose_compare<const STATS: bool>(
    vm: *mut VM,
    dest: i32,
    operands: u64,
    negate: u32,
) -> u32 {
    super::super::p1::helper(22);
    let vm = unsafe { &mut *vm };
    let fp = vm.fp() as *mut u8;
    let left = unsafe { *(fp.offset(operands as u32 as i32 as isize) as *const Value) };
    let right = unsafe { *(fp.offset((operands >> 32) as u32 as i32 as isize) as *const Value) };
    // The cases of IsLooselyEqual that neither convert nor allocate. The read tiers
    // are measured with statistics, and only expect comparisons with null here.
    let nullish = left.is_nullish() || right.is_nullish();
    let equal = if STATS && !left.is_null() && !right.is_null() {
        None
    } else if nullish {
        Some(left.is_nullish() && right.is_nullish())
    } else if left.is_number() && right.is_number() {
        Some(left.as_number() == right.as_number())
    } else if (left.is_object() && right.is_object()) || (left.is_string() && right.is_string()) {
        Some(crate::runtime::type_utilities::same_value_non_numeric_non_allocating(
            left, right,
        ))
    } else {
        None
    };
    if STATS {
        if equal.is_some() {
            vm.jit.backoff_stats.native_null_compare_hits += 1;
        } else {
            vm.jit.backoff_stats.native_null_compare_misses += 1;
        }
    }
    let Some(equal) = equal else { return 0 };
    unsafe {
        *(fp.offset(dest as isize) as *mut Value) = Value::bool(equal ^ (negate != 0));
    }
    1
}

/// One generated call for either an own-cache hit or the existing effectful path.
/// Packed fields are immutable integers, never managed pointers. A hit returns zero;
/// all other statuses are the existing effectful-helper statuses.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe extern "win64" fn jit_set_named_property_combined(
    vm: *mut VM,
    offsets: u64,
    site: u64,
    result: *mut JitHelperResult,
) -> u32 {
    super::super::p1::helper(23);
    use super::super::jit::{
        JitNamedStoreResume, NAMED_STORE_PC_BITS, NAMED_STORE_PC_SHIFT, NAMED_STORE_RESUME_SHIFT,
    };
    let object = offsets as u32 as i32;
    let value = (offsets >> 32) as u32 as i32;
    let cache = site as u32;
    if unsafe {
        jit_set_named_property::<false>(vm, object, value, u64::from(cache) | (0xff_ffff << 40))
    } != 0
    {
        return 0;
    }
    let offset = ((site >> NAMED_STORE_PC_SHIFT) & ((1 << NAMED_STORE_PC_BITS) - 1)) as u32;
    let resume = match (site >> NAMED_STORE_RESUME_SHIFT) as u32 {
        x if x == JitNamedStoreResume::Ineligible as u32 => JitNamedStoreResume::Ineligible,
        x if x == JitNamedStoreResume::Eligible as u32 => JitNamedStoreResume::Eligible,
        x if x == JitNamedStoreResume::BudgetExhausted as u32 => {
            JitNamedStoreResume::BudgetExhausted
        }
        _ => unreachable!(),
    };
    unsafe { jit_set_named_property_miss(vm, offset, result, resume) }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum JitEntryOrigin {
    Osr,
    Function,
    VmReturn,
    JitReturn,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) enum JitDispatchOutcome {
    Continue {
        pc: *const u8,
        reason: u32,
        normal_return: bool,
        normal_call: bool,
        hot_link: bool,
    },
    Return,
}

/// Error storage for one activation. Thrown values escape to the dispatch scope.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[repr(C)]
pub(in crate::runtime::bytecode) struct JitHelperResult {
    pub(in crate::runtime::bytecode) resume_target: *const u8,
    pub(in crate::runtime::bytecode) entry_pc: usize,
    pub(in crate::runtime::bytecode) native_backedges: u64,
    pub(in crate::runtime::bytecode) native_backedges_to_entry: u64,
    code_epoch: u64,
    pub(in crate::runtime::bytecode) code_id: u64,
    hot_link: bool,
    instruction_offset: Option<u32>,
    instruction_opcode: Option<OpCode>,
    origin: JitEffectOrigin,
    error: Option<EvalError>,
    pub(in crate::runtime::bytecode) helper_remaining: u32,
    accounted: u32,
    /// Chain-call nesting inside this segment: generated code
    /// increments on a chain call, decrements on the chained
    /// return, and the exit stub abandons `chain_depth * 16`
    /// native stack bytes when a chained callee exits the segment.
    /// `chain_last_slot` is the call-table slot that entered the
    /// innermost chained callee, for guard-exit clearing.
    pub(in crate::runtime::bytecode) chain_depth: u32,
    pub(in crate::runtime::bytecode) chain_last_slot: u32,
    chain_limit: u32,
    /// The limit unless a collection lowered it.
    chain_room: u32,
    /// Operands of the call that generated code is about to make.
    chain_argc: u32,
    chain_dest: i32,
    chain_return_pc: u32,
    /// The segment that this one runs inside, or null.
    outer: *mut JitHelperResult,
    segment: NativeSegment,
    /// Profitability-trial segment timing in TSC ticks; zero
    /// when this segment was not sampled.
    trial_ticks: u64,
}

/// One logical entry. Its owner pins both code and unwind metadata even when
/// reentrant VM execution empties the cache. No managed pointers are stored.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
struct NativeSegment {
    code: std::rc::Rc<super::super::jit::Code>,
    base: usize,
    origin: JitEntryOrigin,
    retry: bool,
    generation: u64,
    budget: u32,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
impl NativeSegment {
    fn start(self, entry_pc: usize, resume_target: *const u8, code_epoch: u64) -> JitHelperResult {
        JitHelperResult {
            resume_target,
            entry_pc,
            native_backedges: 0,
            native_backedges_to_entry: 0,
            code_epoch,
            code_id: self.code.id,
            hot_link: false,
            instruction_offset: None,
            instruction_opcode: None,
            origin: JitEffectOrigin::NamedStore,
            error: None,
            helper_remaining: 0,
            accounted: 0,
            chain_depth: 0,
            chain_last_slot: 0,
            chain_limit: 0,
            chain_room: 0,
            chain_argc: 0,
            chain_dest: 0,
            chain_return_pc: 0,
            outer: std::ptr::null_mut(),
            segment: self,
            trial_ticks: 0,
        }
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
impl JitHelperResult {
    fn account(&mut self, vm: &mut VM, completed: u32) {
        vm.instructions_since_safepoint += u64::from(completed - self.accounted);
        // Only an unarmed, unshared control permits crossing the interval,
        // possibly several times within one large budget slice. Keep the
        // same phase for a control installed by a subsequent helper.
        if vm.instructions_since_safepoint >= DEFAULT_SAFEPOINT_INTERVAL {
            debug_assert!(!vm.control.requires_poll());
            vm.instructions_since_safepoint %= DEFAULT_SAFEPOINT_INTERVAL;
        }
        self.accounted = completed;
    }

    // A helper can enter the interpreter and reach a safepoint. Publish the
    // native work that precedes that dispatch, including the committed opcode.
    fn account_helper(&mut self, vm: &mut VM) {
        self.account(vm, self.segment.budget - self.helper_remaining);
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum JitEffectOrigin {
    NamedStore,
    MethodCall,
    Bytecode,
}

/// Integer identities only: a nested dispatch can move managed objects and invalidate code.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy)]
struct JitEffectActivation {
    fp: usize,
    sp: usize,
    bytecode: usize,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
impl JitEffectActivation {
    fn capture(vm: &VM, bytecode: *const u8) -> Self {
        Self {
            fp: vm.fp().addr(),
            sp: vm.sp().addr(),
            bytecode: bytecode.addr(),
        }
    }

    fn can_resume(self, vm: &VM, epoch: u64, code_id: u64, after_pc: usize) -> bool {
        current_epoch(vm) == epoch
            && !vm.jit.plan_invalidated.contains(&code_id)
            && vm.fp().addr() == self.fp
            && vm.sp().addr() == self.sp
            && vm.published_pc().addr() == after_pc
            && vm
                .stack_frame()
                .closure()
                .function_ptr()
                .bytecode()
                .as_ptr()
                .addr()
                == self.bytecode
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum JitEffectOutcome {
    Retry,
    Resume,
    Completed,
    Invalidated,
    BudgetExhausted,
    Throw,
    Terminated,
    #[cfg(feature = "alloc_error")]
    Alloc,
}

/// The only retry is before an effect. Once committed, every exit records the
/// original site and carries any error out through the activation's rooted result.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_finish_effect(
    vm: &VM,
    result: &mut JitHelperResult,
    offset: u32,
    origin: JitEffectOrigin,
    resume: super::super::jit::JitNamedStoreResume,
    activation: JitEffectActivation,
    completion: Option<EvalResult<usize>>,
) -> JitEffectOutcome {
    use super::super::jit::JitNamedStoreResume;
    debug_assert!(result.instruction_offset.is_none() && result.error.is_none());
    let outcome = match completion {
        None => return JitEffectOutcome::Retry,
        Some(Ok(after_pc)) => match resume {
            JitNamedStoreResume::Eligible
                if (vm.instructions_since_safepoint + u64::from(result.helper_remaining)
                    < DEFAULT_SAFEPOINT_INTERVAL
                    || !vm.control.requires_poll())
                    && activation.can_resume(vm, result.code_epoch, result.code_id, after_pc) =>
            {
                return JitEffectOutcome::Resume;
            }
            JitNamedStoreResume::Eligible => JitEffectOutcome::Invalidated,
            JitNamedStoreResume::BudgetExhausted => JitEffectOutcome::BudgetExhausted,
            JitNamedStoreResume::Ineligible => JitEffectOutcome::Completed,
        },
        Some(Err(error)) => {
            let outcome = match &error {
                EvalError::Value(_) => JitEffectOutcome::Throw,
                EvalError::Terminated => JitEffectOutcome::Terminated,
                #[cfg(feature = "alloc_error")]
                EvalError::Alloc(_) => JitEffectOutcome::Alloc,
            };
            result.error = Some(error);
            outcome
        }
    };
    result.origin = origin;
    result.instruction_offset = Some(offset);
    outcome
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
impl JitEffectOutcome {
    fn status(self) -> u32 {
        use super::super::jit::{JIT_RESUME_NATIVE, JitExitKind};
        match self {
            Self::Retry => JitExitKind::PreflightMiss as u32,
            Self::Resume => JIT_RESUME_NATIVE,
            Self::Completed | Self::Invalidated | Self::BudgetExhausted => {
                JitExitKind::Completed as u32
            }
            Self::Throw => JitExitKind::Throw as u32,
            Self::Terminated => JitExitKind::Terminated as u32,
            #[cfg(feature = "alloc_error")]
            Self::Alloc => JitExitKind::Alloc as u32,
        }
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe extern "win64" fn jit_set_named_property_miss(
    vm: *mut VM,
    offset: u32,
    result: *mut JitHelperResult,
    resume: super::super::jit::JitNamedStoreResume,
) -> u32 {
    super::super::p1::helper(24);
    use super::super::{instruction::decode_width_and_opcode_at_index, width::WidthEnum};
    let _scope = JitHelperHandleScope::new(unsafe { &*vm }.cx(), result);

    let (width, operands, activation) = {
        let vm = unsafe { &mut *vm };
        let function = vm.stack_frame().closure().function_ptr();
        let bytes = function.bytecode();
        let decoded = decode_width_and_opcode_at_index(bytes, offset as usize);
        assert_eq!(decoded.opcode, OpCode::SetNamedProperty);
        // The generated caller supplies a trusted, bytecode-relative instruction boundary.
        let operands = unsafe { bytes.as_ptr().add(decoded.opcode_index + 1) };
        // Keep the frame identity and function address as integers across the
        // call. The epoch check precedes any post-call bytecode access.
        let activation = JitEffectActivation::capture(vm, bytes.as_ptr());
        vm.jit.backoff_stats.property_cache_misses += 1;
        if vm.jit.named_store_helper_depth > 0 {
            vm.jit.backoff_stats.set_named_property_reentrant_calls += 1;
        }
        unsafe { &mut *result }.account_helper(vm);
        vm.jit.named_store_helper_depth += 1;
        (decoded.width, operands, activation)
    };
    let completion = unsafe {
        match width {
            WidthEnum::Narrow => VM::jit_execute_set_named_property::<Narrow>(vm, operands),
            WidthEnum::Wide => VM::jit_execute_set_named_property::<Wide>(vm, operands),
            WidthEnum::ExtraWide => VM::jit_execute_set_named_property::<ExtraWide>(vm, operands),
        }
    };
    let vm = unsafe { &mut *vm };
    vm.jit.named_store_helper_depth -= 1;
    let result = unsafe { &mut *result };
    debug_assert!(result.instruction_offset.is_none() && result.error.is_none());
    let outcome = jit_finish_effect(
        vm,
        result,
        offset,
        JitEffectOrigin::NamedStore,
        resume,
        activation,
        Some(completion),
    );
    match outcome {
        JitEffectOutcome::Resume => vm.jit.backoff_stats.set_named_property_resumes += 1,
        JitEffectOutcome::Invalidated => {
            vm.jit.backoff_stats.set_named_property_resume_invalidations += 1
        }
        JitEffectOutcome::BudgetExhausted => {
            vm.jit.backoff_stats.set_named_property_resume_budget_exits += 1
        }
        JitEffectOutcome::Throw => vm.jit.backoff_stats.set_named_property_throws += 1,
        _ => {}
    }
    outcome.status()
}

/// Execute one supported effectful instruction with its operands copied out of
/// movable bytecode before publishing the continuation and entering the VM.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_effectful_bytecode(
    vm: *mut VM,
    offset: u32,
    result: *mut JitHelperResult,
    resume: super::super::jit::JitNamedStoreResume,
) -> u32 {
    super::super::p1::helper(25);
    use super::super::{
        instruction::decode_width_and_opcode_at_index, jit::JitExitKind, width::WidthEnum,
    };
    let vm_ref = unsafe { &mut *vm };
    let _scope = JitHelperHandleScope::new(vm_ref.cx(), result);
    if (vm_ref.jit.effectful_depth != 0 && !super::super::jit::chain_enabled())
        || vm_ref.nested_dispatch_depth + 1 >= vm_ref.cx().options.stack.max_dispatch_depth as usize
    {
        return JitExitKind::PreflightMiss as u32;
    }
    let (decoded, operands, activation) = {
        let function = vm_ref.stack_frame().closure().function_ptr();
        let bytes = function.bytecode();
        let decoded = decode_width_and_opcode_at_index(bytes, offset as usize);
        let operands = unsafe { bytes.as_ptr().add(decoded.opcode_index + 1) };
        (decoded, operands, JitEffectActivation::capture(vm_ref, bytes.as_ptr()))
    };
    unsafe { &mut *result }.account_helper(vm_ref);
    vm_ref.jit.effectful_depth += 1;
    let completion = unsafe {
        match decoded.width {
            WidthEnum::Narrow => jit_execute_effectful::<Narrow>(vm, decoded.opcode, operands),
            WidthEnum::Wide => jit_execute_effectful::<Wide>(vm, decoded.opcode, operands),
            WidthEnum::ExtraWide => {
                jit_execute_effectful::<ExtraWide>(vm, decoded.opcode, operands)
            }
        }
    };
    let vm = unsafe { &mut *vm };
    vm.jit.effectful_depth -= 1;
    let result = unsafe { &mut *result };
    let outcome = jit_finish_effect(
        vm,
        result,
        offset,
        JitEffectOrigin::Bytecode,
        resume,
        activation,
        Some(completion),
    );
    vm.record_jit_effect_completion(decoded.opcode, outcome);
    outcome.status()
}

/// Allocation region size carved for generated-code bump allocation.
/// Large enough that reserve slow paths are rare in allocation loops
/// (64KiB holds ~1300 small objects), small enough that a stranded
/// tail is negligible against a multi-megabyte semispace.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn alloc_region_size() -> usize {
    use std::sync::OnceLock;
    static SIZE: OnceLock<usize> = OnceLock::new();
    *SIZE.get_or_init(|| {
        std::env::var("BRIMSTONE_JIT_ALLOC_REGION_KB")
            .ok()
            .and_then(|value| value.parse::<usize>().ok())
            .map(|kb| kb.saturating_mul(1024))
            .unwrap_or(64 * 1024)
    })
}

/// (Re)carve the VM's inline allocation region from the heap and
/// refresh the cached header defaults. The previous region's unused
/// tail is released first when it is still the heap's topmost
/// allocation and no collection has invalidated it.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_reserve_alloc_region(vm: &mut VM) {
    let mut cx = vm.cx();
    if vm.alloc_epoch == cx.gc_epoch && !vm.alloc_limit.is_null() {
        cx.heap
            .release_alloc_region(vm.alloc_current, vm.alloc_limit);
    }
    vm.alloc_current = std::ptr::null_mut();
    vm.alloc_limit = std::ptr::null_mut();
    vm.alloc_epoch = u64::MAX;
    if let Some((start, limit)) = cx.heap.reserve_alloc_region(alloc_region_size()) {
        vm.alloc_current = start;
        vm.alloc_limit = limit;
        vm.alloc_epoch = cx.gc_epoch;
        vm.alloc_default_named = cx.default_named_properties_array.as_ptr().addr();
        vm.alloc_default_array = cx.default_array_properties.as_ptr().addr();
        vm.alloc_string_shape = cx
            .shapes
            .get(crate::runtime::HeapItemKind::StringValue)
            .as_ptr()
            .addr();
        vm.jit.stats.alloc_region_reserves += 1;
    }
}

/// Reserve the allocation region when it is stale (a collection ran
/// since it was carved) or has less than `needed` bytes left. Called on segment entry and
/// from the string-concat helper, whose inline fast path has no
/// alloc-cache slow helper of its own to refill the region.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_maybe_reserve_alloc_region(vm: &mut VM, needed: usize) {
    let stale = vm.alloc_epoch != vm.cx().gc_epoch;
    let nearly_full = (vm.alloc_limit as usize) - (vm.alloc_current as usize) < needed;
    if stale || nearly_full {
        jit_reserve_alloc_region(vm);
    }
}

/// Fill the alloc cache entry for one allocation site from the object
/// the interpreter just created for it, validating that the shape is
/// exactly the layout generated code will reproduce inline. No allocation happens here, so the
/// raw pointers read from the frame stay valid. Returns the size of the allocation.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_fill_alloc_entry<W: Width>(
    vm: &mut VM,
    code_id: u64,
    pc: usize,
    opcode: OpCode,
    operands: *const u8,
) -> Option<usize> {
    use super::jit_state::{
        ALLOC_KIND_ARRAY, ALLOC_KIND_CLOSURE, ALLOC_KIND_DUP_SCOPE, ALLOC_KIND_OBJECT,
        ALLOC_KIND_SCOPE, AllocEntry, alloc_slot,
    };
    let guard = vm.stack_frame().closure().function_ptr().as_ptr().addr();
    let entry = match opcode {
        OpCode::NewObject => {
            let instr = unsafe { operands.cast::<NewObjectInstruction<W>>().read_unaligned() };
            let num_properties = instr.num_properties().value().to_usize();
            let value = vm.read_register(instr.dest());
            if !value.is_object() {
                return None;
            }
            let shape = value.as_object().shape_ptr();
            // Generated code writes the common header plus
            // `num_properties` undefined inline slots at the shape's
            // inline offset; only fill when that is the whole object.
            if shape.kind() != HeapItemKind::OrdinaryObject
                || shape.is_map_mode()
                || shape.inline_properties_capacity() as usize != num_properties
                || shape.object_byte_size()
                    != shape.inline_properties_offset() as usize + num_properties * 8
            {
                return None;
            }
            AllocEntry {
                key: (code_id << 32) | pc as u64,
                shape: shape.as_ptr().addr(),
                guard,
                extra: 0,
                meta: ALLOC_KIND_OBJECT | ((shape.object_byte_size() as u32) << 8),
                _pad: 0,
            }
        }
        OpCode::NewClosure
        | OpCode::NewAsyncClosure
        | OpCode::NewGenerator
        | OpCode::NewAsyncGenerator => {
            // All four share the lazy-closure layout: common header,
            // function, scope; length/name/prototype materialize on
            // first access. Extra carries the function constant.
            let instr = unsafe { operands.cast::<NewClosureInstruction<W>>().read_unaligned() };
            let value = vm.read_register(instr.dest());
            if !value.is_object() {
                return None;
            }
            let closure = value.as_object().cast::<ClosureObject>();
            let shape = closure.shape_ptr();
            let size = crate::runtime::bytecode::function::CLOSURE_SCOPE_OFFSET + 8;
            if shape.kind() != HeapItemKind::ClosureObject
                || shape.is_map_mode()
                || shape.inline_properties_capacity() != 0
                || shape.object_byte_size() != size
            {
                return None;
            }
            let mut function = closure.function_ptr();
            if !function.is_generated() {
                function.set_is_stub_in_code();
            }
            AllocEntry {
                key: (code_id << 32) | pc as u64,
                shape: shape.as_ptr().addr(),
                guard,
                extra: closure.function_ptr().as_ptr().addr(),
                meta: ALLOC_KIND_CLOSURE | ((size as u32) << 8),
                _pad: 0,
            }
        }
        OpCode::NewArray => {
            // Dense array literal: array object plus its dense
            // properties block, bumped contiguously. Extra carries
            // the dense properties shape (zero for capacity 0, where
            // the shared default array properties are used).
            let instr = unsafe { operands.cast::<NewArrayInstruction<W>>().read_unaligned() };
            let capacity = instr.capacity().value().to_usize();
            let value = vm.read_register(instr.dest());
            if !value.is_object() {
                return None;
            }
            let object = value.as_object();
            let shape = object.shape_ptr();
            let object_size = crate::runtime::array_object::ARRAY_OBJECT_SIZE;
            if shape.kind() != HeapItemKind::ArrayObject
                || shape.is_map_mode()
                || shape.inline_properties_capacity() != 0
                || shape.object_byte_size() != object_size
                || object.array_properties_length() != 0
            {
                return None;
            }
            let (extra, size) = if capacity == 0 {
                (0, object_size)
            } else {
                let dense = object.array_properties().as_dense_opt()?;
                if dense.len() != 0
                    || crate::runtime::gc::HeapItem::byte_size(dense)
                        != crate::runtime::array_properties::DENSE_ARRAY_HEADER_SIZE + capacity * 8
                {
                    return None;
                }
                (
                    dense.shape_ptr().as_ptr().addr(),
                    object_size
                        + crate::runtime::array_properties::DENSE_ARRAY_HEADER_SIZE
                        + capacity * 8,
                )
            };
            // Larger ones would leave too much of each region unused.
            if size > alloc_region_size() / 8 {
                return None;
            }
            AllocEntry {
                key: (code_id << 32) | pc as u64,
                shape: shape.as_ptr().addr(),
                guard,
                extra,
                meta: ALLOC_KIND_ARRAY | ((size as u32) << 8),
                _pad: 0,
            }
        }
        OpCode::PushLexicalScope | OpCode::PushFunctionScope | OpCode::DupScope => {
            // The new scope is the frame's current scope after
            // execution. Extra carries the scope-names constant for
            // pushes; dup-scope copies the current scope wholesale
            // and needs no extra. Meta packs size and slot count so
            // generated dup-scope can validate the source scope.
            let scope = vm.scope();
            let expected_kind = match opcode {
                OpCode::PushLexicalScope => Some(crate::runtime::scope::ScopeKind::Lexical),
                OpCode::PushFunctionScope => Some(crate::runtime::scope::ScopeKind::Function),
                _ => None,
            };
            if expected_kind.is_some_and(|kind| scope.kind() != kind) || scope.num_slots() > 255 {
                return None;
            }
            let size = crate::runtime::scope::Scope::calculate_size_in_bytes(scope.num_slots());
            if size != crate::runtime::scope::SCOPE_SLOTS_DATA_OFFSET + scope.num_slots() * 8
                || size > 0xffff
            {
                return None;
            }
            AllocEntry {
                key: (code_id << 32) | pc as u64,
                shape: scope.shape_ptr().as_ptr().addr(),
                guard,
                extra: if expected_kind.is_some() {
                    scope.scope_names_ptr().as_ptr().addr()
                } else {
                    0
                },
                meta: if expected_kind.is_some() {
                    ALLOC_KIND_SCOPE
                } else {
                    ALLOC_KIND_DUP_SCOPE
                } | ((size as u32) << 8)
                    | ((scope.num_slots() as u32) << 24),
                _pad: 0,
            }
        }
        _ => return None,
    };
    // Scopes have their number of slots in the high byte.
    let size = match entry.meta as u8 as u32 {
        ALLOC_KIND_SCOPE | ALLOC_KIND_DUP_SCOPE => (entry.meta >> 8) & 0xffff,
        _ => entry.meta >> 8,
    } as usize;
    vm.jit.alloc_table[alloc_slot(code_id, pc)] = entry;
    vm.jit.stats.alloc_slow_fills += 1;
    Some(size)
}

/// Slow path for generated-code inline bump allocation: execute the
/// allocation bytecode exactly like `jit_effectful_bytecode`, then
/// fill the site's alloc cache entry and (re)carve the allocation
/// region so subsequent executions take the generated fast path.
/// `packed` is the site key: code id in the high half, pc in the low.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_alloc_bytecode(
    vm: *mut VM,
    packed: u64,
    result: *mut JitHelperResult,
    resume: super::super::jit::JitNamedStoreResume,
) -> u32 {
    super::super::p1::helper(26);
    use super::super::{
        instruction::decode_width_and_opcode_at_index, jit::JitExitKind, width::WidthEnum,
    };
    let offset = packed as u32;
    let code_id = packed >> 32;
    let vm_ref = unsafe { &mut *vm };
    let _scope = JitHelperHandleScope::new(vm_ref.cx(), result);
    if (vm_ref.jit.effectful_depth != 0 && !super::super::jit::chain_enabled())
        || vm_ref.nested_dispatch_depth + 1 >= vm_ref.cx().options.stack.max_dispatch_depth as usize
    {
        return JitExitKind::PreflightMiss as u32;
    }
    let (decoded, operands, activation) = {
        let function = vm_ref.stack_frame().closure().function_ptr();
        let bytes = function.bytecode();
        let decoded = decode_width_and_opcode_at_index(bytes, offset as usize);
        let operands = unsafe { bytes.as_ptr().add(decoded.opcode_index + 1) };
        (decoded, operands, JitEffectActivation::capture(vm_ref, bytes.as_ptr()))
    };
    unsafe { &mut *result }.account_helper(vm_ref);
    vm_ref.jit.effectful_depth += 1;
    let completion = unsafe {
        match decoded.width {
            WidthEnum::Narrow => jit_execute_effectful::<Narrow>(vm, decoded.opcode, operands),
            WidthEnum::Wide => jit_execute_effectful::<Wide>(vm, decoded.opcode, operands),
            WidthEnum::ExtraWide => {
                jit_execute_effectful::<ExtraWide>(vm, decoded.opcode, operands)
            }
        }
    };
    let vm = unsafe { &mut *vm };
    vm.jit.effectful_depth -= 1;
    if completion.is_ok() {
        // The operands pointer may have moved with the bytecode during
        // a collection inside the allocation; re-derive it from the
        // frame before reading the instruction back for the fill.
        let function = vm.stack_frame().closure().function_ptr();
        let bytes = function.bytecode();
        let decoded = decode_width_and_opcode_at_index(bytes, offset as usize);
        let operands = unsafe { bytes.as_ptr().add(decoded.opcode_index + 1) };
        let filled = match decoded.width {
            WidthEnum::Narrow => jit_fill_alloc_entry::<Narrow>(
                vm,
                code_id,
                offset as usize,
                decoded.opcode,
                operands,
            ),
            WidthEnum::Wide => {
                jit_fill_alloc_entry::<Wide>(vm, code_id, offset as usize, decoded.opcode, operands)
            }
            WidthEnum::ExtraWide => jit_fill_alloc_entry::<ExtraWide>(
                vm,
                code_id,
                offset as usize,
                decoded.opcode,
                operands,
            ),
        };
        // What is left of a region is lost once something has been allocated behind it,
        // so a new one is only taken when the next object would not fit.
        if let Some(size) = filled {
            jit_maybe_reserve_alloc_region(vm, size.max(256));
        }
    }
    let result = unsafe { &mut *result };
    let outcome = jit_finish_effect(
        vm,
        result,
        offset,
        JitEffectOrigin::Bytecode,
        resume,
        activation,
        Some(completion),
    );
    vm.record_jit_effect_completion(decoded.opcode, outcome);
    outcome.status()
}

/// Collect the own enumerable data properties of an ordinary
/// array-mode object with no indexed properties, in definition
/// order (which matches own-key order up to the string/symbol
/// grouping, and copying in this order preserves both groups'
/// relative order). Private and non-enumerable properties are
/// skipped; an enumerable accessor returns None because its
/// getter must run in the generic path. Indexed properties,
/// map mode, and exotic kinds also return None before any side
/// effect.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_own_enumerable_data(
    object: HeapPtr<ObjectValue>,
) -> Option<Vec<(PropertyKey, PropertyLocation)>> {
    let shape = object.shape_ptr();
    if shape.kind() != HeapItemKind::OrdinaryObject
        || shape.is_map_mode()
        || object.array_properties_length() != 0
    {
        return None;
    }
    let mut props = Vec::with_capacity(shape.num_properties() as usize);
    for def in shape.property_definitions_slice() {
        if def.attributes.is_private() || !def.attributes.is_enumerable() {
            continue;
        }
        if def.attributes.is_accessor() {
            return None;
        }
        props.push((def.key, def.location));
    }
    Some(props)
}

/// CopyDataProperties fast path (object spread and object rest):
/// when the source is an ordinary object whose own enumerable
/// properties are all data properties and the destination is an
/// ordinary extensible object, copy directly from the shape
/// definitions instead of paying own_property_keys allocation,
/// per-key get_own_property/get/create_data_property protocol,
/// and the excluded-keys hash set. Excluded keys compare by raw
/// bits, exactly like the generic hash set's equality. A copied
/// key that already exists on the destination must be a
/// configurable data property (CreateDataPropertyOrThrow would
/// otherwise throw); anything else returns false before any
/// mutation and the generic instruction reproduces the partial
/// copy and throw exactly. No JS runs on this path (getters
/// miss), so collecting key/value handles first makes the copy
/// GC-safe; an allocation failure mid-copy also returns false
/// and the generic re-copy is idempotent.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_try_copy_data_properties<W: Width>(
    vm: &mut VM,
    instr: &CopyDataPropertiesInstruction<W>,
) -> bool {
    let cx = vm.cx();
    handle_scope_guard!(cx);
    let source = vm.read_register(instr.source());
    if source.is_nullish() {
        return true;
    }
    if !source.is_object() {
        return false;
    }
    let dest = vm.read_register(instr.dest());
    if !dest.is_object() {
        return false;
    }
    let dest_object = dest.as_object();
    let dest_shape = dest_object.shape_ptr();
    if dest_shape.kind() != HeapItemKind::OrdinaryObject
        || dest_shape.is_map_mode()
        || dest_shape.is_prototype_object()
    {
        return false;
    }
    let Some(props) = jit_own_enumerable_data(source.as_object()) else {
        return false;
    };
    let excluded: Vec<PropertyKey> = vm
        .get_args_rev_slice(instr.argv(), instr.argc())
        .iter()
        .map(|value| PropertyKey::from_raw_value(*value))
        .collect();
    let props: Vec<_> = props
        .into_iter()
        .filter(|(key, _)| !excluded.contains(key))
        .collect();
    if props.is_empty() {
        return true;
    }
    if !dest_shape.is_extensible() {
        return false;
    }
    for (key, _) in &props {
        if let Some(def) = dest_shape.lookup_own_property(*key)
            && (def.attributes.is_accessor() || !def.attributes.is_configurable())
        {
            return false;
        }
    }
    // Root keys and values before mutating the destination;
    // shape transitions and external-array growth may GC.
    let source_handle = source.as_object().to_handle();
    let mut dest_handle = dest_object.to_handle();
    let mut entries: Vec<(Handle<PropertyKey>, Handle<Value>)> = Vec::with_capacity(props.len());
    for (key, location) in props {
        let value = source_handle.lookup_location_unchecked(location);
        entries.push((key.to_handle(cx), value.to_handle(cx)));
    }
    for (key, value) in entries {
        let property = crate::runtime::property::Property::default_data(value);
        if dest_handle.set_property(cx, key, property).is_err() {
            return false;
        }
    }
    true
}

/// GetIterator fast path for the intrinsic Array/Map/Set
/// iterables: when the receiver's prototype is exactly the
/// intrinsic prototype, it has no own @@iterator, and both
/// @@iterator and the iterator prototype's `next` are still the
/// realm builtins, create the iterator object directly instead
/// of paying the generic get_method + call + get(next) protocol
/// (per entry for destructuring `[k, v]` pairs). Anything else
/// returns false before any side effect and the generic
/// instruction runs with full override/coercion semantics.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_try_get_iterator<W: Width>(vm: &mut VM, instr: &GetIteratorInstruction<W>) -> bool {
    use crate::runtime::intrinsics::{
        array_iterator_object::{ArrayIteratorKind, ArrayIteratorObject},
        map_iterator_object::{MapIteratorKind, MapIteratorObject},
        map_object::MapObject,
        rust_runtime::RuntimeFunction,
        set_iterator_object::{SetIteratorKind, SetIteratorObject},
        set_object::SetObject,
    };
    let cx = vm.cx();
    let iterable = vm.read_register(instr.iterable());
    if !iterable.is_object() {
        return false;
    }
    let object = iterable.as_object();
    // Intrinsic is not Copy; rebuild the tuple per use.
    let intrinsics = |kind: HeapItemKind| match kind {
        HeapItemKind::ArrayObject => Some((
            Intrinsic::ArrayPrototype,
            RuntimeFunction::ArrayPrototype_values,
            Intrinsic::ArrayIteratorPrototype,
            RuntimeFunction::ArrayIteratorPrototype_next,
        )),
        HeapItemKind::MapObject => Some((
            Intrinsic::MapPrototype,
            RuntimeFunction::MapPrototype_entries,
            Intrinsic::MapIteratorPrototype,
            RuntimeFunction::MapIteratorPrototype_next,
        )),
        HeapItemKind::SetObject => Some((
            Intrinsic::SetPrototype,
            RuntimeFunction::SetPrototype_values,
            Intrinsic::SetIteratorPrototype,
            RuntimeFunction::SetIteratorPrototype_next,
        )),
        _ => None,
    };
    let kind = object.shape_ptr().kind();
    let Some((proto, iterator_runtime, iter_proto, next_runtime)) = intrinsics(kind) else {
        return false;
    };
    if !plan_receiver_proto(cx, iterable, proto, cx.symbols.iterator())
        || !plan_proto_method_intact(
            vm,
            cx,
            intrinsics(kind).unwrap().0,
            cx.symbols.iterator(),
            iterator_runtime,
        )
        || !plan_proto_method_intact(vm, cx, iter_proto, cx.names.next(), next_runtime)
    {
        return false;
    }
    // Fetch `next` before allocating the iterator; root it across
    // the allocation.
    let Some(next_method) = cx
        .get_intrinsic_ptr(intrinsics(kind).unwrap().2)
        .get_property(cx, cx.names.next())
        .map(|property| *property.value())
    else {
        return false;
    };
    let next_handle = next_method.to_handle(cx);
    let object_handle = object.to_handle();
    let iterator = match object.shape_ptr().kind() {
        HeapItemKind::ArrayObject => {
            ArrayIteratorObject::new(cx, object_handle, ArrayIteratorKind::Value)
                .map(|iter| *iter.as_value())
        }
        HeapItemKind::MapObject => MapIteratorObject::new(
            cx,
            object.cast::<MapObject>().to_handle(),
            MapIteratorKind::KeyAndValue,
        )
        .map(|iter| *iter.as_value()),
        _ => SetIteratorObject::new(
            cx,
            object.cast::<SetObject>().to_handle(),
            SetIteratorKind::Value,
        )
        .map(|iter| *iter.as_value()),
    };
    let Ok(iterator) = iterator else {
        return false;
    };
    vm.write_register(instr.iterator(), iterator);
    vm.write_register(instr.next_method(), *next_handle);
    true
}

/// IteratorClose fast path: intrinsic Array/Map/Set iterators
/// have no `return` method anywhere on their prototype chain, so
/// closing is a no-op once that is revalidated (own `return`,
/// or one added to the iterator prototype, Iterator.prototype,
/// or Object.prototype, all miss to the generic instruction,
/// which also handles accessors and non-callable values).
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_try_iterator_close<W: Width>(vm: &mut VM, instr: &IteratorCloseInstruction<W>) -> bool {
    let cx = vm.cx();
    let iterator = vm.read_register(instr.iterator());
    if !iterator.is_object() {
        return false;
    }
    let object = iterator.as_object();
    let iter_proto = match object.shape_ptr().kind() {
        HeapItemKind::ArrayIteratorObject => Intrinsic::ArrayIteratorPrototype,
        HeapItemKind::MapIteratorObject => Intrinsic::MapIteratorPrototype,
        HeapItemKind::SetIteratorObject => Intrinsic::SetIteratorPrototype,
        _ => return false,
    };
    let prototype = cx.get_intrinsic_ptr(iter_proto);
    if !object
        .prototype()
        .is_some_and(|proto| proto.ptr_eq(&prototype))
    {
        return false;
    }
    let return_name = cx.names.return_();
    if object.has_named_property(return_name) {
        return false;
    }
    let mut next = Some(prototype);
    for _ in 0..4 {
        let Some(current) = next else {
            return true;
        };
        if current.has_named_property(return_name) {
            return false;
        }
        next = current.prototype();
    }
    false
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe fn jit_execute_effectful<W: Width>(
    vm: *mut VM,
    opcode: OpCode,
    operands: *const u8,
) -> EvalResult<usize> {
    macro_rules! execute {
        ($instr:ident, $handler:ident) => {{
            let instr = unsafe { operands.cast::<$instr<W>>().read_unaligned() };
            let after_pc = unsafe { operands.add(std::mem::size_of::<$instr<W>>()) };
            let vm = unsafe { &mut *vm };
            vm.publish_pc(after_pc);
            let after_pc = after_pc.addr();
            vm.$handler(&instr).map(|()| after_pc)
        }};
        ($instr:ident, $fast:ident, $slow:ident) => {{
            let instr = unsafe { operands.cast::<$instr<W>>().read_unaligned() };
            let after_pc = unsafe { operands.add(std::mem::size_of::<$instr<W>>()) };
            let vm = unsafe { &mut *vm };
            vm.publish_pc(after_pc);
            let after_pc = after_pc.addr();
            if vm.$fast(&instr) {
                Ok(after_pc)
            } else {
                vm.$slow(&instr).map(|()| after_pc)
            }
        }};
    }
    // Comparison fast paths return Option<bool>: None means the
    // slow path must run (and writes the destination itself).
    macro_rules! execute_cmp {
        ($instr:ident, $fast:ident, $slow:ident) => {{
            let instr = unsafe { operands.cast::<$instr<W>>().read_unaligned() };
            let after_pc = unsafe { operands.add(std::mem::size_of::<$instr<W>>()) };
            let vm = unsafe { &mut *vm };
            vm.publish_pc(after_pc);
            let after_pc = after_pc.addr();
            if vm.$fast(&instr).is_some() {
                Ok(after_pc)
            } else {
                vm.$slow(&instr).map(|()| after_pc)
            }
        }};
    }
    match opcode {
        // Numeric binary ops: reached from the generated numeric
        // miss path when an operand is non-numeric (string concat,
        // valueOf coercion, BigInt, ...). Executing the single
        // bytecode here and resuming natively avoids the guard
        // exit / segment re-entry cycle.
        OpCode::GetNamedProperty => execute!(
            GetNamedPropertyInstruction,
            execute_get_named_property_fast,
            execute_get_named_property_slow
        ),
        OpCode::Add => execute!(AddInstruction, execute_add_fast, execute_add_slow),
        OpCode::Sub => execute!(SubInstruction, execute_sub_fast, execute_sub_slow),
        OpCode::Mul => execute!(MulInstruction, execute_mul_fast, execute_mul_slow),
        OpCode::Div => execute!(DivInstruction, execute_div_fast, execute_div_slow),
        OpCode::Rem => execute!(RemInstruction, execute_rem_fast, execute_rem_slow),
        OpCode::Exp => execute!(ExpInstruction, execute_exp),
        OpCode::AddImm => {
            execute!(AddImmInstruction, execute_add_imm_fast, execute_add_imm_slow)
        }
        OpCode::SubImm => {
            execute!(SubImmInstruction, execute_sub_imm_fast, execute_sub_imm_slow)
        }
        OpCode::MulImm => {
            execute!(MulImmInstruction, execute_mul_imm_fast, execute_mul_imm_slow)
        }
        OpCode::DivImm => {
            execute!(DivImmInstruction, execute_div_imm_fast, execute_div_imm_slow)
        }
        OpCode::RemImm => {
            execute!(RemImmInstruction, execute_rem_imm_fast, execute_rem_imm_slow)
        }
        OpCode::LessThan => {
            execute_cmp!(LessThanInstruction, execute_less_than_fast, execute_less_than_slow)
        }
        OpCode::LessThanOrEqual => execute_cmp!(
            LessThanOrEqualInstruction,
            execute_less_than_or_equal_fast,
            execute_less_than_or_equal_slow
        ),
        OpCode::GreaterThan => execute_cmp!(
            GreaterThanInstruction,
            execute_greater_than_fast,
            execute_greater_than_slow
        ),
        OpCode::GreaterThanOrEqual => execute_cmp!(
            GreaterThanOrEqualInstruction,
            execute_greater_than_or_equal_fast,
            execute_greater_than_or_equal_slow
        ),
        OpCode::ToString => execute!(ToStringInstruction, execute_to_string),
        OpCode::ToPropertyKey => execute!(ToPropertyKeyInstruction, execute_to_property_key),
        OpCode::ToObject => execute!(ToObjectInstruction, execute_to_object),
        OpCode::NewObject => execute!(NewObjectInstruction, execute_new_object),
        OpCode::NewArray => execute!(NewArrayInstruction, execute_new_array),
        OpCode::NewArrayFromTemplate => {
            execute!(NewArrayFromTemplateInstruction, execute_new_array_from_template)
        }
        OpCode::NewRegExp => execute!(NewRegExpInstruction, execute_new_regexp),
        OpCode::NewClosure => execute!(NewClosureInstruction, execute_new_closure),
        OpCode::NewAsyncClosure => execute!(NewAsyncClosureInstruction, execute_new_async_closure),
        OpCode::GetProperty => {
            execute!(GetPropertyInstruction, execute_get_property_fast, execute_get_property_slow)
        }
        OpCode::SetProperty => {
            execute!(SetPropertyInstruction, execute_set_property_fast, execute_set_property_slow)
        }
        OpCode::DefineProperty => execute!(DefinePropertyInstruction, execute_define_property),
        OpCode::DefineNamedProperty => execute!(
            DefineNamedPropertyInstruction,
            execute_define_named_property_fast,
            execute_define_named_property_slow
        ),
        OpCode::SetArrayProperty => execute!(
            SetArrayPropertyInstruction,
            execute_set_array_property_fast,
            execute_set_array_property_slow
        ),
        OpCode::DeleteProperty => execute!(DeletePropertyInstruction, execute_delete_property),
        OpCode::CopyDataProperties => {
            let instr = unsafe {
                operands
                    .cast::<CopyDataPropertiesInstruction<W>>()
                    .read_unaligned()
            };
            let after_pc =
                unsafe { operands.add(std::mem::size_of::<CopyDataPropertiesInstruction<W>>()) };
            let vm = unsafe { &mut *vm };
            vm.publish_pc(after_pc);
            let after_pc = after_pc.addr();
            if jit_try_copy_data_properties(vm, &instr) {
                Ok(after_pc)
            } else {
                vm.execute_copy_data_properties(&instr).map(|()| after_pc)
            }
        }
        OpCode::NewForInIterator => {
            execute!(NewForInIteratorInstruction, execute_new_for_in_iterator)
        }
        OpCode::ForInNext => execute!(ForInNextInstruction, execute_for_in_next),
        OpCode::GetIterator => {
            let instr = unsafe {
                operands
                    .cast::<GetIteratorInstruction<W>>()
                    .read_unaligned()
            };
            let after_pc =
                unsafe { operands.add(std::mem::size_of::<GetIteratorInstruction<W>>()) };
            let vm = unsafe { &mut *vm };
            vm.publish_pc(after_pc);
            let after_pc = after_pc.addr();
            if jit_try_get_iterator(vm, &instr) {
                Ok(after_pc)
            } else {
                vm.execute_get_iterator(&instr).map(|()| after_pc)
            }
        }
        OpCode::IteratorNext => execute!(IteratorNextInstruction, execute_iterator_next),
        OpCode::IteratorUnpackResult => {
            execute!(IteratorUnpackResultInstruction, execute_iterator_unpack_result)
        }
        OpCode::IteratorClose => {
            let instr = unsafe {
                operands
                    .cast::<IteratorCloseInstruction<W>>()
                    .read_unaligned()
            };
            let after_pc =
                unsafe { operands.add(std::mem::size_of::<IteratorCloseInstruction<W>>()) };
            let vm = unsafe { &mut *vm };
            vm.publish_pc(after_pc);
            let after_pc = after_pc.addr();
            if jit_try_iterator_close(vm, &instr) {
                Ok(after_pc)
            } else {
                vm.execute_iterator_close(&instr).map(|()| after_pc)
            }
        }
        OpCode::StoreGlobal => {
            execute!(StoreGlobalInstruction, execute_store_global_fast, execute_store_global_slow)
        }
        OpCode::LoadDynamic => execute!(LoadDynamicInstruction, execute_load_dynamic),
        OpCode::LoadDynamicOrUnresolved => {
            execute!(LoadDynamicOrUnresolvedInstruction, execute_load_dynamic_or_unresolved)
        }
        OpCode::StoreDynamic => execute!(StoreDynamicInstruction, execute_store_dynamic),
        OpCode::DeleteBinding => execute!(DeleteBindingInstruction, execute_delete_binding),
        OpCode::PushLexicalScope => {
            execute!(PushLexicalScopeInstruction, execute_push_lexical_scope)
        }
        OpCode::PushFunctionScope => {
            execute!(PushFunctionScopeInstruction, execute_push_function_scope)
        }
        OpCode::PushWithScope => execute!(PushWithScopeInstruction, execute_push_with_scope),
        OpCode::DupScope => execute!(DupScopeInstruction, execute_dup_scope),
        OpCode::In => execute!(InInstruction, execute_in),
        OpCode::InstanceOf => execute!(InstanceOfInstruction, execute_instance_of),
        OpCode::GetMethod => execute!(GetMethodInstruction, execute_get_method),
        OpCode::SetPrototypeOf => execute!(SetPrototypeOfInstruction, execute_set_prototype_of),
        OpCode::GetSuperProperty => {
            execute!(GetSuperPropertyInstruction, execute_get_super_property)
        }
        OpCode::GetNamedSuperProperty => {
            execute!(GetNamedSuperPropertyInstruction, execute_get_named_super_property)
        }
        OpCode::SetSuperProperty => {
            execute!(SetSuperPropertyInstruction, execute_set_super_property)
        }
        OpCode::GetPrivateProperty => {
            execute!(GetPrivatePropertyInstruction, execute_get_private_property)
        }
        OpCode::SetPrivateProperty => {
            execute!(SetPrivatePropertyInstruction, execute_set_private_property)
        }
        OpCode::NewMappedArguments => {
            execute!(NewMappedArgumentsInstruction, execute_new_mapped_arguments)
        }
        OpCode::NewUnmappedArguments => {
            execute!(NewUnmappedArgumentsInstruction, execute_new_unmapped_arguments)
        }
        OpCode::RestParameter => execute!(RestParameterInstruction, execute_rest_parameter),
        OpCode::NewClass => execute!(NewClassInstruction, execute_new_class),
        OpCode::NewAccessor => execute!(NewAccessorInstruction, execute_new_accessor),
        OpCode::NewPrivateSymbol => {
            execute!(NewPrivateSymbolInstruction, execute_new_private_symbol)
        }
        OpCode::ImportMeta => execute!(ImportMetaInstruction, execute_import_meta),
        OpCode::DynamicImport => execute!(DynamicImportInstruction, execute_dynamic_import),
        OpCode::DefinePrivateProperty => {
            execute!(DefinePrivatePropertyInstruction, execute_define_private_property)
        }
        OpCode::NewGenerator => execute!(NewGeneratorInstruction, execute_new_generator),
        OpCode::NewAsyncGenerator => {
            execute!(NewAsyncGeneratorInstruction, execute_new_async_generator)
        }
        OpCode::GetAsyncIterator => {
            execute!(GetAsyncIteratorInstruction, execute_get_async_iterator)
        }
        OpCode::AsyncIteratorCloseStart => {
            execute!(AsyncIteratorCloseStartInstruction, execute_async_iterator_close_start)
        }
        OpCode::AsyncIteratorCloseFinish => {
            execute!(AsyncIteratorCloseFinishInstruction, execute_async_iterator_close_finish)
        }
        OpCode::NewPromise => execute!(NewPromiseInstruction, execute_new_promise),
        OpCode::ResolvePromise => execute!(ResolvePromiseInstruction, execute_resolve_promise),
        OpCode::RejectPromise => {
            let instr = unsafe {
                operands
                    .cast::<RejectPromiseInstruction<W>>()
                    .read_unaligned()
            };
            let after_pc =
                unsafe { operands.add(std::mem::size_of::<RejectPromiseInstruction<W>>()) };
            let vm = unsafe { &mut *vm };
            vm.publish_pc(after_pc);
            let after_pc = after_pc.addr();
            vm.execute_reject_promise(&instr);
            Ok(after_pc)
        }
        _ => unreachable!("unsupported effectful bytecode"),
    }
}

/// Execute a call with copied operands. A pushed JS frame transfers control to
/// the interpreter; same-frame completions may resume the native activation.
/// Record a call site for speculative small-callee inlining.
/// After the same closure is seen repeatedly, the plan matures:
/// compiled code is dropped (plans kept) so the caller recompiles
/// with the body expanded. On later guard misses, patch the
/// receiver shape/disp guard for `this`-property plans.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn fusion_plan_for(
    method: super::super::jit::FusionMethod,
    method_function: usize,
    callback: HeapPtr<ClosureObject>,
) -> Option<std::rc::Rc<super::super::jit::FusionPlan>> {
    let plan = super::super::jit::analyze_inline(callback, method.callback_argc(), true)?;
    use super::super::jit::{FusionMethod, InlineInstr};
    let stub_driver = matches!(method, FusionMethod::MapForEach | FusionMethod::SetForEach);
    // Scope-store callbacks (accumulator shape) are allowed in
    // every fusion driver: driver state lives in native stack
    // slots / Rust locals, never in a JS scope, and the result
    // array is unreachable from the callback, so a scope store
    // cannot alias driver state. The ordering check below
    // keeps every miss-capable op before the first scope store,
    // so a plan miss/resume re-executes a callback that has
    // not observably run. This-prop plans need a patched shape
    // guard the fusion drivers do not maintain. Sort
    // comparators additionally must not use `this` (undefined
    // receiver; sloppy boxing is not reproduced) and stay
    // scope-store-free: a comparator miss falls back to
    // call_object for that comparison, and sort may compare
    // the same pair again after other comparisons, so the
    // accumulator shape has no exact resume point there.
    // Stub plans have no VM pointer, so string-method and
    // builtin-call ops (helper calls) are excluded there.
    if plan.has_recursive_call
        || plan.call_arg_pending.is_some()
        || (plan.has_loop && method.is_stub_driver())
        || (plan.has_scope_store && method == FusionMethod::Sort)
        || !plan.this_prop_names.is_empty()
        || (method.is_stub_driver()
            && (plan.string_methods != 0 || plan.has_builtin_call || plan.partial))
        || (method == FusionMethod::Sort && plan.uses_this)
    {
        return None;
    }
    if plan.has_scope_store {
        // A plan miss re-executes that one callback (resume /
        // call_object), so no miss-capable op may follow the
        // first scope store, and no backward jump may loop
        // back over one. (Analysis already bans miss-capable
        // arithmetic, conditional jumps, arg-prop reads, TDZ
        // checks, global loads, and builtin calls after a side
        // effect; this covers the remaining guard ops and the
        // loop-back edge.)
        let mut stored = false;
        for (index, instr) in plan.instrs.iter().enumerate() {
            match instr {
                InlineInstr::StoreScope { .. } => stored = true,
                InlineInstr::Jump { target } if *target <= index => return None,
                InlineInstr::JumpCond { target, .. } => {
                    if stored || *target <= index {
                        return None;
                    }
                }
                InlineInstr::GetArgProp { .. }
                | InlineInstr::GetArgLength { .. }
                | InlineInstr::GetComputed { .. }
                | InlineInstr::LogNot { .. }
                | InlineInstr::CheckTdz { .. }
                | InlineInstr::LoadGlobal { .. }
                | InlineInstr::BuiltinCall { .. }
                | InlineInstr::StringMethod { .. }
                | InlineInstr::Bail
                    if stored =>
                {
                    return None;
                }
                _ => {}
            }
        }
    }
    let stub = if method == FusionMethod::Sort {
        Some(std::rc::Rc::new(super::super::jit::compile_comparator_stub(&plan)?))
    } else if stub_driver {
        Some(std::rc::Rc::new(super::super::jit::compile_for_each_stub(&plan)?))
    } else {
        None
    };
    Some(std::rc::Rc::new(super::super::jit::FusionPlan {
        method,
        method_function,
        callback: std::rc::Rc::new(plan),
        stub,
    }))
}

/// Analyze a callee for an ordinary call site, attaching the
/// callback sub-plan when the body is a CallArg shape
/// (step(v, cb) { cb(v + 1); }): the callback closure is read
/// from the actual argument at recording time and its body
/// must miss before any side effect, with no helper-needing
/// or patch-guarded ops, so a nested miss re-executes the
/// whole outer call generically.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn analyze_entry(
    closure: HeapPtr<ClosureObject>,
    caller: HeapPtr<ClosureObject>,
    argc: usize,
    with_receiver: bool,
    argv: impl Fn(u32) -> Value,
) -> Option<std::rc::Rc<super::super::jit::InlinePlan>> {
    let plan = super::super::jit::analyze_inline(closure, argc, with_receiver);
    // Mutual recursion: when the plain plan is missing or
    // partial (the callee calls back into the caller by global
    // name or through scope), pair callee and caller plans so
    // each target-1 call enters the partner body natively.
    // Both directions must analyze as pure recursive plans
    // containing a partner call; emission identity-guards
    // every level, so a wrong pairing only misses.
    let mut plan = match plan {
        Some(plan) if !plan.partial => plan,
        other => {
            use super::super::jit::InlineInstr;
            let mutual = (|| {
                if with_receiver
                    || caller.function_ptr().as_ptr().addr()
                        == closure.function_ptr().as_ptr().addr()
                {
                    return None;
                }
                let caller_name = caller
                    .function_ptr()
                    .name_ptr()
                    .map(|name| name.as_ptr().addr() as u64);
                let callee_name = closure
                    .function_ptr()
                    .name_ptr()
                    .map(|name| name.as_ptr().addr() as u64);
                // Scope-captured mutual recursion has no global
                // names to match; analysis then treats scope
                // callees as partner calls in both bodies.
                let mut plan_a =
                    super::super::jit::analyze_inline_mutual(closure, argc, false, caller_name)?;
                let plan_b =
                    super::super::jit::analyze_inline_mutual(caller, argc, false, callee_name)?;
                let partner_call = |plan: &super::super::jit::InlinePlan| {
                    plan.has_recursive_call
                        && !plan.partial
                        && !plan.has_loop
                        && plan.call_arg_pending.is_none()
                        && plan.arg_prop_names.is_empty()
                        && plan.this_prop_names.is_empty()
                        && plan.instrs.iter().any(|instr| {
                            matches!(instr, InlineInstr::RecursiveCall { target: 1, .. })
                        })
                };
                if !partner_call(&plan_a) || !partner_call(&plan_b) {
                    return None;
                }
                plan_a.mutual = Some(std::rc::Rc::new(plan_b));
                Some(plan_a)
            })();
            match mutual {
                Some(plan) => plan,
                None => other?,
            }
        }
    };
    if let Some((callee_arg, inner_argc)) = plan.call_arg_pending {
        let callback = argv(callee_arg).as_opt::<ClosureObject>()?;
        let sub = super::super::jit::analyze_inline(callback, inner_argc as usize, false)?;
        if sub.partial
            || sub.has_recursive_call
            || sub.has_loop
            || sub.call_arg_pending.is_some()
            || sub.string_methods != 0
            || sub.has_builtin_call
            || !sub.arg_prop_names.is_empty()
            || !sub.this_prop_names.is_empty()
            || sub.uses_this
        {
            return None;
        }
        plan.call_arg = Some(std::rc::Rc::new(sub));
    }
    Some(std::rc::Rc::new(plan))
}

/// The call helper that can handle a runtime function. Calls to every other
/// runtime function go straight to the generic call.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[derive(Clone, Copy, PartialEq)]
enum BuiltinFastPath {
    None,
    Fusion,
    /// Function.prototype.call and apply, whose target may be inlined.
    Reflective,
    /// charAt/charCodeAt: native bit-20 IC first (generated code
    /// reads the single-char cache), builtin_op as fallback for
    /// the shapes the IC cannot take (out of bounds, ropes).
    CharAtOrCode,
    ArrayPush,
    ArrayPop,
    Math,
    MapSet,
    /// Literal patterns first, then the general RegExp helper.
    StringLiteralOrRegExp,
    RegExp,
    SplitJoin,
    NumberMethod,
    NumberGlobal,
    /// Operations listed in the builtin_op module.
    BuiltinOp,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
impl BuiltinFastPath {
    const FAMILIES: &[(Self, &[RuntimeFunction])] = {
        use RuntimeFunction::*;
        &[
            (
                Self::Fusion,
                &[
                    ArrayPrototype_map,
                    ArrayPrototype_filter,
                    ArrayPrototype_for_each,
                    ArrayPrototype_reduce,
                    ArrayPrototype_reduce_right,
                    ArrayPrototype_some,
                    ArrayPrototype_every,
                    ArrayPrototype_find,
                    ArrayPrototype_find_index,
                    ArrayPrototype_sort,
                    MapPrototype_for_each,
                    SetPrototype_for_each,
                ],
            ),
            (Self::Reflective, &[FunctionPrototype_call_intrinsic, FunctionPrototype_apply]),
            (Self::CharAtOrCode, &[StringPrototype_char_code_at, StringPrototype_char_at]),
            (Self::ArrayPush, &[ArrayPrototype_push]),
            (Self::ArrayPop, &[ArrayPrototype_pop]),
            (
                Self::Math,
                &[
                    MathObject_floor,
                    MathObject_ceil,
                    MathObject_trunc,
                    MathObject_abs,
                ],
            ),
            (
                Self::MapSet,
                &[
                    MapPrototype_get,
                    MapPrototype_has,
                    MapPrototype_delete,
                    MapPrototype_set,
                    SetPrototype_has,
                    SetPrototype_delete,
                    SetPrototype_add,
                ],
            ),
            (
                Self::StringLiteralOrRegExp,
                &[
                    StringPrototype_replace,
                    StringPrototype_replace_all,
                    StringPrototype_search,
                    RegExpPrototype_test,
                ],
            ),
            (Self::RegExp, &[StringPrototype_match_, RegExpPrototype_exec]),
            (
                Self::SplitJoin,
                &[
                    StringPrototype_split,
                    ArrayPrototype_join,
                    ObjectConstructor_values,
                    ObjectConstructor_keys,
                    ObjectConstructor_entries,
                ],
            ),
            (Self::NumberMethod, &[NumberPrototype_to_fixed, NumberPrototype_to_string]),
            (
                Self::NumberGlobal,
                &[
                    global_object_parse_float,
                    global_object_parse_int,
                    NumberConstructor_construct,
                    StringConstructor_construct,
                ],
            ),
        ]
    };

    const LEN: usize = {
        let mut len = 0;
        let mut family = 0;
        while family < Self::FAMILIES.len() {
            let functions = Self::FAMILIES[family].1;
            let mut i = 0;
            while i < functions.len() {
                if functions[i] as usize >= len {
                    len = functions[i] as usize + 1;
                }
                i += 1;
            }
            family += 1;
        }
        len
    };

    const TABLE: [Self; Self::LEN] = {
        let mut table = [Self::None; Self::LEN];
        let mut family = 0;
        while family < Self::FAMILIES.len() {
            let (path, functions) = Self::FAMILIES[family];
            let mut i = 0;
            while i < functions.len() {
                table[functions[i] as usize] = path;
                i += 1;
            }
            family += 1;
        }
        table
    };

    /// Only selects which helper to try; that helper still checks exact
    /// identity and realm.
    #[inline]
    fn for_callee(callee: Value) -> Self {
        callee
            .as_opt::<ClosureObject>()
            .and_then(|closure| closure.function_ptr().runtime_function_id())
            .map_or(Self::None, Self::for_id)
    }

    /// IDs past the table, including every host function registered by an
    /// embedder, have no fast path.
    #[inline]
    fn for_id(id: RuntimeFunctionId) -> Self {
        static TABLE: [BuiltinFastPath; BuiltinFastPath::LEN] = BuiltinFastPath::TABLE;
        match TABLE.get(usize::from(id)) {
            None | Some(Self::None) if op_index(id).is_some() => Self::BuiltinOp,
            path => path.copied().unwrap_or(Self::None),
        }
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
/// Recordings needed before an inline/fusion plan matures.
/// Feedback seeds formation: a callee already proven hot with a
/// stable signature and a small body matures on first recording,
/// because once its compiled body is resident the chain-call
/// fill would otherwise succeed forever and the plan would
/// never be recorded again (the caller/callee admission race
/// work-weighted thresholds create).
fn feedback_mature_at(
    feedback: super::super::function::FunctionFeedback,
    bytecode_len: usize,
) -> u32 {
    if feedback.calls() >= 64 && bytecode_len <= 160 {
        1
    } else if feedback.calls() >= 2048 && feedback.signature_stable() {
        3
    } else {
        8
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn record_inline_site(
    vm: &mut VM,
    offset: u32,
    code_id: u64,
    callee: Value,
    receiver: Option<Value>,
    args: &[Value],
) {
    // Decoded call operands are reused from the caller
    // (perf 75909023): no second instruction decode here.
    if vm.jit.stats_enabled || vm.cx().options.jit_read_tier.is_some() {
        return;
    }
    let caller_closure = vm.stack_frame().closure();
    let function = caller_closure.function_ptr();
    let bytes = function.bytecode();
    let base = bytes.as_ptr().addr();
    let with_receiver = receiver.is_some();
    let argc = args.len();
    if argc > 8 {
        super::super::p1::record_site_reject(base, offset as usize, "site_argc_gt8");
        return;
    }
    let Some(closure) = callee.as_opt::<ClosureObject>() else {
        super::super::p1::record_site_reject(base, offset as usize, "site_not_closure");
        return;
    };
    if closure.function_ptr().runtime_function_id().is_some() {
        match BuiltinFastPath::for_callee(callee) {
            BuiltinFastPath::Fusion => {}
            BuiltinFastPath::Reflective if with_receiver => {
                record_reflective_call(vm, offset, code_id, callee, receiver.unwrap(), args);
                return;
            }
            // Other runtime functions have no bytecode to inline or fuse.
            _ => return,
        }
    }
    let closure_addr = closure.function_ptr().as_ptr().addr();
    let key = (base, offset as usize);
    if vm.jit.last_planless_inline_site == Some((base, offset as usize, closure_addr)) {
        return;
    }
    // Callback fusion recording (Phase 1 map, Phase 2 the rest).
    // The callee is the builtin; the callback is argv[0].
    if with_receiver && (1..=2).contains(&argc) {
        use super::super::jit::FusionMethod;
        use crate::runtime::intrinsics::rust_runtime::{RuntimeFunction, is_builtin_function};
        let realm = Some(vm.closure().realm_ptr());
        let method = [
            (RuntimeFunction::ArrayPrototype_map, FusionMethod::Map),
            (RuntimeFunction::ArrayPrototype_filter, FusionMethod::Filter),
            (RuntimeFunction::ArrayPrototype_for_each, FusionMethod::ForEach),
            (RuntimeFunction::ArrayPrototype_reduce, FusionMethod::Reduce),
            (RuntimeFunction::ArrayPrototype_reduce_right, FusionMethod::ReduceRight),
            (RuntimeFunction::ArrayPrototype_some, FusionMethod::Some),
            (RuntimeFunction::ArrayPrototype_every, FusionMethod::Every),
            (RuntimeFunction::ArrayPrototype_find, FusionMethod::Find),
            (RuntimeFunction::ArrayPrototype_find_index, FusionMethod::FindIndex),
            (RuntimeFunction::ArrayPrototype_sort, FusionMethod::Sort),
            (RuntimeFunction::MapPrototype_for_each, FusionMethod::MapForEach),
            (RuntimeFunction::SetPrototype_for_each, FusionMethod::SetForEach),
        ]
        .into_iter()
        .find(|(runtime, _)| is_builtin_function(callee, *runtime, realm))
        .map(|(_, method)| method)
        .filter(|method| *method != FusionMethod::Sort || argc == 1);
        if let Some(method) = method {
            let callback = args[0];
            if let Some(callback_closure) = callback
                .as_opt::<ClosureObject>()
                .filter(|callback| callback.function_ptr().is_generated())
            {
                let callback_addr = callback_closure.function_ptr().as_ptr().addr();
                let mut just_matured = false;
                match vm.jit.fusion_sites.get_mut(&key) {
                    Some(site) if site.method == method && site.callback == callback_addr => {
                        site.count = site.count.saturating_add(1);
                        if site.stale_plan {
                            // Plan could not be repaired across GC;
                            // re-analyze now, maturity already earned.
                            site.plan = fusion_plan_for(method, closure_addr, callback_closure);
                            site.stale_plan = false;
                            just_matured = site.mature && site.plan.is_some();
                        }
                        // Feedback-seeded maturation: a callback
                        // already proven hot with a stable
                        // signature matures after three recordings
                        // instead of eight helper round-trips.
                        let mature_at = feedback_mature_at(
                            callback_closure.function_ptr().feedback(),
                            callback_closure.function_ptr().bytecode().len(),
                        );
                        if !site.mature
                            && site.plan.is_some()
                            && site.count >= mature_at
                            && vm.jit.inline_invalidations < 512
                        {
                            site.mature = true;
                            just_matured = true;
                        }
                    }
                    Some(site) => {
                        if !site.mature || site.stale_plan {
                            site.method = method;
                            site.callback = callback_addr;
                            if !site.mature {
                                site.count = 1;
                            }
                            site.plan = fusion_plan_for(method, closure_addr, callback_closure);
                            site.stale_plan = false;
                            just_matured = site.mature && site.plan.is_some();
                        }
                    }
                    None => {
                        if vm.jit.fusion_sites.len() >= 1024 {
                            super::super::p1::record_site_reject(
                                base,
                                offset as usize,
                                "fusion_site_cap",
                            );
                        }
                        if vm.jit.fusion_sites.len() < 1024 {
                            let plan = fusion_plan_for(method, closure_addr, callback_closure);
                            // Feedback-seeded formation can mature
                            // on first recording; the chain/fusion
                            // fast path may never record again.
                            let mature = plan.is_some()
                                && feedback_mature_at(
                                    callback_closure.function_ptr().feedback(),
                                    callback_closure.function_ptr().bytecode().len(),
                                ) <= 1
                                && vm.jit.inline_invalidations < 512;
                            just_matured = mature;
                            super::super::p1::record_fusion_outcome(plan.is_some());
                            vm.jit.fusion_sites.insert(
                                key,
                                super::jit_state::FusionSite {
                                    method,
                                    callback: callback_addr,
                                    count: 1,
                                    plan,
                                    mature,
                                    stale_plan: false,
                                },
                            );
                        }
                    }
                }
                if just_matured {
                    vm.jit.evict_caller_for_plan(base);
                }
                return;
            }
        }
    }
    record_inline_target(vm, offset, code_id, closure, receiver, args, PlanVia::Direct);
}

/// Record `f.call(this, ...args)` or `f.apply(this, array)` as a call of `f`,
/// so that a small `f` is inlined without the nested call the builtin makes.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn record_reflective_call(
    vm: &mut VM,
    offset: u32,
    code_id: u64,
    callee: Value,
    target: Value,
    args: &[Value],
) {
    use crate::runtime::intrinsics::rust_runtime::is_builtin_function;
    let Some(target) = target
        .as_opt::<ClosureObject>()
        .filter(|target| target.function_ptr().runtime_function_id().is_none())
    else {
        return;
    };
    let Some((&this, rest)) = args.split_first() else {
        return;
    };
    if is_builtin_function(callee, RuntimeFunction::FunctionPrototype_call_intrinsic, None) {
        let via = PlanVia::Call(callee.as_raw_bits());
        record_inline_target(vm, offset, code_id, target, Some(this), rest, via);
    } else if let [array] = rest
        && array.is_pointer()
        && array.as_pointer().shape().kind() == HeapItemKind::ArrayObject
        && let Some(elements) = array.as_object().array_properties().as_dense_opt()
        && elements.len() as usize <= super::super::jit::MAX_APPLY_ARGS
    {
        let len = elements.len();
        let mut args = [Value::undefined(); super::super::jit::MAX_APPLY_ARGS];
        for index in 0..len {
            let element = elements.get_unchecked(index);
            if element.is_empty() {
                return;
            }
            args[index as usize] = element;
        }
        let via = PlanVia::Apply { apply: callee.as_raw_bits(), len };
        let args = &args[..len as usize];
        record_inline_target(vm, offset, code_id, target, Some(this), args, via);
    }
}

/// Record a call of `closure` at a site of the current function, whichever way
/// the site reaches it, and patch the guards of a plan that missed.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn record_inline_target(
    vm: &mut VM,
    offset: u32,
    code_id: u64,
    closure: HeapPtr<ClosureObject>,
    receiver: Option<Value>,
    args: &[Value],
    via: PlanVia,
) {
    // This call replaces the function of the closure.
    if !closure.function_ptr().is_generated() {
        return;
    }
    let caller_closure = vm.stack_frame().closure();
    let base = caller_closure.function_ptr().bytecode().as_ptr().addr();
    let closure_addr = closure.function_ptr().as_ptr().addr();
    let key = (base, offset as usize);
    if vm.jit.last_planless_inline_site == Some((base, offset as usize, closure_addr)) {
        return;
    }
    let with_receiver = receiver.is_some();
    let argc = args.len();
    let analyze = || {
        let argv_value = |index: u32| args[index as usize];
        analyze_entry(closure, caller_closure, argc, with_receiver, argv_value)
            // Recursive plans rebuild the frame slots of a direct call.
            .filter(|plan| via == PlanVia::Direct || !plan.has_recursive_call)
            .map(|mut plan| {
                std::rc::Rc::get_mut(&mut plan)
                    .expect("new plan is not shared")
                    .via = via;
                plan
            })
    };
    // Polymorphic inline plans: up to four callee functions per
    // site, each with its own plan; emission tries them in
    // frequency order behind identity guards. A site matures
    // when one entry reaches `plan_calls` recordings; later
    // entries join the compiled body after as many, via the
    // same caller eviction. A fifth distinct callee marks
    // the site megamorphic and recording stops.
    let mut just_matured = false;
    let entry_index;
    let caller_len = caller_closure.function_ptr().bytecode().len();
    let recompiles = vm.jit.plan_recompiles.get(&base).copied().unwrap_or(0);
    let plan_calls = super::jit_state::plan_calls(caller_len, recompiles);
    {
        if !vm.jit.inline_sites.contains_key(&key) {
            if vm.jit.inline_sites.len() >= 1024 {
                super::super::p1::record_site_reject(base, offset as usize, "inline_site_cap");
                vm.jit.code.settle_chain_site(code_id, offset as usize);
                return;
            }
            vm.jit.inline_sites.insert(
                key,
                super::jit_state::InlineSite {
                    entries: Vec::new(),
                    mature: false,
                    megamorphic: false,
                    plan_misses: 0,
                },
            );
        }
        let site = vm.jit.inline_sites.get_mut(&key).unwrap();
        if site.mature {
            site.plan_misses = site.plan_misses.saturating_add(1);
            if site.plan_misses >= super::jit_state::PLAN_GUARD_FILLS {
                vm.jit.code.settle_chain_site(code_id, offset as usize);
            }
        }
        if let Some(index) = site.entries.iter().position(|entry| {
            entry.closure == closure_addr && entry.plan.as_ref().is_none_or(|plan| plan.via == via)
        }) {
            entry_index = index;
            let entry = &mut site.entries[index];
            entry.count = entry.count.saturating_add(1);
            if entry.plan.is_none() {
                super::super::p1::record_planless_visit(base, offset as usize, closure_addr);
            }
            if entry.stale_plan {
                entry.plan = analyze();
                entry.stale_plan = false;
                if site.mature && entry.plan.is_some() {
                    just_matured = true;
                }
            }
            if site.mature
                && entry
                    .plan
                    .as_ref()
                    .is_some_and(|plan| plan.has_recursive_call || plan.has_smi_eq)
            {
                // Mature recursive plan missed again (mutual
                // recursion identity, persistent type/shape
                // change): drop it after a long streak so the
                // site stops paying plan-entry overhead. The
                // entry stays planless; analysis is not repeated.
                entry.miss_streak = entry.miss_streak.saturating_add(1);
                if entry.miss_streak >= 512 && vm.jit.inline_invalidations < 512 {
                    entry.plan = None;
                    entry.compiled_in = false;
                    just_matured = true;
                }
            }
            if !site.mature
                && entry.plan.is_some()
                && entry.count >= plan_calls
                && vm.jit.inline_invalidations < 512
            {
                site.mature = true;
                just_matured = true;
            } else if site.mature
                && !entry.compiled_in
                && entry.plan.is_some()
                && entry.count >= plan_calls
                && vm.jit.inline_invalidations < 512
            {
                just_matured = true;
            }
        } else if site.megamorphic {
            super::super::p1::record_site_reject(base, offset as usize, "megamorphic");
            return;
        } else if site.entries.len() >= 4 {
            site.megamorphic = true;
            vm.jit.code.settle_chain_site(code_id, offset as usize);
            super::super::p1::record_site_reject(base, offset as usize, "megamorphic");
            return;
        } else {
            let plan = analyze();
            entry_index = site.entries.len();
            // Classifying a rejection walks and formats the bytecode.
            if super::super::p1::enabled() {
                super::super::p1::record_plan_outcome(
                    base,
                    offset as usize,
                    closure_addr,
                    match &plan {
                        None => Some(super::super::p1::classify_reject(
                            closure.function_ptr(),
                            argc,
                            with_receiver,
                        )),
                        Some(plan) if plan.partial => Some("partial_bail".to_string()),
                        Some(_) => None,
                    },
                    plan.as_ref().is_some_and(|plan| plan.partial),
                );
            }
            site.entries.push(super::jit_state::InlineEntry {
                closure: closure_addr,
                count: 1,
                plan,
                miss_streak: 0,
                stale_plan: false,
                compiled_in: false,
            });
        }
        if just_matured {
            // The eviction recompiles the caller with every
            // recorded plan at this site.
            for entry in &mut site.entries {
                if entry.plan.is_some() {
                    entry.compiled_in = true;
                }
            }
        }
    }
    if vm.jit.inline_sites.get(&key).is_some_and(|site| {
        site.entries
            .get(entry_index)
            .is_some_and(|entry| entry.plan.is_none())
    }) {
        vm.jit.last_planless_inline_site = Some((base, offset as usize, closure_addr));
        if vm.jit.plan_site_settled(base, offset as usize) {
            vm.jit.code.settle_chain_site(code_id, offset as usize);
        }
    }
    if just_matured {
        vm.jit.evict_caller_for_plan(base);
        return;
    }
    // Patch the receiver shape/disp guard for mature this-prop
    // plans. Runs only on guard misses (this helper), so the
    // steady-state inline path never pays for it.
    let Some(site) = vm.jit.inline_sites.get(&key) else {
        return;
    };
    if !site.mature {
        return;
    }
    let Some(entry) = site.entries.get(entry_index) else {
        return;
    };
    let Some(plan) = &entry.plan else { return };
    // Patch-site key base for this entry's plan (see emission).
    let patch_key = offset as usize
        + (entry_index << 48)
        + if via == PlanVia::Getter {
            super::super::jit::GETTER_PATCH_KEY
        } else {
            0
        };
    // Patch arg-prop shape/disp guards from the argument
    // objects (own data property, inline location only).
    if !plan.arg_prop_names.is_empty() {
        for (prop, &name_bits) in plan.arg_prop_names.iter().enumerate() {
            for &operand in args {
                if !operand.is_object() {
                    continue;
                }
                let shape = operand.as_object().shape_ptr();
                if shape.is_map_mode() || shape.is_prototype_object() || shape.has_lazy_properties()
                {
                    continue;
                }
                let key_prop = PropertyKey::from_raw_value(Value::from_raw_bits(name_bits));
                let Some(def) = shape.lookup_own_property(key_prop) else {
                    continue;
                };
                if def.attributes.is_accessor() {
                    continue;
                }
                // External locations encode as -8-byte_offset
                // (see GetArgProp emission).
                let disp = match ObjectValue::cached_location(def.location) {
                    CachedPropertyLocation::Inline { byte_offset } => i32::from(byte_offset),
                    CachedPropertyLocation::External { byte_offset } => -8 - i32::from(byte_offset),
                };
                vm.jit.code.patch_guard_key(
                    code_id,
                    patch_key + ((prop + 1) << 32),
                    shape.as_ptr().addr(),
                    disp,
                );
                break;
            }
        }
    }
    if plan.this_prop_names.is_empty() {
        return;
    }
    let Some(receiver) = receiver else { return };
    if !receiver.is_object() {
        return;
    }
    let receiver = receiver.as_object();
    let shape = receiver.shape_ptr();
    if shape.is_map_mode() || shape.is_prototype_object() {
        return;
    }
    // Every this-property must be own data at an inline
    // location (writable where stored); patch all
    // displacements first, then the entry shape guard last,
    // so a partially valid receiver never enables the plan.
    let mut disps = [0i32; 4];
    for (prop, &name_bits) in plan.this_prop_names.iter().enumerate() {
        let key_prop = PropertyKey::from_raw_value(Value::from_raw_bits(name_bits));
        let Some(def) = shape.lookup_own_property(key_prop) else {
            return;
        };
        if def.attributes.is_accessor()
            || (plan.this_prop_set_mask & (1 << prop) != 0
                && !def.attributes.is_writable()
                && !def
                    .attributes
                    .contains(crate::runtime::property::PropertyFlags::IS_PRIVATE_FIELD))
        {
            return;
        }
        let CachedPropertyLocation::Inline { byte_offset } =
            ObjectValue::cached_location(def.location)
        else {
            return;
        };
        disps[prop] = i32::from(byte_offset);
    }
    for (prop, &disp) in disps.iter().enumerate().take(plan.this_prop_names.len()) {
        vm.jit.code.patch_guard_key(
            code_id,
            patch_key + ((prop + 1) << 40),
            shape.as_ptr().addr(),
            disp,
        );
    }
    vm.jit
        .code
        .patch_guard(code_id, patch_key, shape.as_ptr().addr(), 0);
}

/// JIT-side reproduction of the default ArraySpeciesCreate check
/// (the original is private in array_object.rs). Re-checked on
/// every fusion entry in prepare, so no cached validity guard is
/// needed: once the result array exists, later species mutation
/// cannot affect this map call. Any doubt returns false and the
/// generic builtin runs, including its species side effects.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn fusion_default_species(cx: Context, object: HeapPtr<ObjectValue>) -> bool {
    use crate::runtime::intrinsics::rust_runtime::{RuntimeFunction, is_builtin_function};
    let array_prototype = cx.get_intrinsic_ptr(Intrinsic::ArrayPrototype);
    if !object
        .prototype()
        .is_some_and(|proto| proto.ptr_eq(&array_prototype))
    {
        return false;
    }
    let shape = object.shape_ptr();
    if (shape.is_map_mode() || shape.num_properties() != 0)
        && object.has_named_property(cx.names.constructor())
    {
        return false;
    }
    // Array.prototype's own constructor must be the realm Array.
    let Some(constructor) = array_prototype.get_property(cx, cx.names.constructor()) else {
        return false;
    };
    let array_constructor = cx.get_intrinsic_ptr(Intrinsic::ArrayConstructor);
    let value = constructor.value();
    if !value.is_pointer() || !value.as_pointer().ptr_eq(&array_constructor.as_any()) {
        return false;
    }
    // Array[Symbol.species] must be the default ReturnThis getter.
    let Some(accessor) = array_constructor.get_named_accessor(cx.symbols.species()) else {
        return false;
    };
    accessor.get.is_some_and(|getter| {
        is_builtin_function(getter.as_value(), RuntimeFunction::ReturnThis, None)
    })
}

/// Decode a CallWithReceiver site's register operands.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn fusion_site_operands(vm: &VM, offset: u32) -> Option<(isize, isize, isize, usize, usize)> {
    use super::super::{instruction::decode_width_and_opcode_at_index, width::WidthEnum};
    let function = vm.stack_frame().closure().function_ptr();
    let bytes = function.bytecode();
    // Decode manually with unaligned reads: an InstructionIterator
    // over the sliced tail misaligns wide/extra-wide operands,
    // whose alignment is relative to the bytecode start.
    let decoded = decode_width_and_opcode_at_index(bytes, offset as usize);
    if decoded.opcode != OpCode::CallWithReceiver {
        return None;
    }
    let width = match decoded.width {
        WidthEnum::Narrow => 1,
        WidthEnum::Wide => 2,
        WidthEnum::ExtraWide => 4,
    };
    let operands = decoded.opcode_index + 1;
    if operands + 5 * width > bytes.len() {
        return None;
    }
    let unsigned = |index: usize| -> usize {
        let start = operands + index * width;
        match width {
            1 => bytes[start] as usize,
            2 => u16::from_le_bytes([bytes[start], bytes[start + 1]]) as usize,
            _ => u32::from_le_bytes([
                bytes[start],
                bytes[start + 1],
                bytes[start + 2],
                bytes[start + 3],
            ]) as usize,
        }
    };
    let signed = |index: usize| -> isize {
        let start = operands + index * width;
        match width {
            1 => bytes[start] as i8 as isize,
            2 => i16::from_le_bytes([bytes[start], bytes[start + 1]]) as isize,
            _ => i32::from_le_bytes([
                bytes[start],
                bytes[start + 1],
                bytes[start + 2],
                bytes[start + 3],
            ]) as isize,
        }
    };
    Some((signed(0), signed(2), signed(3), unsigned(4), operands + 5 * width))
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn fusion_read_reg(vm: &VM, signed: isize) -> Value {
    let fp = vm.fp().cast::<u8>();
    unsafe { *(fp.offset(signed * 8) as *const Value) }
}

/// Check that the String.prototype methods named by a
/// StringMethod plan bitmask are still the realm intrinsics.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn fusion_string_methods_intact(cx: Context, mask: u32) -> bool {
    use crate::runtime::intrinsics::rust_runtime::{RuntimeFunction, is_builtin_function};
    let prototype = cx.get_intrinsic_ptr(Intrinsic::StringPrototype);
    let methods = [
        (cx.names.to_upper_case(), RuntimeFunction::StringPrototype_to_upper_case),
        (cx.names.to_lower_case(), RuntimeFunction::StringPrototype_to_lower_case),
        (cx.names.trim(), RuntimeFunction::StringPrototype_trim),
        (cx.names.trim_start(), RuntimeFunction::StringPrototype_trim_start),
        (cx.names.trim_end(), RuntimeFunction::StringPrototype_trim_end),
    ];
    for (op, (name, runtime)) in methods.into_iter().enumerate() {
        if mask & (1 << op) == 0 {
            continue;
        }
        let Some(property) = prototype.get_property(cx, name) else {
            return false;
        };
        if !is_builtin_function(*property.value(), runtime, None) {
            return false;
        }
    }
    true
}

/// StringMethod plan helper: transform a string-primitive
/// receiver. Returns result bits, 0 on miss (non-string
/// receiver or allocation failure; callback not observably
/// run, resume re-executes it), or u64::MAX when a collection
/// during allocation invalidated the code epoch (same miss
/// handling, but the driver must not continue with patched
/// guards from before the collection). Driver state
/// result/acc and thisArg are rooted across the allocation
/// and written back in case of a moving collection.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_plan_string_method(
    vm: *mut VM,
    receiver_bits: u64,
    op: u32,
    state: *mut u64,
) -> u64 {
    super::super::p1::helper(27);
    let _scope = JitHelperHandleScope::new(unsafe { &*vm }.cx(), std::ptr::null_mut());
    let vm = unsafe { &mut *vm };
    let receiver = Value::from_raw_bits(receiver_bits);
    if !receiver.is_string() {
        return 0;
    }
    let cx = vm.cx();
    // Ordinary inlining (no fusion driver state) validates the
    // String.prototype method identity per call; fusion plans
    // validate once in prepare.
    if state.is_null() && !fusion_string_methods_intact(cx, 1 << op) {
        return 0;
    }
    let epoch = current_epoch(vm);
    let rooted_state = (!state.is_null()).then(|| {
        (
            Value::from_raw_bits(unsafe { *state }).to_handle(cx),
            Value::from_raw_bits(unsafe { *state.add(7) }).to_handle(cx),
        )
    });
    let string = receiver.to_handle(cx).as_string();
    let result = match op {
        0 => string.to_upper_case(cx).ok().map(|flat| flat.as_value()),
        1 => string.to_lower_case(cx).ok().map(|flat| flat.as_value()),
        2 => string
            .trim(cx, true, true)
            .ok()
            .map(|value| value.as_value()),
        3 => string
            .trim(cx, true, false)
            .ok()
            .map(|value| value.as_value()),
        4 => string
            .trim(cx, false, true)
            .ok()
            .map(|value| value.as_value()),
        _ => return 0,
    };
    if let Some((result_value, this_arg)) = rooted_state {
        unsafe {
            *state = result_value.as_raw_bits();
            *state.add(7) = this_arg.as_raw_bits();
        }
    }
    if current_epoch(vm) != epoch {
        return u64::MAX;
    }
    match result {
        Some(value) => value.as_raw_bits(),
        None => 0,
    }
}

/// Check an intrinsic prototype still carries the realm builtin
/// for `name` as an own data property (get_property does not
/// invoke accessors; an accessor value is not the builtin).
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn plan_proto_method_intact(
    vm: &mut VM,
    cx: Context,
    intrinsic: Intrinsic,
    name: Handle<crate::runtime::PropertyKey>,
    runtime: crate::runtime::intrinsics::rust_runtime::RuntimeFunction,
) -> bool {
    use crate::runtime::{
        bytecode::cache::CachedPropertyLocation, intrinsics::rust_runtime::is_builtin_function,
    };
    let prototype = cx.get_intrinsic_ptr(intrinsic);
    let shape = prototype.shape_ptr();
    // Cached location: shape lookup on a prototype is a linear
    // scan over its properties. The entry revalidates by
    // prototype/shape address plus current value bits, so an
    // override at the same location mismatches and a
    // delete/accessor change changes the shape.
    let slot = runtime.to_id() as usize % 32;
    let entry = vm.jit.plan_builtin_cache[slot];
    if entry.method_bits != 0
        && entry.runtime_id == u32::from(runtime.to_id())
        && entry.proto == prototype.as_ptr().addr()
        && entry.shape == shape.as_ptr().addr()
    {
        let location = if entry.location & (1 << 16) != 0 {
            CachedPropertyLocation::External { byte_offset: (entry.location & 0xffff) as u16 }
        } else {
            CachedPropertyLocation::Inline { byte_offset: entry.location as u16 }
        };
        return prototype
            .lookup_cached_location_unchecked(location)
            .as_raw_bits()
            == entry.method_bits;
    }
    if shape.is_map_mode() {
        let Some(property) = prototype.get_property(cx, name) else {
            return false;
        };
        return is_builtin_function(*property.value(), runtime, Some(cx.current_realm_ptr()));
    }
    let Some(def) = shape.lookup_own_property(*name) else {
        return false;
    };
    if def.attributes.is_accessor() {
        return false;
    }
    let location = ObjectValue::cached_location(def.location);
    let value = prototype.lookup_cached_location_unchecked(location);
    if !is_builtin_function(value, runtime, Some(cx.current_realm_ptr())) {
        return false;
    }
    vm.jit.plan_builtin_cache[slot] = super::jit_state::PlanBuiltinCacheEntry {
        proto: prototype.as_ptr().addr(),
        shape: shape.as_ptr().addr(),
        location: match location {
            CachedPropertyLocation::Inline { byte_offset } => u32::from(byte_offset),
            CachedPropertyLocation::External { byte_offset } => u32::from(byte_offset) | (1 << 16),
        },
        method_bits: value.as_raw_bits(),
        runtime_id: u32::from(runtime.to_id()),
    };
    true
}

/// Whether a regexp literal that is never materialized would behave as the builtins
/// define: `exec` is the builtin, and for the String.prototype methods also the method
/// behind `symbol` and the flag getters it reads. The object itself is fresh.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn fresh_regexp_is_ordinary(
    vm: &mut VM,
    cx: Context,
    symbol: Option<(Handle<crate::runtime::PropertyKey>, RuntimeFunction)>,
) -> bool {
    let exec = cx.names.exec();
    if !plan_proto_method_intact(
        vm,
        cx,
        Intrinsic::RegExpPrototype,
        exec,
        RuntimeFunction::RegExpPrototype_exec,
    ) {
        return false;
    }
    let Some((symbol, builtin)) = symbol else {
        return true;
    };
    plan_proto_method_intact(vm, cx, Intrinsic::RegExpPrototype, symbol, builtin)
        && regexp_flag_getters_intact(vm, cx)
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn regexp_flag_getters_intact(vm: &mut VM, cx: Context) -> bool {
    use crate::runtime::{accessor::Accessor, intrinsics::rust_runtime::is_builtin_function};
    let prototype = cx.get_intrinsic_ptr(Intrinsic::RegExpPrototype);
    let shape = prototype.shape_ptr();
    // Redefining a getter may keep the shape, so compare what was found last time.
    if let Some((known_shape, getters)) = &vm.jit.regexp_flag_getters
        && *known_shape == shape.as_ptr().addr()
    {
        return getters.iter().all(|&(location, accessor, getter)| {
            let value = prototype.lookup_cached_location_unchecked(location);
            value.as_raw_bits() == accessor
                && Accessor::from_value(value)
                    .get
                    .is_some_and(|get| get.as_ptr().addr() == getter)
        });
    }
    let names = &cx.names;
    let builtins = [
        (names.flags(), RuntimeFunction::RegExpPrototype_flags),
        (names.has_indices(), RuntimeFunction::RegExpPrototype_has_indices),
        (names.global(), RuntimeFunction::RegExpPrototype_global),
        (names.ignore_case(), RuntimeFunction::RegExpPrototype_ignore_case),
        (names.multiline(), RuntimeFunction::RegExpPrototype_multiline),
        (names.dot_all(), RuntimeFunction::RegExpPrototype_dot_all),
        (names.unicode(), RuntimeFunction::RegExpPrototype_unicode),
        (names.unicode_sets(), RuntimeFunction::RegExpPrototype_unicode_sets),
        (names.sticky(), RuntimeFunction::RegExpPrototype_sticky),
    ];
    if shape.is_map_mode() {
        return false;
    }
    let mut getters = Vec::with_capacity(builtins.len());
    for (name, builtin) in builtins {
        let Some(def) = shape.lookup_own_property(*name) else {
            return false;
        };
        if !def.attributes.is_accessor() {
            return false;
        }
        let location = ObjectValue::cached_location(def.location);
        let value = prototype.lookup_cached_location_unchecked(location);
        let Some(getter) = Accessor::from_value(value).get else {
            return false;
        };
        if !is_builtin_function(getter.into(), builtin, None) {
            return false;
        }
        getters.push((location, value.as_raw_bits(), getter.as_ptr().addr()));
    }
    vm.jit.regexp_flag_getters = Some((shape.as_ptr().addr(), getters));
    true
}

/// Receiver's prototype is exactly the intrinsic prototype and
/// it has no own property shadowing the method, so method
/// resolution would find the prototype builtin validated by
/// plan_proto_method_intact.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn plan_receiver_proto(
    cx: Context,
    receiver: Value,
    intrinsic: Intrinsic,
    name: Handle<crate::runtime::PropertyKey>,
) -> bool {
    if !receiver.is_object() {
        return false;
    }
    let object = receiver.as_object();
    let prototype = cx.get_intrinsic_ptr(intrinsic);
    object
        .prototype()
        .is_some_and(|proto| proto.ptr_eq(&prototype))
        && (object.shape_ptr().num_properties() == 0 || !object.has_named_property(name))
}

/// BuiltinCall plan helper: validate method identity and
/// receiver kind, then run the same fast path as the builtin
/// inline cache for that method. Returns result bits, 0 on
/// miss (nothing observably done; the whole wrapper
/// re-executes generically), or u64::MAX when a collection
/// during allocation invalidated the code epoch (same miss
/// handling; pure and set/add ops are idempotent under
/// re-execution, delete/push are restricted to
/// no-allocation cases so the epoch cannot change).
/// Fusion driver state result/args/thisArg are rooted across
/// allocation and written back.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
#[deny(unreachable_patterns)]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_plan_builtin_call(
    vm: *mut VM,
    op: u32,
    receiver_bits: u64,
    arg0_bits: u64,
    arg1_bits: u64,
    state: *mut u64,
) -> u64 {
    use super::super::jit::*;
    use crate::runtime::intrinsics::rust_runtime::RuntimeFunction;
    let _scope = JitHelperHandleScope::new(unsafe { &*vm }.cx(), std::ptr::null_mut());
    let vm = unsafe { &mut *vm };
    let cx = vm.cx();
    // Root operands: a first op attempt may allocate (flatten)
    // and miss, and the fallback attempt must not reuse stale
    // raw copies. Op calls below re-derive from these handles.
    let receiver_handle = Value::from_raw_bits(receiver_bits).to_handle(cx);
    let arg0_handle = Value::from_raw_bits(arg0_bits).to_handle(cx);
    let arg1_handle = Value::from_raw_bits(arg1_bits).to_handle(cx);
    let receiver = *receiver_handle;
    let arg0 = *arg0_handle;
    let epoch = current_epoch(vm);
    super::super::p1::helper(28);
    // The driver has a fixed set of GC roots. Keep their handles
    // on the stack (perf 75909023) and skip zero (uninitialized)
    // slots: zero is not a Value, never root it.
    let rooted_state = (!state.is_null()).then(|| {
        DRIVER_ROOTS.map(|i| {
            let bits = unsafe { *state.add(i) };
            (bits != 0).then(|| Value::from_raw_bits(bits).to_handle(cx))
        })
    });
    // lastIndex-advancing forms are not idempotent under an
    // epoch-miss re-execution: sticky non-global replace and
    // global/sticky test on a materialized RegExp miss here.
    // (Compiled-literal forms use a fresh unobservable RegExp.)
    let regexp_flags = |value: Value| {
        if value.is_object() && value.as_object().shape_ptr().kind() == HeapItemKind::RegExpObject {
            Some(
                value
                    .as_object()
                    .cast::<crate::runtime::intrinsics::regexp_object::RegExpObject>()
                    .flags(),
            )
        } else {
            None
        }
    };
    let result: Option<Value> = match op {
        PLAN_BUILTIN_JOIN | PLAN_BUILTIN_JOIN_NOARG => {
            (plan_receiver_proto(cx, receiver, Intrinsic::ArrayPrototype, cx.names.join())
                && plan_proto_method_intact(
                    vm,
                    cx,
                    Intrinsic::ArrayPrototype,
                    cx.names.join(),
                    RuntimeFunction::ArrayPrototype_join,
                ))
            .then(|| jit_join_op(vm, *receiver_handle, *arg0_handle, op == PLAN_BUILTIN_JOIN))
            .flatten()
        }
        PLAN_BUILTIN_PUSH => {
            use crate::runtime::array_object::ARRAY_LENGTH_WRITABLE_OFFSET;
            if !plan_receiver_proto(cx, receiver, Intrinsic::ArrayPrototype, cx.names.push())
                || !plan_proto_method_intact(
                    vm,
                    cx,
                    Intrinsic::ArrayPrototype,
                    cx.names.push(),
                    RuntimeFunction::ArrayPrototype_push,
                )
            {
                None
            } else {
                let object = receiver.as_object();
                let writable =
                    unsafe { *(object.as_ptr() as *const u8).add(ARRAY_LENGTH_WRITABLE_OFFSET) };
                if object.shape_ptr().kind() != HeapItemKind::ArrayObject
                    || !object.shape_ptr().is_extensible()
                    || writable == 0
                {
                    None
                } else if let Some(mut dense) = object.array_properties().as_dense_opt() {
                    let len = dense.len();
                    dense
                        .try_append(len, arg0)
                        .then(|| Value::smi(len as i32 + 1))
                } else {
                    None
                }
            }
        }
        super::super::jit::PLAN_BUILTIN_POP => {
            use crate::runtime::array_object::ARRAY_LENGTH_WRITABLE_OFFSET;
            if !plan_receiver_proto(cx, receiver, Intrinsic::ArrayPrototype, cx.names.pop())
                || !plan_proto_method_intact(
                    vm,
                    cx,
                    Intrinsic::ArrayPrototype,
                    cx.names.pop(),
                    RuntimeFunction::ArrayPrototype_pop,
                )
            {
                None
            } else {
                let object = receiver.as_object();
                let writable =
                    unsafe { *(object.as_ptr() as *const u8).add(ARRAY_LENGTH_WRITABLE_OFFSET) };
                if object.shape_ptr().kind() != HeapItemKind::ArrayObject
                    || !object.shape_ptr().is_extensible()
                    || writable == 0
                {
                    None
                } else if let Some(mut dense) = object.array_properties().as_dense_opt() {
                    let len = dense.len();
                    if len == 0 {
                        Some(Value::undefined())
                    } else {
                        let element = dense.get_unchecked(len - 1);
                        if element.is_empty() {
                            None
                        } else {
                            dense.set_unchecked(len - 1, Value::empty());
                            unsafe {
                                *((dense.as_ptr() as *mut u8).add(8) as *mut u32) = len - 1;
                            }
                            Some(element)
                        }
                    }
                } else {
                    None
                }
            }
        }
        PLAN_BUILTIN_SPLIT | PLAN_BUILTIN_SPLIT_LIMIT | PLAN_BUILTIN_SPLIT_NOARG => (receiver
            .is_string()
            && plan_proto_method_intact(
                vm,
                cx,
                Intrinsic::StringPrototype,
                cx.names.split(),
                RuntimeFunction::StringPrototype_split,
            ))
        .then(|| {
            jit_split_op(
                vm,
                *receiver_handle,
                if op == PLAN_BUILTIN_SPLIT_NOARG {
                    Value::undefined()
                } else {
                    *arg0_handle
                },
                *arg1_handle,
                op == PLAN_BUILTIN_SPLIT_LIMIT,
            )
        })
        .flatten(),
        PLAN_BUILTIN_REPLACE
        | PLAN_BUILTIN_REPLACE_ALL
        | PLAN_BUILTIN_SEARCH
        | PLAN_BUILTIN_REPLACE_COMPILED
        | PLAN_BUILTIN_REPLACE_ALL_COMPILED
        | PLAN_BUILTIN_SEARCH_COMPILED => {
            let (name, runtime, literal_op) = match op {
                PLAN_BUILTIN_REPLACE | PLAN_BUILTIN_REPLACE_COMPILED => {
                    (cx.names.replace(), RuntimeFunction::StringPrototype_replace, 0)
                }
                PLAN_BUILTIN_REPLACE_ALL | PLAN_BUILTIN_REPLACE_ALL_COMPILED => {
                    (cx.names.replace_all(), RuntimeFunction::StringPrototype_replace_all, 1)
                }
                _ => (cx.names.search(), RuntimeFunction::StringPrototype_search, 2),
            };
            if !receiver.is_string()
                || !plan_proto_method_intact(vm, cx, Intrinsic::StringPrototype, name, runtime)
            {
                None
            } else if op >= PLAN_BUILTIN_REPLACE_COMPILED {
                let symbol = if literal_op == 2 {
                    (cx.symbols.search(), RuntimeFunction::RegExpPrototype_search)
                } else {
                    (cx.symbols.replace(), RuntimeFunction::RegExpPrototype_replace)
                };
                fresh_regexp_is_ordinary(vm, cx, Some(symbol))
                    .then(|| {
                        jit_string_literal_compiled_op(
                            vm,
                            *receiver_handle,
                            arg0_bits,
                            *arg1_handle,
                            literal_op,
                        )
                        .or_else(|| {
                            jit_regexp_compiled_op(
                                vm,
                                *receiver_handle,
                                arg0_bits,
                                *arg1_handle,
                                [2, 3, 4][literal_op],
                            )
                        })
                    })
                    .flatten()
            } else if literal_op == 0
                && regexp_flags(arg0).is_some_and(|flags| flags.is_sticky() && !flags.is_global())
            {
                None
            } else {
                jit_string_literal_op(vm, *receiver_handle, *arg0_handle, *arg1_handle, literal_op)
                    .or_else(|| {
                        jit_regexp_op(
                            vm,
                            *receiver_handle,
                            *arg0_handle,
                            *arg1_handle,
                            [2, 3, 4][literal_op],
                        )
                    })
            }
        }
        PLAN_BUILTIN_TEST | PLAN_BUILTIN_TEST_COMPILED => {
            if !plan_proto_method_intact(
                vm,
                cx,
                Intrinsic::RegExpPrototype,
                cx.names.test(),
                RuntimeFunction::RegExpPrototype_test,
            ) {
                None
            } else if op == PLAN_BUILTIN_TEST_COMPILED {
                fresh_regexp_is_ordinary(vm, cx, None)
                    .then(|| {
                        // Receiver bits are the CompiledRegExp constant;
                        // arg0 is the text.
                        jit_string_literal_compiled_op(
                            vm,
                            *arg0_handle,
                            receiver_bits,
                            *arg1_handle,
                            3,
                        )
                        .or_else(|| {
                            jit_regexp_compiled_op(vm, *arg0_handle, receiver_bits, *arg1_handle, 5)
                        })
                    })
                    .flatten()
            } else if !plan_receiver_proto(
                cx,
                receiver,
                Intrinsic::RegExpPrototype,
                cx.names.test(),
            ) || regexp_flags(receiver)
                .is_some_and(|flags| flags.is_global() || flags.is_sticky())
            {
                None
            } else {
                jit_string_literal_op(vm, *receiver_handle, *arg0_handle, *arg1_handle, 3)
                    .or_else(|| jit_regexp_op(vm, *receiver_handle, *arg0_handle, *arg1_handle, 5))
            }
        }
        PLAN_BUILTIN_MATCH | PLAN_BUILTIN_MATCH_COMPILED => {
            if !receiver.is_string()
                || !plan_proto_method_intact(
                    vm,
                    cx,
                    Intrinsic::StringPrototype,
                    cx.names.match_(),
                    RuntimeFunction::StringPrototype_match_,
                )
            {
                None
            } else if op == PLAN_BUILTIN_MATCH_COMPILED {
                let symbol = (cx.symbols.match_(), RuntimeFunction::RegExpPrototype_match_);
                fresh_regexp_is_ordinary(vm, cx, Some(symbol))
                    .then(|| {
                        jit_regexp_compiled_op(vm, *receiver_handle, arg0_bits, *arg1_handle, 0)
                    })
                    .flatten()
            } else if regexp_flags(arg0)
                .is_some_and(|flags| flags.is_sticky() && !flags.is_global())
            {
                // Sticky non-global match advances lastIndex and
                // is not idempotent under epoch-miss re-execution.
                None
            } else {
                jit_regexp_op(vm, *receiver_handle, *arg0_handle, *arg1_handle, 0)
            }
        }
        PLAN_BUILTIN_EXEC | PLAN_BUILTIN_EXEC_COMPILED => {
            if !plan_proto_method_intact(
                vm,
                cx,
                Intrinsic::RegExpPrototype,
                cx.names.exec(),
                RuntimeFunction::RegExpPrototype_exec,
            ) {
                None
            } else if op == PLAN_BUILTIN_EXEC_COMPILED {
                jit_regexp_compiled_op(vm, *arg0_handle, receiver_bits, *arg1_handle, 1)
            } else if !plan_receiver_proto(
                cx,
                receiver,
                Intrinsic::RegExpPrototype,
                cx.names.exec(),
            ) || regexp_flags(receiver)
                .is_some_and(|flags| flags.is_global() || flags.is_sticky())
            {
                // Global/sticky exec advances lastIndex and is
                // not idempotent under epoch-miss re-execution.
                None
            } else {
                jit_regexp_op(vm, *receiver_handle, *arg0_handle, *arg1_handle, 1)
            }
        }
        PLAN_BUILTIN_TO_FIXED
        | PLAN_BUILTIN_TO_FIXED_NOARG
        | PLAN_BUILTIN_TO_STRING
        | PLAN_BUILTIN_TO_STRING_NOARG => {
            let (name, runtime, number_op) = match op {
                PLAN_BUILTIN_TO_FIXED => {
                    (cx.names.to_fixed(), RuntimeFunction::NumberPrototype_to_fixed, 0)
                }
                PLAN_BUILTIN_TO_FIXED_NOARG => {
                    (cx.names.to_fixed(), RuntimeFunction::NumberPrototype_to_fixed, 8)
                }
                PLAN_BUILTIN_TO_STRING => {
                    (cx.names.to_string(), RuntimeFunction::NumberPrototype_to_string, 2)
                }
                _ => (cx.names.to_string(), RuntimeFunction::NumberPrototype_to_string, 1),
            };
            if !receiver.is_number()
                || !plan_proto_method_intact(vm, cx, Intrinsic::NumberPrototype, name, runtime)
            {
                None
            } else {
                jit_number_op(vm, *receiver_handle, *arg0_handle, *arg1_handle, number_op)
            }
        }
        PLAN_BUILTIN_CHAR_CODE_AT | PLAN_BUILTIN_CHAR_AT | PLAN_BUILTIN_CHAR_AT_NOARG => {
            let is_char_at = op != PLAN_BUILTIN_CHAR_CODE_AT;
            let (name, runtime) = if is_char_at {
                (cx.names.char_at(), RuntimeFunction::StringPrototype_char_at)
            } else {
                (cx.names.char_code_at(), RuntimeFunction::StringPrototype_char_code_at)
            };
            if !receiver.is_string()
                || (op != PLAN_BUILTIN_CHAR_AT_NOARG && (!arg0.is_smi() || arg0.as_smi() < 0))
                || !plan_proto_method_intact(vm, cx, Intrinsic::StringPrototype, name, runtime)
            {
                None
            } else {
                let index = if op == PLAN_BUILTIN_CHAR_AT_NOARG {
                    0
                } else {
                    arg0.as_smi() as u32
                };
                let string = receiver.as_string();
                if index >= string.len() {
                    None
                } else {
                    let unit = if let Some(flat) = string.as_flat_if_available() {
                        Some(flat.code_unit_at(index))
                    } else if string.as_sliced_opt().is_some() {
                        Some(crate::runtime::string_value::string_code_unit_at(string, index))
                    } else {
                        None
                    };
                    unit.and_then(|unit| {
                        if !is_char_at {
                            Some(Value::smi(i32::from(unit)))
                        } else if let Some(cached) = vm
                            .jit
                            .string_units
                            .get(unit as usize)
                            .and_then(|slot| *slot)
                        {
                            Some(Value::from(cached.as_string()))
                        } else {
                            let mut cx = vm.cx();
                            let value = cx.single_char_value(unit).ok()?;
                            if (unit as usize) < vm.jit.string_units.len() {
                                vm.jit.string_units[unit as usize] =
                                    Some(value.as_string().as_flat());
                            }
                            Some(value)
                        }
                    })
                }
            }
        }
        PLAN_BUILTIN_MAP_GET | PLAN_BUILTIN_MAP_SET => {
            let (name, runtime, map_op) = if op == PLAN_BUILTIN_MAP_GET {
                (cx.names.get(), RuntimeFunction::MapPrototype_get, 0)
            } else {
                (cx.names.set_(), RuntimeFunction::MapPrototype_set, 3)
            };
            (plan_receiver_proto(cx, receiver, Intrinsic::MapPrototype, name)
                && plan_proto_method_intact(vm, cx, Intrinsic::MapPrototype, name, runtime))
            .then(|| jit_map_set_op(vm, *receiver_handle, *arg0_handle, *arg1_handle, map_op))
            .flatten()
        }
        PLAN_BUILTIN_SET_ADD => {
            (plan_receiver_proto(cx, receiver, Intrinsic::SetPrototype, cx.names.add())
                && plan_proto_method_intact(
                    vm,
                    cx,
                    Intrinsic::SetPrototype,
                    cx.names.add(),
                    RuntimeFunction::SetPrototype_add,
                ))
            .then(|| jit_map_set_op(vm, *receiver_handle, *arg0_handle, *arg1_handle, 6))
            .flatten()
        }
        PLAN_BUILTIN_HAS | PLAN_BUILTIN_DELETE => {
            // delete is non-idempotent under epoch re-execution,
            // so its key must not need flattening allocation.
            if op == PLAN_BUILTIN_DELETE
                && arg0.is_string()
                && arg0.as_string().as_flat_if_available().is_none()
            {
                None
            } else if receiver.is_object()
                && receiver.as_object().shape_ptr().kind() == HeapItemKind::MapObject
            {
                let (name, runtime, map_op) = if op == PLAN_BUILTIN_HAS {
                    (cx.names.has(), RuntimeFunction::MapPrototype_has, 1)
                } else {
                    (cx.names.delete(), RuntimeFunction::MapPrototype_delete, 2)
                };
                (plan_receiver_proto(cx, receiver, Intrinsic::MapPrototype, name)
                    && plan_proto_method_intact(vm, cx, Intrinsic::MapPrototype, name, runtime))
                .then(|| jit_map_set_op(vm, *receiver_handle, *arg0_handle, *arg1_handle, map_op))
                .flatten()
            } else if receiver.is_object()
                && receiver.as_object().shape_ptr().kind() == HeapItemKind::SetObject
            {
                let (name, runtime, set_op) = if op == PLAN_BUILTIN_HAS {
                    (cx.names.has(), RuntimeFunction::SetPrototype_has, 4)
                } else {
                    (cx.names.delete(), RuntimeFunction::SetPrototype_delete, 5)
                };
                (plan_receiver_proto(cx, receiver, Intrinsic::SetPrototype, name)
                    && plan_proto_method_intact(vm, cx, Intrinsic::SetPrototype, name, runtime))
                .then(|| jit_map_set_op(vm, *receiver_handle, *arg0_handle, *arg1_handle, set_op))
                .flatten()
            } else {
                None
            }
        }
        _ => None,
    };
    if let Some(roots) = rooted_state {
        for (i, value) in DRIVER_ROOTS.into_iter().zip(roots) {
            if let Some(value) = value {
                unsafe { *state.add(i) = value.as_raw_bits() };
            }
        }
    }
    if current_epoch(vm) != epoch {
        return u64::MAX;
    }
    match result {
        Some(value) => value.as_raw_bits(),
        None => 0,
    }
}

/// Fusion prepare: validate receiver/callback/species, allocate
/// the result array (map/filter), initialize driver state
/// [result/acc, length, index, expected_callback_fn, args...,
/// thisArg, flags, ..., result_index]. Returns 1 on success,
/// 0 on miss (no observable side effect; the generic builtin
/// then runs the whole method, including its species and
/// empty-reduce TypeError behavior).
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn fusion_prepare(
    method: super::super::jit::FusionMethod,
    vm: *mut VM,
    offset: u32,
    result: *mut JitHelperResult,
    state: *mut u64,
) -> u32 {
    use super::super::jit::FusionMethod;
    // Species checks / result allocation create handles; the result
    // array itself is rooted via driver state at refill/resume and
    // written to the dest slot on completion.
    let _scope = JitHelperHandleScope::new(unsafe { &*vm }.cx(), result);
    let vm = unsafe { &mut *vm };
    unsafe { &mut *result }.account_helper(vm);
    let Some((_dest, receiver_reg, argv_reg, argc, _after)) = fusion_site_operands(vm, offset)
    else {
        return 0;
    };
    if !(1..=2).contains(&argc) {
        return 0;
    }
    let receiver = fusion_read_reg(vm, receiver_reg);
    let callback = fusion_read_reg(vm, argv_reg);
    // argv[1] is thisArg, except reduce where it is the initial
    // accumulator and the callback this is always undefined.
    let this_arg = if argc >= 2 && !method.is_reduce() {
        fusion_read_reg(vm, argv_reg - 1)
    } else {
        Value::undefined()
    };
    let expected = unsafe { *state.add(3) } as usize;
    let flags = unsafe { *state.add(8) };
    let uses_this = flags & 1 != 0;
    let is_strict = flags & 2 != 0;
    if uses_this && !is_strict && !this_arg.is_object() {
        return 0;
    }
    let Some(callback_closure) = callback.as_opt::<ClosureObject>() else {
        return 0;
    };
    if callback_closure.function_ptr().as_ptr().addr() != expected {
        return 0;
    }
    if !receiver.is_object() {
        return 0;
    }
    let object = receiver.as_object();
    if !crate::runtime::array_object::is_fast_dense_array(object) {
        return 0;
    }
    let cx = vm.cx();
    if method.needs_species() && !fusion_default_species(cx, object) {
        return 0;
    }
    // StringMethod plan ops skip the method property lookup;
    // validate String.prototype identity here, once per fusion
    // call. No user code runs between prepare and the driver
    // loop (the callback plan is pure), so it cannot change
    // mid-loop. Any override/deletion misses to the generic
    // builtin, which observes it normally.
    let string_methods = (flags >> 2) as u32;
    if string_methods != 0 && !fusion_string_methods_intact(cx, string_methods) {
        return 0;
    }
    let length = object.array_properties_length();
    // The result array adopts the source elements kind: callback
    // results usually have the same numeric shape as the source, and
    // adopting up front avoids a transition scan over the preset
    // holes on the first store. A wider result still transitions
    // through the result-store helper.
    let source_kind = object
        .array_properties()
        .as_dense_opt()
        .map(|dense| dense.elements_kind())
        .unwrap_or(crate::runtime::array_properties::ElementsKind::Elements);
    // Root thisArg across result allocation and write it back
    // below: driver state[7] is not a GC root, so a collection
    // here would otherwise leave it stale. Receiver/callback
    // are re-read from caller frame slots by the driver.
    let this_arg_handle = this_arg.to_handle(cx);
    let epoch = current_epoch(vm);
    // Allocation may GC; receiver/callback/accumulator
    // are rooted in caller frame slots, result handles root
    // themselves.
    let (result_bits, index): (u64, i64) = match method {
        FusionMethod::Map => {
            let Ok(result_array) = array_create(cx, u64::from(length), None) else {
                return 0;
            };
            if let Some(mut dense) = result_array.as_object().array_properties().as_dense_opt() {
                dense.set_fresh_kind(source_kind);
            }
            (result_array.as_object().as_value().as_raw_bits(), 0)
        }
        FusionMethod::Filter => {
            let Ok(result_array) =
                crate::runtime::array_object::array_create_with_capacity(cx, length)
            else {
                return 0;
            };
            if let Some(mut dense) = result_array.as_object().array_properties().as_dense_opt() {
                dense.set_fresh_kind(source_kind);
            }
            (result_array.as_object().as_value().as_raw_bits(), 0)
        }
        FusionMethod::Reduce | FusionMethod::ReduceRight => {
            if argc >= 2 {
                let acc = fusion_read_reg(vm, argv_reg - 1);
                let index = if method.is_reverse() {
                    i64::from(length) - 1
                } else {
                    0
                };
                (acc.as_raw_bits(), index)
            } else {
                // No initial value: only fuse when the first
                // visited element is present, so the accumulator
                // search (holes, proto fill, empty TypeError)
                // stays with the generic builtin otherwise.
                if length == 0 {
                    return 0;
                }
                let first = if method.is_reverse() { length - 1 } else { 0 };
                let Some(dense) = object.array_properties().as_dense_opt() else {
                    return 0;
                };
                if first >= dense.len() {
                    return 0;
                }
                let acc = dense.get_unchecked(first);
                if acc.is_empty() {
                    return 0;
                }
                let index = if method.is_reverse() {
                    i64::from(first) - 1
                } else {
                    i64::from(first) + 1
                };
                (acc.as_raw_bits(), index)
            }
        }
        _ => (Value::undefined().as_raw_bits(), 0),
    };
    if current_epoch(vm) != epoch {
        // The driver embeds the callback address and patched shape
        // guards, and jumps to the successor when done. Nothing has
        // happened yet, so let the generic call run and exit.
        return 0;
    }
    unsafe {
        *state = result_bits;
        *state.add(1) = u64::from(length);
        *state.add(2) = index as u64;
        *state.add(7) = this_arg_handle.as_raw_bits();
        *state.add(11) = 0;
    }
    1
}

/// Fusion resume: continue the method from the materialized
/// state in Rust with full spec semantics (has/get/call/
/// create-data), starting at the state index. Used for holes,
/// source mutation, callback plan misses, and budget
/// exhaustion. Early-exit methods return as soon as the
/// predicate decides, without extra callback invocations.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn fusion_resume(
    method: super::super::jit::FusionMethod,
    vm: *mut VM,
    offset: u32,
    result: *mut JitHelperResult,
    state: *mut u64,
) -> u32 {
    use super::super::jit::{FusionMethod, JitNamedStoreResume};
    let _scope = JitHelperHandleScope::new(unsafe { &*vm }.cx(), result);
    let (dest_reg, receiver_reg, argv_reg, argc, after, activation, budget_exhausted) = {
        let vm = unsafe { &mut *vm };
        unsafe { &mut *result }.account_helper(vm);
        let Some(site) = fusion_site_operands(vm, offset) else {
            return super::super::jit::JitExitKind::PreflightMiss as u32;
        };
        let function = vm.stack_frame().closure().function_ptr();
        let activation = JitEffectActivation::capture(vm, function.bytecode().as_ptr());
        let budget_exhausted = unsafe { &*result }.helper_remaining == 0;
        (site.0, site.1, site.2, site.3, site.4, activation, budget_exhausted)
    };
    let completion = (|| -> EvalResult<usize> {
        let vm = unsafe { &mut *vm };
        let cx = vm.cx();
        let function = vm.stack_frame().closure().function_ptr();
        let bytes = function.bytecode();
        vm.publish_pc(unsafe { bytes.as_ptr().add(after) });
        let after_pc = unsafe { bytes.as_ptr().add(after) }.addr();
        // Root everything before any allocation or JS entry. The
        // result/accumulator lives only in driver stack state
        // until now.
        let src = fusion_read_reg(vm, receiver_reg).to_handle(cx);
        let callback = fusion_read_reg(vm, argv_reg).to_handle(cx);
        let this_arg = if argc >= 2 && !method.is_reduce() {
            fusion_read_reg(vm, argv_reg - 1).to_handle(cx)
        } else {
            cx.undefined()
        };
        let (result_bits, length, index, mut result_index) =
            unsafe { (*state, *state.add(1), *state.add(2) as i64, *state.add(11)) };
        let result_value = Value::from_raw_bits(result_bits).to_handle(cx);
        if !src.is_object() || !callback.is_object() {
            return Ok(after_pc);
        }
        let src = src.as_object();
        let callback = callback.as_object();
        vm.jit.effectful_depth += 1;
        let outcome = (|| -> EvalResult<Handle<Value>> {
            let mut accumulator = result_value;
            let mut index_key = PropertyKey::uninit().to_handle(cx);
            let mut i = index;
            loop {
                let in_range = if method.is_reverse() {
                    i >= 0
                } else {
                    i >= 0 && (i as u64) < length
                };
                if !in_range {
                    break;
                }
                let index_u = i as u64;
                index_key.replace(PropertyKey::from_u64(cx, index_u)?);
                // find/findIndex get holes as undefined; the
                // rest skip absent indices.
                let present = method.visits_holes() || has_property(cx, src, index_key)?;
                if present {
                    let value = crate::runtime::abstract_operations::get(cx, src, index_key)?;
                    let index_value = cx.number(index_u);
                    match method {
                        FusionMethod::Map => {
                            let mapped = call_object(
                                cx,
                                callback,
                                this_arg,
                                &[value, index_value, src.into()],
                            )?;
                            create_data_property_or_throw(
                                cx,
                                result_value.as_object(),
                                index_key,
                                mapped,
                            )?;
                        }
                        FusionMethod::Filter => {
                            let selected = call_object(
                                cx,
                                callback,
                                this_arg,
                                &[value, index_value, src.into()],
                            )?;
                            if crate::runtime::type_utilities::to_boolean(*selected) {
                                let mut result_key = index_key;
                                result_key.replace(PropertyKey::from_u64(cx, result_index)?);
                                create_data_property_or_throw(
                                    cx,
                                    result_value.as_object(),
                                    result_key,
                                    value,
                                )?;
                                result_index += 1;
                            }
                        }
                        FusionMethod::ForEach
                        | FusionMethod::Sort
                        | FusionMethod::MapForEach
                        | FusionMethod::SetForEach => {
                            call_object(cx, callback, this_arg, &[value, index_value, src.into()])?;
                        }
                        FusionMethod::Reduce | FusionMethod::ReduceRight => {
                            accumulator = call_object(
                                cx,
                                callback,
                                cx.undefined(),
                                &[accumulator, value, index_value, src.into()],
                            )?;
                        }
                        FusionMethod::Some
                        | FusionMethod::Every
                        | FusionMethod::Find
                        | FusionMethod::FindIndex => {
                            let test = call_object(
                                cx,
                                callback,
                                this_arg,
                                &[value, index_value, src.into()],
                            )?;
                            let truthy = crate::runtime::type_utilities::to_boolean(*test);
                            match (method, truthy) {
                                (FusionMethod::Some, true) => return Ok(cx.bool(true)),
                                (FusionMethod::Every, false) => return Ok(cx.bool(false)),
                                (FusionMethod::Find, true) => return Ok(value),
                                (FusionMethod::FindIndex, true) => return Ok(index_value),
                                _ => {}
                            }
                        }
                    }
                }
                i += if method.is_reverse() { -1 } else { 1 };
            }
            Ok(match method {
                FusionMethod::Map | FusionMethod::Filter => result_value,
                FusionMethod::Reduce | FusionMethod::ReduceRight => accumulator,
                FusionMethod::ForEach
                | FusionMethod::Find
                | FusionMethod::Sort
                | FusionMethod::MapForEach
                | FusionMethod::SetForEach => cx.undefined(),
                FusionMethod::Some => cx.bool(false),
                FusionMethod::Every => cx.bool(true),
                FusionMethod::FindIndex => cx.negative_one(),
            })
        })();
        vm.jit.effectful_depth -= 1;
        let final_value = outcome?;
        // Write the result into the dest slot (fresh fp: GC may
        // have moved the frame).
        let fp = vm.fp().cast::<u8>();
        unsafe {
            *(fp.offset(dest_reg * 8) as *mut Value) = *final_value;
        }
        Ok(after_pc)
    })();
    let vm = unsafe { &mut *vm };
    let result = unsafe { &mut *result };
    let resume = if budget_exhausted {
        JitNamedStoreResume::BudgetExhausted
    } else {
        JitNamedStoreResume::Eligible
    };
    let outcome = jit_finish_effect(
        vm,
        result,
        offset,
        JitEffectOrigin::Bytecode,
        resume,
        activation,
        Some(completion),
    );
    outcome.status()
}

/// Plan global load: read the callee function's own
/// GlobalProperty cache (the caller frame's caches are a
/// different function's). Returns value bits, or 0 to miss
/// (cache unfilled/accessor/unresolved: the whole call
/// re-executes generically and fills it). No allocation, so
/// the returned bits cannot go stale before the store.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_plan_load_global(
    _vm: *mut VM,
    function_addr: usize,
    cache_index: u32,
) -> u64 {
    super::super::p1::helper(29);
    let function = HeapPtr::<BytecodeFunction>::from_ptr(function_addr as *mut BytecodeFunction);
    let Some(caches) = function.caches_ptr() else {
        return 0;
    };
    if cache_index as usize >= caches.len() {
        return 0;
    }
    if let Cache::GlobalProperty(cache) = caches.get(cache_index as usize)
        && let GlobalPropertyCacheResult::Data(property) = cache.try_match_load()
    {
        return property.value().as_raw_bits();
    }
    0
}

/// Slots of the state of a fusion driver that hold values. Zero is not one.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
const DRIVER_ROOTS: [usize; 6] = [0, 3, 4, 5, 6, 7];

/// Recursive-plan budget refill: like the fusion refill, but
/// the native stack holds unrooted spill copies, so any
/// collection (GC stress, or an epoch change across the poll)
/// returns 0 and the pure plan miss-unwinds to re-execute the
/// whole call generically. Termination also returns 0: the
/// interpreter re-execution polls and throws. `state` is that of the
/// fusion driver around the plan, or null: it outlives the miss, so a
/// collection has to update it. Returns the new
/// remaining budget (> 0) or 0 to miss.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_recursive_refill(
    vm: *mut VM,
    offset: u32,
    result: *mut JitHelperResult,
    state: *mut u64,
) -> i32 {
    super::super::p1::helper(30);
    let _scope = JitHelperHandleScope::new(unsafe { &*vm }.cx(), result);
    let vm = unsafe { &mut *vm };
    let result = unsafe { &mut *result };
    let epoch = current_epoch(vm);
    let remaining = result.helper_remaining.min(result.segment.budget);
    let completed = result.segment.budget - remaining;
    vm.instructions_since_safepoint += u64::from(completed - result.accounted);
    result.accounted = completed;
    if vm.control.requires_poll() {
        let steps = vm.instructions_since_safepoint;
        if vm.safepoint(steps).is_err() {
            return 0;
        }
        vm.instructions_since_safepoint = 0;
    } else if vm.instructions_since_safepoint >= DEFAULT_SAFEPOINT_INTERVAL {
        vm.instructions_since_safepoint %= DEFAULT_SAFEPOINT_INTERVAL;
    }
    if vm.jit.gc_stress || vm.jit.direct_gc_stress {
        let cx = vm.cx();
        let function = vm.stack_frame().closure().function_ptr();
        vm.publish_pc(unsafe { function.bytecode().as_ptr().add(offset as usize) });
        let roots = (!state.is_null()).then(|| {
            DRIVER_ROOTS.map(|slot| {
                let bits = unsafe { *state.add(slot) };
                (bits != 0).then(|| Value::from_raw_bits(bits).to_handle(cx))
            })
        });
        crate::runtime::gc::Heap::run_gc(cx, crate::runtime::gc::GcType::Normal);
        for (slot, value) in DRIVER_ROOTS.into_iter().zip(roots.into_iter().flatten()) {
            if let Some(value) = value {
                unsafe { *state.add(slot) = value.as_raw_bits() };
            }
        }
        vm.jit.stats.gc_safepoints += 1;
        return 0;
    }
    if current_epoch(vm) != epoch {
        return 0;
    }
    let target = if vm.control.requires_poll() {
        (DEFAULT_SAFEPOINT_INTERVAL - 1) as u32
    } else {
        super::super::jit::BUDGET
    };
    if remaining >= target {
        return 0;
    }
    result.segment.budget += target - remaining;
    vm.jit.stats.fusion_budget_refills += 1;
    target as i32
}

/// Fusion budget refill safepoint: the driver loop exhausted its
/// segment budget charging an iteration. Account the work so far,
/// poll execution control (stop/deadline/dispatch budget), and
/// grant a fresh slice by growing the segment budget, so exit
/// accounting (completed = budget - remaining) stays exact and
/// the native loop continues instead of resuming in Rust.
///
/// Returns the new remaining budget (> 0), 0 to fall back to the
/// resume helper, or -kind on termination (error stored in the
/// result). The grant is capped so instructions_since_safepoint
/// stays below the poll interval when polling is required; the
/// poll itself consumes the exact instruction count since the
/// last safepoint. No JS runs and nothing allocates here, so the
/// driver state (result/accumulator, thisArg copies on the native
/// stack, not GC roots) stays valid and the code epoch cannot
/// change -- except under GC stress, where this safepoint runs
/// the collector like a budget exit would: state is rooted and
/// written back, then 0 resumes in Rust because the collection
/// invalidated the code cache and embedded identity guards.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_fusion_refill(
    vm: *mut VM,
    offset: u32,
    result: *mut JitHelperResult,
    state: *mut u64,
) -> i32 {
    super::super::p1::helper(31);
    // GC-stress rooting handles and a possible safepoint error: the
    // state bits are written back before returning, the error escapes.
    let _scope = JitHelperHandleScope::new(unsafe { &*vm }.cx(), result);
    let vm = unsafe { &mut *vm };
    let result = unsafe { &mut *result };
    // Manual accounting: account() assumes a poll-required control
    // cannot cross the interval inside a segment, but the control
    // may have been armed after segment entry.
    let remaining = result.helper_remaining.min(result.segment.budget);
    let completed = result.segment.budget - remaining;
    vm.instructions_since_safepoint += u64::from(completed - result.accounted);
    result.accounted = completed;
    if vm.control.requires_poll() {
        let steps = vm.instructions_since_safepoint;
        if let Err(error) = vm.safepoint(steps) {
            result.error = Some(error);
            result.instruction_offset = Some(offset);
            result.origin = JitEffectOrigin::Bytecode;
            return -(super::super::jit::JitExitKind::Terminated as i32);
        }
        vm.instructions_since_safepoint = 0;
    } else if vm.instructions_since_safepoint >= DEFAULT_SAFEPOINT_INTERVAL {
        vm.instructions_since_safepoint %= DEFAULT_SAFEPOINT_INTERVAL;
    }
    if vm.jit.gc_stress || vm.jit.direct_gc_stress {
        // Root the driver-stack state that no frame slot holds:
        // result/accumulator (state[0]) and the thisArg copy
        // (state[7]). Receiver/callback/argv are rooted in caller
        // frame slots and reloaded per iteration.
        let cx = vm.cx();
        let result_value = Value::from_raw_bits(unsafe { *state }).to_handle(cx);
        let this_arg = Value::from_raw_bits(unsafe { *state.add(7) }).to_handle(cx);
        let function = vm.stack_frame().closure().function_ptr();
        vm.publish_pc(unsafe { function.bytecode().as_ptr().add(offset as usize) });
        crate::runtime::gc::Heap::run_gc(cx, crate::runtime::gc::GcType::Normal);
        vm.jit.stats.gc_safepoints += 1;
        unsafe {
            *state = result_value.as_raw_bits();
            *state.add(7) = this_arg.as_raw_bits();
        }
        return 0;
    }
    let target = if vm.control.requires_poll() {
        (DEFAULT_SAFEPOINT_INTERVAL - 1) as u32
    } else {
        super::super::jit::BUDGET
    };
    if remaining >= target {
        return 0;
    }
    result.segment.budget += target - remaining;
    vm.jit.stats.fusion_budget_refills += 1;
    target as i32
}

macro_rules! fusion_helpers {
    ($prepare:ident, $resume:ident, $method:expr) => {
        #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
        pub(in crate::runtime::bytecode) unsafe extern "win64" fn $prepare(
            vm: *mut VM,
            offset: u32,
            result: *mut JitHelperResult,
            state: *mut u64,
        ) -> u32 {
            fusion_prepare($method, vm, offset, result, state)
        }
        #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
        pub(in crate::runtime::bytecode) unsafe extern "win64" fn $resume(
            vm: *mut VM,
            offset: u32,
            result: *mut JitHelperResult,
            state: *mut u64,
        ) -> u32 {
            fusion_resume($method, vm, offset, result, state)
        }
    };
}

fusion_helpers!(
    jit_fusion_prepare_map,
    jit_fusion_resume_map,
    super::super::jit::FusionMethod::Map
);
fusion_helpers!(
    jit_fusion_prepare_filter,
    jit_fusion_resume_filter,
    super::super::jit::FusionMethod::Filter
);
fusion_helpers!(
    jit_fusion_prepare_for_each,
    jit_fusion_resume_for_each,
    super::super::jit::FusionMethod::ForEach
);
fusion_helpers!(
    jit_fusion_prepare_reduce,
    jit_fusion_resume_reduce,
    super::super::jit::FusionMethod::Reduce
);
fusion_helpers!(
    jit_fusion_prepare_reduce_right,
    jit_fusion_resume_reduce_right,
    super::super::jit::FusionMethod::ReduceRight
);
fusion_helpers!(
    jit_fusion_prepare_some,
    jit_fusion_resume_some,
    super::super::jit::FusionMethod::Some
);
fusion_helpers!(
    jit_fusion_prepare_every,
    jit_fusion_resume_every,
    super::super::jit::FusionMethod::Every
);
fusion_helpers!(
    jit_fusion_prepare_find,
    jit_fusion_resume_find,
    super::super::jit::FusionMethod::Find
);
fusion_helpers!(
    jit_fusion_prepare_find_index,
    jit_fusion_resume_find_index,
    super::super::jit::FusionMethod::FindIndex
);

/// Callback fusion Phase 3: Array.prototype.sort with a leaf
/// comparator. The merge driver lives here in Rust (same split /
/// merge comparison sequence as the builtin's naive merge sort,
/// one scratch buffer instead of per-recursion Vecs); each
/// comparison first tries the compiled comparator stub (pure
/// InlinePlan expansion, arg-prop shape guards patched on miss)
/// and falls back to call_object for that comparison on a stub
/// miss. Values are gathered before sorting and written back
/// after, exactly like the builtin, so comparator mutation /
/// exceptions observe the same array state. Returns 0 on miss
/// before any observable side effect (generic builtin runs),
/// otherwise an effect-exit status like fusion resume.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_fusion_sort(
    vm: *mut VM,
    offset: u32,
    result: *mut JitHelperResult,
    state: *mut u64,
) -> u32 {
    super::super::p1::helper(32);
    use std::cmp::Ordering;

    use super::super::jit::{FusionMethod, JitNamedStoreResume};
    // Per-element gather handles plus comparator fallback / writeback
    // handles: all consumed (written back / dest slot) before return.
    let _scope = JitHelperHandleScope::new(unsafe { &*vm }.cx(), result);
    let (dest_reg, receiver_reg, argv_reg, argc, after, activation, budget_exhausted, plan) = {
        let vm = unsafe { &mut *vm };
        unsafe { &mut *result }.account_helper(vm);
        let Some(site) = fusion_site_operands(vm, offset) else {
            return 0;
        };
        if site.3 != 1 {
            return 0;
        }
        let function = vm.stack_frame().closure().function_ptr();
        let base = function.bytecode().as_ptr().addr();
        let Some(plan) = vm
            .jit
            .fusion_sites
            .get(&(base, offset as usize))
            .filter(|site| site.method == FusionMethod::Sort && site.mature)
            .and_then(|site| site.plan.clone())
        else {
            return 0;
        };
        if plan.stub.is_none() {
            return 0;
        }
        let activation = JitEffectActivation::capture(vm, function.bytecode().as_ptr());
        let budget_exhausted = unsafe { &*result }.helper_remaining == 0;
        (site.0, site.1, site.2, site.3, site.4, activation, budget_exhausted, plan)
    };
    let _ = argc;
    // Validate before any side effect; miss -> generic builtin
    // (which reproduces TypeError / coercion semantics).
    let (receiver, callback) = {
        let vm = unsafe { &mut *vm };
        let receiver = fusion_read_reg(vm, receiver_reg);
        let callback = fusion_read_reg(vm, argv_reg);
        let expected = unsafe { *state.add(3) } as usize;
        let Some(callback_closure) = callback.as_opt::<ClosureObject>() else {
            return 0;
        };
        if callback_closure.function_ptr().as_ptr().addr() != expected
            || expected != plan.callback.function
            || !receiver.is_object()
            || !crate::runtime::array_object::is_fast_dense_array(receiver.as_object())
        {
            return 0;
        }
        (receiver, callback)
    };
    let completion = (|| -> EvalResult<usize> {
        let vm = unsafe { &mut *vm };
        let cx = vm.cx();
        let function = vm.stack_frame().closure().function_ptr();
        let bytes = function.bytecode();
        vm.publish_pc(unsafe { bytes.as_ptr().add(after) });
        let after_pc = unsafe { bytes.as_ptr().add(after) }.addr();
        let receiver = receiver.to_handle(cx);
        let callback = callback.to_handle(cx);
        let object = receiver.as_object();
        let length = object.array_properties_length();
        // Gather non-hole values (undefined kept; compare puts
        // it last), mirroring SortIndexedProperties.
        let mut values: Vec<Handle<Value>> = Vec::new();
        {
            let Some(dense) = object.array_properties().as_dense_opt() else {
                return Ok(after_pc);
            };
            values.reserve(dense.len() as usize);
            for index in 0..dense.len() {
                let value = dense.get_unchecked(index);
                if !value.is_empty() {
                    values.push(value.to_handle(cx));
                }
            }
        }
        let stub = plan.stub.clone().expect("checked above");
        let stub_fn: unsafe extern "win64" fn(u64, u64, u64, *mut u64) -> u32 =
            unsafe { std::mem::transmute(stub.stub_entry()) };
        let epoch = current_epoch(vm);
        let mut stub_enabled = true;
        let mut comparisons: u64 = 0;
        vm.jit.effectful_depth += 1;
        let outcome = (|| -> EvalResult<()> {
            type Compare<'a> = dyn FnMut(&mut VM, Context, Handle<Value>, Handle<Value>) -> EvalResult<Ordering>
                + 'a;

            // Recursive merge sort with the builtin's split
            // (len/2) and merge order, one scratch buffer.
            fn merge_sort(
                vm: &mut VM,
                cx: Context,
                values: &mut [Handle<Value>],
                scratch: &mut [Handle<Value>],
                compare: &mut Compare,
            ) -> EvalResult<()> {
                let len = values.len();
                if len <= 1 {
                    return Ok(());
                }
                let mid = len / 2;
                let (left, right) = values.split_at_mut(mid);
                let (scratch_left, scratch_right) = scratch.split_at_mut(mid);
                merge_sort(vm, cx, left, scratch_left, compare)?;
                merge_sort(vm, cx, right, scratch_right, compare)?;
                // Merge values[..] into scratch[..], then copy back.
                let mut i = 0;
                let mut j = mid;
                let mut k = 0;
                while i < mid && j < len {
                    let ordering = compare(vm, cx, values[i], values[j])?;
                    if ordering.is_gt() {
                        scratch[k] = values[j];
                        j += 1;
                    } else {
                        scratch[k] = values[i];
                        i += 1;
                    }
                    k += 1;
                }
                while i < mid {
                    scratch[k] = values[i];
                    i += 1;
                    k += 1;
                }
                while j < len {
                    scratch[k] = values[j];
                    j += 1;
                    k += 1;
                }
                values.copy_from_slice(&scratch[..len]);
                Ok(())
            }
            let mut scratch: Vec<Handle<Value>> = vec![cx.undefined(); values.len()];
            let mut compare = |vm: &mut VM,
                               cx: Context,
                               a: Handle<Value>,
                               b: Handle<Value>|
             -> EvalResult<Ordering> {
                if a.is_undefined() && b.is_undefined() {
                    return Ok(Ordering::Equal);
                } else if a.is_undefined() {
                    return Ok(Ordering::Greater);
                } else if b.is_undefined() {
                    return Ok(Ordering::Less);
                }
                comparisons += 1;
                if comparisons.is_multiple_of(4096) {
                    vm.instructions_since_safepoint += 4096 * 8;
                    if vm.control.requires_poll() {
                        let steps = vm.instructions_since_safepoint;
                        vm.safepoint(steps)?;
                        vm.instructions_since_safepoint = 0;
                    }
                    if vm.jit.gc_stress || vm.jit.direct_gc_stress {
                        crate::runtime::gc::Heap::run_gc(cx, crate::runtime::gc::GcType::Normal);
                        vm.jit.stats.gc_safepoints += 1;
                        // Collection invalidated code/plans and
                        // patched shape guards; finish generically.
                        stub_enabled = false;
                    }
                }
                let mut result_value: Option<Handle<Value>> = None;
                if stub_enabled {
                    let mut out: u64 = 0;
                    let hit = unsafe {
                        stub_fn(callback.as_raw_bits(), a.as_raw_bits(), b.as_raw_bits(), &mut out)
                    };
                    if hit != 0 {
                        result_value = Some(Value::from_raw_bits(out).to_handle(cx));
                    } else if current_epoch(vm) == epoch {
                        // Patch arg-prop shape guards from the
                        // operands and retry once.
                        for (prop, &name_bits) in plan.callback.arg_prop_names.iter().enumerate() {
                            for operand in [a, b] {
                                if !operand.is_object() {
                                    continue;
                                }
                                let operand_object = operand.as_object();
                                let shape = operand_object.shape_ptr();
                                if shape.is_map_mode()
                                    || shape.is_prototype_object()
                                    || shape.has_lazy_properties()
                                {
                                    continue;
                                }
                                let key =
                                    PropertyKey::from_raw_value(Value::from_raw_bits(name_bits));
                                let Some(def) = shape.lookup_own_property(key) else {
                                    continue;
                                };
                                if def.attributes.is_accessor() {
                                    continue;
                                }
                                let disp = match ObjectValue::cached_location(def.location) {
                                    CachedPropertyLocation::Inline { byte_offset } => {
                                        i32::from(byte_offset)
                                    }
                                    CachedPropertyLocation::External { byte_offset } => {
                                        -8 - i32::from(byte_offset)
                                    }
                                };
                                stub.patch_guard_key((prop + 1) << 32, shape.as_ptr().addr(), disp);
                                break;
                            }
                        }
                        let hit = unsafe {
                            stub_fn(
                                callback.as_raw_bits(),
                                a.as_raw_bits(),
                                b.as_raw_bits(),
                                &mut out,
                            )
                        };
                        if hit != 0 {
                            result_value = Some(Value::from_raw_bits(out).to_handle(cx));
                        }
                    }
                }
                let result_value = match result_value {
                    Some(value) => value,
                    None => {
                        let value = call_object(cx, callback.as_object(), cx.undefined(), &[a, b])?;
                        if current_epoch(vm) != epoch {
                            stub_enabled = false;
                        }
                        value
                    }
                };
                if result_value.is_nan() {
                    return Ok(Ordering::Equal);
                }
                let number = if result_value.is_number() {
                    result_value.as_number()
                } else {
                    let converted = to_number(cx, result_value)?;
                    if current_epoch(vm) != epoch {
                        stub_enabled = false;
                    }
                    converted.as_number()
                };
                Ok(if number == 0.0 || number.is_nan() {
                    Ordering::Equal
                } else if number < 0.0 {
                    Ordering::Less
                } else {
                    Ordering::Greater
                })
            };
            merge_sort(vm, cx, &mut values, &mut scratch, &mut compare)?;
            // Write back like the builtin: set sorted values,
            // delete the hole tail. Fast path only when the
            // receiver is still the same fast dense array with
            // the snapshot length; otherwise generic set/delete
            // reproduces mutation-during-comparator semantics.
            let object = receiver.as_object();
            if crate::runtime::array_object::is_fast_dense_array(*object)
                && object.array_properties_length() == length
            {
                if let Some(mut dense) = object.array_properties().as_dense_opt() {
                    for (index, value) in values.iter().enumerate() {
                        dense.set_unchecked(index as u32, **value);
                    }
                    for index in values.len()..length as usize {
                        dense.set_unchecked(index as u32, Value::empty());
                    }
                    return Ok(());
                }
            }
            let mut index_key = PropertyKey::uninit().to_handle(cx);
            for (index, value) in values.iter().enumerate() {
                index_key.replace(PropertyKey::from_u64(cx, index as u64)?);
                set(cx, object, index_key, *value, true)?;
            }
            for index in values.len() as u64..u64::from(length) {
                index_key.replace(PropertyKey::from_u64(cx, index)?);
                crate::runtime::abstract_operations::delete_property_or_throw(
                    cx, object, index_key,
                )?;
            }
            Ok(())
        })();
        vm.jit.effectful_depth -= 1;
        outcome?;
        let fp = vm.fp().cast::<u8>();
        unsafe {
            *(fp.offset(dest_reg * 8) as *mut Value) = *receiver;
        }
        Ok(after_pc)
    })();
    let vm = unsafe { &mut *vm };
    let result = unsafe { &mut *result };
    let resume = if budget_exhausted {
        JitNamedStoreResume::BudgetExhausted
    } else {
        JitNamedStoreResume::Eligible
    };
    jit_finish_effect(
        vm,
        result,
        offset,
        JitEffectOrigin::Bytecode,
        resume,
        activation,
        Some(completion),
    )
    .status()
}

/// Callback fusion: Map/Set.prototype.forEach with a leaf
/// callback. The iteration driver lives here in Rust, mirroring
/// the builtin exactly (GcSafeEntriesIter: entries added during
/// iteration are visited, deleted-before-visit entries are
/// skipped, resize tombstones are followed); each entry first
/// tries the compiled callback stub (InlinePlan expansion,
/// scope-store allowed, arg-prop shape guards patched on miss)
/// and falls back to call_object for that one entry on a stub
/// miss. Returns 0 on miss before any observable side effect
/// (generic builtin runs, reproducing brand/callable TypeErrors
/// and sloppy this-boxing), otherwise an effect-exit status
/// like fusion sort.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_fusion_map_set_for_each(
    vm: *mut VM,
    offset: u32,
    result: *mut JitHelperResult,
    state: *mut u64,
) -> u32 {
    super::super::p1::helper(33);
    use super::super::jit::{FusionMethod, JitNamedStoreResume};
    use crate::runtime::intrinsics::{map_object::MapObject, set_object::SetObject};
    // Entry key/value handles plus callback fallback handles: all
    // consumed before return (dest slot gets undefined).
    let _scope = JitHelperHandleScope::new(unsafe { &*vm }.cx(), result);
    let (dest_reg, receiver_reg, argv_reg, argc, after, activation, budget_exhausted, plan) = {
        let vm = unsafe { &mut *vm };
        unsafe { &mut *result }.account_helper(vm);
        let Some(site) = fusion_site_operands(vm, offset) else {
            return 0;
        };
        if !(1..=2).contains(&site.3) {
            return 0;
        }
        let function = vm.stack_frame().closure().function_ptr();
        let base = function.bytecode().as_ptr().addr();
        let Some(plan) = vm
            .jit
            .fusion_sites
            .get(&(base, offset as usize))
            .filter(|site| {
                matches!(site.method, FusionMethod::MapForEach | FusionMethod::SetForEach)
                    && site.mature
            })
            .and_then(|site| site.plan.clone())
        else {
            return 0;
        };
        if plan.stub.is_none() {
            return 0;
        }
        let activation = JitEffectActivation::capture(vm, function.bytecode().as_ptr());
        let budget_exhausted = unsafe { &*result }.helper_remaining == 0;
        (site.0, site.1, site.2, site.3, site.4, activation, budget_exhausted, plan)
    };
    // Validate before any side effect; miss -> generic builtin.
    let (receiver, callback, this_arg) = {
        let vm = unsafe { &mut *vm };
        let receiver = fusion_read_reg(vm, receiver_reg);
        let callback = fusion_read_reg(vm, argv_reg);
        let this_arg = if argc >= 2 {
            fusion_read_reg(vm, argv_reg - 1)
        } else {
            Value::undefined()
        };
        let expected = unsafe { *state.add(3) } as usize;
        let Some(callback_closure) = callback.as_opt::<ClosureObject>() else {
            return 0;
        };
        if callback_closure.function_ptr().as_ptr().addr() != expected
            || expected != plan.callback.function
            || !receiver.is_object()
        {
            return 0;
        }
        let kind = receiver.as_object().shape_ptr().kind();
        let kind_ok = match plan.method {
            FusionMethod::MapForEach => kind == HeapItemKind::MapObject,
            _ => kind == HeapItemKind::SetObject,
        };
        if !kind_ok {
            return 0;
        }
        // Sloppy this-boxing (primitive/null/undefined thisArg)
        // is not reproduced by the stub; generic handles it.
        if plan.callback.uses_this && !plan.callback.is_strict && !this_arg.is_object() {
            return 0;
        }
        (receiver, callback, this_arg)
    };
    let completion = (|| -> EvalResult<usize> {
        let vm = unsafe { &mut *vm };
        let cx = vm.cx();
        let function = vm.stack_frame().closure().function_ptr();
        let bytes = function.bytecode();
        vm.publish_pc(unsafe { bytes.as_ptr().add(after) });
        let after_pc = unsafe { bytes.as_ptr().add(after) }.addr();
        let receiver = receiver.to_handle(cx);
        let callback = callback.to_handle(cx);
        let this_arg = this_arg.to_handle(cx);
        let stub = plan.stub.clone().expect("checked above");
        let stub_fn: unsafe extern "win64" fn(u64, *const u64, u64, *mut u64) -> u32 =
            unsafe { std::mem::transmute(stub.stub_entry()) };
        let epoch = current_epoch(vm);
        let mut stub_enabled = true;
        let mut entries: u64 = 0;
        // Share key/value handles during iteration, like the
        // builtin. The iterator itself is GC-safe and follows
        // resize tombstones, so callback mutation (add/delete/
        // clear, via a stub-miss call_object) observes exactly
        // the builtin's visitation rules.
        let mut key_handle = Handle::<Value>::empty(cx);
        let mut value_handle = Handle::<Value>::empty(cx);
        vm.jit.effectful_depth += 1;
        let outcome = (|| -> EvalResult<()> {
            let mut visit = |vm: &mut VM,
                             value: Handle<Value>,
                             key: Handle<Value>|
             -> EvalResult<()> {
                entries += 1;
                if entries.is_multiple_of(4096) {
                    vm.instructions_since_safepoint += 4096 * 8;
                    if vm.control.requires_poll() {
                        let steps = vm.instructions_since_safepoint;
                        vm.safepoint(steps)?;
                        vm.instructions_since_safepoint = 0;
                    }
                    if vm.jit.gc_stress || vm.jit.direct_gc_stress {
                        crate::runtime::gc::Heap::run_gc(cx, crate::runtime::gc::GcType::Normal);
                        vm.jit.stats.gc_safepoints += 1;
                        // Collection invalidated code/plans and
                        // patched shape guards; finish generically.
                        stub_enabled = false;
                    }
                }
                if stub_enabled {
                    let args = [
                        value.as_raw_bits(),
                        key.as_raw_bits(),
                        receiver.as_raw_bits(),
                    ];
                    let mut out: u64 = 0;
                    let hit = unsafe {
                        stub_fn(
                            callback.as_raw_bits(),
                            args.as_ptr(),
                            this_arg.as_raw_bits(),
                            &mut out,
                        )
                    };
                    if hit != 0 {
                        return Ok(());
                    }
                    if current_epoch(vm) == epoch && !plan.callback.arg_prop_names.is_empty() {
                        // Patch arg-prop shape guards from the
                        // operands and retry once.
                        for (prop, &name_bits) in plan.callback.arg_prop_names.iter().enumerate() {
                            for operand in [value, key, receiver] {
                                if !operand.is_object() {
                                    continue;
                                }
                                let operand_object = operand.as_object();
                                let shape = operand_object.shape_ptr();
                                if shape.is_map_mode() || shape.is_prototype_object() {
                                    continue;
                                }
                                let key_prop =
                                    PropertyKey::from_raw_value(Value::from_raw_bits(name_bits));
                                let Some(def) = shape.lookup_own_property(key_prop) else {
                                    continue;
                                };
                                if def.attributes.is_accessor() {
                                    continue;
                                }
                                let CachedPropertyLocation::Inline { byte_offset } =
                                    ObjectValue::cached_location(def.location)
                                else {
                                    continue;
                                };
                                stub.patch_guard_key(
                                    (prop + 1) << 32,
                                    shape.as_ptr().addr(),
                                    i32::from(byte_offset),
                                );
                                break;
                            }
                        }
                        let args = [
                            value.as_raw_bits(),
                            key.as_raw_bits(),
                            receiver.as_raw_bits(),
                        ];
                        let hit = unsafe {
                            stub_fn(
                                callback.as_raw_bits(),
                                args.as_ptr(),
                                this_arg.as_raw_bits(),
                                &mut out,
                            )
                        };
                        if hit != 0 {
                            return Ok(());
                        }
                    }
                }
                call_object(cx, callback.as_object(), this_arg, &[value, key, receiver])?;
                if current_epoch(vm) != epoch {
                    stub_enabled = false;
                }
                Ok(())
            };
            match plan.method {
                FusionMethod::MapForEach => {
                    let map = receiver.as_object().cast::<MapObject>();
                    for (key, value) in map.map_data_inner().iter_gc_safe() {
                        key_handle.replace(key.into());
                        value_handle.replace(value);
                        visit(vm, value_handle, key_handle)?;
                    }
                }
                _ => {
                    let set = receiver.as_object().cast::<SetObject>();
                    for (value, _) in set.set_data_inner().iter_gc_safe() {
                        value_handle.replace(value.into());
                        visit(vm, value_handle, value_handle)?;
                    }
                }
            }
            Ok(())
        })();
        vm.jit.effectful_depth -= 1;
        outcome?;
        let fp = vm.fp().cast::<u8>();
        unsafe {
            *(fp.offset(dest_reg * 8) as *mut Value) = Value::undefined();
        }
        Ok(after_pc)
    })();
    let vm = unsafe { &mut *vm };
    let result = unsafe { &mut *result };
    let resume = if budget_exhausted {
        JitNamedStoreResume::BudgetExhausted
    } else {
        JitNamedStoreResume::Eligible
    };
    jit_finish_effect(
        vm,
        result,
        offset,
        JitEffectOrigin::Bytecode,
        resume,
        activation,
        Some(completion),
    )
    .status()
}

/// Pick a way in the 2-way chain group for (caller, offset).
/// Returns None when the site is already filled for this callee,
/// tombstoned, or has no usable way; tombstones a site that
/// turns out to have more than two callees (or a second callee
/// whose other way is taken by a colliding site), because
/// chaining one callee of a polymorphic site makes the caller
/// segment complete enough bytecodes to avoid short-exit
/// cooldown, so it re-enters natively every iteration only to
/// exit at the next polymorphic miss (measured 7x slower than
/// the helper path). A tombstone has function 0, so generated
/// code always misses and fill keeps it while fresh. The way
/// index is recorded in meta bit 59 at fill so generated code
/// can restore the exact slot in chain_last_slot.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_pick_chain_slot(
    vm: &mut VM,
    caller_code_id: u64,
    offset: u32,
    key: u64,
    function_addr: usize,
) -> Option<usize> {
    use super::jit_state::CallEntry;
    let group = super::jit_state::call_slot(caller_code_id, offset as usize) & !1;
    let epoch = current_epoch(vm);
    let fresh = |slot: usize| {
        let entry = &vm.jit.call_table[slot];
        entry.key != 0 && entry.epoch == epoch
    };
    let mut same_key_other = [usize::MAX; 2];
    let mut same_key_other_len = 0;
    let mut candidate = usize::MAX;
    for slot in [group, group + 1] {
        if !fresh(slot) {
            if candidate == usize::MAX {
                candidate = slot;
            }
            continue;
        }
        let entry = &vm.jit.call_table[slot];
        if entry.key != key {
            continue; // slot collision with another site
        }
        if entry.function == 0 {
            return None; // tombstone
        }
        if entry.function == function_addr {
            return None; // already filled
        }
        same_key_other[same_key_other_len] = slot;
        same_key_other_len += 1;
    }
    if same_key_other_len == 2 || (same_key_other_len == 1 && candidate == usize::MAX) {
        for slot in same_key_other.into_iter().take(same_key_other_len) {
            vm.jit.retire_call_entry(slot);
            vm.jit.call_table[slot] = CallEntry { key, epoch, ..CallEntry::default() };
        }
        vm.jit.backoff_stats.chain_clears += 1;
        return None;
    }
    if candidate == usize::MAX {
        None
    } else {
        Some(candidate)
    }
}

/// Fill the chain-construct entry for a Construct site whose
/// nested dispatch just completed (round E2). Admits only base
/// constructors (ordinary functions and base classes) whose
/// new.target is the constructor closure itself and whose
/// receiver shape is already in the caller's ConstructCache --
/// the interpreter filled it during this very construct, so the
/// cached receiver shape, prototype, and prototype location are
/// exact, and generated code re-guards closure shape + prototype
/// value before bump-allocating the receiver inline. Anything
/// else (derived constructors, subclass new.target, builtin or
/// proxy constructors, map-mode receiver shapes, a dest register
/// aliasing the function/new_target registers whose values the
/// fill re-reads after execution) keeps the helper path. No
/// allocation happens here, so the raw pointers read from the
/// frame stay valid; the entry's raw addresses are cleared with
/// the whole call table on every GC repair/invalidate.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_fill_construct_entry<W: Width>(
    vm: &mut VM,
    offset: u32,
    caller_code_id: u64,
    operands: *const u8,
) {
    use super::jit_state::CallEntry;
    if vm.jit.stats_enabled
        || vm.jit.direct_link
        || !super::super::jit::chain_enabled()
        || caller_code_id >= 0xff_ffff
    {
        return;
    }
    // A guard miss may be only the allocation region running
    // full or going stale at a collection, with a fresh entry
    // already installed: re-carve before the keep/tombstone
    // checks below return, or the guard would miss forever
    // (the entry exists, so no later fill ever reserves).
    jit_maybe_reserve_alloc_region(vm, 256);
    let instr = unsafe { operands.cast::<ConstructInstruction<W>>().read_unaligned() };
    if instr.argc().value().to_usize() > 64
        || instr.dest().value().to_isize() == instr.function().value().to_isize()
        || instr.dest().value().to_isize() == instr.new_target().value().to_isize()
    {
        return;
    }
    let function_value = vm.read_register(instr.function());
    let new_target_value = vm.read_register(instr.new_target());
    if function_value.as_raw_bits() != new_target_value.as_raw_bits() {
        return;
    }
    let Some(closure) = function_value.as_opt::<ClosureObject>() else {
        return;
    };
    let function = closure.function_ptr();
    if !function.is_base_constructor()
        || function.is_generator()
        || function.is_async()
        || function.runtime_function_id().is_some()
    {
        return;
    }
    let num_registers = function.num_registers();
    let num_parameters = function.num_parameters();
    if num_registers > 4096 || num_parameters > 4096 {
        return;
    }
    // The receiver layout the interpreter just used, from the
    // caller's construct cache; try_match revalidates the
    // closure shape and prototype value against this closure.
    let Cache::Construct(cache) = vm.get_cache(instr.cache_index()) else {
        return;
    };
    let Some(receiver_shape) = cache.try_match(closure.as_object()) else {
        return;
    };
    let inline_capacity = receiver_shape.inline_properties_capacity();
    let receiver_size = receiver_shape.object_byte_size();
    if receiver_shape.kind() != HeapItemKind::OrdinaryObject
        || receiver_shape.is_map_mode()
        || inline_capacity > 32
        || receiver_size > 512
        || receiver_shape.inline_properties_offset() as usize
            != crate::runtime::object_value::OBJECT_INLINE_PROPERTIES_OFFSET
    {
        return;
    }
    let (proto_offset, proto_external) = match cache.proto_location() {
        CachedPropertyLocation::Inline { byte_offset } => (byte_offset, false),
        CachedPropertyLocation::External { byte_offset } => (byte_offset, true),
    };
    let base = function.bytecode().as_ptr().addr();
    let Some((code, target, callee_code_id, cooling)) = vm.jit.code.function_entry_pin(base) else {
        return;
    };
    if cooling || callee_code_id > u64::from(u32::MAX) {
        return;
    }
    let key = (caller_code_id << 32) | u64::from(offset);
    let Some(slot) = jit_pick_chain_slot(vm, caller_code_id, offset, key, function.as_ptr().addr())
    else {
        return;
    };
    let meta = callee_code_id
        | (u64::from(num_registers) << 32)
        | (u64::from(num_parameters) << 45)
        | (u64::from(function.is_strict()) << 58)
        | (((slot & 1) as u64) << 59);
    let new_target_local = function
        .new_target_index()
        .map_or(0, |index| u64::from(index) + 1);
    let construct_meta = (receiver_size as u64)
        | (u64::from(inline_capacity) << 16)
        | (u64::from(proto_external) << 25)
        | (u64::from(proto_offset) << 32)
        | (new_target_local << 48);
    vm.jit.retire_call_entry(slot);
    vm.jit.call_table[slot] = CallEntry {
        key,
        function: function.as_ptr().addr(),
        target: target.addr(),
        receiver_bits: 0,
        epoch: current_epoch(vm),
        bytecode_base: base,
        meta,
        code: Some(code),
        receiver_shape: receiver_shape.as_ptr().addr(),
        proto_bits: cache.proto().as_value().as_raw_bits(),
        ctor_shape: closure.as_object().shape_ptr().as_ptr().addr(),
        construct_meta,
    };
    vm.jit.backoff_stats.chain_fills += 1;
    // The nested dispatch may have collected and staled the
    // allocation region the inline receiver bump needs.
    jit_maybe_reserve_alloc_region(vm, 256);
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn record_call_operands(
    vm: &mut VM,
    offset: u32,
    code_id: u64,
    decoded: &super::super::instruction::DecodeInfo,
    operands: *const u8,
) {
    use super::super::width::WidthEnum;
    fn record_decoded<W: Width>(
        vm: &mut VM,
        offset: u32,
        code_id: u64,
        instr: &impl GenericCallInstruction<W>,
    ) {
        let callee = vm.read_register(instr.function());
        let receiver = instr.receiver().map(|reg| vm.read_register(reg));
        let args_rev = match instr.args() {
            GenericCallArgs::Stack { argv, argc } if argc.value().to_usize() <= 8 => {
                if argc.value().to_usize() == 0 {
                    &[][..]
                } else {
                    vm.get_args_rev_slice(argv, argc)
                }
            }
            _ => return,
        };
        let mut args = [Value::undefined(); 8];
        for (index, arg) in args_rev.iter().rev().enumerate() {
            args[index] = *arg;
        }
        record_inline_site(vm, offset, code_id, callee, receiver, &args[..args_rev.len()]);
    }
    unsafe {
        match (decoded.width, decoded.opcode) {
            (WidthEnum::Narrow, OpCode::Call) => record_decoded(
                vm,
                offset,
                code_id,
                &operands.cast::<CallInstruction<Narrow>>().read_unaligned(),
            ),
            (WidthEnum::Wide, OpCode::Call) => record_decoded(
                vm,
                offset,
                code_id,
                &operands.cast::<CallInstruction<Wide>>().read_unaligned(),
            ),
            (WidthEnum::ExtraWide, OpCode::Call) => record_decoded(
                vm,
                offset,
                code_id,
                &operands
                    .cast::<CallInstruction<ExtraWide>>()
                    .read_unaligned(),
            ),
            (WidthEnum::Narrow, OpCode::CallWithReceiver) => record_decoded(
                vm,
                offset,
                code_id,
                &operands
                    .cast::<CallWithReceiverInstruction<Narrow>>()
                    .read_unaligned(),
            ),
            (WidthEnum::Wide, OpCode::CallWithReceiver) => record_decoded(
                vm,
                offset,
                code_id,
                &operands
                    .cast::<CallWithReceiverInstruction<Wide>>()
                    .read_unaligned(),
            ),
            (WidthEnum::ExtraWide, OpCode::CallWithReceiver) => record_decoded(
                vm,
                offset,
                code_id,
                &operands
                    .cast::<CallWithReceiverInstruction<ExtraWide>>()
                    .read_unaligned(),
            ),
            _ => {}
        }
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_call_bytecode(
    vm: *mut VM,
    offset: u32,
    result: *mut JitHelperResult,
    resume: super::super::jit::JitNamedStoreResume,
) -> u32 {
    super::super::p1::helper(34);
    use super::super::{
        instruction::decode_width_and_opcode_at_index, jit::JitExitKind, width::WidthEnum,
    };
    let vm_ref = unsafe { &mut *vm };
    let _scope = JitHelperHandleScope::new(vm_ref.cx(), result);
    if (vm_ref.jit.effectful_depth != 0 && !super::super::jit::chain_enabled())
        || vm_ref.nested_dispatch_depth + 1 >= vm_ref.cx().options.stack.max_dispatch_depth as usize
    {
        return JitExitKind::PreflightMiss as u32;
    }
    let function = vm_ref.stack_frame().closure().function_ptr();
    let bytes = function.bytecode();
    let decoded = decode_width_and_opcode_at_index(bytes, offset as usize);
    let operands = unsafe { bytes.as_ptr().add(decoded.opcode_index + 1) };
    let activation = JitEffectActivation::capture(vm_ref, bytes.as_ptr());
    unsafe { &mut *result }.account_helper(vm_ref);
    vm_ref.jit.effectful_depth += 1;
    let code_id = unsafe { &*result }.code_id;
    // Reuse the decoded call operands for inline-site recording
    // (perf 75909023) instead of decoding the instruction again.
    record_call_operands(vm_ref, offset, code_id, &decoded, operands);
    let completion = unsafe {
        match decoded.width {
            WidthEnum::Narrow => {
                jit_execute_call_bytecode::<Narrow>(vm, decoded.opcode, operands, code_id, offset)
            }
            WidthEnum::Wide => {
                jit_execute_call_bytecode::<Wide>(vm, decoded.opcode, operands, code_id, offset)
            }
            WidthEnum::ExtraWide => jit_execute_call_bytecode::<ExtraWide>(
                vm,
                decoded.opcode,
                operands,
                code_id,
                offset,
            ),
        }
    };
    let vm = unsafe { &mut *vm };
    vm.jit.effectful_depth -= 1;
    let result = unsafe { &mut *result };
    if let Ok(after_pc) = completion {
        if vm.fp().addr() != activation.fp || vm.sp().addr() != activation.sp {
            if vm.jit.stats_enabled
                && vm.fp().addr() != activation.fp
                && matches!(
                    decoded.opcode,
                    OpCode::Call | OpCode::CallWithReceiver | OpCode::CallVarargs
                )
            {
                jit_profile_call_frame(vm, resume, result.code_epoch);
            }
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            if matches!(decoded.opcode, OpCode::Call | OpCode::CallWithReceiver) {
                // Another function may have taken the callee's place in the table.
                let callee = vm.stack_frame().closure();
                vm.publish_chain_target(callee);
            }
            vm.publish_pc(after_pc);
            result.instruction_offset = Some(offset);
            result.instruction_opcode = Some(decoded.opcode);
            result.origin = JitEffectOrigin::Bytecode;
            return JitExitKind::FrameHandoff as u32;
        }
        // A completed Construct ran its nested dispatch to the
        // end and restored the caller frame; fill the
        // chain-construct entry so the next execution allocates
        // the receiver and pushes the frame in generated code.
        // Operands are re-derived from the (possibly GC-moved)
        // caller function.
        #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
        if decoded.opcode == OpCode::Construct {
            let caller_function = vm.stack_frame().closure().function_ptr();
            let operands = unsafe {
                caller_function
                    .bytecode()
                    .as_ptr()
                    .add(decoded.opcode_index + 1)
            };
            match decoded.width {
                WidthEnum::Narrow => {
                    jit_fill_construct_entry::<Narrow>(vm, offset, result.code_id, operands)
                }
                WidthEnum::Wide => {
                    jit_fill_construct_entry::<Wide>(vm, offset, result.code_id, operands)
                }
                WidthEnum::ExtraWide => {
                    jit_fill_construct_entry::<ExtraWide>(vm, offset, result.code_id, operands)
                }
            }
        }
    }
    let outcome = jit_finish_effect(
        vm,
        result,
        offset,
        JitEffectOrigin::Bytecode,
        resume,
        activation,
        Some(completion.map(|pc| pc.addr())),
    );
    vm.record_jit_effect_completion(decoded.opcode, outcome);
    outcome.status()
}

/// Record the call before `return_offset` in the function object for an inline plan, while native code makes it.
/// Returns whether it may go on, which it may not if the caller has to be compiled
/// again.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_record_chained_call(
    vm: *mut VM,
    return_offset: u32,
    result: *mut JitHelperResult,
) -> u32 {
    use super::super::instruction::decode_width_and_opcode_at_index;
    let vm = unsafe { &mut *vm };
    let _scope = JitHelperHandleScope::new(vm.cx(), result);
    let code_id = unsafe { &*result }.code_id;
    let function = vm.stack_frame().closure().function_ptr();
    let bytes = function.bytecode();
    let after = return_offset as usize - BytecodeFunction::BYTECODE_DATA_OFFSET;
    let Some(pc) = vm.jit.code.chain_site_before(code_id, after) else {
        return 0;
    };
    let decoded = decode_width_and_opcode_at_index(bytes, pc);
    let operands = unsafe { bytes.as_ptr().add(decoded.opcode_index + 1) };
    let recompiled = vm.jit.inline_invalidations;
    record_call_operands(vm, pc as u32, code_id, &decoded, operands);
    u32::from(vm.jit.inline_invalidations == recompiled)
}

/// Classify the freshly installed callee without retaining managed pointers.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_profile_call_frame(
    vm: &mut VM,
    resume: super::super::jit::JitNamedStoreResume,
    code_epoch: u64,
) {
    use super::super::{instruction::InstructionIterator, jit::JitNamedStoreResume};

    let function = vm.stack_frame().closure().function_ptr();
    let bytes = function.bytecode();
    let base = bytes.as_ptr().addr();
    let resident = vm.jit.code.has_function(base);
    let eligible = !function.is_generator()
        && !function.is_async()
        && vm.jit.code.supports_entry(base, 0, true);
    let active = eligible && vm.jit.code.active_function_entry(base);
    let mut ops = [OpCode::Ret; 9];
    let mut count = 0;
    for (instr, _) in InstructionIterator::new(bytes).take(9) {
        ops[count] = instr.opcode();
        count += 1;
    }
    let stats = &mut vm.jit.backoff_stats;
    stats.call_frames += 1;
    stats.call_callee_active += u64::from(active);
    stats.call_active_with_successor += u64::from(
        active && resume == JitNamedStoreResume::Eligible && vm.jit.code_epoch == code_epoch,
    );
    if !resident {
        stats.call_callee_absent += 1;
    } else if eligible {
        stats.call_callee_resident_entry += 1;
    } else {
        stats.call_callee_resident_ineligible += 1;
    }
    stats.call_caller_successor_eligible += u64::from(resume == JitNamedStoreResume::Eligible);
    stats.call_code_epoch_unchanged += u64::from(vm.jit.code_epoch == code_epoch);
    if count == 1 && ops[0] == OpCode::Ret {
        stats.call_callee_ret += 1;
    } else if count == 2
        && ops[1] == OpCode::Ret
        && matches!(ops[0], OpCode::LoadUndefined | OpCode::Mov | OpCode::LoadImmediate)
    {
        stats.call_callee_load_ret += 1;
    } else if count == 2 && ops[0] == OpCode::GetNamedProperty && ops[1] == OpCode::Ret {
        stats.call_callee_get_named_ret += 1;
    } else if count <= 8
        && count > 0
        && ops[count - 1] == OpCode::Ret
        && !ops[..count].iter().any(|op| {
            matches!(
                op,
                OpCode::Call
                    | OpCode::CallWithReceiver
                    | OpCode::CallVarargs
                    | OpCode::CallMaybeEval
                    | OpCode::CallMaybeEvalVarargs
                    | OpCode::Construct
                    | OpCode::ConstructVarargs
                    | OpCode::DefaultSuperCall
            )
        })
    {
        stats.call_callee_other_short_leaf += 1;
    } else {
        stats.call_callee_other += 1;
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe fn jit_execute_call_bytecode<W: Width>(
    vm: *mut VM,
    opcode: OpCode,
    operands: *const u8,
    code_id: u64,
    pc: u32,
) -> EvalResult<*const u8> {
    macro_rules! call {
        ($instr:ident, $method:ident, pc) => {{
            let instr = unsafe { operands.cast::<$instr<W>>().read_unaligned() };
            let after = unsafe { operands.add(std::mem::size_of::<$instr<W>>()) };
            let vm = unsafe { &mut *vm };
            vm.publish_pc(after);
            vm.$method(&instr)
        }};
        ($instr:ident, $method:ident, unit) => {{
            let instr = unsafe { operands.cast::<$instr<W>>().read_unaligned() };
            let after = unsafe { operands.add(std::mem::size_of::<$instr<W>>()) };
            let vm = unsafe { &mut *vm };
            vm.publish_pc(after);
            vm.$method(&instr).map(|()| vm.published_pc())
        }};
    }
    match opcode {
        OpCode::Call => {
            let instr = unsafe { operands.cast::<CallInstruction<W>>().read_unaligned() };
            let after = unsafe { operands.add(std::mem::size_of::<CallInstruction<W>>()) };
            let vm = unsafe { &mut *vm };
            vm.publish_pc(after);
            let path = BuiltinFastPath::for_callee(vm.read_register(instr.function()));
            if path == BuiltinFastPath::NumberGlobal
                && jit_try_number_global(vm, &instr, code_id, pc)
            {
                Ok(after)
            } else {
                vm.execute_generic_call(&instr)
            }
        }
        OpCode::CallWithReceiver => {
            let instr = unsafe {
                operands
                    .cast::<CallWithReceiverInstruction<W>>()
                    .read_unaligned()
            };
            let after =
                unsafe { operands.add(std::mem::size_of::<CallWithReceiverInstruction<W>>()) };
            let vm = unsafe { &mut *vm };
            vm.publish_pc(after);
            let handled = match BuiltinFastPath::for_callee(vm.read_register(instr.function())) {
                BuiltinFastPath::None | BuiltinFastPath::Fusion | BuiltinFastPath::NumberGlobal => {
                    false
                }
                BuiltinFastPath::Reflective => {
                    vm.publish_reflective_call(
                        vm.read_register(instr.function()),
                        vm.read_register(instr.receiver()),
                    );
                    false
                }
                BuiltinFastPath::CharAtOrCode => {
                    jit_try_char_at_or_code(vm, &instr, code_id, pc)
                        || jit_try_builtin_op(vm, &instr, code_id, pc)
                }
                BuiltinFastPath::ArrayPush => jit_try_array_push(vm, &instr, code_id, pc),
                BuiltinFastPath::ArrayPop => jit_try_array_pop(vm, &instr, code_id, pc),
                BuiltinFastPath::Math => jit_try_math(vm, &instr, code_id, pc),
                BuiltinFastPath::MapSet => jit_try_map_set(vm, &instr, code_id, pc),
                BuiltinFastPath::StringLiteralOrRegExp => {
                    jit_try_string_literal(vm, &instr, code_id, pc)
                        || jit_try_regexp(vm, &instr, code_id, pc)
                }
                BuiltinFastPath::RegExp => jit_try_regexp(vm, &instr, code_id, pc),
                BuiltinFastPath::SplitJoin => jit_try_split_join(vm, &instr, code_id, pc),
                BuiltinFastPath::NumberMethod => jit_try_number_method(vm, &instr, code_id, pc),
                BuiltinFastPath::BuiltinOp => jit_try_builtin_op(vm, &instr, code_id, pc),
            };
            if handled {
                Ok(after)
            } else {
                vm.execute_generic_call(&instr)
            }
        }
        OpCode::CallVarargs => call!(CallVarargsInstruction, execute_generic_call, pc),
        OpCode::CallMaybeEval => call!(CallMaybeEvalInstruction, execute_call_maybe_eval, unit),
        OpCode::CallMaybeEvalVarargs => {
            call!(CallMaybeEvalVarargsInstruction, execute_call_maybe_eval_varargs, unit)
        }
        OpCode::Construct => call!(ConstructInstruction, execute_generic_construct, unit),
        OpCode::ConstructVarargs => {
            call!(ConstructVarargsInstruction, execute_generic_construct, unit)
        }
        OpCode::DefaultSuperCall => {
            call!(DefaultSuperCallInstruction, execute_default_super_call, unit)
        }
        _ => unreachable!("unsupported call bytecode"),
    }
}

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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_try_iterator_next(
    vm: *mut VM,
    dest_offsets: u64,
    source_offsets: u64,
    site: u64,
) -> u32 {
    super::super::p1::helper(35);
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
        let slot = super::jit_state::ic_slot(code_id, pc);
        vm.jit.ic_table[slot] = super::jit_state::IcEntry {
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_map_set_op(
    vm: &mut VM,
    receiver: Value,
    arg0: Value,
    arg1: Value,
    op: usize,
) -> Option<Value> {
    use crate::runtime::{
        collections::IndexMapEntry,
        intrinsics::{map_object::MapObject, set_object::SetObject},
        value::ValueCollectionKey,
    };
    if !receiver.is_object() {
        return None;
    }
    // Map.set and Set.add store +0 even when the caller passes -0
    // (perf 75909023). Normalize before either insertion path so
    // iteration exposes the same key.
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
                    // Single-probe entry: overwrite in place (validating
                    // the last-entry cache after a preceding get of the
                    // same key), insert if there is room, and only take
                    // the scoped path for a new key in a full table.
                    _ => match data.entry(key) {
                        IndexMapEntry::Occupied(mut entry) => {
                            entry.insert(arg1);
                            Some(Some(receiver))
                        }
                        IndexMapEntry::Vacant(entry) if entry.has_room() => {
                            entry.insert(arg1);
                            Some(Some(receiver))
                        }
                        IndexMapEntry::Vacant(_) => None,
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
                    // Single-probe entry: previously this probed with
                    // `contains` and then re-probed in the scoped insert
                    // path for every new element. Now a new element
                    // inserts here directly when the table has room; only
                    // a new element in a full table takes the scoped
                    // path, which grows the table.
                    _ => match data.entry(key) {
                        IndexMapEntry::Occupied(_) => Some(Some(receiver)),
                        IndexMapEntry::Vacant(entry) if entry.has_room() => {
                            entry.insert(());
                            Some(Some(receiver))
                        }
                        IndexMapEntry::Vacant(_) => None,
                    },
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_map_set_call(
    vm: *mut VM,
    offsets1: u64,
    offsets2: u64,
) -> u32 {
    super::super::p1::helper(36);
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_try_map_set<W: Width>(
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
        let slot = super::jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = super::jit_state::IcEntry {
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_literal_find<T: Copy + PartialEq>(text: &[T], pat: &[T], from: usize) -> Option<usize> {
    if pat.is_empty() || from > text.len() || pat.len() > text.len() - from {
        return None;
    }
    let last = text.len() - pat.len();
    let mut i = from;
    while i <= last {
        // Skip to the next candidate first unit.
        i += text[i..=last].iter().position(|&unit| unit == pat[0])?;
        if &text[i..i + pat.len()] == pat {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_literal_find_ascii_ci(text: &[u8], pat_lower: &[u8], from: usize) -> Option<usize> {
    if pat_lower.is_empty() || from > text.len() || pat_lower.len() > text.len() - from {
        return None;
    }
    let last = text.len() - pat_lower.len();
    let mut i = from;
    while i <= last {
        i += text[i..=last]
            .iter()
            .position(|&byte| byte.to_ascii_lowercase() == pat_lower[0])?;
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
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
            // The callers use 32 bits. No string is that long.
            return Some(number.min(f64::from(u32::MAX)) as usize);
        }
    }
    None
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_string_literal_op(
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
/// under epoch-miss re-execution. The caller validated the
/// String.prototype / RegExp.prototype method identity, and with
/// fresh_regexp_is_ordinary all that a fresh literal inherits. Any
/// non-literal pattern or non-string replacement misses before
/// side effects and the generic call materializes the RegExp.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_string_literal_compiled_op(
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

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
/// The code units of a string without copying a slice, which programs that match
/// at the start of the rest of their input make for every match.
struct TextUnits {
    /// The string itself, or that which it is a slice of.
    storage: Handle<crate::runtime::string_value::FlatString>,
    offset: u32,
    len: u32,
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
impl TextUnits {
    /// Flattens a rope, which may allocate.
    fn new(text: Handle<crate::runtime::string_value::StringValue>) -> Option<Self> {
        let len = text.len();
        Some(match text.contiguous_range() {
            Some((storage, offset, _)) => Self { storage: storage.to_handle(), offset, len },
            None => Self { storage: text.flatten_to_handle().ok()?, offset: 0, len },
        })
    }

    fn len(&self) -> u32 {
        self.len
    }

    fn width(&self) -> crate::common::string::StringWidth {
        self.storage.width()
    }

    fn range(&self) -> std::ops::Range<usize> {
        self.offset as usize..(self.offset + self.len) as usize
    }

    fn as_one_byte_slice(&self) -> &[u8] {
        &self.storage.as_one_byte_slice()[self.range()]
    }

    fn as_two_byte_slice(&self) -> &[u16] {
        &self.storage.as_two_byte_slice()[self.range()]
    }

    fn code_unit_at(&self, index: u32) -> u16 {
        debug_assert!(index < self.len);
        self.storage.code_unit_at(self.offset + index)
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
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
    let text_flat = TextUnits::new(text_handle.as_string())?;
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
        while let Some(found) = find(from) {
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
                *text_handle
            } else if text_flat.width() == StringWidth::OneByte
                && replacement_flat.width() == StringWidth::OneByte
            {
                // Segmented builder: fill the result in place;
                // source handles are re-derived after allocation.
                let result_len = text_len - positions.len() * pat_len
                    + positions.len() * replacement_flat.len() as usize;
                FlatString::build_one_byte(cx, result_len as u32, |dest| {
                    let text = text_flat.as_one_byte_slice();
                    let replacement = replacement_flat.as_one_byte_slice();
                    let mut index = 0usize;
                    let mut last = 0usize;
                    for &pos in &positions {
                        dest[index..index + (pos - last)].copy_from_slice(&text[last..pos]);
                        index += pos - last;
                        dest[index..index + replacement.len()].copy_from_slice(replacement);
                        index += replacement.len();
                        last = pos + pat_len;
                    }
                    dest[index..].copy_from_slice(&text[last..]);
                })
                .ok()
                .map(|flat| *flat.as_value())?
            } else {
                let result_len = text_len - positions.len() * pat_len
                    + positions.len() * replacement_flat.len() as usize;
                FlatString::build_two_byte(cx, result_len as u32, |dest| {
                    let mut index = 0usize;
                    let mut last = 0usize;
                    for &pos in &positions {
                        for i in last..pos {
                            dest[index] = text_flat.code_unit_at(i as u32);
                            index += 1;
                        }
                        for i in 0..replacement_flat.len() {
                            dest[index] = replacement_flat.code_unit_at(i);
                            index += 1;
                        }
                        last = pos + pat_len;
                    }
                    for i in last..text_len {
                        dest[index] = text_flat.code_unit_at(i as u32);
                        index += 1;
                    }
                })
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_string_literal_call(
    vm: *mut VM,
    offsets1: u64,
    offsets2: u64,
) -> u32 {
    super::super::p1::helper(37);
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_try_string_literal<W: Width>(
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
        let slot = super::jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = super::jit_state::IcEntry {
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_regexp_op(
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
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
    use crate::runtime::regexp::matcher::{Match, MatchSearch, run_matcher};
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
    let text_flat = TextUnits::new(text)?;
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
        run_matcher(cx, compiled, text, start, search).ok()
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
                    Some(match_) => jit_build_match_object(cx, compiled, raw_flags, text, &match_),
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
            while let Some(match_) = exec_at(pos)? {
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
            if let Some(mut dense) = array.as_object().array_properties().as_dense_opt() {
                dense.set_fresh_kind(crate::runtime::array_properties::ElementsKind::Elements);
            }
            // Root the result across substring allocations; the
            // dense storage is re-fetched per element because a
            // substring allocation may GC and move it.
            let array = array.as_object();
            for (index, &(start, end)) in ranges.iter().enumerate() {
                let piece: Value = if start == end {
                    *cx.names.empty_string().as_string().as_value()
                } else {
                    *text.substring(cx, start, end).ok()?.as_value()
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
                while let Some(match_) = exec_at(pos)? {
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
            // Segmented builder: one flat allocation filled in
            // place from the handle-rooted text/replacement; no
            // per-part substrings, rope nodes, or temporary buffer.
            use crate::common::string::StringWidth;
            use crate::runtime::string_value::FlatString;
            let result_len =
                text_len as usize - matched_len + matches.len() * replacement.len() as usize;
            if text_flat.width() == StringWidth::OneByte
                && replacement.width() == StringWidth::OneByte
            {
                let result = FlatString::build_one_byte(cx, result_len as u32, |dest| {
                    let text_units = text_flat.as_one_byte_slice();
                    let replacement_units = replacement.as_one_byte_slice();
                    let mut index = 0usize;
                    let mut last = 0usize;
                    for &(start, end) in &matches {
                        let start = start as usize;
                        dest[index..index + (start - last)]
                            .copy_from_slice(&text_units[last..start]);
                        index += start - last;
                        dest[index..index + replacement_units.len()]
                            .copy_from_slice(replacement_units);
                        index += replacement_units.len();
                        last = end as usize;
                    }
                    dest[index..].copy_from_slice(&text_units[last..]);
                })
                .ok()?;
                Some(*result.as_value())
            } else {
                let result = FlatString::build_two_byte(cx, result_len as u32, |dest| {
                    let mut index = 0usize;
                    let mut last = 0u32;
                    for &(start, end) in &matches {
                        for i in last..start {
                            dest[index] = text_flat.code_unit_at(i);
                            index += 1;
                        }
                        for i in 0..replacement.len() {
                            dest[index] = replacement.code_unit_at(i);
                            index += 1;
                        }
                        last = end;
                    }
                    for i in last..text_len {
                        dest[index] = text_flat.code_unit_at(i);
                        index += 1;
                    }
                })
                .ok()?;
                Some(*result.as_value())
            }
        }
    }
}

/// Build a RegExp match result object (index/input/groups plus
/// capture strings, and indices with the d flag), mirroring
/// RegExpBuiltinExec's result construction.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_build_match_object(
    cx: Context,
    compiled: Handle<crate::runtime::regexp::compiled_regexp::CompiledRegExp>,
    flags: crate::parser::regexp::RegExpFlags,
    text: Handle<crate::runtime::string_value::StringValue>,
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
                text.substring(cx, capture.start, capture.end).ok()?.into()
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
/// String.prototype / RegExp.prototype method identity, and with
/// fresh_regexp_is_ordinary all that a fresh literal inherits.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_regexp_compiled_op(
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_regexp_call(
    vm: *mut VM,
    offsets1: u64,
    offsets2: u64,
) -> u32 {
    super::super::p1::helper(38);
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_try_regexp<W: Width>(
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
        let slot = super::jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = super::jit_state::IcEntry {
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_number_to_string_value(mut cx: Context, value: Value) -> Option<Value> {
    if value.is_smi() {
        let mut int_buf = [0u8; 32];
        let text = crate::runtime::type_utilities::format_i128_to_string(
            value.as_smi() as i128,
            &mut int_buf,
        );
        return cx.alloc_string(text).ok().map(|s| *s.as_value());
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

/// Flat one-byte units of a string argument, or None for
/// two-byte strings (generic path handles unicode whitespace
/// and digits; ASCII subsets are exact).
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_ascii_flat(
    cx: Context,
    value: Value,
) -> Option<HeapPtr<crate::runtime::string_value::FlatString>> {
    use crate::common::string::StringWidth;
    if !value.is_string() {
        return None;
    }
    // Borrow the flat units instead of copying them (perf
    // 75909023). No allocation happens between flattening and
    // the caller's slice use, so the raw pointer stays valid.
    let flat = value.to_handle(cx).as_string().flatten().ok()?;
    (flat.width() == StringWidth::OneByte && flat.as_one_byte_slice().is_ascii()).then_some(flat)
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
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

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_number_op(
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
            // -0 formats as zero, but a negative value rounded
            // to zero keeps its sign.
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
            jit_parse_float_units(flat.as_one_byte_slice()).map(Value::number)
        }
        4 | 5 => {
            let flat = jit_ascii_flat(cx, arg0)?;
            let units = flat.as_one_byte_slice();
            let mut radix = if op == 4 || arg1.is_undefined() {
                0i32
            } else if arg1.is_smi() {
                arg1.as_smi()
            } else {
                return None;
            };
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
                jit_number_from_string_units(flat.as_one_byte_slice()).map(Value::number)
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_number_call(
    vm: *mut VM,
    offsets1: u64,
    offsets2: u64,
) -> u32 {
    super::super::p1::helper(39);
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

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_fill_number_ic(vm: &mut VM, code_id: u64, pc: u32, function: Value, op: usize) {
    if code_id < 0xff_ffff {
        let slot = super::jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = super::jit_state::IcEntry {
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_try_number_method<W: Width>(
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_try_number_global<W: Width>(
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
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
            let end =
                jit_literal_find(text, sep, from as usize).map_or(text_len, |found| found as u32);
            pieces.push((from, end));
            break;
        }
        match jit_literal_find(text, sep, from as usize) {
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

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_split_op(
    vm: &mut VM,
    receiver: Value,
    separator: Value,
    limit_arg: Value,
    has_limit: bool,
) -> Option<Value> {
    use crate::common::string::StringWidth;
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
        dense.set_fresh_kind(crate::runtime::array_properties::ElementsKind::Elements);
        dense.set_unchecked(0, *receiver_handle.as_string().as_value());
        return Some(*array.as_object().as_value());
    }
    // One handle for the text: substring allocations may GC and
    // move it. Root the separator before flattening the text: that
    // allocation may GC and move the separator string.
    let separator_handle = separator.to_handle(cx);
    let string = receiver.to_handle(cx).as_string();
    let text = TextUnits::new(string)?;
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
    if let Some(mut dense) = array.as_object().array_properties().as_dense_opt() {
        dense.set_fresh_kind(crate::runtime::array_properties::ElementsKind::Elements);
    }
    for (index, &(start, end)) in pieces.iter().enumerate() {
        let value = if start == end {
            *cx.names.empty_string().as_string().as_value()
        } else if start == 0 && end == text_len {
            *string.as_value()
        } else {
            // Long pieces share the storage of the text.
            *string.substring(cx, start, end).ok()?.as_value()
        };
        // Substring allocation may GC; re-fetch dense storage
        // through the rooted array handle each iteration.
        let mut dense = array.as_object().array_properties().as_dense_opt()?;
        dense.set_unchecked(index as u32, value);
    }
    Some(*array.as_object().as_value())
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_join_op(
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
    // Root receiver and separator: the result allocation may GC
    // and move both, and the fill pass re-derives everything from
    // these handles. Any string representation is accepted for
    // the separator and elements (rope/sliced pieces are copied
    // in place); coercions stay generic.
    let receiver_handle = receiver.to_handle(cx);
    let separator_handle = if !has_separator || separator.is_undefined() {
        cx.names.comma().as_string()
    } else if separator.is_string() {
        separator.to_handle(cx).as_string()
    } else {
        return None;
    };
    let dense = object.array_properties().as_dense_opt()?;
    let length = dense.len();
    if length == 0 {
        return Some(*cx.names.empty_string().as_string().as_value());
    }
    if length == 1 {
        let element = dense.get_unchecked(0);
        if element.is_string() {
            // Single element: the joined string is the element.
            return Some(element);
        }
    }
    // Validation pass: nothing allocates, so the dense pointer
    // stays valid. Computes total length and result width.
    let mut total: u64 = u64::from(separator_handle.len()) * u64::from(length - 1);
    let mut two_byte = separator_handle.width() == StringWidth::TwoByte;
    // Formatted number segments, computed once in validation and
    // reused by the fill pass (formatting twice taxed numeric
    // joins). None for string/nullish elements.
    let mut formatted: Vec<Option<String>> = Vec::with_capacity(length as usize);
    for index in 0..length {
        let element = dense.get_unchecked(index);
        if element.is_nullish() || element.is_empty() {
            // Empty segment. Holes miss: the prototype may supply
            // a value, which only the generic path observes.
            if element.is_empty() {
                return None;
            }
            formatted.push(None);
        } else if element.is_string() {
            let string = element.as_string();
            two_byte |= string.width() == StringWidth::TwoByte;
            total += u64::from(string.len());
            formatted.push(None);
        } else if element.is_bool() {
            total += if element.as_bool() { 4 } else { 5 };
            formatted.push(None);
        } else if element.is_smi() {
            let text = element.as_smi().to_string();
            total += text.len() as u64;
            formatted.push(Some(text));
        } else if element.is_number() {
            let text = number_to_string(element.as_number());
            total += text.len() as u64;
            formatted.push(Some(text));
        } else {
            // Objects (toString), bigint, symbol: generic path.
            return None;
        }
        if total > (1 << 23) {
            // Very large results stay with the generic segmented
            // builder instead of one eager buffer here.
            return None;
        }
    }
    // Segmented builder: one flat allocation, filled in place.
    // The fill pass re-walks the (rooted) dense array; no user
    // code ran since validation and the allocation cannot mutate
    // the array, so every element still matches its validated
    // kind. Nothing allocates on the GC heap while filling.
    let total = total as u32;
    let result = if !two_byte {
        FlatString::build_one_byte(cx, total, |dest| {
            let mut index = 0usize;
            let dense = receiver_handle
                .as_object()
                .array_properties()
                .as_dense_opt()
                .expect("validated dense array");
            for i in 0..length {
                if i > 0 {
                    index = copy_pieces_one_byte(dest, index, *separator_handle);
                }
                let element = dense.get_unchecked(i);
                if element.is_string() {
                    index = copy_pieces_one_byte(dest, index, element.as_string());
                } else if element.is_bool() {
                    let text: &[u8] = if element.as_bool() { b"true" } else { b"false" };
                    dest[index..index + text.len()].copy_from_slice(text);
                    index += text.len();
                } else if let Some(text) = &formatted[i as usize] {
                    dest[index..index + text.len()].copy_from_slice(text.as_bytes());
                    index += text.len();
                }
            }
            debug_assert_eq!(index, dest.len());
        })
        .ok()?
    } else {
        FlatString::build_two_byte(cx, total, |dest| {
            let mut index = 0usize;
            let dense = receiver_handle
                .as_object()
                .array_properties()
                .as_dense_opt()
                .expect("validated dense array");
            for i in 0..length {
                if i > 0 {
                    index = copy_pieces_two_byte(dest, index, *separator_handle);
                }
                let element = dense.get_unchecked(i);
                if element.is_string() {
                    index = copy_pieces_two_byte(dest, index, element.as_string());
                } else if element.is_bool() {
                    let text: &[u8] = if element.as_bool() { b"true" } else { b"false" };
                    for &byte in text {
                        dest[index] = u16::from(byte);
                        index += 1;
                    }
                } else if let Some(text) = &formatted[i as usize] {
                    for byte in text.bytes() {
                        dest[index] = u16::from(byte);
                        index += 1;
                    }
                }
            }
            debug_assert_eq!(index, dest.len());
        })
        .ok()?
    };
    Some(*result.as_value())
}

/// Copy a one-byte string's pieces into a one-byte destination.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn copy_pieces_one_byte(
    dest: &mut [u8],
    mut index: usize,
    string: crate::runtime::HeapPtr<crate::runtime::string_value::StringValue>,
) -> usize {
    if let Some(flat) = string.as_flat_if_available() {
        let segment = flat.as_one_byte_slice();
        dest[index..index + segment.len()].copy_from_slice(segment);
        return index + segment.len();
    }
    for (flat, start, piece_len) in crate::runtime::string_value::StringPieces::new(string) {
        let start = start as usize;
        let piece_len = piece_len as usize;
        dest[index..index + piece_len]
            .copy_from_slice(&flat.as_one_byte_slice()[start..start + piece_len]);
        index += piece_len;
    }
    index
}

/// Copy a string's pieces into a two-byte destination, widening
/// one-byte pieces.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn copy_pieces_two_byte(
    dest: &mut [u16],
    mut index: usize,
    string: crate::runtime::HeapPtr<crate::runtime::string_value::StringValue>,
) -> usize {
    use crate::common::string::StringWidth;
    if let Some(flat) = string.as_flat_if_available() {
        match flat.width() {
            StringWidth::OneByte => {
                for (dest, &byte) in dest[index..index + flat.len() as usize]
                    .iter_mut()
                    .zip(flat.as_one_byte_slice())
                {
                    *dest = u16::from(byte);
                }
            }
            StringWidth::TwoByte => {
                let segment = flat.as_two_byte_slice();
                dest[index..index + segment.len()].copy_from_slice(segment);
            }
        }
        return index + flat.len() as usize;
    }
    for (flat, start, piece_len) in crate::runtime::string_value::StringPieces::new(string) {
        let start = start as usize;
        let piece_len = piece_len as usize;
        match flat.width() {
            StringWidth::OneByte => {
                for (dest, &byte) in dest[index..index + piece_len]
                    .iter_mut()
                    .zip(&flat.as_one_byte_slice()[start..start + piece_len])
                {
                    *dest = u16::from(byte);
                }
            }
            StringWidth::TwoByte => {
                dest[index..index + piece_len]
                    .copy_from_slice(&flat.as_two_byte_slice()[start..start + piece_len]);
            }
        }
        index += piece_len;
    }
    index
}

/// Object.values/keys/entries fast path (bit 28 ops 3/4/5):
/// own enumerable string-keyed data properties of an ordinary
/// array-mode object with no indexed properties, built directly
/// into dense storage. Symbol keys are skipped (the builtins
/// only report string keys); enumerable accessors, indexed
/// properties, map mode, exotic kinds, and non-object arguments
/// (ToObject coercion / TypeError) return None before any side
/// effect so the generic builtin runs.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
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
    if let Some(mut dense) = array.as_object().array_properties().as_dense_opt() {
        dense.set_fresh_kind(crate::runtime::array_properties::ElementsKind::Elements);
    }
    for (index, (key, value)) in entries.into_iter().enumerate() {
        let element = match op {
            3 => *value,
            4 => *key,
            _ => {
                let pair = array_create(cx, 2, None).ok()?;
                let mut pair_dense = pair.as_object().array_properties().as_dense_opt()?;
                pair_dense.set_fresh_kind(crate::runtime::array_properties::ElementsKind::Elements);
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(in crate::runtime::bytecode) unsafe extern "win64" fn jit_split_join_call(
    vm: *mut VM,
    offsets1: u64,
    offsets2: u64,
) -> u32 {
    super::super::p1::helper(40);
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
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_try_split_join<W: Width>(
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
        let slot = super::jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = super::jit_state::IcEntry {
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

/// Fast path for Array.prototype.push with one argument on a dense,
/// extensible, length-writable array with spare capacity. Fills the
/// inline cache (bit 24) for generated code; anything else returns
/// false and the generic call runs.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_try_array_push<W: Width>(
    vm: &mut VM,
    instr: &CallWithReceiverInstruction<W>,
    code_id: u64,
    pc: u32,
) -> bool {
    use crate::runtime::{
        HeapItemKind,
        array_object::ARRAY_LENGTH_WRITABLE_OFFSET,
        intrinsics::rust_runtime::{RuntimeFunction, is_builtin_function},
    };
    if vm.cx().options.jit_read_tier.is_some() || instr.argc().value().to_usize() != 1 {
        return false;
    }
    let receiver = vm.read_register(instr.receiver());
    if !receiver.is_object() {
        return false;
    }
    let receiver = receiver.as_object();
    if receiver.shape_ptr().kind() != HeapItemKind::ArrayObject
        || !receiver.shape_ptr().is_extensible()
    {
        return false;
    }
    let writable = unsafe { *(receiver.as_ptr() as *const u8).add(ARRAY_LENGTH_WRITABLE_OFFSET) };
    if writable == 0 {
        return false;
    }
    if !is_builtin_function(
        vm.read_register(instr.function()),
        RuntimeFunction::ArrayPrototype_push,
        Some(vm.closure().realm_ptr()),
    ) {
        return false;
    }
    let Some(mut dense) = receiver.array_properties().as_dense_opt() else {
        return false;
    };
    let value = vm.read_register(instr.argv());
    let len = dense.len();
    if !dense.try_append(len, value) {
        return false;
    }
    if code_id < 0xff_ffff {
        let slot = super::jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = super::jit_state::IcEntry {
            key: (code_id << 32) | u64::from(pc),
            shape: 0,
            proto: vm.read_register(instr.function()).as_raw_bits() as usize,
            guard: 0,
            location: 1 << 24,
            _pad: 0,
        };
    }
    vm.write_register(instr.dest(), Value::smi(len as i32 + 1));
    true
}

/// Fast path for Array.prototype.pop with no arguments on a dense,
/// extensible, length-writable array. Fills the inline cache
/// (bit 24, guard 1; push is guard 0) for generated code; holes
/// (prototype may supply the element), sparse, frozen/sealed and
/// array-like receivers return false and the generic call runs.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_try_array_pop<W: Width>(
    vm: &mut VM,
    instr: &CallWithReceiverInstruction<W>,
    code_id: u64,
    pc: u32,
) -> bool {
    use crate::runtime::{
        HeapItemKind,
        array_object::ARRAY_LENGTH_WRITABLE_OFFSET,
        intrinsics::rust_runtime::{RuntimeFunction, is_builtin_function},
    };
    if vm.cx().options.jit_read_tier.is_some() || instr.argc().value().to_usize() != 0 {
        return false;
    }
    let receiver = vm.read_register(instr.receiver());
    if !receiver.is_object() {
        return false;
    }
    let receiver = receiver.as_object();
    if receiver.shape_ptr().kind() != HeapItemKind::ArrayObject
        || !receiver.shape_ptr().is_extensible()
    {
        return false;
    }
    let writable = unsafe { *(receiver.as_ptr() as *const u8).add(ARRAY_LENGTH_WRITABLE_OFFSET) };
    if writable == 0 {
        return false;
    }
    if !is_builtin_function(
        vm.read_register(instr.function()),
        RuntimeFunction::ArrayPrototype_pop,
        Some(vm.closure().realm_ptr()),
    ) {
        return false;
    }
    let Some(mut dense) = receiver.array_properties().as_dense_opt() else {
        return false;
    };
    let len = dense.len();
    let result = if len == 0 {
        Value::undefined()
    } else {
        let element = dense.get_unchecked(len - 1);
        if element.is_empty() {
            return false;
        }
        dense.set_unchecked(len - 1, Value::empty());
        // DenseArrayProperties length field at +8 (same layout the
        // generated push/pop code uses); no allocation, capacity
        // unchanged, so shrinking in place is safe.
        unsafe {
            *((dense.as_ptr() as *mut u8).add(8) as *mut u32) = len - 1;
        }
        element
    };
    if code_id < 0xff_ffff {
        let slot = super::jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = super::jit_state::IcEntry {
            key: (code_id << 32) | u64::from(pc),
            shape: 0,
            proto: vm.read_register(instr.function()).as_raw_bits() as usize,
            guard: 1,
            location: 1 << 24,
            _pad: 0,
        };
    }
    vm.write_register(instr.dest(), result);
    true
}

/// Fast path for Math.floor/ceil/trunc/abs with a numeric argument.
/// Fills the inline cache (bit 25, op in the guard field) for
/// generated code; anything else returns false.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_try_math<W: Width>(
    vm: &mut VM,
    instr: &CallWithReceiverInstruction<W>,
    code_id: u64,
    pc: u32,
) -> bool {
    use crate::runtime::intrinsics::rust_runtime::{RuntimeFunction, is_builtin_function};
    if vm.cx().options.jit_read_tier.is_some() || instr.argc().value().to_usize() != 1 {
        return false;
    }
    let arg = vm.read_register(instr.argv());
    if !arg.is_number() {
        return false;
    }
    let function = vm.read_register(instr.function());
    let realm = Some(vm.closure().realm_ptr());
    let (op, result) = if is_builtin_function(function, RuntimeFunction::MathObject_floor, realm) {
        (0, arg.as_number().floor())
    } else if is_builtin_function(function, RuntimeFunction::MathObject_ceil, realm) {
        (1, arg.as_number().ceil())
    } else if is_builtin_function(function, RuntimeFunction::MathObject_trunc, realm) {
        (2, arg.as_number().trunc())
    } else if is_builtin_function(function, RuntimeFunction::MathObject_abs, realm) {
        (3, arg.as_number().abs())
    } else {
        return false;
    };
    if code_id < 0xff_ffff {
        let slot = super::jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = super::jit_state::IcEntry {
            key: (code_id << 32) | u64::from(pc),
            shape: 0,
            proto: vm.read_register(instr.function()).as_raw_bits() as usize,
            guard: op,
            location: 1 << 25,
            _pad: 0,
        };
    }
    vm.write_register(instr.dest(), Value::number(result));
    true
}

/// Execute only the coercion-free subset of charAt/charCodeAt
/// and fill the bit-20 inline cache (guard 0 = charCodeAt,
/// guard 1 = charAt; generated code revalidates method identity,
/// receiver representation, and bounds, and reads the charAt
/// result from the string_units single-char cache). charAt
/// allocates only on a cache miss, after the receiver has been
/// reduced to a code unit; frame registers are re-read after
/// that allocation.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_try_char_at_or_code<W: Width>(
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
    if argc > 1 {
        return false;
    }
    let receiver = vm.read_register(instr.receiver());
    let index = if argc == 1 {
        vm.read_register(instr.argv())
    } else {
        Value::smi(0)
    };
    if !receiver.is_string() || !index.is_smi() || index.as_smi() < 0 {
        return false;
    }
    let string = receiver.as_string();
    let index = index.as_smi() as u32;
    if index >= string.len() {
        return false;
    }
    // Flat and sliced receivers qualify (generated code reads
    // both); concat ropes stay generic, where small ropes flatten
    // on access and qualify through forwarding next time.
    let code_unit = if let Some(flat) = string.as_flat_if_available() {
        flat.code_unit_at(index)
    } else if string.as_sliced_opt().is_some() {
        crate::runtime::string_value::string_code_unit_at(string, index)
    } else {
        return false;
    };
    let function = vm.read_register(instr.function());
    let realm = Some(vm.closure().realm_ptr());
    let guard =
        if is_builtin_function(function, RuntimeFunction::StringPrototype_char_code_at, realm) {
            0
        } else if is_builtin_function(function, RuntimeFunction::StringPrototype_char_at, realm) {
            1
        } else {
            return false;
        };
    let result = if guard == 0 {
        Value::smi(i32::from(code_unit))
    } else if let Some(cached) = vm
        .jit
        .string_units
        .get(code_unit as usize)
        .and_then(|slot| *slot)
    {
        Value::from(cached.as_string())
    } else {
        let mut cx = vm.cx();
        let Ok(value) = cx.single_char_value(code_unit) else {
            return false;
        };
        if (code_unit as usize) < vm.jit.string_units.len() {
            vm.jit.string_units[code_unit as usize] = Some(value.as_string().as_flat());
        }
        value
    };
    // Fill the inline cache keyed by this call site.
    if code_id < 0xff_ffff {
        let slot = super::jit_state::ic_slot(code_id, pc as usize);
        vm.jit.ic_table[slot] = super::jit_state::IcEntry {
            key: (code_id << 32) | u64::from(pc),
            shape: 0,
            proto: vm.read_register(instr.function()).as_raw_bits() as usize,
            guard,
            location: 1 << 20,
            _pad: 0,
        };
    }
    vm.write_register(instr.dest(), result);
    if vm.jit.stats_enabled {
        vm.jit.backoff_stats.native_char_code_at_hits += 1;
    }
    true
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
fn jit_return_bytecode(vm: &mut VM, offset: u32) -> bool {
    use super::super::{instruction::decode_width_and_opcode_at_index, width::WidthEnum};
    let function = vm.stack_frame().closure().function_ptr();
    let bytes = function.bytecode();
    let decoded = decode_width_and_opcode_at_index(bytes, offset as usize);
    assert_eq!(decoded.opcode, OpCode::Ret);
    let operands = unsafe { bytes.as_ptr().add(decoded.opcode_index + 1) };
    macro_rules! read_return {
        ($width:ty) => {{
            let instr = unsafe { operands.cast::<RetInstruction<$width>>().read_unaligned() };
            vm.read_register(instr.return_value())
        }};
    }
    let value = match decoded.width {
        WidthEnum::Narrow => read_return!(Narrow),
        WidthEnum::Wide => read_return!(Wide),
        WidthEnum::ExtraWide => read_return!(ExtraWide),
    };
    let (pc, rust_caller) = vm.return_from_frame(value);
    vm.publish_pc(pc);
    rust_caller
}

/// Execute an ordinary zero-argument JS method exactly once. All values crossing
/// the nested dispatch are handles; bytecode operands are copied before allocation.
#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
unsafe extern "win64" fn jit_call_with_receiver<const STATS: bool>(
    vm: *mut VM,
    offset: u32,
    result: *mut JitHelperResult,
    resume: super::super::jit::JitNamedStoreResume,
) -> u32 {
    super::super::p1::helper(41);
    use super::super::{
        instruction::decode_width_and_opcode_at_index, jit::JitExitKind, width::WidthEnum,
    };
    let vm_ref = unsafe { &mut *vm };
    let _scope = JitHelperHandleScope::new(vm_ref.cx(), result);
    if vm_ref.jit.method_call_depth != 0
        || vm_ref.nested_dispatch_depth + 1 >= vm_ref.cx().options.stack.max_dispatch_depth as usize
    {
        if STATS {
            vm_ref.jit.backoff_stats.method_call_unexecuted += 1;
        }
        return JitExitKind::PreflightMiss as u32;
    }
    let (decoded, operands, activation) = {
        let function = vm_ref.stack_frame().closure().function_ptr();
        let bytes = function.bytecode();
        let decoded = decode_width_and_opcode_at_index(bytes, offset as usize);
        let operands = unsafe { bytes.as_ptr().add(decoded.opcode_index + 1) };
        (decoded, operands, JitEffectActivation::capture(vm_ref, bytes.as_ptr()))
    };
    #[cfg(all(test, feature = "alloc_error"))]
    alloc_failure_tests::observe_method_call(vm_ref, offset);
    let completion = unsafe {
        match decoded.width {
            WidthEnum::Narrow => VM::jit_execute_call::<Narrow>(vm, operands, result),
            WidthEnum::Wide => VM::jit_execute_call::<Wide>(vm, operands, result),
            WidthEnum::ExtraWide => VM::jit_execute_call::<ExtraWide>(vm, operands, result),
        }
    };
    let vm = unsafe { &mut *vm };
    let result = unsafe { &mut *result };
    let outcome = jit_finish_effect(
        vm,
        result,
        offset,
        JitEffectOrigin::MethodCall,
        resume,
        activation,
        completion,
    );
    if STATS {
        match outcome {
            JitEffectOutcome::Retry => vm.jit.backoff_stats.method_call_unexecuted += 1,
            JitEffectOutcome::Throw => vm.jit.backoff_stats.method_call_throws += 1,
            _ => {}
        }
        if matches!(
            outcome,
            JitEffectOutcome::Resume
                | JitEffectOutcome::Completed
                | JitEffectOutcome::Invalidated
                | JitEffectOutcome::BudgetExhausted
        ) {
            vm.jit.backoff_stats.method_call_completions += 1;
            if let Some(row) = vm
                .jit
                .method_call_profiles
                .iter_mut()
                .find(|row| row.code_id == result.code_id && row.instruction_pc == offset)
            {
                row.completions += 1;
            } else if vm.jit.method_call_profiles.len() < 1024 {
                vm.jit
                    .method_call_profiles
                    .push(super::super::jit::JitMethodCallProfile {
                        code_id: result.code_id,
                        instruction_pc: offset,
                        completions: 1,
                    });
            } else {
                vm.jit.backoff_stats.method_call_profiles_dropped += 1;
            }
        }
        match outcome {
            JitEffectOutcome::Resume => vm.jit.backoff_stats.method_call_resumes += 1,
            JitEffectOutcome::Invalidated => {
                vm.jit.backoff_stats.method_call_resume_invalidations += 1
            }
            JitEffectOutcome::BudgetExhausted => {
                vm.jit.backoff_stats.method_call_resume_budget_exits += 1
            }
            _ => {}
        }
    }
    #[cfg(all(test, feature = "alloc_error"))]
    if outcome == JitEffectOutcome::Alloc {
        alloc_failure_tests::observe_method_alloc();
    }
    outcome.status()
}

impl VM {
    /// Hook of the RegExp matcher. None is to run the matcher itself.
    #[inline]
    pub(in crate::runtime) fn try_native_regexp(
        &mut self,
        regexp: HeapPtr<crate::runtime::regexp::compiled_regexp::CompiledRegExp>,
        text: HeapPtr<crate::runtime::string_value::FlatString>,
        offset: u32,
        len: u32,
        start: u32,
        search: crate::runtime::regexp::matcher::MatchSearch,
    ) -> Option<Option<crate::runtime::regexp::matcher::Match>> {
        #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
        if self.cx().options.jit {
            return regexp_native::try_run(self.cx(), regexp, text, offset, len, start, search);
        }
        let _ = (regexp, text, offset, len, start, search);
        None
    }
}

impl VM {
    /// Counters for the experimental JIT, including actual native entries.
    pub fn jit_stats(&self) -> super::super::jit::JitStats {
        self.jit.stats
    }

    /// P1 diagnostic: native chained returns this run.
    pub fn jit_chain_returns(&self) -> u64 {
        self.jit.chain_returns
    }

    pub fn jit_backoff_stats(&self) -> super::super::jit::JitBackoffStats {
        let mut stats = self.jit.backoff_stats;
        #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
        {
            stats.suppressed_entries += self.jit.suppressed_pending.get();
            stats.native_entry_hits += self.jit.native_entry_hits_pending.get();
            stats.chain_calls += self.jit.chain_calls + self.jit.chain.calls();
            let trial = self.jit.code.trial_stats();
            stats.trial_windows += trial.0;
            stats.trial_demotions += trial.1;
            stats.trial_lifts += trial.2;
        }
        stats
    }

    pub fn jit_opcode_stats(
        &self,
    ) -> impl Iterator<Item = (OpCode, super::super::jit::JitOpcodeStats)> + '_ {
        self.jit
            .opcode_stats
            .iter()
            .flat_map(|stats| OpCode::ALL.iter().copied().zip(stats.iter().copied()))
            .filter(|(_, stats)| {
                stats.guard_exits != 0
                    || stats.unsupported_exits != 0
                    || stats.rejected_compilations != 0
                    || stats.effect_completions != 0
                    || stats.effect_resumes != 0
            })
    }

    pub fn jit_activation_exit_profiles(&self) -> &[super::super::jit::JitActivationExitProfile] {
        &self.jit.activation_exit_profiles
    }

    pub fn jit_exit_profiles(&self) -> &[super::super::jit::JitExitProfile] {
        &self.jit.exit_profiles
    }

    pub fn jit_method_call_profiles(&self) -> &[super::super::jit::JitMethodCallProfile] {
        &self.jit.method_call_profiles
    }

    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    fn record_jit_effect_completion(&mut self, opcode: OpCode, outcome: JitEffectOutcome) {
        if let Some(stats) = &mut self.jit.opcode_stats {
            let row = &mut stats[opcode as usize];
            if matches!(
                outcome,
                JitEffectOutcome::Resume
                    | JitEffectOutcome::Completed
                    | JitEffectOutcome::Invalidated
                    | JitEffectOutcome::BudgetExhausted
            ) {
                row.effect_completions += 1;
                if outcome == JitEffectOutcome::Resume {
                    row.effect_resumes += 1;
                }
            }
        }
    }

    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    fn record_jit_exit_profile(
        &mut self,
        code_id: u64,
        entry_pc: usize,
        instruction_pc: usize,
        exit_pc: usize,
        reason: u32,
        completed: u32,
        helper: &JitHelperResult,
        opcode: impl FnOnce() -> OpCode,
    ) {
        if !self.jit.stats_enabled {
            return;
        }
        if let Some(row) = self.jit.exit_profiles.iter_mut().find(|row| {
            row.code_id == code_id
                && row.entry_pc == entry_pc
                && row.instruction_pc == instruction_pc
                && row.exit_pc == exit_pc
                && row.reason == reason
        }) {
            row.native_backedges += helper.native_backedges;
            row.native_backedges_to_entry += helper.native_backedges_to_entry;
            row.exits += 1;
            row.completed_bytecodes += u64::from(completed);
        } else if self.jit.exit_profiles.len() < 256 {
            self.jit
                .exit_profiles
                .push(super::super::jit::JitExitProfile {
                    code_id,
                    entry_pc,
                    instruction_pc,
                    exit_pc,
                    opcode: format!("{:?}", opcode()),
                    reason,
                    exits: 1,
                    native_backedges: helper.native_backedges,
                    native_backedges_to_entry: helper.native_backedges_to_entry,
                    completed_bytecodes: u64::from(completed),
                });
        } else {
            self.jit.backoff_stats.profile_exits_dropped += 1;
        }
    }

    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn try_jit(
        &mut self,
        pc: *const u8,
        origin: JitEntryOrigin,
        hot_link: bool,
        prechecked_admission: Option<(bool, bool)>,
    ) -> Option<EvalResult<JitDispatchOutcome>> {
        use super::jit_state::{
            ADMISSION_AWAITING_LINK, ADMISSION_COOLDOWN, ADMISSION_COUNTING, ADMISSION_READY,
            ADMISSION_REJECTED, Admission, FunctionWarmup,
        };
        let mut budget = super::super::jit::BUDGET;
        if self.control.requires_poll() {
            let available =
                DEFAULT_SAFEPOINT_INTERVAL.saturating_sub(1 + self.instructions_since_safepoint);
            budget = budget.min(available as u32);
            if budget < 64 {
                // A segment this short cannot pay for its entry. Dispatch in
                // the interpreter, which reaches the safepoint and restores
                // a full budget instead of ping-ponging on tiny slices.
                return None;
            }
        }
        let mut first_entry_start = None;
        let mut new_osr = false;
        let function = self.stack_frame().closure().function_ptr();
        if !function.is_generated() {
            return None;
        }
        let bytes = function.bytecode();
        let base = bytes.as_ptr() as usize;
        let offset = (pc as usize).checked_sub(base)?;
        if offset >= bytes.len() {
            return None;
        }
        let is_function = origin == JitEntryOrigin::Function;
        let is_entry = matches!(origin, JitEntryOrigin::Osr | JitEntryOrigin::Function);
        let (code, retry, generation, resume_target) = if !is_entry {
            // Return continuations mirror their cooldown in the admission
            // table under a tagged offset, like entry sites.
            let admission_offset = (offset as u32) | (1 << 31);
            let after_cooldown = match prechecked_admission {
                Some((_, after_cooldown)) => after_cooldown,
                None => match self.jit.admission_check(base, admission_offset, 0, false) {
                    Admission::SuppressCooldown(_) => {
                        if self.jit.stats_enabled {
                            self.jit.backoff_stats.return_suppressed += 1;
                        }
                        return None;
                    }
                    Admission::ProceedAfterCooldown => true,
                    _ => false,
                },
            };
            let (code, call_suppressed, remaining) = self.jit.code.enter_return_with_origin(
                base,
                offset,
                origin == JitEntryOrigin::VmReturn,
                after_cooldown,
            );
            let Some(code) = code else {
                if remaining > 0 || self.jit.code.has_return(base, pc as usize) {
                    self.jit.admission_record(
                        base,
                        admission_offset,
                        ADMISSION_COOLDOWN,
                        u32::from(remaining),
                    );
                    if self.jit.stats_enabled {
                        self.jit.backoff_stats.return_suppressed += 1;
                        self.jit.backoff_stats.return_vm_call_suppressed +=
                            u64::from(call_suppressed);
                    }
                }
                return None;
            };
            let target = code.continuation_target(offset)?;
            (code, false, 0, target)
        } else {
            if is_function
                && (self.cx().options.jit_read_tier.is_some() || self.jit.function_threshold == 0)
            {
                return None;
            }
            // Fast admission: counting and rejected entries are suppressed
            // here without touching the warmup or code-cache hash maps.
            let admission_offset = if is_function { u32::MAX } else { offset as u32 };
            let threshold = if matches!(prechecked_admission, Some((true, _))) {
                // Not needed any more.
                0
            } else if is_function {
                self.jit.function_admission_threshold(
                    function.feedback(),
                    bytes.len(),
                    self.jit.body_resident(function.feedback(), base),
                )
            } else {
                self.jit.osr_admission_threshold(bytes.len())
            };
            let auto_short = self.jit.auto_link && hot_link;
            let (admission_ready, after_cooldown) = match prechecked_admission {
                // on_call already decided admission for this function entry;
                // checking again would double-count warmup and cooldown.
                Some(verdict) => verdict,
                None => {
                    match self
                        .jit
                        .admission_check(base, admission_offset, threshold, auto_short)
                    {
                        Admission::Proceed(ready) => (ready, false),
                        Admission::ProceedAfterCooldown => (true, true),
                        Admission::Suppress | Admission::SuppressCounting => return None,
                        Admission::SuppressCooldown(_) => {
                            self.jit.backoff_stats.suppressed_entries += 1;
                            return None;
                        }
                    }
                }
            };
            if after_cooldown {
                match self.jit.code.enter_site_after_cooldown(
                    base,
                    offset,
                    is_function,
                    self.jit.interp_ticks_per_instr,
                ) {
                    Some(Ok(entry)) => {
                        self.jit.backoff_stats.retries += u64::from(entry.1);
                        entry
                    }
                    Some(Err(remaining)) => {
                        // The profitability trial demoted this site
                        // at the probe point; mirror the new,
                        // longer cooldown like an ordinary one.
                        self.jit.admission_record(
                            base,
                            admission_offset,
                            ADMISSION_COOLDOWN,
                            remaining,
                        );
                        self.jit.backoff_stats.suppressed_entries += 1;
                        if is_function {
                            let mut function = self.stack_frame().closure().function_ptr();
                            function.clear_native_entry();
                        }
                        return None;
                    }
                    None => return None,
                }
            } else if let Some(entry) = self.jit.code.enter_site(
                base,
                offset,
                is_function,
                true,
                self.jit.interp_ticks_per_instr,
            ) {
                let entry = match entry {
                    Ok(entry) => entry,
                    Err(remaining) => {
                        self.jit.admission_record(
                            base,
                            admission_offset,
                            ADMISSION_COOLDOWN,
                            remaining,
                        );
                        self.jit.backoff_stats.suppressed_entries += 1;
                        if is_function {
                            // Drop the native entry for the
                            // cooldown: on_call then suppresses through
                            // the admission mirror/last-callee countdown
                            // instead of re-entering try_jit per call.
                            // Successful re-entry reinstalls it.
                            let mut function = self.stack_frame().closure().function_ptr();
                            function.clear_native_entry();
                        }
                        return None;
                    }
                };
                self.jit.backoff_stats.retries += u64::from(entry.1);
                entry
            } else {
                // A miss is not a rejection: a later OSR compilation can make
                // this entry eligible. Count only calls to an eligible body.
                if is_function
                    && self.jit.function_cached_only
                    && !self.jit.code.supports_entry(base, offset, true)
                {
                    return None;
                }
                let key = (base, offset);
                if admission_ready {
                    // Threshold already met in the admission table.
                } else if is_function {
                    if self.jit.function_hot.len() >= 4096
                        && !self.jit.function_hot.contains_key(&base)
                    {
                        self.jit.function_hot.clear();
                    }
                    let warmup = self
                        .jit
                        .function_hot
                        .entry(base)
                        .or_insert(FunctionWarmup::Counting(0));
                    // Copy the state out so the admission table can be synced
                    // without holding the hash-map borrow.
                    let feedback_calls = function.feedback().calls();
                    let synced = match warmup {
                        FunctionWarmup::Counting(count) => {
                            *count = count.saturating_add(1).max(feedback_calls).min(threshold);
                            (ADMISSION_COUNTING, *count)
                        }
                        FunctionWarmup::AwaitingLink => (ADMISSION_AWAITING_LINK, 0),
                        FunctionWarmup::Rejected => (ADMISSION_REJECTED, 0),
                    };
                    self.jit
                        .admission_record(base, admission_offset, synced.0, synced.1);
                    match synced {
                        (ADMISSION_COUNTING, count) if count < threshold => return None,
                        (ADMISSION_AWAITING_LINK, _) if auto_short => {}
                        (ADMISSION_AWAITING_LINK | ADMISSION_REJECTED, _) => return None,
                        _ => {}
                    }
                } else {
                    if self.jit.hot.len() >= 4096 && !self.jit.hot.contains_key(&key) {
                        self.jit.hot.clear();
                    }
                    let count = self.jit.hot.entry(key).or_default();
                    if *count == u32::MAX {
                        self.jit
                            .admission_record(base, admission_offset, ADMISSION_REJECTED, 0);
                        return None;
                    }
                    *count = count.saturating_add(1).min(threshold);
                    let count = *count;
                    self.jit
                        .admission_record(base, admission_offset, ADMISSION_COUNTING, count);
                    if count < threshold {
                        return None;
                    }
                }
                if !is_function
                    && self.jit.code.skips_unused(base)
                    && !self.jit.code.supports_entry(base, offset, false)
                {
                    // This loop had not run when the function was compiled.
                    self.jit.unused_exits.entry(base).or_default().recompiles += 1;
                    self.jit.evict_body(base);
                }
                if self.jit.code.contains_key(&base) {
                    if !self.jit.code.supports_entry(base, offset, is_function) {
                        self.jit.reject_entry(bytes, offset, is_function);
                        return None;
                    }
                } else {
                    // Helper-density profitability pricing: in a
                    // large program, a function whose bytecode is
                    // mostly call/property boundaries spends its
                    // native segment in helpers and entry/exit
                    // churn; the trial demotes ~90% of these after
                    // paying for them. P1 counters: the
                    // density>1/3 & >=32-instruction pool is
                    // 271 demoted : 32 promoted verdicts, but
                    // static separability is ~baseline, so this
                    // prices admission instead of hard-rejecting
                    // (the original >1/3 hard reject regressed
                    // source-map 1.005 -> 0.915; the later >1/2
                    // hard reject also churned: a rejected hot
                    // function re-entered try_jit per call when
                    // its admission slot collided, 6656 density
                    // rejects on prepack). Defer via the
                    // admission cooldown until the feedback call
                    // count proves the body hot enough to fund a
                    // trial; OSR loops still compile.
                    if is_function
                        && self.jit.stats.compilations >= 128
                        && !super::super::jit::chain_enabled()
                    {
                        use super::super::instruction::InstructionIterator;
                        let mut total = 0usize;
                        let mut boundary = 0usize;
                        for (instr, _) in InstructionIterator::new(bytes) {
                            total += 1;
                            if matches!(
                                instr.opcode(),
                                OpCode::Call
                                    | OpCode::CallWithReceiver
                                    | OpCode::CallVarargs
                                    | OpCode::Construct
                                    | OpCode::GetNamedProperty
                                    | OpCode::SetNamedProperty
                                    | OpCode::GetProperty
                                    | OpCode::SetProperty
                            ) {
                                boundary += 1;
                            }
                        }
                        if total >= 32 && boundary * 3 > total {
                            let bar = if boundary * 2 > total { 16_384 } else { 4_096 };
                            let calls = function.feedback().calls();
                            if calls < bar {
                                super::super::p1::record_density_reject();
                                self.jit.admission_record(
                                    base,
                                    u32::MAX,
                                    ADMISSION_COOLDOWN,
                                    (bar - calls).min(4_096),
                                );
                                // Drop any native entry so on_call
                                // suppresses through the cooldown
                                // mirror instead of re-entering
                                // try_jit (and rescanning) per call.
                                let mut function = function;
                                function.clear_native_entry();
                                return None;
                            }
                        }
                    }
                    {
                        let feedback = function.feedback();
                        let eligible = is_function
                            && offset == 0
                            && feedback.signature_stable()
                            && (0..4).any(|i| {
                                matches!(
                                    feedback.arg_rep(i),
                                    super::super::function::FunctionFeedback::REP_SMI
                                        | super::super::function::FunctionFeedback::REP_NUMBER
                                )
                            });
                        super::super::p1::arg_rep_compile(eligible);
                    }
                    self.jit.spend_compile_credit();
                    let Some(mut code) = super::super::jit::compile(
                        function,
                        offset,
                        is_function,
                        self.cx().options.jit_read_tier,
                        self.cx().options.jit_method_call_site,
                        self.jit.stats_enabled,
                        match (self.jit.stats_enabled, self.cx().options.jit_read_tier) {
                            (true, None) => jit_get_named_property::<true, true, true, true>,
                            (false, None) => jit_get_named_property::<false, true, true, true>,
                            (
                                true,
                                Some(
                                    crate::common::options::JitReadTier::MethodProto
                                    | crate::common::options::JitReadTier::MethodCall
                                    | crate::common::options::JitReadTier::MethodBitAnd
                                    | crate::common::options::JitReadTier::MethodSmiCompare,
                                ),
                            ) => jit_get_named_property::<true, true, true, false>,
                            (
                                false,
                                Some(
                                    crate::common::options::JitReadTier::MethodProto
                                    | crate::common::options::JitReadTier::MethodCall
                                    | crate::common::options::JitReadTier::MethodBitAnd
                                    | crate::common::options::JitReadTier::MethodSmiCompare,
                                ),
                            ) => jit_get_named_property::<false, true, true, false>,
                            (
                                true,
                                Some(
                                    crate::common::options::JitReadTier::ArrayLength
                                    | crate::common::options::JitReadTier::DenseIndex
                                    | crate::common::options::JitReadTier::DenseMul
                                    | crate::common::options::JitReadTier::DenseMulNot
                                    | crate::common::options::JitReadTier::StringOwn
                                    | crate::common::options::JitReadTier::StringOwnMulImm
                                    | crate::common::options::JitReadTier::MethodNull,
                                ),
                            ) => jit_get_named_property::<true, true, false, false>,
                            (
                                false,
                                Some(
                                    crate::common::options::JitReadTier::ArrayLength
                                    | crate::common::options::JitReadTier::DenseIndex
                                    | crate::common::options::JitReadTier::DenseMul
                                    | crate::common::options::JitReadTier::DenseMulNot
                                    | crate::common::options::JitReadTier::StringOwn
                                    | crate::common::options::JitReadTier::StringOwnMulImm
                                    | crate::common::options::JitReadTier::MethodNull,
                                ),
                            ) => jit_get_named_property::<false, true, false, false>,
                            (true, _) => jit_get_named_property::<true, false, false, false>,
                            (false, _) => jit_get_named_property::<false, false, false, false>,
                        },
                        match (self.jit.stats_enabled, self.cx().options.jit_read_tier) {
                            (true, None) => jit_get_index_or_string::<true, true>,
                            (false, None) => jit_get_index_or_string::<false, true>,
                            (
                                true,
                                Some(
                                    crate::common::options::JitReadTier::StringOwn
                                    | crate::common::options::JitReadTier::StringOwnMulImm
                                    | crate::common::options::JitReadTier::MethodNull
                                    | crate::common::options::JitReadTier::MethodProto
                                    | crate::common::options::JitReadTier::MethodCall
                                    | crate::common::options::JitReadTier::MethodBitAnd
                                    | crate::common::options::JitReadTier::MethodSmiCompare,
                                ),
                            ) => jit_get_index_or_string::<true, false>,
                            (
                                false,
                                Some(
                                    crate::common::options::JitReadTier::StringOwn
                                    | crate::common::options::JitReadTier::StringOwnMulImm
                                    | crate::common::options::JitReadTier::MethodNull
                                    | crate::common::options::JitReadTier::MethodProto
                                    | crate::common::options::JitReadTier::MethodCall
                                    | crate::common::options::JitReadTier::MethodBitAnd
                                    | crate::common::options::JitReadTier::MethodSmiCompare,
                                ),
                            ) => jit_get_index_or_string::<false, false>,
                            (true, _) => jit_get_dense_index::<true>,
                            (false, _) => jit_get_dense_index::<false>,
                        },
                        jit_load_scope,
                        jit_store_scope,
                        jit_numeric,
                        jit_load_constant,
                        jit_load_global,
                        if self.jit.stats_enabled {
                            jit_loose_compare::<true>
                        } else {
                            jit_loose_compare::<false>
                        },
                        jit_strict_compare,
                        self.jit.direct_gc_stress,
                        // The counters of the option are for an exit after each miss.
                        self.cx().options.jit_set_named_property_resume
                            || (super::super::jit::chain_enabled() && !self.jit.stats_enabled),
                        self.cx().options.jit_set_named_property_combined,
                        jit_direct_gc,
                        if self.cx().options.jit_polymorphic_own_store {
                            jit_set_named_property::<true>
                        } else {
                            jit_set_named_property::<false>
                        },
                        jit_set_named_property_miss,
                        jit_set_named_property_combined,
                        if self.jit.stats_enabled {
                            jit_call_with_receiver::<true>
                        } else {
                            jit_call_with_receiver::<false>
                        },
                        self.jit.next_code_id,
                        self.jit.direct_link && self.jit.link_eligible,
                        self.jit.link_short_functions || auto_short,
                        &{
                            // Polymorphic plans per site, most
                            // frequent first; patch key carries
                            // the entry index (see recording).
                            let mut plans: Vec<(
                                usize,
                                usize,
                                std::rc::Rc<super::super::jit::InlinePlan>,
                                u32,
                            )> = Vec::new();
                            for ((site_base, site_pc), site) in self.jit.inline_sites.iter() {
                                if *site_base != base || !site.mature {
                                    continue;
                                }
                                for (index, entry) in site.entries.iter().enumerate() {
                                    if let Some(plan) = &entry.plan {
                                        plans.push((
                                            *site_pc,
                                            site_pc + (index << 48),
                                            plan.clone(),
                                            entry.count,
                                        ));
                                    }
                                }
                            }
                            plans.sort_by_key(|(_, _, _, count)| std::cmp::Reverse(*count));
                            plans
                                .into_iter()
                                .map(|(pc, key, plan, _)| (pc, key, plan))
                                .collect::<Vec<_>>()
                        },
                        &self
                            .jit
                            .fusion_sites
                            .iter()
                            .filter(|((site_base, _), site)| *site_base == base && site.mature)
                            .filter_map(|((_, site_pc), site)| {
                                site.plan.clone().map(|plan| (*site_pc, plan))
                            })
                            .collect::<Vec<_>>(),
                        !self.jit.typed_array_loops.contains(&base),
                        !self.jit.uncached_loops.contains(&base),
                        &|pc| self.jit.plan_site_settled(base, pc),
                        self.jit.skips_unused(base),
                    ) else {
                        // Retry once if a later compiled caller demonstrates a
                        // repeated opportunity for a short function entry.
                        if is_function && self.jit.auto_link && !auto_short {
                            self.jit
                                .function_hot
                                .insert(base, FunctionWarmup::AwaitingLink);
                            self.jit.admission_record(
                                base,
                                admission_offset,
                                ADMISSION_AWAITING_LINK,
                                0,
                            );
                        } else {
                            self.jit.reject_entry(bytes, offset, is_function);
                        }
                        return None;
                    };
                    if self.jit.stats.native_entries == 0 && {
                        static TIMING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
                        *TIMING.get_or_init(|| std::env::var_os("BRIMSTONE_JIT_TIMING").is_some())
                    } {
                        first_entry_start = Some(std::time::Instant::now());
                    }
                    let id = code.id;
                    let seeds = std::mem::take(&mut code.seeds);
                    let victims = self.jit.code.insert(base, code, &mut self.jit.stats);
                    // This also patches the reads in the code, which has to be known.
                    if self.cx().options.jit_read_tier.is_none() && !self.jit.stats_enabled {
                        seed_ic_from_caches(self, function, id, &seeds);
                    }
                    let closure = self.stack_frame().closure();
                    self.publish_chain_target(closure);
                    if !victims.is_empty() {
                        // Discarded entries must warm up again (at
                        // the steep re-earn price). An active caller
                        // retains its Rc and will check the epoch
                        // before resuming.
                        for old in victims {
                            self.jit.hot.retain(|(base, _), _| *base != old);
                            self.jit.function_hot.remove(&old);
                            self.jit.admission_clear_base(old);
                            self.jit.chain.forget(old);
                        }
                        self.jit.code_epoch = self.jit.code_epoch.wrapping_add(1);
                    }
                    self.jit
                        .admission_record(base, admission_offset, ADMISSION_READY, 0);
                    {
                        let mut function = function;
                        let feedback = function.feedback().record_compile();
                        function.set_feedback(feedback);
                    }
                    // No admission_epoch bump on compile: verdict caches
                    // (last-callee/branch/callback countdowns) stay valid;
                    // bumping per compilation invalidated every dispatch
                    // verdict in large programs. GC repair and cache
                    // invalidation still bump it.
                    self.jit.next_code_id = self.jit.next_code_id.saturating_add(1);
                    self.jit.stats.compilations += 1;
                    // Not for a script that hardly needs the JIT.
                    #[cfg(target_os = "linux")]
                    if self.jit.stats.compilations == 32 {
                        self.jit.use_huge_pages();
                    }
                    self.jit.stats.function_compilations += u64::from(is_function);
                    new_osr = !is_function;
                }
                let entry = match self.jit.code.enter_site(
                    base,
                    offset,
                    is_function,
                    false,
                    self.jit.interp_ticks_per_instr,
                )? {
                    Ok(entry) => entry,
                    Err(remaining) => {
                        self.jit.admission_record(
                            base,
                            admission_offset,
                            ADMISSION_COOLDOWN,
                            remaining,
                        );
                        self.jit.backoff_stats.suppressed_entries += 1;
                        if is_function {
                            // Drop the native entry for the
                            // cooldown: on_call then suppresses through
                            // the admission mirror/last-callee countdown
                            // instead of re-entering try_jit per call.
                            // Successful re-entry reinstalls it.
                            let mut function = self.stack_frame().closure().function_ptr();
                            function.clear_native_entry();
                        }
                        return None;
                    }
                };
                self.jit.backoff_stats.retries += u64::from(entry.1);
                entry
            }
        };
        // Install/refresh the function native-entry cache on a
        // function-entry segment. Ordinary functions only: a
        // generator/async closure must never be admitted at PC 0 by the
        // on_call fast path. The generation is the current code epoch;
        // any later eviction or GC repair bumps it and the entry
        // self-invalidates. OSR segments deliberately do not install:
        // function-entry admission (warmup counting, cached-only
        // policy) must run first, and the entry then caches its
        // outcome for later calls.
        if is_function && !function.is_generator() && !function.is_async() {
            let mut function = function;
            let (_, generation) = function.native_entry();
            if generation != ((self.jit.code_epoch + 1) & 0xffff) {
                function.set_native_entry(resume_target.addr(), self.jit.code_epoch);
                if self.jit.stats_enabled {
                    self.jit.backoff_stats.native_entry_installs += 1;
                }
            }
        }
        // A collection since the last segment invalidated the inline
        // allocation region; re-carve it so allocation sites and
        // inline concat hit without a slow-helper round trip. An
        // empty-but-current region (tail released on exit) is left
        // alone: the alloc slow helper refills it on demand.
        if self.alloc_epoch != self.cx().gc_epoch {
            jit_reserve_alloc_region(self);
        }
        let fp = self.fp() as *mut u8;
        // Bytecode is produced by the VM's trusted compiler, which guarantees
        // that register operands address slots in this frame. Native code
        // contains no heap references. A local owner keeps code and its unwind
        // table alive if a helper collects or reenters and invalidates the cache.
        let run = code.entrypoint();
        // Sampled profitability trial: time only the native run
        // (helpers inside the segment included, caller/callee
        // work outside it excluded).
        let trial_start = (is_entry && code.trial_active(offset, is_function))
            .then(|| unsafe { core::arch::x86_64::_rdtsc() });
        let mut helper_result = NativeSegment { code, base, origin, retry, generation, budget }
            .start(offset, resume_target, self.jit.code_epoch);
        self.jit.backoff_stats.physical_entries += 1;
        let first_entry_setup = first_entry_start.map(|start| start.elapsed());
        let first_entry_run = first_entry_start.map(|_| std::time::Instant::now());
        let vm = self as *mut VM;
        self.jit.active_segments += 1;
        let outer = self.jit.chain.enter_segment(&mut helper_result);
        let result = unsafe { run(fp, budget, vm, &raw mut helper_result) };
        if let Some(start) = trial_start {
            helper_result.trial_ticks = unsafe { core::arch::x86_64::_rdtsc() }
                .wrapping_sub(start)
                .max(1);
        }
        self.jit.chain.leave_segment(outer);
        self.jit.active_segments -= 1;
        if self.jit.active_segments == 0 {
            // No chained activation can still execute or return
            // into a retired callee body.
            self.jit.call_graveyard.clear();
            self.jit.code.drop_retired();
        }
        if new_osr && helper_result.code_epoch == self.jit.code_epoch {
            let exit = super::super::jit::decode_jit_exit(result, helper_result.segment.budget);
            self.jit.observe_osr_start(
                exit.kind == super::super::jit::JitExitKind::Return
                    && exit.completed.is_some_and(|n| n <= 512),
            );
        }
        if let (Some(setup), Some(run)) = (first_entry_setup, first_entry_run) {
            eprintln!(
                "jit-first-{} post_publish_setup_ns={} first_slice_ns={}",
                if is_function { "function" } else { "osr" },
                setup.as_nanos(),
                run.elapsed().as_nanos()
            );
        }
        self.finish_segment::<false>(&mut helper_result, result)
    }

    /// Have generated code ask for the function of new closures again, now that `stub` is
    /// generated.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(in crate::runtime::bytecode) fn forget_closures_of(
        &mut self,
        stub: HeapPtr<super::super::function::BytecodeFunction>,
    ) {
        for entry in self.jit.alloc_table.iter_mut() {
            if entry.extra == stub.as_ptr().addr() {
                *entry = Default::default();
            }
        }
    }

    /// Fast finish for a linked boundary (continuation-linked call
    /// IC): the resolver has already validated the transition, so
    /// only accounting, backoff bookkeeping, and -- for Ret --
    /// executing the return remain. The general finish_segment
    /// also handles raise/suspend/throw/alloc terminals and
    /// profiling, none of which can occur here; with stats on we
    /// keep using it so counters stay exact.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn finish_linked_segment(
        &mut self,
        helper_result: &mut JitHelperResult,
        result: u64,
    ) -> *const u8 {
        use super::super::jit::JitExitKind;
        if self.jit.stats_enabled {
            let Some(Ok(JitDispatchOutcome::Continue { pc, .. })) =
                self.finish_segment::<true>(helper_result, result)
            else {
                unreachable!("invalid linked frame boundary");
            };
            return pc;
        }
        let decoded = super::super::jit::decode_jit_exit(result, helper_result.segment.budget);
        debug_assert!(matches!(decoded.kind, JitExitKind::FrameHandoff | JitExitKind::Return));
        let completed = decoded.completed.expect("linked exits are accounted");
        helper_result.account(self, completed);
        let NativeSegment { ref code, base, origin, generation, .. } = helper_result.segment;
        let entry_pc = helper_result.entry_pc;
        let is_function = origin == JitEntryOrigin::Function;
        let is_entry = matches!(origin, JitEntryOrigin::Osr | JitEntryOrigin::Function);
        self.jit.stats.native_entries += 1;
        self.jit.stats.native_instructions += u64::from(completed);
        self.jit.earn_compile_credit(completed);
        if origin == JitEntryOrigin::Osr {
            self.jit.stats.osr_entries += 1;
            self.jit.stats.shared_osr_entries +=
                u64::from(entry_pc != code.entry || code.entry_is_function);
        } else if is_function {
            self.jit.stats.function_entries += 1;
        } else {
            match origin {
                JitEntryOrigin::VmReturn => self.jit.backoff_stats.return_vm_entries += 1,
                JitEntryOrigin::JitReturn => self.jit.backoff_stats.return_jit_entries += 1,
                JitEntryOrigin::Osr | JitEntryOrigin::Function => unreachable!(),
            }
            self.jit.backoff_stats.return_native_instructions += u64::from(completed);
            self.jit.backoff_stats.return_short_exits += u64::from(completed <= 8);
            let record_key = (code.id, entry_pc, helper_result.code_epoch);
            if self.jit.link_recorded_return != Some(record_key) {
                self.jit.link_recorded_return = Some(record_key);
                self.jit.code.record_return(
                    base,
                    entry_pc,
                    code.id,
                    Some(completed),
                    origin == JitEntryOrigin::VmReturn,
                    false,
                );
            }
        }
        if is_entry {
            let record_key = (code.id, entry_pc, helper_result.code_epoch);
            if self.jit.link_recorded_entry != Some(record_key) {
                self.jit.link_recorded_entry = Some(record_key);
                code.record_link(entry_pc, is_function, self.jit.adaptive_backoff, generation);
            }
        }
        if decoded.kind == JitExitKind::Return {
            let rust_caller = jit_return_bytecode(self, decoded.offset);
            debug_assert!(!rust_caller, "linked return to a Rust caller");
        }
        self.published_pc()
    }

    // Linked boundaries share exit accounting but do not penalize short function entries.
    // Only committed ordinary calls and prevalidated Ret reach this while the
    // native frame is still live. Neither case can execute JS or collect.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    fn finish_segment<const LINKED: bool>(
        &mut self,
        helper_result: &mut JitHelperResult,
        result: u64,
    ) -> Option<EvalResult<JitDispatchOutcome>> {
        use super::super::jit::{JitExitControl, JitExitKind};
        let decoded = super::super::jit::decode_jit_exit(result, helper_result.segment.budget);
        super::super::p1::chain_segment_exit(decoded.kind as u32, helper_result.chain_depth);
        if let Some(completed) = decoded.completed {
            helper_result.account(self, completed);
        }
        let NativeSegment { ref code, base, origin, retry, generation, .. } = helper_result.segment;
        let entry_pc = helper_result.entry_pc;
        let is_function = origin == JitEntryOrigin::Function;
        let is_entry = matches!(origin, JitEntryOrigin::Osr | JitEntryOrigin::Function);
        if LINKED && !matches!(decoded.kind, JitExitKind::FrameHandoff | JitExitKind::Return) {
            unreachable!("invalid linked exit kind");
        }
        let vm_return = origin == JitEntryOrigin::VmReturn;
        let call_handoff = vm_return
            && decoded.kind == JitExitKind::FrameHandoff
            && helper_result.error.is_none()
            && matches!(
                helper_result.instruction_opcode,
                Some(OpCode::Call | OpCode::CallWithReceiver | OpCode::CallVarargs)
            );
        if call_handoff
            && self.jit.stats_enabled
            && let Some(completed) = decoded.completed
        {
            let stats = &mut self.jit.backoff_stats;
            match completed {
                0..=8 => stats.return_vm_call_completed_le_8 += 1,
                9..=16 => stats.return_vm_call_completed_9_16 += 1,
                17..=24 => stats.return_vm_call_completed_17_24 += 1,
                25..=32 => stats.return_vm_call_completed_25_32 += 1,
                _ => stats.return_vm_call_completed_gt_32 += 1,
            }
        }
        // Capture the raw opcode before terminal execution can move or pop the frame.
        let profile_opcode = if self.jit.stats_enabled {
            self.jit.backoff_stats.native_backedges += helper_result.native_backedges;
            Some(helper_result.instruction_opcode.unwrap_or_else(|| {
                let function = self.stack_frame().closure().function_ptr();
                let instruction_pc = helper_result.instruction_offset.unwrap_or(decoded.offset);
                super::super::instruction::decode_width_and_opcode_at_index(
                    function.bytecode(),
                    instruction_pc as usize,
                )
                .opcode
            }))
        } else {
            None
        };
        // A pending Raise/Suspend may still fail allocation in the VM. Charge
        // it only when completion is known, just like native_instructions.
        let record_activation = |vm: &mut Self, completed| {
            // Unknown progress interrupts the VM-call streak but never charges
            // the shared short-return policy. The code may have moved or gone.
            if !is_entry {
                vm.jit.code.record_return(
                    base,
                    entry_pc,
                    code.id,
                    completed,
                    vm_return,
                    call_handoff,
                );
            }
            if let Some(opcode) = profile_opcode {
                let name = match origin {
                    JitEntryOrigin::Function => "function",
                    JitEntryOrigin::Osr => "osr",
                    JitEntryOrigin::VmReturn => "vm_return",
                    JitEntryOrigin::JitReturn => "jit_return",
                };
                super::super::jit::JitActivationExitProfile::record(
                    &mut vm.jit.activation_exit_profiles,
                    name,
                    origin as u8,
                    decoded.kind as u8,
                    opcode as usize,
                    completed,
                    || (format!("{:?}", decoded.kind), format!("{:?}", opcode)),
                );
            }
        };
        self.jit.stats.native_entries += 1;
        if origin == JitEntryOrigin::Osr {
            self.jit.stats.osr_entries += 1;
            self.jit.stats.shared_osr_entries +=
                u64::from(entry_pc != code.entry || code.entry_is_function);
        } else if is_function {
            self.jit.stats.function_entries += 1;
        } else {
            match origin {
                JitEntryOrigin::VmReturn => self.jit.backoff_stats.return_vm_entries += 1,
                JitEntryOrigin::JitReturn => self.jit.backoff_stats.return_jit_entries += 1,
                JitEntryOrigin::Osr | JitEntryOrigin::Function => unreachable!(),
            }
        }
        if !LINKED && decoded.control == JitExitControl::AllocTerminal {
            #[cfg(feature = "alloc_error")]
            if let Some(error @ EvalError::Alloc(_)) = helper_result.error.take() {
                if helper_result.origin == JitEffectOrigin::NamedStore {
                    self.jit.backoff_stats.set_named_property_alloc_exits += 1;
                }
                record_activation(self, None);
                return Some(Err(error));
            }
            unreachable!("JIT allocation exit without allocation error");
        }
        if decoded.control == JitExitControl::Terminated {
            assert!(matches!(helper_result.error.take(), Some(EvalError::Terminated)));
            record_activation(self, None);
            return Some(Err(EvalError::Terminated));
        }

        // Terminal instructions execute after native code has unwound. Decode
        // their source once, and publish the after-PC before allocating.
        let pending_raise = !LINKED && decoded.control == JitExitControl::Raise;
        let pending_suspend = !LINKED && decoded.control == JitExitControl::Suspend;
        let mut terminal_after = None;
        let mut suspend_return = None;
        if pending_raise || pending_suspend {
            use super::super::{instruction::decode_width_and_opcode_at_index, width::WidthEnum};
            let function = self.stack_frame().closure().function_ptr();
            let bytes = function.bytecode();
            let origin = decoded.offset as usize;
            assert!(origin < bytes.len(), "JIT returned an invalid terminal origin");
            let instruction = decode_width_and_opcode_at_index(bytes, origin);
            let operands = unsafe { bytes.as_ptr().add(instruction.opcode_index + 1) };
            helper_result.instruction_offset = Some(decoded.offset);
            helper_result.instruction_opcode = Some(instruction.opcode);
            helper_result.origin = JitEffectOrigin::Bytecode;
            macro_rules! execute_terminal {
                ($width:ty) => {
                    if pending_raise {
                        self.jit_execute_raise::<$width>(instruction.opcode, operands)
                            .map(|()| None)
                    } else {
                        self.jit_execute_suspend::<$width>(instruction.opcode, operands)
                    }
                };
            }
            // Terminal execution may allocate / create handles; only
            // the suspend value (raw, rooted by the generator/frame)
            // and a thrown value escape, via handle_scope escaping.
            let result = handle_scope!(self.cx(), unsafe {
                match instruction.width {
                    WidthEnum::Narrow => execute_terminal!(Narrow),
                    WidthEnum::Wide => execute_terminal!(Wide),
                    WidthEnum::ExtraWide => execute_terminal!(ExtraWide),
                }
            });
            // Re-read the function after allocation because GC may have moved it.
            let function = self.stack_frame().closure().function_ptr();
            terminal_after =
                Some((self.published_pc() as usize) - (function.bytecode().as_ptr() as usize));
            match result {
                Ok(Some(value)) => {
                    let (pc, rust_caller) = self.return_from_frame(value);
                    self.publish_pc(pc);
                    suspend_return = Some(rust_caller);
                }
                Ok(None) if pending_raise => {
                    unreachable!("terminal raise instruction returned normally")
                }
                Ok(None) => {}
                Err(error @ EvalError::Value(_)) => helper_result.error = Some(error),
                Err(EvalError::Terminated) => {
                    record_activation(self, None);
                    return Some(Err(EvalError::Terminated));
                }
                #[cfg(feature = "alloc_error")]
                Err(error @ EvalError::Alloc(_)) => {
                    record_activation(self, None);
                    return Some(Err(error));
                }
            }
        }
        record_activation(self, decoded.completed);
        if decoded.kind == JitExitKind::Unsupported
            && self.record_unused_exit(decoded.offset as usize)
        {
            // The next version has the block.
        } else if helper_result.chain_depth > 0
            && helper_result.chain_last_slot == chain::NO_SLOT
            && matches!(
                decoded.kind,
                JitExitKind::Guard | JitExitKind::Unsupported | JitExitKind::PropertyCacheMiss
            )
        {
            self.record_chain_exit();
        } else if helper_result.chain_depth > 0
            && matches!(decoded.kind, JitExitKind::Guard | JitExitKind::Unsupported)
        {
            // The chained callee guard-exited the whole segment.
            // Clear its chain entry and record the exit on the
            // callee's function-entry site so repeated short exits
            // cool it down and fill refuses it while cooling;
            // otherwise every call would chain in and exit again.
            let slot = helper_result.chain_last_slot as usize;
            if slot < super::jit_state::CALL_SLOTS && self.jit.call_table[slot].key != 0 {
                self.jit.retire_call_entry(slot);
                self.jit.backoff_stats.chain_clears += 1;
            }
            let callee_base = self
                .stack_frame()
                .closure()
                .function_ptr()
                .bytecode()
                .as_ptr()
                .addr();
            self.jit.code.record_function_exit(
                callee_base,
                decoded.offset as usize,
                decoded.kind as u32,
            );
        }
        if !is_entry && let Some(completed) = decoded.completed {
            self.jit.backoff_stats.return_native_instructions += u64::from(completed);
            self.jit.backoff_stats.return_short_exits += u64::from(completed <= 8);
        }
        let suspend_throw = pending_suspend && helper_result.error.is_some();

        if !LINKED
            && (decoded.kind == JitExitKind::Throw || pending_raise || suspend_throw)
            && self.jit.direct_gc_stress
        {
            // The generated frame and helper scope are gone. The throw value is
            // now rooted only through the enclosing scopes and normal JS roots.
            crate::runtime::gc::Heap::run_gc(self.cx(), crate::runtime::gc::GcType::Normal);
            self.jit.stats.gc_safepoints += 1;
            if helper_result.origin == JitEffectOrigin::NamedStore {
                self.jit.backoff_stats.set_named_property_post_throw_gc += 1;
            }
        }
        // Ret is executed once with the originating VM frame still current.
        let pending_return = decoded.control == JitExitControl::Return;
        let kind = if let Some(rust_caller) = suspend_return {
            if rust_caller {
                JitExitKind::DispatchReturn
            } else {
                JitExitKind::FrameHandoff
            }
        } else if suspend_throw {
            JitExitKind::Throw
        } else if pending_suspend {
            JitExitKind::Completed
        } else if pending_return {
            if jit_return_bytecode(self, decoded.offset) {
                JitExitKind::DispatchReturn
            } else {
                JitExitKind::FrameHandoff
            }
        } else if pending_raise {
            JitExitKind::Throw
        } else {
            decoded.kind
        };
        let reason = kind as u32;
        let next = if suspend_return.is_some() {
            decoded.offset as usize
        } else {
            terminal_after.unwrap_or(decoded.offset as usize)
        };
        let completed = decoded
            .completed
            .expect("non-allocation JIT exits are accounted");
        self.jit.stats.native_instructions += u64::from(completed);
        self.jit.earn_compile_credit(completed);
        if helper_result.trial_ticks != 0 && is_entry {
            code.record_trial_sample(entry_pc, is_function, helper_result.trial_ticks, completed);
        }
        if matches!(kind, JitExitKind::FrameHandoff | JitExitKind::DispatchReturn) {
            let instruction_pc = if pending_return {
                next
            } else {
                helper_result
                    .instruction_offset
                    .expect("handoff has an origin") as usize
            };
            if is_entry && LINKED {
                code.record_link(entry_pc, is_function, self.jit.adaptive_backoff, generation);
            } else if is_entry {
                code.record_exit(
                    entry_pc,
                    is_function,
                    instruction_pc,
                    reason,
                    completed,
                    self.jit.adaptive_backoff,
                    retry,
                    generation,
                );
            }
            self.record_jit_exit_profile(
                code.id,
                entry_pc,
                instruction_pc,
                next,
                reason,
                completed,
                helper_result,
                || {
                    if pending_return {
                        OpCode::Ret
                    } else {
                        helper_result
                            .instruction_opcode
                            .expect("handoff has an opcode")
                    }
                },
            );
            let normal_call = kind == JitExitKind::FrameHandoff
                && !pending_return
                && !pending_suspend
                && matches!(
                    helper_result.instruction_opcode,
                    Some(OpCode::Call | OpCode::CallWithReceiver | OpCode::CallVarargs)
                );
            let hot_link = normal_call && helper_result.hot_link;
            return Some(Ok(if kind == JitExitKind::DispatchReturn {
                JitDispatchOutcome::Return
            } else {
                JitDispatchOutcome::Continue {
                    pc: self.published_pc(),
                    reason,
                    normal_return: pending_return,
                    normal_call,
                    hot_link,
                }
            }));
        }
        if LINKED {
            unreachable!("linked exit failed to hand off the frame");
        }
        // Once native code has written slots we must never retry the original PC.
        // A direct helper may have moved the function. Never retain or reuse a
        // pre-call slice or HeapPtr across the generated call.
        let function = self.stack_frame().closure().function_ptr();
        let bytes = function.bytecode();
        assert!(
            next < bytes.len() || ((pending_raise || suspend_throw) && next == bytes.len()),
            "JIT returned an invalid continuation"
        );
        let next_pc = unsafe { bytes.as_ptr().add(next) };
        if matches!(kind, JitExitKind::Completed | JitExitKind::Throw) {
            assert_eq!(
                self.published_pc(),
                next_pc,
                "JIT helper returned a different continuation"
            );
        }
        let instruction_pc = if let Some(offset) = helper_result.instruction_offset {
            let offset = offset as usize;
            // Backoff still uses the failed own-store guard and its pre-store progress.
            if is_entry {
                code.record_exit(
                    entry_pc,
                    is_function,
                    offset,
                    if helper_result.origin != JitEffectOrigin::NamedStore {
                        reason
                    } else {
                        JitExitKind::PropertyCacheMiss as u32
                    },
                    if helper_result.origin != JitEffectOrigin::NamedStore {
                        completed
                    } else {
                        completed - 1
                    },
                    self.jit.adaptive_backoff,
                    retry,
                    generation,
                );
            }
            offset
        } else {
            if is_entry {
                code.record_exit(
                    entry_pc,
                    is_function,
                    next,
                    reason,
                    completed,
                    self.jit.adaptive_backoff,
                    retry,
                    generation,
                );
            }
            next
        };
        self.record_jit_exit_profile(
            code.id,
            entry_pc,
            instruction_pc,
            next,
            reason,
            completed,
            helper_result,
            || {
                super::super::instruction::decode_width_and_opcode_at_index(bytes, instruction_pc)
                    .opcode
            },
        );
        // A loop compiled for a dense array met a typed array: compile the
        // function again without assuming one. `base` is only valid while no
        // collection ran, and a chained callee may own the current frame.
        if decoded.kind == JitExitKind::Guard
            && let Some((head, slot)) = code.dense_loop
            && head == next
            && helper_result.code_epoch == current_epoch(self)
            && bytes.as_ptr().addr() == base
            && let object =
                unsafe { *((self.fp() as *const u8).offset(slot as isize) as *const Value) }
            && object.is_object()
            && object.as_object().is_typed_array()
            && self.jit.typed_array_loops.insert(base)
        {
            self.jit.evict_body(base);
        } else if decoded.kind == JitExitKind::Guard
            && let Some((head, misses)) = &code.cached_loop
            && *head == next
            && helper_result.code_epoch == current_epoch(self)
            && bytes.as_ptr().addr() == base
        {
            // A sum of fractions, for example, is an integer now and then. Without the
            // registers the loop takes both.
            misses.set(misses.get() + 1);
            if misses.get() == 64 && self.jit.uncached_loops.insert(base) {
                self.jit.evict_body(base);
            }
        }
        if matches!(decoded.kind, JitExitKind::Guard | JitExitKind::Unsupported) {
            let is_guard = decoded.kind == JitExitKind::Guard;
            if is_guard {
                self.jit.stats.guard_exits += 1;
            } else {
                self.jit.stats.unsupported_exits += 1;
            }
            if let Some(stats) = &mut self.jit.opcode_stats {
                let opcode = super::super::instruction::decode_width_and_opcode_at_index(
                    bytes,
                    instruction_pc,
                )
                .opcode;
                let stats = &mut stats[opcode as usize];
                if is_guard {
                    stats.guard_exits += 1;
                } else {
                    stats.unsupported_exits += 1;
                }
            }
        }
        if reason == 2 {
            self.jit.stats.budget_exits += 1;
        }
        if reason == 4 {
            self.jit.backoff_stats.property_cache_misses += 1;
        }
        if decoded.control == JitExitControl::ThrowAtOffset || pending_raise || suspend_throw {
            let Some(error @ EvalError::Value(_)) = helper_result.error.take() else {
                unreachable!("JIT throw exit without a thrown value");
            };
            return Some(Err(error));
        }
        assert!(helper_result.error.is_none(), "unexpected JIT helper error");
        Some(Ok(JitDispatchOutcome::Continue {
            pc: next_pc,
            reason,
            normal_return: false,
            normal_call: false,
            hot_link: false,
        }))
    }

    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    unsafe fn jit_execute_suspend<W: Width>(
        &mut self,
        opcode: OpCode,
        operands: *const u8,
    ) -> EvalResult<Option<Value>> {
        macro_rules! execute {
            ($ty:ident, $method:ident, $map:expr) => {{
                let instr = unsafe { operands.cast::<$ty<W>>().read_unaligned() };
                let after = unsafe { operands.add(std::mem::size_of::<$ty<W>>()) };
                self.publish_pc(after);
                self.$method(&instr).map($map)
            }};
        }
        match opcode {
            OpCode::GeneratorStart => {
                execute!(GeneratorStartInstruction, execute_generator_start, Some)
            }
            OpCode::Yield => execute!(YieldInstruction, execute_yield, |value| value),
            OpCode::Await => execute!(AwaitInstruction, execute_await, Some),
            _ => unreachable!("invalid JIT suspend opcode"),
        }
    }

    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    unsafe fn jit_execute_raise<W: Width>(
        &mut self,
        opcode: OpCode,
        operands: *const u8,
    ) -> EvalResult<()> {
        macro_rules! instruction {
            ($ty:ident) => {{
                let instr = unsafe { &*operands.cast::<$ty<W>>() };
                self.publish_pc_after(instr);
                instr
            }};
        }
        match opcode {
            OpCode::Throw => {
                let instr = instruction!(ThrowInstruction);
                #[cfg(all(test, feature = "alloc_error"))]
                super::alloc_failure_tests::inject_terminal_raise()?;
                Err(EvalError::Value(self.prepare_throw(instr)?))
            }
            OpCode::Rethrow => {
                let instr = instruction!(RethrowInstruction);
                Err(EvalError::Value(self.read_register(instr.error()).to_handle(self.cx())))
            }
            OpCode::ErrorConst => {
                let instr = instruction!(ErrorConstInstruction);
                self.execute_error_const(instr)
            }
            OpCode::ThrowNewError => {
                let instr = instruction!(ThrowNewErrorInstruction);
                self.execute_throw_new_error(instr)
            }
            _ => unreachable!("invalid JIT raise opcode"),
        }
    }

    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    unsafe fn jit_execute_call<W: Width>(
        vm: *mut VM,
        operands: *const u8,
        result: *mut JitHelperResult,
    ) -> Option<EvalResult<usize>> {
        let instr = unsafe { operands.cast::<CallWithReceiverInstruction<W>>().read() };
        let vm = unsafe { &mut *vm };
        if instr.argc().value().to_usize() != 0 {
            return None;
        }
        let function = vm.read_register(instr.function());
        let closure = function.as_opt::<ClosureObject>()?;
        if closure.function_ptr().is_class_constructor()
            || closure.function_ptr().runtime_function_id().is_some()
        {
            return None;
        }
        let receiver = vm.read_register(instr.receiver());
        let after_pc =
            vm.get_pc_after(unsafe { &*operands.cast::<CallWithReceiverInstruction<W>>() });
        let cx = vm.cx();
        let dest = instr.dest();
        unsafe { &mut *result }.account_helper(vm);
        vm.publish_pc(after_pc);
        vm.jit.method_call_depth += 1;
        let completion = handle_scope!(cx, {
            let function = function.to_handle(cx);
            let receiver = receiver.to_handle(cx);
            vm.call_from_rust(function, receiver, &[]).map(|value| {
                vm.write_register(dest, *value);
            })
        })
        .map(|()| after_pc.addr());
        vm.jit.method_call_depth -= 1;
        Some(completion)
    }

    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    unsafe fn jit_execute_set_named_property<W: Width>(
        vm: *mut VM,
        operands: *const u8,
    ) -> EvalResult<usize> {
        let instr = operands.cast::<SetNamedPropertyInstruction<W>>();
        let (cx, after_pc) = unsafe {
            let vm = &mut *vm;
            let instr = &*instr;
            let after_pc = vm.get_pc_after(instr);
            let stored = if !vm.jit.stats_enabled {
                vm.execute_set_named_property_fast(instr)
            } else {
                #[cfg(all(test, feature = "alloc_error"))]
                alloc_failure_tests::observe_store(vm, instr);
                vm.jit.backoff_stats.set_named_property_generic_calls += 1;
                let object_value = vm.read_register(instr.object());
                if object_value.is_object() {
                    let object = object_value.as_object();
                    let cache = vm.get_cache(instr.cache_index());
                    let is_poly = matches!(cache, Cache::Polymorphic(_));
                    let value = vm.read_register(instr.value());
                    match Self::try_match_set_named_property(cache, object, value) {
                        Some(SetNamedPropertyCacheResult::Success) => {
                            if is_poly {
                                vm.jit
                                    .backoff_stats
                                    .set_named_property_vm_fast_poly_own_hits += 1;
                                let shape = object.shape_ptr();
                                if !shape.is_map_mode() && !shape.is_prototype_object() {
                                    vm.jit
                                        .backoff_stats
                                        .set_named_property_vm_fast_poly_own_eligible_hits += 1;
                                }
                            }
                            true
                        }
                        Some(SetNamedPropertyCacheResult::Transition { new_shape, location }) => {
                            let stored = Self::set_named_property_transition_no_grow(
                                object, new_shape, location, value,
                            );
                            if stored {
                                vm.jit
                                    .backoff_stats
                                    .set_named_property_vm_fast_transition_hits += 1;
                            }
                            stored
                        }
                        _ => false,
                    }
                } else {
                    false
                }
            };
            vm.publish_pc(after_pc);
            if stored {
                vm.jit.backoff_stats.set_named_property_vm_fast_hits += 1;
                return Ok(after_pc.addr());
            }
            vm.jit.backoff_stats.set_named_property_slow_calls += 1;
            (vm.cx(), after_pc.addr())
        };
        // Operands are integers. Copy them out of the movable bytecode before
        // entering the runtime, which may also recursively enter native code.
        let instr = unsafe { instr.read() };
        handle_scope!(cx, unsafe { (&mut *vm).execute_set_named_property_slow(&instr) })
            .map(|()| after_pc)
    }
}

#[cfg(all(test, any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
mod builtin_fast_path_tests {
    use super::{BuiltinFastPath, RuntimeFunction, RuntimeFunctionId};

    #[test]
    fn runtime_functions_select_one_fast_path() {
        for (path, functions) in BuiltinFastPath::FAMILIES {
            for function in *functions {
                assert!(BuiltinFastPath::for_id(function.to_id()) == *path);
            }
        }
        assert!(
            BuiltinFastPath::for_id(RuntimeFunction::MathObject_sqrt.to_id())
                == BuiltinFastPath::BuiltinOp
        );
        // Host functions are registered past the builtin IDs.
        assert!(BuiltinFastPath::for_id(RuntimeFunctionId::MAX) == BuiltinFastPath::None);
    }
}
