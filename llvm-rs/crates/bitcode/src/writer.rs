//! LLVM bitcode writer for the Track B IR subset.

use llvm_rust_ir::debug::{DebugKind, DebugLocation, DebugNode, DebugRecord, DebugRecordKind};
use llvm_rust_ir::inst::alignment_value;
use llvm_rust_ir::summary::{
    GlobalSummary, ImportType, ModuleSummary, RefKind, SummaryFlags, SummaryKind, TypeIdSummary,
    ValueSummary,
};
use llvm_rust_ir::ty::write_type;
use llvm_rust_ir::{
    Attribute, BinOp, BlockId, CallData, CastOp, CmpXchgData, ConstExpr, ConstId, ConstKind,
    DEBUG_LOC_KIND, FastMath, FcmpPred, FuncId, Function, GepExpr, GlobalId, GlobalKind, IcmpPred,
    InlineAsmData, InsertValueData, InstId, InstKind, Instruction, IntFlags, Linkage, Metadata,
    MetadataAttachment, MetadataId, MetadataOperand, Module, Operand, OperandKind, TailKind, Type,
    TypeId, UseListOrder, UseListTarget, Visibility,
};
use llvm_rust_support::{
    ClearForReuse, Error, FastHashMap, FastHashSet, FastHasher, Result, Symbol,
};
use std::fs::File;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use crate::attrs::{
    PARAMATTR_CODE_ENTRY, PARAMATTR_GRP_CODE_ENTRY, encode_attribute_into, expand_attributes,
    expand_function_attributes, function_attr_index,
};
use crate::bitstream::{AbbrevOp, BitWriter, FIRST_APPLICATION_ABBREV, Operands};

const MODULE_BLOCK: u32 = 8;
const PARAMATTR_BLOCK: u32 = 9;
const PARAMATTR_GROUP_BLOCK: u32 = 10;
const CONSTANTS_BLOCK: u32 = 11;
const FUNCTION_BLOCK: u32 = 12;
const IDENTIFICATION_BLOCK: u32 = 13;
const VALUE_SYMTAB_BLOCK: u32 = 14;
const TYPE_BLOCK: u32 = 17;
const OPERAND_BUNDLE_TAGS_BLOCK: u32 = 21;
const SYNC_SCOPE_NAMES_BLOCK: u32 = 26;
const METADATA_BLOCK: u32 = 15;
const METADATA_ATTACHMENT_BLOCK: u32 = 16;
const METADATA_KIND_BLOCK: u32 = 22;
const METADATA_STRINGS: u32 = 35;
const METADATA_VALUE: u32 = 2;
const METADATA_NODE: u32 = 3;
const METADATA_NAME: u32 = 4;
const METADATA_DISTINCT_NODE: u32 = 5;
const METADATA_LOCATION: u32 = 7;
const METADATA_NAMED_NODE: u32 = 10;
const METADATA_GENERIC_DEBUG: u32 = 12;
const METADATA_SUBRANGE: u32 = 13;
const METADATA_GENERIC_SUBRANGE: u32 = 45;
const METADATA_FIXED_POINT_TYPE: u32 = 49;
const METADATA_SUBRANGE_TYPE: u32 = 48;
const METADATA_DERIVED_TYPE: u32 = 17;
const METADATA_OBJC_PROPERTY: u32 = 30;
const METADATA_NAMESPACE: u32 = 24;
const METADATA_MODULE: u32 = 32;
const METADATA_TEMPLATE_TYPE: u32 = 25;
const METADATA_TEMPLATE_VALUE: u32 = 26;
const METADATA_MACRO: u32 = 33;
const METADATA_MACRO_FILE: u32 = 34;
const METADATA_GLOBAL_VAR: u32 = 27;
const METADATA_IMPORTED_ENTITY: u32 = 31;
const METADATA_GLOBAL_VAR_EXPR: u32 = 37;
const METADATA_ENUMERATOR: u32 = 14;
const METADATA_BASIC_TYPE: u32 = 15;
const METADATA_STRING_TYPE: u32 = 41;
const METADATA_COMPOSITE_TYPE: u32 = 18;
const METADATA_FILE: u32 = 16;
const METADATA_SUBROUTINE_TYPE: u32 = 19;
const METADATA_COMPILE_UNIT: u32 = 20;
const METADATA_SUBPROGRAM: u32 = 21;
const METADATA_LEXICAL_BLOCK: u32 = 22;
const METADATA_LEXICAL_BLOCK_FILE: u32 = 23;
const METADATA_LOCAL_VAR: u32 = 28;
const METADATA_EXPRESSION: u32 = 29;
const METADATA_ARG_LIST: u32 = 46;
const METADATA_LABEL: u32 = 40;
const METADATA_COMMON_BLOCK: u32 = 44;
const METADATA_ASSIGN_ID: u32 = 47;
const METADATA_ATTACHMENT: u32 = 11;
const METADATA_KIND: u32 = 6;
const METADATA_GLOBAL_DECL_ATTACHMENT: u32 = 36;
const STRTAB_BLOCK: u32 = 23;
const USELIST_BLOCK: u32 = 18;
const USELIST_CODE_DEFAULT: u32 = 1;
const USELIST_CODE_BB: u32 = 2;

const DEFERRED_GLOBALS: u32 = 1;
const DEFERRED_FUNCTIONS: u32 = 2;
const DEFERRED_METADATA: u32 = 3;
const DEFERRED_CONSTANTS: u32 = 4;
const DEFERRED_FUNCTION_BODY: u32 = 5;

const VST_ABBREV_COUNT: usize = 2;

const IDENTIFICATION_STRING: u32 = 1;
const IDENTIFICATION_EPOCH: u32 = 2;

const MODULE_VERSION: u32 = 1;
const MODULE_TRIPLE: u32 = 2;
const MODULE_DATALAYOUT: u32 = 3;
const MODULE_SECTIONNAME: u32 = 5;
const MODULE_GCNAME: u32 = 11;
const MODULE_COMDAT: u32 = 12;
const MODULE_GLOBALVAR: u32 = 7;
const MODULE_FUNCTION: u32 = 8;
const MODULE_ALIAS: u32 = 14;
const MODULE_IFUNC: u32 = 18;
const MODULE_SOURCE_FILENAME: u32 = 16;
const MODULE_ASM: u32 = 4;
const MODULE_ASM_PROPERTY: u32 = 19;
const MODULE_CODE_GUIDLIST: u32 = 20;
const MODULE_STRTAB_BLOCK: u32 = 19;
const GLOBALVAL_SUMMARY_BLOCK: u32 = 20;
const MST_CODE_ENTRY: u32 = 1;
const MST_CODE_HASH: u32 = 2;
const FS_PERMODULE_PROFILE: u32 = 2;
const FS_COMBINED_PROFILE: u32 = 5;
const FS_COMBINED_GLOBALVAR_INIT_REFS: u32 = 6;
const FS_ALIAS: u32 = 7;
const FS_COMBINED_ALIAS: u32 = 8;
const FS_VERSION: u32 = 10;
const FS_TYPE_TESTS: u32 = 11;
const FS_TYPE_TEST_ASSUME_VCALLS: u32 = 12;
const FS_TYPE_CHECKED_LOAD_VCALLS: u32 = 13;
const FS_TYPE_TEST_ASSUME_CONST_VCALL: u32 = 14;
const FS_TYPE_CHECKED_LOAD_CONST_VCALL: u32 = 15;
const FS_VALUE_GUID: u32 = 16;
const FS_FLAGS: u32 = 20;
const FS_TYPE_ID: u32 = 21;
const FS_TYPE_ID_METADATA: u32 = 22;
const FS_PERMODULE_GLOBALVAR_INIT_REFS: u32 = 3;
const FS_PERMODULE_VTABLE_GLOBALVAR_INIT_REFS: u32 = 23;
const FS_BLOCK_COUNT: u32 = 24;
const FS_COMBINED_CALLSITE_INFO: u32 = 28;
const FS_COMBINED_ALLOC_INFO_NO_CONTEXT: u32 = 33;
const FS_STACK_IDS: u32 = 30;
const SUMMARY_VERSION: u64 = 14;

const TYPE_NUMENTRY: u32 = 1;
const TYPE_VOID: u32 = 2;
const TYPE_FLOAT: u32 = 3;
const TYPE_DOUBLE: u32 = 4;
const TYPE_LABEL: u32 = 5;
const TYPE_OPAQUE: u32 = 6;
const TYPE_INTEGER: u32 = 7;
const TYPE_BYTE: u32 = 27;
const TYPE_HALF: u32 = 10;
const TYPE_ARRAY: u32 = 11;
const TYPE_VECTOR: u32 = 12;
const TYPE_X86_FP80: u32 = 13;
const TYPE_FP128: u32 = 14;
const TYPE_PPC_FP128: u32 = 15;
const TYPE_METADATA: u32 = 16;
const TYPE_STRUCT_ANON: u32 = 18;
const TYPE_STRUCT_NAME: u32 = 19;
const TYPE_STRUCT_NAMED: u32 = 20;
const TYPE_FUNCTION: u32 = 21;
const TYPE_TOKEN: u32 = 22;
const TYPE_X86_MMX: u32 = 17;
const TYPE_BFLOAT: u32 = 23;
const TYPE_OPAQUE_POINTER: u32 = 25;
const TYPE_TARGET_TYPE: u32 = 26;

const CST_SETTYPE: u32 = 1;
const CST_NULL: u32 = 2;
const CST_UNDEF: u32 = 3;
const CST_INTEGER: u32 = 4;
const CST_WIDE_INTEGER: u32 = 5;
const CST_BYTE: u32 = 35;
const CST_WIDE_BYTE: u32 = 36;
const CST_FLOAT: u32 = 6;
const CST_AGGREGATE: u32 = 7;
const CST_STRING: u32 = 8;
const CST_CE_BINOP: u32 = 10;
const CST_CE_CMP: u32 = 17;
const CST_CE_SELECT: u32 = 13;
const CST_CE_UNOP: u32 = 25;
const CST_CE_EXTRACTELT: u32 = 14;
const CST_CE_INSERTELT: u32 = 15;
const CST_CE_SHUFFLEVEC: u32 = 16;
const CST_CE_SHUFVEC_EX: u32 = 19;
const CST_PTRAUTH: u32 = 33;
const CST_PTRAUTH2: u32 = 34;
const CST_DSO_LOCAL_EQUIVALENT: u32 = 27;
const CST_NO_CFI_VALUE: u32 = 29;
const CST_CE_CAST: u32 = 11;
const CST_CE_GEP_WITH_INRANGE: u32 = 31;
const CST_CE_GEP: u32 = 32;
const CST_POISON: u32 = 26;
const CST_BLOCKADDRESS: u32 = 21;
const CST_INLINEASM: u32 = 30;

const FUNC_DECLAREBLOCKS: u32 = 1;
const FUNC_DEBUG_LOC: u32 = 35;
const FUNC_INST_BINOP: u32 = 2;
const FUNC_INST_CAST: u32 = 3;
const FUNC_INST_RET: u32 = 10;
const FUNC_INST_BR: u32 = 11;
const FUNC_INST_SWITCH: u32 = 12;
const FUNC_INST_INVOKE: u32 = 13;
const FUNC_INST_UNREACHABLE: u32 = 15;
const FUNC_INST_RESUME: u32 = 39;
const FUNC_INST_LANDINGPAD: u32 = 47;
const FUNC_INST_CLEANUPRET: u32 = 48;
const FUNC_INST_CATCHRET: u32 = 49;
const FUNC_INST_CATCHPAD: u32 = 50;
const FUNC_INST_CLEANUPPAD: u32 = 51;
const FUNC_INST_CATCHSWITCH: u32 = 52;
const FUNC_INST_PHI: u32 = 16;
const FUNC_INST_ALLOCA: u32 = 19;
const FUNC_INST_LOAD: u32 = 20;
const FUNC_INST_LOADATOMIC: u32 = 41;
const FUNC_INST_CMP2: u32 = 28;
const FUNC_INST_VSELECT: u32 = 29;
const FUNC_INST_CALL: u32 = 34;
const FUNC_INST_CALLBR: u32 = 57;
const FUNC_INST_GEP: u32 = 43;
const FUNC_INST_STORE: u32 = 44;
const FUNC_INST_STOREATOMIC: u32 = 45;
const FUNC_INST_CMPXCHG: u32 = 46;
const FUNC_INST_ATOMICRMW: u32 = 59;
const FUNC_DEBUG_RECORD_VALUE: u32 = 61;
const FUNC_DEBUG_RECORD_DECLARE: u32 = 62;
const FUNC_DEBUG_RECORD_ASSIGN: u32 = 63;
const FUNC_DEBUG_RECORD_LABEL: u32 = 65;
const FUNC_DEBUG_RECORD_DECLARE_VALUE: u32 = 66;
const FUNC_INST_UNOP: u32 = 56;
const FUNC_INST_EXTRACTELT: u32 = 6;
const FUNC_INST_INSERTELT: u32 = 7;
const FUNC_INST_SHUFFLEVEC: u32 = 8;
const FUNC_INST_FENCE: u32 = 36;
const FUNC_INST_FREEZE: u32 = 58;
const FUNC_INST_VAARG: u32 = 23;
const FUNC_INST_INDIRECTBR: u32 = 31;
const FUNC_INST_EXTRACTVAL: u32 = 26;
const FUNC_INST_INSERTVAL: u32 = 27;
const FUNC_INST_OPERAND_BUNDLE: u32 = 55;
const OB_METADATA: u64 = 0x8000_0000;

const VST_ENTRY: u32 = 1;
const VST_BBENTRY: u32 = 2;
const OPERAND_BUNDLE_TAG: u32 = 1;
const SYNC_SCOPE_NAME: u32 = 1;
const STRTAB_BLOB: u32 = 1;

/// Serializes a module to LLVM bitcode.
pub fn write_bitcode(module: &mut Module) -> Result<Vec<u8>> {
    ensure_implicit_alloca(module);
    ensure_token_none(module);
    ensure_ptrauth_operands(module);
    let mut writer = Writer::new(module);
    writer.write()?;
    let bytes = writer.finish();
    Ok(bytes)
}

/// Writes bitcode directly to a file, flushing completed chunks as it goes.
pub fn write_bitcode_to_file(module: &mut Module, file: File) -> Result<()> {
    ensure_implicit_alloca(module);
    ensure_token_none(module);
    ensure_ptrauth_operands(module);
    let mut writer = Writer::new_file(module, file);
    writer.write()?;
    writer.finish_file()
}

fn ensure_ptrauth_operands(module: &mut Module) {
    let i64_ty = module.types.int(64);
    let zero = module.const_int(i64_ty, 0);
    let ptr_ty = module.types.pointer();
    let null = module.const_null(ptr_ty);
    let ids: Vec<_> = module
        .constants
        .iter()
        .filter_map(|(id, constant)| {
            matches!(
                &constant.kind,
                ConstKind::Expr(ConstExpr::Ptrauth { operands }) if operands.len() < 5
            )
            .then_some(id)
        })
        .collect();
    for id in ids {
        let ConstKind::Expr(ConstExpr::Ptrauth { operands }) = &mut module.constants[id].kind
        else {
            continue;
        };
        if operands.len() < 3 {
            operands.push(Operand::constant(i64_ty, zero));
        }
        while operands.len() < 5 {
            operands.push(Operand::constant(ptr_ty, null));
        }
    }
}

fn ensure_implicit_alloca(module: &mut Module) {
    let needs_size = module.functions.iter().any(|(_, function)| {
        function
            .insts
            .iter()
            .any(|(_, inst)| matches!(inst.kind, InstKind::Alloca { count: None, .. }))
    });
    if !needs_size {
        return;
    }
    let i32_ty = module.types.int(32);
    let exists = module
        .constants
        .iter()
        .any(|(_, constant)| constant.ty == i32_ty && constant.kind == ConstKind::Int(1));
    if !exists {
        module.const_int(i32_ty, 1);
    }
}

fn ensure_token_none(module: &mut Module) {
    let needs_token_none = module.functions.iter().any(|(_, function)| {
        function.insts.iter().any(|(_, inst)| match &inst.kind {
            InstKind::CatchSwitch { data } => data.parent_pad.is_none(),
            InstKind::CatchPad {
                parent_pad: None, ..
            }
            | InstKind::CleanupPad {
                parent_pad: None, ..
            } => true,
            _ => false,
        })
    });
    if !needs_token_none {
        return;
    }
    let token_ty = module.types.token();
    let exists = module
        .constants
        .iter()
        .any(|(_, constant)| constant.ty == token_ty && constant.kind == ConstKind::Null);
    if !exists {
        module.const_null(token_ty);
    }
}

fn intern_shared(
    strtab: &mut Vec<u8>,
    str_offsets: &mut FastHashMap<Arc<str>, u32>,
    text: Arc<str>,
) -> u32 {
    if let Some(offset) = str_offsets.get(&*text) {
        return *offset;
    }
    let offset = strtab.len() as u32;
    strtab.extend_from_slice(text.as_bytes());
    strtab.push(0);
    str_offsets.insert(text, offset);
    offset
}

fn intern_shared_bytes(
    strtab: &mut Vec<u8>,
    offsets: &mut FastHashMap<Arc<str>, u32>,
    text: Arc<str>,
) -> u32 {
    if let Some(offset) = offsets.get(&*text) {
        return *offset;
    }
    let offset = strtab.len() as u32;
    strtab.extend_from_slice(&llvm_rust_ir::encode_name_bytes(&text));
    strtab.push(0);
    offsets.insert(text, offset);
    offset
}

fn intern_section(
    sections: &mut Vec<Arc<str>>,
    section_ids: &mut FastHashMap<Arc<str>, u32>,
    section: Arc<str>,
) -> u32 {
    if let Some(id) = section_ids.get(&*section) {
        return *id;
    }
    let id = sections.len() as u32 + 1;
    section_ids.insert(Arc::clone(&section), id);
    sections.push(section);
    id
}

fn for_each_sync_scope<'a>(kind: &'a InstKind, f: &mut impl FnMut(&'a llvm_rust_ir::SyncScope)) {
    match kind {
        InstKind::Load { syncscope, .. }
        | InstKind::Store { syncscope, .. }
        | InstKind::AtomicRmw { syncscope, .. }
        | InstKind::Fence { syncscope, .. } => f(syncscope),
        InstKind::CmpXchg { data, .. } => f(&data.syncscope),
        _ => {}
    }
}

fn enumerate_metadata_ids(module: &Module) -> (Vec<u64>, Vec<MetadataId>) {
    if module.metadata.is_empty() && module.named_metadata.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut ids = vec![0u64; module.metadata.len()];
    let (ordered, live_set) = module.live_metadata_in_order_ref();
    let mut live = Vec::with_capacity(live_set.len());
    live.extend_from_slice(ordered);
    if live.len() < live_set.len() {
        let mut seen: FastHashSet<MetadataId> = live.iter().copied().collect();
        let mut remaining: Vec<_> = live_set.iter().copied().collect();
        remaining.sort_unstable_by_key(|id| id.index());
        for id in remaining {
            if seen.insert(id) {
                live.push(id);
            }
        }
    }
    let mut strings = Vec::new();
    let mut values = Vec::new();
    let mut distinct = Vec::new();
    let mut nodes = Vec::new();
    for id in &live {
        match module.metadata(*id) {
            Metadata::String(_) => strings.push(*id),
            Metadata::Value { .. } => values.push(*id),
            Metadata::Node { distinct: true, .. } => distinct.push(*id),
            Metadata::Node {
                distinct: false, ..
            } => nodes.push(*id),
            Metadata::Debug(node) if node.is_arg_list() => {}
            Metadata::Debug(node) if node.distinct => distinct.push(*id),
            Metadata::Debug(_) => nodes.push(*id),
            Metadata::Location { distinct: true, .. } => distinct.push(*id),
            Metadata::Location {
                distinct: false, ..
            } => nodes.push(*id),
            Metadata::Placeholder => nodes.push(*id),
            Metadata::LocalValue { .. } => {}
        }
    }
    let mut order = Vec::with_capacity(live.len());
    let mut next = 0u64;
    for id in strings
        .into_iter()
        .chain(values)
        .chain(distinct)
        .chain(nodes)
    {
        next += 1;
        ids[id.index()] = next;
        order.push(id);
    }
    (ids, order)
}

struct Writer<'a> {
    module: &'a mut Module,
    stream: BitWriter,
    type_ids: Vec<u32>,
    type_order: Vec<TypeId>,
    metadata_ids: Vec<u64>,
    metadata_order: Vec<MetadataId>,
    local_metadata_ids: FastHashMap<MetadataId, u32>,
    local_metadata_order: Vec<MetadataId>,
    record_scratch: Vec<u64>,
    metadata_kinds: Vec<String>,
    metadata_kind_ids: FastHashMap<String, u32>,
    constants: Vec<ConstId>,
    const_ids: Vec<u32>,
    global_ids: Vec<GlobalId>,
    function_ids: Vec<FuncId>,
    /// The serialized rank of every use-list order, computed before a body is
    /// taken out of the module for writing.
    use_list_records: Vec<Vec<u32>>,
    /// Use-list order indices by the function whose body emits them.
    use_list_orders_by_scope: FastHashMap<Option<FuncId>, Vec<usize>>,
    function_name_offsets: Vec<(u64, u64)>,
    alias_ids: Vec<GlobalId>,
    ifunc_ids: Vec<GlobalId>,
    globals: Vec<u32>,
    functions: Vec<u32>,
    base_local: u32,
    strtab: Vec<u8>,
    str_offsets: FastHashMap<Arc<str>, u32>,
    partition_offsets: FastHashMap<Arc<str>, u32>,
    i32_ty: Option<TypeId>,
    /// Named-metadata queries every attachment used to repeat. With one
    /// `llvm.module.flags` per flag and one attachment per value, rescanning
    /// named metadata per attachment made writing quadratic.
    has_debug_cu: bool,
    debug_info_version: Option<u128>,
    i32_one: Option<ConstId>,
    token_none: Option<ConstId>,
    sections: Vec<Arc<str>>,
    section_ids: FastHashMap<Arc<str>, u32>,
    /// GC names in the order functions first use them; a function record
    /// gives its GC as the 1-based index into this list, 0 for none.
    gc_names: Vec<String>,
    gc_ids: FastHashMap<String, u64>,
    operand_bundle_tags: Vec<String>,
    operand_bundle_ids: FastHashMap<String, u32>,
    sync_scope_names: Vec<String>,
    sync_scope_ids: FastHashMap<String, u64>,
    comdat_ids: Vec<u64>,
    function_attr_lists: Vec<u32>,
    function_aligns: FastHashMap<FuncId, u64>,
    group_attr_lists: Vec<Option<(u32, Option<u64>)>>,
    /// Function and call-site attributes as written (`#0`, usually) to their
    /// expansion. Expanding them for each function and call made writing
    /// quadratic in the size of the module when they name a large group.
    function_attr_expansions: FastHashMap<Box<[Attribute]>, Arc<Vec<Attribute>>>,
    function_attr_expansions_arc: FastHashMap<usize, Arc<Vec<Attribute>>>,
    expanded_attributes_arc: FastHashMap<usize, Arc<Vec<Attribute>>>,
    /// Expanded call and parameter attributes after the type filter, by
    /// group number (or list pointer) and type. A call-site `#0` is a fresh
    /// one-element list per call, so the pointer cache alone expanded,
    /// filtered and copied a wide group for every call.
    filtered_attributes: FastHashMap<(Option<u32>, usize, TypeId), Arc<Vec<Attribute>>>,
    attr_group_expansions: Vec<Option<Arc<Vec<Attribute>>>>,
    attr_group_expansion_fallback: FastHashMap<u32, Arc<Vec<Attribute>>>,
    /// The `align` value of an expanded function attribute set, by expansion
    /// pointer: functions that share a group must not each scan it, and a
    /// negative result is worth caching too.
    function_attr_aligns: FastHashMap<usize, Option<u64>>,
    /// The distinct expanded function attribute sets, by a hash that does
    /// not depend on their order: lists that differ only in order (`#0 #1`
    /// and `#1 #0`) share the first one's storage and attribute group.
    function_attr_sets: FastHashMap<u64, Vec<Arc<Vec<Attribute>>>>,
    global_attr_lists: FastHashMap<GlobalId, u32>,
    call_attr_lists: FastHashMap<(FuncId, InstId), u32>,
    type_text_cache: std::cell::RefCell<FastHashMap<String, u32>>,
    /// Type spellings indexed only up to the longest type attribute text.
    type_text_index: std::cell::RefCell<Option<TypeTextIndex>>,
    encoded_attr_cache: std::cell::RefCell<FastHashMap<String, Vec<u64>>>,
    attr_entries: Vec<(u32, Arc<Vec<Attribute>>)>,
    attr_groups: Vec<u64>,
    paramattr_groups: Vec<(u32, Arc<Vec<Attribute>>)>,
    paramattr_group_ids: FastHashMap<(u32, Arc<Vec<Attribute>>), u64>,
    paramattr_group_ptr_ids: FastHashMap<(u32, usize), u64>,
    paramattr_lists: Vec<Arc<[u64]>>,
    paramattr_list_ids: FastHashMap<Arc<[u64]>, u32>,
    local_values: Vec<u32>,
    function_blockinfo_count: Option<usize>,
    #[cfg(test)]
    split_attr_slots: bool,
}

impl<'a> Writer<'a> {
    fn new(module: &'a mut Module) -> Self {
        Self::with_stream(module, BitWriter::new())
    }

    fn new_file(module: &'a mut Module, file: File) -> Self {
        Self::with_stream(module, BitWriter::new_file(file))
    }

