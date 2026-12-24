//! The IR module: types, globals, functions, and constants.

use llvm_rust_support::{ClearForReuse, FastHashSet};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, OnceLock, RwLock};

use llvm_rust_support::{Arena, Error, FastHashMap, Idx, Interner, Result, Symbol};

use crate::constant::{ConstExpr, ConstId, ConstKind, Constant, ConstantPool};
use crate::debug::{DebugKind, DebugNode};
use crate::function::{BlockId, FuncId, Function, LOCAL_SLOT_PREFIX, LocalId};
use crate::inst::{
    BinOp, CastOp, FastMath, FcmpPred, GepIndex, IcmpPred, InstId, InstKind, Instruction, IntFlags,
    MetadataAttachment,
};
use crate::linkage::{Linkage, Visibility};
use crate::summary::ModuleSummary;
use crate::ty::{FloatKind, INVALID_TYPE, Type, TypeId, TypeTable, write_u64};
use crate::value::{Operand, OperandKind};

/// Handle to a global variable.
pub type GlobalId = Idx<Global>;

/// The kind of a module-level global value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GlobalKind {
    #[default]
    Variable,
    Alias,
    IFunc,
}

impl GlobalKind {
    pub const fn is_alias(self) -> bool {
        matches!(self, Self::Alias | Self::IFunc)
    }
}

/// Windows DLL storage class for a global value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DllStorageClass {
    #[default]
    None,
    Import,
    Export,
}

/// Canonicalizes legacy Objective-C category list section names.
///
/// Older frontends emitted `__DATA,__objc_catlist,...` without spaces. LLVM
/// trims each comma-separated component so that equivalent sections compare
/// equal.
pub fn canonicalize_section_name(section: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    if !section.starts_with("__DATA, __objc_catlist") {
        return Cow::Borrowed(section);
    }
    let mut canonical = String::with_capacity(section.len());
    for (index, component) in section.split(',').enumerate() {
        if index > 0 {
            canonical.push(',');
        }
        canonical.push_str(component.trim());
    }
    Cow::Owned(canonical)
}

impl DllStorageClass {
    pub const fn as_str(self) -> Option<&'static str> {
        Some(match self {
            Self::None => return None,
            Self::Import => "dllimport",
            Self::Export => "dllexport",
        })
    }

    pub const fn bitcode_code(self) -> u64 {
        match self {
            Self::None => 0,
            Self::Import => 1,
            Self::Export => 2,
        }
    }

    pub const fn from_bitcode(code: u64) -> Self {
        match code {
            1 => Self::Import,
            2 => Self::Export,
            _ => Self::None,
        }
    }
}

/// A global variable, alias, or ifunc definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Global {
    pub name: Symbol,
    pub kind: GlobalKind,
    /// Value type. For aliases and ifuncs this is the aliased value type, not
    /// the pointer type stored in `init`.
    pub ty: TypeId,
    /// Initializer for a variable, or the aliasee/resolver for an alias/ifunc.
    pub init: Option<ConstId>,
    pub linkage: Linkage,
    pub visibility: Visibility,
    pub dll_storage: DllStorageClass,
    pub is_const: bool,
    pub tls_model: ThreadLocal,
    pub unnamed_addr: bool,
    pub local_unnamed_addr: bool,
    pub dso_local: bool,
    pub externally_initialized: bool,
    pub addrspace: u32,
    pub align: Option<u64>,
    pub section: Option<Arc<str>>,
    pub partition: Option<Arc<str>>,
    pub code_model: CodeModel,
    pub no_sanitize_address: bool,
    pub no_sanitize_hwaddress: bool,
    pub sanitize_memtag: bool,
    pub sanitize_address_dyninit: bool,
    pub comdat: Option<Symbol>,
    pub attr_group: Option<u32>,
    pub metadata: Option<Box<Vec<MetadataAttachment>>>,
}

/// LLVM global-variable code model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CodeModel {
    #[default]
    None,
    Tiny,
    Small,
    Kernel,
    Medium,
    Large,
}

impl CodeModel {
    pub const fn as_str(self) -> Option<&'static str> {
        Some(match self {
            Self::None => return None,
            Self::Tiny => "tiny",
            Self::Small => "small",
            Self::Kernel => "kernel",
            Self::Medium => "medium",
            Self::Large => "large",
        })
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "tiny" => Self::Tiny,
            "small" => Self::Small,
            "kernel" => Self::Kernel,
            "medium" => Self::Medium,
            "large" => Self::Large,
            _ => return None,
        })
    }

    pub const fn bitcode_code(self) -> u64 {
        match self {
            Self::None => 0,
            Self::Tiny => 1,
            Self::Small => 2,
            Self::Kernel => 3,
            Self::Medium => 4,
            Self::Large => 5,
        }
    }

    pub const fn from_bitcode(code: u64) -> Option<Self> {
        Some(match code {
            0 => Self::None,
            1 => Self::Tiny,
            2 => Self::Small,
            3 => Self::Kernel,
            4 => Self::Medium,
            5 => Self::Large,
            _ => return None,
        })
    }
}

/// Bit for `no_sanitize_address` in the bitcode global sanitizer mask.
pub const GLOBAL_SANITIZE_NO_ADDRESS: u8 = 1;
/// Bit for `no_sanitize_hwaddress`.
pub const GLOBAL_SANITIZE_NO_HWADDRESS: u8 = 2;
/// Bit for `sanitize_memtag`.
pub const GLOBAL_SANITIZE_MEMTAG: u8 = 4;
/// Bit for `sanitize_address_dyninit`.
pub const GLOBAL_SANITIZE_ADDRESS_DYNINIT: u8 = 8;
/// All legacy global sanitizer bits.
pub const GLOBAL_SANITIZE_ALL: u8 = GLOBAL_SANITIZE_NO_ADDRESS
    | GLOBAL_SANITIZE_NO_HWADDRESS
    | GLOBAL_SANITIZE_MEMTAG
    | GLOBAL_SANITIZE_ADDRESS_DYNINIT;

impl Global {
    /// Packs the global sanitizer flags into LLVM's bitcode mask.
    pub const fn sanitizer_mask(&self) -> u8 {
        (if self.no_sanitize_address {
            GLOBAL_SANITIZE_NO_ADDRESS
        } else {
            0
        }) | (if self.no_sanitize_hwaddress {
            GLOBAL_SANITIZE_NO_HWADDRESS
        } else {
            0
        }) | (if self.sanitize_memtag {
            GLOBAL_SANITIZE_MEMTAG
        } else {
            0
        }) | (if self.sanitize_address_dyninit {
            GLOBAL_SANITIZE_ADDRESS_DYNINIT
        } else {
            0
        })
    }
}

impl Global {
    /// Returns metadata attachments on this global object.
    #[inline]
    pub fn metadata(&self) -> &[MetadataAttachment] {
        self.metadata.as_deref().map(Vec::as_slice).unwrap_or(&[])
    }

    /// Replaces metadata attachments on this global object.
    #[inline]
    pub fn set_metadata(&mut self, attachments: Vec<MetadataAttachment>) {
        self.metadata = (!attachments.is_empty()).then(|| Box::new(attachments));
    }

    /// Appends a metadata attachment, keeping any earlier one of the same
    /// kind, as `GlobalObject::addMetadata` does.
    pub fn push_metadata(&mut self, attachment: MetadataAttachment) {
        self.metadata
            .get_or_insert_with(Default::default)
            .push(attachment);
    }
}

/// COMDAT selection kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ComdatSelection {
    #[default]
    Any,
    ExactMatch,
    Largest,
    NoDeduplicate,
    SameSize,
}

impl ComdatSelection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::ExactMatch => "exactmatch",
            Self::Largest => "largest",
            Self::NoDeduplicate => "nodeduplicate",
            Self::SameSize => "samesize",
        }
    }

    pub const fn bitcode_code(self) -> u64 {
        match self {
            Self::Any => 1,
            Self::ExactMatch => 2,
            Self::Largest => 3,
            Self::NoDeduplicate => 4,
            Self::SameSize => 5,
        }
    }

    pub const fn from_bitcode(code: u64) -> Option<Self> {
        Some(match code {
            1 => Self::Any,
            2 => Self::ExactMatch,
            3 => Self::Largest,
            4 => Self::NoDeduplicate,
            5 => Self::SameSize,
            _ => return None,
        })
    }
}

/// One `$name = comdat <kind>` declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comdat {
    pub name: Symbol,
    pub selection: ComdatSelection,
}

/// Handle to one module-level metadata entry.
pub type MetadataId = Idx<Metadata>;

/// One operand of a metadata node.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MetadataOperand {
    Null,
    /// A string, typed value, or nested node printed in place.
    Inline(MetadataId),
    /// A numbered metadata node printed as `!N`.
    Node(MetadataId),
}

/// One module-level metadata entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Metadata {
    /// Forward reference slot filled while parsing or reading.
    Placeholder,
    /// A metadata string, spelled `!"..."`.
    String(Arc<[u8]>),
    /// A typed constant wrapped as metadata, spelled `i32 3`.
    Value { ty: TypeId, value: ConstId },
    /// A function-local value wrapped as metadata, spelled `i32 %x`.
    LocalValue {
        function: FuncId,
        ty: TypeId,
        local: LocalId,
    },
    /// A generic metadata node, spelled `!{...}`.
    Node {
        distinct: bool,
        operands: Vec<MetadataOperand>,
    },
    /// A specialized debug-info node, spelled `!DIFile(...)` and friends.
    Debug(Box<crate::debug::DebugNode>),
    /// A `!DILocation(...)`, kept inline: it is the most common debug node.
    Location {
        distinct: bool,
        location: crate::debug::DebugLocation,
    },
}

/// What [`Module::upgrade_debug_info`] did, for the tool to report as C++
/// does.
#[derive(Debug)]
pub enum DebugInfoUpgrade {
    /// The module declares debug info version 3 and verifies: verifying it
    /// again would find nothing.
    Verified,
    /// No debug info to strip, and no version 3 to verify.
    Unchanged,
    /// Version 3, and a check other than a debug-info one failed: C++
    /// prints the errors and aborts ("Broken module found").
    Broken(Vec<crate::verify::VerifyError>),
    /// Version 3 with invalid debug info: the errors C++ prints before
    /// "ignoring invalid debug info", and the debug info was stripped.
    InvalidDebugInfo(Vec<crate::verify::VerifyError>),
    /// Another version (0 if none): the debug info was stripped, and C++
    /// warns "ignoring debug info with an invalid version".
    InvalidVersion(u32),
}

/// Whether two debug entries are equal apart from distinctness: what LLVM
/// compares when it uniques a specialized `MDNode`.
fn same_debug_content(a: &Metadata, b: &Metadata) -> bool {
    match (a, b) {
        (Metadata::Debug(a), Metadata::Debug(b)) => a.kind == b.kind,
        (Metadata::Location { location: a, .. }, Metadata::Location { location: b, .. }) => a == b,
        _ => false,
    }
}

/// Key for the scalar constant cache.
///
/// Aggregates, strings, constant expressions, inline asm, and unresolved
/// block addresses are left
/// un-uniqued; their payloads are large enough that a second copy in the key
/// would cost more than the duplicate they replace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ConstantKey {
    Int(TypeId, u128),
    Float(TypeId, u64),
    Null(TypeId),
    Undef(TypeId),
    Poison(TypeId),
    Zero(TypeId),
    Global(TypeId, GlobalId),
    Function(TypeId, FuncId),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct AggregateKey {
    ty: TypeId,
    elements: Vec<ConstId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum MetadataValueKey {
    Scalar(ConstantKey),
    Aggregate(TypeId, Vec<u32>),
    String(TypeId, Vec<u8>),
    MetadataString(TypeId, Vec<u8>),
    Unsupported(TypeId, ConstId),
}

#[derive(Default)]
struct MetadataValueKeyInterner {
    ids: FastHashMap<MetadataValueKey, u32>,
    next: u32,
}

impl MetadataValueKeyInterner {
    fn intern(&mut self, key: MetadataValueKey) -> u32 {
        if let Some(&id) = self.ids.get(&key) {
            return id;
        }
        let id = self.next;
        self.next += 1;
        self.ids.insert(key, id);
        id
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MetadataOperandKey {
    Null,
    Node(MetadataId),
    Forward(MetadataId),
}

trait MetadataLookup {
    fn lookup(&self, id: MetadataId) -> Option<MetadataId>;
}

impl MetadataLookup for FastHashMap<MetadataId, MetadataId> {
    fn lookup(&self, id: MetadataId) -> Option<MetadataId> {
        self.get(&id).copied()
    }
}

/// When each metadata entry was defined, by id: its definition sequence, or
/// else its first position in `Module::metadata_nodes`.
///
/// Metadata ids are arena indices, so a table indexed by id replaces a hash
/// map at a fraction of its memory, and a lookup needs no hashing.
struct MetadataOrder {
    entries: Vec<u32>,
}

impl MetadataOrder {
    const NONE: u32 = u32::MAX;

    fn new(len: usize, definitions: &FastHashMap<MetadataId, u32>, nodes: &[MetadataId]) -> Self {
        let mut entries = vec![Self::NONE; len];
        for (&id, &sequence) in definitions {
            entries[id.index()] = sequence;
        }
        for (index, id) in nodes.iter().enumerate() {
            let slot = &mut entries[id.index()];
            if *slot == Self::NONE {
                *slot = index as u32;
            }
        }
        Self { entries }
    }

    fn get(&self, id: MetadataId) -> Option<usize> {
        match self.entries.get(id.index()) {
            Some(&order) if order != Self::NONE => Some(order as usize),
            _ => None,
        }
    }
}

/// Dense metadata redirect table. Metadata ids are arena indices, so a vector
/// is cheaper than hashing every lookup in the uniquing passes.
struct CanonicalMap {
    entries: Vec<Option<MetadataId>>,
}

impl CanonicalMap {
    fn new(len: usize, redirects: FastHashMap<MetadataId, MetadataId>) -> Self {
        let mut entries = vec![None; len];
        for (from, to) in redirects {
            entries[from.index()] = Some(to);
        }
        Self { entries }
    }

    #[inline]
    fn get(&self, id: MetadataId) -> Option<MetadataId> {
        *self.entries.get(id.index())?
    }

    #[inline]
    fn insert(&mut self, id: MetadataId, target: MetadataId) -> Option<MetadataId> {
        self.entries[id.index()].replace(target)
    }

    #[inline]
    fn contains_key(&self, id: MetadataId) -> bool {
        self.get(id).is_some()
    }

    fn all_identity(&self) -> bool {
        self.entries
            .iter()
            .enumerate()
            .all(|(index, target)| target.is_none_or(|target| target.index() == index))
    }

    fn iter(&self) -> impl Iterator<Item = (MetadataId, MetadataId)> + '_ {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(index, &target)| Some((MetadataId::from_raw(index as u32), target?)))
    }
}

impl MetadataLookup for CanonicalMap {
    fn lookup(&self, id: MetadataId) -> Option<MetadataId> {
        self.get(id)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum MetadataNodeKey {
    Empty,
    One(MetadataOperandKey),
    Two(MetadataOperandKey, MetadataOperandKey),
    Many(Vec<MetadataOperandKey>),
}

impl MetadataNodeKey {
    fn new(
        operands: &[MetadataOperand],
        canonical: &CanonicalMap,
        order: &MetadataOrder,
        id: MetadataId,
        metadata: &Arena<Metadata>,
    ) -> Self {
        let current_order = order.get(id).unwrap_or(id.index());
        let operand_key = |operand: &MetadataOperand| match operand {
            MetadataOperand::Null => MetadataOperandKey::Null,
            MetadataOperand::Inline(child) | MetadataOperand::Node(child) => {
                let child = resolved_metadata_id(canonical, *child);
                let scalar = matches!(
                    metadata.try_get(child),
                    Some(Metadata::String(_) | Metadata::Value { .. })
                );
                let child_order = order.get(child).unwrap_or(child.index());
                if !scalar && (child == id || child_order > current_order) {
                    MetadataOperandKey::Forward(child)
                } else {
                    MetadataOperandKey::Node(child)
                }
            }
        };
        match operands {
            [] => Self::Empty,
            [operand] => Self::One(operand_key(operand)),
            [first, second] => Self::Two(operand_key(first), operand_key(second)),
            _ => Self::Many(operands.iter().map(operand_key).collect()),
        }
    }

    fn unresolved(
        operands: &[MetadataOperand],
        order: &MetadataOrder,
        id: MetadataId,
        metadata: &Arena<Metadata>,
    ) -> Self {
        let current_order = order.get(id).unwrap_or(id.index());
        let operand_key = |operand: &MetadataOperand| match operand {
            MetadataOperand::Null => MetadataOperandKey::Null,
            MetadataOperand::Inline(child) | MetadataOperand::Node(child) => {
                let child = *child;
                let scalar = matches!(
                    metadata.try_get(child),
                    Some(Metadata::String(_) | Metadata::Value { .. })
                );
                let child_order = order.get(child).unwrap_or(child.index());
                if !scalar && (child == id || child_order > current_order) {
                    MetadataOperandKey::Forward(child)
                } else {
                    MetadataOperandKey::Node(child)
                }
            }
        };
        match operands {
            [] => Self::Empty,
            [operand] => Self::One(operand_key(operand)),
            [first, second] => Self::Two(operand_key(first), operand_key(second)),
            _ => Self::Many(operands.iter().map(operand_key).collect()),
        }
    }

    fn resolved(operands: &[MetadataOperand], canonical: &CanonicalMap) -> Self {
        let operand_key = |operand: &MetadataOperand| match operand {
            MetadataOperand::Null => MetadataOperandKey::Null,
            MetadataOperand::Inline(child) | MetadataOperand::Node(child) => {
                MetadataOperandKey::Node(resolved_metadata_id(canonical, *child))
            }
        };
        match operands {
            [] => Self::Empty,
            [operand] => Self::One(operand_key(operand)),
            [first, second] => Self::Two(operand_key(first), operand_key(second)),
            _ => Self::Many(operands.iter().map(operand_key).collect()),
        }
    }
}

impl ConstantKey {
    pub(crate) fn new(constant: &Constant) -> Option<Self> {
        let ty = constant.ty;
        Some(match constant.kind {
            ConstKind::Int(value) => Self::Int(ty, value),
            ConstKind::Float(bits) => Self::Float(ty, bits),
            ConstKind::Null => Self::Null(ty),
            ConstKind::Undef => Self::Undef(ty),
            ConstKind::Poison => Self::Poison(ty),
            ConstKind::ZeroInitializer => Self::Zero(ty),
            ConstKind::Global(id) => Self::Global(ty, id),
            ConstKind::Function(id) => Self::Function(ty, id),
            _ => return None,
        })
    }
}

/// Thread-local storage model for a global.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThreadLocal {
    #[default]
    None,
    GeneralDynamic,
    LocalDynamic,
    InitialExec,
    LocalExec,
}

impl ThreadLocal {
    pub const fn is_thread_local(self) -> bool {
        !matches!(self, Self::None)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "",
            Self::GeneralDynamic => "thread_local",
            Self::LocalDynamic => "thread_local(localdynamic)",
            Self::InitialExec => "thread_local(initialexec)",
            Self::LocalExec => "thread_local(localexec)",
        }
    }

    pub const fn bitcode_code(self) -> u64 {
        match self {
            Self::None => 0,
            Self::GeneralDynamic => 1,
            Self::LocalDynamic => 2,
            Self::InitialExec => 3,
            Self::LocalExec => 4,
        }
    }

    pub const fn from_bitcode(code: u64) -> Self {
        match code {
            0 => Self::None,
            2 => Self::LocalDynamic,
            3 => Self::InitialExec,
            4 => Self::LocalExec,
            _ => Self::GeneralDynamic,
        }
    }
}

/// A value whose use-list order is preserved in bitcode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UseListTarget {
    Local(LocalId),
    Const(ConstId),
    Global(GlobalId),
    Function(FuncId),
    Block(BlockId),
}

/// One serialized reference to a function, used to keep use-list orders
/// attached to the same call or initializer across a declaration merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum UseEdge {
    Operand {
        function: FuncId,
        inst: InstId,
        operand: u32,
    },
    Global(GlobalId),
    ConstOperand {
        constant: ConstId,
        operand: u32,
    },
    FunctionPart {
        function: FuncId,
        part: u8,
    },
}

/// One `uselistorder` directive.
#[derive(Clone, Debug)]
pub struct UseListOrder {
    pub function: Option<FuncId>,
    pub target: UseListTarget,
    pub indices: Vec<u32>,
}

/// One `module asm` fragment together with its target properties.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModuleAsm {
    pub text: Vec<u8>,
    pub target_features: Option<String>,
    pub target_cpu: Option<String>,
}

/// One LLVM module.
/// An attribute group's text, split as `parser::split_attribute_body` splits
/// it, with the error the bitcode writer reports for text that does not.
#[derive(Debug)]
struct SplitAttrGroup {
    spans: Box<[(u32, u32)]>,
    error: Option<&'static str>,
}

impl SplitAttrGroup {
    fn new(text: &str) -> Self {
        let mut spans = Vec::new();
        let mut error = None;
        let mut start = 0;
        let mut depth = 0usize;
        let mut in_string = false;
        let mut escaped = false;
        let push = |spans: &mut Vec<(u32, u32)>, from: usize, to: usize| {
            let part = &text[from..to];
            let trimmed = part.trim_start();
            let begin = from + (part.len() - trimmed.len());
            let end = begin + trimmed.trim_end().len();
            if end > begin {
                spans.push((begin as u32, end as u32));
            }
        };
        for (offset, byte) in text.bytes().enumerate() {
            if in_string {
                if escaped {
                    escaped = false;
                } else if byte == b'\\' {
                    escaped = true;
                } else if byte == b'"' {
                    in_string = false;
                }
                continue;
            }
            match byte {
                b'"' => in_string = true,
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => match depth.checked_sub(1) {
                    Some(value) => depth = value,
                    None => error = error.or(Some("unbalanced attribute parentheses")),
                },
                _ if byte.is_ascii_whitespace() && depth == 0 => {
                    push(&mut spans, start, offset);
                    start = offset + 1;
                }
                _ => {}
            }
        }
        push(&mut spans, start, text.len());
        if error.is_none() && (in_string || depth != 0) {
            error = Some("unterminated attribute group");
        }
        Self {
            spans: spans.into_boxed_slice(),
            error,
        }
    }
}

/// The attributes of one attribute group, as slices of its text.
#[derive(Clone, Debug)]
pub struct AttrGroupParts<'a> {
    text: &'a str,
    spans: std::slice::Iter<'a, (u32, u32)>,
}

impl<'a> Iterator for AttrGroupParts<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        let &(start, end) = self.spans.next()?;
        Some(&self.text[start as usize..end as usize])
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.spans.size_hint()
    }
}

impl ExactSizeIterator for AttrGroupParts<'_> {}

/// The module's named metadata in definition order, indexed by name like
/// C++ `Module::NamedMDSymTab`. It reads as a slice; every change goes
/// through a method that keeps the index, so a lookup by name never scans.
/// Checking each new name against every earlier one was quadratic.
#[derive(Debug, Default)]
pub struct NamedMetadataList {
    entries: Vec<(Symbol, Vec<MetadataId>)>,
    index: FastHashMap<Symbol, usize>,
}

impl NamedMetadataList {
    /// The position of the entry named `name`.
    pub fn position_of(&self, name: Symbol) -> Option<usize> {
        self.index.get(&name).copied()
    }

    /// Appends an entry. Returns false, and changes nothing, when an entry
    /// of that name exists.
    pub fn insert(&mut self, name: Symbol, roots: Vec<MetadataId>) -> bool {
        if self.index.contains_key(&name) {
            return false;
        }
        self.index.insert(name, self.entries.len());
        self.entries.push((name, roots));
        true
    }

    /// The roots of the entry at `index`.
    pub fn roots_mut(&mut self, index: usize) -> &mut Vec<MetadataId> {
        &mut self.entries[index].1
    }

    /// The roots of every entry, in order.
    pub fn all_roots_mut(&mut self) -> impl Iterator<Item = &mut Vec<MetadataId>> {
        self.entries.iter_mut().map(|(_, roots)| roots)
    }

    /// Removes the entry at `index`.
    pub fn remove(&mut self, index: usize) -> (Symbol, Vec<MetadataId>) {
        let entry = self.entries.remove(index);
        self.reindex();
        entry
    }

    /// Keeps the entries for which `keep` returns true.
    pub fn retain(&mut self, keep: impl FnMut(&(Symbol, Vec<MetadataId>)) -> bool) {
        self.entries.retain(keep);
        self.reindex();
    }

    fn reindex(&mut self) {
        self.index.clear_for_reuse();
        for (position, (name, _)) in self.entries.iter().enumerate() {
            self.index.insert(*name, position);
        }
    }
}

impl core::ops::Deref for NamedMetadataList {
    type Target = [(Symbol, Vec<MetadataId>)];

    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

impl<'a> IntoIterator for &'a NamedMetadataList {
    type Item = &'a (Symbol, Vec<MetadataId>);
    type IntoIter = core::slice::Iter<'a, (Symbol, Vec<MetadataId>)>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter()
    }
}

/// Names for the blocks and locals that constant-expression expansion adds
/// to one function: `base`, then `base1`, `base2`, ..., the first one not in
/// use. Trying each suffix against every block or local of the function
/// made a phi with N such operands cubic (4,000 took 58 s).
#[derive(Debug)]
struct ExpansionNames {
    function: FuncId,
    blocks: Option<UniqueNames>,
    locals: Option<UniqueNames>,
}

#[derive(Debug)]
struct UniqueNames {
    used: FastHashSet<Symbol>,
    next: FastHashMap<&'static str, u32>,
    scratch: String,
}

impl UniqueNames {
    fn new(used: impl Iterator<Item = Symbol>) -> Self {
        Self {
            used: used.collect(),
            next: FastHashMap::default(),
            scratch: String::new(),
        }
    }

    fn pick(&mut self, interner: &mut Interner, base: &'static str) -> Symbol {
        // Expansion only adds names, so every suffix below the last one
        // picked for `base` is still in use.
        let mut index = self.next.get(base).copied().unwrap_or(0);
        loop {
            let symbol = if index == 0 {
                interner.intern(base)
            } else {
                let text = &mut self.scratch;
                text.clear();
                text.push_str(base);
                write_u64(text, u64::from(index));
                interner.intern(text)
            };
            index += 1;
            if self.used.insert(symbol) {
                self.next.insert(base, index);
                return symbol;
            }
        }
    }
}

const ATTR_GROUP_DENSE_LIMIT: u32 = 1 << 20;
const FUNCTION_NAME_DENSE_LIMIT: usize = 1 << 20;

#[derive(Debug, Default)]
pub struct Module {
    pub source_filename: Option<String>,
    pub summary: Option<ModuleSummary>,
    pub target_triple: Option<String>,
    /// Read with [`Module::data_layout`], write with
    /// [`Module::set_data_layout`]: the setter bumps `layout_generation`, which
    /// keys every cache that depends on the layout.
    data_layout: Option<String>,
    /// The layout's `A<n>`: every alloca asks for it.
    alloca_addrspace: u32,
    layout_generation: u64,
    pub module_asm: Vec<ModuleAsm>,
    pub metadata: Arena<Metadata>,
    pub metadata_nodes: Vec<MetadataId>,
    pub named_metadata: NamedMetadataList,
    /// Set while `expand_removed_const_exprs` works on a function.
    expansion_names: Option<ExpansionNames>,
    /// Filled while `expand_removed_const_exprs` runs.
    scalable_types: ScalableTypes,
    /// Sizedness by type, with the `TypeTable` generation it was built for.
    sized_types: RwLock<(u64, FastHashMap<TypeId, TypeSizing>)>,
    /// Bit widths by type, with the `TypeTable` generation and data layout
    /// they were built for.
    bit_widths: RwLock<(u64, u64, FastHashMap<TypeId, Option<u64>>)>,
    metadata_liveness_cache: OnceLock<(Vec<MetadataId>, FastHashSet<MetadataId>)>,
    metadata_strings: FastHashMap<Arc<[u8]>, MetadataId>,
    metadata_values: FastHashMap<(TypeId, ConstId), MetadataId>,
    metadata_redirects: FastHashMap<MetadataId, MetadataId>,
    metadata_definition_order: FastHashMap<MetadataId, u32>,
    pub types: TypeTable,
    pub constants: ConstantPool,
    pub globals: Arena<Global>,
    pub functions: Arena<Function>,
    pub comdats: Vec<Comdat>,
    pub interner: Interner,
    constant_keys: FastHashMap<ConstantKey, ConstId>,
    aggregate_keys: FastHashMap<AggregateKey, ConstId>,
    /// Folded element-wise bitcasts of vectors, by source and target type.
    vector_bitcasts: FastHashMap<(ConstId, TypeId), ConstId>,
    last_constant: Option<(ConstantKey, ConstId)>,
    small_int32: Vec<Option<ConstId>>,
    pub named_types: Vec<TypeId>,
    /// The members of `named_types`, so registering one is O(1).
    named_type_set: FastHashSet<TypeId>,
    type_aliases: FastHashMap<Symbol, TypeId>,
    /// The type each canonical type-attribute spelling parsed to, with the
    /// number of live attributes that use it. Group bodies are replaced
    /// wholesale, so their spellings are released with the group.
    attribute_types: FastHashMap<String, (TypeId, u32)>,
    /// The type spellings each attribute group contributed, by group id.
    attr_group_type_keys: FastHashMap<u32, Vec<String>>,
    attr_groups: Vec<(u32, String)>,
    /// Group ids come from untrusted textual IR. RandomState prevents an input
    /// from choosing colliding ids for every group.
    attr_group_index: HashMap<u32, usize>,
    /// Group indices for the dense id range, as `index + 1` (0 is absent).
    attr_group_dense: Vec<u32>,
    /// Each group's text split into attributes, built on first use and
    /// dropped when a group changes. C++ keeps a group as one uniqued
    /// AttributeSet; without this, every reference to a group would split
    /// its text again, which is quadratic in the size of the module.
    attr_group_parts: Vec<OnceLock<SplitAttrGroup>>,
    attr_group_attributes: Vec<Option<Arc<Vec<crate::inst::Attribute>>>>,
    global_names: FastHashMap<Symbol, GlobalId>,
    function_names: FastHashMap<Symbol, FuncId>,
    /// Function ids by symbol for the dense symbol range, so the reader's
    /// per-function name lookup does not hash.
    function_name_dense: Vec<Option<FuncId>>,
    comdat_names: FastHashMap<Symbol, u32>,
    global_order: Vec<u32>,
    function_order: Vec<u32>,
    next_order: u32,
    unnamed_globals: FastHashSet<GlobalId>,
    unnamed_functions: FastHashSet<FuncId>,
    unnamed_global_slots: FastHashMap<GlobalId, u32>,
    unnamed_function_slots: FastHashMap<FuncId, u32>,
    /// Next fresh local slot for upgrades, with the local count it was
    /// derived from. One upgrade pass can add many locals to one function;
    /// scanning every local for each would be quadratic.
    fresh_local_slots: FastHashMap<FuncId, (usize, u32)>,
    /// Decimal text for printer-only local slots, indexed by slot.
    slot_text: String,
    slot_text_starts: Vec<u32>,
    sync_scopes: Vec<Symbol>,
    sync_scope_ids: FastHashMap<Symbol, u8>,
    pub use_list_orders: Vec<UseListOrder>,
}

fn ids_in_order<K: Copy>(ids: &[K], order: &[u32], index: impl Fn(K) -> usize) -> bool {
    let mut previous = None;
    for id in ids {
        let value = order.get(index(*id)).copied().unwrap_or(u32::MAX);
        if let Some(previous) = previous
            && value < previous
        {
            return false;
        }
        previous = Some(value);
    }
    true
}

/// Per-root marks for `Module::reaches_debug_location`: a generation avoids
/// clearing the arrays for every loop ID. `location_free` outlives the
/// roots: it records nodes from which no location is reachable at all, so
/// loop IDs that share a location-free graph walk it once.
#[derive(Default)]
struct Reachability {
    visited: Vec<u32>,
    reachable: Vec<u32>,
    /// The generation of the walk whose stack holds the node.
    on_stack: Vec<u32>,
    /// DFS order and low link (lowest order a back edge below reaches),
    /// valid for nodes visited in the current generation.
    order: Vec<u32>,
    low: Vec<u32>,
    location_free: Vec<bool>,
    generation: u32,
}

impl Module {
    /// Returns true when the module has anything to print after its header.
    pub fn has_body(&self) -> bool {
        !self.module_asm.is_empty()
            || self.named_types.iter().any(|&id| self.types.is_defined(id))
            || !self.globals.is_empty()
            || !self.functions.is_empty()
            || !self.comdats.is_empty()
            || !self.attr_groups().is_empty()
            || !self.metadata_nodes.is_empty()
            || !self.named_metadata.is_empty()
            || self.summary.is_some()
    }
    /// Creates an empty module.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a non-struct named type alias.
    pub fn add_type_alias(&mut self, name: Symbol, ty: TypeId) {
        self.type_aliases.insert(name, ty);
    }

    /// Resolves a named type alias.
    pub fn type_alias(&self, name: Symbol) -> Option<TypeId> {
        self.type_aliases.get(&name).copied()
    }

    /// Records the type handle for a canonical type-attribute spelling.
    pub fn register_attribute_type(&mut self, text: String, ty: TypeId) {
        self.attribute_types
            .entry(text)
            .and_modify(|(_, count)| *count += 1)
            .or_insert((ty, 1));
    }

    /// Returns the type handle recorded for a type-attribute spelling.
    pub fn attribute_type(&self, text: &str) -> Option<TypeId> {
        self.attribute_types.get(text).map(|(ty, _)| *ty)
    }

    fn release_attribute_types(&mut self, keys: &[String]) {
        for key in keys {
            match self.attribute_types.get(key).map(|(_, count)| *count) {
                Some(1) => {
                    self.attribute_types.remove(key);
                }
                Some(count) => {
                    if let Some((_, live)) = self.attribute_types.get_mut(key) {
                        *live = count - 1;
                    }
                }
                None => {}
            }
        }
    }

    /// Returns the attribute groups in definition order.
    pub fn attr_groups(&self) -> &[(u32, String)] {
        &self.attr_groups
    }

    /// Adds an attribute group, keeping the first position and the last body.
    ///
    /// LLVM accepts duplicate `attributes #N` definitions; the last one wins
    /// but the group keeps its original position.
    pub fn push_attr_group(&mut self, id: u32, text: String) {
        self.push_attr_group_with_types(id, text, Vec::new());
    }

    /// Adds or replaces an attribute group together with the type spellings
    /// its body contributed.
    pub fn push_attr_group_with_types(&mut self, id: u32, text: String, keys: Vec<String>) {
        self.push_attr_group_full(id, text, None, None, keys);
    }

    /// Adds a group whose attribute spans are already known, avoiding a
    /// second scan of its text.
    pub fn push_attr_group_with_spans(
        &mut self,
        id: u32,
        text: String,
        spans: Option<Vec<(u32, u32)>>,
    ) {
        self.push_attr_group_full(id, text, spans, None, Vec::new());
    }

    pub fn push_attr_group_with_parts(
        &mut self,
        id: u32,
        text: String,
        spans: Option<Vec<(u32, u32)>>,
        attributes: Option<Arc<Vec<crate::inst::Attribute>>>,
    ) {
        self.push_attr_group_full(id, text, spans, attributes, Vec::new());
    }

    /// Adds or replaces a group with known spans, attributes and type keys.
    pub fn push_attr_group_with_parts_and_types(
        &mut self,
        id: u32,
        text: String,
        spans: Option<Vec<(u32, u32)>>,
        attributes: Option<Arc<Vec<crate::inst::Attribute>>>,
        keys: Vec<String>,
    ) {
        self.push_attr_group_full(id, text, spans, attributes, keys);
    }

    fn push_attr_group_full(
        &mut self,
        id: u32,
        text: String,
        spans: Option<Vec<(u32, u32)>>,
        attributes: Option<Arc<Vec<crate::inst::Attribute>>>,
        keys: Vec<String>,
    ) {
        if let Some(old) = self.attr_group_type_keys.remove(&id) {
            self.release_attribute_types(&old);
        }
        if !keys.is_empty() {
            self.attr_group_type_keys.insert(id, keys);
        }
        let parts = spans.map(|spans| SplitAttrGroup {
            spans: spans.into_boxed_slice(),
            error: None,
        });
        if let Some(index) = self.attr_group_slot(id) {
            self.attr_groups[index].1 = text;
            let slot = &mut self.attr_group_parts[index];
            *slot = OnceLock::new();
            if let Some(parts) = parts {
                let _ = slot.set(parts);
            }
            self.attr_group_attributes[index] = attributes;
            return;
        }
        let slot = OnceLock::new();
        if let Some(parts) = parts {
            let _ = slot.set(parts);
        }
        let index = self.attr_groups.len();
        if id < ATTR_GROUP_DENSE_LIMIT {
            let dense = id as usize;
            if self.attr_group_dense.len() <= dense {
                self.attr_group_dense.resize(dense + 1, 0);
            }
            self.attr_group_dense[dense] = index as u32 + 1;
        } else {
            self.attr_group_index.insert(id, index);
        }
        self.attr_groups.push((id, text));
        self.attr_group_parts.push(slot);
        self.attr_group_attributes.push(attributes);
    }

    pub fn attr_group_attributes(&self, id: u32) -> Option<&Arc<Vec<crate::inst::Attribute>>> {
        let index = self.attr_group_slot(id)?;
        self.attr_group_attributes.get(index)?.as_ref()
    }

    /// Position of an attribute group in definition order, for dense caches.
    pub fn attr_group_position(&self, id: u32) -> Option<usize> {
        self.attr_group_slot(id)
    }

    /// Edits the attribute groups and refreshes their id index.
    ///
    /// Arbitrary edits can change type attributes, so all group-owned type
    /// spellings are released.
    pub fn update_attr_groups<R>(
        &mut self,
        update: impl FnOnce(&mut Vec<(u32, String)>) -> R,
    ) -> R {
        let keys: Vec<String> = self
            .attr_group_type_keys
            .drain()
            .flat_map(|(_, keys)| keys)
            .collect();
        self.release_attribute_types(&keys);
        let result = update(&mut self.attr_groups);
        self.attr_group_parts = self.attr_groups.iter().map(|_| OnceLock::new()).collect();
        self.attr_group_attributes = vec![None; self.attr_groups.len()];
        self.rebuild_attr_group_index();
        result
    }

    /// Edits groups whose type attributes are unchanged, releasing only the
    /// spellings of groups that the edit removed.
    pub fn update_attr_groups_preserving_types<R>(
        &mut self,
        update: impl FnOnce(&mut Vec<(u32, String)>) -> R,
    ) -> R {
        let result = update(&mut self.attr_groups);
        self.attr_group_parts = self.attr_groups.iter().map(|_| OnceLock::new()).collect();
        self.attr_group_attributes = vec![None; self.attr_groups.len()];
        self.rebuild_attr_group_index();
        let removed: Vec<u32> = self
            .attr_group_type_keys
            .keys()
            .copied()
            .filter(|id| self.attr_group_slot(*id).is_none())
            .collect();
        for id in removed {
            if let Some(keys) = self.attr_group_type_keys.remove(&id) {
                self.release_attribute_types(&keys);
            }
        }
        result
    }

    fn rebuild_attr_group_index(&mut self) {
        self.attr_group_index.clear_for_reuse();
        self.attr_group_dense.clear();
        for (index, (id, _)) in self.attr_groups.iter().enumerate() {
            if *id < ATTR_GROUP_DENSE_LIMIT {
                let slot = *id as usize;
                if self.attr_group_dense.len() <= slot {
                    self.attr_group_dense.resize(slot + 1, 0);
                }
                if self.attr_group_dense[slot] == 0 {
                    self.attr_group_dense[slot] = index as u32 + 1;
                }
            } else {
                self.attr_group_index.entry(*id).or_insert(index);
            }
        }
    }

    fn attr_group_slot(&self, id: u32) -> Option<usize> {
        if let Some(&slot) = self.attr_group_dense.get(id as usize)
            && slot != 0
        {
            return Some(slot as usize - 1);
        }
        self.attr_group_index.get(&id).copied()
    }

    /// Returns the text of the first attribute group with `id`.
    pub fn attr_group_text(&self, id: u32) -> Option<&str> {
        let index = self.attr_group_slot(id)?;
        self.attr_groups.get(index).map(|(_, text)| text.as_str())
    }

    /// Returns the attributes of the group with `id`, split once for the
    /// module, or the reason its text does not split.
    pub fn attr_group_parts(
        &self,
        id: u32,
    ) -> Option<std::result::Result<AttrGroupParts<'_>, &'static str>> {
        let index = self.attr_group_slot(id)?;
        let text = self.attr_groups.get(index)?.1.as_str();
        let split = self
            .attr_group_parts
            .get(index)?
            .get_or_init(|| SplitAttrGroup::new(text));
        Some(match split.error {
            Some(error) => Err(error),
            None => Ok(AttrGroupParts {
                text,
                spans: split.spans.iter(),
            }),
        })
    }

    /// Interns a name.
    #[inline]
    pub fn intern(&mut self, name: &str) -> Symbol {
        self.interner.intern(name)
    }

    /// Returns whether the symbol can be printed without quotes.
    #[inline]
    pub fn name_is_unquoted(&self, symbol: Symbol) -> bool {
        self.interner.is_unquoted(symbol)
    }

    /// Interns a custom synchronization scope name, or returns `None` for a
    /// 254th one. LLVMContextImpl::getOrInsertSyncScopeID numbers scopes in
    /// a `uint8_t` below 255 after `singlethread` and the system scope, and
    /// fails an assertion past that (divergence D-0007).
    pub fn intern_sync_scope(&mut self, name: &str) -> Option<u8> {
        const MAX_CUSTOM: usize = u8::MAX as usize - 2;
        let symbol = self.intern(name);
        if let Some(&index) = self.sync_scope_ids.get(&symbol) {
            return Some(index);
        }
        if self.sync_scopes.len() >= MAX_CUSTOM {
            return None;
        }
        let index = self.sync_scopes.len() as u8;
        self.sync_scopes.push(symbol);
        self.sync_scope_ids.insert(symbol, index);
        Some(index)
    }

    /// Adds one metadata entry.
    pub fn add_metadata(&mut self, metadata: Metadata) -> MetadataId {
        match metadata {
            Metadata::String(bytes) => self.add_metadata_string_rc(bytes),
            Metadata::Value { ty, value } => self.add_metadata_value(ty, value),
            metadata => self.metadata.alloc(metadata),
        }
    }

    /// Adds one constant-as-metadata value, reusing an existing entry.
    pub fn add_metadata_value(&mut self, ty: TypeId, value: ConstId) -> MetadataId {
        if let Some(&id) = self.metadata_values.get(&(ty, value)) {
            return id;
        }
        let id = self.metadata.alloc(Metadata::Value { ty, value });
        self.metadata_values.insert((ty, value), id);
        id
    }

    /// Adds one metadata string, reusing an existing entry for identical bytes.
    ///
    /// LLVM uniquifies `MDString`, so repeated inline strings share one
    /// metadata value instead of duplicating the payload and bitcode record.
    pub fn add_metadata_string(&mut self, bytes: Vec<u8>) -> MetadataId {
        if let Some(&id) = self.metadata_strings.get(bytes.as_slice()) {
            return id;
        }
        self.add_metadata_string_rc(Arc::from(bytes))
    }

    /// Looks up an existing metadata string without allocating a copy.
    pub fn metadata_string_id(&self, bytes: &[u8]) -> Option<MetadataId> {
        self.metadata_strings.get(bytes).copied()
    }

    /// Merges metadata-only chunks into this module.
    ///
    /// Each chunk may contain placeholders for numbers defined by another
    /// chunk. Returns every numbered slot and the redirects produced by
    /// string interning or duplicate destinations.
    pub(crate) fn merge_metadata_chunks(
        &mut self,
        chunks: Vec<(
            Module,
            Vec<(u32, MetadataId)>,
            FastHashMap<MetadataId, MetadataId>,
        )>,
        dest_slots: &[(u32, MetadataId)],
    ) -> Option<(Vec<(u32, MetadataId)>, FastHashMap<MetadataId, MetadataId>)> {
        let mut targets: FastHashMap<u32, MetadataId> = dest_slots.iter().copied().collect();
        for (_, slots, _) in &chunks {
            for &(number, _) in slots {
                targets
                    .entry(number)
                    .or_insert_with(|| self.add_metadata(Metadata::Placeholder));
            }
        }
        let mut redirects: FastHashMap<MetadataId, MetadataId> = FastHashMap::default();
        let mut defined: FastHashSet<u32> = dest_slots
            .iter()
            .filter(|(_, id)| !matches!(self.metadata(*id), Metadata::Placeholder))
            .map(|(number, _)| *number)
            .collect();
        for (mut chunk, slots, chunk_redirects) in chunks {
            let mut type_map: Vec<Option<TypeId>> = vec![None; chunk.types.len()];
            let mut const_map: Vec<Option<ConstId>> = vec![None; chunk.constants.len()];
            let mut map: Vec<Option<MetadataId>> = vec![None; chunk.metadata.len()];
            let mut resolve: Vec<MetadataId> = chunk.metadata.iter().map(|(id, _)| id).collect();
            let mut path = Vec::new();
            for (&from, &to) in &chunk_redirects {
                if from.index() >= resolve.len() || to.index() >= resolve.len() {
                    return None;
                }
                let mut target = to;
                let mut steps = 0;
                path.clear();
                while let Some(&next) = chunk_redirects.get(&target) {
                    path.push(target);
                    target = next;
                    steps += 1;
                    if steps > chunk_redirects.len() {
                        return None;
                    }
                }
                // Compress the chain so a long one costs O(n) overall, not
                // once per redirect that starts below it.
                for entry in path.drain(..) {
                    resolve[entry.index()] = target;
                }
                resolve[from.index()] = target;
            }
            for &(number, src_id) in &slots {
                let target = *targets.get(&number)?;
                let canonical = *resolve.get(src_id.index())?;
                let metadata = chunk.metadata(canonical);
                if !matches!(metadata, Metadata::Placeholder) && !defined.insert(number) {
                    return None;
                }
                let mapped = match metadata {
                    Metadata::String(text) => {
                        let id = self.intern_metadata_string(text);
                        if id != target {
                            redirects.insert(target, id);
                            *self.metadata.get_mut(target) = Metadata::Node {
                                distinct: false,
                                operands: Vec::new(),
                            };
                        }
                        id
                    }
                    Metadata::Placeholder => target,
                    Metadata::LocalValue { .. } => return None,
                    _ => target,
                };
                map[src_id.index()] = Some(mapped);
                map[canonical.index()] = Some(mapped);
            }
            let mut is_defined = vec![false; chunk.metadata.len()];
            for (id, metadata) in chunk.metadata.iter() {
                is_defined[id.index()] = !matches!(metadata, Metadata::Placeholder)
                    && !chunk_redirects.contains_key(&id);
            }
            for (id, metadata) in chunk.metadata.iter() {
                if map[id.index()].is_some() || chunk_redirects.contains_key(&id) {
                    continue;
                }
                map[id.index()] = Some(match metadata {
                    Metadata::String(text) => self.intern_metadata_string(text),
                    Metadata::Placeholder | Metadata::LocalValue { .. } => return None,
                    _ => self.add_metadata(Metadata::Placeholder),
                });
            }
            for &src in chunk_redirects.keys() {
                let canonical = *resolve.get(src.index())?;
                map[src.index()] = Some(*map.get(canonical.index())?.as_ref()?);
            }
            let remap = |child: MetadataId, map: &[Option<MetadataId>]| -> Option<MetadataId> {
                let canonical = *resolve.get(child.index())?;
                map.get(canonical.index()).copied().flatten()
            };
            let metadata_ids: Vec<MetadataId> = chunk.metadata.iter().map(|(id, _)| id).collect();
            for id in metadata_ids {
                if chunk_redirects.contains_key(&id) {
                    continue;
                }
                let target = map[id.index()]?;
                if matches!(chunk.metadata(id), Metadata::Debug(_)) {
                    let Metadata::Debug(mut node) =
                        std::mem::replace(chunk.metadata.get_mut(id), Metadata::Placeholder)
                    else {
                        unreachable!("debug metadata changed during merge");
                    };
                    node.remap_metadata_refs(|child| remap(child, &map).unwrap_or(child));
                    *self.metadata.get_mut(target) = Metadata::Debug(node);
                    continue;
                }
                if let Metadata::Location {
                    distinct,
                    mut location,
                } = *chunk.metadata(id)
                {
                    location.remap_metadata_refs(|child| remap(child, &map).unwrap_or(child));
                    *self.metadata.get_mut(target) = Metadata::Location { distinct, location };
                    continue;
                }
                if matches!(chunk.metadata(id), Metadata::Node { .. }) {
                    let Metadata::Node {
                        distinct,
                        mut operands,
                    } = std::mem::replace(chunk.metadata.get_mut(id), Metadata::Placeholder)
                    else {
                        unreachable!("node metadata changed during merge");
                    };
                    for operand in &mut operands {
                        *operand = match *operand {
                            MetadataOperand::Null => MetadataOperand::Null,
                            MetadataOperand::Inline(child) => {
                                MetadataOperand::Inline(remap(child, &map)?)
                            }
                            MetadataOperand::Node(child) => {
                                MetadataOperand::Node(remap(child, &map)?)
                            }
                        };
                    }
                    *self.metadata.get_mut(target) = Metadata::Node { distinct, operands };
                    continue;
                }
                match chunk.metadata(id) {
                    Metadata::String(_) | Metadata::Placeholder => {}
                    Metadata::LocalValue { .. } => return None,
                    Metadata::Value { ty, value } => {
                        let dest_ty = self.merge_metadata_type(&chunk, *ty, &mut type_map)?;
                        let dest_value = self.merge_metadata_constant(
                            &chunk,
                            *value,
                            &mut type_map,
                            &mut const_map,
                        )?;
                        *self.metadata.get_mut(target) = Metadata::Value {
                            ty: dest_ty,
                            value: dest_value,
                        };
                    }
                    Metadata::Node { .. } | Metadata::Debug(_) | Metadata::Location { .. } => {
                        unreachable!("handled above")
                    }
                }
            }
            let mut seen: FastHashSet<MetadataId> = self.metadata_nodes.iter().copied().collect();
            for &id in &chunk.metadata_nodes {
                if chunk_redirects.contains_key(&id) {
                    continue;
                }
                let Some(target) = map[id.index()] else {
                    continue;
                };
                if is_defined[id.index()] && seen.insert(target) {
                    self.metadata_nodes.push(target);
                }
            }
            for (&id, &order) in &chunk.metadata_definition_order {
                if !is_defined[id.index()] {
                    continue;
                }
                if let Some(Some(target)) = map.get(id.index()) {
                    self.metadata_definition_order
                        .entry(*target)
                        .or_insert(order);
                }
            }
            for (name, roots) in &chunk.named_metadata {
                let name_text = chunk.name(*name).to_string();
                let mut mapped_roots = Vec::with_capacity(roots.len());
                for root in roots {
                    let canonical = *resolve.get(root.index())?;
                    mapped_roots.push(*map.get(canonical.index())?.as_ref()?);
                }
                let symbol = self.intern(&name_text);
                if let Some(index) = self.named_metadata.position_of(symbol) {
                    self.named_metadata.roots_mut(index).extend(mapped_roots);
                } else {
                    self.named_metadata.insert(symbol, mapped_roots);
                }
            }
        }
        Some((targets.into_iter().collect(), redirects))
    }

    fn merge_metadata_type(
        &mut self,
        src: &Module,
        ty: TypeId,
        map: &mut [Option<TypeId>],
    ) -> Option<TypeId> {
        if let Some(id) = map.get(ty as usize).copied().flatten() {
            return Some(id);
        }
        let dest = match src.types.get(ty) {
            Type::Void => self.types.void(),
            Type::Label => self.types.intern(Type::Label),
            Type::Token => self.types.token(),
            Type::Metadata => self.types.intern(Type::Metadata),
            Type::X86Mmx => self.types.x86_mmx(),
            Type::Opaque => self.types.intern(Type::Opaque),
            Type::Int(bits) => self.types.int(*bits),
            Type::Byte(bits) => self.types.byte(*bits),
            Type::Float(kind) => self.types.float(*kind),
            Type::Pointer(addrspace) => self.types.pointer_in(*addrspace),
            Type::Array { .. }
            | Type::Vector { .. }
            | Type::Struct { .. }
            | Type::Target { .. }
            | Type::Function { .. } => return None,
        };
        map[ty as usize] = Some(dest);
        Some(dest)
    }

    fn merge_metadata_constant(
        &mut self,
        src: &Module,
        root: ConstId,
        type_map: &mut [Option<TypeId>],
        const_map: &mut [Option<ConstId>],
    ) -> Option<ConstId> {
        enum Frame {
            Eval(ConstId),
            Finish(ConstId, TypeId, usize),
        }
        let mut stack = vec![Frame::Eval(root)];
        let mut values: Vec<Option<ConstId>> = Vec::new();
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Eval(value) => {
                    if let Some(id) = const_map.get(value.index()).copied().flatten() {
                        values.push(Some(id));
                        continue;
                    }
                    let Some(ty) = self.merge_metadata_type(src, src.constants[value].ty, type_map)
                    else {
                        values.push(None);
                        continue;
                    };
                    match &src.constants[value].kind {
                        ConstKind::Aggregate(elements) => {
                            stack.push(Frame::Finish(value, ty, elements.len()));
                            for element in elements.iter().rev() {
                                stack.push(Frame::Eval(*element));
                            }
                        }
                        ConstKind::Int(bits) => {
                            let id = self.const_int(ty, *bits);
                            const_map[value.index()] = Some(id);
                            values.push(Some(id));
                        }
                        ConstKind::Float(bits) => {
                            let id = self.const_float_bits(ty, *bits);
                            const_map[value.index()] = Some(id);
                            values.push(Some(id));
                        }
                        ConstKind::Float128(bits) => {
                            let id = self.const_float128(ty, *bits);
                            const_map[value.index()] = Some(id);
                            values.push(Some(id));
                        }
                        ConstKind::Null => {
                            let id = self.const_null(ty);
                            const_map[value.index()] = Some(id);
                            values.push(Some(id));
                        }
                        ConstKind::Undef => {
                            let id = self.const_undef(ty);
                            const_map[value.index()] = Some(id);
                            values.push(Some(id));
                        }
                        ConstKind::Poison => {
                            let id = self.const_poison(ty);
                            const_map[value.index()] = Some(id);
                            values.push(Some(id));
                        }
                        ConstKind::ZeroInitializer => {
                            let id = self.const_zero(ty);
                            const_map[value.index()] = Some(id);
                            values.push(Some(id));
                        }
                        ConstKind::String(bytes) => {
                            let id = self
                                .add_constant(Constant::new(ty, ConstKind::String(bytes.clone())));
                            const_map[value.index()] = Some(id);
                            values.push(Some(id));
                        }
                        ConstKind::MetadataString(bytes) => {
                            let id = self.add_constant(Constant::new(
                                ty,
                                ConstKind::MetadataString(bytes.clone()),
                            ));
                            const_map[value.index()] = Some(id);
                            values.push(Some(id));
                        }
                        ConstKind::Expr(_)
                        | ConstKind::Global(_)
                        | ConstKind::Function(_)
                        | ConstKind::BlockAddress { .. }
                        | ConstKind::InlineAsm(_) => values.push(None),
                    }
                }
                Frame::Finish(value, ty, count) => {
                    let start = values.len().saturating_sub(count);
                    let children = values.split_off(start);
                    if children.iter().any(Option::is_none) {
                        values.push(None);
                        continue;
                    }
                    let mapped = children.into_iter().flatten().collect();
                    let id = self.const_aggregate(ty, mapped);
                    const_map[value.index()] = Some(id);
                    values.push(Some(id));
                }
            }
        }
        values.pop().flatten()
    }

    pub fn intern_metadata_string(&mut self, bytes: &[u8]) -> MetadataId {
        if let Some(&id) = self.metadata_strings.get(bytes) {
            return id;
        }
        self.add_metadata_string_rc(Arc::from(bytes))
    }

    fn metadata_value_key(
        &self,
        root: ConstId,
        visiting: &mut Vec<bool>,
        cache: &mut FastHashMap<ConstId, u32>,
        keys: &mut MetadataValueKeyInterner,
    ) -> u32 {
        enum Frame {
            Eval(ConstId),
            Finish(ConstId, usize),
        }
        // Most values are scalars, whose key is the constant itself: intern
        // it directly. Only aggregates and strings, which can be large or
        // shared, are worth the cache and the walk.
        let constant = self.constants.get(root);
        if !matches!(
            constant.kind,
            ConstKind::Aggregate(_) | ConstKind::String(_) | ConstKind::MetadataString(_)
        ) {
            return keys.intern(
                ConstantKey::new(constant)
                    .map(MetadataValueKey::Scalar)
                    .unwrap_or(MetadataValueKey::Unsupported(constant.ty, root)),
            );
        }
        let mut stack = vec![Frame::Eval(root)];
        let mut values: Vec<u32> = Vec::new();
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Eval(id) => {
                    if let Some(&key) = cache.get(&id) {
                        values.push(key);
                        continue;
                    }
                    let constant = self.constants.get(id);
                    let ty = constant.ty;
                    match &constant.kind {
                        ConstKind::Aggregate(elements) => {
                            let index = id.index();
                            if visiting.get(index).copied().unwrap_or(false) {
                                values.push(keys.intern(MetadataValueKey::Unsupported(ty, id)));
                                continue;
                            }
                            if visiting.len() <= index {
                                visiting.resize(index + 1, false);
                            }
                            visiting[index] = true;
                            stack.push(Frame::Finish(id, elements.len()));
                            for element in elements.iter().rev() {
                                stack.push(Frame::Eval(*element));
                            }
                        }
                        ConstKind::String(bytes) => {
                            let key = keys.intern(MetadataValueKey::String(ty, bytes.clone()));
                            cache.insert(id, key);
                            values.push(key);
                        }
                        ConstKind::MetadataString(bytes) => {
                            let key =
                                keys.intern(MetadataValueKey::MetadataString(ty, bytes.clone()));
                            cache.insert(id, key);
                            values.push(key);
                        }
                        _ => {
                            let key = keys.intern(
                                ConstantKey::new(constant)
                                    .map(MetadataValueKey::Scalar)
                                    .unwrap_or(MetadataValueKey::Unsupported(ty, id)),
                            );
                            cache.insert(id, key);
                            values.push(key);
                        }
                    }
                }
                Frame::Finish(id, count) => {
                    let start = values.len().saturating_sub(count);
                    let mut children = values.split_off(start);
                    children.reverse();
                    let ty = self.constants.get(id).ty;
                    visiting[id.index()] = false;
                    let key = keys.intern(MetadataValueKey::Aggregate(ty, children));
                    cache.insert(id, key);
                    values.push(key);
                }
            }
        }
        values
            .pop()
            .unwrap_or_else(|| keys.intern(MetadataValueKey::Unsupported(0, root)))
    }

    fn add_metadata_string_rc(&mut self, text: Arc<[u8]>) -> MetadataId {
        if let Some(&id) = self.metadata_strings.get(text.as_ref()) {
            return id;
        }
        let id = self.metadata.alloc(Metadata::String(Arc::clone(&text)));
        self.metadata_strings.insert(text, id);
        id
    }

    pub(crate) fn note_metadata_definition(&mut self, id: MetadataId, order: u32) {
        self.metadata_definition_order.insert(id, order);
    }

    /// Rewrites references to metadata slots that were merged during parsing.
    pub fn apply_metadata_redirects(&mut self, redirects: &FastHashMap<MetadataId, MetadataId>) {
        if redirects.is_empty() {
            return;
        }
        for (&from, &to) in redirects {
            self.metadata_redirects.insert(from, to);
        }
        let mut ordered = Vec::with_capacity(self.metadata_nodes.len());
        let mut seen = FastHashSet::default();
        for mut id in self.metadata_nodes.drain(..) {
            if let Some(&new) = redirects.get(&id) {
                id = new;
            }
            if seen.insert(id) {
                ordered.push(id);
            }
        }
        self.metadata_nodes = ordered;

        // Keep operand slots unresolved until uniquification so tuples can
        // distinguish references that were redirected before substitution.
        for roots in self.named_metadata.all_roots_mut() {
            for root in roots {
                if let Some(&new) = redirects.get(root) {
                    *root = new;
                }
            }
        }
        let function_ids: Vec<FuncId> = self.functions.iter().map(|(id, _)| id).collect();
        for function_id in function_ids {
            let mut attachments = self.functions[function_id].metadata().to_vec();
            if !attachments.is_empty() {
                remap_attachment_list(&mut attachments, |id| {
                    redirects.get(&id).copied().unwrap_or(id)
                });
                self.functions[function_id].set_metadata(attachments);
            }
            let inst_ids: Vec<_> = self.functions[function_id]
                .insts
                .iter()
                .map(|(id, _)| id)
                .collect();
            for inst_id in inst_ids {
                let function = &mut self.functions[function_id];
                for_each_operand_mut(&mut function.insts[inst_id].kind, |operand| {
                    remap_operand_metadata(operand, redirects);
                });
                function
                    .inst_metadata
                    .remap_metadata(inst_id, |id| redirects.get(&id).copied().unwrap_or(id));
            }
            if let Some(operand) = self.functions[function_id].personality_mut() {
                remap_operand_metadata(operand, redirects);
            }
            if let Some(operand) = self.functions[function_id].prefix_mut() {
                remap_operand_metadata(operand, redirects);
            }
            if let Some(operand) = self.functions[function_id].prologue_mut() {
                remap_operand_metadata(operand, redirects);
            }
        }
        let global_ids: Vec<GlobalId> = self.globals.iter().map(|(id, _)| id).collect();
        for global_id in global_ids {
            let mut attachments = self.globals[global_id].metadata().to_vec();
            if !attachments.is_empty() {
                remap_attachment_list(&mut attachments, |id| {
                    redirects.get(&id).copied().unwrap_or(id)
                });
                self.globals[global_id].set_metadata(attachments);
            }
        }
    }

    /// Uniques typed values and non-distinct nodes.
    ///
    /// LLVM gives identical `ConstantAsMetadata` and `MDNode` operands one
    /// identity. Parsing can produce separate slots for the same content, so
    /// canonicalize them once after all forward references are resolved.
    /// Metadata strings are interned by `add_metadata` instead.
    pub fn uniquify_metadata(&mut self) {
        if self.metadata.is_empty() {
            return;
        }
        let ids: Vec<MetadataId> = self
            .metadata
            .iter()
            .map(|(id, _)| id)
            .filter(|id| !self.metadata_redirects.contains_key(id))
            .collect();
        let mut canonical = CanonicalMap::new(
            self.metadata.len(),
            std::mem::take(&mut self.metadata_redirects),
        );
        let mut nodes: FastHashMap<MetadataNodeKey, MetadataId> = FastHashMap::default();
        let mut values: FastHashMap<u32, MetadataId> = FastHashMap::default();
        let order = MetadataOrder::new(
            self.metadata.len(),
            &self.metadata_definition_order,
            &self.metadata_nodes,
        );
        self.canonicalize_metadata(&ids, &mut canonical, &mut nodes, &mut values, &order);
        self.mark_self_referential_metadata_distinct(&canonical);
        self.uniquify_acyclic_metadata_nodes(&ids, &mut canonical);
        self.uniquify_debug_metadata(&ids, &mut canonical);
        self.uniquify_generic_debug_metadata(&ids, &mut canonical);
        if canonical.all_identity() {
            return;
        }

        let mut ordered = Vec::with_capacity(self.metadata_nodes.len());
        let mut seen = FastHashSet::default();
        for id in self.metadata_nodes.drain(..) {
            let id = resolved_metadata_id(&canonical, id);
            if seen.insert(id) {
                ordered.push(id);
            }
        }
        self.metadata_nodes = ordered;

        let node_ids: Vec<MetadataId> = self.metadata.iter().map(|(id, _)| id).collect();
        for id in node_ids {
            match self.metadata.get_mut(id) {
                Metadata::Node { operands, .. } => {
                    for operand in operands {
                        match operand {
                            MetadataOperand::Inline(child) | MetadataOperand::Node(child) => {
                                *child = resolved_metadata_id(&canonical, *child);
                            }
                            MetadataOperand::Null => {}
                        }
                    }
                }
                Metadata::Debug(node) => {
                    node.remap_metadata_refs(|child| resolved_metadata_id(&canonical, child));
                }
                Metadata::Location { location, .. } => {
                    location.remap_metadata_refs(|child| resolved_metadata_id(&canonical, child));
                }
                _ => {}
            }
        }
        for roots in self.named_metadata.all_roots_mut() {
            for root in roots {
                *root = resolved_metadata_id(&canonical, *root);
            }
        }

        let function_ids: Vec<FuncId> = self.functions.iter().map(|(id, _)| id).collect();
        for function_id in function_ids {
            let mut attachments = self.functions[function_id].metadata().to_vec();
            if !attachments.is_empty() {
                remap_attachment_list(&mut attachments, |id| resolved_metadata_id(&canonical, id));
                self.functions[function_id].set_metadata(attachments);
            }
            let inst_ids: Vec<_> = self.functions[function_id]
                .insts
                .iter()
                .map(|(id, _)| id)
                .collect();
            for inst_id in inst_ids {
                let function = &mut self.functions[function_id];
                for_each_operand_mut(&mut function.insts[inst_id].kind, |operand| {
                    remap_operand_metadata(operand, &canonical);
                });
                function
                    .inst_metadata
                    .remap_metadata(inst_id, |id| resolved_metadata_id(&canonical, id));
            }
            if let Some(operand) = self.functions[function_id].personality_mut() {
                remap_operand_metadata(operand, &canonical);
            }
            if let Some(operand) = self.functions[function_id].prefix_mut() {
                remap_operand_metadata(operand, &canonical);
            }
            if let Some(operand) = self.functions[function_id].prologue_mut() {
                remap_operand_metadata(operand, &canonical);
            }
        }
        let global_ids: Vec<GlobalId> = self.globals.iter().map(|(id, _)| id).collect();
        for global_id in global_ids {
            let mut attachments = self.globals[global_id].metadata().to_vec();
            if !attachments.is_empty() {
                remap_attachment_list(&mut attachments, |id| resolved_metadata_id(&canonical, id));
                self.globals[global_id].set_metadata(attachments);
            }
        }
    }

    /// Merges duplicate non-distinct `GenericDINode`s.
    ///
    /// Specialized debug nodes are canonicalized one at a time above, so their
    /// children need a second pass before equal generic nodes can share an
    /// identity. Empty tuple operands are normalized because LLVM writes `!{}`
    /// and an equivalent numbered node with the same identity.
    fn uniquify_generic_debug_metadata(
        &mut self,
        ids: &[MetadataId],
        canonical: &mut CanonicalMap,
    ) {
        let empty = ids.iter().copied().find(|&id| {
            matches!(
                self.metadata(resolved_metadata_id(canonical, id)),
                Metadata::Node {
                    distinct: false,
                    operands,
                } if operands.is_empty()
            )
        });
        let normalize_child = |module: &Self,
                               child: MetadataId,
                               canonical: &CanonicalMap,
                               empty: Option<MetadataId>| {
            let child = resolved_metadata_id(canonical, child);
            match module.metadata(child) {
                Metadata::Node {
                    distinct: false,
                    operands,
                } if operands.is_empty() => empty.unwrap_or(child),
                _ => child,
            }
        };
        let mut parents: FastHashMap<MetadataId, Vec<MetadataId>> = FastHashMap::default();
        for &id in ids {
            if resolved_metadata_id(canonical, id) != id {
                continue;
            }
            let Metadata::Debug(node) = self.metadata(id) else {
                continue;
            };
            if node.distinct {
                continue;
            }
            let DebugKind::Generic {
                header, operands, ..
            } = &node.kind
            else {
                continue;
            };
            for child in header.iter().chain(operands.iter().flatten()) {
                let child = normalize_child(self, *child, canonical, empty);
                parents.entry(child).or_default().push(id);
            }
        }
        let mut candidates: Vec<MetadataId> = ids.to_vec();
        let mut next_candidates = Vec::new();
        let mut keys: FastHashMap<MetadataId, (u32, Option<MetadataId>, Vec<Option<MetadataId>>)> =
            FastHashMap::default();
        let mut seen: FastHashMap<(u32, Option<MetadataId>, Vec<Option<MetadataId>>), MetadataId> =
            FastHashMap::default();
        loop {
            let mut changed = false;
            let mut merged_now: Vec<MetadataId> = Vec::new();
            for &id in &candidates {
                if resolved_metadata_id(canonical, id) != id {
                    continue;
                }
                let Metadata::Debug(node) = self.metadata(id) else {
                    continue;
                };
                if node.distinct {
                    continue;
                }
                let DebugKind::Generic {
                    tag,
                    header,
                    operands,
                } = &node.kind
                else {
                    continue;
                };
                let header = header.map(|child| normalize_child(self, child, canonical, empty));
                let operands: Vec<Option<MetadataId>> = operands
                    .iter()
                    .map(|child| child.map(|child| normalize_child(self, child, canonical, empty)))
                    .collect();
                if header == Some(id) || operands.contains(&Some(id)) {
                    continue;
                }
                let key = (*tag, header, operands);
                if let Some(old_key) = keys.get(&id)
                    && old_key != &key
                    && seen.get(old_key) == Some(&id)
                {
                    seen.remove(old_key);
                }
                if let Some(&existing) = seen.get(&key) {
                    let existing = resolved_metadata_id(canonical, existing);
                    if existing != id {
                        canonical.insert(id, existing);
                        if let Some(old_key) = keys.remove(&id)
                            && seen.get(&old_key) == Some(&id)
                        {
                            seen.remove(&old_key);
                        }
                        merged_now.push(id);
                        changed = true;
                        continue;
                    }
                }
                if seen.get(&key).copied() != Some(id) {
                    seen.insert(key.clone(), id);
                }
                keys.insert(id, key);
            }
            if !changed {
                break;
            }
            next_candidates.clear();
            let mut queued = FastHashSet::default();
            for &id in &merged_now {
                let Some(parents) = parents.get(&id) else {
                    continue;
                };
                for &parent in parents {
                    if resolved_metadata_id(canonical, parent) == parent && queued.insert(parent) {
                        next_candidates.push(parent);
                    }
                }
            }
            next_candidates.sort_unstable();
            if next_candidates.is_empty() {
                break;
            }
            std::mem::swap(&mut candidates, &mut next_candidates);
        }
    }

    fn is_identified_composite(&self, id: MetadataId) -> bool {
        let Metadata::Debug(node) = self.metadata(id) else {
            return false;
        };
        let DebugKind::CompositeType {
            identifier: Some(identifier),
            ..
        } = &node.kind
        else {
            return false;
        };
        matches!(self.metadata(*identifier), Metadata::String(text) if !text.is_empty())
    }

    /// Members of an ODR-identified composite type are uniqued without their
    /// file and line, so the same field from another translation unit keeps
    /// one identity.
    fn odr_member_key(&self, node: &DebugNode, canonical: &CanonicalMap) -> Option<DebugKind> {
        let scope = match &node.kind {
            DebugKind::DerivedType { scope, .. } | DebugKind::Subprogram { scope, .. } => (*scope)?,
            _ => return None,
        };
        if !self.is_identified_composite(resolved_metadata_id(canonical, scope)) {
            return None;
        }
        let mut key = node.kind.clone();
        match &mut key {
            DebugKind::DerivedType { file, line, .. }
            | DebugKind::Subprogram { file, line, .. } => {
                *file = None;
                *line = 0;
            }
            _ => unreachable!("member key kind changed"),
        }
        Some(key)
    }

    /// Merges duplicate non-distinct specialized debug nodes.
    ///
    /// LLVM uniquifies every non-distinct `MDNode`, including the specialized
    /// subclasses. Children are resolved before comparing, and the loop runs to
    /// a fixed point so a merge can expose two newly equal parents.
    fn uniquify_debug_metadata(&mut self, ids: &[MetadataId], canonical: &mut CanonicalMap) {
        let mut refs = Vec::new();
        // Built when a round first merges something: most modules have no
        // duplicate debug node, and never need it. By then the first round
        // has remapped every node's operands, so the operands as written
        // are the resolved children this map is keyed by.
        let mut parents: Option<DebugParents> = None;
        let mut candidates: Vec<MetadataId> = ids.to_vec();
        let mut next_candidates = Vec::new();
        let mut seen: FastHashMap<u64, HashBucket> = FastHashMap::default();
        // Each node's hash in `seen`, by id; 0 for none (hashes are odd).
        let mut hash_of = vec![0u64; self.metadata.len()];
        let mut odr_seen: FastHashMap<crate::debug::DebugKind, MetadataId> = FastHashMap::default();
        let mut odr_key_of: FastHashMap<MetadataId, crate::debug::DebugKind> =
            FastHashMap::default();
        loop {
            for &id in &candidates {
                let target = resolved_metadata_id(canonical, id);
                if target != id {
                    continue;
                }
                match self.metadata.get_mut(target) {
                    Metadata::Debug(node) => {
                        node.remap_metadata_refs(|child| resolved_metadata_id(canonical, child));
                    }
                    Metadata::Location { location, .. } => {
                        location
                            .remap_metadata_refs(|child| resolved_metadata_id(canonical, child));
                    }
                    _ => {}
                }
            }
            let mut changed = false;
            let mut merged_now: Vec<MetadataId> = Vec::new();
            for &id in &candidates {
                if resolved_metadata_id(canonical, id) != id {
                    continue;
                }
                let metadata = self.metadata(id);
                let mut hasher = llvm_rust_support::FastHasher::default();
                refs.clear();
                let node = match metadata {
                    Metadata::Debug(node) if !node.distinct => {
                        node.push_metadata_refs(&mut refs);
                        node.kind.hash(&mut hasher);
                        Some(node)
                    }
                    Metadata::Location {
                        distinct: false,
                        location,
                    } => {
                        location.push_metadata_refs(&mut refs);
                        location.hash(&mut hasher);
                        None
                    }
                    _ => continue,
                };
                if refs.contains(&id) {
                    continue;
                }
                let hash = hasher.finish() | 1;
                let mut equal = None;
                if let Some(existing) = seen.get(&hash) {
                    for &candidate in existing.as_slice() {
                        let candidate = resolved_metadata_id(canonical, candidate);
                        if candidate != id && same_debug_content(self.metadata(candidate), metadata)
                        {
                            equal = Some(candidate);
                            break;
                        }
                    }
                }
                if let Some(existing) = equal {
                    canonical.insert(id, existing);
                    remove_hashed_metadata(&mut seen, &mut hash_of, id);
                    if let Some(key) = odr_key_of.remove(&id)
                        && odr_seen.get(&key) == Some(&id)
                    {
                        odr_seen.remove(&key);
                    }
                    merged_now.push(id);
                    changed = true;
                    continue;
                }
                if hash_of[id.index()] != hash {
                    remove_hashed_metadata(&mut seen, &mut hash_of, id);
                    hash_of[id.index()] = hash;
                    match seen.entry(hash) {
                        std::collections::hash_map::Entry::Occupied(mut bucket) => {
                            bucket.get_mut().push(id);
                        }
                        std::collections::hash_map::Entry::Vacant(bucket) => {
                            bucket.insert(HashBucket::One(id));
                        }
                    }
                }
                let Some(key) = node.and_then(|node| self.odr_member_key(node, canonical)) else {
                    if let Some(old_key) = odr_key_of.remove(&id)
                        && odr_seen.get(&old_key) == Some(&id)
                    {
                        odr_seen.remove(&old_key);
                    }
                    continue;
                };
                if let Some(old_key) = odr_key_of.get(&id)
                    && old_key != &key
                    && odr_seen.get(old_key) == Some(&id)
                {
                    odr_seen.remove(old_key);
                }
                odr_key_of.insert(id, key.clone());
                if let Some(&existing) = odr_seen.get(&key) {
                    let existing = resolved_metadata_id(canonical, existing);
                    if existing != id {
                        canonical.insert(id, existing);
                        remove_hashed_metadata(&mut seen, &mut hash_of, id);
                        odr_key_of.remove(&id);
                        merged_now.push(id);
                        changed = true;
                        continue;
                    }
                }
                if odr_seen.get(&key).copied() != Some(id) {
                    odr_seen.insert(key, id);
                }
            }
            if !changed {
                break;
            }
            next_candidates.clear();
            let parents = parents.get_or_insert_with(|| DebugParents::new(self, ids, &mut refs));
            let mut queued = FastHashSet::default();
            for &id in &merged_now {
                for &parent in parents.of(id) {
                    if resolved_metadata_id(canonical, parent) == parent && queued.insert(parent) {
                        next_candidates.push(parent);
                    }
                }
            }
            next_candidates.sort_unstable();
            if next_candidates.is_empty() {
                break;
            }
            std::mem::swap(&mut candidates, &mut next_candidates);
        }
    }

    /// Merges non-distinct acyclic nodes by their resolved operands.
    ///
    /// The first pass keeps forward placeholders apart so cyclic tuples can
    /// share before substitution. Once children are resolved, tuples that only
    /// differed by whether an operand was written before or after its
    /// definition must collapse to one identity.
    fn uniquify_acyclic_metadata_nodes(
        &mut self,
        ids: &[MetadataId],
        canonical: &mut CanonicalMap,
    ) {
        let has_node_children = ids.iter().any(|&id| {
            let target = resolved_metadata_id(canonical, id);
            let Metadata::Node { operands, .. } = self.metadata(target) else {
                return false;
            };
            operands.iter().any(|operand| match operand {
                MetadataOperand::Node(_) => true,
                MetadataOperand::Inline(child) => matches!(
                    self.metadata(resolved_metadata_id(canonical, *child)),
                    Metadata::Node { .. }
                ),
                MetadataOperand::Null => false,
            })
        });
        if !has_node_children {
            return;
        }
        // An id's position in `ids`, or its own index when it is not there.
        let mut rank = vec![u32::MAX; self.metadata.len()];
        for (index, &id) in ids.iter().enumerate() {
            let slot = &mut rank[id.index()];
            if *slot == u32::MAX {
                *slot = index as u32;
            }
        }
        let rank_of = |id: MetadataId| match rank.get(id.index()) {
            Some(&position) if position != u32::MAX => position as usize,
            _ => id.index(),
        };

        let metadata_len = self.metadata.len();
        let mut parents: Vec<Vec<MetadataId>> = vec![Vec::new(); metadata_len];
        let mut queue = Vec::new();
        let mut queued = vec![false; metadata_len];
        for &id in ids {
            let target = resolved_metadata_id(canonical, id);
            if target != id {
                continue;
            }
            let Metadata::Node {
                distinct: false,
                operands,
            } = self.metadata(target)
            else {
                continue;
            };
            if !queued[target.index()] {
                queued[target.index()] = true;
                queue.push(target);
            }
            for operand in operands {
                let (MetadataOperand::Inline(child) | MetadataOperand::Node(child)) = operand
                else {
                    continue;
                };
                let child = resolved_metadata_id(canonical, *child);
                parents[child.index()].push(target);
            }
        }

        let mut keys: Vec<Option<MetadataNodeKey>> = vec![None; metadata_len];
        let mut nodes: FastHashMap<MetadataNodeKey, MetadataId> = FastHashMap::default();
        let mut cursor = 0;
        while cursor < queue.len() {
            let id = queue[cursor];
            cursor += 1;
            queued[id.index()] = false;
            let target = resolved_metadata_id(canonical, id);
            if target != id {
                continue;
            }
            let Metadata::Node {
                distinct: false,
                operands,
            } = self.metadata(target)
            else {
                continue;
            };
            let key = MetadataNodeKey::resolved(operands, canonical);
            if keys[target.index()].as_ref() == Some(&key) && nodes.get(&key) == Some(&target) {
                continue;
            }
            if let Some(old_key) = keys[target.index()].take()
                && nodes.get(&old_key) == Some(&target)
            {
                nodes.remove(&old_key);
            }
            let Some(existing) = nodes.get(&key).copied() else {
                nodes.insert(key.clone(), target);
                keys[target.index()] = Some(key);
                continue;
            };
            let existing = resolved_metadata_id(canonical, existing);
            if existing == target {
                nodes.insert(key.clone(), target);
                keys[target.index()] = Some(key);
                continue;
            }
            let target_rank = rank_of(target);
            let existing_rank = rank_of(existing);
            let (keep, drop) = if target_rank <= existing_rank {
                (target, existing)
            } else {
                (existing, target)
            };
            canonical.insert(drop, keep);
            for id in [drop, keep] {
                if let Some(old_key) = keys[id.index()].take()
                    && nodes.get(&old_key) == Some(&id)
                {
                    nodes.remove(&old_key);
                }
            }
            nodes.insert(key.clone(), keep);
            keys[keep.index()] = Some(key);
            let moving = std::mem::take(&mut parents[drop.index()]);
            if !moving.is_empty() {
                parents[keep.index()].extend(moving);
                for &parent in &parents[keep.index()] {
                    let parent = resolved_metadata_id(canonical, parent);
                    if !queued[parent.index()] {
                        queued[parent.index()] = true;
                        queue.push(parent);
                    }
                }
            }
        }
        debug_assert!(
            nodes
                .iter()
                .all(|(key, target)| { keys[target.index()].as_ref() == Some(key) })
        );
        debug_assert!(keys.iter().enumerate().all(|(index, key)| {
            key.as_ref()
                .is_none_or(|key| nodes.get(key).is_some_and(|target| target.index() == index))
        }));
    }

    /// LLVM makes a tuple distinct as soon as substitution creates a self
    /// reference. Redirects can expose that self reference only after the
    /// first canonicalization pass, so mark it before acyclic sharing runs.
    fn mark_self_referential_metadata_distinct(&mut self, canonical: &CanonicalMap) {
        let ids: Vec<MetadataId> = self.metadata.iter().map(|(id, _)| id).collect();
        let mut refs = Vec::new();
        for id in ids {
            if resolved_metadata_id(canonical, id) != id {
                continue;
            }
            let self_referential = match self.metadata(id) {
                Metadata::Node { operands, .. } => operands.iter().any(|operand| {
                    matches!(
                        operand,
                        MetadataOperand::Inline(child) | MetadataOperand::Node(child)
                            if resolved_metadata_id(canonical, *child) == id
                    )
                }),
                Metadata::Debug(node) => {
                    refs.clear();
                    node.push_metadata_refs(&mut refs);
                    refs.iter()
                        .any(|child| resolved_metadata_id(canonical, *child) == id)
                }
                Metadata::Location { location, .. } => {
                    refs.clear();
                    location.push_metadata_refs(&mut refs);
                    refs.iter()
                        .any(|child| resolved_metadata_id(canonical, *child) == id)
                }
                _ => false,
            };
            if self_referential {
                match self.metadata.get_mut(id) {
                    Metadata::Node { distinct, .. } | Metadata::Location { distinct, .. } => {
                        *distinct = true;
                    }
                    Metadata::Debug(node) => node.distinct = true,
                    _ => {}
                }
            }
        }
    }

    fn metadata_operand_at_order(
        child: MetadataId,
        time: usize,
        redirects: &FastHashMap<MetadataId, (MetadataId, usize)>,
        historical_groups: &FastHashMap<MetadataId, Arc<[MetadataId]>>,
        external_redirects: &FastHashMap<MetadataId, Vec<MetadataId>>,
        order: &MetadataOrder,
    ) -> MetadataId {
        let key = |id: MetadataId| (order.get(id).unwrap_or(id.index()), id.index());
        if !redirects.contains_key(&child) && !historical_groups.contains_key(&child) {
            return child;
        }
        // Redirects and group membership both assert identity at `time`.
        // Collect the whole equivalence class and pick one representative by
        // (definition order, arena index), so equal orders still agree.
        let mut representative = child;
        let mut representative_key = key(child);
        let mut visited = FastHashSet::default();
        visited.insert(child);
        let mut expanded_groups = FastHashSet::default();
        let mut pending = vec![child];
        while let Some(current) = pending.pop() {
            let current_key = key(current);
            if current_key < representative_key {
                representative = current;
                representative_key = current_key;
            }
            if let Some(&(next, valid_order)) = redirects.get(&current)
                && valid_order < time
                && next != current
                && visited.insert(next)
            {
                pending.push(next);
            }
            if order
                .get(current)
                .is_some_and(|current_order| current_order < time)
                && let Some(members) = historical_groups.get(&current)
                && expanded_groups.insert(members[0])
            {
                let first = members[0];
                if visited.insert(first) {
                    pending.push(first);
                }
                if let Some(sources) = external_redirects.get(&first) {
                    for &source in sources {
                        if order
                            .get(source)
                            .is_some_and(|source_order| source_order < time)
                            && visited.insert(source)
                        {
                            pending.push(source);
                        }
                    }
                }
            }
        }
        representative
    }

    fn metadata_operands_at_order(
        raw: &[MetadataOperand],
        time: usize,
        redirects: &FastHashMap<MetadataId, (MetadataId, usize)>,
        historical_groups: &FastHashMap<MetadataId, Arc<[MetadataId]>>,
        external_redirects: &FastHashMap<MetadataId, Vec<MetadataId>>,
        order: &MetadataOrder,
    ) -> Vec<MetadataOperand> {
        raw.iter()
            .map(|operand| match operand {
                MetadataOperand::Null => MetadataOperand::Null,
                MetadataOperand::Inline(child) => {
                    MetadataOperand::Inline(Self::metadata_operand_at_order(
                        *child,
                        time,
                        redirects,
                        historical_groups,
                        external_redirects,
                        order,
                    ))
                }
                MetadataOperand::Node(child) => {
                    MetadataOperand::Node(Self::metadata_operand_at_order(
                        *child,
                        time,
                        redirects,
                        historical_groups,
                        external_redirects,
                        order,
                    ))
                }
            })
            .collect()
    }

    fn canonicalize_metadata(
        &mut self,
        ids: &[MetadataId],
        canonical: &mut CanonicalMap,
        nodes: &mut FastHashMap<MetadataNodeKey, MetadataId>,
        values: &mut FastHashMap<u32, MetadataId>,
        order: &MetadataOrder,
    ) {
        enum Frame {
            Enter(MetadataId),
            Finish(MetadataId, bool, Vec<MetadataOperand>),
        }
        let mut visiting = vec![false; self.metadata.len()];
        let mut constant_visiting = vec![false; self.constants.len()];
        let mut constant_keys: FastHashMap<ConstId, u32> = FastHashMap::default();
        let mut value_keys = MetadataValueKeyInterner::default();
        let mut self_ref_nodes: FastHashMap<MetadataNodeKey, MetadataId> = FastHashMap::default();
        let raw_operands: FastHashMap<MetadataId, Vec<MetadataOperand>> = ids
            .iter()
            .filter_map(|&id| match self.metadata(id) {
                Metadata::Node {
                    distinct: false,
                    operands,
                } => Some((id, operands.clone())),
                _ => None,
            })
            .collect();
        // Indexes for the cyclic-tuple fallback below, built the first time
        // it runs: most modules never reach it, and the index by child costs
        // an entry per operand of every tuple.
        let mut fallback: Option<FallbackCandidates<'_>> = None;
        // Final canonicalization may pick a later twin as the arena
        // representative. Historical projection instead uses the earliest
        // defined member of each creation-key group, so an unvisited or
        // later-defined twin cannot delay sharing between earlier twins.
        let mut unique_keys: FastHashSet<MetadataNodeKey> = FastHashSet::default();
        let mut has_duplicates = false;
        for (&id, raw) in &raw_operands {
            let key = MetadataNodeKey::unresolved(raw, order, id, &self.metadata);
            if !unique_keys.insert(key) {
                has_duplicates = true;
                break;
            }
        }
        drop(unique_keys);
        let mut groups: FastHashMap<MetadataNodeKey, Vec<MetadataId>> = FastHashMap::default();
        if has_duplicates {
            for (&id, raw) in &raw_operands {
                groups
                    .entry(MetadataNodeKey::unresolved(raw, order, id, &self.metadata))
                    .or_default()
                    .push(id);
            }
        }
        let mut historical_groups: FastHashMap<MetadataId, Arc<[MetadataId]>> =
            FastHashMap::default();
        for members in groups.values_mut() {
            if members.len() < 2 {
                continue;
            }
            members.sort_unstable_by_key(|id| order.get(*id).unwrap_or(id.index()));
            let members: Arc<[MetadataId]> = members.clone().into();
            for &id in members.iter() {
                historical_groups.insert(id, members.clone());
            }
        }
        // A group projects to its earliest member unless some member redirects
        // outside it. Redirects inside a group cannot beat that earliest
        // member, so only outside redirects need to be revisited per lookup.
        let mut external_redirects: FastHashMap<MetadataId, Vec<MetadataId>> =
            FastHashMap::default();
        // Projecting an operand to an earlier definition order must not see a
        // merge that only became valid later. Parser redirects become valid at
        // the definition that caused them; interned tuple merges become valid
        // at the later tuple's creation order.
        let mut redirect_times: FastHashMap<MetadataId, (MetadataId, usize)> = canonical
            .iter()
            .map(|(from, to)| (from, (to, order.get(from).unwrap_or(usize::MAX))))
            .collect();
        for (&from, &(to, _)) in &redirect_times {
            note_external_redirect(
                &historical_groups,
                &mut external_redirects,
                canonical,
                from,
                to,
            );
        }
        let mut distinct_nodes: FastHashSet<MetadataId> = ids
            .iter()
            .filter(|&&id| matches!(self.metadata(id), Metadata::Node { distinct: true, .. }))
            .copied()
            .collect();
        let mut stack = Vec::new();
        for &root in ids {
            stack.push(Frame::Enter(root));
            while let Some(frame) = stack.pop() {
                match frame {
                    Frame::Enter(id) => {
                        if canonical.contains_key(id) {
                            continue;
                        }
                        if !matches!(self.metadata(id), Metadata::Node { .. }) {
                            match self.metadata(id) {
                                Metadata::Placeholder
                                | Metadata::String(_)
                                | Metadata::LocalValue { .. }
                                | Metadata::Debug(_)
                                | Metadata::Location { .. } => {
                                    canonical.insert(id, id);
                                }
                                Metadata::Value { value, .. } => {
                                    let key = self.metadata_value_key(
                                        *value,
                                        &mut constant_visiting,
                                        &mut constant_keys,
                                        &mut value_keys,
                                    );
                                    let target = *values.entry(key).or_insert(id);
                                    canonical.insert(id, target);
                                }
                                Metadata::Node { .. } => {
                                    unreachable!("node was checked above");
                                }
                            }
                            continue;
                        }
                        let metadata =
                            std::mem::replace(self.metadata.get_mut(id), Metadata::Placeholder);
                        let Metadata::Node { distinct, operands } = metadata else {
                            unreachable!("node was checked above");
                        };
                        if visiting[id.index()] {
                            *self.metadata.get_mut(id) = Metadata::Node { distinct, operands };
                            continue;
                        }
                        visiting[id.index()] = true;
                        let schedule = |child: MetadataId,
                                        stack: &mut Vec<Frame>,
                                        canonical: &CanonicalMap,
                                        visiting: &[bool]| {
                            if !canonical.contains_key(child) && !visiting[child.index()] {
                                stack.push(Frame::Enter(child));
                            }
                        };
                        match operands.as_slice() {
                            [] => stack.push(Frame::Finish(id, distinct, operands)),
                            [MetadataOperand::Inline(child)] | [MetadataOperand::Node(child)] => {
                                let child = *child;
                                stack.push(Frame::Finish(id, distinct, operands));
                                schedule(child, &mut stack, canonical, &visiting);
                            }
                            [MetadataOperand::Inline(a), MetadataOperand::Inline(b)]
                            | [MetadataOperand::Inline(a), MetadataOperand::Node(b)]
                            | [MetadataOperand::Node(a), MetadataOperand::Inline(b)]
                            | [MetadataOperand::Node(a), MetadataOperand::Node(b)] => {
                                let (a, b) = (*a, *b);
                                stack.push(Frame::Finish(id, distinct, operands));
                                schedule(b, &mut stack, canonical, &visiting);
                                schedule(a, &mut stack, canonical, &visiting);
                            }
                            _ => {
                                let children: Vec<MetadataId> = operands
                                    .iter()
                                    .filter_map(|operand| match operand {
                                        MetadataOperand::Inline(child)
                                        | MetadataOperand::Node(child) => Some(*child),
                                        MetadataOperand::Null => None,
                                    })
                                    .collect();
                                stack.push(Frame::Finish(id, distinct, operands));
                                for child in children.into_iter().rev() {
                                    schedule(child, &mut stack, canonical, &visiting);
                                }
                            }
                        }
                    }
                    Frame::Finish(id, distinct, mut operands) => {
                        visiting[id.index()] = false;
                        let distinct = distinct || distinct_nodes.contains(&id);
                        let original_key =
                            MetadataNodeKey::unresolved(&operands, order, id, &self.metadata);
                        let creation_order = order.get(id).unwrap_or(id.index());
                        let originally_self_referential = operands.iter().any(|operand| {
                            matches!(
                                operand,
                                MetadataOperand::Inline(child)
                                    | MetadataOperand::Node(child)
                                    if *child == id
                            )
                        });
                        for operand in &mut operands {
                            let (MetadataOperand::Inline(child) | MetadataOperand::Node(child)) =
                                operand
                            else {
                                continue;
                            };
                            *child = resolved_metadata_id(canonical, *child);
                        }
                        let self_referential = operands.iter().any(|operand| {
                            matches!(
                                operand,
                                MetadataOperand::Inline(child)
                                    | MetadataOperand::Node(child)
                                    if *child == id
                            )
                        });
                        let mut merge_valid_order = None;
                        let target = if distinct {
                            id
                        } else {
                            let mut target = match nodes.get(&original_key).copied() {
                                Some(existing) => {
                                    let existing = resolved_metadata_id(canonical, existing);
                                    if existing != id {
                                        merge_valid_order = Some(
                                            creation_order.max(order.get(existing).unwrap_or(0)),
                                        );
                                    }
                                    existing
                                }
                                None => {
                                    nodes.insert(original_key.clone(), id);
                                    id
                                }
                            };
                            if originally_self_referential || self_referential {
                                let key = MetadataNodeKey::new(
                                    &operands,
                                    canonical,
                                    order,
                                    id,
                                    &self.metadata,
                                );
                                match self_ref_nodes.get(&key).copied() {
                                    Some(existing) => {
                                        let existing = resolved_metadata_id(canonical, existing);
                                        target = existing;
                                        if let Some(entry) = nodes.get_mut(&original_key) {
                                            *entry = existing;
                                        }
                                    }
                                    None => {
                                        // A shared tuple may have been created before
                                        // one of its operand slots was substituted.
                                        // Project earlier raw operands to this node's
                                        // creation time before comparing identities.
                                        // Acyclic wrappers skip this projection entirely.
                                        if let Some(creation_operands) =
                                            raw_operands.get(&id).map(|raw| {
                                                Self::metadata_operands_at_order(
                                                    raw,
                                                    creation_order,
                                                    &redirect_times,
                                                    &historical_groups,
                                                    &external_redirects,
                                                    order,
                                                )
                                            })
                                        {
                                            let self_contained =
                                                creation_operands.iter().any(|operand| {
                                                    matches!(
                                                        operand,
                                                        MetadataOperand::Inline(child)
                                                            | MetadataOperand::Node(child)
                                                            if *child == id
                                                    )
                                                });
                                            let anchor = raw_operands.get(&id).and_then(|raw| {
                                                raw.iter().find_map(|operand| match operand {
                                                    MetadataOperand::Inline(child)
                                                    | MetadataOperand::Node(child)
                                                        if resolved_metadata_id(
                                                            canonical, *child,
                                                        ) == id =>
                                                    {
                                                        Some(*child)
                                                    }
                                                    _ => None,
                                                })
                                            });
                                            let indexed = anchor.filter(|anchor| {
                                                !redirect_times.contains_key(anchor)
                                                    && order.get(*anchor).is_none_or(
                                                        |anchor_order| {
                                                            anchor_order >= creation_order
                                                        },
                                                    )
                                            });
                                            let (candidate_raw, candidates_by_child) = fallback
                                                .get_or_insert_with(|| {
                                                    fallback_candidates(&raw_operands)
                                                });
                                            let candidates = match indexed {
                                                Some(anchor) => candidates_by_child
                                                    .get(&anchor)
                                                    .map(Vec::as_slice),
                                                None => Some(candidate_raw.as_slice()),
                                            };
                                            let candidate = candidates
                                                .unwrap_or(&[])
                                                .iter()
                                                .filter_map(|&(other, raw)| {
                                                    let other =
                                                        resolved_metadata_id(canonical, other);
                                                    if other == id
                                                        || order.get(other).is_none_or(
                                                            |candidate_order| {
                                                                candidate_order >= creation_order
                                                            },
                                                        )
                                                        || distinct_nodes.contains(&other)
                                                        || raw.iter().any(|operand| {
                                                            matches!(
                                                                operand,
                                                                MetadataOperand::Inline(child)
                                                                    | MetadataOperand::Node(child)
                                                                    if *child == other
                                                            )
                                                        })
                                                    {
                                                        return None;
                                                    }
                                                    // Projection only picks nodes defined
                                                    // before `creation_order`; a candidate
                                                    // with no such operand cannot produce a
                                                    // self-reference to the later node.
                                                    if self_contained
                                                        && !raw.iter().any(|operand| {
                                                            let child = match operand {
                                                                MetadataOperand::Inline(child)
                                                                | MetadataOperand::Node(child) => {
                                                                    *child
                                                                }
                                                                MetadataOperand::Null => {
                                                                    return false;
                                                                }
                                                            };
                                                            order.get(child).is_none_or(
                                                                |child_order| {
                                                                    child_order >= creation_order
                                                                },
                                                            )
                                                        })
                                                    {
                                                        return None;
                                                    }
                                                    let projected =
                                                        Self::metadata_operands_at_order(
                                                            raw,
                                                            creation_order,
                                                            &redirect_times,
                                                            &historical_groups,
                                                            &external_redirects,
                                                            order,
                                                        );
                                                    (projected == creation_operands)
                                                        .then_some(other)
                                                })
                                                .min_by_key(|other| {
                                                    order.get(*other).unwrap_or(usize::MAX)
                                                });
                                            if let Some(candidate) = candidate {
                                                target = candidate;
                                                merge_valid_order = Some(creation_order);
                                                // Stale representatives in `nodes`
                                                // resolve through `canonical` on
                                                // their next lookup.
                                                nodes.insert(original_key.clone(), candidate);
                                            }
                                        }
                                        self_ref_nodes.insert(key, target);
                                    }
                                }
                                if target != id {
                                    if let Metadata::Node { distinct, .. } =
                                        self.metadata.get_mut(target)
                                    {
                                        *distinct = true;
                                    }
                                    distinct_nodes.insert(target);
                                }
                            }
                            target
                        };
                        if target != id
                            && let Some(valid_order) = merge_valid_order
                        {
                            let first_redirect = !redirect_times.contains_key(&id);
                            redirect_times.entry(id).or_insert((target, valid_order));
                            if first_redirect {
                                note_external_redirect(
                                    &historical_groups,
                                    &mut external_redirects,
                                    canonical,
                                    id,
                                    target,
                                );
                            }
                        }
                        let node_distinct =
                            distinct || originally_self_referential || self_referential;
                        canonical.insert(id, target);
                        *self.metadata.get_mut(id) = Metadata::Node {
                            distinct: node_distinct,
                            operands,
                        };
                    }
                }
            }
        }
    }

    /// Returns metadata entries reachable from named roots and definitions.
    ///
    /// `uniquify_metadata` can leave superseded slots in the append-only
    /// arena; writers use this set to skip them.
    pub fn live_metadata(&self) -> FastHashSet<MetadataId> {
        self.ordered_metadata_with_live().1
    }

    /// Caches the metadata traversal for a verify-then-write pipeline.
    ///
    /// The module must not change structurally after this call. The writer
    /// only moves functions and metadata out temporarily and restores them.
    pub fn cache_metadata_liveness(&self) {
        let _ = self.metadata_liveness();
    }

    fn metadata_liveness(&self) -> &(Vec<MetadataId>, FastHashSet<MetadataId>) {
        self.metadata_liveness_cache
            .get_or_init(|| self.ordered_metadata_with_live())
    }

    pub fn live_metadata_ref(&self) -> &FastHashSet<MetadataId> {
        &self.metadata_liveness().1
    }

    pub fn live_metadata_in_order_ref(&self) -> &(Vec<MetadataId>, FastHashSet<MetadataId>) {
        self.metadata_liveness()
    }

    /// Returns the canonical order and the live set from a single traversal.
    pub fn live_metadata_in_order(&self) -> (Vec<MetadataId>, FastHashSet<MetadataId>) {
        self.ordered_metadata_with_live()
    }

    fn live_metadata_bitset_all(&self) -> Vec<bool> {
        let mut stack = Vec::new();
        for (_, roots) in &self.named_metadata {
            stack.extend(roots.iter().copied());
        }
        for (_, global) in self.globals.iter() {
            for attachment in global.metadata() {
                stack.push(attachment.node);
            }
        }
        for (_, function) in self.functions.iter() {
            for attachment in function.metadata() {
                stack.push(attachment.node);
            }
            for operand in [
                function.personality(),
                function.prefix(),
                function.prologue(),
            ]
            .into_iter()
            .flatten()
            {
                if let OperandKind::Metadata(id) = operand.kind() {
                    stack.push(id);
                }
            }
            for (inst_id, inst) in function.insts.iter() {
                let inst_metadata = function.inst_metadata.get(inst_id);
                stack.extend(inst_metadata.nodes());
                for record in inst_metadata.debug_records {
                    record.push_metadata_refs(&mut stack);
                }
                let data = match &inst.kind {
                    InstKind::Call { data, .. }
                    | InstKind::Invoke { data, .. }
                    | InstKind::CallBr { data, .. } => data,
                    _ => continue,
                };
                for arg in &data.args {
                    if let OperandKind::Metadata(id) = arg.kind() {
                        stack.push(id);
                    }
                }
                for bundle in &data.operand_bundles {
                    for input in &bundle.inputs {
                        if let OperandKind::Metadata(id) = input.kind() {
                            stack.push(id);
                        }
                    }
                }
            }
        }
        self.live_metadata_bitset(stack)
    }

    fn live_metadata_from_stack(&self, mut stack: Vec<MetadataId>) -> FastHashSet<MetadataId> {
        let mut live = FastHashSet::default();
        while let Some(id) = stack.pop() {
            if matches!(self.metadata(id), Metadata::LocalValue { .. }) {
                continue;
            }
            if !live.insert(id) {
                continue;
            }
            match self.metadata(id) {
                Metadata::Node { operands, .. } => {
                    for operand in operands {
                        if let MetadataOperand::Inline(child) | MetadataOperand::Node(child) =
                            operand
                        {
                            stack.push(*child);
                        }
                    }
                }
                Metadata::Debug(node) => node.push_metadata_refs(&mut stack),
                Metadata::Location { location, .. } => location.push_metadata_refs(&mut stack),
                _ => {}
            }
        }
        live
    }

    fn live_metadata_bitset(&self, mut stack: Vec<MetadataId>) -> Vec<bool> {
        let mut live = vec![false; self.metadata.len()];
        while let Some(id) = stack.pop() {
            if matches!(self.metadata(id), Metadata::LocalValue { .. }) {
                continue;
            }
            let index = id.index();
            if live[index] {
                continue;
            }
            live[index] = true;
            match self.metadata(id) {
                Metadata::Node { operands, .. } => {
                    for operand in operands {
                        if let MetadataOperand::Inline(child) | MetadataOperand::Node(child) =
                            operand
                        {
                            stack.push(*child);
                        }
                    }
                }
                Metadata::Debug(node) => node.push_metadata_refs(&mut stack),
                Metadata::Location { location, .. } => location.push_metadata_refs(&mut stack),
                _ => {}
            }
        }
        live
    }

    /// Returns one metadata entry.
    pub fn metadata(&self, id: MetadataId) -> &Metadata {
        self.metadata.get(id)
    }

    fn is_printable_metadata(&self, id: MetadataId) -> bool {
        match self.metadata(id) {
            Metadata::Node { .. } | Metadata::Location { .. } => true,
            Metadata::Debug(node) => !node.is_inline(),
            _ => false,
        }
    }

    fn push_printable_metadata_children(&self, id: MetadataId, stack: &mut Vec<MetadataId>) {
        match self.metadata(id) {
            Metadata::Node { operands, .. } => {
                for operand in operands.iter().rev() {
                    let (MetadataOperand::Node(child) | MetadataOperand::Inline(child)) = operand
                    else {
                        continue;
                    };
                    if self.is_printable_metadata(*child) {
                        stack.push(*child);
                    }
                }
            }
            Metadata::Debug(_) | Metadata::Location { .. } => {
                let start = stack.len();
                match self.metadata(id) {
                    Metadata::Debug(node) => node.push_metadata_refs(stack),
                    Metadata::Location { location, .. } => location.push_metadata_refs(stack),
                    _ => unreachable!("matched a debug entry"),
                }
                stack[start..].reverse();
                let mut write = start;
                for read in start..stack.len() {
                    if self.is_printable_metadata(stack[read]) {
                        stack[write] = stack[read];
                        write += 1;
                    }
                }
                stack.truncate(write);
            }
            _ => {}
        }
    }

    /// Metadata nodes in LLVM's printer order: depth-first from named roots,
    /// then remaining definitions in record order.
    pub fn ordered_metadata(&self) -> Vec<MetadataId> {
        self.ordered_metadata_with_live().0
    }

    fn ordered_metadata_with_live(&self) -> (Vec<MetadataId>, FastHashSet<MetadataId>) {
        let mut live_stack = Vec::new();
        let mut ordered = Vec::with_capacity(self.metadata_nodes.len());
        let mut seen = vec![false; self.metadata.len()];
        let mut stack = Vec::new();
        let mut global_roots = Vec::new();
        for id in self
            .ordered_globals()
            .into_iter()
            .chain(self.ordered_ifuncs())
        {
            for attachment in self.globals[id].metadata() {
                live_stack.push(attachment.node);
                if self.is_printable_metadata(attachment.node) {
                    global_roots.push(attachment.node);
                }
            }
        }
        stack.extend(global_roots.into_iter().rev());
        while let Some(id) = stack.pop() {
            if seen[id.index()] {
                continue;
            }
            seen[id.index()] = true;
            ordered.push(id);
            self.push_printable_metadata_children(id, &mut stack);
        }
        for (_, roots) in &self.named_metadata {
            live_stack.extend(roots.iter().copied());
            for root in roots.iter().rev() {
                if self.is_printable_metadata(*root) {
                    stack.push(*root);
                }
            }
            while let Some(id) = stack.pop() {
                if seen[id.index()] {
                    continue;
                }
                seen[id.index()] = true;
                ordered.push(id);
                self.push_printable_metadata_children(id, &mut stack);
            }
        }
        let mut function_roots = Vec::new();
        let mut refs = Vec::new();
        for id in self.ordered_functions() {
            let function = &self.functions[id];
            for attachment in function.metadata() {
                live_stack.push(attachment.node);
                if self.is_printable_metadata(attachment.node) {
                    function_roots.push(attachment.node);
                }
            }
            for operand in [
                function.personality(),
                function.prefix(),
                function.prologue(),
            ]
            .into_iter()
            .flatten()
            {
                if let OperandKind::Metadata(id) = operand.kind() {
                    live_stack.push(id);
                }
            }
            for (inst_id, inst) in function.insts.iter() {
                let inst_metadata = function.inst_metadata.get(inst_id);
                live_stack.extend(inst_metadata.nodes());
                for record in inst_metadata.debug_records {
                    refs.clear();
                    record.push_metadata_refs(&mut refs);
                    live_stack.extend(refs.iter().copied());
                    for &id in &refs {
                        if self.is_printable_metadata(id) {
                            function_roots.push(id);
                        }
                    }
                }
                let call_data = match &inst.kind {
                    InstKind::Call { data, .. }
                    | InstKind::Invoke { data, .. }
                    | InstKind::CallBr { data, .. } => Some(data),
                    _ => None,
                };
                let intrinsic = call_data.is_some_and(|data| {
                    matches!(
                        data.callee.kind(),
                        OperandKind::Function(callee)
                            if self.name(self.functions[callee].name).starts_with("llvm.")
                    )
                });
                // LLVM numbers intrinsic metadata operands before attachments,
                // debug nodes included (MetadataNodeVisitor visits any MDNode).
                if intrinsic && let Some(data) = call_data {
                    for arg in &data.args {
                        if let OperandKind::Metadata(id) = arg.kind() {
                            live_stack.push(id);
                            if self.is_printable_metadata(id) {
                                function_roots.push(id);
                            }
                        }
                    }
                }
                // `!dbg` first, as the printer orders attachments.
                for node in inst_metadata.nodes() {
                    live_stack.push(node);
                    if self.is_printable_metadata(node) {
                        function_roots.push(node);
                    }
                }
                let Some(data) = call_data else {
                    continue;
                };
                if !intrinsic {
                    for arg in &data.args {
                        if let OperandKind::Metadata(id) = arg.kind() {
                            live_stack.push(id);
                            if matches!(self.metadata(id), Metadata::Node { .. }) {
                                function_roots.push(id);
                            }
                        }
                    }
                }
                for bundle in &data.operand_bundles {
                    for input in &bundle.inputs {
                        if let OperandKind::Metadata(id) = input.kind() {
                            live_stack.push(id);
                            if matches!(self.metadata(id), Metadata::Node { .. }) {
                                function_roots.push(id);
                            }
                        }
                    }
                }
            }
        }
        let live = self.live_metadata_from_stack(live_stack);
        stack.extend(function_roots.into_iter().rev());
        while let Some(id) = stack.pop() {
            if seen[id.index()] {
                continue;
            }
            seen[id.index()] = true;
            ordered.push(id);
            self.push_printable_metadata_children(id, &mut stack);
        }
        for id in &self.metadata_nodes {
            if !live.contains(id) || seen[id.index()] {
                continue;
            }
            seen[id.index()] = true;
            if self.is_printable_metadata(*id)
                || matches!(
                    self.metadata(*id),
                    Metadata::String(_) | Metadata::Value { .. }
                )
            {
                ordered.push(*id);
            }
        }
        // Number inline tuples behind unrooted definitions without moving the
        // definitions themselves.
        let mut inline = Vec::new();
        for id in &self.metadata_nodes {
            let Metadata::Node { operands, .. } = self.metadata(*id) else {
                continue;
            };
            for operand in operands.iter().rev() {
                if let MetadataOperand::Inline(child) = operand
                    && live.contains(child)
                    && self.is_printable_metadata(*child)
                {
                    inline.push(*child);
                }
            }
        }
        while let Some(id) = inline.pop() {
            if seen[id.index()] {
                continue;
            }
            seen[id.index()] = true;
            ordered.push(id);
            self.push_printable_metadata_children(id, &mut inline);
        }
        // LLVM prints every node it reaches as `!N` (only DIExpression and
        // DIArgList go inline), giving nodes no walk visited the IDs after
        // the visited ones in creation order (MetadataIDRenumberer). A debug
        // node behind an unrooted tuple would otherwise print inline, and
        // forever if it refers to itself.
        for (id, _) in self.metadata.iter() {
            if !seen[id.index()] && live.contains(&id) && self.is_printable_metadata(id) {
                seen[id.index()] = true;
                ordered.push(id);
            }
        }
        (ordered, live)
    }

    /// Records a named struct type in definition order, once. Searching
    /// `named_types` for each definition was quadratic in their number.
    pub fn register_named_type(&mut self, id: TypeId) {
        if self.named_type_set.len() != self.named_types.len() {
            // Someone pushed to `named_types` directly.
            self.named_type_set = self.named_types.iter().copied().collect();
        }
        if self.named_type_set.insert(id) {
            self.named_types.push(id);
        }
    }

    /// Adds named metadata, rejecting a duplicate name.
    pub fn add_named_metadata(&mut self, name: Symbol, nodes: Vec<MetadataId>) -> bool {
        self.named_metadata.insert(name, nodes)
    }

    /// Returns the integer value of a `llvm.module.flags` entry.
    pub(crate) fn module_flag_value(&self, key: &[u8]) -> Option<u128> {
        for (name, roots) in &self.named_metadata {
            if self.name(*name) != "llvm.module.flags" {
                continue;
            }
            for root in roots {
                let Metadata::Node { operands, .. } = self.metadata(*root) else {
                    continue;
                };
                if operands.len() < 3 {
                    continue;
                }
                let key_id = match operands[1] {
                    MetadataOperand::Inline(key) | MetadataOperand::Node(key) => key,
                    MetadataOperand::Null => continue,
                };
                let Metadata::String(flag_key) = self.metadata(key_id) else {
                    continue;
                };
                if flag_key.as_ref() != key {
                    continue;
                }
                let value = match operands[2] {
                    MetadataOperand::Inline(value) | MetadataOperand::Node(value) => value,
                    MetadataOperand::Null => continue,
                };
                if let Metadata::Value { value, .. } = self.metadata(value)
                    && let ConstKind::Int(bits) = self.constant(*value).kind
                {
                    return Some(bits);
                }
            }
        }
        None
    }

    /// Returns the `"Debug Info Version"` module flag, if present.
    pub fn debug_info_version(&self) -> Option<u128> {
        self.module_flag_value(b"Debug Info Version")
    }

    /// `Module::getSemanticInterposition`.
    pub(crate) fn semantic_interposition(&self) -> bool {
        self.module_flag_value(b"SemanticInterposition")
            .is_some_and(|value| value != 0)
    }

    fn function_is_dso_local(&self, function: &Function) -> bool {
        function.dso_local
            || matches!(function.linkage, Linkage::Private | Linkage::Internal)
            || (function.visibility.implies_dso_local() && function.linkage != Linkage::ExternWeak)
    }

    /// `GlobalValue::isInterposable(/*CheckNoIPA=*/false)`, as the verifier
    /// asks it of a callee: `noipa` does not prevent inlining.
    pub(crate) fn function_is_interposable(
        &self,
        function: &Function,
        semantic_interposition: bool,
    ) -> bool {
        function.linkage.is_interposable()
            || (!self.function_is_dso_local(function) && semantic_interposition)
    }

    /// Inserts the external-linkage GUID that newer `cfi.functions` entries
    /// carry between the linkage byte and the type-id node.
    pub fn upgrade_cfi_functions_metadata(&mut self) {
        let Some((_, roots)) = self
            .named_metadata
            .iter()
            .find(|(name, _)| self.name(*name) == "cfi.functions")
        else {
            return;
        };
        let roots = roots.clone();
        let has_guid = roots.first().is_some_and(|root| {
            matches!(
                self.metadata(*root),
                Metadata::Node { operands, .. }
                    if operands.len() >= 3
                        && matches!(
                            operands[2],
                            MetadataOperand::Inline(id) | MetadataOperand::Node(id)
                                if matches!(
                                    self.metadata(id),
                                    Metadata::Value { ty, .. }
                                        if matches!(self.types.get(*ty), Type::Int(64))
                                )
                        )
            )
        });
        if has_guid {
            return;
        }
        let i64_ty = self.types.int(64);
        for root in roots {
            let (name, mut operands) = match self.metadata(root) {
                Metadata::Node { operands, .. } if operands.len() >= 2 => {
                    let name = match operands[0] {
                        MetadataOperand::Inline(id) | MetadataOperand::Node(id) => {
                            match self.metadata(id) {
                                Metadata::String(bytes) => Some(bytes.clone()),
                                _ => None,
                            }
                        }
                        MetadataOperand::Null => None,
                    };
                    let Some(name) = name else { continue };
                    (name, operands.clone())
                }
                _ => continue,
            };
            let name = name.strip_prefix(&[1]).unwrap_or(&name);
            let guid = crate::summary::guid(&String::from_utf8_lossy(name));
            let constant = self.add_constant(Constant {
                ty: i64_ty,
                kind: ConstKind::Int(u128::from(guid)),
            });
            let value = self.add_metadata_value(i64_ty, constant);
            operands.insert(2, MetadataOperand::Node(value));
            if let Metadata::Node {
                operands: node_operands,
                ..
            } = &mut self.metadata[root]
            {
                *node_operands = operands;
            }
        }
    }

    /// Drops debug info when the module does not declare a valid version.
    ///
    /// LLVM warns and discards all debug info in this case. Keeping it would
    /// emit bitcode that the C++ reader rejects. Text input may omit the flag
    /// while still carrying intentionally invalid attachments that the
    /// verifier must reject, so only bitcode readers treat a missing flag as
    /// invalid.
    fn debug_info_has_issues(&self) -> bool {
        let debug_cu_roots: FastHashSet<MetadataId> = self
            .named_metadata
            .iter()
            .filter(|(name, _)| self.name(*name) == "llvm.dbg.cu")
            .flat_map(|(_, roots)| roots.iter().copied())
            .collect();
        for (name, _) in &self.named_metadata {
            let name = self.name(*name);
            if name.starts_with("llvm.dbg.") && name != "llvm.dbg.cu" {
                return true;
            }
        }
        let live = self.live_metadata_bitset_all();
        let semantic_interposition = self.semantic_interposition();
        for (id, metadata) in self.metadata.iter() {
            if !live[id.index()] {
                continue;
            }
            if let Metadata::Debug(node) = metadata {
                if matches!(node.kind, crate::debug::DebugKind::CompileUnit { .. })
                    && !debug_cu_roots.contains(&id)
                {
                    return true;
                }
                match &node.kind {
                    crate::debug::DebugKind::Expression { elements }
                        if !crate::verify::valid_di_expression(elements) =>
                    {
                        return true;
                    }
                    crate::debug::DebugKind::CompositeType { flags, .. }
                        if flags & (1 << 4) != 0 =>
                    {
                        return true;
                    }
                    _ => {}
                }
            }
        }
        let local_scope = |id: MetadataId| {
            matches!(
                self.metadata(id),
                Metadata::Debug(node)
                    if matches!(
                        node.kind,
                        crate::debug::DebugKind::Subprogram { .. }
                            | crate::debug::DebugKind::LexicalBlock { .. }
                            | crate::debug::DebugKind::LexicalBlockFile { .. }
                            | crate::debug::DebugKind::Label { .. }
                    )
            )
        };
        let metadata_list = |id: MetadataId| {
            let Metadata::Node { operands, .. } = self.metadata(id) else {
                return Vec::new();
            };
            operands
                .iter()
                .filter_map(|operand| match operand {
                    MetadataOperand::Inline(child) | MetadataOperand::Node(child) => Some(*child),
                    MetadataOperand::Null => None,
                })
                .collect::<Vec<_>>()
        };
        let metadata_has_null = |id: MetadataId| {
            let Metadata::Node { operands, .. } = self.metadata(id) else {
                return false;
            };
            operands
                .iter()
                .any(|operand| matches!(operand, MetadataOperand::Null))
        };
        let is_type = |id: MetadataId| {
            matches!(
                self.metadata(id),
                Metadata::Debug(node) if node.kind.is_type()
            )
        };
        let is_subrange_bound = |id: MetadataId| {
            matches!(
                self.metadata(id),
                Metadata::Debug(node)
                    if matches!(
                        node.kind,
                        crate::debug::DebugKind::LocalVariable { .. }
                            | crate::debug::DebugKind::Expression { .. }
                    )
            ) || matches!(
                self.metadata(id),
                Metadata::Value { ty, value }
                    if matches!(self.types.get(*ty), Type::Int(_))
                        && matches!(
                            self.constant(*value).kind,
                            crate::constant::ConstKind::Int(_)
                        )
            )
        };
        let file_of = |kind: &crate::debug::DebugKind| match kind {
            crate::debug::DebugKind::BasicType { file, .. }
            | crate::debug::DebugKind::Subprogram { file, .. }
            | crate::debug::DebugKind::LocalVariable { file, .. }
            | crate::debug::DebugKind::LexicalBlock { file, .. }
            | crate::debug::DebugKind::LexicalBlockFile { file, .. }
            | crate::debug::DebugKind::Label { file, .. }
            | crate::debug::DebugKind::ImportedEntity { file, .. }
            | crate::debug::DebugKind::GlobalVariable { file, .. }
            | crate::debug::DebugKind::DerivedType { file, .. }
            | crate::debug::DebugKind::CompositeType { file, .. }
            | crate::debug::DebugKind::FixedPointType { file, .. }
            | crate::debug::DebugKind::SubrangeType { file, .. }
            | crate::debug::DebugKind::CommonBlock { file, .. }
            | crate::debug::DebugKind::Module { file, .. }
            | crate::debug::DebugKind::ObjCProperty { file, .. } => *file,
            _ => None,
        };
        let line_of = |kind: &crate::debug::DebugKind| match kind {
            crate::debug::DebugKind::BasicType { line, .. }
            | crate::debug::DebugKind::Subprogram { line, .. }
            | crate::debug::DebugKind::LocalVariable { line, .. }
            | crate::debug::DebugKind::LexicalBlock { line, .. }
            | crate::debug::DebugKind::Label { line, .. }
            | crate::debug::DebugKind::ImportedEntity { line, .. }
            | crate::debug::DebugKind::GlobalVariable { line, .. }
            | crate::debug::DebugKind::DerivedType { line, .. }
            | crate::debug::DebugKind::CompositeType { line, .. }
            | crate::debug::DebugKind::FixedPointType { line, .. }
            | crate::debug::DebugKind::SubrangeType { line, .. }
            | crate::debug::DebugKind::CommonBlock { line, .. }
            | crate::debug::DebugKind::Module { line, .. }
            | crate::debug::DebugKind::ObjCProperty { line, .. } => *line,
            _ => 0,
        };
        let mut location_scopes: Option<LocationScopes> = None;
        for root in &debug_cu_roots {
            if !matches!(
                self.metadata(*root),
                Metadata::Debug(node)
                    if matches!(node.kind, crate::debug::DebugKind::CompileUnit { .. })
            ) {
                return true;
            }
        }
        let mut attach_stack: Vec<MetadataId> = Vec::new();
        let mut attach_visited: FastHashSet<MetadataId> = FastHashSet::default();
        let mut interposable: FastHashMap<FuncId, bool> = FastHashMap::default();
        // A callee may be called many times; find its debug subprogram once.
        let mut dbg_subprograms: FastHashMap<FuncId, bool> = FastHashMap::default();
        for (_, function) in self.functions.iter() {
            let function_sp = function
                .metadata()
                .iter()
                .find(|attachment| attachment.kind == "dbg")
                .and_then(|attachment| match self.metadata(attachment.node) {
                    Metadata::Debug(node)
                        if matches!(node.kind, crate::debug::DebugKind::Subprogram { .. }) =>
                    {
                        Some(attachment.node)
                    }
                    _ => None,
                });
            let Some(function_sp) = function_sp else {
                continue;
            };
            let mut swiftasync_params: Option<Vec<bool>> = None;
            for (inst_id, inst) in function.insts.iter() {
                let inst_metadata = function.inst_metadata.get(inst_id);
                for record in inst_metadata.debug_records {
                    let Some(expression) = record.expression else {
                        continue;
                    };
                    let has_entry_value = matches!(
                        self.metadata(expression),
                        Metadata::Debug(node)
                            if matches!(
                                &node.kind,
                                crate::debug::DebugKind::Expression { elements }
                                    if elements.first() == Some(&0x1003)
                            )
                    );
                    if !has_entry_value {
                        continue;
                    }
                    let valid = match record.location.map(|id| self.metadata(id)) {
                        Some(Metadata::LocalValue { local, .. }) => {
                            let index = *local as usize;
                            index < function.param_count()
                                && swiftasync_params
                                    .get_or_insert_with(|| {
                                        (0..function.param_count())
                                            .map(|index| {
                                                function
                                                    .param_attrs(index)
                                                    .iter()
                                                    .any(|attr| attr.0.contains("swiftasync"))
                                            })
                                            .collect()
                                    })
                                    .get(index)
                                    .copied()
                                    .unwrap_or(false)
                        }
                        Some(Metadata::Value { value, .. }) => matches!(
                            self.constant(*value).kind,
                            ConstKind::Undef | ConstKind::Poison
                        ),
                        _ => false,
                    };
                    if !valid {
                        return true;
                    }
                }
                let call_data = match &inst.kind {
                    crate::inst::InstKind::Call { data, .. }
                    | crate::inst::InstKind::Invoke { data, .. }
                    | crate::inst::InstKind::CallBr { data, .. } => Some(data),
                    _ => None,
                };
                if let Some(data) = call_data
                    && inst_metadata.debug_loc.is_none()
                    && let OperandKind::Function(callee_id) = data.callee.kind()
                {
                    let callee = &self.functions[callee_id];
                    let is_interposable = *interposable.entry(callee_id).or_insert_with(|| {
                        self.function_is_interposable(callee, semantic_interposition)
                    });
                    let has_dbg_subprogram =
                        *dbg_subprograms.entry(callee_id).or_insert_with(|| {
                            callee.metadata().iter().any(|attachment| {
                                attachment.kind == "dbg"
                                    && matches!(
                                        self.metadata(attachment.node),
                                        Metadata::Debug(node)
                                            if matches!(
                                                node.kind,
                                                crate::debug::DebugKind::Subprogram { .. }
                                            )
                                    )
                            })
                        });
                    if !callee.is_declaration && !is_interposable && has_dbg_subprogram {
                        return true;
                    }
                }
                for (kind, node) in inst_metadata.attachments() {
                    if kind == "DIAssignID"
                        && !matches!(
                            inst.kind,
                            crate::inst::InstKind::Store { .. }
                                | crate::inst::InstKind::Alloca { .. }
                        )
                        && !matches!(
                            &inst.kind,
                            crate::inst::InstKind::Call { data, .. }
                                if matches!(
                                    data.callee.kind(),
                                    OperandKind::Function(callee)
                                        if self.name(self.functions[callee].name)
                                            .starts_with("llvm.")
                                )
                        )
                    {
                        return true;
                    }
                    // Only a `!dbg` location can fail this walk; a tuple's
                    // location children are ignored for every other kind.
                    if kind != crate::inst::DEBUG_LOC_KIND {
                        continue;
                    }
                    attach_stack.clear();
                    attach_stack.push(node);
                    attach_visited.clear_for_reuse();
                    while let Some(id) = attach_stack.pop() {
                        if !attach_visited.insert(id) {
                            continue;
                        }
                        match self.metadata(id) {
                            Metadata::Location { .. } => {
                                if kind == crate::inst::DEBUG_LOC_KIND
                                    && !location_scopes
                                        .get_or_insert_with(|| LocationScopes::new(self))
                                        .location_in_function(self, id, function_sp)
                                {
                                    return true;
                                }
                            }
                            Metadata::Node { operands, .. } => {
                                for operand in operands {
                                    match operand {
                                        MetadataOperand::Inline(child)
                                        | MetadataOperand::Node(child) => attach_stack.push(*child),
                                        MetadataOperand::Null => {}
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        for (id, metadata) in self.metadata.iter() {
            if !live[id.index()] {
                continue;
            }
            let node = match metadata {
                Metadata::Debug(node) => node,
                Metadata::Location { location, .. } => {
                    let Some(scope) = location.scope else {
                        return true;
                    };
                    if !local_scope(scope) {
                        return true;
                    }
                    if location
                        .inlined_at
                        .is_some_and(|id| !matches!(self.metadata(id), Metadata::Location { .. }))
                    {
                        return true;
                    }
                    continue;
                }
                _ => continue,
            };
            if let Some(file) = file_of(&node.kind)
                && !matches!(
                    self.metadata(file),
                    Metadata::Debug(node) if matches!(node.kind, crate::debug::DebugKind::File { .. })
                )
            {
                return true;
            }
            if line_of(&node.kind) != 0
                && file_of(&node.kind).is_none()
                && (node.kind.is_type()
                    || matches!(node.kind, crate::debug::DebugKind::Subprogram { .. }))
            {
                return true;
            }
            match &node.kind {
                crate::debug::DebugKind::DerivedType {
                    base_type: Some(base_type),
                    ..
                }
                | crate::debug::DebugKind::CompositeType {
                    base_type: Some(base_type),
                    ..
                } => {
                    if !is_type(*base_type) {
                        return true;
                    }
                }
                crate::debug::DebugKind::Subrange {
                    count,
                    lower_bound,
                    upper_bound,
                    stride,
                }
                | crate::debug::DebugKind::GenericSubrange {
                    count,
                    lower_bound,
                    upper_bound,
                    stride,
                } => {
                    for value in [count, lower_bound, upper_bound, stride]
                        .into_iter()
                        .flatten()
                    {
                        if !is_subrange_bound(*value) {
                            return true;
                        }
                    }
                }
                crate::debug::DebugKind::GlobalVariable {
                    ty, is_definition, ..
                } => {
                    if *is_definition && ty.is_none() {
                        return true;
                    }
                    if let Some(ty) = ty
                        && !is_type(*ty)
                    {
                        return true;
                    }
                }
                crate::debug::DebugKind::File {
                    checksum_kind,
                    checksum,
                    ..
                } => {
                    if *checksum_kind != 0 {
                        let expected = match *checksum_kind {
                            1 => 32,
                            2 => 40,
                            3 => 64,
                            _ => return true,
                        };
                        let Some(checksum) = *checksum else {
                            return true;
                        };
                        let Metadata::String(text) = self.metadata(checksum) else {
                            return true;
                        };
                        if text.len() != expected || !text.iter().all(u8::is_ascii_hexdigit) {
                            return true;
                        }
                    }
                }
                crate::debug::DebugKind::CompileUnit {
                    globals,
                    retained_types,
                    enums,
                    ..
                } => {
                    if let Some(globals) = *globals {
                        if metadata_has_null(globals) {
                            return true;
                        }
                        for id in metadata_list(globals) {
                            if !matches!(
                                self.metadata(id),
                                Metadata::Debug(node)
                                    if matches!(
                                        node.kind,
                                        crate::debug::DebugKind::GlobalVariableExpression { .. }
                                    )
                            ) {
                                return true;
                            }
                        }
                    }
                    if let Some(retained_types) = *retained_types {
                        if metadata_has_null(retained_types) {
                            return true;
                        }
                        for id in metadata_list(retained_types) {
                            let is_retained_subprogram = matches!(
                                self.metadata(id),
                                Metadata::Debug(node)
                                    if matches!(
                                        node.kind,
                                        crate::debug::DebugKind::Subprogram { sp_flags, .. }
                                            if sp_flags & (1 << 3) == 0
                                    )
                            );
                            if !is_type(id) && !is_retained_subprogram {
                                return true;
                            }
                        }
                    }
                    if let Some(enums) = *enums {
                        if metadata_has_null(enums) {
                            return true;
                        }
                        for id in metadata_list(enums) {
                            let Metadata::Debug(node) = self.metadata(id) else {
                                return true;
                            };
                            let crate::debug::DebugKind::CompositeType { tag, scope, .. } =
                                node.kind
                            else {
                                return true;
                            };
                            if tag != 0x04 || scope.is_some_and(local_scope) {
                                return true;
                            }
                        }
                    }
                }
                crate::debug::DebugKind::Subprogram {
                    ty,
                    unit,
                    sp_flags,
                    declaration,
                    containing_type,
                    thrown_types,
                    ..
                } => {
                    let definition = *sp_flags & (1 << 3) != 0;
                    if definition && unit.is_none() {
                        return true;
                    }
                    if !definition && unit.is_some() {
                        return true;
                    }
                    if !definition && declaration.is_some() {
                        return true;
                    }
                    if containing_type.is_some_and(|id| !is_type(id)) {
                        return true;
                    }
                    let Some(ty) = *ty else {
                        return true;
                    };
                    if !matches!(
                        self.metadata(ty),
                        Metadata::Debug(node)
                            if matches!(node.kind, crate::debug::DebugKind::SubroutineType { .. })
                    ) {
                        return true;
                    }
                    if let Some(thrown_types) = *thrown_types {
                        for id in metadata_list(thrown_types) {
                            if !is_type(id) {
                                return true;
                            }
                        }
                    }
                }
                crate::debug::DebugKind::GlobalVariableExpression { variable, .. } => {
                    let Some(variable) = *variable else {
                        return true;
                    };
                    if !matches!(
                        self.metadata(variable),
                        Metadata::Debug(node)
                            if matches!(
                                node.kind,
                                crate::debug::DebugKind::GlobalVariable { .. }
                            )
                    ) {
                        return true;
                    }
                }
                crate::debug::DebugKind::CompositeType {
                    flags, elements, ..
                } if *flags & (1 << 11) != 0 => {
                    let Some(elements) = *elements else {
                        return true;
                    };
                    let elements = metadata_list(elements);
                    if elements.len() != 1
                        || !matches!(
                            self.metadata(elements[0]),
                            Metadata::Debug(node)
                                if matches!(
                                    node.kind,
                                    crate::debug::DebugKind::Subrange { .. }
                                        | crate::debug::DebugKind::GenericSubrange { .. }
                                )
                        )
                    {
                        return true;
                    }
                }
                crate::debug::DebugKind::DerivedType { tag, base_type, .. } if *tag == 0x20 => {
                    let Some(base_type) = *base_type else {
                        return true;
                    };
                    if !matches!(
                        self.metadata(base_type),
                        Metadata::Debug(node)
                            if matches!(
                                node.kind,
                                crate::debug::DebugKind::DerivedType { tag: 0x0f, .. }
                            )
                    ) {
                        return true;
                    }
                }
                _ => {}
            }
        }
        for (_, function) in self.functions.iter() {
            for attachment in function.metadata() {
                if attachment.kind == "dbg"
                    && !matches!(
                        self.metadata(attachment.node),
                        Metadata::Debug(node)
                            if node.distinct
                                && matches!(
                                    node.kind,
                                    crate::debug::DebugKind::Subprogram { .. }
                                )
                    )
                {
                    return true;
                }
            }
        }
        for (_, global) in self.globals.iter() {
            for attachment in global.metadata() {
                if attachment.kind == "dbg"
                    && !matches!(
                        self.metadata(attachment.node),
                        Metadata::Debug(node)
                            if matches!(
                                node.kind,
                                crate::debug::DebugKind::GlobalVariableExpression { .. }
                            )
                    )
                {
                    return true;
                }
            }
        }
        for (_, metadata) in self.metadata.iter() {
            let Metadata::Debug(node) = metadata else {
                continue;
            };
            let crate::debug::DebugKind::CompileUnit { imports, .. } = &node.kind else {
                continue;
            };
            if let Some(imports) = *imports {
                for id in metadata_list(imports) {
                    let Metadata::Debug(node) = self.metadata(id) else {
                        continue;
                    };
                    let crate::debug::DebugKind::ImportedEntity { scope, .. } = node.kind else {
                        continue;
                    };
                    if scope.is_some_and(local_scope) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Drops `#dbg_*` variable records whose variable is not a
    /// `DILocalVariable`. LLVM's parser discards these instead of keeping a
    /// record with a null or unrelated metadata operand.
    pub fn drop_invalid_debug_records(&mut self) {
        let function_ids: Vec<FuncId> = self.functions.iter().map(|(id, _)| id).collect();
        for fid in function_ids {
            let inst_metadata = &self.functions[fid].inst_metadata;
            let inst_ids: Vec<InstId> = inst_metadata
                .ids()
                .filter(|&id| !inst_metadata.debug_records(id).is_empty())
                .collect();
            for iid in inst_ids {
                let keep: Vec<crate::debug::DebugRecord> = self.functions[fid]
                    .inst_metadata
                    .debug_records(iid)
                    .iter()
                    .filter(|record| {
                        // A record from a legacy call without a location.
                        record.debug_loc.is_some()
                            && (record.kind == crate::debug::DebugRecordKind::Label
                                || record.variable.is_some_and(|variable| {
                                    matches!(
                                        self.metadata(variable),
                                        Metadata::Debug(node)
                                            if matches!(
                                                node.kind,
                                                crate::debug::DebugKind::LocalVariable { .. }
                                            )
                                    )
                                }))
                    })
                    .cloned()
                    .collect();
                self.functions[fid]
                    .inst_metadata
                    .set_debug_records(iid, keep);
            }
        }
    }

    fn is_debug_location(&self, id: MetadataId) -> bool {
        matches!(self.metadata(id), Metadata::Location { .. })
    }

    /// Whether a `DILocation` is reachable from `root` through metadata
    /// tuples, as `isDILocationReachable` finds. One `Visited` set per root
    /// visits each node once; a node met again while it is being walked
    /// counts as not reaching one, so an answer can depend on the root:
    /// `second` in `first -> second -> first -> location` is false from
    /// `first` but true from `second`.
    ///
    /// A node is kept as location-free across roots only when its walk met
    /// no node above it still being walked (its low link is its own
    /// order): then nothing reachable from it reaches a location, from any
    /// root. Nodes `processed` by an earlier strip are not walked again: a
    /// dropped one (false) held only locations, and a kept one (true) has
    /// none left.
    fn reaches_debug_location(
        &self,
        root: MetadataId,
        reach: &mut Reachability,
        processed: &FastHashMap<MetadataId, bool>,
    ) -> bool {
        let len = self.metadata.len();
        if reach.visited.len() < len {
            reach.visited.resize(len, 0);
            reach.reachable.resize(len, 0);
            reach.on_stack.resize(len, 0);
            reach.order.resize(len, 0);
            reach.low.resize(len, 0);
            reach.location_free.resize(len, false);
        }
        reach.generation = reach.generation.wrapping_add(1);
        if reach.generation == 0 {
            reach.visited.fill(0);
            reach.reachable.fill(0);
            reach.on_stack.fill(0);
            reach.generation = 1;
        }
        let generation = reach.generation;
        match self.metadata(root) {
            Metadata::Location { .. } => return true,
            Metadata::Node { .. } => {}
            _ => return false,
        }
        if reach.location_free[root.index()] {
            return false;
        }
        let mut next_order = 0u32;
        let mut enter = |reach: &mut Reachability, id: MetadataId| {
            let index = id.index();
            reach.visited[index] = generation;
            reach.on_stack[index] = generation;
            reach.order[index] = next_order;
            reach.low[index] = next_order;
            next_order += 1;
        };
        // (node, next operand); a child marks its parent when it reaches one.
        let mut stack = vec![(root, 0usize)];
        enter(reach, root);
        while let Some(&(id, next)) = stack.last() {
            let index = id.index();
            let Metadata::Node { operands, .. } = self.metadata(id) else {
                unreachable!("only tuples are walked");
            };
            let Some(operand) = operands.get(next) else {
                stack.pop();
                reach.on_stack[index] = 0;
                let reaches = reach.reachable[index] == generation;
                if !reaches && reach.low[index] == reach.order[index] {
                    reach.location_free[index] = true;
                }
                if let Some(&(parent, _)) = stack.last() {
                    if reaches {
                        reach.reachable[parent.index()] = generation;
                    }
                    reach.low[parent.index()] = reach.low[parent.index()].min(reach.low[index]);
                }
                continue;
            };
            if let Some(top) = stack.last_mut() {
                top.1 += 1;
            }
            let (MetadataOperand::Inline(child) | MetadataOperand::Node(child)) = *operand else {
                continue;
            };
            let child_index = child.index();
            match self.metadata(child) {
                Metadata::Location { .. } => {
                    reach.reachable[index] = generation;
                }
                Metadata::Node { .. } => {
                    if reach.location_free[child_index] {
                        continue;
                    }
                    match processed.get(&child) {
                        Some(false) => {
                            reach.reachable[child_index] = generation;
                            reach.reachable[index] = generation;
                            continue;
                        }
                        Some(true) => continue,
                        None => {}
                    }
                    if reach.reachable[child_index] == generation {
                        reach.reachable[index] = generation;
                    } else if reach.on_stack[child_index] == generation {
                        reach.low[index] = reach.low[index].min(reach.order[child_index]);
                    } else if reach.visited[child_index] == generation {
                        reach.low[index] = reach.low[index].min(reach.low[child_index]);
                    } else {
                        enter(reach, child);
                        stack.push((child, 0));
                    }
                }
                _ => {}
            }
        }
        reach.reachable[root.index()] == generation
    }

    /// Removes debug locations from one loop-metadata graph.
    ///
    /// Returns false when no optimization hint remains and the attachment
    /// should be dropped, matching `stripDebugLocFromLoopID`.
    fn strip_loop_debug_locations(
        &mut self,
        id: MetadataId,
        processed: &mut FastHashMap<MetadataId, bool>,
        visiting: &mut FastHashSet<MetadataId>,
        reach: &mut Reachability,
    ) -> bool {
        if let Some(&has_hint) = processed.get(&id) {
            return has_hint;
        }
        // stripDebugLocFromLoopID returns a loop ID that reaches no debug
        // location unchanged, and stripLoopMDLoc keeps such an operand.
        if !self.reaches_debug_location(id, reach, processed) {
            processed.insert(id, true);
            return true;
        }
        struct Frame {
            id: MetadataId,
            distinct: bool,
            operands: Vec<MetadataOperand>,
            index: usize,
            kept: Vec<MetadataOperand>,
            has_hint: bool,
            parent_operand: Option<MetadataOperand>,
        }
        let (distinct, operands) = match self.metadata(id) {
            Metadata::Node { distinct, operands } => (*distinct, operands.clone()),
            _ => {
                processed.insert(id, false);
                return false;
            }
        };
        visiting.insert(id);
        let mut stack = vec![Frame {
            id,
            distinct,
            index: 0,
            kept: Vec::with_capacity(operands.len()),
            operands,
            has_hint: false,
            parent_operand: None,
        }];
        let mut returned: Option<(bool, MetadataOperand)> = None;
        loop {
            let top = stack.len() - 1;
            if let Some((keep, operand)) = returned.take() {
                if keep {
                    stack[top].kept.push(operand);
                    stack[top].has_hint = true;
                }
                continue;
            }
            if stack[top].index == stack[top].operands.len() {
                let frame = stack.pop().expect("frame");
                visiting.remove(&frame.id);
                processed.insert(frame.id, frame.has_hint);
                if frame.has_hint {
                    *self.metadata.get_mut(frame.id) = Metadata::Node {
                        distinct: frame.distinct,
                        operands: frame.kept,
                    };
                }
                let Some(operand) = frame.parent_operand else {
                    return frame.has_hint;
                };
                returned = Some((frame.has_hint, operand));
                continue;
            }
            let operand = stack[top].operands[stack[top].index].clone();
            stack[top].index += 1;
            let child = match &operand {
                MetadataOperand::Null => {
                    stack[top].kept.push(operand);
                    continue;
                }
                MetadataOperand::Inline(child) | MetadataOperand::Node(child) => *child,
            };
            if stack[top].index == 1 && child == stack[top].id {
                stack[top].kept.push(operand);
                continue;
            }
            if self.is_debug_location(child) {
                continue;
            }
            if matches!(self.metadata(child), Metadata::Node { .. })
                && reach.reachable[child.index()] != reach.generation
            {
                stack[top].kept.push(operand);
                stack[top].has_hint = true;
                continue;
            }
            if matches!(self.metadata(child), Metadata::Node { .. }) {
                if let Some(&has_hint) = processed.get(&child) {
                    if has_hint {
                        stack[top].kept.push(operand);
                        stack[top].has_hint = true;
                    }
                    continue;
                }
                if visiting.insert(child) {
                    let (distinct, operands) = match self.metadata(child) {
                        Metadata::Node { distinct, operands } => (*distinct, operands.clone()),
                        _ => unreachable!("matched a metadata node"),
                    };
                    stack.push(Frame {
                        id: child,
                        distinct,
                        index: 0,
                        kept: Vec::with_capacity(operands.len()),
                        operands,
                        has_hint: false,
                        parent_operand: Some(operand),
                    });
                } else {
                    stack[top].kept.push(operand);
                    stack[top].has_hint = true;
                }
            } else {
                stack[top].kept.push(operand);
                stack[top].has_hint = true;
            }
        }
    }

    fn strip_all_loop_debug_locations(&mut self) -> FastHashSet<MetadataId> {
        let roots: Vec<MetadataId> = self
            .functions
            .values()
            .flat_map(|function| {
                let inst_metadata = &function.inst_metadata;
                inst_metadata
                    .ids()
                    .flat_map(|id| inst_metadata.metadata_other_than_dbg(id))
            })
            .filter(|attachment| attachment.kind == "llvm.loop")
            .map(|attachment| attachment.node)
            .collect();
        let mut removed = FastHashSet::default();
        // Loop attachments share graphs: each node is stripped once.
        let mut processed = FastHashMap::default();
        let mut reach = Reachability::default();
        for root in roots {
            let mut visiting = FastHashSet::default();
            if !self.strip_loop_debug_locations(root, &mut processed, &mut visiting, &mut reach) {
                removed.insert(root);
            }
        }
        removed
    }

    pub fn drop_invalid_debug_info(&mut self, missing_version_is_invalid: bool) {
        // Everything this strips (named metadata, attachments, debug records)
        // needs a metadata node or a named metadata list. A module with
        // neither, like the bench corpus, would otherwise pay for a rebuild
        // of every attachment list: 3% of llvm-dis.
        if self.metadata.is_empty() && self.named_metadata.is_empty() {
            return;
        }
        if self.debug_info_version() == Some(3) && !self.debug_info_has_issues() {
            return;
        }
        let has_debug_cu = self
            .named_metadata
            .iter()
            .any(|(name, _)| self.name(*name) == "llvm.dbg.cu");
        if self.debug_info_version().is_none() && !missing_version_is_invalid && !has_debug_cu {
            return;
        }
        self.strip_debug_info();
    }

    /// `DISubprogram::cleanupRetainedNodes`, which LLParser runs on every
    /// distinct subprogram it parsed: a type in `retainedNodes` stays only
    /// if its scope is local to that subprogram. The filtered list is a
    /// uniqued tuple, as `MDTuple::get` returns: an equal one is reused.
    pub fn cleanup_retained_nodes(&mut self) {
        // `DILocalScope::getSubprogram` of a type's scope.
        let type_subprogram = |module: &Module, ty: MetadataId| -> Option<MetadataId> {
            let Metadata::Debug(node) = module.metadata.try_get(ty)? else {
                return None;
            };
            let mut scope = match &node.kind {
                crate::debug::DebugKind::BasicType { scope, .. }
                | crate::debug::DebugKind::DerivedType { scope, .. }
                | crate::debug::DebugKind::CompositeType { scope, .. }
                | crate::debug::DebugKind::FixedPointType { scope, .. }
                | crate::debug::DebugKind::SubrangeType { scope, .. } => (*scope)?,
                _ => return None,
            };
            for _ in 0..module.metadata.len() {
                let Metadata::Debug(node) = module.metadata.try_get(scope)? else {
                    return None;
                };
                match &node.kind {
                    crate::debug::DebugKind::Subprogram { .. } => return Some(scope),
                    crate::debug::DebugKind::LexicalBlock { scope: parent, .. }
                    | crate::debug::DebugKind::LexicalBlockFile { scope: parent, .. } => {
                        scope = (*parent)?;
                    }
                    _ => return None,
                }
            }
            None
        };
        let mut changes: Vec<(MetadataId, Vec<MetadataOperand>)> = Vec::new();
        for (id, metadata) in self.metadata.iter() {
            let Metadata::Debug(node) = metadata else {
                continue;
            };
            let crate::debug::DebugKind::Subprogram {
                retained_nodes: Some(list),
                ..
            } = &node.kind
            else {
                continue;
            };
            if !node.distinct {
                continue;
            }
            let Some(Metadata::Node { operands, .. }) = self.metadata.try_get(*list) else {
                continue;
            };
            let keep = |operand: &&MetadataOperand| match operand {
                MetadataOperand::Inline(child) | MetadataOperand::Node(child) => {
                    let is_type = matches!(
                        self.metadata.try_get(*child),
                        Some(Metadata::Debug(node)) if node.kind.is_type()
                    );
                    !is_type || type_subprogram(self, *child) == Some(id)
                }
                MetadataOperand::Null => true,
            };
            if operands.iter().all(|operand| keep(&operand)) {
                continue;
            }
            changes.push((id, operands.iter().filter(keep).cloned().collect()));
        }
        if changes.is_empty() {
            return;
        }
        let key = |operands: &[MetadataOperand]| -> Vec<Option<MetadataId>> {
            operands
                .iter()
                .map(|operand| match operand {
                    MetadataOperand::Inline(id) | MetadataOperand::Node(id) => Some(*id),
                    MetadataOperand::Null => None,
                })
                .collect()
        };
        let mut tuples: FastHashMap<Vec<Option<MetadataId>>, MetadataId> = FastHashMap::default();
        for (id, metadata) in self.metadata.iter() {
            if let Metadata::Node {
                distinct: false,
                operands,
            } = metadata
            {
                tuples.entry(key(operands)).or_insert(id);
            }
        }
        for (subprogram, operands) in changes {
            let list = match tuples.get(&key(&operands)) {
                Some(&list) => list,
                None => {
                    let list = self.metadata.alloc(Metadata::Node {
                        distinct: false,
                        operands: operands.clone(),
                    });
                    tuples.insert(key(&operands), list);
                    list
                }
            };
            if let Metadata::Debug(node) = self.metadata.get_mut(subprogram)
                && let crate::debug::DebugKind::Subprogram { retained_nodes, .. } = &mut node.kind
            {
                *retained_nodes = Some(list);
            }
        }
    }

    /// `llvm::UpgradeDebugInfo` (llvm/lib/IR/AutoUpgrade.cpp), which LLParser
    /// runs at the end of a module unless llvm-as is given
    /// `-disable-verify`. A module that declares debug info version 3 is
    /// verified with `verify`: a failed debug-info check strips the debug
    /// info, any other failure is fatal. Any other version strips it.
    pub fn upgrade_debug_info(
        &mut self,
        verify: impl FnOnce(&Module) -> core::result::Result<(), Vec<crate::verify::VerifyError>>,
    ) -> DebugInfoUpgrade {
        let version = self.debug_info_version_flag();
        if version == 3 {
            let Err(errors) = verify(self) else {
                return DebugInfoUpgrade::Verified;
            };
            if errors.iter().any(|error| !error.is_debug_info()) {
                return DebugInfoUpgrade::Broken(errors);
            }
            self.strip_debug_info();
            return DebugInfoUpgrade::InvalidDebugInfo(errors);
        }
        if self.strip_debug_info() {
            DebugInfoUpgrade::InvalidVersion(version)
        } else {
            DebugInfoUpgrade::Unchanged
        }
    }

    /// The "Debug Info Version" module flag as `UpgradeDebugInfo` reads it:
    /// the first flag with that name, 0 if its value is not an integer.
    fn debug_info_version_flag(&self) -> u32 {
        for (name, roots) in &self.named_metadata {
            if self.name(*name) != "llvm.module.flags" {
                continue;
            }
            for root in roots {
                let Some(Metadata::Node { operands, .. }) = self.metadata.try_get(*root) else {
                    continue;
                };
                if operands.len() < 3 {
                    continue;
                }
                let operand_id = |operand: &MetadataOperand| match operand {
                    MetadataOperand::Inline(id) | MetadataOperand::Node(id) => Some(*id),
                    MetadataOperand::Null => None,
                };
                let is_key = operand_id(&operands[1]).is_some_and(|key| {
                    matches!(
                        self.metadata.try_get(key),
                        Some(Metadata::String(text)) if text.as_ref() == b"Debug Info Version"
                    )
                });
                if !is_key {
                    continue;
                }
                return match operand_id(&operands[2]).and_then(|id| self.metadata.try_get(id)) {
                    Some(Metadata::Value { value, .. }) => match self.constant(*value).kind {
                        // `unsigned Version = CI->getZExtValue()`.
                        ConstKind::Int(bits) => bits as u32,
                        _ => 0,
                    },
                    _ => 0,
                };
            }
        }
        0
    }

    /// `llvm::StripDebugInfo`. Returns whether it removed what C++ counts
    /// as a change: `llvm.dbg.*` or `llvm.gcov` named metadata, or a `!dbg`
    /// attachment of a function, an instruction or a global.
    pub fn strip_debug_info(&mut self) -> bool {
        if self.metadata.is_empty() && self.named_metadata.is_empty() {
            return false;
        }
        let modified = self.named_metadata.iter().any(|(name, _)| {
            let name = self.name(*name);
            name.starts_with("llvm.dbg.") || name == "llvm.gcov"
        }) || self.globals.values().any(|global| {
            global.kind == GlobalKind::Variable
                && global
                    .metadata()
                    .iter()
                    .any(|attachment| attachment.kind == "dbg")
        }) || self.functions.values().any(|function| {
            function
                .metadata()
                .iter()
                .any(|attachment| attachment.kind == "dbg")
                || function
                    .inst_metadata
                    .ids()
                    .any(|inst| function.inst_metadata.debug_loc(inst).is_some())
        });
        // Without a debug node or a record there is nothing else to strip:
        // no assignment id and no location in a loop. 4,000 plain named
        // nodes otherwise cost llvm-as 4.6% in the strip's walk.
        if modified
            || self
                .metadata
                .values()
                .any(|metadata| matches!(metadata, Metadata::Debug(_) | Metadata::Location { .. }))
            || self.functions.values().any(|function| {
                function
                    .inst_metadata
                    .ids()
                    .any(|inst| !function.inst_metadata.debug_records(inst).is_empty())
            })
        {
            self.strip_debug_info_unchecked();
        }
        modified
    }

    fn strip_debug_info_unchecked(&mut self) {
        let dbg_names: FastHashSet<Symbol> = self
            .named_metadata
            .iter()
            .filter(|(name, _)| {
                let name = self.name(*name);
                name.starts_with("llvm.dbg.") || name == "llvm.gcov"
            })
            .map(|(name, _)| *name)
            .collect();
        self.named_metadata
            .retain(|(name, _)| !dbg_names.contains(name));
        let removed_loops = self.strip_all_loop_debug_locations();
        // `stripDebugInfo` drops an instruction's location, assignment id,
        // heap allocation site and the locations of its loop; a function or
        // a global variable loses only `!dbg`. Aliases and ifuncs keep theirs.
        let keep = |attachment: &&MetadataAttachment| {
            !matches!(
                attachment.kind.as_str(),
                "dbg" | "DIAssignID" | "heapallocsite"
            ) && !(attachment.kind == "llvm.loop" && removed_loops.contains(&attachment.node))
        };
        let keep_on_object = |attachment: &&MetadataAttachment| attachment.kind != "dbg";
        for global in self.globals.values_mut() {
            if global.kind != GlobalKind::Variable {
                continue;
            }
            let attachments = global
                .metadata()
                .iter()
                .filter(keep_on_object)
                .cloned()
                .collect();
            global.set_metadata(attachments);
        }
        for function in self.functions.values_mut() {
            let attachments = function
                .metadata()
                .iter()
                .filter(keep_on_object)
                .cloned()
                .collect();
            function.set_metadata(attachments);
            let inst_metadata = &mut function.inst_metadata;
            for inst_id in inst_metadata.ids() {
                let attachments = inst_metadata
                    .metadata_other_than_dbg(inst_id)
                    .iter()
                    .filter(keep)
                    .cloned()
                    .collect();
                inst_metadata.set_debug_loc(inst_id, None);
                inst_metadata.set_metadata_other_than_dbg(inst_id, attachments);
                inst_metadata.set_debug_records(inst_id, Vec::new());
            }
        }
        let debug_ids: FastHashSet<MetadataId> = self
            .metadata
            .iter()
            .filter(|(_, metadata)| {
                matches!(metadata, Metadata::Debug(_) | Metadata::Location { .. })
            })
            .map(|(id, _)| id)
            .collect();
        let mut debug_owned = FastHashSet::default();
        let mut stack: Vec<MetadataId> = debug_ids.iter().copied().collect();
        while let Some(id) = stack.pop() {
            if !debug_owned.insert(id) {
                continue;
            }
            match self.metadata(id) {
                Metadata::Node { operands, .. } => {
                    for operand in operands {
                        if let MetadataOperand::Inline(child) | MetadataOperand::Node(child) =
                            operand
                        {
                            stack.push(*child);
                        }
                    }
                }
                Metadata::Debug(node) => node.push_metadata_refs(&mut stack),
                Metadata::Location { location, .. } => location.push_metadata_refs(&mut stack),
                _ => {}
            }
        }
        let mut protected = FastHashSet::default();
        let mut protected_stack: Vec<MetadataId> = self
            .named_metadata
            .iter()
            .filter(|(name, _)| !self.name(*name).starts_with("llvm.dbg."))
            .flat_map(|(_, roots)| roots.iter().copied())
            .collect();
        for global in self.globals.values() {
            protected_stack.extend(
                global
                    .metadata()
                    .iter()
                    .filter(|attachment| {
                        attachment.kind != "dbg" && attachment.kind != "DIAssignID"
                    })
                    .map(|attachment| attachment.node),
            );
        }
        for function in self.functions.values() {
            protected_stack.extend(
                function
                    .metadata()
                    .iter()
                    .filter(|attachment| {
                        attachment.kind != "dbg" && attachment.kind != "DIAssignID"
                    })
                    .map(|attachment| attachment.node),
            );
            for operand in [
                function.personality(),
                function.prefix(),
                function.prologue(),
            ]
            .into_iter()
            .flatten()
            {
                if let OperandKind::Metadata(id) = operand.kind() {
                    protected_stack.push(id);
                }
            }
            for (inst_id, inst) in function.insts.iter() {
                protected_stack.extend(
                    function
                        .inst_metadata
                        .metadata_other_than_dbg(inst_id)
                        .iter()
                        .filter(|attachment| attachment.kind != "DIAssignID")
                        .map(|attachment| attachment.node),
                );
                let data = match &inst.kind {
                    InstKind::Call { data, .. }
                    | InstKind::Invoke { data, .. }
                    | InstKind::CallBr { data, .. } => data,
                    _ => continue,
                };
                for arg in &data.args {
                    if let OperandKind::Metadata(id) = arg.kind() {
                        protected_stack.push(id);
                    }
                }
                for bundle in &data.operand_bundles {
                    for input in &bundle.inputs {
                        if let OperandKind::Metadata(id) = input.kind() {
                            protected_stack.push(id);
                        }
                    }
                }
            }
        }
        while let Some(id) = protected_stack.pop() {
            if protected.contains(&id) {
                continue;
            }
            match self.metadata(id) {
                Metadata::Debug(node) => {
                    protected.insert(id);
                    node.push_metadata_refs(&mut protected_stack);
                }
                Metadata::Location { location, .. } => {
                    protected.insert(id);
                    location.push_metadata_refs(&mut protected_stack);
                }
                Metadata::Node { operands, .. } => {
                    protected.insert(id);
                    for operand in operands {
                        if let MetadataOperand::Inline(child) | MetadataOperand::Node(child) =
                            operand
                        {
                            protected_stack.push(*child);
                        }
                    }
                }
                _ => {
                    protected.insert(id);
                }
            }
        }
        debug_owned.retain(|id| !protected.contains(id));
        for id in &debug_owned {
            *self.metadata.get_mut(*id) = Metadata::Node {
                distinct: false,
                operands: Vec::new(),
            };
        }
        let mut updates = Vec::new();
        let mut dead = FastHashSet::default();
        for (id, metadata) in self.metadata.iter() {
            if debug_owned.contains(&id) {
                continue;
            }
            let Metadata::Node { distinct, operands } = metadata else {
                continue;
            };
            let mut kept = Vec::with_capacity(operands.len());
            for operand in operands {
                let keep = match operand {
                    MetadataOperand::Inline(child) | MetadataOperand::Node(child) => {
                        !debug_owned.contains(child)
                    }
                    MetadataOperand::Null => true,
                };
                if keep {
                    kept.push(operand.clone());
                }
            }
            if kept.len() != operands.len() {
                if kept.is_empty()
                    || kept.iter().all(|operand| {
                        matches!(
                            operand,
                            MetadataOperand::Inline(child) | MetadataOperand::Node(child)
                                if *child == id
                        )
                    })
                {
                    dead.insert(id);
                }
                updates.push((id, *distinct, kept));
            }
        }
        for (id, distinct, operands) in updates {
            *self.metadata.get_mut(id) = Metadata::Node { distinct, operands };
        }
        if !dead.is_empty() {
            let keep = |attachment: &&MetadataAttachment| {
                !dead.contains(&attachment.node)
                    && attachment.kind != "dbg"
                    && attachment.kind != "DIAssignID"
            };
            let keep_on_object = |attachment: &&MetadataAttachment| {
                !dead.contains(&attachment.node) && attachment.kind != "dbg"
            };
            for global in self.globals.values_mut() {
                let attachments = if global.kind == GlobalKind::Variable {
                    global
                        .metadata()
                        .iter()
                        .filter(keep_on_object)
                        .cloned()
                        .collect()
                } else {
                    global
                        .metadata()
                        .iter()
                        .filter(|attachment| !dead.contains(&attachment.node))
                        .cloned()
                        .collect()
                };
                global.set_metadata(attachments);
            }
            for function in self.functions.values_mut() {
                let attachments = function
                    .metadata()
                    .iter()
                    .filter(keep_on_object)
                    .cloned()
                    .collect();
                function.set_metadata(attachments);
                let inst_metadata = &mut function.inst_metadata;
                for inst_id in inst_metadata.ids() {
                    let attachments = inst_metadata
                        .metadata_other_than_dbg(inst_id)
                        .iter()
                        .filter(keep)
                        .cloned()
                        .collect();
                    inst_metadata.set_debug_loc(inst_id, None);
                    inst_metadata.set_metadata_other_than_dbg(inst_id, attachments);
                }
            }
        }
    }

    /// Assigns numeric slots to identified structs that arrived unnamed.
    ///
    /// Bitcode omits the name record for numeric types. LLVM numbers those
    /// types by first use while printing, so match that order instead of the
    /// type-table order.
    pub fn assign_numeric_type_names(&mut self) {
        let mut ordered = crate::print::ordered_named_types(self);
        let mut next = 0usize;
        let mut seen = FastHashSet::default();
        for id in ordered.drain(..) {
            if !seen.insert(id) {
                continue;
            }
            let Some(name) = self.types.name(id) else {
                continue;
            };
            if !name.starts_with(crate::ty::UNNAMED_TYPE_PREFIX) {
                continue;
            }
            self.types.rename_named(id, &next.to_string());
            next += 1;
        }
        for id in self.named_types.clone() {
            if !seen.insert(id) {
                continue;
            }
            let Some(name) = self.types.name(id) else {
                continue;
            };
            if !name.starts_with(crate::ty::UNNAMED_TYPE_PREFIX) {
                continue;
            }
            self.types.rename_named(id, &next.to_string());
            next += 1;
        }
    }

    /// Resolves a custom synchronization scope name.
    pub fn sync_scope_name(&self, index: u8) -> Option<&str> {
        self.sync_scopes
            .get(index as usize)
            .map(|symbol| self.name(*symbol))
    }

    /// Resolves a name.
    #[inline]
    pub fn name(&self, symbol: Symbol) -> &str {
        self.interner.resolve(symbol)
    }

    /// Resolves a name into a shared allocation reused across lookups.
    pub fn name_shared(&self, symbol: Symbol) -> Arc<str> {
        self.interner.resolve_shared(symbol)
    }

    /// Adds a COMDAT declaration and returns its one-based bitcode ID.
    pub fn add_comdat(&mut self, name: Symbol, selection: ComdatSelection) -> Option<u32> {
        if self.comdat_names.contains_key(&name) {
            return None;
        }
        let id = u32::try_from(self.comdats.len()).ok()? + 1;
        self.comdats.push(Comdat { name, selection });
        self.comdat_names.insert(name, id);
        Some(id)
    }

    /// Looks up a COMDAT by name.
    pub fn comdat_named(&self, name: Symbol) -> Option<&Comdat> {
        self.comdat_names
            .get(&name)
            .and_then(|id| self.comdats.get(*id as usize - 1))
    }

    /// Returns the one-based bitcode ID for a COMDAT name.
    pub fn comdat_id(&self, name: Symbol) -> Option<u32> {
        self.comdat_names.get(&name).copied()
    }

    /// Returns a COMDAT by one-based bitcode ID.
    pub fn comdat_at(&self, id: u32) -> Option<&Comdat> {
        self.comdats.get(id.checked_sub(1)? as usize)
    }

    /// Returns the indices of COMDATs referenced by globals or functions in
    /// module order.
    pub fn used_comdats(&self) -> Vec<u32> {
        let mut seen = FastHashSet::default();
        let mut used = Vec::new();
        for id in self.ordered_functions() {
            if let Some(name) = self.functions[id].comdat()
                && let Some(comdat_id) = self.comdat_id(name)
                && seen.insert(comdat_id)
            {
                used.push(comdat_id);
            }
        }
        for id in self.ordered_globals() {
            if let Some(name) = self.globals[id].comdat
                && let Some(comdat_id) = self.comdat_id(name)
                && seen.insert(comdat_id)
            {
                used.push(comdat_id);
            }
        }
        used
    }

    /// Adds a global variable.
    pub fn add_global(&mut self, global: Global) -> GlobalId {
        let name = global.name;
        let id = self.globals.alloc(global);
        self.global_names.insert(name, id);
        self.record_global_order(id);
        id
    }

    /// Looks up a global by name.
    pub fn global_named(&self, name: Symbol) -> Option<GlobalId> {
        self.global_names.get(&name).copied()
    }

    /// Returns the global with `name`, creating a placeholder when needed.
    pub fn global_or_insert(&mut self, name: Symbol) -> GlobalId {
        if let Some(id) = self.global_named(name) {
            return id;
        }
        let id = self.globals.alloc(Global {
            name,
            kind: GlobalKind::Variable,
            ty: INVALID_TYPE,
            init: None,
            linkage: Linkage::External,
            visibility: Visibility::Default,
            dll_storage: DllStorageClass::None,
            is_const: false,
            tls_model: ThreadLocal::None,
            unnamed_addr: false,
            local_unnamed_addr: false,
            dso_local: false,
            externally_initialized: false,
            addrspace: 0,
            align: None,
            section: None,
            partition: None,
            code_model: CodeModel::None,
            no_sanitize_address: false,
            no_sanitize_hwaddress: false,
            sanitize_memtag: false,
            sanitize_address_dyninit: false,
            comdat: None,
            attr_group: None,
            metadata: None,
        });
        self.global_names.insert(name, id);
        id
    }

    /// Replaces a placeholder global with its definition.
    pub fn define_global(&mut self, id: GlobalId, global: Global) {
        self.globals[id] = global;
        self.record_global_order(id);
    }

    /// Defines a global, reusing an existing placeholder when present.
    pub fn define_global_or_insert(&mut self, global: Global) -> GlobalId {
        if let Some(id) = self.global_named(global.name) {
            self.define_global(id, global);
            id
        } else {
            self.add_global(global)
        }
    }

    /// Adds a function.
    pub fn add_function(&mut self, function: Function) -> FuncId {
        let name = function.name;
        let id = self.functions.alloc(function);
        self.insert_function_name(name, id);
        self.record_function_order(id);
        id
    }

    /// Reserves a function slot without consulting the data layout.
    pub fn reserve_function(&mut self, name: Symbol) -> FuncId {
        if let Some(id) = self.function_named(name) {
            return id;
        }
        let mut function = Function::new(name, INVALID_TYPE);
        function.is_placeholder = true;
        self.add_function(function)
    }

    /// Defines a function, reusing an existing placeholder when present.
    pub fn define_function_or_insert(&mut self, function: Function) -> FuncId {
        if let Some(id) = self.function_named(function.name) {
            self.define_function(id, function);
            id
        } else {
            self.add_function(function)
        }
    }

    /// Looks up a function by name.
    pub fn function_named(&self, name: Symbol) -> Option<FuncId> {
        if let Some(id) = self
            .function_name_dense
            .get(name.raw() as usize)
            .copied()
            .flatten()
        {
            return Some(id);
        }
        self.function_names.get(&name).copied()
    }

    fn insert_function_name(&mut self, name: Symbol, id: FuncId) {
        if (name.raw() as usize) < FUNCTION_NAME_DENSE_LIMIT {
            self.set_function_name_dense(name, id);
        } else {
            self.function_names.insert(name, id);
        }
    }

    fn insert_function_name_if_absent(&mut self, name: Symbol, id: FuncId) {
        if self.function_named(name).is_none() {
            self.insert_function_name(name, id);
        }
    }

    fn remove_function_name_if_matches(&mut self, name: Symbol, id: FuncId) {
        if let Some(slot) = self.function_name_dense.get_mut(name.raw() as usize)
            && *slot == Some(id)
        {
            *slot = None;
            return;
        }
        if self.function_names.get(&name).copied() == Some(id) {
            self.function_names.remove(&name);
        }
    }

    fn set_function_name_dense(&mut self, name: Symbol, id: FuncId) {
        let raw = name.raw() as usize;
        if raw >= FUNCTION_NAME_DENSE_LIMIT {
            return;
        }
        if self.function_name_dense.len() <= raw {
            self.function_name_dense.resize(raw + 1, None);
        }
        self.function_name_dense[raw] = Some(id);
    }

    /// Renames a function, keeping its identity and operand references.
    /// Renames a global, updating the global name map.
    pub fn rename_global(&mut self, id: GlobalId, name: Symbol) {
        let old = self.globals[id].name;
        if old == name {
            return;
        }
        if self.global_names.get(&old).copied() == Some(id) {
            self.global_names.remove(&old);
        }
        self.globals[id].name = name;
        self.unnamed_globals.remove(&id);
        self.global_names.entry(name).or_insert(id);
    }

    pub fn rename_function(&mut self, id: FuncId, name: Symbol) {
        let old = self.functions[id].name;
        if old == name {
            return;
        }
        self.remove_function_name_if_matches(old, id);
        self.functions[id].name = name;
        self.unnamed_functions.remove(&id);
        self.insert_function_name_if_absent(name, id);
    }

    /// Mach-O has no COMDAT sections; LLVM drops them while reading old bitcode.
    pub fn drop_macho_comdats(&mut self) {
        let Some(triple) = self.target_triple.as_deref() else {
            return;
        };
        if !triple.contains("-apple-") && !triple.contains("-darwin") {
            return;
        }
        let globals: Vec<GlobalId> = self.globals.iter().map(|(id, _)| id).collect();
        for id in globals {
            self.globals[id].comdat = None;
        }
        let functions: Vec<FuncId> = self.functions.iter().map(|(id, _)| id).collect();
        for id in functions {
            self.functions[id].set_comdat(None);
        }
    }

    /// Clears explicit visibility on private and internal definitions, which
    /// old bitcode writers emitted and modern LLVM canonicalizes away.
    pub fn clear_local_linkage_visibility(&mut self) {
        let local = |linkage| matches!(linkage, Linkage::Private | Linkage::Internal);
        for global in self.globals.values_mut() {
            if local(global.linkage) {
                global.visibility = Visibility::Default;
            }
        }
        for function in self.functions.values_mut() {
            if local(function.linkage) {
                function.visibility = Visibility::Default;
            }
        }
    }

    fn legacy_loop_mapping(&self, node: MetadataId) -> Option<Vec<(&'static str, MetadataId)>> {
        let Metadata::Node { operands, .. } = self.metadata(node) else {
            return None;
        };
        let mut mapped = Vec::new();
        for operand in operands {
            let MetadataOperand::Node(child) = operand else {
                continue;
            };
            if *child == node {
                continue;
            }
            let Metadata::Node {
                operands: child_operands,
                ..
            } = self.metadata(*child)
            else {
                continue;
            };
            let [key_operand, value_operand] = child_operands.as_slice() else {
                continue;
            };
            let (MetadataOperand::Inline(key) | MetadataOperand::Node(key)) = key_operand else {
                continue;
            };
            let (MetadataOperand::Inline(value) | MetadataOperand::Node(value)) = value_operand
            else {
                continue;
            };
            let Metadata::String(key) = self.metadata(*key) else {
                continue;
            };
            let key = match key.as_ref() {
                b"llvm.vectorizer.unroll" => "llvm.loop.interleave.count",
                b"llvm.vectorizer.width" => "llvm.loop.vectorize.width",
                b"llvm.vectorizer.enable" => "llvm.loop.vectorize.enable",
                _ => continue,
            };
            if let Some(existing) = mapped.iter_mut().find(|(old, _)| *old == key) {
                existing.1 = *value;
            } else {
                mapped.push((key, *value));
            }
        }
        (!mapped.is_empty()).then_some(mapped)
    }

    /// Rewrites the pre-LLVM-7 `llvm.vectorizer.*` loop metadata onto the
    /// modern `llvm.loop.*` keys, wrapping the old loop node.
    pub fn upgrade_legacy_loop_metadata(&mut self) {
        let mut candidates = Vec::new();
        for (function_id, function) in self.functions.iter() {
            for inst_id in function.inst_metadata.ids() {
                for attachment in function.inst_metadata.metadata_other_than_dbg(inst_id) {
                    if attachment.kind == "llvm.loop" {
                        candidates.push((function_id, inst_id, attachment.clone()));
                    }
                }
            }
        }
        let mut updates: FastHashMap<(FuncId, InstId), Vec<(MetadataAttachment, MetadataId)>> =
            FastHashMap::default();
        let mut wrappers: FastHashMap<MetadataId, Option<MetadataId>> = FastHashMap::default();
        for (function_id, inst_id, attachment) in candidates {
            let wrapper = match wrappers.get(&attachment.node) {
                Some(wrapper) => *wrapper,
                None => {
                    let wrapper = self.upgraded_legacy_loop_node(attachment.node);
                    wrappers.insert(attachment.node, wrapper);
                    wrapper
                }
            };
            let Some(wrapper) = wrapper else {
                continue;
            };
            updates
                .entry((function_id, inst_id))
                .or_default()
                .push((attachment, wrapper));
        }
        for ((function_id, inst_id), changes) in updates {
            let inst_metadata = &mut self.functions[function_id].inst_metadata;
            let mut metadata = inst_metadata.metadata_other_than_dbg(inst_id).to_vec();
            for (attachment, wrapper) in changes {
                for existing in &mut metadata {
                    if existing.kind == attachment.kind && existing.node == attachment.node {
                        existing.node = wrapper;
                    }
                }
            }
            inst_metadata.set_metadata_other_than_dbg(inst_id, metadata);
        }
    }

    fn upgraded_legacy_loop_node(&mut self, node: MetadataId) -> Option<MetadataId> {
        let mapped = self.legacy_loop_mapping(node)?;
        let enable_key = self.add_metadata_string(b"llvm.loop.vectorize.enable".to_vec());
        let mut new_operands = vec![MetadataOperand::Node(node)];
        let mut enable = None;
        for (key, value) in mapped {
            let key = self.add_metadata_string(key.as_bytes().to_vec());
            let node = self.add_metadata(Metadata::Node {
                distinct: false,
                operands: vec![MetadataOperand::Inline(key), MetadataOperand::Inline(value)],
            });
            if key == enable_key {
                enable = Some(node);
            }
            new_operands.push(MetadataOperand::Node(node));
        }
        if let Some(enable) = enable {
            new_operands.push(MetadataOperand::Node(enable));
        }
        Some(self.add_metadata(Metadata::Node {
            distinct: false,
            operands: new_operands,
        }))
    }

    /// Returns true when the old named-metadata ObjC ARC marker is present.
    pub fn has_named_objc_marker(&self) -> bool {
        let name = "clang.arc.retainAutoreleasedReturnValueMarker";
        self.named_metadata
            .iter()
            .any(|(symbol, _)| self.name(*symbol) == name)
    }

    /// Rewrites calls to the ObjC ARC runtime functions into their intrinsic
    /// forms when old bitcode carries the ARC marker named metadata.
    pub fn upgrade_arc_runtime_calls(&mut self) {
        const MAP: &[(&str, &str)] = &[
            ("objc_autorelease", "llvm.objc.autorelease"),
            ("objc_autoreleasePoolPop", "llvm.objc.autoreleasePoolPop"),
            ("objc_autoreleasePoolPush", "llvm.objc.autoreleasePoolPush"),
            (
                "objc_autoreleaseReturnValue",
                "llvm.objc.autoreleaseReturnValue",
            ),
            ("objc_copyWeak", "llvm.objc.copyWeak"),
            ("objc_destroyWeak", "llvm.objc.destroyWeak"),
            ("objc_initWeak", "llvm.objc.initWeak"),
            ("objc_loadWeak", "llvm.objc.loadWeak"),
            ("objc_loadWeakRetained", "llvm.objc.loadWeakRetained"),
            ("objc_moveWeak", "llvm.objc.moveWeak"),
            ("objc_release", "llvm.objc.release"),
            ("objc_retain", "llvm.objc.retain"),
            ("objc_retainAutorelease", "llvm.objc.retainAutorelease"),
            (
                "objc_retainAutoreleaseReturnValue",
                "llvm.objc.retainAutoreleaseReturnValue",
            ),
            (
                "objc_retainAutoreleasedReturnValue",
                "llvm.objc.retainAutoreleasedReturnValue",
            ),
            ("objc_retainBlock", "llvm.objc.retainBlock"),
            ("objc_storeStrong", "llvm.objc.storeStrong"),
            ("objc_storeWeak", "llvm.objc.storeWeak"),
            (
                "objc_unsafeClaimAutoreleasedReturnValue",
                "llvm.objc.unsafeClaimAutoreleasedReturnValue",
            ),
            ("objc_retainedObject", "llvm.objc.retainedObject"),
            ("objc_unretainedObject", "llvm.objc.unretainedObject"),
            ("objc_unretainedPointer", "llvm.objc.unretainedPointer"),
            (
                "objc_arc_annotation_topdown_bbstart",
                "llvm.objc.arc.annotation.topdown.bbstart",
            ),
            (
                "objc_arc_annotation_topdown_bbend",
                "llvm.objc.arc.annotation.topdown.bbend",
            ),
            (
                "objc_arc_annotation_bottomup_bbstart",
                "llvm.objc.arc.annotation.bottomup.bbstart",
            ),
            (
                "objc_arc_annotation_bottomup_bbend",
                "llvm.objc.arc.annotation.bottomup.bbend",
            ),
        ];
        let mut targets: Vec<(FuncId, &'static str)> = Vec::new();
        for (id, function) in self.functions.iter() {
            if !function.is_declaration {
                continue;
            }
            let name = self.name(function.name);
            if let Some((_, canonical)) = MAP.iter().find(|(old, _)| *old == name) {
                targets.push((id, canonical));
            }
        }
        if targets.is_empty() {
            return;
        }
        let target_ids: FastHashSet<FuncId> = targets.iter().map(|(id, _)| *id).collect();
        let mut calls = Vec::new();
        let mut call_order = Vec::new();
        let mut seen_calls: FastHashSet<FuncId> = FastHashSet::default();
        for (function_id, function) in self.functions.iter() {
            for (inst_id, inst) in function.insts.iter() {
                if let InstKind::Call { data, .. } = &inst.kind
                    && let OperandKind::Function(callee) = data.callee.kind()
                    && target_ids.contains(&callee)
                {
                    calls.push((function_id, inst_id, callee));
                    if seen_calls.insert(callee) {
                        call_order.push(callee);
                    }
                }
            }
        }
        let mut other_uses: FastHashSet<FuncId> = FastHashSet::default();
        for (_, function) in self.functions.iter() {
            for (_, inst) in function.insts.iter() {
                if let InstKind::Invoke { data, .. } | InstKind::CallBr { data, .. } = &inst.kind
                    && let OperandKind::Function(callee) = data.callee.kind()
                {
                    other_uses.insert(callee);
                }
            }
        }
        let mut remapped = FastHashMap::default();
        for (id, canonical) in targets {
            let has_other_uses = other_uses.contains(&id);
            let symbol = self.intern(canonical);
            let replacement = if has_other_uses {
                match self.function_named(symbol) {
                    Some(existing) => existing,
                    None => {
                        let mut function = self.functions[id].clone();
                        function.name = symbol;
                        function.set_comdat(None);
                        self.add_function(function)
                    }
                }
            } else if let Some(existing) = self.function_named(symbol) {
                self.merge_function(id, existing);
                existing
            } else {
                self.rename_function(id, symbol);
                id
            };
            remapped.insert(id, replacement);
        }
        for (function_id, inst_id, old) in calls {
            let new = remapped.get(&old).copied().unwrap_or(old);
            let ty = self.functions[new].ty;
            if let InstKind::Call { data, .. } =
                &mut self.functions[function_id].insts[inst_id].kind
            {
                data.callee.ty = ty;
                data.callee.set_kind(OperandKind::Function(new));
                data.attr_group = None;
                data.attrs = std::sync::Arc::new(Vec::new());
            }
        }
        let mut order = Vec::new();
        let mut in_order: FastHashSet<FuncId> = FastHashSet::default();
        let clang_arc_use = self.intern("llvm.objc.clang.arc.use");
        if let Some(id) = self.function_named(clang_arc_use) {
            order.push(id);
            in_order.insert(id);
        }
        for old in call_order {
            if let Some(&new) = remapped.get(&old)
                && in_order.insert(new)
            {
                order.push(new);
            }
        }
        for id in order {
            if !self.functions[id].is_placeholder {
                self.move_function_to_end(id);
            }
        }
    }

    /// Converts the pre-module-flag ObjC ARC marker named metadata into the
    /// `"clang.arc.retainAutoreleasedReturnValueMarker"` module flag.
    pub fn upgrade_objc_marker(&mut self) {
        let old_name = self.intern("clang.arc.retainAutoreleasedReturnValueMarker");
        let Some(index) = self.named_metadata.position_of(old_name) else {
            return;
        };
        let roots = self.named_metadata[index].1.clone();
        let mut flags = Vec::new();
        for root in roots {
            let Metadata::Node { operands, .. } = self.metadata(root) else {
                continue;
            };
            let mut value = match operands.as_slice() {
                [MetadataOperand::Inline(value) | MetadataOperand::Node(value)] => *value,
                _ => continue,
            };
            if let Metadata::String(text) = self.metadata(value)
                && text.contains(&b'#')
            {
                let text = text
                    .iter()
                    .map(|byte| if *byte == b'#' { b';' } else { *byte })
                    .collect();
                value = self.add_metadata_string(text);
            }
            let ty = self.types.int(32);
            let one = self.const_int(ty, 1);
            let one = self.add_metadata_value(ty, one);
            let key =
                self.add_metadata_string(b"clang.arc.retainAutoreleasedReturnValueMarker".to_vec());
            let node = self.add_metadata(Metadata::Node {
                distinct: false,
                operands: vec![
                    MetadataOperand::Inline(one),
                    MetadataOperand::Inline(key),
                    MetadataOperand::Inline(value),
                ],
            });
            flags.push(node);
        }
        self.named_metadata.remove(index);
        if flags.is_empty() {
            return;
        }
        let flags_name = self.intern("llvm.module.flags");
        if let Some(index) = self.named_metadata.position_of(flags_name) {
            self.named_metadata.roots_mut(index).extend(flags);
        } else {
            self.add_named_metadata(flags_name, flags);
        }
    }

    /// Materializes `!llvm.linker.options` from the `"Linker Options"` module
    /// flag, which is how old bitcode encodes it.
    pub fn materialize_linker_options(&mut self) {
        let linker_options = self.intern("llvm.linker.options");
        if self
            .named_metadata
            .iter()
            .any(|(name, _)| *name == linker_options)
        {
            return;
        }
        let Some((_, roots)) = self
            .named_metadata
            .iter()
            .find(|(name, _)| self.name(*name) == "llvm.module.flags")
            .cloned()
        else {
            return;
        };
        let mut options = Vec::new();
        for root in roots {
            let Metadata::Node { operands, .. } = self.metadata(root) else {
                continue;
            };
            if operands.len() < 3 {
                continue;
            }
            let key = match operands[1] {
                MetadataOperand::Inline(key) | MetadataOperand::Node(key) => key,
                MetadataOperand::Null => continue,
            };
            if !matches!(self.metadata(key), Metadata::String(text) if text.as_ref() == b"Linker Options")
            {
                continue;
            }
            let value = match operands[2] {
                MetadataOperand::Inline(value) | MetadataOperand::Node(value) => value,
                MetadataOperand::Null => continue,
            };
            let Metadata::Node { operands, .. } = self.metadata(value) else {
                continue;
            };
            for operand in operands {
                if let MetadataOperand::Inline(id) | MetadataOperand::Node(id) = operand {
                    options.push(*id);
                }
            }
        }
        if !options.is_empty() {
            self.add_named_metadata(linker_options, options);
        }
    }

    /// Drops `!prof` branch-weight attachments whose count does not match the
    /// terminator's successor count, matching LLVM's bitcode reader.
    pub fn drop_invalid_branch_weights(&mut self) {
        let mut updates = Vec::new();
        for (fid, function) in self.functions.iter() {
            if function.is_declaration {
                continue;
            }
            for (inst_id, inst) in function.insts.iter() {
                let expected = match &inst.kind {
                    InstKind::Br { .. } => 1,
                    InstKind::CondBr { .. } => 2,
                    InstKind::Switch { cases, .. } => cases.len() + 1,
                    InstKind::IndirectBr { destinations, .. } => destinations.len(),
                    _ => continue,
                };
                let attachments = function.inst_metadata.metadata_other_than_dbg(inst_id);
                let mut kept = Vec::with_capacity(attachments.len());
                let mut changed = false;
                for attachment in attachments {
                    if attachment.kind == "prof" {
                        let Metadata::Node { operands, .. } = self.metadata(attachment.node) else {
                            kept.push(attachment.clone());
                            continue;
                        };
                        let Some(first) = operands.first() else {
                            kept.push(attachment.clone());
                            continue;
                        };
                        let metadata_id = |operand: &MetadataOperand| match operand {
                            MetadataOperand::Inline(id) | MetadataOperand::Node(id) => Some(*id),
                            MetadataOperand::Null => None,
                        };
                        let Some(first) = metadata_id(first) else {
                            kept.push(attachment.clone());
                            continue;
                        };
                        let is_branch_weights = matches!(self.metadata(first), Metadata::String(text) if text.as_ref() == b"branch_weights");
                        let has_expected = operands
                            .get(1)
                            .and_then(metadata_id)
                            .is_some_and(|id| {
                                matches!(self.metadata(id), Metadata::String(text) if text.as_ref() == b"expected")
                            });
                        let weight_start = if has_expected { 2 } else { 1 };
                        if is_branch_weights
                            && operands.len().saturating_sub(weight_start) != expected
                        {
                            changed = true;
                            continue;
                        }
                    }
                    kept.push(attachment.clone());
                }
                if changed {
                    updates.push((fid, inst_id, kept));
                }
            }
        }
        for (fid, inst, metadata) in updates {
            self.functions[fid]
                .inst_metadata
                .set_metadata_other_than_dbg(inst, metadata);
        }
    }

    /// Replaces identity constant expressions with their operand. Old bitcode
    /// carries these after pointer types are canonicalized.
    /// Rewrites every operand in `fid` that refers to local `old` so it refers
    /// to `new` instead.
    pub fn replace_local_uses(&mut self, fid: FuncId, old: LocalId, new: LocalId) {
        let mut replacements = FastHashMap::default();
        replacements.insert(old, new);
        self.replace_local_uses_many(fid, &replacements);
    }

    /// Rewrites every use of the mapped locals in one pass over the function.
    pub fn replace_local_uses_many(
        &mut self,
        fid: FuncId,
        replacements: &FastHashMap<LocalId, LocalId>,
    ) {
        if replacements.is_empty() {
            return;
        }
        let function = &mut self.functions[fid];
        let insts: Vec<InstId> = function.insts.iter().map(|(id, _)| id).collect();
        for inst in insts {
            for_each_operand_mut(&mut function.insts[inst].kind, |operand| {
                if let OperandKind::Local(local) = operand.kind()
                    && let Some(&new) = replacements.get(&local)
                {
                    *operand = Operand::local(operand.ty, new);
                }
            });
        }
    }

    pub fn fold_trivial_constants(&mut self) {
        fn folds_to_zero(
            constants: &ConstantPool,
            root: ConstId,
            visiting: &mut FastHashSet<ConstId>,
            results: &mut FastHashMap<ConstId, bool>,
        ) -> bool {
            enum Frame {
                Eval(ConstId),
                Finish(ConstId),
                GepSource(ConstId),
                GepIndex(ConstId, usize),
            }
            let mut stack = vec![Frame::Eval(root)];
            let mut values: Vec<bool> = Vec::new();
            while let Some(frame) = stack.pop() {
                match frame {
                    Frame::Eval(id) => {
                        if let Some(&value) = results.get(&id) {
                            values.push(value);
                            continue;
                        }
                        if !visiting.insert(id) {
                            results.insert(id, false);
                            values.push(false);
                            continue;
                        }
                        match &constants[id].kind {
                            ConstKind::Int(0) => {
                                visiting.remove(&id);
                                results.insert(id, true);
                                values.push(true);
                            }
                            ConstKind::Expr(ConstExpr::Cast {
                                op: CastOp::BitCast,
                                value,
                            }) => match value.kind() {
                                OperandKind::Const(source) => {
                                    stack.push(Frame::Finish(id));
                                    stack.push(Frame::Eval(source));
                                }
                                _ => {
                                    visiting.remove(&id);
                                    results.insert(id, false);
                                    values.push(false);
                                }
                            },
                            ConstKind::Expr(ConstExpr::Gep(gep)) if gep.inrange.is_none() => {
                                match operand_const_id(gep.ptr) {
                                    Some(source) => {
                                        stack.push(Frame::GepSource(id));
                                        stack.push(Frame::Eval(source));
                                    }
                                    None => {
                                        visiting.remove(&id);
                                        results.insert(id, false);
                                        values.push(false);
                                    }
                                }
                            }
                            _ => {
                                visiting.remove(&id);
                                results.insert(id, false);
                                values.push(false);
                            }
                        }
                    }
                    Frame::Finish(id) => {
                        let value = values.pop().unwrap_or(false);
                        visiting.remove(&id);
                        results.insert(id, value);
                        values.push(value);
                    }
                    Frame::GepSource(id) => {
                        if !values.pop().unwrap_or(false) {
                            visiting.remove(&id);
                            results.insert(id, false);
                            values.push(false);
                        } else {
                            stack.push(Frame::GepIndex(id, 0));
                        }
                    }
                    Frame::GepIndex(id, next) => {
                        if !values.pop().unwrap_or(false) {
                            visiting.remove(&id);
                            results.insert(id, false);
                            values.push(false);
                            continue;
                        }
                        let ConstKind::Expr(ConstExpr::Gep(gep)) = &constants[id].kind else {
                            visiting.remove(&id);
                            results.insert(id, false);
                            values.push(false);
                            continue;
                        };
                        if next == gep.indices.len() {
                            visiting.remove(&id);
                            results.insert(id, true);
                            values.push(true);
                        } else if let Some(index) = operand_const_id(gep.indices[next].value) {
                            stack.push(Frame::GepIndex(id, next + 1));
                            stack.push(Frame::Eval(index));
                        } else {
                            visiting.remove(&id);
                            results.insert(id, false);
                            values.push(false);
                        }
                    }
                }
            }
            values.pop().unwrap_or(false)
        }

        fn trivial_source(
            constants: &ConstantPool,
            id: ConstId,
            zero_results: &mut FastHashMap<ConstId, bool>,
        ) -> Option<ConstId> {
            let source = match &constants[id].kind {
                ConstKind::Expr(ConstExpr::Cast {
                    op: CastOp::BitCast,
                    value,
                }) => match value.kind() {
                    OperandKind::Const(source) => source,
                    _ => return None,
                },
                ConstKind::Expr(ConstExpr::Gep(gep))
                    if gep.inrange.is_none()
                        && gep.indices.iter().all(|index| {
                            operand_const_id(index.value).is_some_and(|index| {
                                folds_to_zero(
                                    constants,
                                    index,
                                    &mut FastHashSet::default(),
                                    zero_results,
                                )
                            })
                        }) =>
                {
                    match gep.ptr.kind() {
                        OperandKind::Const(source) => source,
                        _ => return None,
                    }
                }
                _ => return None,
            };
            (source != id && constants[source].ty == constants[id].ty).then_some(source)
        }

        let ids: Vec<ConstId> = self.constants.iter().map(|(id, _)| id).collect();
        let mut resolved: FastHashMap<ConstId, ConstId> = FastHashMap::default();
        let mut zero_results: FastHashMap<ConstId, bool> = FastHashMap::default();
        for id in ids {
            if resolved.contains_key(&id) {
                continue;
            }
            // Nearly every constant folds to nothing: settle those without a
            // chain walk, which costs a set and a path apiece. A chain that
            // reaches one later finds it the same way.
            let Some(first) = trivial_source(&self.constants, id, &mut zero_results) else {
                continue;
            };
            let mut path = vec![id];
            let mut seen: FastHashSet<ConstId> = FastHashSet::default();
            seen.insert(id);
            let mut current = first;
            let mut cycle = false;
            loop {
                if let Some(&target) = resolved.get(&current) {
                    current = target;
                    break;
                }
                if !seen.insert(current) {
                    cycle = true;
                    break;
                }
                match trivial_source(&self.constants, current, &mut zero_results) {
                    Some(source) => {
                        path.push(current);
                        current = source;
                    }
                    None => break,
                }
            }
            if cycle {
                resolved.insert(id, current);
                continue;
            }
            let kind = self.constants[current].kind.clone();
            for entry in path {
                if entry != current {
                    self.constants[entry].kind = kind.clone();
                }
                resolved.insert(entry, current);
            }
        }
    }

    /// Materializes old constant expressions that modern IR only allows as
    /// instructions (`icmp`, `fcmp`, `select`, `fneg`).
    pub fn expand_removed_const_exprs(&mut self) {
        // An expansion starts at a removed expression or at a GEP over a
        // scalable vector (see expand_removed_const_expr), and each, nested
        // or not, is a constant of its own. Without one there is nothing to
        // expand, and the walk below would rebuild every block's instruction
        // list for nothing: 6% of llvm-dis on the bench corpus.
        let mut scalable = ScalableTypes::default();
        let any_root = self
            .constants
            .iter()
            .any(|(_, constant)| match &constant.kind {
                ConstKind::Expr(expr) => {
                    is_removed_const_expr(expr)
                        || matches!(expr, ConstExpr::Gep(gep)
                        if scalable.contains(&self.types, gep.source_ty))
                }
                _ => false,
            });
        if !any_root {
            return;
        }
        self.scalable_types = scalable;
        let function_ids: Vec<FuncId> = self.functions.iter().map(|(id, _)| id).collect();
        for fid in function_ids {
            if self.functions[fid].is_declaration {
                continue;
            }
            self.expansion_names = Some(ExpansionNames {
                function: fid,
                blocks: None,
                locals: None,
            });
            let blocks: Vec<BlockId> = self.functions[fid]
                .blocks_in_order()
                .map(|(block, _)| block)
                .collect();
            let mut pending = Vec::new();
            // Reuse each block's old instruction buffer as the next block's
            // output buffer, so a module of many small blocks does not
            // allocate one vector per block.
            let mut reordered = Vec::new();
            for block in blocks {
                let original = std::mem::take(&mut self.functions[fid].blocks[block].insts);
                reordered.clear();
                reordered.reserve(original.len());
                for &inst in &original {
                    if matches!(self.functions[fid].insts[inst].kind, InstKind::Phi { .. }) {
                        reordered.push(inst);
                        continue;
                    }
                    pending.clear();
                    let mut kind = std::mem::replace(
                        &mut self.functions[fid].insts[inst].kind,
                        InstKind::Ret { value: None },
                    );
                    for_each_operand_mut(&mut kind, |operand| {
                        if let Some(expanded) =
                            self.expand_removed_const_operand(fid, block, *operand, &mut pending)
                        {
                            *operand = expanded;
                        }
                    });
                    self.functions[fid].insts[inst].kind = kind;
                    reordered.append(&mut pending);
                    reordered.push(inst);
                }
                self.functions[fid].blocks[block].insts = std::mem::take(&mut reordered);
                reordered = original;
            }
            self.expand_phi_const_exprs(fid);
        }
        self.expansion_names = None;
        self.scalable_types = ScalableTypes::default();
    }

    fn expand_phi_const_exprs(&mut self, fid: FuncId) {
        let blocks: Vec<BlockId> = self.functions[fid]
            .blocks_in_order()
            .map(|(block, _)| block)
            .collect();
        // Edge blocks in the order they are made.
        let mut edges: Vec<((BlockId, BlockId), BlockId)> = Vec::with_capacity(blocks.len());
        for target in blocks {
            // A target's phis share one edge per predecessor. Most targets have
            // one or two, where a linear scan beats a map; use the map after
            // eight so a target with many predecessors stays linear.
            let mut edge_of = [(BlockId::from_raw(0), BlockId::from_raw(0)); 8];
            let mut edge_len = 0;
            let mut edge_map: FastHashMap<BlockId, BlockId> = FastHashMap::default();
            let mut edge_large = false;
            let phis: Vec<InstId> = self.functions[fid].blocks[target]
                .insts
                .iter()
                .copied()
                .filter(|inst| {
                    matches!(self.functions[fid].insts[*inst].kind, InstKind::Phi { .. })
                })
                .collect();
            for phi in phis {
                let (mut incoming, fastmath) = match &mut self.functions[fid].insts[phi].kind {
                    InstKind::Phi {
                        incoming, fastmath, ..
                    } => (std::mem::take(incoming), *fastmath),
                    _ => continue,
                };
                // Rewrite in place: every incoming value yields at most one
                // output, so the old buffer is also the new one.
                let mut write = 0;
                // The first value from each predecessor. Most phis have one or
                // two incoming values, where a linear scan beats a hash map;
                // switch to the map after eight to stay linear for wide phis.
                let mut seen = [(BlockId::from_raw(0), Operand::local(0, 0)); 8];
                let mut seen_len = 0;
                let mut seen_map: FastHashMap<BlockId, Operand> = FastHashMap::default();
                let mut large = false;
                for read in 0..incoming.len() {
                    let (operand, pred) = incoming[read];
                    let edge = if edge_large {
                        edge_map.get(&pred).copied()
                    } else {
                        edge_of[..edge_len]
                            .iter()
                            .find(|(seen, _)| *seen == pred)
                            .map(|(_, edge)| *edge)
                    };
                    let previous = if large {
                        seen_map.get(&pred).copied()
                    } else {
                        seen[..seen_len]
                            .iter()
                            .find(|(seen, _)| *seen == pred)
                            .map(|(_, value)| *value)
                    };
                    if let Some(previous) = previous {
                        // LLVM keeps a duplicate incoming only while the edge
                        // has not been split off into a constexpr block.
                        if edge.is_none() {
                            incoming[write] = (previous, pred);
                            write += 1;
                        }
                        continue;
                    }
                    let value = if self.operand_has_removed_const_expr(operand) {
                        let edge = match edge {
                            Some(edge) => edge,
                            None => {
                                let name = self.unique_block_symbol(fid, "phi.constexpr");
                                let edge = self.functions[fid].add_block(Some(name));
                                edges.push(((pred, target), edge));
                                if edge_large {
                                    edge_map.insert(pred, edge);
                                } else {
                                    edge_of[edge_len] = (pred, edge);
                                    edge_len += 1;
                                    if edge_len == 8 {
                                        edge_map.extend(edge_of);
                                        edge_large = true;
                                    }
                                }
                                edge
                            }
                        };
                        match operand.kind() {
                            OperandKind::Const(cid) => match &self.constants[cid].kind {
                                ConstKind::Expr(expr) => {
                                    let mut pending = Vec::new();
                                    self.expand_removed_const_expr(
                                        fid,
                                        edge,
                                        operand.ty,
                                        expr.clone(),
                                        &mut pending,
                                    )
                                    .unwrap_or(operand)
                                }
                                _ => operand,
                            },
                            _ => operand,
                        }
                    } else {
                        operand
                    };
                    if large {
                        seen_map.insert(pred, value);
                    } else {
                        seen[seen_len] = (pred, value);
                        seen_len += 1;
                        if seen_len == 8 {
                            seen_map.extend(seen);
                            large = true;
                        }
                    }
                    incoming[write] = (value, pred);
                    write += 1;
                }
                incoming.truncate(write);
                self.functions[fid].insts[phi].kind = InstKind::Phi { incoming, fastmath };
            }
        }
        if edges.is_empty() {
            return;
        }
        // Each target's phis are rewritten once for all of its edge blocks,
        // and the blocks are reordered once: per edge, both were linear.
        let mut successor_redirects: FastHashMap<BlockId, FastHashMap<BlockId, BlockId>> =
            FastHashMap::default();
        let mut moves = Vec::with_capacity(edges.len());
        for &((from, to), edge) in &edges {
            self.functions[fid].add_inst(edge, Instruction::new(InstKind::Br { dest: to }));
            successor_redirects
                .entry(from)
                .or_default()
                .insert(to, edge);
            moves.push((edge, to));
        }
        // One scan of each predecessor's terminator: a switch with many
        // rewritten targets was scanned once per target.
        for (from, redirect) in successor_redirects {
            self.replace_successors(fid, from, &redirect);
        }
        // Edges are made target by target, so a target's redirects are one
        // contiguous slice; no per-target map is needed.
        let mut start = 0;
        while start < edges.len() {
            let target = edges[start].0.1;
            let mut redirect = Vec::new();
            while start < edges.len() && edges[start].0.1 == target {
                let ((from, _), edge) = edges[start];
                redirect.push((from, edge));
                start += 1;
            }
            self.redirect_phi_predecessors(fid, target, &redirect);
        }
        self.functions[fid].move_blocks_before(&moves);
    }

    /// Replaces, in the phis of `target`, each predecessor in `redirect` by
    /// its edge block.
    fn redirect_phi_predecessors(
        &mut self,
        fid: FuncId,
        target: BlockId,
        redirect: &[(BlockId, BlockId)],
    ) {
        // Most targets have one redirect; a map only pays for wide ones.
        let redirect_map = (redirect.len() > 8).then(|| {
            redirect
                .iter()
                .copied()
                .collect::<FastHashMap<BlockId, BlockId>>()
        });
        let phis: Vec<InstId> = self.functions[fid].blocks[target]
            .insts
            .iter()
            .copied()
            .filter(|inst| matches!(self.functions[fid].insts[*inst].kind, InstKind::Phi { .. }))
            .collect();
        let mut kept: FastHashSet<BlockId> = FastHashSet::default();
        for phi in phis {
            if let InstKind::Phi { incoming, .. } = &mut self.functions[fid].insts[phi].kind {
                kept.clear_for_reuse();
                let mut rewritten = Vec::with_capacity(incoming.len());
                for (value, pred) in incoming.drain(..) {
                    // An edge block carries every edge from its predecessor
                    // to `target`, so its entries collapse to one. Unsplit
                    // predecessors keep one entry per edge, matching LLVM's
                    // BitcodeReader.
                    let edge = match &redirect_map {
                        Some(map) => map.get(&pred).copied(),
                        None => redirect
                            .iter()
                            .find(|(from, _)| *from == pred)
                            .map(|(_, edge)| *edge),
                    };
                    let pred = match edge {
                        Some(edge) if !kept.insert(edge) => continue,
                        Some(edge) => edge,
                        None => pred,
                    };
                    rewritten.push((value, pred));
                }
                *incoming = rewritten;
            }
        }
    }

    fn operand_has_removed_const_expr(&self, operand: Operand) -> bool {
        fn push_operand(stack: &mut Vec<ConstId>, operand: Operand) {
            if let OperandKind::Const(id) = operand.kind() {
                stack.push(id);
            }
        }

        let OperandKind::Const(root) = operand.kind() else {
            return false;
        };
        let mut seen = FastHashSet::default();
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if !seen.insert(id) {
                continue;
            }
            let ConstKind::Expr(expr) = &self.constants[id].kind else {
                continue;
            };
            if is_removed_const_expr(expr) {
                return true;
            }
            match expr {
                ConstExpr::Gep(gep) => {
                    push_operand(&mut stack, gep.ptr);
                    for index in &gep.indices {
                        push_operand(&mut stack, index.value);
                    }
                }
                ConstExpr::Cast { value, .. }
                | ConstExpr::DsoLocalEquivalent { value }
                | ConstExpr::NoCfi { value }
                | ConstExpr::Unary { value, .. } => push_operand(&mut stack, *value),
                ConstExpr::Select {
                    cond,
                    true_value,
                    false_value,
                } => {
                    push_operand(&mut stack, *cond);
                    push_operand(&mut stack, *true_value);
                    push_operand(&mut stack, *false_value);
                }
                ConstExpr::Cmp { lhs, rhs, .. } | ConstExpr::Binary { lhs, rhs, .. } => {
                    push_operand(&mut stack, *lhs);
                    push_operand(&mut stack, *rhs);
                }
                ConstExpr::InsertElement {
                    vector,
                    value,
                    index,
                } => {
                    push_operand(&mut stack, *vector);
                    push_operand(&mut stack, *value);
                    push_operand(&mut stack, *index);
                }
                ConstExpr::ExtractElement { vector, index } => {
                    push_operand(&mut stack, *vector);
                    push_operand(&mut stack, *index);
                }
                ConstExpr::ShuffleVector { lhs, rhs, mask } => {
                    push_operand(&mut stack, *lhs);
                    push_operand(&mut stack, *rhs);
                    push_operand(&mut stack, *mask);
                }
                ConstExpr::Ptrauth { operands } => {
                    for operand in operands {
                        push_operand(&mut stack, *operand);
                    }
                }
            }
        }
        false
    }

    fn unique_block_symbol(&mut self, fid: FuncId, base: &'static str) -> Symbol {
        let mut names = self.expansion_names_for(fid);
        let function = &self.functions[fid];
        let blocks = names.blocks.get_or_insert_with(|| {
            UniqueNames::new(
                function
                    .blocks_in_order()
                    .filter_map(|(_, block)| block.name()),
            )
        });
        let symbol = blocks.pick(&mut self.interner, base);
        self.expansion_names = Some(names);
        symbol
    }

    /// The expansion names of `fid`, taken out of the module.
    fn expansion_names_for(&mut self, fid: FuncId) -> ExpansionNames {
        self.expansion_names
            .take()
            .filter(|names| names.function == fid)
            .unwrap_or(ExpansionNames {
                function: fid,
                blocks: None,
                locals: None,
            })
    }

    fn replace_successors(
        &mut self,
        fid: FuncId,
        block: BlockId,
        redirect: &FastHashMap<BlockId, BlockId>,
    ) {
        let Some(inst) = self.functions[fid].blocks[block].insts.last().copied() else {
            return;
        };
        let replace = |dest: &mut BlockId| {
            if let Some(&new) = redirect.get(dest) {
                *dest = new;
            }
        };
        match &mut self.functions[fid].insts[inst].kind {
            InstKind::Br { dest } => replace(dest),
            InstKind::CondBr {
                then_block,
                else_block,
                ..
            } => {
                replace(then_block);
                replace(else_block);
            }
            InstKind::Switch { default, cases, .. } => {
                replace(default);
                for (_, dest) in cases.iter_mut() {
                    replace(dest);
                }
            }
            InstKind::Invoke {
                normal_dest,
                unwind_dest,
                ..
            } => {
                replace(normal_dest);
                replace(unwind_dest);
            }
            InstKind::CallBr {
                default_dest,
                indirect_dests,
                ..
            } => {
                replace(default_dest);
                for dest in indirect_dests.iter_mut() {
                    replace(dest);
                }
            }
            _ => {}
        }
    }

    fn expand_removed_const_operand(
        &mut self,
        fid: FuncId,
        block: BlockId,
        operand: Operand,
        pending: &mut Vec<InstId>,
    ) -> Option<Operand> {
        let OperandKind::Const(cid) = operand.kind() else {
            return None;
        };
        let expr = match &self.constants[cid].kind {
            ConstKind::Expr(expr) => expr.clone(),
            _ => return None,
        };
        self.expand_removed_const_expr(fid, block, operand.ty, expr, pending)
    }

    fn type_has_scalable_vector(&mut self, ty: TypeId) -> bool {
        self.scalable_types.contains(&self.types, ty)
    }

    fn expand_removed_const_expr(
        &mut self,
        fid: FuncId,
        block: BlockId,
        ty: TypeId,
        expr: ConstExpr,
        pending: &mut Vec<InstId>,
    ) -> Option<Operand> {
        if is_removed_const_expr(&expr) {
            return match expr {
                ConstExpr::Cmp {
                    pred,
                    is_float,
                    lhs,
                    rhs,
                } => {
                    let lhs = self
                        .expand_removed_const_operand(fid, block, lhs, pending)
                        .unwrap_or(lhs);
                    let rhs = self
                        .expand_removed_const_operand(fid, block, rhs, pending)
                        .unwrap_or(rhs);
                    let kind = if is_float {
                        InstKind::FCmp {
                            pred: FcmpPred::from_code(u64::from(pred))?,
                            flags: FastMath::default(),
                            lhs,
                            rhs,
                        }
                    } else {
                        InstKind::ICmp {
                            pred: IcmpPred::from_code(u64::from(pred))?,
                            samesign: false,
                            lhs,
                            rhs,
                        }
                    };
                    Some(self.emit_const_expr_inst(fid, block, kind, ty, pending))
                }
                ConstExpr::Select {
                    cond,
                    true_value,
                    false_value,
                } => {
                    let cond = self
                        .expand_removed_const_operand(fid, block, cond, pending)
                        .unwrap_or(cond);
                    let on_true = self
                        .expand_removed_const_operand(fid, block, true_value, pending)
                        .unwrap_or(true_value);
                    let on_false = self
                        .expand_removed_const_operand(fid, block, false_value, pending)
                        .unwrap_or(false_value);
                    let kind = InstKind::Select {
                        cond,
                        on_true,
                        on_false,
                        fastmath: FastMath::default(),
                    };
                    Some(self.emit_const_expr_inst(fid, block, kind, ty, pending))
                }
                ConstExpr::Unary { op: 0, value } => {
                    let value = self
                        .expand_removed_const_operand(fid, block, value, pending)
                        .unwrap_or(value);
                    let kind = InstKind::FNeg {
                        flags: FastMath::default(),
                        value,
                    };
                    Some(self.emit_const_expr_inst(fid, block, kind, ty, pending))
                }
                ConstExpr::Binary {
                    op,
                    lhs,
                    rhs,
                    flags,
                } => {
                    let lhs = self
                        .expand_removed_const_operand(fid, block, lhs, pending)
                        .unwrap_or(lhs);
                    let rhs = self
                        .expand_removed_const_operand(fid, block, rhs, pending)
                        .unwrap_or(rhs);
                    let (int_flags, fastmath) = if is_float_binop(op) {
                        (IntFlags::default(), FastMath::from_bits(u64::from(flags)))
                    } else {
                        (int_flags_from_const(op, flags), FastMath::default())
                    };
                    let kind = InstKind::Binary {
                        op,
                        flags: int_flags,
                        fastmath,
                        lhs,
                        rhs,
                    };
                    Some(self.emit_const_expr_inst(fid, block, kind, ty, pending))
                }
                ConstExpr::Cast { op, value } => {
                    let value = self
                        .expand_removed_const_operand(fid, block, value, pending)
                        .unwrap_or(value);
                    let kind = InstKind::Cast {
                        op,
                        value,
                        to: ty,
                        flags: 0,
                    };
                    Some(self.emit_const_expr_inst(fid, block, kind, ty, pending))
                }
                _ => None,
            };
        }
        match expr {
            ConstExpr::Gep(gep) if self.type_has_scalable_vector(gep.source_ty) => {
                let ptr = self
                    .expand_removed_const_operand(fid, block, gep.ptr, pending)
                    .unwrap_or(gep.ptr);
                let indices = gep
                    .indices
                    .into_iter()
                    .map(|mut index| {
                        index.value = self
                            .expand_removed_const_operand(fid, block, index.value, pending)
                            .unwrap_or(index.value);
                        index
                    })
                    .collect();
                let kind = InstKind::Gep {
                    flags: gep.flags as u8,
                    source_ty: gep.source_ty,
                    ptr,
                    indices,
                };
                Some(self.emit_const_expr_inst(fid, block, kind, ty, pending))
            }
            ConstExpr::Cast { op, value } => {
                let (value, changed) =
                    match self.expand_removed_const_operand(fid, block, value, pending) {
                        Some(value) => (value, true),
                        None => (value, false),
                    };
                if !changed {
                    return None;
                }
                let kind = InstKind::Cast {
                    op,
                    value,
                    to: ty,
                    flags: 0,
                };
                Some(self.emit_const_expr_inst(fid, block, kind, ty, pending))
            }
            ConstExpr::Binary {
                op,
                lhs,
                rhs,
                flags,
            } => {
                let (lhs, lhs_changed) =
                    match self.expand_removed_const_operand(fid, block, lhs, pending) {
                        Some(lhs) => (lhs, true),
                        None => (lhs, false),
                    };
                let (rhs, rhs_changed) =
                    match self.expand_removed_const_operand(fid, block, rhs, pending) {
                        Some(rhs) => (rhs, true),
                        None => (rhs, false),
                    };
                if !lhs_changed && !rhs_changed {
                    return None;
                }
                let (int_flags, fastmath) = if is_float_binop(op) {
                    (IntFlags::default(), FastMath::from_bits(u64::from(flags)))
                } else {
                    (int_flags_from_const(op, flags), FastMath::default())
                };
                let kind = InstKind::Binary {
                    op,
                    flags: int_flags,
                    fastmath,
                    lhs,
                    rhs,
                };
                Some(self.emit_const_expr_inst(fid, block, kind, ty, pending))
            }
            ConstExpr::ExtractElement { vector, index } => {
                let (vector, vector_changed) =
                    match self.expand_removed_const_operand(fid, block, vector, pending) {
                        Some(vector) => (vector, true),
                        None => (vector, false),
                    };
                let (index, index_changed) =
                    match self.expand_removed_const_operand(fid, block, index, pending) {
                        Some(index) => (index, true),
                        None => (index, false),
                    };
                if !vector_changed && !index_changed {
                    return None;
                }
                let kind = InstKind::ExtractElement { vector, index };
                Some(self.emit_const_expr_inst(fid, block, kind, ty, pending))
            }
            ConstExpr::InsertElement {
                vector,
                value,
                index,
            } => {
                let (vector, vector_changed) =
                    match self.expand_removed_const_operand(fid, block, vector, pending) {
                        Some(vector) => (vector, true),
                        None => (vector, false),
                    };
                let (value, value_changed) =
                    match self.expand_removed_const_operand(fid, block, value, pending) {
                        Some(value) => (value, true),
                        None => (value, false),
                    };
                let (index, index_changed) =
                    match self.expand_removed_const_operand(fid, block, index, pending) {
                        Some(index) => (index, true),
                        None => (index, false),
                    };
                if !vector_changed && !value_changed && !index_changed {
                    return None;
                }
                let kind = InstKind::InsertElement {
                    vector,
                    value,
                    index,
                };
                Some(self.emit_const_expr_inst(fid, block, kind, ty, pending))
            }
            ConstExpr::ShuffleVector { lhs, rhs, mask } => {
                let (first, first_changed) =
                    match self.expand_removed_const_operand(fid, block, lhs, pending) {
                        Some(first) => (first, true),
                        None => (lhs, false),
                    };
                let (second, second_changed) =
                    match self.expand_removed_const_operand(fid, block, rhs, pending) {
                        Some(second) => (second, true),
                        None => (rhs, false),
                    };
                let (mask, mask_changed) =
                    match self.expand_removed_const_operand(fid, block, mask, pending) {
                        Some(mask) => (mask, true),
                        None => (mask, false),
                    };
                if !first_changed && !second_changed && !mask_changed {
                    return None;
                }
                let kind = InstKind::ShuffleVector {
                    first,
                    second,
                    mask,
                };
                Some(self.emit_const_expr_inst(fid, block, kind, ty, pending))
            }
            _ => None,
        }
    }

    fn emit_const_expr_inst(
        &mut self,
        fid: FuncId,
        block: BlockId,
        kind: InstKind,
        ty: TypeId,
        pending: &mut Vec<InstId>,
    ) -> Operand {
        let name = self.unique_local_symbol(fid, "constexpr");
        let function = &mut self.functions[fid];
        let inst = function.add_inst(block, Instruction::new(kind));
        let local = function.add_local(Some(name), ty, inst);
        function.set_inst_result(inst, Some(local));
        pending.push(inst);
        Operand::local(ty, local)
    }

    fn unique_local_symbol(&mut self, fid: FuncId, base: &'static str) -> Symbol {
        let mut names = self.expansion_names_for(fid);
        let function = &self.functions[fid];
        let locals = names.locals.get_or_insert_with(|| {
            UniqueNames::new(
                (0..function.locals.len()).filter_map(|local| function.local_name(local as u32)),
            )
        });
        let symbol = locals.pick(&mut self.interner, base);
        self.expansion_names = Some(names);
        symbol
    }

    /// Upgrades the legacy `clang.arc.use` runtime function to its intrinsic
    /// spelling, matching `UpgradeIntrinsicFunction`.
    pub fn upgrade_pointer_vector_bitcasts(&mut self) {
        struct Work {
            function: FuncId,
            block: BlockId,
            inst: crate::inst::InstId,
            value: Operand,
            to: TypeId,
            result: Option<LocalId>,
        }

        fn pointer_addrspace(module: &Module, ty: TypeId) -> Option<u32> {
            match module.types.get(ty) {
                Type::Pointer(addrspace) => Some(*addrspace),
                Type::Vector { elem, .. } => match module.types.get(*elem) {
                    Type::Pointer(addrspace) => Some(*addrspace),
                    _ => None,
                },
                _ => None,
            }
        }

        let mut work = Vec::new();
        for (function_id, function) in self.functions.iter() {
            for (block_id, block) in function.blocks.iter() {
                for &inst_id in &block.insts {
                    let crate::inst::InstKind::Cast {
                        op: crate::inst::CastOp::BitCast,
                        value,
                        to,
                        ..
                    } = function.insts[inst_id].kind
                    else {
                        continue;
                    };
                    let (Some(source), Some(destination)) = (
                        pointer_addrspace(self, value.ty),
                        pointer_addrspace(self, to),
                    ) else {
                        continue;
                    };
                    if source != destination {
                        work.push(Work {
                            function: function_id,
                            block: block_id,
                            inst: inst_id,
                            value,
                            to,
                            result: function.inst_result(inst_id),
                        });
                    }
                }
            }
        }

        let i64_ty = self.types.int(64);
        for item in work {
            let Some(old_result) = item.result else {
                continue;
            };
            let function = &mut self.functions[item.function];
            let original_len = function.blocks[item.block].insts.len();
            let ptrtoint = function.add_inst(
                item.block,
                crate::inst::Instruction::new(crate::inst::InstKind::Cast {
                    op: crate::inst::CastOp::PtrToInt,
                    value: item.value,
                    to: i64_ty,
                    flags: 0,
                }),
            );
            let temp = function.add_local(None, i64_ty, ptrtoint);
            function.set_inst_result(ptrtoint, Some(temp));
            let inttoptr = function.add_inst(
                item.block,
                crate::inst::Instruction::new(crate::inst::InstKind::Cast {
                    op: crate::inst::CastOp::IntToPtr,
                    value: Operand::local(i64_ty, temp),
                    to: item.to,
                    flags: 0,
                }),
            );
            function.set_local_type(old_result, item.to);
            function.set_inst_result(inttoptr, Some(old_result));
            function.defer_inst_replacement(
                item.block,
                original_len,
                item.inst,
                &[ptrtoint, inttoptr],
            );
            function.set_inst_result(item.inst, None);
        }
        for function in self.functions.values_mut() {
            function.flush_inst_replacements();
        }
    }

    pub fn upgrade_clang_arc_use(&mut self) {
        let legacy = self.intern("clang.arc.use");
        let Some(id) = self.function_named(legacy) else {
            return;
        };
        let intrinsic = self.intern("llvm.objc.clang.arc.use");
        let void_ty = self.types.void();
        let fn_ty = self.types.function(void_ty, Vec::new(), true);
        let target = match self.function_named(intrinsic) {
            Some(target) => target,
            None => self.add_function(Function::new(intrinsic, fn_ty)),
        };
        if self.functions[target].is_declaration {
            self.functions[target].replace_signature(fn_ty, &[]);
        }
        if self.functions[target]
            .attrs
            .iter()
            .all(|attr| attr.0 != "nounwind")
        {
            Arc::make_mut(&mut self.functions[target].attrs)
                .push(crate::inst::Attribute("nounwind".into()));
        }
        let mut calls = Vec::new();
        for (function_id, function) in self.functions.iter() {
            for (inst_id, inst) in function.insts.iter() {
                if let InstKind::Call { data, .. } = &inst.kind
                    && matches!(data.callee.kind(), OperandKind::Function(callee) if callee == id)
                {
                    calls.push((function_id, inst_id));
                }
            }
        }
        for (function_id, inst_id) in calls {
            if let InstKind::Call { data, .. } =
                &mut self.functions[function_id].insts[inst_id].kind
            {
                data.callee = Operand::function(fn_ty, target);
                data.fn_ty = fn_ty;
                data.ret_ty = void_ty;
                data.arg_attrs.clear();
                data.ret_attrs = Arc::new(Vec::new());
                data.attr_group = None;
                data.attrs = Arc::new(Vec::new());
            }
        }
        self.move_function_to_end(target);
    }

    /// Retires the legacy `clang.arc.use` declaration when every reference to
    /// it has been redirected or resolved.
    ///
    /// Callers must run this after module-level operands (global initializers,
    /// personalities, prefixes and prologues) are resolved: the bitcode reader
    /// upgrades calls before those pending references exist.
    pub fn retire_unused_clang_arc_use(&mut self) {
        let legacy = self.intern("clang.arc.use");
        let Some(id) = self.function_named(legacy) else {
            return;
        };
        if !self.functions[id].is_declaration || self.function_has_other_use(id) {
            return;
        }
        self.retire_function(id);
        // The verifier ignores hidden `.remangle.` placeholders; the legacy
        // name is no longer a declaration once its calls are redirected.
        self.functions[id].name = self.intern(".remangle.clang.arc.use");
    }

    fn function_has_other_use(&mut self, id: FuncId) -> bool {
        let mut used = false;
        for function in self.functions.values_mut() {
            if [
                function.personality(),
                function.prefix(),
                function.prologue(),
            ]
            .into_iter()
            .flatten()
            .any(|operand| matches!(operand.kind(), OperandKind::Function(callee) if callee == id))
            {
                used = true;
            }
            for inst in function.insts.values_mut() {
                for_each_operand_mut(&mut inst.kind, |operand| {
                    if matches!(operand.kind(), OperandKind::Function(callee) if callee == id) {
                        used = true;
                    }
                });
            }
        }
        for constant in self.constants.values_mut() {
            match &mut constant.kind {
                ConstKind::Function(function) if *function == id => used = true,
                ConstKind::BlockAddress { function, .. } if *function == id => {
                    used = true;
                }
                ConstKind::Expr(expr) => for_each_const_expr_operand_mut(expr, |operand| {
                    if matches!(operand.kind(), OperandKind::Function(callee) if callee == id) {
                        used = true;
                    }
                }),
                _ => {}
            }
        }
        used
    }

    /// Returns the source-order rank assigned to a function.
    pub fn function_order_of(&self, id: FuncId) -> u32 {
        self.function_order
            .get(id.index())
            .copied()
            .unwrap_or(u32::MAX)
    }

    /// Returns the source-order rank assigned to a global.
    pub fn global_order_of(&self, id: GlobalId) -> u32 {
        self.global_order
            .get(id.index())
            .copied()
            .unwrap_or(u32::MAX)
    }

    /// Moves a function to the end of the source order.
    pub fn move_function_to_end(&mut self, id: FuncId) {
        if self.function_order.len() <= id.index() {
            self.function_order.resize(id.index() + 1, u32::MAX);
        }
        self.function_order[id.index()] = self.next_order;
        self.next_order += 1;
        self.invalidate_unnamed_slots();
    }

    /// Gives every function without an explicit slot one, in insertion order.
    pub fn assign_missing_function_order(&mut self) {
        let ids: Vec<FuncId> = self.functions.iter().map(|(id, _)| id).collect();
        for id in ids {
            if self
                .function_order
                .get(id.index())
                .copied()
                .unwrap_or(u32::MAX)
                == u32::MAX
            {
                if self.function_order.len() <= id.index() {
                    self.function_order.resize(id.index() + 1, u32::MAX);
                }
                self.function_order[id.index()] = self.next_order;
                self.next_order += 1;
            }
        }
        self.invalidate_unnamed_slots();
    }

    /// Exchanges the emission slots of two functions.
    pub fn swap_function_order(&mut self, a: FuncId, b: FuncId) {
        let len = a.index().max(b.index()) + 1;
        if self.function_order.len() < len {
            self.function_order.resize(len, u32::MAX);
        }
        self.function_order.swap(a.index(), b.index());
        self.invalidate_unnamed_slots();
    }

    /// Retargets every reference to `from` onto `to` and hides `from`.
    ///
    /// Used when an auto-upgraded intrinsic declaration collapses onto an
    /// existing canonical declaration.
    pub fn merge_function(&mut self, from: FuncId, to: FuncId) {
        self.merge_functions(&[(from, to)]);
    }

    /// `merge_function` for many pairs in one module walk.
    ///
    /// A pass that collapses many declarations otherwise scans every
    /// instruction and constant once per pair.
    pub fn merge_functions(&mut self, merges: &[(FuncId, FuncId)]) {
        let mut redirect: FastHashMap<FuncId, FuncId> = FastHashMap::default();
        for &(from, to) in merges {
            if from != to {
                redirect.insert(from, to);
            }
        }
        if redirect.is_empty() {
            return;
        }
        let mut resolved: FastHashMap<FuncId, FuncId> = FastHashMap::default();
        for &id in redirect.keys() {
            let mut current = id;
            let mut path = Vec::new();
            let mut seen: FastHashSet<FuncId> = FastHashSet::default();
            loop {
                if let Some(&target) = resolved.get(&current) {
                    current = target;
                    break;
                }
                if !seen.insert(current) {
                    break;
                }
                path.push(current);
                let Some(&next) = redirect.get(&current) else {
                    break;
                };
                current = next;
            }
            for entry in path {
                resolved.insert(entry, current);
            }
        }
        resolved.retain(|id, target| id != target);
        if resolved.is_empty() {
            return;
        }
        for &(from, to) in merges {
            if from == to {
                continue;
            }
            let target = resolved.get(&to).copied().unwrap_or(to);
            if target != from
                && self.functions[from].param_count() > self.functions[target].param_count()
            {
                let source = self.functions[from].clone();
                self.functions[target].copy_signature_from(&source);
            }
        }
        self.redirect_functions(merges);
        for &(from, to) in merges {
            if from == to {
                continue;
            }
            let old_name = self.functions[from].name;
            self.remove_function_name_if_matches(old_name, from);
            self.functions[from].ty = INVALID_TYPE;
            self.functions[from].is_placeholder = true;
        }
    }

    /// Retargets every instruction operand and constant that refers to the
    /// first function of a pair onto the second, in one pass over the
    /// module. A pair's target may itself be retargeted by a later pair; each
    /// reference ends at the last function of the chain.
    pub fn redirect_functions(&mut self, pairs: &[(FuncId, FuncId)]) {
        if pairs.is_empty() {
            return;
        }
        let len = pairs
            .iter()
            .map(|(from, to)| from.index().max(to.index()) + 1)
            .max()
            .unwrap_or(0);
        let mut next: Vec<Option<FuncId>> = vec![None; len];
        for (from, to) in pairs {
            if from != to {
                next[from.index()] = Some(*to);
            }
        }
        // Resolve each chain once: a function's final target is that of the
        // function it points at, and a chain can be no longer than the pairs.
        let mut target: Vec<Option<FuncId>> = vec![None; len];
        for (from, _) in pairs {
            let mut chain = Vec::new();
            let mut current = *from;
            while let Some(step) = next.get(current.index()).copied().flatten() {
                if let Some(resolved) = target[current.index()] {
                    current = resolved;
                    break;
                }
                chain.push(current);
                current = step;
                if chain.len() > pairs.len() {
                    break;
                }
            }
            for id in chain {
                target[id.index()] = Some(current);
            }
        }
        let target_types: Vec<Option<(FuncId, TypeId)>> = target
            .iter()
            .map(|to| to.map(|to| (to, self.functions[to].ty)))
            .collect();
        let lookup = |id: FuncId| target_types.get(id.index()).copied().flatten();
        // Use-list work is only needed when a directive names a function
        // whose references this rewrite retargets. Otherwise the one-pass
        // operand rewrite below is the whole job.
        let affected_final: FastHashSet<FuncId> = pairs
            .iter()
            .map(|(from, _)| target[from.index()].unwrap_or(*from))
            .collect();
        let mut first_orders: FastHashMap<FuncId, Vec<u32>> = FastHashMap::default();
        first_orders.reserve(self.use_list_orders.len());
        for order in &self.use_list_orders {
            if let UseListTarget::Function(id) = order.target {
                first_orders
                    .entry(id)
                    .or_insert_with(|| order.indices.clone());
            }
        }
        let needs_orders = first_orders.keys().any(|id| {
            affected_final.contains(id) || target.get(id.index()).copied().flatten().is_some()
        });
        let mut desired: Option<Vec<Vec<UseEdge>>> = None;
        let mut contributors: Option<Vec<Vec<FuncId>>> = None;
        if needs_orders {
            let mut original: FastHashSet<FuncId> = affected_final.clone();
            for (from, to) in pairs {
                original.insert(*from);
                original.insert(*to);
            }
            let before = collect_function_uses(self, &original);
            let mut ordered: Vec<Vec<UseEdge>> = vec![Vec::new(); before.len()];
            for (id, edges) in before.into_iter().enumerate() {
                let mut edges = edges;
                if let Some(order_indices) = first_orders.get(&FuncId::from_raw(id as u32))
                    && order_indices.len() == edges.len()
                {
                    let mut ranked: Vec<(u32, UseEdge)> = edges
                        .iter()
                        .enumerate()
                        .map(|(index, edge)| (order_indices[index], *edge))
                        .collect();
                    ranked.sort_by_key(|(rank, _)| *rank);
                    edges = ranked.into_iter().map(|(_, edge)| edge).collect();
                } else {
                    // Without a directive the final use list is the reverse
                    // of creation order, as `Value::addUse` prepends.
                    edges.reverse();
                }
                ordered[id] = edges;
            }
            let mut moved: Vec<Vec<FuncId>> = vec![Vec::new(); self.functions.len()];
            let mut moved_seen: FastHashSet<(FuncId, FuncId)> = FastHashSet::default();
            moved_seen.reserve(pairs.len());
            for (from, _) in pairs {
                let final_id = target[from.index()].unwrap_or(*from);
                if final_id != *from && moved_seen.insert((final_id, *from)) {
                    moved[final_id.index()].push(*from);
                }
            }
            for final_id in &affected_final {
                if moved_seen.insert((*final_id, *final_id)) {
                    moved[final_id.index()].push(*final_id);
                }
            }
            desired = Some(ordered);
            contributors = Some(moved);
        }
        let rewrite = |operand: &mut Operand| {
            if let OperandKind::Function(id) = operand.kind()
                && let Some((to, ty)) = lookup(id)
            {
                operand.ty = ty;
                operand.set_kind(OperandKind::Function(to));
            }
        };
        for function in self.functions.values_mut() {
            for inst in function.insts.values_mut() {
                for_each_operand_mut(&mut inst.kind, rewrite);
            }
        }
        for constant in self.constants.values_mut() {
            match &mut constant.kind {
                ConstKind::Function(id) => {
                    if let Some((to, _)) = lookup(*id) {
                        *id = to;
                    }
                }
                ConstKind::BlockAddress { function, .. } => {
                    if let Some((to, _)) = lookup(*function) {
                        *function = to;
                    }
                }
                ConstKind::Expr(expr) => for_each_const_expr_operand_mut(expr, rewrite),
                _ => {}
            }
        }
        let (Some(desired), Some(contributors)) = (desired, contributors) else {
            return;
        };
        // Calls keep their instruction positions after the rewrite, so the
        // final permutation is built from the uses the writer will see.
        let edges_after = collect_function_uses(self, &affected_final);
        let mut rebuilt = Vec::new();
        for final_id in &affected_final {
            let Some(after) = edges_after.get(final_id.index()) else {
                continue;
            };
            if after.is_empty() {
                continue;
            }
            let mut combined = Vec::new();
            if let Some(list) = contributors.get(final_id.index()) {
                // Each merge prepends its victim's uses, so later merges end
                // up ahead of earlier ones; the survivor's own uses stay last.
                for contributor in list.iter().filter(|id| **id != *final_id).rev() {
                    let Some(edges) = desired.get(contributor.index()) else {
                        continue;
                    };
                    // Moving a victim's uses reverses them, as
                    // `replaceAllUsesWith` walks the list.
                    combined.extend(edges.iter().rev().copied());
                }
                if let Some(edges) = desired.get(final_id.index()) {
                    combined.extend(edges.iter().copied());
                }
            }
            let mut position: FastHashMap<UseEdge, u32> = FastHashMap::default();
            position.reserve(combined.len());
            for (index, edge) in combined.iter().enumerate() {
                position.insert(*edge, index as u32);
            }
            let mut indices = Vec::with_capacity(after.len());
            let mut complete = true;
            for edge in after {
                match position.get(edge) {
                    Some(index) => indices.push(*index),
                    None => {
                        complete = false;
                        break;
                    }
                }
            }
            if !complete || indices.len() != after.len() || indices.len() < 2 {
                continue;
            }
            let scope = after
                .iter()
                .filter_map(|edge| match edge {
                    UseEdge::Operand { function, .. } => Some(*function),
                    _ => None,
                })
                .max_by_key(|function| self.function_order_of(*function));
            rebuilt.push(UseListOrder {
                function: scope,
                target: UseListTarget::Function(*final_id),
                indices,
            });
        }
        let old_orders = std::mem::take(&mut self.use_list_orders);
        self.use_list_orders = old_orders
            .into_iter()
            .filter(|order| {
                !matches!(order.target, UseListTarget::Function(id)
                    if target.get(id.index()).copied().flatten().is_some()
                        || affected_final.contains(&id))
            })
            .chain(rebuilt)
            .collect();
    }

    /// Hides a function that an intrinsic upgrade replaced with other
    /// declarations, without retargeting remaining uses.
    pub fn retire_function(&mut self, id: FuncId) {
        let name = self.functions[id].name;
        self.remove_function_name_if_matches(name, id);
        self.functions[id].ty = INVALID_TYPE;
        self.functions[id].is_placeholder = true;
    }

    /// Returns the function with `name`, creating a placeholder when needed.
    pub fn function_or_insert(&mut self, name: Symbol) -> FuncId {
        if let Some(id) = self.function_named(name) {
            return id;
        }
        let mut function = Function::new(name, INVALID_TYPE);
        function.is_placeholder = true;
        function.addrspace = self.program_address_space();
        let id = self.functions.alloc(function);
        self.insert_function_name(name, id);
        id
    }

    fn is_forward_function_placeholder(&self, id: FuncId) -> bool {
        let function = &self.functions[id];
        function.is_placeholder && self.global_named(function.name).is_some()
    }

    /// Resolves constants that named a symbol before its kind was known.
    ///
    /// Forward references start as function placeholders. Once parsing is
    /// complete, constants pointing at an unresolved placeholder are retargeted
    /// to the real global or function with the same name.
    pub fn resolve_forward_references(&mut self) {
        let mut function_to_global = FastHashMap::default();
        let function_ids: Vec<FuncId> = self.functions.iter().map(|(id, _)| id).collect();
        for id in function_ids {
            if self.is_forward_function_placeholder(id) {
                let global = self.global_named(self.functions[id].name).unwrap();
                function_to_global.insert(id, global);
            }
        }
        let mut global_to_function = FastHashMap::default();
        for (id, global) in self.globals.iter() {
            if !self.types.is_valid(global.ty)
                && let Some(function) = self.function_named(global.name)
            {
                global_to_function.insert(id, function);
            }
        }

        let mut rewrites = Vec::new();
        for (id, constant) in self.constants.iter() {
            match &constant.kind {
                ConstKind::Function(function) => {
                    if let Some(global) = function_to_global.get(function) {
                        rewrites.push((id, ConstKind::Global(*global)));
                    }
                }
                ConstKind::Global(global) => {
                    if let Some(function) = global_to_function.get(global) {
                        rewrites.push((id, ConstKind::Function(*function)));
                    }
                }
                ConstKind::Expr(expr) => {
                    let mut expr = expr.clone();
                    let changed = match &mut expr {
                        ConstExpr::Gep(gep) => {
                            let mut changed = rewrite_forward_operand(
                                &mut gep.ptr,
                                &function_to_global,
                                &global_to_function,
                            );
                            for index in &mut gep.indices {
                                changed |= rewrite_forward_operand(
                                    &mut index.value,
                                    &function_to_global,
                                    &global_to_function,
                                );
                            }
                            changed
                        }
                        ConstExpr::Cast { value, .. } => {
                            rewrite_forward_operand(value, &function_to_global, &global_to_function)
                        }
                        ConstExpr::DsoLocalEquivalent { value } | ConstExpr::NoCfi { value } => {
                            rewrite_forward_operand(value, &function_to_global, &global_to_function)
                        }
                        ConstExpr::Unary { value, .. } => {
                            rewrite_forward_operand(value, &function_to_global, &global_to_function)
                        }
                        ConstExpr::Select {
                            cond,
                            true_value,
                            false_value,
                        } => {
                            rewrite_forward_operand(cond, &function_to_global, &global_to_function)
                                | rewrite_forward_operand(
                                    true_value,
                                    &function_to_global,
                                    &global_to_function,
                                )
                                | rewrite_forward_operand(
                                    false_value,
                                    &function_to_global,
                                    &global_to_function,
                                )
                        }
                        ConstExpr::Cmp { lhs, rhs, .. } | ConstExpr::Binary { lhs, rhs, .. } => {
                            rewrite_forward_operand(lhs, &function_to_global, &global_to_function)
                                | rewrite_forward_operand(
                                    rhs,
                                    &function_to_global,
                                    &global_to_function,
                                )
                        }
                        ConstExpr::InsertElement {
                            vector,
                            value,
                            index,
                        } => {
                            rewrite_forward_operand(
                                vector,
                                &function_to_global,
                                &global_to_function,
                            ) | rewrite_forward_operand(
                                value,
                                &function_to_global,
                                &global_to_function,
                            ) | rewrite_forward_operand(
                                index,
                                &function_to_global,
                                &global_to_function,
                            )
                        }
                        ConstExpr::ExtractElement { vector, index } => {
                            rewrite_forward_operand(
                                vector,
                                &function_to_global,
                                &global_to_function,
                            ) | rewrite_forward_operand(
                                index,
                                &function_to_global,
                                &global_to_function,
                            )
                        }
                        ConstExpr::ShuffleVector { lhs, rhs, mask } => {
                            rewrite_forward_operand(lhs, &function_to_global, &global_to_function)
                                | rewrite_forward_operand(
                                    rhs,
                                    &function_to_global,
                                    &global_to_function,
                                )
                                | rewrite_forward_operand(
                                    mask,
                                    &function_to_global,
                                    &global_to_function,
                                )
                        }
                        ConstExpr::Ptrauth { operands } => {
                            let mut changed = false;
                            for operand in operands {
                                changed |= rewrite_forward_operand(
                                    operand,
                                    &function_to_global,
                                    &global_to_function,
                                );
                            }
                            changed
                        }
                    };
                    if changed {
                        rewrites.push((id, ConstKind::Expr(expr)));
                    }
                }
                _ => {}
            }
        }
        for (id, kind) in rewrites {
            self.constants[id].kind = kind;
        }
    }

    /// Retargets instruction operands that named a symbol before its kind was
    /// known, mirroring [`Self::resolve_forward_references`] for constants.
    pub fn resolve_forward_operands(&mut self) -> Result<()> {
        let mut global_to_function = FastHashMap::default();
        let mut invalid_globals = FastHashMap::default();
        for (id, global) in self.globals.iter() {
            if !self.types.is_valid(global.ty) {
                invalid_globals.insert(id, global.name);
                if let Some(function) = self.function_named(global.name) {
                    global_to_function.insert(global.name, function);
                }
            }
        }
        let mut function_to_global = FastHashMap::default();
        let mut invalid_functions = FastHashMap::default();
        let function_ids: Vec<FuncId> = self.functions.iter().map(|(id, _)| id).collect();
        for id in function_ids {
            let function = &self.functions[id];
            if self.is_forward_function_placeholder(id) {
                let global = self.global_named(function.name).unwrap();
                function_to_global.insert(function.name, global);
                // A call can give the placeholder a valid signature before the
                // alias or ifunc definition is seen. It is still a placeholder
                // and must not be emitted as a separate function.
                invalid_functions.insert(id, function.name);
            }
            if !self.types.is_valid(function.ty) {
                invalid_functions.insert(id, function.name);
            }
        }
        if invalid_globals.is_empty() && function_to_global.is_empty() {
            return Ok(());
        }
        let functions: Vec<FuncId> = self.functions.iter().map(|(id, _)| id).collect();
        let function_addrspaces: FastHashMap<FuncId, u32> = self
            .functions
            .iter()
            .map(|(id, function)| (id, function.addrspace))
            .collect();
        let global_addrspaces: FastHashMap<GlobalId, u32> = self
            .globals
            .iter()
            .map(|(id, global)| (id, global.addrspace))
            .collect();
        for function_id in functions {
            for slot in 0..3 {
                let operand = match slot {
                    0 => self.functions[function_id].personality_mut(),
                    1 => self.functions[function_id].prefix_mut(),
                    _ => self.functions[function_id].prologue_mut(),
                };
                let Some(operand) = operand else { continue };
                match operand.kind() {
                    OperandKind::Function(function) => {
                        if let Some(name) = invalid_functions.get(&function)
                            && let Some(global) = function_to_global.get(name).copied()
                        {
                            let expected = self
                                .types
                                .pointer_in(global_addrspaces.get(&global).copied().unwrap_or(0));
                            retarget_operand_type(&self.types, operand, expected)?;
                            operand.set_kind(OperandKind::Global(global));
                        }
                    }
                    OperandKind::Global(global) => {
                        if let Some(name) = invalid_globals.get(&global)
                            && let Some(function) = global_to_function.get(name).copied()
                        {
                            let expected = self.types.pointer_in(
                                function_addrspaces.get(&function).copied().unwrap_or(0),
                            );
                            retarget_operand_type(&self.types, operand, expected)?;
                            operand.set_kind(OperandKind::Function(function));
                        }
                    }
                    _ => {}
                }
            }
            let insts: Vec<_> = self.functions[function_id]
                .insts
                .iter()
                .map(|(id, _)| id)
                .collect();
            for inst_id in insts {
                let inst = &mut self.functions[function_id].insts[inst_id];
                let mut retarget_error = None;
                for_each_operand_mut(&mut inst.kind, |operand| match operand.kind() {
                    OperandKind::Global(global) => {
                        if let Some(name) = invalid_globals.get(&global)
                            && let Some(function) = global_to_function.get(name).copied()
                        {
                            let expected = self.types.pointer_in(
                                function_addrspaces.get(&function).copied().unwrap_or(0),
                            );
                            if let Err(error) =
                                retarget_operand_type(&self.types, operand, expected)
                            {
                                retarget_error = Some(error);
                                return;
                            }
                            operand.set_kind(OperandKind::Function(function));
                        }
                    }
                    OperandKind::Function(function) => {
                        if let Some(name) = invalid_functions.get(&function)
                            && let Some(global) = function_to_global.get(name).copied()
                        {
                            let expected = self
                                .types
                                .pointer_in(global_addrspaces.get(&global).copied().unwrap_or(0));
                            if let Err(error) =
                                retarget_operand_type(&self.types, operand, expected)
                            {
                                retarget_error = Some(error);
                                return;
                            }
                            operand.set_kind(OperandKind::Global(global));
                        }
                    }
                    _ => {}
                });
                if let Some(error) = retarget_error {
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    /// Replaces a placeholder function with its definition.
    pub fn define_function(&mut self, id: FuncId, function: Function) {
        self.functions[id] = function;
        // A forward reference reserves a slot before the definition is parsed.
        // LLVM places the function at its definition position, so refresh the
        // order instead of keeping the call-site order.
        if self.function_order.len() <= id.index() {
            self.function_order.resize(id.index() + 1, u32::MAX);
        }
        self.function_order[id.index()] = self.next_order;
        self.next_order += 1;
    }

    /// Marks a global that used an LLVM unnamed slot instead of a quoted name.
    pub fn mark_unnamed_global(&mut self, id: GlobalId) {
        self.unnamed_globals.insert(id);
        self.invalidate_unnamed_slots();
    }

    /// Marks a function that used an LLVM unnamed slot instead of a quoted name.
    pub fn mark_unnamed_function(&mut self, id: FuncId) {
        self.unnamed_functions.insert(id);
        self.invalidate_unnamed_slots();
    }

    /// The GUID a `!guid` attachment records (`GlobalValue::getGUIDMetadata`):
    /// a node whose first operand is an integer constant.
    pub fn guid_attachment(&self, attachments: &[MetadataAttachment]) -> Option<u64> {
        let attachment = attachments
            .iter()
            .find(|attachment| attachment.kind == "guid")?;
        let Metadata::Node { operands, .. } = self.metadata(attachment.node) else {
            return None;
        };
        let id = match operands.first()? {
            MetadataOperand::Inline(id) | MetadataOperand::Node(id) => *id,
            MetadataOperand::Null => return None,
        };
        let Metadata::Value { value, .. } = self.metadata(id) else {
            return None;
        };
        match self.constant(*value).kind {
            ConstKind::Int(value) => Some(value as u64),
            _ => None,
        }
    }

    /// `GlobalValue::getGUIDIfAssigned` for a global variable, alias or
    /// ifunc: the `!guid` attachment, else the name hash for declarations,
    /// aliases and `llvm.*` names. Definitions without an attachment have no
    /// GUID: C++ would consult the module's GUID map, which only lazy bitcode
    /// loading fills.
    pub fn assigned_global_guid(&self, id: GlobalId) -> Option<u64> {
        let global = &self.globals[id];
        if let Some(guid) = self.guid_attachment(global.metadata()) {
            return Some(guid);
        }
        let declaration = global.kind == GlobalKind::Variable && global.init.is_none();
        let name = if self.is_unnamed_global(id) {
            ""
        } else {
            self.name(global.name)
        };
        (declaration || global.kind == GlobalKind::Alias || name.starts_with("llvm.")).then(|| {
            crate::summary::global_guid(name, global.linkage, self.source_filename.as_deref())
        })
    }

    /// `GlobalValue::getGUIDIfAssigned` for a function (see
    /// [`Module::assigned_global_guid`]).
    pub fn assigned_function_guid(&self, id: FuncId) -> Option<u64> {
        let function = &self.functions[id];
        if let Some(guid) = self.guid_attachment(function.metadata()) {
            return Some(guid);
        }
        let name = if self.is_unnamed_function(id) {
            ""
        } else {
            self.name(function.name)
        };
        (function.is_declaration || name.starts_with("llvm.")).then(|| {
            crate::summary::global_guid(name, function.linkage, self.source_filename.as_deref())
        })
    }

    /// Returns true when the global was written as an unnamed slot.
    pub fn is_unnamed_global(&self, id: GlobalId) -> bool {
        self.unnamed_globals.contains(&id)
    }

    /// Returns true when the function was written as an unnamed slot.
    pub fn is_unnamed_function(&self, id: FuncId) -> bool {
        self.unnamed_functions.contains(&id)
    }

    /// Returns the emitted slot number for an unnamed global or alias.
    pub fn unnamed_global_slot(&self, id: GlobalId) -> Option<u32> {
        if let Some(slot) = self.unnamed_global_slots.get(&id) {
            return Some(*slot);
        }
        if !self.is_unnamed_global(id) {
            return None;
        }
        let mut slot = 0;
        for global in self.ordered_globals() {
            if self.is_unnamed_global(global) {
                if global == id {
                    return Some(slot);
                }
                slot += 1;
            }
        }
        for alias in self.ordered_aliases() {
            if self.is_unnamed_global(alias) {
                if alias == id {
                    return Some(slot);
                }
                slot += 1;
            }
        }
        for ifunc in self.ordered_ifuncs() {
            if self.is_unnamed_global(ifunc) {
                if ifunc == id {
                    return Some(slot);
                }
                slot += 1;
            }
        }
        None
    }

    /// Returns the emitted slot number for an unnamed function.
    pub fn unnamed_function_slot(&self, id: FuncId) -> Option<u32> {
        if let Some(slot) = self.unnamed_function_slots.get(&id) {
            return Some(*slot);
        }
        if !self.is_unnamed_function(id) {
            return None;
        }
        let mut slot = self
            .ordered_globals()
            .into_iter()
            .chain(self.ordered_aliases())
            .chain(self.ordered_ifuncs())
            .filter(|global| self.is_unnamed_global(*global))
            .count() as u32;
        for function in self.ordered_functions() {
            if self.is_unnamed_function(function) {
                if function == id {
                    return Some(slot);
                }
                slot += 1;
            }
        }
        None
    }

    fn invalidate_unnamed_slots(&mut self) {
        self.unnamed_global_slots.clear_for_reuse();
        self.unnamed_function_slots.clear_for_reuse();
    }

    /// Assigns unnamed slots in the order the printer and bitcode writer emit
    /// definitions: variables, aliases, ifuncs, then functions.
    pub fn assign_unnamed_slots(&mut self) {
        self.unnamed_global_slots.clear_for_reuse();
        self.unnamed_function_slots.clear_for_reuse();
        if self.unnamed_globals.is_empty() && self.unnamed_functions.is_empty() {
            return;
        }
        let mut slot = 0;
        for id in self.ordered_globals() {
            if self.is_unnamed_global(id) {
                self.unnamed_global_slots.insert(id, slot);
                slot += 1;
            }
        }
        for id in self.ordered_aliases() {
            if self.is_unnamed_global(id) {
                self.unnamed_global_slots.insert(id, slot);
                slot += 1;
            }
        }
        for id in self.ordered_ifuncs() {
            if self.is_unnamed_global(id) {
                self.unnamed_global_slots.insert(id, slot);
                slot += 1;
            }
        }
        for id in self.ordered_functions() {
            if self.is_unnamed_function(id) {
                self.unnamed_function_slots.insert(id, slot);
                slot += 1;
            }
        }
    }

    /// Adds a local whose slot name is not used by the function yet.
    ///
    /// The next slot is cached by function and local count, so a pass that
    /// inserts many locals does not rescan every local each time.
    pub fn fresh_local(&mut self, function: FuncId, ty: TypeId, inst: InstId) -> LocalId {
        let len = self.functions[function].locals.len();
        let next = match self.fresh_local_slots.get(&function) {
            Some(&(cached_len, next)) if cached_len == len => next,
            _ => {
                let mut next = 0u32;
                for index in 0..len as u32 {
                    let Some(name) = self.functions[function].local_name(index) else {
                        continue;
                    };
                    if let Some(slot) = self
                        .name(name)
                        .strip_prefix(LOCAL_SLOT_PREFIX)
                        .and_then(|text| text.parse::<u32>().ok())
                    {
                        next = next.max(slot + 1);
                    }
                }
                next
            }
        };
        let symbol = self.interner.intern_slot(next);
        let local = self.functions[function].add_local(Some(symbol), ty, inst);
        self.functions[function].set_local_name_is_slot(local, true);
        self.fresh_local_slots.insert(function, (len + 1, next + 1));
        local
    }

    /// Returns the precomputed decimal text for printer-only `slot`.
    #[inline]
    pub fn slot_text(&self, slot: u32) -> Option<&str> {
        let start = *self.slot_text_starts.get(slot as usize)? as usize;
        let end = *self.slot_text_starts.get(slot as usize + 1)? as usize;
        self.slot_text.get(start..end)
    }

    fn slot_name_matches(name: &str, slot: u32) -> bool {
        name.strip_prefix(LOCAL_SLOT_PREFIX) == Some(slot.to_string().as_str())
    }

    /// Renumbers unnamed local value slots in textual order. Upgrades that
    /// insert instructions can otherwise leave a higher-numbered cast before
    /// the original call result.
    pub fn renumber_unnamed_locals(&mut self) {
        self.renumber_unnamed_locals_impl(true);
    }

    /// Assigns slot numbers for printing without interning their names.
    pub fn renumber_unnamed_local_slots(&mut self) {
        self.renumber_unnamed_locals_impl(false);
    }

    fn renumber_unnamed_locals_impl(&mut self, names: bool) {
        self.fresh_local_slots.clear_for_reuse();
        let function_ids: Vec<FuncId> = self.functions.iter().map(|(id, _)| id).collect();
        let mut assignments: Vec<(FuncId, LocalId, u32)> = Vec::new();
        for fid in function_ids {
            let mut next = 0u32;
            let mut slots: Vec<(LocalId, u32)> = Vec::new();
            {
                let function = &self.functions[fid];
                if function.is_declaration {
                    continue;
                }
                let unnamed = |local: LocalId| {
                    function.local_name(local).is_none() || function.local_name_is_slot(local)
                };
                for index in 0..function.param_count() {
                    let local = index as LocalId;
                    if unnamed(local) {
                        slots.push((local, next));
                        next += 1;
                    }
                }
                let blocks: Vec<BlockId> =
                    function.blocks_in_order().map(|(block, _)| block).collect();
                for block in blocks {
                    let data = &function.blocks[block];
                    if data.name().is_none() || data.name_is_slot() {
                        next += 1;
                    }
                    for inst in &data.insts {
                        let Some(local) = function.inst_result(*inst) else {
                            continue;
                        };
                        if unnamed(local) {
                            slots.push((local, next));
                            next += 1;
                        }
                    }
                }
            }
            if names {
                assignments.extend(slots.into_iter().map(|(local, slot)| (fid, local, slot)));
            } else {
                let function = &mut self.functions[fid];
                for (local, slot) in slots {
                    function.set_local_slot(local, slot);
                    function.set_local_name_is_slot(local, true);
                }
            }
        }
        if !names {
            let max_slot = self
                .functions
                .iter()
                .filter_map(|(_, function)| function.local_slots_max())
                .max()
                .unwrap_or(0);
            self.slot_text.clear();
            self.slot_text_starts.clear();
            self.slot_text.reserve(max_slot as usize * 6 + 16);
            self.slot_text_starts.reserve(max_slot as usize + 2);
            for slot in 0..=max_slot {
                self.slot_text_starts.push(self.slot_text.len() as u32);
                write_u64(&mut self.slot_text, u64::from(slot));
            }
            self.slot_text_starts.push(self.slot_text.len() as u32);
            return;
        }
        self.interner.reserve(assignments.len());
        if let Some(max_slot) = assignments.iter().map(|&(_, _, slot)| slot).max() {
            self.interner.ensure_slots(max_slot as usize + 1);
        }
        for (fid, local, slot) in assignments {
            let existing = self.functions[fid]
                .local_name_is_slot(local)
                .then(|| self.functions[fid].local_name(local))
                .flatten();
            if let Some(symbol) = existing
                && Self::slot_name_matches(self.name(symbol), slot)
            {
                continue;
            }
            let symbol = self.interner.intern_slot(slot);
            let function = &mut self.functions[fid];
            function.set_local_name(local, Some(symbol));
            function.set_local_name_is_slot(local, true);
        }
    }

    fn record_global_order(&mut self, id: GlobalId) {
        if self.unnamed_globals.contains(&id) {
            self.invalidate_unnamed_slots();
        }
        let index = id.index();
        if self.global_order.len() <= index {
            self.global_order.resize(index + 1, u32::MAX);
        }
        if self.global_order[index] == u32::MAX {
            self.global_order[index] = self.next_order;
            self.next_order += 1;
        }
    }

    fn record_function_order(&mut self, id: FuncId) {
        if self.unnamed_functions.contains(&id) {
            self.invalidate_unnamed_slots();
        }
        let index = id.index();
        if self.function_order.len() <= index {
            self.function_order.resize(index + 1, u32::MAX);
        }
        if self.function_order[index] == u32::MAX {
            self.function_order[index] = self.next_order;
            self.next_order += 1;
        }
    }

    /// Global variables in definition order, skipping unresolved placeholders.
    pub fn ordered_globals(&self) -> Vec<GlobalId> {
        let mut ids = Vec::with_capacity(self.globals.len());
        ids.extend(
            self.globals
                .iter()
                .filter(|(_, global)| !global.kind.is_alias() && self.types.is_valid(global.ty))
                .map(|(id, _)| id),
        );
        if !ids_in_order(&ids, &self.global_order, |id| id.index()) {
            ids.sort_unstable_by_key(|id| {
                self.global_order
                    .get(id.index())
                    .copied()
                    .unwrap_or(u32::MAX)
            });
        }
        ids
    }

    /// Aliases in definition order, skipping unresolved placeholders.
    pub fn ordered_aliases(&self) -> Vec<GlobalId> {
        self.ordered_globals_of(GlobalKind::Alias)
    }

    /// IFuncs in definition order, skipping unresolved placeholders.
    pub fn ordered_ifuncs(&self) -> Vec<GlobalId> {
        self.ordered_globals_of(GlobalKind::IFunc)
    }

    fn ordered_globals_of(&self, kind: GlobalKind) -> Vec<GlobalId> {
        let mut ids = Vec::with_capacity(self.globals.len());
        ids.extend(
            self.globals
                .iter()
                .filter(|(_, global)| global.kind == kind && self.types.is_valid(global.ty))
                .map(|(id, _)| id),
        );
        if !ids_in_order(&ids, &self.global_order, |id| id.index()) {
            ids.sort_unstable_by_key(|id| {
                self.global_order
                    .get(id.index())
                    .copied()
                    .unwrap_or(u32::MAX)
            });
        }
        ids
    }

    fn is_debug_intrinsic_declaration(&self, id: FuncId) -> bool {
        let function = &self.functions[id];
        function.is_declaration
            && matches!(
                self.name(function.name),
                "llvm.dbg.declare"
                    | "llvm.dbg.value"
                    | "llvm.dbg.addr"
                    | "llvm.dbg.assign"
                    | "llvm.dbg.label"
            )
    }

    /// Functions in definition order, skipping unresolved placeholders.
    pub fn ordered_functions(&self) -> Vec<FuncId> {
        let mut ids = Vec::with_capacity(self.functions.len());
        ids.extend(
            self.functions
                .iter()
                .filter(|(id, function)| {
                    self.types.is_valid(function.ty)
                        && !self.is_forward_function_placeholder(*id)
                        && !self.is_debug_intrinsic_declaration(*id)
                })
                .map(|(id, _)| id),
        );
        if !ids_in_order(&ids, &self.function_order, |id| id.index()) {
            ids.sort_unstable_by_key(|id| {
                self.function_order
                    .get(id.index())
                    .copied()
                    .unwrap_or(u32::MAX)
            });
        }
        ids
    }

    fn constant_use_key(&self, constant: ConstId) -> Option<(UseListTarget, Option<FuncId>)> {
        match &self.constant(constant).kind {
            ConstKind::Function(function) => Some((UseListTarget::Function(*function), None)),
            ConstKind::Global(global) => Some((UseListTarget::Global(*global), None)),
            ConstKind::Int(_)
            | ConstKind::Float(_)
            | ConstKind::Float128(_)
            | ConstKind::Null
            | ConstKind::Undef
            | ConstKind::Poison
            | ConstKind::ZeroInitializer
            | ConstKind::Aggregate(_)
            | ConstKind::Expr(_) => Some((UseListTarget::Const(constant), None)),
            ConstKind::String(_)
            | ConstKind::MetadataString(_)
            | ConstKind::BlockAddress { .. }
            | ConstKind::InlineAsm(_) => None,
        }
    }

    fn collect_constant_use_edges(
        &self,
        constant: ConstId,
        requested: &FastHashSet<(UseListTarget, Option<FuncId>)>,
        visited: &mut FastHashSet<ConstId>,
        edges: &mut Vec<((UseListTarget, Option<FuncId>), UseEdge)>,
    ) {
        enum Frame {
            Enter(ConstId),
            Emit(ConstId),
        }

        let mut stack = vec![Frame::Enter(constant)];
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Enter(id) => {
                    if !visited.insert(id) {
                        continue;
                    }
                    stack.push(Frame::Emit(id));
                    match &self.constant(id).kind {
                        ConstKind::Aggregate(elements) => {
                            for element in elements.iter().rev() {
                                stack.push(Frame::Enter(*element));
                            }
                        }
                        ConstKind::Expr(expr) => {
                            let mut children = Vec::new();
                            for_each_const_expr_operand(expr, |value| {
                                if let OperandKind::Const(id) = value.kind() {
                                    children.push(id);
                                }
                            });
                            for child in children.iter().rev() {
                                stack.push(Frame::Enter(*child));
                            }
                        }
                        _ => {}
                    }
                }
                Frame::Emit(id) => match &self.constant(id).kind {
                    ConstKind::Aggregate(elements) => {
                        for (index, element) in elements.iter().enumerate() {
                            if let Some(key) = self.constant_use_key(*element)
                                && requested.contains(&key)
                            {
                                edges.push((
                                    key,
                                    UseEdge::ConstOperand {
                                        constant: id,
                                        operand: index as u32,
                                    },
                                ));
                            }
                        }
                    }
                    ConstKind::Expr(expr) => {
                        let mut operand = 0;
                        for_each_const_expr_operand(expr, |value| {
                            let key = match value.kind() {
                                OperandKind::Function(function) => {
                                    Some((UseListTarget::Function(function), None))
                                }
                                OperandKind::Global(global) => {
                                    Some((UseListTarget::Global(global), None))
                                }
                                OperandKind::Const(id) => self.constant_use_key(id),
                                OperandKind::Local(_) | OperandKind::Metadata(_) => None,
                            };
                            if let Some(key) = key
                                && requested.contains(&key)
                            {
                                edges.push((
                                    key,
                                    UseEdge::ConstOperand {
                                        constant: id,
                                        operand,
                                    },
                                ));
                            }
                            operand += 1;
                        });
                    }
                    _ => {}
                },
            }
        }
    }

    fn use_list_key(order: &UseListOrder) -> (UseListTarget, Option<FuncId>) {
        match order.target {
            UseListTarget::Local(_) => (order.target, order.function),
            _ => (order.target, None),
        }
    }

    /// Enumerates every requested use list once, keeping function-header,
    /// body, and global-initializer uses separate so each materialization
    /// order stays cheap.
    fn use_list_edges_for_orders(
        &self,
        orders: &[UseListOrder],
    ) -> FastHashMap<(UseListTarget, Option<FuncId>), (Vec<UseEdge>, Vec<UseEdge>)> {
        #[derive(Default)]
        struct Groups {
            creation: Vec<UseEdge>,
            header: Vec<UseEdge>,
            body: Vec<UseEdge>,
            global: Vec<UseEdge>,
        }

        let requested: FastHashSet<(UseListTarget, Option<FuncId>)> =
            orders.iter().map(Self::use_list_key).collect();
        let mut groups: FastHashMap<(UseListTarget, Option<FuncId>), Groups> =
            FastHashMap::default();
        if requested.is_empty() {
            return FastHashMap::default();
        }

        // Global initializers are created at their definition position, which
        // can follow a function that uses the same value.
        let mut global_defs: Vec<(u32, GlobalId, ConstId)> = self
            .globals
            .iter()
            .filter_map(|(global, value)| {
                let init = value.init?;
                self.types.is_valid(value.ty).then_some((
                    self.global_order_of(global),
                    global,
                    init,
                ))
            })
            .collect();
        if !global_defs.windows(2).all(|pair| pair[0].0 <= pair[1].0) {
            global_defs.sort_unstable_by_key(|(order, _, _)| *order);
        }
        let constant_key = |id: ConstId| match &self.constant(id).kind {
            ConstKind::Function(function) => (UseListTarget::Function(*function), None),
            ConstKind::Global(global) => (UseListTarget::Global(*global), None),
            _ => (UseListTarget::Const(id), None),
        };

        let global_targets = requested.iter().any(|(target, _)| {
            matches!(
                target,
                UseListTarget::Function(_) | UseListTarget::Global(_) | UseListTarget::Const(_)
            )
        });
        // Constants reachable from global initializers; the reader builds
        // them before any function body.
        let mut visited_reverse: FastHashSet<ConstId> = FastHashSet::default();
        if global_targets {
            // The reader resolves variable initializers first, then aliases
            // and ifuncs; each phase runs last-to-first and prepends every
            // use. Keep the phases separate so aliases land ahead of
            // variables, and process ifuncs before aliases as their records
            // are written after aliases.
            let collect_units =
                |defs: &[(u32, GlobalId, ConstId)], visited: &mut FastHashSet<ConstId>| {
                    let mut units = Vec::with_capacity(defs.len());
                    for (_, global, init) in defs.iter().rev() {
                        let mut unit = Vec::new();
                        let key = constant_key(*init);
                        if requested.contains(&key) {
                            unit.push((key, UseEdge::Global(*global)));
                        }
                        self.collect_constant_use_edges(*init, &requested, visited, &mut unit);
                        units.push(unit);
                    }
                    units
                };
            let defs_of = |kind: GlobalKind| -> Vec<(u32, GlobalId, ConstId)> {
                global_defs
                    .iter()
                    .copied()
                    .filter(|(_, global, _)| self.globals[*global].kind == kind)
                    .collect()
            };
            let variable_units =
                collect_units(&defs_of(GlobalKind::Variable), &mut visited_reverse);
            let mut indirect_units =
                collect_units(&defs_of(GlobalKind::IFunc), &mut visited_reverse);
            indirect_units.extend(collect_units(
                &defs_of(GlobalKind::Alias),
                &mut visited_reverse,
            ));

            let mut materialized_global = Vec::new();
            for unit in indirect_units.iter().rev() {
                materialized_global.extend(unit.iter().rev().copied());
            }
            for unit in variable_units.iter().rev() {
                materialized_global.extend(unit.iter().rev().copied());
            }
            for (key, edge) in materialized_global {
                groups.entry(key).or_default().global.push(edge);
            }
        }

        enum UnitItem {
            Edge((UseListTarget, Option<FuncId>), UseEdge),
            /// The uses made by a constant expression or aggregate when it
            /// is first built.
            Constant(ConstId),
        }
        let is_user = |id: ConstId| {
            matches!(
                self.constant(id).kind,
                ConstKind::Expr(_) | ConstKind::Aggregate(_)
            )
        };
        let mut visited_body = visited_reverse;
        let mut nested = Vec::new();
        let mut function_units: Vec<(u32, Vec<UnitItem>)> = Vec::new();
        for function_id in self.ordered_functions() {
            let function = &self.functions[function_id];
            let order = self.function_order_of(function_id);
            let mut unit_edges = Vec::new();
            let key_for = |operand: &Operand| match operand.kind() {
                OperandKind::Function(id) => Some((UseListTarget::Function(id), None)),
                OperandKind::Global(id) => Some((UseListTarget::Global(id), None)),
                OperandKind::Const(id) => Some((UseListTarget::Const(id), None)),
                OperandKind::Local(id) => Some((UseListTarget::Local(id), Some(function_id))),
                OperandKind::Metadata(_) => None,
            };
            // LLParser installs header operands as personality, prefix,
            // prologue; the reader's hung-off slots materialize them in the
            // reverse order within each function.
            for (part, operand) in [
                (2, function.personality()),
                (0, function.prefix()),
                (1, function.prologue()),
            ] {
                if let Some(operand) = operand
                    && let Some(key) = key_for(&operand)
                    && requested.contains(&key)
                {
                    unit_edges.push(UnitItem::Edge(
                        key,
                        UseEdge::FunctionPart {
                            function: function_id,
                            part,
                        },
                    ));
                }
            }
            for (part, operand) in [
                (1, function.prologue()),
                (0, function.prefix()),
                (2, function.personality()),
            ] {
                if let Some(operand) = operand
                    && let Some(key) = key_for(&operand)
                    && requested.contains(&key)
                {
                    groups
                        .entry(key)
                        .or_default()
                        .header
                        .push(UseEdge::FunctionPart {
                            function: function_id,
                            part,
                        });
                }
            }
            for (_, block) in function.blocks_in_order() {
                for inst in &block.insts {
                    // Both LLParser and the reader build an instruction's new
                    // constants, and their uses, before the instruction.
                    if global_targets {
                        for_each_operand(&function.insts[*inst].kind, |operand| {
                            if let OperandKind::Const(id) = operand.kind()
                                && is_user(id)
                            {
                                unit_edges.push(UnitItem::Constant(id));
                                self.collect_constant_use_edges(
                                    id,
                                    &requested,
                                    &mut visited_body,
                                    &mut nested,
                                );
                            }
                        });
                        for (key, edge) in nested.drain(..) {
                            groups.entry(key).or_default().body.push(edge);
                        }
                    }
                    let mut operand_index = 0;
                    for_each_operand(&function.insts[*inst].kind, |operand| {
                        let Some(key) = key_for(operand) else {
                            operand_index += 1;
                            return;
                        };
                        if requested.contains(&key) {
                            let edge = UseEdge::Operand {
                                function: function_id,
                                inst: *inst,
                                operand: operand_index,
                            };
                            groups.entry(key).or_default().body.push(edge);
                            unit_edges.push(UnitItem::Edge(key, edge));
                        }
                        operand_index += 1;
                    });
                }
            }
            if !unit_edges.is_empty() {
                function_units.push((order, unit_edges));
            }
        }

        // Text creates uses in source order. Nested constants are built
        // before their parents, and a constant built earlier makes no new
        // uses, so the traversal shares one visited set across the module.
        // Merge the two order-sorted unit lists without sorting every edge.
        if !function_units.windows(2).all(|pair| pair[0].0 <= pair[1].0) {
            function_units.sort_by_key(|(order, _)| *order);
        }
        let global_units: &[(u32, GlobalId, ConstId)] =
            if global_targets { &global_defs } else { &[] };
        let mut visited_forward: FastHashSet<ConstId> = FastHashSet::default();
        let mut unit = Vec::new();
        let mut global_index = 0;
        let mut function_index = 0;
        while global_index < global_units.len() || function_index < function_units.len() {
            let take_global = function_index == function_units.len()
                || (global_index < global_units.len()
                    && global_units[global_index].0 <= function_units[function_index].0);
            if take_global {
                let (_, global, init) = global_units[global_index];
                let key = constant_key(init);
                if requested.contains(&key) {
                    unit.push((key, UseEdge::Global(global)));
                }
                self.collect_constant_use_edges(init, &requested, &mut visited_forward, &mut unit);
                global_index += 1;
            } else {
                for item in &function_units[function_index].1 {
                    match item {
                        UnitItem::Edge(key, edge) => unit.push((*key, *edge)),
                        UnitItem::Constant(id) => self.collect_constant_use_edges(
                            *id,
                            &requested,
                            &mut visited_forward,
                            &mut unit,
                        ),
                    }
                }
                function_index += 1;
            }
            for (key, edge) in unit.drain(..) {
                groups.entry(key).or_default().creation.push(edge);
            }
        }

        groups
            .into_iter()
            .map(|(key, groups)| {
                // The reader materializes bodies backwards, then function
                // headers in forward order, then global initializers.
                let materialized = groups
                    .body
                    .iter()
                    .rev()
                    .chain(groups.header.iter())
                    .chain(groups.global.iter())
                    .copied()
                    .collect();
                (key, (groups.creation, materialized))
            })
            .collect()
    }

    /// Returns the serialized ranks for every use-list order in bitcode.
    pub fn bitcode_use_list_records(&self, orders: &[UseListOrder]) -> Vec<Option<Vec<u32>>> {
        let edges = self.use_list_edges_for_orders(orders);
        orders
            .iter()
            .map(|order| {
                if matches!(order.target, UseListTarget::Block(_)) {
                    return None;
                }
                let (creation, materialized) = edges.get(&Self::use_list_key(order))?;
                let desired = self.desired_use_list_edges(creation, &order.indices)?;
                let mut positions = FastHashMap::default();
                for (index, edge) in desired.iter().enumerate() {
                    positions.insert(*edge, index as u32);
                }
                materialized
                    .iter()
                    .map(|edge| positions.get(edge).copied())
                    .collect()
            })
            .collect()
    }

    /// Returns the serialized ranks for one use-list order in bitcode.
    pub fn bitcode_use_list_record(&self, order: &UseListOrder) -> Option<Vec<u32>> {
        self.bitcode_use_list_records(std::slice::from_ref(order))
            .pop()
            .flatten()
    }

    /// Converts serialized bitcode ranks back to text creation-order ranks.
    pub fn use_list_indices_from_bitcode_all(
        &self,
        orders: &[UseListOrder],
    ) -> Vec<Option<Vec<u32>>> {
        let edges = self.use_list_edges_for_orders(orders);
        orders
            .iter()
            .map(|order| {
                if matches!(order.target, UseListTarget::Block(_)) {
                    return None;
                }
                let (creation, materialized) = edges.get(&Self::use_list_key(order))?;
                if order.indices.len() != materialized.len() {
                    return None;
                }
                let mut desired = vec![None; order.indices.len()];
                for (edge, rank) in materialized.iter().zip(&order.indices) {
                    let slot = desired.get_mut(*rank as usize)?;
                    if slot.replace(*edge).is_some() {
                        return None;
                    }
                }
                let desired: Vec<UseEdge> = desired.into_iter().collect::<Option<_>>()?;
                let mut positions = FastHashMap::default();
                for (index, edge) in desired.iter().enumerate() {
                    positions.insert(*edge, index as u32);
                }
                creation
                    .iter()
                    .map(|edge| positions.get(edge).copied())
                    .collect()
            })
            .collect()
    }

    fn desired_use_list_edges(&self, creation: &[UseEdge], ranks: &[u32]) -> Option<Vec<UseEdge>> {
        if ranks.len() != creation.len() {
            return None;
        }
        let mut desired = vec![None; creation.len()];
        for (edge, rank) in creation.iter().zip(ranks) {
            let slot = desired.get_mut(*rank as usize)?;
            if slot.replace(*edge).is_some() {
                return None;
            }
        }
        desired.into_iter().collect()
    }

    /// Maps each module-level value to the last function that uses it.
    ///
    /// A bitcode use-list record is applied when it is read. Values used by
    /// function bodies must therefore be recorded after those bodies, not in
    /// the module-level block that precedes them.
    pub fn use_list_scopes(&self) -> FastHashMap<UseListTarget, FuncId> {
        let mut scopes = FastHashMap::default();
        if self.use_list_orders.is_empty() {
            return scopes;
        }
        // Walk functions backwards so the first function that reaches a
        // value is the last one using it. A constant expression or aggregate
        // makes its uses when the reader first builds it inside a body, so
        // the values it reaches take the same scope; one visited set keeps
        // the walk linear.
        let mut visited: FastHashSet<ConstId> = FastHashSet::default();
        let mut stack = Vec::new();
        for function_id in self.ordered_functions().into_iter().rev() {
            let function = &self.functions[function_id];
            let mut record = |operand: &Operand| {
                let target = match operand.kind() {
                    OperandKind::Function(id) => UseListTarget::Function(id),
                    OperandKind::Global(id) => UseListTarget::Global(id),
                    OperandKind::Const(id) => {
                        stack.push(id);
                        UseListTarget::Const(id)
                    }
                    OperandKind::Local(_) | OperandKind::Metadata(_) => return,
                };
                scopes.entry(target).or_insert(function_id);
            };
            // Header operands are module-level users in LLVM's writer, so
            // they do not choose a function scope on their own.
            for (_, block) in function.blocks_in_order() {
                for inst in &block.insts {
                    for_each_operand(&function.insts[*inst].kind, &mut record);
                }
            }
            while let Some(id) = stack.pop() {
                if !visited.insert(id) {
                    continue;
                }
                let mut reach = |target: UseListTarget, child: Option<ConstId>| {
                    scopes.entry(target).or_insert(function_id);
                    if let Some(child) = child {
                        stack.push(child);
                    }
                };
                match &self.constant(id).kind {
                    ConstKind::Aggregate(elements) => {
                        for element in elements {
                            if let Some((target, _)) = self.constant_use_key(*element) {
                                reach(target, Some(*element));
                            }
                        }
                    }
                    ConstKind::Expr(expr) => {
                        for_each_const_expr_operand(expr, |value| match value.kind() {
                            OperandKind::Function(id) => reach(UseListTarget::Function(id), None),
                            OperandKind::Global(id) => reach(UseListTarget::Global(id), None),
                            OperandKind::Const(child) => {
                                if let Some((target, _)) = self.constant_use_key(child) {
                                    reach(target, Some(child));
                                }
                            }
                            OperandKind::Local(_) | OperandKind::Metadata(_) => {}
                        })
                    }
                    _ => {}
                }
            }
        }
        scopes
    }

    /// Adds a constant to the module pool, reusing an identical scalar.
    #[inline]
    pub fn add_constant(&mut self, constant: Constant) -> ConstId {
        if let ConstKind::Expr(expr) = &constant.kind
            && let Some(folded) = self.fold_const_expr(constant.ty, expr)
        {
            return folded;
        }
        if let ConstKind::Aggregate(elements) = &constant.kind {
            let key = AggregateKey {
                ty: constant.ty,
                elements: elements.clone(),
            };
            if let Some(&id) = self.aggregate_keys.get(&key) {
                return id;
            }
            let id = self.constants.alloc(constant);
            self.aggregate_keys.insert(key, id);
            return id;
        }
        let Some(key) = ConstantKey::new(&constant) else {
            return self.constants.alloc(constant);
        };
        if let Some((cached, id)) = self.last_constant
            && cached == key
        {
            return id;
        }
        if let Some(&id) = self.constant_keys.get(&key) {
            self.last_constant = Some((key, id));
            return id;
        }
        let id = self.constants.alloc(constant);
        self.constant_keys.insert(key, id);
        self.last_constant = Some((key, id));
        id
    }

    /// Whether `bitcast (bitcast (src to mid) to dst)` may become one
    /// `bitcast (src to dst)`: case 18 of `CastInst::isEliminableCastPair`
    /// without a data layout, as `foldConstantCastPair` calls it. A pointer
    /// that goes through a byte to an integer or to another address space
    /// keeps both casts.
    fn bitcast_pair_folds(&self, src: TypeId, dst: TypeId) -> bool {
        let scalar = |ty: TypeId| match self.types.get(ty) {
            Type::Vector { elem, .. } => self.types.get(*elem),
            other => other,
        };
        let (src, dst) = (scalar(src), scalar(dst));
        match (src, dst) {
            (Type::Pointer(src_as), Type::Pointer(dst_as)) => src_as == dst_as,
            (Type::Pointer(_), _) | (_, Type::Pointer(_)) => {
                matches!(src, Type::Byte(_)) || matches!(dst, Type::Byte(_))
            }
            _ => true,
        }
    }

    fn fold_const_expr(&mut self, ty: TypeId, expr: &ConstExpr) -> Option<ConstId> {
        match expr {
            ConstExpr::Binary {
                op,
                lhs,
                rhs,
                flags: 0,
            } => {
                let lhs = operand_const_id(*lhs)?;
                let rhs = operand_const_id(*rhs)?;
                let lhs_kind = self.constant(lhs).kind.clone();
                let rhs_kind = self.constant(rhs).kind.clone();
                if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Or | BinOp::Xor)
                    && matches!(rhs_kind, ConstKind::Int(0))
                {
                    return Some(lhs);
                }
                if *op == BinOp::Mul && matches!(rhs_kind, ConstKind::Int(1)) {
                    return Some(lhs);
                }
                let bits = self.types.get(ty).int_bits()?;
                if bits == 0 || bits > 128 {
                    return None;
                }
                let mask = int_mask(bits);
                let lv = match lhs_kind {
                    ConstKind::Int(value) => value & mask,
                    _ => return None,
                };
                let rv = match rhs_kind {
                    ConstKind::Int(value) => value & mask,
                    _ => return None,
                };
                if *op == BinOp::And && rv == mask {
                    return Some(lhs);
                }
                let value = match op {
                    BinOp::Add => lv.wrapping_add(rv),
                    BinOp::Sub => lv.wrapping_sub(rv),
                    BinOp::Mul => lv.wrapping_mul(rv),
                    BinOp::And => lv & rv,
                    BinOp::Or => lv | rv,
                    BinOp::Xor => lv ^ rv,
                    BinOp::Shl | BinOp::LShr | BinOp::AShr => {
                        if rv >= u128::from(bits) {
                            return None;
                        }
                        let shift = rv as u32;
                        match op {
                            BinOp::Shl => lv << shift,
                            BinOp::LShr => lv >> shift,
                            _ => (sign_extend(lv, bits) >> shift) as u128,
                        }
                    }
                    BinOp::UDiv | BinOp::URem => {
                        if rv == 0 {
                            return None;
                        }
                        if *op == BinOp::UDiv { lv / rv } else { lv % rv }
                    }
                    BinOp::SDiv | BinOp::SRem => {
                        if rv == 0 {
                            return None;
                        }
                        let left = sign_extend(lv, bits);
                        let right = sign_extend(rv, bits);
                        if *op == BinOp::SDiv {
                            left.checked_div(right)? as u128
                        } else {
                            left.checked_rem(right)? as u128
                        }
                    }
                    _ => return None,
                };
                Some(self.const_int(ty, value & mask))
            }
            ConstExpr::Cast { op, value } => {
                let value = operand_const_id(*value)?;
                if matches!(op, CastOp::BitCast) && self.constant(value).ty == ty {
                    return Some(value);
                }
                // ConstantFoldCastInstruction, before any opcode: poison
                // stays poison, undef stays undef (zero for the extensions
                // and integer conversions), and a null value casts to the
                // null value of the target, except through addrspacecast.
                // The parser builds an all-zero aggregate as
                // `zeroinitializer`, so one look at the kind is enough.
                match self.constant(value).kind {
                    ConstKind::Poison => return Some(self.const_poison(ty)),
                    ConstKind::Undef => {
                        return Some(
                            if matches!(
                                op,
                                CastOp::ZExt | CastOp::SExt | CastOp::UIToFP | CastOp::SIToFP
                            ) {
                                self.const_null_value(ty)
                            } else {
                                self.const_undef(ty)
                            },
                        );
                    }
                    ConstKind::Int(0)
                    | ConstKind::Float(0)
                    | ConstKind::Float128(0)
                    | ConstKind::Null
                    | ConstKind::ZeroInitializer
                        if *op != CastOp::AddrSpaceCast =>
                    {
                        return Some(self.const_null_value(ty));
                    }
                    _ => {}
                }
                let kind = self.constant(value).kind.clone();
                match op {
                    CastOp::Trunc | CastOp::ZExt => {
                        let bits = self.types.get(ty).int_bits()?;
                        if bits == 0 || bits > 128 {
                            return None;
                        }
                        let ConstKind::Int(value) = kind else {
                            return None;
                        };
                        Some(self.const_int(ty, value & int_mask(bits)))
                    }
                    CastOp::SExt => {
                        let bits = self.types.get(ty).int_bits()?;
                        let source_bits = self.types.get(self.constant(value).ty).int_bits()?;
                        if bits == 0 || bits > 128 || source_bits == 0 || source_bits > 128 {
                            return None;
                        }
                        let ConstKind::Int(value) = kind else {
                            return None;
                        };
                        Some(self.const_int(
                            ty,
                            (sign_extend(value & int_mask(source_bits), source_bits) as u128)
                                & int_mask(bits),
                        ))
                    }
                    CastOp::IntToPtr if matches!(kind, ConstKind::Int(0)) => {
                        Some(self.const_null(ty))
                    }
                    CastOp::PtrToInt if matches!(kind, ConstKind::Null) => {
                        Some(self.const_int(ty, 0))
                    }
                    CastOp::BitCast => {
                        if let ConstKind::Expr(ConstExpr::Cast {
                            op: CastOp::BitCast,
                            value: inner,
                        }) = self.constant(value).kind.clone()
                            && let Some(inner_id) = operand_const_id(inner)
                            && self.bitcast_pair_folds(self.constant(inner_id).ty, ty)
                            // Case 18 also allows a pointer to a pointer
                            // vector of several lanes, which castIsValid
                            // rejects; LLVM then fails an assertion in
                            // ConstantExpr::getCast. Keep the pair instead:
                            // divergence D-0001 (docs/rust-native/divergences.md).
                            && crate::verify::cast_is_valid(
                                self,
                                CastOp::BitCast,
                                self.constant(inner_id).ty,
                                ty,
                            )
                        {
                            if self.constant(inner_id).ty == ty {
                                return Some(inner_id);
                            }
                            return Some(self.add_constant(Constant::new(
                                ty,
                                ConstKind::Expr(ConstExpr::Cast {
                                    op: CastOp::BitCast,
                                    value: inner,
                                }),
                            )));
                        }
                        self.fold_bitcast_value(ty, value)
                    }
                    _ => None,
                }
            }
            ConstExpr::ShuffleVector { lhs, rhs, mask } => {
                let lhs_id = operand_const_id(*lhs)?;
                let rhs_id = operand_const_id(*rhs)?;
                let mask_id = operand_const_id(*mask)?;
                let Type::Vector {
                    len: dest_len,
                    scalable,
                    ..
                } = *self.types.get(ty)
                else {
                    return None;
                };
                if scalable {
                    return None;
                }
                let lhs_ty = self.constant(lhs_id).ty;
                let rhs_ty = self.constant(rhs_id).ty;
                let Type::Vector { len: lhs_len, .. } = *self.types.get(lhs_ty) else {
                    return None;
                };
                let Type::Vector { len: rhs_len, .. } = *self.types.get(rhs_ty) else {
                    return None;
                };
                let mask_kind = self.constant(mask_id).kind.clone();
                let mask_indices: Vec<Option<u128>> = match mask_kind {
                    ConstKind::Aggregate(elements) => {
                        let mut indices = Vec::with_capacity(elements.len());
                        for element in elements {
                            match self.constant(element).kind {
                                ConstKind::Int(value) => indices.push(Some(value)),
                                ConstKind::Undef | ConstKind::Poison => indices.push(None),
                                _ => return None,
                            }
                        }
                        indices
                    }
                    ConstKind::ZeroInitializer => vec![Some(0); dest_len as usize],
                    ConstKind::Undef => return Some(self.const_undef(ty)),
                    ConstKind::Poison => return Some(self.const_poison(ty)),
                    _ => return None,
                };
                if mask_indices.len() != dest_len as usize {
                    return None;
                }
                let dest_elem = self.types.vector_element(ty)?;
                let index_ty = self.types.int(32);
                let mut elements = Vec::with_capacity(dest_len as usize);
                for index in mask_indices {
                    let Some(index) = index else {
                        elements.push(self.const_undef(dest_elem));
                        continue;
                    };
                    let (source, source_index) = if index < u128::from(lhs_len) {
                        (lhs_id, index)
                    } else if index < u128::from(lhs_len) + u128::from(rhs_len) {
                        (rhs_id, index - u128::from(lhs_len))
                    } else {
                        elements.push(self.const_poison(dest_elem));
                        continue;
                    };
                    let source_ty = self.constant(source).ty;
                    let source_kind = self.constant(source).kind.clone();
                    match source_kind {
                        ConstKind::Aggregate(values) => {
                            if let Some(value) = values.get(source_index as usize) {
                                elements.push(*value);
                            } else {
                                elements.push(self.const_poison(dest_elem));
                            }
                        }
                        ConstKind::Undef => elements.push(self.const_undef(dest_elem)),
                        ConstKind::Poison => elements.push(self.const_poison(dest_elem)),
                        _ => {
                            let index_const = self.const_int(index_ty, source_index);
                            let expr = ConstExpr::ExtractElement {
                                vector: Operand::constant(source_ty, source),
                                index: Operand::constant(index_ty, index_const),
                            };
                            elements.push(
                                self.add_constant(Constant::new(dest_elem, ConstKind::Expr(expr))),
                            );
                        }
                    }
                }
                Some(self.const_aggregate(ty, elements))
            }
            ConstExpr::Gep(gep) => {
                let base = operand_const_id(gep.ptr)?;
                if gep.inrange.is_none()
                    && gep.indices.iter().all(|index| {
                        operand_const_id(index.value).is_some_and(|index| {
                            matches!(self.constant(index).kind, ConstKind::Int(0))
                        })
                    })
                {
                    return Some(base);
                }
                match self.constant(base).kind {
                    ConstKind::Undef => Some(self.const_undef(ty)),
                    ConstKind::Poison => Some(self.const_poison(ty)),
                    ConstKind::Null | ConstKind::ZeroInitializer
                        if gep.indices.iter().all(|index| {
                            operand_const_id(index.value).is_some_and(|id| {
                                matches!(self.constant(id).kind, ConstKind::Int(0))
                                    || is_zero_aggregate(self, id)
                            })
                        }) =>
                    {
                        Some(self.const_null(ty))
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The scalar class and vector shape a bitcast sees in `ty`.
    fn bitcast_shape(&self, ty: TypeId) -> (BitcastScalar, Option<(u32, bool)>) {
        let (scalar, shape) = match self.types.get(ty) {
            Type::Vector {
                elem,
                len,
                scalable,
            } => (*elem, Some((*len, *scalable))),
            _ => (ty, None),
        };
        let class = match self.types.get(scalar) {
            Type::Int(bits) => BitcastScalar::Int(*bits),
            Type::Byte(bits) => BitcastScalar::Byte(*bits),
            Type::Float(kind) => BitcastScalar::Float(*kind),
            Type::Pointer(_) => BitcastScalar::Pointer,
            _ => BitcastScalar::Other,
        };
        (class, shape)
    }

    /// The bits of an integer, byte or floating-point constant, or of the
    /// one element of a splat of floating-point or byte values (LLVM keeps
    /// those as ConstantFP and ConstantByte vectors, integer splats as data
    /// vectors).
    fn bitcast_source_bits(&self, value: ConstId, splat: bool) -> Option<u128> {
        let element = if splat {
            let ConstKind::Aggregate(elements) = &self.constant(value).kind else {
                return None;
            };
            let first = *elements.first()?;
            if elements.iter().any(|element| *element != first) {
                return None;
            }
            first
        } else {
            value
        };
        match self.constant(element).kind {
            ConstKind::Int(bits) | ConstKind::Float128(bits) => Some(bits),
            ConstKind::Float(bits) => Some(u128::from(bits)),
            _ => None,
        }
    }

    /// A constant of scalar type `ty` (integer, byte or floating point) with
    /// these bits.
    fn bitcast_scalar_of_bits(&mut self, ty: TypeId, bits: u128) -> Option<ConstId> {
        match *self.types.get(ty) {
            Type::Int(width) | Type::Byte(width) => {
                Some(self.const_int(ty, bits & int_mask(width)))
            }
            Type::Float(kind @ (FloatKind::X86Fp80 | FloatKind::Fp128 | FloatKind::PpcFp128)) => {
                Some(self.const_float128(ty, bits & int_mask(kind.bits())))
            }
            Type::Float(kind) => {
                Some(self.const_float_bits(ty, (bits & int_mask(kind.bits())) as u64))
            }
            _ => None,
        }
    }

    /// Whether `value` is all ones (`isAllOnesValue`): an integer, byte or
    /// floating-point value with every bit set, or a vector of them.
    fn bitcast_all_ones(&self, value: ConstId) -> bool {
        let constant = self.constant(value);
        // No value above 128 bits is all ones: it does not fit its kind.
        let width = |ty: TypeId| match self.types.get(ty) {
            Type::Int(bits) | Type::Byte(bits) => (*bits <= 128).then_some(*bits),
            Type::Float(kind) => Some(kind.bits()),
            _ => None,
        };
        match &constant.kind {
            ConstKind::Int(bits) | ConstKind::Float128(bits) => {
                width(constant.ty).is_some_and(|width| *bits & int_mask(width) == int_mask(width))
            }
            ConstKind::Float(bits) => width(constant.ty)
                .is_some_and(|width| u128::from(*bits) & int_mask(width) == int_mask(width)),
            ConstKind::Aggregate(elements) => {
                matches!(self.types.get(constant.ty), Type::Vector { .. })
                    && elements.first().is_some_and(|first| {
                        elements.iter().all(|element| element == first)
                            && self.bitcast_all_ones(*first)
                    })
            }
            _ => false,
        }
    }

    /// `getAllOnesValue` for an integer, byte or floating-point type or a
    /// fixed vector of one. None above 128 bits, the widest value a
    /// constant holds: the expression stays, and C++ folds it.
    fn bitcast_all_ones_value(&mut self, ty: TypeId) -> Option<ConstId> {
        let (scalar, _) = self.bitcast_shape(ty);
        if matches!(scalar, BitcastScalar::Int(bits) | BitcastScalar::Byte(bits) if bits > 128) {
            return None;
        }
        match *self.types.get(ty) {
            Type::Vector {
                elem,
                len,
                scalable: false,
            } => {
                let element = self.bitcast_scalar_of_bits(elem, u128::MAX)?;
                Some(self.const_aggregate(ty, vec![element; len as usize]))
            }
            _ => self.bitcast_scalar_of_bits(ty, u128::MAX),
        }
    }

    /// One element of an element-wise vector bitcast, as
    /// foldMaybeUndesirableCast folds it: poison, undef and null first.
    fn fold_bitcast_element(&mut self, ty: TypeId, value: ConstId) -> Option<ConstId> {
        match self.constant(value).kind {
            ConstKind::Poison => Some(self.const_poison(ty)),
            ConstKind::Undef => Some(self.const_undef(ty)),
            ConstKind::Int(0)
            | ConstKind::Float(0)
            | ConstKind::Float128(0)
            | ConstKind::Null
            | ConstKind::ZeroInitializer => Some(self.const_null_value(ty)),
            _ => self.fold_bitcast_value(ty, value),
        }
    }

    /// ConstantFoldCastInstruction for a bitcast, after poison, undef, null
    /// values and casts of casts: vectors of the same element count cast
    /// element by element, then FoldBitCast. None keeps the expression; an
    /// element that does not fold keeps the whole vector's expression,
    /// where LLVM builds a vector of expressions.
    fn fold_bitcast_value(&mut self, ty: TypeId, value: ConstId) -> Option<ConstId> {
        let source_ty = self.constant(value).ty;
        if source_ty == ty {
            return Some(value);
        }
        let (source, source_shape) = self.bitcast_shape(source_ty);
        let (target, target_shape) = self.bitcast_shape(ty);
        if let (Some(source_shape), Some(target_shape)) = (source_shape, target_shape)
            && source_shape == target_shape
        {
            let (len, scalable) = target_shape;
            let Type::Vector { elem, .. } = *self.types.get(ty) else {
                return None;
            };
            if scalable {
                return None;
            }
            let ConstKind::Aggregate(elements) = &self.constant(value).kind else {
                return None;
            };
            if elements.len() != len as usize {
                return None;
            }
            // Casts back and forth between two types meet the same two
            // vectors again: without this, n casts of n lanes cost n * n.
            if let Some(&folded) = self.vector_bitcasts.get(&(value, ty)) {
                return Some(folded);
            }
            let elements = elements.clone();
            let mut folded = Vec::with_capacity(elements.len());
            let mut last: Option<(ConstId, ConstId)> = None;
            for element in elements {
                let result = match last {
                    Some((from, to)) if from == element => to,
                    _ => self.fold_bitcast_element(elem, element)?,
                };
                last = Some((element, result));
                folded.push(result);
            }
            let folded = self.const_aggregate(ty, folded);
            self.vector_bitcasts.insert((value, ty), folded);
            return Some(folded);
        }
        // FoldBitCast.
        if target != BitcastScalar::Pointer && self.bitcast_all_ones(value) {
            return self.bitcast_all_ones_value(ty);
        }
        // A scalar cast to a vector becomes a cast of a one-element vector,
        // which folds when the target has one element too.
        let to_vector = |module: &mut Self| -> Option<ConstId> {
            let one = module.types.intern(Type::Vector {
                elem: source_ty,
                len: 1,
                scalable: false,
            });
            let vector = module.const_aggregate(one, vec![value]);
            Some(module.add_constant(Constant::new(
                ty,
                ConstKind::Expr(ConstExpr::Cast {
                    op: CastOp::BitCast,
                    value: Operand::constant(one, vector),
                }),
            )))
        };
        let same_width = |width: u32, scalar: BitcastScalar| match scalar {
            BitcastScalar::Int(bits) | BitcastScalar::Byte(bits) => bits == width,
            BitcastScalar::Float(kind) => kind.bits() == width,
            _ => false,
        };
        let target_scalar = target_shape.is_none();
        // FoldBitCast reads ConstantInt, ConstantByte and ConstantFP values
        // (and splats of the last two); anything else, an expression above
        // all, stays as it is.
        let bits = self.bitcast_source_bits(value, source_shape.is_some())?;
        match source {
            // ConstantInt: integer splats are data vectors, so only a scalar.
            BitcastScalar::Int(width) if source_shape.is_none() => {
                if !target_scalar {
                    return to_vector(self);
                }
                let fits = match target {
                    BitcastScalar::Byte(bits) => bits == width,
                    BitcastScalar::Float(kind) => {
                        kind != FloatKind::PpcFp128 && kind.bits() == width
                    }
                    _ => false,
                };
                if fits {
                    self.bitcast_scalar_of_bits(ty, bits)
                } else {
                    None
                }
            }
            BitcastScalar::Byte(width) => {
                if source_shape.is_none() && !target_scalar {
                    return to_vector(self);
                }
                let fits = match target {
                    BitcastScalar::Int(bits) => bits == width,
                    BitcastScalar::Float(kind) => {
                        kind != FloatKind::PpcFp128 && kind.bits() == width
                    }
                    _ => false,
                };
                // Only a scalar target is left: a vector of the same width
                // has the same element count, cast above.
                if fits && target_scalar {
                    self.bitcast_scalar_of_bits(ty, bits)
                } else {
                    None
                }
            }
            BitcastScalar::Float(kind) => {
                if source_shape.is_none()
                    && target_scalar
                    && matches!(target, BitcastScalar::Float(_))
                {
                    // Half and bfloat share a width, and so do fp128 and
                    // ppc_fp128. llvm-rs keeps a ppc_fp128's two doubles in
                    // the other order from its APInt, so they swap halves.
                    let BitcastScalar::Float(target_kind) = target else {
                        return None;
                    };
                    let mut bits = bits;
                    if kind == FloatKind::PpcFp128 {
                        bits = bits.rotate_left(64);
                    }
                    if target_kind == FloatKind::PpcFp128 {
                        bits = bits.rotate_left(64);
                    }
                    return self.bitcast_scalar_of_bits(ty, bits);
                }
                if source_shape.is_none() && !target_scalar {
                    return to_vector(self);
                }
                // C++ keeps a scalar ppc_fp128 as it is (`isPPC_FP128Ty` is
                // false for a vector of one).
                let mut bits = bits;
                if kind == FloatKind::PpcFp128 {
                    source_shape?;
                    bits = bits.rotate_left(64);
                }
                let fits = matches!(target, BitcastScalar::Int(_) | BitcastScalar::Byte(_))
                    && same_width(kind.bits(), target);
                if fits && target_scalar {
                    self.bitcast_scalar_of_bits(ty, bits)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Reserves a constant slot without uniquing it.
    ///
    /// Bitcode reader uses this for function-local constants: they can refer to
    /// later entries, so each record needs its own stable handle before the
    /// values are known.
    pub fn add_constant_slot(&mut self, ty: TypeId) -> ConstId {
        self.constants.alloc(Constant::new(ty, ConstKind::Null))
    }

    /// Creates an integer constant.
    #[inline]
    pub fn const_int(&mut self, ty: TypeId, value: u128) -> ConstId {
        if value <= 255 && matches!(self.types.get(ty), Type::Int(32)) {
            if self.small_int32.is_empty() {
                self.small_int32.resize(256, None);
            }
            if let Some(id) = self.small_int32[value as usize] {
                return id;
            }
            let id = self.add_constant(Constant::new(ty, ConstKind::Int(value)));
            self.small_int32[value as usize] = Some(id);
            return id;
        }
        self.add_constant(Constant::new(ty, ConstKind::Int(value)))
    }

    /// Creates a null constant.
    pub fn const_null(&mut self, ty: TypeId) -> ConstId {
        self.add_constant(Constant::new(ty, ConstKind::Null))
    }

    /// `Constant::getNullValue`: 0, +0.0, `null`, or `zeroinitializer`, as
    /// the bitcode reader's null record builds them (a vector of pointers
    /// is `null`, printed as a splat).
    pub fn const_null_value(&mut self, ty: TypeId) -> ConstId {
        match self.types.get(ty) {
            Type::Int(_) | Type::Byte(_) => self.const_int(ty, 0),
            Type::Float(FloatKind::X86Fp80 | FloatKind::Fp128 | FloatKind::PpcFp128) => {
                self.const_float128(ty, 0)
            }
            Type::Float(_) => self.const_float_bits(ty, 0),
            Type::Vector { elem, .. } if matches!(self.types.get(*elem), Type::Pointer(_)) => {
                self.const_null(ty)
            }
            Type::Array { .. }
            | Type::Struct { .. }
            | Type::Vector { .. }
            | Type::Target { .. } => self.const_zero(ty),
            _ => self.const_null(ty),
        }
    }

    /// Creates an `undef` constant.
    pub fn const_undef(&mut self, ty: TypeId) -> ConstId {
        self.add_constant(Constant::new(ty, ConstKind::Undef))
    }

    /// Creates a `poison` constant.
    pub fn const_poison(&mut self, ty: TypeId) -> ConstId {
        self.add_constant(Constant::new(ty, ConstKind::Poison))
    }

    /// Creates a `zeroinitializer` constant.
    pub fn const_zero(&mut self, ty: TypeId) -> ConstId {
        self.add_constant(Constant::new(ty, ConstKind::ZeroInitializer))
    }

    /// Creates a floating-point constant from raw bits.
    pub fn const_float_bits(&mut self, ty: TypeId, bits: u64) -> ConstId {
        self.add_constant(Constant::new(ty, ConstKind::Float(bits)))
    }

    /// Creates a wide floating-point constant from raw bits.
    pub fn const_float128(&mut self, ty: TypeId, bits: u128) -> ConstId {
        let bits = match self.types.get(ty) {
            Type::Float(FloatKind::X86Fp80) => crate::float::canonical_x86_fp80(bits),
            _ => bits,
        };
        self.add_constant(Constant::new(ty, ConstKind::Float128(bits)))
    }

    /// Creates a floating-point constant from a `f64`.
    pub fn const_float(&mut self, kind: FloatKind, value: f64) -> ConstId {
        let ty = self.types.intern(Type::Float(kind));
        let bits = match kind {
            FloatKind::Half | FloatKind::BFloat => (half_bits(value) as u64) & 0xffff,
            FloatKind::Float => (value as f32).to_bits() as u64,
            FloatKind::Double => value.to_bits(),
            FloatKind::Fp128 | FloatKind::PpcFp128 => {
                // The first slice preserves the source spelling through the
                // parser; direct construction only needs the low 64 bits.
                value.to_bits()
            }
            FloatKind::X86Fp80 => value.to_bits(),
        };
        self.add_constant(Constant::new(ty, ConstKind::Float(bits)))
    }

    /// Creates an aggregate constant.
    pub fn const_aggregate(&mut self, ty: TypeId, elems: Vec<ConstId>) -> ConstId {
        self.const_aggregate_created(ty, elems).0
    }

    /// Creates or reuses an aggregate constant, reporting whether it was new.
    pub fn const_aggregate_created(&mut self, ty: TypeId, elems: Vec<ConstId>) -> (ConstId, bool) {
        let key = AggregateKey {
            ty,
            elements: elems.clone(),
        };
        if let Some(&id) = self.aggregate_keys.get(&key) {
            return (id, false);
        }
        let id = self
            .constants
            .alloc(Constant::new(ty, ConstKind::Aggregate(elems)));
        self.aggregate_keys.insert(key, id);
        (id, true)
    }

    /// Canonicalizes constant GEP index types the way LLVM's constant folder
    /// does: scalar indices of a vector GEP become splats, while splatted
    /// struct-field indices become scalars.
    pub fn normalize_gep_indices(
        &mut self,
        source_ty: TypeId,
        result_ty: TypeId,
        indices: &mut [GepIndex],
    ) {
        let result_vector = match self.types.get(result_ty) {
            Type::Vector { len, scalable, .. } => Some((*len, *scalable)),
            _ => None,
        };
        let mut current = source_ty;
        for (position, index) in indices.iter_mut().enumerate() {
            let current_ty = (current != INVALID_TYPE).then(|| self.types.get(current).clone());
            #[allow(clippy::collapsible_if)]
            if position > 0 && matches!(current_ty, Some(Type::Struct { .. })) {
                if let Some((elem_ty, scalar)) = self.scalar_from_splat(index.ty, index.value) {
                    index.ty = elem_ty;
                    index.value = Operand::constant(elem_ty, scalar);
                }
            } else if position > 0 || result_vector.is_some() {
                if let Some((len, scalable)) = result_vector
                    && matches!(self.types.get(index.ty), Type::Int(_) | Type::Byte(_))
                    && let OperandKind::Const(value) = index.value.kind()
                {
                    let vector_ty = self.types.vector(index.ty, len, scalable);
                    let kind = if matches!(self.constant(value).kind, ConstKind::Int(0)) {
                        ConstKind::ZeroInitializer
                    } else {
                        ConstKind::Aggregate(vec![value; len as usize])
                    };
                    index.ty = vector_ty;
                    index.value = Operand::constant(
                        vector_ty,
                        self.add_constant(Constant::new(vector_ty, kind)),
                    );
                }
            }
            if position > 0 && current != INVALID_TYPE {
                current = self.gep_index_result_type(current, index);
            }
        }
    }

    fn scalar_from_splat(&mut self, ty: TypeId, operand: Operand) -> Option<(TypeId, ConstId)> {
        let elem = match self.types.get(ty) {
            Type::Vector { elem, .. } => *elem,
            _ => return None,
        };
        let OperandKind::Const(id) = operand.kind() else {
            return None;
        };
        match &self.constant(id).kind {
            ConstKind::ZeroInitializer => {
                let scalar = if self.types.get(elem).is_integer() {
                    self.const_int(elem, 0)
                } else {
                    self.const_zero(elem)
                };
                Some((elem, scalar))
            }
            ConstKind::Aggregate(elems)
                if !elems.is_empty()
                    && elems
                        .iter()
                        .all(|elem| self.constant(*elem).kind == self.constant(elems[0]).kind) =>
            {
                Some((elem, elems[0]))
            }
            _ => None,
        }
    }

    fn gep_index_result_type(&self, current: TypeId, index: &GepIndex) -> TypeId {
        let lane = match index.value.kind() {
            OperandKind::Const(id) => match &self.constant(id).kind {
                ConstKind::Int(value) => Some(*value),
                ConstKind::ZeroInitializer => Some(0),
                ConstKind::Aggregate(elems) => elems.first().and_then(|elem| {
                    if let ConstKind::Int(value) = self.constant(*elem).kind {
                        Some(value)
                    } else {
                        None
                    }
                }),
                _ => None,
            },
            _ => None,
        };
        match self.types.get(current) {
            Type::Array { elem, .. } | Type::Vector { elem, .. } => *elem,
            Type::Struct { fields, .. } => lane
                .and_then(|lane| usize::try_from(lane).ok())
                .and_then(|lane| fields.get(lane).copied())
                .unwrap_or(current),
            _ => INVALID_TYPE,
        }
    }

    /// Returns the type of a constant.
    pub fn constant(&self, id: ConstId) -> &Constant {
        self.constants.get(id)
    }

    /// Returns the number of functions.
    pub fn function_count(&self) -> usize {
        self.functions.len()
    }

    /// Returns the number of globals.
    pub fn global_count(&self) -> usize {
        self.globals.len()
    }

    /// Returns a display wrapper for a type.
    pub fn display_type(&self, id: TypeId) -> crate::ty::TypeDisplay<'_> {
        self.types.display(id)
    }

    /// Returns the function type of `id` when it has one.
    /// The signature without copying its parameter list.
    pub fn function_signature(&self, id: FuncId) -> Option<(TypeId, &[TypeId], bool)> {
        if !self.types.is_valid(self.functions[id].ty) {
            return None;
        }
        match self.types.get(self.functions[id].ty) {
            Type::Function {
                ret,
                params,
                varargs,
            } => Some((*ret, params.as_slice(), *varargs)),
            _ => None,
        }
    }

    pub fn function_type(&self, id: FuncId) -> Option<(TypeId, Vec<TypeId>, bool)> {
        if !self.types.is_valid(self.functions[id].ty) {
            return None;
        }
        match self.types.get(self.functions[id].ty) {
            Type::Function {
                ret,
                params,
                varargs,
            } => Some((*ret, params.clone(), *varargs)),
            _ => None,
        }
    }
}

fn rewrite_forward_operand(
    operand: &mut Operand,
    function_to_global: &FastHashMap<FuncId, GlobalId>,
    global_to_function: &FastHashMap<GlobalId, FuncId>,
) -> bool {
    match operand.kind() {
        OperandKind::Function(function) => {
            if let Some(global) = function_to_global.get(&function) {
                operand.set_kind(OperandKind::Global(*global));
                return true;
            }
        }
        OperandKind::Global(global) => {
            if let Some(function) = global_to_function.get(&global) {
                operand.set_kind(OperandKind::Function(*function));
                return true;
            }
        }
        _ => {}
    }
    false
}

fn half_bits(value: f64) -> u16 {
    let bits = (value as f32).to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x7f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if mantissa != 0 { 0x200 } else { 0 };
    }
    let unbiased = exp - 127 + 15;
    if unbiased >= 0x1f {
        return sign | 0x7c00;
    }
    if unbiased <= 0 {
        if unbiased < -10 {
            return sign;
        }
        let mantissa = mantissa | 0x80_0000;
        let shift = (14 - unbiased) as u32;
        return sign | (mantissa >> shift) as u16;
    }
    sign | ((unbiased as u16) << 10) | (mantissa >> 13) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Struct elements take their allocation size, sizes wrap at 2^64, and
    /// only a struct of one scalable vector type has a size.
    #[test]
    fn aggregate_sizes_match_data_layout() {
        let mut module = Module::new();
        let i8_ty = module.types.int(8);
        let i64_ty = module.types.int(64);
        let x87 = module.types.float(FloatKind::X86Fp80);
        let structure = |module: &mut Module, fields: Vec<TypeId>, packed| {
            module.types.intern(Type::Struct {
                fields,
                packed,
                name: None,
            })
        };
        let after_x87 = structure(&mut module, vec![x87, i8_ty], true);
        assert_eq!(module.type_alloc_size(after_x87), 17);
        let long = module.types.array(i64_ty, u64::MAX);
        assert_eq!(module.type_alloc_size(long), u64::MAX - 7);
        let half = module.types.array(i8_ty, 1 << 32);
        let wrapped = module.types.array(half, 1 << 32);
        assert_eq!(module.type_alloc_size(wrapped), 0);
        let overflowing = structure(&mut module, vec![long, i64_ty], true);
        assert_eq!(module.type_alloc_size(overflowing), 0);

        let scalable = module.types.vector(i64_ty, 2, true);
        let pair = structure(&mut module, vec![scalable, scalable], false);
        assert!(module.is_sized_type(pair) && module.is_scalable_type(pair));
        let mixed = structure(&mut module, vec![i64_ty, scalable], false);
        assert!(!module.is_sized_type(mixed) && module.is_scalable_type(mixed));
        let array = module.types.array(scalable, 2);
        let nested = structure(&mut module, vec![array], false);
        assert!(module.is_sized_type(array) && !module.is_sized_type(nested));
    }

    #[test]
    fn pointer_widths_follow_data_layout_changes() {
        // The width cache must not outlive a write to the public layout:
        // pointer sizes, and so a vector of pointers, depend on it.
        let mut module = Module::new();
        let ptr = module.types.pointer();
        let pair = module.types.vector(ptr, 2, false);
        assert_eq!(module.type_bit_width(ptr), Some(64));
        assert_eq!(module.type_store_size(pair), 16);
        module.set_data_layout(Some("e-p:32:32".into()));
        assert_eq!(module.type_bit_width(ptr), Some(32));
        assert_eq!(module.type_bit_width(pair), Some(64));
        assert_eq!(module.type_store_size(pair), 8);
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn metadata_layout_stays_compact() {
        // A module with debug info stores one entry per metadata node, and
        // about half of those nodes are locations: `Metadata::Location`
        // must not grow the 32-byte entry.
        assert_eq!(core::mem::size_of::<crate::debug::DebugLocation>(), 24);
        assert_eq!(core::mem::size_of::<Metadata>(), 32);
    }

    #[test]
    fn a_deep_bitcast_chain_folds_without_recursion() {
        let mut module = Module::new();
        let ty = module.types.int(32);
        let mut id = module.const_int(ty, 0);
        for _ in 0..100_000 {
            let value = Operand::constant(ty, id);
            let kind = ConstKind::Expr(ConstExpr::Cast {
                op: CastOp::BitCast,
                value,
            });
            id = module.add_constant(Constant::new(ty, kind));
        }
        module.fold_trivial_constants();
        assert_eq!(module.constant(id).kind, ConstKind::Int(0));
    }

    #[test]
    fn a_gep_with_a_bitcast_zero_index_folds_to_its_source() {
        let mut module = Module::new();
        let i8_ty = module.types.int(8);
        let i64_ty = module.types.int(64);
        let ptr_ty = module.types.pointer();
        let zero = module.const_int(i64_ty, 0);
        let bitcast_zero = module.add_constant(Constant::new(
            i64_ty,
            ConstKind::Expr(ConstExpr::Cast {
                op: CastOp::BitCast,
                value: Operand::constant(i64_ty, zero),
            }),
        ));
        let null = module.const_null(ptr_ty);
        let gep = module.add_constant(Constant::new(
            ptr_ty,
            ConstKind::Expr(ConstExpr::Gep(Box::new(crate::constant::GepExpr {
                flags: 0,
                inrange: None,
                source_ty: i8_ty,
                ptr: Operand::constant(ptr_ty, null),
                indices: vec![GepIndex {
                    ty: i64_ty,
                    value: Operand::constant(i64_ty, bitcast_zero),
                }],
            }))),
        ));
        module.fold_trivial_constants();
        assert_eq!(module.constant(gep).kind, ConstKind::Null);
    }

    #[test]
    fn scalable_types_are_found_through_shared_fields_and_cycles() {
        let mut types = TypeTable::new();
        let i8_ty = types.int(8);
        let scalable = types.vector(i8_ty, 4, true);
        let fixed = types.vector(i8_ty, 4, false);
        // Each struct holds the one before it twice: 2^60 paths, 61 types.
        let mut shared = types.intern(Type::Struct {
            fields: vec![fixed],
            packed: false,
            name: None,
        });
        for _ in 0..60 {
            shared = types.intern(Type::Struct {
                fields: vec![shared, shared],
                packed: false,
                name: None,
            });
        }
        let array = types.array(shared, 2);
        let with_scalable = types.intern(Type::Struct {
            fields: vec![array, scalable],
            packed: false,
            name: None,
        });
        let scalable_array = types.array(scalable, 2);
        let through_array = types.intern(Type::Struct {
            fields: vec![fixed, scalable_array],
            packed: false,
            name: None,
        });
        // %a = { %b, <vscale x 4 x i8> }, %b = { %a }: whichever is asked
        // first, both reach the scalable vector. %c = { %d }, %d = { %c }
        // reaches none.
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|name| types.named(name));
        types.define_named("a", vec![b, scalable], false).unwrap();
        types.define_named("b", vec![a], false).unwrap();
        types.define_named("c", vec![d], false).unwrap();
        types.define_named("d", vec![c, i8_ty], false).unwrap();

        let mut found = ScalableTypes::default();
        assert!(!found.contains(&types, shared));
        assert!(!found.contains(&types, array));
        assert!(found.contains(&types, with_scalable));
        assert!(found.contains(&types, scalable));
        assert!(!found.contains(&types, fixed));
        assert!(found.contains(&types, through_array));
        assert!(found.contains(&types, scalable_array));
        assert!(found.contains(&types, b));
        assert!(found.contains(&types, a));
        assert!(!found.contains(&types, c));
        assert!(!found.contains(&types, d));
        assert!(!found.contains(&types, INVALID_TYPE));
        let mut found = ScalableTypes::default();
        assert!(found.contains(&types, a));
        assert!(found.contains(&types, b));
        assert!(!found.contains(&types, d));
        assert!(found.open.is_empty());
    }

    #[test]
    fn named_metadata_keeps_its_index_through_every_change() {
        let mut module = Module::new();
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|name| module.intern(name));
        assert!(module.add_named_metadata(a, Vec::new()));
        assert!(module.add_named_metadata(b, Vec::new()));
        assert!(!module.add_named_metadata(a, Vec::new()), "duplicate name");
        assert!(module.add_named_metadata(c, Vec::new()));
        module.named_metadata.retain(|(name, _)| *name != a);
        assert_eq!(module.named_metadata.position_of(a), None);
        assert_eq!(module.named_metadata.position_of(b), Some(0));
        assert_eq!(module.named_metadata.position_of(c), Some(1));
        assert!(module.add_named_metadata(a, Vec::new()), "a was removed");
        module.named_metadata.remove(0);
        assert_eq!(module.named_metadata.position_of(c), Some(0));
        assert_eq!(module.named_metadata.position_of(a), Some(1));
        assert!(module.add_named_metadata(d, Vec::new()));
        let names: Vec<Symbol> = module
            .named_metadata
            .iter()
            .map(|(name, _)| *name)
            .collect();
        assert_eq!(names, [c, a, d]);
    }

    #[test]
    fn expansion_names_take_the_first_free_suffix() {
        let mut interner = Interner::default();
        let taken = ["constexpr", "constexpr1", "constexpr3"].map(|name| interner.intern(name));
        let mut names = UniqueNames::new(taken.into_iter());
        let picked: Vec<String> = (0..4)
            .map(|_| {
                let symbol = names.pick(&mut interner, "constexpr");
                interner.resolve(symbol).to_string()
            })
            .collect();
        assert_eq!(
            picked,
            ["constexpr2", "constexpr4", "constexpr5", "constexpr6"]
        );
        let other = names.pick(&mut interner, "phi.constexpr");
        assert_eq!(interner.resolve(other), "phi.constexpr");
    }

    #[test]
    fn caches_small_i32_constants() {
        let mut module = Module::new();
        let i32_ty = module.types.int(32);
        let i64_ty = module.types.int(64);
        let first = module.const_int(i32_ty, 7);
        assert_eq!(module.const_int(i32_ty, 7), first);
        assert_ne!(module.const_int(i64_ty, 7), first);
        let wide = module.const_int(i32_ty, 300);
        assert_eq!(module.const_int(i32_ty, 300), wide);
    }

    #[test]
    fn splits_each_attribute_group_once_and_again_after_a_change() {
        fn parts(module: &Module, id: u32) -> Option<std::result::Result<Vec<&str>, &'static str>> {
            module
                .attr_group_parts(id)
                .map(|parts| parts.map(Iterator::collect))
        }
        let mut module = Module::new();
        module.push_attr_group(
            0,
            r#"noinline "a b"="c d" memory(argmem: read, inaccessiblemem: write) #1"#.to_string(),
        );
        module.push_attr_group(1, "  nounwind   uwtable(sync) ".to_string());
        assert_eq!(
            parts(&module, 0),
            Some(Ok(vec![
                "noinline",
                r#""a b"="c d""#,
                "memory(argmem: read, inaccessiblemem: write)",
                "#1",
            ]))
        );
        assert_eq!(
            parts(&module, 1),
            Some(Ok(vec!["nounwind", "uwtable(sync)"]))
        );
        assert_eq!(parts(&module, 2), None);

        // Text that does not split reports what the bitcode writer reports.
        module.push_attr_group(1, "nounwind)".to_string());
        assert_eq!(
            parts(&module, 1),
            Some(Err("unbalanced attribute parentheses"))
        );
        module.update_attr_groups(|groups| groups[1].1 = "memory(read".to_string());
        assert_eq!(parts(&module, 1), Some(Err("unterminated attribute group")));
        module.update_attr_groups(|groups| groups[1].1 = r#""a"="b"#.to_string());
        assert_eq!(parts(&module, 1), Some(Err("unterminated attribute group")));
        module.update_attr_groups(|groups| groups[1].1 = "cold".to_string());
        assert_eq!(parts(&module, 1), Some(Ok(vec!["cold"])));
    }

    #[test]
    fn indexes_attribute_groups_by_first_position_and_last_body() {
        let mut module = Module::new();
        module.push_attr_group(3, "align=16".to_string());
        module.push_attr_group(1, "nounwind".to_string());
        module.push_attr_group(3, "align=32".to_string());
        assert_eq!(module.attr_group_text(3), Some("align=32"));
        assert_eq!(module.attr_group_text(1), Some("nounwind"));
        assert_eq!(module.attr_group_text(2), None);
        assert_eq!(
            module
                .attr_groups()
                .iter()
                .map(|(id, _)| *id)
                .collect::<Vec<_>>(),
            vec![3, 1]
        );
        module.update_attr_groups(|groups| {
            groups.retain(|(id, _)| *id != 1);
        });
        assert_eq!(module.attr_group_text(3), Some("align=32"));
        assert_eq!(module.attr_group_text(1), None);
    }

    #[test]
    fn interns_names_and_finds_symbols() {
        let mut module = Module::new();
        let name = module.intern("main");
        let i32_ty = module.types.int(32);
        let fnty = module.types.function(i32_ty, vec![], false);
        let function = Function::new(name, fnty);
        let id = module.add_function(function);
        assert_eq!(module.function_named(name), Some(id));
        assert_eq!(module.name(name), "main");
    }

    #[test]
    fn refreshes_unnamed_slots_after_module_edits() {
        let mut module = Module::new();
        let i32_ty = module.types.int(32);
        let fnty = module.types.function(i32_ty, vec![], false);
        let function_name = module.intern("\0unnamed0");
        let function = Function::new(function_name, fnty);
        let function_id = module.add_function(function);
        module.mark_unnamed_function(function_id);
        module.assign_unnamed_slots();
        assert_eq!(module.unnamed_function_slot(function_id), Some(0));

        let global_name = module.intern("\0unnamed1");
        let global = Global {
            name: global_name,
            kind: GlobalKind::Variable,
            ty: i32_ty,
            init: None,
            linkage: Linkage::External,
            visibility: Visibility::Default,
            dll_storage: DllStorageClass::None,
            is_const: false,
            tls_model: ThreadLocal::None,
            unnamed_addr: false,
            local_unnamed_addr: false,
            dso_local: false,
            externally_initialized: false,
            addrspace: 0,
            align: None,
            section: None,
            partition: None,
            code_model: CodeModel::None,
            no_sanitize_address: false,
            no_sanitize_hwaddress: false,
            sanitize_memtag: false,
            sanitize_address_dyninit: false,
            comdat: None,
            attr_group: None,
            metadata: None,
        };
        let global_id = module.add_global(global);
        module.mark_unnamed_global(global_id);
        module.assign_unnamed_slots();

        assert_eq!(module.unnamed_global_slot(global_id), Some(0));
        assert_eq!(module.unnamed_function_slot(function_id), Some(1));

        let named_name = module.intern("named");
        let named = Global {
            name: named_name,
            kind: GlobalKind::Variable,
            ty: i32_ty,
            init: None,
            linkage: Linkage::External,
            visibility: Visibility::Default,
            dll_storage: DllStorageClass::None,
            is_const: false,
            tls_model: ThreadLocal::None,
            unnamed_addr: false,
            local_unnamed_addr: false,
            dso_local: false,
            externally_initialized: false,
            addrspace: 0,
            align: None,
            section: None,
            partition: None,
            code_model: CodeModel::None,
            no_sanitize_address: false,
            no_sanitize_hwaddress: false,
            sanitize_memtag: false,
            sanitize_address_dyninit: false,
            comdat: None,
            attr_group: None,
            metadata: None,
        };
        module.add_global(named);
        assert!(!module.unnamed_function_slots.is_empty());
        assert_eq!(module.unnamed_function_slot(function_id), Some(1));
    }

    #[test]
    fn builds_constants() {
        let mut module = Module::new();
        let i32_ty = module.types.int(32);
        let id = module.const_int(i32_ty, 7);
        assert_eq!(module.constant(id).kind, ConstKind::Int(7));
        let null = module.const_null(i32_ty);
        assert_eq!(module.constant(null).kind, ConstKind::Null);
    }

    #[test]
    fn reuses_aggregate_constants() {
        let mut module = Module::new();
        let i32_ty = module.types.int(32);
        let vec_ty = module.types.vector(i32_ty, 2, false);
        let one = module.const_int(i32_ty, 1);
        let mut make =
            || module.add_constant(Constant::new(vec_ty, ConstKind::Aggregate(vec![one, one])));
        let first = make();
        let second = make();
        assert_eq!(first, second);
    }

    #[test]
    fn integer_alignments_follow_default_entries() {
        let mut module = Module::new();
        let i128_ty = module.types.int(128);
        assert_eq!(module.abi_alignment(i128_ty), 4);
        assert_eq!(module.preferred_alignment(i128_ty), 8);
        let i64_ty = module.types.int(64);
        assert_eq!(module.abi_alignment(i64_ty), 4);
        assert_eq!(module.preferred_alignment(i64_ty), 8);
        module.set_data_layout(Some("e-i128:128:128".to_string()));
        assert_eq!(module.abi_alignment(i128_ty), 16);
        assert_eq!(module.preferred_alignment(i128_ty), 16);
    }

    #[test]
    fn packed_struct_abi_alignment_is_one() {
        let mut module = Module::new();
        module.set_data_layout(Some("e-a:64:64".to_string()));
        let i32_ty = module.types.int(32);
        let packed = module.types.intern(Type::Struct {
            fields: vec![i32_ty],
            packed: true,
            name: None,
        });
        let unpacked = module.types.intern(Type::Struct {
            fields: vec![i32_ty],
            packed: false,
            name: None,
        });
        assert_eq!(module.abi_alignment(packed), 1);
        assert_eq!(module.preferred_alignment(packed), 8);
        assert_eq!(module.abi_alignment(unpacked), 8);
        module.set_data_layout(Some("e-a:64:64-p1:128:128".to_string()));
        let pointer = module.types.pointer_in(1);
        let packed_pointer = module.types.intern(Type::Struct {
            fields: vec![pointer],
            packed: true,
            name: None,
        });
        assert_eq!(module.abi_alignment(packed_pointer), 1);
        assert_eq!(module.preferred_alignment(packed_pointer), 8);
    }

    #[test]
    fn array_gep_stride_uses_element_allocation_size() {
        let mut module = Module::new();
        module.set_data_layout(Some("e-i32:64".to_string()));
        let i32_ty = module.types.int(32);
        let array = module.types.array(i32_ty, 2);
        assert_eq!(module.type_alloc_size(i32_ty), 8);
        assert_eq!(module.type_store_size(array), 16);
        let nested = module.types.array(array, 2);
        assert_eq!(module.type_store_size(nested), 32);
    }

    #[test]
    fn recursive_struct_is_unsized() {
        let mut module = Module::new();
        let named = module.types.named("T");
        module
            .types
            .define_named("T", vec![named], false)
            .expect("define recursive struct");
        assert!(!module.is_sized_type(named));
    }

    #[test]
    fn shared_struct_sizedness_is_memoized() {
        let mut module = Module::new();
        let empty = module.types.intern(Type::Struct {
            fields: Vec::new(),
            packed: false,
            name: None,
        });
        let mut current = empty;
        for _ in 0..64 {
            current = module.types.intern(Type::Struct {
                fields: vec![current, current],
                packed: false,
                name: None,
            });
        }
        assert!(module.is_sized_type(current));
        assert_eq!(module.type_store_size(current), 0);
        assert_eq!(module.abi_alignment(current), 1);
        assert_eq!(module.preferred_alignment(current), 8);
    }

    #[test]
    fn a_gep_with_a_later_zero_bitcast_index_folds() {
        let mut module = Module::new();
        let i8_ty = module.types.int(8);
        let i32_ty = module.types.int(32);
        let ptr_ty = module.types.pointer();
        let name = module.intern("base");
        let global = module.global_or_insert(name);
        module.globals[global].ty = i8_ty;
        let global_value = module.add_constant(Constant::new(ptr_ty, ConstKind::Global(global)));
        // The GEP is recorded before the index it refers to, as the bitcode
        // reader does when it allocates constant slots first.
        let bitcast = module.add_constant_slot(i32_ty);
        let gep = module.add_constant(Constant::new(
            ptr_ty,
            ConstKind::Expr(ConstExpr::Gep(Box::new(crate::constant::GepExpr {
                flags: 0,
                inrange: None,
                source_ty: i8_ty,
                ptr: Operand::constant(ptr_ty, global_value),
                indices: vec![GepIndex {
                    ty: i32_ty,
                    value: Operand::constant(i32_ty, bitcast),
                }],
            }))),
        ));
        let zero = module.const_int(i32_ty, 0);
        module.constants[bitcast] = Constant::new(
            i32_ty,
            ConstKind::Expr(ConstExpr::Cast {
                op: CastOp::BitCast,
                value: Operand::constant(i32_ty, zero),
            }),
        );
        module.fold_trivial_constants();
        assert!(
            matches!(module.constants[gep].kind, ConstKind::Global(id) if id == global),
            "{:?}",
            module.constants[gep].kind
        );
    }

    #[test]
    fn deep_zero_bitcast_chain_folds_without_recursion() {
        let mut module = Module::new();
        let i8_ty = module.types.int(8);
        let i32_ty = module.types.int(32);
        let ptr_ty = module.types.pointer();
        let name = module.intern("base");
        let global = module.global_or_insert(name);
        module.globals[global].ty = i8_ty;
        let global_value = module.add_constant(Constant::new(ptr_ty, ConstKind::Global(global)));
        let index = module.add_constant_slot(i32_ty);
        let gep = module.add_constant(Constant::new(
            ptr_ty,
            ConstKind::Expr(ConstExpr::Gep(Box::new(crate::constant::GepExpr {
                flags: 0,
                inrange: None,
                source_ty: i8_ty,
                ptr: Operand::constant(ptr_ty, global_value),
                indices: vec![GepIndex {
                    ty: i32_ty,
                    value: Operand::constant(i32_ty, index),
                }],
            }))),
        ));
        let zero = module.const_int(i32_ty, 0);
        let mut current = zero;
        for _ in 0..100_000 {
            current = module.add_constant(Constant::new(
                i32_ty,
                ConstKind::Expr(ConstExpr::Cast {
                    op: CastOp::BitCast,
                    value: Operand::constant(i32_ty, current),
                }),
            ));
        }
        module.constants[index] = module.constants[current].clone();
        module.fold_trivial_constants();
        assert!(
            matches!(module.constants[gep].kind, ConstKind::Global(id) if id == global),
            "{:?}",
            module.constants[gep].kind
        );
    }

    #[test]
    fn debug_location_reachability_does_not_depend_on_the_root_order() {
        let mut module = Module::new();
        let location = module.add_metadata(Metadata::Location {
            distinct: false,
            location: crate::debug::DebugLocation {
                line: 1,
                column: 0,
                atom_rank: 0,
                implicit_code: false,
                scope: None,
                inlined_at: None,
                atom_group: 0,
            },
        });
        let first = module.add_metadata(Metadata::Node {
            distinct: true,
            operands: Vec::new(),
        });
        let second = module.add_metadata(Metadata::Node {
            distinct: true,
            operands: Vec::new(),
        });
        // first -> second, first -> location; second -> first. `second`
        // reaches the location through `first`, but a walk that starts at
        // `first` meets `second` while `first` is still being walked.
        *module.metadata.get_mut(first) = Metadata::Node {
            distinct: true,
            operands: vec![
                MetadataOperand::Node(second),
                MetadataOperand::Inline(location),
            ],
        };
        *module.metadata.get_mut(second) = Metadata::Node {
            distinct: true,
            operands: vec![MetadataOperand::Node(first)],
        };
        let mut reach = Reachability::default();
        let processed = FastHashMap::default();
        assert!(module.reaches_debug_location(first, &mut reach, &processed));
        assert!(module.reaches_debug_location(second, &mut reach, &processed));
    }

    #[test]
    fn cyclic_diamond_loop_metadata_strips_without_rewalking() {
        const LEVELS: usize = 20;
        let mut module = Module::new();
        let node = |module: &mut Module| {
            module.add_metadata(Metadata::Node {
                distinct: true,
                operands: Vec::new(),
            })
        };
        let root = node(&mut module);
        let mut levels = Vec::with_capacity(LEVELS);
        for _ in 0..LEVELS {
            levels.push((node(&mut module), node(&mut module), node(&mut module)));
        }
        let last = node(&mut module);
        let hint = module.add_metadata(Metadata::String(
            b"llvm.loop.mustprogress".as_slice().into(),
        ));
        *module.metadata.get_mut(root) = Metadata::Node {
            distinct: true,
            operands: vec![
                MetadataOperand::Node(root),
                MetadataOperand::Node(levels[0].0),
            ],
        };
        for (index, &(a, b, c)) in levels.iter().enumerate() {
            let next = levels.get(index + 1).map_or(last, |level| level.0);
            *module.metadata.get_mut(a) = Metadata::Node {
                distinct: true,
                operands: vec![MetadataOperand::Node(b), MetadataOperand::Node(c)],
            };
            for id in [b, c] {
                *module.metadata.get_mut(id) = Metadata::Node {
                    distinct: true,
                    operands: vec![MetadataOperand::Node(next), MetadataOperand::Node(root)],
                };
            }
        }
        *module.metadata.get_mut(last) = Metadata::Node {
            distinct: true,
            operands: vec![MetadataOperand::Node(root), MetadataOperand::Inline(hint)],
        };

        let void = module.types.void();
        let fnty = module.types.function(void, Vec::new(), false);
        let mut function = Function::new(module.intern("f"), fnty);
        function.is_declaration = false;
        let entry = function.add_block(None);
        let inst = function.add_inst(entry, Instruction::new(InstKind::Ret { value: None }));
        let fid = module.add_function(function);
        module.functions[fid]
            .inst_metadata
            .set_metadata_other_than_dbg(
                inst,
                vec![MetadataAttachment {
                    kind: "llvm.loop".to_string(),
                    node: root,
                }],
            );

        // No DILocation is reachable, so the loop ID stays unchanged. The
        // point is that the diamond does not double the work per level.
        assert!(module.strip_all_loop_debug_locations().is_empty());
    }

    #[test]
    fn bit_width_tracks_data_layout_changes() {
        let mut module = Module::new();
        let ptr = module.types.pointer();
        assert_eq!(module.type_bit_width(ptr), Some(64));
        module.set_data_layout(Some("e-p:32:32".to_string()));
        assert_eq!(module.type_bit_width(ptr), Some(32));
        let vector = module.types.vector(ptr, 2, false);
        assert_eq!(module.type_store_size(vector), 8);
        module.set_data_layout(Some("e-p:64:64".to_string()));
        assert_eq!(module.type_bit_width(ptr), Some(64));
        assert_eq!(module.type_store_size(vector), 16);
    }

    #[test]
    fn deeply_nested_arrays_have_a_bit_width() {
        let mut module = Module::new();
        let mut ty = module.types.int(8);
        for _ in 0..100_000 {
            ty = module.types.array(ty, 1);
        }
        assert_eq!(module.type_bit_width(ty), Some(8));
        assert_eq!(module.type_bit_width(ty), Some(8));
    }

    #[test]
    fn target_extensions_follow_llvm_layout_rules() {
        let mut module = Module::new();
        let void = module.types.void();
        let image = module.types.intern(Type::Target {
            name: "spirv.Image".into(),
            types: vec![void],
            ints: vec![1, 0, 0, 0, 0, 0, 0],
        });
        let literal = module.types.intern(Type::Target {
            name: "spirv.Literal".into(),
            types: Vec::new(),
            ints: Vec::new(),
        });
        assert!(module.is_sized_type(image));
        assert!(!module.is_sized_type(literal));
        assert_eq!(module.type_store_size(image), 8);
        assert_eq!(module.abi_alignment(image), 8);

        module.set_data_layout(Some("e-p:32:32".to_string()));
        assert_eq!(module.type_store_size(image), 4);
        assert_eq!(module.abi_alignment(image), 4);
        assert_eq!(module.preferred_alignment(image), 4);

        let padding = module.types.intern(Type::Target {
            name: "spirv.Padding".into(),
            types: Vec::new(),
            ints: vec![7],
        });
        assert_eq!(module.type_store_size(padding), 7);
        assert_eq!(module.abi_alignment(padding), 1);

        let barrier = module.types.intern(Type::Target {
            name: "amdgcn.named.barrier".into(),
            types: Vec::new(),
            ints: vec![1],
        });
        assert_eq!(module.type_store_size(barrier), 1);
        assert_eq!(module.type_alloc_size(barrier), 1);
        assert_eq!(module.type_bit_width(barrier), Some(8));
        assert_eq!(module.abi_alignment(barrier), 1);

        let svcount = module.types.intern(Type::Target {
            name: "aarch64.svcount".into(),
            types: Vec::new(),
            ints: Vec::new(),
        });
        assert_eq!(module.type_store_size(svcount), 2);
        assert_eq!(module.type_bit_width(svcount), Some(16));

        let i8_ty = module.types.int(8);
        let tuple_vector = module.types.intern(Type::Vector {
            elem: i8_ty,
            len: 4,
            scalable: true,
        });
        let tuple = module.types.intern(Type::Target {
            name: "riscv.vector.tuple".into(),
            types: vec![tuple_vector],
            ints: vec![2],
        });
        assert_eq!(module.type_store_size(tuple), 16);
        assert_eq!(module.type_bit_width(tuple), Some(128));
    }

    #[test]
    fn vector_alignment_respects_element_alignment_flag() {
        let mut module = Module::new();
        module.set_data_layout(Some("e-i32:64-ve".to_string()));
        let i32_ty = module.types.int(32);
        let vector = module.types.intern(Type::Vector {
            elem: i32_ty,
            len: 4,
            scalable: false,
        });
        assert_eq!(module.abi_alignment(vector), 8);
        assert_eq!(module.preferred_alignment(vector), 8);

        module.set_data_layout(Some("e-i32:64".to_string()));
        assert_eq!(module.abi_alignment(vector), 16);
        assert_eq!(module.preferred_alignment(vector), 16);

        module.set_data_layout(Some("e-i32:64-v128:32".to_string()));
        assert_eq!(module.abi_alignment(vector), 4);
        assert_eq!(module.preferred_alignment(vector), 4);

        module.set_data_layout(Some("e-i32:64-v128:32-ve".to_string()));
        assert_eq!(module.abi_alignment(vector), 4);
        assert_eq!(module.preferred_alignment(vector), 4);

        let i32_ty = module.types.int(32);
        let vector = module.types.intern(Type::Vector {
            elem: i32_ty,
            len: 4,
            scalable: false,
        });
        module.set_data_layout(Some("e-i32:64-ve".to_string()));
        assert_eq!(module.abi_alignment(vector), 8);
        module.set_data_layout(Some("e-i32:64".to_string()));
        assert_eq!(module.abi_alignment(vector), 16);

        let float_ty = module.types.float(FloatKind::Float);
        let float_vector = module.types.intern(Type::Vector {
            elem: float_ty,
            len: 1,
            scalable: false,
        });
        module.set_data_layout(Some("e-i32:64-ve".to_string()));
        assert_eq!(module.abi_alignment(float_vector), 4);
        assert_eq!(module.preferred_alignment(float_vector), 4);

        let ptr_ty = module.types.pointer_in(1);
        let ptr_vector = module.types.intern(Type::Vector {
            elem: ptr_ty,
            len: 1,
            scalable: false,
        });
        module.set_data_layout(Some("e-p:64:64-p1:32:32-ve".to_string()));
        assert_eq!(module.abi_alignment(ptr_vector), 4);
        assert_eq!(module.preferred_alignment(ptr_vector), 4);

        module.set_data_layout(Some("e-f32:64-f32:32-ve".to_string()));
        assert_eq!(module.abi_alignment(float_vector), 4);
        assert_eq!(module.preferred_alignment(float_vector), 4);
    }

    #[test]
    fn layout_spellings_normalize_and_keep_last_entry() {
        let mut module = Module::new();
        module.set_data_layout(Some(
            "e-p0:32:32-p0:32:64-p:32:32-f32:32-f32:64-f032:32-a:64:64-a0:32:32".to_string(),
        ));
        let ptr = module.types.pointer_in(0);
        assert_eq!(module.pointer_size(0), 4);
        assert_eq!(module.abi_alignment(ptr), 4);
        assert_eq!(module.preferred_alignment(ptr), 4);

        let ptr1 = module.types.pointer_in(1);
        assert_eq!(module.pointer_size(1), 4);
        assert_eq!(module.abi_alignment(ptr1), 4);

        let float_ty = module.types.float(FloatKind::Float);
        assert_eq!(module.abi_alignment(float_ty), 4);
        assert_eq!(module.preferred_alignment(float_ty), 4);

        let i32_ty = module.types.int(32);
        let struct_ty = module.types.intern(Type::Struct {
            fields: vec![i32_ty],
            packed: false,
            name: None,
        });
        assert_eq!(module.abi_alignment(struct_ty), 4);
        assert_eq!(module.preferred_alignment(struct_ty), 4);
    }

    #[test]
    fn x86_defaults_keep_flagged_pointer_specs() {
        let layout =
            canonicalize_data_layout("e-m:e-pe270:64:64", Some("x86_64-unknown-linux-gnu"));
        assert!(layout.contains("pe270:64:64"), "{layout}");
        assert!(layout.contains("-p270:"), "{layout}");
    }

    #[test]
    fn pointer_width_and_flags_are_preserved() {
        let mut module = Module::new();
        module.set_data_layout(Some("e-p0:36:32-v64:256".to_string()));
        let ptr2 = module.types.pointer_in(2);
        assert_eq!(module.pointer_size(2), 5);
        assert_eq!(module.pointer_bits(2), 36);
        assert_eq!(module.abi_alignment(ptr2), 4);
        let vector = module.types.intern(Type::Vector {
            elem: ptr2,
            len: 2,
            scalable: false,
        });
        assert_eq!(module.type_bit_width(vector), Some(72));
        assert_eq!(module.abi_alignment(vector), 16);

        module.set_data_layout(Some("e-p0:32:32".to_string()));
        let ptr1 = module.types.pointer_in(1);
        assert_eq!(module.abi_alignment(ptr1), 4);

        module.set_data_layout(Some("e-p0:32:32-pe200:64:64:64:32".to_string()));
        let ptr200 = module.types.pointer_in(200);
        assert_eq!(module.pointer_size(200), 8);
        assert_eq!(module.abi_alignment(ptr200), 8);
        assert_eq!(module.preferred_alignment(ptr200), 8);
    }

    #[test]
    fn vector_override_precedes_element_alignment() {
        let mut module = Module::new();
        module.set_data_layout(Some("e-i32:64-v128:32-ve".to_string()));
        let i32_ty = module.types.int(32);
        let vector = module.types.intern(Type::Vector {
            elem: i32_ty,
            len: 4,
            scalable: false,
        });
        assert_eq!(module.abi_alignment(vector), 4);
        assert_eq!(module.preferred_alignment(vector), 4);
    }

    #[test]
    fn spirv_type_array_uses_padded_element_stride() {
        let mut module = Module::new();
        module.set_data_layout(Some("e-i64:128".to_string()));
        let ty = module.types.intern(Type::Target {
            name: "spirv.Type".into(),
            types: Vec::new(),
            ints: vec![0, 16, 64],
        });
        assert_eq!(module.type_store_size(ty), 32);
        assert_eq!(module.type_alloc_size(ty), 32);
        assert_eq!(module.type_bit_width(ty), Some(256));
    }

    #[test]
    fn expands_removed_const_exprs() {
        let mut module = Module::new();
        let i1 = module.types.int(1);
        let i32_ty = module.types.int(32);
        let i64_ty = module.types.int(64);
        let one = module
            .constants
            .alloc(Constant::new(i64_ty, ConstKind::Int(1)));
        let zero = module
            .constants
            .alloc(Constant::new(i64_ty, ConstKind::Int(0)));
        let cmp = module.constants.alloc(Constant::new(
            i1,
            ConstKind::Expr(ConstExpr::Cmp {
                pred: 1,
                is_float: false,
                lhs: Operand::constant(i64_ty, one),
                rhs: Operand::constant(i64_ty, zero),
            }),
        ));
        let one32 = module
            .constants
            .alloc(Constant::new(i32_ty, ConstKind::Int(1)));
        let two32 = module
            .constants
            .alloc(Constant::new(i32_ty, ConstKind::Int(2)));
        let select = module.constants.alloc(Constant::new(
            i32_ty,
            ConstKind::Expr(ConstExpr::Select {
                cond: Operand::constant(i1, cmp),
                true_value: Operand::constant(i32_ty, one32),
                false_value: Operand::constant(i32_ty, two32),
            }),
        ));
        let fnty = module.types.function(i32_ty, vec![], false);
        let name = module.intern("f");
        let mut function = Function::new(name, fnty);
        let entry = function.add_block(None);
        function.is_declaration = false;
        function.add_inst(
            entry,
            Instruction::new(InstKind::Ret {
                value: Some(Operand::constant(i32_ty, select)),
            }),
        );
        module.add_function(function);

        module.expand_removed_const_exprs();

        let text = crate::print::print_module(&module);
        assert!(text.contains("%constexpr = icmp ne i64 1, 0"), "{text}");
        assert!(text.contains("%constexpr1 = select i1 %constexpr, i32 1, i32 2"));
        assert!(text.contains("ret i32 %constexpr1"));
        assert!(!text.contains("ret i32 select ("));
    }

    #[test]
    fn half_rounds_to_nearest() {
        assert_eq!(half_bits(1.0), 0x3c00);
        assert_eq!(half_bits(-2.0), 0xc000);
        assert_eq!(half_bits(0.0), 0);
    }
    #[test]
    fn debug_uniquify_reprocesses_parents_after_child_merge() {
        let mut module = Module::new();
        let expression = |module: &mut Module| {
            module.add_metadata(Metadata::Debug(Box::new(DebugNode {
                distinct: false,
                kind: crate::debug::DebugKind::Expression {
                    elements: Vec::new(),
                },
            })))
        };
        let first_expression = expression(&mut module);
        let second_expression = expression(&mut module);
        let location = |module: &mut Module, scope| {
            module.add_metadata(Metadata::Location {
                distinct: false,
                location: crate::debug::DebugLocation {
                    line: 1,
                    column: 1,
                    atom_rank: 0,
                    implicit_code: false,
                    scope: Some(scope),
                    inlined_at: None,
                    atom_group: 0,
                },
            })
        };
        let first_location = location(&mut module, first_expression);
        let second_location = location(&mut module, second_expression);
        let root = module.add_metadata(Metadata::Node {
            distinct: false,
            operands: vec![
                MetadataOperand::Node(first_location),
                MetadataOperand::Node(second_location),
            ],
        });
        let name = module.intern("n");
        module.named_metadata.insert(name, vec![root]);
        module.uniquify_metadata();
        let Metadata::Node { operands, .. } = module.metadata(root) else {
            panic!("root metadata changed kind");
        };
        assert_eq!(
            operands[0], operands[1],
            "parents must share after child merge"
        );
    }

    #[test]
    fn generic_debug_uniquify_reprocesses_parents_after_child_merge() {
        let mut module = Module::new();
        let generic = |module: &mut Module, operands: Vec<MetadataId>| {
            module.add_metadata(Metadata::Debug(Box::new(DebugNode {
                distinct: false,
                kind: crate::debug::DebugKind::Generic {
                    tag: 1,
                    header: None,
                    operands: operands.into_iter().map(Some).collect(),
                },
            })))
        };
        let first_child = generic(&mut module, Vec::new());
        let second_child = generic(&mut module, Vec::new());
        let first_parent = generic(&mut module, vec![first_child]);
        let second_parent = generic(&mut module, vec![second_child]);
        let root = module.add_metadata(Metadata::Node {
            distinct: false,
            operands: vec![
                MetadataOperand::Node(first_parent),
                MetadataOperand::Node(second_parent),
            ],
        });
        let name = module.intern("n");
        module.named_metadata.insert(name, vec![root]);
        module.uniquify_metadata();
        let Metadata::Node { operands, .. } = module.metadata(root) else {
            panic!("root metadata changed kind");
        };
        assert_eq!(
            operands[0], operands[1],
            "parents must share after child merge"
        );
    }
}

fn note_external_redirect(
    historical_groups: &FastHashMap<MetadataId, Arc<[MetadataId]>>,
    external: &mut FastHashMap<MetadataId, Vec<MetadataId>>,
    canonical: &CanonicalMap,
    source: MetadataId,
    target: MetadataId,
) {
    let Some(members) = historical_groups.get(&source) else {
        return;
    };
    let group = members[0];
    let target = resolved_metadata_id(canonical, target);
    if historical_groups.get(&target).map(|members| members[0]) != Some(group) {
        external.entry(group).or_default().push(source);
    }
}

/// What `debug_info_has_issues` learns about scopes and locations, by
/// metadata id. Dense tables keep each check free of hashing and
/// allocation, and remembering every entry on a walked path keeps many
/// locations on one deep inline chain linear.
struct LocationScopes {
    /// The subprogram each scope belongs to: 0 unknown, 1 being walked,
    /// 2 none, otherwise the subprogram's raw id plus 3.
    scope: Vec<u32>,
    /// The function each location was last checked against (raw id plus 1,
    /// 0 for none), and the answer: 0 being walked, 1 no, 2 yes.
    location: Vec<(u32, u8)>,
    scope_path: Vec<MetadataId>,
    location_path: Vec<MetadataId>,
}

impl LocationScopes {
    fn new(module: &Module) -> Self {
        Self {
            scope: vec![0; module.metadata.len()],
            location: vec![(0, 0); module.metadata.len()],
            scope_path: Vec::new(),
            location_path: Vec::new(),
        }
    }

    /// The subprogram a scope belongs to, through lexical blocks.
    fn scope_subprogram(&mut self, module: &Module, mut id: MetadataId) -> Option<MetadataId> {
        self.scope_path.clear();
        let result = loop {
            match self.scope.get(id.index()).copied() {
                Some(0) => {}
                Some(value @ 3..) => break Some(MetadataId::from_raw(value - 3)),
                _ => break None,
            }
            self.scope[id.index()] = 1;
            self.scope_path.push(id);
            match module.metadata(id) {
                Metadata::Debug(node) => match &node.kind {
                    crate::debug::DebugKind::Subprogram { .. } => break Some(id),
                    crate::debug::DebugKind::LexicalBlock { scope, .. }
                    | crate::debug::DebugKind::LexicalBlockFile { scope, .. } => {
                        let Some(scope) = *scope else {
                            break None;
                        };
                        id = scope;
                    }
                    _ => break None,
                },
                _ => break None,
            }
        };
        let answer = result.map_or(2, |subprogram| subprogram.raw() + 3);
        for id in self.scope_path.drain(..) {
            self.scope[id.index()] = answer;
        }
        result
    }

    /// Whether a debug location, following `inlinedAt`, names `function_sp`.
    fn location_in_function(
        &mut self,
        module: &Module,
        id: MetadataId,
        function_sp: MetadataId,
    ) -> bool {
        let key = function_sp.raw() + 1;
        let mut current = Some(id);
        let mut path = core::mem::take(&mut self.location_path);
        path.clear();
        let result = loop {
            let Some(id) = current else {
                break false;
            };
            let Some(&(checked, answer)) = self.location.get(id.index()) else {
                break false;
            };
            if checked == key {
                break answer == 2;
            }
            self.location[id.index()] = (key, 0);
            path.push(id);
            match module.metadata(id) {
                Metadata::Location { location, .. } => {
                    let scope = location
                        .scope
                        .and_then(|scope| self.scope_subprogram(module, scope));
                    if scope == Some(function_sp) {
                        break true;
                    }
                    current = location.inlined_at;
                }
                _ => break false,
            }
        };
        let answer = if result { 2 } else { 1 };
        for id in path.drain(..) {
            self.location[id.index()] = (key, answer);
        }
        self.location_path = path;
        result
    }
}

/// The raw tuples `canonicalize_metadata`'s cyclic-tuple fallback may
/// project onto a self-referential node, and the same indexed by child.
type FallbackCandidates<'a> = (
    Vec<(MetadataId, &'a [MetadataOperand])>,
    FastHashMap<MetadataId, Vec<(MetadataId, &'a [MetadataOperand])>>,
);

fn fallback_candidates(
    raw_operands: &FastHashMap<MetadataId, Vec<MetadataOperand>>,
) -> FallbackCandidates<'_> {
    // A candidate is a raw node that is not self-referential. Keeping this
    // list separate avoids scanning every self-referential node in the
    // module for each of them.
    let candidate_raw: Vec<(MetadataId, &[MetadataOperand])> = raw_operands
        .iter()
        .filter(|(id, raw)| {
            !raw.iter().any(|operand| {
                matches!(
                    operand,
                    MetadataOperand::Inline(child) | MetadataOperand::Node(child)
                        if child == *id
                )
            })
        })
        .map(|(&id, raw)| (id, raw.as_slice()))
        .collect();
    // Without redirects or historical groups a candidate can only project
    // onto a self-referential node if it names the same raw child, so index
    // candidates by their children instead of scanning all of them.
    let mut candidates_by_child: FastHashMap<MetadataId, Vec<(MetadataId, &[MetadataOperand])>> =
        FastHashMap::default();
    for &(other, raw) in &candidate_raw {
        for operand in raw {
            if let MetadataOperand::Inline(child) | MetadataOperand::Node(child) = operand {
                candidates_by_child
                    .entry(*child)
                    .or_default()
                    .push((other, raw));
            }
        }
    }
    (candidate_raw, candidates_by_child)
}

/// The debug nodes and locations that refer to each metadata entry, in
/// `ids` order, as one flat list with an offset per entry: two passes and
/// no allocation per child.
struct DebugParents {
    offsets: Vec<u32>,
    parents: Vec<MetadataId>,
}

impl DebugParents {
    fn new(module: &Module, ids: &[MetadataId], refs: &mut Vec<MetadataId>) -> Self {
        let mut for_each_ref = |each: &mut dyn FnMut(MetadataId, MetadataId)| {
            for &id in ids {
                refs.clear();
                match module.metadata(id) {
                    Metadata::Debug(node) => node.push_metadata_refs(refs),
                    Metadata::Location { location, .. } => location.push_metadata_refs(refs),
                    _ => continue,
                }
                for &child in refs.iter() {
                    each(id, child);
                }
            }
        };
        let mut offsets = vec![0u32; module.metadata.len() + 1];
        for_each_ref(&mut |_, child| {
            if let Some(count) = offsets.get_mut(child.index() + 1) {
                *count += 1;
            }
        });
        for index in 1..offsets.len() {
            offsets[index] += offsets[index - 1];
        }
        let total = offsets.last().copied().unwrap_or(0) as usize;
        let mut next = offsets.clone();
        let mut parents = vec![MetadataId::from_raw(0); total];
        for_each_ref(&mut |id, child| {
            if let Some(slot) = next.get_mut(child.index()) {
                parents[*slot as usize] = id;
                *slot += 1;
            }
        });
        Self { offsets, parents }
    }

    fn of(&self, child: MetadataId) -> &[MetadataId] {
        let index = child.index();
        match (self.offsets.get(index), self.offsets.get(index + 1)) {
            (Some(&start), Some(&end)) => &self.parents[start as usize..end as usize],
            _ => &[],
        }
    }
}

/// The debug nodes that share one hash in `uniquify_debug_metadata`:
/// nearly always one, which needs no allocation.
enum HashBucket {
    One(MetadataId),
    Many(Vec<MetadataId>),
}

impl HashBucket {
    fn as_slice(&self) -> &[MetadataId] {
        match self {
            Self::One(id) => core::slice::from_ref(id),
            Self::Many(ids) => ids,
        }
    }

    fn push(&mut self, id: MetadataId) {
        match self {
            Self::One(first) => *self = Self::Many(vec![*first, id]),
            Self::Many(ids) => ids.push(id),
        }
    }

    /// Removes `id`, and returns whether the bucket is now empty.
    fn remove(&mut self, id: MetadataId) -> bool {
        match self {
            Self::One(first) => *first == id,
            Self::Many(ids) => {
                if let Some(index) = ids.iter().position(|&entry| entry == id) {
                    ids.swap_remove(index);
                }
                ids.is_empty()
            }
        }
    }
}

fn remove_hashed_metadata(
    seen: &mut FastHashMap<u64, HashBucket>,
    hash_of: &mut [u64],
    id: MetadataId,
) {
    let hash = core::mem::take(&mut hash_of[id.index()]);
    if hash == 0 {
        return;
    }
    if let Some(bucket) = seen.get_mut(&hash)
        && bucket.remove(id)
    {
        seen.remove(&hash);
    }
}

fn resolved_metadata_id<M: MetadataLookup + ?Sized>(
    canonical: &M,
    mut id: MetadataId,
) -> MetadataId {
    while let Some(next) = canonical.lookup(id) {
        if next == id {
            break;
        }
        id = next;
    }
    id
}

fn remap_operand_metadata<M: MetadataLookup + ?Sized>(operand: &mut Operand, canonical: &M) {
    if let OperandKind::Metadata(id) = operand.kind() {
        operand.set_kind(OperandKind::Metadata(resolved_metadata_id(canonical, id)));
    }
}

/// Fills in operand types that were left invalid while a local value was
/// still forward-referenced.
pub(crate) fn resolve_local_operand_types(function: &mut Function, types: &TypeTable) {
    let local_types: Vec<TypeId> = (0..function.locals.len())
        .map(|local| function.local_type(local as u32))
        .collect();
    for inst in function.insts.values_mut() {
        for_each_operand_mut(&mut inst.kind, |operand| {
            if let OperandKind::Local(local) = operand.kind()
                && !types.is_valid(operand.ty)
            {
                let ty = local_types[local as usize];
                if types.is_valid(ty) {
                    operand.ty = ty;
                }
            }
        });
    }
}

fn remap_attachment_list(
    attachments: &mut [MetadataAttachment],
    mut remap: impl FnMut(MetadataId) -> MetadataId,
) {
    for attachment in attachments {
        attachment.node = remap(attachment.node);
    }
}

fn is_float_binop(op: BinOp) -> bool {
    matches!(
        op,
        BinOp::FAdd | BinOp::FSub | BinOp::FMul | BinOp::FDiv | BinOp::FRem
    )
}

fn int_flags_from_const(op: BinOp, flags: u32) -> IntFlags {
    let mut int_flags = IntFlags::default();
    if matches!(op, BinOp::UDiv | BinOp::SDiv | BinOp::LShr | BinOp::AShr) {
        int_flags.exact = flags & 1 != 0;
    } else if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Shl) {
        int_flags.nuw = flags & 1 != 0;
        int_flags.nsw = flags & 2 != 0;
    } else if op == BinOp::Or {
        int_flags.disjoint = flags & 1 != 0;
    }
    int_flags
}

/// Which types hold a scalable vector, themselves or through array elements
/// and struct fields, worked out once per type. C++ `Type::isScalableTy`
/// also counts scalable target extension types (`aarch64.svcount`,
/// `riscv.vector.tuple`); this does not, as the recursion it replaces.
///
/// Asking each field again along every path is exponential when fields
/// share a type: 30 structs, each holding the one before it twice, are 30
/// types but 2^30 paths. Input that is not yet verified can also hold a
/// named struct that reaches itself (the verifier reports it recursive):
/// the types of such a cycle reach the same types, so they get one answer,
/// from Tarjan's strongly connected components. The walk keeps its own
/// stack, as types nest without limit.
#[derive(Debug, Default)]
struct ScalableTypes {
    /// Per type: `UNSEEN`, `NO`, `YES`, or while the walk has it open, its
    /// preorder number.
    state: Vec<u32>,
    /// The open types in preorder. A component is the top of this stack,
    /// down to its first type.
    open: Vec<TypeId>,
    numbered: u32,
}

impl ScalableTypes {
    const UNSEEN: u32 = 0;
    const NO: u32 = u32::MAX;
    const YES: u32 = u32::MAX - 1;

    fn contains(&mut self, types: &TypeTable, root: TypeId) -> bool {
        if self.state.len() < types.len() {
            self.state.resize(types.len(), Self::UNSEEN);
        }
        match self.state.get(root as usize) {
            Some(&Self::UNSEEN) => {}
            Some(&state) => return state == Self::YES,
            None => return false,
        }
        let field_of = |ty: TypeId, index: usize| match types.get(ty) {
            Type::Array { elem, .. } => (index == 0).then_some(*elem),
            Type::Struct { fields, .. } => fields.get(index).copied(),
            _ => None,
        };
        // (type, next field, lowest preorder number it reaches, whether it
        // reaches a scalable vector)
        let mut frames: Vec<(TypeId, usize, u32, bool)> = Vec::new();
        self.open_type(types, root, &mut frames);
        while let Some(frame) = frames.last_mut() {
            if let Some(field) = field_of(frame.0, frame.1) {
                frame.1 += 1;
                match self.state.get(field as usize).copied() {
                    Some(Self::UNSEEN) => self.open_type(types, field, &mut frames),
                    Some(Self::YES) => frame.3 = true,
                    Some(Self::NO) | None => {}
                    Some(number) => frame.2 = frame.2.min(number),
                }
                continue;
            }
            let Some((ty, _, low, found)) = frames.pop() else {
                break;
            };
            if low == self.state[ty as usize] {
                // `ty` is the first type of its component, so the component
                // reaches nothing more: close it.
                let answer = if found { Self::YES } else { Self::NO };
                while let Some(member) = self.open.pop() {
                    self.state[member as usize] = answer;
                    if member == ty {
                        break;
                    }
                }
            }
            if let Some(parent) = frames.last_mut() {
                parent.2 = parent.2.min(low);
                parent.3 |= found;
            }
        }
        self.state[root as usize] == Self::YES
    }

    fn open_type(
        &mut self,
        types: &TypeTable,
        ty: TypeId,
        frames: &mut Vec<(TypeId, usize, u32, bool)>,
    ) {
        self.numbered += 1;
        self.state[ty as usize] = self.numbered;
        self.open.push(ty);
        let scalable = matches!(types.get(ty), Type::Vector { scalable: true, .. });
        frames.push((ty, 0, self.numbered, scalable));
    }
}

fn is_removed_const_expr(expr: &ConstExpr) -> bool {
    match expr {
        ConstExpr::Cmp { .. } | ConstExpr::Select { .. } | ConstExpr::Unary { op: 0, .. } => true,
        ConstExpr::Binary { op, .. } => !is_supported_binop(*op),
        ConstExpr::Cast { op, .. } => !is_supported_cast_op(*op),
        _ => false,
    }
}

fn is_supported_binop(op: BinOp) -> bool {
    matches!(op, BinOp::Add | BinOp::Sub | BinOp::Xor)
}

fn is_supported_cast_op(op: CastOp) -> bool {
    matches!(
        op,
        CastOp::Trunc
            | CastOp::PtrToAddr
            | CastOp::PtrToInt
            | CastOp::IntToPtr
            | CastOp::BitCast
            | CastOp::AddrSpaceCast
    )
}

pub(crate) fn for_each_const_expr_operand(expr: &ConstExpr, mut visit: impl FnMut(&Operand)) {
    match expr {
        ConstExpr::Gep(gep) => {
            visit(&gep.ptr);
            for index in &gep.indices {
                visit(&index.value);
            }
        }
        ConstExpr::Cast { value, .. }
        | ConstExpr::DsoLocalEquivalent { value }
        | ConstExpr::NoCfi { value } => visit(value),
        ConstExpr::Unary { value, .. } => visit(value),
        ConstExpr::Select {
            cond,
            true_value,
            false_value,
        } => {
            visit(cond);
            visit(true_value);
            visit(false_value);
        }
        ConstExpr::Cmp { lhs, rhs, .. } | ConstExpr::Binary { lhs, rhs, .. } => {
            visit(lhs);
            visit(rhs);
        }
        ConstExpr::InsertElement {
            vector,
            value,
            index,
        } => {
            visit(vector);
            visit(value);
            visit(index);
        }
        ConstExpr::ExtractElement { vector, index } => {
            visit(vector);
            visit(index);
        }
        ConstExpr::ShuffleVector { lhs, rhs, mask } => {
            visit(lhs);
            visit(rhs);
            visit(mask);
        }
        ConstExpr::Ptrauth { operands } => {
            for operand in operands {
                visit(operand);
            }
        }
    }
}

fn for_each_const_expr_operand_mut(expr: &mut ConstExpr, mut visit: impl FnMut(&mut Operand)) {
    match expr {
        ConstExpr::Gep(gep) => {
            visit(&mut gep.ptr);
            for index in &mut gep.indices {
                visit(&mut index.value);
            }
        }
        ConstExpr::Cast { value, .. }
        | ConstExpr::DsoLocalEquivalent { value }
        | ConstExpr::NoCfi { value } => visit(value),
        ConstExpr::Unary { value, .. } => visit(value),
        ConstExpr::Select {
            cond,
            true_value,
            false_value,
        } => {
            visit(cond);
            visit(true_value);
            visit(false_value);
        }
        ConstExpr::Cmp { lhs, rhs, .. } | ConstExpr::Binary { lhs, rhs, .. } => {
            visit(lhs);
            visit(rhs);
        }
        ConstExpr::InsertElement {
            vector,
            value,
            index,
        } => {
            visit(vector);
            visit(value);
            visit(index);
        }
        ConstExpr::ExtractElement { vector, index } => {
            visit(vector);
            visit(index);
        }
        ConstExpr::ShuffleVector { lhs, rhs, mask } => {
            visit(lhs);
            visit(rhs);
            visit(mask);
        }
        ConstExpr::Ptrauth { operands } => {
            for operand in operands {
                visit(operand);
            }
        }
    }
}

pub(crate) fn for_each_operand_mut(kind: &mut InstKind, mut visit: impl FnMut(&mut Operand)) {
    for_each_operand_mut_dyn(kind, &mut visit);
}

// One copy of the walk for every caller: inlined per closure, the match over
// every instruction kind was about 13 KiB of code at each call site.
#[inline(never)]
fn for_each_operand_mut_dyn(kind: &mut InstKind, visit: &mut dyn FnMut(&mut Operand)) {
    match kind {
        InstKind::Binary { lhs, rhs, .. } | InstKind::ICmp { lhs, rhs, .. } => {
            visit(lhs);
            visit(rhs);
        }
        InstKind::FCmp { lhs, rhs, .. } => {
            visit(lhs);
            visit(rhs);
        }
        InstKind::FNeg { value, .. } | InstKind::Cast { value, .. } => visit(value),
        InstKind::Alloca { count, .. } => {
            if let Some(count) = count {
                visit(count);
            }
        }
        InstKind::Load { ptr, .. } => visit(ptr),
        InstKind::Store { value, ptr, .. } => {
            visit(value);
            visit(ptr);
        }
        InstKind::AtomicRmw { ptr, value, .. } => {
            visit(ptr);
            visit(value);
        }
        InstKind::CmpXchg { data } => {
            visit(&mut data.ptr);
            visit(&mut data.cmp);
            visit(&mut data.new);
        }
        InstKind::Gep { ptr, indices, .. } => {
            visit(ptr);
            for index in indices {
                visit(&mut index.value);
            }
        }
        InstKind::Call { data, .. } => {
            visit(&mut data.callee);
            for arg in &mut data.args {
                visit(arg);
            }
            for bundle in &mut data.operand_bundles {
                for input in &mut bundle.inputs {
                    visit(input);
                }
            }
        }
        InstKind::Phi { incoming, .. } => {
            for (value, _) in incoming {
                visit(value);
            }
        }
        InstKind::Select {
            cond,
            on_true,
            on_false,
            ..
        } => {
            visit(cond);
            visit(on_true);
            visit(on_false);
        }
        InstKind::Ret { value } => {
            if let Some(value) = value {
                visit(value);
            }
        }
        InstKind::CondBr { cond, .. } => visit(cond),
        InstKind::Switch { value, .. } => visit(value),
        InstKind::ExtractValue { aggregate, .. } => visit(aggregate),
        InstKind::InsertValue { data } => {
            visit(&mut data.aggregate);
            visit(&mut data.value);
        }
        InstKind::ExtractElement { vector, index } => {
            visit(vector);
            visit(index);
        }
        InstKind::InsertElement {
            vector,
            value,
            index,
        } => {
            visit(vector);
            visit(value);
            visit(index);
        }
        InstKind::ShuffleVector {
            first,
            second,
            mask,
        } => {
            visit(first);
            visit(second);
            visit(mask);
        }
        InstKind::Freeze { value } => visit(value),
        InstKind::VaArg { list, .. } => visit(list),
        InstKind::IndirectBr { address, .. } => visit(address),
        InstKind::CallBr { data, .. } | InstKind::Invoke { data, .. } => {
            visit(&mut data.callee);
            for arg in &mut data.args {
                visit(arg);
            }
            for bundle in &mut data.operand_bundles {
                for input in &mut bundle.inputs {
                    visit(input);
                }
            }
        }
        InstKind::LandingPad { clauses, .. } => {
            for (_, value) in clauses {
                visit(value);
            }
        }
        InstKind::Resume { value } => visit(value),
        InstKind::CatchSwitch { data } => {
            let parent_pad = &mut data.parent_pad;
            if let Some(parent_pad) = parent_pad {
                visit(parent_pad);
            }
        }
        InstKind::CatchPad { parent_pad, args } | InstKind::CleanupPad { parent_pad, args } => {
            if let Some(parent_pad) = parent_pad {
                visit(parent_pad);
            }
            for arg in args {
                visit(arg);
            }
        }
        InstKind::CatchRet { catch_pad, .. } => visit(catch_pad),
        InstKind::CleanupRet { cleanup_pad, .. } => visit(cleanup_pad),
        InstKind::Fence { .. } | InstKind::Br { .. } | InstKind::Unreachable => {}
    }
}

pub(crate) fn for_each_operand(kind: &InstKind, mut visit: impl FnMut(&Operand)) {
    match kind {
        InstKind::Binary { lhs, rhs, .. } | InstKind::ICmp { lhs, rhs, .. } => {
            visit(lhs);
            visit(rhs);
        }
        InstKind::FCmp { lhs, rhs, .. } => {
            visit(lhs);
            visit(rhs);
        }
        InstKind::FNeg { value, .. } | InstKind::Cast { value, .. } => visit(value),
        InstKind::Alloca { count, .. } => {
            if let Some(count) = count {
                visit(count);
            }
        }
        InstKind::Load { ptr, .. } => visit(ptr),
        InstKind::Store { value, ptr, .. } => {
            visit(value);
            visit(ptr);
        }
        InstKind::AtomicRmw { ptr, value, .. } => {
            visit(ptr);
            visit(value);
        }
        InstKind::CmpXchg { data } => {
            visit(&data.ptr);
            visit(&data.cmp);
            visit(&data.new);
        }
        InstKind::Gep { ptr, indices, .. } => {
            visit(ptr);
            for index in indices {
                visit(&index.value);
            }
        }
        InstKind::Call { data, .. } => {
            visit(&data.callee);
            for arg in &data.args {
                visit(arg);
            }
            for bundle in &data.operand_bundles {
                for input in &bundle.inputs {
                    visit(input);
                }
            }
        }
        InstKind::Phi { incoming, .. } => {
            for (value, _) in incoming {
                visit(value);
            }
        }
        InstKind::Select {
            cond,
            on_true,
            on_false,
            ..
        } => {
            visit(cond);
            visit(on_true);
            visit(on_false);
        }
        InstKind::Ret { value } => {
            if let Some(value) = value {
                visit(value);
            }
        }
        InstKind::CondBr { cond, .. } => visit(cond),
        InstKind::Switch { value, .. } => visit(value),
        InstKind::ExtractValue { aggregate, .. } => visit(aggregate),
        InstKind::InsertValue { data } => {
            visit(&data.aggregate);
            visit(&data.value);
        }
        InstKind::ExtractElement { vector, index } => {
            visit(vector);
            visit(index);
        }
        InstKind::InsertElement {
            vector,
            value,
            index,
        } => {
            visit(vector);
            visit(value);
            visit(index);
        }
        InstKind::ShuffleVector {
            first,
            second,
            mask,
        } => {
            visit(first);
            visit(second);
            visit(mask);
        }
        InstKind::Freeze { value } => visit(value),
        InstKind::VaArg { list, .. } => visit(list),
        InstKind::IndirectBr { address, .. } => visit(address),
        InstKind::CallBr { data, .. } | InstKind::Invoke { data, .. } => {
            visit(&data.callee);
            for arg in &data.args {
                visit(arg);
            }
            for bundle in &data.operand_bundles {
                for input in &bundle.inputs {
                    visit(input);
                }
            }
        }
        InstKind::LandingPad { clauses, .. } => {
            for (_, value) in clauses {
                visit(value);
            }
        }
        InstKind::Resume { value } => visit(value),
        InstKind::CatchSwitch { data } => {
            let parent_pad = &data.parent_pad;
            if let Some(parent_pad) = parent_pad {
                visit(parent_pad);
            }
        }
        InstKind::CatchPad { parent_pad, args } | InstKind::CleanupPad { parent_pad, args } => {
            if let Some(parent_pad) = parent_pad {
                visit(parent_pad);
            }
            for arg in args {
                visit(arg);
            }
        }
        InstKind::CatchRet { catch_pad, .. } => visit(catch_pad),
        InstKind::CleanupRet { cleanup_pad, .. } => visit(cleanup_pad),
        InstKind::Fence { .. } | InstKind::Br { .. } | InstKind::Unreachable => {}
    }
}

fn collect_function_uses(module: &Module, targets: &FastHashSet<FuncId>) -> Vec<Vec<UseEdge>> {
    let mut uses: Vec<Vec<UseEdge>> = vec![Vec::new(); module.functions.len()];
    let mut requested: FastHashSet<(UseListTarget, Option<FuncId>)> = FastHashSet::default();
    requested.reserve(targets.len());
    requested.extend(
        targets
            .iter()
            .map(|id| (UseListTarget::Function(*id), None)),
    );
    let mut globals: Vec<GlobalId> = module
        .globals
        .iter()
        .filter(|(_, value)| value.init.is_some() && module.types.is_valid(value.ty))
        .map(|(global, _)| global)
        .collect();
    if !globals
        .windows(2)
        .all(|pair| module.global_order_of(pair[0]) <= module.global_order_of(pair[1]))
    {
        globals.sort_unstable_by_key(|global| module.global_order_of(*global));
    }
    let mut visited_constants: FastHashSet<ConstId> = FastHashSet::default();
    for global in globals {
        let value = &module.globals[global];
        let init = value.init.expect("filtered globals have initializers");
        if let ConstKind::Function(id) = module.constant(init).kind
            && targets.contains(&id)
        {
            uses[id.index()].push(UseEdge::Global(global));
        }
        let mut nested = Vec::new();
        module.collect_constant_use_edges(init, &requested, &mut visited_constants, &mut nested);
        for (key, edge) in nested {
            if let (UseListTarget::Function(id), None) = key {
                uses[id.index()].push(edge);
            }
        }
    }
    for function in module.ordered_functions() {
        let value = &module.functions[function];
        for (part, operand) in [
            (2, value.personality()),
            (0, value.prefix()),
            (1, value.prologue()),
        ] {
            if let Some(operand) = operand
                && let OperandKind::Function(id) = operand.kind()
                && targets.contains(&id)
            {
                uses[id.index()].push(UseEdge::FunctionPart { function, part });
            }
        }
        for (_, block) in value.blocks_in_order() {
            for inst in &block.insts {
                let mut operand_index = 0;
                for_each_operand(&value.insts[*inst].kind, |operand| {
                    if let OperandKind::Function(id) = operand.kind()
                        && targets.contains(&id)
                    {
                        uses[id.index()].push(UseEdge::Operand {
                            function,
                            inst: *inst,
                            operand: operand_index,
                        });
                    }
                    operand_index += 1;
                });
            }
        }
    }
    uses
}

/// Adds the default layout entries that the assembly writer always
/// prints, so textual and bitcode round trips agree with `llvm-dis`.
impl Module {
    /// The module's data layout string, if it has one.
    pub fn data_layout(&self) -> Option<&str> {
        self.data_layout.as_deref()
    }

    /// Replaces the data layout and invalidates every layout-keyed cache.
    pub fn set_data_layout(&mut self, layout: Option<String>) {
        self.alloca_addrspace = layout
            .as_deref()
            .and_then(|layout| {
                layout
                    .split('-')
                    .rev()
                    .find_map(|part| part.strip_prefix('A'))
                    .and_then(|value| value.parse().ok())
            })
            .unwrap_or(0);
        self.data_layout = layout;
        self.layout_generation = self.layout_generation.wrapping_add(1);
    }

    /// Returns the data layout's default program address space.
    pub fn program_address_space(&self) -> u32 {
        self.data_layout
            .as_deref()
            .and_then(|layout| {
                layout
                    .split('-')
                    .rev()
                    .find_map(|part| part.strip_prefix('P'))
                    .and_then(|value| value.parse().ok())
            })
            .unwrap_or(0)
    }

    /// Returns the data layout's default alloca address space.
    pub fn alloca_address_space(&self) -> u32 {
        self.alloca_addrspace
    }

    /// Returns the ABI alignment of a type from the module data layout.
    pub fn abi_alignment(&self, ty: TypeId) -> u64 {
        self.alignment_for(ty, false)
    }

    /// Returns the preferred alignment of a type from the module data layout.
    pub fn preferred_alignment(&self, ty: TypeId) -> u64 {
        self.alignment_for(ty, true)
    }

    fn layout_spec(&self, key: &str) -> Option<(u64, Option<u64>)> {
        let layout = self.data_layout.as_deref()?;
        let key = normalize_layout_key(key)?;
        let mut spec = None;
        for part in layout.split('-') {
            let Some((name, rest)) = part.split_once(':') else {
                continue;
            };
            if normalize_layout_key(name) != Some(key) {
                continue;
            }
            let mut values = rest.split(':');
            let Some(abi) = values.next().and_then(|value| value.parse::<u64>().ok()) else {
                continue;
            };
            let preferred = values
                .next()
                .and_then(|value| value.parse::<u64>().ok())
                .map(|value| value / 8);
            spec = Some((abi / 8, preferred));
        }
        spec
    }

    /// Decodes `p[addrspace]:size:abi[:preferred[:index]]` in bits.
    fn pointer_layout(&self, addrspace: u32) -> Option<(u64, u64, u64)> {
        let layout = self.data_layout.as_deref()?;
        let mut exact = None;
        let mut address_space_zero = None;
        for part in layout.split('-') {
            let Some((name, rest)) = part.split_once(':') else {
                continue;
            };
            let Some(spec_addrspace) = parse_pointer_addrspace(name) else {
                continue;
            };
            let mut values = rest.split(':');
            let Some(size) = values.next().and_then(|value| value.parse::<u64>().ok()) else {
                continue;
            };
            let Some(abi) = values.next().and_then(|value| value.parse::<u64>().ok()) else {
                continue;
            };
            if size == 0 || size > MAX_POINTER_BITS {
                continue;
            }
            let size_bits = size;
            let abi = (abi / 8).max(1);
            let preferred = values
                .next()
                .and_then(|value| value.parse::<u64>().ok())
                .map(|value| (value / 8).max(1))
                .unwrap_or(abi);
            let spec = (size_bits, abi, preferred);
            if spec_addrspace == 0 {
                address_space_zero = Some(spec);
            }
            if spec_addrspace == addrspace {
                exact = Some(spec);
            }
        }
        exact.or(address_space_zero)
    }

    fn pointer_size(&self, addrspace: u32) -> u64 {
        self.pointer_bits(addrspace).div_ceil(8)
    }

    fn pointer_bits(&self, addrspace: u32) -> u64 {
        self.pointer_layout(addrspace)
            .map(|(size_bits, _, _)| size_bits)
            .unwrap_or(64)
    }

    /// `DataLayout::getAddressSizeInBits`: the index width of the address
    /// space's pointers, or their width when the layout gives none.
    pub(crate) fn address_bits(&self, addrspace: u32) -> u64 {
        let spec = |wanted: u32| {
            let layout = self.data_layout.as_deref()?;
            layout.split('-').rev().find_map(|part| {
                let (name, rest) = part.split_once(':')?;
                (parse_pointer_addrspace(name)? == wanted).then_some(rest)
            })
        };
        let Some(spec) = spec(addrspace).or_else(|| spec(0)) else {
            return 64;
        };
        let mut fields = spec.split(':');
        let size = fields.next();
        fields
            .nth(2)
            .or(size)
            .and_then(|bits| bits.parse().ok())
            .unwrap_or(64)
    }

    fn pointer_alignment(&self, addrspace: u32, preferred: bool) -> u64 {
        self.pointer_layout(addrspace)
            .map(|(_, abi, pref)| if preferred { pref } else { abi })
            .unwrap_or(8)
    }

    fn aggregate_alignment(&self) -> (u64, u64) {
        self.layout_spec("a")
            .map(|(abi, pref)| (abi, pref.unwrap_or(abi)))
            .unwrap_or((1, 8))
    }

    /// Identifies the current data layout for the caches. It changes on every
    /// [`Module::set_data_layout`], so a lookup costs O(1) however long the
    /// layout string is.
    fn layout_fingerprint(&self) -> u64 {
        self.layout_generation
    }

    pub(crate) fn type_bit_width(&self, ty: TypeId) -> Option<u64> {
        // Scalars, nearly every query, need neither the cache nor the layout
        // fingerprint (a hash of the whole data layout string).
        match self.types.get(ty) {
            Type::Int(bits) | Type::Byte(bits) => return Some(u64::from(*bits)),
            Type::Float(kind) => return Some(u64::from(kind.bits())),
            Type::Pointer(addrspace) => return Some(self.pointer_bits(*addrspace)),
            Type::X86Mmx => return Some(64),
            _ => {}
        }
        let generation = self.types.generation();
        let layout = self.layout_fingerprint();
        if let Ok(cache) = self.bit_widths.read()
            && cache.0 == generation
            && cache.1 == layout
            && let Some(&width) = cache.2.get(&ty)
        {
            return width;
        }
        enum Frame {
            Eval(TypeId),
            Finish(TypeId),
        }
        let mut computed: FastHashMap<TypeId, Option<u64>> = FastHashMap::default();
        let mut values: Vec<Option<u64>> = Vec::new();
        let mut stack = vec![Frame::Eval(ty)];
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Eval(id) => {
                    if let Some(&width) = computed.get(&id) {
                        values.push(width);
                        continue;
                    }
                    if let Ok(cache) = self.bit_widths.read()
                        && cache.0 == generation
                        && cache.1 == layout
                        && let Some(&width) = cache.2.get(&id)
                    {
                        computed.insert(id, width);
                        values.push(width);
                        continue;
                    }
                    let width = match self.types.get(id) {
                        Type::Int(bits) | Type::Byte(bits) => Some(u64::from(*bits)),
                        Type::Float(kind) => Some(u64::from(kind.bits())),
                        Type::Pointer(addrspace) => Some(self.pointer_bits(*addrspace)),
                        Type::Array { elem, .. } | Type::Vector { elem, .. } => {
                            stack.push(Frame::Finish(id));
                            stack.push(Frame::Eval(*elem));
                            continue;
                        }
                        Type::Struct { .. } => self.type_store_size(id).checked_mul(8),
                        Type::X86Mmx => Some(64),
                        Type::Target { name, types, ints } => {
                            match self.target_layout(name, types, ints) {
                                TargetLayout::Pointer(addrspace) => {
                                    Some(self.pointer_bits(addrspace))
                                }
                                TargetLayout::Int(bits) => Some(u64::from(bits)),
                                TargetLayout::Array { elem_bits, len } => {
                                    Some(self.target_array_size(elem_bits, len).checked_mul(8)?)
                                }
                                TargetLayout::ScalableVector { elem_bits, len } => {
                                    Some(u64::from(elem_bits).checked_mul(len)?)
                                }
                                TargetLayout::Void => None,
                            }
                        }
                        _ => None,
                    };
                    computed.insert(id, width);
                    values.push(width);
                }
                Frame::Finish(id) => {
                    let elem_width = values.pop().unwrap_or(None);
                    let len = match self.types.get(id) {
                        Type::Array { len, .. } => *len,
                        Type::Vector { len, .. } => u64::from(*len),
                        _ => unreachable!("only arrays and vectors push a finish frame"),
                    };
                    let width = elem_width.and_then(|bits| bits.checked_mul(len));
                    computed.insert(id, width);
                    values.push(width);
                }
            }
        }
        let result = values.pop().unwrap_or(None);
        if let Ok(mut cache) = self.bit_widths.write() {
            if cache.0 != generation || cache.1 != layout {
                cache.0 = generation;
                cache.1 = layout;
                cache.2.clear_for_reuse();
            }
            cache.2.extend(computed);
        }
        result
    }

    /// Returns true when a type has a complete by-value layout:
    /// `Type::isSized`.
    pub fn is_sized_type(&self, ty: TypeId) -> bool {
        self.type_sizing(ty).sized
    }

    /// `Type::isScalableTy`: a scalable vector, or a type that contains one.
    pub fn is_scalable_type(&self, ty: TypeId) -> bool {
        self.type_sizing(ty).scalable
    }

    fn type_sizing(&self, ty: TypeId) -> TypeSizing {
        const FIXED: TypeSizing = TypeSizing {
            sized: true,
            scalable: false,
        };
        let is_scalar = |id: TypeId| {
            matches!(
                self.types.get(id),
                Type::Int(_) | Type::Byte(_) | Type::Float(_) | Type::Pointer(_) | Type::X86Mmx
            )
        };
        // Scalars, nearly every query, are sized without the cache's lock.
        if is_scalar(ty) {
            return FIXED;
        }
        let generation = self.types.generation();
        {
            let cache = self
                .sized_types
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if cache.0 == generation
                && let Some(&sizing) = cache.1.get(&ty)
            {
                return sizing;
            }
        }
        let mut cache = self
            .sized_types
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if cache.0 != generation {
            cache.0 = generation;
            cache.1.clear_for_reuse();
        }
        if let Some(&sizing) = cache.1.get(&ty) {
            return sizing;
        }
        // Post-order walk with an explicit stack: input depth must not grow
        // the Rust stack, and shared or recursive types must be visited once.
        let mut stack = vec![(ty, false)];
        let mut active = FastHashSet::default();
        while let Some((id, exit)) = stack.pop() {
            if cache.1.contains_key(&id) {
                continue;
            }
            if !exit {
                if !active.insert(id) {
                    cache.1.insert(id, TypeSizing::default());
                    continue;
                }
                stack.push((id, true));
                match self.types.get(id) {
                    Type::Array { elem, .. } | Type::Vector { elem, .. } => {
                        stack.push((*elem, false));
                    }
                    Type::Struct { fields, .. } if !self.types.is_opaque(id) => {
                        for field in fields.iter().rev() {
                            stack.push((*field, false));
                        }
                    }
                    _ => {}
                }
            } else {
                active.remove(&id);
                let of = |id: &TypeId| cache.1.get(id).copied().unwrap_or_default();
                let sizing = match self.types.get(id) {
                    _ if is_scalar(id) => FIXED,
                    Type::Array { elem, .. } => of(elem),
                    Type::Vector { elem, scalable, .. } => TypeSizing {
                        sized: of(elem).sized,
                        scalable: *scalable,
                    },
                    Type::Struct { fields, .. } if !self.types.is_opaque(id) => {
                        let scalable = fields.iter().any(|field| of(field).scalable);
                        // `containsHomogeneousScalableVectorTypes`: the only
                        // struct with a scalable element that has a size.
                        let one_scalable_vector = fields.first().is_some_and(|first| {
                            matches!(self.types.get(*first), Type::Vector { scalable: true, .. })
                                && fields.iter().all(|field| field == first)
                        });
                        TypeSizing {
                            sized: one_scalable_vector
                                || !scalable && fields.iter().all(|field| of(field).sized),
                            scalable,
                        }
                    }
                    Type::Target { name, types, ints } => {
                        let layout = self.target_layout(name, types, ints);
                        TypeSizing {
                            sized: !matches!(layout, TargetLayout::Void),
                            scalable: matches!(layout, TargetLayout::ScalableVector { .. }),
                        }
                    }
                    _ => TypeSizing::default(),
                };
                cache.1.insert(id, sizing);
            }
        }
        cache.1.get(&ty).copied().unwrap_or_default()
    }

    /// Returns the allocation size of a type in bytes.
    pub fn type_alloc_size(&self, ty: TypeId) -> u64 {
        let mut cache = LayoutCache::default();
        self.type_alloc_size_cached(ty, &mut cache)
    }

    /// The allocation size of a type. Only a type whose elements are not in
    /// `cache` yet is measured recursively.
    pub(crate) fn type_alloc_size_cached(&self, ty: TypeId, cache: &mut LayoutCache) -> u64 {
        match self.types.get(ty) {
            Type::Array { elem, len } => {
                if let Some(size) = cache.alloc_size.get(&ty) {
                    return *size;
                }
                let size = self.type_alloc_size_cached(*elem, cache).wrapping_mul(*len);
                cache.alloc_size.insert(ty, size);
                size
            }
            Type::Struct { packed, .. } => {
                let size = self.struct_size_cached(ty, cache);
                if *packed {
                    size
                } else {
                    align_to(size, self.alignment_for_cached(ty, false, cache))
                }
            }
            _ => {
                let store = self.type_store_size_cached(ty, cache);
                align_to(store, self.alignment_for_cached(ty, false, cache))
            }
        }
    }

    /// `StructLayout::getSizeInBytes`.
    fn struct_size_cached(&self, ty: TypeId, cache: &mut LayoutCache) -> u64 {
        if let Some(size) = cache.struct_size.get(&ty) {
            return *size;
        }
        let Type::Struct { fields, packed, .. } = self.types.get(ty) else {
            return 0;
        };
        // A recursive struct (invalid IR, rejected by the verifier) must not
        // recurse without end: while its fields are measured, it measures as
        // zero.
        cache.struct_size.insert(ty, 0);
        let mut offset = 0u64;
        let mut align = 1u64;
        for field in fields {
            if !*packed {
                let field_align = self.alignment_for_cached(*field, false, cache);
                align = align.max(field_align);
                offset = align_to(offset, field_align);
            }
            offset = offset.wrapping_add(self.type_alloc_size_cached(*field, cache));
        }
        let size = align_to(offset, align);
        cache.struct_size.insert(ty, size);
        size
    }

    /// Returns the store size of a type in bytes.
    pub fn type_store_size(&self, ty: TypeId) -> u64 {
        let mut cache = LayoutCache::default();
        self.type_store_size_cached(ty, &mut cache)
    }

    fn type_store_size_cached(&self, ty: TypeId, cache: &mut LayoutCache) -> u64 {
        match self.types.get(ty) {
            Type::Int(bits) | Type::Byte(bits) => u64::from(*bits).div_ceil(8),
            Type::Float(kind) => u64::from(kind.bits()).div_ceil(8),
            Type::Pointer(addrspace) => self.pointer_size(*addrspace),
            Type::Array { .. } => size_through_bits(self.type_alloc_size_cached(ty, cache)),
            Type::Vector { .. } => self.type_bit_width(ty).map_or(0, |bits| bits.div_ceil(8)),
            Type::Target { name, types, ints } => match self.target_layout(name, types, ints) {
                TargetLayout::Pointer(addrspace) => self.pointer_size(addrspace),
                TargetLayout::Int(bits) => u64::from(bits).div_ceil(8),
                TargetLayout::Array { elem_bits, len } => self.target_array_size(elem_bits, len),
                TargetLayout::ScalableVector { elem_bits, len } => {
                    u64::from(elem_bits).saturating_mul(len).div_ceil(8)
                }
                TargetLayout::Void => 0,
            },
            Type::Struct { .. } => size_through_bits(self.struct_size_cached(ty, cache)),
            Type::X86Mmx => 8,
            _ => 0,
        }
    }

    fn integer_alignment(&self, bits: u32, preferred: bool) -> u64 {
        const DEFAULTS: [(u32, u64, u64); 5] =
            [(1, 1, 1), (8, 1, 1), (16, 2, 2), (32, 4, 4), (64, 4, 8)];
        let mut best: Option<(u32, u64, u64)> = None;
        let mut largest = DEFAULTS[4];
        let mut consider = |width: u32, abi: u64, pref: u64| {
            if width >= largest.0 {
                largest = (width, abi, pref);
            }
            if width >= bits && best.is_none_or(|(best_width, _, _)| width <= best_width) {
                best = Some((width, abi, pref));
            }
        };
        for &(width, abi, pref) in &DEFAULTS {
            consider(width, abi, pref);
        }
        let mut exact = None;
        if let Some(layout) = self.data_layout.as_deref() {
            for part in layout.split('-') {
                let Some(rest) = part.strip_prefix('i') else {
                    continue;
                };
                let Some((width, rest)) = rest.split_once(':') else {
                    continue;
                };
                let Ok(width) = width.parse::<u32>() else {
                    continue;
                };
                let mut values = rest.split(':');
                let Some(abi) = values.next().and_then(|value| value.parse::<u64>().ok()) else {
                    continue;
                };
                let pref = values.next().and_then(|value| value.parse::<u64>().ok());
                if width == bits {
                    exact = Some((abi / 8, pref.map(|value| value / 8)));
                }
                let pref = pref.unwrap_or(abi);
                consider(width, (abi / 8).max(1), (pref / 8).max(1));
            }
        }
        if let Some((abi, pref)) = exact {
            return if preferred { pref.unwrap_or(abi) } else { abi };
        }
        let (_, abi, pref) = best.unwrap_or(largest);
        if preferred { pref } else { abi }
    }

    fn alignment_for(&self, ty: TypeId, preferred: bool) -> u64 {
        if !matches!(self.types.get(ty), Type::Array { .. } | Type::Struct { .. }) {
            return self.scalar_alignment(ty, preferred).unwrap_or(1);
        }
        let mut cache = LayoutCache::default();
        self.alignment_for_cached(ty, preferred, &mut cache)
    }

    fn scalar_alignment(&self, ty: TypeId, preferred: bool) -> Option<u64> {
        Some(match self.types.get(ty) {
            Type::Int(bits) | Type::Byte(bits) => self.integer_alignment(*bits, preferred),
            Type::Float(kind) => {
                let fallback = || {
                    let bytes = u64::from(kind.bits()).div_ceil(8);
                    bytes.next_power_of_two().max(1)
                };
                if self.data_layout.is_none() {
                    return Some(fallback());
                }
                let key = format!("f{}", kind.bits());
                self.layout_spec(&key)
                    .map(|(abi, pref)| if preferred { pref.unwrap_or(abi) } else { abi })
                    .unwrap_or_else(fallback)
            }
            Type::Pointer(addrspace) => self.pointer_alignment(*addrspace, preferred),
            Type::Vector { elem, .. } => {
                let bits = self.type_bit_width(ty).unwrap_or(0);
                self.vector_alignment(bits, preferred, || self.alignment_for(*elem, preferred))
            }
            Type::Target { name, types, ints } => match self.target_layout(name, types, ints) {
                TargetLayout::Pointer(addrspace) => self.pointer_alignment(addrspace, preferred),
                TargetLayout::Int(bits) => self.integer_alignment(bits, preferred),
                TargetLayout::Array { elem_bits, .. } => {
                    self.integer_alignment(elem_bits, preferred)
                }
                TargetLayout::ScalableVector { elem_bits, len } => {
                    self.vector_alignment(u64::from(elem_bits) * len, preferred, || {
                        self.integer_alignment(elem_bits, preferred)
                    })
                }
                TargetLayout::Void => 1,
            },
            _ => return None,
        })
    }

    fn alignment_for_cached(&self, ty: TypeId, preferred: bool, cache: &mut LayoutCache) -> u64 {
        if let Some(align) = cache.alignment(ty, preferred) {
            return align;
        }
        let align = match self.types.get(ty) {
            Type::Array { elem, .. } => self.alignment_for_cached(*elem, preferred, cache),
            Type::Struct { fields, packed, .. } => {
                if *packed && !preferred {
                    1
                } else {
                    // As in `struct_size_cached`: a recursive struct
                    // aligns to 1 while its fields are measured.
                    cache.set_alignment(ty, preferred, 1);
                    let layout = if *packed {
                        1
                    } else {
                        fields
                            .iter()
                            .map(|field| self.alignment_for_cached(*field, false, cache))
                            .max()
                            .unwrap_or(1)
                    };
                    let (abi, pref) = self.aggregate_alignment();
                    (if preferred { pref } else { abi }).max(layout)
                }
            }
            _ => self.scalar_alignment(ty, preferred).unwrap_or(1),
        };
        cache.set_alignment(ty, preferred, align);
        align
    }

    fn target_layout(&self, name: &str, types: &[TypeId], ints: &[u32]) -> TargetLayout {
        match name {
            "spirv.Image" | "spirv.SignedImage" => TargetLayout::Pointer(0),
            "spirv.IntegralConstant" | "spirv.Literal" => TargetLayout::Void,
            "spirv.Type" => {
                let size = ints.get(1).copied().unwrap_or(0);
                let alignment = ints.get(2).copied().unwrap_or(0);
                if size > 0 && alignment > 0 {
                    TargetLayout::Array {
                        elem_bits: alignment,
                        len: u64::from(size) * 8 / u64::from(alignment),
                    }
                } else {
                    TargetLayout::Int(32)
                }
            }
            "spirv.Padding" | "dx.Padding" => TargetLayout::Array {
                elem_bits: 8,
                len: u64::from(ints.first().copied().unwrap_or(0)),
            },
            "amdgpu.stridemark" => TargetLayout::Void,
            _ if name.starts_with("spirv.") => TargetLayout::Pointer(0),
            "llvm.test.vectorelement" => TargetLayout::Int(32),
            _ if name.starts_with("dx.") => TargetLayout::Pointer(0),
            "wasm.funcref" | "wasm.externref" => TargetLayout::Pointer(0),
            "aarch64.svcount" => TargetLayout::ScalableVector {
                elem_bits: 1,
                len: 16,
            },
            "riscv.vector.tuple" => {
                let min_len = types
                    .first()
                    .and_then(|ty| match self.types.get(*ty) {
                        Type::Vector {
                            len,
                            scalable: true,
                            ..
                        } => Some(u64::from(*len)),
                        _ => None,
                    })
                    .unwrap_or(1);
                TargetLayout::ScalableVector {
                    elem_bits: 8,
                    len: min_len.max(8) * u64::from(ints.first().copied().unwrap_or(1)),
                }
            }
            "amdgcn.named.barrier" => TargetLayout::Int(8),
            _ => TargetLayout::Void,
        }
    }

    fn target_array_size(&self, elem_bits: u32, len: u64) -> u64 {
        let elem_size = u64::from(elem_bits).div_ceil(8);
        let align = self.integer_alignment(elem_bits, false).max(1);
        elem_size
            .div_ceil(align)
            .saturating_mul(align)
            .saturating_mul(len)
    }

    fn vector_alignment<F>(&self, bits: u64, preferred: bool, element_alignment: F) -> u64
    where
        F: FnOnce() -> u64,
    {
        if let Some((abi, pref)) = self.layout_spec(&format!("v{bits}")) {
            return if preferred { pref.unwrap_or(abi) } else { abi };
        }
        if self
            .data_layout
            .as_deref()
            .is_some_and(|layout| layout.split('-').any(|part| part == "ve"))
        {
            return element_alignment();
        }
        bits.div_ceil(8).next_power_of_two().max(1)
    }
}

const MAX_POINTER_BITS: u64 = (1 << 24) - 1;

/// `DataLayout::parse`, for its errors and their messages: the parser and
/// the bitcode reader reject what it rejects, and the layout itself is read
/// where it is used.
pub fn validate_data_layout(layout: &str) -> core::result::Result<(), String> {
    if layout.is_empty() {
        return Ok(());
    }
    let mut names = FastHashSet::default();
    for spec in layout.split('-') {
        if spec.is_empty() {
            return Err("empty specification is not allowed".to_string());
        }
        validate_layout_spec(spec, &mut names)?;
    }
    Ok(())
}

fn layout_format_error(format: &str) -> String {
    format!("malformed specification, must be of the form \"{format}\"")
}

/// `to_integer(Str, Value, 10)` into an `unsigned`: decimal digits only.
fn layout_integer(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

const LAYOUT_24_BITS: u32 = (1 << 24) - 1;

/// DataLayout.cpp's parseAddrSpace.
fn layout_addrspace(text: &str) -> core::result::Result<u32, String> {
    if text.is_empty() {
        return Err("address space component cannot be empty".to_string());
    }
    match layout_integer(text) {
        Some(value) if value <= LAYOUT_24_BITS => Ok(value),
        _ => Err("address space must be a 24-bit integer".to_string()),
    }
}

/// DataLayout.cpp's parseAddrSpaceAndName: `<number>`, `(<name>)` or
/// `<number>(<name>)`.
fn layout_addrspace_and_name(text: &str) -> core::result::Result<(u32, &str), String> {
    if text.is_empty() {
        return Err("address space component cannot be empty".to_string());
    }
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let mut addrspace = 0;
    if digits > 0 {
        match text[..digits].parse::<u32>() {
            Ok(value) if value <= LAYOUT_24_BITS => addrspace = value,
            _ => return Err("address space must be a 24-bit integer".to_string()),
        }
    }
    let rest = &text[digits..];
    if rest.is_empty() {
        return Ok((addrspace, ""));
    }
    if !rest.starts_with('(') {
        return Err("address space must be a 24-bit integer".to_string());
    }
    if !rest.ends_with(')') || rest.len() == 2 {
        return Err("Expected `( address space name )`".to_string());
    }
    let name = &rest[1..rest.len() - 1];
    if matches!(name, "P" | "G" | "A") {
        return Err("Cannot use predefined address space names P/G/A in data layout".to_string());
    }
    Ok((addrspace, name))
}

/// DataLayout.cpp's parseSize.
fn layout_size(text: &str, name: &str) -> core::result::Result<u32, String> {
    if text.is_empty() {
        return Err(format!("{name} component cannot be empty"));
    }
    match layout_integer(text) {
        Some(value) if value != 0 && value <= LAYOUT_24_BITS => Ok(value),
        _ => Err(format!("{name} must be a non-zero 24-bit integer")),
    }
}

/// DataLayout.cpp's parseAlignment: the alignment in bytes.
fn layout_alignment(text: &str, name: &str, allow_zero: bool) -> core::result::Result<u32, String> {
    if text.is_empty() {
        return Err(format!("{name} alignment component cannot be empty"));
    }
    let value = match layout_integer(text) {
        Some(value) if value <= u32::from(u16::MAX) => value,
        _ => return Err(format!("{name} alignment must be a 16-bit integer")),
    };
    if value == 0 {
        return if allow_zero {
            Ok(1)
        } else {
            Err(format!("{name} alignment must be non-zero"))
        };
    }
    if value % 8 != 0 || !(value / 8).is_power_of_two() {
        return Err(format!(
            "{name} alignment must be a power of two times the byte width"
        ));
    }
    Ok(value / 8)
}

/// The optional preferred alignment of a spec, at least its ABI alignment.
fn layout_preferred(component: Option<&str>, abi: u32) -> core::result::Result<(), String> {
    let preferred = match component {
        Some(text) => layout_alignment(text, "preferred", false)?,
        None => abi,
    };
    if preferred < abi {
        return Err("preferred alignment cannot be less than the ABI alignment".to_string());
    }
    Ok(())
}

/// DataLayout::parseSpecification.
fn validate_layout_spec<'a>(
    spec: &'a str,
    names: &mut FastHashSet<&'a str>,
) -> core::result::Result<(), String> {
    if let Some(rest) = spec.strip_prefix("ni") {
        let Some(rest) = rest.strip_prefix(':') else {
            return Err(layout_format_error(
                "ni:<address space>[:<address space>]...",
            ));
        };
        for text in rest.split(':') {
            if layout_addrspace(text)? == 0 {
                return Err("address space 0 cannot be non-integral".to_string());
            }
        }
        return Ok(());
    }
    if spec == "ve" {
        return Ok(());
    }
    let Some(specifier) = spec.chars().next() else {
        return Err("empty specification is not allowed".to_string());
    };
    let rest = &spec[specifier.len_utf8()..];
    match specifier {
        'i' | 'f' | 'v' => {
            // [ifv]<size>:<abi>[:<pref>]
            let components: Vec<&str> = rest.split(':').collect();
            if !(2..=3).contains(&components.len()) {
                return Err(layout_format_error(&format!(
                    "{specifier}<size>:<abi>[:<pref>]"
                )));
            }
            let bits = layout_size(components[0], "size")?;
            let abi = layout_alignment(components[1], "ABI", false)?;
            if specifier == 'i' && bits == 8 && abi != 1 {
                return Err("i8 must be 8-bit aligned".to_string());
            }
            layout_preferred(components.get(2).copied(), abi)
        }
        'a' => {
            // a<size>:<abi>[:<pref>], where a size must be zero.
            let components: Vec<&str> = rest.split(':').collect();
            if !(2..=3).contains(&components.len()) {
                return Err(layout_format_error("a:<abi>[:<pref>]"));
            }
            if !components[0].is_empty() && layout_integer(components[0]) != Some(0) {
                return Err("size must be zero".to_string());
            }
            let abi = layout_alignment(components[1], "ABI", true)?;
            layout_preferred(components.get(2).copied(), abi)
        }
        'p' => validate_pointer_spec(rest, names),
        's' => Ok(()),
        'e' | 'E' => {
            if rest.is_empty() {
                Ok(())
            } else {
                Err("malformed specification, must be just 'e' or 'E'".to_string())
            }
        }
        'n' => {
            for text in rest.split(':') {
                layout_size(text, "size")?;
            }
            Ok(())
        }
        'S' => {
            if rest.is_empty() {
                return Err(layout_format_error("S<size>"));
            }
            layout_alignment(rest, "stack natural", false).map(drop)
        }
        'F' => {
            let Some(kind) = rest.chars().next() else {
                return Err(layout_format_error("F<type><abi>"));
            };
            if kind != 'i' && kind != 'n' {
                return Err(format!("unknown function pointer alignment type '{kind}'"));
            }
            layout_alignment(&rest[kind.len_utf8()..], "ABI", false).map(drop)
        }
        'P' | 'A' | 'G' => {
            if rest.is_empty() {
                return Err(layout_format_error(&format!("{specifier}<address space>")));
            }
            layout_addrspace(rest).map(drop)
        }
        'm' => {
            let Some(mode) = rest.strip_prefix(':').filter(|mode| !mode.is_empty()) else {
                return Err(layout_format_error("m:<mangling>"));
            };
            if matches!(mode, "e" | "l" | "o" | "m" | "w" | "x" | "a") {
                Ok(())
            } else {
                Err("unknown mangling mode".to_string())
            }
        }
        other => Err(format!("unknown specifier '{other}'")),
    }
}

/// DataLayout::parsePointerSpec: p[<flags>][<n>][(<name>)]:<size>:<abi>[:<pref>[:<idx>]].
fn validate_pointer_spec<'a>(
    rest: &'a str,
    names: &mut FastHashSet<&'a str>,
) -> core::result::Result<(), String> {
    let components: Vec<&str> = rest.split(':').collect();
    if !(3..=5).contains(&components.len()) {
        return Err(layout_format_error("p[<n>]:<size>:<abi>[:<pref>[:<idx>]]"));
    }
    let mut external = false;
    let mut unstable = false;
    let mut null_flag = false;
    let mut addrspace_text = components[0];
    while let Some(flag) = addrspace_text.chars().next() {
        match flag {
            'e' => external = true,
            'u' => unstable = true,
            'z' | 'o' => {
                if null_flag {
                    return Err("only one of 'z' or 'o' may be specified".to_string());
                }
                null_flag = true;
            }
            flag if flag.is_ascii_alphabetic() => {
                return Err(format!(
                    "'{flag}' is not a valid pointer specification flag"
                ));
            }
            _ => break,
        }
        addrspace_text = &addrspace_text[1..];
    }
    let (addrspace, name) = if addrspace_text.is_empty() {
        (0, "")
    } else {
        layout_addrspace_and_name(addrspace_text)?
    };
    if addrspace == 0 && (external || unstable) {
        return Err("address space 0 cannot be unstable or have external state".to_string());
    }
    if !name.is_empty() && !names.insert(name) {
        return Err(format!("address space name `{name}` already used"));
    }
    let bits = layout_size(components[1], "pointer size")?;
    let abi = layout_alignment(components[2], "ABI", false)?;
    layout_preferred(components.get(3).copied(), abi)?;
    let index_bits = match components.get(4) {
        Some(text) => layout_size(text, "index size")?,
        None => bits,
    };
    if index_bits > bits {
        return Err("index size cannot be larger than the pointer size".to_string());
    }
    Ok(())
}

fn normalize_layout_key(name: &str) -> Option<(u8, u32)> {
    let (specifier, rest) = name.split_at_checked(1)?;
    let specifier = *specifier.as_bytes().first()?;
    match specifier {
        b'a' => {
            if rest.is_empty() || rest.parse::<u32>().ok() == Some(0) {
                Some((b'a', 0))
            } else {
                None
            }
        }
        b'i' | b'f' | b'v' => Some((specifier, rest.parse::<u32>().ok()?)),
        _ => None,
    }
}

/// The address space of a pointer specification's first component, `None`
/// for any other specification: `p[<flags>][<number>][(<name>)]`, as
/// [`validate_pointer_spec`] checks it.
fn parse_pointer_addrspace(name: &str) -> Option<u32> {
    let rest = name.strip_prefix('p')?;
    // Almost every one is `p` or `p<number>`, and each pointer type asks.
    if rest.is_empty() {
        return Some(0);
    }
    if let Some(addrspace) = layout_integer(rest) {
        return Some(addrspace);
    }
    let rest = rest.trim_start_matches(['e', 'u', 'z', 'o']);
    if rest.is_empty() {
        return Some(0);
    }
    layout_addrspace_and_name(rest)
        .ok()
        .map(|(addrspace, _)| addrspace)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetLayout {
    Void,
    Pointer(u32),
    Int(u32),
    Array { elem_bits: u32, len: u64 },
    ScalableVector { elem_bits: u32, len: u64 },
}

/// `Type::isSized` and `Type::isScalableTy`.
#[derive(Clone, Copy, Debug, Default)]
struct TypeSizing {
    sized: bool,
    scalable: bool,
}

/// `alignTo`: sizes wrap at 2^64 in C++.
fn align_to(size: u64, align: u64) -> u64 {
    match size % align.max(1) {
        0 => size,
        over => size.wrapping_add(align - over),
    }
}

/// `DataLayout::getTypeStoreSize` measures arrays and structs in bits, so
/// that size wraps at 2^61 bytes. `getTypeAllocSize` counts bytes.
fn size_through_bits(bytes: u64) -> u64 {
    bytes & (u64::MAX >> 3)
}

/// Sizes and alignments of the types measured so far.
#[derive(Default)]
pub(crate) struct LayoutCache {
    abi_alignment: FastHashMap<TypeId, u64>,
    preferred_alignment: FastHashMap<TypeId, u64>,
    alloc_size: FastHashMap<TypeId, u64>,
    struct_size: FastHashMap<TypeId, u64>,
}

impl LayoutCache {
    fn alignment(&self, ty: TypeId, preferred: bool) -> Option<u64> {
        if preferred {
            self.preferred_alignment.get(&ty).copied()
        } else {
            self.abi_alignment.get(&ty).copied()
        }
    }

    fn set_alignment(&mut self, ty: TypeId, preferred: bool, align: u64) {
        if preferred {
            self.preferred_alignment.insert(ty, align);
        } else {
            self.abi_alignment.insert(ty, align);
        }
    }
}

pub fn canonicalize_data_layout(layout: &str, triple: Option<&str>) -> String {
    let mut parts: Vec<String> = layout.split('-').map(str::to_string).collect();
    let triple = triple.unwrap_or("");
    let is_x86 = matches!(
        triple.split('-').next().unwrap_or(""),
        "i386" | "i486" | "i586" | "i686" | "x86_64" | "amd64"
    ) || triple.starts_with("x86_64");
    let is_aarch64 = matches!(
        triple.split('-').next().unwrap_or(""),
        "aarch64" | "arm64" | "aarch64_be" | "arm64_be"
    );
    if is_aarch64 && !layout.is_empty() && !layout.contains("-Fn32") {
        parts.push("Fn32".to_string());
    }
    if is_x86 || is_aarch64 {
        const ADDR_SPACES: &str = "p270:32:32-p271:32:32-p272:64:64";
        let has_addr_spaces = layout.contains(ADDR_SPACES);
        let shaped = parts.len() >= 2
            && matches!(parts[0].as_str(), "e" | "E")
            && parts[1].len() == 3
            && parts[1].starts_with("m:");
        if !has_addr_spaces && shaped {
            let mut index = 2;
            if parts.get(index).is_some_and(|part| part == "p:32:32") {
                index += 1;
            }
            for spec in ["p270:32:32", "p271:32:32", "p272:64:64"] {
                parts.insert(index, spec.to_string());
                index += 1;
            }
        }
    }
    let arch = triple.split('-').next().unwrap_or("");
    if matches!(arch, "i386" | "i486" | "i586" | "i686") && triple.contains("windows-msvc") {
        for part in &mut parts {
            if part == "f80:32" {
                *part = "f80:128".to_string();
            }
        }
    }
    let mut seen_other = false;
    let i128_shape = parts.first().is_some_and(|part| part == "e")
        && parts.iter().skip(1).all(|part| {
            let group = part.starts_with('m') || part.starts_with('p') || part.starts_with('i');
            if group && seen_other {
                return false;
            }
            if !group {
                seen_other = true;
            }
            true
        });
    if is_x86
        && i128_shape
        && !triple.contains("-iamcu")
        && !parts.iter().any(|part| part.starts_with("i128:"))
    {
        let index = parts
            .iter()
            .position(|part| {
                part.starts_with('f')
                    || part.starts_with('v')
                    || part.starts_with('a')
                    || part.starts_with('s')
                    || part.starts_with('n')
                    || part.starts_with('S')
            })
            .unwrap_or(parts.len());
        parts.insert(index, "i128:128".to_string());
    }
    parts.join("-")
}

fn retarget_operand_type(types: &TypeTable, operand: &mut Operand, expected: TypeId) -> Result<()> {
    if !types.is_valid(operand.ty) {
        operand.ty = expected;
        return Ok(());
    }
    let (Type::Pointer(actual), Type::Pointer(wanted)) =
        (types.get(operand.ty), types.get(expected))
    else {
        return Ok(());
    };
    if actual != wanted {
        return Err(Error::parse(format!(
            "forward reference uses pointer address space {actual}, but the declaration uses {wanted}"
        )));
    }
    Ok(())
}

pub(crate) fn operand_const_id(operand: Operand) -> Option<ConstId> {
    match operand.kind() {
        OperandKind::Const(id) => Some(id),
        _ => None,
    }
}

/// What a bitcast sees in a type's scalar.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BitcastScalar {
    Int(u32),
    Byte(u32),
    Float(FloatKind),
    Pointer,
    Other,
}

fn int_mask(bits: u32) -> u128 {
    if bits >= 128 {
        u128::MAX
    } else {
        (1u128 << bits) - 1
    }
}

fn sign_extend(value: u128, bits: u32) -> i128 {
    if bits == 0 {
        return 0;
    }
    if bits >= 128 {
        return value as i128;
    }
    let shift = 128 - bits;
    ((value << shift) as i128) >> shift
}

fn is_zero_aggregate(module: &Module, id: ConstId) -> bool {
    match &module.constant(id).kind {
        ConstKind::ZeroInitializer => true,
        ConstKind::Aggregate(elements) => elements
            .iter()
            .all(|elem| matches!(module.constant(*elem).kind, ConstKind::Int(0))),
        _ => false,
    }
}

/// Rewrites legacy `llvm.dbg.*` intrinsics into `#dbg_*` records.
/// Old bitcode omits the implicit C++ personality on functions with landing pads.
pub fn upgrade_landingpad_personality(module: &mut Module) {
    let symbol = module.intern("__gxx_personality_v0");
    let Some(personality) = module.function_named(symbol) else {
        return;
    };
    let ty = module.types.pointer();
    let functions: Vec<FuncId> = module.functions.iter().map(|(id, _)| id).collect();
    for id in functions {
        let function = &module.functions[id];
        if function.personality().is_some() || function.is_declaration {
            continue;
        }
        if !function
            .insts
            .iter()
            .any(|(_, inst)| matches!(inst.kind, InstKind::LandingPad { .. }))
        {
            continue;
        }
        module.functions[id].set_personality(Some(Operand::function(ty, personality)));
    }
}

fn is_upgradeable_debug_intrinsic(name: &str) -> bool {
    matches!(
        name.strip_prefix("llvm.dbg."),
        Some("declare" | "value" | "addr" | "label" | "assign")
    )
}

pub fn upgrade_debug_intrinsics(module: &mut Module) {
    use crate::debug::{DebugRecord, DebugRecordKind};

    fn metadata_arg(args: &[Operand], index: usize) -> Option<MetadataId> {
        match args.get(index).map(|operand| operand.kind()) {
            Some(OperandKind::Metadata(id)) => Some(id),
            _ => None,
        }
    }

    fn deref_expression(module: &mut Module, id: MetadataId) -> Option<MetadataId> {
        let mut elements = match module.metadata(id) {
            Metadata::Debug(node) => match &node.kind {
                DebugKind::Expression { elements } => elements.clone(),
                _ => return None,
            },
            _ => return None,
        };
        crate::parser::append_deref_expression(&mut elements);
        let id = module.add_metadata(Metadata::Debug(Box::new(DebugNode {
            distinct: false,
            kind: DebugKind::Expression { elements },
        })));
        module.metadata_nodes.push(id);
        Some(id)
    }

    fn poison_constant_expr(module: &mut Module, id: MetadataId) -> MetadataId {
        let (ty, is_expr) = match module.metadata(id) {
            Metadata::Value { ty, value } => (
                *ty,
                matches!(module.constant(*value).kind, ConstKind::Expr(_)),
            ),
            _ => return id,
        };
        if !is_expr {
            return id;
        }
        let value = module.const_poison(ty);
        module.add_metadata(Metadata::Value { ty, value })
    }

    fn is_single_deref(module: &Module, id: MetadataId) -> bool {
        matches!(
            module.metadata(id),
            Metadata::Debug(node)
                if matches!(&node.kind, DebugKind::Expression { elements } if elements == &[0x6])
        )
    }

    fn strip_leading_deref(module: &mut Module, id: MetadataId) -> MetadataId {
        let mut elements = match module.metadata(id) {
            Metadata::Debug(node) => match &node.kind {
                DebugKind::Expression { elements } => elements.clone(),
                _ => return id,
            },
            _ => return id,
        };
        if elements.first() != Some(&0x6) {
            return id;
        }
        elements.remove(0);
        let id = module.add_metadata(Metadata::Debug(Box::new(DebugNode {
            distinct: false,
            kind: DebugKind::Expression { elements },
        })));
        module.metadata_nodes.push(id);
        id
    }

    fn record_for(
        module: &mut Module,
        kind: &InstKind,
        debug_loc: MetadataId,
        deref_cache: &mut FastHashMap<MetadataId, MetadataId>,
    ) -> Option<DebugRecord> {
        let InstKind::Call { data, .. } = kind else {
            return None;
        };
        let OperandKind::Function(callee) = data.callee.kind() else {
            return None;
        };
        let suffix = module.functions.try_get(callee)?.name;
        let suffix = module.name(suffix).strip_prefix("llvm.dbg.")?.to_owned();
        let mut record = DebugRecord::new(DebugRecordKind::Value);
        record.debug_loc = Some(debug_loc);
        match suffix.as_str() {
            "declare" | "value" => {
                record.kind = if suffix == "declare" {
                    DebugRecordKind::Declare
                } else {
                    DebugRecordKind::Value
                };
                let mut variable_index = 1;
                let mut expression_index = 2;
                if suffix == "value" && data.args.len() == 4 {
                    let zero_offset = matches!(
                        data.args.get(1).map(|operand| operand.kind()),
                        Some(OperandKind::Const(id))
                            if matches!(module.constant(id).kind, ConstKind::Int(0))
                    );
                    if !zero_offset {
                        return None;
                    }
                    variable_index = 2;
                    expression_index = 3;
                }
                record.location = metadata_arg(&data.args, 0);
                record.variable = metadata_arg(&data.args, variable_index);
                record.expression = metadata_arg(&data.args, expression_index);
                if suffix == "value"
                    && let Some(location) = record.location
                {
                    record.location = Some(poison_constant_expr(module, location));
                }
                if record.location.is_none()
                    || record.variable.is_none()
                    || record.expression.is_none()
                {
                    return None;
                }
            }
            "addr" => {
                record.location = metadata_arg(&data.args, 0);
                record.variable = metadata_arg(&data.args, 1);
                let expression = metadata_arg(&data.args, 2)?;
                record.expression = Some(if let Some(&cached) = deref_cache.get(&expression) {
                    cached
                } else {
                    let id = deref_expression(module, expression)?;
                    deref_cache.insert(expression, id);
                    id
                });
            }
            "label" => {
                record.kind = DebugRecordKind::Label;
                record.label = metadata_arg(&data.args, 0);
                record.label?;
            }
            "assign" => {
                record.kind = DebugRecordKind::Assign;
                record.location = metadata_arg(&data.args, 0);
                record.variable = metadata_arg(&data.args, 1);
                record.expression = metadata_arg(&data.args, 2);
                record.assign_id = metadata_arg(&data.args, 3);
                record.address = metadata_arg(&data.args, 4);
                record.address_expression = metadata_arg(&data.args, 5);
            }
            _ => return None,
        }
        Some(record)
    }

    // Only calls to a declared debug intrinsic change. Without one, the walk
    // below would copy every instruction for nothing: 3.6% of llvm-dis on
    // the bench corpus.
    if !module
        .functions
        .iter()
        .any(|(_, function)| is_upgradeable_debug_intrinsic(module.name(function.name)))
    {
        return;
    }
    let function_ids: Vec<_> = module.functions.iter().map(|(id, _)| id).collect();
    // Many `llvm.dbg.addr` calls can share one wide `DIExpression`.
    let mut deref_cache: FastHashMap<MetadataId, MetadataId> = FastHashMap::default();
    for function_id in function_ids {
        let block_ids: Vec<_> = module.functions[function_id]
            .blocks
            .iter()
            .map(|(id, _)| id)
            .collect();
        for block_id in block_ids {
            let inst_ids = module.functions[function_id].blocks[block_id].insts.clone();
            let mut carry = Vec::new();
            let mut removed = Vec::new();
            for inst_id in inst_ids {
                let (kind, debug_loc) = {
                    let function = &module.functions[function_id];
                    (
                        function.insts[inst_id].kind.clone(),
                        function.inst_metadata.debug_loc(inst_id),
                    )
                };
                let is_debug = matches!(
                    &kind,
                    InstKind::Call { data, .. }
                        if matches!(data.callee.kind(), OperandKind::Function(callee)
                            if is_upgradeable_debug_intrinsic(
                                module.name(module.functions[callee].name)
                            ))
                );
                if is_debug {
                    removed.push(inst_id);
                    if let Some(loc) = debug_loc
                        && let Some(mut record) = record_for(module, &kind, loc, &mut deref_cache)
                    {
                        if record.kind == DebugRecordKind::Declare
                            && let Some(expression) = record.expression
                            && is_single_deref(module, expression)
                            && let Some(location) = record.location
                            && matches!(
                                module.metadata(location),
                                Metadata::LocalValue { local, .. }
                                    if *local < module.functions[function_id].param_count() as u32
                            )
                        {
                            record.expression = Some(strip_leading_deref(module, expression));
                        }
                        carry.push(record);
                    }
                    continue;
                }
                if !carry.is_empty() {
                    let mut records = carry;
                    records.extend(
                        module.functions[function_id]
                            .inst_metadata
                            .debug_records(inst_id)
                            .iter()
                            .cloned(),
                    );
                    module.functions[function_id]
                        .inst_metadata
                        .set_debug_records(inst_id, records);
                    carry = Vec::new();
                }
            }
            if !removed.is_empty() {
                let removed_set: FastHashSet<_> = removed.iter().copied().collect();
                let function = &mut module.functions[function_id];
                function.blocks[block_id]
                    .insts
                    .retain(|id| !removed_set.contains(id));
                for inst_id in removed {
                    function.set_inst_result(inst_id, None);
                    function.inst_metadata.clear(inst_id);
                }
            }
        }
    }
}
