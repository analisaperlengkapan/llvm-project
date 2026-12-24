//! LLVM bitcode reader for the Track B IR subset.

use std::collections::hash_map::{Entry, RandomState};
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasher;
use std::sync::Arc;

use llvm_rust_ir::debug::{
    self, DebugKind, DebugLocation, DebugNode, DebugRecord, DebugRecordKind,
};
use llvm_rust_ir::inline_asm::{ConstraintKind, parse_constraints};
use llvm_rust_ir::inst::{alignment, metadata_kind_rank};
use llvm_rust_ir::summary::{
    AllocInfo, CallsiteInfo, GlobalSummary, ImportType, MibInfo, ModuleSummary, RefKind,
    SummaryCall, SummaryFlags, SummaryKind, SummaryModule, SummaryRef, TypeIdCompatibleVtable,
    TypeIdSummary, ValueSummary, WpdByArg, WpdResolution, global_guid, guid,
};
use llvm_rust_ir::ty::INVALID_TYPE;
use llvm_rust_ir::{
    AggregateIndices, AtomicOrdering, AtomicRmwOp, Attribute, AttributeFilter, BinOp, BlockId,
    CallData, CastOp, CmpXchgData, CodeModel, ComdatSelection, ConstExpr, ConstId, ConstKind,
    Constant, DllStorageClass, FastMath, FcmpPred, FuncId, Function, GLOBAL_SANITIZE_ALL, GepExpr,
    GepIndex, Global, GlobalId, GlobalKind, IcmpPred, InlineAsmData, InsertValueData, InstId,
    InstKind, IntFlags, LandingPadClause, Linkage, LocalId, Metadata, MetadataAttachment,
    MetadataId, MetadataOperand, Module, Operand, OperandBundle, OperandKind, SyncScope, TailKind,
    ThreadLocal, Type, TypeId, UseListOrder, UseListTarget, Visibility, append_metadata_attachment,
    canonicalize_section_name, decode_name_bytes,
};
use llvm_rust_support::{ClearForReuse, Error, FastHashMap, FastHashSet, Result, Symbol};

use crate::attrs::{
    PARAMATTR_CODE_ENTRY, PARAMATTR_GRP_CODE_ENTRY, decode_attribute_group, deduplicate_attributes,
    merge_attribute_slices,
};
use crate::bitstream::{Block, Item, ModuleStream, Record};

/// Checked access to the operands of a record. A record read from the input
/// may be shorter than its code requires; that is an error, never a panic
/// (rule R7).
pub(crate) trait OperandsExt {
    fn at(&self, index: usize) -> Result<u64>;
    fn slice<R: core::slice::SliceIndex<[u64], Output = [u64]>>(&self, range: R) -> Result<&[u64]>;
}

impl OperandsExt for [u64] {
    #[inline]
    fn at(&self, index: usize) -> Result<u64> {
        match self.get(index) {
            Some(value) => Ok(*value),
            None => Err(invalid_record()),
        }
    }

    #[inline]
    fn slice<R: core::slice::SliceIndex<[u64], Output = [u64]>>(&self, range: R) -> Result<&[u64]> {
        self.get(range).ok_or_else(invalid_record)
    }
}

#[cold]
fn invalid_record() -> Error {
    Error::bitcode("Invalid record")
}

#[cfg(test)]
const MODULE_BLOCK: u32 = 8;
const PARAMATTR_BLOCK: u32 = 9;
const PARAMATTR_GROUP_BLOCK: u32 = 10;

/// LLVM 3.2 stored attributes as a packed bitmask with alignment expanded in
/// bits 16..31 and the high raw bits shifted down by 11.
fn decode_legacy_attribute_bits(encoded: u64) -> Vec<Attribute> {
    const NAMES: &[(u32, &str)] = &[
        (0, "zeroext"),
        (1, "signext"),
        (2, "noreturn"),
        (3, "inreg"),
        (4, "sret"),
        (5, "nounwind"),
        (6, "noalias"),
        (7, "byval"),
        (8, "nest"),
        (9, "readnone"),
        (10, "readonly"),
        (11, "noinline"),
        (12, "alwaysinline"),
        (13, "optsize"),
        (14, "ssp"),
        (15, "sspreq"),
        (21, "captures(none)"),
        (22, "noredzone"),
        (23, "noimplicitfloat"),
        (24, "naked"),
        (25, "inlinehint"),
        (29, "returns_twice"),
        (30, "uwtable"),
        (31, "nonlazybind"),
        (32, "sanitize_address"),
        (33, "minsize"),
    ];
    let mut bits = encoded & 0xffff;
    bits |= (encoded & (0xffffu64 << 32)) >> 11;
    let mut attrs = Vec::new();
    let alignment = (encoded & (0xffffu64 << 16)) >> 16;
    if alignment != 0 {
        attrs.push(Attribute(format!("align {alignment}")));
    }
    let stack_alignment = (bits >> 26) & 7;
    if stack_alignment != 0 {
        attrs.push(Attribute(format!("alignstack {stack_alignment}")));
    }
    for &(bit, name) in NAMES {
        if bit < 32 && bits & (1u64 << bit) != 0 {
            attrs.push(Attribute(name.to_string()));
        }
    }
    attrs
}
const CONSTANTS_BLOCK: u32 = 11;
const FUNCTION_BLOCK: u32 = 12;
const VALUE_SYMTAB_BLOCK: u32 = 14;
const TYPE_BLOCK: u32 = 17;
const USELIST_BLOCK: u32 = 18;
const OPERAND_BUNDLE_TAGS_BLOCK: u32 = 21;
const SYNC_SCOPE_NAMES_BLOCK: u32 = 26;
const METADATA_BLOCK: u32 = 15;
const METADATA_ATTACHMENT_BLOCK: u32 = 16;
const METADATA_KIND_BLOCK: u32 = 22;
const METADATA_STRING_OLD: u64 = 1;
const METADATA_VALUE: u64 = 2;
const METADATA_NODE: u64 = 3;
const METADATA_NAME: u64 = 4;
const METADATA_DISTINCT_NODE: u64 = 5;
const METADATA_LOCATION: u64 = 7;
const METADATA_OLD_NODE: u64 = 8;
const METADATA_OLD_FN_NODE: u64 = 9;
const METADATA_NAMED_NODE: u64 = 10;
const METADATA_GENERIC_DEBUG: u64 = 12;
const METADATA_SUBRANGE: u64 = 13;
const METADATA_GENERIC_SUBRANGE: u64 = 45;
const METADATA_SUBRANGE_TYPE: u64 = 48;
const METADATA_FIXED_POINT_TYPE: u64 = 49;
const METADATA_DERIVED_TYPE: u64 = 17;
const METADATA_OBJC_PROPERTY: u64 = 30;
const METADATA_NAMESPACE: u64 = 24;
const METADATA_MODULE: u64 = 32;
const METADATA_TEMPLATE_TYPE: u64 = 25;
const METADATA_TEMPLATE_VALUE: u64 = 26;
const METADATA_MACRO: u64 = 33;
const METADATA_MACRO_FILE: u64 = 34;
const METADATA_GLOBAL_VAR: u64 = 27;
const METADATA_IMPORTED_ENTITY: u64 = 31;
const METADATA_GLOBAL_VAR_EXPR: u64 = 37;
const METADATA_ENUMERATOR: u64 = 14;
const METADATA_BASIC_TYPE: u64 = 15;
const METADATA_COMPOSITE_TYPE: u64 = 18;
const METADATA_FILE: u64 = 16;
const METADATA_SUBROUTINE_TYPE: u64 = 19;
const METADATA_COMPILE_UNIT: u64 = 20;
const METADATA_SUBPROGRAM: u64 = 21;
const METADATA_LEXICAL_BLOCK: u64 = 22;
const METADATA_LEXICAL_BLOCK_FILE: u64 = 23;
const METADATA_LOCAL_VAR: u64 = 28;
const METADATA_EXPRESSION: u64 = 29;
const METADATA_ARG_LIST: u64 = 46;
const METADATA_LABEL: u64 = 40;
const METADATA_STRING_TYPE: u64 = 41;
const METADATA_COMMON_BLOCK: u64 = 44;
const METADATA_ASSIGN_ID: u64 = 47;
const METADATA_ATTACHMENT: u64 = 11;
const METADATA_KIND: u64 = 6;
const METADATA_STRINGS: u64 = 35;
const METADATA_GLOBAL_DECL_ATTACHMENT: u64 = 36;
const METADATA_INDEX_OFFSET: u64 = 38;
const METADATA_INDEX: u64 = 39;

const MODULE_VERSION: u64 = 1;
const MODULE_TRIPLE: u64 = 2;
const MODULE_DATALAYOUT: u64 = 3;
const MODULE_SECTIONNAME: u64 = 5;
const MODULE_GCNAME: u64 = 11;
const MODULE_COMDAT: u64 = 12;
const MODULE_GLOBALVAR: u64 = 7;
const MODULE_FUNCTION: u64 = 8;
const MODULE_ALIAS: u64 = 14;
const MODULE_ALIAS_OLD: u64 = 9;

const MODULE_STRTAB_BLOCK: u32 = 19;
const GLOBALVAL_SUMMARY_BLOCK: u32 = 20;
const FULL_LTO_GLOBALVAL_SUMMARY_BLOCK: u32 = 24;
const MST_CODE_ENTRY: u64 = 1;
const MST_CODE_HASH: u64 = 2;
const FS_PERMODULE: u64 = 1;
const FS_PERMODULE_PROFILE: u64 = 2;
const FS_PERMODULE_GLOBALVAR_INIT_REFS: u64 = 3;
const FS_COMBINED: u64 = 4;
const FS_COMBINED_PROFILE: u64 = 5;
const FS_COMBINED_GLOBALVAR_INIT_REFS: u64 = 6;
const FS_ALIAS: u64 = 7;
const FS_COMBINED_ALIAS: u64 = 8;
const FS_VERSION: u64 = 10;
const FS_TYPE_TESTS: u64 = 11;
const FS_TYPE_TEST_ASSUME_VCALLS: u64 = 12;
const FS_TYPE_CHECKED_LOAD_VCALLS: u64 = 13;
const FS_TYPE_TEST_ASSUME_CONST_VCALL: u64 = 14;
const FS_TYPE_CHECKED_LOAD_CONST_VCALL: u64 = 15;
const FS_VALUE_GUID: u64 = 16;
const FS_PERMODULE_RELBF: u64 = 19;
const FS_FLAGS: u64 = 20;
const FS_TYPE_ID: u64 = 21;
const FS_TYPE_ID_METADATA: u64 = 22;
const FS_PERMODULE_VTABLE_GLOBALVAR_INIT_REFS: u64 = 23;
const FS_BLOCK_COUNT: u64 = 24;
const FS_COMBINED_CALLSITE_INFO: u64 = 28;
const FS_COMBINED_ALLOC_INFO: u64 = 29;
const FS_STACK_IDS: u64 = 30;
const FS_COMBINED_ALLOC_INFO_NO_CONTEXT: u64 = 33;
const MODULE_CODE_GUIDLIST: u64 = 20;
const MODULE_SOURCE_FILENAME: u64 = 16;
const MODULE_ASM: u64 = 4;
const MODULE_ASM_PROPERTY: u64 = 19;
const MODULE_IFUNC: u64 = 18;

const TYPE_NUMENTRY: u64 = 1;
const TYPE_VOID: u64 = 2;
const TYPE_FLOAT: u64 = 3;
const TYPE_DOUBLE: u64 = 4;
const TYPE_LABEL: u64 = 5;
const TYPE_OPAQUE: u64 = 6;
const TYPE_INTEGER: u64 = 7;
const TYPE_POINTER: u64 = 8;
const TYPE_FUNCTION_OLD: u64 = 9;
const TYPE_HALF: u64 = 10;
const TYPE_ARRAY: u64 = 11;
const TYPE_VECTOR: u64 = 12;
const TYPE_X86_FP80: u64 = 13;
const TYPE_FP128: u64 = 14;
const TYPE_PPC_FP128: u64 = 15;
const TYPE_METADATA: u64 = 16;
const TYPE_X86_MMX: u64 = 17;
const TYPE_STRUCT_ANON: u64 = 18;
const TYPE_STRUCT_NAME: u64 = 19;
const TYPE_STRUCT_NAMED: u64 = 20;
const TYPE_FUNCTION: u64 = 21;
const TYPE_TOKEN: u64 = 22;
const TYPE_BFLOAT: u64 = 23;
const TYPE_OPAQUE_POINTER: u64 = 25;
const TYPE_TARGET_TYPE: u64 = 26;
const TYPE_BYTE: u64 = 27;

const CST_SETTYPE: u64 = 1;
const CST_NULL: u64 = 2;
const CST_UNDEF: u64 = 3;
const CST_INTEGER: u64 = 4;
const CST_WIDE_INTEGER: u64 = 5;
const CST_BYTE: u64 = 35;
const CST_WIDE_BYTE: u64 = 36;
const CST_FLOAT: u64 = 6;
const CST_AGGREGATE: u64 = 7;
const CST_STRING: u64 = 8;
const CST_CSTRING: u64 = 9;
const CST_DATA: u64 = 22;
const CST_BLOCKADDRESS: u64 = 21;
const CST_INLINEASM: u64 = 30;
const CST_INLINEASM_OLD2: u64 = 23;
const CST_INLINEASM_OLD3: u64 = 28;
const CST_CE_BINOP: u64 = 10;
const CST_CE_CMP: u64 = 17;
const CST_CE_SELECT: u64 = 13;
const CST_CE_UNOP: u64 = 25;
const CST_DSO_LOCAL_EQUIVALENT: u64 = 27;
const CST_NO_CFI_VALUE: u64 = 29;
const CST_CE_CAST: u64 = 11;
const CST_CE_EXTRACTELT: u64 = 14;
const CST_CE_INSERTELT: u64 = 15;
const CST_CE_SHUFFLEVEC: u64 = 16;
const CST_CE_SHUFVEC_EX: u64 = 19;
const CST_PTRAUTH: u64 = 33;
const CST_PTRAUTH2: u64 = 34;
const CST_CE_GEP_WITH_INRANGE: u64 = 31;
const CST_CE_GEP: u64 = 32;
const CST_CE_GEP_OLD: u64 = 12;
const CST_CE_INBOUNDS_GEP: u64 = 20;
const CST_CE_GEP_WITH_INRANGE_OLD: u64 = 24;
const CST_POISON: u64 = 26;

fn float_zero(kind: llvm_rust_ir::FloatKind) -> ConstKind {
    match kind {
        llvm_rust_ir::FloatKind::X86Fp80
        | llvm_rust_ir::FloatKind::Fp128
        | llvm_rust_ir::FloatKind::PpcFp128 => ConstKind::Float128(0),
        _ => ConstKind::Float(0),
    }
}

const FUNC_DECLAREBLOCKS: u64 = 1;
const FUNC_DEBUG_LOC_AGAIN: u64 = 33;
const FUNC_DEBUG_LOC: u64 = 35;
const FUNC_BLOCKADDR_USERS: u64 = 60;
const FUNC_DEBUG_RECORD_VALUE: u64 = 61;
const FUNC_DEBUG_RECORD_DECLARE: u64 = 62;
const FUNC_DEBUG_RECORD_ASSIGN: u64 = 63;
const FUNC_DEBUG_RECORD_VALUE_SIMPLE: u64 = 64;
const FUNC_DEBUG_RECORD_LABEL: u64 = 65;
const FUNC_DEBUG_RECORD_DECLARE_VALUE: u64 = 66;
const FUNC_INST_BINOP: u64 = 2;
const FUNC_INST_CAST: u64 = 3;
const FUNC_INST_SELECT_OLD: u64 = 5;
const FUNC_INST_RET: u64 = 10;
const FUNC_INST_BR: u64 = 11;
const FUNC_INST_SWITCH: u64 = 12;
const FUNC_INST_INVOKE: u64 = 13;
const FUNC_INST_UNREACHABLE: u64 = 15;
const FUNC_INST_RESUME: u64 = 39;
const FUNC_INST_LANDINGPAD_OLD: u64 = 40;
const FUNC_INST_LANDINGPAD: u64 = 47;
const FUNC_INST_CLEANUPRET: u64 = 48;
const FUNC_INST_CATCHRET: u64 = 49;
const FUNC_INST_CATCHPAD: u64 = 50;
const FUNC_INST_CLEANUPPAD: u64 = 51;
const FUNC_INST_CATCHSWITCH: u64 = 52;
const FUNC_INST_PHI: u64 = 16;
const FUNC_INST_ALLOCA: u64 = 19;
const FUNC_INST_OPERAND_BUNDLE: u64 = 55;
const OB_METADATA: u64 = 0x8000_0000;
const FUNC_INST_LOAD: u64 = 20;
const FUNC_INST_LOADATOMIC: u64 = 41;
const FUNC_INST_CMP2: u64 = 28;
const FUNC_INST_VSELECT: u64 = 29;
const FUNC_INST_CALL: u64 = 34;
const FUNC_INST_CALLBR: u64 = 57;
const FUNC_INST_GEP: u64 = 43;
const FUNC_INST_GEP_OLD: u64 = 4;
const FUNC_INST_INBOUNDS_GEP_OLD: u64 = 30;
const FUNC_INST_STORE: u64 = 44;
const FUNC_INST_STORE_OLD: u64 = 24;
const FUNC_INST_STOREATOMIC: u64 = 45;
const FUNC_INST_STOREATOMIC_OLD: u64 = 42;
const FUNC_INST_CMPXCHG_OLD: u64 = 37;
const FUNC_INST_ATOMICRMW_OLD: u64 = 38;
const FUNC_INST_CMPXCHG: u64 = 46;
const FUNC_INST_ATOMICRMW: u64 = 59;
const FUNC_INST_UNOP: u64 = 56;
const FUNC_INST_EXTRACTELT: u64 = 6;
const FUNC_INST_INSERTELT: u64 = 7;
const FUNC_INST_SHUFFLEVEC: u64 = 8;
const FUNC_INST_FENCE: u64 = 36;
const FUNC_INST_FREEZE: u64 = 58;
const FUNC_INST_VAARG: u64 = 23;
const FUNC_INST_INDIRECTBR: u64 = 31;
const FUNC_INST_EXTRACTVAL: u64 = 26;
const FUNC_INST_INSERTVAL: u64 = 27;

const VST_ENTRY: u64 = 1;
const VST_BBENTRY: u64 = 2;
const VST_FNENTRY: u64 = 3;

#[derive(Clone, Copy, Debug)]
enum ValueRef {
    Global(GlobalId),
    Function(FuncId),
    Constant(ConstId),
}

#[derive(Clone, Copy, Debug)]
enum LocalRef {
    Local(llvm_rust_ir::LocalId),
    Constant(ConstId),
}

struct FuncState {
    id: FuncId,
    base: u32,
    next_value: u32,
    value_limit: u32,
    locals: Vec<LocalRef>,
    blocks: Vec<BlockId>,
    current_block: usize,
    deferred_phis: Vec<(InstId, Record, u32, TypeId)>,
    pending_bundles: Vec<OperandBundle>,
    last_debug_loc: Option<MetadataId>,
    /// The type ID of each function value, for typed-pointer bitcode
    /// (`OldTypeIds`).
    type_ids: FastHashMap<u32, u32>,
    /// The type ID of the value the instruction being decoded defines.
    result_type_id: u32,
}

/// The predecessors the phi being decoded has named so far, by block index,
/// so that a repeated one is found in constant time. A stamp per phi tells
/// its marks from those of earlier phis, so nothing is cleared per phi.
#[derive(Default)]
struct PhiPredecessors {
    /// Per block index: the stamp of the last phi that named the block, and
    /// the position of the block's first entry in that phi.
    seen: Vec<(u32, u32)>,
    stamp: u32,
}

impl PhiPredecessors {
    /// Starts a phi in a function of `blocks` blocks.
    fn start(&mut self, blocks: usize) {
        if self.seen.len() < blocks {
            self.seen.resize(blocks, (0, 0));
        }
        self.stamp = match self.stamp.checked_add(1) {
            Some(stamp) => stamp,
            None => {
                self.seen.fill((0, 0));
                1
            }
        };
    }

    /// The position of the first entry for `block` in this phi; else
    /// records `position` as that entry and returns `None`.
    fn first(&mut self, block: usize, position: usize) -> Option<usize> {
        let slot = self.seen.get_mut(block)?;
        if slot.0 == self.stamp {
            return Some(slot.1 as usize);
        }
        // A record holds fewer than 2^32 operands; past that, nothing is
        // recorded and a repeat is read as a first entry.
        *slot = (self.stamp, u32::try_from(position).ok()?);
        None
    }
}

/// The type ID of each argument of a call to inline asm, which only the
/// `elementtype` upgrade reads: other calls keep none.
struct ArgTypeIds {
    keep: bool,
    ids: Vec<u32>,
}

impl ArgTypeIds {
    fn new(keep: bool) -> Self {
        Self {
            keep,
            ids: Vec::new(),
        }
    }

    fn push(&mut self, id: impl FnOnce() -> u32) {
        if self.keep {
            self.ids.push(id());
        }
    }

    fn truncate(&mut self, len: usize) {
        self.ids.truncate(len);
    }
}

/// Each constant's type ID is the type set before it (`CurTyID` in C++).
enum AttrGroupBucket {
    One(u32),
    Many(Vec<u32>),
}

fn attribute_text_hash(state: &RandomState, text: &str) -> u64 {
    state.hash_one(text)
}

fn note_constant_type_ids(block: &Block, base: u32, type_ids: &mut FastHashMap<u32, u32>) {
    let mut current = NO_TYPE_ID;
    let mut value = base;
    for record in block.records() {
        if record.code == CST_SETTYPE {
            current = record
                .operands
                .first()
                .and_then(|id| u32::try_from(*id).ok())
                .unwrap_or(NO_TYPE_ID);
        } else {
            type_ids.insert(value, current);
            value = value.wrapping_add(1);
        }
    }
}

/// BitcodeReader.cpp `initStream`: the checks before the stream is read.
/// Returns the stream and its offset in `bytes`.
fn unwrap_bitcode_wrapper(bytes: &[u8]) -> Result<(usize, &[u8])> {
    const WRAPPER_MAGIC: [u8; 4] = [0xde, 0xc0, 0x17, 0x0b];
    if bytes.len() & 3 != 0 {
        return Err(Error::bitcode("Invalid bitcode signature"));
    }
    if !bytes.starts_with(&WRAPPER_MAGIC) {
        return Ok((0, bytes));
    }
    // SkipBitcodeWrapperHeader: the offset and size fields must be present,
    // and the stream they describe must lie within the file.
    let field = |at: usize| -> Option<usize> {
        let word: [u8; 4] = bytes.get(at..at + 4)?.try_into().ok()?;
        Some(u32::from_le_bytes(word) as usize)
    };
    let (offset, end) = field(8)
        .zip(field(12))
        .and_then(|(offset, size)| Some((offset, offset.checked_add(size)?)))
        .filter(|(_, end)| *end <= bytes.len())
        .ok_or_else(|| Error::bitcode("Invalid bitcode wrapper header"))?;
    Ok((offset, &bytes[offset..end]))
}

/// Reads a bitcode file into a module.
pub fn read_bitcode(bytes: &[u8]) -> Result<Module> {
    read_bitcode_with_release(bytes, |_| {})
}

/// Decodes a module and reports the byte offset reached while replaying the
/// module block. A memory-mapped caller can release pages behind the reader.
pub fn read_bitcode_with_release(bytes: &[u8], release: impl FnMut(usize)) -> Result<Module> {
    read_bitcode_named(bytes, None, release)
}

/// [`read_bitcode_with_release`] for a module with an identifier, which C++
/// LLVM uses as the source file name when the bitcode records none (the
/// buffer name: the input path, or `<stdin>`). The name matters before the
/// caller sees the module: legacy GUIDs of local symbols include it.
pub fn read_bitcode_named(
    bytes: &[u8],
    module_id: Option<&str>,
    release: impl FnMut(usize),
) -> Result<Module> {
    read_bitcode_named_impl(bytes, module_id, release, FinalizeNames::All)
}

/// Reads a module for textual printing. Local slots get numbers directly,
/// without interning a name for every slot; the printer reads them.
pub fn read_bitcode_named_for_print(
    bytes: &[u8],
    module_id: Option<&str>,
    release: impl FnMut(usize),
) -> Result<Module> {
    read_bitcode_named_impl(bytes, module_id, release, FinalizeNames::Slots)
}

/// Reads a module without assigning the textual names a printer needs.
///
/// `llvm-dis -disable-output` never prints the module, so slot numbering and
/// numeric type names are pure work there.
pub fn read_bitcode_named_without_output(
    bytes: &[u8],
    module_id: Option<&str>,
    release: impl FnMut(usize),
) -> Result<Module> {
    read_bitcode_named_impl(bytes, module_id, release, FinalizeNames::None)
}

#[derive(Clone, Copy)]
enum FinalizeNames {
    None,
    Slots,
    All,
}

fn read_bitcode_named_impl(
    bytes: &[u8],
    module_id: Option<&str>,
    mut release: impl FnMut(usize),
    finalize_names: FinalizeNames,
) -> Result<Module> {
    let (wrapper_offset, bytes) = unwrap_bitcode_wrapper(bytes)?;
    let mut stream = ModuleStream::open(bytes)?;
    if !stream.has_module() {
        return Ok(Module::new());
    }
    let target_triple = stream.target_triple().map(<[u8]>::to_vec);
    let mut reader = Reader {
        module: Module::new(),
        strtab: stream.strtab().to_vec(),
        sections: Vec::new(),
        gc_names: Vec::new(),
        module_version: 1,
        old_pointer_elements: HashMap::new(),
        old_type_elements: HashMap::new(),
        old_function_param_pointees: HashMap::new(),
        old_function_ret_pointees: HashMap::new(),
        function_ret_pointees: HashMap::new(),
        old_function_param_types: HashMap::new(),
        old_function_param_types_by_id: HashMap::new(),
        function_param_pointees: HashMap::new(),
        function_param_pointee_presence: Vec::new(),
        old_type_ids: OldTypeIds::default(),
        constant_type_index: None,
        layout: String::new(),
        layout_resolved: false,
        asm_features: None,
        asm_cpu: None,
        types: Vec::new(),
        forward_structs: FastHashMap::default(),
        all_ones_constants: FastHashMap::default(),
        unfilled_constants: 0..0,
        all_ones_blocked: FastHashMap::default(),
        deferred_bitcasts: FastHashSet::default(),
        pending_bitcast: None,
        values: Vec::with_capacity((bytes.len() / 64).clamp(16, 1 << 22)),
        pending_globals: Vec::new(),
        pending_block_addresses: Vec::new(),
        block_address_targets: FastHashMap::default(),
        callbr_label_asms: FastHashMap::default(),
        pending_personalities: Vec::new(),
        pending_prefixes: Vec::new(),
        pending_prologues: Vec::new(),
        defined_functions: Vec::with_capacity((bytes.len() / 512).clamp(4, 1 << 20)),
        next_body: 0,
        attr_groups: FastHashMap::default(),
        attr_group_texts: FastHashMap::default(),
        attr_text_hash_state: RandomState::new(),
        list_attr_groups: FastHashMap::default(),
        attr_has_implicit_section: FastHashMap::default(),
        implicit_section_splits: FastHashMap::default(),
        filled_pointer_attrs: FastHashMap::default(),
        param_needs_fill: FastHashMap::default(),
        fixed_param_attrs: FastHashMap::default(),
        x86_byval_cache: FastHashMap::default(),
        attr_lists: Vec::new(),
        debug_info_version: None,
        need_upgrade_to_dgve: false,
        variable_expressions: FastHashMap::default(),
        cu_subprograms: Vec::new(),
        attr_budget: bytes.len().saturating_mul(8).saturating_add(4096),
        metadata_budget: bytes.len().saturating_mul(8).saturating_add(4096),
        operand_bundle_tags: Vec::new(),
        sync_scope_names: Vec::new(),
        metadata_ids: Vec::new(),
        metadata_forward_refs: Vec::new(),
        location_ids: FastHashMap::default(),
        metadata_kinds: FastHashMap::default(),
        next_metadata_id: 0,
        next_unnamed: 0,
        slot_symbols: Vec::new(),
        block_slot_symbols: Vec::new(),
        locals_scratch: Vec::new(),
        blocks_scratch: Vec::new(),
        phi_predecessors: PhiPredecessors::default(),
        value_name_cache: [None; 256],
        long_value_name_cache: [None; 128],
        guid_list: Vec::new(),
        saw_guid_list: false,
        saw_module_vst: false,
        summary_modules: Vec::new(),
        summary_module_slots: FastHashMap::default(),
        summary_index: SummaryIndex::default(),
        summary_value_guids: FastHashMap::default(),
        summary_flags: 0,
        summary_stack_ids: Vec::new(),
        saw_module_strtab: false,
        summary_type_ids: Vec::new(),
        summary_type_id_vtables: Vec::new(),
        summary_type_id_vtable_index: FastHashMap::default(),
        function_attr_list_cache: FastHashMap::default(),
        i1: None,
        switch_range_values: 0,
    };
    if let Some(triple) = target_triple {
        reader.module.target_triple = Some(
            String::from_utf8(triple)
                .map_err(|_| Error::bitcode("target triple is not valid UTF-8"))?,
        );
    }
    stream.for_each_item(&mut |item| reader.read_module_item(item), &mut |position| {
        release(wrapper_offset + position.saturating_sub(64 * 1024));
    })?;
    reader.resolve_data_layout()?;
    reader.finish_metadata()?;
    if reader.module.source_filename.is_none()
        && let Some(module_id) = module_id
    {
        reader.module.source_filename = Some(module_id.to_string());
    }
    reader.module.upgrade_clang_arc_use();
    reader.module.upgrade_pointer_vector_bitcasts();
    if reader.module.has_named_objc_marker() {
        reader.module.upgrade_arc_runtime_calls();
    }
    reader.module.upgrade_objc_marker();
    reader.module.upgrade_legacy_loop_metadata();
    reader.module.clear_local_linkage_visibility();
    reader.module.materialize_linker_options();
    reader.module.drop_invalid_branch_weights();
    reader.validate_constant_cycles()?;
    reader.resolve_personalities()?;
    reader.resolve_globals()?;
    // BitcodeReader::rememberAndSkipFunctionBodies: materializing a function
    // with a body before any function block was seen fails, after the module
    // block and its global initializers have been read.
    if reader.next_body == 0 && !reader.defined_functions.is_empty() {
        return Err(Error::bitcode(
            "Trying to materialize functions before seeing function blocks",
        ));
    }
    reader.finish_summary()?;
    // After resolve_globals, which sets initializers (a variable without one
    // is a declaration), and before upgrades that rename globals.
    reader.upgrade_legacy_guids();
    reader.resolve_block_addresses()?;
    reader.convert_use_list_orders();
    reader.fill_legacy_type_attributes();
    reader.upgrade_x86_intrcc_byval()?;
    reader.upgrade_amdgpu_unsafe_fp_atomics()?;
    reader.upgrade_denormal_fp_math()?;
    reader.upgrade_legacy_mem_intrinsics();
    reader.upgrade_strictfp_calls()?;
    reader.remangle_legacy_pointer_intrinsics();
    reader.upgrade_struct_return_intrinsics()?;
    reader.module.fold_trivial_constants();
    reader.module.expand_removed_const_exprs();
    reader.upgrade_global_ctors_dtors();
    let intrinsic_names: Vec<_> = reader
        .module
        .functions
        .iter()
        .map(|(id, function)| (id, function.name))
        .collect();
    if llvm_rust_ir::upgrade_annotation_intrinsics(&mut reader.module) {
        for (id, old_name) in intrinsic_names {
            if reader.module.functions[id].name != old_name
                && reader.module.types.is_valid(reader.module.functions[id].ty)
            {
                reader.module.move_function_to_end(id);
            }
        }
        llvm_rust_ir::upgrade_intrinsic_declarations(&mut reader.module);
    }
    llvm_rust_ir::upgrade_legacy_intrinsic_names(&mut reader.module);
    llvm_rust_ir::upgrade_mem_intrinsics(&mut reader.module);
    llvm_rust_ir::upgrade_bf16_intrinsics(&mut reader.module);
    llvm_rust_ir::upgrade_intrinsic_declarations(&mut reader.module);
    let function_ids: Vec<_> = reader.module.functions.iter().map(|(id, _)| id).collect();
    let mut calls = Vec::new();
    for &function_id in &function_ids {
        let function = &reader.module.functions[function_id];
        if function.is_declaration {
            continue;
        }
        for (block_id, _) in function.blocks_in_order() {
            for &inst_id in &function.blocks[block_id].insts {
                if matches!(
                    function.insts[inst_id].kind,
                    InstKind::Call { .. } | InstKind::Invoke { .. } | InstKind::CallBr { .. }
                ) {
                    calls.push((function_id, inst_id));
                }
            }
        }
    }
    let mut filter = AttributeFilter::default();
    for (function_id, inst_id) in calls {
        let module = &reader.module;
        let (InstKind::Call { data, .. }
        | InstKind::Invoke { data, .. }
        | InstKind::CallBr { data, .. }) = &module.functions[function_id].insts[inst_id].kind
        else {
            continue;
        };
        let ret_attrs = filter.return_value(module, &data.ret_attrs, data.ret_ty);
        let arg_attrs: Vec<_> = data
            .args
            .iter()
            .zip(&data.arg_attrs)
            .enumerate()
            .filter_map(|(index, (arg, attrs))| {
                let attrs = filter.argument(module, attrs, arg.ty, data.ret_ty)?;
                Some((index, attrs))
            })
            .collect();
        let (InstKind::Call { data, .. }
        | InstKind::Invoke { data, .. }
        | InstKind::CallBr { data, .. }) =
            &mut reader.module.functions[function_id].insts[inst_id].kind
        else {
            continue;
        };
        data.operand_bundles
            .retain(|bundle| bundle.tag != "clang.arc.attachedcall" || !bundle.inputs.is_empty());
        if let Some(attrs) = ret_attrs {
            data.ret_attrs = attrs;
        }
        for (index, attrs) in arg_attrs {
            data.arg_attrs[index] = attrs;
        }
    }
    for &id in &function_ids {
        let module = &reader.module;
        let function = &module.functions[id];
        if !module.types.is_valid(function.ty) {
            continue;
        }
        let llvm_rust_ir::Type::Function { ret, params, .. } = module.types.get(function.ty) else {
            continue;
        };
        let ret_attrs = filter.return_value(module, &function.ret_attrs, *ret);
        let param_attrs: Vec<_> = params
            .iter()
            .enumerate()
            .filter_map(|(index, ty)| {
                let attrs = function.param_attrs_arc(index)?;
                Some((index, filter.argument(module, attrs, *ty, *ret)?))
            })
            .collect();
        let function = &mut reader.module.functions[id];
        if let Some(attrs) = ret_attrs {
            function.ret_attrs = attrs;
        }
        for (index, attrs) in param_attrs {
            function.set_param_attrs(index, attrs);
        }
    }
    reader.upgrade_v1_comdats();
    llvm_rust_ir::upgrade_landingpad_personality(&mut reader.module);
    llvm_rust_ir::upgrade_debug_intrinsics(&mut reader.module);
    reader.upgrade_module_flags();
    reader.module.upgrade_cfi_functions_metadata();
    reader.upgrade_cu_subprograms();
    reader.upgrade_cu_variables();
    reader.resolve_legacy_type_refs();
    reader.upgrade_cu_locals();
    reader.module.upgrade_alias_scope_domains();
    reader.module.drop_invalid_debug_info(true);
    reader.module.drop_invalid_debug_records();
    // Retirement waits until personalities, prefixes, prologues and global
    // initializers have been materialized from their pending references.
    reader.module.retire_unused_clang_arc_use();
    if !matches!(finalize_names, FinalizeNames::None) {
        reader.module.assign_numeric_type_names();
        match finalize_names {
            FinalizeNames::Slots => reader.module.renumber_unnamed_local_slots(),
            FinalizeNames::All => reader.module.renumber_unnamed_locals(),
            FinalizeNames::None => {}
        }
        reader.module.assign_unnamed_slots();
    }
    Ok(reader.module)
}

type AttributeList = Arc<Vec<(u32, Arc<Vec<Attribute>>)>>;

fn int_mask(width: u32) -> u128 {
    if width >= 128 {
        u128::MAX
    } else if width == 0 {
        0
    } else {
        (1u128 << width) - 1
    }
}

fn fold_int_binary(op: BinOp, lhs: u128, rhs: u128, width: u32) -> Option<u128> {
    let mask = int_mask(width);
    let signed = |value: u128| -> i128 {
        let value = value & mask;
        if width == 0 {
            0
        } else if width >= 128 {
            value as i128
        } else if value & (1u128 << (width - 1)) != 0 {
            (value | !mask) as i128
        } else {
            value as i128
        }
    };
    let value = match op {
        BinOp::Add => lhs.wrapping_add(rhs),
        BinOp::Sub => lhs.wrapping_sub(rhs),
        BinOp::Mul => lhs.wrapping_mul(rhs),
        BinOp::And => lhs & rhs,
        BinOp::Or => lhs | rhs,
        BinOp::Xor => lhs ^ rhs,
        BinOp::Shl => lhs.checked_shl(u32::try_from(rhs).ok()?)?,
        BinOp::LShr => (lhs & mask).checked_shr(u32::try_from(rhs).ok()?)?,
        BinOp::AShr => {
            let shift = u32::try_from(rhs).ok()?;
            if shift >= 128 {
                if signed(lhs) < 0 { !0 } else { 0 }
            } else {
                (signed(lhs) >> shift) as u128
            }
        }
        BinOp::UDiv => {
            let rhs = rhs & mask;
            if rhs == 0 {
                return None;
            }
            (lhs & mask) / rhs
        }
        BinOp::URem => {
            let rhs = rhs & mask;
            if rhs == 0 {
                return None;
            }
            (lhs & mask) % rhs
        }
        BinOp::SDiv => {
            let rhs = signed(rhs);
            if rhs == 0 {
                return None;
            }
            signed(lhs).checked_div(rhs)? as u128
        }
        BinOp::SRem => {
            let rhs = signed(rhs);
            if rhs == 0 {
                return None;
            }
            signed(lhs).checked_rem(rhs)? as u128
        }
        BinOp::FAdd | BinOp::FSub | BinOp::FMul | BinOp::FDiv | BinOp::FRem => return None,
    };
    Some(value & mask)
}

#[derive(Default)]
struct PendingTypeInfo {
    type_tests: Vec<u64>,
    type_test_assume_vcalls: Vec<(u64, u64)>,
    type_checked_load_vcalls: Vec<(u64, u64)>,
    type_test_assume_const_vcalls: Vec<(u64, u64, Vec<u64>)>,
    type_checked_load_const_vcalls: Vec<(u64, u64, Vec<u64>)>,
}

/// No type ID: C++ BitcodeReader's `InvalidTypeID`.
const NO_TYPE_ID: u32 = u32::MAX;

/// C++ BitcodeReader's type IDs, kept for typed-pointer bitcode only.
///
/// Pointer types are opaque once read, so `i32*` and `i64*` share one
/// `TypeId`. An old record that takes a type from a pointer (a load, store,
/// GEP or call without an explicit type) needs that pointer's own element
/// type, which C++ finds from the type ID each value carries: a slot of the
/// type table, or a virtual ID for a type the table does not have (the result
/// of a GEP or alloca). The reader does the same, so no element type is
/// guessed from the opaque type.
#[derive(Default)]
struct OldTypeIds {
    /// Whether the type table has typed pointers. Nothing else is kept
    /// otherwise.
    enabled: bool,
    /// `ContainedTypeIDs`: the type IDs inside each type ID (element, fields,
    /// or return then parameter types).
    contained: FastHashMap<u32, Box<[u32]>>,
    /// The type of each virtual ID; virtual ID `n` is `types.len() + n`.
    virtual_types: Vec<TypeId>,
    /// `VirtualTypeIDs`: virtual IDs by type and first contained ID.
    virtual_ids: FastHashMap<(TypeId, u32), u32>,
    /// The type ID of each module-level value.
    values: FastHashMap<u32, u32>,
    /// The function type ID of each function.
    functions: FastHashMap<FuncId, u32>,
    /// The field each aggregate GEP struct index selects, if one: many GEPs
    /// may share one vector index, and C++ keeps `isSplat` per constant.
    struct_indices: FastHashMap<ConstId, Option<u128>>,
}

/// A function attribute list split into its implicit section and the rest.
#[derive(Clone)]
struct ImplicitSectionSplit {
    attrs: Arc<Vec<Attribute>>,
    section: Option<Arc<str>>,
    group: Option<u32>,
}

/// How many values the case ranges of a module's old switches may have
/// together: a range of 2^32 takes a few bytes (divergence D-0024).
const MAX_SWITCH_RANGE_VALUES: u64 = 1 << 20;

/// The module of a summary that names none of the index's modules; the printer
/// writes it as `^-1`.
const UNKNOWN_SUMMARY_MODULE: u32 = u32::MAX;

/// The lists of a compile unit that may name entities local to a function.
#[derive(Clone, Copy)]
enum CuList {
    Globals,
    Imports,
    Enums,
}

/// The summaries read so far.
#[derive(Default)]
struct SummaryIndex {
    entries: Vec<GlobalSummary>,
    /// The entry of each value id and of each GUID.
    by_value: FastHashMap<u64, usize>,
    by_guid: FastHashMap<u64, usize>,
    block_count: u64,
    /// How many of the module's values were looked at for named ones, which
    /// all have an entry.
    scanned_values: usize,
    /// What the last summary block was, `None` before the first one.
    combined: Option<bool>,
}

struct Reader {
    module: Module,
    strtab: Vec<u8>,
    sections: Vec<Arc<str>>,
    gc_names: Vec<String>,
    module_version: u64,
    old_pointer_elements: HashMap<usize, TypeId>,
    old_type_elements: HashMap<usize, usize>,
    old_function_param_pointees: HashMap<usize, Vec<Option<TypeId>>>,
    /// The pointee of each old function type's typed-pointer result, by
    /// type slot, and of each function declared with one.
    old_function_ret_pointees: HashMap<usize, TypeId>,
    function_ret_pointees: HashMap<FuncId, TypeId>,
    old_function_param_types: HashMap<usize, Vec<TypeId>>,
    old_function_param_types_by_id: HashMap<TypeId, Vec<TypeId>>,
    function_param_pointees: HashMap<FuncId, Vec<Option<TypeId>>>,
    /// Whether a function has an old typed-pointer parameter list, including
    /// the empty list of a zero-parameter function.
    function_param_pointee_presence: Vec<bool>,
    old_type_ids: OldTypeIds,
    constant_type_index: Option<u64>,
    /// The module's data layout as written, until `resolve_data_layout`.
    layout: String,
    layout_resolved: bool,
    asm_features: Option<String>,
    asm_cpu: Option<String>,
    types: Vec<TypeId>,
    /// The named structs in `types`. Searching `types` for each named struct
    /// was quadratic in the size of the type table.
    /// The named structs that `read_types` has not come to yet, by slot, if a
    /// record refers to a later type.
    forward_structs: FastHashMap<usize, TypeId>,
    /// Whether a constant is all ones, cached per `ConstId` so a shared
    /// nested aggregate is not rescanned for each use.
    all_ones_constants: FastHashMap<ConstId, bool>,
    /// Raw ids of the constant slots of the block being read that are not
    /// filled yet: a forward reference still holds the slot's placeholder.
    unfilled_constants: core::ops::Range<u32>,
    /// Aggregates whose all-ones answer waits on an unfilled slot: the
    /// element to resume at (all before it are all ones) and the slot.
    all_ones_blocked: FastHashMap<ConstId, (usize, u32)>,
    /// Bitcasts of this block whose fold waits for a slot read after them
    /// (`fold_pending_bitcasts`). Their slots hold the cast expression, but
    /// until the fold is decided they count as unfilled for
    /// `all_ones_answer`, so a cast of one of them waits too.
    deferred_bitcasts: FastHashSet<u32>,
    /// Set by a bitcast whose fold waits on an unfilled slot: its target
    /// type, source type and source. The block's reader folds it once
    /// every slot is filled, as C++ folds when it materializes the value.
    pending_bitcast: Option<(TypeId, TypeId, ConstId)>,
    values: Vec<ValueRef>,
    pending_globals: Vec<(GlobalId, u32)>,
    pending_block_addresses: Vec<(ConstId, u32, u32)>,
    /// The function value and block number of each pending blockaddress,
    /// which the callbr upgrade compares before they resolve.
    block_address_targets: FastHashMap<ConstId, (u32, u32)>,
    /// The inline asm each callbr upgrade made, by original and new type:
    /// InlineAsm::get gives one constant for each.
    callbr_label_asms: FastHashMap<(ConstId, TypeId), ConstId>,
    pending_personalities: Vec<(FuncId, u32)>,
    pending_prefixes: Vec<(FuncId, u32)>,
    pending_prologues: Vec<(FuncId, u32)>,
    defined_functions: Vec<FuncId>,
    next_body: usize,
    attr_groups: FastHashMap<u64, (u32, Arc<Vec<Attribute>>)>,
    /// Attribute text comes from untrusted bitcode. `attr_text_hash_state`
    /// keys the text hash so an input cannot choose colliding bodies.
    attr_group_texts: FastHashMap<u64, AttrGroupBucket>,
    attr_text_hash_state: RandomState,
    /// The group of each shared function attribute list, kept with the list
    /// so that its address stays its own (see `list_attribute_group`).
    list_attr_groups: FastHashMap<usize, (Arc<Vec<Attribute>>, u32)>,
    attr_has_implicit_section: FastHashMap<usize, bool>,
    /// A function attribute list with `"implicit-section-name"`, by address,
    /// with that list kept alive, and the list without it.
    implicit_section_splits: FastHashMap<usize, (Arc<Vec<Attribute>>, ImplicitSectionSplit)>,
    /// `fill_pointer_type_attributes` results by attribute list, pointee and
    /// `sret` type. A wide group shared by many calls must be scanned once,
    /// not once per call.
    filled_pointer_attrs: FastHashMap<
        (usize, TypeId, Option<TypeId>),
        (Arc<Vec<Attribute>>, Option<Arc<Vec<Attribute>>>),
    >,
    /// Whether each shared parameter attribute list names a type attribute,
    /// so a wide group shared by many functions is scanned once.
    param_needs_fill: FastHashMap<usize, (Arc<Vec<Attribute>>, bool)>,
    /// `fix_legacy_param_attrs` results by list, pointee and `sret` type, so a
    /// wide list shared by many parameters is copied once.
    fixed_param_attrs: FastHashMap<(usize, Option<TypeId>, Option<TypeId>), Arc<Vec<Attribute>>>,
    /// The x86_intrcc upgrade of a shared first-parameter attribute list by
    /// pointee (`None`: the list already has byval), so many functions
    /// sharing a wide list are neither scanned nor copied once each.
    x86_byval_cache:
        FastHashMap<(usize, Option<TypeId>), (Arc<Vec<Attribute>>, Option<Arc<Vec<Attribute>>>)>,
    attr_lists: Vec<AttributeList>,
    /// `Module::debug_info_version`, computed once: every DISubprogram asks
    /// for it, and each scan walks every module flag.
    debug_info_version: Option<Option<u128>>,
    need_upgrade_to_dgve: bool,
    /// Per version 0 global variable: its expression (`variable_expression`).
    variable_expressions: FastHashMap<MetadataId, MetadataId>,
    cu_subprograms: Vec<(MetadataId, MetadataId)>,
    attr_budget: usize,
    metadata_budget: usize,
    operand_bundle_tags: Vec<String>,
    sync_scope_names: Vec<String>,
    metadata_ids: Vec<Option<MetadataId>>,
    /// Indices into `metadata_ids` that a reference reached before their
    /// record (BitcodeReaderMetadataList::ForwardReference).
    metadata_forward_refs: Vec<usize>,
    location_ids: FastHashMap<DebugLocation, MetadataId>,
    metadata_kinds: FastHashMap<u64, String>,
    next_metadata_id: u64,
    next_unnamed: u32,
    slot_symbols: Vec<Option<Symbol>>,
    block_slot_symbols: Vec<Option<Symbol>>,
    locals_scratch: Vec<LocalRef>,
    blocks_scratch: Vec<BlockId>,
    phi_predecessors: PhiPredecessors,
    // Short names are keyed exactly; longer names are hashed and verified.
    value_name_cache: [Option<(u64, Symbol)>; 256],
    long_value_name_cache: [Option<(u64, Symbol)>; 128],
    guid_list: Vec<u64>,
    /// A MODULE_CODE_GUIDLIST record was read, even an empty one.
    saw_guid_list: bool,
    /// A module-level value symbol table was read.
    saw_module_vst: bool,
    summary_modules: Vec<SummaryModule>,
    /// The position in `summary_modules` of each module id.
    summary_module_slots: FastHashMap<u64, u32>,
    summary_index: SummaryIndex,
    summary_value_guids: FastHashMap<u64, u64>,
    summary_flags: u64,
    summary_stack_ids: Vec<u64>,
    saw_module_strtab: bool,
    summary_type_ids: Vec<TypeIdSummary>,
    summary_type_id_vtables: Vec<TypeIdCompatibleVtable>,
    /// The position of each vtable name, so many vtable records do not each
    /// scan every earlier table.
    summary_type_id_vtable_index: FastHashMap<String, usize>,
    /// The function-slot attributes of each attribute list, so globals that
    /// share a wide list do not each scan it.
    function_attr_list_cache: FastHashMap<u64, Option<Arc<Vec<Attribute>>>>,
    /// The i1 type, once a comparison needed it.
    i1: Option<TypeId>,
    /// How many values the case ranges of old switches had so far.
    switch_range_values: u64,
}

impl Reader {
    #[cfg(test)]
    fn read_module(&mut self, block: Block) -> Result<()> {
        // Attribute groups can appear before the triple record. Scan it first
        // so AArch64 memory-target upgrades are decoded correctly.
        if self.module.target_triple.is_none() {
            for item in &block.items {
                if let Item::Record(record) = item
                    && record.code == MODULE_TRIPLE
                {
                    self.module.target_triple = Some(
                        bytes_to_utf8(&record.operands)
                            .ok_or_else(|| Error::bitcode("target triple is not valid UTF-8"))?,
                    );
                    break;
                }
            }
        }
        for item in &block.items {
            self.read_module_item(item)?;
        }
        Ok(())
    }

    /// The reader's ResolveDataLayout: upgrades and parses the layout before
    /// the first function needs it, once, or at the end of the module. Its
    /// error is DataLayout::parse's.
    fn resolve_data_layout(&mut self) -> Result<()> {
        if self.layout_resolved {
            return Ok(());
        }
        self.layout_resolved = true;
        let layout = llvm_rust_ir::canonicalize_data_layout(
            &self.layout,
            self.module.target_triple.as_deref(),
        );
        llvm_rust_ir::validate_data_layout(&layout).map_err(Error::bitcode)?;
        self.module
            .set_data_layout((!layout.is_empty()).then_some(layout));
        Ok(())
    }

    fn read_module_item(&mut self, item: &Item) -> Result<()> {
        match item {
            Item::Record(record) => match record.code {
                MODULE_TRIPLE if self.layout_resolved => {
                    return Err(Error::bitcode("target triple too late in module"));
                }
                MODULE_VERSION => {
                    self.module_version = record.operands.first().copied().unwrap_or(1);
                }
                MODULE_TRIPLE => {
                    self.module.target_triple = Some(
                        bytes_to_utf8(&record.operands)
                            .ok_or_else(|| Error::bitcode("target triple is not valid UTF-8"))?,
                    );
                }
                MODULE_DATALAYOUT => {
                    if self.layout_resolved {
                        return Err(Error::bitcode("datalayout too late in module"));
                    }
                    // A second record continues the first (convertToString).
                    let layout = bytes_to_utf8(&record.operands)
                        .ok_or_else(|| Error::bitcode("data layout is not valid UTF-8"))?;
                    self.layout.push_str(&layout);
                }
                MODULE_ASM => {
                    let text: Vec<u8> = record.operands.iter().map(|b| *b as u8).collect();
                    self.module.module_asm.push(llvm_rust_ir::ModuleAsm {
                        text,
                        target_features: self.asm_features.take(),
                        target_cpu: self.asm_cpu.take(),
                    });
                }
                MODULE_ASM_PROPERTY => {
                    let bytes: Vec<u8> = record.operands.iter().map(|b| *b as u8).collect();
                    let Some(sep) = bytes.iter().position(|b| *b == 0) else {
                        return Err(Error::bitcode("invalid module asm property"));
                    };
                    let key = String::from_utf8_lossy(&bytes[..sep]).into_owned();
                    let value = String::from_utf8_lossy(&bytes[sep + 1..]).into_owned();
                    match key.as_str() {
                        "target_features" => self.asm_features = Some(value),
                        "target_cpu" => self.asm_cpu = Some(value),
                        other => {
                            return Err(Error::bitcode(format!(
                                "unknown module asm property `{other}`"
                            )));
                        }
                    }
                }
                MODULE_SOURCE_FILENAME => {
                    self.module.source_filename = Some(
                        bytes_to_utf8(&record.operands)
                            .ok_or_else(|| Error::bitcode("source filename is not valid UTF-8"))?,
                    );
                }
                MODULE_SECTIONNAME => {
                    let name = bytes_to_utf8(&record.operands)
                        .ok_or_else(|| Error::bitcode("section name is not valid UTF-8"))?;
                    self.sections.push(Arc::from(name));
                }
                MODULE_GCNAME => {
                    let name = bytes_to_utf8(&record.operands)
                        .ok_or_else(|| Error::bitcode("GC name is not valid UTF-8"))?;
                    self.gc_names.push(name);
                }
                MODULE_COMDAT => self.read_comdat(record)?,
                MODULE_GLOBALVAR => {
                    let value = self.values.len();
                    self.read_global(record)?;
                    self.note_module_value_type_id(record, value);
                }
                MODULE_FUNCTION => {
                    self.resolve_data_layout()?;
                    let value = self.values.len();
                    self.read_function(record)?;
                    self.note_module_value_type_id(record, value);
                }
                MODULE_ALIAS | MODULE_IFUNC => {
                    let value = self.values.len();
                    if self.module_version <= 1 {
                        self.read_alias_v1(record)?
                    } else {
                        self.read_alias(record)?
                    }
                    self.note_module_value_type_id(record, value);
                }
                MODULE_ALIAS_OLD => {
                    let value = self.values.len();
                    self.read_alias_old(record)?;
                    self.note_module_value_type_id(record, value);
                }
                MODULE_CODE_GUIDLIST => {
                    self.saw_guid_list = true;
                    for pair in record.operands.as_chunks::<2>().0 {
                        self.guid_list.push((pair[0] << 32) | pair[1]);
                    }
                }
                _ => {}
            },
            Item::Block(child) => match child.id {
                PARAMATTR_GROUP_BLOCK => self.read_attr_groups(child)?,
                PARAMATTR_BLOCK => self.read_attr_lists(child)?,
                TYPE_BLOCK => self.read_types(child)?,
                CONSTANTS_BLOCK => {
                    self.read_constants(child, true)?;
                }
                OPERAND_BUNDLE_TAGS_BLOCK => self.read_operand_bundle_tags(child)?,
                SYNC_SCOPE_NAMES_BLOCK => self.read_sync_scope_names(child)?,
                METADATA_BLOCK => self.read_metadata_block(child, None)?,
                METADATA_KIND_BLOCK => self.read_metadata_kinds(child)?,
                FUNCTION_BLOCK => {
                    self.resolve_data_layout()?;
                    self.read_body(child)?;
                }
                USELIST_BLOCK => self.read_use_lists(child, None)?,
                VALUE_SYMTAB_BLOCK => self.read_module_vst(child)?,
                MODULE_STRTAB_BLOCK => self.read_module_strtab(child)?,
                GLOBALVAL_SUMMARY_BLOCK => self.read_summary(child, false)?,
                FULL_LTO_GLOBALVAL_SUMMARY_BLOCK => self.read_summary(child, true)?,
                _ => {}
            },
        }
        Ok(())
    }

    fn read_module_strtab(&mut self, block: &Block) -> Result<()> {
        self.saw_module_strtab = true;
        let mut last = None;
        for record in block.records() {
            match record.code {
                MST_CODE_ENTRY => {
                    let id = record.operands.first().copied().unwrap_or(u64::MAX);
                    let path = bytes_to_utf8(record.operands.slice(1..)?)
                        .ok_or_else(|| Error::bitcode("module path is not valid UTF-8"))?;
                    let index = self.summary_modules.len();
                    self.summary_module_slots.insert(id, index as u32);
                    self.summary_modules
                        .push(SummaryModule { path, hash: [0; 5] });
                    last = Some(index);
                }
                MST_CODE_HASH => {
                    let Some(index) = last else {
                        return Err(Error::bitcode("summary hash does not follow a path"));
                    };
                    if record.operands.len() != 5 {
                        return Err(Error::bitcode("invalid summary hash length"));
                    }
                    for (slot, value) in self.summary_modules[index]
                        .hash
                        .iter_mut()
                        .zip(&record.operands)
                    {
                        *slot = u32::try_from(*value)
                            .map_err(|_| Error::bitcode("summary hash is out of range"))?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn read_summary(&mut self, block: &Block, combined: bool) -> Result<()> {
        let combined = combined || self.saw_module_strtab;
        let mut version = 3u64;
        if !combined {
            self.add_named_summary_entries()?;
        }
        // A module's summary blocks add to one index.
        let SummaryIndex {
            mut entries,
            mut by_value,
            mut by_guid,
            mut block_count,
            scanned_values,
            ..
        } = std::mem::take(&mut self.summary_index);
        let mut pending_type_info = PendingTypeInfo::default();
        let mut pending_allocs: Vec<AllocInfo> = Vec::new();
        let mut pending_callsites: Vec<CallsiteInfo> = Vec::new();
        let mut last_function: Option<(usize, usize)> = None;

        for record in block.records() {
            let operands = &record.operands;
            match record.code {
                FS_VERSION => version = operands.first().copied().unwrap_or(0),
                // `ModuleSummaryIndex::setFlags` only sets bits.
                FS_FLAGS => self.summary_flags |= operands.first().copied().unwrap_or(0),
                FS_BLOCK_COUNT => {
                    block_count = block_count.wrapping_add(operands.first().copied().unwrap_or(0));
                }
                FS_VALUE_GUID => {
                    let value_id = operands.first().copied().unwrap_or(u64::MAX);
                    let value_guid = if version >= 11 {
                        (operands.get(1).copied().unwrap_or(0) << 32)
                            | operands.get(2).copied().unwrap_or(0)
                    } else {
                        operands.get(1).copied().unwrap_or(0)
                    };
                    self.summary_value_guids.insert(value_id, value_guid);
                    by_value.remove(&value_id);
                    self.summary_entry(&mut entries, &mut by_value, &mut by_guid, value_id)?;
                }
                FS_PERMODULE | FS_PERMODULE_PROFILE | FS_PERMODULE_RELBF => {
                    let value_id = operands.first().copied().unwrap_or(u64::MAX);
                    let raw_flags = operands.get(1).copied().unwrap_or(0);
                    let insts = operands.get(2).copied().unwrap_or(0);
                    let mut func_flags = 0;
                    let mut ref_start = 4;
                    let mut num_refs = operands.get(3).copied().unwrap_or(0);
                    let mut num_ro = 0;
                    let mut num_wo = 0;
                    if version >= 4 {
                        func_flags = operands.get(3).copied().unwrap_or(0);
                        num_refs = operands.get(4).copied().unwrap_or(0);
                        ref_start = 5;
                        if version >= 5 {
                            num_ro = operands.get(5).copied().unwrap_or(0);
                            ref_start = 6;
                            if version >= 7 {
                                num_wo = operands.get(6).copied().unwrap_or(0);
                                ref_start = 7;
                            }
                        }
                    }
                    let refs = self.summary_refs(
                        operands.get(ref_start..).unwrap_or(&[]),
                        num_refs,
                        num_ro,
                        num_wo,
                    )?;
                    let call_start = ref_start.saturating_add(num_refs as usize);
                    let calls = self.summary_calls(
                        operands.get(call_start..).unwrap_or(&[]),
                        record.code == FS_PERMODULE_PROFILE,
                        record.code == FS_PERMODULE_RELBF,
                    )?;
                    let index =
                        self.summary_entry(&mut entries, &mut by_value, &mut by_guid, value_id)?;
                    entries[index].summaries.push(ValueSummary {
                        module: 0,
                        flags: decode_summary_flags(raw_flags, version),
                        kind: SummaryKind::Function { insts },
                        refs,
                        func_flags,
                        calls,
                        allocs: std::mem::take(&mut pending_allocs),
                        callsites: std::mem::take(&mut pending_callsites),
                        type_tests: std::mem::take(&mut pending_type_info.type_tests),
                        type_test_assume_vcalls: std::mem::take(
                            &mut pending_type_info.type_test_assume_vcalls,
                        ),
                        type_checked_load_vcalls: std::mem::take(
                            &mut pending_type_info.type_checked_load_vcalls,
                        ),
                        type_test_assume_const_vcalls: std::mem::take(
                            &mut pending_type_info.type_test_assume_const_vcalls,
                        ),
                        type_checked_load_const_vcalls: std::mem::take(
                            &mut pending_type_info.type_checked_load_const_vcalls,
                        ),
                    });
                    last_function = Some((index, entries[index].summaries.len() - 1));
                }
                FS_PERMODULE_GLOBALVAR_INIT_REFS => {
                    let value_id = operands.first().copied().unwrap_or(u64::MAX);
                    let raw_flags = operands.get(1).copied().unwrap_or(0);
                    let var_flags = if version >= 5 {
                        operands.get(2).copied().unwrap_or(0)
                    } else {
                        0
                    };
                    let ref_start = if version >= 5 { 3 } else { 2 };
                    let refs = self.summary_refs(
                        operands.get(ref_start..).unwrap_or(&[]),
                        operands.len().saturating_sub(ref_start) as u64,
                        0,
                        0,
                    )?;
                    let index =
                        self.summary_entry(&mut entries, &mut by_value, &mut by_guid, value_id)?;
                    entries[index].summaries.push(ValueSummary {
                        module: 0,
                        flags: decode_summary_flags(raw_flags, version),
                        kind: SummaryKind::Variable {
                            readonly: var_flags & 1 != 0,
                            writeonly: var_flags & 2 != 0,
                            constant: var_flags & 4 != 0,
                            vcall_visibility: (var_flags >> 3) as u8,
                            vtable_funcs: Vec::new(),
                        },
                        refs,
                        func_flags: 0,
                        calls: Vec::new(),
                        allocs: Vec::new(),
                        callsites: Vec::new(),
                        type_tests: Vec::new(),
                        type_test_assume_vcalls: Vec::new(),
                        type_checked_load_vcalls: Vec::new(),
                        type_test_assume_const_vcalls: Vec::new(),
                        type_checked_load_const_vcalls: Vec::new(),
                    });
                }
                FS_PERMODULE_VTABLE_GLOBALVAR_INIT_REFS => {
                    let value_id = operands.first().copied().unwrap_or(u64::MAX);
                    let raw_flags = operands.get(1).copied().unwrap_or(0);
                    let var_flags = operands.get(2).copied().unwrap_or(0);
                    let num_refs = operands.get(3).copied().unwrap_or(0) as usize;
                    let refs =
                        self.summary_refs(operands.get(4..).unwrap_or(&[]), num_refs as u64, 0, 0)?;
                    let mut vtable_funcs = Vec::new();
                    let mut slot = 4 + num_refs;
                    while slot + 1 < operands.len() {
                        let callee = self.summary_guid(operands.at(slot)?)?;
                        let offset = operands.at(slot + 1)?;
                        vtable_funcs.push((callee, offset));
                        slot += 2;
                    }
                    let index =
                        self.summary_entry(&mut entries, &mut by_value, &mut by_guid, value_id)?;
                    entries[index].summaries.push(ValueSummary {
                        module: 0,
                        flags: decode_summary_flags(raw_flags, version),
                        kind: SummaryKind::Variable {
                            readonly: var_flags & 1 != 0,
                            writeonly: var_flags & 2 != 0,
                            constant: var_flags & 4 != 0,
                            vcall_visibility: (var_flags >> 3) as u8,
                            vtable_funcs,
                        },
                        refs,
                        func_flags: 0,
                        calls: Vec::new(),
                        allocs: Vec::new(),
                        callsites: Vec::new(),
                        type_tests: Vec::new(),
                        type_test_assume_vcalls: Vec::new(),
                        type_checked_load_vcalls: Vec::new(),
                        type_test_assume_const_vcalls: Vec::new(),
                        type_checked_load_const_vcalls: Vec::new(),
                    });
                }
                FS_ALIAS => {
                    let value_id = operands.first().copied().unwrap_or(u64::MAX);
                    let raw_flags = operands.get(1).copied().unwrap_or(0);
                    let aliasee_id = operands.get(2).copied().unwrap_or(u64::MAX);
                    let aliasee = self.summary_guid(aliasee_id).ok();
                    let index =
                        self.summary_entry(&mut entries, &mut by_value, &mut by_guid, value_id)?;
                    entries[index].summaries.push(ValueSummary {
                        module: 0,
                        flags: decode_summary_flags(raw_flags, version),
                        kind: SummaryKind::Alias { aliasee },
                        refs: Vec::new(),
                        func_flags: 0,
                        calls: Vec::new(),
                        allocs: Vec::new(),
                        callsites: Vec::new(),
                        type_tests: Vec::new(),
                        type_test_assume_vcalls: Vec::new(),
                        type_checked_load_vcalls: Vec::new(),
                        type_test_assume_const_vcalls: Vec::new(),
                        type_checked_load_const_vcalls: Vec::new(),
                    });
                }
                FS_COMBINED | FS_COMBINED_PROFILE => {
                    let value_id = operands.first().copied().unwrap_or(u64::MAX);
                    let module = self
                        .summary_module_slots
                        .get(&operands.get(1).copied().unwrap_or(0))
                        .copied()
                        .unwrap_or(UNKNOWN_SUMMARY_MODULE);
                    let raw_flags = operands.get(2).copied().unwrap_or(0);
                    let insts = operands.get(3).copied().unwrap_or(0);
                    let mut func_flags = 0;
                    let mut num_refs = operands.get(4).copied().unwrap_or(0);
                    let mut num_ro = 0;
                    let mut num_wo = 0;
                    let mut ref_start = 5;
                    if version >= 4 {
                        func_flags = operands.get(4).copied().unwrap_or(0);
                        ref_start = 6;
                        let mut num_refs_index = 5;
                        if version >= 5 {
                            ref_start = 7;
                            if version >= 6 {
                                num_refs_index = 6;
                                ref_start = 8;
                                if version >= 7 {
                                    ref_start = 9;
                                    num_wo = operands.get(8).copied().unwrap_or(0);
                                }
                            }
                            num_ro = operands.get(ref_start - 2).copied().unwrap_or(0);
                        }
                        num_refs = operands.get(num_refs_index).copied().unwrap_or(0);
                    }
                    let refs = self.summary_refs(
                        operands.get(ref_start..).unwrap_or(&[]),
                        num_refs,
                        num_ro,
                        num_wo,
                    )?;
                    let call_start = ref_start.saturating_add(num_refs as usize);
                    let calls = self.summary_calls(
                        operands.get(call_start..).unwrap_or(&[]),
                        record.code == FS_COMBINED_PROFILE,
                        false,
                    )?;
                    let index =
                        self.summary_entry(&mut entries, &mut by_value, &mut by_guid, value_id)?;
                    entries[index].summaries.push(ValueSummary {
                        module,
                        flags: decode_summary_flags(raw_flags, version),
                        kind: SummaryKind::Function { insts },
                        refs,
                        func_flags,
                        calls,
                        allocs: std::mem::take(&mut pending_allocs),
                        callsites: std::mem::take(&mut pending_callsites),
                        type_tests: std::mem::take(&mut pending_type_info.type_tests),
                        type_test_assume_vcalls: std::mem::take(
                            &mut pending_type_info.type_test_assume_vcalls,
                        ),
                        type_checked_load_vcalls: std::mem::take(
                            &mut pending_type_info.type_checked_load_vcalls,
                        ),
                        type_test_assume_const_vcalls: std::mem::take(
                            &mut pending_type_info.type_test_assume_const_vcalls,
                        ),
                        type_checked_load_const_vcalls: std::mem::take(
                            &mut pending_type_info.type_checked_load_const_vcalls,
                        ),
                    });
                    last_function = Some((index, entries[index].summaries.len() - 1));
                }
                FS_COMBINED_GLOBALVAR_INIT_REFS => {
                    let value_id = operands.first().copied().unwrap_or(u64::MAX);
                    let module = self
                        .summary_module_slots
                        .get(&operands.get(1).copied().unwrap_or(0))
                        .copied()
                        .unwrap_or(UNKNOWN_SUMMARY_MODULE);
                    let raw_flags = operands.get(2).copied().unwrap_or(0);
                    let (var_flags, ref_start) = if version >= 5 {
                        (operands.get(3).copied().unwrap_or(0), 4)
                    } else {
                        (0, 3)
                    };
                    let refs = self.summary_refs(
                        operands.get(ref_start..).unwrap_or(&[]),
                        operands.len().saturating_sub(ref_start) as u64,
                        0,
                        0,
                    )?;
                    let index =
                        self.summary_entry(&mut entries, &mut by_value, &mut by_guid, value_id)?;
                    entries[index].summaries.push(ValueSummary {
                        module,
                        flags: decode_summary_flags(raw_flags, version),
                        kind: SummaryKind::Variable {
                            readonly: var_flags & 1 != 0,
                            writeonly: var_flags & 2 != 0,
                            constant: var_flags & 4 != 0,
                            vcall_visibility: (var_flags >> 3) as u8,
                            vtable_funcs: Vec::new(),
                        },
                        refs,
                        func_flags: 0,
                        calls: Vec::new(),
                        allocs: Vec::new(),
                        callsites: Vec::new(),
                        type_tests: Vec::new(),
                        type_test_assume_vcalls: Vec::new(),
                        type_checked_load_vcalls: Vec::new(),
                        type_test_assume_const_vcalls: Vec::new(),
                        type_checked_load_const_vcalls: Vec::new(),
                    });
                }
                FS_COMBINED_ALIAS => {
                    let value_id = operands.first().copied().unwrap_or(u64::MAX);
                    let module = self
                        .summary_module_slots
                        .get(&operands.get(1).copied().unwrap_or(0))
                        .copied()
                        .unwrap_or(UNKNOWN_SUMMARY_MODULE);
                    let raw_flags = operands.get(2).copied().unwrap_or(0);
                    let aliasee_id = operands.get(3).copied().unwrap_or(u64::MAX);
                    let aliasee = self.summary_guid(aliasee_id).ok();
                    let index =
                        self.summary_entry(&mut entries, &mut by_value, &mut by_guid, value_id)?;
                    entries[index].summaries.push(ValueSummary {
                        module,
                        flags: decode_summary_flags(raw_flags, version),
                        kind: SummaryKind::Alias { aliasee },
                        refs: Vec::new(),
                        func_flags: 0,
                        calls: Vec::new(),
                        allocs: Vec::new(),
                        callsites: Vec::new(),
                        type_tests: Vec::new(),
                        type_test_assume_vcalls: Vec::new(),
                        type_checked_load_vcalls: Vec::new(),
                        type_test_assume_const_vcalls: Vec::new(),
                        type_checked_load_const_vcalls: Vec::new(),
                    });
                }
                FS_TYPE_TESTS => pending_type_info.type_tests.extend_from_slice(operands),
                FS_TYPE_TEST_ASSUME_VCALLS => {
                    for pair in operands.as_chunks::<2>().0 {
                        pending_type_info
                            .type_test_assume_vcalls
                            .push((pair[0], pair[1]));
                    }
                }
                FS_TYPE_CHECKED_LOAD_VCALLS => {
                    for pair in operands.as_chunks::<2>().0 {
                        pending_type_info
                            .type_checked_load_vcalls
                            .push((pair[0], pair[1]));
                    }
                }
                FS_TYPE_TEST_ASSUME_CONST_VCALL => {
                    if operands.len() >= 2 {
                        pending_type_info.type_test_assume_const_vcalls.push((
                            operands.at(0)?,
                            operands.at(1)?,
                            operands.slice(2..)?.to_vec(),
                        ));
                    }
                }
                FS_TYPE_CHECKED_LOAD_CONST_VCALL => {
                    if operands.len() >= 2 {
                        pending_type_info.type_checked_load_const_vcalls.push((
                            operands.at(0)?,
                            operands.at(1)?,
                            operands.slice(2..)?.to_vec(),
                        ));
                    }
                }
                FS_STACK_IDS => {
                    self.summary_stack_ids.clear();
                    if version <= 11 {
                        self.summary_stack_ids.extend_from_slice(operands);
                    } else {
                        for pair in operands.as_chunks::<2>().0 {
                            self.summary_stack_ids.push((pair[0] << 32) | pair[1]);
                        }
                    }
                }
                FS_COMBINED_CALLSITE_INFO => {
                    if operands.len() >= 3 {
                        let num_stack_ids = operands.at(1)? as usize;
                        let num_versions = operands.at(2)? as usize;
                        let available = operands.len().saturating_sub(3);
                        if num_stack_ids
                            .checked_add(num_versions)
                            .is_none_or(|count| count > available)
                        {
                            return Err(Error::bitcode(
                                "callsite summary counts exceed the record",
                            ));
                        }
                        let mut cursor = 3;
                        let mut stack_ids = Vec::with_capacity(num_stack_ids);
                        for _ in 0..num_stack_ids {
                            let index = operands.get(cursor).copied().unwrap_or(0) as usize;
                            stack_ids.push(self.summary_stack_ids.get(index).copied().unwrap_or(0));
                            cursor += 1;
                        }
                        let mut clones = Vec::with_capacity(num_versions);
                        for _ in 0..num_versions {
                            clones.push(operands.get(cursor).copied().unwrap_or(0));
                            cursor += 1;
                        }
                        let callee = if operands.at(0)? == 0 {
                            None
                        } else {
                            Some(self.summary_guid(operands.at(0)?)?)
                        };
                        let info = CallsiteInfo {
                            callee,
                            clones,
                            stack_ids,
                        };
                        if version >= 13 {
                            if let Some((entry, summary)) = last_function {
                                entries[entry].summaries[summary].callsites.push(info);
                            }
                        } else {
                            pending_callsites.push(info);
                        }
                    }
                }
                FS_COMBINED_ALLOC_INFO | FS_COMBINED_ALLOC_INFO_NO_CONTEXT => {
                    if operands.len() >= 2 {
                        let num_mibs = operands.at(0)? as usize;
                        let num_versions = operands.at(1)? as usize;
                        let available = operands.len().saturating_sub(2);
                        if num_mibs > available || num_versions > available.saturating_sub(num_mibs)
                        {
                            return Err(Error::bitcode("alloc summary counts exceed the record"));
                        }
                        let mut cursor = 2;
                        let mut mibs = Vec::with_capacity(num_mibs);
                        for _ in 0..num_mibs {
                            let alloc_type =
                                u8::try_from(operands.get(cursor).copied().unwrap_or(0))
                                    .unwrap_or(0);
                            cursor += 1;
                            let mut stack_ids = Vec::new();
                            if record.code == FS_COMBINED_ALLOC_INFO {
                                let count = operands.get(cursor).copied().unwrap_or(0) as usize;
                                cursor += 1;
                                if count > operands.len().saturating_sub(cursor) {
                                    return Err(Error::bitcode(
                                        "alloc stack id count exceeds the record",
                                    ));
                                }
                                for _ in 0..count {
                                    let index = operands.get(cursor).copied().unwrap_or(0) as usize;
                                    stack_ids.push(
                                        self.summary_stack_ids.get(index).copied().unwrap_or(0),
                                    );
                                    cursor += 1;
                                }
                            }
                            mibs.push(MibInfo {
                                alloc_type,
                                stack_ids,
                            });
                        }
                        let mut versions = Vec::with_capacity(num_versions);
                        for _ in 0..num_versions {
                            versions.push(
                                u8::try_from(operands.get(cursor).copied().unwrap_or(0))
                                    .unwrap_or(0),
                            );
                            cursor += 1;
                        }
                        let info = AllocInfo { versions, mibs };
                        if version >= 13 {
                            if let Some((entry, summary)) = last_function {
                                entries[entry].summaries[summary].allocs.push(info);
                            }
                        } else {
                            pending_allocs.push(info);
                        }
                    }
                }
                FS_TYPE_ID_METADATA => self.read_type_id_vtable(operands)?,
                FS_TYPE_ID => self.read_type_id(operands)?,
                _ => {}
            }
        }
        self.summary_index = SummaryIndex {
            entries,
            by_value,
            by_guid,
            block_count,
            scanned_values,
            combined: Some(combined),
        };
        Ok(())
    }

    /// Gives every named global and function read since the last call an entry
    /// in the index, as C++ does at each one's record.
    fn add_named_summary_entries(&mut self) -> Result<()> {
        let mut index = std::mem::take(&mut self.summary_index);
        for value in index.scanned_values..self.values.len() {
            let name = match self.values[value] {
                ValueRef::Global(id) => self.module.globals[id].name,
                ValueRef::Function(id) => self.module.functions[id].name,
                ValueRef::Constant(_) => continue,
            };
            if !self.module.name(name).is_empty() {
                self.summary_entry(
                    &mut index.entries,
                    &mut index.by_value,
                    &mut index.by_guid,
                    value as u64,
                )?;
            }
        }
        index.scanned_values = self.values.len();
        self.summary_index = index;
        Ok(())
    }

    /// Gives the module the index its summary blocks filled, with the modules
    /// of a combined index sorted by path.
    fn finish_summary(&mut self) -> Result<()> {
        if self.summary_index.combined == Some(false) {
            self.add_named_summary_entries()?;
        }
        let index = std::mem::take(&mut self.summary_index);
        let Some(combined) = index.combined else {
            return Ok(());
        };
        let mut entries = index.entries;
        let modules = if combined {
            let modules = std::mem::take(&mut self.summary_modules);
            let mut sorted: Vec<(u32, SummaryModule)> = (0..).zip(modules).collect();
            sorted.sort_by(|a, b| a.1.path.cmp(&b.1.path));
            let mut positions = vec![0; sorted.len()];
            for (position, (slot, _)) in (0..).zip(&sorted) {
                positions[*slot as usize] = position;
            }
            for summary in entries.iter_mut().flat_map(|entry| &mut entry.summaries) {
                if let Some(position) = positions.get(summary.module as usize) {
                    summary.module = *position;
                }
            }
            sorted.into_iter().map(|(_, module)| module).collect()
        } else {
            vec![SummaryModule::default()]
        };
        self.module.summary = Some(ModuleSummary {
            modules,
            flags: self.summary_flags,
            block_count: index.block_count,
            entries,
            type_ids: std::mem::take(&mut self.summary_type_ids),
            type_id_vtables: std::mem::take(&mut self.summary_type_id_vtables),
            combined,
        });
        Ok(())
    }

    fn summary_entry(
        &self,
        entries: &mut Vec<GlobalSummary>,
        by_value: &mut FastHashMap<u64, usize>,
        by_guid: &mut FastHashMap<u64, usize>,
        value_id: u64,
    ) -> Result<usize> {
        if let Some(index) = by_value.get(&value_id).copied() {
            return Ok(index);
        }
        let value_guid = self.summary_guid(value_id)?;
        let name = self.summary_name(value_id);
        let index = if let Some(index) = by_guid.get(&value_guid).copied() {
            index
        } else {
            entries.push(GlobalSummary {
                guid: value_guid,
                name: None,
                summaries: Vec::new(),
            });
            let index = entries.len() - 1;
            by_guid.insert(value_guid, index);
            index
        };
        if entries[index].name.is_none() {
            entries[index].name = name;
        }
        by_value.insert(value_id, index);
        Ok(index)
    }

    fn summary_guid(&self, value_id: u64) -> Result<u64> {
        if let Some(value_guid) = self.summary_value_guids.get(&value_id).copied() {
            return Ok(value_guid);
        }
        let index = usize::try_from(value_id)
            .map_err(|_| Error::bitcode("summary value id is out of range"))?;
        let source = self.module.source_filename.as_deref();
        let (name, linkage) = match self.values.get(index).copied() {
            Some(ValueRef::Global(id)) => {
                let global = &self.module.globals[id];
                (global.name, global.linkage)
            }
            Some(ValueRef::Function(id)) => {
                let function = &self.module.functions[id];
                (function.name, function.linkage)
            }
            _ => return Err(Error::bitcode("summary refers to an unknown value")),
        };
        if let Some(value_guid) = self
            .guid_list
            .get(index)
            .copied()
            .filter(|value| *value != 0)
        {
            return Ok(value_guid);
        }
        Ok(global_guid(self.module.name(name), linkage, source))
    }

    fn summary_name(&self, value_id: u64) -> Option<Symbol> {
        // `FS_VALUE_GUID` gives a value a GUID without a name.
        if self.summary_value_guids.contains_key(&value_id) {
            return None;
        }
        let index = usize::try_from(value_id).ok()?;
        match self.values.get(index).copied()? {
            ValueRef::Global(id) => Some(self.module.globals[id].name),
            ValueRef::Function(id) => Some(self.module.functions[id].name),
            _ => None,
        }
    }

    fn summary_refs(
        &self,
        record: &[u64],
        count: u64,
        readonly_count: u64,
        writeonly_count: u64,
    ) -> Result<Vec<SummaryRef>> {
        let count = usize::try_from(count)
            .unwrap_or(usize::MAX)
            .min(record.len());
        let mut refs = Vec::with_capacity(count);
        for value_id in &record[..count] {
            refs.push(SummaryRef {
                guid: self.summary_guid(*value_id)?,
                kind: RefKind::Normal,
            });
        }
        let writeonly_count = usize::try_from(writeonly_count)
            .unwrap_or(0)
            .min(refs.len());
        let readonly_count = usize::try_from(readonly_count)
            .unwrap_or(0)
            .min(refs.len() - writeonly_count);
        let total = refs.len();
        let readonly_start = total - writeonly_count - readonly_count;
        let readonly_end = total - writeonly_count;
        for reference in &mut refs[readonly_start..readonly_end] {
            reference.kind = RefKind::ReadOnly;
        }
        for reference in &mut refs[readonly_end..] {
            reference.kind = RefKind::WriteOnly;
        }
        Ok(refs)
    }

    fn summary_calls(
        &self,
        record: &[u64],
        profile: bool,
        relbf: bool,
    ) -> Result<Vec<SummaryCall>> {
        let mut calls = Vec::new();
        let mut index = 0;
        while index < record.len() {
            let guid = self.summary_guid(record[index])?;
            index += 1;
            let mut hotness = 0;
            let mut tail = false;
            if profile && index < record.len() {
                let flags = record[index];
                index += 1;
                hotness = (flags & 7) as u8;
                tail = flags & 8 != 0;
            } else if relbf && index < record.len() {
                let flags = record[index];
                index += 1;
                tail = flags & (1 << 28) != 0;
            }
            calls.push(SummaryCall {
                guid,
                hotness,
                tail,
            });
        }
        Ok(calls)
    }

    fn strtab_string(&self, operands: &[u64], index: usize) -> Result<String> {
        let offset = usize::try_from(operands.get(index).copied().unwrap_or(u64::MAX))
            .map_err(|_| Error::bitcode("summary string offset is out of range"))?;
        let length = usize::try_from(operands.get(index + 1).copied().unwrap_or(u64::MAX))
            .map_err(|_| Error::bitcode("summary string length is out of range"))?;
        let bytes = self
            .strtab
            .get(offset..offset.saturating_add(length))
            .ok_or_else(|| Error::bitcode("summary string is out of range"))?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn read_type_id_vtable(&mut self, operands: &[u64]) -> Result<()> {
        let name = self.strtab_string(operands, 0)?;
        let mut slot = 2;
        while slot + 1 < operands.len() {
            let offset = operands.at(slot)?;
            let value_guid = self.summary_guid(operands.at(slot + 1)?)?;
            let table = match self.summary_type_id_vtable_index.get(&name).copied() {
                Some(index) => &mut self.summary_type_id_vtables[index],
                None => {
                    let index = self.summary_type_id_vtables.len();
                    self.summary_type_id_vtables.push(TypeIdCompatibleVtable {
                        guid: guid(&name),
                        name: name.clone(),
                        entries: Vec::new(),
                    });
                    self.summary_type_id_vtable_index
                        .insert(name.clone(), index);
                    &mut self.summary_type_id_vtables[index]
                }
            };
            table.entries.push((offset, value_guid));
            slot += 2;
        }
        Ok(())
    }

    fn read_type_id(&mut self, operands: &[u64]) -> Result<()> {
        if operands.len() < 8 {
            return Err(Error::bitcode("truncated type id summary"));
        }
        let name = self.strtab_string(operands, 0)?;
        let mut type_id = TypeIdSummary {
            guid: guid(&name),
            name,
            kind: u8::try_from(operands.at(2)?).unwrap_or(0),
            size_m1_bit_width: operands.at(3)?,
            align_log2: operands.at(4)?,
            size_m1: operands.at(5)?,
            bit_mask: operands.at(6)?,
            inline_bits: operands.at(7)?,
            wpd: Vec::new(),
        };
        let mut slot = 8;
        while slot < operands.len() {
            let offset = operands.at(slot)?;
            let kind = u8::try_from(operands.get(slot + 1).copied().unwrap_or(0)).unwrap_or(0);
            let single_impl_name = if kind == 1 {
                Some(self.strtab_string(operands, slot + 2)?)
            } else {
                None
            };
            slot += 4;
            let by_arg_count = operands.get(slot).copied().unwrap_or(0);
            slot += 1;
            let mut by_arg = Vec::new();
            for _ in 0..by_arg_count {
                let arg_count = operands.get(slot).copied().unwrap_or(0);
                slot += 1;
                let args = operands
                    .get(slot..slot.saturating_add(arg_count as usize))
                    .unwrap_or(&[])
                    .to_vec();
                slot = slot.saturating_add(arg_count as usize);
                let by_arg_kind =
                    u8::try_from(operands.get(slot).copied().unwrap_or(0)).unwrap_or(0);
                let info = operands.get(slot + 1).copied().unwrap_or(0);
                let byte = operands.get(slot + 2).copied().unwrap_or(0);
                let bit = operands.get(slot + 3).copied().unwrap_or(0);
                slot += 4;
                by_arg.push(WpdByArg {
                    args,
                    kind: by_arg_kind,
                    info,
                    byte,
                    bit,
                });
            }
            type_id.wpd.push(WpdResolution {
                offset,
                kind,
                single_impl_name,
                by_arg,
            });
        }
        self.summary_type_ids.push(type_id);
        Ok(())
    }

    fn read_attr_groups(&mut self, block: &Block) -> Result<()> {
        let mut named_types = Vec::new();
        for record in block.records() {
            if record.code != PARAMATTR_GRP_CODE_ENTRY {
                continue;
            }
            let (group, index, mut attrs) = decode_attribute_group(
                record,
                &self.module.types,
                &self.types,
                self.module.target_triple.as_deref(),
                &mut named_types,
            )?;
            for (text, ty) in named_types.drain(..) {
                self.module.register_attribute_type(text, ty);
            }
            deduplicate_attributes(&mut attrs);
            self.attr_budget = self
                .attr_budget
                .checked_sub(attrs.len())
                .ok_or_else(|| Error::bitcode("attribute groups exceed the input size budget"))?;
            self.attr_groups.insert(group, (index, Arc::new(attrs)));
        }
        Ok(())
    }

    fn read_attr_lists(&mut self, block: &Block) -> Result<()> {
        for record in block.records() {
            if record.code == 1 {
                let mut list: Vec<(u32, Arc<Vec<Attribute>>)> = Vec::new();
                for pair in record.operands.chunks(2) {
                    let [index, encoded] = pair else {
                        continue;
                    };
                    let attrs = decode_legacy_attribute_bits(*encoded);
                    if !attrs.is_empty() {
                        list.push((*index as u32, Arc::new(attrs)));
                    }
                }
                self.seed_attr_groups(&list)?;
                self.attr_lists.push(Arc::new(list));
                continue;
            }
            if record.code != PARAMATTR_CODE_ENTRY {
                continue;
            }
            let mut list: Vec<(u32, Arc<Vec<Attribute>>)> = Vec::new();
            let mut positions: FastHashMap<u32, usize> = FastHashMap::default();
            let mut merged_slots: HashSet<u32> = HashSet::new();
            let mut pending: FastHashMap<usize, Vec<Arc<Vec<Attribute>>>> = FastHashMap::default();
            for group in &record.operands {
                let (index, attrs) =
                    self.attr_groups.get(group).cloned().ok_or_else(|| {
                        Error::bitcode(format!("unknown attribute group {group}"))
                    })?;
                let Some(&position) = positions.get(&index) else {
                    positions.insert(index, list.len());
                    list.push((index, attrs));
                    continue;
                };
                if attrs.is_empty()
                    || (Arc::ptr_eq(&list[position].1, &attrs) && !pending.contains_key(&position))
                {
                    continue;
                }
                pending.entry(position).or_default().push(attrs);
            }
            for (position, incoming) in pending {
                let incoming: Vec<&[Attribute]> =
                    incoming.iter().map(|attrs| attrs.as_slice()).collect();
                let index = list[position].0;
                let target = Arc::make_mut(&mut list[position].1);
                let target_len = target.len();
                merge_attribute_slices(target, &incoming);
                let charge = if merged_slots.insert(index) {
                    target.len()
                } else {
                    target.len().saturating_sub(target_len)
                };
                self.attr_budget = self.attr_budget.checked_sub(charge).ok_or_else(|| {
                    Error::bitcode("merged attribute lists exceed the input size budget")
                })?;
            }
            self.seed_attr_groups(&list)?;
            self.attr_lists.push(Arc::new(list));
        }
        Ok(())
    }

    fn seed_attr_groups(&mut self, list: &[(u32, Arc<Vec<Attribute>>)]) -> Result<()> {
        for (index, attrs) in list {
            if *index == u32::MAX && !attrs.is_empty() {
                self.list_attribute_group(attrs)?;
            }
        }
        Ok(())
    }

    fn set_function_param_pointees(&mut self, id: FuncId, pointees: Vec<Option<TypeId>>) {
        let index = id.index();
        if self.function_param_pointee_presence.len() <= index {
            self.function_param_pointee_presence
                .resize(index + 1, false);
        }
        self.function_param_pointee_presence[index] = true;
        if !pointees.is_empty() {
            self.function_param_pointees.insert(id, pointees);
        }
    }

    fn has_function_param_pointees(&self, id: FuncId) -> bool {
        self.function_param_pointee_presence
            .get(id.index())
            .copied()
            .unwrap_or(false)
    }

    fn attribute_group(&mut self, attrs: &[Attribute]) -> Result<u32> {
        self.attribute_group_with_arc(attrs, Some(Arc::new(attrs.to_vec())))
    }

    fn attribute_group_with_arc(
        &mut self,
        attrs: &[Attribute],
        attributes: Option<Arc<Vec<Attribute>>>,
    ) -> Result<u32> {
        let capacity = attrs.iter().map(|attr| attr.0.len() + 1).sum();
        let mut text = String::with_capacity(capacity);
        for attr in attrs.iter() {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(attr.0.trim());
        }
        let hash = attribute_text_hash(&self.attr_text_hash_state, &text);
        if let Some(bucket) = self.attr_group_texts.get(&hash) {
            match bucket {
                AttrGroupBucket::One(group) => {
                    if self.module.attr_group_text(*group) == Some(text.as_str()) {
                        return Ok(*group);
                    }
                }
                AttrGroupBucket::Many(groups) => {
                    for &group in groups {
                        if self.module.attr_group_text(group) == Some(text.as_str()) {
                            return Ok(group);
                        }
                    }
                }
            }
        }
        let group = u32::try_from(self.module.attr_groups().len())
            .map_err(|_| Error::bitcode("too many attribute groups"))?;
        self.module
            .push_attr_group_with_parts(group, text, None, attributes);
        match self.attr_group_texts.entry(hash) {
            Entry::Vacant(entry) => {
                entry.insert(AttrGroupBucket::One(group));
            }
            Entry::Occupied(mut entry) => match entry.get_mut() {
                AttrGroupBucket::One(existing) => {
                    let existing = *existing;
                    *entry.get_mut() = AttrGroupBucket::Many(vec![existing, group]);
                }
                AttrGroupBucket::Many(groups) => groups.push(group),
            },
        }
        Ok(group)
    }

    /// `attribute_group` for a list that many functions share: the text is
    /// joined once per list, not once per function.
    /// Sets a function's attribute list. Like C++ `UpgradeFunctionAttributes`,
    /// an `"implicit-section-name"` attribute becomes the function's section.
    fn set_function_attrs(
        &mut self,
        function: &mut Function,
        attrs: &Arc<Vec<Attribute>>,
    ) -> Result<()> {
        // The module and reader caches each hold one reference. More
        // means a function already shares this list, where the map pays.
        let implicit_section = if Arc::strong_count(attrs) <= 3 {
            attrs
                .iter()
                .any(|attr| attr.0.starts_with("\"implicit-section-name\"=\""))
        } else {
            *self
                .attr_has_implicit_section
                .entry(Arc::as_ptr(attrs) as usize)
                .or_insert_with(|| {
                    attrs
                        .iter()
                        .any(|attr| attr.0.starts_with("\"implicit-section-name\"=\""))
                })
        };
        if !implicit_section {
            // Functions share the list: neither copy it nor join its text
            // per function.
            function.attrs = Arc::clone(attrs);
            if !attrs.is_empty() {
                function.set_attr_group(Some(self.list_attribute_group(attrs)?));
            }
            return Ok(());
        }
        // Many functions can share one list: strip the section,
        // build the list and join its text once per list, not
        // once per function.
        let key = Arc::as_ptr(attrs) as usize;
        let split = match self.implicit_section_splits.get(&key) {
            Some(split) => split.clone(),
            None => {
                let mut section = None;
                let stripped: Vec<Attribute> = attrs
                    .iter()
                    .filter(|attr| {
                        if let Some(value) = attr
                            .0
                            .strip_prefix("\"implicit-section-name\"=\"")
                            .and_then(|rest| rest.strip_suffix('"'))
                        {
                            section = Some(Arc::<str>::from(value));
                            false
                        } else {
                            true
                        }
                    })
                    .cloned()
                    .collect();
                let stripped = Arc::new(stripped);
                let group = if stripped.is_empty() {
                    None
                } else {
                    Some(self.list_attribute_group(&stripped)?)
                };
                let split = ImplicitSectionSplit {
                    attrs: stripped,
                    section,
                    group,
                };
                // The entry keeps `attrs` alive, so its address
                // stays its own.
                self.implicit_section_splits
                    .insert(key, (Arc::clone(attrs), split.clone()));
                (Arc::clone(attrs), split)
            }
        }
        .1;
        if let Some(section) = split.section {
            function.set_section(Some(section));
        }
        function.attrs = split.attrs;
        if let Some(group) = split.group {
            function.set_attr_group(Some(group));
        }
        Ok(())
    }

    fn list_attribute_group(&mut self, attrs: &Arc<Vec<Attribute>>) -> Result<u32> {
        // A list reaches this function once from its function and once while
        // seeding the group table; cache by address so its text is joined once.
        let key = Arc::as_ptr(attrs) as usize;
        if let Some((_, group)) = self.list_attr_groups.get(&key) {
            return Ok(*group);
        }
        let group = self.attribute_group_with_arc(attrs, Some(Arc::clone(attrs)))?;
        self.list_attr_groups
            .insert(key, (Arc::clone(attrs), group));
        Ok(group)
    }

    fn attribute_list(&self, id: u64) -> Result<AttributeList> {
        if id == 0 {
            return Ok(Arc::new(Vec::new()));
        }
        let index =
            usize::try_from(id - 1).map_err(|_| Error::bitcode("attribute list index overflow"))?;
        self.attr_lists
            .get(index)
            .cloned()
            .ok_or_else(|| Error::bitcode(format!("unknown attribute list {id}")))
    }

    fn function_attributes_in_list(&mut self, id: u64) -> Result<Option<Arc<Vec<Attribute>>>> {
        if id == 0 {
            return Ok(None);
        }
        if let Some(cached) = self.function_attr_list_cache.get(&id) {
            return Ok(cached.clone());
        }
        let attrs = self
            .attribute_list(id)?
            .iter()
            .find(|(index, _)| *index == u32::MAX)
            .map(|(_, attrs)| Arc::clone(attrs))
            .filter(|attrs| !attrs.is_empty());
        self.function_attr_list_cache.insert(id, attrs.clone());
        Ok(attrs)
    }

    /// Declares the named structs of a type table that has references to later
    /// types, so that `type_at` finds them: only a named struct can be
    /// referred to before its record.
    fn declare_forward_structs(&mut self, records: &[&Record]) -> Result<()> {
        let refers_forward = |(slot, record): (usize, &&Record)| {
            let (skip, take) = Self::type_operands(record);
            let mut types = record.operands.iter().skip(skip).take(take);
            types.any(|&ty| ty >= slot as u64)
        };
        let slots = records
            .iter()
            .filter(|record| Self::takes_type_slot(record));
        if !slots.enumerate().any(refers_forward) {
            return Ok(());
        }
        let mut slot = 0;
        let mut name = None;
        let mut unnamed_struct = 0;
        for record in records {
            if record.code == TYPE_STRUCT_NAME {
                let part = bytes_to_utf8(&record.operands)
                    .ok_or_else(|| Error::bitcode("type name is not valid UTF-8"))?;
                name.get_or_insert_with(String::new).push_str(&part);
            }
            if matches!(record.code, TYPE_STRUCT_NAMED | TYPE_OPAQUE) {
                let name = name.take().unwrap_or_else(|| {
                    unnamed_struct += 1;
                    Self::unnamed_struct_name(unnamed_struct - 1)
                });
                let id = self.module.types.named(&name);
                self.forward_structs.insert(slot, id);
            } else if record.code == TYPE_TARGET_TYPE {
                name = None;
            }
            slot += usize::from(Self::takes_type_slot(record));
        }
        Ok(())
    }

    /// Whether a record of the type table defines the type of the next slot.
    fn takes_type_slot(record: &Record) -> bool {
        !matches!(record.code, TYPE_NUMENTRY | TYPE_STRUCT_NAME)
    }

    /// The operands of a type record that are types: how many to skip, and at
    /// most how many to take.
    fn type_operands(record: &Record) -> (usize, usize) {
        match record.code {
            TYPE_POINTER => (0, 1),
            TYPE_FUNCTION_OLD => (2, usize::MAX),
            TYPE_FUNCTION | TYPE_STRUCT_ANON | TYPE_STRUCT_NAMED => (1, usize::MAX),
            TYPE_ARRAY | TYPE_VECTOR => (1, 1),
            TYPE_TARGET_TYPE => (
                1,
                record.operands.first().map_or(0, |&count| count as usize),
            ),
            _ => (0, 0),
        }
    }

    fn unnamed_struct_name(index: usize) -> String {
        format!("{}{index}", llvm_rust_ir::UNNAMED_TYPE_PREFIX)
    }

    /// `ContainedTypeIDs` of the type table, for typed-pointer bitcode. Each
    /// record that defines a type is the next slot, as in C++.
    fn note_old_type_ids(&mut self, records: &[&Record]) {
        if !records.iter().any(|record| record.code == TYPE_POINTER) {
            return;
        }
        let ids = &mut self.old_type_ids;
        let mut slot = 0u32;
        for record in records {
            if !Self::takes_type_slot(record) {
                continue;
            }
            let (skip, take) = Self::type_operands(record);
            let children: Box<[u32]> = record
                .operands
                .iter()
                .skip(skip)
                .take(take)
                .map(|id| u32::try_from(*id).unwrap_or(NO_TYPE_ID))
                .collect();
            if !children.is_empty() {
                ids.contained.insert(slot, children);
            }
            slot += 1;
        }
        // The slots must be the reader's: otherwise keep nothing, and the
        // records that need an element type fail rather than guess.
        ids.enabled = slot as usize == self.types.len();
        if !ids.enabled {
            ids.contained = FastHashMap::default();
        }
    }

    /// The type of type ID `id`: a type-table slot or a virtual ID.
    fn old_type_id_type(&self, id: u32) -> Option<TypeId> {
        let index = id as usize;
        match self.types.get(index) {
            Some(&ty) => (ty != INVALID_TYPE).then_some(ty),
            None => self
                .old_type_ids
                .virtual_types
                .get(index.checked_sub(self.types.len())?)
                .copied(),
        }
    }

    /// C++ `getContainedTypeID`.
    fn contained_type_id(&self, id: u32, index: usize) -> u32 {
        self.old_type_ids
            .contained
            .get(&id)
            .and_then(|children| children.get(index))
            .copied()
            .unwrap_or(NO_TYPE_ID)
    }

    /// C++ `getVirtualTypeID`: the ID of a type the table does not have,
    /// such as a pointer to a GEP's result element.
    fn virtual_type_id(&mut self, ty: TypeId, children: &[u32]) -> u32 {
        let ids = &mut self.old_type_ids;
        let key = (ty, children.first().copied().unwrap_or(NO_TYPE_ID));
        if let Some(&id) = ids.virtual_ids.get(&key) {
            return id;
        }
        let Ok(id) = u32::try_from(self.types.len() + ids.virtual_types.len()) else {
            return NO_TYPE_ID;
        };
        ids.virtual_types.push(ty);
        if !children.is_empty() {
            ids.contained.insert(id, children.into());
        }
        ids.virtual_ids.insert(key, id);
        id
    }

    /// The type ID of a value: C++ `ValueList.getTypeID`.
    fn value_type_id(&self, state: &FuncState, value: u32) -> u32 {
        let ids = if (value as usize) < self.values.len() {
            &self.old_type_ids.values
        } else {
            &state.type_ids
        };
        ids.get(&value).copied().unwrap_or(NO_TYPE_ID)
    }

    /// The element type of the typed pointer `value`, from its own type ID.
    fn value_pointee(&self, state: &FuncState, value: u32) -> Option<TypeId> {
        self.old_type_id_type(self.contained_type_id(self.value_type_id(state, value), 0))
    }

    /// The type ID of the typed operand at `index` of `record`.
    fn operand_type_id(
        &self,
        record: &Record,
        index: usize,
        inst_id: u32,
        state: &FuncState,
    ) -> u32 {
        record.operands.get(index).map_or(NO_TYPE_ID, |relative| {
            self.value_type_id(state, inst_id.wrapping_sub(*relative as u32))
        })
    }

    /// The type ID of a GEP's result: a pointer (or vector of pointers) to
    /// the element its indices reach, as `parseFunctionBody` gives it.
    fn gep_result_type_id(
        &mut self,
        source_id: u32,
        source_ty: TypeId,
        indices: &[llvm_rust_ir::GepIndex],
        result_ty: TypeId,
    ) -> u32 {
        let mut id = source_id;
        let mut ty = source_ty;
        for index in indices.iter().skip(1) {
            let field = if matches!(self.module.types.get(ty), Type::Struct { .. }) {
                // A vector index selects one field in every lane.
                let field = self
                    .struct_index(&index.value)
                    .and_then(|field| usize::try_from(field).ok());
                let Some(field) = field else {
                    return NO_TYPE_ID;
                };
                field
            } else {
                0
            };
            let (child, next) = match self.module.types.get(ty) {
                Type::Struct { fields, .. } => (field, fields.get(field).copied()),
                Type::Array { elem, .. } | Type::Vector { elem, .. } => (0, Some(*elem)),
                _ => (0, None),
            };
            let Some(next) = next else {
                return NO_TYPE_ID;
            };
            id = self.contained_type_id(id, child);
            ty = next;
        }
        match self.module.types.get(result_ty) {
            Type::Vector { elem, .. } => {
                let elem = *elem;
                let id = self.virtual_type_id(elem, &[id]);
                self.virtual_type_id(result_ty, &[id])
            }
            _ => self.virtual_type_id(result_ty, &[id]),
        }
    }

    /// The field a GEP struct index selects (`gep_struct_index`), with the
    /// answer for an aggregate kept, so that one is scanned once however
    /// many GEPs share it.
    fn struct_index(&mut self, index: &Operand) -> Option<u128> {
        let OperandKind::Const(id) = index.kind() else {
            return None;
        };
        if !matches!(self.module.constant(id).kind, ConstKind::Aggregate(_)) {
            return llvm_rust_ir::verify::gep_struct_index(&self.module, index);
        }
        if let Some(field) = self.old_type_ids.struct_indices.get(&id) {
            return *field;
        }
        let field = llvm_rust_ir::verify::gep_struct_index(&self.module, index);
        self.old_type_ids.struct_indices.insert(id, field);
        field
    }

    /// The type ID of the module value `value` that `record` just defined,
    /// as `parseGlobalVarRecord`, `parseFunctionRecord` and
    /// `parseGlobalIndirectSymbolRecord` give it: a pointer to the value type.
    fn note_module_value_type_id(&mut self, record: &Record, value: usize) {
        if !self.old_type_ids.enabled || self.values.len() != value + 1 {
            return;
        }
        let base = if self.module_version <= 1 { 0 } else { 2 };
        let type_id = |index: usize| {
            record
                .operands
                .get(index)
                .and_then(|id| u32::try_from(*id).ok())
                .unwrap_or(NO_TYPE_ID)
        };
        let (pointee, addrspace) = match self.values[value] {
            ValueRef::Global(id) => {
                let id_at = type_id(base);
                let pointee = match record.code {
                    MODULE_GLOBALVAR => {
                        let flags = record.operands.get(base + 1).copied().unwrap_or(0);
                        if flags & 2 == 0 {
                            self.contained_type_id(id_at, 0)
                        } else {
                            id_at
                        }
                    }
                    MODULE_ALIAS_OLD => self.contained_type_id(id_at, 0),
                    _ => id_at,
                };
                (pointee, self.module.globals[id].addrspace)
            }
            ValueRef::Function(id) => {
                let mut fn_id = type_id(base);
                if matches!(
                    self.old_type_id_type(fn_id)
                        .map(|ty| self.module.types.get(ty)),
                    Some(Type::Pointer(_))
                ) {
                    fn_id = self.contained_type_id(fn_id, 0);
                }
                self.old_type_ids.functions.insert(id, fn_id);
                (fn_id, self.module.functions[id].addrspace)
            }
            ValueRef::Constant(_) => return,
        };
        let ptr = self.module.types.pointer_in(addrspace);
        let id = self.virtual_type_id(ptr, &[pointee]);
        self.old_type_ids.values.insert(value as u32, id);
    }

    fn read_types(&mut self, block: &Block) -> Result<()> {
        let records: Vec<&Record> = block.records().collect();
        let mut pending_name: Option<String> = None;
        let mut unnamed_struct = 0usize;
        self.declare_forward_structs(&records)?;
        for &record in &records {
            match record.code {
                TYPE_NUMENTRY => {}
                TYPE_STRUCT_NAME => {
                    let part = bytes_to_utf8(&record.operands)
                        .ok_or_else(|| Error::bitcode("type name is not valid UTF-8"))?;
                    // `convertToString` appends to the name there is.
                    pending_name.get_or_insert_with(String::new).push_str(&part);
                }
                TYPE_OPAQUE => {
                    // LLVM omits the name record for numbered opaque structs,
                    // so an unnamed record still defines a distinct identified
                    // type. Use the same placeholder counter as unnamed
                    // non-opaque structs; `assign_numeric_type_names` assigns
                    // the final `%N` spelling.
                    let name = pending_name.take().unwrap_or_else(|| {
                        let name = Self::unnamed_struct_name(unnamed_struct);
                        unnamed_struct += 1;
                        name
                    });
                    let id = self.module.types.define_named_opaque(&name);
                    self.types.push(id);
                    self.module.register_named_type(id);
                }
                TYPE_TARGET_TYPE => {
                    let name = pending_name
                        .take()
                        .unwrap_or_else(|| format!("__target_type_{}", self.types.len()));
                    let count = record.operands.first().copied().unwrap_or(0) as usize;
                    let mut types = Vec::new();
                    for operand in record.operands.iter().skip(1).take(count) {
                        types.push(self.type_at(*operand)?);
                    }
                    let ints = record
                        .operands
                        .iter()
                        .skip(1 + count)
                        .map(|value| *value as u32)
                        .collect();
                    let id = self.module.types.intern(Type::Target {
                        name: Arc::from(name.as_str()),
                        types,
                        ints,
                    });
                    self.types.push(id);
                }
                TYPE_STRUCT_NAMED => {
                    let name = pending_name.take().unwrap_or_else(|| {
                        let name = Self::unnamed_struct_name(unnamed_struct);
                        unnamed_struct += 1;
                        name
                    });
                    let id = self.module.types.named(&name);
                    self.types.push(id);
                    let packed = record.operands.first().copied().unwrap_or(0) != 0;
                    let mut fields = Vec::new();
                    for operand in record.operands.iter().skip(1) {
                        fields.push(self.type_at(*operand)?);
                    }
                    self.module
                        .types
                        .define_named(&name, fields, packed)
                        .map_err(Error::bitcode)?;
                    self.module.register_named_type(id);
                }
                code => {
                    {
                        let ty = self.read_type(code, record)?;
                        let id = self.module.types.intern(ty);
                        self.types.push(id);
                        if code == TYPE_POINTER {
                            let elem_index = record.operands.first().copied().unwrap_or(0) as usize;
                            let elem = self.type_at(elem_index as u64)?;
                            self.record_old_pointer(self.types.len() - 1, elem);
                            self.old_type_elements
                                .insert(self.types.len() - 1, elem_index);
                        } else if code == TYPE_VECTOR {
                            let elem_index = record.operands.get(1).copied().unwrap_or(0) as usize;
                            self.old_type_elements
                                .insert(self.types.len() - 1, elem_index);
                        } else if code == TYPE_FUNCTION || code == TYPE_FUNCTION_OLD {
                            let params = record
                                .operands
                                .iter()
                                .skip(2)
                                .map(|index| {
                                    let index = *index as usize;
                                    self.old_pointer_elements.get(&index).copied().or_else(|| {
                                        self.old_type_elements
                                            .get(&index)
                                            .and_then(|elem| self.old_pointer_elements.get(elem))
                                            .copied()
                                    })
                                })
                                .collect();
                            self.record_old_function_pointees(self.types.len() - 1, params);
                            // [vararg, retty, paramty...]
                            let ret_pointee = record.operands.get(1).and_then(|&index| {
                                let index = index as usize;
                                self.old_pointer_elements.get(&index).copied().or_else(|| {
                                    self.old_type_elements
                                        .get(&index)
                                        .and_then(|elem| self.old_pointer_elements.get(elem))
                                        .copied()
                                })
                            });
                            if let Some(pointee) = ret_pointee {
                                self.old_function_ret_pointees
                                    .insert(self.types.len() - 1, pointee);
                            }
                            let param_types = record
                                .operands
                                .iter()
                                .skip(2)
                                .map(|index| self.type_at(*index))
                                .collect::<Result<Vec<_>>>()?;
                            self.old_function_param_types
                                .insert(self.types.len() - 1, param_types.clone());
                            self.old_function_param_types_by_id.insert(id, param_types);
                        }
                    }
                }
            }
        }
        self.forward_structs = FastHashMap::default();
        self.note_old_type_ids(&records);
        Ok(())
    }

    fn read_type(&mut self, code: u64, record: &Record) -> Result<Type> {
        let ty = match code {
            TYPE_VOID => Type::Void,
            TYPE_LABEL => Type::Label,
            TYPE_TOKEN => Type::Token,
            TYPE_METADATA => Type::Metadata,
            TYPE_X86_MMX => {
                let i64_ty = self.module.types.int(64);
                Type::Vector {
                    elem: i64_ty,
                    len: 1,
                    scalable: false,
                }
            }
            TYPE_OPAQUE => Type::Opaque,
            TYPE_INTEGER => {
                let bits = record.operands.first().copied().unwrap_or(0) as u32;
                if !(1..=(1 << 23)).contains(&bits) {
                    return Err(Error::bitcode(format!("invalid integer type i{bits}")));
                }
                Type::Int(bits)
            }
            TYPE_POINTER => Type::Pointer(
                u32::try_from(record.operands.get(1).copied().unwrap_or(0))
                    .map_err(|_| Error::bitcode("pointer address space is out of range"))?,
            ),
            TYPE_FUNCTION_OLD => {
                let varargs = record.operands.first().copied().unwrap_or(0) != 0;
                let ret = self.type_at(*record.operands.get(1).unwrap_or(&0))?;
                let mut params = Vec::new();
                for operand in record.operands.iter().skip(2) {
                    params.push(self.type_at(*operand)?);
                }
                Type::Function {
                    ret,
                    params,
                    varargs,
                }
            }
            TYPE_BYTE => {
                let bits = record.operands.first().copied().unwrap_or(8) as u32;
                if !(1..=(1 << 23)).contains(&bits) {
                    return Err(Error::bitcode(format!("invalid byte type b{bits}")));
                }
                Type::Byte(bits)
            }
            TYPE_HALF => Type::Float(llvm_rust_ir::FloatKind::Half),
            TYPE_BFLOAT => Type::Float(llvm_rust_ir::FloatKind::BFloat),
            TYPE_FLOAT => Type::Float(llvm_rust_ir::FloatKind::Float),
            TYPE_DOUBLE => Type::Float(llvm_rust_ir::FloatKind::Double),
            TYPE_X86_FP80 => Type::Float(llvm_rust_ir::FloatKind::X86Fp80),
            TYPE_FP128 => Type::Float(llvm_rust_ir::FloatKind::Fp128),
            TYPE_PPC_FP128 => Type::Float(llvm_rust_ir::FloatKind::PpcFp128),
            TYPE_OPAQUE_POINTER => Type::Pointer(
                u32::try_from(record.operands.first().copied().unwrap_or(0))
                    .map_err(|_| Error::bitcode("pointer address space is out of range"))?,
            ),
            TYPE_ARRAY => {
                let len = record.operands.first().copied().unwrap_or(0);
                let elem = self.type_at(*record.operands.get(1).unwrap_or(&0))?;
                Type::Array { elem, len }
            }
            TYPE_VECTOR => {
                if record.operands.len() < 2 {
                    return Err(Error::bitcode("Invalid vector type record"));
                }
                if record.operands.at(0)? == 0 {
                    return Err(Error::bitcode("Invalid vector length"));
                }
                // VectorType::get takes an `unsigned`, as this conversion does.
                let len = record.operands.at(0)? as u32;
                let elem = self.type_at(*record.operands.get(1).unwrap_or(&0))?;
                let scalable = record.operands.get(2).copied().unwrap_or(0) != 0;
                Type::Vector {
                    elem,
                    len,
                    scalable,
                }
            }
            TYPE_STRUCT_ANON => {
                let packed = record.operands.first().copied().unwrap_or(0) != 0;
                let mut fields = Vec::new();
                for operand in record.operands.iter().skip(1) {
                    fields.push(self.type_at(*operand)?);
                }
                Type::Struct {
                    fields,
                    packed,
                    name: None,
                }
            }
            TYPE_FUNCTION => {
                let varargs = record.operands.first().copied().unwrap_or(0) != 0;
                let ret = self.type_at(*record.operands.get(1).unwrap_or(&0))?;
                let mut params = Vec::new();
                for operand in record.operands.iter().skip(2) {
                    params.push(self.type_at(*operand)?);
                }
                Type::Function {
                    ret,
                    params,
                    varargs,
                }
            }
            other => return Err(Error::bitcode(format!("unsupported type code {other}"))),
        };
        Ok(ty)
    }

    fn type_at(&self, index: u64) -> Result<TypeId> {
        let index = index as usize;
        let ty = self.types.get(index);
        ty.or_else(|| self.forward_structs.get(&index))
            .copied()
            .ok_or_else(|| {
                Error::bitcode(format!(
                    "unknown type index {index} (have {})",
                    self.types.len()
                ))
            })
    }

    fn read_comdat(&mut self, record: &Record) -> Result<()> {
        let operands = &record.operands;
        let (name, selection) = if operands.len() > 3 && operands.at(2)? > 0x1f {
            let selection = operands
                .first()
                .copied()
                .and_then(ComdatSelection::from_bitcode)
                .ok_or_else(|| Error::bitcode("invalid comdat selection kind"))?;
            let size = usize::try_from(operands.at(1)?)
                .map_err(|_| Error::bitcode("comdat name size overflow"))?;
            let end = 2usize
                .checked_add(size)
                .ok_or_else(|| Error::bitcode("comdat name size overflow"))?;
            if end > operands.len() {
                return Err(Error::bitcode("comdat name size exceeds record"));
            }
            let name = bytes_to_utf8(operands.slice(2..end)?)
                .ok_or_else(|| Error::bitcode("comdat name is not valid UTF-8"))?;
            (name, selection)
        } else {
            let name = self.name_from(
                operands.first().copied().unwrap_or(0),
                operands.get(1).copied().unwrap_or(0),
            )?;
            let selection = operands
                .get(2)
                .copied()
                .and_then(ComdatSelection::from_bitcode)
                .ok_or_else(|| Error::bitcode("invalid comdat selection kind"))?;
            (name, selection)
        };
        let symbol = self.module.intern(&name);
        self.module
            .add_comdat(symbol, selection)
            .ok_or_else(|| Error::bitcode("duplicate comdat record"))?;
        Ok(())
    }

    fn comdat_ref(&self, id: u64) -> Result<Option<Symbol>> {
        if id == 0 {
            return Ok(None);
        }
        let id = u32::try_from(id).map_err(|_| Error::bitcode("comdat ID is out of range"))?;
        self.module
            .comdat_at(id)
            .map(|comdat| Some(comdat.name))
            .ok_or_else(|| Error::bitcode("invalid comdat ID"))
    }

    /// Records that type slot `slot`, a typed pointer, points to `elem`.
    fn record_old_pointer(&mut self, slot: usize, elem: TypeId) {
        self.old_pointer_elements.insert(slot, elem);
    }

    /// Records the parameter pointees of the old function type at `slot`.
    fn record_old_function_pointees(&mut self, slot: usize, params: Vec<Option<TypeId>>) {
        self.old_function_param_pointees.insert(slot, params);
    }

    /// The element type of the typed pointer at type slot `slot`, or of the
    /// pointers in the vector at that slot.
    fn slot_pointee(&self, slot: u64) -> Option<TypeId> {
        let slot = usize::try_from(slot).ok()?;
        self.old_pointer_elements.get(&slot).copied().or_else(|| {
            self.old_type_elements
                .get(&slot)
                .and_then(|elem| self.old_pointer_elements.get(elem))
                .copied()
        })
    }

    fn fill_pointer_type_attributes(
        &mut self,
        attrs: &Arc<Vec<Attribute>>,
        pointee: TypeId,
        sret_ty: Option<TypeId>,
    ) -> Option<Arc<Vec<Attribute>>> {
        let key = (Arc::as_ptr(attrs) as usize, pointee, sret_ty);
        if let Some((_, cached)) = self.filled_pointer_attrs.get(&key) {
            return cached.clone();
        }
        let mut filled: Option<Vec<Attribute>> = None;
        for (index, attr) in attrs.iter().enumerate() {
            if matches!(
                attr.0.as_str(),
                "byval" | "sret" | "inalloca" | "preallocated" | "byref"
            ) {
                let ty = if attr.0.starts_with("sret") {
                    sret_ty.unwrap_or(pointee)
                } else {
                    pointee
                };
                let filled = filled.get_or_insert_with(|| attrs[..index].to_vec());
                let mut text = String::with_capacity(attr.0.len() + 16);
                text.push_str(&attr.0);
                text.push('(');
                llvm_rust_ir::ty::write_type(&mut text, &self.module.types, ty);
                self.module
                    .register_attribute_type(text[attr.0.len() + 1..].to_string(), ty);
                text.push(')');
                filled.push(Attribute(text));
            } else if let Some(filled) = filled.as_mut() {
                filled.push(attr.clone());
            }
        }
        let filled = filled.map(Arc::new);
        self.filled_pointer_attrs
            .insert(key, (Arc::clone(attrs), filled.clone()));
        filled
    }

    fn upgrade_legacy_mem_intrinsics(&mut self) {
        let candidates: Vec<(FuncId, Symbol, TypeId, bool)> = self
            .module
            .functions
            .iter()
            .map(|(id, function)| (id, function.name, function.ty, function.is_declaration))
            .collect();
        let targets: Vec<(FuncId, TypeId, TypeId)> = candidates
            .into_iter()
            .filter_map(|(id, name, ty, is_declaration)| {
                if !is_declaration {
                    return None;
                }
                let name = self.module.name(name);
                if !(name.starts_with("llvm.memcpy")
                    || name.starts_with("llvm.memmove")
                    || name.starts_with("llvm.memset"))
                {
                    return None;
                }
                let Type::Function {
                    ret,
                    params,
                    varargs,
                } = self.module.types.get(ty)
                else {
                    return None;
                };
                if params.len() != 5 {
                    return None;
                }
                let mut new_params = params.clone();
                new_params.remove(3);
                let new_ty = self.module.types.function(*ret, new_params, *varargs);
                Some((id, ty, new_ty))
            })
            .collect();
        if targets.is_empty() {
            return;
        }

        let call_sites = self.call_sites_by_callee();
        for (fid, old_ty, new_ty) in targets {
            let old_attrs: Vec<_> = (0..5)
                .map(|index| self.module.functions[fid].param_attrs_arc(index).cloned())
                .collect();
            let params: Vec<_> = match self.module.types.get(new_ty) {
                Type::Function { params, .. } => params.iter().map(|ty| (None, *ty)).collect(),
                _ => continue,
            };
            self.module.functions[fid].replace_signature(new_ty, &params);
            for (new_index, old_index) in [0usize, 1, 2, 4].into_iter().enumerate() {
                let Some(attrs) = old_attrs[old_index].clone() else {
                    continue;
                };
                let attrs: Vec<Attribute> = attrs
                    .iter()
                    .filter(|attr| !attr.0.starts_with("elementtype"))
                    .cloned()
                    .collect();
                if !attrs.is_empty() {
                    self.module.functions[fid].set_param_attrs(new_index, Arc::new(attrs));
                }
            }

            let mut updates = Vec::new();
            for &(caller, _, inst_id) in call_sites.get(fid) {
                let data = match &self.module.functions[caller].insts[inst_id].kind {
                    InstKind::Call { data, .. }
                    | InstKind::CallBr { data, .. }
                    | InstKind::Invoke { data, .. } => data,
                    _ => continue,
                };
                let is_callee = match data.callee.kind() {
                    OperandKind::Function(callee) => callee == fid,
                    OperandKind::Const(constant) => {
                        matches!(
                            self.module.constant(constant).kind,
                            ConstKind::Function(callee) if callee == fid
                        )
                    }
                    _ => false,
                };
                if !is_callee || data.fn_ty != old_ty || data.args.len() != 5 {
                    continue;
                }
                let align = match data.args[3].kind() {
                    OperandKind::Const(constant) => match self.module.constant(constant).kind {
                        ConstKind::Int(value) => Some(value),
                        _ => None,
                    },
                    _ => None,
                };
                let mut args = data.args.clone();
                args.remove(3);
                let mut arg_attrs = data.arg_attrs.clone();
                if arg_attrs.len() > 3 {
                    arg_attrs.remove(3);
                }
                for attrs in arg_attrs.iter_mut().take(2) {
                    let mut fixed: Vec<Attribute> = attrs
                        .iter()
                        .filter(|attr| !attr.0.starts_with("elementtype"))
                        .cloned()
                        .collect();
                    if let Some(align) = align
                        && !fixed.iter().any(|attr| attr.0.starts_with("align "))
                    {
                        fixed.push(Attribute(format!("align {align}")));
                    }
                    *attrs = Arc::new(fixed);
                }
                updates.push((caller, inst_id, args, arg_attrs, new_ty));
            }
            for (caller, inst_id, args, arg_attrs, fn_ty) in updates {
                match &mut self.module.functions[caller].insts[inst_id].kind {
                    InstKind::Call { data, .. }
                    | InstKind::CallBr { data, .. }
                    | InstKind::Invoke { data, .. } => {
                        data.args = args;
                        data.arg_attrs = arg_attrs;
                        data.fn_ty = fn_ty;
                    }
                    _ => {}
                }
            }
        }
    }

    fn upgrade_strictfp_calls(&mut self) -> Result<()> {
        let mut updates = Vec::new();
        let mut has_strictfp: FastHashMap<usize, bool> = FastHashMap::default();
        let mut call_has_strictfp: FastHashMap<usize, bool> = FastHashMap::default();
        for (fid, function) in self.module.functions.iter() {
            let attrs = &function.attrs;
            let strictfp = *has_strictfp
                .entry(Arc::as_ptr(attrs) as usize)
                .or_insert_with(|| attrs.iter().any(|attr| attr.0 == "strictfp"));
            if function.is_declaration || strictfp {
                continue;
            }
            for (inst_id, inst) in function.insts.iter() {
                let data = match &inst.kind {
                    InstKind::Call { data, .. }
                    | InstKind::CallBr { data, .. }
                    | InstKind::Invoke { data, .. } => data,
                    _ => continue,
                };
                let strictfp = *call_has_strictfp
                    .entry(Arc::as_ptr(&data.attrs) as usize)
                    .or_insert_with(|| data.attrs.iter().any(|attr| attr.0 == "strictfp"));
                if !strictfp {
                    continue;
                }
                let mut attrs: Vec<Attribute> = data
                    .attrs
                    .iter()
                    .filter(|attr| attr.0 != "strictfp")
                    .cloned()
                    .collect();
                if !attrs.iter().any(|attr| attr.0 == "nobuiltin") {
                    attrs.push(Attribute("nobuiltin".into()));
                }
                updates.push((fid, inst_id, Arc::new(attrs)));
            }
        }
        for (fid, inst_id, attrs) in updates {
            let group = if attrs.is_empty() {
                None
            } else {
                Some(self.attribute_group(&attrs)?)
            };
            match &mut self.module.functions[fid].insts[inst_id].kind {
                InstKind::Call { data, .. }
                | InstKind::CallBr { data, .. }
                | InstKind::Invoke { data, .. } => {
                    data.attrs = attrs;
                    data.attr_group = group;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn upgrade_struct_return_intrinsics(&mut self) -> Result<()> {
        let functions: Vec<FuncId> = self.module.functions.iter().map(|(id, _)| id).collect();
        let mut targets = Vec::new();
        for fid in functions {
            let function = &self.module.functions[fid];
            if !function.is_declaration {
                continue;
            }
            let name = self.module.name(function.name);
            if !is_struct_return_intrinsic(name) {
                continue;
            }
            if !self.module.types.is_valid(function.ty) {
                continue;
            }
            let (ret, varargs) = match self.module.types.get(function.ty) {
                Type::Function { ret, varargs, .. } => (*ret, *varargs),
                _ => continue,
            };
            if !self.module.types.is_valid(ret) {
                continue;
            }
            let fields = match self.module.types.get(ret) {
                Type::Struct {
                    fields,
                    packed: false,
                    name: Some(_),
                } => fields,
                _ => continue,
            };
            if fields.is_empty() {
                continue;
            }
            targets.push((fid, ret, function.ty, varargs));
        }
        if targets.is_empty() {
            return Ok(());
        }
        let call_sites = self.call_sites_by_callee();
        type Expansion = (TypeId, TypeId, ConstId, Vec<TypeId>, Vec<AggregateIndices>);
        let mut expansions: FastHashMap<(TypeId, TypeId), Expansion> = FastHashMap::default();
        // One block rewrite and one caller rewrite after every target: doing
        // either per target made a caller with many struct-return calls
        // quadratic.
        let mut pending_replacements: FastHashMap<FuncId, FastHashMap<LocalId, LocalId>> =
            FastHashMap::default();
        // Per block: the flat list of inserted instructions and the
        // (old instruction, start, length) ranges that replace calls in it.
        // One Vec per block instead of one per call keeps a caller with many
        // struct-return calls from allocating a small Vec for every call.
        let mut expansions_by_block: FastHashMap<
            (FuncId, BlockId),
            (Vec<InstId>, Vec<(InstId, u32, u32)>),
        > = FastHashMap::default();
        let mut original_blocks: FastHashMap<(FuncId, BlockId), Vec<InstId>> =
            FastHashMap::default();
        for (fid, old_ret, old_fn_ty, varargs) in targets {
            let (literal, new_fn_ty, poison, fields, field_indices) =
                expansions.entry((old_ret, old_fn_ty)).or_insert_with(|| {
                    let fields = match self.module.types.get(old_ret) {
                        Type::Struct { fields, .. } => fields.clone(),
                        _ => unreachable!("target return type is a struct"),
                    };
                    let literal = self.module.types.intern(Type::Struct {
                        fields: fields.clone(),
                        packed: false,
                        name: None,
                    });
                    let params = match self.module.types.get(old_fn_ty) {
                        Type::Function { params, .. } => params.clone(),
                        _ => unreachable!("target function type is a function"),
                    };
                    let new_fn_ty = self.module.types.function(literal, params, varargs);
                    let poison = self.module.const_poison(old_ret);
                    let field_indices = (0..fields.len())
                        .map(|index| Arc::from([index as u32]))
                        .collect();
                    (literal, new_fn_ty, poison, fields, field_indices)
                });
            let (literal, new_fn_ty, poison) = (*literal, *new_fn_ty, *poison);
            self.module.functions[fid].ty = new_fn_ty;

            let sites = call_sites.get(fid);
            for &(caller, block, inst) in sites {
                if !matches!(
                    &self.module.functions[caller].insts[inst].kind,
                    InstKind::Call { data, .. }
                        if matches!(
                            data.callee.kind(),
                            OperandKind::Function(callee) if callee == fid
                        )
                ) {
                    continue;
                }
                original_blocks
                    .entry((caller, block))
                    .or_insert_with(|| self.module.functions[caller].blocks[block].insts.clone());
                let (added, ranges) = expansions_by_block.entry((caller, block)).or_default();
                let start = added.len() as u32;
                let (old_local, result) = self.expand_struct_return_call(
                    caller,
                    block,
                    inst,
                    old_ret,
                    poison,
                    literal,
                    fields,
                    field_indices,
                    new_fn_ty,
                    added,
                )?;
                ranges.push((inst, start, added.len() as u32 - start));
                pending_replacements
                    .entry(caller)
                    .or_default()
                    .insert(old_local, result);
            }
        }
        for ((caller, block), (added, ranges)) in expansions_by_block {
            let base = original_blocks
                .remove(&(caller, block))
                .expect("every expanded block was captured");
            let expansion_at: FastHashMap<InstId, (u32, u32)> = ranges
                .into_iter()
                .map(|(inst, start, length)| (inst, (start, length)))
                .collect();
            let mut order = Vec::with_capacity(base.len() + added.len());
            for inst in base {
                if let Some(&(start, length)) = expansion_at.get(&inst) {
                    order.extend_from_slice(&added[start as usize..(start + length) as usize]);
                } else {
                    order.push(inst);
                }
            }
            self.module.functions[caller].blocks[block].insts = order;
        }
        for (caller, replacements) in pending_replacements {
            self.module.replace_local_uses_many(caller, &replacements);
        }
        Ok(())
    }

    fn expand_struct_return_call(
        &mut self,
        caller: FuncId,
        block: BlockId,
        inst: InstId,
        old_ret: TypeId,
        poison: ConstId,
        literal: TypeId,
        fields: &[TypeId],
        field_indices: &[AggregateIndices],
        new_fn_ty: TypeId,
        added: &mut Vec<InstId>,
    ) -> Result<(LocalId, LocalId)> {
        let (old_local, mut call_inst) = {
            let function = &mut self.module.functions[caller];
            let old_local = function
                .inst_result(inst)
                .ok_or_else(|| Error::bitcode("struct-return call has no result"))?;
            // The old call leaves the block and its result slot; the arena
            // slot stays but nothing reads it again.
            let call_inst = std::mem::replace(
                &mut function.insts[inst],
                llvm_rust_ir::Instruction::new(InstKind::Unreachable),
            );
            (old_local, call_inst)
        };
        let InstKind::Call { data, .. } = &mut call_inst.kind else {
            return Err(Error::bitcode("struct-return site is not a call"));
        };
        data.ret_ty = literal;
        data.fn_ty = new_fn_ty;
        let mut aggregate = Operand::constant(old_ret, poison);
        let function = &mut self.module.functions[caller];
        let new_call = function.add_inst(block, call_inst);
        // The new call keeps the old one's attachments and debug records, as
        // a copy: the old call leaves the block but keeps its slot.
        if function.inst_metadata.has_metadata(inst) {
            let attachments = function.inst_metadata.all_metadata(inst);
            function.inst_metadata.set_metadata(new_call, attachments);
        }
        if !function.inst_metadata.debug_records(inst).is_empty() {
            let records = function.inst_metadata.debug_records(inst).to_vec();
            function.inst_metadata.set_debug_records(new_call, records);
        }
        let call_local = function.add_local(None, literal, new_call);
        function.set_inst_result(new_call, Some(call_local));
        added.push(new_call);
        for (index, &field_ty) in fields.iter().enumerate() {
            let extract = function.add_inst(
                block,
                llvm_rust_ir::Instruction::new(InstKind::ExtractValue {
                    aggregate: Operand::local(literal, call_local),
                    indices: Arc::clone(&field_indices[index]),
                }),
            );
            let extracted = function.add_local(None, field_ty, extract);
            function.set_inst_result(extract, Some(extracted));
            let insert = function.add_inst(
                block,
                llvm_rust_ir::Instruction::new(InstKind::InsertValue {
                    data: Box::new(InsertValueData {
                        aggregate,
                        value: Operand::local(field_ty, extracted),
                        indices: Arc::clone(&field_indices[index]),
                    }),
                }),
            );
            let inserted = function.add_local(None, old_ret, insert);
            function.set_inst_result(insert, Some(inserted));
            aggregate = Operand::local(old_ret, inserted);
            added.push(extract);
            added.push(insert);
        }
        let result = match aggregate.kind() {
            OperandKind::Local(local) => local,
            _ => return Err(Error::bitcode("struct-return expansion produced no value")),
        };
        self.module.functions[caller].set_inst_result(inst, None);
        Ok((old_local, result))
    }

    /// Collects every call, invoke and callbr by the function it calls, so a
    /// pass that rewrites the calls of many declarations does not scan the
    /// module once per declaration.
    fn call_sites_by_callee(&self) -> CallSites {
        let mut counts = vec![0u32; self.module.functions.len() + 1];
        self.for_each_call_site(|callee, _, _, _| counts[callee.index()] += 1);
        let mut offsets = vec![0u32; counts.len() + 1];
        for (index, count) in counts.iter().enumerate() {
            offsets[index + 1] = offsets[index] + *count;
        }
        let mut sites = vec![
            (
                FuncId::from_raw(0),
                BlockId::from_raw(0),
                InstId::from_raw(0)
            );
            offsets[counts.len()] as usize
        ];
        let mut cursor = offsets.clone();
        self.for_each_call_site(|callee, caller, block, inst| {
            let index = callee.index();
            let slot = &mut cursor[index];
            sites[*slot as usize] = (caller, block, inst);
            *slot += 1;
        });
        CallSites { offsets, sites }
    }

    fn for_each_call_site(&self, mut visit: impl FnMut(FuncId, FuncId, BlockId, InstId)) {
        for (function_id, function) in self.module.functions.iter() {
            for (block_id, block) in function.blocks.iter() {
                for &inst_id in &block.insts {
                    let inst = &function.insts[inst_id];
                    let data = match &inst.kind {
                        InstKind::Call { data, .. }
                        | InstKind::CallBr { data, .. }
                        | InstKind::Invoke { data, .. } => data,
                        _ => continue,
                    };
                    let callee = match data.callee.kind() {
                        OperandKind::Function(callee) => Some(callee),
                        OperandKind::Const(constant) => match self.module.constant(constant).kind {
                            ConstKind::Function(callee) => Some(callee),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some(callee) = callee {
                        visit(callee, function_id, block_id, inst_id);
                    }
                }
            }
        }
    }

    fn remangle_legacy_pointer_intrinsics(&mut self) {
        let has_candidate = self.module.functions.iter().any(|(id, function)| {
            function.is_declaration
                && self.has_function_param_pointees(id)
                && self.module.name(function.name).starts_with("llvm.")
        });
        if !has_candidate {
            return;
        }
        const LEGACY_POINTER_OVERLOADS: [&str; 9] = [
            "llvm.va_start",
            "llvm.va_copy",
            "llvm.va_end",
            "llvm.returnaddress",
            "llvm.frameaddress",
            "llvm.stacksave",
            "llvm.stackrestore",
            "llvm.prefetch",
            "llvm.clear_cache",
        ];
        let needs_remangle = self.module.functions.iter().any(|(_, function)| {
            function.is_declaration
                && self.module.name(function.name).starts_with("llvm.")
                && (has_typed_pointer_suffix(self.module.name(function.name))
                    || LEGACY_POINTER_OVERLOADS.contains(&self.module.name(function.name)))
        });
        if !needs_remangle {
            return;
        }
        let functions: Vec<FuncId> = self.module.functions.iter().map(|(id, _)| id).collect();
        let call_sites = self.call_sites_by_callee();
        let mut merges = Vec::new();
        for fid in functions {
            if !self.module.functions[fid].is_declaration {
                continue;
            }
            let name = self
                .module
                .name(self.module.functions[fid].name)
                .to_string();
            if !name.starts_with("llvm.") {
                continue;
            }
            if !self.has_function_param_pointees(fid) {
                continue;
            }
            let pointees = self
                .function_param_pointees
                .get(&fid)
                .cloned()
                .unwrap_or_default();
            let params = self.module.functions[fid].param_count();
            let mut canonical = name.clone();
            let mut element_types = Vec::new();
            if LEGACY_POINTER_OVERLOADS.contains(&canonical.as_str()) {
                let returns_pointer = match self.module.types.get(self.module.functions[fid].ty) {
                    llvm_rust_ir::Type::Function { ret, .. } => {
                        matches!(self.module.types.get(*ret), llvm_rust_ir::Type::Pointer(_))
                    }
                    _ => false,
                };
                if !matches!(
                    canonical.as_str(),
                    "llvm.returnaddress" | "llvm.frameaddress"
                ) || returns_pointer
                {
                    canonical.push_str(".p0");
                }
            }
            for index in 0..params {
                let Some(Some(pointee)) = pointees.get(index).copied() else {
                    continue;
                };
                let param_ty = self.module.functions[fid].local_type(index as u32);
                let Type::Pointer(addrspace) = self.module.types.get(param_ty) else {
                    continue;
                };
                strip_pointee_suffix(&self.module.types, &mut canonical, *addrspace, pointee);
                element_types.push((index, pointee));
            }
            // A typed-pointer suffix that no parameter explains is the
            // result's: its pointee comes from the old function type, so each
            // declaration checks one type, not every pointer in the module.
            if has_typed_pointer_suffix(&canonical)
                && let Some(&pointee) = self.function_ret_pointees.get(&fid)
                && let Type::Function { ret, .. } =
                    self.module.types.get(self.module.functions[fid].ty)
                && let Some(addrspace) = match self.module.types.get(*ret) {
                    Type::Pointer(addrspace) => Some(*addrspace),
                    Type::Vector { elem, .. } => match self.module.types.get(*elem) {
                        Type::Pointer(addrspace) => Some(*addrspace),
                        _ => None,
                    },
                    _ => None,
                }
            {
                strip_pointee_suffix(&self.module.types, &mut canonical, addrspace, pointee);
            }
            if canonical == name {
                continue;
            }
            let mut updates = Vec::new();
            let struct_return = self.module.types.is_valid(self.module.functions[fid].ty)
                && matches!(
                    self.module.types.get(self.module.functions[fid].ty),
                    Type::Function { ret, .. }
                        if self.module.types.is_valid(*ret)
                            && matches!(
                                self.module.types.get(*ret),
                                Type::Struct {
                                    name: Some(_),
                                    ..
                                }
                            )
                );
            let skip_elementtype = struct_return
                || LEGACY_POINTER_OVERLOADS.contains(&name.as_str())
                || name.starts_with("llvm.memcpy")
                || name.starts_with("llvm.memmove")
                || name.starts_with("llvm.memset")
                || name.starts_with("llvm.objectsize.")
                || name.starts_with("llvm.ptr.annotation.")
                || name.starts_with("llvm.var.annotation")
                || name.starts_with("llvm.annotation.");
            for &(function_id, _, inst_id) in call_sites.get(fid) {
                let data = match &self.module.functions[function_id].insts[inst_id].kind {
                    InstKind::Call { data, .. }
                    | InstKind::CallBr { data, .. }
                    | InstKind::Invoke { data, .. } => data,
                    _ => continue,
                };
                if !matches!(data.callee.kind(), OperandKind::Function(callee) if callee == fid) {
                    continue;
                }
                if skip_elementtype {
                    continue;
                }
                for (index, pointee) in &element_types {
                    if *index >= data.arg_attrs.len() {
                        continue;
                    }
                    let attrs = data.arg_attrs[*index].as_ref();
                    if attrs.iter().any(|attr| attr.0.starts_with("elementtype")) {
                        continue;
                    }
                    let mut text = String::from("elementtype(");
                    llvm_rust_ir::ty::write_type(&mut text, &self.module.types, *pointee);
                    text.push(')');
                    let mut attrs = attrs.clone();
                    attrs.push(Attribute(text));
                    updates.push((function_id, inst_id, *index, Arc::new(attrs)));
                }
            }
            for (function_id, inst_id, index, attrs) in updates {
                match &mut self.module.functions[function_id].insts[inst_id].kind {
                    InstKind::Call { data, .. }
                    | InstKind::CallBr { data, .. }
                    | InstKind::Invoke { data, .. } => data.arg_attrs[index] = attrs,
                    _ => {}
                }
            }
            let symbol = self.module.intern(&canonical);
            if let Some(existing) = self.module.function_named(symbol) {
                merges.push((fid, existing));
            } else {
                self.module.rename_function(fid, symbol);
                self.module.move_function_to_end(fid);
            }
        }
        self.module.merge_functions(&merges);
    }

    fn upgrade_denormal_fp_math(&mut self) -> Result<()> {
        const IEEE: (u8, u8) = (1, 1);
        let functions: Vec<FuncId> = self.module.functions.iter().map(|(id, _)| id).collect();
        // Functions share attribute lists: scan and rewrite each list once.
        let mut rewritten: FastHashMap<usize, Option<Arc<Vec<Attribute>>>> = FastHashMap::default();
        for fid in functions {
            let attrs = Arc::clone(&self.module.functions[fid].attrs);
            let key = Arc::as_ptr(&attrs) as usize;
            if let Some(rewritten) = rewritten.get(&key) {
                if let Some(rewritten) = rewritten {
                    let group = self.list_attribute_group(rewritten)?;
                    self.module.functions[fid].attrs = Arc::clone(rewritten);
                    self.module.functions[fid].set_attr_group(Some(group));
                }
                continue;
            }
            // Copy the list only for a function that has the attributes.
            if !attrs.iter().any(|attr| {
                string_attribute_value(&attr.0, "denormal-fp-math").is_some()
                    || string_attribute_value(&attr.0, "denormal-fp-math-f32").is_some()
            }) {
                rewritten.insert(key, None);
                continue;
            }
            let mut base = None;
            let mut f32_mode = None;
            let mut removed = false;
            let mut retained = Vec::with_capacity(attrs.len());
            for attr in attrs.iter() {
                if let Some(value) = string_attribute_value(&attr.0, "denormal-fp-math") {
                    if let Some(mode) = parse_denormal_mode(value.unwrap_or("")) {
                        base = Some(mode);
                        removed = true;
                        continue;
                    }
                } else if let Some(value) = string_attribute_value(&attr.0, "denormal-fp-math-f32")
                    && let Some(mode) = parse_denormal_mode(value.unwrap_or(""))
                {
                    f32_mode = Some(mode);
                    removed = true;
                    continue;
                }
                retained.push(attr.clone());
            }
            if !removed {
                continue;
            }
            let base = base.unwrap_or(IEEE);
            let f32_mode = f32_mode.unwrap_or(base);
            let text = format!("denormal_fpenv({})", denormal_fpenv_text(base, f32_mode));
            let position = retained
                .iter()
                .position(|attr| attr.0.starts_with('"'))
                .unwrap_or(retained.len());
            retained.insert(position, Attribute(text));
            let retained = Arc::new(retained);
            self.module.functions[fid].attrs = Arc::clone(&retained);
            let group = self.list_attribute_group(&retained)?;
            self.module.functions[fid].set_attr_group(Some(group));
            rewritten.insert(key, Some(retained));
        }
        Ok(())
    }

    fn upgrade_amdgpu_unsafe_fp_atomics(&mut self) -> Result<()> {
        let functions: Vec<FuncId> = self.module.functions.iter().map(|(id, _)| id).collect();
        let mut rewritten: FastHashMap<usize, Option<(Arc<Vec<Attribute>>, Option<u32>, bool)>> =
            FastHashMap::default();
        for fid in functions {
            if self.module.functions[fid].is_declaration {
                continue;
            }
            let attrs = Arc::clone(&self.module.functions[fid].attrs);
            let key = Arc::as_ptr(&attrs) as usize;
            if let Some(rewritten) = rewritten.get(&key).cloned() {
                if let Some((attrs, group, enabled)) = rewritten {
                    self.module.functions[fid].attrs = attrs;
                    self.module.functions[fid].set_attr_group(group);
                    if enabled {
                        self.attach_amdgpu_atomic_metadata(fid);
                    }
                }
                continue;
            }
            if !attrs
                .iter()
                .any(|attr| string_attribute_value(&attr.0, "amdgpu-unsafe-fp-atomics").is_some())
            {
                rewritten.insert(key, None);
                continue;
            }
            let mut enabled = false;
            let mut removed = false;
            let mut retained = Vec::with_capacity(attrs.len());
            for attr in attrs.iter() {
                if let Some(value) = string_attribute_value(&attr.0, "amdgpu-unsafe-fp-atomics") {
                    removed = true;
                    enabled = value == Some("true");
                } else {
                    retained.push(attr.clone());
                }
            }
            if !removed {
                continue;
            }
            let retained = Arc::new(retained);
            self.module.functions[fid].attrs = Arc::clone(&retained);
            let group = if retained.is_empty() {
                None
            } else {
                Some(self.list_attribute_group(&retained)?)
            };
            self.module.functions[fid].set_attr_group(group);
            rewritten.insert(key, Some((retained, group, enabled)));
            if enabled {
                self.attach_amdgpu_atomic_metadata(fid);
            }
        }
        Ok(())
    }

    fn attach_amdgpu_atomic_metadata(&mut self, fid: FuncId) {
        let empty = self.module.add_metadata(Metadata::Node {
            distinct: false,
            operands: Vec::new(),
        });
        let insts: Vec<InstId> = self.module.functions[fid]
            .insts
            .iter()
            .filter_map(|(inst, data)| {
                matches!(
                    data.kind,
                    InstKind::AtomicRmw { op, .. } if op.is_float()
                )
                .then_some(inst)
            })
            .collect();
        for inst in insts {
            let mut attachments = self.module.functions[fid]
                .inst_metadata
                .metadata_other_than_dbg(inst)
                .to_vec();
            for kind in [
                "amdgpu.no.fine.grained.host.memory",
                "amdgpu.no.remote.memory.access",
                "amdgpu.ignore.denormal.mode",
            ] {
                if !attachments.iter().any(|attachment| attachment.kind == kind) {
                    attachments.push(MetadataAttachment {
                        kind: kind.to_string(),
                        node: empty,
                    });
                }
            }
            self.module.functions[fid]
                .inst_metadata
                .set_metadata_other_than_dbg(inst, attachments);
        }
    }

    /// C++ `parseFunctionRecord`: an x86_intrcc function whose first
    /// parameter is not byval gets `byval(pointee)` there, and is an error
    /// when that parameter has no element type. Other parameters are left
    /// alone.
    fn upgrade_x86_intrcc_byval(&mut self) -> Result<()> {
        let functions: Vec<FuncId> = self.module.functions.iter().map(|(id, _)| id).collect();
        for fid in functions {
            let function = &self.module.functions[fid];
            if function.calling_conv != 83 || function.param_count() == 0 {
                continue;
            }
            let param_ty = function.local_type(0);
            let attrs = function.param_attrs_arc(0).cloned().unwrap_or_default();
            let pointee = self
                .function_param_pointees
                .get(&fid)
                .and_then(|pointees| pointees.first().copied().flatten())
                .filter(|_| matches!(self.module.types.get(param_ty), Type::Pointer(_)));
            // Many functions can share one list: look the answer up before
            // scanning it.
            let key = (Arc::as_ptr(&attrs) as usize, pointee);
            let upgrade = match self.x86_byval_cache.get(&key) {
                Some((_, upgrade)) => upgrade.clone(),
                None => {
                    let upgrade = if attrs.iter().any(|attr| attr.0.starts_with("byval")) {
                        None
                    } else {
                        let pointee = pointee.ok_or_else(|| {
                            Error::bitcode("Missing param element type for x86_intrcc upgrade")
                        })?;
                        let mut text = String::from("byval(");
                        llvm_rust_ir::ty::write_type(&mut text, &self.module.types, pointee);
                        text.push(')');
                        let mut filled = attrs.as_ref().clone();
                        filled.push(Attribute(text));
                        Some(Arc::new(filled))
                    };
                    // The entry keeps `attrs` alive, so its address stays
                    // its own.
                    self.x86_byval_cache
                        .insert(key, (Arc::clone(&attrs), upgrade.clone()));
                    upgrade
                }
            };
            if let Some(filled) = upgrade {
                self.module.functions[fid].set_param_attrs(0, filled);
            }
        }
        Ok(())
    }

    fn fill_legacy_type_attributes(&mut self) {
        let functions: Vec<FuncId> = self.module.functions.iter().map(|(id, _)| id).collect();
        let mut param_fills = Vec::new();
        for fid in functions {
            let Some(pointees) = self.function_param_pointees.get(&fid).cloned() else {
                continue;
            };
            let params = self.module.functions[fid].param_count();
            for index in 0..params {
                let Some(Some(pointee)) = pointees.get(index).copied() else {
                    continue;
                };
                let Some(attrs) = self.module.functions[fid].param_attrs_arc(index).cloned() else {
                    continue;
                };
                let sret_ty = self
                    .old_function_param_types_by_id
                    .get(&self.module.functions[fid].ty)
                    .and_then(|types| types.get(index).copied());
                param_fills.push((fid, index, attrs, pointee, sret_ty));
            }
        }
        for (fid, index, attrs, pointee, sret_ty) in param_fills {
            if let Some(filled) = self.fill_pointer_type_attributes(&attrs, pointee, sret_ty) {
                self.module.functions[fid].set_param_attrs(index, filled);
            }
        }

        let mut pending = Vec::new();
        for fid in self.module.functions.iter().map(|(id, _)| id) {
            if self.module.functions[fid].is_declaration {
                continue;
            }
            for (block, _) in self.module.functions[fid].blocks_in_order() {
                for inst in self.module.functions[fid].blocks[block].insts.clone() {
                    let data = match &self.module.functions[fid].insts[inst].kind {
                        InstKind::Call { data, .. }
                        | InstKind::CallBr { data, .. }
                        | InstKind::Invoke { data, .. } => data,
                        _ => continue,
                    };
                    let OperandKind::Function(callee) = data.callee.kind() else {
                        continue;
                    };
                    let Some(pointees) = self.function_param_pointees.get(&callee) else {
                        continue;
                    };
                    for (index, attrs) in data.arg_attrs.iter().enumerate() {
                        let Some(Some(pointee)) = pointees.get(index).copied() else {
                            continue;
                        };
                        pending.push((fid, inst, index, Arc::clone(attrs), pointee));
                    }
                }
            }
        }
        let mut updates = Vec::new();
        for (fid, inst, index, attrs, pointee) in pending {
            if let Some(filled) = self.fill_pointer_type_attributes(&attrs, pointee, None) {
                updates.push((fid, inst, index, filled));
            }
        }
        for (fid, inst, index, filled) in updates {
            match &mut self.module.functions[fid].insts[inst].kind {
                InstKind::Call { data, .. }
                | InstKind::CallBr { data, .. }
                | InstKind::Invoke { data, .. } => data.arg_attrs[index] = filled,
                _ => {}
            }
        }
    }

    /// The constraint string of an inline asm record, which must fit the
    /// function type: in builds with assertions, C++ checks every inline asm
    /// it creates with `InlineAsm::verify` and stops at a failure; without
    /// them it reads a module that its own parser rejects (divergence
    /// D-0008).
    fn inline_asm_constraints(&self, fn_ty: TypeId, operands: &[u64]) -> Result<Vec<u8>> {
        let constraints: Vec<u8> = operands.iter().map(|byte| *byte as u8).collect();
        llvm_rust_ir::inline_asm::verify(&self.module.types, fn_ty, &constraints)
            .map_err(Error::bitcode)?;
        Ok(constraints)
    }

    /// `getPtrElementTypeByID`: the element type of the typed pointer type
    /// `id`. A virtual type ID, such as a GEP result's, has none.
    fn ptr_element_type_by_id(&self, id: u32) -> Option<TypeId> {
        let ty = *self.types.get(id as usize)?;
        if !self.module.types.is_valid(ty) || !matches!(self.module.types.get(ty), Type::Pointer(_))
        {
            return None;
        }
        self.old_type_id_type(self.contained_type_id(id, 0))
    }

    fn is_inline_asm(&self, callee: Operand) -> bool {
        matches!(callee.kind(), OperandKind::Const(id)
            if matches!(self.module.constant(id).kind, ConstKind::InlineAsm(_)))
    }

    /// The callbr upgrade of `parseFunctionBody`. Before label constraints a
    /// callbr passed its indirect destinations as trailing blockaddress
    /// arguments. If the inline asm has no label constraint, those
    /// arguments must be blockaddresses of `function`'s indirect
    /// destinations (block numbers `indirect`), in order. Returns how many
    /// arguments stay, or `None` when there is nothing to upgrade.
    fn callbr_blockaddress_args(
        &self,
        callee: Operand,
        function: FuncId,
        args: &[Operand],
        indirect: &[u64],
    ) -> Result<Option<usize>> {
        let OperandKind::Const(id) = callee.kind() else {
            return Ok(None);
        };
        let ConstKind::InlineAsm(asm) = &self.module.constant(id).kind else {
            return Ok(None);
        };
        if indirect.is_empty()
            || parse_constraints(&asm.constraints)
                .iter()
                .any(|constraint| constraint.kind == ConstraintKind::Label)
        {
            return Ok(None);
        }
        let mismatch = || Error::bitcode("callbr argument does not match indirect dest");
        // With fewer arguments than destinations, C++ erases from before the
        // first argument and fails an assertion (divergence D-0009).
        let kept = args
            .len()
            .checked_sub(indirect.len())
            .ok_or_else(mismatch)?;
        for (arg, &block) in args[kept..].iter().zip(indirect) {
            let target = match arg.kind() {
                OperandKind::Const(id) => self.block_address_targets.get(&id),
                _ => None,
            };
            let matches = target.is_some_and(|&(function_value, block_number)| {
                matches!(
                    self.values.get(function_value as usize),
                    Some(ValueRef::Function(of)) if *of == function
                ) && u64::from(block_number) == block
            });
            if !matches {
                return Err(mismatch());
            }
        }
        Ok(Some(kept))
    }

    /// The inline asm `callee` of type `fn_ty`, whose constraints for
    /// arguments from `kept` on become labels.
    fn callbr_label_asm(&mut self, callee: Operand, fn_ty: TypeId, kept: usize) -> Result<Operand> {
        let OperandKind::Const(id) = callee.kind() else {
            return Ok(callee);
        };
        if let Some(&upgraded) = self.callbr_label_asms.get(&(id, fn_ty)) {
            return Ok(Operand::constant(callee.ty, upgraded));
        }
        let constant = self.module.constant(id);
        let ConstKind::InlineAsm(asm) = &constant.kind else {
            return Ok(callee);
        };
        let ty = constant.ty;
        let mut data = asm.as_ref().clone();
        let parsed = parse_constraints(&data.constraints);
        let mut constraints = Vec::with_capacity(data.constraints.len() + parsed.len());
        let mut arg_no = 0;
        for (index, segment) in data.constraints.split(|byte| *byte == b',').enumerate() {
            if index > 0 {
                constraints.push(b',');
            }
            if parsed
                .get(index)
                .is_some_and(|constraint| constraint.has_arg())
            {
                if arg_no >= kept {
                    constraints.push(b'!');
                }
                arg_no += 1;
            }
            constraints.extend_from_slice(segment);
        }
        // C++ assertion builds check the new inline asm too (divergence
        // D-0009).
        llvm_rust_ir::inline_asm::verify(&self.module.types, fn_ty, &constraints)
            .map_err(Error::bitcode)?;
        data.constraints = constraints;
        data.fn_ty = fn_ty;
        let upgraded = self
            .module
            .add_constant(Constant::new(ty, ConstKind::InlineAsm(Box::new(data))));
        self.callbr_label_asms.insert((id, fn_ty), upgraded);
        Ok(Operand::constant(callee.ty, upgraded))
    }

    /// `propagateAttributeTypes` for inline asm. Old bitcode gave an indirect
    /// (`*`) operand a typed pointer; its element type becomes the operand's
    /// `elementtype`. `arg_type_ids` holds C++'s `ArgTyIDs`: the call's own
    /// parameter type IDs, then those of the variadic arguments. Bitcode
    /// with opaque pointers has no element type, so an indirect operand
    /// without `elementtype` is an error there.
    fn upgrade_inline_asm_elementtypes(
        &self,
        callee: Operand,
        arg_type_ids: &ArgTypeIds,
        arg_attrs: &mut [Arc<Vec<Attribute>>],
    ) -> Result<()> {
        let OperandKind::Const(id) = callee.kind() else {
            return Ok(());
        };
        let ConstKind::InlineAsm(asm) = &self.module.constant(id).kind else {
            return Ok(());
        };
        let mut arg_no = 0;
        for constraint in parse_constraints(&asm.constraints) {
            if !constraint.has_arg() {
                continue;
            }
            // A call can pass fewer arguments than its inline asm takes, and
            // C++ then reads past them (divergence D-0008).
            let (Some(attrs), Some(&type_id)) =
                (arg_attrs.get_mut(arg_no), arg_type_ids.ids.get(arg_no))
            else {
                break;
            };
            if constraint.is_indirect
                && !attrs.iter().any(|attr| attr.0.starts_with("elementtype("))
            {
                let element = self
                    .ptr_element_type_by_id(type_id)
                    .ok_or_else(|| Error::bitcode("Missing element type for inline asm upgrade"))?;
                let mut text = String::from("elementtype(");
                llvm_rust_ir::ty::write_type(&mut text, &self.module.types, element);
                text.push(')');
                Arc::make_mut(attrs).push(Attribute(text));
            }
            arg_no += 1;
        }
        Ok(())
    }

    fn upgrade_v1_comdats(&mut self) {
        if self.module_version > 1 {
            return;
        }
        if self
            .module
            .target_triple
            .as_deref()
            .is_some_and(|triple| triple.contains("-apple-") || triple.contains("-darwin"))
        {
            return;
        }
        const NEEDS_COMDAT: &[Linkage] = &[
            Linkage::Weak,
            Linkage::WeakOdr,
            Linkage::LinkOnce,
            Linkage::LinkOnceOdr,
        ];
        let mut functions = Vec::new();
        for (id, function) in self.module.functions.iter() {
            if function.comdat().is_none() && NEEDS_COMDAT.contains(&function.linkage) {
                functions.push((id, function.name));
            }
        }
        let mut globals = Vec::new();
        for (id, global) in self.module.globals.iter() {
            if global.comdat.is_none() && NEEDS_COMDAT.contains(&global.linkage) {
                globals.push((id, global.name));
            }
        }
        for (id, name) in functions {
            self.module.add_comdat(name, ComdatSelection::Any);
            self.module.functions[id].set_comdat(Some(name));
        }
        for (id, name) in globals {
            self.module.add_comdat(name, ComdatSelection::Any);
            self.module.globals.get_mut(id).comdat = Some(name);
        }
    }

    fn read_global_v1(&mut self, record: &Record) -> Result<()> {
        let ptr_index = record.operands.first().copied().unwrap_or(0) as usize;
        let ptr_ty = self.type_at(ptr_index as u64)?;
        let flags = record.operands.get(1).copied().unwrap_or(0);
        let explicit_type = flags & 2 != 0;
        let ty = if explicit_type {
            ptr_ty
        } else {
            self.old_pointer_elements
                .get(&ptr_index)
                .copied()
                .unwrap_or(ptr_ty)
        };
        let addrspace = if explicit_type {
            u32::try_from(flags >> 2)
                .map_err(|_| Error::bitcode("global address space is out of range"))?
        } else {
            match self.module.types.get(ptr_ty) {
                llvm_rust_ir::Type::Pointer(addrspace) => *addrspace,
                _ => 0,
            }
        };
        let is_const = flags & 1 != 0;
        let init = record.operands.get(2).copied().unwrap_or(0);
        let raw_linkage = record.operands.get(3).copied().unwrap_or(0);
        let (linkage, dll_storage) = if record.operands.len() > 10 {
            (
                decode_linkage(raw_linkage),
                DllStorageClass::from_bitcode(record.operands.at(10)?),
            )
        } else {
            (
                decode_linkage(raw_linkage),
                match raw_linkage {
                    5 => DllStorageClass::Import,
                    6 => DllStorageClass::Export,
                    _ => DllStorageClass::None,
                },
            )
        };
        let align = decode_align(record.operands.get(4).copied().unwrap_or(0))?;
        let section = self
            .section_at(record.operands.get(5).copied().unwrap_or(0))?
            .map(|section| Arc::from(canonicalize_section_name(&section).as_ref()));
        let visibility = decode_visibility(record.operands.get(6).copied().unwrap_or(0));
        let tls_model = ThreadLocal::from_bitcode(record.operands.get(7).copied().unwrap_or(0));
        let unnamed_code = record.operands.get(8).copied().unwrap_or(0);
        let externally_initialized = record.operands.get(9).copied().unwrap_or(0) != 0;
        let name = self.unnamed_name();
        let symbol = self.module.intern(&name);
        let comdat = match self.comdat_ref(record.operands.get(11).copied().unwrap_or(0))? {
            Some(comdat) => Some(comdat),
            None => self.module.comdat_named(symbol).map(|comdat| comdat.name),
        };
        let id = self.module.define_global_or_insert(Global {
            name: symbol,
            kind: GlobalKind::Variable,
            ty,
            init: None,
            linkage,
            visibility,
            dll_storage,
            is_const,
            tls_model,
            unnamed_addr: unnamed_code == 1,
            local_unnamed_addr: unnamed_code == 2,
            dso_local: false,
            externally_initialized,
            addrspace,
            align,
            section,
            partition: None,
            code_model: CodeModel::default(),
            no_sanitize_address: false,
            no_sanitize_hwaddress: false,
            sanitize_memtag: false,
            sanitize_address_dyninit: false,
            comdat,
            attr_group: None,
            metadata: None,
        });
        self.module.mark_unnamed_global(id);
        self.values.push(ValueRef::Global(id));
        if init != 0 {
            self.pending_globals.push((id, (init - 1) as u32));
        }
        Ok(())
    }

    fn read_global(&mut self, record: &Record) -> Result<()> {
        if self.module_version <= 1 {
            return self.read_global_v1(record);
        }
        let name = self.name_from(
            record.operands.first().copied().unwrap_or(0),
            record.operands.get(1).copied().unwrap_or(0),
        )?;
        let unnamed = name.is_empty();
        let name = if unnamed { self.unnamed_name() } else { name };
        let ty = self.type_at(record.operands.get(2).copied().unwrap_or(0))?;
        let flags = record.operands.get(3).copied().unwrap_or(0);
        let addrspace = u32::try_from(flags >> 2)
            .map_err(|_| Error::bitcode("global address space is out of range"))?;
        let is_const = flags & 1 != 0;
        let init = record.operands.get(4).copied().unwrap_or(0);
        let linkage = decode_linkage(record.operands.get(5).copied().unwrap_or(0));
        let align = decode_align(record.operands.get(6).copied().unwrap_or(0))?;
        let section = self
            .section_at(record.operands.get(7).copied().unwrap_or(0))?
            .map(|section| Arc::from(canonicalize_section_name(&section).as_ref()));
        let visibility = decode_visibility(record.operands.get(8).copied().unwrap_or(0));
        let dll_storage =
            DllStorageClass::from_bitcode(record.operands.get(12).copied().unwrap_or(0));
        let tls_model = ThreadLocal::from_bitcode(record.operands.get(9).copied().unwrap_or(0));
        let unnamed_code = record.operands.get(10).copied().unwrap_or(0);
        let unnamed_addr = unnamed_code == 1;
        let local_unnamed_addr = unnamed_code == 2;
        let externally_initialized = record.operands.get(11).copied().unwrap_or(0) != 0;
        let dso_local = record.operands.get(15).copied().unwrap_or(0) != 0;
        let comdat = self.comdat_ref(record.operands.get(13).copied().unwrap_or(0))?;
        let partition = self.partition_at(
            record.operands.get(16).copied().unwrap_or(0),
            record.operands.get(17).copied().unwrap_or(0),
        )?;
        let attr_id = record.operands.get(14).copied().unwrap_or(0);
        let attr_group = if attr_id == 0 {
            None
        } else {
            match self.function_attributes_in_list(attr_id)? {
                Some(attrs) => Some(self.list_attribute_group(&attrs)?),
                None => None,
            }
        };
        let sanitizer = record.operands.get(18).copied().unwrap_or(0);
        if sanitizer & !u64::from(GLOBAL_SANITIZE_ALL) != 0 {
            return Err(Error::bitcode(format!(
                "unsupported global sanitizer mask {sanitizer}"
            )));
        }
        let code_model = CodeModel::from_bitcode(record.operands.get(19).copied().unwrap_or(0))
            .ok_or_else(|| Error::bitcode("unsupported global code model"))?;
        let symbol = self.module.intern(&name);
        let id = self.module.define_global_or_insert(Global {
            name: symbol,
            kind: GlobalKind::Variable,
            ty,
            init: None,
            linkage,
            visibility,
            dll_storage,
            is_const,
            tls_model,
            unnamed_addr,
            local_unnamed_addr,
            dso_local,
            externally_initialized,
            addrspace,
            align,
            section,
            partition,
            code_model,
            no_sanitize_address: sanitizer & 1 != 0,
            no_sanitize_hwaddress: sanitizer & 2 != 0,
            sanitize_memtag: sanitizer & 4 != 0,
            sanitize_address_dyninit: sanitizer & 8 != 0,
            comdat,
            attr_group,
            metadata: None,
        });
        if unnamed {
            self.module.mark_unnamed_global(id);
        }
        self.values.push(ValueRef::Global(id));
        if init != 0 {
            self.pending_globals.push((id, (init - 1) as u32));
        }
        Ok(())
    }

    fn read_alias(&mut self, record: &Record) -> Result<()> {
        let name = self.name_from(
            record.operands.first().copied().unwrap_or(0),
            record.operands.get(1).copied().unwrap_or(0),
        )?;
        let unnamed = name.is_empty();
        let name = if unnamed { self.unnamed_name() } else { name };
        let ty = self.type_at(record.operands.get(2).copied().unwrap_or(0))?;
        let addrspace = u32::try_from(record.operands.get(3).copied().unwrap_or(0))
            .map_err(|_| Error::bitcode("alias address space is out of range"))?;
        let aliasee = record.operands.get(4).copied().unwrap_or(0);
        let linkage = decode_linkage(record.operands.get(5).copied().unwrap_or(0));
        let visibility = decode_visibility(record.operands.get(6).copied().unwrap_or(0));
        let ifunc = record.code == MODULE_IFUNC;
        // IFUNCs encode DSO locality where aliases put the DLL storage class,
        // and have no thread-local or unnamed-address fields.
        let tls_model = if ifunc {
            ThreadLocal::None
        } else {
            ThreadLocal::from_bitcode(record.operands.get(8).copied().unwrap_or(0))
        };
        let unnamed_code = if ifunc {
            0
        } else {
            record.operands.get(9).copied().unwrap_or(0)
        };
        let unnamed_addr = unnamed_code == 1;
        let local_unnamed_addr = unnamed_code == 2;
        let dll_storage = if ifunc {
            DllStorageClass::None
        } else {
            DllStorageClass::from_bitcode(record.operands.get(7).copied().unwrap_or(0))
        };
        let dso_local = record
            .operands
            .get(if ifunc { 7 } else { 10 })
            .copied()
            .unwrap_or(0)
            != 0;
        let partition = self.partition_at(
            record
                .operands
                .get(if ifunc { 8 } else { 11 })
                .copied()
                .unwrap_or(0),
            record
                .operands
                .get(if ifunc { 9 } else { 12 })
                .copied()
                .unwrap_or(0),
        )?;
        let symbol = self.module.intern(&name);
        let id = self.module.define_global_or_insert(Global {
            name: symbol,
            kind: if record.code == MODULE_IFUNC {
                GlobalKind::IFunc
            } else {
                GlobalKind::Alias
            },
            ty,
            init: None,
            linkage,
            visibility,
            dll_storage,
            is_const: false,
            tls_model,
            unnamed_addr,
            local_unnamed_addr,
            dso_local,
            externally_initialized: false,
            addrspace,
            align: None,
            section: None,
            partition,
            code_model: CodeModel::None,
            no_sanitize_address: false,
            no_sanitize_hwaddress: false,
            sanitize_memtag: false,
            sanitize_address_dyninit: false,
            comdat: None,
            attr_group: None,
            metadata: None,
        });
        if unnamed {
            self.module.mark_unnamed_global(id);
        }
        self.values.push(ValueRef::Global(id));
        self.pending_globals.push((id, aliasee as u32));
        Ok(())
    }

    fn read_alias_v1(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 4 {
            return Err(Error::bitcode("invalid alias record"));
        }
        let ty = self.type_at(record.operands.at(0)?)?;
        let addrspace = u32::try_from(record.operands.at(1)?)
            .map_err(|_| Error::bitcode("alias address space is out of range"))?;
        let aliasee = record.operands.at(2)? as u32;
        let raw_linkage = record.operands.at(3)?;
        let ifunc = record.code == MODULE_IFUNC;
        let visibility = decode_visibility(record.operands.get(4).copied().unwrap_or(0));
        let (dll_storage, tls_model, unnamed_code, dso_local, partition_a, partition_b) = if ifunc {
            (
                DllStorageClass::None,
                ThreadLocal::None,
                0,
                record.operands.get(5).copied().unwrap_or(0) != 0,
                record.operands.get(6).copied().unwrap_or(0),
                record.operands.get(7).copied().unwrap_or(0),
            )
        } else {
            (
                DllStorageClass::from_bitcode(record.operands.get(5).copied().unwrap_or(0)),
                ThreadLocal::from_bitcode(record.operands.get(6).copied().unwrap_or(0)),
                record.operands.get(7).copied().unwrap_or(0),
                record.operands.get(8).copied().unwrap_or(0) != 0,
                record.operands.get(9).copied().unwrap_or(0),
                record.operands.get(10).copied().unwrap_or(0),
            )
        };
        let partition = self.partition_at(partition_a, partition_b)?;
        let name = self.unnamed_name();
        let symbol = self.module.intern(&name);
        let id = self.module.define_global_or_insert(Global {
            name: symbol,
            kind: if ifunc {
                GlobalKind::IFunc
            } else {
                GlobalKind::Alias
            },
            ty,
            init: None,
            linkage: decode_linkage(raw_linkage),
            visibility,
            dll_storage,
            is_const: false,
            tls_model,
            unnamed_addr: unnamed_code == 1,
            local_unnamed_addr: unnamed_code == 2,
            dso_local,
            externally_initialized: false,
            addrspace,
            align: None,
            section: None,
            partition,
            code_model: CodeModel::None,
            no_sanitize_address: false,
            no_sanitize_hwaddress: false,
            sanitize_memtag: false,
            sanitize_address_dyninit: false,
            comdat: None,
            attr_group: None,
            metadata: None,
        });
        self.values.push(ValueRef::Global(id));
        self.pending_globals.push((id, aliasee));
        Ok(())
    }

    fn read_alias_old(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 3 {
            return Err(Error::bitcode("invalid old alias record"));
        }
        let ptr_index = record.operands.at(0)?;
        let ptr_ty = self.type_at(ptr_index)?;
        let addrspace = match self.module.types.get(ptr_ty) {
            Type::Pointer(addrspace) => *addrspace,
            _ => return Err(Error::bitcode("old alias type is not a pointer")),
        };
        let ty = self
            .old_pointer_elements
            .get(&(ptr_index as usize))
            .copied()
            .unwrap_or(ptr_ty);
        let aliasee = record.operands.at(1)? as u32;
        let raw_linkage = record.operands.at(2)?;
        let linkage = decode_linkage(raw_linkage);
        let dll_storage = if record.operands.len() > 4 {
            DllStorageClass::from_bitcode(record.operands.at(4)?)
        } else {
            match raw_linkage {
                5 => DllStorageClass::Import,
                6 => DllStorageClass::Export,
                _ => DllStorageClass::None,
            }
        };
        let visibility = decode_visibility(record.operands.get(3).copied().unwrap_or(0));
        let tls_model = ThreadLocal::from_bitcode(record.operands.get(5).copied().unwrap_or(0));
        let unnamed_code = record.operands.get(6).copied().unwrap_or(0);
        let dso_local = record.operands.get(7).copied().unwrap_or(0) != 0;
        let partition = self.partition_at(
            record.operands.get(8).copied().unwrap_or(0),
            record.operands.get(9).copied().unwrap_or(0),
        )?;
        let name = self.unnamed_name();
        let symbol = self.module.intern(&name);
        let id = self.module.define_global_or_insert(Global {
            name: symbol,
            kind: GlobalKind::Alias,
            ty,
            init: None,
            linkage,
            visibility,
            dll_storage,
            is_const: false,
            tls_model,
            unnamed_addr: unnamed_code == 1,
            local_unnamed_addr: unnamed_code == 2,
            dso_local,
            externally_initialized: false,
            addrspace,
            align: None,
            section: None,
            partition,
            code_model: CodeModel::None,
            no_sanitize_address: false,
            no_sanitize_hwaddress: false,
            sanitize_memtag: false,
            sanitize_address_dyninit: false,
            comdat: None,
            attr_group: None,
            metadata: None,
        });
        self.module.mark_unnamed_global(id);
        self.values.push(ValueRef::Global(id));
        self.pending_globals.push((id, aliasee));
        Ok(())
    }

    fn fix_legacy_param_attrs(
        &mut self,
        function: &Function,
        index: usize,
        attrs: &Arc<Vec<Attribute>>,
        pointees: Option<&Vec<Option<TypeId>>>,
        old_types: Option<&Vec<TypeId>>,
    ) -> Arc<Vec<Attribute>> {
        const TYPE_ATTRS: [&str; 6] = [
            "sret",
            "byval",
            "inalloca",
            "preallocated",
            "byref",
            "elementtype",
        ];
        let key = Arc::as_ptr(attrs) as usize;
        let needs_fill = match self.param_needs_fill.get(&key) {
            Some((_, needs_fill)) => *needs_fill,
            None => {
                let needs_fill = attrs.iter().any(|attr| {
                    TYPE_ATTRS
                        .iter()
                        .any(|name| attr.0 == *name || attr.0 == format!("{name}(ptr)"))
                });
                self.param_needs_fill
                    .insert(key, (Arc::clone(attrs), needs_fill));
                needs_fill
            }
        };
        if !needs_fill {
            return attrs.clone();
        }
        let pointee = pointees.and_then(|pointees| pointees.get(index).copied().flatten());
        let sret_ty = pointee
            .or_else(|| old_types.and_then(|types| types.get(index).copied()))
            .or_else(|| match self.module.types.get(function.ty) {
                Type::Function { params, .. } => params.get(index).copied(),
                _ => None,
            });
        let cache_key = (Arc::as_ptr(attrs) as usize, pointee, sret_ty);
        if let Some(fixed) = self.fixed_param_attrs.get(&cache_key) {
            return Arc::clone(fixed);
        }
        let mut fixed = attrs.as_ref().clone();
        for attr in &mut fixed {
            let Some(name) = TYPE_ATTRS
                .iter()
                .find(|name| attr.0 == **name || attr.0 == format!("{name}(ptr)"))
            else {
                continue;
            };
            let ty = if *name == "sret" { sret_ty } else { pointee };
            let Some(ty) = ty else {
                continue;
            };
            let mut text = String::from(*name);
            text.push('(');
            llvm_rust_ir::ty::write_type(&mut text, &self.module.types, ty);
            text.push(')');
            attr.0 = text;
        }
        let fixed = Arc::new(fixed);
        self.fixed_param_attrs.insert(cache_key, Arc::clone(&fixed));
        fixed
    }

    fn read_function_v1(&mut self, record: &Record) -> Result<()> {
        let ptr_index = record.operands.first().copied().unwrap_or(0) as usize;
        let ptr_ty = self.type_at(ptr_index as u64)?;
        let ty = self
            .old_pointer_elements
            .get(&ptr_index)
            .copied()
            .unwrap_or(ptr_ty);
        let name = self.unnamed_name();
        let symbol = self.module.intern(&name);
        let mut function = Function::new(symbol, ty);
        function.is_declaration = record.operands.get(2).copied().unwrap_or(0) != 0;
        let raw_linkage = record.operands.get(3).copied().unwrap_or(0);
        let (linkage, dll_storage) = if record.operands.len() > 11 {
            (
                decode_linkage(raw_linkage),
                DllStorageClass::from_bitcode(record.operands.at(11)?),
            )
        } else {
            (
                decode_linkage(raw_linkage),
                match raw_linkage {
                    5 => DllStorageClass::Import,
                    6 => DllStorageClass::Export,
                    _ => DllStorageClass::None,
                },
            )
        };
        function.linkage = linkage;
        function.set_dll_storage(dll_storage);
        function.visibility = decode_visibility(record.operands.get(7).copied().unwrap_or(0));
        function.set_align(decode_align(record.operands.get(5).copied().unwrap_or(0))?);
        function.set_section(self.section_at(record.operands.get(6).copied().unwrap_or(0))?);
        function.set_gc(self.gc_at(record.operands.get(8).copied().unwrap_or(0))?);
        let unnamed_code = record.operands.get(9).copied().unwrap_or(0);
        function.unnamed_addr = unnamed_code == 1;
        function.local_unnamed_addr = unnamed_code == 2;
        if let Some(comdat) = self.comdat_ref(record.operands.get(12).copied().unwrap_or(0))? {
            function.set_comdat(Some(comdat));
        } else if let Some(comdat) = self.module.comdat_named(symbol) {
            function.set_comdat(Some(comdat.name));
        }
        function.calling_conv = record.operands.get(1).copied().unwrap_or(0) as u32;
        function.dso_local = record.operands.get(15).copied().unwrap_or(0) != 0;
        function.addrspace = u32::try_from(record.operands.get(16).copied().unwrap_or(0))
            .map_err(|_| Error::bitcode("function address space is out of range"))?;
        if let Type::Function { params, .. } = self.module.types.get(ty) {
            for &param in params {
                function.add_param(None, param, Vec::new());
            }
        }
        let attr_id = record.operands.get(4).copied().unwrap_or(0);
        let attr_list = if attr_id != 0 && attr_id as usize <= self.attr_lists.len() {
            self.attribute_list(attr_id)?
        } else {
            Arc::new(Vec::new())
        };
        // One lookup per function: a param attribute list can name every
        // parameter, and cloning the pointee list per entry was quadratic.
        let old_param_types = self.old_function_param_types.get(&ptr_index).cloned();
        let old_pointees = self
            .old_function_param_pointees
            .get(&ptr_index)
            .cloned()
            .or_else(|| {
                self.old_type_elements
                    .get(&ptr_index)
                    .and_then(|index| self.old_function_param_pointees.get(index).cloned())
            });
        for (index, attrs) in attr_list.iter() {
            match *index {
                0 => function.ret_attrs = attrs.clone(),
                u32::MAX => self.set_function_attrs(&mut function, attrs)?,
                _ => {
                    let param = *index as usize - 1;
                    if param < function.param_count() {
                        let attrs = self.fix_legacy_param_attrs(
                            &function,
                            param,
                            attrs,
                            old_pointees.as_ref(),
                            old_param_types.as_ref(),
                        );
                        function.set_param_attrs(param, attrs);
                    }
                }
            }
        }
        let id = self.module.define_function_or_insert(function);
        let personality = record.operands.get(14).copied().unwrap_or(0);
        if personality != 0 {
            let personality = u32::try_from(personality - 1)
                .map_err(|_| Error::bitcode("personality value id is out of range"))?;
            self.pending_personalities.push((id, personality));
        }
        let prefix = record.operands.get(13).copied().unwrap_or(0);
        if prefix != 0 {
            let prefix = u32::try_from(prefix - 1)
                .map_err(|_| Error::bitcode("prefix value id is out of range"))?;
            self.pending_prefixes.push((id, prefix));
        }
        let prologue = record.operands.get(10).copied().unwrap_or(0);
        if prologue != 0 {
            let prologue = u32::try_from(prologue - 1)
                .map_err(|_| Error::bitcode("prologue value id is out of range"))?;
            self.pending_prologues.push((id, prologue));
        }
        // Named by the value symbol table, if at all: a function it does not
        // name prints as a numbered slot, as for a global.
        self.module.mark_unnamed_function(id);
        self.values.push(ValueRef::Function(id));
        let pointees = self
            .old_function_param_pointees
            .get(&ptr_index)
            .cloned()
            .or_else(|| {
                self.old_type_elements
                    .get(&ptr_index)
                    .and_then(|fn_index| self.old_function_param_pointees.get(fn_index).cloned())
            });
        if let Some(pointees) = pointees {
            self.set_function_param_pointees(id, pointees);
        }
        let ret_pointee = self
            .old_function_ret_pointees
            .get(&ptr_index)
            .or_else(|| {
                self.old_type_elements
                    .get(&ptr_index)
                    .and_then(|fn_index| self.old_function_ret_pointees.get(fn_index))
            })
            .copied();
        if let Some(pointee) = ret_pointee {
            self.function_ret_pointees.insert(id, pointee);
        }
        if !self.module.functions[id].is_declaration {
            self.defined_functions.push(id);
        }
        Ok(())
    }

    fn read_function(&mut self, record: &Record) -> Result<()> {
        if self.module_version <= 1 {
            return self.read_function_v1(record);
        }
        let name = self.name_from(
            record.operands.first().copied().unwrap_or(0),
            record.operands.get(1).copied().unwrap_or(0),
        )?;
        let unnamed = name.is_empty();
        let name = if unnamed { self.unnamed_name() } else { name };
        let ty = self.type_at(record.operands.get(2).copied().unwrap_or(0))?;
        let calling_conv = record.operands.get(3).copied().unwrap_or(0) as u32;
        let is_declaration = record.operands.get(4).copied().unwrap_or(0) != 0;
        let linkage = decode_linkage(record.operands.get(5).copied().unwrap_or(0));
        let align = decode_align(record.operands.get(7).copied().unwrap_or(0))?;
        let section = self.section_at(record.operands.get(8).copied().unwrap_or(0))?;
        let gc = self.gc_at(record.operands.get(10).copied().unwrap_or(0))?;
        let visibility = decode_visibility(record.operands.get(9).copied().unwrap_or(0));
        let dll_storage =
            DllStorageClass::from_bitcode(record.operands.get(13).copied().unwrap_or(0));
        let unnamed_code = record.operands.get(11).copied().unwrap_or(0);
        let unnamed_addr = unnamed_code == 1;
        let local_unnamed_addr = unnamed_code == 2;
        let dso_local = record.operands.get(17).copied().unwrap_or(0) != 0;
        let comdat = self.comdat_ref(record.operands.get(14).copied().unwrap_or(0))?;
        let symbol = self.module.intern(&name);
        let mut function = Function::new(symbol, ty);
        function.is_declaration = is_declaration;
        function.linkage = linkage;
        if align.is_some() {
            function.set_align(align);
        }
        function.visibility = visibility;
        function.set_dll_storage(dll_storage);
        function.unnamed_addr = unnamed_addr;
        function.local_unnamed_addr = local_unnamed_addr;
        function.dso_local = dso_local;
        if comdat.is_some() {
            function.set_comdat(comdat);
        }
        if section.is_some() {
            function.set_section(section);
        }
        if gc.is_some() {
            function.set_gc(gc);
        }
        function.calling_conv = calling_conv;
        function.addrspace = u32::try_from(record.operands.get(18).copied().unwrap_or(0))
            .map_err(|_| Error::bitcode("function address space is out of range"))?;
        if let Some(partition) = self.partition_at(
            record.operands.get(19).copied().unwrap_or(0),
            record.operands.get(20).copied().unwrap_or(0),
        )? {
            function.set_partition(Some(partition));
        }
        function.set_preferred_align(decode_align(record.operands.get(21).copied().unwrap_or(0))?);
        if let Type::Function { params, .. } = self.module.types.get(ty) {
            for &param in params {
                function.add_param(None, param, Vec::new());
            }
        }
        let type_index = record.operands.get(2).copied().unwrap_or(0) as usize;
        let param_pointees = if self.old_function_param_pointees.is_empty() {
            None
        } else {
            self.old_function_param_pointees.get(&type_index).cloned()
        };
        let ret_pointee = if self.old_function_ret_pointees.is_empty() {
            None
        } else {
            self.old_function_ret_pointees.get(&type_index).copied()
        };
        let old_param_types = if self.old_function_param_types_by_id.is_empty() {
            None
        } else {
            self.old_function_param_types_by_id.get(&ty).cloned()
        };
        let attr_list = self.attribute_list(record.operands.get(6).copied().unwrap_or(0))?;
        for (index, attrs) in attr_list.iter() {
            match *index {
                0 => function.ret_attrs = attrs.clone(),
                u32::MAX => self.set_function_attrs(&mut function, attrs)?,
                _ => {
                    let param = *index as usize - 1;
                    if param >= function.param_count() {
                        return Err(Error::bitcode(format!(
                            "attribute index {index} is out of range"
                        )));
                    }
                    let attrs = self.fix_legacy_param_attrs(
                        &function,
                        param,
                        attrs,
                        param_pointees.as_ref(),
                        old_param_types.as_ref(),
                    );
                    function.set_param_attrs(param, attrs);
                }
            }
        }
        let id = self.module.define_function_or_insert(function);
        if let Some(pointees) = param_pointees {
            self.set_function_param_pointees(id, pointees);
        }
        if let Some(pointee) = ret_pointee {
            self.function_ret_pointees.insert(id, pointee);
        }
        let personality = record.operands.get(16).copied().unwrap_or(0);
        if personality != 0 {
            let personality = u32::try_from(personality - 1)
                .map_err(|_| Error::bitcode("personality value id is out of range"))?;
            self.pending_personalities.push((id, personality));
        }
        let prefix = record.operands.get(15).copied().unwrap_or(0);
        if prefix != 0 {
            let prefix = u32::try_from(prefix - 1)
                .map_err(|_| Error::bitcode("prefix value id is out of range"))?;
            self.pending_prefixes.push((id, prefix));
        }
        let prologue = record.operands.get(12).copied().unwrap_or(0);
        if prologue != 0 {
            let prologue = u32::try_from(prologue - 1)
                .map_err(|_| Error::bitcode("prologue value id is out of range"))?;
            self.pending_prologues.push((id, prologue));
        }
        if unnamed {
            self.module.mark_unnamed_function(id);
        }
        self.values.push(ValueRef::Function(id));
        if !is_declaration {
            self.defined_functions.push(id);
        }
        Ok(())
    }

    fn read_constants(&mut self, block: &Block, module_level: bool) -> Result<()> {
        let mut current_ty = None;
        let mut current_type_index = None;
        let mut records = Vec::new();
        for record in block.records() {
            if record.code == CST_SETTYPE {
                let type_index = record.operands.first().copied().unwrap_or(0);
                current_type_index = Some(type_index);
                current_ty = Some(self.type_at(type_index)?);
                continue;
            }
            let ty = current_ty.ok_or_else(|| Error::bitcode("constant without a type"))?;
            records.push((
                record.code,
                ty,
                record,
                current_type_index.ok_or_else(|| Error::bitcode("constant without a type"))?,
            ));
        }
        if !module_level {
            return Err(Error::bitcode(
                "module constants block without a value base",
            ));
        }
        let ids: Vec<ConstId> = records
            .iter()
            .map(|(_, ty, _, _)| self.module.add_constant_slot(*ty))
            .collect();
        if self.old_type_ids.enabled {
            let base = self.values.len() as u32;
            note_constant_type_ids(block, base, &mut self.old_type_ids.values);
        }
        self.values
            .extend(ids.iter().copied().map(ValueRef::Constant));
        let slots_end = ids.last().map_or(0, |id| id.raw() + 1);
        let mut pending_bitcasts = Vec::new();
        for (index, (code, ty, record, type_index)) in records.iter().enumerate() {
            let id = ids[index];
            self.constant_type_index = Some(*type_index);
            self.unfilled_constants = id.raw()..slots_end;
            let decoded = self.read_constant_kind_with_locals(*code, *ty, record, None, 0);
            self.unfilled_constants = 0..0;
            let (kind, pending) = decoded?;
            self.module.constants[id] = Constant::new(*ty, kind);
            if let Some((function, block)) = pending {
                self.note_block_address(id, function, block);
            }
            if let Some(cast) = self.pending_bitcast.take() {
                self.deferred_bitcasts.insert(id.raw());
                pending_bitcasts.push((id, cast));
            }
        }
        self.fold_pending_bitcasts(pending_bitcasts);
        Ok(())
    }

    /// Folds the bitcasts whose source was not known when they were read,
    /// now that every slot of their block is filled.
    ///
    /// A cast whose source is another of these casts waits until that one is
    /// decided, as C++ materializes an operand before its user: in record
    /// order a user could be decided first and stay unfolded, and a second
    /// write and read would then fold it. Each cast is asked once, and once
    /// more when the cast it waits for is decided.
    fn fold_pending_bitcasts(&mut self, casts: Vec<(ConstId, (TypeId, TypeId, ConstId))>) {
        let mut waiting: FastHashMap<u32, Vec<usize>> = FastHashMap::default();
        let mut queue: Vec<usize> = (0..casts.len()).rev().collect();
        while let Some(index) = queue.pop() {
            let (id, (target, source_ty, value)) = casts[index];
            if let AllOnes::Pending(slot) = self.all_ones_answer(value)
                && self.deferred_bitcasts.contains(&slot)
            {
                waiting.entry(slot).or_default().push(index);
                continue;
            }
            if let Some(kind) = self.fold_bitcast(target, source_ty, value) {
                self.module.constants[id] = Constant::new(target, kind);
            }
            self.pending_bitcast = None;
            self.deferred_bitcasts.remove(&id.raw());
            if let Some(users) = waiting.remove(&id.raw()) {
                queue.extend(users.into_iter().rev());
            }
        }
        // Casts still waiting form a cycle, which the module's cycle check
        // rejects: they stay expressions.
        self.deferred_bitcasts.clear_for_reuse();
    }

    fn validate_constant_cycles(&self) -> Result<()> {
        enum Frame {
            Enter(ConstId),
            Exit(ConstId),
        }
        let mut state = vec![0u8; self.module.constants.len()];
        let mut stack = Vec::new();
        for (id, _) in self.module.constants.iter() {
            if state[id.index()] == 2 {
                continue;
            }
            stack.push(Frame::Enter(id));
            while let Some(frame) = stack.pop() {
                match frame {
                    Frame::Enter(id) if id.index() >= state.len() => {
                        return Err(Error::bitcode("constant reference is out of range"));
                    }
                    Frame::Enter(id) => match state[id.index()] {
                        1 => return Err(Error::bitcode("cyclic constant reference")),
                        2 => {}
                        _ => {
                            state[id.index()] = 1;
                            stack.push(Frame::Exit(id));
                            for child in constant_refs(&self.module.constant(id).kind) {
                                stack.push(Frame::Enter(child));
                            }
                        }
                    },
                    Frame::Exit(id) => state[id.index()] = 2,
                }
            }
        }
        Ok(())
    }

    fn debug_metadata_opt(&mut self, bc_id: u64) -> Result<Option<MetadataId>> {
        if bc_id == 0 {
            Ok(None)
        } else {
            Ok(Some(self.metadata_slot(bc_id)?))
        }
    }

    fn debug_metadata_or_int(
        &mut self,
        encoded: u64,
        is_metadata: bool,
    ) -> Result<Option<MetadataId>> {
        if is_metadata {
            return self.debug_metadata_opt(encoded);
        }
        if encoded == 0 {
            return Ok(None);
        }
        let ty = self.module.types.int(64);
        let value = self.module.const_int(ty, u128::from(encoded));
        Ok(Some(self.module.add_metadata_value(ty, value)))
    }

    fn debug_unsigned_metadata(&mut self, encoded: u64) -> Result<Option<MetadataId>> {
        let ty = self.module.types.int(64);
        let value = self.module.const_int(ty, u128::from(encoded));
        Ok(Some(self.module.add_metadata_value(ty, value)))
    }

    fn debug_legacy_signed_metadata(&mut self, encoded: u64) -> Result<MetadataId> {
        let ty = self.module.types.int(64);
        let value = decode_legacy_signed(encoded) as i128 as u128;
        let value = self.module.const_int(ty, value);
        Ok(self.module.add_metadata_value(ty, value))
    }

    fn debug_u32(value: u64) -> u32 {
        value as u32
    }

    fn push_debug(&mut self, distinct: bool, kind: DebugKind) -> Result<()> {
        self.push_debug_id(distinct, kind).map(|_| ())
    }

    fn push_debug_id(&mut self, distinct: bool, kind: DebugKind) -> Result<MetadataId> {
        self.push_metadata(Metadata::Debug(Box::new(DebugNode { distinct, kind })))
    }

    fn read_debug_location(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 5 {
            return Err(Error::bitcode("invalid DILocation record"));
        }
        let distinct = record.operands.at(0)? & 1 != 0;
        let line = Self::debug_u32(record.operands.at(1)?);
        let column = debug::location_column(Self::debug_u32(record.operands.at(2)?));
        let scope = Some(
            self.metadata_slot(
                record
                    .operands
                    .at(3)?
                    .checked_add(1)
                    .ok_or_else(|| Error::bitcode("DILocation scope id overflow"))?,
            )?,
        );
        let inlined_at = self.debug_metadata_opt(record.operands.at(4)?)?;
        let implicit_code = record.operands.len() >= 6 && record.operands.at(5)? != 0;
        let atom_group = if record.operands.len() >= 8 {
            debug::location_atom_group(record.operands.at(6)?)
        } else {
            0
        };
        let atom_rank = if record.operands.len() >= 8 {
            record.operands.at(7)? as u8
        } else {
            0
        };
        let location = DebugLocation {
            line,
            column,
            atom_rank,
            implicit_code,
            scope,
            inlined_at,
            atom_group,
        };
        let id = self.push_metadata(Metadata::Location { distinct, location })?;
        if !distinct {
            self.location_ids.insert(location, id);
        }
        Ok(())
    }

    fn read_debug_file(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() != 3 && record.operands.len() != 5 && record.operands.len() != 6 {
            return Err(Error::bitcode("invalid DIFile record"));
        }
        let distinct = record.operands.at(0)? != 0;
        let filename = self.debug_metadata_opt(record.operands.at(1)?)?;
        let directory = self.debug_metadata_opt(record.operands.at(2)?)?;
        let (checksum_kind, checksum) = if record.operands.len() > 4
            && record.operands.at(3)? != 0
            && record.operands.at(4)? != 0
        {
            (
                Self::debug_u32(record.operands.at(3)?),
                self.debug_metadata_opt(record.operands.at(4)?)?,
            )
        } else {
            (0, None)
        };
        let source = if record.operands.len() > 5 {
            self.debug_metadata_opt(record.operands.at(5)?)?
        } else {
            None
        };
        self.push_debug(
            distinct,
            DebugKind::File {
                filename,
                directory,
                checksum_kind,
                checksum,
                source,
            },
        )
    }

    fn read_debug_macro(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() != 5 {
            return Err(Error::bitcode("invalid DIMacro record"));
        }
        let distinct = record.operands.at(0)? != 0;
        let macinfo = Self::debug_u32(record.operands.at(1)?);
        let line = Self::debug_u32(record.operands.at(2)?);
        let name = self.debug_metadata_opt(record.operands.at(3)?)?;
        let value = self.debug_metadata_opt(record.operands.at(4)?)?;
        self.push_debug(
            distinct,
            DebugKind::Macro {
                macinfo,
                line,
                name,
                value,
            },
        )
    }

    fn read_debug_macro_file(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() != 5 {
            return Err(Error::bitcode("invalid DIMacroFile record"));
        }
        let distinct = record.operands.at(0)? != 0;
        let macinfo = Self::debug_u32(record.operands.at(1)?);
        let line = Self::debug_u32(record.operands.at(2)?);
        let file = self.debug_metadata_opt(record.operands.at(3)?)?;
        let nodes = self.debug_metadata_opt(record.operands.at(4)?)?;
        self.push_debug(
            distinct,
            DebugKind::MacroFile {
                macinfo,
                line,
                file,
                nodes,
            },
        )
    }

    fn read_debug_template_type_parameter(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 3 {
            return Err(Error::bitcode("invalid DITemplateTypeParameter record"));
        }
        let distinct = record.operands.at(0)? != 0;
        let name = self.debug_metadata_opt(record.operands.at(1)?)?;
        let ty = self.debug_metadata_opt(record.operands.at(2)?)?;
        let defaulted = record.operands.get(3).copied().unwrap_or(0) != 0;
        self.push_debug(
            distinct,
            DebugKind::TemplateTypeParameter {
                name,
                ty,
                defaulted,
            },
        )
    }

    fn read_debug_template_value_parameter(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 5 {
            return Err(Error::bitcode("invalid DITemplateValueParameter record"));
        }
        let distinct = record.operands.at(0)? != 0;
        let tag = Self::debug_u32(record.operands.at(1)?);
        let name = self.debug_metadata_opt(record.operands.at(2)?)?;
        let ty = self.debug_metadata_opt(record.operands.at(3)?)?;
        let (defaulted, value) = if record.operands.len() == 6 {
            (
                record.operands.at(4)? != 0,
                self.debug_metadata_opt(record.operands.at(5)?)?,
            )
        } else {
            (false, self.debug_metadata_opt(record.operands.at(4)?)?)
        };
        self.push_debug(
            distinct,
            DebugKind::TemplateValueParameter {
                tag,
                name,
                ty,
                defaulted,
                value,
            },
        )
    }

    fn read_debug_namespace(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 3 {
            return Err(Error::bitcode("invalid DINamespace record"));
        }
        let distinct = record.operands.at(0)? & 1 != 0;
        let export_symbols = record.operands.at(0)? & 2 != 0;
        let (scope, name) = if record.operands.len() == 3 {
            (record.operands.at(1)?, record.operands.at(2)?)
        } else {
            (record.operands.at(1)?, record.operands.at(3)?)
        };
        let scope = self.debug_metadata_opt(scope)?;
        let name = self.debug_metadata_opt(name)?;
        self.push_debug(
            distinct,
            DebugKind::Namespace {
                scope,
                name,
                export_symbols,
            },
        )
    }

    fn read_debug_imported_entity(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 6 || record.operands.len() > 8 {
            return Err(Error::bitcode("invalid DIImportedEntity record"));
        }
        let operands = &record.operands;
        let distinct = operands.at(0)? != 0;
        let tag = Self::debug_u32(operands.at(1)?);
        let scope = self.debug_metadata_opt(operands.at(2)?)?;
        let entity = self.debug_metadata_opt(operands.at(3)?)?;
        let has_file = operands.len() >= 7;
        let line = if has_file {
            Self::debug_u32(operands.at(4)?)
        } else {
            0
        };
        let name = self.debug_metadata_opt(operands.at(5)?)?;
        let file = if has_file {
            self.debug_metadata_opt(operands.at(6)?)?
        } else {
            None
        };
        let elements = if operands.len() >= 8 {
            self.debug_metadata_opt(operands.at(7)?)?
        } else {
            None
        };
        self.push_debug(
            distinct,
            DebugKind::ImportedEntity {
                tag,
                name,
                scope,
                entity,
                file,
                line,
                elements,
            },
        )
    }

    fn read_debug_global_variable(&mut self, record: &Record) -> Result<()> {
        let operands = &record.operands;
        if operands.len() < 11 || operands.len() > 13 {
            return Err(Error::bitcode("invalid DIGlobalVariable record"));
        }
        let distinct = operands.at(0)? & 1 != 0;
        let version = operands.at(0)? >> 1;
        if version > 2 {
            return Err(Error::bitcode("unsupported DIGlobalVariable version"));
        }
        let scope = self.debug_metadata_opt(operands.at(1)?)?;
        let name = self.debug_metadata_opt(operands.at(2)?)?;
        let linkage_name = self.debug_metadata_opt(operands.at(3)?)?;
        let file = self.debug_metadata_opt(operands.at(4)?)?;
        let line = Self::debug_u32(operands.at(5)?);
        let ty = self.debug_metadata_opt(operands.at(6)?)?;
        let is_local = operands.at(7)? != 0;
        let is_definition = operands.at(8)? != 0;
        let (declaration, template_params, align, annotations) = if version == 2 {
            (
                self.debug_metadata_opt(operands.at(9)?)?,
                self.debug_metadata_opt(operands.at(10)?)?,
                Self::debug_u32(operands.at(11)?),
                self.debug_metadata_opt(operands.get(12).copied().unwrap_or(0))?,
            )
        } else {
            (
                self.debug_metadata_opt(operands.at(10)?)?,
                None,
                operands.get(11).copied().map(Self::debug_u32).unwrap_or(0),
                None,
            )
        };
        let kind = DebugKind::GlobalVariable {
            name,
            linkage_name,
            scope,
            file,
            line,
            ty,
            is_local,
            is_definition,
            declaration,
            template_params,
            align,
            annotations,
        };
        if version != 0 {
            return self.push_debug(distinct, kind);
        }
        self.need_upgrade_to_dgve = true;
        let mut expression = self.debug_metadata_opt(operands.at(9)?)?;
        let mut attach = None;
        if let Some(id) = expression
            && let Metadata::Value { value, .. } = self.module.metadata(id)
        {
            match &self.module.constants[*value].kind {
                ConstKind::Global(global) => {
                    attach = Some(*global);
                    expression = None;
                }
                ConstKind::Int(value) => {
                    let value = *value as u64;
                    expression = Some(self.module.add_metadata(Metadata::Debug(Box::new(
                        DebugNode {
                            distinct: false,
                            kind: DebugKind::Expression {
                                elements: vec![0x10, value, 0x9f],
                            },
                        },
                    ))));
                }
                _ => expression = None,
            }
        }
        if let Some(expression) = expression {
            let variable = self
                .module
                .add_metadata(Metadata::Debug(Box::new(DebugNode { distinct, kind })));
            return self.push_debug(
                true,
                DebugKind::GlobalVariableExpression {
                    variable: Some(variable),
                    expression: Some(expression),
                },
            );
        }
        let variable = self.push_debug_id(distinct, kind)?;
        if let Some(global) = attach {
            let node = self.variable_expression(variable);
            self.module.globals[global].push_metadata(MetadataAttachment {
                kind: "dbg".to_string(),
                node,
            });
        }
        Ok(())
    }

    /// The one expression (`GlobalVariableExpression` in C++) that takes the
    /// place of a version 0 variable in globals and compile units.
    fn variable_expression(&mut self, variable: MetadataId) -> MetadataId {
        if let Some(&node) = self.variable_expressions.get(&variable) {
            return node;
        }
        let debug = |distinct, kind| Metadata::Debug(Box::new(DebugNode { distinct, kind }));
        let expression = self.module.add_metadata(debug(
            false,
            DebugKind::Expression {
                elements: Vec::new(),
            },
        ));
        let node = self.module.add_metadata(debug(
            true,
            DebugKind::GlobalVariableExpression {
                variable: Some(variable),
                expression: Some(expression),
            },
        ));
        self.variable_expressions.insert(variable, node);
        node
    }

    fn read_debug_global_variable_expression(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() != 3 {
            return Err(Error::bitcode("invalid DIGlobalVariableExpression record"));
        }
        let distinct = record.operands.at(0)? != 0;
        let variable = self.debug_metadata_opt(record.operands.at(1)?)?;
        let expression = self.debug_metadata_opt(record.operands.at(2)?)?;
        self.push_debug(
            distinct,
            DebugKind::GlobalVariableExpression {
                variable,
                expression,
            },
        )
    }

    fn read_debug_derived_type(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 12 || record.operands.len() > 15 {
            return Err(Error::bitcode("invalid DIDerivedType record"));
        }
        let operands = &record.operands;
        let distinct = operands.at(0)? & 1 != 0;
        let size_is_metadata = operands.at(0)? & 2 != 0;
        let tag = Self::debug_u32(operands.at(1)?);
        let name = self.debug_metadata_opt(operands.at(2)?)?;
        let file = self.debug_metadata_opt(operands.at(3)?)?;
        let line = Self::debug_u32(operands.at(4)?);
        let scope = self.debug_metadata_opt(operands.at(5)?)?;
        let base_type = self.debug_metadata_opt(operands.at(6)?)?;
        let size = self.debug_metadata_or_int(operands.at(7)?, size_is_metadata)?;
        let align = Self::debug_u32(operands.at(8)?);
        let offset = self.debug_metadata_or_int(operands.at(9)?, size_is_metadata)?;
        let flags = Self::debug_u32(operands.at(10)?);
        let extra_data = self.debug_metadata_opt(operands.at(11)?)?;
        let address_space = operands
            .get(12)
            .copied()
            .filter(|v| *v != 0)
            .map(|v| v as u32 - 1);
        let annotations = self.debug_metadata_opt(operands.get(13).copied().unwrap_or(0))?;
        let ptr_auth = operands.get(14).copied().unwrap_or(0);
        self.push_debug(
            distinct,
            DebugKind::DerivedType {
                tag,
                name,
                file,
                line,
                scope,
                base_type,
                size,
                align,
                offset,
                flags,
                extra_data,
                address_space,
                annotations,
                ptr_auth,
            },
        )
    }

    fn read_debug_enumerator(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 3 {
            return Err(Error::bitcode("invalid DIEnumerator record"));
        }
        let distinct = record.operands.at(0)? & 1 != 0;
        let is_unsigned = record.operands.at(0)? & 2 != 0;
        let is_big_int = record.operands.at(0)? & 4 != 0;
        let (bit_width, name_index, value_index) = if is_big_int {
            if record.operands.len() < 4 {
                return Err(Error::bitcode("invalid DIEnumerator record"));
            }
            (Self::debug_u32(record.operands.at(1)?), 2, 3)
        } else {
            (64, 2, 1)
        };
        if bit_width == 0 || bit_width > 192 {
            return Err(Error::bitcode("DIEnumerator width is not in 1..=192"));
        }
        let declared_words = if is_big_int {
            usize::try_from(bit_width.div_ceil(64))
                .map_err(|_| Error::bitcode("invalid DIEnumerator width"))?
        } else {
            1
        };
        let word_count = if is_big_int {
            record
                .operands
                .len()
                .checked_sub(value_index)
                .ok_or_else(|| Error::bitcode("invalid DIEnumerator record"))?
        } else {
            1
        };
        if word_count > declared_words || word_count > 3 {
            return Err(Error::bitcode("invalid DIEnumerator record"));
        }
        let mut limbs = [0u64; 3];
        let decode = if is_big_int {
            decode_signed
        } else {
            decode_legacy_signed
        };
        for (index, word) in record
            .operands
            .slice(value_index..value_index + word_count)?
            .iter()
            .enumerate()
        {
            limbs[index] = decode(*word) as u64;
        }
        let (value, value_high) = debug::mask_wide(
            u128::from(limbs[0]) | (u128::from(limbs[1]) << 64),
            limbs[2],
            bit_width,
            !is_unsigned,
        );
        let name = self.debug_metadata_opt(record.operands.at(name_index)?)?;
        self.push_debug(
            distinct,
            DebugKind::Enumerator {
                value,
                value_high,
                bit_width,
                is_unsigned,
                name,
            },
        )
    }

    fn read_debug_fixed_point_type(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 11 {
            return Err(Error::bitcode("invalid DIFixedPointType record"));
        }
        let operands = &record.operands;
        let distinct = operands.at(0)? & 1 != 0;
        let size_is_metadata = operands.at(0)? & 2 != 0;
        let tag = Self::debug_u32(operands.at(1)?);
        let name = self.debug_metadata_opt(operands.at(2)?)?;
        let size = self.debug_metadata_or_int(operands.at(3)?, size_is_metadata)?;
        let align = Self::debug_u32(operands.at(4)?);
        let encoding = Self::debug_u32(operands.at(5)?);
        let flags = Self::debug_u32(operands.at(6)?);
        let kind = Self::debug_u32(operands.at(7)?);
        let factor = operands.at(8)?;
        let mut offset = 9;
        let numerator = Self::read_wide_apint(operands, &mut offset)?;
        let denominator = Self::read_wide_apint(operands, &mut offset)?;
        let (file, line, scope) = if offset + 3 == operands.len() {
            (
                self.debug_metadata_opt(operands.at(offset)?)?,
                Self::debug_u32(operands.at(offset + 1)?),
                self.debug_metadata_opt(operands.at(offset + 2)?)?,
            )
        } else if offset == operands.len() {
            (None, 0, None)
        } else {
            return Err(Error::bitcode("invalid DIFixedPointType record"));
        };
        self.push_debug(
            distinct,
            DebugKind::FixedPointType {
                tag,
                name,
                scope,
                file,
                line,
                size,
                align,
                encoding,
                flags,
                kind,
                factor,
                numerator,
                denominator,
            },
        )
    }

    fn read_wide_apint(operands: &[u64], offset: &mut usize) -> Result<u128> {
        let Some(&encoded) = operands.get(*offset) else {
            return Err(Error::bitcode("truncated wide integer"));
        };
        *offset += 1;
        let words = usize::try_from(encoded >> 32).unwrap_or(usize::MAX);
        if words > 2 || *offset + words > operands.len() {
            return Err(Error::bitcode("wide integer is too large"));
        }
        let mut value = 0u128;
        for index in 0..words {
            value |=
                u128::from(decode_signed(operands.at(*offset + index)?) as u64) << (64 * index);
        }
        *offset += words;
        Ok(value)
    }

    fn read_debug_subrange_type(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() != 13 {
            return Err(Error::bitcode("invalid DISubrangeType record"));
        }
        let operands = &record.operands;
        let distinct = operands.at(0)? & 1 != 0;
        let size_is_metadata = operands.at(0)? & 2 != 0;
        let name = self.debug_metadata_opt(operands.at(1)?)?;
        let file = self.debug_metadata_opt(operands.at(2)?)?;
        let line = Self::debug_u32(operands.at(3)?);
        let scope = self.debug_metadata_opt(operands.at(4)?)?;
        let size = self.debug_metadata_or_int(operands.at(5)?, size_is_metadata)?;
        let align = Self::debug_u32(operands.at(6)?);
        let flags = Self::debug_u32(operands.at(7)?);
        let base_type = self.debug_metadata_opt(operands.at(8)?)?;
        let lower_bound = self.debug_metadata_opt(operands.at(9)?)?;
        let upper_bound = self.debug_metadata_opt(operands.at(10)?)?;
        let stride = self.debug_metadata_opt(operands.at(11)?)?;
        let bias = self.debug_metadata_opt(operands.at(12)?)?;
        self.push_debug(
            distinct,
            DebugKind::SubrangeType {
                name,
                scope,
                file,
                line,
                size,
                align,
                flags,
                base_type,
                lower_bound,
                upper_bound,
                stride,
                bias,
            },
        )
    }

    fn read_debug_subrange(&mut self, record: &Record, generic: bool) -> Result<()> {
        if record.operands.len() < 3 {
            return Err(Error::bitcode(if generic {
                "invalid DIGenericSubrange record"
            } else {
                "invalid DISubrange record"
            }));
        }
        let version = record.operands.at(0)? >> 1;
        let distinct = record.operands.at(0)? & 1 != 0;
        if generic {
            if record.operands.len() < 5 {
                return Err(Error::bitcode("invalid DIGenericSubrange record"));
            }
        } else if version > 2 {
            return Err(Error::bitcode("unsupported DISubrange version"));
        }
        let (count, lower_bound, upper_bound, stride) = if !generic && version < 2 {
            let count = if version == 0 {
                self.debug_unsigned_metadata(record.operands.at(1)?)?
            } else {
                self.debug_metadata_opt(record.operands.at(1)?)?
            };
            let lower_bound = Some(self.debug_legacy_signed_metadata(record.operands.at(2)?)?);
            (count, lower_bound, None, None)
        } else {
            if record.operands.len() < 5 {
                return Err(Error::bitcode("invalid DISubrange record"));
            }
            (
                self.debug_metadata_opt(record.operands.at(1)?)?,
                self.debug_metadata_opt(record.operands.at(2)?)?,
                self.debug_metadata_opt(record.operands.at(3)?)?,
                self.debug_metadata_opt(record.operands.at(4)?)?,
            )
        };
        self.push_debug(
            distinct,
            if generic {
                DebugKind::GenericSubrange {
                    count,
                    lower_bound,
                    upper_bound,
                    stride,
                }
            } else {
                DebugKind::Subrange {
                    count,
                    lower_bound,
                    upper_bound,
                    stride,
                }
            },
        )
    }

    fn read_debug_composite_type(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 16 || record.operands.len() > 26 {
            return Err(Error::bitcode("invalid DICompositeType record"));
        }
        let operands = &record.operands;
        let distinct = operands.at(0)? & 1 != 0;
        let size_is_metadata = operands.at(0)? & 4 != 0;
        let tag = Self::debug_u32(operands.at(1)?);
        let name = self.debug_metadata_opt(operands.at(2)?)?;
        let file = self.debug_metadata_opt(operands.at(3)?)?;
        let line = Self::debug_u32(operands.at(4)?);
        let scope = self.debug_metadata_opt(operands.at(5)?)?;
        let base_type = self.debug_metadata_opt(operands.at(6)?)?;
        let size = self.debug_metadata_or_int(operands.at(7)?, size_is_metadata)?;
        let align = Self::debug_u32(operands.at(8)?);
        let offset = self.debug_metadata_or_int(operands.at(9)?, size_is_metadata)?;
        let flags = Self::debug_u32(operands.at(10)?);
        let elements = self.debug_metadata_opt(operands.at(11)?)?;
        let runtime_lang = Self::debug_u32(operands.at(12)?);
        let vtable_holder = self.debug_metadata_opt(operands.at(13)?)?;
        let template_params = self.debug_metadata_opt(operands.at(14)?)?;
        let identifier = self.debug_metadata_opt(operands.at(15)?)?;
        let opt = |index: usize| operands.get(index).copied().unwrap_or(0);
        let discriminator = self.debug_metadata_opt(opt(16))?;
        let data_location = self.debug_metadata_opt(opt(17))?;
        let associated = self.debug_metadata_opt(opt(18))?;
        let allocated = self.debug_metadata_opt(opt(19))?;
        let rank = self.debug_metadata_opt(opt(20))?;
        let annotations = self.debug_metadata_opt(opt(21))?;
        let num_extra_inhabitants = opt(22) as u32;
        let specification = self.debug_metadata_opt(opt(23))?;
        let enum_kind = (operands.len() > 24 && operands.at(24)? != u64::from(u32::MAX))
            .then(|| opt(24) as u32);
        let bit_stride = self.debug_metadata_opt(opt(25))?;
        self.push_debug(
            distinct,
            DebugKind::CompositeType {
                tag,
                name,
                file,
                line,
                scope,
                base_type,
                size,
                align,
                offset,
                flags,
                elements,
                runtime_lang,
                vtable_holder,
                template_params,
                identifier,
                discriminator,
                data_location,
                associated,
                allocated,
                rank,
                annotations,
                specification,
                num_extra_inhabitants,
                enum_kind,
                bit_stride,
            },
        )
    }

    fn read_debug_basic_type(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 6 {
            return Err(Error::bitcode("invalid DIBasicType record"));
        }
        let distinct = record.operands.at(0)? & 1 != 0;
        let size_is_metadata = record.operands.at(0)? & 2 != 0;
        let tag = Self::debug_u32(record.operands.at(1)?);
        let name = self.debug_metadata_opt(record.operands.at(2)?)?;
        let size = if size_is_metadata {
            self.debug_metadata_opt(record.operands.at(3)?)?
        } else if record.operands.at(3)? == 0 {
            None
        } else {
            let ty = self.module.types.int(64);
            let value = self
                .module
                .const_int(ty, u128::from(record.operands.at(3)?));
            Some(self.module.add_metadata_value(ty, value))
        };
        let align = Self::debug_u32(record.operands.at(4)?);
        let encoding = Self::debug_u32(record.operands.at(5)?);
        let flags = if record.operands.len() > 6 {
            Self::debug_u32(record.operands.at(6)?)
        } else {
            0
        };
        let extra_inhabitants = if record.operands.len() > 7 {
            Self::debug_u32(record.operands.at(7)?)
        } else {
            0
        };
        let data_size = if record.operands.len() > 8 {
            Self::debug_u32(record.operands.at(8)?)
        } else {
            0
        };
        let (file, line, scope) = if record.operands.len() > 11 {
            (
                self.debug_metadata_opt(record.operands.at(9)?)?,
                Self::debug_u32(record.operands.at(10)?),
                self.debug_metadata_opt(record.operands.at(11)?)?,
            )
        } else {
            (None, 0, None)
        };
        self.push_debug(
            distinct,
            DebugKind::BasicType {
                tag,
                name,
                scope,
                file,
                line,
                size,
                align,
                data_size,
                encoding,
                extra_inhabitants,
                flags,
            },
        )
    }

    fn read_debug_string_type(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 8 || record.operands.len() > 10 {
            return Err(Error::bitcode("invalid DIStringType record"));
        }
        let distinct = record.operands.at(0)? & 1 != 0;
        let size_is_metadata = record.operands.at(0)? & 2 != 0;
        let string_location_present = record.operands.len() > 8;
        let size_offset = if string_location_present { 6 } else { 5 };
        let tag = Self::debug_u32(record.operands.at(1)?);
        let name = self.debug_metadata_opt(record.operands.at(2)?)?;
        let string_length = self.debug_metadata_opt(record.operands.at(3)?)?;
        let string_length_exp = self.debug_metadata_opt(record.operands.at(4)?)?;
        let string_location_exp = if string_location_present {
            self.debug_metadata_opt(record.operands.at(5)?)?
        } else {
            None
        };
        let size = if size_is_metadata {
            self.debug_metadata_opt(record.operands.at(size_offset)?)?
        } else if record.operands.at(size_offset)? == 0 {
            None
        } else {
            let ty = self.module.types.int(64);
            let value = self
                .module
                .const_int(ty, u128::from(record.operands.at(size_offset)?));
            Some(self.module.add_metadata_value(ty, value))
        };
        let align = Self::debug_u32(record.operands.at(size_offset + 1)?);
        let encoding = Self::debug_u32(record.operands.at(size_offset + 2)?);
        let char_type = if record.operands.len() == 10 {
            self.debug_metadata_opt(record.operands.at(9)?)?
        } else {
            None
        };
        self.push_debug(
            distinct,
            DebugKind::StringType {
                tag,
                name,
                string_length,
                string_length_exp,
                string_location_exp,
                size,
                align,
                encoding,
                char_type,
            },
        )
    }

    fn read_debug_subroutine_type(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 3 {
            return Err(Error::bitcode("invalid DISubroutineType record"));
        }
        let distinct = record.operands.at(0)? & 1 != 0;
        let flags = Self::debug_u32(record.operands.at(1)?);
        let types = self.debug_metadata_opt(record.operands.at(2)?)?;
        let cc = if record.operands.len() > 3 {
            Self::debug_u32(record.operands.at(3)?)
        } else {
            0
        };
        self.push_debug(distinct, DebugKind::SubroutineType { flags, cc, types })
    }

    fn read_debug_compile_unit(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 14 || record.operands.len() > 24 {
            return Err(Error::bitcode("invalid DICompileUnit record"));
        }
        let operands = &record.operands;
        let language = operands.at(1)?;
        let file = self.debug_metadata_opt(operands.at(2)?)?;
        let producer = self.debug_metadata_opt(operands.at(3)?)?;
        let is_optimized = operands.at(4)? != 0;
        let flags = self.debug_metadata_opt(operands.at(5)?)?;
        let runtime_version = Self::debug_u32(operands.at(6)?);
        let split_debug_filename = self.debug_metadata_opt(operands.at(7)?)?;
        let emission_kind = Self::debug_u32(operands.at(8)?);
        let enums = self.debug_metadata_opt(operands.at(9)?)?;
        let retained_types = self.debug_metadata_opt(operands.at(10)?)?;
        let subprograms = self.debug_metadata_opt(operands.at(11)?)?;
        let globals = self.debug_metadata_opt(operands.at(12)?)?;
        let imports = self.debug_metadata_opt(operands.at(13)?)?;
        let dwo_id = if operands.len() > 14 {
            operands.at(14)?
        } else {
            0
        };
        let macros = if operands.len() > 15 {
            self.debug_metadata_opt(operands.at(15)?)?
        } else {
            None
        };
        let split_debug_inlining = operands.len() <= 16 || operands.at(16)? != 0;
        let debug_info_for_profiling = operands.len() > 17 && operands.at(17)? != 0;
        let name_table_kind = if operands.len() > 18 {
            Self::debug_u32(operands.at(18)?)
        } else {
            0
        };
        let ranges_base_address = operands.len() > 19 && operands.at(19)? != 0;
        let sysroot = if operands.len() > 20 {
            self.debug_metadata_opt(operands.at(20)?)?
        } else {
            None
        };
        let sdk = if operands.len() > 21 {
            self.debug_metadata_opt(operands.at(21)?)?
        } else {
            None
        };
        let source_language_version = if operands.len() > 22 && language & (1u64 << 63) != 0 {
            Self::debug_u32(operands.at(22)?)
        } else {
            0
        };
        let dialect = if operands.len() > 23 {
            if operands.at(23)? > 2 {
                return Err(Error::bitcode("invalid DICompileUnit dialect value"));
            }
            operands.at(23)? as u16
        } else {
            0
        };
        let cu = self.push_debug_id(
            true,
            DebugKind::CompileUnit {
                language,
                file,
                producer,
                is_optimized,
                flags,
                runtime_version,
                split_debug_filename,
                emission_kind,
                enums,
                retained_types,
                globals,
                imports,
                macros,
                dwo_id,
                split_debug_inlining,
                debug_info_for_profiling,
                name_table_kind,
                ranges_base_address,
                sysroot,
                sdk,
                source_language_version,
                dialect,
            },
        )?;
        if let Some(subprograms) = subprograms {
            self.cu_subprograms.push((cu, subprograms));
        }
        Ok(())
    }

    fn debug_info_version(&mut self) -> Option<u128> {
        if let Some(version) = self.debug_info_version {
            return version;
        }
        let version = self.module.debug_info_version();
        self.debug_info_version = Some(version);
        version
    }

    fn read_debug_subprogram(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 18 {
            return Err(Error::bitcode("invalid DISubprogram record"));
        }
        let operands = &record.operands;
        let has_unit = operands.at(0)? & 2 != 0;
        let has_sp_flags = operands.at(0)? & 4 != 0;
        if !has_sp_flags && self.debug_info_version().unwrap_or(0) < 5 {
            let mut sp_flags = 0;
            if operands.at(7)? != 0 {
                sp_flags |= 4;
            }
            if operands.at(8)? != 0 {
                sp_flags |= 8;
            }
            if operands.len() > 14 && operands.at(14)? != 0 {
                sp_flags |= 16;
            }
            let mut flags = Self::debug_u32(operands.at(13)?);
            if flags & (1 << 21) != 0 {
                flags &= !(1 << 21);
                sp_flags |= 1 << 8;
            }
            let scope = self.debug_metadata_opt(operands.at(1)?)?;
            let name = self.debug_metadata_opt(operands.at(2)?)?;
            let linkage_name = self.debug_metadata_opt(operands.at(3)?)?;
            let file = self.debug_metadata_opt(operands.at(4)?)?;
            let line = Self::debug_u32(operands.at(5)?);
            let ty = self.debug_metadata_opt(operands.at(6)?)?;
            let scope_line = Self::debug_u32(operands.at(9)?);
            let containing_type = self.debug_metadata_opt(operands.at(10)?)?;
            let virtual_index = Self::debug_u32(operands.at(12)?);
            let offset_b = if operands.len() >= 19 { 3 } else { 2 };
            let has_function = !has_unit && operands.len() >= 19;
            let unit = if has_unit {
                self.debug_metadata_opt(operands.at(12 + offset_b)?)?
            } else {
                None
            };
            let template_params = self.debug_metadata_opt(operands.at(13 + offset_b)?)?;
            let declaration = self.debug_metadata_opt(operands.at(14 + offset_b)?)?;
            let retained_nodes = self.debug_metadata_opt(operands.at(15 + offset_b)?)?;
            let distinct = operands.at(0)? & 1 != 0 || sp_flags & 8 != 0;
            let sp = self.push_debug_id(
                distinct,
                DebugKind::Subprogram {
                    scope,
                    name,
                    linkage_name,
                    file,
                    line,
                    ty,
                    scope_line,
                    containing_type,
                    virtual_index,
                    this_adjustment: 0,
                    flags,
                    sp_flags,
                    unit,
                    template_params,
                    declaration,
                    retained_nodes,
                    thrown_types: None,
                    annotations: None,
                    target_func_name: None,
                    key_instructions: false,
                },
            )?;
            if has_function {
                let function = self
                    .debug_metadata_opt(operands.at(15)?)?
                    .and_then(|metadata| match self.module.metadata(metadata) {
                        Metadata::Value { value, .. } => match self.module.constants[*value].kind {
                            ConstKind::Function(function) => Some(function),
                            _ => None,
                        },
                        _ => None,
                    });
                if let Some(function) = function {
                    self.module.functions[function].push_metadata(MetadataAttachment {
                        kind: "dbg".to_string(),
                        node: sp,
                    });
                }
            }
            return Ok(());
        }
        let (mut flags, mut sp_flags) = if has_sp_flags {
            (
                Self::debug_u32(operands.at(11)?),
                Self::debug_u32(operands.at(9)?),
            )
        } else {
            let mut sp_flags = 0;
            if operands.at(7)? != 0 {
                sp_flags |= 4;
            }
            if operands.at(8)? != 0 {
                sp_flags |= 8;
            }
            if operands.len() > 14 && operands.at(14)? != 0 {
                sp_flags |= 16;
            }
            (Self::debug_u32(operands.at(13)?), sp_flags)
        };
        if flags & (1 << 21) != 0 {
            flags &= !(1 << 21);
            sp_flags |= 1 << 8;
        }
        let offset_b = if has_sp_flags || !has_unit { 0 } else { 1 };
        let scope = self.debug_metadata_opt(operands.at(1)?)?;
        let name = self.debug_metadata_opt(operands.at(2)?)?;
        let linkage_name = self.debug_metadata_opt(operands.at(3)?)?;
        let file = self.debug_metadata_opt(operands.at(4)?)?;
        let line = Self::debug_u32(operands.at(5)?);
        let ty = self.debug_metadata_opt(operands.at(6)?)?;
        let scope_line = Self::debug_u32(operands.at(7)?);
        let containing_type = self.debug_metadata_opt(operands.at(8)?)?;
        let virtual_index = Self::debug_u32(operands.at(10)?);
        let unit = if has_unit {
            self.debug_metadata_opt(operands.at(12 + offset_b)?)?
        } else {
            None
        };
        let template_params = self.debug_metadata_opt(operands.at(13 + offset_b)?)?;
        let declaration = self.debug_metadata_opt(operands.at(14 + offset_b)?)?;
        let retained_nodes = self.debug_metadata_opt(operands.at(15 + offset_b)?)?;
        let this_adjustment = if operands.len() > 16 + offset_b {
            operands.at(16 + offset_b)? as i64
        } else {
            0
        };
        let thrown_types = if operands.len() > 17 + offset_b {
            self.debug_metadata_opt(operands.at(17 + offset_b)?)?
        } else {
            None
        };
        let annotations = if operands.len() > 18 + offset_b {
            self.debug_metadata_opt(operands.at(18 + offset_b)?)?
        } else {
            None
        };
        let target_func_name = if operands.len() > 19 + offset_b {
            self.debug_metadata_opt(operands.at(19 + offset_b)?)?
        } else {
            None
        };
        let key_instructions = operands.len() > 20 && operands.at(20)? != 0;
        let distinct = operands.at(0)? & 1 != 0 || sp_flags & 8 != 0;
        self.push_debug(
            distinct,
            DebugKind::Subprogram {
                scope,
                name,
                linkage_name,
                file,
                line,
                ty,
                scope_line,
                containing_type,
                virtual_index,
                this_adjustment,
                flags,
                sp_flags,
                unit,
                template_params,
                declaration,
                retained_nodes,
                thrown_types,
                annotations,
                target_func_name,
                key_instructions,
            },
        )
    }

    fn read_debug_local_variable(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 8 {
            return Err(Error::bitcode("invalid DILocalVariable record"));
        }
        let operands = &record.operands;
        let distinct = operands.at(0)? & 1 != 0;
        let has_alignment = operands.at(0)? & 2 != 0;
        let base = if has_alignment {
            0
        } else if operands.len() > 8 {
            1
        } else {
            0
        };
        let scope = self.debug_metadata_opt(operands.at(1 + base)?)?;
        let name = self.debug_metadata_opt(operands.at(2 + base)?)?;
        let file = self.debug_metadata_opt(operands.at(3 + base)?)?;
        let line = Self::debug_u32(operands.at(4 + base)?);
        let ty = self.debug_metadata_opt(operands.at(5 + base)?)?;
        let arg = Self::debug_u32(operands.at(6 + base)?);
        let flags = Self::debug_u32(operands.at(7 + base)?);
        let align = if has_alignment && operands.len() > 8 {
            Self::debug_u32(operands.at(8)?)
        } else {
            0
        };
        let annotations = if has_alignment && operands.len() > 9 {
            self.debug_metadata_opt(operands.at(9)?)?
        } else {
            None
        };
        self.push_debug(
            distinct,
            DebugKind::LocalVariable {
                scope,
                name,
                file,
                line,
                ty,
                arg,
                flags,
                align,
                annotations,
            },
        )
    }

    fn read_debug_lexical_block(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() != 5 {
            return Err(Error::bitcode("invalid DILexicalBlock record"));
        }
        let distinct = record.operands.at(0)? != 0;
        let scope = self.debug_metadata_opt(record.operands.at(1)?)?;
        let file = self.debug_metadata_opt(record.operands.at(2)?)?;
        let line = Self::debug_u32(record.operands.at(3)?);
        let column = Self::debug_u32(record.operands.at(4)?);
        self.push_debug(
            distinct,
            DebugKind::LexicalBlock {
                scope,
                file,
                line,
                column,
            },
        )
    }

    fn read_debug_lexical_block_file(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() != 4 {
            return Err(Error::bitcode("invalid DILexicalBlockFile record"));
        }
        let distinct = record.operands.at(0)? != 0;
        let scope = self.debug_metadata_opt(record.operands.at(1)?)?;
        let file = self.debug_metadata_opt(record.operands.at(2)?)?;
        let discriminator = Self::debug_u32(record.operands.at(3)?);
        self.push_debug(
            distinct,
            DebugKind::LexicalBlockFile {
                scope,
                file,
                discriminator,
            },
        )
    }

    fn read_debug_expression(&mut self, record: &Record) -> Result<()> {
        if record.operands.is_empty() {
            return Err(Error::bitcode("invalid DIExpression record"));
        }
        let distinct = record.operands.at(0)? & 1 != 0;
        let version = record.operands.at(0)? >> 1;
        let elements = upgrade_debug_expression(version, record.operands.slice(1..)?)?;
        self.push_debug(distinct, DebugKind::Expression { elements })
    }

    fn read_debug_arg_list(&mut self, record: &Record) -> Result<()> {
        let mut values = Vec::with_capacity(record.operands.len());
        for operand in &record.operands {
            if *operand == 0 {
                return Err(Error::bitcode("DIArgList value cannot be null"));
            }
            let bc_id = operand
                .checked_add(1)
                .ok_or_else(|| Error::bitcode("DIArgList metadata id overflow"))?;
            let id = self.metadata_slot(bc_id)?;
            if !matches!(
                self.module.metadata(id),
                Metadata::Placeholder | Metadata::Value { .. } | Metadata::LocalValue { .. }
            ) {
                return Err(Error::bitcode("DIArgList operand is not a value"));
            }
            values.push(id);
        }
        self.push_debug(false, DebugKind::ArgList { values })
    }

    fn read_debug_label(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 5 || record.operands.len() > 7 {
            return Err(Error::bitcode("invalid DILabel record"));
        }
        let distinct = record.operands.at(0)? & 1 != 0;
        let is_artificial = record.operands.at(0)? & 2 != 0;
        let scope = self.debug_metadata_opt(record.operands.at(1)?)?;
        let name = self.debug_metadata_opt(record.operands.at(2)?)?;
        let file = self.debug_metadata_opt(record.operands.at(3)?)?;
        let line = Self::debug_u32(record.operands.at(4)?);
        let column = if record.operands.len() > 5 {
            Self::debug_u32(record.operands.at(5)?)
        } else {
            0
        };
        let coro_suspend_idx = if record.operands.len() > 6 {
            let raw = record.operands.at(6)?;
            if raw == u64::MAX {
                None
            } else if raw > u64::from(u32::MAX) {
                return Err(Error::bitcode("DILabel coroSuspendIdx is too large"));
            } else {
                Some(raw as u32)
            }
        } else {
            None
        };
        self.push_debug(
            distinct,
            DebugKind::Label {
                scope,
                name,
                file,
                line,
                column,
                is_artificial,
                coro_suspend_idx,
            },
        )
    }

    fn read_debug_assign_id(&mut self, record: &Record) -> Result<()> {
        if record.operands.is_empty() {
            return Err(Error::bitcode("invalid DIAssignID record"));
        }
        self.push_debug(record.operands.at(0)? != 0, DebugKind::AssignId)
    }

    fn read_debug_common_block(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() != 6 {
            return Err(Error::bitcode("invalid DICommonBlock record"));
        }
        let distinct = record.operands.at(0)? != 0;
        let scope = self.debug_metadata_opt(record.operands.at(1)?)?;
        let declaration = self.debug_metadata_opt(record.operands.at(2)?)?;
        let name = self.debug_metadata_opt(record.operands.at(3)?)?;
        let file = self.debug_metadata_opt(record.operands.at(4)?)?;
        let line = Self::debug_u32(record.operands.at(5)?);
        self.push_debug(
            distinct,
            DebugKind::CommonBlock {
                scope,
                declaration,
                name,
                file,
                line,
            },
        )
    }

    fn read_debug_module(&mut self, record: &Record) -> Result<()> {
        let operands = &record.operands;
        if !(5..=9).contains(&operands.len()) {
            return Err(Error::bitcode("invalid DIModule record"));
        }
        let distinct = operands.at(0)? != 0;
        let offset = if operands.len() >= 8 { 2 } else { 1 };
        let file = if operands.len() >= 8 {
            self.debug_metadata_opt(operands.at(1)?)?
        } else {
            None
        };
        let scope = self.debug_metadata_opt(operands.at(offset)?)?;
        let name = self.debug_metadata_opt(operands.at(offset + 1)?)?;
        let config_macros = self.debug_metadata_opt(operands.at(offset + 2)?)?;
        let include_path = self.debug_metadata_opt(operands.at(offset + 3)?)?;
        let apinotes = self.debug_metadata_opt(operands.at(offset + 4)?)?;
        let line = if operands.len() > 7 {
            Self::debug_u32(operands.at(7)?)
        } else {
            0
        };
        let is_decl = operands.get(8).is_some_and(|value| *value != 0);
        self.push_debug(
            distinct,
            DebugKind::Module {
                file,
                scope,
                name,
                config_macros,
                include_path,
                apinotes,
                line,
                is_decl,
            },
        )
    }

    fn read_debug_objc_property(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() != 8 {
            return Err(Error::bitcode("invalid DIObjCProperty record"));
        }
        let distinct = record.operands.at(0)? != 0;
        let name = self.debug_metadata_opt(record.operands.at(1)?)?;
        let file = self.debug_metadata_opt(record.operands.at(2)?)?;
        let line = Self::debug_u32(record.operands.at(3)?);
        let setter = self.debug_metadata_opt(record.operands.at(4)?)?;
        let getter = self.debug_metadata_opt(record.operands.at(5)?)?;
        let attributes = Self::debug_u32(record.operands.at(6)?);
        let ty = self.debug_metadata_opt(record.operands.at(7)?)?;
        self.push_debug(
            distinct,
            DebugKind::ObjCProperty {
                name,
                file,
                line,
                setter,
                getter,
                attributes,
                ty,
            },
        )
    }

    fn read_debug_generic(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 3 {
            return Err(Error::bitcode("invalid GenericDINode record"));
        }
        let distinct = record.operands.at(0)? & 1 != 0;
        let tag = Self::debug_u32(record.operands.at(1)?);
        let header = if record.operands.len() > 3 {
            self.debug_metadata_opt(record.operands.at(3)?)?
        } else {
            None
        };
        let mut operands = Vec::with_capacity(record.operands.len().saturating_sub(4));
        for value in record.operands.iter().skip(4) {
            operands.push(self.debug_metadata_opt(*value)?);
        }
        self.push_debug(
            distinct,
            DebugKind::Generic {
                tag,
                header,
                operands,
            },
        )
    }

    fn read_metadata_block(
        &mut self,
        block: &Block,
        function: Option<&mut FuncState>,
    ) -> Result<()> {
        if function.is_some() && self.has_metadata_forward_refs() {
            return Err(Error::bitcode(
                "Invalid metadata: fwd refs into function blocks",
            ));
        }
        self.read_metadata_records(block, function)?;
        // C++ resolves what is left by lazy loading, which fails an
        // assertion when the block was not indexed for it (D-0006).
        if self.has_metadata_forward_refs() {
            return Err(Error::bitcode(
                "Invalid metadata: unresolved forward references at the end of the block",
            ));
        }
        Ok(())
    }

    fn read_metadata_records(
        &mut self,
        block: &Block,
        mut function: Option<&mut FuncState>,
    ) -> Result<()> {
        let records: Vec<&Record> = block.records().collect();
        let old_node_only = !records.is_empty()
            && records
                .iter()
                .all(|record| matches!(record.code, METADATA_OLD_NODE | METADATA_OLD_FN_NODE));
        let mut reserved_old_nodes = Vec::new();
        if old_node_only {
            for _ in &records {
                reserved_old_nodes.push(self.push_metadata(Metadata::Placeholder)?);
            }
        }
        let mut reserved_old_index = 0;
        let mut index = 0;
        while index < records.len() {
            let record = records[index];
            match record.code {
                METADATA_STRING_OLD => {
                    let text = record
                        .operands
                        .iter()
                        .map(|byte| *byte as u8)
                        .collect::<Vec<_>>();
                    self.push_metadata(Metadata::String(Arc::from(text)))?;
                }
                METADATA_STRINGS => self.read_metadata_strings(record)?,
                METADATA_KIND => {
                    if record.operands.len() < 2 {
                        return Err(Error::bitcode("invalid metadata kind record"));
                    }
                    let id = record.operands.at(0)?;
                    let bytes = record
                        .operands
                        .slice(1..)?
                        .iter()
                        .map(|operand| *operand as u8)
                        .collect::<Vec<_>>();
                    self.metadata_kinds.insert(id, decode_name_bytes(&bytes));
                }
                METADATA_VALUE => {
                    if record.operands.len() != 2 {
                        return Err(Error::bitcode("invalid metadata value record"));
                    }
                    let ty = self.type_at(record.operands.at(0)?)?;
                    let value_id = u32::try_from(record.operands.at(1)?)
                        .map_err(|_| Error::bitcode("metadata value id is out of range"))?;
                    let metadata = if let Some(state) = function.as_deref_mut() {
                        let operand = self.resolve_value(state, value_id)?;
                        match operand.kind() {
                            OperandKind::Local(local) => Metadata::LocalValue {
                                function: state.id,
                                ty,
                                local,
                            },
                            OperandKind::Const(value) => Metadata::Value { ty, value },
                            OperandKind::Global(id) => Metadata::Value {
                                ty,
                                value: self.module.add_constant(Constant {
                                    ty,
                                    kind: ConstKind::Global(id),
                                }),
                            },
                            OperandKind::Function(id) => Metadata::Value {
                                ty,
                                value: self.module.add_constant(Constant {
                                    ty,
                                    kind: ConstKind::Function(id),
                                }),
                            },
                            OperandKind::Metadata(_) => {
                                return Err(Error::bitcode(
                                    "function metadata value cannot be metadata",
                                ));
                            }
                        }
                    } else {
                        Metadata::Value {
                            ty,
                            value: self.resolve_const(value_id)?,
                        }
                    };
                    self.push_metadata(metadata)?;
                }
                METADATA_NODE | METADATA_DISTINCT_NODE => {
                    let distinct = record.code == METADATA_DISTINCT_NODE;
                    let mut operands = Vec::with_capacity(record.operands.len());
                    for operand in &record.operands {
                        if *operand == 0 {
                            operands.push(MetadataOperand::Null);
                        } else {
                            let id = self.metadata_slot(*operand)?;
                            operands.push(MetadataOperand::Node(id));
                        }
                    }
                    self.push_metadata(Metadata::Node { distinct, operands })?;
                }
                METADATA_OLD_FN_NODE => {
                    let metadata = if record.operands.len() == 2 {
                        let ty = self.type_at(record.operands.at(0)?)?;
                        let is_value_type =
                            !matches!(self.module.types.get(ty), Type::Metadata | Type::Void);
                        if is_value_type {
                            if let Some(state) = function.as_deref_mut() {
                                let value_id =
                                    u32::try_from(record.operands.at(1)?).map_err(|_| {
                                        Error::bitcode(
                                            "old function metadata value is out of range",
                                        )
                                    })?;
                                let operand = self.resolve_value(state, value_id)?;
                                Some(match operand.kind() {
                                    OperandKind::Local(local) => Metadata::LocalValue {
                                        function: state.id,
                                        ty,
                                        local,
                                    },
                                    OperandKind::Const(value) => Metadata::Value { ty, value },
                                    OperandKind::Global(id) => Metadata::Value {
                                        ty,
                                        value: self.module.add_constant(Constant {
                                            ty,
                                            kind: ConstKind::Global(id),
                                        }),
                                    },
                                    OperandKind::Function(id) => Metadata::Value {
                                        ty,
                                        value: self.module.add_constant(Constant {
                                            ty,
                                            kind: ConstKind::Function(id),
                                        }),
                                    },
                                    OperandKind::Metadata(_) => {
                                        return Err(Error::bitcode(
                                            "old function metadata value cannot be metadata",
                                        ));
                                    }
                                })
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    self.store_old_metadata(
                        metadata.unwrap_or(Metadata::Node {
                            distinct: false,
                            operands: Vec::new(),
                        }),
                        &reserved_old_nodes,
                        &mut reserved_old_index,
                    )?;
                }
                METADATA_OLD_NODE => {
                    if !record.operands.len().is_multiple_of(2) {
                        return Err(Error::bitcode(format!(
                            "invalid old metadata node record with {} operands",
                            record.operands.len()
                        )));
                    }
                    let mut operands = Vec::with_capacity(record.operands.len() / 2);
                    for pair in record.operands.as_chunks::<2>().0 {
                        let ty = self.type_at(pair[0])?;
                        operands.push(match self.module.types.get(ty) {
                            Type::Metadata => {
                                let bc_id = pair[1]
                                    .checked_add(1)
                                    .ok_or_else(|| Error::bitcode("old metadata id overflow"))?;
                                MetadataOperand::Node(self.metadata_slot(bc_id)?)
                            }
                            Type::Void => MetadataOperand::Null,
                            _ => {
                                let value = u32::try_from(pair[1]).map_err(|_| {
                                    Error::bitcode("old metadata value is out of range")
                                })?;
                                let value = self.resolve_const(value)?;
                                let value = self.module.add_metadata_value(ty, value);
                                MetadataOperand::Inline(value)
                            }
                        });
                    }
                    self.store_old_metadata(
                        Metadata::Node {
                            distinct: false,
                            operands,
                        },
                        &reserved_old_nodes,
                        &mut reserved_old_index,
                    )?;
                }
                METADATA_NAME => {
                    let raw = record
                        .operands
                        .iter()
                        .map(|byte| *byte as u8)
                        .collect::<Vec<_>>();
                    let name = decode_name_bytes(&raw);
                    let Some(named) = records.get(index + 1) else {
                        return Err(Error::bitcode("metadata name without a named node record"));
                    };
                    if named.code != METADATA_NAMED_NODE {
                        return Err(Error::bitcode("metadata name without a named node record"));
                    }
                    let mut nodes = Vec::with_capacity(named.operands.len());
                    for operand in &named.operands {
                        let bc_id = operand
                            .checked_add(1)
                            .ok_or_else(|| Error::bitcode("named metadata id overflow"))?;
                        nodes.push(self.metadata_slot(bc_id)?);
                    }
                    let symbol = self.module.intern(&name);
                    if !self.module.add_named_metadata(symbol, nodes) {
                        return Err(Error::bitcode(format!(
                            "duplicate named metadata `!{name}`"
                        )));
                    }
                    if name == "llvm.module.flags" {
                        self.debug_info_version = None;
                    }
                    index += 1;
                }
                METADATA_LOCATION => self.read_debug_location(record)?,
                METADATA_FILE => self.read_debug_file(record)?,
                METADATA_BASIC_TYPE => self.read_debug_basic_type(record)?,
                METADATA_STRING_TYPE => self.read_debug_string_type(record)?,
                METADATA_COMPOSITE_TYPE => self.read_debug_composite_type(record)?,
                METADATA_SUBRANGE => self.read_debug_subrange(record, false)?,
                METADATA_GENERIC_SUBRANGE => self.read_debug_subrange(record, true)?,
                METADATA_FIXED_POINT_TYPE => self.read_debug_fixed_point_type(record)?,
                METADATA_SUBRANGE_TYPE => self.read_debug_subrange_type(record)?,
                METADATA_ENUMERATOR => self.read_debug_enumerator(record)?,
                METADATA_DERIVED_TYPE => self.read_debug_derived_type(record)?,
                METADATA_NAMESPACE => self.read_debug_namespace(record)?,
                METADATA_TEMPLATE_TYPE => self.read_debug_template_type_parameter(record)?,
                METADATA_TEMPLATE_VALUE => self.read_debug_template_value_parameter(record)?,
                METADATA_MACRO => self.read_debug_macro(record)?,
                METADATA_MACRO_FILE => self.read_debug_macro_file(record)?,
                METADATA_GLOBAL_VAR => self.read_debug_global_variable(record)?,
                METADATA_IMPORTED_ENTITY => self.read_debug_imported_entity(record)?,
                METADATA_GLOBAL_VAR_EXPR => self.read_debug_global_variable_expression(record)?,
                METADATA_SUBROUTINE_TYPE => self.read_debug_subroutine_type(record)?,
                METADATA_COMPILE_UNIT => self.read_debug_compile_unit(record)?,
                METADATA_SUBPROGRAM => self.read_debug_subprogram(record)?,
                METADATA_LOCAL_VAR => self.read_debug_local_variable(record)?,
                METADATA_LEXICAL_BLOCK => self.read_debug_lexical_block(record)?,
                METADATA_LEXICAL_BLOCK_FILE => self.read_debug_lexical_block_file(record)?,
                METADATA_EXPRESSION => self.read_debug_expression(record)?,
                METADATA_ARG_LIST => self.read_debug_arg_list(record)?,
                METADATA_LABEL => self.read_debug_label(record)?,
                METADATA_ASSIGN_ID => self.read_debug_assign_id(record)?,
                METADATA_COMMON_BLOCK => self.read_debug_common_block(record)?,
                METADATA_MODULE => self.read_debug_module(record)?,
                METADATA_OBJC_PROPERTY => self.read_debug_objc_property(record)?,
                METADATA_GENERIC_DEBUG => self.read_debug_generic(record)?,
                METADATA_GLOBAL_DECL_ATTACHMENT => self.read_global_decl_attachment(record)?,
                METADATA_INDEX_OFFSET | METADATA_INDEX => {}
                11 => {
                    return Err(Error::bitcode(
                        "metadata attachments are not supported in this slice",
                    ));
                }
                other => {
                    return Err(Error::bitcode(format!(
                        "unsupported metadata record {other}"
                    )));
                }
            }
            index += 1;
        }
        Ok(())
    }

    fn decode_attachment_pairs(&mut self, operands: &[u64]) -> Result<Vec<MetadataAttachment>> {
        if !operands.len().is_multiple_of(2) {
            return Err(Error::bitcode("invalid metadata attachment record"));
        }
        let mut attachments = Vec::with_capacity(operands.len() / 2);
        let old_metadata = self.module_version <= 1;
        let mut kind_order: Vec<(u64, MetadataAttachment)> = Vec::with_capacity(operands.len() / 2);
        for pair in operands.chunks(2) {
            let kind = self
                .metadata_kinds
                .get(&pair[0])
                .filter(|name| !name.is_empty())
                .cloned()
                .or_else(|| self.legacy_metadata_kind(pair[0]).map(str::to_string))
                .ok_or_else(|| Error::bitcode("unknown metadata attachment kind"))?;
            let raw = pair[1]
                .checked_add(1)
                .ok_or_else(|| Error::bitcode("metadata attachment id overflow"))?;
            let node = self.metadata_slot(raw)?;
            if !matches!(
                self.module.metadata(node),
                Metadata::Node { .. }
                    | Metadata::Debug(_)
                    | Metadata::Location { .. }
                    | Metadata::Placeholder
            ) {
                if old_metadata {
                    continue;
                }
                return Err(Error::bitcode(
                    "metadata attachment must reference a metadata node",
                ));
            }
            kind_order.push((pair[0], MetadataAttachment { kind, node }));
        }
        kind_order.sort_by_key(|(_, attachment)| metadata_kind_rank(&attachment.kind));
        for (_, attachment) in kind_order {
            append_metadata_attachment(&mut attachments, attachment);
        }
        Ok(attachments)
    }

    fn read_global_decl_attachment(&mut self, record: &Record) -> Result<()> {
        if record.operands.is_empty() || record.operands.len().is_multiple_of(2) {
            return Err(Error::bitcode("invalid global metadata attachment record"));
        }
        let value = usize::try_from(record.operands.at(0)?)
            .map_err(|_| Error::bitcode("global metadata attachment value is out of range"))?;
        let target =
            self.values.get(value).copied().ok_or_else(|| {
                Error::bitcode("global metadata attachment value is out of range")
            })?;
        let attachments = self.decode_attachment_pairs(record.operands.slice(1..)?)?;
        // Appended in place: copying the list for each record was quadratic
        // in the records for one global.
        match target {
            ValueRef::Global(id) => {
                for attachment in attachments {
                    self.module.globals[id].push_metadata(attachment);
                }
            }
            ValueRef::Function(id) => {
                for attachment in attachments {
                    self.module.functions[id].push_metadata(attachment);
                }
            }
            ValueRef::Constant(_) => {
                return Err(Error::bitcode(
                    "metadata attachment target is not a global object",
                ));
            }
        }
        Ok(())
    }

    fn read_metadata_attachments(&mut self, block: &Block, state: &mut FuncState) -> Result<()> {
        // Records for one instruction are merged together: merging each record
        // as it arrives rebuilds the attachment index for every record.
        let mut pending: FastHashMap<InstId, Vec<MetadataAttachment>> = FastHashMap::default();
        for record in block.records() {
            if record.code != METADATA_ATTACHMENT {
                continue;
            }
            if record.operands.is_empty() {
                return Err(Error::bitcode("empty metadata attachment record"));
            }
            if record.operands.len().is_multiple_of(2) {
                let attachments = self.decode_attachment_pairs(&record.operands)?;
                for attachment in attachments {
                    self.module.functions[state.id].push_metadata(attachment);
                }
                continue;
            }
            let ordinal = usize::try_from(record.operands.at(0)?)
                .map_err(|_| Error::bitcode("metadata attachment instruction overflow"))?;
            let ordinal = u32::try_from(ordinal)
                .map_err(|_| Error::bitcode("metadata attachment instruction overflow"))?;
            let inst = llvm_rust_ir::InstId::try_from_raw(ordinal)
                .ok_or_else(|| Error::bitcode("metadata attachment instruction overflow"))?;
            self.module.functions[state.id]
                .insts
                .try_get(inst)
                .ok_or_else(|| Error::bitcode("metadata attachment instruction is out of range"))?;
            let attachments = self.decode_attachment_pairs(record.operands.slice(1..)?)?;
            pending.entry(inst).or_default().extend(attachments);
        }
        for (inst, attachments) in pending {
            self.module.functions[state.id]
                .inst_metadata
                .merge_metadata(inst, attachments);
        }
        Ok(())
    }

    fn legacy_metadata_kind(&self, id: u64) -> Option<&'static str> {
        if self.module_version > 1 {
            return None;
        }
        Some(match id {
            0 => "dbg",
            1 => "tbaa",
            2 => "prof",
            3 => "fpmath",
            4 => "range",
            5 => "tbaa.struct",
            6 => "nontemporal",
            7 => "invariant.load",
            8 => "alias.scope",
            9 => "noalias",
            10 => "llvm.mem.parallel_loop_access",
            11 => "nonnull",
            12 => "dereferenceable",
            13 => "dereferenceable_or_null",
            14 => "make.implicit",
            15 => "unpredictable",
            16 => "invariant.group",
            17 => "align",
            18 => "llvm.loop",
            19 => "type",
            20 => "section_prefix",
            21 => "absolute_symbol",
            22 => "associated",
            23 => "callees",
            24 => "irr_loop",
            25 => "llvm.access.group",
            26 => "callback",
            _ => return None,
        })
    }

    fn read_metadata_kinds(&mut self, block: &Block) -> Result<()> {
        for record in block.records() {
            if record.code != METADATA_KIND {
                continue;
            }
            if record.operands.len() < 2 {
                return Err(Error::bitcode("invalid metadata kind record"));
            }
            let id = record.operands.at(0)?;
            let mut bytes = Vec::with_capacity(record.operands.len() - 1);
            for &operand in record.operands.slice(1..)? {
                bytes.push(operand as u8);
            }
            let name = decode_name_bytes(&bytes);
            self.metadata_kinds.insert(id, name);
        }
        Ok(())
    }

    fn read_metadata_strings(&mut self, record: &Record) -> Result<()> {
        if record.operands.len() < 2 {
            return Err(Error::bitcode("invalid metadata strings record"));
        }
        let count = usize::try_from(record.operands.at(0)?)
            .map_err(|_| Error::bitcode("metadata string count overflow"))?;
        let offset = usize::try_from(record.operands.at(1)?)
            .map_err(|_| Error::bitcode("metadata string offset overflow"))?;
        if (count as u128) * 6 > (offset as u128) * 8 {
            return Err(Error::bitcode(
                "metadata string count exceeds the length table",
            ));
        }
        let blob = record
            .blob
            .as_deref()
            .ok_or_else(|| Error::bitcode("metadata strings record without blob"))?;
        if offset > blob.len() {
            return Err(Error::bitcode("metadata string offset is out of range"));
        }
        let mut bit = 0;
        let mut lengths = Vec::with_capacity(count);
        for _ in 0..count {
            lengths.push(
                usize::try_from(read_vbr6(&blob[..offset], &mut bit)?)
                    .map_err(|_| Error::bitcode("metadata string length overflow"))?,
            );
        }
        let chars = &blob[offset..];
        let mut position: usize = 0;
        for length in lengths {
            let end = position
                .checked_add(length)
                .ok_or_else(|| Error::bitcode("metadata string length overflow"))?;
            if end > chars.len() {
                return Err(Error::bitcode("truncated metadata string"));
            }
            self.push_metadata(Metadata::String(Arc::from(chars[position..end].to_vec())))?;
            position = end;
        }
        Ok(())
    }

    fn metadata_slot(&mut self, bc_id: u64) -> Result<MetadataId> {
        let (id, index, created) = self.metadata_slot_entry(bc_id)?;
        if created {
            self.metadata_forward_refs.push(index);
        }
        Ok(id)
    }

    /// MetadataList::hasFwdRefs. A passing check drops every entry, so each
    /// forward reference is looked at once more after its definition.
    fn has_metadata_forward_refs(&mut self) -> bool {
        let ids = &self.metadata_ids;
        let metadata = &self.module.metadata;
        self.metadata_forward_refs.retain(|&index| {
            ids.get(index)
                .copied()
                .flatten()
                .is_some_and(|id| matches!(metadata.get(id), Metadata::Placeholder))
        });
        !self.metadata_forward_refs.is_empty()
    }

    /// Returns the entry for `bc_id`, its index and whether it is new.
    fn metadata_slot_entry(&mut self, bc_id: u64) -> Result<(MetadataId, usize, bool)> {
        let index = usize::try_from(bc_id)
            .ok()
            .and_then(|value| value.checked_sub(1))
            .ok_or_else(|| Error::bitcode("invalid metadata id 0"))?;
        if index >= self.metadata_budget {
            return Err(Error::bitcode("metadata ids exceed the input size budget"));
        }
        if index >= self.metadata_ids.len() {
            self.metadata_ids.resize(index + 1, None);
        }
        if let Some(id) = self.metadata_ids[index] {
            return Ok((id, index, false));
        }
        let id = self.module.add_metadata(Metadata::Placeholder);
        self.metadata_ids[index] = Some(id);
        Ok((id, index, true))
    }

    fn store_old_metadata(
        &mut self,
        metadata: Metadata,
        reserved: &[MetadataId],
        index: &mut usize,
    ) -> Result<()> {
        let Some(&id) = reserved.get(*index) else {
            self.push_metadata(metadata)?;
            return Ok(());
        };
        *index += 1;
        let is_node = matches!(metadata, Metadata::Node { .. });
        *self.module.metadata.get_mut(id) = metadata;
        if is_node {
            self.module.metadata_nodes.push(id);
        }
        Ok(())
    }

    fn push_metadata(&mut self, metadata: Metadata) -> Result<MetadataId> {
        self.next_metadata_id = self
            .next_metadata_id
            .checked_add(1)
            .ok_or_else(|| Error::bitcode("metadata id overflow"))?;
        // A definition, not a reference: it resolves its slot at once.
        let (id, _, _) = self.metadata_slot_entry(self.next_metadata_id)?;
        let is_node = matches!(metadata, Metadata::Node { .. });
        *self.module.metadata.get_mut(id) = metadata;
        if is_node {
            self.module.metadata_nodes.push(id);
        }
        Ok(id)
    }

    fn resolve_legacy_type_refs(&mut self) {
        let mut types: FastHashMap<&[u8], MetadataId> = FastHashMap::default();
        for (id, metadata) in self.module.metadata.iter() {
            if let Metadata::Debug(debug) = metadata
                && let DebugKind::CompositeType {
                    identifier: Some(identifier),
                    ..
                } = &debug.kind
                && let Metadata::String(bytes) = self.module.metadata(*identifier)
            {
                types.entry(bytes).or_insert(id);
            }
        }
        if types.is_empty() {
            return;
        }
        // By node, not by text: many references share one long identifier.
        let refs: FastHashMap<MetadataId, MetadataId> = self
            .module
            .metadata
            .iter()
            .filter_map(|(id, metadata)| match metadata {
                Metadata::String(bytes) => Some((id, *types.get(bytes.as_ref())?)),
                _ => None,
            })
            .collect();
        let resolve = |id: MetadataId| refs.get(&id).copied().unwrap_or(id);
        let ids: Vec<MetadataId> = self.module.metadata.iter().map(|(id, _)| id).collect();
        for id in ids {
            // Version-1 bitcode encoded some debug type references as plain
            // metadata strings. Modern tuple operands use the same variant, so
            // only apply the generic rewrite to legacy modules.
            if self.module_version <= 1
                && let Metadata::Node { operands, .. } = self.module.metadata(id)
            {
                let mut resolved = operands.clone();
                for operand in &mut resolved {
                    if let MetadataOperand::Node(child) = operand {
                        *child = resolve(*child);
                    }
                }
                if let Metadata::Node { operands, .. } = &mut self.module.metadata[id] {
                    *operands = resolved;
                }
                continue;
            }
            let Metadata::Debug(debug) = self.module.metadata(id) else {
                continue;
            };
            let mut debug = debug.clone();
            match &mut debug.kind {
                DebugKind::CompositeType {
                    scope,
                    base_type,
                    vtable_holder,
                    specification,
                    data_location,
                    associated,
                    allocated,
                    rank,
                    annotations,
                    ..
                } => {
                    for field in [
                        scope,
                        base_type,
                        vtable_holder,
                        specification,
                        data_location,
                        associated,
                        allocated,
                        rank,
                        annotations,
                    ]
                    .into_iter()
                    .flatten()
                    {
                        *field = resolve(*field);
                    }
                }
                DebugKind::DerivedType {
                    scope,
                    base_type,
                    extra_data,
                    ..
                } => {
                    for field in [scope, base_type, extra_data].into_iter().flatten() {
                        *field = resolve(*field);
                    }
                }
                DebugKind::Subprogram {
                    scope,
                    ty,
                    containing_type,
                    ..
                } => {
                    for field in [scope, ty, containing_type].into_iter().flatten() {
                        *field = resolve(*field);
                    }
                }
                DebugKind::LocalVariable { scope, ty, .. }
                | DebugKind::GlobalVariable { scope, ty, .. } => {
                    for field in [scope, ty].into_iter().flatten() {
                        *field = resolve(*field);
                    }
                }
                DebugKind::ImportedEntity { scope, entity, .. } => {
                    for field in [scope, entity].into_iter().flatten() {
                        *field = resolve(*field);
                    }
                }
                DebugKind::TemplateTypeParameter { ty, .. }
                | DebugKind::TemplateValueParameter { ty, .. }
                | DebugKind::ObjCProperty { ty, .. } => {
                    if let Some(field) = ty {
                        *field = resolve(*field);
                    }
                }
                _ => {}
            }
            if let Metadata::Debug(slot) = &mut self.module.metadata[id] {
                *slot = debug;
            }
        }
    }

    fn upgrade_cu_subprograms(&mut self) {
        // Each unit replaces the one its subprograms have, so the last unit
        // that lists a subprogram gets it: from the last unit on, the first
        // one that comes to a list or a subprogram is the only one that counts.
        let pairs = std::mem::take(&mut self.cu_subprograms);
        let mut seen_lists = FastHashSet::default();
        let mut seen_subprograms = FastHashSet::default();
        for (cu, list) in pairs.into_iter().rev() {
            if !seen_lists.insert(list) {
                continue;
            }
            let operands = match self.module.metadata(list) {
                Metadata::Node { operands, .. } => operands.clone(),
                _ => continue,
            };
            for operand in operands {
                let MetadataOperand::Node(sp) = operand else {
                    continue;
                };
                if let Metadata::Debug(debug) = &mut self.module.metadata[sp]
                    && let DebugKind::Subprogram { unit, .. } = &mut debug.kind
                    && seen_subprograms.insert(sp)
                {
                    *unit = Some(cu);
                }
            }
        }
    }

    /// The scope of the entity that `id` names, through the expressions that
    /// wrap it. `cache` keeps the answer for each of them.
    fn debug_scope(
        &self,
        id: MetadataId,
        cache: &mut FastHashMap<MetadataId, Option<MetadataId>>,
    ) -> Option<MetadataId> {
        let mut current = id;
        let mut path = Vec::new();
        let scope = loop {
            if let Some(&scope) = cache.get(&current) {
                break scope;
            }
            let Metadata::Debug(debug) = self.module.metadata(current) else {
                break None;
            };
            match &debug.kind {
                DebugKind::GlobalVariableExpression { variable, .. } => {
                    // A cycle ends here: its members have no scope.
                    cache.insert(current, None);
                    path.push(current);
                    match variable {
                        Some(variable) => current = *variable,
                        None => break None,
                    }
                }
                DebugKind::ImportedEntity { scope, .. }
                | DebugKind::CompositeType { scope, .. }
                | DebugKind::GlobalVariable { scope, .. } => break *scope,
                _ => break None,
            }
        };
        for member in path {
            cache.insert(member, scope);
        }
        scope
    }

    fn enclosing_subprogram(
        &self,
        scope: MetadataId,
        cache: &mut FastHashMap<MetadataId, Option<MetadataId>>,
    ) -> Option<MetadataId> {
        let mut current = Some(scope);
        let mut seen = FastHashSet::default();
        let mut path = Vec::new();
        while let Some(id) = current {
            if let Some(&cached) = cache.get(&id) {
                for member in path {
                    cache.insert(member, cached);
                }
                return cached;
            }
            if !seen.insert(id) {
                break;
            }
            path.push(id);
            match self.module.metadata(id) {
                Metadata::Debug(debug) => match &debug.kind {
                    DebugKind::Subprogram { .. } => {
                        for member in path {
                            cache.insert(member, Some(id));
                        }
                        return Some(id);
                    }
                    DebugKind::LexicalBlock { scope, .. }
                    | DebugKind::LexicalBlockFile { scope, .. } => current = *scope,
                    _ => break,
                },
                _ => break,
            }
        }
        for member in path {
            cache.insert(member, None);
        }
        None
    }

    fn upgrade_cu_locals(&mut self) {
        let cus: Vec<MetadataId> = self
            .module
            .named_metadata
            .iter()
            .filter(|(name, _)| self.module.name(*name) == "llvm.dbg.cu")
            .flat_map(|(_, nodes)| nodes.iter().copied())
            .collect();
        // In the order found, so that the new lists are numbered alike each run.
        let mut moved_by_sp: Vec<(MetadataId, Vec<MetadataId>)> = Vec::new();
        let mut moved_slots: FastHashMap<MetadataId, usize> = FastHashMap::default();
        let mut scope_cache = FastHashMap::default();
        let mut enclosing_cache: FastHashMap<MetadataId, Option<MetadataId>> =
            FastHashMap::default();
        // What each list is without its locals, and the locals with their
        // subprograms; `None` for a list without any. Units that share a list
        // each get the new one, and each retain the locals.
        type Locals = Option<(MetadataId, Vec<(MetadataId, MetadataId)>)>;
        let mut split_lists: FastHashMap<MetadataId, Locals> = FastHashMap::default();
        for cu in cus {
            for field in [CuList::Globals, CuList::Imports, CuList::Enums] {
                let Some(list) = self.compile_unit_list(cu, field).copied() else {
                    continue;
                };
                let locals = split_lists.entry(list).or_insert_with(|| {
                    self.split_cu_locals(list, &mut scope_cache, &mut enclosing_cache)
                });
                let Some((kept, moved)) = locals else {
                    continue;
                };
                if let Some(list) = self.compile_unit_list(cu, field) {
                    *list = *kept;
                }
                for &mut (sp, entity) in moved {
                    let slot = *moved_slots.entry(sp).or_insert_with(|| {
                        moved_by_sp.push((sp, Vec::new()));
                        moved_by_sp.len() - 1
                    });
                    moved_by_sp[slot].1.push(entity);
                }
            }
        }
        if split_lists.values().all(Option::is_none) {
            return;
        }
        for (sp, moved) in moved_by_sp {
            let mut operands = match self.module.metadata(sp) {
                Metadata::Debug(debug) => match &debug.kind {
                    DebugKind::Subprogram { retained_nodes, .. } => *retained_nodes,
                    _ => None,
                },
                _ => None,
            }
            .and_then(|retained| match self.module.metadata(retained) {
                Metadata::Node { operands, .. } => Some(operands.clone()),
                _ => None,
            })
            .unwrap_or_default();
            operands.extend(moved.into_iter().map(MetadataOperand::Node));
            let retained = self.module.add_metadata(Metadata::Node {
                distinct: false,
                operands,
            });
            self.module.metadata_nodes.push(retained);
            if let Metadata::Debug(debug) = &mut self.module.metadata[sp]
                && let DebugKind::Subprogram { retained_nodes, .. } = &mut debug.kind
            {
                *retained_nodes = Some(retained);
            }
        }
        self.module.uniquify_metadata();
    }

    /// A list of the compile unit `cu`.
    fn compile_unit_list(&mut self, cu: MetadataId, list: CuList) -> Option<&mut MetadataId> {
        let Metadata::Debug(debug) = &mut self.module.metadata[cu] else {
            return None;
        };
        let DebugKind::CompileUnit {
            globals,
            imports,
            enums,
            ..
        } = &mut debug.kind
        else {
            return None;
        };
        match list {
            CuList::Globals => globals.as_mut(),
            CuList::Imports => imports.as_mut(),
            CuList::Enums => enums.as_mut(),
        }
    }

    /// `upgradeOneCULocalsList`: a new list of the entities of `list` that
    /// are not local to a function, and the subprogram and the node of each
    /// one that is. `None` if none is.
    fn split_cu_locals(
        &mut self,
        list: MetadataId,
        scope_cache: &mut FastHashMap<MetadataId, Option<MetadataId>>,
        enclosing_cache: &mut FastHashMap<MetadataId, Option<MetadataId>>,
    ) -> Option<(MetadataId, Vec<(MetadataId, MetadataId)>)> {
        let Metadata::Node { operands, .. } = self.module.metadata(list) else {
            return None;
        };
        let mut kept = Vec::with_capacity(operands.len());
        let mut moved = Vec::new();
        for operand in operands {
            let scope = match operand {
                MetadataOperand::Node(id) => self.debug_scope(*id, scope_cache),
                _ => None,
            };
            let local = scope.filter(|scope| {
                matches!(
                    self.module.metadata(*scope),
                    Metadata::Debug(debug)
                        if matches!(
                            debug.kind,
                            DebugKind::LexicalBlock { .. }
                                | DebugKind::LexicalBlockFile { .. }
                                | DebugKind::Subprogram { .. }
                        )
                )
            });
            match (operand, local) {
                (MetadataOperand::Node(id), Some(scope)) => {
                    // An entity whose scopes lead to no subprogram is dropped.
                    if let Some(sp) = self.enclosing_subprogram(scope, enclosing_cache) {
                        moved.push((sp, *id));
                    }
                }
                _ => kept.push(operand.clone()),
            }
        }
        if kept.len() == operands.len() {
            return None;
        }
        let kept = self.module.add_metadata(Metadata::Node {
            distinct: false,
            operands: kept,
        });
        self.module.metadata_nodes.push(kept);
        Some((kept, moved))
    }

    fn upgrade_module_flags(&mut self) {
        let Some((_, flags)) = self
            .module
            .named_metadata
            .iter()
            .find(|(name, _)| self.module.name(*name) == "llvm.module.flags")
        else {
            return;
        };
        let flags = flags.clone();
        for node in flags {
            let (name, value) = match self.module.metadata(node) {
                Metadata::Node { operands, .. } if operands.len() >= 3 => {
                    let name = match operands[1] {
                        MetadataOperand::Inline(id) | MetadataOperand::Node(id) => {
                            match self.module.metadata(id) {
                                Metadata::String(bytes) => Some(Arc::clone(bytes)),
                                _ => None,
                            }
                        }
                        MetadataOperand::Null => None,
                    };
                    let value = match operands[0] {
                        MetadataOperand::Inline(id) | MetadataOperand::Node(id) => {
                            match self.module.metadata(id) {
                                Metadata::Value { ty, value } => {
                                    match self.module.constants[*value].kind {
                                        ConstKind::Int(value) => Some((*ty, value)),
                                        _ => None,
                                    }
                                }
                                _ => None,
                            }
                        }
                        MetadataOperand::Null => None,
                    };
                    match (name, value) {
                        (Some(name), Some(value)) => (name, value),
                        _ => continue,
                    }
                }
                _ => continue,
            };
            let name = name.as_ref();
            let (ty, old) = value;
            let new = if name == b"PIC Level"
                || name == b"branch-target-enforcement"
                || name.starts_with(b"sign-return-address")
            {
                if old == 1 || old == 7 { Some(8) } else { None }
            } else if name == b"PIE Level" && old == 1 {
                Some(7)
            } else {
                None
            };
            let Some(new) = new else { continue };
            let constant = self.module.add_constant(Constant {
                ty,
                kind: ConstKind::Int(new),
            });
            let replacement = self.module.add_metadata_value(ty, constant);
            if let Metadata::Node { operands, .. } = &mut self.module.metadata[node] {
                operands[0] = MetadataOperand::Inline(replacement);
            }
        }
    }

    fn upgrade_cu_variables(&mut self) {
        if !self.need_upgrade_to_dgve {
            return;
        }
        let is_variable = |module: &Module, node: MetadataId| {
            matches!(
                module.metadata(node),
                Metadata::Debug(debug) if matches!(debug.kind, DebugKind::GlobalVariable { .. })
            )
        };
        let mut seen_lists = FastHashSet::default();
        let lists: Vec<MetadataId> = self
            .module
            .named_metadata
            .iter()
            .filter(|(name, _)| self.module.name(*name) == "llvm.dbg.cu")
            .flat_map(|(_, units)| units)
            .filter_map(|&unit| match self.module.metadata(unit) {
                Metadata::Debug(debug) => match debug.kind {
                    DebugKind::CompileUnit { globals, .. } => globals,
                    _ => None,
                },
                _ => None,
            })
            .filter(|list| seen_lists.insert(*list))
            .collect();
        for list in lists {
            let Metadata::Node { operands, .. } = self.module.metadata(list) else {
                continue;
            };
            let variables: Vec<(usize, MetadataId)> = operands
                .iter()
                .enumerate()
                .filter_map(|(index, operand)| match operand {
                    MetadataOperand::Node(node) if is_variable(&self.module, *node) => {
                        Some((index, *node))
                    }
                    _ => None,
                })
                .collect();
            for (index, variable) in variables {
                let node = self.variable_expression(variable);
                if let Metadata::Node { operands, .. } = &mut self.module.metadata[list] {
                    operands[index] = MetadataOperand::Node(node);
                }
            }
        }
        let globals: Vec<_> = self.module.globals.iter().map(|(id, _)| id).collect();
        for global in globals {
            let mut attachments = self.module.globals[global].metadata().to_vec();
            let mut changed = false;
            for attachment in &mut attachments {
                if attachment.kind == "dbg" && is_variable(&self.module, attachment.node) {
                    attachment.node = self.variable_expression(attachment.node);
                    changed = true;
                }
            }
            if changed {
                self.module.globals[global].set_metadata(attachments);
            }
        }
    }

    fn finish_metadata(&mut self) -> Result<()> {
        let unresolved: Vec<u64> = self
            .metadata_ids
            .iter()
            .enumerate()
            .filter_map(|(index, id)| {
                let id = (*id)?;
                matches!(self.module.metadata.get(id), Metadata::Placeholder)
                    .then_some(index as u64 + 1)
            })
            .collect();
        if !unresolved.is_empty() {
            return Err(Error::bitcode(format!(
                "unresolved metadata forward reference {unresolved:?}"
            )));
        }
        for metadata in self.module.metadata.values() {
            let Metadata::Debug(node) = metadata else {
                continue;
            };
            let DebugKind::ArgList { values } = &node.kind else {
                continue;
            };
            for value in values {
                if !matches!(
                    self.module.metadata(*value),
                    Metadata::Value { .. } | Metadata::LocalValue { .. }
                ) {
                    return Err(Error::bitcode("DIArgList operand is not a value"));
                }
            }
        }
        for (name, nodes) in &self.module.named_metadata {
            for id in nodes {
                if !matches!(
                    self.module.metadata(*id),
                    Metadata::Node { .. } | Metadata::Debug(_) | Metadata::Location { .. }
                ) {
                    return Err(Error::bitcode(format!(
                        "named metadata `!{}` references a non-node entry",
                        self.module.name(*name)
                    )));
                }
            }
        }
        // Bitcode writers emit non-distinct metadata nodes already uniqued.
        // Trusting that invariant avoids a full uniquing pass on every read.
        Ok(())
    }

    fn read_operand_bundle_tags(&mut self, block: &Block) -> Result<()> {
        for record in block.records() {
            if record.code != 1 {
                continue;
            }
            let tag = bytes_to_name(&record.operands);
            self.operand_bundle_tags.push(tag);
        }
        Ok(())
    }

    fn read_sync_scope_names(&mut self, block: &Block) -> Result<()> {
        for record in block.records() {
            if record.code != 1 {
                continue;
            }
            let name = bytes_to_name(&record.operands);
            self.sync_scope_names.push(name);
        }
        Ok(())
    }

    fn sync_scope_at(&mut self, code: u64) -> Result<SyncScope> {
        Ok(match code {
            0 => SyncScope::SingleThread,
            1 => SyncScope::System,
            _ => {
                let name = self
                    .sync_scope_names
                    .get(code as usize)
                    .cloned()
                    .ok_or_else(|| Error::bitcode("sync scope index is out of range"))?;
                SyncScope::Custom(
                    self.module
                        .intern_sync_scope(&name)
                        .ok_or_else(|| Error::bitcode("too many custom synchronization scopes"))?,
                )
            }
        })
    }

    fn constant_has_local_refs(code: u64) -> bool {
        matches!(
            code,
            CST_AGGREGATE
                | CST_CE_BINOP
                | CST_CE_CMP
                | CST_CE_SELECT
                | CST_CE_UNOP
                | CST_CE_CAST
                | CST_CE_EXTRACTELT
                | CST_CE_INSERTELT
                | CST_CE_SHUFFLEVEC
                | CST_CE_SHUFVEC_EX
                | CST_PTRAUTH
                | CST_PTRAUTH2
                | CST_DSO_LOCAL_EQUIVALENT
                | CST_NO_CFI_VALUE
                | CST_CE_GEP_WITH_INRANGE
                | CST_CE_GEP
                | CST_CE_GEP_OLD
                | CST_CE_INBOUNDS_GEP
                | CST_CE_GEP_WITH_INRANGE_OLD
        )
    }

    /// Reads a function-local constants block.
    ///
    /// LLVM emits local constants in the function value namespace, and an
    /// aggregate may reference a later constant. Reserve local slots for
    /// records that can contain references before decoding them.
    fn read_function_constants(&mut self, block: &Block, local_base: u32) -> Result<Vec<ConstId>> {
        let mut current_ty = None;
        let mut current_type_index = None;
        let mut records = Vec::new();
        for record in block.records() {
            if record.code == CST_SETTYPE {
                let type_index = record.operands.first().copied().unwrap_or(0);
                current_type_index = Some(type_index);
                current_ty = Some(self.type_at(type_index)?);
                continue;
            }
            let ty = current_ty.ok_or_else(|| Error::bitcode("constant without a type"))?;
            records.push((
                record.code,
                ty,
                record,
                current_type_index.ok_or_else(|| Error::bitcode("constant without a type"))?,
            ));
        }
        let has_refs: Vec<bool> = records
            .iter()
            .map(|(code, _, _, _)| Self::constant_has_local_refs(*code))
            .collect();
        // A placeholder: one of the two loops below sets every slot.
        let mut ids = vec![ConstId::from_raw(0); records.len()];
        // Scalar records cannot refer to another local constant. Decode them
        // through the module cache so repeated integers do not each reserve a
        // permanent arena slot.
        for (index, (code, ty, record, type_index)) in records.iter().enumerate() {
            if has_refs[index] {
                continue;
            }
            self.constant_type_index = Some(*type_index);
            let (kind, pending) =
                self.read_constant_kind_with_locals(*code, *ty, record, None, local_base)?;
            let id = self.module.add_constant(Constant::new(*ty, kind));
            ids[index] = id;
            if let Some((function, block)) = pending {
                self.note_block_address(id, function, block);
            }
        }
        for (index, (_, ty, _, _)) in records.iter().enumerate() {
            if has_refs[index] {
                ids[index] = self.module.add_constant_slot(*ty);
            }
        }
        let mut pending_bitcasts = Vec::new();
        // The reserved slots are consecutive; the last one ends the range.
        let slots_end = records
            .iter()
            .enumerate()
            .rev()
            .find(|(index, _)| has_refs[*index])
            .map_or(0, |(index, _)| ids[index].raw() + 1);
        for (index, (code, ty, record, type_index)) in records.iter().enumerate() {
            if !has_refs[index] {
                continue;
            }
            let id = ids[index];
            self.constant_type_index = Some(*type_index);
            self.unfilled_constants = id.raw()..slots_end;
            let decoded =
                self.read_constant_kind_with_locals(*code, *ty, record, Some(&ids), local_base);
            self.unfilled_constants = 0..0;
            let (kind, pending) = decoded?;
            self.module.constants[id] = Constant::new(*ty, kind);
            if let Some((function, block)) = pending {
                self.note_block_address(id, function, block);
            }
            if let Some(cast) = self.pending_bitcast.take() {
                self.deferred_bitcasts.insert(id.raw());
                pending_bitcasts.push((id, cast));
            }
        }
        self.fold_pending_bitcasts(pending_bitcasts);
        Ok(ids)
    }

    fn constant_int(&self, id: ConstId) -> Option<u128> {
        match self.module.constant(id).kind {
            ConstKind::Int(value) => Some(value),
            _ => None,
        }
    }

    /// A slot not read yet, or a bitcast whose fold waits for one.
    fn slot_is_pending(&self, slot: u32) -> bool {
        self.unfilled_constants.contains(&slot)
            || (!self.deferred_bitcasts.is_empty() && self.deferred_bitcasts.contains(&slot))
    }

    #[cfg(test)]
    fn constant_is_all_ones(&mut self, id: ConstId) -> bool {
        matches!(self.all_ones_answer(id), AllOnes::Yes)
    }

    /// Whether every bit of a constant is one, as LLVM's
    /// `Constant::isAllOnesValue` sees it once forward references resolve.
    ///
    /// Answers are cached for the whole read. One that depends on a slot
    /// not filled yet is `Pending`: it is not cached, but each aggregate on
    /// the way remembers the element to resume at and the slot, so asking
    /// again while the slot is empty costs one lookup, and asking after it
    /// is filled resumes there. Many bitcasts of one wide vector with a
    /// late element therefore walk it once.
    fn all_ones_answer(&mut self, id: ConstId) -> AllOnes {
        enum Frame {
            Eval(ConstId),
            Aggregate(ConstId, usize),
        }
        let mut visiting: FastHashSet<ConstId> = FastHashSet::default();
        let mut stack = vec![Frame::Eval(id)];
        let mut values: Vec<AllOnes> = Vec::new();
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Eval(current) => {
                    if self.slot_is_pending(current.raw()) {
                        values.push(AllOnes::Pending(current.raw()));
                        continue;
                    }
                    if let Some(&ones) = self.all_ones_constants.get(&current) {
                        values.push(if ones { AllOnes::Yes } else { AllOnes::No });
                        continue;
                    }
                    let mut start = 0;
                    if let Some(&(resume, slot)) = self.all_ones_blocked.get(&current) {
                        if self.slot_is_pending(slot) {
                            values.push(AllOnes::Pending(slot));
                            continue;
                        }
                        start = resume;
                    }
                    if !visiting.insert(current) {
                        self.all_ones_constants.insert(current, false);
                        values.push(AllOnes::No);
                        continue;
                    }
                    let constant = self.module.constant(current);
                    let leaf = match &constant.kind {
                        ConstKind::Int(value) => Some(match self.module.types.get(constant.ty) {
                            Type::Int(width) => *value & int_mask(*width) == int_mask(*width),
                            Type::Vector { elem, .. } => match self.module.types.get(*elem) {
                                Type::Int(width) => *value & int_mask(*width) == int_mask(*width),
                                _ => false,
                            },
                            _ => false,
                        }),
                        ConstKind::Float(bits) => Some(match self.module.types.get(constant.ty) {
                            Type::Float(llvm_rust_ir::FloatKind::Float) => {
                                *bits & u64::from(u32::MAX) == u64::from(u32::MAX)
                            }
                            Type::Float(llvm_rust_ir::FloatKind::Double) => *bits == u64::MAX,
                            _ => false,
                        }),
                        // Check elements in order and stop at the first that
                        // is not all ones, as LLVM does: a cyclic aggregate
                        // costs no more than its elements before the cycle
                        // check rejects it.
                        ConstKind::Aggregate(elements) => match elements.get(start).copied() {
                            Some(element) => {
                                stack.push(Frame::Aggregate(current, start));
                                stack.push(Frame::Eval(element));
                                None
                            }
                            None => Some(false),
                        },
                        _ => Some(false),
                    };
                    if let Some(ones) = leaf {
                        visiting.remove(&current);
                        self.all_ones_constants.insert(current, ones);
                        values.push(if ones { AllOnes::Yes } else { AllOnes::No });
                    }
                }
                Frame::Aggregate(current, index) => {
                    let answer = values.pop().unwrap_or(AllOnes::No);
                    if let AllOnes::Yes = answer {
                        let next = match &self.module.constant(current).kind {
                            ConstKind::Aggregate(elements) => elements.get(index + 1).copied(),
                            _ => None,
                        };
                        if let Some(element) = next {
                            stack.push(Frame::Aggregate(current, index + 1));
                            stack.push(Frame::Eval(element));
                            continue;
                        }
                    }
                    visiting.remove(&current);
                    match answer {
                        AllOnes::Pending(slot) => {
                            self.all_ones_blocked.insert(current, (index, slot));
                        }
                        AllOnes::Yes | AllOnes::No => {
                            self.all_ones_blocked.remove(&current);
                            self.all_ones_constants
                                .insert(current, matches!(answer, AllOnes::Yes));
                        }
                    }
                    values.push(answer);
                }
            }
        }
        values.pop().unwrap_or(AllOnes::No)
    }

    fn fold_bitcast(
        &mut self,
        target: TypeId,
        source_ty: TypeId,
        value: ConstId,
    ) -> Option<ConstKind> {
        let answer = self.all_ones_answer(value);
        if let AllOnes::Pending(_) = answer {
            self.pending_bitcast = Some((target, source_ty, value));
            return None;
        }
        if let AllOnes::Yes = answer {
            // FoldBitCast: an all-ones value casts to the all-ones value of
            // the target type, a vector's as a splat of its element's.
            let element = match self.module.types.get(target) {
                Type::Vector { elem, .. } => *elem,
                _ => target,
            };
            return match self.module.types.get(element) {
                Type::Int(width) => Some(ConstKind::Int(int_mask(*width))),
                Type::Float(llvm_rust_ir::FloatKind::Float) => {
                    Some(ConstKind::Float(u64::from(u32::MAX)))
                }
                Type::Float(llvm_rust_ir::FloatKind::Double) => Some(ConstKind::Float(u64::MAX)),
                _ => None,
            };
        }
        let constant = self.module.constant(value);
        match (
            self.module.types.get(source_ty),
            self.module.types.get(target),
        ) {
            (Type::Int(32), Type::Float(llvm_rust_ir::FloatKind::Float)) => match constant.kind {
                ConstKind::Int(bits) => {
                    Some(ConstKind::Float((bits & u128::from(u32::MAX)) as u64))
                }
                _ => None,
            },
            (Type::Int(64), Type::Float(llvm_rust_ir::FloatKind::Double)) => match constant.kind {
                ConstKind::Int(bits) => Some(ConstKind::Float(bits as u64)),
                _ => None,
            },
            (Type::Float(llvm_rust_ir::FloatKind::Float), Type::Int(32)) => match constant.kind {
                ConstKind::Float(bits) => Some(ConstKind::Int(u128::from(bits))),
                _ => None,
            },
            (Type::Float(llvm_rust_ir::FloatKind::Double), Type::Int(64)) => match constant.kind {
                ConstKind::Float(bits) => Some(ConstKind::Int(u128::from(bits))),
                _ => None,
            },
            _ => None,
        }
    }

    #[cfg(test)]
    fn read_constant_kind(&mut self, code: u64, ty: TypeId, record: &Record) -> Result<ConstKind> {
        Ok(self
            .read_constant_kind_with_locals(code, ty, record, None, 0)?
            .0)
    }

    fn read_constant_kind_with_locals(
        &mut self,
        code: u64,
        ty: TypeId,
        record: &Record,
        locals: Option<&[ConstId]>,
        local_base: u32,
    ) -> Result<(ConstKind, Option<(u32, u32)>)> {
        let mut pending = None;
        let kind = match code {
            CST_NULL => match self.module.types.get(ty) {
                Type::Int(_) | Type::Byte(_) => ConstKind::Int(0),
                Type::Float(kind) => float_zero(*kind),
                Type::Vector { elem, .. }
                    if matches!(self.module.types.get(*elem), Type::Pointer(_)) =>
                {
                    ConstKind::Null
                }
                Type::Array { .. }
                | Type::Struct { .. }
                | Type::Vector { .. }
                | Type::Target { .. } => ConstKind::ZeroInitializer,
                _ => ConstKind::Null,
            },
            CST_UNDEF => ConstKind::Undef,
            CST_POISON => ConstKind::Poison,
            CST_INLINEASM => {
                if record.operands.len() < 3 {
                    return Err(Error::bitcode("invalid inline asm record"));
                }
                if !matches!(self.module.types.get(ty), Type::Pointer(_)) {
                    return Err(Error::bitcode("inline asm type is not a pointer"));
                }
                let fn_ty = self.type_at(record.operands.at(0)?)?;
                if !matches!(self.module.types.get(fn_ty), Type::Function { .. }) {
                    return Err(Error::bitcode(format!(
                        "inline asm type is not a function type (ty={ty:?}, fn={fn_ty:?})"
                    )));
                }
                let flags = record.operands.at(1)?;
                let asm_len = usize::try_from(record.operands.at(2)?)
                    .map_err(|_| Error::bitcode("inline asm string length overflow"))?;
                let asm_start: usize = 3;
                let asm_end = asm_start
                    .checked_add(asm_len)
                    .ok_or_else(|| Error::bitcode("inline asm string length overflow"))?;
                if asm_end >= record.operands.len() {
                    return Err(Error::bitcode("truncated inline asm string"));
                }
                let constraints_len = usize::try_from(record.operands.at(asm_end)?)
                    .map_err(|_| Error::bitcode("inline asm constraint length overflow"))?;
                let constraints_start = asm_end + 1;
                let constraints_end = constraints_start
                    .checked_add(constraints_len)
                    .ok_or_else(|| Error::bitcode("inline asm constraint length overflow"))?;
                if constraints_end > record.operands.len() {
                    return Err(Error::bitcode("truncated inline asm constraints"));
                }
                let mut asm: Vec<u8> = record
                    .operands
                    .slice(asm_start..asm_end)?
                    .iter()
                    .map(|byte| *byte as u8)
                    .collect();
                upgrade_inline_asm_string(&mut asm);
                let constraints = self.inline_asm_constraints(
                    fn_ty,
                    record.operands.slice(constraints_start..constraints_end)?,
                )?;
                ConstKind::InlineAsm(Box::new(InlineAsmData {
                    fn_ty,
                    asm,
                    constraints,
                    sideeffect: flags & 1 != 0,
                    alignstack: flags & 2 != 0,
                    inteldialect: flags & 4 != 0,
                    unwind: flags & 8 != 0,
                }))
            }
            CST_INLINEASM_OLD2 | CST_INLINEASM_OLD3 => {
                if record.operands.len() < 3 {
                    return Err(Error::bitcode("invalid old inline asm record"));
                }
                if !matches!(self.module.types.get(ty), Type::Pointer(_)) {
                    return Err(Error::bitcode("inline asm type is not a pointer"));
                }
                let fn_ty = self
                    .constant_type_index
                    .and_then(|index| self.old_pointer_elements.get(&(index as usize)).copied())
                    .ok_or_else(|| Error::bitcode("inline asm without a function type"))?;
                if !matches!(self.module.types.get(fn_ty), Type::Function { .. }) {
                    return Err(Error::bitcode("inline asm type is not a function type"));
                }
                let flags = record.operands.at(0)?;
                let asm_len = usize::try_from(record.operands.at(1)?)
                    .map_err(|_| Error::bitcode("inline asm string length overflow"))?;
                let asm_start: usize = 2;
                let asm_end = asm_start
                    .checked_add(asm_len)
                    .ok_or_else(|| Error::bitcode("inline asm string length overflow"))?;
                if asm_end >= record.operands.len() {
                    return Err(Error::bitcode("truncated inline asm string"));
                }
                let constraints_len = usize::try_from(record.operands.at(asm_end)?)
                    .map_err(|_| Error::bitcode("inline asm constraint length overflow"))?;
                let constraints_start = asm_end + 1;
                let constraints_end = constraints_start
                    .checked_add(constraints_len)
                    .ok_or_else(|| Error::bitcode("inline asm constraint length overflow"))?;
                if constraints_end > record.operands.len() {
                    return Err(Error::bitcode("truncated inline asm constraints"));
                }
                let mut asm: Vec<u8> = record
                    .operands
                    .slice(asm_start..asm_end)?
                    .iter()
                    .map(|byte| *byte as u8)
                    .collect();
                upgrade_inline_asm_string(&mut asm);
                let constraints = self.inline_asm_constraints(
                    fn_ty,
                    record.operands.slice(constraints_start..constraints_end)?,
                )?;
                ConstKind::InlineAsm(Box::new(InlineAsmData {
                    fn_ty,
                    asm,
                    constraints,
                    sideeffect: flags & 1 != 0,
                    alignstack: flags & 2 != 0,
                    inteldialect: flags & 4 != 0,
                    unwind: code == CST_INLINEASM_OLD3 && flags & 8 != 0,
                }))
            }
            CST_BLOCKADDRESS => {
                if record.operands.len() < 3 {
                    return Err(Error::bitcode("invalid blockaddress record"));
                }
                if !matches!(self.module.types.get(ty), Type::Pointer(_)) {
                    return Err(Error::bitcode("blockaddress type is not a pointer"));
                }
                pending = Some((record.operands.at(1)? as u32, record.operands.at(2)? as u32));
                ConstKind::BlockAddress {
                    function: FuncId::from_raw(0),
                    block: BlockId::from_raw(0),
                }
            }
            CST_INTEGER | CST_BYTE => {
                let value = decode_signed(record.operands.first().copied().unwrap_or(0));
                ConstKind::Int(value as u128)
            }
            CST_WIDE_INTEGER | CST_WIDE_BYTE => {
                if record.operands.is_empty() {
                    return Err(Error::bitcode("empty wide integer constant"));
                }
                let mut value = 0u128;
                for (index, operand) in record.operands.iter().enumerate() {
                    let word = decode_signed(*operand) as u64;
                    if index >= 2 {
                        if word != 0 {
                            return Err(Error::bitcode(
                                "integer constants wider than 128 bits are not supported",
                            ));
                        }
                        continue;
                    }
                    value |= (word as u128) << (index * 64);
                }
                let bits = self.module.types.get(ty).int_bits().unwrap_or(128);
                if bits < 128 {
                    value &= (1u128 << bits) - 1;
                }
                ConstKind::Int(value)
            }
            CST_FLOAT => {
                let scalar_ty = match self.module.types.get(ty) {
                    Type::Float(_) => ty,
                    Type::Vector { elem, .. }
                        if matches!(self.module.types.get(*elem), Type::Float(_)) =>
                    {
                        *elem
                    }
                    _ => return Err(Error::bitcode("float constant without a float type")),
                };
                let kind = match self.module.types.get(scalar_ty) {
                    Type::Float(kind) => *kind,
                    _ => return Err(Error::bitcode("float constant without a float type")),
                };
                match kind {
                    llvm_rust_ir::FloatKind::Half
                    | llvm_rust_ir::FloatKind::BFloat
                    | llvm_rust_ir::FloatKind::Float
                    | llvm_rust_ir::FloatKind::Double => {
                        ConstKind::Float(record.operands.first().copied().unwrap_or(0))
                    }
                    llvm_rust_ir::FloatKind::Fp128 => {
                        let low = record.operands.first().copied().unwrap_or(0);
                        let high = record.operands.get(1).copied().unwrap_or(0);
                        ConstKind::Float128(u128::from(low) | (u128::from(high) << 64))
                    }
                    llvm_rust_ir::FloatKind::PpcFp128 => {
                        let high = record.operands.first().copied().unwrap_or(0);
                        let low = record.operands.get(1).copied().unwrap_or(0);
                        ConstKind::Float128(u128::from(low) | (u128::from(high) << 64))
                    }
                    llvm_rust_ir::FloatKind::X86Fp80 => {
                        let word0 = record.operands.first().copied().unwrap_or(0);
                        let word1 = record.operands.get(1).copied().unwrap_or(0);
                        let low = (word1 & 0xffff) | (word0 << 16);
                        let high = word0 >> 48;
                        ConstKind::Float128(llvm_rust_ir::canonical_x86_fp80(
                            u128::from(low) | (u128::from(high) << 64),
                        ))
                    }
                }
            }
            CST_DSO_LOCAL_EQUIVALENT => {
                if record.operands.len() < 2 {
                    return Err(Error::bitcode("invalid dso_local_equivalent record"));
                }
                let value_ty = self.type_at(record.operands.at(0)?)?;
                let value =
                    self.resolve_const_in(record.operands.at(1)? as u32, locals, local_base)?;
                ConstKind::Expr(ConstExpr::DsoLocalEquivalent {
                    value: Operand::constant(value_ty, value),
                })
            }
            CST_NO_CFI_VALUE => {
                if record.operands.len() < 2 {
                    return Err(Error::bitcode("invalid no_cfi record"));
                }
                let value_ty = self.type_at(record.operands.at(0)?)?;
                let value =
                    self.resolve_const_in(record.operands.at(1)? as u32, locals, local_base)?;
                ConstKind::Expr(ConstExpr::NoCfi {
                    value: Operand::constant(value_ty, value),
                })
            }
            CST_CE_BINOP => {
                if record.operands.len() < 3 {
                    return Err(Error::bitcode("invalid binary constant expression record"));
                }
                let is_float = matches!(self.module.types.get(ty), Type::Float(_));
                let op = binop_from_code(record.operands.at(0)? as u32, is_float)?;
                let lhs =
                    self.resolve_const_in(record.operands.at(1)? as u32, locals, local_base)?;
                let rhs =
                    self.resolve_const_in(record.operands.at(2)? as u32, locals, local_base)?;
                let flags = record.operands.get(3).copied().unwrap_or(0) as u32;
                if flags == 0
                    && let Type::Int(width) = *self.module.types.get(ty)
                    && let (Some(lhs_value), Some(rhs_value)) =
                        (self.constant_int(lhs), self.constant_int(rhs))
                    && let Some(value) = fold_int_binary(op, lhs_value, rhs_value, width)
                {
                    return Ok((ConstKind::Int(value), None));
                }
                ConstKind::Expr(ConstExpr::Binary {
                    op,
                    lhs: Operand::constant(ty, lhs),
                    rhs: Operand::constant(ty, rhs),
                    flags,
                })
            }
            CST_CE_UNOP => {
                if record.operands.len() < 2 {
                    return Err(Error::bitcode("invalid unary constant expression record"));
                }
                let value =
                    self.resolve_const_in(record.operands.at(1)? as u32, locals, local_base)?;
                ConstKind::Expr(ConstExpr::Unary {
                    op: record.operands.at(0)? as u32,
                    value: Operand::constant(ty, value),
                })
            }
            CST_CE_SELECT => {
                if record.operands.len() < 3 {
                    return Err(Error::bitcode("invalid select constant expression record"));
                }
                let cond =
                    self.resolve_const_in(record.operands.at(0)? as u32, locals, local_base)?;
                let true_value =
                    self.resolve_const_in(record.operands.at(1)? as u32, locals, local_base)?;
                let false_value =
                    self.resolve_const_in(record.operands.at(2)? as u32, locals, local_base)?;
                let cond_ty = self.module.constant(cond).ty;
                ConstKind::Expr(ConstExpr::Select {
                    cond: Operand::constant(cond_ty, cond),
                    true_value: Operand::constant(ty, true_value),
                    false_value: Operand::constant(ty, false_value),
                })
            }
            CST_CE_CMP => {
                if record.operands.len() < 4 {
                    return Err(Error::bitcode("invalid cmp constant expression record"));
                }
                let operand_ty = self.type_at(record.operands.at(0)?)?;
                let is_float = match self.module.types.get(operand_ty) {
                    Type::Float(_) => true,
                    Type::Vector { elem, .. } => {
                        matches!(self.module.types.get(*elem), Type::Float(_))
                    }
                    _ => false,
                };
                let lhs =
                    self.resolve_const_in(record.operands.at(1)? as u32, locals, local_base)?;
                let rhs =
                    self.resolve_const_in(record.operands.at(2)? as u32, locals, local_base)?;
                let pred = record.operands.at(3)? as u32;
                let pred = if is_float {
                    pred
                } else {
                    pred.saturating_sub(32)
                };
                ConstKind::Expr(ConstExpr::Cmp {
                    pred,
                    is_float,
                    lhs: Operand::constant(operand_ty, lhs),
                    rhs: Operand::constant(operand_ty, rhs),
                })
            }
            CST_CE_CAST => {
                if record.operands.len() < 3 {
                    return Err(Error::bitcode("invalid cast constant expression record"));
                }
                let op = decode_cast_op(record.operands.at(0)?)
                    .ok_or_else(|| Error::bitcode("unknown cast constant expression opcode"))?;
                let operand_ty = self.type_at(record.operands.at(1)?)?;
                let value =
                    self.resolve_const_in(record.operands.at(2)? as u32, locals, local_base)?;
                if op == CastOp::BitCast
                    && let Some(kind) = self.fold_bitcast(ty, operand_ty, value)
                {
                    return Ok((kind, None));
                }
                ConstKind::Expr(ConstExpr::Cast {
                    op,
                    value: Operand::constant(operand_ty, value),
                })
            }
            CST_CE_EXTRACTELT => {
                if record.operands.len() < 3 {
                    return Err(Error::bitcode("invalid extractelement constant expression"));
                }
                let vector_ty = self.type_at(record.operands.at(0)?)?;
                let vector =
                    self.resolve_const_in(record.operands.at(1)? as u32, locals, local_base)?;
                let (index_ty, index) = if record.operands.len() >= 4 {
                    let index_ty = self.type_at(record.operands.at(2)?)?;
                    let index =
                        self.resolve_const_in(record.operands.at(3)? as u32, locals, local_base)?;
                    (index_ty, index)
                } else {
                    let index =
                        self.resolve_const_in(record.operands.at(2)? as u32, locals, local_base)?;
                    (self.module.constant(index).ty, index)
                };
                ConstKind::Expr(ConstExpr::ExtractElement {
                    vector: Operand::constant(vector_ty, vector),
                    index: Operand::constant(index_ty, index),
                })
            }
            CST_CE_INSERTELT => {
                let operand_at = |reader: &mut Self, index: usize| -> Result<Operand> {
                    let id = reader.resolve_const_in(
                        record.operands.at(index)? as u32,
                        locals,
                        local_base,
                    )?;
                    Ok(Operand::constant(reader.module.constant(id).ty, id))
                };
                let (vector, value, index) = if record.operands.len() >= 4 {
                    let index_ty = self.type_at(record.operands.at(2)?)?;
                    let index =
                        self.resolve_const_in(record.operands.at(3)? as u32, locals, local_base)?;
                    (
                        operand_at(self, 0)?,
                        operand_at(self, 1)?,
                        Operand::constant(index_ty, index),
                    )
                } else if record.operands.len() >= 3 {
                    (
                        operand_at(self, 0)?,
                        operand_at(self, 1)?,
                        operand_at(self, 2)?,
                    )
                } else {
                    return Err(Error::bitcode("invalid insertelement constant expression"));
                };
                ConstKind::Expr(ConstExpr::InsertElement {
                    vector,
                    value,
                    index,
                })
            }
            CST_CE_SHUFFLEVEC => {
                if record.operands.len() < 3 {
                    return Err(Error::bitcode("invalid shufflevector constant expression"));
                }
                let mut values = Vec::new();
                for operand in record.operands.iter().take(3) {
                    let id = self.resolve_const_in(*operand as u32, locals, local_base)?;
                    values.push(Operand::constant(self.module.constant(id).ty, id));
                }
                ConstKind::Expr(ConstExpr::ShuffleVector {
                    lhs: values[0],
                    rhs: values[1],
                    mask: values[2],
                })
            }
            CST_CE_SHUFVEC_EX => {
                if record.operands.len() < 4 {
                    return Err(Error::bitcode("invalid shufflevector constant expression"));
                }
                let input_ty = self.type_at(record.operands.at(0)?)?;
                let lhs =
                    self.resolve_const_in(record.operands.at(1)? as u32, locals, local_base)?;
                let rhs =
                    self.resolve_const_in(record.operands.at(2)? as u32, locals, local_base)?;
                let mask =
                    self.resolve_const_in(record.operands.at(3)? as u32, locals, local_base)?;
                ConstKind::Expr(ConstExpr::ShuffleVector {
                    lhs: Operand::constant(input_ty, lhs),
                    rhs: Operand::constant(input_ty, rhs),
                    mask: Operand::constant(self.module.constant(mask).ty, mask),
                })
            }
            CST_PTRAUTH | CST_PTRAUTH2 => {
                let mut operands = Vec::new();
                for operand in &record.operands {
                    let id = self.resolve_const_in(*operand as u32, locals, local_base)?;
                    operands.push(Operand::constant(self.module.constant(id).ty, id));
                }
                ConstKind::Expr(ConstExpr::Ptrauth { operands })
            }
            CST_CE_GEP_WITH_INRANGE => {
                if record.operands.len() < 5 {
                    return Err(Error::bitcode(
                        "invalid getelementptr inrange constant expression record",
                    ));
                }
                let source_ty = self.type_at(record.operands.at(0)?)?;
                let flags = record.operands.at(1)?;
                let bit_width = record.operands.at(2)?;
                let (inrange, mut index) = if bit_width <= 64 {
                    (
                        Some((
                            i128::from(decode_signed(record.operands.at(3)?)),
                            i128::from(decode_signed(record.operands.at(4)?)),
                        )),
                        5,
                    )
                } else {
                    (None, 5 + 2 * ((bit_width as usize).div_ceil(64)))
                };
                let mut operands = Vec::new();
                while index + 1 < record.operands.len() {
                    let operand_ty = self.type_at(record.operands.at(index)?)?;
                    let value = self.resolve_const_in(
                        record.operands.at(index + 1)? as u32,
                        locals,
                        local_base,
                    )?;
                    operands.push(GepIndex {
                        ty: operand_ty,
                        value: Operand::constant(operand_ty, value),
                    });
                    index += 2;
                }
                self.module
                    .normalize_gep_indices(source_ty, ty, &mut operands);
                let mut operands = operands.into_iter();
                let ptr = operands
                    .next()
                    .ok_or_else(|| Error::bitcode("getelementptr constant has no pointer"))?;
                ConstKind::Expr(ConstExpr::Gep(Box::new(GepExpr {
                    flags: flags as u32,
                    inrange,
                    source_ty,
                    ptr: ptr.value,
                    indices: operands.collect(),
                })))
            }
            CST_CE_GEP_OLD | CST_CE_INBOUNDS_GEP | CST_CE_GEP_WITH_INRANGE_OLD => {
                let (source_ty, flags, mut index) = if code == CST_CE_GEP_WITH_INRANGE_OLD {
                    if record.operands.len() < 3 {
                        return Err(Error::bitcode("invalid old inrange getelementptr record"));
                    }
                    (
                        self.type_at(record.operands.at(0)?)?,
                        record.operands.at(1)? & 1,
                        2,
                    )
                } else if record.operands.len() % 2 == 1 {
                    (
                        self.type_at(record.operands.at(0)?)?,
                        u64::from(code == CST_CE_INBOUNDS_GEP),
                        1,
                    )
                } else {
                    let base_slot = record.operands.at(0)?;
                    self.type_at(base_slot)?;
                    let source_ty = self
                        .slot_pointee(base_slot)
                        .ok_or_else(|| Error::bitcode("old getelementptr without a source type"))?;
                    (source_ty, u64::from(code == CST_CE_INBOUNDS_GEP), 0)
                };
                if record.operands.len() < index + 2
                    || !(record.operands.len() - index).is_multiple_of(2)
                {
                    return Err(Error::bitcode(
                        "invalid getelementptr constant expression record",
                    ));
                }
                let result_ty = self.module.types.get(ty);
                if !matches!(result_ty, Type::Pointer(_)) {
                    return Err(Error::bitcode(
                        "getelementptr constant expression result is not a pointer",
                    ));
                }
                let mut operands = Vec::new();
                while index < record.operands.len() {
                    let operand_ty = self.type_at(record.operands.at(index)?)?;
                    let value = self.resolve_const_in(
                        record.operands.at(index + 1)? as u32,
                        locals,
                        local_base,
                    )?;
                    operands.push(GepIndex {
                        ty: operand_ty,
                        value: Operand::constant(operand_ty, value),
                    });
                    index += 2;
                }
                self.module
                    .normalize_gep_indices(source_ty, ty, &mut operands);
                let mut operands = operands.into_iter();
                let ptr = operands
                    .next()
                    .ok_or_else(|| Error::bitcode("getelementptr constant has no pointer"))?;
                ConstKind::Expr(ConstExpr::Gep(Box::new(GepExpr {
                    flags: flags as u32,
                    inrange: None,
                    source_ty,
                    ptr: ptr.value,
                    indices: operands.collect(),
                })))
            }
            CST_CE_GEP => {
                if record.operands.len() < 4 || !record.operands.len().is_multiple_of(2) {
                    return Err(Error::bitcode(
                        "invalid getelementptr constant expression record",
                    ));
                }
                let source_ty = self.type_at(record.operands.at(0)?)?;
                let flags = record.operands.at(1)?;
                if flags & !0b111 != 0 {
                    return Err(Error::bitcode(format!(
                        "unsupported getelementptr constant expression flags {flags}"
                    )));
                }
                let result_ty = self.module.types.get(ty);
                let is_pointer = matches!(result_ty, Type::Pointer(_))
                    || matches!(
                        result_ty,
                        Type::Vector { elem, .. }
                            if matches!(self.module.types.get(*elem), Type::Pointer(_))
                    );
                if !is_pointer {
                    return Err(Error::bitcode(
                        "getelementptr constant expression result is not a pointer",
                    ));
                }
                let mut operands = Vec::new();
                let mut index = 2;
                while index < record.operands.len() {
                    let operand_ty = self.type_at(record.operands.at(index)?)?;
                    let value = self.resolve_const_in(
                        record.operands.at(index + 1)? as u32,
                        locals,
                        local_base,
                    )?;
                    operands.push(GepIndex {
                        ty: operand_ty,
                        value: Operand::constant(operand_ty, value),
                    });
                    index += 2;
                }
                self.module
                    .normalize_gep_indices(source_ty, ty, &mut operands);
                let mut operands = operands.into_iter();
                let ptr = operands
                    .next()
                    .ok_or_else(|| Error::bitcode("getelementptr constant has no pointer"))?;
                ConstKind::Expr(ConstExpr::Gep(Box::new(GepExpr {
                    flags: flags as u32,
                    inrange: None,
                    source_ty,
                    ptr: ptr.value,
                    indices: operands.collect(),
                })))
            }
            CST_STRING | CST_CSTRING => {
                let mut bytes: Vec<u8> = record.operands.iter().map(|b| *b as u8).collect();
                if code == CST_CSTRING {
                    bytes.push(0);
                }
                ConstKind::String(bytes)
            }
            CST_AGGREGATE => {
                let mut elements = Vec::new();
                for operand in &record.operands {
                    elements.push(self.resolve_const_in(*operand as u32, locals, local_base)?);
                }
                ConstKind::Aggregate(elements)
            }
            CST_DATA => {
                let mut elements = Vec::new();
                let elem_ty = match self.module.types.get(ty) {
                    Type::Array { elem, .. } => *elem,
                    Type::Vector { elem, .. } => *elem,
                    _ => return Err(Error::bitcode("data constant without an aggregate type")),
                };
                let is_float = matches!(self.module.types.get(elem_ty), Type::Float(_));
                for operand in &record.operands {
                    let kind = if is_float {
                        ConstKind::Float(*operand)
                    } else {
                        ConstKind::Int(*operand as u128)
                    };
                    let constant = Constant::new(elem_ty, kind);
                    elements.push(self.module.add_constant(constant));
                }
                ConstKind::Aggregate(elements)
            }
            other => return Err(Error::bitcode(format!("unsupported constant code {other}"))),
        };
        Ok((kind, pending))
    }

    fn note_block_address(&mut self, id: ConstId, function: u32, block: u32) {
        self.pending_block_addresses.push((id, function, block));
        self.block_address_targets.insert(id, (function, block));
    }

    fn resolve_block_addresses(&mut self) -> Result<()> {
        self.block_address_targets = FastHashMap::default();
        let pending = core::mem::take(&mut self.pending_block_addresses);
        for (constant, function_value, block_index) in pending {
            let function = match self.values.get(function_value as usize).copied() {
                Some(ValueRef::Function(function)) => function,
                _ => {
                    return Err(Error::bitcode(
                        "blockaddress function is not a function value",
                    ));
                }
            };
            let block = {
                let function_ref = self
                    .module
                    .functions
                    .try_get(function)
                    .ok_or_else(|| Error::bitcode("blockaddress function is undefined"))?;
                function_ref
                    .block_at(block_index as usize)
                    .ok_or_else(|| Error::bitcode("blockaddress block index is out of range"))?
            };
            self.module.constants[constant].kind = ConstKind::BlockAddress { function, block };
        }
        Ok(())
    }

    fn resolve_personalities(&mut self) -> Result<()> {
        let pending = core::mem::take(&mut self.pending_personalities);
        for (function, value) in pending {
            let personality = self.resolve_module_operand(value)?;
            self.module.functions[function].set_personality(Some(personality));
        }
        let pending = core::mem::take(&mut self.pending_prefixes);
        for (function, value) in pending {
            let prefix = self.resolve_module_operand(value)?;
            self.module.functions[function].set_prefix(Some(prefix));
        }
        let pending = core::mem::take(&mut self.pending_prologues);
        for (function, value) in pending {
            let prologue = self.resolve_module_operand(value)?;
            self.module.functions[function].set_prologue(Some(prologue));
        }
        Ok(())
    }

    fn resolve_module_operand(&mut self, value: u32) -> Result<Operand> {
        match self.values.get(value as usize).copied() {
            Some(ValueRef::Function(id)) => {
                let ty = self
                    .module
                    .types
                    .pointer_in(self.module.functions[id].addrspace);
                Ok(Operand::function(ty, id))
            }
            Some(ValueRef::Global(id)) => {
                let ty = self
                    .module
                    .types
                    .pointer_in(self.module.globals[id].addrspace);
                Ok(Operand::global(ty, id))
            }
            Some(ValueRef::Constant(id)) => {
                let ty = self.module.constant(id).ty;
                Ok(Operand::constant(ty, id))
            }
            None => Err(Error::bitcode(format!("unknown module value {value}"))),
        }
    }

    fn resolve_globals(&mut self) -> Result<()> {
        let pending = core::mem::take(&mut self.pending_globals);
        for (global, value) in pending {
            let init = self.resolve_const(value)?;
            self.module.globals.get_mut(global).init = Some(init);
        }
        Ok(())
    }

    fn resolve_const_in(
        &mut self,
        value: u32,
        locals: Option<&[ConstId]>,
        local_base: u32,
    ) -> Result<ConstId> {
        if let Some(locals) = locals
            && value >= local_base
        {
            let index = (value - local_base) as usize;
            return locals
                .get(index)
                .copied()
                .ok_or_else(|| Error::bitcode(format!("unknown local constant value {value}")));
        }
        self.resolve_const(value)
    }

    fn resolve_const(&mut self, value: u32) -> Result<ConstId> {
        match self.values.get(value as usize).copied() {
            Some(ValueRef::Constant(id)) => Ok(id),
            Some(ValueRef::Global(id)) => {
                let ty = self
                    .module
                    .types
                    .pointer_in(self.module.globals[id].addrspace);
                Ok(self
                    .module
                    .add_constant(Constant::new(ty, ConstKind::Global(id))))
            }
            Some(ValueRef::Function(id)) => {
                let ty = self
                    .module
                    .types
                    .pointer_in(self.module.functions[id].addrspace);
                Ok(self
                    .module
                    .add_constant(Constant::new(ty, ConstKind::Function(id))))
            }
            None => Err(Error::bitcode(format!(
                "unknown constant value {value} (module values {})",
                self.values.len()
            ))),
        }
    }

    fn unnamed_name(&mut self) -> String {
        let slot = self.next_unnamed;
        self.next_unnamed += 1;
        format!("\0unnamed{slot}")
    }

    fn name_from(&self, offset: u64, size: u64) -> Result<String> {
        let start =
            usize::try_from(offset).map_err(|_| Error::bitcode("string table offset overflow"))?;
        let size =
            usize::try_from(size).map_err(|_| Error::bitcode("string table size overflow"))?;
        let end = start
            .checked_add(size)
            .ok_or_else(|| Error::bitcode("string table range overflow"))?;
        if end > self.strtab.len() {
            return Ok(String::new());
        }
        String::from_utf8(self.strtab[start..end].to_vec())
            .map_err(|_| Error::bitcode("bitcode name is not valid UTF-8"))
    }

    /// The section a global or function record names: none for zero, and
    /// an error past the section table, as in C++.
    fn section_at(&self, index: u64) -> Result<Option<Arc<str>>> {
        if index == 0 {
            return Ok(None);
        }
        self.sections
            .get((index - 1) as usize)
            .cloned()
            .map(Some)
            .ok_or_else(|| Error::bitcode("Invalid ID"))
    }

    fn partition_at(&self, offset: u64, size: u64) -> Result<Option<Arc<str>>> {
        if offset == 0 && size == 0 {
            return Ok(None);
        }
        let start =
            usize::try_from(offset).map_err(|_| Error::bitcode("string table offset overflow"))?;
        let size =
            usize::try_from(size).map_err(|_| Error::bitcode("string table size overflow"))?;
        let end = start
            .checked_add(size)
            .ok_or_else(|| Error::bitcode("string table range overflow"))?;
        if end > self.strtab.len() {
            return Err(Error::bitcode(
                "partition name is out of bounds in the string table",
            ));
        }
        if start == end {
            return Ok(None);
        }
        Ok(Some(Arc::from(
            decode_name_bytes(&self.strtab[start..end]).as_str(),
        )))
    }

    /// The GC a function record names: none for zero, and an error past the
    /// GC name table, as in C++.
    fn gc_at(&self, index: u64) -> Result<Option<String>> {
        if index == 0 {
            return Ok(None);
        }
        self.gc_names
            .get((index - 1) as usize)
            .cloned()
            .map(Some)
            .ok_or_else(|| Error::bitcode("Invalid ID"))
    }

    fn upgrade_global_ctors_dtors(&mut self) {
        let ids: Vec<GlobalId> = self.module.globals.iter().map(|(id, _)| id).collect();
        for id in ids {
            let name = self.module.name(self.module.globals[id].name).to_string();
            if name != "llvm.global_ctors" && name != "llvm.global_dtors" {
                continue;
            }
            let old_ty = self.module.globals[id].ty;
            let (elem, len) = match self.module.types.get(old_ty) {
                llvm_rust_ir::Type::Array { elem, len } => (*elem, *len),
                _ => {
                    let i32_ty = self.module.types.int(32);
                    let ptr_ty = self.module.types.pointer_in(0);
                    let new_struct = self.module.types.intern(llvm_rust_ir::Type::Struct {
                        fields: vec![i32_ty, ptr_ty, ptr_ty],
                        packed: false,
                        name: None,
                    });
                    let new_array = self.module.types.array(new_struct, 0);
                    self.module.globals[id].ty = new_array;
                    self.module.globals[id].linkage = Linkage::Appending;
                    self.module.globals[id].init = Some(self.module.const_zero(new_array));
                    continue;
                }
            };
            let Some((fields, packed)) = self.module.types.struct_body(elem) else {
                continue;
            };
            if fields.len() != 2 {
                continue;
            }
            let i32_ty = self.module.types.int(32);
            let ptr_ty = self.module.types.pointer_in(0);
            let new_struct = self.module.types.intern(llvm_rust_ir::Type::Struct {
                fields: vec![i32_ty, ptr_ty, ptr_ty],
                packed,
                name: None,
            });
            let new_array = self.module.types.array(new_struct, len);
            let Some(init) = self.module.globals[id].init else {
                self.module.globals[id].ty = new_array;
                continue;
            };
            let new_init = match &self.module.constant(init).kind {
                ConstKind::Aggregate(elems) => {
                    let elems = elems.clone();
                    let mut updated = Vec::with_capacity(elems.len());
                    for elem in elems {
                        match &self.module.constant(elem).kind {
                            ConstKind::Aggregate(fields) => {
                                let mut fields = fields.clone();
                                fields.push(self.module.const_null(ptr_ty));
                                updated.push(self.module.const_aggregate(new_struct, fields));
                            }
                            _ => updated.push(elem),
                        }
                    }
                    Some(self.module.const_aggregate(new_array, updated))
                }
                ConstKind::ZeroInitializer => Some(self.module.const_zero(new_array)),
                _ => None,
            };
            self.module.globals[id].ty = new_array;
            if new_init.is_some() {
                self.module.globals[id].init = new_init;
            }
        }
    }

    fn read_body(&mut self, block: &Block) -> Result<()> {
        let id = *self
            .defined_functions
            .get(self.body_index())
            .ok_or_else(|| Error::bitcode("function body without a declaration"))?;
        self.next_body += 1;
        // BitcodeReader::parseFunctionBody checks this before and after the
        // body; lazy loading crashes on these instead (D-0006).
        if self.has_metadata_forward_refs() {
            return Err(Error::bitcode(
                "Invalid function metadata: incoming forward references",
            ));
        }
        let metadata_base = self.next_metadata_id;
        let base = self.values.len() as u32;
        let param_count = self.module.functions[id].param_count() as u32;
        let mut value_limit = base
            .checked_add(param_count)
            .and_then(|value| value.checked_add(1))
            .ok_or_else(|| Error::bitcode("too many function values"))?;
        // Records that may hold an instruction, which bound the number of
        // blocks (D-0003), and the instructions themselves with the size of
        // each block, which only size the reserves below.
        let mut record_count = 0usize;
        let mut inst_count = 0usize;
        let mut block_sizes: Vec<usize> = Vec::new();
        let mut block_size = 0usize;
        for item in &block.items {
            value_limit = value_limit
                .checked_add(1)
                .ok_or_else(|| Error::bitcode("too many function values"))?;
            match item {
                Item::Record(record) => {
                    if record.code != FUNC_DECLAREBLOCKS && record.code != FUNC_BLOCKADDR_USERS {
                        record_count += 1;
                    }
                    if !matches!(
                        record.code,
                        FUNC_DECLAREBLOCKS
                            | FUNC_BLOCKADDR_USERS
                            | FUNC_DEBUG_LOC
                            | FUNC_DEBUG_LOC_AGAIN
                            | FUNC_INST_OPERAND_BUNDLE
                            | FUNC_DEBUG_RECORD_VALUE
                            | FUNC_DEBUG_RECORD_DECLARE
                            | FUNC_DEBUG_RECORD_ASSIGN
                            | FUNC_DEBUG_RECORD_VALUE_SIMPLE
                            | FUNC_DEBUG_RECORD_LABEL
                            | FUNC_DEBUG_RECORD_DECLARE_VALUE
                    ) {
                        inst_count += 1;
                        block_size += 1;
                        if matches!(
                            record.code,
                            FUNC_INST_RET
                                | FUNC_INST_BR
                                | FUNC_INST_SWITCH
                                | FUNC_INST_INDIRECTBR
                                | FUNC_INST_INVOKE
                                | FUNC_INST_RESUME
                                | FUNC_INST_UNREACHABLE
                                | FUNC_INST_CLEANUPRET
                                | FUNC_INST_CATCHRET
                                | FUNC_INST_CATCHSWITCH
                                | FUNC_INST_CALLBR
                        ) {
                            block_sizes.push(block_size);
                            block_size = 0;
                        }
                    }
                }
                Item::Block(child) => {
                    value_limit = value_limit
                        .checked_add(child.items.len() as u32)
                        .ok_or_else(|| Error::bitcode("too many function values"))?;
                }
            }
        }
        let mut locals = std::mem::take(&mut self.locals_scratch);
        locals.clear();
        locals.reserve((value_limit - base) as usize);
        locals.extend((0..param_count).map(LocalRef::Local));
        let mut blocks = std::mem::take(&mut self.blocks_scratch);
        blocks.clear();
        let mut state = FuncState {
            id,
            base,
            next_value: base + param_count,
            value_limit,
            locals,
            blocks,
            current_block: 0,
            deferred_phis: Vec::new(),
            pending_bundles: Vec::new(),
            last_debug_loc: None,
            type_ids: FastHashMap::default(),
            result_type_id: NO_TYPE_ID,
        };
        if self.old_type_ids.enabled {
            // `parseFunctionBody`: each argument's type ID is its parameter's
            // in the function type.
            let fn_type_id = self
                .old_type_ids
                .functions
                .get(&id)
                .copied()
                .unwrap_or(NO_TYPE_ID);
            for param in 0..param_count {
                let type_id = self.contained_type_id(fn_type_id, param as usize + 1);
                state.type_ids.insert(base + param, type_id);
            }
        }
        self.module.functions[id].reserve_insts(inst_count);
        let mut saw_declare_blocks = false;
        for item in &block.items {
            match item {
                Item::Record(record) => {
                    if record.code == FUNC_BLOCKADDR_USERS {
                        continue;
                    }
                    if record.code == FUNC_DECLAREBLOCKS {
                        saw_declare_blocks = true;
                        // C++ rejects a missing or zero count. Every block needs
                        // a terminator, so a count above the number of records
                        // leaves a block empty: C++ prints IR that does not parse,
                        // or exhausts memory on a large count. Divergence D-0003.
                        let count = match record.operands.first() {
                            Some(&count) if count != 0 && count <= record_count as u64 => {
                                count as usize
                            }
                            _ => return Err(Error::bitcode("Invalid declareblocks record")),
                        };
                        let function = &mut self.module.functions[id];
                        function.is_declaration = false;
                        for index in 0..count {
                            let block = match block_sizes.get(index) {
                                Some(&size) => function.add_block_with_capacity(None, size),
                                None => function.add_block(None),
                            };
                            state.blocks.push(block);
                        }
                        function.set_entry(state.blocks.first().copied());
                        continue;
                    }
                    self.read_instruction(record, &mut state)?;
                }
                Item::Block(child) => match child.id {
                    CONSTANTS_BLOCK => {
                        let local_base = state.next_value;
                        let ids = self.read_function_constants(child, local_base)?;
                        if self.old_type_ids.enabled {
                            note_constant_type_ids(child, local_base, &mut state.type_ids);
                        }
                        state.next_value = state
                            .next_value
                            .checked_add(ids.len() as u32)
                            .ok_or_else(|| Error::bitcode("too many function values"))?;
                        state.locals.extend(ids.into_iter().map(LocalRef::Constant));
                    }
                    VALUE_SYMTAB_BLOCK => self.read_vst(child, &mut state)?,
                    // LLVM 22 may nest the metadata block in a function block.
                    METADATA_BLOCK => self.read_metadata_block(child, Some(&mut state))?,
                    METADATA_ATTACHMENT_BLOCK => {
                        self.read_metadata_attachments(child, &mut state)?;
                    }
                    USELIST_BLOCK => self.read_use_lists(child, Some(&mut state))?,
                    _ => {}
                },
            }
        }
        let deferred = std::mem::take(&mut state.deferred_phis);
        for (inst, record, value_id, ty) in deferred {
            let (kind, result_ty) = self.decode_instruction(&record, value_id, &mut state)?;
            if result_ty != Some(ty) {
                return Err(Error::bitcode("phi result type mismatch"));
            }
            self.module.functions[id].insts[inst].kind = kind;
        }
        // BitcodeReader::parseFunctionBody: a forward reference that no
        // instruction defined is still a placeholder.
        let function = &self.module.functions[id];
        if state.locals.iter().any(|local| {
            matches!(local, LocalRef::Local(local)
                if !function.local(*local).is_param() && function.local(*local).def().is_none())
        }) {
            return Err(Error::bitcode("Never resolved value found in function"));
        }
        if self.has_metadata_forward_refs() {
            return Err(Error::bitcode(
                "Invalid function metadata: outgoing forward refs",
            ));
        }
        if saw_declare_blocks {
            self.assign_unnamed_slots(state.id)?;
        }
        self.reset_function_metadata(metadata_base);
        self.locals_scratch = state.locals;
        self.blocks_scratch = state.blocks;
        Ok(())
    }

    fn reset_function_metadata(&mut self, metadata_base: u64) {
        // Function metadata IDs are private to this body. Keep the module
        // prefix, but discard the local suffix before the next function.
        self.next_metadata_id = metadata_base;
        if let Ok(len) = usize::try_from(metadata_base)
            && self.metadata_ids.len() > len
        {
            self.metadata_ids.truncate(len);
        }
    }

    fn slot_symbol(&mut self, slot: u32, block: bool) -> Symbol {
        let cache = if block {
            &mut self.block_slot_symbols
        } else {
            &mut self.slot_symbols
        };
        let index = slot as usize;
        if cache.len() <= index {
            cache.resize(index + 1, None);
        }
        if let Some(symbol) = cache[index] {
            return symbol;
        }
        let name = format!("{}{slot}", llvm_rust_ir::LOCAL_SLOT_PREFIX);
        let symbol = self.module.intern(&name);
        cache[index] = Some(symbol);
        symbol
    }

    /// Numbers unnamed parameters, blocks, and results in IR order, matching
    /// LLVM's `SlotTracker`. VST entries only carry explicit names.
    fn assign_unnamed_slots(&mut self, id: FuncId) -> Result<()> {
        let function = &self.module.functions[id];
        if (0..function.param_count()).all(|param| function.local_name(param as u32).is_some())
            && (0..function.locals.len()).all(|local| function.local_name(local as u32).is_some())
            && function
                .blocks_in_order()
                .all(|(_, block)| block.name().is_some())
        {
            return Ok(());
        }
        let mut slot = 0u32;
        let param_count = self.module.functions[id].param_count();
        for index in 0..param_count {
            if self.module.functions[id].local_name(index as u32).is_none() {
                let symbol = self.slot_symbol(slot, false);
                let function = &mut self.module.functions[id];
                function.set_local_name(index as u32, Some(symbol));
                function.set_local_name_is_slot(index as u32, true);
                slot = slot
                    .checked_add(1)
                    .ok_or_else(|| Error::bitcode("too many unnamed values"))?;
            }
        }
        let blocks: Vec<BlockId> = self.module.functions[id]
            .blocks_in_order()
            .map(|(block_id, _)| block_id)
            .collect();
        for block_id in blocks {
            let block_name = self.module.functions[id].blocks[block_id].name();
            if block_name.is_none() {
                let symbol = self.slot_symbol(slot, true);
                let function = &mut self.module.functions[id];
                function.set_block_name(block_id, symbol);
                function.blocks[block_id].set_name_is_slot(true);
                slot = slot
                    .checked_add(1)
                    .ok_or_else(|| Error::bitcode("too many unnamed values"))?;
            }
            let inst_count = self.module.functions[id].blocks[block_id].insts.len();
            for index in 0..inst_count {
                let inst_id = self.module.functions[id].blocks[block_id].insts[index];
                let Some(local) = self.module.functions[id].inst_result(inst_id) else {
                    continue;
                };
                if self.module.functions[id].local_name(local).is_none() {
                    let symbol = self.slot_symbol(slot, false);
                    self.module.functions[id].set_local_name(local, Some(symbol));
                    self.module.functions[id].set_local_name_is_slot(local, true);
                    slot = slot
                        .checked_add(1)
                        .ok_or_else(|| Error::bitcode("too many unnamed values"))?;
                }
            }
        }
        Ok(())
    }

    fn body_index(&self) -> usize {
        self.next_body
    }

    fn intern_value_name(&mut self, bytes: &[u64]) -> Result<Symbol> {
        let short = short_value_name_key(bytes);
        if let Some(key) = short {
            let slot = name_cache_index(key);
            if let Some((cached, symbol)) = self.value_name_cache[slot]
                && cached == key
            {
                return Ok(symbol);
            }
        }
        let long = short.is_none().then(|| long_value_name_hash(bytes));
        if let Some(hash) = long {
            let slot = long_name_cache_index(hash);
            if let Some((cached, symbol)) = self.long_value_name_cache[slot]
                && cached == hash
                && self.value_name_matches(symbol, bytes)
            {
                return Ok(symbol);
            }
        }
        const STACK_NAME: usize = 64;
        let symbol = if bytes.len() <= STACK_NAME {
            let mut buf = [0u8; STACK_NAME];
            for (out, value) in buf.iter_mut().zip(bytes) {
                *out = *value as u8;
            }
            let name = core::str::from_utf8(&buf[..bytes.len()])
                .map_err(|_| Error::bitcode("value name is not valid UTF-8"))?;
            self.module.intern(name)
        } else {
            let name = bytes_to_utf8(bytes)
                .ok_or_else(|| Error::bitcode("value name is not valid UTF-8"))?;
            self.module.intern(&name)
        };
        if let Some(key) = short {
            self.value_name_cache[name_cache_index(key)] = Some((key, symbol));
        } else if let Some(hash) = long {
            self.long_value_name_cache[long_name_cache_index(hash)] = Some((hash, symbol));
        }
        Ok(symbol)
    }

    fn value_name_matches(&self, symbol: Symbol, bytes: &[u64]) -> bool {
        let name = self.module.name(symbol).as_bytes();
        name.len() == bytes.len()
            && name
                .iter()
                .zip(bytes)
                .all(|(&name, &value)| name == value as u8)
    }

    /// `BitcodeReader::upgradeGUIDs` and `attachUpgradedGUIDMetadata`:
    /// bitcode without a GUID list predates GUID assignment, so every global
    /// variable and function definition gets a `!guid` attachment with the
    /// GUID of its original name and linkage. Names exist only with a string
    /// table (version 2) or a module value symbol table.
    fn upgrade_legacy_guids(&mut self) {
        if self.saw_guid_list || !(self.module_version >= 2 || self.saw_module_vst) {
            return;
        }
        let i64_ty = self.module.types.int(64);
        let mut nodes: FastHashMap<u64, MetadataId> = FastHashMap::default();
        let mut guid_node = |module: &mut Module, guid: u64| {
            *nodes.entry(guid).or_insert_with(|| {
                let value = module.const_int(i64_ty, u128::from(guid));
                let operand = module.add_metadata_value(i64_ty, value);
                module.add_metadata(Metadata::Node {
                    distinct: false,
                    operands: vec![MetadataOperand::Inline(operand)],
                })
            })
        };
        let source = self.module.source_filename.clone();
        let global_ids: Vec<GlobalId> = self.module.ordered_globals().into_iter().collect();
        for id in global_ids {
            let global = &self.module.globals[id];
            if global.kind != GlobalKind::Variable
                || global.init.is_none()
                || global.metadata().iter().any(|a| a.kind == "guid")
            {
                continue;
            }
            let name = if self.module.is_unnamed_global(id) {
                ""
            } else {
                self.module.name(global.name)
            };
            let guid = global_guid(name, global.linkage, source.as_deref());
            let node = guid_node(&mut self.module, guid);
            let existing = self.module.globals[id].metadata();
            let mut attachments = Vec::with_capacity(existing.len() + 1);
            attachments.extend_from_slice(existing);
            attachments.push(MetadataAttachment {
                kind: "guid".to_string(),
                node,
            });
            attachments.sort_by_key(|attachment| metadata_kind_rank(&attachment.kind));
            self.module.globals[id].set_metadata(attachments);
        }
        let function_ids: Vec<FuncId> = self.module.ordered_functions().into_iter().collect();
        for id in function_ids {
            let function = &self.module.functions[id];
            if function.is_declaration || function.metadata().iter().any(|a| a.kind == "guid") {
                continue;
            }
            let name = if self.module.is_unnamed_function(id) {
                ""
            } else {
                self.module.name(function.name)
            };
            let guid = global_guid(name, function.linkage, source.as_deref());
            let node = guid_node(&mut self.module, guid);
            let existing = self.module.functions[id].metadata();
            let mut attachments = Vec::with_capacity(existing.len() + 1);
            attachments.extend_from_slice(existing);
            attachments.push(MetadataAttachment {
                kind: "guid".to_string(),
                node,
            });
            attachments.sort_by_key(|attachment| metadata_kind_rank(&attachment.kind));
            self.module.functions[id].set_metadata(attachments);
        }
    }

    fn read_module_vst(&mut self, block: &Block) -> Result<()> {
        self.saw_module_vst = true;
        for record in block.records() {
            let name_start = match record.code {
                VST_ENTRY => 1,
                VST_FNENTRY => 2,
                _ => continue,
            };
            if record.operands.len() <= name_start {
                continue;
            }
            let value = record.operands.at(0)? as usize;
            let name = self.intern_value_name(record.operands.slice(name_start..)?)?;
            match self.values.get(value).copied() {
                Some(ValueRef::Global(id)) => self.module.rename_global(id, name),
                Some(ValueRef::Function(id)) => self.module.rename_function(id, name),
                // Setting the name of a constant does nothing.
                Some(ValueRef::Constant(_)) => {}
                None => return Err(Error::bitcode("Invalid record")),
            }
        }
        Ok(())
    }

    fn read_vst(&mut self, block: &Block, state: &mut FuncState) -> Result<()> {
        let mut entries = Vec::new();
        for record in block.records() {
            if record.code != VST_ENTRY {
                continue;
            }
            let value = record.operands.first().copied().unwrap_or(0) as u32;
            if value < state.base {
                continue;
            }
            let symbol = if record.operands.len() <= 1 {
                None
            } else {
                Some(self.intern_value_name(record.operands.slice(1..)?)?)
            };
            entries.push((value, symbol));
        }
        // A dropped instruction can leave two value numbers pointing at the
        // same local. The lower number is the surviving instruction, so apply
        // names in ascending order and let it win.
        entries.sort_by_key(|(value, _)| *value);
        for (value, symbol) in entries {
            let index = (value - state.base) as usize;
            if let Some(LocalRef::Local(local)) = state.locals.get(index).copied() {
                let function = &mut self.module.functions[state.id];
                if function.local_name(local).is_none() || function.local_name_is_slot(local) {
                    function.set_local_name(local, symbol);
                    function.set_local_name_is_slot(local, symbol.is_none());
                }
            }
        }
        for record in block.records() {
            if record.code == VST_BBENTRY {
                let index = record.operands.first().copied().unwrap_or(0) as usize;
                if let Some(block) = state.blocks.get(index).copied() {
                    let symbol = if record.operands.len() <= 1 {
                        None
                    } else {
                        Some(self.intern_value_name(record.operands.slice(1..)?)?)
                    };
                    let function = &mut self.module.functions[state.id];
                    function.blocks[block].set_name(symbol);
                    function.blocks[block].set_name_is_slot(symbol.is_none());
                }
            }
        }
        Ok(())
    }

    /// Converts the serialized use-list ranks read from bitcode to the
    /// creation-order ranks the module stores.
    fn convert_use_list_orders(&mut self) {
        let mut orders = std::mem::take(&mut self.module.use_list_orders);
        let converted = self.module.use_list_indices_from_bitcode_all(&orders);
        for (order, indices) in orders.iter_mut().zip(converted) {
            if matches!(order.target, UseListTarget::Block(_)) {
                continue;
            }
            if let Some(indices) = indices {
                order.indices = indices;
            } else if matches!(
                order.target,
                UseListTarget::Function(_) | UseListTarget::Local(_) | UseListTarget::Const(_)
            ) {
                order.indices.reverse();
            }
        }
        self.module.use_list_orders = orders;
    }

    fn read_use_lists(&mut self, block: &Block, state: Option<&mut FuncState>) -> Result<()> {
        for record in block.records() {
            if !matches!(record.code, 1 | 2) || record.operands.len() < 3 {
                continue;
            }
            let (id, indices) = record.operands.split_last().expect("record has operands");
            let indices = indices
                .iter()
                .map(|index| {
                    u32::try_from(*index).map_err(|_| Error::bitcode("use-list index overflow"))
                })
                .collect::<Result<Vec<_>>>()?;
            let function = state.as_deref().map(|state| state.id);
            let target = if record.code == 2 {
                let state = state
                    .as_deref()
                    .ok_or_else(|| Error::bitcode("basic-block use-list outside a function"))?;
                let block = state
                    .blocks
                    .get(*id as usize)
                    .copied()
                    .ok_or_else(|| Error::bitcode("use-list block is out of range"))?;
                UseListTarget::Block(block)
            } else {
                let value =
                    u32::try_from(*id).map_err(|_| Error::bitcode("use-list value id overflow"))?;
                match state.as_deref() {
                    Some(state) => self.use_list_target(state, value)?,
                    None => match self.values.get(value as usize).copied() {
                        Some(ValueRef::Global(id)) => UseListTarget::Global(id),
                        Some(ValueRef::Function(id)) => UseListTarget::Function(id),
                        Some(ValueRef::Constant(id)) => UseListTarget::Const(id),
                        None => continue,
                    },
                }
            };
            self.module.use_list_orders.push(UseListOrder {
                function,
                target,
                indices,
            });
        }
        Ok(())
    }

    fn use_list_target(&self, state: &FuncState, value: u32) -> Result<UseListTarget> {
        if let Some(value) = self.values.get(value as usize) {
            return Ok(match value {
                ValueRef::Global(id) => UseListTarget::Global(*id),
                ValueRef::Function(id) => UseListTarget::Function(*id),
                ValueRef::Constant(id) => UseListTarget::Const(*id),
            });
        }
        let index = value
            .checked_sub(state.base)
            .and_then(|index| usize::try_from(index).ok())
            .ok_or_else(|| Error::bitcode("use-list value is out of range"))?;
        match state.locals.get(index).copied() {
            Some(LocalRef::Local(id)) => Ok(UseListTarget::Local(id)),
            Some(LocalRef::Constant(id)) => Ok(UseListTarget::Const(id)),
            None => Err(Error::bitcode("use-list value is out of range")),
        }
    }

    fn resolve_value(&mut self, state: &mut FuncState, value: u32) -> Result<Operand> {
        if (value as usize) < self.values.len() {
            return Ok(match self.values[value as usize] {
                ValueRef::Global(id) => {
                    let ty = self
                        .module
                        .types
                        .pointer_in(self.module.globals[id].addrspace);
                    Operand::global(ty, id)
                }
                ValueRef::Function(id) => {
                    let ty = self
                        .module
                        .types
                        .pointer_in(self.module.functions[id].addrspace);
                    Operand::function(ty, id)
                }
                ValueRef::Constant(id) => {
                    let ty = self.module.constant(id).ty;
                    Operand::constant(ty, id)
                }
            });
        }
        if value < state.base || value >= state.value_limit {
            return Err(Error::bitcode(format!(
                "local value {value} is outside the function value range (base {}, limit {})",
                state.base, state.value_limit
            )));
        }
        let index = (value - state.base) as usize;
        if index >= state.locals.len() {
            let function = &mut self.module.functions[state.id];
            while state.locals.len() <= index {
                let local = function.reserve_local(None, INVALID_TYPE);
                state.locals.push(LocalRef::Local(local));
            }
        }
        let local = *state
            .locals
            .get(index)
            .ok_or_else(|| Error::bitcode(format!("unknown local value {value}")))?;
        Ok(match local {
            LocalRef::Local(id) => {
                let ty = self.module.functions[state.id].local_type(id);
                Operand::local(ty, id)
            }
            LocalRef::Constant(id) => {
                let ty = self.module.constant(id).ty;
                Operand::constant(ty, id)
            }
        })
    }

    fn decode_value(
        &mut self,
        record: &Record,
        index: usize,
        inst_id: u32,
        state: &mut FuncState,
    ) -> Result<(Operand, usize)> {
        let relative = *record.operands.get(index).ok_or_else(|| {
            Error::bitcode(format!(
                "missing instruction operand {index} in {:?}",
                record.operands
            ))
        })?;
        let value = inst_id.wrapping_sub(relative as u32);
        Ok((self.resolve_value(state, value)?, index + 1))
    }

    fn decode_parent_pad(
        &mut self,
        record: &Record,
        index: usize,
        inst_id: u32,
        state: &mut FuncState,
    ) -> Result<(Option<Operand>, usize)> {
        let token = self.module.types.intern(Type::Token);
        let (operand, next) = self.decode_value_as(record, index, inst_id, state, token)?;
        let is_none = match operand.kind() {
            OperandKind::Const(id) => {
                let constant = self.module.constant(id);
                matches!(self.module.types.get(constant.ty), Type::Token)
                    && constant.kind == ConstKind::Null
            }
            _ => false,
        };
        Ok((if is_none { None } else { Some(operand) }, next))
    }

    fn decode_value_as(
        &mut self,
        record: &Record,
        index: usize,
        inst_id: u32,
        state: &mut FuncState,
        expected: TypeId,
    ) -> Result<(Operand, usize)> {
        let (mut operand, next) = self.decode_value(record, index, inst_id, state)?;
        if operand.ty == INVALID_TYPE {
            operand.ty = expected;
            if let OperandKind::Local(id) = operand.kind() {
                self.module.functions[state.id].set_local_type(id, expected);
            }
        }
        Ok((operand, next))
    }

    fn fixed_param_is_metadata(&self, fn_ty: TypeId, index: usize) -> bool {
        let Type::Function { params, .. } = self.module.types.get(fn_ty) else {
            return false;
        };
        params
            .get(index)
            .is_some_and(|param| matches!(self.module.types.get(*param), Type::Metadata))
    }

    fn fixed_param_type(&self, fn_ty: TypeId, index: usize) -> Option<TypeId> {
        let Type::Function { params, .. } = self.module.types.get(fn_ty) else {
            return None;
        };
        params.get(index).copied()
    }

    fn decode_metadata_value(
        &mut self,
        record: &Record,
        index: usize,
        inst_id: u32,
    ) -> Result<(Operand, usize)> {
        let relative = *record
            .operands
            .get(index)
            .ok_or_else(|| Error::bitcode(format!("missing instruction operand {index}")))?;
        let metadata_id = inst_id.wrapping_sub(relative as u32);
        // Call operands use LLVM's zero-based metadata value IDs; metadata
        // block references are one-based.
        let id = self.metadata_slot(u64::from(metadata_id) + 1)?;
        let ty = self.module.types.intern(Type::Metadata);
        Ok((Operand::metadata(ty, id), index + 1))
    }

    /// The element type of the pointer `ptr` (value `ptr_value`), for an old
    /// record that takes its value type from the pointer.
    fn loaded_pointee(&self, ptr_value: u32, ptr: &Operand, state: &FuncState) -> Option<TypeId> {
        if self.old_type_ids.enabled {
            // The pointer's own type ID, never another pointer's that shares
            // its opaque type.
            return self.value_pointee(state, ptr_value);
        }
        // Without typed pointers only an alloca or a global has one.
        match ptr.kind() {
            OperandKind::Local(id) => {
                let function = &self.module.functions[state.id];
                match function
                    .local(id)
                    .def()
                    .map(|def| &function.insts[def].kind)
                {
                    Some(InstKind::Alloca { elem_ty, .. }) => Some(*elem_ty),
                    _ => None,
                }
            }
            OperandKind::Global(id) => Some(self.module.globals[id].ty),
            OperandKind::Function(id) => Some(self.module.functions[id].ty),
            OperandKind::Const(id) => match self.module.constant(id).kind {
                ConstKind::Global(global) => Some(self.module.globals[global].ty),
                ConstKind::Function(function) => Some(self.module.functions[function].ty),
                _ => None,
            },
            _ => None,
        }
    }

    fn decode_typed_value(
        &mut self,
        record: &Record,
        index: usize,
        inst_id: u32,
        state: &mut FuncState,
    ) -> Result<(Operand, usize)> {
        let relative = *record
            .operands
            .get(index)
            .ok_or_else(|| Error::bitcode(format!("missing instruction operand {index}")))?;
        let value = inst_id.wrapping_sub(relative as u32);
        let mut operand = self.resolve_value(state, value)?;
        let mut next = index + 1;
        // The writer emits an explicit type for self and forward references.
        // A self reference encodes as relative zero; a forward reference
        // wraps to a value larger than the current instruction id.
        if relative as u32 == 0 || relative as u32 > inst_id {
            let type_index = *record
                .operands
                .get(next)
                .ok_or_else(|| Error::bitcode("missing instruction operand type"))?;
            operand.ty = self.type_at(type_index)?;
            if let OperandKind::Local(id) = operand.kind() {
                self.module.functions[state.id].set_local_type(id, operand.ty);
            }
            // A forward reference takes the explicit type's ID until its
            // definition gives the value its own.
            if self.old_type_ids.enabled {
                state
                    .type_ids
                    .insert(value, u32::try_from(type_index).unwrap_or(NO_TYPE_ID));
            }
            next += 1;
        }
        Ok((operand, next))
    }

    fn read_instruction(&mut self, record: &Record, state: &mut FuncState) -> Result<()> {
        if record.code == FUNC_DEBUG_LOC_AGAIN {
            let node = state
                .last_debug_loc
                .ok_or_else(|| Error::bitcode("DEBUG_LOC_AGAIN without a previous location"))?;
            self.attach_debug_loc(state, node)?;
            return Ok(());
        }
        if record.code == FUNC_DEBUG_LOC {
            if record.operands.len() < 4 {
                return Err(Error::bitcode("invalid DEBUG_LOC record"));
            }
            let scope = self.metadata_slot(record.operands.at(2)?)?;
            let inlined_at = self.debug_metadata_opt(record.operands.at(3)?)?;
            let line = Self::debug_u32(record.operands.at(0)?);
            let column = debug::location_column(Self::debug_u32(record.operands.at(1)?));
            let implicit_code = record.operands.len() > 4 && record.operands.at(4)? != 0;
            let atom_group = if record.operands.len() == 7 {
                debug::location_atom_group(record.operands.at(5)?)
            } else {
                0
            };
            let atom_rank = if record.operands.len() == 7 {
                record.operands.at(6)? as u8
            } else {
                0
            };
            let location = DebugLocation {
                line,
                column,
                atom_rank,
                implicit_code,
                scope: Some(scope),
                inlined_at,
                atom_group,
            };
            let node = match self.location_ids.get(&location) {
                Some(id) => *id,
                None => {
                    let id = self.push_metadata(Metadata::Location {
                        distinct: false,
                        location,
                    })?;
                    self.location_ids.insert(location, id);
                    id
                }
            };
            state.last_debug_loc = Some(node);
            self.attach_debug_loc(state, node)?;
            return Ok(());
        }
        if matches!(record.code, 61..=66) {
            return self.read_debug_record(record, state);
        }
        if record.code == FUNC_INST_OPERAND_BUNDLE {
            let tag_id = record
                .operands
                .first()
                .copied()
                .ok_or_else(|| Error::bitcode("operand bundle without a tag"))?;
            let tag = self
                .operand_bundle_tags
                .get(tag_id as usize)
                .cloned()
                .ok_or_else(|| Error::bitcode("operand bundle tag index is out of range"))?;
            let mut inputs = Vec::new();
            let mut index = 1;
            while index < record.operands.len() {
                let (input, next) = if record.operands.at(index)? == OB_METADATA {
                    self.decode_metadata_value(record, index + 1, state.next_value)?
                } else {
                    self.decode_typed_value(record, index, state.next_value, state)?
                };
                inputs.push(input);
                index = next;
            }
            state.pending_bundles.push(OperandBundle { tag, inputs });
            return Ok(());
        }
        let inst_id = state.next_value;
        let block = *state
            .blocks
            .get(state.current_block)
            .ok_or_else(|| Error::bitcode("instruction after the last block"))?;
        state.result_type_id = NO_TYPE_ID;
        if record.code == FUNC_INST_CMPXCHG_OLD && record.operands.len() < 8 {
            let (kind, result_ty) = self.decode_instruction(record, inst_id, state)?;
            if self.old_type_ids.enabled {
                state.type_ids.insert(inst_id, state.result_type_id);
            }
            let result_ty =
                result_ty.ok_or_else(|| Error::bitcode("cmpxchg without a result type"))?;
            let value_ty = match self.module.types.get(result_ty) {
                Type::Struct { fields, .. } => fields[0],
                _ => return Err(Error::bitcode("cmpxchg result is not a struct")),
            };
            let index = (inst_id - state.base) as usize;
            let function = &mut self.module.functions[state.id];
            let extracted = match state.locals.get(index).copied() {
                Some(LocalRef::Local(local)) => local,
                Some(LocalRef::Constant(_)) => {
                    return Err(Error::bitcode("cmpxchg result slot is a constant"));
                }
                None if index == state.locals.len() => {
                    let local = function.reserve_local(None, value_ty);
                    state.locals.push(LocalRef::Local(local));
                    local
                }
                None => return Err(Error::bitcode("cmpxchg result slot is out of range")),
            };
            let aggregate = function.reserve_local(None, result_ty);
            let cmpxchg = function.add_inst(block, llvm_rust_ir::Instruction::new(kind));
            function.set_inst_result(cmpxchg, Some(aggregate));
            function.define_local(aggregate, result_ty, cmpxchg);
            let extract = function.add_inst(
                block,
                llvm_rust_ir::Instruction::new(InstKind::ExtractValue {
                    aggregate: Operand::local(result_ty, aggregate),
                    indices: Arc::from([0]),
                }),
            );
            function.set_inst_result(extract, Some(extracted));
            function.define_local(extracted, value_ty, extract);
            state.next_value = state
                .next_value
                .checked_add(1)
                .ok_or_else(|| Error::bitcode("too many function values"))?;
            return Ok(());
        }
        if record.code == FUNC_INST_PHI {
            let ty = self.type_at(
                record
                    .operands
                    .first()
                    .copied()
                    .ok_or_else(|| Error::bitcode("phi without a type"))?,
            )?;
            let index = (inst_id - state.base) as usize;
            let function = &mut self.module.functions[state.id];
            let local = match state.locals.get(index).copied() {
                Some(LocalRef::Local(local)) => local,
                Some(LocalRef::Constant(_)) => {
                    return Err(Error::bitcode("phi result slot is a constant"));
                }
                None if index == state.locals.len() => {
                    let local = function.reserve_local(None, ty);
                    state.locals.push(LocalRef::Local(local));
                    local
                }
                None => return Err(Error::bitcode("phi result slot is out of range")),
            };
            state.next_value = state
                .next_value
                .checked_add(1)
                .ok_or_else(|| Error::bitcode("too many function values"))?;
            let inst =
                function.add_inst(block, llvm_rust_ir::Instruction::new(InstKind::Unreachable));
            function.set_inst_result(inst, Some(local));
            function.define_local(local, ty, inst);
            state
                .deferred_phis
                .push((inst, record.clone(), inst_id, ty));
            if self.old_type_ids.enabled {
                let type_id = u32::try_from(record.operands.at(0)?).unwrap_or(NO_TYPE_ID);
                state.type_ids.insert(inst_id, type_id);
            }
            return Ok(());
        }
        let (kind, result_ty) = self.decode_instruction(record, inst_id, state)?;
        if self.old_type_ids.enabled && result_ty.is_some() {
            state.type_ids.insert(inst_id, state.result_type_id);
        }
        if let InstKind::Cast {
            op: CastOp::BitCast,
            value,
            to,
            ..
        } = &kind
            && value.ty == *to
        {
            let replacement = match value.kind() {
                OperandKind::Local(local)
                    if matches!(
                        self.module.functions[state.id]
                            .local(local)
                            .def()
                            .map(|def| &self.module.functions[state.id].insts[def].kind),
                        Some(InstKind::Call {
                            tail: TailKind::MustTail,
                            ..
                        })
                    ) =>
                {
                    Some(LocalRef::Local(local))
                }
                _ => None,
            };
            if let Some(replacement) = replacement {
                let index = (inst_id - state.base) as usize;
                if index == state.locals.len() {
                    state.locals.push(replacement);
                    state.next_value = state
                        .next_value
                        .checked_add(1)
                        .ok_or_else(|| Error::bitcode("too many function values"))?;
                    return Ok(());
                }
            }
        }
        let is_terminator = kind.is_terminator();
        let function = &mut self.module.functions[state.id];
        let inst = function.add_inst(block, llvm_rust_ir::Instruction::new(kind));
        if let Some(ty) = result_ty {
            let index = (inst_id - state.base) as usize;
            let (local, defined) = match state.locals.get(index).copied() {
                Some(LocalRef::Local(local)) => (local, false),
                Some(LocalRef::Constant(_)) => {
                    return Err(Error::bitcode("instruction result slot is a constant"));
                }
                None if index == state.locals.len() => {
                    let local = function.add_local(None, ty, inst);
                    state.locals.push(LocalRef::Local(local));
                    (local, true)
                }
                None => return Err(Error::bitcode("instruction result slot is out of range")),
            };
            if !defined {
                function.define_local(local, ty, inst);
            }
            function.set_inst_result(inst, Some(local));
            state.next_value = state
                .next_value
                .checked_add(1)
                .ok_or_else(|| Error::bitcode("too many function values"))?;
        }
        if is_terminator {
            state.current_block += 1;
        }
        Ok(())
    }

    fn debug_record_metadata(&mut self, bc_id: u64) -> Result<Option<MetadataId>> {
        if bc_id == 0 {
            Ok(None)
        } else {
            Ok(Some(
                self.metadata_slot(
                    bc_id
                        .checked_add(1)
                        .ok_or_else(|| Error::bitcode("debug record metadata id overflow"))?,
                )?,
            ))
        }
    }

    fn metadata_for_operand(&mut self, state: &FuncState, operand: Operand) -> Result<MetadataId> {
        let metadata = match operand.kind() {
            OperandKind::Local(local) => Metadata::LocalValue {
                function: state.id,
                ty: operand.ty,
                local,
            },
            OperandKind::Const(value) => Metadata::Value {
                ty: operand.ty,
                value,
            },
            OperandKind::Global(id) => Metadata::Value {
                ty: operand.ty,
                value: self.module.add_constant(Constant {
                    ty: operand.ty,
                    kind: ConstKind::Global(id),
                }),
            },
            OperandKind::Function(id) => Metadata::Value {
                ty: operand.ty,
                value: self.module.add_constant(Constant {
                    ty: operand.ty,
                    kind: ConstKind::Function(id),
                }),
            },
            OperandKind::Metadata(id) => return Ok(id),
        };
        Ok(self.module.add_metadata(metadata))
    }

    fn read_debug_record(&mut self, record: &Record, state: &mut FuncState) -> Result<()> {
        let operands = &record.operands;
        if record.code == FUNC_DEBUG_RECORD_LABEL {
            if operands.len() < 2 {
                return Err(Error::bitcode("invalid dbg_label record"));
            }
            let mut out = DebugRecord::new(DebugRecordKind::Label);
            out.debug_loc = self.debug_record_metadata(operands.at(0)?)?;
            out.label = self.debug_record_metadata(operands.at(1)?)?;
            return self.attach_debug_record(state, out);
        }
        if operands.len() < 4 {
            return Err(Error::bitcode("invalid debug record"));
        }
        let kind = match record.code {
            FUNC_DEBUG_RECORD_VALUE | FUNC_DEBUG_RECORD_VALUE_SIMPLE => DebugRecordKind::Value,
            FUNC_DEBUG_RECORD_DECLARE => DebugRecordKind::Declare,
            FUNC_DEBUG_RECORD_DECLARE_VALUE => DebugRecordKind::DeclareValue,
            FUNC_DEBUG_RECORD_ASSIGN => DebugRecordKind::Assign,
            _ => return Err(Error::bitcode("unknown debug record code")),
        };
        let mut out = DebugRecord::new(kind);
        out.debug_loc = self.debug_record_metadata(operands.at(0)?)?;
        out.variable = self.debug_record_metadata(operands.at(1)?)?;
        out.expression = self.debug_record_metadata(operands.at(2)?)?;
        if record.code == FUNC_DEBUG_RECORD_VALUE_SIMPLE {
            let next_value = state.next_value;
            let (operand, _) = self.decode_typed_value(record, 3, next_value, state)?;
            out.location = Some(self.metadata_for_operand(state, operand)?);
        } else {
            out.location = self.debug_record_metadata(operands.at(3)?)?;
        }
        if record.code == FUNC_DEBUG_RECORD_ASSIGN {
            if operands.len() < 7 {
                return Err(Error::bitcode("invalid dbg_assign record"));
            }
            out.assign_id = self.debug_record_metadata(operands.at(4)?)?;
            out.address_expression = self.debug_record_metadata(operands.at(5)?)?;
            out.address = self.debug_record_metadata(operands.at(6)?)?;
        }
        self.attach_debug_record(state, out)
    }

    fn last_instruction(&self, state: &FuncState) -> Result<InstId> {
        let index = self.module.functions[state.id]
            .insts
            .len()
            .checked_sub(1)
            .ok_or_else(|| Error::bitcode("debug record without an instruction"))?;
        Ok(InstId::from_raw(index as u32))
    }

    fn attach_debug_record(&mut self, state: &FuncState, record: DebugRecord) -> Result<()> {
        let inst = self.last_instruction(state)?;
        self.module.functions[state.id]
            .inst_metadata
            .push_debug_record(inst, record);
        Ok(())
    }

    fn attach_debug_loc(&mut self, state: &FuncState, node: MetadataId) -> Result<()> {
        let inst = self.last_instruction(state)?;
        // C++ `setDebugLoc`: a second location for one instruction replaces
        // the first.
        self.module.functions[state.id]
            .inst_metadata
            .set_debug_loc(inst, Some(node));
        Ok(())
    }

    fn decode_old_switch(
        &mut self,
        record: &Record,
        inst_id: u32,
        state: &mut FuncState,
    ) -> Result<(InstKind, Option<TypeId>)> {
        const SWITCH_INST_MAGIC: u64 = 0x4b5;
        let (value_ty, value_index, default_index) =
            if record.operands.at(0)? >> 16 == SWITCH_INST_MAGIC {
                (record.operands.at(1)?, 2, 3)
            } else {
                (record.operands.at(0)?, 1, 2)
            };
        let value_ty = self.type_at(value_ty)?;
        let (mut value, _) = self.decode_value(record, value_index, inst_id, state)?;
        if value.ty == INVALID_TYPE {
            value.ty = value_ty;
            if let OperandKind::Local(id) = value.kind() {
                self.module.functions[state.id].set_local_type(id, value_ty);
            }
        }
        let default = self.block_at(state, record.operands.at(default_index)? as usize)?;
        let mut cases = Vec::new();
        if record.operands.at(0)? >> 16 == SWITCH_INST_MAGIC {
            let num_cases = record.operands.at(4)? as usize;
            let mut cursor = 5;
            let bits = match self.module.types.get(value_ty) {
                Type::Int(bits) | Type::Byte(bits) => *bits,
                _ => return Err(Error::bitcode("switch value is not an integer")),
            };
            let mask = if bits >= 128 {
                u128::MAX
            } else {
                (1u128 << bits) - 1
            };
            for _ in 0..num_cases {
                let num_items = record.operands.at(cursor)? as usize;
                cursor += 1;
                let mut values = Vec::new();
                for _ in 0..num_items {
                    let single = record.operands.at(cursor)? != 0;
                    cursor += 1;
                    let low = decode_signed(record.operands.at(cursor)?) as u64 & (mask as u64);
                    cursor += 1;
                    if single {
                        values.push(low as u128 & mask);
                    } else {
                        let high =
                            decode_signed(record.operands.at(cursor)?) as u64 & (mask as u64);
                        cursor += 1;
                        if low <= high {
                            self.switch_range_values =
                                self.switch_range_values.saturating_add(high - low);
                            if self.switch_range_values >= MAX_SWITCH_RANGE_VALUES {
                                return Err(Error::bitcode("switch case ranges are too large"));
                            }
                        }
                        let mut current = low;
                        while current <= high {
                            values.push(current as u128 & mask);
                            if current == u64::MAX {
                                break;
                            }
                            current += 1;
                        }
                    }
                }
                let block = self.block_at(state, record.operands.at(cursor)? as usize)?;
                cursor += 1;
                for value in values {
                    let case = self.module.add_constant(Constant {
                        ty: value_ty,
                        kind: ConstKind::Int(value),
                    });
                    cases.push((case, block));
                }
            }
        } else {
            let mut index = 3;
            while index + 1 < record.operands.len() {
                let case = self.resolve_const_state(record.operands.at(index)? as u32, state)?;
                index += 1;
                let block = self.block_at(state, record.operands.at(index)? as usize)?;
                index += 1;
                cases.push((case, block));
            }
        }
        Ok((
            InstKind::Switch {
                value,
                default,
                cases: cases.into_boxed_slice(),
            },
            None,
        ))
    }

    fn decode_instruction(
        &mut self,
        record: &Record,
        inst_id: u32,
        state: &mut FuncState,
    ) -> Result<(InstKind, Option<TypeId>)> {
        match record.code {
            FUNC_INST_BINOP => {
                let (lhs, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let (rhs, next) = self.decode_value_as(record, index, inst_id, state, lhs.ty)?;
                index = next;
                let opcode = record.operands.at(index)? as u32;
                index += 1;
                let flags = record.operands.get(index).copied().unwrap_or(0);
                let is_float = self.is_float_type(lhs.ty);
                let op = binop_from_code(opcode, is_float)?;
                let mut int_flags = IntFlags::default();
                let mut fastmath = FastMath::default();
                if is_float {
                    fastmath = decode_fastmath(flags);
                } else if matches!(op, BinOp::UDiv | BinOp::SDiv | BinOp::LShr | BinOp::AShr) {
                    int_flags.exact = flags & 1 != 0;
                } else if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Shl) {
                    int_flags.nuw = flags & 1 != 0;
                    int_flags.nsw = flags & 2 != 0;
                } else if op == BinOp::Or {
                    int_flags.disjoint = flags & 1 != 0;
                }
                Ok((
                    InstKind::Binary {
                        op,
                        flags: int_flags,
                        fastmath,
                        lhs,
                        rhs,
                    },
                    Some(lhs.ty),
                ))
            }
            FUNC_INST_UNOP => {
                let (value, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let opcode = record.operands.get(index).copied().unwrap_or(0);
                index += 1;
                let flags = record.operands.get(index).copied().unwrap_or(0);
                if opcode != 0 {
                    return Err(Error::bitcode("unsupported unary operator"));
                }
                Ok((
                    InstKind::FNeg {
                        flags: decode_fastmath(flags),
                        value,
                    },
                    Some(value.ty),
                ))
            }
            FUNC_INST_CMP2 => {
                let (lhs, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let (rhs, next) = self.decode_value_as(record, index, inst_id, state, lhs.ty)?;
                index = next;
                let predicate = record.operands.at(index)? as u32;
                index += 1;
                let flags = record.operands.get(index).copied().unwrap_or(0);
                let result_ty = self.comparison_result_type(lhs.ty)?;
                let kind = if self.is_float_type(lhs.ty) {
                    InstKind::FCmp {
                        pred: fcmp_from_code(predicate)?,
                        flags: decode_fastmath(flags),
                        lhs,
                        rhs,
                    }
                } else {
                    InstKind::ICmp {
                        pred: icmp_from_code(predicate)?,
                        samesign: flags & 1 != 0,
                        lhs,
                        rhs,
                    }
                };
                Ok((kind, Some(result_ty)))
            }
            FUNC_INST_ALLOCA => {
                if !matches!(record.operands.len(), 4 | 5) {
                    return Err(Error::bitcode("Invalid alloca record"));
                }
                let packed = record.operands.at(3)?;
                let explicit_type = packed & (1 << 6) != 0;
                let ptr_ty = self.type_at(record.operands.at(0)?)?;
                let elem_ty = if explicit_type {
                    ptr_ty
                } else {
                    self.old_pointer_elements
                        .get(&(record.operands.at(0)? as usize))
                        .copied()
                        .ok_or_else(|| Error::bitcode("alloca without an element type"))?
                };
                // getFnValueByID(Record[2], OpTy): a forward reference takes
                // the explicit type, and a value of another type is invalid.
                let size_ty = self.type_at(record.operands.at(1)?).ok();
                let mut size = self.resolve_value(state, record.operands.at(2)? as u32)?;
                match size_ty {
                    Some(size_ty) if size.ty == INVALID_TYPE => {
                        size.ty = size_ty;
                        if let OperandKind::Local(id) = size.kind() {
                            self.module.functions[state.id].set_local_type(id, size_ty);
                        }
                    }
                    Some(size_ty) if size.ty != size_ty => {
                        return Err(Error::bitcode("Invalid alloca record"));
                    }
                    None if size.ty == INVALID_TYPE => {
                        return Err(Error::bitcode("Invalid alloca record"));
                    }
                    _ => {}
                }
                let i32_ty = self.module.types.int(32);
                let count = match size.kind() {
                    OperandKind::Const(id)
                        if size.ty == i32_ty
                            && self.module.constant(id).kind == ConstKind::Int(1) =>
                    {
                        None
                    }
                    _ => Some(size),
                };
                let inalloca = packed & (1 << 5) != 0;
                let swifterror = packed & (1 << 7) != 0;
                let encoded = (packed & 0x1f) | (((packed >> 8) & 0x7) << 5);
                let align = match decode_align(encoded)? {
                    None => Some(self.module.preferred_alignment(elem_ty)),
                    align => align,
                };
                let addrspace = record
                    .operands
                    .get(4)
                    .copied()
                    .unwrap_or_else(|| u64::from(self.module.alloca_address_space()));
                let addrspace = u32::try_from(addrspace)
                    .map_err(|_| Error::bitcode("alloca address space is out of range"))?;
                let ptr_ty = self.module.types.pointer_in(addrspace);
                if self.old_type_ids.enabled {
                    let mut elem_id = u32::try_from(record.operands.at(0)?).unwrap_or(NO_TYPE_ID);
                    if !explicit_type {
                        elem_id = self.contained_type_id(elem_id, 0);
                    }
                    state.result_type_id = self.virtual_type_id(ptr_ty, &[elem_id]);
                }
                Ok((
                    InstKind::Alloca {
                        elem_ty,
                        count,
                        align: alignment(align),
                        inalloca,
                        swifterror,
                        addrspace,
                    },
                    Some(ptr_ty),
                ))
            }
            FUNC_INST_LOAD => {
                let (mut ptr, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let remaining = record.operands.len() - index;
                let ty = if remaining >= 3 {
                    let ty = self.type_at(record.operands.at(index)?)?;
                    if self.old_type_ids.enabled {
                        state.result_type_id =
                            u32::try_from(record.operands.at(index)?).unwrap_or(NO_TYPE_ID);
                    }
                    index += 1;
                    ty
                } else {
                    let ptr_value = inst_id.wrapping_sub(record.operands.at(0)? as u32);
                    if self.old_type_ids.enabled {
                        state.result_type_id =
                            self.contained_type_id(self.value_type_id(state, ptr_value), 0);
                    }
                    self.loaded_pointee(ptr_value, &ptr, state)
                        .ok_or_else(|| Error::bitcode("load without a value type"))?
                };
                if ptr.ty == INVALID_TYPE {
                    ptr.ty = self.module.types.pointer();
                    if let OperandKind::Local(id) = ptr.kind() {
                        self.module.functions[state.id].set_local_type(id, ptr.ty);
                    }
                }
                let align = decode_align(record.operands.at(index)?)?
                    .or_else(|| Some(self.module.preferred_alignment(ty)));
                index += 1;
                let volatile = record.operands.get(index).copied().unwrap_or(0) != 0;
                Ok((
                    InstKind::Load {
                        ty,
                        ptr,
                        align: alignment(align),
                        volatile,
                        ordering: AtomicOrdering::NotAtomic,
                        syncscope: SyncScope::System,
                    },
                    Some(ty),
                ))
            }
            FUNC_INST_LOADATOMIC => {
                let (ptr, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let remaining = record.operands.len() - index;
                if remaining != 5 && remaining != 4 {
                    return Err(Error::bitcode("invalid atomic load record"));
                }
                let ty = if remaining == 5 {
                    let ty = self.type_at(record.operands.at(index)?)?;
                    if self.old_type_ids.enabled {
                        state.result_type_id =
                            u32::try_from(record.operands.at(index)?).unwrap_or(NO_TYPE_ID);
                    }
                    index += 1;
                    ty
                } else {
                    let ptr_value = inst_id.wrapping_sub(record.operands.at(0)? as u32);
                    if self.old_type_ids.enabled {
                        state.result_type_id =
                            self.contained_type_id(self.value_type_id(state, ptr_value), 0);
                    }
                    self.loaded_pointee(ptr_value, &ptr, state)
                        .ok_or_else(|| Error::bitcode("atomic load without a value type"))?
                };
                let align = decode_align(record.operands.at(index)?)?;
                index += 1;
                let volatile = record.operands.at(index)? != 0;
                index += 1;
                let ordering = AtomicOrdering::from_code(record.operands.at(index)?)
                    .ok_or_else(|| Error::bitcode("invalid atomic load ordering"))?;
                index += 1;
                let syncscope = self.sync_scope_at(record.operands.at(index)?)?;
                if align.is_none() || !ordering.is_load_valid() {
                    return Err(Error::bitcode("invalid atomic load"));
                }
                Ok((
                    InstKind::Load {
                        ty,
                        ptr,
                        align: alignment(align),
                        volatile,
                        ordering,
                        syncscope,
                    },
                    Some(ty),
                ))
            }
            FUNC_INST_STORE_OLD => {
                let (mut ptr, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let ptr_value = inst_id.wrapping_sub(record.operands.at(0)? as u32);
                let (mut value, next) = self.decode_value(record, index, inst_id, state)?;
                index = next;
                let val_ty = (value.ty != INVALID_TYPE)
                    .then_some(value.ty)
                    .or_else(|| self.loaded_pointee(ptr_value, &ptr, state));
                if ptr.ty == INVALID_TYPE {
                    ptr.ty = self.module.types.pointer();
                    if let OperandKind::Local(id) = ptr.kind() {
                        self.module.functions[state.id].set_local_type(id, ptr.ty);
                    }
                }
                if value.ty == INVALID_TYPE {
                    // C++ types a forward reference by the pointer's element
                    // type, and rejects the record when there is none.
                    let ty = val_ty.ok_or_else(|| Error::bitcode("Invalid store record"))?;
                    value.ty = ty;
                    if let OperandKind::Local(id) = value.kind() {
                        self.module.functions[state.id].set_local_type(id, ty);
                    }
                }
                let align = decode_align(record.operands.at(index)?)?
                    .or_else(|| val_ty.map(|ty| self.module.abi_alignment(ty)));
                index += 1;
                let volatile = record.operands.get(index).copied().unwrap_or(0) != 0;
                Ok((
                    InstKind::Store {
                        value,
                        ptr,
                        align: alignment(align),
                        volatile,
                        ordering: AtomicOrdering::NotAtomic,
                        syncscope: SyncScope::System,
                    },
                    None,
                ))
            }
            FUNC_INST_GEP_OLD | FUNC_INST_INBOUNDS_GEP_OLD => {
                let (ptr, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let mut indices = Vec::new();
                while index < record.operands.len() {
                    let (value, next) = self.decode_typed_value(record, index, inst_id, state)?;
                    indices.push(llvm_rust_ir::GepIndex {
                        ty: value.ty,
                        value,
                    });
                    index = next;
                }
                let result_ty = match self.module.types.get(ptr.ty) {
                    Type::Vector { .. } => ptr.ty,
                    _ => self.module.types.pointer(),
                };
                let base_value = inst_id.wrapping_sub(record.operands.at(0)? as u32);
                let source_ty = if self.old_type_ids.enabled {
                    // The base pointer's own element type, through a vector
                    // of pointers to its element.
                    let mut source_id =
                        self.contained_type_id(self.value_type_id(state, base_value), 0);
                    if matches!(self.module.types.get(ptr.ty), Type::Vector { .. }) {
                        source_id = self.contained_type_id(source_id, 0);
                    }
                    let source_ty = self
                        .old_type_id_type(source_id)
                        .ok_or_else(|| Error::bitcode("old getelementptr without a source type"))?;
                    state.result_type_id =
                        self.gep_result_type_id(source_id, source_ty, &indices, result_ty);
                    source_ty
                } else {
                    self.loaded_pointee(base_value, &ptr, state)
                        .or_else(|| {
                            indices
                                .first()
                                .map(|index| index.ty)
                                .filter(|ty| *ty != INVALID_TYPE)
                        })
                        .unwrap_or(result_ty)
                };
                Ok((
                    InstKind::Gep {
                        flags: u8::from(record.code == FUNC_INST_INBOUNDS_GEP_OLD),
                        source_ty,
                        ptr,
                        indices: indices.into(),
                    },
                    Some(result_ty),
                ))
            }
            FUNC_INST_STORE => {
                let (ptr, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let (value, next) = self.decode_typed_value(record, index, inst_id, state)?;
                index = next;
                let align = decode_align(record.operands.at(index)?)?
                    .or_else(|| Some(self.module.abi_alignment(value.ty)));
                index += 1;
                let volatile = record.operands.get(index).copied().unwrap_or(0) != 0;
                Ok((
                    InstKind::Store {
                        value,
                        ptr,
                        align: alignment(align),
                        volatile,
                        ordering: AtomicOrdering::NotAtomic,
                        syncscope: SyncScope::System,
                    },
                    None,
                ))
            }
            FUNC_INST_STOREATOMIC_OLD => {
                let (ptr, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let ptr_value = inst_id.wrapping_sub(record.operands.at(0)? as u32);
                let relative = *record
                    .operands
                    .get(index)
                    .ok_or_else(|| Error::bitcode("missing atomic store value"))?
                    as u32;
                let value_id = inst_id.wrapping_sub(relative);
                let mut value = self.resolve_value(state, value_id)?;
                if value.ty == INVALID_TYPE {
                    // As for STORE_OLD: a forward reference takes the
                    // pointer's element type, or the record is invalid.
                    let ty = self
                        .loaded_pointee(ptr_value, &ptr, state)
                        .ok_or_else(|| Error::bitcode("Invalid store atomic record"))?;
                    value.ty = ty;
                    if let OperandKind::Local(id) = value.kind() {
                        self.module.functions[state.id].set_local_type(id, ty);
                    }
                }
                index += 1;
                if record.operands.len() != index + 4 && record.operands.len() != index + 5 {
                    return Err(Error::bitcode("invalid old atomic store record"));
                }
                let align = decode_align(record.operands.at(index)?)?;
                index += 1;
                let volatile = record.operands.at(index)? != 0;
                index += 1;
                let ordering = AtomicOrdering::from_code(record.operands.at(index)?)
                    .ok_or_else(|| Error::bitcode("invalid atomic store ordering"))?;
                index += 1;
                let syncscope = self.sync_scope_at(record.operands.at(index)?)?;
                if align.is_none() || !ordering.is_store_valid() {
                    return Err(Error::bitcode("invalid atomic store"));
                }
                Ok((
                    InstKind::Store {
                        value,
                        ptr,
                        align: alignment(align),
                        volatile,
                        ordering,
                        syncscope,
                    },
                    None,
                ))
            }
            FUNC_INST_STOREATOMIC => {
                let (ptr, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let (value, next) = self.decode_typed_value(record, index, inst_id, state)?;
                index = next;
                if record.operands.len() != index + 4 {
                    return Err(Error::bitcode("invalid atomic store record"));
                }
                let align = decode_align(record.operands.at(index)?)?;
                index += 1;
                let volatile = record.operands.at(index)? != 0;
                index += 1;
                let ordering = AtomicOrdering::from_code(record.operands.at(index)?)
                    .ok_or_else(|| Error::bitcode("invalid atomic store ordering"))?;
                index += 1;
                let syncscope = self.sync_scope_at(record.operands.at(index)?)?;
                if align.is_none() || !ordering.is_store_valid() {
                    return Err(Error::bitcode("invalid atomic store"));
                }
                Ok((
                    InstKind::Store {
                        value,
                        ptr,
                        align: alignment(align),
                        volatile,
                        ordering,
                        syncscope,
                    },
                    None,
                ))
            }
            other => self.decode_instruction_rest(other, record, inst_id, state),
        }
    }

    fn decode_instruction_rest(
        &mut self,
        code: u64,
        record: &Record,
        inst_id: u32,
        state: &mut FuncState,
    ) -> Result<(InstKind, Option<TypeId>)> {
        match code {
            FUNC_INST_CMPXCHG_OLD => {
                let (mut ptr, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let ptr_value = inst_id.wrapping_sub(record.operands.at(0)? as u32);
                let (mut cmp, next) = self.decode_value(record, index, inst_id, state)?;
                index = next;
                let (mut new, next) = self.decode_value(record, index, inst_id, state)?;
                index = next;
                let val_ty = if cmp.ty != INVALID_TYPE {
                    cmp.ty
                } else if new.ty != INVALID_TYPE {
                    new.ty
                } else {
                    self.loaded_pointee(ptr_value, &ptr, state)
                        .ok_or_else(|| Error::bitcode("cmpxchg without a pointee type"))?
                };
                for operand in [&mut ptr, &mut cmp, &mut new] {
                    if operand.ty == INVALID_TYPE {
                        operand.ty = val_ty;
                        if let OperandKind::Local(id) = operand.kind() {
                            self.module.functions[state.id].set_local_type(id, val_ty);
                        }
                    }
                }
                let volatile = *record
                    .operands
                    .get(index)
                    .ok_or_else(|| Error::bitcode("invalid cmpxchg record"))?
                    != 0;
                index += 1;
                let success = AtomicOrdering::from_code(
                    *record
                        .operands
                        .get(index)
                        .ok_or_else(|| Error::bitcode("invalid cmpxchg record"))?,
                )
                .ok_or_else(|| Error::bitcode("invalid cmpxchg success ordering"))?;
                index += 1;
                let syncscope = self.sync_scope_at(
                    *record
                        .operands
                        .get(index)
                        .ok_or_else(|| Error::bitcode("invalid cmpxchg record"))?,
                )?;
                index += 1;
                let failure = match record.operands.get(index) {
                    Some(&code) => AtomicOrdering::from_code(code)
                        .ok_or_else(|| Error::bitcode("invalid cmpxchg failure ordering"))?,
                    None => match success {
                        AtomicOrdering::Monotonic | AtomicOrdering::Release => {
                            AtomicOrdering::Monotonic
                        }
                        AtomicOrdering::Acquire | AtomicOrdering::AcquireRelease => {
                            AtomicOrdering::Acquire
                        }
                        other => other,
                    },
                };
                let weak = record.operands.get(index + 1).copied().unwrap_or(0) != 0;
                if !success.is_cmpxchg_success_valid() || !failure.is_cmpxchg_failure_valid() {
                    return Err(Error::bitcode("invalid cmpxchg"));
                }
                let i1 = self.module.types.int(1);
                let result_ty = self.module.types.intern(Type::Struct {
                    name: None,
                    fields: vec![val_ty, i1],
                    packed: false,
                });
                if self.old_type_ids.enabled {
                    // Before weak cmpxchg the result was the loaded value.
                    let cmp_id = self.contained_type_id(self.value_type_id(state, ptr_value), 0);
                    state.result_type_id = if record.operands.len() < 8 {
                        cmp_id
                    } else {
                        let i1_id = self.virtual_type_id(i1, &[]);
                        self.virtual_type_id(result_ty, &[cmp_id, i1_id])
                    };
                }
                Ok((
                    InstKind::CmpXchg {
                        data: Box::new(CmpXchgData {
                            ptr,
                            cmp,
                            new,
                            align: alignment(Some(self.module.abi_alignment(val_ty))),
                            volatile,
                            success,
                            failure,
                            syncscope,
                            weak,
                        }),
                    },
                    Some(result_ty),
                ))
            }
            FUNC_INST_ATOMICRMW_OLD => {
                let (mut ptr, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let ptr_value = inst_id.wrapping_sub(record.operands.at(0)? as u32);
                let (mut value, next) = self.decode_value(record, index, inst_id, state)?;
                index = next;
                let val_ty = (value.ty != INVALID_TYPE)
                    .then_some(value.ty)
                    .or_else(|| self.loaded_pointee(ptr_value, &ptr, state))
                    .ok_or_else(|| Error::bitcode("atomicrmw without a pointee type"))?;
                if self.old_type_ids.enabled {
                    state.result_type_id =
                        self.contained_type_id(self.value_type_id(state, ptr_value), 0);
                }
                if ptr.ty == INVALID_TYPE {
                    ptr.ty = self.module.types.pointer();
                    if let OperandKind::Local(id) = ptr.kind() {
                        self.module.functions[state.id].set_local_type(id, ptr.ty);
                    }
                }
                if value.ty == INVALID_TYPE {
                    value.ty = val_ty;
                    if let OperandKind::Local(id) = value.kind() {
                        self.module.functions[state.id].set_local_type(id, val_ty);
                    }
                }
                let op = AtomicRmwOp::from_code(
                    *record
                        .operands
                        .get(index)
                        .ok_or_else(|| Error::bitcode("invalid atomicrmw record"))?,
                )
                .ok_or_else(|| Error::bitcode("unsupported atomicrmw operation"))?;
                index += 1;
                let volatile = *record
                    .operands
                    .get(index)
                    .ok_or_else(|| Error::bitcode("invalid atomicrmw record"))?
                    != 0;
                index += 1;
                let ordering = AtomicOrdering::from_code(
                    *record
                        .operands
                        .get(index)
                        .ok_or_else(|| Error::bitcode("invalid atomicrmw record"))?,
                )
                .ok_or_else(|| Error::bitcode("invalid atomicrmw ordering"))?;
                index += 1;
                let syncscope = self.sync_scope_at(
                    *record
                        .operands
                        .get(index)
                        .ok_or_else(|| Error::bitcode("invalid atomicrmw record"))?,
                )?;
                index += 1;
                let align = record
                    .operands
                    .get(index)
                    .copied()
                    .map(decode_align)
                    .transpose()?
                    .flatten()
                    .or_else(|| Some(self.module.abi_alignment(val_ty)));
                if !ordering.is_rmw_valid() {
                    return Err(Error::bitcode("invalid atomicrmw"));
                }
                Ok((
                    InstKind::AtomicRmw {
                        op,
                        elementwise: false,
                        ptr,
                        value,
                        align: alignment(align),
                        volatile,
                        ordering,
                        syncscope,
                    },
                    Some(value.ty),
                ))
            }
            FUNC_INST_ATOMICRMW => {
                let (ptr, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let (value, next) = self.decode_typed_value(record, index, inst_id, state)?;
                if self.old_type_ids.enabled {
                    state.result_type_id = self.operand_type_id(record, index, inst_id, state);
                }
                index = next;
                if record.operands.len() != index + 5 {
                    return Err(Error::bitcode("invalid atomicrmw record"));
                }
                let op_code = record.operands.at(index)?;
                let elementwise = op_code & 32 != 0;
                let op = AtomicRmwOp::from_code(op_code & !32)
                    .ok_or_else(|| Error::bitcode("unsupported atomicrmw operation"))?;
                index += 1;
                let volatile = record.operands.at(index)? != 0;
                index += 1;
                let ordering = AtomicOrdering::from_code(record.operands.at(index)?)
                    .ok_or_else(|| Error::bitcode("invalid atomicrmw ordering"))?;
                index += 1;
                let syncscope = self.sync_scope_at(record.operands.at(index)?)?;
                index += 1;
                let align = decode_align(record.operands.at(index)?)?;
                if !ordering.is_rmw_valid() {
                    return Err(Error::bitcode("invalid atomicrmw"));
                }
                Ok((
                    InstKind::AtomicRmw {
                        op,
                        elementwise,
                        ptr,
                        value,
                        align: alignment(align),
                        volatile,
                        ordering,
                        syncscope,
                    },
                    Some(value.ty),
                ))
            }
            FUNC_INST_CMPXCHG => {
                let (ptr, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let cmp_index = index;
                let (cmp, next) = self.decode_typed_value(record, index, inst_id, state)?;
                index = next;
                let (mut new, next) = self.decode_value(record, index, inst_id, state)?;
                index = next;
                if new.ty == INVALID_TYPE {
                    new.ty = cmp.ty;
                    if let OperandKind::Local(id) = new.kind() {
                        self.module.functions[state.id].set_local_type(id, cmp.ty);
                    }
                }
                if record.operands.len() != index + 6 && record.operands.len() != index + 5 {
                    return Err(Error::bitcode("invalid cmpxchg record"));
                }
                let volatile = record.operands.at(index)? != 0;
                index += 1;
                let success = AtomicOrdering::from_code(record.operands.at(index)?)
                    .ok_or_else(|| Error::bitcode("invalid cmpxchg success ordering"))?;
                index += 1;
                let syncscope = self.sync_scope_at(record.operands.at(index)?)?;
                index += 1;
                let failure = AtomicOrdering::from_code(record.operands.at(index)?)
                    .ok_or_else(|| Error::bitcode("invalid cmpxchg failure ordering"))?;
                index += 1;
                let weak = record.operands.at(index)? != 0;
                index += 1;
                let align = record
                    .operands
                    .get(index)
                    .copied()
                    .map(decode_align)
                    .transpose()?
                    .flatten()
                    .or_else(|| Some(self.module.abi_alignment(cmp.ty)));
                if !success.is_cmpxchg_success_valid() || !failure.is_cmpxchg_failure_valid() {
                    return Err(Error::bitcode("invalid cmpxchg"));
                }
                let i1 = self.module.types.int(1);
                let result_ty = self.module.types.intern(Type::Struct {
                    name: None,
                    fields: vec![cmp.ty, i1],
                    packed: false,
                });
                if self.old_type_ids.enabled {
                    let cmp_id = self.operand_type_id(record, cmp_index, inst_id, state);
                    let i1_id = self.virtual_type_id(i1, &[]);
                    state.result_type_id = self.virtual_type_id(result_ty, &[cmp_id, i1_id]);
                }
                Ok((
                    InstKind::CmpXchg {
                        data: Box::new(CmpXchgData {
                            ptr,
                            cmp,
                            new,
                            align: alignment(align),
                            volatile,
                            success,
                            failure,
                            syncscope,
                            weak,
                        }),
                    },
                    Some(result_ty),
                ))
            }
            FUNC_INST_GEP => {
                // LLVM ignores unknown GEP flag bits; only the three defined
                // bits participate in the no-wrap semantics.
                let flags = (record.operands.first().copied().unwrap_or(0) & 0b111) as u8;
                let source_ty = self.type_at(record.operands.at(1)?)?;
                let (ptr, mut index) = self.decode_typed_value(record, 2, inst_id, state)?;
                let mut indices = Vec::new();
                while index < record.operands.len() {
                    let (value, next) = self.decode_typed_value(record, index, inst_id, state)?;
                    indices.push(llvm_rust_ir::GepIndex {
                        ty: value.ty,
                        value,
                    });
                    index = next;
                }
                let result_ty = match self.module.types.get(ptr.ty) {
                    Type::Vector { .. } => ptr.ty,
                    _ => indices
                        .iter()
                        .find_map(|index| match self.module.types.get(index.ty) {
                            Type::Vector { len, scalable, .. } => Some((*len, *scalable)),
                            _ => None,
                        })
                        .map(|(len, scalable)| self.module.types.vector(ptr.ty, len, scalable))
                        .unwrap_or(ptr.ty),
                };
                if self.old_type_ids.enabled {
                    let source_id = u32::try_from(record.operands.at(1)?).unwrap_or(NO_TYPE_ID);
                    state.result_type_id =
                        self.gep_result_type_id(source_id, source_ty, &indices, result_ty);
                }
                Ok((
                    InstKind::Gep {
                        flags,
                        source_ty,
                        ptr,
                        indices: indices.into(),
                    },
                    Some(result_ty),
                ))
            }
            FUNC_INST_CALL
                if self.module_version <= 1
                    && record
                        .operands
                        .get(1)
                        .is_none_or(|flags| flags & (1 << 15) == 0) =>
            {
                let mut ret_attrs = Arc::new(Vec::new());
                let mut call_attrs = Arc::new(Vec::new());
                let mut arg_attr_entries = Vec::new();
                for (index, attrs) in self
                    .attribute_list(record.operands.first().copied().unwrap_or(0))?
                    .iter()
                {
                    match *index {
                        0 => ret_attrs = attrs.clone(),
                        u32::MAX => call_attrs = attrs.clone(),
                        _ => arg_attr_entries.push((*index, attrs.clone())),
                    }
                }
                let flags = record.operands.get(1).copied().unwrap_or(0);
                let tail = if flags & (1 << 14) != 0 {
                    TailKind::MustTail
                } else if flags & 1 != 0 {
                    TailKind::Tail
                } else if flags & (1 << 16) != 0 {
                    TailKind::NoTail
                } else {
                    TailKind::None
                };
                let calling_conv = ((flags >> 1) & 0x3ff) as u32;
                let (callee, mut index) = self.decode_typed_value(record, 2, inst_id, state)?;
                let mut fn_type_id = NO_TYPE_ID;
                let fn_ty = if self.old_type_ids.enabled {
                    // The callee's own element type, as C++ takes it.
                    let fn_id =
                        self.contained_type_id(self.operand_type_id(record, 2, inst_id, state), 0);
                    fn_type_id = fn_id;
                    state.result_type_id = self.contained_type_id(fn_id, 0);
                    self.old_type_id_type(fn_id)
                        .ok_or_else(|| Error::bitcode("call without a function type"))?
                } else {
                    match callee.kind() {
                        OperandKind::Function(id) => self.module.functions[id].ty,
                        OperandKind::Const(id) => match self.module.constant(id).kind {
                            ConstKind::InlineAsm(ref data) => data.fn_ty,
                            _ => return Err(Error::bitcode("call without a function type")),
                        },
                        _ => return Err(Error::bitcode("call without a function type")),
                    }
                };
                let (ret_ty, params, varargs) = match self.module.types.get(fn_ty) {
                    Type::Function {
                        ret,
                        params,
                        varargs,
                    } => (*ret, params.clone(), *varargs),
                    other => {
                        return Err(Error::bitcode(format!(
                            "call with a non-function type ({other:?}, callee={:?}, inst={inst_id}, fn={:?}={}, ops={:?})",
                            callee.kind(),
                            state.id,
                            self.module
                                .interner
                                .resolve(self.module.functions[state.id].name),
                            record.operands
                        )));
                    }
                };
                let mut args = Vec::with_capacity(params.len());
                let mut arg_type_ids = ArgTypeIds::new(self.is_inline_asm(callee));
                for (position, param_ty) in params.iter().enumerate() {
                    let (mut arg, next) = if self.fixed_param_is_metadata(fn_ty, position) {
                        self.decode_metadata_value(record, index, inst_id)?
                    } else {
                        self.decode_value(record, index, inst_id, state)?
                    };
                    arg_type_ids.push(|| self.contained_type_id(fn_type_id, position + 1));
                    index = next;
                    if arg.ty == INVALID_TYPE {
                        arg.ty = *param_ty;
                        if let OperandKind::Local(id) = arg.kind() {
                            self.module.functions[state.id].set_local_type(id, *param_ty);
                        }
                    }
                    args.push(arg);
                }
                if varargs {
                    while index < record.operands.len() {
                        let (arg, next) = self.decode_typed_value(record, index, inst_id, state)?;
                        arg_type_ids.push(|| self.operand_type_id(record, index, inst_id, state));
                        args.push(arg);
                        index = next;
                    }
                } else if index != record.operands.len() {
                    return Err(Error::bitcode(format!(
                        "invalid call record (ops={:?}, index={index}, params={}, varargs={varargs}, callee={:?}, fnty={:?})",
                        record.operands,
                        params.len(),
                        callee.kind(),
                        self.module.types.get(fn_ty)
                    )));
                }
                let mut arg_attrs = vec![Arc::new(Vec::new()); args.len()];
                for (index, attrs) in arg_attr_entries {
                    if index == 0 {
                        continue;
                    }
                    let slot = (index - 1) as usize;
                    if slot < arg_attrs.len() {
                        arg_attrs[slot] = attrs;
                    }
                }
                self.upgrade_inline_asm_elementtypes(callee, &arg_type_ids, &mut arg_attrs)?;
                let result = if self.module.types.get(ret_ty).is_void() {
                    None
                } else {
                    Some(ret_ty)
                };
                let call_attr_group = if call_attrs.is_empty() {
                    None
                } else {
                    Some(self.list_attribute_group(&call_attrs)?)
                };
                Ok((
                    InstKind::Call {
                        tail,
                        data: Box::new(CallData {
                            ret_ty,
                            fn_ty,
                            callee,
                            args,
                            arg_attrs,
                            fastmath: FastMath::default(),
                            calling_conv,
                            operand_bundles: Vec::new(),
                            ret_attrs,
                            attrs: call_attrs,
                            attr_group: call_attr_group,
                        }),
                    },
                    result,
                ))
            }
            FUNC_INST_CALL => {
                let mut ret_attrs = Arc::new(Vec::new());
                let mut call_attrs = Arc::new(Vec::new());
                let mut arg_attr_entries = Vec::new();
                for (index, attrs) in self
                    .attribute_list(record.operands.first().copied().unwrap_or(0))?
                    .iter()
                {
                    match *index {
                        0 => ret_attrs = attrs.clone(),
                        u32::MAX => call_attrs = attrs.clone(),
                        _ => arg_attr_entries.push((*index, attrs.clone())),
                    }
                }
                let mut index = 1;
                let flags = record.operands.get(index).copied().unwrap_or(0);
                let calling_conv = ((flags >> 1) & 0x3ff) as u32;
                index += 1;
                let fmf = if flags & (1 << 17) != 0 {
                    let value = record.operands.get(index).copied().unwrap_or(0);
                    index += 1;
                    decode_fastmath(value)
                } else {
                    FastMath::default()
                };
                let fn_ty = self.type_at(record.operands.at(index)?)?;
                let fn_type_id = u32::try_from(record.operands.at(index)?).unwrap_or(NO_TYPE_ID);
                if self.old_type_ids.enabled {
                    state.result_type_id = self.contained_type_id(fn_type_id, 0);
                }
                index += 1;
                let (callee, next) = self.decode_typed_value(record, index, inst_id, state)?;
                index = next;
                let (ret_ty, fixed, varargs) = match self.module.types.get(fn_ty) {
                    Type::Function {
                        ret,
                        params,
                        varargs,
                    } => (*ret, params.len(), *varargs),
                    _ => return Err(Error::bitcode("call with a non-function type")),
                };
                let mut args = Vec::new();
                let mut arg_type_ids = ArgTypeIds::new(self.is_inline_asm(callee));
                for position in 0..fixed {
                    let (arg, next) = if self.fixed_param_is_metadata(fn_ty, position) {
                        self.decode_metadata_value(record, index, inst_id)?
                    } else {
                        let expected = self
                            .fixed_param_type(fn_ty, position)
                            .unwrap_or(INVALID_TYPE);
                        self.decode_value_as(record, index, inst_id, state, expected)?
                    };
                    arg_type_ids.push(|| self.contained_type_id(fn_type_id, position + 1));
                    args.push(arg);
                    index = next;
                }
                if varargs {
                    while index < record.operands.len() {
                        let (arg, next) = self.decode_typed_value(record, index, inst_id, state)?;
                        arg_type_ids.push(|| self.operand_type_id(record, index, inst_id, state));
                        args.push(arg);
                        index = next;
                    }
                }
                let call_attr_group = if call_attrs.is_empty() {
                    None
                } else {
                    Some(self.list_attribute_group(&call_attrs)?)
                };
                let empty_attrs = Arc::new(Vec::new());
                let mut arg_attrs = vec![empty_attrs; args.len()];
                for (index, attrs) in arg_attr_entries {
                    let slot = index
                        .checked_sub(1)
                        .and_then(|value| arg_attrs.get_mut(value as usize))
                        .ok_or_else(|| {
                            Error::bitcode(format!(
                                "call argument attribute index {index} is out of range"
                            ))
                        })?;
                    *slot = attrs;
                }
                self.upgrade_inline_asm_elementtypes(callee, &arg_type_ids, &mut arg_attrs)?;
                let tail = if flags & (1 << 14) != 0 {
                    TailKind::MustTail
                } else if flags & 1 != 0 {
                    TailKind::Tail
                } else if flags & (1 << 16) != 0 {
                    TailKind::NoTail
                } else {
                    TailKind::None
                };
                let result = if self.module.types.get(ret_ty).is_void() {
                    None
                } else {
                    Some(ret_ty)
                };
                Ok((
                    InstKind::Call {
                        tail,
                        data: Box::new(CallData {
                            ret_ty,
                            fn_ty,
                            callee,
                            args,
                            arg_attrs,
                            fastmath: fmf,
                            calling_conv,
                            operand_bundles: std::mem::take(&mut state.pending_bundles),
                            ret_attrs,
                            attrs: call_attrs,
                            attr_group: call_attr_group,
                        }),
                    },
                    result,
                ))
            }
            FUNC_INST_CALLBR => {
                let mut ret_attrs = Arc::new(Vec::new());
                let mut call_attrs = Arc::new(Vec::new());
                let mut arg_attr_entries = Vec::new();
                for (index, attrs) in self
                    .attribute_list(record.operands.first().copied().unwrap_or(0))?
                    .iter()
                {
                    match *index {
                        0 => ret_attrs = attrs.clone(),
                        u32::MAX => call_attrs = attrs.clone(),
                        _ => arg_attr_entries.push((*index, attrs.clone())),
                    }
                }
                let mut index = 1;
                let flags = record.operands.get(index).copied().unwrap_or(0);
                let calling_conv = ((flags >> 1) & 0x3ff) as u32;
                index += 1;
                if flags & (1 << 15) == 0 {
                    return Err(Error::bitcode(
                        "callbr record has no explicit function type",
                    ));
                }
                let default_dest =
                    self.block_at(
                        state,
                        record.operands.get(index).copied().ok_or_else(|| {
                            Error::bitcode("callbr record has no default destination")
                        })? as usize,
                    )?;
                index += 1;
                let indirect_count = record
                    .operands
                    .get(index)
                    .copied()
                    .ok_or_else(|| Error::bitcode("callbr record has no indirect count"))?
                    as usize;
                index += 1;
                if indirect_count > record.operands.len().saturating_sub(index) {
                    return Err(Error::bitcode("truncated callbr destinations"));
                }
                let mut indirect_dests = Vec::with_capacity(indirect_count);
                let mut indirect_numbers = Vec::with_capacity(indirect_count);
                for _ in 0..indirect_count {
                    let destination = record
                        .operands
                        .get(index)
                        .copied()
                        .ok_or_else(|| Error::bitcode("truncated callbr destinations"))?;
                    index += 1;
                    indirect_dests.push(self.block_at(state, destination as usize)?);
                    indirect_numbers.push(destination);
                }
                let fn_slot = record
                    .operands
                    .get(index)
                    .copied()
                    .ok_or_else(|| Error::bitcode("callbr record has no function type"))?;
                let fn_ty = self.type_at(fn_slot)?;
                let fn_type_id = u32::try_from(fn_slot).unwrap_or(NO_TYPE_ID);
                if self.old_type_ids.enabled {
                    state.result_type_id = self.contained_type_id(fn_type_id, 0);
                }
                index += 1;
                let (callee, next) = self.decode_typed_value(record, index, inst_id, state)?;
                index = next;
                let (ret_ty, fixed, varargs) = match self.module.types.get(fn_ty) {
                    Type::Function {
                        ret,
                        params,
                        varargs,
                    } => (*ret, params.len(), *varargs),
                    _ => return Err(Error::bitcode("callbr with a non-function type")),
                };
                let mut args = Vec::new();
                let mut arg_type_ids = ArgTypeIds::new(self.is_inline_asm(callee));
                for position in 0..fixed {
                    let (arg, next) = if self.fixed_param_is_metadata(fn_ty, position) {
                        self.decode_metadata_value(record, index, inst_id)?
                    } else {
                        let expected = self
                            .fixed_param_type(fn_ty, position)
                            .unwrap_or(INVALID_TYPE);
                        self.decode_value_as(record, index, inst_id, state, expected)?
                    };
                    arg_type_ids.push(|| self.contained_type_id(fn_type_id, position + 1));
                    args.push(arg);
                    index = next;
                }
                if varargs {
                    while index < record.operands.len() {
                        let (arg, next) = self.decode_typed_value(record, index, inst_id, state)?;
                        arg_type_ids.push(|| self.operand_type_id(record, index, inst_id, state));
                        args.push(arg);
                        index = next;
                    }
                }
                let call_attr_group = if call_attrs.is_empty() {
                    None
                } else {
                    Some(self.list_attribute_group(&call_attrs)?)
                };
                let empty_attrs = Arc::new(Vec::new());
                let mut arg_attrs = vec![empty_attrs; args.len()];
                for (index, attrs) in arg_attr_entries {
                    let slot = index
                        .checked_sub(1)
                        .and_then(|value| arg_attrs.get_mut(value as usize))
                        .ok_or_else(|| {
                            Error::bitcode(format!(
                                "callbr argument attribute index {index} is out of range"
                            ))
                        })?;
                    *slot = attrs;
                }
                let (mut fn_ty, mut callee) = (fn_ty, callee);
                if let Some(kept) =
                    self.callbr_blockaddress_args(callee, state.id, &args, &indirect_numbers)?
                {
                    args.truncate(kept);
                    arg_attrs.truncate(kept);
                    arg_type_ids.truncate(kept);
                    let params = args.iter().map(|arg| arg.ty).collect();
                    fn_ty = self.module.types.function(ret_ty, params, varargs);
                    callee = self.callbr_label_asm(callee, fn_ty, kept)?;
                }
                self.upgrade_inline_asm_elementtypes(callee, &arg_type_ids, &mut arg_attrs)?;
                let result = if self.module.types.get(ret_ty).is_void() {
                    None
                } else {
                    Some(ret_ty)
                };
                Ok((
                    InstKind::CallBr {
                        data: Box::new(CallData {
                            ret_ty,
                            fn_ty,
                            callee,
                            args,
                            arg_attrs,
                            fastmath: FastMath::default(),
                            calling_conv,
                            operand_bundles: std::mem::take(&mut state.pending_bundles),
                            ret_attrs,
                            attrs: call_attrs,
                            attr_group: call_attr_group,
                        }),
                        default_dest,
                        indirect_dests: indirect_dests.into_boxed_slice(),
                    },
                    result,
                ))
            }
            FUNC_INST_INVOKE => {
                let mut ret_attrs = Arc::new(Vec::new());
                let mut call_attrs = Arc::new(Vec::new());
                let mut arg_attr_entries = Vec::new();
                for (index, attrs) in self
                    .attribute_list(record.operands.first().copied().unwrap_or(0))?
                    .iter()
                {
                    match *index {
                        0 => ret_attrs = attrs.clone(),
                        u32::MAX => call_attrs = attrs.clone(),
                        _ => arg_attr_entries.push((*index, attrs.clone())),
                    }
                }
                let mut index = 1;
                let flags = record.operands.get(index).copied().unwrap_or(0);
                let calling_conv = (flags & 0x3ff) as u32;
                index += 1;
                let explicit_fn_ty = flags & (1 << 13) != 0;
                let normal_dest =
                    self.block_at(
                        state,
                        record.operands.get(index).copied().ok_or_else(|| {
                            Error::bitcode("invoke record has no normal destination")
                        })? as usize,
                    )?;
                index += 1;
                let unwind_dest =
                    self.block_at(
                        state,
                        record.operands.get(index).copied().ok_or_else(|| {
                            Error::bitcode("invoke record has no unwind destination")
                        })? as usize,
                    )?;
                index += 1;
                let explicit_fn_ty = if explicit_fn_ty {
                    let slot = record
                        .operands
                        .get(index)
                        .copied()
                        .ok_or_else(|| Error::bitcode("invoke record has no function type"))?;
                    index += 1;
                    Some((
                        self.type_at(slot)?,
                        u32::try_from(slot).unwrap_or(NO_TYPE_ID),
                    ))
                } else {
                    None
                };
                let callee_index = index;
                let (callee, next) = self.decode_typed_value(record, index, inst_id, state)?;
                index = next;
                let mut fn_type_id = NO_TYPE_ID;
                let fn_ty = match explicit_fn_ty {
                    Some((ty, fn_id)) => {
                        fn_type_id = fn_id;
                        if self.old_type_ids.enabled {
                            state.result_type_id = self.contained_type_id(fn_id, 0);
                        }
                        ty
                    }
                    None if self.old_type_ids.enabled => {
                        // The callee's own element type, as C++ takes it.
                        let fn_id = self.contained_type_id(
                            self.operand_type_id(record, callee_index, inst_id, state),
                            0,
                        );
                        fn_type_id = fn_id;
                        state.result_type_id = self.contained_type_id(fn_id, 0);
                        self.old_type_id_type(fn_id)
                            .ok_or_else(|| Error::bitcode("invoke without a function type"))?
                    }
                    None => match callee.kind() {
                        OperandKind::Function(id) => self.module.functions[id].ty,
                        _ => return Err(Error::bitcode("invoke without a function type")),
                    },
                };
                let (ret_ty, fixed, varargs) = match self.module.types.get(fn_ty) {
                    Type::Function {
                        ret,
                        params,
                        varargs,
                    } => (*ret, params.len(), *varargs),
                    _ => return Err(Error::bitcode("invoke with a non-function type")),
                };
                let mut args = Vec::new();
                let mut arg_type_ids = ArgTypeIds::new(self.is_inline_asm(callee));
                for position in 0..fixed {
                    let (arg, next) = if self.fixed_param_is_metadata(fn_ty, position) {
                        self.decode_metadata_value(record, index, inst_id)?
                    } else {
                        let expected = self
                            .fixed_param_type(fn_ty, position)
                            .unwrap_or(INVALID_TYPE);
                        self.decode_value_as(record, index, inst_id, state, expected)?
                    };
                    arg_type_ids.push(|| self.contained_type_id(fn_type_id, position + 1));
                    args.push(arg);
                    index = next;
                }
                if varargs {
                    while index < record.operands.len() {
                        let (arg, next) = self.decode_typed_value(record, index, inst_id, state)?;
                        arg_type_ids.push(|| self.operand_type_id(record, index, inst_id, state));
                        args.push(arg);
                        index = next;
                    }
                }
                let call_attr_group = if call_attrs.is_empty() {
                    None
                } else {
                    Some(self.list_attribute_group(&call_attrs)?)
                };
                let empty_attrs = Arc::new(Vec::new());
                let mut arg_attrs = vec![empty_attrs; args.len()];
                for (index, attrs) in arg_attr_entries {
                    let slot = index
                        .checked_sub(1)
                        .and_then(|value| arg_attrs.get_mut(value as usize))
                        .ok_or_else(|| {
                            Error::bitcode(format!(
                                "invoke argument attribute index {index} is out of range"
                            ))
                        })?;
                    *slot = attrs;
                }
                self.upgrade_inline_asm_elementtypes(callee, &arg_type_ids, &mut arg_attrs)?;
                let result = if self.module.types.get(ret_ty).is_void() {
                    None
                } else {
                    Some(ret_ty)
                };
                Ok((
                    InstKind::Invoke {
                        data: Box::new(CallData {
                            ret_ty,
                            fn_ty,
                            callee,
                            args,
                            arg_attrs,
                            fastmath: FastMath::default(),
                            calling_conv,
                            operand_bundles: std::mem::take(&mut state.pending_bundles),
                            ret_attrs,
                            attrs: call_attrs,
                            attr_group: call_attr_group,
                        }),
                        normal_dest,
                        unwind_dest,
                    },
                    result,
                ))
            }
            FUNC_INST_RESUME => {
                let (value, _) = self.decode_typed_value(record, 0, inst_id, state)?;
                Ok((InstKind::Resume { value }, None))
            }
            FUNC_INST_CATCHSWITCH => {
                let (parent_pad, mut index) = self.decode_parent_pad(record, 0, inst_id, state)?;
                let count = record
                    .operands
                    .get(index)
                    .copied()
                    .ok_or_else(|| Error::bitcode("catchswitch record has no handler count"))?
                    as usize;
                index += 1;
                if count > record.operands.len().saturating_sub(index) {
                    return Err(Error::bitcode("truncated catchswitch handlers"));
                }
                let mut handlers = Vec::with_capacity(count);
                for _ in 0..count {
                    let handler = *record
                        .operands
                        .get(index)
                        .ok_or_else(|| Error::bitcode("catchswitch record is missing a handler"))?;
                    handlers.push(self.block_at(state, handler as usize)?);
                    index += 1;
                }
                let unwind_dest = if index < record.operands.len() {
                    let dest = *record.operands.get(index).ok_or_else(|| {
                        Error::bitcode("catchswitch record is missing unwind dest")
                    })?;
                    index += 1;
                    Some(self.block_at(state, dest as usize)?)
                } else {
                    None
                };
                if index != record.operands.len() {
                    return Err(Error::bitcode("catchswitch record has trailing operands"));
                }
                let ty = self.module.types.token();
                Ok((
                    InstKind::CatchSwitch {
                        data: Box::new(llvm_rust_ir::CatchSwitchData {
                            parent_pad,
                            handlers,
                            unwind_dest,
                        }),
                    },
                    Some(ty),
                ))
            }
            FUNC_INST_CATCHPAD | FUNC_INST_CLEANUPPAD => {
                let (parent_pad, mut index) = self.decode_parent_pad(record, 0, inst_id, state)?;
                let count = record
                    .operands
                    .get(index)
                    .copied()
                    .ok_or_else(|| Error::bitcode("funclet pad record has no argument count"))?
                    as usize;
                index += 1;
                if count > record.operands.len().saturating_sub(index) {
                    return Err(Error::bitcode("truncated funclet pad arguments"));
                }
                let mut args = Vec::with_capacity(count);
                for _ in 0..count {
                    let (arg, next) = self.decode_typed_value(record, index, inst_id, state)?;
                    args.push(arg);
                    index = next;
                }
                if index != record.operands.len() {
                    return Err(Error::bitcode("funclet pad record has trailing operands"));
                }
                let ty = self.module.types.token();
                let args = args.into_boxed_slice();
                let kind = if record.code == FUNC_INST_CATCHPAD {
                    InstKind::CatchPad { parent_pad, args }
                } else {
                    InstKind::CleanupPad { parent_pad, args }
                };
                Ok((kind, Some(ty)))
            }
            FUNC_INST_CATCHRET => {
                if record.operands.len() != 2 {
                    return Err(Error::bitcode("catchret record must have two operands"));
                }
                let token = self.module.types.token();
                let (catch_pad, _) = self.decode_value_as(record, 0, inst_id, state, token)?;
                let successor = self.block_at(state, record.operands.at(1)? as usize)?;
                Ok((
                    InstKind::CatchRet {
                        catch_pad,
                        successor,
                    },
                    None,
                ))
            }
            FUNC_INST_CLEANUPRET => {
                if record.operands.is_empty() || record.operands.len() > 2 {
                    return Err(Error::bitcode(
                        "cleanupret record must have one or two operands",
                    ));
                }
                let token = self.module.types.token();
                let (cleanup_pad, _) = self.decode_value_as(record, 0, inst_id, state, token)?;
                let unwind_dest = if record.operands.len() == 2 {
                    Some(self.block_at(state, record.operands.at(1)? as usize)?)
                } else {
                    None
                };
                Ok((
                    InstKind::CleanupRet {
                        cleanup_pad,
                        unwind_dest,
                    },
                    None,
                ))
            }
            FUNC_INST_LANDINGPAD | FUNC_INST_LANDINGPAD_OLD => {
                let mut index = 0;
                let ty = self.type_at(
                    record
                        .operands
                        .get(index)
                        .copied()
                        .ok_or_else(|| Error::bitcode("landingpad record has no type"))?,
                )?;
                if self.old_type_ids.enabled {
                    state.result_type_id =
                        u32::try_from(record.operands.at(0)?).unwrap_or(NO_TYPE_ID);
                }
                index += 1;
                if record.code == FUNC_INST_LANDINGPAD_OLD {
                    let (personality, next) =
                        self.decode_typed_value(record, index, inst_id, state)?;
                    index = next;
                    if self.module.functions[state.id].personality().is_none() {
                        self.module.functions[state.id].set_personality(Some(personality));
                    }
                }
                let cleanup = record.operands.get(index).copied().unwrap_or(0) != 0;
                index += 1;
                let count = record.operands.get(index).copied().unwrap_or(0) as usize;
                index += 1;
                if count > record.operands.len().saturating_sub(index) {
                    return Err(Error::bitcode("truncated landingpad clauses"));
                }
                let mut clauses = Vec::with_capacity(count);
                for _ in 0..count {
                    let clause = match record.operands.get(index).copied().unwrap_or(0) {
                        0 => LandingPadClause::Catch,
                        1 => LandingPadClause::Filter,
                        other => {
                            return Err(Error::bitcode(format!(
                                "unknown landingpad clause kind {other}"
                            )));
                        }
                    };
                    index += 1;
                    let (value, next) = self.decode_typed_value(record, index, inst_id, state)?;
                    index = next;
                    clauses.push((clause, value));
                }
                Ok((
                    InstKind::LandingPad {
                        ty,
                        cleanup,
                        clauses,
                    },
                    Some(ty),
                ))
            }
            FUNC_INST_PHI => {
                let ty = self.type_at(record.operands.at(0)?)?;
                let mut incoming = Vec::new();
                let mut index = 1;
                // A phi names a predecessor once per edge from it, and all
                // its edges take one value: as C++, each repeat takes the
                // value of the first entry, and its own is not resolved. This
                // holds whether or not a constant expression is expanded
                // later (expand_phi_const_exprs).
                self.phi_predecessors.start(state.blocks.len());
                while index + 1 < record.operands.len() {
                    let diff = decode_signed(record.operands.at(index)?);
                    index += 1;
                    let block_index = record.operands.at(index)? as usize;
                    let block = self.block_at(state, block_index)?;
                    index += 1;
                    if let Some(first) = self.phi_predecessors.first(block_index, incoming.len())
                        && let Some(&(value, _)) = incoming.get(first)
                    {
                        incoming.push((value, block));
                        continue;
                    }
                    // getValueSigned: `InstNum - (unsigned)decodeSignRotatedValue`,
                    // in wrapping 32-bit arithmetic.
                    let value = inst_id.wrapping_sub(diff as u32);
                    let mut value = self.resolve_value(state, value)?;
                    if value.ty == INVALID_TYPE {
                        value.ty = ty;
                        if let OperandKind::Local(id) = value.kind() {
                            self.module.functions[state.id].set_local_type(id, ty);
                        }
                    }
                    incoming.push((value, block));
                }
                let fastmath = if (record.operands.len() - 1) % 2 == 1 {
                    decode_fastmath(*record.operands.last().unwrap_or(&0))
                } else {
                    FastMath::default()
                };
                Ok((InstKind::Phi { incoming, fastmath }, Some(ty)))
            }
            FUNC_INST_VSELECT | FUNC_INST_SELECT_OLD => {
                let (on_true, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                if self.old_type_ids.enabled {
                    state.result_type_id = self.operand_type_id(record, 0, inst_id, state);
                }
                let (on_false, next) =
                    self.decode_value_as(record, index, inst_id, state, on_true.ty)?;
                index = next;
                let (cond, next) = self.decode_typed_value(record, index, inst_id, state)?;
                index = next;
                let flags = record.operands.get(index).copied().unwrap_or(0);
                Ok((
                    InstKind::Select {
                        cond,
                        on_true,
                        on_false,
                        fastmath: decode_fastmath(flags),
                    },
                    Some(on_true.ty),
                ))
            }
            FUNC_INST_CAST => {
                let (value, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let to_slot = record.operands.at(index)?;
                let to = self.type_at(to_slot)?;
                if self.old_type_ids.enabled {
                    state.result_type_id = u32::try_from(to_slot).unwrap_or(NO_TYPE_ID);
                }
                index += 1;
                let opcode = record.operands.at(index)? as u32;
                let flags = record.operands.get(index + 1).copied().unwrap_or(0) as u32;
                Ok((
                    InstKind::Cast {
                        op: cast_from_code(opcode)?,
                        value,
                        to,
                        flags,
                    },
                    Some(to),
                ))
            }
            FUNC_INST_RET => {
                if record.operands.is_empty() {
                    Ok((InstKind::Ret { value: None }, None))
                } else {
                    let (value, _) = self.decode_typed_value(record, 0, inst_id, state)?;
                    Ok((InstKind::Ret { value: Some(value) }, None))
                }
            }
            FUNC_INST_BR => {
                if record.operands.len() <= 1 {
                    let dest = self.block_at(state, record.operands.at(0)? as usize)?;
                    Ok((InstKind::Br { dest }, None))
                } else {
                    let then_block = self.block_at(state, record.operands.at(0)? as usize)?;
                    let else_block = self.block_at(state, record.operands.at(1)? as usize)?;
                    let i1 = self.module.types.int(1);
                    let (cond, _) = self.decode_value_as(record, 2, inst_id, state, i1)?;
                    Ok((
                        InstKind::CondBr {
                            cond,
                            then_block,
                            else_block,
                        },
                        None,
                    ))
                }
            }
            FUNC_INST_SWITCH if self.module_version <= 1 => {
                self.decode_old_switch(record, inst_id, state)
            }
            FUNC_INST_SWITCH => {
                let value_ty = self.type_at(record.operands.at(0)?)?;
                let (value, mut index) =
                    self.decode_value_as(record, 1, inst_id, state, value_ty)?;
                let default = self.block_at(state, record.operands.at(index)? as usize)?;
                index += 1;
                let mut cases = Vec::new();
                while index + 1 < record.operands.len() {
                    let case =
                        self.resolve_const_state(record.operands.at(index)? as u32, state)?;
                    index += 1;
                    let block = self.block_at(state, record.operands.at(index)? as usize)?;
                    index += 1;
                    cases.push((case, block));
                }
                Ok((
                    InstKind::Switch {
                        value,
                        default,
                        cases: cases.into_boxed_slice(),
                    },
                    None,
                ))
                .map(|(kind, ty)| {
                    let _ = value_ty;
                    (kind, ty)
                })
            }
            FUNC_INST_EXTRACTVAL => {
                let (aggregate, index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let indices = self.decode_aggregate_indices(record, index)?;
                let result = self
                    .module
                    .types
                    .aggregate_indexed(aggregate.ty, &indices)
                    .ok_or_else(|| Error::bitcode("invalid extractvalue indices"))?;
                if self.old_type_ids.enabled {
                    // A struct field is its own contained ID, an array's
                    // element the first.
                    let mut id = self.operand_type_id(record, 0, inst_id, state);
                    let mut ty = aggregate.ty;
                    for &field in &indices {
                        let (child, next) = match self.module.types.get(ty) {
                            Type::Struct { fields, .. } => {
                                (field as usize, fields.get(field as usize).copied())
                            }
                            Type::Array { elem, .. } => (0, Some(*elem)),
                            _ => (0, None),
                        };
                        id = self.contained_type_id(id, child);
                        ty = next.unwrap_or(INVALID_TYPE);
                    }
                    state.result_type_id = id;
                }
                Ok((
                    InstKind::ExtractValue {
                        aggregate,
                        indices: indices.into(),
                    },
                    Some(result),
                ))
            }
            FUNC_INST_INSERTVAL => {
                let (aggregate, index) = self.decode_typed_value(record, 0, inst_id, state)?;
                if self.old_type_ids.enabled {
                    state.result_type_id = self.operand_type_id(record, 0, inst_id, state);
                }
                let (value, index) = self.decode_typed_value(record, index, inst_id, state)?;
                let indices = self.decode_aggregate_indices(record, index)?;
                let expected = self
                    .module
                    .types
                    .aggregate_indexed(aggregate.ty, &indices)
                    .ok_or_else(|| Error::bitcode("invalid insertvalue indices"))?;
                if expected != value.ty {
                    return Err(Error::bitcode(
                        "insertvalue element type does not match the index",
                    ));
                }
                Ok((
                    InstKind::InsertValue {
                        data: Box::new(InsertValueData {
                            aggregate,
                            value,
                            indices: indices.into(),
                        }),
                    },
                    Some(aggregate.ty),
                ))
            }
            FUNC_INST_EXTRACTELT => {
                let (vector, index) = self.decode_typed_value(record, 0, inst_id, state)?;
                if self.old_type_ids.enabled {
                    let vector_id = self.operand_type_id(record, 0, inst_id, state);
                    state.result_type_id = self.contained_type_id(vector_id, 0);
                }
                let (index, _) = self.decode_typed_value(record, index, inst_id, state)?;
                let result =
                    self.module.types.vector_element(vector.ty).ok_or_else(|| {
                        Error::bitcode("extractelement requires a vector operand")
                    })?;
                Ok((InstKind::ExtractElement { vector, index }, Some(result)))
            }
            FUNC_INST_INSERTELT => {
                let (vector, index) = self.decode_typed_value(record, 0, inst_id, state)?;
                if self.old_type_ids.enabled {
                    state.result_type_id = self.operand_type_id(record, 0, inst_id, state);
                }
                let element_ty = self
                    .module
                    .types
                    .vector_element(vector.ty)
                    .ok_or_else(|| Error::bitcode("insertelement requires a vector operand"))?;
                let (value, index) =
                    self.decode_value_as(record, index, inst_id, state, element_ty)?;
                let (index, _) = self.decode_typed_value(record, index, inst_id, state)?;
                if value.ty != element_ty {
                    return Err(Error::bitcode(
                        "insertelement value type does not match the vector",
                    ));
                }
                Ok((
                    InstKind::InsertElement {
                        vector,
                        value,
                        index,
                    },
                    Some(vector.ty),
                ))
            }
            FUNC_INST_SHUFFLEVEC => {
                let (first, mut index) = self.decode_typed_value(record, 0, inst_id, state)?;
                let (second, next) =
                    self.decode_value_as(record, index, inst_id, state, first.ty)?;
                index = next;
                let (mask, _) = self.decode_typed_value(record, index, inst_id, state)?;
                if !matches!(mask.kind(), OperandKind::Const(_)) {
                    return Err(Error::bitcode("shufflevector mask is not a constant"));
                }
                let (elem, _, scalable) =
                    self.module.types.vector_info(first.ty).ok_or_else(|| {
                        Error::bitcode("shufflevector first operand is not a vector")
                    })?;
                if second.ty != first.ty {
                    return Err(Error::bitcode(
                        "shufflevector operands must have the same type",
                    ));
                }
                let (mask_elem, mask_len, mask_scalable) =
                    self.module
                        .types
                        .vector_info(mask.ty)
                        .ok_or_else(|| Error::bitcode("shufflevector mask is not a vector"))?;
                if scalable != mask_scalable {
                    return Err(Error::bitcode(
                        "shufflevector operands and mask must agree on scalability",
                    ));
                }
                if !matches!(self.module.types.get(mask_elem), Type::Int(32)) {
                    return Err(Error::bitcode(
                        "shufflevector mask element type must be i32",
                    ));
                }
                let result = self.module.types.vector(elem, mask_len, mask_scalable);
                if self.old_type_ids.enabled {
                    let first_id = self.operand_type_id(record, 0, inst_id, state);
                    let elem_id = self.contained_type_id(first_id, 0);
                    state.result_type_id = self.virtual_type_id(result, &[elem_id]);
                }
                Ok((
                    InstKind::ShuffleVector {
                        first,
                        second,
                        mask,
                    },
                    Some(result),
                ))
            }
            FUNC_INST_FREEZE => {
                let (value, index) = self.decode_typed_value(record, 0, inst_id, state)?;
                if self.old_type_ids.enabled {
                    state.result_type_id = self.operand_type_id(record, 0, inst_id, state);
                }
                if index != record.operands.len() {
                    return Err(Error::bitcode("invalid freeze record"));
                }
                Ok((InstKind::Freeze { value }, Some(value.ty)))
            }
            FUNC_INST_FENCE => {
                if record.operands.len() != 2 {
                    return Err(Error::bitcode("invalid fence record"));
                }
                let ordering = AtomicOrdering::from_code(record.operands.at(0)?)
                    .ok_or_else(|| Error::bitcode("invalid fence ordering"))?;
                if !ordering.is_fence_valid() {
                    return Err(Error::bitcode("invalid fence ordering"));
                }
                let syncscope = self.sync_scope_at(record.operands.at(1)?)?;
                Ok((
                    InstKind::Fence {
                        ordering,
                        syncscope,
                    },
                    None,
                ))
            }
            FUNC_INST_INDIRECTBR => {
                if record.operands.len() < 2 {
                    return Err(Error::bitcode("invalid indirectbr record"));
                }
                let op_ty = self.type_at(record.operands.at(0)?)?;
                let (address, index) = self.decode_value_as(record, 1, inst_id, state, op_ty)?;
                let mut destinations = Vec::new();
                for block in record.operands.slice(index..)? {
                    destinations.push(self.block_at(state, *block as usize)?);
                }
                Ok((
                    InstKind::IndirectBr {
                        address,
                        destinations: destinations.into_boxed_slice(),
                    },
                    None,
                ))
            }
            FUNC_INST_VAARG => {
                if record.operands.len() != 3 {
                    return Err(Error::bitcode("invalid va_arg record"));
                }
                let list_ty = self.type_at(record.operands.at(0)?)?;
                let (list, index) = self.decode_value_as(record, 1, inst_id, state, list_ty)?;
                if index != 2 {
                    return Err(Error::bitcode("invalid va_arg record"));
                }
                let ty = self.type_at(record.operands.at(2)?)?;
                if self.old_type_ids.enabled {
                    state.result_type_id =
                        u32::try_from(record.operands.at(2)?).unwrap_or(NO_TYPE_ID);
                }
                Ok((InstKind::VaArg { list, ty }, Some(ty)))
            }
            FUNC_INST_UNREACHABLE => Ok((InstKind::Unreachable, None)),
            other => Err(Error::bitcode(format!(
                "unsupported instruction code {other}"
            ))),
        }
    }

    fn decode_aggregate_indices(&self, record: &Record, mut index: usize) -> Result<Vec<u32>> {
        let mut indices = Vec::new();
        while index < record.operands.len() {
            indices.push(
                u32::try_from(record.operands.at(index)?)
                    .map_err(|_| Error::bitcode("aggregate index is out of range"))?,
            );
            index += 1;
        }
        if indices.is_empty() {
            return Err(Error::bitcode(
                "aggregate instruction requires at least one index",
            ));
        }
        Ok(indices)
    }

    fn resolve_const_state(&mut self, value: u32, state: &FuncState) -> Result<ConstId> {
        if (value as usize) < self.values.len() {
            return self.resolve_const(value);
        }
        let index = (value - state.base) as usize;
        match state.locals.get(index).copied() {
            Some(LocalRef::Constant(id)) => Ok(id),
            _ => Err(Error::bitcode(format!("unknown switch constant {value}"))),
        }
    }

    fn block_at(&self, state: &FuncState, index: usize) -> Result<BlockId> {
        state
            .blocks
            .get(index)
            .copied()
            .ok_or_else(|| Error::bitcode(format!("unknown basic block {index}")))
    }

    fn is_float_type(&self, ty: TypeId) -> bool {
        match self.module.types.get(ty) {
            Type::Float(_) => true,
            Type::Vector { elem, .. } => matches!(self.module.types.get(*elem), Type::Float(_)),
            _ => false,
        }
    }

    fn comparison_result_type(&mut self, operand_ty: TypeId) -> Result<TypeId> {
        let vector = match self.module.types.get(operand_ty) {
            Type::Vector { len, scalable, .. } => Some((*len, *scalable)),
            _ => None,
        };
        let i1 = self.i1_type()?;
        Ok(match vector {
            Some((len, scalable)) => self.module.types.vector(i1, len, scalable),
            None => i1,
        })
    }

    fn i1_type(&mut self) -> Result<TypeId> {
        if self.i1.is_none() {
            self.i1 = self
                .module
                .types
                .iter()
                .find_map(|(id, ty)| matches!(ty, Type::Int(1)).then_some(id));
        }
        self.i1
            .ok_or_else(|| Error::bitcode("module has no i1 type"))
    }
}

fn binop_from_code(code: u32, is_float: bool) -> Result<BinOp> {
    Ok(match (code, is_float) {
        (0, false) => BinOp::Add,
        (1, false) => BinOp::Sub,
        (2, false) => BinOp::Mul,
        (3, false) => BinOp::UDiv,
        (4, false) => BinOp::SDiv,
        (5, false) => BinOp::URem,
        (6, false) => BinOp::SRem,
        (7, false) => BinOp::Shl,
        (8, false) => BinOp::LShr,
        (9, false) => BinOp::AShr,
        (10, false) => BinOp::And,
        (11, false) => BinOp::Or,
        (12, false) => BinOp::Xor,
        (0, true) => BinOp::FAdd,
        (1, true) => BinOp::FSub,
        (2, true) => BinOp::FMul,
        (4, true) => BinOp::FDiv,
        (6, true) => BinOp::FRem,
        _ => return Err(Error::bitcode(format!("unknown binary operator {code}"))),
    })
}

fn cast_from_code(code: u32) -> Result<CastOp> {
    Ok(match code {
        0 => CastOp::Trunc,
        1 => CastOp::ZExt,
        2 => CastOp::SExt,
        3 => CastOp::FPToUI,
        4 => CastOp::FPToSI,
        5 => CastOp::UIToFP,
        6 => CastOp::SIToFP,
        7 => CastOp::FPTrunc,
        8 => CastOp::FPExt,
        9 => CastOp::PtrToInt,
        10 => CastOp::IntToPtr,
        11 => CastOp::BitCast,
        12 => CastOp::AddrSpaceCast,
        13 => CastOp::PtrToAddr,
        _ => return Err(Error::bitcode(format!("unknown cast operator {code}"))),
    })
}

fn icmp_from_code(code: u32) -> Result<IcmpPred> {
    Ok(match code {
        32 => IcmpPred::Eq,
        33 => IcmpPred::Ne,
        34 => IcmpPred::Ugt,
        35 => IcmpPred::Uge,
        36 => IcmpPred::Ult,
        37 => IcmpPred::Ule,
        38 => IcmpPred::Sgt,
        39 => IcmpPred::Sge,
        40 => IcmpPred::Slt,
        41 => IcmpPred::Sle,
        _ => return Err(Error::bitcode(format!("unknown icmp predicate {code}"))),
    })
}

fn fcmp_from_code(code: u32) -> Result<FcmpPred> {
    Ok(match code {
        0 => FcmpPred::False,
        1 => FcmpPred::Oeq,
        2 => FcmpPred::Ogt,
        3 => FcmpPred::Oge,
        4 => FcmpPred::Olt,
        5 => FcmpPred::Ole,
        6 => FcmpPred::One,
        7 => FcmpPred::Ord,
        8 => FcmpPred::Uno,
        9 => FcmpPred::Ueq,
        10 => FcmpPred::Ugt,
        11 => FcmpPred::Uge,
        12 => FcmpPred::Ult,
        13 => FcmpPred::Ule,
        14 => FcmpPred::Une,
        15 => FcmpPred::True,
        _ => return Err(Error::bitcode(format!("unknown fcmp predicate {code}"))),
    })
}

/// Intrinsics whose signature returns a struct made of several values. LLVM
/// upgrades only these when old bitcode spells the return type as a named
/// struct; overloaded struct returns such as `llvm.ssa.copy` stay untouched.
fn is_struct_return_intrinsic(name: &str) -> bool {
    name.starts_with("llvm.aarch64.neon.ld") || name.starts_with("llvm.arm.neon.vld")
}

fn decode_summary_flags(raw: u64, version: u64) -> SummaryFlags {
    let shifted = raw >> 4;
    SummaryFlags {
        linkage: Linkage::from_summary_bits(raw & 0xF),
        visibility: Visibility::from_summary_bits((raw >> 8) & 3),
        not_eligible_to_import: shifted & 1 != 0 || version < 3,
        live: shifted & 2 != 0 || version < 3,
        dso_local: shifted & 4 != 0,
        can_auto_hide: shifted & 8 != 0,
        import_type: if (raw >> 10) & 1 == 0 {
            ImportType::Definition
        } else {
            ImportType::Declaration
        },
        no_rename_on_promotion: (raw >> 11) & 1 != 0,
    }
}

fn parse_denormal_mode(text: &str) -> Option<(u8, u8)> {
    let (output, input) = text.split_once(',').unwrap_or((text, text));
    let output = denormal_mode_component(output)?;
    let input = if input.is_empty() {
        output
    } else {
        denormal_mode_component(input)?
    };
    Some((output, input))
}

fn denormal_mode_component(text: &str) -> Option<u8> {
    Some(match text {
        "" | "ieee" => 1,
        "preservesign" | "preserve-sign" => 2,
        "positivezero" | "positive-zero" => 3,
        "dynamic" => 4,
        _ => return None,
    })
}

fn denormal_mode_name(mode: u8) -> &'static str {
    match mode {
        1 => "ieee",
        2 => "preservesign",
        3 => "positivezero",
        4 => "dynamic",
        _ => "",
    }
}

fn denormal_mode_text((output, input): (u8, u8)) -> String {
    let mut text = denormal_mode_name(output).to_string();
    if input != output {
        text.push('|');
        text.push_str(denormal_mode_name(input));
    }
    text
}

fn denormal_fpenv_text(base: (u8, u8), f32_mode: (u8, u8)) -> String {
    if base == f32_mode {
        return denormal_mode_text(base);
    }
    let mut text = String::new();
    if base != (1, 1) {
        text.push_str(&denormal_mode_text(base));
        text.push_str(", ");
    }
    text.push_str("float: ");
    text.push_str(&denormal_mode_text(f32_mode));
    text
}

fn string_attribute_value<'a>(text: &'a str, name: &str) -> Option<Option<&'a str>> {
    let rest = text
        .strip_prefix('"')?
        .strip_prefix(name)?
        .strip_prefix('"')?;
    if rest.is_empty() {
        return Some(None);
    }
    let value = rest
        .strip_prefix('=')?
        .strip_prefix('"')?
        .strip_suffix('"')?;
    Some(Some(value))
}

fn decode_fastmath(bits: u64) -> FastMath {
    let mut flags = FastMath::default();
    if bits & 1 != 0 || bits & 0xfe == 0xfe {
        flags.set("fast");
        return flags;
    }
    for (bit, name) in [
        (1, "nnan"),
        (2, "ninf"),
        (3, "nsz"),
        (4, "arcp"),
        (5, "contract"),
        (6, "afn"),
        (7, "reassoc"),
    ] {
        if bits & (1 << bit) != 0 {
            flags.set(name);
        }
    }
    flags
}

fn upgrade_inline_asm_string(asm: &mut [u8]) {
    const MARKER: &[u8] = b"# marker";
    if !asm.starts_with(b"mov\tfp")
        || !asm
            .windows(b"objc_retainAutoreleaseReturnValue".len())
            .any(|window| window == b"objc_retainAutoreleaseReturnValue")
    {
        return;
    }
    if let Some(position) = asm
        .windows(MARKER.len())
        .position(|window| window == MARKER)
    {
        asm[position] = b';';
    }
}

fn upgrade_debug_expression(version: u64, elements: &[u64]) -> Result<Vec<u64>> {
    const DW_OP_DEREF: u64 = 0x06;
    const DW_OP_CONSTU: u64 = 0x10;
    const DW_OP_MINUS: u64 = 0x1c;
    const DW_OP_PLUS: u64 = 0x22;
    const DW_OP_PLUS_UCONST: u64 = 0x23;
    const DW_OP_BIT_PIECE: u64 = 0x9d;
    const DW_OP_LLVM_FRAGMENT: u64 = 0x1000;

    let mut expr = match version {
        3 => return Ok(elements.to_vec()),
        0..=2 => elements.to_vec(),
        _ => return Err(Error::bitcode("unsupported DIExpression version")),
    };
    if version == 0 && expr.len() >= 3 {
        let index = expr.len() - 3;
        if expr[index] == DW_OP_BIT_PIECE {
            expr[index] = DW_OP_LLVM_FRAGMENT;
        }
    }
    if version <= 1 && expr.first() == Some(&DW_OP_DEREF) {
        let end = if expr.len() >= 3 && expr[expr.len() - 3] == DW_OP_LLVM_FRAGMENT {
            expr.len() - 3
        } else {
            expr.len()
        };
        let deref = expr[0];
        expr.copy_within(1..end, 0);
        expr[end - 1] = deref;
    }
    if version <= 2 {
        let mut upgraded = Vec::with_capacity(expr.len() + 2);
        let mut index = 0;
        while index < expr.len() {
            let op = expr[index];
            let size = match op {
                DW_OP_CONSTU | DW_OP_MINUS | DW_OP_PLUS => 2,
                DW_OP_LLVM_FRAGMENT => 3,
                _ => 1,
            };
            let size = size.min(expr.len() - index);
            let args = &expr[index + 1..index + size];
            match op {
                DW_OP_PLUS => {
                    upgraded.push(DW_OP_PLUS_UCONST);
                    upgraded.extend_from_slice(args);
                }
                DW_OP_MINUS => {
                    upgraded.push(DW_OP_CONSTU);
                    upgraded.extend_from_slice(args);
                    upgraded.push(DW_OP_MINUS);
                }
                _ => {
                    upgraded.push(op);
                    upgraded.extend_from_slice(args);
                }
            }
            index += size;
        }
        expr = upgraded;
    }
    Ok(expr)
}

fn decode_signed(value: u64) -> i64 {
    if value & 1 == 0 {
        (value >> 1) as i64
    } else if value == 1 {
        i64::MIN
    } else {
        -((value >> 1) as i64)
    }
}

/// Legacy debug records complement the magnitude instead of rotating the sign.
fn decode_legacy_signed(value: u64) -> i64 {
    if value & 1 == 0 {
        (value >> 1) as i64
    } else {
        !(value >> 1) as i64
    }
}

fn decode_linkage(value: u64) -> Linkage {
    match value {
        1 | 16 => Linkage::Weak,
        2 => Linkage::Appending,
        3 => Linkage::Internal,
        4 | 18 => Linkage::LinkOnce,
        7 => Linkage::ExternWeak,
        8 => Linkage::Common,
        9 | 13 | 14 => Linkage::Private,
        10 | 17 => Linkage::WeakOdr,
        11 | 19 => Linkage::LinkOnceOdr,
        12 => Linkage::AvailableExternally,
        _ => Linkage::External,
    }
}

fn decode_visibility(value: u64) -> Visibility {
    match value {
        1 => Visibility::Hidden,
        2 => Visibility::Protected,
        _ => Visibility::Default,
    }
}

/// BitcodeReader::parseAlignmentValue: alignments are stored as log2 + 1,
/// with 0 for "none", and an exponent above Value::MaxAlignmentExponent + 1
/// (32 + 1) is an error.
fn decode_align(value: u64) -> Result<Option<u64>> {
    match value {
        0 => Ok(None),
        1..=33 => Ok(Some(1u64 << (value - 1))),
        _ => Err(Error::bitcode("Invalid alignment value")),
    }
}

fn constant_refs(kind: &ConstKind) -> Vec<ConstId> {
    fn push_operand(operand: &Operand, out: &mut Vec<ConstId>) {
        if let OperandKind::Const(id) = operand.kind() {
            out.push(id);
        }
    }
    let mut out = Vec::new();
    match kind {
        ConstKind::Aggregate(elements) => out.extend(elements.iter().copied()),
        ConstKind::Expr(expr) => match expr {
            ConstExpr::Gep(gep) => {
                push_operand(&gep.ptr, &mut out);
                for index in &gep.indices {
                    push_operand(&index.value, &mut out);
                }
            }
            ConstExpr::Cast { value, .. }
            | ConstExpr::DsoLocalEquivalent { value }
            | ConstExpr::NoCfi { value } => {
                push_operand(value, &mut out);
            }
            ConstExpr::Unary { value, .. } => push_operand(value, &mut out),
            ConstExpr::Select {
                cond,
                true_value,
                false_value,
            } => {
                push_operand(cond, &mut out);
                push_operand(true_value, &mut out);
                push_operand(false_value, &mut out);
            }
            ConstExpr::Cmp { lhs, rhs, .. } | ConstExpr::Binary { lhs, rhs, .. } => {
                push_operand(lhs, &mut out);
                push_operand(rhs, &mut out);
            }
            ConstExpr::InsertElement {
                vector,
                value,
                index,
            } => {
                push_operand(vector, &mut out);
                push_operand(value, &mut out);
                push_operand(index, &mut out);
            }
            ConstExpr::ExtractElement { vector, index } => {
                push_operand(vector, &mut out);
                push_operand(index, &mut out);
            }
            ConstExpr::ShuffleVector { lhs, rhs, mask } => {
                push_operand(lhs, &mut out);
                push_operand(rhs, &mut out);
                push_operand(mask, &mut out);
            }
            ConstExpr::Ptrauth { operands } => {
                for operand in operands {
                    push_operand(operand, &mut out);
                }
            }
        },
        _ => {}
    }
    out
}

fn bytes_to_name(bytes: &[u64]) -> String {
    llvm_rust_ir::decode_name_bytes(&bytes.iter().map(|byte| *byte as u8).collect::<Vec<_>>())
}

#[inline]
fn short_value_name_key(bytes: &[u64]) -> Option<u64> {
    if bytes.len() > 7 {
        return None;
    }
    let mut key = (bytes.len() as u64) << 56;
    for (index, &value) in bytes.iter().enumerate() {
        key |= u64::from(value as u8) << (index * 8);
    }
    Some(key)
}

#[inline]
fn name_cache_index(key: u64) -> usize {
    (key.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(23) as usize) & 255
}

#[inline]
fn long_value_name_hash(bytes: &[u64]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &value in bytes {
        hash ^= u64::from(value as u8);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[inline]
fn long_name_cache_index(hash: u64) -> usize {
    (hash.wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(23) as usize) & 127
}

fn bytes_to_utf8(bytes: &[u64]) -> Option<String> {
    let raw: Vec<u8> = bytes.iter().map(|b| *b as u8).collect();
    String::from_utf8(raw).ok()
}

fn decode_cast_op(code: u64) -> Option<CastOp> {
    Some(match code {
        0 => CastOp::Trunc,
        1 => CastOp::ZExt,
        2 => CastOp::SExt,
        3 => CastOp::FPToUI,
        4 => CastOp::FPToSI,
        5 => CastOp::UIToFP,
        6 => CastOp::SIToFP,
        7 => CastOp::FPTrunc,
        8 => CastOp::FPExt,
        9 => CastOp::PtrToInt,
        10 => CastOp::IntToPtr,
        11 => CastOp::BitCast,
        12 => CastOp::AddrSpaceCast,
        13 => CastOp::PtrToAddr,
        _ => return None,
    })
}

fn read_vbr6(bytes: &[u8], bit: &mut usize) -> Result<u64> {
    let mut value = 0u64;
    let mut shift = 0;
    loop {
        if *bit + 6 > bytes.len() * 8 {
            return Err(Error::bitcode("truncated VBR value"));
        }
        let mut chunk = 0u64;
        for index in 0..6 {
            let byte = bytes[*bit / 8];
            let bit_value = (byte >> (*bit % 8)) & 1;
            chunk |= u64::from(bit_value) << index;
            *bit += 1;
        }
        if shift >= 64 {
            return Err(Error::bitcode("VBR value is too large"));
        }
        value |= (chunk & 0x1f) << shift;
        if chunk & 0x20 == 0 {
            return Ok(value);
        }
        shift += 5;
    }
}

/// Replaces each `p<addrspace>` followed by `pointee`'s mangled text in
/// `name` with `p<addrspace>`, as remangling a typed-pointer intrinsic for
/// opaque pointers does. The pointee is matched against the name instead of
/// printing its mangled text: a compact type table can expand to far more
/// text than the name holds.
/// Call sites grouped by callee in one flat vector: one small module with a
/// distinct callee per call would otherwise allocate a `Vec` per callee.
struct CallSites {
    offsets: Vec<u32>,
    sites: Vec<(FuncId, BlockId, InstId)>,
}

impl CallSites {
    fn get(&self, callee: FuncId) -> &[(FuncId, BlockId, InstId)] {
        let start = self.offsets[callee.index()] as usize;
        let end = self.offsets[callee.index() + 1] as usize;
        &self.sites[start..end]
    }
}

fn strip_pointee_suffix(
    types: &llvm_rust_ir::TypeTable,
    name: &mut String,
    addrspace: u32,
    pointee: TypeId,
) {
    let mut prefix_buf = [0u8; 16];
    prefix_buf[0] = b'p';
    let mut digits = [0u8; 10];
    let mut count = 0;
    let mut value = addrspace;
    loop {
        digits[count] = b'0' + (value % 10) as u8;
        count += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    for index in (0..count).rev() {
        prefix_buf[1 + (count - 1 - index)] = digits[index];
    }
    let prefix = std::str::from_utf8(&prefix_buf[..1 + count]).expect("prefix is ASCII");
    let mut search = 0;
    let mut has_match = false;
    while let Some(offset) = name[search..].find(prefix) {
        let after = search + offset + prefix.len();
        if llvm_rust_ir::mangle_type_matches(types, pointee, &name[after..]).is_some() {
            has_match = true;
            break;
        }
        search = after;
    }
    if !has_match {
        return;
    }
    let mut rewritten = String::with_capacity(name.len());
    let mut rest = name.as_str();
    while let Some(offset) = rest.find(prefix) {
        rewritten.push_str(&rest[..offset]);
        let after = offset + prefix.len();
        rewritten.push_str(prefix);
        rest = match llvm_rust_ir::mangle_type_matches(types, pointee, &rest[after..]) {
            Some(len) => &rest[after + len..],
            None => &rest[after..],
        };
    }
    rewritten.push_str(rest);
    *name = rewritten;
}

/// Whether `name` has a `p<digits>` followed by more than a `.`: a pointer
/// suffix that still names its pointee.
fn has_typed_pointer_suffix(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.iter().enumerate().any(|(index, &byte)| {
        if byte != b'p' {
            return false;
        }
        let digits = bytes[index + 1..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        digits > 0
            && bytes
                .get(index + 1 + digits)
                .is_some_and(|&next| next != b'.')
    })
}

/// `Reader::all_ones_answer`: all ones, not all ones, or not known until
/// the constant slot it names is filled.
#[derive(Clone, Copy)]
enum AllOnes {
    Yes,
    No,
    Pending(u32),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_reader(groups: Vec<(u64, u32, Vec<Attribute>)>) -> Reader {
        let mut attr_groups = FastHashMap::default();
        for (id, index, attrs) in groups {
            attr_groups.insert(id, (index, Arc::new(attrs)));
        }
        Reader {
            module: Module::new(),
            strtab: Vec::new(),
            sections: Vec::new(),
            gc_names: Vec::new(),
            module_version: 1,
            old_pointer_elements: HashMap::new(),
            old_type_elements: HashMap::new(),
            old_function_param_pointees: HashMap::new(),
            old_function_ret_pointees: HashMap::new(),
            function_ret_pointees: HashMap::new(),
            old_function_param_types: HashMap::new(),
            old_function_param_types_by_id: HashMap::new(),
            function_param_pointees: HashMap::new(),
            function_param_pointee_presence: Vec::new(),
            old_type_ids: OldTypeIds::default(),
            constant_type_index: None,
            types: Vec::new(),
            forward_structs: FastHashMap::default(),
            all_ones_constants: FastHashMap::default(),
            unfilled_constants: 0..0,
            all_ones_blocked: FastHashMap::default(),
            deferred_bitcasts: FastHashSet::default(),
            pending_bitcast: None,
            values: Vec::new(),
            pending_globals: Vec::new(),
            pending_personalities: Vec::new(),
            pending_prefixes: Vec::new(),
            pending_prologues: Vec::new(),
            pending_block_addresses: Vec::new(),
            block_address_targets: FastHashMap::default(),
            callbr_label_asms: FastHashMap::default(),
            defined_functions: Vec::new(),
            next_body: 0,
            attr_groups,
            attr_group_texts: FastHashMap::default(),
            attr_text_hash_state: RandomState::new(),
            list_attr_groups: FastHashMap::default(),
            attr_has_implicit_section: FastHashMap::default(),
            implicit_section_splits: FastHashMap::default(),
            filled_pointer_attrs: FastHashMap::default(),
            param_needs_fill: FastHashMap::default(),
            fixed_param_attrs: FastHashMap::default(),
            x86_byval_cache: FastHashMap::default(),
            asm_cpu: None,
            layout: String::new(),
            layout_resolved: false,
            asm_features: None,
            attr_lists: Vec::new(),
            debug_info_version: None,
            need_upgrade_to_dgve: false,
            variable_expressions: FastHashMap::default(),
            cu_subprograms: Vec::new(),
            attr_budget: 4096,
            metadata_budget: 4096,
            operand_bundle_tags: Vec::new(),
            sync_scope_names: Vec::new(),
            metadata_ids: Vec::new(),
            metadata_forward_refs: Vec::new(),
            location_ids: FastHashMap::default(),
            metadata_kinds: FastHashMap::default(),
            next_metadata_id: 0,
            next_unnamed: 0,
            slot_symbols: Vec::new(),
            block_slot_symbols: Vec::new(),
            locals_scratch: Vec::new(),
            blocks_scratch: Vec::new(),
            phi_predecessors: PhiPredecessors::default(),
            value_name_cache: [None; 256],
            long_value_name_cache: [None; 128],
            guid_list: Vec::new(),
            saw_guid_list: false,
            saw_module_vst: false,
            summary_modules: Vec::new(),
            summary_module_slots: FastHashMap::default(),
            summary_index: SummaryIndex::default(),
            summary_value_guids: FastHashMap::default(),
            summary_flags: 0,
            summary_stack_ids: Vec::new(),
            saw_module_strtab: false,
            summary_type_ids: Vec::new(),
            summary_type_id_vtables: Vec::new(),
            summary_type_id_vtable_index: FastHashMap::default(),
            function_attr_list_cache: FastHashMap::default(),
            i1: None,
            switch_range_values: 0,
        }
    }

    #[test]
    fn section_and_gc_indices_past_their_tables_are_invalid() {
        let mut reader = test_reader(Vec::new());
        reader.sections.push(Arc::from(".text"));
        reader.gc_names.push("shadow-stack".to_string());
        assert_eq!(reader.section_at(0).expect("none"), None);
        assert_eq!(
            reader.section_at(1).expect("first").as_deref(),
            Some(".text")
        );
        assert_eq!(
            reader.gc_at(1).expect("first").as_deref(),
            Some("shadow-stack")
        );
        for error in [reader.section_at(2).err(), reader.gc_at(2).err()] {
            assert_eq!(error.expect("past the table").message, "Invalid ID");
        }
    }

    #[test]
    fn old_pointees_do_not_depend_on_the_order_slots_were_read() {
        for order in [[0, 1], [1, 0]] {
            let mut reader = test_reader(Vec::new());
            let i8_ty = reader.module.types.int(8);
            let i32_ty = reader.module.types.int(32);
            let ptr = reader.module.types.pointer();
            reader.types = vec![i8_ty, i32_ty, ptr, ptr];
            let elems = [i8_ty, i32_ty];
            for k in order {
                reader.record_old_pointer(2 + k, elems[k]);
            }
            // Each slot keeps its own element type, though both share one
            // opaque type.
            assert_eq!(reader.slot_pointee(2), Some(i8_ty));
            assert_eq!(reader.slot_pointee(3), Some(i32_ty));
        }
    }

    #[test]
    fn a_vector_with_a_late_all_ones_element_bitcasts_to_a_splat() {
        // c0 = i32 -1; c1 = <4 x i32> <c0, c0, c0, c4>; c2, c3 = bitcast c1
        // to <4 x float>; c4 = i32 -1. C++ folds both bitcasts to
        // `splat (float -nan(0x3FFFFF))` once c4 is read.
        let mut reader = test_reader(Vec::new());
        let i32_ty = reader.module.types.int(32);
        let v4 = reader.module.types.vector(i32_ty, 4, false);
        let f32_ty = reader.module.types.float(llvm_rust_ir::FloatKind::Float);
        let vf = reader.module.types.vector(f32_ty, 4, false);
        reader.types = vec![i32_ty, v4, f32_ty, vf];
        let record = |code, operands: Vec<u64>| {
            Item::Record(Record {
                code,
                operands: operands.into(),
                blob: None,
            })
        };
        let block = Block {
            id: CONSTANTS_BLOCK,
            code_len: 4,
            items: vec![
                record(CST_SETTYPE, vec![0]),
                record(CST_INTEGER, vec![3]),
                record(CST_SETTYPE, vec![1]),
                record(CST_AGGREGATE, vec![0, 0, 0, 4]),
                record(CST_SETTYPE, vec![3]),
                record(CST_CE_CAST, vec![11, 1, 1]),
                record(CST_CE_CAST, vec![11, 1, 1]),
                record(CST_SETTYPE, vec![0]),
                record(CST_INTEGER, vec![3]),
            ],
        };
        reader
            .read_constants(&block, true)
            .expect("forward constant reference");
        for raw in [2, 3] {
            let constant = reader.module.constant(ConstId::from_raw(raw));
            assert_eq!(constant.ty, vf);
            assert_eq!(constant.kind, ConstKind::Float(u64::from(u32::MAX)));
        }
    }

    #[test]
    fn a_bitcast_of_a_deferred_bitcast_folds_in_either_record_order() {
        // One chain, i32 -1 -> <2 x i16> -> <4 x i8>, with the integer read
        // last. C++ folds both casts when it materializes them; a second
        // write and read must find nothing left to fold, so both casts fold
        // on the first read, whichever of them comes first.
        let orders: [(&str, Vec<(u64, Vec<u64>)>, u32, u32); 2] = [
            // c0 = bitcast c2 to <2 x i16>; c1 = bitcast c0 to <4 x i8>.
            (
                "source first",
                vec![
                    (CST_SETTYPE, vec![1]),
                    (CST_CE_CAST, vec![11, 0, 2]),
                    (CST_SETTYPE, vec![2]),
                    (CST_CE_CAST, vec![11, 1, 0]),
                ],
                0,
                1,
            ),
            // c0 = bitcast c1 to <4 x i8>; c1 = bitcast c2 to <2 x i16>.
            (
                "user first",
                vec![
                    (CST_SETTYPE, vec![2]),
                    (CST_CE_CAST, vec![11, 1, 1]),
                    (CST_SETTYPE, vec![1]),
                    (CST_CE_CAST, vec![11, 0, 2]),
                ],
                1,
                0,
            ),
        ];
        for (order, casts, halves, bytes) in orders {
            let mut reader = test_reader(Vec::new());
            let i32_ty = reader.module.types.int(32);
            let i16_ty = reader.module.types.int(16);
            let i8_ty = reader.module.types.int(8);
            let v2i16 = reader.module.types.vector(i16_ty, 2, false);
            let v4i8 = reader.module.types.vector(i8_ty, 4, false);
            reader.types = vec![i32_ty, v2i16, v4i8];
            let mut items: Vec<Item> = casts
                .into_iter()
                .chain([(CST_SETTYPE, vec![0]), (CST_INTEGER, vec![3])])
                .map(|(code, operands)| {
                    Item::Record(Record {
                        code,
                        operands: operands.into(),
                        blob: None,
                    })
                })
                .collect();
            let block = Block {
                id: CONSTANTS_BLOCK,
                code_len: 4,
                items: std::mem::take(&mut items),
            };
            reader
                .read_constants(&block, true)
                .unwrap_or_else(|error| panic!("{order}: {error}"));
            let halves = reader.module.constant(ConstId::from_raw(halves));
            assert_eq!(
                (halves.ty, &halves.kind),
                (v2i16, &ConstKind::Int(0xffff)),
                "{order}"
            );
            let bytes = reader.module.constant(ConstId::from_raw(bytes));
            assert_eq!(
                (bytes.ty, &bytes.kind),
                (v4i8, &ConstKind::Int(0xff)),
                "{order}"
            );
        }
    }

    #[test]
    fn a_filled_all_ones_slot_folds_after_a_forward_reference() {
        // v0 = bitcast (v1), read before v1 is; v1 = i32 -1; v2 = bitcast
        // (v1). v0 met v1 as an unfilled slot: that must not be remembered
        // as "not all ones", or v2 would not fold. v0 itself folds once the
        // block is read, as C++ folds a forward reference when it
        // materializes it.
        let mut reader = test_reader(Vec::new());
        let i32_ty = reader.module.types.int(32);
        reader.types = vec![i32_ty];
        let record = |code, operands: Vec<u64>| {
            Item::Record(Record {
                code,
                operands: operands.into(),
                blob: None,
            })
        };
        let block = Block {
            id: CONSTANTS_BLOCK,
            code_len: 4,
            items: vec![
                record(CST_SETTYPE, vec![0]),
                record(CST_CE_CAST, vec![11, 0, 1]),
                record(CST_INTEGER, vec![3]), // -1, as a signed VBR
                record(CST_CE_CAST, vec![11, 0, 1]),
            ],
        };
        reader
            .read_constants(&block, true)
            .expect("forward constant reference");
        for raw in [0, 2] {
            assert_eq!(
                reader.module.constant(ConstId::from_raw(raw)).kind,
                ConstKind::Int(u128::from(u32::MAX))
            );
        }
    }

    #[test]
    fn module_constants_can_reference_later_values() {
        let mut reader = test_reader(Vec::new());
        let ptr_ty = reader.module.types.pointer();
        let i64_ty = reader.module.types.int(64);
        reader.types = vec![ptr_ty, i64_ty];
        let block = Block {
            id: CONSTANTS_BLOCK,
            code_len: 4,
            items: vec![
                Item::Record(Record {
                    code: CST_SETTYPE,
                    operands: vec![0].into(),
                    blob: None,
                }),
                Item::Record(Record {
                    code: CST_SETTYPE,
                    operands: vec![1].into(),
                    blob: None,
                }),
                Item::Record(Record {
                    code: CST_CE_CAST,
                    operands: vec![9, 0, 1].into(),
                    blob: None,
                }),
                Item::Record(Record {
                    code: CST_SETTYPE,
                    operands: vec![0].into(),
                    blob: None,
                }),
                Item::Record(Record {
                    code: CST_NULL,
                    operands: Vec::new().into(),
                    blob: None,
                }),
            ],
        };
        reader
            .read_constants(&block, true)
            .expect("forward constant reference");
        assert_eq!(reader.module.constants.len(), 2);
        let cast = reader.module.constant(ConstId::from_raw(0));
        let ConstKind::Expr(ConstExpr::Cast { op, value }) = &cast.kind else {
            panic!("expected cast, got {:?}", cast.kind);
        };
        assert_eq!(*op, CastOp::PtrToInt);
        assert_eq!(value.kind(), OperandKind::Const(ConstId::from_raw(1)));
        assert_eq!(
            reader.module.constant(ConstId::from_raw(1)).kind,
            ConstKind::Null
        );
    }

    #[test]
    fn a_forward_zero_index_folds_a_bitcode_gep() {
        let mut reader = test_reader(Vec::new());
        let ptr_ty = reader.module.types.pointer();
        let i8_ty = reader.module.types.int(8);
        let i32_ty = reader.module.types.int(32);
        reader.types = vec![ptr_ty, i8_ty, i32_ty];
        let block = Block {
            id: CONSTANTS_BLOCK,
            code_len: 4,
            items: vec![
                Item::Record(Record {
                    code: CST_SETTYPE,
                    operands: vec![0].into(),
                    blob: None,
                }),
                Item::Record(Record {
                    code: CST_CE_GEP,
                    operands: vec![1, 0, 0, 3, 2, 1].into(),
                    blob: None,
                }),
                Item::Record(Record {
                    code: CST_SETTYPE,
                    operands: vec![2].into(),
                    blob: None,
                }),
                Item::Record(Record {
                    code: CST_CE_CAST,
                    operands: vec![11, 2, 2].into(),
                    blob: None,
                }),
                Item::Record(Record {
                    code: CST_SETTYPE,
                    operands: vec![2].into(),
                    blob: None,
                }),
                Item::Record(Record {
                    code: CST_NULL,
                    operands: Vec::new().into(),
                    blob: None,
                }),
                Item::Record(Record {
                    code: CST_SETTYPE,
                    operands: vec![0].into(),
                    blob: None,
                }),
                Item::Record(Record {
                    code: CST_NULL,
                    operands: Vec::new().into(),
                    blob: None,
                }),
            ],
        };
        reader
            .read_constants(&block, true)
            .expect("forward zero GEP index");
        reader.module.fold_trivial_constants();
        assert_eq!(
            reader.module.constant(ConstId::from_raw(0)).kind,
            ConstKind::Null,
            "GEP was not folded through its later zero index"
        );
    }

    fn attr(value: &str) -> Attribute {
        Attribute(value.to_string())
    }

    fn attr_list_record(groups: &[u64]) -> Record {
        Record {
            code: PARAMATTR_CODE_ENTRY,
            operands: groups.to_vec().into(),
            blob: None,
        }
    }

    #[test]
    fn function_local_constants_reserve_distinct_slots() {
        let mut reader = test_reader(Vec::new());
        let i64_ty = reader.module.types.int(64);
        reader.types.push(i64_ty);
        let block = Block {
            id: CONSTANTS_BLOCK,
            code_len: 0,
            items: vec![
                Item::Record(Record {
                    code: CST_SETTYPE,
                    operands: vec![0].into(),
                    blob: None,
                }),
                Item::Record(Record {
                    code: CST_INTEGER,
                    operands: vec![2].into(),
                    blob: None,
                }),
                Item::Record(Record {
                    code: CST_INTEGER,
                    operands: vec![4].into(),
                    blob: None,
                }),
            ],
        };
        let ids = reader
            .read_function_constants(&block, 0)
            .expect("read local constants");
        assert_eq!(ids.len(), 2);
        assert_ne!(ids[0], ids[1]);
        assert_eq!(reader.module.constant(ids[0]).kind, ConstKind::Int(1));
        assert_eq!(reader.module.constant(ids[1]).kind, ConstKind::Int(2));
    }

    #[test]
    fn reads_triple_before_decoding_aarch64_memory_groups() {
        let group = Block {
            id: PARAMATTR_GROUP_BLOCK,
            code_len: 0,
            items: vec![Item::Record(Record {
                code: PARAMATTR_GRP_CODE_ENTRY,
                operands: vec![1, u64::from(u32::MAX), 1, 86, (2u64 << 56) | 0x504].into(),
                blob: None,
            })],
        };
        let triple = Record {
            code: MODULE_TRIPLE,
            operands: b"aarch64-unknown-linux-gnu"
                .iter()
                .map(|byte| u64::from(*byte))
                .collect(),
            blob: None,
        };
        let block = Block {
            id: MODULE_BLOCK,
            code_len: 0,
            items: vec![Item::Block(group), Item::Record(triple)],
        };
        let mut reader = test_reader(Vec::new());
        reader.read_module(block).expect("read module");
        assert_eq!(
            reader.attr_groups[&1].1.as_ref(),
            &[attr("memory(inaccessiblemem: read, target_mem: read)")]
        );
    }

    #[test]
    fn identical_decoded_groups_share_one_printed_group() {
        let mut reader = test_reader(vec![
            (1, u32::MAX, vec![attr("nounwind")]),
            (2, u32::MAX, vec![attr("nounwind")]),
        ]);
        let first = Arc::clone(&reader.attr_groups[&1].1);
        let second = Arc::clone(&reader.attr_groups[&2].1);
        let first_group = reader.attribute_group(&first).expect("first group");
        let second_group = reader.attribute_group(&second).expect("second group");
        assert_eq!(first_group, second_group);
        assert_eq!(reader.module.attr_groups().len(), 1);
    }

    #[test]
    fn a_repeated_group_after_a_merge_restores_its_value() {
        let mut reader = test_reader(vec![
            (1, 1, vec![attr("align 8")]),
            (2, 1, vec![attr("align 32")]),
        ]);
        let block = Block {
            id: PARAMATTR_BLOCK,
            code_len: 0,
            items: vec![Item::Record(attr_list_record(&[1, 2, 1]))],
        };
        reader.read_attr_lists(&block).expect("read attr lists");
        let list = reader.attribute_list(1).expect("attribute list");
        let arg = list
            .iter()
            .find(|(index, _)| *index == 1)
            .expect("argument attributes");
        assert_eq!(arg.1.as_ref(), &[attr("align 8")]);
    }

    #[test]
    fn a_cyclic_aggregate_is_not_all_ones() {
        let mut reader = test_reader(Vec::new());
        let i32_ty = reader.module.types.int(32);
        let aggregate_ty = reader.module.types.array(i32_ty, 1);
        let first = reader.module.add_constant_slot(aggregate_ty);
        let second = reader.module.add_constant_slot(aggregate_ty);
        reader.module.constants[first] =
            Constant::new(aggregate_ty, ConstKind::Aggregate(vec![second]));
        reader.module.constants[second] =
            Constant::new(aggregate_ty, ConstKind::Aggregate(vec![first]));
        assert!(!reader.constant_is_all_ones(first));
        assert!(!reader.constant_is_all_ones(second));
    }

    #[test]
    fn merges_repeated_slots_and_shares_repeated_groups() {
        let mut reader = test_reader(vec![
            (1, 1, vec![attr("align 8"), attr("noundef")]),
            (2, 1, vec![attr("align 16")]),
            (3, u32::MAX, vec![attr("nounwind")]),
        ]);
        let block = Block {
            id: PARAMATTR_BLOCK,
            code_len: 0,
            items: vec![
                Item::Record(attr_list_record(&[1, 2, 3])),
                Item::Record(attr_list_record(&[3, 3])),
            ],
        };
        reader.read_attr_lists(&block).expect("read attr lists");

        let first = reader.attribute_list(1).expect("first list");
        assert_eq!(first.len(), 2);
        let arg = first
            .iter()
            .find(|(index, _)| *index == 1)
            .expect("arg attrs");
        assert_eq!(arg.1.as_ref(), &[attr("align 16"), attr("noundef")]);
        let function = first
            .iter()
            .find(|(index, _)| *index == u32::MAX)
            .expect("function attrs");
        assert!(Arc::ptr_eq(&function.1, &reader.attr_groups[&3].1));

        let second = reader.attribute_list(2).expect("second list");
        assert_eq!(second.len(), 1);
        assert!(Arc::ptr_eq(&second[0].1, &reader.attr_groups[&3].1));
    }

    #[test]
    fn extended_shuffle_accepts_forward_mask_slot() {
        let mut reader = test_reader(Vec::new());
        let i32_ty = reader.module.types.int(32);
        let input_ty = reader.module.types.vector(i32_ty, 4, true);
        let result_ty = reader.module.types.vector(i32_ty, 8, true);
        let lhs = reader.module.add_constant_slot(input_ty);
        let rhs = reader.module.add_constant_slot(input_ty);
        let mask = reader.module.add_constant_slot(result_ty);
        reader.types.push(input_ty);

        let record = Record {
            code: CST_CE_SHUFVEC_EX,
            operands: vec![0, 100, 101, 102].into(),
            blob: None,
        };
        let (kind, pending) = reader
            .read_constant_kind_with_locals(
                CST_CE_SHUFVEC_EX,
                result_ty,
                &record,
                Some(&[lhs, rhs, mask]),
                100,
            )
            .expect("read extended shuffle with forward mask");
        assert!(pending.is_none());
        let ConstKind::Expr(ConstExpr::ShuffleVector { lhs, rhs, mask }) = kind else {
            panic!("expected shufflevector constant expression");
        };
        assert_eq!(lhs.ty, input_ty);
        assert_eq!(rhs.ty, input_ty);
        assert_eq!(mask.ty, result_ty);
    }

    #[test]
    fn malformed_constant_expression_records_return_errors() {
        let mut reader = test_reader(Vec::new());
        let ptr = reader.module.types.pointer();
        reader.types.push(ptr);

        let cases = [
            (
                CST_CE_CAST,
                Vec::new(),
                "invalid cast constant expression record",
            ),
            (
                CST_CE_CAST,
                vec![99, 0, 0],
                "unknown cast constant expression opcode",
            ),
            (
                CST_CE_GEP,
                Vec::new(),
                "invalid getelementptr constant expression record",
            ),
            (
                CST_CE_GEP,
                vec![0, 0],
                "invalid getelementptr constant expression record",
            ),
            (
                CST_CE_GEP,
                vec![0, 0, 0, 0, 0],
                "invalid getelementptr constant expression record",
            ),
            (
                CST_CE_GEP,
                vec![0, 8, 0, 0, 0, 0],
                "unsupported getelementptr constant expression flags",
            ),
        ];
        for (code, operands, needle) in cases {
            let record = Record {
                code,
                operands: operands.into(),
                blob: None,
            };
            let error = reader
                .read_constant_kind(code, ptr, &record)
                .expect_err("malformed constant expression must fail");
            assert!(error.message.contains(needle), "{code}: {error}");
        }
    }

    #[test]
    fn alignment_codes_are_range_checked() {
        // BitcodeReader::parseAlignmentValue: exponents up to
        // MaxAlignmentExponent + 1 (33) are valid, larger ones are errors.
        assert_eq!(decode_align(0).unwrap(), None);
        assert_eq!(decode_align(1).unwrap(), Some(1));
        assert_eq!(decode_align(4).unwrap(), Some(8));
        assert_eq!(decode_align(33).unwrap(), Some(1 << 32));
        for invalid in [34, 65, u64::MAX] {
            let error = decode_align(invalid).expect_err("out of range");
            assert!(
                error.to_string().contains("Invalid alignment value"),
                "{error}"
            );
        }
    }

    #[test]
    fn rejects_out_of_range_local_value() {
        let mut reader = test_reader(Vec::new());
        let mut state = FuncState {
            id: FuncId::from_raw(0),
            base: 10,
            next_value: 10,
            value_limit: 11,
            locals: Vec::new(),
            blocks: Vec::new(),
            current_block: 0,
            deferred_phis: Vec::new(),
            pending_bundles: Vec::new(),
            last_debug_loc: None,
            type_ids: FastHashMap::default(),
            result_type_id: NO_TYPE_ID,
        };
        let error = reader
            .resolve_value(&mut state, 0)
            .expect_err("value below the function base must fail");
        assert!(error.message.contains("outside the function value range"));

        let error = reader
            .resolve_value(&mut state, 100)
            .expect_err("value above the function limit must fail");
        assert!(error.message.contains("outside the function value range"));
    }

    #[test]
    fn malformed_va_arg_record_returns_error() {
        let mut reader = test_reader(Vec::new());
        let mut state = FuncState {
            id: FuncId::from_raw(0),
            base: 0,
            next_value: 1,
            value_limit: 2,
            locals: Vec::new(),
            blocks: Vec::new(),
            current_block: 0,
            deferred_phis: Vec::new(),
            pending_bundles: Vec::new(),
            last_debug_loc: None,
            type_ids: FastHashMap::default(),
            result_type_id: NO_TYPE_ID,
        };
        let record = Record {
            code: FUNC_INST_VAARG,
            operands: vec![0, 1].into(),
            blob: None,
        };
        let error = reader
            .decode_instruction(&record, 1, &mut state)
            .expect_err("short va_arg record must fail");
        assert!(error.message.contains("invalid va_arg record"), "{error}");
    }

    #[test]
    fn legacy_cmpxchg_binds_scalar_result() {
        let mut reader = test_reader(Vec::new());
        reader.module =
            llvm_rust_ir::parse_module("define i32 @f(ptr %p) {\nentry:\n  ret i32 0\n}\n")
                .expect("parse function");
        let fid = reader
            .module
            .functions
            .iter()
            .next()
            .map(|(id, _)| id)
            .expect("function");
        let block = reader.module.functions[fid]
            .blocks_in_order()
            .next()
            .map(|(id, _)| id)
            .expect("entry block");
        let i32_ty = reader.module.types.int(32);
        let zero = reader.module.const_int(i32_ty, 0);
        let one = reader.module.const_int(i32_ty, 1);
        let mut state = FuncState {
            id: fid,
            base: 0,
            next_value: 3,
            value_limit: 4,
            locals: vec![
                LocalRef::Local(0),
                LocalRef::Constant(zero),
                LocalRef::Constant(one),
            ],
            blocks: vec![block],
            current_block: 0,
            deferred_phis: Vec::new(),
            pending_bundles: Vec::new(),
            last_debug_loc: None,
            type_ids: FastHashMap::default(),
            result_type_id: NO_TYPE_ID,
        };
        let record = Record {
            code: FUNC_INST_CMPXCHG_OLD,
            operands: vec![3, 2, 1, 0, 6, 0, 6].into(),
            blob: None,
        };
        reader
            .read_instruction(&record, &mut state)
            .expect("legacy cmpxchg");
        assert_eq!(state.next_value, 4);
        let LocalRef::Local(result) = state.locals[3] else {
            panic!("legacy cmpxchg result slot is not a local");
        };
        let function = &reader.module.functions[fid];
        assert_eq!(function.local_type(result), i32_ty);
        let extract = *function.blocks[block].insts.last().expect("extractvalue");
        assert!(matches!(
            function.insts[extract].kind,
            InstKind::ExtractValue { .. }
        ));
        assert_eq!(function.inst_result(extract), Some(result));
    }

    #[test]
    fn short_element_records_return_errors() {
        let mut reader = test_reader(Vec::new());
        let mut state = FuncState {
            id: FuncId::from_raw(0),
            base: 0,
            next_value: 1,
            value_limit: 2,
            locals: Vec::new(),
            blocks: Vec::new(),
            current_block: 0,
            deferred_phis: Vec::new(),
            pending_bundles: Vec::new(),
            last_debug_loc: None,
            type_ids: FastHashMap::default(),
            result_type_id: NO_TYPE_ID,
        };
        for code in [
            FUNC_INST_EXTRACTVAL,
            FUNC_INST_INSERTVAL,
            FUNC_INST_EXTRACTELT,
            FUNC_INST_INSERTELT,
            FUNC_INST_SHUFFLEVEC,
            FUNC_INST_FREEZE,
            FUNC_INST_LOADATOMIC,
            FUNC_INST_STOREATOMIC,
            FUNC_INST_ATOMICRMW,
            FUNC_INST_CMPXCHG,
            FUNC_INST_ATOMICRMW_OLD,
            FUNC_INST_CMPXCHG_OLD,
        ] {
            let record = Record {
                code,
                operands: Vec::new().into(),
                blob: None,
            };
            let error = reader
                .decode_instruction(&record, 1, &mut state)
                .expect_err("short record must fail");
            assert!(
                error.message.contains("missing instruction operand"),
                "{code}: {error}"
            );
        }
        let record = Record {
            code: FUNC_INST_EXTRACTVAL,
            operands: vec![0].into(),
            blob: None,
        };
        let error = reader
            .decode_aggregate_indices(&record, 1)
            .expect_err("empty aggregate path must fail");
        assert!(error.message.contains("at least one index"), "{error}");

        let record = Record {
            code: FUNC_INST_FENCE,
            operands: Vec::new().into(),
            blob: None,
        };
        let error = reader
            .decode_instruction(&record, 1, &mut state)
            .expect_err("short fence record must fail");
        assert!(error.message.contains("invalid fence record"), "{error}");
    }
    #[test]
    fn rejects_cyclic_constants() {
        let mut reader = test_reader(Vec::new());
        let ty = reader.module.types.pointer();
        let id = reader.module.add_constant_slot(ty);
        reader.module.constants[id] = Constant::new(
            ty,
            ConstKind::Expr(ConstExpr::Cast {
                op: CastOp::BitCast,
                value: Operand::constant(ty, id),
            }),
        );
        let error = reader
            .validate_constant_cycles()
            .expect_err("self-referential constant must fail");
        assert!(error.message.contains("cyclic constant"), "{error}");
    }

    #[test]
    fn rejects_malformed_blockaddress_record() {
        let mut reader = test_reader(Vec::new());
        let ty = reader.module.types.pointer();
        let record = Record {
            code: CST_BLOCKADDRESS,
            operands: vec![0, 1].into(),
            blob: None,
        };
        reader
            .read_constant_kind(CST_BLOCKADDRESS, ty, &record)
            .expect_err("blockaddress without a block must fail");
    }
    #[test]
    fn accepts_empty_metadata_attachment_blocks() {
        let mut reader = test_reader(Vec::new());
        let ret = reader.module.types.void();
        let ty = reader.module.types.function(ret, Vec::new(), false);
        let symbol = reader.module.intern("f");
        let id = reader.module.add_function(Function::new(symbol, ty));
        reader.defined_functions.push(id);
        let block = Block {
            id: FUNCTION_BLOCK,
            code_len: 0,
            items: vec![Item::Block(Block {
                id: METADATA_ATTACHMENT_BLOCK,
                code_len: 0,
                items: Vec::new(),
            })],
        };
        reader
            .read_body(&block)
            .expect("empty metadata attachment blocks are valid");
    }

    #[test]
    fn rejects_oversized_metadata_string_count() {
        let mut reader = test_reader(Vec::new());
        let record = Record {
            code: METADATA_STRINGS,
            operands: vec![1000, 0].into(),
            blob: Some(Vec::new().into_boxed_slice()),
        };
        let error = reader
            .read_metadata_strings(&record)
            .expect_err("oversized string count must fail");
        assert!(error.message.contains("length table"), "{error}");
    }

    #[test]
    fn metadata_bulk_strings_preserve_bytes() {
        let mut reader = test_reader(Vec::new());
        let record = Record {
            code: METADATA_STRINGS,
            operands: vec![1, 1].into(),
            blob: Some(vec![0x01, 0xff].into_boxed_slice()),
        };
        reader
            .read_metadata_strings(&record)
            .expect("read bulk metadata string");
        let id = reader.metadata_slot(1).expect("metadata slot");
        let Metadata::String(bytes) = reader.module.metadata(id) else {
            panic!("expected metadata string");
        };
        assert_eq!(bytes.as_ref(), &[0xff]);
    }

    #[test]
    fn metadata_call_ids_decode_to_one_based_slots() {
        let mut reader = test_reader(Vec::new());
        let first = reader
            .push_metadata(Metadata::String(Arc::from(&b"a"[..])))
            .expect("first metadata");
        let second = reader
            .push_metadata(Metadata::String(Arc::from(&b"b"[..])))
            .expect("second metadata");

        let mut operands = crate::bitstream::Operands::new();
        operands.push(10);
        let record = Record {
            code: 0,
            operands,
            blob: None,
        };
        let (operand, next) = reader
            .decode_metadata_value(&record, 0, 10)
            .expect("decode first metadata argument");
        assert!(matches!(operand.kind(), OperandKind::Metadata(id) if id == first));
        assert_eq!(next, 1);

        let mut operands = crate::bitstream::Operands::new();
        operands.push(9);
        let record = Record {
            code: 0,
            operands,
            blob: None,
        };
        let (operand, next) = reader
            .decode_metadata_value(&record, 0, 10)
            .expect("decode second metadata argument");
        assert!(matches!(operand.kind(), OperandKind::Metadata(id) if id == second));
        assert_eq!(next, 1);
    }

    #[test]
    fn function_metadata_ids_restart_after_each_body() {
        let mut reader = test_reader(Vec::new());
        let first = reader
            .push_metadata(Metadata::String(Arc::from(b"type_a".as_slice())))
            .expect("first function metadata");
        assert_eq!(reader.metadata_slot(1).expect("first slot"), first);
        reader.reset_function_metadata(0);
        assert!(reader.metadata_ids.is_empty());
        let second = reader
            .push_metadata(Metadata::String(Arc::from(b"type_b".as_slice())))
            .expect("second function metadata");
        assert_ne!(first, second);
        assert_eq!(reader.metadata_slot(1).expect("second slot"), second);
    }

    #[test]
    fn upgrades_old_debug_expression_versions() {
        assert_eq!(
            upgrade_debug_expression(2, &[0x22, 4]).expect("version 2 plus"),
            vec![0x23, 4]
        );
        assert_eq!(
            upgrade_debug_expression(2, &[0x1c, 4]).expect("version 2 minus"),
            vec![0x10, 4, 0x1c]
        );
        assert_eq!(
            upgrade_debug_expression(1, &[0x06, 0x22, 4]).expect("version 1 deref"),
            vec![0x23, 4, 0x06]
        );
        assert_eq!(
            upgrade_debug_expression(1, &[0x06, 0x10, 8, 0x1000, 0, 32])
                .expect("version 1 deref before fragment"),
            vec![0x10, 8, 0x06, 0x1000, 0, 32]
        );
        assert_eq!(
            upgrade_debug_expression(0, &[0x06, 0x9d, 0, 32]).expect("version 0 fragment"),
            vec![0x06, 0x1000, 0, 32]
        );
        assert!(upgrade_debug_expression(4, &[]).is_err());
    }

    #[test]
    fn memprof_summary_counts_are_validated_before_allocation() {
        fn record(code: u64, values: &[u64]) -> Record {
            let mut operands = crate::bitstream::Operands::new();
            for value in values {
                operands.push(*value);
            }
            Record {
                code,
                operands,
                blob: None,
            }
        }

        for malformed in [
            record(FS_COMBINED_CALLSITE_INFO, &[0, u64::MAX, 0]),
            record(FS_COMBINED_ALLOC_INFO, &[u64::MAX, 0]),
            record(FS_COMBINED_ALLOC_INFO, &[1, 0, 0, u64::MAX]),
        ] {
            let block = Block {
                id: 0,
                code_len: 0,
                items: vec![
                    Item::Record(record(FS_VERSION, &[13])),
                    Item::Record(malformed),
                ],
            };
            let mut reader = test_reader(Vec::new());
            assert!(
                reader.read_summary(&block, true).is_err(),
                "summary counts must be rejected"
            );
        }
    }

    fn block_of(records: &[(u64, &[u64])]) -> Block {
        Block {
            id: 0,
            code_len: 0,
            items: records
                .iter()
                .map(|&(code, operands)| {
                    Item::Record(Record {
                        code,
                        operands: operands.to_vec().into(),
                        blob: None,
                    })
                })
                .collect(),
        }
    }

    /// The name of each entry of a module's summary, and how many summaries it
    /// has.
    fn summary_entries(module: &Module) -> Vec<(Option<&str>, usize)> {
        let summary = module.summary.as_ref().expect("summary");
        let entries = summary.entries.iter();
        entries
            .map(|entry| {
                let name = entry.name.map(|name| module.name(name));
                (name, entry.summaries.len())
            })
            .collect()
    }

    #[test]
    fn summary_blocks_of_a_module_add_to_one_index() {
        // C++ gives every summary block the module's one index: `setFlags`
        // only sets bits, the block counts add up, a later block keeps the
        // entries of an earlier one, and a global gets its entry at its own
        // record, so also one between or after the blocks.
        let mut reader = test_reader(Vec::new());
        reader.module = llvm_rust_ir::parse_module(
            "@a = global i32 0\n@b = global i32 0\n@c = global i32 0\n@d = global i32 0\n",
        )
        .expect("parse globals");
        let mut globals = reader
            .module
            .globals
            .iter()
            .map(|(id, _)| ValueRef::Global(id))
            .collect::<Vec<_>>()
            .into_iter();
        for (value, count, flags) in [(0, 2, 8), (1, 3, 0x200)] {
            reader.values.extend(globals.next());
            // [value, flags, variable flags, references...]
            let block = block_of(&[
                (FS_VERSION, &[13]),
                (FS_FLAGS, &[flags]),
                (FS_PERMODULE_GLOBALVAR_INIT_REFS, &[value, 0, 0]),
                (FS_BLOCK_COUNT, &[count]),
            ]);
            reader.read_summary(&block, false).expect("read summary");
        }
        reader.values.extend(globals);
        reader.finish_summary().expect("finish the summary");
        let summary = reader.module.summary.as_ref().expect("summary");
        assert_eq!(summary.block_count, 5);
        assert_eq!(summary.flags, 0x208);
        assert_eq!(
            summary_entries(&reader.module),
            [
                (Some("a"), 1),
                (Some("b"), 1),
                (Some("c"), 0),
                (Some("d"), 0)
            ]
        );
    }

    #[test]
    fn summary_guid_records_make_entries_without_a_name() {
        // `getOrInsertValueInfo(RefGUID)`, in the summary of a module too: for
        // a value the module does not have, and for one that it names.
        let mut reader = test_reader(Vec::new());
        reader.module = llvm_rust_ir::parse_module("@a = global i32 0\n").expect("parse global");
        let (global, _) = reader.module.globals.iter().next().expect("global");
        reader.values.push(ValueRef::Global(global));
        let block = block_of(&[
            (FS_VERSION, &[13]),
            (FS_VALUE_GUID, &[5, 0, 77]),
            (FS_VALUE_GUID, &[0, 0, 99]),
            (FS_PERMODULE_GLOBALVAR_INIT_REFS, &[0, 0, 0, 5]),
        ]);
        reader.read_summary(&block, false).expect("read summary");
        reader.finish_summary().expect("finish the summary");
        assert_eq!(
            summary_entries(&reader.module),
            [(Some("a"), 0), (None, 0), (None, 1)]
        );
        let entries = &reader.module.summary.as_ref().expect("summary").entries;
        assert_eq!((entries[1].guid, entries[2].guid), (77, 99));
    }

    #[test]
    fn a_summary_of_an_unknown_module_stays_unknown() {
        // C++ prints the slot of a module path it does not find: -1.
        let mut reader = test_reader(Vec::new());
        reader.summary_modules = ["z.o", "a.o"]
            .map(|path| SummaryModule {
                path: path.to_string(),
                ..SummaryModule::default()
            })
            .to_vec();
        reader.summary_module_slots = FastHashMap::from_iter([(0, 0), (1, 1)]);
        let block = block_of(&[
            (FS_VERSION, &[13]),
            (FS_VALUE_GUID, &[0, 0, 7]),
            (FS_COMBINED_GLOBALVAR_INIT_REFS, &[0, 42, 0, 0]),
            (FS_COMBINED_GLOBALVAR_INIT_REFS, &[0, 0, 0, 0]),
        ]);
        reader.read_summary(&block, true).expect("read summary");
        reader.finish_summary().expect("finish the summary");
        let printed = llvm_rust_ir::print_module(&reader.module);
        assert!(printed.contains("variable: (module: ^-1, "), "{printed}");
        assert!(printed.contains("variable: (module: ^1, "), "{printed}");
    }

    #[test]
    fn a_module_symbol_table_names_globals_and_functions_only() {
        // `recordValue`: the name of a constant has no effect, and a value
        // that the module does not have is an error.
        let mut reader = test_reader(Vec::new());
        reader.module = llvm_rust_ir::parse_module("@0 = global i32 0\n").expect("parse global");
        let (global, _) = reader.module.globals.iter().next().expect("global");
        let i32_ty = reader.module.types.int(32);
        let constant = reader.module.const_int(i32_ty, 0);
        reader.values = vec![ValueRef::Global(global), ValueRef::Constant(constant)];
        let entry = |value| block_of(&[(VST_ENTRY, &[value, u64::from(b'x')])]);
        reader.read_module_vst(&entry(1)).expect("name a constant");
        assert!(reader.module.is_unnamed_global(global));
        let error = reader.read_module_vst(&entry(2)).expect_err("no value 2");
        assert!(error.message.contains("Invalid record"), "{error}");
        reader.read_module_vst(&entry(0)).expect("name the global");
        assert_eq!(reader.module.name(reader.module.globals[global].name), "x");
    }

    /// The number of cases an old switch on an integer of `bits` bits gets
    /// from one case for the range from `low` to `high`.
    fn old_switch_range(bits: u32, low: u64, high: u64) -> Result<usize> {
        let mut reader = test_reader(Vec::new());
        reader.module = llvm_rust_ir::parse_module("define void @f() {\n  ret void\n}\n")
            .expect("parse function");
        let (id, function) = reader.module.functions.iter().next().expect("function");
        let blocks = function.blocks_in_order().map(|(id, _)| id).collect();
        let ty = reader.module.types.int(bits);
        reader.types.push(ty);
        let condition = reader.module.const_int(ty, 0);
        reader.values.push(ValueRef::Constant(condition));
        let mut state = FuncState {
            id,
            base: 1,
            next_value: 1,
            value_limit: 1,
            locals: Vec::new(),
            blocks,
            current_block: 0,
            deferred_phis: Vec::new(),
            pending_bundles: Vec::new(),
            last_debug_loc: None,
            type_ids: FastHashMap::default(),
            result_type_id: NO_TYPE_ID,
        };
        // Magic, type, condition, default, one case of one item that is no
        // single value: low, high; the case's block.
        let record = Record {
            code: FUNC_INST_SWITCH,
            operands: vec![0x4b5 << 16, 0, 1, 0, 1, 1, 0, low << 1, high << 1, 0].into(),
            blob: None,
        };
        match reader.decode_old_switch(&record, 1, &mut state)?.0 {
            InstKind::Switch { cases, .. } => Ok(cases.len()),
            _ => panic!("expected a switch"),
        }
    }

    #[test]
    fn old_switch_ranges_are_bounded() {
        assert_eq!(old_switch_range(32, 0, 3).expect("a small range"), 4);
        // divergence D-0024
        let error = old_switch_range(32, 0, u64::from(u32::MAX)).expect_err("a huge range");
        assert!(error.message.contains("too large"), "{error}");
        // The last value is the largest of the type, where C++ starts again
        // at 0.
        assert_eq!(old_switch_range(8, 255, 255).expect("one value"), 1);
        assert_eq!(old_switch_range(8, 0, 255).expect("every value"), 256);
    }

    #[test]
    fn vector_type_records_need_a_length_and_an_element() {
        let record = |operands: Vec<u64>| Record {
            code: TYPE_VECTOR,
            operands: operands.into(),
            blob: None,
        };
        let mut reader = test_reader(Vec::new());
        let error = reader
            .read_type(TYPE_VECTOR, &record(vec![0, 0]))
            .expect_err("zero lanes");
        assert!(
            error.to_string().contains("Invalid vector length"),
            "{error}"
        );
        let error = reader
            .read_type(TYPE_VECTOR, &record(vec![4]))
            .expect_err("no element type");
        assert!(
            error.to_string().contains("Invalid vector type record"),
            "{error}"
        );
    }

    #[test]
    fn release_callback_runs_during_decode() {
        let source = "define i32 @f() {\nentry:\n  ret i32 0\n}\n";
        let mut module = llvm_rust_ir::parse_module(source).expect("parse");
        let bytes = crate::write_bitcode(&mut module).expect("write");
        let mut calls = 0;
        let decoded = read_bitcode_with_release(&bytes, |_| calls += 1).expect("decode");
        assert!(calls > 0);
        assert_eq!(decoded.functions.len(), 1);
    }

    #[test]
    fn legacy_debug_signed_encodings_complement_the_magnitude() {
        assert_eq!(decode_legacy_signed(0), 0);
        assert_eq!(decode_legacy_signed(1), -1);
        assert_eq!(decode_legacy_signed(2), 1);
        assert_eq!(decode_legacy_signed(u64::MAX), i64::MIN);
    }

    #[test]
    fn legacy_subrange_and_enumerator_values_use_legacy_encoding() {
        let mut reader = test_reader(Vec::new());
        for (word, expected) in [(u64::MAX, i64::MIN), (1, -1), (0, 0)] {
            let id = reader
                .debug_legacy_signed_metadata(word)
                .expect("decode legacy lower bound");
            let Metadata::Value { value, .. } = reader.module.metadata(id) else {
                panic!("legacy lower bound is not a value");
            };
            let value = match &reader.module.constant(*value).kind {
                ConstKind::Int(value) => *value,
                _ => panic!("legacy lower bound is not an integer"),
            };
            assert_eq!(value as i64, expected);
        }

        for (word, expected) in [(u64::MAX, i64::MIN), (1, -1)] {
            let mut operands = crate::bitstream::Operands::new();
            operands.push(0);
            operands.push(word);
            operands.push(0);
            let record = Record {
                code: METADATA_ENUMERATOR,
                operands,
                blob: None,
            };
            reader
                .read_debug_enumerator(&record)
                .expect("read legacy enumerator");
            let value = reader
                .module
                .metadata
                .iter()
                .filter_map(|(_, metadata)| {
                    let Metadata::Debug(node) = metadata else {
                        return None;
                    };
                    let DebugKind::Enumerator { value, .. } = &node.kind else {
                        return None;
                    };
                    Some(*value as i64)
                })
                .last()
                .expect("legacy enumerator metadata");
            assert_eq!(value, expected);
        }
    }
    #[test]
    fn legacy_subrange_zero_lower_bound_is_explicit() {
        let mut reader = test_reader(Vec::new());
        let mut operands = crate::bitstream::Operands::new();
        operands.push(0);
        operands.push(4);
        operands.push(0);
        let record = Record {
            code: METADATA_SUBRANGE,
            operands,
            blob: None,
        };
        reader
            .read_debug_subrange(&record, false)
            .expect("read legacy subrange");
        let (lower_bound, is_zero) = reader
            .module
            .metadata
            .iter()
            .filter_map(|(_, metadata)| {
                let Metadata::Debug(node) = metadata else {
                    return None;
                };
                let DebugKind::Subrange { lower_bound, .. } = &node.kind else {
                    return None;
                };
                let lower_bound = (*lower_bound)?;
                let Metadata::Value { value, .. } = reader.module.metadata(lower_bound) else {
                    return None;
                };
                let value = match &reader.module.constant(*value).kind {
                    ConstKind::Int(value) => *value,
                    _ => return None,
                };
                Some((true, value == 0))
            })
            .last()
            .expect("legacy subrange metadata");
        assert!(lower_bound && is_zero);
    }
}