    fn with_stream(module: &'a mut Module, stream: BitWriter) -> Self {
        let type_order = enumerate_type_order(module);
        let mut type_ids = vec![u32::MAX; module.types.len()];
        for (index, id) in type_order.iter().enumerate() {
            type_ids[*id as usize] = index as u32;
        }
        let global_ids: Vec<GlobalId> = module.ordered_globals().into_iter().collect();
        let function_ids: Vec<FuncId> = module.ordered_functions().into_iter().collect();
        let function_positions: FastHashMap<FuncId, u32> = function_ids
            .iter()
            .enumerate()
            .map(|(index, id)| (*id, index as u32))
            .collect();
        let use_list_scopes = module.use_list_scopes();
        let computed = module.bitcode_use_list_records(&module.use_list_orders);
        let use_list_records: Vec<Vec<u32>> = module
            .use_list_orders
            .iter()
            .zip(computed)
            .map(|(order, record)| {
                record.unwrap_or_else(|| match order.target {
                    // These targets materialize in reverse creation order,
                    // so an unmodelled use list must be reversed like the
                    // reader's fallback.
                    UseListTarget::Function(_)
                    | UseListTarget::Local(_)
                    | UseListTarget::Const(_) => order.indices.iter().rev().copied().collect(),
                    _ => order.indices.clone(),
                })
            })
            .collect();
        let mut use_list_orders_by_scope: FastHashMap<Option<FuncId>, Vec<usize>> =
            FastHashMap::default();
        for (index, order) in module.use_list_orders.iter().enumerate() {
            let last = use_list_scopes.get(&order.target).copied();
            let scope = match (order.function, last) {
                (Some(original), Some(last)) => Some(
                    if function_positions.get(&last).copied().unwrap_or(u32::MAX)
                        >= function_positions
                            .get(&original)
                            .copied()
                            .unwrap_or(u32::MAX)
                    {
                        last
                    } else {
                        original
                    },
                ),
                (Some(original), None) => Some(original),
                (None, last) => last,
            };
            use_list_orders_by_scope
                .entry(scope)
                .or_default()
                .push(index);
        }
        let alias_ids: Vec<GlobalId> = module.ordered_aliases().into_iter().collect();
        let ifunc_ids: Vec<GlobalId> = module.ordered_ifuncs().into_iter().collect();
        let used_comdats = module.used_comdats();
        let mut comdat_ids = vec![0u64; module.comdats.len()];
        for (index, id) in used_comdats.iter().enumerate() {
            comdat_ids[*id as usize - 1] = index as u64 + 1;
        }
        let mut globals = vec![u32::MAX; module.globals.len()];
        for (index, id) in global_ids.iter().enumerate() {
            globals[id.index()] = index as u32;
        }
        let function_base = global_ids.len() as u32;
        let mut functions = vec![u32::MAX; module.functions.len()];
        for (index, id) in function_ids.iter().enumerate() {
            functions[id.index()] = function_base + index as u32;
        }
        let alias_base = function_base + function_ids.len() as u32;
        for (index, id) in alias_ids.iter().enumerate() {
            globals[id.index()] = alias_base + index as u32;
        }
        let ifunc_base = alias_base + alias_ids.len() as u32;
        for (index, id) in ifunc_ids.iter().enumerate() {
            globals[id.index()] = ifunc_base + index as u32;
        }
        let mut constants = Vec::new();
        for (id, constant) in module.constants.iter() {
            if !matches!(constant.kind, ConstKind::Global(_) | ConstKind::Function(_)) {
                constants.push(id);
            }
        }
        let base_const = ifunc_base + ifunc_ids.len() as u32;
        let mut const_ids = vec![u32::MAX; module.constants.len()];
        for (index, id) in constants.iter().enumerate() {
            const_ids[id.index()] = base_const + index as u32;
        }
        let base_local = base_const + constants.len() as u32;
        let i32_ty = module.types.iter().find_map(|(id, ty)| match ty {
            Type::Int(32) => Some(id),
            _ => None,
        });
        let has_debug_cu = module
            .named_metadata
            .iter()
            .any(|(name, _)| module.name(*name) == "llvm.dbg.cu");
        let debug_info_version = module.debug_info_version();
        let i32_one = i32_ty.and_then(|ty| {
            module
                .constants
                .iter()
                .find(|(_, constant)| constant.ty == ty && constant.kind == ConstKind::Int(1))
                .map(|(id, _)| id)
        });
        let token_ty = module.types.iter().find_map(|(id, ty)| match ty {
            Type::Token => Some(id),
            _ => None,
        });
        let token_none = token_ty.and_then(|ty| {
            module
                .constants
                .iter()
                .find(|(_, constant)| constant.ty == ty && constant.kind == ConstKind::Null)
                .map(|(id, _)| id)
        });
        let mut strtab = Vec::new();
        let mut str_offsets = FastHashMap::default();
        let mut partition_offsets = FastHashMap::default();
        for id in &used_comdats {
            if let Some(comdat) = module.comdat_at(*id) {
                intern_shared(
                    &mut strtab,
                    &mut str_offsets,
                    module.name_shared(comdat.name),
                );
            }
        }
        for &id in &global_ids {
            let global = &module.globals[id];
            if !module.is_unnamed_global(id) {
                intern_shared(
                    &mut strtab,
                    &mut str_offsets,
                    module.name_shared(global.name),
                );
            }
        }
        let mut function_name_offsets = vec![(0, 0); function_ids.len()];
        for (index, &id) in function_ids.iter().enumerate() {
            let function = &module.functions[id];
            if !module.is_unnamed_function(id) {
                let name = module.name_shared(function.name);
                let offset = intern_shared(&mut strtab, &mut str_offsets, Arc::clone(&name));
                function_name_offsets[index] = (u64::from(offset), name.len() as u64);
            }
        }
        for &id in &alias_ids {
            let alias = &module.globals[id];
            if !module.is_unnamed_global(id) {
                intern_shared(
                    &mut strtab,
                    &mut str_offsets,
                    module.name_shared(alias.name),
                );
            }
        }
        for &id in &ifunc_ids {
            let ifunc = &module.globals[id];
            if !module.is_unnamed_global(id) {
                intern_shared(
                    &mut strtab,
                    &mut str_offsets,
                    module.name_shared(ifunc.name),
                );
            }
        }
        let mut sections = Vec::new();
        let mut section_ids = FastHashMap::default();
        for &id in &global_ids {
            let global = &module.globals[id];
            if let Some(section) = &global.section {
                intern_section(&mut sections, &mut section_ids, Arc::clone(section));
            }
        }
        for &id in &function_ids {
            let function = &module.functions[id];
            if let Some(section) = function.section() {
                intern_section(&mut sections, &mut section_ids, Arc::clone(section));
            }
        }
        for &id in &global_ids {
            if let Some(partition) = &module.globals[id].partition {
                intern_shared_bytes(&mut strtab, &mut partition_offsets, Arc::clone(partition));
            }
        }
        for &id in &alias_ids {
            if let Some(partition) = &module.globals[id].partition {
                intern_shared_bytes(&mut strtab, &mut partition_offsets, Arc::clone(partition));
            }
        }
        for &id in &ifunc_ids {
            if let Some(partition) = &module.globals[id].partition {
                intern_shared_bytes(&mut strtab, &mut partition_offsets, Arc::clone(partition));
            }
        }
        for &id in &function_ids {
            if let Some(partition) = module.functions[id].partition() {
                intern_shared_bytes(&mut strtab, &mut partition_offsets, Arc::clone(partition));
            }
        }
        let mut gc_names: Vec<String> = Vec::new();
        let mut gc_ids: FastHashMap<String, u64> = FastHashMap::default();
        for &id in &function_ids {
            if let Some(gc) = module.functions[id].gc()
                && !gc_ids.contains_key(gc.as_str())
            {
                gc_ids.insert(gc.clone(), gc_names.len() as u64 + 1);
                gc_names.push(gc.clone());
            }
        }
        let mut sync_scope_names: Vec<&str> = vec!["singlethread", ""];
        let mut sync_scope_seen: FastHashSet<&str> = sync_scope_names.iter().copied().collect();
        let mut operand_bundle_tags = Vec::new();
        let mut operand_bundle_ids = FastHashMap::default();
        for function_id in &function_ids {
            for (_, inst) in module.functions[*function_id].insts.iter() {
                let data = match &inst.kind {
                    InstKind::Call { data, .. }
                    | InstKind::CallBr { data, .. }
                    | InstKind::Invoke { data, .. } => Some(&**data),
                    _ => None,
                };
                let Some(data) = data else {
                    continue;
                };
                for bundle in &data.operand_bundles {
                    if !operand_bundle_ids.contains_key(&bundle.tag) {
                        let id = operand_bundle_tags.len() as u32;
                        operand_bundle_tags.push(bundle.tag.clone());
                        operand_bundle_ids.insert(bundle.tag.clone(), id);
                    }
                }
            }
            for (_, inst) in module.functions[*function_id].insts.iter() {
                for_each_sync_scope(&inst.kind, &mut |syncscope| {
                    if let llvm_rust_ir::SyncScope::Custom(index) = syncscope
                        && let Some(name) = module.sync_scope_name(*index)
                        && sync_scope_seen.insert(name)
                    {
                        sync_scope_names.push(name);
                    }
                });
            }
        }
        let sync_scope_ids: FastHashMap<String, u64> = sync_scope_names
            .iter()
            .enumerate()
            .map(|(index, name)| ((*name).to_string(), index as u64))
            .collect();
        let sync_scope_names: Vec<String> =
            sync_scope_names.into_iter().map(str::to_string).collect();
        let (metadata_ids, metadata_order) = enumerate_metadata_ids(module);
        let mut metadata_kinds = Vec::new();
        let mut metadata_kind_ids = FastHashMap::default();
        for &id in &global_ids {
            for attachment in module.globals[id].metadata() {
                intern_metadata_kind(
                    &attachment.kind,
                    &mut metadata_kinds,
                    &mut metadata_kind_ids,
                );
            }
        }
        for &id in &ifunc_ids {
            for attachment in module.globals[id].metadata() {
                intern_metadata_kind(
                    &attachment.kind,
                    &mut metadata_kinds,
                    &mut metadata_kind_ids,
                );
            }
        }
        for &id in &function_ids {
            let function = &module.functions[id];
            for attachment in function.metadata() {
                intern_metadata_kind(
                    &attachment.kind,
                    &mut metadata_kinds,
                    &mut metadata_kind_ids,
                );
            }
            for inst_id in function.inst_metadata.ids() {
                let inst_metadata = function.inst_metadata.get(inst_id);
                if inst_metadata.debug_loc.is_some() {
                    intern_metadata_kind(
                        DEBUG_LOC_KIND,
                        &mut metadata_kinds,
                        &mut metadata_kind_ids,
                    );
                }
                for attachment in inst_metadata.metadata {
                    intern_metadata_kind(
                        &attachment.kind,
                        &mut metadata_kinds,
                        &mut metadata_kind_ids,
                    );
                }
            }
        }
        let function_count = module.functions.len();
        let attr_group_count = module.attr_groups().len();
        Self {
            module,
            stream,
            type_ids,
            type_order,
            metadata_ids,
            metadata_order,
            local_metadata_ids: FastHashMap::default(),
            local_metadata_order: Vec::new(),
            record_scratch: Vec::new(),
            metadata_kinds,
            metadata_kind_ids,
            constants,
            const_ids,
            global_ids,
            function_ids,
            use_list_records,
            use_list_orders_by_scope,
            function_name_offsets,
            alias_ids,
            ifunc_ids,
            globals,
            functions,
            base_local,
            strtab,
            str_offsets,
            partition_offsets,
            i32_ty,
            has_debug_cu,
            debug_info_version,
            i32_one,
            token_none,
            sections,
            section_ids,
            gc_names,
            gc_ids,
            operand_bundle_tags,
            operand_bundle_ids,
            sync_scope_names,
            sync_scope_ids,
            comdat_ids,
            function_attr_lists: vec![0; function_count],
            function_aligns: FastHashMap::default(),
            group_attr_lists: vec![None; attr_group_count],
            function_attr_expansions: FastHashMap::default(),
            function_attr_expansions_arc: FastHashMap::default(),
            expanded_attributes_arc: FastHashMap::default(),
            filtered_attributes: FastHashMap::default(),
            attr_group_expansions: vec![None; attr_group_count],
            attr_group_expansion_fallback: FastHashMap::default(),
            function_attr_aligns: FastHashMap::default(),
            function_attr_sets: FastHashMap::default(),
            global_attr_lists: FastHashMap::default(),
            call_attr_lists: FastHashMap::default(),
            type_text_cache: std::cell::RefCell::new(FastHashMap::default()),
            type_text_index: std::cell::RefCell::new(None),
            encoded_attr_cache: std::cell::RefCell::new(FastHashMap::default()),
            attr_entries: Vec::new(),
            attr_groups: Vec::new(),
            paramattr_groups: Vec::new(),
            paramattr_group_ids: FastHashMap::default(),
            paramattr_group_ptr_ids: FastHashMap::default(),
            paramattr_lists: Vec::new(),
            paramattr_list_ids: FastHashMap::default(),
            local_values: Vec::new(),
            function_blockinfo_count: None,
            #[cfg(test)]
            split_attr_slots: false,
        }
    }

    fn interned_name(&self, symbol: Symbol, unnamed: bool) -> Result<(u64, u64)> {
        if unnamed {
            return Ok((0, 0));
        }
        let name = self.module.name(symbol);
        let offset = self
            .str_offsets
            .get(name)
            .copied()
            .ok_or_else(|| Error::bitcode("name was not interned"))?;
        Ok((offset as u64, name.len() as u64))
    }

    fn write(&mut self) -> Result<()> {
        self.write_identification();
        self.stream.enter_subblock(MODULE_BLOCK, 3);
        self.stream.emit_record(MODULE_VERSION, &[2]);
        self.write_blockinfo();
        self.write_types()?;
        self.write_attributes()?;
        if let Some(triple) = &self.module.target_triple {
            let operands: Vec<u64> = triple.bytes().map(|b| b as u64).collect();
            self.stream.emit_record(MODULE_TRIPLE, &operands);
        }
        if let Some(layout) = self.module.data_layout() {
            let operands: Vec<u64> = layout.bytes().map(|b| b as u64).collect();
            self.stream.emit_record(MODULE_DATALAYOUT, &operands);
        }
        let combined_summary = self
            .module
            .summary
            .as_ref()
            .is_some_and(|summary| summary.combined);
        if !combined_summary && let Some(filename) = &self.module.source_filename {
            let operands: Vec<u64> = filename.bytes().map(|b| b as u64).collect();
            self.stream.emit_record(MODULE_SOURCE_FILENAME, &operands);
        }
        for fragment in &self.module.module_asm {
            for (key, value) in [
                ("target_features", fragment.target_features.as_deref()),
                ("target_cpu", fragment.target_cpu.as_deref()),
            ] {
                if let Some(value) = value {
                    let mut operands: Vec<u64> = key.bytes().map(u64::from).collect();
                    operands.push(0);
                    operands.extend(value.bytes().map(u64::from));
                    self.stream.emit_record(MODULE_ASM_PROPERTY, &operands);
                }
            }
            let operands: Vec<u64> = fragment.text.iter().copied().map(u64::from).collect();
            self.stream.emit_record(MODULE_ASM, &operands);
        }
        if !combined_summary {
            self.write_guid_list();
        }
        self.write_sections();
        self.write_gc_names();
        self.write_comdats()?;
        self.write_globals()?;
        self.write_functions()?;
        self.write_aliases()?;
        self.write_constants()?;
        self.write_metadata_kinds();
        self.write_metadata()?;
        self.write_use_list_block(None, None)?;
        self.write_operand_bundle_tags();
        self.write_sync_scope_names();
        self.write_bodies()?;
        if let Some(summary) = self.module.summary.clone() {
            let has_content = summary.combined
                || !summary.entries.is_empty()
                || summary.flags != 0
                || !summary.type_ids.is_empty()
                || !summary.type_id_vtables.is_empty();
            if has_content {
                if summary.combined {
                    self.write_module_strtab(&summary);
                }
                self.write_summary(&summary)?;
            }
        }
        self.stream.exit_block();
        self.write_strtab();
        Ok(())
    }

    /// Defines the value symbol table abbreviations once for all function
    /// bodies, matching LLVM's blockinfo layout.
    fn write_blockinfo(&mut self) {
        self.stream.enter_subblock(0, 2);
        self.write_blockinfo_vst();
        self.stream.exit_block();
    }

    fn write_blockinfo_vst(&mut self) {
        self.stream.emit_record(1, &[u64::from(VALUE_SYMTAB_BLOCK)]);
        self.stream.define_abbrev(&[
            AbbrevOp::Literal(u64::from(VST_ENTRY)),
            AbbrevOp::Vbr(6),
            AbbrevOp::Array(Box::new(AbbrevOp::Char6)),
        ]);
        self.stream.define_abbrev(&[
            AbbrevOp::Literal(u64::from(VST_BBENTRY)),
            AbbrevOp::Vbr(6),
            AbbrevOp::Array(Box::new(AbbrevOp::Char6)),
        ]);
    }

    fn write_identification(&mut self) {
        self.stream.enter_subblock(IDENTIFICATION_BLOCK, 5);
        let producer: Vec<u64> = b"llvm-rust 0.1.0".iter().map(|b| *b as u64).collect();
        self.stream.emit_record(IDENTIFICATION_STRING, &producer);
        self.stream.emit_record(IDENTIFICATION_EPOCH, &[0]);
        self.stream.exit_block();
    }

    fn write_sections(&mut self) {
        for section in &self.sections {
            self.stream
                .emit_bytes_record(MODULE_SECTIONNAME, section.as_bytes());
        }
    }

    fn write_gc_names(&mut self) {
        for gc in &self.gc_names {
            let operands: Vec<u64> = gc.bytes().map(u64::from).collect();
            self.stream.emit_record(MODULE_GCNAME, &operands);
        }
    }

    fn write_comdats(&mut self) -> Result<()> {
        let used = self.module.used_comdats();
        for id in used {
            let Some(comdat) = self.module.comdat_at(id) else {
                continue;
            };
            let name = self.module.name(comdat.name);
            let offset = self
                .str_offsets
                .get(name)
                .copied()
                .ok_or_else(|| Error::bitcode("comdat name was not interned"))?
                as u64;
            let length = name.len() as u64;
            let selection = comdat.selection;
            self.stream
                .emit_record(MODULE_COMDAT, &[offset, length, selection.bitcode_code()]);
        }
        Ok(())
    }

    fn comdat_bitcode_id(&self, comdat: Option<Symbol>) -> u64 {
        let Some(name) = comdat else {
            return 0;
        };
        let Some(id) = self.module.comdat_id(name) else {
            return 0;
        };
        self.comdat_ids.get(id as usize - 1).copied().unwrap_or(0)
    }

    fn write_types(&mut self) -> Result<()> {
        self.stream.enter_subblock(TYPE_BLOCK, 4);
        let count = self
            .type_ids
            .iter()
            .filter(|index| **index != u32::MAX)
            .count();
        self.stream.emit_record(TYPE_NUMENTRY, &[count as u64]);
        for index in 0..self.type_order.len() {
            let id = self.type_order[index];
            let ty = self.module.types.get(id).clone();
            self.write_type(id, &ty)?;
        }
        self.stream.exit_block();
        Ok(())
    }

    fn write_type(&mut self, id: TypeId, ty: &Type) -> Result<()> {
        match ty {
            Type::Void => self.stream.emit_record(TYPE_VOID, &[]),
            Type::Label => self.stream.emit_record(TYPE_LABEL, &[]),
            Type::Token => self.stream.emit_record(TYPE_TOKEN, &[]),
            Type::X86Mmx => self.stream.emit_record(TYPE_X86_MMX, &[]),
            Type::Metadata => self.stream.emit_record(TYPE_METADATA, &[]),
            Type::Opaque => self.stream.emit_record(TYPE_OPAQUE, &[0]),
            Type::Int(bits) => self.stream.emit_record(TYPE_INTEGER, &[*bits as u64]),
            Type::Byte(bits) => self.stream.emit_record(TYPE_BYTE, &[*bits as u64]),
            Type::Float(kind) => {
                let code = match kind {
                    llvm_rust_ir::FloatKind::Half => TYPE_HALF,
                    llvm_rust_ir::FloatKind::BFloat => TYPE_BFLOAT,
                    llvm_rust_ir::FloatKind::Float => TYPE_FLOAT,
                    llvm_rust_ir::FloatKind::Double => TYPE_DOUBLE,
                    llvm_rust_ir::FloatKind::X86Fp80 => TYPE_X86_FP80,
                    llvm_rust_ir::FloatKind::Fp128 => TYPE_FP128,
                    llvm_rust_ir::FloatKind::PpcFp128 => TYPE_PPC_FP128,
                };
                self.stream.emit_record(code, &[]);
            }
            Type::Pointer(addrspace) => {
                self.stream
                    .emit_record(TYPE_OPAQUE_POINTER, &[u64::from(*addrspace)]);
            }
            Type::Array { elem, len } => {
                let elem = self.type_index(*elem)?;
                self.stream.emit_record(TYPE_ARRAY, &[*len, elem as u64]);
            }
            Type::Vector {
                elem,
                len,
                scalable,
            } => {
                let elem = self.type_index(*elem)?;
                let mut operands = vec![*len as u64, elem as u64];
                if *scalable {
                    operands.push(1);
                }
                self.stream.emit_record(TYPE_VECTOR, &operands);
            }
            Type::Target { name, types, ints } => {
                let name_operands: Vec<u64> = name.bytes().map(|b| b as u64).collect();
                self.stream.emit_record(TYPE_STRUCT_NAME, &name_operands);
                let mut operands = vec![types.len() as u64];
                for ty in types {
                    operands.push(self.type_index(*ty)? as u64);
                }
                operands.extend(ints.iter().map(|value| u64::from(*value)));
                self.stream.emit_record(TYPE_TARGET_TYPE, &operands);
            }
            Type::Struct {
                fields,
                packed,
                name,
            } => {
                if let Some(name) = name {
                    // LLVM writes a numeric identified type as a named struct
                    // with no name record; the reader assigns it a slot.
                    let numeric = name.bytes().all(|byte| byte.is_ascii_digit());
                    if self.module.types.is_opaque(id) || !self.module.types.is_defined(id) {
                        if !numeric {
                            let name_operands: Vec<u64> = name.bytes().map(|b| b as u64).collect();
                            self.stream.emit_record(TYPE_STRUCT_NAME, &name_operands);
                        }
                        self.stream.emit_record(TYPE_OPAQUE, &[0]);
                        return Ok(());
                    }
                    if !numeric {
                        let name_operands: Vec<u64> = name.bytes().map(|b| b as u64).collect();
                        self.stream.emit_record(TYPE_STRUCT_NAME, &name_operands);
                    }
                    let mut operands = vec![*packed as u64];
                    for field in fields {
                        operands.push(self.type_index(*field)? as u64);
                    }
                    self.stream.emit_record(TYPE_STRUCT_NAMED, &operands);
                } else {
                    let mut operands = vec![*packed as u64];
                    for field in fields {
                        operands.push(self.type_index(*field)? as u64);
                    }
                    self.stream.emit_record(TYPE_STRUCT_ANON, &operands);
                }
            }
            Type::Function {
                ret,
                params,
                varargs,
            } => {
                let mut operands = vec![*varargs as u64, self.type_index(*ret)? as u64];
                for param in params {
                    operands.push(self.type_index(*param)? as u64);
                }
                self.stream.emit_record(TYPE_FUNCTION, &operands);
            }
        }
        Ok(())
    }

    fn take_function(&mut self, id: FuncId) -> Function {
        let name = self.module.functions[id].name;
        std::mem::replace(
            &mut self.module.functions[id],
            Function::new(name, llvm_rust_ir::ty::INVALID_TYPE),
        )
    }

    fn write_attributes(&mut self) -> Result<()> {
        let functions = self.function_ids.clone();
        let group_hint = functions.len().saturating_mul(4).min(262_144);
        self.paramattr_groups.reserve(group_hint);
        self.paramattr_group_ids.reserve(group_hint);
        let list_hint = functions.len().min(262_144);
        self.paramattr_lists.reserve(list_hint);
        self.paramattr_list_ids.reserve(list_hint);
        let globals = self.global_ids.clone();
        for global_id in globals {
            self.write_attributes_for_global(global_id)?;
        }
        for function_id in functions {
            if !self
                .module
                .types
                .is_valid(self.module.functions[function_id].ty)
            {
                continue;
            }
            let function = self.take_function(function_id);
            let result = self.write_attributes_for_function(function_id, &function);
            self.module.functions[function_id] = function;
            result?;
        }

        if self.paramattr_groups.is_empty() {
            return Ok(());
        }

        self.stream.enter_subblock(PARAMATTR_GROUP_BLOCK, 3);
        let mut encoded = Vec::with_capacity(16);
        let mut operands = Vec::with_capacity(16);
        for (index, (attr_index, attrs)) in self.paramattr_groups.iter().enumerate() {
            operands.clear();
            operands.push((index + 1) as u64);
            operands.push(*attr_index as u64);
            for attr in attrs.iter() {
                encoded.clear();
                self.push_attribute(attr, &mut encoded)?;
                operands.extend_from_slice(&encoded);
            }
            self.stream
                .emit_record(PARAMATTR_GRP_CODE_ENTRY as u32, &operands);
        }
        self.stream.exit_block();

        self.stream.enter_subblock(PARAMATTR_BLOCK, 3);
        for groups in &self.paramattr_lists {
            self.stream
                .emit_record(PARAMATTR_CODE_ENTRY as u32, groups.as_ref());
        }
        self.stream.exit_block();
        Ok(())
    }

    fn push_attribute(&self, attr: &Attribute, operands: &mut Vec<u64>) -> Result<()> {
        let text = attr.0.trim();
        let cacheable = text.len() <= 16;
        if cacheable && let Some(cached) = self.encoded_attr_cache.borrow().get(text) {
            operands.extend_from_slice(cached);
            return Ok(());
        }
        let start = operands.len();
        self.encode_attribute_uncached(attr, operands)?;
        if cacheable {
            let mut cache = self.encoded_attr_cache.borrow_mut();
            if cache.len() < 1024 {
                cache.insert(text.to_string(), operands[start..].to_vec());
            }
        }
        Ok(())
    }

    fn encode_attribute_uncached(&self, attr: &Attribute, operands: &mut Vec<u64>) -> Result<()> {
        if let Some((name, ty_text)) = parse_type_attribute(&attr.0) {
            let code = type_attribute_code(name)?;
            match ty_text {
                Some(text) => {
                    operands.extend_from_slice(&[
                        6,
                        code,
                        u64::from(self.resolve_type_text(text)?),
                    ]);
                }
                None => operands.extend_from_slice(&[5, code]),
            }
            return Ok(());
        }
        encode_attribute_into(attr, operands)
    }

    fn resolve_type_text(&self, text: &str) -> Result<u32> {
        let needle = text.trim();
        if let Some(id) = self.type_text_cache.borrow().get(needle) {
            return Ok(*id);
        }
        if let Some(id) = self
            .module
            .attribute_type(needle)
            .or_else(|| type_named_from_text(self.module, needle))
        {
            let index = self.type_index(id)?;
            self.type_text_cache
                .borrow_mut()
                .insert(needle.to_string(), index);
            return Ok(index);
        }
        let id = {
            let mut index = self.type_text_index.borrow_mut();
            let index = index.get_or_insert_with(|| TypeTextIndex::new(self.module));
            index.get(needle)
        };
        if let Some(id) = id {
            let index = self.type_index(id)?;
            self.type_text_cache
                .borrow_mut()
                .insert(needle.to_string(), index);
            return Ok(index);
        }
        Err(Error::bitcode(format!(
            "type attribute references unknown type `{text}`"
        )))
    }

    fn add_attr_list(&mut self, entries: &mut Vec<(u32, Arc<Vec<Attribute>>)>) -> u32 {
        #[cfg(test)]
        if self.split_attr_slots {
            let mut split = Vec::new();
            for (index, attrs) in entries.drain(..) {
                if index != function_attr_index() && attrs.len() > 1 {
                    for attr in attrs.iter() {
                        split.push((index, Arc::new(vec![attr.clone()])));
                    }
                } else {
                    split.push((index, attrs));
                }
            }
            *entries = split;
        }
        let mut groups = std::mem::take(&mut self.attr_groups);
        groups.clear();
        groups.reserve(entries.len());
        #[cfg(test)]
        let mut function_group = None;
        for (index, attrs) in entries.drain(..) {
            if attrs.is_empty() {
                continue;
            }
            // Only wide lists are expensive to hash again. Keeping the
            // pointer index to them avoids a table entry for every narrow
            // list, which dominated peak memory on large modules.
            let cache_pointer = attrs.len() > 8;
            let ptr_key = (index, Arc::as_ptr(&attrs) as usize);
            let cached = cache_pointer
                .then(|| self.paramattr_group_ptr_ids.get(&ptr_key).copied())
                .flatten();
            let group = if let Some(id) = cached {
                id
            } else {
                let key = (index, Arc::clone(&attrs));
                if let Some(id) = self.paramattr_group_ids.get(&key) {
                    *id
                } else {
                    let id = self.paramattr_groups.len() as u64 + 1;
                    self.paramattr_group_ids.insert(key.clone(), id);
                    self.paramattr_groups.push(key);
                    // Only a retained allocation can be keyed by address.
                    // A content hit leaves `attrs` temporary and its address
                    // reusable by the next list.
                    if cache_pointer {
                        self.paramattr_group_ptr_ids.insert(ptr_key, id);
                    }
                    id
                }
            };
            #[cfg(test)]
            if index == function_attr_index() {
                function_group = Some(group);
            }
            groups.push(group);
        }
        #[cfg(test)]
        if self.split_attr_slots
            && let Some(group) = function_group
        {
            groups.push(group);
        }
        if groups.is_empty() {
            self.attr_groups = groups;
            return 0;
        }
        let list: Arc<[u64]> = Arc::from(groups.as_slice());
        self.attr_groups = groups;
        if let Some(id) = self.paramattr_list_ids.get(&list) {
            return *id;
        }
        let id = self.paramattr_lists.len() as u32 + 1;
        self.paramattr_list_ids.insert(Arc::clone(&list), id);
        self.paramattr_lists.push(list);
        id
    }

