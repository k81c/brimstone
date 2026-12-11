//! Bounded OSR code cache. Addresses in the keys are valid only until the next moving GC.

use std::{collections::HashMap, rc::Rc};

use super::jit::{Code, JitStats};

type Key = (usize, usize);

const DEFAULT_LIMIT: usize = 256;
const MAX_LIMIT: usize = 384;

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
        Self { entries: HashMap::new(), clock: 0, bytes: 0, limit }
    }

    pub fn contains_key(&self, key: &Key) -> bool {
        self.entries.contains_key(key)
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
            self.bytes -= removed.size();
            stats.cache_evictions += 1;
            Some(old)
        } else {
            None
        };
        self.bytes += code.size();
        self.entries.insert(key, (Rc::new(code), Usage::default()));
        stats.cache_peak_entries = stats.cache_peak_entries.max(self.entries.len());
        stats.cache_peak_code_bytes = stats.cache_peak_code_bytes.max(self.bytes);
        victim
    }

    pub fn enter(&mut self, key: &Key) -> Option<(Rc<Code>, bool, u64)> {
        let (code, usage) = self
            .entries
            .get_mut(key)
            .expect("missing compiled OSR entry");
        let (enter, retry, generation) = code.enter();
        if !enter {
            return None;
        }
        self.clock = self.clock.saturating_add(1);
        usage.touch(self.clock);
        Some((code.clone(), retry, generation))
    }

    pub fn clear(&mut self, stats: &mut JitStats) {
        if !self.entries.is_empty() {
            stats.cache_invalidations += 1;
        }
        self.entries.clear();
        self.bytes = 0;
        self.clock = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
