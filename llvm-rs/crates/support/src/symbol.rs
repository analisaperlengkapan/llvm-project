//! String interning for names that appear many times.

use core::fmt;
use core::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use crate::{ClearForReuse, FastHashMap};

/// Returns true when `name` can be printed without quotes.
/// ensures: !ret || !name.is_empty()
/// ensures: name.is_empty() || !name.bytes().all(|byte| byte.is_ascii_digit()) || ret
pub fn is_unquoted_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    if name.bytes().all(|byte| byte.is_ascii_digit()) {
        return true;
    }
    let mut bytes = name.bytes();
    let first = bytes.next().expect("checked non-empty");
    if !is_name_start(first) {
        return false;
    }
    bytes.all(is_name_char)
}

fn is_name_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'-' | b'.' | b'_')
}

fn is_name_char(byte: u8) -> bool {
    is_name_start(byte) || byte.is_ascii_digit()
}

/// A handle to an interned string.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Symbol(u32);

impl Symbol {
    /// Creates a handle from a raw index.
    ///
    /// The caller is responsible for using an index from the same interner.
    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    /// Returns the raw index.
    pub const fn raw(self) -> u32 {
        self.0
    }
}

/// Interner that keeps names in one byte arena.
///
/// The open-addressed table stores symbol indices rather than owned keys, so
/// interning a name allocates only when the arena grows.
///
/// A handle is an index into `names`, the text it names is the slice of `storage` that the pair
/// there gives, and a bucket holds one more than such a handle, because zero is what ends a
/// probe. A name is only ever pushed whole, so both ends of every slice fall on a character
/// boundary; and `u32` is what a handle and a pair are made of, which is what bounds the two.
///
/// What cannot be said here is that a handle came from *this* interner: `resolve` and
/// `is_unquoted` would take a foreign one, which `Symbol::from_raw` can hand out and no field of
/// a `Symbol` can rule out, so verif reports those two and nothing else can retire them.
///
/// invariant: self.unquoted.len() == self.names.len()
/// invariant: self.names.len() <= u32::MAX as usize
/// invariant: self.storage.len() <= u32::MAX as usize * 2
/// invariant: (0..self.names.len()).all(|i| self.names[i].0 as u64 + self.names[i].1 as u64 <= self.storage.len() as u64)
/// invariant: (0..self.buckets.len()).all(|i| self.buckets[i] as usize <= self.names.len())
/// invariant: self.names.is_empty() || self.names.len() < self.buckets.len()
/// invariant: self.buckets.len() <= 1 << 34
/// invariant: (0..self.names.len()).all(|i| self.storage.is_char_boundary(self.names[i].0 as usize) && self.storage.is_char_boundary(self.names[i].0 as usize + self.names[i].1 as usize))
pub struct Interner {
    storage: String,
    names: Vec<(u32, u32)>,
    buckets: Vec<u32>,
    shared: Mutex<FastHashMap<Symbol, Arc<str>>>,
    short_cache: [Option<(u64, Symbol)>; SHORT_CACHE_LEN],
    /// Symbols for the synthetic local slot names, indexed by slot.
    /// Slots above `SLOT_SYMBOL_DENSE_LIMIT` live in `large_slot_symbols`,
    /// so an input-chosen `%4294967295` cannot force a huge vector.
    slot_symbols: Vec<Option<Symbol>>,
    large_slot_symbols: FastHashMap<u32, Symbol>,
    unquoted: Vec<AtomicU8>,
}

const LOCAL_SLOT_PREFIX: char = '\u{1}';
const SLOT_SYMBOL_DENSE_LIMIT: u32 = 1 << 16;
const SHORT_CACHE_LEN: usize = 256;
const UNCLASSIFIED: u8 = 0;
const QUOTED: u8 = 1;
const UNQUOTED: u8 = 2;

