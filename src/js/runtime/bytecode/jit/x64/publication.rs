//! Executable storage, publication and platform unwind registration.
use dynasmrt::{ExecutableBuffer, mmap::MutableBuffer};

use super::Code;

#[cfg(target_os = "windows")]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut std::ffi::c_void;
    fn FlushInstructionCache(
        process: *mut std::ffi::c_void,
        base: *const std::ffi::c_void,
        size: usize,
    ) -> i32;
    fn RtlAddFunctionTable(table: *mut RuntimeFunction, count: u32, base: u64) -> u8;
    fn RtlDeleteFunctionTable(table: *mut RuntimeFunction) -> u8;
}

#[cfg(target_os = "windows")]
#[repr(C)]
pub(super) struct RuntimeFunction {
    pub(super) begin_address: u32,
    pub(super) end_address: u32,
    pub(super) unwind_data: u32,
}

/// Executable code storage. Code lives in a dual-mapped arena:
/// the same pages are mapped twice, once RW (only ever written
/// through by this module) and once RX (the address generated
/// code executes from). Publishing a function is then a bump
/// allocation plus memcpy, with no mapping syscalls per compile
/// (measured ~24us of the ~38us small-function compile cost).
/// The RW alias address is never exposed to generated code or JS.
/// Freed blocks return to the chunk free list on drop; chunks are
/// reference-counted by the code blocks inside them. Only chunk
/// creation is platform-specific: memfd + two mmap views on
/// Linux, a section object + two MapViewOfFile views on Windows.
/// Arena failure falls back to a per-function executable buffer.
pub(super) enum CodeBuffer {
    Owned(ExecutableBuffer),
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    Arena {
        chunk: std::rc::Rc<ArenaChunk>,
        offset: usize,
        len: usize,
    },
}

impl CodeBuffer {
    pub(super) fn len(&self) -> usize {
        match self {
            CodeBuffer::Owned(buffer) => buffer.len(),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            CodeBuffer::Arena { len, .. } => *len,
        }
    }

    pub(super) fn as_ptr(&self) -> *const u8 {
        match self {
            CodeBuffer::Owned(buffer) => buffer.as_ptr(),
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            CodeBuffer::Arena { chunk, offset, .. } => unsafe { chunk.rx.add(*offset) },
        }
    }

    pub(super) fn ptr(&self, offset: dynasmrt::AssemblyOffset) -> *const u8 {
        unsafe { self.as_ptr().add(offset.0) }
    }
}

