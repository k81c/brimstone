//! Owns the backing allocation separately from the heap's logical bounds.

use std::{alloc::Layout, ptr::NonNull};

pub(super) struct HeapAllocation {
    base: NonNull<u8>,
    #[cfg(windows)]
    reservation: NonNull<u8>,
    #[cfg(not(windows))]
    layout: Layout,
}

impl HeapAllocation {
    pub(super) fn new(size: usize, alignment: usize) -> Self {
        assert!(size > 0 && size <= alignment);
        let layout = Layout::from_size_align(size, alignment).expect("invalid heap layout");

        #[cfg(windows)]
        {
            use std::ffi::c_void;
            const MEM_COMMIT: u32 = 0x1000;
            const MEM_RESERVE: u32 = 0x2000;
            const PAGE_READWRITE: u32 = 0x04;

            // The reservation contains an aligned logical heap even in the worst case.
            // Only the requested logical range is committed (rounded by Windows to pages).
            let reservation_size = size
                .checked_add(alignment - 1)
                .unwrap_or_else(|| std::alloc::handle_alloc_error(layout));
            let reservation = unsafe {
                VirtualAlloc(std::ptr::null_mut(), reservation_size, MEM_RESERVE, PAGE_READWRITE)
            };
            let reservation = NonNull::new(reservation.cast::<u8>())
                .unwrap_or_else(|| std::alloc::handle_alloc_error(layout));
            let offset = reservation.as_ptr().addr().wrapping_neg() & (alignment - 1);
            let base = unsafe { NonNull::new_unchecked(reservation.as_ptr().add(offset)) };
            // Construct the owner before committing so failure releases the reservation.
            let allocation = Self { base, reservation };
            // Values encode heap pointers in their low 48 bits.
            if base
                .as_ptr()
                .addr()
                .checked_add(size - 1)
                .is_none_or(|end| end >> 48 != 0)
            {
                drop(allocation);
                std::alloc::handle_alloc_error(layout);
            }
            let committed = unsafe {
                VirtualAlloc(base.as_ptr().cast::<c_void>(), size, MEM_COMMIT, PAGE_READWRITE)
            };
            if committed != base.as_ptr().cast::<c_void>() {
                drop(allocation);
                std::alloc::handle_alloc_error(layout);
            }
            allocation
        }

        #[cfg(not(windows))]
        {
            let base = unsafe { std::alloc::alloc(layout) };
            let base = NonNull::new(base).unwrap_or_else(|| std::alloc::handle_alloc_error(layout));
            #[cfg(target_os = "linux")]
            use_huge_pages(base.as_ptr(), size);
            Self { base, layout }
        }
    }

    pub(super) fn as_ptr(&self) -> *mut u8 {
        self.base.as_ptr()
    }
}

/// Back the heap with huge pages where it is used, except for the start of each semispace:
/// a small script does not need more than that. Without them, a script that allocates a
/// lot spends much of its time on page faults and address translation.
#[cfg(target_os = "linux")]
fn use_huge_pages(base: *mut u8, size: usize) {
    const HUGE_PAGE: usize = 2 << 20;
    /// Bytes at the start of a semispace that stay on small pages.
    const SMALL: usize = 2 << 20;
    const MADV_HUGEPAGE: i32 = 14;
    unsafe extern "C" {
        fn madvise(addr: *mut std::ffi::c_void, len: usize, advice: i32) -> i32;
    }
    for start in [0, size / 2] {
        let from = (start + SMALL).next_multiple_of(HUGE_PAGE);
        let to = (start + size / 2) / HUGE_PAGE * HUGE_PAGE;
        if from < to {
            // Only a hint. The heap works the same without it.
            unsafe { madvise(base.add(from).cast(), to - from, MADV_HUGEPAGE) };
        }
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualAlloc(
        address: *mut std::ffi::c_void,
        size: usize,
        allocation_type: u32,
        protect: u32,
    ) -> *mut std::ffi::c_void;
    fn VirtualFree(address: *mut std::ffi::c_void, size: usize, free_type: u32) -> i32;
}

impl Drop for HeapAllocation {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            const MEM_RELEASE: u32 = 0x8000;
            let result = VirtualFree(self.reservation.as_ptr().cast(), 0, MEM_RELEASE);
            debug_assert_ne!(result, 0, "VirtualFree failed");
        }
        #[cfg(not(windows))]
        unsafe {
            std::alloc::dealloc(self.base.as_ptr(), self.layout);
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::HeapAllocation;
    use crate::common::constants::MAX_HEAP_SIZE;

    #[test]
    fn independent_allocations_are_aligned_and_writable() {
        let first = HeapAllocation::new(8192, MAX_HEAP_SIZE);
        let second = HeapAllocation::new(16384, MAX_HEAP_SIZE);
        assert_eq!(first.as_ptr().addr() % MAX_HEAP_SIZE, 0);
        assert_eq!(second.as_ptr().addr() % MAX_HEAP_SIZE, 0);
        assert_ne!(first.as_ptr(), second.as_ptr());
        unsafe {
            first.as_ptr().write(42);
            second.as_ptr().add(16383).write(24);
            assert_eq!(first.as_ptr().read(), 42);
            assert_eq!(second.as_ptr().add(16383).read(), 24);
        }
        drop(first);
        unsafe { assert_eq!(second.as_ptr().add(16383).read(), 24) };
    }

    #[cfg(all(windows, target_pointer_width = "64"))]
    #[test]
    fn commits_only_logical_heap_pages() {
        use std::{ffi::c_void, mem::size_of};

        #[repr(C)]
        struct MemoryBasicInformation {
            base_address: *mut c_void,
            allocation_base: *mut c_void,
            allocation_protect: u32,
            partition_id: u16,
            region_size: usize,
            state: u32,
            protect: u32,
            kind: u32,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn VirtualQuery(
                address: *const c_void,
                info: *mut MemoryBasicInformation,
                length: usize,
            ) -> usize;
        }

        let allocation = HeapAllocation::new(65536, MAX_HEAP_SIZE);
        let mut info = std::mem::MaybeUninit::<MemoryBasicInformation>::uninit();
        let returned = unsafe {
            VirtualQuery(
                allocation.as_ptr().cast(),
                info.as_mut_ptr(),
                size_of::<MemoryBasicInformation>(),
            )
        };
        assert_eq!(returned, size_of::<MemoryBasicInformation>());
        let info = unsafe { info.assume_init() };
        assert_eq!(info.state, 0x1000); // MEM_COMMIT
        assert_eq!(info.region_size, 65536);
        assert_eq!(info.allocation_base, allocation.reservation.as_ptr().cast());

        let reserved_address = if allocation.reservation.as_ptr() == allocation.as_ptr() {
            unsafe { allocation.as_ptr().add(info.region_size) }
        } else {
            allocation.reservation.as_ptr()
        };
        let mut info = std::mem::MaybeUninit::<MemoryBasicInformation>::uninit();
        let returned = unsafe {
            VirtualQuery(
                reserved_address.cast(),
                info.as_mut_ptr(),
                size_of::<MemoryBasicInformation>(),
            )
        };
        assert_eq!(returned, size_of::<MemoryBasicInformation>());
        assert_eq!(unsafe { info.assume_init() }.state, 0x2000); // MEM_RESERVE
    }
}