impl Default for Interner {
    fn default() -> Self {
        Self {
            storage: String::new(),
            names: Vec::new(),
            buckets: Vec::new(),
            shared: Mutex::new(FastHashMap::default()),
            short_cache: [None; SHORT_CACHE_LEN],
            slot_symbols: Vec::new(),
            large_slot_symbols: FastHashMap::default(),
            unquoted: Vec::new(),
        }
    }
}

#[inline]
fn short_name_key(name: &str) -> Option<u64> {
    let bytes = name.as_bytes();
    if bytes.len() > 7 {
        return None;
    }
    let mut key = (bytes.len() as u64) << 56;
    for (index, &byte) in bytes.iter().enumerate() {
        key |= u64::from(byte) << (index * 8);
    }
    Some(key)
}

#[inline]
fn short_cache_index(key: u64) -> usize {
    let mixed = key.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(23);
    (mixed as usize) & (SHORT_CACHE_LEN - 1)
}

fn slot_from_name(name: &str) -> Option<u32> {
    let digits = name.strip_prefix('\u{1}')?;
    if digits.is_empty()
        || !digits.bytes().all(|byte| byte.is_ascii_digit())
        || (digits.len() > 1 && digits.starts_with('0'))
    {
        return None;
    }
    digits.parse().ok()
}

const HASH_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const HASH_PRIME: u64 = 0x0000_0100_0000_01b3;

/// The hash that a name is looked for with. Its loop needs nothing, which an
/// invariant says for a name of any length.
///
/// invariant: true
#[inline]
fn hash_name(name: &str) -> u64 {
    let mut hash = HASH_OFFSET;
    for &byte in name.as_bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(HASH_PRIME);
    }
    // The low bits choose the bucket, and a product's low bits depend on the
    // low bits of the name only: numbered names would share few buckets.
    hash ^ (hash >> 32)
}

impl Interner {
    /// Creates an empty interner.
    pub fn new() -> Self {
        Self::default()
    }

    /// Interns `name` and returns its handle.
    ///
    /// # Panics
    ///
    /// Panics when the names take more than 4 GiB together: a handle leads to
    /// its text by a `u32`.
    ///
    /// requires: self.storage.len() <= u32::MAX as usize - name.len()
    /// requires: name.len() <= u32::MAX as usize && self.names.len() < u32::MAX as usize
    #[inline]
    pub fn intern(&mut self, name: &str) -> Symbol {
        let short = short_name_key(name);
        if let Some(key) = short
            && let Some((cached_key, symbol)) = self.short_cache[short_cache_index(key)]
            && cached_key == key
        {
            return symbol;
        }
        self.ensure_capacity();
        let slot = slot_from_name(name);
        let hash = hash_name(name);
        if let Some(symbol) = self.find(name, hash) {
            if let Some(key) = short {
                self.short_cache[short_cache_index(key)] = Some((key, symbol));
            }
            if let Some(slot) = slot {
                self.set_slot_symbol(slot, symbol);
            }
            return symbol;
        }
        let offset = u32::try_from(self.storage.len()).expect("symbol storage exceeds 4 GiB");
        let len = u32::try_from(name.len()).expect("symbol exceeds 4 GiB");
        self.storage.push_str(name);
        let symbol = Symbol(u32::try_from(self.names.len()).expect("too many interned symbols"));
        self.names.push((offset, len));
        self.unquoted.push(AtomicU8::new(UNCLASSIFIED));
        self.insert(symbol, hash);
        if let Some(key) = short {
            self.short_cache[short_cache_index(key)] = Some((key, symbol));
        }
        if let Some(slot) = slot {
            self.set_slot_symbol(slot, symbol);
        }
        symbol
    }

    /// The handle of `name`, if it was interned.
    pub fn get(&self, name: &str) -> Option<Symbol> {
        if self.buckets.is_empty() {
            return None;
        }
        self.find(name, hash_name(name))
    }

