//! ThinLTO module summary read from bitcode.

use llvm_rust_support::{FastHashMap, Symbol};

use crate::linkage::{Linkage, Visibility};
use crate::names::encode_name_bytes;

/// One module summary index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleSummary {
    /// Module path table. Per-module indexes have one entry with an empty
    /// path; combined indexes carry the paths and hashes from the module
    /// string table.
    pub modules: Vec<SummaryModule>,
    pub flags: u64,
    pub block_count: u64,
    pub entries: Vec<GlobalSummary>,
    /// One for each name. A name may hold any byte, which
    /// [`crate::names::decode_name_bytes`] makes a character.
    pub type_ids: Vec<TypeIdSummary>,
    /// One for each name.
    pub type_id_vtables: Vec<TypeIdCompatibleVtable>,
    pub combined: bool,
}

impl ModuleSummary {
    /// The per-module reader creates one path slot that the driver fills in
    /// with the input filename, matching llvm-dis.
    pub fn set_single_module_path(&mut self, path: &str) {
        if self.combined {
            return;
        }
        if self.modules.is_empty() {
            self.modules.push(SummaryModule::default());
        }
        self.modules[0].path = path.to_string();
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SummaryModule {
    pub path: String,
    pub hash: [u32; 5],
}

/// One global value, with every summary attached to its GUID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobalSummary {
    pub guid: u64,
    pub name: Option<Symbol>,
    pub summaries: Vec<ValueSummary>,
}

/// One summary attached to a global value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValueSummary {
    pub module: u32,
    pub flags: SummaryFlags,
    pub kind: SummaryKind,
    pub refs: Vec<SummaryRef>,
    pub func_flags: u64,
    pub calls: Vec<SummaryCall>,
    pub type_tests: Vec<u64>,
    pub type_test_assume_vcalls: Vec<(u64, u64)>,
    pub type_checked_load_vcalls: Vec<(u64, u64)>,
    pub type_test_assume_const_vcalls: Vec<(u64, u64, Vec<u64>)>,
    pub type_checked_load_const_vcalls: Vec<(u64, u64, Vec<u64>)>,
    pub allocs: Vec<AllocInfo>,
    pub callsites: Vec<CallsiteInfo>,
}

