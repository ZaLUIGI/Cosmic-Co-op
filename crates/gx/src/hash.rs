//! Fast hashing for the lookups the command stream does for every draw.
//!
//! The standard library's maps hash with SipHash, which resists attackers and so is slow; the
//! keys here are the game's own addresses and register words, so a multiply and a rotate do.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

#[derive(Default, Clone, Copy)]
pub struct FastHasher(u64);

const K: u64 = 0x517C_C1B7_2722_0A95;

impl FastHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(K);
    }
}

impl Hasher for FastHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for c in &mut chunks {
            self.add(u64::from_le_bytes(c.try_into().unwrap()));
        }
        for &b in chunks.remainder() {
            self.add(b as u64);
        }
    }

    #[inline]
    fn write_u8(&mut self, v: u8) {
        self.add(v as u64);
    }

    #[inline]
    fn write_u16(&mut self, v: u16) {
        self.add(v as u64);
    }

    #[inline]
    fn write_u32(&mut self, v: u32) {
        self.add(v as u64);
    }

    #[inline]
    fn write_u64(&mut self, v: u64) {
        self.add(v);
    }

    #[inline]
    fn write_usize(&mut self, v: usize) {
        self.add(v as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        // The map takes the low bits for the bucket and the top seven for its control bytes:
        // fold the well-mixed top half down.
        self.0 ^ (self.0 >> 32)
    }
}

pub type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;
pub type FastSet<K> = HashSet<K, BuildHasherDefault<FastHasher>>;

/// A hash of `data` that runs at memory speed: four independent lanes, 32 bytes a step.
pub fn hash_block(data: &[u8], seed: u64) -> u64 {
    const M: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut lanes = [seed ^ 0x243F_6A88_85A3_08D3, seed ^ 0x1319_8A2E_0370_7344, seed ^ 0xA409_3822_299F_31D0, seed ^ 0x082E_FA98_EC4E_6C89];
    let mut blocks = data.chunks_exact(32);
    for b in &mut blocks {
        for (i, lane) in lanes.iter_mut().enumerate() {
            let v = u64::from_le_bytes(b[8 * i..8 * i + 8].try_into().unwrap());
            *lane = (*lane ^ v).wrapping_mul(M).rotate_left(29);
        }
    }
    let mut h = (data.len() as u64).wrapping_mul(M);
    for lane in lanes {
        h = (h.rotate_left(17) ^ lane).wrapping_mul(M);
    }
    for &b in blocks.remainder() {
        h = (h.rotate_left(8) ^ b as u64).wrapping_mul(M);
    }
    h ^ (h >> 31)
}