    /// `expand_function_attributes`, once for each distinct list.
    fn expand_function_attributes_cached(
        &mut self,
        attrs: &[Attribute],
    ) -> Result<Arc<Vec<Attribute>>> {
        if attrs.is_empty() {
            return Ok(Arc::default());
        }
        let group = (attrs.len() == 1)
            .then(|| attrs[0].0.trim().strip_prefix('#')?.parse::<u32>().ok())
            .flatten();
        if let Some(group) = group {
            let position = self.module.attr_group_position(group);
            if let Some(position) = position
                && let Some(expanded) = self.attr_group_expansions[position].as_ref()
            {
                return Ok(Arc::clone(expanded));
            }
            if position.is_none()
                && let Some(expanded) = self.attr_group_expansion_fallback.get(&group)
            {
                return Ok(Arc::clone(expanded));
            }
            let expanded = match self.module.attr_group_attributes(group) {
                Some(expanded) => Arc::clone(expanded),
                None => Arc::new(expand_function_attributes(self.module, attrs)?),
            };
            match position {
                Some(position) => {
                    self.attr_group_expansions[position] = Some(Arc::clone(&expanded));
                }
                None => {
                    self.attr_group_expansion_fallback
                        .insert(group, Arc::clone(&expanded));
                }
            }
            return Ok(expanded);
        }
        if let Some(expanded) = self.function_attr_expansions.get(attrs) {
            return Ok(Arc::clone(expanded));
        }
        let expanded = expand_function_attributes(self.module, attrs)?;
        let hash = expanded.iter().fold(0u64, |sum, attr| {
            let mut hasher = FastHasher::default();
            attr.hash(&mut hasher);
            sum.wrapping_add(hasher.finish())
        });
        let same_set = |shared: &Arc<Vec<Attribute>>| {
            shared.len() == expanded.len() && {
                let members: FastHashSet<&Attribute> = shared.iter().collect();
                expanded.iter().all(|attr| members.contains(attr))
            }
        };
        let candidates = self.function_attr_sets.entry(hash).or_default();
        let expanded = match candidates.iter().find(|shared| same_set(shared)) {
            Some(shared) => Arc::clone(shared),
            None => {
                let shared = Arc::new(expanded);
                candidates.push(Arc::clone(&shared));
                shared
            }
        };
        self.function_attr_expansions
            .insert(attrs.into(), Arc::clone(&expanded));
        Ok(expanded)
    }

    /// `expand_function_attributes_cached` for an `Arc` the module keeps
    /// alive: the pointer identifies the list, so a wide list shared by many
    /// functions is not re-hashed for each of them.
    fn expand_function_attributes_arc(
        &mut self,
        attrs: &Arc<Vec<Attribute>>,
    ) -> Result<Arc<Vec<Attribute>>> {
        if attrs.is_empty() {
            return Ok(Arc::default());
        }
        let group = (attrs.len() == 1)
            .then(|| attrs[0].0.trim().strip_prefix('#')?.parse::<u32>().ok())
            .flatten();
        // A single group reference is already cached by group id; the pointer
        // cache only pays for inline or multi-group lists.
        if group.is_none() {
            let key = Arc::as_ptr(attrs) as usize;
            if let Some(expanded) = self.function_attr_expansions_arc.get(&key) {
                return Ok(Arc::clone(expanded));
            }
            let expanded = self.expand_function_attributes_cached(attrs)?;
            self.function_attr_expansions_arc
                .insert(key, Arc::clone(&expanded));
            return Ok(expanded);
        }
        self.expand_function_attributes_cached(attrs)
    }

    /// Separates a function's `align` attribute from the rest, which the
    /// bitcode keeps in a dedicated record.
    fn split_function_align(mut attrs: Arc<Vec<Attribute>>) -> (Option<u64>, Arc<Vec<Attribute>>) {
        let mut align = None;
        if attrs
            .iter()
            .any(|attr| parse_align_attribute(&attr.0).is_some())
        {
            Arc::make_mut(&mut attrs).retain(|attr| {
                if let Some(value) = parse_align_attribute(&attr.0) {
                    align = Some(value);
                    false
                } else {
                    true
                }
            });
        }
        (align, attrs)
    }

    /// `expand_attributes` with the same pointer cache for shared call and
    /// parameter attribute lists.
    fn expand_attributes_arc(
        &mut self,
        attrs: &Arc<Vec<Attribute>>,
    ) -> Result<Arc<Vec<Attribute>>> {
        if attrs.is_empty() {
            return Ok(Arc::default());
        }
        let group = (attrs.len() == 1)
            .then(|| attrs[0].0.trim().strip_prefix('#')?.parse::<u32>().ok())
            .flatten();
        let key = Arc::as_ptr(attrs) as usize;
        if group.is_some()
            && let Some(expanded) = self.expanded_attributes_arc.get(&key)
        {
            return Ok(Arc::clone(expanded));
        }
        let expanded = expand_attributes(self.module, attrs)?;
        if group.is_some() {
            self.expanded_attributes_arc
                .insert(key, Arc::clone(&expanded));
        }
        Ok(expanded)
    }

    /// Expands a call or parameter attribute list and keeps only the
    /// attributes valid for `ty`, caching the result by group number or list
    /// pointer.
    fn filtered_attributes_for_type(
        &mut self,
        attrs: &Arc<Vec<Attribute>>,
        ty: TypeId,
    ) -> Result<Arc<Vec<Attribute>>> {
        if attrs.is_empty() {
            return Ok(Arc::default());
        }
        let group = (attrs.len() == 1)
            .then(|| attrs[0].0.trim().strip_prefix('#')?.parse::<u32>().ok())
            .flatten();
        let key = (
            group,
            if group.is_some() {
                0
            } else {
                Arc::as_ptr(attrs) as usize
            },
            ty,
        );
        // Only group references repeat; an inline list has its own `Arc`
        // each time, so caching it would retain one entry per call site.
        if group.is_some()
            && let Some(filtered) = self.filtered_attributes.get(&key)
        {
            return Ok(Arc::clone(filtered));
        }
        let ty = self.module.types.get(ty).clone();
        let expanded = self.expand_attributes_arc(attrs)?;
        let mut kept = Vec::with_capacity(expanded.len());
        let mut dropped = false;
        for attr in expanded.iter() {
            if attribute_valid_for_type(self.module, attr, &ty) {
                kept.push(attr.clone());
            } else {
                dropped = true;
            }
        }
        let filtered = if dropped {
            Arc::new(kept)
        } else {
            Arc::clone(&expanded)
        };
        if group.is_some() {
            self.filtered_attributes.insert(key, Arc::clone(&filtered));
        }
        Ok(filtered)
    }

    fn write_attributes_for_global(&mut self, global_id: GlobalId) -> Result<()> {
        let Some(group) = self.module.globals[global_id].attr_group else {
            return Ok(());
        };
        let attrs = self.expand_function_attributes_cached(&[Attribute(format!("#{group}"))])?;
        if attrs.is_empty() {
            return Ok(());
        }
        let mut entries = vec![(function_attr_index(), attrs)];
        let list = self.add_attr_list(&mut entries);
        if list != 0 {
            self.global_attr_lists.insert(global_id, list);
        }
        Ok(())
    }

    fn write_attributes_for_function(
        &mut self,
        function_id: FuncId,
        function: &Function,
    ) -> Result<()> {
        if !self.module.types.is_valid(function.ty) {
            return Ok(());
        }
        let group_key = if function.ret_attrs.is_empty()
            && (0..function.param_count()).all(|index| function.param_attrs(index).is_empty())
            && function.attrs.len() == 1
        {
            function.attrs[0]
                .0
                .trim()
                .strip_prefix('#')
                .and_then(|text| text.parse::<u32>().ok())
        } else {
            None
        };
        let mut entries = std::mem::take(&mut self.attr_entries);
        entries.clear();
        let cached = group_key.and_then(|number| {
            self.module
                .attr_group_position(number)
                .and_then(|position| self.group_attr_lists[position])
        });
        if let Some((list, function_align)) = cached {
            if let Some(value) = function_align {
                self.function_aligns.insert(function_id, value);
            }
            if list != 0 {
                self.function_attr_lists[function_id.index()] = list;
            }
        } else {
            entries.reserve(6);
            let (ret_ty, param_tys) = match self.module.types.get(function.ty) {
                Type::Function { ret, params, .. } => (Some(*ret), params.clone()),
                _ => (None, Vec::new()),
            };
            if let Some(ret_ty) = ret_ty {
                let ret_attrs = self.filtered_attributes_for_type(&function.ret_attrs, ret_ty)?;
                if !ret_attrs.is_empty() {
                    entries.push((0, ret_attrs));
                }
            }
            for index in 0..function.param_count() {
                if let (Some(attrs), Some(ty)) = (
                    function.param_attrs_arc(index),
                    param_tys.get(index).copied(),
                ) {
                    let attrs = self.filtered_attributes_for_type(attrs, ty)?;
                    if !attrs.is_empty() {
                        entries.push((index as u32 + 1, attrs));
                    }
                }
            }
            let expanded = self.expand_function_attributes_arc(&function.attrs)?;
            let (function_align, function_attrs) = if expanded.is_empty() {
                (None, expanded)
            } else if expanded.len() == 1 {
                // Scanning one attribute costs less than caching its result
                // in a map with an entry per function.
                Self::split_function_align(expanded)
            } else {
                let key = Arc::as_ptr(&expanded) as usize;
                match self.function_attr_aligns.get(&key).copied() {
                    Some(None) => (None, expanded),
                    Some(Some(align)) => {
                        let (_, attrs) = Self::split_function_align(expanded);
                        (Some(align), attrs)
                    }
                    None => {
                        let (align, attrs) = Self::split_function_align(expanded);
                        self.function_attr_aligns.insert(key, align);
                        (align, attrs)
                    }
                }
            };
            if let Some(value) = function_align {
                self.function_aligns.insert(function_id, value);
            }
            if !function_attrs.is_empty() {
                entries.push((function_attr_index(), function_attrs));
            }
            let list = self.add_attr_list(&mut entries);
            if list != 0 {
                self.function_attr_lists[function_id.index()] = list;
            }
            if let Some(number) = group_key
                && let Some(position) = self.module.attr_group_position(number)
            {
                self.group_attr_lists[position] = Some((list, function_align));
            }
        }

        for (inst_id, inst) in function.insts.iter() {
            let (ret_attrs, attrs, arg_attrs) = match &inst.kind {
                InstKind::Call { data, .. }
                | InstKind::CallBr { data, .. }
                | InstKind::Invoke { data, .. } => (&data.ret_attrs, &data.attrs, &data.arg_attrs),
                _ => continue,
            };
            entries.clear();
            if let Some(ret_ty) = match &inst.kind {
                InstKind::Call { data, .. }
                | InstKind::CallBr { data, .. }
                | InstKind::Invoke { data, .. } => Some(data.ret_ty),
                _ => None,
            } {
                let ret_attrs = self.filtered_attributes_for_type(ret_attrs, ret_ty)?;
                if !ret_attrs.is_empty() {
                    entries.push((0, ret_attrs));
                }
            } else if !ret_attrs.is_empty() {
                entries.push((0, Arc::clone(ret_attrs)));
            }
            for (index, attrs) in arg_attrs.iter().enumerate() {
                let ty = match &inst.kind {
                    InstKind::Call { data, .. }
                    | InstKind::CallBr { data, .. }
                    | InstKind::Invoke { data, .. } => data.args.get(index).map(|arg| arg.ty),
                    _ => None,
                };
                let attrs = match ty {
                    Some(ty) => self.filtered_attributes_for_type(attrs, ty)?,
                    None => self.expand_attributes_arc(attrs)?,
                };
                if !attrs.is_empty() {
                    entries.push((index as u32 + 1, attrs));
                }
            }
            let attrs = self.expand_function_attributes_arc(attrs)?;
            if !attrs.is_empty() {
                entries.push((function_attr_index(), attrs));
            }
            let list = self.add_attr_list(&mut entries);
            if list != 0 {
                self.call_attr_lists.insert((function_id, inst_id), list);
            }
        }
        self.attr_entries = entries;
        Ok(())
    }

    fn write_globals(&mut self) -> Result<()> {
        self.stream.begin_deferred_records(DEFERRED_GLOBALS);
        self.stream
            .reserve_deferred_records(self.global_ids.len(), self.global_ids.len() * 20);
        for index in 0..self.global_ids.len() {
            let global_id = self.global_ids[index];
            let unnamed = self.module.is_unnamed_global(global_id);
            let (
                name_offset,
                name_len,
                ty,
                flags,
                init,
                linkage,
                align,
                section,
                visibility,
                tls_model,
                unnamed_addr,
                local_unnamed_addr,
                externally_initialized,
                dll_storage,
                comdat,
                dso_local,
                partition_offset,
                partition_len,
                sanitizer_mask,
                code_model,
            ) = {
                let global = &self.module.globals[global_id];
                let (name_offset, name_len) = self.interned_name(global.name, unnamed)?;
                let section = match global.section.as_deref() {
                    Some(section) => self
                        .section_ids
                        .get(section)
                        .copied()
                        .ok_or_else(|| Error::bitcode("global section was not interned"))?
                        as u64,
                    None => 0,
                };
                let (partition_offset, partition_len) = match global.partition.as_deref() {
                    Some(partition) => {
                        let offset = self
                            .partition_offsets
                            .get(partition)
                            .copied()
                            .ok_or_else(|| Error::bitcode("global partition was not interned"))?;
                        (
                            u64::from(offset),
                            llvm_rust_ir::encode_name_bytes(partition).len() as u64,
                        )
                    }
                    None => (0, 0),
                };
                (
                    name_offset,
                    name_len,
                    global.ty,
                    2 | global.is_const as u64 | (u64::from(global.addrspace) << 2),
                    global.init,
                    global.linkage,
                    global.align,
                    section,
                    global.visibility,
                    global.tls_model,
                    global.unnamed_addr,
                    global.local_unnamed_addr,
                    global.externally_initialized,
                    global.dll_storage,
                    global.comdat,
                    global.dso_local,
                    partition_offset,
                    partition_len,
                    global.sanitizer_mask(),
                    global.code_model.bitcode_code(),
                )
            };
            let type_id = self.type_index(ty)? as u64;
            let init = match init {
                Some(id) => self.const_value_id(id)? as u64 + 1,
                None => 0,
            };
            let operands = [
                name_offset,
                name_len,
                type_id,
                flags,
                init,
                linkage_code(linkage) as u64,
                encode_align(align) as u64,
                section,
                visibility_code(visibility) as u64,
                tls_model.bitcode_code(),
                unnamed_addr_code(unnamed_addr, local_unnamed_addr),
                externally_initialized as u64,
                dll_storage.bitcode_code(),
                self.comdat_bitcode_id(comdat),
                u64::from(self.global_attr_lists.get(&global_id).copied().unwrap_or(0)),
                dso_local as u64,
                partition_offset,
                partition_len,
                u64::from(sanitizer_mask),
                code_model,
            ];
            self.stream.emit_record(MODULE_GLOBALVAR, &operands);
        }
        self.stream.end_deferred_records();
        Ok(())
    }

    fn write_aliases(&mut self) -> Result<()> {
        for index in 0..self.alias_ids.len() {
            let alias_id = self.alias_ids[index];
            self.write_alias(alias_id)?;
        }
        for index in 0..self.ifunc_ids.len() {
            let alias_id = self.ifunc_ids[index];
            self.write_alias(alias_id)?;
        }
        Ok(())
    }

    fn write_alias(&mut self, alias_id: GlobalId) -> Result<()> {
        let alias = self.module.globals[alias_id].clone();
        let (name_offset, name_len) =
            self.interned_name(alias.name, self.module.is_unnamed_global(alias_id))?;
        let type_id = self.type_index(alias.ty)? as u64;
        let aliasee = match alias.init {
            Some(init) => self.const_value_id(init)? as u64,
            None => return Err(Error::bitcode("alias is missing its target")),
        };
        let aliasee_addrspace = match self
            .module
            .types
            .get(self.module.constant(alias.init.unwrap()).ty)
        {
            llvm_rust_ir::Type::Pointer(addrspace) => *addrspace,
            _ => alias.addrspace,
        };
        let (partition_offset, partition_len) = match alias.partition.as_deref() {
            Some(partition) => {
                let offset = self
                    .partition_offsets
                    .get(partition)
                    .copied()
                    .ok_or_else(|| Error::bitcode("alias partition was not interned"))?;
                (
                    u64::from(offset),
                    llvm_rust_ir::encode_name_bytes(partition).len() as u64,
                )
            }
            None => (0, 0),
        };
        let ifunc = alias.kind == GlobalKind::IFunc;
        let mut operands = vec![
            name_offset,
            name_len,
            type_id,
            u64::from(aliasee_addrspace),
            aliasee,
            linkage_code(alias.linkage) as u64,
            visibility_code(alias.visibility) as u64,
        ];
        if ifunc {
            operands.push(alias.dso_local as u64);
            operands.extend([partition_offset, partition_len]);
        } else {
            operands.extend([
                alias.dll_storage.bitcode_code(),
                alias.tls_model.bitcode_code(),
                unnamed_addr_code(alias.unnamed_addr, alias.local_unnamed_addr),
                alias.dso_local as u64,
                partition_offset,
                partition_len,
            ]);
        }
        let code = if ifunc { MODULE_IFUNC } else { MODULE_ALIAS };
        self.stream.emit_record(code, &operands);
        Ok(())
    }

    fn write_functions(&mut self) -> Result<()> {
        self.stream.begin_deferred_records(DEFERRED_FUNCTIONS);
        self.stream
            .reserve_deferred_records(self.function_ids.len(), self.function_ids.len() * 22);
        for index in 0..self.function_ids.len() {
            let function_id = self.function_ids[index];
            // Numbering the names again for each function was cubic in
            // their number: 3,200 took 31 s.
            let gc_id = self.module.functions[function_id]
                .gc()
                .and_then(|gc| self.gc_ids.get(gc.as_str()).copied())
                .unwrap_or(0);
            let (name_offset, name_len) = self.function_name_offsets[index];
            let function = self.take_function(function_id);
            let result =
                self.write_function_record(function_id, &function, name_offset, name_len, gc_id);
            self.module.functions[function_id] = function;
            result?;
        }
        self.stream.end_deferred_records();
        Ok(())
    }

    fn write_function_record(
        &mut self,
        function_id: FuncId,
        function: &Function,
        name_offset: u64,
        name_len: u64,
        gc_id: u64,
    ) -> Result<()> {
        let type_id = self.type_index(function.ty)? as u64;
        let attr_list = u64::from(self.function_attr_lists[function_id.index()]);
        let personality = match function.personality() {
            Some(personality) => self.operand_value_id(&personality)? as u64 + 1,
            None => 0,
        };
        let prefix = match function.prefix() {
            Some(prefix) => self.operand_value_id(&prefix)? as u64 + 1,
            None => 0,
        };
        let prologue = match function.prologue() {
            Some(prologue) => self.operand_value_id(&prologue)? as u64 + 1,
            None => 0,
        };
        let section = match function.section() {
            Some(section) => self
                .section_ids
                .get(section.as_ref())
                .copied()
                .ok_or_else(|| Error::bitcode("function section was not interned"))?
                as u64,
            None => 0,
        };
        let gc = gc_id;
        let (partition_offset, partition_len) = match function.partition() {
            Some(partition) => {
                let offset = *self
                    .partition_offsets
                    .get(partition)
                    .ok_or_else(|| Error::bitcode("function partition was not interned"))?;
                (
                    u64::from(offset),
                    llvm_rust_ir::encode_name_bytes(partition).len() as u64,
                )
            }
            None => (0, 0),
        };
        let prefalign = encode_align(function.preferred_align()) as u64;
        let operands = [
            name_offset,
            name_len,
            type_id,
            function.calling_conv as u64,
            function.is_declaration as u64,
            linkage_code(function.linkage) as u64,
            attr_list,
            encode_align(
                self.function_aligns
                    .get(&function_id)
                    .copied()
                    .or(function.align()),
            ) as u64,
            section,
            visibility_code(function.visibility) as u64,
            gc,
            unnamed_addr_code(function.unnamed_addr, function.local_unnamed_addr),
            prologue,
            function.dll_storage().bitcode_code(),
            self.comdat_bitcode_id(function.comdat()),
            prefix,
            personality,
            function.dso_local as u64,
            u64::from(function.addrspace),
            partition_offset,
            partition_len,
            prefalign,
        ];
        self.stream.emit_record(MODULE_FUNCTION, &operands);
        Ok(())
    }

    fn write_metadata_kinds(&mut self) {
        if self.metadata_kinds.is_empty() {
            return;
        }
        self.stream.enter_subblock(METADATA_KIND_BLOCK, 3);
        for (id, name) in self.metadata_kinds.iter().enumerate() {
            let name = llvm_rust_ir::encode_name_bytes(name);
            let mut operands = Vec::with_capacity(name.len() + 1);
            operands.push(id as u64);
            operands.extend(name.into_iter().map(u64::from));
            self.stream.emit_record(METADATA_KIND, &operands);
        }
        self.stream.exit_block();
    }

    /// Returns true when an instruction `dbg` attachment is represented by a
    /// `DEBUG_LOC` record instead of a metadata attachment.
    fn attachment_is_live(&self, attachment: &MetadataAttachment) -> bool {
        attachment.kind != "dbg" || self.has_debug_cu
    }

    /// Global `dbg` attachments do not need a compile unit; LLVM keeps them
    /// whenever the module carries a valid debug-info version.
    fn global_attachment_is_live(&self, attachment: &MetadataAttachment) -> bool {
        attachment.kind != "dbg" || self.debug_info_version == Some(3)
    }

    /// Whether a `!dbg` node is a DILocation, which FUNC_CODE_DEBUG_LOC
    /// carries. Any other `!dbg` node goes in a METADATA_ATTACHMENT record.
    fn is_debug_location(module: &Module, node: MetadataId) -> bool {
        matches!(module.metadata(node), Metadata::Location { .. })
    }

    /// The `!dbg` attachment of `inst` when it needs a METADATA_ATTACHMENT
    /// record because its node is not a DILocation. Rare, so the owned
    /// attachment it builds costs nothing in the common case.
    fn debug_loc_attachment_record(
        module: &Module,
        debug_loc: Option<MetadataId>,
    ) -> Option<MetadataAttachment> {
        debug_loc
            .filter(|&node| !Self::is_debug_location(module, node))
            .map(|node| MetadataAttachment {
                kind: DEBUG_LOC_KIND.to_string(),
                node,
            })
    }

    fn write_function_metadata_attachments(&mut self, function: &Function) -> Result<()> {
        let has_attachments = !function.metadata().is_empty()
            || function.inst_metadata.ids().any(|inst| {
                let inst_metadata = function.inst_metadata.get(inst);
                !inst_metadata.metadata.is_empty()
                    || inst_metadata
                        .debug_loc
                        .is_some_and(|node| !Self::is_debug_location(self.module, node))
            });
        if !has_attachments {
            return Ok(());
        }
        self.stream.enter_subblock(METADATA_ATTACHMENT_BLOCK, 3);
        let function_attachments: Vec<_> = function
            .metadata()
            .iter()
            .filter(|attachment| self.attachment_is_live(attachment))
            .cloned()
            .collect();
        if !function_attachments.is_empty() {
            let mut record = Vec::with_capacity(function_attachments.len() * 2);
            for attachment in &function_attachments {
                self.push_attachment_pair(&mut record, attachment)?;
            }
            self.stream.emit_record(METADATA_ATTACHMENT, &record);
        }
        let mut record = Vec::new();
        let mut ordinal = 0u64;
        for (_, block) in function.blocks_in_order() {
            for inst_id in &block.insts {
                let inst_metadata = function.inst_metadata.get(*inst_id);
                let debug_loc =
                    Self::debug_loc_attachment_record(self.module, inst_metadata.debug_loc);
                let others = inst_metadata.metadata;
                let has_kept_attachment = debug_loc
                    .iter()
                    .chain(others)
                    .any(|attachment| self.attachment_is_live(attachment));
                if !has_kept_attachment {
                    ordinal += 1;
                    continue;
                }
                record.push(ordinal);
                for attachment in debug_loc.iter().chain(others) {
                    if !self.attachment_is_live(attachment) {
                        continue;
                    }
                    self.push_attachment_pair(&mut record, attachment)?;
                }
                self.stream.emit_record(METADATA_ATTACHMENT, &record);
                record.clear();
                ordinal += 1;
            }
        }
        self.stream.exit_block();
        Ok(())
    }

    fn push_attachment_pair(
        &mut self,
        record: &mut Vec<u64>,
        attachment: &llvm_rust_ir::MetadataAttachment,
    ) -> Result<()> {
        let kind = self
            .metadata_kind_ids
            .get(&attachment.kind)
            .copied()
            .ok_or_else(|| Error::bitcode("metadata attachment kind is missing"))?;
        let metadata = self
            .metadata_ids
            .get(attachment.node.index())
            .copied()
            .unwrap_or(0);
        if metadata == 0 {
            return Err(Error::bitcode("metadata attachment node is not emitted"));
        }
        record.push(u64::from(kind));
        // Attachment records index the metadata list directly; node operands
        // use a one-based encoding.
        record.push(metadata - 1);
        Ok(())
    }

    fn write_global_decl_attachment(
        &mut self,
        value: u32,
        attachments: &[llvm_rust_ir::MetadataAttachment],
    ) -> Result<()> {
        let mut record = Vec::with_capacity(1 + attachments.len() * 2);
        record.push(u64::from(value));
        for attachment in attachments {
            self.push_attachment_pair(&mut record, attachment)?;
        }
        self.stream
            .emit_record(METADATA_GLOBAL_DECL_ATTACHMENT, &record);
        Ok(())
    }

    fn write_global_decl_attachments(&mut self) -> Result<()> {
        for index in 0..self.function_ids.len() {
            let id = self.function_ids[index];
            if !self.module.functions[id].is_declaration {
                continue;
            }
            let attachments: Vec<_> = self.module.functions[id]
                .metadata()
                .iter()
                .filter(|attachment| self.attachment_is_live(attachment))
                .cloned()
                .collect();
            if !attachments.is_empty() {
                let value = self.functions[id.index()];
                self.write_global_decl_attachment(value, &attachments)?;
            }
        }
        for index in 0..self.ifunc_ids.len() {
            let id = self.ifunc_ids[index];
            let attachments: Vec<_> = self.module.globals[id]
                .metadata()
                .iter()
                .filter(|attachment| attachment.kind != "dbg")
                .cloned()
                .collect();
            if !attachments.is_empty() {
                let value = self.globals[id.index()];
                self.write_global_decl_attachment(value, &attachments)?;
            }
        }
        for index in 0..self.global_ids.len() {
            let id = self.global_ids[index];
            let attachments: Vec<_> = self.module.globals[id]
                .metadata()
                .iter()
                .filter(|attachment| self.global_attachment_is_live(attachment))
                .cloned()
                .collect();
            if !attachments.is_empty() {
                let value = self.globals[id.index()];
                self.write_global_decl_attachment(value, &attachments)?;
            }
        }
        Ok(())
    }