impl ValueSummary {
    /// The values that a per-module summary refers to, by GUID.
    pub fn value_guids(&self) -> impl Iterator<Item = u64> + '_ {
        let (vtable_funcs, aliasee) = match &self.kind {
            SummaryKind::Function { .. } => (&[][..], None),
            SummaryKind::Variable { vtable_funcs, .. } => (&vtable_funcs[..], None),
            SummaryKind::Alias { aliasee } => (&[][..], *aliasee),
        };
        let calls = self.calls.iter().map(|call| call.guid);
        calls
            .chain(self.refs.iter().map(|to| to.guid))
            .chain(vtable_funcs.iter().map(|&(guid, _)| guid))
            .chain(aliasee)
    }

    /// The types that the summary names, by GUID.
    pub fn type_guids(&self) -> impl Iterator<Item = u64> + '_ {
        let calls = [
            &self.type_test_assume_vcalls,
            &self.type_checked_load_vcalls,
        ];
        let constant_calls = [
            &self.type_test_assume_const_vcalls,
            &self.type_checked_load_const_vcalls,
        ];
        let calls = calls.into_iter().flatten().map(|call| call.0);
        let constant_calls = constant_calls.into_iter().flatten().map(|call| call.0);
        self.type_tests
            .iter()
            .copied()
            .chain(calls)
            .chain(constant_calls)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllocInfo {
    pub versions: Vec<u8>,
    pub mibs: Vec<MibInfo>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MibInfo {
    pub alloc_type: u8,
    pub stack_ids: Vec<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CallsiteInfo {
    pub callee: Option<u64>,
    pub clones: Vec<u64>,
    pub stack_ids: Vec<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SummaryRef {
    pub guid: u64,
    pub kind: RefKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RefKind {
    #[default]
    Normal,
    ReadOnly,
    WriteOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SummaryCall {
    pub guid: u64,
    pub hotness: u8,
    pub tail: bool,
}

/// Type-test summary emitted for whole-program devirtualization.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TypeIdSummary {
    pub guid: u64,
    pub name: String,
    pub kind: u8,
    pub size_m1_bit_width: u64,
    pub align_log2: u64,
    pub size_m1: u64,
    pub bit_mask: u64,
    pub inline_bits: u64,
    pub wpd: Vec<WpdResolution>,
}

/// The GUID of a type, whose name here is one that
/// [`crate::names::decode_name_bytes`] made.
pub fn type_id_guid(name: &str) -> u64 {
    guid(&encode_name_bytes(name))
}

/// Finds the entry of a name among entries that each have a different one, by
/// its GUID, which they hold already.
#[derive(Clone, Debug, Default)]
pub struct TypeNameIndex {
    entries: FastHashMap<u64, usize>,
}

impl TypeNameIndex {
    /// The entry whose name has `guid` and is the one that `is_name` accepts,
    /// or `Err` after `new` was made the entry of that name. Names that share
    /// a GUID take the next free keys.
    pub fn find(
        &mut self,
        guid: u64,
        new: usize,
        is_name: impl Fn(usize) -> bool,
    ) -> core::result::Result<usize, usize> {
        use std::collections::hash_map::Entry;
        let mut key = guid;
        loop {
            match self.entries.entry(key) {
                Entry::Vacant(entry) => {
                    entry.insert(new);
                    return Err(new);
                }
                Entry::Occupied(entry) if is_name(*entry.get()) => return Ok(*entry.get()),
                Entry::Occupied(_) => key = key.wrapping_add(1),
            }
        }
    }
}

impl TypeIdSummary {
    /// Puts the resolutions in the order of C++'s maps: by offset, and by
    /// their arguments. Of two with one key, the last stays.
    pub fn sort_resolutions(&mut self) {
        self.wpd.reverse();
        self.wpd.sort_by_key(|wpd| wpd.offset);
        self.wpd.dedup_by_key(|wpd| wpd.offset);
        self.sort_arguments();
    }

    /// [`Self::sort_resolutions`] for bitcode, where a resolution adds its
    /// arguments to those that an earlier one for its offset has.
    pub fn merge_resolutions(&mut self) {
        self.wpd.sort_by_key(|wpd| wpd.offset);
        self.wpd.dedup_by(|wpd, kept| {
            let same = wpd.offset == kept.offset;
            if same {
                kept.kind = wpd.kind;
                kept.single_impl_name = wpd.single_impl_name.take();
                kept.by_arg.append(&mut wpd.by_arg);
            }
            same
        });
        self.sort_arguments();
    }

    fn sort_arguments(&mut self) {
        for wpd in &mut self.wpd {
            wpd.by_arg.reverse();
            wpd.by_arg.sort_by(|a, b| a.args.cmp(&b.args));
            wpd.by_arg.dedup_by(|a, b| a.args == b.args);
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WpdResolution {
    pub offset: u64,
    pub kind: u8,
    pub single_impl_name: Option<String>,
    pub by_arg: Vec<WpdByArg>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WpdByArg {
    pub args: Vec<u64>,
    pub kind: u8,
    pub info: u64,
    pub byte: u64,
    pub bit: u64,
}

/// A type identifier's compatible-vtable list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TypeIdCompatibleVtable {
    pub guid: u64,
    pub name: String,
    pub entries: Vec<(u64, u64)>,
}

/// Flags shared by every global value summary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SummaryFlags {
    pub linkage: Linkage,
    pub visibility: Visibility,
    pub not_eligible_to_import: bool,
    pub live: bool,
    pub dso_local: bool,
    pub can_auto_hide: bool,
    pub import_type: ImportType,
    pub no_rename_on_promotion: bool,
}

/// Whether a summary describes a definition or a declaration.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImportType {
    #[default]
    Definition,
    Declaration,
}

/// The kind-specific part of a global value summary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SummaryKind {
    Function {
        insts: u64,
    },
    Variable {
        readonly: bool,
        writeonly: bool,
        constant: bool,
        vcall_visibility: u8,
        vtable_funcs: Vec<(u64, u64)>,
    },
    Alias {
        aliasee: Option<u64>,
    },
}

impl SummaryKind {
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Function { .. } => "function",
            Self::Variable { .. } => "variable",
            Self::Alias { .. } => "alias",
        }
    }
}

/// LLVM's GUID for a named global. Local linkage includes the source filename
/// in the hashed identifier.
pub fn global_guid(name: &str, linkage: Linkage, source_filename: Option<&str>) -> u64 {
    let name = name.strip_prefix('\u{1}').unwrap_or(name);
    if matches!(linkage, Linkage::Private | Linkage::Internal) {
        // getGlobalIdentifier: an empty file name is "<unknown>", like none.
        let file = source_filename
            .filter(|file| !file.is_empty())
            .unwrap_or("<unknown>");
        // GlobalIdentifierDelimiter (llvm/IR/GlobalValue.h).
        guid(format!("{file};{name}").as_bytes())
    } else {
        guid(name.as_bytes())
    }
}

impl Linkage {
    /// Linkage spelling used by the summary printer.
    pub const fn summary_name(self) -> &'static str {
        match self {
            Self::External => "external",
            Self::Private => "private",
            Self::Internal => "internal",
            Self::AvailableExternally => "available_externally",
            Self::LinkOnce => "linkonce",
            Self::Weak => "weak",
            Self::Common => "common",
            Self::Appending => "appending",
            Self::ExternWeak => "extern_weak",
            Self::LinkOnceOdr => "linkonce_odr",
            Self::WeakOdr => "weak_odr",
        }
    }

    /// Decodes the four-bit linkage field used in summary records.
    pub const fn from_summary_bits(bits: u64) -> Self {
        match bits {
            0 => Self::External,
            1 => Self::AvailableExternally,
            2 => Self::LinkOnce,
            3 => Self::LinkOnceOdr,
            4 => Self::Weak,
            5 => Self::WeakOdr,
            6 => Self::Appending,
            7 => Self::Internal,
            8 => Self::Private,
            9 => Self::ExternWeak,
            10 => Self::Common,
            _ => Self::External,
        }
    }
}

impl Visibility {
    /// Visibility spelling used by the summary printer.
    pub const fn summary_name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Hidden => "hidden",
            Self::Protected => "protected",
        }
    }

    /// Decodes the two-bit visibility field used in summary records.
    pub const fn from_summary_bits(bits: u64) -> Self {
        match bits {
            1 => Self::Hidden,
            2 => Self::Protected,
            _ => Self::Default,
        }
    }
}

