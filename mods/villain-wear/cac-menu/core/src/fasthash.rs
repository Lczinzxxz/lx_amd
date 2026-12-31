//! A fast hasher for the tables keyed by game hashes and short names (the catalog, its base and style tables, the
//! card grouping). The keys are the program's own data, never chosen by an attacker, so the default hasher's
//! protection against crafted keys costs time and buys nothing here. (The FxHash mix: one multiply per word.)

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

#[derive(Default, Clone, Copy)]
pub struct FxHasher {
    hash: u64,
}

impl FxHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(SEED);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            self.add(u64::from_le_bytes(c.try_into().unwrap()));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut w = [0u8; 8];
            w[..rest.len()].copy_from_slice(rest);
            self.add(u64::from_le_bytes(w) ^ ((rest.len() as u64) << 56));
        }
    }
    #[inline]
    fn write_u8(&mut self, i: u8) {
        self.add(i as u64);
    }
    #[inline]
    fn write_u32(&mut self, i: u32) {
        self.add(i as u64);
    }
    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.add(i);
    }
    #[inline]
    fn write_usize(&mut self, i: usize) {
        self.add(i as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        // the multiply leaves the entropy in the high bits; the table indexes by the low ones
        self.hash.rotate_left(26)
    }
}

pub type FastBuild = BuildHasherDefault<FxHasher>;
pub type FastMap<K, V> = HashMap<K, V, FastBuild>;
pub type FastSet<K> = HashSet<K, FastBuild>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn behaves_as_a_map() {
        let mut m: FastMap<String, u32> = FastMap::default();
        for i in 0..5000u32 {
            m.insert(format!("name {i}"), i);
        }
        assert_eq!(m.len(), 5000);
        assert!((0..5000u32).all(|i| m.get(format!("name {i}").as_str()) == Some(&i)));
        let mut ids: FastMap<u32, usize> = FastMap::default();
        for i in 0..5000u32 {
            ids.insert(i.wrapping_mul(0x9e37_79b9), i as usize);
        }
        assert!((0..5000u32).all(|i| ids[&i.wrapping_mul(0x9e37_79b9)] == i as usize));
        // two strings that differ only by a trailing zero byte or length do not collide trivially
        let mut a = FxHasher::default();
        a.write(b"ab");
        let mut b = FxHasher::default();
        b.write(b"ab\0");
        assert_ne!(a.finish(), b.finish());
    }
}