    fn debug_metadata_id(&self, id: MetadataId) -> Result<u64> {
        self.metadata_ids
            .get(id.index())
            .copied()
            .filter(|value| *value != 0)
            .ok_or_else(|| Error::bitcode("debug metadata operand is not emitted"))
    }

    fn debug_opt_id(&self, id: Option<MetadataId>) -> Result<u64> {
        match id {
            Some(id) => self.debug_metadata_id(id),
            None => Ok(0),
        }
    }

    fn debug_plain_int(&self, id: Option<MetadataId>) -> Option<u64> {
        let id = id?;
        let Metadata::Value { value, .. } = self.module.metadata(id) else {
            return None;
        };
        match &self.module.constant(*value).kind {
            ConstKind::Int(value) if *value <= u128::from(u64::MAX) => Some(*value as u64),
            _ => None,
        }
    }

    fn write_location_record(&mut self, distinct: bool, location: &DebugLocation) -> Result<()> {
        let mut record = std::mem::take(&mut self.record_scratch);
        record.clear();
        record.push(u64::from(distinct));
        record.push(u64::from(location.line));
        record.push(u64::from(location.column));
        let scope = location
            .scope
            .ok_or_else(|| Error::bitcode("DILocation has no scope"))?;
        record.push(self.debug_metadata_id(scope)? - 1);
        record.push(self.debug_opt_id(location.inlined_at)?);
        record.push(u64::from(location.implicit_code));
        if location.atom_group != 0 || location.atom_rank != 0 {
            record.push(location.atom_group);
            record.push(u64::from(location.atom_rank));
        }
        self.stream.emit_record(METADATA_LOCATION, &record);
        self.record_scratch = record;
        Ok(())
    }

