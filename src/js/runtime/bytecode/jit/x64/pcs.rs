//! Sets and maps of the PCs of one function, for less compile time than hashing.

use std::ops::Index;

/// A set of PCs, as bits.
pub(super) struct PcSet(Vec<u64>);

impl PcSet {
    /// For PCs below `len`. Others are not in the set.
    pub fn new(len: usize, pcs: impl IntoIterator<Item = usize>) -> Self {
        let mut words = vec![0; len.div_ceil(64)];
        for pc in pcs {
            if let Some(word) = words.get_mut(pc / 64) {
                *word |= 1 << (pc % 64);
            }
        }
        Self(words)
    }

    #[inline]
    pub fn contains(&self, pc: &usize) -> bool {
        self.0
            .get(pc / 64)
            .is_some_and(|word| word >> (pc % 64) & 1 != 0)
    }
}

/// What belongs to the instruction at each PC.
pub(super) struct PcMap<T> {
    /// One more than the index of the value, or 0.
    indices: Vec<u16>,
    values: Vec<T>,
}

impl<T> PcMap<T> {
    /// For PCs below `len`, of which there are less than 65535.
    pub fn new(len: usize, items: impl Iterator<Item = (usize, T)>) -> Self {
        let mut indices = vec![0; len];
        let mut values = Vec::with_capacity(items.size_hint().0);
        for (pc, value) in items {
            values.push(value);
            indices[pc] = u16::try_from(values.len()).expect("too many instructions");
        }
        Self { indices, values }
    }

    #[inline]
    pub fn get(&self, pc: &usize) -> Option<&T> {
        let index = usize::from(*self.indices.get(*pc)?);
        self.values.get(index.wrapping_sub(1))
    }

    #[inline]
    pub fn contains_key(&self, pc: &usize) -> bool {
        self.get(pc).is_some()
    }
}

impl<T> Index<&usize> for PcMap<T> {
    type Output = T;

    #[inline]
    fn index(&self, pc: &usize) -> &T {
        self.get(pc).expect("no instruction at the PC")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcs_in_and_outside_of_the_function() {
        let set = PcSet::new(130, [0, 63, 64, 129, 400]);
        let found: Vec<_> = (0..500).filter(|pc| set.contains(pc)).collect();
        assert_eq!(found, [0, 63, 64, 129]);
        assert!(!PcSet::new(0, [0]).contains(&0));

        let map = PcMap::new(9, [(0, 'a'), (3, 'b'), (8, 'c')].into_iter());
        assert_eq!((map[&0], map[&3], map[&8]), ('a', 'b', 'c'));
        assert!(!map.contains_key(&1) && map.get(&9).is_none());
    }
}
