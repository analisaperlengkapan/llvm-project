//! Intrinsic names and attributes, over the tables of `intrinsic_attrs.rs`.

use crate::intrinsic_attrs::{ARG_ATTRS, ARG_LISTS, ATTR_ORDER, FN_ATTRS};
use crate::intrinsic_types::Intrinsic;

/// A sorted table of names stored as one byte string and the end offset of
/// each name. A `&[&str]` table keeps a pointer per name, and in a
/// position-independent binary every pointer is a relocation that the
/// loader writes at each start: the 16,000 intrinsic names alone kept
/// 0.9 MB of `.rela.dyn` and `.data.rel.ro` resident before any input was
/// read. C++ keeps intrinsic names in one string table for the same reason.
/// [`name_table!`] builds one; a test checks that each is sorted.
pub(crate) struct NameTable {
    pub(crate) bytes: &'static [u8],
    /// Where each name starts, then where the last one ends.
    pub(crate) offsets: &'static [u32],
}

/// Builds a [`NameTable`] from sorted string literals. `concat!` joins
/// them while the macro expands, so the const evaluator only adds up
/// lengths: copying the bytes in a `const fn` took it seconds.
macro_rules! name_table {
    ($($name:literal),* $(,)?) => {
        $crate::intrinsics::NameTable {
            bytes: concat!($($name),*).as_bytes(),
            offsets: &{
            const LENGTHS: &[usize] = &[$($name.len()),*];
            let mut offsets = [0u32; LENGTHS.len() + 1];
            let mut end = 0;
            let mut index = 0;
            while index < LENGTHS.len() {
                end += LENGTHS[index];
                assert!(end <= u32::MAX as usize, "name table too large");
                offsets[index + 1] = end as u32;
                index += 1;
            }
            offsets
        }}
    };
}
pub(crate) use name_table;

impl NameTable {
    pub(crate) fn len(&self) -> usize {
        self.offsets.len().saturating_sub(1)
    }

    pub(crate) fn name(&self, index: usize) -> &'static [u8] {
        match self.offsets.get(index..index + 2) {
            Some(&[start, end]) => self
                .bytes
                .get(start as usize..end as usize)
                .unwrap_or_default(),
            _ => &[],
        }
    }

    /// The index of `name`, by binary search.
    #[cfg(test)]
    pub(crate) fn find(&self, name: &str) -> Option<usize> {
        let name = name.as_bytes();
        let (mut low, mut high) = (0, self.len());
        while low < high {
            let middle = low + (high - low) / 2;
            match self.name(middle).cmp(name) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Greater => high = middle,
                std::cmp::Ordering::Equal => return Some(middle),
            }
        }
        None
    }
}

const TARGET_PREFIXES: &[&str] = &[
    "aarch64",
    "amdgcn",
    "arm",
    "avr",
    "bpf",
    "dx",
    "hexagon",
    "loongarch",
    "mips",
    "nvvm",
    "ppc",
    "r600",
    "riscv",
    "s390",
    "spv",
    "ve",
    "wasm",
    "x86",
    "xcore",
];

/// Whether LLVM has, or may once have had, an intrinsic of this name. All
/// names with a target prefix pass: LLVM upgrades old ones, and not all of
/// those upgrades are ported.
pub fn is_known_intrinsic(name: &str) -> bool {
    // Removed X86 intrinsics that LLVM now prints as unknown.
    if name.starts_with("llvm.x86.ssse3.palign.r")
        || name.starts_with("llvm.aarch64.sve.tuple.create1")
    {
        return false;
    }
    let Some(rest) = name.strip_prefix("llvm.") else {
        return false;
    };
    let target = rest.split('.').next().unwrap_or_default();
    TARGET_PREFIXES.binary_search(&target).is_ok()
        || Intrinsic::lookup(name).is_some()
        || crate::intrinsic_legacy::is_upgraded_name(name)
}

/// Attributes LLVM assigns to an intrinsic declaration.
pub(crate) struct IntrinsicAttrs {
    pub fn_attrs: &'static str,
    pub args: &'static [(u8, u16)],
}

/// The attributes of an intrinsic's declaration.
pub(crate) fn attributes_of(intrinsic: Intrinsic) -> IntrinsicAttrs {
    let (function, arguments) = intrinsic.attribute_sets();
    IntrinsicAttrs {
        fn_attrs: FN_ATTRS[function as usize],
        args: ARG_LISTS[arguments as usize],
    }
}

/// Returns the text of an entry in an intrinsic argument attribute list.
pub(crate) fn arg_attr_text(index: u16) -> &'static str {
    ARG_ATTRS[index as usize]
}

/// Returns the canonical order rank for an attribute name.
pub(crate) fn attr_rank(name: &str) -> u16 {
    ATTR_ORDER
        .iter()
        .find_map(|(text, rank)| (*text == name).then_some(*rank))
        .unwrap_or(u16::MAX)
}

#[cfg(test)]
mod tests {
    use super::NameTable;
    use crate::intrinsic_attrs::{INTRINSIC_INFO, INTRINSIC_NAMES};

    /// Binary search needs each table strictly sorted, in `str` order.
    fn check_table(table: &NameTable) {
        assert!(table.len() > 0);
        for index in 0..table.len() {
            let name = std::str::from_utf8(table.name(index)).expect("ASCII name");
            assert!(name.starts_with("llvm."), "{name}");
            if index > 0 {
                assert!(table.name(index - 1) < table.name(index), "{name}");
            }
            assert_eq!(table.find(name), Some(index), "{name}");
        }
        assert_eq!(table.offsets.first().copied(), Some(0));
        assert_eq!(
            table.offsets.last().copied(),
            Some(table.bytes.len() as u32)
        );
        assert_eq!(table.find("llvm."), None);
        assert_eq!(table.find("llvm.zzz"), None);
        assert_eq!(table.find(""), None);
    }

    #[test]
    fn name_tables_are_sorted_and_complete() {
        check_table(&INTRINSIC_NAMES);
        assert_eq!(INTRINSIC_INFO.len(), INTRINSIC_NAMES.len());
        assert!(INTRINSIC_NAMES.find("llvm.abs").is_some());
        assert!(INTRINSIC_NAMES.find("llvm.xray.typedevent").is_some());
    }
}
