use super::OpCode;

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
use super::{Handle, HeapPtr, VM, Value};

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
pub(super) enum FunctionWarmup {
    Counting(u32),
    AwaitingLink,
    Rejected,
}

pub(super) struct JitState {
    pub(super) stats: super::super::jit::JitStats,
    pub(super) backoff_stats: super::super::jit::JitBackoffStats,
    pub(super) opcode_stats: Option<Box<[super::super::jit::JitOpcodeStats; OpCode::ALL.len()]>>,
    pub(super) exit_profiles: Vec<super::super::jit::JitExitProfile>,
    pub(super) activation_exit_profiles: Vec<super::super::jit::JitActivationExitProfile>,
    pub(super) method_call_profiles: Vec<super::super::jit::JitMethodCallProfile>,
    pub(super) next_code_id: u64,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) named_store_helper_depth: usize,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) method_call_depth: usize,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) effectful_depth: usize,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) code_epoch: u64,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) string_units: [Option<HeapPtr<crate::runtime::string_value::FlatString>>; 256],
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) code: super::super::code_cache::CodeCache,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) hot: std::collections::HashMap<(usize, usize), u32>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) function_hot: std::collections::HashMap<usize, FunctionWarmup>,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) function_threshold: u32,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) function_cached_only: bool,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) direct_link: bool,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) link_short_functions: bool,
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) auto_link: bool,
}

impl JitState {
    pub(super) fn new(stats_enabled: bool) -> Self {
        #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
        let link = std::env::var("BRIMSTONE_JIT_DIRECT_LINK").unwrap_or_default();
        #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
        let direct_link = matches!(link.as_str(), "1" | "wide" | "auto");
        Self {
            stats: super::super::jit::JitStats::default(),
            backoff_stats: Default::default(),
            opcode_stats: stats_enabled.then(|| Box::new([Default::default(); OpCode::ALL.len()])),
            exit_profiles: Vec::new(),
            activation_exit_profiles: Vec::new(),
            method_call_profiles: Vec::new(),
            next_code_id: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            named_store_helper_depth: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            method_call_depth: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            effectful_depth: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            code_epoch: 0,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            string_units: [None; 256],
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            code: super::super::code_cache::CodeCache::new(direct_link, link == "auto"),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            hot: std::collections::HashMap::new(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            function_hot: std::collections::HashMap::new(),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            function_threshold: std::env::var("BRIMSTONE_JIT_FUNCTION_THRESHOLD")
                .ok()
                .and_then(|value| value.parse().ok())
                .unwrap_or(64)
                .min(u32::MAX - 1),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            function_cached_only: std::env::var("BRIMSTONE_JIT_FUNCTION_CACHED_ONLY")
                .is_ok_and(|value| value == "1"),
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            direct_link,
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            link_short_functions: link == "wide",
            #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
            auto_link: link == "auto",
        }
    }

    // Remember rejections until GC or the bounded warmup table is cleared.
    // Rejecting one PC must not block a different entry into the same body.
    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    pub(super) fn reject_entry(&mut self, bytes: &[u8], offset: usize, is_function: bool) {
        let base = bytes.as_ptr().addr();
        if is_function {
            self.function_hot.insert(base, FunctionWarmup::Rejected);
            self.stats.rejected_functions += 1;
        } else {
            self.hot.insert((base, offset), u32::MAX);
            self.stats.rejected_compilations += 1;
            if let Some(stats) = &mut self.opcode_stats {
                let opcode =
                    super::super::instruction::decode_width_and_opcode_at_index(bytes, offset)
                        .opcode;
                stats[opcode as usize].rejected_compilations += 1;
            }
        }
    }

    #[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
    #[inline(always)]
    pub(super) fn invalidate_for_gc(&mut self) {
        self.code.clear(&mut self.stats);
        self.hot.clear();
        self.function_hot.clear();
        self.string_units.fill(None);
        self.code_epoch = self.code_epoch.wrapping_add(1);
    }
}

#[cfg(all(any(target_os = "windows", target_os = "linux"), target_arch = "x86_64"))]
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
