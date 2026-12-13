//! Bounded cache of function bodies shared by function, loop and return entries. Addresses in the keys are valid only until the next moving GC.

use std::{collections::HashMap, rc::Rc};

use super::jit::{Code, JitStats};

type Key = usize;
type Activation = (Rc<Code>, bool, u64, *const u8);

const DEFAULT_LIMIT: usize = 256;
const MAX_LIMIT: usize = 384;

// A hit is only a hint. Check the live function and its exact bytecode PC before
// using an entry. No executable address or Rc survives here across a JS call.
#[derive(Default)]
struct ReturnSite {
    owner: Key,
    id: u64,
    short: u8,
    cooldown: u8,
}

impl ReturnSite {
    fn admit(&mut self) -> bool {
        if self.cooldown == 0 {
            return true;
        }
        self.cooldown -= 1;
        false
    }

    fn observe(&mut self, completed: u32) {
        if completed > 8 {
            self.short = 0;
        } else {
            self.short += 1;
            if self.short == 8 {
                self.short = 0;
                self.cooldown = 64;
            }
        }
    }
}

const FILTER_WORDS: usize = 128;

#[derive(Default)]
struct Usage {
    hits: u8,
    last: u64,
}

impl Usage {
    // Halve old popularity every 256 admitted native entries. Decay lazily so an
    // ordinary hit only updates one entry. Break ties by least recent execution.
    fn priority(&self, now: u64) -> (u8, u64) {
        let age = (now / 256) - (self.last / 256);
        let hits = if age >= 8 { 0 } else { self.hits >> age };
        (hits, self.last)
    }

    fn touch(&mut self, now: u64) {
        self.hits = self.priority(now).0.saturating_add(1);
        self.last = now;
    }
}

pub(super) struct CodeCache {
    entries: HashMap<Key, (Rc<Code>, Usage)>,
    returns: HashMap<usize, ReturnSite>,
    // Negative filter for the interpreter's very common return path. Collisions
    // and stale bits after eviction can only cause an extra exact lookup.
    filter: [u64; FILTER_WORDS],
    // Negative hint for function entry. Stale bits after eviction are harmless.
    function_filter: [u64; FILTER_WORDS],
    clock: u64,
    bytes: usize,
    limit: usize,
}

impl CodeCache {
    pub fn new() -> Self {
        // An experimental override for capacity comparisons and pressure tests.
        let limit = std::env::var("BRIMSTONE_JIT_CACHE_LIMIT")
            .ok()
            .and_then(|value| value.parse().ok())
            .filter(|n| (1..=MAX_LIMIT).contains(n))
            .unwrap_or(DEFAULT_LIMIT);
        Self::with_limit(limit)
    }

    pub fn with_limit(limit: usize) -> Self {
        assert!((1..=MAX_LIMIT).contains(&limit));
        Self {
            entries: HashMap::new(),
            returns: HashMap::new(),
            filter: [0; FILTER_WORDS],
            function_filter: [0; FILTER_WORDS],
            clock: 0,
            bytes: 0,
            limit,
        }
    }

    pub fn contains_key(&self, key: &Key) -> bool {
        self.entries.contains_key(key)
    }

    pub fn supports_entry(&self, base: usize, pc: usize, is_function: bool) -> bool {
        self.entries
            .get(&base)
            .is_some_and(|(code, _)| code.entry_target(pc, is_function).is_some())
    }

