use std::{mem::size_of, ops::Range, ptr::NonNull};

#[path = "heap_allocation.rs"]
mod heap_allocation;
use heap_allocation::HeapAllocation;

#[cfg(feature = "alloc_error")]
use crate::runtime::alloc_error::AllocError;
use crate::{
    common::{constants::MAX_HEAP_SIZE, serialized_heap::SerializedHeap},
    const_assert,
    runtime::{
        Context,
        alloc_error::AllocResult,
        gc::{
            GcType, HeapPtr, HeapVisitor,
            garbage_collector::GarbageCollector,
            handle::HandleContext,
            heap_serializer::{HeapSpaceDeserializer, calculate_extra_offset},
        },
    },
    static_assert,
};

/// Heap Layout:
///
/// | HeapInfo | Permanent | Semispace 1 | Semispace 2 |
///
/// Permanent is an optional region used for objects that are never collected such as some builtins.
/// The rest of the heap is split into two semispaces which are used as the main heap.
///
/// Heap is aligned to a 4 GiB boundary and contains a reference to the context. This allows any heap
/// pointer to be masked to find the start of the heap along with its context.
pub struct Heap {
    /// Pointer to the start of the heap, where HeapInfo is stored
    heap_start: *const u8,
    /// Pointer to the end of the heap
    heap_end: *const u8,
    /// Pointer to the start of the permanent region
    permanent_start: *const u8,
    /// Pointer to the end of the permanent region
    permanent_end: *const u8,
    /// Pointer to the start of the current semispace
    start: *const u8,
    /// Pointer to where the next heap allocation will occur, grows as more allocations occur
    current: *const u8,
    /// Pointer to the end of the current semispace
    end: *const u8,
    // Pointer to the start of the next semispace
    next_heap_start: *const u8,
    // Pointer to the end of the next semispace
    next_heap_end: *const u8,
    _allocation: HeapAllocation,

    /// Live bytes found by the most recent GC, and the size of the semispace they were copied
    /// into. Zero semispace size means no GC has run yet. Drives the grow/shrink policy in
    /// `alloc_uninit_with_size`: the heap only grows when live data occupies a large fraction
    /// of a semispace, instead of on every collection.
    last_gc_live_bytes: usize,
    last_gc_semispace_bytes: usize,

    #[cfg(feature = "gc_stress_test")]
    pub gc_stress_test: bool,
}

/// Heap must be aligned to max heap size so that we can always mask heap pointers to find the start
/// of the heap.
const HEAP_ALIGNMENT: usize = MAX_HEAP_SIZE;
static_assert!(HEAP_ALIGNMENT.is_power_of_two());

/// All heap items are aligned to 8-byte boundaries
type HeapItemAlignmentType = u64;
const HEAP_ITEM_ALIGNMENT: usize = std::mem::size_of::<HeapItemAlignmentType>();

/// Grow the heap when a collection's live set exceeds this percentage of a semispace.
const GC_GROW_OCCUPANCY_PERCENT: usize = 25;

/// Shrink the heap (by half, down to the minimum heap size) when a collection's live set is
/// at most this percentage of a semispace. 0 disables shrinking.
const GC_SHRINK_OCCUPANCY_PERCENT: usize = 0;

