//! Opt-in native code cache. The cache directory must be private and trusted.
//! Records contain executable code. The checksum detects accidental damage only.
//! A body is reusable across processes only with the same code id, since ICs
//! embed it. Inline and fusion plans carry process-local addresses and bypass it.

use super::EntrySite;

pub struct Cached {
    pub code: Vec<u8>,
    pub relocations: Vec<(u32, u32)>,
    pub continuations: Vec<(usize, usize)>,
    pub direct_continuations: Vec<(usize, usize)>,
    pub entries: Vec<EntrySite>,
    pub entry_is_function: bool,
    pub accepts_links: bool,
    pub patch_sites: Vec<(usize, u32, u32, u32, u32, u32)>,
}

fn fnv(bytes: &[u8], mut hash: u64) -> u64 {
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn hash_parts(parts: &[&[u8]]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for part in parts {
        hash = fnv(&(part.len() as u64).to_le_bytes(), hash);
        hash = fnv(part, hash);
    }
    hash
}

fn dir() -> Option<&'static std::path::Path> {
    static DIR: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(dir) = std::env::var_os("BRIMSTONE_JIT_CACHE_DIR") {
            return Some(std::path::PathBuf::from(dir));
        }
        if std::env::var_os("BRIMSTONE_JIT_CACHE").is_some_and(|v| v != "0") {
            let home = std::env::var_os("HOME")?;
            return Some(std::path::PathBuf::from(home).join(".cache/brimstone-jit"));
        }
        None
    })
    .as_deref()
}

pub(super) fn enabled() -> bool {
    dir().is_some()
}

// Include all constant-table information consulted during code generation.
// Heap pointers are deliberately excluded. Ordinary object/string constants
// are loaded from the live frame, while double bits and branch offsets can
// affect instructions and control flow directly.
pub(super) fn key(
    function: super::HeapPtr<super::BytecodeFunction>,
    instructions: &[(&dyn super::Instruction, usize, super::Route)],
    flags: &[u64],
) -> Option<u64> {
    static EXE: std::sync::OnceLock<Option<(u64, u128)>> = std::sync::OnceLock::new();
    let (size, modified) = (*EXE.get_or_init(|| {
        let meta = std::fs::metadata(std::env::current_exe().ok()?).ok()?;
        let mtime = meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        Some((meta.len(), mtime.as_nanos()))
    }))?;
    let mut hash = hash_parts(&[
        b"baseline-v2",
        env!("CARGO_PKG_VERSION").as_bytes(),
        &size.to_le_bytes(),
        &modified.to_le_bytes(),
        function.bytecode(),
    ]);
    for flag in flags {
        hash = fnv(&flag.to_le_bytes(), hash);
    }
    for &(instr, _, _) in instructions {
        if instr.opcode() == super::OpCode::LoadConstant {
            let value = function
                .constant_table_ptr()?
                .get_constant(instr.get_raw_operand_unsigned(1));
            hash = fnv(&[u8::from(value.is_double())], hash);
            if value.is_double() {
                hash = fnv(&value.as_raw_bits().to_le_bytes(), hash);
            }
        } else if let Some(delta) = super::get_jump_offset(function, instr) {
            hash = fnv(&delta.to_le_bytes(), hash);
        }
    }
    Some(hash)
}

struct Writer(Vec<u8>);
impl Writer {
    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }
    fn u64(&mut self, value: u64) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }
    fn pairs(&mut self, pairs: &[(usize, usize)]) {
        self.u32(pairs.len() as u32);
        for &(a, b) in pairs {
            self.u64(a as u64);
            self.u64(b as u64);
        }
    }
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let slice = self.bytes.get(self.pos..self.pos.checked_add(len)?)?;
        self.pos += len;
        Some(slice)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn pairs(&mut self) -> Option<Vec<(usize, usize)>> {
        let count = self.u32()? as usize;
        if count > 8192 {
            return None;
        }
        let mut pairs = Vec::with_capacity(count);
        for _ in 0..count {
            pairs.push((self.u64()? as usize, self.u64()? as usize));
        }
        Some(pairs)
    }
}