    pub fn insert(&mut self, key: Key, code: Code, stats: &mut JitStats) -> Option<Key> {
        debug_assert!(!self.contains_key(&key));
        let victim = if self.entries.len() >= self.limit {
            let (&old, _) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, usage))| usage.priority(self.clock))
                .unwrap();
            let (removed, _) = self.entries.remove(&old).unwrap();
            for &(pc, _) in removed.continuations() {
                let addr = old + pc;
                if self
                    .returns
                    .get(&addr)
                    .is_some_and(|site| site.owner == old)
                {
                    self.returns.remove(&addr);
                }
            }
            self.bytes -= removed.size();
            stats.cache_evictions += 1;
            Some(old)
        } else {
            None
        };
        self.bytes += code.size();
        for &(pc, _) in code.continuations() {
            let addr = key + pc;
            self.filter[(addr >> 6) % FILTER_WORDS] |= 1 << (addr & 63);
            let site = self.returns.entry(addr).or_default();
            site.owner = key;
            site.id = code.id;
        }
        if code.entry_target(0, true).is_some() {
            let hash = key >> 3;
            self.function_filter[(hash >> 6) % FILTER_WORDS] |= 1 << (hash & 63);
        }
        self.entries.insert(key, (Rc::new(code), Usage::default()));
        stats.cache_peak_entries = stats.cache_peak_entries.max(self.entries.len());
        stats.cache_peak_code_bytes = stats.cache_peak_code_bytes.max(self.bytes);
        victim
    }

    // Outer None means cold or unavailable; inner None is a site in cooldown.
    // Find the site and its target together, keeping the executable alive in the result.
    pub fn enter_site(
        &mut self,
        base: usize,
        pc: usize,
        is_function: bool,
        require_active: bool,
    ) -> Option<Option<Activation>> {
        let (code, usage) = self.entries.get_mut(&base)?;
        let (site, target) = code.entry_target(pc, is_function)?;
        if require_active && !site.active() {
            return None;
        }
        Some(site.enter().map(|(retry, generation)| {
            self.clock = self.clock.saturating_add(1);
            usage.touch(self.clock);
            (code.clone(), retry, generation, target)
        }))
    }

    #[cfg(test)]
    pub fn enter(
        &mut self,
        base: usize,
        pc: usize,
        is_function: bool,
    ) -> Option<(Rc<Code>, bool, u64)> {
        self.enter_site(base, pc, is_function, false)?
            .map(|(code, retry, generation, _)| (code, retry, generation))
    }

    #[inline(always)]
    pub fn may_enter_function(&self, base: usize) -> bool {
        let hash = base >> 3;
        self.function_filter[(hash >> 6) % FILTER_WORDS] & (1 << (hash & 63)) != 0
    }

    #[inline(always)]
    pub fn may_resume_at(&self, addr: usize) -> bool {
        self.filter[(addr >> 6) % FILTER_WORDS] & (1 << (addr & 63)) != 0
    }

    pub fn has_return(&self, base: usize, addr: usize) -> bool {
        self.returns
            .get(&addr)
            .is_some_and(|site| site.owner == base)
    }

    // Used only to classify return misses under --jit-stats.
    pub fn has_function(&self, base: usize) -> bool {
        self.entries.contains_key(&base)
    }

    pub fn enter_return(&mut self, base: usize, pc: usize) -> Option<Rc<Code>> {
        let site = self.returns.get_mut(&base.checked_add(pc)?)?;
        if site.owner != base || !site.admit() {
            return None;
        }
        let (code, usage) = self.entries.get_mut(&site.owner)?;
        if code.id != site.id {
            return None;
        }
        self.clock = self.clock.saturating_add(1);
        usage.touch(self.clock);
        Some(code.clone())
    }

    pub fn record_return(&mut self, base: usize, pc: usize, code_id: u64, completed: u32) {
        // Reentrant code or GC may already have replaced this site.
        if let Some(site) = self.returns.get_mut(&(base + pc))
            && site.owner == base
            && site.id == code_id
        {
            site.observe(completed);
        }
    }

    pub fn clear(&mut self, stats: &mut JitStats) {
        if !self.entries.is_empty() {
            stats.cache_invalidations += 1;
        }
        self.entries.clear();
        self.returns.clear();
        self.filter.fill(0);
        self.function_filter.fill(0);
        self.bytes = 0;
        self.clock = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_return_cooldown_is_local_and_recovers() {
        let mut site = ReturnSite::default();
        for _ in 0..7 {
            site.observe(1);
        }
        site.observe(9);
        for _ in 0..8 {
            assert!(site.admit());
            site.observe(8);
        }
        for _ in 0..64 {
            assert!(!site.admit());
        }
        assert!(site.admit());
    }

    #[test]
    fn formerly_hot_code_loses_priority_when_idle() {
        let mut hot = Usage::default();
        for now in 1..=255 {
            hot.touch(now);
        }
        assert_eq!(hot.priority(256), (127, 255));
        assert_eq!(hot.priority(2048), (0, 255));
        hot.touch(2049);
        assert_eq!(hot.priority(2049), (1, 2049));
    }
}