    fn write_debug_record(&mut self, node: &DebugNode) -> Result<()> {
        let mut record = std::mem::take(&mut self.record_scratch);
        record.clear();
        match &node.kind {
            DebugKind::File {
                filename,
                directory,
                checksum_kind,
                checksum,
                source,
            } => {
                record.push(u64::from(node.distinct));
                record.push(self.debug_opt_id(*filename)?);
                record.push(self.debug_opt_id(*directory)?);
                record.push(u64::from(*checksum_kind));
                record.push(self.debug_opt_id(*checksum)?);
                if let Some(source) = source {
                    record.push(self.debug_opt_id(Some(*source))?);
                }
                self.stream.emit_record(METADATA_FILE, &record);
            }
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
            } => {
                let plain_size = self.debug_plain_int(*size).filter(|value| *value != 0);
                let size_is_metadata = if size.is_some() && plain_size.is_none() {
                    2
                } else {
                    0
                };
                record.push(size_is_metadata | u64::from(node.distinct));
                record.push(u64::from(*tag));
                record.push(self.debug_opt_id(*name)?);
                record.push(match plain_size {
                    Some(value) => value,
                    None if size_is_metadata != 0 => self.debug_opt_id(*size)?,
                    None => 0,
                });
                record.push(u64::from(*align));
                record.push(u64::from(*encoding));
                record.push(u64::from(*flags));
                if *extra_inhabitants != 0
                    || *data_size != 0
                    || file.is_some()
                    || *line != 0
                    || scope.is_some()
                {
                    record.push(u64::from(*extra_inhabitants));
                    record.push(u64::from(*data_size));
                    record.push(self.debug_opt_id(*file)?);
                    record.push(u64::from(*line));
                    record.push(self.debug_opt_id(*scope)?);
                }
                self.stream.emit_record(METADATA_BASIC_TYPE, &record);
            }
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
            } => {
                let plain_size = self.debug_plain_int(*size).filter(|value| *value != 0);
                let size_is_metadata = if size.is_some() && plain_size.is_none() {
                    2
                } else {
                    0
                };
                let size_field = match plain_size {
                    Some(value) => value,
                    None if size_is_metadata != 0 => self.debug_opt_id(*size)?,
                    None => 0,
                };
                record.push(size_is_metadata | u64::from(node.distinct));
                record.push(u64::from(*tag));
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*string_length)?);
                record.push(self.debug_opt_id(*string_length_exp)?);
                record.push(self.debug_opt_id(*string_location_exp)?);
                record.push(size_field);
                record.push(u64::from(*align));
                record.push(u64::from(*encoding));
                let _ = char_type;
                self.stream.emit_record(METADATA_STRING_TYPE, &record);
            }
            DebugKind::Macro {
                macinfo,
                line,
                name,
                value,
            } => {
                record.push(u64::from(node.distinct));
                record.push(u64::from(*macinfo));
                record.push(u64::from(*line));
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*value)?);
                self.stream.emit_record(METADATA_MACRO, &record);
            }
            DebugKind::MacroFile {
                macinfo,
                line,
                file,
                nodes,
            } => {
                record.push(u64::from(node.distinct));
                record.push(u64::from(*macinfo));
                record.push(u64::from(*line));
                record.push(self.debug_opt_id(*file)?);
                record.push(self.debug_opt_id(*nodes)?);
                self.stream.emit_record(METADATA_MACRO_FILE, &record);
            }
            DebugKind::TemplateTypeParameter {
                name,
                ty,
                defaulted,
            } => {
                record.push(u64::from(node.distinct));
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*ty)?);
                record.push(u64::from(*defaulted));
                self.stream.emit_record(METADATA_TEMPLATE_TYPE, &record);
            }
            DebugKind::TemplateValueParameter {
                tag,
                name,
                ty,
                defaulted,
                value,
            } => {
                record.push(u64::from(node.distinct));
                record.push(u64::from(*tag));
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*ty)?);
                record.push(u64::from(*defaulted));
                record.push(self.debug_opt_id(*value)?);
                self.stream.emit_record(METADATA_TEMPLATE_VALUE, &record);
            }
            DebugKind::Namespace {
                scope,
                name,
                export_symbols,
            } => {
                record.push(u64::from(node.distinct) | (u64::from(*export_symbols) << 1));
                record.push(self.debug_opt_id(*scope)?);
                record.push(self.debug_opt_id(*name)?);
                self.stream.emit_record(METADATA_NAMESPACE, &record);
            }
            DebugKind::ImportedEntity {
                tag,
                name,
                scope,
                entity,
                file,
                line,
                elements,
            } => {
                record.push(u64::from(node.distinct));
                record.push(u64::from(*tag));
                record.push(self.debug_opt_id(*scope)?);
                record.push(self.debug_opt_id(*entity)?);
                record.push(u64::from(*line));
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*file)?);
                record.push(self.debug_opt_id(*elements)?);
                self.stream.emit_record(METADATA_IMPORTED_ENTITY, &record);
            }
            DebugKind::GlobalVariable {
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
            } => {
                record.push(u64::from(node.distinct) | 4);
                record.push(self.debug_opt_id(*scope)?);
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*linkage_name)?);
                record.push(self.debug_opt_id(*file)?);
                record.push(u64::from(*line));
                record.push(self.debug_opt_id(*ty)?);
                record.push(u64::from(*is_local));
                record.push(u64::from(*is_definition));
                record.push(self.debug_opt_id(*declaration)?);
                record.push(self.debug_opt_id(*template_params)?);
                record.push(u64::from(*align));
                record.push(self.debug_opt_id(*annotations)?);
                self.stream.emit_record(METADATA_GLOBAL_VAR, &record);
            }
            DebugKind::GlobalVariableExpression {
                variable,
                expression,
            } => {
                record.push(u64::from(node.distinct));
                record.push(self.debug_opt_id(*variable)?);
                record.push(self.debug_opt_id(*expression)?);
                self.stream.emit_record(METADATA_GLOBAL_VAR_EXPR, &record);
            }
            DebugKind::DerivedType {
                tag,
                name,
                scope,
                file,
                line,
                base_type,
                size,
                align,
                offset,
                flags,
                extra_data,
                address_space,
                annotations,
                ptr_auth,
            } => {
                let plain_size = self.debug_plain_int(*size);
                let plain_offset = self.debug_plain_int(*offset);
                let size_is_metadata = (size.is_some() && plain_size.is_none())
                    || (offset.is_some() && plain_offset.is_none());
                let (size, offset) = if size_is_metadata {
                    (self.debug_opt_id(*size)?, self.debug_opt_id(*offset)?)
                } else {
                    (plain_size.unwrap_or(0), plain_offset.unwrap_or(0))
                };
                let flags_word = u64::from(node.distinct) | if size_is_metadata { 2 } else { 0 };
                record.push(flags_word);
                record.push(u64::from(*tag));
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*file)?);
                record.push(u64::from(*line));
                record.push(self.debug_opt_id(*scope)?);
                record.push(self.debug_opt_id(*base_type)?);
                record.push(size);
                record.push(u64::from(*align));
                record.push(offset);
                record.push(u64::from(*flags));
                record.push(self.debug_opt_id(*extra_data)?);
                record.push(address_space.map_or(0, |space| u64::from(space) + 1));
                record.push(self.debug_opt_id(*annotations)?);
                record.push(*ptr_auth);
                self.stream.emit_record(METADATA_DERIVED_TYPE, &record);
            }
            DebugKind::Enumerator {
                value,
                value_high,
                bit_width,
                is_unsigned,
                name,
            } => {
                record.push(u64::from(node.distinct) | (u64::from(*is_unsigned) << 1) | 4);
                record.push(u64::from(*bit_width));
                record.push(self.debug_opt_id(*name)?);
                let word_count = bit_width.div_ceil(64).max(1);
                for index in 0..word_count {
                    let raw = match index {
                        0 => *value as u64,
                        1 => (*value >> 64) as u64,
                        2 => *value_high,
                        _ => 0,
                    };
                    let rotated = if (raw as i64) >= 0 {
                        raw << 1
                    } else {
                        raw.wrapping_neg() << 1 | 1
                    };
                    record.push(rotated);
                }
                self.stream.emit_record(METADATA_ENUMERATOR, &record);
            }
            DebugKind::Subrange {
                count,
                lower_bound,
                upper_bound,
                stride,
            } => {
                record.push(u64::from(node.distinct) | 4);
                record.push(self.debug_opt_id(*count)?);
                record.push(self.debug_opt_id(*lower_bound)?);
                record.push(self.debug_opt_id(*upper_bound)?);
                record.push(self.debug_opt_id(*stride)?);
                self.stream.emit_record(METADATA_SUBRANGE, &record);
            }
            DebugKind::GenericSubrange {
                count,
                lower_bound,
                upper_bound,
                stride,
            } => {
                record.push(u64::from(node.distinct));
                record.push(self.debug_opt_id(*count)?);
                record.push(self.debug_opt_id(*lower_bound)?);
                record.push(self.debug_opt_id(*upper_bound)?);
                record.push(self.debug_opt_id(*stride)?);
                self.stream.emit_record(METADATA_GENERIC_SUBRANGE, &record);
            }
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
            } => {
                record.push(u64::from(node.distinct) | 2);
                record.push(u64::from(*tag));
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*size)?);
                record.push(u64::from(*align));
                record.push(u64::from(*encoding));
                record.push(u64::from(*flags));
                record.push(u64::from(*kind));
                record.push(*factor);
                for value in [*numerator, *denominator] {
                    let bits = 128 - value.leading_zeros();
                    let bits = bits.max(1);
                    let words: u32 = if bits > 64 { 2 } else { 1 };
                    record.push((u64::from(words) << 32) | u64::from(bits));
                    let mut push_word = |word: u64| {
                        if (word as i64) >= 0 {
                            record.push(word << 1);
                        } else {
                            record.push((word.wrapping_neg() << 1) | 1);
                        }
                    };
                    push_word(value as u64);
                    if words == 2 {
                        push_word((value >> 64) as u64);
                    }
                }
                record.push(self.debug_opt_id(*file)?);
                record.push(u64::from(*line));
                record.push(self.debug_opt_id(*scope)?);
                self.stream.emit_record(METADATA_FIXED_POINT_TYPE, &record);
            }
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
            } => {
                record.push(u64::from(node.distinct) | 2);
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*file)?);
                record.push(u64::from(*line));
                record.push(self.debug_opt_id(*scope)?);
                record.push(self.debug_opt_id(*size)?);
                record.push(u64::from(*align));
                record.push(u64::from(*flags));
                record.push(self.debug_opt_id(*base_type)?);
                record.push(self.debug_opt_id(*lower_bound)?);
                record.push(self.debug_opt_id(*upper_bound)?);
                record.push(self.debug_opt_id(*stride)?);
                record.push(self.debug_opt_id(*bias)?);
                self.stream.emit_record(METADATA_SUBRANGE_TYPE, &record);
            }
            DebugKind::CompositeType {
                tag,
                name,
                scope,
                file,
                line,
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
            } => {
                let plain_size = self.debug_plain_int(*size).filter(|value| *value != 0);
                let plain_offset = self.debug_plain_int(*offset).filter(|value| *value != 0);
                let size_is_metadata = (size.is_some() && plain_size.is_none())
                    || (offset.is_some() && plain_offset.is_none());
                let (size, offset) = if size_is_metadata {
                    (self.debug_opt_id(*size)?, self.debug_opt_id(*offset)?)
                } else {
                    (plain_size.unwrap_or(0), plain_offset.unwrap_or(0))
                };
                let flags_word =
                    u64::from(node.distinct) | 2 | if size_is_metadata { 4 } else { 0 };
                record.push(flags_word);
                record.push(u64::from(*tag));
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*file)?);
                record.push(u64::from(*line));
                record.push(self.debug_opt_id(*scope)?);
                record.push(self.debug_opt_id(*base_type)?);
                record.push(size);
                record.push(u64::from(*align));
                record.push(offset);
                record.push(u64::from(*flags));
                record.push(self.debug_opt_id(*elements)?);
                record.push(u64::from(*runtime_lang));
                record.push(self.debug_opt_id(*vtable_holder)?);
                record.push(self.debug_opt_id(*template_params)?);
                record.push(self.debug_opt_id(*identifier)?);
                record.push(self.debug_opt_id(*discriminator)?);
                record.push(self.debug_opt_id(*data_location)?);
                record.push(self.debug_opt_id(*associated)?);
                record.push(self.debug_opt_id(*allocated)?);
                record.push(self.debug_opt_id(*rank)?);
                record.push(self.debug_opt_id(*annotations)?);
                if *num_extra_inhabitants != 0
                    || specification.is_some()
                    || enum_kind.is_some()
                    || bit_stride.is_some()
                {
                    record.push(u64::from(*num_extra_inhabitants));
                    record.push(self.debug_opt_id(*specification)?);
                    record.push(u64::from(enum_kind.unwrap_or(u32::MAX)));
                    record.push(self.debug_opt_id(*bit_stride)?);
                }
                self.stream.emit_record(METADATA_COMPOSITE_TYPE, &record);
            }
            DebugKind::SubroutineType { flags, cc, types } => {
                record.push(u64::from(node.distinct) | 2);
                record.push(u64::from(*flags));
                record.push(self.debug_opt_id(*types)?);
                record.push(u64::from(*cc));
                self.stream.emit_record(METADATA_SUBROUTINE_TYPE, &record);
            }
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
            } => {
                record.push(1);
                record.push(*language);
                record.push(self.debug_opt_id(*file)?);
                record.push(self.debug_opt_id(*producer)?);
                record.push(u64::from(*is_optimized));
                record.push(self.debug_opt_id(*flags)?);
                record.push(u64::from(*runtime_version));
                record.push(self.debug_opt_id(*split_debug_filename)?);
                record.push(u64::from(*emission_kind));
                record.push(self.debug_opt_id(*enums)?);
                record.push(self.debug_opt_id(*retained_types)?);
                record.push(0);
                record.push(self.debug_opt_id(*globals)?);
                record.push(self.debug_opt_id(*imports)?);
                record.push(*dwo_id);
                record.push(self.debug_opt_id(*macros)?);
                record.push(u64::from(*split_debug_inlining));
                record.push(u64::from(*debug_info_for_profiling));
                record.push(u64::from(*name_table_kind));
                record.push(u64::from(*ranges_base_address));
                record.push(self.debug_opt_id(*sysroot)?);
                record.push(self.debug_opt_id(*sdk)?);
                if *dialect > 2 {
                    return Err(Error::bitcode("DICompileUnit dialect is out of range"));
                }
                if *source_language_version != 0 && *language & (1u64 << 63) == 0 {
                    return Err(Error::bitcode(
                        "DICompileUnit sourceLanguageVersion requires a versioned language",
                    ));
                }
                if *source_language_version != 0 || *dialect != 0 {
                    record.push(u64::from(*source_language_version));
                    record.push(u64::from(*dialect));
                }
                self.stream.emit_record(METADATA_COMPILE_UNIT, &record);
            }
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
            } => {
                record.push(u64::from(node.distinct) | 2 | 4);
                record.push(self.debug_opt_id(*scope)?);
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*linkage_name)?);
                record.push(self.debug_opt_id(*file)?);
                record.push(u64::from(*line));
                record.push(self.debug_opt_id(*ty)?);
                record.push(u64::from(*scope_line));
                record.push(self.debug_opt_id(*containing_type)?);
                record.push(u64::from(*sp_flags));
                record.push(u64::from(*virtual_index));
                record.push(u64::from(*flags));
                record.push(self.debug_opt_id(*unit)?);
                record.push(self.debug_opt_id(*template_params)?);
                record.push(self.debug_opt_id(*declaration)?);
                record.push(self.debug_opt_id(*retained_nodes)?);
                record.push(*this_adjustment as u64);
                record.push(self.debug_opt_id(*thrown_types)?);
                record.push(self.debug_opt_id(*annotations)?);
                record.push(self.debug_opt_id(*target_func_name)?);
                record.push(u64::from(*key_instructions));
                self.stream.emit_record(METADATA_SUBPROGRAM, &record);
            }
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
            } => {
                record.push(u64::from(node.distinct) | 2);
                record.push(self.debug_opt_id(*scope)?);
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*file)?);
                record.push(u64::from(*line));
                record.push(self.debug_opt_id(*ty)?);
                record.push(u64::from(*arg));
                record.push(u64::from(*flags));
                record.push(u64::from(*align));
                record.push(self.debug_opt_id(*annotations)?);
                self.stream.emit_record(METADATA_LOCAL_VAR, &record);
            }
            DebugKind::LexicalBlock {
                scope,
                file,
                line,
                column,
            } => {
                record.push(u64::from(node.distinct));
                record.push(self.debug_opt_id(*scope)?);
                record.push(self.debug_opt_id(*file)?);
                record.push(u64::from(*line));
                record.push(u64::from(*column));
                self.stream.emit_record(METADATA_LEXICAL_BLOCK, &record);
            }
            DebugKind::LexicalBlockFile {
                scope,
                file,
                discriminator,
            } => {
                record.push(u64::from(node.distinct));
                record.push(self.debug_opt_id(*scope)?);
                record.push(self.debug_opt_id(*file)?);
                record.push(u64::from(*discriminator));
                self.stream
                    .emit_record(METADATA_LEXICAL_BLOCK_FILE, &record);
            }
            DebugKind::Expression { elements } => {
                record.push(u64::from(node.distinct) | (3 << 1));
                record.extend(elements.iter().copied());
                self.stream.emit_record(METADATA_EXPRESSION, &record);
            }
            DebugKind::ArgList { values } => {
                for value in values {
                    record.push(u64::from(self.metadata_value_id(*value)?));
                }
                self.stream.emit_record(METADATA_ARG_LIST, &record);
            }
            DebugKind::Label {
                scope,
                name,
                file,
                line,
                column,
                is_artificial,
                coro_suspend_idx,
            } => {
                record.push(u64::from(node.distinct) | (u64::from(*is_artificial) << 1));
                record.push(self.debug_opt_id(*scope)?);
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*file)?);
                record.push(u64::from(*line));
                if *column != 0 || *is_artificial || coro_suspend_idx.is_some() {
                    record.push(u64::from(*column));
                    record.push(coro_suspend_idx.map_or(u64::MAX, u64::from));
                }
                self.stream.emit_record(METADATA_LABEL, &record);
            }
            DebugKind::CommonBlock {
                scope,
                declaration,
                name,
                file,
                line,
            } => {
                record.push(u64::from(node.distinct));
                record.push(self.debug_opt_id(*scope)?);
                record.push(self.debug_opt_id(*declaration)?);
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*file)?);
                record.push(u64::from(*line));
                self.stream.emit_record(METADATA_COMMON_BLOCK, &record);
            }
            DebugKind::Module {
                file,
                scope,
                name,
                config_macros,
                include_path,
                apinotes,
                line,
                is_decl,
            } => {
                record.push(u64::from(node.distinct));
                record.push(self.debug_opt_id(*file)?);
                record.push(self.debug_opt_id(*scope)?);
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*config_macros)?);
                record.push(self.debug_opt_id(*include_path)?);
                record.push(self.debug_opt_id(*apinotes)?);
                record.push(u64::from(*line));
                record.push(u64::from(*is_decl));
                self.stream.emit_record(METADATA_MODULE, &record);
            }
            DebugKind::ObjCProperty {
                name,
                file,
                line,
                setter,
                getter,
                attributes,
                ty,
            } => {
                record.push(u64::from(node.distinct));
                record.push(self.debug_opt_id(*name)?);
                record.push(self.debug_opt_id(*file)?);
                record.push(u64::from(*line));
                record.push(self.debug_opt_id(*setter)?);
                record.push(self.debug_opt_id(*getter)?);
                record.push(u64::from(*attributes));
                record.push(self.debug_opt_id(*ty)?);
                self.stream.emit_record(METADATA_OBJC_PROPERTY, &record);
            }
            DebugKind::Generic {
                tag,
                header,
                operands,
            } => {
                record.push(u64::from(node.distinct));
                record.push(u64::from(*tag));
                record.push(0);
                record.push(self.debug_opt_id(*header)?);
                for operand in operands {
                    record.push(self.debug_opt_id(Some(*operand))?);
                }
                self.stream.emit_record(METADATA_GENERIC_DEBUG, &record);
            }
            DebugKind::AssignId => {
                record.push(u64::from(node.distinct));
                self.stream.emit_record(METADATA_ASSIGN_ID, &record);
            }
        }
        self.record_scratch = record;
        Ok(())
    }

    fn write_metadata_strings(&mut self) {
        // `enumerate_metadata_ids` places every string before the other kinds.
        let mut strings = Vec::new();
        for id in &self.metadata_order {
            let Metadata::String(text) = self.module.metadata(*id) else {
                break;
            };
            strings.push(&text[..]);
        }
        if strings.is_empty() {
            return;
        }
        let mut blob = Vec::new();
        let mut sizes = Vec::new();
        let mut bits = 0u64;
        let mut bit_count = 0u32;
        for text in &strings {
            let mut value = text.len() as u64;
            loop {
                let chunk = if value >= 32 {
                    (value & 31) | 32
                } else {
                    value
                };
                bits |= chunk << bit_count;
                bit_count += 6;
                if bit_count >= 32 {
                    sizes.extend_from_slice(&(bits as u32).to_le_bytes());
                    bits >>= 32;
                    bit_count -= 32;
                }
                if value < 32 {
                    break;
                }
                value >>= 5;
            }
        }
        if bit_count > 0 {
            sizes.extend_from_slice(&(bits as u32).to_le_bytes());
        }
        let sizes_len = sizes.len() as u64;
        blob.extend_from_slice(&sizes);
        for text in &strings {
            blob.extend_from_slice(text);
        }
        let abbrev = self.stream.define_abbrev(&[
            AbbrevOp::Literal(u64::from(METADATA_STRINGS)),
            AbbrevOp::Vbr(6),
            AbbrevOp::Vbr(6),
            AbbrevOp::Blob,
        ]);
        self.stream
            .emit_blob_record_with_prefix(abbrev, &[strings.len() as u64, sizes_len], &blob);
    }

    fn write_metadata(&mut self) -> Result<()> {
        if self.module.metadata.is_empty() && self.module.named_metadata.is_empty() {
            return Ok(());
        }
        self.stream.enter_subblock(METADATA_BLOCK, 4);
        self.stream.begin_deferred_records(DEFERRED_METADATA);
        self.write_metadata_strings();
        for index in 0..self.metadata_order.len() {
            let id = self.metadata_order[index];
            let metadata =
                std::mem::replace(self.module.metadata.get_mut(id), Metadata::Placeholder);
            let result = match &metadata {
                Metadata::Placeholder => Err(Error::bitcode("unresolved metadata placeholder")),
                Metadata::String(_) => Ok(()),
                Metadata::Value { ty, value } => {
                    let operands = [
                        self.type_index(*ty)? as u64,
                        self.const_value_id(*value)? as u64,
                    ];
                    self.stream.emit_record(METADATA_VALUE, &operands);
                    Ok(())
                }
                Metadata::LocalValue { .. } => Err(Error::bitcode(
                    "function-local metadata cannot be emitted in the module block",
                )),
                Metadata::Debug(node) => self.write_debug_record(node),
                Metadata::Location { distinct, location } => {
                    self.write_location_record(*distinct, location)
                }
                Metadata::Node { distinct, operands } => {
                    let mut record = std::mem::take(&mut self.record_scratch);
                    record.clear();
                    record.reserve(operands.len());
                    for operand in operands {
                        let operand = match operand {
                            MetadataOperand::Null => 0,
                            MetadataOperand::Inline(id) | MetadataOperand::Node(id) => *self
                                .metadata_ids
                                .get(id.index())
                                .filter(|value| **value != 0)
                                .ok_or_else(|| Error::bitcode("metadata operand is not emitted"))?,
                        };
                        record.push(operand);
                    }
                    let code = if *distinct {
                        METADATA_DISTINCT_NODE
                    } else {
                        METADATA_NODE
                    };
                    self.stream.emit_record(code, &record);
                    self.record_scratch = record;
                    Ok(())
                }
            };
            *self.module.metadata.get_mut(id) = metadata;
            result?;
        }
        for (name, named_nodes) in &self.module.named_metadata {
            let name = self.module.name(*name);
            let operands: Vec<u64> = llvm_rust_ir::encode_name_bytes(name)
                .into_iter()
                .map(u64::from)
                .collect();
            self.stream.emit_record(METADATA_NAME, &operands);
            let mut record = Vec::with_capacity(named_nodes.len());
            for id in named_nodes {
                let value = *self
                    .metadata_ids
                    .get(id.index())
                    .filter(|value| **value != 0)
                    .ok_or_else(|| Error::bitcode("named metadata is not emitted"))?;
                record.push(value - 1);
            }
            self.stream.emit_record(METADATA_NAMED_NODE, &record);
        }
        self.write_global_decl_attachments()?;
        self.stream.end_deferred_records();
        self.stream.exit_block();
        Ok(())
    }

    fn write_use_list_block(
        &mut self,
        function: Option<FuncId>,
        body: Option<&Function>,
    ) -> Result<()> {
        // Most functions, and most modules, have no use-list order.
        if self
            .use_list_orders_by_scope
            .get(&function)
            .is_none_or(|indices| indices.is_empty())
        {
            return Ok(());
        }
        let block_positions: FastHashMap<BlockId, u32> = body
            .map(|body| {
                body.blocks_in_order()
                    .enumerate()
                    .filter_map(|(index, (id, _))| {
                        u32::try_from(index).ok().map(|index| (id, index))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut records = Vec::new();
        if let Some(indices) = self.use_list_orders_by_scope.get(&function) {
            for &index in indices {
                let order = &self.module.use_list_orders[index];
                if matches!(order.target, UseListTarget::Block(_)) && body.is_none() {
                    return Err(Error::bitcode("use-list block has no function"));
                }
                // predictValueUseListOrderImpl: a list the reader already
                // builds in the wanted order needs no record.
                let ranks = &self.use_list_records[index];
                if !matches!(order.target, UseListTarget::Block(_))
                    && ranks
                        .iter()
                        .enumerate()
                        .all(|(at, rank)| *rank as usize == at)
                {
                    continue;
                }
                let value = self.use_list_value_id(order, &block_positions)?;
                let mut record: Vec<u64> = self.use_list_records[index]
                    .iter()
                    .map(|index| u64::from(*index))
                    .collect();
                record.push(u64::from(value));
                records.push((matches!(order.target, UseListTarget::Block(_)), record));
            }
        }
        if records.is_empty() {
            return Ok(());
        }
        self.stream.enter_subblock(USELIST_BLOCK, 3);
        for (is_block, record) in records {
            let code = if is_block {
                USELIST_CODE_BB
            } else {
                USELIST_CODE_DEFAULT
            };
            self.stream.emit_record(code, &record);
        }
        self.stream.exit_block();
        Ok(())
    }

    fn use_list_value_id(
        &self,
        order: &UseListOrder,
        block_positions: &FastHashMap<BlockId, u32>,
    ) -> Result<u32> {
        match order.target {
            UseListTarget::Local(id) => self
                .local_values
                .get(id as usize)
                .copied()
                .filter(|value| *value != u32::MAX)
                .ok_or_else(|| Error::bitcode("use-list local is not emitted")),
            UseListTarget::Const(id) => self.const_value_id(id),
            UseListTarget::Global(id) => self
                .globals
                .get(id.index())
                .copied()
                .filter(|value| *value != u32::MAX)
                .ok_or_else(|| Error::bitcode("use-list global is not emitted")),
            UseListTarget::Function(id) => self
                .functions
                .get(id.index())
                .copied()
                .filter(|value| *value != u32::MAX)
                .ok_or_else(|| Error::bitcode("use-list function is not emitted")),
            UseListTarget::Block(block) => block_positions
                .get(&block)
                .copied()
                .ok_or_else(|| Error::bitcode("use-list block is not emitted")),
        }
    }

    fn write_operand_bundle_tags(&mut self) {
        if self.operand_bundle_tags.is_empty() {
            return;
        }
        self.stream.enter_subblock(OPERAND_BUNDLE_TAGS_BLOCK, 3);
        let tags = self.operand_bundle_tags.clone();
        for tag in tags {
            let operands: Vec<u64> = llvm_rust_ir::encode_name_bytes(&tag)
                .into_iter()
                .map(u64::from)
                .collect();
            self.stream.emit_record(OPERAND_BUNDLE_TAG, &operands);
        }
        self.stream.exit_block();
    }

    fn write_sync_scope_names(&mut self) {
        self.stream.enter_subblock(SYNC_SCOPE_NAMES_BLOCK, 2);
        let names = self.sync_scope_names.clone();
        for name in names {
            let operands: Vec<u64> = llvm_rust_ir::encode_name_bytes(&name)
                .into_iter()
                .map(u64::from)
                .collect();
            self.stream.emit_record(SYNC_SCOPE_NAME, &operands);
        }
        self.stream.exit_block();
    }

    fn syncscope_code(&self, syncscope: &llvm_rust_ir::SyncScope) -> Result<u64> {
        if let Some(code) = syncscope.builtin_code() {
            return Ok(code);
        }
        let llvm_rust_ir::SyncScope::Custom(index) = syncscope else {
            unreachable!("built-in sync scopes return above");
        };
        let name = self
            .module
            .sync_scope_name(*index)
            .ok_or_else(|| Error::bitcode("sync scope index is out of range"))?;
        self.sync_scope_ids
            .get(name)
            .copied()
            .ok_or_else(|| Error::bitcode("sync scope name was not interned"))
    }

    fn write_operand_bundles(&mut self, data: &CallData, inst_id: u32) -> Result<()> {
        for bundle in &data.operand_bundles {
            let tag = self
                .operand_bundle_ids
                .get(&bundle.tag)
                .copied()
                .ok_or_else(|| Error::bitcode("operand bundle tag was not interned"))?;
            let mut operands = Operands::new();
            operands.push(u64::from(tag));
            for input in &bundle.inputs {
                if let OperandKind::Metadata(id) = input.kind() {
                    operands.push(OB_METADATA);
                    let value_id = self.metadata_value_id(id)?;
                    operands.push(inst_id.wrapping_sub(value_id) as u64);
                } else {
                    self.push_value_and_type(&mut operands, input, inst_id)?;
                }
            }
            self.stream.emit_record(FUNC_INST_OPERAND_BUNDLE, &operands);
        }
        Ok(())
    }

    fn write_constants(&mut self) -> Result<()> {
        if self.constants.is_empty() {
            return Ok(());
        }
        self.stream.enter_subblock(CONSTANTS_BLOCK, 4);
        self.stream.begin_deferred_records(DEFERRED_CONSTANTS);
        let mut current_type = None;
        let constants = self.constants.clone();
        for id in constants {
            let constant = self.module.constant(id).clone();
            let type_id = self.type_index(constant.ty)?;
            if current_type != Some(type_id) {
                self.stream.emit_record(CST_SETTYPE, &[type_id as u64]);
                current_type = Some(type_id);
            }
            match constant.kind {
                ConstKind::Null | ConstKind::ZeroInitializer => {
                    self.stream.emit_record(CST_NULL, &[]);
                }
                ConstKind::Undef => self.stream.emit_record(CST_UNDEF, &[]),
                ConstKind::Poison => self.stream.emit_record(CST_POISON, &[]),
                ConstKind::Int(value) => {
                    let bits = self.module.types.get(constant.ty).int_bits().unwrap_or(64);
                    if bits > 128 {
                        if value == 0 {
                            self.stream.emit_record(CST_NULL, &[]);
                            continue;
                        }
                        return Err(Error::bitcode(format!(
                            "integer constants wider than 128 bits are not supported (i{bits})"
                        )));
                    }
                    let byte = matches!(self.module.types.get(constant.ty), Type::Byte(_));
                    if bits > 64 {
                        let low = value as u64;
                        let high = (value >> 64) as u64;
                        let mut operands = vec![encode_signed(low as i64)];
                        if high != 0 {
                            operands.push(encode_signed(high as i64));
                        }
                        let code = if byte {
                            CST_WIDE_BYTE
                        } else {
                            CST_WIDE_INTEGER
                        };
                        self.stream.emit_record(code, &operands);
                    } else {
                        let signed = sign_extend(value, bits);
                        let code = if byte { CST_BYTE } else { CST_INTEGER };
                        self.stream.emit_record(code, &[encode_signed(signed)]);
                    }
                }
                ConstKind::Float(bits) => {
                    let words = self.float_words(constant.ty, bits)?;
                    self.stream.emit_record(CST_FLOAT, &words);
                }
                ConstKind::Float128(bits) => {
                    let words = self.float128_words(constant.ty, bits)?;
                    self.stream.emit_record(CST_FLOAT, &words);
                }
                ConstKind::MetadataString(_) => {
                    return Err(Error::bitcode(
                        "metadata strings are not supported in bitcode yet",
                    ));
                }
                ConstKind::Expr(expr) => match expr {
                    ConstExpr::Gep(gep) => {
                        let GepExpr {
                            flags,
                            inrange,
                            source_ty,
                            ptr,
                            indices,
                        } = *gep;
                        let mut operands = vec![self.type_index(source_ty)? as u64];
                        if let Some((lower, upper)) = inrange {
                            operands.push(u64::from(flags));
                            operands.push(64);
                            operands.push(encode_signed(lower as i64));
                            operands.push(encode_signed(upper as i64));
                        } else {
                            operands.push(u64::from(flags));
                        }
                        operands.push(self.type_index(ptr.ty)? as u64);
                        operands.push(self.operand_value_id(&ptr)? as u64);
                        for index in indices {
                            operands.push(self.type_index(index.ty)? as u64);
                            operands.push(self.operand_value_id(&index.value)? as u64);
                        }
                        let code = if inrange.is_some() {
                            CST_CE_GEP_WITH_INRANGE
                        } else {
                            CST_CE_GEP
                        };
                        self.stream.emit_record(code, &operands);
                    }
                    ConstExpr::Cast { op, value } => {
                        let operands = [
                            encode_cast_op(op),
                            self.type_index(value.ty)? as u64,
                            self.operand_value_id(&value)? as u64,
                        ];
                        self.stream.emit_record(CST_CE_CAST, &operands);
                    }
                    ConstExpr::DsoLocalEquivalent { value } => {
                        let operands = [
                            self.type_index(value.ty)? as u64,
                            self.operand_value_id(&value)? as u64,
                        ];
                        self.stream.emit_record(CST_DSO_LOCAL_EQUIVALENT, &operands);
                    }
                    ConstExpr::NoCfi { value } => {
                        let operands = [
                            self.type_index(value.ty)? as u64,
                            self.operand_value_id(&value)? as u64,
                        ];
                        self.stream.emit_record(CST_NO_CFI_VALUE, &operands);
                    }
                    ConstExpr::Unary { op, value } => {
                        let operands = [u64::from(op), self.operand_value_id(&value)? as u64];
                        self.stream.emit_record(CST_CE_UNOP, &operands);
                    }
                    ConstExpr::Select {
                        cond,
                        true_value,
                        false_value,
                    } => {
                        let operands = [
                            self.operand_value_id(&cond)? as u64,
                            self.operand_value_id(&true_value)? as u64,
                            self.operand_value_id(&false_value)? as u64,
                        ];
                        self.stream.emit_record(CST_CE_SELECT, &operands);
                    }
                    ConstExpr::Cmp {
                        pred,
                        is_float,
                        lhs,
                        rhs,
                    } => {
                        let pred = if is_float {
                            pred
                        } else {
                            pred.saturating_add(32)
                        };
                        let operands = [
                            self.type_index(lhs.ty)? as u64,
                            self.operand_value_id(&lhs)? as u64,
                            self.operand_value_id(&rhs)? as u64,
                            u64::from(pred),
                        ];
                        self.stream.emit_record(CST_CE_CMP, &operands);
                    }
                    ConstExpr::Binary {
                        op,
                        lhs,
                        rhs,
                        flags,
                    } => {
                        let mut operands = vec![
                            binop_code(op) as u64,
                            self.operand_value_id(&lhs)? as u64,
                            self.operand_value_id(&rhs)? as u64,
                        ];
                        if flags != 0 {
                            operands.push(u64::from(flags));
                        }
                        self.stream.emit_record(CST_CE_BINOP, &operands);
                    }
                    ConstExpr::InsertElement {
                        vector,
                        value,
                        index,
                    } => {
                        let operands = [
                            self.operand_value_id(&vector)? as u64,
                            self.operand_value_id(&value)? as u64,
                            self.operand_value_id(&index)? as u64,
                        ];
                        self.stream.emit_record(CST_CE_INSERTELT, &operands);
                    }
                    ConstExpr::ExtractElement { vector, index } => {
                        let operands = [
                            self.type_index(vector.ty)? as u64,
                            self.operand_value_id(&vector)? as u64,
                            self.type_index(index.ty)? as u64,
                            self.operand_value_id(&index)? as u64,
                        ];
                        self.stream.emit_record(CST_CE_EXTRACTELT, &operands);
                    }
                    ConstExpr::ShuffleVector { lhs, rhs, mask } => {
                        let mut operands = Vec::with_capacity(4);
                        let code = if lhs.ty == constant.ty {
                            CST_CE_SHUFFLEVEC
                        } else {
                            operands.push(self.type_index(lhs.ty)? as u64);
                            CST_CE_SHUFVEC_EX
                        };
                        operands.push(self.operand_value_id(&lhs)? as u64);
                        operands.push(self.operand_value_id(&rhs)? as u64);
                        operands.push(self.operand_value_id(&mask)? as u64);
                        self.stream.emit_record(code, &operands);
                    }
                    ConstExpr::Ptrauth { operands } => {
                        let mut values = Vec::with_capacity(operands.len());
                        for operand in operands {
                            values.push(self.operand_value_id(&operand)? as u64);
                        }
                        let code = if values.len() == 5 {
                            CST_PTRAUTH2
                        } else {
                            CST_PTRAUTH
                        };
                        self.stream.emit_record(code, &values);
                    }
                },
                ConstKind::BlockAddress { function, block } => {
                    let function_ref = self
                        .module
                        .functions
                        .try_get(function)
                        .ok_or_else(|| Error::bitcode("unknown blockaddress function"))?;
                    let function_ty = function_ref.ty;
                    if function_ref.blocks.try_get(block).is_none() {
                        return Err(Error::bitcode("unknown blockaddress block"));
                    }
                    let block_index = block_index(function_ref, block)?;
                    let function_value = self
                        .functions
                        .get(function.index())
                        .copied()
                        .filter(|index| *index != u32::MAX)
                        .ok_or_else(|| Error::bitcode("unknown blockaddress function value"))?;
                    let operands = [
                        self.type_index(function_ty)? as u64,
                        function_value as u64,
                        block_index as u64,
                    ];
                    self.stream.emit_record(CST_BLOCKADDRESS, &operands);
                }
                ConstKind::InlineAsm(data) => {
                    let InlineAsmData {
                        fn_ty,
                        asm,
                        constraints,
                        sideeffect,
                        alignstack,
                        inteldialect,
                        unwind,
                    } = *data;
                    let flags = sideeffect as u64
                        | (alignstack as u64) << 1
                        | (inteldialect as u64) << 2
                        | (unwind as u64) << 3;
                    let mut operands = Vec::with_capacity(3 + asm.len() + 1 + constraints.len());
                    operands.push(self.type_index(fn_ty)? as u64);
                    operands.push(flags);
                    operands.push(asm.len() as u64);
                    operands.extend(asm.iter().map(|byte| *byte as u64));
                    operands.push(constraints.len() as u64);
                    operands.extend(constraints.iter().map(|byte| *byte as u64));
                    self.stream.emit_record(CST_INLINEASM, &operands);
                }
                ConstKind::String(bytes) => {
                    let operands: Vec<u64> = bytes.iter().map(|b| *b as u64).collect();
                    self.stream.emit_record(CST_STRING, &operands);
                }
                ConstKind::Aggregate(elements) => {
                    let mut operands = Vec::with_capacity(elements.len());
                    for element in elements {
                        operands.push(self.const_value_id(element)? as u64);
                    }
                    self.stream.emit_record(CST_AGGREGATE, &operands);
                }
                ConstKind::Global(_) | ConstKind::Function(_) => {
                    return Err(Error::bitcode("global constant emitted as a record"));
                }
            }
        }
        self.stream.end_deferred_records();
        self.stream.exit_block();
        Ok(())
    }

    /// The element type of a vector, the type itself otherwise: a
    /// `CST_FLOAT` record of a vector type is a splat, and its words encode
    /// one element (as the C++ reader decodes them).
    fn splat_element(&self, ty: TypeId) -> TypeId {
        match self.module.types.get(ty) {
            Type::Vector { elem, .. } => *elem,
            _ => ty,
        }
    }

    fn float_words(&self, ty: TypeId, bits: u64) -> Result<Vec<u64>> {
        match self.module.types.get(self.splat_element(ty)) {
            Type::Float(llvm_rust_ir::FloatKind::Half)
            | Type::Float(llvm_rust_ir::FloatKind::BFloat) => Ok(vec![bits & 0xffff]),
            Type::Float(llvm_rust_ir::FloatKind::Float) => Ok(vec![bits & 0xffff_ffff]),
            Type::Float(llvm_rust_ir::FloatKind::Double) => Ok(vec![bits]),
            Type::Float(llvm_rust_ir::FloatKind::Fp128)
            | Type::Float(llvm_rust_ir::FloatKind::PpcFp128) => Ok(vec![bits, 0]),
            Type::Float(llvm_rust_ir::FloatKind::X86Fp80) => Ok(vec![bits]),
            _ => Err(Error::bitcode("float constant with a non-float type")),
        }
    }

    fn float128_words(&self, ty: TypeId, bits: u128) -> Result<Vec<u64>> {
        match self.module.types.get(self.splat_element(ty)) {
            Type::Float(llvm_rust_ir::FloatKind::Fp128) => {
                Ok(vec![bits as u64, (bits >> 64) as u64])
            }
            Type::Float(llvm_rust_ir::FloatKind::PpcFp128) => {
                Ok(vec![(bits >> 64) as u64, bits as u64])
            }
            Type::Float(llvm_rust_ir::FloatKind::X86Fp80) => {
                let low = bits as u64;
                let high = ((bits >> 64) & 0xffff) as u64;
                Ok(vec![(high << 48) | (low >> 16), low & 0xffff])
            }
            _ => Err(Error::bitcode("wide float constant with a non-wide type")),
        }
    }

    fn write_bodies(&mut self) -> Result<()> {
        let mut wrote_body = false;
        for index in 0..self.function_ids.len() {
            let function_id = self.function_ids[index];
            if self.module.functions[function_id].is_declaration {
                continue;
            }
            let function = self.take_function(function_id);
            let result = self.write_body(function_id, &function, wrote_body);
            self.module.functions[function_id] = function;
            result?;
            if !wrote_body {
                wrote_body = true;
                self.write_function_blockinfo();
            }
        }
        Ok(())
    }

    /// Shares the first function body's plan with later bodies. LLVM replaces
    /// blockinfo wholesale, so the VST entries must be repeated here.
    fn write_function_blockinfo(&mut self) {
        if self.stream.last_plan_len() == 0 {
            return;
        }
        self.stream.enter_subblock(0, 2);
        self.write_blockinfo_vst();
        self.stream.emit_record(1, &[u64::from(FUNCTION_BLOCK)]);
        let count = self.stream.emit_last_plan_abbrevs();
        self.stream.exit_block();
        self.stream.use_last_plan_for_functions();
        self.function_blockinfo_count = Some(count);
    }

    fn collect_local_metadata(&mut self, function: &Function) -> Result<()> {
        self.local_metadata_ids.clear_for_reuse();
        self.local_metadata_order.clear();
        let mut refs = Vec::new();
        for (_, block) in function.blocks_in_order() {
            for inst_id in &block.insts {
                let inst = function.insts.get(*inst_id);
                for record in function.inst_metadata.debug_records(*inst_id) {
                    refs.clear();
                    record.push_metadata_refs(&mut refs);
                    for &id in &refs {
                        self.note_local_metadata_id(id)?;
                    }
                }
                let data = match &inst.kind {
                    InstKind::Call { data, .. }
                    | InstKind::Invoke { data, .. }
                    | InstKind::CallBr { data, .. } => data,
                    _ => continue,
                };
                for arg in &data.args {
                    self.note_local_metadata(arg)?;
                }
                for bundle in &data.operand_bundles {
                    for input in &bundle.inputs {
                        self.note_local_metadata(input)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn note_local_metadata(&mut self, operand: &Operand) -> Result<()> {
        let OperandKind::Metadata(id) = operand.kind() else {
            return Ok(());
        };
        self.note_local_metadata_id(id)
    }

    fn note_local_metadata_id(&mut self, id: MetadataId) -> Result<()> {
        if self.local_metadata_ids.contains_key(&id) {
            return Ok(());
        }
        let children = match self.module.metadata(id) {
            Metadata::LocalValue { .. } => None,
            Metadata::Debug(node) if node.is_arg_list() => {
                let mut refs = Vec::new();
                node.push_metadata_refs(&mut refs);
                Some(refs)
            }
            _ => return Ok(()),
        };
        if let Some(children) = children {
            for child in children {
                self.note_local_metadata_id(child)?;
            }
        }
        let index = self.metadata_order.len() + self.local_metadata_order.len();
        let bc_id = u32::try_from(index + 1)
            .map_err(|_| Error::bitcode("too many function metadata values"))?;
        self.local_metadata_ids.insert(id, bc_id);
        self.local_metadata_order.push(id);
        Ok(())
    }

    fn write_function_metadata(&mut self) -> Result<()> {
        if self.local_metadata_order.is_empty() {
            return Ok(());
        }
        self.stream.enter_subblock(METADATA_BLOCK, 3);
        for index in 0..self.local_metadata_order.len() {
            let id = self.local_metadata_order[index];
            let arg_values = match self.module.metadata(id) {
                Metadata::Debug(node) if node.is_arg_list() => match &node.kind {
                    DebugKind::ArgList { values } => Some(values.clone()),
                    _ => unreachable!("arg-list check and kind disagree"),
                },
                _ => None,
            };
            if let Some(values) = arg_values {
                let mut operands = Vec::with_capacity(values.len());
                for value in values {
                    operands.push(u64::from(self.metadata_value_id(value)?));
                }
                self.stream.emit_record(METADATA_ARG_LIST, &operands);
                continue;
            }
            let (ty, local) = match self.module.metadata(id) {
                Metadata::LocalValue { ty, local, .. } => (*ty, *local),
                _ => {
                    return Err(Error::bitcode(
                        "function metadata block contains a non-local value",
                    ));
                }
            };
            let value = self
                .local_values
                .get(local as usize)
                .copied()
                .filter(|value| *value != u32::MAX)
                .ok_or_else(|| Error::bitcode("function metadata local is not emitted"))?;
            let operands = [self.type_index(ty)? as u64, u64::from(value)];
            self.stream.emit_record(METADATA_VALUE, &operands);
        }
        self.stream.exit_block();
        Ok(())
    }

    fn write_body(
        &mut self,
        function_id: FuncId,
        function: &Function,
        use_blockinfo: bool,
    ) -> Result<()> {
        match (use_blockinfo, self.function_blockinfo_count) {
            (true, Some(count)) => {
                self.stream
                    .enter_subblock_with_blockinfo(FUNCTION_BLOCK, 4, count)
            }
            _ => self.stream.enter_subblock(FUNCTION_BLOCK, 4),
        }
        self.stream
            .emit_record(FUNC_DECLAREBLOCKS, &[function.blocks.len() as u64]);
        self.local_values.clear();
        self.local_values.resize(function.locals.len(), u32::MAX);
        self.collect_local_metadata(function)?;
        let mut next_local = function.param_count() as u32;
        for index in 0..function.param_count() {
            self.local_values[index] = self.base_local + index as u32;
        }
        for (_, block) in function.blocks_in_order() {
            for inst_id in &block.insts {
                if let Some(local) = function.inst_result(*inst_id) {
                    self.local_values[local as usize] = self.base_local + next_local;
                    next_local += 1;
                }
            }
        }
        self.write_function_metadata()?;
        self.stream.begin_deferred_records(DEFERRED_FUNCTION_BODY);
        let mut next_local = function.param_count() as u32;
        for (_, block) in function.blocks_in_order() {
            for inst_id in &block.insts {
                let inst = function.insts.get(*inst_id);
                let inst_value = self.base_local + next_local;
                self.write_instruction(function_id, function, inst, *inst_id, inst_value)?;
                let inst_metadata = function.inst_metadata.get(*inst_id);
                self.write_debug_loc(inst_metadata.debug_loc)?;
                self.write_debug_records(inst_metadata.debug_records)?;
                if function.has_inst_result(*inst_id) {
                    next_local += 1;
                }
            }
        }
        self.stream.end_deferred_records();
        self.write_function_vst(function)?;
        self.write_function_metadata_attachments(function)?;
        self.write_use_list_block(Some(function_id), Some(function))?;
        self.stream.exit_block();
        Ok(())
    }

    fn write_function_vst(&mut self, function: &Function) -> Result<()> {
        let has_names = (0..function.locals.len()).any(|local| {
            !function.local_name_is_slot(local as u32)
                && function
                    .local_name(local as u32)
                    .is_some_and(|name| !self.module.name(name).is_empty())
        }) || function.blocks_in_order().any(|(_, block)| {
            !block.name_is_slot()
                && block
                    .name()
                    .is_some_and(|name| !self.module.name(name).is_empty())
        });
        if !has_names {
            return Ok(());
        }
        self.stream
            .enter_subblock_with_blockinfo(VALUE_SYMTAB_BLOCK, 4, VST_ABBREV_COUNT);
        let entry_abbrev = FIRST_APPLICATION_ABBREV;
        let bb_abbrev = FIRST_APPLICATION_ABBREV + 1;
        for (local_id, _local) in function.locals.iter().enumerate() {
            if function.local_name_is_slot(local_id as u32) {
                continue;
            }
            if let Some(name) = function.local_name(local_id as u32) {
                let name = self.module.name(name);
                if name.is_empty() {
                    continue;
                }
                let value = self
                    .local_values
                    .get(local_id)
                    .copied()
                    .filter(|value| *value != u32::MAX)
                    .ok_or_else(|| {
                        Error::bitcode("local value is missing from the bitcode value map")
                    })?;
                write_vst_record(
                    &mut self.stream,
                    entry_abbrev,
                    VST_ENTRY,
                    value as u64,
                    name,
                );
            }
        }
        for (index, (_, block)) in function.blocks_in_order().enumerate() {
            if block.name_is_slot() {
                continue;
            }
            if let Some(name) = block.name() {
                let name = self.module.name(name);
                if name.is_empty() {
                    continue;
                }
                write_vst_record(&mut self.stream, bb_abbrev, VST_BBENTRY, index as u64, name);
            }
        }
        self.stream.exit_block();
        Ok(())
    }

    fn write_debug_loc(&mut self, debug_loc: Option<MetadataId>) -> Result<()> {
        let Some(dbg) = debug_loc else {
            return Ok(());
        };
        let Metadata::Location { location, .. } = *self.module.metadata(dbg) else {
            return Err(Error::bitcode("dbg attachment is not a debug location"));
        };
        let scope = location
            .scope
            .ok_or_else(|| Error::bitcode("DILocation has no scope"))?;
        let mut record = Vec::with_capacity(7);
        record.push(u64::from(location.line));
        record.push(u64::from(location.column));
        record.push(self.debug_metadata_id(scope)?);
        record.push(self.debug_opt_id(location.inlined_at)?);
        record.push(u64::from(location.implicit_code));
        if location.atom_group != 0 || location.atom_rank != 0 {
            record.push(location.atom_group);
            record.push(u64::from(location.atom_rank));
        }
        self.stream.emit_record(FUNC_DEBUG_LOC, &record);
        Ok(())
    }

    fn write_debug_records(&mut self, records: &[DebugRecord]) -> Result<()> {
        for record in records {
            self.write_dbg_record(record)?;
        }
        Ok(())
    }

    fn write_dbg_record(&mut self, record: &DebugRecord) -> Result<()> {
        let debug_loc = record
            .debug_loc
            .ok_or_else(|| Error::bitcode("debug record is missing its location"))?;
        let mut values = Vec::with_capacity(8);
        values.push(u64::from(self.metadata_value_id(debug_loc)?));
        if record.kind == DebugRecordKind::Label {
            let label = record
                .label
                .ok_or_else(|| Error::bitcode("debug label record is missing its label"))?;
            values.push(u64::from(self.metadata_value_id(label)?));
            self.stream.emit_record(FUNC_DEBUG_RECORD_LABEL, &values);
            return Ok(());
        }
        let location = record
            .location
            .ok_or_else(|| Error::bitcode("debug record is missing its value"))?;
        let variable = record
            .variable
            .ok_or_else(|| Error::bitcode("debug record is missing its variable"))?;
        let expression = record
            .expression
            .ok_or_else(|| Error::bitcode("debug record is missing its expression"))?;
        values.push(u64::from(self.metadata_value_id(variable)?));
        values.push(u64::from(self.metadata_value_id(expression)?));
        values.push(u64::from(self.metadata_value_id(location)?));
        let code = match record.kind {
            DebugRecordKind::Value => FUNC_DEBUG_RECORD_VALUE,
            DebugRecordKind::Declare => FUNC_DEBUG_RECORD_DECLARE,
            DebugRecordKind::DeclareValue => FUNC_DEBUG_RECORD_DECLARE_VALUE,
            DebugRecordKind::Assign => {
                let assign_id = record
                    .assign_id
                    .ok_or_else(|| Error::bitcode("debug assign record is missing its id"))?;
                let address = record
                    .address
                    .ok_or_else(|| Error::bitcode("debug assign record is missing its address"))?;
                let address_expression = record.address_expression.ok_or_else(|| {
                    Error::bitcode("debug assign record is missing its address expression")
                })?;
                values.push(u64::from(self.metadata_value_id(assign_id)?));
                values.push(u64::from(self.metadata_value_id(address_expression)?));
                values.push(u64::from(self.metadata_value_id(address)?));
                FUNC_DEBUG_RECORD_ASSIGN
            }
            DebugRecordKind::Label => unreachable!("label records return above"),
        };
        self.stream.emit_record(code, &values);
        Ok(())
    }

    fn write_instruction(
        &mut self,
        function_id: FuncId,
        function: &Function,
        inst: &llvm_rust_ir::Instruction,
        arena_id: InstId,
        inst_id: u32,
    ) -> Result<()> {
        match &inst.kind {
            InstKind::Binary {
                op,
                flags,
                fastmath,
                lhs,
                rhs,
            } => {
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, lhs, inst_id)?;
                self.push_value(&mut operands, rhs, inst_id)?;
                operands.push(binop_code(*op) as u64);
                let flags = binary_flags(*op, *flags, *fastmath);
                if flags != 0 {
                    operands.push(flags);
                }
                self.stream.emit_record(FUNC_INST_BINOP, &operands);
            }
            InstKind::FNeg { flags, value } => {
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, value, inst_id)?;
                operands.push(0);
                let flags = fmf_bits(*flags);
                if flags != 0 {
                    operands.push(flags);
                }
                self.stream.emit_record(FUNC_INST_UNOP, &operands);
            }
            InstKind::ICmp {
                pred,
                samesign,
                lhs,
                rhs,
            } => {
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, lhs, inst_id)?;
                self.push_value(&mut operands, rhs, inst_id)?;
                operands.push(icmp_code(*pred) as u64);
                if *samesign {
                    operands.push(1);
                }
                self.stream.emit_record(FUNC_INST_CMP2, &operands);
            }
            InstKind::FCmp {
                pred,
                flags,
                lhs,
                rhs,
            } => {
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, lhs, inst_id)?;
                self.push_value(&mut operands, rhs, inst_id)?;
                operands.push(fcmp_code(*pred) as u64);
                let flags = fmf_bits(*flags);
                if flags != 0 {
                    operands.push(flags);
                }
                self.stream.emit_record(FUNC_INST_CMP2, &operands);
            }
            InstKind::Alloca {
                elem_ty,
                count,
                align,
                inalloca,
                swifterror,
                addrspace,
            } => {
                let elem = self.type_index(*elem_ty)? as u64;
                let (size_ty, size_value) = match count {
                    Some(value) => (value.ty, self.operand_value_id(value)?),
                    None => {
                        let i32_ty = self
                            .i32_ty
                            .ok_or_else(|| Error::bitcode("alloca requires an i32 type"))?;
                        let one = self
                            .i32_one
                            .ok_or_else(|| Error::bitcode("alloca requires an i32 1 constant"))?;
                        (i32_ty, self.const_value_id(one)?)
                    }
                };
                let align = encode_align(alignment_value(*align)) as u64;
                let packed = (align & 0x1f)
                    | ((*inalloca as u64) << 5)
                    | (1 << 6)
                    | ((*swifterror as u64) << 7)
                    | ((align >> 5) << 8);
                let mut operands = Operands::new();
                operands.push(elem);
                operands.push(self.type_index(size_ty)? as u64);
                operands.push(size_value as u64);
                operands.push(packed);
                if *addrspace != self.module.alloca_address_space() {
                    operands.push(u64::from(*addrspace));
                }
                self.stream.emit_record(FUNC_INST_ALLOCA, &operands);
            }
            InstKind::Load {
                ty,
                ptr,
                align,
                volatile,
                ordering,
                syncscope,
            } => {
                if ordering.is_atomic() && (align.is_none() || !ordering.is_load_valid()) {
                    return Err(Error::bitcode("invalid atomic load"));
                }
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, ptr, inst_id)?;
                operands.push(self.type_index(*ty)? as u64);
                operands.push(encode_align(alignment_value(*align)) as u64);
                operands.push(*volatile as u64);
                let code = if ordering.is_atomic() {
                    operands.push(ordering.code());
                    operands.push(self.syncscope_code(syncscope)?);
                    FUNC_INST_LOADATOMIC
                } else {
                    FUNC_INST_LOAD
                };
                self.stream.emit_record(code, &operands);
            }
            InstKind::Store {
                value,
                ptr,
                align,
                volatile,
                ordering,
                syncscope,
            } => {
                if ordering.is_atomic() && (align.is_none() || !ordering.is_store_valid()) {
                    return Err(Error::bitcode("invalid atomic store"));
                }
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, ptr, inst_id)?;
                self.push_value_and_type(&mut operands, value, inst_id)?;
                operands.push(encode_align(alignment_value(*align)) as u64);
                operands.push(*volatile as u64);
                let code = if ordering.is_atomic() {
                    operands.push(ordering.code());
                    operands.push(self.syncscope_code(syncscope)?);
                    FUNC_INST_STOREATOMIC
                } else {
                    FUNC_INST_STORE
                };
                self.stream.emit_record(code, &operands);
            }
            InstKind::AtomicRmw {
                op,
                elementwise,
                ptr,
                value,
                align,
                volatile,
                ordering,
                syncscope,
            } => {
                if !ordering.is_rmw_valid() {
                    return Err(Error::bitcode("invalid atomicrmw"));
                }
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, ptr, inst_id)?;
                self.push_value_and_type(&mut operands, value, inst_id)?;
                operands.push(op.code() | if *elementwise { 32 } else { 0 });
                operands.push(*volatile as u64);
                operands.push(ordering.code());
                operands.push(self.syncscope_code(syncscope)?);
                operands.push(encode_align(alignment_value(*align)) as u64);
                self.stream.emit_record(FUNC_INST_ATOMICRMW, &operands);
            }
            InstKind::CmpXchg { data } => {
                let CmpXchgData {
                    ptr,
                    cmp,
                    new,
                    align,
                    volatile,
                    success,
                    failure,
                    syncscope,
                    weak,
                } = &**data;
                if align.is_none()
                    || !success.is_cmpxchg_success_valid()
                    || !failure.is_cmpxchg_failure_valid()
                {
                    return Err(Error::bitcode("invalid cmpxchg"));
                }
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, ptr, inst_id)?;
                self.push_value_and_type(&mut operands, cmp, inst_id)?;
                self.push_value(&mut operands, new, inst_id)?;
                operands.push(*volatile as u64);
                operands.push(success.code());
                operands.push(self.syncscope_code(syncscope)?);
                operands.push(failure.code());
                operands.push(*weak as u64);
                operands.push(encode_align(alignment_value(*align)) as u64);
                self.stream.emit_record(FUNC_INST_CMPXCHG, &operands);
            }
            InstKind::Gep {
                flags,
                source_ty,
                ptr,
                indices,
            } => {
                let mut operands = Operands::new();
                operands.push(u64::from(*flags));
                operands.push(self.type_index(*source_ty)? as u64);
                self.push_value_and_type(&mut operands, ptr, inst_id)?;
                for index in indices {
                    self.push_value_and_type(&mut operands, &index.value, inst_id)?;
                }
                self.stream.emit_record(FUNC_INST_GEP, &operands);
            }
            InstKind::Call { tail, data } => {
                let CallData {
                    fn_ty,
                    callee,
                    args,
                    fastmath,
                    calling_conv,
                    ..
                } = &**data;
                let attr_list = self
                    .call_attr_lists
                    .get(&(function_id, arena_id))
                    .copied()
                    .unwrap_or(0) as u64;
                let mut operands = Operands::new();
                operands.push(attr_list);
                let mut flags = match tail {
                    TailKind::None => 0,
                    TailKind::Tail => 1,
                    TailKind::MustTail => 1 << 14,
                    TailKind::NoTail => 1 << 16,
                };
                flags |= 1 << 15;
                flags |= u64::from(*calling_conv) << 1;
                let fmf = fmf_bits(*fastmath);
                if fmf != 0 {
                    flags |= 1 << 17;
                }
                operands.push(flags);
                if fmf != 0 {
                    operands.push(fmf);
                }
                operands.push(self.type_index(*fn_ty)? as u64);
                self.push_value_and_type(&mut operands, callee, inst_id)?;
                let (fixed, varargs) = match self.module.types.get(*fn_ty) {
                    Type::Function {
                        params, varargs, ..
                    } => (params.len(), *varargs),
                    _ => (args.len(), false),
                };
                if args.len() < fixed || (!varargs && args.len() != fixed) {
                    return Err(Error::bitcode(
                        "call argument count does not match the function type",
                    ));
                }
                for arg in args.iter().take(fixed) {
                    self.push_value(&mut operands, arg, inst_id)?;
                }
                if varargs {
                    for arg in args.iter().skip(fixed) {
                        self.push_value_and_type(&mut operands, arg, inst_id)?;
                    }
                }
                self.write_operand_bundles(data, inst_id)?;
                self.stream.emit_record(FUNC_INST_CALL, &operands);
            }
            InstKind::CallBr {
                data,
                default_dest,
                indirect_dests,
            } => {
                let CallData {
                    fn_ty,
                    callee,
                    args,
                    calling_conv,
                    ..
                } = &**data;
                let attr_list = self
                    .call_attr_lists
                    .get(&(function_id, arena_id))
                    .copied()
                    .unwrap_or(0) as u64;
                let mut operands = Operands::new();
                operands.push(attr_list);
                operands.push((u64::from(*calling_conv) << 1) | (1 << 15));
                operands.push(block_index(function, *default_dest)? as u64);
                operands.push(indirect_dests.len() as u64);
                for destination in indirect_dests {
                    operands.push(block_index(function, *destination)? as u64);
                }
                operands.push(self.type_index(*fn_ty)? as u64);
                self.push_value_and_type(&mut operands, callee, inst_id)?;
                let (fixed, varargs) = match self.module.types.get(*fn_ty) {
                    Type::Function {
                        params, varargs, ..
                    } => (params.len(), *varargs),
                    _ => (args.len(), false),
                };
                if args.len() < fixed || (!varargs && args.len() != fixed) {
                    return Err(Error::bitcode(
                        "call argument count does not match the function type",
                    ));
                }
                for arg in args.iter().take(fixed) {
                    self.push_value(&mut operands, arg, inst_id)?;
                }
                if varargs {
                    for arg in args.iter().skip(fixed) {
                        self.push_value_and_type(&mut operands, arg, inst_id)?;
                    }
                }
                self.write_operand_bundles(data, inst_id)?;
                self.stream.emit_record(FUNC_INST_CALLBR, &operands);
            }
            InstKind::Invoke {
                data,
                normal_dest,
                unwind_dest,
            } => {
                let CallData {
                    fn_ty,
                    callee,
                    args,
                    calling_conv,
                    ..
                } = &**data;
                let attr_list = self
                    .call_attr_lists
                    .get(&(function_id, arena_id))
                    .copied()
                    .unwrap_or(0) as u64;
                let mut operands = Operands::new();
                operands.push(attr_list);
                operands.push(u64::from(*calling_conv) | (1 << 13));
                operands.push(block_index(function, *normal_dest)? as u64);
                operands.push(block_index(function, *unwind_dest)? as u64);
                operands.push(self.type_index(*fn_ty)? as u64);
                self.push_value_and_type(&mut operands, callee, inst_id)?;
                let (fixed, varargs) = match self.module.types.get(*fn_ty) {
                    Type::Function {
                        params, varargs, ..
                    } => (params.len(), *varargs),
                    _ => (args.len(), false),
                };
                if args.len() < fixed || (!varargs && args.len() != fixed) {
                    return Err(Error::bitcode(
                        "call argument count does not match the function type",
                    ));
                }
                for arg in args.iter().take(fixed) {
                    self.push_value(&mut operands, arg, inst_id)?;
                }
                if varargs {
                    for arg in args.iter().skip(fixed) {
                        self.push_value_and_type(&mut operands, arg, inst_id)?;
                    }
                }
                self.write_operand_bundles(data, inst_id)?;
                self.stream.emit_record(FUNC_INST_INVOKE, &operands);
            }
            InstKind::LandingPad {
                ty,
                cleanup,
                clauses,
            } => {
                let mut operands = Operands::new();
                operands.push(self.type_index(*ty)? as u64);
                operands.push(*cleanup as u64);
                operands.push(clauses.len() as u64);
                for (clause, value) in clauses {
                    operands.push(match clause {
                        llvm_rust_ir::LandingPadClause::Catch => 0,
                        llvm_rust_ir::LandingPadClause::Filter => 1,
                    });
                    self.push_value_and_type(&mut operands, value, inst_id)?;
                }
                self.stream.emit_record(FUNC_INST_LANDINGPAD, &operands);
            }
            InstKind::Resume { value } => {
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, value, inst_id)?;
                self.stream.emit_record(FUNC_INST_RESUME, &operands);
            }
            InstKind::CatchSwitch { data } => {
                let parent_pad = &data.parent_pad;
                let handlers = &data.handlers;
                let unwind_dest = &data.unwind_dest;
                let mut operands = Operands::new();
                self.push_parent_pad(&mut operands, *parent_pad, inst_id)?;
                operands.push(handlers.len() as u64);
                for handler in handlers {
                    operands.push(block_index(function, *handler)? as u64);
                }
                if let Some(unwind_dest) = unwind_dest {
                    operands.push(block_index(function, *unwind_dest)? as u64);
                }
                self.stream.emit_record(FUNC_INST_CATCHSWITCH, &operands);
            }
            InstKind::CatchPad { parent_pad, args } | InstKind::CleanupPad { parent_pad, args } => {
                let mut operands = Operands::new();
                self.push_parent_pad(&mut operands, *parent_pad, inst_id)?;
                operands.push(args.len() as u64);
                for arg in args {
                    self.push_value_and_type(&mut operands, arg, inst_id)?;
                }
                let code = if matches!(inst.kind, InstKind::CatchPad { .. }) {
                    FUNC_INST_CATCHPAD
                } else {
                    FUNC_INST_CLEANUPPAD
                };
                self.stream.emit_record(code, &operands);
            }
            InstKind::CatchRet {
                catch_pad,
                successor,
            } => {
                let mut operands = Operands::new();
                self.push_value(&mut operands, catch_pad, inst_id)?;
                operands.push(block_index(function, *successor)? as u64);
                self.stream.emit_record(FUNC_INST_CATCHRET, &operands);
            }
            InstKind::CleanupRet {
                cleanup_pad,
                unwind_dest,
            } => {
                let mut operands = Operands::new();
                self.push_value(&mut operands, cleanup_pad, inst_id)?;
                if let Some(unwind_dest) = unwind_dest {
                    operands.push(block_index(function, *unwind_dest)? as u64);
                }
                self.stream.emit_record(FUNC_INST_CLEANUPRET, &operands);
            }
            InstKind::Phi { incoming, fastmath } => {
                let ty = result_type(function, arena_id)?;
                let mut operands = Operands::new();
                operands.push(self.type_index(ty)? as u64);
                for (value, block) in incoming {
                    let value_id = self.operand_value_id(value)?;
                    let diff = inst_id as i64 - value_id as i64;
                    operands.push(encode_signed(diff));
                    operands.push(block_index(function, *block)? as u64);
                }
                let flags = fmf_bits(*fastmath);
                if flags != 0 {
                    operands.push(flags);
                }
                self.stream.emit_record(FUNC_INST_PHI, &operands);
            }
            InstKind::Select {
                cond,
                on_true,
                on_false,
                fastmath,
            } => {
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, on_true, inst_id)?;
                self.push_value(&mut operands, on_false, inst_id)?;
                self.push_value_and_type(&mut operands, cond, inst_id)?;
                let flags = fmf_bits(*fastmath);
                if flags != 0 {
                    operands.push(flags);
                }
                self.stream.emit_record(FUNC_INST_VSELECT, &operands);
            }
            InstKind::Cast {
                op,
                value,
                to,
                flags,
            } => {
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, value, inst_id)?;
                operands.push(self.type_index(*to)? as u64);
                operands.push(cast_code(*op) as u64);
                if *flags != 0 {
                    operands.push(u64::from(*flags));
                }
                self.stream.emit_record(FUNC_INST_CAST, &operands);
            }
            InstKind::Ret { value } => {
                let mut operands = Operands::new();
                if let Some(value) = value {
                    self.push_value_and_type(&mut operands, value, inst_id)?;
                }
                self.stream.emit_record(FUNC_INST_RET, &operands);
            }
            InstKind::IndirectBr {
                address,
                destinations,
            } => {
                let mut operands = Operands::new();
                operands.push(self.type_index(address.ty)? as u64);
                self.push_value(&mut operands, address, inst_id)?;
                for destination in destinations {
                    operands.push(block_index(function, *destination)? as u64);
                }
                self.stream.emit_record(FUNC_INST_INDIRECTBR, &operands);
            }
            InstKind::Br { dest } => {
                self.stream
                    .emit_record(FUNC_INST_BR, &[block_index(function, *dest)? as u64]);
            }
            InstKind::CondBr {
                cond,
                then_block,
                else_block,
            } => {
                let mut operands = Operands::new();
                operands.push(block_index(function, *then_block)? as u64);
                operands.push(block_index(function, *else_block)? as u64);
                self.push_value(&mut operands, cond, inst_id)?;
                self.stream.emit_record(FUNC_INST_BR, &operands);
            }
            InstKind::Switch {
                value,
                default,
                cases,
            } => {
                let mut operands = Operands::new();
                operands.push(self.type_index(value.ty)? as u64);
                self.push_value(&mut operands, value, inst_id)?;
                operands.push(block_index(function, *default)? as u64);
                for (case, block) in cases {
                    operands.push(self.const_value_id(*case)? as u64);
                    operands.push(block_index(function, *block)? as u64);
                }
                self.stream.emit_record(FUNC_INST_SWITCH, &operands);
            }
            InstKind::ExtractValue { aggregate, indices } => {
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, aggregate, inst_id)?;
                operands.extend(indices.iter().map(|index| u64::from(*index)));
                self.stream.emit_record(FUNC_INST_EXTRACTVAL, &operands);
            }
            InstKind::InsertValue { data } => {
                let InsertValueData {
                    aggregate,
                    value,
                    indices,
                } = &**data;
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, aggregate, inst_id)?;
                self.push_value_and_type(&mut operands, value, inst_id)?;
                operands.extend(indices.iter().map(|index| u64::from(*index)));
                self.stream.emit_record(FUNC_INST_INSERTVAL, &operands);
            }
            InstKind::ExtractElement { vector, index } => {
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, vector, inst_id)?;
                self.push_value_and_type(&mut operands, index, inst_id)?;
                self.stream.emit_record(FUNC_INST_EXTRACTELT, &operands);
            }
            InstKind::InsertElement {
                vector,
                value,
                index,
            } => {
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, vector, inst_id)?;
                self.push_value(&mut operands, value, inst_id)?;
                self.push_value_and_type(&mut operands, index, inst_id)?;
                self.stream.emit_record(FUNC_INST_INSERTELT, &operands);
            }
            InstKind::ShuffleVector {
                first,
                second,
                mask,
            } => {
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, first, inst_id)?;
                self.push_value(&mut operands, second, inst_id)?;
                self.push_value(&mut operands, mask, inst_id)?;
                self.stream.emit_record(FUNC_INST_SHUFFLEVEC, &operands);
            }
            InstKind::Freeze { value } => {
                let mut operands = Operands::new();
                self.push_value_and_type(&mut operands, value, inst_id)?;
                self.stream.emit_record(FUNC_INST_FREEZE, &operands);
            }
            InstKind::Fence {
                ordering,
                syncscope,
            } => {
                self.stream.emit_record(
                    FUNC_INST_FENCE,
                    &[ordering.code(), self.syncscope_code(syncscope)?],
                );
            }
            InstKind::VaArg { list, ty } => {
                let mut operands = Operands::new();
                operands.push(self.type_index(list.ty)? as u64);
                self.push_value(&mut operands, list, inst_id)?;
                operands.push(self.type_index(*ty)? as u64);
                self.stream.emit_record(FUNC_INST_VAARG, &operands);
            }
            InstKind::Unreachable => self.stream.emit_record(FUNC_INST_UNREACHABLE, &[]),
        }
        Ok(())
    }

    fn push_parent_pad(
        &mut self,
        operands: &mut Operands,
        parent_pad: Option<Operand>,
        inst_id: u32,
    ) -> Result<()> {
        match parent_pad {
            Some(parent_pad) => self.push_value(operands, &parent_pad, inst_id),
            None => {
                let id = self
                    .token_none
                    .ok_or_else(|| Error::bitcode("missing token none constant"))?;
                let value_id = self.const_value_id(id)?;
                operands.push(inst_id.wrapping_sub(value_id) as u64);
                Ok(())
            }
        }
    }

    fn push_value(&mut self, operands: &mut Operands, value: &Operand, inst_id: u32) -> Result<()> {
        let value_id = self.operand_value_id(value)?;
        operands.push(inst_id.wrapping_sub(value_id) as u64);
        Ok(())
    }

    fn push_value_and_type(
        &mut self,
        operands: &mut Operands,
        value: &Operand,
        inst_id: u32,
    ) -> Result<()> {
        if matches!(value.kind(), OperandKind::Metadata(_)) {
            return Err(Error::bitcode(
                "metadata operands are only supported in fixed call arguments",
            ));
        }
        let value_id = self.operand_value_id(value)?;
        operands.push(inst_id.wrapping_sub(value_id) as u64);
        if value_id >= inst_id {
            operands.push(self.type_index(value.ty)? as u64);
        }
        Ok(())
    }

    fn metadata_value_id(&self, id: MetadataId) -> Result<u32> {
        if let Some(index) = self.local_metadata_ids.get(&id) {
            return Ok(index - 1);
        }
        self.metadata_ids
            .get(id.index())
            .copied()
            .filter(|index| *index != 0)
            .and_then(|index| u32::try_from(index - 1).ok())
            .ok_or_else(|| Error::bitcode("metadata operand is not emitted"))
    }

    fn operand_value_id(&self, value: &Operand) -> Result<u32> {
        match value.kind() {
            OperandKind::Local(id) => self
                .local_values
                .get(id as usize)
                .copied()
                .filter(|value| *value != u32::MAX)
                .ok_or_else(|| Error::bitcode("local operand is missing from the value map")),
            OperandKind::Const(id) => self.const_value_id(id),
            OperandKind::Global(id) => self
                .globals
                .get(id.index())
                .copied()
                .filter(|index| *index != u32::MAX)
                .ok_or_else(|| Error::bitcode("unknown global operand")),
            OperandKind::Function(id) => self
                .functions
                .get(id.index())
                .copied()
                .filter(|index| *index != u32::MAX)
                .ok_or_else(|| {
                    Error::bitcode(format!(
                        "unknown function operand {} of {}",
                        id.index(),
                        self.functions.len()
                    ))
                }),
            OperandKind::Metadata(id) => self.metadata_value_id(id),
        }
    }

    fn const_value_id(&self, id: ConstId) -> Result<u32> {
        match &self.module.constant(id).kind {
            ConstKind::Global(global) => self
                .globals
                .get(global.index())
                .copied()
                .filter(|index| *index != u32::MAX)
                .ok_or_else(|| Error::bitcode("unknown global constant")),
            ConstKind::Function(function) => self
                .functions
                .get(function.index())
                .copied()
                .filter(|index| *index != u32::MAX)
                .ok_or_else(|| Error::bitcode("unknown function constant")),
            _ => self
                .const_ids
                .get(id.index())
                .copied()
                .filter(|index| *index != u32::MAX)
                .ok_or_else(|| Error::bitcode("unknown constant")),
        }
    }

    fn type_index(&self, ty: TypeId) -> Result<u32> {
        self.type_ids
            .get(ty as usize)
            .copied()
            .filter(|index| *index != u32::MAX)
            .ok_or_else(|| Error::bitcode("type missing from bitcode type table"))
    }

    fn summary_strtab(&mut self, text: &str) -> u32 {
        intern_shared(&mut self.strtab, &mut self.str_offsets, Arc::from(text))
    }

    fn summary_module_value_id(&self, entry: &GlobalSummary) -> Option<u32> {
        let name = entry.name?;
        if let Some(function) = self.module.function_named(name) {
            let id = self.functions[function.index()];
            if id != u32::MAX {
                return Some(id);
            }
        }
        if let Some(global) = self.module.global_named(name) {
            let id = self.globals[global.index()];
            if id != u32::MAX {
                return Some(id);
            }
        }
        None
    }

    /// `ModuleBitcodeWriterBase::writeGUIDList`: the GUID of every global
    /// value that has one, indexed by value ID, with trailing gaps dropped.
    /// C++ writes the record for every module; a reader that finds none
    /// treats the bitcode as predating GUIDs and attaches `!guid` metadata
    /// to every definition.
    fn write_guid_list(&mut self) {
        let module = &*self.module;
        let mut guids: Vec<u64> = Vec::new();
        let mut record_guid = |value_id: u32, guid: Option<u64>| {
            let Some(guid) = guid.filter(|guid| *guid != 0) else {
                return;
            };
            if value_id == u32::MAX {
                return;
            }
            let index = value_id as usize;
            if index >= guids.len() {
                guids.resize(index + 1, 0);
            }
            guids[index] = guid;
        };
        for ids in [&self.global_ids, &self.alias_ids, &self.ifunc_ids] {
            for &id in ids {
                record_guid(self.globals[id.index()], module.assigned_global_guid(id));
            }
        }
        for &id in &self.function_ids {
            record_guid(
                self.functions[id.index()],
                module.assigned_function_guid(id),
            );
        }
        let mut record = Vec::with_capacity(guids.len() * 2);
        for guid in guids {
            record.push(guid >> 32);
            record.push(guid & 0xffff_ffff);
        }
        self.stream.emit_record(MODULE_CODE_GUIDLIST, &record);
    }

    fn write_module_strtab(&mut self, summary: &ModuleSummary) {
        self.stream.enter_subblock(MODULE_STRTAB_BLOCK, 3);
        for (index, module) in summary.modules.iter().enumerate() {
            let mut values = Vec::with_capacity(module.path.len() + 1);
            values.push(index as u64);
            values.extend(module.path.bytes().map(u64::from));
            self.stream.emit_record(MST_CODE_ENTRY, &values);
            if module.hash.iter().any(|word| *word != 0) {
                let hash: Vec<u64> = module.hash.iter().map(|word| u64::from(*word)).collect();
                self.stream.emit_record(MST_CODE_HASH, &hash);
            }
        }
        self.stream.exit_block();
    }

    fn write_summary(&mut self, summary: &ModuleSummary) -> Result<()> {
        if summary.combined {
            self.write_combined_summary(summary)
        } else {
            self.write_per_module_summary(summary)
        }
    }

    fn write_type_metadata(&mut self, value: &ValueSummary) {
        if !value.type_tests.is_empty() {
            self.stream.emit_record(FS_TYPE_TESTS, &value.type_tests);
        }
        if !value.type_test_assume_vcalls.is_empty() {
            let mut record = Vec::with_capacity(value.type_test_assume_vcalls.len() * 2);
            for (guid, offset) in &value.type_test_assume_vcalls {
                record.push(*guid);
                record.push(*offset);
            }
            self.stream.emit_record(FS_TYPE_TEST_ASSUME_VCALLS, &record);
        }
        if !value.type_checked_load_vcalls.is_empty() {
            let mut record = Vec::with_capacity(value.type_checked_load_vcalls.len() * 2);
            for (guid, offset) in &value.type_checked_load_vcalls {
                record.push(*guid);
                record.push(*offset);
            }
            self.stream
                .emit_record(FS_TYPE_CHECKED_LOAD_VCALLS, &record);
        }
        for (guid, offset, args) in &value.type_test_assume_const_vcalls {
            let mut record = Vec::with_capacity(args.len() + 2);
            record.push(*guid);
            record.push(*offset);
            record.extend(args.iter().copied());
            self.stream
                .emit_record(FS_TYPE_TEST_ASSUME_CONST_VCALL, &record);
        }
        for (guid, offset, args) in &value.type_checked_load_const_vcalls {
            let mut record = Vec::with_capacity(args.len() + 2);
            record.push(*guid);
            record.push(*offset);
            record.extend(args.iter().copied());
            self.stream
                .emit_record(FS_TYPE_CHECKED_LOAD_CONST_VCALL, &record);
        }
    }

    fn write_per_module_summary(&mut self, summary: &ModuleSummary) -> Result<()> {
        self.stream.enter_subblock(GLOBALVAL_SUMMARY_BLOCK, 4);
        self.stream.emit_record(FS_VERSION, &[SUMMARY_VERSION]);
        self.stream.emit_record(FS_FLAGS, &[summary.flags]);

        let mut guid_values: FastHashMap<u64, u32> = FastHashMap::default();
        for entry in &summary.entries {
            if let Some(value_id) = self.summary_module_value_id(entry) {
                guid_values.insert(entry.guid, value_id);
            }
        }

        let mut aliases: Vec<[u64; 3]> = Vec::new();
        for entry in &summary.entries {
            let Some(value_id) = self.summary_module_value_id(entry) else {
                continue;
            };
            for value in &entry.summaries {
                match &value.kind {
                    SummaryKind::Function { insts } => {
                        self.write_type_metadata(value);
                        let mut record = vec![
                            u64::from(value_id),
                            encode_summary_flags(value.flags),
                            *insts,
                            value.func_flags,
                            0,
                            0,
                            0,
                        ];
                        let mut refs: Vec<u64> = Vec::new();
                        for kind in [RefKind::Normal, RefKind::ReadOnly, RefKind::WriteOnly] {
                            let mut group: Vec<u64> = value
                                .refs
                                .iter()
                                .filter(|reference| {
                                    reference.kind == kind
                                        && guid_values.contains_key(&reference.guid)
                                })
                                .filter_map(|reference| guid_values.get(&reference.guid).copied())
                                .map(u64::from)
                                .collect();
                            group.sort_unstable();
                            refs.extend(group);
                        }
                        let ro = value
                            .refs
                            .iter()
                            .filter(|reference| {
                                reference.kind == RefKind::ReadOnly
                                    && guid_values.contains_key(&reference.guid)
                            })
                            .count();
                        let wo = value
                            .refs
                            .iter()
                            .filter(|reference| {
                                reference.kind == RefKind::WriteOnly
                                    && guid_values.contains_key(&reference.guid)
                            })
                            .count();
                        record[4] = refs.len() as u64;
                        record[5] = ro as u64;
                        record[6] = wo as u64;
                        record.extend(refs);
                        for call in &value.calls {
                            let Some(callee) = guid_values.get(&call.guid) else {
                                continue;
                            };
                            record.push(u64::from(*callee));
                            record.push(u64::from(call.hotness) | (u64::from(call.tail) << 3));
                        }
                        self.stream.emit_record(FS_PERMODULE_PROFILE, &record);
                    }
                    SummaryKind::Variable {
                        readonly,
                        writeonly,
                        constant,
                        vcall_visibility,
                        vtable_funcs,
                    } => {
                        let mut record = vec![
                            u64::from(value_id),
                            encode_summary_flags(value.flags),
                            u64::from(*readonly)
                                | (u64::from(*writeonly) << 1)
                                | (u64::from(*constant) << 2)
                                | (u64::from(*vcall_visibility) << 3),
                        ];
                        let mut refs: Vec<u64> = value
                            .refs
                            .iter()
                            .filter_map(|reference| guid_values.get(&reference.guid).copied())
                            .map(u64::from)
                            .collect();
                        refs.sort_unstable();
                        if vtable_funcs.is_empty() {
                            record.extend(refs);
                            self.stream
                                .emit_record(FS_PERMODULE_GLOBALVAR_INIT_REFS, &record);
                        } else {
                            record.push(refs.len() as u64);
                            record.extend(refs);
                            for (guid, offset) in vtable_funcs {
                                let Some(func) = guid_values.get(guid) else {
                                    continue;
                                };
                                record.push(u64::from(*func));
                                record.push(*offset);
                            }
                            self.stream
                                .emit_record(FS_PERMODULE_VTABLE_GLOBALVAR_INIT_REFS, &record);
                        }
                    }
                    SummaryKind::Alias { aliasee } => {
                        let aliasee = aliasee
                            .and_then(|guid| guid_values.get(&guid).copied())
                            .unwrap_or(0);
                        aliases.push([
                            u64::from(value_id),
                            encode_summary_flags(value.flags),
                            u64::from(aliasee),
                        ]);
                    }
                }
            }
        }
        // The reader resolves alias summaries in order, so they must follow
        // the summaries they can reference.
        for record in aliases {
            self.stream.emit_record(FS_ALIAS, &record);
        }

        for table in &summary.type_id_vtables {
            let offset = self.summary_strtab(&table.name);
            let mut record = vec![u64::from(offset), table.name.len() as u64];
            for (address, guid) in &table.entries {
                let Some(value_id) = guid_values.get(guid) else {
                    continue;
                };
                record.push(*address);
                record.push(u64::from(*value_id));
            }
            self.stream.emit_record(FS_TYPE_ID_METADATA, &record);
        }
        for type_id in &summary.type_ids {
            let record = self.type_id_record(type_id);
            self.stream.emit_record(FS_TYPE_ID, &record);
        }

        if summary.block_count != 0 {
            self.stream
                .emit_record(FS_BLOCK_COUNT, &[summary.block_count]);
        }
        self.stream.exit_block();
        Ok(())
    }

    fn write_combined_summary(&mut self, summary: &ModuleSummary) -> Result<()> {
        let mut guids: Vec<u64> = Vec::new();
        for entry in &summary.entries {
            guids.push(entry.guid);
            for value in &entry.summaries {
                for reference in &value.refs {
                    guids.push(reference.guid);
                }
                for call in &value.calls {
                    guids.push(call.guid);
                }
                if let SummaryKind::Alias {
                    aliasee: Some(aliasee),
                } = &value.kind
                {
                    guids.push(*aliasee);
                }
                if let SummaryKind::Variable { vtable_funcs, .. } = &value.kind {
                    guids.extend(vtable_funcs.iter().map(|(guid, _)| *guid));
                }
                for site in &value.callsites {
                    if let Some(callee) = site.callee {
                        guids.push(callee);
                    }
                }
            }
        }
        for table in &summary.type_id_vtables {
            guids.extend(table.entries.iter().map(|(_, guid)| *guid));
        }
        guids.sort_unstable();
        guids.dedup();
        let ids: FastHashMap<u64, u32> = guids
            .iter()
            .enumerate()
            .map(|(index, guid)| (*guid, index as u32 + 1))
            .collect();
        let mut stack_ids: Vec<u64> = Vec::new();
        for entry in &summary.entries {
            for value in &entry.summaries {
                for alloc in &value.allocs {
                    for mib in &alloc.mibs {
                        stack_ids.extend(mib.stack_ids.iter().copied());
                    }
                }
                for site in &value.callsites {
                    stack_ids.extend(site.stack_ids.iter().copied());
                }
            }
        }
        stack_ids.sort_unstable();
        stack_ids.dedup();
        let stack_indices: FastHashMap<u64, u32> = stack_ids
            .iter()
            .enumerate()
            .map(|(index, id)| (*id, index as u32))
            .collect();

        self.stream.enter_subblock(GLOBALVAL_SUMMARY_BLOCK, 4);
        self.stream.emit_record(FS_VERSION, &[SUMMARY_VERSION]);
        self.stream.emit_record(FS_FLAGS, &[summary.flags]);
        for (guid, value_id) in &ids {
            let record = [u64::from(*value_id), *guid >> 32, *guid & 0xffff_ffff];
            self.stream.emit_record(FS_VALUE_GUID, &record);
        }
        if !stack_ids.is_empty() {
            let mut record = Vec::with_capacity(stack_ids.len() * 2);
            for id in &stack_ids {
                record.push(*id >> 32);
                record.push(*id & 0xffff_ffff);
            }
            self.stream.emit_record(FS_STACK_IDS, &record);
        }

        let mut aliases: Vec<[u64; 4]> = Vec::new();
        for entry in &summary.entries {
            let value_id = ids[&entry.guid];
            for value in &entry.summaries {
                let module = u64::from(value.module);
                match &value.kind {
                    SummaryKind::Function { insts } => {
                        self.write_type_metadata(value);
                        let mut record = vec![
                            u64::from(value_id),
                            module,
                            encode_summary_flags(value.flags),
                            *insts,
                            value.func_flags,
                            0,
                            0,
                            0,
                            0,
                        ];
                        for reference in &value.refs {
                            if let Some(id) = ids.get(&reference.guid) {
                                record.push(u64::from(*id));
                            }
                        }
                        let num_refs = record.len() - 9;
                        record[6] = num_refs as u64;
                        record[7] = value
                            .refs
                            .iter()
                            .filter(|reference| {
                                reference.kind == RefKind::ReadOnly
                                    && ids.contains_key(&reference.guid)
                            })
                            .count() as u64;
                        record[8] = value
                            .refs
                            .iter()
                            .filter(|reference| {
                                reference.kind == RefKind::WriteOnly
                                    && ids.contains_key(&reference.guid)
                            })
                            .count() as u64;
                        for call in &value.calls {
                            if let Some(id) = ids.get(&call.guid) {
                                record.push(u64::from(*id));
                                record.push(u64::from(call.hotness) | (u64::from(call.tail) << 3));
                            }
                        }
                        self.stream.emit_record(FS_COMBINED_PROFILE, &record);
                        for site in &value.callsites {
                            let callee = site
                                .callee
                                .and_then(|guid| ids.get(&guid).copied())
                                .unwrap_or(0);
                            let mut record = vec![
                                u64::from(callee),
                                site.stack_ids.len() as u64,
                                site.clones.len() as u64,
                            ];
                            record.extend(
                                site.stack_ids
                                    .iter()
                                    .filter_map(|id| stack_indices.get(id).copied())
                                    .map(u64::from),
                            );
                            record.extend(site.clones.iter().copied());
                            self.stream.emit_record(FS_COMBINED_CALLSITE_INFO, &record);
                        }
                        for alloc in &value.allocs {
                            let mut record =
                                vec![alloc.mibs.len() as u64, alloc.versions.len() as u64];
                            record.extend(alloc.mibs.iter().map(|mib| u64::from(mib.alloc_type)));
                            record.extend(alloc.versions.iter().map(|version| u64::from(*version)));
                            self.stream
                                .emit_record(FS_COMBINED_ALLOC_INFO_NO_CONTEXT, &record);
                        }
                    }
                    SummaryKind::Variable {
                        readonly,
                        writeonly,
                        constant,
                        vcall_visibility,
                        ..
                    } => {
                        let mut record = vec![
                            u64::from(value_id),
                            module,
                            encode_summary_flags(value.flags),
                            u64::from(*readonly)
                                | (u64::from(*writeonly) << 1)
                                | (u64::from(*constant) << 2)
                                | (u64::from(*vcall_visibility) << 3),
                        ];
                        for reference in &value.refs {
                            if let Some(id) = ids.get(&reference.guid) {
                                record.push(u64::from(*id));
                            }
                        }
                        self.stream
                            .emit_record(FS_COMBINED_GLOBALVAR_INIT_REFS, &record);
                    }
                    SummaryKind::Alias { aliasee } => {
                        let aliasee = aliasee
                            .and_then(|guid| ids.get(&guid).copied())
                            .unwrap_or(0);
                        aliases.push([
                            u64::from(value_id),
                            module,
                            encode_summary_flags(value.flags),
                            u64::from(aliasee),
                        ]);
                    }
                }
            }
        }
        for record in aliases {
            self.stream.emit_record(FS_COMBINED_ALIAS, &record);
        }
        for type_id in &summary.type_ids {
            let record = self.type_id_record(type_id);
            self.stream.emit_record(FS_TYPE_ID, &record);
        }
        if summary.block_count != 0 {
            self.stream
                .emit_record(FS_BLOCK_COUNT, &[summary.block_count]);
        }
        self.stream.exit_block();
        Ok(())
    }

    fn type_id_record(&mut self, type_id: &TypeIdSummary) -> Vec<u64> {
        let offset = self.summary_strtab(&type_id.name);
        let mut record = vec![
            u64::from(offset),
            type_id.name.len() as u64,
            u64::from(type_id.kind),
            type_id.size_m1_bit_width,
            type_id.align_log2,
            type_id.size_m1,
            type_id.bit_mask,
            type_id.inline_bits,
        ];
        for wpd in &type_id.wpd {
            record.push(wpd.offset);
            record.push(u64::from(wpd.kind));
            let name = wpd.single_impl_name.as_deref().unwrap_or("");
            record.push(u64::from(self.summary_strtab(name)));
            record.push(name.len() as u64);
            record.push(wpd.by_arg.len() as u64);
            for by_arg in &wpd.by_arg {
                record.push(by_arg.args.len() as u64);
                record.extend(by_arg.args.iter().copied());
                record.push(u64::from(by_arg.kind));
                record.push(by_arg.info);
                record.push(by_arg.byte);
                record.push(by_arg.bit);
            }
        }
        record
    }

    fn write_strtab(&mut self) {
        self.stream.enter_subblock(STRTAB_BLOCK, 3);
        let abbrev = self
            .stream
            .define_abbrev(&[AbbrevOp::Literal(STRTAB_BLOB as u64), AbbrevOp::Blob]);
        let strtab = self.strtab.clone();
        self.stream.emit_blob_record(abbrev, &strtab);
        self.stream.exit_block();
    }

    fn finish(self) -> Vec<u8> {
        self.stream.finish()
    }

    fn finish_file(self) -> Result<()> {
        self.stream
            .finish_file()
            .map_err(|error| Error::io(error.to_string()))
    }
}

