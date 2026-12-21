use std::hash::Hasher;

use rustc_hash::FxHasher as RustcFxHasher;

/// A hasher that can be built from a per-map seed. Maps whose hasher is
/// `SEEDED` store a random seed in their header (drawn from the context RNG
/// when the map is created, so the seed travels with the map across GC moves,
/// resizes that copy the header, and serialized-heap snapshots) and pass it
/// here on every probe. Unseeded hashers ignore the seed and maps using them
/// store zero, avoiding an RNG draw on creation.
pub trait BsBuildHasher {
    const SEEDED: bool;

    fn build_hasher(seed: u64) -> impl Hasher;
}

/// Fast keyed hasher for tables whose keys are attacker-controlled
/// (Map/Set entries, sparse array indices, module cache paths).
///
/// This replaces an unkeyed SipHasher13: `SipHasher13::new()` uses zero keys,
/// so despite the name it provided no hash-flooding resistance at all --
/// colliding keys could be precomputed offline -- while costing a full
/// SipHash compression per probe (and probes happen twice for the common
/// `m.set(k, m.get(k) + 1)` pattern).
///
/// Design: the state starts at the map's secret 64-bit seed. Each write xors
/// the value in and multiplies by an odd constant (the FxHash-style
/// accumulate, which keeps multi-write sequences order-sensitive), and
/// `finish` applies a Stafford/splitmix64-style xorshift-multiply-xorshift
/// avalanche so every output bit -- including the low bits our tables mask
/// for the bucket index -- depends on every input bit and on the seed. The
/// dominant key shapes write exactly once (a string/object/symbol `u32`
/// hash code, a number's raw `u64` bits, a sparse index `u32`), so a probe
/// hash is two multiplies and two xorshifts.
///
/// Security model, honestly stated: this is not a PRF and makes no
/// cryptographic claim (the finalizer is a bijection; an attacker who could
/// read full hash outputs could invert it). What it provides is the standard
/// seeded-hash flooding resistance used by e.g. Go's memhash: without the
/// per-map seed, an attacker cannot precompute keys that collide in a chosen
/// bucket better than by online trial, and each map has an independent seed
/// so collisions found against one map do not transfer to another. That is
/// strictly stronger than the previous unkeyed SipHash13. Seeds for maps
/// created during initial-heap setup come from the deterministic context RNG
/// (preserving snapshot reproducibility, with the seed stored in the map
/// header so restored maps stay consistent); maps created afterwards --
/// including every user Map/Set -- get entropy-seeded values.
pub struct SeededHasher {
    state: u64,
}

const SEED_MIX: u64 = 0x9e37_79b9_7f4a_7c15;
const FINISH_MIX: u64 = 0xbf58_476d_1ce4_e5b9;

impl SeededHasher {
    #[inline]
    fn accumulate(&mut self, value: u64) {
        self.state = (self.state ^ value).wrapping_mul(SEED_MIX);
    }
}

impl Hasher for SeededHasher {
    #[inline]
    fn finish(&self) -> u64 {
        let mut hash = self.state;
        hash ^= hash >> 29;
        hash = hash.wrapping_mul(FINISH_MIX);
        hash ^= hash >> 32;
        hash
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        // Length first so trailing zero bytes cannot alias a shorter input.
        self.accumulate(bytes.len() as u64);
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            self.accumulate(u64::from_le_bytes(chunk.try_into().unwrap()));
        }
        let remainder = chunks.remainder();
        if !remainder.is_empty() {
            let mut tail = [0u8; 8];
            tail[..remainder.len()].copy_from_slice(remainder);
            self.accumulate(u64::from_le_bytes(tail));
        }
    }

    #[inline]
    fn write_u8(&mut self, value: u8) {
        self.accumulate(value as u64);
    }

    #[inline]
    fn write_u16(&mut self, value: u16) {
        self.accumulate(value as u64);
    }

    #[inline]
    fn write_u32(&mut self, value: u32) {
        self.accumulate(value as u64);
    }

    #[inline]
    fn write_u64(&mut self, value: u64) {
        self.accumulate(value);
    }

    #[inline]
    fn write_usize(&mut self, value: usize) {
        self.accumulate(value as u64);
    }
}

impl BsBuildHasher for SeededHasher {
    const SEEDED: bool = true;

    #[inline]
    fn build_hasher(seed: u64) -> impl Hasher {
        // Xor a fixed constant so a zero seed (never expected for seeded
        // maps, but cheap insurance) does not make a zero key hash to a
        // trivially structured state.
        SeededHasher { state: seed ^ SEED_MIX }
    }
}

pub struct FxHasher;

impl BsBuildHasher for FxHasher {
    const SEEDED: bool = false;

