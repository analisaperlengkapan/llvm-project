//! Small non-cryptographic hasher for compiler-internal maps.
//!
//! The IR does not expose these maps to untrusted keys, so a fast integer
//! mixer is a better trade-off than the default SipHash implementation.

use core::hash::{BuildHasherDefault, Hasher};
use std::collections::{HashMap, HashSet};

/// Rotate-and-multiply hasher for compiler-internal integer keys.
#[derive(Clone, Copy, Debug)]
pub struct FastHasher(u64);

impl Default for FastHasher {
    fn default() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
}

impl FastHasher {
    #[inline]
    fn add(&mut self, value: u64) {
        self.0 = (self.0.rotate_left(5) ^ value).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for FastHasher {
    fn finish(&self) -> u64 {
        // The byte mixer leaves short ASCII keys clustered in a few low
        // buckets (`"flag0"`, `"flag1"`, ... collided thousands deep), which
        // made metadata-string interning quadratic. Avalanche the final value
        // so every key reaches a distinct bucket.
        let mut value = self.0;
        value ^= value >> 33;
        value = value.wrapping_mul(0xff51_afd7_ed55_8ccd);
        value ^= value >> 33;
        value = value.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
        value ^= value >> 33;
        value
    }

    fn write(&mut self, bytes: &[u8]) {
        let (chunks, remainder) = bytes.as_chunks::<8>();
        for chunk in chunks {
            self.add(u64::from_le_bytes(*chunk));
        }
        for &byte in remainder {
            self.add(u64::from(byte));
        }
    }

    #[inline]
    fn write_u8(&mut self, value: u8) {
        self.add(u64::from(value));
    }

    #[inline]
    fn write_u16(&mut self, value: u16) {
        self.add(u64::from(value));
    }

    #[inline]
    fn write_u32(&mut self, value: u32) {
        self.add(u64::from(value));
    }

    #[inline]
    fn write_u64(&mut self, value: u64) {
        self.add(value);
    }

    #[inline]
    fn write_u128(&mut self, value: u128) {
        self.add(value as u64);
        self.add((value >> 64) as u64);
    }

    #[inline]
    fn write_usize(&mut self, value: usize) {
        self.add(value as u64);
    }

    #[inline]
    fn write_i8(&mut self, value: i8) {
        self.add(value as u8 as u64);
    }

    #[inline]
    fn write_i16(&mut self, value: i16) {
        self.add(value as u16 as u64);
    }

    #[inline]
    fn write_i32(&mut self, value: i32) {
        self.add(value as u32 as u64);
    }

    #[inline]
    fn write_i64(&mut self, value: i64) {
        self.add(value as u64);
    }

    #[inline]
    fn write_i128(&mut self, value: i128) {
        self.write_u128(value as u128);
    }

    #[inline]
    fn write_isize(&mut self, value: isize) {
        self.add(value as usize as u64);
    }
}

/// Hash map using [`FastHasher`].
pub type FastHashMap<K, V> = HashMap<K, V, BuildHasherDefault<FastHasher>>;

/// Hash set using [`FastHasher`].
pub type FastHashSet<T> = HashSet<T, BuildHasherDefault<FastHasher>>;

/// Below this capacity a reused table is always cleared in place.
const REUSE_MIN_CAPACITY: usize = 64;

/// Empties a hash table kept to be reused, as for each function of a module.
///
/// `clear` costs the table's capacity, not its length: after one large
/// function, clearing for every later small one would cost the large one's
/// size each time, a quadratic total. Once the capacity is past four times
/// what the last use filled, the storage is dropped instead, so each clear
/// costs at most a constant times the use before it.
pub trait ClearForReuse {
    /// Empties the table in place, or drops its storage when the last use
    /// filled little of it.
    fn clear_for_reuse(&mut self);
}

// The one place that may clear a table in place: clippy.toml disallows it
// elsewhere.
#[allow(clippy::disallowed_methods)]
impl<K, V, S: Default> ClearForReuse for HashMap<K, V, S> {
    fn clear_for_reuse(&mut self) {
        if self.capacity() > REUSE_MIN_CAPACITY.max(self.len().saturating_mul(4)) {
            *self = HashMap::default();
        } else {
            self.clear();
        }
    }
}

#[allow(clippy::disallowed_methods)]
impl<T, S: Default> ClearForReuse for HashSet<T, S> {
    fn clear_for_reuse(&mut self) {
        if self.capacity() > REUSE_MIN_CAPACITY.max(self.len().saturating_mul(4)) {
            *self = HashSet::default();
        } else {
            self.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_string_keys_spread_across_buckets() {
        let mut buckets = [0usize; 1024];
        let mut hasher = FastHasher::default();
        for index in 0..1000 {
            use core::hash::Hash;
            format!("flag{index}").hash(&mut hasher);
            buckets[(hasher.finish() as usize) & 1023] += 1;
            hasher = FastHasher::default();
        }
        let deepest = *buckets.iter().max().expect("buckets");
        assert!(deepest < 10, "one bucket holds {deepest} keys");
    }

    #[test]
    fn clearing_for_reuse_drops_storage_a_small_use_left_large() {
        let mut map: FastHashMap<u32, u32> = FastHashMap::default();
        map.extend((0..10_000).map(|key| (key, key)));
        // The large use itself is cleared in place.
        map.clear_for_reuse();
        assert!(map.is_empty() && map.capacity() >= 10_000);
        // A small use after it drops the storage.
        map.insert(1, 1);
        map.clear_for_reuse();
        assert!(map.is_empty() && map.capacity() <= REUSE_MIN_CAPACITY);
        let mut set: FastHashSet<u32> = (0..10_000).collect();
        set.clear_for_reuse();
        set.insert(1);
        set.clear_for_reuse();
        assert!(set.is_empty() && set.capacity() <= REUSE_MIN_CAPACITY);
    }
}