fn encode_summary_flags(flags: SummaryFlags) -> u64 {
    let linkage = match flags.linkage {
        Linkage::External => 0,
        Linkage::AvailableExternally => 1,
        Linkage::LinkOnce => 2,
        Linkage::LinkOnceOdr => 3,
        Linkage::Weak => 4,
        Linkage::WeakOdr => 5,
        Linkage::Appending => 6,
        Linkage::Internal => 7,
        Linkage::Private => 8,
        Linkage::ExternWeak => 9,
        Linkage::Common => 10,
    };
    let visibility = match flags.visibility {
        Visibility::Default => 0,
        Visibility::Hidden => 1,
        Visibility::Protected => 2,
    };
    let import = match flags.import_type {
        ImportType::Definition => 0,
        ImportType::Declaration => 1,
    };
    let raw = u64::from(flags.not_eligible_to_import)
        | (u64::from(flags.live) << 1)
        | (u64::from(flags.dso_local) << 2)
        | (u64::from(flags.can_auto_hide) << 3);
    (raw << 4)
        | linkage
        | (visibility << 8)
        | (import << 10)
        | (u64::from(flags.no_rename_on_promotion) << 11)
}

fn enumerate_type_order(module: &Module) -> Vec<TypeId> {
    fn visit(
        module: &Module,
        id: TypeId,
        state: &mut [u8],
        order: &mut Vec<TypeId>,
        stack: &mut Vec<(TypeId, bool)>,
        depth: u32,
    ) {
        let index = id as usize;
        if state.get(index).copied().unwrap_or(2) != 0 {
            return;
        }
        if depth == 0 {
            visit_iter(module, id, state, order, stack);
            return;
        }
        state[index] = 1;
        match module.types.get(id) {
            Type::Array { elem, .. } | Type::Vector { elem, .. } => {
                visit(module, *elem, state, order, stack, depth - 1);
            }
            Type::Struct { fields, .. } => {
                for field in fields {
                    visit(module, *field, state, order, stack, depth - 1);
                }
            }
            Type::Target { types, .. } => {
                for ty in types {
                    visit(module, *ty, state, order, stack, depth - 1);
                }
            }
            Type::Function { ret, params, .. } => {
                visit(module, *ret, state, order, stack, depth - 1);
                for param in params {
                    visit(module, *param, state, order, stack, depth - 1);
                }
            }
            _ => {}
        }
        state[index] = 2;
        order.push(id);
    }

    fn visit_iter(
        module: &Module,
        id: TypeId,
        state: &mut [u8],
        order: &mut Vec<TypeId>,
        stack: &mut Vec<(TypeId, bool)>,
    ) {
        if state.get(id as usize).copied().unwrap_or(2) != 0 {
            return;
        }
        stack.clear();
        stack.push((id, false));
        while let Some((id, expanded)) = stack.pop() {
            let index = id as usize;
            if expanded {
                state[index] = 2;
                order.push(id);
                continue;
            }
            if state.get(index).copied().unwrap_or(2) != 0 {
                continue;
            }
            state[index] = 1;
            stack.push((id, true));
            match module.types.get(id) {
                Type::Array { elem, .. } | Type::Vector { elem, .. } => {
                    stack.push((*elem, false));
                }
                Type::Struct { fields, .. } => {
                    for field in fields.iter().rev() {
                        stack.push((*field, false));
                    }
                }
                Type::Target { types, .. } => {
                    for ty in types.iter().rev() {
                        stack.push((*ty, false));
                    }
                }
                Type::Function { ret, params, .. } => {
                    for param in params.iter().rev() {
                        stack.push((*param, false));
                    }
                    stack.push((*ret, false));
                }
                _ => {}
            }
        }
    }

    let mut roots = Vec::new();
    let mut type_texts = None;
    for global in module.globals.values() {
        roots.push(global.ty);
    }
    for function in module.functions.values() {
        roots.push(function.ty);
        for index in 0..function.locals.len() {
            roots.push(function.local_type(index as u32));
        }
        collect_attribute_type_roots(module, &function.ret_attrs, &mut roots, &mut type_texts);
        collect_attribute_type_roots(module, &function.attrs, &mut roots, &mut type_texts);
        for index in 0..function.param_count() {
            collect_attribute_type_roots(
                module,
                function.param_attrs(index),
                &mut roots,
                &mut type_texts,
            );
        }
        for (_, inst) in function.insts.iter() {
            collect_inst_type_roots(module, inst, &mut roots, &mut type_texts);
        }
    }
    for (group, _) in module.attr_groups() {
        let Some(Ok(parts)) = module.attr_group_parts(*group) else {
            continue;
        };
        for part in parts {
            if let Some((_, Some(text))) = parse_type_attribute(part)
                && let Some(id) = type_from_text(module, text, &mut type_texts)
            {
                roots.push(id);
            }
        }
    }
    for (id, constant) in module.constants.iter() {
        match &constant.kind {
            ConstKind::Expr(_) | ConstKind::InlineAsm(_) => {
                collect_constant_type_roots(module, id, &mut roots);
            }
            _ => roots.push(constant.ty),
        }
    }
    for (_, metadata) in module.metadata.iter() {
        match metadata {
            Metadata::Value { ty, .. } | Metadata::LocalValue { ty, .. } => roots.push(*ty),
            _ => {}
        }
    }
    let mut reachable_state = vec![0u8; module.types.len()];
    let mut reachable_order = Vec::with_capacity(module.types.len());
    let mut visit_stack = Vec::new();
    for root in roots {
        if (root as usize) < module.types.len() {
            visit(
                module,
                root,
                &mut reachable_state,
                &mut reachable_order,
                &mut visit_stack,
                64,
            );
        }
    }
    let reachable: FastHashSet<TypeId> = reachable_order.into_iter().collect();

    let mut state = vec![0u8; module.types.len()];
    let mut order = Vec::with_capacity(module.types.len());
    let mut used_types = None;
    let mut name_refs = None;
    for (id, ty) in module.types.iter() {
        if unused_opaque_type(module, id, ty, &mut used_types, &mut name_refs) {
            continue;
        }
        if !reachable.contains(&id) {
            continue;
        }
        visit(module, id, &mut state, &mut order, &mut visit_stack, 64);
    }
    order
}