    /// Ensures every slot below `count` has a symbol, in one batch.
    pub fn ensure_slots(&mut self, count: usize) {
        if count <= self.slot_symbols.len()
            && self.slot_symbols[..count].iter().all(Option::is_some)
        {
            return;
        }
        let missing = self.slot_symbols[..count.min(self.slot_symbols.len())]
            .iter()
            .filter(|slot| slot.is_none())
            .count()
            + count.saturating_sub(self.slot_symbols.len());
        self.reserve(missing);
        self.storage.reserve(missing.saturating_mul(8));
        self.slot_symbols.resize(count, None);
        for slot in 0..count {
            if self.slot_symbols[slot].is_none() {
                // `intern` files a slot name at or above the dense limit in
                // `large_slot_symbols`: reuse it, or the text gets two symbols.
                let symbol = match self.large_slot_symbols.get(&(slot as u32)) {
                    Some(&symbol) => symbol,
                    None => self.push_slot(slot as u32),
                };
                self.slot_symbols[slot] = Some(symbol);
            }
        }
    }

    /// requires: self.storage.len() <= u32::MAX as usize - 11
    /// requires: self.names.len() < u32::MAX as usize
    fn push_slot(&mut self, slot: u32) -> Symbol {
        let mut buf = [0u8; 16];
        let mut pos = LOCAL_SLOT_PREFIX.encode_utf8(&mut buf).len();
        let mut digits = [0u8; 10];
        let mut count = 0;
        let mut value = slot;
        loop {
            digits[count] = b'0' + (value % 10) as u8;
            count += 1;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        for index in (0..count).rev() {
            buf[pos] = digits[index];
            pos += 1;
        }
        let name = std::str::from_utf8(&buf[..pos]).expect("slot name is ASCII");
        self.ensure_capacity();
        let hash = hash_name(name);
        let offset = u32::try_from(self.storage.len()).expect("symbol storage exceeds 4 GiB");
        let len = u32::try_from(name.len()).expect("symbol exceeds 4 GiB");
        self.storage.push_str(name);
        let symbol = Symbol(u32::try_from(self.names.len()).expect("too many interned symbols"));
        self.names.push((offset, len));
        self.unquoted.push(AtomicU8::new(UNCLASSIFIED));
        self.insert(symbol, hash);
        symbol
    }

    /// Interns the synthetic name for local `slot`, which renumbering assigns
    /// in increasing order and never needs to look up by text.
    ///
    /// # Panics
    ///
    /// Panics where [`Interner::intern`] does.
    ///
    /// requires: self.storage.len() <= u32::MAX as usize - 11
    /// requires: self.names.len() < u32::MAX as usize
    pub fn intern_slot(&mut self, slot: u32) -> Symbol {
        if let Some(Some(symbol)) = self.slot_symbols.get(slot as usize) {
            return *symbol;
        }
        if let Some(&symbol) = self.large_slot_symbols.get(&slot) {
            return symbol;
        }
        let symbol = self.push_slot(slot);
        self.set_slot_symbol(slot, symbol);
        symbol
    }

    fn set_slot_symbol(&mut self, slot: u32, symbol: Symbol) {
        if slot >= SLOT_SYMBOL_DENSE_LIMIT {
            self.large_slot_symbols.insert(slot, symbol);
            return;
        }
        let slot = slot as usize;
        if self.slot_symbols.len() <= slot {
            self.slot_symbols.resize(slot + 1, None);
        }
        self.slot_symbols[slot] = Some(symbol);
    }

    /// Returns whether the symbol prints without quotes, classifying lazily.
    #[inline]
    pub fn is_unquoted(&self, symbol: Symbol) -> bool {
        let state = &self.unquoted[symbol.0 as usize];
        match state.load(Ordering::Relaxed) {
            UNQUOTED => true,
            QUOTED => false,
            _ => {
                let unquoted = is_unquoted_name(self.resolve(symbol));
                state.store(if unquoted { UNQUOTED } else { QUOTED }, Ordering::Relaxed);
                unquoted
            }
        }
    }

    /// Resolves a handle back to its string.
    #[inline]
    pub fn resolve(&self, symbol: Symbol) -> &str {
        let (offset, len) = self.names[symbol.0 as usize];
        let offset = offset as usize;
        &self.storage[offset..offset + len as usize]
    }

    /// Resolves a handle into a shared string allocation.
    ///
    /// The allocation is created on the first lookup and reused afterwards.
    pub fn resolve_shared(&self, symbol: Symbol) -> Arc<str> {
        // A foreign symbol panics below before anything is added, so the table
        // is whole even where the lock is poisoned.
        let mut shared = self.shared.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(existing) = shared.get(&symbol) {
            return Arc::clone(existing);
        }
        let value: Arc<str> = Arc::from(self.resolve(symbol));
        shared.insert(symbol, Arc::clone(&value));
        value
    }

    /// Returns the number of distinct strings.
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// Returns true when nothing has been interned.
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// Removes every string. Existing handles become invalid.
    pub fn clear(&mut self) {
        self.storage.clear();
        self.names.clear();
        self.buckets.clear();
        self.shared
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .clear_for_reuse();
        self.short_cache = [None; SHORT_CACHE_LEN];
        self.slot_symbols.clear();
        self.large_slot_symbols.clear_for_reuse();
        self.unquoted.clear();
    }

    /// Grows the bucket array once for `additional` names, instead of
    /// rehashing at every doubling while they are interned one by one.
    ///
    /// There are no more names than handles, so there is no use in more room
    /// than for that many.
    ///
    /// invariant: 64 <= capacity && self.buckets.len() <= capacity && capacity <= 1 << 34
    /// variant: (1 << 34) - capacity
    pub fn reserve(&mut self, additional: usize) {
        let needed = self.names.len().saturating_add(additional);
        let needed = needed.min(u32::MAX as usize);
        let mut capacity = self.buckets.len().max(64);
        while (capacity * 3) / 4 < needed {
            capacity *= 2;
        }
        if capacity > self.buckets.len() {
            self.rehash(capacity);
        }
    }

    fn ensure_capacity(&mut self) {
        if self.buckets.is_empty() {
            self.buckets.resize(64, 0);
        } else if (self.names.len() + 1) * 4 >= self.buckets.len() * 3 {
            self.rehash(self.buckets.len() * 2);
        }
    }

    /// More than `1 << 34` buckets are never asked for: that is what doubling
    /// gives for as many names as there are handles.
    ///
    /// requires: self.names.len() < capacity && capacity <= 1 << 34
    /// invariant: self.buckets.len() == capacity
    /// invariant: (0..self.buckets.len()).all(|i| self.buckets[i] as usize <= self.names.len())
    fn rehash(&mut self, capacity: usize) {
        self.buckets.clear();
        self.buckets.resize(capacity, 0);
        for index in 0..self.names.len() {
            let symbol = Symbol(index as u32);
            let hash = hash_name(self.resolve(symbol));
            self.insert(symbol, hash);
        }
    }

    /// requires: !self.buckets.is_empty()
    /// invariant: index < self.buckets.len()
    #[inline]
    fn find(&self, name: &str, hash: u64) -> Option<Symbol> {
        let mask = self.buckets.len() - 1;
        let mut index = hash as usize & mask;
        loop {
            let slot = self.buckets[index];
            if slot == 0 {
                return None;
            }
            let symbol = Symbol(slot - 1);
            if self.resolve(symbol) == name {
                return Some(symbol);
            }
            index = (index + 1) & mask;
        }
    }

    /// requires: !self.buckets.is_empty()
    /// requires: symbol.0 as usize < self.names.len() && symbol.0 < u32::MAX
    /// invariant: index < self.buckets.len()
    #[inline]
    fn insert(&mut self, symbol: Symbol, hash: u64) {
        let mask = self.buckets.len() - 1;
        let mut index = hash as usize & mask;
        while self.buckets[index] != 0 {
            index = (index + 1) & mask;
        }
        self.buckets[index] = symbol.0 + 1;
    }
}

impl fmt::Debug for Interner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.names.iter().map(|&(offset, len)| {
                let offset = offset as usize;
                &self.storage[offset..offset + len as usize]
            }))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_names() {
        let mut interner = Interner::new();
        let a = interner.intern("add");
        let b = interner.intern("sub");
        let c = interner.intern("add");
        assert_eq!(a, c);
        assert_ne!(a, b);
        assert_eq!(interner.len(), 2);
        assert_eq!(interner.resolve(a), "add");
        assert_eq!(interner.resolve(b), "sub");
    }

    #[test]
    fn a_foreign_symbol_does_not_spoil_the_shared_names() {
        let mut interner = Interner::new();
        let symbol = interner.intern("add");
        let shared = interner.resolve_shared(symbol);
        std::thread::scope(|scope| {
            let foreign = scope.spawn(|| interner.resolve_shared(Symbol::from_raw(7)));
            assert!(foreign.join().is_err());
        });
        assert!(interner.shared.is_poisoned());
        assert!(Arc::ptr_eq(&shared, &interner.resolve_shared(symbol)));
        interner.clear();
        assert!(interner.is_empty());
    }

    #[test]
    fn only_canonical_decimal_names_are_slots() {
        let mut interner = Interner::new();
        for name in ["\u{1}+0", "\u{1}00", "\u{1}01"] {
            let symbol = interner.intern(name);
            assert!(
                interner
                    .slot_symbols
                    .iter()
                    .all(|slot| *slot != Some(symbol)),
                "{name:?} entered the dense slot cache"
            );
            assert!(
                interner
                    .large_slot_symbols
                    .values()
                    .all(|cached| *cached != symbol),
                "{name:?} entered the sparse slot cache"
            );
        }
        let zero = interner.intern("\u{1}0");
        assert_eq!(interner.slot_symbols.first(), Some(&Some(zero)));
    }

    #[test]
    fn clear_invalidates_contents() {
        let mut interner = Interner::new();
        interner.intern("x");
        interner.clear();
        assert!(interner.is_empty());
    }

    #[test]
    fn shared_lookup_reuses_allocation() {
        let mut interner = Interner::new();
        let symbol = interner.intern("shared");
        let first = interner.resolve_shared(symbol);
        let second = interner.resolve_shared(symbol);
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn shared_names_are_stored_lazily() {
        let mut interner = Interner::new();
        let symbol = interner.intern("lazy");
        assert!(interner.shared.lock().expect("lock").is_empty());
        let _ = interner.resolve_shared(symbol);
        assert_eq!(interner.shared.lock().expect("lock").len(), 1);
    }
    #[test]
    fn high_slots_do_not_grow_the_dense_table() {
        let mut interner = Interner::new();
        let slot = u32::MAX;
        let symbol = interner.intern_slot(slot);
        assert_eq!(
            interner.resolve(symbol),
            format!("{}{slot}", LOCAL_SLOT_PREFIX)
        );
        assert!(interner.slot_symbols.is_empty());
        assert_eq!(interner.large_slot_symbols.len(), 1);

        let text = format!("{}{}", LOCAL_SLOT_PREFIX, u32::MAX - 1);
        let interned = interner.intern(&text);
        assert_eq!(interner.resolve(interned), text);
        assert!(interner.slot_symbols.is_empty());
    }

    #[test]
    fn grows_across_rehashes() {
        let mut interner = Interner::new();
        for index in 0..1000 {
            let name = format!("name{index}");
            assert_eq!(interner.intern(&name), interner.intern(&name));
        }
        for index in 0..1000 {
            assert_eq!(
                interner.resolve(Symbol(index)).to_string(),
                format!("name{index}")
            );
        }
    }

    #[test]
    fn ensure_slots_reuses_a_large_slot_interned_by_name() {
        let mut interner = Interner::new();
        let large = SLOT_SYMBOL_DENSE_LIMIT + 4;
        let by_name = interner.intern(&format!("\u{1}{large}"));
        let before = interner.len();
        interner.ensure_slots(large as usize + 1);
        assert_eq!(interner.intern_slot(large), by_name);
        // One symbol per slot below the count, the large one included.
        assert_eq!(interner.len(), before + large as usize);
    }
}
