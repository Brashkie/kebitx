//! A hash for the engine's own tables: each word of a key multiplied into the rest, far cheaper than
//! the standard library's, which also guards against keys chosen to collide. Use it where the keys
//! come from files that are read, never chosen against a table: a collision costs a slower lookup,
//! never a wrong one.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

/// The hasher.
#[derive(Default, Clone, Copy)]
pub struct Quick(u64);

/// A map, and a set, with it.
pub type QuickMap<K, V> = HashMap<K, V, BuildHasherDefault<Quick>>;
pub type QuickSet<K> = HashSet<K, BuildHasherDefault<Quick>>;

impl Hasher for Quick {
    fn finish(&self) -> u64 {
        // the multiplications put most of the key in the high bits: one more, after the high half
        // is folded onto the low, spreads it over the low bits too, which pick a table's slot
        let h = (self.0 ^ self.0 >> 32).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        h ^ h >> 32
    }
    fn write(&mut self, bytes: &[u8]) {
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.write_u64(u64::from_le_bytes(*word));
        }
        if !rest.is_empty() {
            let mut w = [0u8; 8];
            w[..rest.len()].copy_from_slice(rest);
            self.write_u64(u64::from_le_bytes(w));
        }
    }
    fn write_u8(&mut self, n: u8) {
        self.write_u64(u64::from(n));
    }
    fn write_u32(&mut self, n: u32) {
        self.write_u64(u64::from(n));
    }
    fn write_u64(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn write_u128(&mut self, n: u128) {
        self.write_u64(n as u64);
        self.write_u64((n >> 64) as u64);
    }
    fn write_usize(&mut self, n: usize) {
        self.write_u64(n as u64);
    }
}

/// The hash of some bytes, alone.
pub fn quick(bytes: &[u8]) -> u64 {
    let mut h = Quick::default();
    h.write(bytes);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_a_byte_apart_spread_over_the_slots() {
        // keys of chunks, as a world has them: x and z little-endian, then a tag and a height
        let mut slots = [0u32; 256];
        for x in 0..64i32 {
            for z in 0..64i32 {
                let mut key = x.to_le_bytes().to_vec();
                key.extend_from_slice(&z.to_le_bytes());
                key.extend_from_slice(&[47, 3]);
                slots[(quick(&key) & 255) as usize] += 1;
            }
        }
        // 4096 keys in 256 slots: 16 each on average, and none further from it than chance puts them
        assert!(slots.iter().all(|n| (5..=32).contains(n)), "{slots:?}");
    }
}