impl Drop for CodeBuffer {
    fn drop(&mut self) {
        #[cfg(any(target_os = "linux", target_os = "windows"))]
        if let CodeBuffer::Arena { chunk, offset, len } = self {
            // Coalesce with adjacent free blocks so repeated
            // eviction/recompilation does not fragment the
            // chunk into unusable slivers.
            let mut free = chunk.free.borrow_mut();
            let mut start = *offset;
            let mut end = *offset + len.next_multiple_of(16);
            free.retain(|&(free_offset, free_len)| {
                if free_offset + free_len == start {
                    start = free_offset;
                    false
                } else if end == free_offset {
                    end = free_offset + free_len;
                    false
                } else {
                    true
                }
            });
            free.push((start, end - start));
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
pub(super) struct ArenaChunk {
    pub(super) rw: *mut u8,
    rx: *mut u8,
    capacity: usize,
    #[cfg(target_os = "linux")]
    fd: i32,
    #[cfg(target_os = "windows")]
    section: isize,
    bump: std::cell::Cell<usize>,
    /// Bytes from the start whose pages have been touched.
    #[cfg(target_os = "linux")]
    populated: std::cell::Cell<usize>,
    free: std::cell::RefCell<Vec<(usize, usize)>>,
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
impl Drop for ArenaChunk {
    fn drop(&mut self) {
        #[cfg(target_os = "linux")]
        unsafe {
            libc_munmap(self.rw.cast(), self.capacity);
            libc_munmap(self.rx.cast(), self.capacity);
            libc_close(self.fd);
        }
        #[cfg(target_os = "windows")]
        unsafe {
            win32_unmap_view_of_file(self.rw.cast());
            win32_unmap_view_of_file(self.rx.cast());
            win32_close_handle(self.section);
        }
    }
}

#[cfg(target_os = "linux")]
unsafe extern "C" {
    #[link_name = "mmap"]
    fn libc_mmap(
        addr: *mut core::ffi::c_void,
        len: usize,
        prot: i32,
        flags: i32,
        fd: i32,
        offset: i64,
    ) -> *mut core::ffi::c_void;
    #[link_name = "munmap"]
    fn libc_munmap(addr: *mut core::ffi::c_void, len: usize) -> i32;
    #[link_name = "madvise"]
    fn libc_madvise(addr: *mut core::ffi::c_void, len: usize, advice: i32) -> i32;
    #[link_name = "memfd_create"]
    fn libc_memfd_create(name: *const u8, flags: u32) -> i32;
    #[link_name = "ftruncate"]
    fn libc_ftruncate(fd: i32, len: i64) -> i32;
    #[link_name = "close"]
    fn libc_close(fd: i32) -> i32;
}

#[cfg(target_os = "windows")]
unsafe extern "system" {
    #[link_name = "CreateFileMappingW"]
    fn win32_create_file_mapping_w(
        file: isize,
        attributes: *mut core::ffi::c_void,
        protect: u32,
        maximum_size_high: u32,
        maximum_size_low: u32,
        name: *const u16,
    ) -> isize;
    #[link_name = "MapViewOfFile"]
    fn win32_map_view_of_file(
        section: isize,
        desired_access: u32,
        offset_high: u32,
        offset_low: u32,
        bytes: usize,
    ) -> *mut core::ffi::c_void;
    #[link_name = "UnmapViewOfFile"]
    fn win32_unmap_view_of_file(base: *mut core::ffi::c_void) -> i32;
    #[link_name = "CloseHandle"]
    fn win32_close_handle(handle: isize) -> i32;
}

/// Put the memory around tables that are used all the time on huge pages, now. Does
/// nothing where that is not possible.
#[cfg(target_os = "linux")]
pub fn use_huge_pages(tables: &[&[u8]]) {
    const HUGE_PAGE: usize = 2 << 20;
    const MADV_COLLAPSE: i32 = 25;
    let mut blocks: Vec<usize> = tables
        .iter()
        .filter(|table| !table.is_empty())
        .flat_map(|table| {
            let start = table.as_ptr().addr() / HUGE_PAGE;
            start..=(table.as_ptr().addr() + table.len() - 1) / HUGE_PAGE
        })
        .collect();
    blocks.sort_unstable();
    blocks.dedup();
    for block in blocks {
        // This changes neither what the memory holds nor who owns it.
        let address = std::ptr::with_exposed_provenance_mut(block * HUGE_PAGE);
        unsafe { libc_madvise(address, HUGE_PAGE, MADV_COLLAPSE) };
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
impl ArenaChunk {
    /// Touch the pages up to `end` and some more at once, which takes less than half
    /// the time of a page fault for each.
    #[cfg(target_os = "linux")]
    fn populate(&self, end: usize) {
        const STEP: usize = 64 << 10;
        const MADV_POPULATE_WRITE: i32 = 23;
        let start = self.populated.get();
        if end > start {
            let end = end.next_multiple_of(STEP).min(self.capacity);
            unsafe { libc_madvise(self.rw.add(start).cast(), end - start, MADV_POPULATE_WRITE) };
            self.populated.set(end);
        }
    }

    #[cfg(target_os = "linux")]
    fn new(min_capacity: usize) -> Option<std::rc::Rc<Self>> {
        const PROT_READ: i32 = 1;
        const PROT_WRITE: i32 = 2;
        const PROT_EXEC: i32 = 4;
        const MAP_SHARED: i32 = 1;
        let capacity = min_capacity.max(1 << 20).next_multiple_of(4096);
        unsafe {
            let fd = libc_memfd_create(c"brimstone-jit".as_ptr().cast(), 0);
            if fd < 0 || libc_ftruncate(fd, capacity as i64) != 0 {
                if fd >= 0 {
                    libc_close(fd);
                }
                return None;
            }
            let rw = libc_mmap(
                core::ptr::null_mut(),
                capacity,
                PROT_READ | PROT_WRITE,
                MAP_SHARED,
                fd,
                0,
            );
            let rx = libc_mmap(
                core::ptr::null_mut(),
                capacity,
                PROT_READ | PROT_EXEC,
                MAP_SHARED,
                fd,
                0,
            );
            if rw as isize == -1 || rx as isize == -1 {
                if rw as isize != -1 {
                    libc_munmap(rw, capacity);
                }
                if rx as isize != -1 {
                    libc_munmap(rx, capacity);
                }
                libc_close(fd);
                return None;
            }
            Some(std::rc::Rc::new(Self {
                rw: rw.cast(),
                rx: rx.cast(),
                capacity,
                fd,
                bump: std::cell::Cell::new(0),
                populated: std::cell::Cell::new(0),
                free: std::cell::RefCell::new(Vec::new()),
            }))
        }
    }

    #[cfg(target_os = "windows")]
    fn new(min_capacity: usize) -> Option<std::rc::Rc<Self>> {
        // Section object with two views of the same pages: RW for
        // publishing, RX for execution, mirroring the Linux memfd
        // dual mapping. The section itself is created
        // PAGE_EXECUTE_READWRITE so both view types are permitted;
        // each view is restricted individually. Hardened
        // processes (ACG/CFG) may refuse executable views, in
        // which case publication falls back to a per-function
        // buffer.
        const PAGE_EXECUTE_READWRITE: u32 = 0x40;
        const FILE_MAP_READ: u32 = 0x0004;
        const FILE_MAP_WRITE: u32 = 0x0002;
        const FILE_MAP_EXECUTE: u32 = 0x0020;
        let capacity = min_capacity.max(1 << 20).next_multiple_of(4096);
        unsafe {
            let section = win32_create_file_mapping_w(
                -1,
                core::ptr::null_mut(),
                PAGE_EXECUTE_READWRITE,
                (capacity >> 32) as u32,
                capacity as u32,
                core::ptr::null(),
            );
            if section == 0 {
                return None;
            }
            let rw =
                win32_map_view_of_file(section, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, capacity);
            let rx =
                win32_map_view_of_file(section, FILE_MAP_READ | FILE_MAP_EXECUTE, 0, 0, capacity);
            if rw.is_null() || rx.is_null() {
                if !rw.is_null() {
                    win32_unmap_view_of_file(rw);
                }
                if !rx.is_null() {
                    win32_unmap_view_of_file(rx);
                }
                win32_close_handle(section);
                return None;
            }
            Some(std::rc::Rc::new(Self {
                rw: rw.cast(),
                rx: rx.cast(),
                capacity,
                section,
                bump: std::cell::Cell::new(0),
                free: std::cell::RefCell::new(Vec::new()),
            }))
        }
    }

    fn allocate(self: &std::rc::Rc<Self>, len: usize) -> Option<CodeBuffer> {
        let aligned = len.next_multiple_of(16);
        {
            let mut free = self.free.borrow_mut();
            if let Some(index) = free
                .iter()
                .enumerate()
                .filter(|(_, (_, size))| *size >= aligned)
                .min_by_key(|(_, (_, size))| *size)
                .map(|(index, _)| index)
            {
                let (offset, size) = free.swap_remove(index);
                if size > aligned {
                    free.push((offset + aligned, size - aligned));
                }
                return Some(CodeBuffer::Arena { chunk: self.clone(), offset, len });
            }
        }
        let offset = self.bump.get();
        if offset + aligned > self.capacity {
            return None;
        }
        self.bump.set(offset + aligned);
        #[cfg(target_os = "linux")]
        self.populate(offset + aligned);
        Some(CodeBuffer::Arena { chunk: self.clone(), offset, len })
    }
}

/// Publish generated code, preferring the dual-mapped arena and
/// falling back to a per-function executable buffer.
fn publish_code(code: &[u8]) -> Option<CodeBuffer> {
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    {
        thread_local! {
            static CHUNKS: std::cell::RefCell<Vec<std::rc::Rc<ArenaChunk>>> =
                const { std::cell::RefCell::new(Vec::new()) };
        }
        let buffer = CHUNKS.with(|chunks| {
            let mut chunks = chunks.borrow_mut();
            for chunk in chunks.iter() {
                if let Some(buffer) = chunk.allocate(code.len()) {
                    return Some(buffer);
                }
            }
            let chunk = ArenaChunk::new(code.len())?;
            let buffer = chunk.allocate(code.len())?;
            chunks.push(chunk);
            Some(buffer)
        });
        if let Some(buffer) = buffer {
            if let CodeBuffer::Arena { chunk, offset, .. } = &buffer {
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        code.as_ptr(),
                        chunk.rw.add(*offset),
                        code.len(),
                    );
                }
            }
            return Some(buffer);
        }
    }
    let mut writable = MutableBuffer::new(code.len()).ok()?;
    writable.set_len(code.len());
    writable.copy_from_slice(code);
    Some(CodeBuffer::Owned(writable.make_exec().ok()?))
}

#[cfg(target_os = "windows")]
impl Drop for Code {
    fn drop(&mut self) {
        if let Some(table) = &mut self.table {
            // The OS may retain the table until deletion succeeds; never
            // release its storage or code while the registration remains.
            if unsafe { RtlDeleteFunctionTable(&mut **table) } == 0 {
                std::process::abort();
            }
        }
    }
}

/// Finish the buffer and register unwind data before it becomes callable.
#[cfg(test)]
pub(super) fn publish(code: Vec<u8>, nonleaf: bool, id: u64, entry: usize) -> Option<Code> {
    publish_with_frame(code, if nonleaf { Some(56) } else { None }, id, entry)
}

pub(super) fn publish_with_frame(
    #[cfg_attr(not(target_os = "windows"), allow(unused_mut))] mut code: Vec<u8>,
    frame_size: Option<u8>,
    id: u64,
    entry: usize,
) -> Option<Code> {
    // Generated code speaks the Win64 ABI on every platform: on Linux the
    // helpers and entrypoint are `extern "win64"`, so the emitted bytes are
    // identical. Only code publication differs. Windows needs registered
    // unwind data and an instruction-cache flush; Linux x86-64 needs
    // neither (coherent icache, and helper panics abort at the ABI boundary
    // instead of unwinding through generated frames).
    #[cfg(target_os = "windows")]
    let code_end = u32::try_from(code.len()).ok()?;
    #[cfg(target_os = "windows")]
    let unwind_offset = if let Some(frame_size) = frame_size {
        if !(8..=128).contains(&frame_size) || frame_size % 8 != 0 {
            return None;
        }
        while !code.len().is_multiple_of(4) {
            code.push(0);
        }
        let offset = u32::try_from(code.len()).ok()?;
        // UNWIND_INFO v1, four-byte prologue, one UWOP_ALLOC_SMALL.
        let alloc_small = ((frame_size / 8 - 1) << 4) | 2;
        code.extend_from_slice(&[1, 4, 1, 0, 4, alloc_small, 0, 0]);
        Some(offset)
    } else {
        None
    };
    #[cfg(not(target_os = "windows"))]
    if let Some(frame_size) = frame_size
        && (!(8..=128).contains(&frame_size) || frame_size % 8 != 0)
    {
        return None;
    }
    u32::try_from(code.len()).ok()?;
    let buffer = publish_code(&code)?;
    #[cfg(not(target_os = "windows"))]
    super::assembler::keep_code_buffer(code);
    #[cfg(target_os = "windows")]
    let table = {
        // Windows requires instruction-cache synchronization after publishing
        // code. Discard the buffer on failure and continue interpreting.
        let flushed = unsafe {
            FlushInstructionCache(GetCurrentProcess(), buffer.as_ptr().cast(), buffer.len())
        };
        if flushed == 0 {
            return None;
        }
        let mut table = unwind_offset.map(|offset| {
            Box::new(RuntimeFunction {
                begin_address: 0,
                end_address: code_end,
                unwind_data: offset,
            })
        });
        if let Some(table) = &mut table {
            if unsafe { RtlAddFunctionTable(&mut **table, 1, buffer.as_ptr() as u64) } == 0 {
                return None;
            }
        }
        table
    };
    Some(Code {
        buffer,
        continuations: Vec::new(),
        direct_continuations: Vec::new(),
        entries: Vec::new(),
        #[cfg(target_os = "windows")]
        table,
        id,
        entry,
        entry_is_function: false,
        accepts_links: false,
        relocations: Vec::new(),
        seeds: Vec::new(),
        chain_entry: None,
        chain_sites: Vec::new(),
        skips_unused: false,
        patch_sites: Vec::new(),
        heap_refs: Vec::new(),
        bytecode_refs: Vec::new(),
        planned: Vec::new(),
        movable: Default::default(),
        inlinable: Default::default(),
    })
}