impl ImportType {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Definition => "definition",
            Self::Declaration => "declaration",
        }
    }
}

/// Returns the LLVM global-value GUID: the low 64 bits of the MD5 digest.
pub fn guid(name: &[u8]) -> u64 {
    let digest = md5(name);
    u64::from_le_bytes(digest[..8].try_into().expect("eight-byte slice"))
}

fn md5(input: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    fn compress(state: &mut [u32; 4], chunk: &[u8], s: &[u32; 64], k: &[u32; 64]) {
        let mut words = [0u32; 16];
        for (word, bytes) in words.iter_mut().zip(chunk.as_chunks::<4>().0) {
            *word = u32::from_le_bytes(*bytes);
        }
        let [mut a, mut b, mut c, mut d] = *state;
        for index in 0..64 {
            let (f, g) = match index {
                0..=15 => ((b & c) | (!b & d), index),
                16..=31 => ((d & b) | (!d & c), (5 * index + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * index + 5) % 16),
                _ => (c ^ (b | !d), (7 * index) % 16),
            };
            let next = a
                .wrapping_add(f)
                .wrapping_add(k[index])
                .wrapping_add(words[g])
                .rotate_left(s[index])
                .wrapping_add(b);
            a = d;
            d = c;
            c = b;
            b = next;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }

    let mut state = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut offset = 0;
    while offset + 64 <= input.len() {
        compress(&mut state, &input[offset..offset + 64], &S, &K);
        offset += 64;
    }
    let remainder = &input[offset..];
    let mut tail = [0u8; 128];
    tail[..remainder.len()].copy_from_slice(remainder);
    tail[remainder.len()] = 0x80;
    let padded_len = if remainder.len() < 56 { 64 } else { 128 };
    tail[padded_len - 8..padded_len].copy_from_slice(&bit_len.to_le_bytes());
    for chunk in tail[..padded_len].as_chunks::<64>().0 {
        compress(&mut state, chunk, &S, &K);
    }

    let mut digest = [0u8; 16];
    for (bytes, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        bytes.copy_from_slice(&word.to_le_bytes());
    }
    digest
}

#[cfg(test)]
mod tests {
    use super::{global_guid, guid, md5};
    use crate::linkage::Linkage;

    #[test]
    fn md5_matches_reference_vectors() {
        assert_eq!(
            md5(b""),
            [
                0xd4, 0x1d, 0x8c, 0xd9, 0x8f, 0x00, 0xb2, 0x04, 0xe9, 0x80, 0x09, 0x98, 0xec, 0xf8,
                0x42, 0x7e
            ]
        );
        assert_eq!(
            md5(b"abc"),
            [
                0x90, 0x01, 0x50, 0x98, 0x3c, 0xd2, 0x4f, 0xb0, 0xd6, 0x96, 0x3f, 0x7d, 0x28, 0xe1,
                0x7f, 0x72
            ]
        );
    }

    #[test]
    fn local_guids_use_the_llvm_delimiter() {
        // llvm/test/Bitcode/legacy-guid-upgrade.ll: `@h` is internal in
        // "legacy-guid.ll", so its identifier is "legacy-guid.ll;h".
        assert_eq!(
            global_guid("h", Linkage::Internal, Some("legacy-guid.ll")) as i64,
            3784812239522636055
        );
        assert_eq!(
            global_guid("\u{1}foo", Linkage::External, Some("x.c")),
            guid(b"foo")
        );
        for file in [None, Some("")] {
            assert_eq!(
                global_guid("helper", Linkage::Internal, file),
                guid(b"<unknown>;helper")
            );
        }
    }

    #[test]
    fn guids_match_llvm() {
        assert_eq!(guid(b"foo"), 6699318081062747564);
        assert_eq!(guid(b"bar"), 16434608426314478903);
        assert_eq!(guid(b"baz"), 7546896869197086323);
    }
}