fn collect_constant_type_roots(module: &Module, id: ConstId, roots: &mut Vec<TypeId>) {
    let constant = module.constant(id);
    roots.push(constant.ty);
    match &constant.kind {
        ConstKind::Aggregate(elements) => {
            for element in elements {
                roots.push(module.constant(*element).ty);
            }
        }
        ConstKind::Expr(expr) => match expr {
            ConstExpr::Gep(gep) => {
                roots.push(gep.source_ty);
                push_operand_type(module, roots, &gep.ptr);
                for index in &gep.indices {
                    roots.push(index.ty);
                    push_operand_type(module, roots, &index.value);
                }
            }
            ConstExpr::Cast { value, .. }
            | ConstExpr::DsoLocalEquivalent { value }
            | ConstExpr::NoCfi { value }
            | ConstExpr::Unary { value, .. } => push_operand_type(module, roots, value),
            ConstExpr::Select {
                cond,
                true_value,
                false_value,
            } => {
                push_operand_type(module, roots, cond);
                push_operand_type(module, roots, true_value);
                push_operand_type(module, roots, false_value);
            }
            ConstExpr::Cmp { lhs, rhs, .. } | ConstExpr::Binary { lhs, rhs, .. } => {
                push_operand_type(module, roots, lhs);
                push_operand_type(module, roots, rhs);
            }
            ConstExpr::InsertElement {
                vector,
                value,
                index,
            } => {
                push_operand_type(module, roots, vector);
                push_operand_type(module, roots, value);
                push_operand_type(module, roots, index);
            }
            ConstExpr::ExtractElement { vector, index } => {
                push_operand_type(module, roots, vector);
                push_operand_type(module, roots, index);
            }
            ConstExpr::ShuffleVector { lhs, rhs, mask } => {
                push_operand_type(module, roots, lhs);
                push_operand_type(module, roots, rhs);
                push_operand_type(module, roots, mask);
            }
            ConstExpr::Ptrauth { operands } => {
                for operand in operands {
                    push_operand_type(module, roots, operand);
                }
            }
        },
        ConstKind::InlineAsm(data) => roots.push(data.fn_ty),
        _ => {}
    }
}

fn push_operand_type(_module: &Module, roots: &mut Vec<TypeId>, operand: &Operand) {
    roots.push(operand.ty);
}

fn type_named_from_text(module: &Module, text: &str) -> Option<TypeId> {
    let name = text.strip_prefix('%')?;
    if let Some(quoted) = name
        .strip_prefix('"')
        .and_then(|name| name.strip_suffix('"'))
    {
        return llvm_rust_ir::names::unescape_name(quoted)
            .and_then(|name| module.types.lookup_named(&name));
    }
    module.types.lookup_named(name)
}

/// Type spellings for attributes whose parsed handle was not retained.
///
/// Only types whose spelling can fit in the longest type-attribute text are
/// printed. A compact alias can otherwise expand exponentially, so indexing
/// every interned type would exhaust memory for a module that never uses it.
struct TypeTextIndex {
    texts: FastHashMap<String, TypeId>,
}

impl TypeTextIndex {
    fn new(module: &Module) -> Self {
        let max_len = max_type_attribute_text_len(module);
        let bounds = type_spelling_lower_bounds(module);
        let mut texts = FastHashMap::default();
        for (id, _) in module.types.iter() {
            if bounds[id as usize] > max_len as u64 {
                continue;
            }
            let mut spelled = String::new();
            write_type(&mut spelled, &module.types, id);
            let compact: String = spelled.chars().filter(|ch| !ch.is_whitespace()).collect();
            texts.entry(spelled).or_insert(id);
            texts.entry(compact).or_insert(id);
        }
        Self { texts }
    }

    fn get(&self, text: &str) -> Option<TypeId> {
        if let Some(id) = self.texts.get(text) {
            return Some(*id);
        }
        if text.contains('"') {
            return None;
        }
        let compact: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
        self.texts.get(&compact).copied()
    }
}

fn max_type_attribute_text_len(module: &Module) -> usize {
    fn note(attrs: &[Attribute], max: &mut usize) {
        for attr in attrs {
            if let Some((_, Some(text))) = parse_type_attribute(&attr.0) {
                *max = (*max).max(text.len());
            }
        }
    }

    let mut max = 0;
    for function in module.functions.values() {
        note(&function.ret_attrs, &mut max);
        note(&function.attrs, &mut max);
        for index in 0..function.param_count() {
            note(function.param_attrs(index), &mut max);
        }
        for inst in function.insts.values() {
            let data = match &inst.kind {
                InstKind::Call { data, .. }
                | InstKind::Invoke { data, .. }
                | InstKind::CallBr { data, .. } => data,
                _ => continue,
            };
            note(&data.ret_attrs, &mut max);
            note(&data.attrs, &mut max);
            for attrs in &data.arg_attrs {
                note(attrs, &mut max);
            }
        }
    }
    for (group, _) in module.attr_groups() {
        let Some(Ok(parts)) = module.attr_group_parts(*group) else {
            continue;
        };
        for part in parts {
            if let Some((_, Some(text))) = parse_type_attribute(part) {
                max = max.max(text.len());
            }
        }
    }
    max
}

fn digits_len(mut value: u64) -> u64 {
    let mut len = 1;
    while value >= 10 {
        value /= 10;
        len += 1;
    }
    len
}

fn compact_name_len(name: &str) -> u64 {
    name.chars()
        .filter(|ch| !ch.is_whitespace())
        .map(|ch| ch.len_utf8() as u64)
        .sum()
}

fn leaf_spelling_bound(module: &Module, id: TypeId) -> u64 {
    let mut spelled = String::new();
    write_type(&mut spelled, &module.types, id);
    let compact: usize = spelled
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .map(|ch| ch.len_utf8())
        .sum();
    spelled.len().min(compact) as u64
}