    #[inline]
    fn build_hasher(_seed: u64) -> impl Hasher {
        RustcFxHasher::default()
    }
}

/// Hasher seeded per map, resistant to hash-flooding (see `SeededHasher`).
pub type HashDosResistantHasher = SeededHasher;

/// A hasher optimizing for speed rather than any security properties.
pub type FastHasher = FxHasher;

#[cfg(test)]
mod tests {
    use std::hash::{Hash, Hasher};

    use super::{BsBuildHasher, SeededHasher};

    fn hash_u64(seed: u64, value: u64) -> u64 {
        let mut hasher = SeededHasher::build_hasher(seed);
        value.hash(&mut hasher);
        hasher.finish()
    }

    fn hash_u32(seed: u64, value: u32) -> u64 {
        let mut hasher = SeededHasher::build_hasher(seed);
        value.hash(&mut hasher);
        hasher.finish()
    }

    /// Bucket occupancy for `n` keys in a table of `capacity` buckets.
    /// Returns (max chain, number of occupied buckets).
    fn bucket_stats(hashes: impl Iterator<Item = u64>, capacity: usize) -> (usize, usize) {
        let mut buckets = vec![0usize; capacity];
        for hash in hashes {
            buckets[(hash as usize) & (capacity - 1)] += 1;
        }
        (
            *buckets.iter().max().unwrap(),
            buckets.iter().filter(|&&count| count > 0).count(),
        )
    }

    #[test]
    fn sequential_keys_distribute() {
        // Sequential SMI-like raw values and sequential u32 hash codes are
        // the shapes Map/Set and sparse arrays actually probe with. With
        // 4096 keys in 8192 buckets (load 0.5, our tables' steady state)
        // a good hash has max chain in single digits; a hash whose low
        // bits are structured (e.g. plain multiply) piles up badly.
        for seed in [0, 1, 0xdead_beef_cafe_f00d] {
            let (max_chain, occupied) =
                bucket_stats((0..4096u64).map(|i| hash_u64(seed, i)), 8192);
            assert!(max_chain <= 8, "u64 seed {seed:#x}: max chain {max_chain}");
            assert!(occupied > 3000, "u64 seed {seed:#x}: occupied {occupied}");

            let (max_chain, occupied) =
                bucket_stats((0..4096u32).map(|i| hash_u32(seed, i)), 8192);
            assert!(max_chain <= 8, "u32 seed {seed:#x}: max chain {max_chain}");
            assert!(occupied > 3000, "u32 seed {seed:#x}: occupied {occupied}");
        }
    }

    #[test]
    fn strided_and_power_of_two_keys_distribute() {
        // Adversarial-ish strides: keys differing only in high bits, and
        // keys that are multiples of the table capacity (fatal to hashes
        // whose low bits copy the input's low bits).
        let seed = 0x0123_4567_89ab_cdef;
        let (max_chain, _) =
            bucket_stats((0..4096u64).map(|i| hash_u64(seed, i << 32)), 8192);
        assert!(max_chain <= 8, "high-bit keys: max chain {max_chain}");

        let (max_chain, _) =
            bucket_stats((0..4096u64).map(|i| hash_u64(seed, i * 8192)), 8192);
        assert!(max_chain <= 8, "capacity-strided keys: max chain {max_chain}");

        let (max_chain, _) = bucket_stats(
            (0..64u64).flat_map(|i| (0..64u64).map(move |j| hash_u64(seed, (i << 16) | j))),
            8192,
        );
        assert!(max_chain <= 8, "grid keys: max chain {max_chain}");
    }

    #[test]
    fn seed_changes_buckets() {
        // The same key set must land in different buckets under a different
        // seed, otherwise precomputed collisions would transfer between maps.
        let buckets_a: Vec<usize> = (0..256u64)
            .map(|i| (hash_u64(111, i) as usize) & 1023)
            .collect();
        let buckets_b: Vec<usize> = (0..256u64)
            .map(|i| (hash_u64(222, i) as usize) & 1023)
            .collect();
        let same = buckets_a
            .iter()
            .zip(&buckets_b)
            .filter(|(a, b)| a == b)
            .count();
        // Expect ~256/1024 by chance; anything near 256 means seed is ignored.
        assert!(same < 32, "seed barely matters: {same}/256 same bucket");
    }

    #[test]
    fn multi_write_is_order_sensitive() {
        let hash_pair = |a: u64, b: u64| {
            let mut hasher = SeededHasher::build_hasher(7);
            a.hash(&mut hasher);
            b.hash(&mut hasher);
            hasher.finish()
        };
        assert_ne!(hash_pair(1, 2), hash_pair(2, 1));
        assert_ne!(hash_pair(1, 2), hash_pair(3, 0));
    }
}