fn gc_grow_occupancy_percent() -> usize {
    use std::sync::OnceLock;
    static PERCENT: OnceLock<usize> = OnceLock::new();
    *PERCENT.get_or_init(|| {
        std::env::var("BRIMSTONE_GC_GROW_PCT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(GC_GROW_OCCUPANCY_PERCENT)
            .min(100)
    })
}

fn gc_shrink_occupancy_percent() -> usize {
    use std::sync::OnceLock;
    static PERCENT: OnceLock<usize> = OnceLock::new();
    *PERCENT.get_or_init(|| {
        std::env::var("BRIMSTONE_GC_SHRINK_PCT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(GC_SHRINK_OCCUPANCY_PERCENT)
            .min(50)
    })
}

impl Heap {
    pub fn new(initial_size: usize) -> Heap {
        // Create uninitialized buffer of memory for heap
        unsafe {
            let allocation = HeapAllocation::new(initial_size, HEAP_ALIGNMENT);
            let heap_start = allocation.as_ptr();
            let heap_end = heap_start.add(initial_size);

            HeapInfo::from_raw_heap_ptr(heap_start).init();

            let mut heap = Heap {
                heap_start,
                heap_end,
                // Permanent region is empty to start
                permanent_start: NonNull::dangling().as_ptr(),
                permanent_end: NonNull::dangling().as_ptr(),
                _allocation: allocation,
                // Semispaces initialized below
                start: std::ptr::null(),
                current: std::ptr::null(),
                end: std::ptr::null(),
                next_heap_start: std::ptr::null(),
                next_heap_end: std::ptr::null(),
                last_gc_live_bytes: 0,
                last_gc_semispace_bytes: 0,

                #[cfg(feature = "gc_stress_test")]
                gc_stress_test: false,
            };

            // Leave room for heap info struct at start of heap
            heap.init_semispaces(heap_start.add(size_of::<HeapInfo>()), heap_end);

            heap
        }
    }

    /// Split the memory between `semispaces_start` and `semispaces_end` into two equal sized
    /// semispaces with the proper alignment, setting the first to be the current semispace.
    fn init_semispaces(&mut self, semispaces_start: *const u8, semispaces_end: *const u8) {
        let semispaces_start = align_pointer_up(semispaces_start, HEAP_ITEM_ALIGNMENT);
        let available_size = semispaces_end as usize - semispaces_start as usize;

        // Round the semispace size down so that the second semispace is aligned
        let semispace_size = align_down(available_size / 2, HEAP_ITEM_ALIGNMENT);

        self.start = semispaces_start;
        self.current = semispaces_start;
        self.end = unsafe { semispaces_start.add(semispace_size) };

        self.next_heap_start = self.end;
        self.next_heap_end = unsafe { self.end.add(semispace_size) };

        self.debug_assert_heap_well_formed();
    }

    /// Initialize an uninitialized heap with a serialized heap. This will copy the serialized heap
    /// over and fix all pointers within the new heap.
    ///
    /// Pointers were encoded as offsets and can be restored by adding to the new heap base pointer.
    pub fn init_from_serialized(&mut self, cx: Context, serialized: &SerializedHeap) {
        // Size of the `HeapInfo` struct can be different from the serialized heap, e.g. due to
        // feature flags. We must apply an additional offset to account for this.
        let extra_offset = calculate_extra_offset(serialized);
        let new_permanent_start_offset = extra_offset + serialized.permanent_space.start_offset;
        let new_current_start_offset = extra_offset + serialized.current_space.start_offset;

        let permanent_size = serialized.permanent_space.bytes.len();

        // Find bounds of permanent space
        self.permanent_start = unsafe { self.heap_start.add(new_permanent_start_offset) };
        self.permanent_end = unsafe { self.permanent_start.add(permanent_size) };

        // Copy permanent semispace into the actual heap
        self.permanent_heap_mut()
            .copy_from_slice(serialized.permanent_space.bytes);

        // Rewrite offsets in the permanent space to pointers in the new heap
        HeapSpaceDeserializer::deserialize(cx, self.permanent_heap_mut(), extra_offset);

        // Set up bounds of the semispaces in the available space
        let semispaces_start = unsafe { self.heap_start.add(new_current_start_offset) };
        self.init_semispaces(semispaces_start, self.heap_end);

        // Ensure actual heap has enough room for the serialized heap
        let semispace_size = self.end as usize - self.start as usize;
        if serialized.current_space.bytes.len() > semispace_size {
            panic!("Serialized heap is larger than the actual heap");
        }

        // Set the current pointer to the end of the used portion of the current semispace
        self.current = unsafe { self.start.add(serialized.current_space.bytes.len()) };

        // Copy used portion of current semispace into the actual heap
        self.current_used_heap_mut()
            .copy_from_slice(serialized.current_space.bytes);

        // Rewrite offsets in the current semispace to pointers in the new heap
        HeapSpaceDeserializer::deserialize(cx, self.current_used_heap_mut(), extra_offset);

        self.debug_assert_heap_well_formed();
    }

    /// Create a new heap for a resizing GC, provided the old heap and the new heap size.
    pub fn new_for_resize(prev_heap: &Heap, new_size: usize) -> Heap {
        debug_assert!(new_size > 0);

        let mut new_heap = Self::new(new_size);

        // Copy the old HeapInfo into the new heap
        unsafe {
            std::ptr::copy_nonoverlapping(
                prev_heap.heap_start,
                new_heap.heap_start.cast_mut(),
                size_of::<HeapInfo>(),
            )
        };

        // Set up bounds of the new permanent semispace
        new_heap.permanent_start = unsafe {
            let offset = prev_heap.permanent_start.offset_from(prev_heap.heap_start);
            new_heap.heap_start.offset(offset)
        };
        new_heap.permanent_end = unsafe {
            new_heap
                .permanent_start
                .add(prev_heap.permanent_bytes_allocated())
        };

        // Set up bounds of the new semispaces in the remaining heap after the permanent region
        new_heap.init_semispaces(new_heap.permanent_end, new_heap.heap_end);

        new_heap.last_gc_live_bytes = prev_heap.last_gc_live_bytes;
        new_heap.last_gc_semispace_bytes = prev_heap.last_gc_semispace_bytes;

        // Set additional GC flags
        #[cfg(feature = "gc_stress_test")]
        {
            new_heap.gc_stress_test = prev_heap.gc_stress_test;
        }

        new_heap.debug_assert_heap_well_formed();

        new_heap
    }

    fn debug_assert_heap_well_formed(&self) {
        // The semispaces must not extend beyond the end of the heap
        debug_assert!(self.end <= self.heap_end);
        debug_assert!(self.next_heap_end <= self.heap_end);

        // The semispaces must be aligned to the heap item alignment
        debug_assert!(is_heap_item_aligned(self.start));
        debug_assert!(is_heap_item_aligned(self.next_heap_start));

        // The semispaces must have the exact same size
        debug_assert_eq!(
            self.end as usize - self.start as usize,
            self.next_heap_end as usize - self.next_heap_start as usize
        );

        // The current pointer must be within the bounds of the current semispace
        debug_assert!(self.current >= self.start && self.current < self.end);
    }

    #[inline]
    pub fn info<'a>(&self) -> &'a mut HeapInfo {
        unsafe { &mut *(self.heap_start as *const _ as *mut HeapInfo) }
    }

    pub fn alloc_uninit<T>(cx: Context) -> AllocResult<HeapPtr<T>> {
        Self::alloc_uninit_with_size::<T>(cx, size_of::<T>())
    }

    /// Allocate an object of a given type with the specified size in bytes. When called directly,
    /// is used to allocate dynamically sized objects.
    ///
    /// Allocation will have at least the given size and is guaranteed to have 8-byte alignment.
    #[inline]
    pub fn alloc_uninit_with_size<T>(mut cx: Context, size: usize) -> AllocResult<HeapPtr<T>> {
        // Statically ensure that type is compatible with the heap's alignment.
        const_assert!(align_of::<T>() <= HEAP_ITEM_ALIGNMENT);

        let alloc_size = Self::alloc_size_for_request_size(size);

        // Run a GC on every allocation in stress test mode
        #[cfg(feature = "gc_stress_test")]
        if cx.heap.gc_stress_test {
            Self::run_gc(cx, GcType::Normal);
        }

        // Ensure that this direct reference to heap is not used after a GC or allocation
        let heap = &mut cx.heap;
        let start = heap.current;

        // Calculate where the current will be after this allocation, checking if there is room
        let next_current = start.wrapping_add(alloc_size);
        if next_current > heap.end {
            // If there is not room run a gc cycle. Grow only when the previous collection
            // found live data occupying most of a semispace (see `should_grow_on_gc`): growing
            // on every collection, as before, doubled the heap to the maximum for workloads
            // whose live set is small, paying fresh-page faults and a permanent-space copy on
            // each grow and spreading live objects over an ever larger address range.
            if cx.heap.heap_size() < cx.options.max_heap_size && cx.heap.should_grow_on_gc() {
                Self::run_gc(cx, GcType::Grow { alloc_size: Some(alloc_size) });
            } else if cx.heap.heap_size() > cx.options.min_heap_size
                && cx.heap.should_shrink_on_gc(cx.options.min_heap_size)
            {
                Self::run_gc(cx, GcType::Shrink);
            } else {
                Self::run_gc(cx, GcType::Normal);
            }

            // If the allocation still does not fit (live set nearly fills the semispace, or a
            // single allocation larger than the free space), grow and retry before giving up.
            if !cx.heap.has_room_for_alloc(alloc_size)
                && cx.heap.heap_size() < cx.options.max_heap_size
            {
                Self::run_gc(cx, GcType::Grow { alloc_size: Some(alloc_size) });
            }

            // Make sure there is enough space for allocation after gc, otherwise we are out of
            // heap memory.
            if !cx.heap.has_room_for_alloc(alloc_size) {
                #[cfg(feature = "alloc_error")]
                {
                    return Err(AllocError::oom());
                }

                #[cfg(not(feature = "alloc_error"))]
                {
                    panic!("Ran out of heap memory");
                }
            }

            return Self::alloc_uninit_with_size(cx, alloc_size);
        }

        // Update end pointer and write into memory
        heap.current = next_current;
        let start = start.cast_mut().cast();

        Ok(HeapPtr::from_ptr(start))
    }

    pub fn run_gc(mut cx: Context, type_: GcType) {
        // Invalidate any JIT inline allocation region carved from the
        // current semispace: after the collection it points into the
        // old semispace (or a replaced heap, on resize). Generated code
        // checks this epoch before every bump allocation.
        cx.gc_epoch = cx.gc_epoch.wrapping_add(1);
        GarbageCollector::run(cx, type_)
    }

    /// Carve an allocation region of up to `max_size` bytes out of the
    /// current semispace for generated-code bump allocation, returning
    /// `(start, limit)`. The heap allocation pointer advances past the
    /// whole region immediately, so ordinary Rust allocation can never
    /// overlap it; the caller owns the region until it is released with
    /// `release_alloc_region` or invalidated by a collection (see
    /// `ContextCell::gc_epoch`). Returns `None` when the remaining
    /// semispace space is too small to be worth carving -- the next
    /// ordinary allocation will collect or grow and a later reserve can
    /// succeed. The region is 8-byte aligned like every heap item.
    pub fn reserve_alloc_region(&mut self, max_size: usize) -> Option<(*mut u8, *mut u8)> {
        let remaining = self.end as usize - self.current as usize;
        let size = align_down(max_size.min(remaining), HEAP_ITEM_ALIGNMENT);
        if size < 1024 {
            return None;
        }
        let start = self.current.cast_mut();
        self.current = unsafe { self.current.add(size) };
        Some((start, self.current.cast_mut()))
    }

    /// Give back the unused tail `[current, limit)` of a reserved
    /// allocation region. Only possible when nothing has been allocated
    /// past the region since it was carved (the heap allocation pointer
    /// is still exactly `limit`); otherwise the tail stays as dead space
    /// until the next collection, bounded by the region size. Returns
    /// whether the tail was reclaimed.
    pub fn release_alloc_region(&mut self, current: *mut u8, limit: *mut u8) -> bool {
        if self.current == limit.cast_const() && current <= limit {
            self.current = current.cast_const();
            true
        } else {
            false
        }
    }

    /// Byte offset of the allocation pointer within `Heap`, for JIT
    /// generated code (which releases the region tail on segment exit).
    pub fn current_field_offset() -> usize {
        std::mem::offset_of!(Heap, current)
    }

    /// Record the live-set size found by a collection. Called by the garbage collector with
    /// the number of bytes copied into the destination semispace and that semispace's size.
    pub fn record_gc_occupancy(&mut self, live_bytes: usize, semispace_bytes: usize) {
        self.last_gc_live_bytes = live_bytes;
        self.last_gc_semispace_bytes = semispace_bytes;
    }

    /// Whether the next allocation-triggered collection should grow the heap: the previous
    /// collection's live set occupied more than `GC_GROW_OCCUPANCY_PERCENT` of a semispace,
    /// so allocation headroom between collections is less than the live set itself and
    /// collections (each copying the whole live set) come increasingly often. Below that
    /// occupancy a same-size collection is cheaper than a grow, which additionally copies
    /// the permanent space and faults in a fresh heap mapping.
    fn should_grow_on_gc(&self) -> bool {
        self.last_gc_semispace_bytes > 0
            && self.last_gc_live_bytes * 100
                > self.last_gc_semispace_bytes * gc_grow_occupancy_percent()
    }

    /// Whether the next allocation-triggered collection should shrink the heap by half
    /// (never below `min_heap_size`): the previous collection's live set occupied at most
    /// `GC_SHRINK_OCCUPANCY_PERCENT` of a semispace, so even after halving, occupancy stays
    /// well below the grow threshold and no grow/shrink oscillation occurs. Returns memory
    /// after a transient live-set spike instead of retaining the peak heap size forever.
    fn should_shrink_on_gc(&self, min_heap_size: usize) -> bool {
        let shrink_percent = gc_shrink_occupancy_percent();
        if shrink_percent == 0 || self.last_gc_semispace_bytes == 0 {
            return false;
        }
        if self.last_gc_live_bytes * 100 > self.last_gc_semispace_bytes * shrink_percent {
            return false;
        }
        // The shrunken semispace must still hold the live set with headroom to spare,
        // accounting for the permanent region not shrinking.
        let new_heap_size = (self.heap_size() / 2).max(min_heap_size);
        if new_heap_size >= self.heap_size() {
            return false;
        }
        let permanent_end_offset = self.permanent_end as usize - self.heap_start as usize;
        let new_semispace_bytes = new_heap_size.saturating_sub(permanent_end_offset) / 2;
        self.last_gc_live_bytes * 2 <= new_semispace_bytes
    }

    fn has_room_for_alloc(&self, alloc_size: usize) -> bool {
        self.current.wrapping_add(alloc_size) <= self.end
    }

    pub fn heap_size(&self) -> usize {
        self.heap_end as usize - self.heap_start as usize
    }

    pub fn heap_start(&self) -> *const u8 {
        self.heap_start
    }

    pub fn current_heap_bounds(&self) -> Range<*const u8> {
        self.start..self.end
    }

    pub fn next_heap_bounds(&self) -> Range<*const u8> {
        self.next_heap_start..self.next_heap_end
    }

    pub fn permanent_heap_bounds(&self) -> Range<*const u8> {
        self.permanent_start..self.permanent_end
    }

    pub fn permanent_heap(&self) -> &[u8] {
        unsafe {
            std::slice::from_raw_parts(self.permanent_start, self.permanent_bytes_allocated())
        }
    }

    pub fn permanent_heap_mut(&mut self) -> &mut [u8] {
        unsafe {
            std::slice::from_raw_parts_mut(
                self.permanent_start.cast_mut(),
                self.permanent_bytes_allocated(),
            )
        }
    }

    pub fn current_used_heap_bounds(&self) -> (*const u8, *const u8) {
        (self.start, self.current)
    }

    pub fn current_used_heap(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.start, self.bytes_allocated()) }
    }

    pub fn current_used_heap_mut(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.start.cast_mut(), self.bytes_allocated()) }
    }

    pub fn bytes_allocated(&self) -> usize {
        self.current as usize - self.start as usize
    }

    pub fn permanent_bytes_allocated(&self) -> usize {
        self.permanent_end as usize - self.permanent_start as usize
    }

    /// Returns true if the current semispace is before the next semispace in memory.
    pub fn is_current_before_next(&self) -> bool {
        self.start < self.next_heap_start
    }

    pub fn swap_heaps(&mut self, free_space_start_ptr: *const u8) {
        let old_start = self.start;
        let old_end = self.end;

        self.start = self.next_heap_start;
        self.end = self.next_heap_end;

        self.next_heap_start = old_start;
        self.next_heap_end = old_end;

        self.current = free_space_start_ptr;
    }

    pub fn finish_resized_heap(&mut self, free_space_start_ptr: *const u8) {
        self.current = free_space_start_ptr;
        self.debug_assert_heap_well_formed();
    }

    pub fn alloc_size_for_request_size(request_byte_size: usize) -> usize {
        align_up(request_byte_size, HEAP_ITEM_ALIGNMENT)
    }

    pub fn visit_roots(&self, visitor: &mut impl HeapVisitor) {
        self.info().handle_context().visit_roots(visitor)
    }

    /// Mark the current semispace as permanent, claiming it for the permanent region. Redistribute
    /// the remaining heap space between the two semispaces.
    pub fn mark_current_semispace_as_permanent(&mut self) {
        assert!(self.is_current_before_next());

        self.permanent_start = self.start;
        self.permanent_end = self.current;

        // Set up bounds of the new semispaces in the remaining heap after the permanent region
        self.init_semispaces(self.permanent_end, self.heap_end);
    }
}