fn aggregate_spelling_bound(ty: &Type, bounds: &[u64]) -> u64 {
    let add = u64::saturating_add;
    match ty {
        Type::Array { elem, len } => add(
            add(add(add(1, digits_len(*len)), 1), bounds[*elem as usize]),
            1,
        ),
        Type::Vector {
            elem,
            len,
            scalable,
        } => {
            let mut total = 1;
            if *scalable {
                total = add(total, 8);
            }
            total = add(total, digits_len(u64::from(*len)));
            total = add(total, 1);
            total = add(total, bounds[*elem as usize]);
            add(total, 1)
        }
        Type::Struct {
            fields,
            packed,
            name: None,
        } => {
            if fields.is_empty() {
                return if *packed { 4 } else { 2 };
            }
            let mut total = 1;
            for (index, field) in fields.iter().enumerate() {
                if index > 0 {
                    total = add(total, 1);
                }
                total = add(total, bounds[*field as usize]);
            }
            add(total, 1)
        }
        Type::Target { name, types, ints } => {
            let mut total = add(add(8, compact_name_len(name)), 1);
            let count = types.len() + ints.len();
            if count > 0 {
                total = add(total, (count - 1) as u64);
            }
            for ty in types {
                total = add(total, bounds[*ty as usize]);
            }
            for value in ints {
                total = add(total, digits_len(u64::from(*value)));
            }
            add(total, 1)
        }
        Type::Function {
            ret,
            params,
            varargs,
        } => {
            let mut total = add(bounds[*ret as usize], 1);
            if !params.is_empty() {
                total = add(total, (params.len() - 1) as u64);
            }
            for param in params {
                total = add(total, bounds[*param as usize]);
            }
            if *varargs {
                total = add(total, 3);
            }
            add(total, 1)
        }
        _ => 0,
    }
}

fn type_spelling_lower_bounds(module: &Module) -> Vec<u64> {
    let len = module.types.len();
    let mut bounds = vec![0u64; len];
    let mut state = vec![0u8; len];
    for root in 0..len {
        if state[root] == 2 {
            continue;
        }
        let mut stack = vec![(root as TypeId, false)];
        while let Some((id, expanded)) = stack.pop() {
            let index = id as usize;
            if state[index] == 2 {
                continue;
            }
            let ty = module.types.get(id);
            let children: Vec<TypeId> = match ty {
                Type::Array { elem, .. } | Type::Vector { elem, .. } => vec![*elem],
                Type::Struct {
                    fields, name: None, ..
                } => fields.clone(),
                Type::Target { types, .. } => types.clone(),
                Type::Function { ret, params, .. } => {
                    let mut children = Vec::with_capacity(params.len() + 1);
                    children.push(*ret);
                    children.extend(params);
                    children
                }
                _ => Vec::new(),
            };
            if children.is_empty() {
                bounds[index] = leaf_spelling_bound(module, id);
                state[index] = 2;
                continue;
            }
            if expanded {
                bounds[index] = aggregate_spelling_bound(ty, &bounds);
                state[index] = 2;
                continue;
            }
            if state[index] == 1 {
                continue;
            }
            state[index] = 1;
            stack.push((id, true));
            for child in children.into_iter().rev() {
                if state[child as usize] != 2 {
                    stack.push((child, false));
                }
            }
        }
    }
    bounds
}

fn type_from_text(
    module: &Module,
    text: &str,
    texts: &mut Option<TypeTextIndex>,
) -> Option<TypeId> {
    let text = text.trim();
    if let Some(id) = module.attribute_type(text) {
        return Some(id);
    }
    if text.starts_with('%') {
        return type_named_from_text(module, text);
    }
    texts
        .get_or_insert_with(|| TypeTextIndex::new(module))
        .get(text)
}

fn collect_attribute_type_roots(
    module: &Module,
    attrs: &[Attribute],
    roots: &mut Vec<TypeId>,
    texts: &mut Option<TypeTextIndex>,
) {
    for attr in attrs {
        if let Some((_, Some(text))) = parse_type_attribute(&attr.0)
            && let Some(id) = type_from_text(module, text, texts)
        {
            roots.push(id);
        }
    }
}

fn collect_inst_type_roots(
    module: &Module,
    inst: &Instruction,
    roots: &mut Vec<TypeId>,
    texts: &mut Option<TypeTextIndex>,
) {
    use InstKind::*;
    match &inst.kind {
        Binary { lhs, rhs, .. } | ICmp { lhs, rhs, .. } | FCmp { lhs, rhs, .. } => {
            push_operand_type(module, roots, lhs);
            push_operand_type(module, roots, rhs);
        }
        FNeg { value, .. }
        | Resume { value }
        | Freeze { value }
        | CatchRet {
            catch_pad: value, ..
        } => push_operand_type(module, roots, value),
        Alloca { elem_ty, count, .. } => {
            roots.push(*elem_ty);
            if let Some(count) = count {
                push_operand_type(module, roots, count);
            }
        }
        Load { ty, ptr, .. } => {
            roots.push(*ty);
            push_operand_type(module, roots, ptr);
        }
        Store { value, ptr, .. } => {
            push_operand_type(module, roots, value);
            push_operand_type(module, roots, ptr);
        }
        AtomicRmw { ptr, value, .. } => {
            push_operand_type(module, roots, ptr);
            push_operand_type(module, roots, value);
        }
        CmpXchg { data } => {
            push_operand_type(module, roots, &data.ptr);
            push_operand_type(module, roots, &data.cmp);
            push_operand_type(module, roots, &data.new);
        }
        Gep {
            source_ty,
            ptr,
            indices,
            ..
        } => {
            roots.push(*source_ty);
            push_operand_type(module, roots, ptr);
            for index in indices.iter() {
                roots.push(index.ty);
                push_operand_type(module, roots, &index.value);
            }
        }
        Call { data, .. } | CallBr { data, .. } | Invoke { data, .. } => {
            roots.push(data.ret_ty);
            roots.push(data.fn_ty);
            push_operand_type(module, roots, &data.callee);
            for arg in &data.args {
                push_operand_type(module, roots, arg);
            }
            for bundle in &data.operand_bundles {
                for input in &bundle.inputs {
                    push_operand_type(module, roots, input);
                }
            }
            collect_attribute_type_roots(module, &data.ret_attrs, roots, texts);
            collect_attribute_type_roots(module, &data.attrs, roots, texts);
            for attrs in &data.arg_attrs {
                collect_attribute_type_roots(module, attrs, roots, texts);
            }
        }
        LandingPad { ty, clauses, .. } => {
            roots.push(*ty);
            for (_, operand) in clauses {
                push_operand_type(module, roots, operand);
            }
        }
        CatchSwitch { data } => {
            if let Some(parent) = &data.parent_pad {
                push_operand_type(module, roots, parent);
            }
        }
        CatchPad { parent_pad, args } | CleanupPad { parent_pad, args } => {
            if let Some(parent) = parent_pad {
                push_operand_type(module, roots, parent);
            }
            for arg in args.iter() {
                push_operand_type(module, roots, arg);
            }
        }
        CleanupRet { cleanup_pad, .. } => push_operand_type(module, roots, cleanup_pad),
        Phi { incoming, .. } => {
            for (operand, _) in incoming {
                push_operand_type(module, roots, operand);
            }
        }
        Select {
            cond,
            on_true,
            on_false,
            ..
        } => {
            push_operand_type(module, roots, cond);
            push_operand_type(module, roots, on_true);
            push_operand_type(module, roots, on_false);
        }
        Cast { value, to, .. } => {
            push_operand_type(module, roots, value);
            roots.push(*to);
        }
        Ret { value } => {
            if let Some(value) = value {
                push_operand_type(module, roots, value);
            }
        }
        CondBr { cond, .. } => push_operand_type(module, roots, cond),
        Switch { value, .. } => push_operand_type(module, roots, value),
        ExtractValue { aggregate, .. } => push_operand_type(module, roots, aggregate),
        InsertValue { data } => {
            push_operand_type(module, roots, &data.aggregate);
            push_operand_type(module, roots, &data.value);
        }
        ExtractElement { vector, index } => {
            push_operand_type(module, roots, vector);
            push_operand_type(module, roots, index);
        }
        InsertElement {
            vector,
            value,
            index,
        } => {
            push_operand_type(module, roots, vector);
            push_operand_type(module, roots, value);
            push_operand_type(module, roots, index);
        }
        ShuffleVector {
            first,
            second,
            mask,
        } => {
            push_operand_type(module, roots, first);
            push_operand_type(module, roots, second);
            push_operand_type(module, roots, mask);
        }
        VaArg { list, ty } => {
            push_operand_type(module, roots, list);
            roots.push(*ty);
        }
        IndirectBr { address, .. } => push_operand_type(module, roots, address),
        Br { .. } | Fence { .. } | Unreachable => {}
    }
}

fn collect_used_types(module: &Module) -> FastHashSet<TypeId> {
    let mut used = FastHashSet::default();
    for (_, ty) in module.types.iter() {
        match ty {
            Type::Array { elem, .. } | Type::Vector { elem, .. } => {
                used.insert(*elem);
            }
            Type::Struct { fields, .. } => used.extend(fields.iter().copied()),
            Type::Target { types, .. } => used.extend(types.iter().copied()),
            Type::Function { ret, params, .. } => {
                used.insert(*ret);
                used.extend(params.iter().copied());
            }
            _ => {}
        }
    }
    let mut roots = Vec::new();
    let mut type_texts = None;
    for function in module.functions.values() {
        used.insert(function.ty);
        for inst in function.insts.values() {
            roots.clear();
            collect_inst_type_roots(module, inst, &mut roots, &mut type_texts);
            used.extend(roots.iter().copied());
        }
    }
    for global in module.globals.values() {
        used.insert(global.ty);
        if let Some(init) = global.init {
            used.insert(module.constant(init).ty);
        }
    }
    for constant in module.constants.values() {
        used.insert(constant.ty);
    }
    used
}

#[derive(Default)]
struct NameTrie {
    nodes: Vec<FastHashMap<u8, usize>>,
}

impl NameTrie {
    fn insert(&mut self, bytes: &[u8]) {
        if self.nodes.is_empty() {
            self.nodes.push(FastHashMap::default());
        }
        let mut node = 0;
        for &byte in bytes {
            let next = match self.nodes[node].get(&byte) {
                Some(&next) => next,
                None => {
                    let next = self.nodes.len();
                    self.nodes.push(FastHashMap::default());
                    self.nodes[node].insert(byte, next);
                    next
                }
            };
            node = next;
        }
    }

    fn contains_prefix(&self, bytes: &[u8]) -> bool {
        let mut node = 0;
        for &byte in bytes {
            let Some(&next) = self.nodes.get(node).and_then(|edges| edges.get(&byte)) else {
                return false;
            };
            node = next;
        }
        true
    }
}

#[derive(Default)]
struct NameReferences {
    tokens: NameTrie,
    summary: FastHashSet<String>,
}

fn add_percent_tokens(text: &str, tokens: &mut NameTrie) {
    let mut rest = text;
    while let Some(offset) = rest.find('%') {
        let tail = &rest[offset..];
        let end = tail[1..].find('%').map_or(tail.len(), |next| next + 1);
        tokens.insert(&tail.as_bytes()[..end]);
        rest = &tail[end..];
    }
}

fn collect_name_references(module: &Module) -> NameReferences {
    let mut references = NameReferences::default();
    for (_, text) in module.attr_groups() {
        add_percent_tokens(text, &mut references.tokens);
    }
    for function in module.functions.values() {
        for attr in function.ret_attrs.iter().chain(function.attrs.iter()) {
            add_percent_tokens(&attr.0, &mut references.tokens);
        }
        for index in 0..function.param_count() {
            for attr in function.param_attrs(index) {
                add_percent_tokens(&attr.0, &mut references.tokens);
            }
        }
        for inst in function.insts.values() {
            let data = match &inst.kind {
                InstKind::Call { data, .. }
                | InstKind::Invoke { data, .. }
                | InstKind::CallBr { data, .. } => data,
                _ => continue,
            };
            for attr in data.ret_attrs.iter().chain(data.attrs.iter()) {
                add_percent_tokens(&attr.0, &mut references.tokens);
            }
            for attrs in &data.arg_attrs {
                for attr in attrs.iter() {
                    add_percent_tokens(&attr.0, &mut references.tokens);
                }
            }
        }
    }
    if let Some(summary) = &module.summary {
        for id in &summary.type_ids {
            references.summary.insert(id.name.to_string());
        }
        for table in &summary.type_id_vtables {
            references.summary.insert(table.name.to_string());
        }
    }
    references
}

fn unused_opaque_type(
    module: &Module,
    id: TypeId,
    ty: &Type,
    used: &mut Option<FastHashSet<TypeId>>,
    names: &mut Option<NameReferences>,
) -> bool {
    match ty {
        Type::Opaque => !used
            .get_or_insert_with(|| collect_used_types(module))
            .contains(&id),
        Type::Struct { name, fields, .. } if name.is_some() && fields.is_empty() => {
            if used
                .get_or_insert_with(|| collect_used_types(module))
                .contains(&id)
            {
                return false;
            }
            let name = name.as_deref().expect("named struct");
            let references = names.get_or_insert_with(|| collect_name_references(module));
            let needle = format!("%{name}");
            !(references.tokens.contains_prefix(needle.as_bytes())
                || references.summary.contains(&needle)
                || references.summary.contains(name))
        }
        _ => false,
    }
}

fn unnamed_addr_code(unnamed: bool, local: bool) -> u64 {
    if local {
        2
    } else if unnamed {
        1
    } else {
        0
    }
}

fn parse_type_attribute(text: &str) -> Option<(&str, Option<&str>)> {
    let text = text.trim();
    for name in [
        "byval",
        "sret",
        "inalloca",
        "preallocated",
        "byref",
        "elementtype",
    ] {
        if text == name {
            return Some((name, None));
        }
        if let Some(rest) = text.strip_prefix(name)
            && let Some(inner) = rest.strip_prefix('(').and_then(|v| v.strip_suffix(')'))
        {
            return Some((name, Some(inner)));
        }
    }
    None
}

fn type_attribute_code(name: &str) -> Result<u64> {
    Ok(match name {
        "byval" => 3,
        "sret" => 29,
        "inalloca" => 38,
        "preallocated" => 65,
        "byref" => 69,
        "elementtype" => 77,
        _ => return Err(Error::bitcode(format!("unknown type attribute `{name}`"))),
    })
}

fn result_type(function: &Function, inst: InstId) -> Result<TypeId> {
    function
        .inst_result(inst)
        .map(|local| function.local_type(local))
        .ok_or_else(|| Error::bitcode("instruction has no result type"))
}

fn block_index(function: &Function, block: BlockId) -> Result<u32> {
    function
        .block_position(block)
        .map(|index| index as u32)
        .ok_or_else(|| Error::bitcode("branch to an undefined block"))
}

fn encode_align(align: Option<u64>) -> u32 {
    match align {
        Some(0) | None => 0,
        Some(value) => value.trailing_zeros() + 1,
    }
}

fn sign_extend(value: u128, bits: u32) -> i64 {
    if bits >= 64 {
        value as u64 as i64
    } else {
        let shift = 64 - bits;
        ((value as u64) << shift) as i64 >> shift
    }
}

fn encode_signed(value: i64) -> u64 {
    if value >= 0 {
        (value as u64) << 1
    } else {
        (((-(value as i128)) as u64) << 1) | 1
    }
}

fn linkage_code(linkage: Linkage) -> u32 {
    match linkage {
        Linkage::External => 0,
        Linkage::Weak => 16,
        Linkage::Appending => 2,
        Linkage::Internal => 3,
        Linkage::LinkOnce => 18,
        Linkage::ExternWeak => 7,
        Linkage::Common => 8,
        Linkage::Private => 9,
        Linkage::WeakOdr => 17,
        Linkage::LinkOnceOdr => 19,
        Linkage::AvailableExternally => 12,
    }
}

fn visibility_code(visibility: Visibility) -> u32 {
    match visibility {
        Visibility::Default => 0,
        Visibility::Hidden => 1,
        Visibility::Protected => 2,
    }
}

fn binop_code(op: BinOp) -> u32 {
    match op {
        BinOp::Add | BinOp::FAdd => 0,
        BinOp::Sub | BinOp::FSub => 1,
        BinOp::Mul | BinOp::FMul => 2,
        BinOp::UDiv => 3,
        BinOp::SDiv | BinOp::FDiv => 4,
        BinOp::URem => 5,
        BinOp::SRem | BinOp::FRem => 6,
        BinOp::Shl => 7,
        BinOp::LShr => 8,
        BinOp::AShr => 9,
        BinOp::And => 10,
        BinOp::Or => 11,
        BinOp::Xor => 12,
    }
}

fn cast_code(op: CastOp) -> u32 {
    match op {
        CastOp::Trunc => 0,
        CastOp::ZExt => 1,
        CastOp::SExt => 2,
        CastOp::FPToUI => 3,
        CastOp::FPToSI => 4,
        CastOp::UIToFP => 5,
        CastOp::SIToFP => 6,
        CastOp::FPTrunc => 7,
        CastOp::FPExt => 8,
        CastOp::PtrToInt => 9,
        CastOp::IntToPtr => 10,
        CastOp::PtrToAddr => 13,
        CastOp::BitCast => 11,
        CastOp::AddrSpaceCast => 12,
    }
}

fn icmp_code(pred: IcmpPred) -> u32 {
    match pred {
        IcmpPred::Eq => 32,
        IcmpPred::Ne => 33,
        IcmpPred::Ugt => 34,
        IcmpPred::Uge => 35,
        IcmpPred::Ult => 36,
        IcmpPred::Ule => 37,
        IcmpPred::Sgt => 38,
        IcmpPred::Sge => 39,
        IcmpPred::Slt => 40,
        IcmpPred::Sle => 41,
    }
}

fn fcmp_code(pred: FcmpPred) -> u32 {
    match pred {
        FcmpPred::False => 0,
        FcmpPred::Oeq => 1,
        FcmpPred::Ogt => 2,
        FcmpPred::Oge => 3,
        FcmpPred::Olt => 4,
        FcmpPred::Ole => 5,
        FcmpPred::One => 6,
        FcmpPred::Ord => 7,
        FcmpPred::Uno => 8,
        FcmpPred::Ueq => 9,
        FcmpPred::Ugt => 10,
        FcmpPred::Uge => 11,
        FcmpPred::Ult => 12,
        FcmpPred::Ule => 13,
        FcmpPred::Une => 14,
        FcmpPred::True => 15,
    }
}

fn attribute_valid_for_type(module: &Module, attr: &Attribute, ty: &Type) -> bool {
    fn int_like(module: &Module, ty: &Type) -> bool {
        let mut ty = ty;
        loop {
            match ty {
                Type::Int(_) | Type::Byte(_) => return true,
                Type::Vector { elem, .. } => ty = module.types.get(*elem),
                _ => return false,
            }
        }
    }
    let text = attr.0.trim();
    let base = text.split([' ', '(']).next().unwrap_or(text);
    match base {
        "byval" | "sret" | "inalloca" | "preallocated" | "swiftasync" | "swifterror"
        | "swiftself" | "nest" | "writable" | "byref" | "dead_on_return" | "dead_on_unwind" => {
            matches!(ty, Type::Pointer(_))
        }
        "signext" | "zeroext" => int_like(module, ty),
        _ => {
            if let Some(align) = parse_align_attribute(text) {
                return align.is_power_of_two() && align <= (1u64 << 32);
            }
            true
        }
    }
}

fn parse_align_attribute(text: &str) -> Option<u64> {
    let value = text
        .strip_prefix("align ")
        .or_else(|| text.strip_prefix("align("))?
        .trim_end_matches(')')
        .trim();
    value.parse().ok()
}

fn binary_flags(op: BinOp, flags: IntFlags, fastmath: FastMath) -> u64 {
    if op.is_float() {
        return fmf_bits(fastmath);
    }
    match op {
        BinOp::UDiv | BinOp::SDiv | BinOp::LShr | BinOp::AShr => flags.exact as u64,
        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Shl => {
            flags.nuw as u64 | ((flags.nsw as u64) << 1)
        }
        BinOp::Or => flags.disjoint as u64,
        _ => 0,
    }
}

fn fmf_bits(flags: FastMath) -> u64 {
    if flags.fast() {
        return 0xfe;
    }
    (flags.nnan() as u64) << 1
        | (flags.ninf() as u64) << 2
        | (flags.nsz() as u64) << 3
        | (flags.arcp() as u64) << 4
        | (flags.contract() as u64) << 5
        | (flags.afn() as u64) << 6
        | (flags.reassoc() as u64) << 7
}

fn encode_cast_op(op: CastOp) -> u64 {
    match op {
        CastOp::Trunc => 0,
        CastOp::ZExt => 1,
        CastOp::SExt => 2,
        CastOp::FPToUI => 3,
        CastOp::FPToSI => 4,
        CastOp::UIToFP => 5,
        CastOp::SIToFP => 6,
        CastOp::FPTrunc => 7,
        CastOp::FPExt => 8,
        CastOp::PtrToInt => 9,
        CastOp::IntToPtr => 10,
        CastOp::PtrToAddr => 13,
        CastOp::BitCast => 11,
        CastOp::AddrSpaceCast => 12,
    }
}

fn char6_code(byte: u8) -> Option<u32> {
    Some(match byte {
        b'a'..=b'z' => u32::from(byte - b'a'),
        b'A'..=b'Z' => 26 + u32::from(byte - b'A'),
        b'0'..=b'9' => 52 + u32::from(byte - b'0'),
        b'.' => 62,
        b'_' => 63,
        _ => return None,
    })
}

fn write_vst_record(stream: &mut BitWriter, abbrev: u32, code: u32, value: u64, name: &str) {
    let bytes = name.as_bytes();
    if bytes.len() <= 64 {
        let mut codes = [0u8; 64];
        let mut char6 = true;
        for (slot, &byte) in codes.iter_mut().zip(bytes) {
            match char6_code(byte) {
                Some(code) => *slot = code as u8,
                None => {
                    char6 = false;
                    break;
                }
            }
        }
        if char6 {
            stream.write_code(abbrev);
            stream.write_vbr(value, 6);
            stream.write_vbr(name.len() as u64, 6);
            for &code in &codes[..bytes.len()] {
                stream.write_bits(u64::from(code), 6);
            }
            return;
        }
    } else if bytes.iter().all(|&byte| char6_code(byte).is_some()) {
        stream.write_code(abbrev);
        stream.write_vbr(value, 6);
        stream.write_vbr(name.len() as u64, 6);
        for &byte in bytes {
            stream.write_bits(u64::from(char6_code(byte).expect("checked Char6")), 6);
        }
        return;
    }
    let mut operands = Operands::new();
    operands.push(value);
    operands.extend(bytes.iter().map(|&byte| u64::from(byte)));
    stream.emit_record(code, &operands);
}

fn intern_metadata_kind(name: &str, kinds: &mut Vec<String>, ids: &mut FastHashMap<String, u32>) {
    if ids.contains_key(name) {
        return;
    }
    let id = kinds.len() as u32;
    kinds.push(name.to_string());
    ids.insert(name.to_string(), id);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::reader::read_bitcode;

    #[test]
    fn shared_function_blockinfo_handles_later_wider_body() {
        let mut source = String::from(
            "define i32 @a(i32 %x) {\nentry:\n  %y = add i32 %x, 1\n  ret i32 %y\n}\n\
             define i32 @b(i32 %x) {\nentry:\n",
        );
        for index in 1..200 {
            source.push_str(&format!("  %v{index} = add i32 %x, {index}\n"));
        }
        source.push_str("  ret i32 %v199\n}\n");
        let mut module = llvm_rust_ir::parse_module(&source).expect("parse");
        let expected = llvm_rust_ir::print_module(&module);
        let bytes = write_bitcode(&mut module).expect("write");
        let read = read_bitcode(&bytes).expect("read");
        assert_eq!(expected, llvm_rust_ir::print_module(&read));
    }

    #[test]
    fn roundtrips_duplicate_attribute_groups() {
        let mut module = llvm_rust_ir::parse_module(
            "declare void @dup(ptr align 8)\n\
             declare void @dup2(ptr align 8)\n\
             declare void @decl() #0\n\
             attributes #0 = { nounwind }\n",
        )
        .expect("parse");
        let attrs = Arc::new(vec![
            Attribute("align 8".to_string()),
            Attribute("align 16".to_string()),
        ]);
        let dup_name = module.intern("dup");
        let dup = module.function_named(dup_name).expect("dup");
        module.functions[dup].set_param_attrs(0, Arc::clone(&attrs));
        let dup2_name = module.intern("dup2");
        let dup2 = module.function_named(dup2_name).expect("dup2");
        module.functions[dup2].set_param_attrs(0, attrs);

        let mut writer = Writer::new(&mut module);
        writer.split_attr_slots = true;
        writer.write().expect("write");
        let bytes = writer.finish();
        if let Ok(path) = std::env::var("LLVM_RUST_DUPLICATE_FIXTURE") {
            std::fs::write(path, &bytes).expect("write fixture");
        }
        let read = read_bitcode(&bytes).expect("read");
        let dup = read
            .functions
            .iter()
            .find_map(|(id, function)| (read.name(function.name) == "dup").then_some(id))
            .expect("dup function");
        assert_eq!(
            read.functions[dup].param_attrs(0),
            &[Attribute("align 16".to_string())]
        );
        let dup2 = read
            .functions
            .iter()
            .find_map(|(id, function)| (read.name(function.name) == "dup2").then_some(id))
            .expect("dup2 function");
        assert!(Arc::ptr_eq(
            read.functions[dup].param_attrs_arc(0).expect("dup attrs"),
            read.functions[dup2].param_attrs_arc(0).expect("dup2 attrs")
        ));
        let decl = read
            .functions
            .iter()
            .find_map(|(id, function)| (read.name(function.name) == "decl").then_some(id))
            .expect("decl function");
        assert_eq!(
            read.functions[decl].attrs.as_ref(),
            &[Attribute("nounwind".to_string())]
        );
    }

    #[test]
    fn roundtrips_global_groups_with_distinct_inline_attributes() {
        let mut module = llvm_rust_ir::parse_module(
            "attributes #0 = { \"base0\" \"base1\" \"base2\" }\n\
             @g0 = global i32 0 #0, \"i0\"\n\
             @g1 = global i32 0 #0, \"i1\"\n\
             @g2 = global i32 0 #0, \"i2\"\n",
        )
        .expect("parse");
        let expected = llvm_rust_ir::print_module(&module);
        let bytes = write_bitcode(&mut module).expect("write");
        let read = read_bitcode(&bytes).expect("read");
        assert_eq!(expected, llvm_rust_ir::print_module(&read));
    }

    #[test]
    fn metadata_call_operands_use_zero_based_ids() {
        let mut module =
            llvm_rust_ir::parse_module("!named = !{!0}\n!0 = !{!\"a\", !\"b\"}\n").expect("parse");
        let ids: Vec<MetadataId> = module
            .metadata
            .iter()
            .filter_map(|(id, metadata)| matches!(metadata, Metadata::String(_)).then_some(id))
            .collect();
        assert_eq!(ids.len(), 2);
        let ty = module.types.intern(Type::Metadata);
        let writer = Writer::new(&mut module);
        assert_eq!(
            writer
                .operand_value_id(&Operand::metadata(ty, ids[0]))
                .expect("first metadata id"),
            0
        );
        assert_eq!(
            writer
                .operand_value_id(&Operand::metadata(ty, ids[1]))
                .expect("second metadata id"),
            1
        );
    }
    #[test]
    fn file_writer_matches_memory_writer() {
        let source = "define i32 @f() {\nentry:\n  ret i32 0\n}\n";
        let mut memory_module = llvm_rust_ir::parse_module(source).expect("parse memory");
        let memory = write_bitcode(&mut memory_module).expect("write memory");
        let path = std::env::temp_dir().join(format!(
            "llvm-rust-file-writer-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let file = File::create(&path).expect("create bitcode");
        let mut file_module = llvm_rust_ir::parse_module(source).expect("parse file");
        write_bitcode_to_file(&mut file_module, file).expect("write file");
        let disk = std::fs::read(&path).expect("read bitcode");
        std::fs::remove_file(path).expect("remove bitcode");
        assert_eq!(memory, disk);
    }
}