// Batched container: one append-only file of records in
// the same format as the legacy per-function files. The
// index is built by scanning headers once per process;
// payloads are hash-checked on load exactly as before.
// A torn or invalid tail (concurrent append, crash) ends
// the scan and is ignored.
const MAX_BYTES: usize = 64 << 20;

struct Container {
    writer: Option<std::fs::File>,
    writable: bool,
    bytes: Vec<u8>,
    index: std::collections::HashMap<u64, (usize, usize)>,
}

fn container() -> Option<&'static std::sync::Mutex<Container>> {
    static CONTAINER: std::sync::OnceLock<Option<std::sync::Mutex<Container>>> =
        std::sync::OnceLock::new();
    CONTAINER
        .get_or_init(|| {
            let path = dir()?.join("container.jitcache");
            use std::io::Read;
            let mut bytes = Vec::new();
            match std::fs::File::open(&path) {
                Ok(file) => {
                    file.take(MAX_BYTES as u64 + 1)
                        .read_to_end(&mut bytes)
                        .ok()?;
                    if bytes.len() > MAX_BYTES {
                        return None;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return None,
            }
            let mut index = std::collections::HashMap::new();
            let mut pos = 0usize;
            while pos + 32 <= bytes.len() {
                if &bytes[pos..pos + 8] != b"BSJIT001" {
                    break;
                }
                let key = u64::from_le_bytes(bytes[pos + 8..pos + 16].try_into().ok()?);
                let payload_len =
                    u64::from_le_bytes(bytes[pos + 16..pos + 24].try_into().ok()?) as usize;
                if payload_len > 1 << 20 || pos + 32 + payload_len > bytes.len() {
                    break;
                }
                index.insert(key, (pos, 32 + payload_len));
                pos += 32 + payload_len;
            }
            Some(std::sync::Mutex::new(Container {
                writable: pos == bytes.len(),
                writer: None,
                bytes,
                index,
            }))
        })
        .as_ref()
}

fn parse_record(bytes: &[u8], key: u64) -> Option<Cached> {
    if bytes.len() > (1 << 20) + 32 {
        return None;
    }
    let mut reader = Reader { bytes, pos: 0 };
    if reader.take(8)? != b"BSJIT001" || reader.u64()? != key {
        return None;
    }
    let payload_len = reader.u64()? as usize;
    let payload_hash = reader.u64()?;
    let payload = reader.take(payload_len)?;
    if reader.pos != bytes.len() || hash_parts(&[payload]) != payload_hash {
        return None;
    }
    let mut reader = Reader { bytes: payload, pos: 0 };
    let code_len = reader.u32()? as usize;
    if code_len == 0 || code_len > 256 * 1024 {
        return None;
    }
    let code = reader.take(code_len)?.to_vec();
    let relocation_count = reader.u32()? as usize;
    if relocation_count > 4096 {
        return None;
    }
    let mut relocations = Vec::with_capacity(relocation_count);
    for _ in 0..relocation_count {
        let offset = reader.u32()?;
        let identity = reader.u32()?;
        if offset as usize + 8 > code_len {
            return None;
        }
        relocations.push((offset, identity));
    }
    let continuations = reader.pairs()?;
    let direct_continuations = reader.pairs()?;
    let entry_count = reader.u32()? as usize;
    if entry_count > 8192 {
        return None;
    }
    let mut entries = Vec::with_capacity(entry_count);
    for _ in 0..entry_count {
        let pc = reader.u64()? as usize;
        let is_function = reader.u32()? != 0;
        let offset = reader.u64()? as usize;
        if offset >= code_len {
            return None;
        }
        entries.push(EntrySite::new(pc, is_function, offset));
    }
    let entry_is_function = reader.u32()? != 0;
    let accepts_links = reader.u32()? != 0;
    // Optional trailing patch sites (older records lack them).
    let mut patch_sites = Vec::new();
    if reader.pos < payload.len() {
        let count = reader.u32()? as usize;
        if count > 8192 {
            return None;
        }
        for _ in 0..count {
            let site_pc = reader.u64()? as usize;
            let shape_off = reader.u32()?;
            let disp_off = reader.u32()?;
            let jne1 = reader.u32()?;
            let jne2 = reader.u32()?;
            let ic_entry = reader.u32()?;
            if shape_off as usize + 8 > code_len
                || (disp_off != 0 && disp_off as usize + 4 > code_len)
                || jne1 as usize + 4 > code_len
                || jne2 as usize + 4 > code_len
                || ic_entry as usize >= code_len
            {
                return None;
            }
            patch_sites.push((site_pc, shape_off, disp_off, jne1, jne2, ic_entry));
        }
    }
    if reader.pos != payload.len() {
        return None;
    }
    Some(Cached {
        code,
        relocations,
        continuations,
        direct_continuations,
        entries,
        entry_is_function,
        accepts_links,
        patch_sites,
    })
}

pub(super) fn load(key: u64) -> Option<Cached> {
    let container = container()?.lock().ok()?;
    let &(offset, len) = container.index.get(&key)?;
    parse_record(container.bytes.get(offset..offset + len)?, key)
}

// Open lazily and keep the append handle. Reopening once per compilation
// dominates cold startup on Windows. Never change an existing directory's mode.
fn open_writer(dir: &std::path::Path) -> std::io::Result<std::fs::File> {
    let mut dirs = std::fs::DirBuilder::new();
    dirs.recursive(true);
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        dirs.mode(0o700);
        options.mode(0o600);
    }
    dirs.create(dir)?;
    options.open(dir.join("container.jitcache"))
}