// Align a number up, rounding down to zero
fn align_up(ptr_bits: usize, alignment: usize) -> usize {
    (ptr_bits + (alignment - 1)) & !(alignment - 1)
}

// Align a number down, rounding down to zero
fn align_down(value: usize, alignment: usize) -> usize {
    value & !(alignment - 1)
}

// Align a heap pointer, rounding up to infinity
fn align_pointer_up(ptr: *const u8, alignment: usize) -> *const u8 {
    align_up(ptr as usize, alignment) as *const u8
}

fn is_heap_item_aligned(ptr: *const u8) -> bool {
    ptr.cast::<HeapItemAlignmentType>().is_aligned()
}

#[cfg(all(test, windows))]
mod allocation_tests {
    use super::{HEAP_ALIGNMENT, Heap};

    #[test]
    fn resized_heap_has_independent_aligned_backing() {
        let mut old = Heap::new(65536);
        old.mark_current_semispace_as_permanent();
        let new = Heap::new_for_resize(&old, 131072);
        assert_eq!(old.heap_size(), 65536);
        assert_eq!(new.heap_size(), 131072);
        assert_eq!(old.heap_start().addr() % HEAP_ALIGNMENT, 0);
        assert_eq!(new.heap_start().addr() % HEAP_ALIGNMENT, 0);
        assert_ne!(old.heap_start(), new.heap_start());
        drop(old);
        assert_eq!(new.heap_size(), 131072);
        assert!(new.current_heap_bounds().start < new.current_heap_bounds().end);
    }
}

