//! Arena-based LLVM IR for the Track B Rust core.
//!
//! The first vertical slice covers textual IR parse/print and a verifier for
//! a deliberately small, well-defined subset. See `parser` for the grammar.

#![forbid(unsafe_code)]

mod alias_scope;
pub mod attrs;
pub mod constant;
pub mod debug;
mod debug_fields;
mod dwarf_names;
mod expand;
mod float;
mod fold;
pub mod function;
pub mod inline_asm;
pub mod inst;
mod intrinsic_attrs;
mod intrinsic_legacy;
mod intrinsic_types;
mod intrinsics;
mod layout;
pub mod linkage;
pub mod module;
pub mod names;
mod node_operands;
mod nvvm;
pub mod parser;
pub mod print;
mod struct_returns;
pub mod summary;
mod sve;
pub mod ty;
mod unique_nodes;
pub mod value;
pub mod verify;
mod verify_amdgpu;
mod verify_attrs;
mod verify_debug;
mod verify_gc;
mod verify_global_metadata;
mod verify_globals;
mod verify_intrinsics;
mod verify_metadata_checks;
mod verify_module;
mod verify_musttail;
mod verify_tbaa;

pub use attrs::{
    ALLOCKIND_ALIGNED, ALLOCKIND_ALLOC, ALLOCKIND_FREE, ALLOCKIND_REALLOC, ALLOCKIND_UNINITIALIZED,
    ALLOCKIND_ZEROED, MEMORY_EFFECT_ARG, MEMORY_EFFECT_INACCESSIBLE, MEMORY_EFFECT_OTHER,
    ParsedMemory, allockind_bit, allockind_errors, allockind_text, is_absent_vscale_range,
    parse_allockind, parse_memory_attribute_parts, parse_modref,
};
pub use constant::{ConstExpr, ConstId, ConstKind, Constant, GepExpr, InlineAsmData};
pub use debug::{DebugKind, DebugLocation, DebugNode, DebugRecord, DebugRecordKind};
pub use float::canonical_x86_fp80;
pub use fold::LongVectors;
pub use function::{Block, BlockId, FuncId, Function, LOCAL_SLOT_PREFIX, Local, LocalId};
pub use function::{
    calling_conv_name, parse_calling_conv, riscv_vls_cc_from_vlen, riscv_vls_cc_vlen,
};
pub use inst::{
    AggregateIndices, AtomicOrdering, AtomicRmwOp, Attribute, BinOp, CallData, CastOp,
    CatchSwitchData, CmpXchgData, DEBUG_LOC_KIND, FastMath, FcmpPred, GepIndex, IcmpPred,
    InsertValueData, InstId, InstKind, InstMetadata, InstMetadataEntry, Instruction, IntFlags,
    LandingPadClause, MetadataAttachment, OperandBundle, SyncScope, TailKind, UnOp,
    append_metadata_attachment, merge_metadata_attachments, set_metadata_attachment,
};
pub use linkage::{Linkage, Visibility};
pub use module::{
    AliaseeObject, AttrGroupParts, CodeModel, Comdat, ComdatSelection, DebugInfoUpgrade,
    DllStorageClass, GLOBAL_SANITIZE_ADDRESS_DYNINIT, GLOBAL_SANITIZE_ALL, GLOBAL_SANITIZE_MEMTAG,
    GLOBAL_SANITIZE_NO_ADDRESS, GLOBAL_SANITIZE_NO_HWADDRESS, Global, GlobalId, GlobalKind,
    Metadata, MetadataId, MetadataOperand, Module, ModuleAsm, NamedMetadataList, ThreadLocal,
    UseListOrder, UseListTarget, canonicalize_data_layout, canonicalize_section_name,
    upgrade_debug_intrinsics, upgrade_landingpad_personality, validate_data_layout,
};
pub use names::{decode_name_bytes, encode_name_bytes};
pub use parser::{
    MetadataBlock, ParseError, PrefixParse, lex_count, mangle_type, mangle_type_matches,
    metadata_suffix_start, parse_metadata_block, parse_module, parse_module_bytes,
    parse_module_with_release, parse_module_without_debug_info_upgrade, parse_prefix,
    upgrade_annotation_intrinsics, upgrade_bf16_intrinsics, upgrade_intrinsic_declarations,
    upgrade_legacy_intrinsic_names, upgrade_mem_intrinsics,
};
pub use print::{TEXT_TOO_LARGE, print_module, print_module_chunks, print_module_within};
pub use struct_returns::upgrade_struct_returns;
pub use ty::{FloatKind, Type, TypeId, TypeTable, UNNAMED_TYPE_PREFIX, struct_key, struct_name};
pub use value::{Operand, OperandKind};
pub use verify::{
    VerifyError, verify_function_errors, verify_functions_errors, verify_module,
    verify_module_tables, verify_module_tail,
};
pub use verify_attrs::AttributeFilter;
pub use verify_tbaa::upgrade_bitcode_tbaa;

// Parallel parsing, verification, and codegen rely on immutable module reads
// being shareable across threads.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Module>();
};