pub(super) fn store(key: u64, cached: &Cached) {
    let Some(dir) = dir() else { return };
    let mut payload = Writer(Vec::new());
    payload.u32(cached.code.len() as u32);
    payload.0.extend_from_slice(&cached.code);
    payload.u32(cached.relocations.len() as u32);
    for &(offset, identity) in &cached.relocations {
        payload.u32(offset);
        payload.u32(identity);
    }
    payload.pairs(&cached.continuations);
    payload.pairs(&cached.direct_continuations);
    payload.u32(cached.entries.len() as u32);
    for entry in &cached.entries {
        payload.u64(entry.pc as u64);
        payload.u32(u32::from(entry.is_function));
        payload.u64(entry.offset as u64);
    }
    payload.u32(u32::from(cached.entry_is_function));
    payload.u32(u32::from(cached.accepts_links));
    payload.u32(cached.patch_sites.len() as u32);
    for &(site_pc, shape_off, disp_off, jne1, jne2, ic_entry) in &cached.patch_sites {
        payload.u64(site_pc as u64);
        payload.u32(shape_off);
        payload.u32(disp_off);
        payload.u32(jne1);
        payload.u32(jne2);
        payload.u32(ic_entry);
    }
    let mut out = Writer(Vec::new());
    out.0.extend_from_slice(b"BSJIT001");
    out.u64(key);
    out.u64(payload.0.len() as u64);
    out.u64(hash_parts(&[&payload.0]));
    out.0.extend_from_slice(&payload.0);
    let Some(container) = container() else { return };
    let Ok(mut container) = container.lock() else {
        return;
    };
    if !container.writable
        || container.index.contains_key(&key)
        || container.bytes.len() + out.0.len() > MAX_BYTES
        || payload.0.len() > 1 << 20
    {
        return;
    }
    use std::io::Write;
    if container.writer.is_none() {
        container.writer = open_writer(dir).ok();
    }
    if !container
        .writer
        .as_mut()
        .is_some_and(|file| file.write_all(&out.0).is_ok())
    {
        container.writable = false;
        return;
    }
    let offset = container.bytes.len();
    container.bytes.extend_from_slice(&out.0);
    container.index.insert(key, (offset, out.0.len()));
}
