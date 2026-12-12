use super::OpCode;

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
use super::{Handle, HeapPtr, VM, Value};

pub(super) struct JitState {
    pub(super) stats: super::super::jit::JitStats,
    pub(super) backoff_stats: super::super::jit::JitBackoffStats,
    pub(super) opcode_stats: Option<Box<[super::super::jit::JitOpcodeStats; OpCode::ALL.len()]>>,
    pub(super) exit_profiles: Vec<super::super::jit::JitExitProfile>,
    pub(super) method_call_profiles: Vec<super::super::jit::JitMethodCallProfile>,
    pub(super) next_code_id: u64,
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    pub(super) named_store_helper_depth: usize,
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    pub(super) method_call_depth: usize,
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    pub(super) effectful_depth: usize,
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    pub(super) code_epoch: u64,
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    pub(super) string_units: [Option<HeapPtr<crate::runtime::string_value::FlatString>>; 256],
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    pub(super) code: super::super::code_cache::CodeCache,
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    pub(super) hot: std::collections::HashMap<(usize, usize), u32>,
}

impl JitState {
    pub(super) fn new(stats_enabled: bool) -> Self {
        Self {
            stats: super::super::jit::JitStats::default(),
            backoff_stats: Default::default(),
            opcode_stats: stats_enabled.then(|| Box::new([Default::default(); OpCode::ALL.len()])),
            exit_profiles: Vec::new(),
            method_call_profiles: Vec::new(),
            next_code_id: 0,
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            named_store_helper_depth: 0,
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            method_call_depth: 0,
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            effectful_depth: 0,
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            code_epoch: 0,
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            string_units: [None; 256],
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            code: super::super::code_cache::CodeCache::new(),
            #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
            hot: std::collections::HashMap::new(),
        }
    }

    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    #[inline(always)]
    pub(super) fn invalidate_for_gc(&mut self) {
        self.code.clear(&mut self.stats);
        self.hot.clear();
        self.string_units.fill(None);
        self.code_epoch = self.code_epoch.wrapping_add(1);
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
impl VM {
    // These pointers are weak: root visitation clears the table before moving GC.
    // Read handles after the potentially allocating property access.
    #[inline(always)]
    pub(super) fn capture_jit_string_unit(
        &mut self,
        receiver: Handle<Value>,
        key: Handle<Value>,
        result: Handle<Value>,
    ) {
        if self.cx().options.jit
            && self.cx().options.jit_read_tier.is_none()
            && receiver.is_string()
            && key.is_smi()
            && key.as_smi() >= 0
            && (key.as_smi() as u32) < receiver.as_string().len()
            && result.is_string()
        {
            let string = (*result).as_string();
            if string.is_flat() && string.len() == 1 {
                let flat = string.as_flat();
                let unit = flat.code_unit_at(0) as usize;
                if unit < self.jit.string_units.len() {
                    self.jit.string_units[unit] = Some(flat);
                }
            }
        }
    }
}
