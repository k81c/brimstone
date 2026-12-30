//! Bounded cache of function bodies shared by function, loop and
//! return entries. Keys are bytecode base addresses, repaired
//! against forwarding pointers after every moving GC (see
//! `repair_for_gc`); plan-bearing bodies and dead functions are
//! evicted there instead.

use std::{
    cell::Cell,
    collections::VecDeque,
    rc::{Rc, Weak},
};

use rustc_hash::FxHashMap;

use super::jit::{Code, EpochVariant, JitStats};

type Key = usize;
type Activation = (Rc<Code>, bool, u64, *const u8);
type LinkedActivation = (Rc<Code>, bool, u64, *const u8, bool);

// Thousands of bodies: large programs (bundled tooling) warm
// thousands of distinct functions, and a 256-body cache thrashed
// against them -- compile, evict, recompile -- costing more than
// the interpreter it was meant to beat. The byte budget bounds
// retained code (average body ~10KB at the old peak) so the
// entry limit alone cannot retain unbounded code.
const DEFAULT_LIMIT: usize = 4_096;
const MAX_LIMIT: usize = 16_384;
const AUTO_LIMIT: usize = DEFAULT_LIMIT;
const DEFAULT_BYTE_BUDGET: usize = 48 * 1024 * 1024;
const LINK_SLOTS: usize = 256;
/// Entries that need no lookup in a hash table.
const LAST_ENTRIES: usize = 256;
const AUTO_LINK_HITS: u8 = 8;

#[derive(Default)]
struct ShortCooldown {
    short: u8,
    remaining: u16,
    /// Current suppression delay; doubles per re-trigger
    /// (exponential re-trial backoff, item 16) and resets when a
    /// long segment proves the site profitable again.
    delay: u16,
}

impl ShortCooldown {
    fn admit(&mut self) -> bool {
        if self.remaining == 0 {
            return true;
        }
        self.remaining -= 1;
        false
    }

    fn observe(&mut self, short: bool) {
        if !short {
            self.short = 0;
            self.delay = 0;
        } else {
            self.short += 1;
            if self.short == 8 {
                self.short = 0;
                self.delay = if self.delay == 0 {
                    512
                } else {
                    self.delay.saturating_mul(2).min(4_096)
                };
                self.remaining = self.delay;
            }
        }
    }
}

// A hit is only a hint. Check the live function and its exact bytecode PC before
// using an entry. No executable address or Rc survives here across a JS call.
#[derive(Default)]
struct ReturnSite {
    owner: Key,
    id: u64,
    // publish_with_frame bounds the buffer length to u32. An out-of-range
    // offset maps to u32::MAX, which cannot pass the live buffer check.
    offset: u32,
    shared: ShortCooldown,
    vm_call: ShortCooldown,
}

impl ReturnSite {
    fn admit(&mut self, vm_return: bool, call_enabled: bool) -> (bool, bool) {
        // Concurrent cooldowns consume the same VM-return opportunity.
        let admitted = self.shared.admit();
        let call_admitted = !vm_return || !call_enabled || self.vm_call.admit();
        // Count VM-call suppression even when the shared cooldown also blocks it.
        (admitted && call_admitted, !call_admitted)
    }

    fn observe(
        &mut self,
        completed: Option<u32>,
        vm_return: bool,
        call_handoff: bool,
        call_limit: u32,
    ) {
        if let Some(completed) = completed {
            self.shared.observe(completed <= 8);
        }
        if vm_return && call_limit != 0 {
            self.vm_call
                .observe(call_handoff && completed.is_some_and(|n| n <= call_limit));
        }
    }
}

const FILTER_WORDS: usize = 128;

#[derive(Clone, Copy, Default)]
struct Usage {
    hits: u8,
    last: u64,
}

impl Usage {
    // Halve old popularity after each window of admitted native entries. Decay lazily so an
    // ordinary hit only updates one entry. Break ties by least recent execution.
    fn priority(&self, now: u64, shift: u32) -> (u8, u64) {
        let age = (now >> shift) - (self.last >> shift);
        let hits = if age >= 8 { 0 } else { self.hits >> age };
        (hits, self.last)
    }

    fn touch(&mut self, now: u64, shift: u32) {
        self.hits = self.priority(now, shift).0.saturating_add(1);
        self.last = now;
    }
}