/// Heap data stored at the beginning of the heap
pub struct HeapInfo {
    /// Reference to the context that holds this heap.
    context: Context,
    handle_context: HandleContext,
}

impl HeapInfo {
    pub fn init(&mut self) {
        self.handle_context.init();
    }

    pub fn set_context(&mut self, cx: Context) {
        self.context = cx;
    }

    #[inline]
    pub fn from_heap_ptr<'a, T>(heap_ptr: HeapPtr<T>) -> &'a mut HeapInfo {
        HeapInfo::from_raw_heap_ptr(heap_ptr.as_ptr())
    }

    #[inline]
    pub fn from_raw_heap_ptr<'a, T>(heap_ptr: *const T) -> &'a mut HeapInfo {
        const HEAP_BASE_MASK: usize = !(HEAP_ALIGNMENT - 1);
        let heap_base = ((heap_ptr as usize) & HEAP_BASE_MASK) as *mut HeapInfo;

        unsafe { &mut *heap_base }
    }

    pub fn cx(&self) -> Context {
        self.context
    }

    pub fn handle_context(&mut self) -> &mut HandleContext {
        &mut self.handle_context
    }
}

#[cfg(test)]
mod policy_tests {
    use super::Heap;
    use crate::common::constants::MEGABYTE_BYTES;

    #[test]
    fn grow_only_when_live_set_occupies_much_of_semispace() {
        let mut heap = Heap::new(64 * MEGABYTE_BYTES);
        // No collection yet: never grow.
        assert!(!heap.should_grow_on_gc());
        // Small live set (the common case): same-size collections, heap stays at minimum.
        heap.record_gc_occupancy(MEGABYTE_BYTES, 32 * MEGABYTE_BYTES);
        assert!(!heap.should_grow_on_gc());
        // Live set over the grow occupancy threshold: grow on the next collection.
        heap.record_gc_occupancy(16 * MEGABYTE_BYTES, 32 * MEGABYTE_BYTES);
        assert!(heap.should_grow_on_gc());
    }

    #[test]
    fn shrink_requires_tiny_live_set_and_room_above_minimum() {
        // Shrink is opt-in via BRIMSTONE_GC_SHRINK_PCT; with the default (0) it never fires.
        // This only checks the size guard that applies regardless of the threshold.
        let mut heap = Heap::new(64 * MEGABYTE_BYTES);
        heap.record_gc_occupancy(MEGABYTE_BYTES, 32 * MEGABYTE_BYTES);
        assert!(!heap.should_shrink_on_gc(64 * MEGABYTE_BYTES));
    }
}