struct CachedBody {
    code: Rc<Code>,
    usage: Cell<Usage>,
    /// Function-entry site index and target, resolved once at insert so
    /// direct links do not search the entry table per call.
    function_entry: Option<(usize, *const u8)>,
}

impl CachedBody {
    fn admit(&self, clock: &mut u64, shift: u32) {
        // Usage feeds clock-eviction second chances; with
        // thousands of resident bodies the victim choice needs
        // real recency, not a 1-in-16 sample (a body entered a
        // handful of times must outrank one entered once).
        *clock = clock.saturating_add(1);
        let mut usage = self.usage.get();
        usage.touch(*clock, shift);
        self.usage.set(usage);
    }

    fn link(&self, clock: &mut u64, shift: u32) -> Option<Activation> {
        if !self.code.accepts_links {
            return None;
        }
        let (index, target) = self.function_entry?;
        let (retry, generation) = self.code.site_at(index).enter_link()?;
        self.admit(clock, shift);
        Some((self.code.clone(), retry, generation, target))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CallSite {
    caller_id: u64,
    pc: u32,
    callee: Key,
}

impl CallSite {
    fn slot(self) -> usize {
        let mixed =
            self.caller_id.wrapping_mul(0x9e37_79b9) ^ u64::from(self.pc).wrapping_mul(0x85eb_ca6b);
        (mixed ^ (mixed >> 16)) as usize % LINK_SLOTS
    }
}

struct LinkHint {
    site: CallSite,
    epoch: u64,
    body: Weak<CachedBody>,
}

#[derive(Clone, Copy, Default)]
struct LinkOpportunity {
    site: Option<CallSite>,
    hits: u8,
}

impl LinkOpportunity {
    fn observe(&mut self, site: CallSite) -> bool {
        if self.site != Some(site) {
            self.site = Some(site);
            self.hits = 0;
        }
        self.hits = self.hits.saturating_add(1);
        self.hits >= AUTO_LINK_HITS
    }
}

/// Four-entry direct-mapped cache for recent enter_site lookups.
/// Call-heavy loops alternate between caller OSR and callee function
/// sites every iteration, so one entry always missed. Identity is
/// revalidated by exact key match, and entries are dropped on eviction
/// of their base and on clear (GC), the only ways a cached body can be
/// replaced.
struct LastEntry {
    base: Key,
    pc: usize,
    is_function: bool,
    body: Rc<CachedBody>,
    site_index: usize,
    target: *const u8,
}

pub(super) struct CodeCache {
    entries: FxHashMap<Key, Rc<CachedBody>>,
    /// Code id -> key, so guard patching is O(1) instead of a
    /// scan over thousands of resident bodies per IC fill.
    by_id: FxHashMap<u64, Key>,
    /// Removed bodies that a chained call may still be running. The active
    /// segment only pins the body it started in.
    retired: Vec<Rc<CachedBody>>,
    /// Insertion-order clock queue for eviction: (key, code id)
    /// pairs, stale ones skipped by id mismatch. Eviction pops
    /// from the front and gives recently-hot bodies a second
    /// chance at the back, so victim choice is amortized O(1)
    /// instead of an O(n) priority scan per insert.
    clock_queue: VecDeque<(Key, u64)>,
    last_entries: Box<[Option<LastEntry>; LAST_ENTRIES]>,
    link_hints: Option<Box<[Option<LinkHint>; LINK_SLOTS]>>,
    link_opportunities: Option<Box<[LinkOpportunity; LINK_SLOTS]>>,
    usage_shift: u32,
    returns: FxHashMap<usize, ReturnSite>,
    // Negative filter for the interpreter's very common return path. Collisions
    // and stale bits after eviction can only cause an extra exact lookup.
    filter: [u64; FILTER_WORDS],
    // Negative hint for function entry. Stale bits after eviction are harmless.
    function_filter: [u64; FILTER_WORDS],
    clock: u64,
    bytes: usize,
    limit: usize,
    byte_budget: usize,
    return_call_limit: u32,
}

impl CodeCache {
    pub fn new(direct_link: bool, auto_link: bool) -> Self {
        // An experimental override for capacity comparisons and pressure tests.
        let (default, max) = if auto_link {
            (AUTO_LIMIT, AUTO_LIMIT)
        } else {
            (DEFAULT_LIMIT, MAX_LIMIT)
        };
        let limit = std::env::var("BRIMSTONE_JIT_CACHE_LIMIT")
            .ok()
            .and_then(|value| value.parse().ok())
            .filter(|n| (1..=max).contains(n))
            .unwrap_or(default);
        let mut cache = Self::with_limit(limit);
        if let Some(budget) = std::env::var("BRIMSTONE_JIT_CACHE_BYTES")
            .ok()
            .and_then(|value| value.parse().ok())
            .filter(|n| (1024..=1024 * 1024 * 1024).contains(n))
        {
            cache.byte_budget = budget;
        }
        cache.link_hints = direct_link.then(|| Box::new(std::array::from_fn(|_| None)));
        if auto_link {
            cache.link_opportunities = Some(Box::new([LinkOpportunity::default(); LINK_SLOTS]));
            cache.usage_shift = 10;
        }
        cache.return_call_limit = std::env::var("BRIMSTONE_JIT_RETURN_CALL_LIMIT")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(0);
        cache
    }

    pub fn with_limit(limit: usize) -> Self {
        Self::with_limits(limit, DEFAULT_BYTE_BUDGET)
    }

    pub fn with_limits(limit: usize, byte_budget: usize) -> Self {
        assert!((1..=MAX_LIMIT).contains(&limit));
        Self {
            entries: FxHashMap::default(),
            retired: Vec::new(),
            by_id: FxHashMap::default(),
            clock_queue: VecDeque::new(),
            last_entries: Box::new([const { None }; LAST_ENTRIES]),
            link_hints: None,
            link_opportunities: None,
            usage_shift: 8,
            returns: FxHashMap::default(),
            filter: [0; FILTER_WORDS],
            function_filter: [0; FILTER_WORDS],
            clock: 0,
            bytes: 0,
            limit,
            byte_budget,
            return_call_limit: 0,
        }
    }

    fn body_by_id(&self, id: u64) -> Option<&Rc<CachedBody>> {
        let key = self.by_id.get(&id)?;
        let body = self.entries.get(key)?;
        // The id check guards against a stale index entry ever
        // patching a different body that reused the key.
        (body.code.id == id).then_some(body)
    }

    pub fn patch_guard(&self, id: u64, pc: usize, shape: usize, disp: i32) {
        if let Some(body) = self.body_by_id(id) {
            body.code.patch_guard(pc, shape, disp);
        }
    }

    pub fn patch_guard_key(&self, id: u64, key: usize, shape: usize, disp: i32) {
        if let Some(body) = self.body_by_id(id) {
            body.code.patch_guard_key(key, shape, disp);
        }
    }

    /// Rewrite a read prelude to an epoch variant; false when the
    /// body has no epoch site at `pc`.
    pub fn patch_epoch_variant(
        &self,
        id: u64,
        pc: usize,
        variant: EpochVariant,
        polymorphic: bool,
    ) -> bool {
        self.body_by_id(id)
            .is_some_and(|body| body.code.patch_epoch_variant(pc, variant, polymorphic))
    }

    pub fn code_id_of(&self, key: &Key) -> Option<u64> {
        self.entries.get(key).map(|body| body.code.id)
    }

    pub fn contains_key(&self, key: &Key) -> bool {
        self.entries.contains_key(key)
    }

    pub fn supports_entry(&self, base: usize, pc: usize, is_function: bool) -> bool {
        self.entries
            .get(&base)
            .is_some_and(|body| body.code.entry_target(pc, is_function).is_some())
    }

    /// Remove one resident body and its return sites; returns
    /// false when absent. The clock-queue entry is left stale
    /// and skipped later by code-id mismatch.
    fn remove_body(&mut self, key: Key) -> bool {
        let Some(removed) = self.entries.remove(&key) else {
            return false;
        };
        self.by_id.remove(&removed.code.id);
        for &(pc, _) in removed.code.continuations() {
            let addr = key + pc;
            if self
                .returns
                .get(&addr)
                .is_some_and(|site| site.owner == key)
            {
                self.returns.remove(&addr);
            }
        }
        self.bytes -= removed.code.size();
        self.retired.push(removed);
        for last in self.last_entries.iter_mut() {
            if last.as_ref().is_some_and(|last| last.base == key) {
                *last = None;
            }
        }
        true
    }

    /// Evict one victim by clock order: pop from the front,
    /// skipping stale entries, and give a body with recent
    /// repeated use a second chance at the back (usage reset,
    /// so it must re-earn protection). Bounded by one full
    /// rotation; if every resident body is hot, the front body
    /// goes anyway. Amortized O(1) per eviction.
    fn evict_one(&mut self, stats: &mut JitStats) -> Option<Key> {
        let mut rotations = self.clock_queue.len() + 1;
        loop {
            let (key, id) = self.clock_queue.pop_front()?;
            let Some(body) = self.entries.get(&key) else {
                continue;
            };
            if body.code.id != id {
                continue;
            }
            let (hits, _) = body.usage.get().priority(self.clock, self.usage_shift);
            if hits >= 2 && rotations > 0 {
                rotations -= 1;
                body.usage.set(Usage::default());
                self.clock_queue.push_back((key, id));
                continue;
            }
            self.remove_body(key);
            stats.cache_evictions += 1;
            return Some(key);
        }
    }

    /// Insert a body, evicting clock victims until both the
    /// entry limit and the byte budget have room. Returns the
    /// evicted keys so the caller can clear their admission
    /// state. A single body larger than the budget is still
    /// admitted (evicting everything else) rather than never
    /// compiling.
    pub fn insert(&mut self, key: Key, code: Code, stats: &mut JitStats) -> Vec<Key> {
        debug_assert!(!self.contains_key(&key));
        let mut victims = Vec::new();
        while !self.entries.is_empty()
            && (self.entries.len() >= self.limit || self.bytes + code.size() > self.byte_budget)
        {
            match self.evict_one(stats) {
                Some(victim) => victims.push(victim),
                None => break,
            }
        }
        self.bytes += code.size();
        for &(pc, offset) in code.continuations() {
            let addr = key + pc;
            self.filter[(addr >> 6) % FILTER_WORDS] |= 1 << (addr & 63);
            let site = self.returns.entry(addr).or_default();
            site.owner = key;
            site.id = code.id;
            site.offset = u32::try_from(offset).unwrap_or(u32::MAX);
        }
        if code.entry_target(0, true).is_some() {
            let hash = key >> 3;
            self.function_filter[(hash >> 6) % FILTER_WORDS] |= 1 << (hash & 63);
        }
        for last in self.last_entries.iter_mut() {
            if last.as_ref().is_some_and(|last| last.base == key) {
                *last = None;
            }
        }
        let function_entry = code
            .entry_target_indexed(0, true)
            .map(|(index, _, target)| (index, target));
        let id = code.id;
        self.by_id.insert(id, key);
        self.clock_queue.push_back((key, id));
        // Bound stale queue growth from explicit evictions
        // between clock rotations; rebuild is rare and O(n).
        if self.clock_queue.len() > self.limit * 4 + 1024 {
            self.clock_queue = self
                .entries
                .iter()
                .map(|(&key, body)| (key, body.code.id))
                .collect();
            self.clock_queue.push_back((key, id));
        }
        self.entries.insert(
            key,
            Rc::new(CachedBody { code: Rc::new(code), usage: Cell::default(), function_entry }),
        );
        stats.cache_peak_entries = stats.cache_peak_entries.max(self.entries.len());
        stats.cache_peak_code_bytes = stats.cache_peak_code_bytes.max(self.bytes);
        victims
    }

    // Outer None means cold or unavailable; inner Err is a site in cooldown,
    // carrying the suppressed attempts remaining after this one.
    // Find the site and its target together, keeping the executable alive in the result.
    fn last_slot(base: usize, pc: usize, is_function: bool) -> usize {
        ((base >> 4) ^ (base >> 11) ^ pc ^ is_function as usize) & (LAST_ENTRIES - 1)
    }

    pub fn enter_site(
        &mut self,
        base: usize,
        pc: usize,
        is_function: bool,
        require_active: bool,
        interp_ticks_per_instr: u32,
    ) -> Option<Result<Activation, u32>> {
        if let Some(last) = &self.last_entries[Self::last_slot(base, pc, is_function)]
            && last.base == base
            && last.pc == pc
            && last.is_function == is_function
        {
            let body = last.body.clone();
            let site = body.code.site_at(last.site_index);
            if require_active && !site.active() {
                return None;
            }
            let target = last.target;
            super::p1::set_current_code(body.code.id);
            return Some(
                site.enter(interp_ticks_per_instr)
                    .map(|(retry, generation)| {
                        body.admit(&mut self.clock, self.usage_shift);
                        (body.code.clone(), retry, generation, target)
                    }),
            );
        }
        let body = self.entries.get(&base)?.clone();
        let (site_index, site, target) = body.code.entry_target_indexed(pc, is_function)?;
        self.last_entries[Self::last_slot(base, pc, is_function)] = Some(LastEntry {
            base,
            pc,
            is_function,
            body: body.clone(),
            site_index,
            target,
        });
        if require_active && !site.active() {
            return None;
        }
        super::p1::set_current_code(body.code.id);
        Some(
            site.enter(interp_ticks_per_instr)
                .map(|(retry, generation)| {
                    body.admit(&mut self.clock, self.usage_shift);
                    (body.code.clone(), retry, generation, target)
                }),
        )
    }

    /// Like enter_site, but the dispatch cooldown mirror already counted
    /// the suppressed attempts for this site.
    pub fn enter_site_after_cooldown(
        &mut self,
        base: usize,
        pc: usize,
        is_function: bool,
        interp_ticks_per_instr: u32,
    ) -> Option<Result<Activation, u32>> {
        if let Some(last) = &self.last_entries[Self::last_slot(base, pc, is_function)]
            && last.base == base
            && last.pc == pc
            && last.is_function == is_function
        {
            let body = last.body.clone();
            super::p1::set_current_code(body.code.id);
            let entered = body
                .code
                .site_at(last.site_index)
                .enter_after_cooldown(interp_ticks_per_instr);
            return Some(entered.map(|(retry, generation)| {
                body.admit(&mut self.clock, self.usage_shift);
                (body.code.clone(), retry, generation, last.target)
            }));
        }
        let body = self.entries.get(&base)?.clone();
        let (site_index, site, target) = body.code.entry_target_indexed(pc, is_function)?;
        self.last_entries[Self::last_slot(base, pc, is_function)] = Some(LastEntry {
            base,
            pc,
            is_function,
            body: body.clone(),
            site_index,
            target,
        });
        super::p1::set_current_code(body.code.id);
        let entered = site.enter_after_cooldown(interp_ticks_per_instr);
        Some(entered.map(|(retry, generation)| {
            body.admit(&mut self.clock, self.usage_shift);
            (body.code.clone(), retry, generation, target)
        }))
    }

    /// Profitability trial counters summed over resident bodies.
    pub fn trial_stats(&self) -> (u64, u64, u64) {
        let mut total = (0u64, 0u64, 0u64);
        for body in self.entries.values() {
            let stats = body.code.trial_stats();
            total.0 += stats.0;
            total.1 += stats.1;
            total.2 += stats.2;
        }
        total
    }

    #[cfg(test)]
    pub fn enter(
        &mut self,
        base: usize,
        pc: usize,
        is_function: bool,
    ) -> Option<(Rc<Code>, bool, u64)> {
        self.enter_site(base, pc, is_function, false, 48)?
            .ok()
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

    // Sampling must not advance warmup, cooldown, or cache replacement state.
    pub fn active_function_entry(&self, base: usize) -> bool {
        self.entries
            .get(&base)
            .and_then(|body| body.code.entry_target(0, true))
            .is_some_and(|(site, _)| site.active())
    }

    /// No native code is running, so nothing can return into a removed body.
    pub fn drop_retired(&mut self) {
        self.retired.clear();
    }

    /// Code of the function whose bytecode is at `base`, and where chained calls
    /// enter it.
    pub fn chain_target(&self, base: usize) -> Option<(Rc<Code>, *const u8)> {
        let body = self.entries.get(&base)?;
        Some((body.code.clone(), body.function_entry?.1))
    }

    pub fn skips_unused(&self, key: Key) -> bool {
        self.entries
            .get(&key)
            .is_some_and(|body| body.code.skips_unused)
    }

    pub fn chain_site_before(&self, id: u64, return_pc: usize) -> Option<usize> {
        self.body_by_id(id)?.code.chain_site_before(return_pc)
    }

    pub fn settle_chain_site(&self, id: u64, pc: usize) {
        if let Some(body) = self.by_id.get(&id).and_then(|key| self.entries.get(key)) {
            body.code.settle_chain_site(pc);
        }
    }

    /// Pin a resident body's function-entry target for a chain-call
    /// table entry: (code, target, code id, site cooling). The Rc
    /// keeps the executable alive while generated code may jump to
    /// it without a segment owner.
    pub fn function_entry_pin(&self, base: usize) -> Option<(Rc<Code>, *const u8, u64, bool)> {
        let body = self.entries.get(&base)?;
        let (index, target) = body.function_entry?;
        let cooling = body.code.site_at(index).cooling();
        Some((body.code.clone(), target, body.code.id, cooling))
    }

    /// Record a guard/unsupported exit against a resident body's
    /// function-entry site (chain-call clear path), so repeated
    /// short exits cool the site down and fill refuses it.
    pub fn record_function_exit(&self, base: usize, instruction_pc: usize, reason: u32) {
        if let Some(body) = self.entries.get(&base)
            && body.function_entry.is_some()
        {
            body.code
                .record_exit(0, true, instruction_pc, reason, 0, false, false, 0);
        }
    }

    // Failed links fall back to ordinary dispatch. Leave any cooldown for
    // that path to consume exactly once, and never heat a cold target here.
    #[cfg(test)]
    pub fn link_function(&mut self, base: usize) -> Option<Activation> {
        self.entries
            .get(&base)?
            .link(&mut self.clock, self.usage_shift)
    }

    pub fn link_function_cached(
        &mut self,
        caller_id: u64,
        pc: u32,
        base: usize,
        epoch: u64,
    ) -> Option<LinkedActivation> {
        let site = CallSite { caller_id, pc, callee: base };
        let slot = site.slot();
        if let Some(hint) = self
            .link_hints
            .as_ref()
            .and_then(|hints| hints[slot].as_ref())
            && hint.site == site
            && hint.epoch == epoch
            && let Some(body) = hint.body.upgrade()
        {
            let (code, retry, generation, target) = body.link(&mut self.clock, self.usage_shift)?;
            return Some((code, retry, generation, target, true));
        }
        let body = self.entries.get(&base)?;
        let (code, retry, generation, target) = body.link(&mut self.clock, self.usage_shift)?;
        if let Some(hints) = &mut self.link_hints {
            hints[slot] = Some(LinkHint { site, epoch, body: Rc::downgrade(body) });
        }
        Some((code, retry, generation, target, false))
    }

    pub fn observe_link_opportunity(
        &mut self,
        caller: Key,
        caller_id: u64,
        pc: usize,
        callee: Key,
    ) -> bool {
        let Some(opportunities) = &mut self.link_opportunities else {
            return false;
        };
        let Some(body) = self.entries.get(&caller) else {
            return false;
        };
        let code = &body.code;
        if code.id != caller_id
            || !code.accepts_links
            || (code.continuation_target(pc).is_none()
                && code.direct_continuation_target(pc).is_none())
        {
            return false;
        }
        let Ok(pc) = u32::try_from(pc) else {
            return false;
        };
        let site = CallSite { caller_id: code.id, pc, callee };
        opportunities[site.slot()].observe(site)
    }

    pub fn link_return(&mut self, base: usize, pc: usize) -> Option<(Rc<Code>, *const u8)> {
        let addr = base.checked_add(pc)?;
        let site = self.returns.get(&addr).filter(|site| site.owner == base);
        let body = self.entries.get(&base)?;
        let code = &body.code;
        if !code.accepts_links {
            return None;
        }
        let target = if let Some(site) = site {
            if site.shared.remaining != 0 || code.id != site.id {
                return None;
            }
            code.target_at_offset(site.offset as usize)?
        } else {
            code.direct_continuation_target(pc)?
        };
        body.admit(&mut self.clock, self.usage_shift);
        Some((code.clone(), target))
    }

    // The second result identifies suppression by the VM-only call policy.
    // The third is the suppressed attempts remaining after this one, so
    // dispatch can mirror the countdown instead of looking the site up.
    pub fn enter_return_with_origin(
        &mut self,
        base: usize,
        pc: usize,
        vm_return: bool,
        after_cooldown: bool,
    ) -> (Option<Rc<Code>>, bool, u16) {
        let Some(addr) = base.checked_add(pc) else {
            return (None, false, 0);
        };
        let Some(site) = self.returns.get_mut(&addr) else {
            return (None, false, 0);
        };
        if site.owner != base {
            return (None, false, 0);
        }
        let call_enabled = self.return_call_limit != 0;
        if after_cooldown {
            // The dispatch mirror counted the suppressed attempts.
            site.shared.remaining = 0;
            site.vm_call.remaining = 0;
        }
        let (admitted, call_suppressed) = site.admit(vm_return, call_enabled);
        if !admitted {
            let remaining = site.shared.remaining.max(if vm_return && call_enabled {
                site.vm_call.remaining
            } else {
                0
            });
            return (None, call_suppressed, remaining);
        }
        let Some(body) = self.entries.get(&site.owner) else {
            return (None, false, 0);
        };
        let code = &body.code;
        if code.id != site.id {
            return (None, false, 0);
        }
        body.admit(&mut self.clock, self.usage_shift);
        (Some(code.clone()), false, 0)
    }

    #[cfg(test)]
    pub fn enter_return(&mut self, base: usize, pc: usize) -> Option<Rc<Code>> {
        self.enter_return_with_origin(base, pc, false, false).0
    }

    pub fn record_return(
        &mut self,
        base: usize,
        pc: usize,
        code_id: u64,
        completed: Option<u32>,
        vm_return: bool,
        call_handoff: bool,
    ) {
        // Reentrant code or GC may already have replaced this site.
        if let Some(site) = self.returns.get_mut(&(base + pc))
            && site.owner == base
            && site.id == code_id
        {
            site.observe(completed, vm_return, call_handoff, self.return_call_limit);
        }
    }

    /// Evict one body (plan maturation installs a recompiled caller;
    /// only that body must go, not the whole cache). Return sites
    /// owned by the body are removed; an active segment keeps its
    /// Rc and is kept out by the caller's epoch bump.
    pub fn evict(&mut self, key: Key) -> bool {
        self.remove_body(key)
    }

    /// Moving-GC weak repair. `resolve_base` maps a bytecode base
    /// to its post-GC base (`None` = function collected);
    /// `resolve_addr` maps any heap-item start (patched guard
    /// immediates). Movable bodies of live functions survive with
    /// rekeyed entries/return sites and repaired guard immediates;
    /// others (embedded heap addresses at unrecorded sites) and
    /// dead functions are evicted. Link hints and
    /// opportunities are dropped (epoch-validated anyway); return
    /// cooldown state is preserved for survivors. Returns
    /// (survived, evicted).
    pub fn repair_for_gc(
        &mut self,
        resolve_base: &dyn Fn(usize) -> Option<usize>,
        resolve_addr: &dyn Fn(usize) -> Option<usize>,
        is_heap: &dyn Fn(usize) -> bool,
    ) -> (u64, u64) {
        let mut survived = 0u64;
        let mut evicted = 0u64;
        let mut remap: FxHashMap<Key, Key> = FxHashMap::default();
        let entries: Vec<(Key, Rc<CachedBody>)> = self.entries.drain().collect();
        self.bytes = 0;
        for (key, body) in entries {
            let new_key = if body.code.is_movable(is_heap) {
                resolve_base(key)
            } else {
                None
            };
            match new_key {
                Some(new_key) => {
                    body.code.repair_patch_guards(resolve_addr);
                    self.bytes += body.code.size();
                    remap.insert(key, new_key);
                    // Two distinct live functions cannot move onto
                    // one base, so this never overwrites a survivor.
                    debug_assert!(!self.entries.contains_key(&new_key));
                    self.entries.insert(new_key, body);
                    survived += 1;
                }
                None => {
                    self.retired.push(body);
                    evicted += 1;
                }
            }
        }
        // Rebuild the id index and clock queue from survivors
        // (keys moved; stale queue entries would all mismatch).
        self.by_id = self
            .entries
            .iter()
            .map(|(&key, body)| (body.code.id, key))
            .collect();
        self.clock_queue = self
            .entries
            .iter()
            .map(|(&key, body)| (key, body.code.id))
            .collect();
        // Return sites: rekey by owner remap, drop the rest. The
        // site address is owner base + pc; pc is recoverable from
        // the old address.
        let returns: Vec<(usize, ReturnSite)> = self.returns.drain().collect();
        for (addr, mut site) in returns {
            if let Some(&new_owner) = remap.get(&site.owner) {
                let pc = addr - site.owner;
                site.owner = new_owner;
                self.returns.insert(new_owner + pc, site);
            }
        }
        for last in self.last_entries.iter_mut() {
            if let Some(entry) = last {
                match remap.get(&entry.base) {
                    Some(&new_base) => entry.base = new_base,
                    None => *last = None,
                }
            }
        }
        if let Some(hints) = &mut self.link_hints {
            hints.fill_with(|| None);
        }
        if let Some(opportunities) = &mut self.link_opportunities {
            opportunities.fill(LinkOpportunity::default());
        }
        // Negative filters are hints; rebuild them exactly from the
        // survivors so stale bits cannot accumulate across GCs.
        self.filter.fill(0);
        for &addr in self.returns.keys() {
            self.filter[(addr >> 6) % FILTER_WORDS] |= 1 << (addr & 63);
        }
        self.function_filter.fill(0);
        for (&key, body) in &self.entries {
            if body.code.entry_target(0, true).is_some() {
                let hash = key >> 3;
                self.function_filter[(hash >> 6) % FILTER_WORDS] |= 1 << (hash & 63);
            }
        }
        (survived, evicted)
    }

    pub fn clear(&mut self, stats: &mut JitStats) {
        if !self.entries.is_empty() {
            stats.cache_invalidations += 1;
        }
        self.retired
            .extend(self.entries.drain().map(|(_, body)| body));
        self.by_id.clear();
        self.clock_queue.clear();
        self.last_entries.fill_with(|| None);
        if let Some(hints) = &mut self.link_hints {
            hints.fill_with(|| None);
        }
        if let Some(opportunities) = &mut self.link_opportunities {
            opportunities.fill(LinkOpportunity::default());
        }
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
            site.observe(Some(1), false, false, 24);
        }
        site.observe(Some(9), false, false, 24);
        for _ in 0..8 {
            assert_eq!(site.admit(false, true), (true, false));
            site.observe(Some(8), false, false, 24);
        }
        for _ in 0..512 {
            assert_eq!(site.admit(false, true), (false, false));
        }
        assert_eq!(site.admit(false, true), (true, false));
    }

    #[test]
    fn vm_call_streak_resets_and_cooldown_recovers() {
        let mut site = ReturnSite::default();
        for _ in 0..7 {
            site.observe(Some(16), true, true, 24);
        }
        site.observe(Some(25), true, true, 24);
        for _ in 0..7 {
            site.observe(Some(16), true, true, 24);
        }
        site.observe(None, true, false, 24);
        for _ in 0..8 {
            site.observe(Some(16), true, true, 24);
        }
        for _ in 0..512 {
            assert_eq!(site.admit(true, true), (false, true));
        }
        assert_eq!(site.admit(true, true), (true, false));
    }

    #[test]
    fn shared_and_vm_cooldowns_run_concurrently() {
        let mut site = ReturnSite::default();
        for _ in 0..8 {
            site.observe(Some(8), true, true, 24);
        }
        for _ in 0..512 {
            assert_eq!(site.admit(true, true), (false, true));
        }
        assert_eq!(site.admit(true, true), (true, false));
    }

    #[test]
    fn jit_return_neither_charges_nor_consumes_vm_call_cooldown() {
        let mut site = ReturnSite::default();
        for _ in 0..7 {
            site.observe(Some(16), true, true, 24);
        }
        for _ in 0..16 {
            assert_eq!(site.admit(false, true), (true, false));
            site.observe(Some(16), false, false, 24);
        }
        site.observe(Some(16), true, true, 24);
        for _ in 0..512 {
            assert_eq!(site.admit(false, true), (true, false));
        }
        for _ in 0..512 {
            assert_eq!(site.admit(true, true), (false, true));
        }
        assert_eq!(site.admit(true, true), (true, false));
    }

    #[test]
    fn short_link_opportunity_requires_repeated_matching_targets() {
        let mut opportunity = LinkOpportunity::default();
        let a = CallSite { caller_id: 5, pc: 12, callee: 0x1000 };
        let b = CallSite { callee: 0x2000, ..a };
        assert_eq!(a.slot(), b.slot());
        for _ in 0..AUTO_LINK_HITS {
            assert!(!opportunity.observe(a));
            assert!(!opportunity.observe(b));
        }
        for _ in 1..AUTO_LINK_HITS {
            assert!(!opportunity.observe(a));
        }
        assert!(opportunity.observe(a));
        assert!(!opportunity.observe(CallSite { caller_id: 6, ..a }));
    }

    #[test]
    fn formerly_hot_code_loses_priority_when_idle() {
        let mut hot = Usage::default();
        for now in 1..=255 {
            hot.touch(now, 8);
        }
        assert_eq!(hot.priority(256, 8), (127, 255));
        assert_eq!(hot.priority(2048, 8), (0, 255));
        hot.touch(2049, 8);
        assert_eq!(hot.priority(2049, 8), (1, 2049));
    }
}
